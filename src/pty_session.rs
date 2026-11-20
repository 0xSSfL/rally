//! Spawn coding-CLI sessions into a real pty, emulate their output.

use anyhow::{anyhow, Result};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use std::io::Read;
use std::num::NonZeroU16;
use std::path::Path;
use std::sync::{Arc, Mutex};

use vt100::Parser;

use crate::models::*;

pub const SCREEN_ROWS_DEFAULT: u16 = 30;
pub const SCREEN_COLS_DEFAULT: u16 = 110;
pub const SCROLLBACK_ROWS: usize = 2000;

/// Spawn a CLI session: locally (`ssh`-less) or on a server (via ssh in the pane).
pub fn spawn_cli_session(
    spec: &SessionSpec,
    provider: &Provider,
    machine: &Machine,
) -> Result<CliState> {
    let cmd = provider.command_or_empty();
    if cmd.is_empty() {
        return Err(anyhow!("provider {} has no command", provider.id));
    }
    if machine.is_local() {
        spawn_in_pty(
            cmd,
            spec.cwd.as_deref(),
            &provider.env,
            &spec.id,
            spec.model.as_deref(),
        )
    } else {
        let ssh = machine
            .ssh
            .as_ref()
            .ok_or_else(|| anyhow!("machine {} has no ssh target", machine.id))?;
        let mut argv = ssh_args(ssh);
        argv.push(remote_command(&cmd, spec.cwd.as_deref()));
        spawn_in_pty(argv, None, &[], &spec.id, None)
    }
}

/// Spawn a remote API session: an ssh pane that runs `rally api-relay`
/// on the machine — the chat and the HTTP call happen on the machine.
pub fn spawn_remote_api_session(ssh: &SshTarget, api: &ApiConfig) -> Result<CliState> {
    let mut argv = ssh_args(ssh);
    argv.push("rally".to_string());
    argv.push("api-relay".to_string());
    argv.push("--base-url".to_string());
    argv.push(api.base_url.clone());
    argv.push("--model".to_string());
    argv.push(api.model.clone());
    argv.push("--key-env".to_string());
    argv.push(api.api_key_env.clone());
    spawn_in_pty(argv, None, &[], "api-relay", None)
}

/// Spawn `argv` in a new pty. `cwd` and `env` are honored when set and valid
/// (env names read from the current process environment).
fn spawn_in_pty(
    argv: Vec<String>,
    cwd: Option<&str>,
    env: &[String],
    label: &str,
    model: Option<&str>,
) -> Result<CliState> {
    let system = native_pty_system();
    let size = PtySize {
        rows: SCREEN_ROWS_DEFAULT,
        cols: SCREEN_COLS_DEFAULT,
        pixel_width: 0,
        pixel_height: 0,
    };
    let pair = system
        .openpty(size)
        .map_err(|e| anyhow!("opening pty: {e}"))?;

    let mut builder = CommandBuilder::new(&argv[0]);
    builder.args(&argv[1..]);
    if let Some(cwd) = cwd.filter(|c| Path::new(c).is_dir()) {
        builder.cwd(cwd);
    }
    for var in env {
        if let Ok(v) = std::env::var(var) {
            builder.env(var, v);
        }
    }
    // Rally-style per-run model override: never edit the user's config.
    if let Some(model) = model.filter(|m| !m.is_empty() && *m != "default") {
        if argv[0] == "opencode" {
            // opencode accepts a config override through this env var.
            builder.env(
                "OPENCODE_CONFIG_CONTENT",
                format!(r#"{{"model":"{}"}}"#, model.replace('"', "")),
            );
        } else if argv[0] == "codex" || argv[0] == "claude" {
            builder.arg("--model");
            builder.arg(model);
        }
    }

    let child = pair
        .slave
        .spawn_command(builder)
        .map_err(|e| {
            // portable-pty reports a missing executable with a debug dump of
            // the entire PATH ("No viable candidates found in PATH \"...\"").
            // Keep errors short and readable in the TUI.
            let msg = e.to_string();
            if msg.contains("No viable candidates found in PATH") {
                anyhow!("spawning {}: command not found in PATH", argv[0])
            } else {
                anyhow!(
                    "spawning {}: {}",
                    argv[0],
                    msg.lines().next().unwrap_or(&msg)
                )
            }
        })?;
    let master = pair.master;

    let reader = master
        .try_clone_reader()
        .map_err(|e| anyhow!("cloning master reader: {e}"))?;
    let writer = master
        .take_writer()
        .map_err(|e| anyhow!("taking master writer: {e}"))?;

    let screen = Arc::new(Mutex::new(Parser::new(
        NonZeroU16::new(size.rows).unwrap(),
        NonZeroU16::new(size.cols).unwrap(),
        SCROLLBACK_ROWS,
    )));

    std::thread::Builder::new()
        .name(format!("pty-{label}"))
        .spawn({
            let screen = Arc::clone(&screen);
            move || {
                let mut reader = reader;
                let mut buf = [0u8; 4096];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => screen.lock().unwrap().process(&buf[..n]),
                    }
                }
            }
        })?;

    Ok(CliState {
        screen: Some(screen),
        writer: Some(writer),
        master: Some(master),
        child: Some(child),
        scrollback: 0,
    })
}

/// ssh arguments for a target.
pub fn ssh_args(ssh: &SshTarget) -> Vec<String> {
    // The first element is the program — every caller passes this vector to
    // Command/CommandBuilder directly (environment checks, remote chats,
    // remote sessions). Without it, "-p" is executed as the command.
    let mut args = vec!["ssh".to_string()];
    if let Some(id) = &ssh.identity {
        args.push("-i".to_string());
        args.push(id.clone());
    }
    if ssh.port != 22 {
        args.push("-p".to_string());
        args.push(ssh.port.to_string());
    }
    let target = match &ssh.user {
        Some(u) if !u.is_empty() => format!("{}@{}", u, ssh.host),
        _ => ssh.host.clone(),
    };
    args.push(target);
    args
}

/// Build the shell command run on the remote side of ssh.
///
/// `ssh host '<cmd>'` runs the command in a non-interactive, non-login
/// shell, so the user's profile is not sourced and PATH entries such as
/// `~/.local/bin` or `~/.opencode/bin` are missing. Run the command in a
/// login shell so `~/.profile` (and therefore the user's PATH) applies.
///
/// Note: shell functions/aliases from `.bashrc` are not loaded; providers
/// that need extra flags should put them in `command` explicitly.
fn remote_command(cmd: &[String], cwd: Option<&str>) -> String {
    let mut s = String::new();
    if let Some(c) = cwd.filter(|c| !c.trim().is_empty()) {
        s.push_str(&format!("cd {}; ", shell_quote(c.trim())));
    }
    s.push_str("exec ");
    for part in cmd {
        s.push_str(&shell_quote(part));
        s.push(' ');
    }
    format!("bash -lc {}", shell_quote(s.trim_end()))
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quote_roundtrips_simple_and_nasty_paths() {
        assert_eq!(shell_quote("/home/a/b"), "'/home/a/b'");
        assert_eq!(shell_quote("/path/with space"), "'/path/with space'");
        assert_eq!(shell_quote("/it's/there"), "'/it'\\''s/there'");
    }

    #[test]
    fn remote_command_runs_in_login_shell() {
        let cmd = vec!["claude".to_string()];
        // `ssh host 'cmd'` runs a non-interactive, non-login shell, so the
        // user's PATH (~/.local/bin, ~/.opencode/bin, …) is missing.
        // Wrap the command in a login bash.
        assert_eq!(
            remote_command(&cmd, Some("/srv/app")),
            "bash -lc 'cd '\\''/srv/app'\\''; exec '\\''claude'\\'''"
        );
        assert_eq!(
            remote_command(&cmd, None),
            "bash -lc 'exec '\\''claude'\\'''"
        );
    }

    #[test]
    fn remote_command_quotes_paths_with_spaces() {
        let cmd = vec!["codex".to_string()];
        assert_eq!(
            remote_command(&cmd, Some("/path/with space")),
            "bash -lc 'cd '\\''/path/with space'\\''; exec '\\''codex'\\'''"
        );
    }

    #[test]
    fn ssh_args_with_port_and_user() {
        let ssh = SshTarget {
            host: "h".to_string(),
            port: 7264,
            user: Some("sstadg".to_string()),
            identity: None,
        };
        assert_eq!(
            ssh_args(&ssh),
            vec!["ssh", "-p", "7264", "sstadg@h"]
        );
    }
}
