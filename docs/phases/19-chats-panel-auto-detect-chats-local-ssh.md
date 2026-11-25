# Phase 19 — Chats panel: auto-detect chats (local + SSH), switch between them

**Done.**

- New `src/chat_detect.rs` — discovers opencode chats on a machine:
  `opencode session list --format json` run locally, or over ssh
  (`ssh host "opencode session list --format json"`). Parses `{id, title,
  updated, created, directory}` into `DetectedChat` (unit-tested, incl. a
  real sample).
- `App::detect_chats()` — called on `new_at` (local machines) and when the
  new-session wizard finishes a "connect"; runs detection for every machine,
  adds rally sessions for any opencode chat not already present (idempotent,
  deduped by id), sorts sessions newest-first by `created_at`, and persists
  to `rally.json`.
- Discovered chats have `kind: SessionKind::Chat`, `provider_id: opencode`,
  `machine_id`, `cwd`, `created_at`; `Session::is_chat()` / `chat()` /
  `chat_mut()` exist, and `start_turn` resumes them with `opencode run -s
  <ses-id>`.
- Switch between chats: `tab`/`shift+tab` focus cycling (existing), Enter on a
  focused chat sends the composer as a turn.
- Tests: `cargo test` — 19 passing (14 unit + 4 app + 1 chat), 1 ignored.
- Live check: `opencode session list --format json` in `~/work/personal/rally`
  returned 2 chats (`ses_e07a78671ffeHPR88XMAatWdIu`, `ses_e11fc8611ffeEY777pMBgnW3qw`).
