# Phase 41 — the rail is a live board: active chats, a model subline, a content-fitted width (feat/fleet-session-dir)

**Done.** Three user reports about the left rail, plus the wire field they needed.

- **Only active chats.** The rail listed every chat that had ever existed. A chat is now active
  when a turn is running, something waits on the user (approval or question), it finished and has
  not been read, or it is a local chat open in a tab; everything else is history and is not drawn.
  The rule lives once, in `FleetChat::is_active(&[String])`, and `App::fleet_groups()` applies it —
  `fleet_groups_from()` stays the unfiltered merge, because `remote_alerts()` diffs consecutive
  snapshots and must still see the poll where a chat stops being active. A machine with no active
  chat gets no `AgentMachine` header; with nothing active anywhere the `agents` heading is omitted
  too (a machine that failed still keeps its row with its reason), and the `environments` list
  always stays. The picker keeps the machine's real total and appends the active count
  (`online · 12 chats · 3 active`).
- **The model and cost moved under the chat.** `FleetRow::ChatMeta(usize, usize)` is emitted right
  after each `Chat` row (only when there is a model or a cost), drawn indented to the title's
  column and muted, and never selectable or a mouse hit target — `selectable_rows` only accepts
  `Machine`/`Chat`, so `fleet_move`/`fleet_open`/`fleet_switch`/`sync_fleet_selection` and the
  draw's selection arithmetic needed no change. `SUFFIX_MIN_TITLE` and the right-aligned suffix are
  gone.
- **The width fits the content.** `FleetRow`-driven `fleet_content_width()` measures the longest
  visible line (machine names, headings, titles, model sublines) plus margins; `App::rail_width()`
  returns `clamp_rail(that.max(22))` while `rail_auto` is on, else the dragged `rail_pref`. It is
  computed from the content, never from the drawn frame, so it cannot oscillate. Dragging the
  handle sets `rail_auto = false` and stores the width; double-clicking the handle returns to auto.
  `verticalTabsWidthAuto` is persisted beside `verticalTabsWidth` in the `layout` keyed store (an
  older store without it, holding a non-default width, loads as manual). The 74-column gate is
  unchanged: below it the rail stays hidden rather than crowding the transcript, and
  `clamp_rail` keeps `SESSION_CONTENT_MIN_WIDTH` whenever the rail is drawn.
- **`viewed` on the wire.** The `chat.fleet` responder now sends `"viewed": time.viewed.unwrap_or(0)`
  inside `time` (additive; number-not-null like `busy`/`idle`), and `remote_status()` uses the same
  `idle > viewed` rule as `local_chat()` — previously every finished remote turn was unread forever,
  so nothing would ever leave a remote machine's rail. A peer older than the field sends no `viewed`;
  that deserialises to `None` and is deliberately read as "cannot tell", i.e. unread/active, so a
  finished chat does not vanish because the peer is old.

Files: `crates/rally-tui/src/app/fleet.rs` (`FleetChat::is_active`, `FleetRow::ChatMeta`,
`fleet_rows`, `fleet_content_width`, `remote_status`, `App::fleet_groups`, `open_env_picker`,
`draw_fleet_rail`), `crates/rally-tui/src/app/tabs.rs` (`rail_width`, `fleet_auto_width`,
`save_rail_width`, the rail resize/double-click), `crates/rally-tui/src/app/mod.rs` (`rail_auto`,
loading `verticalTabsWidthAuto`), `crates/rally-connect/src/chat.rs` (`ChatOp::Fleet` responder),
`crates/rally-tui/src/app/fleet_tests.rs`, `docs/FLEET.md`, `docs/ENVIRONMENTS.md`.

Tests: all in `crates/rally-tui/src/app/fleet_tests.rs` unless noted.
- Updated: `the_rail_shows_local_first_then_every_machine_and_the_picker_lists_them_all` (expects
  the `ChatMeta` rows, the 6 selectable rows), `the_picker_counts_the_same_chats_the_rail_shows`
  (`3 chats · 1 active`), `arrows_move_through_environments_and_chats_and_skip_headings`,
  `a_store_session_without_a_tab_is_listed_and_can_be_opened`,
  `after_switching_the_rail_*`, `the_wire_reply_parses_leniently` fixtures (idle sessions now
  carry `viewed`).
- New: `only_active_chats_are_on_the_rail`, `the_rail_never_shows_an_empty_agents_section`,
  `the_model_subline_is_under_the_title_and_never_selectable`,
  `the_rail_width_fits_the_content_and_is_clamped`,
  `a_remote_chat_is_unread_only_while_viewed_lags_idle`.

Tests run (`TMPDIR=/var/tmp/rally-tmp CARGO_TARGET_DIR=$HOME/.cache/rally-target`):
- `cargo test -p rally-tui --lib -- fleet` — **39 passed**, 0 failed.
- `cargo test -p rally-tui --lib` — **612 passed**, 1 failed, 5 ignored. The one failure,
  `app::perf::perf_frame_cost_independent_of_transcript_length` (a timing budget: 67 ms against
  40 ms), is a load-dependent flake in an unrelated benchmark-style test — it passes when run
  alone (`cargo test -p rally-tui --lib -- app::perf` — 2 passed, 5 ignored) and touches no code
  from this phase.
- `cargo test -p rally-connect --lib` — **68 passed**, 0 failed.
- `cargo check -p rally-tui --lib --tests` — no warnings from `fleet.rs`, `tabs.rs`, `app/mod.rs`
  or `fleet_tests.rs`.
- NOT committed/pushed — pending human validation.
