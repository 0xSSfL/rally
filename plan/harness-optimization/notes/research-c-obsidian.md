# Research C — Obsidian knowledge systems and agent-in-vault interfaces

- **Track:** the D1 question in [open-decisions.md](../open-decisions.md) — how rally
  relates to an Obsidian vault, given rally's data-ownership rule.
- **Author:** research subagent.
- **Access date for every source below:** 2026-12-12. Code facts come from a
  shallow clone of each public repository taken that day (commit hashes
  below); web facts come from the page or API endpoint named beside them.
- **Licence statements are as read on 2026-12-12.** They are a factual
  reading of the licence files, not legal advice.

## Scope and method

Three projects are studied: **ICOR Obsidian**, **myPKA**, and **Claudian**.

- **Primary sources only.** The official landing page
  <https://myicor.com/obsidian>, the public GitHub repositories
  <https://github.com/myICOR/myPKA> and <https://github.com/YishenTu/claudian>,
  the GitHub REST API for release/issue metadata, and the Obsidian community
  plugin index
  (`raw.githubusercontent.com/obsidianmd/obsidian-releases/master/community-plugins.json`).
  No secondary blogs or third-party write-ups were used for any claim.
- **Source clones** (for file/line evidence):
  - Claudian: commit `fc623e4376f33154c29da44cb860c2ddc8820de0`, tag `2.3.57`,
    committed 2026-12-12.
  - myPKA: commit `03f28a9b7ce5f9bc2c6937d1c045c55e03b9b019`, `VERSION` 7.0.2,
    committed 2026-11-02.
- **Rule followed:** every claim is either (a) quoted or paraphrased from a
  named primary source with its URL, or (b) verified in the cloned code with a
  file path. Anything not established is written **UNKNOWN** with the reason.
  No code is copied; only file paths and identifiers are cited.
- **Attribution:** no performance number here is rally's. rally was not
  evaluated in this session.

### Why these three

D1 asks what an Obsidian-connected knowledge system is, how it validates its
schema, how it retrieves for an agent, and where its boundaries are. These
three answer the three sub-questions that matter for rally:

1. **ICOR Obsidian** — the *product surface* a commercial Obsidian knowledge
   system presents to a buyer (what an "Obsidian-first" knowledge app looks
   like in 2026, and how it talks to an AI). It is a closed-source product, so
   the point is the **shape**, not reuse.
2. **myPKA** — the *methodology and schema* made explicit in open Markdown and
   MIT-licensed Python: frontmatter types, a JSON concept schema, a resolver,
   validators. This is the closest open example of "agent rules + schema that
   a harness can be pointed at", and the most directly relevant to what a
   Rally-powered Obsidian interface would need to respect.
3. **Claudian** — the *interface precedent* for a coding agent embedded in an
   Obsidian vault, with a real multi-backend provider architecture. Its
   OpenCode adapter is the one place a harness other than the vendor CLIs is
   wired in over HTTP, and therefore the thing to compare against rally's own
   HTTP API.

All three are also relevant to the D1 alternatives: none of them is a *memory
backend* the way lettermemory/Codex memory are; they are **the vault as a
working directory for an agent**. That distinction is the one D1 turns on.

---

# Part 1 — ICOR Obsidian

## 1.1 What it is

ICOR Obsidian is the Obsidian product line of **myICOR / Paperless Movement
S.L.**, sold as a ready-made vault (folders, plugins, theme) built around the
company's "ICOR" methodology: **I**nput → **C**ontrol → **O**utput →
**R**efine.

- <https://myicor.com/obsidian> (fetched 2026-12-12) — the headline is "Your
  whole life and work in one Obsidian vault, set up the ICOR way." It ships:
  - "The ICOR folders, six core plugins and the INKLINE theme, set up to work
    together, free. Eight expansions when you want more. Plain Markdown that
    stays yours."
  - "Fourteen plugins and one structure that work together from the moment you
    open the vault, and your notes stay readable when you turn any of them
    off."
- The same page organises the plugins by ICOR stage:
  - **Input:** ICOR Journal, ICOR Scratchpad, ICOR Handwriting, ICOR PDF
    Annotation.
  - **Control:** ICOR Objects, ICOR Canvases, ICOR Outliner, ICOR SQLite Viewer.
  - **Output:** ICOR Planner, ICOR Focus.
  - **Refine:** ICOR Agents, ICOR Terminal, ICOR Connect, ICOR Interface +
    INKLINE.
- Version at fetch: **"ICOR Obsidian 3.0 · Beta"** (the page's own label).
- Pricing on the same page: the vault is **free with a myICOR account**; a
  monthly plan ($79/mo) adds the complete vault with eight expansions, the
  Obsidian mastery course, the ICOR Journey and the community; an "Inner
  Circle" one-off ($790, shown discounted to $590 at fetch) adds weekly
  coaching and "the full myICOR connector".
- Platform: "macOS, Windows, Linux, iPhone and iPad" (page). It states it is
  "made by myICOR and is not affiliated with or endorsed by Obsidian"
  (footer trademark notice).

> **Note on the "14 plugins":** the page's plugin cards name fourteen plugin
> names, but the free tier ships "six core plugins". Which six are free versus
> which are expansion-gated is stated only at a coarse level on the page. The
> exact split per plugin is **UNKNOWN** from the fetched page; the per-plugin
> descriptions are in the Obsidian community index (see 1.6).

## 1.2 Architecture — plugin vs external service

ICOR Obsidian is **an Obsidian plugin suite plus a vault scaffold**, not a
server. Each piece is a separate Obsidian community plugin in its own public
repository under `github.com/myicor/`, plus a theme. The Obsidian community
plugin index (`community-plugins.json`, fetched 2026-12-12) lists these
myICOR-plugin entries, each with a `repo`:

| Plugin name | Repo | Author in index |
|---|---|---|
| ICOR Agents | `myicor/icor-for-life-chat` | Paperless Movement S.L. |
| ICOR Planner | `myicor/icor-for-life-planner` | Paperless Movement S.L. |
| ICOR Focus | `myicor/icor-for-life-focus` | Paperless Movement S.L. |
| ICOR Connect | `myicor/icor-for-life-connect` | Paperless Movement S.L. |
| ICOR Interface | `myicor/icor-for-life-interface` | Paperless Movement S.L. |
| ICOR Journal | `myicor/icor-for-life-journal` | Paperless Movement S.L. |
| ICOR Objects | `myicor/icor-for-life-objects` | Paperless Movement S.L. |
| ICOR SQLite Viewer | `myicor/icor-for-life-sqlite-viewer` | Paperless Movement S.L. |
| ICOR Handwriting | `myicor/icor-for-life-ink` | Paperless Movement S.L. |
| ICOR Terminal | `myicor/icor-for-life-terminal` | Thomas Roedl |
| ICOR Outliner | `myicor/icor-for-life-outliner` | Thomas Roedl |
| ICOR Canvases | `myicor/icor-for-life-canvases` | Thomas Roedl |
| ICOR PDF Annotation | `myicor/icor-for-life-pdf-annotation` | Thomas Roedl |
| ICOR Scratchpad | `myicor/icor-for-life-scratchpad` | Thomas Roedl |

("This plugin has not been manually reviewed by Obsidian staff" is appended to
every entry in the index; that is the index's boilerplate for unreviewed
plugins, visible on all of the above.)

**Hosted service:** ICOR Connect is described in the index as "Bring your
myICOR membership into your vault: ICOR Journey and Growth Assignment
dashboards, knowledge-base search and reflections as notes you own." That
implies a **myICOR-hosted backend** (membership, knowledge base, courses);
the exact API is **UNKNOWN** from public sources (the plugin's source is
public but the server is not documented on the landing page). ICOR Planner is
described as syncing "Todoist, ClickUp, starred email and Google Calendar" with
"two-way sync behind explicit toggles" — i.e. it calls third-party APIs.

**Data schema:** "Plain Markdown that stays yours"; the vault uses an ICOR
folder structure and per-type templates (ICOR Objects: "create any type from
its template, link only to the right kind of note"). The concrete frontmatter
schema ICOR Obsidian enforces is **UNKNOWN** from public sources: unlike
myPKA it does not publish a schema file, and the closed-source plugin repos do
not contain one that I can read as a specification (they are shipped as built
plugin artifacts; see licence section for why reading their source is not a
reuse path).

## 1.3 How it talks to an AI agent

This is the relevant part for D1. From the landing page and the community
index:

- **ICOR Agents** ("Runs on your own Claude or ChatGPT account, knows the open
  note, files every conversation as a note and asks before it changes
  anything"). The community index's description: "Chat with AI in a panel in
  your vault, with bots that work from your vault's own rules, skills and
  schema, on Claude Code, Codex or your own API key."
  - So ICOR Agents is a **CLI-or-API chat panel**: it can drive **Claude Code**
    or **Codex** (harnesses) *or* use the user's own API key, using the
    **user's own account**. It is a Claude-Centric "chat inside the vault".
  - The "bots that work from your vault's own rules, skills and schema" line
    is the key: it treats the vault's rules/skills/schema as the bot's
    context — the same idea as myPKA's AGENTS.md + schema.
- **ICOR Terminal** ("Your own shell in a tab, starting in the vault: git,
  scripts, Claude Code, Codex, anything") — a plain shell in the vault
  directory, so any harness can be run there. The community index calls it
  "a one-command launcher for Claude Code in the vault folder".
- **ICOR Handwriting**: "Holista reads them when you ask" — an image/ink
  interpretation feature whose hosting and model are **UNKNOWN** from the
  page (the name "Holista" is not linked to a documented service on the
  fetched pages).
- **ICOR AI** (<https://myicor.com/icorai>, fetched 2026-12-12) is a *course*,
  not a product component: it teaches "standing instructions, memory, skills,
  connectors and routines" — its example framing is "context for your
  agents". It is not an implementation.

**Transport:** the landing page and the community index describe *behaviour*,
not a transport. The two named harnesses (Claude Code, Codex) are CLI tools,
so most likely the plugin spawns CLIs like Claudian does, but that is
**UNKNOWN** from public sources (the plugin source is public but of a licence
that forbids reuse; see 1.6). The "or your own API key" path is an HTTP call
to an AI provider; which providers and endpoint shapes are **UNKNOWN**.

## 1.4 Knowledge schema and validation

- The system's discipline is **ICOR stage folders + templates + link types**.
  The ICOR Objects plugin is described (community index) as "create any type
  from its template, **link only to the right kind of note**, and see what a
  note connects to." That is a **typed-linking constraint** enforced in the UI
  at link-creation time.
- The landing page calls the suite "a system, not a template", and states
  notes "stay readable when you turn any of them off" — i.e. **the schema is
  expressed in plugin behaviour, not in a machine-checkable schema file**.
- A JSON/JSON-Schema-like validator, a lint pass, or a published frontmatter
  spec for ICOR Obsidian proper: **UNKNOWN / not found**. (myPKA *does* publish
  one — see 2.3 — but that is the myPKA tool's contract, not ICOR Obsidian
  the plugin suite's.)
- **Templates** are per-note-type and used by ICOR Objects; their exact fields
  are inside the vault scaffold, not published as a schema document that this
  research could read without the closed-source vault.

## 1.5 Retrieval, token budgets, provenance, freshness, conflict handling

- **Retrieval:** the only retrieval-shaped feature named on the page is in
  **ICOR Connect** — "knowledge-base search" over the myICOR knowledge base
  (i.e. the *hosted* course/community content, per the community index), and
  reflections as notes. Whether the AI plugins *retrieve from the vault* by
  index, embeddings, or plain file reads is **UNKNOWN**; the page shows only
  "knows the open note" (ICOR Agents) and "your vault's own rules, skills and
  schema".
- **Token budgets:** none stated on any fetched page. **UNKNOWN**.
- **Provenance/freshness/consolidation:** none described. **UNKNOWN**.
- **Conflict handling:** the only related statement is ICOR Agents "asks
  before it changes anything" — a one-write approval gate, not a merge/conflict
  policy. ICOR Planner's third-party sync "changes your other tools only
  behind switches you turn on" (landing page) — an opt-in write boundary to
  external tools.
- **Dashboards/visualisation:** yes — ICOR Focus ("a map of where your
  attention went over 7, 14 or 30 days"), ICOR Planner ("your week on one
  board"), ICOR Connect ("your ICOR Journey on a dashboard"), ICOR SQLite
  Viewer ("browse, query and chart" local health/finance DBs, read-only).

## 1.6 Licence and what it means for reuse

- The **vault scaffold and the plugins are not open source**. The plugins are
  published on the Obsidian community list and their repositories are public
  (`github.com/myicor/icor-for-life-*`), but the repository licence is **not
  MIT and not a free licence**:
  - `https://raw.githubusercontent.com/myicor/icor-for-life-chat/main/LICENSE`
    (fetched 2026-12-12) is the **PolyForm Shield License 1.0.0**. Its
    "Noncompete" clause reads: *"Any purpose is a permitted purpose, except for
    providing any product that competes with the software or any product the
    licensor or any of its affiliates provides using the software."* Its
    "Competition" clause says goods/services compete even across different
    interfaces or technical platforms and even if free, and that the
    `Licensor Line of Business:` line exists specifically to prevent the
    "Discontinued Products" re-use.
  - The same PolyForm Shield terms (and `myicor/icor-for-life-*` with
    `license: NOASSERTION`) were confirmed for the sibling plugin repos via the
    GitHub REST API (`/repos/myicor/icor-for-life-{chat,planner,focus,connect}`,
    fetched 2026-12-12).
  - The GitHub API reports `license.spdx_id = "NOASSERTION"` (i.e. *not* an
    OSI licence GitHub recognises) for these repos.
- **What that means for rally:**
  - **Reading** the plugins' behaviour for inspiration is fine.
  - **Reusing** their code, or shipping a product that competes with "ICOR for
    Life and myICOR: personal knowledge management, productivity and life
    management software for Obsidian" (the stated Line of Business), is
    **prohibited by the Noncompete clause**. A Rally-powered Obsidian
    interface would plausibly fall inside that "competes" description if it is
    marketed as a practical substitute. **This is a licence that would prohibit
    reuse** — treat the ICOR plugin source as inaccessible for copying, and do
    not vendor or fork it.
  - The **vault content/theme** terms are separate and are **UNKNOWN** from the
    fetched pages; do not assume they are permissive.

## 1.7 Maturity

- Landing page labels the product **"3.0 · Beta"** (2026-12-12) and says
  "Beta means… things can change between versions."
- The plugin set is **actively maintained**: `api.github.com/repos/myicor/...`
  showed e.g. `icor-for-life-chat` last pushed 2026-12-11, `icor-for-life-planner`
  2026-12-11 (fetched 2026-12-12).
- Commercial product with paid tiers; no public release cadence or issue
  tracker for the plugins was examined here. **UNKNOWN** whether the plugin
  repos take issues.

---

# Part 2 — myPKA

## 2.1 What it is

myPKA ("My Personal Knowledge Assistance") is a **folder of plain Markdown
that defines an "AI team" and the procedures it runs**, plus a set of
stdlib-only Python scripts that check it. It is published by `myICOR` /
Paperless Movement S.L. and is the open methodology counterpart to ICOR
Obsidian (the README calls it "an experiment from Tom's Tool Lab").

- <https://github.com/myICOR/myPKA> (README, fetched 2026-12-12): "Your life
  and work in one folder of plain markdown, organised by ICOR, with an AI team
  that works in it with you. Open it in Claude Code, Codex, Gemini CLI or
  Cursor, or in Obsidian, or just a text editor."
- **Version at fetch:** `VERSION` = **7.0.2**; latest release **v7.0.2**
  (published 2026-11-02, GitHub API `releases`, fetched 2026-12-12).
- **Shape:** it is **not a plugin**. It is:
  - a root folder with `AGENTS.md` as "the one entry file, for every host",
  - `06 AI Team/` (agents, SOPs, workstreams, skills, scripts, session logs),
  - `.mypka/` (the machine layer: schema JSON, manifest, changelog, state),
  - generated per-host shims (`.claude/`, `.codex/`, `.gemini/`), and
  - `.mcp.json` wiring an MCP server (`{"myicor": {"type":"http",
    "url":"https://app.myicor.com/api/mcp"}}`).
- **Counts at this clone:** 160 Markdown files, ~1,782 lines of Markdown, 29
  Python scripts under `06 AI Team/AI Team Knowledge/Scripts/`.

### 2.1a The "AI team" model

The README describes an orchestrator named **Larry** plus 14 specialists
(Penn, Nolan, Pax, Mack, Silas, Iris, Charta, Flint, Ada, Mason, Vex, Felix,
Vera, Pixel), each with a role. The contracts live at
`06 AI Team/Agents/<Name>/`:
- `AGENT.md` — the role contract (frontmatter: `type: agent`, `myicor_id`,
  `name`, `role`, `routing_description`).
- `<Name>.md` — the bio.
- `SOUL.md` — voice/personality (e.g. `Agents/Larry/SOUL.md`, read first every
  session).

The root contract `AGENTS.md` states the model: "In a root session (not an
explicitly dispatched specialist session), **you are Larry, the orchestrator** …
You NEVER switch hats … When work belongs to a specialist … you LAUNCH them
through the available subagent mechanism."

**Host discovery** (AGENTS.md "Host notes"):
- Claude Code (2.1.277+) reads `AGENTS.md` directly (no `CLAUDE.md` shipped).
- Codex reads it natively; subagents from `.codex/agents/<slug>.toml`.
- Gemini CLI loads it through `.gemini/settings.json`, trusted folder only.
- Cursor reads it natively and reuses `.claude/agents/` and Claude's hooks.
- Anything else: paste `ADAPTER-PROMPT.md` as the first message.

## 2.2 Architecture — how it talks to an AI agent

myPKA is **host-agnostic instructions + generated shims**, not a runtime. The
CLI/harness is the host (Claude Code, Codex, …). What myPKA contributes:

1. **A single entry contract** (`AGENTS.md`) that every host reads.
2. **Generated shims**: `06 AI Team/AI Team Knowledge/Scripts/scaffold-init.py`
   builds skills, agent shims, hook configs and host settings

   ("The harness layer is generated, not written by hand. Skills, agent shims,
   hook configs and host settings (`.gemini/settings.json`,
   `.codex/config.toml`) are built from the vault's own frontmatter by
   `scaffold-init.py`. A skill is a pointer: it names its SOP and carries no
   procedure text." — AGENTS.md)
3. **Hooks / guards**: `Scripts/hooks-rules.json` is the host-neutral table of
   guard rules; `Scripts/write-guard.py` is a PreToolUse guard that refuses
   writes to protected paths (the daily scratchpad, root entry contracts, agent
   contracts, the guard wiring itself). The guard reads the host's hook JSON on
   stdin and exits 2 to block ("exit 0 nothing to say… exit 2 BLOCKED").
4. **A session-start ritual**: `Scripts/session-start.py` runs the
   deterministic half (onboarding check, quality check, expansion list, life
   snapshot) and prints results as context. It also writes
   `.mypka/state/session.json` so a checkpoint is bound to *this* session.
5. **MCP**: `.mcp.json` points at `https://app.myicor.com/api/mcp` (the hosted
   myICOR MCP server). GL-1013 says MCP `mcp`/`rest` *source kinds* are
   "reserved for a later 6.x release" — i.e. retrieving content via MCP is a
   designed-but-not-yet-shipped mode.

**This is the important structural fact for D1:** myPKA does **not** talk to
the AI over an HTTP API of its own. It is a **file-based contract** the host
agent reads, with scripts the agent invokes through the host's shell/file
tools. The "protocol" is Markdown + frontmatter + JSON schema, not HTTP.

## 2.3 Knowledge schema and validation

This is myPKA's strongest and most reusable idea.

- **One schema file:** `.mypka/icor-concepts-1.json`, `id:
  "icor-concepts/1"`, `schema_version: "1.0.0"`. Per GL-1014 ("the one contract
  between myPKA and a source"), it holds:
  - `rooms` (8),
  - `concepts` (19 content concepts — each with `default_path`, `slots`,
    `max_write_scope` ∈ {none, frontmatter, full}, and the types it holds),
  - `team_concepts` (16 team concepts: agents, sops, tasks, session logs…),
  - `tools` (source scripts callable through `resolve_tool(name)`),
  - `types` (29 — each field with `required`, `kind`, enum `values`, relation
    `target`, and `only_when`),
  - `links` (wikilink value shape and link rules),
  - `versioning` (what may change inside major 1; additive-only within a
    major; renames/removals/new-required → `icor-concepts/2`).

  (Counts are from parsing `.mypka/icor-concepts-1.json` at commit
  `03f28a9`.)
- **Types are documented twice on purpose**: content types in
  `Guidelines/GL-1002-frontmatter-conventions.md`, team types in
  `Guidelines/GL-1015-team-frontmatter-conventions.md`; the JSON is built from
  those. A new field "goes into its guideline first, then into the schema, then
  into use (hard rule: no invented frontmatter)" (GL-1014 rules).
- **Example validators (all deterministic):**
  - `Scripts/check-icor-concepts.py` — read-only; proves the schema covers the
    spec: every room/type/required field in the guidelines is in the JSON and
    vice versa; internal integrity (every type→known concept→known room, every
    `default_path` exists under the source root, every relation target is a
    known type); manifest compatibility; `--self-test` is a negative control
    (planted defects must fail).
  - `Scripts/validate-team.py` — checks the team tree: folders exist (via the
    resolver), session logs in `YYYY/MM/`, every agent folder has `AGENT.md`
    and a bio and a unique `myicor_id` (via `mint-agent-ids.py --check`), and
    the root entry contract is canonical.
  - `Scripts/check-hire.py`, `check-disjoint.py`, `check-room-literals.py`,
    `skill-doctor.py`, `check-version-bump.py`, `check-release-blockers.py`.
  - `Scripts/run-red-tests.py` — a test runner across the scripts (with
    `test-expansion-pack.py`, `tests/`).
- **Key design rule — "code vs instructions" (`GL-1005`):** "Code for anything
  a machine could tell you got wrong. Instructions only for what a machine
  could not." Deterministic steps run through scripts; judgement steps are the
  model's.
- **Agents have a stable identity:** `myicor_id` (UUID v4, lowercase,
  immutable) on every `type: agent`; minted once at hire. Templates seed new
  notes (`new-task.py`, `new-session-log.py`, `new-progress-report.py`,
  `new-agent.py`).

## 2.4 Retrieval mechanism and token budgets

- **No RAG, no embeddings, no vector store.** A repo-wide search for
  `embedding|vector|fts5|semantic search|token budget|context budget` across
  the guidelines, SOPs and `AGENTS.md` returns nothing on those mechanisms.
- **Retrieval is by index + resolver**, not similarity:
  - `Scripts/resolve.py` is "the only code that turns a concept into a place
    and the only code that finds the myPKA root." Usage:
    `resolve.py <concept>[/<slot>] [--need …] [--write …] [--task ID]`. It
    reads `.mypka/sources.yaml`, the two manifests, the schema and `stat`s the
    homes; it **never writes, moves, opens a network connection or starts a
    subprocess**, and is stdlib-only (its own strict YAML subset, no PyYAML).
  - `SOPs/INDEX.md` is a human-readable routing table (SOP → owner → "runs
    when" phrase), and each SOP/workstream carries `skill_triggers` (user
    phrases) so a skill can be selected by phrase.
  - Skills are *pointers* to SOPs (`Skills/README.md` + one folder per skill
    with `SKILL.md`), so the procedure body is not duplicated.
- **Token/context budgets:** none stated. The only sizing control was a note
  that `.codex/config.toml` "raises the size budget so this file is not cut
  off" (AGENTS.md Host notes) — i.e. it depends on the host's AGENTS.md
  truncation, not on a myPKA budget. **UNKNOWN** whether myPKA measures or caps
  context.

## 2.5 Provenance, freshness, consolidation, conflict handling

- **Provenance:** strong identity discipline (`myicor_id` immutable per
  agent; ISO datetimes; session logs in `YYYY/MM/`; `.mypka/manifest.json`
  stores content hashes and the source commit it was built from — e.g.
  `legacy_source: {repo: myICOR/icor-for-life-scaffold, tag: 1.34.1,
  commit: f7dd5f0…}` and `source_commit`).
- **Freshness:** `new-progress-report.py --touch` stamps `updated` on append
  ("A stale stamp is a lie about the work"); session-start compares what myPKA
  requires with what the content source implements and reports
  `COMPATIBLE / DEGRADED / …`.
- **Consolidation / dedupe:** `SOP-1014 "check and repair what was filed by
  hand"` is the maintenance procedure; it surfaces near-duplicate entities as
  questions to the user (e.g. an `n_entities` prompt asking whether A and B
  "look like one thing. Which…"). This is a *human-in-the-loop* consolidation,
  not an automatic merge.
- **Conflict handling:** there is **no automatic merge**. The updater
  (`mypka-update.py`) "never deletes a file, and never overwrites a file you
  edited: our new version lands beside yours as `<file>.update`". That is a
  **write-conflict policy at the file level** (keep both, let the human
  decide), not a semantic three-way merge. Journal entries carry
  `status: durable/superseded` — a superseded-marker pattern.
- **Dashboards/visualisation:** SOPs and guidelines embed **Mermaid** diagrams
  (e.g. GL-1014's flowchart); the `life-snapshot` answers "the six life
  questions" (SOP-1017). Visual dashboards live in the **ICOR Obsidian**
  plugins (Planner/Focus/Connect), not in myPKA itself.

## 2.6 Licence and what it means for reuse

- **MIT from 7.0.0**, per `LICENSE` (`Copyright (c) 2026 Thomas Roedl (Tom),
  Paperless Movement, S.L.`) and `LICENSE-MAP.md` (fetched and cloned
  2026-12-12). GitHub API reports `license.spdx_id = "MIT"`.
- `LICENSE-MAP.md` is explicit and useful:
  - "Everything in this folder … the rooms, templates, guidelines and prose …
    `AGENTS.md` … agent contracts, SOPs, Workstreams, skills, READMEs, **the
    code and configuration** (`06 AI Team/AI Team Knowledge/Scripts/`,
    `.mypka/`, `.claude/`, `.codex/`, `.gemini/`, `.mcp.json`), the ICOR for
    Life plugins, and the packs" → **MIT**.
  - **Excluded (own terms):** the **INKLINE theme**, libraries some plugins
    bundle, the **Anthropic SDK** inside the AI Chat plugin
    (`THIRD-PARTY-NOTICES*.md`).
  - **Trademarks not licensed** (`TRADEMARK.md`): PAPERLESS MOVEMENT ®, ICOR ®,
    myICOR ™, myPKA ™. "No license in this repository grants trademark
    rights."
  - **Version-history caveat:** "Copies before 7.0.0 keep the license they came
    with": myPKA 6.x prose was **CC BY-SA 4.0** (code MIT); v5.3.0–5.5.2 CC
    BY-SA 4.0; before v5.3.0 **CC BY-NC-SA 4.0** (non-commercial); ICOR for
    Life ≤2.1.0 content under a **Source-Available** licence. **This matters:**
    copying myPKA *before* 7.0.0 pulls in share-alike/non-commercial terms;
    only 7.0.0+ is clean MIT across the prose.
- **Contribution policy:** `CONTRIBUTING.md` — "This repository does not take
  pull requests." So it is MIT for *use*, but not open to external
  contributions; a fork would diverge rather than upstream.
- **What that means for rally:** the **schema, resolver, validator patterns
  and the AGENTS.md contract structure are MIT and reusable** (keep the
  copyright/licence notice; do not use the myPKA name as a product name). The
  **theme, bundled libraries and Anthropic SDK are not**; and the pre-7.0.0
  history is not MIT for prose. Do not copy the ICOR *brand*.

## 2.7 Maturity

- GitHub API (2026-12-12): **323 stars, 88 forks, 47 open issues**, created
  2026-05-05, last push 2026-11-02, `archived: false`.
- **Releases:** 7 listed — 5.5.2 (2026-08-26), 6.0.1–6.0.3 (Sep 2026), 7.0.1
  (2026-10-05), 7.0.2 (2026-11-02). The repo had 27 commits at this clone
  (GitHub commits API `last` page = 27) while `main` shows a longer history, so
  treat commit volume as modest; open issues are mostly **bugs in the Python scripts**
  (Windows symlink privilege, `run-red-tests.py` portability, scaffold-init
  gaps), which matches its README framing: "an experiment … no support
  schedule, no promise of fixes and no release cycle."
- **Assessment:** young (≈7 months), single-org, rapid schema churn (v5→v6→v7
  renamed and merged products), but with **unusually rigorous in-repo
  validation** for its age (a schema with a coverage proof and a negative
  control). Treat it as a **reference design**, not a dependency.

---

# Part 3 — Claudian

## 3.1 What it is

Claudian is an **Obsidian community plugin** (desktop only) that embeds coding
agents — Claude Code, Codex and others — **inside an Obsidian vault**, making
the vault the agent's working directory.

- README (<https://github.com/YishenTu/claudian>, fetched 2026-12-12): "An
  Obsidian plugin that embeds AI coding agents (Claude Code, Codex, Grok Build,
  Antigravity CLI, OpenCode, Pi, DeepSeek Harness, and more to come) in your
  vault. Your vault becomes the agent's working directory — file read/write,
  search, bash, and multi-step workflows all work out of the box."
- `manifest.json` at commit `fc623e4` (tag `2.3.57`): `id: realclaudian`,
  `minAppVersion: 1.13.0`, `isDesktopOnly: true`. Obsidian community index
  confirms `realclaudian` (author Yishen Tu) is listed.
- Obsidian v1.13.0+, **desktop only** (macOS, Linux, Windows).

## 3.2 Architecture — plugin vs external service

It is **a plugin that spawns or connects to local agent runtimes**; it is not
a hosted service. The README's own architecture section lists a
`ProviderRegistry` under `src/core/providers/` and a directory per backend
under `src/providers/`:

- `claude/` — "Claude Agent SDK adaptor, native history, plugins"
- `codex/` — "Codex shared app-server adaptor, JSON-RPC, JSONL history"
- `deepseek/` — "DeepSeek Harness native Remote adaptor"
- `grok/` — "Grok Build ACP adaptor"
- `antigravity/` — "Antigravity CLI ACP adaptor"
- `opencode/` — "OpenCode HTTP adaptor, shared server"
- `pi/` — "Pi RPC adaptor"
- `acp/` — "Agent Client Protocol shared mechanics"

**Source size at this commit** (line counts of `*.ts` per provider directory):

| Dir | Files | Lines |
|---|---|---|
| `providers/claude` | 77 | 12,087 |
| `providers/codex` | 76 | 16,623 |
| `providers/grok` | 53 | 9,045 |
| `providers/opencode` | 60 | 8,000 |
| `providers/pi` | 44 | 8,742 |
| `providers/antigravity` | 37 | 4,733 |
| `providers/deepseek` | 38 | 5,493 |
| `providers/acp` (shared) | 16 | 2,202 |

Total `src/` ≈ 149,811 lines of TypeScript; 747 test files under `tests/`.
`package.json` dependencies include **`@anthropic-ai/claude-agent-sdk`
`0.3.322`**, `@modelcontextprotocol/sdk ^1.32.1`, `ws 8.23.1`, `cross-spawn`,
`jsonc-parser`, `yaml`. Node engine `>=24 <25`.

There is also a **loopback HTTP server inside the plugin**
(`src/core/session-tools/LoopbackSessionToolServer.ts`) bound to `127.0.0.1`
only, used so OpenCode/DeepSeek/Grok sessions can call Claudian's *session
tools* (the README's "a 127.0.0.1-only listener that OpenCode, DeepSeek and Grok
sessions use for Claudian's session tools").

## 3.3 The provider / adapter model (what a "harness adapter" has to implement)

Claudian's provider contract is a **`ProviderModule`** registered in the shared
registry (`src/core/providers/types.ts`, `ProviderRegistry.ts`,
`registerProviderModules.ts`). An example registration
(`src/providers/opencode/registration.ts`) declares:

- `id`, `displayName`, `blankTabOrder`,
- `capabilities` (e.g. `supportsNativeHistory`, `startsSharedRuntimeOnTabPresence`,
  `supportsEphemeralSessions`, `rewindModes: ['conversation','code-and-conversation']`,
  `supportsFork`, `supportsEphemeralFork`, `supportsProviderCommands`,
  `supportsImageAttachments`, `supportsTurnSteer`, `reasoningControl: 'effort'`),
- `modelPolicy`, `chatUIConfig`, `taskResultInterpreter`, `subagentAdapter`,
- `createExecutionBackend(plugin)`, `historyService`, `settingsStorage`,
  `settingsReconciler`, `isEnabled` / `setEnabled`, `workspace`,
  `resolveExecutionWorkingDirectory`, `environmentKeyPatterns`.

So a new backend must supply: an **execution backend** (a session kernel that
emits Claude's normalised event stream: text deltas, reasoning deltas, tool
calls/results, usage, compaction, permission requests), a **history service**
(native transcript), a **model catalog**, **settings persistence**, a
**capability declaration**, and a **subagent adapter**. Each backend's own
`AGENTS.md` carries its invariants (e.g.
`src/providers/opencode/AGENTS.md` requires "Verify changes to the undocumented
plugin tool bridge against a real installed `opencode serve` with an isolated
database and fake LLM; mocks cannot establish native registration or caller
identity", and "Only OpenCode v2 runs; any other installed major is
rejected").

## 3.4 Transport per adapter (verified from source)

| Adapter | Transport | Evidence (file) |
|---|---|---|
| **claude** | **Anthropic Claude Agent SDK** (in-process, which itself drives Claude Code) | `@anthropic-ai/claude-agent-sdk` in `package.json`; 22 references under `src/providers/claude/` |
| **codex** | Codex **app-server over JSON-RPC on stdio** (spawned child) | README "Codex shared app-server adaptor, JSON-RPC"; `Stdio`/`JSON-RPC` refs under `src/providers/codex/` |
| **grok** | **ACP (Agent Client Protocol) over stdio JSON-RPC** | 171 `ACP` / 21 `acp` refs, `Spawn(`, `src/providers/acp/*` |
| **antigravity** | **ACP over stdio** | 171 `ACP` refs, `src/providers/acp/*` |
| **deepseek** | **DeepSeek Harness "Remote" client**, loopback HTTP to the plugin's session tools | `src/providers/deepseek/remote/DeepSeekRemoteClient.ts` (validates `127.0.0.1`/`::1` URLs); `Stdio`, `spawn(` |
| **pi** | **Pi RPC over stdio** | `Stdio` refs, README "Pi RPC adaptor" |
| **opencode** | **HTTP client to a spawned `opencode serve`** (JSON + SSE) | `src/providers/opencode/http/OpencodeHTTPClient.ts` |

**ACP** is the shared generic layer: `src/providers/acp/` implements
`initialize`, `session/new`, `session/prompt`, `session/load|resume|fork`,
`cancel`, `requestPermission`, tool-stream normalisation, etc., over a
`JSONRPCTransport` on stdio. Grok and Antigravity are instances of it.

## 3.5 Question: does any adapter speak an HTTP API that is OpenAI- or
upstream-compatible (like rally's own `/api/...`)?

**Answer: yes — the `opencode` adapter, and it speaks the *v2* `/api/...` HTTP
JSON+SSE API, not the OpenAI Chat Completions API.** I searched the whole
`src/providers/opencode/` and `src/core/providers/` tree for
`openai-compatible | /v1/chat/completions | /v1/responses | baseURL` and found
**no match**: the OpenCode adapter is *not* an OpenAI-compatible client. It is a
client of **OpenCode's own native API**, which is the same family as the API
rally exposes.

**How the OpenCode adapter starts the server** (verbatim shapes from
`src/providers/opencode/http/OpencodeHTTPClient.ts`):

- It constructs `OpencodeHTTPClient(cliPath, cwd, env)` and launches:
  `command: cliPath, args: ['serve', '--stdio', '--hostname', '127.0.0.1', '--port', '0']`.
- It sets `OPENCODE_PASSWORD` in the child env to a fresh
  `randomBytes(32).toString('base64url')`, and sends
  `Authorization: Basic base64("opencode:" + password)` on **every** request.
- Readiness: it reads the child's stdout for **one line of JSON with a `url`
  field**, and requires the parsed URL to be `http:` and `hostname === '127.0.0.1'`
  with no user/pass (10 s timeout; 3 s stdin-close grace).
- Every request appends `?location[directory]=<cwd>` and refuses any route whose
  origin differs from the endpoint ("Callers provide paths, never credentials
  or arbitrary endpoints").
- Events: `GET /api/event` streamed as **SSE**; it waits for the
  `server.connected` event before declaring success (10 s timeout).
- Responses are JSON; when a body is returned it expects the OpenCode v2
  **envelope `{ data: … }`**, e.g. `/api/model` → `{data: [...]}`,
  `/api/session/{id}/message` → `{data: [...], cursor?: {next}}`.

**Endpoints the OpenCode adapter uses** (from a path scan of
`src/providers/opencode/`):

```
GET    /api/event                                  (SSE)
GET    /api/info
GET    /api/model                                  → {data:[{enabled,id,providerID,name,variants:[{id}],limit:{context}}]}
GET    /api/provider                               → {data:[{id,name}]}
GET    /api/agent
GET    /api/command
GET    /api/skill
GET    /api/form
GET    /api/integration
POST   /api/session                                (create; body {location:{directory}, agent})
GET    /api/session/{id}
GET    /api/session/{id}/message?limit&order|cursor
POST   /api/session/{id}/agent                     (switch agent)
POST   /api/session/{id}/model                     (switch model)
POST   /api/session/{id}/prompt  {id,text,files?,skills?,delivery}
POST   /api/session/{id}/command {name,text}
POST   /api/session/{id}/compact {id}
POST   /api/session/{id}/interrupt?resume=false
DELETE /api/session/{id}/inbox/{inboxID}           (recall a steer)
POST   /api/experimental/session/{id}/wait
GET    /api/experimental/job?descendants=true
GET    /api/shell/{shellId}/output?cursor&limit
DELETE /api/session/global/form/{id}
POST   <interaction route>/reply                   (permission/form answer)
```

and the session kernel listens to event types such as
`session.execution.started|succeeded|failed|interrupted`,
`session.inbox.enqueued|delivered|cancelled`,
`session.step.started|ended`, `session.text.delta|ended`,
`session.reasoning.delta|ended`, `session.tool.input.started|called|progress|success|failed`,
`session.retry.scheduled`, `session.compaction.ended|failed`,
`permission.asked`, `form.created`, `model.updated`, `provider.updated`,
`command.updated`, `skill.updated`.

### 3.5a Is that the same API rally exposes? (checked claim by claim)

rally already exposes a **v2 `/api/...` surface with the same envelope and
route naming** — this is not an accident: `crates/rally-server/src/serve.rs`
opens with "`opencode serve` (`handlers/serve.ts`, `server-process.ts`)",
`crates/rally-util/src/version.rs` sets `CLI_NAME = "opencode"`, and rally's
generated op table (`crates/rally-server/src/generated.rs`) contains the same
route family. I checked each of the endpoint families above against rally's
table (route, method, envelope):

| Claudian needs | rally has it? | rally op / envelope (from `generated.rs`) |
|---|---|---|
| `GET /api/event` (SSE) | **Yes** | `event.*` (SSE) |
| `GET /api/info` | **Yes** | `server.info`, `Envelope::Bare` |
| `GET /api/model` | **Yes** | `model.list`, `Envelope::Location` |
| `GET /api/provider` | **Yes** | `provider.list`, `Envelope::Location` |
| `GET /api/agent` | **Yes** | `agent.list`, `Envelope::Location` |
| `GET /api/command` | **Yes** | `command.list`, `Envelope::Location` |
| `GET /api/skill` | **Yes** | `skill.list`, `Envelope::Location` |
| `GET /api/form` | **Yes** | `form.list`, `Envelope::Location` |
| `GET /api/integration` | **Yes** | `integration*` |
| `POST /api/session` | **Yes** | `session.create`, `Envelope::Data` |
| `GET /api/session/{id}` | **Yes** | `session.get`, `Envelope::Data` |
| `GET /api/session/{id}/message` | **Yes** | `session.message*`, `Envelope::Data` |
| `POST /api/session/{id}/prompt` | **Yes** | `session.prompt`, `Envelope::Data` |
| `POST /api/session/{id}/command` | **Yes** | `session.command`, `Envelope::NoContent` |
| `POST /api/session/{id}/model` | **Yes** | `session.switchModel`, `Envelope::NoContent` |
| `POST /api/session/{id}/agent` | **Yes** | `session.switchAgent`, `Envelope::NoContent` |
| `POST /api/session/{id}/compact` | **Yes** | `session.compact`, `Envelope::Data` |
| `POST /api/session/{id}/interrupt` | **Yes** | `session.interrupt`, `Envelope::Bare` |
| `DELETE /api/session/{id}/inbox/{id}` | **Yes** | `session.inbox.cancel`, `Envelope::NoContent` |
| `POST /api/experimental/session/{id}/wait` | **Yes** | `session.wait` (`/api/experimental/session/{sessionID}/wait`) |
| `GET /api/experimental/job` | **Yes** | `/api/experimental/job` |
| `GET /api/shell/{id}/output` | **Yes** | `/api/shell/...` |
| `POST /api/session/{id}/fork` | **Yes** | `session.fork` (Claudian supports fork) |
| `POST /api/session/{id}/revert/*` | **Yes** | `session.revert.stage|clear|commit` (rewind) |

**Envelope match.** rally's `Envelope::Location` is defined in
`crates/rally-server/src/generated.rs` as `{location:{directory}, data}` —
which is exactly the `{ data: [...] }` shape Claudian parses (it reads
`.data`, ignores `.location`). `Envelope::Data` is `{data}`. So the
**list reads Claudian performs (`/api/model`, `/api/provider`, `/api/agent`,
`/api/command`, `/api/skill`, `/api/form`) will find `.data`**. These ops are
`Scope::L`, "Request location (`location[directory]` / `x-opencode-directory` /
cwd); must exist" — and Claudian always sends `?location[directory]=<cwd>`,
which rally parses (`crates/rally-server/src/location.rs`: it recognises
exactly the key `location[directory]`). This is a match.

**Model shape match.** Claudian reads each `/api/model` item as
`{enabled, id, providerID, name, variants:[{id}], limit:{context}}`
(`OpencodeNativeModelCatalog.ts`). rally's `ModelInfo`
(`generated.rs:4632`) has `id`, `providerID`, `name`, `enabled`, `variants:
Vec<ModelVariant>` where `ModelVariant` has `id`, and `limit: ModelInfoLimit`
with `context` — a field-for-field match on the fields Claudian consumes.

**Auth match.** rally's `crates/rally-server/src/auth.rs` fixes
`pub const USERNAME: &str = "opencode"` and accepts `Authorization: Basic`
(auth required iff password set); `crates/rally/src/connection.rs` already
honours **`OPENCODE_PASSWORD`** as a source of the password. Claudian sends
`Basic base64("opencode:"+OPENCODE_PASSWORD)` to a child it launched with
`OPENCODE_PASSWORD` in its env. This closes.

**Version gate match.** Claudian's `OpencodeVersion.ts` accepts only a
`--version` whose **major is 2** (v1 is rejected with "OpenCode v1 is no longer
supported"). rally's Cargo workspace version is **`2.3.1`** and
`crates/rally-util/src/version.rs` reports `VERSION` (Cargo version unless
overridden by `OPENCODE_VERSION`), and `CLI_NAME = "opencode"`. A rally binary
reports a `2.x` version line, so it passes the gate. (Whether the exact
`--version` **output format** is parsed the way Claudian expects is
**UNVERIFIED** end-to-end here: `parseOpencodeNativeVersion` takes a regex
`^(\d+)\.`; rally's `version` printer in `crates/rally/src/cli/help.rs` produces
a string containing the version. A live `--version` capture was not run in this
session, so treat "the gate passes" as *very likely but not executed*.)

### 3.5b Gaps and unknowns (things that would break or need work)

These are the honest risks; **none disproves the match, but they are not
verified by execution**:

1. **Database ownership.** Claudian's OpenCode adapter resolves
   `opencode.db` from `XDG_DATA_HOME/opencode` (default
   `~/.local/share/opencode/opencode.db`) via `OpencodePaths.ts`, and uses it
   for **launch artifacts, saved-credential retention and history recovery**.
   rally owns `rally.db` in `~/.local/share/rally`. It also sets
   `OPENCODE_DB` as an override. **A rally adapter would need `OPENCODE_DB` to
   point at rally's own DB (or rally to accept that variable); otherwise
   Claudian would expect an `opencode.db` that rally never creates.** This is a
   data-ownership question under AGENTS.md: pointing Claudian's OpenCode adapter
   at rally's own store is read-only access to *rally's* data by an external
   client, which is allowed in the direction rally → client; it does **not**
   make rally read another tool's store. But it must be **rally's** DB, never
   `opencode.db`. **UNKNOWN** whether Claudian tolerates a missing native DB
   when history is served over HTTP (it has a "binding without a recorded
   database" path, but it also has strict refusal states).
2. **`serve --stdio` exact semantics.** Claudian launches
   `serve --stdio --hostname 127.0.0.1 --port 0` and expects exactly one JSON
   line `{"url": "..."}` then stdin-EOF shutdown. rally has all three flags
   (`crates/rally/src/cli/spec.rs`: `stdio`, `hostname`, `port`) and prints
   `serde_json::json!({ "url": url })` in `serve.rs:272`, but the **exact
   ordering of output and whether a `--hostname/--port` combination with
   `--port 0` yields the readiness line before any other stdout is
   UNVERIFIED** here. (The code path prints readiness when `mode == Stdio`;
   `--port 0` is accepted because `port` is an optional int.)
3. **Event payload field names.** Claudian's session kernel reads specific
   fields (`data.tokens`, `data.error`, `data.inboxID`, `data.sessionID`,
   message ids, etc.). rally's SSE `event` type names are the same family, but
   **per-field payload equality was not verified** — only the event-type names
   and the endpoint family were. A new adapter would be validated against a
   live `rally serve --stdio` with a fake provider (Claudian's own AGENTS.md
   mandates exactly that kind of test).
4. **`/api/experimental/job` semantics.** Claudian "reads OpenCode's
   experimental job list (`descendants=true`)" and drops rows started before the
   current server process. Whether rally's `/api/experimental/job` supports
   `descendants=true` is **UNKNOWN**.
5. **The "session tools plugin" bridge.** Claudian installs a module plugin
   into OpenCode's private managed storage and calls back into its loopback
   session-tool server, and its AGENTS.md calls this bridge "undocumented".
   rally does not have that plugin contract (it is OpenCode-plugin-specific).
   A rally adapter would need either a rally-native equivalent or that feature
   disabled.
6. **Model catalog / config layering.** Claudian writes an inline
   `OPENCODE_CONFIG_CONTENT` with managed agent definitions and a plugin
   reference (`prepareOpencodeLaunchArtifacts`). "Managed launch artifacts may
   layer over user configuration, never replace it" (Claudian's
   `opencode/AGENTS.md`). Whether rally's config-merge semantics match that
   expectation is **UNKNOWN**.

## 3.6 What a *new* adapter would need (for a Rally-powered interface)

Claudian's `CONTRIBUTING.md` has a hard policy: **"Pull requests that add a new
provider are not accepted"** (reasons given: sole maintainer, feature-set
parity, some CLIs lack required capabilities). So a **native new-backend PR is
not the route**. That leaves three realistic routes:

**Route A — reuse the OpenCode adapter, pointed at rally (no Claudian change).**
- Because the OpenCode HTTP adapter already speaks the `/api/...` v2 family
  with Basic auth and the `{data}` envelope, and rally exposes the same family,
  the smallest path is: configure Claudian's OpenCode provider with a **CLI
  path that resolves to a `rally` binary** (`cliPathsByHost` in
  `OpencodeSettings.ts`), set `OPENCODE_DB` to rally's DB or a safe path, and
  make `rally --version` report a `2.x` and `rally serve --stdio` emit the
  readiness line.
- **What this needs from rally (not from Claudian):** (i) a `rally` binary
  that satisfies `--version` major 2 and the readiness JSON; (ii) the full
  endpoint set in §3.5a; (iii) event payload fields matching; (iv)
  `OPENCODE_DB`/data-dir handling that keeps the store at **rally's** DB.
- **What it does NOT require:** copying any Claudian or ICOR code. It is
  configuration + rally-side API conformance.
- **Risk:** this depends on Claudian's internal expectations (DB path,
  experimental jobs, plugin bridge) that are not all covered by rally's API.
  It is a **compatibility shim**, not a supported integration.

**Route B — a separate bridge program that Claudian (or any ACP client) can
spawn.**
- Claudian's **ACP** adapter (`src/providers/acp/`) is the generic text-protocol
  path (stdio JSON-RPC, `session/new`, `session/prompt`, etc.). A small
  **ACP-to-rally bridge** (a process that implements ACP over stdio and
  translates to rally's HTTP API) would plug into Claudian's ACP layer if it
  accepted an arbitrary ACP command — **UNKNOWN** whether Claudian lets a user
  point its ACP provider at an arbitrary binary; the ACP providers are Grok and
  Antigravity, not a generic "custom ACP" provider in the settings I read. So
  this route is plausible but **not verified from the settings model**.
- For a **Rally-powered Obsidian interface of our own** (not Claudian), an ACP
  server fronting rally is a clean, protocol-level answer that does not depend
  on Claudian at all.

**Route C — our own Obsidian plugin (Rally-owned).**
- Implement the plugin in the vault that talks to **rally's own API** (which is
  already the `/api/...` v2 family), reusing Claudian's *file layout knowledge*
  (vault-as-cwd, `@mention`, inline edit) as **inspiration only** (MIT allows
  copying with attribution, but AGENTS.md's "no code copied" rule and the
  project's own coding standards make re-implementation the sane choice).
- This is the only route that is fully under rally's control and satisfies
  D1's "controlled external bridge" without depending on a third party's
  maintenance.

**Minimum functional set for any route** (derived from the `capabilities`
Claudian declares for OpenCode, §3.3): session create/list/get, prompt +
command, streaming text/reasoning/tool events, interrupt, model switch, agent
switch, fork (optional), revert (optional), model catalog, history read, and
permission/form answers.

## 3.7 Retrieval, token budgets, provenance, consolidation in Claudian

- **Retrieval is the agent's own tools** (read/write/edit/search/bash run with
  the vault as cwd), plus `@mention` (vault files/folders/sessions) as an
  explicit attachment mechanism, and **Projects** ("every member shares the
  project's instructions and a memory file that the agents keep current, and the
  agents can cooperate by finding, reading and messaging each other" —
  README, `docs/projects.md`).
- **Token budgets:** Claudian tracks and displays per-turn tokens
  (`OpencodeTurnStats.ts` accumulates native `tokens`; `session.step.ended`
  emits usage; `progress.totalTokens`), and it handles **compaction**
  (`session.compaction.ended|failed`, `/compact` via
  `session/{id}/compact`). It does **not** impose a retrieval token budget of its
  own; that is the backend's job (OpenCode's/rally's).
- **Provenance/freshness:** native history per backend; `docs/projects.md`
  describes a shared **memory file** the agents keep current. No schema-level
  provenance.
- **Conflict handling:** Claudian's `opencode/AGENTS.md` has explicit
  invariants about **binding databases** ("A recorded database never silently
  moves… may refuse access… but never rewrites the locator") and about
  rewind safety ("Preview must be read-only and a pending native revert belongs
  to its caller. Check native assistant snapshots before a combined rewind:
  OpenCode can acknowledge a file revert in a non-Git directory while leaving
  its edits on disk."). These are *implementation* conflict rules, not
  user-facing merge policy.
- **Dashboards/visualisation:** none of the schema/dashboard kind; it has an
  inline-diff preview, interactive widgets (charts/diagrams/calculators in
  chat), Zen mode and tabs.

## 3.8 Licence and what it means for reuse

- **MIT.** `LICENSE` at commit `fc623e4`: "MIT License / Copyright (c) 2025
  Yishen Tu"; GitHub API reports `license.spdx_id = "MIT"`. `package.json`:
  `"license": "MIT"`.
- **Reuse implications:** MIT permits copying, modifying and redistributing,
  including in a commercial product, **provided the copyright notice and
  permission notice are kept**. There is **no non-compete**, unlike ICOR's
  PolyForm Shield. So Claudian's plugin code is legally reusable.
- **Caveats that still apply:**
  - The **only maintainer does not accept new-provider PRs** (CONTRIBUTING.md),
    so a fork would diverge.
  - Claudian's own dependencies carry their own licences (the
    `@anthropic-ai/claude-agent-sdk`, `@modelcontextprotocol/sdk`, etc.;
    `THIRD-PARTY` terms not itemised here — **UNKNOWN** whether every bundled
    licence is permissive, but `package.json` lists no copyleft dependency by
    name).
  - The plugin is **not manually reviewed by Obsidian staff** (community index
    note), which is a trust signal rather than a licence one.
  - The **`claudian-*` ecosystem** (Collab, Plus, Oh My Claudian, Super Useful
    Claudian, etc.) are **separate forks** with their own licences; do not
    conflate them with the upstream.
- **Flag:** **none of the three licences prohibits using the *idea* of a
  vault-embedded agent.** ICOR's plugin licence is the only one that
  *prohibits reuse of code* (via its non-compete). Claudian and myPKA (7.0.0+)
  are MIT.

## 3.9 Maturity

- GitHub API (2026-12-12): **16,258 stars, 1,136 forks, 39 open issues**,
  created 2025-12-05, last push 2026-12-12 (same day). Very active: `git log`
  shows 1,797 commits; one tag in the shallow clone (`2.3.57`) but the releases
  API returns **130 releases** in two pages (2.0.14 on 2026-05-13 through
  2.3.57 on 2026-12-12). 747 test files, a typecheck + lint + architecture
  boundary test suite, mutation testing and an Obsidian smoke test in
  `package.json`.
- **Open-issue signal** (15 most recent, fetched 2026-12-12): mostly feature
  requests and platform bugs, with at least one directly relevant to OpenCode
  integration — *"[Feature]: OpenCode automations created in Claudian stop
  running once Obsidian is closed"* (2026-12-03), and one *"[Feature]: Support
  Mistral Vibe CLI as a provider (via vibe-acp)"* (2026-12-11) which confirms
  the ACP path is the maintainer's stated way new CLIs arrive.
- **Assessment:** **mature and fast-moving for its age**, well-tested, single
  maintainer (a bus-factor risk), explicitly closed to new-provider PRs. It is
  a credible **reference implementation** for a vault-embedded agent, and a
  possible **integration target** through its OpenCode HTTP adapter — with the
  caveats in §3.5b.

---

# Part 4 — What this means for D1 (and what it does not)

The three projects are **not memory backends**. Each is **the vault as the
agent's working directory**:

| Question | ICOR Obsidian | myPKA | Claudian |
|---|---|---|---|
| Is the vault the agent's memory store? | It is the agent's **context** (rules/skills/schema/open note), not a memory backend | Its Markdown **is** the team's state (tasks, session logs, journals) — but state, not model memory | The vault is the **cwd**; history is the backend's, memory is a project file |
| Where does learned state live? | Notes, plus hosted myICOR KB | Markdown in the vault | Native transcript + project memory file |
| Is that a copy? | No (single source) | Single source | Single source |
| Does it make a harness depend on another app's storage? | **Yes** (the vault) | **Yes** (the vault) | **Yes** (the vault) |
| Is it bidirectional? | Yes, with approval ("asks before it changes anything") | Yes, with a file-level keep-both policy and guards | **Yes** (it reads and writes files) |

That table matters because **D1's option E ("controlled bidirectional bridge")
is exactly what all three products are** — and, crucially, **D1's approved
direction (A+B: read-only, project-scoped retrieval + opt-in import through a
controlled external bridge)** is *not* what these products do. They are the
"E-shaped" end of the spectrum.

The evidence points to a clean split:

- **A read-only retrieval bridge (D1 option A)** is compatible with what
  **Claudian's OpenCode adapter** does *at the API level*: it is a client of a
  harness's own HTTP API, reading sessions and models, and the harness's own
  store. A rally-side implementation of that API is a **controlled external
  bridge** of exactly the kind D1 permits ("read-only retrieval through a
  controlled external bridge") — because the *client* is what reads, and it
  reads **rally's** store.
- **Making the vault a write target (option E)** is what ICOR/Claudian do, and
  it is precisely where the data-ownership rule and the injection risk bite.
  The myPKA evidence shows what it costs to do that safely: **a schema, a
  resolver, guards, validators, and a keep-both update policy** — 29 scripts
  and a JSON contract just to keep *one* vault coherent.
- **Option B (opt-in import)** has a ready template in myPKA: `icor-concepts/1`
  is a machine-readable concept/type/slot contract, and `resolve.py` is a
  deterministic concept→path resolver. rally could adopt an equivalent
  *its own* import schema without copying the code (MIT, but AGENTS.md's no-copy
  rule and the project's style say re-implement).

### The most important feasibility fact

**A Rally-powered Obsidian interface is technically close to *already
possible* without writing an Obsidian plugin, because Claudian's OpenCode
adapter is a client of exactly the `/api/...` v2 HTTP API rally already
exposes** — same route family, same `{data}` envelope, same fixed
Basic-auth username `opencode`, and rally already honours `OPENCODE_PASSWORD`.
rally's model objects, session routes, prompt/command/interrupt/inbox routes,
SSE `/api/event`, and `serve --stdio` readiness line all line up with what that
adapter sends. The **unverified** edges are: the native **database path**
(`opencode.db` vs `rally.db`), the exact `--version` string, the per-field event
payloads, `/api/experimental/job?descendants=true`, and the undocumented
session-tools plugin bridge. Those are conformance gaps to close on **rally's**
side, not reasons to adopt a vault-as-memory model.

In other words: the *cheapest* path to "rally runs inside an Obsidian vault" is
**API conformance with the interface family Claudian already speaks**, which
needs **no Claudian code, no ICOR code, and no change to the data-ownership
rule** — and it is a **read-mostly** bridge, not a shared store. Writing the
*vault* (option E) is what would change the rule, and myPKA is the best
evidence of how much discipline that costs.

This is a research finding, not a recommendation on D1; the owner decides.

---

# Source log

## Fetched successfully (primary, 2026-12-12)

- <https://myicor.com/obsidian> — ICOR Obsidian landing page (product, plugins,
  pricing, beta status).
- <https://myicor.com/icorai> — ICOR AI course page (context concepts).
- <https://github.com/myICOR/myPKA> — README, LICENSE, licence map, releases
  sidebar.
- <https://github.com/YishenTu/claudian> — README, architecture, requirements,
  privacy, licence.
- GitHub REST API, 2026-12-12:
  - `/repos/YishenTu/claudian`, `/repos/YishenTu/claudian/releases?per_page=100`
    (pages 1–2), `/repos/YishenTu/claudian/issues?state=open`.
  - `/repos/myICOR/myPKA`, `/repos/myICOR/myPKA/releases?per_page=100`,
    `/repos/myICOR/myPKA/issues?state=open`, `/repos/myICOR/myPKA/commits`.
  - `/repos/myicor/icor-for-life-{chat,planner,focus,connect}` (licence
    metadata).
- `raw.githubusercontent.com/obsidianmd/obsidian-releases/master/community-plugins.json`
  — Obsidian community plugin index (Claudian + all ICOR plugins).
- `raw.githubusercontent.com/myicor/icor-for-life-chat/main/LICENSE` — PolyForm
  Shield 1.0.0 (the ICOR Agents plugin).

## Cloned repositories (read for code-level facts only; no code copied)

- **Claudian** `github.com/YishenTu/claudian`, commit
  `fc623e4376f33154c29da44cb860c2ddc8820de0` (tag `2.3.57`, 2026-12-12).
  Key paths read: `LICENSE`, `manifest.json`, `package.json`, `CONTRIBUTING.md`,
  `README.md`, `src/providers/{acp,antigravity,claude,codex,deepseek,grok,opencode,pi}/`,
  `src/providers/opencode/{http/OpencodeHTTPClient.ts,http/OpencodeNativeModelCatalog.ts,http/OpencodeHTTPHistory.ts,execution/OpencodeHTTPSessionKernel.ts,runtime/OpencodePaths.ts,runtime/OpencodeLaunchArtifacts.ts,runtime/OpencodeVersion.ts,registration.ts,capabilities.ts,AGENTS.md}`,
  `src/core/session-tools/LoopbackSessionToolServer.ts`.
- **myPKA** `github.com/myICOR/myPKA`, commit
  `03f28a9b7ce5f9bc2c6937d1c045c55e03b9b019` (`VERSION` 7.0.2, 2026-11-02).
  Key paths read: `AGENTS.md`, `README.md`, `LICENSE`, `LICENSE-MAP.md`,
  `TRADEMARK.md`, `CONTRIBUTING.md`, `.mcp.json`, `.mypka/icor-concepts-1.json`,
  `.mypka/manifest.json`, `.mypka/CHANGELOG.md`,
  `06 AI Team/AI Team Knowledge/Guidelines/GL-1013, GL-1014, GL-1015`,
  `06 AI Team/AI Team Knowledge/SOPs/INDEX.md`,
  `06 AI Team/AI Team Knowledge/Scripts/{resolve.py, validate-team.py, check-icor-concepts.py, session-start.py, write-guard.py, hooks-rules.json}`,
  `06 AI Team/Agents/Larry/{AGENT.md, SOUL.md}`.

## rally-side facts used (this worktree)

`AGENTS.md` (data rule), `plan/harness-optimization/open-decisions.md` §D1,
`crates/rally-server/src/{generated.rs, auth.rs, location.rs, serve.rs, context.rs}`,
`crates/rally-server/src/request_site.rs`,
`crates/rally-util/src/version.rs`, `crates/rally/src/{serve.rs, connection.rs, cli/spec.rs, cli/help.rs}`,
`Cargo.toml` (workspace version `2.3.1`).

## Not established — written UNKNOWN

1. The exact **frontmatter schema** ICOR Obsidian enforces (no published schema
   file; plugins closed to reuse).
2. The exact **transport** ICOR Agents uses for Claude Code / Codex / own API
   key (behaviour described, not transport).
3. Whether **ICOR Connect / Handwriting** call which specific hosted endpoints
   and models ("Holista" is unnamed in docs).
4. myPKA's **token/context budgeting** (none found).
5. The **exact `--version` output format** a `rally` binary prints and whether
   Claudian's `^(\d+)\.` regex matches it (rally reports `2.3.1`; not run).
6. **Per-field event payload** equality between Claudian's OpenCode session
   kernel and rally's SSE events (only event-type names and envelopes were
   compared).
7. Whether rally's **`/api/experimental/job`** accepts `descendants=true`.
8. Whether Claudian's **session-tools plugin bridge** has any rally equivalent
   (it is OpenCode-plugin-specific and "undocumented" by Claudian's own note).
9. Whether Claudian lets a user point an **ACP provider at an arbitrary
   binary** (needed for Route B).
10. The licence status of every **transitive dependency** of Claudian (only the
    direct `package.json` list was read).
11. The **vault scaffold / theme** licences for ICOR Obsidian (only the plugin
    repos' PolyForm Shield was confirmed).
12. **No live execution** of a rally server against Claudian was performed in
    this session; every compatibility claim above is from code reading, and is
    labelled as such.

## Licence flags (summary)

- **ICOR Obsidian plugins: PolyForm Shield 1.0.0 — reuse prohibited where it
  competes with the stated line of business.** Do not copy or vendor.
- **myPKA: MIT from 7.0.0** (code, prose, config). Pre-7.0.0 prose is
  CC BY-SA 4.0 (and earlier CC BY-NC-SA 4.0) — **not** MIT. Theme, bundled
  libraries and Anthropic SDK excluded. Trademarks not licensed.
- **Claudian: MIT** (permissive; keep the copyright notice). No non-compete.
  New-provider PRs are not accepted by the maintainer.
- **None of the three prohibits implementing a Rally-powered Obsidian
  interface from scratch.** The only reuse prohibition is ICOR's plugin
  licence.
