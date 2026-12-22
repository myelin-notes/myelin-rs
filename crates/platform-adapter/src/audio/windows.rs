use windows::{
    Win32::{
        Foundation::E_OUTOFMEMORY,
        Media::MediaFoundation::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
        UI::Shell::SHCreateMemStream,
    },
    core::GUID,
};

use super::{Decoded, MAX_RATE};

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

pub fn decode(bytes: &[u8]) -> Result<Decoded, String> {
    let _session = Session::start().map_err(|e| e.to_string())?;
    // SAFETY: COM and Media Foundation are initialised for this thread until `_session` drops.
    unsafe { read(bytes) }.map_err(|e| e.to_string())
}

/// # Safety
/// Media Foundation must be started on the calling thread.
unsafe fn read(bytes: &[u8]) -> windows::core::Result<Decoded> {
    let audio = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    // SAFETY: interfaces are used while owned, and each locked buffer is read within its length.
    unsafe {
        let stream = SHCreateMemStream(Some(bytes))
            .ok_or(windows::core::Error::from_hresult(E_OUTOFMEMORY))?;
        let source = MFCreateMFByteStreamOnStream(&stream)?;
        let reader = MFCreateSourceReaderFromByteStream(&source, None)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(audio, true)?;
        let want = MFCreateMediaType()?;
        want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        want.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        want.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        reader.SetCurrentMediaType(audio, None, &want)?;
        let got = reader.GetCurrentMediaType(audio)?;
        let attribute = |key: &GUID| got.GetUINT32(key);
        let mut rate = attribute(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
        let channels = attribute(&MF_MT_AUDIO_NUM_CHANNELS)?.max(1) as usize;
        // Media Foundation's resampler takes over only when asked for a lower rate.
        if rate > MAX_RATE {
            want.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, MAX_RATE)?;
            reader.SetCurrentMediaType(audio, None, &want)?;
            rate = MAX_RATE;
        }
        let mut samples = Vec::new();
        loop {
            let (mut flags, mut sample) = (0, None);
            reader.ReadSample(audio, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if let Some(sample) = sample {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut data, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut len))?;
                for frame in
                    std::slice::from_raw_parts(data, len as usize).chunks_exact(2 * channels)
                {
                    samples.extend(
                        frame
                            .chunks_exact(2)
                            .take(2)
                            .map(|s| i16::from_le_bytes([s[0], s[1]])),
                    );
                }
                buffer.Unlock()?;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        Ok(Decoded {
            samples,
            rate,
            channels: channels.min(2),
        })
    }
}
