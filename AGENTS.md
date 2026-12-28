# AGENTS.md - Rally

Guidelines for agents and humans working on Rally. This is how we work:
research the best harnesses, benchmark before improving, prove it with real
tests, show screenshots, and only then ship.

## Repository

- Public repository: https://github.com/0xSSfL/rally
- Read `README.md`, `docs/BUILDING.md`, and the relevant crate documentation
  before making changes.
- Use the authenticated `gh` CLI for GitHub work, not the connector.
  Batch approvals; do not spam approval prompts.

## How we work

- Keep Rally cloned on the agent computer and do all work in worktrees
  there, one branch per round, one PR per round.
- Finish the work, then show screenshots first. Create or update the PR
  only after the owner says nice / approves the screenshots. Merge only
  on the owner's word. No release or tag without explicit approval.
- After a merge, clean up: verify the PR is merged (state + head SHA,
  local `origin/main` can be stale) and the worktree is clean, then
  remove the worktree and merged local branch. Never remove unmerged or
  dirty work. Report space freed by `df` delta, not `du`.
- Keep changes focused; split parallel work by file ownership.

## Research first, reuse before building

- Always research how the top harnesses solve a problem before building:
  Claude Code, Codex, Cursor, Gemini, Grok, Hermes, Pi, OpenCode, Zed,
  VS Code Copilot, Windsurf, Cline, Aider, and papers/blogs on agent
  harness optimization. Anything about harnesses is in scope: GUI, TUI,
  tools, memory, context, browser, terminal, sandbox, subagents, voice,
  speed, builds, notifications.
- Take useful legitimate ideas and implement them originally. Never copy
  proprietary code or assets; principles only.
- Never implement limit evasion: no account/IP rotation, no usage-reset
  tricks, no jailbreaks. Free limits are handled legitimately: detect,
  countdown, approved failover, queue until reset.
- Investigate existing open source before building a new module. Judge
  demonstrated capability, licence, security, portability, CLI/API, and
  cost. Build only for a demonstrated gap.

## Benchmark before improving

- Before adding any improvement, run a benchmark on the current code.
  If no benchmark exists for that area, create one first and keep the
  script in the repo.
- After the change, run the same benchmark and compare in an honest
  table: speed, token bytes, success rate, size, memory — whatever the
  change claims to improve.
- If it did not improve, say so plainly. No fake numbers, no synthetic
  samples presented as real results.

## Real tests, always

- Every change needs a real end-to-end test in the actual runtime,
  artifact, model, and host conditions it affects, before merge or
  release. Unit tests, CI green, mocks, and previews are not enough.
- Use a real model for agent-behaviour proof: narration, tools, final
  answer, tokens/time/cost recorded.
- Verify the TUI in a real PTY/tmux session for key, pane, session, or
  terminal changes. Verify GUI changes by interacting, not only static
  screenshots: panels, settings, hover, resize, narrow widths.
- If native/host proof cannot run on the agent computer, label it
  unproven and get the owner's real test of the exact artifact
  (Arch/dwm, phone) before merge or release.
- Keep scratch/test homes isolated from real user config and data.

## Independent review before delivery

- Before anything reaches the owner, an independent reviewer checks the
  actual result: screenshots, video, source, benchmark table.
- Fix findings internally, re-review, then deliver screenshots and the
  honest state: what passed, what is unproven, what needs native test.
- Builder self-scores are not approval. Honest FAIL with evidence beats
  weak PASS.

## Product rules

- Features work by default: no experimental toggles, no future pages.
  If it works, it is on; if it does not exist, do not fake it.
- Clean ChatGPT-like GUI principles: compact sidebar, hover actions,
  narration as the main message before tools, tools collapsed under it,
  working timer stops when work stops, clean named links, share icon
  only, no clutter, no stray scrollbars, no redundant buttons.
- The composer is the old Rally composer bar. Do not replace it with a
  ChatGPT pill.
- New thread: no name form, no agent picker. Default agent/provider/
  effort preselected, title auto-generated from the conversation.
- Agent browser is attached by default, no manual toggle. It controls
  only its isolated agent tab — never the host Chrome/Chromium/Firefox,
  never the user's tab, mouse, keyboard, or focus. If the browser is
  unavailable, say so; never substitute the host browser.
- Explicit browser requests reveal the browser panel live; background
  browser work stays passive and never steals focus.
- Notifications and sounds live on one separated Settings →
  Notifications page. Cards on settings pages are clearly separated,
  never touching like one linked block.
- Dormant sweep frees sleeping sessions/panes/terminals automatically
  and wakes them on click. It never sweeps anything busy, waiting for
  approval or a question, or playing audio.
- Show elapsed time and token rate like the TUI.

## Data ownership and safety

Rally reads and writes only its own directories:
`~/.config/rally/`, `~/.local/share/rally/`, `~/.local/state/rally/`, and
`~/.cache/rally/`. It must never open, migrate, or write another tool's
storage. Imports from other tools are explicit, opt-in, and read-only.

Upstream-compatible names and formats (`.opencode/`, `OPENCODE_*`,
`@opencode/ai/providers/*`, and compatibility version/header surfaces) are
intentional compatibility surfaces. Rally's own database is `rally.db` in its
own data directory.

- Never commit secrets, credentials, personal data, private
  infrastructure details, or generated build artifacts. No secrets in
  repo, memory, chat, or reports.
- Platform independence: Rally belongs to its owner and stays
  replaceable-operator friendly — standard stacks, open formats,
  documented install/run/test/recovery, credentials separate from source.

## Build and test

```sh
cargo test --workspace --no-fail-fast
cargo build --release -p rally
./target/release/rally --version
```

The desktop GUI is a standalone Tauri crate under `crates/rally-desktop`;
see `docs/BUILDING.md` for its system dependencies.
