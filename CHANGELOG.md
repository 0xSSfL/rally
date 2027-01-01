# Changelog

## 0.5.0 — 2027-01-01

Workspace trust, a desktop GUI round, the software factory, and a large
dependency refresh since 0.4.1.

### Workspace trust (behavior change)

- Project config from an untrusted repository is now held instead of loaded:
  config, MCP servers and plugins declared by a repo you have not trusted do
  not run until you trust the workspace. If a project's config suddenly seems
  ignored after upgrading, that is this boundary — trust the workspace to
  restore it.
- Trust is managed from the CLI (`rally trust status|grant|revoke`) in
  this release. A GUI trust
  prompt is still owed and will follow; the desktop app does not yet ask
  inline.

### Desktop GUI

- Chat markdown at ChatGPT level: bigger hierarchy, LaTeX rendered as MathML,
  nested and task lists, RTL-aware tables.
- Quote Selection chips instead of raw markdown when quoting a selection;
  shell results render as a collapsed card; worked-for lines deduped.
- Centered update popup with a progress pill replaces the top banner; voice
  model install happens inline without a popup interruption; native
  notification sound playback and audible preview; terminal drawer docks
  flush to the real sidebar width; settings dropdown design pass and an
  all-pages design audit; provider logos in the model selector.
- Paste image and audio attachments fixed, including on Linux/WebKitGTK,
  with no stray `[Image 1]` token.
- A built-in design skill ships for UI/UX work: popups only for
  consequential flows, reversible actions morph inline.

### Software factory

- Factory v1: ticket gates, a board, a run ledger, decision skills and
  oxlint rules, with a Factory page in the desktop app. It is local-only in
  this release — it does not spawn agents yet.

### Provider limits

- Free-usage rate limits now surface fast with an error and countdown
  instead of hanging silently when a provider refuses the request.

### Dependencies

- Large refresh: tokio 1.55, rand 0.10, hmac 0.13 with sha2 0.11,
  base64 0.23, parking_lot 0.13, similar 3.3, chrono and cookie updates,
  TypeScript 7.1, vite 8 with @vitejs/plugin-react 6.4, Tauri CLI 2.13.
- Unused `json5` dependency dropped instead of bumped.
- `glib`/`cairo-rs` and `tauri-plugin-dialog` are deliberately held at the
  gtk 0.18 generation (dialog 2.8.x on both the JS and Rust sides) until a
  coordinated gtk-stack upgrade; piecemeal bumps do not compile.

### Not in this release

- Muse Bots is a mock-transport prototype gated to dev builds only. It is
  not a shipped feature of 0.5.0.

## 0.4.1 — 2026-12-31

- Paste image works on Linux/WebKitGTK: screenshot paste with empty `clipboardData` now reads
  the system clipboard image natively (20 MiB cap); items-only paste and drag-drop attach
  correctly without double-attaching. Text and large-text paste are unchanged.
- Settings → Memory **Test connection** now shows progress and a timestamped pass/fail result
  instead of silently returning the same badge.
- Permission cards (GUI + TUI) escape hidden characters — terminal escapes, bidi overrides,
  zero-width characters — as visible notation, with secret masking hardened against them.
  Directory cleanup never follows a symlinked path. Output-limit errors explain next steps.

## 0.4.0 — 2026-12-30

Desktop auto-updates, provider-limit honesty, and a GUI polish round since 0.3.0.

### Updates
- Desktop app checks GitHub releases on launch: update banner (dismissible per version) and
  Settings → Updates with current/latest version, release notes, and Check now. Nothing installs
  without confirmation. AppImage installs download the exact release asset, verify size and
  SHA-256 against `SHA256SUMS` (and GitHub's asset digest when present), keep a rollback copy,
  replace atomically, and ask before restarting. .deb/.rpm never run sudo from the app — Settings
  shows a copyable command that verifies the package checksum before `apt`/`dnf install`.
- `rally upgrade` (alias `rally update`) keeps the outgoing binary as `rally.old` on Linux/macOS
  as a rollback copy until the next upgrade.

### Provider limits and retries
- Provider/spending boundary enforced in the router: exclusive chains, allowed-provider filters,
  known-free detection, and queue-until-reset with countdown instead of failing the turn.
- Capacity/overload errors (503/529, "overloaded", "at capacity") wait on a stretched retry
  schedule (~210s total) instead of burning all retries in ~84s. Quota, auth and rate limits
  are unchanged; `Retry-After` is still respected.
- Automatic compaction no longer repeats every turn when it freed too little context; manual
  `/compact` and provider-overflow compaction are never blocked.
- Provider health: cooldown/retry state, quota countdown banner, failover line, Retry now /
  Cancel queue, honest cost accounting in Usage (per-step model/time, unknown prices not $0).

### Desktop GUI
- Delete a project with all its threads from the project menu (confirm dialog; files on disk
  are never touched). Move a thread to another project from its menu or by dragging it onto
  the project. Archived projects and their threads really leave the sidebar lists and counts
  until shown again.
- Settings opened from a thread (Ctrl+,) keeps that thread underneath and returns to it on
  close — no home flash. Each thread remembers its scroll position.
- Closing a terminal asks first in a centered confirmation modal (Yes / Cancel).
- One working indicator per turn, and it stays live until the turn really finishes — chat,
  sidebar spinner and Stop button agree.
- Stop button clears when the reply settles; working indicator with live timer; narration before
  tools; compact sidebar with hover floating panel; right panel hides on non-chat pages and
  restores on chat; COLRv1 emoji font guard for the AppImage.
- Models page: search, provider groups, Free badges; Add custom provider is just name, base URL,
  API key. Local presets (Ollama/LM Studio/vLLM discovery) with honest capability labels.
- Secrets masked in permission cards, diffs and CLI logs; diff comments mask before
  truncation so a secret straddling the cap cannot leak. Link openers and MCP OAuth
  discovery require http/https. Turn-finished toasts wait for subagent children.
  Skill scan never follows symlinks. Large pastes (>16 KiB or 200 lines)
  attach as a file chip. Sounds + Notifications settings page. Dormant pane sweep / LRU.
- Browser: agent activity ledger with flagged retries, compact menu, address bar, downloads;
  agent browser attached by default, incognito excluded.
- Dependency-aware tool scheduling wired into the runner; known-free catalog models with unknown
  cache pricing stay listed.

## 0.3.0 — 2026-12-24

Desktop GUI overhaul, sandbox all phases, phone companion.

### Desktop GUI
- Tool and subagent cards inline/live/honest (Working/Done/Failed/Waiting/Unknown), interleaved in transcript order.
- Voice dictation: Settings model install/select/remove, mic with no-model notification, origin-bound insertion. Darija transcribed as Arabic, quality unvalidated.
- Attachments (paste/drag/paperclip), `@` file/agent/skill and `$` skill as real parts, transcript images + lightbox, selection Ask/Copy/Quote (RTL-correct).
- Terminal tabs/split panes (max 9/4), browser panel (persistent profile, history, bookmarks, downloads, userscripts; no extensions/passwords), changes/files panels live.
- Style C dark+light, R+chevron logo, composer responsive, worktrees GUI, tiled threads, steer vs queue, `/btw`, quota ledger, GitHub panel (explicit confirm), theme import, remappable keys.
- Environments + Obsidian Memory settings (control PC = brain, environment = hands; relay enforcement gaps documented).
- Provider catalog: Add opens full service catalog, choose provider, multiple accounts (Account 1/2…) with separate keys/models/routing, test & fetch models. Settings → Models catalog; export full history.
- Image generation: Codex-login `gpt-image-2` on by default with inline preview/lightbox; ChatGPT token-sharing limitation explained.
- Browser agent control: stable refs, compact snapshots, diff-only action results (~71% fewer tokens on form benchmark).

### Sandbox (on by default where bubblewrap works, fail-closed when explicitly enabled)
- Per-agent/per-session bubblewrap jail bound to its worktree; approvals scoped session+host; parallel agents cannot see/write each other.
- Network allowlist proxy with instant structured denial + approval card (allow once/always/deny, retry exact command).
- Landlock + seccomp hardening, secret-scrubbed environment, repo config tighten-only, terminal excluded.

### Phone
- Embedded phone PWA: sessions, thread, send/stop/new, approval cards, live reconnect, installable over secure tunnel.
- `rally pair` (same Wi-Fi QR) and `rally pair --remote` (encrypted tunnel, works outside LAN, no third-party VPN).
- Limits: no closed-app push yet; LAN http is not installable.

