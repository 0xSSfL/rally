# Rally Connect — design

Goal: PandaCode-style "tasks run on your other computers" in one TUI, using
the GitHub account you already have on every server. Self-hosted (no external
relay service needed): a relay runs as a `rally relay` subcommand.

## Pieces

1. **Identity** (`src/connect/identity.rs`): get the GitHub login/id from
   `gh api user` (works because every machine is signed in with `gh` under the
   same account). This is the "same GitHub account on my servers" anchor — no
   OAuth app registration needed.
2. **Relay** (`src/connect/relay.rs`, `rally relay --port N`): an HTTP server.
   - `POST /v1/register { account, device: {id, name, public_key} }` → token.
   - `GET /v1/devices?token=…` → list devices in the same account.
   - `POST /v1/frame { to, from, ciphertext }` → deliver an encrypted frame.
   - `GET /v1/frames?token=…` → long-poll frames addressed to this device.
   - Stores frames/devices in memory, per account. Forwards only encrypted
     blobs: no task content in plain text.
3. **Crypto** (`src/connect/crypto.rs`): X25519 key pair generated at sign-in,
   public key sent to relay. Encrypt frames with AES-GCM to the recipient's
   public key (X25519 shared secret → symmetric key).
4. **Headless agent** (`rally serve`): signs in, registers as a device,
   long-polls frames. On a `task.start` frame: spawn the requested CLI/provider
   in a pty, stream chunks back as `task.chunk`/`task.done` frames.
5. **Mirror** (`src/connect/mirror.rs`): on the client, `rally connect launch
   <device> <prompt>` sends `task.start` and creates a local session row with
   `remote_device` set. `App::update()` drains frames and appends chunks to the
   chat transcript. Sidebar shows a `↗` marker for remote chats.

## Non-goals (first slice)
- No GitHub OAuth device flow (use `gh` identity instead — same account).
- No mobile/push.
- Relay is in-memory (restart loses devices/frames — fine for local testing).
- No approval UI on mirrors (headless runs Full access for now).

## Phases
1. Identity + relay + register/devices + crypto roundtrip (local test).
2. `rally serve` headless + `task.start`/`task.chunk`/`task.done`.
3. Mirror sessions in the TUI + `ctrl+shift+l` launch picker.
