---
title: Phase C decisions
---

# Phase C decisions (suggested categories)

Built on 2027-01-01 against fake replies: **no request has reached Anthropic**, and the accuracy has not been measured. Scope of the data: [ADR 0006](../adr/0006-ai-assistant-and-privacy.md). Connection, budget and pauses: [phase B](phase-b.md). The schema is migration `0007`.

## Redaction

**Card payments.** An unrecognised name is taken for a shop and sent, after removing the names of people. Everything else (Bizum, transfers, money coming in, direct debits) is as strict as in phase B.

- A movement is a card payment only when the card number is there: next to the operation ("COMPRA TARJ. 1234 …") or behind "CON LA TARJETA". The owner's bank always writes it (checked on 2027-01-01 with a screenshot of their movements). A wallet in front ("Apple pay: COMPRA EN …") is skipped.
- Without the number, "COMPRA BICI …" may be a concept somebody typed, also in capitals, so the strict rule applies. Banks that leave the number out get `PERSONA_n` for unknown shops, and those are left out of the suggestions.
- When a name of a person is found in a card payment, only known shop words stay next to it: "BAR PACO" goes out as "BAR PERSONA_1", "PELUQUERIA MERITXELL XYLOFANTE" as "PELUQUERIA PERSONA_1".
- After a payment intermediary (PAYPAL, SUMUP…) an unknown name stays a person: individuals charge through them.

**Name lists** (`ai/names.rs`): 985 first names and 811 surnames, with Basque, Catalan, Galician and frequent foreign names. Before, the first names had gaps and there were about 40 surnames.

- **Trade-off.** 211 names are also everyday or shop words (ROSA, PILAR, LUNA, LEON). One alone among other shop words is kept ("LA ROSA NEGRA"); next to another name or in the place of a first name it is a person. Shops named after people lose that word, and a few categories will be worse for it. That is the cheaper mistake.
- Words that say what a shop sells, and the known brands, are never in the lists. A test checks it.

**What it still does not guarantee.** A name that is in no list and in no Bizum or transfer is sent as written when it is alone in a card payment ("COMPRA TARJ. 1234 XYLOFANTE") or next to a business word in a direct debit. The consent text and the privacy page say so.

**Aliases** are stored in `ai_aliases` as a SHA-256 of the name and a number, so `PERSONA_3` is the same person in every request. The hash is not secret protection (names can be guessed); the table is inside the encrypted database, which already holds the names.

**Consent.** The text now mentions unrecognised shop names and corrections sent as examples, and no longer promises that no name is ever sent. `CONSENT_VERSION` is 2: whoever had accepted version 1 has to accept again.

No expectation of the phase B leak tests was changed.

## Merchant key of card payments

Found with the texts of a real bank ("Apple pay: COMPRA EN SHOP, CON LA TARJETA : XXXX1234 EL 2027-01-02"), and not only an AI problem:

- The key kept "APPLE PAY COMPRA EN" and "CON LA TARJETA EL". With the card number taken out, that text was in no movement, so **a rule learned from a card payment never matched another one**. The key is now only the shop, without order codes that change every time.
- A rule also matches when its pattern is the merchant key of the movement, because numbers in the middle of a name are left out of the key.
- Migration `0008` cuts the patterns already stored. If two become the same, the owner's wins, then the newest; the other stays and never matches, as before. Old movements are not categorized again until the rules are run.
- Bizum and transfer keys still include the concept: one person can be paid for different things.

## What is asked

- One question per merchant, identified as learned rules are: merchant key, field and direction.
- Left out: people, transfers, Bizum, merchants with any movement of those kinds, anything a rule already covers (also a suspended one), and movements that are stale, of zero or in accounts that are not the owner's.
- A batch has up to 40 merchants of **one direction**, and only the categories of that direction. Text and amount come from the oldest movement, so new purchases do not change the question.
- The number of merchants shown before sending is a maximum: if more appear meanwhile, they wait.
- Nothing is sent after a sync. The owner starts every run.

## What is done with the answer

| Confidence | Result |
|---|---|
| `APPLY_MIN_CONFIDENCE` (90) or more | `learned` rule marked **IA** |
| `SUGGEST_MIN_CONFIDENCE` (60) or more | Waits in the review list |
| Less, or not valid | Stays uncategorized, and is not asked again |

- Claude returns a number from 0 to 100 instead of high, medium or low, so that the evaluation can move the thresholds without changing the prompt. Both constants are **provisional**.
- Discarded: unknown or not offered categories (transfer, system, wrong direction), ids not asked about, two answers for the same merchant, confidence out of range. The merchant name is reduced to one short line of letters, digits and simple punctuation, and is only shown, never used in a rule.
- The state is checked again when the answer arrives. If the owner has categorized the movement or created a rule meanwhile, the answer is ignored.
- Rules made by AI have priority -1, below the ones learned from the owner, and never replace a category that is already there.
- Each label stores model, prompt version and input hash. The same question is not sent twice. A change of the category list, the prompt or the model reopens only the merchants without a suggestion.
- Each batch is stored when it arrives. If a later one fails, the earlier ones stay and the screen says why it stopped.

## Decisions of the owner on a label

- **Accept** or **change** creates a rule of the owner, with no IA mark. **Reject** is remembered for good.
- Changing the category of a marked movement repoints the rule, as with any learned rule, and the label becomes an example in later requests (the 20 latest per direction, redacted).
- Saving an AI rule in Reglas makes it the owner's. Deleting it counts as a rejection.
- **Undo** deletes the rules AI made and empties the categories they gave. Accepted, corrected and manual ones stay. The labels go back to the review list, so undoing costs nothing to repeat.

## Evaluation (built, not run)

- "Medir la precisión" in Ajustes asks about merchants the owner categorized **by hand**, up to about 150 movements and 5 per merchant, and compares. Those merchants are left out of the examples.
- It returns only counts, for minimum confidences of 50, 60, 70, 80, 90 and 95. Nothing is written to a file or the log, no category changes, and only the spending is stored.
- Target: at least 90 % of the labels that would be applied are right. Then set the two constants from the table. It needs API credit (around 2027-01-08) and enough movements categorized by hand.
- Only merchants the owner bothered to correct are in the sample, so it may be harder than the average.
