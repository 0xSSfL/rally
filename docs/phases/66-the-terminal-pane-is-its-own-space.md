# Phase 66 — the terminal pane is its own space for paste and for keys

**Done.** Same report as Phase 65, one layer down: "when i open like a terminal it should be a
different space i can work on it, don't paste text and it's pasted in the rally chat", and "the
select text in the terminal with ctrl+x / normally it should be like when the cursor exists — for
example i run this key in the terminal so it should run in the terminal, if in the chat in the chat."
Selection was one way the pane leaked into the chat; input was the other two.

- **A paste went to the chat composer, never to the pane.** `App::paste` checked dialogs, then the
  form, then `prompt_active()` — which excludes a focused *panel* (`panel_has_focus()`) but not a
  focused terminal — and then wrote to `self.editor`. So with the terminal focused and the cursor
  sitting in a shell, pasted text landed in the composer. `on_key` had routed keys to the terminal
  since the pane existed; the paste event never did.
- **One guard now decides both.** `App::terminal_focused()` is `right_focus && dialogs.is_empty() &&
  terminal_visible().is_some()`, and both `terminal_key` and the new paste branch use it, so keys
  and paste cannot disagree about who owns the input. A dialog stays modal and keeps the paste.
- **Paste is delivered through `TermState::input`,** the same path keys take, so the not-yet-restored
  `pending` queue and the interaction-frame framing keep working. The text is ANSI-stripped and its
  `\r\n`/`\r` normalised to `\n` exactly as the composer does, but it is otherwise byte-faithful:
  `paste_files` is not consulted (a path pasted into a program stays a path) and newlines are not
  collapsed.
- **Bracketed paste is respected.** `paste_payload(text, bracketed)` wraps the text in
  `\x1b[200~` … `\x1b[201~` only when the program asked for it
  (`vt100`'s `screen().bracketed_paste()`); otherwise the bytes go raw. A program that requested
  bracketed paste gets it, and one that did not is not confused by the wrappers.
- **`ctrl+x` reaches a focused terminal.** `terminal_key` deliberately returned `false` for the
  leader so `<leader>q` could still quit from the pane. That made the pane unusable for the many
  programs that bind `ctrl+x` themselves. The decision, taken with the human, is that a focused pane
  owns every key: the `is_leader(s)` exclusion is gone and `!self.pending_keys.is_empty()` is kept
  verbatim, so a half-typed rally sequence still finishes in the app and its first key is never typed
  into the pane. The trade-off is accepted and stated in the doc comment — `<leader>q` and the other
  leader bindings stop firing while the terminal has focus; focus the chat first.
- `encode_key` needed no change: it already maps `ctrl`+letter to the control byte (`ctrl+x` →
  `\x18`). An assertion pins that rather than a one-off case being added.

Files changed:

- `crates/rally-tui/src/app/input.rs` — the terminal branch in `App::paste`, before the composer
  path, with the reasoning for what is and is not done to the text.
- `crates/rally-tui/src/app/terminal.rs` — `paste_payload`, `App::terminal_focused`, the `terminal_key`
  guard change and its doc comment, and the tests.

Tests run:

- `cargo test -p rally-tui --lib` — **723 passed, 0 failed, 5 ignored**. The timing benchmark passed
  on this run, so no caveat applies.
- Seven new tests: `a_paste_payload_wraps_only_when_the_program_asked` (helper, both modes, newlines
  preserved), `a_paste_with_the_terminal_focused_goes_to_the_pane_not_the_composer` (the composer is
  untouched and the bytes are queued on the pane),
  `a_focused_terminal_gets_the_bracketed_paste_it_asked_for` (raw → `\x1b[?2004h` → wrapped →
  `\x1b[?2004l` → raw), `a_paste_without_the_terminal_focused_still_reaches_the_composer` (the
  regression guard), `a_dialog_over_a_focused_terminal_still_takes_the_paste` (dialogs stay modal),
  `ctrl_x_reaches_the_focused_terminal_instead_of_the_leader`, and
  `ctrl_x_without_the_terminal_focused_is_still_the_leader`. The last pair is the point: the two
  contexts are distinguished, rather than both flipping together.
- Load-bearing, both experiments reverted afterwards: restoring `if self.keybinds.is_leader(s) || …`
  fails exactly `ctrl_x_reaches_the_focused_terminal_instead_of_the_leader`; removing the terminal
  branch from `paste` fails exactly
  `a_paste_with_the_terminal_focused_goes_to_the_pane_not_the_composer` and
  `a_focused_terminal_gets_the_bracketed_paste_it_asked_for`.
