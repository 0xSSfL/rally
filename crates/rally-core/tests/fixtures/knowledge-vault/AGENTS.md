---
type: index
source: fixture
tags: [agents-md, index]
---

# Work vault (synthetic fixture)

A hand-made vault layout for HO-41's tests. It mirrors the structure a real Work
vault has — `AGENTS.md`, `REPOS.md`, a project index, `wiki/`, `decisions/`,
`logs/`, `templates/` — without copying any real note. Every string below is
invented for the fixture.

The vault's own rules (the prose a human reads) follow the frontmatter; the
schema adds the frontmatter above ground rules and nothing to them.

Nothing in this tree is read at runtime by `rally run`; only
`crates/rally-core/tests/knowledge_vault.rs` reads it.
