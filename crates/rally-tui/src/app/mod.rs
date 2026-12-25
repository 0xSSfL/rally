//! Application state, event loop and data synchronization (`src/app.tsx`).

pub mod busy;
pub mod commands;
pub mod config_watch;
pub mod composer;
pub mod diffview;
pub mod escape;
pub mod fleet;
pub mod go_upsell;
pub mod goal;
pub mod health;
pub mod event_loop;
pub mod factory;
pub mod stats;
pub mod input;
pub mod migration;
pub mod execute;
pub mod highlights;
pub mod import;
pub mod integration;
pub mod location;
pub mod local_models;
pub mod media;
pub mod session_list;
pub mod sidebar_todo;
pub mod speed;
pub mod panel;
pub mod plugins;
pub mod program_status;
pub mod provider_add;
pub mod restore;
pub mod tab_fx;
pub mod copy_mode;
pub mod selection;
pub mod tabs;
pub mod tcache;
pub mod terminal;
pub mod update;
pub mod usage;
pub mod view;
pub mod voice;
pub mod voice_settings;
pub mod workspace;

use crate::api::sse::{ConnStatus, SseMsg};
use crate::api::types::*;
use crate::api::{Client, error_message};
use crate::config::Config;
use crate::keymap::{Keybinds, Stroke};
use crate::state::{History, KeyedStore, ModelPrefs, RecentDirs, SessionPins, Stash};
use crate::store::{Catalog, Effect, Store};
use crate::theme::{Mode, Rgba, SyntaxStyle, ThemeManager};
use crate::ui::dialog::Dialog;
use crate::ui::prompt::Editor;
use crate::ui::text::Click;
use crate::util::locale::now_ms;
use ratatui::layout::Rect;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// Options for [`crate::run`].
#[derive(Clone, Debug, Default)]
pub struct TuiOptions {
    /// Server base URL, e.g. `http://127.0.0.1:4096`.
    pub url: String,
    /// Basic-auth password (username `opencode`).
    pub password: Option<String>,
    /// Launch directory (default location).
    pub directory: String,
    /// `--session <id>`.
    pub session: Option<String>,
    /// `--continue`.
    pub continue_last: bool,
    /// `--fork` (with `--session`/`--continue`).
    pub fork: bool,
    /// `--prompt <text>`.
    pub prompt: Option<String>,
    /// `--model provider/model`.
    pub model: Option<String>,
    /// `--agent <id>`.
    pub agent: Option<String>,
    /// `--auto`: start with permissions auto-accepted.
    pub auto: bool,
    /// Storage channel segment for `<state>/<channel>/tui`.
    pub channel: String,
    /// App version shown in the home footer.
    pub version: String,
    /// Terminal environment variables forwarded to new sessions.
    pub environment: HashMap<String, String>,
    /// Managed background service controls (`server.service`); `None` for `--server` and
    /// `--standalone`.
    pub service: Option<ServiceHooks>,
    /// The CLI's update checks (`TuiInput.updater`); `None` hides `/update` and the update notice.
    pub updater: Option<update::UpdaterHooks>,
    /// `server.local`: the server runs on this machine, so it can read file paths from this terminal
    /// (pasted attachments send their source path). False for `--server`.
    pub local_server: bool,
    /// Every machine's chats for the rail (`tabs.fleet`); `None` keeps the single-machine rail. The
    /// `rally` crate injects it because the TUI must not link the relay transport.
    pub fleet: Option<fleet::FleetSource>,
    /// The live fleet feed (the design notes, F3): a watch that pushes every
    /// machine's snapshot as it changes, instead of [`App::fleet_tick`] polling every few seconds.
    /// Same injection reason as [`fleet::FleetSource`]. `None` — or a watch that could not be
    /// opened — leaves polling as the only path, which is exactly how the rail worked before.
    pub fleet_watch: Option<fleet::FleetWatchSource>,
    /// The fleet rail's environment switch (`App::fleet_switch`): resolves a machine the rail
    /// names to the endpoint the TUI moves to. Same injection reason as [`fleet::FleetSource`].
    pub switch_env: Option<fleet::SwitchHook>,
    /// The fleet rail's per-turn credential (`App::submit`): tell the machine being driven to run
    /// the next turn with this machine's own provider key. Same injection reason as
    /// [`fleet::SwitchHook`] — the relay transport is not linked into the TUI.
    pub turn: Option<fleet::TurnHook>,
    /// This PC's own model catalog (`App::picker_models`), asked for when a remote session opens the
    /// picker. Injected by the `rally` crate for the same reason as [`fleet::FleetSource`]: the
    /// catalog is built from core's config/credentials, which the TUI does not link.
    pub local_models: Option<local_models::LocalModels>,
    /// Start the event stream for a machine the app has just focused (the design notes,
    /// M3). Each machine gets its own long-lived `chat.event` stream, and every event carries the host
    /// it came from so the app can route it to that machine's store and no other.
    ///
    /// The app cannot open the stream itself: the channel and the runtime that send into it live in
    /// `crates/rally-tui/src/lib.rs`, not in `App`. So the binary hands this hook (holding `stx`)
    /// down, and the app calls it once per host. Left `None` headless (tests), where stores are fed
    /// directly and no stream is expected.
    pub spawn_stream: Option<SpawnStream>,
}

/// How the binary starts an event stream for a machine the app focuses (see [`TuiOptions::spawn_stream`]).
///
/// It is a closure rather than a channel because the app must not know how a stream is opened — it
/// only knows *that* one is needed for a host it has not seen before. The binary closes over its own
/// sender and spawns `api::sse::run` bound to that host's client.
#[derive(Clone)]
pub struct SpawnStream(std::sync::Arc<dyn Fn(Host, crate::api::Client) + Send + Sync>);

impl SpawnStream {
    pub fn new(f: impl Fn(Host, crate::api::Client) + Send + Sync + 'static) -> SpawnStream {
        SpawnStream(std::sync::Arc::new(f))
    }

    /// Start streaming `host` through `client`.
    pub fn start(&self, host: Host, client: crate::api::Client) {
        (self.0)(host, client)
    }
}

impl std::fmt::Debug for SpawnStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpawnStream")
    }
}

/// A host, re-exported where [`TuiOptions`] needs it without a path through `api`.
pub use crate::api::Host;

/// An async endpoint resolution (`Service.ensure` behind a managed-service control).
pub type EndpointHook = std::sync::Arc<dyn Fn() -> futures::future::BoxFuture<'static, anyhow::Result<crate::api::Endpoint>> + Send + Sync>;

/// `TuiInput.server.service`: how the TUI recovers its managed background service.
#[derive(Clone)]
pub struct ServiceHooks {
    /// `service.reconnect()`: find the running service, starting it again if it stopped
    /// (possibly on a new port/password).
    pub reconnect: EndpointHook,
    /// `service.restart()`: stop the service (handing persistent terminals off) and start it again.
    pub restart: EndpointHook,
}

impl std::fmt::Debug for ServiceHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServiceHooks")
    }
}

pub type Apply = Box<dyn FnOnce(&mut App) + Send>;

pub enum AppMsg {
    Sse(SseMsg),
    Apply(Apply),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    Home,
    /// A session, and the machine whose server it lives on. The machine is part of the address, not
    /// a decoration: routing a chat is sending its reads to that server, and a bare id would say
    /// nothing about which one. See [`crate::api::Host`].
    Session(crate::api::Host, String),
    /// Plugin route (`diff`, `stats`).
    Plugin(String),
    /// Read-only factory floor (Phase F1).
    Factory,
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub title: Option<String>,
    pub message: String,
    pub variant: String,
    pub duration: u64,
    pub action: Option<(String, String)>,
    pub shown: Option<Instant>,
}

impl Toast {
    pub fn new(variant: &str, message: impl Into<String>) -> Toast {
        Toast { title: None, message: message.into(), variant: variant.into(), duration: 5000, action: None, shown: None }
    }
    pub fn title(mut self, t: impl Into<String>) -> Toast {
        self.title = Some(t.into());
        self
    }
    pub fn duration(mut self, d: u64) -> Toast {
        self.duration = d;
        self
    }
}

/// What per-session UI state is addressed by: the machine, and the session on it. The focused
/// machine's entries are still kept in the same maps as every other machine's, because scroll and
/// drafts are cheap and are wanted back the moment focus returns.
pub type ViewKey = (crate::api::HostKey, String);

/// An open tab: a session **on a machine**. The pair the design writes as `(Host, String)`, kept as
/// a named struct so a host can never be mistaken for an id or read as `.1` by accident.
///
/// Two tab lists are equal when they name the same machine and session; the machine is compared
/// through [`crate::api::Host`]'s identity (its id), so a peer that reports a new display name is
/// still the same place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub host: crate::api::Host,
    pub id: String,
}

impl Tab {
    pub fn new(host: crate::api::Host, id: impl Into<String>) -> Tab {
        Tab { host, id: id.into() }
    }
}

impl std::fmt::Display for Tab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.host.name, self.id)
    }
}

/// Per-session view state.
#[derive(Clone, Debug, Default)]
pub struct SessionView {
    /// Lines scrolled up from the bottom (0 = following).
    pub scroll_from_bottom: usize,
    pub expanded: HashMap<String, bool>,
    pub sidebar_open: Option<bool>,
    pub loaded: bool,
    /// Invisible lines appended so a jump target can reach the viewport top.
    pub nav_slack: usize,
}

/// Autocomplete popup state.
#[derive(Clone, Debug, Default)]
pub struct Autocomplete {
    pub mode: String,
    pub index: usize,
    pub selected: usize,
    pub items: Vec<AcItem>,
    pub loading: bool,
    pub error: bool,
    pub query: String,
    pub armed: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct AcItem {
    pub display: String,
    pub description: Option<String>,
    pub label: Option<String>,
    pub value: String,
    pub kind: String,
    pub directory: bool,
    pub data: Value,
    /// A file option's path without its line range (`part.path`, what frecency records).
    pub path: Option<String>,
    pub destructive: Option<String>,
}

/// What OpenTUI sends when the renderer stops: the terminal's default cursor color and style.
pub const CURSOR_RESET: &str = "\x1b]12;default\x07\x1b]112\x07\x1b[0 q";

/// How long a deliberate switch keeps ownership of connection statuses. A remote reattach over a
/// relay can start with a missed handshake and a retry (each connect attempt has a 2 s timeout),
/// but the reconnect modal must not cover the chat being opened while that settles.
pub(crate) const SWITCH_GRACE: Duration = Duration::from_secs(12);

/// The cursor color (OSC 12) and style (DECSCUSR) the terminal was last given. Like OpenTUI's renderer, each is
/// sent only when it changes, while a text input shows the cursor; nothing is sent while none does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CursorSent {
    pub style: Option<u8>,
    pub color: Option<crate::theme::Rgba>,
}

impl CursorSent {
    /// The escape sequences that bring the terminal to `look`.
    pub fn update(&mut self, look: Option<(u8, crate::theme::Rgba)>) -> String {
        let Some((style, color)) = look else { return String::new() };
        let mut out = String::new();
        if self.color != Some(color) {
            out.push_str(&format!("\x1b]12;#{:02x}{:02x}{:02x}\x07", color.r, color.g, color.b));
            self.color = Some(color);
        }
        if self.style != Some(style) {
            out.push_str(&format!("\x1b[{style} q"));
            self.style = Some(style);
        }
        out
    }
}

/// Permission prompt UI state.
#[derive(Clone, Debug, Default)]
pub struct PermissionUi {
    pub id: String,
    pub selected: usize,
    pub expanded: bool,
    pub rejecting: bool,
    pub reject_text: String,
}

/// Form prompt UI state.
#[derive(Clone, Debug, Default)]
pub struct FormUi {
    pub id: String,
    pub tab: usize,
    pub row: usize,
    pub answers: serde_json::Map<String, Value>,
    pub editing: bool,
    pub text: String,
    pub error: Option<String>,
    pub acknowledged: HashSet<String>,
    pub review_scroll: usize,
}

pub struct App {
    pub opts: TuiOptions,
    /// The client for the **focused host** (`App::host`). Every `self.client` call site in this
    /// crate talks to the machine you are looking at, so this stays the one field they read; what
    /// changed with multi-environment tabs is only how it is *resolved* — on a focus change this is
    /// reassigned from [`App::clients`], the per-machine map below, instead of a single shared
    /// connection being moved.
    pub client: Client,
    /// One client per machine, keyed by host id. A client is pinned to the endpoint it was minted
    /// for and keeps its own `Conn`, so two machines' reads cannot be redirected into each other by
    /// a switch. The **focused** host's client is in this map too; [`App::client`] is a copy of that
    /// entry (a `Client` is a cheap handle), so a focus change only reassigns [`App::client`].
    pub clients: HashMap<crate::api::HostKey, Client>,
    /// The store for the **focused host** ([`App::host`]) — the same trick as [`App::client`]: the
    /// hundreds of `self.store` reads stay put, and a focus change moves the store here.
    ///
    /// The focused host's store lives in this field, not in [`App::stores`], so there is exactly one
    /// copy of each machine's state: [`App::focus_host`] swaps the outgoing store back into the map
    /// and takes the incoming one out.
    pub store: Store,
    /// Every machine's store except the focused one. Leaving a machine keeps its store here — a
    /// chat opened on it stays loadable without a re-read — and returning to it takes the same store
    /// back out instead of starting empty.
    pub stores: HashMap<crate::api::HostKey, Store>,
    /// The machine whose client and store are in [`App::client`] / [`App::store`].
    pub host: crate::api::Host,
    /// The working directory each machine was last using. `opts.directory` carries one value for
    /// the whole app, but a path that means something on one machine ("/home/me/src/api") is
    /// meaningless on another, so the directory a new chat, `ctrl+space l` and the catalogs carry is
    /// kept per host and moved into `opts.directory` on a focus change.
    pub host_dirs: HashMap<crate::api::HostKey, String>,
    /// Which machines already have a live event stream. The stream is spawned by the binary
    /// (`crates/rally-tui/src/lib.rs`), which owns the channel and the runtime; the app cannot open
    /// one itself, so [`TuiOptions::spawn_stream`] is the seam it calls the first time it focuses a
    /// host that has none.
    pub streams: std::collections::HashSet<crate::api::HostKey>,
    /// How many times a machine's session list has been asked for (`App::fetch_host_sessions`).
    ///
    /// The fetch is spawned, so nothing else about it is observable in a headless test: who asked
    /// and what came back is gone by the time the test runs. This counter is what makes the
    /// *decision* to fetch assertable — the one thing an open path can get wrong (asking on every
    /// open, or never asking on the path that needs it) and still look correct from the store.
    pub host_session_fetches: u32,
    pub config: Config,
    pub keybinds: Keybinds,
    pub themes: ThemeManager,
    pub syntax: SyntaxStyle,
    pub thinking_syntax: SyntaxStyle,
    pub route: Route,
    pub editor: Editor,
    pub dialogs: Vec<Dialog>,
    pub toast: Option<Toast>,
    pub toast_queue: Vec<Toast>,
    /// Per-session view state, keyed by **(machine, session)**: a session id only means something
    /// on the machine that owns it, so scroll and expansion never carry from one server to another.
    pub views: HashMap<ViewKey, SessionView>,
    pub connection: ConnStatus,
    pub connection_since: Instant,
    pub ever_connected: bool,
    /// How long a deliberate environment switch owns connection statuses. The reattach can miss
    /// the SSE handshake and retry; those failures are part of the switch, not a lost connection.
    pub switching_until: Option<Instant>,
    pub pending_keys: Vec<Stroke>,
    pub pending_deadline: Option<Instant>,
    /// The pending leader was typed into a focused terminal. `terminal_key` seeded `pending_keys`
    /// (and still forwarded the leader byte to the PTY); only a narrow allowlist of followers may
    /// fire an app command, every other one goes back to the shell. See `terminal_key`.
    pub terminal_leader_pending: bool,
    pub hits: Vec<(Rect, Click)>,
    pub dialog_hits: Vec<(Rect, crate::ui::dialog::DialogHit)>,
    pub size: (u16, u16),
    pub tx: UnboundedSender<AppMsg>,
    pub quit: bool,
    pub start: Instant,
    pub history: History,
    pub stash: Stash,
    pub models: ModelPrefs,
    pub pins: SessionPins,
    pub keyed: KeyedStore,
    /// The `/cd ` MRU list (`recent-directories.jsonl`): what the directory autocomplete offers first.
    pub recent_dirs: RecentDirs,
    pub agent_current: Option<String>,
    pub agent_drafts: HashMap<String, String>,
    pub model_selection: HashMap<String, ModelRef>,
    pub autoaccept: bool,
    pub autocomplete: Option<Autocomplete>,
    pub dismissed_text: Option<String>,
    pub interrupt: u8,
    pub interrupt_at: Option<Instant>,
    /// Transcript wheel scrolling: acceleration and the fractional remainder.
    pub wheel: input::Wheel,
    pub placeholder: usize,
    /// Voice dictation: the recording in flight and the warm STT worker behind it.
    pub voice: voice::Voice,
    pub permission_ui: Option<PermissionUi>,
    pub form_ui: Option<FormUi>,
    /// Open tabs, each naming the machine it lives on (the design notes, M4).
    /// Two machines' tabs share one list, so this is what lets you stay on `work` with a `buildbox`
    /// chat open beside its own: the host is how a tab's reads are addressed.
    pub tabs: Vec<Tab>,
    /// Recently closed tabs, with their machine, so `ctrl+shift+t` returns one to where it was.
    pub closed_tabs: Vec<Tab>,
    pub shell_output: HashMap<String, String>,
    /// Unsent prompts, keyed by **(machine, session)** for the same reason as [`App::views`].
    pub drafts: HashMap<ViewKey, crate::state::PromptInfo>,
    /// The cursor the last frame showed: its DECSCUSR style and color (`None`: no text input owns it).
    pub cursor_look: Option<(u8, crate::theme::Rgba)>,
    /// Tab motion (`session-tabs.tsx`): per-tab pulses and tweens of the rail and the strip, and the last step.
    pub rail_fx: HashMap<String, tab_fx::RailFx>,
    pub strip_fx: HashMap<String, tab_fx::StripFx>,
    pub rail_shimmer: HashMap<String, tab_fx::TitleShimmer>,
    pub strip_shimmer: HashMap<String, tab_fx::TitleShimmer>,
    pub fx_last: Option<Instant>,
    /// `promptPulses`: prompts enqueued into a tabbed session that was not routed, per root session.
    pub prompt_pulses: HashMap<String, u64>,
    /// The session-tabs context's `focused` (focus events and any key) and the viewed-state acknowledgements
    /// (`session.view`): the idle watermark acknowledged per root session, and the retry timer and attempt.
    pub view_focus: Option<bool>,
    pub view_acked: HashMap<String, i64>,
    pub view_retry: (Option<Instant>, u32),
    /// Sessions whose title is being generated (`data.session.title.pending`).
    pub title_generating: std::collections::HashSet<String>,
    /// `runPendingAction`: inbox items with an undo in flight.
    pub pending_actions: std::collections::HashSet<String>,
    /// Bytes of `media:` refs read so far (`createMediaCache`).
    pub media: std::sync::Arc<media::MediaCache>,
    pub epilogue: Option<String>,
    pub default_model: Option<ModelRef>,
    pub prompt_sent: bool,
    pub theme_preview_initial: Option<String>,
    pub notified: HashSet<String>,
    pub focused: Option<bool>,
    pub prompt_rect: Rect,
    pub transcript_rect: Rect,
    /// The session's content area after the rail (what `draw_session` receives): the selection
    /// uses it to tell the rail from the chat. Empty on non-session routes.
    pub session_rect: Rect,
    /// Where the session sidebar was drawn this frame, so a chat drag stops at it. Empty when the
    /// sidebar is not on screen.
    pub sidebar_rect: Rect,
    pub transcript_lines: usize,
    pub frame: u64,
    pub dirty: bool,
    pub suspend_requested: bool,
    pub editor_requested: bool,
    pub dialog_rect: Option<Rect>,
    pub render_rev: u64,
    pub update: update::UpdateUi,
    pub tab_menu: Option<tabs::TabMenu>,
    pub rail_pref: u16,
    /// Is the left rail sized from its content (`true`, the default) rather than from
    /// [`App::rail_pref`]? Dragging the handle stores a manual width and turns this off; a
    /// double-click on the handle turns it back on. Persisted in the `layout` keyed store.
    pub rail_auto: bool,
    pub rail_scroll: u16,
    /// The left panel's shape (full/compact/hidden), cycled by `session.rail.toggle` and
    /// persisted in the layout store; `tabs.rail` in cli.json is only its starting value.
    /// Distinct from the right session sidebar (`session.sidebar.toggle`).
    pub rail_mode: tabs::RailMode,
    /// When the left rail's age labels were last checked / last dirtied a frame
    /// (`App::rail_age_tick`): the check is throttled to once a second, and a frame is
    /// dirtied only when a label actually changed since the last dirtying.
    pub rail_age_checked: Option<i64>,
    pub rail_age_dirtied: Option<i64>,
    pub resizing: Option<tabs::Resizing>,
    pub last_handle_click: Option<Instant>,
    /// Click targets of the tab renderers, in draw order: the rectangle and the tab it opens
    /// (`None` for the "+" slot). A tab carries its machine, because the tab list is fleet-wide
    /// (the design notes, M7): a click on a `buildbox` tab has to navigate to
    /// `(buildbox, id)`, not to whichever machine is focused.
    pub tab_hits: Vec<(Rect, Option<Tab>)>,
    /// The fleet rail's chat rows, for the mouse: the envelope, the row index and that row's chat
    /// id, all from the frame that drew it. A click writes the row's position into `fleet.selected`
    /// and runs the same activation `enter` does, so the row clicked is the row opened. The chat id
    /// is what makes a *stale* target safe: a fleet poll that drops a chat slides its neighbour into
    /// that position, and a click whose id no longer matches opens nothing instead of the neighbour.
    /// A remote chat needs this at all because its id belongs to another server, so it has no
    /// `tab_hits` entry to navigate to. Environment rows deliberately keep no entry here (a click
    /// on one opens nothing), and neither do headings, spend lines or the empty hint.
    pub fleet_hits: Vec<(Rect, usize, String)>,
    /// Where the factory floor was opened from, per machine: closing it returns to that
    /// machine's route. Keyed by host because a floor opened on one machine must not send a
    /// close on another back across the fleet (`navigate` would follow the route's host).
    pub previous_route: HashMap<crate::api::HostKey, Route>,
    pub diff: Option<diffview::DiffViewer>,
    /// The session side panel (`/diff` inside a session) and its requested presentation.
    pub panel: Option<panel::PanelTarget>,
    pub panel_requested: panel::Presentation,
    pub diff_memory: Option<String>,
    pub stats: Option<stats::StatsState>,
    pub terminal_lists: HashMap<String, Vec<Value>>,
    pub terminal_states: HashMap<String, terminal::TermState>,
    /// Per-session split layouts (the TUI terminal multiplexer), keyed by session id.
    pub terminal_layouts: HashMap<String, terminal::TermLayout>,
    /// Last drawn pane rectangles of the current session: `(leaf id, rect)` in layout
    /// order. Mouse focus, wheel scroll, selection bounds and copy mode read these.
    pub terminal_pane_rects: Vec<(String, Rect)>,
    /// Placeholder leaf sequence (`pending:<n>`) for terminals still being created.
    pub terminal_pending_seq: u64,
    /// Placeholder panes the user closed while their PTY was still loading: when it
    /// arrives it stays in the picker instead of resurrecting the pane.
    pub terminal_cancelled: HashSet<String>,
    /// Whether the current session's terminal dock is open; saved/restored per session
    /// on navigation so each session keeps its own layout visibility.
    pub terminal_open: bool,
    pub terminal_open_by_session: HashMap<String, bool>,
    pub terminals_available: bool,
    pub right_focus: bool,
    pub pane_pref: Option<u16>,
    pub terminal_rect: Rect,
    pub composer: Option<composer::Composer>,
    pub subagents_active: bool,
    /// Incremental transcript render cache (see `tcache`).
    pub tcache: tcache::TranscriptCache,
    /// Sessions looked up because a message links them (each once).
    pub link_lookups: HashSet<String>,
    /// Bumped whenever the syntax styles are rebuilt (render caches key on it).
    pub style_epoch: u64,
    /// Fixed clock for tests (`now()` returns it when set).
    pub clock: Option<i64>,
    /// Rendered file diffs of the diff viewer, by content/width/theme hash.
    #[allow(clippy::type_complexity)]
    pub diff_cache: std::cell::RefCell<HashMap<u64, (Vec<crate::ui::text::SLine>, Vec<usize>)>>,
    /// Native-style mouse text selection over the rendered screen.
    pub selection: Option<selection::Selection>,
    /// The selection came from message navigation (`alt+↑`), so `y` copies it.
    pub selection_from_nav: bool,
    /// Keyboard copy mode (vim motions over the last frame).
    pub copy_mode: Option<copy_mode::CopyMode>,
    /// Last rendered frame (selection text source).
    pub last_frame: Option<ratatui::buffer::Buffer>,
    /// V1 history import badge: current progress and when the badge appeared (spinner phase).
    pub migration: Option<(migration::MigrationProgress, Instant)>,
    /// Busy turns per session (status line above the prompt; an rally addition).
    pub busy: HashMap<String, busy::Turn>,
    /// Failed assistant messages whose free-limit notice was already handled.
    pub free_limits_handled: HashSet<String>,
    /// In-memory copy of the `go-upsell` storage: last time the offer opened, and "don't show again".
    pub go_upsell_memory: (Option<i64>, bool),
    /// OSC 7501 records last sent to the terminal.
    pub program_status: program_status::ProgramStatus,
    /// The location last synced and whether the server reported it missing.
    pub location: location::LocationState,
    /// The session list dialog's server search.
    pub session_search: session_list::SessionSearch,
    /// The Open dialog's own session list (`session.list` on open) and the session its filter names by exact ID.
    pub open_sessions: workspace::OpenSessions,
    /// Project names by ID (`data.project`), from project listings.
    pub project_names: HashMap<String, String>,
    /// The plugin manager dialog's state.
    pub plugins: plugins::PluginsState,
    /// Built-in features disabled from `/plugins` for this run.
    pub disabled_builtins: HashSet<String>,
    /// Live reload of `cli.json`.
    pub config_watch: config_watch::ConfigWatch,
    /// The open `/connect` dialogs and their sign-in attempts.
    pub integration: integration::Flows,
    /// The routed session's `/goal` (goal plugin RPC).
    pub goal: goal::GoalTracker,
    /// Usage-limit warnings already shown (`<provider>/<model>:low|reached`): each shows once per
    /// process, however many sessions use the model (one `App` per process).
    pub usage_warned: HashSet<String>,
    /// The `/usage` dashboard's recorded usage, fetched from the server (see [`usage::UsageRecords`]).
    pub usage: usage::UsageRecords,
    /// The fleet rail (`tabs.fleet`): the injected source, the last snapshot and the cursor.
    pub fleet: fleet::Fleet,
    /// This PC's own models when the TUI is on another machine (`picker_models`).
    pub local_models: local_models::LocalCatalog,
    /// The read-only factory floor's snapshot and cursor.
    pub factory: factory::Factory,
}

impl App {
    pub fn new(opts: TuiOptions, config: Config, tx: UnboundedSender<AppMsg>) -> App {
        let client = Client::new(&opts.url, opts.password.as_deref(), &opts.directory);
        let mode = match config.theme_mode() {
            "light" => Mode::Light,
            _ => Mode::Dark,
        };
        let lock = Mode::parse(config.theme_mode());
        let themes = ThemeManager::new(config.theme_name(), mode, lock);
        let syntax = SyntaxStyle::from_theme(&themes.current);
        let thinking_syntax = SyntaxStyle::muted(&themes.current);
        let state = crate::util::paths::state_dir();
        let keybinds = config.keybinds();
        let channel = if opts.channel.is_empty() { "latest".to_string() } else { opts.channel.clone() };
        let autoaccept = opts.auto || config.permissions_mode() == "autoaccept";
        let route = match &opts.session {
            // `--session <id>` names a session on the machine this TUI was started against, before
            // any fleet machine has been focused, so it is that machine's by definition.
            Some(id) if !opts.fork => Route::Session(Host::local(fleet::LOCAL_MACHINE), id.clone()),
            _ => Route::Home,
        };
        let mut app = App {
            client,
            clients: HashMap::new(),
            store: Store::new(&opts.directory),
            stores: HashMap::new(),
            host: Host::local(fleet::LOCAL_MACHINE),
            host_dirs: HashMap::new(),
            streams: HashSet::new(),
            host_session_fetches: 0,
            keybinds,
            themes,
            syntax,
            thinking_syntax,
            route,
            editor: Editor::new(),
            dialogs: Vec::new(),
            toast: None,
            toast_queue: Vec::new(),
            views: HashMap::new(),
            connection: ConnStatus::Connecting,
            connection_since: Instant::now(),
            ever_connected: false,
            switching_until: None,
            pending_keys: Vec::new(),
            pending_deadline: None,
            terminal_leader_pending: false,
            hits: Vec::new(),
            dialog_hits: Vec::new(),
            size: (80, 24),
            tx,
            quit: false,
            start: Instant::now(),
            history: History::load(state.join("prompt-history.jsonl")),
            stash: Stash::load(state.join("prompt-stash.jsonl")),
            models: ModelPrefs::load(state.join("model.json")),
            pins: SessionPins::load(state.join("session.json")),
            keyed: KeyedStore::new(&state, &channel),
            recent_dirs: RecentDirs::load(state.join(crate::state::RECENT_DIRS_FILE)),
            agent_current: opts.agent.clone(),
            agent_drafts: HashMap::new(),
            model_selection: HashMap::new(),
            autoaccept,
            autocomplete: None,
            dismissed_text: None,
            interrupt: 0,
            interrupt_at: None,
            wheel: Default::default(),
            placeholder: rand::random_range(0..3),
            voice: Default::default(),
            permission_ui: None,
            form_ui: None,
            tabs: Vec::new(),
            closed_tabs: Vec::new(),
            shell_output: HashMap::new(),
            drafts: HashMap::new(),
            pending_actions: Default::default(),
            media: Default::default(),
            cursor_look: None,
            rail_fx: HashMap::new(),
            strip_fx: HashMap::new(),
            rail_shimmer: HashMap::new(),
            strip_shimmer: HashMap::new(),
            fx_last: None,
            prompt_pulses: HashMap::new(),
            view_focus: None,
            title_generating: Default::default(),
            view_acked: HashMap::new(),
            view_retry: (None, 0),
            epilogue: None,
            default_model: None,
            prompt_sent: false,
            theme_preview_initial: None,
            notified: HashSet::new(),
            focused: None,
            prompt_rect: Rect::default(),
            transcript_rect: Rect::default(),
            session_rect: Rect::default(),
            sidebar_rect: Rect::default(),
            transcript_lines: 0,
            frame: 0,
            dirty: true,
            update: Default::default(),
            suspend_requested: false,
            editor_requested: false,
            dialog_rect: None,
            render_rev: 0,
            tab_menu: None,
            rail_pref: tabs::SESSION_SIDEBAR_WIDTH,
            rail_auto: true,
            rail_scroll: 0,
            rail_mode: tabs::RailMode::parse(config.tabs_rail()),
            rail_age_checked: None,
            rail_age_dirtied: None,
            resizing: None,
            last_handle_click: None,
            tab_hits: Vec::new(),
            fleet_hits: Vec::new(),
            previous_route: HashMap::new(),
            diff: None,
            panel: None,
            panel_requested: panel::Presentation::Panel,
            diff_memory: None,
            stats: None,
            terminal_lists: HashMap::new(),
            terminal_states: HashMap::new(),
            terminal_layouts: HashMap::new(),
            terminal_pane_rects: Vec::new(),
            terminal_pending_seq: 0,
            terminal_cancelled: HashSet::new(),
            terminal_open: true,
            terminal_open_by_session: HashMap::new(),
            terminals_available: false,
            right_focus: false,
            pane_pref: None,
            terminal_rect: Rect::default(),
            composer: None,
            subagents_active: true,
            tcache: tcache::TranscriptCache::default(),
            link_lookups: HashSet::new(),
            style_epoch: 0,
            clock: None,
            diff_cache: Default::default(),
            selection: None,
            selection_from_nav: false,
            copy_mode: None,
            last_frame: None,
            migration: None,
            busy: HashMap::new(),
            free_limits_handled: HashSet::new(),
            go_upsell_memory: (None, false),
            program_status: Default::default(),
            location: Default::default(),
            session_search: Default::default(),
            open_sessions: Default::default(),
            project_names: HashMap::new(),
            plugins: Default::default(),
            disabled_builtins: HashSet::new(),
            config_watch: Default::default(),
            integration: Default::default(),
            goal: Default::default(),
            usage_warned: HashSet::new(),
            usage: Default::default(),
            fleet: fleet::Fleet { hook: opts.fleet.clone(), watch: opts.fleet_watch.clone(), ..Default::default() },
            local_models: local_models::LocalCatalog { hook: opts.local_models.clone(), ..Default::default() },
            factory: factory::Factory::default(),
            config,
            opts,
        };
        if let Some(p) = app.opts.prompt.clone() {
            app.editor.insert(&p);
        }
        // The machine this TUI started on is a host like any other: its client and store go into the
        // per-machine maps (the store stays in `App::store`, see its doc), and its directory is the
        // one the CLI was launched in, remembered the same way a switch records a peer's.
        app.clients.insert(app.host.key(), app.client.clone());
        app.host_dirs.insert(app.host.key(), app.opts.directory.clone());
        app.ensure_stream(&app.host.clone());
        app.load_tabs();
        let layout = app.keyed.get("layout");
        if let Some(w) = layout.as_ref().and_then(|v| v.get("verticalTabsWidth").and_then(|w| w.as_u64())) {
            app.rail_pref = w as u16;
        }
        // The rail auto-sizes to its content unless the user dragged it to a width of their own.
        // An older store has no `verticalTabsWidthAuto`, and a stored width used to mean "manual",
        // so absence keeps the width it already loaded.
        if let Some(auto) = layout.as_ref().and_then(|v| v.get("verticalTabsWidthAuto").and_then(|a| a.as_bool())) {
            app.rail_auto = auto;
        } else if app.rail_pref != tabs::SESSION_SIDEBAR_WIDTH {
            app.rail_auto = false;
        }
        if let Some(mode) = layout.as_ref().and_then(|v| v.get("leftRailMode").and_then(|m| m.as_str())) {
            app.rail_mode = tabs::RailMode::parse(mode);
        }
        app.pane_pref = layout.as_ref().and_then(|v| v.get("paneWidth").or_else(|| v.get("terminalWidth")).and_then(|w| w.as_u64())).map(|w| w as u16);
        app
    }

    /// Test/headless constructor.
    pub fn headless(opts: TuiOptions, config: Config) -> App {
        let (tx, _rx) = unbounded_channel();
        App::new(opts, config, tx)
    }

    // ---- async plumbing ----------------------------------------------------

    pub fn spawn<T: Send + 'static>(
        &self,
        fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        then: impl FnOnce(&mut App, anyhow::Result<T>) + Send + 'static,
    ) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else { return };
        let tx = self.tx.clone();
        handle.spawn(async move {
            let r = fut.await;
            let _ = tx.send(AppMsg::Apply(Box::new(move |app| then(app, r))));
        });
    }

    /// Spawn a request whose errors become error toasts.
    pub fn call<T: Send + 'static>(
        &self,
        fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        ok: impl FnOnce(&mut App, T) + Send + 'static,
    ) {
        self.spawn(fut, move |app, r| match r {
            Ok(v) => ok(app, v),
            Err(e) => app.toast_error(&e),
        });
    }

    pub fn toast(&mut self, t: Toast) {
        if self.toast.is_some() && !self.toast_queue.is_empty() {
            self.toast_queue.push(t);
            return;
        }
        let mut t = t;
        t.shown = Some(Instant::now());
        self.toast = Some(t);
        self.dirty = true;
    }

    pub fn toast_error(&mut self, e: &anyhow::Error) {
        self.toast(Toast::new("error", error_message(e)));
    }

    pub fn info(&mut self, msg: &str) {
        self.toast(Toast::new("info", msg));
    }

    /// Is the server the TUI talks to running on this machine?
    ///
    /// Neither half is enough alone: `opts.local_server` is the *launch* flag and stays `true` after an environment
    /// switch (so a remote peer would still be treated as local), while `fleet.env.is_none()` is also true for
    /// `--server http://other`, which is remote without ever switching. Both must hold.
    pub fn on_this_machine(&self) -> bool {
        self.opts.local_server && self.fleet.env.is_none()
    }

    // ---- derived state -----------------------------------------------------

    pub fn theme(&self) -> &crate::theme::Theme {
        &self.themes.current
    }

    pub fn session_id(&self) -> Option<&str> {
        match &self.route {
            // The id alone is what most of the app means by "the session" (a tab id, a store key);
            // the host is how it is *addressed*, and `route_host` gives that. Everything that has to
            // name a server reads it from there, so an id can never quietly stand in for a machine.
            Route::Session(_, id) => Some(id),
            _ => None,
        }
    }

    /// The machine the open route belongs to. `Home`, a plugin or the factory have no session and so
    /// no machine of their own; the focused host is what they act on, and is what this reports.
    pub fn route_host(&self) -> &Host {
        match &self.route {
            Route::Session(host, _) => host,
            _ => &self.host,
        }
    }

    /// A route to `id` **on the focused machine**. A session that was just read from the focused
    /// store belongs to that store's machine, so binding the route to it is what keeps a later read
    /// going to the same server; a caller that has a different machine in mind names it itself
    /// rather than going through here.
    pub fn session_route(&self, id: impl Into<String>) -> Route {
        Route::Session(self.host.clone(), id.into())
    }

    /// The store of one machine. The focused machine's store is [`App::store`]; any other that has
    /// been visited is in [`App::stores`]; a machine never visited has no store yet, which reads as
    /// "nothing loaded" — never as another machine's transcript.
    pub fn store_for(&self, host: &Host) -> Option<&Store> {
        if host.key() == self.host.key() { Some(&self.store) } else { self.stores.get(&host.key()) }
    }

    /// Start `host`'s event stream, once. Streams are owned by the binary (it has the channel), so
    /// this asks the injected [`SpawnStream`]; with none (tests, headless), nothing is asked and a
    /// store is fed directly by whoever is driving the test.
    pub(crate) fn ensure_stream(&mut self, host: &Host) {
        let key = host.key();
        if self.streams.contains(&key) {
            return;
        }
        let Some(spawn) = self.opts.spawn_stream.clone() else { return };
        let Some(client) = self.clients.get(&key).cloned() else { return };
        self.streams.insert(key);
        spawn.start(host.clone(), client);
    }

    /// Move the app's focus to `host`, taking its client and store from the per-machine maps and
    /// putting the ones it was on back.
    ///
    /// This is the single place [`App::client`] and [`App::store`] are reassigned, which is what lets
    /// every `self.client` and `self.store` call site keep reading one field: the code does not know
    /// about machines, the resolution does. The outgoing store goes **into** the map rather than
    /// being dropped, so a machine you leave keeps its transcripts and a return to it is a swap, not
    /// a refetch. A machine never visited before gets an empty store at its own directory.
    pub(crate) fn focus_host(&mut self, host: &Host, endpoint: Option<&crate::api::Endpoint>, directory: Option<&str>) {
        // `fleet.env` / `fleet.env_id` are a projection of the host being focused (`App::host` is
        // the authority; see their doc on `Fleet`). This is the one place they are written, so they
        // cannot disagree with the host. Without it the rail would draw the peer twice (once as
        // "here", once as a snapshot row), and `on_this_machine`/health would still call a peer local.
        self.fleet.env = Some(host.name.clone());
        self.fleet.env_id = host.id.clone();
        if host.key() == self.host.key() {
            // Already there. A re-resolved endpoint still has to be applied: the same machine can be
            // reached through a new tunnel port, and the client must follow it.
            if let (Some(endpoint), Some(client)) = (endpoint, self.clients.get(&host.key())) {
                client.set_endpoint(endpoint);
            }
            return;
        }
        // A panel (and the diff it shows) belongs to the session it was opened on, and a session
        // lives on exactly one machine: once focus moves elsewhere there is nothing valid to show,
        // so the panel is closed rather than left pointing at an id the focused store lacks.
        // Guarded on a panel being open: `close_panel` also clears `right_focus`, which a focused
        // terminal shares, and a focus change must not steal the terminal's focus.
        // The same-host branch above deliberately does none of this: re-pointing one machine's
        // endpoint is not a focus change.
        if self.panel.is_some() {
            self.close_panel();
            self.panel_requested = panel::Presentation::Panel;
        }
        // The directory and store of the machine we are leaving belong to it, not to the one we are
        // entering. Remember them before anything moves.
        let leaving = self.host.key();
        self.host_dirs.insert(leaving.clone(), self.opts.directory.clone());
        let old = std::mem::take(&mut self.store);
        self.stores.insert(leaving, old);

        self.host = host.clone();
        let key = host.key();
        // Mint the client for a machine never visited, or take the one it already has. A client is
        // pinned to its endpoint for its lifetime, so re-entering a machine keeps the same client —
        // and with it the same connection pool and event generation.
        let client = match self.clients.get(&key) {
            Some(client) => {
                if let Some(endpoint) = endpoint {
                    client.set_endpoint(endpoint);
                }
                client.clone()
            }
            None => {
                let endpoint = endpoint.cloned().unwrap_or_default();
                let directory = directory.map(str::to_string).unwrap_or_else(|| self.opts.directory.clone());
                let client = Client::new(&endpoint.url, endpoint.password.as_deref(), &directory);
                self.clients.insert(key.clone(), client.clone());
                client
            }
        };
        self.client = client;
        // The endpoint moves with the client so the settings the prompt reads agree with what it
        // talks to, and so a later `Client::new` for this host is minted against the right place.
        if let Some(endpoint) = endpoint {
            self.opts.url = endpoint.url.clone();
            self.opts.password = endpoint.password.clone();
        }
        // Whatever `opts.directory` said while another machine was focused is that machine's; the
        // machine we are entering uses the directory it was last on, which for a first visit is the
        // one the caller passed (the peer's own location, never this machine's path).
        let dir = self
            .host_dirs
            .get(&key)
            .cloned()
            .or_else(|| directory.map(str::to_string))
            .unwrap_or_else(|| self.opts.directory.clone());
        self.opts.directory = dir.clone();
        self.client.directory = dir.clone();
        // Its own store, kept from the last visit or started empty at its directory.
        let store = self.stores.remove(&key).unwrap_or_else(|| Store::new(&dir));
        self.store = store;
        if self.store.directory.is_empty() {
            self.store.directory = dir;
        }
        self.ensure_stream(host);
    }

    pub fn session(&self) -> Option<&SessionInfo> {
        self.session_id().and_then(|id| self.store.session(id))
    }

    /// Directory of the current location (session location or launch directory).
    pub fn location_dir(&self) -> String {
        self.session().map(|s| s.location.directory.clone()).filter(|d| !d.is_empty()).unwrap_or_else(|| self.opts.directory.clone())
    }

    pub fn loc(&self) -> Option<&crate::store::LocationData> {
        let d = self.location_dir();
        self.store.locations.get(&d).or_else(|| self.store.locations.get(&self.opts.directory))
    }

    pub fn all_agents(&self) -> Vec<AgentInfo> {
        self.loc().and_then(|l| l.agents.clone()).unwrap_or_default()
    }

    /// Selectable agents: `mode !== "subagent" && !hidden`.
    pub fn agents(&self) -> Vec<AgentInfo> {
        self.all_agents().into_iter().filter(|a| a.mode != "subagent" && !a.hidden).collect()
    }

    pub fn current_agent(&self) -> Option<AgentInfo> {
        let agents = self.agents();
        let selected = match self.session_id() {
            Some(sid) => self
                .agent_drafts
                .get(sid)
                .cloned()
                .or_else(|| self.opts.agent.clone())
                .or_else(|| self.store.session(sid).and_then(|s| s.agent.clone()))
                .or_else(|| self.agent_current.clone()),
            None => self.agent_current.clone(),
        };
        agents.iter().find(|a| Some(&a.id) == selected.as_ref()).cloned().or_else(|| agents.first().cloned())
    }

    pub fn agent_colors(&self) -> HashMap<String, Rgba> {
        let t = self.theme();
        let mut colors: Vec<Rgba> = Vec::new();
        for i in 0..t.categorical.len() {
            let c = t.categorical(i, 200);
            if !colors.iter().any(|x| x.same_value(&c)) {
                colors.push(c);
            }
        }
        if colors.is_empty() {
            colors.push(t.text.base);
        }
        let visible: Vec<AgentInfo> = self.all_agents().into_iter().filter(|a| !a.hidden).collect();
        visible
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let c = a.color.as_deref().and_then(Rgba::from_hex).unwrap_or(colors[i % colors.len()]);
                (a.id.clone(), c)
            })
            .collect()
    }

    pub fn default_agent_color(&self) -> Rgba {
        let t = self.theme();
        if t.categorical.is_empty() { t.text.base } else { t.categorical(0, 200) }
    }

    pub fn agent_color(&self, id: &str) -> Rgba {
        self.agent_colors().get(id).copied().unwrap_or_else(|| self.default_agent_color())
    }

    pub fn model_list(&self) -> Vec<ModelInfo> {
        self.loc().and_then(|l| l.models.clone()).unwrap_or_default()
    }

    pub fn providers(&self) -> Vec<ProviderInfo> {
        self.loc().and_then(|l| l.providers.clone()).unwrap_or_default()
    }

    fn selection_key(&self) -> String {
        let agent = self.current_agent().map(|a| a.id).unwrap_or_default();
        match self.session_id() {
            Some(s) => format!("{s}:{agent}"),
            None => format!("{}:{agent}", self.location_dir()),
        }
    }

    pub fn model_valid(&self, m: &ModelRef) -> bool {
        // The picker offers this PC's models on a remote session, so a choice made there must not be
        // rejected at send time. Locally the list is the env's own, so this is unchanged.
        let list = self.picker_models();
        list.is_empty() || list.iter().any(|x| x.provider_id == m.provider_id && x.id == m.id)
    }

    /// Current model: selection → CLI → session → agent → recent → server default.
    pub fn current_model(&self) -> Option<ModelRef> {
        if let Some(m) = self.model_selection.get(&self.selection_key()) {
            return Some(m.clone());
        }
        if let Some(cli) = &self.opts.model
            && let Some((p, m)) = cli.split_once('/')
        {
            return Some(ModelRef { provider_id: p.into(), id: m.into(), variant: None });
        }
        if let Some(m) = self.session().and_then(|s| s.model.clone()) {
            return Some(m);
        }
        if let Some(m) = self.current_agent().and_then(|a| a.model) {
            return Some(m);
        }
        let list = self.models_ref();
        for r in &self.models.recent {
            if list.iter().any(|x| x.provider_id == r.provider_id && x.id == r.model_id) {
                return Some(ModelRef { provider_id: r.provider_id.clone(), id: r.model_id.clone(), variant: None });
            }
        }
        self.default_model.clone()
    }

    pub fn current_variant(&self) -> Option<String> {
        let m = self.current_model()?;
        if let Some(v) = m.variant.clone().filter(|v| v != "default") {
            return Some(v);
        }
        self.models.variant(&format!("{}/{}", m.provider_id, m.id)).filter(|v| v != "default")
    }

    /// Pick a model: a model runs at the speed last used with it, as in upstream `speed.remembered`.
    pub fn set_model(&mut self, m: ModelRef, recent: bool) {
        // Recent/favorites always name the base model, never one of its speeds.
        if recent {
            self.models.add_recent(&m.provider_id, &m.id);
        }
        let m = self.apply_remembered_speed(m);
        self.set_model_inner(m, false);
    }

    /// Set the selection without re-applying a remembered speed (used when choosing the speed itself).
    pub(super) fn set_model_inner(&mut self, m: ModelRef, recent: bool) {
        if recent {
            self.models.add_recent(&m.provider_id, &m.id);
        }
        let key = self.selection_key();
        self.model_selection.insert(key, m);
        self.dirty = true;
    }

    pub fn set_agent(&mut self, id: &str) {
        if !self.agents().iter().any(|a| a.id == id) {
            self.toast(Toast::new("warning", format!("Agent not found: {id}")).duration(3000));
            return;
        }
        let model = self.current_model();
        self.agent_current = Some(id.to_string());
        if let Some(sid) = self.session_id().map(|s| s.to_string()) {
            self.agent_drafts.insert(sid, id.to_string());
        }
        if let Some(m) = model
            && self.session_id().is_some()
        {
            let key = self.selection_key();
            self.model_selection.entry(key).or_insert(m);
        }
        self.dirty = true;
    }

    pub fn running(&self) -> bool {
        self.session_id().is_some_and(|s| self.store.is_running(s))
    }

    pub fn connected(&self) -> bool {
        self.connection == ConnStatus::Connected
    }

    /// The focused machine's view state for `sid`, created empty on first touch.
    pub fn view(&mut self, sid: &str) -> &mut SessionView {
        self.view_mut_of(sid)
    }

    // ---- navigation --------------------------------------------------------

    pub fn navigate(&mut self, route: Route) {
        // A route names its machine, and everything below reads `self.store` and `self.client` —
        // the **focused** machine's. So a route for another machine focuses it first; otherwise the
        // id would be looked up in the wrong store and the reads sent to the wrong server, which is
        // exactly the cross-machine read this whole design forbids.
        //
        // The endpoint is the one already minted for that machine: a host with a client is one we
        // have talked to before, and `focus_host` only re-points it. A host with **no** client is a
        // caller bug — nothing has resolved where it lives — so this refuses rather than guess a
        // server, leaving the route where it was.
        if let Route::Session(host, _) = &route
            && host.key() != self.host.key()
        {
            let key = host.key();
            if !self.clients.contains_key(&key) {
                return;
            }
            let host = host.clone();
            self.focus_host(&host, None, None);
        }
        if self.route == route {
            return;
        }
        // Save draft of the current prompt.
        let key = self.session_id().unwrap_or("").to_string();
        if !key.is_empty() {
            // Each session keeps its own terminal dock visibility and split layout.
            self.terminal_open_by_session.insert(key.clone(), self.terminal_open);
        }
        if !self.editor.is_empty() {
            self.put_draft(&key, self.editor.info());
        }
        self.editor = Editor::new();
        self.history.reset();
        self.autocomplete = None;
        self.permission_ui = None;
        self.form_ui = None;
        self.interrupt = 0;
        self.route = route;
        // A chat just opened is no longer news: drop it from the rail's memory so the next poll
        // takes its row away, instead of holding a busy-or-unread chat that has now been seen.
        if let Route::Session(_, id) = self.route.clone() {
            self.rail_opened(&id);
        }
        let key = self.session_id().unwrap_or("").to_string();
        if let Some(d) = self.take_draft(&key) {
            self.editor.set(&d);
        }
        self.placeholder = rand::random_range(0..3);
        self.right_focus = false;
        self.selection = None;
        self.terminal_pane_rects.clear();
        if let Some(id) = self.session_id().map(|x| x.to_string()) {
            self.terminal_open = self
                .terminal_open_by_session
                .get(&id)
                .copied()
                .or_else(|| self.keyed.get("terminal-dock-open").and_then(|v| v.pointer(&format!("/sessions/{id}")).and_then(|x| x.as_bool())))
                .unwrap_or(true);
            self.ensure_terminal_layout(&id);
        }
        self.composer = None;
        // A panel belongs to its session: another route closes it.
        if self.panel.as_ref().is_some_and(|p| Some(p.session_id.as_str()) != self.session_id()) {
            self.close_panel();
        }
        if let Route::Session(_, id) = self.route.clone() {
            if self.terminals_available {
                self.refresh_terminals(&id);
            }
            self.open_tab(&id);
            self.sync_session(&id);
            self.epilogue_update();
        } else {
            self.epilogue = None;
        }
        // The rail's highlight is its own cursor: keep it on the chat that just became active,
        // otherwise `ctrl+tab` switches the session but the panel keeps pointing at the old one.
        self.sync_fleet_selection();
        self.dirty = true;
    }

    pub fn epilogue_update(&mut self) {
        if let Some(s) = self.session() {
            let title = crate::util::locale::truncate(&s.display_title(), 50);
            self.epilogue = Some(crate::ui::view_helpers::session_epilogue(&title, &s.id));
        }
    }

    // ---- tabs --------------------------------------------------------------

    fn tabs_key(&self) -> String {
        "tabs".into()
    }

    /// The key a machine's tab list is stored under. `None` is this machine.
    ///
    /// Tabs are scoped by **machine**, not by directory: `cwd` is per host now, so the same list
    /// filed under one machine's directory would vanish when another machine is focused, and a
    /// restart would not put back the tabs of the machine it did not happen to be on.
    fn tabs_slot(key: &crate::api::HostKey) -> String {
        key.0.clone().unwrap_or_default()
    }

    /// Key for per-tab animation state (pulses, shimmer, "title generating"): a tab is a session
    /// **on a machine**, so the same id open on two machines must not share one animation.
    /// `host_id:id`, with the empty id for the machine this TUI launched on.
    pub fn fx_key(&self, host: &crate::api::Host, session: &str) -> String {
        format!("{}:{session}", host.id.as_deref().unwrap_or(""))
    }

    /// Parse one saved tab list. `slot_host` is the machine the slot stands for, used for a tab
    /// saved before hosts were recorded; `here` is the machine this TUI is on, used for an
    /// explicitly empty host (a local tab that was saved while a peer was focused). The slot
    /// decides, never whichever machine happens to be focused at load time.
    fn saved_tabs(state: Option<&Value>, slot_host: &crate::api::Host, here: &crate::api::Host) -> Vec<Tab> {
        state
            .and_then(|s| s.get("tabs"))
            .and_then(|t| t.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|t| {
                        let id = t.get("sessionID").and_then(|s| s.as_str())?.to_string();
                        let host = match t.get("host").and_then(|h| h.as_str()) {
                            Some("") => here.clone(),
                            Some(hid) => crate::api::Host::new(Some(hid.to_string()), hid.to_string()),
                            None => slot_host.clone(),
                        };
                        Some(Tab::new(host, id))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Load the fleet-wide tab list: every machine's saved slice, merged into one list.
    ///
    /// The slices are written per machine ([`App::save_tabs`]) but the list they restore is one, so
    /// a restart puts back the tabs of every machine, not only those of the one it happens to be
    /// on. Entries are deduplicated by `(host, id)`: a slot can be read twice when an old save and
    /// a new one overlap, and the same tab must not appear twice.
    pub fn load_tabs(&mut self) {
        let v = self.keyed.get(&self.tabs_key()).unwrap_or(Value::Null);
        // An entry with no host belongs to the machine its slot names. When a peer is focused, the
        // empty slot still means the machine this TUI started on, not the focused one.
        let here = if self.host.is_local() { self.host.clone() } else { crate::api::Host::local(crate::app::fleet::LOCAL_MACHINE) };
        let mut tabs: Vec<Tab> = Vec::new();
        let push = |list: Vec<Tab>, tabs: &mut Vec<Tab>| {
            for t in list {
                let key = t.host.key();
                if !tabs.iter().any(|o| o.host.key() == key && o.id == t.id) {
                    tabs.push(t);
                }
            }
        };
        if self.config.tabs_scope() == "global" {
            // One list for the whole fleet, as it was saved.
            push(Self::saved_tabs(v.get("global"), &here, &here), &mut tabs);
        } else {
            let slot = Self::tabs_slot(&self.host.key());
            let mut focused_slot = false;
            if let Some(hosts) = v.get("hosts").and_then(|h| h.as_object()) {
                for (s, state) in hosts {
                    let slot_host = if s.is_empty() { here.clone() } else { crate::api::Host::new(Some(s.clone()), s.clone()) };
                    if *s == slot {
                        focused_slot = true;
                    }
                    push(Self::saved_tabs(Some(state), &slot_host, &here), &mut tabs);
                }
            }
            // The older `cwd` map is a fallback, read only when this machine has no slot of its
            // own: a later save always writes the slot, and a stale `cwd` entry must not undo it.
            if !focused_slot
                && let Some(state) = v.get("cwd").and_then(|c| c.get(&self.opts.directory))
            {
                push(Self::saved_tabs(Some(state), &self.host, &here), &mut tabs);
            }
        }
        self.tabs = tabs;
    }

    /// Write the fleet-wide tab list back, one slice per machine.
    ///
    /// Every machine with a tab gets its own slot, and the focused machine gets one even with no
    /// tab (closing its last tab must persist as an empty list, not as its old one). Slots of
    /// machines this save does not own are left exactly as they were, so saving on one machine
    /// never erases what another has open. `tabs.scope == "global"` keeps the single list.
    pub fn save_tabs(&self) {
        let entry = |t: &Tab| serde_json::json!({ "sessionID": t.id, "host": t.host.id.clone().unwrap_or_default() });
        let all: Vec<Value> = self.tabs.iter().map(entry).collect();
        let mut keys: Vec<crate::api::HostKey> = Vec::new();
        for t in &self.tabs {
            let k = t.host.key();
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        let focused = self.host.key();
        if !keys.contains(&focused) {
            keys.push(focused);
        }
        let mut slices: HashMap<crate::api::HostKey, Vec<Value>> = HashMap::new();
        for t in &self.tabs {
            slices.entry(t.host.key()).or_default().push(entry(t));
        }
        let global = self.config.tabs_scope() == "global";
        self.keyed.update(&self.tabs_key(), move |v| {
            if !v.is_object() {
                *v = serde_json::json!({});
            }
            if global {
                v["global"] = serde_json::json!({ "tabs": all });
                return;
            }
            if !v.get("hosts").is_some_and(|h| h.is_object()) {
                v["hosts"] = serde_json::json!({});
            }
            for key in keys {
                let slot = Self::tabs_slot(&key);
                let tabs = slices.get(&key).cloned().unwrap_or_default();
                v["hosts"][slot] = serde_json::json!({ "tabs": tabs });
            }
        });
    }

    /// Is `id` open as a tab **on the focused machine**? Tabs are keyed by machine, so a session id
    /// that exists on a peer is not "open" here unless this machine's tab of it is.
    pub fn has_tab(&self, id: &str) -> bool {
        let key = self.host.key();
        self.tabs.iter().any(|t| t.id == id && t.host.key() == key)
    }

    /// The tab of `id` on the focused machine, if any.
    pub fn tab_of(&self, id: &str) -> Option<&Tab> {
        let key = self.host.key();
        self.tabs.iter().find(|t| t.id == id && t.host.key() == key)
    }

    /// Replace the focused machine's tabs with `ids`, leaving every other machine's tabs in place
    /// (and in order). The list is fleet-wide now, so "set the tabs" can only ever mean "set this
    /// machine's slice": a caller on `work` must not erase what is open on `buildbox`.
    pub fn set_tabs(&mut self, ids: &[&str]) {
        let host = self.host.clone();
        let key = host.key();
        // Replace in place: the first tab of this machine keeps its position, the rest go after it.
        let at = self.tabs.iter().position(|t| t.host.key() == key);
        self.tabs.retain(|t| t.host.key() != key);
        let at = at.unwrap_or(self.tabs.len()).min(self.tabs.len());
        for (n, id) in ids.iter().enumerate() {
            self.tabs.insert(at + n, Tab::new(host.clone(), *id));
        }
    }

    /// The session ids of every open tab, in list order, whichever machine each lives on.
    pub fn tab_ids(&self) -> Vec<String> {
        self.tabs.iter().map(|t| t.id.clone()).collect()
    }

    /// The session ids of the open tabs on the focused machine — the filtered view of
    /// [`App::tab_ids`] for callers that mean "open here" rather than "open at all".
    pub fn focused_tab_ids(&self) -> Vec<String> {
        let key = self.host.key();
        self.tabs.iter().filter(|t| t.host.key() == key).map(|t| t.id.clone()).collect()
    }

    /// The address of one session's view state on the focused machine.
    pub fn view_key(&self, id: &str) -> ViewKey {
        (self.host.key(), id.to_string())
    }

    /// The focused machine's view state for `id`. (`App::view` is the *mutable* one that creates an
    /// entry; this is the read that never does.)
    pub fn view_of(&self, id: &str) -> Option<&SessionView> {
        self.views.get(&self.view_key(id))
    }

    /// The focused machine's view state for `id`, created empty if this is the first touch.
    pub fn view_mut_of(&mut self, id: &str) -> &mut SessionView {
        let k = self.view_key(id);
        self.views.entry(k).or_default()
    }

    /// The focused machine's unsent prompt for `id`.
    pub fn draft(&self, id: &str) -> Option<&crate::state::PromptInfo> {
        self.drafts.get(&self.view_key(id))
    }

    /// Take the focused machine's unsent prompt for `id` out of the map.
    pub fn take_draft(&mut self, id: &str) -> Option<crate::state::PromptInfo> {
        self.drafts.remove(&self.view_key(id))
    }

    /// Put an unsent prompt back for `id` on the focused machine.
    pub fn put_draft(&mut self, id: &str, info: crate::state::PromptInfo) {
        let k = self.view_key(id);
        self.drafts.insert(k, info);
    }

    /// The focused machine's scroll state, by session id. Every read and write of [`App::views`] goes
    /// through this or [`App::view_key`], so a stored entry is always the pair it is addressed by.
    pub fn focused_views(&self) -> HashMap<String, &SessionView> {
        let key = self.host.key();
        self.views.iter().filter(|((h, _), _)| *h == key).map(|((_, id), v)| (id.clone(), v)).collect()
    }

    /// The focused machine's unsent prompts, by session id.
    pub fn focused_drafts(&self) -> HashMap<String, crate::state::PromptInfo> {
        let key = self.host.key();
        self.drafts.iter().filter(|((h, _), _)| *h == key).map(|((_, id), d)| (id.clone(), d.clone())).collect()
    }

    pub fn open_tab(&mut self, id: &str) {
        if !self.config.tabs_enabled() {
            return;
        }
        let root = self.store.root(id);
        if !self.has_tab(&root) {
            let tab = Tab::new(self.host.clone(), root);
            self.tabs.push(tab);
            self.save_tabs();
        }
    }

    pub fn close_tab(&mut self, id: &str) {
        let host = self.host.clone();
        self.close_tab_on(&host, id);
    }

    /// Close `id`'s tab on `host`, which may be another machine's while a different one is focused.
    ///
    /// The tab list is fleet-wide, so a close names the machine it means. If the closed tab was the
    /// one in front, the fallback is the neighbouring tab **on any machine** (the list is one list),
    /// and Home when there is none left.
    pub fn close_tab_on(&mut self, host: &crate::api::Host, id: &str) {
        let key = host.key();
        let Some(pos) = self.tabs.iter().position(|t| t.id == id && t.host.key() == key) else { return };
        let removed = self.tabs.remove(pos);
        self.prompt_pulses.remove(&self.fx_key(&removed.host, &removed.id));
        self.closed_tabs.push(removed);
        // The chat this machine had in front is gone: do not remember it for the next focus.
        if self.fleet.last_open.get(&key).is_some_and(|open| open == id) {
            self.fleet.last_open.remove(&key);
        }
        self.save_tabs();
        // The route may name any machine: compare the host too, and read the root id from that
        // machine's own store (a child session's tab holds its root).
        let route_root = match &self.route {
            Route::Session(h, rid) if h.key() == key => self.store_for(host).map(|s| s.root(rid)).or_else(|| Some(rid.clone())),
            _ => None,
        };
        if route_root.as_deref() == Some(id) {
            let next = self.tabs.get(pos).or_else(|| pos.checked_sub(1).and_then(|p| self.tabs.get(p))).cloned();
            match next {
                Some(n) => self.navigate(Route::Session(n.host, n.id)),
                None => self.navigate(Route::Home),
            }
        }
    }

    // ---- data sync ---------------------------------------------------------

    pub fn run_effects(&mut self, fx: Vec<Effect>) {
        for e in fx {
            match e {
                Effect::SessionSync(id) => self.fetch_session(&id),
                Effect::MessagesSync(id) => self.fetch_messages(&id),
                Effect::PendingSync(id) => self.fetch_pending(&id),
                Effect::ActiveSync => {
                    let c = self.client.clone();
                    self.spawn(async move { c.session_active().await }, |app, r| {
                        if let Ok(v) = r {
                            app.store.apply_active(&v);
                            // Sessions created before this connection (while disconnected, or before the client
                            // started) never delivered `session.created`; without their info a running child never
                            // joins its root's family.
                            let missing: Vec<String> =
                                app.store.active.iter().filter(|(id, running)| **running && app.store.session(id).is_none()).map(|(id, _)| id.clone()).collect();
                            for id in missing {
                                app.fetch_session(&id);
                            }
                            // Running/finished churn can put a chat on or off the rail.
                            app.sync_fleet_selection_unfocused();
                            app.dirty = true;
                        }
                    });
                }
                Effect::LocationSync => self.sync_location(),
                Effect::Catalog(dir, cat) => self.fetch_catalog(&dir, cat),
                Effect::MessageGet(sid, mid) => {
                    let c = self.client.clone();
                    self.spawn(async move { c.message_get_refs(&sid, &mid).await.map(|v| (sid, v)) }, |app, r| {
                        if let Ok((sid, v)) = r
                            && let Some(m) = Message::from_value(v)
                        {
                            let list = app.store.messages.entry(sid).or_default();
                            match list.iter().position(|x| x.id == m.id) {
                                Some(i) => list[i] = m,
                                None => list.push(m),
                            }
                            app.dirty = true;
                        }
                    });
                }
            }
        }
    }

    /// `evictMissing`: a `SessionNotFound` answer marks the session deleted. `true` when it did.
    fn evict_missing(&mut self, e: &anyhow::Error) -> bool {
        let Some(id) = crate::api::session_not_found(e) else { return false };
        self.store.mark_deleted(&id);
        self.dirty = true;
        true
    }

    pub fn fetch_session(&mut self, id: &str) {
        let c = self.client.clone();
        let id = id.to_string();
        let started = self.store.deletion_epoch;
        self.spawn(async move { c.session_get(&id).await }, move |app, r| {
            let info = match r {
                Ok(info) => info,
                Err(e) => {
                    app.evict_missing(&e);
                    return;
                }
            };
            // A session deleted while this was in flight stays deleted.
            if !app.store.deleted_since(&info.id, started) {
                app.store.outbox.remove(&info.id);
                app.store.remember(info);
                if app.session_id().is_some() {
                    app.epilogue_update();
                }
                // `SessionSync` refreshes a row's time and status, which can reorder or drop it.
                app.sync_fleet_selection_unfocused();
                app.dirty = true;
            }
        });
    }

    pub fn fetch_messages(&mut self, id: &str) {
        let c = self.client.clone();
        let sid = id.to_string();
        let started = self.store.deletion_epoch;
        self.spawn(async move { c.messages_refs(&sid, 100, None).await.map(|p| (sid, p)) }, move |app, r| {
            let r = r.inspect_err(|e| {
                app.evict_missing(e);
            });
            if let Ok((sid, page)) = r
                && !app.store.deleted_since(&sid, started)
            {
                let msgs: Vec<Message> = page.data.into_iter().filter_map(Message::from_value).collect();
                app.store.apply_messages(&sid, msgs, page.cursor.next);
                app.dirty = true;
            }
        });
    }

    pub fn fetch_older(&mut self, id: &str) {
        let Some(Some(cursor)) = self.store.message_cursor.get(id).cloned() else { return };
        let c = self.client.clone();
        let sid = id.to_string();
        self.store.message_cursor.insert(sid.clone(), None);
        self.spawn(async move { c.messages_refs(&sid, 100, Some(&cursor)).await.map(|p| (sid, p)) }, |app, r| {
            if let Ok((sid, page)) = r {
                let msgs: Vec<Message> = page.data.into_iter().filter_map(Message::from_value).collect();
                app.store.prepend_messages(&sid, msgs, page.cursor.next);
                app.dirty = true;
            }
        });
    }

    pub fn fetch_pending(&mut self, id: &str) {
        let c = self.client.clone();
        let sid = id.to_string();
        let started = self.store.deletion_epoch;
        self.spawn(async move { c.inbox_refs(&sid).await.map(|p| (sid, p)) }, move |app, r| {
            let r = r.inspect_err(|e| {
                app.evict_missing(e);
            });
            if let Ok((sid, items)) = r
                && !app.store.deleted_since(&sid, started)
            {
                app.store.apply_pending(&sid, items);
                // A new approval/question puts a chat on the rail; follow it only when unfocused.
                app.sync_fleet_selection_unfocused();
                app.dirty = true;
            }
        });
    }

    /// Load everything a session view needs.
    pub fn sync_session(&mut self, id: &str) {
        if id == "dummy" {
            return;
        }
        if !self.store.loaded.contains(&format!("session:{id}")) {
            self.fetch_session(id);
        }
        if !self.store.loaded.contains(&format!("session.message:{id}")) {
            self.store.loaded.insert(format!("session.message:{id}"));
            self.fetch_messages(id);
        }
        if !self.store.loaded.contains(&format!("session.pending:{id}")) {
            self.store.loaded.insert(format!("session.pending:{id}"));
            self.fetch_pending(id);
        }
        // Children (family): every direct subagent, paged 200 at a time, so a root's family cost
        // counts all of them. Then permissions/forms.
        let started = self.store.deletion_epoch;
        let c = self.client.clone();
        let sid = id.to_string();
        self.spawn(
            async move {
                let mut all = Vec::new();
                let mut page = c.session_list(&[("parentID", sid.clone()), ("order", "desc".into()), ("limit", "200".into())]).await?;
                loop {
                    let full = page.data.len() >= 200;
                    let next = page.cursor.next.clone();
                    all.extend(page.data);
                    match next.filter(|_| full) {
                        Some(cursor) => page = c.session_list(&[("cursor", cursor), ("limit", "200".into())]).await?,
                        None => break,
                    }
                }
                Ok(all)
            },
            move |app, r| {
                if let Ok(list) = r {
                    for s in list {
                        if !app.store.deleted_since(&s.id, started) {
                            app.store.remember(s);
                        }
                    }
                    app.dirty = true;
                }
            },
        );
        let c = self.client.clone();
        let sid = id.to_string();
        self.spawn(async move { c.session_permissions(&sid).await.map(|p| (sid, p)) }, move |app, r| {
            let r = r.inspect_err(|e| {
                app.evict_missing(e);
            });
            if let Ok((sid, list)) = r
                && !app.store.deleted_since(&sid, started)
            {
                let entry = app.store.permissions.entry(sid).or_default();
                for p in list {
                    if !entry.iter().any(|x| x.id == p.id) {
                        entry.push(p);
                    }
                }
                app.dirty = true;
            }
        });
        let c = self.client.clone();
        let sid = id.to_string();
        self.spawn(async move { c.session_forms(&sid).await.map(|p| (sid, p)) }, move |app, r| {
            let r = r.inspect_err(|e| {
                app.evict_missing(e);
            });
            if let Ok((sid, list)) = r
                && !app.store.deleted_since(&sid, started)
            {
                let entry = app.store.forms.entry(sid).or_default();
                for f in list {
                    if !entry.iter().any(|(x, _)| x.id == f.id) {
                        entry.push((f, None));
                    }
                }
                app.dirty = true;
            }
        });
    }

    pub fn sync_location(&mut self) {
        let dir = self.location_dir();
        self.sync_location_info(dir);
        let dir = self.location_dir();
        for cat in [Catalog::Agents, Catalog::Models, Catalog::Providers, Catalog::Commands, Catalog::Skills, Catalog::Mcp, Catalog::References, Catalog::Vcs, Catalog::Shells, Catalog::Integrations] {
            self.fetch_catalog(&dir, cat);
        }
        let c = self.client.clone();
        let d2 = dir.clone();
        self.spawn(async move { c.default_model(Some(&d2)).await }, |app, r| {
            if let Ok(Some(m)) = r {
                app.default_model = Some(ModelRef { provider_id: m.provider_id, id: m.id, variant: None });
                app.dirty = true;
            }
        });
        let c = self.client.clone();
        let d2 = dir.clone();
        self.spawn(async move { c.forms(Some(&d2)).await }, |app, r| {
            if let Ok(list) = r {
                for f in list {
                    let entry = app.store.forms.entry(f.session_id.clone()).or_default();
                    if !entry.iter().any(|(x, _)| x.id == f.id) {
                        entry.push((f, None));
                    }
                }
                app.dirty = true;
            }
        });
        let c = self.client.clone();
        self.spawn(async move { c.permissions(Some(&dir)).await }, |app, r| {
            if let Ok(list) = r {
                for p in list {
                    let entry = app.store.permissions.entry(p.session_id.clone()).or_default();
                    if !entry.iter().any(|x| x.id == p.id) {
                        entry.push(p);
                    }
                }
                app.dirty = true;
            }
        });
    }

    pub fn fetch_catalog(&mut self, dir: &str, cat: Catalog) {
        self.store.mark_requested(dir, cat);
        let c = self.client.clone();
        let d = dir.to_string();
        macro_rules! fetch {
            ($call:ident, $field:ident) => {{
                let d2 = d.clone();
                self.spawn(async move { c.$call(Some(&d2)).await }, move |app, r| {
                    if let Ok(v) = r {
                        app.store.location_mut(&d).$field = Some(v);
                        app.dirty = true;
                    }
                });
            }};
        }
        match cat {
            Catalog::Agents => fetch!(agents, agents),
            Catalog::Models => fetch!(models, models),
            Catalog::Providers => fetch!(providers, providers),
            Catalog::Commands => fetch!(commands, commands),
            Catalog::Skills => fetch!(skills, skills),
            Catalog::Mcp => fetch!(mcp, mcp),
            Catalog::References => fetch!(references, references),
            Catalog::Integrations => {
                let d2 = d.clone();
                self.spawn(async move { c.integrations(Some(&d2)).await }, move |app, r| {
                    if let Ok(v) = r {
                        app.store.location_mut(&d).integrations = Some(v);
                        app.integration_catalog_changed(&d);
                        app.dirty = true;
                    }
                });
            }
            Catalog::Vcs => fetch!(vcs, vcs),
            Catalog::Credentials => {
                self.spawn(async move { c.credentials().await }, move |app, r| {
                    // Credentials are global; cache the answer at every location so any `/usage` can read it.
                    if let Ok(v) = r {
                        for loc in app.store.locations.values_mut() {
                            loc.credentials = Some(v.clone());
                        }
                        app.store.location_mut(&d).credentials = Some(v);
                        app.refresh_usage_dialog();
                        app.dirty = true;
                    }
                });
            }
            Catalog::UsageLimits => {
                let d2 = d.clone();
                self.spawn(async move { c.usage_limits(Some(&d2)).await }, move |app, r| {
                    // A failed load keeps what was loaded before (`load` swallows errors).
                    if let Ok(v) = r {
                        app.store.location_mut(&d).usage_limits = Some(v);
                        app.usage_limits_changed();
                        app.dirty = true;
                    }
                });
            }
            Catalog::Shells => {
                let d2 = d.clone();
                self.spawn(async move { c.shell_list(Some(&d2)).await }, move |app, r| {
                    if let Ok(v) = r {
                        app.store.location_mut(&d).shells = v.into_iter().filter(|s| s.status == "running").collect();
                        app.dirty = true;
                    }
                });
            }
        }
    }

    // ---- event handling ----------------------------------------------------

    pub fn on_sse(&mut self, msg: SseMsg) {
        match msg {
            SseMsg::Status { status, switch, .. } => {
                // A deliberate environment switch reattaches the event stream to the endpoint the
                // user chose — the old socket is left behind, not lost. Keep the current connection
                // state so the reconnect modal never covers a remote chat that is opening.
                if switch {
                    self.switching_until = Some(Instant::now() + SWITCH_GRACE);
                    return;
                }
                // The reattach itself can take a beat over a relay/tunnel, and can even miss the
                // SSE handshake and retry: those timeouts are reported as ordinary `Reconnecting`
                // statuses. They belong to the switch we just started, not to a broken connection,
                // so hold the Connected state until the new environment actually answers. The
                // deadline bounds it: an environment that never comes up reports after it.
                if status == ConnStatus::Connected {
                    self.switching_until = None;
                } else if self.switching_until.is_some_and(|until| Instant::now() < until) {
                    return;
                } else {
                    self.switching_until = None;
                }
                if status != self.connection {
                    self.connection_since = Instant::now();
                }
                self.connection = status;
                if status == ConnStatus::Connected && !self.ever_connected {
                    self.ever_connected = true;
                }
                self.dirty = true;
            }
            SseMsg::Event { host, event } => self.on_event(host, *event),
        }
    }

    /// Apply one event from `host`.
    ///
    /// The event is for the machine that sent it, so it is applied to **that machine's store**. If
    /// it is not the focused one the store is updated in place in [`App::stores`] and the app's own
    /// state — the open transcript, the draft, the rail — is left exactly as it is: an event on a
    /// machine you are not looking at must not reach across into the one you are. Events for the
    /// focused host go through the ordinary path, which is the only path there was before.
    pub fn on_event(&mut self, host: crate::api::HostKey, ev: Event) {
        if host != self.host.key() {
            self.on_background_event(host, ev);
            return;
        }
        let was_connected = ev.kind == "server.connected";        let current_deleted = ev.kind == "session.deleted" && ev.session_id() == self.session_id();
        let deleted_title = if current_deleted { self.session().and_then(|s| s.title.clone()) } else { None };
        let fx = self.store.apply(&ev);
        // The factory timeline is live from tab open: append what we observe while it is mounted.
        self.factory_on_event(&ev);
        // SSE events create, rename and finish sessions — every one of which can reorder the
        // rail's rows under the cursor. Re-anchor it to the open chat while the rail is unfocused;
        // a focused rail keeps the cursor the user is moving with the arrow keys.
        self.sync_fleet_selection_unfocused();
        self.run_effects(fx);
        self.turn_event(&ev);
        self.dirty = true;
        if was_connected {
            self.on_connected();
        }
        let matches_dir = ev.location.as_ref().is_none_or(|l| l.directory == self.location_dir() || l.directory == self.opts.directory);
        match ev.kind.as_str() {
            "tui.toast.show" if matches_dir => {
                let d = &ev.data;
                let mut t = Toast::new(d.get("variant").and_then(|v| v.as_str()).unwrap_or("info"), d.get("message").and_then(|v| v.as_str()).unwrap_or(""));
                if let Some(title) = d.get("title").and_then(|v| v.as_str()) {
                    t.title = Some(title.into());
                }
                if let Some(dur) = d.get("duration").and_then(|v| v.as_u64()) {
                    t.duration = dur;
                }
                self.toast(t);
            }
            "tui.command.execute" if matches_dir => {
                if let Some(cmd) = ev.data.get("command").and_then(|v| v.as_str()) {
                    self.run_command(cmd, None);
                }
            }
            "tui.session.select" if matches_dir => {
                if let Some(id) = ev.data.get("sessionID").and_then(|v| v.as_str()) {
                    self.navigate(self.session_route(id.to_string()));
                }
            }
            "plugin.updated" => self.plugins_updated(),
            "tui.prompt.append" if matches_dir => {
                if let Some(text) = ev.data.get("text").and_then(|v| v.as_str()) {
                    self.editor.insert(text);
                    self.editor.buffer_end();
                }
            }
            "session.deleted" if current_deleted => {
                self.navigate(Route::Home);
                let msg = match deleted_title {
                    Some(t) => format!("Session \"{t}\" was deleted"),
                    None => "The current session was deleted".to_string(),
                };
                self.info(&msg);
            }
            "session.renamed" => {
                if ev.session_id() == self.session_id() {
                    self.epilogue_update();
                }
            }
            "permission.asked" => {
                if self.autoaccept {
                    let sid = ev.session_id().unwrap_or("").to_string();
                    let rid = ev.str("id").unwrap_or("").to_string();
                    let c = self.client.clone();
                    self.spawn(async move { c.permission_reply(&sid, &rid, "once", None).await }, |_, _| {});
                } else {
                    crate::attention::notify(self, "permission", "Permission needs input", ev.session_id(), None);
                }
            }
            "form.created" => {
                let title = ev.data.pointer("/form/title").and_then(|t| t.as_str()).map(|s| s.to_string());
                crate::attention::notify(self, "question", "Input needs response", ev.session_id(), title.as_deref());
            }
            "session.execution.succeeded" | "session.execution.interrupted" => {
                if ev.kind == "session.execution.succeeded"
                    && let Some(sid) = ev.session_id()
                {
                    let sid = sid.to_string();
                    self.usage_turn_ended(&sid);
                }
                let child = ev.session_id().and_then(|s| self.store.session(s)).is_some_and(|s| s.parent_id.is_some());
                // A running subagent's report wakes the session again, so it isn't done yet. Only direct
                // children count (`hasRunningChild`); subagent sounds stay as they were.
                if ev.kind == "session.execution.succeeded"
                    && !child
                    && let Some(sid) = ev.session_id()
                    && self.store.family_of(sid).iter().any(|c| {
                        c != sid && self.store.session(c).and_then(|s| s.parent_id.as_deref()) == Some(sid) && self.store.status(c) == "running"
                    })
                {
                    return;
                }
                crate::attention::notify(self, if child { "subagent_done" } else { "done" }, "Session done", ev.session_id(), None);
            }
            "session.execution.failed" => {
                let msg = ev.data.pointer("/error/message").and_then(|m| m.as_str()).unwrap_or("Session failed").to_string();
                // The free-limit and Go-limit notices in the transcript replace the toast and the notification.
                let free_limit = matches!(ev.data.pointer("/error/type").and_then(|t| t.as_str()), Some("provider.free-limit" | "provider.go-limit"));
                if !free_limit {
                    crate::attention::notify(self, "error", &msg, ev.session_id(), None);
                    if ev.session_id().and_then(|s| self.store.session(s)).is_none_or(|s| s.parent_id.is_none()) {
                        self.toast(Toast::new("error", msg).title("Session failed"));
                    }
                }
            }
            "session.step.failed" => self.free_limit_hit(&ev),
            goal::CHANGED => self.goal_event(&ev.data),
            "credential.switched" => {
                // The active credential moved to the front: an open account manager follows.
                let dirs: Vec<String> = self.store.locations.keys().cloned().collect();
                for dir in dirs {
                    self.integration_catalog_changed(&dir);
                }
            }
            // `promptPulses`: a prompt queued into a tabbed session in the background flashes its tab.
            "session.inbox.enqueued" if self.config.tabs_enabled() && ev.data.pointer("/item/type").and_then(|t| t.as_str()) == Some("user") => {
                if let Some(sid) = ev.session_id() {
                    let root = self.store.root(sid);
                    let current = self.session_id().map(|s| self.store.root(s));
                    if current.as_deref() != Some(root.as_str()) && self.has_tab(&root) {
                        // The pulse belongs to the tab, i.e. to its machine and id.
                        let key = self.fx_key(&self.host.clone(), &root);
                        *self.prompt_pulses.entry(key).or_default() += 1;
                    }
                }
            }
            // `persistent-pty.updated` (2.2.5): a rename from another client refreshes the terminal titles.
            "persistent-pty.added" | "persistent-pty.removed" | "persistent-pty.updated" => {
                if let Some(sid) = ev.session_id() {
                    let sid = sid.to_string();
                    if self.terminal_lists.contains_key(&sid) {
                        self.refresh_terminals(&sid);
                    }
                }
            }
            "mcp.status.changed" => {}
            _ => {}
        }
    }

    /// Apply an event for a machine that is not the focused one.
    ///
    /// Only the store moves. The event's effects — a re-read of a session, a sync of its messages —
    /// would be issued through [`App::client`], which is the *focused* machine's, so running them
    /// here would read the wrong server. The store still learns what the event said (a turn
    /// finished, a title changed, a session vanished), which is what the per-machine view needs to
    /// be correct when it is focused again; anything that needs a fetch waits for that focus, where
    /// `App::client` is finally the right machine. Nothing else here touches the app's own state:
    /// no toast, no navigation, no draft.
    fn on_background_event(&mut self, host: crate::api::HostKey, ev: Event) {
        let fx = match self.stores.get_mut(&host) {
            Some(store) => store.apply(&ev),
            // A machine with no store yet: its stream can start before anything has been opened on
            // it, and the first event is `server.connected`, which carries no state to keep.
            None => return,
        };
        self.run_background_effects(host, fx);
        self.dirty = true;
    }

    /// Apply a background machine's effects **through that machine's own client**.
    ///
    /// A store effect is a request to re-read something the event changed (`SessionSync`,
    /// `MessagesSync`, `PendingSync`, `MessageGet`). Every fetcher in this file reads through
    /// `App::client` and writes `App::store`, which belong to the *focused* machine — so running them
    /// here would fetch one server's session into another's store. Instead each is issued with a
    /// clone of the host's own client (already minted; it pins that server) and its answer lands in
    /// that host's store in [`App::stores`].
    ///
    /// The rest — `ActiveSync`, `LocationSync`, `Catalog` — describe the app's own surface (which
    /// sessions are running here, this machine's location and catalogs); they are not per-machine
    /// state and are left to the focused path. A host with no client cannot issue anything, so its
    /// effects are dropped: the store still learned what the event said, and the next focus re-reads.
    fn run_background_effects(&mut self, host: crate::api::HostKey, fx: Vec<Effect>) {
        let Some(c) = self.clients.get(&host).cloned() else { return };
        for e in fx {
            let host = host.clone();
            match e {
                Effect::SessionSync(id) => {
                    let c = c.clone();
                    self.spawn(async move { c.session_get(&id).await }, move |app, r| {
                        if let Ok(info) = r
                            && let Some(store) = app.stores.get_mut(&host)
                        {
                            store.remember(info);
                            app.dirty = true;
                        }
                    });
                }
                Effect::MessagesSync(id) => {
                    let c = c.clone();
                    self.spawn(async move { c.messages_refs(&id, 100, None).await.map(|p| (id, p)) }, move |app, r| {
                        if let Ok((id, page)) = r
                            && let Some(store) = app.stores.get_mut(&host)
                        {
                            let msgs: Vec<Message> = page.data.into_iter().filter_map(Message::from_value).collect();
                            store.apply_messages(&id, msgs, page.cursor.next);
                            app.dirty = true;
                        }
                    });
                }
                Effect::PendingSync(id) => {
                    let c = c.clone();
                    self.spawn(async move { c.inbox_refs(&id).await.map(|p| (id, p)) }, move |app, r| {
                        if let Ok((id, items)) = r
                            && let Some(store) = app.stores.get_mut(&host)
                        {
                            store.apply_pending(&id, items);
                            app.dirty = true;
                        }
                    });
                }
                Effect::MessageGet(sid, mid) => {
                    let c = c.clone();
                    self.spawn(async move { c.message_get_refs(&sid, &mid).await.map(|v| (sid, v)) }, move |app, r| {
                        if let Ok((sid, v)) = r
                            && let Some(m) = Message::from_value(v)
                            && let Some(store) = app.stores.get_mut(&host)
                        {
                            let list = store.messages.entry(sid).or_default();
                            match list.iter().position(|x| x.id == m.id) {
                                Some(i) => list[i] = m,
                                None => list.push(m),
                            }
                            app.dirty = true;
                        }
                    });
                }
                // Not per-machine: see the doc comment above.
                Effect::ActiveSync | Effect::LocationSync | Effect::Catalog(..) => {}
            }
        }
    }

    fn on_connected(&mut self) {
        self.sync_location();
        self.goal_reconnected();
        // The fleet is only worth a round trip when the rail can show it.
        if self.fleet_enabled() {
            self.fleet_refresh();
        }
        let c = self.client.clone();
        self.spawn(async move { c.info().await }, |app, r| {
            app.terminals_available = match r {
                Ok(info) => info.pointer("/capabilities/persistentPty") != Some(&Value::Bool(false)),
                Err(_) => false,
            };
            if app.terminals_available {
                if let Some(sid) = app.session_id().map(|s| s.to_string()) {
                    app.refresh_terminals(&sid);
                }
            }
        });
        if let Some(id) = self.session_id().map(|s| s.to_string()) {
            self.store.loaded.retain(|k| !k.ends_with(&id));
            self.sync_session(&id);
        }
        // Initial session list for the session list dialog and tabs.
        let c = self.client.clone();
        let dir = self.opts.directory.clone();
        self.spawn(
            async move { c.session_list(&[("limit", "50".into()), ("order", "desc".into()), ("parentID", "null".into()), ("directory", dir)]).await },
            |app, r| {
                if let Ok(page) = r {
                    for s in page.data {
                        if !app.store.sessions.contains_key(&s.id) {
                            app.store.remember(s);
                        }
                    }
                    // The session list is the rail's source: new rows can sort above the open chat.
                    app.sync_fleet_selection_unfocused();
                    app.dirty = true;
                }
            },
        );
        // Only this machine's tabs: a tab of another machine's session is not in this store, and
        // fetching it here would ask the focused server for an id that belongs to a peer.
        for t in self.tabs.iter().filter(|t| t.host.key() == self.host.key()).map(|t| t.id.clone()).collect::<Vec<_>>() {
            if !self.store.sessions.contains_key(&t) {
                self.fetch_session(&t);
            }
        }
        self.post_mount();
    }

    /// `--continue` / `--session --fork` post-mount navigation (once).
    fn post_mount(&mut self) {
        if self.prompt_sent {
            return;
        }
        self.prompt_sent = true;
        // Release highlights once after an update (none are embedded; the version is recorded).
        if self.claim_highlights() {
            self.dirty = true;
        }
        if let Some(m) = &self.opts.model
            && !m.contains('/')
        {
            let m = m.clone();
            self.toast(Toast::new("warning", format!("Invalid model format: {m}")).duration(3000));
        }
        if self.opts.continue_last {
            let c = self.client.clone();
            let dir = self.opts.directory.clone();
            let fork = self.opts.fork;
            self.spawn(
                async move {
                    let page = c.session_list(&[("limit", "1".into()), ("order", "desc".into()), ("parentID", "null".into()), ("archived", "false".into()), ("directory", dir)]).await?;
                    let Some(first) = page.data.into_iter().next() else { return Ok(None) };
                    if fork {
                        return Ok(Some(c.session_fork(&first.id, None).await?));
                    }
                    Ok(Some(first))
                },
                |app, r| match r {
                    Ok(Some(s)) => {
                        let id = s.id.clone();
                        app.store.remember(s);
                        app.navigate(app.session_route(id));
                    }
                    Ok(None) => {}
                    Err(e) => app.toast_error(&e),
                },
            );
        } else if let (Some(id), true) = (self.opts.session.clone(), self.opts.fork) {
            let c = self.client.clone();
            self.call(async move { c.session_fork(&id, None).await }, |app, s| {
                let id = s.id.clone();
                app.store.remember(s);
                app.navigate(app.session_route(id));
            });
        }
    }

    /// Periodic work: toasts, leader timeout, interrupt reset, shell polling.
    pub fn tick(&mut self) {
        self.frame += 1;
        self.watch_config();
        self.usage_tick();
        self.goal_tick();
        if let Some(t) = &self.toast
            && let Some(shown) = t.shown
            && shown.elapsed() >= Duration::from_millis(t.duration)
        {
            self.toast = None;
            if !self.toast_queue.is_empty() {
                let next = self.toast_queue.remove(0);
                self.toast(next);
            }
            self.dirty = true;
        }
        if let Some(d) = self.pending_deadline
            && Instant::now() >= d
        {
            self.pending_keys.clear();
            self.pending_deadline = None;
            self.terminal_leader_pending = false;
            self.dirty = true;
        }
        if let Some(at) = self.interrupt_at
            && at.elapsed() >= Duration::from_millis(5000)
        {
            self.interrupt = 0;
            self.interrupt_at = None;
            self.dirty = true;
        }
        self.turn_tick();
        self.fleet_tick();
        self.rail_age_tick();
        self.poll_voice();
        self.poll_voice_settings();
        if self.theme_needs_reload() {
            self.reload_theme();
        }
    }

    fn theme_needs_reload(&self) -> bool {
        false
    }

    pub fn reload_theme(&mut self) {
        self.style_epoch += 1;
        self.syntax = SyntaxStyle::from_theme(&self.themes.current);
        self.thinking_syntax = SyntaxStyle::muted(&self.themes.current);
        let errors = std::mem::take(&mut self.themes.errors);
        for (name, msg) in errors {
            self.toast(Toast::new("error", msg).title(format!("Failed to load theme: {name}")));
        }
        self.dirty = true;
    }

    pub fn set_theme(&mut self, name: &str, persist: bool) -> bool {
        if !self.themes.set(name) {
            return false;
        }
        if persist {
            self.config.set("theme.name", Some(Value::String(name.into())));
        }
        self.reload_theme();
        true
    }

    /// Whether any animation needs periodic redraws.
    pub fn animating(&self) -> bool {
        self.running() || self.toast.is_some() || self.pending_deadline.is_some() || self.connection != ConnStatus::Connected
            // A dictation in progress redraws the level meter as events arrive.
            || self.voice.phase != voice::Phase::Idle
            // A model check, download or removal keeps its dialog's spinner moving.
            || self.voice.settings.busy()
            || self.migration.is_some()
            || self.store.active.values().any(|v| *v)
            || !self.busy.is_empty()
            || self.transcript_pending()
            || self.tab_fx_animating()
            || self.view_retry.0.is_some()
            || self.dialogs.last().is_some_and(|d| match &d.body {
                crate::ui::dialog::Body::GoUpsell(g) => crate::ui::go_upsell::animating(g, ratatui::layout::Rect::new(0, 0, self.size.0, self.size.1)),
                _ => false,
            })
    }

    pub fn spinner_frame(&self) -> &'static str {
        let i = (self.start.elapsed().as_millis() / 80) as usize % 10;
        crate::ui::text::SPINNER_FRAMES[i]
    }

    pub fn now(&self) -> i64 {
        self.clock.unwrap_or_else(now_ms)
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod dialog_tests;
#[cfg(test)]
mod panel_tests;
#[cfg(test)]
mod free_limit_tests;
#[cfg(test)]
mod integration_tests;
#[cfg(test)]
mod data_tests;
#[cfg(test)]
mod location_tests;
#[cfg(test)]
mod session_list_tests;
#[cfg(test)]
mod no_session_tests;
#[cfg(test)]
mod todo_tests;
#[cfg(test)]
mod update_tests;
#[cfg(test)]
mod fuzz_tests;
#[cfg(test)]
mod usage_tests;
#[cfg(test)]
mod catchup225_tests;
#[cfg(test)]
mod catchup227_tests;
#[cfg(test)]
mod catchup230_tests;
#[cfg(test)]
mod catchup231_tests;
#[cfg(test)]
mod perf;
#[cfg(test)]
mod media_tests;
#[cfg(test)]
mod fleet_tests;
#[cfg(test)]
mod host_tests;
#[cfg(test)]
mod import_tests;
#[cfg(test)]
mod prefix_tests;
#[cfg(test)]
mod remote_notify_tests;
#[cfg(test)]
mod health_tests;
#[cfg(test)]
mod turn_tests;
#[cfg(test)]
mod local_models_tests;
#[cfg(test)]
mod factory_tests;
