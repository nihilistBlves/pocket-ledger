//! Turns ledger rows into the only types [`super::client`] accepts (ADR 0006).
//!
//! Rules:
//! - A counterparty goes out by name only when there is evidence that it is a
//!   business: a legal suffix, a business word or a known brand. Everything else is
//!   a person and becomes a stable alias (`PERSONA_3`).
//! - A brand with no other evidence goes out alone, without the words around it. A
//!   brand that is also a first name counts only when it is the only word.
//! - Bizum is always a person. A transfer, or money coming in other than by card,
//!   is a business only with a legal suffix.
//! - Without a counterparty, the description is read only when it has the shape of
//!   a card purchase or a direct debit. Any other text may be a typed concept.
//! - Every word with a digit is dropped (IBANs, cards, references), and text is cut
//!   at reference markers.
//! - Inside a business name and in category names, what is recognised as a person
//!   (a name seen in a transfer, or a common Spanish first name or surname) is
//!   replaced, together with what follows it.
//! - A single amount is rounded. Notes and tags are not even inputs of this module.
//!
//! Limits of the heuristic (also in `docs/decisions/phase-b.md`): it cannot know that
//! a word is a name if it is in no list and in no transfer. An unusual name next to
//! a business word ("TALLERES ZUBELDIA"), in a card purchase, a direct debit or a
//! counterparty, is sent as written. In the other direction, shops it does not
//! recognise are sent as `PERSONA_n`, and category names that contain a listed name
//! are cut.

use std::collections::{BTreeSet, HashMap};

use serde::Serialize;

use crate::normalize::{merchant_key, normalize_text};

/// Largest categorization batch.
pub const MAX_BATCH: usize = 40;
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

/// Unknown merchants and the closed list of categories to pick from.
#[derive(Debug, Clone, Serialize)]
pub struct LabelBatch {
    categories: Vec<CategoryOption>,
    movements: Vec<LabelItem>,
}

impl LabelBatch {
    pub fn len(&self) -> usize {
        self.movements.len()
    }

    pub fn is_empty(&self) -> bool {
        self.movements.is_empty()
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

/// Names the people it sees and builds the redacted types. Aliases are stable for
/// as long as one `Redactor` lives; feed it the ledger in a fixed order to get the
/// same numbers again.
#[derive(Debug, Default)]
pub struct Redactor {
    aliases: HashMap<String, usize>,
    /// Normalized full names of people, longest first when matching.
    people: BTreeSet<String>,
    /// Single words of those names.
    people_words: BTreeSet<String>,
}

impl Redactor {
    /// Learns the people of `movements` (the other side of transfers and Bizum) so
    /// their names are removed from every other text too.
    pub fn new(movements: &[MovementText<'_>]) -> Self {
        let mut redactor = Self::default();
        for movement in movements {
            let (transfer, bizum) = transfer_kind(movement);
            let Some(counterparty) = movement.counterparty else {
                continue;
            };
            let name = clean_words(counterparty);
            let is_person = bizum || (transfer && !has_legal_suffix(&name));
            if is_person && !name.is_empty() {
                for word in &name {
                    if word.len() >= 3 && !is_business_word(word) && !STOPWORDS.contains(&&**word) {
                        redactor.people_words.insert(word.clone());
                    }
                }
                redactor.people.insert(name.join(" "));
            }
        }
        redactor
    }

    fn alias(&mut self, key: &str) -> String {
        let next = self.aliases.len() + 1;
        let number = *self.aliases.entry(key.to_owned()).or_insert(next);
        format!("PERSONA_{number}")
    }

    /// The text that stands for the other side of `movement`.
    pub fn merchant(&mut self, movement: &MovementText<'_>) -> String {
        let (transfer, bizum) = transfer_kind(movement);
        let card = starts_with_any(movement.description, &CARD_PREFIXES);
        let debit = starts_with_any(movement.description, &DEBIT_PREFIXES);
        let strict = transfer || (movement.amount_cents > 0 && !card);
        let counterparty = movement
            .counterparty
            .filter(|c| !normalize_text(c).is_empty());
        let source = match counterparty {
            Some(c) => c.to_owned(),
            // Free text is never read as a merchant.
            None if !transfer && (card || debit) => {
                merchant_key(movement.description, None).unwrap_or_default()
            }
            None => String::new(),
        };
        let mut words = clean_words(&source);
        let business = !words.is_empty()
            && !bizum
            && if strict {
                counterparty.is_some() && has_legal_suffix(&words)
            } else {
                has_business_evidence(&words)
            };
        if !business {
            let key = match counterparty {
                Some(c) => normalize_text(c),
                None => normalize_text(movement.description),
            };
            return self.alias(&key);
        }
        if has_legal_suffix(&words) || words.iter().any(|w| is_business_word(w)) {
            self.remove_people(&mut words);
        } else {
            // Only a brand vouches for this text: nothing else goes with it.
            words.retain(|w| BRANDS.contains(&&**w));
        }
        words.truncate(MAX_WORDS);
        words.join(" ")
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
                name: self.label(name),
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
            movements,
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
    FIRST_NAMES.contains(&word) || SURNAMES.contains(&word) || HONORIFICS.contains(&word)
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

/// Common first names in Spain, without the ones that are everyday words (Luz, Sol,
/// Mar, Paz, Cruz, Rosa, Salud).
const FIRST_NAMES: [&str; 132] = [
    "ADRIAN",
    "ADRIANA",
    "AINHOA",
    "AITANA",
    "AITOR",
    "ALBA",
    "ALBERTO",
    "ALEJANDRA",
    "ALEJANDRO",
    "ALEJO",
    "ALEX",
    "ALFONSO",
    "ALICIA",
    "ALVARO",
    "AMPARO",
    "ANA",
    "ANDREA",
    "ANDRES",
    "ANGEL",
    "ANGELA",
    "ANTONIA",
    "ANTONIO",
    "ARANTXA",
    "ARTURO",
    "BEATRIZ",
    "BEGONA",
    "BELEN",
    "BERNARDO",
    "BLANCA",
    "BORJA",
    "BRUNO",
    "CARLA",
    "CARLOS",
    "CARLOTA",
    "CARMEN",
    "CAROLINA",
    "CESAR",
    "CLARA",
    "CLAUDIA",
    "CONCEPCION",
    "CONSUELO",
    "CRISTIAN",
    "CRISTINA",
    "DANIEL",
    "DANIELA",
    "DAVID",
    "DIEGO",
    "DOLORES",
    "EDUARDO",
    "ELENA",
    "ELISA",
    "EMILIO",
    "EMMA",
    "ENCARNACION",
    "ENRIQUE",
    "ERIK",
    "ESPERANZA",
    "ESTEBAN",
    "ESTHER",
    "EVA",
    "FATIMA",
    "FELIPE",
    "FELIX",
    "FERNANDO",
    "FRANCISCA",
    "FRANCISCO",
    "GABRIEL",
    "GONZALO",
    "GUILLERMO",
    "HECTOR",
    "HUGO",
    "IGNACIO",
    "IKER",
    "INES",
    "INMACULADA",
    "IRENE",
    "ISABEL",
    "ISMAEL",
    "IVAN",
    "JAIME",
    "JAVIER",
    "JESUS",
    "JOAN",
    "JOAQUIN",
    "JORGE",
    "JOSE",
    "JOSEFA",
    "JUAN",
    "JUANA",
    "JULIA",
    "JULIAN",
    "JULIO",
    "LAURA",
    "LEIRE",
    "LEO",
    "LIDIA",
    "LORENA",
    "LOURDES",
    "LUCAS",
    "LUCIA",
    "LUIS",
    "LUISA",
    "MANOLO",
    "MANUEL",
    "MARCOS",
    "MARGARITA",
    "MARIA",
    "MARINA",
    "MARIO",
    "MARTA",
    "MARTIN",
    "MATEO",
    "MIGUEL",
    "MIREIA",
    "MONICA",
    "NATALIA",
    "NEREA",
    "NOELIA",
    "NURIA",
    "OSCAR",
    "PABLO",
    "PACO",
    "PATRICIA",
    "PAULA",
    "PEDRO",
    "PEPE",
    "RAFAEL",
    "RAQUEL",
    "RAUL",
    "ROCIO",
    "RODRIGO",
    "RUBEN",
];

const SURNAMES: [&str; 40] = [
    "GARCIA",
    "RODRIGUEZ",
    "GONZALEZ",
    "FERNANDEZ",
    "LOPEZ",
    "MARTINEZ",
    "SANCHEZ",
    "PEREZ",
    "GOMEZ",
    "JIMENEZ",
    "RUIZ",
    "HERNANDEZ",
    "DIAZ",
    "MORENO",
    "MUNOZ",
    "ALVAREZ",
    "ROMERO",
    "ALONSO",
    "GUTIERREZ",
    "NAVARRO",
    "TORRES",
    "DOMINGUEZ",
    "VAZQUEZ",
    "RAMOS",
    "GIL",
    "RAMIREZ",
    "SERRANO",
    "BLANCO",
    "MOLINA",
    "MORALES",
    "SUAREZ",
    "ORTEGA",
    "DELGADO",
    "CASTRO",
    "ORTIZ",
    "RUBIO",
    "MARIN",
    "SANZ",
    "IGLESIAS",
    "NUNEZ",
];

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
