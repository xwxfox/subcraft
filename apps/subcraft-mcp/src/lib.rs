//! `subcraft-mcp`: a Model Context Protocol server over stdio that drives the SubCraft engine
//! headlessly (no window). Each request is one JSON-RPC message per line on stdin; responses go
//! to stdout. Nothing else may write to stdout, so diagnostics go to stderr.
//!
//! The server holds one open project (a [`subcraft_app::Session`]). Every edit goes through the
//! same undoable commands the desktop app uses, and the saved `.subcraft` file opens in the app.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

mod describe;
mod paths;
mod params;
mod render;
pub mod script;
pub mod server;
mod tools;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod script_tests;

const PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "SubCraft is a 3D texture painting app (Substance Painter style). This server runs its engine \
headlessly on one open project. Typical flow: project_new (from a model) or project_open -> bake_mesh_maps (needed by \
smart materials, edge/cavity masks) -> add layers / apply shelf materials / masks / paint -> render_preview to look at the \
result -> project_save -> export_textures. Layers are listed top first. Layer and texture-set arguments accept the id or \
the exact name. Colors for base_color/emissive accept '#rrggbb' or [r,g,b] in sRGB 0..1. Paths may be Windows paths \
(D:\\\\models\\\\a.fbx). Every edit is undoable (undo / redo).";

/// Write one message as a single line.
fn write_message(out: &mut impl Write, msg: &Value) -> std::io::Result<()> {
    let text = serde_json::to_string(msg).unwrap_or_else(|_| "{}".into());
    writeln!(out, "{text}")?;
    out.flush()
}

/// Write one message to stdout (the only writer: replies and progress notifications).
fn send(msg: &Value) -> bool {
    write_message(&mut std::io::stdout(), msg).is_ok()
}

/// MCP progress notifications for the running tool call, when the client asked for them
/// (`params._meta.progressToken`).
pub mod progress {
    use serde_json::{Value, json};
    use std::sync::Mutex;

    static TOKEN: Mutex<Option<Value>> = Mutex::new(None);

    pub fn set(token: Option<Value>) {
        *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = token;
    }

    /// `progress` out of `total` (e.g. 0.42 of 1.0), with a short status message.
    pub fn report(progress: f64, total: f64, message: &str) {
        let token = TOKEN.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(token) = token {
            super::send(&json!({
                "jsonrpc": "2.0",
                "method": "notifications/progress",
                "params": { "progressToken": token, "progress": progress, "total": total, "message": message },
            }));
        }
    }
}

/// Why the stdio loop ended. Every reason is a clean shutdown for the process: EOF on stdin
/// or a closed/broken stdout means the MCP client is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shutdown {
    Eof,
    BrokenPipe,
    ReadFailed,
    WriteFailed,
}

/// Answer requests until the client goes away. Kept generic so the shutdown paths can be tested
/// without real pipes.
fn run_loop(input: &mut impl BufRead, output: &mut impl Write, server: &mut server::Server) -> Shutdown {
    let mut line = Vec::new();
    loop {
        line.clear();
        match input.read_until(b'\n', &mut line) {
            Ok(0) => return Shutdown::Eof,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Shutdown::Eof,
            Err(e) => {
                eprintln!("[subcraft-mcp] stdin read failed: {e}");
                return Shutdown::ReadFailed;
            }
        }
        let Some(reply) = reply_to_line(server, &line) else { continue };
        if let Err(e) = write_message(output, &reply) {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                return Shutdown::BrokenPipe;
            }
            eprintln!("[subcraft-mcp] stdout write failed: {e}");
            return Shutdown::WriteFailed;
        }
    }
}

/// The MCP server loop: JSON-RPC over stdin / stdout until the client closes a pipe. On the
/// way out the GPU device and open project are dropped (otherwise wgpu VRAM lingers until the
/// OS reaps the process) and the process exits without waiting for background workers.
pub fn run_stdio() {
    let mut server = server::Server::new();
    let shutdown = {
        let mut input = std::io::stdin().lock();
        let mut output = std::io::stdout();
        run_loop(&mut input, &mut output, &mut server)
    };
    eprintln!("[subcraft-mcp] shutdown: {shutdown:?}");
    server.shutdown();
    drop(server);
    std::process::exit(0);
}

/// On Linux ask the kernel to send SIGTERM when the MCP host process exits. Without it an
/// orphaned server whose stdin stays open stayed alive holding its wgpu device and VRAM until
/// it was killed by hand. Runs at startup, before any GPU or project state exists.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub fn arm_parent_death_signal() {
    // SAFETY: prctl(2) with PR_SET_PDEATHSIG only sets the calling thread's parent-death signal;
    // getppid(2) takes no arguments and has no preconditions.
    let before = unsafe { libc::getppid() };
    let armed = unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) } == 0;
    if !armed {
        eprintln!("[subcraft-mcp] warning: PR_SET_PDEATHSIG failed: {}", std::io::Error::last_os_error());
    }
    let after = unsafe { libc::getppid() };
    if after == 1 || after != before {
        // The parent exited before the signal was armed (or in the race between the two calls):
        // no signal will arrive, so do not linger as an orphan.
        std::process::exit(0);
    }
}

#[cfg(not(target_os = "linux"))]
pub fn arm_parent_death_signal() {}

/// The reply to one line of stdin, `None` when it needs none. A line that is not UTF-8 used to
/// end the server (the line reader stops on it); a message that is not an object, and an empty
/// batch, got no reply at all, leaving the client waiting.
fn reply_to_line(server: &mut server::Server, line: &[u8]) -> Option<Value> {
    let line = match std::str::from_utf8(line) {
        Ok(l) => l.trim(),
        Err(e) => return Some(error_reply(Value::Null, -32700, &format!("parse error: the line is not UTF-8 ({e})"))),
    };
    if line.is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(line) {
        Ok(Value::Array(batch)) if batch.is_empty() => Some(error_reply(Value::Null, -32600, "invalid request: empty batch")),
        Ok(Value::Array(batch)) => {
            let out: Vec<Value> = batch.into_iter().filter_map(|m| handle_any(server, m)).collect();
            (!out.is_empty()).then_some(Value::Array(out))
        }
        Ok(msg) => handle_any(server, msg),
        Err(e) => Some(error_reply(Value::Null, -32700, &format!("parse error: {e}"))),
    }
}

/// [`handle`], answering a message that is not a JSON object with an Invalid Request error.
fn handle_any(server: &mut server::Server, msg: Value) -> Option<Value> {
    if msg.is_object() {
        handle(server, msg)
    } else {
        Some(error_reply(Value::Null, -32600, "invalid request: a message must be a JSON object"))
    }
}

/// Answer one JSON-RPC message; `None` for notifications and responses.
fn handle(server: &mut server::Server, msg: Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or_default().to_string();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let id = id?; // notifications (initialized, cancelled, ...) need no reply
    if method.is_empty() {
        return None; // a response to something we never send
    }
    let result = match method.as_str() {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL_VERSIONS[1]);
            let version = PROTOCOL_VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(PROTOCOL_VERSIONS[1]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "subcraft", "title": "SubCraft", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools::definitions() })),
        "tools/call" => 'call: {
            let name = params.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            // MCP reports an unknown tool as a protocol error (-32602), not as a tool result
            // the model reads as the tool having run and failed.
            if !tools::definitions().iter().any(|d| d["name"] == json!(name)) {
                break 'call Err((-32602, format!("unknown tool: `{name}`")));
            }
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            progress::set(params.get("_meta").and_then(|m| m.get("progressToken")).cloned());
            let result = server.call(&name, args);
            progress::set(None);
            Ok(result)
        }
        "resources/list" => Ok(json!({ "resources": [] })),
        "prompts/list" => Ok(json!({ "prompts": [] })),
        _ => Err((-32601, format!("method not found: {method}"))),
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => error_reply(id, code, &message),
    })
}

fn error_reply(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}
