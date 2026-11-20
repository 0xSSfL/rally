# Rally Left Panel Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make Rally's TUI a one-window multiplexer-style app with a persistent left panel listing environments and Rally sessions, with prefix-mode keybindings.

**Architecture:** Reuse the existing `Sidebar`/`SessionView`/keybind registry. Add an environment model (machines from `~/.ssh/config` + local), render the sidebar as a left column with environments + sessions sections, and add `ctrl+b` prefix actions. No other agents/CLIs, no servers, no GUI in this plan.

**Tech Stack:** Rust 2024, ratatui 0.27, crossterm, parking_lot, existing rally-tui context/state.

**Spec:** `docs/superpowers/specs/2026-11-20-rally-left-panel-design.md`

## Global Constraints

- Speed is a hard requirement: no new heavy deps; no blocking network work in render.
- Only Rally sessions/environments in this phase; no opencode/codex detection.
- Work inside `wt/rally`; do not commit/push until the human tests the binary.
- Render stays pure: no state mutation inside render functions.
- Keep ratatui `TestBackend` tests for the panel.

## Review Focus

- SSH config with wildcards/unknown options must not create phantom machines. *(Task 1: `parse_ssh_config_skips_wildcards`)*
- Local machine must always be present and reachable. *(Task 1: `local_machine_always_present`)*
- Clicking an environment row switches the active environment without opening a session. *(Task 3: `click_environment_switches_active`)*
- Prefix key `ctrl+b` must not be swallowed by the prompt when idle. *(Task 4: `prefix_key_activates_mode`)*
- Toggling the panel off must restore full-width chat, not leave a blank column. *(Task 3: `panel_toggle_restores_full_width`)*

---

### Task 1: Environment model

**Files:**
- Create: `crates/rally-tui/src/context/environment.rs`
- Modify: `crates/rally-tui/src/context/mod.rs` (export)
- Modify: `crates/rally-tui/src/context/app_context.rs` (fields + accessors)
- Test: `crates/rally-tui/tests/environment_tests.rs` (or inline `#[cfg(test)]` in the module)

**Interfaces:**
- Produces: `pub struct Machine { pub id: String, pub name: String, pub ssh_host: Option<String> }`; `pub fn parse_ssh_config(text: &str) -> Vec<Machine>`; `pub fn local_machine() -> Machine`; `pub struct EnvironmentContext { pub machines: Vec<Machine>, pub active: Option<String> }`.
- Consumes: `AppContext` gains `pub environments: RwLock<EnvironmentContext>` and `active_machine()` / `set_active_machine()`.

- [ ] **Step 1: Write failing tests**

```rust
#[test] fn parse_ssh_config_skips_wildcards() { /* Host * and Host *.foo ignored; Host scrap -> machine */ }
#[test] fn local_machine_always_present() { /* EnvironmentContext::default() machines[0].id == "local" */ }
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p rally-tui environment`
Expected: FAIL (module missing).

- [ ] **Step 3: Implement the model**

Parse `Host` lines; take first token as id/name; ignore lines containing `*`; build `Machine`. `EnvironmentContext::default()` = local + parsed from `~/.ssh/config` (best-effort; no I/O in tests).

- [ ] **Step 4: Run tests**

Run: `cargo test -p rally-tui environment`
Expected: PASS.

- [ ] **Step 5: Commit (deferred)**

Per project rule: do not commit until the human validates. Record locally only.

---

### Task 2: Sidebar session + environment sections

**Files:**
- Modify: `crates/rally-tui/src/components/sidebar.rs`
- Test: `crates/rally-tui/tests/sidebar_panel_tests.rs`

**Interfaces:**
- Consumes: `EnvironmentContext`, `SessionContext.sessions` / `session_status`.
- Produces: two new sections in `render_sections`: `environments` (rows `●/○ name`) and `sessions` (rows `●/○/↻ title`), inserted before existing `session` detail section.

- [ ] **Step 1: Write failing render test**

```rust
#[test] fn sidebar_renders_environments_and_sessions() {
    // Seed AppContext with local + "scrap" machine, two sessions.
    // TestBackend 100x30, render Sidebar, assert text contains "local", "scrap", both titles, "environments", "sessions".
}
```

- [ ] **Step 2: Run to verify it fails**

Run: `cargo test -p rally-tui sidebar_panel`
Expected: FAIL (sections missing).

- [ ] **Step 3: Implement sections**

Add `SidebarSection` builds for environments and sessions using `theme` colors; active environment/session marked; reuse existing section rendering. No network calls in render.

- [ ] **Step 4: Run tests**

Run: `cargo test -p rally-tui sidebar_panel`
Expected: PASS.

---

### Task 3: Persistent left panel layout + interaction

**Files:**
- Modify: `crates/rally-tui/src/components/session.rs`
- Modify: `crates/rally-tui/src/app/app.rs` (click handling)
- Test: `crates/rally-tui/tests/panel_layout_tests.rs`

**Interfaces:**
- Consumes: `Sidebar`, `SidebarState`, `EnvironmentContext`, `Router`.
- Produces: left-side persistent panel; `Route::Session` on session click; env switch on env click.

- [ ] **Step 1: Write failing tests**

```rust
#[test] fn panel_toggle_restores_full_width() { /* render with panel hidden, assert main area width == full */ }
#[test] fn click_environment_switches_active() { /* simulate click on env row, assert active env changed, no route change */ }
```

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p rally-tui panel_layout`
Expected: FAIL.

- [ ] **Step 3: Implement layout**

In `SessionView::render`, split horizontally `[Length(SIDEBAR_WIDTH), Min(1)]`, render main content in right chunk, sidebar in left chunk. Keep `SidebarMode::Hide` path rendering main full width.

- [ ] **Step 4: Implement click routing**

Extend `SidebarState` hit areas to identify environment vs session rows; `app.rs` on click: env row → `set_active_machine`, session row → `router.navigate(Route::Session { .. })`.

- [ ] **Step 5: Run tests**

Run: `cargo test -p rally-tui panel_layout`
Expected: PASS.

---

### Task 4: Prefix mode keybindings

**Files:**
- Modify: `crates/rally-tui/src/context/keybind.rs`
- Modify: `crates/rally-tui/src/app/app.rs`
- Test: `crates/rally-tui/tests/prefix_tests.rs`

**Interfaces:**
- Consumes: `KeybindRegistry`, `CommandAction`.
- Produces: `prefix_active: bool` in `App`; new actions `panel.new`, `panel.focus`, `panel.close`, `panel.help`.

- [ ] **Step 1: Write failing test**

```rust
#[test] fn prefix_key_activates_mode() { /* send ctrl+b to App handle_key; assert prefix_active; send 'n' -> new session action dispatched */ }
```

- [ ] **Step 2: Run to verify it fails**

Run: `cargo test -p rally-tui prefix`
Expected: FAIL.

- [ ] **Step 3: Implement prefix handling**

Register `prefix` = `ctrl+b`; when active, next key maps to action; consume the key; Esc cancels. Reuse existing session-new/close/help paths where possible.

- [ ] **Step 4: Run tests**

Run: `cargo test -p rally-tui prefix`
Expected: PASS.

---

### Task 5: Verification and speed check

**Files:**
- None functional; measure and report.

- [ ] **Step 1: Run workspace tests**

Run: `cargo test --workspace`
Expected: all pass.

- [ ] **Step 2: Build release**

Run: `cargo build --release`
Expected: clean.

- [ ] **Step 3: Measure startup**

Run: `time ./target/release/rally tui --help` (or launch in a pty and time to first draw).
Expected: no material regression vs baseline (baseline binary recorded before changes).

- [ ] **Step 4: Report binary path**

Tell the human: `wt/rally/target/release/rally`. Do not commit/push.
