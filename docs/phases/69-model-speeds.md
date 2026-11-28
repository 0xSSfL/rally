# Phase 69 — model speeds: service tiers as selectable speeds

Port of upstream v2.4.1's model speeds (#65749, `7edab789f7`) and the dev change that removes the
`model_speeds` flag (#65877, `697db19210`), so speed selection is on by default. Upstream exposes a
model's service tiers as remembered speeds instead of extra model-picker entries, with `/speed`,
`/fast`, `speed.list` and `speed.cycle`; the keybinds are defined but unbound by default.

## What changed

- `crates/rally-ai/src/catalog/speed.rs` (new) — tier→speed helpers: speed id mapping (`priority`
  → `fast` unless a `fast` tier exists), faster/slower ordering, cycle with wrap-around, relative
  price formatting, and a `rallySpeed` marker in provider settings.
- `crates/rally-ai/src/catalog/models_dev.rs`, `mod.rs`, `types.rs` — derive one catalog entry per
  `service_tier` (`<model>-<speed>`), scale tier cost with the existing multiplier logic, carry
  `serviceTier` into requests, share variants across speed entries, and skip ids that collide with
  model modes. The rally-only marker is stripped before the settings reach the provider.
- `crates/rally-tui/src/app/speed.rs` (new) — speed ordering, cycle, price footers, and `App`
  methods for current speed, speed target, and applying a remembered speed when a model is picked.
- `crates/rally-tui/src/app/{mod.rs,commands.rs,input.rs,prefix_tests.rs}` — `speed.cycle` and
  `speed.list` commands (palette only when the model has other speeds), slash `/speed` with alias
  `/fast`, a Select dialog with `N× price` footers, and an info toast for models with no speeds.
  Speed entries are hidden from the model picker.
- `crates/rally-tui/src/api/types.rs`, `crates/rally-tui/src/state/mod.rs` — read speeds from the
  model's free-form `settings` and remember the chosen speed per base model in `model.json`.
- `crates/rally-config/src/cli/keybind.rs`, `crates/rally-tui/src/keymap/{defs.rs,mod.rs}` —
  definitions for `speed.list` / `speed.cycle`, unbound by default, with count guards.

No `assets/openapi.json` change was needed: `Model.Settings` already allows extra properties.
No DB migration or server-side state was needed: the choice lives in the TUI's own `model.json`.

Deliberate deviations: the marker is `settings.rallySpeed` rather than upstream's
`experimental.speed`, and the relative price is stored in the marker rather than derived from the
entry's own cost. Variant *values* carry across a speed switch, but variant preferences stay keyed
by the speed entry's id rather than the base model's (upstream #65982 is only partly matched).

## Tests

- `cargo test -p rally-ai --lib speed` — 5 passed.
- `cargo test -p rally-tui --lib speed` — 8 passed (commands, dialog, remember/cycle, no-tier).
- `cargo test -p rally-ai --test catalog_models_dev --test catalog_resolve` — 36 + 16 passed.
- `cargo check -p rally-tui -p rally-ai -p rally-config -p rally-server` — clean (pre-existing
  unused-dependency warnings only).

All runs used `CARGO_BUILD_JOBS=2` and `TMPDIR=/var/tmp/rally-tmp`.
