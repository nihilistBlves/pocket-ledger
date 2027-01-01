# pocket-ledger

Local-first, single-user personal finance desktop app: Tauri 2 + Angular, Rust core (`src-tauri/crates/ledger-core`), SQLCipher database, read-only bank sync through Enable Banking.

## Rules (non-negotiable)

- Money is integer cents or decimal, never floating point. Currency EUR.
- Transfers between the user's own accounts are neither income nor expense.
- The repository is public: fixtures, tests and examples use fictitious data only (fake names, fake IBANs like `ES00 0000 0000 0000 0000 0000`, made-up amounts). Never real banking data or secrets.
- Never read, print, copy or log the private key at `ENABLE_BANKING_KEY_PATH`, `.env*`, `*.pem`, nor any token, IBAN or real banking data.
- Secrets go to the OS secure store, never to files or the database in plain text.
- No telemetry. Financial data is stored only on the device. The only third parties are Enable Banking and, for the optional AI features (off by default), the Claude API, which receives only the redacted data listed in `docs/adr/0006-ai-assistant-and-privacy.md`. Never add another destination or data type without an owner decision.
- Code, comments, commits and technical docs in English. UI strings via i18n (default es-ES).
- Released migrations are never edited: add a new one.
- Accounting rules are recorded in `docs/decisions/`; update them when a rule changes.
