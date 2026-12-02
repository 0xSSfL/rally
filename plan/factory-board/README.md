# `plan/factory-board/` — the Factory Floor board

Design for the **board view** of the Factory Floor: the task's Lead card at the top, its subagents
below as a tree, and a small live window under each one.

- **Status:** design validated against the mockup on 2026-12-01. Implementation plan:
  [`implementation.md`](implementation.md). No code written.
- **Mockup:** [`factory-board-tui.png`](factory-board-tui.png) · [`factory-board-tui.svg`](factory-board-tui.svg)
- **Planned branch:** `feat/factory-board`, worktree `wt/factory-board`.

## The one-paragraph version

The Factory Floor already lists a task's agents as two flat lines each. This design replaces **only
that `Agents` block** inside the expanded `[Detail]` panel with a board: the task root (the Lead) as
a full-width card, then each child as an indented card with a tool line, one or two preview lines,
and a meta line naming its status, age and claim. The board uses the data the TUI already holds —
session records, messages and tool parts from the SSE-driven store — so it is live without a new
endpoint, a poll, a route or a server change. The Lead is a separate `Task.lead`, not an entry in
`Task.agents`, so the existing child controls (`o`, `m`, `x`, `w`, `←→`) keep their exact meaning.
Team plan, Timeline, Claims, the fleet rail and the remote `MACHINES` rows are unchanged.

## The screen

After `<leader> shift+F`, `enter`:

```text
FACTORY FLOOR   ctrl+space shift+F · ↑↓ select · enter details · tab panels · r refresh · esc back

▸ rate-limiting  rate limiting on /api/quote  [3 running · 1 idle]  local
    branch feat/quoted-rate-l… · /w/proj/.rally-wt/quoted-rate-limiting · diff +142/-8 · claims src/middleware/…

    [Detail]  · Timeline   (tab to switch)
    Team plan  (.rally/team.md, read-only)
      - lead: rate limiting on /api/quote
      - verify: cargo test -p quoting passes
    Agents
    ┌ LEAD ────────────────────────────────────────────────────────────────────────┐
    │ orchestrator  build · claude-sonnet-4-5 · running                            │
    │ goal  rate limiting on /api/quote — stop when cargo test -p quoting passes   │
    │ last  dispatched verify · 14:32:05                                           │
    └──────────────────────────────────────────────────────────────────────────────┘
    ├── ┌─ ratelimit ──────────────────────────────────────────────────────────────┐
    │   │ ▶ ratelimit  build · claude-sonnet-4-5 · running                         │
    │   │ > write src/middleware/ratelimit.rs                                      │
    │   │ + pub struct RateLimiter { buckets: DashMap<String, Bucket> }            │
    │   │ ● 14:34:28 · running · 2.1s · claim src/middleware/ratelimit.rs          │
    │   └──────────────────────────────────────────────────────────────────────────┘
    ├── ┌─ wire ───────────────────────────────────────────────────────────────────┐
    │   │ wire  build · openai/gpt-5 · running                                     │
    │   │ > edit src/routes/quote.rs                                               │
    │   │ + limiter.check(&key)?;                                                  │
    │   │ ● 14:34:31 · running · 1.8s · claim src/routes/quote.rs                  │
    │   └──────────────────────────────────────────────────────────────────────────┘
    └── ┌─ verify ─────────────────────────────────────────────────────────────────┐
        │ verify  build · claude-sonnet-4-5 · idle                                 │
        │ # no tool call in flight                                                 │
        │ # waiting on the shared workspace                                        │
        │ ● last activity 14:32:05                                                 │
        └──────────────────────────────────────────────────────────────────────────┘
    ←→ child · o open · m message · x interrupt · w worktree
    Claims
      src/middleware/ratelimit.rs — ratelimit (ses_01J8K2…)
      src/routes/quote.rs — wire (ses_01J8K4…)
```

The mockup is the visual reference; the text above is the cell-accurate shape (the mockup's
proportions are not cell counts).

## What exists today

Read from the tree, not remembered:

- **The route and the line model.** `Route::Factory` calls
  `factory_view::draw_with_remote` (`app/view.rs:63-65`). That function builds `Vec<SLine>` and
  writes them into the buffer row by row, clipped to `area.height` (`ui/factory_view.rs:310-334`).
  There is no `Block` layout and no floor scroll; the detail panel is simply more lines.
- **The detail panel.** `detail_lines` prints `Team plan`, then `Agents`, then `Claims`
  (`ui/factory_view.rs:234-281`). Each agent is two lines:
  `name · session · agent · model · status` and `step · tool · last`. The Team plan block prints
  every line it read (up to 200), so a real `.rally/team.md` can already push `Agents` off screen.
- **The agent record.** `Agent` has `name`, `session_id`, `agent`, `model`, `status`, `step`,
  `tool`, `activity` (`app/factory.rs:86-99`). `step` is the last message's agent label, not a step
  number; `tool` is `"name · state"`; `activity` is the last prose (or `tool <name>` while one runs).
- **The local data is already live.** `enrich_agents` reads `store.messages(session)` and fills
  `step`/`tool`/`activity` (`app/factory.rs:765-822`). The store receives every session event from
  the SSE stream (`lib.rs:272-278`) and keeps message parts, including `ToolPart { name, state,
  time }` with `ToolState { status, input, content, ... }` (`api/types.rs:247-270, 301-310`;
  `store/mod.rs:150`).
- **The task root is not an agent.** `map_wire` groups sessions by the task's worktree directory
  (`app/factory.rs:677-762`); the Lead runs in the project directory and is not in `Task.agents`.
  `task_sessions` adds it only for the timeline (`app/factory.rs:645-655`). `Task.objective` is
  always `String::new()` (`app/factory.rs:749`), and `Task` has no `lead`.
- **The child selection exists but is invisible.** `Factory.selected_child` indexes `Task.agents`
  (`app/factory.rs:348-349, 399-404`); `←`/`h` and `→`/`l` move it (`app/factory.rs:606-610`), and
  the four controls act on it. `factory_view.rs` never renders the index, so `m`/`x` can target a
  child with no visible cursor.
- **The controls are not advertised.** `Action::{key,label}` exist (`app/factory.rs:185-204`) but
  the floor prints only the header hint (`ui/factory_view.rs:82`); F3 left the hints for the view
  (`docs/phases/84-factory-floor-f3.md`, "Deviations").
- **Remote rows are different.** `factory.snapshot` is the **connected server's** floor, joined to
  the TUI's store. The `MACHINES` section is other Connect peers gathered by
  `Fleet::remote_factory`, drawn read-only and never expandable (`docs/phases/85-factory-f4-remote-view.md`).
  The snapshot endpoint deliberately reads only the `subagent-task:` and `subagent-claim:` kv
  prefixes (`rally-backend/src/rally_factory.rs:1-71`).

### The gaps this design closes

| Gap | Today | This design |
|---|---|---|
| Lead card | not in `Task.agents`; not shown | `Task.lead`, built from `store.sessions[task.root]` |
| Lead goal | `Task.objective` empty | parsed from `.rally/team.md` `- Objective:` |
| Child window | two text lines | bordered card: tool + preview + meta |
| Tool target | not kept | `Agent.target` from `ToolState.input` |
| Tool preview | not kept | `Agent.preview` (1–2 lines from the input) |
| Agent status | set once in `map_wire` | recomputed on every team event |
| Selected child | invisible | `▶` + accent border |
| Controls | unadvertised | a legend built from `Action` |

## Data model

### `Agent`

```rust
pub enum Preview {
    Added(String),    // view prints "+ "
    Removed(String),  // view prints "- "
    Hunk(String),     // view prints as-is, e.g. "@@ -12,6 +12,9 @@"
    Context(String),  // view prints "  "
}

pub struct Agent {
    pub name: String,          // agentName, else session display_label
    pub session_id: String,
    pub agent: String,
    pub model: String,
    pub status: &'static str,  // "running" | "idle"
    pub tool: String,          // latest tool name, MISSING when none
    pub tool_state: String,    // streaming | running | completed | error, MISSING when none
    pub target: String,        // file / command / pattern / url, MISSING when unknown
    pub preview: Vec<Preview>, // at most two lines
    pub activity: String,      // last prose, MISSING when none
    pub last_seen: i64,        // epoch ms of the latest message or part; 0 when none
    pub tool_started: i64,     // epoch ms of the latest tool part; 0 when none
}
```

`step` is removed: it held the last message's agent label, which the card header already carries
as the session's `agent`. Nothing else consumes it.

`name` changes its fallback from `agent` to `SessionInfo::display_label()`, so a card is titled by
its session (`ratelimit`) while `agent` still names the agent type (`build`). `metadata.agentName`
keeps precedence, so an explicitly named child keeps that name.

### `Task`

```rust
pub struct Task {
    // ...existing fields...
    pub lead: Option<Agent>,
    pub agents: Vec<Agent>, // children only, never the Lead
}
```

`from_wire` fills `lead` from `store.sessions[&task.root]` through the same
`agent_from_session` helper `map_wire` uses for children. `map_wire` stays pure and sets
`lead: None`; tests that need a Lead use `from_wire`.

Keeping the Lead out of `agents` preserves F3 semantics: `selected_child` still indexes children,
`o` opens a child, `m` messages a child, `x` interrupts a child, and `w` opens the task worktree.
There is no control that targets the Lead; the Lead's own session is reachable from the fleet rail.

### Counts

`Task::running()` / `Task::idle()` count the Lead **and** the children. The row's
`[N running · M idle]` is the whole team, matching the four cards. A task with no Lead session in
the store counts children only.

### Tool facts

A pure helper, tested without a store:

```rust
fn tool_facts(tool: &ToolPart) -> (String, Vec<Preview>);
```

- **Target** — the first present key, in order: `filePath`, `command`, `pattern`, `path`, `url`,
  `description`, then the first string value in the input object that is not one of the preview
  payloads (`content`, `oldString`, `newString`, `patchText`). This covers `write`/`edit`/`read`
  (`filePath`), `bash` (`command`), `grep`/`glob` (`pattern`), `webfetch` (`url`) and the rest.
  `pattern` precedes `path` on purpose: grep's optional `path` narrows the search, while the
  pattern is what the tool is actually doing. For `patch` the target is the first
  `*** (Add|Update|Delete) File: <path>` header in `patchText`; with no header it is unknown.
- **Preview** — `content` (write) → first two `Added` lines; `oldString`/`newString` (edit) →
  `Removed` then `Added` (first line of each); `patchText` → the first two non-`*** ` lines
  classified `Hunk` (starts `@@`) / `Added` (`+`) / `Removed` (`-`) / `Context` (anything else);
  anything else → empty. Every line goes through the existing `preview()`/`clean()` redactor and is
  capped at 160 cells.
- A streaming `input` that is still a raw JSON **string** yields no facts; the next event supplies
  the object.

No tool **output** is read. The window shows what the tool is doing (its input), not its result;
the result is already in the transcript and the timeline.

### Status and freshness

`enrich_agent(agent, store, now)` owns the live fields:

- `status` = `running` when `store.active[sid]` or `busy(session, now)`, else `idle`.
- Latest `Content::Tool` part → `tool`, `tool_state`, `target`, `preview`, `tool_started`.
- Latest non-empty prose → `activity`.
- `last_seen` = the latest message or tool-part time.

`from_wire` calls `enrich_agents(snap, store, now)` once. `refresh_factory_detail` calls it again on
expand and on `r`. **`factory_on_event` refreshes the affected agent on every event for a session in
the selected task**, before it tries to turn the event into a timeline entry:

```text
store.apply(event)  →  App::on_event  →  factory_on_event
                                          ├─ if the session belongs to the selected task:
                                          │    enrich one agent (status + tool + activity)
                                          └─ if entry_from_event(event) is Some: append it
```

Today `factory_on_event` returns early when `entry_from_event` is `None` (`app/factory.rs:477-495`),
which would leave tool deltas invisible. The refresh must come first. Only the event's session is
re-enriched, so a delta does not rescan the whole team.

There is no timer and no poll. The SSE stream is the clock. The board is live for whichever server
the TUI is connected to (the store is that server's store). `.rally/team.md` is read only when the
path is on this machine, as it is today.

## Rendering

### Geometry

All of this is text in `SLine`; no ratatui `Block` and no new draw path.

- **Lead** — left indent 4, outer width `width - 5` (one right margin).
- **Children** — left indent 8, outer width `width - 9`.
- **Tree** — spine at column 4. A child's top-border row starts `├── ` (or `└── ` for the last
  child) in the gutter; its remaining rows start `│   ` (spaces for the last child after `└── `).
  The elbow does not touch the card: a one-cell gap reads better than two corner glyphs colliding.
- **Top border** — `┌─` + optional ` TITLE ` + `─` fill + `┐`. The Lead uses `TITLE = "LEAD"`;
  children have no border title (their header is the first interior row).
- **Interior row** — `│ ` + content + padding + ` │`; content is clipped by display width, not
  bytes, with `…` when it does not fit.
- **Bottom border** — `└` + `─` fill + `┘`.
- **Selected child** — `▶ ` inside the header and the accent color on every border cell. Only the
  child cursor is marked; the Lead is not selectable.
- **Narrow fallback** — below `MIN_BOARD = 48` content cells, print the old two-line-per-agent list
  instead of boxes. The box math must never produce a negative width or a line wider than the
  screen.

### Row budget

| Part | Rows |
|---|---|
| Header + selected task + branch | 3 |
| Panel switch | 1 |
| Team plan (heading + up to 3 lines + “N more”) | 5 |
| `Agents` heading | 1 |
| Lead card | 5 with goal+last, 4 with one, 3 with neither |
| Child card | 5–7 (top, header, tool, 0–2 body, meta, bottom) |
| Legend | 1 |
| Claims (heading + lines) | 1–3 |

Three children ≈ 37 rows with the capped plan. This is comfortable at 48 rows; at 24 rows the
Claims/legend clip exactly as the detail can clip today. **No floor scrolling is added**; that is a
separate feature. The view tests render at 40 rows to prove the whole board, and keep one 24-row
test for the narrow/height fallback.

**Team plan cap.** Because the plan is context and the board is the subject, the board view prints
at most `TEAM_PREVIEW = 3` plan lines (after the heading), then a muted
`… N more lines (see .rally/team.md)`. This is the one deliberate change to the existing block:
the file and its redaction are unchanged, only the number of lines the floor spends on it. Without
the cap a real team file would bury the board, which is the whole point of this design.

### Card contents

**Lead**

- `TITLE = "LEAD"`.
- Header: `name` bold base, `agent · model` muted, `status` colored.
- `goal` row: `- Objective:` from `factory.team_plan` when available, else `task.objective` when
  non-empty; omitted otherwise.
- `last` row: `lead.activity` + ` · HH:MM:SS` when `last_seen > 0`; omitted when `activity` is
  `MISSING`.
- No claim line: the Lead is not expected to claim files.

**Child**

- Header: optional `▶ `, `name` bold base, `agent · model` muted, `status` colored.
- Tool: `> ` accent + `tool` bold + ` ` + `target` base. If `tool` is `MISSING`:
  `# no tool call in flight` muted.
- Body: up to two preview lines with their prefix and diff color; when there is no preview but
  `activity` is present, one `# <activity>` muted line; when neither, nothing.
- Meta: `● ` + `HH:MM:SS` (from `tool_started`) + ` · ` + `tool_state` + (` · Xs` while running) +
  (` · claim <relative path>` when this session owns a live claim). When no tool has ever run:
  `● last activity HH:MM:SS`.
- The claim path is `task.live_claims(now)` filtered by `session_id`, made relative to
  `task.directory`, and `short()`ed to fit.

Missing fields never print a placeholder inside a card (no `— · — · —`); the segment and its
separator are omitted. The model still stores `MISSING` so tests can tell "unknown" from "empty".

### Colors

- Border: `t.border`; selected child: `t.accent(400)`.
- Names/text: `t.text.base`; secondary: `t.text.muted`; targets: `t.text.base`.
- Running: `t.text.feedback.success.base`; idle: `t.text.feedback.warning.base`; error tool:
  `t.text.feedback.error.base`.
- `Preview::Added` → `t.diff.text_added`; `Removed` → `t.diff.text_removed`; `Hunk` →
  `t.diff.text_hunk_header`; `Context` → `t.text.formfield.base`.
- All strings pass through the floor's existing `clean` / `short` before rendering.

### Keys and hints

No new key. The board uses the keys that already exist:

- `←`/`h`, `→`/`l` — move `selected_child` (unchanged).
- `o` — open the selected child's session.
- `m` — message the selected child.
- `x` — interrupt the selected child.
- `w` — open the task worktree (not child-specific).
- `↑`/`↓` — still move the task row; `enter` still collapses/expands; `tab` still switches
  Detail/Timeline; `r` still refreshes; `esc` still collapses then leaves.

The legend under the board is built from `Action` (`key()` + a new short label) so it cannot drift
from the handler. It is muted and one line:
`←→ child · o open · m message · x interrupt · w worktree`.

`selected_child` is clamped to the current child count on refresh, so a vanished child cannot leave
the marker pointing past the list.

## What does not change

- The route, the fleet rail, the header hint, the Team plan's content and position, Timeline,
  Claims and their order. The board only caps how many plan lines it prints (3 + a “more” line).
- The `MACHINES` section and every remote row: **read-only, not expandable, no board**.
- The snapshot endpoint and every server/backend/wire type. No new endpoint, no new field on the
  wire, no new poll.
- The F3 control semantics and their remote refusal (`Disabled::Remote`).
- The `.rally/team.md` read rules: local only, redacted, bounded.

## Work split

Two implementation tasks, sequential because they share `app/factory_tests.rs`. Both live in
`wt/factory-board`.

### A — model and live enrichment

Owns `crates/rally-tui/src/app/factory.rs`, `app/factory_tests.rs`, and the one `Task { .. }` literal
in `app/fleet_tests.rs` that must gain `lead: None`.

- `Preview`, the new `Agent` fields, `Task.lead`.
- `agent_from_session` extraction; `from_wire` fills the Lead.
- `tool_facts`, `enrich_agent`, `enrich_agents(now)`, status refresh.
- `factory_on_event` refresh-before-entry.
- `Task::running/idle` include the Lead; `rows()` unchanged.
- `TeamPlan::objective()`; fill `Task.objective` on refresh when it is empty.
- `Action::short_label()` and the hint data.
- Update the tests that assert `"grep · running"` and `0 running · 1 idle`.

Proof: `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast factory_tests`

### B — the board view

Owns `crates/rally-tui/src/ui/factory_view.rs` and, after A, `app/factory_tests.rs` for render tests.

- Replace the `Agents` block in `detail_lines` with `board_lines`.
- `card_top` / `card_row` / `card_bottom` helpers with display-width padding and clipping.
- Tree gutter, Lead card, child cards, selected marker, legend, narrow fallback.
- Cap the Team plan block at `TEAM_PREVIEW = 3` lines plus `… N more lines (see .rally/team.md)`.
- Keep `Claims` and the remote section untouched.
- Render tests at 40 rows: Lead first, children in order, selected marker, every line exactly the
  card width, no line wider than the screen, claim shown relative, idle/no-tool fallback, legend,
  and a 10-line plan capped to 3 + the “more” line.

Proof: `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast`

### C — proof and record

- `cargo test --workspace --no-fail-fast` (all green).
- Release build, tmux probe per `AGENTS.md`: scratch dir outside `$HOME`, isolated `HOME`/`XDG_*`,
  a seeded local task with a root session, one running child with a tool part and a claim, and one
  idle child. Capture the floor before and after `←→`/`tab`, assert the board, the marker and the
  claim in the rendered pane.
- `docs/phases/NN-the-factory-floor-shows-the-team.md` with the tests and the capture.
- Human validation of `wt/factory-board/target/release/rally`; nothing leaves the machine before
  that.

## Tests

**Model (`app/factory_tests.rs`)**

- `tool_facts` for write, edit, bash, grep, an unknown tool, a streaming string input, and a
  160-cell truncation.
- `from_wire` adds a Lead from `store.sessions[root]`; absent root → `None`.
- `rows()` counts Lead + children.
- `enrich_agent` sets status from `active` and from persisted `busy`, and picks the latest tool
  across messages.
- `factory_on_event` refreshes an agent on a tool delta that produces **no** timeline entry, and
  ignores an unrelated session.
- `TeamPlan::objective()`.

**View (`app/factory_tests.rs`)**

- The Lead card is first and the children follow in `Task.agents` order.
- The selected child has `▶` and the accent border; another child does not.
- Every card line is exactly `width` cells; no line exceeds the render width.
- Wide and narrow (`< 48`) screens; 40-row and 24-row heights.
- Idle with no tool shows `# no tool call in flight`; a running tool shows target + preview.
- The claim is shown relative to the worktree.
- The legend contains all four keys, generated from `Action`.
- A long Team plan prints three lines and `… N more lines`, never the whole file.

**Existing tests to update**

- `a_snapshot_maps_to_rows_with_the_real_slug_and_branch` — counts now include the Lead.
- `agent_cards_show_observed_step_tool_and_activity_or_missing` — `step` is gone; `tool` is the
  name; the new fields are asserted.
- `down_and_up_move_the_selection_and_enter_expands_the_row` — render height 40.
- `fleet_tests::floor_snapshot` — `Task { lead: None, .. }`.

## Rejected options

- **A ratatui `Block` layout for the detail.** The floor is a clipped `Vec<SLine>`; boxes as text
  keep one render path, the timeline scroll and the pure `lines()` tests. A `Block` tree would need
  a second layout engine for the same screen.
- **A separate board tab or route.** It would hide Team plan and Claims, duplicate the floor and
  add a route for one visual.
- **Putting the Lead in `Task.agents`.** `selected_child` would start pointing at the Lead, `x`
  could interrupt the Lead, and "child" would stop meaning child. A separate `lead` keeps F3.
- **Extending `/api/rally/factory/snapshot` now.** That endpoint deliberately projects only two kv
  prefixes and remote rows have no selection/expand model. A board on other machines needs that
  model first; the connected server's board already works from its own store.
- **A static summary first, streaming later.** The store already receives the tool input on every
  delta; there is no reason to ship a dead window and rework it.
- **A 1-second poll.** SSE already delivers the events; a timer would only add latency and wakeups.
- **Reading tool output.** The window shows the action (input), which is available while it runs.
  Output is already in the transcript and the timeline; adding it would duplicate a stream and
  raise the height of every card.

## Known limits

- The floor still has no vertical scroll; a short terminal clips the bottom of the detail. The
  board does not make this worse by design (cards are capped, the Lead has 3 content rows), but a
  20-row terminal cannot show Team plan + a 3-child board + Claims at once.
- Remote machines stay lists. Their tasks are not selectable, so a board there would have no
  controls; that is a separate feature.
- The board is read-only like the rest of the floor. The only actions remain the F3 keys.
- The Lead's goal is only available when `.rally/team.md` is readable on this machine. On a
  connected server whose files are not local, the goal row is omitted rather than guessed.
