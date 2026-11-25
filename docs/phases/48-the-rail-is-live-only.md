# Phase 48 — the rail is live-only, the stream follows a switch, notifications arrive (fix/fleet-live)

**Done.** Four defects found while using the fleet for real work, ported onto `main` by hand
(`main` and `feat/fleet-session-dir` are siblings from `43e2d86`, so this carries only the fixes,
not the fork content `main` already represents differently).

- **The rail is live-only.** `FleetChat::is_active` no longer takes `open_local`: a chat is on the
  rail while a turn runs (`status.busy`), something waits on the user (`status.attention`), or it
  finished unread (`status.unread`). The old "open in a tab here" clause pinned every chat with a
  tab to the rail forever — the rail was a tab list that never self-cleaned. `unread` is
  `idle > viewed`, so it clears the moment the chat is opened: a finished chat removes itself with
  no special case, and one that finished while the user was away still shows once. Everything
  parked stays reachable through `ctrl+x l`. The signature narrowed with the rule
  (`is_active(&self)`), and the three call sites (the rail, the picker's active count, the remote
  count) were updated. An open tab is explicitly not a reason any more.
- **The empty rail explains itself.** When no machine has a chat, the `agents` heading stays and
  carries one muted `FleetRow::Hint` — `nothing running · ctrl+x l for all chats` — under the
  environments, which stay one row per machine so every machine is still a switch target.
  `FleetRow::Hint(&'static str)` is drawn at the chat-title indent and is never selectable:
  `selectable_rows` names only `Machine`/`Chat`, and every exhaustive `match` on `FleetRow`
  (draw, content width, `fleet_switch`) gained the arm. `sync_fleet_selection` also clamps
  `selected` to the last selectable row, because the rail can shrink under the cursor when a chat
  finishes and is read.
- **A tab's spinner survives an environment switch.** `tab_status` trusted only the in-memory
  `Store::active` map, which `clear_switched_state` empties, so a genuinely running tab in the
  environment we just entered drew the idle dot. One shared predicate, `tabs::is_turn_running`
  (`time.busy > time.idle`), is now the third source of "busy" — OR'd with the live map and
  non-synthetic pending work — for both `tab_status` and the rail's `local_chat`.
- **The event stream follows a switch.** `Client` carries a `tokio::sync::watch::Sender<u64>`
  generation, bumped in `set_endpoint` after the `conn` write guard is dropped (no lock across the
  send). `connect` subscribes *before* the handshake and `select!`s three arms — generation change,
  the idle watchdog, and `stream.next()` — returning the new `Outcome::EndpointChanged` distinct
  from `Ended`. `run` handles it with no backoff, no error status and `attempt = 0`, so a
  deliberate move never flickers the status line into "broken". Without this the socket stayed
  attached to the environment we left and a busy server never tripped the watchdog: no live
  transcript, and the old environment's events applied to the new store. The local-service
  reconnect hook now runs only while the generation still matches the one it resolved for, and a
  resolution that raced a switch is discarded instead of dragging the client back home. The idle
  timeout is factored into `run_with_idle` so tests use a short one; `IDLE_TIMEOUT` stays 45 s.
- **Notifications arrive.** Delivery was OSC 777/9 only, which `st` drops silently, and
  `should_raise` suppressed everything while the window had focus. `desktop()` now spawns
  `notify-send -a rally -u <urgency> <title> <message>` (`critical` for `kind == "error"`, else
  `normal`) and returns whether one launched; OSC is the fallback only when it did not. Guards run
  cheapest-first: `cfg!(test)`, then the `RALLY_NO_DESKTOP_NOTIFY` opt-out (non-empty value, read
  through the pure `is_opt_out_value(Option<&OsStr>)` so it is testable without touching process
  env), then `cfg!(target_os = "macos")`. `is_notification_delivery_suppressed` combines the test
  and env guards because the OSC fallback writes raw fd 1, which libtest does not capture.
  `should_raise(focused, viewing, child, enabled)` is silent only when focused *and* viewing the
  session that just finished; `notify` computes `viewing = session == app.session_id()` from the
  new `session` argument, so a focused window showing another chat still notifies.
- **rust-skills audit.** `mini/marked.rs` hoists five per-cell `Regex::new` into `Lazy` statics
  (`TABLE_ALIGN_EDGES`, `TABLE_ROW_TRAILING_NEWLINE`, `TABLE_ALIGN_RIGHT`, `TABLE_ALIGN_CENTER`,
  `TABLE_ALIGN_LEFT`); `rally-ai`'s `merge_records` loses its dead `defined.len() == 1` branch (two
  identical arms that returned `Some({})` for an empty record where the doc promises `None`);
  `rally-connect` shares one `OnceLock<reqwest::Client>` between `post` and `get`; and the relay
  reply loop fetches `multi::all_devices` once before polling instead of once per ~300 ms tick — a
  hard `?` failure, because no frame can be verified without the relay's keys, with the security
  comment kept (keys come from the device list, never from `frame.from`).

Files: `crates/rally-tui/src/attention.rs` (desktop transport, guards, `should_raise`/`notify`
signatures, tests), `crates/rally-tui/src/app/mod.rs` (four notify call sites pass
`ev.session_id()`), `crates/rally-tui/src/api/mod.rs` (`generation`, `generation_rx`, `set_endpoint`
bump), `crates/rally-tui/src/api/sse.rs` (`Outcome::EndpointChanged`, generation arm,
`run_with_idle`, hook generation gate, tests), `crates/rally-tui/src/app/tabs.rs` (`is_turn_running`,
`is_session_busy`, `tab_status`), `crates/rally-tui/src/app/fleet.rs` (live-only `is_active`,
`FleetRow::Hint`, empty-rail hint, `sync_fleet_selection` clamp, remote alert passes `None`),
`crates/rally-tui/src/app/fleet_tests.rs`, `crates/rally-tui/src/mini/marked.rs`,
`crates/rally-ai/src/json.rs`, `crates/rally-connect/src/client.rs`, `crates/rally-connect/src/chat.rs`,
`PHASES.md`.

Deliberately not ported: `crates/rally-connect/src/http.rs` (`main`'s Phase 45 streaming is newer
and independent), `rally-ai`'s `compile.rs`/`images.rs`, `rally-backend`'s `rally_import.rs`,
`rally-server`/`rally-config`/`serve.rs`/`import.rs` (fork content already represented differently
on `main`), any `ctrl+N` binding (`main` uses `alt+N` because `ctrl+1…9` select local tabs), and the
`docs/COMPATIBILITY.md` / `docs/ENVIRONMENTS.md` fork text.

Tests run (`TMPDIR=/var/tmp/rally-tmp CARGO_TARGET_DIR=$HOME/.cache/rally-target`):
- `cargo test -p rally-tui` — **661 passed, 0 failed, 5 ignored**. The two switch-time tests
  (`a_turn_that_is_running_after_a_switch_keeps_its_spinner_from_the_persisted_pair`,
  `a_finished_turn_is_not_busy_from_the_persisted_pair_after_a_switch`) were added during review to
  cover `tab_status`'s new third source of "busy"; the first was proved to fail with the
  `is_turn_running` disjunct removed and `tabs.rs` restored byte-for-byte afterwards.
- `cargo test -p rally-connect` — **73 passed, 0 failed, 1 ignored**.
- `cargo test -p rally-ai` — **602 passed, 0 failed**.
- `cargo test --workspace --no-fail-fast` — **3374 passed, 5 failed, 14 ignored**. The five are the
  pre-existing `rally-codemode` golden failures this branch did not touch: `math`,
  `sampled_formatting_and_math`, `upstream_2_3_0_executions_replay`,
  `upstream_2_3_1_executions_replay`, `upstream_executions_replay_exactly`. (`main` also carries
  `cli::wizard::tests::upstream_transcripts`; it passes here.)
- NOT committed/pushed — pending human validation.
