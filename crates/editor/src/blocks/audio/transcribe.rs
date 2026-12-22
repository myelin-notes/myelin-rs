use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Receiver, Sender, channel},
    },
};

use myelin_core::block::{AUDIO_RATE, Segment};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use super::{Clip, dsp::Downsampler, stream};

const RATE: usize = AUDIO_RATE as usize;
// Each pass re-encodes the whole window, so a longer minimum trades first-segment latency for fewer redundant passes.
const MIN_WINDOW: usize = 5 * RATE;
const MAX_WINDOW: usize = 30 * RATE;
const MIN_SECONDS: f32 = (MIN_WINDOW / RATE) as f32;
const MAX_BACKOFF_SHIFT: u32 = 4;

static MODEL: &[u8] = include_bytes!("../../../assets/whisper/ggml-base-q5_1.bin");
static SELECTED: Mutex<Option<PathBuf>> = Mutex::new(None);
// Keyed by model file (`None` is the bundled one) so a switch loads the new model; a job in flight keeps its own engine.
static ENGINE: Mutex<(Option<PathBuf>, Weak<WhisperContext>)> = Mutex::new((None, Weak::new()));

pub fn set_model(path: Option<PathBuf>) {
    *SELECTED.lock().unwrap_or_else(PoisonError::into_inner) = path;
}

/// Streaming windowing over a growing 16 kHz buffer: infers once enough audio has arrived, keeps every segment but the last (it may be cut off), and restarts after the last one kept.
pub struct Windower<F> {
    infer: F,
    buf: Vec<f32>,
    advanced: usize,
    next_at: usize,
    stalls: u32,
    out: Vec<Segment>,
    /// Audio already on disk needs no early text, so a pass waits for a full window.
    stored: bool,
}

impl<F: FnMut(&[f32]) -> Result<Vec<Segment>, String>> Windower<F> {
    /// `infer` returns raw segments with times relative to the window start.
    pub fn new(infer: F) -> Self {
        Self {
            infer,
            buf: Vec::new(),
            advanced: 0,
            next_at: MIN_WINDOW,
            stalls: 0,
            out: Vec::new(),
            stored: false,
        }
    }

    /// For audio read from a stored clip: a pass only on a full window, holding back the segment its end may have cut.
    pub fn stored(mut self) -> Self {
        (self.stored, self.next_at) = (true, MAX_WINDOW);
        self
    }

    pub fn push(&mut self, samples: &[f32]) -> Result<(), String> {
        self.buf.extend_from_slice(samples);
        self.run(false)
    }

    pub fn finish(mut self) -> Result<Vec<Segment>, String> {
        self.run(true)?;
        Ok(self.out)
    }

    fn run(&mut self, end: bool) -> Result<(), String> {
        let len = self.buf.len();
        let full = len >= MAX_WINDOW;
        let force = end || full && !self.stored;
        if len == 0 || (!force && len < self.next_at) {
            return Ok(());
        }
        let segs = (self.infer)(&self.buf)?;
        let mut emit = if force {
            segs.len()
        } else {
            segs.len().saturating_sub(1)
        };
        // A stored clip's full window must move well on, or it would grow with the clip or be read over and over.
        if self.stored && full && (emit == 0 || segs[emit - 1].end < MIN_SECONDS) {
            emit = segs.len();
            if emit == 0 {
                self.advanced += len;
                self.buf.clear();
                return Ok(());
            }
        }
        if emit == 0 {
            if !force {
                self.stalls += 1;
                let step = MIN_WINDOW << self.stalls.saturating_sub(1).min(MAX_BACKOFF_SHIFT);
                self.next_at = (len + step).min(MAX_WINDOW);
            }
            return Ok(());
        }
        let offset = self.advanced as f32 / RATE as f32;
        for s in &segs[..emit] {
            let text = s.text.trim();
            if !text.is_empty() {
                self.out.push(Segment {
                    start: s.start + offset,
                    end: s.end + offset,
                    text: text.into(),
                });
            }
        }
        let used = if end {
            len
        } else {
            ((segs[emit - 1].end.max(0.0) * RATE as f32) as usize).clamp(1, len)
        };
        self.buf.drain(..used);
        self.advanced += used;
        self.stalls = 0;
        self.next_at = if self.stored {
            MAX_WINDOW
        } else if force {
            MIN_WINDOW
        } else {
            self.buf.len() + MIN_WINDOW
        };
        Ok(())
    }
}

fn engine(model: Option<PathBuf>) -> Result<Arc<WhisperContext>, String> {
    let mut slot = ENGINE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(c) = slot.1.upgrade().filter(|_| slot.0 == model) {
        return Ok(c);
    }
    whisper_rs::install_logging_hooks();
    let params = WhisperContextParameters::default();
    let c = match &model {
        Some(path) => WhisperContext::new_with_params(
            path.to_str().ok_or("model path is not UTF-8")?,
            params,
        ),
        None => WhisperContext::new_from_buffer_with_params(MODEL, params),
    };
    let c = Arc::new(c.map_err(|e| e.to_string())?);
    *slot = (model, Arc::downgrade(&c));
    Ok(c)
}

fn whisper(
    ctx: &WhisperContext,
    cancel: &AtomicBool,
    samples: &[f32],
) -> Result<Vec<Segment>, String> {
    // Greedy: this runs on a growing window many times per utterance, and beam search costs ~5x per pass.
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 2 });
    params.set_n_threads(std::thread::available_parallelism().map_or(1, |n| n.get()) as i32);
    params.set_no_context(true);
    params.set_token_timestamps(true);
    params.set_print_progress(false);
    params.set_print_special(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    // The raw setters, not `set_abort_callback_safe`: its trampoline is typed for the closure but handed a `Box<dyn FnMut>`, and it leaks the box per run.
    unsafe extern "C" fn aborted(flag: *mut c_void) -> bool {
        unsafe { &*(flag as *const AtomicBool) }.load(Relaxed)
    }
    // Safety: `cancel` outlives `full`, the only time whisper calls back.
    unsafe {
        params.set_abort_callback(Some(aborted));
        params.set_abort_callback_user_data(cancel as *const AtomicBool as *mut c_void);
    }
    let mut state = ctx.create_state().map_err(|e| e.to_string())?;
    state.full(params, samples).map_err(|e| e.to_string())?;
    Ok(state
        .as_iter()
        .map(|seg| {
            let cs = |t: i64| t.max(0) as f32 / 100.0;
            // Token times skip the silence that segment times include; segment times are the fallback.
            let spans = (0..seg.n_tokens())
                .filter_map(|i| seg.get_token(i))
                .filter_map(|t| {
                    let d = t.token_data();
                    let special = t
                        .to_str()
                        .is_ok_and(|s| s.starts_with("[_") && s.ends_with("_]"));
                    (!special && (d.t0 > 0 || d.t1 > 0)).then_some((cs(d.t0), cs(d.t1)))
                });
            let (start, end) = spans
                .fold(None, |a: Option<(f32, f32)>, (s, e)| {
                    Some(a.map_or((s, e), |(a, b)| (a.min(s), b.max(e))))
                })
                .filter(|(s, e)| e >= s)
                .unwrap_or((cs(seg.start_timestamp()), cs(seg.end_timestamp())));
            Segment {
                start,
                end,
                text: seg
                    .to_str_lossy()
                    .map(|t| t.into_owned())
                    .unwrap_or_default(),
            }
        })
        .collect())
}

enum Msg {
    Samples(Vec<f32>),
    Finish,
    Clip(Clip),
}

pub type Outcome = Result<Vec<Segment>, String>;

/// A background transcription fed 16 kHz mono samples; dropping it cancels.
pub struct Job {
    tx: Sender<Msg>,
    cancel: Arc<AtomicBool>,
    done: Receiver<Outcome>,
}

impl Job {
    pub fn start() -> Self {
        let (tx, rx) = channel();
        let (done_tx, done) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        // Falls back to the bundled model if the selected file was deleted since it was chosen.
        let model = SELECTED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .filter(|p| p.is_file());
        std::thread::spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| work(&rx, &flag, model)))
                .unwrap_or_else(|p| {
                    Err(p
                        .downcast_ref::<&str>()
                        .map(|s| (*s).to_owned())
                        .or_else(|| p.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "worker panicked".into()))
                });
            if !flag.load(Relaxed) {
                let _ = done_tx.send(outcome);
            }
        });
        Self { tx, cancel, done }
    }

    pub fn push(&self, samples: Vec<f32>) {
        let _ = self.tx.send(Msg::Samples(samples));
    }

    pub fn finish(&self) {
        let _ = self.tx.send(Msg::Finish);
    }

    pub fn pull(&self, clip: Clip) {
        let _ = self.tx.send(Msg::Clip(clip));
    }

    pub fn poll(&self) -> Option<Outcome> {
        self.done.try_recv().ok()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Relaxed);
    }
}

/// Reads a clip as 16 kHz mono, a decoded block at a time, until it ends or `cancel` is set.
pub fn speech(
    clip: &Clip,
    cancel: &AtomicBool,
    mut hear: impl FnMut(&[f32]) -> Result<(), String>,
) -> Result<(), String> {
    let mut decoder = stream::open(clip)?;
    let (rate, channels) = (decoder.rate(), decoder.channels());
    let mut down =
        (rate != AUDIO_RATE || channels != 1).then(|| Downsampler::new(channels, rate));
    let mut block = Vec::new();
    while !cancel.load(Relaxed) {
        decoder.read(&mut block)?;
        if block.is_empty() {
            break;
        }
        let float = |s: &[i16]| {
            s.iter()
                .map(|s| f32::from(*s) / 32768.0)
                .collect::<Vec<_>>()
        };
        match &mut down {
            Some(down) => hear(&float(&down.push(&float(&block))))?,
            None => hear(&float(&block))?,
        }
    }
    Ok(())
}

fn work(rx: &Receiver<Msg>, cancel: &AtomicBool, model: Option<PathBuf>) -> Outcome {
    let ctx = engine(model)?;
    let mut windower = Windower::new(|s| whisper(&ctx, cancel, s));
    loop {
        match rx.recv() {
            Ok(Msg::Samples(s)) if !cancel.load(Relaxed) => windower.push(&s)?,
            Ok(Msg::Finish) => return windower.finish(),
            Ok(Msg::Clip(clip)) if !cancel.load(Relaxed) => {
                let mut windower = windower.stored();
                speech(&clip, cancel, |s| windower.push(s))?;
                return windower.finish();
            }
            _ => return Ok(Vec::new()),
        }
    }
}
