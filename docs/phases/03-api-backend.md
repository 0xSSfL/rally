# Phase 3 — API backend (OpenAI-compatible)

**Done.**

- `src/api.rs`: `stream_chat` — POST `{base_url}/chat/completions`, SSE
  streaming (`data:` parsing, `[DONE]`, SSE error extraction), non-SSE JSON
  fallback, bearer auth from env.
- API sessions in the app: composer chat (`› text` + Enter), log of
  user/assistant messages, status Running/Idle/Failed.
- API key read from environment (`api_key_env`) — rally never stores keys.
