use std::{
    ffi::CStr,
    fs::File,
    io::Write,
    os::fd::{AsRawFd, FromRawFd},
    sync::Arc,
};

use ndk_sys::*;

use super::{Decoder, PREROLL_MS};

const WAIT_US: i64 = 10_000;
/// Consecutive empty polls (about 5 s) after which a codec is taken to be stuck.
const STALLS: u32 = 500;

struct Extractor(*mut AMediaExtractor);

impl Drop for Extractor {
    fn drop(&mut self) {
        // SAFETY: created by `AMediaExtractor_new` and deleted once.
        unsafe { AMediaExtractor_delete(self.0) };
    }
}

struct Format(*mut AMediaFormat);

impl Format {
    fn int(&self, key: &CStr) -> Option<i32> {
        let mut out = 0;
        // SAFETY: the format is live and the key is a C string.
        unsafe { AMediaFormat_getInt32(self.0, key.as_ptr(), &mut out) }.then_some(out)
    }
}

impl Drop for Format {
    fn drop(&mut self) {
        // SAFETY: each format is owned by the caller that obtained it.
        unsafe { AMediaFormat_delete(self.0) };
    }
}

struct Codec(*mut AMediaCodec);

impl Drop for Codec {
    fn drop(&mut self) {
        // SAFETY: created once and deleted once; stopping an unstarted codec only returns an error.
        unsafe {
            AMediaCodec_stop(self.0);
            AMediaCodec_delete(self.0);
        }
    }
}

fn check(status: media_status_t, what: &str) -> Result<(), String> {
    (status.0 == 0)
        .then_some(())
        .ok_or_else(|| format!("{what}: {}", status.0))
}

/// The extractor reads a descriptor, so the bytes go through anonymous memory.
fn memory_file(bytes: &[u8]) -> Result<File, String> {
    // SAFETY: the name is a C string; a non-negative result is a descriptor this `File` now owns.
    let fd = unsafe { libc::syscall(libc::SYS_memfd_create, c"audio".as_ptr(), 0) };
    if fd < 0 {
        return Err("no memory file".into());
    }
    // SAFETY: as above.
    let mut file = unsafe { File::from_raw_fd(fd as i32) };
    file.write_all(bytes).map_err(|e| e.to_string())?;
    Ok(file)
}

struct MediaNdk {
    // Dropped in this order: the codec, the extractor feeding it, then the file that reads.
    codec: Codec,
    extractor: Extractor,
    _file: File,
    rate: i32,
    source_channels: usize,
    fed: bool,
    ended: bool,
    /// Decoded while opening, to learn the output format.
    held: Vec<i16>,
    /// After a seek, the time before which decoded audio is discarded.
    skip_to: Option<i64>,
}

pub fn open(bytes: Arc<[u8]>) -> Result<Box<dyn Decoder>, String> {
    let file = memory_file(&bytes)?;
    // SAFETY: every pointer below comes from the matching NDK constructor and is checked before use.
    unsafe {
        let extractor = Extractor(AMediaExtractor_new());
        check(
            AMediaExtractor_setDataSourceFd(extractor.0, file.as_raw_fd(), 0, bytes.len() as _),
            "data source",
        )?;
        let (format, mime) = (0..AMediaExtractor_getTrackCount(extractor.0))
            .find_map(|track| {
                let format = Format(AMediaExtractor_getTrackFormat(extractor.0, track));
                let mut mime = std::ptr::null();
                (AMediaFormat_getString(format.0, AMEDIAFORMAT_KEY_MIME, &mut mime)
                    && CStr::from_ptr(mime).to_bytes().starts_with(b"audio/")
                    && AMediaExtractor_selectTrack(extractor.0, track).0 == 0)
                    .then_some((format, mime))
            })
            .ok_or("no audio track")?;
        let codec = AMediaCodec_createDecoderByType(mime);
        if codec.is_null() {
            return Err("no decoder for this audio".into());
        }
        let codec = Codec(codec);
        check(
            AMediaCodec_configure(
                codec.0,
                format.0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            ),
            "configure",
        )?;
        check(AMediaCodec_start(codec.0), "start")?;
        let mut decoder = MediaNdk {
            codec,
            extractor,
            _file: file,
            rate: format.int(c"sample-rate").unwrap_or(0),
            source_channels: format.int(c"channel-count").unwrap_or(1).max(1) as usize,
            fed: false,
            ended: false,
            held: Vec::new(),
            skip_to: None,
        };
        let mut first = Vec::new();
        decoder.read(&mut first)?;
        decoder.held = first;
        if decoder.rate <= 0 {
            return Err("unknown sample rate".into());
        }
        Ok(Box::new(decoder))
    }
}

impl MediaNdk {
    /// Feeds the codec one input and appends at most one output to `out`; false when nothing came out.
    fn pump(&mut self, out: &mut Vec<i16>) -> Result<bool, String> {
        let (codec, extractor) = (self.codec.0, self.extractor.0);
        // SAFETY: buffer indices and sizes are the codec's own, used before the buffer is returned.
        unsafe {
            if !self.fed {
                let at = AMediaCodec_dequeueInputBuffer(codec, WAIT_US);
                if at >= 0 {
                    let mut room = 0;
                    let buffer = AMediaCodec_getInputBuffer(codec, at as usize, &mut room);
                    if buffer.is_null() {
                        return Err("no input buffer".into());
                    }
                    let n = AMediaExtractor_readSampleData(extractor, buffer, room);
                    self.fed = n < 0;
                    let time = AMediaExtractor_getSampleTime(extractor).max(0) as u64;
                    let flags = if self.fed {
                        AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM
                    } else {
                        0
                    };
                    check(
                        AMediaCodec_queueInputBuffer(
                            codec,
                            at as usize,
                            0,
                            n.max(0) as usize,
                            time,
                            flags,
                        ),
                        "input",
                    )?;
                    AMediaExtractor_advance(extractor);
                }
            }
            let mut info = std::mem::zeroed::<AMediaCodecBufferInfo>();
            let at = AMediaCodec_dequeueOutputBuffer(codec, &mut info, WAIT_US);
            if at >= 0 {
                let mut room = 0;
                let buffer = AMediaCodec_getOutputBuffer(codec, at as usize, &mut room);
                if !buffer.is_null() && info.size > 0 {
                    let data = std::slice::from_raw_parts(
                        buffer.add(info.offset as usize),
                        info.size as usize,
                    );
                    let frames = data.chunks_exact(2 * self.source_channels);
                    let skip = self.skip_to.map_or(0, |to| {
                        let early = (to - info.presentationTimeUs).max(0) as u64;
                        (early * self.rate.max(0) as u64 / 1_000_000) as usize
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
                }
                AMediaCodec_releaseOutputBuffer(codec, at as usize, false);
                self.ended = info.flags & AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM != 0;
                Ok(true)
            } else if at == AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED as isize {
                let format = Format(AMediaCodec_getOutputFormat(codec));
                self.rate = format.int(c"sample-rate").unwrap_or(self.rate);
                self.source_channels = format
                    .int(c"channel-count")
                    .map_or(self.source_channels, |n| n.max(1) as usize);
                Ok(true)
            } else {
                Ok(false)
            }
        }
    }
}

impl Decoder for MediaNdk {
    fn rate(&self) -> u32 {
        self.rate.max(0) as u32
    }

    fn channels(&self) -> usize {
        self.source_channels.min(2)
    }

    fn read(&mut self, out: &mut Vec<i16>) -> Result<(), String> {
        out.clear();
        out.append(&mut self.held);
        let mut stalls = 0;
        while out.is_empty() && !self.ended {
            if self.pump(out)? {
                stalls = 0;
            } else {
                stalls += 1;
                if stalls > STALLS {
                    return Err("decoder stalled".into());
                }
            }
        }
        Ok(())
    }

    fn seek(&mut self, frame: u64) -> Result<(), String> {
        let to = (frame * 1_000_000 / self.rate.max(1) as u64) as i64;
        // SAFETY: both are live, and flushing returns every buffer to the codec.
        unsafe {
            check(
                AMediaExtractor_seekTo(
                    self.extractor.0,
                    (to - PREROLL_MS as i64 * 1000).max(0),
                    SeekMode::AMEDIAEXTRACTOR_SEEK_PREVIOUS_SYNC,
                ),
                "seek",
            )?;
            check(AMediaCodec_flush(self.codec.0), "flush")?;
        }
        self.held.clear();
        (self.fed, self.ended, self.skip_to) = (false, false, Some(to));
        Ok(())
    }
}
