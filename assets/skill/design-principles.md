<!--
  Built-in skill. Name and description are registered in code at
  crates/rally-core/src/skills.rs. The body below becomes the skill's content.
  Original Rally guidance: the owner's taste written as decision rules, so
  agents decide the way the owner would instead of re-asking. Principles
  only; no third-party text or assets.
-->

# Design principles

The `design` skill covers how to design a surface. This skill covers how
to *decide*: the tradeoffs, defaults, and nevers that resolve the choices
a mockup does not. Load it before proposing, building, or reviewing any
user-facing change, and when two good options conflict. If a decision is
settled here, do not re-ask it; if it is not, decide, write the reasoning
down, and add the outcome here so it is settled next time.

## How to use this file

- Each principle is a default with a reason. Deviating is allowed when
  the reason does not apply — say so explicitly in the PR or report.
- The owner-taste section at the end is settled taste, recorded once
  with dates. When the owner settles a new question, add it there; a
  decision that lives only in chat will be re-asked and re-litigated.
- A principle that keeps losing in practice gets edited or deleted, not
  worked around. Stale taste is worse than no taste.

## Interruption matches consequence

- Stopping the user is a cost. Pay it only when the action is
  consequential or hard to reverse: updating and restarting, trusting a
  workspace, deleting something irreplaceable.
- Reversible, low-risk actions never interrupt. The control itself
  morphs inline through its states — idle, working with progress,
  verifying, done, error with retry — and the user keeps browsing.
  State the cost (size, time, quota) on the row before the click, so no
  confirmation is owed afterwards.
- Background work reports passively. It never steals focus, pops a
  modal, or demands attention before the user chooses to look.
- When interruption is warranted, it is one centered popup: exact cost
  up front, one primary button naming the action, quiet cancel, safe
  dismiss. Not a top banner, not an inline card pretending to be a
  decision.

## One surface per thing

- Every fact, control, and status has exactly one home. The same
  version, duration, error, or setting shown in two places will drift,
  and the user will believe the wrong one. Pick the home, link to it
  from elsewhere, delete the duplicate.
- Before adding a page, panel, or setting, name what it replaces. New
  surface area must retire old surface area, or justify why both live.
- Fewer steps beat more settings. A good default the user never touches
  is worth more than a toggle for every preference. Add a setting only
  when real users genuinely diverge and no default serves both.

## Rendered, never raw

- The user sees the rendered thing, never the payload: markdown as
  headings and tables, tool output as a collapsed card, quotes and
  attachments as chips. Raw markup, XML tags, JSON, stack traces, and
  placeholder tokens in the UI are defects, not content.
- If something cannot be rendered faithfully, show a clean summary with
  an expand affordance. Never dump the raw form and call it honesty.
- Designed, not screenshotted: surfaces are composed for the reader —
  hierarchy, spacing, one focal point — not captured from wherever the
  data happened to be.

## Features work by default

- If it works, it is on. No experimental toggles, no future pages, no
  convincing surface for something that does not exist. A half-built
  feature hidden behind a flag is still half-built; finish it or cut it.
- Defaults carry the product. The first-run experience with zero
  configuration is the product most people will judge.
- Empty, loading, and error states are part of the feature, designed
  with the same care as the happy path — not leftovers.

## Proof before ship

- Screenshots before PR, owner approval before merge, owner word before
  release. A design claim without a rendered screenshot at real sizes
  is an opinion; the screenshot is the evidence.
- An independent reviewer checks the result before the owner sees it.
  Builder self-scores are not approval.
- Show the actual thing — playable, clickable, at real size — not a
  description of it. The owner judges with eyes, not with summaries.

## Never

- Never a native `<select>` where the product has its own dropdown
  grammar; platform chrome that ignores the design system reads as a
  bug.
- Never physical left/right layout assumptions. Logical start/end
  everywhere, so RTL mirrors instead of breaking.
- Never colour as the only signal, grey text below contrast floors, or
  hover-only essential actions.
- Never clutter as a substitute for hierarchy: redundant buttons, stray
  scrollbars, duplicated metadata, permanent chrome for occasional
  actions.
- Never fake it: placeholder pages, invented metrics, synthetic proof.

## Owner taste (settled, dated 2026-12-31)

- Density: compact and calm — compact sidebar, hover actions, no
  clutter, no stray scrollbars, no redundant buttons.
- Accent colour: sparing. Accent marks the one primary action or the
  one thing needing the owner (e.g. a Needs-you column), never decoration
  and never the only signal.
- Motion: functional only — a reversible control morphing inline through
  its states (installing a model: idle → downloading with progress →
  verifying → installed, error inline with retry), a working timer that
  stops when work stops. Decorative motion is noise.
- Sound and notifications: passive by default, one separated
  Settings → Notifications home. Background work never steals focus or
  pops a modal; centered popups are only for consequential flows
  (update-and-restart, trust, delete), never for a reversible install.
- Naming voice: plain and clean — clean named links, share icon only,
  labels that say what happens.
- Reference feel: a clean ChatGPT-like GUI for the shell and chat
  grammar (narration as the main message, tools collapsed under it),
  with Rally's own components where platform chrome would show (its own
  dropdown, never a native `<select>`).

## Resolving a conflict

1. Name the two options and what each costs the user (steps, attention,
   surprise, reversibility).
2. Check the principles above; most conflicts are already decided.
3. If undecided, pick the option that is easier to reverse, ship it
   behind proof (screenshots), and record the decision here with its
   reason so the next agent does not reopen it.
