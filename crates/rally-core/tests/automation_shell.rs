//! Scheduled shell actions: the fixed command's approval-once path, its recorded exit code and output, failed runs
//! that stay active, and a timeout that stops the command instead of leaving it to a session's job.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use rally_core::app::App;
use rally_core::automation::{AutomationError, Automations, Clock, CreateInput, Invocation, shell};
use rally_core::permission::{Reply, Source};
use rally_core::runner::Engine;
use rally_core::session::CreateInput as SessionInput;
use rally_schema::types::{LocationRef, PermissionRule};
use serde_json::{Value, json};

fn rule(action: &str, resource: &str, effect: &str) -> PermissionRule {
    serde_json::from_value(json!({"action": action, "resource": resource, "effect": effect})).unwrap()
}

fn allow_all() -> Vec<PermissionRule> {
    vec![rule("*", "*", "allow")]
}

fn invocation(session: &str) -> Invocation {
    Invocation {
        session_id: session.into(),
        agent: "build".into(),
        source: Source { kind: "tool".into(), message_id: "msg_author".into(), id: "automation_create".into() },
    }
}

fn id(info: &Value) -> &str {
    info["id"].as_str().unwrap()
}

struct NoStore;

#[async_trait]
impl rally_tools::websearch::WebSearchStore for NoStore {
    async fn kv_get(&self, _: &str) -> Option<Value> {
        None
    }
    async fn kv_set(&self, _: &str, _: Value) {}
    async fn kv_remove(&self, _: &str) {}
    async fn api_key(&self, _: &str) -> Option<String> {
        None
    }
}

fn global(root: &Path) -> rally_util::Global {
    let g = |p: &str| {
        let d = root.join(p);
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    rally_util::Global {
        home: g("home"),
        data: g("data"),
        cache: g("cache"),
        config: g("config"),
        state: g("state"),
        tmp: g("tmp"),
        bin: g("bin"),
        log: g("log"),
        repos: g("repos"),
    }
}

struct H {
    app: Arc<App>,
    engine: Arc<Engine>,
    automations: Arc<Automations>,
    root: PathBuf,
    _tmp: tempfile::TempDir,
}

impl H {
    fn dir(&self, name: &str) -> String {
        self.root.join(name).display().to_string()
    }

    async fn session(&self, permissions: Option<Vec<PermissionRule>>) -> String {
        self.app
            .sessions
            .create(SessionInput {
                location: Some(LocationRef { directory: self.dir("enabled"), workspace_id: None }),
                agent: Some("build".into()),
                permissions: Some(permissions.unwrap_or_else(allow_all)),
                ..Default::default()
            })
            .await
            .unwrap()
            .id
    }

    async fn create(&self, input: Value, invocation: Option<&Invocation>) -> Result<Value, AutomationError> {
        self.automations.create(CreateInput::from_value(&input), invocation).await
    }

    fn get(&self, id: &str) -> Value {
        self.automations.get(id).unwrap()
    }

    fn due(&self, id: &str) {
        self.app
            .db
            .with(|c| c.execute("UPDATE automation SET next_due_at = ?, last_output = NULL WHERE id = ?", rusqlite::params![0, id]))
            .unwrap();
    }

    async fn tick(&self) {
        self.automations.tick().await;
    }

    /// A shell run is launched before its command exits; wait for the recorded result.
    async fn wait_output(&self, id: &str) -> Value {
        for _ in 0..200 {
            let info = self.get(id);
            if info.get("lastOutput").is_some() {
                return info;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("automation {id} did not record a shell result");
    }

    fn pending(&self) -> Vec<(String, String)> {
        self.app
            .db
            .with(|c| {
                let mut s = c.prepare("SELECT id, session_id FROM session_inbox")?;
                s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
    }
}

fn harness() -> H {
    unsafe { std::env::set_var("OPENCODE_DISABLE_MODELS_FETCH", "1") };
    let tmp = tempfile::tempdir().unwrap();
    let root = rally_util::fs::canonicalize(tmp.path()).unwrap();
    let directory = root.join("enabled");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("opencode.json"), json!({"experimental": {"automations": true}}).to_string()).unwrap();
    let db = rally_storage::Database::memory().unwrap();
    let app = App::new(global(&root.join("g")), db, "2.3.1");
    let services = rally_tools::tools::Services {
        formatter: Arc::new(rally_tools::formatter::Formatter::new()),
        ripgrep: Arc::new(rally_tools::ripgrep::Ripgrep::new(app.global.bin.clone(), reqwest::Client::new())),
        shell: rally_tools::shell::service::ShellService::new(app.global.data.clone(), None),
        websearch: Arc::new(rally_tools::websearch::WebSearch::new(Arc::new(NoStore), reqwest::Client::new())),
        http: reqwest::Client::new(),
    };
    let engine = Engine::new(app.clone(), &services);
    let automations = Automations::with_clock(&app, Clock::fixed(0));
    automations.set_engine(Arc::downgrade(&engine));
    H { app, engine, automations, root, _tmp: tmp }
}

/// Answers every ask with "once" and records it, like the user would during `automation_create`.
fn answer_asks(h: &H) -> (Arc<parking_lot::Mutex<Vec<Value>>>, tokio::task::JoinHandle<()>) {
    let asked = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let app = h.app.clone();
    let record = asked.clone();
    let task = tokio::spawn(async move {
        loop {
            for request in app.permissions.list() {
                record.lock().push(serde_json::to_value(&request).unwrap());
                let _ = app.permissions.reply(&request.id, Reply::Once, None).await;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    (asked, task)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automation_shell_approves_once_and_records_failed_exit_without_waking_a_session() {
    let h = harness();
    let s = h.session(Some(vec![rule("shell", "*", "ask")])).await;
    let command = "echo automation-output; exit 7";
    let (asked, answers) = answer_asks(&h);
    let created = h
        .create(
            json!({
                "sessionID": s, "name": "shell test",
                "trigger": {"type": "every", "every": "1 hour"},
                "action": {"type": "shell", "command": command},
            }),
            Some(&invocation(&s)),
        )
        .await
        .unwrap();
    answers.abort();
    assert_eq!(created["action"], json!({"type": "shell", "command": command}));
    let asks = asked.lock().clone();
    assert!(!asks.is_empty(), "the fixed command must be approved at creation");
    assert!(asks.iter().all(|a| a.get("save").is_none()), "approvals must not be saved as always");
    assert!(asks.iter().any(|a| {
        a["action"] == "shell"
            && a["metadata"]["automation"] == "shell test"
            && a["metadata"]["unattended"] == true
            && a["metadata"]["command"] == command
            && a["source"] == serde_json::to_value(&invocation(&s).source).unwrap()
    }), "asks = {asks:?}");

    h.due(id(&created));
    h.tick().await;
    let row = h.wait_output(id(&created)).await;
    assert_eq!(row["status"], "active");
    assert_eq!(row["runCount"], 1);
    assert_eq!(row["lastOutcome"], "failed");
    let output = row["lastOutput"].as_str().unwrap();
    assert!(output.starts_with("Exit code: 7\n"), "output = {output}");
    assert!(output.contains("automation-output"), "output = {output}");
    assert!(h.pending().is_empty(), "a shell action must not admit a prompt");
    assert!(h.app.permissions.list().is_empty(), "a run must not ask for the command again");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automation_shell_failed_runs_keep_their_schedule_and_never_pause() {
    let h = harness();
    let s = h.session(None).await;
    let created = h
        .create(
            json!({
                "sessionID": s, "name": "flaky",
                "trigger": {"type": "every", "every": "1 minute"},
                "action": {"type": "shell", "command": "echo nope; exit 3"},
            }),
            None,
        )
        .await
        .unwrap();
    let id = id(&created);
    for run in 1..=5 {
        h.due(id);
        h.tick().await;
        let row = h.wait_output(id).await;
        assert_eq!(row["status"], "active", "run {run}: {row}");
        assert_eq!(row["runCount"], run, "run {run}: {row}");
        assert_eq!(row["lastOutcome"], "failed", "run {run}: {row}");
        assert!(row["lastOutput"].as_str().unwrap().starts_with("Exit code: 3\n"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automation_shell_timeout_stops_the_command_instead_of_backgrounding_it() {
    let h = harness();
    let s = h.session(None).await;
    let owner = h.app.sessions.get(&s).unwrap();
    let directory = h.dir("enabled");
    let action = json!({"type": "shell", "command": "sleep 30"});
    let outcome = shell::run_with_timeout(&h.automations, &owner, &action, &directory, Duration::from_millis(100))
        .await
        .unwrap();
    assert!(outcome.timed_out);
    assert!(outcome.output.starts_with("Exit code: "));
    assert!(h.engine.shell.list().is_empty(), "a timed-out automation command must be stopped");
}
