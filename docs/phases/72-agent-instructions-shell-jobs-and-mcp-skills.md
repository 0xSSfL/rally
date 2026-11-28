# Phase 72 — agent instructions, scheduled shell jobs and MCP skills

Three related upstream features landed together in one batch:

1. **Agent instructions** (#63669 `30ef864fe7`, `<system-update>` wrapping #65034): an agent can carry
   `instructions` as a string or `{selected, unselected}` texts. They are added to the default prompt
   while the agent is selected (they do not replace `system`), and switching away sends the
   `unselected` text once. Plan mode now uses these instead of fixed reminders. The default permission
   `skill *@sha256:* → ask` makes a versioned MCP skill approved per version.
2. **Scheduled shell jobs** (#65186 `b7f0b90dc0`, #65217 `0f0d168877`, #65626 `e1fb08afc5`, #66422
   `6e01a86973`): an automation action `{ type: "shell", command }` runs a fixed command with no model
   call. Approval is asked once at creation, runs are unattended, each run records exit code and
   output, failed runs never pause the automation, and a timed-out command is stopped rather than
   moved to the background.
3. **Skills from MCP servers** (#66201 `df79010bc6`, #66244 `7bfda96047`, #66210 `4aa115738a`,
   #66220 `1f5856d7a5`, #66731 `32e5583491`): servers that offer skills are discovered behind the
   `mcp_skills` flag, merged into the session skill list, approved once per version, addressed by
   URI, and loaded lazily; a server offering skills drops its generic instruction summary.

## What changed

- **Config**: `AgentInstructions` decode/serialize on `Agent` and `AGENT_FIELDS`; `AgentState.instructions`
  in the fold; `SkillSource::Mcp`; the `mcp_skills` flag.
- **Core**: `agent.rs` carries instructions and the versioned-skill permission; `instructions.rs` renders
  initial/changed/removed instruction texts in `<system-update>` tags; `runner.rs` puts the agent source
  in the prompt baseline, discovers MCP skills and forwards `SkillsChanged` to `skill.updated`;
  `plan.rs` no longer duplicates instruction delivery; `location.rs` converts config↔core instruction
  shapes; `prompt.rs` adds the tag helper; `skill_discovery.rs` holds the MCP entry/version helpers;
  `skills.rs` merges listed and URI-confirmed MCP skills; `mcp.rs` sets the handshake gate.
- **Automations** (`rally-core/src/automation/**`): shell action encoding, one-time approval, a direct
  `ShellService` runner with no model/tool call, exit/output recording, timeout-stop, and a narrow
  missing-tool skip for code actions.
- **MCP** (`rally-mcp/src/**`): `skills/list`, `skills/get` and `resources/read` support, `SkillsChanged`
  events, and the `io.modelcontextprotocol/skills` extension declaration gated by the flag.
- **Tools**: the `skill` tool confirms unlisted skills through the host and loads them lazily; the `read`
  tool returns MCP skill file contents instead of an empty placeholder.
- **Wire**: `assets/openapi.json` gains `Automation.Action.Shell` and `Automation.ShellActionInput`;
  `crates/rally-server/src/generated.rs` regenerated with the corresponding Rust types.

Known caveats: the `mcp_skills` handshake gate is a process-level atomic, so a later location without
the flag still declares the extension if another enabled location was built first. The prompt asset
text still says `<system-reminder>` where upstream now says `<system-update>`; only newly generated
instruction texts use the new tag. Full #66422 (removing pause on every failed code run) is not
ported because existing automation tests depend on the current behavior.

## Tests

- `cargo test -p rally-config --test agent_instructions_decode` — 4 passed.
- `cargo test -p rally-core --lib` — 298 passed.
- `cargo test -p rally-core --test agent_instructions_render --test mcp_skills_shape --test automation_shell` — 3 + 4 + 3 passed.
- `cargo test -p rally-mcp` — all suites passed (17 + 10 + others).
- `cargo test -p rally-tools --lib` — 330 passed.
- `cargo test -p rally-backend --test automation_shell` — 1 passed (HTTP create → list → get round trip).
- `cargo check -p rally-config -p rally-core -p rally-mcp -p rally-tools -p rally-backend -p rally-server -p rally` — clean.

All runs used `CARGO_BUILD_JOBS=2` and `TMPDIR=/var/tmp/rally-tmp`.
