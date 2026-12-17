/// Static API-equivalent pricing for Gemini models (USD per million tokens).
///
/// Rates are API-equivalent estimates used only to express the "value" of local
/// usage; they are never billed. Unknown models are never guessed: they return
/// `priced = false, cost_usd = 0.0`. Prefixes use dashes to match
/// [`normalize_model_id`], which converts dots to dashes.
pub const PRICING_VERSION: i64 = 1;

#[derive(Debug, Clone, Copy)]
pub struct ModelPrice {
    pub prefix: &'static str,
    pub input_per_m: f64,
    pub output_per_m: f64,
    pub cache_read_per_m: f64,
    pub cache_write_per_m: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PricedCost {
    pub cost_usd: f64,
    pub priced: bool,
}

const PRICE_TABLE: &[ModelPrice] = &[
    ModelPrice {
        prefix: "gemini-3-5-pro",
        input_per_m: 3.50,
        output_per_m: 14.00,
        cache_read_per_m: 0.35,
        cache_write_per_m: 3.50,
    },
    ModelPrice {
        prefix: "gemini-3-5-flash",
        input_per_m: 0.40,
        output_per_m: 2.50,
        cache_read_per_m: 0.04,
        cache_write_per_m: 0.40,
    },
    ModelPrice {
        prefix: "gemini-3-pro",
        input_per_m: 2.50,
        output_per_m: 10.00,
        cache_read_per_m: 0.25,
        cache_write_per_m: 2.50,
    },
    ModelPrice {
        prefix: "gemini-3-flash",
        input_per_m: 0.30,
        output_per_m: 1.50,
        cache_read_per_m: 0.03,
        cache_write_per_m: 0.30,
    },
    ModelPrice {
        prefix: "gemini-2-5-flash-lite",
        input_per_m: 0.10,
        output_per_m: 0.40,
        cache_read_per_m: 0.01,
        cache_write_per_m: 0.10,
    },
    ModelPrice {
        prefix: "gemini-2-5-flash",
        input_per_m: 0.30,
        output_per_m: 2.50,
        cache_read_per_m: 0.03,
        cache_write_per_m: 0.30,
    },
    ModelPrice {
        prefix: "gemini-2-5-pro",
        input_per_m: 1.25,
        output_per_m: 10.00,
        cache_read_per_m: 0.125,
        cache_write_per_m: 1.25,
    },
];

pub fn normalize_model_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let without_vendor = trimmed
        .split_once('/')
        .map(|(_, rest)| rest)
        .unwrap_or(&trimmed);
    let dashed = without_vendor.replace('.', "-");
    strip_trailing_date(&dashed).to_string()
}

fn strip_trailing_date(s: &str) -> &str {
    if s.len() > 9 {
        let tail = &s[s.len() - 9..];
        if tail.starts_with('-') && tail[1..].bytes().all(|b| b.is_ascii_digit()) {
            return &s[..s.len() - 9];
        }
    }
    if s.len() > 11 {
        let tail = &s[s.len() - 11..];
        let bytes = tail.as_bytes();
        if bytes[0] == b'-'
            && bytes[5] == b'-'
            && bytes[8] == b'-'
            && bytes[1..5].iter().all(|b| b.is_ascii_digit())
            && bytes[6..8].iter().all(|b| b.is_ascii_digit())
            && bytes[9..11].iter().all(|b| b.is_ascii_digit())
        {
            return &s[..s.len() - 11];
        }
    }
    s
}

fn matches_prefix(normalized: &str, prefix: &str) -> bool {
    normalized == prefix
        || normalized
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('-'))
}

pub fn lookup_price(model: &str) -> Option<ModelPrice> {
    let normalized = normalize_model_id(model);
    if normalized.is_empty() {
        return None;
    }
    let mut best: Option<ModelPrice> = None;
    for entry in PRICE_TABLE {
        if matches_prefix(&normalized, entry.prefix)
            && best.is_none_or(|b| entry.prefix.len() > b.prefix.len())
        {
            best = Some(*entry);
        }
    }
    best
}

pub fn compute_turn_cost(
    model: &str,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
) -> PricedCost {
    let input = input_tokens.max(0);
    let output = output_tokens.max(0);
    let cache_read = cache_read_tokens.max(0);
    let cache_write = cache_write_tokens.max(0);

    let Some(price) = lookup_price(model) else {
        return PricedCost {
            cost_usd: 0.0,
            priced: false,
        };
    };

    let cost_usd = (input as f64 * price.input_per_m
        + output as f64 * price.output_per_m
        + cache_read as f64 * price.cache_read_per_m
        + cache_write as f64 * price.cache_write_per_m)
        / 1_000_000.0;

    PricedCost {
        cost_usd,
        priced: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_dots_and_dates() {
        assert_eq!(
            normalize_model_id("gemini-2.5-flash-20260101"),
            "gemini-2-5-flash"
        );
    }

    #[test]
    fn longest_prefix_wins() {
        let p = lookup_price("gemini-2.5-flash-lite").expect("flash lite");
        assert_eq!(p.prefix, "gemini-2-5-flash-lite");
    }

    #[test]
    fn unknown_models_are_unpriced() {
        let res = compute_turn_cost("not-a-gemini", 1000, 1000, 0, 0);
        assert!(!res.priced);
        assert_eq!(res.cost_usd, 0.0);
    }

    #[test]
    fn computes_expected_cost() {
        // gemini-2.5-flash: in 0.30/M, out 2.50/M, read 0.03/M
        let res = compute_turn_cost("gemini-2.5-flash", 1_000_000, 100_000, 500_000, 0);
        assert!(res.priced);
        assert!((res.cost_usd - 0.565).abs() < 1e-9);
    }
}
