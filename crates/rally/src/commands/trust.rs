//! `rally trust status|grant|revoke [path]` — workspace trust for project configuration.
//! Decisions live only in Rally's own config directory; granting approves the exact executable
//! definitions present now, so a later edit re-prompts.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use rally_config::load::{Loader, TrustPrompt};
use rally_util::Global;

use crate::cli::parse::Input;
use crate::term::{EOL, write_stdout};

fn workspace(input: &Input) -> PathBuf {
    let raw = match input.str("path") {
        Some(path) => rally_config::discovery::absolute(Path::new(&path)),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    std::fs::canonicalize(&raw).unwrap_or(raw)
}

fn shown(path: &Path) -> String {
    rally_config::trust::display_safe(&path.display().to_string())
}

fn prompt_for(global: &Global, workspace: &Path) -> anyhow::Result<Option<TrustPrompt>> {
    let loader = Loader::new(
        global,
        workspace.to_path_buf(),
        rally_config::discovery::Options::from_env(),
    );
    let sources = loader.discover();
    Ok(loader.trust_prompt(&sources)?)
}

fn held_text(prompt: &TrustPrompt) -> String {
    let mut out = format!(
        "Workspace: {}{}This workspace's project configuration wants to:{}",
        shown(&prompt.workspace),
        EOL,
        EOL
    );
    for held in &prompt.held {
        out.push_str(&format!("  - {}: {}{}", held.kind, held.detail, EOL));
    }
    out
}

pub fn status(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let workspace = workspace(input);
    match prompt_for(global, &workspace)? {
        None => write_stdout(&format!(
            "Trusted (or nothing executable to approve): {}{}",
            shown(&workspace),
            EOL
        )),
        Some(prompt) => {
            write_stdout(&format!("Not trusted: {}{}", shown(&workspace), EOL));
            write_stdout(&held_text(&prompt));
            write_stdout(&format!(
                "These stay held back until you run `rally trust grant`.{}",
                EOL
            ));
        }
    }
    Ok(0)
}

pub fn grant(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let workspace = workspace(input);
    match prompt_for(global, &workspace)? {
        None => write_stdout(&format!(
            "Nothing to approve for {}{}",
            shown(&workspace),
            EOL
        )),
        Some(prompt) => {
            write_stdout(&held_text(&prompt));
            if !std::io::stdin().is_terminal() {
                write_stdout(&format!(
                    "Refusing to grant without a terminal confirmation. Review above, then run `rally trust grant` interactively.{}",
                    EOL
                ));
                return Ok(1);
            }
            eprint!("Trust this workspace? [y/N] ");
            let _ = std::io::stderr().flush();
            let mut answer = String::new();
            std::io::stdin().read_line(&mut answer)?;
            if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                write_stdout(&format!("Not trusted: {}{}", shown(&workspace), EOL));
                return Ok(1);
            }
            let fingerprint = prompt.fingerprint.clone();
            rally_config::trust::Store::update(&global.config, |store| {
                store.trust(&workspace, fingerprint);
            })?;
            write_stdout(&format!("Trusted: {}{}", shown(&workspace), EOL));
        }
    }
    Ok(0)
}

pub fn revoke(global: &Global, input: &Input) -> anyhow::Result<i32> {
    let workspace = workspace(input);
    let mut revoked = false;
    rally_config::trust::Store::update(&global.config, |store| {
        revoked = store.revoke(&workspace);
    })?;
    if revoked {
        write_stdout(&format!("Trust revoked: {}{}", shown(&workspace), EOL));
    } else {
        write_stdout(&format!("Was not trusted: {}{}", shown(&workspace), EOL));
    }
    Ok(0)
}

/// Interactive trust prompt before an interactive session boots a location. Headless runs
/// (no TTY) never prompt and stay untrusted. Declining continues with definitions held back.
pub fn maybe_prompt(global: &Global, workspace: &Path) {
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return;
    }
    let Ok(Some(prompt)) = prompt_for(global, workspace) else {
        return;
    };
    eprint!(
        "{}{}Trust this workspace? Its project configuration will be able to run the above. [y/N] ",
        held_text(&prompt).replace(EOL, "\n"),
        ""
    );
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return;
    }
    if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        let fingerprint = prompt.fingerprint.clone();
        if let Err(error) = rally_config::trust::Store::update(&global.config, |store| {
            store.trust(workspace, fingerprint);
        }) {
            eprintln!("Could not save trust decision: {error}");
        }
    } else {
        eprintln!(
            "Continuing with project configuration held back. Run `rally trust grant` to approve later."
        );
    }
}
