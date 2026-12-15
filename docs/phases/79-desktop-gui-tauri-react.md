# Phase 79 — Desktop GUI (Tauri + React)

Locally built the desktop GUI for rally. Work is uncommitted and pending human
validation; nothing was pushed or merged.

## What was done

- Added `crates/rally-desktop/`: a Tauri shell with a React 19 + TypeScript +
  Tailwind v4 + TanStack Router frontend (`src-react/`), excluded from the core
  workspace because it has its own lockfile and system dependencies.
- Copied and rebranded the reference desktop app into `rally-gui/` (source only,
  no foreign git history) as the design reference: `@rallytools` / `Rally GUI`.
- Matched the reference design: dark canvas, glass sidebar and topbar, project
  list, floating Settings and Usage modals, vertical right dock, compact bottom
  terminal drawer with persistent PTY sessions and stacked tabs.
- Left panel shows Projects (not threads), with an icon-only brand, a collapsed
  rail and an Add project action. Add project opens one dialog with two tabs:
  Open existing (searchable detected-project list) and Create new (folder/name/
  git form), with `POST /api/project` and a localStorage fallback.
- Details card floats top-right on wide windows and hides on narrow windows,
  toggled from the dock. Terminal drawer sits below modal overlays.
- Full-app zoom via native Tauri webview zoom (`getCurrentWebview().setZoom`),
  persisted in `rally.font-size` and synced with Settings → Appearance → App zoom.
- Shortcuts: Ctrl/Cmd + B toggles the left panel, Ctrl/Cmd + J toggles the
  terminal, Ctrl/Cmd + K opens the command palette, Ctrl/Cmd + +/−/0 zooms.
- The visible Search button was removed from the sidebar and topbar; the palette
  still opens with Ctrl/Cmd + K.
- Added `.github/workflows/desktop.yml` to build the Tauri app in CI.

## Files changed

- `crates/rally-desktop/` (new): Tauri backend, React frontend, assets, config.
- `rally-gui/` (new): rebranded reference app source tree.
- `Cargo.toml`: `exclude = ["crates/rally-desktop"]`.
- `.github/workflows/desktop.yml` (new).
- Shortcuts: Ctrl/Cmd + B (sidebar), +J (terminal), +K (palette), +/-/0 (zoom).

## Tests

- `npx tsc --noEmit` → clean, exit 0.
- `npm run build` → exit 0 (only the pre-existing chunk-size advisory).
- `cargo build --manifest-path src-tauri/Cargo.toml --profile fast-release` → exit 0.
- Verified in a live Tauri window: add-project dialog, zoom, sidebar toggle,
  command palette, details panel, terminal drawer.
- Full `cargo test --workspace` remains blocked by pre-existing failures
  unrelated to this crate (`rally-connect` underflow, wizard golden output,
  `rally-codemode` number formatting).

## Rebase

On 2026-11-29 this worktree was reset from the old `04c3dc5` base to current
`main` (`d13b065`); all GUI sources were preserved and the stale tracked files
left by the old checkout were discarded.
