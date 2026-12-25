#!/usr/bin/env python3
"""Tests for paired_benchmark. Run: python3 -m unittest discover -s scripts/eval"""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import paired_benchmark as pb

PRICES = {"input": 3.0, "cache_read": 0.30, "cache_write": 3.75, "output": 15.0}


def row(arm, task, rep, correct=True, inp=100_000, cache_read=0, cache_write=0,
        out=1_000, requests=6, tool_bytes=37_668, req_bytes=300_000, elapsed=30.0):
    return {"arm": arm, "task": task, "rep": rep, "correct": correct,
            "requests": requests, "elapsed_s": elapsed, "request_bytes": req_bytes,
            "first_tool_bytes": tool_bytes, "first_n_tools": 29,
            "tokens": {"input": inp, "output": out, "reasoning": 0,
                       "cache_read": cache_read, "cache_write": cache_write, "cost": 0.0}}


class Pricing(unittest.TestCase):
    def test_cache_read_priced_below_uncached(self):
        # Same total input; 90% cache-read must cost far less than all-uncached.
        cold = pb.price_row(row("base", "t", 1), PRICES)
        warm = pb.price_row(row("base", "t", 1, cache_read=90_000), PRICES)
        self.assertAlmostEqual(cold, 0.315)
        self.assertAlmostEqual(warm, 0.072)
        self.assertLess(warm, cold / 4)

    def test_prefix_rewrite_can_reverse_token_win(self):
        # Treatment sends 20% fewer input tokens but rewrites cache every run:
        # cache-priced it must come out MORE expensive (the masking trap).
        base = row("base", "t", 1, inp=100_000, cache_read=90_000)
        treat = row("v2", "t", 1, inp=80_000, cache_read=0, cache_write=70_000)
        self.assertLess(treat["tokens"]["input"], base["tokens"]["input"])
        self.assertGreater(pb.price_row(treat, PRICES), pb.price_row(base, PRICES))

    def test_anthropic_split_flag(self):
        r = row("base", "t", 1, inp=10_000, cache_read=90_000)
        self.assertAlmostEqual(pb.price_row(r, PRICES, input_includes_cache_read=False),
                               (10_000 * 3 + 90_000 * 0.3 + 1_000 * 15) / 1e6)


class Pairing(unittest.TestCase):
    def test_errors_and_unpaired_counted_not_dropped_silently(self):
        rows = [row("base", "t1", 1), row("v2", "t1", 1),
                {"arm": "v2", "task": "t1", "rep": 2, "error": "TimeoutError"},
                row("base", "t1", 2), row("base", "t2", 1)]
        pairs, excluded = pb.pair_rows(rows, "base", "v2")
        self.assertEqual(len(pairs), 1)
        self.assertEqual(excluded["v2_error_or_incomplete"], 1)
        self.assertEqual(excluded["unpaired_keys"], 2)

    def test_no_pairs_raises(self):
        with self.assertRaises(ValueError):
            pb.analyze([row("base", "t", 1)], "base", "v2", PRICES)


class Gates(unittest.TestCase):
    def _rows(self, treat_tool_bytes, treat_correct=True):
        rows = []
        for rep in range(1, 6):
            rows.append(row("base", "t1", rep))
            rows.append(row("v2", "t1", rep, correct=treat_correct,
                            tool_bytes=treat_tool_bytes))
        return rows

    def test_inert_intervention_fails_gate(self):
        # PR #92 shape: disclosure expected, tool bytes unchanged -> INERT.
        rep = pb.analyze(self._rows(37_668), "base", "v2", PRICES,
                         expect_tool_byte_drop_pct=30.0)
        self.assertTrue(rep["intervention"]["inert"])
        self.assertFalse(rep["gates"]["pass"])

    def test_fired_intervention_passes(self):
        rep = pb.analyze(self._rows(14_000), "base", "v2", PRICES,
                         expect_tool_byte_drop_pct=30.0)
        self.assertFalse(rep["intervention"]["inert"])
        self.assertTrue(rep["gates"]["pass"])
        self.assertGreater(rep["intervention"]["tool_byte_drop_pct"], 60)

    def test_correctness_collapse_fails_gate(self):
        rep = pb.analyze(self._rows(14_000, treat_correct=False), "base", "v2", PRICES)
        self.assertEqual(rep["delta_solve_rate_pp"], -100.0)
        self.assertTrue(rep["gates"]["correctness_fail"])
        self.assertEqual(rep["treatment"]["cost_per_solved"], float("inf"))


class Stats(unittest.TestCase):
    def test_bootstrap_deterministic_and_brackets_mean(self):
        deltas = [(-1.0) ** i * i / 10 for i in range(40)]
        ci1, ci2 = pb.bootstrap_ci(deltas), pb.bootstrap_ci(deltas)
        self.assertEqual(ci1, ci2)
        self.assertLessEqual(ci1[0], sum(deltas) / len(deltas))
        self.assertGreaterEqual(ci1[1], sum(deltas) / len(deltas))

    def test_power_scales_with_variance(self):
        low_var = [0.0] * 90 + [1.0] * 10
        high_var = [1.0, -1.0] * 50
        self.assertLess(pb.required_pairs(low_var, 0.02),
                        pb.required_pairs(high_var, 0.02))
        self.assertGreater(pb.required_pairs(high_var, 0.02),
                           pb.required_pairs(high_var, 0.05))

    def test_expensive_failure_share_and_pass_all(self):
        rows = [row("base", "t1", 1), row("base", "t1", 2, correct=False, inp=300_000),
                row("v2", "t1", 1), row("v2", "t1", 2)]
        rep = pb.analyze(rows, "base", "v2", PRICES)
        self.assertGreater(rep["baseline"]["expensive_failure_share"], 0.7)
        self.assertEqual(rep["baseline"]["pass_all_reps_rate"], 0.0)
        self.assertEqual(rep["treatment"]["pass_all_reps_rate"], 1.0)
        self.assertLess(rep["treatment"]["cost_per_solved"],
                        rep["baseline"]["cost_per_solved"])


if __name__ == "__main__":
    unittest.main()
