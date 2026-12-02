# Phase 65 — rally stops carrying another tool's brand

The user asked, repeatedly and in these words: *"i don't want to see anything
it's say opencode"*. This phase is that request taken seriously — but split
where it has to be split, because some of the occurrences are names rally sends
to somebody else's server and some are copy in rally's own product.

## What was done

**rally's own documentation and text say rally, or "upstream".**

- `README.md`: the introduction no longer names the tool rally is measured
  against; it says "the reference implementation it is measured against" and
  "tracks upstream 2.3.1". Zero occurrences remain.
- 21 further `.md` files (`AGENTS.md`, `context.md`, `docs/USAGE.md`,
  `docs/INSTALL.md`, `docs/COMPATIBILITY.md`, `docs/ENVIRONMENTS.md`,
  `docs/KEYMAP.md`, `docs/BUILDING.md`, `docs/STATE.md`, and every
  `crates/*/README.md`) say **upstream** for the tool rally is compatible with
  and **rally** for itself.
- `AGENTS.md` gains the rule that makes the split permanent:

  > Those surfaces are code, not copy. Apart from them, rally's own
  > documentation and user-facing text say **upstream** for the tool rally is
  > compatible with and **rally** for itself — never another tool's brand.

**The built-in skill is rally's own.**

- `assets/skill/opencode.md` → `assets/skill/rally.md` (345 lines), rewritten
  from this repository: `docs/USAGE.md`, `docs/INSTALL.md`, `docs/KEYMAP.md`,
  `docs/BUILDING.md`, `docs/COMPATIBILITY.md`, `context.md`. It no longer links
  to another product's documentation site. Before this change, asking rally
  about itself made the model read a foreign manual and answer about a
  different product.
- `crates/rally-core/src/skills.rs`: `RALLY_CONTENT` / `RALLY_DESCRIPTION`,
  registered as `("rally", "Rally", …, "skill://rally/SKILL.md")`.

**Environment variables are `RALLY_*`, with the old name kept as a fallback.**

- `crates/rally-util/src/variable.rs` gains `env_var(suffix)` and
  `env_flag(suffix)`: `RALLY_<suffix>` first, `OPENCODE_<suffix>` second, an
  empty value counting as unset. 41 direct reads converted, ~80 further
  `set_var` / `.env()` sites renamed.
- Deliberately still read/written under the old name where the value is handed
  to a child process rather than to rally: the askpass helper, `OPENCODE_TERMINAL`,
  `OPENCODE_SESSION_ID`, `OPENCODE_CLIENT`, the worktree command environment and
  the pty handoff.

**User-visible text throughout the product.**

| area | change |
|---|---|
| terminal title | `OpenCode` → `Rally`; prefix `OC \| ` → `Rally \| ` (`lib.rs`, `locale.rs`, `mini/`) |
| desktop notifications | `OpenCode` → `Rally` |
| first-run note | "OpenCode includes free models…" → "Rally includes free models…" |
| `/docs` | opened `https://opencode.ai/docs`; now opens rally's own documentation |
| default theme | `opencode` → `rally` (`assets/themes/v2/rally.json`) |
| Claude bridge prompt | "You are running in OpenCode…" → "…in Rally…" |
| artifact description | "this OpenCode server" → "this rally server" |
| web search | errors and provider name say Rally |
| ChatGPT sign-in | `AGENT_NAME` sent to OpenAI is `Rally` |
| provider plugins | `X-BILLING-INVOKE-ORIGIN` fallback is `Rally` |
| project icons | the Xcode catalog fixture path is `Rally/Assets/…` |

**The sign-in and OAuth callback pages.**

`crates/rally-ai/src/credentials/page.rs` and `crates/rally-mcp/src/oauth/page.rs`
carried another product's eight-glyph SVG wordmark and its name in every
sentence. Both now render a `Rally` wordmark (a styled `<span>`, since the old
mark was foreign lettering we have no licence to reuse) and say "Rally is now
connected to …", "Rally couldn't finish connecting to …", with the page title
`… · Rally`.

**rally reads only its own config.**

`crates/rally-config/src/discovery.rs`: `NAMES` and `LOAD_ORDER` are
`["rally.json", "rally.jsonc"]`; `policy.rs` reads
`["config.json", "rally.json", "rally.jsonc"]`. The `opencode.json` /
`opencode.jsonc` fallback is gone, per the data-ownership rule. Cherry-picked
from `b503e1d` on `feat/no-opencode-config` rather than re-implemented.

## What deliberately stays

`OPENCODE_API_KEY` (the credential name upstream's inference server expects),
`@opencode/ai/providers/*` (npm package ids), `https://opencode.ai/…`
(endpoints), `x-opencode-*` headers, `.opencode/` project-directory discovery,
and the provider ids `opencode` / `opencode-go` — including the display names
"OpenCode Zen", "OpenCode Go" and "OpenCode Console", which are the names of
services rally talks to and not rally's branding. Renaming any of these breaks
sign-in, model resolution or config discovery.

## Files changed

117 files against `main` (90 `.rs`, 25 `.md`, plus the theme asset rename).

## Tests

`cargo check -p rally-tui -p rally-ai -p rally-core -p rally-tools` — finished
clean.

Test runs: recorded by the merge that follows this entry.

## Two environment problems found on the way

Neither is a code bug; both came from the checkout being renamed from
`~/work/personal/rally` to `~/Work/personal/rally`:

1. The worktree's git link was broken (`git status` failed outright). Rebuilt
   `.git/worktrees/no-opencode/` and restored the index with
   `git read-tree HEAD`.
2. 19,942 files in `target/` still named the lowercase path, so every compile
   failed on "couldn't read …migration.sql" for files that were present. A
   symlink `~/work → ~/Work` repaired all of them without a 23 GB rebuild.
