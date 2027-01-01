//! Optional AI features on the Claude API (ADR 0006, docs/plans/claude-api-connection.md).
//!
//! The only way out is [`run::run`] (or [`run::check_key`]):
//!
//! 1. AI is on, the feature switch is on, nothing is paused and a key exists.
//! 2. The request is built from redacted types only ([`redact`], [`client::Request`]).
//! 3. Its worst-case cost is reserved in `ai_usage` ([`budget`]).
//! 4. The database lock is released and the request is sent.
//! 5. The reservation is settled with the real usage.
//!
//! Only [`client`] imports the `anthropic` crate. Costs are integer micro-dollars.

pub mod budget;
pub mod client;
pub mod error;
pub mod key;
pub mod labels;
mod names;
pub mod preview;
pub mod pricing;
pub mod redact;
pub mod run;
pub mod settings;

#[cfg(test)]
mod labels_tests;
#[cfg(test)]
mod tests;

pub use error::AiError;

/// What a request is for. Each has its own switch and its own line in the usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Feature {
    Categorization,
    Recurring,
    Forecast,
    WeeklyBrief,
    MonthlyAnalysis,
    Recommendations,
    Chat,
}

/// The usage line of the "check the key" request. It has no switch.
pub const KEY_CHECK_ID: &str = "key_check";

impl Feature {
    pub const ALL: [Feature; 7] = [
        Feature::Categorization,
        Feature::Recurring,
        Feature::Forecast,
        Feature::WeeklyBrief,
        Feature::MonthlyAnalysis,
        Feature::Recommendations,
        Feature::Chat,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Feature::Categorization => "categorization",
            Feature::Recurring => "recurring",
            Feature::Forecast => "forecast",
            Feature::WeeklyBrief => "weekly_brief",
            Feature::MonthlyAnalysis => "monthly_analysis",
            Feature::Recommendations => "recommendations",
            Feature::Chat => "chat",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Feature::ALL.into_iter().find(|f| f.id() == id)
    }

    /// Whether the app has the feature yet. Each later phase adds its own.
    pub fn is_available(self) -> bool {
        matches!(self, Feature::Categorization)
    }
}
