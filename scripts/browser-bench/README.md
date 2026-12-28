# Browser agent benchmark

Deterministic fake-desktop fixture driving the **real**
`BrowserAgentAttach` round trip (control event → command RPC → executor →
result RPC, serialized). The executor is an in-memory fixture page shaped
like the desktop pane's outputs (tab state, ~6k-char snapshot content,
`changed`/`removed` action diffs).

Scope of the overhead claim: **attach layer + ledger record only** (plus,
in `steady` mode, cap eviction and the pane's entries-array copy). It is
**not** page-load or guest-script time, **not** React rendering of the
activity panel, and it is not a real webview. Real-host proof still needs
the desktop app on the target OS.

Tasks per round: `tabs.open → snapshot → find → click → fill → wait →
navigate → snapshot`.

```sh
node scripts/browser-bench/run.mjs --rounds 200 --label mine \
  --out results/mine.json          # ledger on, fresh empty ledger/round
node scripts/browser-bench/run.mjs --rounds 200 --ledger steady \
  --label steady --out results/steady.json
                                   # one ledger at cap + subscriber copy
node scripts/browser-bench/run.mjs --rounds 200 --ledger off \
  --label control --out results/control.json
```

Requires Node ≥ 22.6 (imports the TypeScript sources directly). On
pre-ledger code `--ledger on|steady` reports `available: false` instead of
faking it, so the same script produces the baseline. Note the script
itself was added in the ledger branch: the baseline below is this script
run against pre-ledger main, not a measurement that existed on main.

## Results (2026-12-28, Node v24.22.1)

Baseline = main `261117d` before the ledger (60 rounds,
`results/baseline.json`). After = same script in the same code, ledger
off vs on vs steady (200 rounds each, `results/after-no-ledger.json`,
`results/after-ledger.json`, `results/after-ledger-steady.json`).
Median ms per op; bytes are the result payload the agent receives
(approx tokens = bytes / 4).

| op | baseline ms | ledger-off ms | ledger-on ms | ledger-steady ms | bytes | ~tokens |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| tabs.open | 0.005 | 0.004 | 0.011 | 0.013 | 190 | 48 |
| snapshot | 0.017 | 0.015 | 0.024 | 0.026 | 6,498 | 1,625 |
| find | 0.014 | 0.013 | 0.023 | 0.024 | 296 | 74 |
| click | 0.004 | 0.004 | 0.012 | 0.014 | 359 | 90 |
| fill | 0.004 | 0.004 | 0.012 | 0.014 | 251 | 63 |
| wait | 0.004 | 0.003 | 0.011 | 0.013 | 205 | 51 |
| navigate | 0.004 | 0.004 | 0.011 | 0.013 | 190 | 48 |

Honest read:

- **Ledger overhead is real but tiny**: ~7–10 µs per op by median
  (attach + record; ~9 µs for snapshot, whose bounded result-size
  estimate walks the 6.5k payload). Steady state — ledger held at its
  200-entry cap with a subscriber copying the entries array on every
  record, as the pane's state mirror does — adds only ~1–2 µs more per
  op by median. React rendering of the panel is not measured. Against
  real guest actions (tens to hundreds of ms) this is noise; against
  this fixture's microsecond ops it looks like 2–3×, which is why the
  absolute numbers matter.
- **Read medians, not means**: the snapshot mean is dominated by
  outliers (e.g. steady mean 0.174 ms vs median 0.026 ms in the run
  above; in an earlier run the ledger-off snapshot mean exceeded the
  ledger-on mean). Means at this scale measure GC/scheduler noise, not
  ledger cost.
- **Payload bytes are unchanged** by the ledger — it observes, it does
  not alter results. The fixture's 100% success rate is trivial: it is
  deterministic, injects no failures, and proves nothing about
  reliability on real pages.
- **Diff vs full snapshot**: a click diff is 359 B vs a 6,498 B snapshot
  (~18× smaller). The existing diff path is already the cheap path; the
  ledger records `diffBytes` so regressions are visible. No snapshot
  result caching was added: a page can mutate without a generation bump,
  so a cached snapshot could hand out stale refs — the observer flags
  repeated identical read-only actions (`snapshot`/`tabs.list`) instead.
