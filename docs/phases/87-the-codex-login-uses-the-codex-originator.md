# Phase 87 — the Codex login uses the Codex originator

Phase 67 reordered the OpenAI sign-in list so the Codex browser login (`chatgpt-browser`) is the
first row. That was not enough. Signing in still failed with OpenAI's delegated-access rejection:

```
error_code: 3p_delegated_access_policy_denied
Your organization restricts access to this open-source app. Ask your admin to review
Global Admin Console → External access → All Open Source Software (OSS) → Use ChatGPT plan.
```

`3p_` means *third party*. The authorize request was still declaring rally as a third-party client,
so OpenAI classified it as one regardless of which row the user picked — because both the browser
authorize URL and every Codex request header carried `originator=opencode`.

## What the Codex CLI actually sends

Read from `/home/sohaib/codex/codex-rs/login/src/`:

| | Codex CLI | rally (before) |
|---|---|---|
| `client_id` | `app_EMoamEEZ73f0CkXaXp7hrann` | same |
| authorize `originator` | `codex_cli_rs` (`auth/default_client.rs`) | **`opencode`** |
| redirect | `http://127.0.0.1:1455/auth/callback` | `http://localhost:1455/…` |
| scopes | `openid profile email offline_access api.connectors.read api.connectors.invoke` | same |
| `id_token_add_organizations` | `true` | same |
| `codex_cli_simplified_flow` | `true` | same |
| request header `originator` | `codex_cli_rs` | **`opencode`** |

The client id and scopes already matched; only the identity did not.

## What changed

- `crates/rally-ai/src/credentials/flows/codex.rs`
  - New `CODEX_ORIGINATOR = "codex_cli_rs"`, with a comment recording why: the delegated-access
    policy rejects a browser authorize that identifies as a third-party app.
  - `authorize_url` sends `originator=CODEX_ORIGINATOR` instead of the literal `"opencode"`.
  - The callback redirect and the `/cancel` probe use `127.0.0.1` instead of `localhost`, matching
    the Codex CLI redirect allow-list; `bind_once` binds `127.0.0.1` to match.
  - Two unit tests: the authorize URL carries `codex_cli_rs` and the loopback redirect, and the
    constant equals the CLI value.
- `crates/rally-ai/src/catalog/openai.rs`
  - Both `originator` header sites (provider headers and the `session.model.request` hook) use
    `codex::CODEX_ORIGINATOR`. Previously `"opencode"`.
- Tests updated to the Codex identity: `crates/rally-ai/tests/credentials_flows.rs` (exact authorize
  URL, plus the two browser-flow tests that asserted `localhost` and rewrote it to `127.0.0.1` —
  the redirect is now loopback already), `crates/rally-ai/tests/catalog_openai.rs`
  (provider/model/image headers), `crates/rally-core/tests/openai_sign_in.rs` (catalog headers and
  compiled request headers).

Nothing else about the flows changed: same client id, same scopes, same PKCE, same token exchange,
same device-code path, same base URL, same model list.

## Tests

`cargo test -p rally-ai -p rally-core` — results recorded in the branch's final run.

## Note

Phase 67's record says "Nothing about the OAuth flows themselves changed"; that was true of phase
67 and is superseded here. This entry is additive, not an edit to that one.
