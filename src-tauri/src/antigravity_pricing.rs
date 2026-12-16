/// Static API-equivalent pricing for models routed through Antigravity
/// (USD per million tokens).
///
/// Antigravity can route to Google Gemini models as well as Anthropic Claude
/// and OpenAI GPT models, so the table covers all three families. Rates are
/// API-equivalent estimates used only to express the "value" of local usage;
/// they are never billed. Unknown models are never guessed: they return
/// `priced = false, cost_usd = 0.0`.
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
    // --- Google Gemini family ---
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
        prefix: "gemini-4-argon",
        input_per_m: 5.00,
        output_per_m: 20.00,
        cache_read_per_m: 0.50,
        cache_write_per_m: 5.00,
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
    // --- Anthropic Claude family (routed) ---
    ModelPrice {
        prefix: "claude-opus-4-6",
        input_per_m: 5.00,
        output_per_m: 25.00,
        cache_read_per_m: 0.50,
        cache_write_per_m: 6.25,
    },
    ModelPrice {
        prefix: "claude-sonnet-4-5",
        input_per_m: 3.00,
        output_per_m: 15.00,
        cache_read_per_m: 0.30,
        cache_write_per_m: 3.75,
    },
    ModelPrice {
        prefix: "claude-haiku-4-5",
        input_per_m: 1.00,
        output_per_m: 5.00,
        cache_read_per_m: 0.10,
        cache_write_per_m: 1.25,
    },
    // --- OpenAI GPT family (routed) ---
    ModelPrice {
        prefix: "gpt-5",
        input_per_m: 1.25,
        output_per_m: 10.00,
        cache_read_per_m: 0.125,
        cache_write_per_m: 1.25,
    },
];

/// Lowercases, strips a `vendor/` prefix, converts dots to dashes, and removes
/// a trailing `-YYYYMMDD` / `-YYYY-MM-DD` date suffix so dated snapshot ids map
/// onto their canonical family name.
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

/// Longest-prefix match wins, so `gemini-3.5-flash` is not shadowed by a
/// hypothetical `gemini-3` entry.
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
    fn normalizes_aliases_dots_and_dates() {
        assert_eq!(
            normalize_model_id("Google/Gemini-3.5-Flash-20260101"),
            "gemini-3-5-flash"
        );
        assert_eq!(normalize_model_id("claude-opus-4-6"), "claude-opus-4-6");
    }

    #[test]
    fn longest_prefix_wins() {
        let p = lookup_price("gemini-3.5-flash-high").expect("gemini 3.5 flash");
        assert_eq!(p.prefix, "gemini-3-5-flash");
    }

    #[test]
    fn unknown_models_are_unpriced() {
        let res = compute_turn_cost("mystery-model-x", 1000, 1000, 0, 0);
        assert!(!res.priced);
        assert_eq!(res.cost_usd, 0.0);
    }

    #[test]
    fn computes_expected_cost() {
        // gemini-2.5-flash: in 0.30/M, out 2.50/M, read 0.03/M, write 0.30/M
        let res = compute_turn_cost("gemini-2.5-flash", 1_000_000, 100_000, 500_000, 0);
        assert!(res.priced);
        // 1M*0.30 + 100k*2.50 + 500k*0.03 = 0.30 + 0.25 + 0.015 = 0.565
        assert!((res.cost_usd - 0.565).abs() < 1e-9);
    }
}
