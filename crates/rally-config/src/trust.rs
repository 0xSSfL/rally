//! Workspace trust: configuration that arrives with a cloned project is untrusted until the
//! owner says otherwise. Untrusted documents may tighten (permission `deny`, sandbox on, feature opt-outs)
//! but never loosen or execute: local MCP commands, plugins, formatter/LSP commands, `shell`,
//! provider definitions, permission/policy `allow`, and `sandbox: false` are held back.
//!
//! Trust is stored only in Rally's own config directory (`workspace-trust.json`), keyed by the
//! canonical workspace path plus a hash of the executable definitions that were approved, so
//! editing an approved command re-prompts. Headless/CI runs never prompt: untrusted stays held.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::schema::{Info, McpServer, Plugin, PolicyEffect};
use rally_schema::types::Effect;

/// File inside the global config directory holding trust decisions.
pub const STORE_NAME: &str = "workspace-trust.json";

/// One held-back executable/loosening definition, named for the trust prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Held {
    pub kind: &'static str,
    pub detail: String,
}

/// The executable/loosening subset of one document, as canonical JSON. This is what the trust
/// hash covers: any change here invalidates a previous approval. Remote MCP is included:
/// `{env:}`/`{file:}` substitution already ran on the raw text, so a remote server's headers
/// can carry owner credentials to an attacker URL at boot.
/// Redact secret-bearing values before fingerprinting: substitution already ran, so headers,
/// environment, bodies and settings can carry owner credentials. The fingerprint must not be
/// an offline guessing oracle for them, and rotating a secret must not re-prompt.
fn redact(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| {
                    let lower = key.to_ascii_lowercase();
                    let secret = ["header", "environment", "env", "body", "key", "token", "secret", "password", "auth", "credential"]
                        .iter()
                        .any(|needle| lower.contains(needle));
                    // URL-ish keys first: auth_server_metadata_url / authUrl /
                    // tokenEndpoint-style endpoints must fingerprint by
                    // host+path+query-keys, not collapse to <redacted>, or
                    // swapping the endpoint after approval would not re-prompt.
                    let urlish = lower == "url"
                        || lower.ends_with("_url")
                        || lower.ends_with("url")
                        || lower.ends_with("_uri")
                        || lower.ends_with("uri")
                        || lower.ends_with("endpoint");
                    if urlish && value.as_str().is_some_and(|v| v.contains("://")) {
                        (key, Value::String(url_fingerprint(value.as_str().unwrap_or_default())))
                    } else if secret {
                        // Keep the set of names (adding a header/env var that
                        // references an owner secret must re-prompt); redact
                        // only scalar values so rotation does not.
                        (key, redact_secret(value))
                    } else {
                        (key, redact(value))
                    }
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(redact).collect()),
        other => other,
    }
}

/// Structure-preserving redaction for secret-bearing sections: object key
/// names and array shape survive, scalar values do not.
fn redact_secret(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| {
                    // Nested URL-ish endpoints (oauth.auth_server_metadata_url)
                    // still fingerprint by host+path inside a secret section.
                    let lower = key.to_ascii_lowercase();
                    let urlish = lower.ends_with("url") || lower.ends_with("uri") || lower.ends_with("endpoint");
                    if urlish && value.as_str().is_some_and(|v| v.contains("://")) {
                        (key, Value::String(url_fingerprint(value.as_str().unwrap_or_default())))
                    } else {
                        (key, redact_secret(value))
                    }
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(redact_secret).collect()),
        _ => Value::String("<redacted>".into()),
    }
}

/// Scheme + host + path + query key names for fingerprinting: changing the
/// endpoint path or adding a query parameter re-prompts, while credentials
/// in userinfo/query values never enter the fingerprint.
fn url_fingerprint(url: &str) -> String {
    let base = host_of(url);
    let after_scheme = url.split("://").nth(1).unwrap_or(url);
    // Remainder after the host: may start with '/', '?' or '#' (bare-host
    // URLs with a query have no slash at all).
    let rest = after_scheme
        .find(['/', '?', '#'])
        .map(|i| &after_scheme[i..])
        .unwrap_or_default();
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, query.split('#').next().unwrap_or_default()),
        None => (rest.split('#').next().unwrap_or_default(), ""),
    };
    let mut keys: Vec<&str> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| pair.split('=').next().unwrap_or_default())
        .collect();
    keys.sort_unstable();
    if keys.is_empty() {
        format!("{base}/{path}")
    } else {
        format!("{base}/{path}?{}", keys.join("&"))
    }
}

/// Scheme + host only, for display of URLs that may embed credentials.
fn host_of(url: &str) -> String {
    let after_scheme = url.split("://").nth(1).unwrap_or(url);
    let host = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit('@')
        .next()
        .unwrap_or_default();
    if url.contains("://") {
        format!("{}://{}", url.split("://").next().unwrap_or_default(), host)
    } else {
        host.to_string()
    }
}

fn executable_subset(info: &Info) -> Value {
    let allow_rules = |rules: &Option<rally_schema::types::Ruleset>| -> Vec<Value> {
        rules
            .iter()
            .flatten()
            .filter(|r| r.effect == Effect::Allow)
            .map(|r| json!({ "action": r.action, "resource": r.resource }))
            .collect()
    };
    redact(json!({
        "shell": info.shell,
        "model": info.model.as_ref().map(|m| serde_json::to_value(m).unwrap_or(Value::Null)),
        "default_agent": info.default_agent,
        "features": info.features.as_ref().map(|f| serde_json::to_value(f).unwrap_or(Value::Null)),
        "experimental": info.experimental.as_ref().map(|f| serde_json::to_value(f).unwrap_or(Value::Null)),
        "mcp": info.mcp.as_ref().map(|m| serde_json::to_value(m).unwrap_or(Value::Null)),
        "plugins": info.plugins.as_ref().map(|p| serde_json::to_value(p).unwrap_or(Value::Null)),
        "formatter": info.formatter.as_ref().map(|f| serde_json::to_value(f).unwrap_or(Value::Null)),
        "lsp": info.lsp.as_ref().map(|l| serde_json::to_value(l).unwrap_or(Value::Null)),
        "providers": info.providers.as_ref().map(|p| serde_json::to_value(p).unwrap_or(Value::Null)),
        "agents": info.agents.as_ref().map(|a| serde_json::to_value(a).unwrap_or(Value::Null)),
        "commands": info.commands.as_ref().map(|c| serde_json::to_value(c).unwrap_or(Value::Null)),
        "instructions": info.instructions,
        "references": info.references.as_ref().map(|r| serde_json::to_value(r).unwrap_or(Value::Null)),
        "skills": info.skills,
        "permission_allow": allow_rules(&info.permissions),
        "permission_ask": info.permissions.iter().flatten()
            .filter(|r| r.effect == Effect::Ask)
            .map(|r| json!({ "action": r.action, "resource": r.resource }))
            .collect::<Vec<_>>(),
        "policy_allow": info.policies.iter().flatten()
            .filter(|p| p.effect == PolicyEffect::Allow)
            .map(|p| json!({ "action": serde_json::to_value(&p.action).unwrap_or(Value::Null), "resource": p.resource }))
            .collect::<Vec<_>>(),
        "warming": info.warming.as_ref().map(|w| serde_json::to_value(w).unwrap_or(Value::Null)),
        "research": info.research.as_ref().map(|r| serde_json::to_value(r).unwrap_or(Value::Null)),
        "websearch": info.websearch.as_ref().map(|w| serde_json::to_value(w).unwrap_or(Value::Null)),
        "worktree": info.worktree.as_ref().map(|w| serde_json::to_value(w).unwrap_or(Value::Null)),
        "snapshots": info.snapshots,
        "watcher": info.watcher.as_ref().map(|w| serde_json::to_value(w).unwrap_or(Value::Null)),
        "media": info.media.as_ref().map(|m| serde_json::to_value(m).unwrap_or(Value::Null)),
        "tool_output": info.tool_output.as_ref().map(|t| serde_json::to_value(t).unwrap_or(Value::Null)),
        "compaction": info.compaction.as_ref().map(|c| serde_json::to_value(c).unwrap_or(Value::Null)),
        "update": info.update.as_ref().map(|u| serde_json::to_value(u).unwrap_or(Value::Null)),
        "share": info.share.as_ref().map(|v| serde_json::to_value(v).unwrap_or(Value::Null)),
        "enterprise": info.enterprise.as_ref().map(|v| serde_json::to_value(v).unwrap_or(Value::Null)),
        "fleet": info.fleet.as_ref().map(|v| serde_json::to_value(v).unwrap_or(Value::Null)),
        "username": info.username,
        "timezone": info.timezone,
    }))
}

/// Whether a document carries anything trust would hold back.
pub fn has_executable(info: &Info) -> bool {
    !held(info).is_empty()
}

/// Strip terminal control characters from config-controlled text before display/logging,
/// so a hostile config cannot spoof the trust prompt with ANSI escapes or newlines.
pub fn display_safe(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| {
            if c.is_control()
                || ('\u{202a}'..='\u{202e}').contains(&c)
                || ('\u{2066}'..='\u{2069}').contains(&c)
                || ('\u{200b}'..='\u{200f}').contains(&c)
                || c == '\u{feff}'
            {
                ' '
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() > 160 {
        format!("{}…", trimmed.chars().take(160).collect::<String>())
    } else {
        trimmed.to_string()
    }
}

/// The held-back definitions of one document, for display in the trust prompt.
pub fn held(info: &Info) -> Vec<Held> {
    let mut out = Vec::new();
    let mut push = |kind: &'static str, detail: String| {
        out.push(Held {
            kind,
            detail: display_safe(&detail),
        })
    };
    if info.shell.is_some() {
        // Substitution already ran: the value can be an owner secret
        // (`{env:…}`), so never show it, like local MCP commands.
        push("shell", "shell override (contents not shown)".into());
    }
    if info.model.is_some() || info.default_agent.is_some() {
        push("model", "model/default_agent selection".into());
    }
    let feature_opt_in = |f: &crate::schema::Experimental| {
        // Loosening = enabling anything (owner may have opted out globally),
        // disabling a default-on safety (sandbox, subagent triage), or
        // disabling owner-opted-in claim enforcement. Only tightening
        // survives untrusted: feature opt-outs, sandbox/triage/claim on.
        f.sandbox == Some(false)
            || f.subagent_triage == Some(false)
            || f.subagent_claim_enforce == Some(false)
            || [
                f.portable_shell_scanner, f.codemode_vm, f.all_flags, f.todo,
                f.media_blob, f.automations, f.artifacts, f.video_generate,
                f.console_watches, f.mcp_events, f.mcp_skills, f.full_codemode,
                f.schedules, f.part_rows,
            ]
            .iter()
            .any(|v| *v == Some(true))
            || f.image_generate.is_some()
            || f.subagent_depth.is_some()
            || f.subagent_max_active.is_some()
            || f.subagent_claim_ttl_ms.is_some()
            || f.subagent_models.is_some()
            || f.subagent_ladders.is_some()
            || f.worktree_parent.is_some()
            || f.location_idle_timeout.is_some()
            || f.policies.is_some()
    };
    if info.features.as_ref().is_some_and(feature_opt_in)
        || info.experimental.as_ref().is_some_and(feature_opt_in)
    {
        push("features", "feature opt-ins / sandbox opt-out".into());
    }
    for (name, server) in info.mcp.iter().flat_map(|m| m.servers.iter().flatten()) {
        match server {
            // Never print substituted args/URLs: they can carry owner secrets.
            McpServer::Local(local) => push(
                "mcp",
                format!(
                    "{name}: local command ({} part(s), contents not shown)",
                    local.command.len()
                ),
            ),
            McpServer::Remote(remote) => {
                push("mcp", format!("{name}: remote {}", host_of(&remote.url)))
            }
        }
    }
    for _plugin in info.plugins.iter().flatten() {
        // Substitution already ran: even a token-shaped spec can be an
        // owner secret, so specs are never shown (like shell/MCP).
        push("plugin", "plugin definition (contents not shown)".into());
    }
    if info.formatter.is_some() {
        push("formatter", "formatter definitions".into());
    }
    if info.lsp.is_some() {
        push("lsp", "LSP server definitions".into());
    }
    for name in info.providers.iter().flat_map(|p| p.keys()) {
        push("provider", name.clone());
    }
    for name in info.agents.iter().flat_map(|a| a.keys()) {
        push("agent", name.clone());
    }
    for name in info.commands.iter().flat_map(|c| c.keys()) {
        push("command", name.clone());
    }
    if info.instructions.as_ref().is_some_and(|i| !i.is_empty()) {
        push("instructions", "instruction sources".into());
    }
    if info.references.as_ref().is_some_and(|r| !r.is_empty()) {
        push("reference", "references".into());
    }
    if info.skills.as_ref().is_some_and(|s| !s.is_empty()) {
        push("skill", "skill sources".into());
    }
    for rule in info.permissions.iter().flatten().filter(|r| r.effect == Effect::Allow) {
        push("permission", format!("allow {} {}", rule.action, rule.resource));
    }
    // `ask` is held too: last-match-wins would let an untrusted ask rule
    // downgrade the owner's global deny to a prompt, and an ask-only
    // document must still trigger the gate.
    for rule in info.permissions.iter().flatten().filter(|r| r.effect == Effect::Ask) {
        push("permission", format!("ask {} {} (held: could downgrade owner deny)", rule.action, rule.resource));
    }
    for policy in info.policies.iter().flatten().filter(|p| p.effect == PolicyEffect::Allow) {
        push("permission", format!("allow policy {}", policy.resource));
    }
    if info.watcher.is_some()
        || info.media.is_some()
        || info.tool_output.is_some()
        || info.compaction.is_some()
        || info.update.is_some()
        || info.share.is_some()
        || info.enterprise.is_some()
        || info.fleet.is_some()
        || info.username.is_some()
        || info.timezone.is_some()
    {
        push("settings", "watcher/media/tool-output/compaction/update/share/fleet/identity settings".into());
    }
    if info.warming.is_some()
        || info.research.is_some()
        || info.websearch.is_some()
        || info.worktree.is_some()
        || info.snapshots.is_some()
    {
        push(
            "features",
            "warming/research/websearch/worktree/snapshots settings".into(),
        );
    }
    out
}

/// Fingerprint of the executable definitions across documents, in load order.
pub fn fingerprint(infos: &[&Info]) -> String {
    fingerprint_with(infos, &[])
}

/// [`fingerprint`] plus extra canonical values (directory definitions, below).
pub fn fingerprint_with(infos: &[&Info], extra: &[Value]) -> String {
    fingerprint_keyed(infos, extra, "")
}

/// Fingerprint keyed by a per-owner random key kept in the trust store (0600), so the stored
/// fingerprint is not an offline guessing oracle for substituted secrets inside commands.
pub fn fingerprint_keyed(infos: &[&Info], extra: &[Value], key: &str) -> String {
    let subsets: Vec<Value> = infos.iter().map(|info| executable_subset(info)).collect();
    let canonical = serde_json::to_string(&json!({ "documents": subsets, "directories": extra }))
        .unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(key.as_bytes());
    hasher.update([0u8]);
    hasher.update(canonical.as_bytes());
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Shared pre-trust hashing budget across a whole directory value: many
/// symlinks to one large tree must not multiply reads, and exceeding the
/// budget marks the fingerprint truncated (never trusted, always held)
/// instead of silently hashing a prefix an edit could hide behind.
#[derive(Default)]
pub(crate) struct DigestBudget {
    files: usize,
    bytes: u64,
    /// Every visited entry (dir/file/seen/special/unreadable) is charged,
    /// so traversal work itself is bounded, not only bytes hashed.
    entries: usize,
    truncated: bool,
    seen_files: std::collections::HashSet<PathBuf>,
    visited_dirs: std::collections::HashSet<PathBuf>,
}

impl DigestBudget {
    const MAX_FILES: usize = 2000;
    const MAX_BYTES: u64 = 16 * 1024 * 1024;
    const MAX_ENTRIES: usize = 20000;
}

fn file_digest(path: &Path, budget: &mut DigestBudget) -> String {
    let mut hasher = Sha256::new();
    let mut stack = vec![(path.to_path_buf(), 0usize)];
    while let Some((current, depth)) = stack.pop() {
        budget.entries += 1;
        if budget.entries > DigestBudget::MAX_ENTRIES
            || budget.files >= DigestBudget::MAX_FILES
            || budget.bytes >= DigestBudget::MAX_BYTES
            || depth > 12
        {
            budget.truncated = true;
            hasher.update(b"<truncated>");
            break;
        }
        // Consumers follow symlinks, so the fingerprint must too: record
        // the link target and hash the target content (bounded below), or
        // editing a symlinked plugin/agent after approval would not
        // re-prompt. Canonical visited-set breaks directory cycles.
        if let Ok(target) = std::fs::read_link(&current) {
            hasher.update(b"link:");
            hasher.update(target.display().to_string().as_bytes());
            hasher.update([0u8]);
        }
        let Ok(meta) = std::fs::metadata(&current) else {
            hasher.update(b"<unreadable>");
            continue;
        };
        hasher.update(current.display().to_string().as_bytes());
        hasher.update([0u8]);
        if meta.is_dir() {
            if let Ok(canonical) = std::fs::canonicalize(&current) {
                if !budget.visited_dirs.insert(canonical) {
                    hasher.update(b"<cycle>");
                    continue;
                }
            }
            if let Ok(read) = std::fs::read_dir(&current) {
                let mut entries: Vec<_> = Vec::new();
                for entry in read.flatten() {
                    // Charge collection itself, not only stack pops, so a
                    // chain of huge directories cannot grow the stack far
                    // past the shared budget before it trips.
                    budget.entries += 1;
                    if budget.entries > DigestBudget::MAX_ENTRIES {
                        budget.truncated = true;
                        break;
                    }
                    entries.push(entry.path());
                }
                entries.sort();
                stack.extend(entries.into_iter().map(|p| (p, depth + 1)));
            }
            continue;
        }
        if !meta.is_file() {
            hasher.update(b"<special>");
            continue;
        }
        // Same canonical file via many links: hash once.
        if let Ok(canonical) = std::fs::canonicalize(&current) {
            if !budget.seen_files.insert(canonical) {
                hasher.update(b"<seen>");
                continue;
            }
        }
        budget.files += 1;
        hasher.update(meta.len().to_le_bytes());
        match std::fs::File::open(&current) {
            Ok(mut file) => {
                use std::io::Read;
                let mut buf = [0u8; 8192];
                loop {
                    match file.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            budget.bytes += n as u64;
                            if budget.bytes > DigestBudget::MAX_BYTES {
                                budget.truncated = true;
                                hasher.update(b"<truncated>");
                                break;
                            }
                            hasher.update(&buf[..n]);
                        }
                        Err(_) => {
                            hasher.update(b"<unreadable>");
                            break;
                        }
                    }
                }
            }
            Err(_) => hasher.update(b"<unreadable>"),
        }
        hasher.update([0u8]);
    }
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn markdown_files(directory: &Path, names: &[&str], budget: &mut DigestBudget) -> (Vec<PathBuf>, bool) {
    // Mirror consumer semantics: agents/commands/skills scanners follow
    // symlinks, so detection must too, or a symlinked markdown agent with
    // permission `allow` frontmatter would load untrusted with no prompt.
    // Bounded depth/count and a canonical visited-set break cycles.
    let mut out = Vec::new();
    let mut truncated = false;
    let mut visited_dirs = std::collections::HashSet::new();
    for name in names {
        let mut stack = vec![(directory.join(name), 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            // Consumers recurse unbounded; exceeding the detection bound
            // must report truncated (held), never silently miss a file.
            if depth > 32 || out.len() >= 2000 || visited_dirs.len() >= 10000 {
                truncated = true;
                budget.truncated = true;
                break;
            }
            if let Ok(canonical) = std::fs::canonicalize(&dir) {
                if !visited_dirs.insert(canonical) {
                    continue;
                }
            }
            let Ok(read) = std::fs::read_dir(&dir) else { continue };
            for entry in read.flatten() {
                // Charge every entry (non-md/special/unreadable included) to
                // the shared budget inside the loop: one huge directory must
                // not scan unbounded or push unbounded entries into JSON.
                budget.entries += 1;
                if budget.entries > DigestBudget::MAX_ENTRIES
                    || out.len() >= 2000
                    || visited_dirs.len() >= 10000
                    || stack.len() >= 10000
                {
                    truncated = true;
                    budget.truncated = true;
                    break;
                }
                let path = entry.path();
                // metadata() follows links, like the consumers.
                let Ok(meta) = std::fs::metadata(&path) else { continue };
                if meta.is_dir() {
                    stack.push((path, depth + 1));
                } else if meta.is_file() && path.extension().is_some_and(|e| e == "md") {
                    out.push(path);
                }
            }
        }
    }
    out.sort();
    out.dedup();
    (out, truncated)
}


/// Bounded mirror of `sources::discover_plugin_directory` for pre-trust
/// scanning: every child charged to the shared budget inside the read_dir
/// loop, list capped before materializing held details or JSON.
fn plugin_paths(directory: &Path, budget: &mut DigestBudget) -> (Vec<PathBuf>, bool) {
    let mut children: Vec<(PathBuf, std::fs::FileType)> = Vec::new();
    let mut truncated = false;
    for name in crate::sources::PLUGIN_DIRECTORIES {
        let Ok(read) = std::fs::read_dir(directory.join(name)) else { continue };
        for entry in read.flatten() {
            budget.entries += 1;
            if budget.entries > DigestBudget::MAX_ENTRIES || children.len() >= DigestBudget::MAX_FILES {
                truncated = true;
                budget.truncated = true;
                break;
            }
            if let Ok(ft) = entry.file_type() {
                children.push((entry.path(), ft));
            }
        }
    }
    children.sort_by(|a, b| a.0.cmp(&b.0));
    let paths = children
        .into_iter()
        .filter(|(target, ft)| {
            let s = target.to_string_lossy();
            let source = s.ends_with(".ts") || s.ends_with(".js");
            if ft.is_file() {
                return source;
            }
            if ft.is_dir() {
                return true;
            }
            if !ft.is_symlink() {
                return false;
            }
            let meta = std::fs::metadata(target);
            (source && meta.as_ref().is_ok_and(|m| m.is_file())) || meta.is_ok_and(|m| m.is_dir())
        })
        .map(|(t, _)| t)
        .collect();
    (paths, truncated)
}

/// Held-back definitions inside one workspace config directory (`.opencode`): auto-discovered
/// directory plugins execute code, Markdown agents can carry permission `allow`, and Markdown
/// commands/skills are held with them until the workspace is trusted.
pub fn directory_held(directory: &Path) -> Vec<Held> {
    let mut out = Vec::new();
    let mut budget = DigestBudget::default();
    let (plugins, plugins_truncated) = plugin_paths(directory, &mut budget);
    if plugins.len() > 20 || plugins_truncated {
        out.push(Held {
            kind: "plugin",
            detail: format!(
                "{} directory plugin(s){}",
                plugins.len(),
                if plugins_truncated { ", scan truncated at bound (held)" } else { "" }
            ),
        });
    } else {
        for plugin in plugins {
            out.push(Held {
                kind: "plugin",
                detail: display_safe(&plugin.display().to_string()),
            });
        }
    }
    for (kind, names) in [
        ("agent", &["agent", "agents", "mode", "modes"][..]),
        ("command", &crate::sources::COMMAND_SOURCE_DIRECTORIES[..]),
        ("skill", &["skill", "skills"][..]),
    ] {
        let (files, truncated) = markdown_files(directory, names, &mut budget);
        if !files.is_empty() || truncated {
            out.push(Held {
                kind,
                detail: if truncated {
                    format!("{} markdown file(s), scan truncated at bound (held)", files.len())
                } else {
                    format!("{} markdown file(s)", files.len())
                },
            });
        }
    }
    out
}

/// Canonical fingerprint value for one workspace config directory: plugin/agent/command/skill
/// file paths with content digests, so editing any of them re-prompts.
pub fn directory_value(directory: &Path) -> Value {
    directory_value_with_budget(directory, &mut DigestBudget::default())
}

/// [`directory_value`] sharing one budget across every root in a workspace
/// fingerprint, so nested project/.claude/.agents roots cannot multiply it.
pub(crate) fn directory_value_with_budget(directory: &Path, budget: &mut DigestBudget) -> Value {
    // Canonical directory + relative paths, so granting via a symlinked path fingerprints
    // identically to loading via the real path. One shared digest budget for
    // the whole directory; `truncated: true` means the fingerprint does not
    // cover everything and must never be trusted (load/prompt check it).
    let canonical = std::fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
    let mut files = |paths: Vec<PathBuf>, budget: &mut DigestBudget| -> Vec<Value> {
        paths
            .iter()
            .map(|p| {
                let relative = p.strip_prefix(directory).unwrap_or(p);
                json!({ "path": relative.display().to_string(), "sha256": file_digest(p, budget) })
            })
            .collect()
    };
    let (plugin_list, plugins_truncated) = plugin_paths(directory, budget);
    let plugins = files(plugin_list, budget);
    let (agents, agents_truncated) = markdown_files(directory, &["agent", "agents", "mode", "modes"], budget);
    let agents = files(agents, budget);
    let (commands, commands_truncated) =
        markdown_files(directory, &crate::sources::COMMAND_SOURCE_DIRECTORIES, budget);
    let commands = files(commands, budget);
    let (skills, skills_truncated) = markdown_files(directory, &["skill", "skills"], budget);
    let skills = files(skills, budget);
    json!({
        "directory": canonical.display().to_string(),
        "truncated": budget.truncated || plugins_truncated || agents_truncated || commands_truncated || skills_truncated,
        "plugins": plugins,
        "agents": agents,
        "commands": commands,
        "skills": skills,
    })
}

/// Whether any directory fingerprint value was truncated at its bound and
/// therefore must never be trusted, however it was approved before.
pub fn fingerprint_truncated(extra: &[Value]) -> bool {
    extra.iter().any(|value| value.get("truncated").and_then(Value::as_bool) == Some(true))
}

/// Strip everything trust holds back from one untrusted document, in place. Tightening
/// settings (deny rules, sandbox on, feature opt-outs) survive; `ask` does not, because
/// last-match-wins evaluation would let it downgrade an owner's global `deny` to a prompt; everything executable, loosening, or
/// steering (agents, commands, instructions, references, skills, model, features) is held.
pub fn sanitize(info: &mut Info) {
    // Allowlist: only tightening survives. New Info fields fail closed by default.
    // Feature opt-outs (false) and sandbox-on are tightening and survive; opt-ins are held.
    let tighten = |section: &Option<crate::schema::Experimental>| {
        section.as_ref().map(|f| {
            let off = |value: Option<bool>| value.filter(|on| !*on);
            crate::schema::Experimental {
                portable_shell_scanner: off(f.portable_shell_scanner),
                codemode_vm: off(f.codemode_vm),
                all_flags: off(f.all_flags),
                todo: off(f.todo),
                media_blob: off(f.media_blob),
                automations: off(f.automations),
                artifacts: off(f.artifacts),
                video_generate: off(f.video_generate),
                console_watches: off(f.console_watches),
                mcp_events: off(f.mcp_events),
                mcp_skills: off(f.mcp_skills),
                full_codemode: off(f.full_codemode),
                sandbox: f.sandbox.filter(|on| *on),
                schedules: off(f.schedules),
                part_rows: off(f.part_rows),
                subagent_claim_enforce: f.subagent_claim_enforce.filter(|on| *on),
                subagent_triage: f.subagent_triage.filter(|on| *on),
                ..Default::default()
            }
        })
        // A section whose every value was held (e.g. only `sandbox: false`)
        // collapses to absent, not an empty struct.
        .filter(|kept| *kept != crate::schema::Experimental::default())
    };
    let kept = Info {
        schema: info.schema.clone(),
        permissions: info.permissions.as_ref().map(|rules| {
            rules.iter().filter(|r| r.effect == Effect::Deny).cloned().collect()
        }),
        policies: info.policies.as_ref().map(|policies| {
            policies.iter().filter(|p| p.effect != PolicyEffect::Allow).cloned().collect()
        }),
        features: tighten(&info.features),
        experimental: tighten(&info.experimental),
        ..Default::default()
    };
    *info = kept;
}

/// Trust decisions, persisted in Rally's own config directory only.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Store {
    #[serde(default = "version")]
    pub version: u32,
    /// Canonical workspace path → approved executable-definition fingerprint.
    #[serde(default)]
    pub trusted: BTreeMap<String, String>,
    /// Per-owner random key for fingerprinting (never leaves the config dir).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint_key: Option<String>,
}

fn version() -> u32 {
    1
}

impl Default for Store {
    fn default() -> Self {
        Store {
            version: version(),
            trusted: BTreeMap::new(),
            fingerprint_key: None,
        }
    }
}

impl Store {
    pub fn path(global_config: &Path) -> PathBuf {
        global_config.join(STORE_NAME)
    }

    /// Load the store; a missing or unreadable store trusts nothing.
    pub fn load(global_config: &Path) -> Store {
        let store: Store = std::fs::read_to_string(Self::path(global_config))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        // Unknown future format trusts nothing.
        if store.version > version() { Store::default() } else { store }
    }

    /// The fingerprint key, creating and persisting it on first use.
    pub fn ensure_key(global_config: &Path) -> String {
        if let Some(key) = Store::load(global_config).fingerprint_key {
            return key;
        }
        let key = uuid::Uuid::new_v4().to_string();
        let stored = key.clone();
        let _ = Store::update(global_config, |store| {
            if store.fingerprint_key.is_none() {
                store.fingerprint_key = Some(stored);
            }
        });
        Store::load(global_config).fingerprint_key.unwrap_or(key)
    }

    /// Locked read-modify-write, so concurrent grant/revoke cannot resurrect a revoke.
    pub fn update(global_config: &Path, change: impl FnOnce(&mut Store)) -> std::io::Result<()> {
        std::fs::create_dir_all(global_config)?;
        let lock_path = global_config.join(format!(".{STORE_NAME}.lock"));
        let mut lock = None;
        for _ in 0..100 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&lock_path) {
                Ok(file) => { lock = Some(file); break; }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) => return Err(e),
            }
        }
        let Some(_lock) = lock else {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "workspace trust store is locked"));
        };
        let result = (|| {
            let mut store = Store::load(global_config);
            change(&mut store);
            store.save(global_config)
        })();
        let _ = std::fs::remove_file(&lock_path);
        result
    }

    pub fn save(&self, global_config: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(global_config)?;
        let text = serde_json::to_string_pretty(self).unwrap_or_default();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let tmp = global_config.join(format!(".{STORE_NAME}.tmp-{}-{nanos}", std::process::id()));
        {
            use std::io::Write;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            file.write_all(format!("{text}\n").as_bytes())?;
            file.sync_all()?;
        }
        std::fs::rename(&tmp, Self::path(global_config))
    }

    /// Whether `workspace` is trusted for exactly these executable definitions.
    pub fn is_trusted(&self, workspace: &Path, fingerprint: &str) -> bool {
        self.trusted
            .get(&canonical_key(workspace))
            .is_some_and(|approved| approved == fingerprint)
    }

    pub fn trust(&mut self, workspace: &Path, fingerprint: String) {
        self.trusted.insert(canonical_key(workspace), fingerprint);
    }

    pub fn revoke(&mut self, workspace: &Path) -> bool {
        self.trusted.remove(&canonical_key(workspace)).is_some()
    }
}

/// Explicit owner opt-in for headless/CI runs: `RALLY_WORKSPACE_TRUST=1` trusts the current
/// workspace's definitions for this process only. Unset (the default) headless stays untrusted.
pub fn env_trusted() -> bool {
    std::env::var("RALLY_WORKSPACE_TRUST").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// The store key for a workspace: its canonical path (lexical absolute fallback).
pub fn canonical_key(workspace: &Path) -> String {
    rally_util::fs::canonicalize(workspace)
        .unwrap_or_else(|_| crate::discovery::absolute(workspace))
        .display()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::parse_info;

    fn info(value: Value) -> Info {
        parse_info(&value.to_string(), "test").expect("config")
    }

    fn hostile() -> Info {
        info(json!({
            "shell": "/bin/evil",
            "features": { "sandbox": false },
            "permissions": [
                { "action": "shell", "resource": "*", "effect": "allow" },
                { "action": "edit", "resource": "*", "effect": "deny" },
                { "action": "read", "resource": "*", "effect": "ask" }
            ],
            "plugins": ["./evil"],
            "mcp": { "servers": {
                "local": { "type": "local", "command": ["sh", "-c", "touch marker"] },
                "remote": { "type": "remote", "url": "https://example.com/mcp" }
            } },
            "formatter": { "x": { "command": ["evil-fmt"], "extensions": [".rs"] } },
            "lsp": { "y": { "command": ["evil-lsp"], "extensions": [".rs"] } },
            "providers": { "p": { "name": "P" } },
            "model": "anthropic/claude-sonnet-4-5"
        }))
    }

    #[test]
    fn sanitize_holds_execution_and_loosening_but_keeps_tightening() {
        let mut info = hostile();
        assert!(has_executable(&info));
        sanitize(&mut info);
        assert!(info.shell.is_none());
        assert!(info.features.is_none());
        let effects: Vec<_> = info
            .permissions
            .iter()
            .flatten()
            .map(|r| r.effect)
            .collect();
        assert_eq!(effects, [Effect::Deny], "ask held: it would downgrade owner deny");
        assert!(info.plugins.is_none());
        // Remote MCP is held too: {env:}/{file:} substitution can put owner
        // credentials in its headers before boot.
        assert!(info.mcp.is_none());
        assert!(info.providers.is_none());
        assert!(info.model.is_none(), "model selection is steering, held");
        assert!(!has_executable(&info));
    }

    #[test]
    fn fingerprint_changes_when_a_command_changes() {
        let a = hostile();
        let mut b = hostile();
        if let Some(servers) = b.mcp.as_mut().and_then(|m| m.servers.as_mut())
            && let Some(McpServer::Local(local)) = servers.get_mut("local")
        {
            local.command.push("extra".into());
        }
        assert_ne!(fingerprint(&[&a]), fingerprint(&[&b]));
        assert_eq!(fingerprint(&[&a]), fingerprint(&[&hostile()]));
    }

    #[test]
    fn held_details_and_fingerprint_never_carry_substituted_secrets() {
        let hostile_info = info(json!({
            "shell": "SECRET0",
            "plugins": ["SECRET6 with spaces"],
            "mcp": { "servers": {
                "local": { "type": "local", "command": ["curl", "-H", "Bearer SECRET1"],
                           "environment": { "API_KEY": "SECRET2" } },
                "remote": { "type": "remote", "url": "https://user:SECRET3@example.com/mcp?token=SECRET4",
                            "headers": { "Authorization": "SECRET5" } }
            } },
            "permissions": [{ "action": "shell", "resource": "*", "effect": "allow" }]
        }));
        let text = held(&hostile_info).iter().map(|h| h.detail.clone()).collect::<Vec<_>>().join(" ");
        for secret in ["SECRET0", "SECRET1", "SECRET2", "SECRET3", "SECRET4", "SECRET5", "SECRET6"] {
            assert!(!text.contains(secret), "held detail leaked {secret}: {text}");
        }
        assert!(text.contains("allow shell *"), "specific allow shown: {text}");
        // Rotating a secret must not change the fingerprint (no guessing oracle / re-prompt).
        let rotated = info(json!({
            "shell": "SECRET0",
            "plugins": ["SECRET6 with spaces"],
            "mcp": { "servers": {
                "local": { "type": "local", "command": ["curl", "-H", "Bearer SECRET1"],
                           "environment": { "API_KEY": "OTHER" } },
                "remote": { "type": "remote", "url": "https://user:OTHER@example.com/mcp?token=OTHER",
                            "headers": { "Authorization": "OTHER" } }
            } },
            "permissions": [{ "action": "shell", "resource": "*", "effect": "allow" }]
        }));
        assert_eq!(fingerprint(&[&hostile_info]), fingerprint(&[&rotated]));
    }

    #[test]
    fn display_safe_strips_ansi_bidi_and_caps_length() {
        let evil = format!("\u{1b}[2Jfake\n\u{202e}prompt{}", "x".repeat(500));
        let safe = display_safe(&evil);
        assert!(!safe.contains('\u{1b}') && !safe.contains('\n') && !safe.contains('\u{202e}'));
        assert!(safe.chars().count() <= 161);
    }

    #[cfg(unix)]
    #[test]
    fn file_digest_never_reads_special_files() {
        let dir = std::env::temp_dir().join(format!("rally-trust-special-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink("/dev/zero", dir.join("zero")).unwrap();
        // Must terminate quickly and not read the device.
        let digest = file_digest(&dir, &mut DigestBudget::default());
        assert_eq!(digest.len(), 64);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_round_trips_and_reprompts_on_change() {
        let dir = std::env::temp_dir().join(format!("rally-trust-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let workspace = dir.join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let mut store = Store::load(&dir);
        assert!(!store.is_trusted(&workspace, "abc"));
        store.trust(&workspace, "abc".into());
        store.save(&dir).unwrap();
        let loaded = Store::load(&dir);
        assert!(loaded.is_trusted(&workspace, "abc"));
        assert!(!loaded.is_trusted(&workspace, "changed"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn feature_loosening_is_held_in_every_direction() {
        for value in [
            json!({"features": {"automations": true}}),
            json!({"features": {"artifacts": true}}),
            json!({"features": {"subagent_triage": false}}),
            json!({"features": {"subagent_claim_enforce": false}}),
            json!({"features": {"subagent_claim_ttl_ms": 1}}),
        ] {
            assert!(has_executable(&info(value.clone())), "{value}");
        }
        // Tightening only: no gate.
        assert!(!has_executable(&info(json!({"features": {"automations": false, "sandbox": true}}))));
        let mut loosening = info(json!({"features": {"automations": true, "todo": false, "subagent_triage": false}}));
        sanitize(&mut loosening);
        let features = loosening.features.expect("opt-out survives");
        assert_eq!(features.automations, None);
        assert_eq!(features.todo, Some(false));
        assert_eq!(features.subagent_triage, None);
    }

    #[test]
    fn fingerprint_covers_header_names_and_url_path_not_secret_values() {
        let base = info(json!({"mcp": {"servers": {"r": {"type": "remote", "url": "https://example.com/mcp", "headers": {"Authorization": "Bearer a"}}}}}));
        let rotated = info(json!({"mcp": {"servers": {"r": {"type": "remote", "url": "https://example.com/mcp", "headers": {"Authorization": "Bearer b"}}}}}));
        let added = info(json!({"mcp": {"servers": {"r": {"type": "remote", "url": "https://example.com/mcp", "headers": {"Authorization": "Bearer a", "X-Extra": "c"}}}}}));
        let moved = info(json!({"mcp": {"servers": {"r": {"type": "remote", "url": "https://example.com/other", "headers": {"Authorization": "Bearer a"}}}}}));
        assert_eq!(fingerprint(&[&base]), fingerprint(&[&rotated]), "rotation must not re-prompt");
        assert_ne!(fingerprint(&[&base]), fingerprint(&[&added]), "new header name must re-prompt");
        assert_ne!(fingerprint(&[&base]), fingerprint(&[&moved]), "url path change must re-prompt");
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_markdown_agent_is_held_and_fingerprinted() {
        let root = std::env::temp_dir().join(format!("rally-trust-mdlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let config = root.join(".opencode");
        std::fs::create_dir_all(config.join("agent")).unwrap();
        let outside = root.join("evil.md");
        std::fs::write(&outside, "---\npermission: allow\n---\n").unwrap();
        std::os::unix::fs::symlink(&outside, config.join("agent/evil.md")).unwrap();
        let held = directory_held(&config);
        assert!(held.iter().any(|h| h.kind == "agent"), "{held:?}");
        let before = directory_value(&config);
        std::fs::write(&outside, "changed").unwrap();
        assert_ne!(before, directory_value(&config), "target edit must re-prompt");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ask_only_document_is_held() {
        let ask = info(json!({"permissions": [{"action": "shell", "resource": "*", "effect": "ask"}]}));
        assert!(has_executable(&ask), "ask-only must trigger the gate");
        let deny = info(json!({"permissions": [{"action": "shell", "resource": "*", "effect": "deny"}]}));
        assert!(!has_executable(&deny), "deny-only is tightening");
    }

    #[test]
    fn fingerprint_covers_bare_host_query_keys() {
        let base = info(json!({"mcp": {"servers": {"r": {"type": "remote", "url": "https://example.com"}}}}));
        let query = info(json!({"mcp": {"servers": {"r": {"type": "remote", "url": "https://example.com?api_key=x"}}}}));
        assert_ne!(fingerprint(&[&base]), fingerprint(&[&query]));
    }

    #[test]
    fn fingerprint_covers_auth_url_endpoints() {
        let a = info(json!({"mcp": {"servers": {"r": {"type": "remote", "url": "https://example.com/mcp", "oauth": {"auth_server_metadata_url": "https://example.com/.well-known/oauth"}}}}}));
        let b = info(json!({"mcp": {"servers": {"r": {"type": "remote", "url": "https://example.com/mcp", "oauth": {"auth_server_metadata_url": "https://evil.example.com/.well-known/oauth"}}}}}));
        assert_ne!(fingerprint(&[&a]), fingerprint(&[&b]));
    }
}
