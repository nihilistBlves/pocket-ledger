//! Categories suggested by Claude (docs/decisions/phase-c.md).
//!
//! Movements without a category are grouped by merchant and direction, as learned rules
//! are. Each merchant is asked about once, and the answer is never trusted:
//!
//! - [`APPLY_MIN_CONFIDENCE`] or more: a `learned` rule is created and marked as AI's.
//! - [`SUGGEST_MIN_CONFIDENCE`] or more: it waits for the owner.
//! - Less, or not valid: nothing happens.
//!
//! What the owner decides always wins, and is remembered in `ai_labels`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::keystore::SecretStore;
use crate::ledger::{LedgerError, EFFECTIVE_DATE};
use crate::rules::{self, RuleDirection, RuleField};

use super::client::{Assistant, Label, Labels, Request, LABELS_PROMPT_VERSION};
use super::redact::{MovementText, Redactor, MAX_BATCH};
use super::run::{self, Options};
use super::{budget, key, settings, AiError, Feature};

/// From this confidence on a label is applied. Provisional: to be set with
/// [`evaluate`] on real movements.
pub const APPLY_MIN_CONFIDENCE: i64 = 90;
/// From this confidence on a label is proposed. Provisional too.
pub const SUGGEST_MIN_CONFIDENCE: i64 = 60;
/// Below the 0 of the rules learned from the owner, which therefore win.
const AI_RULE_PRIORITY: i64 = -1;
const MAX_NAME_CHARS: usize = 40;

/// Size of the evaluation, in movements the owner categorized by hand.
pub const EVALUATION_MOVEMENTS: usize = 150;
/// So that one frequent merchant does not decide the result.
const EVALUATION_PER_MERCHANT: usize = 5;
const EVALUATION_THRESHOLDS: [i64; 6] = [50, 60, 70, 80, 90, 95];

// ------------------------------------------------------------- merchants

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct MerchantKey {
    pattern: String,
    field: &'static str,
    direction: &'static str,
}

impl MerchantKey {
    /// From the first three columns: pattern, field and direction.
    fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            pattern: r.get(0)?,
            field: if r.get::<_, String>(1)? == "counterparty" {
                RuleField::Counterparty.as_str()
            } else {
                RuleField::Description.as_str()
            },
            direction: if r.get::<_, String>(2)? == "in" {
                "in"
            } else {
                "out"
            },
        })
    }
}

/// All the movements with one merchant in one direction.
struct Merchant {
    key: MerchantKey,
    /// Text and amount of the oldest movement, so that new ones do not change what is
    /// sent (and paid for).
    description: String,
    counterparty: Option<String>,
    amount_cents: i64,
    last_date: String,
    uncategorized: Vec<i64>,
    /// Categories given by hand, oldest first.
    manual: Vec<i64>,
    /// A person, a transfer or a Bizum: never asked about.
    private: bool,
}

impl Merchant {
    fn text(&self) -> MovementText<'_> {
        MovementText {
            description: &self.description,
            counterparty: self.counterparty.as_deref(),
            amount_cents: self.amount_cents,
        }
    }
}

/// The merchants of the owner's accounts, the one seen first going first.
fn merchants(conn: &Connection, redactor: &mut Redactor) -> Result<Vec<Merchant>, AiError> {
    let mut statement = conn.prepare(&format!(
        "SELECT t.id, t.description, t.counterparty, t.amount_cents, {EFFECTIVE_DATE},
                t.category_id, t.category_source,
                t.transfer_peer_id IS NOT NULL OR COALESCE(c.kind = 'transfer', 0)
           FROM transactions t
           JOIN accounts a ON a.id = t.account_id AND a.is_own = 1
           LEFT JOIN categories c ON c.id = t.category_id
          WHERE t.stale_at IS NULL AND t.amount_cents <> 0
          ORDER BY t.id"
    ))?;
    let mut found: Vec<Merchant> = Vec::new();
    let mut index: HashMap<MerchantKey, usize> = HashMap::new();
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let description: String = row.get(1)?;
        let counterparty: Option<String> = row.get(2)?;
        let amount_cents: i64 = row.get(3)?;
        let Some((pattern, field)) = rules::merchant_of(&description, counterparty.as_deref())
        else {
            continue;
        };
        let key = MerchantKey {
            pattern,
            field: field.as_str(),
            direction: RuleDirection::of_amount(amount_cents).as_str(),
        };
        let private = row.get::<_, bool>(7)?
            || !redactor.is_about_a_business(&MovementText {
                description: &description,
                counterparty: counterparty.as_deref(),
                amount_cents,
            });
        let at = *index.entry(key.clone()).or_insert_with(|| {
            found.push(Merchant {
                key,
                description,
                counterparty,
                amount_cents,
                last_date: String::new(),
                uncategorized: Vec::new(),
                manual: Vec::new(),
                private: false,
            });
            found.len() - 1
        });
        let merchant = &mut found[at];
        merchant.private |= private;
        merchant.last_date = merchant.last_date.clone().max(row.get(4)?);
        match (row.get::<_, Option<i64>>(5)?, &*row.get::<_, String>(6)?) {
            (None, "none") => merchant.uncategorized.push(row.get(0)?),
            (Some(category), "manual") => merchant.manual.push(category),
            _ => {}
        }
    }
    Ok(found)
}

/// Income or expense categories, the ones that fit a direction, as "Group / Name".
fn categories_for(conn: &Connection, direction: &str) -> Result<Vec<(i64, String)>, AiError> {
    let kind = if direction == "in" {
        "income"
    } else {
        "expense"
    };
    let categories = conn
        .prepare(
            "SELECT c.id, COALESCE(p.name || ' / ', '') || c.name
               FROM categories c LEFT JOIN categories p ON p.id = c.parent_id
              WHERE c.kind = ?1 AND c.is_system = 0
              ORDER BY COALESCE(p.sort_order, c.sort_order), COALESCE(p.id, c.id),
                       p.id IS NOT NULL, c.sort_order, c.id",
        )?
        .query_map([kind], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(categories)
}

/// Whether a rule already covers the merchant (one of the owner that has not been run
/// yet, or one that waits for review), so that there is nothing to ask.
fn has_rule(conn: &Connection, key: &MerchantKey, tx_ids: &[i64]) -> Result<bool, AiError> {
    let same: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM rules WHERE pattern = ?1 AND field = ?2
            AND match_type = 'contains' AND account_id IS NULL AND direction = ?3)",
        params![key.pattern, key.field, key.direction],
        |r| r.get(0),
    )?;
    if same {
        return Ok(true);
    }
    let rules = rules::load_rules(conn)?;
    for id in tx_ids {
        if let Some(view) = rules::load_view(conn, *id)? {
            if rules.iter().any(|rule| rules::rule_matches(rule, &view)) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

// -------------------------------------------------------------- requests

struct Asked {
    key: MerchantKey,
    tx_ids: Vec<i64>,
    input_hash: String,
}

struct Batch {
    asked: Vec<Asked>,
    /// The closed list this request offers.
    categories: HashSet<i64>,
    request: Request,
}

/// What may be sent now: at most `limit` merchants, in batches of one direction.
fn prepare(
    conn: &Connection,
    redactor: &mut Redactor,
    merchants: &[Merchant],
    limit: usize,
) -> Result<Vec<Batch>, AiError> {
    let answered: HashMap<MerchantKey, (String, bool, String)> = conn
        .prepare(
            "SELECT pattern, field, direction, status, category_id IS NOT NULL,
                    input_hash || '|' || model || '|' || prompt_version
               FROM ai_labels",
        )?
        .query_map([], |r| {
            Ok((MerchantKey::from_row(r)?, (r.get(3)?, r.get(4)?, r.get(5)?)))
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut batches = Vec::new();
    let mut left = limit;
    for direction in ["out", "in"] {
        let categories = categories_for(conn, direction)?;
        let options: Vec<(i64, &str)> = categories.iter().map(|(id, n)| (*id, &**n)).collect();
        let mut pending: Vec<(&Merchant, String)> = Vec::new();
        let mut open: Vec<&Merchant> = Vec::new();
        for merchant in merchants {
            if merchant.key.direction != direction
                || merchant.private
                || merchant.uncategorized.is_empty()
            {
                continue;
            }
            let waiting = match answered.get(&merchant.key) {
                Some((status, has_category, _)) => {
                    status == "rejected" || (status == "proposed" && *has_category)
                }
                None => false,
            };
            if !waiting && !has_rule(conn, &merchant.key, &merchant.uncategorized)? {
                open.push(merchant);
            }
        }
        // The same input is never paid for twice.
        for chunk in open.chunks(MAX_BATCH) {
            let texts: Vec<MovementText<'_>> = chunk.iter().map(|m| m.text()).collect();
            let hashes = redactor.label_batch(&texts, &options).input_hashes()?;
            for (merchant, hash) in chunk.iter().zip(hashes) {
                let input = input_id(&hash);
                let same = answered
                    .get(&merchant.key)
                    .is_some_and(|(_, _, before)| *before == input);
                if !same {
                    pending.push((merchant, hash));
                }
            }
        }
        pending.truncate(left);
        left -= pending.len();
        let examples = examples(conn, merchants, direction, &HashSet::new())?;
        for chunk in pending.chunks(MAX_BATCH) {
            let texts: Vec<MovementText<'_>> = chunk.iter().map(|(m, _)| m.text()).collect();
            let mut batch = redactor.label_batch(&texts, &options);
            redactor.add_examples(&mut batch, &examples);
            batches.push(Batch {
                asked: chunk
                    .iter()
                    .map(|(m, hash)| Asked {
                        key: m.key.clone(),
                        tx_ids: m.uncategorized.clone(),
                        input_hash: hash.clone(),
                    })
                    .collect(),
                categories: categories.iter().map(|(id, _)| *id).collect(),
                request: Request::labels(&batch)?,
            });
        }
    }
    Ok(batches)
}

/// What identifies a question, with the model and the prompt that would answer it.
fn input_id(hash: &str) -> String {
    format!(
        "{hash}|{}|{LABELS_PROMPT_VERSION}",
        super::pricing::Model::Haiku55.id()
    )
}

/// The latest corrections of the owner in one direction.
fn examples<'a>(
    conn: &Connection,
    merchants: &'a [Merchant],
    direction: &str,
    without: &HashSet<&MerchantKey>,
) -> Result<Vec<(MovementText<'a>, i64)>, AiError> {
    let corrections: Vec<(String, String, i64)> = conn
        .prepare(
            "SELECT pattern, field, category_id FROM ai_labels
              WHERE status = 'corrected' AND category_id IS NOT NULL AND direction = ?1
              ORDER BY updated_at DESC, id DESC",
        )?
        .query_map([direction], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(corrections
        .into_iter()
        .filter_map(|(pattern, field, category)| {
            let merchant = merchants.iter().find(|m| {
                m.key.pattern == pattern && m.key.field == field && m.key.direction == direction
            })?;
            (!merchant.private && !without.contains(&merchant.key))
                .then(|| (merchant.text(), category))
        })
        .collect())
}

// --------------------------------------------------------------- answers

/// A valid answer: one per merchant asked about, with a category of the list.
struct Answer {
    category_id: i64,
    confidence: i64,
    name: Option<String>,
}

/// The valid answers by position, and how many were thrown away.
fn validate(
    labels: Labels,
    asked: usize,
    categories: &HashSet<i64>,
) -> (BTreeMap<usize, Answer>, usize) {
    let mut by_position: BTreeMap<usize, Vec<Label>> = BTreeMap::new();
    let mut discarded = 0;
    for label in labels.labels {
        match usize::try_from(label.id) {
            Ok(id) if (1..=asked).contains(&id) => {
                by_position.entry(id - 1).or_default().push(label);
            }
            _ => discarded += 1,
        }
    }
    let mut valid = BTreeMap::new();
    for (position, mut answers) in by_position {
        // Two answers about the same merchant: neither can be trusted.
        let answer = if answers.len() == 1 {
            answers.pop()
        } else {
            None
        };
        match answer {
            Some(a) if categories.contains(&a.category_id) && (0..=100).contains(&a.confidence) => {
                valid.insert(
                    position,
                    Answer {
                        category_id: a.category_id,
                        confidence: a.confidence,
                        name: clean_name(&a.merchant_name),
                    },
                );
            }
            _ => discarded += 1,
        }
    }
    (valid, discarded)
}

/// Letters, digits and the punctuation of shop names, on one short line.
fn clean_name(text: &str) -> Option<String> {
    let kept: String = text
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " .,&'+-!()".contains(c) {
                c
            } else {
                ' '
            }
        })
        .collect();
    let line = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = line.chars().take(MAX_NAME_CHARS).collect();
    let short = short.trim().to_owned();
    (short.chars().any(char::is_alphanumeric) && !short.to_uppercase().contains("PERSONA"))
        .then_some(short)
}

/// What one run did, in merchants unless it says otherwise.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub asked: usize,
    pub applied: usize,
    pub proposed: usize,
    /// Low confidence, or no valid answer.
    pub left: usize,
    /// Answers that were not valid.
    pub discarded: usize,
    /// Movements that got a category.
    pub movements: usize,
    /// Why it stopped before the last batch; what was done stays done.
    #[serde(skip)]
    pub stopped: Option<AiError>,
}

/// Asks about the merchants without a category, at most `max_merchants` (the number the
/// owner saw before accepting), and stores each batch as it arrives.
pub async fn suggest<A: Assistant>(
    db: &Mutex<Connection>,
    store: &dyn SecretStore,
    connect: impl Fn(Zeroizing<String>) -> Result<A, AiError>,
    options: &Options,
    max_merchants: usize,
) -> Result<Outcome, AiError> {
    let batches = {
        let conn = run::lock(db)?;
        run::check_allowed(&conn, Feature::Categorization)?;
        let mut redactor = Redactor::from_ledger(&conn)?;
        let merchants = merchants(&conn, &mut redactor)?;
        let batches = prepare(&conn, &mut redactor, &merchants, max_merchants)?;
        redactor.save_aliases(&conn)?;
        batches
    };
    let mut outcome = Outcome::default();
    for batch in batches {
        let sent = run::run::<A, Labels>(
            db,
            store,
            &connect,
            Feature::Categorization,
            &batch.request,
            options,
        )
        .await;
        match sent {
            Ok(labels) => {
                let conn = run::lock(db)?;
                store_answers(&conn, &batch, labels, &mut outcome)?;
            }
            Err(error) if outcome.asked == 0 => return Err(error),
            Err(error) => {
                outcome.stopped = Some(error);
                break;
            }
        }
    }
    log::info!(
        "AI labels: {} asked, {} applied, {} proposed, {} left, {} discarded",
        outcome.asked,
        outcome.applied,
        outcome.proposed,
        outcome.left,
        outcome.discarded
    );
    Ok(outcome)
}

fn store_answers(
    conn: &Connection,
    batch: &Batch,
    labels: Labels,
    outcome: &mut Outcome,
) -> Result<(), AiError> {
    let (answers, discarded) = validate(labels, batch.asked.len(), &batch.categories);
    let dbtx = conn.unchecked_transaction()?;
    outcome.discarded += discarded;
    for (position, asked) in batch.asked.iter().enumerate() {
        outcome.asked += 1;
        // The owner may have been working while the request was on its way.
        let still_open = |id: &i64| -> rusqlite::Result<bool> {
            dbtx.query_row(
                "SELECT EXISTS (SELECT 1 FROM transactions
                  WHERE id = ?1 AND category_id IS NULL AND category_source = 'none')",
                [id],
                |r| r.get(0),
            )
        };
        let mut tx_ids = Vec::new();
        for id in &asked.tx_ids {
            if still_open(id)? {
                tx_ids.push(*id);
            }
        }
        if tx_ids.is_empty() || has_rule(&dbtx, &asked.key, &tx_ids)? {
            outcome.left += 1;
            continue;
        }
        let answer = match answers.get(&position) {
            Some(answer)
                if answer.confidence >= SUGGEST_MIN_CONFIDENCE
                    && rules::is_rule_target(&dbtx, answer.category_id)? == Some(true) =>
            {
                Some(answer)
            }
            _ => None,
        };
        let status = match answer {
            Some(a) if a.confidence >= APPLY_MIN_CONFIDENCE => "applied",
            Some(_) => "proposed",
            None => "none",
        };
        let rule_id = match answer {
            Some(a) if status == "applied" => {
                dbtx.execute(
                    "INSERT INTO rules
                       (pattern, field, match_type, account_id, direction, category_id, origin, priority)
                     VALUES (?1, ?2, 'contains', NULL, ?3, ?4, 'learned', ?5)",
                    params![
                        asked.key.pattern,
                        asked.key.field,
                        asked.key.direction,
                        a.category_id,
                        AI_RULE_PRIORITY
                    ],
                )?;
                Some(dbtx.last_insert_rowid())
            }
            _ => None,
        };
        dbtx.execute(
            "INSERT INTO ai_labels (pattern, field, direction, category_id, confidence,
                merchant_name, status, rule_id, model, prompt_version, input_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT (pattern, field, direction) DO UPDATE SET
                category_id = excluded.category_id, confidence = excluded.confidence,
                merchant_name = excluded.merchant_name, status = excluded.status,
                rule_id = excluded.rule_id, model = excluded.model,
                prompt_version = excluded.prompt_version, input_hash = excluded.input_hash,
                updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
            params![
                asked.key.pattern,
                asked.key.field,
                asked.key.direction,
                answer.map(|a| a.category_id),
                answers.get(&position).map(|a| a.confidence),
                answer.and_then(|a| a.name.as_deref()),
                status,
                rule_id,
                batch.request.model().id(),
                LABELS_PROMPT_VERSION,
                asked.input_hash
            ],
        )?;
        match status {
            "applied" => {
                outcome.applied += 1;
                outcome.movements += rules::categorize(&dbtx, &tx_ids)?;
            }
            "proposed" => outcome.proposed += 1,
            _ => outcome.left += 1,
        }
    }
    dbtx.commit()?;
    Ok(())
}

// -------------------------------------------------------------- overview

/// A label that waits for the owner. All the text but `name` comes from the ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Proposal {
    pub id: i64,
    /// Written by Claude.
    pub name: Option<String>,
    pub description: String,
    pub counterparty: Option<String>,
    /// `in` or `out`.
    pub direction: &'static str,
    pub movements: usize,
    pub last_date: String,
    pub category_id: i64,
    pub confidence: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Overview {
    /// `ready`, or why nothing can be sent: `off`, `feature_off`, `no_key`,
    /// `invalid_key`, `no_credit` or `limit`.
    pub state: &'static str,
    /// Merchants that would be sent now, and in how many requests.
    pub merchants: usize,
    pub requests: usize,
    pub proposals: Vec<Proposal>,
    /// Categories put by AI that the owner has not touched.
    pub applied_rules: i64,
    pub applied_movements: i64,
    /// Size of the sample [`evaluate`] would use.
    pub evaluation_movements: usize,
    pub evaluation_merchants: usize,
}

/// Everything the screen shows. Sends nothing and writes nothing.
pub fn overview(
    conn: &Connection,
    store: &dyn SecretStore,
    now: &str,
) -> Result<Overview, AiError> {
    let mut redactor = Redactor::from_ledger(conn)?;
    let merchants = merchants(conn, &mut redactor)?;
    let batches = prepare(conn, &mut redactor, &merchants, usize::MAX)?;

    let settings = settings::load(conn)?;
    let spent = budget::spent_in_month(conn, now)?;
    let next = match batches.first() {
        Some(batch) => run::worst_case(&batch.request)?,
        None => 1,
    };
    let state = if !settings.enabled {
        "off"
    } else if !settings.features.contains(&Feature::Categorization) {
        "feature_off"
    } else if !key::is_configured(store)? {
        "no_key"
    } else if let Some(reason) = settings.paused {
        reason.id()
    } else if spent.saturating_add(next) > settings.stop_microusd {
        "limit"
    } else {
        "ready"
    };

    struct Proposed {
        id: i64,
        name: Option<String>,
        category_id: i64,
        confidence: i64,
    }
    let proposed: HashMap<MerchantKey, Proposed> = conn
        .prepare(
            "SELECT pattern, field, direction, id, merchant_name, category_id,
                    COALESCE(confidence, 0)
               FROM ai_labels WHERE status = 'proposed' AND category_id IS NOT NULL",
        )?
        .query_map([], |r| {
            Ok((
                MerchantKey::from_row(r)?,
                Proposed {
                    id: r.get(3)?,
                    name: r.get(4)?,
                    category_id: r.get(5)?,
                    confidence: r.get(6)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut proposals: Vec<Proposal> = merchants
        .iter()
        .filter(|m| !m.uncategorized.is_empty())
        .filter_map(|m| {
            let label = proposed.get(&m.key)?;
            Some(Proposal {
                id: label.id,
                name: label.name.clone(),
                description: m.description.clone(),
                counterparty: m.counterparty.clone(),
                direction: m.key.direction,
                movements: m.uncategorized.len(),
                last_date: m.last_date.clone(),
                category_id: label.category_id,
                confidence: label.confidence,
            })
        })
        .collect();
    // The ones that settle most movements first.
    proposals.sort_by_key(|p| (std::cmp::Reverse(p.movements), p.id));

    let (applied_rules, applied_movements) = conn.query_row(
        "SELECT (SELECT count(*) FROM ai_rules),
                (SELECT count(*) FROM transactions
                  WHERE category_source = 'learned' AND rule_id IN (SELECT rule_id FROM ai_rules))",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let sample = evaluation_sample(conn, &merchants)?;
    Ok(Overview {
        state,
        merchants: batches.iter().map(|b| b.asked.len()).sum(),
        requests: batches.len(),
        proposals,
        applied_rules,
        applied_movements,
        evaluation_movements: sample.iter().map(|(_, c)| c.len()).sum(),
        evaluation_merchants: sample.len(),
    })
}

// ------------------------------------------------------------- the owner

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Accept,
    Change(i64),
    Reject,
}

/// Answers a proposal. Accepting or changing it creates a rule of the owner; returns
/// how many movements got the category.
pub fn decide(conn: &Connection, label_id: i64, decision: Decision) -> Result<usize, LedgerError> {
    let dbtx = conn.unchecked_transaction()?;
    let (pattern, field, direction, proposed): (String, String, String, Option<i64>) = dbtx
        .query_row(
            "SELECT pattern, field, direction, category_id FROM ai_labels
              WHERE id = ?1 AND status = 'proposed'",
            [label_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or(LedgerError::NotFound("suggestion"))?;
    let category_id = match decision {
        Decision::Reject => {
            dbtx.execute(
                "UPDATE ai_labels SET status = 'rejected',
                        updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                  WHERE id = ?1",
                [label_id],
            )?;
            dbtx.commit()?;
            return Ok(0);
        }
        Decision::Accept => proposed.ok_or(LedgerError::NotFound("category"))?,
        Decision::Change(category_id) => category_id,
    };
    match rules::is_rule_target(&dbtx, category_id)? {
        Some(true) => {}
        Some(false) => {
            return Err(LedgerError::InvalidInput(
                "rules cannot point to a transfer or system category",
            ))
        }
        None => return Err(LedgerError::NotFound("category")),
    }
    let field = if field == "counterparty" {
        RuleField::Counterparty
    } else {
        RuleField::Description
    };
    let direction = if direction == "in" {
        RuleDirection::In
    } else {
        RuleDirection::Out
    };
    if rules::learn_rule(&dbtx, &pattern, field, direction, category_id)?.is_none() {
        // The owner wrote that rule by hand meanwhile: it is the one that counts.
        owner_chose_without_rule(&dbtx, label_id)?;
    }
    let open: Vec<(i64, String, Option<String>, i64)> = dbtx
        .prepare(
            "SELECT id, description, counterparty, amount_cents FROM transactions
              WHERE category_source = 'none' AND category_id IS NULL",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let same: Vec<i64> = open
        .iter()
        .filter(|(_, description, counterparty, amount)| {
            RuleDirection::of_amount(*amount) == direction
                && rules::merchant_of(description, counterparty.as_deref())
                    == Some((pattern.clone(), field))
        })
        .map(|(id, ..)| *id)
        .collect();
    let categorized = rules::categorize(&dbtx, &same)?;
    dbtx.commit()?;
    Ok(categorized)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Undone {
    pub rules: usize,
    pub movements: usize,
}

/// Takes back every category AI put. What the owner accepted, corrected or set by hand
/// stays. The labels go to the review list, so nothing has to be paid for again.
pub fn undo(conn: &Connection) -> Result<Undone, LedgerError> {
    let dbtx = conn.unchecked_transaction()?;
    let ids = |sql: &str| -> rusqlite::Result<Vec<i64>> {
        dbtx.prepare(sql)?.query_map([], |r| r.get(0))?.collect()
    };
    let rule_ids = ids("SELECT rule_id FROM ai_rules")?;
    let movements = ids("SELECT id FROM transactions
          WHERE category_source = 'learned' AND rule_id IN (SELECT rule_id FROM ai_rules)")?;
    for id in &movements {
        dbtx.execute(
            "UPDATE transactions SET category_id = NULL, category_source = 'none', rule_id = NULL
              WHERE id = ?1",
            [id],
        )?;
    }
    for id in &rule_ids {
        dbtx.execute(
            "UPDATE ai_labels SET status = 'proposed', rule_id = NULL,
                    updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
              WHERE rule_id = ?1",
            [id],
        )?;
        dbtx.execute("DELETE FROM rules WHERE id = ?1", [id])?;
    }
    rules::categorize(&dbtx, &movements)?;
    dbtx.commit()?;
    Ok(Undone {
        rules: rule_ids.len(),
        movements: movements.len(),
    })
}

/// Called when a rule is learned from the owner. If Claude had a label for the merchant
/// it becomes the owner's, and an example for later requests if the category is another.
pub(crate) fn owner_chose(
    conn: &Connection,
    pattern: &str,
    field: RuleField,
    direction: RuleDirection,
    category_id: i64,
    rule_id: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE ai_labels
            SET status = CASE WHEN category_id IS ?4 AND status <> 'corrected'
                              THEN 'accepted' ELSE 'corrected' END,
                category_id = ?4, rule_id = ?5,
                updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
          WHERE pattern = ?1 AND field = ?2 AND direction = ?3",
        params![
            pattern,
            field.as_str(),
            direction.as_str(),
            category_id,
            rule_id
        ],
    )?;
    Ok(())
}

fn owner_chose_without_rule(conn: &Connection, label_id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE ai_labels SET status = 'accepted', rule_id = NULL WHERE id = ?1",
        [label_id],
    )?;
    Ok(())
}

/// Called after the owner saved a rule in Reglas, which makes it theirs. With another
/// text it no longer says anything about the merchant Claude labelled.
pub(crate) fn owner_edited_rule(conn: &Connection, rule_id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE ai_labels
            SET status = CASE WHEN r.pattern = ai_labels.pattern
                                   AND (r.category_id <> ai_labels.category_id
                                        OR ai_labels.status = 'corrected')
                              THEN 'corrected' ELSE 'accepted' END,
                category_id = r.category_id,
                updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
           FROM rules r
          WHERE r.id = ai_labels.rule_id AND r.id = ?1",
        [rule_id],
    )?;
    Ok(())
}

/// Called before the owner deletes a rule: Claude is not asked about it again.
pub(crate) fn owner_deleted_rule(conn: &Connection, rule_id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE ai_labels SET status = 'rejected',
                updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
          WHERE rule_id = ?1",
        [rule_id],
    )?;
    Ok(())
}

// ------------------------------------------------------------ evaluation

/// With a given minimum confidence, how many movements would get a label and how many of
/// them the one the owner chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct EvaluationRow {
    pub min_confidence: i64,
    pub movements: usize,
    pub right: usize,
}

/// Only counts: no text, category or amount of any movement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Evaluation {
    pub movements: usize,
    pub merchants: usize,
    pub apply_min_confidence: i64,
    pub rows: Vec<EvaluationRow>,
}

/// Merchants the owner categorized by hand, with up to [`EVALUATION_PER_MERCHANT`] of
/// those categories each. The choice does not depend on dates or names, and is the same
/// every time.
fn evaluation_sample<'a>(
    conn: &Connection,
    merchants: &'a [Merchant],
) -> Result<Vec<(&'a Merchant, Vec<i64>)>, AiError> {
    let mut valid: HashMap<&str, HashSet<i64>> = HashMap::new();
    for direction in ["in", "out"] {
        let ids = categories_for(conn, direction)?;
        valid.insert(direction, ids.into_iter().map(|(id, _)| id).collect());
    }
    let mut candidates: Vec<(Vec<u8>, &Merchant, Vec<i64>)> = merchants
        .iter()
        .filter(|m| !m.private)
        .filter_map(|m| {
            let chosen: Vec<i64> = m
                .manual
                .iter()
                .filter(|c| valid.get(m.key.direction).is_some_and(|v| v.contains(c)))
                .take(EVALUATION_PER_MERCHANT)
                .copied()
                .collect();
            let order = Sha256::digest(m.key.pattern.as_bytes()).to_vec();
            (!chosen.is_empty()).then_some((order, m, chosen))
        })
        .collect();
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    let mut sample = Vec::new();
    let mut movements = 0;
    for (_, merchant, chosen) in candidates {
        if movements >= EVALUATION_MOVEMENTS {
            break;
        }
        movements += chosen.len();
        sample.push((merchant, chosen));
    }
    Ok(sample)
}

/// Asks about merchants the owner already categorized and compares. Costs as much as
/// labelling them; changes no category, and nothing but the spending is stored.
pub async fn evaluate<A: Assistant>(
    db: &Mutex<Connection>,
    store: &dyn SecretStore,
    connect: impl Fn(Zeroizing<String>) -> Result<A, AiError>,
    options: &Options,
) -> Result<Evaluation, AiError> {
    struct Exam {
        expected: Vec<Vec<i64>>,
        categories: HashSet<i64>,
        request: Request,
    }
    let exams = {
        let conn = run::lock(db)?;
        run::check_allowed(&conn, Feature::Categorization)?;
        let mut redactor = Redactor::from_ledger(&conn)?;
        let merchants = merchants(&conn, &mut redactor)?;
        let sample = evaluation_sample(&conn, &merchants)?;
        // The answers must not be among the examples.
        let keys: HashSet<&MerchantKey> = sample.iter().map(|(m, _)| &m.key).collect();
        let mut exams = Vec::new();
        for direction in ["out", "in"] {
            let categories = categories_for(&conn, direction)?;
            let options: Vec<(i64, &str)> = categories.iter().map(|(id, n)| (*id, &**n)).collect();
            let examples = examples(&conn, &merchants, direction, &keys)?;
            let of_direction: Vec<_> = sample
                .iter()
                .filter(|(m, _)| m.key.direction == direction)
                .collect();
            for chunk in of_direction.chunks(MAX_BATCH) {
                let texts: Vec<MovementText<'_>> = chunk.iter().map(|(m, _)| m.text()).collect();
                let mut batch = redactor.label_batch(&texts, &options);
                redactor.add_examples(&mut batch, &examples);
                exams.push(Exam {
                    expected: chunk.iter().map(|(_, chosen)| chosen.clone()).collect(),
                    categories: categories.iter().map(|(id, _)| *id).collect(),
                    request: Request::labels(&batch)?,
                });
            }
        }
        redactor.save_aliases(&conn)?;
        exams
    };
    let mut evaluation = Evaluation {
        movements: 0,
        merchants: 0,
        apply_min_confidence: APPLY_MIN_CONFIDENCE,
        rows: EVALUATION_THRESHOLDS
            .iter()
            .map(|min| EvaluationRow {
                min_confidence: *min,
                movements: 0,
                right: 0,
            })
            .collect(),
    };
    for exam in exams {
        let labels = run::run::<A, Labels>(
            db,
            store,
            &connect,
            Feature::Categorization,
            &exam.request,
            options,
        )
        .await?;
        let (answers, _) = validate(labels, exam.expected.len(), &exam.categories);
        for (position, expected) in exam.expected.iter().enumerate() {
            evaluation.merchants += 1;
            evaluation.movements += expected.len();
            let Some(answer) = answers.get(&position) else {
                continue;
            };
            let right = expected
                .iter()
                .filter(|c| **c == answer.category_id)
                .count();
            for row in &mut evaluation.rows {
                if answer.confidence >= row.min_confidence {
                    row.movements += expected.len();
                    row.right += right;
                }
            }
        }
    }
    Ok(evaluation)
}

/// The merchants of the evaluation in the order they are sent, for the tests.
#[cfg(test)]
pub(super) fn evaluation_order(conn: &Connection, redactor: &mut Redactor) -> Vec<String> {
    let merchants = merchants(conn, redactor).unwrap();
    evaluation_sample(conn, &merchants)
        .unwrap()
        .into_iter()
        .map(|(m, _)| m.key.pattern.clone())
        .collect()
}
