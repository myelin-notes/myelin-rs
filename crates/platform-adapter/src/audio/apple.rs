use std::{ffi::c_void, ptr::NonNull, sync::Arc};

use objc2_audio_toolbox::{
    AudioFileClose, AudioFileID, AudioFileOpenWithCallbacks, ExtAudioFileDispose,
    ExtAudioFileGetProperty, ExtAudioFileRead, ExtAudioFileRef, ExtAudioFileSeek,
    ExtAudioFileSetProperty, ExtAudioFileWrapAudioFileID,
    kExtAudioFileProperty_ClientDataFormat, kExtAudioFileProperty_FileDataFormat,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, kAudioFormatFlagIsPacked,
    kAudioFormatFlagIsSignedInteger, kAudioFormatLinearPCM,
};

use super::{Decoder, MAX_RATE, PREROLL_MS, webm};

const FRAMES: u32 = 4096;

/// What Core Audio reads: `head`, then spans of the stored bytes. A file it can open itself is one span.
struct Input {
    bytes: Arc<[u8]>,
    head: Vec<u8>,
    /// Where each span ends in the whole, and where it starts in `bytes`.
    spans: Vec<(usize, usize)>,
}

impl Input {
    fn new(bytes: Arc<[u8]>) -> Result<Self, String> {
        let (head, ranges) = if webm::is_webm(&bytes) {
            let caf = webm::opus_to_caf(&bytes).ok_or("unsupported WebM audio")?;
            (caf.head, caf.packets)
        } else {
            (Vec::new(), std::iter::once(0..bytes.len()).collect())
        };
        let mut end = head.len();
        let spans = ranges
            .iter()
            .map(|r| {
                end += r.len();
                (end, r.start)
            })
            .collect();
        Ok(Self { bytes, head, spans })
    }

    fn len(&self) -> usize {
        self.spans.last().map_or(self.head.len(), |s| s.0)
    }

    /// The longest run of contiguous bytes from `at`.
    fn run(&self, at: usize) -> &[u8] {
        if at < self.head.len() {
            return &self.head[at..];
        }
        let i = self.spans.partition_point(|s| s.0 <= at);
        let Some(&(end, start)) = self.spans.get(i) else {
            return &[];
        };
        let begins = i
            .checked_sub(1)
            .map_or(self.head.len(), |i| self.spans[i].0);
        &self.bytes[start + at - begins..start + end - begins]
    }
}

unsafe extern "C-unwind" fn read(
    data: NonNull<c_void>,
    at: i64,
    count: u32,
    buffer: NonNull<c_void>,
    actual: NonNull<u32>,
) -> i32 {
    // SAFETY: `data` is the boxed input the decoder keeps until the file is closed.
    let input = unsafe { data.cast::<Input>().as_ref() };
    let from = usize::try_from(at).unwrap_or(0);
    let mut n = 0;
    while n < count as usize {
        let run = input.run(from + n);
        if run.is_empty() {
            break;
        }
        let take = run.len().min(count as usize - n);
        // SAFETY: Core Audio provides room for `count` bytes, and `n + take` is no larger.
        unsafe {
            buffer
                .cast::<u8>()
                .as_ptr()
                .add(n)
                .copy_from_nonoverlapping(run.as_ptr(), take);
        }
        n += take;
    }
    // SAFETY: `actual` is Core Audio's out parameter.
    unsafe { actual.write(n as u32) };
    0
}

unsafe extern "C-unwind" fn size(data: NonNull<c_void>) -> i64 {
    // SAFETY: as in `read`.
    unsafe { data.cast::<Input>().as_ref() }.len() as i64
}

struct File(AudioFileID);

impl Drop for File {
    fn drop(&mut self) {
        // SAFETY: the id came from a successful open and is closed once.
        unsafe { AudioFileClose(self.0) };
    }
}

struct Ext(ExtAudioFileRef);

impl Drop for Ext {
    fn drop(&mut self) {
        // SAFETY: the reference came from a successful wrap and is disposed once.
        unsafe { ExtAudioFileDispose(self.0) };
    }
}

fn check(status: i32, what: &str) -> Result<(), String> {
    (status == 0)
        .then_some(())
        .ok_or_else(|| format!("{what}: {status}"))
}

struct Apple {
    // Dropped in this order: the converter, the file it wraps, then the input the file reads.
    ext: Ext,
    _file: File,
    _input: Box<Input>,
    rate: u32,
    channels: u32,
    file_rate: f64,
    /// Frames still to discard after a seek.
    skip: u64,
}

pub fn open(bytes: Arc<[u8]>) -> Result<Box<dyn Decoder>, String> {
    let input = Box::new(Input::new(bytes)?);
    // Sniffing misses some MP3 and ADTS streams, so those are hinted after it.
    let hints = [
        0,
        u32::from_be_bytes(*b"MPG3"),
        u32::from_be_bytes(*b"adts"),
    ];
    let mut status = 0;
    for hint in hints {
        let mut id: AudioFileID = std::ptr::null_mut();
        // SAFETY: the boxed input does not move and outlives the file.
        status = unsafe {
            AudioFileOpenWithCallbacks(
                NonNull::from(&*input).cast(),
                Some(read),
                None,
                Some(size),
                None,
                hint,
                NonNull::from(&mut id),
            )
        };
        if status == 0 {
            return Ok(Box::new(Apple::new(File(id), input)?));
        }
    }
    Err(format!("not a readable audio file: {status}"))
}

impl Apple {
    fn new(file: File, input: Box<Input>) -> Result<Self, String> {
        let mut ext: ExtAudioFileRef = std::ptr::null_mut();
        // SAFETY: the file is open and outlives the wrapper.
        check(
            unsafe { ExtAudioFileWrapAudioFileID(file.0, false, NonNull::from(&mut ext)) },
            "wrap",
        )?;
        let ext = Ext(ext);
        let mut source = AudioStreamBasicDescription {
            mSampleRate: 0.0,
            mFormatID: 0,
            mFormatFlags: 0,
            mBytesPerPacket: 0,
            mFramesPerPacket: 0,
            mBytesPerFrame: 0,
            mChannelsPerFrame: 0,
            mBitsPerChannel: 0,
            mReserved: 0,
        };
        let mut len = size_of::<AudioStreamBasicDescription>() as u32;
        // SAFETY: the property is exactly one description of `len` bytes.
        check(
            unsafe {
                ExtAudioFileGetProperty(
                    ext.0,
                    kExtAudioFileProperty_FileDataFormat,
                    NonNull::from(&mut len),
                    NonNull::from(&mut source).cast(),
                )
            },
            "format",
        )?;
        let channels = source.mChannelsPerFrame.clamp(1, 2);
        let rate = if source.mSampleRate >= 1.0 {
            (source.mSampleRate as u32).min(MAX_RATE)
        } else {
            MAX_RATE
        };
        let client = AudioStreamBasicDescription {
            mSampleRate: rate.into(),
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
            mBytesPerPacket: 2 * channels,
            mFramesPerPacket: 1,
            mBytesPerFrame: 2 * channels,
            mChannelsPerFrame: channels,
            mBitsPerChannel: 16,
            mReserved: 0,
        };
        // SAFETY: the property is exactly one description.
        check(
            unsafe {
                ExtAudioFileSetProperty(
                    ext.0,
                    kExtAudioFileProperty_ClientDataFormat,
                    len,
                    NonNull::from(&client).cast(),
                )
            },
            "client format",
        )?;
        Ok(Self {
            ext,
            _file: file,
            _input: input,
            rate,
            channels,
            file_rate: source.mSampleRate,
            skip: 0,
        })
    }
}

impl Decoder for Apple {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn channels(&self) -> usize {
        self.channels as usize
    }

    fn read(&mut self, out: &mut Vec<i16>) -> Result<(), String> {
        let channels = self.channels;
        loop {
            out.resize((FRAMES * channels) as usize, 0);
            let mut frames = FRAMES;
            let mut list = AudioBufferList {
                mNumberBuffers: 1,
                mBuffers: [AudioBuffer {
                    mNumberChannels: channels,
                    mDataByteSize: FRAMES * 2 * channels,
                    mData: out.as_mut_ptr().cast(),
                }],
            };
            // SAFETY: the one buffer holds `FRAMES` interleaved frames of the client format.
            let status = unsafe {
                ExtAudioFileRead(
                    self.ext.0,
                    NonNull::from(&mut frames),
                    NonNull::from(&mut list),
                )
            };
            if let Err(e) = check(status, "read") {
                out.clear();
                return Err(e);
            }
            out.truncate((frames * channels) as usize);
            let skipped = self.skip.min(frames.into());
            self.skip -= skipped;
            out.drain(..(skipped * u64::from(channels)) as usize);
            if frames == 0 || !out.is_empty() {
                return Ok(());
            }
        }
    }

    fn seek(&mut self, frame: u64) -> Result<(), String> {
        let from = frame.saturating_sub(u64::from(self.rate) * PREROLL_MS / 1000);
        // Core Audio counts in the file's own frames.
        let scale = if self.file_rate >= 1.0 {
            self.file_rate / f64::from(self.rate)
        } else {
            1.0
        };
        let at = (from as f64 * scale) as i64;
        // SAFETY: the reference is open.
        check(unsafe { ExtAudioFileSeek(self.ext.0, at) }, "seek")?;
        self.skip = frame - from;
        Ok(())
    }
}
