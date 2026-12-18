use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::Duration,
};

use ring::digest;

use crate::prefs::Prefs;

pub const TRANSCRIPTION_MODEL: &str = "transcription-model";
pub const PLAN: &str = "plan";
const MODELS_DIR: &str = "transcription-models";
const PROGRESS_STEP_BYTES: u64 = 1 << 20;
// Pinned so the hashes below keep matching what the URL serves.
const HF_REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

pub struct Model {
    pub id: &'static str,
    /// `None` for the model bundled into the binary.
    pub file: Option<ModelSpec>,
    desktop_only: bool,
}

pub struct ModelSpec {
    pub file: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
}

const MODELS: &[Model] = &[
    Model {
        id: "base",
        file: None,
        desktop_only: false,
    },
    Model {
        id: "small",
        file: Some(ModelSpec {
            file: "ggml-small-q5_1.bin",
            sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
            bytes: 190_085_487,
        }),
        desktop_only: false,
    },
    Model {
        id: "large-v3-turbo",
        file: Some(ModelSpec {
            file: "ggml-large-v3-turbo-q5_0.bin",
            sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
            bytes: 574_041_195,
        }),
        desktop_only: true,
    },
];

pub fn available() -> impl Iterator<Item = &'static Model> {
    MODELS
        .iter()
        .filter(|m| !(cfg!(any(target_os = "ios", target_os = "android")) && m.desktop_only))
}

fn dir() -> Option<PathBuf> {
    platform_adapter::app_data_dir().map(|d| d.join(MODELS_DIR))
}

impl Model {
    /// `None` for the bundled model or one not downloaded.
    pub fn path(&self) -> Option<PathBuf> {
        let path = dir()?.join(self.file.as_ref()?.file);
        path.is_file().then_some(path)
    }

    pub fn is_ready(&self) -> bool {
        self.file.is_none() || self.path().is_some()
    }
}

pub fn delete(spec: &ModelSpec) -> Result<(), String> {
    let path = dir().ok_or("no app data directory")?.join(spec.file);
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("delete {}: {e}", spec.file))
        }
        _ => Ok(()),
    }
}

pub fn is_pro(prefs: &Prefs) -> bool {
    cfg!(debug_assertions) || prefs.get::<String>(PLAN).as_deref() == Some("pro")
}

/// The model transcription uses: the pref when pro and still on disk, else the bundled one.
pub fn effective(prefs: &Prefs) -> &'static Model {
    let selected = prefs.get::<String>(TRANSCRIPTION_MODEL);
    let pick = selected
        .and_then(|id| available().find(|m| m.id == id))
        .filter(|m| is_pro(prefs) && m.is_ready());
    pick.unwrap_or(&MODELS[0])
}

pub fn apply(prefs: &Prefs) {
    editor::set_transcription_model(effective(prefs).path());
}

/// `Ok(false)` when cancelled.
pub fn download(
    spec: &ModelSpec,
    cancel: &AtomicBool,
    progress: impl FnMut(u64),
) -> Result<bool, String> {
    crate::sync::install_provider();
    let dir = dir().ok_or("no app data directory")?;
    // ponytail: ureq 3 has no per-read stall timeout; only the wait for response headers is bounded (120s), so a stall mid-body hangs until the socket errors.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(120)))
        .build()
        .into();
    let url = format!(
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/{HF_REVISION}/{}",
        spec.file
    );
    let response = agent
        .get(&url)
        .call()
        .map_err(|e| format!("download {}: {e}", spec.file))?;
    install(
        response.into_body().into_reader(),
        &dir,
        spec,
        cancel,
        progress,
    )
}

/// Streams `src` into `<file>.part`, renames it into place only once size and sha256 match, and never leaves the part behind.
pub fn install(
    src: impl Read,
    dir: &Path,
    spec: &ModelSpec,
    cancel: &AtomicBool,
    progress: impl FnMut(u64),
) -> Result<bool, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create models dir: {e}"))?;
    let part = dir.join(format!("{}.part", spec.file));
    let result = fetch(src, &part, spec, cancel, progress).and_then(|done| {
        if done {
            std::fs::rename(&part, dir.join(spec.file))
                .map_err(|e| format!("install {}: {e}", spec.file))?;
        }
        Ok(done)
    });
    if !matches!(result, Ok(true)) {
        let _ = std::fs::remove_file(&part);
    }
    result
}

fn fetch(
    mut src: impl Read,
    part: &Path,
    spec: &ModelSpec,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<bool, String> {
    let write_err = |e: std::io::Error| format!("write {}: {e}", spec.file);
    let mut file = std::fs::File::create(part).map_err(write_err)?;
    let mut hash = digest::Context::new(&digest::SHA256);
    let (mut buf, mut received, mut reported) = (vec![0u8; 64 * 1024], 0u64, 0u64);
    loop {
        let n = src
            .read(&mut buf)
            .map_err(|e| format!("download {}: {e}", spec.file))?;
        if n == 0 {
            break;
        }
        if cancel.load(Relaxed) {
            return Ok(false);
        }
        file.write_all(&buf[..n]).map_err(write_err)?;
        hash.update(&buf[..n]);
        received += n as u64;
        if received - reported >= PROGRESS_STEP_BYTES {
            reported = received;
            progress(received);
        }
    }
    file.sync_all().map_err(write_err)?;
    let sha: String = hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if received != spec.bytes || sha != spec.sha256 {
        return Err(format!("downloaded {} failed verification", spec.file));
    }
    Ok(true)
}
