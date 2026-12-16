# Plan — show and move the account a session uses

## Problem

Four separate confusions collapsed into one: **a chat never says which account is
spending it, and you cannot move it to another account from the app.**

- The model picker lists `openai/gpt-6.3-astra` once. The account is chosen
  silently per session (`rally-core` `account_binding`), and is only visible via
  `rally auth list` (which shows the integration default, not the session's).
- `rally auth switch openai KH` changes the *default for new chats*. It does not
  move an existing chat. `kept.works` stayed on `OpenAI So` through every
  "Switched model to …" until its `credential-binding` row was edited by hand.
- The binding stores the credential **label** (`"OpenAI So"`). Renaming an
  account therefore orphans every session bound to it:
  `assigned credential no longer exists` (`rally-core/src/models.rs:1016`).
  This is what happened when the account row was relabelled and 19 sessions kept
  the old bare `"OpenAI"` label.

## Design

### 1. Session carries its account

`SessionInfo` (`crates/rally-schema/src/types.rs`) gains:

```rust
#[serde(rename = "account", skip_serializing_if = "Option::is_none")]
pub account: Option<SessionAccount>,
```

```rust
pub struct SessionAccount {
    /// Integration the credential belongs to (`openai`, `anthropic`, ...).
    pub integration: String,
    /// Human-facing account name, the credential label (`OpenAI KH`).
    pub label: String,
    /// Stable credential id (`cred_...`) — the identity that must never change.
    pub credential_id: Option<String>,
}
```

It is projected from the session's current binding at read time
(`rally-core` already has `account_binding`); the label is resolved to the live
`ConnectionInfo` so a stale binding reports `Some` with the raw stored label and
no `credential_id` rather than silently vanishing.

### 2. Bindings key on the credential id, label is a fallback

Add `bind_account_id(session, integration, credential_id, label)` and make
`bound_credential` resolve in this order:

1. credential id from the binding (preferred, survives renames);
2. label (legacy rows written before this change).

`bind_account` keeps writing both — `{"id": "cred_...", "label": "OpenAI KH"}` —
so a downgrade still reads the label. A one-shot migration on first open rewrites
plain-string bindings to the `{id,label}` form when the label resolves, and leaves
`"OpenAI"`-style orphans alone (reported, not deleted) so the user can decide.

### 3. Move this session to another account

New server operation `session.account` (`POST /api/session/{sessionID}/account`):

- body `{ "credentialID": "cred_..." }`;
- validates the credential belongs to the session's current provider integration;
- rewrites the binding by id, emits `session.updated`;
- returns `204`.

TUI: a footer/menu action `Switch account for this session` listing the
integration's saved connections (`label`, `(active)` marker, `cred_...` short id),
identical picker to `rally auth switch` but scoped to the open session.

CLI: `rally auth switch --session <id>` delegates to the same backend operation,
so it is scriptable and testable without the TUI.

### 4. The footer shows it

`format_model_label` (`crates/rally-tui/src/mini/variant.rs:17`) already renders
`{model} · {provider} · {variant}`. Extend with the session account:

```
GPT-6.3-Astra · OpenAI KH · high
             ^^^^^^^^^ account label, omitted when the session is unbound
```

Account text is dimmed (same style as the provider segment). The picker rows for
models gain a trailing `· KH` / `· So` when the provider has more than one saved
connection, so the account is visible **before** choosing — the original request.

## Tests

- `rally-core`: binding survives a label rename (id path), legacy string binding
  still resolves, `bound_credential` order (id → label), migration rewrites
  resolvable rows and leaves orphans.
- `rally-core`: `session.account` rejects a credential from another integration,
  accepts one from the same, and the next turn uses it.
- `rally-tui`: golden footer — bound session renders the label, unbound renders
  without it, multi-connection picker shows the suffix.
- Whole suite: `TMPDIR=/var/tmp/rally-tmp cargo test --workspace`.

## Files

| Crate | Files |
|---|---|
| `rally-schema` | `src/types.rs` |
| `rally-core` | `src/models.rs`, `src/runner.rs` (binding writes), new migration |
| `rally-server` | `src/rally_api.rs`, `crates/rally-server/src/generated.rs` (operation) |
| `rally-tui` | `src/mini/variant.rs`, `src/mini/footer*.rs`, `src/state` picker |
| `rally` (CLI) | `src/commands/auth.rs` (`--session`) |
| docs | `docs/phases/NN-session-shows-and-moves-its-account.md` |
