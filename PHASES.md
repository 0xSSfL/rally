# Rally — Phase Log

Rally: one fast app for all your coding agents (Rust + ratatui TUI).

This file tracks the project's progress phase by phase, so any future
session can pick up exactly where we left off.

## How to continue

1. `cd rally` (repo: https://github.com/0xSSfL/rally, branch `main`)
2. `cat AGENTS.md` — rules for working on this project (worktrees,
   phase-per-functionality, one PR per feature)
3. `cat context.md` — full project context: original vision, design
   decisions, status, key files, roadmap
4. `git pull` (if there are remote changes)
5. Pick a phase from `PHASES.md`
6. Run tests: `cargo test`
7. Build and run: `cargo build --release && ./target/release/rally`

Config lives in `~/.config/rally/` (not in the repo).

Everything we work on stays documented in the repo — see the phase log
(`PHASES.md`), the workflow rules (`AGENTS.md`) and the user docs
(`README.md`) — so the project can be continued from any machine or place.

---

## Index

One row per phase. The full entry lives in `docs/phases/NN-slug.md` — open it from the
link in the last column. New phases go on a **new row at the end of the table** (ascending
number), so two branches touch one line each and a rebase resolves in seconds.

| # | Phase | Date | PR | Detail |
|---|-------|------|----|--------|
| 0 | Planning & scaffolding | 2026-11-20 |  | [00-planning-scaffolding.md](docs/phases/00-planning-scaffolding.md) |
| 1 | Core model, config, machines | 2026-11-20 |  | [01-core-model-config-machines.md](docs/phases/01-core-model-config-machines.md) |
| 2 | Local CLI sessions | 2026-11-20 |  | [02-local-cli-sessions.md](docs/phases/02-local-cli-sessions.md) |
| 3 | API backend | 2026-11-20 |  | [03-api-backend.md](docs/phases/03-api-backend.md) |
| 4 | TUI core | 2026-11-20 |  | [04-tui-core.md](docs/phases/04-tui-core.md) |
| 5 | Polish + first GitHub push | 2026-11-20 |  | [05-polish-first-github-push.md](docs/phases/05-polish-first-github-push.md) |
| 6 | Agent workflow: AGENTS.md | 2026-11-20 |  | [06-agent-workflow-agents-md.md](docs/phases/06-agent-workflow-agents-md.md) |
| 7 | Import opencode.json providers | 2026-11-20 |  | [07-import-opencode-json-providers.md](docs/phases/07-import-opencode-json-providers.md) |
| 8 | context.md — Full context doc, linked from AGENTS.md | 2026-11-20 |  | [08-context-md-full-context-doc.md](docs/phases/08-context-md-full-context-doc.md) |
| 9 | Remote API sessions | 2026-11-20 |  | [09-remote-api-sessions.md](docs/phases/09-remote-api-sessions.md) |
| 10 | Docs sync | 2026-11-20 |  | [10-docs-sync.md](docs/phases/10-docs-sync.md) |
| 11 | Remote shell environment | 2026-11-20 |  | [11-remote-shell-environment.md](docs/phases/11-remote-shell-environment.md) |
| 12 | Session rename | 2026-11-20 |  | [12-session-rename.md](docs/phases/12-session-rename.md) |
| 13 | Scrollback navigation | 2026-11-20 |  | [13-scrollback-navigation.md](docs/phases/13-scrollback-navigation.md) |
| 14 | Model catalog + picker | 2026-11-20 |  | [14-model-catalog-picker.md](docs/phases/14-model-catalog-picker.md) |
| 15 | Chat orchestration loop | 2026-11-20 |  | [15-chat-orchestration-loop.md](docs/phases/15-chat-orchestration-loop.md) |
| 16 | Fix error rendering | 2026-11-20 |  | [16-fix-error-rendering.md](docs/phases/16-fix-error-rendering.md) |
| 17 | Rendering verification | 2026-11-20 |  | [17-rendering-verification.md](docs/phases/17-rendering-verification.md) |
| 18 | Alternate screen | 2026-11-20 |  | [18-alternate-screen.md](docs/phases/18-alternate-screen.md) |
| 19 | Chats panel: auto-detect chats (local + SSH) | 2026-11-20 |  | [19-chats-panel-auto-detect-chats-local-ssh.md](docs/phases/19-chats-panel-auto-detect-chats-local-ssh.md) |
| 20 | TUI design: pywal palette, sidebar groups, pane chrome | 2026-11-20 |  | [20-tui-design-pywal-palette.md](docs/phases/20-tui-design-pywal-palette.md) |
| 21 | Server switcher | 2026-11-20 |  | [21-server-switcher.md](docs/phases/21-server-switcher.md) |
| 22 | Login screen: logo banner + environment checker + provider pic | 2026-11-20 |  | [22-login-screen-logo-banner-environment-checker-provider-picker.md](docs/phases/22-login-screen-logo-banner-environment-checker-provider-picker.md) |
| 23 | Fix environment check | 2026-11-20 |  | [23-fix-environment-check.md](docs/phases/23-fix-environment-check.md) |
| 24 | Rally Connect | 2026-11-20 |  | [24-rally-connect.md](docs/phases/24-rally-connect.md) |
| 25 | Login environments come from Connect devices | 2026-11-20 | #26 | [25-login-environments-come-from-connect-devices.md](docs/phases/25-login-environments-come-from-connect-devices.md) |
| 26 | Persistent left panel + prefix keys | 2026-11-20 | #25 | [26-persistent-left-panel-prefix-keys.md](docs/phases/26-persistent-left-panel-prefix-keys.md) |
| 27 | Current environment in panel + switch command | 2026-11-20 | #25 | [27-current-environment-in-panel-switch-command.md](docs/phases/27-current-environment-in-panel-switch-command.md) |
| 28 | Rally Connect ported onto the opencode engine | 2026-11-23 |  | [28-rally-connect-ported-onto-the-opencode-engine.md](docs/phases/28-rally-connect-ported-onto-the-opencode-engine.md) |
| 29 | Import chats from other coding apps | 2026-11-23 |  | [29-import-chats-from-other-coding-apps.md](docs/phases/29-import-chats-from-other-coding-apps.md) |
| 30 | Next | 2026-11-23 |  | [30-next.md](docs/phases/30-next.md) *(roadmap, not a functionality)* |
| 31 | Docs: a clean view of rally | 2026-11-23 |  | [31-docs-a-clean-view-of-rally.md](docs/phases/31-docs-a-clean-view-of-rally.md) |
| 32 | Fleet rail is an environment switcher | 2026-11-23 |  | [32-fleet-rail-is-an-environment-switcher.md](docs/phases/32-fleet-rail-is-an-environment-switcher.md) |
| 33 | The fleet rail fits a split pane | 2026-11-23 |  | [33-the-fleet-rail-fits-a-split-pane.md](docs/phases/33-the-fleet-rail-fits-a-split-pane.md) |
| 34 | rally.json becomes rally's primary provider/model config | 2026-11-23 |  | [34-rally-json-becomes-rally-primary-provider-model-config.md](docs/phases/34-rally-json-becomes-rally-primary-provider-model-config.md) |
| 35 | Centered environment picker, connected-environment rail | 2026-11-23 |  | [35-centered-environment-picker-connected-environment-rail.md](docs/phases/35-centered-environment-picker-connected-environment-rail.md) |
| 36 | the rail shows other machines and their agents again | 2026-11-23 |  | [36-the-rail-shows-other-machines-and-their-agents-again.md](docs/phases/36-the-rail-shows-other-machines-and-their-agents-again.md) |
| 37 | switching back, honest chat lists, real fleet counts | 2026-11-23 |  | [37-switching-back-honest-chat-lists-real-fleet-counts.md](docs/phases/37-switching-back-honest-chat-lists-real-fleet-counts.md) |
| 38 | the rail separates environments from agent chats | 2026-11-23 |  | [38-the-rail-separates-environments-from-agent-chats.md](docs/phases/38-the-rail-separates-environments-from-agent-chats.md) |
| 39 | automatic provider failover, remembered across turns | 2026-11-23 |  | [39-automatic-provider-failover-remembered-across-turns.md](docs/phases/39-automatic-provider-failover-remembered-across-turns.md) |
| 40 | switching environments adopts the target machine's directory | 2026-11-24 |  | [40-switching-environments-adopts-the-target-machines-directory.md](docs/phases/40-switching-environments-adopts-the-target-machines-directory.md) |
| 41 | the rail is a live board | 2026-11-24 |  | [41-the-rail-is-a-live-board-active-chats.md](docs/phases/41-the-rail-is-a-live-board-active-chats.md) |
| 42 | the usage dashboard reports real cost and real hours | 2026-11-24 |  | [42-the-usage-dashboard-reports-real-cost-and-real-hours.md](docs/phases/42-the-usage-dashboard-reports-real-cost-and-real-hours.md) |
| 43 | importing a chat works on every environment, over the relay | 2026-11-24 |  | [43-importing-a-chat-works-on-every-environment.md](docs/phases/43-importing-a-chat-works-on-every-environment.md) |
| 44 | an image cap stops a session wedging itself on screenshots | 2026-11-24 |  | [44-an-image-cap-stops-a-session-wedging-itself-on-screenshots.md](docs/phases/44-an-image-cap-stops-a-session-wedging-itself-on-screenshots.md) |
| 45 | the relay streams an SSE answer instead of buffering it | 2026-11-24 |  | [45-the-relay-streams-an-sse-answer-instead-of-buffering-it.md](docs/phases/45-the-relay-streams-an-sse-answer-instead-of-buffering-it.md) |
| 46 | each environment remembers its own workspace | 2026-11-24 |  | [46-each-environment-remembers-its-own-workspace.md](docs/phases/46-each-environment-remembers-its-own-workspace.md) |
| 47 | failover is on by default, and findable in Settings | 2026-11-24 |  | [47-failover-is-on-by-default.md](docs/phases/47-failover-is-on-by-default.md) |
| 48 | the rail is live-only | 2026-11-24 |  | [48-the-rail-is-live-only.md](docs/phases/48-the-rail-is-live-only.md) |
| 49 | a finished agent notifies | 2026-11-25 |  | [49-a-finished-agent-notifies.md](docs/phases/49-a-finished-agent-notifies.md) |
| 50 | `alt+↑` selects the transcript, not the left rail | 2026-11-25 |  | [50-alt-up-selects-the-transcript.md](docs/phases/50-alt-up-selects-the-transcript.md) |
| 51 | the rail hides inactive environments too | 2026-11-25 |  | [51-the-rail-hides-inactive-environments-too.md](docs/phases/51-the-rail-hides-inactive-environments-too.md) |
| 52 | one build location and a fast profile | 2026-11-25 |  | [52-one-build-location-and-a-fast-profile.md](docs/phases/52-one-build-location-and-a-fast-profile.md) |
| 53 | the model picker tells the truth | 2026-11-25 |  | [53-the-model-picker-tells-the-truth.md](docs/phases/53-the-model-picker-tells-the-truth.md) |
| 54 | a remote chat keeps its model choice local | 2026-11-25 |  | [54-a-remote-chat-keeps-its-model-choice-local.md](docs/phases/54-a-remote-chat-keeps-its-model-choice-local.md) |
| 55 | a driver's credential reaches the chat it drives | 2026-11-26 |  | [55-a-drivers-credential-reaches-the-chat-it-drives.md](docs/phases/55-a-drivers-credential-reaches-the-chat-it-drives.md) |
| 56 | the usage dashboard counts the messages in the range | 2026-11-26 |  | [56-the-usage-dashboard-counts-the-messages-in-the-range.md](docs/phases/56-the-usage-dashboard-counts-the-messages-in-the-range.md) |
| 57 | usage is attributed to the account that served it | 2026-11-26 |  | [57-usage-is-attributed-to-the-account-that-served-it.md](docs/phases/57-usage-is-attributed-to-the-account-that-served-it.md) |
| 58 | rally names its own database | 2026-11-26 |  | [58-rally-names-its-own-database.md](docs/phases/58-rally-names-its-own-database.md) |
| 59 | `write` takes the transaction lock | 2026-11-26 |  | [59-write-takes-the-transaction-lock.md](docs/phases/59-write-takes-the-transaction-lock.md) |
| 60 | the trust boundary is a command, not a hand-edited file | 2026-11-27 |  | [60-the-trust-boundary-is-a-command.md](docs/phases/60-the-trust-boundary-is-a-command.md) |
| 61 | a remote rail row opens on one click | 2026-11-27 |  | [61-a-remote-rail-row-opens-on-one-click.md](docs/phases/61-a-remote-rail-row-opens-on-one-click.md) |
| 62 | the picker audit closes three gaps | 2026-11-27 |  | [62-the-picker-audit-closes-three-gaps.md](docs/phases/62-the-picker-audit-closes-three-gaps.md) |
| 63 | a driver's provider definition travels with the turn | 2026-11-27 |  | [63-a-drivers-provider-definition-travels-with-the-turn.md](docs/phases/63-a-drivers-provider-definition-travels-with-the-turn.md) |
---

## Next

- Optional, not yet agreed: a non-overflow HTTP `400` (an image-count rejection, for instance) must
  not be able to wedge a session. The cap in Phase 44 prevents the case we know of; this would be
  the general guard.
- Live testing of streaming and import against `scraping` (`host-1071b0fd`) is blocked until it gets
  a binary built elsewhere: no Rust toolchain there, glibc 2.39 against 2.44 here, no musl target
  and no zig.
