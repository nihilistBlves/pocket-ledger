//! Labels from the ledger to the rule and back. Every reply is invented.

use std::sync::{Mutex, MutexGuard};

use rusqlite::{params, Connection};
use serde_json::{json, Value};

use crate::keystore::MemoryStore;
use crate::ledger::{self, RuleInput, TxFilter};
use crate::test_support::{category_id, count, raw_booked};

use super::client::Failure;
use super::labels::{decide, evaluate, overview, suggest, undo, Decision, Outcome};
use super::settings::{self, PauseReason};
use super::tests::{options, ready, rows, Fake, Step, NOW};
use super::{key, AiError, Feature};

struct Desk {
    db: Mutex<Connection>,
    store: MemoryStore,
    account: i64,
}

impl Desk {
    fn new() -> Self {
        let (db, store) = ready();
        let account = {
            let conn = db.lock().unwrap();
            conn.execute("INSERT INTO accounts (name) VALUES ('Cuenta demo')", [])
                .unwrap();
            conn.last_insert_rowid()
        };
        Self { db, store, account }
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap()
    }

    fn cat(&self, key: &str) -> i64 {
        category_id(&self.conn(), key)
    }

    fn add(&self, cents: i64, text: &str) -> i64 {
        raw_booked(&self.conn(), self.account, "2027-01-10", cents, text)
    }

    /// `(category, source)` of a movement.
    fn of(&self, tx: i64) -> (Option<i64>, String) {
        self.conn()
            .query_row(
                "SELECT category_id, category_source FROM transactions WHERE id = ?1",
                [tx],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    }

    fn marked(&self, tx: i64) -> bool {
        let page = ledger::list_transactions(&self.conn(), &TxFilter::default()).unwrap();
        page.rows.iter().find(|r| r.id == tx).unwrap().ai_label
    }

    async fn ask(&self, fake: &Fake) -> Result<Outcome, AiError> {
        self.ask_up_to(fake, usize::MAX).await
    }

    async fn ask_up_to(&self, fake: &Fake, max: usize) -> Result<Outcome, AiError> {
        suggest(&self.db, &self.store, |_| Ok(fake.clone()), &options(), max).await
    }

    fn view(&self) -> super::labels::Overview {
        overview(&self.conn(), &self.store, NOW).unwrap()
    }

    fn status(&self) -> Vec<String> {
        self.conn()
            .prepare("SELECT status FROM ai_labels ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}

/// A reply with `(id, category, confidence)`.
fn reply(labels: &[(u32, i64, i64)]) -> Step {
    let labels: Vec<Value> = labels
        .iter()
        .map(|(id, category, confidence)| {
            json!({"id": id, "category_id": category, "confidence": confidence,
                   "merchant_name": format!("Tienda {id}")})
        })
        .collect();
    Step::Reply(Some(json!({ "labels": labels })))
}

fn sent(fake: &Fake) -> Vec<Value> {
    fake.sent
        .lock()
        .unwrap()
        .iter()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

fn merchants_of(request: &Value) -> Vec<&str> {
    request["movements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["merchant"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn confidence_decides_between_applying_proposing_and_nothing() {
    let desk = Desk::new();
    let cafes = desk.cat("food.cafes");
    let high = desk.add(-345, "COMPRA TARJ. 1234 TREBOLINA");
    let again = desk.add(-400, "COMPRA TARJ. 1234 TREBOLINA");
    let medium = desk.add(-900, "COMPRA TARJ. 1234 XYLOFANTE");
    let low = desk.add(-900, "COMPRA TARJ. 1234 CALABACINA");

    let fake = Fake::with([reply(&[(1, cafes, 95), (2, cafes, 75), (3, cafes, 30)])]);
    let outcome = desk.ask(&fake).await.unwrap();
    assert_eq!(
        outcome,
        Outcome {
            asked: 3,
            applied: 1,
            proposed: 1,
            left: 1,
            movements: 2,
            ..Outcome::default()
        }
    );
    assert_eq!(
        merchants_of(&sent(&fake)[0]),
        ["TREBOLINA", "XYLOFANTE", "CALABACINA"]
    );

    for tx in [high, again] {
        assert_eq!(desk.of(tx), (Some(cafes), "learned".to_owned()));
        assert!(desk.marked(tx));
    }
    for tx in [medium, low] {
        assert_eq!(desk.of(tx), (None, "none".to_owned()));
        assert!(!desk.marked(tx));
    }
    let view = desk.view();
    assert_eq!((view.applied_rules, view.applied_movements), (1, 2));
    assert_eq!(view.proposals.len(), 1);
    assert_eq!(view.proposals[0].name.as_deref(), Some("Tienda 2"));
    assert!(ledger::list_rules(&desk.conn()).unwrap()[0].ai);

    // The next purchase is free, and marked too.
    let next = desk.add(-200, "COMPRA TARJ. 1234 TREBOLINA");
    crate::rules::categorize(&desk.conn(), &[next]).unwrap();
    assert!(desk.marked(next));
}

#[tokio::test]
async fn people_transfers_and_bizum_are_never_sent() {
    let desk = Desk::new();
    for text in [
        "BIZUM DE Ana Demo cena",
        "BIZUM A FAVOR DE Xylofante",
        "TRANSFERENCIA A FAVOR DE Alquileres Demo SL",
        "COMPRA TARJ. 1234 ITZIAR XYLOFANTE",
        "RECIBO Xylofante",
        "regalo de Xylofante",
    ] {
        desk.add(-1_000, text);
    }
    assert_eq!(desk.view().merchants, 0);
    let fake = Fake::default();
    assert_eq!(desk.ask(&fake).await.unwrap(), Outcome::default());
    assert_eq!(fake.calls(), 0);
}

#[tokio::test]
async fn invalid_answers_are_discarded() {
    let desk = Desk::new();
    let cafes = desk.cat("food.cafes");
    for name in ["AAAB", "AAAC", "AAAD", "AAAE", "AAAF", "AAAG", "AAAH"] {
        desk.add(-500, &format!("COMPRA TARJ. 1234 {name}"));
    }
    let fake = Fake::with([reply(&[
        (1, 999_999, 99),                       // unknown category
        (2, desk.cat("transfer.internal"), 99), // transfer
        (3, desk.cat("uncategorized"), 99),     // system
        (4, desk.cat("income.salary"), 99),     // wrong direction
        (5, cafes, 101),                        // not a confidence
        (6, cafes, 99),                         // two answers for one merchant
        (6, cafes, 98),
        (77, cafes, 99), // never asked about
        (0, cafes, 99),
    ])]);
    let outcome = desk.ask(&fake).await.unwrap();
    assert_eq!((outcome.applied, outcome.proposed, outcome.left), (0, 0, 7));
    assert_eq!(outcome.discarded, 8);
    assert_eq!(count(&desk.conn(), "SELECT count(*) FROM rules"), 0);
}

#[tokio::test]
async fn only_categories_of_the_direction_are_offered() {
    let desk = Desk::new();
    let salary = desk.cat("income.salary");
    desk.add(-500, "COMPRA TARJ. 1234 TREBOLINA");
    let income = desk.add(150_000, "NOMINA");
    desk.conn()
        .execute(
            "UPDATE transactions SET counterparty = 'Empresa Demo SL' WHERE id = ?1",
            [income],
        )
        .unwrap();
    let fake = Fake::with([reply(&[]), reply(&[(1, salary, 97)])]);
    desk.ask(&fake).await.unwrap();
    let requests = sent(&fake);
    let names = |request: &Value| request["categories"].to_string();
    assert!(names(&requests[0]).contains("Alimentación / Supermercado"));
    assert!(!names(&requests[0]).contains("Nómina"));
    assert!(names(&requests[1]).contains("Ingresos / Nómina"));
    for request in &requests {
        assert!(!names(request).contains("Transferencias") && !names(request).contains("Sin cat"));
    }
    assert_eq!(desk.of(income).0, Some(salary));
}

#[tokio::test]
async fn merchant_names_from_claude_are_cleaned() {
    let desk = Desk::new();
    let cafes = desk.cat("food.cafes");
    desk.add(-500, "COMPRA TARJ. 1234 TREBOLINA");
    desk.add(-500, "COMPRA TARJ. 1234 XYLOFANTE");
    let evil = format!("<b>Tre\u{202e}bolina</b>\n{}", "x".repeat(200));
    let labels = json!({"labels": [
        {"id": 1, "category_id": cafes, "confidence": 70, "merchant_name": evil},
        {"id": 2, "category_id": cafes, "confidence": 70, "merchant_name": "PERSONA_1"},
    ]});
    desk.ask(&Fake::with([Step::Reply(Some(labels))]))
        .await
        .unwrap();
    let proposals = desk.view().proposals;
    let name = proposals[0].name.as_deref().unwrap();
    assert!(
        name.starts_with("b Tre bolina b x") && name.chars().count() <= 40,
        "{name}"
    );
    assert_eq!(proposals[1].name, None);
}

#[tokio::test]
async fn unchanged_input_is_never_paid_for_twice() {
    let desk = Desk::new();
    let cafes = desk.cat("food.cafes");
    desk.add(-500, "COMPRA TARJ. 1234 TREBOLINA");
    desk.add(-500, "COMPRA TARJ. 1234 XYLOFANTE");
    desk.add(-500, "COMPRA TARJ. 1234 CALABACINA");
    // Applied, proposed and not answered at all.
    desk.ask(&Fake::with([reply(&[(1, cafes, 95), (2, cafes, 70)])]))
        .await
        .unwrap();
    // More purchases, also with other amounts, change nothing.
    desk.add(-98_700, "COMPRA TARJ. 1234 CALABACINA");
    let fake = Fake::default();
    assert_eq!(desk.ask(&fake).await.unwrap().asked, 0);
    assert_eq!(fake.calls(), 0);

    // With another category to choose from, the one left unanswered is worth asking.
    ledger::create_category(&desk.conn(), None, "Calabazas", Some("expense")).unwrap();
    let fake = Fake::with([reply(&[])]);
    assert_eq!(desk.ask(&fake).await.unwrap().asked, 1);
    assert_eq!(merchants_of(&sent(&fake)[0]), ["CALABACINA"]);

    // And with another prompt or model.
    desk.conn()
        .execute(
            "UPDATE ai_labels SET prompt_version = prompt_version - 1",
            [],
        )
        .unwrap();
    assert_eq!(desk.view().merchants, 1);
}

#[tokio::test]
async fn rules_and_categories_of_the_owner_win() {
    let desk = Desk::new();
    let (cafes, gifts, tech) = (
        desk.cat("food.cafes"),
        desk.cat("shopping.gifts"),
        desk.cat("shopping.tech"),
    );
    let by_hand = desk.add(-500, "COMPRA TARJ. 1234 TREBOLINA");
    let same = desk.add(-500, "COMPRA TARJ. 1234 TREBOLINA");
    ledger::set_category(&desk.conn(), by_hand, gifts, false).unwrap();
    // A rule that has not been run over the old movements yet.
    desk.add(-500, "COMPRA TARJ. 1234 XYLOFANTE NORTE");
    let rule = crate::rules::NewRule::contains("XYLOFANTE", gifts);
    crate::rules::create_manual_rule(&desk.conn(), &rule).unwrap();
    let asked = desk.add(-500, "COMPRA TARJ. 1234 CALABACINA NORTE");

    let fake = Fake::with([reply(&[(1, cafes, 99)])]);
    desk.ask(&fake).await.unwrap();
    assert_eq!(merchants_of(&sent(&fake)[0]), ["CALABACINA NORTE"]);
    assert_eq!(desk.of(by_hand), (Some(gifts), "manual".to_owned()));
    assert_eq!(desk.of(same), (Some(gifts), "learned".to_owned()));
    assert!(!desk.marked(same));
    assert!(desk.marked(asked));

    // A learned rule of the owner beats a longer one of AI.
    let other = desk.add(-500, "COMPRA TARJ. 1234 CALABACINA");
    ledger::set_category(&desk.conn(), other, tech, false).unwrap();
    let next = desk.add(-500, "COMPRA TARJ. 1234 CALABACINA NORTE");
    crate::rules::categorize(&desk.conn(), &[next]).unwrap();
    assert_eq!(desk.of(next).0, Some(tech));
}

#[tokio::test]
async fn what_the_owner_does_during_the_request_wins() {
    let desk = Desk::new();
    let (cafes, gifts) = (desk.cat("food.cafes"), desk.cat("shopping.gifts"));
    let tx = desk.add(-500, "COMPRA TARJ. 1234 TREBOLINA");
    desk.add(-500, "COMPRA TARJ. 1234 TREBOLINA");
    // The fake yields once before it replies: the database is free meanwhile.
    let fake = Fake::with([reply(&[(1, cafes, 99)])]);
    let (outcome, ()) = tokio::join!(desk.ask(&fake), async {
        ledger::set_category(&desk.conn(), tx, gifts, false).unwrap();
    });
    assert_eq!(outcome.unwrap().applied, 0);
    assert_eq!(desk.of(tx), (Some(gifts), "manual".to_owned()));
    assert_eq!(desk.view().applied_rules, 0);
}

#[tokio::test]
async fn a_correction_repoints_the_rule_and_becomes_an_example() {
    let desk = Desk::new();
    let (cafes, tech) = (desk.cat("food.cafes"), desk.cat("shopping.tech"));
    let tx = desk.add(-500, "COMPRA TARJ. 1234 TREBOLINA PACO MODA");
    let other = desk.add(-700, "COMPRA TARJ. 1234 TREBOLINA PACO MODA");
    desk.ask(&Fake::with([reply(&[(1, cafes, 95)])]))
        .await
        .unwrap();

    let changed = ledger::set_category(&desk.conn(), tx, tech, false).unwrap();
    assert_eq!(changed.recategorized, 1);
    assert_eq!(desk.of(other).0, Some(tech));
    assert!(!desk.marked(other), "it is the owner's now");
    assert_eq!(count(&desk.conn(), "SELECT count(*) FROM rules"), 1);
    assert_eq!(count(&desk.conn(), "SELECT priority FROM rules"), 0);
    assert_eq!(desk.status(), ["corrected"]);

    desk.add(-500, "COMPRA TARJ. 1234 CALABACINA");
    let fake = Fake::with([reply(&[])]);
    desk.ask(&fake).await.unwrap();
    let example = &sent(&fake)[0]["examples"][0];
    // Redacted like everything else.
    assert_eq!(example["merchant"], "PERSONA_1 MODA");
    assert_eq!(example["category_id"], tech);
    assert_eq!(undo(&desk.conn()).unwrap().rules, 0);
    assert_eq!(desk.of(other).0, Some(tech));
}

#[tokio::test]
async fn the_owner_reviews_proposals() {
    let desk = Desk::new();
    let (cafes, tech) = (desk.cat("food.cafes"), desk.cat("shopping.tech"));
    let txs: Vec<i64> = ["AAAB", "AAAC", "AAAD"]
        .iter()
        .map(|n| desk.add(-500, &format!("COMPRA TARJ. 1234 {n}")))
        .collect();
    desk.ask(&Fake::with([reply(&[
        (1, cafes, 70),
        (2, cafes, 70),
        (3, cafes, 70),
    ])]))
    .await
    .unwrap();
    let ids: Vec<i64> = desk.view().proposals.iter().map(|p| p.id).collect();
    {
        let conn = desk.conn();
        let transfer = category_id(&conn, "transfer.internal");
        assert!(decide(&conn, ids[1], Decision::Change(transfer)).is_err());
        assert_eq!(decide(&conn, ids[0], Decision::Accept).unwrap(), 1);
        assert_eq!(decide(&conn, ids[1], Decision::Change(tech)).unwrap(), 1);
        assert_eq!(decide(&conn, ids[2], Decision::Reject).unwrap(), 0);
        assert!(
            decide(&conn, ids[0], Decision::Accept).is_err(),
            "already answered"
        );
    }
    assert_eq!(desk.of(txs[0]).0, Some(cafes));
    assert_eq!(desk.of(txs[1]).0, Some(tech));
    assert_eq!(desk.of(txs[2]).0, None);
    assert_eq!(desk.status(), ["accepted", "corrected", "rejected"]);
    assert!(txs.iter().all(|tx| !desk.marked(*tx)));

    // A rejection is remembered, whatever changes.
    desk.conn()
        .execute(
            "UPDATE ai_labels SET prompt_version = 0, input_hash = ''",
            [],
        )
        .unwrap();
    let view = desk.view();
    assert_eq!((view.merchants, view.proposals.len()), (0, 0));
}

#[tokio::test]
async fn undoing_takes_back_only_what_ai_put() {
    let desk = Desk::new();
    let (cafes, gifts) = (desk.cat("food.cafes"), desk.cat("shopping.gifts"));
    let applied = desk.add(-500, "COMPRA TARJ. 1234 AAAB");
    let accepted = desk.add(-500, "COMPRA TARJ. 1234 AAAC");
    let manual = desk.add(-500, "COMPRA TARJ. 1234 AAAD");
    let learned = desk.add(-500, "COMPRA TARJ. 1234 AAAD");
    ledger::set_category(&desk.conn(), manual, gifts, false).unwrap();
    desk.ask(&Fake::with([reply(&[(1, cafes, 95), (2, cafes, 70)])]))
        .await
        .unwrap();
    let proposal = desk.view().proposals[0].id;
    decide(&desk.conn(), proposal, Decision::Accept).unwrap();

    let undone = undo(&desk.conn()).unwrap();
    assert_eq!((undone.rules, undone.movements), (1, 1));
    assert_eq!(desk.of(applied), (None, "none".to_owned()));
    assert_eq!(desk.of(accepted), (Some(cafes), "learned".to_owned()));
    assert_eq!(desk.of(manual), (Some(gifts), "manual".to_owned()));
    assert_eq!(desk.of(learned), (Some(gifts), "learned".to_owned()));

    // It waits for review instead of being asked again.
    let view = desk.view();
    assert_eq!(
        (view.merchants, view.proposals.len(), view.applied_rules),
        (0, 1, 0)
    );
    decide(&desk.conn(), view.proposals[0].id, Decision::Accept).unwrap();
    assert_eq!(desk.of(applied).0, Some(cafes));
}

#[tokio::test]
async fn an_ai_rule_never_replaces_a_category_that_was_already_there() {
    let desk = Desk::new();
    let (cafes, gifts) = (desk.cat("food.cafes"), desk.cat("shopping.gifts"));
    // A category that came from a rule deleted later.
    let old = desk.add(-500, "COMPRA TARJ. 1234 TREBOLINA");
    desk.conn()
        .execute(
            "UPDATE transactions SET category_id = ?1, category_source = 'rule' WHERE id = ?2",
            params![gifts, old],
        )
        .unwrap();
    desk.add(-500, "COMPRA TARJ. 1234 TREBOLINA");
    desk.ask(&Fake::with([reply(&[(1, cafes, 95)])]))
        .await
        .unwrap();
    crate::rules::categorize(&desk.conn(), &[old]).unwrap();
    assert_eq!(desk.of(old).0, Some(gifts));
}

#[tokio::test]
async fn editing_or_deleting_the_rule_in_reglas_makes_it_the_owners() {
    let desk = Desk::new();
    let (cafes, tech) = (desk.cat("food.cafes"), desk.cat("shopping.tech"));
    let tx = desk.add(-500, "COMPRA TARJ. 1234 AAAB");
    desk.add(-500, "COMPRA TARJ. 1234 AAAC");
    desk.ask(&Fake::with([reply(&[(1, cafes, 95), (2, cafes, 95)])]))
        .await
        .unwrap();
    let rules = ledger::list_rules(&desk.conn()).unwrap();
    let find = |pattern: &str| rules.iter().find(|r| r.pattern == pattern).unwrap();
    let edited = find("AAAB");
    let input = RuleInput {
        pattern: edited.pattern.clone(),
        field: edited.field.clone(),
        match_type: edited.match_type.clone(),
        account_id: None,
        direction: edited.direction.clone(),
        category_id: tech,
        priority: 0,
    };
    let saved =
        ledger::save_rule(&desk.conn(), Some(edited.id), &input, true, "2027-01-15").unwrap();
    assert!(!saved.rule.ai);
    assert!(!desk.marked(tx));
    ledger::delete_rule(&desk.conn(), find("AAAC").id).unwrap();
    assert_eq!(desk.status(), ["corrected", "rejected"]);
}

#[tokio::test]
async fn deleting_the_category_lets_the_merchant_be_asked_again() {
    let desk = Desk::new();
    let (cafes, other) = (desk.cat("food.cafes"), desk.cat("shopping.gifts"));
    desk.add(-500, "COMPRA TARJ. 1234 TREBOLINA");
    desk.ask(&Fake::with([reply(&[(1, cafes, 70)])]))
        .await
        .unwrap();
    assert_eq!(desk.view().proposals.len(), 1);
    ledger::delete_category(&desk.conn(), cafes, other, false).unwrap();
    let view = desk.view();
    assert_eq!((view.merchants, view.proposals.len()), (1, 0));
}

#[tokio::test]
async fn batches_hold_forty_merchants_and_no_more_than_the_owner_saw() {
    let desk = Desk::new();
    for i in 0..90u8 {
        let name: String = [i / 26, i % 26]
            .iter()
            .map(|n| char::from(b'A' + n))
            .collect();
        desk.add(-500, &format!("COMPRA TARJ. 1234 QQ{name}Q"));
    }
    let view = desk.view();
    assert_eq!((view.merchants, view.requests), (90, 3));
    let fake = Fake::with([reply(&[]), reply(&[])]);
    let outcome = desk.ask_up_to(&fake, 50).await.unwrap();
    assert_eq!(outcome.asked, 50);
    let sizes: Vec<usize> = sent(&fake).iter().map(|r| merchants_of(r).len()).collect();
    assert_eq!(sizes, [40, 10]);
    assert_eq!(desk.view().merchants, 40);
}

#[tokio::test]
async fn a_failure_keeps_the_batches_that_arrived() {
    let desk = Desk::new();
    for i in 0..50u8 {
        let name: String = [i / 26, i % 26]
            .iter()
            .map(|n| char::from(b'A' + n))
            .collect();
        desk.add(-500, &format!("COMPRA TARJ. 1234 QQ{name}Q"));
    }
    let cafes = desk.cat("food.cafes");
    let fake = Fake::with([
        reply(&[(1, cafes, 95)]),
        Step::Fail(Failure::Unsent),
        Step::Fail(Failure::Unsent),
    ]);
    let outcome = desk.ask(&fake).await.unwrap();
    assert_eq!((outcome.asked, outcome.applied), (40, 1));
    assert_eq!(outcome.stopped, Some(AiError::Offline));
    assert_eq!(desk.view().merchants, 10);
    // With nothing done, it is a plain error.
    let fake = Fake::with([Step::Fail(Failure::NoCredit)]);
    assert_eq!(desk.ask(&fake).await, Err(AiError::NoCredit));
    assert_eq!(desk.view().state, "no_credit");
}

#[tokio::test]
async fn switches_pause_key_and_limit_stop_it_before_sending() {
    let desk = Desk::new();
    desk.add(-500, "COMPRA TARJ. 1234 TREBOLINA");
    let refused = || async {
        let fake = Fake::default();
        let error = desk.ask(&fake).await.unwrap_err();
        assert_eq!(fake.calls(), 0);
        (desk.view().state, error)
    };
    assert_eq!(desk.view().state, "ready");

    let limit = |micro: i64| {
        desk.conn()
            .execute("UPDATE ai_settings SET stop_microusd = ?1", [micro])
            .unwrap();
    };
    limit(10);
    assert_eq!(refused().await, ("limit", AiError::LimitReached));
    assert!(rows(&desk.db).is_empty());
    limit(12_000_000);

    settings::set_paused(&desk.conn(), Some(PauseReason::InvalidKey)).unwrap();
    assert_eq!(refused().await, ("invalid_key", AiError::InvalidKey));
    settings::set_paused(&desk.conn(), None).unwrap();

    key::delete(&desk.conn(), &desk.store).unwrap();
    assert_eq!(refused().await, ("no_key", AiError::NoKey));

    settings::set_feature(&desk.conn(), Feature::Categorization, false).unwrap();
    assert_eq!(refused().await, ("feature_off", AiError::Off));
    settings::set_enabled(&desk.conn(), false, 0, NOW).unwrap();
    assert_eq!(refused().await, ("off", AiError::Off));
}

#[tokio::test]
async fn the_evaluation_compares_with_the_owner_and_stores_nothing() {
    let desk = Desk::new();
    let (cafes, tech) = (desk.cat("food.cafes"), desk.cat("shopping.tech"));
    let mut expected = std::collections::HashMap::new();
    for (name, category, times) in [("AAAB", cafes, 7), ("AAAC", tech, 1), ("AAAD", cafes, 2)] {
        for _ in 0..times {
            let tx = desk.add(-500, &format!("COMPRA TARJ. 1234 {name}"));
            ledger::set_category(&desk.conn(), tx, category, false).unwrap();
        }
        expected.insert(name, category);
    }
    // People and transfers set by hand are left out.
    let bizum = desk.add(-500, "BIZUM A FAVOR DE Ana Demo");
    ledger::set_category(&desk.conn(), bizum, cafes, false).unwrap();
    let view = desk.view();
    // At most five movements of each merchant.
    assert_eq!(
        (view.evaluation_movements, view.evaluation_merchants),
        (8, 3)
    );

    // Right about AAAB, wrong about AAAC, unsure but right about AAAD.
    let order = {
        let conn = desk.conn();
        let mut redactor = super::redact::Redactor::from_ledger(&conn).unwrap();
        super::labels::evaluation_order(&conn, &mut redactor)
    };
    let answers: Vec<(u32, i64, i64)> = order
        .iter()
        .zip(1u32..)
        .map(|(name, id)| match name.as_str() {
            "AAAB" => (id, cafes, 95),
            "AAAC" => (id, cafes, 92),
            _ => (id, cafes, 65),
        })
        .collect();
    let before = count(&desk.conn(), "SELECT count(*) FROM rules");
    let fake = Fake::with([reply(&answers)]);
    let result = evaluate(&desk.db, &desk.store, |_| Ok(fake.clone()), &options())
        .await
        .unwrap();
    assert_eq!((result.movements, result.merchants), (8, 3));
    let at = |min: i64| {
        let row = result
            .rows
            .iter()
            .find(|r| r.min_confidence == min)
            .unwrap();
        (row.movements, row.right)
    };
    assert_eq!(at(60), (8, 7));
    assert_eq!(at(90), (6, 5));
    assert_eq!(at(95), (5, 5));

    let conn = desk.conn();
    assert_eq!(count(&conn, "SELECT count(*) FROM ai_labels"), 0);
    assert_eq!(count(&conn, "SELECT count(*) FROM rules"), before);
    let text = serde_json::to_string(&result).unwrap();
    assert!(!text.contains("AAAB") && !text.contains("TARJ"));
}
