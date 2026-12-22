use std::{ffi::c_void, ptr::NonNull};

use objc2_audio_toolbox::{
    AudioFileClose, AudioFileID, AudioFileOpenWithCallbacks, ExtAudioFileDispose,
    ExtAudioFileGetProperty, ExtAudioFileRead, ExtAudioFileRef, ExtAudioFileSetProperty,
    ExtAudioFileWrapAudioFileID, kExtAudioFileProperty_ClientDataFormat,
    kExtAudioFileProperty_FileDataFormat,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, kAudioFormatFlagIsPacked,
    kAudioFormatFlagIsSignedInteger, kAudioFormatLinearPCM,
};

use super::{Decoded, MAX_RATE, webm};

const FRAMES: u32 = 8192;

unsafe extern "C-unwind" fn read(
    data: NonNull<c_void>,
    at: i64,
    count: u32,
    buffer: NonNull<c_void>,
    actual: NonNull<u32>,
) -> i32 {
    // SAFETY: `data` is the slice reference `decode` keeps alive until the file is closed.
    let bytes: &[u8] = unsafe { data.cast::<&[u8]>().as_ref() };
    let from = usize::try_from(at).unwrap_or(0).min(bytes.len());
    let n = (bytes.len() - from).min(count as usize);
    // SAFETY: Core Audio provides room for `count` bytes, and `n` is no larger.
    unsafe {
        buffer
            .cast::<u8>()
            .as_ptr()
            .copy_from_nonoverlapping(bytes[from..].as_ptr(), n);
        actual.write(n as u32);
    }
    0
}

unsafe extern "C-unwind" fn size(data: NonNull<c_void>) -> i64 {
    // SAFETY: as in `read`.
    let bytes: &[u8] = unsafe { data.cast::<&[u8]>().as_ref() };
    bytes.len() as i64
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

pub fn decode(bytes: &[u8]) -> Result<Decoded, String> {
    let caf = webm::is_webm(bytes)
        .then(|| webm::opus_to_caf(bytes).ok_or("unsupported WebM audio"))
        .transpose()?;
    let bytes: &[u8] = caf.as_deref().unwrap_or(bytes);
    // Sniffing misses some MP3 and ADTS streams, so those are hinted after it.
    let hints = [
        0,
        u32::from_be_bytes(*b"MPG3"),
        u32::from_be_bytes(*b"adts"),
    ];
    let mut status = 0;
    for hint in hints {
        let mut id: AudioFileID = std::ptr::null_mut();
        // SAFETY: `bytes` outlives `file`, which is dropped before this function returns.
        status = unsafe {
            AudioFileOpenWithCallbacks(
                NonNull::from(&bytes).cast(),
                Some(read),
                None,
                Some(size),
                None,
                hint,
                NonNull::from(&mut id),
            )
        };
        if status == 0 {
            return read_pcm(&File(id));
        }
    }
    Err(format!("not a readable audio file: {status}"))
}

fn read_pcm(file: &File) -> Result<Decoded, String> {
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
    let mut samples = Vec::new();
    let mut block = vec![0i16; (FRAMES * channels) as usize];
    loop {
        let mut frames = FRAMES;
        let mut list = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: channels,
                mDataByteSize: FRAMES * 2 * channels,
                mData: block.as_mut_ptr().cast(),
            }],
        };
        // SAFETY: the one buffer holds `FRAMES` interleaved frames of the client format.
        check(
            unsafe {
                ExtAudioFileRead(ext.0, NonNull::from(&mut frames), NonNull::from(&mut list))
            },
            "read",
        )?;
        if frames == 0 {
            break;
        }
        samples.extend_from_slice(&block[..(frames * channels) as usize]);
    }
    Ok(Decoded {
        samples,
        rate,
        channels: channels as usize,
    })
}
