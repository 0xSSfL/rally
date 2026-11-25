# Phase 31 — Docs: a clean view of rally (ENVIRONMENTS, KEYMAP, Running rally)

- `docs/ENVIRONMENTS.md` (new): the machine-centric model — what a machine is
  (`rally connect setup`; `connect.json` 0600: relay, account key, device
  id/name/keypair/harnesses, token, extra), the relay
  (`rally relay --hostname 0.0.0.0 --port 7788`), the account-group model
  (default `gh:<id>`; the shared `--account` key on every machine — laptop
  and server example; `RALLY_CONNECT_ACCOUNT` alternative), the `rally serve`
  heartbeat (5 s poll, `ONLINE_WINDOW_MS = 15_000`; restart `rally serve`
  after setup), the fleet rail (`ctrl+x e`: machine headers, chat status
  dots, `+ New session`, `enter` opens the selected machine's environment;
  `ctrl+x shift+e` refresh), `rally connect devices` (`*` = this machine),
  known issues (harnesses report `none` without `~/.local/bin` in PATH;
  re-setup mints new devices; scp truncates the ~82 MB binary),
  troubleshooting table. Linked from README and USAGE.md.
- `docs/KEYMAP.md` (new): the `ctrl+x` leader keymap — every leader binding
  grouped by purpose, `alt+up`/`alt+down` message nav, `ctrl+x /` copy
  mode; `ctrl+x ?` remains the live source of truth.
- `README.md`: dropped the login/environment picker mentions (the picker is
  gone); added the "Fleets & machines" section + doc-table rows for
  ENVIRONMENTS and KEYMAP.
- `docs/USAGE.md`: dropped the login-picker sentence in "Your other
  machines"; the `/usage` dashboard is documented there already.
- `docs/BUILDING.md`: appended the "Running rally" section
  (`cargo test -p rally-tui --lib`, `cargo build --release -p rally`).
- No code changed; no cargo test run (docs only).
