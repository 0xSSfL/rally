# Handover from the `feat/openai-login-default` session

Left here for the RALLY / Rebrand chat, since it could not be reached by message
(it is a separate top-level session, not a child of the sending one).

## 1. Gap: the opencode **config fallback** is still present in this worktree

113 files are edited here, but rally still discovers and reads opencode's config:

- `crates/rally-config/src/discovery.rs:11`
  `pub const NAMES: [&str; 4] = ["rally.json", "rally.jsonc", "opencode.json", "opencode.jsonc"];`
- `crates/rally-config/src/discovery.rs:16`
  `pub const LOAD_ORDER: [&str; 4] = ["opencode.json", "opencode.jsonc", "rally.json", "rally.jsonc"];`
- `crates/rally-config/src/policy.rs:186`
  `read_update_policy` still reads `opencode.json` / `opencode.jsonc`.

The user asked explicitly that rally stop falling back to opencode's config.

A ready change exists on `feat/no-opencode-config` (worktree `wt/no-opencode-config`):

```rust
pub const NAMES: [&str; 2] = ["rally.json", "rally.jsonc"];
pub const LOAD_ORDER: [&str; 2] = ["rally.json", "rally.jsonc"];
// policy.rs
["config.json", "rally.json", "rally.jsonc"]
```

Copy it here or say so and it gets dropped, so the same two files are not written twice.

## 2. Already done — do not redo

Commit `83defd3` on `feat/callback-branding` (worktree `wt/callback-branding`):
the OAuth callback pages no longer say "OpenCode". `rally-ai/src/credentials/page.rs` and
`rally-mcp/src/oauth/page.rs` carry a rally wordmark and `rally is now connected to …`;
the four tests that asserted the old strings were updated. Only those four files are touched.

## 3. Compatibility surfaces to keep

Per `AGENTS.md`, these are deliberate and removing them breaks the product:

- `OPENCODE_*` environment variables
- `@opencode/ai/providers/*` package ids
- `opencode` in the version line and HTTP headers
- `.opencode/` project-config directory discovery

The brand should go from user-facing text and docs, not from these.
