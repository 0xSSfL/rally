//! Host-side allowlist proxy + in-jail wrapper (P2 network, P4 hardening).
//!
//! Each sandboxed plan gets its **own** proxy instance: a fresh temp directory
//! with `proxy.sock` + `control.sock`, bind-mounted into that command's jail
//! at `/run/rally-sandbox`. Parallel agents/subagents therefore share no
//! writable sandbox state; they inherit the same owner policy, and approvals
//! are scoped by workspace+session (see [`super::sandbox_policy`]). The only
//! intentionally shared writable state is the workspace itself when two
//! agents are pointed at the same worktree — that is a real shared project
//! directory, and concurrent writes there can conflict exactly as they would
//! unsandboxed (a warning is logged when two live plans share a workspace).
//!
//! Lifecycle: the in-jail wrapper connects to `control.sock` first and holds
//! it for the command's whole life. The proxy thread serves until that
//! connection closes, then removes its socket directory (and any empty
//! settings mountpoints it pre-created). A plan that is created but never run
//! (daemon fallback re-plans) times out its control accept and cleans up.
//!
//! The wrapper is an embedded `python3` script: it bridges
//! `127.0.0.1:3128` inside the network namespace to the Unix proxy socket
//! (sniffing HTTP vs SOCKS5 by first byte), then forks the shell with
//! Landlock path rules + a seccomp filter blocking `AF_INET`/`AF_INET6`
//! sockets applied in the child only. DNS is resolved host-side, only for
//! allowlisted hosts. Denied connections are refused instantly, recorded as
//! [`super::sandbox_policy::SandboxDenial`] cards, and reported back over the
//! control connection so the wrapper can print one structured note after the
//! shell exits.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::sandbox_policy::{self, SandboxPolicy};

/// Where the socket directory appears inside the jail.
pub const JAIL_SOCKET_DIR: &str = "/run/rally-sandbox";
/// Bridge port inside the jail's network namespace (loopback only).
pub const BRIDGE_PORT: u16 = 3128;

/// Everything one plan's proxy needs. `policy` is already effective: owner
/// policy + repo tightening + this workspace/session's allow-once hosts.
pub struct ProxyContext {
    pub policy: SandboxPolicy,
    pub command: String,
    pub cwd: String,
    pub workspace: String,
    pub session_id: Option<String>,
    /// Host egress proxies to chain approved traffic through (`None` = direct).
    pub upstream: Option<UpstreamProxies>,
    /// Empty settings files bwrap will create as mountpoints on the host;
    /// removed again (only while still empty) when the proxy shuts down.
    pub cleanup_files: Vec<PathBuf>,
}

/// Live plans per workspace, for the shared-workspace conflict warning.
static ACTIVE: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

fn active_enter(workspace: &str) {
    let mut guard = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    let count = map.entry(workspace.to_string()).or_insert(0);
    *count += 1;
    if *count > 1 {
        tracing::warn!(
            workspace,
            live = *count,
            "sandbox: multiple live sandboxed commands share one workspace; the workspace is intentionally shared writable state and concurrent writes can conflict"
        );
    }
}

fn active_leave(workspace: &str) {
    let mut guard = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = guard.as_mut() {
        if let Some(count) = map.get_mut(workspace) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                map.remove(workspace);
            }
        }
    }
}

/// Bind `proxy.sock`/`control.sock` in `dir` (already created, mode 0700) and
/// spawn the serving thread. Returns once listening, so the wrapper can
/// connect immediately.
pub fn start(dir: PathBuf, ctx: ProxyContext) -> Result<(), String> {
    let proxy_listener = UnixListener::bind(dir.join("proxy.sock")).map_err(|e| format!("sandbox proxy socket: {e}"))?;
    let control_listener = UnixListener::bind(dir.join("control.sock")).map_err(|e| format!("sandbox control socket: {e}"))?;
    active_enter(&ctx.workspace);
    std::thread::Builder::new()
        .name("rally-sandbox-proxy".to_string())
        .spawn(move || serve(dir, proxy_listener, control_listener, ctx))
        .map_err(|e| format!("sandbox proxy thread: {e}"))?;
    Ok(())
}

fn serve(dir: PathBuf, proxy_listener: UnixListener, control_listener: UnixListener, ctx: ProxyContext) {
    let ctx = Arc::new(ctx);
    let shutdown = Arc::new(AtomicBool::new(false));
    // Wait for the wrapper's control connection; a plan that never runs must
    // not leak its thread/directory forever.
    let _ = control_listener.set_nonblocking(true);
    let deadline = Instant::now() + Duration::from_secs(300);
    let control = loop {
        match control_listener.accept() {
            Ok((stream, _)) => break Some(stream),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    break None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break None,
        }
    };
    let Some(control) = control else {
        cleanup(&dir, &ctx);
        return;
    };
    let _ = control.set_nonblocking(false);
    let control_writer = Arc::new(Mutex::new(control.try_clone().ok()));
    {
        // Control EOF = wrapper exited = command over.
        let shutdown = shutdown.clone();
        let mut reader = control;
        std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            shutdown.store(true, Ordering::SeqCst);
        });
    }
    let _ = proxy_listener.set_nonblocking(true);
    while !shutdown.load(Ordering::SeqCst) {
        match proxy_listener.accept() {
            Ok((stream, _)) => {
                let ctx = ctx.clone();
                let writer = control_writer.clone();
                std::thread::spawn(move || handle(stream, &ctx, &writer));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => break,
        }
    }
    cleanup(&dir, &ctx);
}

fn cleanup(dir: &PathBuf, ctx: &ProxyContext) {
    active_leave(&ctx.workspace);
    let _ = std::fs::remove_dir_all(dir);
    for file in &ctx.cleanup_files {
        // Only the empty mountpoint we caused bwrap to create; a file the
        // owner has since written real content into is theirs, keep it.
        if std::fs::metadata(file).map(|m| m.is_file() && m.len() == 0).unwrap_or(false) {
            let _ = std::fs::remove_file(file);
        }
    }
}

fn sanitize(host: &str) -> String {
    host.chars().map(|c| if c.is_whitespace() || c.is_control() { '?' } else { c }).collect()
}

/// Record a denial + tell the wrapper (for its after-exit structured note).
fn deny(ctx: &ProxyContext, writer: &Mutex<Option<UnixStream>>, host: &str, port: u16) {
    let host = sanitize(&sandbox_policy::normalize_host(host));
    sandbox_policy::record_denial(&host, port, &ctx.command, &ctx.cwd, &ctx.workspace, ctx.session_id.clone());
    if let Some(stream) = writer.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = stream.write_all(format!("DENY\t{host}\t{port}\n").as_bytes());
        let _ = stream.flush();
    }
}


/// One host-side upstream proxy (from the rally process environment, never
/// from the agent's scrubbed jail env). Credentials live only in memory and
/// are redacted from `Debug`; they are never logged or shown on a card.
#[derive(Clone)]
pub struct UpstreamProxy {
    scheme: String, // http | socks5 | socks5h
    host: String,
    port: u16,
    username: Option<String>,
    password: Option<String>,
}

impl std::fmt::Debug for UpstreamProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "UpstreamProxy({}://{}:{})", self.scheme, self.host, self.port)
    }
}

/// The host machine's own egress proxies. Some machines (corporate laptops,
/// this VM) only reach the internet through an HTTP proxy with fake DNS:
/// connecting directly to the resolved address relays a plain-HTTP proxy
/// response into the TLS handshake (`wrong version number`). Approved
/// sandbox traffic therefore chains through the same proxy the host uses,
/// exactly like host curl. On a direct-internet machine (a direct-internet Arch machine, no
/// proxy env) this is empty and connections go direct, unchanged.
#[derive(Debug, Clone, Default)]
pub struct UpstreamProxies {
    http: Option<UpstreamProxy>,
    https: Option<UpstreamProxy>,
    all: Option<UpstreamProxy>,
    no_proxy: Vec<String>,
}

impl UpstreamProxies {
    pub fn from_host_env() -> Self {
        Self::from_env(|name| std::env::var(name).ok())
    }

    #[cfg(test)]
    pub(crate) fn from_env_for_test(upstream_port: u16) -> Self {
        Self::from_env(|name| match name {
            "http_proxy" | "https_proxy" => Some(format!("http://127.0.0.1:{upstream_port}")),
            _ => None,
        })
    }

    fn from_env(get: impl Fn(&str) -> Option<String>) -> Self {
        let pick = |names: &[&str]| names.iter().filter_map(|n| get(n)).find_map(|v| parse_proxy_url(&v));
        Self {
            http: pick(&["http_proxy", "HTTP_PROXY"]),
            https: pick(&["https_proxy", "HTTPS_PROXY"]),
            all: pick(&["all_proxy", "ALL_PROXY"]),
            no_proxy: get("no_proxy")
                .or_else(|| get("NO_PROXY"))
                .map(|v| v.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect())
                .unwrap_or_default(),
        }
    }

    /// The upstream for one approved target, or `None` for a direct
    /// connection (no proxy configured, localhost, or NO_PROXY match).
    fn select(&self, scheme: &str, host: &str, port: u16) -> Option<&UpstreamProxy> {
        let host = sandbox_policy::normalize_host(host);
        let loopback = host
            .parse::<std::net::IpAddr>()
            .map(|ip| match ip {
                std::net::IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified(),
                std::net::IpAddr::V6(v6) => {
                    v6.is_loopback()
                        || v6.is_unspecified()
                        || v6.to_ipv4_mapped().map(|v4| v4.is_loopback() || v4.is_unspecified()).unwrap_or(false)
                }
            })
            .unwrap_or(false);
        if loopback || host == "localhost" || host.ends_with(".localhost") || self.no_proxy_matches(&host, port) {
            return None;
        }
        match scheme {
            "https" => self.https.as_ref().or(self.all.as_ref()),
            _ => self.http.as_ref().or(self.all.as_ref()),
        }
    }

    fn no_proxy_matches(&self, host: &str, port: u16) -> bool {
        self.no_proxy.iter().any(|entry| {
            if entry == "*" {
                return true;
            }
            let (entry_host, entry_port) = split_authority(entry, 0);
            if entry_port != 0 && entry_port != port {
                return false;
            }
            let entry_host = entry_host.trim_start_matches('.');
            host == entry_host || host.ends_with(&format!(".{entry_host}"))
        })
    }
}

/// Parse `[scheme://][user[:pass]@]host[:port]`. Only `http`, `socks5` and
/// `socks5h` upstreams are supported; an `https://` proxy (TLS to the proxy
/// itself) returns `None` so the connection goes direct and fails honestly
/// rather than silently downgrading.
fn parse_proxy_url(value: &str) -> Option<UpstreamProxy> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let (scheme, rest) = match value.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => ("http".to_string(), value),
    };
    if !matches!(scheme.as_str(), "http" | "socks5" | "socks5h") {
        return None;
    }
    let rest = rest.split('/').next().unwrap_or("");
    let (userinfo, authority) = match rest.rsplit_once('@') {
        Some((userinfo, authority)) => (Some(userinfo), authority),
        None => (None, rest),
    };
    let (username, password) = match userinfo {
        Some(info) => match info.split_once(':') {
            Some((user, pass)) => (Some(percent_decode(user)), Some(percent_decode(pass))),
            None => (Some(percent_decode(info)), None),
        },
        None => (None, None),
    };
    let default_port = if scheme == "http" { 3128 } else { 1080 };
    let (host, port) = split_authority(authority, default_port);
    if host.is_empty() {
        return None;
    }
    Some(UpstreamProxy { scheme, host, port, username, password })
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&value[i + 1..i + 3], 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        out.push(TABLE[(b[0] >> 2) as usize] as char);
        out.push(TABLE[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[(((b[1] & 15) << 2) | (b[2] >> 6)) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(b[2] & 63) as usize] as char } else { '=' });
    }
    out
}

impl UpstreamProxy {
    fn basic_auth(&self) -> Option<String> {
        self.username.as_ref().map(|user| {
            format!("Basic {}", base64(format!("{user}:{}", self.password.as_deref().unwrap_or("")).as_bytes()))
        })
    }

    fn connect_proxy(&self) -> std::io::Result<TcpStream> {
        let addrs: Vec<std::net::SocketAddr> = (self.host.as_str(), self.port).to_socket_addrs()?.collect();
        let mut last = None;
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, Duration::from_secs(5)) {
                Ok(stream) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                    return Ok(stream);
                }
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "upstream proxy: no addresses")))
    }

    /// Open a tunnel to `host:port` through this upstream (HTTP CONNECT or
    /// SOCKS5). Returns the stream plus any bytes the proxy already sent
    /// past its handshake headers, which must reach the client first.
    fn tunnel(&self, host: &str, port: u16) -> std::io::Result<(TcpStream, Vec<u8>)> {
        // SOCKS5 length fields are u8: an over-long host/credential would
        // truncate and make the upstream connect somewhere else entirely.
        if host.len() > 255
            || self.username.as_deref().map(str::len).unwrap_or(0) > 255
            || self.password.as_deref().map(str::len).unwrap_or(0) > 255
        {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "upstream proxy: host or credential too long"));
        }
        let mut stream = self.connect_proxy()?;
        if self.scheme == "http" {
            let authority = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
            let mut request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
            if let Some(auth) = self.basic_auth() {
                request.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
            }
            request.push_str("\r\n");
            stream.write_all(request.as_bytes())?;
            let (status, leftover) = read_proxy_headers(&mut stream)?;
            if !(200..300).contains(&status) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("upstream proxy refused CONNECT (HTTP {status})"),
                ));
            }
            Ok((stream, leftover))
        } else {
            // SOCKS5 client handshake (no-auth, or username/password).
            let methods: &[u8] = if self.username.is_some() { &[0x00, 0x02] } else { &[0x00] };
            let mut greeting = vec![0x05, methods.len() as u8];
            greeting.extend_from_slice(methods);
            stream.write_all(&greeting)?;
            let mut reply = [0u8; 2];
            stream.read_exact(&mut reply)?;
            if reply[0] != 0x05 || !matches!(reply[1], 0x00 | 0x02) || (reply[1] == 0x02 && self.username.is_none()) {
                return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "upstream socks5: no acceptable auth method"));
            }
            if reply[1] == 0x02 {
                let user = self.username.as_deref().unwrap_or("");
                let pass = self.password.as_deref().unwrap_or("");
                let mut auth = vec![0x01, user.len() as u8];
                auth.extend_from_slice(user.as_bytes());
                auth.push(pass.len() as u8);
                auth.extend_from_slice(pass.as_bytes());
                stream.write_all(&auth)?;
                let mut auth_reply = [0u8; 2];
                stream.read_exact(&mut auth_reply)?;
                if auth_reply[0] != 0x01 || auth_reply[1] != 0x00 {
                    return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "upstream socks5: auth refused"));
                }
            }
            let mut request = vec![0x05, 0x01, 0x00];
            if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
                request.push(0x01);
                request.extend_from_slice(&ip.octets());
            } else if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
                request.push(0x04);
                request.extend_from_slice(&ip.octets());
            } else {
                request.push(0x03);
                request.push(host.len() as u8);
                request.extend_from_slice(host.as_bytes());
            }
            request.extend_from_slice(&port.to_be_bytes());
            stream.write_all(&request)?;
            let mut head = [0u8; 4];
            stream.read_exact(&mut head)?;
            if head[0] != 0x05 || head[2] != 0x00 || head[1] != 0x00 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("upstream socks5 refused CONNECT (code {})", head[1]),
                ));
            }
            let skip = match head[3] {
                0x01 => 4,
                0x04 => 16,
                0x03 => {
                    let mut len = [0u8; 1];
                    stream.read_exact(&mut len)?;
                    len[0] as usize
                }
                _ => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "upstream socks5: unknown bound address type",
                    ))
                }
            };
            let mut bound = vec![0u8; skip + 2];
            stream.read_exact(&mut bound)?;
            Ok((stream, Vec::new()))
        }
    }
}

/// Read an upstream proxy's response header block; returns its status code
/// and any bytes already read past the headers.
fn read_proxy_headers(stream: &mut TcpStream) -> std::io::Result<(u16, Vec<u8>)> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let end = find(&buf, b"\r\n\r\n").map(|at| (at, at + 4)).or_else(|| find(&buf, b"\n\n").map(|at| (at, at + 2)));
        if let Some((at, past)) = end {
            let head = String::from_utf8_lossy(&buf[..at]).into_owned();
            let status = head
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|code| code.parse().ok())
                .unwrap_or(0);
            return Ok((status, buf[past..].to_vec()));
        }
        if buf.len() > 64 * 1024 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "upstream proxy headers too large"));
        }
        match stream.read(&mut chunk)? {
            0 => return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "upstream proxy closed during CONNECT")),
            n => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

/// Resolve + connect host-side. Only ever called for allowlisted hosts, so
/// DNS for denied hosts never leaves the machine (no DNS exfil shape).
fn connect_upstream(ctx: &ProxyContext, scheme: &str, host: &str, port: u16) -> std::io::Result<(TcpStream, Vec<u8>)> {
    let host = sandbox_policy::normalize_host(host);
    if let Some(upstream) = ctx.upstream.as_ref().and_then(|proxies| proxies.select(scheme, &host, port)) {
        return upstream.tunnel(&host, port);
    }
    let addrs: Vec<std::net::SocketAddr> = if host == "localhost" || host.ends_with(".localhost") {
        vec![std::net::SocketAddr::from(([127, 0, 0, 1], port))]
    } else {
        (host.as_str(), port).to_socket_addrs()?.collect()
    };
    let mut last = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(5)) {
            Ok(stream) => return Ok((stream, Vec::new())),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no addresses")))
}

fn relay(mut client: UnixStream, mut upstream: TcpStream, leftover: Vec<u8>) {
    if !leftover.is_empty() && client.write_all(&leftover).is_err() {
        return;
    }
    let _ = client.set_read_timeout(None);
    let _ = upstream.set_read_timeout(None);
    let mut client_read = match client.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let mut upstream_write = match upstream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let up = std::thread::spawn(move || {
        let _ = std::io::copy(&mut client_read, &mut upstream_write);
        let _ = upstream_write.shutdown(std::net::Shutdown::Write);
    });
    let _ = std::io::copy(&mut upstream, &mut client);
    let _ = client.shutdown(std::net::Shutdown::Write);
    let _ = up.join();
}

fn handle(stream: UnixStream, ctx: &ProxyContext, writer: &Mutex<Option<UnixStream>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    // MSG_PEEK sniff (UnixStream::peek is unstable): 0x05 = SOCKS5, else HTTP.
    let mut first = [0u8; 1];
    let peeked = {
        use std::os::unix::io::AsRawFd;
        unsafe {
            libc::recv(
                stream.as_raw_fd(),
                first.as_mut_ptr() as *mut libc::c_void,
                1,
                libc::MSG_PEEK,
            )
        }
    };
    if peeked <= 0 {
        return;
    }
    if first[0] == 0x05 {
        handle_socks5(stream, ctx, writer);
    } else {
        handle_http(stream, ctx, writer);
    }
}

/// A host the allowlist check and the upstream proxy will parse the same
/// way: hostname characters or an IP literal, no userinfo `@`, no `/`.
/// Anything else is a parser-differential attempt and is refused outright.
fn valid_host(host: &str) -> bool {
    let host = sandbox_policy::normalize_host(host);
    if host.is_empty() || host.len() > 255 || !host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | ':')) {
        return false;
    }
    if host.contains(':') {
        // Colon hosts must be real IPv6 literals, never `x:y.example.com`.
        return host.parse::<std::net::Ipv6Addr>().is_ok();
    }
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    // Non-canonical numeric forms (`0177.0.0.1`, `127.1`, `2130706433`,
    // `0x7f000001`) are loopback to resolvers/upstreams but not to Rust's
    // strict parser or the wildcard-IP guard: refuse them outright.
    let numeric_label = |label: &str| {
        !label.is_empty()
            && (label.bytes().all(|b| b.is_ascii_digit())
                || label.strip_prefix("0x").map(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())).unwrap_or(false))
    };
    !host.split('.').all(numeric_label)
}

/// One plain-HTTP request's body framing, enforced so pipelined bytes past
/// the checked request are never forwarded upstream.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BodyFraming {
    None,
    Length(u64),
    Chunked,
}

/// Validate header lines (no controls/bare CR, valid `name:`) and derive the
/// single body framing. Ambiguous framing (CL+TE, differing/duplicate CL,
/// non-chunked TE) is refused.
fn parse_framing(lines: &[&str]) -> Option<BodyFraming> {
    let mut content_length: Option<u64> = None;
    let mut chunked = false;
    for line in lines {
        if line.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f) {
            return None;
        }
        if line.starts_with([' ', '\t']) {
            return None; // obs-fold: recipients disagree on unfolding
        }
        let (name, value) = line.split_once(':')?;
        if name.ends_with([' ', '\t']) {
            return None; // space before colon
        }
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)) {
            return None;
        }
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            // RFC allows a comma list only when every value is identical.
            let mut parsed = None;
            for part in value.split(',') {
                let part = part.trim();
                if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let n: u64 = part.parse().ok()?;
                if parsed.map(|p| p != n).unwrap_or(false) {
                    return None;
                }
                parsed = Some(n);
            }
            let n = parsed?;
            if content_length.map(|existing| existing != n).unwrap_or(false) {
                return None;
            }
            content_length = Some(n);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !value.eq_ignore_ascii_case("chunked") {
                return None;
            }
            chunked = true;
        }
    }
    match (content_length, chunked) {
        (Some(_), true) => None,
        (Some(n), false) => Some(BodyFraming::Length(n)),
        (None, true) => Some(BodyFraming::Chunked),
        (None, false) => Some(BodyFraming::None),
    }
}

/// Forward exactly one request body (already-buffered bytes first), then
/// stop: pipelined bytes after the body never reach the upstream.
fn forward_body(mut client: UnixStream, initial: Vec<u8>, mut upstream: TcpStream, framing: BodyFraming) {
    struct Source {
        stream: UnixStream,
        buf: Vec<u8>,
        pos: usize,
    }
    impl Source {
        fn fill(&mut self) -> bool {
            if self.pos < self.buf.len() {
                return true;
            }
            self.buf.clear();
            self.pos = 0;
            let mut chunk = [0u8; 8192];
            match self.stream.read(&mut chunk) {
                Ok(0) | Err(_) => false,
                Ok(n) => {
                    self.buf.extend_from_slice(&chunk[..n]);
                    true
                }
            }
        }
        fn take(&mut self, want: usize, out: &mut TcpStream) -> bool {
            let mut left = want;
            while left > 0 {
                if !self.fill() {
                    return false;
                }
                let n = left.min(self.buf.len() - self.pos);
                if out.write_all(&self.buf[self.pos..self.pos + n]).is_err() {
                    return false;
                }
                self.pos += n;
                left -= n;
            }
            true
        }
        fn line(&mut self) -> Option<Vec<u8>> {
            let mut line = Vec::new();
            loop {
                if !self.fill() {
                    return None;
                }
                let byte = self.buf[self.pos];
                self.pos += 1;
                line.push(byte);
                if line.len() > 8192 {
                    return None;
                }
                if byte == b'\n' {
                    return Some(line);
                }
            }
        }
    }
    let mut source = Source { stream: client.try_clone().unwrap_or(client), buf: initial, pos: 0 };
    let ok = match framing {
        BodyFraming::None => true,
        BodyFraming::Length(n) => {
            let mut left = n;
            let mut ok = true;
            while left > 0 && ok {
                let step = left.min(8192) as usize;
                ok = source.take(step, &mut upstream);
                left -= step as u64;
            }
            ok
        }
        BodyFraming::Chunked => {
            // Every framing line is validated BEFORE any of it crosses, and
            // re-emitted canonically, so a bare-CR smuggled line can never
            // become a pipelined request at a CR-tolerant upstream.
            let mut ok = true;
            'chunks: loop {
                let Some(raw) = source.line() else {
                    ok = false;
                    break;
                };
                let text = String::from_utf8_lossy(&raw);
                let text = text.trim_end_matches(['\r', '\n']);
                if text.bytes().any(|b| b < 0x20 || b == 0x7f) {
                    ok = false;
                    break;
                }
                let (size_text, extension) = match text.split_once(';') {
                    Some((size, ext)) => (size, Some(ext)),
                    None => (text, None),
                };
                if size_text.is_empty()
                    || !size_text.bytes().all(|b| b.is_ascii_hexdigit())
                    || extension.map(|ext| ext.bytes().any(|b| !(0x20..0x7f).contains(&b))).unwrap_or(false)
                {
                    ok = false;
                    break;
                }
                let Ok(size) = u64::from_str_radix(size_text, 16) else {
                    ok = false;
                    break;
                };
                if upstream.write_all(format!("{size:x}\r\n").as_bytes()).is_err() {
                    ok = false;
                    break;
                }
                if size == 0 {
                    loop {
                        let Some(raw) = source.line() else {
                            ok = false;
                            break 'chunks;
                        };
                        let trailer = String::from_utf8_lossy(&raw);
                        let trailer = trailer.trim_end_matches(['\r', '\n']);
                        if trailer.is_empty() {
                            let _ = upstream.write_all(b"\r\n");
                            break 'chunks;
                        }
                        let name = trailer.split(':').next().unwrap_or("");
                        let forbidden = [
                            "content-length",
                            "transfer-encoding",
                            "host",
                            "proxy-authorization",
                            "proxy-connection",
                            "connection",
                            "trailer",
                            "te",
                        ]
                        .iter()
                        .any(|f| name.eq_ignore_ascii_case(f));
                        if forbidden || parse_framing(&[trailer]).is_none() {
                            ok = false;
                            break 'chunks;
                        }
                        if upstream.write_all(format!("{trailer}\r\n").as_bytes()).is_err() {
                            ok = false;
                            break 'chunks;
                        }
                    }
                }
                let mut left = size;
                while left > 0 && ok {
                    let step = left.min(8192) as usize;
                    ok = source.take(step, &mut upstream);
                    left -= step as u64;
                }
                if !ok {
                    break;
                }
                match source.line() {
                    Some(end) if end == b"\r\n" || end == b"\n" => {
                        if upstream.write_all(b"\r\n").is_err() {
                            ok = false;
                            break;
                        }
                    }
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            ok
        }
    };
    let _ = ok;
    let _ = upstream.shutdown(std::net::Shutdown::Write);
}

/// Split `host:port` (bracketed IPv6 aware); default port when absent.
fn split_authority(authority: &str, default_port: u16) -> (String, u16) {
    let authority = authority.trim();
    if let Some(rest) = authority.strip_prefix('[') {
        if let Some((host, tail)) = rest.split_once(']') {
            let port = tail.strip_prefix(':').and_then(|p| p.parse().ok()).unwrap_or(default_port);
            return (host.to_string(), port);
        }
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => (host.to_string(), port.parse().unwrap_or(default_port)),
        _ => (authority.to_string(), default_port),
    }
}

fn handle_http(mut stream: UnixStream, ctx: &ProxyContext, writer: &Mutex<Option<UnixStream>>) {
    // Read the header block (cap 64 KiB); keep any body bytes already read.
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(at) = find(&buf, b"\r\n\r\n") {
            break at + 4;
        }
        if let Some(at) = find(&buf, b"\n\n") {
            break at + 2;
        }
        if buf.len() > 64 * 1024 {
            return;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.lines();
    let Some(request_line) = lines.next() else { return };
    if request_line.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f) {
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let header_lines: Vec<&str> = lines.filter(|line| !line.is_empty()).collect();
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else { return };
    let version = parts.next().unwrap_or("HTTP/1.1");
    if !matches!(version, "HTTP/1.0" | "HTTP/1.1")
        || method.is_empty()
        || !method.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        || parse_framing(&header_lines).is_none()
    {
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let framing = parse_framing(&header_lines).unwrap_or(BodyFraming::None);

    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = split_authority(target, 443);
        if !valid_host(&host) {
            let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
        if !sandbox_policy::is_allowed(&ctx.policy, &host, port) {
            deny(ctx, writer, &host, port);
            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
        match connect_upstream(ctx, "https", &host, port) {
            Ok((mut upstream, leftover)) => {
                // Forward any client bytes already read past the CONNECT
                // headers (optimistic TLS ClientHello) before relaying.
                if buf.len() > header_end {
                    let _ = upstream.write_all(&buf[header_end..]);
                }
                if stream.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").is_ok() {
                    relay(stream, upstream, leftover);
                }
            }
            Err(_) => {
                let _ = stream.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
        return;
    }

    // Plain HTTP: absolute-form from a proxy-aware client, or origin-form
    // with a Host header.
    let (host, port, path) = if let Some(rest) = target.strip_prefix("http://").or_else(|| target.strip_prefix("https://")) {
        let (authority, path) = match rest.find('/') {
            Some(at) => (&rest[..at], &rest[at..]),
            None => (rest, "/"),
        };
        let (host, port) = split_authority(authority, 80);
        (host, port, path.to_string())
    } else {
        let host_header = header_lines
            .iter()
            .find_map(|line| line.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("host")).map(|(_, v)| v.trim().to_string()))
            .unwrap_or_default();
        let (host, port) = split_authority(&host_header, 80);
        (host, port, target.to_string())
    };
    if !valid_host(&host) {
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    if !sandbox_policy::is_allowed(&ctx.policy, &host, port) {
        deny(ctx, writer, &host, port);
        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    // Plain HTTP through an upstream proxy keeps absolute-form (many egress
    // proxies refuse CONNECT to port 80); direct rewrites to origin-form.
    let scheme = if target.starts_with("https://") { "https" } else { "http" };
    let upstream_proxy = ctx.upstream.as_ref().and_then(|proxies| proxies.select(scheme, &host, port)).cloned();
    let connected = match &upstream_proxy {
        Some(proxy) if proxy.scheme == "http" => proxy.connect_proxy().map(|stream| (stream, Vec::new())),
        _ => connect_upstream(ctx, scheme, &host, port),
    };
    match connected {
        Ok((mut upstream, leftover)) => {
            // Strip agent-supplied proxy headers: ours (if any) is the only
            // Proxy-Authorization the upstream ever sees.
            let rest_owned: String = head[request_line.len()..]
                .lines()
                .filter(|line| !line.is_empty())
                .filter(|line| {
                    let name = line.split(':').next().unwrap_or("").trim();
                    !name.eq_ignore_ascii_case("proxy-authorization")
                        && !name.eq_ignore_ascii_case("proxy-connection")
                        && !name.eq_ignore_ascii_case("connection")
                        && !name.eq_ignore_ascii_case("host")
                        && !name.eq_ignore_ascii_case("content-length")
                        && !name.eq_ignore_ascii_case("transfer-encoding")
                })
                .collect::<Vec<_>>()
                .join("\r\n");
            let framing_header = match framing {
                BodyFraming::Length(n) => format!("\r\nContent-Length: {n}"),
                BodyFraming::Chunked => "\r\nTransfer-Encoding: chunked".to_string(),
                BodyFraming::None => String::new(),
            };
            let rest = if rest_owned.is_empty() {
                format!("{framing_header}\r\n\r\n")
            } else {
                format!("\r\n{rest_owned}{framing_header}\r\n\r\n")
            };
            let rest = rest.as_str();
            let rewritten = match &upstream_proxy {
                Some(proxy) if proxy.scheme == "http" => {
                    // Reconstruct from the checked host:port + path, never
                    // forward the agent's target verbatim (userinfo/parser
                    // differentials would let the upstream fetch another host).
                    let path = if path.starts_with('/') { path.clone() } else { format!("/{path}") };
                    let authority = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
                    let absolute = format!("{scheme}://{authority}{path}");
                    let auth = proxy
                        .basic_auth()
                        .map(|auth| format!("Proxy-Authorization: {auth}\r\n"))
                        .unwrap_or_default();
                    // Checked Host (no absolute-form/Host mismatch) and
                    // Connection: close; body framing is enforced in
                    // forward_body so pipelined bytes never cross.
                    let rest = rest.trim_end_matches(['\r', '\n']);
                    format!(
                        "{method} {absolute} {version}{rest}\r\nHost: {authority}\r\nConnection: close\r\nProxy-Connection: close\r\n{auth}\r\n"
                    )
                }
                _ => {
                    let authority = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
                    let rest = rest.trim_end_matches(['\r', '\n']);
                    format!(
                        "{method} {} {version}{rest}\r\nHost: {authority}\r\nConnection: close\r\n\r\n",
                        if path.starts_with('/') { path.clone() } else { format!("/{path}") }
                    )
                }
            };
            if upstream.write_all(rewritten.as_bytes()).is_err() {
                return;
            }
            // Exactly one body crosses; pipelined bytes after it are dropped
            // with the connection, never forwarded past the allowlist check.
            let initial = buf[header_end..].to_vec();
            let body_client = match stream.try_clone() {
                Ok(clone) => clone,
                Err(_) => return,
            };
            let body_upstream = match upstream.try_clone() {
                Ok(clone) => clone,
                Err(_) => return,
            };
            let body_thread = std::thread::spawn(move || forward_body(body_client, initial, body_upstream, framing));
            if !leftover.is_empty() {
                let _ = stream.write_all(&leftover);
            }
            let _ = upstream.set_read_timeout(None);
            let mut client_write = stream;
            let _ = std::io::copy(&mut upstream, &mut client_write);
            let _ = client_write.shutdown(std::net::Shutdown::Both);
            let _ = upstream.shutdown(std::net::Shutdown::Both);
            let _ = body_thread.join();
        }
        Err(_) => {
            let _ = stream.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn handle_socks5(mut stream: UnixStream, ctx: &ProxyContext, writer: &Mutex<Option<UnixStream>>) {
    let mut greeting = [0u8; 2];
    if stream.read_exact(&mut greeting).is_err() || greeting[0] != 0x05 {
        return;
    }
    let mut methods = vec![0u8; greeting[1] as usize];
    if stream.read_exact(&mut methods).is_err() {
        return;
    }
    if stream.write_all(&[0x05, 0x00]).is_err() {
        return;
    }
    let mut head = [0u8; 4];
    if stream.read_exact(&mut head).is_err() || head[0] != 0x05 {
        return;
    }
    let command = head[1];
    let host = match head[3] {
        0x01 => {
            let mut ip = [0u8; 4];
            if stream.read_exact(&mut ip).is_err() {
                return;
            }
            std::net::Ipv4Addr::from(ip).to_string()
        }
        0x03 => {
            let mut len = [0u8; 1];
            if stream.read_exact(&mut len).is_err() {
                return;
            }
            let mut name = vec![0u8; len[0] as usize];
            if stream.read_exact(&mut name).is_err() {
                return;
            }
            String::from_utf8_lossy(&name).into_owned()
        }
        0x04 => {
            let mut ip = [0u8; 16];
            if stream.read_exact(&mut ip).is_err() {
                return;
            }
            std::net::Ipv6Addr::from(ip).to_string()
        }
        _ => {
            let _ = stream.write_all(&[0x05, 0x08, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);
            return;
        }
    };
    let mut port_bytes = [0u8; 2];
    if stream.read_exact(&mut port_bytes).is_err() {
        return;
    }
    let port = u16::from_be_bytes(port_bytes);
    if !valid_host(&host) {
        // Same parser-differential guard as HTTP: a SOCKS domain name with
        // `@`/`/` could wildcard-match here and resolve elsewhere upstream.
        let _ = stream.write_all(&[0x05, 0x02, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);
        return;
    }
    if command != 0x01 {
        // CONNECT only; BIND/UDP ASSOCIATE are refused, not silently proxied.
        let _ = stream.write_all(&[0x05, 0x07, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);
        return;
    }
    if !sandbox_policy::is_allowed(&ctx.policy, &host, port) {
        deny(ctx, writer, &host, port);
        let _ = stream.write_all(&[0x05, 0x02, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);
        return;
    }
    let scheme = if port == 443 { "https" } else { "http" };
    match connect_upstream(ctx, scheme, &host, port) {
        Ok((upstream, leftover)) => {
            if stream.write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0]).is_ok() {
                relay(stream, upstream, leftover);
            }
        }
        Err(_) => {
            let _ = stream.write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);
        }
    }
}

/// The in-jail wrapper, written into each plan's socket directory and run as
/// `python3 /run/rally-sandbox/wrapper.py '<json config>' -- <shell> <args…>`.
/// It bridges loopback:3128 to the proxy socket, applies Landlock + seccomp
/// in the forked shell child, forwards signals, prints the structured denial
/// note(s) after the shell exits, and exits with the shell's status.
pub const WRAPPER_PY: &str = r##"
import ctypes, fcntl, json, os, platform, signal, socket, struct, sys, threading, time, warnings
warnings.filterwarnings("ignore", category=DeprecationWarning)

cfg = json.loads(sys.argv[1])
cmd = sys.argv[3:]
SOCKDIR = "/run/rally-sandbox"

ctrl = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
ctrl.connect(SOCKDIR + "/control.sock")
denials = []
denials_lock = threading.Lock()

def ctrl_reader():
    buf = b""
    try:
        while True:
            data = ctrl.recv(4096)
            if not data:
                break
            buf += data
            while b"\n" in buf:
                line, buf = buf.split(b"\n", 1)
                parts = line.decode("utf-8", "replace").split("\t")
                if len(parts) == 3 and parts[0] == "DENY":
                    with denials_lock:
                        denials.append((parts[1], parts[2]))
    except OSError:
        pass

threading.Thread(target=ctrl_reader, daemon=True).start()

def relay(a, b):
    def pump(src, dst):
        try:
            while True:
                data = src.recv(65536)
                if not data:
                    break
                dst.sendall(data)
        except OSError:
            pass
        try:
            dst.shutdown(socket.SHUT_WR)
        except OSError:
            pass
    threading.Thread(target=pump, args=(a, b), daemon=True).start()
    threading.Thread(target=pump, args=(b, a), daemon=True).start()

def bridge():
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", 3128))
    srv.listen(64)
    bridge.srv = srv
    while True:
        try:
            conn, _ = srv.accept()
        except OSError:
            return
        def handle(conn=conn):
            try:
                conn.recv(1, socket.MSG_PEEK)  # sniff HTTP vs SOCKS5; proxy re-sniffs
                upstream = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                upstream.connect(SOCKDIR + "/proxy.sock")
                relay(conn, upstream)
            except OSError:
                try:
                    conn.close()
                except OSError:
                    pass
        threading.Thread(target=handle, daemon=True).start()

# A fresh network namespace has loopback DOWN; the bridge needs it up.
# We hold CAP_NET_ADMIN over our own netns inside the user namespace.
try:
    _s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    fcntl.ioctl(_s, 0x8914, struct.pack("16sH22x", b"lo", 1 | 64))  # SIOCSIFFLAGS, IFF_UP|IFF_RUNNING
    _s.close()
except OSError as exc:
    sys.stderr.write("[sandbox] cannot bring loopback up (%s); proxy bridge unavailable\n" % exc)
    sys.stderr.flush()
# Drop every capability now: CAP_NET_ADMIN was only for loopback, and the
# shell child must not inherit it (or any other) through the fork/exec.
try:
    _libc = ctypes.CDLL(None, use_errno=True)
    for _cap in range(64):
        _libc.prctl(24, _cap, 0, 0, 0)  # PR_CAPBSET_DROP
    _nr = 126 if platform.machine() in ("x86_64", "AMD64") else 91  # capset
    _hdr = struct.pack("Ii", 0x20080522, 0)
    _data = struct.pack("III", 0, 0, 0) * 2
    _libc.syscall(_nr, _hdr, _data)
except Exception:
    pass
threading.Thread(target=bridge, daemon=True).start()
# Give the bridge a moment to bind before the shell can race it.
for _ in range(100):
    try:
        probe = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        probe.settimeout(0.05)
        probe.connect(("127.0.0.1", 3128))
        probe.close()
        break
    except OSError:
        time.sleep(0.01)

def landlock():
    libc = ctypes.CDLL(None, use_errno=True)
    abi = libc.syscall(444, None, 0, 1)
    if abi < 1:
        return "unavailable (kernel ABI %d)" % abi
    EXECUTE, WRITE, READ, READDIR, IOCTL = 1, 2, 4, 8, 1 << 15
    handled = (1 << 13) - 1
    if abi >= 2:
        handled |= 1 << 13  # REFER
    if abi >= 3:
        handled |= 1 << 14  # TRUNCATE
    if abi >= 5:
        handled |= IOCTL
    ro = EXECUTE | READ | READDIR | (IOCTL if abi >= 5 else 0)
    rw = handled

    class Attr(ctypes.Structure):
        _fields_ = [("fs", ctypes.c_uint64)]

    class Rule(ctypes.Structure):
        _fields_ = [("access", ctypes.c_uint64), ("fd", ctypes.c_int)]

    attr = Attr(handled)
    ruleset = libc.syscall(444, ctypes.byref(attr), 8, 0)
    if ruleset < 0:
        return "create_ruleset failed errno %d" % ctypes.get_errno()
    ro_paths = ["/usr", "/lib", "/lib64", "/bin", "/sbin", "/etc", "/proc", SOCKDIR]
    # /dev also needs WRITE_FILE (/dev/null, tty, pts); bwrap's minimal /dev
    # contains only the standard devices, so this grants no host device.
    dev_paths = ["/dev"]
    rw_paths = ["/tmp", "/sandbox-home"] + list(cfg.get("rw") or [])
    for paths, access in ((ro_paths, ro), (dev_paths, ro | WRITE), (rw_paths, rw)):
        for path in paths:
            try:
                fd = os.open(path, os.O_PATH | os.O_CLOEXEC)
            except OSError:
                continue
            rule = Rule(access, fd)
            libc.syscall(445, ruleset, 1, ctypes.byref(rule), 0)
            os.close(fd)
    libc.prctl(38, 1, 0, 0, 0)  # PR_SET_NO_NEW_PRIVS
    if libc.syscall(446, ruleset, 0) != 0:
        return "restrict_self failed errno %d" % ctypes.get_errno()
    os.close(ruleset)
    return None

def seccomp():
    machine = platform.machine()
    if machine in ("x86_64", "AMD64"):
        arch, sys_socket, sys_socketpair = 0xC000003E, 41, 53
    elif machine in ("aarch64", "arm64"):
        arch, sys_socket, sys_socketpair = 0xC00000B7, 198, 199
    else:
        return "skipped (unknown arch %s)" % machine
    # AF_INET must stay creatable: clients reach the loopback bridge over
    # TCP. The empty network namespace (loopback only, no routes, no host
    # interfaces) is what makes direct IPs unreachable; seccomp additionally
    # blocks AF_INET6, AF_PACKET, AF_NETLINK and raw sockets outright.
    LD_W_ABS, JEQ, AND_K, RET = 0x20, 0x15, 0x54, 0x06
    ALLOW, ERRNO_EPERM = 0x7FFF0000, 0x00050001
    prog = [
        (LD_W_ABS, 0, 0, 4),                 # arch
        (JEQ, 0, 11, arch),                  # foreign arch -> allow (honest skip)
        (LD_W_ABS, 0, 0, 0),                 # nr
        (JEQ, 1, 0, sys_socket),
        (JEQ, 0, 8, sys_socketpair),
        (LD_W_ABS, 0, 0, 16),                # args[0] family
        (JEQ, 5, 0, 10),                     # AF_INET6 -> errno
        (JEQ, 4, 0, 17),                     # AF_PACKET -> errno
        (JEQ, 3, 0, 16),                     # AF_NETLINK -> errno
        (LD_W_ABS, 0, 0, 24),                # args[1] type
        (AND_K, 0, 0, 0xF),                  # SOCK_TYPE_MASK
        (JEQ, 0, 1, 3),                      # SOCK_RAW -> errno, else allow
        (RET, 0, 0, ERRNO_EPERM),
        (RET, 0, 0, ALLOW),
    ]
    raw = b"".join(struct.pack("HBBI", *insn) for insn in prog)
    buf = ctypes.create_string_buffer(raw, len(raw))

    class Fprog(ctypes.Structure):
        _fields_ = [("len", ctypes.c_ushort), ("filter", ctypes.c_void_p)]

    fprog = Fprog(len(prog), ctypes.cast(buf, ctypes.c_void_p))
    libc = ctypes.CDLL(None, use_errno=True)
    libc.prctl(38, 1, 0, 0, 0)  # PR_SET_NO_NEW_PRIVS
    if libc.prctl(22, 2, ctypes.byref(fprog), 0, 0) != 0:  # PR_SET_SECCOMP/FILTER
        return "install failed errno %d" % ctypes.get_errno()
    return None

child = [None]

def forward(sig, _frame):
    if child[0]:
        try:
            os.kill(child[0], sig)
        except OSError:
            pass

for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
    signal.signal(sig, forward)

pid = os.fork()
if pid == 0:
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, signal.SIG_DFL)
    try:
        ctrl.close()
    except OSError:
        pass
    if cfg.get("landlock"):
        problem = landlock()
        if problem:
            sys.stderr.write("[sandbox] landlock %s; continuing with bubblewrap jail only\n" % problem)
            sys.stderr.flush()
    problem = seccomp()
    if problem:
        sys.stderr.write("[sandbox] seccomp %s; direct inet sockets rely on the empty network namespace\n" % problem)
        sys.stderr.flush()
    try:
        os.execvpe(cmd[0], cmd, os.environ)
    except OSError as exc:
        sys.stderr.write("[sandbox] cannot exec %s: %s\n" % (cmd[0], exc))
        os._exit(127)
child[0] = pid
while True:
    try:
        _, status = os.waitpid(pid, 0)
        break
    except InterruptedError:
        continue
time.sleep(0.15)  # let final DENY lines land before reporting
seen = []
with denials_lock:
    for host, port in denials:
        if (host, port) not in seen:
            seen.append((host, port))
for host, port in seen:
    sys.stderr.write(
        "[sandbox] network denied: %s:%s not allowlisted; do not retry unless the owner approves; approval card queued\n" % (host, port)
    )
sys.stderr.flush()
try:
    ctrl.close()
except OSError:
    pass
if os.WIFEXITED(status):
    sys.exit(os.WEXITSTATUS(status))
sys.exit(128 + os.WTERMSIG(status))
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn parse_proxy_url_shapes() {
        let proxy = parse_proxy_url("http://user:p%40ss@proxy.local:3128").unwrap();
        assert_eq!((proxy.scheme.as_str(), proxy.host.as_str(), proxy.port), ("http", "proxy.local", 3128));
        assert_eq!(proxy.username.as_deref(), Some("user"));
        assert_eq!(proxy.password.as_deref(), Some("p@ss"));
        assert!(!format!("{proxy:?}").contains("p@ss"), "credentials never in Debug");
        assert_eq!(parse_proxy_url("proxy.local").unwrap().port, 3128);
        assert_eq!(parse_proxy_url("socks5h://127.0.0.1").unwrap().port, 1080);
        assert!(parse_proxy_url("https://proxy.local:8443").is_none(), "TLS-to-proxy unsupported, honest None");
        assert!(parse_proxy_url("").is_none());
        assert_eq!(base64(b"user:pass"), "dXNlcjpwYXNz");
    }

    #[test]
    fn select_respects_scheme_no_proxy_and_localhost() {
        let proxies = UpstreamProxies::from_env(|name| match name {
            "https_proxy" => Some("http://secure-proxy:3128".to_string()),
            "http_proxy" => Some("http://plain-proxy:3128".to_string()),
            "no_proxy" => Some("internal.example.com,.corp.local,exact.test:8443".to_string()),
            _ => None,
        });
        assert_eq!(proxies.select("https", "example.com", 443).unwrap().host, "secure-proxy");
        assert_eq!(proxies.select("http", "example.com", 80).unwrap().host, "plain-proxy");
        assert!(proxies.select("https", "localhost", 443).is_none());
        assert!(proxies.select("https", "127.0.0.1", 443).is_none(), "loopback IP never chains to egress proxy");
        assert!(proxies.select("http", "::1", 80).is_none());
        assert!(proxies.select("https", "api.internal.example.com", 443).is_none());
        assert!(proxies.select("https", "host.corp.local", 443).is_none());
        assert!(proxies.select("https", "exact.test", 8443).is_none());
        assert!(proxies.select("https", "exact.test", 443).is_some(), "port-scoped NO_PROXY only bypasses that port");
    }

    /// Fake upstream HTTP proxy: answers one CONNECT, echoes the request head
    /// back through the tunnel so the test can assert auth + authority.
    fn fake_upstream() -> (u16, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while find(&buf, b"\r\n\r\n").is_none() {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&buf).into_owned();
                let _ = tx.send(head);
                let _ = stream.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\ntunneled");
            }
        });
        (port, rx)
    }

    #[test]
    fn valid_host_rejects_parser_differentials() {
        assert!(valid_host("example.com"));
        assert!(valid_host("127.0.0.1"));
        assert!(valid_host("::1"));
        assert!(!valid_host("allowed.com:80@evil.com"));
        assert!(!valid_host("evil.com/.example.com"));
        assert!(!valid_host(""));
        assert!(!valid_host(&"a".repeat(256)));
        assert!(!valid_host("0177.0.0.1"), "octal loopback form");
        assert!(!valid_host("127.1"), "short loopback form");
        assert!(!valid_host("2130706433"), "decimal loopback form");
        assert!(!valid_host("0x7f000001"), "hex loopback form");
        assert!(!valid_host("x:y.example.com"), "colon host that is not IPv6");
        assert!(valid_host("::ffff:127.0.0.1"));
        assert!(valid_host("123.example.com"), "numeric label with a name is a hostname");
    }

    #[test]
    fn framing_rejects_ambiguity_and_controls() {
        assert_eq!(parse_framing(&["Content-Length: 5"]), Some(BodyFraming::Length(5)));
        assert_eq!(parse_framing(&["Content-Length: 5, 5"]), Some(BodyFraming::Length(5)));
        assert_eq!(parse_framing(&["Transfer-Encoding: chunked"]), Some(BodyFraming::Chunked));
        assert_eq!(parse_framing(&[]), Some(BodyFraming::None));
        assert_eq!(parse_framing(&["Content-Length: 5", "Transfer-Encoding: chunked"]), None);
        assert_eq!(parse_framing(&["Content-Length: 5", "Content-Length: 6"]), None);
        assert_eq!(parse_framing(&["Transfer-Encoding: gzip"]), None);
        assert_eq!(parse_framing(&["Bad Header: x"]), None);
        assert_eq!(parse_framing(&["X-Test: a\rb"]), None, "bare CR injection");
        assert_eq!(parse_framing(&["folded continuation"]), None);
        assert_eq!(parse_framing(&[" Content-Length: 5"]), None, "obs-fold");
        assert_eq!(parse_framing(&["Content-Length : 5"]), None, "space before colon");
        assert_eq!(parse_framing(&["Content-Length: +5"]), None);
        assert_eq!(parse_framing(&["Transfer-Encoding: chunked", "Transfer-Encoding: chunked"]), None);
    }

    #[test]
    fn pipelined_second_request_never_reaches_upstream() {
        // Fake upstream HTTP proxy: capture everything, answer once the
        // client side half-closes, then close.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream_port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut captured = Vec::new();
                let _ = stream.read_to_end(&mut captured);
                let _ = tx.send(String::from_utf8_lossy(&captured).into_owned());
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            }
        });
        let ctx = ProxyContext {
            policy: SandboxPolicy { allowed_domains: vec!["allowed.test".to_string()], ..Default::default() },
            command: "curl".to_string(),
            cwd: "/tmp".to_string(),
            workspace: "/tmp".to_string(),
            session_id: None,
            upstream: Some(UpstreamProxies::from_env_for_test(upstream_port)),
            cleanup_files: Vec::new(),
        };
        let writer = Mutex::new(None);
        let (mut client, server) = UnixStream::pair().unwrap();
        let handle_thread = std::thread::spawn(move || handle_http(server, &ctx, &writer));
        client
            .write_all(
                b"GET http://allowed.test/ HTTP/1.1\r\nHost: allowed.test\r\nContent-Length: 0\r\n\r\nGET http://evil.test/ HTTP/1.1\r\nHost: evil.test\r\n\r\n",
            )
            .unwrap();
        let mut response = String::new();
        let _ = client.read_to_string(&mut response);
        let _ = handle_thread.join();
        let captured = rx.recv().unwrap();
        assert!(captured.contains("GET http://allowed.test:80/"), "{captured}");
        assert!(!captured.contains("evil.test"), "pipelined request leaked upstream: {captured}");
        assert!(response.contains("200 OK"), "{response}");
    }

    #[test]
    fn tunnel_chains_through_upstream_with_auth() {
        let (port, rx) = fake_upstream();
        let proxy = parse_proxy_url(&format!("http://user:pass@127.0.0.1:{port}")).unwrap();
        let (stream, leftover) = proxy.tunnel("example.com", 443).unwrap();
        let head = rx.recv().unwrap();
        assert!(head.starts_with("CONNECT example.com:443 HTTP/1.1"), "{head}");
        assert!(head.contains("Proxy-Authorization: Basic dXNlcjpwYXNz"), "{head}");
        assert_eq!(leftover, b"tunneled", "bytes past proxy headers reach the client");
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    #[test]
    fn chunked_bare_cr_smuggle_never_reaches_upstream() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream_port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut captured = Vec::new();
                let _ = stream.read_to_end(&mut captured);
                let _ = tx.send(String::from_utf8_lossy(&captured).into_owned());
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            }
        });
        let ctx = ProxyContext {
            policy: SandboxPolicy { allowed_domains: vec!["allowed.test".to_string()], ..Default::default() },
            command: "curl".to_string(),
            cwd: "/tmp".to_string(),
            workspace: "/tmp".to_string(),
            session_id: None,
            upstream: Some(UpstreamProxies::from_env_for_test(upstream_port)),
            cleanup_files: Vec::new(),
        };
        let writer = Mutex::new(None);
        let (mut client, server) = UnixStream::pair().unwrap();
        let handle_thread = std::thread::spawn(move || handle_http(server, &ctx, &writer));
        client
            .write_all(
                b"POST http://allowed.test/ HTTP/1.1\r\nHost: allowed.test\r\nTransfer-Encoding: chunked\r\n\r\n0\r\rGET http://evil.test/ HTTP/1.1\rHost: evil.test\r\r\n",
            )
            .unwrap();
        let mut response = String::new();
        let _ = client.read_to_string(&mut response);
        let _ = handle_thread.join();
        let captured = rx.recv().unwrap();
        assert!(!captured.contains("evil.test"), "bare-CR smuggle leaked upstream: {captured:?}");
    }
}
