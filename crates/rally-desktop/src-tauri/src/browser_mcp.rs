//! A loopback MCP server that lets the agent drive the visible browser.
//!
//! The desktop shell hosts it on 127.0.0.1 and rally's server connects to it as
//! an ordinary "remote" MCP server (`desktop-browser` in rally.json). The tools
//! are the finite page operations in [`crate::browser`]: read, click, type and
//! navigate. The agent never supplies code, only a CSS selector and text.
//!
//! A tiny HTTP/1.1 server on std threads is enough: one JSON-RPC message per
//! POST, no server-initiated stream (GET answers 405), no session state. That
//! keeps the shell free of a new async or web-framework dependency.

use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::Duration,
};

/// Fixed loopback port, written into rally.json so the server can find it.
pub const PORT: u16 = 47_821;

/// Name of the MCP server entry in rally's config.
const SERVER_NAME: &str = "desktop-browser";

/// Request body cap; page reads are far smaller, this only guards the socket.
const LIMIT: usize = 1024 * 1024;

/// Start the MCP server for the life of the app. A port already in use (a
/// second instance) is not fatal: the first instance keeps serving.
pub fn spawn(app: tauri::AppHandle) {
    let _ = std::thread::Builder::new()
        .name("rally-browser-mcp".into())
        .spawn(move || {
            let listener = match TcpListener::bind(("127.0.0.1", PORT)) {
                Ok(listener) => listener,
                Err(error) => {
                    // A second instance: the first one keeps serving.
                    crate::logging::write(
                        "error",
                        "mcp",
                        &format!("browser MCP server unavailable on 127.0.0.1:{PORT}: {error}"),
                    );
                    return;
                }
            };
            crate::logging::write("info", "mcp", &format!("browser MCP server on 127.0.0.1:{PORT}/mcp"));
            for stream in listener.incoming().flatten() {
                let app = app.clone();
                std::thread::spawn(move || {
                    if let Err(error) = serve(stream, app) {
                        crate::logging::write("warn", "mcp", &format!("connection ended: {error}"));
                    }
                });
            }
        });
}

/// Register the loopback server in rally's own config, once.
///
/// Only an existing `rally.json` is edited, and an entry with the same name is
/// never overwritten, so a user's own MCP setup stays untouched. A JSONC
/// config is left alone (it cannot be round-tripped without losing comments);
/// the entry to add is printed instead.
pub fn register() {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|_| {
            std::env::var("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
        });
    let Ok(base) = base else {
        return;
    };
    let path = base.join("rally").join("rally.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        let snippet = snippet();
        eprintln!("rally desktop: add this to rally.json to let agents use the browser:\n{snippet}");
        return;
    };
    let Ok(mut config) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    let url = format!("http://127.0.0.1:{PORT}/mcp");
    let servers = config
        .as_object_mut()
        .map(|root| {
            root.entry("mcp")
                .or_insert_with(|| json!({}))
                .as_object_mut()
        })
        .flatten()
        .map(|mcp| mcp.entry("servers").or_insert_with(|| json!({})).as_object_mut())
        .flatten();
    let Some(servers) = servers else {
        return;
    };
    if servers.contains_key(SERVER_NAME) {
        return;
    }
    servers.insert(
        SERVER_NAME.into(),
        json!({ "type": "remote", "url": url, "enabled": true }),
    );
    let Ok(pretty) = serde_json::to_string_pretty(&config) else {
        return;
    };
    if std::fs::write(&path, format!("{pretty}\n")).is_ok() {
        eprintln!("rally desktop: registered the browser MCP server in {}", path.display());
    }
}

fn snippet() -> String {
    serde_json::to_string_pretty(&json!({
        "mcp": { "servers": { SERVER_NAME: { "type": "remote", "url": format!("http://127.0.0.1:{PORT}/mcp"), "enabled": true } } }
    }))
    .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

fn serve(mut stream: TcpStream, app: tauri::AppHandle) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > LIMIT {
            return respond(&mut stream, 413, &[]);
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = head.lines();
    let request = lines.next().unwrap_or_default();
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let target = parts.next().unwrap_or("/").to_owned();
    let mut length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap_or(0);
            }
        }
    }
    if length > LIMIT {
        return respond(&mut stream, 413, &[]);
    }
    let mut body = buffer[header_end..].to_vec();
    while body.len() < length {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    match (method.as_str(), target.as_str()) {
        ("POST", "/mcp") => match dispatch(&app, &body) {
            Some(reply) => respond_json(&mut stream, reply.as_bytes()),
            // A notification: accepted, nothing to say.
            None => respond(&mut stream, 202, &[]),
        },
        // No server-initiated stream; the client treats 405 as "none".
        ("GET", "/mcp") => respond(&mut stream, 405, &[]),
        ("DELETE", "/mcp") => respond(&mut stream, 204, &[]),
        _ => respond(&mut stream, 404, &[]),
    }
}

fn respond(stream: &mut TcpStream, code: u16, body: &[u8]) -> std::io::Result<()> {
    let reason = match code {
        202 => "Accepted",
        204 => "No Content",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn respond_json(stream: &mut TcpStream, body: &[u8]) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

// ---------------------------------------------------------------------------
// JSON-RPC
// ---------------------------------------------------------------------------

/// Answer one JSON-RPC message. `None` means "notification, no reply".
fn dispatch(app: &tauri::AppHandle, body: &[u8]) -> Option<String> {
    let message: Value = serde_json::from_slice(body).ok()?;
    let id = message.get("id")?.clone();
    let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result: Result<Value, (i64, String)> = match method {
        "initialize" => Ok(json!({
            "protocolVersion": params
                .get("protocolVersion")
                .cloned()
                .unwrap_or_else(|| json!("2025-06-18")),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "rally-desktop-browser", "version": env!("CARGO_PKG_VERSION") },
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => call(app, &params),
        other => Err((-32601, format!("Method not found: {other}"))),
    };
    let reply = match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    };
    Some(reply.to_string())
}

fn tools() -> Value {
    json!([
        {
            "name": "browser_read",
            "description": "Read the visible browser page: its URL, title, visible text and the interactive elements with CSS selectors. Call this before clicking or typing.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "browser_click",
            "description": "Click an element in the visible browser using a CSS selector from browser_read. A click may submit a form or perform an external action; obtain user authorization first.",
            "inputSchema": {
                "type": "object",
                "properties": { "selector": { "type": "string", "maxLength": 2048 } },
                "required": ["selector"]
            }
        },
        {
            "name": "browser_type",
            "description": "Set a text input or textarea in the visible browser using its CSS selector. This does not press Enter or submit. Never fill credentials without user authorization.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "selector": { "type": "string", "maxLength": 2048 },
                    "text": { "type": "string", "maxLength": 8192 }
                },
                "required": ["selector", "text"]
            }
        },
        {
            "name": "browser_action",
            "description": "Navigate the visible browser: go back, go forward, reload the page, or stop loading.",
            "inputSchema": {
                "type": "object",
                "properties": { "action": { "type": "string", "enum": ["back", "forward", "reload", "stop"] } },
                "required": ["action"]
            }
        }
    ])
}

fn call(app: &tauri::AppHandle, params: &Value) -> Result<Value, (i64, String)> {
    let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let text = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or_default();
    let (action, selector) = match name {
        "browser_read" => ("read", ""),
        "browser_click" => ("click", text("selector")),
        "browser_type" => ("type", text("selector")),
        "browser_action" => (text("action"), ""),
        other => return Err((-32602, format!("Unknown tool: {other}"))),
    };
    let payload = if name == "browser_type" {
        text("text")
    } else {
        ""
    };
    let started = std::time::Instant::now();
    let outcome = crate::browser::agent_control(app, action, selector, payload);
    let millis = started.elapsed().as_millis();
    match &outcome {
        Ok(value) => crate::logging::write(
            "info",
            "mcp",
            &format!("{name} ok in {millis}ms ({} bytes)", value.to_string().len()),
        ),
        Err(error) => crate::logging::write(
            "error",
            "mcp",
            &format!("{name} failed in {millis}ms: {error}"),
        ),
    }
    match outcome {
        Ok(value) => Ok(json!({ "content": [{ "type": "text", "text": value.to_string() }] })),
        Err(error) => Ok(json!({
            "content": [{ "type": "text", "text": error }],
            "isError": true
        })),
    }
}
