use futures::channel::mpsc::UnboundedSender;
use serde_json::{Value, json};
use std::io::Read;
use std::sync::mpsc;
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server};

pub fn port() -> u16 {
    std::env::var("MYELIN_AUTOMATION_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(3847)
}

const MAX_BODY: u64 = 1 << 20;
const TOOL_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Job {
    pub tool: String,
    pub args: Value,
    pub reply: mpsc::Sender<Result<Vec<Value>, String>>,
}

pub fn spawn(jobs: UnboundedSender<Job>, tools: Value) -> std::io::Result<()> {
    let addr = format!("127.0.0.1:{}", port());
    let server = Server::http(addr.as_str()).map_err(std::io::Error::other)?;
    std::thread::Builder::new().name("automation-http".into()).spawn(move || {
        for request in server.incoming_requests() {
            handle(request, &jobs, &tools);
        }
    })?;
    Ok(())
}

fn handle(mut request: Request, jobs: &UnboundedSender<Job>, tools: &Value) {
    let port = port();
    let local_host = request.headers().iter().any(|h| {
        h.field.equiv("Host") && [format!("127.0.0.1:{port}"), format!("localhost:{port}")].contains(&h.value.as_str().to_string())
    });
    let has_origin = request.headers().iter().any(|h| h.field.equiv("Origin"));
    if !local_host || has_origin {
        return respond(request, 403, "forbidden");
    }
    if request.url() != "/mcp" || *request.method() != Method::Post {
        return respond(request, 405, "POST /mcp only");
    }
    let mut body = String::new();
    if request.as_reader().take(MAX_BODY + 1).read_to_string(&mut body).is_err() || body.len() as u64 > MAX_BODY {
        return respond(request, 413, "body too large or not utf-8");
    }
    let reply = match serde_json::from_str::<Value>(&body) {
        Ok(msg) => dispatch(&msg, jobs, tools),
        Err(e) => Some(error(Value::Null, -32700, &format!("parse error: {e}"))),
    };
    match reply {
        Some(v) => respond_json(request, &v),
        None => respond(request, 202, ""),
    }
}

fn dispatch(msg: &Value, jobs: &UnboundedSender<Job>, tools: &Value) -> Option<Value> {
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        return Some(error(msg.get("id").cloned().unwrap_or(Value::Null), -32600, "invalid request"));
    };
    let id = msg.get("id").cloned()?;
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or("2025-03-26"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "myelin-ui", "version": "0.1.0" },
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools }),
        "tools/call" => {
            let Some(tool) = params.get("name").and_then(Value::as_str) else {
                return Some(error(id, -32602, "missing tool name"));
            };
            let (reply, rx) = mpsc::channel();
            let job = Job { tool: tool.into(), args: params.get("arguments").cloned().unwrap_or_else(|| json!({})), reply };
            if jobs.unbounded_send(job).is_err() {
                return Some(error(id, -32603, "app is shutting down"));
            }
            match rx.recv_timeout(TOOL_TIMEOUT) {
                Ok(Ok(content)) => json!({ "content": content }),
                Ok(Err(e)) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
                Err(_) => return Some(error(id, -32603, "tool timed out")),
            }
        }
        _ => return Some(error(id, -32601, "method not found")),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn respond(request: Request, status: u16, text: &str) {
    request.respond(Response::from_string(text).with_status_code(status)).ok();
}

fn respond_json(request: Request, value: &Value) {
    let header = Header::from_bytes("Content-Type", "application/json").expect("static header");
    request.respond(Response::from_string(value.to_string()).with_header(header)).ok();
}
