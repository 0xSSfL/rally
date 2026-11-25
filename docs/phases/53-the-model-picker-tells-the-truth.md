# Phase 53 — the model picker tells the truth

Phase B of `plan/control-plane/README.md`. The picker asked **the server the TUI is pointed at**
(`App::model_list` → `GET /api/model`), and after an environment switch that is the peer. A provider
that only this PC has could therefore not be picked for a remote chat at all.

Now the picker for a remote session lists **this PC's models ∪ the environment's**, deduplicated,
with a provenance marker on the rows that only this PC has.

## Design: an injected local-catalog hook (option 1), not a cache

`TuiOptions::local_models` carries a `LocalModels` hook, injected by the `rally` crate
(`commands/mod.rs::local_models_hook`) exactly as `fleet` and `switch_env` already are: the catalog
is built by `rally-core` from config, credentials and the models.dev snapshots inside the server
process, and the TUI must not link that tree.

Option 1 (hook, built on demand) over option 2 (cache the local location's models across
`clear_switched_state`) because:

- **A cache goes stale exactly when it matters.** Providers and sign-ins change while the TUI sits
  on a peer; a snapshot taken before the switch would keep offering a model that was removed, or
  hide one that was just added, until a restart. The hook asks on every picker open.
- **A cache never exists under `--server <remote>`.** There, the TUI was never on this machine's
  server, so there is no local location to have cached. The hook falls back to this machine's
  registered background service, so the feature works there too.
- The cost is one `GET /api/model` per picker open on a remote session — nothing while the user
  stays on this machine, where `local_models_refresh` returns immediately.

## The dedup and provenance rule

Key: **`(provider_id, model_id)`**.

- A model on **both** sides is **one row**, and the env's entry is kept whole — cost, status,
  limits. That is what will actually execute the turn on the peer, so its metadata is the honest
  one. There is no marker on it: there is nothing to tell apart.
- A model **only on this PC** is appended and marked `· from this PC` (the plan's `hms1 · from this
  PC`). It is **selectable, never disabled** — Phase A is what makes it runnable, and hiding it
  would defeat the point.
- A model **only on the environment** is listed exactly as today.

The marker lives in `ModelInfo::extra` (`rallyProvenance: "this-pc"`) rather than in a wrapper type,
because nearly every other consumer of the list is a metadata lookup by id (`current_model_info`,
context-limit percentages, usage) that the extra row must not disturb. `App::model_info` reads the
env's entry first and falls back to this PC's, so a PC-only choice still reports its variants and
limits.

## Local sessions are byte-identical

`picker_models()` returns `model_list()` unchanged when `on_this_machine()` holds, so the local
picker shows the same rows, in the same order, with no markers. `local_models_refresh` is a no-op
there, so no request is made either. Pinned by a test.

Favorites, recents, sections, sorting and the search-time `disabled` dance in `model_dialog` are
untouched: the merge happens before them, on the `Vec<ModelInfo>` they consume.

## Files changed

- `crates/rally-tui/src/app/local_models.rs` (new) — the `LocalModels` hook, `LocalCatalog` state,
  `merge_models`, `picker_models`, `model_info`, `local_models_refresh` / `adopt_local_models`, and
  the in-place dialog rebuild that keeps its filter and highlighted row.
- `crates/rally-tui/src/app/local_models_tests.rs` (new) — the tests below.
- `crates/rally-tui/src/app/mod.rs` — `TuiOptions::local_models`, `App::local_models`,
  `model_valid` and the module/test registration.
- `crates/rally-tui/src/app/commands.rs` — `model_dialog` reads `picker_models` and adds the marker;
  `open_model_dialog` refreshes; `current_model_info` and `cycle_recent` use the merged view.
- `crates/rally-tui/src/app/view.rs` — context-limit lookups go through `model_info`, so a PC-only
  model still shows its percentage.
- `crates/rally-tui/src/app/fleet.rs` — `clear_switched_state` keeps this PC's models (they belong
  to the machine, not the server) and clears a stale in-flight `loading`.
- `crates/rally-tui/src/lib.rs` — re-export `LocalModels`.
- `crates/rally/src/commands/mod.rs` — `local_models_hook`: the local endpoint, or this machine's
  registered service under `--server`; the launch directory, never the peer's.

Not touched (Phases A1/A2 are someone else's): `crates/rally-connect/`,
`crates/rally-core/src/runner.rs`, `crates/rally-core/src/models.rs`, `crates/rally-ai/src/catalog/`.

## Tests

`cargo test -p rally-tui --lib` — **696 passed, 0 failed, 5 ignored**.
`cargo check --all-targets` — clean, 0 errors.

New, in `app::local_models_tests` (11):

- `a_shared_model_keeps_the_environments_metadata` — the env's cost wins, no marker.
- `a_model_only_on_this_pc_is_in_the_pickers_list` — appears, marked, selectable.
- `a_model_on_both_sides_is_listed_exactly_once` — one row, env metadata.
- `a_model_only_on_the_environment_is_still_listed_and_selectable`.
- `selecting_a_pc_only_model_records_it_locally` — `model_selection["ses_test:build"]` is
  `cantrust/deepseek`, and `current_model` returns it.
- `a_pc_only_model_is_valid_for_sending_on_a_remote_session` — `model_valid` accepts it.
- `the_local_picker_never_merges_this_pcs_catalog` — pinned: same rows, no markers, even with a hook
  and a cached local catalog present.
- `on_this_machine_the_local_models_hook_is_not_asked`.
- `opening_the_picker_on_a_peer_asks_this_pc_and_adds_its_models` — a real mock `/api/model` server,
  the real `open_model_dialog` path, the real apply channel; the open dialog is rebuilt in place.
- `a_rebuild_keeps_the_filter_and_the_highlighted_row`.
- `a_non_model_dialog_is_left_alone_by_the_refresh`.

Five of them were confirmed to fail with `model_dialog` reverted to `model_list()` (and a sixth with
`model_valid` reverted to `models_ref()`), so they exercise the change and not a helper.
