//! Loading the ordered entry list (`core/src/config.ts` `load`, `parseInfo`, `loadFile`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use crate::decode::Decode;
use crate::discovery::{self, LOAD_ORDER, Options, Sources, WRITE_NAME};
use crate::normalize::{NormalizeResult, normalize};
use crate::schema::{Entry, Info};

/// Fatal location load errors (a defect upstream; the previous config stays active on reload).
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// Read error other than NotFound / PermissionDenied.
    #[error("failed to read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl LoadError {
    /// The named error a failed location load reports.
    pub fn to_named_error(&self) -> Value {
        match self {
            LoadError::Io { path, source } => serde_json::json!({
                "name": "UnknownError",
                "data": { "message": format!("failed to read {}: {}", path.display(), source) },
            }),
        }
    }
}

/// TUI rendering of a `ConfigInvalidError`
/// (`Configuration is invalid at <path>: <message>` + `↳ <issue> <path>` lines).
pub fn format_invalid(path: &str, message: Option<&str>, issues: &[(String, Vec<String>)]) -> String {
    let mut out = String::from("Configuration is invalid");
    if !path.is_empty() && path != "config" {
        out.push_str(&format!(" at {path}"));
    }
    if let Some(m) = message {
        out.push_str(&format!(": {m}"));
    }
    for (message, path) in issues {
        out.push_str(&format!("\n↳ {} {}", message, path.join(".")));
    }
    out
}

/// A registered wellknown (remote organization) source, as provided by the core.
#[derive(Debug, Clone, PartialEq)]
pub struct WellKnownEntry {
    pub origin: String,
    pub integration_id: String,
}

/// Implemented by the core: wellknown manifest resolution, credentials and caching.
#[async_trait::async_trait]
pub trait WellKnown: Send + Sync {
    /// Registered sources (`wellknown.entries()`).
    async fn entries(&self) -> anyhow::Result<Vec<WellKnownEntry>>;
    /// `{ [manifest.auth.env]: key }` when the latest credential is a `key` credential.
    async fn variables(&self, entry: &WellKnownEntry) -> Option<HashMap<String, String>>;
    /// Resolve (and cache) the configs for a source.
    async fn resolve(&self, entry: &WellKnownEntry, variables: &HashMap<String, String>) -> anyhow::Result<Vec<Value>>;
    /// Last successfully resolved configs for an origin.
    async fn cached(&self, origin: &str) -> Vec<Value>;
    /// Drops the last resolved configs of an origin while keeping the source registered (`clearCached`).
    async fn clear_cached(&self, origin: &str);
}

fn warn(source: &str, path: &str, kind: &str, action: &str) {
    tracing::warn!(source = %source, path = %path, kind = %kind, action = %action, "configuration normalization diagnostic");
}

fn debug(source: &str, path: &str, kind: &str, action: &str) {
    tracing::debug!(source = %source, path = %path, kind = %kind, action = %action, "configuration normalization diagnostic");
}

/// `parseInfo(text, source)`: JSONC parse → normalize (logging diagnostics) → final decode.
pub fn parse_info(text: &str, source: &str) -> Option<Info> {
    let Ok(input) = rally_util::jsonc::parse(text) else {
        warn(source, "$", "invalid", "rejected malformed JSON or JSONC document");
        return None;
    };
    let result = normalize(&input);
    // Every reload repeats the routine notes on a config that loads. A rejected config or a dropped malformed
    // setting is the user's to fix, so those stay warnings (2.2.7).
    let rejected = !matches!(result, NormalizeResult::Normalized { .. });
    for d in result.diagnostics() {
        let log = if rejected || d.kind.as_str() == "invalid" { warn } else { debug };
        log(source, &d.log_path(), d.kind.as_str(), d.message);
    }
    let NormalizeResult::Normalized { encoded, .. } = result else { return None };
    let info = Info::decode(&encoded);
    if info.is_none() {
        warn(source, "$", "invalid", "rejected canonical configuration after final validation");
    }
    info
}

/// Read a file, treating NotFound / PermissionDenied as absent.
pub fn read_safe(path: &Path) -> Result<Option<String>, LoadError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied) => Ok(None),
        // A directory or other non-file at a candidate path behaves like an unreadable file.
        Err(e) if e.kind() == std::io::ErrorKind::IsADirectory => Ok(None),
        Err(e) => Err(LoadError::Io { path: path.to_path_buf(), source: e }),
    }
}

/// `loadFile`: read → `{env:}`/`{file:}` substitution → parseInfo → Document.
pub fn load_file(path: &Path) -> Result<Option<Entry>, LoadError> {
    let Some(text) = read_safe(path)? else { return Ok(None) };
    let source = path.to_string_lossy().to_string();
    let dir = path.parent().unwrap_or(Path::new("/"));
    let substituted =
        rally_util::variable::substitute(rally_util::variable::Input { text: &text, dir, source: &source, env: None });
    Ok(parse_info(&substituted, &source).map(|info| Entry::Document { path: Some(path.to_path_buf()), info, integration: None, wellknown: None }))
}

/// `loadDirectory`: the read-only opencode fallbacks first, then rally's own files, then
/// `Directory`. Later entries win, so rally's config is authoritative when both exist.
pub fn load_directory(directory: &Path) -> Result<Vec<Entry>, LoadError> {
    let mut out = Vec::new();
    for name in LOAD_ORDER {
        if let Some(entry) = load_file(&directory.join(name))? {
            out.push(entry);
        }
    }
    out.push(Entry::Directory { path: directory.to_path_buf() });
    Ok(out)
}

/// `Config.loadPreferences`: a macOS MDM managed preferences plist converted with
/// `plutil -convert json -o - <plist>` (10 s), MDM payload metadata stripped.
pub async fn load_preferences(plist: &Path) -> Vec<Entry> {
    let source = plist.to_string_lossy().to_string();
    let run = tokio::process::Command::new("plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(plist)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = match tokio::time::timeout(std::time::Duration::from_secs(10), run).await {
        Ok(Ok(output)) if output.status.success() => output.stdout,
        _ => {
            tracing::warn!(source = %source, "failed to convert managed preferences");
            return vec![];
        }
    };
    let text = crate::discovery::strip_preference_metadata(&String::from_utf8_lossy(&output));
    let dir = plist.parent().unwrap_or(Path::new("/"));
    let text = rally_util::variable::substitute(rally_util::variable::Input { text: &text, dir, source: &source, env: None });
    parse_info(&text, &source)
        .map(|info| Entry::Document { path: Some(plist.to_path_buf()), info, integration: None, wellknown: None })
        .into_iter()
        .collect()
}

/// Inline content (`RALLY_CONFIG_CONTENT`) document; `{file:}` base dir = location directory.
pub fn load_content(content: &str, directory: &Path) -> Result<Option<Entry>, LoadError> {
    let source = "RALLY_CONFIG_CONTENT";
    let text =
        rally_util::variable::substitute(rally_util::variable::Input { text: content, dir: directory, source, env: None });
    Ok(parse_info(&text, source).map(|info| Entry::Document { path: None, info, integration: None, wellknown: None }))
}

/// Sandbox loosening is owner-only: a cloned project, inline content, integration, or
/// well-known document must not disable the owner's shell jail. Strip only
/// `features.sandbox: false` / legacy `experimental.sandbox: false` from those
/// untrusted layers; `true` remains and may tighten the default to fail-closed.
/// Owner/global, explicit/direct owner-supplied files, managed settings, and
/// `RALLY_FLAGS=-sandbox` can still opt out.
fn strip_untrusted_sandbox_opt_out(entry: Entry) -> Entry {
    match entry {
        Entry::Document { path, mut info, integration, wellknown } => {
            if let Some(features) = info.features.as_mut() {
                if features.sandbox == Some(false) {
                    features.sandbox = None;
                }
            }
            if let Some(experimental) = info.experimental.as_mut() {
                if experimental.sandbox == Some(false) {
                    experimental.sandbox = None;
                }
            }
            Entry::Document { path, info, integration, wellknown }
        }
        other => other,
    }
}

/// An unapproved workspace's held-back definitions, for the trust prompt.
#[derive(Debug, Clone)]
pub struct TrustPrompt {
    pub workspace: PathBuf,
    pub fingerprint: String,
    pub held: Vec<crate::trust::Held>,
    /// Directory hashing hit its bound: the fingerprint does not cover
    /// everything, so this workspace can never be trusted as-is and
    /// stays held however often the owner approves.
    pub truncated: bool,
}

/// Location config loader.
#[derive(Clone)]
pub struct Loader {
    /// Global config directory `G`.
    pub global_config: PathBuf,
    /// `Global.home`.
    pub home: PathBuf,
    /// Location working directory `D`.
    pub directory: PathBuf,
    pub options: Options,
    pub wellknown: Option<Arc<dyn WellKnown>>,
    /// Documents integration connections contribute (`Config.integration`), such as the OpenCode Console's.
    pub integrations: Vec<Entry>,
}

impl Loader {
    pub fn new(global: &rally_util::global::Global, directory: impl Into<PathBuf>, options: Options) -> Loader {
        Loader {
            global_config: global.config.clone(),
            home: global.home.clone(),
            directory: directory.into(),
            options,
            wellknown: None,
            integrations: Vec::new(),
        }
    }

    /// Load these integration documents right after managed policies (`Config.integration`).
    pub fn with_integrations(mut self, integrations: Vec<Entry>) -> Loader {
        self.integrations = integrations;
        self
    }

    pub fn with_wellknown(mut self, wellknown: Arc<dyn WellKnown>) -> Loader {
        self.wellknown = Some(wellknown);
        self
    }

    pub fn discover(&self) -> Sources {
        discovery::discover(&self.global_config, &self.home, &self.directory, &self.options)
    }

    /// Wellknown documents (lowest priority), each tagged with the origin that delivered it
    /// (`ConfigIntegration.WellKnownDocument`), grouped by origin.
    pub async fn load_wellknown(&self) -> Result<Vec<(String, Vec<Entry>)>, LoadError> {
        let Some(wellknown) = &self.wellknown else { return Ok(vec![]) };
        let entries = match wellknown.entries().await {
            Ok(entries) => entries,
            Err(error) => {
                tracing::warn!(error = %error, "failed to discover wellknown config");
                return Ok(vec![]);
            }
        };
        let mut out = Vec::new();
        for entry in entries {
            let mut documents = Vec::new();
            let variables = wellknown.variables(&entry).await;
            let configs = match &variables {
                Some(vars) => match wellknown.resolve(&entry, vars).await {
                    Ok(configs) => configs,
                    Err(error) => {
                        tracing::warn!(source = %entry.origin, error = %error, "failed to load wellknown config");
                        wellknown.cached(&entry.origin).await
                    }
                },
                // Logging out drops the saved remote config, so the source supplies nothing until a fresh fetch
                // succeeds (2.2.7).
                None => {
                    wellknown.clear_cached(&entry.origin).await;
                    Vec::new()
                }
            };
            for config in configs {
                let text = serde_json::to_string(&config).unwrap_or_default();
                let substituted = rally_util::variable::substitute(rally_util::variable::Input {
                    text: &text,
                    dir: Path::new(&entry.origin),
                    source: &entry.origin,
                    env: variables.as_ref(),
                });
                if let Some(info) = parse_info(&substituted, &entry.origin) {
                    documents.push(Entry::Document { path: None, info, integration: None, wellknown: Some(entry.origin.clone()) });
                }
            }
            out.push((entry.origin.clone(), documents));
        }
        Ok(out)
    }

    /// `Config.load(sources)`: managed policies, wellknown, global dir, explicit, direct, `.opencode`
    /// dirs, content, then managed settings.
    pub async fn load(&self, sources: &Sources) -> Result<Vec<Entry>, LoadError> {
        // Managed settings load last so they override everything, and MDM preferences outrank the
        // system directory as in V1. Policies evaluate in reverse load order, so managed policies split
        // off and load first to keep final file-based authority.
        let mut managed = match sources.system.as_ref().filter(|s| s.present) {
            Some(system) => load_directory(&system.path)?,
            None => vec![],
        };
        if let Some(plist) = &sources.preferences {
            managed.extend(load_preferences(plist).await);
        }
        let mut managed_policies: Vec<Entry> = managed
            .iter()
            .filter_map(|entry| match entry {
                Entry::Document { path, info, .. } if info.policies.is_some() => Some(Entry::Document {
                    path: path.clone(),
                    info: Info { policies: info.policies.clone(), ..Default::default() },
                    integration: None,
                    wellknown: None,
                }),
                _ => None,
            })
            .collect();
        managed_policies.reverse();
        let managed_settings: Vec<Entry> = managed
            .into_iter()
            .map(|entry| match entry {
                Entry::Document { path, mut info, integration, wellknown } if info.policies.is_some() => {
                    info.policies = None;
                    Entry::Document { path, info, integration, wellknown }
                }
                other => other,
            })
            .collect();
        // `integration.use` decides whether an integration may supply anything. Only managed policies can withhold
        // the documents an integration delivers, so a project file can never strip the Console document carrying org
        // policy. A withheld document keeps its policies, so denying an integration never lifts the restrictions it
        // carries.
        let lockdown = crate::policy::statements(&managed_policies);
        let withhold = |entry: Entry| match entry {
            Entry::Document { path, info, integration, wellknown } => Entry::Document {
                path,
                info: Info { policies: info.policies, ..Default::default() },
                integration,
                wellknown,
            },
            other => other,
        };
        let integrated: Vec<Entry> = self
            .integrations
            .iter()
            .cloned()
            .map(|entry| {
                let denied = entry.integration().is_some_and(|source| {
                    crate::policy::integration_denied(&lockdown, &source.integration_id, source.account.as_deref())
                });
                strip_untrusted_sandbox_opt_out(if denied { withhold(entry) } else { entry })
            })
            .collect();
        let wellknown: Vec<Entry> = self
            .load_wellknown()
            .await?
            .into_iter()
            .flat_map(|(origin, documents)| {
                let denied = crate::policy::integration_denied(&lockdown, &origin, None);
                documents.into_iter().map(move |d| strip_untrusted_sandbox_opt_out(if denied { withhold(d) } else { d }))
            })
            .collect();
        // Integration documents load right after managed policies: every remote, user, and project layer
        // overrides their settings, and since policies evaluate earliest-loaded first, only managed policies
        // outrank theirs.
        Ok([managed_policies, integrated, wellknown, self.load_local(sources)?, managed_settings].concat())
    }

    /// Raw workspace documents: `rally.json` files found walking up from the location
    /// (`direct`) and `.opencode` directories (`project`). These arrive with a cloned
    /// project, so they are untrusted until the owner approves them (see `crate::trust`).
    fn load_workspace(&self, sources: &Sources) -> Result<(Vec<Entry>, Vec<Entry>), LoadError> {
        let mut direct = Vec::new();
        for file in &sources.direct {
            if let Some(entry) = load_file(file)? {
                direct.push(entry);
            }
        }
        let mut project = Vec::new();
        for root in sources.project.iter().filter(|r| r.present) {
            project.extend(load_directory(&root.path)?);
        }
        Ok((direct, project))
    }

    /// Fingerprint plus whether directory hashing truncated at its bound.
    /// A truncated fingerprint does not cover everything, so it is never
    /// trusted: the workspace stays held and re-prompts.
    fn workspace_fingerprint(&self, sources: &Sources, infos: &[&Info], directories: &[PathBuf]) -> (String, bool) {
        // One digest budget across all roots: nested walk-up roots must
        // not multiply the pre-trust hashing bound.
        let mut budget = crate::trust::DigestBudget::default();
        let mut extra: Vec<Value> = directories
            .iter()
            .map(|dir| crate::trust::directory_value_with_budget(dir, &mut budget))
            .collect();
        extra.extend(
            sources
                .claude
                .iter()
                .filter(|root| **root != self.home.join(".claude"))
                .chain(sources.agents.iter().filter(|root| **root != self.home.join(".agents")))
                .map(|root| crate::trust::directory_value_with_budget(root, &mut budget)),
        );
        let truncated = crate::trust::fingerprint_truncated(&extra);
        (
            crate::trust::fingerprint_keyed(infos, &extra, &crate::trust::Store::ensure_key(&self.global_config)),
            truncated,
        )
    }

    /// The trust prompt for this location, when its workspace documents carry executable or
    /// loosening definitions the owner has not approved (or approved before they changed).
    /// `None` when there is nothing to hold back or the current definitions are trusted.
    pub fn trust_prompt(&self, sources: &Sources) -> Result<Option<TrustPrompt>, LoadError> {
        let (direct, project) = self.load_workspace(sources)?;
        let infos: Vec<&Info> = direct
            .iter()
            .chain(&project)
            .filter_map(|entry| entry.info())
            .collect();
        let directories: Vec<&PathBuf> = project.iter().filter_map(|entry| entry.directory()).collect();
        let mut held: Vec<crate::trust::Held> = infos
            .iter()
            .flat_map(|info| crate::trust::held(info))
            .collect();
        held.extend(directories.iter().flat_map(|dir| crate::trust::directory_held(dir)));
        // Project compatibility skill roots (.claude/.agents beyond the global first entry).
        for root in sources.claude.iter().filter(|root| **root != self.home.join(".claude")).chain(sources.agents.iter().filter(|root| **root != self.home.join(".agents"))) {
            let skills = root.join("skills");
            if skills.is_dir() {
                held.push(crate::trust::Held { kind: "skill", detail: crate::trust::display_safe(&skills.display().to_string()) });
            }
        }
        if held.is_empty() {
            return Ok(None);
        }
        let directory_paths: Vec<PathBuf> = directories.iter().map(|dir| (*dir).clone()).collect();
        let (fingerprint, truncated) = self.workspace_fingerprint(sources, &infos, &directory_paths);
        let store = crate::trust::Store::load(&self.global_config);
        if !truncated && (crate::trust::env_trusted() || store.is_trusted(&self.directory, &fingerprint)) {
            return Ok(None);
        }
        Ok(Some(TrustPrompt {
            workspace: self.directory.clone(),
            fingerprint,
            held,
            truncated,
        }))
    }

    /// Wellknown-less, managed-less local entries, in priority order.
    pub fn load_local(&self, sources: &Sources) -> Result<Vec<Entry>, LoadError> {
        let (mut direct, mut project) = self.load_workspace(sources)?;
        // Workspace trust boundary: untrusted project documents may tighten but never
        // loosen or execute. Owner layers (global, explicit file, managed) are untouched;
        // inline content keeps its sandbox-only strip.
        let infos: Vec<&Info> = direct
            .iter()
            .chain(&project)
            .filter_map(|entry| entry.info())
            .collect();
        let directories: Vec<PathBuf> =
            project.iter().filter_map(|entry| entry.directory().cloned()).collect();
        let directory_held: Vec<crate::trust::Held> =
            directories.iter().flat_map(|dir| crate::trust::directory_held(dir)).collect();
        if infos.iter().any(|info| crate::trust::has_executable(info)) || !directory_held.is_empty() {
            let (fingerprint, truncated) = self.workspace_fingerprint(sources, &infos, &directories);
            let store = crate::trust::Store::load(&self.global_config);
            if truncated || (!crate::trust::env_trusted() && !store.is_trusted(&self.directory, &fingerprint)) {
                let held: Vec<String> = infos
                    .iter()
                    .flat_map(|info| crate::trust::held(info))
                    .chain(directory_held.iter().cloned())
                    .map(|h| format!("{}: {}", h.kind, h.detail))
                    .collect();
                tracing::warn!(
                    workspace = %crate::trust::display_safe(&self.directory.display().to_string()),
                    held = %held.join("; "),
                    "untrusted workspace configuration held back; run `rally trust` to approve"
                );
                for entry in direct.iter_mut() {
                    if let Entry::Document { info, .. } = entry {
                        crate::trust::sanitize(info);
                    }
                }
                // Directory entries auto-discover plugins/commands/skills; replace each
                // untrusted one with its Markdown agents only, allow rules stripped.
                let mut sanitized_project = Vec::new();
                for entry in project {
                    match entry {
                        Entry::Document { path, mut info, integration, wellknown } => {
                            crate::trust::sanitize(&mut info);
                            sanitized_project.push(Entry::Document { path, info, integration, wellknown });
                        }
                        // Directory plugins/agents/commands/skills all held until trusted.
                        Entry::Directory { .. } => {}
                    }
                }
                project = sanitized_project;
            }
        }
        let explicit = match &sources.explicit {
            Some(file) => load_file(file)?.into_iter().collect(),
            None => vec![],
        };
        let content = match &self.options.content {
            Some(content) => load_content(content, &self.directory)?
                .into_iter()
                .map(strip_untrusted_sandbox_opt_out)
                .collect(),
            None => vec![],
        };
        let global = match &sources.global {
            Some(dir) => load_directory(dir)?,
            None => vec![],
        };
        Ok([global, explicit, direct, project, content].concat())
    }

    /// Discover and load in one step.
    pub async fn entries(&self) -> Result<(Sources, Vec<Entry>), LoadError> {
        let sources = self.discover();
        let entries = self.load(&sources).await?;
        Ok((sources, entries))
    }
}

/// Reload decision: publish `config.updated` only when entries or compatibility roots changed.
pub fn changed(previous: (&Sources, &[Entry]), next: (&Sources, &[Entry])) -> bool {
    previous.1 != next.1 || previous.0.claude != next.0.claude || previous.0.agents != next.0.agents
}

/// `PATCH /api/experimental/config` (`Config.update`): set or remove `shell` in rally's own
/// `<dir>/rally.json`, preserving comments. The opencode names are read-only fallbacks and are
/// never written. `directory` is the initial global dir (or `Global.config`). Returns the path.
pub fn update_shell(directory: &Path, shell: Option<&str>) -> std::io::Result<PathBuf> {
    let file = directory.join(WRITE_NAME);
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied) => {
            "{}\n".to_string()
        }
        Err(e) => return Err(e),
    };
    let value = shell.map(|s| Value::String(s.to_string()));
    let edits = crate::jsonc_edit::modify(
        &text,
        &[crate::jsonc_edit::Segment::from("shell")],
        value.as_ref(),
        &crate::jsonc_edit::ModifyOptions::formatted(),
    )
    .map_err(std::io::Error::other)?;
    let updated = crate::jsonc_edit::apply_edits(&text, &edits).map_err(std::io::Error::other)?;
    let updated = if updated.ends_with('\n') { updated } else { format!("{updated}\n") };
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&file, updated)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flag::{SandboxMode, resolve};

    fn entry(value: serde_json::Value) -> Entry {
        let info = parse_info(&value.to_string(), "test").expect("config");
        Entry::Document { path: None, info, integration: None, wellknown: None }
    }

    fn mode(entries: &[Entry]) -> SandboxMode {
        SandboxMode::from(resolve(entries, "latest", None)["sandbox"])
    }

    #[test]
    fn untrusted_sandbox_opt_out_is_stripped_but_tightening_remains() {
        for value in [
            serde_json::json!({"features": {"sandbox": false}}),
            serde_json::json!({"experimental": {"sandbox": false}}),
        ] {
            assert_eq!(mode(&[strip_untrusted_sandbox_opt_out(entry(value))]), SandboxMode::DefaultOn);
        }
        assert_eq!(
            mode(&[strip_untrusted_sandbox_opt_out(entry(serde_json::json!({"features": {"sandbox": true}})))]),
            SandboxMode::Explicit
        );
    }

    #[test]
    fn owner_opt_out_survives_project_opt_out_stripping_and_project_true_tightens() {
        let owner_off = entry(serde_json::json!({"features": {"sandbox": false}}));
        let project_off = strip_untrusted_sandbox_opt_out(entry(serde_json::json!({"features": {"sandbox": false}})));
        assert_eq!(mode(&[owner_off.clone(), project_off]), SandboxMode::Off);

        let project_true = strip_untrusted_sandbox_opt_out(entry(serde_json::json!({"features": {"sandbox": true}})));
        assert_eq!(mode(&[owner_off, project_true]), SandboxMode::Explicit);
    }
}
