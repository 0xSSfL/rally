# Phase 100 — A session shows and moves its account

Implements `plan/session-account.md`. A chat now reports which stored account (credential) it spends,
and can be moved to another account of the same provider without editing rally's kv by hand. The
binding is keyed by the credential id, so renaming an account no longer orphans the sessions bound to
it (the `"OpenAI"` label orphans that kept failing with `assigned credential no longer exists`).

## What was done

- **Schema.** `SessionInfo.account: Option<SessionAccount>` (`rally-schema`), JSON name `account`,
  omitted when unbound. `SessionAccount { integration, label, credentialID }`: the live credential
  label when the binding resolves, the stored label and no `credentialID` when it is stale.
- **Bindings key on the id.** rally's kv row is now `{"id": "cred_...", "label": "OpenAI KH"}`.
  `Models::bind_account_id` writes it; `Models::bind_account` (label-based, synchronous) keeps the id
  when the session is already bound to that label and otherwise writes the label alone (the runner's
  failover path has no store listing available synchronously). `bound_credential` resolves **id first,
  label second**; every runner binding write (`router_schedule`, `router_failure`, the preflight,
  `schedule_after_failure`) now goes through `Engine::bind_account_from`, which takes the id from the
  credential list the decision was made from.
- **One-shot migration.** `Models::migrate_account_bindings` rewrites plain-label rows to `{id,label}`
  when the label resolves on the same integration, leaves unresolvable rows untouched and reports them
  (logged at warn), and records a `credential-binding-migration:v1` marker so it runs once. It is
  started from `rally`'s runtime build (`serve`/`mini`), never from a library caller or a test that
  does not open the server.
- **Projection.** `Models::project_account` / `Engine::session_account` fill `SessionInfo.account` via
  `Engine::session_info`; the backend's `session_api` applies it to `session.get`, `session.list`
  (**one credential listing per request, not one per row**), create and fork. The integration comes
  from the session's model (`integrationID ?? providerID`), so a runner-less server cannot map it for
  a configured provider (its error body is unchanged; the key is simply absent).
- **Operation `session.account`.** `POST /api/session/{sessionID}/account` with
  `{"credentialID": "cred_..."}`, added to `assets/openapi.json` (next to `session.view`) and to
  `crates/rally-server/src/generated.rs` (`SessionAccountRequest`, `SessionAccountBody`,
  `SessionAccountInfo` on the wire `SessionInfo`, `Op::SessionAccount`, dispatcher). Validation lives
  in the backend: the credential must belong to the session's provider integration, else
  `400 InvalidRequestError` (`credential ... does not belong to <integration>`); a valid one rewrites
  the binding by id, emits `session.updated`, returns `204`. A session without a model is a `400`.
  The operation table grew from 173 to 174 (`tests/api.rs`).
- **CLI.** `rally auth switch --session <id> [credential]` delegates to `session.account`. The
  credential may be an id or a unique label across the session's integration; no credential opens the
  same picker shape as `auth switch` (labels, `(active)`, id hint). Passing an integration positional
  with `--session` is refused rather than guessed.
- **TUI.**
  - `format_model_label_for` appends the account between the provider and the variant
    (`GPT-5 · OpenAI · OpenAI KH · high`), omitted when unbound; `FooterEvent::Account` carries it,
    `FooterPatch.account: Option<Option<String>>` clears it, and the statusline draws it as its own
    muted segment right after the provider (`GroupId::Account`, optional information that is dropped
    before the model). The account is read from `SessionInfo.account` on session open and re-read on
    `credential.updated` / `credential.switched`.
  - Model picker rows carry the suffix (`· KH`) only when the provider has more than one saved
    connection (`variant::account_suffix`); the catalog reads `credential.list` alongside providers.
  - A "Switch account for this session" command-palette action (shown only when an account exists)
    opens a picker built like `auth switch`: label, `(active)` marker from the store order, the short
    credential id for non-current rows; choosing one calls `session.account`. `session.updated` in the
    TUI's store re-syncs the session row.

## Files changed

| Crate | Files |
|---|---|
| `rally-schema` | `src/types.rs` |
| `rally-storage` | `src/session.rs` (row starts unprojected) |
| `rally-core` | `src/models.rs`, `src/runner.rs`, `tests/account_binding.rs` (new) |
| `rally-server` | `src/generated.rs`, `tests/api.rs`, `assets/openapi.json` |
| `rally-backend` | `src/backend.rs`, `src/sessions.rs`, `src/engine.rs`, `tests/session_account.rs`, `tests/session_account_projection.rs` (new) |
| `rally-tui` | `src/api/mod.rs`, `src/api/types.rs`, `src/store/mod.rs`, `src/mini/{variant,types,catalog,footer,footer_width,panels,runtime}.rs`, `src/mini/footer_account.rs` (new), `src/mini/testdata/footer.json` (palette rows: the new entry) |
| `rally` | `src/cli/spec.rs`, `src/commands/auth.rs`, `src/runtime.rs`, `tests/golden/cli.json`, `tests/golden/parse.json`, `tests/golden.rs` (comment) |

## Tests run

`TMPDIR=/var/tmp/rally-tmp cargo test -p <crate>`:

| Crate | Result |
|---|---|
| rally-schema | 21 passed, 0 failed |
| rally-storage | 52 passed, 0 failed |
| rally-server | 113 passed, 0 failed |
| rally-backend | 153 passed, 0 failed |
| rally-tui | 929 passed, 1 failed — `app::factory_tests::down_and_up_move_the_selection_and_enter_expands_the_row`, also red with this branch's changes stashed (the factory floor renders nothing in this environment) |
| rally | 174 passed, 0 failed |
| rally-core | 711 passed, 1 failed — one team-runtime test per run, alternating between `team_review_runtime` and `team_collaboration_runtime`, both timing/settlement failures |
| `cargo build -p rally` | ok |

New tests:

- `rally-core/tests/account_binding.rs` — a bound account serves the turn, survives a rename (id
  path), a legacy label row resolves, the id wins over a conflicting stored label, `session.account`
  accepts the same integration and the next turn uses it, rejects another integration and leaves the
  binding, the projection prefers the live label (stale ⇒ stored label, no id), the migration rewrites
  resolvable rows, leaves and reports orphans, runs once.
- `rally-backend/tests/session_account.rs` — over the runner: move to another account (`204`, the
  `session.account` projection and `session.list` carry it, the persisted binding matches), another
  integration and an unknown credential are `400 InvalidRequestError`, moving back works.
- `rally-backend/tests/session_account_projection.rs` — a bound session's projection names its stored
  label with no `credentialID` when the binding is stale; unbound sessions carry no `account` key.
- `rally-tui/src/mini/footer_account.rs` — golden footer: bound renders `Model · Provider · Account ·
  variant` with the account dimmed like the provider, unbound renders without it, a clear patch
  rebuilds the label account-less, the account picker lists label/`(active)`/short id, the model suffix
  appears only for >1 connection.
- `rally-tui/src/mini/footer_width.rs` — the account is its own muted segment after the provider and
  never outlives the model at narrow widths.

## Follow-up: the footer kept a stale label (event order)

Verified in a real PTY: the footer rendered `Build · GPT-6.3-Astra OpenAI · high` with no account
while `GET /api/session/{id}` returned `"account": {... "label": "OpenAI KH" ...}`. Cause: the footer
learned the account only from `model_events()`, run on `Msg::Models`; in a real boot the models arrive
before `Msg::Session`, which sets `self.account` without refreshing the label.

- `Runtime::apply_account` emits `FooterEvent::Account` and rebuilds the model label from the current
  model/variant, leaving the model and variant the caller set untouched. `on_session` and
  `on_new_session` call it right after the session's fields (and, for a new session, after its view
  patches), so either message order ends with the account on the label.
- Regression tests: `src/mini/runtime_order_tests.rs` drives the real `Runtime` (fixture in
  `runtime.rs`'s `#[cfg(test)] mod test_support`, with a test-only `headless` flag that stops the
  handlers from spawning background work; not compiled into a build). Cases: models before session,
  session before models, no catalog, unbound and cleared accounts, and `/new` keeping model and
  variant. Removing the two `apply_account()` calls makes all three tests fail; with them they pass.
- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui`: 932 passed, 1 failed (the pre-existing
  `factory_tests::down_and_up_move_the_selection_and_enter_expands_the_row`); goldens unchanged.
  `cargo build --release -p rally` succeeds.

## Follow-up: the full TUI shows and moves the account too

The work above landed the account in the MINI interface. In the full TUI (plain `rally`, the
`shift+tab agents  ctrl+p commands` screen, `crates/rally-tui/src/app/`) the status line still
rendered `agent · model-name provider · variant` with no account, the model picker rows did not say
which account a model would use, and there was no way to move an existing session to another
account. This closes the three gaps; the mini work is untouched.

- **Status line** (`app/view.rs`, `metadata_segs`): the session's account label
  (`SessionInfo.account.label`) renders as its own muted segment after the provider and before the
  variant, dimmed like the provider. The width fallback chain now carries the account as a fourth
  candidate and degrades in order: full provider → short provider → provider gone → account gone,
  with the model truncation fallback always account-less, so the account is never kept at the model
  name's expense.
- **Model picker rows** (`app/commands.rs`, `model_dialog`): a row's label gets ` · <account label>`
  when its provider integration has more than one saved connection (the `variant::account_suffix`
  rule). `App::model_account_suffix` (`app/integration.rs`) reads the integration's `connections`
  (the same data the account manager uses), maps the provider through `ProviderInfo.integrationID`
  and prefers the session's own bound label for that integration over the active (first) one.
- **Switch account for this session** (`app/integration.rs`, `app/commands.rs`, `app/input.rs`): a
  palette entry `session.account` (offered when the provider has several connections or the session
  is bound) opens a select dialog built like the account manager's `manage_select`: credential
  labels, `(active)` on the integration's default, `current` on the session's binding, the
  credential id as the row footer. Choosing a row calls the existing
  `Client::session_account` (`app/api/mod.rs`, already present) and toasts the label; the store
  re-reads the row on `session.updated` (`app/store/mod.rs`).

## Files changed (follow-up)

| Crate | Files |
|---|---|
| `rally-tui` | `src/app/view.rs`, `src/app/commands.rs`, `src/app/integration.rs`, `src/app/input.rs`, `src/app/tests.rs` |

## Tests run (follow-up)

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui`: 936 passed, 2 failed. One is the pre-existing
`app::factory_tests::down_and_up_move_the_selection_and_enter_expands_the_row`; the other,
`app::perf::perf_frame_cost_independent_of_transcript_length` (a 40 ms frame budget), failed only
under the full-suite load and passes alone (`cargo test -p rally-tui perf_frame_cost`: 1 passed).
`cargo build -p rally` succeeds. The built binary was also started in tmux (isolated `HOME`,
`--standalone`) and rendered the full TUI home screen.

New tests in `app/tests.rs` (all five pass):

- `status_line_shows_the_session_account_between_provider_and_variant` — the exact rendered
  metadata rows: unbound `┃  Build · Claude Sonnet 4.5 Anthropic · high`, bound
  `┃  Build · Claude Sonnet 4.5 Anthropic Anthropic KH · high`.
- `status_line_drops_the_account_before_the_model` — at 64 columns
  `┃  Build · Claude Sonnet 4.5 Anthropic KH · high` (provider dropped, account kept); at 56
  columns `┃  Build · Claude Sonnet 4.5 · high` (account dropped, model intact).
- `model_picker_rows_carry_the_account_suffix_only_with_several_connections` — one connection:
  `Claude Sonnet 4.5`; two: `Claude Sonnet 4.5 · Anthropic So`; bound session:
  `Claude Sonnet 4.5 · Anthropic KH`.
- `session_account_dialog_lists_the_integrations_credentials` — the palette entry exists, the
  dialog lists `Anthropic So (active)` / `Anthropic KH` under
  `Select Anthropic account for this session`, escape leaves the session alone.
- `session_account_picker_moves_the_session` (tokio, one-shot mock server) — down + enter sends
  `POST /api/session/ses_test/account` with body `{"credentialID":"cred_kh"}` and toasts the label.
