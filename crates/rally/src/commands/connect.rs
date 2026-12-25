//! `rally connect ...` and `rally relay` — the Connect relay CLI.
//!
//! `setup` signs this machine in to one or more account groups (from `gh` by
//! default, or explicit `--account`/`RALLY_CONNECT_ACCOUNT` keys), reports the
//! agent CLIs installed here, and stores the registrations in `connect.json`.

use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::Value;

use crate::cli::parse::Input;
use crate::term::{EOL, write_stderr, write_stdout};
use rally_connect::chat::{self as connect_chat, ChatOp, DEFAULT_TIMEOUT};
use rally_connect::config::{AccountState, ConnectConfig};
use rally_connect::crypto::Keypair;
use rally_connect::protocol::{Device, Frame, TaskFrame};
use rally_connect::{client, environment, identity, multi, sync};
use rally_config::fleet;

fn config_dir() -> std::path::PathBuf {
    rally_util::Global::resolve().config
}

fn load_config() -> Result<ConnectConfig> {
    ConnectConfig::load_from(&config_dir())?.context("run `rally connect setup` first")
}

/// Agent CLIs installed on this machine, so other devices can see them.
fn local_harnesses() -> Vec<String> {
    const KNOWN: &[&str] = &["opencode", "codex", "claude", "rally"];
    KNOWN
        .iter()
        .filter(|exe| which::which(exe).is_ok())
        .map(|exe| exe.to_string())
        .collect()
}

/// Build a device id, stable per (host, nonce). The account is deliberately not
/// part of it: one machine is one device even when it joins several groups.
fn device_id(host: &str, nonce: u32) -> String {
    format!("{host}-{nonce:08x}")
}

pub async fn setup(input: &Input) -> Result<i32> {
    let relay = input.str("relay").unwrap_or_else(|| rally_connect::DEFAULT_RELAY.to_string());

    // Explicit keys win: `RALLY_CONNECT_ACCOUNT=personal,gh:123` or repeated
    // `--account`. Otherwise use the active `gh` account.
    let mut keys = input.list("account");
    if keys.is_empty() {
        if let Ok(raw) = std::env::var(identity::ACCOUNT_ENV) {
            keys = identity::parse_keys(&raw)?;
        }
    }
    let accounts = if keys.is_empty() {
        identity::accounts().await?
    } else {
        keys.into_iter()
            .map(|account| {
                let login = std::env::var(identity::LOGIN_ENV).unwrap_or_else(|_| account.clone());
                identity::Identity { account, login }
            })
            .collect::<Vec<_>>()
    };

    let host = std::env::var("HOSTNAME").unwrap_or_else(|_| "host".to_string());
    let name = input.str("name").unwrap_or_else(|| host.clone());
    let harnesses = local_harnesses();

    // One machine is one device: the same id and keypair are registered into
    // every group, so joining two accounts does not create two rows.
    let keypair = Keypair::generate();
    let nonce: u32 = rand::random();
    let device = Device {
        id: device_id(&host, nonce),
        name: name.clone(),
        public_key: keypair.public_b64(),
        harnesses: harnesses.clone(),
        last_seen: 0,
    };

    let mut registrations = Vec::with_capacity(accounts.len());
    for id in &accounts {
        let token = client::register(&relay, &id.account(), device.clone()).await?;
        registrations.push(AccountState {
            account: id.account(),
            device: device.clone(),
            secret: keypair.secret_b64(),
            token,
        });
    }

    let primary = registrations.remove(0);
    let config = ConnectConfig {
        relay: relay.clone(),
        account: primary.account.clone(),
        device: primary.device.clone(),
        secret: primary.secret.clone(),
        token: primary.token.clone(),
        extra: registrations,
    };
    let path = config.save_to(&config_dir())?;

    let mut logins: Vec<&str> = Vec::new();
    for a in &accounts {
        if !logins.contains(&a.login.as_str()) {
            logins.push(&a.login);
        }
    }
    write_stdout(&format!(
        "signed in as {}{EOL}accounts: {}{EOL}device: {} ({}){EOL}relay: {relay}{EOL}agents: {}{EOL}config: {}{EOL}",
        logins.join(", "),
        config.accounts().iter().map(|a| a.account.as_str()).collect::<Vec<_>>().join(", "),
        config.device.name,
        config.device.id,
        if harnesses.is_empty() { "none".to_string() } else { harnesses.join(", ") },
        path.display(),
    ));
    Ok(0)
}

pub async fn devices() -> Result<i32> {
    let config = load_config()?;
    let list = multi::all_devices(&config).await?;
    if list.is_empty() {
        write_stdout(&format!("no devices on this account yet{EOL}"));
        return Ok(0);
    }
    let now = rally_connect::now_ms();
    let ours: Vec<String> = config.accounts().into_iter().map(|a| a.device.id).collect();
    for env in environment::sort_environments(list.into_iter().map(|d| environment::Environment::from_device(d, now)).collect()) {
        let marker = if ours.contains(&env.id) { "*" } else { " " };
        write_stdout(&format!("{marker} {}{EOL}", env.summary()));
    }
    Ok(0)
}

pub async fn launch(input: &Input) -> Result<i32> {
    let target = input.str("target").context("missing device")?;
    let prompt = input.str("prompt").context("missing prompt")?;
    let config = load_config()?;
    let grouped = multi::devices_by_account(&config).await;
    let recipient = grouped
        .iter()
        .find_map(|(_, devices)| devices.iter().find(|d| d.id == target || d.name == target))
        .with_context(|| format!("device not found: {target}"))?;
    let recipient = recipient.clone();

    // Send from the group this device belongs to: that group's token can
    // address it, and its public key seals the frame.
    let (group, _) = grouped
        .iter()
        .find(|(_, devices)| devices.iter().any(|d| d.id == recipient.id))
        .context("device group not found")?;
    let sender = config
        .accounts()
        .into_iter()
        .find(|a| &a.account == group)
        .context("account group not found")?;
    let keypair = sender.keypair()?;

    let id = format!("task-{}", rally_connect::now_ms());
    let task = TaskFrame::Start {
        id: id.clone(),
        prompt,
        provider: "opencode".to_string(),
        model: input.str("model"),
    };
    let ciphertext = keypair.encrypt(&recipient.public_key, &serde_json::to_vec(&task)?)?;
    client::send_frame(
        &config.relay,
        &Frame { from: sender.device.id.clone(), to: recipient.id.clone(), ciphertext, id: String::new(), time: 0 },
    )
    .await?;
    write_stdout(&format!("launched {id} on {}{EOL}", recipient.name));
    Ok(0)
}

pub async fn poll() -> Result<i32> {
    let config = load_config()?;
    let list = multi::all_devices(&config).await?;
    for (account, frame) in multi::poll_all(&config).await? {
        let sender = list.iter().find(|d| d.id == frame.from);
        let keypair = config.accounts().into_iter().find(|a| a.account == account).map(|a| a.keypair()).transpose()?;
        let (Some(sender), Some(keypair)) = (sender, keypair) else { continue };
        let Ok(plain) = keypair.decrypt(&sender.public_key, &frame.ciphertext) else { continue };
        let Ok(task) = serde_json::from_slice::<TaskFrame>(&plain) else { continue };
        match task {
            TaskFrame::Chunk { text, .. } => write_stdout(&text),
            TaskFrame::Done { ok, .. } => write_stdout(&format!("{EOL}[done: {ok}]{EOL}")),
            TaskFrame::Start { id, prompt, .. } => write_stdout(&format!("[start {id}] {prompt}{EOL}")),
        }
    }
    Ok(0)
}

/// `rally connect share <target> [path]` — send a project through the relay.
///
/// No SSH and no open port: the files are sealed to the target device's key
/// and pushed through the same relay tasks use, so the relay only sees
/// ciphertext. The receiving machine decides where they land (its share
/// folder), so this works whatever user or home layout it has.
pub async fn share(input: &Input) -> Result<i32> {
    let target = input.str("target").context("missing device")?;
    let local = match input.str("path") {
        Some(p) => std::path::PathBuf::from(p),
        None => std::env::current_dir().context("reading the current directory")?,
    };
    let config = load_config()?;
    let include_build = input.flag("include-build");

    let files = sync::collect(&local, include_build)?;
    let bytes: u64 = files.iter().map(|f| f.size).sum();
    write_stdout(&format!(
        "sending {} file(s), {:.1} KiB to {target}...{EOL}",
        files.len(),
        bytes as f64 / 1024.0
    ));

    let sent = sync::push(&config, &target, &local, include_build).await?;
    write_stdout(&format!(
        "sent {} file(s), {:.1} KiB to {target}{EOL}  as `{}` in its share folder (see `rally serve`'s log there){EOL}",
        sent.files,
        sent.bytes as f64 / 1024.0,
        sent.project,
    ));
    Ok(0)
}

/// `rally connect chat <target> [--session <id>] [--limit <n>] [--json] [--timeout <secs>]`
///
/// No SSH and no `machines.json`: the request and the reply are encrypted frames
/// through the same relay that carries tasks and projects. The target must be
/// online and running `rally serve`, which answers against its own database.
pub async fn chat(input: &Input) -> Result<i32> {
    let target = input.str("target").context("missing device")?;
    let session = input.str("session");
    let limit = input.int("limit").map(|n| n as usize);
    let seconds = input.int("timeout").unwrap_or(DEFAULT_TIMEOUT.as_secs() as i64).max(1);
    let has_session = session.is_some();
    let op = match session {
        Some(id) => ChatOp::Read { session: id },
        None => ChatOp::List { limit },
    };

    warn_local_service();

    let config = load_config()?;
    let data = connect_chat::request(&config, &target, op, Duration::from_secs(seconds as u64)).await?;
    if input.flag("json") {
        write_stdout(&format!("{}{EOL}", serde_json::to_string_pretty(&data)?));
    } else if has_session {
        print_chat_messages(&data);
    } else {
        print_chat_sessions(&data);
    }
    Ok(0)
}

/// A managed service runs its own `rally serve` heartbeat. It polls the same device queue
/// as this command, so it can ack our reply first. Say so up front instead of hanging quietly.
fn warn_local_service() {
    let global = rally_util::Global::resolve();
    let file = crate::service::ServiceConfig::new(&global).options(false).file;
    if let Some(reg) = rally_server::service::read_registration(&file) {
        write_stderr(&format!(
            "warning: a local rally service is running ({}) — its `rally serve` heartbeat may consume the reply.{EOL}If this times out, run `rally service stop` and try again.{EOL}",
            reg.url
        ));
    }
}

fn print_chat_sessions(data: &Value) {
    let Some(rows) = data.as_array() else {
        write_stdout(&format!("unexpected response (expected a session list){EOL}"));
        return;
    };
    if rows.is_empty() {
        write_stdout(&format!("no sessions on that device{EOL}"));
        return;
    }
    write_stdout(&format!("{:<38} {:<28} {:<16} {:>9}{EOL}", "ID", "TITLE", "UPDATED", "COST"));
    for row in rows {
        let id = row.get("id").and_then(Value::as_str).unwrap_or("");
        let title = row.get("title").and_then(Value::as_str).unwrap_or("");
        let updated = row.get("time").and_then(|t| t.get("updated")).and_then(Value::as_u64).unwrap_or(0);
        let when = chrono::DateTime::from_timestamp_millis(updated as i64)
            .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_default();
        let cost = row.get("cost").and_then(Value::as_f64).unwrap_or(0.0);
        write_stdout(&format!(
            "{:<38} {:<28} {:<16} {:>9.4}{EOL}",
            clip(id, 38),
            clip(title, 28),
            when,
            cost
        ));
    }
}

fn print_chat_messages(data: &Value) {
    let Some(rows) = data.as_array() else {
        write_stdout(&format!("unexpected response (expected a message list){EOL}"));
        return;
    };
    if rows.is_empty() {
        write_stdout(&format!("no messages in that session{EOL}"));
        return;
    }
    // The store returns most-recent-first; print a readable transcript.
    for row in rows.iter().rev() {
        let role = row.get("type").and_then(Value::as_str).unwrap_or("?");
        let text = message_text(row).replace(['\n', '\r'], " ");
        write_stdout(&format!("{role:>9}  {}{EOL}", clip(&text, 240)));
    }
}

/// Pull displayable text out of a decoded message (a plain `text` field or content parts).
fn message_text(row: &Value) -> String {
    if let Some(text) = row.get("text").and_then(Value::as_str) {
        return text.to_string();
    }
    let Some(parts) = row.get("content").and_then(Value::as_array) else {
        return String::new();
    };
    parts
        .iter()
        .filter_map(|part| {
            let text = part.get("text").and_then(Value::as_str)?;
            (part.get("type").and_then(Value::as_str) == Some("text") || part.get("type").is_none()).then_some(text)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    format!("{}…", text.chars().take(max.saturating_sub(1)).collect::<String>())
}

/// `rally connect config grant|revoke|list` — the fleet trust block, without hand-editing JSON.
///
/// This machine's own config, always: the block says whether *this* machine takes a secret from a
/// peer, so there is no remote-write path (a peer's answer would need that peer's file, and the
/// relay carries frames, not config edits). Edit the peer's file there, or run this on it.
pub fn config_grant(input: &Input) -> Result<i32> {
    let device = input.str("device").context("missing device")?;
    let dir = config_dir();
    match fleet::grant(&dir, &device) {
        Ok(granted) => {
            write_stdout(&grant_text(&device, granted, &fleet::write_target(&dir).display().to_string()));
            Ok(0)
        }
        Err(e) => {
            write_stderr(&format!("{e}{EOL}"));
            Ok(1)
        }
    }
}

pub fn config_revoke(input: &Input) -> Result<i32> {
    let device = input.str("device").context("missing device")?;
    let dir = config_dir();
    match fleet::revoke(&dir, &device) {
        Ok(revoked) => {
            write_stdout(&revoke_text(&device, revoked, &fleet::write_target(&dir).display().to_string()));
            Ok(0)
        }
        Err(e) => {
            write_stderr(&format!("{e}{EOL}"));
            Ok(1)
        }
    }
}

pub fn config_list() -> Result<i32> {
    let trust = fleet::read(&config_dir());
    write_stdout(&list_text(&trust));
    Ok(0)
}

/// The three states must be unmistakable, so each line spells its meaning out instead of relying
/// on a reader remembering what an absent list means.
fn list_text(trust: &fleet::Trust) -> String {
    let state = trust.state();
    let described = match &state {
        fleet::TrustState::Off => "OFF — a driver's provider key is refused".to_string(),
        fleet::TrustState::GroupWide => "UNSET — any device in this account's relay group".to_string(),
        fleet::TrustState::Nobody => "EXPLICIT EMPTY LIST — trust nobody".to_string(),
        fleet::TrustState::Devices(ids) => format!("EXPLICIT LIST — {} device(s)", ids.len()),
    };
    let mut lines = vec![
        format!("accept_turn_config: {}", if trust.accept { "true" } else { "false" }),
        format!("trusted_devices: {described}"),
    ];
    if let fleet::TrustState::Devices(ids) = &state {
        lines.extend(ids.iter().map(|id| format!("  {id}")));
    }
    lines.push(format!("config: {}", trust.file.display()));
    format!("{}{EOL}", lines.join(EOL))
}

fn grant_text(device: &str, granted: fleet::Granted, file: &str) -> String {
    let mut lines = Vec::new();
    lines.push(if granted.added { format!("trusted {device}") } else { format!("{device} is already trusted") });
    if granted.enabled {
        lines.push(
            "accept_turn_config is now on: this machine uses a driver's provider key for the turns it drives here"
                .to_string(),
        );
    }
    if granted.narrowed {
        lines.push(format!(
            "note: trusted_devices was unset (every device in this account's relay group); it is now the explicit list [{device}]"
        ));
    }
    lines.push(format!("config: {file}"));
    format!("{}{EOL}", lines.join(EOL))
}

fn revoke_text(device: &str, revoked: fleet::Revoked, file: &str) -> String {
    match revoked {
        fleet::Revoked::Removed { remaining: 0 } => format!(
            "revoked {device}{EOL}\
             trusted_devices is now an EXPLICIT EMPTY LIST: this machine trusts NOBODY.{EOL}\
             That is NOT the same as unset, which would trust every device in this account's relay group.{EOL}\
             config: {file}{EOL}"
        ),
        fleet::Revoked::Removed { remaining } => {
            format!("revoked {device}{EOL}{remaining} device(s) still trusted{EOL}config: {file}{EOL}")
        }
        fleet::Revoked::NotListed => {
            format!("{device} was not in trusted_devices; nothing changed{EOL}config: {file}{EOL}")
        }
    }
}

pub async fn relay(input: &Input) -> Result<i32> {
    let hostname = input.str("hostname").unwrap_or_else(|| "127.0.0.1".to_string());
    let port = input.int("port").map(|p| p as u16).unwrap_or(7788);
    rally_connect::relay::run(&hostname, port).await?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trust(accept: bool, trusted: Option<Vec<&str>>) -> fleet::Trust {
        fleet::Trust {
            accept,
            trusted: trusted.map(|ids| ids.into_iter().map(str::to_string).collect()),
            file: std::path::PathBuf::from("/home/u/.config/rally/rally.json"),
        }
    }

    #[test]
    fn list_names_each_of_the_three_states_unambiguously() {
        let off = list_text(&trust(false, None));
        assert!(off.contains("accept_turn_config: false"), "{off}");
        assert!(off.contains("trusted_devices: OFF"), "{off}");
        assert!(!off.contains("UNSET"), "off is not the same as unset: {off}");

        let group = list_text(&trust(true, None));
        assert!(group.contains("accept_turn_config: true"), "{group}");
        assert!(group.contains("trusted_devices: UNSET — any device in this account's relay group"), "{group}");

        let nobody = list_text(&trust(true, Some(vec![])));
        assert!(nobody.contains("trusted_devices: EXPLICIT EMPTY LIST — trust nobody"), "{nobody}");
        assert!(!nobody.contains("UNSET"), "an empty list must never read as unset: {nobody}");

        let explicit = list_text(&trust(true, Some(vec!["dev_a", "dev_b"])));
        assert!(explicit.contains("trusted_devices: EXPLICIT LIST — 2 device(s)"), "{explicit}");
        assert!(explicit.contains("  dev_a") && explicit.contains("  dev_b"), "{explicit}");
        assert!(explicit.contains("config: /home/u/.config/rally/rally.json"), "{explicit}");
    }

    #[test]
    fn revoking_the_last_device_says_an_empty_list_trusts_nobody() {
        let text = revoke_text("dev_a", fleet::Revoked::Removed { remaining: 0 }, "/c/rally.json");
        assert!(text.contains("revoked dev_a"), "{text}");
        assert!(text.contains("EXPLICIT EMPTY LIST: this machine trusts NOBODY"), "{text}");
        assert!(text.contains("NOT the same as unset"), "{text}");
        assert!(text.contains("relay group"), "{text}");
    }

    #[test]
    fn revoking_one_of_several_does_not_claim_nobody_is_trusted() {
        let text = revoke_text("dev_a", fleet::Revoked::Removed { remaining: 2 }, "/c/rally.json");
        assert!(text.contains("2 device(s) still trusted"), "{text}");
        assert!(!text.contains("NOBODY"), "{text}");
    }

    #[test]
    fn grant_reports_that_it_turned_acceptance_on() {
        let text = grant_text("dev_a", fleet::Granted { added: true, enabled: true, narrowed: true }, "/c/rally.json");
        assert!(text.contains("trusted dev_a"), "{text}");
        assert!(text.contains("accept_turn_config is now on"), "a silent no-op grant would be a bug: {text}");
        assert!(text.contains("was unset") && text.contains("[dev_a]"), "{text}");

        let again = grant_text("dev_a", fleet::Granted { added: false, enabled: false, narrowed: false }, "/c/rally.json");
        assert!(again.contains("already trusted"), "{again}");
        assert!(!again.contains("now on"), "{again}");
    }
}
