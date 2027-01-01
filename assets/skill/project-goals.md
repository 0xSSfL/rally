<!--
  Built-in skill. Name and description are registered in code at
  crates/rally-core/src/skills.rs. The body below becomes the skill's content.
  Original Rally guidance: what this project is optimising for, written as
  measurable goals so agents can judge their own work. Principles only; no
  third-party text or assets.
-->

# Project goals

Load this skill when choosing what to work on, scoping a change, or
judging whether a result is good enough. Goals exist so an agent can
decide without asking: if a change moves a goal, it is probably right;
if it moves none, it is probably noise; if it trades one goal against
another, say so explicitly and let the tradeoff be reviewed.

## The goal above the goals

Trust per change. Every merged change should make the owner more
willing to merge the next one without checking. Volume is not the goal:
a hundred unreviewable PRs are worth less than ten that each arrive with
proof. Speed matters only as time-to-proof — how fast a change becomes
something the owner can see, run, and approve.

## Measurable goals

Each goal names how it is measured. A goal nobody measures is a wish;
when a measurement does not exist yet, building it is part of the work.

- **Main is always green.** The default branch builds and its test suite
  passes at every commit. Measured by CI on the exact merge commit, not
  on the branch head. A red main stops feature work until it is green.
- **Every PR carries proof.** 100% of PRs attach evidence appropriate to
  the change: screenshots for GUI, a real run for agent behaviour, a
  benchmark table for performance claims, test output for logic.
  Measured by the PR template check; "trust me" is not proof.
- **Revert rate stays near zero.** Changes that have to be undone after
  merge are counted and their cause recorded. A rising revert rate means
  review or proof is failing, and the fix is in the process, not in
  telling builders to try harder.
- **Time-to-proof shrinks.** From starting a ticket to the owner seeing
  screenshots or a runnable artifact. Measured per round; the bottleneck
  (build time, check re-runs, waiting on review) is named, not guessed.
- **Checks are fast enough to run.** Lint, typecheck, and the relevant
  test slice re-run in seconds, not minutes, so nobody is tempted to
  skip them. Measured by timing the commands; a check too slow to run
  is a check that does not exist.
- **Native-test debt is visible.** Anything that could not be proven on
  the agent computer (real hardware, another OS, a phone) is labelled
  unproven with the exact artifact the owner must test. Debt is counted,
  never silently carried.
- **No repeated corrections.** When the owner corrects something, it
  becomes a rule, a check, or a skill edit — so the same correction is
  never needed twice. Measured by counting repeat corrections per round;
  the target is zero.

## What we do not optimise

- Lines of code, PR count, or agent activity. These measure motion, not
  progress.
- Features nobody asked for. A finished, proven small thing beats a
  sprawling half-built one.
- Novel infrastructure. Existing tools first; build only for a
  demonstrated gap, and say what the gap is.
- Cleverness that the next reader cannot maintain. The codebase must
  stay replaceable-operator friendly: standard stacks, open formats,
  documented build/run/test/recovery.

## Current targets (dated 2026-12-31)

- Time-to-proof: screenshots or a runnable artifact in the same round
  the ticket starts; a PR opens only after the owner approves the
  screenshots, and merges only on the owner's word.
- Check re-run time: lint in seconds (measured 3.7s median,
  2026-12-31, crates/rally-desktop/README.md) so it runs on every save;
  typecheck (measured 54s) and the relevant test slice before delivery,
  full suite in CI on the exact commit.
- Revert rate: any revert triggers a process review of how proof and
  review missed it — the ceiling is effectively zero, not a quota.
- Native-test debt: zero unlabelled debt. Anything unproven on real
  hardware is labelled with the exact artifact and check the owner must
  run, and no release ships on untested native behaviour.
- Headline goal: trust per change — every merged change makes the owner
  more willing to merge the next one without checking.

## Using goals on a ticket

1. Name which goal the ticket moves and how you will know (the measure,
   before and after).
2. If it moves no goal, question the ticket before building it.
3. If it trades goals — speed against proof, features against green
   main — write the tradeoff in the PR. Unstated tradeoffs get decided
   by accident.
4. Report results against the measure, honestly, including "it did not
   improve". A missed goal with evidence is useful; a claimed win
   without evidence is not.
