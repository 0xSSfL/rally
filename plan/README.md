# plan/

Design notes and implementation plans. Not user-facing docs — `docs/` is that.
These are the working ideas, including the ones that were tried and abandoned.

| folder | what it is |
|---|---|
| [`control-plane/`](control-plane/README.md) | **active** — one config, many execution sites: the PC you sit at holds the providers, servers hold none and receive them per turn |
| [`factory-board/`](factory-board/README.md) | the Factory Floor board: Lead card, subagent tree, live mini window under each child (design validated, implementation planned) |
| [`subagent-idea/`](subagent-idea/README.md) | agent teams / subagent orchestration design |

A plan folder keeps its own history. The current spec is the file the folder's
`README.md` points at; earlier drafts stay in place, marked superseded at the
top, because the reasoning that led to the final shape is worth keeping and the
mistakes are worth not repeating.
