# Phase 67 — the rail shows spend, and the terminal keys stop colliding

**Done.** Two reports that arrived together: the left rail repeats the model under every chat, and
two different keys both open a terminal.

## The rail's second line

`fleet_suffix` built `model · $cost` and `fleet_rows` gave it a `FleetRow::ChatMeta` row of its own
under each chat title. A rail of chats running the same model repeated one string down the whole
panel — in the screenshot the user sent, `deepseek-v4.1-flash-free` appeared under all three — and it
read as noise.

- The subline now carries **only the spend**: `locale::usd(chat.cost)` when `cost > 0.0`, empty
  otherwise. A chat that has spent nothing draws **no second line at all**, which is the common case
  and every chat on a free model.
- `FleetRow::ChatMeta` and all its plumbing stay; it still carries the spend for chats that spent.
- `FleetChat::model` is untouched and still read, exactly once, in the remote-chat detail dialog
  (`open_remote_chat`). The model is visible where it belongs, not repeated under every row.
- **The rail got narrower: 37 → 23 columns** on the standard three-chat fixture. The long model id
  plus `$0.42` was what set the width, so dropping it gives ~14 columns back to the chat.
  `fleet_content_width` still measures the same `ChatMeta` rows through `fleet_suffix`, so it always
  measures what is drawn; a wide title still widens the rail, and the 22-column floor holds.

Tests: `no_chat_draws_its_model_name_in_the_rail` is the user's complaint as a test. It forces the
rail to 72 columns — wide enough that a model id would genuinely fit — so it cannot pass by clipping.
`a_chat_with_no_spend_line_is_still_reachable_by_keys_and_click` covers the real risk: dropping the
row shifts every later row's index, so every chat must still be reachable by the arrow keys and by a
click. `the_rail_width_fits_the_content_and_is_clamped` needed a genuinely wide fixture, because a
plain fleet is now narrower than the clamp.

## The terminal keys

`<leader>shift+t` (toggle) and `<leader>down` (select) both ended up opening a terminal, and
`<leader>down` — the natural "next" arrow — was spent on it.

| Key | Now |
|---|---|
| `<leader>t` | `terminal.toggle` — open the terminal |
| `<leader>shift+t` | `terminal.select` — always the picker |
| `<leader>down` | `variant.cycle` — cycle reasoning effort |
| `<leader>up` | `terminal.close` — unchanged |
| `ctrl+t` | `variant.cycle` — second binding, unchanged |
| — | `variant.list` is keyless; still `/variants` and the palette |

- **`terminal.toggle` no longer opens blindly.** No terminal opens one; one terminal with the pane
  closed offers it back; two or more shows the picker; an open *and focused* pane closes. The picker
  body was extracted into `open_terminal_picker()` and is shared with `terminal.select`, so there is
  one picker rather than two.
- **`<leader>down` with no variants** toasts "No variants available" instead of returning silently.

Files changed:

- `crates/rally-tui/src/app/fleet.rs` — `fleet_suffix`, and the comments that described a model line.
- `crates/rally-tui/src/app/fleet_tests.rs` — the rail tests above.
- `crates/rally-tui/src/keymap/defs.rs` — the four bindings and why.
- `crates/rally-tui/src/app/commands.rs` — the toggle's new behaviour, the shared picker, the toast.
- `crates/rally-tui/src/app/prefix_tests.rs` — the binding tables, and 6 tests for the new keys.
- `crates/rally-tui/src/mini/footer.rs` — the `variant.cycle` hint uses the primary key, so a
  two-key binding does not render "ctrl+t, ctrl+x ↓" into a one-key-wide panel.
- `docs/KEYMAP.md` — the shipped map.

Tests run:

- `cargo test -p rally-tui --lib` — **749 passed, 0 failed, 5 ignored** (this run includes the
  next phase's work; this phase alone reported 741 passed with the one wall-clock perf failure,
  which passed on a quieter re-run).
- `cargo test -p rally-tui --lib fleet` — **78 passed, 0 failed**, run independently.
- Load-bearing: reverting `defs.rs` fails 7 of the new binding tests (`<leader>t` resolved to
  `variant.list` and opened the *variant* picker), while `<leader>up` correctly still passed because
  it never changed.

## Two stale tables found, both left alone

- `docs/spec/07-tui.md` lists the old keys, but it is a verbatim record of upstream's keymap whose
  rows cite upstream's `keybind.ts` line numbers. Correcting it would falsify the citation.
- `crates/rally-config/src/cli/keybind.rs` has a second defaults table that still says
  `terminal.select: "<leader>down"`. It is a verbatim port of upstream's `keybind.ts` (its own header
  says so) and already disagreed with `defs.rs` before this change — `help.show` is `"none"` there
  and `<leader>?` in the TUI. It is **not** the TUI's source of truth: `Keybinds::new` builds from
  `rally-tui`'s own `defs::DEFINITIONS`, and the `rally-config` table is only reached by override
  decoding and the v1 migration. No `keybinds` block exists in the user's `cli.json`. So the new
  keys are live; that table documents upstream, like `docs/spec/07-tui.md`.
