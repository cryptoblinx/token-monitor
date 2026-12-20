//! Token counts and what they would cost at API prices (USD per million tokens).
//! Prices come from the official pricing page (checked 2026-12-20).

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
}

impl Tokens {
    pub fn add(&mut self, other: &Tokens) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write_5m += other.cache_write_5m;
        self.cache_write_1h += other.cache_write_1h;
    }

    /// Tokens the model had to process fresh: what is not a cache read.
    pub fn fresh(&self) -> u64 {
        self.input + self.output + self.cache_write_5m + self.cache_write_1h
    }

    /// Everything the request carried in its prompt.
    pub fn prompt(&self) -> u64 {
        self.input + self.cache_read + self.cache_write_5m + self.cache_write_1h
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Price {
    pub input: f64,
    pub write_5m: f64,
    pub write_1h: f64,
    pub read: f64,
    pub output: f64,
}

const fn price(input: f64, write_5m: f64, write_1h: f64, read: f64, output: f64) -> Price {
    Price {
        input,
        write_5m,
        write_1h,
        read,
        output,
    }
}

/// Longest prefix first: `claude-fable-5-2` must win over `claude-fable-5`.
const TABLE: &[(&str, Price)] = &[
    ("claude-fable-5-2", price(8.0, 10.0, 16.0, 0.20, 40.0)),
    ("claude-fable-5-1", price(10.0, 12.5, 20.0, 0.25, 50.0)),
    ("claude-fable-5", price(10.0, 12.5, 20.0, 1.0, 50.0)),
    ("claude-opus-5-5", price(4.0, 5.0, 8.0, 0.20, 20.0)),
    ("claude-opus-5", price(5.0, 6.25, 10.0, 0.50, 25.0)),
    ("claude-opus-4-1", price(15.0, 18.75, 30.0, 1.50, 75.0)),
    ("claude-opus-4-2", price(15.0, 18.75, 30.0, 1.50, 75.0)),
    ("claude-opus-4", price(5.0, 6.25, 10.0, 0.50, 25.0)),
    ("claude-sonnet-5-5", price(2.0, 2.5, 4.0, 0.10, 10.0)),
    ("claude-sonnet-5", price(2.0, 2.5, 4.0, 0.20, 10.0)),
    ("claude-sonnet-4", price(3.0, 3.75, 6.0, 0.30, 15.0)),
    ("claude-haiku-4", price(1.0, 1.25, 2.0, 0.10, 5.0)),
];

const HAIKU_55_SHORT: Price = price(0.10, 0.125, 0.20, 0.01, 0.50);
const HAIKU_55_LONG: Price = price(0.50, 0.625, 1.0, 0.05, 2.50);
const HAIKU_55_LONG_PROMPT: u64 = 100_000;

pub fn price_for(model: &str, tokens: &Tokens) -> Option<Price> {
    if model.starts_with("claude-haiku-5-5") {
        return Some(if tokens.prompt() > HAIKU_55_LONG_PROMPT {
            HAIKU_55_LONG
        } else {
            HAIKU_55_SHORT
        });
    }
    TABLE
        .iter()
        .find(|(prefix, _)| model.starts_with(prefix))
        .map(|(_, p)| *p)
}

/// Cost in USD, or `None` when the model has no known price. Fast mode doubles every rate.
pub fn cost_usd(model: &str, tokens: &Tokens, fast: bool) -> Option<f64> {
    let p = price_for(model, tokens)?;
    let per_million = tokens.input as f64 * p.input
        + tokens.output as f64 * p.output
        + tokens.cache_read as f64 * p.read
        + tokens.cache_write_5m as f64 * p.write_5m
        + tokens.cache_write_1h as f64 * p.write_1h;
    let factor = if fast { 2.0 } else { 1.0 };
    Some(per_million / 1_000_000.0 * factor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(input: u64, output: u64, read: u64, w5: u64, w1: u64) -> Tokens {
        Tokens {
            input,
            output,
            cache_read: read,
            cache_write_5m: w5,
            cache_write_1h: w1,
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn opus_55_matches_the_worked_example_of_the_pricing_page() {
        // Page example: 10k fresh input + 40k cache reads + 15k output = $0.348 (cache hit 0.05x).
        let c = cost_usd("claude-opus-5-5", &t(10_000, 15_000, 40_000, 0, 0), false).unwrap();
        assert!(close(c, 0.04 + 0.008 + 0.30), "{c}");
    }

    #[test]
    fn newest_fable_wins_over_its_shorter_prefix() {
        assert_eq!(
            price_for("claude-fable-5-2", &Tokens::default())
                .unwrap()
                .output,
            40.0
        );
        assert_eq!(
            price_for("claude-fable-5-1", &Tokens::default())
                .unwrap()
                .output,
            50.0
        );
        assert_eq!(
            price_for("claude-fable-5", &Tokens::default())
                .unwrap()
                .read,
            1.0
        );
    }

    #[test]
    fn cache_writes_are_priced_by_their_lifetime() {
        let c = cost_usd(
            "claude-sonnet-5-5",
            &t(0, 0, 0, 1_000_000, 1_000_000),
            false,
        )
        .unwrap();
        assert!(close(c, 2.5 + 4.0), "{c}");
    }

    #[test]
    fn fast_mode_doubles_the_cost() {
        let tokens = t(1_000_000, 1_000_000, 0, 0, 0);
        let normal = cost_usd("claude-opus-5-5", &tokens, false).unwrap();
        assert!(close(
            cost_usd("claude-opus-5-5", &tokens, true).unwrap(),
            normal * 2.0
        ));
    }

    #[test]
    fn haiku_55_costs_more_when_the_prompt_is_over_100k() {
        let short = cost_usd("claude-haiku-5-5", &t(100_000, 0, 0, 0, 0), false).unwrap();
        let long = cost_usd("claude-haiku-5-5", &t(40_000, 0, 61_000, 0, 0), false).unwrap();
        assert!(close(short, 0.01), "{short}");
        assert!(close(long, 0.04 * 0.5 + 0.061 * 0.05), "{long}");
    }

    #[test]
    fn unknown_models_have_no_price_instead_of_a_wrong_one() {
        assert_eq!(cost_usd("<synthetic>", &t(1, 1, 1, 1, 1), false), None);
        assert_eq!(cost_usd("gpt-9", &t(1, 1, 1, 1, 1), false), None);
    }

    #[test]
    fn fresh_and_prompt_totals_leave_out_what_they_should() {
        let x = t(1, 2, 100, 10, 20);
        assert_eq!(x.fresh(), 33);
        assert_eq!(x.prompt(), 131);
    }
}
