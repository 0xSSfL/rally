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

    /// Recorded usage of this machine's database in `[from, to)`, per assistant message
    /// (see [`crate::rally_usage`]).
    async fn usage_records(&self, from: Option<i64>, to: i64) -> Result<Vec<rally_server::UsageRecordRow>, String> {
        crate::rally_usage::records(self, from, to).await
    }

    /// The read-only factory floor of this machine's database: task worktrees and live path claims
    /// (see [`crate::rally_factory`]).
    async fn factory_snapshot(&self) -> Result<rally_server::rally_api::FactorySnapshot, String> {
        crate::rally_factory::read(self).await
    }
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
