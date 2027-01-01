<!--
  Built-in skill. Name and description are registered in code at
  crates/rally-core/src/skills.rs. The body below becomes the skill's content.
  Original Rally guidance: how to find out what is true before building on
  it. Principles only; no third-party text or assets.
-->

# Empirical research

Load this skill before improving anything — performance, quality, agent
behaviour, a skill, a rule — and whenever a claim needs evidence. The
rule is simple: measure first, change second, measure again with the
same instrument, keep only what wins. Intuition picks the hypothesis;
evidence decides whether it ships.

## The loop

1. **Hypothesis.** One sentence, falsifiable: "X will improve Y by
   roughly Z, because W." If you cannot state what would prove you
   wrong, you are not researching, you are decorating.
2. **Baseline.** Run the benchmark on the current code before touching
   it. If no benchmark exists for the area, creating one is the first
   deliverable, and the script stays in the repo so the next agent
   measures the same way.
3. **Change.** The smallest change that tests the hypothesis. One
   variable at a time; a bundle of changes with one measurement teaches
   nothing about which part worked.
4. **Same benchmark.** Identical inputs, machine conditions, and
   repetition count. Compare in an honest table: speed, token bytes,
   success rate, size, memory — whatever the change claims to improve.
5. **Keep or delete.** If it improved, keep it and record the numbers.
   If it did not, say so plainly and delete it. A change kept despite
   losing is a tax every future reader pays. No fake numbers, no
   synthetic samples presented as real results.

## Research before building

- Study how the best existing harnesses and tools solve the problem
  first. Take legitimate ideas and implement them originally; never copy
  proprietary code or assets. Principles travel, code does not.
- Investigate existing open source before building a new module. Judge
  demonstrated capability, licence, security, portability, CLI/API, and
  cost. Build only for a demonstrated gap, and name the gap.
- Check the claim, not the summary. Star counts, licence, last push,
  and whether the thing actually does what the write-up says — verified
  at the source, dated, because they change.

## Real conditions or labelled unproven

- Proof runs in the actual runtime, artifact, model, and host
  conditions the change affects. Unit tests, CI green, mocks, and
  previews are supporting evidence, not proof.
- Agent behaviour is proven with a real model: narration, tools, final
  answer, tokens/time/cost recorded.
- GUI changes are proven by interacting — panels, hover, resize, narrow
  widths — not only static screenshots. Terminal changes in a real PTY.
- What cannot be proven here is labelled unproven, with the exact
  artifact and check the owner must run. Never upgrade "untested" to
  "should work" in a report.

## A/B every rule

Skills, lint rules, prompts, and process steps are hypotheses too.

- Change one rule at a time. Run the old and new versions against the
  same fixed task set, blind where possible, and keep the winner.
- A rule that never fires, or fires and is always overridden, is dead
  weight: delete it and see if anything gets worse.
- Every repeated mistake becomes a check. When a bug ships, ask which
  mechanical check would have caught it, add that check, and prove it
  catches the original bug before trusting it.
- Plant bugs on purpose: break something a check claims to guard and
  confirm the check notices. A test suite that cannot fail is theatre.

## Recording what you learned

- Write the result where the next agent will find it: the benchmark
  script in the repo, the numbers in the PR, the lesson in the skill it
  belongs to. Distinguish observation from hypothesis from reviewed
  conclusion; do not promote a hunch to a rule.
- Date measurements. Numbers without a date and a machine are folklore.
- Prune stale rules on the same pass. Research that only adds is how a
  lean system becomes a museum.

## Current instruments (dated 2026-12-31)

- Desktop GUI / lint / typecheck: in `crates/rally-desktop`,
  `npm run lint` (oxlint with Rally's rules; measured 3.7s median),
  `npm run typecheck` (measured 54s), `npm test` (vitest). Rust:
  `cargo test --workspace --no-fail-fast`.
- Factory dispatch/gate latency: `node scripts/factory-bench.mjs`
  (naive pre-factory checks vs the dispatcher/gates, same inputs).
- Agent behaviour: a real model run in the actual runtime, with
  narration, tool calls, final answer, tokens/time/cost recorded; GUI
  changes proven by interacting at real sizes (wide and narrow
  screenshots), TUI changes in a real PTY/tmux session.
- Fixed task set for skill/rule A/B tests: the factory, board, page and
  lint-rule test suites (`src-react/lib/factory*.test.ts`,
  `src-react/pages/FactoryPage.test.tsx`, `lint/rally-plugin.test.mjs`)
  plus planted-bug checks — break what a rule claims to guard and
  confirm the check notices.
- Where results are recorded: the benchmark script in the repo, the
  honest before/after table in the PR, and the lesson in the skill it
  belongs to.
