# Phase 43 — importing a chat works on every environment, over the relay (feat/fleet-session-dir)

**Done.** `ctrl+x i` opened the import picker against the server the TUI is *connected to*, so after
a switch it had nothing to offer, and a peer without the feature answered `404` with no
explanation.

- **The import API is a real route pair.** `rally-server`'s `rally_api` registers the import
  endpoints (the source list, and one import) next to the spec routes, and `rally-backend`'s new
  `rally_import` adapts the live app to them. The wire shape is camelCase like every other rally
  API; a source that cannot run keeps the reason it cannot.
- **A registered importer answers the wire shape; an unregistered one answers `501`.** A peer old
  enough to have no importer answers `501` rather than `404`, so the picker can say "that machine
  is too old" instead of "nothing to import".
- **The picker follows the switch.** `app/import.rs` asks the *current* client, so opening it after
  a switch lists that machine's sources; `on_this_machine` gates the paths it advertises, so an
  attachment path is only offered where it exists.
- **Relay transport.** `rally-connect`'s `chat.http` op carries a stream: `stream_id` names the
  stream, `cursor` says how many bytes the requester already has, and `close` releases the upstream
  connection when the client goes away. Every field after `stream` is additive and defaulted, so an
  older peer parses the frame and gets the old single-batch answer.

Files: `crates/rally-server/src/rally_api.rs`, `crates/rally-server/src/app.rs`,
`crates/rally-server/src/router.rs`, `crates/rally-server/src/server.rs`,
`crates/rally-backend/src/rally_import.rs`, `crates/rally-backend/src/lib.rs`,
`crates/rally-tui/src/app/import.rs`, `crates/rally-tui/src/api/mod.rs`,
`crates/rally-tui/src/api/types.rs`, `crates/rally-connect/src/chat.rs`.

Tests added:
- `rally-server/tests/rally_api.rs`: `unregistered_import_endpoints_answer_501_not_404`,
  `import_endpoints_require_auth`, `a_registered_importer_answers_the_camel_case_wire_shape`,
  `an_import_failure_carries_the_implementation_reason`,
  `the_extras_do_not_disturb_the_spec_routes`.
- `rally-backend/src/rally_import.rs`: `a_source_maps_to_every_wire_field`,
  `an_unavailable_source_keeps_its_reason`, `an_outcome_maps_to_every_wire_field`,
  `the_wire_shape_is_camel_case`.
- `rally-tui/src/app/import_tests.rs`: `the_picker_opens_on_a_remote_environment`,
  `a_404_or_501_means_the_peer_is_too_old`, `an_old_peer_explains_itself_instead_of_an_empty_list`,
  `a_real_failure_closes_the_picker_and_reports_the_error`,
  `every_source_is_a_row_and_the_counts_match_what_the_import_delivers`,
  `the_summary_counts_imported_and_already_present_rows`,
  `a_finished_import_reports_and_an_empty_one_does_not`,
  `on_this_machine_is_false_after_a_switch`,
  `a_pasted_attachment_advertises_its_path_only_on_this_machine`.
- NOT committed/pushed — pending human validation.
