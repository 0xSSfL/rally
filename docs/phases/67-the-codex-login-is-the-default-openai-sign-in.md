# Phase 67 — the Codex login is the default OpenAI sign-in

Picking the first row of the OpenAI sign-in list — labelled plainly **"Sign in with ChatGPT"** —
ran OpenAI's third-party *token sharing* flow. That flow shows an app-authorization consent screen
and names the agent **"OpenCode"**, because it exists to register a third-party agent against the
user's ChatGPT account. Correct for what it does; not what a user who asked to "sign in with
ChatGPT" expects, and not what the Codex app does.

The Codex browser login already behaved exactly like `codex login`: a plain browser sign-in on
`localhost:1455` with no app-authorization step. It was registered second and labelled
**"Codex browser (legacy)"**, which misdescribed it — it is the current Codex flow, not a legacy one.

So the fix is a reorder and a relabel. Nothing about the OAuth flows themselves changed.

## What changed

**Order.** `openai` methods are now `chatgpt-browser`, `chatgpt-token-sharing`, `chatgpt-headless`.
Registration order is plugin order (`register_oauth` appends), and the chatgpt plugin registers
`chatgpt-token-sharing` first, so the order could not be fixed by moving a registration call:
moving `CodexBrowser` earlier would still leave token sharing ahead of it only if the chatgpt
plugin's slot moved too, and that slot belongs to a different plugin.

New `Integrations::reorder_oauth_methods(integration_id, order)` in
`crates/rally-ai/src/credentials/integration.rs` permutes **only the `Method::Oauth` entries of one
integration**, in place. Non-OAuth methods (`key`, `env`, `external`, `command`) keep their exact
slots, and OAuth methods not named in `order` keep their relative order after the named ones
(stable sort, unlisted rank `usize::MAX`). Called once at the end of `register_oauth`, scoped to
`"openai"` by id, so no other integration's order can move — the existing
`matches_upstream_registrations` test still passes for `github-copilot`, `amazon-bedrock`, `exa`
and `opencode`.

**Labels.** All three now say what they actually do:

| id | before | after |
|---|---|---|
| `chatgpt-browser` | `Codex browser (legacy)` | `Sign in with ChatGPT (Codex login)` |
| `chatgpt-token-sharing` | `Sign in with ChatGPT` | `Sign in with ChatGPT (API access — authorizes rally as an app)` |
| `chatgpt-headless` | `Codex device code (legacy)` | `Sign in with ChatGPT (device code)` |

The "already in use" error copy in `codex.rs` referenced the removed `Codex device code (legacy)`
label and now says "choose the device code sign-in".

**Deliberately not changed** (each was considered and left alone):

- `AGENT_NAME = "OpenCode"` / `agent_name_hint`. Still wrong, still out of scope here: it only
  affects the token-sharing consent page, which is no longer the default path.
- `originator=opencode` in the Codex authorize URL and the `originator: opencode` request header.
  The header is load-bearing for Codex model eligibility; changing it needs a real sign-in to
  validate, which a test suite cannot do.
- The token-sharing method itself. It stays, clearly labelled, because it is the only way to use
  `api.openai.com` with a ChatGPT plan rather than the Codex backend.

## Files changed

- `crates/rally-ai/src/credentials/integration.rs` — `reorder_oauth_methods`
- `crates/rally-core/src/integrations.rs` — the call, its comment, and the `openai` assertion
- `crates/rally-ai/src/credentials/flows/codex.rs` — two labels, one error string
- `crates/rally-ai/src/credentials/flows/chatgpt.rs` — `LABEL`
- `docs/spec/05-ai-providers.md` — the three label strings (nothing else on those lines)

## Tests

`TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast`, rebased onto `main` at
`f89cb75`:

| Target | Result |
|---|---|
| `rally-core`, `rally-ai` | all pass (1188), incl. `matches_upstream_registrations` |
| `rally-tui` | 719 pass, 1 fail, 5 ignored |
| `rally` (bin) | 123 pass, 1 fail |
| `rally-codemode` (`stdlib_number`) | 1 pass, 2 fail |
| `rally-codemode` (`upstream_replay`) | 3 fail |

**Every failure is pre-existing on `main` and unrelated to this change.** Each was reproduced on a
clean `main` checkout (`f89cb75`) with none of these edits present:

- `commands::tests::the_turn_offer_does_not_carry_a_definition_the_peer_must_refuse`
  (`crates/rally/src/commands/mod.rs:1446`) — fails on `main`. Arrived with `47d252c`
  (provider-carry). The test writes provider keys under `"options"`, while `schema::Provider`
  decodes `settings`; `refusal_reason` therefore never sees the loopback `baseURL`/`env`/`canonical`
  it is meant to refuse, so `provider_definition` returns `Some` where the test asserts `None`.
  A real bug on `main`, not a flaky test.
- `rally-codemode` `stdlib_number` — 2 failures on `main`; numeric formatting/coercion cases differ
  from the expected JSON.
- `rally-codemode` `upstream_replay` — 3 failures on `main`; replay mismatches against the recorded
  upstream executions.
- `rally-tui` `app::perf::perf_frame_cost_independent_of_transcript_length` — failed in the full
  workspace run under load, passes in isolation on both `main` and this branch. Load-sensitive
  timing assertion, not a regression.

The change itself adds no test failures: no failing target touches the integration, OAuth or label
code.
