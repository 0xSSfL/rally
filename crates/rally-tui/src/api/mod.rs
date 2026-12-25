//! HTTP client for the opencode v2 API (`packages/client`, generated promise client subset).

pub mod sse;
pub mod types;

use base64::Engine;
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::sync::{Arc, RwLock};
use types::*;

/// The media-URI capability a client lists to read stored media as `media:<hash>` refs (`client/src/promise/media.ts`).
/// The wire name keeps its upstream-compat spelling; the feature itself is on by default.
const CAPABILITIES_HEADER: &str = "X-OpenCode-Capabilities";
const MEDIA_URI_CAPABILITY: &str = "experimental-media-uri";

/// An error returned by the server (`{_tag, message, ...}`) or the transport.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: u16,
    pub tag: String,
    pub message: String,
    pub body: Value,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

/// A server endpoint: base URL plus the basic-auth password (username `opencode`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Endpoint {
    pub url: String,
    pub password: Option<String>,
}

/// Which machine a thing belongs to (the design notes).
///
/// A session id names a session on **one** server; the same shape of id can exist on another, so
/// an id alone cannot say where it is to be read from. `Host` is that missing half: it travels with
/// a route, a store and an event stream, and it — never the id — decides which server a read is
/// sent to. `id: None` is the machine this TUI was started against (the local service, or the one
/// `--server` named); `id: Some(_)` is a fleet device reached through the relay.
///
/// `name` is for people ("work", "buildbox"), the `id` is for addressing. An empty `id` and `None`
/// are the same thing on purpose — the fleet already uses the empty string for "this machine" — so
/// [`Host::new`] folds one into the other and two spellings of "here" cannot become two hosts.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Host {
    pub id: Option<String>,
    pub name: String,
}

impl Host {
    /// The machine this TUI started on: the local service, named what the rail names it.
    pub fn local(name: impl Into<String>) -> Host {
        Host { id: None, name: name.into() }
    }

    /// A fleet machine. An empty `id` means "here", exactly as it does in the fleet snapshot.
    pub fn new(id: Option<String>, name: impl Into<String>) -> Host {
        Host { id: id.filter(|id| !id.is_empty()), name: name.into() }
    }

    /// Is this the machine the TUI is running against, rather than a peer on the relay?
    pub fn is_local(&self) -> bool {
        self.id.is_none()
    }

    /// The key a [`std::collections::HashMap`] of hosts is addressed by. Two `Host`s that differ
    /// only in `name` are one machine — the id is what addresses it, the name is what shows.
    pub fn key(&self) -> HostKey {
        HostKey(self.id.clone())
    }
}

impl std::fmt::Display for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

/// A [`Host`] reduced to what addresses it: the fleet id, or `None` for this machine. Maps are keyed
/// by this rather than by `Host` so a machine that reports a new name keeps one entry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct HostKey(pub Option<String>);

impl HostKey {
    pub fn of(host: &Host) -> HostKey {
        host.key()
    }

    pub fn local() -> HostKey {
        HostKey(None)
    }

    pub fn is_local(&self) -> bool {
        self.0.is_none()
    }
}

/// The swappable part of a [`Client`]. Every clone shares it, so a managed-service reconnect
/// (`context/client.tsx`: `api = next.api; url = next.url`, new persistent PTY client) moves
/// all of them, the terminal websocket included, to the new endpoint at once.
struct Conn {
    http: reqwest::Client,
    base: String,
    auth: Option<String>,
}

impl Conn {
    fn new(base: &str, password: Option<&str>) -> Conn {
        // A remote https server gets the same certificate trust as provider requests.
        let builder = if base.starts_with("https:") { rally_util::http::client_builder() } else { reqwest::Client::builder() };
        let http = builder.build().unwrap_or_default();
        let auth = password.filter(|p| !p.is_empty()).map(|p| {
            format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("opencode:{p}")))
        });
        Conn { http, base: base.trim_end_matches('/').to_string(), auth }
    }
}

#[derive(Clone)]
pub struct Client {
    conn: Arc<RwLock<Conn>>,
    /// How many times this client has been moved to another server. Replacing the connection redirects
    /// every *new* request, but a request already in flight keeps reading from the server it was
    /// sent to — the event stream in particular stays attached to the old environment until its
    /// socket ends. The counter is how that long-lived stream notices the move; see
    /// [`Client::generation_rx`].
    generation: tokio::sync::watch::Sender<u64>,
    /// Default location directory (`x-opencode-directory` / `location[directory]`).
    pub directory: String,
}

impl Client {
    pub fn new(base: &str, password: Option<&str>, directory: &str) -> Client {
        Client {
            conn: Arc::new(RwLock::new(Conn::new(base, password))),
            generation: tokio::sync::watch::channel(0).0,
            directory: directory.to_string(),
        }
    }

    fn conn(&self) -> std::sync::RwLockReadGuard<'_, Conn> {
        self.conn.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Point this client and every clone of it at another server, and bump the [`Client::generation`]
    /// so an event stream opened against the previous server re-attaches instead of living on.
    pub fn set_endpoint(&self, endpoint: &Endpoint) {
        let next = Conn::new(&endpoint.url, endpoint.password.as_deref());
        {
            let mut conn = self.conn.write().unwrap_or_else(|e| e.into_inner());
            *conn = next;
        }
        // No lock is held here: waking the stream must not wait on the connection lock.
        self.generation.send_modify(|g| *g = g.wrapping_add(1));
    }

    /// How many times this client has been moved to another server (see [`Client::set_endpoint`]).
    ///
    /// A loop that resolved an endpoint once can compare this against the value it started with to
    /// tell "the server failed" from "the user switched environments under me".
    pub fn generation(&self) -> u64 {
        *self.generation.borrow()
    }

    /// Watch this client's endpoint generation.
    ///
    /// [`Client::set_endpoint`] replaces the shared connection under an event stream that is already
    /// open, and an established HTTP response keeps reading from the socket it was opened on. The
    /// stream therefore waits on this receiver as well, so a switch ends the current connection
    /// at once instead of after the idle watchdog — otherwise the TUI would show no live events
    /// (and apply the old environment's events to the new environment's store) until the socket
    /// happened to close.
    pub fn generation_rx(&self) -> tokio::sync::watch::Receiver<u64> {
        self.generation.subscribe()
    }

    /// Current server base URL (no trailing slash).
    pub fn base(&self) -> String {
        self.conn().base.clone()
    }

    pub fn http(&self) -> reqwest::Client {
        self.conn().http.clone()
    }

    pub fn auth_header(&self) -> Option<String> {
        self.conn().auth.clone()
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let conn = self.conn();
        let mut r = conn.http.request(method, format!("{}{}", conn.base, path));
        if let Some(a) = &conn.auth {
            r = r.header("authorization", a);
        }
        r
    }

    async fn send(&self, r: reqwest::RequestBuilder) -> anyhow::Result<reqwest::Response> {
        let resp = r.send().await?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let text = resp.text().await.unwrap_or_default();
        let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let tag = body.get("_tag").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let message = body
            .get("message")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| body.pointer("/data/message").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .unwrap_or_else(|| if text.is_empty() { format!("Request failed with status {}", status.as_u16()) } else { text.clone() });
        Err(ApiError { status: status.as_u16(), tag, message, body }.into())
    }

    async fn json<T: DeserializeOwned>(&self, r: reqwest::RequestBuilder) -> anyhow::Result<T> {
        let resp = self.send(r).await?;
        Ok(resp.json::<T>().await?)
    }

    async fn empty(&self, r: reqwest::RequestBuilder) -> anyhow::Result<()> {
        self.send(r).await?;
        Ok(())
    }

    fn loc(&self, r: reqwest::RequestBuilder, dir: Option<&str>) -> reqwest::RequestBuilder {
        r.query(&[("location[directory]", dir.unwrap_or(&self.directory))])
    }

    // ---- location ----------------------------------------------------------

    pub async fn location_get(&self, dir: Option<&str>) -> anyhow::Result<LocationInfo> {
        self.json(self.loc(self.request(Method::GET, "/api/location"), dir)).await
    }

    /// The server's own default location, without asking it about a directory from this machine.
    /// Used after switching environments, where the launch directory may not exist on the peer.
    pub async fn location_default(&self) -> anyhow::Result<LocationInfo> {
        self.json(self.request(Method::GET, "/api/location")).await
    }

    // ---- rally extras: chat-history import (`/api/rally/*`) -----------------

    /// The importable apps on the *server's* machine (`GET /api/rally/import/sources`).
    ///
    /// A peer running an older rally has no such route and answers `404`; the caller turns that into an upgrade
    /// notice (`import::too_old_message`), so it must not be reported as a generic failure.
    pub async fn rally_import_sources(&self) -> anyhow::Result<Vec<ImportSource>> {
        let body: ImportSources = self.json(self.request(Method::GET, "/api/rally/import/sources")).await?;
        Ok(body.sources)
    }

    /// Import `source` into the *server's* machine (`POST /api/rally/import`).
    pub async fn rally_import(&self, source: &str) -> anyhow::Result<ImportSummary> {
        self.json(self.request(Method::POST, "/api/rally/import").json(&json!({ "source": source }))).await
    }

    /// Recorded usage of the *server's* machine in `[from, to)` (`GET /api/rally/usage/records`).
    ///
    /// The dashboard draws a range, and only per-message rows know when they were spent: a session's own total is
    /// its whole lifetime. `from` is `None` for all time. A peer running an older rally answers `404`/`501`; the
    /// caller treats that as "no records" rather than an error, so the dashboard degrades instead of breaking.
    pub async fn usage_records(&self, from: Option<i64>, to: i64) -> anyhow::Result<Vec<UsageRecord>> {
        let mut r = self.request(Method::GET, "/api/rally/usage/records").query(&[("to", to.to_string())]);
        if let Some(from) = from {
            r = r.query(&[("from", from.to_string())]);
        }
        let body: UsageRecords = self.json(r).await?;
        Ok(body.records)
    }

    /// Read-only factory floor of the *server's* machine (`GET /api/rally/factory/snapshot`): task worktrees and
    /// live path claims, and nothing else. A peer running an older rally answers `404` (no route) or `501` (no
    /// factory reader registered): both arrive as a typed [`ApiError`] with `status` 404/501 and
    /// `tag = "ServiceUnavailable"`, and the *app* layer should treat them as an empty floor (with an "upgrade
    /// peer" notice) rather than a fatal error. The client deliberately does not swallow them so a caller can tell
    /// "older peer" from a genuine DB failure.
    pub async fn factory_snapshot(&self) -> anyhow::Result<FactorySnapshot> {
        self.json(self.request(Method::GET, "/api/rally/factory/snapshot")).await
    }

    pub async fn location_reload(&self) -> anyhow::Result<()> {
        self.empty(self.request(Method::POST, "/api/location/reload")).await
    }

    /// `experimental.migration.v1.status`.
    pub async fn migration_v1_status(&self) -> anyhow::Result<Value> {
        self.json(self.request(Method::GET, "/api/experimental/migration/v1")).await
    }

    pub async fn info(&self) -> anyhow::Result<Value> {
        self.json(self.request(Method::GET, "/api/info")).await
    }

    // ---- catalogs ----------------------------------------------------------

    async fn list<T: DeserializeOwned>(&self, path: &str, dir: Option<&str>) -> anyhow::Result<Vec<T>> {
        let env: LocationEnvelope<Vec<T>> = self.json(self.loc(self.request(Method::GET, path), dir)).await?;
        Ok(env.data)
    }

    /// `plugin.list`: the location's server plugins.
    pub async fn plugin_list(&self, dir: Option<&str>) -> anyhow::Result<Vec<Value>> {
        self.list("/api/plugin", dir).await
    }
    /// `plugin.check`: re-check package sources; the fresh inventory.
    pub async fn plugin_check(&self, dir: Option<&str>) -> anyhow::Result<Vec<Value>> {
        let env: LocationEnvelope<Vec<Value>> = self.json(self.loc(self.request(Method::POST, "/api/plugin/check"), dir).json(&serde_json::json!({}))).await?;
        Ok(env.data)
    }
    /// `plugin.update`: update package plugins by target.
    pub async fn plugin_update(&self, targets: &[String], dir: Option<&str>) -> anyhow::Result<()> {
        self.empty(self.loc(self.request(Method::POST, "/api/plugin/update"), dir).json(&serde_json::json!({ "targets": targets }))).await
    }

    pub async fn agents(&self, dir: Option<&str>) -> anyhow::Result<Vec<AgentInfo>> {
        self.list("/api/agent", dir).await
    }
    pub async fn models(&self, dir: Option<&str>) -> anyhow::Result<Vec<ModelInfo>> {
        self.list("/api/model", dir).await
    }
    pub async fn default_model(&self, dir: Option<&str>) -> anyhow::Result<Option<ModelInfo>> {
        let env: LocationEnvelope<Option<ModelInfo>> =
            self.json(self.loc(self.request(Method::GET, "/api/model/default"), dir)).await?;
        Ok(env.data)
    }
    pub async fn providers(&self, dir: Option<&str>) -> anyhow::Result<Vec<ProviderInfo>> {
        self.list("/api/provider", dir).await
    }
    pub async fn commands(&self, dir: Option<&str>) -> anyhow::Result<Vec<CommandInfo>> {
        self.list("/api/command", dir).await
    }
    pub async fn skills(&self, dir: Option<&str>) -> anyhow::Result<Vec<SkillInfo>> {
        self.list("/api/skill", dir).await
    }
    pub async fn mcp(&self, dir: Option<&str>) -> anyhow::Result<Vec<McpServer>> {
        self.list("/api/mcp", dir).await
    }
    pub async fn references(&self, dir: Option<&str>) -> anyhow::Result<Vec<ReferenceInfo>> {
        self.list("/api/reference", dir).await
    }
    pub async fn integrations(&self, dir: Option<&str>) -> anyhow::Result<Vec<Value>> {
        self.list("/api/integration", dir).await
    }
    /// `credential.list`: the saved accounts of every connected integration, used by `/usage`.
    pub async fn credentials(&self) -> anyhow::Result<Vec<Value>> {
        self.list("/api/credential", None).await
    }
    pub async fn permissions(&self, dir: Option<&str>) -> anyhow::Result<Vec<PermissionRequest>> {
        self.list("/api/permission/request", dir).await
    }
    pub async fn forms(&self, dir: Option<&str>) -> anyhow::Result<Vec<FormInfo>> {
        self.list("/api/form", dir).await
    }
    pub async fn vcs(&self, dir: Option<&str>) -> anyhow::Result<Value> {
        let env: LocationEnvelope<Value> = self.json(self.loc(self.request(Method::GET, "/api/vcs"), dir)).await?;
        Ok(env.data)
    }
    /// `experimental.usage.limits`: the OpenCode Console workspace limits, `None` when not signed in.
    pub async fn usage_limits(&self, dir: Option<&str>) -> anyhow::Result<Option<crate::util::usage_limits::Info>> {
        let env: LocationEnvelope<Option<crate::util::usage_limits::Info>> =
            self.json(self.loc(self.request(Method::GET, "/api/experimental/usage/limits"), dir)).await?;
        Ok(env.data)
    }
    /// `rpc.call`: a plugin RPC method; the reply's `output`.
    pub async fn rpc_call(&self, rpc: &str, method: &str, input: Value, dir: Option<&str>) -> anyhow::Result<Value> {
        let path = format!("/api/rpc/{}/{}", urlencode(rpc), urlencode(method));
        let mut r = self.request(Method::POST, &path);
        if let Some(d) = dir {
            r = r.query(&[("location[directory]", d)]);
        }
        let v: Value = self.json(r.json(&serde_json::json!({ "input": input }))).await?;
        Ok(v.get("output").cloned().unwrap_or(Value::Null))
    }

    /// `integration.oauth.connect`: start an OAuth attempt (`{attemptID, url, instructions, mode, time}`).
    pub async fn integration_oauth_connect(&self, integration: &str, method: &str, answer: Option<Value>, dir: Option<&str>) -> anyhow::Result<Value> {
        let path = format!("/api/integration/{}/connect/oauth", urlencode(integration));
        let mut body = serde_json::json!({ "methodID": method });
        if let Some(a) = answer {
            body["answer"] = a;
        }
        let env: LocationEnvelope<Value> = self.json(self.loc(self.request(Method::POST, &path), dir).json(&body)).await?;
        Ok(env.data)
    }
    /// `integration.oauth.status`: `{status: "pending" | "complete" | "failed" | "expired", ...}`.
    pub async fn integration_oauth_status(&self, integration: &str, attempt: &str, dir: Option<&str>) -> anyhow::Result<Value> {
        let path = format!("/api/integration/{}/connect/oauth/{}", urlencode(integration), urlencode(attempt));
        let env: LocationEnvelope<Value> = self.json(self.loc(self.request(Method::GET, &path), dir)).await?;
        Ok(env.data)
    }
    pub async fn integration_oauth_cancel(&self, integration: &str, attempt: &str, dir: Option<&str>) -> anyhow::Result<()> {
        let path = format!("/api/integration/{}/connect/oauth/{}", urlencode(integration), urlencode(attempt));
        self.empty(self.loc(self.request(Method::DELETE, &path), dir)).await
    }

    /// `integration.oauth.complete`: finish a `code` attempt with the pasted authorization code.
    pub async fn integration_oauth_complete(&self, integration: &str, attempt: &str, code: &str, dir: Option<&str>) -> anyhow::Result<()> {
        let path = format!("/api/integration/{}/connect/oauth/{}/complete", urlencode(integration), urlencode(attempt));
        self.empty(self.loc(self.request(Method::POST, &path), dir).json(&serde_json::json!({ "code": code }))).await
    }
    /// `integration.connect.key`: save an API key (with the method's form answer, if any).
    pub async fn integration_connect_key(&self, integration: &str, key: &str, answer: Option<Value>, dir: Option<&str>) -> anyhow::Result<()> {
        let path = format!("/api/integration/{}/connect/key", urlencode(integration));
        let mut body = serde_json::json!({ "key": key });
        if let Some(a) = answer {
            body["answer"] = a;
        }
        self.empty(self.loc(self.request(Method::POST, &path), dir).json(&body)).await
    }
    /// `integration.connect.external`: connect through an external credential source.
    pub async fn integration_connect_external(&self, integration: &str, method: &str, answer: Option<Value>, dir: Option<&str>) -> anyhow::Result<()> {
        let path = format!("/api/integration/{}/connect/external", urlencode(integration));
        let mut body = serde_json::json!({ "methodID": method });
        if let Some(a) = answer {
            body["answer"] = a;
        }
        self.empty(self.loc(self.request(Method::POST, &path), dir).json(&body)).await
    }
    /// `integration.command.connect`: run a login command (`{attemptID, time}`).
    pub async fn integration_command_connect(&self, integration: &str, method: &str, dir: Option<&str>) -> anyhow::Result<Value> {
        let path = format!("/api/integration/{}/connect/command", urlencode(integration));
        let env: LocationEnvelope<Value> = self.json(self.loc(self.request(Method::POST, &path), dir).json(&serde_json::json!({ "methodID": method }))).await?;
        Ok(env.data)
    }
    /// `integration.command.status`: `{status: "pending", message?} | {status: "complete"} | {status: "failed", message} | {status: "expired"}`.
    pub async fn integration_command_status(&self, integration: &str, attempt: &str, dir: Option<&str>) -> anyhow::Result<Value> {
        let path = format!("/api/integration/{}/connect/command/{}", urlencode(integration), urlencode(attempt));
        let env: LocationEnvelope<Value> = self.json(self.loc(self.request(Method::GET, &path), dir)).await?;
        Ok(env.data)
    }
    pub async fn integration_command_cancel(&self, integration: &str, attempt: &str, dir: Option<&str>) -> anyhow::Result<()> {
        let path = format!("/api/integration/{}/connect/command/{}", urlencode(integration), urlencode(attempt));
        self.empty(self.loc(self.request(Method::DELETE, &path), dir)).await
    }
    /// `credential.activate`: make a saved credential its integration's active connection.
    pub async fn credential_activate(&self, credential: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::POST, &format!("/api/credential/{}/activate", urlencode(credential)))).await
    }
    /// `credential.update`: rename a saved credential.
    pub async fn credential_update(&self, credential: &str, label: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::PATCH, &format!("/api/credential/{}", urlencode(credential))).json(&serde_json::json!({ "label": label }))).await
    }
    /// `credential.remove`.
    pub async fn credential_remove(&self, credential: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::DELETE, &format!("/api/credential/{}", urlencode(credential)))).await
    }

    pub async fn mcp_connect(&self, name: &str, connect: bool, dir: Option<&str>) -> anyhow::Result<()> {
        let action = if connect { "connect" } else { "disconnect" };
        let path = format!("/api/experimental/mcp/{}/{action}", urlencode(name));
        self.empty(self.loc(self.request(Method::POST, &path), dir)).await
    }

    // ---- filesystem --------------------------------------------------------

    pub async fn file_find(&self, query: &str, limit: u32, dir: Option<&str>) -> anyhow::Result<Vec<FsEntry>> {
        let r = self.loc(self.request(Method::GET, "/api/fs/find"), dir).query(&[("query", query), ("limit", &limit.to_string())]);
        let env: LocationEnvelope<Vec<FsEntry>> = self.json(r).await?;
        Ok(env.data)
    }

    pub async fn file_list(&self, path: Option<&str>, dir: Option<&str>) -> anyhow::Result<(String, Vec<FsEntry>)> {
        let mut r = self.loc(self.request(Method::GET, "/api/fs/list"), dir);
        if let Some(p) = path {
            r = r.query(&[("path", p)]);
        }
        let env: LocationEnvelope<Vec<FsEntry>> = self.json(r).await?;
        Ok((env.location.map(|l| l.directory).unwrap_or_default(), env.data))
    }

    // ---- sessions ----------------------------------------------------------

    pub async fn session_list(&self, query: &[(&str, String)]) -> anyhow::Result<Page<SessionInfo>> {
        self.json(self.request(Method::GET, "/api/session").query(query)).await
    }

    pub async fn session_get(&self, id: &str) -> anyhow::Result<SessionInfo> {
        let env: DataEnvelope<SessionInfo> = self.json(self.request(Method::GET, &format!("/api/session/{id}"))).await?;
        Ok(env.data)
    }

    /// `session.account`: move this session to another saved credential of its provider integration.
    pub async fn session_account(&self, id: &str, credential_id: &str) -> anyhow::Result<()> {
        self.post_value(&format!("/api/session/{id}/account"), serde_json::json!({ "credentialID": credential_id })).await?;
        Ok(())
    }

    pub async fn session_active(&self) -> anyhow::Result<Value> {
        let env: DataEnvelope<Value> = self.json(self.request(Method::GET, "/api/session/active")).await?;
        Ok(env.data)
    }

    pub async fn session_create(&self, body: Value) -> anyhow::Result<SessionInfo> {
        let env: DataEnvelope<SessionInfo> = self.json(self.request(Method::POST, "/api/session").json(&body)).await?;
        Ok(env.data)
    }

    pub async fn session_delete(&self, id: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::DELETE, &format!("/api/session/{id}"))).await
    }

    pub async fn session_update(&self, id: &str, body: Value) -> anyhow::Result<()> {
        self.empty(self.request(Method::PATCH, &format!("/api/session/{id}")).json(&body)).await
    }

    pub async fn session_fork(&self, id: &str, before: Option<&str>) -> anyhow::Result<SessionInfo> {
        let env: DataEnvelope<SessionInfo> = self
            .json(self.request(Method::POST, &format!("/api/session/{id}/fork")).json(&json!({ "before": before })))
            .await?;
        Ok(env.data)
    }

    pub async fn switch_agent(&self, id: &str, agent: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::POST, &format!("/api/session/{id}/agent")).json(&json!({ "agent": agent }))).await
    }

    pub async fn switch_model(&self, id: &str, model: &ModelRef) -> anyhow::Result<()> {
        self.empty(self.request(Method::POST, &format!("/api/session/{id}/model")).json(&json!({ "model": model }))).await
    }

    pub async fn session_move(&self, id: &str, directory: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::POST, &format!("/api/session/{id}/move")).json(&json!({ "directory": directory })))
            .await
    }

    pub async fn prompt(&self, id: &str, body: Value) -> anyhow::Result<InboxItem> {
        let env: DataEnvelope<InboxItem> =
            self.json(self.request(Method::POST, &format!("/api/session/{id}/prompt")).json(&body)).await?;
        Ok(env.data)
    }

    pub async fn command(&self, id: &str, body: Value) -> anyhow::Result<()> {
        self.empty(self.request(Method::POST, &format!("/api/session/{id}/command")).json(&body)).await
    }

    pub async fn synthetic(&self, id: &str, body: Value) -> anyhow::Result<()> {
        self.empty(self.request(Method::POST, &format!("/api/session/{id}/synthetic")).json(&body)).await
    }

    pub async fn shell(&self, id: &str, command: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::POST, &format!("/api/session/{id}/shell")).json(&json!({ "command": command })))
            .await
    }

    pub async fn compact(&self, id: &str, msg_id: &str) -> anyhow::Result<InboxItem> {
        let env: DataEnvelope<InboxItem> = self
            .json(self.request(Method::POST, &format!("/api/session/{id}/compact")).json(&json!({ "id": msg_id })))
            .await?;
        Ok(env.data)
    }

    pub async fn wait(&self, id: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::POST, &format!("/api/experimental/session/{id}/wait"))).await
    }

    pub async fn revert_stage(&self, id: &str, message_id: &str) -> anyhow::Result<Revert> {
        let env: DataEnvelope<Revert> = self
            .json(
                self.request(Method::POST, &format!("/api/session/{id}/revert/stage"))
                    .json(&json!({ "messageID": message_id })),
            )
            .await?;
        Ok(env.data)
    }

    pub async fn revert_clear(&self, id: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::DELETE, &format!("/api/session/{id}/revert"))).await
    }

    pub async fn revert_commit(&self, id: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::POST, &format!("/api/session/{id}/revert/commit"))).await
    }

    /// `inbox` with `media:` refs (`withMediaRefs`): the transcript store's read.
    pub async fn inbox_refs(&self, id: &str) -> anyhow::Result<Vec<InboxItem>> {
        let r = self.request(Method::GET, &format!("/api/session/{id}/inbox")).header(CAPABILITIES_HEADER, MEDIA_URI_CAPABILITY);
        let env: DataEnvelope<Vec<InboxItem>> = self.json(r).await?;
        Ok(env.data)
    }

    /// `experimental.media.get`: a stored media blob's bytes.
    pub async fn media_get(&self, hash: &str) -> anyhow::Result<Vec<u8>> {
        let resp = self.send(self.request(Method::GET, &format!("/api/experimental/media/{hash}"))).await?;
        Ok(resp.bytes().await?.to_vec())
    }

    pub async fn inbox(&self, id: &str) -> anyhow::Result<Vec<InboxItem>> {
        let env: DataEnvelope<Vec<InboxItem>> = self.json(self.request(Method::GET, &format!("/api/session/{id}/inbox"))).await?;
        Ok(env.data)
    }

    pub async fn inbox_cancel(&self, id: &str, inbox: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::DELETE, &format!("/api/session/{id}/inbox/{inbox}"))).await
    }

    pub async fn inbox_update(&self, id: &str, inbox: &str, delivery: &str) -> anyhow::Result<()> {
        self.empty(
            self.request(Method::PATCH, &format!("/api/session/{id}/inbox/{inbox}")).json(&json!({ "delivery": delivery })),
        )
        .await
    }

    pub async fn generate(&self, id: &str, prompt: &str) -> anyhow::Result<String> {
        let env: DataEnvelope<Value> = self
            .json(self.request(Method::POST, &format!("/api/session/{id}/generate")).json(&json!({ "prompt": prompt })))
            .await?;
        Ok(env.data.get("text").and_then(|t| t.as_str()).unwrap_or_default().to_string())
    }

    pub async fn interrupt(&self, id: &str, resume: bool) -> anyhow::Result<bool> {
        let v: Value = self
            .json(
                self.request(Method::POST, &format!("/api/session/{id}/interrupt"))
                    .query(&[("resume", if resume { "true" } else { "false" })]),
            )
            .await?;
        Ok(v.get("interrupted").and_then(|v| v.as_bool()).unwrap_or(false))
    }

    pub async fn background(&self, id: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::POST, &format!("/api/session/{id}/background"))).await
    }

    pub async fn message_get(&self, id: &str, message: &str) -> anyhow::Result<Value> {
        let env: DataEnvelope<Value> =
            self.json(self.request(Method::GET, &format!("/api/session/{id}/message/{message}"))).await?;
        Ok(env.data)
    }

    /// `message_get` with `media:` refs (`withMediaRefs`): the transcript store's read.
    pub async fn message_get_refs(&self, id: &str, message: &str) -> anyhow::Result<Value> {
        let r = self
            .request(Method::GET, &format!("/api/session/{id}/message/{message}"))
            .header(CAPABILITIES_HEADER, MEDIA_URI_CAPABILITY);
        let env: DataEnvelope<Value> = self.json(r).await?;
        Ok(env.data)
    }

    /// `messages` with `media:` refs (`withMediaRefs`): the transcript store's read. Only the transcript store
    /// opts in; mini mode and other readers keep inline bytes.
    pub async fn messages_refs(&self, id: &str, limit: u32, cursor: Option<&str>) -> anyhow::Result<Page<Value>> {
        self.messages_with(id, limit, cursor, true).await
    }

    pub async fn messages(&self, id: &str, limit: u32, cursor: Option<&str>) -> anyhow::Result<Page<Value>> {
        self.messages_with(id, limit, cursor, false).await
    }

    async fn messages_with(&self, id: &str, limit: u32, cursor: Option<&str>, refs: bool) -> anyhow::Result<Page<Value>> {
        let mut r = self.request(Method::GET, &format!("/api/session/{id}/message")).query(&[("limit", limit.to_string())]);
        if refs {
            r = r.header(CAPABILITIES_HEADER, MEDIA_URI_CAPABILITY);
        }
        r = match cursor {
            Some(c) => r.query(&[("cursor", c)]),
            None => r.query(&[("order", "desc")]),
        };
        self.json(r).await
    }

    pub async fn session_permissions(&self, id: &str) -> anyhow::Result<Vec<PermissionRequest>> {
        let env: DataEnvelope<Vec<PermissionRequest>> =
            self.json(self.request(Method::GET, &format!("/api/session/{id}/permission"))).await?;
        Ok(env.data)
    }

    pub async fn permission_reply(&self, session: &str, request: &str, decision: &str, message: Option<&str>) -> anyhow::Result<()> {
        let body = match message {
            Some(m) => json!({ "decision": decision, "message": m }),
            None => json!({ "decision": decision }),
        };
        self.empty(self.request(Method::POST, &format!("/api/session/{session}/permission/{request}/reply")).json(&body))
            .await
    }

    pub async fn session_forms(&self, id: &str) -> anyhow::Result<Vec<FormInfo>> {
        let env: DataEnvelope<Vec<FormInfo>> = self.json(self.request(Method::GET, &format!("/api/session/{id}/form"))).await?;
        Ok(env.data)
    }

    pub async fn form_reply(&self, session: &str, form: &str, answer: Value, dir: Option<&str>) -> anyhow::Result<()> {
        let mut r = self.request(Method::POST, &format!("/api/session/{session}/form/{form}/reply")).json(&json!({ "answer": answer }));
        if session == "global"
            && let Some(d) = dir
        {
            r = r.header("x-opencode-directory", urlencode(d));
        }
        self.empty(r).await
    }

    pub async fn form_cancel(&self, session: &str, form: &str, dir: Option<&str>) -> anyhow::Result<()> {
        let mut r = self.request(Method::DELETE, &format!("/api/session/{session}/form/{form}"));
        if session == "global"
            && let Some(d) = dir
        {
            r = r.header("x-opencode-directory", urlencode(d));
        }
        self.empty(r).await
    }

    pub async fn environment(&self, id: &str, variables: Value) -> anyhow::Result<()> {
        self.empty(self.request(Method::PUT, &format!("/api/session/{id}/environment")).json(&json!({ "variables": variables })))
            .await
    }

    pub async fn view(&self, id: &str, idle: i64) -> anyhow::Result<()> {
        self.empty(self.request(Method::POST, &format!("/api/session/{id}/view")).json(&json!({ "idle": idle }))).await
    }

    pub async fn export(&self, id: &str, sanitize: bool) -> anyhow::Result<Value> {
        let env: DataEnvelope<Value> = self
            .json(
                self.request(Method::GET, &format!("/api/experimental/session/{id}/export"))
                    .query(&[("sanitize", if sanitize { "true" } else { "false" })]),
            )
            .await?;
        Ok(env.data)
    }

    pub async fn shell_output(&self, shell: &str, cursor: i64, dir: Option<&str>) -> anyhow::Result<ShellOutput> {
        let r = self
            .loc(self.request(Method::GET, &format!("/api/shell/{shell}/output")), dir)
            .query(&[("cursor", cursor.to_string()), ("limit", (1024 * 1024).to_string())]);
        let env: LocationEnvelope<ShellOutput> = self.json(r).await?;
        Ok(env.data)
    }

    pub async fn shell_list(&self, dir: Option<&str>) -> anyhow::Result<Vec<ShellInfo>> {
        self.list("/api/shell", dir).await
    }

    pub async fn shell_remove(&self, shell: &str, dir: Option<&str>) -> anyhow::Result<()> {
        self.empty(self.loc(self.request(Method::DELETE, &format!("/api/shell/{shell}")), dir)).await
    }

    pub async fn vcs_base(&self, dir: Option<&str>) -> anyhow::Result<Option<Value>> {
        let env: LocationEnvelope<Option<Value>> = self.json(self.loc(self.request(Method::GET, "/api/vcs/base"), dir)).await?;
        Ok(env.data)
    }

    pub async fn vcs_diff(&self, mode: &str, base: Option<&str>, context: u32, dir: Option<&str>) -> anyhow::Result<Vec<FileDiff>> {
        let mut r = self.loc(self.request(Method::GET, "/api/vcs/diff"), dir).query(&[("mode", mode), ("context", &context.to_string())]);
        if let Some(b) = base {
            r = r.query(&[("base", b)]);
        }
        let env: LocationEnvelope<Vec<FileDiff>> = self.json(r).await?;
        Ok(env.data)
    }

    pub async fn vcs_branches(&self, search: &str, limit: u32, dir: Option<&str>) -> anyhow::Result<Vec<String>> {
        let r = self.loc(self.request(Method::GET, "/api/vcs/branch"), dir).query(&[("search", search), ("limit", &limit.to_string())]);
        let env: LocationEnvelope<Vec<String>> = self.json(r).await?;
        Ok(env.data)
    }

    pub async fn session_diff(&self, id: &str, context: u32) -> anyhow::Result<Vec<FileDiff>> {
        let env: DataEnvelope<Vec<FileDiff>> = self
            .json(self.request(Method::GET, &format!("/api/session/{id}/diff")).query(&[("context", context.to_string())]))
            .await?;
        Ok(env.data)
    }

    pub async fn session_stats(&self, from: i64, timezone: &str) -> anyhow::Result<Value> {
        let env: DataEnvelope<Value> = self
            .json(self.request(Method::GET, "/api/experimental/session/stats").query(&[("from", from.to_string()), ("timezone", timezone.to_string()), ("tools", "none".to_string())]))
            .await?;
        Ok(env.data)
    }

    pub async fn worktrees(&self, project: &str) -> anyhow::Result<Vec<Value>> {
        self.json(self.request(Method::GET, "/api/worktree").query(&[("projectID", project)])).await
    }

    pub async fn worktree_create(&self, project: &str, name: Option<&str>) -> anyhow::Result<Value> {
        let mut body = json!({ "projectID": project });
        if let Some(n) = name {
            body["name"] = json!(n);
        }
        self.json(self.request(Method::POST, "/api/worktree").json(&body)).await
    }

    pub async fn worktree_remove(&self, project: &str, directory: &str, force: bool) -> anyhow::Result<()> {
        self.empty(self.request(Method::DELETE, "/api/worktree").json(&json!({ "projectID": project, "directory": directory, "force": force }))).await
    }

    pub async fn worktree_refresh(&self, project: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::POST, "/api/worktree/refresh").json(&json!({ "projectID": project }))).await
    }

    pub async fn projects(&self) -> anyhow::Result<Vec<Value>> {
        let v: Value = self.json(self.request(Method::GET, "/api/project")).await?;
        Ok(match v {
            Value::Array(a) => a,
            other => other.get("data").and_then(|d| d.as_array()).cloned().unwrap_or_default(),
        })
    }

    pub async fn pair(&self) -> anyhow::Result<Value> {
        self.json(self.request(Method::POST, "/api/pair")).await
    }

    pub async fn pty_create(&self, body: Value, dir: Option<&str>) -> anyhow::Result<Value> {
        let env: LocationEnvelope<Value> = self.json(self.loc(self.request(Method::POST, "/api/pty"), dir).json(&body)).await?;
        Ok(env.data)
    }

    pub async fn pty_update(&self, id: &str, body: Value, dir: Option<&str>) -> anyhow::Result<()> {
        self.send(self.loc(self.request(Method::PUT, &format!("/api/pty/{id}")), dir).json(&body)).await?;
        Ok(())
    }

    pub async fn pty_remove(&self, id: &str, dir: Option<&str>) -> anyhow::Result<()> {
        self.empty(self.loc(self.request(Method::DELETE, &format!("/api/pty/{id}")), dir)).await
    }

    pub async fn pty_ticket(&self, id: &str, dir: Option<&str>) -> anyhow::Result<String> {
        let env: LocationEnvelope<Value> = self.json(self.loc(self.request(Method::POST, &format!("/api/pty/{id}/connect-token")), dir)).await?;
        Ok(env.data.get("ticket").and_then(|t| t.as_str()).unwrap_or_default().to_string())
    }

    pub async fn terminals(&self, session: &str) -> anyhow::Result<Vec<Value>> {
        let env: DataEnvelope<Vec<Value>> = self.json(self.request(Method::GET, &format!("/api/experimental/session/{session}/terminal"))).await?;
        Ok(env.data)
    }

    pub async fn terminal_create(&self, session: &str, cwd: Option<&str>) -> anyhow::Result<Value> {
        let mut body = json!({ "args": [], "title": "Terminal", "env": {} });
        if let Some(c) = cwd {
            body["cwd"] = json!(c);
        }
        let env: DataEnvelope<Value> = self.json(self.request(Method::POST, &format!("/api/experimental/session/{session}/terminal")).json(&body)).await?;
        Ok(env.data)
    }

    pub async fn terminal_remove(&self, pty: &str) -> anyhow::Result<()> {
        self.empty(self.request(Method::DELETE, &format!("/api/experimental/persistent-pty/{pty}"))).await
    }

    pub async fn terminal_snapshot(&self, pty: &str) -> anyhow::Result<Value> {
        let env: DataEnvelope<Value> = self.json(self.request(Method::GET, &format!("/api/experimental/persistent-pty/{pty}/snapshot"))).await?;
        Ok(env.data)
    }

    pub async fn terminal_ticket(&self, pty: &str) -> anyhow::Result<String> {
        let v: Value = self
            .json(self.request(Method::POST, &format!("/api/experimental/persistent-pty/{pty}/connect-token")).header("x-opencode-ticket", "1"))
            .await?;
        let data = v.get("data").cloned().unwrap_or(v);
        Ok(data.get("ticket").and_then(|t| t.as_str()).unwrap_or_default().to_string())
    }

    /// WebSocket URL for a persistent PTY attachment.
    pub fn terminal_url(&self, pty: &str, ticket: &str, cursor: i64, attachment: &str) -> String {
        let base = self.base().replacen("https://", "wss://", 1).replacen("http://", "ws://", 1);
        format!(
            "{base}/api/experimental/persistent-pty/{}/connect?ticket={}&cursor={cursor}&attachment_id={}&takeover=true&input_protocol=1",
            urlencode(pty),
            urlencode(ticket),
            urlencode(attachment)
        )
    }

    /// Open the raw SSE response for `GET /api/event`.
    /// Untyped GET returning the JSON body (mini mode consumes raw payloads).
    pub async fn get_value(&self, path: &str, query: &[(&str, String)]) -> anyhow::Result<Value> {
        self.json(self.request(Method::GET, path).query(query)).await
    }

    /// Untyped POST of `body` returning the JSON body (`null` for an empty response).
    pub async fn post_value(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        let resp = self.send(self.request(Method::POST, path).json(&body)).await?;
        let text = resp.text().await?;
        Ok(if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text)? })
    }

    pub async fn event_stream(&self) -> anyhow::Result<reqwest::Response> {
        let r = self.request(Method::GET, "/api/event").header("accept", "text/event-stream");
        self.send(r).await
    }
}

pub fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `errorMessage(err)`: the human message of an error.
/// `isSessionNotFoundError`: the session ID of a `SessionNotFoundError` answer.
pub fn session_not_found(e: &anyhow::Error) -> Option<String> {
    let api = e.downcast_ref::<ApiError>()?;
    (api.tag == "SessionNotFoundError").then(|| api.body.get("sessionID").and_then(|s| s.as_str()).unwrap_or("").to_string()).filter(|s| !s.is_empty())
}

pub fn error_message(e: &anyhow::Error) -> String {
    if let Some(api) = e.downcast_ref::<ApiError>() {
        return api.message.clone();
    }
    e.to_string()
}
