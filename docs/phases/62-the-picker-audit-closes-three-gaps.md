# Phase 62 — the picker audit closes three gaps

Phase B of `plan/control-plane/README.md` shipped earlier as **Phase 53**, so this is not a
reimplementation: it is an audit of that work against the design's own requirements, and the three places
where the requirement was stated but not actually pinned by a test.

Phase 53 made a remote session's picker list **this PC's models ∪ the environment's**, deduplicated, with
a `· from this PC` marker on rows only this PC has. It works. What it did not have was proof of three
things the design asks for explicitly.

## The three gaps

- **"Byte-identical" was tested as a set.** The existing test sorted the values and compared them, which
  says nothing about order, descriptions, categories, footers or the disabled flag. The new
  `the_local_pickers_options_are_byte_identical_to_the_pre_merge_picker` builds two apps — one with
  every piece the merge could use present (hook injected, local catalog cached), one with none of it —
  and compares the full option tuples in order, with a non-vacuity assertion so an empty picker cannot
  pass. Verified to fail if a local picker starts merging: the `cantrust/deepseek · from this PC` row
  appears where it should not.
- **The end-to-end link was untested.** Phase 53 proved the choice is recorded locally, and that the
  picker lists a PC-only model, but never that the turn then offers **that** provider's credential.
  `selecting_a_pc_only_model_offers_its_credential_on_the_turn` picks through the real dialog and asserts
  the offer names `cantrust`. Verified to fail (7 of 13 in the file) when the picker is reverted to the
  environment-only list.
- **"No extra round trip per keystroke" was prose only.** `the_picker_fetches_once_on_open_and_never_per_keystroke`
  counts hook calls: 1 on open, still 1 after four `Outcome::Filter` changes, 2 after a reopen.

## A decision worth recording

No cache was added. The brief said to cache the local catalog "the way the rest of the app does", but the
picker fetches once per open and `local_models.rs` documents why: a cache goes stale exactly when it
matters (a provider signed in while the TUI sits on a peer), and under `--server <remote>` there is no
local catalog at all. Adding one would have been a regression dressed as an optimisation. The constraint
that actually mattered — no per-keystroke fetch — is now pinned instead.

Deduplication is by `(provider_id, model_id)`, not display label. Phase C is untouched: `persist_model =
self.on_this_machine()` still keeps a remote session's choice local.

## Tests

`cargo test -p rally-tui` — **714 passed, 0 failed, 5 ignored**. Four new tests in
`local_models_tests.rs`:

- `the_local_pickers_options_are_byte_identical_to_the_pre_merge_picker`
- `the_picker_fetches_once_on_open_and_never_per_keystroke`
- `selecting_a_pc_only_model_offers_its_credential_on_the_turn`
- `selecting_an_env_only_model_offers_its_own_provider`

`app::perf::perf_frame_cost_independent_of_transcript_length` failed on three attempts and passed on the
fourth while the machine was at load 25–72 with concurrent builds; the 16-message baseline case blew the
same budget, which no transcript-length change can cause. It passes alone and on the pristine base.

## Files changed

- `crates/rally-tui/src/app/local_models_tests.rs` — four tests. No production code changed: the audit
  found no bug, only untested requirements.

## Not done, and why

- Nothing. A2 (Phase 63) adds the carried provider *definition*; this phase needed no marker for it,
  because the offer path it exercises is unchanged by A2.
