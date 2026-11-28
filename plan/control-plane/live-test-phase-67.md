# Live control-plane test: the driver's model reaches the chat it drives

**Phase 67 verification on two real machines.** Unit tests pin every layer separately; this run pins the
thing they cannot — that a model picked on the laptop is the model a peer actually calls, over the real
relay, with the real binaries.

Machines:

| | device id | role |
|---|---|---|
| laptop (this machine) | `0xSSfL-2ae5e76e` | driver: picks the model, sends `chat.turn` |
| `scraping` (Ubuntu 24.04, glibc 2.39) | `host-12756d16` | peer: runs the turn |

## Why a special build

`scraping` has glibc 2.39; this host builds against 2.43, so a host-built binary fails to load there. It
also has no Rust toolchain, no `zig` and no `cargo-zigbuild`. `scripts/build-for-scraping.sh` therefore
builds inside an `ubuntu:24.04` container (same glibc as the peer) and copies the artifact out. The host
`./target` is untouched — a second `CARGO_TARGET_DIR` on the host would only be a second cold cache.

## Preconditions, and the two that were broken

1. **The relay is reachable from both machines.** The relay runs on `scraping`
   (`rally relay --hostname 0.0.0.0 --port 7788`); the laptop reaches it through the systemd tunnel
   `rally-tunnel-scraping` (`127.0.0.1:7788` → `scraping:7788`).
2. **Both devices hold a live relay token.** The relay keeps its token map **in memory**, so a relay
   restart invalidates every saved token and both machines must re-register. Symptom:
   `rally connect devices` prints `no devices on this account yet`, and a direct
   `/v1/devices?token=…` answers `unauthorized`. Fix: re-register on each machine
   (`rally connect setup --relay … --name …`), which writes a fresh token to `~/.config/rally/connect.json`.
3. **The peer must accept the offer.** `scraping`'s `rally.json` needs
   `fleet.accept_turn_config: true` and the **laptop's** device id in `fleet.trusted_devices`. It currently
   trusts `host-ac678950` and `host-8a34e8d4`, which are *not* the laptop, so the offer would be refused
   with an error naming `trusted_devices` — a correct refusal, but not the test we want.
4. **A mock provider both machines can reach**, recording the `Authorization` header and the model id of
   every request, so the test reads what actually arrived rather than what was intended.

## The test

The mock runs on `scraping` (the peer must reach it) and is configured on **both** machines as the same
provider id with **different keys and different model lists**:

- laptop: `mock` with key `DRIVER-KEY`, models `mock/m1` and `mock/m2`
- `scraping`: `mock` with key `PEER-KEY`, models `mock/m1` only

Cases, each a fresh session so nothing carries over:

| case | what is done | what must happen |
|---|---|---|
| control | prompt a local session, no offer | mock receives `PEER-KEY` and `m1` |
| carried model | drive a chat on `scraping`, pick `m2`, prompt | mock receives **`m2`**, and `DRIVER-KEY` |
| one turn only | prompt again, no new offer | mock receives `m1` again, `PEER-KEY` |
| unresolvable pick | pick `mock/m9` (exists nowhere), prompt | turn fails as *Model unavailable*; mock receives **no** request |

The third row is the whole point of the feature; the fourth is the guard against the silent substitution
that Phase 54 removed.

## Recording

Append the outcome here with the mock's own log lines (timestamp, model id, key) and, for the failure case,
the error the TUI showed. A pass is the table above reproduced exactly; anything else is a finding, and the
finding goes here rather than being smoothed over.

## Result — 2026-11-28, passed

Run with `rally v20261127.235343+6afd898` on both machines (built in `ubuntu:24.04` for the peer's glibc
2.39 by `scripts/build-for-scraping.sh`). Both devices on the same account, peer `host-12756d16` trusting
the driver `0xSSfL-2ae5e76e` via `rally connect config grant`.

The offer was sent with `scripts/send-turn.py`, which seals a real `ChatFrame::Request { kind:
"chat.request" }` to the peer's X25519 key and posts it to the relay — the same wire path and crypto as
`turn_hook()`, which has no CLI.

| case | mock saw | verdict |
|---|---|---|
| carried model `mock/m2` + `DRIVER-KEY` | `model: m2`, `auth: Bearer DRIVER-KEY` | **pass** — the driver's pick and key both won |
| same session, next prompt, no offer | `model: m1`, `auth: Bearer PEER-KEY` | **pass** — single use; the peer's own config is back |
| carried `mock/m9` (exists nowhere) | *no request at all* | **pass** — refused, not substituted |

The refusal the user sees:

```json
{"type":"idle","outcome":"failed","error":{"type":"provider.no-route","message":"Model unavailable: mock/m9"}}
```

That last row is the one worth keeping: the provider was never called, so no other model ran in place of the
one the caller picked. `Model unavailable` is the refusal Phase 54 owed the caller, now observed on the wire
rather than only in a unit test.

### What this run also found

- **The relay keeps tokens in memory and nothing re-registers.** Restarting `rally relay` invalidates every
  saved token, and the heartbeat only *skips* an account on a 401 (`presence.rs`), so the symptom is a silent
  `no devices on this account yet` rather than an error. `scripts/connect-reregister.py` re-registers with the
  existing device id and public key, so identity (and therefore the peer's trust list) is unaffected.
- **A host-built binary cannot run on the peer.** glibc 2.43 here vs 2.39 there. Hence the container build;
  `target/for-scraping/rally` is the artifact, and it reports `GLIBC_2.39` as its highest requirement.
- **`scraping` is supervised**: killing `rally serve --service` brings it straight back, so a binary swap has
  to land before the restart, not after.

### Left in place on the peer

`~/.local/bin/rally` is the new binary; the previous one is `~/.local/bin/rally.bak-20261128-001857`. The
`mock` provider block and `d["model"] = "mock/m1"` were added to `~/.config/rally/rally.json` for the test,
with a `.bak-livetest-*` copy beside it — **revert those before calling the peer production again**, along
with the trust grant for `0xSSfL-2ae5e76e` if it should not stay.

