# Phase 60 — the trust boundary is a command, not a hand-edited file

Phase E of `plan/control-plane/README.md`. Phase A1 made a peer able to accept a driver's provider
key, gated on two config keys: `fleet.accept_turn_config` and `fleet.trusted_devices`. Both could only
be set by editing `rally.json` by hand — and the semantics are easy to get wrong in exactly the way that
matters, because **unset** `trusted_devices` means "every device in the account's relay group" while an
explicit `[]` means "trust nobody". One is far wider than the other and they look almost identical.

`rally connect config grant|revoke|list` makes that boundary explicit and hard to get wrong.

## What the three commands do

- **`list`** prints the state in one of three unambiguous forms: `OFF` (acceptance is off, the key is
  refused), `EXPLICIT LIST` with the ids, or `UNSET — any device in this account's relay group`. It also
  names the file it read, because "which config wins" is its own source of confusion (`rally.jsonc`
  outranks `rally.json`).
- **`grant <id>`** adds the id and turns `accept_turn_config` on. Granting trust while acceptance was off
  would be a silent no-op, and the flag has no other CLI path, so the command would exist only to tell
  you to hand-edit the JSON it was built to avoid. It says so in its output (`accept_turn_config is now
  on: …`) rather than changing it quietly. When the list was **unset**, granting narrows the boundary
  from the whole relay group to one device, and the output says that too.
- **`revoke <id>`** removes the id. Removing the last one leaves `[]` — written, not deleted, because
  deleting the key would widen the boundary back to the whole group. The output states plainly that an
  empty list trusts nobody and is not the same as unset. Revoking from an **unset** list refuses with
  exit 1 instead of materialising one: inventing `[]` would flip group-wide to nobody, and inventing
  "the others" is unknowable.

## The write path, which is the part worth keeping

The edit is a JSONC **text** edit, not a decode-and-rewrite, so a comment or an unknown key in the
document survives a `grant`. That was verified against a hand-written file carrying `// who may drive my
chats`, `"future_knob": 7` and an unrelated `theme` — all three survived a grant intact.

Text edits and the loader can disagree about which value is effective, so every write is proved first:
the new text goes through `parse_info` (the **real** load path, not `Info::from_value`, which skips
normalization) and the read-back `fleet` block must equal the values asked for. If it does not, nothing
is written and the command fails. This is the standing regression net for `normalize`, whose whitelist
rebuild silently dropped `fleet` in Phase A1 and made the whole feature unenableable — the same bug
would now fail loudly instead of printing success over a block the server ignores.

A live case where it fires: a document declaring `fleet` twice. `find_node_at_location` edits the first
property while `serde_json` keeps the last, so the edit succeeds and the loader still sees the older
block.

## Found while finishing this phase

The guard's error variant was `WouldNotLoad(PathBuf, String)` with a message reading `{detail}`, a name
that does not exist — the enum would not compile, so the guard could not have run at all as written.
Fixed to format `.1`. Two of the guard's own tests also compared `Result<(), TrustError>` with `==`,
which `TrustError` cannot support because it holds an `io::Error`; they now use `is_ok()`/`matches!`
like the rest of the file. Both were caught by compiling, not by reading.

## Tests

`cargo test -p rally-config` — **158 + 19 + 44 + 1**, all green.

- Eight integration tests in `tests/config.rs`, every one loading the written file through `parse_info`:
  `fleet_grant_writes_a_block_that_survives_the_real_load_path`, `fleet_grant_twice_is_idempotent`,
  `fleet_grant_adds_to_an_existing_list_and_keeps_the_others`,
  `fleet_revoke_removes_one_id_and_leaves_the_others`,
  `fleet_revoke_of_the_last_id_leaves_an_explicit_empty_list`, `fleet_list_reports_the_three_states`,
  `fleet_edits_keep_unknown_keys_and_comments`,
  `fleet_revoke_refuses_an_unset_list_instead_of_writing_one`.
- Two unit tests on the guard itself:
  `verify_accepts_a_document_that_reads_back_with_the_requested_values` and
  `verify_rejects_a_document_whose_block_is_absent_or_different` (five rejection cases: block absent, a
  different list, acceptance off, unset-not-empty, a document the loader rejects).
  **The second fails when the guard's comparison is weakened to always pass** — verified by doing it,
  watching it fail, and restoring. That matters because the first version of these tests passed with the
  guard deleted entirely, which is the gap that hid the A1 blocker in the first place.
- Four command tests in the bin (`crates/rally/src/commands/connect.rs`):
  `list_names_each_of_the_three_states_unambiguously`,
  `revoking_the_last_device_says_an_empty_list_trusts_nobody`,
  `revoking_one_of_several_does_not_claim_nobody_is_trusted`,
  `grant_reports_that_it_turned_acceptance_on`.

Run against a temporary `HOME`, the three commands produced exactly the documented output for a fresh
machine, after a grant, after revoking the last id, and against a hand-written block with a comment.

## Files changed

- `crates/rally-config/src/fleet.rs` (new) — `Trust`/`TrustState`, `read`, `grant`, `revoke`,
  `write_target`, `verify` and the guarded `write`.
- `crates/rally-config/src/lib.rs` — registers the module.
- `crates/rally-config/tests/config.rs` — the eight integration tests.
- `crates/rally/src/commands/connect.rs` — `config_grant`/`config_revoke`/`config_list`, the pure text
  builders and the four tests.
- `crates/rally/src/commands/mod.rs` — dispatch.
- `crates/rally/src/cli/spec.rs` — the `config` group under `connect`.
- `docs/USAGE.md` — the three commands.

## Not done, and why

- **No `--server` target.** The trust block is a property of the machine that *accepts* a key, and the
  relay carries sealed frames, not config edits: a remote variant needs a new op plus a write path on the
  peer. Run the command on the machine whose trust you are changing; `docs/USAGE.md` says so.
