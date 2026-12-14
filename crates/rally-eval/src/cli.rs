//! The `rally-eval` command line.
//!
//! Modes are explicit:
//!
//! - `--dry-run` validates the manifest and fixtures, lists tasks, makes no model calls.
//! - `--mode mocked` runs against the scripted local provider (deterministic, offline).
//! - `--mode live --live --budget <file>` runs real models. Both the flag and
//!   the budget are required; neither alone is enough.

use std::path::PathBuf;

use clap::{Parser, ValueEnum};

use crate::result::RunMode;
use crate::runner::{self, RunOptions};

#[derive(Debug, Parser)]
#[command(
    name = "rally-eval",
    version,
    about = "Reproducible evaluation framework for rally"
)]
pub struct Cli {
    /// Pinned dataset manifest (JSON).
    #[arg(long)]
    pub dataset: PathBuf,
    /// Validate the manifest and fixtures, list tasks, make no model calls.
    #[arg(long)]
    pub dry_run: bool,
    /// Execution mode: mocked (scripted local provider) or live (real models).
    #[arg(long, value_enum)]
    pub mode: Option<ModeArg>,
    /// Required with --mode live: acknowledge that real model calls will be billed.
    #[arg(long)]
    pub live: bool,
    /// Required with --mode live: budget JSON (max_tokens, max_cost_usd, max_concurrency, max_wall_clock_s).
    #[arg(long)]
    pub budget: Option<PathBuf>,
    /// Only run these task ids (repeatable).
    #[arg(long = "task")]
    pub tasks: Vec<String>,
    /// Output directory (default: target/rally-eval, already git-ignored).
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// rally binary (default: RALLY_BIN, then rally.binary in the manifest).
    #[arg(long)]
    pub rally_bin: Option<PathBuf>,
    /// Keep the isolated homes and workspaces of passing tasks for inspection.
    #[arg(long)]
    pub keep: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ModeArg {
    Mocked,
    Live,
}

/// Resolve the flags into one mode. The live gate is two independent keys.
pub fn resolve_mode(cli: &Cli) -> anyhow::Result<RunMode> {
    if cli.dry_run {
        return Ok(RunMode::DryRun);
    }
    match cli.mode {
        Some(ModeArg::Mocked) => Ok(RunMode::Mocked),
        Some(ModeArg::Live) => {
            if !cli.live {
                anyhow::bail!("live mode needs --live: it makes real, billed model calls");
            }
            if cli.budget.is_none() {
                anyhow::bail!("live mode needs --budget <file>");
            }
            Ok(RunMode::Live)
        }
        None => anyhow::bail!("pass --dry-run or --mode mocked|live"),
    }
}

/// Run the CLI and return the process exit code (0 = every task matched its expected outcome).
pub async fn execute(cli: Cli) -> anyhow::Result<u8> {
    let mode = resolve_mode(&cli)?;
    let out_dir = cli
        .out
        .clone()
        .unwrap_or_else(|| PathBuf::from("target/rally-eval"));
    let outcome = runner::run(RunOptions {
        dataset: cli.dataset,
        out_dir,
        mode,
        tasks: cli.tasks,
        rally_bin: cli.rally_bin,
        budget: cli.budget,
        keep: cli.keep,
    })
    .await?;
    let Some(result) = outcome.result else {
        return Ok(0);
    };
    let s = &result.summary;
    println!(
        "\n{} tasks: {} run, {} skipped | matched {}, unmatched {} | errors {} | tokens {} | cost ${:.4}",
        s.tasks_total,
        s.tasks_run,
        s.tasks_skipped,
        s.matched_expected,
        s.unmatched_expected,
        s.errors,
        s.total_tokens,
        s.total_cost_usd
    );
    if let Some(path) = outcome.path {
        println!("result: {}", path.display());
    }
    Ok(if s.unmatched_expected == 0 && s.errors == 0 {
        0
    } else {
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cli(mode: Option<ModeArg>, live: bool, budget: bool, dry: bool) -> Cli {
        Cli {
            dataset: PathBuf::from("manifest.json"),
            dry_run: dry,
            mode,
            live,
            budget: budget.then(|| PathBuf::from("budget.json")),
            tasks: vec![],
            out: None,
            rally_bin: None,
            keep: false,
        }
    }

    #[test]
    fn live_needs_both_the_flag_and_the_budget() {
        let err = resolve_mode(&cli(Some(ModeArg::Live), false, true, false))
            .unwrap_err()
            .to_string();
        assert!(err.contains("--live"), "{err}");
        let err = resolve_mode(&cli(Some(ModeArg::Live), true, false, false))
            .unwrap_err()
            .to_string();
        assert!(err.contains("--budget"), "{err}");
        assert!(resolve_mode(&cli(Some(ModeArg::Live), true, true, false)).is_ok());
    }

    #[test]
    fn mocked_and_dry_run_resolve_without_gates() {
        assert_eq!(
            resolve_mode(&cli(Some(ModeArg::Mocked), false, false, false)).unwrap(),
            RunMode::Mocked
        );
        assert_eq!(
            resolve_mode(&cli(None, false, false, true)).unwrap(),
            RunMode::DryRun
        );
        assert!(resolve_mode(&cli(None, false, false, false)).is_err());
    }
}
