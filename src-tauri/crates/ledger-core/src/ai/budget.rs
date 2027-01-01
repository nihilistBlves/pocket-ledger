//! The usage ledger and the monthly limits. A request is written with its worst-case
//! cost before it is sent, so the ledger can overstate spending but never understate
//! it. Months are calendar months in UTC.

use rusqlite::{params, Connection, TransactionBehavior};

use super::pricing::{Model, TokenUsage};
use super::{settings, AiError, Feature};

/// How one request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    /// A billed reply that was thrown away.
    Discarded,
    /// Nothing was charged.
    Failed,
    /// No reply, so it may have been charged: the cost is the worst case.
    Unknown,
}

impl Outcome {
    fn id(self) -> &'static str {
        match self {
            Outcome::Ok => "ok",
            Outcome::Discarded => "discarded",
            Outcome::Failed => "failed",
            Outcome::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Reservation<'a> {
    /// `ai_usage.feature`.
    pub feature_id: &'a str,
    /// The feature whose switch applies, if any.
    pub feature: Option<Feature>,
    pub model: Model,
    /// Worst case of the whole call, retry included.
    pub microusd: u64,
    /// The owner accepted going past the notice limit (only chat asks).
    pub over_notice_confirmed: bool,
}

/// Spending of the calendar month of `now`, unsettled requests at their worst case.
pub fn spent_in_month(conn: &Connection, now: &str) -> Result<u64, AiError> {
    let total: i64 = conn.query_row(
        "SELECT COALESCE(SUM(COALESCE(cost_microusd, reserved_microusd)), 0)
           FROM ai_usage WHERE substr(created_at, 1, 7) = substr(?1, 1, 7)",
        [now],
        |r| r.get(0),
    )?;
    Ok(total.max(0).unsigned_abs())
}

/// Same, per feature id.
pub fn spent_by_feature(conn: &Connection, now: &str) -> Result<Vec<(String, u64)>, AiError> {
    let mut statement = conn.prepare(
        "SELECT feature, SUM(COALESCE(cost_microusd, reserved_microusd))
           FROM ai_usage WHERE substr(created_at, 1, 7) = substr(?1, 1, 7)
          GROUP BY feature ORDER BY feature",
    )?;
    let rows = statement
        .query_map([now], |r| {
            let total: i64 = r.get(1)?;
            Ok((r.get::<_, String>(0)?, total.max(0).unsigned_abs()))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Writes the reservation, or refuses it if it could pass the limit. The check and the
/// write share one immediate transaction, so two requests cannot both fit.
pub fn reserve(conn: &mut Connection, request: Reservation<'_>, now: &str) -> Result<i64, AiError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let settings = settings::load(&tx)?;
    let spent = spent_in_month(&tx, now)?;
    if spent.saturating_add(request.microusd) > settings.stop_microusd {
        return Err(AiError::LimitReached);
    }
    if request.feature == Some(Feature::Chat)
        && spent >= settings.notice_microusd
        && !request.over_notice_confirmed
    {
        return Err(AiError::NeedsConfirmation);
    }
    tx.execute(
        "INSERT INTO ai_usage (created_at, feature, model, reserved_microusd)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            now,
            request.feature_id,
            request.model.id(),
            to_sql(request.microusd)
        ],
    )?;
    let id = tx.last_insert_rowid();
    tx.commit()?;
    Ok(id)
}

pub fn settle(
    conn: &Connection,
    id: i64,
    usage: TokenUsage,
    cost_microusd: u64,
    outcome: Outcome,
) -> Result<(), AiError> {
    conn.execute(
        "UPDATE ai_usage
            SET input_tokens = ?2, output_tokens = ?3, cache_write_tokens = ?4,
                cache_read_tokens = ?5, cost_microusd = ?6, outcome = ?7
          WHERE id = ?1",
        params![
            id,
            to_sql(usage.input),
            to_sql(usage.output),
            to_sql(usage.cache_write),
            to_sql(usage.cache_read),
            to_sql(cost_microusd),
            outcome.id()
        ],
    )?;
    Ok(())
}

fn to_sql(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}
