-- 0006_ai: settings and usage ledger of the optional AI features (ADR 0006).
-- Money is integer micro-dollars (1 USD = 1,000,000). No prompt, reply or key is
-- ever stored here.

-- A single row.
CREATE TABLE ai_settings (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    enabled         INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    -- Comma separated ids of the features the owner switched on.
    features        TEXT NOT NULL DEFAULT '',
    notice_microusd INTEGER NOT NULL DEFAULT 10000000 CHECK (notice_microusd >= 0),
    stop_microusd   INTEGER NOT NULL DEFAULT 12000000 CHECK (stop_microusd >= 0),
    consent_at      TEXT,
    consent_version INTEGER,
    paused_reason   TEXT CHECK (paused_reason IN ('invalid_key', 'no_credit'))
) STRICT;
INSERT INTO ai_settings (id) VALUES (1);

-- One row per request. It is written with the worst-case cost before sending; a row
-- that is never settled (app closed, connection dropped) keeps counting that much.
CREATE TABLE ai_usage (
    id                 INTEGER PRIMARY KEY,
    created_at         TEXT NOT NULL,          -- UTC ISO, sets the month it counts in
    feature            TEXT NOT NULL,
    model              TEXT NOT NULL,
    input_tokens       INTEGER NOT NULL DEFAULT 0,
    output_tokens      INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens  INTEGER NOT NULL DEFAULT 0,
    reserved_microusd  INTEGER NOT NULL CHECK (reserved_microusd >= 0),
    cost_microusd      INTEGER CHECK (cost_microusd >= 0), -- NULL until settled
    outcome            TEXT NOT NULL DEFAULT 'pending'
                       CHECK (outcome IN ('pending', 'ok', 'discarded', 'failed', 'unknown'))
) STRICT;
CREATE INDEX ix_ai_usage_created ON ai_usage(created_at);
