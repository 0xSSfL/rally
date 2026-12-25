#!/usr/bin/env python3
"""Paired harness-benchmark analysis for Rally token/cycle optimizations.

Why this exists (2025-2026 literature, see harvest report):
- Raw input tokens hide cache economics: a prune that rewrites the cached
  prefix every turn can be a dollar loss while looking like a token win.
  So cost is priced with separate uncached / cache-read / cache-write /
  output rates, and the headline metric is cost per *solved* task.
- Single-run agent evals are noisy (multi-pp run-to-run variance even at
  temperature 0); small paired samples show direction, not proof. So every
  delta ships with a deterministic paired-bootstrap CI and a power estimate
  (pairs needed to detect a stated correctness delta).
- An optimization that never fires in the real config produces beautiful
  synthetic numbers and ~0 real delta (observed with PR #92 tool disclosure
  + observation masking in the stub-model bench). So the report has an
  explicit "intervention fired?" guard on first-request tool-definition
  bytes and total request bytes.

Input: JSONL rows, one per run, schema of harness-bench/results.jsonl:
  {arm, task, rep, correct, requests, elapsed_s, request_bytes,
   first_tool_bytes, first_n_tools,
   tokens: {input, output, reasoning, cache_read, cache_write, cost}}
Rows with "error" or missing "correct" are counted and excluded from
pairing, never silently dropped. Pairs are (task, rep) present in both arms.

Assumption (flagged in output): tokens.input includes cache_read tokens
(Anthropic-style split is input=uncached; pass --input-excludes-cache-read
for that). When tokens.cost > 0 it is reported but NOT used: repricing from
the split is the point.

Stdlib only. Exit code: 0 = gates pass, 2 = a gate failed, 1 = usage/data error.
"""
import argparse
import json
import math
import random
import statistics
import sys
from collections import defaultdict

Z_ALPHA = 1.959964  # two-sided 95%
Z_POWER80 = 0.841621


def load_rows(path):
    rows, bad = [], 0
    with open(path) as fh:
        for line in fh:
            line = line.strip()
            if not line:
                continue
            try:
                rows.append(json.loads(line))
            except json.JSONDecodeError:
                bad += 1
    return rows, bad


def price_row(row, prices, input_includes_cache_read=True):
    """Cache-priced dollar cost of one run from its token split."""
    tok = row.get("tokens") or {}
    cache_read = tok.get("cache_read", 0) or 0
    cache_write = tok.get("cache_write", 0) or 0
    inp = tok.get("input", 0) or 0
    uncached = max(inp - cache_read, 0) if input_includes_cache_read else inp
    out = (tok.get("output", 0) or 0) + (tok.get("reasoning", 0) or 0)
    return (
        uncached * prices["input"]
        + cache_read * prices["cache_read"]
        + cache_write * prices["cache_write"]
        + out * prices["output"]
    ) / 1_000_000.0


def pair_rows(rows, baseline, treatment):
    """Return (pairs, stats). pairs: list of (task, rep, base_row, treat_row)."""
    by_key = {}
    excluded = defaultdict(int)
    for row in rows:
        arm = row.get("arm")
        if arm not in (baseline, treatment):
            excluded["other_arm"] += 1
            continue
        if "error" in row or "correct" not in row:
            excluded[f"{arm}_error_or_incomplete"] += 1
            continue
        key = (row.get("task"), row.get("rep"))
        slot = by_key.setdefault(key, {})
        if arm in slot:
            excluded[f"{arm}_duplicate_key"] += 1
            continue
        slot[arm] = row
    pairs, unpaired = [], 0
    for (task, rep), slot in sorted(by_key.items(), key=lambda kv: str(kv[0])):
        if baseline in slot and treatment in slot:
            pairs.append((task, rep, slot[baseline], slot[treatment]))
        else:
            unpaired += 1
    excluded["unpaired_keys"] = unpaired
    return pairs, dict(excluded)


def bootstrap_ci(deltas, iters=4000, seed=20261223):
    """Deterministic paired bootstrap 95% CI for the mean delta."""
    n = len(deltas)
    if n == 0:
        return (float("nan"), float("nan"))
    if n == 1 or all(d == deltas[0] for d in deltas):
        return (deltas[0], deltas[0])
    if n > 2000:
        # CLT interval; bootstrap resampling is O(iters*n) for no gain here.
        mean = statistics.mean(deltas)
        half = Z_ALPHA * statistics.stdev(deltas) / math.sqrt(n)
        return (mean - half, mean + half)
    rng = random.Random(seed)
    means = []
    for _ in range(iters):
        means.append(sum(deltas[rng.randrange(n)] for _ in range(n)) / n)
    means.sort()
    return (means[int(0.025 * iters)], means[min(int(0.975 * iters), iters - 1)])


def required_pairs(deltas, target_delta):
    """Normal-approx pairs to detect target_delta in paired diffs (80% power)."""
    if len(deltas) < 2 or target_delta <= 0:
        return None
    sd = statistics.stdev(deltas)
    if sd == 0:
        # Zero observed variance (e.g. deterministic stub model) is not
        # evidence of power; a real model will vary. Report unknown.
        return None
    return math.ceil(((Z_ALPHA + Z_POWER80) * sd / target_delta) ** 2)


def arm_summary(rows, prices, includes):
    solved = sum(1 for r in rows if r.get("correct"))
    total_cost = sum(price_row(r, prices, includes) for r in rows)
    fail_cost = sum(price_row(r, prices, includes) for r in rows if not r.get("correct"))
    # pass^k: fraction of tasks solved on every rep present for that task
    by_task = defaultdict(list)
    for r in rows:
        by_task[r.get("task")].append(bool(r.get("correct")))
    pass_all = (
        sum(1 for v in by_task.values() if all(v)) / len(by_task) if by_task else float("nan")
    )
    return {
        "runs": len(rows),
        "solved": solved,
        "solve_rate": solved / len(rows) if rows else float("nan"),
        "pass_all_reps_rate": pass_all,
        "total_cost": total_cost,
        "cost_per_solved": total_cost / solved if solved else float("inf"),
        "expensive_failure_share": fail_cost / total_cost if total_cost else 0.0,
        "median_requests": statistics.median([r.get("requests", 0) for r in rows]) if rows else None,
        "median_elapsed_s": statistics.median([r.get("elapsed_s", 0) for r in rows]) if rows else None,
    }


def analyze(rows, baseline, treatment, prices, includes=True,
            expect_tool_byte_drop_pct=0.0, correctness_margin_pp=2.0):
    pairs, excluded = pair_rows(rows, baseline, treatment)
    if not pairs:
        raise ValueError("no complete (task, rep) pairs across both arms")
    base_rows = [p[2] for p in pairs]
    treat_rows = [p[3] for p in pairs]

    def deltas(fn):
        return [fn(t) - fn(b) for _, _, b, t in pairs]

    d_correct = deltas(lambda r: 1.0 if r.get("correct") else 0.0)
    d_cost = deltas(lambda r: price_row(r, prices, includes))
    d_cycles = deltas(lambda r: float(r.get("requests", 0)))
    d_req_bytes = deltas(lambda r: float(r.get("request_bytes", 0)))
    d_tool_bytes = deltas(lambda r: float(r.get("first_tool_bytes", 0)))

    discordant = {
        "base_only_solved": sum(1 for d in d_correct if d < 0),
        "treat_only_solved": sum(1 for d in d_correct if d > 0),
    }
    # Intervention-fired guard: paired median first-request tool bytes.
    med_base_tool = statistics.median([r.get("first_tool_bytes", 0) for r in base_rows])
    med_treat_tool = statistics.median([r.get("first_tool_bytes", 0) for r in treat_rows])
    tool_drop_pct = (
        100.0 * (med_base_tool - med_treat_tool) / med_base_tool if med_base_tool else 0.0
    )
    inert = expect_tool_byte_drop_pct > 0 and tool_drop_pct < expect_tool_byte_drop_pct

    ci_correct = bootstrap_ci(d_correct)
    correctness_gate_fail = ci_correct[0] < -(correctness_margin_pp / 100.0)

    return {
        "pairs": len(pairs),
        "excluded": excluded,
        "baseline": arm_summary(base_rows, prices, includes),
        "treatment": arm_summary(treat_rows, prices, includes),
        "delta_solve_rate_pp": 100.0 * statistics.mean(d_correct),
        "delta_solve_rate_ci95_pp": [100.0 * ci_correct[0], 100.0 * ci_correct[1]],
        "delta_cost_per_task": statistics.mean(d_cost),
        "delta_cost_ci95": list(bootstrap_ci(d_cost)),
        "delta_cycles_per_task": statistics.mean(d_cycles),
        "delta_cycles_ci95": list(bootstrap_ci(d_cycles)),
        "delta_request_bytes_per_task": statistics.mean(d_req_bytes),
        "delta_first_tool_bytes_per_task": statistics.mean(d_tool_bytes),
        "discordant": discordant,
        "intervention": {
            "median_first_tool_bytes": [med_base_tool, med_treat_tool],
            "tool_byte_drop_pct": tool_drop_pct,
            "expected_drop_pct": expect_tool_byte_drop_pct,
            "inert": inert,
        },
        "power": {
            "pairs_needed_for_2pp": required_pairs(d_correct, 0.02),
            "pairs_needed_for_5pp": required_pairs(d_correct, 0.05),
        },
        "gates": {
            "correctness_margin_pp": correctness_margin_pp,
            "correctness_fail": correctness_gate_fail,
            "inert_fail": inert,
            "pass": not (correctness_gate_fail or inert),
        },
        "assumptions": {
            "input_includes_cache_read": includes,
            "prices_per_mtok": prices,
        },
    }


def fmt(report):
    b, t = report["baseline"], report["treatment"]
    lines = [
        f"pairs={report['pairs']} excluded={report['excluded']}",
        f"solve_rate  base={b['solve_rate']:.3f} treat={t['solve_rate']:.3f} "
        f"delta={report['delta_solve_rate_pp']:+.2f}pp "
        f"CI95=[{report['delta_solve_rate_ci95_pp'][0]:+.2f},"
        f"{report['delta_solve_rate_ci95_pp'][1]:+.2f}]pp "
        f"discordant={report['discordant']}",
        f"pass_all_reps base={b['pass_all_reps_rate']:.3f} treat={t['pass_all_reps_rate']:.3f}",
        f"cost/solved base=${b['cost_per_solved']:.4f} treat=${t['cost_per_solved']:.4f} "
        f"delta_cost/task=${report['delta_cost_per_task']:+.4f} "
        f"CI95=[{report['delta_cost_ci95'][0]:+.4f},{report['delta_cost_ci95'][1]:+.4f}]",
        f"expensive_failure_share base={b['expensive_failure_share']:.3f} "
        f"treat={t['expensive_failure_share']:.3f}",
        f"cycles/task delta={report['delta_cycles_per_task']:+.2f} "
        f"CI95=[{report['delta_cycles_ci95'][0]:+.2f},{report['delta_cycles_ci95'][1]:+.2f}] "
        f"median_elapsed base={b['median_elapsed_s']}s treat={t['median_elapsed_s']}s",
        f"request_bytes/task delta={report['delta_request_bytes_per_task']:+.0f} "
        f"first_tool_bytes/task delta={report['delta_first_tool_bytes_per_task']:+.0f}",
        f"intervention tool_byte_drop={report['intervention']['tool_byte_drop_pct']:.2f}% "
        f"(expected>={report['intervention']['expected_drop_pct']}%) "
        f"inert={report['intervention']['inert']}",
        f"power pairs_needed 2pp={report['power']['pairs_needed_for_2pp']} "
        f"5pp={report['power']['pairs_needed_for_5pp']}",
        f"gates pass={report['gates']['pass']} "
        f"(correctness_fail={report['gates']['correctness_fail']}, "
        f"inert_fail={report['gates']['inert_fail']})",
    ]
    return "\n".join(lines)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("results", help="JSONL results file")
    ap.add_argument("--baseline", default="base")
    ap.add_argument("--treatment", default="v2")
    ap.add_argument("--price-input", type=float, default=3.0, help="$/MTok uncached input")
    ap.add_argument("--price-cache-read", type=float, default=0.30)
    ap.add_argument("--price-cache-write", type=float, default=3.75)
    ap.add_argument("--price-output", type=float, default=15.0)
    ap.add_argument("--input-excludes-cache-read", action="store_true",
                    help="tokens.input is already uncached-only (Anthropic split)")
    ap.add_argument("--expect-tool-byte-drop-pct", type=float, default=0.0,
                    help="fail as INERT if median first-request tool bytes drop less")
    ap.add_argument("--correctness-margin-pp", type=float, default=2.0)
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args(argv)
    prices = {"input": args.price_input, "cache_read": args.price_cache_read,
              "cache_write": args.price_cache_write, "output": args.price_output}
    try:
        rows, bad = load_rows(args.results)
        report = analyze(rows, args.baseline, args.treatment, prices,
                         includes=not args.input_excludes_cache_read,
                         expect_tool_byte_drop_pct=args.expect_tool_byte_drop_pct,
                         correctness_margin_pp=args.correctness_margin_pp)
    except (OSError, ValueError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    report["unparseable_lines"] = bad
    print(json.dumps(report, indent=2) if args.json else fmt(report))
    return 0 if report["gates"]["pass"] else 2


if __name__ == "__main__":
    sys.exit(main())
