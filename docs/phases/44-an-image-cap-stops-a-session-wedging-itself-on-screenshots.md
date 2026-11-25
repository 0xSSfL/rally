# Phase 44 — an image cap stops a session wedging itself on screenshots (feat/fleet-session-dir)

**Done.** A session replays its whole history every turn. An endpoint that enforces a hard
per-request image limit therefore answers `400 too_many_images` ("At most 8 images per request") on
*every* turn once the transcript holds more screenshots than it allows — the session is wedged
forever, because the next turn resends exactly the same images.

- `rally-ai`'s new `images.rs` bounds the images one request carries: the oldest are replaced with
  `[image omitted: <file>]` (named, so the model knows what it lost and can read it again) and the
  newest are kept. `DEFAULT_MAX_IMAGES = 8` is the strictest limit seen in the wild, applied when a
  model declares nothing, so a model that says nothing still cannot wedge.
- `Compatibility::max_images` (`maxImages` on the wire) lets a model — or its provider, which its
  models inherit — raise the cap; `0` elides every image. `compile.rs` reads it once per request
  rather than per message.
- Documented where the other per-model knobs live (`docs/USAGE.md`, "One compatibility knob rally
  adds: `maxImages`", including the wedge-forever rationale and the `/compact` escape) and listed
  as a deliberate difference from upstream in `docs/COMPATIBILITY.md`.

Files: `crates/rally-ai/src/images.rs` (new), `crates/rally-ai/src/compile.rs`,
`crates/rally-ai/src/types.rs`, `crates/rally-ai/src/media.rs`, `crates/rally-ai/src/lib.rs`,
`crates/rally-config/src/schema.rs`, `docs/USAGE.md`, `docs/COMPATIBILITY.md`.

Tests: 9 in `crates/rally-ai/src/images.rs` — `under_the_cap_is_unchanged`,
`over_the_cap_keeps_the_newest_and_names_the_oldest`, `zero_images_is_a_no_op`,
`a_mixed_message_keeps_its_text`, `count_never_exceeds_the_cap`,
`tool_result_images_are_counted_and_stubbed_in_place`,
`a_stub_falls_back_to_the_media_type_without_a_filename`, `non_image_media_is_left_alone`,
`zero_cap_elides_every_image`.
- NOT committed/pushed — pending human validation.
