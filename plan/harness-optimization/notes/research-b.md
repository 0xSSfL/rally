# Research B — Coding-agent harness mechanisms

- **Track:** agent-harness architecture (second research track for rally).
- **Author:** research subagent.
- **Access date for every source below:** 2026-12-10 (all pages fetched on this date unless noted otherwise).
- **Method:** web search plus direct fetches of primary sources (official repositories, official documentation sites, official engineering blogs, arXiv abstract/HTML pages). No secondary blog posts were used for claims.
- **Attribution rule:** every benchmark number in this file belongs to the project or paper that reported it. None of them is rally's result. rally has not been evaluated on these benchmarks here.

## Source access log

Fetched successfully (primary):

- `https://arxiv.org/abs/2612.05657` and `https://arxiv.org/html/2612.05657v1`
- `https://openai.com/index/harness-engineering/`
- `https://www.anthropic.com/engineering/multi-agent-research-system`
- `https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents`
- `https://github.com/OpenHands/software-agent-sdk` and `https://docs.openhands.dev/sdk/arch/overview`, `https://docs.openhands.dev/sdk/arch/condenser`
- `https://github.com/openclaw/openclaw`, `https://docs.openclaw.ai/concepts/architecture`, `https://docs.openclaw.ai/concepts/agent-loop`, `https://docs.openclaw.ai/concepts/compaction`
- `https://ampcode.com/docs`, `https://ampcode.com/docs/models-and-subagents`, `https://ampcode.com/docs/tools`
- `https://github.com/badlogic/pi-mono` (redirects to `https://github.com/earendil-works/pi`), `https://pi.dev/docs/latest`, `https://pi.dev/docs/latest/how-pi-works`
- `https://github.com/cline/cline`, `https://docs.cline.bot/cline-sdk/overview`
- `https://google-gemini.github.io/gemini-cli/docs/architecture.html`, `https://github.com/google-gemini/gemini-cli/blob/main/docs/core/subagents.md`, `https://github.com/google-gemini/gemini-cli/blob/main/docs/hooks/index.md`
- `https://github.com/SWE-agent/mini-swe-agent`, `https://mini-swe-agent.com/latest/`, `https://mini-swe-agent.com/latest/advanced/control_flow/`
- `https://docs.factory.com/harness/subagents` (official Factory documentation)
- `https://github.com/SWE-bench/SWE-bench`, `https://arxiv.org/abs/2310.06770`
- `https://github.com/harbor-framework/terminal-bench-1` (the `laude-institute/terminal-bench` URL redirected here)

Partial or unverified:

- The HarnessTax HTML page was truncated by the fetch tool after the first ~445 lines of 2,823; the main text (abstract, study design, RQ1–RQ3) was read, and the Limitations section was retrieved separately from the same HTML. Appendix-level detail was not read. All HarnessTax claims below are from the paper's own text.
- The `pi-mono` repository URL now redirects to `earendil-works/pi`; they are the same project, but a reader following the old URL will land on the new one.
- mini-SWE-agent's ">74% on SWE-bench Verified" is reported by the project itself on its documentation site; it was not independently reproduced in this session and is marked project-reported.
- Cline's JetBrains plugin is not open source (the README says so); only its shared agent core is documented.

---

# Part 1 — Papers and benchmarks

## HarnessTax: How Much Does the Harness Matter for Coding Agents?

- **Original source:** arXiv:2612.05657v1, https://arxiv.org/abs/2612.05657, HTML at https://arxiv.org/html/2612.05657v1 (CC BY 4.0). Code: https://github.com/HarnessTax/harnesstax; dataset: https://huggingface.co/datasets/melissapan/harnesstax; site: https://harnesstax.github.io/.
- **Authors / institution:** Melissa Z. Pan, Shuo Yang, Negar Arabzadeh, Wei-Lin Chiang, Ion Stoica, Matei Zaharia (UC Berkeley; Arena).
- **Publication date:** submitted 3 Dec 2026.
- **Exact mechanism:** A controlled, paired study of *harnesses* rather than models. The harness is defined as the execution runtime around the model: "the layer around the model that provides its tools and manages the context it sees" (their definition, citing Anthropic, Bolin, Yao et al., Zhang et al.). For each model the harness is swapped while the model is held fixed, and cost and success rate are compared task-by-task. Cost is reconstructed per model call from recorded token usage and one official price list, and input cost is split into a *prefix* (system prompt, instructions, tool definitions, task) versus *accumulated context* (tool outputs and earlier model responses). The paper then performs one-at-a-time component ablations: subagents, tool set, tool-output handling and tool-description length in Codex, and compaction threshold in Claude Code.
- **Experimental setup:**
  - **Harnesses:** Claude Code, Codex CLI, and the open-source Pi. Cursor CLI was added on a subset of model/benchmark pairs (no per-call records exposed).
  - **Models (8):** Claude Fable 5, Claude Opus 5.5, Claude Opus 4.8, Claude Sonnet 4.6, Claude Haiku 4.5, GPT-5.6 Sol, GPT-5.6 Luna, and the open-weight Kimi K3.
  - **Benchmarks and run counts (their Table 1):** SWE-bench Lite 30 tasks × 3 scored runs; Terminal-Bench 2.0 30 tasks × 3; Terminal-Bench 4.0 63 tasks × 1 (all CPU tasks); Terminal-Bench Science 0.1 70 tasks × 1 (6 models). Total 7,092 runs, per-call records across 7,066 runs, and 11,887 runs released overall (the released set includes the extra Cursor runs).
  - **Effort:** "high" on SWE-bench Lite and TB2, "max" on TB4 and TB-Science; mostly default harness settings.
  - **Execution:** official task containers, on Harbor Hub hosted sandboxes or the team's own CPU hosts. Success is the benchmark's official verifier. Sandbox compute is excluded from cost.
  - **Statistics:** paired sign-flip test over tasks at 5%; 95% paired-bootstrap intervals; Holm correction for multiple comparisons; success rates are called *similar* only when a two-one-sided-test (TOST) procedure rules out a gap larger than 10% (90% interval within ±10%).
- **Reported result:**
  - Across SWE-bench Lite, TB2 and TB4, cost gaps are statistically detectable in **51 of 72** harness comparisons (**37** after Holm), versus **2 of 72** for success rate (**0** after Holm).
  - In the 36 comparisons with *similar* success rates, the **harness tax** (cost ratio) has a **median of 1.33×** and reaches **5.1×**.
  - Claude Fable 5 on TB4: Claude Code costs **2.1×** Pi with **1.3×** the turns and no statistically detectable success gap.
  - GPT-5.6 Luna on SWE-bench Lite: Claude Code is **5.1×** Pi; Claude Code's subagents account for most of it.
  - **Pi reaches the cost–success Pareto frontier on all four benchmarks**, with only four tools (read, write, edit, bash), short instructions and no built-in subagents. It stays on the frontier in >99% of 10,000 task-bootstrap draws with Luna, and ≥72% with another model.
  - Provider harness vs best alternative: the provider's harness never has a statistically detectable success lead in 21 comparisons, and costs more than Pi in **17 of 21** (15 detectable, 10 after Holm).
  - Controlled ablations: enabling **subagents in Codex raises cost 3.0× on TB2 with no success improvement**; calling a smaller tool set lowers cost in **10 of 12** comparisons (4 detectable); capping tool outputs lowers cost; shorter tool descriptions produce **no detectable cost change**; compacting Claude Code earlier makes TB4 runs longer, moderate compaction raises cost, and aggressive compaction lowers success (each detectable).
  - Variance decomposition: for a fixed model, success-rate SD across harnesses is **1.8 percentage points** versus **15.9 points** across models in a fixed harness; cost SD is **1.5×** across harnesses versus **3.0×** across models.
- **Limitations (stated by the paper, §9.3 and elsewhere):**
  - All four benchmarks are public, so models may have seen the tasks in training, which "could hide differences between harnesses".
  - It does not measure user experience, safety, or real user sessions, "where interactive features may justify their cost".
  - Evaluations are expensive and compute-intensive, so the full study covers three general-purpose harnesses (plus Cursor CLI on a subset).
  - Statistical power is limited: the test detects a true 10% success-rate gap only about half the time on SWE-bench Lite, TB2 and TB4 (30–63 tasks). Failing to detect a gap is not proof of equivalence; that is why they use TOST to call two rates *similar*.
  - Safety refusals cap measured success on TB4 and TB-Science, which include security, biology and chemistry tasks.
  - Cost excludes sandbox compute and uses one price list; images/input processing and provider-specific request limits can change outcome on long tasks.
- **Relevance to rally:** this is the most directly applicable evidence for rally's roadmap. rally is a harness around many providers, so the paper's finding that harness choice moves *cost* far more than *success* argues for measuring rally's own per-task cost and keeping its tool surface small and its re-sent context lean. The paper's prefix-vs-accumulated-context split is a concrete accounting model rally could adopt in its own evals, and the subagent result is a caution against making delegation default-on. None of these numbers are rally's.

## Anthropic — Effective harnesses for long-running agents

- **Original source:** https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents (Anthropic Engineering). Accompanying code: https://github.com/anthropics/claude-quickstarts/tree/main/autonomous-coding.
- **Publication date:** Nov 26, 2025. Author: Justin Young.
- **Exact mechanism:** A two-role harness on top of the Claude Agent SDK:
  1. **Initializer agent** (first context window only): sets up the environment, writes an `init.sh` that starts the dev server, writes a `claude-progress.txt` log, makes an initial git commit, and writes a structured **feature-list JSON** file. In the claude.ai-clone example this had 200+ end-to-end feature descriptions, each with a `passes: false` field.
  2. **Coding agent** (every later window): starts by reading `pwd`, the progress file, the feature list and `git log`; runs `init.sh` and a basic end-to-end test *before* implementing; then works on **one feature at a time**, self-verifies it, and ends by committing to git with a descriptive message and updating the progress file.
  - The feature file is edited **only** by flipping `passes`, with strongly worded instructions ("It is unacceptable to remove or edit tests..."). JSON was chosen over Markdown because the model was less likely to inappropriately rewrite it.
  - Browser automation (Puppeteer MCP) is provided so the agent tests as a human user would.
  - Footnote: the initializer and coding agents differ **only in their initial user prompt**; system prompt, tools and harness are identical.
- **Experimental setup:** Qualitative engineering report, not a benchmark. Claude Agent SDK loop across multiple context windows, frontier model (Opus 4.5 cited as the model that still failed out of the box), building a full-stack web app from a high-level prompt. No sample sizes, no quantitative scores on the page.
- **Reported result:** No numbers. The page reports four failure modes and the fix for each: declaring the whole project done too early (feature list), leaving a buggy/undocumented state (git commit + progress notes), marking features done prematurely (self-verification), and wasting time figuring out how to run the app (`init.sh`). It states that compaction alone was not sufficient.
- **Limitations:** The demo is optimized for full-stack web app development; open questions remain on whether one general-purpose coding agent beats a multi-agent split (testing agent, QA agent, cleanup agent); Claude's vision and browser automation have limits (e.g. it cannot see browser-native alert modals through Puppeteer MCP, and features using them were buggier).
- **Relevance to rally:** rally runs sessions that can span long work; the progress-file + git-log + feature-list handoff is a cheap, file-based continuity mechanism that does not depend on a giant context window, and it maps naturally onto rally's session storage and git tooling. It is also a reminder that "done" needs an external, structured definition of done.

## Anthropic — How we built our multi-agent research system

- **Original source:** https://www.anthropic.com/engineering/multi-agent-research-system (Anthropic Engineering).
- **Publication date:** Jun 13, 2025.
- **Exact mechanism:** Orchestrator–worker pattern. A lead agent analyses the query, writes a plan, and spawns subagents that run in **parallel, each with its own context window**, acting as "intelligent filters" that return condensed findings. A **CitationAgent** post-processes the report to attach citations. The lead saves its plan to **Memory** because context over 200,000 tokens is truncated. Subagents use interleaved thinking after tool results.
- **Experimental setup:** Internal research evaluation, Claude Opus 4 as lead with Claude Sonnet 4 subagents versus single-agent Claude Opus 4; an initial eval set of ~20 real-usage queries; an LLM-as-judge rubric scoring factual accuracy, citation accuracy, completeness, source quality and tool efficiency (0.0–1.0 plus pass/fail). Analysis of BrowseComp variance. Production tracing and rainbow deployments described for reliability.
- **Reported result:**
  - Multi-agent (Opus 4 lead + Sonnet 4 subagents) outperformed single-agent Claude Opus 4 by **90.2%** on the internal research eval.
  - On BrowseComp, **token usage alone explains 80%** of performance variance; token usage, number of tool calls and model choice together explain **95%**.
  - Agents use about **4×** the tokens of chat interactions; multi-agent systems about **15×**.
  - Parallelization (3–5 subagents; 3+ tools per subagent) cut research time by **up to 90%** for complex queries.
  - A tool-testing agent that rewrote a flawed MCP tool description produced a **40% decrease in task-completion time** for later agents.
- **Limitations:** Multi-agent burns tokens fast and only pays off when task value is high; it is a poor fit when agents must share context or tasks are highly dependent; most coding tasks are less parallelizable than research and agents are "not yet great at coordinating and delegating"; synchronous subagent execution creates bottlenecks (the lead cannot steer running subagents); evaluation is hard because runs are non-deterministic and a single judge prompt was found more consistent than multiple judges.
- **Relevance to rally:** rally already has a main session that can dispatch subagents, and this paper is the strongest statement of both the upside (parallel context windows) and the price (≈15× tokens). It also gives rally concrete patterns: persist a plan outside the context window, keep a filesystem of artifacts so subagents pass references rather than full text, and treat subagent count as a budget decision.

## OpenAI — Harness engineering: leveraging Codex in an agent-first world

- **Original source:** https://openai.com/index/harness-engineering/ (OpenAI Engineering blog).
- **Publication date:** Feb 11, 2026. Author: Ryan Lopopolo.
- **Exact mechanism:** An operating model rather than an algorithm:
  - **Repository as system of record.** `AGENTS.md` is kept to ~100 lines and treated as a *table of contents*; deeper knowledge lives in an indexed `docs/` tree (design docs, execution plans with progress/decision logs, generated schema docs, product specs, references, quality/security docs). Progressive disclosure: the agent starts at a small stable entry point and is taught where to look.
  - **Mechanical enforcement.** Custom linters and structural tests enforce the layered architecture (Types → Config → Repo → Service → Runtime → UI, with cross-cutting concerns through Providers) and "taste invariants" (structured logging, naming, file-size limits). Lint error messages inject remediation instructions into agent context.
  - **Legibility of the running app.** The app is bootable per git worktree; Chrome DevTools Protocol/MCP gives DOM snapshots, screenshots, navigation; an ephemeral per-worktree observability stack (Vector → Victoria Logs/Metrics/Traces, queried with LogQL/PromQL/TraceQL) lets the agent read logs, metrics and traces.
  - **Agent-to-agent review.** Codex reviews its own changes, requests specific agent reviews locally and in the cloud, and iterates until reviewers are satisfied (the "Ralph Wiggum Loop").
  - **Entropy management.** "Golden principles" plus recurring background Codex tasks that scan for deviations, update quality grades and open targeted refactoring PRs ("garbage collection"); a doc-gardening agent fixes stale docs.
- **Experimental setup:** An internal beta product built in an empty git repository starting late August 2025, over about five months, with a small team (three engineers growing to seven) driving Codex, GPT-5 era models, and a repository that reached on the order of one million lines.
- **Reported result:** **0 lines of manually-written code**; ~1,000,000 lines across app, infra, tooling, docs; ~1,500 PRs merged; average **3.5 PRs per engineer per day**, with throughput rising as the team grew; estimated about **1/10th** the time of hand-writing. Single Codex runs work on one task for upwards of **six hours**. The repo recently crossed the point where Codex can drive a feature end to end (validate, reproduce bug, record failure video, fix, validate, record resolution video, open PR, respond to review, fix build failures, merge, escalate only when judgment is required).
- **Limitations:** The blog explicitly says the end-to-end autonomy "depends heavily on the specific structure and tooling of this repository and should not be assumed to generalize without similar investment". It is not a benchmark and reports no success-rate metric. Open questions: how architectural coherence evolves over years in a fully agent-generated system, and where human judgment adds the most leverage. The approach also assumes substantial investment in tooling, sandboxes and observability.
- **Relevance to rally:** rally is itself an agent harness, and this is the clearest published account of what an agent-optimized repository looks like: small always-on instruction file, indexed docs, mechanically enforced architecture, runnable app + observability for the agent, and agent-to-agent review. rally's own `AGENTS.md` + `docs/phases/` structure is a lighter version of the same idea, and the "map, not manual" lesson applies directly to how rally injects project context.

## Terminal-Bench

- **Original source:** repository https://github.com/harbor-framework/terminal-bench-1 (redirect from https://github.com/laude-institute/terminal-bench); site https://www.tbench.ai; docs https://www.tbench.ai/docs. Citation in the README: Merrill et al., "Terminal-Bench: Benchmarking Agents on Hard, Realistic Tasks in Command Line Interfaces", ICLR 2026, https://openreview.net/forum?id=a7Qa4CcHak.
- **Publication date:** ICLR 2026 (per the README citation). Accessed 2026-12-10.
- **Exact mechanism:** Terminal-Bench is two parts: a **dataset of tasks** and an **execution harness** that connects a language model to a terminal sandbox. Each task has an English instruction, a test script that verifies success, and a reference ("oracle") solution. The harness runs the agent's commands in a sandboxed terminal (Docker) and grades with the task's test script. Agents plug in through **adapters**; the leaderboard uses the `terminal-bench-core` dataset at a pinned version.
- **Experimental setup:** The README describes ~100 tasks in the beta, installation via `uv tool install terminal-bench` (requires `uv` and Docker), and runs such as `tb run --agent terminus --model anthropic/claude-3-7-latest --dataset-name terminal-bench-core --dataset-version 0.1.1 --n-concurrent 8`. A newer framework, **Harbor**, is announced for running Terminal-Bench 2.0.
- **Reported result:** No single headline score; it is a benchmark and leaderboard. The score is a success rate over tasks, and it is only comparable when agent adapter, model, dataset name and version are all pinned.
- **Limitations:** The suite is in beta at ~100 tasks and is explicitly being expanded. It requires Docker and `uv`. Scores are sensitive to the adapter (the harness wrapping the model), so a Terminal-Bench number describes a model–agent pair, not a model alone. Tasks are public, so contamination is possible. The repository was mid-migration (Harbor for 2.0), so dataset/version references may move.
- **Relevance to rally:** Terminal-Bench is the benchmark shape that matches rally's product: a real terminal, real tools, end-to-end tasks. If rally is evaluated, it must be reported as a model–rally-harness pair with the dataset version pinned, and never compared to another harness's number without the same model and adapter conditions.

## SWE-bench

- **Original source:** paper arXiv:2310.06770 (https://arxiv.org/abs/2310.06770); repository https://github.com/SWE-bench/SWE-bench; site https://www.swebench.com.
- **Publication date:** first submitted 10 Oct 2023, v3 revised 11 Nov 2024; ICLR 2024 oral.
- **Exact mechanism:** Given a **codebase** and an **issue**, the model must produce a **patch** that resolves the issue. Instances are mined from real GitHub issues paired with the pull request that closed them. The evaluation harness runs each prediction in a Docker container built for that instance and grades the resulting repository state with the project's tests. `swebench eval <dataset> -p <predictions> --run-id <id>` is the current CLI; the older `python -m swebench.harness.run_evaluation` form still works.
- **Experimental setup:** **2,294** task instances from **12** popular Python repositories. Datasets include the full set, **SWE-bench Lite**, **SWE-bench Verified** (500 problems confirmed solvable by human engineers, produced with OpenAI Preparedness), Multimodal and Multilingual. Evaluation is resource-heavy: x86_64, ≥120 GB free storage, 16 GB RAM, 8 CPU cores, `< min(0.75 * os.cpu_count(), 24)` workers.
- **Reported result (original paper):** the best model at publication, Claude 2, resolved only **1.96%** of the issues, and the authors' fine-tuned SWE-Llama models also solved only the simplest issues.
- **Limitations:** v1 is Python-only; Docker evaluation is expensive and slow; results are cached by `run_id` + `instance_id`, so re-running with the same run id reuses old results even for a different patch (documented in the README); `arm64` support is experimental; public instances risk contamination; and the score depends on the agent scaffold that produces the patch, not just the model.
- **Relevance to rally:** SWE-bench is the canonical "issue → patch" eval and the one most coding harnesses quote, so rally needs to be able to run it through its own harness and report model+rally as a pair. Its container-per-instance design is also a template for rally's own eval sandboxing.

---

# Part 2 — Harness targets

## OpenClaw

OpenClaw is a general personal-assistant harness (Gateway daemon, channels, nodes), not a coding-only harness, but its agent loop is a full production example.

### OpenClaw M1 — Single Gateway control plane with a typed WebSocket protocol

- **Mechanism:** Exactly one long-lived **Gateway** process per host owns every messaging surface and is the only place a channel session is opened. Control-plane clients (macOS app, CLI, web UI) and device **nodes** connect over WebSocket to one port (default `127.0.0.1:18789`). Frames are JSON: first frame must be `connect`; then `{type:"req", id, method, params}` → `{type:"res", id, ok, payload|error}` and `{type:"event", event, payload, seq?, stateVersion?}`. TypeBox schemas define the protocol; JSON Schema is generated from them and Swift models from the JSON Schema.
- **Source:** https://docs.openclaw.ai/concepts/architecture (accessed 2026-12-10).
- **Tradeoff / limitation:** One Gateway per host is a deliberate single point of coordination; events are not replayed, so clients must refresh on gaps; any non-JSON or non-connect first frame is a hard close. Remote access needs Tailscale/VPN or an SSH tunnel.
- **Relevant to rally because** rally also runs a long-lived local server beside a TUI and a relay; a typed, versioned request/event protocol with explicit discovery metadata is the same shape rally's backend API needs to stay stable across clients.

### OpenClaw M2 — Serialized turns per session with writer-claim fencing

- **Mechanism:** The session controller serializes turns **by physical session identity before global capacity admission**. Channel inputs choose a queue mode (`steer` / `followup` / `collect` / `interrupt`) over the same ordered input stream. Before streaming, an admitted run records a durable `activeWriterRunId`; every transcript append or rewrite must supply `expectedWriterRunId`, and the commit transaction verifies it still matches. A superseded run therefore cannot commit stale transcript data. A SQLite writer queue orders per-agent mutations, and a state-directory lock prevents two Gateways from owning the same state.
- **Source:** https://docs.openclaw.ai/concepts/agent-loop (accessed 2026-12-10).
- **Tradeoff / limitation:** Strong consistency costs complexity: run ids, expected-owner parameters on every write, and a lock that blocks a second process. Queue semantics (steer vs followup vs interrupt) also have to be re-derived for every input source.
- **Relevant to rally because** rally persists sessions in SQLite while a TUI and a background service may both touch them; the writer-claim fence is a concrete, cheap answer to "a cancelled run must not overwrite the transcript".

### OpenClaw M3 — Checkpoint compaction with a fixed heading schema and memory flush

- **Mechanism:** As context fills, older history is replaced by **one checkpoint** while recent messages stay verbatim; the full conversation remains saved in the session and only the model-visible view changes. The checkpoint is written under fixed headings in order: Goal, Pending asks, In progress, Next, Done, Decisions, Constraints, Exact identifiers, Unverified. The request states a 6,000-token budget and a reply more than 50% over is sent back for a rewrite. On later compactions the previous checkpoint is updated in place; user messages are kept word for word and cited by message number. `keepRecentTokens` defaults to 20,000 tokens. It triggers before a request when estimated context reaches `min(85% of window, window − output reserve)`, on `/compact [focus]`, once after a provider "too large" rejection (with one retry), and on the first request after an idle cache expiry for sessions ≥150k tokens. A **memory flush** turn can run before compaction to save durable notes. If compaction fails, nothing is written and history is unchanged.
- **Source:** https://docs.openclaw.ai/concepts/compaction (accessed 2026-12-10).
- **Tradeoff / limitation:** Summaries lose detail; OpenClaw marks a checkpoint `qualityDegraded` when headings are incomplete, messages were omitted to fit, or history was already outside context, and shows a warning. Compaction itself costs a model call and can be wrong; keeping everything (large window) costs money on every call.
- **Relevant to rally because** rally's sessions can outlive one context window; a checkpoint with a stable schema, an explicit token budget, verbatim user messages, and a "degraded" flag is a stronger design than free-form summarization and is testable.

### OpenClaw M4 — In-process hook pipeline around model and tool calls

- **Mechanism:** Two hook systems. Internal `HOOK.md` scripts for command/lifecycle events, and typed plugin hooks (`api.on(...)`) inside the loop: `before_model_resolve`, `before_prompt_build` (inject `prependContext`, `systemPrompt`, extra system context, or limit tool calls), `before_agent_reply` (claim the turn or silence it), `agent_end`, `before_compaction` / `after_compaction`, `before_tool_call` / `after_tool_call`, `tool_result_persist` (synchronously transform a tool result before it is written to the transcript), `message_received` / `message_sending` / `message_sent`, `session_start` / `session_end`, `gateway_start` / `gateway_stop`. Block/cancel returns are terminal and cannot be cleared by a later lower-priority handler.
- **Source:** https://docs.openclaw.ai/concepts/agent-loop (accessed 2026-12-10).
- **Tradeoff / limitation:** Hooks are an in-process extension surface with real authority; a buggy hook can block tools or corrupt persisted results. The compaction hooks can observe but not rewrite or veto compaction.
- **Relevant to rally because** rally needs extension points for policy, logging and tool-result shaping; OpenClaw's split between "observe" hooks and "decide" hooks, with explicit terminal semantics, is a useful API contract.

### OpenClaw M5 — Oversize-request degradation for a fixed-cap harness

- **Mechanism:** The Codex runtime accepts at most 1,048,576 characters of text per turn. When the request is larger, the model sees the request's start and end (keeping instructions and untrusted-content markers) with a marker in the middle. If the run may read files on the same host, the complete request is saved as an inbound attachment `current-request.txt` and the model is told to search or read it before answering; otherwise the middle is simply cut. The transcript keeps the original request and the Gateway logs `current input oversize: chars=… budget=… action=attached|cut`.
- **Source:** https://docs.openclaw.ai/concepts/agent-loop (accessed 2026-12-10).
- **Tradeoff / limitation:** The docs admit smaller models can be unreliable at finding a fact that exists only in the attachment. Head/tail truncation silently removes middle content when the attachment path is unavailable.
- **Relevant to rally because** rally targets many providers with different request-size limits; "degrade predictably, keep the full text addressable, log the decision" is the behaviour rally needs per provider rather than a hard failure.

## OpenHands Software Agent SDK

### OpenHands M1 — Four-package split with swappable workspaces

- **Mechanism:** The SDK is four Python packages: `openhands.sdk` (agent, conversation, LLM, tool system, events, workspace base classes, skills, condenser, security), `openhands.tools` (pre-built tools), `openhands.workspace` (Docker/remote workspace implementations), and `openhands.agent_server` (FastAPI + WebSocket server). The same agent code runs locally (`LocalWorkspace`), in Docker (`DockerWorkspace`), or against a remote server (`RemoteAPIWorkspace`) by swapping only the workspace object. Components are stateless and immutable, typed with Pydantic.
- **Source:** https://docs.openhands.dev/sdk/arch/overview and https://github.com/OpenHands/software-agent-sdk (accessed 2026-12-10).
- **Tradeoff / limitation:** More packages and an explicit client/server contract mean more setup; the SDK is the source of truth while applications live in separate repos, so version compatibility across SDK, server and clients must be managed.
- **Relevant to rally because** rally's TUI, local server and Connect relay already imply multiple deployment shapes; a workspace abstraction that lets the same agent run local, sandboxed or remote is exactly the boundary rally needs to keep its core harness independent of where it executes.

### OpenHands M2 — Condenser: rolling-window summarization as an event

- **Mechanism:** `CondenserBase` defines a `condense(view)` contract. `RollingCondenser` triggers when the event count exceeds `max_size` (default 120), keeps the first `keep_first` events (default 4), keeps the most recent events, and summarizes the middle with `LLMSummarizingCondenser` (often a cheaper model). The output is not a mutated history but a **`Condensation` event** carrying `forgotten_event_ids`, the `summary`, and a `summary_offset`. The agent appends it to the event log and ends the step; the next `View.from_events()` filters forgotten events and inserts the summary. Condensation can also be requested manually by a `CondensationRequest` event after an LLM context-window error. `PipelineCondenser` chains stages (e.g. drop old events → summarize → truncate).
- **Source:** https://docs.openhands.dev/sdk/arch/condenser (accessed 2026-12-10).
- **Tradeoff / limitation:** Summary quality bounds what survives; a threshold in *event count* is only a proxy for tokens; each condensation is an extra model call and one extra step; the head is preserved verbatim, which can be wasteful if the head is not just the system prompt.
- **Relevant to rally because** making compaction a first-class, persisted **event** (rather than an in-place edit) preserves auditability and replay, which matches rally's event-sourced backend and its SQLite store.

### OpenHands M3 — Event-sourced conversation view

- **Mechanism:** Everything in a conversation is a typed event (action, observation, user message, state update, condensation, etc.) appended to a log. The `View` is a derived, LLM-ready projection: `View.from_events()` applies condensation semantics (filters forgotten ids, inserts summaries) and `events_to_messages()` converts to provider messages. LLM input is therefore always a pure function of the event log plus condensations.
- **Source:** https://docs.openhands.dev/sdk/arch/overview and https://docs.openhands.dev/sdk/arch/condenser (accessed 2026-12-10).
- **Tradeoff / limitation:** The log grows without bound unless events are pruned or stored off-context; deriving a view on every step costs CPU and must stay deterministic; event schema evolution needs migration care.
- **Relevant to rally because** rally already stores sessions and events in SQLite; a strict "append events, derive the prompt" split is what makes replay, branching and compaction explainable after the fact.

### OpenHands M4 — Security as a pre-execution gate

- **Mechanism:** A dedicated `Security` component performs action risk assessment and validation before execution, as part of the SDK rather than of each tool.
- **Source:** https://docs.openhands.dev/sdk/arch/overview (accessed 2026-12-10).
- **Tradeoff / limitation:** Risk classification can be wrong in both directions (false allow is dangerous, false block is annoying); the doc only states the component exists, not its policy details.
- **Relevant to rally because** rally executes shell tools on the user's machine; centralizing "assess then allow" in the harness, instead of duplicating checks inside every tool, is the same separation rally needs for approvals.

### OpenHands M5 — Action / Observation / Executor tool contract

- **Mechanism:** Tools are built from a typed action, a typed observation, and an executor, with validation, error handling and security built in; MCP servers plug into the same tool system. Tools run alongside the agent in whatever environment the workspace configured (local, container or remote), not "through" the workspace API.
- **Source:** https://docs.openhands.dev/sdk/arch/overview (accessed 2026-12-10).
- **Tradeoff / limitation:** The typed schema is boilerplate per tool and must be kept in sync with the executor; the docs point at source code as the source of truth for the tool list.
- **Relevant to rally because** rally's tools (shell, read, edit, grep, MCP) benefit from one uniform action/observation contract so that permissions, logging and replay work identically for built-in and MCP tools.

## Amp

### Amp M1 — Task subagents with their own context window and compaction

- **Mechanism:** Amp delegates focused work via a **Task** tool. Each Task subagent runs in its own context window, on the same model and reasoning effort as the thread that started it, with skills for read-only roles (search the workspace, research another repository/dependency, review a change, plan work). A second subagent, **Read Thread**, reads and summarizes other Amp threads. Subagents are isolated: they cannot talk to each other, the user cannot guide them directly, and they start from the instructions the main agent gives them rather than the full conversation. Only the final summary returns to the main agent. The main agent can give an existing Task subagent another task: it keeps its earlier context, and if it is still working the new task arrives as extra instructions. When a Task subagent's context fills, Amp compacts it like a thread so it can keep taking tasks.
- **Source:** https://ampcode.com/docs/models-and-subagents and https://ampcode.com/docs/tools (accessed 2026-12-10).
- **Tradeoff / limitation:** The parent gets only the summary; details are lost. The subagent inherits the parent's model, so there is no per-subtask model specialization unless a plugin defines it. Isolation also means duplicated exploration when subagents are not given disjoint briefs.
- **Relevant to rally because** rally dispatches subagents too; "resume the same subagent with its context" and "compact a subagent so it can keep working" are two lifecycle behaviours rally's subagent support should decide explicitly.

### Amp M2 — System models for non-agent work

- **Mechanism:** Besides the main agent model, Amp routes supporting jobs to smaller/specialist models: analyzing images, PDFs, audio and video; generating or editing images; naming threads; and **compacting the context of long conversations**. The user picks the main model and effort; the rest is routed.
- **Source:** https://ampcode.com/docs/models-and-subagents (accessed 2026-12-10).
- **Tradeoff / limitation:** More models to configure and authenticate, and quality depends on the router's choices; a bad compaction model degrades every long session.
- **Relevant to rally because** rally is explicitly multi-provider and lets the user switch models per session; separating "reasoning model" from "utility model" (compaction, titles, vision) is how a harness keeps cost down without weakening the main loop.

### Amp M3 — Orbs: a machine per thread

- **Mechanism:** An **orb** is a machine Amp creates per thread with the code, tools and plugins already set up. A prompt can be sent, the laptop closed, and the agent keeps working; threads are followed up from CLI, web or mobile apps.
- **Source:** https://ampcode.com/docs (accessed 2026-12-10).
- **Tradeoff / limitation:** Remote execution costs money and adds lifecycle concerns (machine state, secrets, sync with the local checkout); it is not the same as a local sandbox.
- **Relevant to rally because** rally's Connect relay already reaches other machines; "session runs on a remote machine, client watches" is the same product shape, so the orb's thread-centric lifecycle is worth comparing with rally's session model.

### Amp M4 — Approval-free tools with policy via plugins

- **Mechanism:** Amp does not ask for approval before running tools by default. Control is delegated to a custom plugin (e.g. a permissions plugin), which workspace admins can distribute as a global workspace plugin. Built-in tools are discoverable via `amp tools list`.
- **Source:** https://ampcode.com/docs/tools (accessed 2026-12-10).
- **Tradeoff / limitation:** The default is high trust; the docs warn about untrusted repositories and MCP servers, and recommend an isolated environment for untrusted work. Policy is opt-in, so nothing protects a user who does not install one.
- **Relevant to rally because** rally must choose its own default; Amp's split of "fast default, policy as a plugin" is one end of the spectrum, and rally's permission rules are the other.

## Pi

### Pi M1 — A deliberately minimal harness: four tools and no built-in subagents

- **Mechanism:** Pi stays close to the core loop: four tools (`read`, `write`, `edit`, `bash`), short instructions, and no built-in subagents (Pi "skips features like sub-agents and plan mode"). Its packages separate concerns: `pi-ai` (unified multi-provider LLM API), `pi-agent-core` (agent runtime with tool calling and state), `pi-coding-agent` (CLI), `pi-tui` (differential-rendering terminal UI), `pi-durable` (durable conversation/task/document runtime), plus telemetry.
- **Source:** https://github.com/earendil-works/pi (accessed 2026-12-10); tool count independently analyzed in HarnessTax §2 (arXiv:2612.05657).
- **Tradeoff / limitation:** Minimalism pushes workflow features onto extensions and packages; in HarnessTax, Pi lost some runs to hung commands and request-size caps because it lacks default timeouts and stricter image resizing (the paper's own observation about its defaults, not a user report).
- **Relevant to rally because** rally's central question is how much harness to have; Pi is the existence proof that a four-tool loop is competitive on the cost–success frontier.

### Pi M2 — Session as a tree, not a list

- **Mechanism:** Persistent sessions are JSONL files. Each entry has an ID and a parent reference, forming a tree; the active branch is the path ending at the current entry and supplies the history for the next model request. Continuing from an earlier entry creates another branch in the same file; forking and cloning copy selected history into a new session file.
- **Source:** https://pi.dev/docs/latest/how-pi-works (accessed 2026-12-10).
- **Tradeoff / limitation:** A tree needs a UI and mental model for switching branches, and the file keeps every branch (no automatic pruning). Reconstructing context from a branch costs work every request.
- **Relevant to rally because** rally stores sessions in SQLite; modelling messages as a parent-linked tree rather than a flat log makes branching, rewind and "continue from here" natural, and it composes with compaction entries.

### Pi M3 — Compaction as a summary entry in the tree

- **Mechanism:** Compaction inserts a **summary entry** into the session tree. Subsequent model requests replace older messages with that summary, while the original entries remain in the tree untouched.
- **Source:** https://pi.dev/docs/latest/how-pi-works (accessed 2026-12-10).
- **Tradeoff / limitation:** Non-destructive compaction keeps history for audit but grows storage; the model sees only the summary, so lost detail must be recoverable another way.
- **Relevant to rally because** it is the simplest correct implementation of "compaction changes the view, not the record" and is a good baseline against OpenHands' Condensation event and OpenClaw's checkpoint.

### Pi M4 — Extensions, skills and prompt templates as first-class customization

- **Mechanism:** Extensions are TypeScript modules loaded **into the Pi process**; their factory functions register tools, commands, shortcuts, providers, event handlers, renderers and terminal UI. Skills provide on-demand instructions and supporting files (full skill instructions are loaded only when needed); prompt templates expand editor input before it becomes a user message; themes change colors; packages distribute all of these via npm or git.
- **Source:** https://pi.dev/docs/latest/how-pi-works and https://github.com/earendil-works/pi (accessed 2026-12-10).
- **Tradeoff / limitation:** Extensions run with full process privileges and are not sandboxed; the README warns that project trust controls which resources load but does not sandbox tool calls.
- **Relevant to rally because** rally already has plugins and MCP; Pi's in-process extension model is the least restrictive design, useful as a contrast with rally's safer, permissioned plugin surface.

### Pi M5 — No built-in permission system; trust plus containerization

- **Mechanism:** Pi "does not include a built-in permission system for restricting filesystem, process, network, or credential access" and runs with the permissions of the launching user. Project trust is resolved before loading project settings and resources, but it is not a sandbox. For isolation the docs offer three patterns: the Gondolin extension (keep `pi` and auth on the host, route built-in tools and `!` commands into a local Linux micro-VM), plain Docker, or OpenShell (policy-controlled sandbox).
- **Source:** https://github.com/earendil-works/pi and https://pi.dev/docs/latest/how-pi-works (accessed 2026-12-10).
- **Tradeoff / limitation:** Isolation is the user's responsibility, delegated to a container or VM; tool calls inside the process are unrestricted.
- **Relevant to rally because** rally runs shell tools on the user's machine, so Pi's honest "trust is not a sandbox" framing is a reminder to keep rally's approval layer separate from its sandbox story.

## Cline

### Cline M1 — Plan / Act mode split with human-in-the-loop approval

- **Mechanism:** A toggle between **Plan** mode (explore, ask clarifying questions, lay out a strategy) and **Act** mode (execute the plan). Every file edit and terminal command requires approval by default; auto-approve can be toggled for autonomous runs.
- **Source:** https://github.com/cline/cline (accessed 2026-12-10).
- **Tradeoff / limitation:** Approval per action is safe but slow and attention-hungry; auto-approve removes the check. Plan mode can produce a plan the user then edits, but it is still the same agent.
- **Relevant to rally because** rally's TUI already has interactive modes and permissions; Cline's explicit phase split is a simple way to separate "understand" from "mutate" without a second agent.

### Cline M2 — Checkpoints for every change

- **Mechanism:** All changes made by the agent are tracked with **checkpoints**, so the user can review, modify or revert the agent's work (diffs in the IDE; undo from the checkpoint history).
- **Source:** https://github.com/cline/cline (accessed 2026-12-10).
- **Tradeoff / limitation:** Checkpoint storage costs space and only covers what the harness tracked; external side effects (commands that changed state outside the workspace) are not undone by a checkpoint.
- **Relevant to rally because** rally's git helpers and session storage can support a checkpoint per turn; the important design detail is that a checkpoint is a diff plus metadata, not a copy of the whole workspace.

### Cline M3 — Rules and skills as scoped context

- **Mechanism:** Project rules live in `.clinerules` files and are picked up automatically by the CLI, VS Code extension and JetBrains plugin; **skills** let the model load specific rules only when needed. The same project conventions therefore apply across all surfaces.
- **Source:** https://github.com/cline/cline (accessed 2026-12-10).
- **Tradeoff / limitation:** Rules are static text that can go stale; skills depend on the model deciding to load them. There is no enforcement unless a hook or tool backs the rule.
- **Relevant to rally because** rally's `AGENTS.md`/`opencode`-compatible config discovery plays the same role; Cline's split between always-on rules and on-demand skills is a useful distinction for keeping rally's prompt small.

### Cline M4 — SDK as the same harness, split into stateless loop and runtime

- **Mechanism:** `@cline/sdk` re-exports `@cline/core` (Node runtime: sessions, built-in tools, persistence, hub support, automation), `@cline/agents` (browser-compatible **stateless agent execution loop**), `@cline/llms` (provider gateway and model catalogs) and `@cline/shared` (types, schemas, tool helpers, hooks, storage helpers). The same harness powers the CLI, desktop app, VS Code and JetBrains. An `Agent` is constructed with provider/model/key and a `maxIterations` bound, emits typed events (`assistant-text-delta`, …) and runs a prompt with `agent.run(...)`.
- **Source:** https://docs.cline.bot/cline-sdk/overview and https://github.com/cline/cline (accessed 2026-12-10).
- **Tradeoff / limitation:** The stateless loop needs the surrounding runtime for persistence and tools, so "stateless" is only true of one package; plugin hooks and the model gateway are separate contracts that must stay compatible.
- **Relevant to rally because** rally wants the same split: a pure loop over messages and tools, a runtime that owns sessions/storage, and a provider gateway. Cline's package boundaries are a working example.

### Cline M5 — Multi-agent teams with persisted team state

- **Mechanism:** A coordinator agent breaks work into subtasks and delegates to specialist agents, each with its own tools and context. Team state persists across sessions, so work can resume later. Teams are started from the CLI with a team name and a prompt.
- **Source:** https://github.com/cline/cline (accessed 2026-12-10).
- **Tradeoff / limitation:** The README describes the feature but not its coordination protocol; more agents mean more tokens and a harder-to-audit trace.
- **Relevant to rally because** rally's main session already orchestrates subagents; persisting team state across sessions is the difference between "delegate in one turn" and "resume a team tomorrow".

## Gemini CLI

### Gemini CLI M1 — CLI/core split with a tool registry in the core

- **Mechanism:** Two main packages. `packages/cli` handles input, history, rendering, themes and configuration; `packages/core` is the backend: the API client for Gemini, prompt construction and management, tool registration and execution, conversation/session state, and server-side configuration. Tools are individual modules under `packages/core/src/tools/`. A typical turn: CLI sends input to core → core builds a prompt (history + tool definitions) → API responds, possibly with a tool call → core executes the tool (asking the user first if it can modify the filesystem or run shell commands; read-only operations may proceed without confirmation) → result goes back to the API → final response returns to the CLI for display.
- **Source:** https://google-gemini.github.io/gemini-cli/docs/architecture.html (accessed 2026-12-10).
- **Tradeoff / limitation:** The split adds an interface between frontend and backend but enables other frontends; the confirmation policy is per tool and can be coarse.
- **Relevant to rally because** rally's TUI and server already separate presentation from execution; Gemini CLI's "core owns the loop and the tool registry" is the boundary rally should keep when it adds new frontends.

### Gemini CLI M2 — Subagents as tools with isolated context and recursion protection

- **Mechanism:** A subagent is exposed to the main agent as a **tool of the same name**; when the main agent calls it, the task is delegated. Each subagent has its own system prompt/persona, a restricted or specialized tool set (glob `*`, `mcp_*`, `mcp_server_*`), an independent context loop, and its own model (default `inherit`), temperature, `max_turns` (default 30) and `timeout_mins` (default 10). Custom agents are Markdown files with YAML frontmatter in `.gemini/agents/*.md` (project) or `~/.gemini/agents/*.md` (user); the body is the system prompt. Subagents **cannot call other subagents**, even with a `*` tool wildcard, to prevent infinite loops. Inline MCP servers can be scoped to one subagent via `mcpServers` in its frontmatter.
- **Source:** https://github.com/google-gemini/gemini-cli/blob/main/docs/core/subagents.md (accessed 2026-12-10).
- **Tradeoff / limitation:** Every subagent is another full loop with its own tokens and latency; recursion protection forbids hierarchical decomposition beyond one level; tool inheritance when `tools` is omitted can grant more than intended.
- **Relevant to rally because** rally's subagent support needs the same three decisions: what context the child gets, what tools it may use, and whether it can spawn children. Gemini CLI's explicit defaults (30 turns, 10 minutes, one level) are a sane baseline.

### Gemini CLI M3 — Synchronous hooks at every loop stage

- **Mechanism:** Hooks are scripts/programs executed at fixed points, **synchronously**: the CLI waits for all matching hooks before continuing. Eleven events: `SessionStart`, `SessionEnd`, `BeforeAgent`, `AfterAgent`, `BeforeModel`, `AfterModel`, `BeforeToolSelection`, `BeforeTool`, `AfterTool`, `PreCompress`, `Notification`. They can add context, block a turn/tool, rewrite arguments, filter tools, redact model output, mock responses, or force a retry. Communication is stdin/stdout JSON; stdout must be pure JSON (pollution makes the CLI default to "Allow" and treat the output as a system message); exit code 0 = success, 2 = hard block (`stderr` is the reason), anything else = warning and continue. Config merges project → user → system → extensions, and project hooks are fingerprinted so a changed hook is treated as new and untrusted.
- **Source:** https://github.com/google-gemini/gemini-cli/blob/main/docs/hooks/index.md (accessed 2026-12-10).
- **Tradeoff / limitation:** Arbitrary code runs with user privileges; hooks add latency to every step; the fail-open default on malformed output is a deliberate but risky choice.
- **Relevant to rally because** rally needs policy and observability seams without forking the loop; Gemini CLI's event list is a near-complete menu of where such seams belong, and its exit-code contract is directly reusable.

### Gemini CLI M4 — Policy engine scoped per subagent

- **Mechanism:** A TOML policy engine (`policy.toml`) with `[[rules]]` blocks: `toolName`, `decision` (allow/deny), `commandPrefix`, and an optional `subagent` field so a rule only applies when a named subagent is executing. Subagents are treated as virtual tool names for matching. Rules without `subagent` apply universally. Approval modes and per-agent policies layer on top.
- **Source:** https://github.com/google-gemini/gemini-cli/blob/main/docs/core/subagents.md and .../docs/hooks/index.md (accessed 2026-12-10).
- **Tradeoff / limitation:** TOML policy is powerful but another config language to maintain; matching by name/prefix can be circumvented by commands that resolve to the same action differently.
- **Relevant to rally because** rally's permission rules need to distinguish "the main agent may push" from "a review subagent may push"; scoping policy to the executing agent is the missing dimension in many simple allow/deny systems.

## mini-SWE-agent

### mini-SWE-agent M1 — One tool, one loop, ~100 lines

- **Mechanism:** The core agent is ~100 lines of Python (plus ~100 for environment, model and script). It is radically simple: a ReAct-style loop with a **single shell tool**; the agent reasons briefly then acts via exactly one tool call per turn. Models are reached through a thin adapter (litellm, OpenRouter, Portkey, …), and environments are pluggable (local, Docker/Podman, Singularity/Apptainer, Bubblewrap, SWE-ReX Docker, Contree, Modal).
- **Source:** https://mini-swe-agent.com/latest/ and https://github.com/SWE-agent/mini-swe-agent (accessed 2026-12-10).
- **Tradeoff / limitation:** Minimalism means no structured tool schemas, no built-in subagents, no rich editing primitives; everything is text through bash, and reliability depends on the model parsing and emitting the expected format.
- **Relevant to rally because** it is the strongest argument that harness complexity must justify itself; rally can keep a rich TUI/backend while keeping the *model-facing* surface small.

### mini-SWE-agent M2 — Exceptions as the agent control flow

- **Mechanism:** `DefaultAgent.run` loops `step()`, and `step()` is `execute_actions(query())`. Exceptional conditions are exceptions inheriting from `InterruptAgentFlow`, each carrying messages that get appended to the trajectory: `Submitted` (task finished, detected when command output starts with the magic string `COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT`), `LimitsExceeded` (cost or step limit), `FormatError` (unparseable LM output), `TimeoutError` (action took too long), `UserInterruption`. The run loop catches them, appends the messages, and stops only when the last message has `role == "exit"`.
- **Source:** https://mini-swe-agent.com/latest/advanced/control_flow/ (accessed 2026-12-10).
- **Tradeoff / limitation:** Exception-driven flow is compact and extensible by subclassing but hides control flow from a casual reader; the finish condition is a magic string in shell output, which is model- and formatting-dependent.
- **Relevant to rally because** it shows a clean separation between "the loop" and "why the loop stopped", where every stop reason is recorded in the trajectory. rally's run state should likewise be a small set of explicit terminal reasons, not ad-hoc flags.

### mini-SWE-agent M3 — Environment and model as swappable adapters

- **Mechanism:** `Environment.execute(action)` is the only thing the agent knows about the world; implementations range from `LocalEnvironment` to Docker, Singularity, Bubblewrap, SWE-ReX and Modal. `Model.query(messages)` is the only thing it knows about the model; adapters cover LiteLLM, OpenRouter, Requesty, Portkey and response/tool-call variants. The same agent code runs on a laptop or in a benchmark sandbox.
- **Source:** https://mini-swe-agent.com/latest/advanced/control_flow/ and https://mini-swe-agent.com/latest/ (accessed 2026-12-10).
- **Tradeoff / limitation:** The lowest-common-denominator interface (text in, text out) loses provider-native features (structured tool calling, multimodal content) unless an adapter specifically adds them.
- **Relevant to rally because** rally supports many providers and multiple execution locations (local, server, remote via Connect); keeping the agent core ignorant of both is what makes that matrix tractable.

### mini-SWE-agent M4 — Cost and step limits enforced in the query path

- **Mechanism:** `Agent.query()` performs the model call **and checks cost/step limits** before returning, raising `LimitsExceeded` when a budget is hit; the exception message is added to the trajectory and the run ends.
- **Source:** https://mini-swe-agent.com/latest/advanced/control_flow/ (accessed 2026-12-10).
- **Tradeoff / limitation:** A hard limit can truncate a run that was about to finish; limits are per-run, and the agent has no chance to negotiate a larger budget.
- **Relevant to rally because** every autonomous loop needs a budget: rally should enforce token/step/time limits in the loop itself, not only in the UI, and record the limit event in the session.

### mini-SWE-agent M5 — Benchmark role: the minimal baseline

- **Mechanism:** The project reports **>74% on SWE-bench Verified** with the minimal agent (project-reported on its documentation site). Its authors are the SWE-bench/SWE-agent team, and it is used to generate predictions in the SWE-bench harness (`swebench infer ... -m gpt-5` is documented as using mini-SWE-agent).
- **Source:** https://mini-swe-agent.com/latest/ (accessed 2026-12-10); SWE-bench README (`swebench infer`).
- **Tradeoff / limitation:** The score is the project's own claim; it was not independently reproduced here, and a SWE-bench score is a model + agent + harness result that depends on the model, retries and scaffold, so it is not a property of the harness alone.
- **Relevant to rally because** it is the honest baseline any rally benchmark effort should include: if a 100-line loop is competitive, any extra rally machinery must show a measurable gain. This is not rally's result and must never be quoted as one.

## Factory Droid

Official source found: `docs.factory.com` (Factory's documentation).

### Factory Droid M1 — Custom droids as Markdown subagents with enforced tool policy

- **Mechanism:** A custom droid is a Markdown file with YAML frontmatter in `<repo>/.factory/droids/` (project) or `~/.factory/droids/` (personal), exposed through the **Task** tool as a `subagent_type`. Fields: `name` (required, `^[a-z0-9-_]+$`), `description`, `model` (`inherit` by default or a public model ID / `custom:` BYOK ID), `reasoningEffort`, `tools` (omit = all; a category such as `read-only`; or an array of tool IDs), and `mcpServers`. The body is the system prompt and cannot be empty. Every invocation runs in a **fresh context window**; built-in droids `worker` (all tools) and `explorer` (read-only) ship by default. A subagent cannot spawn subagents, and `AskUser` is disabled for it.
- **Source:** https://docs.factory.com/harness/subagents (accessed 2026-12-10).
- **Tradeoff / limitation:** Fresh context means the parent must write a complete brief; a single return value means detail is lost; per-droid model pins can silently fall back if the model is blocked.
- **Relevant to rally because** rally's subagent invocation takes a task brief and returns a result; Factory's frontmatter schema (model, effort, tools, MCP servers) is a concrete, file-based contract rally could mirror.

### Factory Droid M2 — Tool policy validated at load time

- **Mechanism:** `DroidValidator` checks every droid definition when it loads. Three rules are enforced: `TodoWrite` and `Skill` are always included (not counted); `ExitSpecMode` and `GenerateDroid` cannot be enabled; the literal `tools: all` is rejected (omit the field instead). Unknown models, unknown or forbidden tools produce errors; missing description or duplicate tools produce warnings. Equivalently named project and personal droids: project wins.
- **Source:** https://docs.factory.com/harness/subagents (accessed 2026-12-10).
- **Tradeoff / limitation:** Strict validation prevents a broken subagent from running with unintended powers but rejects otherwise reasonable configs; the always-on tools are not optional.
- **Relevant to rally because** permission configuration is code: rally should validate agent definitions before use and fail closed, rather than discovering an invalid tool name at call time.

### Factory Droid M3 — Autonomy levels inherited and clamped

- **Mechanism:** Both the main session and subagents run at an autonomy level (`Off`, `Low`, `Medium`, `High`). Subagents default to `inherit`, can be set to another level, and are always clamped to the organization's **Maximum Autonomy Level**; `read-only` droids never run above Low. In Spec Mode subagents are restricted to read-only operations and low-risk shell commands. On `resume`, autonomy is re-resolved from current settings.
- **Source:** https://docs.factory.com/harness/subagents (accessed 2026-12-10).
- **Tradeoff / limitation:** A coarse four-level scale cannot express fine-grained rules, and the enterprise cap can make a user's chosen level silently different from what they see.
- **Relevant to rally because** rally has permission rules per tool; layering a coarse "autonomy level" on top, clamped by policy, gives a simple mental model for the user without weakening the fine-grained rules underneath.

### Factory Droid M4 — Foreground/background Task with resume and parallel dispatch

- **Mechanism:** A direct Task call starts a subagent in the **background** by default and returns a `task_id`; the report arrives automatically later. `TaskOutput` reads a background task (`block=false` to poll, `block=true` to wait), `TaskStop` stops it. In a Mission worker session the same call runs in the foreground. `resume` takes the subagent's earlier session ID to send a follow-up with its prior context. Issuing several Task calls in one assistant message runs subagents concurrently.
- **Source:** https://docs.factory.com/harness/subagents (accessed 2026-12-10).
- **Tradeoff / limitation:** Background results can arrive after the parent has moved on, and `droid exec` can exit without them if a subagent stalls; closing the session stops the subagent.
- **Relevant to rally because** rally's main session orchestrates subagents; "fire, keep working, collect later" plus "resume with context" is more capable than a purely synchronous call, and the lifecycle rules (what happens on exit or close) are the part that needs designing.

### Factory Droid M5 — Model selection precedence

- **Mechanism:** For each subagent, model resolution is: (1) the droid's pinned `model`; (2) complexity-to-model routing when the parent passes a `complexity` tier (`light`, `medium`, `heavy`) and the droid is `inherit`; (3) the parent session's active model and effort; (4) if a pin is unavailable (org policy or missing BYOK), a configured `modelFallbacks` entry, otherwise Task errors without starting.
- **Source:** https://docs.factory.com/harness/subagents (accessed 2026-12-10).
- **Tradeoff / limitation:** Four-level precedence is powerful but hard to predict; users can be surprised by which model actually ran.
- **Relevant to rally because** rally lets the user switch models per session and dispatch subagents on other models; an explicit, documented precedence order (pin → tier → inherit → fallback) prevents silent surprises.

---

# Part 3 — What this track suggests for rally

These are readings of the evidence above, not rally benchmark results.

1. **Harness work is mostly cost work.** HarnessTax found cost differences across harnesses in 51/72 comparisons and success differences in 2/72. rally should treat context economy (tool definitions, re-sent history, output caps) as a first-class engineering target and measure it per task.
2. **Small tool surfaces are competitive.** Pi, with four tools, was on the Pareto frontier on all four benchmarks. rally can afford a rich UI while keeping the model-facing tool set small.
3. **Subagents are a cost multiplier, not a free capability.** Anthropic reports ~15× chat tokens for multi-agent systems; HarnessTax measured 3.0× cost for Codex subagents on TB2 with no success gain. rally should make delegation explicit, budgeted, and measured.
4. **Compaction is a tuning knob with real failure modes.** OpenClaw's checkpoint schema, OpenHands' Condensation event and Pi's summary entry are three implementations of the same idea; HarnessTax found that aggressive compaction lowered success while moderate compaction raised cost. rally should make the policy configurable and log when compaction happened.
5. **Model independence is supported by the evidence.** HarnessTax found models competitive outside their provider's harness, often cheaper. This matches rally's multi-provider premise.
6. **Durable handoff beats a bigger window.** Anthropic's progress file + git log + feature list, OpenAI's docs-as-system-of-record, and OpenClaw's checkpoint all agree that continuity should live in artifacts outside the model's context.
7. **Evaluate as a pair.** SWE-bench and Terminal-Bench scores are properties of a model+harness+adapter combination. Any rally number must state the model, the rally commit, the dataset version and the adapter, and must never be compared to another harness's number as if it were the same thing.
