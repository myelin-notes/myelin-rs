use std::{
    collections::VecDeque,
    io::{ErrorKind, Read},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread,
    time::Duration,
};

use myelin_core::code::Stream;

use super::{Poll, RawItem};

const POLL_INTERVAL: Duration = Duration::from_millis(50);
const RING_CAP: usize = 10_000;
const MAX_LINE_BYTES: usize = 8 * 1024;
// A Plotly figure inlines ~5 MB of plotly.js.
const MAX_DISPLAY_BYTES: usize = 32 * 1024 * 1024;
const RING_MAX_BYTES: usize = 256 * 1024 * 1024;
/// Written by python_bootstrap.py: `PREFIX <json bundle> BEL`.
pub const DISPLAY_PREFIX: &[u8] = b"\x1b]myelin;";
const DISPLAY_SUFFIX: u8 = 0x07;
const POLL_MAX_LINES: usize = 2_000;
const POLL_MAX_BYTES: usize = 256 * 1024;

pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
}

pub struct RunPlan {
    pub source_filename: &'static str,
    pub support_files: Vec<(&'static str, &'static str)>,
    /// Tried in order; the first compiler on PATH wins. Empty for interpreted languages.
    pub build: Vec<CommandSpec>,
    pub run: CommandSpec,
}

fn spec(program: &str, args: &[&str]) -> CommandSpec {
    CommandSpec { program: program.into(), args: args.iter().map(|a| (*a).into()).collect() }
}

fn gnu_compile(program: &str, source: &str, bin: &str) -> CommandSpec {
    spec(program, &[source, "-o", bin])
}

// MSVC names its output with `/Fe:`; on other platforms `cl` is just NotFound and skipped.
fn msvc_compile(source: &str, bin: &str) -> CommandSpec {
    spec("cl", &[source, &format!("/Fe:{bin}")])
}

/// `language` is a canonical name; aliases are resolved by `myelin_core::code::canonicalize`.
pub fn resolve_plan(language: &str, dir: &Path) -> Option<RunPlan> {
    let join = |name: &str| dir.join(name).to_string_lossy().to_string();
    let bin = join(&format!("main{}", std::env::consts::EXE_SUFFIX));
    let interpreted = |file: &'static str, program: &str, args: &[&str]| {
        let path = join(file);
        let args: Vec<&str> = args.iter().copied().chain([path.as_str()]).collect();
        RunPlan { source_filename: file, support_files: vec![], build: vec![], run: spec(program, &args) }
    };
    let compiled = |file: &'static str, build: Vec<CommandSpec>| RunPlan { source_filename: file, support_files: vec![], build, run: spec(&bin, &[]) };
    Some(match language.to_ascii_lowercase().as_str() {
        "python" => RunPlan {
            support_files: vec![("_myelin_boot.py", include_str!("python_bootstrap.py"))],
            run: spec(if cfg!(windows) { "python" } else { "python3" }, &[&join("_myelin_boot.py"), &join("main.py")]),
            ..interpreted("main.py", "", &[])
        },
        "javascript" => interpreted("main.js", "node", &[]),
        "typescript" => interpreted("main.ts", "node", &[]),
        "ruby" => interpreted("main.rb", "ruby", &[]),
        "bash" => interpreted("main.sh", "bash", &[]),
        "go" => interpreted("main.go", "go", &["run"]),
        "rust" => compiled("main.rs", vec![gnu_compile("rustc", &join("main.rs"), &bin)]),
        "c" => {
            let src = join("main.c");
            compiled("main.c", vec![gnu_compile("cc", &src, &bin), gnu_compile("clang", &src, &bin), gnu_compile("gcc", &src, &bin), msvc_compile(&src, &bin)])
        }
        "cpp" => {
            let src = join("main.cpp");
            compiled("main.cpp", vec![gnu_compile("c++", &src, &bin), gnu_compile("clang++", &src, &bin), gnu_compile("g++", &src, &bin), msvc_compile(&src, &bin)])
        }
        _ => return None,
    })
}

enum Status {
    Running,
    Done { exit_code: Option<i32>, error: Option<String> },
}

/// `total` is the cursor space: items ever produced, of which the newest `items.len()` (holding `bytes`) are retained.
/// `Done` is set only after both pipes hit EOF, so a poll that sees it knows no more lines are coming.
pub struct RunBuffer {
    items: VecDeque<RawItem>,
    total: u64,
    bytes: usize,
    status: Status,
}

impl Default for RunBuffer {
    fn default() -> Self {
        Self { items: VecDeque::new(), total: 0, bytes: 0, status: Status::Running }
    }
}

impl RunBuffer {
    fn push(&mut self, item: RawItem) {
        let size = item.byte_len();
        while self.items.len() == RING_CAP || (!self.items.is_empty() && self.bytes + size > RING_MAX_BYTES) {
            self.bytes -= self.items.pop_front().expect("non-empty").byte_len();
        }
        self.bytes += size;
        self.items.push_back(item);
        self.total += 1;
    }

    pub fn poll(&self, cursor: u64) -> Poll {
        let oldest = self.total - self.items.len() as u64;
        let start = cursor.clamp(oldest, self.total);
        // The byte cap is checked before each push, so a single oversized display still goes out alone.
        let mut items = Vec::new();
        let mut bytes = 0;
        let mut index = (start - oldest) as usize;
        while index < self.items.len() && items.len() < POLL_MAX_LINES && bytes < POLL_MAX_BYTES {
            let item = match &self.items[index] {
                RawItem::Line { stream, text } => RawItem::Line { stream: *stream, text: text.clone() },
                RawItem::Display { bundle } => RawItem::Display { bundle: bundle.clone() },
            };
            bytes += item.byte_len();
            items.push(item);
            index += 1;
        }
        let (finished, exit_code, error) = match &self.status {
            Status::Running => (false, None, None),
            Status::Done { exit_code, error } => (true, *exit_code, error.clone()),
        };
        Poll { items, next_cursor: oldest + index as u64, skipped: start.saturating_sub(cursor), finished, exit_code, error }
    }
}

fn lock(b: &Mutex<RunBuffer>) -> std::sync::MutexGuard<'_, RunBuffer> {
    b.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A running or finished execution; dropping it cancels the process if it is still running.
pub struct Run {
    buffer: Arc<Mutex<RunBuffer>>,
    cancel: Arc<AtomicBool>,
}

impl Run {
    pub fn poll(&self, cursor: u64) -> Poll {
        lock(&self.buffer).poll(cursor)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Relaxed);
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.cancel();
    }
}

static NEXT: AtomicU64 = AtomicU64::new(0);

pub fn start(language: &str, source: &str) -> Result<Run, String> {
    let id = format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed));
    let dir = std::env::temp_dir().join("myelin-run").join(id);
    let Some(plan) = resolve_plan(language, &dir) else {
        return Err(format!("Cannot run '{language}' — unsupported language."));
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("create run dir: {e}"))?;
    std::fs::write(dir.join(plan.source_filename), source).map_err(|e| format!("write source: {e}"))?;
    for (name, contents) in &plan.support_files {
        std::fs::write(dir.join(name), contents).map_err(|e| format!("write {name}: {e}"))?;
    }
    let run = Run { buffer: Arc::default(), cancel: Arc::default() };
    let (buffer, cancel) = (run.buffer.clone(), run.cancel.clone());
    thread::spawn(move || {
        let result = run_to_completion(&dir, &plan, &cancel, &buffer);
        let _ = std::fs::remove_dir_all(&dir);
        lock(&buffer).status = match result {
            Ok(exit_code) => Status::Done { exit_code, error: None },
            Err(error) => Status::Done { exit_code: None, error: Some(error) },
        };
    });
    Ok(run)
}

fn run_to_completion(dir: &Path, plan: &RunPlan, cancel: &AtomicBool, buffer: &Arc<Mutex<RunBuffer>>) -> Result<Option<i32>, String> {
    if !plan.build.is_empty() {
        let Some(output) = try_build(dir, &plan.build)? else {
            let names = plan.build.iter().map(|c| c.program.as_str()).collect::<Vec<_>>().join(", ");
            return Err(format!("No compiler found — install one of: {names}."));
        };
        for line in String::from_utf8_lossy(&output.stderr).lines() {
            lock(buffer).push(RawItem::Line { stream: Stream::Stderr, text: line.to_string() });
        }
        if !output.status.success() {
            return Ok(output.status.code());
        }
    }

    let mut child = Command::new(&plan.run.program)
        .args(&plan.run.args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| spawn_error(&plan.run.program, e))?;
    let out = child.stdout.take().expect("stdout piped");
    let err = child.stderr.take().expect("stderr piped");
    let (b1, b2) = (buffer.clone(), buffer.clone());
    let readers = [thread::spawn(move || drain_reader(out, Stream::Stdout, &b1)), thread::spawn(move || drain_reader(err, Stream::Stderr, &b2))];

    let code = loop {
        if let Some(status) = child.try_wait().map_err(|e| format!("poll process: {e}"))? {
            break status.code();
        }
        if cancel.load(Relaxed) {
            let _ = child.kill();
            break child.wait().map_err(|e| format!("wait after kill: {e}"))?.code();
        }
        thread::sleep(POLL_INTERVAL);
    };
    // A poll that sees Done must be able to trust that no more lines are coming.
    for r in readers {
        let _ = r.join();
    }
    Ok(code)
}

fn try_build(dir: &Path, candidates: &[CommandSpec]) -> Result<Option<std::process::Output>, String> {
    for spec in candidates {
        match Command::new(&spec.program).args(&spec.args).current_dir(dir).output() {
            Ok(output) => return Ok(Some(output)),
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(spawn_error(&spec.program, e)),
        }
    }
    Ok(None)
}

fn spawn_error(program: &str, error: std::io::Error) -> String {
    if error.kind() == ErrorKind::NotFound {
        format!("`{program}` not found — install it to run this block.")
    } else {
        format!("failed to start `{program}`: {error}")
    }
}

/// Reads a pipe to EOF at full speed so the child never blocks on a slow consumer; the ring drops the oldest instead.
/// Splits on `\r` as well as `\n` so progress bars stream, and turns stdout lines carrying the display marker into `Display` items.
pub fn drain_reader(mut reader: impl Read, stream: Stream, buffer: &Mutex<RunBuffer>) {
    let mut chunk = vec![0u8; 16 * 1024];
    let mut pending: Vec<u8> = Vec::new();
    let mut truncated = false;
    let mut last_was_cr = false;
    loop {
        let read = match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &byte in &chunk[..read] {
            if byte == b'\n' && last_was_cr {
                last_was_cr = false;
                continue;
            }
            last_was_cr = byte == b'\r';
            if byte == b'\n' || byte == b'\r' {
                lock(buffer).push(finish_item(stream, &mut pending, &mut truncated));
            } else if !truncated {
                if pending.len() >= line_limit(stream, &pending) {
                    truncated = true;
                } else {
                    pending.push(byte);
                }
            }
        }
    }
    if !pending.is_empty() || truncated {
        lock(buffer).push(finish_item(stream, &mut pending, &mut truncated));
    }
}

fn is_display(stream: Stream, pending: &[u8]) -> bool {
    stream == Stream::Stdout && pending.starts_with(DISPLAY_PREFIX)
}

fn line_limit(stream: Stream, pending: &[u8]) -> usize {
    if is_display(stream, pending) { MAX_DISPLAY_BYTES } else { MAX_LINE_BYTES }
}

fn finish_item(stream: Stream, pending: &mut Vec<u8>, truncated: &mut bool) -> RawItem {
    let item = if is_display(stream, pending) {
        match (*truncated, &pending[DISPLAY_PREFIX.len()..]) {
            (false, [json @ .., DISPLAY_SUFFIX]) => RawItem::Display { bundle: String::from_utf8_lossy(json).into_owned() },
            _ => RawItem::Line {
                stream: Stream::Stderr,
                text: format!("[display output dropped: over {} MB or malformed]", MAX_DISPLAY_BYTES / (1024 * 1024)),
            },
        }
    } else {
        let mut text = String::from_utf8_lossy(pending).into_owned();
        if *truncated {
            text.push_str(" … [truncated]");
        }
        RawItem::Line { stream, text }
    };
    pending.clear();
    *truncated = false;
    item
}
