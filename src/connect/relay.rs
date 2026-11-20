//! Self-hosted relay: forwards encrypted frames between devices of one
//! GitHub account. Stores only ciphertext; no task content in plaintext.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use crate::connect::protocol::{Device, Frame, RegisterRequest, RegisterResponse, DeviceList};

#[derive(Default)]
struct RelayState {
    /// token -> account
    tokens: HashMap<String, String>,
    /// account -> devices
    devices: HashMap<String, Vec<Device>>,
    /// device id -> pending frames
    frames: HashMap<String, Vec<Frame>>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn make_token() -> String {
    use rand::RngCore;
    let mut b = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut b);
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, b)
}

fn read_request(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_header_end(&buf) {
            let headers = String::from_utf8_lossy(&buf[..pos]);
            let len = headers
                .lines()
                .find_map(|l| {
                    let l = l.to_ascii_lowercase();
                    l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))
                })
                .unwrap_or(0);
            if buf.len() >= pos + 4 + len {
                break;
            }
        }
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

pub fn run(port: u16) -> anyhow::Result<()> {
    let state = Arc::new(Mutex::new(RelayState::default()));
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    println!("rally relay listening on http://127.0.0.1:{port}");
    for stream in listener.incoming() {
        match stream {
            Ok(mut stream) => {
                if let Err(e) = handle(&mut stream, &state) {
                    let _ = respond(&mut stream, "400 Bad Request", &format!("{{\"error\":\"{e}\"}}"));
                }
            }
            Err(e) => eprintln!("relay: connection error: {e}"),
        }
    }
    Ok(())
}

fn handle(stream: &mut TcpStream, state: &Arc<Mutex<RelayState>>) -> anyhow::Result<()> {
    let req = read_request(stream)?;
    let first = req.lines().next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let path = path.split('?').next().unwrap_or(path);
    let body = req.split("\r\n\r\n").nth(1).unwrap_or("").trim();

    match (method, path) {
        ("POST", "/v1/register") => {
            let req: RegisterRequest = serde_json::from_str(body)?;
            let token = make_token();
            let mut s = state.lock().unwrap();
            s.tokens.insert(token.clone(), req.account.clone());
            let list = s.devices.entry(req.account.clone()).or_default();
            list.retain(|d| d.id != req.device.id);
            let mut device = req.device;
            device.last_seen = now_ms();
            list.push(device);
            let res = RegisterResponse { token };
            respond(stream, "200 OK", &serde_json::to_string(&res)?)?;
        }
        ("GET", "/v1/devices") => {
            let token = query_param(&req, "token").unwrap_or_default();
            let s = state.lock().unwrap();
            let account = s.tokens.get(&token).ok_or_else(|| anyhow::anyhow!("unauthorized"))?;
            let devices = s.devices.get(account).cloned().unwrap_or_default();
            respond(stream, "200 OK", &serde_json::to_string(&DeviceList { devices })?)?;
        }
        ("POST", "/v1/frame") => {
            let frame: Frame = serde_json::from_str(body)?;
            let mut s = state.lock().unwrap();
            s.frames.entry(frame.to.clone()).or_default().push(frame);
            respond(stream, "200 OK", "{}")?;
        }
        ("GET", "/v1/frames") => {
            let token = query_param(&req, "token").unwrap_or_default();
            let device = query_param(&req, "device").unwrap_or_default();
            let mut s = state.lock().unwrap();
            // Verify token belongs to the account that owns this device.
            let account = s.tokens.get(&token).cloned().ok_or_else(|| anyhow::anyhow!("unauthorized"))?;
            let owns = s.devices.get(&account).map(|d| d.iter().any(|x| x.id == device)).unwrap_or(false);
            if !owns {
                anyhow::bail!("device not in account");
            }
            // Refresh presence: this device is actively polling the relay.
            if let Some(list) = s.devices.get_mut(&account) {
                if let Some(d) = list.iter_mut().find(|d| d.id == device) {
                    d.last_seen = now_ms();
                }
            }
            let frames = s.frames.remove(&device).unwrap_or_default();
            respond(stream, "200 OK", &serde_json::to_string(&frames)?)?;
        }
        _ => respond(stream, "404 Not Found", "{}")?,
    }
    Ok(())
}

fn query_param(req: &str, key: &str) -> Option<String> {
    let first = req.lines().next().unwrap_or("");
    let query = first.split_whitespace().nth(1)?;
    let (_, q) = query.split_once('?')?;
    q.split('&').find_map(|p| {
        let (k, v) = p.split_once('=')?;
        (k == key).then(|| percent_decode(v))
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
