use std::sync::Arc;

use windows::{
    Win32::{
        Foundation::E_OUTOFMEMORY,
        Media::MediaFoundation::*,
        System::Com::{
            COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
            StructuredStorage::PROPVARIANT,
        },
        UI::Shell::SHCreateMemStream,
    },
    core::GUID,
};

use super::{Decoder, MAX_RATE, PREROLL_MS};

struct Com;

struct Session(Option<Com>);

impl Session {
    fn start() -> windows::core::Result<Self> {
        // SAFETY: only a successful call is balanced; a thread in another apartment refuses and keeps its own.
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .is_ok()
            .then_some(Com);
        // SAFETY: paired with the shutdown in `drop`.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
        Ok(Self(com))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: see `start`; COM outlives Media Foundation.
        let _ = unsafe { MFShutdown() };
        drop(self.0.take());
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: made only after a successful `CoInitializeEx` on this thread.
        unsafe { CoUninitialize() };
    }
}

const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
/// Media Foundation times are in 100 ns units.
const TICKS: u64 = 10_000_000;

struct MediaFoundation {
    // Declared before the session, which must outlive it.
    reader: IMFSourceReader,
    _session: Session,
    rate: u32,
    channels: usize,
    ended: bool,
    /// After a seek, the time before which decoded audio is discarded.
    skip_to: Option<i64>,
}

pub fn open(bytes: Arc<[u8]>) -> Result<Box<dyn Decoder>, String> {
    let session = Session::start().map_err(|e| e.to_string())?;
    // SAFETY: COM and Media Foundation are initialised for this thread while the decoder holds the session.
    let (reader, rate, channels) = unsafe { reader(&bytes) }.map_err(|e| e.to_string())?;
    Ok(Box::new(MediaFoundation {
        reader,
        _session: session,
        rate,
        channels,
        ended: false,
        skip_to: None,
    }))
}

/// # Safety
/// Media Foundation must be started on the calling thread.
unsafe fn reader(bytes: &[u8]) -> windows::core::Result<(IMFSourceReader, u32, usize)> {
    // SAFETY: interfaces are used while owned; the memory stream keeps its own copy of the bytes.
    unsafe {
        let stream = SHCreateMemStream(Some(bytes))
            .ok_or(windows::core::Error::from_hresult(E_OUTOFMEMORY))?;
        let source = MFCreateMFByteStreamOnStream(&stream)?;
        let reader = MFCreateSourceReaderFromByteStream(&source, None)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(AUDIO, true)?;
        let want = MFCreateMediaType()?;
        want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        want.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        want.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        reader.SetCurrentMediaType(AUDIO, None, &want)?;
        let got = reader.GetCurrentMediaType(AUDIO)?;
        let attribute = |key: &GUID| got.GetUINT32(key);
        let mut rate = attribute(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
        let channels = attribute(&MF_MT_AUDIO_NUM_CHANNELS)?.max(1) as usize;
        // Media Foundation's resampler takes over only when asked for a lower rate.
        if rate > MAX_RATE {
            want.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, MAX_RATE)?;
            reader.SetCurrentMediaType(AUDIO, None, &want)?;
            rate = MAX_RATE;
        }
        Ok((reader, rate, channels))
    }
}

impl MediaFoundation {
    /// Appends the next sample's frames to `out`.
    ///
    /// # Safety
    /// The reader's thread.
    unsafe fn sample(&mut self, out: &mut Vec<i16>) -> windows::core::Result<()> {
        let (mut flags, mut time, mut sample) = (0, 0, None);
        // SAFETY: the out parameters are live, and each locked buffer is read within its length.
        unsafe {
            self.reader.ReadSample(
                AUDIO,
                0,
                None,
                Some(&mut flags),
                Some(&mut time),
                Some(&mut sample),
            )?;
            if let Some(sample) = sample {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut data, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut len))?;
                let frames = std::slice::from_raw_parts(data, len as usize)
                    .chunks_exact(2 * self.channels);
                let skip = self.skip_to.map_or(0, |to| {
                    ((to - time).max(0) as u64 * u64::from(self.rate) / TICKS) as usize
                });
                if skip < frames.len() {
                    self.skip_to = None;
                }
                for frame in frames.skip(skip) {
                    out.extend(
                        frame
                            .chunks_exact(2)
                            .take(2)
                            .map(|s| i16::from_le_bytes([s[0], s[1]])),
                    );
                }
                buffer.Unlock()?;
            }
        }
        self.ended = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
        Ok(())
    }
}

impl Decoder for MediaFoundation {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn channels(&self) -> usize {
        self.channels.min(2)
    }

    fn read(&mut self, out: &mut Vec<i16>) -> Result<(), String> {
        out.clear();
        while out.is_empty() && !self.ended {
            // SAFETY: the decoder never leaves the thread that opened it.
            unsafe { self.sample(out) }.map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn seek(&mut self, frame: u64) -> Result<(), String> {
        let to = frame * TICKS / u64::from(self.rate.max(1));
        let from = PROPVARIANT::from(to.saturating_sub(PREROLL_MS * (TICKS / 1000)) as i64);
        // SAFETY: a null time format means 100 ns units, and the position outlives the call.
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &from) }
            .map_err(|e| e.to_string())?;
        (self.ended, self.skip_to) = (false, Some(to as i64));
        Ok(())
    }
}
