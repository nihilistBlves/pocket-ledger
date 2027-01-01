//! Price per model in integer micro-dollars. No floating point.
//!
//! Checked on [`CHECKED_ON`] against
//! <https://platform.claude.com/docs/en/about-claude/pricing>. Cache writes are the
//! 5-minute ones; the app does not use the cache yet.

pub const CHECKED_ON: &str = "2027-01-01";

/// Haiku 5.5 costs five times more above this many input tokens, so larger
/// requests are refused instead of priced.
pub const HAIKU_MAX_INPUT_TOKENS: u64 = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    /// Labels and recurring names.
    Haiku55,
    /// Reports, advice and chat.
    Opus56,
}

/// Micro-dollars per million tokens.
#[derive(Debug, Clone, Copy)]
pub struct Price {
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
}

impl Model {
    pub fn id(self) -> &'static str {
        match self {
            Model::Haiku55 => "claude-haiku-5-5",
            Model::Opus56 => "claude-opus-5-6",
        }
    }

    pub fn price(self) -> Price {
        match self {
            Model::Haiku55 => Price {
                input: 100_000,
                output: 500_000,
                cache_write: 125_000,
                cache_read: 10_000,
            },
            Model::Opus56 => Price {
                input: 4_000_000,
                output: 20_000_000,
                cache_write: 5_000_000,
                cache_read: 200_000,
            },
        }
    }

    /// Cost of `usage` in micro-dollars, rounded up.
    pub fn cost(self, usage: TokenUsage) -> u64 {
        let price = self.price();
        let total: u128 = [
            (usage.input, price.input),
            (usage.output, price.output),
            (usage.cache_write, price.cache_write),
            (usage.cache_read, price.cache_read),
        ]
        .into_iter()
        .map(|(tokens, per_million)| u128::from(tokens) * u128::from(per_million))
        .sum();
        u64::try_from(total.div_ceil(1_000_000)).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(input: u64, output: u64) -> TokenUsage {
        TokenUsage {
            input,
            output,
            ..TokenUsage::default()
        }
    }

    #[test]
    fn prices_match_the_checked_page() {
        let million = usage(1_000_000, 1_000_000);
        assert_eq!(Model::Haiku55.cost(million), 600_000);
        assert_eq!(Model::Opus56.cost(million), 24_000_000);
        let cache = TokenUsage {
            cache_write: 1_000_000,
            cache_read: 1_000_000,
            ..TokenUsage::default()
        };
        assert_eq!(Model::Haiku55.cost(cache), 135_000);
        assert_eq!(Model::Opus56.cost(cache), 5_200_000);
    }

    #[test]
    fn cost_rounds_up_and_never_overflows() {
        assert_eq!(Model::Haiku55.cost(usage(0, 0)), 0);
        assert_eq!(Model::Haiku55.cost(usage(1, 0)), 1);
        assert_eq!(Model::Haiku55.cost(usage(11, 0)), 2);
        assert!(Model::Opus56.cost(usage(u64::MAX, u64::MAX)) > 0);
    }
}
