# Phase 91 — the control-plane README stops claiming Phase E is unbuilt

No code changed. `plan/control-plane/README.md` opened with a status line saying the only open part
was Phase E — *"the `rally connect config grant|revoke|list` CLI, which was not built."* It was
built. A plan document that understates what shipped is as wrong as one that overstates it: the next
person to read it either rebuilds a working feature or distrusts the rest of the file.

## What was actually true

| the claim | the code |
|---|---|
| Phase E not built | `crates/rally/src/cli/spec.rs` — the `config` group with `grant`, `revoke`, `list` |
| — | `crates/rally/src/commands/mod.rs` — `connect config grant|revoke|list` dispatched |
| — | `crates/rally/src/commands/connect.rs` — `config_grant`, `config_revoke`, `config_list` |
| — | `crates/rally-config/src/fleet.rs` — the trust block they edit, with its own tests |

`config_list` also prints the three trust states unambiguously (`OFF` / `UNSET — any device in this
account's relay group` / `EXPLICIT EMPTY LIST — trust nobody`), which is the part the design called
the whole point of the command: an absent list and an empty list mean opposite things.

## Files changed

- `plan/control-plane/README.md` — the status banner only. Phase E is marked landed with the four
  files that carry it, and the file now says no phase in it is outstanding.

## Note

This is a documentation correction, so it rides with the branch that reads the same folder rather
than a branch of its own. No test asserts on the banner; the claim was verified by reading the
dispatch table and the CLI spec.
