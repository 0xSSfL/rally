# Phase 45 — the relay streams an SSE answer instead of buffering it (feat/fleet-session-dir)

**Done.** A relayed `chat.http` request with `stream: true` was cut short and buffered: the
answering machine collected the whole SSE answer and sent it as one batch, so a long generation
arrived only at the end and a live one could not be watched at all.

- `rally-connect`'s `http.rs` keeps a per-stream buffer keyed by `(requester, stream_id)`, so two
  clients never share a cursor. `take_chunk` hands back only the bytes after the requester's
  `cursor`; an ended stream answers `done` with no more bytes; a cursor from a stream that has
  already been swept is served from the buffer start instead of replaying the whole answer.
- One answer never exceeds the frame budget, so a large chunk cannot make one frame enormous.
- `close` releases the upstream connection: a client that goes away would otherwise leave the
  session lingering until it idled out. `sweep_streams` reclaims a stream nobody has read for
  `STREAM_IDLE` and closes its upstream.
- `close()` now sets the flag with `watch::Sender::send_replace`: `send` is a no-op when the sole
  receiver has dropped, so a closed stream never reported itself closed.
- Everything is additive on the wire: an older peer sees the same frame it always did.

Files: `crates/rally-connect/src/http.rs` (`StreamState`, `take_chunk`, `answer_stream`,
`close_stream`, `sweep_streams`, the `STREAM_*`/`MAX_*` constants),
`crates/rally-connect/src/chat.rs` (`ChatOp::Http`'s `stream_id`/`cursor`/`close`, `answer_as`),
`crates/rally-connect/Cargo.toml`, `crates/rally-tui/src/api/mod.rs`.

Tests: 9 in `crates/rally-connect/src/http.rs` —
`take_chunk_hands_back_what_the_cursor_has_not_seen`,
`an_ended_stream_answers_done_with_no_more_bytes`,
`a_stale_cursor_is_served_from_the_buffer_start_instead_of_replaying`,
`one_slice_never_exceeds_the_frame_budget`,
`an_idle_stream_is_swept_and_its_upstream_connection_closed`,
`closing_an_unknown_stream_is_harmless`, `a_closed_stream_reports_it_instead_of_hanging`,
`a_streamed_body_arrives_whole_and_in_order_across_chunk_boundaries` (a real axum SSE endpoint,
end-to-end through `answer_stream`),
`a_plain_reply_stays_wire_compatible_with_peers_that_cannot_stream`.
- `cargo test -p rally-connect --lib` — **73 passed**, 0 failed.
- NOT committed/pushed — pending human validation.
