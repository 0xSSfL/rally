//! `opencode` — the command line interface (port of `packages/cli`).

mod acp;
mod askpass;
mod clack;
mod cli;
mod client;
mod commands;
mod connection;
mod release;
mod remote_tunnel;
mod port_owner;
mod run;
mod runtime;
mod serve;
mod service;
mod shutdown;
mod signals;
mod term;
mod ui;
mod web_ui;

use cli::Outcome;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// The rally build, e.g. `1.2.0+abc1234` (release tag and commit): `RALLY_BUILD_VERSION`, set by the release
/// workflow or worked out from `git describe` by build.rs. Only `--version` and the log show it; everything
/// opencode-compatible (user agent, plugins, service registration) keeps `rally_util::version::VERSION`.
pub const BUILD: Option<&str> = match option_env!("RALLY_BUILD_VERSION") {
    Some(v) if !v.is_empty() => Some(v),
    _ => None,
};

fn main() {
    // The native voice helper (spawned by dictation and `rally voice
    // transcribe` as this same binary with `--rally-voice-worker ...`) runs
    // before everything else: no proxy setup, config, logging, provider store,
    // plugin loading or runtime. Collecting the args is the only work done
    // before it decides.
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = rally_voice::native::maybe_run_worker(&argv) {
        std::process::exit(code);
    }
    // Keep requests to the local service off any proxy (`index.ts`): both spellings get the merged list, which every
    // child process inherits.
    // SAFETY: no threads or other work have started yet; only the args were
    // collected above.
    unsafe { rally_util::proxy::merge_process_no_proxy() };
    // SSH askpass helper mode never parses CLI args (`index.ts:23-26`). The `OPENCODE_SSH_ASKPASS_*`
    // names stay as they are: they are handed to the helper (this same binary, spawned by ssh).
    if std::env::var_os("OPENCODE_SSH_ASKPASS_PORT").is_some_and(|v| !v.is_empty()) {
        std::process::exit(askpass::run());
    }
    let _ = connection::startup_dir();
    let root = cli::spec::root();
    let outcome = cli::resolve(&root, &argv);

    // Internal: print the decoded handler input like the TS framework would (`tests/parse.rs`).
    if let Outcome::Run(inv) = &outcome
        && rally_util::variable::env_var("CLI_PARSE_DUMP").as_deref() == Some("1")
    {
        println!("HANDLER {} {} {}", inv.leaf(), inv.input.dump(), inv.settings.dump());
        return;
    }
    if let Outcome::Run(inv) = &outcome {
        cli::set_settings(inv.settings.clone());
    }

    // `Global` (rally's own directories; `$OPENCODE_CONFIG_DIR` is deliberately ignored) is
    // acquired for every command: it creates the standard directories.
    let global = match rally_util::Global::acquire() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(1);
        }
    };

    // Executables a Windows upgrade moved aside (no-op elsewhere).
    release::cleanup_old();
    let outcome = match outcome {
        Outcome::Wizard { path } => match cli::run_wizard(&root, &argv, &path) {
            Ok(outcome) => {
                if let Outcome::Run(inv) = &outcome {
                    cli::set_settings(inv.settings.clone());
                }
                outcome
            }
            Err(code) => std::process::exit(code),
        },
        other => other,
    };
    let inv = match outcome {
        Outcome::Run(inv) => inv,
        other => std::process::exit(cli::emit(&root, &other)),
    };
    if inv.print_logs {
        unsafe { std::env::set_var("RALLY_PRINT_LOGS", "1") };
    }
    let role = if inv.name == "serve" { "server" } else { "cli" };
    rally_util::log::init(&global.log_file(rally_util::version::CHANNEL), role, inv.log_level.as_deref());
    rally_util::panic::install();
    tracing::info!(
        version = rally_util::version::VERSION,
        build = BUILD.unwrap_or(""),
        channel = rally_util::version::CHANNEL,
        local = rally_util::version::local(),
        args = %serde_json::to_string(&rally_util::redact::redact_argv(&argv)).unwrap_or_default(),
        "cli starting"
    );

    // `serve --service` loads the service's saved environment itself (723a2f689): Desktop, systemd and
    // direct launches start it without the variables a CLI-spawned service inherits. Upstream merges it
    // after the incumbent check; nothing before that check reads these variables (its probe ignores
    // proxy settings, and an incumbent ends the process), so merging it here, before the runtime's
    // threads start, is equivalent.
    if inv.name == "serve" && inv.input.flag("service") && !inv.input.flag("stdio") {
        for (key, value) in service::ServiceConfig::new(&global).read().env.unwrap_or_default() {
            // SAFETY: single-threaded here except the log-trim thread, which never reads the environment.
            unsafe { std::env::set_var(key, value) };
        }
    }

    // The runtime's threads poll large futures (a session's turn, a provider call), so they get the stack the main
    // thread has (8 MiB; see build.rs for Windows) instead of tokio's 2 MiB. Pages are committed only as used.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(8 << 20)
        .build()
        .expect("tokio runtime");
    // `run` and `serve` cancel their own work on a stop signal and return. The
    // voice commands that own a blocking worker do the same, so a download can
    // remove its partial file and the STT helper can be shut down before the
    // process exits; any other command is interrupted.
    let graceful = matches!(inv.name.as_str(), "run" | "serve" | "voice download" | "voice transcribe" | "voice bench");
    let code = rt.block_on(async move {
        signals::install(!graceful);
        let dispatched = if graceful {
            commands::dispatch(&global, &inv).await
        } else {
            tokio::select! {
                r = commands::dispatch(&global, &inv) => r,
                name = signals::stopped() => Ok(signals::exit_code(name)),
            }
        };
        signals::finish_deferred().await;
        match dispatched {
            Ok(code) => code,
            Err(e) => {
                tracing::error!(cause = %rally_util::redact::redact_text(&e.to_string()), args = %serde_json::to_string(&rally_util::redact::redact_argv(&argv)).unwrap_or_default(), "cli process failed");
                if e.downcast_ref::<remote_tunnel::Inspected>().is_some() {
                    term::write_stderr(&format!("{e}\n"));
                } else {
                    term::write_stderr(&format!("Error: {e}\n"));
                }
                1
            }
        }
    });
    rt.shutdown_timeout(std::time::Duration::from_millis(100));
    // `defaultTeardown`: an interrupted process exits 130, or 143 after a SIGTERM, whatever the command reported.
    let code = signals::received().map(signals::exit_code).unwrap_or(code);
    // process.exit drops output still queued for a pipe; ending the streams waits for it.
    {
        use std::io::Write;
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
    }
    std::process::exit(code);
}
