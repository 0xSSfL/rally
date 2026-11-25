# Phase 54 — a remote chat keeps its model choice local (feat/remote-model)

**Done.** Phase C of the control-plane design (`plan/control-plane/README.md`). `switch_model`
persists `ModelSelected` on the **server's** session row (`POST /api/session/{id}/model`), so a
chat's model followed *the last PC that touched it*: a chat pinned to `hms1` at home hard-errored at
work with `ModelError::Unavailable`.

- **The predicate already existed and was reused, not reinvented.** `App::on_this_machine` is
  `opts.local_server && fleet.env.is_none()` (`crates/rally-tui/src/app/mod.rs:639`, read-only for
  this phase). Neither half alone is enough: `local_server` is the *launch* flag and stays `true`
  after a rail switch, and `fleet.env.is_none()` is also true under `--server http://other`, which
  is remote without ever switching.
- **One send-site was ours.** `submit` (`crates/rally-tui/src/app/input.rs`) switched the model
  before sending a prompt when the session's model differed. It now reads the predicate **before**
  building the `async move` future and captures it as a plain `bool` (`persist_model`), because the
  closure captures the client `c`, not `self`. When `!on_this_machine()` the switch is skipped
  entirely; on this machine the path is byte-identical to before.
- **The choice still drives the turn.** The picker already recorded it via `set_model` →
  `model_selection` keyed `{session}:{agent}` (`mod.rs:286`, `:783`), and `current_model` reads that
  key first (`:747`), so skipping the send does not make the local pick inert.
- **Why never send, not "fall back on the server's model".** The plan's tradeoff §1 accepts one
  keystroke to re-pick; silently rewriting the server's row is worse, because the next PC to open
  the chat would inherit a choice made somewhere else — which is exactly the bug being fixed.
  A remote session whose server-side model differs is left alone even though the server *could*
  have used it.
- **`mini/runtime.rs` needed no change.** `TurnContext::send_prompt` (`mini/runtime.rs:1716`) also
  calls `switch_model`, but the mini runtime has no notion of a remote session: it never reads
  `fleet` (0 occurrences of `fleet`/`switch_env` in `mini/`), keeps its model in the struct's own
  `self.model` rather than `model_selection`, and — the decisive part — implements exactly one hot
  path, the local agent loop. `rally mini` reaches a peer only as an explicit `--server <url>` /
  `--standalone` launch, and it has no rail, so no environment switch can happen under it. Its
  `switch_model` is therefore always a local-server switch, and guarding it would have silently
  disabled the model footer for a user running mini against their own server. Left alone
  deliberately, not by omission.
- **`commands.rs:573` (`session.compact`) is a known remaining send-site**, deliberately untouched
  here: that file belongs to the Phase B subagent. Compacting sets the current model and then
  compacts; for a remote session it still POSTs `/model`. Left for the orchestrator to route.

Files changed:

- `crates/rally-tui/src/app/input.rs` — `persist_model` captured before the `async move` (one new
  binding and one new condition on the existing `switch_model` arm), plus a new
  `remote_model_tests` module with 4 tests.
- `crates/rally-tui/src/app/catchup225_tests.rs` — the existing request-log harness (`Log`,
  `serve`, `flow`, `Handler`) made `pub(super)` so it can be reused instead of duplicated, and
  `Log::bodies(call)` added to assert on request bodies.
- `docs/phases/53-a-remote-chat-keeps-its-model-choice-local.md` — this file.

`PHASES.md` is intentionally not touched in this branch (the orchestrator writes the index rows
after both Phase B and this branch land).

Tests added (`crates/rally-tui/src/app/input.rs`, `mod remote_model_tests`; each asserts on the
server's request log, which the harness records):

- `a_remote_session_keeps_its_model_choice_local` — `--server` (`local_server = false`): a prompt
  goes out and the **only** request made is `POST /api/session/{id}/prompt`; no
  `POST /api/session/{id}/model`. `current_model()` still returns the locally picked model.
- `a_switched_environment_is_remote_even_though_local_server_stayed_true` — `local_server = true`
  **and** `fleet.env = Some("scraping")`: the launch flag is stale, `on_this_machine()` is false,
  and no model switch is sent. Pins the second half of the predicate.
- `a_local_session_still_persists_its_model_switch` — `local_server = true`, no switch: asserts the
  model body exactly (`{"model":{"providerID":"openai","id":"gpt-5"}}`), so the remote rule cannot
  leak into the local case.
- `two_pcs_choosing_different_models_leave_the_server_untouched` — two `App`s over one remote
  session picking `gpt-5` and `o3`: both prompt, neither sends `/model`, and the two picks stay
  apart on their own sides.

The tests were confirmed to bite: with the guard temporarily replaced by `persist_model = true`,
all three remote tests fail with `["POST /api/session/ses_test/model", "POST
/api/session/ses_test/prompt"]` in the log and the local test still passes. The guard was restored
before the suite run below.

Tests run:

- `cargo test -p rally-tui --lib` — **689 passed, 0 failed, 5 ignored** (685 before this branch:
  +4). `app::perf::perf_frame_cost_independent_of_transcript_length` did not flake this run.
- `cargo check --all-targets` — clean.

Nothing pushed and no PR opened — pending human validation.
