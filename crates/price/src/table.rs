//! The price table: data in `prices.json`, read at compile time.

use serde::Deserialize;

/// Dollars per million tokens for each kind of token.
#[derive(Debug, Clone, Copy, Deserialize)]
pub(crate) struct Rates {
    input: f64,
    cache_write_5m: f64,
    cache_write_1h: f64,
    cache_read: f64,
    output: f64,
}

/// Rates for a request whose prompt is over a token count.
#[derive(Debug, Clone, Copy, Deserialize)]
struct LongPrompt {
    over_tokens: u64,
    #[serde(flatten)]
    rates: Rates,
}

/// One model's row.
#[derive(Debug, Clone, Deserialize)]
struct ModelPrice {
    id: String,
    #[serde(flatten)]
    rates: Rates,
    long_prompt: Option<LongPrompt>,
}

/// The token counts of one request, small enough to convert to `f64`
/// exactly.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Counts {
    pub input: u32,
    pub output: u32,
    pub cache_read: u32,
    pub cache_write_5m: u32,
    pub cache_write_1h: u32,
}

impl Counts {
    /// Every token that went into the prompt.
    fn prompt_tokens(&self) -> u64 {
        [
            self.input,
            self.cache_read,
            self.cache_write_5m,
            self.cache_write_1h,
        ]
        .into_iter()
        .map(u64::from)
        .sum()
    }
}

impl Rates {
    fn cost(&self, counts: &Counts) -> f64 {
        (f64::from(counts.input) * self.input
            + f64::from(counts.cache_write_5m) * self.cache_write_5m
            + f64::from(counts.cache_write_1h) * self.cache_write_1h
            + f64::from(counts.cache_read) * self.cache_read
            + f64::from(counts.output) * self.output)
            / 1e6
    }
}

/// Prices per model, with where and when they were read.
#[derive(Debug, Clone, Deserialize)]
pub struct PriceTable {
    source_url: String,
    read_on: String,
    models: Vec<ModelPrice>,
}

impl PriceTable {
    /// The table bundled in `prices.json`.
    ///
    /// # Errors
    ///
    /// The bundled file is not valid; a test guards against shipping that.
    pub fn bundled() -> Result<Self, serde_json::Error> {
        serde_json::from_str(include_str!("../prices.json"))
    }

    /// The page the prices were read from.
    #[must_use]
    pub fn source_url(&self) -> &str {
        &self.source_url
    }

    /// The date the prices were read, as `YYYY-MM-DD`.
    #[must_use]
    pub fn read_on(&self) -> &str {
        &self.read_on
    }

    /// The row for `model`: its id exactly, or its id with a dash and an
    /// eight digit date after it. Anything else has no row.
    fn find(&self, model: &str) -> Option<&ModelPrice> {
        self.models.iter().find(|row| {
            model.strip_prefix(row.id.as_str()).is_some_and(|rest| {
                rest.is_empty()
                    || rest.strip_prefix('-').is_some_and(|date| {
                        date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit())
                    })
            })
        })
    }

    /// Dollars for one request on `model`, or `None` when the model has no
    /// row.
    pub(crate) fn cost(&self, model: &str, counts: &Counts) -> Option<f64> {
        let row = self.find(model)?;
        let rates = match row.long_prompt {
            Some(long) if counts.prompt_tokens() > long.over_tokens => long.rates,
            _ => row.rates,
        };
        Some(rates.cost(counts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> PriceTable {
        PriceTable::bundled().unwrap()
    }

    #[test]
    fn bundled_table_records_where_and_when() {
        let table = table();
        assert!(table.source_url().starts_with("https://"));
        assert_eq!(table.read_on().len(), 10);
        assert!(!table.models.is_empty());
    }

    #[test]
    fn ids_are_unique() {
        let table = table();
        for (i, row) in table.models.iter().enumerate() {
            assert!(
                table
                    .models
                    .iter()
                    .skip(i + 1)
                    .all(|other| other.id != row.id),
                "{} appears twice",
                row.id
            );
        }
    }

    #[test]
    fn an_exact_id_or_a_dated_id_matches() {
        let table = table();
        assert!(table.find("claude-haiku-4-5").is_some());
        assert!(table.find("claude-haiku-4-5-20251001").is_some());
        assert!(table.find("claude-sonnet-4-20250514").is_some());
    }

    #[test]
    fn a_neighbouring_id_is_unknown_not_guessed() {
        let table = table();
        for unknown in [
            "claude-opus-5-6",
            "claude-fable-5-3",
            "claude-sonnet-9",
            "claude-opus",
            "claude-opus-4-7-preview",
            "claude-opus-4-7-2025",
            "claude-haiku-4-5-2025100x",
            "",
            "<synthetic>",
        ] {
            assert!(table.find(unknown).is_none(), "{unknown} should be unknown");
        }
    }

    #[test]
    fn the_longest_family_member_wins_by_being_exact() {
        let table = table();
        assert_eq!(
            table.find("claude-opus-5-5").map(|r| r.id.as_str()),
            Some("claude-opus-5-5")
        );
        assert_eq!(
            table.find("claude-opus-5").map(|r| r.id.as_str()),
            Some("claude-opus-5")
        );
        assert_eq!(
            table
                .find("claude-opus-4-1-20250805")
                .map(|r| r.id.as_str()),
            Some("claude-opus-4-1")
        );
    }

    #[test]
    fn prices_one_request_in_each_token_kind() {
        let counts = Counts {
            input: 1_000_000,
            output: 1_000_000,
            cache_read: 1_000_000,
            cache_write_5m: 1_000_000,
            cache_write_1h: 1_000_000,
        };
        let cost = table().cost("claude-opus-4-7", &counts).unwrap();
        assert!((cost - (5.0 + 25.0 + 0.5 + 6.25 + 10.0)).abs() < 1e-9);
    }

    #[test]
    fn a_long_prompt_pays_the_long_rates_per_request() {
        let table = table();
        let short = Counts {
            input: 50_000,
            output: 1_000_000,
            ..Counts::default()
        };
        let at_threshold = Counts {
            input: 100_000,
            output: 1_000_000,
            ..Counts::default()
        };
        let long = Counts {
            input: 60_000,
            cache_read: 40_001,
            output: 1_000_000,
            ..Counts::default()
        };
        let short_cost = table.cost("claude-haiku-5-5", &short).unwrap();
        let at_cost = table.cost("claude-haiku-5-5", &at_threshold).unwrap();
        let long_cost = table.cost("claude-haiku-5-5", &long).unwrap();
        assert!((short_cost - (0.005 + 0.5)).abs() < 1e-9);
        assert!((at_cost - (0.01 + 0.5)).abs() < 1e-9);
        assert!((long_cost - (0.03 + 0.002_000_05 + 2.5)).abs() < 1e-9);
    }
}
