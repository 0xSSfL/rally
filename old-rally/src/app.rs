//! Application state: sessions, focus, key handling.

use std::io::Write;
use std::path::Path;
use std::sync::mpsc;

use anyhow::{anyhow, Result};
use ratatui::crossterm::event::{KeyEvent as Key, KeyCode};
use portable_pty::PtySize;
use std::num::NonZeroU16;

use crate::api;
use crate::config::Rally;
use crate::models::*;
use crate::pty_session;
use crate::util;

pub struct App {
    pub rally: Rally,
    pub sessions: Vec<Session>,
    pub focus: Option<usize>,
    pub mode: Mode,
    pub composer: String,
    pub term_size: (u16, u16),
    pub last_resized: (u16, u16),
    pub quit: bool,
    /// When set, only this machine's sessions are shown/focused.
    pub active_machine: Option<String>,
    /// When set, only this provider's chats/sessions are shown.
    pub active_provider: Option<String>,
    /// Login/startup flow state — environment, then provider.
    pub startup: Startup,
    /// Background poll of encrypted frames for mirror chats.
    pub mirror_rx: Option<mpsc::Receiver<(String, crate::connect::protocol::TaskFrame)>>,
}

pub struct DevicePicker {
    pub index: usize,
    pub devices: Vec<crate::connect::protocol::Device>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupStep {
    /// Animated logo while environment checks run in the background.
    Checking,
    Environment,
    Provider,
    Done,
}

pub struct Startup {
    pub step: StartupStep,
    pub env_index: usize,
    pub provider_index: usize,
    pub machines: Vec<crate::environment::MachineStatus>,
    pub providers: Vec<String>,
    /// Animation frame for the splash.
    pub frame: u64,
    /// Notice shown when no environment is online (work locally).
    pub notice: Option<String>,
    /// Receives the result of the background environment check.
    #[allow(clippy::type_complexity)]
    pub rx: Option<mpsc::Receiver<Vec<crate::environment::MachineStatus>>>,
}

pub enum Mode {
    Normal,
    NewSession(NewSession),
    Rename(RenameState),
    /// rally-style model picker: one list for every provider's models.
    ModelPicker(ModelPicker),
    /// Server/machine switcher (ctrl+s).
    MachinePicker(MachinePicker),
    /// Login screen: pick environment, then provider.
    Startup,
    /// Connect device picker — launch a task on another computer.
    DevicePicker(DevicePicker),
}

pub struct MachinePicker {
    /// Index 0 is "All servers"; the rest are rally.machines in order.
    pub index: usize,
    pub options: Vec<Option<String>>,
}

impl MachinePicker {
    pub fn selected(&self) -> Option<&str> {
        self.options.get(self.index).and_then(|o| o.as_deref())
    }
}

pub struct RenameState {
    pub index: usize,
    pub buffer: String,
}

pub struct ModelPicker {
    pub chat_idx: usize,
    pub items: Vec<crate::catalog::ModelInfo>,
    pub index: usize,
}

pub struct NewSession {
    pub step: Step,
    pub machine_idx: usize,
    pub provider_idx: usize,
    pub model_idx: usize,
    pub models: Vec<crate::catalog::ModelInfo>,
    pub cwd: String,
}

pub enum Step {
    Machine,
    Provider,
    Model,
    Cwd,
    Confirm,
}

impl App {
    pub fn new() -> Result<App> {
        App::new_at(&Rally::dir_for())
    }

    /// Enter the login flow: check which environments and agents are
    /// reachable, then show the logo banner and let the user pick.
    pub fn begin_login(&mut self) {
        // Spawn the environment check in the background so the TUI draws
        // instantly with an animated logo. Results arrive via update().
        let machines = self.rally.machines.clone();
        let providers = self.rally.providers.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            // Prefer Connect relay devices as the environment source; fall
            // back to SSH machines only when Connect is not configured.
            let connect = crate::connect::environment::check_connect_environments();
            let statuses = if connect.is_empty() {
                crate::environment::check_all(&machines, &providers)
            } else {
                connect
            };
            let _ = tx.send(statuses);
        });
        self.startup.rx = Some(rx);
        self.startup.step = StartupStep::Checking;
        self.startup.frame = 0;
        self.startup.notice = None;
        self.mode = Mode::Startup;
    }

    /// Called each frame: drain the background check result and advance the
    /// login flow (or fall back to local-only with a notice).
    fn update_login(&mut self) {
        self.startup.frame = self.startup.frame.wrapping_add(1);
        if self.startup.step != StartupStep::Checking {
            return;
        }
        let result = self.startup.rx.as_mut().and_then(|rx| rx.try_recv().ok());
        let Some(statuses) = result else { return };
        self.startup.rx = None;
        let online: Vec<_> = statuses.into_iter().filter(|m| m.available).collect();
        if online.is_empty() {
            self.startup.notice = Some("no online environments — working locally".to_string());
            self.active_machine = Some(crate::models::LOCAL_MACHINE.to_string());
            self.active_provider = None;
            self.startup.step = StartupStep::Done;
            self.mode = Mode::Normal;
            self.focus = self.visible_indices().first().copied();
        } else {
            self.startup.machines = online;
            self.startup.env_index = 0;
            self.startup.step = StartupStep::Environment;
            // Chats are detected only for the hosts that are online. Still
            // background work, but bounded now that we know who is reachable.
            self.detect_chats();
        }
    }

    /// Drain encrypted task frames from the Connect relay and append them to
    /// the matching mirror chat (matched by `connect_task` id).
    fn update_mirrors(&mut self) {
        let Some(rx) = self.mirror_rx.as_ref() else { return };
        let mut events = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(e) => events.push(e),
                Err(_) => break,
            }
        }
        for (task_id, event) in events {
            use crate::connect::protocol::TaskFrame;
            let Some(i) = self
                .sessions
                .iter()
                .position(|s| s.spec.connect_task.as_deref() == Some(task_id.as_str()))
            else {
                continue;
            };
            let msg = match event {
                TaskFrame::Chunk { text, .. } => Some(crate::models::ChatMsg::Assistant(text)),
                TaskFrame::Done { ok, .. } => Some(crate::models::ChatMsg::System(
                    if ok { "remote task done".to_string() } else { "remote task failed".to_string() },
                )),
                TaskFrame::Start { .. } => None,
            };
            if let (Some(msg), Some(c)) = (msg, self.sessions[i].chat_mut()) {
                c.messages.push(msg);
                c.busy = false;
            }
        }
    }

    /// Open the Connect device picker (ctrl+shift+c) to launch on a computer.
    pub fn open_device_picker(&mut self) {
        use crate::connect::client;
        use crate::connect::config::ConnectConfig;
        let devices = match ConnectConfig::load().ok().flatten() {
            Some(cfg) => client::devices(&cfg.relay, &cfg.token).unwrap_or_default(),
            None => Vec::new(),
        };
        if devices.is_empty() {
            return;
        }
        self.mode = Mode::DevicePicker(DevicePicker { index: 0, devices });
    }

    fn device_picker_key(&mut self, key: Key) {
        let mut p = match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::DevicePicker(p) => p,
            _ => return,
        };
        match key.code {
            KeyCode::Esc => {}
            KeyCode::Up | KeyCode::Char('k') => p.index = p.index.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                p.index = (p.index + 1).min(p.devices.len().saturating_sub(1))
            }
            KeyCode::Enter => {
                if let Some(device) = p.devices.get(p.index) {
                    let prompt = std::mem::take(&mut self.composer);
                    if !prompt.trim().is_empty() {
                        if let Ok(task_id) = crate::connect::mirror::launch(&device.id, &prompt, None) {
                            let spec = SessionSpec {
                                id: util::new_id(),
                                name: format!("{} · {}", device.name, &prompt[..prompt.len().min(24)]),
                                kind: SessionKind::Chat,
                                provider_id: "connect".to_string(),
                                // Tag with the target device so it shows when
                                // that environment is selected at login.
                                machine_id: device.id.clone(),
                                cwd: None,
                                model: None,
                                connect_task: Some(task_id),
                                created_at: util::now_secs(),
                            };
                            self.sessions.push(Session {
                                spec,
                                status: SessionStatus::Running,
                                runtime: SessionRuntime::Chat(crate::models::ChatState {
                                    messages: vec![crate::models::ChatMsg::User(prompt)],
                                    busy: true,
                                    ..Default::default()
                                }),
                            });
                            self.focus = Some(self.sessions.len() - 1);
                        }
                    }
                }
            }
            _ => { self.mode = Mode::DevicePicker(p); return; }
        }
    }

    pub fn new_at(dir: &Path) -> Result<App> {
        let rally = Rally::load_at(dir)?;
        let mut app = App {
            rally,
            sessions: Vec::new(),
            focus: None,
            mode: Mode::Normal,
            composer: String::new(),
            term_size: (80, 24),
            last_resized: (0, 0),
            quit: false,
            active_machine: None,
            active_provider: None,
            startup: Startup {
                step: StartupStep::Environment,
                env_index: 0,
                provider_index: 0,
                machines: Vec::new(),
                providers: Vec::new(),
                frame: 0,
                notice: None,
                rx: None,
            },
            mirror_rx: crate::connect::mirror::spawn_poll().ok().map(|p| p.rx),
        };
        // Drop chats persisted by older versions: they belong to opencode and
        // go stale the moment a chat is deleted there. Do this *before*
        // spawning runtimes so deleted chats are not reopened as panes.
        app.drop_persisted_chats();
        app.load_runtime_sessions();
        // Chat detection is deferred to the background login check so the
        // TUI draws instantly (detect_chats runs from update_login).
        if !app.sessions.is_empty() {
            app.focus = Some(0);
        }
        Ok(app)
    }

    /// Remove chat sessions persisted by older versions. Chats belong to
    /// opencode, so keeping a copy in `rally.json` shows deleted chats forever.
    fn drop_persisted_chats(&mut self) {
        let had = self
            .rally
            .sessions
            .iter()
            .any(|s| s.kind == SessionKind::Chat);
        self.rally.sessions.retain(|s| s.kind != SessionKind::Chat);
        if had {
            let _ = self.rally.save_sessions();
        }
    }

    /// Detect opencode chats on every known machine (local or SSH) and show
    /// them in the sidebar. These chats are ephemeral: they are owned by
    /// opencode and are never persisted to `rally.json`, so deleting one in
    /// opencode makes it disappear from rally on the next refresh.
    pub fn detect_chats(&mut self) {
        // Only query hosts known to be online (from the background check).
        let online: Vec<String> = if self.startup.machines.is_empty() {
            // No check has run yet (e.g. from the wizard): use all machines.
            self.rally.machines.iter().map(|m| m.id.clone()).collect()
        } else {
            self.startup
                .machines
                .iter()
                .filter(|m| m.available)
                .map(|m| m.machine_id.clone())
                .collect()
        };
        let machines: Vec<crate::models::Machine> = self
            .rally
            .machines
            .iter()
            .filter(|m| online.contains(&m.id))
            .cloned()
            .collect();
        let mut detected: Vec<(crate::chat_detect::DetectedChat, String)> = Vec::new();
        for machine in &machines {
            if let Ok(chats) = crate::chat_detect::detect_opencode_chats(machine) {
                detected.extend(chats.into_iter().map(|c| (c, machine.id.clone())));
            }
        }
        detected.sort_by(|a, b| b.0.updated.cmp(&a.0.updated));

        // Reconcile: drop chat sessions that no longer exist on online hosts.
        let reachable: Vec<String> = machines.iter().map(|m| m.id.clone()).collect();
        self.sessions.retain(|s| {
            // Mirror chats (remote tasks) are owned by the relay, not opencode
            // chat detection — never prune them here.
            s.spec.connect_task.is_some()
                || s.spec.kind != SessionKind::Chat
                || !reachable.contains(&s.spec.machine_id)
                || detected.iter().any(|(d, m)| {
                    d.id == s.spec.id && *m == s.spec.machine_id
                })
        });

        for (d, machine_id) in detected {
            if self.sessions.iter().any(|s| s.spec.id == d.id) {
                continue;
            }
            let name = if d.title.trim().is_empty() {
                crate::chat_detect::fallback_title(&d.id)
            } else {
                d.title
            };
            self.sessions.push(Session {
                spec: SessionSpec {
                    id: d.id,
                    name,
                    kind: SessionKind::Chat,
                    provider_id: "opencode".to_string(),
                    machine_id,
                    cwd: d.directory,
                    model: None,
                    connect_task: None,
                    created_at: d.created,
                },
                status: SessionStatus::Idle,
                runtime: SessionRuntime::Chat(Default::default()),
            });
        }
        // Newest first, like opencode's own list.
        self.sessions.sort_by(|a, b| b.spec.created_at.cmp(&a.spec.created_at));
        // No save: detected chats are refreshed from opencode on every start.
    }

    /// Spawn runtime state for every persisted session.
    fn load_runtime_sessions(&mut self) {
        for spec in self.rally.sessions.clone() {
            let machine = self
                .rally
                .machines
                .iter()
                .find(|m| m.id == spec.machine_id)
                .cloned();
            let provider = self
                .rally
                .providers
                .iter()
                .find(|p| p.id == spec.provider_id)
                .cloned();
            let (runtime, status) = match (provider, machine) {
                (Some(provider), Some(machine)) if provider.is_api() && machine.is_local() => (
                    SessionRuntime::Api(ApiState {
                        log: Vec::new(),
                        reply: String::new(),
                        rx: None,
                    }),
                    SessionStatus::Idle,
                ),
                (Some(provider), Some(machine)) if provider.is_api() => {
                    // Remote API session: the chat runs on the machine.
                    let result = match machine.ssh.as_ref() {
                        None => Err(anyhow!("machine {} has no ssh target", machine.id)),
                        Some(ssh) => match provider.api.as_ref() {
                            Some(api) => pty_session::spawn_remote_api_session(ssh, api),
                            None => Err(anyhow!("provider {} has no api config", provider.id)),
                        },
                    };
                    match result {
                        Ok(cs) => (SessionRuntime::Cli(Some(cs)), SessionStatus::Running),
                        Err(e) => (
                            SessionRuntime::Cli(Some(CliState {
                                screen: None,
                                writer: None,
                                master: None,
                                child: None,
                                scrollback: 0,
                            })),
                            SessionStatus::Failed(format!("{}: {e:#}", provider.id)),
                        ),
                    }
                }
                (Some(provider), Some(machine)) => {
                    match pty_session::spawn_cli_session(&spec, &provider, &machine) {
                        Ok(cs) => (SessionRuntime::Cli(Some(cs)), SessionStatus::Running),
                        Err(e) => (
                            SessionRuntime::Cli(Some(CliState {
                                screen: None,
                                writer: None,
                                master: None,
                                child: None,
                                scrollback: 0,
                            })),
                            SessionStatus::Failed(format!("{}: {e:#}", provider.id)),
                        ),
                    }
                }
                (Some(_), None) => (
                    SessionRuntime::Cli(None),
                    SessionStatus::Disconnected,
                ),
                (None, _) => (
                    SessionRuntime::Cli(None),
                    SessionStatus::Failed(format!(
                        "missing provider: {}",
                        spec.provider_id
                    )),
                ),
            };
            self.sessions.push(Session {
                spec,
                status,
                runtime,
            });
        }
    }

    // ---------- lookups ----------

    pub fn provider(&self, id: &str) -> Option<&Provider> {
        self.rally.providers.iter().find(|p| p.id == id)
    }

    pub fn machine(&self, id: &str) -> Option<&Machine> {
        self.rally.machines.iter().find(|m| m.id == id)
    }

    pub fn focused_session(&self) -> Option<&Session> {
        self.focus.and_then(|i| self.sessions.get(i))
    }

    pub fn machine_name(&self, id: &str) -> String {
        self.machine(id)
            .map(|m| m.name.clone())
            .unwrap_or_else(|| id.to_string())
    }

    /// Session indices visible with the current environment/provider filters.
    pub fn visible_indices(&self) -> Vec<usize> {
        self.sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                let machine_ok = self
                    .active_machine
                    .as_deref()
                    .is_none_or(|m| s.spec.machine_id == m);
                let provider_ok = self
                    .active_provider
                    .as_deref()
                    .is_none_or(|p| s.spec.provider_id == p);
                machine_ok && provider_ok
            })
            .map(|(i, _)| i)
            .collect()
    }

    // ---------- machine switcher ----------

    pub fn open_machine_picker(&mut self) {
        let mut options = vec![None]; // "All servers"
        options.extend(self.rally.machines.iter().map(|m| Some(m.id.clone())));
        let index = options
            .iter()
            .position(|o| o.as_deref() == self.active_machine.as_deref())
            .unwrap_or(0);
        self.mode = Mode::MachinePicker(MachinePicker { index, options });
    }

    fn machine_picker_key(&mut self, key: Key) {
        let mut p = match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::MachinePicker(p) => p,
            _ => return,
        };
        let mut done = false;
        match key.code {
            KeyCode::Esc => done = true,
            KeyCode::Up | KeyCode::Char('k') => p.index = p.index.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                p.index = (p.index + 1).min(p.options.len().saturating_sub(1))
            }
            KeyCode::Enter => {
                self.active_machine = p.selected().map(str::to_string);
                self.focus = self.visible_indices().first().copied();
                done = true;
            }
            _ => {}
        }
        if !done {
            self.mode = Mode::MachinePicker(p);
        }
    }

    // ---------- sizes ----------

    pub fn set_size(&mut self, w: u16, h: u16) {
        self.term_size = (w, h);
        self.resize_sessions();
    }

    fn resize_sessions(&mut self) {
        let (w, h) = self.term_size;
        let (rows, cols) = (h.saturating_sub(2).max(1), w.saturating_sub(30).max(1));
        if self.last_resized == (rows, cols) {
            return;
        }
        self.last_resized = (rows, cols);
        let Some(rows_nz) = NonZeroU16::new(rows) else { return };
        let Some(cols_nz) = NonZeroU16::new(cols) else { return };
        for session in &mut self.sessions {
            if let Some(cs) = session.runtime_cli_mut() {
                if let Some(m) = cs.master.as_ref() {
                    let _ = m.resize(PtySize {
                        rows: rows_nz.get(),
                        cols: cols_nz.get(),
                        pixel_width: 0,
                        pixel_height: 0,
                    });
                }
                if let Some(p) = cs.screen.as_ref() {
                    p.lock().unwrap().set_size(rows_nz, cols_nz);
                }
            }
        }
    }

    // ---------- update ----------

    pub fn update(&mut self) -> Result<()> {
        self.update_login();
        self.update_mirrors();
        self.resize_sessions();
        for i in 0..self.sessions.len() {
            let session = &mut self.sessions[i];
            match &mut session.runtime {
                SessionRuntime::Cli(Some(cs)) => {
                    let exited = cs.child.as_mut().and_then(|c| c.try_wait().ok().flatten());
                    if let Some(status) = exited {
                        let code = status.exit_code().to_string();
                        session.status = if status.success() {
                            SessionStatus::Idle
                        } else {
                            SessionStatus::Failed(format!("exited with status {code}"))
                        };
                        let _ = cs.writer.take();
                    }
                }
                SessionRuntime::Chat(c) => {
                    loop {
                        let chunk = c.rx.as_mut().and_then(|rx| rx.try_recv().ok());
                        match chunk {
                            Some(ChatChunk::Token(t)) => c.reply.push_str(&t),
                            Some(ChatChunk::Done) => {
                                let reply = std::mem::take(&mut c.reply);
                                c.messages.push(ChatMsg::Assistant(reply));
                                c.busy = false;
                                session.status = SessionStatus::Idle;
                            }
                            Some(ChatChunk::Failed(m)) => {
                                c.reply = String::new();
                                c.messages
                                    .push(ChatMsg::System(format!("error: {m}")));
                                c.busy = false;
                                session.status = SessionStatus::Failed(m);
                            }
                            None => break,
                        }
                    }
                }
                SessionRuntime::Api(ap) => {
                    loop {
                        let chunk = match ap.rx.as_mut() {
                            Some(rx) => rx.try_recv().ok(),
                            None => None,
                        };
                        match chunk {
                            Some(ApiChunk::Token(t)) => ap.reply.push_str(&t),
                            Some(ApiChunk::Done) => {
                                let reply = std::mem::take(&mut ap.reply);
                                ap.log.push(ApiMsg::Assistant(reply));
                                session.status = SessionStatus::Idle;
                            }
                            Some(ApiChunk::Failed(m)) => {
                                ap.reply = String::new();
                                ap.log.push(ApiMsg::Assistant(format!("error: {m}")));
                                session.status = SessionStatus::Failed(m);
                            }
                            None => break,
                        }
                    }
                }
                SessionRuntime::Cli(None) => {}
            }
        }
        Ok(())
    }

    // ---------- key handling ----------

    pub fn handle_key(&mut self, key: Key) {
        if matches!(self.mode, Mode::Rename(_)) {
            self.rename_key(key);
        } else if matches!(self.mode, Mode::NewSession(_)) {
            self.wizard_key(key);
        } else if matches!(self.mode, Mode::ModelPicker(_)) {
            self.model_picker_key(key);
        } else if matches!(self.mode, Mode::MachinePicker(_)) {
            self.machine_picker_key(key);
        } else if matches!(self.mode, Mode::Startup) {
            self.startup_key(key);
        } else if matches!(self.mode, Mode::DevicePicker(_)) {
            self.device_picker_key(key);
        } else {
            self.normal_key(key);
        }
    }

    fn startup_key(&mut self, key: Key) {
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                if self.startup.step == StartupStep::Environment {
                    if self.startup.env_index > 0 {
                        self.startup.env_index -= 1;
                    }
                } else if self.startup.provider_index > 0 {
                    self.startup.provider_index -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.startup.step == StartupStep::Environment {
                    let n = self.startup.machines.len().max(1);
                    self.startup.env_index = (self.startup.env_index + 1) % n;
                } else {
                    let n = self.startup.providers.len().max(1);
                    self.startup.provider_index = (self.startup.provider_index + 1) % n;
                }
            }
            KeyCode::Enter => {
                if self.startup.step == StartupStep::Environment {
                    // "Connect" — select the environment and show its agents.
                    if let Some(m) = self.startup.machines.get(self.startup.env_index) {
                        if !m.available {
                            return;
                        }
                        self.active_machine = Some(m.machine_id.clone());
                        self.startup.providers = m.providers.clone();
                        self.startup.provider_index = 0;
                        self.startup.step = StartupStep::Provider;
                    }
                } else {
                    // Pick the provider, then show its chats.
                    if let Some(id) = self.startup.providers.get(self.startup.provider_index) {
                        self.active_provider = Some(id.clone());
                    }
                    self.startup.step = StartupStep::Done;
                    self.mode = Mode::Normal;
                    self.focus = self.visible_indices().first().copied();
                    self.load_focused_chat_transcript();
                }
            }
            KeyCode::Esc => {
                // Esc on the login screen logs out — quits rally.
                self.quit = true;
            }
            _ => {}
        }
    }

    fn normal_key(&mut self, key: Key) {
        match key.code {
            KeyCode::PageUp => {
                self.scroll_focused(self.scroll_page());
                return;
            }
            KeyCode::PageDown => {
                self.scroll_focused(-self.scroll_page());
                return;
            }
            _ => {
                // Any other key returns to the live view when scrolled.
                if self.focused_cli_scrollback() > 0 {
                    self.reset_scrollback();
                }
            }
        }
        // ctrl+shift+c — launch a task on another computer via Connect.
        if key.code == KeyCode::Char('C')
            && key.modifiers.contains(ratatui::crossterm::event::KeyModifiers::CONTROL)
        {
            self.open_device_picker();
            return;
        }
        if is_ctrl(&key, 's') {
            self.open_machine_picker();
            return;
        }
        if is_ctrl(&key, 'n') {
            self.mode = Mode::NewSession(new_wizard(&self.rally));
            return;
        }
        if is_ctrl(&key, 'w') {
            self.close_focused();
            return;
        }
        if is_ctrl(&key, 'q') {
            self.quit = true;
            return;
        }
        // Model picker (rally-style) runs before keys reach the CLI pane.
        if is_ctrl(&key, 'p') {
            if let Some(i) = self.focus {
                let providers: Vec<String> =
                    self.rally.providers.iter().map(|p| p.id.clone()).collect();
                self.mode = Mode::ModelPicker(ModelPicker {
                    chat_idx: i,
                    items: crate::catalog::all_models(&providers),
                    index: 0,
                });
            }
            return;
        }
        // Rename must run before keys are routed to the focused CLI pane.
        if is_ctrl(&key, 'r') {
            if let Some(i) = self.focus {
                self.begin_rename(i);
            }
            return;
        }
        // `q` quits only when nothing is focused; otherwise it goes to the pane.
        if key.code == KeyCode::Char('q') && self.focus.is_none() {
            self.quit = true;
            return;
        }
        if key.code == KeyCode::Tab
            || key.code == KeyCode::Char('j') && key.modifiers.contains(ratatui::crossterm::event::KeyModifiers::CONTROL)
        {
            self.focus_cycle(1);
            return;
        }
        if key.code == KeyCode::BackTab
            || key.code == KeyCode::Char('k') && key.modifiers.contains(ratatui::crossterm::event::KeyModifiers::CONTROL)
        {
            self.focus_cycle(-1);
            return;
        }
        if key.code == KeyCode::Enter {
            if let Some(i) = self.focus {
                // Chat sessions: Enter sends the composer as a new turn via
                // `opencode run -s <session>` (resumes the conversation).
                if self.sessions[i].is_chat() {
                    let busy = self.sessions[i].chat().is_some_and(|c| c.busy);
                    if !busy {
                        let msg = std::mem::take(&mut self.composer);
                        if !msg.trim().is_empty() {
                            self.send_chat_message(i, msg);
                        }
                    }
                    return;
                }
                // API sessions: same composer path.
                if self.sessions[i].is_api() {
                    if !self.sessions[i].api_busy() {
                        let msg = std::mem::take(&mut self.composer);
                        if !msg.trim().is_empty() {
                            self.send_api_message(i, msg);
                        }
                    }
                    return;
                }
            }
        }
        // Composer typing goes to chat sessions while a turn runs.
        if let KeyCode::Char(c) = key.code {
            if let Some(i) = self.focus {
                if self.sessions[i].is_chat() {
                    self.composer.push(c);
                    return;
                }
            }
        }
        if key.code == KeyCode::Backspace {
            if let Some(i) = self.focus {
                if self.sessions[i].is_chat() {
                    self.composer.pop();
                    return;
                }
            }
        }
        // Route to the focused session.
        if let Some(i) = self.focus {
            if i >= self.sessions.len() {
                return;
            }
            let session = &mut self.sessions[i];
            if session.is_cli() {
                let bytes = cli_key_bytes(&key);
                if !bytes.is_empty() {
                    if let Some(cs) = session.runtime_cli_mut() {
                        if let Some(w) = cs.writer.as_mut() {
                            let _ = w.write_all(&bytes);
                            let _ = w.flush();
                        }
                    }
                }
            } else if session.is_api() {
                match key.code {
                    KeyCode::Backspace => {
                        self.composer.pop();
                    }
                    KeyCode::Char(c) => {
                        self.composer.push(c);
                    }
                    _ => {}
                }
            }
        }
    }

    fn wizard_key(&mut self, key: Key) {
        let mut w = match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::NewSession(w) => w,
            _ => return,
        };
        let mut end = false;
        match key.code {
            KeyCode::Esc => end = true,
            KeyCode::Up | KeyCode::Char('k') => {
                if matches!(w.step, Step::Machine) {
                    w.machine_idx = w.machine_idx.saturating_sub(1);
                } else if matches!(w.step, Step::Provider) {
                    w.provider_idx = w.provider_idx.saturating_sub(1);
                } else if matches!(w.step, Step::Model) && w.model_idx > 0 {
                    w.model_idx -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if matches!(w.step, Step::Machine) {
                    let n = self.rally.machines.len().max(1);
                    w.machine_idx = (w.machine_idx + 1) % n;
                } else if matches!(w.step, Step::Provider) {
                    let n = self.rally.providers.len().max(1);
                    w.provider_idx = (w.provider_idx + 1) % n;
                } else if matches!(w.step, Step::Model) {
                    let n = w.models.len().max(1);
                    w.model_idx = (w.model_idx + 1) % n;
                }
            }
            KeyCode::Enter => match w.step {
                Step::Machine => w.step = Step::Provider,
                Step::Provider => {
                    let id = self
                        .rally
                        .providers
                        .get(w.provider_idx)
                        .map(|p| p.id.clone())
                        .unwrap_or_else(|| "opencode".to_string());
                    w.models = crate::catalog::models_for(&id);
                    w.model_idx = 0;
                    w.step = Step::Model;
                }
                Step::Model => w.step = Step::Cwd,
                Step::Cwd => w.step = Step::Confirm,
                Step::Confirm => {
                    let cwd = w.cwd.trim().to_string();
                    let model = w.models.get(w.model_idx).map(|m| m.id.clone());
                    let idx = self.create_session_with_model(
                        w.machine_idx,
                        w.provider_idx,
                        Some(cwd),
                        model,
                    );
                    self.focus = Some(idx);
                    // "Connecting" — refresh the chats panel for this machine.
                    self.detect_chats();
                    end = true;
                }
            },
            KeyCode::Char(c) => {
                if matches!(w.step, Step::Cwd) {
                    w.cwd.push(c);
                    while w.cwd.len() > 200 {
                        w.cwd.pop();
                    }
                }
            }
            KeyCode::Backspace => {
                if matches!(w.step, Step::Cwd) {
                    w.cwd.pop();
                }
            }
            _ => {}
        }
        if !end {
            self.mode = Mode::NewSession(w);
        }
    }

    fn rename_key(&mut self, key: Key) {
        let mut r = match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Rename(r) => r,
            _ => return,
        };
        let mut end = false;
        match key.code {
            KeyCode::Esc => end = true,
            KeyCode::Enter => {
                self.commit_rename(r.index, &r.buffer);
                end = true;
            }
            KeyCode::Backspace => {
                r.buffer.pop();
            }
            KeyCode::Char(c) => {
                if r.buffer.chars().count() < 60 {
                    r.buffer.push(c);
                }
            }
            _ => {}
        }
        if !end {
            self.mode = Mode::Rename(r);
        }
    }

    fn model_picker_key(&mut self, key: Key) {
        let mut p = match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::ModelPicker(p) => p,
            _ => return,
        };
        match key.code {
            KeyCode::Esc => {}
            KeyCode::Up | KeyCode::Char('k') => {
                p.index = p.index.saturating_sub(1);
                self.mode = Mode::ModelPicker(p);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let n = p.items.len().max(1);
                p.index = (p.index + 1) % n;
                self.mode = Mode::ModelPicker(p);
                return;
            }
            KeyCode::Enter => {
                if let Some(item) = p.items.get(p.index).cloned() {
                    self.apply_model(p.chat_idx, &item);
                }
            }
            _ => {
                self.mode = Mode::ModelPicker(p);
                return;
            }
        }
    }

    /// Apply a picked model/provider to a chat (rally's live switch,
    /// simplified: the session is respawned so the override takes effect).
    fn apply_model(&mut self, idx: usize, item: &crate::catalog::ModelInfo) {
        if idx >= self.sessions.len() {
            return;
        }
        let is_default = item.id == "default";
        self.sessions[idx].spec.model = (!is_default).then(|| item.id.clone());
        self.sessions[idx].spec.provider_id = item.provider.clone();
        // Keep the persisted session list in sync too (tests and restored
        // sessions can be attached directly instead of via create_session).
        let spec = self.sessions[idx].spec.clone();
        if let Some(saved) = self.rally.sessions.iter_mut().find(|s| s.id == spec.id) {
            *saved = spec;
        } else {
            self.rally.sessions.push(spec);
        }
        let _ = self.rally.save_sessions();
        if self.sessions[idx].is_cli() {
            self.restart_session(idx);
        }
    }

    fn restart_session(&mut self, idx: usize) {
        let spec = self.sessions[idx].spec.clone();
        let Some(provider) = self
            .rally
            .providers
            .iter()
            .find(|p| p.id == spec.provider_id)
            .cloned()
        else {
            return;
        };
        let machine = self
            .rally
            .machines
            .iter()
            .find(|m| m.id == spec.machine_id)
            .cloned()
            .unwrap_or_else(|| Machine {
                id: LOCAL_MACHINE.to_string(),
                name: "Local".to_string(),
                ssh: None,
            });
        match pty_session::spawn_cli_session(&spec, &provider, &machine) {
            Ok(cs) => {
                self.sessions[idx].runtime = SessionRuntime::Cli(Some(cs));
                self.sessions[idx].status = SessionStatus::Running;
            }
            Err(e) => {
                self.sessions[idx].status =
                    SessionStatus::Failed(format!("{}: {e:#}", provider.id));
            }
        }
    }

    // ---------- sessions ----------

    pub fn create_session(&mut self, machine_idx: usize, provider_idx: usize, cwd: Option<String>) -> usize {
        self.create_session_with_model(machine_idx, provider_idx, cwd, None)
    }

    pub fn create_session_with_model(
        &mut self,
        machine_idx: usize,
        provider_idx: usize,
        cwd: Option<String>,
        model: Option<String>,
    ) -> usize {
        let machine = self
            .rally
            .machines
            .get(machine_idx)
            .cloned()
            .unwrap_or_else(|| Machine {
                id: LOCAL_MACHINE.to_string(),
                name: "Local".to_string(),
                ssh: None,
            });
        let provider = self
            .rally
            .providers
            .get(provider_idx)
            .cloned()
            .unwrap_or_else(|| {
                providers::built_in_providers()
                    .into_iter()
                    .next()
                    .unwrap()
            });
        let cwd = cwd
            .filter(|c| !c.trim().is_empty())
            .or_else(|| std::env::current_dir().ok().map(|p| p.to_string_lossy().into_owned()));
        let spec = SessionSpec {
            id: format!("ses_{}", util::new_id()),
            name: provider.name.clone(),
            kind: match provider.kind {
                ProviderKind::Api => SessionKind::Api,
                ProviderKind::Cli => SessionKind::Cli,
            },
            provider_id: provider.id.clone(),
            machine_id: machine.id.clone(),
            cwd,
            model: model.filter(|m| m != "default"),
            connect_task: None,
            created_at: util::now_secs(),
        };
        let (runtime, status) = match provider.kind {
            ProviderKind::Api if machine.is_local() => (
                SessionRuntime::Api(ApiState {
                    log: Vec::new(),
                    reply: String::new(),
                    rx: None,
                }),
                SessionStatus::Idle,
            ),
            ProviderKind::Api => {
                // Remote API session: the chat runs on the machine — rally
                // spawns `ssh <host> rally api-relay ...`.
                let result = match machine.ssh.as_ref() {
                    None => Err(anyhow!("machine {} has no ssh target", machine.id)),
                    Some(ssh) => match provider.api.as_ref() {
                        Some(api) => pty_session::spawn_remote_api_session(ssh, api),
                        None => Err(anyhow!("provider {} has no api config", provider.id)),
                    },
                };
                match result {
                    Ok(cs) => (SessionRuntime::Cli(Some(cs)), SessionStatus::Running),
                    Err(e) => (
                        SessionRuntime::Cli(Some(CliState {
                            screen: None,
                            writer: None,
                            master: None,
                            child: None,
                            scrollback: 0,
                        })),
                        SessionStatus::Failed(format!("{}: {e:#}", provider.id)),
                    ),
                }
            }
            ProviderKind::Cli => match pty_session::spawn_cli_session(&spec, &provider, &machine) {
                Ok(cs) => (SessionRuntime::Cli(Some(cs)), SessionStatus::Running),
                Err(e) => (
                    SessionRuntime::Cli(Some(CliState {
                        screen: None,
                        writer: None,
                        master: None,
                        child: None,
                        scrollback: 0,
                    })),
                    SessionStatus::Failed(format!("{}: {e:#}", provider.id)),
                ),
            },
        };
        self.sessions.push(Session {
            spec,
            status,
            runtime,
        });
        self.rally.sessions = self.sessions.iter().map(|s| s.spec.clone()).collect();
        let idx = self.sessions.len() - 1;
        let _ = self.rally.save_sessions();
        self.focus = Some(idx);
        idx
    }

    pub fn close_session(&mut self, i: usize) {
        if i >= self.sessions.len() {
            return;
        }
        if let Some(cs) = self.sessions[i].runtime_cli_mut() {
            if let Some(mut child) = cs.child.take() {
                let _ = child.kill();
            }
            cs.writer.take();
            cs.master.take();
            cs.screen.take();
        }
        self.sessions.remove(i);
        if let Some(f) = self.focus.as_mut() {
            if *f >= self.sessions.len() {
                *f = if self.sessions.is_empty() {
                    0
                } else {
                    self.sessions.len() - 1
                };
                if self.sessions.is_empty() {
                    self.focus = None;
                }
            }
        }
        self.rally.sessions = self.sessions.iter().map(|s| s.spec.clone()).collect();
        let _ = self.rally.save_sessions();
    }

    pub fn close_focused(&mut self) {
        if let Some(i) = self.focus {
            self.close_session(i);
        }
    }

    /// Enter rename mode for the session at `index`, prefilled with its name.
    pub fn begin_rename(&mut self, index: usize) {
        let Some(session) = self.sessions.get(index) else {
            return;
        };
        self.mode = Mode::Rename(RenameState {
            index,
            buffer: session.spec.name.clone(),
        });
    }

    /// Rename the session at `index`; empty names (after trim) are rejected.
    pub fn commit_rename(&mut self, index: usize, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let Some(session) = self.sessions.get_mut(index) else {
            return false;
        };
        session.spec.name = name.to_string();
        self.rally.sessions = self.sessions.iter().map(|s| s.spec.clone()).collect();
        let _ = self.rally.save_sessions();
        true
    }

    /// Kill every running CLI child (called on quit).
    pub fn shutdown(&mut self) {
        for session in &mut self.sessions {
            if let Some(cs) = session.runtime_cli_mut() {
                if let Some(mut child) = cs.child.take() {
                    let _ = child.kill();
                }
                cs.writer.take();
                cs.master.take();
                cs.screen.take();
            }
        }
    }

    fn focus_cycle(&mut self, delta: isize) {
        let visible = self.visible_indices();
        if visible.is_empty() {
            self.focus = None;
            return;
        }
        let pos = self
            .focus
            .and_then(|f| visible.iter().position(|i| *i == f))
            .unwrap_or(0) as isize;
        let next = (pos + delta).rem_euclid(visible.len() as isize) as usize;
        self.focus = Some(visible[next]);
        self.load_focused_chat_transcript();
    }

    /// Load a chat's messages the first time it is focused, so detected chats
    /// open with their real transcript instead of a blank pane.
    fn load_focused_chat_transcript(&mut self) {
        let Some(i) = self.focus else { return };
        if !self.sessions[i].is_chat() {
            return;
        }
        let already_loaded = self.sessions[i]
            .chat()
            .is_some_and(|c| c.busy || !c.messages.is_empty());
        if already_loaded {
            return;
        }
        let id = self.sessions[i].spec.id.clone();
        let messages = crate::chat::load_transcript(&id);
        if let Some(c) = self.sessions[i].chat_mut() {
            c.messages = messages;
        }
    }

    // ---------- scrollback ----------

    fn scroll_page(&self) -> isize {
        self.term_size.1.saturating_sub(2).max(1) as isize
    }

    fn focused_cli_scrollback(&self) -> usize {
        self.focus
            .and_then(|i| self.sessions.get(i))
            .and_then(|s| s.runtime_cli())
            .map(|cs| cs.scrollback)
            .unwrap_or(0)
    }

    /// Scroll the focused CLI session's view by `delta` (rows).
    pub fn scroll_focused(&mut self, delta: isize) -> bool {
        let Some(i) = self.focus else {
            return false;
        };
        let Some(cs) = self.sessions.get_mut(i).and_then(|s| s.runtime_cli_mut())
        else {
            return false;
        };
        let Some(screen) = cs.screen.as_ref() else {
            return false;
        };
        let max = screen.lock().unwrap().screen().scrollback_len();
        let next = clamp_scrollback(cs.scrollback, delta, max);
        cs.scrollback = next;
        screen.lock().unwrap().screen_mut().set_scrollback(next);
        true
    }

    /// Return the focused CLI session to the live view.
    pub fn reset_scrollback(&mut self) {
        let Some(i) = self.focus else {
            return;
        };
        if let Some(cs) = self.sessions.get_mut(i).and_then(|s| s.runtime_cli_mut()) {
            if cs.scrollback != 0 {
                cs.scrollback = 0;
                if let Some(screen) = cs.screen.as_ref() {
                    screen.lock().unwrap().screen_mut().set_scrollback(0);
                }
            }
        }
    }

    // ---------- API send ----------

    pub fn send_chat_message(&mut self, i: usize, msg: String) {
        let spec = self.sessions[i].spec.clone();
        match crate::chat::start_turn(&spec, msg) {
            Ok(state) => {
                self.sessions[i].status = SessionStatus::Running;
                if let SessionRuntime::Chat(c) = &mut self.sessions[i].runtime {
                    *c = state;
                }
            }
            Err(e) => {
                if let SessionRuntime::Chat(c) = &mut self.sessions[i].runtime {
                    c.messages.push(ChatMsg::System(format!("turn failed: {e:#}")));
                    c.busy = false;
                }
                self.sessions[i].status = SessionStatus::Failed(format!("{e:#}"));
            }
        }
    }

    fn send_api_message(&mut self, i: usize, msg: String) {
        let provider = self.provider(&self.sessions[i].spec.provider_id).cloned();
        let messages = match self.sessions[i].runtime_api_mut() {
            Some(state) => {
                state.log.push(ApiMsg::User(msg));
                state.rx = None;
                state.log.clone()
            }
            None => return,
        };
        let Some(provider) = provider else {
            self.sessions[i].status = SessionStatus::Failed(format!(
                "missing provider: {}",
                self.sessions[i].spec.provider_id
            ));
            return;
        };
        if !provider.is_api() {
            self.sessions[i].status =
                SessionStatus::Failed(format!("provider {} is not an API provider", provider.id));
            return;
        }
        self.sessions[i].status = SessionStatus::Running;
        let (tx, rx) = mpsc::channel();
        if let Some(state) = self.sessions[i].runtime_api_mut() {
            state.rx = Some(rx);
        }
        std::thread::spawn(move || {
            let _ = api::stream_chat(&provider, messages, move |chunk| {
                let _ = tx.send(chunk);
            });
        });
    }
}

fn new_wizard(_rally: &Rally) -> NewSession {
    NewSession {
        step: Step::Machine,
        machine_idx: 0,
        provider_idx: 0,
        model_idx: 0,
        models: Vec::new(),
        cwd: String::new(),
    }
}

/// Clamp a scroll offset to `[0, max]`.
pub fn clamp_scrollback(current: usize, delta: isize, max: usize) -> usize {
    let next = current as isize + delta;
    next.clamp(0, max as isize) as usize
}

use crate::providers;
