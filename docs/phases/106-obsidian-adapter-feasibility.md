# Phase 106 — Obsidian adapter feasibility

## What was done

HO-44 (Phase 4D) checks rally's side of the adapter compatibility that a Claudian-style Obsidian client would need. Probed with the frozen binary (`8fbd16e4…69ffc0`) in an isolated HOME/XDG, `rally serve --stdio --port 0`, `RALLY_PASSWORD` set to a throwaway value, Basic auth `opencode:<password>`, no vault and no real credential involved.

## Conformance table

| Edge | Verdict | Evidence |
|---|---|---|
| Readiness line | EXECUTED | exactly one JSON line on stdout: `{"url":"http://127.0.0.1:PORT"}` |
| Basic auth `opencode:<password>` | EXECUTED | `/api/info` returns 200 with `{version, pid, hostname, urls, paths, capabilities…}` |
| `GET /api/model` | EXECUTED | 200, 8 712 bytes, `{location, data:[ModelInfo]}` with `id, modelID, providerID, type, family, name, compatibility, package, settings, capabilities, variants, time, cost, status` (a 5 s timeout is too short; 30 s is fine) |
| `GET /api/session` | EXECUTED | 200, `{"data":[],"cursor":{"previous":null,"next":null}}` |
| `GET /api/event` (SSE) | EXECUTED | streams `data: {"id":"evt_…","type":"server.connected","data":{}}` |
| `GET /api/experimental/job?descendants=true` | EXECUTED | 200, `{"data":[]}` |
| `--version` gate | EXECUTED | `rally v20261210.094435+cd02d1e (upstream 2.3.1)`; a gate on `2.3.1` passes, an exact-format gate may not |
| `opencode.db` path expectation | DISABLED by design | rally names its own database `rally.db` and never opens upstream's `opencode.db` (`crates/rally-util/src/global.rs:91-92`). A client that reads the database file directly cannot work; a client that uses the HTTP API needs no database file at all. |
| Session-tools plugin bridge | UNKNOWN | not probed; it needs a live session with tools. |

## What the adapter would need

- Use the HTTP/SSE API, never the database file.
- Tolerate the version string (match the `2.3.1` substring, not the exact format).
- A `{data}` envelope reader and per-type SSE handling.

## Limitations

Direct database access is deliberately impossible, and the SSE payloads were only observed for `server.connected`. No Claudian installation and no vault access were performed.
