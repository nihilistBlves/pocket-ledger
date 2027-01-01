---
title: Plan - audit fixes and AI insights
---

# Plan: audit fixes and AI insights

- **Status:** Proposed (2027-01-01). Phase 0 is done: PRs 12, 13 and 14 are merged in `main` (`1feeb21`), which builds and passes its tests. Phase A is merged. Of phase B, the connection is built (2027-01-01) but no real request has been made. Phase C is built (2027-01-01) against fake replies, without its accuracy measured ([decisions](../decisions/phase-c.md)). Nothing else is implemented yet.
- **Audited at:** `f1b688d` (branch `fix/bank-auth-validity-margin`).

## 1. Principles

1. **Rust computes, Claude interprets.** Every amount, total, forecast and date comes from SQL/Rust in integer cents. Claude labels merchants, explains figures and suggests actions. It never adds, averages or predicts numbers.
2. **The app is complete without AI.** With AI off, no network or no credit, everything keeps working; only the labels and texts stop being refreshed.
3. **Pay once per merchant, not per transaction.** An accepted label becomes a local rule, so the next purchase there is free and instant.
4. **Least data.** Claude receives the minimum for each task (section 4), and only after an explicit opt-in.
5. **Hard spending cap**, enforced both in the app and by Anthropic (section 5).

## 2. Audit findings

F1-F8 were reproduced with temporary tests that assert the desired behaviour; all eight failed. The existing 294 `ledger-core` tests pass, so these are gaps in the rules, not regressions. File references are under `src-tauri/crates/ledger-core/src/`.

| # | Severity | Finding | Where | Proposed fix |
|---|---|---|---|---|
| F1 | High | Marking **one** payment as "Transferencias internas" by hand learns a rule, so every later payment to that merchant or person silently disappears from expenses. "Sin categoría" is learned the same way. | `rules.rs:358`, `ledger/edit.rs:34` | Learn only when the target kind is `income` or `expense`. Migration: list existing learned rules with a transfer/system target for the owner to review. |
| F2 | High | A pending row the owner edited (category, note or tag) is never removed when the bank replaces it with a different amount (fuel, hotel). Both rows count. | `dedup.rs:475` | Move the edits to the booked row when the match is unique (same merchant key, near date); otherwise flag the pending row as stale and leave it out of totals. |
| F3 | High | A pending row that vanishes after it has left the sync window (5-day overlap) is never reconciled and counts forever. | `dedup.rs:486`, `bank/sync.rs:34` | Start the window at the oldest pending date of the account, with a limit. |
| F4 | Medium | If the bank changes the amount, date or currency of a linked transfer, the pair stays linked although it no longer matches. | `dedup.rs:422` | Unlink in `rewrite_row` when one of those fields changes, then detect again. |
| F5 | Medium | Two unrelated movements with equal and opposite amounts within 2 days (a shop on account A, a Bizum received on account B) are auto-linked as a transfer and both leave the totals. | `transfers.rs:64` | Score text evidence. Auto-link only with evidence; otherwise ask the owner. |
| F6 | Medium | "Desvincular" is not remembered: the next bank update of either row links the pair again. | `transfers.rs:137` | Store rejected pairs and skip them. |
| F7 | Medium | When a subcategory has a budget, spending placed directly on its group appears neither in the budgets nor in "Gasto sin presupuesto". | `ledger/budgets.rs:275` | Show the group's own rows as unbudgeted. This changes a phase 7 rule. |
| F8 | Low | `set_category` with "crear regla" accepts transfer and system categories, which the Reglas screen forbids. | `ledger/edit.rs:68` | Reuse the validation of `rules_admin`. |
| F9 | Design | Refunds count as **income** in Resumen but reduce **spend** in Presupuestos, so income, expense and the savings rate can disagree between screens. Documented in phase 6 as "revisit with budgets". | `ledger/dashboard.rs:79` | Decide one definition before any AI text quotes these figures. Recommended: a positive amount in an expense category reduces expense. |
| F10 | Design | Only the latest balance per account is stored, so there is no balance history for cash-flow forecasts. It cannot be recovered later. | `bank/sync.rs` | Add `balance_history` early. |

F9 and F10 come from reading the code, not from a test.

### Claude rules

| Finding | Action |
|---|---|
| The `dev` agent rule "no third-party services, financial data stays on the device" and `docs/PRIVACY.md` ("no data is shared with any third party") **forbid this feature**. | Change both on purpose, with an ADR, **before** any request is sent. The published privacy page must never be behind the app. |
| The project has no `CLAUDE.md`. Money, transfer and secrets rules live only in `.claude/agents/`, so the main session does not load them. | Add a short `CLAUDE.md` with the shared rules; leave only role-specific text in the agents. |
| Agents use the aliases `sonnet` and `haiku`, with no pinned version. | No change: they already follow the current models. |
| No outdated prompting was found (forced thinking, capitalised warnings, version-specific workarounds). | No change. |
| `docs/handoff/phase-3.md` describes a finished phase. | Mark it as historical. |

## 3. Features

| Feature | Local part (Rust) | Claude's part | Model |
|---|---|---|---|
| **Categorization** | Rules first. Unknown merchants are grouped by merchant key and direction. | Returns one category id from a closed list, a confidence and a readable merchant name. | Haiku 5.5 |
| **Recurring payments** | Detects cadence and amount tolerance from dates; next due date; price rises; missed charges. | Names the series and separates subscription, bill, salary or habit when unclear. | Haiku 5.5 |
| **Forecast** | End-of-month and 3-month projection: known recurring items plus a robust average per category, shown as a range. | Explains what drives it. Supplies no number. | Opus 5.6 |
| **Weekly brief** | Computes the changes worth mentioning. | Three to five lines. | Opus 5.6 |
| **Monthly analysis** | Aggregates against the previous month, the 3-month average and the budget. | What changed, why, and what to watch. | Opus 5.6 |
| **Recommendations** | Candidates with a computed saving (duplicate subscription, price rise, budget to adjust). | Ranks and words them using the owner's goals and past feedback. | Opus 5.6 |
| **Ask your finances** | Read-only query functions. | Chooses queries and answers, with links to the movements used. | Opus 5.6 |

### Category labels

- High confidence: applied and marked **IA**. Medium: proposed in a review queue. Low: left uncategorized. The thresholds in the code (90 and 60 out of 100) are provisional until the evaluation is run.
- An applied label is stored as a `learned` rule linked to a new `ai_labels` row. The current pipeline then works unchanged and no `CHECK` constraint has to be rebuilt.
- Owner rules and manual categories always win. A correction repoints the rule and becomes an example in later requests.

### Numbers in texts

Each fact sent to Claude has an id. Claude writes `{{fact:12}}` and the app inserts the formatted amount. A text with an unknown id, or with a figure that has no id, is rejected and the plain local summary is shown.

### More ideas, by value for effort

1. **Safe to spend:** balance minus the bills still due before the next salary. Fully local.
2. **Review inbox:** at most five questions a week (ambiguous transfers from F5, medium-confidence labels, possible duplicate charges). Each answer improves the rules.
3. **Alerts:** price rise, duplicate charge, unusual amount, a bill that did not arrive, balance at risk before the next salary. Fully local.
4. **What if:** "if I cancel X" or "if I save 200 € a month", on top of the forecast.
5. **Goals:** the `goals` table exists but nothing uses it. It gives the recommendations a purpose.
6. **Budget proposal:** suggested amounts from real history, accepted one by one.

Out of scope: investment products or personalised investment advice.

## 4. Privacy and security

- **Opt-in and off by default**, with one switch per feature and a "ver lo que se envía" view showing the exact request.
- **Never sent:** IBANs, account names or suffixes, bank references, session data, notes, tags, or the owner's name.
- **People:** transfers and Bizum carry names of third parties. Names are replaced locally by stable aliases (`PERSONA_3`) and the free-text concept is not sent. Anything that cannot be classified as person or business is treated as a person.
- **Categorization** sends merchant text, direction and an amount band. **Analyses** send aggregates.
- **Retention:** Anthropic deletes API inputs and outputs within 30 days by default. Flagged content can be kept for up to 2 years. Retained data is not used for training without permission. Opus 5.6 requires that standard 30-day retention.
- **Untrusted text:** a transfer concept is written by someone else. Labels are limited to a closed list, the query functions are read-only, and no Claude output can trigger a bank action, delete data or change an owner rule.
- **API key:** OS keyring, as ADR 0003 does for other secrets. Calls go from Rust only, so the WebView CSP does not change. Logs hold model, token counts, cost and error code, never content.

## 5. Budget

Max includes **100 USD a month** of API credit. It covers the Claude API but not Claude Code, expires each billing cycle and does not roll over. It has to be claimed once on claude.ai and linked to one Console organization, which only support can change later.

Estimated month, at a generous 30 categorization requests (up to 40 merchants each) and 40 chat questions:

| Use | Model | Requests | Tokens per request (in / out) | USD |
|---|---|---|---|---|
| Categorization | Haiku 5.5 | 30 | 5,500 / 3,600 | 0.07 |
| Recurring payments | Haiku 5.5 | 4 | 6,000 / 4,000 | 0.01 |
| Weekly brief | Opus 5.6 | 4.33 | 8,000 / 3,000 | 0.40 |
| Monthly analysis and forecast text | Opus 5.6 | 1 | 15,000 / 10,000 | 0.26 |
| Recommendations | Opus 5.6 | 1 | 15,000 / 10,000 | 0.26 |
| Ask your finances | Opus 5.6 | 40 | 10,000 new + 20,000 cached / 3,000 | 4.56 |
| **Total** | | | | **about 5.60** |

- Token counts are estimates; phase B replaces them with measured ones. Labelling 400 merchants from old history costs about 0.02 USD, once.
- Chat is about 80 % of the cost, so it gets its own limit. Categorizing with Opus 5.6 instead would add about 2.75 USD and still fit.
- The Batch API halves the price, but that would save well under 1 USD here, so it is not worth the extra complexity.

**Limits, from inside to outside:**

1. Each request has a `max_tokens` limit and its worst-case cost is reserved before it is sent.
2. The app keeps a usage ledger. At **10 USD** chat asks before continuing; at **12 USD** all AI stops until the next month.
3. A dedicated Console workspace has a **15 USD** monthly spend limit, in case the app has a bug.
4. Auto-reload stays off and no credits are bought, so nothing is charged beyond the plan.

The workspace limit follows the calendar month and the credit follows the billing cycle; the app counts calendar months.

## 6. Technical design

- New module `ledger-core/src/ai/`: `client` (official `anthropic` Rust crate), `redact`, `budget`, `labels`, `recurring`, `forecast`, `facts`, `reports`, `chat`. Commands in `src-tauri/src/ai_commands.rs`.
- The crate is in public beta (0.5.0, needs Rust 1.94.1; 1.99.1 is installed). Pin the exact version and keep it behind a small trait, so tests use a fake.
- Structured outputs for everything except chat. Check the stop reason before parsing: `refusal`, `max_tokens` and `schema_enforcement_failed` all discard the response.
- Haiku 5.5 thinks by default, so `max_tokens` needs room for it. Start at `low` effort for labels and `medium` for analyses, and tune with the evaluation.
- Prompts and schemas are versioned files. Each stored result keeps model, prompt version and input hash, so unchanged input is never paid for twice.
- The database lock is never held during a request, as in bank sync.
- Tables: `0005` (phase A) added `transfer_rejections` and `balance_history`; `0006` (phase B) added `ai_usage` and `ai_settings`. `0007` (phase C) added `ai_labels` and `ai_aliases`. `ai_reports` comes with its feature.
- `recurring` also exists but is unused. Its cadence list lacks fortnightly and two-monthly, the latter common for Spanish utility bills, so the table is recreated while it is still empty.

## 7. Phases

Each phase is one session, one branch and one PR.

| Phase | Content | Done when |
|---|---|---|
| **0. Land open work** | Merge PRs 12 (already contains 14) and 13. | `main` builds and tests pass. **Done 2027-01-01.** |
| **A. Fix the base** | F1-F10, and `CLAUDE.md`. | The eight probes pass as permanent tests, and the F9 definition is written down. **Merged.** |
| **B. AI foundation** | ADR, privacy page, opt-in, key in the keyring, redaction, usage ledger and limits. | A test request works; the limits hold in tests; no name or IBAN leaves in the redaction tests. **Built; the test request waits for a key.** |
| **C. Categorization** | Labels, review queue, evaluation. | At least 90 % of automatically applied labels are right on about 150 movements labelled by the owner. **Built; the measurement waits for API credit.** |
| **D. Recurring and forecast** | Local detection, projection, alerts, safe to spend. | Replaying past months, actual spend falls inside the range in at least 8 of 10 cases. |
| **E. Analysis and recommendations** | Weekly and monthly reports, goals, feedback. | Every figure shown traces back to a fact id. |
| **F. Ask your finances** | Chat with read-only queries. | 30 reference questions answered correctly within the cost limit. |

**History matters:** the first bank sync brings only 90 days. Phase D needs the phase 8 importer and 12 to 24 months of bank exports to see yearly and seasonal payments.

The evaluation set holds real movements, so it stays in the ignored `tmp/` folder or the encrypted database. It is never committed: the repository is public.

## 8. Owner decisions

1. ~~Accept sending pseudonymised data to Anthropic.~~ **Accepted by the owner on 2027-01-01**, without IBANs or names of people. Scope in [ADR 0006](../adr/0006-ai-assistant-and-privacy.md).
2. F9: refunds reduce expense (recommended) or stay as income.
3. Limits of 10, 12 and 15 USD.

## Sources

- [API credits for Max, Ultra and Team plans](https://platform.claude.com/docs/en/about-claude/api-credits-for-subscribers)
- [Pricing](https://platform.claude.com/docs/en/about-claude/pricing)
- [API and data retention](https://platform.claude.com/docs/en/manage-claude/api-and-data-retention) and [retention periods](https://privacy.claude.com/en/articles/7996866-how-long-do-you-store-my-organization-s-data)
- [Structured outputs](https://platform.claude.com/docs/en/build-with-claude/structured-outputs)
