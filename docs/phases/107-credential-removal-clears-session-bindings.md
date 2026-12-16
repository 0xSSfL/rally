# Phase 107 — Credential removal clears session bindings

A session's credential assignment is a kv row
(`credential-binding:["<sessionID>","<integrationID>"] = {"id":"cred_...","label":"..."}`,
`Models::account_binding_key`/`bind_account_id`). Removing a credential (logout, the account
manager's delete, `rally auth logout`) deleted the credential row but left every binding that
named it, so the TUI footer kept showing the old account as connected and the next turn failed
with `assigned credential no longer exists`.

## What was done

**Cleanup on removal (root cause).** `DbCredentials::remove` (`crates/rally-core/src/models.rs`)
is the one SQL store behind `credential.remove` (API route → backend → store), and every other
caller goes through it too (CLI logout, MCP OAuth credential replacement, the TUI account
manager). Its existing transaction now also calls `remove_account_bindings`, so no caller can
forget the cleanup:

- a `{id, label}` binding is deleted when its stored id equals the removed credential's id
  (the id is the identity, whatever integration key the row sits under);
- a legacy bare-label binding (or an object without an id) is deleted only for the removed
  credential's own integration and label — a same-named account of another integration is a
  different account;
- the `credential-binding-migration:v1` marker shares the prefix and is left alone.

**Honest display (defence in depth).** `SessionAccount` gains `missing: bool`
(`#[serde(default, skip_serializing_if = "std::ops::Not::not")]`, so the wire schema stays
backward compatible: old servers omit it, old clients ignore it).
`Models::project_account` sets it when the binding resolves to no live credential (the stored
label and `credential_id: None` are kept), and both interfaces render `OpenAI KH (missing)`
instead of a bare label:

- full TUI: the status-line account segment takes the warning color when `missing`
  (`crates/rally-tui/src/app/view.rs`);
- mini: the account segment carries the flag (`AccountLabel`), the statusline policy emits it
  with `Tone::Warning`, and the model label embeds the marked text
  (`crates/rally-tui/src/mini/{types,footer,footer_width,runtime}.rs`, formatter in
  `crates/rally-tui/src/mini/variant.rs`).

## Files changed

- `crates/rally-core/src/models.rs` — `remove_account_bindings` called inside
  `DbCredentials::remove`'s transaction; `project_account` sets `missing`.
- `crates/rally-schema/src/types.rs` — `SessionAccount.missing` (serde default).
- `crates/rally-server/src/generated.rs` — the hand-extended `SessionAccountInfo` wire type
  gains the same field (the account segment is already a hand addition on top of the generated
  API types).
- `crates/rally-tui/src/api/types.rs` — wire `SessionAccount.missing` plus
  `status_label`/`account_status_label` (the one `label (missing)` formatter).
- `crates/rally-tui/src/app/view.rs` — status line marks a missing account in the warning color.
- `crates/rally-tui/src/mini/types.rs` — `AccountLabel { text, missing }`; footer state/patch.
- `crates/rally-tui/src/mini/footer.rs` — `FooterEvent::Account` carries the segment; warning tone
  renders in the footer's warning color.
- `crates/rally-tui/src/mini/footer_width.rs` — `StatusInput.account` is the segment;
  `Tone::Warning` for a missing one.
- `crates/rally-tui/src/mini/runtime.rs` — carries `SessionInfo.account`'s `missing` through
  session load, refresh and switch.
- Tests: `crates/rally-core/tests/credential_binding_cleanup.rs` (new),
  `crates/rally-core/tests/account_binding.rs`, `crates/rally-backend/tests/session_account_projection.rs`,
  `crates/rally-tui/src/app/tests.rs`, `crates/rally-tui/src/mini/footer_account.rs`,
  `crates/rally-tui/src/mini/runtime_order_tests.rs`, `crates/rally-tui/src/mini/footer_width.rs`.

## Tests

New tests:

- `credential_binding_cleanup::removing_a_credential_clears_its_bindings_and_leaves_other_integrations_alone`
  — the id binding and the same-integration legacy label binding are gone; another credential's
  binding, the same label under another integration, and the migration marker stay.
- `account_binding` projection assertions — a live binding has `missing: false` and its id; a
  binding whose credential is gone has `missing: true`, `credential_id: None` and keeps its label.
- `session_account_projection` asserts `missing: true` on the wire for a stale binding.
- `app::tests::status_line_marks_an_account_whose_credential_is_gone` — the full TUI row is
  `... Anthropic Gone (missing)`.
- `mini::footer::account_golden::a_binding_whose_credential_is_gone_is_marked_missing_in_the_warning_tone`
  — the mini statusline shows `OpenAI KH (missing)` in the footer's warning color, not the muted
  one.

Command and results:

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-core -p rally-tui -p rally-server -p rally-backend --no-fail-fast`

- rally-backend: every binary green (23 lib, 35 api +1 ignored, …); `tests/local_providers`
  failed once on an event-order timing assertion, **1/1 passed on re-run**.
- rally-core: 399 lib green; every integration binary green except `tests/local_providers`
  (19/20, one `condition not reached in time`; **20/20 passed on re-run**) and the two known
  flaky team tests (`team_collaboration_runtime`, `team_review_runtime`, coordinator timeouts).
- rally-server: 57 lib + 35 + 8 + 5 + 8 = **113 passed, 0 failed**.
- rally-tui lib: **939 passed, 1 failed, 5 ignored**; the failure is the known
  `app::factory_tests::down_and_up_move_the_selection_and_enter_expands_the_row`.

`cargo build -p rally` — success.
