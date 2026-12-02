# Factory Floor board — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use `subagent-driven-development` (the repo rule
> "orchestrate, never work in the main session") to implement this plan task-by-task. Steps use
> checkbox (`- [ ]`) syntax for tracking.

**Goal:** replace the Factory Floor's flat `Agents` block with a board: the task's Lead card, its
subagent tree, and a live mini window (tool, target, 1–2 preview lines, meta) under each child.

**Architecture:** all data already lives in the TUI's SSE-driven store. The model gains a separate
`Task.lead`, richer `Agent` facts extracted from `ToolPart.state.input`, and per-event re-enrichment;
the view gains text-drawn cards (box-drawing characters in `SLine`) with no new route, `Block`
layout, endpoint, poll or wire field.

**Tech Stack:** Rust, `ratatui` buffer drawing through the existing `SLine`/`Seg` model, `serde_json`
values from `Content::Tool`, chrono via `util::locale`, `cargo test`.

**Spec:** `plan/factory-board/README.md` (the design and its mockup). Executors read both files.

## Global Constraints

- The board is **read-only**: no writes, no requests, no filesystem reads beyond `.rally/team.md` as
  it is today.
- **No** new route, endpoint, wire field, server/backend change, poll or timer. The SSE stream is the
  clock. (`AGENTS.md`, "rally owns its data" and "the product shape".)
- **Remote rows are untouched**: `MACHINES` and every remote task stay read-only, not expandable, no
  board.
- The **Lead is `Task.lead`, never an entry in `Task.agents`**. `selected_child`, `o`, `m`, `x` keep
  their exact F3 meaning; `w` stays task-wide.
- Every rendered string passes through `clean()`; tool **output** (`ToolState.content`) is never read.
- Only the existing keys are used (`←→`/`h l`, `o`, `m`, `x`, `w`, `↑↓`, `enter`, `tab`, `r`,
  `escape`).
- Tests: `TMPDIR=/var/tmp/rally-tmp cargo test ...`. Never set `CARGO_TARGET_DIR`.
- Work in `wt/factory-board` on `feat/factory-board`. **Do not commit, push or open a PR** — the repo
  rule defers commits until the human has validated the release binary. Skip every "commit" step in
  the superpowers conventions; the orchestrator commits after validation and records this deviation.

## Review Focus

These are the inputs the spec implies but does not turn into a test, most likely to bite first:

1. **Wide glyphs** (CJK, emoji) in a name, target or preview must not push a card's right border
   past the screen width. Tested in Task 4.
2. A **streaming tool whose `input` is still a raw JSON string** must not parse as an object, invent
   a target, or panic. Tested in Tasks 1 and 4.
3. A tool input with a **non-string `filePath`/`path`/`command`** must be ignored, not stringified
   into a bogus target. Tested in Task 1.
4. A **secret-shaped string** in a target, preview or activity must render `<redacted>`, never the
   marker. Tested in Tasks 1 and 3.
5. A **child vanishing** between refresh and render, or a task with **no Lead session** in the
   store, must not leave `selected_child` past the list or print an empty box. Tested in Tasks 2
   and 4.

---

### Task 1: Tool facts and session-derived agent cards

**Files:**
- Modify: `crates/rally-tui/src/app/factory.rs` (`Agent` at 86-99, preview helpers at 260-272,
  `enrich_agents` at 765-822, `map_wire` at 677-763)
- Test: `crates/rally-tui/src/app/factory_tests.rs` (helpers at 64-82, test at 474-499, literal at
  222-248)

**Interfaces:**
- Consumes: `ToolPart`, `ToolState`, `ToolState.input: Value`, `ToolTime.created`
  (`api/types.rs:248-312`); `SessionInfo::display_label()` (`api/types.rs:149-156`); `clean()`,
  `MISSING`, `busy()` in `factory.rs`; `locale::truncate_width`.
- Produces (Task 4 reads all of these):
  ```rust
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub enum Preview {
      Added(String),   // view prints "+ "
      Removed(String), // view prints "- "
      Hunk(String),    // view prints as-is, e.g. "@@ -12,6 +12,9 @@"
      Context(String), // view prints "  "
  }

  #[derive(Clone, Debug, PartialEq, Eq)]
  pub struct Agent {
      pub name: String,
      pub session_id: String,
      pub agent: String,
      pub model: String,
      pub status: &'static str,   // "running" | "idle"
      pub tool: String,           // tool name, MISSING when none
      pub tool_state: String,     // streaming | running | completed | error, MISSING when none
      pub target: String,         // file / command / pattern / url, MISSING when unknown
      pub preview: Vec<Preview>,  // at most two lines
      pub activity: String,       // last prose, MISSING when none
      pub last_seen: i64,         // epoch ms of the latest message or tool part; 0 when none
      pub tool_started: i64,      // epoch ms of the latest tool part's `time.created`; 0 when none
  }

  pub const PREVIEW_LINES: usize = 2;
  pub const PREVIEW_WIDTH: usize = 160;

  pub fn tool_facts(tool: &ToolPart) -> (String, Vec<Preview>);
  pub fn agent_from_session(s: &SessionInfo, active: &HashMap<String, bool>, now: i64) -> Agent;
  pub fn enrich_agent(agent: &mut Agent, store: &crate::store::Store); // gains `now` in Task 3
  ```
- `step` is deleted. `map_wire` calls `agent_from_session` instead of building an `Agent` inline;
  `name` falls back to `SessionInfo::display_label()`, not `s.agent`. `metadata.agentName` still wins.

- [ ] **Step 1: Write the failing tool-facts tests**

Add a `tool_part(...)` helper and make the existing `tool(...)` wrap it:

```rust
fn tool_part(name: &str, status: &str, created: i64, input: Value) -> ToolPart {
    ToolPart { id: format!("t-{name}"), name: name.into(), executed: None,
        state: ToolState { status: status.into(), input, ..Default::default() },
        time: ToolTime { created, ..Default::default() } }
}
fn tool(name: &str, status: &str, created: i64, input: Value) -> Content {
    Content::Tool(tool_part(name, status, created, input))
}
```

```rust
#[test]
fn tool_facts_reads_the_target_and_preview_for_each_tool_shape() {
    let write = tool_part("write", "running", 1, json!({"filePath":"src/a.rs","content":"line one\nline two\nline three"}));
    assert_eq!(tool_facts(&write), ("src/a.rs".into(), vec![
        Preview::Added("line one".into()), Preview::Added("line two".into())]));

    let edit = tool_part("edit", "running", 1, json!({"filePath":"src/b.rs","oldString":"old","newString":"new"}));
    assert_eq!(tool_facts(&edit), ("src/b.rs".into(), vec![
        Preview::Removed("old".into()), Preview::Added("new".into())]));

    let bash = tool_part("bash", "running", 1, json!({"command":"cargo test -p x","description":"Run tests"}));
    assert_eq!(tool_facts(&bash), ("cargo test -p x".into(), vec![]));

    let grep = tool_part("grep", "running", 1, json!({"pattern":"foo\\(","include":"*.rs"}));
    assert_eq!(tool_facts(&grep), ("foo\\(".into(), vec![]));

    let patch = tool_part("patch", "running", 1, json!({"patchText":"*** Begin Patch\n*** Update File: src/a.rs\n@@ -1 +1 @@\n-old\n+new\n*** End Patch"}));
    assert_eq!(tool_facts(&patch), ("src/a.rs".into(), vec![
        Preview::Hunk("@@ -1 +1 @@".into()), Preview::Removed("-old".into())]));
}

#[test]
fn tool_facts_ignores_a_streaming_string_input_and_a_non_string_target() {
    let streaming = tool_part("write", "streaming", 1, json!("{\"filePath\":\"src/a.rs\""));
    assert_eq!(tool_facts(&streaming), (MISSING.into(), vec![]));

    let weird = tool_part("write", "running", 1, json!({"filePath": 42}));
    assert_eq!(tool_facts(&weird), (MISSING.into(), vec![]));
}

#[test]
fn agent_from_session_names_the_session_and_keeps_an_explicit_agent_name() {
    let mut s = child("c1", "/w/t");
    s.title = Some("ratelimit".into());
    assert_eq!(agent_from_session(&s, &HashMap::new(), 10_000).name, "ratelimit");
    s.metadata = Some(json!({"agentName": "Named"}));
    assert_eq!(agent_from_session(&s, &HashMap::new(), 10_000).name, "Named");
    let unnamed = child("c2", "/w/t");
    assert_eq!(agent_from_session(&unnamed, &HashMap::new(), 10_000).name, "Child session");
}

#[test]
fn tool_facts_caps_preview_lines_and_redacts_markers() {
    let long = "x".repeat(200);
    let t = tool_part("write", "running", 1, json!({"filePath":"a","content": format!("{long}\napi_key: abc")}));
    assert_eq!(tool_facts(&t).1, vec![
        Preview::Added("x".repeat(159) + "…"),
        Preview::Added("<redacted>".into()),
    ]);
}
```

The test compares `Preview` values directly — no accessor is added to the model for tests.

- [ ] **Step 2: Run them to see them fail**

Run: `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast tool_facts`
Expected: FAIL — `Preview` and `tool_facts` are not defined.

- [ ] **Step 3: Implement `Preview`, the new `Agent`, `tool_facts` and `agent_from_session`**

`tool_facts` rules, in this order:
- If `tool.state.input` is not an object → `(MISSING.into(), vec![])`.
- Target: first key present with a string value in the order `filePath`, `command`, `pattern`,
  `path`, `url`, `description`; for `patchText`, the first `*** (Add|Update|Delete) File: <path>`
  header; otherwise the first string value in the object **except** `content`, `oldString`,
  `newString` and `patchText`. Then `clean(&truncate_width(value, PREVIEW_WIDTH))`; no value →
  `MISSING`.
- Preview:
  - `content` (write) → its lines, first `PREVIEW_LINES` non-empty, each `Preview::Added`.
  - `oldString` + `newString` (edit) → `Removed(first old line)`, `Added(first new line)` (skip an
    empty side).
  - `patchText` → skip `*** ` header lines, classify the first `PREVIEW_LINES` remaining lines:
    starts `@@` → `Hunk` as-is; starts `+` → `Added` stripped; starts `-` → `Removed` stripped;
    else `Context` as-is.
  - Anything else → empty.
  - Every preview string passes `clean()` and `truncate_width(PREVIEW_WIDTH)`.

`agent_from_session`: name = `metadata.agentName` (non-empty) else `s.display_label()`; agent/model
as today (`MISSING` fallbacks); status from `active` or `busy(s, now)`; tool/state/target/activity
`MISSING`; preview empty; both timestamps 0.

`enrich_agent(agent, store)` (`pub`; `enrich_agents` loops over `task.agents` for now):
- Latest `Content::Tool` part (scan messages and parts in reverse) → `tool = t.name`,
  `tool_state = t.state.status`, `(target, preview) = tool_facts(t)`,
  `tool_started = t.time.created`, and `last_seen` = max of message `time.created` and tool
  `time.created`.
- `activity` keeps today's rule: latest non-empty `Content::Text` (via `preview`), else the
  `idle`/`user`/`synthetic`/`model-switched` fallbacks; a still-running tool is `tool <name>`.
- Empty history → `tool`/`tool_state`/`target`/`activity` `MISSING`, `preview` empty, timestamps 0.
- Do **not** set `status` here yet (Task 3).

Update `map_wire` to `agents.push(agent_from_session(s, active, now))`.

- [ ] **Step 4: Update the tests that referenced `step`**

`agent_cards_show_observed_step_tool_and_activity_or_missing` → rename
`agent_cards_show_observed_tool_target_and_activity_or_missing`; drop every `.step` assertion; the
empty agent asserts `tool == MISSING`, `tool_state == MISSING`, `target == MISSING`, `preview.is_empty()`;
after the grep message assert `tool == "grep"`, `tool_state == "running"`, `target == "x"`,
`activity == "tool grep"`. The `Agent { ... }` literal in `expired_claims_are_hidden_and_live_ones_are_shown`
gains the new fields (all empty, status `"running"`).

- [ ] **Step 5: Run the tests**

Run: `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast factory_tests`
Expected: PASS, including the three new `tool_facts` tests.

---

### Task 2: The Lead, whole-team counts and the plan objective

**Files:**
- Modify: `crates/rally-tui/src/app/factory.rs` (`Task` at 101-132, `TeamPlan` at 282-309,
  `Action` at 185-204, `from_wire` at 659-674, `refresh_factory_detail` at 461-473)
- Test: `crates/rally-tui/src/app/factory_tests.rs`
- Test: `crates/rally-tui/src/app/fleet_tests.rs` (the `Task { .. }` literal at 2760)

**Interfaces:**
- Consumes: `Agent`, `agent_from_session` (Task 1).
- Produces (Tasks 3 and 4 read these):
  ```rust
  pub struct Task {
      // ...existing fields unchanged...
      pub lead: Option<Agent>,
      pub agents: Vec<Agent>, // children only
  }

  impl Task {
      pub fn agent_mut(&mut self, session_id: &str) -> Option<&mut Agent>;
      pub fn running(&self) -> usize; // Lead + children
      pub fn idle(&self) -> usize;    // Lead + children
  }

  impl TeamPlan {
      /// The value of a `- Objective:` line, trimmed; `None` when absent or empty.
      pub fn objective(&self) -> Option<String>;
  }

  impl Action {
      pub fn short_label(self) -> &'static str; // open | worktree | message | interrupt
  }
  ```
- `map_wire` sets `lead: None`; `from_wire` fills it from `store.sessions[&task.root]` before
  `enrich_agents`, and `enrich_agents` enriches the Lead too.
- `refresh_factory_detail` writes `TeamPlan::objective()` into an empty `task.objective`, then
  clamps `selected_child` to `children.len().saturating_sub(1)`.
- `rows()` is unchanged; its counts change only because `Task::running/idle` now include the Lead.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn from_wire_adds_the_task_root_as_the_lead_and_counts_it() {
    let mut a = app_with_tasks(1);
    a.store.sessions.get_mut("root").unwrap().title = Some("rate limiting".into());
    a.store.active.insert("root".into(), true);
    let wire = FactorySnapshot { tasks: vec![wire_task("task-0", "/work/proj/wt/task-0")], claims: vec![] };
    install(&mut a, &wire);
    let task = &a.factory.snapshot.tasks[0];
    let lead = task.lead.as_ref().expect("the root session is the Lead");
    assert_eq!(lead.session_id, "root");
    assert_eq!(lead.name, "rate limiting");
    assert_eq!(task.agents.len(), 1, "the Lead is not in agents");
    assert_eq!(task.running(), 1);
    assert_eq!(task.idle(), 1);
    assert_eq!(rows(&a.factory.snapshot, 10_000)[0].agents, "1 running · 1 idle");
}

#[test]
fn a_task_whose_root_is_not_in_the_store_has_no_lead() {
    let a = app(); // no root session remembered
    let wire = FactorySnapshot { tasks: vec![wire_task("t", "/w/t")], claims: vec![] };
    let snap = from_wire(&wire, &a.store, 10_000);
    assert!(snap.tasks[0].lead.is_none());
    assert_eq!(snap.tasks[0].running() + snap.tasks[0].idle(), snap.tasks[0].agents.len());
}

#[test]
fn the_team_plan_objective_is_read_case_insensitively_and_trimmed() {
    let plan = TeamPlan::Lines(vec!["# Team".into(), "- objective:   Ship it  ".into(), "- verify: x".into()]);
    assert_eq!(plan.objective(), Some("Ship it".into()));
    assert_eq!(TeamPlan::Missing("no plan").objective(), None);
    assert_eq!(TeamPlan::Lines(vec!["- Objective:".into()]).objective(), None);
}

#[test]
fn refreshing_clamps_the_child_cursor_when_a_child_disappears() {
    let mut a = app_with_tasks(2);
    a.open_factory();
    install(&mut a, &FactorySnapshot { tasks: vec![wire_task("task-0", "/work/proj/wt/task-0")], claims: vec![] });
    a.on_key(Stroke::key("return"));
    a.factory.selected_child = 1;
    a.refresh_factory_detail();
    assert_eq!(a.factory.selected_child, 0);
}

#[test]
fn control_short_labels_are_the_legend_words() {
    assert_eq!(
        [Action::OpenSession, Action::SendMessage, Action::Interrupt, Action::OpenWorktree].map(Action::short_label),
        ["open", "message", "interrupt", "worktree"]
    );
}
```

Update `a_snapshot_maps_to_rows_with_the_real_slug_and_branch`: with `app_with_tasks(1)` the store
holds root (idle) + `child-0` (idle) → assert `"0 running · 2 idle"`. Add `lead: None` to the `Task`
literals in `expired_claims_are_hidden_and_live_ones_are_shown` and `fleet_tests::floor_lines_with_local`.

- [ ] **Step 2: Run them to see them fail**

Run: `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast factory_tests`
Expected: FAIL — `Task` has no `lead`, no `objective()`, no `short_label()`.

- [ ] **Step 3: Implement**

- Add `lead` to `Task` and `lead: None` to the `map_wire` constructor.
- `from_wire`: after `map_wire`, `for task in &mut snap.tasks { task.lead = store.sessions.get(&task.root).map(|s| agent_from_session(s, &store.active, now)); }`, then `enrich_agents`.
- `Task::agent_mut`: check `lead` first, then `agents.iter_mut().find(...)`.
- `running/idle`: iterate `lead.iter().chain(agents.iter())`.
- `TeamPlan::objective`: on `Lines`, find the first line whose trimmed lowercase starts with
  `- objective:`; return the trimmed remainder when non-empty.
- `refresh_factory_detail`: after `read_team_plan`, if the selected task's `objective` is empty set
  it from `objective().unwrap_or_default()`; at the end clamp `selected_child`.
- `Action::short_label`.

- [ ] **Step 4: Run the tests**

Run: `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast factory_tests`
Expected: PASS.

---

### Task 3: Live status and per-event agent refresh

**Files:**
- Modify: `crates/rally-tui/src/app/factory.rs` (`enrich_agent`/`enrich_agents`, `from_wire`,
  `refresh_factory_detail`, `factory_on_event` at 477-495)
- Test: `crates/rally-tui/src/app/factory_tests.rs`

**Interfaces:**
- Consumes: Task 1's `enrich_agent(agent, store)` and Task 2's `Task::agent_mut`.
- Produces:
  ```rust
  pub fn enrich_agent(agent: &mut Agent, store: &crate::store::Store, now: i64);
  fn enrich_agents(snap: &mut Snapshot, store: &crate::store::Store, now: i64);
  ```
- `enrich_agent` now also sets `status = "running"` when `store.active[sid]` is true **or** the
  persisted `busy(session, now)` is true, else `"idle"`.
- `from_wire` and `refresh_factory_detail` pass `now`.
- `factory_on_event` re-enriches the event's agent **before** the `entry_from_event` early return,
  and marks `self.dirty = true` when it touched one. An event for a session outside the selected
  task changes nothing.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn enrichment_recomputes_status_from_active_and_persisted_busy() {
    let mut a = app_with_tasks(1);
    a.open_factory();
    install(&mut a, &FactorySnapshot { tasks: vec![wire_task("task-0", "/work/proj/wt/task-0")], claims: vec![] });
    a.on_key(Stroke::key("return"));
    let agent = &a.factory.snapshot.tasks[0].agents[0];
    assert_eq!(agent.status, "idle");
    a.store.active.insert("child-0".into(), true);
    a.refresh_factory_detail();
    assert_eq!(a.factory.snapshot.tasks[0].agents[0].status, "running");

    a.store.active.insert("child-0".into(), false);
    let s = a.store.sessions.get_mut("child-0").unwrap();
    s.time.busy = Some(9_000);
    s.time.idle = None;
    a.refresh_factory_detail();
    assert_eq!(a.factory.snapshot.tasks[0].agents[0].status, "running");
}

#[test]
fn a_tool_event_with_no_timeline_entry_still_refreshes_the_agent() {
    let mut a = app_with_tasks(1);
    a.open_factory();
    install(&mut a, &FactorySnapshot { tasks: vec![wire_task("task-0", "/work/proj/wt/task-0")], claims: vec![] });
    a.on_key(Stroke::key("return"));
    let before = a.factory.timeline().len();
    let mut m = msg("msg_1", "assistant", 100);
    m.content.push(tool("edit", "running", 300, json!({"filePath":"src/a.rs","oldString":"a","newString":"b"})));
    a.store.messages.insert("child-0".into(), vec![m]);
    a.dirty = false;
    // Call the hook the event loop calls, without `store.apply` (the message is already in the store).
    a.factory_on_event(&ev("session.tool.progress", "child-0", 300, json!({"toolID":"t-edit"})));
    let agent = &a.factory.snapshot.tasks[0].agents[0];
    assert_eq!(agent.tool, "edit");
    assert_eq!(agent.tool_state, "running");
    assert_eq!(agent.target, "src/a.rs");
    assert_eq!(a.factory.timeline().len(), before, "the event adds no timeline entry");
    assert!(a.dirty, "the refresh must request a redraw");
}

#[test]
fn an_event_for_another_session_does_not_touch_the_board() {
    let mut a = app_with_tasks(1);
    a.open_factory();
    install(&mut a, &FactorySnapshot { tasks: vec![wire_task("task-0", "/work/proj/wt/task-0")], claims: vec![] });
    a.on_key(Stroke::key("return"));
    let before = a.factory.snapshot.tasks[0].clone();
    a.on_event(ev("session.tool.progress", "ses_other", 300, json!({"toolID":"t"})));
    assert_eq!(a.factory.snapshot.tasks[0], before);
}

#[test]
fn activity_is_redacted_before_it_reaches_the_board() {
    let mut a = app_with_tasks(1);
    a.open_factory();
    install(&mut a, &FactorySnapshot { tasks: vec![wire_task("task-0", "/work/proj/wt/task-0")], claims: vec![] });
    a.on_key(Stroke::key("return"));
    let mut m = msg("msg_1", "assistant", 100);
    m.content.push(Content::Text { text: "password: hunter2".into(), native: None });
    a.store.messages.insert("child-0".into(), vec![m]);
    a.refresh_factory_detail();
    assert_eq!(a.factory.snapshot.tasks[0].agents[0].activity, "<redacted>");
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast factory_tests`
Expected: FAIL — the first event test sees `tool == MISSING` (the early return), and the status test
stays `"idle"`.

- [ ] **Step 3: Implement**

- Add `now` to `enrich_agent`/`enrich_agents`; compute `status` there from
  `store.active.get(sid).copied().unwrap_or(false) || store.sessions.get(sid).is_some_and(|s| busy(s, now))`.
- Pass `now` from `from_wire` and `refresh_factory_detail` (`self.now()` before the mutable borrow).
- `factory_on_event`: after the route/expanded guard and `session_id`, call
  `task.agent_mut(sid)` on the selected task and `enrich_agent(agent, &self.store, now)`; remember
  `touched` and set `self.dirty = true`. Then keep the existing `task_sessions` check and
  `entry_from_event` append unchanged.

- [ ] **Step 4: Run the tests**

Run: `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast factory_tests`
Expected: PASS.

---

### Task 4: The board view

**Files:**
- Modify: `crates/rally-tui/src/ui/factory_view.rs` (`detail_lines` at 234-281; helpers at 17-62)
- Modify: `crates/rally-tui/src/util/locale.rs` (add `clock`)
- Test: `crates/rally-tui/src/app/factory_tests.rs`

**Interfaces:**
- Consumes: `Agent`, `Preview`, `Task.lead`, `Task::agent_mut` (Tasks 1–3); `Action::short_label`
  (Task 2); `TeamPlan::objective` (Task 2).
- Produces:
  ```rust
  /// Card content below this width falls back to plain rows.
  pub const MIN_BOARD: usize = 48;
  /// Team-plan lines the board prints before the "N more" line.
  pub const TEAM_PREVIEW: usize = 3;

  pub fn board_lines(
      factory: &crate::app::factory::Factory,
      task: &crate::app::factory::Task,
      now: i64,
      width: usize,
      t: &Theme,
  ) -> Vec<SLine>;

  // util::locale
  pub fn clock(ms: i64) -> String; // Local "%H:%M:%S"
  ```
- `detail_lines` keeps the `Agents` heading, then `out.extend(board_lines(...))`, then `Claims`
  unchanged. It caps the Team plan block (see below).

**Geometry (pinned):**
- Lead: indent `"    "`, outer `width - 5`, inner `outer - 2`.
- Children: top gutter `"    ├── "` (last: `"    └── "`), body gutter `"    │   "` (last:
  `"        "`), outer `width - 9`, inner `outer - 2`.
- Top rule: `gutter + "┌" + inner cells + "┐"`. Lead title: `─ LEAD ` then dashes to `inner`.
  Children have no title.
- Interior row: `gutter + "│ " + content (inner - 2 cells, clipped with …) + padding + " │"`.
- Bottom rule: `gutter + "└" + "─" * inner + "┘"`.
- Every helper output is exactly `gutter.width() + outer` cells; all segments pass `clean`.
- Border color `t.border`; selected child `t.accent(400)` on every border cell.
- Fallback when `width.saturating_sub(9) < MIN_BOARD`: plain rows, no box glyphs — Lead first
  (`      LEAD  <name> · <agent> · <model> · <status>`), then each child as
  `      <name> · <agent> · <model> · <status>` plus `        > <tool> <target>` or
  `        # <activity>`, then the legend. Every line still fits `width`.

**Card contents (pinned):**
- Lead (only when `task.lead.is_some()`):
  - Header: `name` bold base, `  agent · model` muted, `  status` (success/warning).
  - `goal  ` muted + `<objective>` base when `factory.team_plan.objective()` or `task.objective`
    is non-empty.
  - `last  ` muted + `activity` base + `  · <clock(last_seen)>` muted when `activity != MISSING`.
  - No claim.
- Child:
  - Header: `▶ ` (accent) when `i == factory.selected_child`, `name` bold base,
    `  agent · model` muted, `  status`.
  - Tool: `> ` accent + `tool` bold + ` ` + `target` base when `tool != MISSING`; when the target
    is `MISSING` print only `> <tool>`. When no tool: `# no tool call in flight` muted.
  - Body: up to two `preview` lines with prefix `+ `, `- `, `""`, `"  "` and
    `t.diff.text_added` / `text_removed` / `text_hunk_header` / `t.text.formfield.base`. If empty
    and `activity != MISSING`: one `# <activity>` muted line.
  - Meta: `● ` in the status color + `clock(tool_started)` muted + ` · <tool_state>` muted +
    ` · Xs` muted while `tool_state` is `running`/`streaming` and `now >= tool_started`
    (`format!("{:.1}s", (now - tool_started) as f64 / 1000.0)`); then ` · claim <relative path>`
    when a live claim's `session_id` matches. Relative = strip `task.directory` +
    leading `/`, then `short(..., 40)`. When no tool ever ran and `last_seen > 0`:
    `● last activity <clock(last_seen)>`; when nothing was observed: `● idle`.
- Legend, one muted line after the cards:
  `    ←→ child · o open · m message · x interrupt · w worktree`, built from
  `Action::{OpenSession, SendMessage, Interrupt, OpenWorktree}` `key()` + `short_label()`.

**Team plan cap:** print at most `TEAM_PREVIEW` lines after the heading, then
`      … N more lines (see .rally/team.md)` where `N = lines.len() - TEAM_PREVIEW`. `Missing` and
empty keep today's rendering.

- [ ] **Step 1: Write the failing tests**

Helpers first:

```rust
fn board_of(a: &mut App, width: usize) -> Vec<SLine> {
    let task = a.factory.selected_task().cloned().expect("a selected task");
    board_lines(&a.factory, &task, a.now(), width, &crate::theme::Theme::default())
}

fn board_text(lines: &[SLine]) -> Vec<String> { lines.iter().map(|l| l.text()).collect() }
```

Add the imports those helpers need to the test module: `crate::ui::factory_view::board_lines`,
`crate::ui::text::{SLine, fg}`, `crate::theme::Theme`.

Then a deterministic floor: one local task, a root titled `"rate limiting"`, two children in the
same worktree (`"ratelimit"` running an `edit`, `"verify"` idle), and a live claim for `ratelimit`.

```rust
fn board_app() -> App {
    let mut a = app_with_tasks(1);
    a.store.remember(child("child-1", "/work/proj/wt/task-0"));
    a.store.sessions.get_mut("root").unwrap().title = Some("rate limiting".into());
    a.store.sessions.get_mut("child-0").unwrap().title = Some("ratelimit".into());
    a.store.sessions.get_mut("child-1").unwrap().title = Some("verify".into());
    a.store.active.insert("child-0".into(), true);
    a.open_factory();
    install(&mut a, &FactorySnapshot {
        tasks: vec![wire_task("task-0", "/work/proj/wt/task-0")],
        claims: vec![wire_claim("root", "/work/proj/wt/task-0/src/a.rs", "child-0", 20_000)],
    });
    a.on_key(Stroke::key("return"));
    let mut m = msg("msg_1", "assistant", 300);
    m.content.push(tool("edit", "running", 9_000, json!({
        "filePath": "src/routes/quote.rs", "oldString": "old", "newString": "new"
    })));
    a.store.messages.insert("child-0".into(), vec![m]);
    a.refresh_factory_detail();
    a
}
```

```rust
#[test]
fn the_board_shows_the_lead_then_the_children_in_order() {
    let mut a = board_app();
    let task = a.factory.selected_task().cloned().unwrap();
    let text = board_text(&board_of(&mut a, 120));
    let mut at = text.iter().position(|l| l.contains("LEAD")).expect("a Lead card");
    for agent in &task.agents {
        let i = text.iter().position(|l| l.contains(&agent.name)).expect("a child card");
        assert!(i > at, "{} must follow the previous card", agent.name);
        at = i;
    }
}

#[test]
fn the_selected_child_has_a_marker_and_the_accent_border() {
    let mut a = board_app();
    a.on_key(Stroke::key("right"));
    let task = a.factory.selected_task().cloned().unwrap();
    let lines = board_of(&mut a, 120);
    let marked: Vec<String> = lines.iter().map(|l| l.text()).filter(|t| t.contains('▶')).collect();
    assert_eq!(marked.len(), 1, "exactly one child is marked");
    assert!(marked[0].contains(&task.agents[1].name));
    let header = lines.iter().position(|l| l.text().contains('▶')).unwrap();
    let top = &lines[header - 1];
    assert!(top.segs.iter().any(|s| s.style == fg(Theme::default().accent(400))));
}

#[test]
fn every_board_line_fits_and_the_cards_are_aligned() {
    let mut a = board_app();
    let lines = board_of(&mut a, 120);
    assert!(lines.iter().all(|l| l.width() <= 120));
    let lead_top = lines.iter().find(|l| l.text().contains("┌─ LEAD")).unwrap();
    assert_eq!(lead_top.width(), 115);
    let bottoms: Vec<usize> = lines.iter().filter(|l| l.text().contains('└')).map(|l| l.width()).collect();
    assert_eq!(bottoms, vec![115, 111, 111], "Lead then two children");
}

#[test]
fn a_narrow_screen_falls_back_to_plain_agent_rows() {
    let mut a = board_app();
    let lines = board_of(&mut a, 40);
    let text = board_text(&lines);
    assert!(!text.iter().any(|l| l.contains('┌')));
    assert!(lines.iter().all(|l| l.width() <= 40));
    assert!(text.iter().any(|l| l.contains("rate limiting")));
}

#[test]
fn an_idle_agent_without_a_tool_says_so() {
    let mut a = board_app();
    let text = board_text(&board_of(&mut a, 120)).join("\n");
    assert!(text.contains("# no tool call in flight"), "{text}");
    assert!(text.contains("● idle"), "{text}");
}

#[test]
fn a_running_tool_shows_its_target_and_preview() {
    let mut a = board_app();
    let text = board_text(&board_of(&mut a, 120)).join("\n");
    assert!(text.contains("> edit src/routes/quote.rs"), "{text}");
    assert!(text.contains("- old"), "{text}");
    assert!(text.contains("+ new"), "{text}");
}

#[test]
fn the_claim_is_shown_relative_to_the_worktree() {
    let mut a = board_app();
    let text = board_text(&board_of(&mut a, 120)).join("\n");
    assert!(text.contains("claim src/a.rs"), "{text}");
    assert!(!text.contains("claim /work/proj"), "{text}");
}

#[test]
fn the_legend_names_every_control() {
    let mut a = board_app();
    let text = board_text(&board_of(&mut a, 120)).join("\n");
    for s in ["←→ child", "o open", "m message", "x interrupt", "w worktree"] {
        assert!(text.contains(s), "{s} missing:\n{text}");
    }
}

#[test]
fn a_long_team_plan_is_capped() {
    let mut a = board_app();
    a.factory.team_plan = TeamPlan::Lines((0..10).map(|i| format!("- line {i}")).collect());
    let text = render(&mut a, 120, 40).join("\n");
    assert!(text.contains("- line 2"), "{text}");
    assert!(!text.contains("- line 3"), "{text}");
    assert!(text.contains("… 7 more lines (see .rally/team.md)"), "{text}");
}

#[test]
fn wide_characters_never_overflow_a_card() {
    let mut a = board_app();
    let agent = &mut a.factory.snapshot.tasks[0].agents[0];
    agent.name = "宽".repeat(30);
    agent.tool = "write".into();
    agent.tool_state = "running".into();
    agent.tool_started = 9_000;
    agent.target = "路径".repeat(80);
    let lines = board_of(&mut a, 120);
    assert!(lines.iter().all(|l| l.width() <= 120));
    assert!(lines.iter().any(|l| l.text().contains('┌')));
}

#[test]
fn a_streaming_tool_with_a_string_input_renders_without_a_target() {
    let mut a = board_app();
    let mut m = msg("msg_2", "assistant", 301);
    m.content.push(tool("write", "streaming", 10_000, json!("{\"filePath\":\"src/a.rs\"")));
    a.store.messages.insert("child-0".into(), vec![m]);
    a.refresh_factory_detail();
    let text = board_text(&board_of(&mut a, 120)).join("\n");
    assert!(text.contains("> write"), "{text}");
    assert!(!text.contains("> write src/a.rs"), "{text}");
}

#[test]
fn a_task_without_a_lead_starts_with_the_children() {
    let mut a = board_app();
    a.factory.snapshot.tasks[0].lead = None;
    let text = board_text(&board_of(&mut a, 120));
    assert!(!text.iter().any(|l| l.contains("LEAD")));
    assert!(text.iter().find(|l| l.contains('┌')).is_some_and(|l| !l.contains("LEAD")));
}

#[test]
fn short_heights_do_not_panic() {
    let mut a = board_app();
    let _ = render(&mut a, 120, 24);
    let _ = render(&mut a, 40, 24);
}
```

Update `down_and_up_move_the_selection_and_enter_expands_the_row` to render at `100, 40`, so
`Claims` is still on screen below the board.

- [ ] **Step 2: Run them to see them fail**

Run: `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast factory_tests`
Expected: FAIL — `board_lines` and `clock` are undefined; the `Agents` block still prints two lines
per agent.

- [ ] **Step 3: Implement the helpers and `board_lines`**

Add `locale::clock` with a unit test (`clock(0)` matches `^\d{2}:\d{2}:\d{2}$`). Implement
`card_rule`, `card_row`, `card_bottom`, the gutter/tree loop, the selected marker, the flat
fallback and the legend. Clip with `locale::truncate_width`, not by bytes. Do not touch `Claims`,
`timeline_lines`, `remote_lines`, `draw*` or `lines*` signatures.

- [ ] **Step 4: Wire `detail_lines`**

Replace the `Agents` body loop with `out.extend(board_lines(factory, task, now, width, t))` and cap
the Team plan block at `TEAM_PREVIEW`.

- [ ] **Step 5: Run the tests**

Run: `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast`
Expected: PASS (whole crate).

---

### Task 5: Proof, record and handoff (orchestrator)

**Files:**
- Create: `docs/phases/NN-the-factory-floor-shows-the-team.md` (next free `NN` from
  `ls docs/phases | tail`)
- Modify: `plan/README.md` (status: planned → implemented/validated)
- Modify: `context.md` only if the architecture statement changes (it does not: still read-only,
  same route, same store).

- [ ] **Step 1: Full suite**

Run: `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast`
Expected: all green, nothing filtered. A red run stops the sequence here.

- [ ] **Step 2: tmux proof (AGENTS.md)**

Scratch project outside `$HOME` (e.g. `/var/tmp/rally-probe`), isolated `HOME`/`XDG_*`, a seeded
local task with a root session, one running child with a tool part and a claim, one idle child.
Drive `<leader> shift+F`, `enter`, `→`, `tab`; capture the pane and assert on the rendered screen:
`LEAD`, both children in order, one `▶` that moves with `→`, `> edit <target>`, the preview line,
`claim <relative path>`, `Claims`, and the legend. Kill the tmux session and remove the seeded
session afterwards.

- [ ] **Step 3: Record**

Write the phase file: what was built, files changed, the tests run with their results, the tmux
capture excerpt, and the deviation that nothing was committed before validation.

- [ ] **Step 4: Release build and handoff**

Run: `cargo build --release -p rally` from `wt/factory-board`; hand
`wt/factory-board/target/release/rally` to the human with what to try and what should happen. Wait
for approval before any commit, push or PR.

---

## Self-review notes

- **Spec coverage:** Lead card (Task 2/4), goal from the plan (Task 2/4), live windows (Tasks 1/3/4),
  selected marker (Task 4), legend (Task 2/4), counts (Task 2), remote untouched (no task), Team plan
  cap (Task 4), no scroll (explicitly out of scope), read-only (Global Constraints).
- **Type consistency:** `tool_facts` returns `(String, Vec<Preview>)` everywhere; `tool` is the name
  only and `tool_state` the state; `enrich_agent` gains `now` only in Task 3; `board_lines` is the
  only new public view entry point.
- **Deliberate deviations from the spec text:** the tool-key order is `filePath`, `command`,
  `pattern`, `path`, `url`, `description` (the design doc was corrected: grep's pattern beats its
  optional path), and the flat fallback also includes the Lead instead of hiding it.
