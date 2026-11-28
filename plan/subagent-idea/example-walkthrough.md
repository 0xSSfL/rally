# Example — what this looks like when it works

A walkthrough of one real session with the plan implemented. Nothing here exists yet;
every step is tagged with the phase that makes it possible.

The task: **"Add rate limiting to the `/api/quote` endpoint, with tests."**

---

## 0. Setup

```
$ rally
```

One conversation, as today. The human is in `~/work/acme/quoting`, branch `main`, and has
uncommitted work in `src/pricing.rs`.

Relevant config for this example:

```jsonc
{
  "experimental": {
    "subagent_depth": 2,            // Lead → teammate → helper  (phase B)
    "subagent_max_active": 8,       // per tree, default         (phase B)
    "subagent_claim_enforce": false // claims warn, not block  (phase D)
  }
}
```

Depth `2` is the one thing that must change for a team. Today's default of `1` already allows
Lead → teammate (the Lead is depth 0), but not a teammate spawning a helper of its own.

---

## 1. The human says one sentence

```
> Add rate limiting to the /api/quote endpoint, with tests. Don't touch the
  uncommitted pricing work.
```

---

## 2. The Lead looks before it delegates

Three ordinary tool calls — nothing new here.

```
grep  { "pattern": "api/quote", "include": "*.rs" }
  → 3 matches: src/routes/quote.rs:14, src/app.rs:61, tests/quote.rs:8

read  { "filePath": "src/routes/quote.rs" }
  → handler, no middleware, no state guard

read  { "filePath": "src/middleware/mod.rs" }
  → existing: auth.rs, logging.rs, tracing.rs   ← the pattern to copy
```

The Lead now has the context. **This is where today's rally gets expensive**: it would have to
paste all of that into three separate briefs.

---

## 3. It checks the tree is empty, then decomposes

```
list_agents  {}                                                    (phase C)
  → { "running": 0, "limit": 8, "agents": [] }
```

Plan, written to its own `todowrite` **and** to the task worktree's `.rally/team.md` (phase D
step 9 — the agents cannot see a `todowrite`):

```
- [pending] middleware::ratelimit with a sliding window + unit tests
- [pending] wire it on /api/quote only, not globally
- [pending] integration test: 11th request in 60s gets 429
```

`.rally/team.md` carries the same three rows plus the **stop condition as a literal command**
(`cargo test -p quoting`), which is what the Lead's `/goal` loop will check between rounds.

Three tasks, and — the important part — **three disjoint write scopes**, plus exactly one file
two of them want: `src/middleware/mod.rs`.

| child | writes |
|---|---|
| `ratelimit` | `src/middleware/ratelimit.rs`, `src/middleware/mod.rs` |
| `wire` | `src/routes/quote.rs` |
| `verify` | `tests/quote.rs` |

That split is the Lead's real job. Everything after this point is cheap **because** the split is
disjoint; if the Lead had given `wire` the `mod.rs` line too, the plan would still work but the
claim handoff in §4 would carry the whole task.

---

## 4. It spawns three named teammates, all on one task worktree

```
subagent {
  "name": "ratelimit",
  "agent": "general",
  "description": "Middleware plus unit tests",
  "prompt": "Write src/middleware/ratelimit.rs ... add it to src/middleware/mod.rs ...",
  "context": "fork",           ← phase A
  "workspace": "task",         ← phase D
  "task": "rate-limiting"      ← phase D: names the shared workspace
}                              // brief ends with: the plan is .rally/team.md
  → { "sessionID": "ses_01J8A...", "name": "ratelimit", "status": "running",
      "directory": "~/.rally-wt/quoted-rate-limiting",
      "branch": "feat/quoted-rate-limiting", "taskCreated": true }

subagent { "name": "wire", "agent": "general", "context": "fork",
           "workspace": "task", "task": "rate-limiting",
           "prompt": "Wire the middleware onto /api/quote only ..." }
  → { "name": "wire", "directory": "~/.rally-wt/quoted-rate-limiting",
      "branch": "feat/quoted-rate-limiting", "taskCreated": false }   ← reused, not created

subagent { "name": "verify", "agent": "general", "context": "fork",
           "workspace": "task", "task": "rate-limiting",
           "prompt": "Add tests/quote.rs integration coverage ..." }
  → { "name": "verify", "directory": "~/.rally-wt/quoted-rate-limiting", ... }
```

Three calls, **one** `git worktree add`, **one** branch. Underneath, in order:

1. **`context: "fork"`** — `history::load(parent, Boundary::Model(model))` rendered the Lead's
   completed turns into a `<parent-transcript>` block. The seed carries the parent's **prose
   only**: user text and assistant text. Tool calls and tool results are dropped on purpose
   (`subagent_backend::transcript`), so `ratelimit` inherits what the Lead *said*, not what it
   *saw* — it knows the goal and the decisions, not the handler signature or the module layout.
   Those still have to be in the prompt or re-read by the child.
2. **`workspace: "task"` + `task: "rate-limiting"`** — the first call found no
   `subagent-task:<root>:rate-limiting` row, created the worktree from the Lead's `HEAD`, wrote
   the row, and reported `taskCreated: true`. The second and third read the row and reused the
   directory and branch. **No second checkout, no second `target/`, no second branch to merge.**
3. **`name`** — claimed among the Lead's children by reading the siblings and then writing the
   name once the child exists. Not atomic (the session store has no compare-and-set on
   metadata), and deliberately so: a name is a handle, not a lock. Two simultaneous spawns with
   the same explicit name can both take it; the next spawn sees the collision and suffixes.

Here is what `ratelimit`'s first message looks like:

```
<parent-transcript>
user: Add rate limiting to the /api/quote endpoint, with tests. Don't touch the
      uncommitted pricing work.
assistant: I'll put the limiter in src/middleware next to auth and logging, then wire it
           on the quote route only. Pricing work is untouched.
</parent-transcript>

You are a subagent. Continue from the transcript above and do the task below.
<task>
Write src/middleware/ratelimit.rs ... add it to src/middleware/mod.rs ...
</task>
```

The transcript is the Lead's *words*, not its tool traffic. The `grep` and `read` results from
step 2 do not appear; that is why the `<task>` still names the files and the pattern to copy.

### They share the files, so what stops them clobbering each other?

Two things, and only one of them is about talking.

**The guard.** `edit` and `patch` already hold a per-file lock across the whole read-modify-write
(`file_mutation::with_lock`, `edit.rs:481`). So two *simultaneous* edits to `mod.rs` serialize —
the second one re-reads and sees the first one's line. Phase D0 extends the same guard to `write`,
which is the one that races today.

**The claim.** A claim is not a lock — it is a published intention, and it is what makes the
conversation work. Note the two different files at play:

```
ratelimit: claim { "paths": ["src/middleware/mod.rs"] }
  → { "owner": "ratelimit", "expires": "…T14:30:00Z" }

wire:      claim { "paths": ["src/middleware/mod.rs"] }
  → { "held": true, "owner": "ratelimit", "expires": "…T14:30:00Z" }

wire: send_message { "target": "ratelimit", "text":
        "You have mod.rs. Add `pub mod ratelimit;` and I'll stay out of it." }
```

Nobody lost a write, and nobody had to discover it after the fact. That is the whole reason to put
them in one worktree instead of three.

And the part the Lead controls: **the split is what avoids most of this.** `ratelimit` writes
`src/middleware/*`, `wire` writes `src/routes/quote.rs`, `verify` writes `tests/quote.rs`. Three
disjoint scopes, one `mod.rs` handoff between two of them, zero branches to reconcile.

### Where the Lead's uncommitted work goes

| | directory | sees the Lead's uncommitted `pricing.rs`? |
|---|---|---|
| Lead | `~/work/acme/quoting` (`main`) | yes, it's its own |
| all three children | `~/.rally-wt/quoted-rate-limiting` (`feat/quoted-rate-limiting`) | **no** — checked out from `HEAD` |

So "don't touch the uncommitted pricing work" is enforced by the filesystem rather than by
politeness — and it costs one checkout, not three.

---

## 5. What the human sees

The same TUI, with three rows in the subagent picker (`↓` toggles it, per
`session.child.first`). All three share one directory, so the picker shows it once:

```
┌─ quoted ──────────────────────────────┬─ subagents ────────────────┐
│ > Add rate limiting to /api/quote ... │ task rate-limiting         │
│                                       │   ~/.rally-wt/quoted-rate- │
│ Lead is orchestrating three           │   limiting                 │
│ teammates on task "rate-limiting".    │ ● ratelimit  running  24s  │
│                                       │ ● wire       running  24s  │
│                                       │ ● verify     running  24s  │
└───────────────────────────────────────┴─────────────────────────────┘
```

`ctrl+d` on a row interrupts it (`composer.subagent.interrupt`). Enter opens it read-only to
watch. Nothing new is required in the TUI — the picker already exists; grouping by task directory
is the only addition.

---

## 6. The Lead waits instead of ending its turn

This is the behaviour change phase C buys.

```
wait_agent { "timeout_ms": 240000 }
```

It blocks on **the Lead's own inbox**, not on any child's status. Nothing polls.

```
  → 62s later, the first notice arrives:

<subagent sessionID="ses_01J8A..." name="ratelimit" state="completed"
          task="rate-limiting" description="Middleware plus unit tests">
Added src/middleware/ratelimit.rs (sliding window, 60s, 10 req) and its module export.
6 unit tests pass.

  claims:  src/middleware/ratelimit.rs, src/middleware/mod.rs  (released)
  branch:  feat/quoted-rate-limiting  (1 commit: a1b2c3d)
</subagent>
```

Note what the notice does **not** carry: a per-child branch or diffstat. The branch belongs to the
task, and its diff is only meaningful once every child of the task has settled.

Under today's rally the Lead would have had to *end its response* and wait for the human.
Now it gets a real message and keeps going.

---

## 7. A teammate gets stuck, and the Lead intervenes

```
send_message { "target": "verify", "text":
  "The middleware exposes `RateLimiter::check(&self, key: &str) -> Result<(), RetryAfter>`.
   Test that shape, not the one you assumed." }
  → steered into verify's running turn (Coordinator::wake, Scope::Steer)
```

Sixty seconds later `verify` is still looping on a compile error:

```
list_agents {}
  → { "running": 2, "limit": 8, "task": "rate-limiting",
      "directory": "~/.rally-wt/quoted-rate-limiting",
      "agents": [
        { "name": "wire",      "status": "running", "claims": [] },
        { "name": "verify",    "status": "running", "claims": ["tests/quote.rs"] },
        { "name": "ratelimit", "status": "idle",    "claims": [] }
      ] }

interrupt_agent { "target": "verify" }
  → { "interrupted": true }
```

`verify` stops mid-turn. Its edits stay on disk — they are in the same worktree as everyone
else's, which is exactly why the build had been red for both of them. Nothing is discarded.

---

## 8. The Lead reviews once, at the end of the task

```
subagent { "name": "verify", "sessionID": "ses_01J8B...",
           "prompt": "Stop fighting the signature. Read src/middleware/ratelimit.rs
                      first, then fix the test." }
```

When the last child settles, the Lead has **one** branch to look at, not three:

```
shell { "command": "git -C ~/.rally-wt/quoted-rate-limiting diff main --stat" }
  → src/middleware/ratelimit.rs | 148 +++++++
    src/middleware/mod.rs       |   1 +
    src/routes/quote.rs         |   6 +-
    tests/quote.rs              |  42 +++++
  → 4 files changed

read  { "filePath": "~/.rally-wt/quoted-rate-limiting/src/middleware/mod.rs" }
  → pub mod auth; pub mod logging; pub mod ratelimit;   ← one line, added once
```

It does **not** auto-merge. It runs the suite on the branch, then merges that one branch into
`main`:

```
shell { "command": "cargo test -p quoting" }          # on feat/quoted-rate-limiting
  → test result: ok. 214 passed; 0 failed
```

**This is why the task is the unit of isolation.** With a branch per child, `mod.rs` would appear
in two branches with different content and a human would have to adjudicate a conflict that the
worktree sharing made impossible in the first place.

---

## 9. Cleanup obeys "never force"

```
worktree_list { "projectID": "prj_..." }
  → [{ "directory": ".../quoted-rate-limiting", "strategy": "git" }]   ← one, not three
```

```
worktree_remove { "directory": ".../quoted-rate-limiting" }
  → { "error": "worktree has uncommitted changes" }        ← correct

worktree_remove { "directory": ".../quoted-rate-limiting", "force": false }
  → { "error": "worktree has uncommitted changes" }        ← still correct
```

`verify` left experiments behind. The Lead reports it:

> `quoted-rate-limiting` still has uncommitted changes in `tests/quote.rs` — it was the interrupted
> one. Want me to keep the worktree so you can look, or discard it?

Nothing passes `force`. The refusal is the feature. A task worktree is also **never** removed
automatically when a child settles: another child may still be working in it.

A task worktree with nothing left is a normal merged branch, so there is no archive/retention
machinery — `branch -d` refuses an unmerged branch, and that is the whole cleanup rule.

---

## 10. The verifier closes the loop

This is the step that makes the whole thing converge instead of just running. After `verify`
settles, the Lead spawns a **reviewer on a different provider's model** and lets the goal judge
weigh its report:

```
subagent {
  "name": "reviewer",
  "agent": "general",
  "model": "anthropic/claude-sonnet-4-5",    ← deliberately not the Lead's model
  "description": "Independent review of the task branch",
  "prompt": "Review the diff on feat/quoted-rate-limiting. Run cargo test -p quoting.
             Report: blocking issues, or 'no blocking issues'. Do not edit files."
}
```

The Lead's `/goal` objective is the machine-checkable one, so the judge has evidence it can read:

```
/goal "rate limiting on /api/quote: cargo test -p quoting exits 0 and the reviewer reports
       no blocking issues"
```

Between rounds the judge returns `{"verdict":"continue","next_step":"..."}`, the Lead acts on it,
and the loop repeats — capped by `MAX_ROUNDS` (50) and stopped early by `MAX_STALLS` (3) if two
rounds change nothing. The reviewer is the only agent with an incentive to find the problem,
because it did not write the code.

---

## 11. Where the board would slot in (phase E — likely never)

Step 9's file already gives the team durable, shared state, so E only earns its keep if the file
stops being enough (concurrent task-row edits, dependencies between tasks, an owner the runtime
enforces). Then the Lead's plan becomes structured and CAS-checked:

```
team_task_create { "title": "Middleware + unit tests", "writeScopes": ["src/middleware/"] }
  → { "id": "task-1", "revision": 1, "status": "pending", "owner": null }

team_task_create { "title": "Wire onto /api/quote",
                   "dependsOn": ["task-1"], "writeScopes": ["src/routes/quote.rs"] }
  → { "id": "task-2", "revision": 1 }

team_task_update { "id": "task-2", "expectedRevision": 1, "action": "claim" }
  → { "error": "TEAM_TASK_BLOCKED", "unfinished": ["task-1"] }   ← correct
```

And the rally-only part: because `task-2` carries `writeScopes: ["src/routes/quote.rs"]`, a
**claim can allocate the worktree**, so "two tasks claiming the same file" is rejected at claim
time rather than warned about. That is the one board feature dsh cannot have.

---

## What still needs the human

The honest summary of this whole example:

| Step | Who |
|---|---|
| Decide what the task actually is | human |
| Split it into **disjoint write scopes**, pick agents and models | Lead |
| Write code in parallel, in one shared worktree | agents |
| Notice a teammate is stuck, hand over a file | Lead |
| Review the task branch and run the suite | Lead |
| Run the loop until the tests and the reviewer agree | `/goal` (Lead's loop) |
| Decide whether it ships | **human** |

The plan automates rows 2–6 and gives the Lead real eyes on 7. It deliberately leaves 8 alone —
that is the row where "three agents finished my task" becomes a lie if nobody looks.

The loop row is worth being precise about: `/goal` can only stop on something it can *check*.
`cargo test -p quoting exits 0` is checkable; `the reviewer reports no blocking issues` is
checkable because the reviewer's report is a tool result in the Lead's transcript. `the code
looks good` is not checkable, and an objective phrased that way will burn all 50 rounds without
converging.

One honest limit: the shared worktree means a broken build from one child blocks the others'
verification. That is not a bug to be engineered away — it is the same thing that happens when two
humans share a checkout, and it surfaces earlier than a merge conflict would.
