# Browser agent benchmark

Deterministic fake-desktop fixture driving the **real**
`BrowserAgentAttach` round trip (control event → command RPC → executor →
result RPC, serialized). The executor is an in-memory fixture page shaped
like the desktop pane's outputs (tab state, ~6k-char snapshot content,
`changed`/`removed` action diffs). It measures attach-layer + ledger
overhead and result payload bytes — **not** page-load or guest-script
time, and it is not a real webview. Real-host proof still needs the
desktop app on the target OS.

Tasks per round: `tabs.open → snapshot → find → click → fill → wait →
navigate → snapshot`.

```sh
node scripts/browser-bench/run.mjs --rounds 200 --label mine \
  --out results/mine.json          # ledger on (when present)
node scripts/browser-bench/run.mjs --rounds 200 --ledger off \
  --label control --out results/control.json
```

Requires Node ≥ 22.6 (imports the TypeScript sources directly). On
pre-ledger code `--ledger on` reports `available: false` instead of
faking it, so the same script produces the baseline.

## Results (2026-12-28, Node v24.22.1)

Baseline = main `261117d` before the ledger (60 rounds,
`results/baseline.json`). After = same script, ledger on vs off in the
same code (200 rounds each, `results/after-ledger.json`,
`results/after-no-ledger.json`). Median ms per op; bytes are the result
payload the agent receives (approx tokens = bytes / 4).

| op | baseline ms | ledger-off ms | ledger-on ms | bytes | ~tokens | success |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| tabs.open | 0.005 | 0.004 | 0.011 | 190 | 48 | 100% |
| snapshot | 0.017 | 0.016 | 0.035 | 6,498 | 1,625 | 100% |
| find | 0.014 | 0.014 | 0.025 | 296 | 74 | 100% |
| click | 0.004 | 0.004 | 0.013 | 359 | 90 | 100% |
| fill | 0.004 | 0.004 | 0.013 | 251 | 63 | 100% |
| wait | 0.004 | 0.004 | 0.011 | 205 | 51 | 100% |
| navigate | 0.004 | 0.004 | 0.011 | 190 | 48 | 100% |

Honest read:

- **Ledger overhead is real but tiny**: ~7–11 µs per op, ~19 µs for
  snapshot (bounded result-size estimate over the 6.5k payload). Against
  real guest actions (tens to hundreds of ms) this is noise; against
  this fixture's microsecond ops it looks like 2–3×, which is why the
  absolute numbers matter.
- **Payload bytes and success rate are unchanged** by the ledger — it
  observes, it does not alter results.
- **Diff vs full snapshot**: a click diff is 359 B vs a 6,498 B snapshot
  (~18× smaller). The existing diff path is already the cheap path; the
  ledger records `diffBytes` so regressions are visible. No snapshot
  result caching was added: a page can mutate without a generation bump,
  so a cached snapshot could hand out stale refs — the observer flags
  repeated identical actions instead.
