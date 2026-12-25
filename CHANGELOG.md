# Changelog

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

