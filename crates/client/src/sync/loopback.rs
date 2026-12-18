use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use futures::channel::oneshot;

pub const CALLBACK_PATH: &str = "/oauth/callback";
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_REQUEST: usize = 8 * 1024;

/// Captures GitHub's redirect to `http://127.0.0.1:<port>/oauth/callback`; dropping it closes the port.
pub struct Loopback {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    received: Mutex<Option<oneshot::Receiver<String>>>,
}

/// The request target when this is the redirect: a GET of the callback path carrying `code` or `error`.
/// Anything else (favicon probes, stray local connections) must not end the wait.
pub fn callback_target(request_line: &str) -> Option<&str> {
    let mut parts = request_line.split(' ');
    let (method, target) = (parts.next()?, parts.next()?);
    let (path, query) = target.split_once('?')?;
    let carries = |k: &str| {
        query
            .split('&')
            .any(|p| p.split_once('=').map_or(p, |(key, _)| key) == k)
    };
    (method == "GET" && path == CALLBACK_PATH && (carries("code") || carries("error")))
        .then_some(target)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn page(title: &str, message: &str) -> String {
    let (title, message) = (escape(title), escape(message));
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title}</title></head><body style=\"margin:0;display:grid;place-items:center;min-height:100vh;\
         font-family:system-ui,-apple-system,Segoe UI,sans-serif;background:#0f0f11;color:#f4f4f5\">\
         <main style=\"text-align:center;padding:2rem\"><h1 style=\"font-size:1.25rem;font-weight:600;margin:0 0 .5rem\">{title}</h1>\
         <p style=\"margin:0;opacity:.65;font-size:.875rem\">{message}</p></main></body></html>"
    )
}

fn reply(stream: &mut TcpStream, status: &str, body: &str) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream
        .write_all(head.as_bytes())
        .and_then(|_| stream.write_all(body.as_bytes()));
}

fn serve(stream: &mut TcpStream, page: &str) -> Option<String> {
    stream.set_read_timeout(Some(READ_TIMEOUT)).ok()?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    // Read the whole head, so closing the socket never resets a connection with unread bytes.
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < MAX_REQUEST {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let target = text
        .lines()
        .next()
        .and_then(callback_target)
        .map(str::to_owned);
    match &target {
        Some(_) => reply(stream, "200 OK", page),
        None => reply(stream, "404 Not Found", ""),
    }
    target
}

impl Loopback {
    /// Binds an ephemeral port, since GitHub accepts any port for a `127.0.0.1` redirect.
    pub fn start(title: &str, message: &str) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let addr = listener.local_addr()?;
        let (tx, rx) = oneshot::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (page, stopped) = (page(title, message), stop.clone());
        thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(mut stream) = stream else { continue };
                if let Some(target) = serve(&mut stream, &page) {
                    let _ = tx.send(format!("http://{addr}{target}"));
                    return;
                }
            }
        });
        Ok(Self {
            addr,
            stop,
            received: Mutex::new(Some(rx)),
        })
    }

    pub fn redirect_uri(&self) -> String {
        format!("http://{}{CALLBACK_PATH}", self.addr)
    }

    /// The full redirect URL; taken once. Errors if the listener stopped first.
    pub fn received(&self) -> Option<oneshot::Receiver<String>> {
        self.received.lock().unwrap().take()
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wakes the blocked accept so the thread exits.
        let _ = TcpStream::connect(self.addr);
    }
}
