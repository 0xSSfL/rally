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
- **The same bool guards the create body too.** `submit` also *creates* the session when none is
  selected (`created` is true whenever `session_id()` is `None` — a prompt typed on Home). That path
  wrote `body["model"]` onto `POST /api/session`, which pinned a **brand-new** remote chat to this
  PC's model — the same bug one step earlier. It is now guarded by the same `persist_model` bool,
  with no second predicate. Missing this the first time was exactly the failure mode the plan warns
  about: the switch path was fixed, and the write that happens *before* any switch was not.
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

## The two temporary divergences this creates (expected, closed by Phase A)

Stopping the write means the peer's session row is no longer the same as this PC's pick. Two
consequences follow, both deliberate and both temporary. They are recorded here so the next person
does not read them as bugs.

**1. A brand-new remote chat runs on the peer's default model for its first turn.** With no `model`
in the create body, the row has none, so `resolve_for_session` (`rally-core/src/models.rs:988-992`)
takes its documented fallback: the *peer's* configured model when the catalog has it enabled, else
`catalog.select(None)` — its first available text model. The chat therefore starts on whatever
`scraping` (or whichever machine) is configured for, not on the model the picker shows.

*Surfaced or not:* **not surfaced, deliberately.** A toast was the obvious channel and it is the
wrong one here: this is a standing condition, not an event, so it would fire on every new remote
chat for as long as Phase A is unlanded — a permanent nag for a known temporary state. It would
also have to be emitted from `submit`, which the shared `app()` test helper exercises with
`local_server` left at its `false` default (every test app is "remote"), so a toast there would
leak into unrelated tests' toast assertions. What the user *does* still see is the truth about
their own choice: the prompt footer renders `current_model()` (`view.rs:306`), i.e. this PC's pick,
and the assistant message the peer returns carries the model that actually ran in its own
`model` field. So the divergence is visible in the transcript rather than announced by a toast. I
judged that cheaper and less noisy than a nag; if it should be explicit, the right place is the
first-turn notice of Phase A, not here.

**2. A remote turn executes the peer's model while the picker shows this PC's pick.**
`SessionPromptBody` (`rally-server/src/generated.rs:12196`) has **no** model field, and
`runner.rs:762` resolves the turn from the server's `sel.session.model`. With Phase C no longer
writing that row, an existing remote chat keeps whatever model the row last held — written by some
other PC before this change, or by the peer itself — while the picker and footer show this PC's
choice. The turn runs on the server's model, not the one on screen.

This is not fixable at this layer without a wire change, and a wire field is explicitly out of
scope: carrying the choice per turn is Phase A1/A2's job (`chat.turn`, consumed by the turn and
dropped, never written to the server's disk). Phase C is deliberately only "stop writing the
row" — it makes the two machines stop corrupting each other's chats now, and leaves the carry to
the phase that owns it. Do not add a `model` to the prompt body or the create body to paper over
this; that reintroduces the exact write Phase C removed.

Files changed:

- `crates/rally-tui/src/app/input.rs` — `persist_model` captured before the `async move` (one new
  binding), one new condition on the existing `switch_model` arm, the same condition on the
  `body["model"]` write in the create body, plus a new `remote_model_tests` module with 6 tests.
- `crates/rally-tui/src/app/catchup225_tests.rs` — the existing request-log harness (`Log`,
  `serve`, `flow`, `Handler`) made `pub(super)` so it can be reused instead of duplicated, and
  `Log::bodies(call)` added to assert on request bodies.
- `docs/phases/54-a-remote-chat-keeps-its-model-choice-local.md` — this file.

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
- `a_new_remote_session_does_not_pin_its_model_either` — the **create** path: the app starts on
  Home with no session, so `submit` takes `created == true`. Asserts `POST /api/session` was sent
  once, that its body has **no** `model`, that the rest of the body is intact (`agent`, `location`
  — so it cannot pass by sending nothing), that the pick stayed local, and that no `/model` follow-up
  was sent either.
- `a_new_local_session_still_pins_its_model` — the same create on this machine still carries
  `{"providerID":"openai","id":"gpt-5"}` in the create body.

The tests were confirmed to bite, in two rounds:

- With the **switch** guard temporarily replaced by `persist_model = true`, all three remote tests
  fail with `["POST /api/session/ses_test/model", "POST /api/session/ses_test/prompt"]` in the log
  and the local test still passes.
- With the **create-body** guard temporarily removed, `a_new_remote_session_does_not_pin_its_model_either`
  fails on the recorded body, which contains
  `"model": {"id": "gpt-5", "providerID": "openai"}` — the gap the first round missed, reproduced.

Both guards were restored before the suite run below.

Tests run:

- `cargo test -p rally-tui --lib` — **691 passed, 0 failed, 5 ignored** (685 before this branch:
  +6). `app::perf::perf_frame_cost_independent_of_transcript_length` did not flake.
- `cargo check --all-targets` — clean.

Nothing pushed and no PR opened — pending human validation.
