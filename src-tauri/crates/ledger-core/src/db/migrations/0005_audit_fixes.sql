-- 0005_audit_fixes: fixes from the 2027-01 logic audit (docs/decisions/phase-a.md).

-- Rules that point to a transfer or system category (learned, or created from
-- Movimientos) silently hid later payments from the totals. They are kept, but
-- do not apply until the owner decides what to do with them.
ALTER TABLE rules ADD COLUMN needs_review INTEGER NOT NULL DEFAULT 0
    CHECK (needs_review IN (0, 1));
UPDATE rules SET needs_review = 1
 WHERE category_id IN (SELECT id FROM categories
                        WHERE kind NOT IN ('income', 'expense') OR is_system = 1);

-- A pending row that the bank no longer reports but that holds the owner's edits:
-- it stays, and it is left out of every total.
ALTER TABLE transactions ADD COLUMN stale_at TEXT;

-- Pairs the owner said are not a transfer; they are never linked or suggested again.
CREATE TABLE transfer_rejections (
    tx_low     INTEGER NOT NULL REFERENCES transactions(id) ON DELETE CASCADE,
    tx_high    INTEGER NOT NULL REFERENCES transactions(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (tx_low, tx_high),
    CHECK (tx_low < tx_high)
) STRICT;
CREATE INDEX ix_transfer_rejections_high ON transfer_rejections(tx_high);

-- One balance per account and day of sync (the last one of the day wins).
CREATE TABLE balance_history (
    account_id     INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    snapshot_date  TEXT NOT NULL
                   CHECK (snapshot_date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    amount_cents   INTEGER NOT NULL,
    currency       TEXT NOT NULL,
    balance_type   TEXT NOT NULL,
    reference_date TEXT,
    fetched_at     TEXT NOT NULL,
    PRIMARY KEY (account_id, snapshot_date)
) STRICT;
-- Seed it with the latest balance already stored.
INSERT INTO balance_history
    (account_id, snapshot_date, amount_cents, currency, balance_type, reference_date, fetched_at)
SELECT account_id, substr(fetched_at, 1, 10), amount_cents, currency, balance_type,
       reference_date, fetched_at
  FROM account_balances;
