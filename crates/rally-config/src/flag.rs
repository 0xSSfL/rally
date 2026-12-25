//! Feature flags: one registry of shipped features, each read with [`enabled`].
//!
//! Owner rule (2026-12-24): there are no "experimental" gates. Every shipped feature is
//! **on by default on every channel** (local, dev, beta, release); the owner opts out
//! explicitly with `features.<key>: false` in config or `-<key>` in `RALLY_FLAGS`.
//! `experimental.<key>` is still read as a legacy alias, below `features.<key>`.
//!
//! Two registry entries are honest exceptions, not shipped features: `video_generate`
//! and `full_codemode` have no consumer in this codebase (accepted in config, not
//! ported), so they stay opt-in and are labelled unfinished — flipping them on would
//! claim a feature that does not exist. See [`UNFINISHED`].
//!
//! `RALLY_FLAGS=all` and `features.all_flags` / `experimental.all_flags` are kept for
//! compatibility but are now no-ops: shipped features are already on, an explicit
//! opt-out always wins over them, and they never enable the unfinished exceptions.

use indexmap::IndexMap;

use crate::schema::Entry;

/// The `RALLY_FLAGS` entry that used to enable all flags. Kept for compatibility; it is
/// a no-op now (shipped features default on, opt-outs win, unfinished stay off).
/// It is not a flag key.
pub const WILDCARD: &str = "all";

/// Every feature flag, by key, with what it turns on (registry order).
pub const REGISTRY: &[(&str, &str)] = &[
    ("todo", "The todowrite tool: the agent keeps a visible task list for multi-step work."),
    ("media_blob", "Store new session media once in a deduplicated blob table instead of inline in every message row."),
    (
        "automations",
        "Run a prompt or Code Mode action on a timer, or on a connected MCP server's push event when mcp_events is enabled.",
    ),
    ("artifacts", "Artifacts backed by pluggable providers (published file sets served by this server)."),
    (
        "video_generate",
        "Unfinished, not shipped: the video generation API is accepted in config but not ported, so this flag has no consumer yet. Opt-in only.",
    ),
    (
        "console_watches",
        "Watch Slack threads, GitHub pull requests, issues, commits and Actions runs, and the workspace's MCP servers' events through OpenCode Console, and wake sessions when they change. Inert until watches are configured.",
    ),
    (
        "mcp_events",
        "MCP Events (a draft MCP extension): declare support to MCP servers and read the events of servers that offer them. Inert without a server that offers events.",
    ),
    (
        "mcp_skills",
        "Load skills from MCP servers that offer them (the io.modelcontextprotocol/skills extension), named <server>:<skill>. A server that offers skills no longer has its instructions included.",
    ),
    (
        "full_codemode",
        "Unfinished, not shipped: the full Code Mode work in progress has no consumer yet. Opt-in only with RALLY_FLAGS=full_codemode or features.full_codemode: true.",
    ),
    (
        "sandbox",
        "Run agent shell commands in a bubblewrap jail (workspace-only writes, no network by default, scrubbed environment). On by default where bubblewrap works; where it is unavailable (or off Linux) the default falls back to unsandboxed with a loud warning, while an explicit opt-in (features.sandbox: true or RALLY_FLAGS=sandbox) stays fail-closed and refuses to run unsandboxed. Opt out with features.sandbox: false.",
    ),
];

/// Human label + honest-exception note for a registry flag, for settings UIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlagInfo {
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    /// Why this flag is not default-on like the shipped features, when it isn't.
    pub exception: Option<&'static str>,
}

const UNFINISHED_NOTE: &str = "Unfinished and not shipped: no consumer is wired yet, so it stays opt-in instead of pretending to be active.";

/// [`REGISTRY`] with labels, in registry order.
pub const FLAGS: &[FlagInfo] = &[
    FlagInfo { key: "todo", label: "Todo tool", description: REGISTRY[0].1, exception: None },
    FlagInfo { key: "media_blob", label: "Deduplicated media storage", description: REGISTRY[1].1, exception: None },
    FlagInfo { key: "automations", label: "Automations", description: REGISTRY[2].1, exception: None },
    FlagInfo { key: "artifacts", label: "Artifacts", description: REGISTRY[3].1, exception: None },
    FlagInfo { key: "video_generate", label: "Video generation", description: REGISTRY[4].1, exception: Some(UNFINISHED_NOTE) },
    FlagInfo { key: "console_watches", label: "Console watches", description: REGISTRY[5].1, exception: None },
    FlagInfo { key: "mcp_events", label: "MCP events", description: REGISTRY[6].1, exception: None },
    FlagInfo { key: "mcp_skills", label: "MCP skills", description: REGISTRY[7].1, exception: None },
    FlagInfo { key: "full_codemode", label: "Full Code Mode", description: REGISTRY[8].1, exception: Some(UNFINISHED_NOTE) },
    FlagInfo { key: "sandbox", label: "Shell sandbox", description: REGISTRY[9].1, exception: None },
];

/// Registry entries with no consumer yet: opt-in only, off by default on every channel,
/// skipped by the `all` / `all_flags` compatibility switches. Evidence: no
/// `flag::enabled(.., "video_generate" | "full_codemode")` call site exists in the tree.
pub const UNFINISHED: &[&str] = &["video_generate", "full_codemode"];

/// Back-compat name for [`UNFINISHED`] (the sandbox used to be opt-in-only; it is a
/// shipped default-on feature now).
pub const OPT_IN_ONLY: &[&str] = UNFINISHED;

/// Earlier names of a flag, still read from `features.<name>` / `experimental.<name>` and
/// `RALLY_FLAGS` when the new key is unset. The alias always sits below the new key.
pub const ALIASES: &[(&str, &str)] = &[("schedules", "automations")];

/// Where a flag's value came from, highest priority first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Env,
    Config,
    Default,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Env => "env",
            Source::Config => "config",
            Source::Default => "default",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    pub enabled: bool,
    pub source: Source,
}

impl State {
    /// Whether the owner explicitly turned this on (env or config), as opposed to it
    /// being on by default. The sandbox uses this: explicit opt-in is fail-closed,
    /// default-on falls back loudly where bubblewrap is unavailable.
    pub fn explicit(self) -> bool {
        self.enabled && self.source != Source::Default
    }
}

/// How the shell sandbox should behave for a location, from the `sandbox` flag state.
/// Mirrored in `rally_tools::shell::sandbox::SandboxMode` (that crate cannot depend on
/// this one); keep the two in step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxMode {
    /// `features.sandbox: false` (or `-sandbox`): no jail.
    Off,
    /// On by default: jail where bubblewrap works, loud unsandboxed fallback where not.
    DefaultOn,
    /// Explicitly opted in: fail-closed, never run unsandboxed.
    Explicit,
}

impl From<State> for SandboxMode {
    fn from(state: State) -> Self {
        match (state.enabled, state.source) {
            (false, _) => SandboxMode::Off,
            (true, Source::Default) => SandboxMode::DefaultOn,
            (true, _) => SandboxMode::Explicit,
        }
    }
}

/// Resolve every registry flag for `entries`.
///
/// Priority, highest first, per key (a document that sets other keys never shadows
/// this key in an earlier document):
/// 1. `RALLY_FLAGS`: `<key>` / `-<key>`, then the alias (`schedules`) the same way.
///    `all` / `-all` are compatibility no-ops and never override an opt-out.
/// 2. `features.<key>` from the latest document that sets it.
/// 3. `experimental.<key>` (legacy alias) from the latest document that sets it.
/// 4. The alias key (`features.schedules`, then `experimental.schedules`).
/// 5. Default: on for shipped features on every channel; off for [`UNFINISHED`].
///
/// `all_flags` (either section) is a compatibility no-op for the same reason as `all`.
/// `channel` is accepted for call-site compatibility and no longer changes defaults.
pub fn resolve(entries: &[Entry], _channel: &str, overrides: Option<&str>) -> IndexMap<&'static str, State> {
    let mut env: IndexMap<&str, bool> = IndexMap::new();
    for item in overrides.unwrap_or_default().split(',').map(str::trim).filter(|s| !s.is_empty()) {
        match item.strip_prefix('-') {
            Some(key) => env.insert(key, false),
            None => env.insert(item, true),
        };
    }
    REGISTRY
        .iter()
        .map(|(key, _)| {
            let old = ALIASES.iter().find(|(_, new)| new == key).map(|(old, _)| *old);
            let from_env = env.get(key).copied().or_else(|| old.and_then(|o| env.get(o).copied()));
            let configured = crate::fold::flag_value(entries, key)
                .or_else(|| old.and_then(|o| crate::fold::flag_value(entries, o)));
            let state = match (from_env, configured) {
                (Some(enabled), _) => State { enabled, source: Source::Env },
                (None, Some(enabled)) => State { enabled, source: Source::Config },
                (None, None) => State { enabled: !UNFINISHED.contains(key), source: Source::Default },
            };
            (*key, state)
        })
        .collect()
}

/// One flag's state with this build's channel and the process's `RALLY_FLAGS`.
pub fn state(entries: &[Entry], key: &str) -> Option<State> {
    let overrides = rally_util::variable::env_var("FLAGS");
    resolve(entries, rally_util::version::CHANNEL, overrides.as_deref()).get(key).copied()
}

/// Whether `key` is on for `entries` (default-on for shipped features).
pub fn enabled(entries: &[Entry], key: &str) -> bool {
    state(entries, key).is_some_and(|s| s.enabled)
}

/// The sandbox mode for `entries`: off / default-on (loud fallback) / explicit
/// (fail-closed). Shell plumbing should carry this, not just the boolean.
pub fn sandbox_mode(entries: &[Entry]) -> SandboxMode {
    state(entries, "sandbox").map(SandboxMode::from).unwrap_or(SandboxMode::DefaultOn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn doc(value: serde_json::Value) -> Entry {
        let info = <crate::schema::Info as crate::decode::Decode>::decode(&value).expect("config");
        Entry::Document { path: None, info, integration: None, wellknown: None }
    }

    fn exp(experimental: serde_json::Value) -> Entry {
        doc(json!({ "experimental": experimental }))
    }

    fn feat(features: serde_json::Value) -> Entry {
        doc(json!({ "features": features }))
    }

    fn get(entries: &[Entry], channel: &str, overrides: Option<&str>, key: &str) -> (bool, &'static str) {
        let s = resolve(entries, channel, overrides)[key];
        (s.enabled, s.source.as_str())
    }

    #[test]
    fn registry_order_and_retired_keys() {
        assert_eq!(
            REGISTRY.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            ["todo", "media_blob", "automations", "artifacts", "video_generate", "console_watches", "mcp_events", "mcp_skills", "full_codemode", "sandbox"]
        );
        assert_eq!(FLAGS.iter().map(|f| f.key).collect::<Vec<_>>(), REGISTRY.iter().map(|(k, _)| *k).collect::<Vec<_>>());
        for gone in ["background_compaction", "shell_timeout_background", "schedules", "codemode_vm"] {
            assert!(!resolve(&[], "dev", Some(gone)).contains_key(gone), "{gone}");
        }
        // Only the two consumer-less entries carry an exception note.
        for info in FLAGS {
            assert_eq!(info.exception.is_some(), UNFINISHED.contains(&info.key), "{}", info.key);
            assert!(!info.description.to_lowercase().contains("experimental"), "{}", info.key);
        }
    }

    #[test]
    fn shipped_features_default_on_every_channel_unfinished_stay_off() {
        for channel in ["local", "dev", "beta", "latest", "my-branch", "unknown"] {
            for (key, state) in resolve(&[], channel, None) {
                assert_eq!(state, State { enabled: !UNFINISHED.contains(&key), source: Source::Default }, "{channel} {key}");
            }
        }
    }

    #[test]
    fn explicit_opt_out_wins_and_env_wins_over_config() {
        assert_eq!(get(&[feat(json!({"todo": false}))], "latest", None, "todo"), (false, "config"));
        assert_eq!(get(&[exp(json!({"todo": false}))], "latest", None, "todo"), (false, "config"));
        assert_eq!(get(&[feat(json!({"todo": false}))], "latest", Some("todo"), "todo"), (true, "env"));
        assert_eq!(get(&[feat(json!({"todo": true}))], "latest", Some("-todo"), "todo"), (false, "env"));
        assert_eq!(get(&[], "latest", Some("-sandbox"), "sandbox"), (false, "env"));
    }

    #[test]
    fn features_beats_experimental_and_folding_is_per_key() {
        // features is primary even when experimental sits in a later document.
        let entries = [feat(json!({"todo": false})), exp(json!({"todo": true}))];
        assert_eq!(get(&entries, "latest", None, "todo"), (false, "config"));
        let entries = [exp(json!({"todo": false})), feat(json!({"todo": true}))];
        assert_eq!(get(&entries, "latest", None, "todo"), (true, "config"));
        // A project document setting other keys must not shadow a global opt-out.
        let entries = [feat(json!({"todo": false, "sandbox": false})), feat(json!({"subagent_depth": 2})), exp(json!({"artifacts": true}))];
        assert_eq!(get(&entries, "latest", None, "todo"), (false, "config"));
        assert_eq!(get(&entries, "latest", None, "sandbox"), (false, "config"));
        assert_eq!(get(&entries, "latest", None, "artifacts"), (true, "config"));
        // Within one section the latest document that sets the key wins.
        let entries = [feat(json!({"todo": false})), feat(json!({"todo": true}))];
        assert_eq!(get(&entries, "latest", None, "todo"), (true, "config"));
    }

    #[test]
    fn schedules_alias_sits_below_automations() {
        assert_eq!(get(&[exp(json!({"schedules": false}))], "latest", None, "automations"), (false, "config"));
        assert_eq!(get(&[feat(json!({"schedules": false}))], "latest", None, "automations"), (false, "config"));
        assert_eq!(get(&[exp(json!({"schedules": false, "automations": true}))], "latest", None, "automations"), (true, "config"));
        assert_eq!(get(&[feat(json!({"automations": false})), exp(json!({"schedules": true}))], "latest", None, "automations"), (false, "config"));
        assert_eq!(get(&[], "latest", Some("-schedules"), "automations"), (false, "env"));
        assert_eq!(get(&[], "latest", Some("-schedules,automations"), "automations"), (true, "env"));
    }

    #[test]
    fn all_and_all_flags_are_noops_that_never_override_opt_out_or_enable_unfinished() {
        for overrides in [Some("all"), Some("-all"), None] {
            assert_eq!(get(&[], "latest", overrides, "todo"), (true, "default"));
            assert_eq!(get(&[], "latest", overrides, "video_generate"), (false, "default"));
            assert_eq!(get(&[], "latest", overrides, "full_codemode"), (false, "default"));
            assert_eq!(get(&[feat(json!({"todo": false}))], "latest", overrides, "todo"), (false, "config"), "{overrides:?}");
            assert_eq!(get(&[], "latest", overrides, "sandbox"), (true, "default"), "all is not an explicit sandbox opt-in");
        }
        for section in [feat(json!({"all_flags": true})), exp(json!({"all_flags": true})), feat(json!({"all_flags": false}))] {
            assert_eq!(get(&[section.clone()], "latest", None, "todo"), (true, "default"));
            assert_eq!(get(&[section.clone()], "latest", None, "full_codemode"), (false, "default"));
            assert_eq!(get(&[section], "latest", None, "sandbox"), (true, "default"));
        }
        let entries = [exp(json!({"all_flags": true, "media_blob": false}))];
        assert_eq!(get(&entries, "latest", None, "media_blob"), (false, "config"));
    }

    #[test]
    fn unfinished_can_be_opted_into_by_name() {
        for key in UNFINISHED {
            assert_eq!(get(&[feat(json!({ *key: true }))], "latest", None, key), (true, "config"), "{key}");
            assert_eq!(get(&[], "latest", Some(key), key), (true, "env"), "{key}");
        }
    }

    #[test]
    fn sandbox_mode_distinguishes_default_from_explicit() {
        let mode = |entries: &[Entry], overrides: Option<&str>| SandboxMode::from(resolve(entries, "latest", overrides)["sandbox"]);
        assert_eq!(mode(&[], None), SandboxMode::DefaultOn);
        assert_eq!(mode(&[], Some("all")), SandboxMode::DefaultOn);
        assert_eq!(mode(&[feat(json!({"all_flags": true}))], None), SandboxMode::DefaultOn);
        assert_eq!(mode(&[feat(json!({"sandbox": true}))], None), SandboxMode::Explicit);
        assert_eq!(mode(&[exp(json!({"sandbox": true}))], None), SandboxMode::Explicit);
        assert_eq!(mode(&[], Some("sandbox")), SandboxMode::Explicit);
        assert_eq!(mode(&[feat(json!({"sandbox": false}))], None), SandboxMode::Off);
        assert_eq!(mode(&[feat(json!({"sandbox": true}))], Some("-sandbox")), SandboxMode::Off);
    }
}
