# Smoke-test helpers

- `mock_provider.py <port> <file>`: an OpenAI-compatible SSE server. The first request answers with a `read` tool call
  for `<file>`. A request carrying a tool result answers "The file says hi.", and title requests answer "Smoke test".
  `mock_provider.py <port> --script turns.json` serves a scripted conversation instead (reasoning, parallel tool
  calls, HTTP errors, 429 + Retry-After, cut streams, delays; format in `parity/mock.py`).
- `parity.py`: the differential parity suite against upstream opencode (scenarios in `parity/`; see
  `docs/PARITY.md`). `python3 scripts/parity.py --list` lists scenarios.
- `build-web-ui.sh <upstream-checkout> [output]`: builds upstream's web app and packs it into the archive rally embeds
  (`crates/rally/web-ui/app-archive.bin`, ~24 MB, not committed; rebuild rally afterwards). See `crates/rally/README.md`
  ("Web UI"). `build-plugin-host.sh` rebuilds the committed plugin sidecar bundle.
- `why-stopped.sh [SESSION_ID] [DB]`: read-only look at why a session's run ended. Without an ID it lists recent
  sessions with their last outcome; with one it shows the last steps (finish reason, tool errors, step errors),
  compactions and the `RUN ENDED` row, newest first. Needs `sqlite3`.
- `vt_render.py <capture> <cols> <rows>`: replays a `script -qfec ...` capture and prints the final screen.
- `send-turn.py --session ses_… --target <device> [--model provider/id] [--key provider=sk-…]`: sends a real
  sealed `chat.turn` over the live relay, the way the TUI's turn hook does. `chat.turn` has no CLI, so this is
  the only way to exercise the wire path (crypto, relay, responder) without a terminal. Prints the peer's
  decrypted reply. Used by `plan/control-plane/live-test-phase-67.md`.
- `mock_recorder.py <script.json> <log.jsonl> [port]`: `parity/mock.py` wrapped to append one JSON line per
  request with its model id and `Authorization` header, so a test can prove *which* model and *whose* key
  actually arrived rather than what the caller meant to send.
- `connect-reregister.py [--config …] [--relay …]`: re-registers this machine's existing relay device and
  refreshes the token in `connect.json` in place. The relay keeps tokens **in memory**, so restarting
  `rally relay` invalidates every saved token and nothing re-registers on the resulting 401 — the symptom is a
  silent `no devices on this account yet`. The device id and keypair are unchanged, so other machines' trust
  lists stay valid.
- `build-for-scraping.sh [output]`: builds the release binary against a peer's glibc by compiling inside an
  `ubuntu:24.04` container (this host's toolchain links against 2.43; a peer on 24.04 has 2.39 and no Rust
  toolchain, zig or cargo-zigbuild). Writes `target/for-scraping/rally` and prints the artifact's highest
  `GLIBC_` symbol. The host `./target` is never touched.- `tui_capture.py --bin target/debug/rally --work DIR --script turns.json --ready "Mock One" --key 1.5:hi --key 2:<CR>
  --snap 5 --snap 12 [--mini] [--config '{"animations": false}']`: runs the TUI isolated (`DIR/project`, `DIR/state`,
  `--standalone`, mock provider from the turn script) in its own pty and prints the screen at each `--snap` time. With
  `--ready`, times count from when that text first appears, so a slow startup does not eat the keystrokes. Prefer it to
  `script` for timed captures: under `script` with piped input, the TUI's output sometimes stalled until the next input
  byte. `--seed-session ID:TITLE` creates that session first (through a `serve` of the same binary and state), for
  screens that refer to an existing session. The harness answers cursor position queries (`ESC[6n`) like a terminal;
  mouse clicks are SGR sequences in `--key` (`--key '8:<ESC>[<0;27;7M<ESC>[<0;27;7m'`, 1-based column;row).
- `tui_latency.py --bin target/release/rally --work DIR [--turns 4] [--lines 500] [--pace 0.005]`: TUI responsiveness
  late in a long session, isolated like `tui_capture.py`. The mock streams long markdown answers (one chunk per line,
  `pace` seconds apart), then asks a multiple-choice question; the script reports when each answer's end shows up,
  the prompt's echo of keys typed mid-stream, when the question dialog appears, and how long ↓ + space in it takes to
  tick the next option. `vt_render.Screen` renders the pty output incrementally.

Example (isolated state; the project's `opencode.json` points provider `mock` at the port):

```sh
python3 scripts/mock_provider.py 18471 "$PWD/project/hello.txt" &
export XDG_DATA_HOME=$PWD/s/data XDG_CONFIG_HOME=$PWD/s/config XDG_STATE_HOME=$PWD/s/state XDG_CACHE_HOME=$PWD/s/cache \
  OPENCODE_DISABLE_MODELS_FETCH=1 OPENCODE_TEST_HOME=$PWD/s/home TERM=xterm-256color
cd project && target/release/rally run --standalone "what is in hello.txt?"
# TUI: wait more than 1s before typing; under `script` nothing answers the terminal color probe
(sleep 5; printf 'what is in hello.txt?'; sleep 1; printf '\r'; sleep 20) | \
  timeout 9 script -qfec "stty cols 100 rows 30; rally --standalone" tui.raw >/dev/null
python3 scripts/vt_render.py tui.raw 100 30
```
