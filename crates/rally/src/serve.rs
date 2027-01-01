//! `opencode serve` (`handlers/serve.ts`, `server-process.ts`): foreground, `--stdio` (private
//! standalone child) and `--service` (background service election + registration) modes.

use std::time::{Duration, Instant};

use rally_server::service::{Registration, write_registration};
use rally_server::webui::WebUiSource;
use rally_util::Global;
use rally_util::version::{CHANNEL, VERSION};

use crate::service::{self, ServiceConfig};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Default,
    Service,
    Stdio,
}

pub struct Options {
    pub mode: Mode,
    pub hostname: Option<String>,
    pub port: Option<i64>,
    pub cors: Option<Vec<String>>,
}

fn service_url(hostname: &str, port: u16) -> String {
    if hostname.contains(':') { format!("http://[{hostname}]:{port}") } else { format!("http://{hostname}:{port}") }
}

fn addr_in_use(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::AddrInUse))
        || e.to_string().contains("Address already in use")
}

fn server_options(
    hostname: &str,
    port: Option<u16>,
    cors: Vec<String>,
    password: &str,
    global: &Global,
    web_ui: &WebUiSource,
) -> rally_server::ServerOptions {
    rally_server::ServerOptions {
        hostname: hostname.to_string(),
        port,
        password: Some(password.to_string()),
        cors,
        version: VERSION.to_string(),
        rally_build: crate::BUILD.map(str::to_string),
        tmp_dir: global.tmp.display().to_string(),
        cwd: None,
        web_ui: Some(web_ui.clone()),
        ready: false,
        // `/api/rally/*` is not a server option here: `rally_backend::start` registers the engine as the
        // `RallyApi` implementation (the import must run in this process, next to the database).
        rally: None,
    }
}

/// The live permission registry, behind `rally_connect::chat::Fleet`.
///
/// This is the one piece of responder state the database cannot supply, and the only reason the
/// relay ops need the runtime at all. It lives here rather than in `rally-connect` so that crate
/// stays a transport and does not link core's provider/plugin tree.
/// The live permission registry **and the event bus**, behind `rally_connect::chat::Fleet`.
///
/// The bus is what makes the fleet watch work from the peer's side: `Fleet::watch` hands a
/// subscriber to `rally_connect::fleet_watch`, which re-reads this machine's store on every event a
/// rail row would notice. Without it a `rally serve` deployment could answer a `chat.fleetWatch`
/// with a snapshot and never push again — every driver would silently fall back to polling.
struct LivePermissions {
    permissions: std::sync::Arc<rally_core::permission::Permissions>,
    bus: std::sync::Arc<rally_core::bus::Bus>,
}

impl rally_connect::chat::Fleet for LivePermissions {
    fn pending(&self) -> Vec<rally_connect::chat::Pending> {
        self.permissions
            .list_with_agent()
            .into_iter()
            .map(|(r, agent)| rally_connect::chat::Pending {
                id: r.id,
                session: r.session_id,
                action: r.action,
                resources: r.resources,
                agent,
            })
            .collect()
    }

    fn reply<'a>(
        &'a self,
        request: &'a str,
        decision: rally_connect::chat::Decision,
        message: Option<String>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
        let reply = match decision {
            rally_connect::chat::Decision::Once => rally_core::permission::Reply::Once,
            rally_connect::chat::Decision::Always => rally_core::permission::Reply::Always,
            rally_connect::chat::Decision::Reject => rally_core::permission::Reply::Reject,
        };
        // `reply` only fails when the request is gone — it was answered or abandoned after the
        // ownership check. That is the same "not found" the HTTP route reports, so a remote client
        // can retry or refresh its fleet instead of showing a raw request id.
        Box::pin(async move {
            self.permissions.reply(request, reply, message).await.map_err(|_| "permission not found".to_string())
        })
    }

    /// Everything this machine commits, from now on. `fleet_watch` filters it to the events the rail
    /// draws and re-reads the store; nothing is decided here.
    fn watch(&self, _requester: &str) -> Option<tokio::sync::broadcast::Receiver<std::sync::Arc<rally_schema::event::Envelope>>> {
        Some(self.bus.subscribe())
    }
}

/// Start the Connect heartbeat once the runtime (and therefore the database) exists.
///
/// The loop keeps this machine visible as online, accepts projects pushed with `rally connect share`,
/// and answers `rally connect chat` requests against our own sessions. With no `connect.json` it
/// returns `None` and `rally serve` continues unchanged.
fn spawn_connect(rt: &crate::runtime::Runtime, global: &Global) {
    install_fleet_reader(rt, global);
    let share_root = rally_connect::presence::default_share_root(&global.data);
    // Spelled out: the trait object is the type `spawn` wants, so the coercion is explicit here
    // rather than inferred through the `Option`.
    let fleet: std::sync::Arc<dyn rally_connect::chat::Fleet> = std::sync::Arc::new(LivePermissions {
        permissions: rt.app.permissions.clone(),
        bus: std::sync::Arc::new(rt.app.bus.clone()),
    });
    // The relay HTTP bridge answers `ChatOp::Http` by calling this machine's own
    // `rally serve`. Its URL and password come from the live service registration
    // (authoritative) or, failing that, the saved service config.
    let http = local_http_bridge(global);
    if http.is_none() {
        tracing::debug!("no local service registration/config; relay HTTP bridge disabled");
    }
    let turn = turn_policy(global);
    if rally_connect::presence::spawn(&global.config, &share_root, rt.app.db.clone(), Some(fleet), http, turn).is_none() {
        tracing::debug!("Connect is not configured; no heartbeat");
    }
}

/// Give `machine.list` a read-only view of the same device list the fleet rail shows. The reader
/// only projects public fields (`id`, `name`, presence, advertised agents): relay keys, account
/// tokens and turn offers never cross into a tool result.
fn install_fleet_reader(rt: &crate::runtime::Runtime, global: &Global) {
    let config_dir = global.config.clone();
    let reader: rally_core::app::FleetDevices = std::sync::Arc::new(move || {
        let config_dir = config_dir.clone();
        Box::pin(async move {
            let now = rally_connect::now_ms();
            rally_connect::fleet::snapshot(&config_dir)
                .await
                .into_iter()
                .map(|d| rally_tools::host::FleetDevice {
                    id: d.id,
                    name: d.name,
                    online: d.last_seen > 0 && now.saturating_sub(d.last_seen) < rally_connect::ONLINE_WINDOW_MS,
                    last_seen: d.last_seen,
                    agents: d.harnesses,
                })
                .collect()
        })
    });
    let _ = rt.app.fleet_devices.set(reader);
}

/// This machine's `fleet` block: whether a device driving one of its chats may supply that
/// provider's credential, and which devices may.
///
/// Read once at startup from the global config directory only. The block is a property of *this
/// machine* — whether it takes a secret from a peer — so a project's checked-out config must not be
/// able to turn it on, and the answer must not change under a running heartbeat. An unreadable or
/// absent file means "declines", which is what a machine that never opted in should do.
fn turn_policy(global: &Global) -> rally_connect::chat::TurnPolicy {
    let entries = rally_config::load::load_directory(&global.config).unwrap_or_default();
    let (accept, trusted) = rally_config::fold::fleet(&entries);
    rally_connect::chat::TurnPolicy { accept, trusted }
}

/// Where this machine's `rally serve` listens, and the password it expects.
///
/// A managed service writes both to its registration file at startup, so that
/// is the first choice. A plain `rally serve` has no registration; in that case
/// the saved `service.json` (or the channel's default port) is the best guess.
/// The password is never sent to the relay — it is only used locally here.
fn local_http_bridge(global: &Global) -> Option<rally_connect::http::HttpBridge> {
    let registration_file = global.state.join(service::filename(CHANNEL));
    if let Some(reg) = rally_server::service::read_registration(&registration_file) {
        return Some(rally_connect::http::HttpBridge { base_url: reg.url, password: reg.password });
    }
    let info = ServiceConfig::new(global).read();
    if info.disabled == Some(true) {
        return None;
    }
    let hostname = info.hostname.unwrap_or_else(|| "127.0.0.1".into());
    let port = info.port.unwrap_or_else(|| service::default_port(CHANNEL) as i64) as u16;
    Some(rally_connect::http::HttpBridge { base_url: service_url(&hostname, port), password: info.password })
}

/// Wait for a stop signal (`signals.rs`: SIGINT, SIGTERM, and SIGHUP with a terminal) and log which one ended
/// the server: a managed service is detached, so this line is the only trace of who stopped it. The teardown that
/// follows gets `ShutdownDeadline`'s 10 s; a second signal exits at once. `main` then exits 130 or 143.
async fn wait_for_signal() {
    let name = crate::signals::stopped().await;
    tracing::info!(signal = name, "server stopping");
}

pub async fn run(global: &Global, opts: Options) -> anyhow::Result<i32> {
    // `RALLY_PTY_HANDOFF` (published by the client that stopped the previous service) is
    // consumed at boot by the backend (`rally_persistent_pty::handoff::take_from_env()`); here it is
    // only validated so an unusable ticket is dropped with upstream's warning.
    if let Some(handoff) = rally_util::variable::env_var("PTY_HANDOFF") {
        let valid = serde_json::from_str::<serde_json::Value>(&handoff).ok().is_some_and(|v| {
            v.get("directory").is_some_and(|x| x.is_string())
                && v.get("instanceID").is_some_and(|x| x.is_string())
                && v.get("ticket").is_some_and(|x| x.is_string())
                && v.get("expiresAt").is_some_and(|x| x.is_number())
        });
        if !valid {
            rally_persistent_pty::handoff::remove_from_env();
            tracing::warn!("Ignoring invalid PTY restart handoff; persistent terminals will start fresh");
        }
    }
    let port = match opts.port {
        Some(p) if !(0..=65_535).contains(&p) => anyhow::bail!("Invalid port: {p}"),
        Some(p) => Some(p as u16),
        None => None,
    };
    // Every mode serves the web UI for non-API paths (`WebUi.handler()` in server-process.ts).
    let web_ui = crate::web_ui::load()?;
    // The Connect heartbeat is started after `runtime::build` in each mode — the responder
    // needs the app's database to answer `rally connect chat` requests. See `run_plain`/`run_service`.
    match opts.mode {
        Mode::Service => run_service(global, opts.hostname, port, opts.cors, web_ui).await,
        Mode::Stdio | Mode::Default => run_plain(global, opts.mode, opts.hostname, port, opts.cors, web_ui).await,
    }
}

async fn run_plain(
    global: &Global,
    mode: Mode,
    hostname: Option<String>,
    port: Option<u16>,
    cors: Option<Vec<String>>,
    web_ui: WebUiSource,
) -> anyhow::Result<i32> {
    let environment = crate::connection::env_password();
    if mode == Mode::Stdio {
        unsafe {
            std::env::remove_var("RALLY_PASSWORD");
            std::env::remove_var("RALLY_SERVER_PASSWORD");
            // The upstream names too: a shell started from this server inherits the environment.
            std::env::remove_var("OPENCODE_PASSWORD");
            std::env::remove_var("OPENCODE_SERVER_PASSWORD");
        }
    }
    let password = match &environment {
        Some(p) if !p.is_empty() => p.clone(),
        Some(_) => anyhow::bail!("Missing server password"),
        None => rally_server::service::generate_password(),
    };
    let hostname = hostname.unwrap_or_else(|| "127.0.0.1".into());
    let rt = crate::runtime::build(global)?;
    if mode != Mode::Stdio {
        spawn_connect(&rt, global);
    }
    let (server, _engine) = crate::runtime::serve(&rt, server_options(&hostname, port, cors.unwrap_or_default(), &password, global, &web_ui)).await?;
    let url = server.url().to_string();
    if mode == Mode::Stdio {
        crate::term::write_stdout(&format!("{}\n", serde_json::json!({ "url": url })));
        // The owner holds our stdin; EOF ends the lease.
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = [0u8; 1024];
            let mut stdin = std::io::stdin();
            while let Ok(n) = stdin.read(&mut buf) {
                if n == 0 {
                    break;
                }
            }
            let _ = tx.send(());
        });
        tokio::select! {
            _ = rx => {}
            _ = wait_for_signal() => {}
        }
        server.shutdown().await;
        rt.app.plugins.shutdown().await;
        rt.app.model_transport.shutdown().await;
        return Ok(0);
    }
    crate::term::write_stdout(&format!("server listening on {url}\n"));
    if environment.is_none() {
        crate::term::write_stdout(&format!("server password {password}\n"));
    }
    wait_for_signal().await;
    server.shutdown().await;
    rt.app.plugins.shutdown().await;
    rt.app.model_transport.shutdown().await;
    Ok(0)
}

async fn run_service(
    global: &Global,
    hostname: Option<String>,
    port: Option<u16>,
    cors: Option<Vec<String>>,
    web_ui: WebUiSource,
) -> anyhow::Result<i32> {
    // A sandbox may deny $HOME; the service then keeps the cwd it was launched from (63c1a27af).
    if let Err(cause) = std::env::set_current_dir(&global.home) {
        tracing::warn!(cause = %cause, "failed to change service directory to home");
    }
    let config = ServiceConfig::new(global);
    let options = config.options(false);
    let info = config.read();
    let hostname = hostname.or(info.hostname.clone()).unwrap_or_else(|| "127.0.0.1".into());
    let port = port.or(info.port.map(|p| p as u16)).unwrap_or_else(|| service::default_port(CHANNEL));
    let url = service_url(&hostname, port);
    if service::incumbent(&options.file, &url, service::PROBE_TIMEOUT).await.is_some() {
        return Ok(0);
    }
    let password = info.password.clone().filter(|p| !p.is_empty()).unwrap_or_else(rally_server::service::generate_password);
    let cors = cors.or(info.cors.clone()).unwrap_or_default();

    // Election: whoever binds the fixed port owns the service.
    let host = hostname.trim_start_matches('[').trim_end_matches(']').to_string();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut contended = false;
    loop {
        match std::net::TcpListener::bind((host.as_str(), port)) {
            Ok(l) => {
                drop(l);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                contended = true;
                if Instant::now() >= deadline {
                    anyhow::bail!(crate::port_owner::in_use_message(port, &hostname));
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if service::incumbent(&options.file, &url, left.min(service::PROBE_TIMEOUT)).await.is_some() {
                    return Ok(0);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(e) => return Err(e.into()),
        }
    }
    let _ = contended;
    let rt = crate::runtime::build(global)?;
    spawn_connect(&rt, global);
    let server = loop {
        match crate::runtime::serve(&rt, server_options(&hostname, Some(port), cors.clone(), &password, global, &web_ui)).await {
            Ok((s, engine)) => {
                // The managed service owns restart continuity.
                rally_backend::resume_suspended(&engine);
                rally_backend::prefetch_pty(&engine).await;
                break s;
            }
            Err(e) if addr_in_use(&e) => {
                if Instant::now() >= deadline {
                    anyhow::bail!(crate::port_owner::in_use_message(port, &hostname));
                }
                if service::incumbent(&options.file, &url, service::PROBE_TIMEOUT).await.is_some() {
                    return Ok(0);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(e) => return Err(e),
        }
    };
    // onListen: persist the password, then register.
    if info.password.as_deref().is_none_or(str::is_empty) {
        config.password(Some(&password))?;
    }
    let bound = server.url().to_string();
    let registration = Registration::new(VERSION, &bound, &password).with_build(crate::BUILD);
    // Retried like `fs.rename` upstream: a contender may poll the registration file meanwhile.
    let mut attempt = 0;
    while let Err(e) = write_registration(&options.file, &registration) {
        if attempt >= 20 {
            return Err(e.into());
        }
        attempt += 1;
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // Remote access: the tunnel holds the service's route and its URL joins the server's URLs while attached.
    let tunnel = info.remote.clone().map(|remote| {
        let addr = server.local_addr();
        // A wildcard bind also listens on loopback, which is all the tunnel needs to reach.
        let target = if addr.ip().is_unspecified() { format!("127.0.0.1:{}", addr.port()) } else { addr.to_string() };
        let meta = server.meta();
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let task = tokio::spawn(crate::remote_tunnel::run(
            remote.route,
            target,
            move |url| meta.set_extra_urls(url.into_iter().collect()),
            stopped,
        ));
        (stop, task)
    });
    crate::term::write_stdout(&format!("server listening on {bound}\n"));
    let file = options.file.clone();
    tokio::select! {
        _ = rally_server::service::watch_registration(file.clone(), registration.clone()) => {}
        _ = wait_for_signal() => {}
    }
    if let Some((stop, task)) = tunnel {
        let _ = stop.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
    }
    server.shutdown().await;
    rt.app.plugins.shutdown().await;
    rt.app.model_transport.shutdown().await;
    rally_server::service::remove_registration_if_owned(&file, &registration);
    Ok(0)
}
