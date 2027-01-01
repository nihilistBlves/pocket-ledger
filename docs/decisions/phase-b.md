---
title: Phase B decisions
---

# Phase B decisions (Claude API connection)

Built on 2027-01-01, steps B2 to B5 of the [connection plan](../plans/claude-api-connection.md), against fake replies: no request has reached Anthropic. Scope of the data: [ADR 0006](../adr/0006-ai-assistant-and-privacy.md). The schema is migration `0006`.

## Spending

- Costs are integer **micro-dollars**, rounded up. Months are calendar months in **UTC**.
- Before sending, the worst case of both attempts is reserved. The input is bounded by the size of the request body in bytes plus 1,000, which overestimates the tokens.
- Haiku requests bounded above 100,000 tokens are refused (higher price tier). Because the bound counts bytes, this refuses requests of roughly 100 KB.
- The SDK's own retries are off and the app retries once, so it knows which attempts may have been billed. An attempt with an unknown outcome (timeout, dropped connection) stays counted at its worst case. A connection that was never made costs nothing.
- Notice at 10 USD (only chat will ask before continuing), stop at 12 USD. The 15 USD limit exists only in the Console.
- The ledger lives in the database, so restoring an older backup restores older spending and settings, and can understate the month. The Console limit is the backstop.

## Pausing and switches

- An invalid key or no credit pauses AI. Saving a key or a successful check lifts the pause.
- With AI off nothing is sent, including the key check.
- Turning AI on records the consent version shown. If the consent text gains a data type, the version is raised and AI is off until accepted again.
- No feature existed in this phase. Phase C made "Categorías sugeridas" available.

## Redaction, and what it does not guarantee

- Bizum counterparties are always people. A transfer, or money coming in other than by card, is a business only with a legal suffix.
- Otherwise (since [phase C](phase-c.md), except in card payments) a merchant is a business only with a legal suffix, a business word or a known brand. Everything else becomes `PERSONA_n`.
- A brand with no other evidence is sent alone ("AMAZON"), without the words around it. A brand that is also a first name (Zara, Iberia) counts only when it is the only word.
- Without a counterparty, the description is read only when it starts like a card purchase or a direct debit. Any other text may be a typed concept.
- Words with digits are dropped, and the text is cut at markers such as `CONCEPTO` or `REF`. Single amounts are rounded to steps; a category total made of one movement too.
- Names are found with word lists and with the people seen in Bizum and transfers, not "wherever they appear". **An unusual name next to a business word, in a card purchase, a direct debit or a counterparty, can still be sent.** A word learned as a surname is also hidden inside business names.
- Aliases were stable only within one redaction pass. Phase C stores them.

## Implementation notes

- `client.rs` is the only file that imports `anthropic`. The `Assistant` trait has three methods (list models, ping, send) and `send` takes a `Request` that can only be built from redacted types.
- The SDK sends the key as `authorization: Bearer`.
- The app log drops the `anthropic` target, on top of the disabled `log` feature.
- Prices (checked 2027-01-01, USD per million tokens, input / output / 5-minute cache write / cache read): Haiku 5.5 0.10 / 0.50 / 0.125 / 0.01; Opus 5.6 4 / 20 / 5 / 0.20.

## Decided by the owner (2027-01-01), for phase C

Both are built; see [phase C](phase-c.md).

- Many small shops have no business word and are sent as `PERSONA_n`, which would make the suggested categories useless for them. In **card payments**, unrecognised shop names may be sent once detected names of people are removed. ADR 0006 has the rule.
- Before real data is sent, the lists of first names and surnames had to grow: `ITZIAR`, for example, was missing, so `RECIBO Academia clases de Itziar Zubeldia` was sent as written.
