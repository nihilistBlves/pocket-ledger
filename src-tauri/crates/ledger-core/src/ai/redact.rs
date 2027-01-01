//! Turns ledger rows into the only types [`super::client`] accepts (ADR 0006).
//!
//! Rules:
//! - A **card payment** is taken for a shop: its name goes out once the names of
//!   people are removed. What counts as one is in [`is_card_purchase`]; a concept somebody
//!   typed must not ("COMPRA REGALO PARA ..."). When a name is found, only words that
//!   are known to be about shops stay next to it.
//! - Everywhere else a counterparty goes out by name only with evidence that it is a
//!   business: a legal suffix, a business word or a known brand. Everything else is a
//!   person and becomes a stable alias (`PERSONA_3`).
//! - A brand with no other evidence goes out alone, without the words around it. A
//!   brand that is also a first name counts only when it is the only word.
//! - Bizum is always a person. A transfer, or money coming in other than by card,
//!   is a business only with a legal suffix.
//! - Without a counterparty, the description is read only when it has the shape of
//!   a card purchase or a direct debit. Any other text may be a typed concept.
//! - Every word with a digit is dropped (IBANs, cards, references), and text is cut
//!   at reference markers.
//! - Inside a business name and in category names, what is recognised as a person
//!   (a name seen in a transfer, or one in the lists of [`super::names`]) is replaced,
//!   together with what follows it.
//! - A single amount is rounded. Notes and tags are not even inputs of this module.
//!
//! Limits of the heuristic (also in `docs/decisions/phase-c.md`): it cannot know that
//! a word is a name if it is in no list and in no transfer. Such a name in a card
//! payment ("COMPRA TARJ. 1234 XYLOFANTE"), or next to a business word in a direct
//! debit or a counterparty, is sent as written. In the other direction, shops named
//! after a person lose that word, and category names that contain a listed name are cut.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::Connection;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::names;
use super::AiError;
use crate::normalize::{merchant_key, normalize_text};

/// Largest categorization batch.
pub const MAX_BATCH: usize = 40;
/// Most corrections of the owner sent along with a batch.
pub const MAX_EXAMPLES: usize = 20;
/// Words kept from a business name.
const MAX_WORDS: usize = 6;

/// The raw parts of one movement that redaction reads.
#[derive(Debug, Clone, Copy)]
pub struct MovementText<'a> {
    pub description: &'a str,
    pub counterparty: Option<&'a str>,
    /// Signed integer cents.
    pub amount_cents: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    In,
    Out,
}

impl Direction {
    fn of(cents: i64) -> Self {
        if cents > 0 {
            Direction::In
        } else {
            Direction::Out
        }
    }
}

// Fields are private on purpose: outside this module these types can only be read
// through serialization, so nothing unredacted can be put into them.

#[derive(Debug, Clone, Serialize)]
pub struct CategoryOption {
    id: i64,
    name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LabelItem {
    /// 1-based position in the batch, to map the reply back.
    id: u32,
    merchant: String,
    direction: Direction,
    approx_eur: u64,
}

/// A merchant whose category the owner corrected.
#[derive(Debug, Clone, Serialize)]
pub struct LabelExample {
    merchant: String,
    direction: Direction,
    category_id: i64,
}

/// Unknown merchants and the closed list of categories to pick from.
#[derive(Debug, Clone, Serialize)]
pub struct LabelBatch {
    categories: Vec<CategoryOption>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    examples: Vec<LabelExample>,
    movements: Vec<LabelItem>,
}

impl LabelBatch {
    pub fn len(&self) -> usize {
        self.movements.len()
    }

    pub fn is_empty(&self) -> bool {
        self.movements.is_empty()
    }

    /// Hash of what is sent about each movement, in order: its text, direction, rounded
    /// amount and the categories offered. The examples are context and do not count, or
    /// every correction would make all the unanswered merchants be paid for again.
    pub fn input_hashes(&self) -> Result<Vec<String>, AiError> {
        let categories = serde_json::to_string(&self.categories).map_err(|_| AiError::Internal)?;
        Ok(self
            .movements
            .iter()
            .map(|m| {
                hash(&format!(
                    "{}\n{:?}\n{}\n{categories}",
                    m.merchant, m.direction, m.approx_eur
                ))
            })
            .collect())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Fact {
    id: u32,
    category: String,
    direction: Direction,
    total_eur: String,
    movements: u32,
}

/// Totals by category of one month.
#[derive(Debug, Clone, Serialize)]
pub struct MonthSummary {
    month: String,
    facts: Vec<Fact>,
}

/// A total computed locally.
#[derive(Debug, Clone, Copy)]
pub struct CategoryTotal<'a> {
    pub category: &'a str,
    pub total_cents: i64,
    pub movements: u32,
}

/// Names the people it sees and builds the redacted types. An alias is found by the hash
/// of the name; [`Redactor::save_aliases`] stores the new ones, so the same person keeps
/// the same number in every later request.
#[derive(Debug, Default)]
pub struct Redactor {
    aliases: BTreeMap<String, i64>,
    /// Hashes that are not stored yet.
    new_aliases: Vec<String>,
    /// Normalized full names of people, longest first when matching.
    people: BTreeSet<String>,
    /// Single words of those names.
    people_words: BTreeSet<String>,
    /// Words that follow "BIZUM DE" or "A FAVOR DE" in movements without a counterparty.
    /// They may belong to a concept, so they only count in card payments.
    hinted_words: BTreeSet<String>,
}

impl Redactor {
    /// Learns the people of `movements` (the other side of transfers and Bizum) so
    /// their names are removed from every other text too.
    pub fn new(movements: &[MovementText<'_>]) -> Self {
        let mut redactor = Self::default();
        for movement in movements {
            redactor.learn(movement);
        }
        redactor
    }

    /// Learns from every movement of the ledger and takes the aliases already given.
    pub fn from_ledger(conn: &Connection) -> Result<Self, AiError> {
        let mut redactor = Self::default();
        let mut statement = conn.prepare(
            "SELECT description, counterparty, amount_cents FROM transactions ORDER BY id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let description: String = row.get(0)?;
            let counterparty: Option<String> = row.get(1)?;
            redactor.learn(&MovementText {
                description: &description,
                counterparty: counterparty.as_deref(),
                amount_cents: row.get(2)?,
            });
        }
        redactor.aliases = conn
            .prepare("SELECT name_hash, id FROM ai_aliases")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(redactor)
    }

    /// Stores the aliases given since [`Redactor::from_ledger`]. Only hashes of names.
    pub fn save_aliases(&mut self, conn: &Connection) -> Result<(), AiError> {
        for hash in self.new_aliases.drain(..) {
            conn.execute(
                "INSERT INTO ai_aliases (id, name_hash) VALUES (?1, ?2)",
                rusqlite::params![self.aliases[&hash], hash],
            )?;
        }
        Ok(())
    }

    fn learn(&mut self, movement: &MovementText<'_>) {
        let (transfer, bizum) = transfer_kind(movement);
        let Some(counterparty) = movement.counterparty else {
            if transfer {
                self.hinted_words
                    .extend(named_in_transfer(movement.description));
            }
            return;
        };
        let name = clean_words(counterparty);
        let is_person = bizum || (transfer && !has_legal_suffix(&name));
        if is_person && !name.is_empty() {
            for word in &name {
                if word.len() >= 3 && !is_business_word(word) && !STOPWORDS.contains(&&**word) {
                    self.people_words.insert(word.clone());
                }
            }
            self.people.insert(name.join(" "));
        }
    }

    fn alias(&mut self, key: &str) -> String {
        let hash = hash(key);
        let number = match self.aliases.get(&hash) {
            Some(number) => *number,
            None => {
                let next = self.aliases.values().max().copied().unwrap_or(0) + 1;
                self.aliases.insert(hash.clone(), next);
                self.new_aliases.push(hash);
                next
            }
        };
        format!("PERSONA_{number}")
    }

    /// The text that stands for the other side of `movement`.
    pub fn merchant(&mut self, movement: &MovementText<'_>) -> String {
        self.business(movement).unwrap_or_else(|| {
            let counterparty = movement.counterparty.map(normalize_text);
            self.alias(
                &counterparty
                    .filter(|c| !c.is_empty())
                    .unwrap_or_else(|| normalize_text(movement.description)),
            )
        })
    }

    /// Whether the movement says something about a business, so that it is worth asking
    /// about: not a transfer, a Bizum or somebody's name.
    pub fn is_about_a_business(&mut self, movement: &MovementText<'_>) -> bool {
        !transfer_kind(movement).0 && self.business(movement).is_some()
    }

    /// The name of the business, if the other side is one.
    fn business(&mut self, movement: &MovementText<'_>) -> Option<String> {
        let (transfer, bizum) = transfer_kind(movement);
        let card = starts_with_any(movement.description, &CARD_PREFIXES);
        let debit = starts_with_any(movement.description, &DEBIT_PREFIXES);
        let strict = transfer || (movement.amount_cents > 0 && !card);
        let counterparty = movement
            .counterparty
            .filter(|c| !normalize_text(c).is_empty());
        if !transfer && is_card_purchase(movement, counterparty) {
            return self.shop(movement.description, counterparty);
        }
        let source = match counterparty {
            Some(c) => c.to_owned(),
            // Free text is never read as a merchant.
            None if !transfer && (card || debit) => {
                merchant_key(movement.description, None).unwrap_or_default()
            }
            None => String::new(),
        };
        let mut words = clean_words(&source);
        let typed = card && counterparty.is_none() && words.iter().any(|w| is_typed_word(w));
        let business = !words.is_empty()
            && !bizum
            && !typed
            && if strict {
                counterparty.is_some() && has_legal_suffix(&words)
            } else {
                has_business_evidence(&words)
            };
        if !business {
            return None;
        }
        if has_legal_suffix(&words) || words.iter().any(|w| is_business_word(w)) {
            self.remove_people(&mut words);
        } else {
            // Only a brand vouches for this text: nothing else goes with it.
            words.retain(|w| BRANDS.contains(&&**w));
        }
        words.truncate(MAX_WORDS);
        // "PERSONA_1" and nothing else is not a business.
        (words.len() != 1 || !words[0].contains('_')).then(|| words.join(" "))
    }

    /// The shop of a card payment, without the names of people. `None` when nothing but
    /// a person is left.
    fn shop(&mut self, description: &str, counterparty: Option<&str>) -> Option<String> {
        let source = match counterparty {
            Some(c) => c.to_owned(),
            None => merchant_key(description, None)?,
        };
        let mut words = clean_words(&source);
        cut_card_trailer(&mut words);
        if words.is_empty() {
            return None;
        }
        let text = format!("{} ", words.join(" "));
        if let Some(shop) = NAMED_SHOPS
            .iter()
            .find(|shop| text.starts_with(&format!("{shop} ")))
        {
            return Some((*shop).to_owned());
        }
        let trade = has_legal_suffix(&words) || words.iter().any(|w| is_business_word(w));
        if words.len() == 1 && BRANDS.contains(&words[0].as_str()) {
            return words.pop();
        }
        if !trade && has_business_evidence(&words) {
            words.retain(|w| is_shop_word(w));
            words.truncate(MAX_WORDS);
            return Some(words.join(" "));
        }
        let named: Vec<bool> = (0..words.len())
            .map(|i| self.is_name_at(&words, i))
            .collect();
        let collector = COLLECTORS.contains(&words[0].as_str());
        if !collector && !named.contains(&true) {
            words.truncate(MAX_WORDS);
            return Some(words.join(" "));
        }
        // There is somebody in it: only the words known to be about shops stay.
        let known = |i: usize| is_shop_word(&words[i]) && !named[i];
        if !(0..words.len()).any(known) {
            return None;
        }
        let first_name = named.iter().position(|n| *n);
        let mut kept: Vec<String> = Vec::new();
        for (i, word) in words.iter().enumerate() {
            if Some(i) == first_name {
                let rest: Vec<&str> = (i..words.len())
                    .filter(|&j| !known(j))
                    .map(|j| words[j].as_str())
                    .collect();
                kept.push(self.alias(&rest.join(" ")));
            } else if known(i) || (i == 0 && collector) {
                kept.push(word.clone());
            }
        }
        kept.truncate(MAX_WORDS);
        Some(kept.join(" "))
    }

    /// Whether the word at `i` of a card payment is, or may well be, part of a name.
    fn is_name_at(&self, words: &[String], i: usize) -> bool {
        let word = &words[i];
        if is_shop_word(word) && !NAME_BRANDS.contains(&word.as_str()) {
            return false;
        }
        let listed = |w: &str| is_person_word(w) || names::is_glued_name(w);
        if listed(word)
            || CARD_HONORIFICS.contains(&word.as_str())
            || self.people_words.contains(word)
            || self.hinted_words.contains(word)
        {
            return true;
        }
        let unknown =
            |w: &String| w.len() >= 3 && !is_shop_word(w) && !STOPWORDS.contains(&w.as_str());
        let next = words.get(i + 1);
        if names::is_ambiguous(word) {
            let name_like = |w: &String| listed(w) || names::is_ambiguous(w);
            let before = i.checked_sub(1).and_then(|p| words.get(p));
            return next.is_some_and(name_like)
                || before.is_some_and(name_like)
                || (i == 0 && next.is_some_and(unknown));
        }
        // An initial: "J XYLOFANTE", but not the end of "ALGO S L".
        i == 0 && word.len() == 1 && next.is_some_and(unknown)
    }

    /// Replaces people inside a business name: names learnt from transfers, and from
    /// the first listed first name or surname to the end.
    fn remove_people(&mut self, words: &mut Vec<String>) {
        let from = words.iter().position(|w| {
            !BRANDS.contains(&&**w)
                && (is_person_word(w) || (!is_business_word(w) && self.people_words.contains(w)))
        });
        if let Some(from) = from {
            let name = words[from..].join(" ");
            let alias = self.alias(&name);
            words.truncate(from);
            words.push(alias);
        }
    }

    /// For text the owner wrote, such as a category name: keeps the wording, drops
    /// words with digits and replaces people.
    pub fn label(&mut self, text: &str) -> String {
        let words: Vec<&str> = text
            .split_whitespace()
            .filter(|w| !w.chars().any(|c| c.is_ascii_digit()))
            .collect();
        let normalized: Vec<String> = words.iter().map(|w| normalize_text(w)).collect();
        let joined = format!(" {} ", normalized.join(" "));
        let from = normalized
            .iter()
            .position(|w| is_person_word(w))
            .into_iter()
            .chain(self.people.iter().filter_map(|person| {
                joined
                    .find(&format!(" {person} "))
                    .map(|at| joined[..at].split_whitespace().count())
            }))
            .min();
        match from {
            Some(from) => {
                let alias = self.alias(&normalized[from..].join(" "));
                let mut kept: Vec<&str> = words[..from].to_vec();
                kept.push(&alias);
                kept.join(" ")
            }
            None => words.join(" "),
        }
    }

    /// `movements` and `categories` become a batch of at most [`MAX_BATCH`].
    pub fn label_batch(
        &mut self,
        movements: &[MovementText<'_>],
        categories: &[(i64, &str)],
    ) -> LabelBatch {
        let categories = categories
            .iter()
            .map(|(id, name)| CategoryOption {
                id: *id,
                // "Group / Subcategory": each part is filtered on its own.
                name: name
                    .split(" / ")
                    .map(|part| self.label(part))
                    .collect::<Vec<_>>()
                    .join(" / "),
            })
            .collect();
        let movements = movements
            .iter()
            .take(MAX_BATCH)
            .zip(1u32..)
            .map(|(movement, id)| LabelItem {
                id,
                merchant: self.merchant(movement),
                direction: Direction::of(movement.amount_cents),
                approx_eur: approx_eur(movement.amount_cents),
            })
            .collect();
        LabelBatch {
            categories,
            examples: Vec::new(),
            movements,
        }
    }

    /// Adds corrections of the owner to a batch: only businesses, and only categories
    /// the batch already offers.
    pub fn add_examples(&mut self, batch: &mut LabelBatch, examples: &[(MovementText<'_>, i64)]) {
        for (movement, category_id) in examples {
            if batch.examples.len() == MAX_EXAMPLES {
                break;
            }
            if batch.categories.iter().any(|c| c.id == *category_id)
                && self.is_about_a_business(movement)
            {
                batch.examples.push(LabelExample {
                    merchant: self.merchant(movement),
                    direction: Direction::of(movement.amount_cents),
                    category_id: *category_id,
                });
            }
        }
    }

    /// `month` is `YYYY-MM`; anything else becomes empty.
    pub fn month_summary(&mut self, month: &str, totals: &[CategoryTotal<'_>]) -> MonthSummary {
        let valid = month.len() == 7
            && month.bytes().enumerate().all(|(i, b)| {
                if i == 4 {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            });
        let facts = totals
            .iter()
            .zip(1u32..)
            .map(|(total, id)| {
                let cents = total.total_cents.unsigned_abs();
                Fact {
                    id,
                    category: self.label(total.category),
                    direction: Direction::of(total.total_cents),
                    // A total of one movement is that movement's amount: round it.
                    total_eur: if total.movements <= 1 {
                        approx_eur(total.total_cents).to_string()
                    } else {
                        format!("{}.{:02}", cents / 100, cents % 100)
                    },
                    movements: total.movements,
                }
            })
            .collect();
        MonthSummary {
            month: if valid {
                month.to_owned()
            } else {
                String::new()
            },
            facts,
        }
    }
}

/// An amount rounded to a step that grows with it, in whole euros.
pub fn approx_eur(cents: i64) -> u64 {
    let cents = cents.unsigned_abs();
    let step: u64 = match cents {
        0..=999 => 1,
        1_000..=9_999 => 5,
        10_000..=49_999 => 10,
        50_000..=199_999 => 50,
        _ => 100,
    };
    let step_cents = step * 100;
    let rounded = (cents + step_cents / 2) / step_cents * step;
    if cents > 0 {
        rounded.max(1)
    } else {
        0
    }
}

/// Upper-case words without accents; words with digits are gone and everything from
/// a reference marker on is cut.
fn clean_words(text: &str) -> Vec<String> {
    let masked = crate::redact::redact(text);
    normalize_text(&masked)
        .split(' ')
        .take_while(|w| !CUT_MARKERS.contains(w))
        .filter(|w| !w.is_empty() && !w.chars().any(|c| c.is_ascii_digit()))
        .filter(|w| !MASK_WORDS.contains(w) && !w.chars().all(|c| c == 'X'))
        .map(str::to_owned)
        .collect()
}

/// `(transfer or Bizum, Bizum)`.
fn transfer_kind(movement: &MovementText<'_>) -> (bool, bool) {
    let text = normalize_text(movement.description);
    let bizum = text.split(' ').any(|w| w == "BIZUM");
    let transfer = bizum
        || text.split(' ').any(|w| {
            matches!(w, "TRANSF" | "TRANS" | "TRF" | "TFR")
                || w.starts_with("TRANSFER")
                || w.starts_with("TRASPASO")
        });
    (transfer, bizum)
}

/// Whether the description starts with one of the operation words, as whole words.
fn starts_with_any(description: &str, prefixes: &[&str]) -> bool {
    let text = format!("{} ", normalize_text(description));
    prefixes.iter().any(|p| {
        text.strip_prefix(p)
            .is_some_and(|rest| rest.starts_with(' '))
    })
}

fn has_legal_suffix(words: &[String]) -> bool {
    let tail = |n: usize| {
        if words.len() > n {
            words[words.len() - n..].join(" ")
        } else {
            String::new()
        }
    };
    LEGAL_SUFFIXES.contains(&tail(1).as_str()) || matches!(tail(2).as_str(), "S L" | "S A" | "C B")
}

fn has_business_evidence(words: &[String]) -> bool {
    has_legal_suffix(words)
        || words.iter().any(|w| {
            is_business_word(w)
                || (BRANDS.contains(&&**w)
                    && (words.len() == 1 || !NAME_BRANDS.contains(&&**w)))
        })
}

fn is_business_word(word: &str) -> bool {
    BUSINESS_WORDS.contains(&word)
}

fn is_person_word(word: &str) -> bool {
    names::is_first_name(word) || names::is_surname(word) || HONORIFICS.contains(&word)
}

/// Words that say what a shop sells or is, and brands: none of them is a name.
fn is_shop_word(word: &str) -> bool {
    is_business_word(word)
        || SHOP_WORDS.contains(&word)
        || (BRANDS.contains(&word) && !NAME_BRANDS.contains(&word))
}

fn is_typed_word(word: &str) -> bool {
    TYPED_WORDS.contains(&word)
}

fn hash(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// Whether a movement is a card payment for the rule of the unrecognised shop.
///
/// "COMPRA" can also start the concept of a transfer, which some banks give as the only
/// description. The shape is certain with a card number next to the operation or behind
/// "CON LA TARJETA". Otherwise it has to be money going out, in capitals, without words
/// people use in concepts and, if there is a counterparty, with the same text in both.
fn is_card_purchase(movement: &MovementText<'_>, counterparty: Option<&str>) -> bool {
    let description = movement.description;
    let text = normalize_text(description);
    if !starts_with_any(description, &CARD_PREFIXES) && !starts_with_any(description, &CARD_CHARGES)
    {
        return false;
    }
    if format!(" {text} ").contains(" A FAVOR DE ") {
        return false;
    }
    let is_card_number =
        |w: &str| w.len() >= 4 && w.chars().all(|c| c == 'X' || c.is_ascii_digit());
    let words: Vec<&str> = text.split(' ').collect();
    let number_at = words
        .iter()
        .position(|w| !OPERATION_WORDS.contains(w))
        .filter(|at| is_card_number(words[*at]));
    // Four digits alone may be a year or an amount somebody typed ("compra 2026 ...").
    let card_number = number_at.is_some_and(|at| {
        words[at].contains('X')
            || words[at].len() >= 12
            || words[..at].iter().any(|w| matches!(*w, "TARJ" | "TARJETA"))
    });
    let behind = text
        .split_once(" CON LA TARJETA ")
        .and_then(|(_, rest)| rest.split(' ').next());
    if card_number || behind.is_some_and(is_card_number) {
        return true;
    }
    if movement.amount_cents > 0 {
        return false;
    }
    let shouted = description
        .split_whitespace()
        .filter(|w| {
            counterparty.is_some()
                || normalize_text(w)
                    .split(' ')
                    .any(|part| !OPERATION_WORDS.contains(&part))
        })
        .all(|w| !w.chars().any(char::is_lowercase));
    let rest = merchant_key(description, None).unwrap_or_default();
    let same_as_counterparty = match counterparty.map(normalize_text) {
        Some(c) if !rest.is_empty() => c.split(' ').next() == rest.split(' ').next(),
        _ => true,
    };
    shouted && same_as_counterparty && !rest.split(' ').any(is_typed_word)
}

/// Drops "CON LA TARJETA ... EL ..." from the end.
fn cut_card_trailer(words: &mut Vec<String>) {
    if let Some(at) = words
        .iter()
        .position(|w| w == "TARJETA" || w == "TARJ")
        .filter(|at| *at > 0)
    {
        words.truncate(at);
        while words
            .last()
            .is_some_and(|w| matches!(w.as_str(), "CON" | "LA" | "SU" | "DE"))
        {
            words.pop();
        }
    }
}

/// Up to three words that follow "BIZUM DE", "TRANSFERENCIA A" or "A FAVOR DE".
fn named_in_transfer(description: &str) -> Vec<String> {
    let words = clean_words(description);
    let Some(from) = (1..words.len()).find(|&i| {
        let (before, word) = (words[i - 1].as_str(), words[i].as_str());
        (before == "FAVOR" && word == "DE")
            || (matches!(word, "DE" | "A")
                && (matches!(before, "BIZUM" | "INMEDIATA") || before.starts_with("TRANSF"))
                && words.get(i + 1).is_none_or(|next| next != "FAVOR"))
    }) else {
        return Vec::new();
    };
    words[from + 1..]
        .iter()
        .take_while(|w| !is_typed_word(w))
        .take(3)
        .filter(|w| w.len() >= 3 && !is_shop_word(w) && !STOPWORDS.contains(&w.as_str()))
        .cloned()
        .collect()
}

/// Leading words of a card purchase and of a direct debit, from those that
/// `normalize.rs` knows. A bare "PAGO" is left out: people type it.
const CARD_PREFIXES: [&str; 6] = [
    "COMPRA",
    "PAGO MOVIL",
    "PAGO CON TARJETA",
    "PAGO EN",
    "TARJETA",
    "TARJ",
];
const DEBIT_PREFIXES: [&str; 3] = ["RECIBO", "ADEUDO", "CARGO"];

/// Card purchases that start like a direct debit.
const CARD_CHARGES: [&str; 2] = ["CARGO TARJETA", "CARGO TARJ"];

/// Words of the operation itself, before the name of the shop.
const OPERATION_WORDS: [&str; 9] = [
    "COMPRA", "PAGO", "CARGO", "TARJETA", "TARJ", "MOVIL", "CON", "EN", "",
];

/// Words of the concepts people type, which a shop name rarely has.
const TYPED_WORDS: [&str; 41] = [
    "PARA",
    "POR",
    "CON",
    "MI",
    "MIS",
    "TU",
    "TUS",
    "SU",
    "NUESTRO",
    "NUESTRA",
    "QUE",
    "ME",
    "TE",
    "NOS",
    "REGALO",
    "CUMPLE",
    "CUMPLEANOS",
    "CENA",
    "COMIDA",
    "GRACIAS",
    "DINERO",
    "BOTE",
    "PRESTAMO",
    "DEUDA",
    "DEVOLVER",
    "DEVUELVO",
    "DEBO",
    "MITAD",
    "PARTE",
    "PAGADO",
    "ENTRADA",
    "ENTRADAS",
    "VIAJE",
    "VACACIONES",
    "BODA",
    "CLASES",
    "ALQUILER",
    "FIANZA",
    "PLAZO",
    "PLAZOS",
    "METALICO",
];

/// They charge on behalf of others, often private people: what follows them is not
/// taken for a shop.
const COLLECTORS: [&str; 12] = [
    "PAYPAL", "SUMUP", "ZETTLE", "IZETTLE", "SQ", "SQUARE", "STRIPE", "WALLAPOP", "VINTED", "WISE",
    "REVOLUT", "VERSE",
];

/// Known shops whose name looks like a person's.
const NAMED_SHOPS: [&str; 14] = [
    "LEROY MERLIN",
    "ADOLFO DOMINGUEZ",
    "ROBERTO VERINO",
    "PEDRO DEL HIERRO",
    "PURIFICACION GARCIA",
    "MARCO ALDANY",
    "JACK JONES",
    "MAX MARA",
    "DR MARTENS",
    "MERCEDES BENZ",
    "ROSA CLARA",
    "LOLA CASADEMUNT",
    "SANTIAGO BERNABEU",
    "TOMMY HILFIGER",
];

/// More words about shops. They let a card payment keep its meaning next to a name
/// ("BAR PERSONA_1"); they are no evidence of a business anywhere else.
const SHOP_WORDS: [&str; 128] = [
    "BAR",
    "CAFE",
    "CAFES",
    "CASA",
    "BURGER",
    "PIZZA",
    "KEBAB",
    "GRILL",
    "ASADOR",
    "MESON",
    "BODEGA",
    "HELADERIA",
    "CHURRERIA",
    "OBRADOR",
    "HORNO",
    "FORN",
    "CATERING",
    "COMIDAS",
    "SUSHI",
    "WOK",
    "TAPAS",
    "COCINA",
    "RESTAURANT",
    "COFFEE",
    "BAKERY",
    "MARKET",
    "SUPER",
    "SHOP",
    "STORE",
    "TIENDA",
    "BAZAR",
    "MODA",
    "ROPA",
    "CALZADOS",
    "SHOES",
    "OUTLET",
    "ELECTRODOMESTICOS",
    "INFORMATICA",
    "MOVILES",
    "MUEBLES",
    "HOGAR",
    "HOME",
    "DECORACION",
    "JUGUETERIA",
    "JUGUETES",
    "REGALOS",
    "DEPORTES",
    "SPORT",
    "FITNESS",
    "GYM",
    "PISCINA",
    "PADEL",
    "YOGA",
    "PILATES",
    "FISIOTERAPIA",
    "FISIO",
    "PSICOLOGIA",
    "MEDICO",
    "HOSPITAL",
    "DENTISTA",
    "ODONTOLOGIA",
    "PODOLOGIA",
    "ESTETICA",
    "BARBERIA",
    "BELLEZA",
    "SPA",
    "TAXI",
    "TAXIS",
    "BUS",
    "METRO",
    "TREN",
    "AUTOBUSES",
    "TALLER",
    "NEUMATICOS",
    "GARAJE",
    "LAVADO",
    "ESTACION",
    "SERVICIO",
    "GASOLINA",
    "PEAJE",
    "APARCAMIENTO",
    "APARTAMENTOS",
    "CAMPING",
    "HOSTEL",
    "VIAJES",
    "TRAVEL",
    "MUSEO",
    "CINE",
    "TEATRE",
    "LIBROS",
    "KIOSKO",
    "QUIOSCO",
    "PRENSA",
    "LOTERIA",
    "LOTERIAS",
    "TABACOS",
    "PAN",
    "CARNES",
    "PESCADOS",
    "FRUTAS",
    "VERDURAS",
    "ULTRAMARINOS",
    "PERRUQUERIA",
    "DROGUERIA",
    "PERFUMERIA",
    "COSMETICA",
    "VETERINARIO",
    "MASCOTAS",
    "ESCUELA",
    "FORMACION",
    "GUARDERIA",
    "UNIVERSIDAD",
    "CORREOS",
    "NOTARIA",
    "ABOGADOS",
    "GESTORIA",
    "ASESORIA",
    "TINTORERIA",
    "COPISTERIA",
    "IMPRENTA",
    "EATS",
    "PRIME",
    "PUB",
    "DISCOTECA",
    "CLUB",
    "SIDRERIA",
    "MARISQUERIA",
    "VINOS",
];

/// More marks of a person, only for card payments.
const CARD_HONORIFICS: [&str; 7] = ["DR", "DRA", "DOCTOR", "DOCTORA", "VDA", "HNOS", "HNO"];

/// Brands that are also first names.
const NAME_BRANDS: [&str; 2] = ["ZARA", "IBERIA"];

const STOPWORDS: [&str; 10] = [
    "DE", "DEL", "LA", "LAS", "LOS", "EL", "SAN", "SANTA", "VAN", "DA",
];

const CUT_MARKERS: [&str; 10] = [
    "CONCEPTO",
    "REF",
    "REFERENCIA",
    "MANDATO",
    "NUM",
    "FACTURA",
    "CONTRATO",
    "POLIZA",
    "ALUMNO",
    "TITULAR",
];

const MASK_WORDS: [&str; 4] = ["IBAN", "UUID", "JWT", "NUMBER"];

const LEGAL_SUFFIXES: [&str; 10] = [
    "SL", "SA", "SLU", "SAU", "SLL", "SCOOP", "LTD", "GMBH", "INC", "BV",
];

/// Words that mark a business and are not usual surnames.
const BUSINESS_WORDS: [&str; 48] = [
    "SUPERMERCADO",
    "SUPERMERCADOS",
    "HIPERMERCADO",
    "MERCADO",
    "ALIMENTACION",
    "FRUTERIA",
    "CARNICERIA",
    "PESCADERIA",
    "PANADERIA",
    "PASTELERIA",
    "CAFETERIA",
    "RESTAURANTE",
    "PIZZERIA",
    "TABERNA",
    "CERVECERIA",
    "HAMBURGUESERIA",
    "FARMACIA",
    "PARAFARMACIA",
    "CLINICA",
    "DENTAL",
    "OPTICA",
    "VETERINARIA",
    "PELUQUERIA",
    "GIMNASIO",
    "FERRETERIA",
    "LIBRERIA",
    "PAPELERIA",
    "FLORISTERIA",
    "ESTANCO",
    "JOYERIA",
    "ZAPATERIA",
    "LAVANDERIA",
    "AUTOESCUELA",
    "TALLERES",
    "GASOLINERA",
    "GASOLINERAS",
    "PARKING",
    "AUTOPISTA",
    "HOTEL",
    "HOSTAL",
    "CINES",
    "TEATRO",
    "COLEGIO",
    "ACADEMIA",
    "SEGUROS",
    "TELECOM",
    "ENERGIA",
    "AYUNTAMIENTO",
];

const BRANDS: [&str; 40] = [
    "MERCADONA",
    "LIDL",
    "ALDI",
    "CARREFOUR",
    "EROSKI",
    "ALCAMPO",
    "CONSUM",
    "AHORRAMAS",
    "HIPERCOR",
    "AMAZON",
    "ALIEXPRESS",
    "IKEA",
    "DECATHLON",
    "ZARA",
    "PRIMARK",
    "MEDIAMARKT",
    "FNAC",
    "NETFLIX",
    "SPOTIFY",
    "HBO",
    "DISNEY",
    "STEAM",
    "REPSOL",
    "CEPSA",
    "GALP",
    "SHELL",
    "BALLENOIL",
    "PLENOIL",
    "IBERDROLA",
    "ENDESA",
    "NATURGY",
    "MOVISTAR",
    "VODAFONE",
    "DIGI",
    "RENFE",
    "IBERIA",
    "RYANAIR",
    "UBER",
    "CABIFY",
    "GLOVO",
];

const HONORIFICS: [&str; 7] = ["DON", "DONA", "SR", "SRA", "HIJOS", "VIUDA", "HERMANOS"];

#[cfg(test)]
mod tests {
    use super::*;

    fn movement<'a>(description: &'a str, counterparty: Option<&'a str>) -> MovementText<'a> {
        MovementText {
            description,
            counterparty,
            amount_cents: -1234,
        }
    }

    fn merchant(description: &str, counterparty: Option<&str>) -> String {
        let m = movement(description, counterparty);
        Redactor::new(&[m]).merchant(&m)
    }

    #[test]
    fn businesses_are_recognised_by_suffix_word_or_brand() {
        for (description, counterparty, expected) in [
            ("COMPRA TARJ. 1234 CAFETERIA LUNA", None, "CAFETERIA LUNA"),
            ("Compra en MERCADONA 0045", None, "MERCADONA"),
            ("COMPRA XXXX1234 NETFLIX COM", None, "NETFLIX"),
            ("ADEUDO", Some("Aguas Demo, S.A."), "AGUAS DEMO S A"),
            (
                "RECIBO",
                Some("Gimnasio Centro REF 99887766"),
                "GIMNASIO CENTRO",
            ),
            (
                "TRANSFERENCIA A",
                Some("Alquileres Demo SL"),
                "ALQUILERES DEMO SL",
            ),
        ] {
            assert_eq!(
                merchant(description, counterparty),
                expected,
                "{description}"
            );
        }
    }

    #[test]
    fn everyone_else_is_a_person() {
        for (description, counterparty) in [
            ("BIZUM DE Ana Demo CENA DEL SABADO", Some("Ana Demo")),
            ("BIZUM A FAVOR DE Zubiri cosas", None),
            ("TRANSFERENCIA A FAVOR DE Pedro Demo alquiler", None),
            // A business word is not enough for a transfer.
            ("TRANSFERENCIA", Some("Farmacia Demo")),
            ("COMPRA TARJ. 1234 XYLO ZUBIRI", None),
            ("ingreso", Some("Itziar Etxeberria")),
            ("", None),
        ] {
            assert_eq!(
                merchant(description, counterparty),
                "PERSONA_1",
                "{description}"
            );
        }
    }

    #[test]
    fn names_inside_business_names_are_cut() {
        for (description, expected) in [
            ("COMPRA FARMACIA ANA DEMO", "FARMACIA PERSONA_1"),
            ("COMPRA FERRETERIA GARCIA", "FERRETERIA PERSONA_1"),
            ("COMPRA TALLERES HERMANOS ZUBIRI SL", "TALLERES PERSONA_1"),
        ] {
            assert_eq!(merchant(description, None), expected);
        }
    }

    #[test]
    fn people_from_transfers_are_removed_everywhere() {
        let movements = [
            movement("BIZUM", Some("Itziar Zubeldia")),
            movement("COMPRA", Some("Talleres Zubeldia")),
        ];
        let mut redactor = Redactor::new(&movements);
        assert_eq!(redactor.merchant(&movements[0]), "PERSONA_1");
        assert_eq!(redactor.merchant(&movements[1]), "TALLERES PERSONA_2");
        // The same person gets the same alias wherever the name shows up.
        assert_eq!(
            redactor.label("Cosas de Itziar Zubeldia"),
            "Cosas de PERSONA_1"
        );
    }

    #[test]
    fn a_brand_does_not_let_the_words_around_it_through() {
        for (description, expected) in [
            ("COMPRA GLOVO ANA DEMO", "GLOVO"),
            ("COMPRA UBER PEDRO GARCIA", "UBER"),
            ("COMPRA AMAZON ITZIAR ZUBELDIA", "AMAZON"),
            ("COMPRA ZARA", "ZARA"),
            ("COMPRA ZARA LOPEZ", "PERSONA_1"),
        ] {
            assert_eq!(merchant(description, None), expected, "{description}");
        }
        let movements = [
            movement("BIZUM", Some("Itziar Zubeldia")),
            movement("COMPRA AMAZON ITZIAR ZUBELDIA", None),
        ];
        assert_eq!(Redactor::new(&movements).merchant(&movements[1]), "AMAZON");
    }

    #[test]
    fn money_coming_in_needs_a_legal_suffix_unless_by_card() {
        for (description, counterparty, expected) in [
            ("INGRESO", "Zara Lopez Demo", "PERSONA_1"),
            ("INGRESO", "Farmacia Demo", "PERSONA_1"),
            ("INGRESO", "Alquileres Demo SL", "ALQUILERES DEMO SL"),
            ("COMPRA DEVOLUCION", "Mercadona", "MERCADONA"),
        ] {
            let incoming = MovementText {
                amount_cents: 1234,
                ..movement(description, Some(counterparty))
            };
            assert_eq!(
                Redactor::new(&[incoming]).merchant(&incoming),
                expected,
                "{counterparty}"
            );
        }
    }

    #[test]
    fn typed_concepts_are_not_read_as_merchants() {
        for description in [
            "Cena restaurante con Zubeldia",
            "TRF Farmacia regalo de Zubeldia",
            "TRANSFERENCIAS Academia Zubeldia",
            "COMPRA TRANSFER Academia Zubeldia",
            "PAGO restaurante Zubeldia",
        ] {
            assert_eq!(merchant(description, None), "PERSONA_1", "{description}");
        }
        assert_eq!(
            merchant("ADEUDO RECIBO FARMACIA LUNA", None),
            "FARMACIA LUNA"
        );
    }

    #[test]
    fn a_card_payment_is_taken_for_a_shop() {
        for (description, counterparty, expected) in [
            ("COMPRA TARJ. 1234 LA TAGLIATELLA", None, "LA TAGLIATELLA"),
            ("COMPRA LA TAGLIATELLA", None, "LA TAGLIATELLA"),
            ("COMPRA BURGER KING 0045", None, "BURGER KING"),
            ("COMPRA XXXX1234 OPENAI", None, "OPENAI"),
            ("COMPRA TARJ. 1234", Some("OpenAI"), "OPENAI"),
            ("COMPRA", Some("Trebolina Norte"), "TREBOLINA NORTE"),
            ("CARGO TARJETA 5555 TREBOLINA", None, "TREBOLINA"),
            (
                "COMPRA EN TREBOLINA NORTE, CON LA TARJETA : 5489XXXXXXXX1234 EL 2027-01-02",
                None,
                "TREBOLINA NORTE",
            ),
            ("COMPRA UBER EATS", None, "UBER EATS"),
            ("COMPRA LEROY MERLIN GETAFE", None, "LEROY MERLIN"),
            ("COMPRA CAFETERIA LUNA", None, "CAFETERIA LUNA"),
        ] {
            assert_eq!(
                merchant(description, counterparty),
                expected,
                "{description}"
            );
        }
    }

    #[test]
    fn names_of_people_are_removed_from_card_payments() {
        for (text, expected) in [
            ("BAR PACO", "BAR PERSONA_1"),
            ("PACO BAR", "PERSONA_1 BAR"),
            ("PELUQUERIA MERITXELL XYLOFANTE", "PELUQUERIA PERSONA_1"),
            // The unknown word may be the surname, before or after the name.
            ("XYLOFANTE ITZIAR", "PERSONA_1"),
            ("ITZIAR XYLOFANTE", "PERSONA_1"),
            ("FERRETERIA XYLOFANTE ITZIAR", "FERRETERIA PERSONA_1"),
            ("SERGIO YOLANDA", "PERSONA_1"),
            ("JUANPEREZ", "PERSONA_1"),
            ("J XYLOFANTE", "PERSONA_1"),
            ("DRA XYLOFANTE", "PERSONA_1"),
            ("MOHAMED XYLOFANTE", "PERSONA_1"),
            // Names that are also everyday words.
            ("ROSA XYLOFANTE", "PERSONA_1"),
            ("PILAR LUNA", "PERSONA_1"),
            ("LA ROSA NEGRA", "LA ROSA NEGRA"),
            // Who charges for others says nothing about the shop.
            ("PAYPAL XYLOFANTE", "PERSONA_1"),
            ("SUMUP XYLOFANTE", "PERSONA_1"),
            ("SUMUP BAR XYLOFANTE", "SUMUP BAR"),
        ] {
            let description = format!("COMPRA TARJ. 1234 {text}");
            assert_eq!(merchant(&description, None), expected, "{text}");
            assert_eq!(
                merchant("COMPRA TARJ. 1234", Some(text)),
                expected,
                "{text}"
            );
        }
    }

    #[test]
    fn a_typed_concept_is_not_a_card_payment() {
        for (description, counterparty) in [
            ("COMPRA REGALO PARA XYLOFANTE", None),
            ("Compra bici Xylofante", None),
            ("compra 2 entradas Xylofante", None),
            ("COMPRA ENTRADAS XYLOFANTE", None),
            ("compra 2026 Xylofante", None),
            ("Compra 1500 Xylofante Trebolina", None),
            ("compra con la tarjeta de Xylofante", None),
            ("PAGO EN METALICO XYLOFANTE", None),
            ("TARJETA REGALO XYLOFANTE", None),
            ("PAGO MOVIL A FAVOR DE Xylofante", None),
            ("PAGO MOVIL A FAVOR DE XYLOFANTE", None),
            // The concept of a transfer, with the person in the counterparty.
            ("compra", Some("Xylofante Trebolina")),
            ("COMPRA BICI", Some("Xylofante Trebolina")),
            ("TRANSFERENCIA COMPRA BICI", Some("Xylofante Trebolina")),
            ("BIZUM COMPRA", Some("Xylofante Trebolina")),
        ] {
            assert_eq!(
                merchant(description, counterparty),
                "PERSONA_1",
                "{description}"
            );
        }
        // Somebody pays the owner and types a concept.
        let incoming = MovementText {
            amount_cents: 1234,
            ..movement("COMPRA MUEBLES XYLOFANTE", None)
        };
        assert_eq!(Redactor::default().merchant(&incoming), "PERSONA_1");
    }

    #[test]
    fn direct_debits_keep_the_strict_rule() {
        for (description, expected) in [
            ("RECIBO TREBOLINA NORTE", "PERSONA_1"),
            ("ADEUDO XYLOFANTE", "PERSONA_1"),
            (
                "RECIBO Academia clases de Itziar Zubeldia",
                "ACADEMIA CLASES DE PERSONA_1",
            ),
        ] {
            assert_eq!(merchant(description, None), expected, "{description}");
        }
        assert_eq!(merchant("CARGO", Some("Xylofante Trebolina")), "PERSONA_1");
    }

    #[test]
    fn people_named_in_a_bizum_without_counterparty_are_hidden_in_card_payments() {
        let movements = [
            movement("BIZUM A FAVOR DE Xylofante Trebolina cosas", None),
            movement("TRANSFERENCIA DE Calabacina", None),
            movement("COMPRA TARJ. 1234 TREBOLINA", None),
            movement("COMPRA TARJ. 1234 MODA CALABACINA", None),
        ];
        let mut redactor = Redactor::new(&movements);
        assert_eq!(redactor.merchant(&movements[2]), "PERSONA_1");
        assert_eq!(redactor.merchant(&movements[3]), "MODA PERSONA_2");
    }

    #[test]
    fn the_shop_words_are_not_names() {
        for name in names::all().filter(|n| !NAME_BRANDS.contains(n)) {
            assert!(!is_shop_word(name) && !is_typed_word(name), "{name}");
        }
    }

    #[test]
    fn only_businesses_are_worth_asking_about() {
        let mut redactor = Redactor::default();
        for (description, counterparty, expected) in [
            ("COMPRA TARJ. 1234 TREBOLINA", None, true),
            ("COMPRA TARJ. 1234 BAR PACO", None, true),
            ("COMPRA TARJ. 1234 PACO", None, false),
            ("BIZUM", Some("Ana Demo"), false),
            ("TRANSFERENCIA", Some("Alquileres Demo SL"), false),
            ("RECIBO GARCIA FARMACIA", None, false),
            ("RECIBO FARMACIA LUNA", None, true),
        ] {
            let m = movement(description, counterparty);
            assert_eq!(redactor.is_about_a_business(&m), expected, "{description}");
        }
    }

    #[test]
    fn stored_aliases_do_not_depend_on_the_order_or_on_deleted_rows() {
        let conn = crate::db::open_in_memory(&crate::db::DbKey::from_bytes([7; 32])).unwrap();
        let ana = movement("BIZUM", Some("Ana Demo"));
        let pedro = movement("BIZUM", Some("Pedro Demo"));
        let mut first = Redactor::from_ledger(&conn).unwrap();
        assert_eq!(first.merchant(&ana), "PERSONA_1");
        assert_eq!(first.merchant(&pedro), "PERSONA_2");
        first.save_aliases(&conn).unwrap();
        first.save_aliases(&conn).unwrap();

        let mut later = Redactor::from_ledger(&conn).unwrap();
        assert_eq!(
            later.merchant(&movement("BIZUM", Some("Eva Demo"))),
            "PERSONA_3"
        );
        assert_eq!(later.merchant(&pedro), "PERSONA_2");
        later.save_aliases(&conn).unwrap();

        let stored: String = conn
            .query_row("SELECT group_concat(name_hash) FROM ai_aliases", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(!stored.to_uppercase().contains("DEMO"));
    }

    #[test]
    fn aliases_are_stable() {
        let mut redactor = Redactor::default();
        let ana = movement("BIZUM", Some("Ana Demo"));
        let pedro = movement("BIZUM", Some("Pedro Demo"));
        assert_eq!(redactor.merchant(&ana), "PERSONA_1");
        assert_eq!(redactor.merchant(&pedro), "PERSONA_2");
        assert_eq!(redactor.merchant(&ana), "PERSONA_1");
    }

    #[test]
    fn seed_categories_are_not_mistaken_for_people() {
        let conn = crate::db::open_in_memory(&crate::db::DbKey::from_bytes([7; 32])).unwrap();
        let mut statement = conn.prepare("SELECT name FROM categories").unwrap();
        let names: Vec<String> = statement
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let mut redactor = Redactor::default();
        for name in names {
            assert_eq!(redactor.label(&name), name);
        }
    }

    #[test]
    fn amounts_are_rounded() {
        for (cents, expected) in [
            (0, 0),
            (-1, 1),
            (349, 3),
            (-1234, 10),
            (8_765, 90),
            (-23_456, 230),
            (123_456, 1250),
            (-987_654, 9900),
        ] {
            assert_eq!(approx_eur(cents), expected, "{cents}");
        }
    }

    #[test]
    fn totals_are_exact_only_for_several_movements() {
        let summary = Redactor::default().month_summary(
            "2026-12",
            &[
                CategoryTotal {
                    category: "Supermercado",
                    total_cents: -31_245,
                    movements: 6,
                },
                CategoryTotal {
                    category: "Alquiler 2026",
                    total_cents: -70_137,
                    movements: 1,
                },
            ],
        );
        assert_eq!(summary.facts[0].total_eur, "312.45");
        assert_eq!(summary.facts[1].total_eur, "700");
        assert_eq!(summary.facts[1].category, "Alquiler");
        assert_eq!(summary.month, "2026-12");
        assert_eq!(Redactor::default().month_summary("Ana", &[]).month, "");
    }
}
