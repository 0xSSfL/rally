//! `automation.*`, `generate.video.*` and `blob.get` in the `server.experimental` group.
//!
//! Automations (`server/src/handlers/automation.ts`) are on by default (`features.automations`;
//! legacy `experimental.automations` still read) unless the automation's directory opts out; an
//! automation whose folder is gone stays manageable, so it can be inspected and deleted.
//! This module also gives the automation service its prompt path (the session API) and starts its loop. Video
//! generation (`handlers/generate.ts`) is unfinished and not ported: it answers `403` saying so,
//! and `features.video_generate` (opt-in only) currently changes nothing.
//! Blobs (`handlers/blob.ts`, `core/src/blob-store.ts`) are files under `<data>/blobs/`, served without a flag; the
//! server deletes video blobs older than a week at startup and hourly.

use std::collections::HashSet;
use std::sync::{Arc, Weak};

use futures::future::BoxFuture;
use rally_core::automation::{AutomationError, CreateInput, ListInput};
use rally_server::generated as api;
use rally_server::{ApiError, BlobFile};
use rusqlite::OptionalExtension;
use serde_json::{Map, Value};

use crate::engine::Engine;
use crate::util::{defect, from_json};

/// `Automation.DisabledError`'s message.
pub const AUTOMATIONS_DISABLED: &str = rally_core::automation::DISABLED;
/// What `generate.video.*` answers: unfinished, not a switch the owner can flip on.
pub const VIDEO_DISABLED: &str = "Video generation is not finished yet: it is not implemented in Rally, so features.video_generate currently changes nothing";
/// `BlobStore.DIRECTORY`, under the data folder.
pub const BLOB_DIRECTORY: &str = "blobs";
/// `BlobStore.RETENTION`: blobs are deleted 7 days after they're written.
pub const BLOB_RETENTION: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// `BlobStore.layer`'s cleanup, which belongs to the server: at startup and hourly, video blobs (`video_*`, and their
/// leftover `.part` files) older than the retention are deleted from `<data>/blobs/`.
pub(crate) fn start_blob_cleanup(engine: &std::sync::Arc<Engine>) {
    let directory = engine.app.global.data.join(BLOB_DIRECTORY);
    tokio::spawn(async move {
        loop {
            cleanup_blobs(&directory).await;
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });
}

/// One pass of the blob cleanup.
pub async fn cleanup_blobs(directory: &std::path::Path) {
    let mut files = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(directory).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.file_name().to_string_lossy().starts_with("video_") {
                files.push(entry.path());
            }
        }
    }
    rally_git::file_retention::cleanup(files, BLOB_RETENTION).await;
}


/// `sessions.prompt` for an automation run: the session API's prompt (plugin activation, the `session.prompt` hook,
/// admission and the wake), delivered as a steer.
struct EnginePrompter(Weak<Engine>);

impl rally_core::automation::Prompter for EnginePrompter {
    fn prompt(&self, session_id: String, id: String, text: String, metadata: Map<String, Value>) -> BoxFuture<'static, Result<(), AutomationError>> {
        let engine = self.0.upgrade();
        Box::pin(async move {
            let other = |e: String| AutomationError::Other(e);
            let engine = engine.ok_or_else(|| other("The server is shutting down".into()))?;
            let session = engine.session(&session_id).map_err(|e| other(e.to_string()))?;
            // A new admission needs the session's location (`instances.provide(session)`); one already admitted or
            // delivered is reconciled without it.
            let known = engine
                .app
                .db
                .with(|c| {
                    c.query_row("SELECT 1 FROM session_inbox WHERE id = ?1 UNION ALL SELECT 1 FROM session_message WHERE id = ?1", [&id], |_| Ok(()))
                        .optional()
                })
                .ok()
                .flatten()
                .is_some();
            if !known && !std::path::Path::new(&session.location.directory).is_dir() {
                return Err(AutomationError::DirectoryNotFound(session.location.directory));
            }
            let body = api::SessionPromptBody {
                id: Some(id),
                text,
                files: None,
                agents: None,
                skills: None,
                metadata: Some(from_json(Value::Object(metadata)).map_err(|e| other(e.to_string()))?),
                delivery: Some(from_json(Value::String("steer".into())).map_err(|e| other(e.to_string()))?),
                resume: None,
            };
            engine.prompt(&session_id, body).await.map(|_| ()).map_err(|e| other(e.to_string()))
        })
    }

    fn wake(&self, session_id: &str) {
        if let Some(engine) = self.0.upgrade() {
            engine.wake(session_id, rally_core::inbox::Scope::Input);
        }
    }
}

/// Connects the automation service to this server, and runs its loop in the background (the lease makes one
/// process per database run them).
pub fn start(engine: &Arc<Engine>) {
    connect(engine);
    tokio::spawn(engine.automations.clone().run());
}

/// Routes the automation service's prompts through this server's session API (without starting the loop).
pub fn connect(engine: &Arc<Engine>) {
    engine.automations.set_prompter(Arc::new(EnginePrompter(Arc::downgrade(engine))));
}

fn disabled() -> ApiError {
    ApiError::forbidden(AUTOMATIONS_DISABLED)
}

fn invalid(message: String) -> ApiError {
    ApiError::invalid_request(message).with_kind("automation")
}

fn info(value: Value) -> Result<api::AutomationInfo, ApiError> {
    from_json(value)
}

impl Engine {
    /// Reading the flag boots the directory's location (`locations.get`), announcing it like any first use.
    async fn automation_boot(&self, directory: &str) {
        if rally_core::automation::is_absolute(directory) && std::path::Path::new(directory).is_dir() {
            let _ = self.locations.get(directory).await;
        }
    }

    /// `enabled(directory)`: an automation whose folder is gone stays manageable.
    async fn automation_enabled(&self, directory: &str) -> bool {
        self.automation_boot(directory).await;
        self.automations.enabled(directory).await.unwrap_or(true)
    }

    /// `allowed(directory)`
    async fn automation_allowed(&self, directory: &str) -> Result<(), ApiError> {
        if self.automation_enabled(directory).await { Ok(()) } else { Err(disabled()) }
    }

    /// `find(id)`: a stored automation, where the flag allows it.
    async fn automation_info(&self, id: &str) -> Result<Value, ApiError> {
        let info = self.automations.get(id).map_err(|_| ApiError::automation_not_found(id))?;
        self.automation_allowed(info["directory"].as_str().unwrap_or_default()).await?;
        Ok(info)
    }

    /// `create`: stateless HTTP callers have no guaranteed UI listener to answer an interactive ask, so asks are
    /// settled unattended.
    pub async fn automation_create(&self, payload: &api::AutomationCreatePayload) -> Result<api::AutomationInfo, ApiError> {
        let input = CreateInput::from_value(&serde_json::to_value(payload).map_err(defect)?);
        let directory = match (&input.session_id, &input.directory) {
            (Some(id), _) => self.session(id).ok().map(|s| s.location.directory),
            (None, Some(directory)) => Some(directory.clone()),
            (None, None) => Some(self.app.global.home.display().to_string()),
        };
        if let Some(directory) = directory {
            self.automation_boot(&directory).await;
        }
        match rally_core::permission::unattended(Vec::new(), self.automations.create(input, None)).await {
            Ok(value) => info(value),
            Err(AutomationError::Invalid(message)) => Err(invalid(message)),
            Err(AutomationError::Disabled) => Err(disabled()),
            Err(AutomationError::Blocked(message)) | Err(AutomationError::Corrected(message)) => Err(ApiError::forbidden(message)),
            Err(AutomationError::SessionNotFound(id)) => Err(ApiError::session_not_found(&id)),
            Err(other) => Err(defect(other.message())),
        }
    }

    /// `list`: a session filter needs the session (404) and the flag where it lives; a directory filter must be
    /// absolute (400) and needs the flag there. Each automation shows only where the flag allows it, like `get`.
    pub async fn automation_list(&self, req: &api::ExperimentalAutomationListRequest) -> Result<Vec<api::AutomationInfo>, ApiError> {
        if let Some(id) = &req.session_id {
            let session = self.session(id)?;
            self.automation_allowed(&session.location.directory).await?;
        }
        let directory = req.directory.as_deref();
        if let Some(directory) = directory {
            if !rally_core::automation::is_absolute(directory) {
                return Err(invalid(format!("Directory must be an absolute path: {directory}")));
            }
            self.automation_allowed(directory).await?;
        }
        // Reading ownership must not record a project for a folder that was only asked about.
        let project_id = match directory {
            Some(directory) => Some(rally_core::project::resolve(std::path::Path::new(directory)).await.id),
            None => None,
        };
        let rows = self.automations.list(&ListInput { session_id: req.session_id.clone(), project_id: None });
        // A deleted folder may no longer resolve to its project, so also match automations that ran there.
        let matching: Vec<Value> = rows
            .into_iter()
            .filter(|row| {
                directory.is_none()
                    || row["projectID"].as_str() == project_id.as_deref()
                    || row["directory"].as_str() == directory
            })
            .collect();
        let mut visible = HashSet::new();
        for dir in matching.iter().filter_map(|row| row["directory"].as_str()).collect::<HashSet<_>>() {
            if self.automation_enabled(dir).await {
                visible.insert(dir.to_string());
            }
        }
        matching.into_iter().filter(|row| row["directory"].as_str().is_some_and(|d| visible.contains(d))).map(info).collect()
    }

    pub async fn automation_get(&self, id: &str) -> Result<api::AutomationInfo, ApiError> {
        info(self.automation_info(id).await?)
    }

    pub async fn automation_pause(&self, id: &str) -> Result<api::AutomationInfo, ApiError> {
        self.automation_info(id).await?;
        info(self.automations.pause(id).map_err(|_| ApiError::automation_not_found(id))?)
    }

    pub async fn automation_resume(&self, id: &str) -> Result<api::AutomationInfo, ApiError> {
        self.automation_info(id).await?;
        info(self.automations.resume(id).map_err(|_| ApiError::automation_not_found(id))?)
    }

    pub async fn automation_delete(&self, id: &str) -> Result<(), ApiError> {
        self.automation_info(id).await?;
        self.automations.remove(id).map_err(|e| self.scheduler_error(e))
    }

    fn scheduler_error(&self, error: AutomationError) -> ApiError {
        match error {
            AutomationError::Invalid(message) => invalid(message),
            AutomationError::Disabled => disabled(),
            AutomationError::Blocked(message) | AutomationError::Corrected(message) => ApiError::forbidden(message),
            AutomationError::SessionNotFound(id) => ApiError::session_not_found(&id),
            AutomationError::NotFound(id) => ApiError::automation_not_found(&id),
            AutomationError::Declined => ApiError::forbidden("The permission request was declined"),
            AutomationError::DirectoryNotFound(directory) => invalid(format!("Directory does not exist: {directory}")),
            other => defect(other.message()),
        }
    }

    /// Scheduler GUI list: all automations (even in disabled/missing directories, so they stay
    /// manageable) plus each directory's flag state for an honest disabled banner.
    pub async fn scheduler_list(&self) -> Result<rally_server::SchedulerList, ApiError> {
        let rows = self.automations.rows(&ListInput::default());
        let mut directories = Vec::new();
        for dir in rows.iter().map(|r| r.directory.clone()).collect::<HashSet<_>>() {
            let exists = std::path::Path::new(&dir).is_dir();
            let enabled = exists && self.automation_enabled(&dir).await;
            directories.push(rally_server::SchedulerDirectory { directory: dir, enabled, exists });
        }
        directories.sort_by(|a, b| a.directory.cmp(&b.directory));
        Ok(rally_server::SchedulerList {
            automations: rows.iter().map(|r| r.info()).collect(),
            directories,
        })
    }

    /// Scheduler create: unlike stateless HTTP automation create, permission asks are NOT
    /// settled unattended — shell/code approval surfaces in the owner session GUI.
    pub async fn scheduler_create(&self, body: Value) -> Result<Value, ApiError> {
        validate_scheduler_body(&body)?;
        let input = CreateInput::from_value(&body);
        if input.name.trim().is_empty() { return Err(invalid("A name is required".into())); }
        let directory = match (&input.session_id, &input.directory) {
            (Some(id), _) => self.session(id).ok().map(|s| s.location.directory),
            (None, Some(directory)) => Some(directory.clone()),
            (None, None) => Some(self.app.global.home.display().to_string()),
        };
        if let Some(directory) = directory { self.automation_boot(&directory).await; }
        self.automations.create(input, None).await.map_err(|e| self.scheduler_error(e))
    }

    pub async fn scheduler_update(&self, id: &str, body: Value) -> Result<Value, ApiError> {
        validate_scheduler_body(&body)?;
        let input = CreateInput::from_value(&body);
        self.automations.update(id, input).await.map_err(|e| self.scheduler_error(e))
    }

    pub async fn scheduler_pause(&self, id: &str) -> Result<Value, ApiError> {
        self.automations.pause(id).map_err(|e| self.scheduler_error(e))
    }

    pub async fn scheduler_resume(&self, id: &str) -> Result<Value, ApiError> {
        self.automations.resume(id).map_err(|e| self.scheduler_error(e))
    }

    pub async fn scheduler_run(&self, id: &str) -> Result<Value, ApiError> {
        self.automations.run_now(id).await.map_err(|e| self.scheduler_error(e))
    }

    pub async fn scheduler_history(&self, id: &str) -> Result<Vec<Value>, ApiError> {
        self.automations.history(id).map_err(|e| self.scheduler_error(e))
    }

    pub async fn scheduler_delete(&self, id: &str) -> Result<(), ApiError> {
        self.automations.remove(id).map_err(|e| self.scheduler_error(e))
    }

    /// `BlobStore.read`: the file named by the ID, its size, and the type read from its first 64 bytes.
    pub async fn blob_read(&self, id: &str) -> Result<BlobFile, ApiError> {
        let path = self.app.global.data.join(BLOB_DIRECTORY).join(id);
        let missing = || ApiError::blob_not_found(id);
        let meta = tokio::fs::metadata(&path).await.map_err(|_| missing())?;
        if !meta.is_file() {
            return Err(missing());
        }
        let head = {
            use tokio::io::AsyncReadExt;
            let mut file = tokio::fs::File::open(&path).await.map_err(|_| missing())?;
            let mut buf = Vec::with_capacity(64);
            (&mut file).take(64).read_to_end(&mut buf).await.map_err(|_| missing())?;
            buf
        };
        let mime = rally_ai::media::detect_media_type(&head).unwrap_or("application/octet-stream").to_string();
        Ok(BlobFile { path, mime, bytes: meta.len() })
    }
}

/// Strict shape check for scheduler create/update: `CreateInput::from_value` silently defaults
/// wrong-typed fields (e.g. `expires: 123` would clear expiry), so reject them as 400 here.
fn validate_scheduler_body(body: &Value) -> Result<(), ApiError> {
    let bad = |field: &str| invalid(format!("Invalid scheduler field: {field}"));
    let obj = body.as_object().ok_or_else(|| bad("body"))?;
    if !obj.get("name").is_some_and(Value::is_string) { return Err(bad("name")); }
    for field in ["sessionID", "directory", "expires"] {
        if let Some(value) = obj.get(field) {
            if !value.is_null() && !value.is_string() { return Err(bad(field)); }
        }
    }
    let trigger = obj.get("trigger").and_then(Value::as_object).ok_or_else(|| bad("trigger"))?;
    match trigger.get("type").and_then(Value::as_str) {
        Some("at") if trigger.get("at").is_some_and(Value::is_string) => {}
        Some("every") if trigger.get("every").is_some_and(Value::is_string) => {}
        Some("cron") if trigger.get("cron").is_some_and(Value::is_string) => {}
        Some("event") => return Err(invalid("Event automations are created from a session tool call".into())),
        _ => return Err(bad("trigger")),
    }
    if let Some(tz) = trigger.get("tz") {
        if !tz.is_null() && !tz.is_string() { return Err(bad("trigger.tz")); }
    }
    let action = obj.get("action").and_then(Value::as_object).ok_or_else(|| bad("action"))?;
    match action.get("type").and_then(Value::as_str) {
        Some("prompt") => {
            if !action.get("prompt").is_some_and(|p| p.as_str().is_some_and(|t| !t.trim().is_empty())) {
                return Err(bad("action.prompt"));
            }
            if let Some(to) = action.get("to").filter(|to| !to.is_null()) {
                let to = to.as_object().ok_or_else(|| bad("action.to"))?;
                for field in ["session", "subagent"] {
                    if let Some(value) = to.get(field) {
                        if !value.is_string() { return Err(bad("action.to")); }
                    }
                }
                if !to.contains_key("session") && !to.contains_key("subagent") {
                    return Err(bad("action.to"));
                }
            }
        }
        Some("shell") if action.get("command").is_some_and(|c| c.as_str().is_some_and(|t| !t.trim().is_empty())) => {}
        Some("code") if action.get("code").is_some_and(|c| c.as_str().is_some_and(|t| !t.trim().is_empty())) => {}
        _ => return Err(bad("action")),
    }
    Ok(())
}
