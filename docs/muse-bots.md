# Muse Bots (prototype)

Multiple personal Muse (muse.ai) bots inside Rally, each an ordinary
task/thread with its own memory, skills and schedules, connected over
Muse Network. Original implementation informed by public project descriptions
(muse-app, MuseFamily, muse-studio, BotArk — MIT per GitHub API
2026-12-31; PandaCode — MIT-plus-commercial-fork addition). No copied
code or assets.

## State: mock transport

Personal Muse has no public API. The real adapter would speak Muse's
internal web protocol from a session the user established by signing in
interactively. That adapter does **not** exist yet. This round ships:

- Core types + `MuseTransport` interface (`lib/museBots.ts`): bots,
  peers, rooms, dispatch, approvals, invites.
- `MockMuseTransport`: deterministic, in-memory, every bot flagged
  `sample: true`, results labelled mock. No network, no credentials.
- Bots page (`/bots`): roster with status/quota/memory/skills/schedules,
  dispatch, approval queue, Muse Network peers/rooms/invite, and the
  add-a-Muse sign-in flow under review.

## Guardrails

- **No credential handling.** Sign-in is interactive in an isolated
  window; Rally never asks for a password or pasted cookie. Secret-shaped
  input is rejected, never stored or logged. A real session belongs in
  the OS keychain (0600 file fallback) inside Rally's own data dirs.
- **No limit evasion** (AGENTS.md). Bots are distinct roles/accounts the
  user owns. At a usage limit, work queues until reset — never rotated
  to another account, no IP/account rotation tricks.
- **Approvals stay with the user.** Consequential bot actions surface in
  Rally and block until the user decides.

## Risks of the real adapter (honest)

- Unofficial internal protocol: can change or break without notice.
- Account/ToS risk: automation of a personal account may violate Muse's
  terms; use dedicated accounts per bot, never the user's main account
  for experiments.
- Session-cookie custody is the security-critical piece: keychain,
  redaction everywhere, no secrets in repo/logs/chat.

## Benchmark

Baseline: no Bots surface existed. Prototype dispatch round-trip
(mock, 100 dispatches, asserted in `museBots.test.ts`): < 5 ms per
dispatch. This measures only local lifecycle logic; a real adapter's
latency is unmeasured until an account is connected.

## Needs the owner

A dedicated Muse account and an interactive sign-in test on Arch to
build and prove the real transport. Until then: prototype only, no
fake feature claims.

## Ship gate

Prototype/screenshot branch only. Per AGENTS.md product rules, Bots must
not ship in a release build until the real transport is proven on a
dedicated account — no future/fake pages.
