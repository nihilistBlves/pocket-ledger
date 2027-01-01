-- 0008_card_rule_patterns: rules learned from card payments of banks that write
-- "Apple pay: COMPRA EN <shop>, CON LA TARJETA : XXXX1234 EL <date>" kept the words
-- around the shop, without the card number, so they never matched another payment.
-- Their pattern becomes the shop, as new rules store it (normalize.rs).

CREATE TEMP TABLE fixed_rules AS
WITH cut AS (
    SELECT id, field, match_type, account_id, direction, origin, pattern AS old,
           CASE WHEN instr(pattern, ' CON LA TARJETA') > 1
                THEN substr(pattern, 1, instr(pattern, ' CON LA TARJETA') - 1)
                ELSE pattern END AS shop
      FROM rules WHERE match_type = 'contains'
), bare AS (
    SELECT *, CASE WHEN shop LIKE 'APPLE PAY COMPRA EN %' THEN substr(shop, 21)
                   ELSE shop END AS pattern
      FROM cut
)
-- Two old rules can become the same one: the owner's wins, then the newest.
SELECT id, pattern,
       row_number() OVER (
           PARTITION BY pattern, field, COALESCE(account_id, 0), direction
           ORDER BY origin = 'manual' DESC, id DESC
       ) AS place
  FROM bare
 WHERE old <> pattern AND length(pattern) >= 3;

-- OR IGNORE: a rule that already has the right pattern stays as it is.
UPDATE OR IGNORE rules
   SET pattern = (SELECT f.pattern FROM fixed_rules f WHERE f.id = rules.id)
 WHERE id IN (SELECT id FROM fixed_rules WHERE place = 1);

DROP TABLE fixed_rules;
