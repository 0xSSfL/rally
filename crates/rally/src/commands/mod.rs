//! Command handlers (`cli/src/commands/handlers/**`).

pub mod auth;
pub mod connect;
pub mod mcp;
pub mod plugin;
pub mod session;
pub mod stats;
pub mod trust;
pub mod upgrade;
pub mod usage;
pub mod voice;

use rally_util::Global;
use serde_json::Value;
use std::sync::{Arc, Mutex};

use crate::cli::Invocation;
use crate::cli::parse::Input;
use crate::client::{Client, Req};
use crate::connection::{self, Args, Mismatch};
use crate::service::{self, Pty, ServiceConfig};
use crate::term::{EOL, write_stderr, write_stdout};

/// Server params (`--server`, `--standalone`) of an input.
pub fn server_args<'a>(input: &Input) -> Args<'a> {
    Args { server: input.str("server"), standalone: input.flag("standalone"), mismatch: None, autostart: None, on_start: None }
}

pub fn cwd() -> String {
    std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default()
}

/// `JSON.stringify(value, null, 2)`
pub fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// Write `errorMessage(error) + EOL` to stderr and return exit code 1.
pub fn report(e: impl std::fmt::Display) -> i32 {
    write_stderr(&format!("{e}{EOL}"));
    1
}

/// The workspace a session will actually open: explicit directory argument wins over cwd,
/// so the trust prompt never grants the wrong workspace.
fn trust_target(input: &Input) -> std::path::PathBuf {
    match input.str("directory") {
        Some(dir) => {
            let path = rally_config::discovery::absolute(std::path::Path::new(&dir));
            std::fs::canonicalize(&path).unwrap_or(path)
        }
        None => std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
    }
}

pub async fn dispatch(global: &Global, inv: &Invocation) -> anyhow::Result<i32> {
    let input = &inv.input;
    match inv.name.as_str() {
        "" => {
            trust::maybe_prompt(global, &trust_target(input));
            default_command(global, input).await
        }
        "serve" => serve(global, input).await,
        "run" => {
            trust::maybe_prompt(global, &trust_target(input));
            crate::run::run(global, input).await
        }
        "mini" => {
            trust::maybe_prompt(global, &trust_target(input));
            mini(global, input).await
        }
        "trust status" => trust::status(global, input),
        "trust grant" => trust::grant(global, input),
        "trust revoke" => trust::revoke(global, input),
        "models" => models(global, input).await,
        "reload" => reload(global, input).await,
        "api" => api(global, input).await,
        "pair" => pair(global, input).await,
        "connect setup" => connect::setup(input).await,
        "connect devices" => connect::devices().await,
        "connect launch" => connect::launch(input).await,
        "connect poll" => connect::poll().await,
        "connect share" => connect::share(input).await,
        "connect chat" => connect::chat(input).await,
        "connect config grant" => connect::config_grant(input),
        "connect config revoke" => connect::config_revoke(input),
        "connect config list" => connect::config_list(),
        "relay" => connect::relay(input).await,
        "voice list" => voice::list(input).await,
        "voice status" => voice::status(input).await,
        "voice download" => voice::download(input).await,
        "voice select" => voice::select(input).await,
        "voice remove" => voice::remove(input).await,
        "voice transcribe" => voice::transcribe(input).await,
        "voice bench" => voice::bench(input).await,
        "stats" => stats::run(global, input).await,
        "usage" => usage::run(global, input).await,
        "acp" => crate::acp::run(global, input).await,
        "upgrade" => upgrade::upgrade(global, input).await,
        "uninstall" => upgrade::uninstall(global, input).await,
        "debug paths" => debug_paths(global, input),
        "debug config" => debug_config(global).await,
        "debug agents" => debug_agents(global).await,
        "debug heap-dump" => Ok(debug_heap_dump(global, input).await.unwrap_or_else(report)),
        "service start" => service_start(global).await,
        "service stop" => service_stop(global).await,
        "service restart" => service_restart(global).await,
        "service status" => service_status(global).await,
        "service get" => service_get(global, input).await,
        "service set" => service_set(global, input).await,
        "service unset" => service_unset(global, input).await,
        "session list" => session::list(global, input).await,
        "session delete" => session::delete(global, input).await,
        "session export" => session::export(global, input).await,
        "session import" => session::import(global, input).await,
        "session import-app" => session::import_app(global, input).await,
        "auth list" => auth::list(global, input).await,
        "auth login" => auth::login(global, input).await,
        "auth logout" => auth::logout(global, input).await,
        "auth switch" => auth::switch(global, input).await,
        "auth export" => auth::export(global, input).await,
        "auth import" => auth::import(global, input).await,
        "mcp list" => mcp::list(global).await,
        "mcp add" => mcp::add(global, input),
        "mcp auth" => mcp::auth(global, input).await,
        "mcp logout" => mcp::logout(global, input).await,
        "plugin list" => plugin::list(global, input).await,
        "plugin add" => plugin::add(global, input).await,
        "plugin check" => plugin::check(global, input).await,
        "plugin update" => plugin::update(global, input).await,
        "plugin remove" => plugin::remove(global, input).await,
        other => anyhow::bail!("Unknown command: {other}"),
    }
}

// ---------------------------------------------------------------------------------------------
// serve / default / mini

async fn serve(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let (svc, stdio) = (input.flag("service"), input.flag("stdio"));
    if svc && stdio {
        anyhow::bail!("--service and --stdio cannot be combined");
    }
    let cors = input.list("cors");
    crate::serve::run(
        global,
        crate::serve::Options {
            mode: if svc {
                crate::serve::Mode::Service
            } else if stdio {
                crate::serve::Mode::Stdio
            } else {
                crate::serve::Mode::Default
            },
            hostname: input.str("hostname"),
            port: input.int("port"),
            cors: (!cors.is_empty()).then_some(cors),
        },
    )
    .await
}

fn on_start(reason: service::StartReason, previous: Option<&str>) {
    tracing::info!(reason = reason.as_str(), previousVersion = previous.unwrap_or(""), "background service starting");
    write_stderr(match reason {
        service::StartReason::VersionMismatch => "Restarting background server (version mismatch)...\n",
        service::StartReason::Missing => "Starting background server...\n",
    });
}

fn tui_options(input: &Input, server: &connection::Resolved, requested_server: bool) -> rally_tui::TuiOptions {
    rally_tui::TuiOptions {
        url: server.endpoint.url.clone(),
        password: server.endpoint.password.clone(),
        directory: cwd(),
        session: input.str("session"),
        continue_last: input.flag("continue"),
        fork: input.flag("fork"),
        prompt: input.str("prompt"),
        model: input.str("model"),
        agent: input.str("agent"),
        auto: input.flag("auto") || input.flag("yolo") || input.flag("dangerouslySkipPermissions"),
        channel: rally_util::variable::env_var("TUI_CHANNEL").unwrap_or_else(|| rally_util::version::CHANNEL.to_string()),
        version: rally_util::version::VERSION.to_string(),
        environment: if requested_server { Default::default() } else { connection::session_env().into_iter().collect() },
        service: server.service.clone().map(service_hooks),
        updater: None,
        // Managed and standalone servers run here; an explicit --server may be on another machine.
        local_server: !requested_server,
        // The rail's fleet (`tabs.fleet`); the TUI only calls it when that flag is on.
        fleet: Some(fleet_hook()),
        // The rail's live feed: the same fleet, pushed as it changes instead of polled. The poll
        // above stays as the fallback for a dropped watch and for a peer too old to stream.
        fleet_watch: Some(fleet_watch_hook()),
        // The fleet rail's environment switch (`ctrl+x e` + `enter` in the rail).
        switch_env: Some(switch_env_hook()),
        // The driver's provider key for the next turn a driven peer runs (`App::turn_offer`).
        turn: Some(turn_hook()),
        // This PC's own models, so a remote session's picker can offer them too.
        local_models: Some(local_models_hook(&server.endpoint, requested_server)),
        // Left for `rally_tui::run` to fill: the event-stream sender it owns is the one the app calls
        // to start a machine's stream, and it does not exist when these options are built.
        spawn_stream: None,
    }
}

/// This PC's own model catalog, for the picker while the TUI is on another machine.
///
/// The picker's normal source is `GET /api/model` on whatever server the TUI is pointed at, and
/// after an environment switch that is the peer. This hook answers with **this** machine's catalog
/// instead: the local endpoint the TUI was launched against (still a separate, live client after
/// the switch, because the switch moves the TUI's own connection, not the server), or, when the
/// TUI was pointed at a remote server with `--server`, this machine's registered background server.
/// No local server means no extra rows — the picker then shows exactly what it showed before.
///
/// It asks on every call rather than caching, so a provider added or signed in while the TUI sits
/// on a peer shows up the next time the picker opens. It lives here for the same reason the fleet
/// hook does: the catalog is built by `rally-core` from config and credentials, which the TUI does
/// not link.
fn local_models_hook(endpoint: &crate::client::Endpoint, requested_server: bool) -> rally_tui::LocalModels {
    let launch = endpoint.clone();
    // The launch directory, not `opts.directory`: after a switch the latter is the peer's path,
    // which this machine may not have.
    let directory = cwd();
    rally_tui::LocalModels::new(move || {
        let launch = launch.clone();
        let directory = directory.clone();
        Box::pin(async move {
            let endpoint = if requested_server {
                // `--server <remote>`: the launch endpoint is the peer, so this machine's catalog,
                // when it has a server of its own, comes from its service registration.
                let file = ServiceConfig::new(&Global::resolve()).options(false).file;
                rally_server::service::read_registration(&file)
                    .map(|r| crate::client::Endpoint { url: r.url, password: r.password })
            } else {
                Some(launch)
            };
            let Some(endpoint) = endpoint else { return Ok(Vec::new()) };
            let client = rally_tui::api::Client::new(&endpoint.url, endpoint.password.as_deref(), &directory);
            client.models(Some(&directory)).await
        })
    })
}

/// The fleet source for the rail (`docs/FLEET.md`, phase B): ask every other device on this
/// account for its `chat.fleet` answer and merge them into one snapshot.
///
/// This lives here, not in the TUI, because it needs the relay transport (`rally-connect`) and the
/// TUI must stay free of X25519/AES. Failures are per machine, never for the whole snapshot: one
/// unreachable server must not blank the rail.
fn fleet_hook() -> rally_tui::FleetSource {
    rally_tui::FleetSource::new(|| {
        Box::pin(async move {
            use rally_connect::chat::{ChatOp, request};
            let config = rally_connect::ConnectConfig::load_from(&rally_util::Global::resolve().config)?.ok_or_else(|| {
                anyhow::anyhow!("run `rally connect setup` to see your other machines")
            })?;
            let devices = rally_connect::multi::all_devices(&config).await?;
            // This machine is asked too, not skipped. The rail renders *this* server's chats from
            // the local store, but once the TUI has switched to another machine the machine you
            // came from is a remote peer like any other — and it is the only row that can take
            // you back. Leaving it out stranded the TUI on the far machine until a restart.
            // The device running this TUI, so the TUI can tell its own row from a peer's.
            let local_id = config.device.id.clone();
            let now = rally_connect::now_ms();
            // One request per device, in parallel: a slow machine must not delay the others by its
            // whole timeout. The bound is short because this runs on every `R`.
            let asks = devices.into_iter().map(|d| {
                // Each request borrows the config; the closure owns a clone so the async block can
                // move it in.
                let config = config.clone();
                async move {
                    let online = now.saturating_sub(d.last_seen) <= rally_connect::ONLINE_WINDOW_MS;
                    let answer = if online {
                        request(&config, &d.id, ChatOp::Fleet { limit: None }, std::time::Duration::from_secs(8)).await
                    } else {
                        Err(anyhow::anyhow!("offline"))
                    };
                    (d, answer)
                }
            });
            let machines = futures::future::join_all(asks)
                .await
                .into_iter()
                .map(|(device, answer)| {
                    let machine = |error: Option<String>| rally_tui::RemoteMachine {
                        id: device.id.clone(),
                        name: device.name.clone(),
                        online: error.is_none(),
                        error,
                    };
                    match answer {
                        // The peer names itself; the relay's device name is the fallback.
                        Ok(value) => match rally_tui::parse_fleet_machine(&device.name, &value) {
                            Ok((machine, sessions)) => (machine, sessions),
                            Err(e) => (machine(Some(short_reason(&e))), Vec::new()),
                        },
                        Err(e) => (machine(Some(short_reason(&e))), Vec::new()),
                    }
                })
                .collect();
            Ok(rally_tui::FleetSnapshot { machines, local_id: Some(local_id) })
        })
    })
}

/// How long a watch may go without a push before it is re-opened.
///
/// A watch is silent whenever its machine has nothing new to say, which is the usual state — so
/// silence cannot by itself mean "dead". It *can* mean "stale", and from the driver's side the two
/// are indistinguishable: a peer that restarted came back with no knowledge of the watch, and a
/// peer that reaped the watch itself sends nothing at all. Both leave the rail on the fallback poll
/// for the rest of the session if nothing is done, which is exactly the bug this guards against.
///
/// So a watch that has said nothing for this long is re-opened. Re-opening one that was still live
/// is harmless: the peer replaces the watch on that stream (`fleet_watch::start` is built for it)
/// and the reply is a fresh snapshot. The cost is one relay round trip per idle machine per
/// interval — for a handful of machines, far cheaper than a silently stale rail.
const REWATCH_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

/// The fleet rail's live feed (the design notes, F3): hold one
/// `chat.fleetWatch` open per machine and hand the rail each machine's snapshot as it changes,
/// instead of letting it learn a turn ended on its next 5-second poll.
///
/// The shape mirrors [`fleet_hook`], which stays as the fallback:
/// - the same device list, the same online rule, and the same [`rally_tui::parse_fleet_machine`], so
///   a pushed frame and a polled answer decode into exactly the same row;
/// - the same merge into one [`rally_tui::FleetSnapshot`]. Every machine is pushed on its own as its
///   watch answers or fires, and the TUI merges each frame by machine id, so two machines can never
///   overwrite each other's rows in the rail.
///
/// One relay loop for the whole fleet rather than one per device: a control frame is addressed by
/// its `from`/`to`, so a single loop reads every watch's pushes and acks only what it consumed.
///
/// A machine whose watch cannot be opened — an older peer answering with an error, or no reply — is
/// simply not pushed. The fallback poll still draws it, which is what polling is for; nothing here
/// pretends a peer is quiet when it is only not watching.
///
/// The reply to `chat.fleetWatch` **is** the current snapshot (the peer's contract), so a watch also
/// serves as that machine's first read and the rail fills in at startup without a poll.
///
/// A watch that goes quiet is re-opened rather than kept: see [`next_action`] for why, and
/// [`REWATCH_AFTER`] for how long quiet is too long.

/// The longest a re-opening is delayed, however many times one machine has failed to open.
const REWATCH_MAX_BACKOFF: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// Whether a watch that has been silent for `silent_for` is due to be re-opened.
///
/// Silence is the only signal there is. A peer that restarted came back with no knowledge of the
/// watch, and a peer that reaped it sends nothing at all — both are indistinguishable from an idle
/// peer that simply has nothing new to say. So silence past [`REWATCH_AFTER`] re-opens, which is
/// harmless when the watch was still live (the peer replaces it, and the reply is a fresh snapshot)
/// and necessary when it was not.
fn rewatch_due(silent_for: std::time::Duration) -> bool {
    silent_for >= REWATCH_AFTER
}

/// The delay before re-opening a machine whose last open attempt failed `failures` times.
///
/// A machine that answers the relay but never pushes — no `rally serve`, say — fails every attempt.
/// Without this it would cost a relay round trip on every pass of the loop.
fn backoff(failures: u32) -> std::time::Duration {
    let secs = 5u64.saturating_mul(u64::from(failures.max(1)));
    std::time::Duration::from_secs(secs).min(REWATCH_MAX_BACKOFF)
}

/// What to do about one machine on this pass of the loop.
#[derive(Debug, PartialEq, Eq)]
enum Action {
    /// A watch is held and is still recent — leave it alone.
    Keep,
    /// A watch was held and has gone quiet: close it and open a fresh one.
    Reopen,
    /// No watch is held: open one.
    Open,
    /// The last open attempt failed and its backoff has not run out — try again next pass.
    Wait,
}

/// Decide what this pass should do about one machine.
///
/// `watch` is how long the watch held for the machine has been silent, `failure` is the failure
/// count and how long ago the last attempt was. Pulled out of the loop and expressed over plain
/// values because the bug this fixes was structural — a quiet watch was kept, and its presence was
/// what made the loop skip the re-open — and that is much easier to pin down here than through a
/// relay.
///
/// The ordering is the point: a held watch is judged *before* the failure backoff. Keeping a quiet
/// watch and waiting out a backoff at the same time is what made a restarted peer unrecoverable.
fn next_action(watch: Option<std::time::Duration>, failure: Option<(u32, std::time::Duration)>) -> Action {
    match watch {
        // A watch is held. It is either still fresh, or it went quiet and must be replaced.
        Some(silent_for) => {
            if rewatch_due(silent_for) {
                Action::Reopen
            } else {
                Action::Keep
            }
        }
        // Nothing held. A recent failure means the machine is up enough to be listed but has not
        // answered an open, so waiting is cheaper than another round trip.
        None => match failure {
            Some((failures, since)) if since < backoff(failures) => Action::Wait,
            _ => Action::Open,
        },
    }
}

fn fleet_watch_hook() -> rally_tui::FleetWatchSource {
    use rally_connect::chat::{ChatFrame, ChatOp, POLL_INTERVAL};
    use rally_connect::config::ConnectConfig;
    use rally_connect::protocol::Device;

    /// What the peer pushes on one stream: the stream it names, and the snapshot to apply. Both are
    /// on the wire (`fleet_watch`'s frame) and neither is needed to read the snapshot — a frame is
    /// already addressed to the machine this loop is reading for — so only `stream` is taken, and
    /// only to prove a `chat.response` really is a push and not this device's other chat traffic.
    fn is_push(data: &Value) -> bool {
        data.get("stream").is_some() && data.get("sessions").is_some()
    }

    /// How long one watch request may wait for its reply. Longer than a poll's 8 s: this is the one
    /// answer that opens the stream, and a peer that is slow to start is still worth watching.
    const OPEN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

    /// One machine's watch, as the loop holds it.
    struct Watch {
        device: Device,
        /// The stream the peer pushes on; `close: true` with this id ends it.
        stream: String,
        /// The account group that can read frames from `device`, holding the token and keypair the
        /// peer sealed its pushes to. Resolved once, when the watch opens.
        account: rally_connect::config::AccountState,
        /// When this watch was last heard from — the last push it delivered.
        ///
        /// A watch is silent whenever its machine has nothing new to say, which is the usual state,
        /// so silence cannot by itself mean "dead". But it can mean "stale": the peer restarted and
        /// came back with no knowledge of the watch, or it reaped the watch on its own. Neither is
        /// visible from here, and the peer sends nothing when it forgets a stream — so a watch that
        /// has said nothing for [`REWATCH_AFTER`] is re-opened rather than left to the fallback
        /// poll for the rest of the session.
        heard: std::time::Instant,
    }

    /// A machine whose last attempt to open a watch failed.
    ///
    /// Separate from [`Watch`] because the two answer different questions: `Watch` is "what is
    /// pushing to me", this is "what could not be reached". A machine that answers the relay but is
    /// not running `rally serve` fails every attempt, so `count` grows and the delay with it.
    struct Failure {
        count: u32,
        /// When the failed attempt was made, so the backoff is measured from it.
        at: std::time::Instant,
    }

    /// Close every watch this loop opened, when the TUI drops the handle.
    ///
    /// Best effort on purpose: the peer also reaps an idle watch on its own, so a `close` lost to a
    /// relay that is down costs the peer a task for a while, never a stream that outlives the TUI.
    struct CloseWatches {
        config: ConnectConfig,
        streams: Arc<Mutex<Vec<(String, String)>>>,
    }

    impl Drop for CloseWatches {
        fn drop(&mut self) {
            let streams = match self.streams.lock() {
                Ok(s) => s.clone(),
                Err(_) => return,
            };
            let config = self.config.clone();
            // The TUI is going away; the runtime may already be shutting down, so this never waits.
            let Some(handle) = tokio::runtime::Handle::try_current().ok() else { return };
            handle.spawn(async move {
                // All closes at once, and each bounded: quitting must not wait on a relay that is
                // down, machine by machine.
                let closes = streams.into_iter().map(|(device, stream)| {
                    let config = config.clone();
                    async move {
                        let op = ChatOp::FleetWatch { stream_id: stream, cursor: None, close: true };
                        if let Err(e) = rally_connect::chat::request(&config, &device, op, std::time::Duration::from_secs(5)).await {
                            tracing::debug!(error = %e, "could not close a fleet watch");
                        }
                    }
                });
                futures::future::join_all(closes).await;
            });
        }
    }

    rally_tui::FleetWatchSource::new(|on_frame: Box<dyn Fn(rally_tui::FleetSnapshot) + Send + Sync>| {
        let handle = tokio::runtime::Handle::try_current().ok()?;
        let config = match ConnectConfig::load_from(&rally_util::Global::resolve().config) {
            Ok(Some(config)) => config,
            // No relay configured: polling is the rail, exactly as before the watch existed.
            _ => return None,
        };
        let local_id = config.device.id.clone();
        let streams: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let closes = CloseWatches { config: config.clone(), streams: streams.clone() };
        handle.spawn(async move {
            let mut watches: Vec<Watch> = Vec::new();
            // Machines whose last open attempt failed, and how many times in a row. A peer that
            // answers the relay but never pushes fails every attempt; the count is what makes the
            // retry slow down instead of costing a round trip on every pass.
            let mut failures: std::collections::HashMap<String, Failure> = std::collections::HashMap::new();
            loop {
                // Every peer, tagged with the account group that can address it. The group is what
                // a push's ciphertext is sealed to, so it is resolved here rather than guessed — a
                // machine in a second group is otherwise unreadable and would look silent forever.
                // One group being unreachable does not hide the others (`devices_by_account`).
                let mut peers: Vec<(rally_connect::config::AccountState, Device)> = Vec::new();
                for (account, devices) in rally_connect::multi::devices_by_account(&config).await {
                    let Some(state) = config.accounts().into_iter().find(|a| a.account == account) else { continue };
                    peers.extend(devices.into_iter().map(|d| (state.clone(), d)));
                }
                let now = rally_connect::now_ms();
                // Every device the relay listed, online or not — the set the tail prunes against,
                // so state for a machine that still exists is never dropped.
                let known: Vec<String> = peers.iter().map(|(_, d)| d.id.clone()).collect();
                let online: Vec<(rally_connect::config::AccountState, Device)> = peers
                    .into_iter()
                    .filter(|(_, d)| now.saturating_sub(d.last_seen) <= rally_connect::ONLINE_WINDOW_MS)
                    .collect();

                // A watch on every online machine this loop is not already watching. Opened one at
                // a time: each is a relay round trip, and a fleet is a handful of machines, so the
                // only cost is a few seconds at startup and nothing afterwards.
                for (account, device) in &online {
                    let held = watches.iter().position(|w| w.device.id == device.id);
                    let failure = failures.get(&device.id).map(|f| (f.count, f.at.elapsed()));
                    let watch = held.map(|i| watches[i].heard.elapsed());
                    match next_action(watch, failure) {
                        Action::Keep => continue,
                        Action::Wait => continue,
                        Action::Reopen => {
                            // `Reopen` is only returned for a held watch, so this cannot miss —
                            // but a background loop should not be able to panic on a bookkeeping
                            // slip, so a miss just opens a fresh watch without closing one.
                            if let Some(i) = held {
                                let old = watches.remove(i);
                                let op = ChatOp::FleetWatch { stream_id: old.stream.clone(), cursor: None, close: true };
                                let old_id = old.device.id.clone();
                                let old_name = old.device.name.clone();
                                // Best effort: the peer may be gone, which is exactly why this is
                                // happening. Re-opening is what closes the stream the peer holds.
                                let close_config = config.clone();
                                let closer = old.device.id.clone();
                                tokio::spawn(async move {
                                    let _ = rally_connect::chat::request(&close_config, &closer, op, std::time::Duration::from_secs(5)).await;
                                });
                                if let Ok(mut held) = streams.lock() {
                                    held.retain(|(watched, _)| watched != &old_id);
                                }
                                tracing::debug!(machine = %old_name, "fleet watch: quiet, re-opening");
                            }
                        }
                        Action::Open => {}
                    }
                    let count = failure.map_or(0, |(count, _)| count);
                    let account = account.clone();
                    let stream = format!("fleet-{}-{:08x}", rally_connect::now_ms(), rand::random::<u32>());
                    let op = ChatOp::FleetWatch { stream_id: stream.clone(), cursor: None, close: false };
                    match rally_connect::chat::request(&config, &device.id, op, OPEN_TIMEOUT).await {
                        Ok(answer) => {
                            // The reply is the first frame — the current snapshot — so a watch
                            // doubles as that machine's first read.
                            match rally_tui::parse_fleet_machine(&device.name, &answer) {
                                Ok((machine, sessions)) => {
                                    on_frame(rally_tui::FleetSnapshot { machines: vec![(machine, sessions)], local_id: Some(local_id.clone()) });
                                }
                                Err(e) => tracing::debug!(machine = %device.name, error = %e, "fleet watch: bad first snapshot"),
                            }
                            let opened = std::time::Instant::now();
                            watches.push(Watch { device: device.clone(), stream: stream.clone(), account, heard: opened });
                            failures.remove(&device.id);
                            if let Ok(mut held) = streams.lock() {
                                held.retain(|(watched, _)| watched != &device.id);
                                held.push((device.id.clone(), stream));
                            }
                        }
                        // An older peer answers with an error; a relay that is down fails the same
                        // way. Either leaves the machine to the fallback poll, and this loop tries
                        // again once the backoff has run out — which is how a peer that was merely
                        // waking up comes back to pushing on its own.
                        Err(e) => {
                            failures.insert(device.id.clone(), Failure { count: count.saturating_add(1), at: std::time::Instant::now() });
                            tracing::debug!(machine = %device.name, error = %e, "fleet watch: not opened");
                        }
                    }
                }

                // Read the pushes. `poll_frames_peek` because this loop only acks the frames it
                // actually consumed: `rally serve`'s own receive loop drains this device's queue for
                // everything else, and a consuming read here would steal those frames.
                for account in config.accounts() {
                    let frames = match rally_connect::client::poll_frames_peek(&config.relay, &account.token, &account.device.id).await {
                        Ok(frames) => frames,
                        Err(e) => {
                            tracing::debug!(error = %e, "fleet watch: could not read frames");
                            continue;
                        }
                    };
                    let mut consumed: Vec<String> = Vec::new();
                    for frame in frames.iter() {
                        // A push is from a machine this loop watches, and carries the `stream` the
                        // watch was opened under. A frame from anyone else is not this loop's, and
                        // is left for `rally serve`.
                        let Some(watch) = watches.iter_mut().find(|w| w.device.id == frame.from && w.account.account == account.account) else {
                            continue;
                        };
                        let Ok(keypair) = watch.account.keypair() else { continue };
                        let Ok(plain) = keypair.decrypt(&watch.device.public_key, &frame.ciphertext) else {
                            continue;
                        };
                        let Ok(ChatFrame::Response { ok, data, .. }) = serde_json::from_slice::<ChatFrame>(&plain) else { continue };
                        // A push names its stream and carries a snapshot; a reply to another chat
                        // op on this device does not, and must not be taken from the server's own
                        // reader.
                        if !is_push(&data) {
                            continue;
                        }
                        // Only the stream this loop currently holds for the machine. A peer that
                        // was re-opened after a relay blink can have a push in flight from the
                        // stream that was replaced; applying it would draw state this loop already
                        // moved past, and the ack would retire a frame the live watch never saw.
                        if data.get("stream").and_then(|s| s.as_str()) != Some(watch.stream.as_str()) {
                            continue;
                        }
                        consumed.push(frame.id.clone());
                        watch.heard = std::time::Instant::now();
                        if !ok {
                            continue;
                        }
                        match rally_tui::parse_fleet_machine(&watch.device.name, &data) {
                            Ok((machine, sessions)) => {
                                on_frame(rally_tui::FleetSnapshot { machines: vec![(machine, sessions)], local_id: Some(local_id.clone()) });
                            }
                            Err(e) => tracing::debug!(machine = %watch.device.name, error = %e, "fleet watch: bad frame"),
                        }
                    }
                    if !consumed.is_empty()
                        && let Err(e) = rally_connect::client::ack_frames(&config.relay, &account.token, &account.device.id, &consumed).await
                    {
                        tracing::debug!(error = %e, "fleet watch: could not ack");
                    }
                }

                // Whether a watch is held at all. Nothing here drops a watch for being quiet: the
                // pass above replaces it, and replacing it is what closes the peer's stream. A watch
                // dropped here instead would lose the stream id and leave an orphan on the peer.
                watches.retain(|w| known.contains(&w.device.id));
                // Counters for machines no longer in the fleet are dropped, so a device removed for
                // good does not keep state for the life of the process.
                failures.retain(|id, _| known.contains(id));
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        });
        Some(Box::new(closes))
    })
}

/// The fleet rail's environment switch (`App::apply_switch`): the TUI cannot read the machine
/// table (`rally-connect`'s relay transport is not linked into the TUI), so it asks the binary.
/// A `machines.json` entry keeps its old meaning (a direct `url`, or an SSH tunnel we cannot
/// build here). Otherwise the machine is reached through the **relay-backed HTTP bridge**:
/// a loopback proxy is started for that device and the TUI is pointed at it. The remote's own
/// `rally serve` answers over the same encrypted frames the fleet uses — no SSH, no open port.
fn switch_env_hook() -> rally_tui::SwitchHook {
    rally_tui::SwitchHook::new(|m: &rally_tui::RemoteMachine| -> anyhow::Result<Option<rally_tui::api::Endpoint>> {
        use rally_connect::machines::{Machines, Target};
        let config_dir = Global::resolve().config;
        let machines = Machines::load_from(&config_dir)?;
        if let Some(target) = machines
            .find(&m.name)
            .or_else(|| machines.find(&m.id))
            .and_then(|entry| entry.target())
        {
            return Ok(match target {
                Target::Url { url, password } => Some(rally_tui::api::Endpoint { url: url.to_string(), password: password.map(|p| p.to_string()) }),
                // `Target::Ssh`: the host runs `rally serve` behind an SSH tunnel — no tunnel
                // helper is wired into the TUI yet, so there is nothing to switch to here.
                Target::Ssh(_) => None,
            });
        }
        // No machine-table entry: fall back to the relay. The fleet already resolved
        // this device through the relay, so `m.id` is its device id and needs no
        // second lookup. `start` caches one proxy per device and spawns its task on
        // the current Tokio runtime, so it keeps running for the life of the TUI.
        let config = rally_connect::ConnectConfig::load_from(&config_dir)?
            .ok_or_else(|| anyhow::anyhow!("run `rally connect setup` to enter another machine"))?;
        // Switching back to the machine this TUI was started on: it has a local `rally serve`,
        // so go straight to it instead of tunnelling a loopback call through the relay to reach
        // the server that is already here. That proxy hop would also depend on this machine's own
        // heartbeat being awake to answer.
        if m.id == config.device.id {
            let file = ServiceConfig::new(&Global::resolve()).options(false).file;
            if let Some(reg) = rally_server::service::read_registration(&file) {
                return Ok(Some(rally_tui::api::Endpoint { url: reg.url, password: reg.password }));
            }
        }
        let target = if m.id.is_empty() { &m.name } else { &m.id };
        let url = rally_connect::http::start(config, target)?;
        Ok(Some(rally_tui::api::Endpoint { url, password: None }))
    })
}

/// The driver's provider key — and, when the peer may not have the provider at all, its whole
/// definition — for the peer that runs the next turn (`App::turn_offer`).
///
/// A session's turn can run on another machine while the model is *this* machine's — the peer may
/// have the provider but not its key, or may not have the provider at all. This hook hands both
/// over the relay (`chat.turn`), where they are single-use and in memory only, so nothing is
/// written on either side. The TUI cannot send it: the relay transport is not linked into it.
///
/// The future is awaited before the prompt is sent (`crates/rally-tui/src/app/input.rs`), which is
/// why the whole offer — config load included — happens inside it rather than in the closure: the
/// closure runs on the caller's stack, while the future is polled by the TUI's Tokio runtime (the
/// prompt is sent from `App::spawn`'s task). `switch_env_hook` needs a runtime at call time only
/// because `rally_connect::http::start` spawns synchronously; nothing here does, so no `Handle` is
/// looked up and there is no "no runtime" case to handle.
fn turn_hook() -> rally_tui::TurnHook {
    rally_tui::TurnHook::new(|m: &rally_tui::RemoteMachine, session: &str, model: &rally_tui::ModelRef| {
        let machine_id = m.id.clone();
        let (session, model) = (session.to_string(), model.clone());
        Box::pin(async move {
            use rally_connect::chat::{ChatOp, request};
            // A peer with no relay id cannot be addressed at all: the fleet never resolved it
            // (`--server`, a restored workspace) or it is this machine. The name is not a
            // substitute — the relay resolves a target by id *or* name across every account group,
            // and a device name is unauthenticated, so sending by name could seal the key to a
            // different machine. A silent skip: the prompt still runs, on the peer's own key.
            if machine_id.is_empty() {
                return Ok(());
            }
            let provider = model.provider_id.clone();
            let config_dir = Global::resolve().config;
            let config = rally_connect::ConnectConfig::load_from(&config_dir)?
                .ok_or_else(|| anyhow::anyhow!("run `rally connect setup` to drive another machine"))?;
            let key = provider_key(&config_dir, &provider);
            let definition = provider_definition(&config_dir, &provider);
            let mut credentials = indexmap::IndexMap::new();
            if let Some(key) = key {
                credentials.insert(provider, rally_ai::credentials::CredentialValue::Key { key, metadata: None });
            }
            let providers = definition.into_iter().collect();
            // The model always travels, even when there is no credential or definition to hand
            // over: the picker on this machine chose it, and a remote chat's choice is never
            // written to the peer's session row (Phase 54). Sending it is the only thing that makes
            // the peer run the model the caller picked instead of whatever it last ran.
            let model = Some(rally_schema::types::ModelRef {
                id: model.id,
                provider_id: model.provider_id,
                variant: model.variant,
            });
            let op = ChatOp::TurnConfig { session, credentials, providers, model, ttl_secs: Some(60) };
            // Two seconds, not eight: this offer sits on the critical path of every prompt and is
            // best-effort, so it has to fail fast. A peer that cannot acknowledge in two seconds
            // will not accept the key in time for the turn it is about to receive anyway, and
            // skipping the offer is already a silent no-op by design.
            request(&config, &machine_id, op, std::time::Duration::from_secs(2)).await?;
            Ok(())
        })
    })
}

/// `provider`'s `settings.apiKey` from this machine's own config documents, or `None` when it has
/// none. The value never leaves this function except into the sealed offer frame: no log line, no
/// `Debug`, no error message carries it.
fn provider_key(config_dir: &std::path::Path, provider: &str) -> Option<String> {
    let entries = rally_config::load::load_directory(config_dir).ok()?;
    let providers = rally_config::fold::providers(&entries);
    let settings = providers.get(provider)?.settings.as_ref()?;
    settings.rest.get("apiKey")?.as_str().filter(|k| is_credential(k)).map(str::to_string)
}

/// `provider`'s whole definition, as a `providers` config section entry, when it is one the peer
/// could plausibly lack — and `None` when it is not.
///
/// Three rules, each with a reason:
///
/// - A definition that only holds a key (`{"settings": {"apiKey": …}}`) is not a definition: both
///   machines already know the provider, and Phase A's credential is the whole story. Sending it
///   would only add bytes and a second way to override a peer's own baseURL.
/// - A definition the peer must refuse (`env`, `canonical`, a loopback endpoint) is not offered at
///   all. The peer enforces that itself — this is only so a legitimate offer is not turned into a
///   failed request that also loses the credential. A loopback provider is the driver's *own*
///   runtime; the peer must use its own, which is exactly what not carrying it does.
/// - Anything else is offered: a package, an endpoint, its models. If the peer already has the
///   provider, the carried definition wins for that one turn, which is what "drive this chat on my
///   provider" means.
fn provider_definition(config_dir: &std::path::Path, provider: &str) -> Option<(String, serde_json::Value)> {
    let entries = rally_config::load::load_directory(config_dir).ok()?;
    let providers = rally_config::fold::providers(&entries);
    let definition = providers.get(provider)?;
    let defines_provider = definition.package.is_some()
        || definition.settings.as_ref().is_some_and(|s| s.rest.contains_key("baseURL"))
        || definition.models.as_ref().is_some_and(|m| !m.is_empty());
    if !defines_provider || rally_core::turn_config::refusal_reason(definition).is_some() {
        return None;
    }
    let value = serde_json::to_value(definition).ok()?;
    Some((provider.to_string(), value))
}

/// Whether `value` is a credential rather than an unexpanded placeholder. A placeholder is not a
/// key: sealing one over the relay turns a clear "this machine has no key for that provider" into an
/// opaque 401 at the peer. `${…}` is shell syntax rally never expands, `{env:…}` is rally's own and
/// should not survive a load — both mean the file was not what the user thought.
fn is_credential(value: &str) -> bool {
    !value.is_empty() && !value.contains("${") && !value.contains("{env:")
}

/// A machine's failure as the rail can show it: one short phrase, not a paragraph of transport
/// detail. The rail gives it a single row beside the machine's name.
fn short_reason(e: &anyhow::Error) -> String {
    let text = e.to_string();
    let low = text.to_lowercase();
    if low.contains("timed out") {
        // An old peer cannot parse `chat.fleet`, so it never answers at all.
        "too old (no fleet answer)".into()
    } else if low.contains("offline") || low.contains("online") {
        "offline".into()
    } else {
        rally_tui::util::locale::truncate(&text, 40)
    }
}

/// `server.service` for the TUI (`handlers/default.ts`, `handlers/mini.ts`): `reconnect` runs
/// `Service.ensure` again, `restart` stops the service and ensures a new one.
fn service_hooks(options: service::EnsureOptions) -> rally_tui::ServiceHooks {
    fn endpoint(e: crate::client::Endpoint) -> rally_tui::api::Endpoint {
        rally_tui::api::Endpoint { url: e.url, password: e.password }
    }
    let reconnect = std::sync::Arc::new(options);
    let restart = reconnect.clone();
    rally_tui::ServiceHooks {
        reconnect: std::sync::Arc::new(move || {
            let o = reconnect.clone();
            Box::pin(async move { connection::reconnect(&o).await.map(endpoint) })
        }),
        restart: std::sync::Arc::new(move || {
            let o = restart.clone();
            Box::pin(async move { connection::restart(&o).await.map(endpoint) })
        }),
    }
}

/// `$` — the TUI (`handlers/default.ts`).
async fn default_command(global: &Global, input: &Input) -> anyhow::Result<i32> {
    if let Some(dir) = input.str("directory") {
        std::env::set_current_dir(&dir).map_err(|e| anyhow::anyhow!("{e}: chdir '{dir}'"))?;
    }
    let requested = input.str("server");
    let cb = on_start;
    let explicit = requested.is_some();
    let server = connection::resolve(
        global,
        Args { server: requested.clone(), standalone: input.flag("standalone"), mismatch: Some(Mismatch::Replace), autostart: None, on_start: Some(&cb) },
    )
    .await?;
    let mut opts = tui_options(input, &server, explicit);
    opts.updater = Some(updater_hooks(global));
    let code = rally_tui::run(opts).await?;
    drop(server);
    Ok(code)
}

/// `updater` for the TUI (`handlers/default.ts`): the background check runs now and every 10 minutes (the
/// release lookup itself happens at most once a day), and `/update` checks and installs on demand. Checks and
/// installs take turns.
fn updater_hooks(global: &Global) -> rally_tui::UpdaterHooks {
    use crate::release::{self, Outcome};
    let (tx, notices) = tokio::sync::watch::channel(None);
    let turn = std::sync::Arc::new(tokio::sync::Mutex::new(()));
    let source = release::Source::from_env();
    {
        let (global, source, turn) = (global.clone(), source.clone(), turn.clone());
        tokio::spawn(async move {
            loop {
                let result = {
                    let _turn = turn.lock().await;
                    release::run(&global, &source, |_| {}).await
                };
                let notice = match result {
                    Some(Outcome::Available(v)) => Some(rally_tui::UpdateNotice::Available(v)),
                    Some(Outcome::Installed(v)) => Some(rally_tui::UpdateNotice::Installed(v)),
                    _ => None,
                };
                if notice.is_some() && *tx.borrow() != notice {
                    let _ = tx.send(notice);
                }
                tokio::time::sleep(std::time::Duration::from_secs(10 * 60)).await;
            }
        });
    }
    let error = |e: release::UpgradeError| anyhow::anyhow!("{}. {}", e.title.trim_end_matches('.'), e.detail);
    let (check_source, check_turn) = (source.clone(), turn.clone());
    let (apply_global, apply_turn) = (global.clone(), turn);
    rally_tui::UpdaterHooks {
        notices,
        check: std::sync::Arc::new(move || {
            let (source, turn) = (check_source.clone(), check_turn.clone());
            Box::pin(async move {
                let _turn = turn.lock().await;
                Ok(match release::check(&source).await.map_err(error)? {
                    Some(Outcome::Available(v)) => Some(rally_tui::UpdateCheck::Available(v)),
                    Some(Outcome::Installed(v)) => Some(rally_tui::UpdateCheck::Installed(v)),
                    Some(Outcome::Unavailable(m)) => Some(rally_tui::UpdateCheck::Unavailable(m)),
                    None => None,
                })
            })
        }),
        apply: std::sync::Arc::new(move |version| {
            let (global, source, turn) = (apply_global.clone(), source.clone(), apply_turn.clone());
            Box::pin(async move {
                let _turn = turn.lock().await;
                release::apply(&global, &source, &version).await.map_err(error)
            })
        }),
    }
}

async fn mini(global: &Global, input: &Input) -> anyhow::Result<i32> {
    if !crate::term::stdout_is_tty() {
        write_stderr("\x1b[91m\x1b[1mError: \x1b[0mrally mini requires a TTY stdout\n");
        return Ok(1);
    }
    let requested = input.str("server");
    let server = connection::resolve(
        global,
        Args { server: requested.clone(), standalone: input.flag("standalone"), mismatch: Some(Mismatch::Replace), autostart: None, on_start: None },
    )
    .await?;
    if let Some(m) = input.str("model")
        && crate::run::parse_model(&m).is_err()
    {
        write_stderr("\x1b[91m\x1b[1mError: \x1b[0m--model must use the format provider/model[#variant]\n");
        return Ok(1);
    }
    let opts = tui_options(input, &server, server.service.is_none());
    let code = rally_tui::run_mini(opts, rally_tui::MiniOptions { replay: input.opt_bool("replay"), replay_limit: input.int("replayLimit") }).await?;
    drop(server);
    Ok(code)
}

// ---------------------------------------------------------------------------------------------
// debug

fn debug_paths(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let db = global.database(rally_util::version::CHANNEL);
    let rows: Vec<(&str, String)> = vec![
        ("home", global.home.display().to_string()),
        ("data", global.data.display().to_string()),
        ("cache", global.cache.display().to_string()),
        ("config", global.config.display().to_string()),
        ("state", global.state.display().to_string()),
        ("tmp", global.tmp.display().to_string()),
        ("bin", global.bin.display().to_string()),
        ("log", global.log.display().to_string()),
        ("repos", global.repos.display().to_string()),
        ("db", db.display().to_string()),
    ];
    if let Some(name) = input.str("name") {
        let v = rows.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone()).unwrap_or_default();
        write_stdout(&format!("{v}{EOL}"));
        return Ok(0);
    }
    let mut out = String::new();
    for (k, v) in rows {
        out.push_str(&format!("{k:<10} {v}{EOL}"));
    }
    write_stdout(&out);
    Ok(0)
}

/// `debug heap-dump` (`handlers/debug/heap-dump.ts`): ask an already-running server for a heap snapshot and print
/// its server-local path. It never starts, replaces or restarts the background service.
async fn debug_heap_dump(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let endpoint = match crate::cli::settings().server {
        Some(server) => {
            let args = Args { server: Some(server), standalone: false, mismatch: None, autostart: None, on_start: None };
            connection::resolve(global, args).await?.endpoint
        }
        None => {
            let options = ServiceConfig::new(global).options(false);
            service::discover(&options.file, None).await.ok_or_else(|| {
                anyhow::anyhow!("No background server is running. Pass --server <url> to capture a server started another way.")
            })?
        }
    };
    let client = Client::new(&endpoint);
    // The server writes the file, so a relative directory resolves against this shell. An absolute one passes
    // through untouched, which keeps a POSIX path for a remote server intact on Windows.
    let directory = input.str("directory").map(|value| if is_absolute(&value) { value } else { resolve_path(&value) });
    let mut req = Req::new();
    if let Some(d) = &directory {
        req = req.query("directory", Value::String(d.clone()));
    }
    let snapshot = client.call("debug.heapDump", req).await.map_err(|e| match e {
        crate::client::ClientError::Client { reason: "UnexpectedStatus", status: Some(404), .. } => {
            anyhow::anyhow!("The server at {} does not support heap dumps. Update and restart it first.", endpoint.url)
        }
        other => anyhow::Error::new(other),
    })?;
    let path = snapshot.get("path").and_then(Value::as_str).unwrap_or_default().to_string();
    // Servers released before `directory` existed ignore it and write into their log directory. Join the same way
    // the server does, with the path style of the server's machine.
    if let Some(d) = &directory
        && heap_join(&path, d) != path
    {
        write_stderr(&format!("The server ignored --directory. Update and restart it to choose where snapshots go.{EOL}"));
    }
    write_stdout(&format!("{path}{EOL}"));
    Ok(0)
}

/// `path.isAbsolute` for this platform.
fn is_absolute(value: &str) -> bool {
    std::path::Path::new(value).has_root()
}

/// `path.resolve(value)` against the process cwd.
fn resolve_path(value: &str) -> String {
    if cfg!(windows) {
        return std::path::absolute(value).map(|p| p.display().to_string()).unwrap_or_else(|_| value.to_string());
    }
    posix_normalize(&format!("{}/{value}", cwd()))
}

/// `path.posix.normalize` of an absolute path, without a trailing separator (as `path.resolve` returns it).
fn posix_normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    format!("/{}", parts.join("/"))
}

/// `style.join(directory, style.basename(snapshot))` with `style` = win32 for a drive or UNC snapshot path, else posix.
fn heap_join(snapshot: &str, directory: &str) -> String {
    let win = {
        let b = snapshot.as_bytes();
        (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || snapshot.starts_with("\\\\")
    };
    if win {
        let base = snapshot.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or("");
        return win32_join(directory, base);
    }
    let base = snapshot.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    posix_join(directory, base)
}

/// `path.posix.join(a, b)`: join with `/` and normalize, keeping a trailing separator.
fn posix_join(a: &str, b: &str) -> String {
    let joined = [a, b].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("/");
    if joined.is_empty() {
        return ".".into();
    }
    let absolute = joined.starts_with('/');
    let trailing = joined.ends_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            p => parts.push(p),
        }
    }
    let mut out = parts.join("/");
    if absolute {
        out.insert(0, '/');
    }
    if out.is_empty() {
        out.push('.');
    }
    if trailing && !out.ends_with('/') {
        out.push('/');
    }
    out
}

/// A close approximation of `path.win32.join(a, b)`: join with `\\`, forward slashes become backslashes and
/// repeated separators collapse (a leading UNC `\\\\` is kept).
fn win32_join(a: &str, b: &str) -> String {
    let joined = [a, b].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("\\").replace('/', "\\");
    let unc = joined.starts_with("\\\\");
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    let body = parts.join("\\");
    if unc {
        format!("\\\\{body}")
    } else if joined.starts_with('\\') {
        format!("\\{body}")
    } else {
        body
    }
}

async fn debug_config(global: &Global) -> anyhow::Result<i32> {
    let server = connection::resolve(global, Args::default()).await?;
    let entries = server.client().call("config.get", Req::new().location(&cwd())).await?;
    write_stdout(&format!("{}{EOL}", pretty(&rally_config::redact::redact_config(&entries))));
    Ok(0)
}

/// `waitForPlugins` (`services/plugin-startup.ts`): catalog reads return whatever is loaded, and a cold location
/// lists no plugins until its first activation. One-shot commands read once and exit, so they give that activation
/// a moment: `plugin.list` every 25 ms until it lists any, for up to 5 seconds; errors are ignored.
pub async fn wait_for_plugins(client: &crate::client::Client, directory: &str) {
    let start = std::time::Instant::now();
    loop {
        match client.call("plugin.list", Req::new().location(directory)).await {
            Ok(v) if v.get("data").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) => return,
            Err(_) => return,
            _ => {}
        }
        let next = std::time::Duration::from_millis(25);
        if start.elapsed() + next > std::time::Duration::from_secs(5) {
            return;
        }
        tokio::time::sleep(next).await;
    }
}

async fn debug_agents(global: &Global) -> anyhow::Result<i32> {
    let server = connection::resolve(global, Args::default()).await?;
    wait_for_plugins(&server.client(), &cwd()).await;
    let response = server.client().call("agent.list", Req::new().location(&cwd())).await?;
    let mut agents = response.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
    agents.sort_by(|a, b| {
        crate::term::locale_cmp(a.get("id").and_then(Value::as_str).unwrap_or(""), b.get("id").and_then(Value::as_str).unwrap_or(""))
    });
    write_stdout(&format!("{}{EOL}", pretty(&Value::Array(agents))));
    Ok(0)
}

// ---------------------------------------------------------------------------------------------
// models / reload / api / pair

async fn models(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let server = connection::resolve(global, server_args(input)).await?;
    wait_for_plugins(&server.client(), &cwd()).await;
    let response = server.client().call("model.list", Req::new().location(&cwd())).await?;
    let mut models: Vec<String> = response
        .get("data")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|m| {
                    format!(
                        "{}/{}",
                        m.get("providerID").and_then(Value::as_str).unwrap_or(""),
                        m.get("id").and_then(Value::as_str).unwrap_or("")
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    models.sort_by(|a, b| crate::term::locale_cmp(a, b));
    if !models.is_empty() {
        write_stdout(&format!("{}{EOL}", models.join(EOL)));
    }
    Ok(0)
}

async fn reload(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let server = connection::resolve(global, server_args(input)).await?;
    server.client().call("location.reload", Req::new()).await?;
    write_stdout(&format!("Configuration reloaded{EOL}"));
    Ok(0)
}

const METHODS: &[&str] = &["delete", "get", "head", "options", "patch", "post", "put"];

/// `interpolate(path, params)`
pub fn interpolate(path: &str, params: &indexmap::IndexMap<String, String>) -> anyhow::Result<String> {
    let mut used = std::collections::HashSet::new();
    let mut out = String::new();
    let mut rest = path;
    while let Some(start) = rest.find('{') {
        let Some(end) = rest[start..].find('}') else { break };
        let name = &rest[start + 1..start + end];
        out.push_str(&rest[..start]);
        let value = params.get(name).ok_or_else(|| anyhow::anyhow!("Missing path parameter: {name}"))?;
        used.insert(name.to_string());
        out.push_str(&crate::client::encode_component(value));
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    let query: Vec<(&String, &String)> = params.iter().filter(|(k, _)| !used.contains(k.as_str())).collect();
    if query.is_empty() {
        return Ok(out);
    }
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in query {
        s.append_pair(k, v);
    }
    Ok(format!("{out}?{}", s.finish()))
}

pub fn resolve_operation(spec: &Value, operation: &str, params: &indexmap::IndexMap<String, String>) -> anyhow::Result<(String, String)> {
    if let Some(paths) = spec.get("paths").and_then(Value::as_object) {
        for (path, ops) in paths {
            let Some(ops) = ops.as_object() else { continue };
            for (method, op) in ops {
                if !METHODS.contains(&method.as_str()) || op.get("operationId").and_then(Value::as_str) != Some(operation) {
                    continue;
                }
                return Ok((method.to_uppercase(), interpolate(path, params)?));
            }
        }
    }
    anyhow::bail!("Operation not found: {operation}")
}

async fn api(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let mut args = server_args(input);
    args.mismatch = Some(Mismatch::Ignore);
    let server = connection::resolve(global, args).await?;
    let client = server.client();
    let params = input.map("param").unwrap_or_default();
    let request = input.list("request");
    let (method, path) = if request.len() == 2 && METHODS.contains(&request[0].to_lowercase().as_str()) && request[1].starts_with('/') {
        (request[0].to_uppercase(), request[1].clone())
    } else {
        if request.len() != 1 {
            anyhow::bail!("Expected an operation name or an HTTP method and path");
        }
        let auth: Vec<(String, String)> = server.endpoint.authorization().map(|a| vec![("authorization".to_string(), a)]).unwrap_or_default();
        let response = client.raw("GET", "/openapi.json", &auth, None).await?;
        if !response.status().is_success() {
            anyhow::bail!("Failed to load OpenAPI document: HTTP {}", response.status().as_u16());
        }
        let spec: Value = response.json().await?;
        resolve_operation(&spec, &request[0], &params)?
    };
    let mut headers: indexmap::IndexMap<String, (String, String)> = indexmap::IndexMap::new();
    if let Some(a) = server.endpoint.authorization() {
        headers.insert("authorization".into(), ("authorization".into(), a));
    }
    for h in input.list("header") {
        let index = h.find(':').filter(|i| *i >= 1).ok_or_else(|| anyhow::anyhow!("Invalid header, expected name:value: {h}"))?;
        let name = h[..index].trim().to_string();
        headers.insert(name.to_lowercase(), (name, h[index + 1..].trim().to_string()));
    }
    let body = input.str("data");
    if body.is_some() && !headers.contains_key("content-type") {
        headers.insert("content-type".into(), ("content-type".into(), "application/json".into()));
    }
    let list: Vec<(String, String)> = headers.into_values().collect();
    let response = client.raw(&method, &path, &list, body).await?;
    let status = response.status();
    let output = response.text().await.unwrap_or_default();
    if !output.is_empty() {
        write_stdout(&format!("{output}{}", if output.ends_with(EOL) { "" } else { EOL }));
    }
    if !status.is_success() {
        write_stderr(&format!("HTTP {} {}{EOL}", status.as_u16(), status.canonical_reason().unwrap_or("")));
        return Ok(1);
    }
    Ok(0)
}

fn is_loopback(hostname: &str) -> bool {
    hostname == "localhost" || hostname.ends_with(".localhost") || hostname.starts_with("127.") || hostname == "[::1]"
}

/// `uqr.renderUnicodeCompact(data, {border: 2})`: two modules per character (`▀ ▄ █`).
pub fn qr_compact(data: &str) -> String {
    rally_util::qr::render_unicode_compact(data, 2)
}

async fn pair(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let config = ServiceConfig::new(global);
    let info = config.read();
    if info.disabled == Some(true) {
        anyhow::bail!("Pairing requires the background service; run `rally service unset disabled` first");
    }
    let remote = input.flag("remote");
    let url = input.str("url");
    if remote && url.is_some() {
        anyhow::bail!("--remote cannot be combined with --url");
    }
    if remote && info.remote.is_none() {
        if let Consent::Refused(code) = remote_consent(&config, &info, input.flag("yes"), &TerminalPrompt)? {
            return Ok(code);
        }
        // Changing the setting restarts the service, and the ensure below starts it again with the tunnel.
        set_remote(&config, true).await?;
    }
    let endpoint = service::ensure(&config.options(false), None).await?;
    let client = Client::new(&endpoint);
    let urls: Vec<String> = if remote {
        vec![remote_url(&client, &config).await?]
    } else {
        match &url {
            Some(u) => vec![u.clone()],
            None => client
                .call("server.info", Req::new())
                .await?
                .get("urls")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|u| u.as_str().map(String::from)).collect())
                .unwrap_or_default(),
        }
    };
    let pairing = client.call("server.pair", Req::new()).await?;
    let code = pairing.get("code").and_then(Value::as_str).unwrap_or("").to_string();
    let expires = pairing.get("expires_in").and_then(Value::as_f64).unwrap_or(300.0);
    let links: Vec<String> = urls
        .iter()
        .filter_map(|u| url::Url::parse(u).ok().and_then(|b| b.join(&format!("/auth/connect/{code}")).ok()).map(|l| l.to_string()))
        .collect();
    // Loopback URLs are useless to the scanning device, so the QR code only carries reachable addresses.
    let remote_urls: Vec<&String> = urls
        .iter()
        .filter(|u| url::Url::parse(u).ok().and_then(|p| p.host_str().map(|h| !is_loopback(&host_display(&p, h)))).unwrap_or(false))
        .collect();
    let mut lines = vec![String::new(), format!("  Open a link to connect. Links work once and expire in {} minutes.", (expires / 60.0).round()), String::new()];
    if links.is_empty() {
        lines.push("  (no server URLs)".into());
    } else {
        lines.extend(links.iter().map(|l| format!("  {l}")));
    }
    if !remote_urls.is_empty() {
        lines.push(String::new());
        let qr = qr_compact(&serde_json::json!({"code": code, "urls": remote_urls}).to_string());
        lines.push(qr.split('\n').map(|l| format!("  {l}")).collect::<Vec<_>>().join(EOL));
    }
    lines.push(String::new());
    write_stdout(&format!("{}{EOL}", lines.join(EOL)));
    if remote || url.is_some() {
        return Ok(0);
    }
    let parsed = url::Url::parse(&endpoint.url)?;
    let host = parsed.host_str().map(|h| host_display(&parsed, h)).unwrap_or_default();
    if !["localhost", "127.0.0.1", "[::1]"].contains(&host.as_str()) {
        return Ok(0);
    }
    let port = parsed.port().map(|p| p.to_string()).unwrap_or_default();
    write_stderr(
        &([
            "  Over SSH? Forward the port, then open the link on your machine:".to_string(),
            format!("  ssh -L {port}:{host}:{port} <host>"),
            format!("  If port {port} is busy locally, forward another port and use it in the link."),
            String::new(),
            "  To connect from other devices, run `rally service set hostname 0.0.0.0`.".to_string(),
            String::new(),
        ]
        .join(EOL)
            + EOL),
    );
    Ok(0)
}

/// `remoteWarning`
pub fn remote_warning() -> String {
    [
        "This will expose your rally server to the internet.",
        "Traffic is end-to-end encrypted, and access requires your server password.",
        "To pair locally instead, run `rally pair` without the --remote flag.",
    ]
    .join(EOL)
}

const REMOTE_NOT_ENABLED: &str = "Remote access was not enabled. To pair locally, run `rally pair`.";

/// The consent prompt's terminal (`RemoteConsentPrompt`).
pub trait ConsentPrompt {
    fn interactive(&self) -> bool;
    fn confirm(&self) -> Result<bool, crate::ui::Cancelled>;
}

struct TerminalPrompt;

impl ConsentPrompt for TerminalPrompt {
    fn interactive(&self) -> bool {
        crate::ui::interactive()
    }
    fn confirm(&self) -> Result<bool, crate::ui::Cancelled> {
        crate::ui::confirm("Expose your server to the internet?", true)
    }
}

#[derive(Debug, PartialEq)]
pub enum Consent {
    Accepted,
    /// Remote access stays off; exit with this code.
    Refused(i32),
}

/// `remoteConsent`: remote access is only explained and accepted the first time it is turned on; once accepted,
/// pairing goes straight through.
pub fn remote_consent(
    config: &ServiceConfig,
    info: &service::ServiceInfo,
    yes: bool,
    terminal: &dyn ConsentPrompt,
) -> anyhow::Result<Consent> {
    if info.remote.is_some() || info.remote_accepted == Some(true) {
        return Ok(Consent::Accepted);
    }
    if !yes && !terminal.interactive() {
        write_stderr(&format!("{}{EOL}Run interactively or pass --yes to continue.{EOL}", remote_warning()));
        return Ok(Consent::Refused(1));
    }
    crate::ui::log::warn(&remote_warning());
    if !yes {
        match terminal.confirm() {
            Err(crate::ui::Cancelled) => {
                crate::ui::cancel(REMOTE_NOT_ENABLED);
                return Ok(Consent::Refused(130));
            }
            Ok(false) => {
                crate::ui::log::info(REMOTE_NOT_ENABLED);
                return Ok(Consent::Refused(0));
            }
            Ok(true) => {}
        }
    }
    // `acceptRemote`
    let mut next = config.read();
    next.remote_accepted = Some(true);
    config.write(&next)?;
    Ok(Consent::Accepted)
}

/// The remote URL among the server's URLs: the one on `<route>.<tunnel hostname>`.
async fn find_remote_url(client: &Client, config: &ServiceConfig) -> Option<String> {
    let route = config.read().remote.map(|r| r.route)?;
    let hostname = crate::remote_tunnel::hostname(&route).ok().flatten()?;
    let info = client.call("server.info", Req::new()).await.ok()?;
    info.get("urls")?.as_array()?.iter().filter_map(Value::as_str).find_map(|candidate| {
        let parsed = url::Url::parse(candidate).ok()?;
        let host = parsed.host_str().map(|h| host_display(&parsed, h))?;
        (host == hostname.to_lowercase()).then(|| candidate.to_string())
    })
}

/// The service attaches the tunnel in the background, so wait for its URL to appear in server info.
async fn remote_url(client: &Client, config: &ServiceConfig) -> anyhow::Result<String> {
    let wait = async {
        loop {
            if let Some(url) = find_remote_url(client, config).await {
                return url;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    };
    match tokio::time::timeout(std::time::Duration::from_secs(3 * 60), wait).await {
        Ok(url) => Ok(url),
        // The service may not inherit the shell's environment.
        Err(_) => anyhow::bail!(
            "Timed out waiting for the remote tunnel; run `rally pair --remote` again to retry.{EOL}Behind an HTTP proxy, give the background service its address with `rally service set env HTTPS_PROXY <url>` (and `NO_PROXY` for hosts to reach directly)."
        ),
    }
}

/// `ServiceConfig.set("remote", ...)`: turning remote access on creates the device's tunnel first (a tunnel that
/// cannot be created leaves remote access off instead of a service that keeps retrying), then restarts the service
/// with a route; turning it off forgets the route.
async fn set_remote(config: &ServiceConfig, enabled: bool) -> anyhow::Result<()> {
    if enabled {
        crate::remote_tunnel::ensure().await?;
    }
    stop_service(config).await?;
    if enabled {
        config.remote()?;
        return Ok(());
    }
    let mut info = config.read();
    disable_remote(&mut info);
    config.write(&info)?;
    Ok(())
}

/// WHATWG `url.hostname` (IPv6 bracketed).
fn host_display(u: &url::Url, h: &str) -> String {
    match u.host() {
        Some(url::Host::Ipv6(_)) => format!("[{}]", h.trim_start_matches('[').trim_end_matches(']')),
        _ => h.to_string(),
    }
}

// ---------------------------------------------------------------------------------------------
// service

async fn service_start(global: &Global) -> anyhow::Result<i32> {
    let endpoint = service::ensure(&ServiceConfig::new(global).options(false), None).await?;
    write_stdout(&format!("{}{EOL}", endpoint.url));
    Ok(0)
}

async fn service_status(global: &Global) -> anyhow::Result<i32> {
    let options = ServiceConfig::new(global).options(false);
    let found = service::discover(&options.file, None).await;
    write_stdout(&format!("{}{EOL}", found.map(|e| e.url).unwrap_or_else(|| "stopped".into())));
    Ok(0)
}

async fn service_stop(global: &Global) -> anyhow::Result<i32> {
    let options = ServiceConfig::new(global).options(false);
    service::shutdown_persistent_pty(&options.file).await;
    service::stop(&options.file, Pty::Clear).await?;
    Ok(0)
}

async fn service_restart(global: &Global) -> anyhow::Result<i32> {
    let endpoint = restart_service(&ServiceConfig::new(global).options(false)).await?;
    write_stdout(&format!("{}{EOL}", endpoint.url));
    Ok(0)
}

/// `service restart`: stop the service (and its persistent terminals), then start it again.
pub(crate) async fn restart_service(options: &service::EnsureOptions) -> anyhow::Result<crate::client::Endpoint> {
    service::shutdown_persistent_pty(&options.file).await;
    service::stop(&options.file, Pty::Clear).await?;
    service::ensure(options, None).await
}

/// `disableRemote`: forgets the route; having had remote access on counts as accepting it.
fn disable_remote(info: &mut crate::service::ServiceInfo) {
    if info.remote.take().is_some() {
        info.remote_accepted = Some(true);
    }
}

const KEYS: &[&str] = &["disabled", "remote", "hostname", "port", "password", "cors", "env"];

fn config_key(key: &str) -> anyhow::Result<&'static str> {
    KEYS.iter().copied().find(|k| *k == key).ok_or_else(|| anyhow::anyhow!("Unknown service config key: {key}"))
}

async fn service_get(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let config = ServiceConfig::new(global);
    let key = input.str("key");
    let name = input.str("name");
    let out = match key {
        None => {
            let mut info = config.read();
            info.password = None;
            let mut v = serde_json::to_value(&info)?;
            if info.remote.is_some() {
                v["remote"] = serde_json::json!({});
            }
            pretty(&v)
        }
        Some(key) => {
            let selected = config_key(&key)?;
            if selected != "env" && name.is_some() {
                anyhow::bail!("Usage: rally service get {selected}");
            }
            let info = config.read();
            match selected {
                "disabled" => info.disabled.unwrap_or(false).to_string(),
                "remote" => info.remote.is_some().to_string(),
                "hostname" => info.hostname.unwrap_or_default(),
                "port" => info.port.map(|p| p.to_string()).unwrap_or_default(),
                "password" => config.password(None)?,
                "cors" => pretty(&serde_json::to_value(info.cors.unwrap_or_default())?),
                _ => {
                    let env = info.env.unwrap_or_default();
                    match name {
                        None => pretty(&serde_json::to_value(env)?),
                        Some(n) => env.get(&n).cloned().unwrap_or_default(),
                    }
                }
            }
        }
    };
    write_stdout(&format!("{out}{EOL}"));
    Ok(0)
}

async fn stop_service(config: &ServiceConfig) -> anyhow::Result<()> {
    service::stop(&config.options(false).file, Pty::Clear).await
}

async fn service_set(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let config = ServiceConfig::new(global);
    let key = input.str("key").unwrap_or_default();
    let value = input.str("value").unwrap_or_default();
    let nested = input.str("nestedValue");
    let selected = config_key(&key)?;
    if selected != "env" && nested.is_some() {
        anyhow::bail!("Usage: rally service set {selected} <value>");
    }
    match selected {
        "disabled" => {
            if value != "true" && value != "false" {
                anyhow::bail!("Disabled must be true or false");
            }
            if value == "true" {
                stop_service(&config).await?;
            }
            let mut info = config.read();
            info.disabled = Some(value == "true");
            config.write(&info)?;
        }
        "remote" => {
            if value != "true" && value != "false" {
                anyhow::bail!("Remote must be true or false");
            }
            set_remote(&config, value == "true").await?;
        }
        "hostname" => {
            stop_service(&config).await?;
            let mut info = config.read();
            info.hostname = Some(value);
            config.write(&info)?;
        }
        "port" => {
            let port = js_number(&value);
            if !port.is_some_and(|p| p.fract() == 0.0 && (1.0..=65_535.0).contains(&p)) {
                anyhow::bail!("Port must be between 1 and 65535");
            }
            stop_service(&config).await?;
            let mut info = config.read();
            info.port = port.map(|p| p as i64);
            config.write(&info)?;
        }
        "password" => {
            stop_service(&config).await?;
            config.password(Some(&value))?;
        }
        "env" => {
            let Some(nested) = nested else { anyhow::bail!("Usage: rally service set env <key> <value>") };
            stop_service(&config).await?;
            let mut info = config.read();
            info.env.get_or_insert_with(Default::default).insert(value, nested);
            config.write(&info)?;
        }
        _ => {
            let cors: Vec<String> = value.split(',').map(|o| o.trim().to_string()).collect();
            let bad = cors.iter().any(|origin| match url::Url::parse(origin) {
                Err(_) => true,
                Ok(u) => !matches!(u.scheme(), "http" | "https") || u.origin().ascii_serialization() != *origin,
            });
            if bad {
                anyhow::bail!("CORS must be a comma-separated list of HTTP(S) origins without paths or trailing slashes");
            }
            stop_service(&config).await?;
            let mut info = config.read();
            info.cors = Some(cors);
            config.write(&info)?;
        }
    }
    Ok(0)
}

/// JS `Number(value)` for decimal strings (trimmed; empty → 0).
fn js_number(v: &str) -> Option<f64> {
    let t = v.trim();
    if t.is_empty() {
        return Some(0.0);
    }
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return i64::from_str_radix(hex, 16).ok().map(|n| n as f64);
    }
    if t.chars().any(|c| c.is_ascii_alphabetic() && c != 'e' && c != 'E') {
        return if t == "Infinity" || t == "+Infinity" { Some(f64::INFINITY) } else { None };
    }
    t.parse::<f64>().ok()
}

async fn service_unset(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let config = ServiceConfig::new(global);
    let key = input.str("key").unwrap_or_default();
    let name = input.str("name");
    let selected = config_key(&key)?;
    if selected != "env" && name.is_some() {
        anyhow::bail!("Usage: rally service unset {selected}");
    }
    if selected == "env" && name.is_none() {
        anyhow::bail!("Usage: rally service unset env <key>");
    }
    if selected != "disabled" {
        stop_service(&config).await?;
    }
    let mut info = config.read();
    match selected {
        "disabled" => info.disabled = None,
        "remote" => disable_remote(&mut info),
        "hostname" => info.hostname = None,
        "port" => info.port = None,
        "password" => info.password = None,
        "cors" => info.cors = None,
        _ => {
            let mut env = info.env.take().unwrap_or_default();
            env.shift_remove(name.as_deref().unwrap_or(""));
            info.env = (!env.is_empty()).then_some(env);
        }
    }
    config.write(&info)?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_like_api_ts() {
        let mut p = indexmap::IndexMap::new();
        p.insert("sessionID".to_string(), "ses/a".to_string());
        p.insert("workspace".to_string(), "work".to_string());
        assert_eq!(interpolate("/api/session/{sessionID}", &p).unwrap(), "/api/session/ses%2Fa?workspace=work");
        assert!(interpolate("/x/{missing}", &p).unwrap_err().to_string().contains("Missing path parameter: missing"));
    }

    /// A watch that has said nothing is suspect: the peer may have restarted, or reaped the watch
    /// itself. These are the timing rules that decide when it is re-opened, kept pure so they can
    /// be tested without a relay or a clock.
    #[test]
    fn a_silent_watch_is_reopened_but_not_before_it_has_had_time_to_speak() {
        // A healthy idle peer pushes nothing, so silence under the threshold must never cost a
        // round trip — otherwise every idle machine would be re-opened on every pass.
        assert!(!rewatch_due(std::time::Duration::from_secs(29)));
        assert!(!rewatch_due(std::time::Duration::from_millis(0)));
        assert!(rewatch_due(REWATCH_AFTER));
        assert!(rewatch_due(std::time::Duration::from_secs(600)));
    }

    /// A machine that answers the relay but never pushes fails to open, over and over. Its retries
    /// must slow down instead of costing a relay round trip every pass.
    #[test]
    fn a_machine_that_keeps_failing_is_retried_on_a_growing_delay() {
        assert_eq!(backoff(0), std::time::Duration::from_secs(5));
        assert_eq!(backoff(1), std::time::Duration::from_secs(5));
        assert_eq!(backoff(4), std::time::Duration::from_secs(20));
        // Capped, so a machine gone for good is still probed now and then rather than never again.
        assert_eq!(backoff(1000), REWATCH_MAX_BACKOFF);
        assert_eq!(backoff(u32::MAX), REWATCH_MAX_BACKOFF);
    }

    /// The bug this whole change exists for: a peer restarts, the driver's watch on it dies, and
    /// every later pass *skipped the re-open* because it saw a watch for that device id. A held
    /// watch that has gone quiet must be replaced, and that decision must not be gated behind the
    /// failure backoff — the two are independent.
    #[test]
    fn a_quiet_watch_is_reopened_even_though_a_watch_is_still_held() {
        // Fresh watch: leave it alone.
        assert_eq!(next_action(Some(std::time::Duration::from_secs(1)), None), Action::Keep);
        // The peer restarted: the watch is still in the list, and it must be replaced.
        assert_eq!(next_action(Some(REWATCH_AFTER), None), Action::Reopen);
        assert_eq!(next_action(Some(std::time::Duration::from_secs(3600)), None), Action::Reopen);
        // Still a re-open even while a stale failure is on the books: holding a quiet watch is not
        // a reason to wait.
        assert_eq!(next_action(Some(REWATCH_AFTER), Some((9, std::time::Duration::from_secs(0)))), Action::Reopen);
    }

    /// Nothing held: open, unless a recent attempt failed and its backoff has not run out — a
    /// machine listed by the relay but not running `rally serve` must not cost a round trip a pass.
    #[test]
    fn an_unwatched_machine_opens_unless_a_recent_failure_says_wait() {
        assert_eq!(next_action(None, None), Action::Open);
        assert_eq!(next_action(None, Some((1, std::time::Duration::from_secs(0)))), Action::Wait);
        // The first backoff is 5 s.
        assert_eq!(next_action(None, Some((1, std::time::Duration::from_secs(4)))), Action::Wait);
        assert_eq!(next_action(None, Some((1, std::time::Duration::from_secs(5)))), Action::Open);
    }

    #[test]
    fn heap_dump_paths() {
        assert_eq!(posix_normalize("/a/b/../c/./d/"), "/a/c/d");
        assert_eq!(posix_join("/tmp/dumps/", "x.heapsnapshot"), "/tmp/dumps/x.heapsnapshot");
        assert_eq!(posix_join("/tmp//dumps", "x"), "/tmp/dumps/x");
        assert_eq!(heap_join("/var/log/opencode/x.heapsnapshot", "/tmp/d"), "/tmp/d/x.heapsnapshot");
        assert_eq!(heap_join("C:\\logs\\x.heapsnapshot", "D:/dumps/"), "D:\\dumps\\x.heapsnapshot");
    }

    #[test]
    fn js_numbers() {
        assert_eq!(js_number(" 80 "), Some(80.0));
        assert_eq!(js_number("1e3"), Some(1000.0));
        assert_eq!(js_number("abc"), None);
    }

    // ---- the driver's credential (`turn_hook`) ------------------------------------------------

    /// A config directory holding only `rally.json`, so discovery never reaches the real one.
    fn provider_config(dir: &std::path::Path, body: serde_json::Value) -> std::path::PathBuf {
        let config = dir.join("config");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("rally.json"), body.to_string()).unwrap();
        config
    }

    #[test]
    fn the_turn_offer_reads_the_local_providers_api_key() {
        let dir = tempfile::tempdir().unwrap();
        let config = provider_config(
            dir.path(),
            serde_json::json!({ "provider": { "hms1": { "options": { "apiKey": "sk-local" } } } }),
        );
        assert_eq!(provider_key(&config, "hms1").as_deref(), Some("sk-local"));
    }

    #[test]
    fn a_provider_without_a_key_has_no_credential_to_offer() {
        let dir = tempfile::tempdir().unwrap();
        let config = provider_config(
            dir.path(),
            // A provider this machine has but holds no key for: `env` is read at request time, so
            // there is no secret to hand over. The offer still goes out — it carries the model —
            // but with no credential in it.
            serde_json::json!({ "provider": { "hms1": { "env": ["HMS1_API_KEY"], "options": { "baseURL": "http://hms1" } } } }),
        );
        assert_eq!(provider_key(&config, "hms1"), None, "no key, so nothing to seal");
        assert_eq!(provider_key(&config, "unknown"), None, "and neither is a provider this machine lacks");
    }

    #[test]
    fn the_turn_offer_ignores_an_empty_key() {
        let dir = tempfile::tempdir().unwrap();
        let config = provider_config(dir.path(), serde_json::json!({ "provider": { "hms1": { "options": { "apiKey": "" } } } }));
        assert_eq!(provider_key(&config, "hms1"), None, "an empty key would replace nothing");
    }

    #[test]
    fn the_turn_offer_ignores_an_unexpanded_placeholder() {
        // `${…}` is not rally's substitution syntax, so it survives the load as a literal and would
        // be sealed over the relay as if it were a key. `{env:…}` should never survive a load, but a
        // residual one means the same thing: this machine has no key to hand over.
        assert!(!is_credential("${HMS1_API_KEY}"), "shell syntax is not a credential");
        assert!(!is_credential("{env:HMS1_API_KEY}"), "a residual env placeholder is not one either");
        assert!(is_credential("hms-fht_real"), "a real key is");
        assert!(!is_credential(""), "and an empty value would replace nothing");
    }

    #[test]
    fn the_turn_offer_carries_a_provider_definition_the_peer_may_lack() {
        let dir = tempfile::tempdir().unwrap();
        let config = provider_config(
            dir.path(),
            serde_json::json!({ "provider": { "cantrust": {
                "name": "CanTrust",
                "npm": "@opencode/ai/providers/openai-compatible",
                "options": { "baseURL": "https://api.cantrustai.xyz/v1", "apiKey": "sk-cantrust" },
                "models": { "m1": { "name": "One" } }
            } } }),
        );

        let (id, value) = provider_definition(&config, "cantrust").expect("a provider the peer could lack");
        assert_eq!(id, "cantrust");
        assert_eq!(value["package"], "@opencode/ai/providers/openai-compatible");
        assert_eq!(value["settings"]["baseURL"], "https://api.cantrustai.xyz/v1");
        assert_eq!(value["models"]["m1"]["name"], "One");
    }

    #[test]
    fn the_turn_offer_does_not_carry_a_key_only_provider() {
        // Both machines already know this provider; Phase A's credential is the whole story, and a
        // definition would only add a second way to override the peer's own baseURL.
        let dir = tempfile::tempdir().unwrap();
        let config = provider_config(
            dir.path(),
            serde_json::json!({ "provider": { "hms1": { "options": { "apiKey": "sk-local" } } } }),
        );
        assert!(provider_definition(&config, "hms1").is_none());
        assert!(provider_definition(&config, "unknown").is_none());
    }

    #[test]
    fn the_turn_offer_does_not_carry_a_definition_the_peer_must_refuse() {
        // The peer enforces these itself; not offering them keeps a legitimate offer from becoming a
        // failed request that also loses the credential.
        for provider in [
            // A loopback endpoint is *this* machine's runtime; the peer must use its own.
            serde_json::json!({ "npm": "@opencode/ai/providers/openai-compatible", "options": { "baseURL": "http://127.0.0.1:11434/v1" } }),
            // `env` names variables on whichever machine evaluates them.
            serde_json::json!({ "npm": "@opencode/ai/providers/openai-compatible", "env": ["HMS1_API_KEY"], "options": { "baseURL": "https://api.example.com/v1" } }),
            // `canonical` inherits an identity this machine signs in with.
            serde_json::json!({ "canonical": "openai", "npm": "@opencode/ai/providers/openai-compatible" }),
        ] {
            let dir = tempfile::tempdir().unwrap();
            // The native `providers` key, not the legacy `provider` one: `canonical` is a v2 field
            // and the legacy migration has nowhere to put it, so a legacy fixture silently drops
            // it and the case would pass for the wrong reason.
            let config = provider_config(dir.path(), serde_json::json!({ "providers": { "p": provider } }));
            assert!(provider_definition(&config, "p").is_none(), "this one must not be offered: {provider}");
        }

        // Negative control: the same native definition without `canonical` *is* offered, so the
        // refusal above is `canonical`'s doing and not the native path dropping everything.
        let dir = tempfile::tempdir().unwrap();
        let config = provider_config(
            dir.path(),
            serde_json::json!({ "providers": { "p": {
                "package": "@opencode/ai/providers/openai-compatible"
            } } }),
        );
        assert!(provider_definition(&config, "p").is_some(), "without canonical it travels");
    }

    // `pair-remote-consent.test.ts`

    fn temp_global(dir: &std::path::Path) -> Global {
        Global {
            home: dir.join("home"),
            data: dir.join("data"),
            cache: dir.join("cache"),
            config: dir.join("config"),
            state: dir.join("state"),
            tmp: dir.join("tmp"),
            bin: dir.join("bin"),
            log: dir.join("log"),
            repos: dir.join("repos"),
        }
    }

    /// Records whether the user was asked so tests can assert the prompt was skipped.
    struct Terminal {
        interactive: bool,
        answer: Option<bool>,
        asked: std::cell::Cell<usize>,
    }

    impl Terminal {
        fn new(interactive: bool, answer: Option<bool>) -> Terminal {
            Terminal { interactive, answer, asked: std::cell::Cell::new(0) }
        }
    }

    impl ConsentPrompt for Terminal {
        fn interactive(&self) -> bool {
            self.interactive
        }
        fn confirm(&self) -> Result<bool, crate::ui::Cancelled> {
            self.asked.set(self.asked.get() + 1);
            self.answer.ok_or(crate::ui::Cancelled)
        }
    }

    fn consent(config: &ServiceConfig, yes: bool, terminal: &Terminal) -> Consent {
        remote_consent(config, &config.read(), yes, terminal).unwrap()
    }

    fn saved(config: &ServiceConfig) -> Value {
        serde_json::to_value(config.read()).unwrap()
    }

    #[test]
    fn first_enable_asks_before_remote_access_is_enabled_and_remembers_acceptance() {
        let dir = tempfile::tempdir().unwrap();
        let config = ServiceConfig::new(&temp_global(dir.path()));
        let accepting = Terminal::new(true, Some(true));
        assert_eq!(consent(&config, false, &accepting), Consent::Accepted);
        assert_eq!(accepting.asked.get(), 1);
        assert_eq!(saved(&config), serde_json::json!({"remoteAccepted": true}));

        let again = Terminal::new(true, Some(false));
        assert_eq!(consent(&config, false, &again), Consent::Accepted);
        assert_eq!(again.asked.get(), 0);
    }

    #[test]
    fn declining_enables_nothing_and_asks_again_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let config = ServiceConfig::new(&temp_global(dir.path()));
        let declining = Terminal::new(true, Some(false));
        assert_eq!(consent(&config, false, &declining), Consent::Refused(0));
        assert_eq!(declining.asked.get(), 1);
        assert_eq!(saved(&config), serde_json::json!({}));

        let cancelling = Terminal::new(true, None);
        assert_eq!(consent(&config, false, &cancelling), Consent::Refused(130));
        assert_eq!(saved(&config), serde_json::json!({}));
    }

    #[test]
    fn already_enabled_or_previously_enabled_remote_access_does_not_ask() {
        let dir = tempfile::tempdir().unwrap();
        let config = ServiceConfig::new(&temp_global(dir.path()));
        config.remote().unwrap();
        let enabled = Terminal::new(false, None);
        assert_eq!(consent(&config, false, &enabled), Consent::Accepted);
        assert_eq!(enabled.asked.get(), 0);

        // Turning remote access off forgets the address but not that it was enabled.
        let mut info = config.read();
        disable_remote(&mut info);
        config.write(&info).unwrap();
        assert_eq!(saved(&config), serde_json::json!({"remoteAccepted": true}));
        let disabled = Terminal::new(false, None);
        assert_eq!(consent(&config, false, &disabled), Consent::Accepted);
        assert_eq!(disabled.asked.get(), 0);
    }

    #[test]
    fn remote_route_is_random_stable_and_a_valid_tunnel_route() {
        let dir = tempfile::tempdir().unwrap();
        let config = ServiceConfig::new(&temp_global(dir.path()));
        let route = config.remote().unwrap();
        assert!(route.len() == 16 && route.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{route}");
        // The tunnel client rejects invalid route names, which would keep the service from ever attaching.
        let routes = [(route.clone(), "127.0.0.1:4096".to_string())];
        assert!(rally_tunnel::names::validate_routes(routes.iter().map(|(a, b)| (a, b))).is_ok());
        assert_eq!(saved(&config), serde_json::json!({"remote": {"route": route}}));
        assert_eq!(config.remote().unwrap(), route);
        let mut info = config.read();
        disable_remote(&mut info);
        config.write(&info).unwrap();
        assert_ne!(config.remote().unwrap(), route);
    }

    #[test]
    fn without_a_terminal_first_enable_fails_unless_yes_accepts() {
        let dir = tempfile::tempdir().unwrap();
        let config = ServiceConfig::new(&temp_global(dir.path()));
        let headless = Terminal::new(false, None);
        assert_eq!(consent(&config, false, &headless), Consent::Refused(1));
        assert_eq!(headless.asked.get(), 0);
        assert_eq!(saved(&config), serde_json::json!({}));

        assert_eq!(consent(&config, true, &headless), Consent::Accepted);
        assert_eq!(headless.asked.get(), 0);
        assert_eq!(saved(&config), serde_json::json!({"remoteAccepted": true}));
    }
}
