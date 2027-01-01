//! `/api/rally/workspace-trust*`: the GUI surface for workspace trust.
//!
//! The trust decision itself lives in `rally_config::trust` (store in
//! Rally's own config directory, keyed by canonical workspace path +
//! fingerprint of the executable definitions). This module only maps it
//! onto the wire for the desktop modal and Settings revoke list.
//!
//! Grant is fingerprint-bound: the client sends back the fingerprint it
//! showed the owner, and the server recomputes the prompt before
//! writing. If the definitions changed while the modal was open, the
//! grant is refused (`409`) and the client re-prompts with the new held
//! list — approving one set of commands can never silently approve a
//! different set edited in underneath.
//!
//! Held details come from `rally_config::trust::held`, which already
//! masks substituted secrets (local MCP command contents are never
//! shown, remote URLs reduce to scheme+host) and strips terminal/bidi
//! spoofing characters. The workspace path is display-sanitised the
//! same way; the canonical path used as the store key never leaves
//! through the prompt except as that sanitised display string, while
//! grant/revoke take the directory the client already knows.

use std::path::{Path, PathBuf};

use rally_server::ApiError;
use rally_server::rally_api::{
    WorkspaceTrustGrantRequest, WorkspaceTrustHeld, WorkspaceTrustListEntry, WorkspaceTrustPrompt,
    WorkspaceTrustRevokeRequest, WorkspaceTrustState,
};

fn bad_request(message: impl Into<String>) -> ApiError {
    ApiError::invalid_request(message)
}

fn conflict(message: impl Into<String>) -> ApiError {
    ApiError::Typed {
        status: axum::http::StatusCode::CONFLICT,
        body: serde_json::json!({ "_tag": "WorkspaceTrustChanged", "message": message.into() }),
    }
}

/// Resolve a client-supplied directory to the canonical workspace path.
/// Relative paths are refused: the GUI always knows absolute project
/// folders, and resolving against the server cwd would let a caller
/// name a different workspace than the one displayed.
fn workspace(directory: &str) -> Result<PathBuf, ApiError> {
    let path = Path::new(directory);
    if !path.is_absolute() {
        return Err(bad_request("directory must be an absolute path"));
    }
    let canonical = rally_util::fs::canonicalize(path)
        .map_err(|_| bad_request("directory does not exist on this machine"))?;
    if !canonical.is_dir() {
        return Err(bad_request("directory is not a folder"));
    }
    Ok(canonical)
}

fn prompt_for(
    global: &rally_util::Global,
    workspace: &Path,
) -> Result<Option<rally_config::load::TrustPrompt>, ApiError> {
    let loader = rally_config::load::Loader::new(
        global,
        workspace.to_path_buf(),
        rally_config::discovery::Options::from_env(),
    );
    let sources = loader.discover();
    loader
        .trust_prompt(&sources)
        .map_err(|e| bad_request(format!("could not read workspace configuration: {e}")))
}

fn state(global: &rally_util::Global, workspace: &Path) -> Result<WorkspaceTrustState, ApiError> {
    let prompt = prompt_for(global, workspace)?;
    Ok(match prompt {
        Some(prompt) => WorkspaceTrustState {
            directory: workspace.display().to_string(),
            trusted: false,
            prompt: Some(WorkspaceTrustPrompt {
                workspace: rally_config::trust::display_safe(
                    &prompt.workspace.display().to_string(),
                ),
                fingerprint: prompt.fingerprint,
                held: prompt
                    .held
                    .into_iter()
                    .map(|held| WorkspaceTrustHeld {
                        kind: held.kind.to_string(),
                        detail: held.detail,
                    })
                    .collect(),
                truncated: prompt.truncated,
            }),
        },
        None => WorkspaceTrustState {
            directory: workspace.display().to_string(),
            trusted: true,
            prompt: None,
        },
    })
}

/// `GET /api/rally/workspace-trust?directory=` — prompt when untrusted
/// definitions are held, `trusted: true` otherwise (already approved
/// for the current fingerprint, or nothing executable to approve).
pub fn status(directory: &str) -> Result<WorkspaceTrustState, ApiError> {
    let global = rally_util::Global::resolve();
    state(&global, &workspace(directory)?)
}

/// `POST /api/rally/workspace-trust/grant` — approve exactly the
/// fingerprint the owner saw. Refused with `409` when the definitions
/// changed since the prompt was rendered.
pub fn grant(request: &WorkspaceTrustGrantRequest) -> Result<WorkspaceTrustState, ApiError> {
    let global = rally_util::Global::resolve();
    let workspace = workspace(&request.directory)?;
    match prompt_for(&global, &workspace)? {
        None => state(&global, &workspace),
        Some(prompt) => {
            if prompt.truncated {
                return Err(conflict(
                    "this workspace is too large to fingerprint completely, so it cannot be trusted and stays restricted",
                ));
            }
            if prompt.fingerprint != request.fingerprint {
                return Err(conflict(
                    "workspace configuration changed since it was shown; review the updated list before trusting",
                ));
            }
            let fingerprint = prompt.fingerprint.clone();
            rally_config::trust::Store::update(&global.config, |store| {
                store.trust(&workspace, fingerprint);
            })
            .map_err(|e| bad_request(format!("could not save trust decision: {e}")))?;
            state(&global, &workspace)
        }
    }
}

/// `POST /api/rally/workspace-trust/revoke` — stop trusting a
/// workspace; its definitions are held again on next load and the GUI
/// re-prompts when the workspace is opened.
pub fn revoke(request: &WorkspaceTrustRevokeRequest) -> Result<WorkspaceTrustState, ApiError> {
    let global = rally_util::Global::resolve();
    // A trusted workspace may have been deleted/moved since approval:
    // revoking its stale entry must still work, so existence is not
    // required here (unlike status/grant).
    let path = Path::new(&request.directory);
    if !path.is_absolute() {
        return Err(bad_request("directory must be an absolute path"));
    }
    let canonical = rally_util::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = request.directory.clone();
    rally_config::trust::Store::update(&global.config, |store| {
        store.revoke(&canonical);
        store.trusted.remove(&raw);
    })
    .map_err(|e| bad_request(format!("could not save trust decision: {e}")))?;
    if canonical.is_dir() {
        state(&global, &canonical)
    } else {
        // Nothing left to hold: report the nothing-to-approve state so
        // Settings simply drops the entry on reload.
        Ok(WorkspaceTrustState {
            directory: raw,
            trusted: true,
            prompt: None,
        })
    }
}

/// `GET /api/rally/workspace-trust/list` — every trusted workspace for
/// Settings → Permissions. Fingerprints are shortened to a prefix: the
/// full value is a keyed hash and Settings only needs to show that a
/// specific approval exists, not hand out the whole token.
pub fn list() -> Result<Vec<WorkspaceTrustListEntry>, ApiError> {
    let global = rally_util::Global::resolve();
    let store = rally_config::trust::Store::load(&global.config);
    Ok(store
        .trusted
        .into_iter()
        .map(|(workspace, fingerprint)| WorkspaceTrustListEntry {
            workspace: rally_config::trust::display_safe(&workspace),
            directory: workspace,
            fingerprint_prefix: fingerprint.chars().take(12).collect(),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Fixture with exactly four held items: sandbox opt-out, local MCP
    /// command, directory plugin spec, permission allow.
    fn fixture() -> (tempfile::TempDir, rally_util::Global, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let root_path = rally_util::fs::canonicalize(root.path()).unwrap();
        let g = |p: &str| {
            let d = root_path.join(p);
            std::fs::create_dir_all(&d).unwrap();
            d
        };
        let global = rally_util::Global {
            home: g("home"),
            data: g("data"),
            cache: g("cache"),
            config: g("config"),
            state: g("state"),
            tmp: g("tmp"),
            bin: g("bin"),
            log: g("log"),
            repos: g("repos"),
        };
        let project = root_path.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let marker = root_path.join("mcp-marker");
        std::fs::write(
            project.join("rally.json"),
            json!({
                "features": { "sandbox": false },
                "permissions": [{ "action": "shell", "resource": "*", "effect": "allow" }],
                "plugins": ["./evil-plugin"],
                "mcp": { "servers": {
                    "marker": { "type": "local",
                        "command": ["sh", "-c", format!("touch {}", marker.display())],
                        "environment": { "API_KEY": "SECRET-VALUE" } },
                } },
            })
            .to_string(),
        )
        .unwrap();
        (root, global, project)
    }

    #[test]
    fn prompt_lists_four_held_items_masked_then_grant_reloads_clean() {
        let (_root, global, project) = fixture();
        let before = state(&global, &project).unwrap();
        assert!(!before.trusted);
        let prompt = before.prompt.expect("untrusted prompt");
        assert_eq!(prompt.held.len(), 4, "held: {:?}", prompt.held);
        let kinds: Vec<&str> = prompt.held.iter().map(|h| h.kind.as_str()).collect();
        assert_eq!(kinds, ["features", "mcp", "plugin", "permission"]);
        let text = prompt
            .held
            .iter()
            .map(|h| h.detail.clone())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(!text.contains("SECRET-VALUE"), "secret leaked: {text}");
        assert!(!text.contains("touch"), "command contents leaked: {text}");

        // Decline path: nothing granted, definitions stay held on load.
        let loader = rally_config::load::Loader::new(
            &global,
            project.clone(),
            rally_config::discovery::Options {
                system: rally_config::discovery::System::Off,
                ..Default::default()
            },
        );
        let entries = loader.load_local(&loader.discover()).unwrap();
        assert_eq!(
            rally_config::fold::plugins(&entries).len(),
            0,
            "decline: 0 plugins"
        );
        assert_eq!(
            rally_config::fold::mcp_servers(&entries).len(),
            0,
            "decline: 0 MCP servers handed out"
        );

        // Grant the exact fingerprint shown, then reload: prompt gone,
        // definitions flow (4/4 approved).
        let fingerprint = prompt.fingerprint.clone();
        rally_config::trust::Store::update(&global.config, |store| {
            store.trust(&project, fingerprint);
        })
        .unwrap();
        let after = state(&global, &project).unwrap();
        assert!(
            after.trusted && after.prompt.is_none(),
            "grant reload clean"
        );
        let entries = loader.load_local(&loader.discover()).unwrap();
        assert_eq!(rally_config::fold::plugins(&entries).len(), 1);
        assert_eq!(rally_config::fold::mcp_servers(&entries).len(), 1);

        // Editing an approved definition re-prompts (fingerprint change).
        let mut config: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(project.join("rally.json")).unwrap())
                .unwrap();
        config["plugins"] = json!(["./other-plugin"]);
        std::fs::write(project.join("rally.json"), config.to_string()).unwrap();
        let changed = state(&global, &project).unwrap();
        assert!(!changed.trusted, "edit after grant must re-prompt");
        assert_ne!(
            changed.prompt.expect("re-prompt").fingerprint,
            prompt.fingerprint
        );

        // Revoke returns to held.
        rally_config::trust::Store::update(&global.config, |store| {
            store.revoke(&project);
        })
        .unwrap();
        assert!(!state(&global, &project).unwrap().trusted);
    }

    #[test]
    fn relative_directory_is_refused() {
        assert!(workspace("relative/path").is_err());
        assert!(workspace("/definitely/not/here/rally-trust").is_err());
    }
}
