-- 0007_ai_labels: categories suggested by Claude (docs/decisions/phase-c.md).

-- Stable numbers of the aliases (PERSONA_3). Only a hash of the name is kept.
CREATE TABLE ai_aliases (
    id        INTEGER PRIMARY KEY,
    name_hash TEXT NOT NULL UNIQUE
) STRICT;

-- The last answer for each merchant and direction, and what became of it. The key is
-- the one learned rules use: pattern, field and direction.
CREATE TABLE ai_labels (
    id             INTEGER PRIMARY KEY,
    pattern        TEXT NOT NULL,
    field          TEXT NOT NULL CHECK (field IN ('counterparty', 'description')),
    direction      TEXT NOT NULL CHECK (direction IN ('in', 'out')),
    -- NULL when there is no usable answer, or when the category was deleted.
    category_id    INTEGER REFERENCES categories(id) ON DELETE SET NULL,
    confidence     INTEGER CHECK (confidence BETWEEN 0 AND 100),
    -- Readable name given by Claude. Untrusted: cleaned, and only for display.
    merchant_name  TEXT,
    status         TEXT NOT NULL CHECK (status IN (
                       'applied',    -- a rule made by AI, marked IA
                       'proposed',   -- waits for the owner
                       'none',       -- low confidence or an answer that was not valid
                       'accepted',   -- the owner agreed
                       'corrected',  -- the owner chose another one: an example for later
                       'rejected'    -- never asked about again
                   )),
    rule_id        INTEGER REFERENCES rules(id) ON DELETE SET NULL,
    model          TEXT NOT NULL,
    prompt_version INTEGER NOT NULL,
    input_hash     TEXT NOT NULL,
    created_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (pattern, field, direction)
) STRICT;
CREATE INDEX ix_ai_labels_rule ON ai_labels(rule_id);
CREATE INDEX ix_ai_labels_category ON ai_labels(category_id);

-- Rules in force that AI made and the owner has not touched.
CREATE VIEW ai_rules AS
SELECT r.id AS rule_id, l.id AS label_id
  FROM ai_labels l
  JOIN rules r ON r.id = l.rule_id
 WHERE l.status = 'applied' AND r.origin = 'learned' AND r.category_id = l.category_id;
