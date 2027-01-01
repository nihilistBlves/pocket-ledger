//! One metered request, from the switches to the settled cost. The database lock is
//! only held between the awaits, never across one.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use rusqlite::Connection;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use zeroize::Zeroizing;

use crate::keystore::SecretStore;

use super::budget::{self, Outcome, Reservation};
use super::client::{Assistant, Attempt, Failure, Request};
use super::pricing::{Model, TokenUsage, HAIKU_MAX_INPUT_TOKENS};
use super::settings::{self, PauseReason};
use super::{key, AiError, Feature, KEY_CHECK_ID};

/// Longest wait for the retry, whatever the API asks.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone)]
pub struct Options {
    /// UTC ISO time, which sets the month the cost counts in.
    pub now: String,
    pub retry_delay: Duration,
    /// Chat past the notice limit, accepted by the owner.
    pub over_notice_confirmed: bool,
}

impl Options {
    pub fn at(now: impl Into<String>) -> Self {
        Self {
            now: now.into(),
            retry_delay: Duration::from_secs(2),
            over_notice_confirmed: false,
        }
    }
}

/// Runs a request of `feature`. `connect` builds the client from the key, and is only
/// called once everything allows sending: with AI off or without a key nothing is
/// ever sent.
pub async fn run<A, T>(
    db: &Mutex<Connection>,
    store: &dyn SecretStore,
    connect: impl FnOnce(Zeroizing<String>) -> Result<A, AiError>,
    feature: Feature,
    request: &Request,
    options: &Options,
) -> Result<T, AiError>
where
    A: Assistant,
    T: DeserializeOwned + JsonSchema + Send + 'static,
{
    check_allowed(&*lock(db)?, feature)?;
    let assistant = connect(key::load(store)?.ok_or(AiError::NoKey)?)?;
    let (attempt_cost, id) = reserve(db, feature.id(), Some(feature), request, options)?;
    let sent = attempts(request, options.retry_delay, || {
        assistant.send::<T>(request)
    })
    .await;
    match settle(db, id, request.model(), attempt_cost, sent)? {
        Some(output) => Ok(output),
        None => Err(AiError::Discarded),
    }
}

/// Whether the switches let `feature` send anything now.
pub fn check_allowed(conn: &Connection, feature: Feature) -> Result<(), AiError> {
    let settings = settings::load(conn)?;
    if !settings.enabled || !settings.features.contains(&feature) {
        return Err(AiError::Off);
    }
    settings.paused.map_or(Ok(()), |reason| Err(reason.error()))
}

/// "Comprobar": lists the models (free), then sends one tiny request, because only a
/// real request shows whether there is credit. Needs AI on, ignores a pause and
/// lifts it when the reply arrives.
pub async fn check_key<A: Assistant>(
    db: &Mutex<Connection>,
    store: &dyn SecretStore,
    connect: impl FnOnce(Zeroizing<String>) -> Result<A, AiError>,
    options: &Options,
) -> Result<(), AiError> {
    if !settings::load(&*lock(db)?)?.enabled {
        return Err(AiError::Off);
    }
    let assistant = connect(key::load(store)?.ok_or(AiError::NoKey)?)?;

    let mut listed = assistant.list_models().await;
    if matches!(
        listed,
        Err(Failure::Busy(_) | Failure::Unsent | Failure::Unknown)
    ) {
        tokio::time::sleep(options.retry_delay).await;
        listed = assistant.list_models().await;
    }
    if let Err(failure) = listed {
        pause_if_needed(&*lock(db)?, failure)?;
        return Err(error_of(failure));
    }

    let request = Request::key_check();
    let (attempt_cost, id) = reserve(db, KEY_CHECK_ID, None, &request, options)?;
    let sent = attempts(&request, options.retry_delay, || assistant.ping(&request)).await;
    settle(db, id, request.model(), attempt_cost, sent)?;
    settings::set_paused(&*lock(db)?, None)
}

fn worst_attempt(request: &Request) -> Result<u64, AiError> {
    let input = request.input_tokens_upper_bound()?;
    if request.model() == Model::Haiku55 && input > HAIKU_MAX_INPUT_TOKENS {
        return Err(AiError::TooLarge);
    }
    Ok(request.model().cost(TokenUsage {
        input,
        output: request.max_tokens(),
        ..TokenUsage::default()
    }))
}

/// What is reserved for a request: the worst case of both attempts.
pub fn worst_case(request: &Request) -> Result<u64, AiError> {
    Ok(worst_attempt(request)?.saturating_mul(2))
}

/// The reservation covers the first attempt and the one retry.
fn reserve(
    db: &Mutex<Connection>,
    feature_id: &str,
    feature: Option<Feature>,
    request: &Request,
    options: &Options,
) -> Result<(u64, i64), AiError> {
    let attempt_cost = worst_attempt(request)?;
    let id = budget::reserve(
        &mut *lock(db)?,
        Reservation {
            feature_id,
            feature,
            model: request.model(),
            microusd: worst_case(request)?,
            over_notice_confirmed: options.over_notice_confirmed,
        },
        &options.now,
    )?;
    Ok((attempt_cost, id))
}

struct Sent<T> {
    result: Result<(TokenUsage, Option<T>), Failure>,
    /// Attempts that may have been charged without telling how much.
    uncertain: u64,
}

async fn attempts<T, F>(request: &Request, retry_delay: Duration, call: impl Fn() -> F) -> Sent<T>
where
    F: std::future::Future<Output = Attempt<T>>,
{
    let mut uncertain = 0;
    let mut retried = false;
    loop {
        let attempt = tokio::time::timeout(request.time_limit(), call())
            .await
            .unwrap_or(Attempt::Failed(Failure::Unknown));
        let failure = match attempt {
            Attempt::Replied { usage, output } => {
                return Sent {
                    result: Ok((usage, output)),
                    uncertain,
                }
            }
            Attempt::Failed(failure) => failure,
        };
        if failure == Failure::Unknown {
            uncertain += 1;
        }
        let wait = match failure {
            Failure::Busy(asked) => asked.unwrap_or(retry_delay).min(MAX_RETRY_WAIT),
            Failure::Unsent | Failure::Unknown => retry_delay,
            _ => Duration::ZERO,
        };
        let worth_retrying = matches!(
            failure,
            Failure::Busy(_) | Failure::Unsent | Failure::Unknown
        );
        if retried || !worth_retrying {
            return Sent {
                result: Err(failure),
                uncertain,
            };
        }
        retried = true;
        tokio::time::sleep(wait).await;
    }
}

/// Replaces the reservation with what was really spent.
fn settle<T>(
    db: &Mutex<Connection>,
    id: i64,
    model: Model,
    attempt_cost: u64,
    sent: Sent<T>,
) -> Result<Option<T>, AiError> {
    let conn = lock(db)?;
    let lost = attempt_cost.saturating_mul(sent.uncertain);
    match sent.result {
        Ok((usage, output)) => {
            let outcome = if output.is_some() {
                Outcome::Ok
            } else {
                Outcome::Discarded
            };
            let cost = model.cost(usage).saturating_add(lost);
            budget::settle(&conn, id, usage, cost, outcome)?;
            log::info!(
                "AI request: model {}, {} in, {} out, {cost} micro-USD, {outcome:?}",
                model.id(),
                usage.input,
                usage.output
            );
            Ok(output)
        }
        Err(failure) => {
            let outcome = if lost > 0 {
                Outcome::Unknown
            } else {
                Outcome::Failed
            };
            budget::settle(&conn, id, TokenUsage::default(), lost, outcome)?;
            pause_if_needed(&conn, failure)?;
            let error = error_of(failure);
            log::warn!("AI request failed: {error}, {lost} micro-USD kept");
            Err(error)
        }
    }
}

fn pause_if_needed(conn: &Connection, failure: Failure) -> Result<(), AiError> {
    match failure {
        Failure::InvalidKey => settings::set_paused(conn, Some(PauseReason::InvalidKey)),
        Failure::NoCredit => settings::set_paused(conn, Some(PauseReason::NoCredit)),
        _ => Ok(()),
    }
}

fn error_of(failure: Failure) -> AiError {
    match failure {
        Failure::InvalidKey => AiError::InvalidKey,
        Failure::NoCredit => AiError::NoCredit,
        Failure::Busy(_) => AiError::Busy,
        Failure::Rejected => AiError::Rejected,
        Failure::Unsent | Failure::Unknown => AiError::Offline,
    }
}

pub(super) fn lock(db: &Mutex<Connection>) -> Result<MutexGuard<'_, Connection>, AiError> {
    db.lock().map_err(|_| AiError::Internal)
}
