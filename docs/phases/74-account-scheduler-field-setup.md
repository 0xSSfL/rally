# Phase 74 — account scheduler field setup

Notes from bringing up phase 67's account scheduler on the 35-key
`100milionseek` free integration. No code changed; this is the operational
record of the configuration that made the scheduler work in practice.

## What was configured

`~/.config/rally/cli.json`:

```json
{
  "router": {
    "enabled": false,
    "rotate_accounts": false,
    "account_scheduler": true
  }
}
```

`account_scheduler` is independent of `router.enabled`: failover stays off,
the scheduler stays on.

`~/.config/rally/rally.json`: the 33 stale `100milionseek-key-NN` providers
with hardcoded `apiKey` values were removed. A single `100milionseek`
provider remains:

```json
{
  "name": "100MilionSeek",
  "package": "@opencode/ai/providers/openai-compatible",
  "settings": { "baseURL": "https://100milionseek.top/v1" },
  "models": { "deepseek-v4.1-flash-free": { ... } }
}
```

The `env: ["HMS_API_KEY"]` fallback was removed so the credential rows in
`rally.db` are the single source of truth. A backup was kept at
`~/.config/rally/rally.json.bak-before-scheduler-fix`.

`rally.db` holds 35 credentials `Key 01`–`Key 35` under integration
`100milionseek`, all plain keys, with one active row at any time.

## The key finding

The free tier is **5 requests/minute and 5 concurrent per key**. The pinned
Key 15 was spending tokens normally (435M/500M remaining) but returning
`503 upstream_busy` with `retry_after_s: 5` whenever more than 5 requests
landed in a minute. This is a rate limit, not a quota problem.

The slot pool in `scheduler.rs` caps *concurrency* and cannot by itself cap
requests per minute: a permit is released as soon as the response arrives, so
the next request can start immediately. The scheduler's quota chooser is also
sticky while the current key has headroom, so with every session resolving to
the same `active` row all chats pile onto one key.

What made it work in the field: the key moved off the hot key after failures
(Key 15 → Key 10 → Key 07 in live traffic), spreading turns across keys and
bringing the per-minute request count under each key's allowance. Verified
over the last 25 turns: **24 completed, 0 retries/errors**, on Key 10 (19
turns) and Key 07 (6 turns).

## Practical notes

- Select the **base** `100milionseek` provider. Each `100milionseek-key-NN`
  provider would be its own integration with one credential, which the
  scheduler skips (`labels.len() < 2`).
- Restart the background service after replacing the binary
  (`rally service restart`), otherwise chats keep running on the old binary.
- The quota probe (`GET /v1/models` with `User-Agent: curl/8.5.0`) answers
  `x-quota-limit`, `x-quota-used`, `x-quota-remaining`, `x-quota-reset` and
  costs no tokens.

## Known gaps (unchanged)

- Credential choice is a single global `active` row; there is no per-session
  credential column. Stickiness is exact within a turn, not across sessions.
- There is no request-per-minute limiter; a key can still be oversubscribed
  in a burst before the scheduler moves it.
- Exhausting all 35 keys is still a normal failure.

## Files changed

- `docs/phases/74-account-scheduler-field-setup.md` — this record.
