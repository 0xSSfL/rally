# Phase 15 — Chat orchestration loop (opencode turns)

**Done.**

- `src/chat.rs` — rally-style process-per-turn: `opencode run -s <ses-id>
  -m <model> <message>`, streamed chunks, session id for resume.
- `SessionRuntime::Chat` + `ChatState` (transcript, `reply`, `busy`, `rx`);
  `Session::is_chat()` / `chat()` / `chat_mut()`.
- `App::send_chat_message(i, msg)`; Enter in a chat composer sends a turn
  (busy flag gates repeats); Backspace/Char composer edits only chat sessions.
- `App::update()` drains the turn channel: token → `reply`, `Done` → push
  assistant message + status Idle, `Failed` → system error + status Failed.
- New session ids are `ses_*` so they can be passed to `opencode run -s`.
- `tests/chat_tests.rs` — 1 live turn test (verified: turn runs and drains;
  model may be unavailable in this environment, the loop is what is asserted).
- Tests: `cargo test` — 36 passing, 1 ignored (real opencode smoke).
- Live check: `opencode run` exits 0/1 as expected; `opencode models` returned
  17 models earlier (catalog smoke).
