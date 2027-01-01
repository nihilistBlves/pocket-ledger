---
title: "ADR 0006: AI assistant and data sent to Anthropic"
---

# ADR 0006: AI assistant and data sent to Anthropic

- **Status:** Accepted (2027-01-01). The connection, its limits and the suggested categories (phase C) are built; no real request has been made yet
- **Date:** 2027-01-01

## Context

The owner wants smart categorization, recurring payment detection, forecasts, monthly analysis and recommendations, using Claude through the Claude API. Until now the project promised that financial data never leaves the device. Language models good enough for this do not run locally in this app, so some data has to be sent.

On 2027-01-01 the owner accepted sending data to Anthropic **without IBANs or names of people**.

## Decision

Anthropic (the Claude API) is the only third party allowed to receive data derived from the owner's finances, apart from the existing Enable Banking connection. Every total, forecast and date is computed locally; Claude labels, explains and suggests.

| May be sent | Never sent |
|---|---|
| Merchant names, once the people's names the filter detects are removed | IBANs, card numbers and account identifiers |
| Direction (in or out) and approximate amounts of single movements | Names of people, including the owner; they become aliases such as `PERSONA_3` |
| Totals and averages by category and period | Exact amounts of single movements |
| Cadence of recurring payments | Free-text concepts, notes and tags |
| Category names, budgets and goals; the categories the owner has corrected, as examples | Account names, bank references, sessions, keys |
| The question the owner types in the chat, after the same filter | Database, backup or log files |

Rules:

1. **Off by default.** Nothing is sent until the owner turns AI on in the app, with one switch per feature.
2. **Visible.** The app can show the exact request before the first use of each feature.
3. **When in doubt, a person**, except in card payments. A counterparty that cannot be classified as a business is treated as a person. In a **card payment** the unrecognised name is taken for a shop and may be sent, once the names of people the filter detects are removed (owner's decision of 2027-01-01, built in [phase C](../decisions/phase-c.md)). Only the shapes a bank writes for card purchases count, never a typed concept. Bizum, transfers, direct debits and other money coming in stay strict.
4. **Enforced by types.** The API client accepts only redacted types, never a transaction row.
5. **No content in logs.** The SDK's `log` feature stays disabled.
6. **Key** in the OS keyring, as in ADR 0003, and excluded from backups.
7. Sending any other kind of data needs a new owner decision and a change to this ADR and to the privacy page.

## Consequences

- The app keeps working in full without AI, without a key and offline.
- By default Anthropic deletes API inputs and outputs within 30 days. Content flagged by its safety systems can be kept for up to 2 years. Retained data is not used to train models without permission.
- Redaction is not perfect: merchant names and spending patterns still describe the owner, and a name of a person that is in no list can be sent as if it were a shop. The tests, the preview and rule 3 reduce this risk but do not remove it.
- The privacy page must be updated before the first version that can send data.

See the [connection plan](../plans/claude-api-connection.md) and the [feature plan](../plans/ai-insights.md).
