<!--
  Built-in skill. Name and description are registered in code at
  crates/rally-core/src/skills.rs. The body below becomes the skill's content.
  Original Rally guidance: principles researched from public design systems
  and agent skills, written for Rally. No third-party text or assets.
-->

# Design

Use this skill whenever you design, build, or review anything a person
sees or touches: screens, panels, dialogs, composers, settings, landing
pages, empty/loading/error states, or a screenshot someone sent you.
Design is not decoration added after the code works. It is how the
interface explains itself: what matters first, what can be done, and
what just happened.

## The loop (never skip the screenshot)

1. **Understand before drawing.** Name the one job of the surface, the
   primary action, and what the user already knows when they arrive.
   Read the existing design system, tokens, and neighbouring screens
   first; a new surface must look like it belongs to the same product.
2. **Plan the hierarchy in words.** Primary content, supporting
   content, controls, metadata — in that order of visual weight. If
   everything is bold, large, or bordered, nothing is.
3. **Build with the system.** Reuse components and tokens; introduce a
   new pattern only when no existing one fits, and then make it
   reusable rather than one-off.
4. **Render and look.** Screenshot the real UI at real sizes: a wide
   window, a narrow window, and the smallest size the product supports.
   Interact — hover, focus, resize, scroll, empty and error states.
   A design you have not seen rendered is a guess.
5. **Critique like a stranger.** First-glance: what is this, what do I
   do first, what is noise? Check alignment, spacing rhythm, contrast,
   and whether any element floats, overlaps, duplicates, or leaks raw
   internals. Fix, re-render, look again. Two passes minimum.
6. **Show proof.** Deliver before/after screenshots at the same sizes,
   name what is proven and what still needs a native/device check.

## Hierarchy and layout

- One dominant focal point per surface; one primary action. Secondary
  actions are visibly quieter (ghost/text), destructive ones are
  separated and labelled with the consequence.
- Whitespace is hierarchy: related items sit close, groups separate
  generously. Use a spacing scale (4/8/12/16/24/32/48) and nothing
  between steps; align everything to the grid and to each other —
  1–2px misalignment reads as sloppiness before anyone can say why.
- Density is earned by alignment, not cramming. Developer tools can be
  dense and calm at once: consistent rows, muted metadata, progressive
  disclosure instead of permanent chrome.
- Panels dock flush inside the layout. A pane that overlaps the
  sidebar, floats detached with its own border, or keeps a stale size
  after resize is a bug, not a style. Verify bounding boxes at several
  widths; floating is reserved for true overlays (menus, popovers,
  dialogs) that dismiss back to a clear place.
- Navigation recedes: compact sidebar, quiet inactive states, one
  clear selected state, hover actions instead of permanent buttons.
  No stray scrollbars, no redundant buttons, no clutter.

## Typography

- A fixed type scale, never freestyle sizes. For app UI a working
  scale is roughly 11/12/13/14/16/20/24/30; chat/markdown body sits
  near 16px with generous line height (~1.6–1.7) and a readable
  measure (about 65–75 characters). Headings get real size steps and
  margin rhythm — a title that looks like body text is a failed title.
- Hierarchy from size and weight together; at most two weights per
  surface. Slightly tighter tracking on large text, slightly looser
  on small captions.
- Monospace is for code, commands, IDs, versions, and shortcuts —
  never for prose, and prose never renders as raw markup.
- Rendered content must be rendered: markdown becomes headings,
  tables, lists, and code blocks; release notes, quotes, and tool
  output never show literal `##`, `**`, `>`, or XML tags to the user.
  If a format cannot be rendered, show a clean summary card with an
  expand affordance, not the raw payload.

## Colour and dark mode

- Neutrals carry the interface; one accent carries meaning. Semantic
  tokens (background, surface, elevated, border, text, muted, accent,
  danger) — never raw hex scattered through components, so themes and
  dark mode stay coherent.
- Dark surfaces are near-black with subtle elevation steps, not flat
  pure black; borders organise by adjacency. Primary text bright but
  comfortable, secondary/tertiary visibly quieter yet still legible.
- Contrast is a floor, verified mechanically: WCAG AA 4.5:1 for body
  text, 3:1 for large text and meaningful glyphs, placeholders
  included. Low-contrast "premium" grey that fails AA is just
  unreadable.
- Colour is never the only signal: pair status colour with an icon,
  label, or position. Success/warning/danger hues are reserved for
  state, not decoration. Avoid the generic generated look — purple
  gradients, glassy cards, and glow used as a substitute for hierarchy.

## Components and patterns

- **Design is behavior, not just placement: match interruption to
  consequence.** Centered popups are only for consequential or
  irreversible flows — update restart, workspace trust, delete —
  where stopping the user is the point. Reversible, low-risk actions
  (installing a model, downloading an asset, toggling a feature)
  never interrupt with a modal: the row/button itself morphs inline
  through its states (idle → downloading with MB/total and % →
  verifying → installed; error inline with retry; cancel inline),
  and the user keeps browsing while it runs. Cost (size, RAM) is
  stated on the row before the click, so no confirmation is owed.
  A popup for a reversible action is an anti-pattern even when it
  looks clean. When a popup is warranted: dimmed backdrop, exact
  cost up front, one primary button naming the action
  ("Update to 0.4.1"), quiet Cancel/Dismiss, Escape and backdrop
  dismiss safely, focus trapped and restored, progress states in
  the same popup, dismissing mid-flow never silently kills work.
  Background work never steals focus with a modal — it reports
  passively until the user chooses to look.
- **Chips carry context.** Quotes, selections, attachments, and
  mentions appear as removable chips/cards above or inside the
  composer — snippet preview, source label, numbered when several
  ("Selection 1", "Selection 2"), each dismissible. Never dump raw
  quoted markdown (`> ...`) or placeholder tags (`[Image 1]`) into the
  editable text; the chip is the representation, the payload carries
  the reference.
- **Tool activity is a card, not a dump.** Command/tool results render
  as a collapsed row: what ran, state, duration, exit code; output
  expands on demand, long output truncated with a way to see all.
  Narration first, tools collapsed under it. Metadata appears once:
  a duration shown in the header is not repeated in a "worked for"
  line, and token rates/elapsed timers stop when work stops.
- **Composer stays the product's composer.** In Rally that means the
  old Rally composer bar with its controls and layout grammar; never
  replace it with a ChatGPT pill or redesign it without
  owner-approved screenshots. Attachments (image,
  audio, PDF, text) attach by paste, drag, and picker with preview
  chips; unsupported types get one clear error in one place, never
  duplicated as inline text plus toast. Pasting an image must work
  on every supported platform, including screenshot clipboards.
- **Settings cards are separated.** Each settings group is its own
  clearly bounded card with breathing room, never touching like one
  linked block; related controls group, unrelated ones do not share
  a card to save space.
- **States are designed, not defaulted.** Empty states say what goes
  here and offer the first action. Loading uses skeletons matching
  the final layout, not spinners that shift content. Errors say what
  happened, what was preserved, and the next step. Optimistic UI
  where safe; immediate visible feedback (within ~100ms) always.
- **Keyboard is a first-class input.** Every action reachable and
  operable by keyboard, visible focus rings designed as part of the
  aesthetic (never stripped), command palette for frequent actions,
  shortcuts discoverable on hover. Icon-only buttons carry labels
  for assistive tech and tooltips for humans.

## Motion

- Motion explains change: where a panel came from, what a dialog
  covers, that a list reordered. 150–250ms, ease-out, transform and
  opacity only. Decorative motion that delays the task is removed.
- `prefers-reduced-motion` collapses movement to quick fades. This
  is a contract, not a preference to approximate.
- No layout shift: reserved space for loading media, stable
  scrollbars, overlays (scroll buttons, toasts) never cover the text
  the user is reading.

## RTL, i18n, and accessibility

- Layout mirrors for RTL languages using logical properties
  (start/end, not left/right); quoted or mixed-direction snippets
  keep their own direction inside the chip, numbers and code stay
  LTR. Test with real Arabic/Hebrew text, not lorem ipsum.
- Strings survive translation length: buttons and chips grow or
  truncate gracefully, never overlap. Dates, sizes, and numbers use
  locale formatting.
- Touch targets at least 44×44pt even when the glyph is smaller;
  pad the hit area. Full keyboard operability, semantic elements
  (`button` for actions, `a` for navigation), labelled controls,
  text equivalents for meaningful images and charts.

## Guardrails

- Project instructions outrank this skill. Where a repo's AGENTS.md
  or design system speaks — tokens, components, workflow, approval
  gates — it wins over the generic scales and defaults here.
- No fake features: no placeholder pages, experimental toggles, or
  convincing surfaces for things that do not exist. If it works it
  is on; if it does not exist, do not design it as if it does.
- Redact by default: tool output, logs, and screenshots never expose
  secrets, tokens, personal paths, session IDs, or infrastructure
  details; expanded raw output is explicit opt-in.
- Screenshots before ship: show rendered proof and get the owner's
  approval before a PR; merge and release only on the owner's word,
  with an independent reviewer checking the result first.

## Anti-patterns (each one shipped somewhere; do not repeat)

- Floating/detached panes overlapping chrome; stale sizes after resize.
- Raw internals in the UI: XML tags, markdown markers, JSON, stack
  traces, or placeholder tokens presented as content.
- Inline confirmation cards and top banners for decisions that
  deserve a centered popup; equally, centered popups interrupting
  reversible actions whose row could morph inline instead.
- Duplicated metadata: the same duration, error, or status shown in
  two places at once.
- Quote/attachment context dumped into editable text instead of chips.
- One-off spacing, sizes, and colours that ignore the token system.
- Hover-only essential actions; focus outlines removed; grey text
  below contrast floors; colour-only status.
- Claiming a design is done from code inspection alone, without
  rendered screenshots at real sizes and an interaction pass.

## Reviewing someone else's screenshot

Name what you see before prescribing: hierarchy, alignment, spacing,
contrast, state, and anything floating, duplicated, raw, or clipped.
Separate taste ("I would not choose this") from defects ("this
overlaps / is unreadable / contradicts itself"). Propose the smallest
change that fixes the defect inside the product's existing grammar,
and say how you would prove it: the screenshot, size, and state that
would show the fix.
