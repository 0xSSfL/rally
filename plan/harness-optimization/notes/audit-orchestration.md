# Audit — model selection/orchestration, collaborative teams, repository state

- Date: 2026-12-10
- Worktree: `wt/harness-optimization`
- Branch: `feat/harness-optimization` at `cd02d1e` (same commit as `main`; clean tree at audit start)
- Method: read-only inspection (`git`, file reads, ripgrep). No source file was modified; the only
  write is this report. Every claim below carries a `file:line` or a command's output.
- All paths named in the brief exist. `crates/rally-ai/src/catalog/`, `plan/team-collaboration/`
  and the Factory Board implementation (`crates/rally-backend/src/rally_factory.rs`,
  `crates/rally-tui/src/{app,ui}/factory*.rs`) were all present and inspected. Nothing was skipped
  for being missing.

---

## 0. Repository state (commands run in this worktree)

```
$ git log -1 main --oneline
cd02d1e Merge pull request #84 from 0xSSfL/feat/cross-env-tabs

$ git status --short --branch
## feat/harness-optimization          (nothing else: clean)

$ git branch -a        # abbreviated; `+` is git's "checked out in another worktree" marker
+ feat/callback-branding   + feat/context-budget   + feat/factory-board
+ feat/no-opencode-config  + feat/team-messaging   + feat/team-skill
+ feat/zen-free-default    + fix/factory-receipts  + fix/key-pool-scheduling
+ fix/ownership-race       + fix/scheduler-sticky  + fix/team-admission
+ fix/team-review-proof    + integration/team-hardening
  ... plus backup/*, old/control-plane-20261126, main, main-tmp, feat/cross-env-tabs,
      feat/fleet-session-dir, feat/release-workflows, feat/100milionseek-route, fix/plan-index-race,
      fix/selection-pane-bounds, feat/rail-click-jump, feat/port-key-pool,
      feat/rename-opencode-identifiers, feat/zen-bun-transport, feat/harness-optimization
  remotes/origin/* (HEAD -> origin/main; origin/main; origin/feat/auto-failover;
      origin/feat/control-plane; origin/feat/cross-env-tabs; origin/feat/fleet-session-dir;
      origin/feat/fork-seed; origin/feat/no-opencode; origin/feat/rally-db-name;
      origin/feat/release-workflows; origin/feat/reviewer-agent; origin/feat/router-default;
      origin/feat/subagent-triage; origin/feat/team-messaging; origin/feat/zen-bun-transport;
      origin/feat/zen-free-default; origin/fix/copy-scroll; origin/fix/copy-select;
      origin/fix/fleet-live; origin/fix/fleet-rewatch; origin/fix/key-pool-scheduling;
      origin/fix/plan-index-race; origin/fix/quiet-chat; origin/fix/scheduler-sticky;
      origin/fix/selection-pane-bounds)

$ git worktree list
/home/sohaib/Work/personal/rally                          4ded765 [feat/rename-opencode-identifiers]
/home/sohaib/Work/personal/rally/wt/callback-branding    83defd3 [feat/callback-branding]
/home/sohaib/Work/personal/rally/wt/context-budget       cd02d1e [feat/context-budget]
/home/sohaib/Work/personal/rally/wt/factory-board        5123e34 [feat/factory-board]
/home/sohaib/Work/personal/rally/wt/factory-receipts     49fc2e7 [fix/factory-receipts]
wt/harness-optimization cd02d1e [feat/harness-optimization]
/home/sohaib/Work/personal/rally/wt/key-pool-scheduling  e29600a [fix/key-pool-scheduling]
/home/sohaib/Work/personal/rally/wt/no-opencode-config   b503e1d [feat/no-opencode-config]
/home/sohaib/Work/personal/rally/wt/ownership-race       4be36b9 [fix/ownership-race]
/home/sohaib/Work/personal/rally/wt/plan-index-race      18bfab8 [main-tmp]
/home/sohaib/Work/personal/rally/wt/scheduler-sticky     7f010e0 [fix/scheduler-sticky]
/home/sohaib/Work/personal/rally/wt/team-admission-fix   ef200d8 [fix/team-admission]
/home/sohaib/Work/personal/rally/wt/team-integration     56e2047 [integration/team-hardening]
/home/sohaib/Work/personal/rally/wt/team-messaging       c8643a1 [feat/team-messaging]
/home/sohaib/Work/personal/rally/wt/team-review-proof    e593204 [fix/team-review-proof]
/home/sohaib/Work/personal/rally/wt/team-skill           6b337b8 [feat/team-skill]
/home/sohaib/Work/personal/rally/wt/zen-bun-transport     10b28f3 [feat/zen-bun-transport]
/home/sohaib/Work/personal/rally/wt/zen-free-default      ca38861 [feat/zen-free-default]
/var/tmp/rally-main                                      2acc1ab (detached HEAD)

$ git branch --no-merged main
  backup/control-plane-prerebase, backup/local-keypool-before-pull, feat/100milionseek-route,
+ feat/callback-branding, feat/fleet-session-dir, + feat/no-opencode-config,
  feat/release-workflows, + feat/team-messaging, + feat/team-skill, + feat/zen-free-default,
+ fix/factory-receipts, + fix/key-pool-scheduling, + fix/ownership-race, fix/plan-index-race,
+ fix/scheduler-sticky, + fix/team-admission, + fix/team-review-proof,
+ integration/team-hardening, + main-tmp, old/control-plane-20261126
```

A few things matter for reading `--no-merged`: every line is unmerged by definition, `+` marks a
branch checked out in another worktree, and a branch tip can be unmerged while its *content* is
already on main (a rebase or squash landed a different commit). `git tag` is empty: there is no
versioned release anywhere in this repository to point at.

`git cherry main <branch>` (a `+` is a patch not on main, a `-` is patch-equivalent content that is):

| Branch | Unmerged patch-equivalents | Read as |
|---|---|---|
| `feat/team-messaging` | 0 (`- c8643a1`) | content already on main as `be519ca` (#79) |
| `feat/factory-board` | 0 | tip is an ancestor of main (stale branch) |
| `feat/zen-bun-transport`, `feat/zen-free-default`, `feat/no-opencode-config`, `feat/context-budget`, `fix/key-pool-scheduling`, `fix/scheduler-sticky`, `fix/plan-index-race`, `fix/selection-pane-bounds`, `feat/port-key-pool`, `feat/rail-click-jump`, `feat/rename-opencode-identifiers`, `main-tmp` | 0 | content already on main through other commits |
| `feat/team-skill` | 1 | team skill not on main |
| `fix/team-admission` | 1 | admission fix not on main |
| `fix/team-review-proof` | 1 | review-loop proof tests not on main |
| `fix/ownership-race` | 1 | concurrent-claim/write-fence test not on main |
| `fix/factory-receipts` | 1 | factory delivery receipts not on main |
| `integration/team-hardening` | 5 | the five commits above, merged together |
| `feat/callback-branding`, `feat/fleet-session-dir`, `feat/release-workflows`, `feat/100milionseek-route`, `backup/*`, `old/control-plane-20261126` | 1–2 each | unrelated unmerged work |

---

## 1. Model selection, routing and fallback today

### 1.1 The catalog: where models come from

- The catalog is built from **models.dev**, source `https://models.opencode.ai`
  (`crates/rally-ai/src/catalog/models_dev.rs:25`), cached under `models-dev:v2:catalog`
  (`models_dev.rs:27`). rally fetches it itself; it never asks another CLI.
- Providers and models are folded per location; a project config can overlay providers
  (`Catalog::with_config_providers`, `crates/rally-ai/src/catalog/registry.rs:425`), and provider
  availability comes from stored access/credentials (`registry.rs:213`, `Catalog::is_available`
  `registry.rs:461-464`).
- Signed out, the free OpenCode models lead the list through `PREFERRED_FREE`
  (`registry.rs:279-282`); `is_free` is "no cost entry has a positive input price"
  (`registry.rs:284-286`); `free_models_disabled()` removes free Zen models when set
  (`registry.rs:304-310`).
- **Default model**: the configured default when it is enabled, else the newest available text
  model (`Catalog::default_model`, `registry.rs:530-545`). **Resolution** (`Catalog::select`,
  `crates/rally-ai/src/catalog/resolve.rs:479-490`): the requested model, else the default with a
  package, else the newest available text model with a package. `resolve`/`resolve_with` turn a
  catalog entry into a runtime model and fail with a typed `ResolveError` when the model is absent
  (`resolve.rs:492-516`); variants are an overlay (`resolve.rs:193-215`).
- Every session request resolves through this catalog; the runner reads the session's model row
  (`sel.session.model`, `crates/rally-core/src/runner.rs:1647-1652`).

### 1.2 Subagent model selection (who a child runs as)

In `SubagentTool::execute` (`crates/rally-tools/src/tools/subagent.rs:709-960`):

1. An explicit `model: "providerID/modelID[#variant]"` goes through `resolve_model`
   (`subagent.rs:623-676`, called at `822-825`): the model must be an available **chat** model
   (`629-648`), must be inside `experimental.subagent_models` when that list is non-empty
   (`650-660`, hard refusal `MODEL_ROUTE_NOT_ALLOWED`), and the variant must exist (`661-674`).
2. Otherwise the child's agent model, then the parent's model
   (`subagent.rs:854-857`: `override_model.or_else(agent.model).or_else(parent.model)`).
3. A follow-up to an existing child can switch agent/model instead (`subagent.rs:826-836`).
4. For a new child the host's ladder is appended to the brief (`subagent.rs:871-884`); for a
   follow-up it is not.

Limits: the model choice is the Lead's decision. The ladder is a hint, and there is no runtime
check that the chosen model is on it or cheaper than the parent.

### 1.3 Triage (solo vs team)

- `crates/rally-core/src/triage.rs:122-228`: a pure keyword/heuristic function over the task text,
  with rules for mechanical edits, lookups, reviews, implementation and architecture
  (`triage.rs:47-119` are the word lists). No model call, no I/O. Architecture wording always
  returns `Team` (`triage.rs:168-177`); nothing matched or conflicting signals return `Solo`
  (`triage.rs:220-227`).
- It is enforced as a spawn guard only for the **second-or-later** child of the task, only when
  `experimental.subagent_triage` is true (default **true**, `crates/rally-config/src/fold.rs:128-131`),
  and not when the caller passed `forceTeam: true`
  (`crates/rally-tools/src/tools/subagent.rs:808-814`). The host reads the **last plain user
  message** of the root session and refuses a `Solo` verdict with `TEAM_NOT_JUSTIFIED: <reason>`
  (`crates/rally-core/src/host.rs:1802-1813`, `2714-2719`; `last_user_task` at `2701-2710`).
- Limits: keyword matching is naive (e.g. "read" matches inside other words via `text.contains`,
  `triage.rs:150-153`); a first child is never refused; files/agents attached to the user message
  make it ineligible (`host.rs:2703-2706`); `forceTeam` bypasses the verdict.
- The same rule is also stated to the model as a prompt (`assets/prompt/subagent/triage.txt`,
  included at `subagent.rs:15-16,28-29`) — that part is advisory; the host guard is the
  enforcement.

### 1.4 The staffing ladder

- `crates/rally-core/src/ladder.rs:70-115`: at most 4 rungs (`MAX_RUNGS`, `ladder.rs:51`), cheapest
  first, from the same provider and family, enabled/not deprecated, chat with tool calling,
  context at least `min(200k, parent context)` (`ladder.rs:46-48,136-180`), strictly cheaper on
  input and never dearer on output than the parent (`163-167`). Labels are `Lookup` < 25% of the
  parent's input price, `Bounded` < 60%, else `Focused` (`ladder.rs:52-57,215-229`). A `#low`
  parent variant is added only at `high`/`max` effort (`ladder.rs:100-112,231-240`).
- The allowlist filters rungs (`ladder.rs:242-257`), and an explicit
  `experimental.subagent_ladders` override wins (`ladder.rs:84-90`, decoded from
  `crates/rally-core/src/host.rs:1828-1830`).
- `CoreHost::subagent_ladder` builds it from the session model, location catalog, folded allowlist
  and override; any missing input yields no lines (`host.rs:1815-1832`). There is no per-session
  reasoning-effort accessor, so `effort` is always `None` (`host.rs:1829`).
- The prompt tells the Lead to pick the cheapest rung and never above its own price
  (`assets/prompt/subagent/staffing.txt:1-7`). Advisory only.

### 1.5 The reactive provider router (`crates/rally-core/src/router.rs`)

- **On by default.** `DEFAULT_ENABLED = true` (`router.rs:312`), the module doc says so
  (`router.rs:5-8`), the default `on` list is all five provider-availability reasons
  `rate_limit/auth/overloaded/unreachable/timeout` (`router.rs:319-322`), and the test
  `config_is_on_by_default_but_can_be_disabled` asserts it (`router.rs:1080-1096`). `enabled:false`
  or an empty `on` is the opt-out (`router.rs:324-381`). (`docs/phases/47-failover-is-on-by-default.md`
  records the change; `runner.rs:1052` still has a stale "Disabled by default" comment.)
- Failure classification maps `rally_ai::ErrorKind` and the session error kinds to the small
  `Reason` set (`router.rs:85-118`); `Other` is never switchable (`router.rs:63-65`).
- Candidates (`Arena::rank`, `router.rs:707-725`) are three tiers in order: the hand-written
  `chain` (`778-815`, wildcards expanded), account rotation when `rotate_accounts` is on (off by
  default, `router.rs:830-854`), then the **policy tier** over every available catalog model
  (`856-870`). The policy is `same_model_first` (default), `free_first` or `cheapest`
  (`router.rs:166-187,872-887`). Disabled, non-chat and unavailable-provider models are excluded
  (`router.rs:753-765`); cooling-down entries are reordered, never dropped
  (`router.rs:889-907`).
- Each target is tried at most once per turn (`tried`, `router.rs:429-440,523-549`). If nothing was
  walked the router returns `Switch::No` and keeps the original error rather than claiming
  exhaustion (`router.rs:514-549`).
- `preflight` checks only the persisted health registry before a request and switches if the model
  is cooling down (`router.rs:551-593`, called at `runner.rs:1576-1610,1680-1693`). Failures are
  recorded with exponential cooldown `60s * 2^failures`, capped at 900s, or the provider's
  `Retry-After` (`router.rs:314-317,910-961`; `runner.rs:1414-1505`). The registry is a JSON file
  in rally's own state directory, written atomically under an exclusive file lock
  (`crates/rally-core/src/health.rs:175-177,258-260`).
- Config is `router` in `~/.config/rally/cli.json` merged with `RALLY_CLI_CONFIG_CONTENT`
  (`router.rs:348-365`): `enabled`, `chain`, `on`, `policy`, `rotate_accounts`,
  `account_scheduler`, `account_limits`, `cooldown_ms`, `max_cooldown_ms` (`router.rs:259-305`).
- Limits: it is **reactive** only. It does not poll quota (the only real quota source today is
  OpenCode Console, `context.md:145-149`). The policy tier can move a turn to *any* available model,
  including a more expensive one. A switch applies to the rest of the turn (`router.rs:428-440`,
  `runner.rs:1645-1652`). Switches are logged with `tracing::debug!`, not shown in the transcript
  (`router.rs:983-997`; `docs/phases/96-the-chat-stops-narrating-account-switches.md`).

### 1.6 The per-credential scheduler (`crates/rally-core/src/scheduler.rs`)

- Two mechanisms. **Slot pool**: at most `DEFAULT_SLOTS = 5` in-flight requests per
  `(integration, label)` credential, waiters queue, permits are RAII and cancel-safe
  (`scheduler.rs:36-38,90-263`). Optional per-key `concurrency`/`rpm` limits from
  `router.account_limits` (`scheduler.rs:99-105,119-135,163-180`).
- **Quota-aware sticky chooser**: keep the session's key while it has headroom and a slot,
  otherwise choose the usable key with the most remaining quota (`scheduler.rs:629-721`).
  Exhaustion is relative to the key's reported limit with a 2% / 1M-token low-water mark
  (`scheduler.rs:51-55,301-313,562-574`). An **unknown** quota is never treated as exhausted
  (`scheduler.rs:562-574`).
- Quota is read for free from `GET {baseURL}/models` (`x-quota-*` headers, User-Agent
  `curl/8.5.0`), cached 60s (15s after a failure) and probed in the background, never on the
  request path (`scheduler.rs:341-390,418-525`).
- Round-robin cursor and per-session assignments spread fresh sessions across keys
  (`scheduler.rs:744-872`).
- Gate: `router.account_scheduler`, default **false** (`router.rs:341`; `fold`/decode), and it is
  deliberately independent of `router.enabled` (`router.rs:467-473`). The runner wires the pool
  into each step only when armed (`runner.rs:1397-1412`), and builds the schedule at turn start
  (`runner.rs:1325-1396`).
- Limits: only providers that send `x-quota-*` give quota readings; others stay sticky on
  health/slots. The pool is one per process (`scheduler.rs:182-190,739-754`). Per-session account
  bindings are persisted in rally's kv (`crates/rally-core/src/models.rs:999-1004,1142`), but the
  generic credential default is still the store's active row.

### 1.7 Summary of model-selection limits

- No task/model classifier drives model choice; triage only decides solo/team, and the ladder is
  advisory. The actual model is the Lead's explicit choice or inheritance.
- No runtime guarantee that a reviewer runs on a different provider/model than the author.
- The router can select across providers but only after a failure or a health preflight; it has
  no quota-aware model choice (that is the separate account scheduler).
- The account scheduler is off by default, and its quota source only works for providers that
  expose the `x-quota-*` headers.
- Team spawning is guarded by heuristics (triage) but has no model-quality or cost check.

---

## 2. Collaborative teams

### 2.1 Where the team code lives

- Durable state and lifecycle: `crates/rally-core/src/team.rs` (kv-backed generation rows).
- Host enforcement: `crates/rally-core/src/host.rs` (`team_*` `ToolHost` methods, admission,
  budgets, tasks, claims, reviews).
- Tools: `crates/rally-tools/src/tools/subagent_control.rs` (`team_open`, `team_members`,
  `team_close`, `send_message`, `list_agents`, `interrupt_agent`, `wait_agent`, `claim`,
  `release`, `claims`) and `crates/rally-tools/src/tools/team.rs`
  (`team_task_create/list/get/update`, `team_review_update`).
- Spawn/admission: `crates/rally-tools/src/tools/subagent.rs` + `subagent_backend.rs`.
- Reviewer: builtin agent at `crates/rally-core/src/agent.rs:187-210`, prompt
  `assets/prompt/subagent/reviewer.txt`, verdict parser `crates/rally-core/src/reviewer.rs`.
- Runtime integration test: `crates/rally-core/tests/team_collaboration_runtime.rs`.

### 2.2 Guarantee table

Legend: **ENFORCED** = runtime code refuses the operation; **ADVISORY** = only prompt/instruction
text tells the agent; **NOT IMPLEMENTED** = nothing enforces or instructs it.

| Guarantee | Verdict | Evidence |
|---|---|---|
| Only the root Lead opens a generation; one open generation per root | ENFORCED | `host.rs:408-463` (`TEAM_LEAD_REQUIRED`, root only), `team.rs:266-275` (`TEAM_ALREADY_OPEN`), tool path `subagent_control.rs:222-247` |
| Membership is the persisted generation, not session ancestry | ENFORCED | `team.rs:1-5`, `host.rs:692-707` (`team_session` reads open generations), `team.rs:192-202` |
| Only direct children of the root Lead are admitted; same project; not archived | ENFORCED | `host.rs:465-488` (`TEAM_MEMBER_ADMISSION_DENIED`, `TEAM_MEMBER_UNAVAILABLE`) |
| A session belongs to at most one open generation | ENFORCED | `team.rs:348-353` (`TEAM_MEMBER_ALREADY_ACTIVE`), `host.rs:692-696` (`TEAM_MEMBERSHIP_AMBIGUOUS`) |
| At most 8 workers plus the Lead, and one reviewer | ENFORCED in core | `team.rs:20-21,354-362`; `host.rs:887-901`; constants `rally-tools/src/host.rs:14-17`. The tool-level precheck at `subagent.rs:722-726` filters `member.role == "member"`, but `CoreHost` assigns roles `lead`/`teammate`/`reviewer` (`host.rs:489-494`; `team.rs:257-261`), so that precheck never fires — core admission is what enforces the cap |
| 64 messages and 16 wakeups per generation | ENFORCED | `team.rs:12-13,278-324,363-365`; `host.rs:418-421,625-631`; not configurable (no team key in `rally-config/src/schema.rs:1840-1891`) |
| Messages are 1..=4000 characters | ENFORCED | `host.rs:588-590`; `subagent_control.rs:415-419`; `rally-tools/src/host.rs:17` |
| Peer messages only between live generation members; no self-message; no archived session | ENFORCED | `team.rs:286-310` (`TEAM_MEMBER_REQUIRED`, `TEAM_SELF_MESSAGE`, `TEAM_MEMBER_ARCHIVED`) |
| Reviewers are isolated from team messages | ENFORCED | `team.rs:293-299`, `subagent_control.rs:424-426`, `host.rs:746-765` |
| Sender identity is trusted metadata; message text is untrusted | ENFORCED for provenance | `host.rs:597-616` writes `trusted:true` metadata; `team.rs:525-541` revalidates provenance at promotion; the text itself is delivered as a synthetic user message |
| Busy recipient = steer, idle recipient = queue + wake; wake after the budget commit | ENFORCED | `host.rs:591-642`; promotion `inbox.rs:198-215`; wake under the same gate as close (`host.rs:633-636`) |
| Post-commit wake is restored after a crash | ENFORCED | `restart.rs:396-409`; `team.rs:170-190`; unit tests `host.rs:2428-2448` |
| Queued messages are revalidated when promoted (closed generation cannot wake) | ENFORCED | `inbox.rs:168-187`, `team.rs:523-541` |
| Task updates use compare-and-swap on `revision` | ENFORCED | `host.rs:1301-1304,1397-1402`; tool-level `team.rs:357-373` |
| `dependsOn` blocks a claim and an `in_progress` transition | ENFORCED | `host.rs:1320-1326,1489-1501`; cycle rejection `1449-1461`; tool `team.rs:403-418` |
| Only the owner may complete a task | ENFORCED | `host.rs:1483-1485`; tool `team.rs:449-457` |
| A claimed task atomically reserves its `writeScopes` | ENFORCED | `host.rs:1327-1352` (task claims get `expires: u64::MAX`); conflicts `1333-1343` |
| `writeScopes` are enforced on `write`/`edit`/`patch` | ENFORCED for direct file tools | `host.rs:709-737,1987-2070`; `file_access.rs:115-139`; tool declarations `write.rs:52`, `edit.rs:473`, `patch.rs:314` |
| Shell / arbitrary MCP / unclassified plugin tools are denied to team members | ENFORCED (this is also a limitation) | `host.rs:759-769`; `shell.rs:378-384`; default capability `tool.rs:494-499`; plugin hooks `runner.rs:2297-2310`. On main this denies shell to the **Lead and reviewer too**, not only workers (see `docs/phases/102-...` on `fix/team-admission`) |
| Legacy path claims are advisory unless `experimental.subagent_claim_enforce` | ENFORCED gate, off by default | `host.rs:1780-1800`; `fold.rs:116-119`; the team-generation write path above does not depend on this flag |
| Reviewer is the only role that can review; no self-review; only completed tasks; board-revision CAS; terminal review; max 3 correction cycles | ENFORCED | `host.rs:1527-1642`; limits `rally-tools/src/host.rs:385-390`; tool path `team.rs:532-575` |
| A `ChangesRequested` review returns the task to the queue and releases its claims | ENFORCED | `host.rs:1620-1632` |
| A task cannot be completed without a review | NOT IMPLEMENTED | `host.rs:1478-1504` gates `complete` only on ownership; nothing consults `review` |
| Review findings are routed to the owning worker | ADVISORY | `reviewer.rs:88-90` formats the lines; the Lead must `send_message` them (`subagent_control.rs`) |
| A reviewer runs on a different provider/model than the author | ADVISORY | `subagent.rs:20-21,43`; `staffing.txt:6`; `agent.rs:189`. No runtime check exists (grep found only prompt text) |
| Triage decides solo vs team before a second child | ENFORCED (default on) | `subagent.rs:808-814`; `host.rs:1802-1813,2714-2719`; `fold.rs:128-131` |
| `experimental.subagent_models` is a hard model bound | ENFORCED | `subagent.rs:650-660` |
| The ladder is a hint, not a rule | ADVISORY | `ladder.rs:1-10`; `subagent.rs:871-884`; `staffing.txt` |
| Team close is Lead-only and interrupts the other members | ENFORCED | `team.rs:456-475`; `host.rs:645-690` (`interrupt_now`) |
| Closing cancels the generation's queued team messages | ENFORCED | `host.rs:673-688` |
| Archiving the Lead closes the generation; archiving a member retires it | ENFORCED | `session.rs:266-297`; `team.rs:479-521` |
| User cancellation of a run closes the generation (Lead) or retires the member (worker) | ENFORCED | `runner.rs:2523-2549`; `team.rs:479-521` |
| Idle does not close a generation; there is no timeout-based termination | BY DESIGN | `plan/team-collaboration/README.md:77-102`; no timeout in `team.rs` |
| Failed settlement releases owned tasks | ENFORCED | `runner.rs:2596-2604`; `team.rs:413-454` |
| Resume-exhausted sessions release tasks | ENFORCED | `restart.rs:62-96` |
| Total effort / token / cost per team is bounded | NOT IMPLEMENTED | `plan/team-collaboration/roadmap.md:54-56`; `team.rs:40-51` has only message/wake counters |
| Duplicate concurrent runs of one session | ENFORCED | `coordinator.rs:94-96,203-234` (one execution per key); inbox promotion lock `inbox.rs:198-215` |

### 2.3 Team resources and limits (numbers)

- 8 workers, 1 Lead, at most 1 reviewer (`rally-tools/src/host.rs:16`, `team.rs:20-21,354-362`).
- 64 messages, 16 wakeups (`team.rs:12-13`); onboarding admission consumes one message each
  (`team.rs:363-366`).
- 4000 characters per message (`rally-tools/src/host.rs:17`).
- 256 live tasks per root (`rally-tools/src/tools/team.rs:38-40`).
- Review: 32 findings, 2000-char summary, 160-char finding title, 4000-char details, 3 correction
  rounds (`rally-tools/src/host.rs:385-390,431-459`).
- `experimental.subagent_max_active` (default 8, `subagent.rs:796-807`) counts every non-archived
  descendant in the tree (`tree_size`, `subagent.rs:542-568`), so finished-but-unarchived children
  keep consuming slots; a full 8-worker team has no room for a reviewer under the default.
  `experimental.subagent_depth` (default 1, `subagent.rs:741-755`) counts the caller's ancestors,
  so a root Lead can spawn direct children at the default; deeper nesting needs a higher value.
- Spawn reservations serialize concurrent spawns and expire (`host.rs:838-918`, `2072-2094`).

### 2.4 Test coverage of teams (mocked vs live)

- Unit tests inside `crates/rally-core/src/host.rs` (13 `#[test]`, including team restart-wake
  tests at `2428-2448`), `crates/rally-core/src/reviewer.rs` (12), tool tests in
  `crates/rally-tools/src/tools/subagent.rs` (38).
- Integration tests (real coordinator/tool registry, mocked model HTTP):
  - `crates/rally-core/tests/team_collaboration_runtime.rs` (1 test): a peer A→B→A exchange, a
    task claim, a scoped write, completion and Lead observation. It uses a scripted axum
    provider (`:31-53,276-281,344-360`), and creates sessions/generation through core APIs
    (`:304-335`) rather than the `subagent` tool. It asserts message provenance and that the
    writer did not know the fact before the reply (`:400-454`).
  - `crates/rally-tools/tests/subagent_control.rs` (20), `subagent_task.rs` (13),
    `team_board.rs` (12) against a fake `ToolHost`.
- No live-provider test exists for teams. A grep for live-provider markers/ignored tests found
  only unrelated ignores (`crates/rally-plugin/tests/sidecar.rs:750` needs npm network, PTY and
  perf tests).
- Unmerged test work: `fix/team-review-proof` adds
  `crates/rally-core/tests/team_review_authority.rs` (320 lines) and
  `team_review_runtime.rs` (456 lines); `fix/ownership-race` adds
  `crates/rally-core/tests/ownership_race.rs` (283 lines). Neither is on main.

---

## 3. The Factory Board: implementation and release status

- **It is implemented and on main**, merged with the team work in `be519ca`
  ("feat(teams): add collaboration and factory board (#79)").
- Backend projection: `crates/rally-backend/src/rally_factory.rs` (491 lines). It reads only
  rally's own kv prefixes `subagent-task:`, `subagent-claim:` and `team:` (`:22-25,67`), walks
  them with bounded pages (`PAGE = 200`, `MAX_ROWS = 2_000`, `:28-31`), projects an explicit field
  allowlist and replaces secret-shaped values (`:7-10,44-80`). Route
  `/api/rally/factory/snapshot` is called from the TUI (`crates/rally-tui/src/api/mod.rs:281-289`).
- TUI: `Route::Factory` is drawn by `factory_view::draw_with_remote`
  (`crates/rally-tui/src/app/view.rs:63-65`), opened with `<leader>shift+f`
  (`crates/rally-tui/src/app/input.rs:204-208`). `crates/rally-tui/src/app/factory.rs` (1321
  lines) holds the read-only floor, task/agent cards, team plan, board rows, reviews, claims,
  timeline and remote machines; `factory_view.rs` (694 lines) renders them.
- Controls `o` open session, `w` open worktree, `m` message, `x` interrupt exist only for
  local children (`factory.rs:225-290,586-596,721-760`); remote rows are explicitly read-only
  (`Disabled::Remote`, `factory.rs:271-290`).
- Tests: 42 tests in `crates/rally-tui/src/app/factory_tests.rs` and 8 in
  `rally_factory.rs`, all fixture/mock based. The PTY probe recorded in
  `plan/team-collaboration/README.md:162-169` was a synthetic board in an isolated database, not a
  live-provider team.
- Release status: on `main` only. `git tag` is empty; whether the installed `~/.local/bin/rally`
  contains it is UNKNOWN and outside this audit.
- **Unmerged follow-up**: `fix/factory-receipts` (`49fc2e7`, "project team message delivery
  receipts", 7 files, 649 insertions) adds message-delivery receipts to the factory projection.
- **Stale doc**: `plan/factory-board/README.md:6-7` still says "Status: design validated ...
  No code written." That is contradicted by the files above.

---

## 4. Classification table

`Released` here means **merged to `main`**; the repository has no tags (`git tag` printed
nothing), so no versioned release or installed binary can be confirmed.

| Feature | Classification | Evidence |
|---|---|---|
| Reactive provider failover router | Implemented on main · Unit tested (34) · Integration tested: none found · Live-provider: no · Released to main | `router.rs`; tests `router.rs:1011+` |
| Account scheduler (slot pool + quota chooser) | Implemented on main · Unit tested (22) · Integration tested (`crates/rally-core/tests/account_scheduler.rs`, 1 test, injected quota source) · Live-provider: no · Released to main (#80) | `scheduler.rs`; `docs/phases/67,74,76,99` |
| Triage solo/team guard | Implemented on main · Unit tested (14 + host tests) · Integration: none found · Live: no · Released | `triage.rs`; `host.rs:1802-1813`; `docs/phases/87` |
| Staffing ladder + model allowlist | Implemented on main · Unit tested (19) · Integration: none found · Live: no · Released | `ladder.rs`; `subagent.rs:623-676`; `docs/phases/88` |
| Subagent model selection / cross-provider dispatch | Implemented on main · Unit tested (in `subagent.rs`) · Integration: only through the scripted-provider team test · Live: no · Released | `subagent.rs:623-676,854-884` |
| Team generation, peer messaging, task board, claims, review (base) | Implemented on main (#79) · Unit tested · Integration tested with a **scripted provider** (`team_collaboration_runtime.rs`) and fake-host tool tests · Live-provider: no · Released to main | `team.rs`, `host.rs`, `team.rs`/`subagent_control.rs`; `docs/phases/98` |
| Reviewer agent + review tool + 3-cycle limit (base) | Implemented on main · Unit tested (parser 12, host review logic) · Integration proof: only on unmerged `fix/team-review-proof` · Live: no · Released to main | `agent.rs:187-210`, `reviewer.rs`, `host.rs:1527-1642` |
| Team skill (built-in `team` skill) | Planned in `plan/team-collaboration` · Implemented on unmerged `feat/team-skill` · Unit tested on that branch · Not released | `git show feat/team-skill` (4 files, 348 insertions) |
| Team admission fix (running-only cap, Lead tool scope) | Implemented on unmerged `fix/team-admission` · Tested on branch (phase 102 records 12 collaboration tests) · Not released | `ef200d8`; `docs/phases/102` on that branch |
| Review-loop authority/runtime proof | Implemented on unmerged `fix/team-review-proof` · Integration tested on branch (2 new test files, 776 lines) · Not released | `e593204` |
| Concurrent claim/write-fence proof | Implemented on unmerged `fix/ownership-race` · Integration tested on branch (283-line test) · Not released | `4be36b9` |
| Factory board (snapshot API + TUI) | Implemented on main (#79) · Unit tested (42 TUI + 8 backend) · PTY probe documented but synthetic · Live: no · Released to main | `rally_factory.rs`, `factory.rs`, `factory_view.rs`; `docs/phases/77,78,80,83,84,85,98` |
| Factory message-delivery receipts | Implemented on unmerged `fix/factory-receipts` · Tested on branch · Not released | `49fc2e7` |
| Task worktree isolation, `.rally/team.md`, legacy path claims | Implemented on main · Integration tested (`subagent_task.rs`, 13 tests) · Live: no · Released | `subagent.rs:155-454`; `docs/phases/74,92` |
| Seeded child context (`context: "seed"`) | Implemented on main · Test coverage: Unknown (not measured here) · Released | `subagent.rs:87-99,600-618,932-939`; `docs/phases/93` |
| Restart recovery of team wakes / task ownership | Implemented on main · Unit tested (`host.rs:2428-2448`, `restart.rs`) · Integration: none found · Live: no · Released | `restart.rs:62-96,396-409` |
| Bounded total effort per team, live-provider team validation, human validation, release provenance | **Planned** (unchecked on the roadmap) | `plan/team-collaboration/roadmap.md:54-56,90-101,138-177` |

---

## 5. Unmerged branches, plan-only features, documentation discrepancies

### 5.1 Truly unmerged content (from `git cherry`)

| Branch | Commit(s) not on main | What it carries |
|---|---|---|
| `feat/team-skill` | `6b337b8` | built-in `team` skill (`assets/skill/team.md`, `skills.rs`) |
| `fix/team-admission` | `ef200d8` | running-worker-only active cap, Lead keeps orchestration tools, role-scoped opaque writes |
| `fix/team-review-proof` | `e593204` | reviewer correction-loop authority + runtime tests, reviewer tool scoping |
| `fix/ownership-race` | `4be36b9` | concurrent claim / write-fence ownership test |
| `fix/factory-receipts` | `49fc2e7` | factory team-message delivery receipts |
| `integration/team-hardening` | the five above, merged | integration branch for team hardening |
| `feat/callback-branding` | `83defd3` | sign-in callback page branding |
| `feat/fleet-session-dir`, `feat/release-workflows`, `feat/100milionseek-route`, `backup/*`, `old/control-plane-20261126` | 1–2 each | unrelated work (fleet rail, CI/release workflows, key pool, connect control plane) |

Branches whose **tip** is not merged but whose **content** is already on main: `feat/team-messaging`
(patch-equivalent to #79), `feat/factory-board`, `feat/zen-bun-transport`, `feat/zen-free-default`,
`feat/no-opencode-config`, `feat/context-budget`, `fix/key-pool-scheduling`,
`fix/scheduler-sticky`, `fix/plan-index-race`, `fix/selection-pane-bounds`, `feat/port-key-pool`,
`feat/rail-click-jump`, `feat/rename-opencode-identifiers`, `main-tmp`. They show up in
`git branch --no-merged main` but `git cherry main <branch>` marks every patch as already applied.

Worktree hygiene (AGENTS.md "a worktree that outlives its merged branch is a bug"): worktrees for
already-merged content still exist for `factory-board`, `zen-bun-transport`, `zen-free-default`,
`no-opencode-config`, `context-budget`, `scheduler-sticky`, `key-pool-scheduling`,
`team-messaging`, and `/var/tmp/rally-main` is a detached HEAD at an old main (`2acc1ab`)
(`git worktree list`). The main checkout itself is on `feat/rename-opencode-identifiers`
(`4ded765`), not on `main`.

### 5.2 Features that exist only in plans (or only on branches)

- Total team effort/cost bound, live correction-loop acceptance, live-provider collaboration,
  restart/cancel acceptance and human validation are unchecked in
  `plan/team-collaboration/roadmap.md:54-56,90-101,138-177`.
- The team skill exists only on `feat/team-skill`; factory receipts only on
  `fix/factory-receipts`; the admission and review proofs only on their branches.
- `docs/phases/102-finished-workers-stop-consuming-active-slots.md` exists only on
  `fix/team-admission` / `integration/team-hardening` (verified with
  `git diff --name-only --diff-filter=A main...<branch> -- docs/phases`); it is not on main.
- `docs/phases/99-session-bound-credential-pool-admission.md:48` says the team-branch tests do not verify "this unmerged scheduler code"; that content is now patch-equivalent to main via #80, so the statement is historical.
- I found no `docs/phases` entry on main that describes unmerged code as merged. The inverse
  problem exists: entries and plans on main describe merged work as pending (below).

### 5.3 Documentation vs implementation

| # | Document says | Code/state says | Evidence |
|---|---|---|---|
| 1 | `context.md:140` the provider router is "opt-in through the `router` key" | On by default; `enabled:false` is the opt-out | `router.rs:5-8,312,1080-1096`; `docs/phases/47-failover-is-on-by-default.md` |
| 2 | `context.md:145-147` a failover switch is announced in the transcript | Switches are `tracing::debug!`, deliberately not transcript events | `router.rs:983-997`; `docs/phases/96-the-chat-stops-narrating-account-switches.md` |
| 3 | `runner.rs:1052` comment: router "Disabled by default" | On by default | `router.rs:312` |
| 4 | `context.md:209-210` "A team (Lead → teammate) needs `experimental.subagent_depth: 2`" | Depth counts the caller's ancestors, so a **root** Lead (depth 0) spawns direct children at the default 1; only a Lead that is itself a child (depth ≥ 1) needs 2 | `subagent.rs:741-755` |
| 5 | `context.md:246` "`writeScopes` is stored but not enforced" | Enforced for direct file tools through the team write fence | `host.rs:709-737,1987-2070`; `file_access.rs:115-139` |
| 6 | `context.md:245-246` board tools are "Advertised only to a task root" | Board tools are advertised to every session; only Phase C controls are lead-advertised | `team.rs:17-20` (docstring), `subagent_control.rs:270,384-388,601,692,746` |
| 7 | `context.md:170-174` credential selection is not per session | Scheduler bindings are persisted per session in kv | `models.rs:999-1004,1142`; `runner.rs:1606-1608` |
| 8 | `plan/factory-board/README.md:6-7` "No code written" | Factory board shipped | `rally_factory.rs`, `factory.rs`, `factory_view.rs`, `docs/phases/98` |
| 9 | `plan/team-collaboration/README.md:3-11` "not a shipped feature ... release ... pending"; roadmap has every box unchecked | Merged to main in `be519ca` (#79) | `git log -1 be519ca`; `git merge-base --is-ancestor be519ca main` succeeded |
| 10 | `docs/phases/98:3-8` status "local implementation ... release remain pending" | Same: merged later, no entry corrects it | `git log -- docs/phases/98...` shows only `be519ca` |
| 11 | `subagent_control.rs:250` "Up to 8 members" | A generation can hold Lead + 8 workers + 1 reviewer | `team.rs:20-21,354-362`; `rally-tools/src/host.rs:16` |
| 12 | `subagent.rs:722-726` refuses at 8 members with role `"member"` | CoreHost never assigns role `"member"` (it is `lead`/`teammate`/`reviewer`), so this precheck cannot fire; core admission still caps | `host.rs:489-494`; `team.rs:257-261` |
| 13 | `plan/team-collaboration/README.md:73-75` calls 64/16 "unapproved starting values" needing a design decision | They are now hard constants with no config key | `team.rs:12-13`; `rally-config/src/schema.rs:1840-1891` has no team budget key |
| 14 | `plan/subagent-idea/subagent-teams.md:3` "implemented — every phase landed" | Code is on main, but the roadmap's acceptance gates and live validation are not met | `plan/team-collaboration/roadmap.md:138-177`; no live-provider tests |
| 15 | `plan/team-collaboration/README.md:154-171` validation build `v20261205.011619+5123e34` | No tags exist; the SHA is a branch base, not the feature commit | `git tag` empty; `git show -s 5123e34` is "fix(scheduler): keep a healthy key..." |

### 5.4 Verification not performed in this audit

The full workspace suite was not re-run (the audit is read-only and running it would write build
artifacts). The test counts above come from reading `#[test]`/`#[tokio::test]` markers. Claims in
`docs/phases/98` about 4,037 passing tests are therefore **UNKNOWN/not independently verified**
here; the record itself says they were run on `wt/team-messaging` on 2026-12-05.
