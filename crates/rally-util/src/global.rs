//! Global paths (`util/src/global.ts`, `util/src/global-roots.ts`).
//! XDG-based on every OS, matching the original.

use std::path::{Path, PathBuf};

const APP: &str = "rally";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Global {
    pub home: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
    pub config: PathBuf,
    pub state: PathBuf,
    pub tmp: PathBuf,
    pub bin: PathBuf,
    pub log: PathBuf,
    pub repos: PathBuf,
}

fn env_nonempty(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Database file name (`cli/src/database-path.ts`), split out so it can be tested without touching
/// process-global environment variables.
///
/// `env_override` is the `RALLY_DB` value and `disabled` is the `RALLY_DISABLE_CHANNEL_DB` switch.
fn database_name(channel: &str, env_override: Option<&str>, disabled: bool) -> String {
    if let Some(name) = env_override {
        return name.to_string();
    }
    if crate::version::is_release_channel(channel) || channel == "prod" || disabled {
        "rally.db".to_string()
    } else {
        format!("rally-{}.db", crate::version::sanitize(channel))
    }
}

/// `os.homedir()`: `$HOME` on Unix; on Windows `%USERPROFILE%` (libuv reads it before asking the system), then
/// the profile folder.
pub fn os_home() -> PathBuf {
    if cfg!(windows)
        && let Some(profile) = env_nonempty("USERPROFILE")
    {
        return profile;
    }
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

impl Global {
    /// Paths without side effects.
    ///
    /// **Rally deviation:** upstream lets `OPENCODE_CONFIG_DIR` replace the global config
    /// directory. rally must never read or write opencode's config, so that variable is ignored
    /// here — setting it would silently point rally back at opencode's folder. rally has its own
    /// override, `RALLY_CONFIG_DIR`.
    pub fn resolve() -> Self {
        let home = os_home();
        let data = env_nonempty("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local").join("share")).join(APP);
        let cache = env_nonempty("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache")).join(APP);
        let config = env_nonempty("RALLY_CONFIG_DIR")
            .unwrap_or_else(|| env_nonempty("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")).join(APP));
        let state = env_nonempty("XDG_STATE_HOME").unwrap_or_else(|| home.join(".local").join("state")).join(APP);
        // Scratch lives in rally's own cache dir, not the shared system temp dir: it is rally's
        // directory, it survives a reboot mid-session, and it never collides with another app's
        // `/tmp` files. An explicit `TMPDIR` still wins, so tests and sandboxes can redirect it.
        let tmp = env_nonempty("TMPDIR").map(|d| d.join(APP)).unwrap_or_else(|| cache.join("tmp"));
        Global {
            home: crate::variable::env_var("TEST_HOME").map(PathBuf::from).unwrap_or(home),
            bin: cache.join("bin"),
            log: data.join("log"),
            repos: data.join("repos"),
            data,
            cache,
            config,
            state,
            tmp,
        }
    }

    /// Resolve, create the standard directories and canonicalize `tmp` (`global.ts` acquire).
    pub fn acquire() -> std::io::Result<Self> {
        let mut g = Self::resolve();
        for dir in [&g.data, &g.config, &g.state, &g.log, &g.bin, &g.repos, &g.tmp] {
            std::fs::create_dir_all(dir)?;
        }
        g.tmp = crate::fs::canonicalize(&g.tmp)?;
        Ok(g)
    }

    /// Database path (`cli/src/database-path.ts`).
    ///
    /// **Rally deviation:** upstream names this file `opencode.db`. rally names its own file
    /// `rally.db` — upstream's `opencode.db` is another tool's file and is never opened.
    pub fn database(&self, channel: &str) -> PathBuf {
        let override_name = std::env::var("RALLY_DB").ok();
        let disabled = matches!(std::env::var("RALLY_DISABLE_CHANNEL_DB").as_deref(), Ok("1") | Ok("true"));
        let filename = database_name(channel, override_name.as_deref(), disabled);
        if filename == ":memory:" {
            return PathBuf::from(":memory:");
        }
        let p = Path::new(&filename);
        if p.is_absolute() { p.to_path_buf() } else { self.data.join(p) }
    }

    /// Log file (`observability.ts` `file(local, channel)`).
    pub fn log_file(&self, channel: &str) -> PathBuf {
        if channel == "local" {
            self.log.join(format!("rally-{}.log", crate::version::sanitize(channel)))
        } else {
            self.log.join("rally.log")
        }
    }

    pub fn locks(&self) -> PathBuf {
        self.state.join("locks")
    }
}

#[cfg(test)]
mod tests {
    use super::database_name;

    #[test]
    fn release_channels_use_the_plain_name() {
        assert_eq!(database_name("latest", None, false), "rally.db");
        assert_eq!(database_name("prod", None, false), "rally.db");
    }

    #[test]
    fn non_release_channels_use_a_suffixed_name() {
        assert_eq!(database_name("local", None, false), "rally-local.db");
        assert_eq!(database_name("foo/bar", None, false), "rally-foo-bar.db");
    }

    #[test]
    fn disable_switch_forces_the_plain_name() {
        assert_eq!(database_name("local", None, true), "rally.db");
    }

    #[test]
    fn env_override_wins_verbatim() {
        assert_eq!(database_name("local", Some("/tmp/x.db"), false), "/tmp/x.db");
        assert_eq!(database_name("local", Some(":memory:"), false), ":memory:");
    }
}
