use std::{
    ffi::CStr,
    fs::File,
    io::Write,
    os::fd::{AsRawFd, FromRawFd},
};

use ndk_sys::*;

use super::Decoded;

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

pub fn decode(bytes: &[u8]) -> Result<Decoded, String> {
    let file = memory_file(bytes)?;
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
        drain(&extractor, &codec, &format)
    }
}

/// # Safety
/// `codec` is started on the extractor's selected track.
unsafe fn drain(
    extractor: &Extractor,
    codec: &Codec,
    input: &Format,
) -> Result<Decoded, String> {
    let mut rate = input.int(c"sample-rate").unwrap_or(0);
    let mut source_channels = input.int(c"channel-count").unwrap_or(1).max(1) as usize;
    let mut samples = Vec::new();
    let (mut fed, mut stalls) = (false, 0);
    loop {
        // SAFETY: buffer indices and sizes are the codec's own, used before the buffer is returned.
        unsafe {
            if !fed {
                let at = AMediaCodec_dequeueInputBuffer(codec.0, WAIT_US);
                if at >= 0 {
                    let mut room = 0;
                    let buffer = AMediaCodec_getInputBuffer(codec.0, at as usize, &mut room);
                    if buffer.is_null() {
                        return Err("no input buffer".into());
                    }
                    let n = AMediaExtractor_readSampleData(extractor.0, buffer, room);
                    fed = n < 0;
                    let time = AMediaExtractor_getSampleTime(extractor.0).max(0) as u64;
                    let flags = if fed {
                        AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM
                    } else {
                        0
                    };
                    check(
                        AMediaCodec_queueInputBuffer(
                            codec.0,
                            at as usize,
                            0,
                            n.max(0) as usize,
                            time,
                            flags,
                        ),
                        "input",
                    )?;
                    AMediaExtractor_advance(extractor.0);
                }
            }
            let mut info = std::mem::zeroed::<AMediaCodecBufferInfo>();
            let at = AMediaCodec_dequeueOutputBuffer(codec.0, &mut info, WAIT_US);
            if at >= 0 {
                stalls = 0;
                let mut room = 0;
                let buffer = AMediaCodec_getOutputBuffer(codec.0, at as usize, &mut room);
                if !buffer.is_null() && info.size > 0 {
                    let data = std::slice::from_raw_parts(
                        buffer.add(info.offset as usize),
                        info.size as usize,
                    );
                    for frame in data.chunks_exact(2 * source_channels) {
                        samples.extend(
                            frame
                                .chunks_exact(2)
                                .take(2)
                                .map(|s| i16::from_le_bytes([s[0], s[1]])),
                        );
                    }
                }
                AMediaCodec_releaseOutputBuffer(codec.0, at as usize, false);
                if info.flags & AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM != 0 {
                    break;
                }
            } else if at == AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED as isize {
                let format = Format(AMediaCodec_getOutputFormat(codec.0));
                rate = format.int(c"sample-rate").unwrap_or(rate);
                source_channels = format
                    .int(c"channel-count")
                    .map_or(source_channels, |n| n.max(1) as usize);
            } else {
                stalls += 1;
                if stalls > STALLS {
                    return Err("decoder stalled".into());
                }
            }
        }
    }
    if rate <= 0 {
        return Err("unknown sample rate".into());
    }
    Ok(Decoded {
        samples,
        rate: rate as u32,
        channels: source_channels.min(2),
    })
}
