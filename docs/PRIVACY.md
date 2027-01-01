# Privacy Policy

_Last updated: 1 January 2027_

**pocket-ledger** is a personal finance desktop application built and used by a single individual (the "owner") for private, non-commercial purposes. It is not offered to the public.

## What data is accessed

- With the owner's explicit consent, the application connects through **Enable Banking** (a PSD2 account information service) to the owner's **own** bank accounts.
- Access is **read-only**: account details, balances and transactions. The application cannot initiate payments or modify accounts.

## Where data is stored

- All financial data is stored **locally on the owner's device** in an encrypted local database.
- Access tokens are stored in the operating system's secure credential store.
- Bank login credentials are **never** seen, entered into, or stored by the application. Authentication happens directly on the bank's website.

## What is not done

- No data is sold, and none is shared with any third party other than the optional AI features described below.
- No analytics, telemetry, advertising or tracking of any kind.
- No data is uploaded to any server operated by the owner or anyone else, other than the requests to Enable Banking required to retrieve the owner's own account data and, only if the owner turns them on, the requests of the optional AI features.

## Optional AI features

The application has an optional feature that uses the **Claude API**, provided by Anthropic, to suggest categories for transactions, and is being prepared for others that explain spending. They are **off by default**, and no data is sent to Anthropic unless the owner turns them on.

- **What is sent:** merchant names, whether money came in or went out, approximate amounts, categories the owner has corrected (as examples), totals by category and period, category names, budgets, goals, and the questions the owner types.
- **What is removed first:** IBANs, card and account identifiers, the names of people the application recognises, notes and bank references. The filter is automatic. In a **card payment**, a name it does not recognise is taken for a shop and sent, so an unusual name of a person can be sent by mistake. To suggest categories, person-to-person payments (Bizum) and transfers are not sent.
- **Retention:** by default, Anthropic deletes API inputs and outputs within 30 days. Content flagged by its safety systems may be kept for up to 2 years. Retained data is not used to train models without permission. See [Anthropic's retention policy](https://privacy.claude.com/en/articles/7996866-how-long-do-you-store-my-organization-s-data).
- The owner can turn these features off at any time. The rest of the application works without them.

## Consent and revocation

Consent can be revoked at any time, either from the bank (Openbank) or from Enable Banking. Once revoked, the application can no longer retrieve data. Locally stored data can be deleted by the owner at any time by removing the application's data folder.

## Contact

alejo.perez.benayas@gmail.com
