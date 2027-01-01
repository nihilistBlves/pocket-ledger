---
title: Plan - Claude API connection (phase B)
---

# Plan: Claude API connection (phase B)

- **Status:** B1 to B5 built (2027-01-01), against fake replies. B6 waits for the API credit. Choices made while building: [phase B decisions](../decisions/phase-b.md).
- **Parent plan:** [ai-insights.md](ai-insights.md), phase B.
- **API credits:** not available to the owner until about **2027-01-08**. Everything except section 7 can be built and tested before that, with no key and no cost.

## 1. Goal

One safe, metered way for the Rust core to call Claude. Every later feature (labels, reports, chat) goes through it. This phase ships **no** AI feature, only the connection, its settings screen and its limits.

## 2. What was checked

A throwaway program built with `anthropic` 0.5.0 on this PC, with fake replies and no network:

| Check | Result |
|---|---|
| Builds on Windows with Rust 1.99.1 | Yes, without extra tools. First build about 1 min. |
| HTTP stack | Same major versions of `reqwest` (0.13) and `rustls` the app already uses. |
| Typed replies | `messages().parse::<T>()` returns the parsed value; tokens are in `reply.message.usage`. |
| `max_tokens`, `refusal`, `schema_enforcement_failed` | Each gives an error in `parsed_output`, never partial data. **Usage is still present and must be recorded: those requests can cost money.** |
| Key in debug output | Redacted. |
| How the key is sent | `authorization: Bearer`. |
| `ANTHROPIC_BASE_URL` set to another host | Ignored when the key is passed to the builder explicitly. |
| **SDK default logging** | **Unsafe for this app.** The default `log` feature forwards events to the app's logger, and at `trace` level it writes full prompts and replies. With the feature off, nothing was logged. |
| No credit left | HTTP 400 with the generic type `invalid_request_error`. Only the message text tells it apart. |

Not checked, because it needs a key: real replies, real token counts, latency, and the behaviour at the workspace spend limit.

## 3. Dependency

```toml
# ledger-core
anthropic = { version = "=0.5.0", default-features = false, features = ["rustls", "schemars"] }
schemars = "1"
# dev-dependencies: the same crate with "test-util"
```

- Exact version: the SDK is a public beta and may change between releases.
- `default-features = false` is a **privacy requirement** (logging, above). A test installs a logger at `trace`, makes a fake call and fails if any prompt text appears.
- Build the client with `Client::builder().api_key(..)`, never `from_env()`.

## 4. Design

New module `ledger-core/src/ai/`:

| File | Responsibility |
|---|---|
| `client.rs` | Trait `Assistant` (list models, ping, send a request built from redacted types), the SDK implementation and a fake for tests. Nothing else imports `anthropic`. |
| `pricing.rs` | Price table per model, with the date it was checked. Cost in integer **micro-dollars**, never floats. |
| `budget.rs` | Reserve, settle and block. |
| `redact.rs` | Turns rows into the only types `client.rs` accepts. |
| `error.rs` | Closed list of error codes for the UI. No API message text crosses to the UI or the log. |

### A request, step by step

1. Check that AI is on, the feature switch is on and a key exists.
2. Build the request from **redacted types**. `client.rs` cannot receive a raw transaction, so the compiler enforces it.
3. Estimate the worst case (input estimate plus full `max_tokens`) and **reserve** it in `ai_usage`. Stop if it would pass the limit.
4. Release the database lock, then send. Use a separate guard from the bank one, so a slow reply never blocks a sync.
5. **Settle** the reservation with the real `usage`, for successful and discarded replies alike.
6. Parse, validate against local data (ids must exist) and return.

If the app closes or the connection drops mid-request, the reservation stays at its worst case. The ledger may overstate spending but never understate it.

### Request settings

| | Haiku 5.5 | Opus 5.6 |
|---|---|---|
| Use | Labels, recurring names | Reports, advice, chat |
| Effort | `low` | `medium` |
| `max_tokens` | 4,096 to 8,192 by batch size | 16,000, streamed |
| Time limit | 60 s | 5 min |
| Retries (by the app; the SDK's own are off) | 1 | 1 |

One retry only: after a timeout the first attempt may already have been billed, so the reservation covers both. Starting values, to be tuned with real calls.

### Errors shown to the owner

| Cause | Behaviour |
|---|---|
| Invalid or revoked key (401, 403) | AI is paused; Ajustes asks for a new key. |
| No credit | AI is paused until the owner retries. The app says that nothing extra was charged. |
| App limit reached | Chat asks at 10 USD; everything stops at 12 USD. |
| Busy or server error (429, 5xx) | One retry, then a later attempt. Automatic jobs fail silently. |
| No network | Local results stay on screen. |
| Refusal, cut-off or schema failure | The reply is discarded and the local result is used. |

### Storage

- **Key:** OS keyring, entry `claude-api-key`, through the existing `SecretStore`. Debug runs already use a separate service, so development never touches the real key. Backups must not contain it; a test checks that.
- **Migration `0006`** (phase A, merged, uses `0005`): `ai_usage` (time, feature, model, four token counts, reserved and final cost, outcome) and `ai_settings` (master switch, switch per feature, limits, consent date and version). No prompt or reply is stored here.

### Ajustes > Inteligencia

- Key field: paste, check, replace, delete. The UI sends the key once and can never read it back; it only learns "configured".
- Master switch (**off** by default) with a consent text, and one switch per feature.
- Month spending by feature against the limits.
- "Ver lo que se envía": the exact redacted request, before the first use of each feature.

"Check" first lists the models, which is free, and then sends one minimal Haiku request (well under 0.001 USD), because only a real request shows whether there is credit.

## 5. Work split

| Step | Needs a key | Needs the privacy decision |
|---|---|---|
| B1. ADR 0006, privacy page, README and agent rule. **Written 2027-01-01** | No | Accepted |
| B2. `pricing`, `budget`, migration `0006` | No | No |
| B3. `redact` with its tests | No | No |
| B4. `client` and errors, against the fake | No | No |
| B5. Ajustes > Inteligencia | No | Accepted |
| B6. First real calls and measurements (section 7) | **Yes** | Accepted |

Phase A is merged and B2 to B5 are **built**. None of them has sent data anywhere.

## 6. Done when

- Two simultaneous requests cannot pass the limit together (test).
- A dropped request keeps its reservation (test).
- Given fixtures full of IBANs, names, Bizum concepts and card suffixes, the serialized request contains none of them (test).
- No prompt text in the log at `trace`, and no key in logs, database or backups (tests).
- With AI off or without a key, zero requests are sent and the whole existing suite passes.

## 7. When the credit arrives (about 2027-01-08)

Owner, in this order:

1. In claude.ai, Settings > Billing > API credits: claim the credit. **Choose the Console organization with care**: only support can change it later.
2. In the Claude Console, create a workspace only for this app, with a **15 USD** monthly spend limit.
3. Leave auto-reload off and buy no credits.
4. Create an API key **in that workspace** and paste it directly into the app. Never into a chat, a file or the repository.

Then, in a work session and with a 1 USD cap for the whole test:

1. Check the key from Ajustes.
2. Send fictitious merchants to Haiku 5.5 and a fictitious month to Opus 5.6.
3. Compare the app's computed cost with the Console and correct the estimates in `ai-insights.md`.
4. Only then start phase C with real data.

## 8. Open decisions

1. ~~Accept sending redacted data to Anthropic.~~ **Accepted by the owner on 2027-01-01**, without IBANs or names of people. Scope in [ADR 0006](../adr/0006-ai-assistant-and-privacy.md).
2. Confirm the limits: notice at 10, stop at 12, workspace limit at 15 USD.
