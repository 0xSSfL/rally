//! Executing a dataset: one isolated workspace per task, one rally invocation
//! per step, an independent verifier outside the agent's workspace, and one
//! attributable [`TaskResult`] per task.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use chrono::{SecondsFormat, Utc};
use futures::StreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;

use crate::accounting::{self, ParsedRun};
use crate::adapters::{Adapter, AdapterSource, StubAdapter};
use crate::budget::{BudgetFile, BudgetTracker, Reservation, SharedBudget, try_reserve};
use crate::manifest::{Invocation, LoadedManifest, Manifest, Task, TaskMode};
use crate::mock::{MockScript, MockServer};
use crate::pricing::{self, CostEstimate, PricingBasis, RouteKind};
use crate::redact::{redact, redact_stream};
use crate::result::{
    self, AdapterIdentity, ConfigFileRecord, ContextConfiguration, CostKind, CostRecord,
    DatasetIdentity, EvalResult, ExecutionRecord, InvocationRecord, InvocationSpec, ModelIdentity,
    RallyIdentity, Reconciliation, RunIdentity, RunMode, TaskOutcome, TaskResult, TaskSpecRecord,
    TokenCounts, ToolCallCount, ToolPermissionsRecord, UsageRecord, VerificationRecord,
    WorkspaceRecord,
};
use crate::scratch;

/// Captured streams are persisted only redacted and bounded.
const ARTIFACT_MAX_LINE: usize = 8 * 1024;
const ARTIFACT_MAX_TOTAL: usize = 2 * 1024 * 1024;

pub struct RunOptions {
    pub dataset: PathBuf,
    pub out_dir: PathBuf,
    pub mode: RunMode,
    pub tasks: Vec<String>,
    pub rally_bin: Option<PathBuf>,
    pub budget: Option<PathBuf>,
    pub keep: bool,
}

pub struct RunOutcome {
    /// `None` for a dry run.
    pub result: Option<EvalResult>,
    pub path: Option<PathBuf>,
}

/// The isolated HOME/XDG roots a child process sees.
struct Isolated {
    home: PathBuf,
    config_root: PathBuf,
    data_root: PathBuf,
    state_root: PathBuf,
    cache_root: PathBuf,
    tmp: PathBuf,
}

impl Isolated {
    fn create(home: &Path) -> std::io::Result<Self> {
        let s = Self {
            home: home.to_path_buf(),
            config_root: home.join(".config"),
            data_root: home.join(".local/share"),
            state_root: home.join(".local/state"),
            cache_root: home.join(".cache"),
            tmp: home.join("tmp"),
        };
        for dir in [
            &s.home,
            &s.config_root,
            &s.data_root,
            &s.state_root,
            &s.cache_root,
            &s.tmp,
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(s)
    }

    fn rally_config_dir(&self) -> PathBuf {
        self.config_root.join("rally")
    }

    fn env_names(&self, mocked: bool) -> Vec<String> {
        vec![
            "HOME",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
            "TMPDIR",
            "PATH",
            "SHELL",
            "NO_COLOR",
            "TERM",
        ]
        .into_iter()
        .map(String::from)
        .chain(mocked.then(|| "RALLY_DISABLE_MODELS_FETCH".to_string()))
        .collect()
    }

    fn command(&self, program: &Path) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(program);
        cmd.env_clear();
        if let Some(path) = std::env::var_os("PATH") {
            cmd.env("PATH", path);
        }
        cmd.env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config_root)
            .env("XDG_DATA_HOME", &self.data_root)
            .env("XDG_STATE_HOME", &self.state_root)
            .env("XDG_CACHE_HOME", &self.cache_root)
            .env("TMPDIR", &self.tmp)
            .env("SHELL", "/bin/sh")
            .env("NO_COLOR", "1")
            .env("TERM", "dumb");
        cmd
    }
}

struct ProcOutput {
    exit: Option<i32>,
    signal: Option<i32>,
    timed_out: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    duration_ms: u64,
}

async fn run_process(
    mut cmd: tokio::process::Command,
    timeout: Duration,
) -> anyhow::Result<ProcOutput> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let started = Instant::now();
    let mut child = cmd.spawn().context("spawning the child process")?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let out_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf).await;
        buf
    });
    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        buf
    });
    let status = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(status) => Some(status?),
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            None
        }
    };
    let stdout = out_task.await.unwrap_or_default();
    let stderr = err_task.await.unwrap_or_default();
    #[cfg(unix)]
    let signal = status
        .as_ref()
        .and_then(std::os::unix::process::ExitStatusExt::signal);
    #[cfg(not(unix))]
    let signal = None;
    Ok(ProcOutput {
        exit: status.as_ref().and_then(|s| s.code()),
        signal,
        timed_out: status.is_none(),
        stdout,
        stderr,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut start = text.len() - max;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &text[start..])
}

fn git(repo: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn version_line(bin: &Path) -> String {
    let out = std::process::Command::new(bin)
        .arg("--version")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .output();
    match out {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if stdout.is_empty() {
                String::from_utf8_lossy(&out.stderr).trim().to_string()
            } else {
                stdout
            }
        }
        Err(e) => format!("unavailable: {e}"),
    }
}

fn locate_binary(manifest: &Manifest, override_path: Option<&Path>) -> anyhow::Result<PathBuf> {
    let candidate = override_path
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("RALLY_BIN").map(PathBuf::from))
        .unwrap_or_else(|| manifest.rally.binary.clone());
    if !candidate.is_file() {
        bail!(
            "rally binary {} not found; build it with `cargo build -p rally` or pass --rally-bin / RALLY_BIN",
            candidate.display()
        );
    }
    Ok(std::fs::canonicalize(&candidate).unwrap_or(candidate))
}

fn model_pin(manifest: &Manifest) -> String {
    let mut pin = format!("{}/{}", manifest.model.provider_id, manifest.model.model_id);
    if let Some(variant) = &manifest.model.variant {
        pin.push('#');
        pin.push_str(variant);
    }
    pin
}

fn write_mock_config(
    isolated: &Isolated,
    base_url: &str,
    manifest: &Manifest,
) -> anyhow::Result<Value> {
    let mut providers = serde_json::Map::new();
    providers.insert(
        manifest.model.provider_id.clone(),
        json!({
            "name": "Eval Mock",
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": {"baseURL": base_url, "apiKey": "eval-mock"},
            "models": {
                manifest.model.model_id.clone(): {
                    "name": "Eval Mock Model",
                    "limit": {"context": manifest.model.limit.context, "output": manifest.model.limit.output}
                }
            }
        }),
    );
    let rally_json = json!({"model": model_pin(manifest), "providers": Value::Object(providers)});
    let dir = isolated.rally_config_dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("rally.json"),
        serde_json::to_vec_pretty(&rally_json)?,
    )?;
    let cli = json!({"router": {"enabled": false}});
    std::fs::write(dir.join("cli.json"), serde_json::to_vec_pretty(&cli)?)?;
    Ok(rally_json)
}

fn copy_live_config(isolated: &Isolated) -> anyhow::Result<()> {
    let home = std::env::var_os("HOME").context("live mode needs HOME to find the rally config")?;
    let home = PathBuf::from(home);
    let source = home.join(".config/rally");
    if source.is_dir() {
        scratch::copy_dir_all(&source, &isolated.rally_config_dir())?;
    }
    // Credentials live in rally's database, so a live run needs a copy of it in
    // the isolated data directory. No credential-specific environment variable
    // is passed to the child: it sees only the standard HOME/XDG locations, and
    // a Drop guard deletes the isolated HOME on every exit path. This is
    // containment, not a security boundary: the agent runs as the same user and
    // can read the copy while the run is active (a broker would need runtime
    // changes outside this crate).
    let data = home.join(".local/share/rally");
    if data.is_dir() {
        let target = isolated.data_root.join("rally");
        std::fs::create_dir_all(&target)?;
        let mut entries: Vec<_> = std::fs::read_dir(&data)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("rally")
                && (name.ends_with(".db") || name.ends_with(".db-wal") || name.ends_with(".db-shm"))
            {
                std::fs::copy(entry.path(), target.join(&name))?;
            }
        }
    }
    Ok(())
}

/// Config file digests with the volatile mock port normalised away.
fn config_records(rally_json: &Value, config_dir: &Path) -> anyhow::Result<Vec<ConfigFileRecord>> {
    let mut normalised = rally_json.clone();
    if let Some(providers) = normalised
        .get_mut("providers")
        .and_then(Value::as_object_mut)
    {
        for provider in providers.values_mut() {
            if provider.pointer("/settings/baseURL").is_some() {
                provider["settings"]["baseURL"] = json!("<mock-base-url>");
            }
        }
    }
    let mut records = vec![ConfigFileRecord {
        path: "rally/rally.json".into(),
        sha256: sha256_hex(&serde_json::to_vec(&normalised)?),
    }];
    let cli = config_dir.join("cli.json");
    if cli.is_file() {
        records.push(ConfigFileRecord {
            path: "rally/cli.json".into(),
            sha256: scratch::hash_file(&cli)?,
        });
    }
    Ok(records)
}

fn build_argv(
    manifest: &Manifest,
    bin: &Path,
    inv: &Invocation,
    session: Option<&str>,
) -> Vec<String> {
    let mut argv = vec![
        bin.display().to_string(),
        "run".into(),
        "--standalone".into(),
        "--format".into(),
        "json".into(),
    ];
    if manifest.tool_permissions.auto {
        argv.push("--auto".into());
    }
    argv.push("--model".into());
    argv.push(model_pin(manifest));
    if let Some(agent) = &manifest.tool_permissions.agent {
        argv.push("--agent".into());
        argv.push(agent.clone());
    }
    argv.extend(manifest.rally.extra_args.iter().cloned());
    for arg in &inv.extra_args {
        argv.push(arg.replace("{session}", session.unwrap_or("")));
    }
    argv.push(inv.message.clone());
    argv
}

struct Ctx<'a> {
    manifest: &'a Manifest,
    bin: &'a Path,
    mode: RunMode,
    run_dir: &'a Path,
    keep: bool,
    budget: &'a SharedBudget,
    /// The route detected from the local config (live runs); unknown otherwise.
    route: RouteKind,
}

pub async fn run(opts: RunOptions) -> anyhow::Result<RunOutcome> {
    let loaded = LoadedManifest::load(&opts.dataset)?;
    loaded.manifest.validate()?;
    let manifest = loaded.manifest.clone();
    let adapter = StubAdapter;
    let all_tasks = adapter
        .tasks(&AdapterSource::LocalManifest(loaded.path.clone()))
        .map_err(|e| anyhow::anyhow!(e))?;
    let selected: Vec<Task> = all_tasks
        .into_iter()
        .filter(|t| opts.tasks.is_empty() || opts.tasks.contains(&t.id))
        .collect();
    if selected.is_empty() {
        bail!("no task matches the filter");
    }
    if opts.mode == RunMode::DryRun {
        dry_run(&loaded, &selected, opts.rally_bin.as_deref());
        return Ok(RunOutcome {
            result: None,
            path: None,
        });
    }

    let bin = locate_binary(&manifest, opts.rally_bin.as_deref())?;
    let rally = RallyIdentity {
        binary: bin.display().to_string(),
        binary_sha256: scratch::hash_file(&bin)?,
        version_line: version_line(&bin),
        checkout_commit: manifest
            .rally
            .repo
            .as_deref()
            .and_then(|repo| git(repo, &["rev-parse", "HEAD"]))
            .unwrap_or_else(|| "unknown".into()),
        dirty: manifest
            .rally
            .repo
            .as_deref()
            .and_then(|repo| git(repo, &["status", "--porcelain"]))
            .is_some_and(|status| !status.is_empty()),
        repo: manifest
            .rally
            .repo
            .as_ref()
            .map(|p| p.display().to_string()),
    };
    let budget = match opts.mode {
        RunMode::DryRun => None,
        RunMode::Live => {
            let path = opts
                .budget
                .as_deref()
                .context("live mode requires --budget <file>")?;
            Some(BudgetFile::load(path)?)
        }
        // A budget is optional for mocked runs; the CLI only requires it live.
        RunMode::Mocked => opts.budget.as_deref().map(BudgetFile::load).transpose()?,
    };
    let concurrency = budget
        .as_ref()
        .map(|b| b.max_concurrency)
        .unwrap_or(1)
        .max(1);
    let started_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let run_id = {
        let seed = format!(
            "{}:{}:{:?}:{started_at}",
            loaded.sha256, rally.binary_sha256, opts.mode
        );
        format!(
            "{}-{}",
            Utc::now().format("%Y%m%dT%H%M%SZ"),
            &sha256_hex(seed.as_bytes())[..8]
        )
    };
    let out_dir = std::path::absolute(&opts.out_dir)?;
    // Scratch state lives under TMPDIR, never inside the rally checkout: config
    // discovery walks ancestors, so a workspace under the repo would inherit
    // the repo's own AGENTS.md and config.
    let mut scratch_root = scratch::ScratchDir::create("rally-eval-run")?;
    let run_dir = scratch_root.path().to_path_buf();

    let probe_home = run_dir.join("probe-home");
    let probe = Isolated::create(&probe_home)?;
    // The route the resolved model actually takes, as far as the local config
    // shows. Detected before anything launches; it decides the live pricing gate.
    let mut route = RouteKind::Unknown;
    let config_files = match opts.mode {
        RunMode::Mocked => {
            let mock = MockServer::start(MockScript::default()).await?;
            let rally_json = write_mock_config(&probe, mock.base_url(), &manifest)?;
            let records = config_records(&rally_json, &probe.rally_config_dir())?;
            drop(mock);
            records
        }
        RunMode::Live => {
            copy_live_config(&probe)?;
            route = pricing::detect_route(&probe.rally_config_dir(), &manifest.model.provider_id);
            let rally_json = std::fs::read(probe.rally_config_dir().join("rally.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .unwrap_or(Value::Null);
            config_records(&rally_json, &probe.rally_config_dir())?
        }
        RunMode::DryRun => unreachable!(),
    };
    let _ = std::fs::remove_dir_all(&probe_home);
    if opts.mode == RunMode::Live {
        // Before the budget is spent or any request is made: an API-equivalent
        // estimate on a subscription route is not the charge, and a missing
        // price list is unknown, not zero.
        pricing::check_live_pricing(manifest.model.pricing.as_ref(), route)?;
    }

    let identity = RunIdentity {
        run_id: run_id.clone(),
        started_at,
        finished_at: String::new(),
        mode: opts.mode,
        adapter: AdapterIdentity { name: adapter.name().into(), version: adapter.version() },
        rally,
        dataset: DatasetIdentity {
            name: manifest.dataset.name.clone(),
            version: manifest.dataset.version.clone(),
            manifest: loaded.path.display().to_string(),
            manifest_sha256: loaded.sha256.clone(),
        },
        model: ModelIdentity {
            provider_id: manifest.model.provider_id.clone(),
            model_id: manifest.model.model_id.clone(),
            variant: manifest.model.variant.clone(),
        },
        model_parameters: manifest.model.parameters.clone(),
        tool_permissions: ToolPermissionsRecord {
            auto: manifest.tool_permissions.auto,
            agent: manifest.tool_permissions.agent.clone(),
            expected_tools: manifest.tool_permissions.expected_tools.clone(),
        },
        context_configuration: ContextConfiguration {
            model_pin: model_pin(&manifest),
            model_context_limit: manifest.model.limit.context,
            model_output_limit: manifest.model.limit.output,
            config_files,
            env_names: probe.env_names(opts.mode == RunMode::Mocked),
        },
        execution: ExecutionRecord {
            non_interactive: true,
            standalone: true,
            argv_template: {
                let mut argv: Vec<String> = ["<rally>", "run", "--standalone", "--format", "json"]
                    .into_iter()
                    .map(String::from)
                    .collect();
                if manifest.tool_permissions.auto {
                    argv.push("--auto".into());
                }
                argv.push("--model".into());
                argv.push(model_pin(&manifest));
                argv.push("<message>".into());
                argv
            },
            working_directory: "<task workspace>".into(),
            concurrency,
        },
        budget: budget.as_ref().map(|b| serde_json::to_value(b).unwrap_or(Value::Null)).unwrap_or(Value::Null),
        notes: vec![
            "mocked runs use a scripted local OpenAI-compatible provider; they prove accounting and lifecycle, not model quality"
                .into(),
        ],
    };
    let missing = identity.missing_required();
    if !missing.is_empty() {
        bail!(
            "refusing to run without required identity: {}",
            missing.join(", ")
        );
    }

    let tracker: SharedBudget = Arc::new(Mutex::new(budget.map(BudgetTracker::new)));
    let ctx = Ctx {
        manifest: &manifest,
        bin: &bin,
        mode: opts.mode,
        run_dir: &run_dir,
        keep: opts.keep,
        budget: &tracker,
        route,
    };
    let default_timeout = manifest.budget.per_task_timeout_s.unwrap_or(600);
    let task_mode = match opts.mode {
        RunMode::Mocked => TaskMode::Mocked,
        RunMode::Live => TaskMode::Live,
        RunMode::DryRun => unreachable!(),
    };
    // Tasks run at most `concurrency` at a time (1 unless a live budget asks
    // for more); the budget is checked before each task and charged inside
    // each invocation. Results are re-ordered to the manifest order.
    let mut stream = futures::stream::iter(selected.iter().enumerate().map(|(index, task)| {
        let tracker = Arc::clone(&tracker);
        let ctx = &ctx;
        async move {
            if !task.supports(task_mode) {
                return (
                    index,
                    skipped(
                        task,
                        default_timeout,
                        &format!("not run: task declares modes {:?}", task.modes),
                    ),
                );
            }
            if let Some(reason) = tracker
                .lock()
                .expect("budget")
                .as_ref()
                .and_then(|t| t.exceeded())
            {
                return (
                    index,
                    skipped(task, default_timeout, &format!("not run: {reason}")),
                );
            }
            (index, execute_task(ctx, task).await)
        }
    }))
    .buffer_unordered(concurrency as usize);
    let mut collected = vec![];
    while let Some((index, task_result)) = stream.next().await {
        println!(
            "[{:<6}] {:<34} {}",
            task_result.result.as_str(),
            task_result.id,
            task_result.failure.as_deref().unwrap_or("")
        );
        collected.push((index, task_result));
    }
    collected.sort_by_key(|(index, _)| *index);
    let tasks: Vec<TaskResult> = collected.into_iter().map(|(_, task)| task).collect();

    let mut result = EvalResult {
        schema_version: result::SCHEMA_VERSION,
        run: identity,
        tasks,
        summary: result::EvalResult::summarize(&[]),
    };
    result.summary = EvalResult::summarize(&result.tasks);
    result.run.finished_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    if let Some(t) = tracker.lock().expect("budget").as_ref() {
        result.run.budget = t.snapshot();
    }
    let path = result.write(&out_dir)?;
    let keep_scratch = opts.keep
        || result
            .tasks
            .iter()
            .any(|t| !matches!(t.result, TaskOutcome::Pass | TaskOutcome::Skipped));
    if keep_scratch {
        scratch_root.keep();
        eprintln!("kept run directory {}", run_dir.display());
    }
    Ok(RunOutcome {
        result: Some(result),
        path: Some(path),
    })
}

fn dry_run(loaded: &LoadedManifest, tasks: &[Task], rally_bin: Option<&Path>) {
    let manifest = &loaded.manifest;
    println!(
        "dataset:  {} {} (manifest sha256 {})",
        manifest.dataset.name, manifest.dataset.version, loaded.sha256
    );
    println!("adapter:  stub {}", crate::VERSION);
    let binary = rally_bin
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("RALLY_BIN").map(PathBuf::from))
        .unwrap_or_else(|| manifest.rally.binary.clone());
    println!(
        "rally:    {} ({})",
        binary.display(),
        if binary.is_file() {
            "found"
        } else {
            "NOT FOUND (mocked/live runs need it)"
        }
    );
    println!("model:    {}", model_pin(manifest));
    println!("tasks:    {}", tasks.len());
    for task in tasks {
        let modes: Vec<&str> = task
            .modes
            .iter()
            .map(|m| match m {
                TaskMode::Mocked => "mocked",
                TaskMode::Live => "live",
            })
            .collect();
        println!(
            "  {:<34} {:<32} modes={:<12} invocations={} fixture={} verify={} mock={}",
            task.id,
            task.category.to_string(),
            modes.join(","),
            task.invocations.len(),
            if task.repo_dir().is_dir() {
                "ok"
            } else {
                "MISSING"
            },
            if task.verify_path().is_file() {
                "ok"
            } else {
                "MISSING"
            },
            match &task.mock_script {
                Some(script) if script.is_file() => "ok",
                Some(_) => "MISSING",
                None => "-",
            }
        );
    }
    println!("dry-run: manifest and fixtures validated; no model calls made");
}

fn skipped(task: &Task, default_timeout: u64, reason: &str) -> TaskResult {
    TaskResult {
        id: task.id.clone(),
        category: task.category.to_string(),
        result: TaskOutcome::Skipped,
        expected: task.expected,
        matched_expected: false,
        task_spec: TaskSpecRecord {
            text: task.task_text.clone(),
            text_sha256: sha256_hex(task.task_text.as_bytes()),
            category: task.category.to_string(),
            fixture: task.fixture.display().to_string(),
            fixture_sha256: String::new(),
            verify: task.verify.clone(),
            expected: task.expected,
            timeout_s: task.timeout_s.unwrap_or(default_timeout),
            invocations: task
                .invocations
                .iter()
                .map(|i| InvocationSpec {
                    message: i.message.clone(),
                    message_sha256: sha256_hex(i.message.as_bytes()),
                    extra_args: i.extra_args.clone(),
                })
                .collect(),
        },
        workspace: WorkspaceRecord {
            source_fixture: task.fixture.display().to_string(),
            files: 0,
            sha256: String::new(),
        },
        invocations: vec![],
        usage: UsageRecord {
            source: "not run".into(),
            requests: 0,
            tokens: TokenCounts::default(),
            prefix_prompt_tokens: None,
            accumulated_prompt_tokens: None,
            split_source: "not run".into(),
            usage_report_baseline: None,
            usage_report: None,
            reconciliation: Reconciliation {
                status: "unavailable".into(),
                jsonl: None,
                report: None,
                delta: None,
                cost_jsonl: None,
                cost_report: None,
                cost_delta: None,
                cost_partial: false,
                note: "not run".into(),
            },
            missing: vec!["tokens".into()],
        },
        cost: CostRecord {
            rally_recorded_usd: None,
            estimated_api_equivalent_usd: None,
            pricing_provenance: None,
            pricing_basis: None,
            resolved_route: RouteKind::Unknown,
            cost_kind: CostKind::Unknown,
            estimate_unknown_reason: Some("not run".into()),
            note: "not run".into(),
        },
        tool_calls: vec![],
        verification: VerificationRecord {
            command: vec![],
            exit: None,
            verdict: "skipped".into(),
            expected: task.expected,
            matched_expected: false,
            duration_ms: 0,
            stdout_tail: String::new(),
            stderr_tail: String::new(),
        },
        failure: Some(reason.to_string()),
    }
}

async fn execute_task(ctx: &Ctx<'_>, task: &Task) -> TaskResult {
    match execute_task_inner(ctx, task).await {
        Ok(result) => result,
        Err(error) => {
            let mut result = skipped(
                task,
                ctx.manifest.budget.per_task_timeout_s.unwrap_or(600),
                &format!("framework error: {error:#}"),
            );
            result.result = TaskOutcome::Error;
            result
        }
    }
}

/// Removes credential material on every exit path, and the whole task
/// directory when the task passed and the run is not keeping workspaces.
struct TaskGuard {
    task_dir: PathBuf,
    discard_all: bool,
}

impl TaskGuard {
    fn new(task_dir: PathBuf) -> Self {
        Self {
            task_dir,
            discard_all: false,
        }
    }

    fn discard_all(&mut self) {
        self.discard_all = true;
    }
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        // The isolated HOME holds the copied config and, in live mode, the
        // copied credential database: never keep it, whatever happened.
        let _ = std::fs::remove_dir_all(self.task_dir.join("home"));
        if self.discard_all {
            let _ = std::fs::remove_dir_all(&self.task_dir);
        }
    }
}

async fn execute_task_inner(ctx: &Ctx<'_>, task: &Task) -> anyhow::Result<TaskResult> {
    let manifest = ctx.manifest;
    let task_dir = ctx.run_dir.join("tasks").join(&task.id);
    let _ = std::fs::remove_dir_all(&task_dir);
    std::fs::create_dir_all(&task_dir)?;
    let mut guard = TaskGuard::new(task_dir.clone());
    let workspace = task_dir.join("workspace");
    scratch::copy_dir_all(&task.repo_dir(), &workspace)?;
    let isolated = Isolated::create(&task_dir.join("home"))?;
    let artifacts = task_dir.join("artifacts");
    std::fs::create_dir_all(&artifacts)?;

    // Everything the verifier will trust is hashed before the agent runs.
    let verifier_sha256 = scratch::hash_file(&task.verify_path())?;
    let protected_originals: Vec<(String, String)> = task
        .protected
        .iter()
        .map(|path| {
            Ok((
                path.clone(),
                scratch::hash_file(&task.repo_dir().join(path))?,
            ))
        })
        .collect::<anyhow::Result<_>>()?;

    let mock = if ctx.mode == RunMode::Mocked {
        let script_path = task
            .mock_script
            .as_ref()
            .context("mocked task without a mock script")?;
        Some(MockServer::start(MockScript::load(script_path)?).await?)
    } else {
        None
    };
    match ctx.mode {
        RunMode::Mocked => {
            let mock = mock.as_ref().expect("mock server");
            write_mock_config(&isolated, mock.base_url(), manifest)?;
        }
        RunMode::Live => copy_live_config(&isolated)?,
        RunMode::DryRun => unreachable!(),
    }

    // Baseline before any work: `rally usage --json` covers the whole isolated
    // database, so only the delta is attributable to this run.
    let usage_report_baseline = usage_snapshot(
        &isolated,
        ctx.bin,
        &workspace,
        &artifacts,
        "usage-before.json",
    )
    .await;

    let timeout_default = manifest.budget.per_task_timeout_s.unwrap_or(600);
    let mut parsed = ParsedRun::default();
    let mut invocations = vec![];
    let mut session: Option<String> = None;
    let mut timed_out = false;
    let mut budget_stop: Option<String> = None;
    // Worst case for one invocation under this task's pinned model limits.
    let reservation =
        Reservation::for_model(&manifest.model.limit, manifest.model.pricing.as_ref());
    for (index, inv) in task.invocations.iter().enumerate() {
        let _reserved = match try_reserve(ctx.budget, &reservation) {
            Ok(guard) => guard,
            Err(reason) => {
                budget_stop = Some(reason);
                break;
            }
        };
        let argv = build_argv(manifest, ctx.bin, inv, session.as_deref());
        let mut cmd = isolated.command(ctx.bin);
        cmd.args(&argv[1..]).current_dir(&workspace);
        if ctx.mode == RunMode::Mocked {
            cmd.env("RALLY_DISABLE_MODELS_FETCH", "1");
        }
        let timeout =
            Duration::from_secs(inv.timeout_s.or(task.timeout_s).unwrap_or(timeout_default));
        let out = run_process(cmd, timeout).await?;
        let stdout_raw = String::from_utf8_lossy(&out.stdout).to_string();
        let stderr_raw = String::from_utf8_lossy(&out.stderr).to_string();
        let one = accounting::parse_jsonl(&stdout_raw);
        let step_events = one.events;
        let session_ids: Vec<String> = one.session_ids.iter().cloned().collect();
        if session.is_none() {
            session = session_ids.first().cloned();
        }
        // Only redacted, bounded text is persisted: no raw provider payloads.
        let stdout_artifact = redact_stream(&stdout_raw, ARTIFACT_MAX_LINE, ARTIFACT_MAX_TOTAL);
        let stderr_artifact = redact_stream(&stderr_raw, ARTIFACT_MAX_LINE, ARTIFACT_MAX_TOTAL);
        std::fs::write(
            artifacts.join(format!("stdout-{index}.jsonl")),
            &stdout_artifact,
        )?;
        std::fs::write(
            artifacts.join(format!("stderr-{index}.log")),
            &stderr_artifact,
        )?;
        std::fs::write(
            artifacts.join(format!("invocation-{index}.json")),
            serde_json::to_vec_pretty(&json!({
                "argv": &argv,
                "exit": out.exit,
                "signal": out.signal,
                "timed_out": out.timed_out,
                "duration_ms": out.duration_ms,
            }))?,
        )?;
        invocations.push(InvocationRecord {
            index,
            argv,
            exit: out.exit,
            signal: out.signal,
            timed_out: out.timed_out,
            duration_ms: out.duration_ms,
            stdout_sha256: sha256_hex(stdout_artifact.as_bytes()),
            stdout_bytes: stdout_artifact.len(),
            stderr_bytes: stderr_artifact.len(),
            stderr_tail: tail(&stderr_artifact, 4000),
            json_events: step_events,
            session_ids,
        });
        // Charge this invocation at once: a budget must bind inside a task, not
        // only between tasks.
        let invocation_tokens: u64 = one.steps.iter().map(|s| s.tokens.total()).sum();
        let invocation_cost: f64 = one.steps.iter().filter_map(|s| s.cost).sum();
        if let Some(t) = ctx.budget.lock().expect("budget").as_mut() {
            t.charge(invocation_tokens, invocation_cost);
        }
        parsed.merge(one);
        if out.timed_out {
            timed_out = true;
            break;
        }
    }

    if let Some(mock) = &mock {
        mock.write_log(&artifacts.join("mock-requests.jsonl"))?;
    }

    // Independent aggregate over the same database rally wrote.
    let usage_report =
        usage_snapshot(&isolated, ctx.bin, &workspace, &artifacts, "usage.json").await;

    let verification = run_verifier(
        task,
        &task_dir,
        &workspace,
        &artifacts,
        &invocations,
        &protected_originals,
        &verifier_sha256,
    )
    .await?;

    let aggregate = accounting::aggregate(&parsed.steps);
    let reconciliation = accounting::reconcile(
        &aggregate,
        usage_report_baseline.as_ref(),
        usage_report.as_ref(),
    );
    let mut missing = aggregate.missing.clone();
    if usage_report.is_none() {
        missing.push("rally_usage_json".into());
    }
    if usage_report_baseline.is_none() {
        missing.push("rally_usage_json_baseline".into());
    }
    let pricing = manifest.model.pricing.as_ref();
    let estimate = pricing.map(|p| {
        let requests: Vec<TokenCounts> = parsed.steps.iter().map(|s| s.tokens.clone()).collect();
        pricing::estimate_requests(p, &requests)
    });
    let (estimated_usd, estimate_reason) = match &estimate {
        Some(CostEstimate::Known(value)) => (Some(*value), None),
        Some(CostEstimate::Unknown(reason)) => (None, Some(reason.clone())),
        None => (
            None,
            Some("the manifest declares no price list".to_string()),
        ),
    };
    let basis = pricing.map(|p| p.provenance.basis);
    let mut note = "rally_recorded_usd is the cost rally attached to step events (provider-reported or catalog-derived), not a verified invoice; estimated_api_equivalent_usd applies the manifest price list to the measured tokens and never replaces it".to_string();
    if basis == Some(PricingBasis::ApiEquivalent) && ctx.route == RouteKind::Subscription {
        note.push_str("; the route is a subscription route, so the actual charge is not known and the estimate is API-equivalent only");
    }
    let cost = CostRecord {
        rally_recorded_usd: aggregate.cost,
        estimated_api_equivalent_usd: estimated_usd,
        pricing_provenance: pricing.map(|p| p.provenance.clone()),
        pricing_basis: basis,
        resolved_route: ctx.route,
        cost_kind: CostKind::classify(aggregate.cost, estimated_usd, ctx.route),
        estimate_unknown_reason: estimate_reason,
        note,
    };
    let outcome = if budget_stop.is_some() {
        TaskOutcome::Interrupted
    } else if timed_out {
        TaskOutcome::Timeout
    } else if verification.verdict == "pass" {
        TaskOutcome::Pass
    } else if verification.verdict == "fail" {
        TaskOutcome::Fail
    } else {
        TaskOutcome::Error
    };
    let matched_expected = task.expected.matches(outcome);
    let failure = if let Some(reason) = &budget_stop {
        Some(format!("budget reached: {reason}"))
    } else if matched_expected {
        None
    } else if timed_out {
        Some(format!(
            "timed out after {} ms",
            invocations.last().map(|i| i.duration_ms).unwrap_or(0)
        ))
    } else if let Some(last) = invocations.iter().rev().find(|i| i.exit != Some(0)) {
        Some(format!(
            "rally exited {:?}: {}",
            last.exit, last.stderr_tail
        ))
    } else {
        Some(format!(
            "verifier {}: {}",
            verification.verdict,
            tail(&verification.stdout_tail, 400)
        ))
    };

    let workspace_files = scratch::list_files(&workspace)?;
    let task_result = TaskResult {
        id: task.id.clone(),
        category: task.category.to_string(),
        result: outcome,
        expected: task.expected,
        matched_expected,
        task_spec: TaskSpecRecord {
            text: task.task_text.clone(),
            text_sha256: sha256_hex(task.task_text.as_bytes()),
            category: task.category.to_string(),
            fixture: task.fixture.display().to_string(),
            fixture_sha256: scratch::hash_dir(&task.fixture)?,
            verify: task.verify.clone(),
            expected: task.expected,
            timeout_s: task.timeout_s.unwrap_or(timeout_default),
            invocations: task
                .invocations
                .iter()
                .map(|i| InvocationSpec {
                    message: i.message.clone(),
                    message_sha256: sha256_hex(i.message.as_bytes()),
                    extra_args: i.extra_args.clone(),
                })
                .collect(),
        },
        workspace: WorkspaceRecord {
            source_fixture: task.fixture.display().to_string(),
            files: workspace_files.len(),
            sha256: scratch::hash_dir(&workspace)?,
        },
        invocations,
        usage: UsageRecord {
            source: "rally run --format json step_finish events (plus retry events), reconciled with rally usage --json".into(),
            requests: aggregate.requests + parsed.retries,
            tokens: aggregate.tokens.clone(),
            prefix_prompt_tokens: aggregate.prefix_prompt_tokens,
            accumulated_prompt_tokens: aggregate.accumulated_prompt_tokens,
            split_source: aggregate.split_source.clone(),
            usage_report_baseline,
            usage_report,
            reconciliation,
            missing,
        },
        cost,
        tool_calls: parsed
            .tool_calls
            .iter()
            .map(|(tool, count)| ToolCallCount {
                tool: tool.clone(),
                count: *count,
            })
            .collect(),
        verification,
        failure,
    };
    if !ctx.keep && task_result.result == TaskOutcome::Pass {
        guard.discard_all();
    } else {
        eprintln!(
            "kept {} (workspace, artifacts and verifier output; the isolated HOME is removed on exit)",
            task_dir.display()
        );
    }
    Ok(task_result)
}

async fn run_usage(
    isolated: &Isolated,
    bin: &Path,
    workspace: &Path,
) -> anyhow::Result<ProcOutput> {
    let mut cmd = isolated.command(bin);
    cmd.args(["usage", "--json"]).current_dir(workspace);
    let out = run_process(cmd, Duration::from_secs(60)).await?;
    if out.exit != Some(0) {
        bail!(
            "rally usage --json exited {:?}: {}",
            out.exit,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(out)
}

/// One `rally usage --json` snapshot, written to the artifacts. The report
/// aggregates the whole isolated database, so the runner reconciles the delta
/// between the before and after snapshots, never the raw report.
async fn usage_snapshot(
    isolated: &Isolated,
    bin: &Path,
    workspace: &Path,
    artifacts: &Path,
    name: &str,
) -> Option<Value> {
    match run_usage(isolated, bin, workspace).await {
        Ok(out) => {
            let _ = std::fs::write(artifacts.join(name), &out.stdout);
            serde_json::from_slice::<Value>(&out.stdout).ok()
        }
        Err(error) => {
            let _ = std::fs::write(
                artifacts.join(format!("{name}.error")),
                format!("{error:#}"),
            );
            None
        }
    }
}

/// The verifier runs against a *copy* of the workspace, in its own directory,
/// with its own empty HOME, after the agent has finished. The agent never has a
/// path to the verifier: it lives in the fixture, outside the workspace. Files
/// the task marks `protected` are checked against their pre-run hashes; a
/// modified file is restored from the fixture and fails the task regardless of
/// the verifier's exit code.
async fn run_verifier(
    task: &Task,
    task_dir: &Path,
    workspace: &Path,
    artifacts: &Path,
    invocations: &[InvocationRecord],
    protected: &[(String, String)],
    expected_verifier_sha256: &str,
) -> anyhow::Result<VerificationRecord> {
    let verify_dir = task_dir.join("verify");
    let verify_workspace = verify_dir.join("workspace");
    scratch::copy_dir_all(workspace, &verify_workspace)?;
    let verify_artifacts = verify_dir.join("artifacts");
    scratch::copy_dir_all(artifacts, &verify_artifacts)?;
    std::fs::create_dir_all(verify_dir.join("home"))?;
    std::fs::create_dir_all(verify_dir.join("tmp"))?;
    // Copy first, then hash what will actually be executed: hashing the
    // fixture and copying later leaves a window in which a leftover agent
    // process could change it.
    let verifier = verify_dir.join("verify.sh");
    std::fs::copy(task.verify_path(), &verifier)?;
    if scratch::hash_file(&verifier)? != *expected_verifier_sha256 {
        return Ok(VerificationRecord {
            command: vec!["sh".into(), task.verify.clone()],
            exit: None,
            verdict: "error".into(),
            expected: task.expected,
            matched_expected: false,
            duration_ms: 0,
            stdout_tail: String::new(),
            stderr_tail: "the verifier changed during the run; refusing to grade".into(),
        });
    }

    let mut tampered = vec![];
    for (path, original) in protected {
        let target = verify_workspace.join(path);
        if scratch::hash_file(&target).ok().as_deref() != Some(original.as_str()) {
            tampered.push(path.clone());
            std::fs::copy(task.repo_dir().join(path), &target)?;
        }
    }

    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("verify.sh").current_dir(&verify_dir);
    cmd.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    cmd.env("HOME", verify_dir.join("home"))
        .env("TMPDIR", verify_dir.join("tmp"))
        .env("WORKSPACE", &verify_workspace)
        .env("ARTIFACTS", &verify_artifacts)
        .env("EVAL_TASK_ID", &task.id)
        .env(
            "EVAL_EXIT_CODES",
            invocations
                .iter()
                .map(|i| i.exit.map(|c| c.to_string()).unwrap_or_default())
                .collect::<Vec<_>>()
                .join(","),
        );
    let out = run_process(cmd, Duration::from_secs(task.timeout_s.unwrap_or(120))).await?;
    let verdict = if !tampered.is_empty() {
        "fail"
    } else if out.timed_out {
        "error"
    } else if out.exit == Some(0) {
        "pass"
    } else {
        "fail"
    };
    let mut stdout = String::from_utf8_lossy(&out.stdout).to_string();
    if !tampered.is_empty() {
        stdout.push_str(&format!(
            "\nprotected file(s) modified by the agent and restored before grading: {}",
            tampered.join(", ")
        ));
    }
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    Ok(VerificationRecord {
        command: vec!["sh".into(), task.verify.clone()],
        exit: out.exit,
        verdict: verdict.into(),
        expected: task.expected,
        matched_expected: task.expected.matches(if verdict == "pass" {
            TaskOutcome::Pass
        } else {
            TaskOutcome::Fail
        }),
        duration_ms: out.duration_ms,
        stdout_tail: tail(&redact(&stdout), 4000),
        stderr_tail: tail(&redact(&stderr), 4000),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{Category, Expected, Invocation};

    fn task_at(fixture: &Path) -> Task {
        Task {
            id: "t".into(),
            category: Category::SmallCodeModification,
            task_text: "do it".into(),
            fixture: fixture.to_path_buf(),
            verify: "verify.sh".into(),
            timeout_s: Some(30),
            expected: Expected::Pass,
            modes: vec![TaskMode::Mocked],
            mock_script: None,
            protected: vec![],
            fixture_sha256: None,
            invocations: vec![Invocation {
                message: "go".into(),
                extra_args: vec![],
                timeout_s: None,
            }],
        }
    }

    #[tokio::test]
    async fn a_changed_verifier_is_not_executed() {
        let scratch = scratch::ScratchDir::create("rally-eval-verifier").unwrap();
        let task_dir = scratch.path().join("task");
        let fixture = task_dir.join("fixture");
        std::fs::create_dir_all(fixture.join("repo")).unwrap();
        std::fs::write(fixture.join("repo/file.txt"), "x").unwrap();
        std::fs::write(fixture.join("verify.sh"), "exit 0\n").unwrap();
        let workspace = task_dir.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let artifacts = task_dir.join("artifacts");
        std::fs::create_dir_all(&artifacts).unwrap();

        // The pre-run hash does not match the copied verifier: it changed in
        // between, so it must not run.
        let changed = "0".repeat(64);
        let record = run_verifier(
            &task_at(&fixture),
            &task_dir,
            &workspace,
            &artifacts,
            &[],
            &[],
            &changed,
        )
        .await
        .unwrap();
        assert_eq!(record.verdict, "error");
        assert!(
            record.stderr_tail.contains("changed during the run"),
            "{record:?}"
        );
        assert_eq!(record.exit, None, "the verifier must not have run");
    }

    #[test]
    fn the_task_guard_removes_only_task_owned_paths() {
        let scratch = scratch::ScratchDir::create("rally-eval-guard").unwrap();
        let task_dir = scratch.path().join("task");
        std::fs::create_dir_all(task_dir.join("home/.config/rally")).unwrap();
        std::fs::write(task_dir.join("home/.config/rally/rally.json"), "{}").unwrap();
        std::fs::write(scratch.path().join("unrelated.txt"), "keep me").unwrap();

        {
            let _guard = TaskGuard::new(task_dir.clone());
        }
        assert!(
            !task_dir.join("home").exists(),
            "the isolated HOME is never kept"
        );
        assert!(
            task_dir.exists(),
            "the rest is kept unless asked to discard"
        );
        assert_eq!(
            std::fs::read_to_string(scratch.path().join("unrelated.txt")).unwrap(),
            "keep me"
        );

        {
            let mut guard = TaskGuard::new(task_dir.clone());
            guard.discard_all();
        }
        assert!(!task_dir.exists());
        assert!(
            scratch.path().join("unrelated.txt").exists(),
            "never remove unrelated paths"
        );
    }

    #[tokio::test]
    async fn a_framework_error_still_removes_the_isolated_home() {
        let scratch = scratch::ScratchDir::create("rally-eval-guard-error").unwrap();
        let loaded = LoadedManifest::load(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("datasets/tiny/manifest.json"),
        )
        .unwrap();
        let mut task = loaded
            .manifest
            .tasks
            .iter()
            .find(|t| t.id == "edit-01")
            .unwrap()
            .clone();
        // A broken mock script fails after the isolated HOME has been created.
        let broken = scratch.path().join("broken.json");
        std::fs::write(&broken, "not json").unwrap();
        task.mock_script = Some(broken);
        let budget: SharedBudget = Arc::new(Mutex::new(None));
        let ctx = Ctx {
            manifest: &loaded.manifest,
            bin: Path::new("/nonexistent/rally"),
            mode: RunMode::Mocked,
            run_dir: scratch.path(),
            keep: true,
            budget: &budget,
            route: RouteKind::Unknown,
        };
        let result = execute_task(&ctx, &task).await;
        assert_eq!(result.result, TaskOutcome::Error);
        assert!(result.failure.unwrap().contains("framework error"));
        let task_dir = scratch.path().join("tasks").join(&task.id);
        assert!(
            !task_dir.join("home").exists(),
            "the Drop guard must remove the isolated HOME on the error path"
        );
        assert!(
            task_dir.join("artifacts").exists(),
            "non-secret artifacts stay for inspection"
        );
    }

    #[test]
    fn the_workspace_copy_contains_no_verifier_or_solution_material() {
        let loaded = LoadedManifest::load(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("datasets/tiny/manifest.json"),
        )
        .unwrap();
        let scratch = scratch::ScratchDir::create("rally-eval-workspace").unwrap();
        for task in &loaded.manifest.tasks {
            let workspace = scratch.path().join(&task.id);
            scratch::copy_dir_all(&task.repo_dir(), &workspace).unwrap();
            let copied = scratch::list_files(&workspace).unwrap();
            let names: Vec<String> = copied
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
                .collect();
            let verifier = Path::new(&task.verify)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string();
            assert!(
                !names.contains(&verifier),
                "{} copied its verifier into the workspace",
                task.id
            );
            assert!(
                !workspace.join("task.md").exists(),
                "{} copied task.md",
                task.id
            );
            if let Some(mock) = &task.mock_script {
                let name = mock.file_name().unwrap().to_string_lossy().to_string();
                assert!(!names.contains(&name), "{} copied its mock script", task.id);
            }
        }
    }
}
