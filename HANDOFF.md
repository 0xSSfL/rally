# HANDOFF — feat/fleet-session-dir

**Delete this file before opening the PR.** It exists so work can be resumed from
another machine. The permanent record goes in `PHASES.md`.

Branch: `feat/fleet-session-dir` — worktree `wt/fleet-session-dir`.
Nothing merged, no PR. Last state committed as WIP for continuity.

## Continue at home

```
cd ~/work/personal/rally
git fetch origin
git worktree add wt/fleet-session-dir origin/feat/fleet-session-dir
cd wt/fleet-session-dir

export TMPDIR=/var/tmp/rally-tmp
export CARGO_TARGET_DIR=$HOME/.cache/rally-target
cargo check --workspace --all-targets
cargo test --workspace --no-fail-fast
```

## What is done

| Area | State | Key files |
| --- | --- | --- |
| Fleet rail shows only active chats | done | `rally-tui/src/app/fleet.rs` (`FleetChat::is_active`, `fleet_groups_from` stays unfiltered) |
| Model subline under each chat | done | `fleet.rs` `FleetRow::ChatMeta` |
| Rail width fits content | done | `fleet.rs` `fleet_content_width`, `FLEET_RAIL_MIN_WIDTH = 22`, `rail_auto`, `save_rail_width` |
| Remote unread over the wire | done | `rally-connect/src/chat.rs` (`chat.fleet` carries `viewed`; missing field = "cannot tell" = active) |
| Picker shows real totals + active count | done | `rally-tui/src/app/session_list.rs` |
| Periodic fleet polling | done | `fleet.rs` `FLEET_POLL` (5s), `Fleet::polled`, `App::fleet_tick()` from `App::tick()` |
| Switch-directory adopts target machine's dir | done | `fleet.rs` `switch_directory`, `adopt_directory`, `is_local_machine`; `Client::location_default` |
| Desktop notifications fire | done | `rally-tui/src/config.rs`, `rally-config/src/cli/schema.rs`, `attention.rs` `should_raise`, `/settings` row |
| Usage dashboard cost column | in progress | `rally-tui/src/ui/usage_view.rs`, `app/usage.rs`, `ui/chart.rs` |
| "Past 24h" hourly buckets | in progress | same |
| Chart readability | in progress | same |
| Import over relay for every env | in progress | new: `rally-backend/src/rally_import.rs`, `rally-server/src/rally_api.rs`, `rally-server/tests/rally_api.rs` |
| Image count cap per request | in progress | new: `rally-ai/src/images.rs`; `rally-ai/src/{compile,types,media,lib}.rs` |
| Relay SSE streaming bridge | in progress | `rally-connect/src/{chat,http}.rs` |

## Phases already written

- Phase 39 — switching environments adopts the target machine's directory.
- Phase 40 — the rail is a live board (active chats, model subline, content-fitted width).

Phases 41+ are still owed for the in-progress items above.

## Still to do

1. Finish the four in-progress items (usage, import, image cap, SSE bridge) and
   give each a `PHASES.md` entry.
2. Per-environment workspace restore: remembers each env's tabs, open chat,
   scroll and drafts and restores them on return. It replaces
   `clear_switched_state()` in `fleet.rs`, so it must land after the rail is settled.
3. `ctrl+N` / `ctrl+1…9` — switch to an active chat on **another** machine, not
   just a local tab. Deferred on purpose: it numbers the same active-chat list
   the rail work just defined.
4. Optional, not yet agreed: a non-overflow HTTP 400 (e.g. an image-count
   rejection from a provider) must not be able to wedge a session.
5. Full `cargo test --workspace`, release build, then human validation, then
   commit proper, PR, merge, remove worktree.

## Trap that cost hours

A session can be permanently wedged by tool-result images: every turn resends
the whole transcript, so a provider that answers `At most 8 images per request`
returns HTTP 400 forever. `/compact` clears it (summarises the images away).
That is the failure `rally-ai/src/images.rs` is meant to prevent.

## Pre-existing failures, unrelated to this branch

- `cli::wizard::tests::upstream_transcripts`
- `rally-codemate --test stdlib_number`
- `rally-codemate --test upstream_replay`

## Notes

- `scraping` (`host-1071b0fd`) cannot receive new code: no Rust toolchain,
  glibc 2.39 vs 2.44 here, no musl target and no zig. Live testing of streaming
  and import against it is blocked until it gets a binary built elsewhere.
- `rally.json` is providers/models only; the fleet rail is enabled from
  `~/.config/rally/cli.json` (`tabs.mode: "on"`, `tabs.fleet: true`).
- The rail needs a terminal at least 74 columns wide.
