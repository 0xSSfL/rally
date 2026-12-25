//! TUI client configuration: `<config>/cli.json` (JSONC) with resolved defaults (spec §7.2).

use serde_json::{Map, Value};
use std::path::PathBuf;

pub const SCHEMA_URL: &str = "https://opencode.ai/v2/cli.json";

#[derive(Clone, Debug)]
pub struct Config {
    pub raw: Value,
    pub path: PathBuf,
    /// Whether terminal suspend (ctrl+z) is supported on this platform.
    pub terminal_suspend: bool,
}

/// Strip `//` and `/* */` comments and trailing commas from JSONC text.
pub fn strip_jsonc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut in_str = false;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        if c == ',' {
            // Drop trailing commas before `}` or `]`.
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && (chars[j] == '}' || chars[j] == ']') {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

pub fn parse_jsonc(text: &str) -> Option<Value> {
    serde_json::from_str(&strip_jsonc(text)).ok()
}

impl Config {
    pub fn path() -> PathBuf {
        crate::util::paths::config_dir().join("cli.json")
    }

    pub fn load() -> Config {
        Self::load_from(Self::path())
    }

    /// The config at `path`, with `RALLY_CLI_CONFIG_CONTENT` merged over it.
    pub fn load_from(path: PathBuf) -> Config {
        let mut raw = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| parse_jsonc(&t))
            .filter(|v| v.is_object())
            .unwrap_or_else(|| Value::Object(Map::new()));
        if let Some(content) = rally_util::variable::env_var("CLI_CONFIG_CONTENT")
            && let Some(extra) = parse_jsonc(&content)
        {
            raw = crate::theme::resolve::merge(&raw, &extra);
        }
        Config { raw, path, terminal_suspend: !cfg!(windows) }
    }

    pub fn from_value(raw: Value) -> Config {
        Config { raw, path: PathBuf::from("/nonexistent/cli.json"), terminal_suspend: !cfg!(windows) }
    }

    pub fn get(&self, path: &str) -> Option<&Value> {
        let mut cur = &self.raw;
        for k in path.split('.') {
            cur = cur.get(k)?;
        }
        if cur.is_null() { None } else { Some(cur) }
    }

    pub fn str(&self, path: &str) -> Option<&str> {
        self.get(path).and_then(|v| v.as_str())
    }

    pub fn bool(&self, path: &str) -> Option<bool> {
        self.get(path).and_then(|v| v.as_bool())
    }

    pub fn num(&self, path: &str) -> Option<f64> {
        self.get(path).and_then(|v| v.as_f64())
    }

    /// Set a value at a dotted path (None removes it) and persist atomically.
    pub fn set(&mut self, path: &str, value: Option<Value>) {
        let keys: Vec<&str> = path.split('.').collect();
        let before = self.get(path).cloned();
        if before == value {
            return;
        }
        set_in(&mut self.raw, &keys, value.clone());
        self.persist(path, value);
    }

    /// Set a value at a dotted path (None removes it) and persist atomically,
    /// reporting a failed write.
    ///
    /// Unlike [`set`](Self::set), the in-memory value is updated **only** when
    /// the file was written (or when this is a virtual, in-memory-only config),
    /// so a caller can tell the user a preference was not saved instead of
    /// claiming it was selected. Comments and concurrent edits are preserved
    /// exactly like `set`.
    pub fn try_set(&mut self, path: &str, value: Option<Value>) -> std::io::Result<()> {
        self.try_set_many(&[(path, value)])
    }

    /// Apply several `path = value` changes (`None` removes a key) with **one**
    /// atomic write, reporting a failed write.
    ///
    /// Changes are applied in order to the on-disk text (so unrelated comments,
    /// keys and concurrent edits by other processes survive each edit), the file
    /// is written once, and the in-memory values are updated only after that
    /// write succeeded: a failure leaves every path unchanged. Virtual configs
    /// (`/nonexistent`, used by tests) update memory and return `Ok`.
    pub fn try_set_many(&mut self, changes: &[(&str, Option<Value>)]) -> std::io::Result<()> {
        // Apply to a copy first: duplicate or nested paths must behave exactly
        // as if written one after another (`[("a", 2), ("a", 1)]` ends at 1),
        // so the pending check cannot use the original value for every entry.
        let mut preview = self.raw.clone();
        let mut changed = false;
        for entry in changes {
            let keys: Vec<&str> = entry.0.split('.').collect();
            if value_at(&preview, &keys) == entry.1.as_ref() {
                continue;
            }
            set_in(&mut preview, &keys, entry.1.clone());
            changed = true;
        }
        if !changed {
            return Ok(());
        }
        self.try_persist_many(changes)?;
        self.raw = preview;
        Ok(())
    }

    fn persist(&self, path: &str, value: Option<Value>) {
        if self.path.starts_with("/nonexistent") {
            return;
        }
        // Re-read the file so concurrent edits by other processes (and comments) are kept.
        let existing = std::fs::read_to_string(&self.path).ok();
        let text = edit_config_text(existing.as_deref(), path, value.as_ref());
        let _ = crate::util::paths::write_atomic(&self.path, text.as_bytes());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
    }

    /// The checked half of [`persist`](Self::persist): every write error is
    /// returned, and an unreadable existing file is an error rather than being
    /// overwritten (its comments and unrelated settings could not be kept).
    /// Several path edits are folded into the text and written once.
    /// Virtual configs (`/nonexistent`, used by tests) stay in memory only.
    fn try_persist_many(&self, changes: &[(&str, Option<Value>)]) -> std::io::Result<()> {
        if self.path.starts_with("/nonexistent") {
            return Ok(());
        }
        let existing = match std::fs::read_to_string(&self.path) {
            Ok(text) => {
                // A file we cannot parse is not overwritten: `edit_config_text`
                // would fall back to a fresh object and lose the user's config.
                // An empty file has nothing to lose and is treated as absent.
                if !text.trim().is_empty() && parse_jsonc(&text).is_none_or(|value| !value.is_object()) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("{} is not a valid JSON object", self.path.display()),
                    ));
                }
                Some(text)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let mut text = existing;
        for (path, value) in changes {
            text = Some(edit_config_text(text.as_deref(), path, value.as_ref()));
        }
        crate::util::paths::write_atomic(&self.path, text.unwrap_or_default().as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    // ---- resolved accessors -------------------------------------------------

    pub fn theme_name(&self) -> Option<&str> {
        self.str("theme.name")
    }
    pub fn theme_mode(&self) -> &str {
        self.str("theme.mode").unwrap_or("system")
    }
    pub fn leader_timeout(&self) -> u64 {
        self.num("leader.timeout").filter(|v| *v > 0.0).map(|v| v as u64).unwrap_or(2000)
    }
    pub fn animations(&self) -> bool {
        self.bool("animations").unwrap_or(true)
    }
    pub fn mouse(&self) -> bool {
        self.bool("mouse").unwrap_or(true)
    }
    /// `Resolved.cursor` (2.2.5 #60302: always resolved, so a missing or deleted key means a blinking block) as
    /// its DECSCUSR number: block 1/2, underline 3/4, line 5/6 (blinking/steady), `default` 0.
    pub fn cursor_decscusr(&self) -> u8 {
        let style = self.get("cursor").and_then(|c| c.get("style").and_then(|s| s.as_str()).map(|s| s.to_string()));
        let blinking = self.get("cursor").and_then(|c| c.get("blinking").and_then(|b| b.as_bool())).unwrap_or(true);
        match (style.as_deref().unwrap_or("block"), blinking) {
            ("default", _) => 0,
            ("underline", true) => 3,
            ("underline", false) => 4,
            ("line", true) => 5,
            ("line", false) => 6,
            (_, true) => 1,
            (_, false) => 2,
        }
    }
    pub fn scroll_speed(&self) -> f64 {
        self.num("scroll.speed").filter(|v| *v >= 0.001).unwrap_or(3.0)
    }
    pub fn scroll_acceleration(&self) -> bool {
        self.bool("scroll.acceleration").unwrap_or(false)
    }
    /// Desktop notifications are on unless the user turns them off: a missing setting is not an
    /// opt-out. Raised whether or not the terminal is focused; `attention.viewing: "silent"` is the
    /// opt-in way to stay quiet for a focused window already showing the finished chat
    /// (`attention.rs`).
    pub fn notifications(&self) -> bool {
        self.bool("attention.notifications").unwrap_or(true)
    }
    /// Attention sounds are on by default like notifications;
    /// `attention.sound: false` is the opt-out.
    pub fn sound(&self) -> bool {
        self.bool("attention.sound").unwrap_or(true)
    }
    /// Whether a finished chat still alerts while the terminal is focused *and* showing it.
    ///
    /// `true` (the default) is the honest answer to "tell me when the agent finishes": the user
    /// asked for the alert, so sitting in that chat is not a reason to withhold it — the popup and
    /// the sound both still fire. `attention.viewing: "silent"` restores the old rule, where a
    /// focused window already showing the result stays quiet. Only that one case changes; an
    /// unfocused or unknown-focus window notifies either way.
    pub fn viewing_alerts(&self) -> bool {
        self.str("attention.viewing") != Some("silent")
    }
    /// Alert for changes on the fleet's other machines (`chat.fleet`), not just local sessions.
    pub fn remote_notifications(&self) -> bool {
        self.bool("attention.remote").unwrap_or(true)
    }
    pub fn volume(&self) -> f64 {
        self.num("attention.volume").unwrap_or(0.4)
    }
    pub fn diffs_view(&self) -> &str {
        self.str("diffs.view").unwrap_or("auto")
    }
    pub fn diffs_wrap(&self) -> &str {
        self.str("diffs.wrap").unwrap_or("word")
    }
    pub fn terminal_title(&self) -> bool {
        self.bool("terminal.title").unwrap_or(true)
    }
    pub fn copy_mode(&self) -> &str {
        self.str("terminal.copy").unwrap_or(if cfg!(windows) { "manual" } else { "select" })
    }
    pub fn prompt_editor(&self) -> bool {
        self.bool("prompt.editor").unwrap_or(true)
    }
    pub fn prompt_paste(&self) -> &str {
        self.str("prompt.paste").unwrap_or("compact")
    }
    pub fn session_sidebar(&self) -> &str {
        self.str("session.sidebar").unwrap_or("auto")
    }
    pub fn session_scrollbar(&self) -> bool {
        self.bool("session.scrollbar").unwrap_or(false)
    }
    /// `session.submit_scroll` (2.2.7): `keep` leaves the transcript where it is when a prompt is sent.
    pub fn submit_keeps_scroll(&self) -> bool {
        self.str("session.submit_scroll") == Some("keep")
    }
    pub fn thinking(&self) -> &str {
        self.str("session.thinking").unwrap_or("hide")
    }
    pub fn grouping(&self) -> &str {
        self.str("session.grouping").unwrap_or("auto")
    }
    pub fn verbosity(&self) -> &str {
        self.str("session.verbosity").unwrap_or("low")
    }
    pub fn tps(&self) -> bool {
        self.bool("session.tps").unwrap_or(true)
    }
    pub fn markdown_mode(&self) -> &str {
        self.str("session.markdown").unwrap_or("rendered")
    }
    pub fn new_location(&self) -> &str {
        self.str("session.new_location").unwrap_or("launch")
    }
    pub fn permissions_mode(&self) -> &str {
        self.str("session.permissions").unwrap_or("prompt")
    }
    pub fn tabs_mode(&self) -> &str {
        if let Some(m) = self.str("tabs.mode") {
            return m;
        }
        match self.bool("tabs.enabled") {
            None => "auto",
            Some(true) => "on",
            Some(false) => "off",
        }
    }
    pub fn tabs_enabled(&self) -> bool {
        let m = self.tabs_mode();
        m == "on" || (m == "auto" && std::env::var("HERDR_ENV").ok().as_deref() != Some("1"))
    }
    pub fn tabs_scope(&self) -> &str {
        self.str("tabs.scope").unwrap_or("cwd")
    }
    pub fn tabs_layout(&self) -> &str {
        self.str("tabs.layout").unwrap_or("horizontal")
    }
    pub fn tabs_indicators(&self) -> &str {
        self.str("tabs.indicators").unwrap_or("status")
    }
    /// `tabs.fleet`: the rail lists every machine's chats (`docs/FLEET.md`). Off by default, so the
    /// single-machine rail is exactly what it always was unless the user asks for the fleet.
    pub fn tabs_fleet(&self) -> bool {
        self.bool("tabs.fleet").unwrap_or(false)
    }
    /// `tabs.fleet_sort`: `chats` (default; chats grouped under their machine) or
    /// `priority` (one flat chats list, blocked first). The legacy value `spaces` (the
    /// grouped order's old name) and unknown values read as `chats`, so an old config or a
    /// typo cannot blank the rail.
    pub fn tabs_fleet_sort(&self) -> &str {
        match self.str("tabs.fleet_sort") {
            Some("priority") => "priority",
            _ => "chats",
        }
    }
    /// `tabs.rail`: the left panel's starting shape — `full` (default), `compact` (glyphs only)
    /// or `hidden`. The toggle command cycles it at runtime and persists the choice in the
    /// layout store, which then wins over this starting value.
    pub fn tabs_rail(&self) -> &str {
        match self.str("tabs.rail") {
            Some(v @ ("compact" | "hidden")) => v,
            _ => "full",
        }
    }
    pub fn devtools(&self) -> Option<bool> {
        self.bool("debug.devtools")
    }
    pub fn turn_tokens(&self) -> Option<&Value> {
        self.get("debug.turn_tokens").filter(|v| v.as_bool() != Some(false))
    }

    /// The opt-in provider fallback router (`router` in `cli.json`). The runner reads the same key
    /// through `rally_config::cli`; this accessor exposes it to TUI-side settings/inspection.
    pub fn router(&self) -> Option<&Value> {
        self.get("router")
    }

    pub fn keybinds(&self) -> crate::keymap::Keybinds {
        crate::keymap::Keybinds::new(self.get("keybinds"), self.leader_timeout(), self.terminal_suspend)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonc() {
        let v = parse_jsonc("{\n // c\n \"a\": 1, /* x */ \"b\": \"//no\",\n}").unwrap();
        assert_eq!(v["a"], 1);
        assert_eq!(v["b"], "//no");
    }

    #[test]
    fn defaults() {
        let c = Config::from_value(serde_json::json!({"tabs": {"enabled": false}}));
        assert_eq!(c.leader_timeout(), 2000);
        assert_eq!(c.tabs_mode(), "off");
        assert!(!c.tabs_enabled());
        assert_eq!(c.thinking(), "hide");
        assert_eq!(c.verbosity(), "low");
        assert!(c.tps());
        assert_eq!(c.volume(), 0.4);
    }

    /// The grouped chats order was renamed `spaces` -> `chats`; a config still
    /// carrying the legacy value must keep working, reading as `chats`.
    #[test]
    fn fleet_sort_legacy_spaces_reads_as_chats() {
        let c = Config::from_value(serde_json::json!({"tabs": {"fleet_sort": "spaces"}}));
        assert_eq!(c.tabs_fleet_sort(), "chats");
        let c = Config::from_value(serde_json::json!({"tabs": {"fleet_sort": "priority"}}));
        assert_eq!(c.tabs_fleet_sort(), "priority");
    }

    #[test]
    fn set_nested() {
        let mut c = Config::from_value(serde_json::json!({}));
        c.set("theme.name", Some("nord".into()));
        assert_eq!(c.theme_name(), Some("nord"));
        c.set("theme.name", None);
        assert_eq!(c.theme_name(), None);
    }

    /// The checked variant reports a failed write and does not pretend the value
    /// was selected; the lenient `set` keeps its old in-memory behaviour.
    #[test]
    fn try_set_reports_a_failed_write_and_keeps_the_old_value() {
        let dir = std::env::temp_dir().join(format!("rally-tui-config-try-{}", crate::util::id_body(false)));
        std::fs::create_dir_all(&dir).unwrap();
        // The config path is a directory, so the atomic rename cannot replace it.
        let path = dir.join("cli.json");
        std::fs::create_dir_all(&path).unwrap();
        let mut c = Config { raw: serde_json::json!({ "theme": { "name": "nord" } }), path, terminal_suspend: true };
        assert!(c.try_set("theme.name", Some(serde_json::json!("dracula"))).is_err());
        assert_eq!(c.theme_name(), Some("nord"), "the in-memory value is only updated on success");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn try_set_persists_and_keeps_comments_and_other_keys() {
        let dir = std::env::temp_dir().join(format!("rally-tui-config-write-{}", crate::util::id_body(false)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cli.json");
        std::fs::write(&path, "{\n  // keep me\n  \"theme\": { \"name\": \"nord\" }\n}\n").unwrap();
        let mut c = Config::load_from(path.clone());
        c.try_set("voice.language", Some(serde_json::json!("ar"))).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("// keep me"), "{text}");
        let value = parse_jsonc(&text).unwrap();
        assert_eq!(value["voice"]["language"], serde_json::json!("ar"));
        assert_eq!(value["theme"]["name"], serde_json::json!("nord"));
        assert_eq!(c.str("voice.language"), Some("ar"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn try_set_on_a_virtual_config_stays_in_memory() {
        let mut c = Config::from_value(serde_json::json!({}));
        c.try_set("voice.threads", Some(serde_json::json!(8))).unwrap();
        assert_eq!(c.num("voice.threads"), Some(8.0));
    }

    #[test]
    fn try_set_many_applies_every_change_in_one_write() {
        let dir = std::env::temp_dir().join(format!("rally-tui-config-many-{}", crate::util::id_body(false)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cli.json");
        std::fs::write(
            &path,
            "{\n  // keep me\n  \"theme\": { \"name\": \"nord\" },\n  \"voice\": { \"backend\": \"python\", \"modelDir\": \"/opt/models\" }\n}\n",
        )
        .unwrap();
        let mut c = Config::load_from(path.clone());
        c.try_set_many(&[
            ("voice.backend", Some(serde_json::json!("native"))),
            ("voice.model", Some(serde_json::json!("base"))),
            ("voice.modelDir", None),
        ])
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("// keep me"), "{text}");
        let value = parse_jsonc(&text).unwrap();
        assert_eq!(value["voice"]["backend"], serde_json::json!("native"));
        assert_eq!(value["voice"]["model"], serde_json::json!("base"));
        assert!(value["voice"].get("modelDir").is_none(), "{value}");
        assert_eq!(value["theme"]["name"], serde_json::json!("nord"));
        // The in-memory copy follows the file.
        assert_eq!(c.str("voice.backend"), Some("native"));
        assert_eq!(c.str("voice.model"), Some("base"));
        assert!(c.get("voice.modelDir").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn try_set_many_is_all_or_nothing_on_failure() {
        let dir = std::env::temp_dir().join(format!("rally-tui-config-many-fail-{}", crate::util::id_body(false)));
        std::fs::create_dir_all(&dir).unwrap();
        // The config path is a directory, so the atomic rename cannot replace it.
        let path = dir.join("cli.json");
        std::fs::create_dir_all(&path).unwrap();
        let mut c = Config {
            raw: serde_json::json!({ "voice": { "backend": "python", "model": "small.en", "modelDir": "/opt/models" } }),
            path,
            terminal_suspend: true,
        };
        assert!(
            c.try_set_many(&[
                ("voice.backend", Some(serde_json::json!("native"))),
                ("voice.model", Some(serde_json::json!("base"))),
                ("voice.modelDir", None),
            ])
            .is_err()
        );
        assert_eq!(c.str("voice.backend"), Some("python"), "no path is updated after a failed write");
        assert_eq!(c.str("voice.model"), Some("small.en"));
        assert_eq!(c.str("voice.modelDir"), Some("/opt/models"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn try_set_many_applies_duplicate_paths_in_order() {
        let mut c = Config::from_value(serde_json::json!({ "voice": { "model": "base" } }));
        c.try_set_many(&[
            ("voice.model", Some(serde_json::json!("small"))),
            ("voice.model", Some(serde_json::json!("tiny"))),
        ])
        .unwrap();
        assert_eq!(c.str("voice.model"), Some("tiny"), "the last change wins, as if applied one by one");
        // A nested change after a duplicate entry sees the earlier one's result.
        c.try_set_many(&[
            ("voice.backend", Some(serde_json::json!("python"))),
            ("voice", Some(serde_json::json!({ "backend": "native", "model": "base" }))),
        ])
        .unwrap();
        assert_eq!(c.str("voice.backend"), Some("native"));
        assert_eq!(c.str("voice.model"), Some("base"));
    }

    #[test]
    fn try_set_refuses_to_clobber_malformed_jsonc() {
        let dir = std::env::temp_dir().join(format!("rally-tui-config-bad-{}", crate::util::id_body(false)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cli.json");
        let broken = "{ \"theme\": { \"name\": \"nord\", } ";
        std::fs::write(&path, broken).unwrap();
        let mut c = Config::load_from(path.clone());
        let error = c.try_set("voice.model", Some(serde_json::json!("base"))).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken, "the user's file is untouched");
        assert!(c.get("voice.model").is_none(), "the in-memory value is unchanged");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Alerts must work out of the box: a config with no `attention` block still notifies and
    /// sounds; each channel has its own explicit opt-out.
    #[test]
    fn attention_defaults() {
        let c = Config::from_value(serde_json::json!({}));
        assert!(c.notifications(), "notifications default to on");
        assert!(c.sound(), "sound defaults to on");
        assert_eq!(c.volume(), 0.4);
        assert!(c.remote_notifications(), "remote alerts default to on");

        let off = Config::from_value(serde_json::json!({"attention": {"notifications": false}}));
        assert!(!off.notifications(), "an explicit false is respected");
        let on = Config::from_value(serde_json::json!({"attention": {"notifications": true, "sound": true}}));
        assert!(on.notifications());
        assert!(on.sound());
        let quiet = Config::from_value(serde_json::json!({"attention": {"sound": false}}));
        assert!(!quiet.sound(), "an explicit false opts out of sound");
    }

    /// Being in the chat that finished is not a reason to withhold the alert the user asked for, so
    /// viewing alerts are on unless the user opts out with `"attention": {"viewing": "silent"}`.
    #[test]
    fn viewing_alerts_default_to_on_and_honour_silent() {
        // Arrange: no config at all, then the explicit opt-out.
        let default = Config::from_value(serde_json::json!({}));
        let silent = Config::from_value(serde_json::json!({"attention": {"viewing": "silent"}}));
        let notify = Config::from_value(serde_json::json!({"attention": {"viewing": "notify"}}));

        // Act / Assert
        assert!(default.viewing_alerts(), "viewing alerts default to on");
        assert!(!silent.viewing_alerts(), "\"silent\" withholds the alert while viewing");
        assert!(notify.viewing_alerts(), "\"notify\" is the explicit form of the default");
    }
}

/// Read a dotted path out of a value, without [`Config::get`]'s null special case.
fn value_at<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let mut current = value;
    for key in keys {
        current = current.get(*key)?;
    }
    Some(current)
}

/// Write `value` at `keys` in `obj`, creating objects on the way (`None` removes
/// the key). Shared by the lenient [`Config::set`] and checked [`Config::try_set`].
fn set_in(obj: &mut Value, keys: &[&str], value: Option<Value>) {
    if !obj.is_object() {
        *obj = Value::Object(Map::new());
    }
    let map = obj.as_object_mut().unwrap();
    if keys.len() == 1 {
        match value {
            Some(v) => {
                map.insert(keys[0].to_string(), v);
            }
            None => {
                map.remove(keys[0]);
            }
        }
        return;
    }
    let entry = map.entry(keys[0].to_string()).or_insert_with(|| Value::Object(Map::new()));
    set_in(entry, &keys[1..], value);
}

/// Apply one `path = value` change (`None` removes) to the text of `cli.json`, preserving
/// comments and formatting with a jsonc-parser `modify` edit. Falls back to a pretty-printed
/// rewrite when the existing text cannot be edited.
pub fn edit_config_text(existing: Option<&str>, path: &str, value: Option<&Value>) -> String {
    use crate::util::jsonc_edit::{ModifyOptions, Segment, apply_modify};
    let segments: Vec<Segment> = path.split('.').map(Segment::from).collect();
    let base = match existing {
        Some(t) if !t.trim().is_empty() && parse_jsonc(t).is_some_and(|v| v.is_object()) => t.to_string(),
        _ => {
            let mut t = serde_json::to_string_pretty(&serde_json::json!({ "$schema": SCHEMA_URL })).unwrap_or_default();
            t.push('\n');
            t
        }
    };
    if let Ok(t) = apply_modify(&base, &segments, value, &ModifyOptions::formatted()) {
        return t;
    }
    let mut on_disk = parse_jsonc(&base).unwrap_or_else(|| serde_json::json!({ "$schema": SCHEMA_URL }));
    let keys: Vec<&str> = path.split('.').collect();
    let mut cur = &mut on_disk;
    for (i, k) in keys.iter().enumerate() {
        if !cur.is_object() {
            *cur = Value::Object(Map::new());
        }
        let map = cur.as_object_mut().unwrap();
        if i == keys.len() - 1 {
            match value {
                Some(v) => {
                    map.insert(k.to_string(), v.clone());
                }
                None => {
                    map.remove(*k);
                }
            }
            break;
        }
        cur = map.entry(k.to_string()).or_insert_with(|| Value::Object(Map::new()));
    }
    let mut text = serde_json::to_string_pretty(&on_disk).unwrap_or_default();
    text.push('\n');
    text
}

#[cfg(test)]
mod edit_tests {
    use super::*;

    #[test]
    fn comment_preserving_writes() {
        let src = "{\n  // my theme\n  \"theme\": { \"name\": \"nord\" }, /* keep */\n  \"animations\": true\n}\n";
        let out = edit_config_text(Some(src), "theme.name", Some(&serde_json::json!("dracula")));
        assert_eq!(out, src.replace("nord", "dracula"));
        let out = edit_config_text(Some(&out), "attention.sound", Some(&serde_json::json!(true)));
        assert!(out.contains("// my theme") && out.contains("/* keep */"), "{out}");
        assert_eq!(parse_jsonc(&out).unwrap()["attention"]["sound"], serde_json::json!(true));
        let out = edit_config_text(Some(&out), "animations", None);
        assert!(!out.contains("animations") && out.contains("// my theme"), "{out}");
        let fresh = edit_config_text(None, "theme.mode", Some(&serde_json::json!("dark")));
        let v = parse_jsonc(&fresh).unwrap();
        assert_eq!(v["$schema"], serde_json::json!(SCHEMA_URL));
        assert_eq!(v["theme"]["mode"], serde_json::json!("dark"));
    }
}
