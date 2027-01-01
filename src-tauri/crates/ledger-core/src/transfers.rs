//! Detection of transfers between the user's own accounts.
//!
//! A transfer is an outflow and an inflow with exactly opposite amounts on two
//! different own accounts, booked within 2 days of each other. A pair is linked
//! automatically only when the bank texts support it (see `has_evidence`); the
//! rest are suggestions the owner confirms or rejects. A linked pair gets the
//! "Transferencias internas" category, so it never counts as income or expense.
//! Matching is greedy and deterministic. Day distances are computed inside
//! SQLite; Rust only compares whole numbers.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension, Result};

use crate::normalize::normalize_text;
use crate::rules;

/// Maximum difference in booking date, in days.
const MAX_DAYS_APART: i64 = 2;

/// Words that, on either side, say the money moved between the owner's accounts.
const STRONG_PHRASES: [&str; 5] = [
    "TRASPASO",
    "ENTRE CUENTAS",
    "CUENTA PROPIA",
    "CUENTAS PROPIAS",
    "TRANSFERENCIA INTERNA",
];

/// Words that only count when both sides carry one of them.
const TRANSFER_WORDS: [&str; 2] = ["TRANSFERENCIA", "TRANSF"];

fn transfer_category_id(conn: &Connection) -> Result<i64> {
    conn.query_row(
        "SELECT id FROM categories WHERE key = 'transfer.internal'",
        [],
        |r| r.get(0),
    )
}

/// What we need to know about a candidate.
struct Candidate {
    account_id: i64,
    booking_date: String,
    amount_cents: i64,
    currency: String,
    /// Normalized texts, padded with spaces for whole-word search.
    text: String,
    /// Last characters of the account number, as stored for display.
    suffix: Option<String>,
    /// The owner marked this row as an internal transfer by hand.
    marked_by_owner: bool,
}

/// The candidate row if it can still be paired: booked, own account, non-zero
/// amount, not linked yet, and not manually categorized (unless the manual
/// category is already the internal-transfer one).
fn eligible_candidate(conn: &Connection, id: i64, transfer_cat: i64) -> Result<Option<Candidate>> {
    conn.query_row(
        "SELECT t.account_id, t.booking_date, t.amount_cents, t.currency,
                t.description, t.counterparty, t.remittance, a.display_suffix,
                t.category_source = 'manual'
         FROM transactions t JOIN accounts a ON a.id = t.account_id
         WHERE t.id = ?1 AND t.status = 'booked' AND t.booking_date IS NOT NULL
           AND t.transfer_peer_id IS NULL AND a.is_own = 1 AND t.amount_cents != 0
           AND (t.category_source != 'manual' OR t.category_id = ?2)",
        params![id, transfer_cat],
        |r| {
            let joined = format!(
                "{} {} {}",
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                r.get::<_, Option<String>>(6)?.unwrap_or_default()
            );
            Ok(Candidate {
                account_id: r.get(0)?,
                booking_date: r.get(1)?,
                amount_cents: r.get(2)?,
                currency: r.get(3)?,
                text: format!(" {} ", normalize_text(&joined)),
                suffix: r.get(7)?,
                marked_by_owner: r.get(8)?,
            })
        },
    )
    .optional()
}

fn has_word(c: &Candidate, phrase: &str) -> bool {
    c.text.contains(&format!(" {phrase} "))
}

/// Whether the texts support that `a` and `b` are the two sides of one transfer.
/// Equal amounts alone are not enough: a purchase and a Bizum received can match.
fn has_evidence(a: &Candidate, b: &Candidate) -> bool {
    if a.marked_by_owner || b.marked_by_owner {
        return true;
    }
    // Bizum moves money between people.
    if has_word(a, "BIZUM") || has_word(b, "BIZUM") {
        return false;
    }
    let strong = |c: &Candidate| STRONG_PHRASES.iter().any(|p| has_word(c, p));
    let transfer = |c: &Candidate| TRANSFER_WORDS.iter().any(|w| has_word(c, w));
    let names_account = |from: &Candidate, other: &Candidate| {
        other
            .suffix
            .as_deref()
            .map(normalize_text)
            .is_some_and(|s| !s.is_empty() && transfer(from) && has_word(from, &s))
    };
    strong(a)
        || strong(b)
        || (transfer(a) && transfer(b))
        || names_account(a, b)
        || names_account(b, a)
}

/// Links each candidate with its best partner that has text evidence. Candidates
/// are processed ordered by (booking date, id); for each one the partner is the
/// row with the smallest day distance, then the oldest (booking date, id). A row
/// is paired at most once and rejected pairs are skipped. Returns the pairs as
/// (candidate id, partner id).
pub fn detect_internal_transfers(
    conn: &Connection,
    candidate_ids: &[i64],
) -> Result<Vec<(i64, i64)>> {
    let transfer_cat = transfer_category_id(conn)?;

    // Order candidates by (booking date, id), dropping duplicates and ineligible rows.
    let mut ordered: Vec<(String, i64)> = Vec::new();
    for &id in candidate_ids {
        if let Some(c) = eligible_candidate(conn, id, transfer_cat)? {
            ordered.push((c.booking_date, id));
        }
    }
    ordered.sort();
    ordered.dedup();

    let dist = "CAST(round(abs(julianday(b.booking_date) - julianday(?4))) AS INTEGER)";
    let partner_sql = format!(
        "SELECT b.id
         FROM transactions b
         WHERE b.account_id != ?1 AND b.currency = ?2 AND b.amount_cents = ?3
           AND b.booking_date BETWEEN date(?4, '-{MAX_DAYS_APART} days')
                                  AND date(?4, '+{MAX_DAYS_APART} days')
           AND NOT EXISTS (SELECT 1 FROM transfer_rejections x
                           WHERE x.tx_low = min(b.id, ?5) AND x.tx_high = max(b.id, ?5))
         ORDER BY {dist}, b.booking_date, b.id"
    );

    let mut pairs = Vec::new();
    for (_, id) in ordered {
        // Re-check: an earlier iteration may have linked this row as a partner.
        let Some(c) = eligible_candidate(conn, id, transfer_cat)? else {
            continue;
        };
        let Some(opposite) = c.amount_cents.checked_neg() else {
            continue;
        };
        let partners = conn
            .prepare_cached(&partner_sql)?
            .query_map(
                params![c.account_id, c.currency, opposite, c.booking_date, id],
                |r| r.get::<_, i64>(0),
            )?
            .collect::<Result<Vec<_>>>()?;
        for partner_id in partners {
            let Some(partner) = eligible_candidate(conn, partner_id, transfer_cat)? else {
                continue;
            };
            if has_evidence(&c, &partner) {
                link(conn, id, partner_id, transfer_cat)?;
                pairs.push((id, partner_id));
                break;
            }
        }
    }
    Ok(pairs)
}

/// Pairs that match in amount and date but are not linked, as (outflow, inflow),
/// oldest first. Each row appears at most once and rejected pairs are left out.
pub fn suggestions(conn: &Connection) -> Result<Vec<(i64, i64)>> {
    let transfer_cat = transfer_category_id(conn)?;
    let sql = format!(
        "SELECT o.id, i.id
         FROM transactions o
         JOIN accounts ao ON ao.id = o.account_id AND ao.is_own = 1
         JOIN transactions i
           ON i.booking_date BETWEEN date(o.booking_date, '-{MAX_DAYS_APART} days')
                                 AND date(o.booking_date, '+{MAX_DAYS_APART} days')
          AND i.amount_cents = -o.amount_cents AND i.currency = o.currency
          AND i.account_id != o.account_id
         JOIN accounts ai ON ai.id = i.account_id AND ai.is_own = 1
         WHERE o.amount_cents < 0
           AND o.status = 'booked' AND i.status = 'booked'
           AND o.transfer_peer_id IS NULL AND i.transfer_peer_id IS NULL
           AND (o.category_source != 'manual' OR o.category_id = ?1)
           AND (i.category_source != 'manual' OR i.category_id = ?1)
           AND NOT EXISTS (SELECT 1 FROM transfer_rejections x
                           WHERE x.tx_low = min(o.id, i.id) AND x.tx_high = max(o.id, i.id))
         ORDER BY o.booking_date, o.id,
                  abs(julianday(i.booking_date) - julianday(o.booking_date)),
                  i.booking_date, i.id"
    );
    let all = conn
        .prepare(&sql)?
        .query_map([transfer_cat], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<Result<Vec<_>>>()?;
    let mut used = HashSet::new();
    Ok(all
        .into_iter()
        .filter(|(o, i)| {
            let free = !used.contains(o) && !used.contains(i);
            if free {
                used.extend([*o, *i]);
            }
            free
        })
        .collect())
}

/// Links a pair the owner confirmed. `false` when the two rows can no longer be
/// a transfer (already linked, changed, or not a matching pair).
pub fn confirm(conn: &Connection, a: i64, b: i64) -> Result<bool> {
    let transfer_cat = transfer_category_id(conn)?;
    let (Some(x), Some(y)) = (
        eligible_candidate(conn, a, transfer_cat)?,
        eligible_candidate(conn, b, transfer_cat)?,
    ) else {
        return Ok(false);
    };
    let near: bool = conn.query_row(
        "SELECT abs(julianday(?1) - julianday(?2)) <= ?3",
        params![x.booking_date, y.booking_date, MAX_DAYS_APART],
        |r| r.get(0),
    )?;
    if x.account_id == y.account_id
        || x.currency != y.currency
        || x.amount_cents.checked_neg() != Some(y.amount_cents)
        || !near
    {
        return Ok(false);
    }
    conn.execute(
        "DELETE FROM transfer_rejections WHERE tx_low = min(?1, ?2) AND tx_high = max(?1, ?2)",
        params![a, b],
    )?;
    link(conn, a, b, transfer_cat)?;
    Ok(true)
}

/// Remembers that `a` and `b` are not a transfer.
pub(crate) fn reject(conn: &Connection, a: i64, b: i64) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO transfer_rejections (tx_low, tx_high)
         VALUES (min(?1, ?2), max(?1, ?2))",
        params![a, b],
    )?;
    Ok(())
}

fn link(conn: &Connection, a: i64, b: i64, transfer_cat: i64) -> Result<()> {
    for (id, peer) in [(a, b), (b, a)] {
        conn.execute(
            "UPDATE transactions
             SET transfer_peer_id = ?1, category_id = ?2, category_source = 'transfer', rule_id = NULL
             WHERE id = ?3",
            params![peer, transfer_cat, id],
        )?;
    }
    Ok(())
}

/// Breaks the link of `tx_id` (either side) without remembering it or running the
/// rules. A category that came from the link is cleared. Returns the peer.
pub(crate) fn release(conn: &Connection, tx_id: i64) -> Result<Option<i64>> {
    let peer: Option<i64> = conn
        .query_row(
            "SELECT transfer_peer_id FROM transactions WHERE id = ?1",
            [tx_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    for id in std::iter::once(tx_id).chain(peer) {
        conn.execute(
            "UPDATE transactions
             SET transfer_peer_id = NULL,
                 category_id = CASE WHEN category_source = 'transfer' THEN NULL ELSE category_id END,
                 category_source = CASE WHEN category_source = 'transfer' THEN 'none' ELSE category_source END,
                 rule_id = NULL
             WHERE id = ?1",
            [id],
        )?;
    }
    Ok(peer)
}

/// Undoes a link at the owner's request (given either side): the pair is never
/// linked or suggested again. Both rows go back to "no category" and are then run
/// through the rules. Returns the ids of the rows that were reset.
pub fn unlink_transfer(conn: &Connection, tx_id: i64) -> Result<Vec<i64>> {
    let mut ids = vec![tx_id];
    if let Some(peer) = release(conn, tx_id)? {
        reject(conn, tx_id, peer)?;
        ids.push(peer);
    }
    rules::categorize(conn, &ids)?;
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    fn source_of(f: &Fixture, id: i64) -> String {
        text_of(
            &f.conn,
            "SELECT category_source FROM transactions WHERE id = ?1",
            id,
        )
        .unwrap()
    }

    #[test]
    fn basic_pair_is_linked_both_ways() {
        let f = fixture();
        let out = raw_booked(&f.conn, f.own_a, "2026-03-01", -10_000, "TRASPASO");
        let inn = raw_booked(&f.conn, f.own_b, "2026-03-02", 10_000, "TRASPASO");
        let pairs = detect_internal_transfers(&f.conn, &[out]).unwrap();
        assert_eq!(pairs, vec![(out, inn)]);
        let cat = category_id(&f.conn, "transfer.internal");
        for (id, peer) in [(out, inn), (inn, out)] {
            assert_eq!(
                int_of(
                    &f.conn,
                    "SELECT transfer_peer_id FROM transactions WHERE id = ?1",
                    id
                ),
                Some(peer)
            );
            assert_eq!(
                int_of(
                    &f.conn,
                    "SELECT category_id FROM transactions WHERE id = ?1",
                    id
                ),
                Some(cat)
            );
            assert_eq!(source_of(&f, id), "transfer");
        }
    }

    #[test]
    fn window_is_two_days_inclusive() {
        let f = fixture();
        let out = raw_booked(&f.conn, f.own_a, "2026-03-10", -5_000, "TRASPASO");
        raw_booked(&f.conn, f.own_b, "2026-03-13", 5_000, "TRASPASO"); // 3 days
        assert!(detect_internal_transfers(&f.conn, &[out])
            .unwrap()
            .is_empty());
        let near = raw_booked(&f.conn, f.own_b, "2026-03-12", 5_000, "TRASPASO"); // 2 days
        assert_eq!(
            detect_internal_transfers(&f.conn, &[out]).unwrap(),
            vec![(out, near)]
        );
    }

    #[test]
    fn tie_break_closest_date_then_oldest() {
        let f = fixture();
        let out = raw_booked(&f.conn, f.own_a, "2026-03-10", -5_000, "TRASPASO");
        raw_booked(&f.conn, f.own_b, "2026-03-12", 5_000, "TRASPASO"); // distance 2
        let before = raw_booked(&f.conn, f.own_b, "2026-03-09", 5_000, "TRASPASO"); // distance 1, older
        let after = raw_booked(&f.conn, f.own_b, "2026-03-11", 5_000, "TRASPASO"); // distance 1, newer
        let pairs = detect_internal_transfers(&f.conn, &[out]).unwrap();
        assert_eq!(pairs, vec![(out, before)]);
        assert_eq!(source_of(&f, after), "none");
    }

    #[test]
    fn a_row_is_never_matched_twice_and_oldest_candidate_goes_first() {
        let f = fixture();
        let late = raw_booked(&f.conn, f.own_a, "2026-03-02", -5_000, "TRASPASO");
        let early = raw_booked(&f.conn, f.own_a, "2026-03-01", -5_000, "TRASPASO");
        let inn = raw_booked(&f.conn, f.own_b, "2026-03-02", 5_000, "TRASPASO");
        // Passed in "wrong" order on purpose: candidates are sorted by (date, id).
        let pairs = detect_internal_transfers(&f.conn, &[late, early]).unwrap();
        assert_eq!(pairs, vec![(early, inn)]);
        assert_eq!(source_of(&f, late), "none");
    }

    #[test]
    fn same_account_non_own_zero_pending_and_other_currency_are_never_paired() {
        let f = fixture();
        let out = raw_booked(&f.conn, f.own_a, "2026-03-01", -5_000, "TRASPASO");
        raw_booked(&f.conn, f.own_a, "2026-03-01", 5_000, "TRASPASO"); // same account
        raw_booked(&f.conn, f.external, "2026-03-01", 5_000, "TRASPASO"); // not own
        let usd = raw_booked(&f.conn, f.own_b, "2026-03-01", 5_000, "TRASPASO");
        f.conn
            .execute(
                "UPDATE transactions SET currency = 'USD' WHERE id = ?1",
                [usd],
            )
            .unwrap();
        let pend = raw_booked(&f.conn, f.own_b, "2026-03-01", 5_000, "TRASPASO");
        f.conn
            .execute(
                "UPDATE transactions SET status = 'pending' WHERE id = ?1",
                [pend],
            )
            .unwrap();
        assert!(detect_internal_transfers(&f.conn, &[out])
            .unwrap()
            .is_empty());

        let z1 = raw_booked(&f.conn, f.own_a, "2026-03-05", 0, "TRASPASO");
        raw_booked(&f.conn, f.own_b, "2026-03-05", 0, "TRASPASO");
        assert!(detect_internal_transfers(&f.conn, &[z1])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn manual_category_is_respected_unless_it_is_the_transfer_category() {
        let f = fixture();
        let groceries = category_id(&f.conn, "food.groceries");
        let transfer = category_id(&f.conn, "transfer.internal");
        let out = raw_booked(&f.conn, f.own_a, "2026-03-01", -5_000, "TRASPASO");
        let inn = raw_booked(&f.conn, f.own_b, "2026-03-01", 5_000, "TRASPASO");
        f.conn
            .execute("UPDATE transactions SET category_id = ?1, category_source = 'manual' WHERE id = ?2", [groceries, inn])
            .unwrap();
        assert!(detect_internal_transfers(&f.conn, &[out])
            .unwrap()
            .is_empty());
        assert!(detect_internal_transfers(&f.conn, &[inn])
            .unwrap()
            .is_empty());

        f.conn
            .execute(
                "UPDATE transactions SET category_id = ?1 WHERE id = ?2",
                [transfer, inn],
            )
            .unwrap();
        assert_eq!(
            detect_internal_transfers(&f.conn, &[out]).unwrap(),
            vec![(out, inn)]
        );
        assert_eq!(source_of(&f, inn), "transfer");
    }

    #[test]
    fn unlink_resets_both_sides_and_recategorizes() {
        let f = fixture();
        let out = raw_booked(&f.conn, f.own_a, "2026-03-01", -5_000, "TRASPASO AHORRO");
        let inn = raw_booked(&f.conn, f.own_b, "2026-03-01", 5_000, "TRASPASO AHORRO");
        detect_internal_transfers(&f.conn, &[out]).unwrap();
        let savings = category_id(&f.conn, "finance.savings_investment");
        rules::create_manual_rule(
            &f.conn,
            &rules::NewRule::contains("traspaso ahorro", savings),
        )
        .unwrap();

        let reset = unlink_transfer(&f.conn, inn).unwrap();
        assert_eq!(reset.len(), 2);
        for id in [out, inn] {
            assert_eq!(
                int_of(
                    &f.conn,
                    "SELECT transfer_peer_id FROM transactions WHERE id = ?1",
                    id
                ),
                None
            );
            assert_eq!(source_of(&f, id), "rule");
            assert_eq!(
                int_of(
                    &f.conn,
                    "SELECT category_id FROM transactions WHERE id = ?1",
                    id
                ),
                Some(savings)
            );
        }
    }

    fn linked(f: &Fixture) -> i64 {
        count(&f.conn, "SELECT count(*) FROM transactions WHERE transfer_peer_id IS NOT NULL")
    }

    fn bank(f: &mut Fixture, account: i64, tx: crate::model::NewTransaction) {
        use crate::ingest::{ingest, IngestOrigin};
        ingest(&mut f.conn, account, vec![tx], crate::model::TxSource::Bank, IngestOrigin::None)
            .unwrap();
    }

    // Audit F5.
    #[test]
    fn equal_amounts_without_text_evidence_are_only_suggested() {
        let f = fixture();
        let out = raw_booked(&f.conn, f.own_a, "2026-03-01", -2_000, "COMPRA SUPERMERCADOS NORTE");
        let inn = raw_booked(&f.conn, f.own_b, "2026-03-02", 2_000, "BIZUM DE ANA DEMO");
        assert!(detect_internal_transfers(&f.conn, &[out]).unwrap().is_empty());
        assert_eq!(suggestions(&f.conn).unwrap(), vec![(out, inn)]);
    }

    #[test]
    fn text_evidence_table() {
        let cases = [
            ("TRASPASO A AHORRO", "ABONO", true),
            ("TRANSFERENCIA A FAVOR DE ANA DEMO", "TRANSFERENCIA DE ANA DEMO", true),
            ("TRANSFERENCIA A CUENTA 4321", "ABONO", true),
            ("ENVIO ENTRE CUENTAS", "ABONO", true),
            ("TRANSFERENCIA A FAVOR DE ANA DEMO", "INGRESO EN EFECTIVO", false),
            ("COMPRA 4321", "ABONO", false),
            ("TRASPASO", "BIZUM DE ANA DEMO", false),
        ];
        for (out_text, in_text, expected) in cases {
            let f = fixture();
            f.conn
                .execute("UPDATE accounts SET display_suffix = '4321' WHERE id = ?1", [f.own_b])
                .unwrap();
            let out = raw_booked(&f.conn, f.own_a, "2026-03-01", -2_000, out_text);
            raw_booked(&f.conn, f.own_b, "2026-03-01", 2_000, in_text);
            let found = detect_internal_transfers(&f.conn, &[out]).unwrap();
            assert_eq!(!found.is_empty(), expected, "{out_text} / {in_text}");
        }
    }

    #[test]
    fn a_suggestion_can_be_confirmed_or_rejected_for_good() {
        let f = fixture();
        let out = raw_booked(&f.conn, f.own_a, "2026-03-01", -2_000, "ENVIO");
        let first = raw_booked(&f.conn, f.own_b, "2026-03-01", 2_000, "ABONO");
        let second = raw_booked(&f.conn, f.own_b, "2026-03-02", 2_000, "ABONO DOS");
        assert_eq!(suggestions(&f.conn).unwrap(), vec![(out, first)]);

        reject(&f.conn, out, first).unwrap();
        assert_eq!(suggestions(&f.conn).unwrap(), vec![(out, second)]);

        assert!(confirm(&f.conn, out, second).unwrap());
        assert_eq!(linked(&f), 2);
        assert!(suggestions(&f.conn).unwrap().is_empty());
        // A stale request (already linked) is refused.
        assert!(!confirm(&f.conn, out, first).unwrap());
    }

    // Audit F4.
    #[test]
    fn a_bank_change_of_amount_breaks_the_link() {
        let mut f = fixture();
        let (a, b) = (f.own_a, f.own_b);
        let mut out = with_ref(booked("2026-03-01", -10_000, "TRASPASO"), "R1");
        bank(&mut f, a, out.clone());
        bank(&mut f, b, booked("2026-03-01", 10_000, "TRASPASO"));
        assert_eq!(linked(&f), 2);
        out.amount_cents = -12_000;
        bank(&mut f, a, out);
        assert_eq!(linked(&f), 0);
        assert_eq!(count(&f.conn, "SELECT count(*) FROM transactions WHERE category_source = 'transfer'"), 0);
    }

    #[test]
    fn a_broken_peer_is_matched_again_with_the_changed_row_or_another() {
        let mut f = fixture();
        let (a, b) = (f.own_a, f.own_b);
        let mut out = with_ref(booked("2026-03-01", -10_000, "TRASPASO"), "R1");
        bank(&mut f, a, out.clone());
        bank(&mut f, b, booked("2026-03-01", 10_000, "TRASPASO"));
        out.booking_date = Some("2026-03-02".into());
        bank(&mut f, a, out);
        assert_eq!(linked(&f), 2);
    }

    // Audit F6.
    #[test]
    fn an_unlinked_pair_stays_unlinked_after_a_bank_update() {
        let mut f = fixture();
        let (a, b) = (f.own_a, f.own_b);
        let mut out = with_ref(booked("2026-03-01", -2_000, "TRASPASO"), "R1");
        bank(&mut f, a, out.clone());
        bank(&mut f, b, booked("2026-03-01", 2_000, "TRASPASO"));
        let id = int_of(&f.conn, "SELECT id FROM transactions WHERE amount_cents < ?1", 0).unwrap();
        unlink_transfer(&f.conn, id).unwrap();
        out.description = "TRASPASO MADRID".into();
        bank(&mut f, a, out);
        assert_eq!(linked(&f), 0);
        assert!(suggestions(&f.conn).unwrap().is_empty());
    }
}
