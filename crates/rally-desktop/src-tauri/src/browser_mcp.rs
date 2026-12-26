//! A loopback MCP server that lets the agent drive the visible browser.
//!
//! The desktop shell hosts it on 127.0.0.1 and rally's server connects to it as
//! an ordinary "remote" MCP server (`desktop-browser` in rally.json). The tools
//! are the finite page operations in [`crate::browser`]: read/snapshot, find,
//! click, hover, type, fill, select, check, scroll, press, wait, navigate,
//! and read-only console/network inspection. The agent never supplies code,
//! only element refs (or a CSS selector) and bounded arguments. There is no
//! tabs tool: the pane owns the single guest, so there are no tabs to list.
//!
//! A tiny HTTP/1.1 server on std threads is enough: one JSON-RPC message per
//! POST, no server-initiated stream (GET answers 405), no session state. That
//! keeps the shell free of a new async or web-framework dependency.
//!
//! Consent and origin: tool calls refuse unless explicit consent is on
//! (default off; only a persisted pill/menu enable turns it on) AND the
//! GUI pane is currently attached to a session with a guest page open —
//! both synced by the GUI via `browser_agent_set_enabled`, cleared on
//! pane unmount, and starting off/none so the window between this server
//! spawning in setup and the GUI's first sync fails closed. Incognito
//! always refuses, enforced in [`crate::browser::agent_control`], the
//! funnel every tool call goes through. Residual: an MCP caller carries
//! no session identity, so the attached-session scope is a time window,
//! not caller authentication. Any request carrying an `Origin`
//! header or a `Host` other than `127.0.0.1`/`localhost` is rejected, so a
//! web page cannot drive the browser through a blind POST or DNS
//! rebinding. Local non-browser processes are still trusted to the same
//! extent as the loopback port itself; there is no token.

use serde_json::{json, Value};
use tauri::Manager;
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
    let mut origin: Option<String> = None;
    let mut host: Option<String> = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap_or(0);
            } else if name.eq_ignore_ascii_case("origin") {
                origin = Some(value.trim().to_owned());
            } else if name.eq_ignore_ascii_case("host") {
                host = Some(value.trim().to_owned());
            }
        }
    }
    // Reject before reading the body: a browser page always sends Origin
    // on a cross-origin POST, and a rebound DNS name arrives as a foreign
    // Host. The rally server's MCP client sends neither an Origin nor a
    // non-loopback Host.
    if !headers_allowed(origin.as_deref(), host.as_deref()) {
        return respond(&mut stream, 403, &[]);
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

/// Whether a request may proceed: no `Origin` header at all, and a `Host`
/// of exactly `127.0.0.1` or `localhost`, with an optional port. A missing
/// Host is refused (HTTP/1.1 requires one, and the MCP client sends it).
fn headers_allowed(origin: Option<&str>, host: Option<&str>) -> bool {
    if origin.is_some() {
        return false;
    }
    let Some(host) = host else {
        return false;
    };
    let name = match host.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    name.eq_ignore_ascii_case("127.0.0.1") || name.eq_ignore_ascii_case("localhost")
}

fn respond(stream: &mut TcpStream, code: u16, body: &[u8]) -> std::io::Result<()> {
    let reason = match code {
        202 => "Accepted",
        204 => "No Content",
        403 => "Forbidden",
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
    // Token discipline: short refs (e1, e2) instead of CSS selectors, compact
    // snapshot lines, actions return only the diff, batch fill, wait-for-text.
    json!([
        {
            "name": "browser_read",
            "description": "Compact snapshot of the agent browser tab page: URL, title, interactive elements as short refs (e1 button \"Submit\") and deduped text (capped). diff=true returns only lines changed since the last snapshot. Call before clicking/typing; prefer find/diff over full reads.",
            "inputSchema": { "type": "object", "properties": {
                "diff": { "type": "boolean" },
                "maxText": { "type": "integer", "minimum": 200, "maximum": 24000 }
            }, "additionalProperties": false }
        },
        {
            "name": "browser_open",
            "description": "Open a URL in the isolated agent browser tab (hidden until the user reveals it; never hijacks the user tab) (http/https or localhost dev server). Then browser_wait for expected text instead of sleeping.",
            "inputSchema": { "type": "object", "properties": { "url": { "type": "string", "maxLength": 2048 } }, "required": ["url"] }
        },
        {
            "name": "browser_find",
            "description": "Find text in the page; returns only matching element refs and text lines. Cheaper than a full read on large pages.",
            "inputSchema": { "type": "object", "properties": { "text": { "type": "string", "maxLength": 500 } }, "required": ["text"] }
        },
        {
            "name": "browser_click",
            "description": "Click an element by ref from browser_read (e3) or CSS selector. Returns the snapshot diff, not the whole page. A click may submit a form or perform an external action; obtain user authorization first.",
            "inputSchema": {
                "type": "object",
                "properties": { "ref": { "type": "string", "maxLength": 2048 }, "selector": { "type": "string", "maxLength": 2048 } }
            }
        },
        {
            "name": "browser_type",
            "description": "Set a text input/textarea by ref or selector. submit=true submits its form. Returns the snapshot diff. Never ask for or type passwords/codes; the user signs in personally in the persistent profile.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ref": { "type": "string", "maxLength": 2048 },
                    "selector": { "type": "string", "maxLength": 2048 },
                    "text": { "type": "string", "maxLength": 8192 },
                    "submit": { "type": "boolean" }
                },
                "required": ["text"]
            }
        },
        {
            "name": "browser_fill_form",
            "description": "Fill several fields in one call (one cycle instead of one per field). Returns the snapshot diff. Sensitive fields (password/OTP/card) are refused; the user enters those personally.",
            "inputSchema": {
                "type": "object",
                "properties": { "fields": { "type": "array", "maxItems": 50, "items": {
                    "type": "object",
                    "properties": { "ref": { "type": "string" }, "selector": { "type": "string" }, "text": { "type": "string", "maxLength": 8192 } },
                    "required": ["text"]
                } } },
                "required": ["fields"]
            }
        },
        {
            "name": "browser_wait",
            "description": "Wait until literal text appears in the page (bounded timeout). Use instead of fixed sleeps or repeated reads.",
            "inputSchema": {
                "type": "object",
                "properties": { "text": { "type": "string", "maxLength": 500 }, "timeoutMs": { "type": "integer", "minimum": 100, "maximum": 30000 } },
                "required": ["text"]
            }
        },
        {
            "name": "browser_press",
            "description": "Press a named key, single character, or chord like Control+A / Shift+Tab (Enter submits the focused form, printable keys insert, Tab moves focus). Printable insertion into sensitive fields is refused. Returns the snapshot diff.",
            "inputSchema": { "type": "object", "properties": { "key": { "type": "string", "maxLength": 50 } }, "required": ["key"] }
        },
        {
            "name": "browser_hover",
            "description": "Hover an element by ref or selector (mouseover/mouseenter/mousemove). Returns the snapshot diff; use to reveal menus/tooltips before clicking.",
            "inputSchema": { "type": "object", "properties": {
                "ref": { "type": "string", "maxLength": 2048 }, "selector": { "type": "string", "maxLength": 2048 }
            }, "additionalProperties": false }
        },
        {
            "name": "browser_scroll",
            "description": "Scroll the page by deltaX/deltaY pixels (clamped), or one element if ref/selector given. Returns the snapshot diff and scroll position.",
            "inputSchema": { "type": "object", "properties": {
                "deltaX": { "type": "number" }, "deltaY": { "type": "number" },
                "ref": { "type": "string", "maxLength": 2048 }, "selector": { "type": "string", "maxLength": 2048 }
            }, "additionalProperties": false }
        },
        {
            "name": "browser_select",
            "description": "Select option value(s) in a <select> by ref or selector; values match option value or label. Returns the snapshot diff and selected values.",
            "inputSchema": { "type": "object", "properties": {
                "ref": { "type": "string", "maxLength": 2048 }, "selector": { "type": "string", "maxLength": 2048 },
                "values": { "type": "array", "minItems": 1, "maxItems": 100, "items": { "type": "string", "maxLength": 2048 } }
            }, "required": ["values"], "additionalProperties": false }
        },
        {
            "name": "browser_check",
            "description": "Set a checkbox/radio by ref or selector to checked (default true); no-op if already in that state. Returns the snapshot diff and checked state.",
            "inputSchema": { "type": "object", "properties": {
                "ref": { "type": "string", "maxLength": 2048 }, "selector": { "type": "string", "maxLength": 2048 },
                "checked": { "type": "boolean" }
            }, "additionalProperties": false }
        },
        {
            "name": "browser_snapshot",
            "description": "Accessibility-style content snapshot: element ref lines plus page text as one capped string, with url/title/truncated. Prefer browser_read/find when diffs suffice.",
            "inputSchema": { "type": "object", "properties": {
                "maxChars": { "type": "integer", "minimum": 200, "maximum": 24000 }
            }, "additionalProperties": false }
        },
        {
            "name": "browser_console",
            "description": "Recent page console messages (debug/log/info/warn/error incl. page errors; captured only while agent consent is on), newest last, bounded. Optional level filter and limit (max 200).",
            "inputSchema": { "type": "object", "properties": {
                "level": { "type": "string", "enum": ["debug", "log", "info", "warn", "error"] },
                "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
            }, "additionalProperties": false }
        },
        {
            "name": "browser_network",
            "description": "Recent network resources (name, timestampMs, duration ms, initiatorType, transferSize, statusCode when exposed; no method, headers or bodies). Optional urlContains filter and limit (max 500).",
            "inputSchema": { "type": "object", "properties": {
                "urlContains": { "type": "string", "maxLength": 500 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
            }, "additionalProperties": false }
        },
        {
            "name": "browser_inspect",
            "description": "Inspect one element design: selector path, rect, computed styles (layout/fonts/colors/spacing), matched CSS rules, source hints. Read-only; external sites inspection only, local dev pages edit workspace source then hot-reload and re-inspect. Never returns field values/passwords.",
            "inputSchema": { "type": "object", "properties": {
                "selector": { "type": "string", "maxLength": 2048 }, "ref": { "type": "string", "maxLength": 64 },
                "x": { "type": "number" }, "y": { "type": "number" }
            }, "additionalProperties": false }
        },
        {
            "name": "browser_annotate",
            "description": "Draw numbered outline labels over elements (max 20) so the next browser screenshot shows exactly what was inspected. Temporary overlay only; clear with browser_clear_annotations.",
            "inputSchema": { "type": "object", "properties": {
                "targets": { "type": "array", "minItems": 1, "maxItems": 20, "items": { "type": "object", "properties": {
                    "selector": { "type": "string", "maxLength": 2048 }, "ref": { "type": "string", "maxLength": 64 },
                    "label": { "type": "string", "maxLength": 80 } }, "additionalProperties": false } }
            }, "required": ["targets"], "additionalProperties": false }
        },
        {
            "name": "browser_clear_annotations",
            "description": "Remove annotation overlays drawn by browser_annotate.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "browser_action",
            "description": "Navigate the isolated agent browser tab: go back, go forward, reload the page, or stop loading.",
            "inputSchema": {
                "type": "object",
                "properties": { "action": { "type": "string", "enum": ["back", "forward", "reload", "stop"] } },
                "required": ["action"], "additionalProperties": false
            }
        }
    ])
}

/// Map an MCP tool name to the finite [`crate::browser::agent_control`]
/// action it may run. Every tool maps to one fixed action except
/// `browser_action`, whose caller-supplied `action` is allowlisted to
/// navigation only (`back`/`forward`/`reload`/`stop`): the tool schema's
/// enum is advisory, so without this check a caller could pass
/// `download_read`/`download_stat`/`screenshot`/`upload`/`drop` (or any
/// other GUI-executor action) through `browser_action` and reach shell
/// capabilities no MCP tool exposes. Pure, so it is unit-tested.
fn tool_action(name: &str, args: &Value) -> Result<&'static str, String> {
    Ok(match name {
        "browser_read" => "read",
        "browser_open" => "open",
        "browser_find" => "find",
        "browser_click" => "click",
        "browser_type" => "type",
        "browser_fill_form" => "fill_form",
        "browser_wait" => "wait",
        "browser_press" => "press",
        "browser_hover" => "hover",
        "browser_scroll" => "scroll",
        "browser_select" => "select",
        "browser_check" => "check",
        "browser_snapshot" => "snapshot_content",
        "browser_console" => "console",
        "browser_network" => "network",
        "browser_inspect" => "inspect",
        "browser_annotate" => "annotate",
        "browser_clear_annotations" => "clear_annotations",
        "browser_action" => match args.get("action").and_then(Value::as_str) {
            Some("back") => "back",
            Some("forward") => "forward",
            Some("reload") => "reload",
            Some("stop") => "stop",
            _ => {
                return Err(
                    "browser_action action must be back, forward, reload or stop.".into(),
                )
            }
        },
        other => return Err(format!("Unknown tool: {other}")),
    })
}

fn call(app: &tauri::AppHandle, params: &Value) -> Result<Value, (i64, String)> {
    // Consent + attached session are the gate for the MCP path: while
    // either is missing, tool calls refuse instead of bypassing the GUI.
    // (tools/list and initialize stay available so clients can connect
    // and see why.)
    let state = app.state::<crate::browser::BrowserState>();
    if !state.agent_enabled() || state.agent_attached_session().is_none() {
        return Ok(json!({
            "content": [{ "type": "text", "text": "Browser agent control is disabled. Enable agent control in the rally browser pane and keep the attached session open to allow browser tools." }],
            "isError": true
        }));
    }
    let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let action = tool_action(name, &args).map_err(|error| (-32602, error))?;
    let started = std::time::Instant::now();
    let outcome = crate::browser::agent_control(app, action, &args);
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

#[cfg(test)]
mod tests {
    use super::{headers_allowed, tool_action};
    use serde_json::json;

    #[test]
    fn browser_action_is_allowlisted_to_navigation_only() {
        for action in ["back", "forward", "reload", "stop"] {
            assert_eq!(
                tool_action("browser_action", &json!({ "action": action })).unwrap(),
                action
            );
        }
        // GUI-executor-only and otherwise unexposed actions must not be
        // reachable by smuggling them through browser_action, however
        // they are spelled; a missing/non-string action refuses too.
        for bad in [
            "download_read",
            "download_stat",
            "screenshot",
            "upload",
            "drop",
            "read",
            "open",
            "press",
            "evaluate",
            "BACK",
            "back ",
            "",
        ] {
            assert!(
                tool_action("browser_action", &json!({ "action": bad })).is_err(),
                "{bad}"
            );
        }
        assert!(tool_action("browser_action", &json!({})).is_err());
        assert!(tool_action("browser_action", &json!({ "action": 1 })).is_err());
        assert!(tool_action("browser_action", &json!({ "path": "/etc/passwd" })).is_err());
    }

    #[test]
    fn other_tools_map_to_one_fixed_action() {
        assert_eq!(tool_action("browser_read", &json!({})).unwrap(), "read");
        assert_eq!(tool_action("browser_press", &json!({})).unwrap(), "press");
        assert_eq!(
            tool_action("browser_snapshot", &json!({})).unwrap(),
            "snapshot_content"
        );
        // An `action` argument cannot redirect a fixed tool either.
        assert_eq!(
            tool_action("browser_read", &json!({ "action": "download_read" })).unwrap(),
            "read"
        );
        assert!(tool_action("browser_evaluate", &json!({})).is_err());
        assert!(tool_action("", &json!({})).is_err());
    }

    #[test]
    fn loopback_hosts_without_origin_are_allowed() {
        for host in ["127.0.0.1", "127.0.0.1:47821", "localhost", "LOCALHOST:47821"] {
            assert!(headers_allowed(None, Some(host)), "{host}");
        }
    }

    #[test]
    fn origin_or_foreign_host_is_rejected() {
        // Blind cross-origin POST from a web page.
        assert!(!headers_allowed(Some("https://evil.example"), Some("127.0.0.1:47821")));
        assert!(!headers_allowed(Some("null"), Some("localhost")));
        // DNS rebinding: the name resolves to loopback but is not loopback.
        assert!(!headers_allowed(None, Some("evil.example:47821")));
        assert!(!headers_allowed(None, Some("localhost.evil.example")));
        assert!(!headers_allowed(None, Some("127.0.0.1.evil.example")));
        assert!(!headers_allowed(None, Some("[::1]:47821")));
        assert!(!headers_allowed(None, None));
        assert!(!headers_allowed(None, Some("")));
    }
}
