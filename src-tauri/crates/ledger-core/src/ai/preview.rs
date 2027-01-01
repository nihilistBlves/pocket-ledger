//! "Ver lo que se envía": the exact request bodies, built from invented movements
//! through the same redaction and request code as real ones.

use super::client::Request;
use super::redact::{CategoryTotal, MovementText, Redactor};
use super::{AiError, Feature};

/// `(description, counterparty, signed cents)`. All invented.
const MOVEMENTS: [(&str, Option<&str>, i64); 7] = [
    ("COMPRA TARJ. 1234 CAFETERIA LUNA", None, -345),
    // A card payment in a shop the app does not recognise, and one with a name in it.
    ("COMPRA TARJ. 1234 TREBOLINA NORTE", None, -2_790),
    ("COMPRA TARJ. 1234 BAR PACO", None, -1_250),
    ("ADEUDO RECIBO", Some("Aguas Ficticias, S.A."), -4_782),
    ("BIZUM DE Ana Demo cena del sábado", Some("Ana Demo"), 2_350),
    (
        "TRANSFERENCIA A FAVOR DE Pedro Demo alquiler",
        Some("Pedro Demo"),
        -65_025,
    ),
    ("COMPRA FERRETERIA GARCIA ****9876", None, -1_899),
];

/// A correction of the owner, sent as an example.
const CORRECTED: (&str, i64, i64) = ("COMPRA TARJ. 1234 PAPELERIA DEL PUENTE", -899, 4);

const CATEGORIES: [(i64, &str); 4] = [
    (1, "Supermercado"),
    (2, "Restaurantes"),
    (3, "Suministros"),
    (4, "Hogar"),
];

pub struct Preview {
    pub feature: Feature,
    pub model: &'static str,
    /// The invented data as it would be in the ledger.
    pub original: Vec<String>,
    pub request: Request,
}

fn euros(cents: i64) -> String {
    let sign = if cents < 0 { "−" } else { "+" };
    let cents = cents.unsigned_abs();
    format!("{sign}{},{:02} €", cents / 100, cents % 100)
}

pub fn samples() -> Result<Vec<Preview>, AiError> {
    let movements: Vec<MovementText<'_>> = MOVEMENTS
        .iter()
        .map(|&(description, counterparty, amount_cents)| MovementText {
            description,
            counterparty,
            amount_cents,
        })
        .collect();
    let mut redactor = Redactor::new(&movements);
    let mut batch = redactor.label_batch(&movements, &CATEGORIES);
    let (description, amount_cents, category) = CORRECTED;
    let corrected = MovementText {
        description,
        counterparty: None,
        amount_cents,
    };
    redactor.add_examples(&mut batch, &[(corrected, category)]);

    let totals = [
        CategoryTotal {
            category: "Supermercado",
            total_cents: -31_245,
            movements: 9,
        },
        CategoryTotal {
            category: "Suministros",
            total_cents: -11_820,
            movements: 3,
        },
        CategoryTotal {
            category: "Alquiler",
            total_cents: -65_025,
            movements: 1,
        },
    ];
    let summary = Redactor::default().month_summary("2026-12", &totals);

    Ok(vec![
        Preview {
            feature: Feature::Categorization,
            model: super::pricing::Model::Haiku55.id(),
            original: MOVEMENTS
                .iter()
                .map(|(description, counterparty, cents)| {
                    let who = counterparty.map(|c| format!(" · {c}")).unwrap_or_default();
                    format!("{description}{who} · {}", euros(*cents))
                })
                .chain([format!("{description} → Hogar (corregida por ti)")])
                .collect(),
            request: Request::labels(&batch)?,
        },
        Preview {
            feature: Feature::MonthlyAnalysis,
            model: super::pricing::Model::Opus56.id(),
            original: totals
                .iter()
                .map(|t| {
                    format!(
                        "{} · {} · {} mov.",
                        t.category,
                        euros(t.total_cents),
                        t.movements
                    )
                })
                .collect(),
            request: Request::month(&summary)?,
        },
    ])
}
