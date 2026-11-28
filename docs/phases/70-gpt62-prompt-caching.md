# Phase 70 — GPT-6.2 prompt caching on every Responses route

Port of upstream v2.3.2's fix (#64542 `7ca7b3feba`, #64544 `de291ab7b1`). GPT-6.2 models do not
cache a system prompt sent in the Responses top-level `instructions` field, so every step re-billed
it as uncached input. The system prompt now leads `input` as a developer message on every Responses
route, including compaction, so the prefix cached by a normal step is the one `/responses/compact`
reads.

## What changed

- `crates/rally-ai/src/protocols/open_responses.rs` — `lower_conversation` prepends
  `{"type":"message","role":"developer","content": <system text>}` to `input` and no longer emits a
  top-level `instructions` key. When a request replays a native compaction, exactly one leading
  developer message that duplicates the newly prepended system prompt is dropped; other system
  messages and all non-Responses protocols are untouched.
- `crates/rally-core/src/history.rs` — doc-only note that native-window decoding stays
  protocol-neutral; the developer echo is handled in the Responses lowering, not in shared history.
- `crates/rally-ai/tests/gpt62_caching.rs` (new) — focused tests: all ten Responses routes (OpenAI,
  Zen, Copilot, Azure, OpenRouter, xAI, Alibaba, Meta, DigitalOcean, Venice) lead with the developer
  message; the compaction request shares the same prefix; a echoed developer message is dropped only
  when a compaction is replayed; Chat Completions and Anthropic Messages keep their own system shape.
- `crates/rally-ai/tests/responses.rs`, 10 recorded Responses fixtures — expected request bodies
  updated from `instructions` to a leading developer message.
- `crates/rally-core/tests/history.rs` — a Responses window drops the one echoed developer message;
  a non-Responses native window keeps its own system message.

## Tests

- `cargo test -p rally-ai` — full crate suite passed, including the four new focused tests.
- `cargo test -p rally-core --test history` — 13 passed.
- `cargo check -p rally-ai -p rally-core` — clean.

All runs used `CARGO_BUILD_JOBS=2` and `TMPDIR=/var/tmp/rally-tmp`.
