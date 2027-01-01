//! `/api/rally/import/*`: the chat-history import, served on the machine that holds the database.
//!
//! The TUI's `/import-app` picker calls these endpoints on whichever server it is connected to, so the import always
//! reads the *connected* machine's other-app history (`~/.local/share/opencode/opencode.db`, `~/.codex`,
//! `~/.claude`) and writes the *connected* machine's rally database. `rally session import-app` stays a local CLI
//! command and calls the same [`rally_core::import`] functions directly.
//!
//! Everything here is a thin mapping: [`rally_core::import::detect_sources`] →
//! [`rally_server::ImportSource`], [`rally_core::import::import`] → [`rally_server::ImportSummary`].

use std::path::PathBuf;

use async_trait::async_trait;

use crate::engine::Engine;

/// The import, implemented for [`Engine`].
///
/// `import_run` walks a foreign database and copies thousands of rows, so the core work runs on a blocking thread;
/// nothing here holds the async runtime's workers while it does.
#[async_trait]
impl rally_server::RallyApi for Engine {
    async fn import_sources(&self) -> Result<Vec<rally_server::ImportSource>, String> {
        // Detection opens a database header and walks the other app's session files: keep it off the runtime too.
        tokio::task::spawn_blocking(rally_core::import::detect_sources)
            .await
            .map(|sources| sources.iter().map(source).collect())
            .map_err(|e| format!("Could not look for chat history: {e}"))
    }

    async fn import_run(&self, source: &str) -> Result<rally_server::ImportSummary, String> {
        let dest = dest();
        let id = source.to_string();
        tokio::task::spawn_blocking(move || rally_core::import::import(&id, &dest))
            .await
            .map_err(|e| format!("Could not import chats: {e}"))?
            .map(|outcome| summary(&outcome))
            .map_err(|e| e.to_string())
    }

    async fn scheduler_list(&self) -> Result<rally_server::SchedulerList, rally_server::ApiError> { self.scheduler_list().await }
    async fn scheduler_create(&self, body: serde_json::Value) -> Result<serde_json::Value, rally_server::ApiError> { self.scheduler_create(body).await }
    async fn scheduler_update(&self, id: &str, body: serde_json::Value) -> Result<serde_json::Value, rally_server::ApiError> { self.scheduler_update(id, body).await }
    async fn scheduler_pause(&self, id: &str) -> Result<serde_json::Value, rally_server::ApiError> { self.scheduler_pause(id).await }
    async fn scheduler_resume(&self, id: &str) -> Result<serde_json::Value, rally_server::ApiError> { self.scheduler_resume(id).await }
    async fn scheduler_run(&self, id: &str) -> Result<serde_json::Value, rally_server::ApiError> { self.scheduler_run(id).await }
    async fn scheduler_history(&self, id: &str) -> Result<Vec<serde_json::Value>, rally_server::ApiError> { self.scheduler_history(id).await }
    async fn scheduler_delete(&self, id: &str) -> Result<(), rally_server::ApiError> { self.scheduler_delete(id).await }

    /// Recorded usage of this machine's database in `[from, to)`, per assistant message
    /// (see [`crate::rally_usage`]).
    async fn usage_records(&self, from: Option<i64>, to: i64) -> Result<Vec<rally_server::UsageRecordRow>, String> {
        crate::rally_usage::records(self, from, to).await
    }

    async fn provider_health(&self) -> Result<rally_server::ProviderHealth, rally_server::ApiError> {
        Ok(self.health_snapshot())
    }

    async fn provider_health_action(
        &self,
        request: rally_server::ProviderHealthActionRequest,
    ) -> Result<rally_server::ProviderHealthActionOutcome, rally_server::ApiError> {
        self.health_action(request).await
    }

    /// The read-only factory floor of this machine's database: task worktrees and live path claims
    /// (see [`crate::rally_factory`]).
    /// Local-model presets (see [`crate::rally_local_presets`]): stored beside
    /// the owner's config; local providers only, never cloud/paid routing.
    async fn local_presets(&self) -> Result<rally_server::rally_api::LocalPresetsState, rally_server::ApiError> {
        crate::rally_local_presets::list(&crate::rally_local_presets::config_dir())
    }

    async fn local_preset_save(
        &self,
        request: rally_server::rally_api::LocalPresetSaveRequest,
    ) -> Result<rally_server::rally_api::LocalPresetsState, rally_server::ApiError> {
        crate::rally_local_presets::save(&crate::rally_local_presets::config_dir(), request)
    }

    async fn local_preset_delete(
        &self,
        id: &str,
    ) -> Result<rally_server::rally_api::LocalPresetsState, rally_server::ApiError> {
        crate::rally_local_presets::delete(&crate::rally_local_presets::config_dir(), id)
    }

    async fn local_preset_apply(
        &self,
        request: rally_server::rally_api::LocalPresetApplyRequest,
    ) -> Result<rally_server::rally_api::LocalPresetsState, rally_server::ApiError> {
        crate::rally_local_presets::apply(&crate::rally_local_presets::config_dir(), request)
    }

    async fn local_preset_revert(
        &self,
    ) -> Result<rally_server::rally_api::LocalPresetsState, rally_server::ApiError> {
        crate::rally_local_presets::revert(&crate::rally_local_presets::config_dir())
    }

    async fn local_preset_probe(
        &self,
        request: rally_server::rally_api::LocalPresetProbeRequest,
    ) -> Result<rally_server::rally_api::LocalPresetProbeResult, rally_server::ApiError> {
        crate::rally_local_presets::probe(&crate::rally_local_presets::config_dir(), request).await
    }

    async fn factory_snapshot(&self) -> Result<rally_server::rally_api::FactorySnapshot, String> {
        crate::rally_factory::read(self).await
    }

    /// Open/create/clone a project folder on this machine (see [`crate::rally_project`]).
    async fn create_project(
        &self,
        request: rally_server::ProjectCreateRequest,
    ) -> Result<rally_server::ProjectCreateOutcome, rally_server::ApiError> {
        crate::rally_project::create(&self.app.bus, request).await
    }

    /// Delete a project and every thread it owns (see [`crate::rally_project`]).
    async fn delete_project(
        &self,
        id: &str,
        request: rally_server::ProjectDeleteRequest,
    ) -> Result<rally_server::ProjectDeleteOutcome, rally_server::ApiError> {
        crate::rally_project::delete(self, id, request).await
    }

    /// Local plus this machine's saved `machines.json` entries
    /// (see [`crate::rally_environments`]).
    async fn list_environments(
        &self,
    ) -> Result<Vec<rally_server::EnvironmentInfo>, rally_server::ApiError> {
        crate::rally_environments::list(&crate::rally_environments::config_dir()).await
    }

    async fn create_environment(
        &self,
        request: rally_server::EnvironmentCreateRequest,
    ) -> Result<rally_server::EnvironmentCreateOutcome, rally_server::ApiError> {
        crate::rally_environments::create(&crate::rally_environments::config_dir(), request).await
    }

    async fn delete_environment(&self, name: &str) -> Result<(), rally_server::ApiError> {
        crate::rally_environments::delete(&crate::rally_environments::config_dir(), name)
    }

    /// Sandbox status (always on by default) + bubblewrap availability (see
    /// [`crate::rally_sandbox`]). The self-test is cached; the owner config is read-only here.
    async fn sandbox_status(&self) -> Result<rally_server::SandboxStatus, rally_server::ApiError> {
        crate::rally_sandbox::get(&crate::rally_sandbox::config_dir())
    }

    async fn sandbox_update(
        &self,
        request: rally_server::SandboxUpdateRequest,
    ) -> Result<rally_server::SandboxStatus, rally_server::ApiError> {
        crate::rally_sandbox::update(&crate::rally_sandbox::config_dir(), &request)
    }


    /// Refused hosts awaiting the owner's approval card (see [`crate::rally_sandbox`]).
    async fn sandbox_denials(
        &self,
    ) -> Result<Vec<rally_server::rally_api::SandboxDenial>, rally_server::ApiError> {
        crate::rally_sandbox::denials()
    }

    /// Record a denial decision and retry the command in its own sandbox scope
    /// (see `Engine::sandbox_denial_resolve` in `backend.rs`).
    async fn sandbox_denial_resolve(
        &self,
        id: &str,
        request: rally_server::rally_api::SandboxDenialResolveRequest,
    ) -> Result<rally_server::rally_api::SandboxDenialResolveOutcome, rally_server::ApiError> {
        Engine::sandbox_denial_resolve(self, id, request).await
    }

    /// Skills/plugins/policies in the owner's `rally.json` (see [`crate::rally_extensions`]).
    /// Config only — nothing is installed or executed; changes apply on restart/next load.
    async fn extensions_get(&self) -> Result<rally_server::ExtensionsState, rally_server::ApiError> {
        crate::rally_extensions::get(&crate::rally_extensions::config_dir())
    }

    async fn extensions_update(
        &self,
        request: rally_server::ExtensionsUpdateRequest,
    ) -> Result<rally_server::ExtensionsUpdateOutcome, rally_server::ApiError> {
        crate::rally_extensions::update(&crate::rally_extensions::config_dir(), &request)
    }

    /// Workspace trust for the GUI modal + Settings revoke list
    /// (see [`crate::rally_workspace_trust`]). Fingerprint-bound grant.
    async fn workspace_trust_status(
        &self,
        directory: &str,
    ) -> Result<rally_server::WorkspaceTrustState, rally_server::ApiError> {
        let directory = directory.to_string();
        tokio::task::spawn_blocking(move || crate::rally_workspace_trust::status(&directory))
            .await
            .map_err(|e| rally_server::ApiError::invalid_request(format!("trust check failed: {e}")))?
    }

    async fn workspace_trust_grant(
        &self,
        request: rally_server::WorkspaceTrustGrantRequest,
    ) -> Result<rally_server::WorkspaceTrustState, rally_server::ApiError> {
        let directory = request.directory.clone();
        let state = tokio::task::spawn_blocking(move || crate::rally_workspace_trust::grant(&request))
            .await
            .map_err(|e| rally_server::ApiError::invalid_request(format!("trust grant failed: {e}")))??;
        self.reload_trust_locations(&directory).await;
        Ok(state)
    }

    async fn workspace_trust_revoke(
        &self,
        request: rally_server::WorkspaceTrustRevokeRequest,
    ) -> Result<rally_server::WorkspaceTrustState, rally_server::ApiError> {
        let directory = request.directory.clone();
        let state = tokio::task::spawn_blocking(move || crate::rally_workspace_trust::revoke(&request))
            .await
            .map_err(|e| rally_server::ApiError::invalid_request(format!("trust revoke failed: {e}")))??;
        // Revoke is security-relevant: a cached location must not keep
        // running previously trusted definitions for new threads.
        self.reload_trust_locations(&directory).await;
        Ok(state)
    }

    async fn workspace_trust_list(
        &self,
    ) -> Result<Vec<rally_server::WorkspaceTrustListEntry>, rally_server::ApiError> {
        tokio::task::spawn_blocking(crate::rally_workspace_trust::list)
            .await
            .map_err(|e| rally_server::ApiError::invalid_request(format!("trust list failed: {e}")))?
    }

    /// Read-only Obsidian vault check on this (control) machine
    /// (see [`crate::rally_memory`]).
    async fn memory_vault_status(
        &self,
        path: &str,
    ) -> Result<rally_server::MemoryVaultStatus, rally_server::ApiError> {
        let path = path.to_string();
        tokio::task::spawn_blocking(move || crate::rally_memory::vault_status(&path))
            .await
            .map_err(|e| rally_server::ApiError::defect(format!("memory vault check failed: {e}")))?
    }

    /// Memory learning loop (see [`crate::rally_memory_loop`]): config,
    /// ranked retrieval, reviewed write-back queue, session-end capture.
    /// All filesystem work runs on a blocking thread.
    async fn memory_config(&self) -> Result<rally_server::MemoryConfig, rally_server::ApiError> {
        blocking(|dirs| crate::rally_memory_loop::effective_config(&dirs)).await
    }

    async fn memory_config_update(
        &self,
        config: rally_server::MemoryConfig,
    ) -> Result<rally_server::MemoryConfig, rally_server::ApiError> {
        blocking(move |dirs| crate::rally_memory_loop::update_config(&dirs, config)).await
    }

    async fn memory_search(
        &self,
        request: rally_server::MemorySearchRequest,
    ) -> Result<rally_server::MemorySearchResult, rally_server::ApiError> {
        blocking(move |dirs| {
            crate::rally_memory_loop::search(&dirs, request, crate::rally_memory_loop::now_ms())
        })
        .await
    }

    async fn memory_proposals(&self) -> Result<rally_server::MemoryQueue, rally_server::ApiError> {
        blocking(|dirs| {
            crate::rally_memory_loop::list_queue(&dirs, crate::rally_memory_loop::now_ms())
        })
        .await
    }

    async fn memory_proposal_create(
        &self,
        input: rally_server::MemoryProposalInput,
    ) -> Result<rally_server::MemoryProposal, rally_server::ApiError> {
        blocking(move |dirs| {
            crate::rally_memory_loop::create_proposal(&dirs, input, crate::rally_memory_loop::now_ms())
        })
        .await
    }

    async fn memory_proposal_decide(
        &self,
        id: &str,
        request: rally_server::MemoryDecisionRequest,
    ) -> Result<rally_server::MemoryProposal, rally_server::ApiError> {
        let id = id.to_string();
        blocking(move |dirs| {
            crate::rally_memory_loop::decide_proposal(&dirs, &id, request, crate::rally_memory_loop::now_ms())
        })
        .await
    }

    async fn memory_session_end(
        &self,
        request: rally_server::MemorySessionEndRequest,
    ) -> Result<rally_server::MemorySessionEndResult, rally_server::ApiError> {
        blocking(move |dirs| {
            crate::rally_memory_loop::session_end(&dirs, request, crate::rally_memory_loop::now_ms())
        })
        .await
    }
}

/// Run one memory-loop operation on a blocking thread with resolved dirs.
async fn blocking<T, F>(work: F) -> Result<T, rally_server::ApiError>
where
    T: Send + 'static,
    F: FnOnce(crate::rally_memory_loop::MemoryDirs) -> Result<T, rally_server::ApiError> + Send + 'static,
{
    tokio::task::spawn_blocking(move || work(crate::rally_memory_loop::MemoryDirs::resolve()))
        .await
        .map_err(|e| rally_server::ApiError::defect(format!("memory operation failed: {e}")))?
}

/// This process's rally database: the same file the server reads and writes.
pub fn dest() -> PathBuf {
    rally_util::Global::resolve().database(rally_util::version::CHANNEL)
}

/// [`rally_core::import::SourceInfo`] → the wire type (`usize` counts become `u64`).
pub fn source(info: &rally_core::import::SourceInfo) -> rally_server::ImportSource {
    rally_server::ImportSource {
        id: info.id.clone(),
        name: info.name.clone(),
        path: info.path.display().to_string(),
        sessions: info.sessions as u64,
        messages: info.messages as u64,
        available: info.available,
        reason: info.reason.clone(),
    }
}

/// [`rally_core::import::ImportOutcome`] → the wire type.
pub fn summary(outcome: &rally_core::import::ImportOutcome) -> rally_server::ImportSummary {
    rally_server::ImportSummary {
        imported_sessions: outcome.imported_sessions as u64,
        skipped_sessions: outcome.skipped_sessions as u64,
        imported_messages: outcome.imported_messages as u64,
        skipped_messages: outcome.skipped_messages as u64,
        skipped_events: outcome.skipped_events as u64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rally_core::import::{ImportOutcome, SourceInfo};

    #[test]
    fn a_source_maps_to_every_wire_field() {
        let info = SourceInfo {
            id: "opencode".into(),
            name: "opencode".into(),
            path: PathBuf::from("/home/u/.local/share/opencode/opencode.db"),
            sessions: 58,
            messages: 14_267,
            available: true,
            reason: None,
        };
        let wire = source(&info);
        assert_eq!(wire.id, "opencode");
        assert_eq!(wire.name, "opencode");
        assert_eq!(wire.path, "/home/u/.local/share/opencode/opencode.db");
        assert_eq!((wire.sessions, wire.messages), (58, 14_267));
        assert!(wire.available);
        assert_eq!(wire.reason, None);
    }

    #[test]
    fn an_unavailable_source_keeps_its_reason() {
        let info = SourceInfo {
            id: "claude".into(),
            name: "claude".into(),
            path: PathBuf::from("/home/u/.claude/projects"),
            sessions: 0,
            messages: 0,
            available: false,
            reason: Some("no transcripts found".into()),
        };
        let wire = source(&info);
        assert!(!wire.available);
        assert_eq!(wire.reason.as_deref(), Some("no transcripts found"));
    }

    #[test]
    fn an_outcome_maps_to_every_wire_field() {
        let outcome = ImportOutcome {
            imported_sessions: 58,
            skipped_sessions: 1,
            imported_messages: 14_267,
            skipped_messages: 3,
            skipped_events: 9,
        };
        assert_eq!(
            summary(&outcome),
            rally_server::ImportSummary {
                imported_sessions: 58,
                skipped_sessions: 1,
                imported_messages: 14_267,
                skipped_messages: 3,
                skipped_events: 9,
            }
        );
    }

    /// The TUI deserialises these keys; a rename on either side must fail here first.
    #[test]
    fn the_wire_shape_is_camel_case() {
        let json = serde_json::to_value(rally_server::ImportSummary {
            imported_sessions: 1,
            skipped_sessions: 2,
            imported_messages: 3,
            skipped_messages: 4,
            skipped_events: 5,
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "importedSessions": 1, "skippedSessions": 2, "importedMessages": 3,
                "skippedMessages": 4, "skippedEvents": 5
            })
        );
        let wire = serde_json::to_value(source(&SourceInfo {
            id: "codex".into(),
            name: "codex".into(),
            path: "/home/u/.codex/sessions".into(),
            sessions: 2,
            messages: 7,
            available: false,
            reason: Some("no sessions found".into()),
        }))
        .unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "id": "codex", "name": "codex", "path": "/home/u/.codex/sessions",
                "sessions": 2, "messages": 7, "available": false, "reason": "no sessions found"
            })
        );
        // An available source omits `reason` instead of sending `null`.
        let json = serde_json::to_value(source(&SourceInfo {
            id: "opencode".into(),
            name: "opencode".into(),
            path: PathBuf::from("/x"),
            sessions: 1,
            messages: 1,
            available: true,
            reason: None,
        }))
        .unwrap();
        assert!(json.get("reason").is_none(), "{json}");
    }
}

impl Engine {
    /// Drop/reload cached locations at or under a workspace whose trust
    /// decision just changed, so new threads load config under the new
    /// decision instead of the cached one. Running sessions keep the
    /// services they already hold. Matching is by fs-canonical path
    /// components, so symlink/verbatim forms of the same workspace
    /// match; backend (including still-booting) and runner locations
    /// are both covered, and a failed reload closes the runner
    /// location rather than leaving stale trusted definitions live.
    async fn reload_trust_locations(&self, directory: &str) {
        let root = rally_util::fs::canonicalize(directory).unwrap_or_else(|_| {
            rally_util::fs::simplified(std::path::PathBuf::from(directory))
        });
        let mut keys = self.locations.all_keys();
        if let Some(runner) = &self.runner {
            keys.extend(runner.loaded_locations());
        }
        keys.sort();
        keys.dedup();
        for key in keys {
            let key_path = rally_util::fs::canonicalize(&key).unwrap_or_else(|_| {
                rally_util::fs::simplified(std::path::PathBuf::from(&key))
            });
            if key_path != root && !key_path.starts_with(&root) {
                continue;
            }
            match &self.runner {
                Some(runner) => {
                    // Close first: drops the runner cache, plugin
                    // activation and MCP manager built under the old
                    // decision, and bumps the backend generation so a
                    // still-booting build cannot activate stale config.
                    // Then reload fresh under the new decision and
                    // forget the backend cache synchronously (the async
                    // config.updated listener can lag/drop).
                    self.locations.forget(&key);
                    runner.close_location(&key).await;
                    // Fresh load (not reload_location) so config and
                    // console watches restart after the close.
                    if let Err(e) = runner.location(&key).await {
                        tracing::warn!(location = key, error = %e, "trust reload failed; location stays closed");
                        runner.close_location(&key).await;
                    }
                    self.locations.forget(&key);
                }
                None => self.locations.forget(&key),
            }
        }
    }
}
