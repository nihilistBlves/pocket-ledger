//! The criteria of section 6 of the connection plan and its error table. Every reply
//! is invented: the SDK runs on its mock transport or on [`Fake`], never the network.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anthropic::transport::mock::MockHttpClient;
use anthropic::transport::TransportError;
use rusqlite::Connection;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::db::{open_in_memory, DbKey, KEY_LEN};
use crate::keystore::{MemoryStore, SecretStore};

use super::client::{Assistant, Attempt, Failure, Labels, Request, SdkAssistant};
use super::pricing::{Model, TokenUsage};
use super::redact::{CategoryTotal, MovementText, Redactor};
use super::run::{check_key, run, Options};
use super::settings::{self, PauseReason, CONSENT_VERSION};
use super::{budget, key, AiError, Feature};

const KEY: &str = "sk-ant-fake-key-for-tests-only";
pub(super) const NOW: &str = "2027-01-15T10:00:00Z";

fn db() -> Mutex<Connection> {
    let conn = open_in_memory(&DbKey::from_bytes([0x22; KEY_LEN])).unwrap();
    Mutex::new(conn)
}

/// AI on, every feature on, a key stored.
pub(super) fn ready() -> (Mutex<Connection>, MemoryStore) {
    let db = db();
    let store = MemoryStore::new();
    {
        let conn = db.lock().unwrap();
        settings::set_enabled(&conn, true, CONSENT_VERSION, NOW).unwrap();
        for feature in Feature::ALL {
            settings::set_feature(&conn, feature, true).unwrap();
        }
        key::save(&conn, &store, KEY).unwrap();
    }
    (db, store)
}

pub(super) fn options() -> Options {
    Options {
        retry_delay: Duration::ZERO,
        ..Options::at(NOW)
    }
}

fn batch_of(movements: &[MovementText<'_>]) -> Request {
    let batch = Redactor::new(movements).label_batch(movements, &[(1, "Supermercado")]);
    Request::labels(&batch).unwrap()
}

fn one_movement() -> Request {
    batch_of(&[MovementText {
        description: "COMPRA SUPERMERCADOS NORTE",
        counterparty: None,
        amount_cents: -2_000,
    }])
}

fn labels_value() -> Value {
    json!({"labels": [{"id": 1, "category_id": 1, "confidence": 95, "merchant_name": "Norte"}]})
}

pub(super) fn usage() -> TokenUsage {
    TokenUsage {
        input: 1_000,
        output: 500,
        ..TokenUsage::default()
    }
}

fn spent(db: &Mutex<Connection>) -> u64 {
    budget::spent_in_month(&db.lock().unwrap(), NOW).unwrap()
}

pub(super) fn rows(db: &Mutex<Connection>) -> Vec<(String, Option<i64>, i64)> {
    let conn = db.lock().unwrap();
    let mut statement = conn
        .prepare("SELECT outcome, cost_microusd, reserved_microusd FROM ai_usage ORDER BY id")
        .unwrap();
    statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn paused(db: &Mutex<Connection>) -> Option<PauseReason> {
    settings::load(&db.lock().unwrap()).unwrap().paused
}

// ---- A scripted assistant ----

pub(super) enum Step {
    Reply(Option<Value>),
    Fail(Failure),
    Stall,
}

#[derive(Clone, Default)]
pub(super) struct Fake {
    steps: Arc<Mutex<VecDeque<Step>>>,
    calls: Arc<AtomicUsize>,
    /// The user content of each request sent, as Anthropic would get it.
    pub(super) sent: Arc<Mutex<Vec<String>>>,
}

impl Fake {
    pub(super) fn with(steps: impl IntoIterator<Item = Step>) -> Self {
        let fake = Fake::default();
        fake.steps.lock().unwrap().extend(steps);
        fake
    }

    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    async fn next(&self) -> Step {
        self.calls.fetch_add(1, Ordering::SeqCst);
        // Lets two concurrent requests interleave.
        tokio::task::yield_now().await;
        let step = self.steps.lock().unwrap().pop_front();
        step.expect("no step left in the fake assistant")
    }

    async fn attempt<T>(&self, parse: impl FnOnce(Value) -> Option<T>) -> Attempt<T> {
        match self.next().await {
            Step::Reply(value) => Attempt::Replied {
                usage: usage(),
                output: value.and_then(parse),
            },
            Step::Fail(failure) => Attempt::Failed(failure),
            Step::Stall => std::future::pending().await,
        }
    }
}

impl Assistant for Fake {
    async fn list_models(&self) -> Result<(), Failure> {
        match self.next().await {
            Step::Fail(failure) => Err(failure),
            _ => Ok(()),
        }
    }

    async fn ping(&self, _request: &Request) -> Attempt<()> {
        self.attempt(|_| Some(())).await
    }

    async fn send<T>(&self, request: &Request) -> Attempt<T>
    where
        T: DeserializeOwned + JsonSchema + Send + 'static,
    {
        let body = request.body().unwrap();
        let content = body["messages"][0]["content"].as_str().unwrap().to_owned();
        self.sent.lock().unwrap().push(content);
        self.attempt(|v| serde_json::from_value(v).ok()).await
    }
}

async fn label(
    db: &Mutex<Connection>,
    store: &dyn SecretStore,
    fake: &Fake,
) -> Result<Labels, AiError> {
    let fake = fake.clone();
    run(
        db,
        store,
        move |_| Ok(fake),
        Feature::Categorization,
        &one_movement(),
        &options(),
    )
    .await
}

fn ok_step() -> Step {
    Step::Reply(Some(labels_value()))
}

// ---- Nothing is sent when it must not ----

#[tokio::test]
async fn nothing_is_sent_with_ai_off_a_switch_off_or_no_key() {
    let connect = |_: Zeroizing<String>| -> Result<Fake, AiError> {
        panic!("the client must not even be built")
    };
    let attempt = |db, store| async move {
        run::<Fake, Labels>(
            db,
            store,
            connect,
            Feature::Categorization,
            &one_movement(),
            &options(),
        )
        .await
        .unwrap_err()
    };

    // Fresh install: off by default.
    let db = db();
    let store = MemoryStore::new();
    assert_eq!(attempt(&db, &store).await, AiError::Off);
    assert_eq!(
        check_key(&db, &store, connect, &options()).await,
        Err(AiError::Off)
    );

    // On, but the feature switch is off.
    settings::set_enabled(&db.lock().unwrap(), true, CONSENT_VERSION, NOW).unwrap();
    assert_eq!(attempt(&db, &store).await, AiError::Off);

    // Feature on, but no key.
    settings::set_feature(&db.lock().unwrap(), Feature::Categorization, true).unwrap();
    assert_eq!(attempt(&db, &store).await, AiError::NoKey);
    assert_eq!(
        check_key(&db, &store, connect, &options()).await,
        Err(AiError::NoKey)
    );

    // A consent given to an older text does not count.
    key::save(&db.lock().unwrap(), &store, KEY).unwrap();
    db.lock()
        .unwrap()
        .execute("UPDATE ai_settings SET consent_version = 0", [])
        .unwrap();
    assert_eq!(attempt(&db, &store).await, AiError::Off);
    assert!(rows(&db).is_empty());
}

#[test]
fn consent_must_be_to_the_current_text() {
    let db = db();
    let conn = db.lock().unwrap();
    assert!(!settings::load(&conn).unwrap().enabled);
    assert_eq!(
        settings::set_enabled(&conn, true, CONSENT_VERSION + 1, NOW),
        Err(AiError::Off)
    );
    assert!(!settings::load(&conn).unwrap().enabled);
}

// ---- Money ----

#[tokio::test]
async fn a_successful_request_is_settled_with_its_real_usage() {
    let (db, store) = ready();
    let fake = Fake::with([ok_step()]);
    let labels = label(&db, &store, &fake).await.unwrap();
    assert_eq!(labels.labels[0].category_id, 1);

    let cost = Model::Haiku55.cost(usage());
    let [(outcome, settled, reserved)] = &rows(&db)[..] else {
        panic!("one row expected")
    };
    assert_eq!(outcome, "ok");
    assert_eq!(*settled, Some(cost as i64));
    assert!(*reserved > cost as i64);
    assert_eq!(spent(&db), cost);
}

#[tokio::test]
async fn the_reservation_covers_the_worst_case_of_both_attempts() {
    let (db, store) = ready();
    let request = one_movement();
    let one = Model::Haiku55.cost(TokenUsage {
        input: request.input_tokens_upper_bound().unwrap(),
        output: request.max_tokens(),
        ..TokenUsage::default()
    });
    label(&db, &store, &Fake::with([ok_step()])).await.unwrap();
    assert_eq!(rows(&db)[0].2, 2 * one as i64);
}

#[tokio::test]
async fn two_simultaneous_requests_cannot_pass_the_limit_together() {
    let (db, store) = ready();
    // Room for one reservation only.
    label(&db, &store, &Fake::with([ok_step()])).await.unwrap();
    let reserved = rows(&db)[0].2;
    db.lock()
        .unwrap()
        .execute_batch(&format!(
            "DELETE FROM ai_usage; UPDATE ai_settings SET stop_microusd = {}",
            reserved + reserved / 2
        ))
        .unwrap();

    let fake = Fake::with([ok_step(), ok_step()]);
    let (first, second) = tokio::join!(label(&db, &store, &fake), label(&db, &store, &fake));
    let results = [first.map(|_| ()), second.map(|_| ())];
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(results.contains(&Err(AiError::LimitReached)));
    assert_eq!(fake.calls(), 1);
    assert_eq!(rows(&db).len(), 1);
}

#[tokio::test]
async fn a_dropped_request_keeps_its_reservation() {
    let (db, store) = ready();
    let fake = Fake::with([Step::Stall]);
    let dropped = tokio::time::timeout(Duration::from_millis(50), label(&db, &store, &fake)).await;
    assert!(dropped.is_err());
    let [(outcome, settled, reserved)] = &rows(&db)[..] else {
        panic!("one row expected")
    };
    assert_eq!((outcome.as_str(), *settled), ("pending", None));
    assert_eq!(spent(&db), *reserved as u64);
    // And the database is not locked by it.
    assert!(db.try_lock().is_ok());
}

#[tokio::test]
async fn the_database_is_not_locked_while_waiting() {
    let (db, store) = ready();
    let fake = Fake::with([Step::Stall]);
    tokio::select! {
        _ = label(&db, &store, &fake) => panic!("the fake never replies"),
        () = tokio::time::sleep(Duration::from_millis(50)) => assert!(db.try_lock().is_ok()),
    }
}

#[tokio::test]
async fn the_notice_limit_stops_only_unconfirmed_chat_and_the_stop_limit_everything() {
    let (db, store) = ready();
    db.lock()
        .unwrap()
        .execute(
            "INSERT INTO ai_usage (created_at, feature, model, reserved_microusd, cost_microusd)
             VALUES (?1, 'chat', 'claude-opus-5-6', 0, 10000000)",
            [NOW],
        )
        .unwrap();

    let chat = |confirmed: bool, fake: Fake| {
        let (db, store) = (&db, &store);
        async move {
            run::<Fake, Labels>(
                db,
                store,
                move |_| Ok(fake),
                Feature::Chat,
                &one_movement(),
                &Options {
                    over_notice_confirmed: confirmed,
                    ..options()
                },
            )
            .await
            .map(|_| ())
        }
    };
    assert_eq!(
        chat(false, Fake::default()).await,
        Err(AiError::NeedsConfirmation)
    );
    assert_eq!(chat(true, Fake::with([ok_step()])).await, Ok(()));
    assert!(label(&db, &store, &Fake::with([ok_step()])).await.is_ok());

    db.lock()
        .unwrap()
        .execute(
            "UPDATE ai_usage SET cost_microusd = 12000000 WHERE id = 1",
            [],
        )
        .unwrap();
    assert_eq!(
        label(&db, &store, &Fake::default()).await.unwrap_err(),
        AiError::LimitReached
    );
}

#[test]
fn spending_counts_by_calendar_month() {
    let db = db();
    let conn = db.lock().unwrap();
    conn.execute_batch(
        "INSERT INTO ai_usage (created_at, feature, model, reserved_microusd, cost_microusd)
         VALUES ('2026-12-31T23:59:59Z', 'chat', 'm', 9, 7),
                ('2027-01-01T00:00:00Z', 'chat', 'm', 9, 5),
                ('2027-01-02T00:00:00Z', 'categorization', 'm', 3, NULL);",
    )
    .unwrap();
    assert_eq!(budget::spent_in_month(&conn, NOW).unwrap(), 8);
    assert_eq!(
        budget::spent_by_feature(&conn, NOW).unwrap(),
        vec![("categorization".to_owned(), 3), ("chat".to_owned(), 5)]
    );
}

#[tokio::test]
async fn a_request_too_large_for_haiku_is_refused_before_reserving() {
    let (db, store) = ready();
    // A category name is sent whole.
    let long = "a".repeat(120_000);
    let batch = Redactor::default().label_batch(&[], &[(1, &long)]);
    let request = Request::labels(&batch).unwrap();
    let error = run::<Fake, Labels>(
        &db,
        &store,
        |_| Ok(Fake::default()),
        Feature::Categorization,
        &request,
        &options(),
    )
    .await
    .unwrap_err();
    assert_eq!(error, AiError::TooLarge);
    assert!(rows(&db).is_empty());
}

// ---- The error table ----

#[tokio::test]
async fn an_invalid_key_pauses_ai_until_it_is_replaced() {
    let (db, store) = ready();
    let fake = Fake::with([Step::Fail(Failure::InvalidKey)]);
    assert_eq!(
        label(&db, &store, &fake).await.unwrap_err(),
        AiError::InvalidKey
    );
    assert_eq!(fake.calls(), 1, "no retry");
    assert_eq!(paused(&db), Some(PauseReason::InvalidKey));
    assert_eq!(rows(&db)[0], ("failed".to_owned(), Some(0), rows(&db)[0].2));

    assert_eq!(
        label(&db, &store, &Fake::default()).await.unwrap_err(),
        AiError::InvalidKey
    );
    key::save(&db.lock().unwrap(), &store, KEY).unwrap();
    assert_eq!(paused(&db), None);
}

#[tokio::test]
async fn no_credit_pauses_ai_until_a_check_succeeds() {
    let (db, store) = ready();
    let fake = Fake::with([Step::Fail(Failure::NoCredit)]);
    assert_eq!(
        label(&db, &store, &fake).await.unwrap_err(),
        AiError::NoCredit
    );
    assert_eq!(spent(&db), 0, "nothing extra was charged");
    assert_eq!(paused(&db), Some(PauseReason::NoCredit));

    let check = Fake::with([ok_step(), ok_step()]);
    check_key(&db, &store, move |_| Ok(check), &options())
        .await
        .unwrap();
    assert_eq!(paused(&db), None);
    let conn = db.lock().unwrap();
    let by_feature = budget::spent_by_feature(&conn, NOW).unwrap();
    assert!(by_feature
        .iter()
        .any(|(f, cost)| f == "key_check" && *cost > 0));
}

#[tokio::test]
async fn a_busy_server_gets_one_retry() {
    let (db, store) = ready();
    let fake = Fake::with([Step::Fail(Failure::Busy(None)), ok_step()]);
    label(&db, &store, &fake).await.unwrap();
    assert_eq!(fake.calls(), 2);
    assert_eq!(spent(&db), Model::Haiku55.cost(usage()));

    let fake = Fake::with([
        Step::Fail(Failure::Busy(Some(Duration::ZERO))),
        Step::Fail(Failure::Busy(None)),
    ]);
    assert_eq!(label(&db, &store, &fake).await.unwrap_err(), AiError::Busy);
    assert_eq!(fake.calls(), 2);
    assert_eq!(rows(&db)[1].1, Some(0));
    assert_eq!(paused(&db), None);
}

#[tokio::test]
async fn an_attempt_without_a_reply_stays_counted() {
    let (db, store) = ready();
    let fake = Fake::with([Step::Fail(Failure::Unknown), ok_step()]);
    label(&db, &store, &fake).await.unwrap();
    let [(_, settled, reserved)] = &rows(&db)[..] else {
        panic!("one row expected")
    };
    // The lost attempt at its worst case plus the real one.
    assert_eq!(
        *settled,
        Some(reserved / 2 + Model::Haiku55.cost(usage()) as i64)
    );

    let fake = Fake::with([Step::Fail(Failure::Unknown), Step::Fail(Failure::Unknown)]);
    assert_eq!(
        label(&db, &store, &fake).await.unwrap_err(),
        AiError::Offline
    );
    let (outcome, settled, reserved) = rows(&db)[1].clone();
    assert_eq!((outcome.as_str(), settled), ("unknown", Some(reserved)));
}

#[tokio::test]
async fn without_network_nothing_is_counted() {
    let (db, store) = ready();
    let fake = Fake::with([Step::Fail(Failure::Unsent), Step::Fail(Failure::Unsent)]);
    assert_eq!(
        label(&db, &store, &fake).await.unwrap_err(),
        AiError::Offline
    );
    assert_eq!(spent(&db), 0);
    assert_eq!(rows(&db)[0].0, "failed");
}

#[tokio::test]
async fn a_rejected_request_is_not_retried() {
    let (db, store) = ready();
    let fake = Fake::with([Step::Fail(Failure::Rejected)]);
    assert_eq!(
        label(&db, &store, &fake).await.unwrap_err(),
        AiError::Rejected
    );
    assert_eq!(fake.calls(), 1);
}

#[tokio::test]
async fn a_discarded_reply_is_still_paid() {
    let (db, store) = ready();
    for reply in [None, Some(json!({"nonsense": true}))] {
        let fake = Fake::with([Step::Reply(reply)]);
        assert_eq!(
            label(&db, &store, &fake).await.unwrap_err(),
            AiError::Discarded
        );
    }
    assert_eq!(spent(&db), 2 * Model::Haiku55.cost(usage()));
    assert!(rows(&db).iter().all(|row| row.0 == "discarded"));
}

// ---- The real SDK on its mock transport ----

fn message(stop_reason: &str, text: &str) -> Value {
    json!({
        "id": "msg_test", "type": "message", "role": "assistant",
        "model": "claude-haiku-5-5",
        "content": [{"type": "text", "text": text}],
        "stop_reason": stop_reason, "stop_sequence": null,
        "usage": {"input_tokens": 1000, "output_tokens": 500,
                  "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0}
    })
}

fn api_error(kind: &str, text: &str) -> Value {
    json!({"type": "error", "error": {"type": kind, "message": text}})
}

fn sdk(mock: &MockHttpClient) -> SdkAssistant {
    SdkAssistant::with_transport(KEY, mock.clone()).unwrap()
}

#[tokio::test]
async fn the_sdk_request_is_the_previewed_body_and_goes_to_the_api_host() {
    let mock = MockHttpClient::new();
    mock.push_json(200, message("end_turn", &labels_value().to_string()));
    let request = one_movement();
    let attempt = sdk(&mock).send::<Labels>(&request).await;
    assert!(
        matches!(attempt, Attempt::Replied { usage: u, output: Some(_) } if u == usage()),
        "{attempt:?}"
    );

    let sent = mock.last_request();
    assert_eq!(sent.uri.host(), Some("api.anthropic.com"));
    assert_eq!(sent.uri.path(), "/v1/messages");
    assert_eq!(sent.json(), request.body().unwrap());
    assert_eq!(sent.json()["model"], "claude-haiku-5-5");
    assert_eq!(sent.json()["output_config"]["effort"], "low");
    assert_eq!(
        sent.json()["output_config"]["format"]["type"],
        "json_schema"
    );
}

#[tokio::test]
async fn the_analysis_is_streamed_at_medium_effort() {
    let text = json!({"summary": "Gasto en {{fact:1}}.", "observations": []}).to_string();
    let mock = MockHttpClient::new();
    mock.push_events([
        (
            "message_start",
            json!({"type": "message_start", "message": {
                "id": "msg_test", "type": "message", "role": "assistant",
                "model": "claude-opus-5-6", "content": [],
                "stop_reason": null, "stop_sequence": null,
                "usage": {"input_tokens": 1000, "output_tokens": 1}
            }}),
        ),
        (
            "content_block_start",
            json!({"type": "content_block_start", "index": 0,
                   "content_block": {"type": "text", "text": ""}}),
        ),
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 0,
                   "delta": {"type": "text_delta", "text": text}}),
        ),
        (
            "content_block_stop",
            json!({"type": "content_block_stop", "index": 0}),
        ),
        (
            "message_delta",
            json!({"type": "message_delta",
                   "delta": {"stop_reason": "end_turn", "stop_sequence": null},
                   "usage": {"output_tokens": 500}}),
        ),
        ("message_stop", json!({"type": "message_stop"})),
    ]);
    let summary = Redactor::default().month_summary(
        "2026-12",
        &[CategoryTotal {
            category: "Hogar",
            total_cents: -5_000,
            movements: 2,
        }],
    );
    let request = Request::month(&summary).unwrap();
    let attempt = sdk(&mock).send::<super::client::Analysis>(&request).await;
    assert!(
        matches!(attempt, Attempt::Replied { usage: u, output: Some(_) } if u == usage()),
        "{attempt:?}"
    );
    let sent = mock.last_request().json();
    assert_eq!(sent, request.body().unwrap());
    assert_eq!(sent["stream"], true);
    assert_eq!(sent["model"], "claude-opus-5-6");
    assert_eq!(sent["output_config"]["effort"], "medium");
    assert_eq!(sent["max_tokens"], 16_000);
}

#[tokio::test]
async fn the_sdk_keeps_the_usage_of_a_cut_off_or_refused_reply() {
    for stop_reason in ["max_tokens", "refusal", "schema_enforcement_failed"] {
        let mock = MockHttpClient::new();
        mock.push_json(200, message(stop_reason, &labels_value().to_string()));
        let attempt = sdk(&mock).send::<Labels>(&one_movement()).await;
        assert!(
            matches!(attempt, Attempt::Replied { usage: u, output: None } if u == usage()),
            "{stop_reason}: {attempt:?}"
        );
    }
}

#[tokio::test]
async fn sdk_errors_map_by_status_and_make_one_attempt() {
    let cases = [
        (
            401,
            "authentication_error",
            "invalid x-api-key",
            Failure::InvalidKey,
        ),
        (403, "permission_error", "no", Failure::InvalidKey),
        (
            400,
            "invalid_request_error",
            "Your credit balance is too low to access the Anthropic API.",
            Failure::NoCredit,
        ),
        (400, "invalid_request_error", "bad field", Failure::Rejected),
        (429, "rate_limit_error", "slow down", Failure::Busy(None)),
        (500, "api_error", "boom", Failure::Busy(None)),
        (529, "overloaded_error", "busy", Failure::Busy(None)),
    ];
    for (status, kind, text, expected) in cases {
        let mock = MockHttpClient::new();
        mock.push_json(status, api_error(kind, text));
        let attempt = sdk(&mock).send::<Labels>(&one_movement()).await;
        assert!(
            matches!(attempt, Attempt::Failed(f) if f == expected),
            "{status} {text}: {attempt:?}"
        );
        assert_eq!(
            mock.requests().len(),
            1,
            "the SDK must not retry on its own"
        );
    }
}

#[tokio::test]
async fn sdk_network_errors_tell_whether_the_request_left() {
    for (error, expected) in [
        (TransportError::connect("refused"), Failure::Unsent),
        (TransportError::io("reset"), Failure::Unknown),
        (TransportError::timeout("slow"), Failure::Unknown),
    ] {
        let mock = MockHttpClient::new();
        mock.push_error(error);
        let attempt = sdk(&mock).send::<Labels>(&one_movement()).await;
        assert!(
            matches!(attempt, Attempt::Failed(f) if f == expected),
            "{attempt:?}"
        );
    }
}

#[tokio::test]
async fn the_key_check_lists_models_then_sends_one_tiny_request() {
    let (db, store) = ready();
    let mock = MockHttpClient::new();
    mock.push_json(
        200,
        json!({"data": [], "has_more": false, "first_id": null, "last_id": null}),
    );
    mock.push_json(200, message("max_tokens", "o"));
    let transport = mock.clone();
    check_key(
        &db,
        &store,
        move |key| SdkAssistant::with_transport(&key, transport),
        &options(),
    )
    .await
    .unwrap();
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].uri.path(), "/v1/models");
    assert_eq!(requests[1].json()["max_tokens"], 64);
    // The SDK sends API keys as a bearer token.
    assert_eq!(
        requests[1].header("authorization"),
        Some(format!("Bearer {KEY}").as_str())
    );
    assert!(spent(&db) < 1_000, "well under 0.001 USD");
}

// ---- Privacy ----

/// Every kind of thing that must never leave, all invented.
const SECRETS: [&str; 15] = [
    "ES00 0000 0000 0000 0000 0001",
    "ES0000000000000000000001",
    "DE99123456789012345678",
    "4000000000000002",
    "9876",
    "5555",
    "Ana Demo",
    "Demo",
    "Zubeldia",
    "cena del sabado",
    "regalo sorpresa",
    "REF99881",
    "García",
    "23,47",
    "2347",
];

fn hostile_movements() -> Vec<MovementText<'static>> {
    [
        ("BIZUM DE Ana Demo cena del sabado", Some("Ana Demo"), 2_347),
        (
            "BIZUM A FAVOR DE Itziar Zubeldia regalo sorpresa",
            None,
            -2_347,
        ),
        (
            "TRANSFERENCIA A ES00 0000 0000 0000 0000 0001 regalo sorpresa",
            Some("Itziar Zubeldia"),
            -2_347,
        ),
        ("TRANSFERENCIA ES0000000000000000000001", None, -2_347),
        (
            "COMPRA TARJ. 4000000000000002 CAFETERIA LUNA ****9876",
            None,
            -2_347,
        ),
        ("CARGO TARJETA XXXX5555 FARMACIA ANA DEMO", None, -2_347),
        (
            "RECIBO GIMNASIO CENTRO REF99881 DE99123456789012345678",
            None,
            -2_347,
        ),
        ("COMPRA TALLERES ZUBELDIA", None, -2_347),
        ("ADEUDO", Some("Suministros García SL REF 5555"), -2_347),
    ]
    .into_iter()
    .map(|(description, counterparty, amount_cents)| MovementText {
        description,
        counterparty,
        amount_cents,
    })
    .collect()
}

fn hostile_requests() -> Vec<Request> {
    let movements = hostile_movements();
    let mut redactor = Redactor::new(&movements);
    let batch = redactor.label_batch(
        &movements,
        &[
            (1, "Cosas de Ana Demo"),
            (2, "Cuenta ES0000000000000000000001"),
        ],
    );
    let summary = redactor.month_summary(
        "2026-12",
        &[CategoryTotal {
            category: "Regalos Itziar Zubeldia 4000000000000002",
            total_cents: -2_347,
            movements: 1,
        }],
    );
    vec![
        Request::labels(&batch).unwrap(),
        Request::month(&summary).unwrap(),
    ]
}

fn assert_clean(text: &str) {
    let folded = crate::normalize::normalize_text(text);
    for secret in SECRETS {
        let needle = crate::normalize::normalize_text(secret);
        assert!(
            !format!(" {folded} ").contains(&format!(" {needle} ")),
            "{secret:?} leaked in {text}"
        );
    }
}

#[test]
fn the_serialized_request_holds_no_iban_name_concept_or_card_suffix() {
    for request in hostile_requests() {
        let body = request.body().unwrap();
        // The user content is the data; the schema is fixed text.
        let content = body["messages"][0]["content"].as_str().unwrap().to_owned();
        assert_clean(&content);
        assert!(!content.to_lowercase().contains("es00"), "{content}");
        assert!(
            !content.contains("ZUBELDIA") && !content.contains("ANA"),
            "{content}"
        );
    }
    // The businesses are still recognisable.
    let labels = hostile_requests()[0].body().unwrap().to_string();
    assert!(labels.contains("CAFETERIA LUNA") && labels.contains("GIMNASIO CENTRO"));
}

#[test]
fn the_previews_are_redacted_too() {
    for preview in super::preview::samples().unwrap() {
        let body = preview.request.body().unwrap();
        let content = body["messages"][0]["content"].as_str().unwrap();
        for word in [
            "Ana", "Pedro", "Demo, ", "sábado", "García", "9876", "1234", "650.25", "23.50",
        ] {
            assert!(
                !content.to_uppercase().contains(&word.to_uppercase()),
                "{word}: {content}"
            );
        }
        assert!(!preview.original.is_empty());
        if preview.feature == super::Feature::Categorization {
            // The rule for card payments, and a correction as an example.
            for text in ["TREBOLINA NORTE", "BAR PERSONA_", "examples", "PAPELERIA"] {
                assert!(content.contains(text), "{text}: {content}");
            }
        }
    }
}

/// Every line sent to the `log` facade, from any crate, at any level.
struct Capture(Mutex<Vec<String>>);

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        let line = format!("{} {}", record.target(), record.args());
        self.0.lock().unwrap().push(line);
    }

    fn flush(&self) {}
}

#[tokio::test]
async fn no_prompt_reply_or_key_reaches_the_log_or_the_database() {
    static LOG: Capture = Capture(Mutex::new(Vec::new()));
    log::set_logger(&LOG).expect("only this test installs a logger");
    log::set_max_level(log::LevelFilter::Trace);

    let (db, store) = ready();
    let movements = [MovementText {
        description: "COMPRA SUPERMERCADOS ZANAHORIA",
        counterparty: None,
        amount_cents: -2_000,
    }];
    let reply = json!({"labels": [
        {"id": 1, "category_id": 1, "confidence": 95, "merchant_name": "Berenjena"}
    ]});
    let mock = MockHttpClient::new();
    mock.push_json(200, message("end_turn", &reply.to_string()));
    mock.push_json(401, api_error("authentication_error", "Calabacin"));
    for _ in 0..2 {
        let transport = mock.clone();
        let _ = run::<SdkAssistant, Labels>(
            &db,
            &store,
            move |key| SdkAssistant::with_transport(&key, transport),
            Feature::Categorization,
            &batch_of(&movements),
            &options(),
        )
        .await;
    }
    assert_eq!(mock.requests().len(), 2);

    let lines = LOG.0.lock().unwrap().join("\n");
    assert!(lines.contains("AI request"), "the logger is working");
    let dump = dump(&db.lock().unwrap());
    for secret in [KEY, "ZANAHORIA", "Berenjena", "Calabacin", "sk-ant"] {
        assert!(!lines.contains(secret), "{secret} in the log:\n{lines}");
        assert!(!dump.contains(secret), "{secret} in the database");
    }
}

/// All the text of every table.
fn dump(conn: &Connection) -> String {
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut out = String::new();
    for table in tables {
        let mut statement = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
        let columns = statement.column_count();
        let mut rows = statement.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for i in 0..columns {
                out.push_str(&format!("{:?}\n", row.get_ref(i).unwrap()));
            }
        }
    }
    out
}

/// A backup holds the database, its key and the bank config; the API key is in the
/// keyring, which `create_backup` is not even given.
#[test]
fn a_backup_does_not_hold_the_api_key() {
    let dir = tempfile::tempdir().unwrap();
    let store = MemoryStore::new();
    let db_key = crate::keystore::load_or_create_db_key(&store).unwrap();
    let conn = crate::db::open(&dir.path().join("ledger.db"), &db_key).unwrap();
    key::save(&conn, &store, KEY).unwrap();

    let target = dir.path().join("copy.plbk");
    let passphrase = "correct horse battery staple orchard";
    crate::backup::create_backup(
        &conn,
        &db_key,
        dir.path(),
        None,
        passphrase,
        &target,
        crate::backup::KdfParams::MIN,
        "test",
    )
    .unwrap();
    let backup = crate::backup::read_backup(&target, passphrase).unwrap();
    assert!(backup.config.is_none());
    let staged = dir.path().join("staged.db");
    std::fs::write(&staged, &backup.db[..]).unwrap();
    let restored = crate::db::open_unmigrated(&staged, &backup.db_key).unwrap();
    assert!(!dump(&restored).contains(KEY));
}

#[test]
fn only_plausible_keys_are_saved() {
    let db = db();
    let conn = db.lock().unwrap();
    let store = MemoryStore::new();
    for bad in [
        "",
        "sk-ant-",
        "not a key at all, sorry",
        "sk-ant-with spaces inside here",
    ] {
        assert_eq!(
            key::save(&conn, &store, bad),
            Err(AiError::KeyFormat),
            "{bad}"
        );
    }
    assert!(!key::is_configured(&store).unwrap());
    key::save(&conn, &store, &format!("  {KEY}\n")).unwrap();
    assert_eq!(key::load(&store).unwrap().unwrap().as_str(), KEY);
    key::delete(&conn, &store).unwrap();
    assert!(!key::is_configured(&store).unwrap());
}
