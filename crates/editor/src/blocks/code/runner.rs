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
    CommandSpec {
        program: program.into(),
        args: args.iter().map(|a| (*a).into()).collect(),
    }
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
        RunPlan {
            source_filename: file,
            support_files: vec![],
            build: vec![],
            run: spec(program, &args),
        }
    };
    let compiled = |file: &'static str, build: Vec<CommandSpec>| RunPlan {
        source_filename: file,
        support_files: vec![],
        build,
        run: spec(&bin, &[]),
    };
    Some(match language.to_ascii_lowercase().as_str() {
        "python" => RunPlan {
            support_files: vec![("_myelin_boot.py", include_str!("python_bootstrap.py"))],
            run: spec(
                if cfg!(windows) { "python" } else { "python3" },
                &[&join("_myelin_boot.py"), &join("main.py")],
            ),
            ..interpreted("main.py", "", &[])
        },
        "javascript" => interpreted("main.js", "node", &[]),
        "typescript" => interpreted("main.ts", "node", &[]),
        "ruby" => interpreted("main.rb", "ruby", &[]),
        "bash" => interpreted("main.sh", "bash", &[]),
        "go" => interpreted("main.go", "go", &["run"]),
        "rust" => compiled(
            "main.rs",
            vec![gnu_compile("rustc", &join("main.rs"), &bin)],
        ),
        "c" => {
            let src = join("main.c");
            compiled(
                "main.c",
                vec![
                    gnu_compile("cc", &src, &bin),
                    gnu_compile("clang", &src, &bin),
                    gnu_compile("gcc", &src, &bin),
                    msvc_compile(&src, &bin),
                ],
            )
        }
        "cpp" => {
            let src = join("main.cpp");
            compiled(
                "main.cpp",
                vec![
                    gnu_compile("c++", &src, &bin),
                    gnu_compile("clang++", &src, &bin),
                    gnu_compile("g++", &src, &bin),
                    msvc_compile(&src, &bin),
                ],
            )
        }
        _ => return None,
    })
}

enum Status {
    Running,
    Done {
        exit_code: Option<i32>,
        error: Option<String>,
    },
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
        Self {
            items: VecDeque::new(),
            total: 0,
            bytes: 0,
            status: Status::Running,
        }
    }
}

impl RunBuffer {
    fn push(&mut self, item: RawItem) {
        let size = item.byte_len();
        while self.items.len() == RING_CAP
            || (!self.items.is_empty() && self.bytes + size > RING_MAX_BYTES)
        {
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
        while index < self.items.len() && items.len() < POLL_MAX_LINES && bytes < POLL_MAX_BYTES
        {
            let item = self.items[index].clone();
            bytes += item.byte_len();
            items.push(item);
            index += 1;
        }
        let (finished, exit_code, error) = match &self.status {
            Status::Running => (false, None, None),
            Status::Done { exit_code, error } => (true, *exit_code, error.clone()),
        };
        Poll {
            items,
            next_cursor: oldest + index as u64,
            skipped: start.saturating_sub(cursor),
            finished,
            exit_code,
            error,
        }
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
    #[cfg(all(test, unix))]
    pub(super) fn cancellation_flag(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }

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
    std::fs::write(dir.join(plan.source_filename), source)
        .map_err(|e| format!("write source: {e}"))?;
    for (name, contents) in &plan.support_files {
        std::fs::write(dir.join(name), contents).map_err(|e| format!("write {name}: {e}"))?;
    }
    let run = Run {
        buffer: Arc::default(),
        cancel: Arc::default(),
    };
    let (buffer, cancel) = (run.buffer.clone(), run.cancel.clone());
    thread::spawn(move || {
        let result = run_to_completion(&dir, &plan, &cancel, &buffer);
        let _ = std::fs::remove_dir_all(&dir);
        lock(&buffer).status = match result {
            Ok(exit_code) => Status::Done {
                exit_code,
                error: None,
            },
            Err(error) => Status::Done {
                exit_code: None,
                error: Some(error),
            },
        };
    });
    Ok(run)
}

fn run_to_completion(
    dir: &Path,
    plan: &RunPlan,
    cancel: &AtomicBool,
    buffer: &Arc<Mutex<RunBuffer>>,
) -> Result<Option<i32>, String> {
    if !plan.build.is_empty() {
        let Some(status) = run_stage(dir, &plan.build, true, cancel, buffer)? else {
            return Ok(None);
        };
        if !status.success() {
            return Ok(status.code());
        }
    }
    Ok(
        run_stage(dir, std::slice::from_ref(&plan.run), false, cancel, buffer)?
            .and_then(|status| status.code()),
    )
}

fn run_stage(
    dir: &Path,
    candidates: &[CommandSpec],
    building: bool,
    cancel: &AtomicBool,
    buffer: &Arc<Mutex<RunBuffer>>,
) -> Result<Option<std::process::ExitStatus>, String> {
    for spec in candidates {
        if cancel.load(Relaxed) {
            return Ok(None);
        }
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(
            &mut command,
            windows::Win32::System::Threading::CREATE_SUSPENDED.0,
        );
        let child = match command.spawn() {
            Ok(child) => child,
            Err(e) if building && e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(spawn_error(&spec.program, e)),
        };
        return supervise(child, cancel, buffer).map(Some);
    }
    let names = candidates
        .iter()
        .map(|c| c.program.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!("No compiler found — install one of: {names}."))
}

fn supervise(
    mut child: std::process::Child,
    cancel: &AtomicBool,
    buffer: &Arc<Mutex<RunBuffer>>,
) -> Result<std::process::ExitStatus, String> {
    #[cfg(windows)]
    let job = attach_job(&child).map_err(|error| {
        let _ = child.kill();
        let _ = child.wait();
        format!("create process job: {error}")
    })?;
    let out = child.stdout.take().expect("stdout piped");
    let err = child.stderr.take().expect("stderr piped");
    let (b1, b2) = (buffer.clone(), buffer.clone());
    let readers = [
        thread::spawn(move || drain_reader(out, Stream::Stdout, &b1)),
        thread::spawn(move || drain_reader(err, Stream::Stderr, &b2)),
    ];

    let result = loop {
        match child.try_wait() {
            Ok(None) if !cancel.load(Relaxed) => thread::sleep(POLL_INTERVAL),
            result => break result,
        }
    };
    // Even a successful command may leave descendants holding the pipes open.
    #[cfg(unix)]
    unsafe {
        libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
    }
    #[cfg(windows)]
    unsafe {
        let _ = windows::Win32::System::JobObjects::TerminateJobObject(*job, 1);
    }
    let status = match result {
        Ok(Some(status)) => Ok(status),
        other => {
            let _ = child.kill();
            let waited = child.wait();
            other.and(waited)
        }
    };
    for reader in readers {
        let _ = reader.join();
    }
    status.map_err(|e| format!("wait for process: {e}"))
}

// Spawn suspended so even short-lived launchers cannot create children outside the job.
// std::process closes the primary thread handle, so locate it while the process is suspended.
#[cfg(windows)]
fn attach_job(
    child: &std::process::Child,
) -> windows::core::Result<windows::core::Owned<windows::Win32::Foundation::HANDLE>> {
    use std::os::windows::io::AsRawHandle;
    use windows::{
        Win32::{
            Foundation::HANDLE,
            System::{
                Diagnostics::ToolHelp::{
                    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                    Thread32Next,
                },
                JobObjects::{AssignProcessToJobObject, CreateJobObjectW},
                Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME},
            },
        },
        core::{Owned, PCWSTR},
    };
    unsafe {
        let job = Owned::new(CreateJobObjectW(None, PCWSTR::null())?);
        AssignProcessToJobObject(*job, HANDLE(child.as_raw_handle()))?;
        let snapshot = Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)?);
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        Thread32First(*snapshot, &mut entry)?;
        while entry.th32OwnerProcessID != child.id() {
            Thread32Next(*snapshot, &mut entry)?;
        }
        let thread = Owned::new(OpenThread(
            THREAD_SUSPEND_RESUME,
            false,
            entry.th32ThreadID,
        )?);
        if ResumeThread(*thread) == u32::MAX {
            return Err(windows::core::Error::from_thread());
        }
        Ok(job)
    }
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
    if is_display(stream, pending) {
        MAX_DISPLAY_BYTES
    } else {
        MAX_LINE_BYTES
    }
}

fn finish_item(stream: Stream, pending: &mut Vec<u8>, truncated: &mut bool) -> RawItem {
    let item = if is_display(stream, pending) {
        match (*truncated, &pending[DISPLAY_PREFIX.len()..]) {
            (false, [json @ .., DISPLAY_SUFFIX]) => RawItem::Display {
                bundle: String::from_utf8_lossy(json).into_owned(),
            },
            _ => RawItem::Line {
                stream: Stream::Stderr,
                text: format!(
                    "[display output dropped: over {} MB or malformed]",
                    MAX_DISPLAY_BYTES / (1024 * 1024)
                ),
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Instant;

    fn shell_plan(build: Vec<CommandSpec>, script: &str) -> RunPlan {
        RunPlan {
            source_filename: "main.sh",
            support_files: vec![],
            build,
            run: spec("sh", &["-c", script]),
        }
    }

    #[test]
    fn compiler_streams_bounded_output_and_can_be_cancelled() {
        let plan = shell_plan(
            vec![spec(
                "sh",
                &["-c", "printf '%10000s\\n' x >&2; sleep 30; echo done"],
            )],
            "echo ran",
        );
        let buffer = Arc::default();
        let cancel = AtomicBool::default();
        thread::scope(|scope| {
            let worker =
                scope.spawn(|| run_to_completion(Path::new("."), &plan, &cancel, &buffer));
            let start = Instant::now();
            while lock(&buffer).total == 0 && start.elapsed() < Duration::from_secs(3) {
                thread::sleep(POLL_INTERVAL);
            }
            cancel.store(true, Relaxed);
            assert_eq!(worker.join().unwrap().unwrap(), None);
            assert!(start.elapsed() < Duration::from_secs(5));
            assert!(
                matches!(lock(&buffer).poll(0).items.as_slice(), [RawItem::Line { stream: Stream::Stderr, text }] if text.ends_with("[truncated]"))
            );
        });
    }

    #[test]
    fn cancelled_stage_does_not_spawn() {
        let plan = shell_plan(vec![], "echo ran");
        let buffer = Arc::default();
        assert_eq!(
            run_to_completion(Path::new("."), &plan, &AtomicBool::new(true), &buffer).unwrap(),
            None
        );
        assert_eq!(lock(&buffer).total, 0);
    }

    #[test]
    fn background_child_cannot_hold_pipes_open_after_success() {
        let plan = shell_plan(vec![], "sleep 30 & echo done");
        let start = Instant::now();
        assert_eq!(
            run_to_completion(
                Path::new("."),
                &plan,
                &AtomicBool::default(),
                &Arc::default()
            )
            .unwrap(),
            Some(0)
        );
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
