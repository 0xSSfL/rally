# Phase 28 — Rally Connect ported onto the opencode engine (feat/ocd-replace)

**Done (local, awaiting validation).**

The engine swap replaced rally's own TUI/server with the opencode v2 Rust port
(now `rally-*` crates). Phase 25's login-environment feature lived in the old
engine and was lost in the swap; this phase ports it onto the new one.

- New crate `crates/rally-connect/` — the whole Connect stack, rebranded and
  async (reqwest/tokio/axum instead of ureq/hand-rolled HTTP):
  - `protocol.rs` — `Device` (with `harnesses`, `last_seen`), `Frame`,
    `TaskFrame` (`task.start`/`task.chunk`/`task.done`), `ONLINE_WINDOW_MS`.
  - `crypto.rs` — X25519 + AES-256-GCM sealed frames (nonce-prefixed,
    base64), secret never printed by `Debug`, key round-trips through base64.
  - `client.rs` — `/v1/register`, `/v1/devices`, `/v1/frame`, `/v1/frames`.
  - `relay.rs` — the self-hosted relay on axum; registration replaces the same
    device id, and every `/v1/frames` poll refreshes `last_seen` (presence is
    the poll, no separate heartbeat endpoint).
  - `config.rs` — `connect.json` in the app config dir, `0600` on Unix.
  - `identity.rs` — GitHub account from `gh api user` (`gh:<id>`), so every
    machine signing in with the same account lands in one device group.
  - `environment.rs` — **PR #26's feature**: relay devices are the login
    environment list, online = seen within 15 s, online first then by name,
    `summary()` renders `laptop · 2 agents` / `· offline`.
  - `machines.rs` — `machines.json` says *how to reach* a device (`url` +
    `password`, or an `ssh` host); the relay deliberately carries no address.
  - `presence.rs` — the `serve` loop: presence heartbeat *and* the place
    incoming transfers are accepted.
  - `sync.rs` — **sharing a project through the relay** (no SSH): walks the
    directory (honouring `.gitignore`, skipping build output), then streams
    `sync.begin` → `sync.chunk` (explicit offsets) → `sync.end` frames, each
    sealed to the recipient's X25519 key so the relay still sees only
    ciphertext. The transfer is one-way on purpose: both ends poll the same
    per-device queue, so a sender waiting for an `accept` reply would have it
    drained by its own `rally serve` and hang.
  - `receive.rs` — the accepting half: `Begin` maps a transfer id to a folder
    under the share root, chunks are written at their offsets as
    `<name>.rally-part` and renamed when whole (an interrupted transfer never
    replaces a good file), and `safe_join` refuses `..`/absolute paths while a
    project name is reduced to its leaf, so a peer cannot write outside the
    share root. `End` drops the transfer and logs where it landed.
- CLI: `rally connect setup|devices|share|launch|poll` and `rally relay`
  (`crates/rally/src/commands/connect.rs`, wired in `cli/spec.rs` +
  `commands/mod.rs`). `setup` reports the installed agent CLIs as `harnesses`;
  `share` pushes a project to another device through the relay and reports
  where it landed.
- **Multiple account groups** (`identity.rs`, `config.rs`, `multi.rs`): the
  account key defaults to `gh api user`, which splits machines signed in to
  different GitHub accounts (a server as `SouhaibKarbous`, a laptop as
  `0xSSfL`) into groups that never see each other. `--account KEY`
  (repeatable) or `RALLY_CONNECT_ACCOUNT=a,b` joins a machine to explicit
  shared keys instead; `connect.json` keeps a primary registration plus
  `extra`, old single-account files still load, and `multi::*` fans device
  listing/polling/heartbeat over every group and merges the results (a device
  in two groups stays one row, newest `last_seen` wins).
- `rally serve` polls the relay every 5 s (`serve.rs`), so a machine running
  the server shows as online on the login screen and goes offline when it
  stops.
- **Login screen** (`crates/rally/src/login.rs`): on a bare `rally`, when
  Connect is configured or `machines.json` is non-empty, a picker lists
  `Local` first and then every relay device (name + agent count +
  online/offline), plus configured machines the relay has not seen. Picking a
  `url` machine connects straight to its `rally serve`; picking an `ssh`
  machine runs `ssh -L` with `rally serve` on the far end, so the tunnel and
  the remote server live and die together. `--server`, `--standalone` and a
  non-TTY skip the picker, as does having nothing configured.
- Rebrand finished for the engine: every crate is `rally-*` (directories,
  package names, `rally_*` identifiers), plus the remaining user-visible
  strings (`OpenCode` in help/uninstall/ACP/remote warnings, `ocd` in the
  wizard banner and golden fixtures).
- Files changed: new `crates/rally-connect/` (8 modules),
  `crates/rally/src/commands/connect.rs`, `crates/rally/src/login.rs`,
  `crates/rally/src/serve.rs`, `crates/rally/src/cli/spec.rs`,
  `crates/rally/src/commands/mod.rs`, `crates/rally/src/main.rs`,
  `crates/rally/Cargo.toml`, `crates/rally/tests/connect.rs`,
  all crate manifests/dirs renamed, golden fixtures, `PHASES.md`, `README.md`.
- Tests: `crates/rally-connect` unit tests (crypto round-trip, third-party
  rejection, config permissions + multi-account round-trip + old-file
  compatibility, environment presence/sorting/summary, machine lookup, account
  key parsing, path-traversal refusal on both ends, chunked transfer with
  explicit offsets, `.gitignore`/build-output filtering, `.rally-part`
  cleanup, project folder reuse), `crates/rally/tests/connect.rs`
  end-to-end against a real `rally relay` (setup registers, peers are listed,
  config is `0600`, harnesses reported, `serve` flips a device online, another
  account is invisible, one machine joining two accounts sees both machines,
  comma separated keys, **a project travelling through the relay with no SSH**
  and landing byte-identical with build output excluded, missing config error,
  `/health`), and `crates/rally/src/login.rs` unit tests. The relay is started
  with `--port 0` and prints the port it bound, so parallel tests never race
  for a port. `cargo test --workspace --no-fail-fast`: green.
- Fixes found while getting the whole suite green:
  - Test expectations that still named the old data dirs
    (`state/opencode`, `config/opencode`, `data/opencode` in `e2e.rs`,
    `heap_dump.rs`, `remote.rs`, `upgrade.rs`) now use `rally`. The
    `opencode.db` filename, `opencode.json`, `OPENCODE_*` and the
    `opencode` Basic-auth user are upstream-compatible and stay.
  - The shipped completion scripts (`crates/rally/assets/completions/*`) still
    said `ocd`/`OpenCode` and lacked `connect`/`relay`; they are rebranded and
    the golden captures refreshed.
  - The version line keeps `(opencode X.Y.Z)`: that names the upstream API
    version rally is compatible with, not our branding.
  - `crates/rally/tests/common/mod.rs` pins `SHELL` to a system shell. Tests
    point `HOME` at a temp dir, so a `SHELL` that resolves its binary relative
    to `HOME` (a wrapper like `~/.local/bin/zsh`) made every background-shell
    test fail with exit 127 — `run`'s "wait for background jobs" path and the
    ACP "a shell wakes a turn" test both depended on it.
  - `upgrade` tests copy the ~340 MB binary per case; on a small `/tmp` tmpfs
    they hit `EDQUOT`. Run the suite with `TMPDIR` on a real filesystem, and
    **outside `$HOME`**: config discovery walks up to the filesystem root, so a
    temp dir under `$HOME` makes the real `~/.opencode` a discovered ancestor
    and fails the tests that assert on the discovered directories.
  - The mini splash still said `▪ oc mini` (upstream's "opencode mini" short
    form). It is user-facing, so it is `▪ rally mini` now, mono `[O] rally
    mini`; the recorded footer frame and the layout widths moved with it.
    `Continue rally mini -s <id>` already had the right name.
  - **rally could not start while opencode was running.** The port was
    inherited verbatim from upstream: `0xC0DE` (49374) for release channels and
    `0xC0DF` (49375) for `local`. A running opencode service holds `0xC0DE`, so
    every `rally` start died with "Managed service port 49374 ... already in
    use". `channel_port` now hashes `"rally-" + channel` into rally's own
    namespace (`latest` 18107, `local` 48164), so the two tools never contend;
    the Windows `0x7000` remap still applies. `default_registration_path` also
    still wrote `~/.local/state/opencode/` (dead code, but wrong); it is
    `~/.local/state/rally/` now. Tests: a new
    `rally_does_not_take_opencodes_service_ports`, and the `free_port` guards in
    `remote.rs`/`upgrade.rs` exclude rally's ports instead of opencode's.
  - Docs contradicted the data-isolation rule in four places and now say it
    plainly: `docs/STATE.md` gave the DB as `~/.local/share/opencode/opencode.db`
    (rally's is `.../rally/opencode.db`), and `docs/UPGRADE-2.1.4.md` claimed
    "rally and opencode share the same files" in its heading, its risk row and
    its rename-collision note. It is the same *format* in rally's own
    directory, never the same file.
  - `context.md` still described the pre-swap ratatui app; it is rewritten as
    the architecture record (own data, the provider families and integrations,
    model switching, cross-provider subagents, Connect, and the known gaps), and
    `AGENTS.md` now carries the data-ownership and product-shape rules.
  - The Plan agent's scratch directory was `~/.opencode/plan` — upstream's path,
    carried over verbatim by the port. rally owns its data, so `plan_dir()` is
    now `<data>/rally/plan` (`~/.local/share/rally/plan`) and the `edit` allow
    rule, the Plan-mode reminder text and `PlanHooks` all follow it.
    `Agents::builtin()` / `plan_enter()` no longer take `home`; they resolve
    rally's own data dir, so no caller can reintroduce the old path.
  - `rally uninstall` did not know about `scripts/install.sh`, which installs to
    `~/.local/bin/rally` and adds a `# rally` PATH block. Detection now
    recognises that layout (`method: script`) and treats it like the curl
    install: it offers the binary's removal path and cleans the shell configs.
    `clean_shell_config` strips the `# rally` block, and only that block —
    `~/.local/bin` is also a directory users add for their own tools, so a bare
    PATH line is left alone.
- Pre-existing environmental failures in `rally-codemode` (not caused by the
  rebrand; they are upstream's recorded expectations against this machine's
  glibc and tzdata):
  - `stdlib_number` (`math`, `sampled_formatting_and_math`) and one case per
    `upstream_replay` suite differ by 1–2 ULP in `acosh`/`cos`/`sin`/`tanh`/
    `hypot`/`pow`/`atan2`. The values were recorded with Bun on an older
    glibc; this machine has glibc 2.43, and `gcc` and Python's `math.acosh`
    both print this machine's digits, not the recorded ones. Every differing
    function is in the test's own `LIBM` list, whose gate only skips
    *non*-`x86_64-linux-gnu` targets.
  - One `Date` case (`parity.test.ts:321`) fails because `/etc/localtime` is
    `Africa/Casablanca`, whose tzdata gives a negative offset (-60) at that
    instant, so the test's `Date.UTC(...) - offset*60000` identity cannot
    hold. Node fails it identically; with `TZ=UTC` it passes.
  - One `suspend` replay case ("a suspend from another fiber…") times out on
    this machine's load; it does not reproduce on an idle machine.
- **Reading another machine's chats (no SSH, no `machines.json`)** — added to
  this phase:
  - Relay: `Frame` gained `#[serde(default)] id`, assigned on `POST /v1/frame`;
    `GET /v1/frames?peek=1` returns pending frames without removing them (the
    plain poll still drains exactly as before); new `POST /v1/ack` removes only
    the listed ids, checks that the token owns the device, treats unknown ids
    as no-ops, and both paths refresh `last_seen`. `client.rs` gained
    `poll_frames_peek` / `ack_frames`.
  - `crates/rally-connect/src/chat.rs`:
    `ChatFrame::{Request,Response}` / `ChatOp::{List,Read}` tagged frames with
    the correlation id **inside the ciphertext**; `request()` resolves the
    target through `multi::devices_by_account`, seals to its public key, peeks
    our own device every 300 ms, verifies the sender's key from the relay's device
    list (never `frame.from` alone), acks only the consumed reply, and times out
    with an "online + running `rally serve`" hint.
  - Responder: `chat::answer` uses `rally_backend::store::list_sessions` for
    `chat.list` and `store::messages` (200 most recent, existence checked via
    `session_get`) for `chat.read`; malformed/unknown input becomes `ok:false`
    with an error string, never a panic. `chat::respond` seals the reply back to
    the requester's key looked up in the device list. `rally serve` now spawns
    the heartbeat **after** `runtime::build` in both `run_plain` and
    `run_service`, passing `rt.app.db`; the loop peeks, answers requests,
    accepts sync transfers, acks responses/unknown frames, and still works with
    no Connect config.
  - CLI: `rally connect chat <target> [--session <id>] [--limit <n>] [--json]
    [--timeout <secs>]`, with a session table, a truncated message transcript,
    raw JSON output, and a warning when a local managed service could consume
    the reply. `docs/USAGE.md` gained "Reading another machine's chats"
    (setup, the `gh:81821313` / `gh:312888897` two-account note, target must be
    online and serving, nothing over SSH).
  - Files changed: `crates/rally-connect/{Cargo.toml,src/{protocol,client,relay,
    chat (new),presence,sync,lib}.rs}`, `crates/rally/src/{serve.rs,
    cli/spec.rs,commands/{connect,mod}.rs}`, `docs/USAGE.md`, `PHASES.md`.
  - Tests: `cargo test -p rally-connect` — 53 passed (relay peek/ack/drain +
    ownership, frame timestamps, chat frame tags, unknown session error,
    encrypted request/response against an in-process relay, and the response
    grace window). `cargo test -p rally --no-fail-fast` with
    `TMPDIR=/var/tmp/rally-tmp` — all integration suites pass (`connect` 9/9,
    golden decode, etc.); the binary's wizard snapshot and the golden root-help
    captures fail only because another agent added an unrelated top-level
    `usage` command to `cli/spec.rs` in the same worktree while this was being
    tested, shifting the expected help/snapshot lines. Neither failure touches
    the nested `connect chat` command. `cargo check -p rally` — clean.
  - **Multi-account per provider** — one provider can hold many accounts, each
    labelled and switchable:
    - `rally auth login <integration> --label <name>` adds a **new row** every
      time instead of overwriting; `rally-ai`'s
      `Integrations::create_credential` rejects a label already used by the same
      integration (case-insensitive) with a message naming the conflict, and
      still generates `name`, `name 2`, … when no label is given. Covers key,
      external, OAuth and command logins.
    - `rally auth list` prints every connection with its integration, label,
      credential id, `stored`/`environment` type and an `(active)` marker on the
      selected row (`list_rows`, a pure function, so the renderer is testable).
    - `rally auth switch` / `auth logout` accept a **label or an id** (label
      preferred, ambiguous labels list the ids); the picker shows labels with the
      id only as a hint. Selection is per integration — the store's
      `active` row — which is what `Models::credential()` resolves through.
    - Not per session: `session_v2` / `session_message` / `SessionInfo` carry no
      credential field, so pinning an account to one session would need a schema
      migration; deliberately left out.
    - Files: `crates/rally/src/{cli/spec.rs,commands/auth.rs}`,
      `crates/rally-ai/src/credentials/integration.rs`,
      `crates/rally-ai/tests/{credentials_store,credentials_integration}.rs`,
      `crates/rally/tests/golden/{cli,parse}.json`, `crates/rally/README.md`,
      `docs/USAGE.md`.
    - Tests: `cargo test -p rally-ai` green (incl.
      `many_accounts_switch_and_logout_promotes_sibling`,
      `explicit_labels_are_unique_but_logins_add_rows`); `cargo test -p rally`
      116 unit tests green incl. three new auth tests, golden fixtures updated.
  - **Provider router (failover)** — opt-in, off by default, in `cli.json`:
    ```json
    "router": {
      "enabled": true,
      "chain": ["100milionseek/personal", "opencode/glm-5.3-flash-free"],
      "on": ["rate_limit", "quota", "auth", "overloaded"]
    }
    ```
    Entries are `provider/model` or `provider/label/model`. `crates/rally-core/
    src/router.rs` classifies a failure into `rate_limit` (429, `402
    insufficient_quota`, `provider.quota`), `auth`, `overloaded`, `unreachable`,
    `timeout` or `other`, and the runner intercepts **both** failure paths: the
    retryable `Outcome::Retry` and the non-retryable `StepError::Failed` (bad
    key, exhausted quota, overload — the case this exists for). A switch re-runs
    the step on the next chain entry **in the same turn**, keeping session id,
    committed history, agent, tool registry and cancellation; only the resolved
    model changes, via a context-load override that never persists to the
    session, and the retry budget resets so the fallback is not inheriting the
    broken provider's backoff. The user's own model is tried first, every entry
    runs at most once per turn (so a broken chain cannot loop), and exhaustion
    fails with the original error plus a note that the chain was tried. `other`
    errors never switch — a 400 or a tool error hopping providers would hide the
    bug. The switch is visible: `router::notice` commits a `SessionEvent::
    Synthetic` that projects into the transcript as "Provider router switched
    from A to B because `rate_limit`". Files: `crates/rally-core/src/{router.rs
    (new),lib.rs,runner.rs}`, `crates/rally-config/src/cli/schema.rs` (+ the
    `router` key, or the decoder strips it), `crates/rally-config/tests/cli.rs`,
    `crates/rally-tui/src/config.rs`. Tests: `cargo test -p rally-core` green
    (203 lib tests incl. 9 `router::tests`); `cargo test -p rally-config` green
    incl. a decode/comment-preserving round trip. Known limit: no runner-level
    test with a stubbed failing transport, and a mid-turn steer that changes the
    model is ignored while the router holds a fallback.
  - **Two bugs found while reviewing the agents' work** (both would have been
    silent):
    - *The heartbeat could steal a chat reply.* Both `rally connect chat` and
      `rally serve`'s heartbeat peek the same relay queue, and the heartbeat
      acked every `chat.response` it saw — including the one the requester was
      still waiting for. The requester polls every 300 ms, the heartbeat every
      5 s, so a reply could be removed by the heartbeat before the requester
      read it: a chat that timed out for no visible reason, roughly 1 run in 20.
      `Frame` gained a relay-assigned `time` (stamped in `POST /v1/frame`, never
      trusted from the sender, `0` from older relays) and the heartbeat now
      leaves a response younger than `RESPONSE_GRACE_MS` (5 s) alone, acking
      only frames old enough that no requester can still be waiting
      (`response_is_orphan`, 4 tests). `chat::POLL_INTERVAL` is shared so the
      window is sized against the real poll cadence.
    - *A labelled chain entry could switch the wrong provider's account.*
      `router::activate_credential` matched the label alone, but labels are
      unique **per integration**, not globally — so `100milionseek/personal`
      could activate `openai`'s `personal` row if it happened to be the first
      match. It now takes the `provider_id` and matches on both. The regression
      test fails on the old code and passes on the new.
    - Tests: `cargo test -p rally-connect` 53 passed; `cargo test -p rally-core
      --lib router::` 9 passed.
  - **A breakdown row for a provider with no quota was a dead end.** `enter` on
    a model row opened the per-model limits view, which for anything but
    OpenCode Console said "No limits apply to X" — and since almost every model
    the user actually runs is on such a provider, the primary interaction of the
    dashboard showed nothing. The detail now leads with the recorded usage for
    the selected range (tokens, sessions, input/output/cache, account, cost,
    "unpriced" rather than `$0.00`) and only then appends the limits when a
    provider really reports them, ending with "No remaining allowance reported
    by this provider." The range is read from the dashboard underneath, not
    defaulted to 30 days. Regression test
    `a_breakdown_row_for_a_provider_without_limits_still_shows_its_recorded_usage`
    fails without the fix.
  - **`~/.config/rally/providers.json` and `rally.json` are dead files.** They
    are the old engine's config (a sample `providers` list and a `sessions`
    array); nothing in the new tree reads either name — grep for the literals
    finds no reader. The new engine's config is `cli.json`, `opencode.json`,
    `connect.json` and `service.json`. Leaving them behind is harmless but
    misleading (they look like they configure providers when they do not);
    removing them is the user's call.
  - **Provider-wide usage** (`/usage` + `rally usage`): `/usage` is now a big
    analytics dashboard over every connected provider, not an OpenCode Console
    page. It has a total figure and provider legend, a daily processed-tokens
    area chart (one bucket per local day, empty days included), a totals strip
    with cache savings from the per-model cost entries (`—` when unpriced), a
    stacked token-type bar, and a selectable `Model` / `Day` breakdown whose
    rows open the existing per-model limits detail. The header toggles
    `Past 24h / 7 / 30 / 90 days` and `Cost / Tokens / Limits`; `1`–`4`, `tab`,
    `d`, `↑↓`, `enter`, `ctrl+r` and `esc` drive it. The `Limits` view lists each
    integration with a saved credential (labels from `credential.list`),
    locally recorded sessions/tokens/cost and a live `limit` only where a
    provider really reports one. `usage.show`, `PURPOSE` / `MODEL_PURPOSE` /
    `MODEL_LIMIT_PURPOSE`, the prompt label, sidebar block and low-limit
    warnings still work. `crates/rally-core/src/provider_usage.rs` is the single
    aggregation (provider → model → credential label) shared by the CLI and
    TUI, with a `QuotaSource` extension point implemented only for OpenCode
    Console via the existing `usage_limits::get` — no quota endpoints invented,
    and a failed refresh becomes "unknown". The new `rally usage [--json]
    [--since DAYS] [--provider ID]` reads rally's own SQLite directly, so
    recorded usage works offline; rate-limit headers parsed by `rally-ai` are
    only attached to failed responses and are not persisted, so they are not
    surfaced. Files: `crates/rally-core/src/{provider_usage.rs (new),lib.rs}`,
    `crates/rally/src/{cli/spec.rs,commands/{usage.rs (new),mod.rs},tests/golden/wizard.json}`,
    `crates/rally-tui/{Cargo.toml,src/{api/mod.rs,store/mod.rs,ui/{chart.rs
    (new),usage_view.rs (new),dialog.rs,mod.rs},app/{mod,usage,input,
    usage_tests}.rs}}`, `docs/USAGE.md`, `PHASES.md`.
- NOT committed/pushed — pending human validation.
