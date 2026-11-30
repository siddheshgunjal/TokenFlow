/// Static API-equivalent pricing for Claude models (USD per million tokens).
///
/// Rates are checked against Anthropic's published pricing (2026-11-29).
/// Unknown models are never guessed: they return `priced = false, cost_usd = 0.0`.
pub const PRICING_VERSION: i64 = 1;

#[derive(Debug, Clone, Copy)]
pub struct ModelPrice {
    pub prefix: &'static str,
    pub input_per_m: f64,
    pub output_per_m: f64,
    pub cache_read_per_m: f64,
    pub cache_write_5m_per_m: f64,
    pub cache_write_1h_per_m: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PricedCost {
    pub cost_usd: f64,
    pub priced: bool,
}

const HAIKU_5_5_LOW: ModelPrice = ModelPrice {
    prefix: "claude-haiku-5-5",
    input_per_m: 0.10,
    output_per_m: 0.50,
    cache_read_per_m: 0.01,
    cache_write_5m_per_m: 0.125,
    cache_write_1h_per_m: 0.20,
};

const HAIKU_5_5_HIGH: ModelPrice = ModelPrice {
    prefix: "claude-haiku-5-5",
    input_per_m: 0.50,
    output_per_m: 2.50,
    cache_read_per_m: 0.05,
    cache_write_5m_per_m: 0.625,
    cache_write_1h_per_m: 1.00,
};

const PRICE_TABLE: &[ModelPrice] = &[
    ModelPrice {
        prefix: "claude-opus-5-5",
        input_per_m: 4.00,
        output_per_m: 20.00,
        cache_read_per_m: 0.20,
        cache_write_5m_per_m: 5.00,
        cache_write_1h_per_m: 8.00,
    },
    ModelPrice {
        prefix: "claude-opus-5",
        input_per_m: 5.00,
        output_per_m: 25.00,
        cache_read_per_m: 0.50,
        cache_write_5m_per_m: 6.25,
        cache_write_1h_per_m: 10.00,
    },
    ModelPrice {
        prefix: "claude-opus-4-8",
        input_per_m: 5.00,
        output_per_m: 25.00,
        cache_read_per_m: 0.50,
        cache_write_5m_per_m: 6.25,
        cache_write_1h_per_m: 10.00,
    },
    ModelPrice {
        prefix: "claude-opus-4-7",
        input_per_m: 5.00,
        output_per_m: 25.00,
        cache_read_per_m: 0.50,
        cache_write_5m_per_m: 6.25,
        cache_write_1h_per_m: 10.00,
    },
    ModelPrice {
        prefix: "claude-opus-4-6",
        input_per_m: 5.00,
        output_per_m: 25.00,
        cache_read_per_m: 0.50,
        cache_write_5m_per_m: 6.25,
        cache_write_1h_per_m: 10.00,
    },
    ModelPrice {
        prefix: "claude-opus-4-5",
        input_per_m: 5.00,
        output_per_m: 25.00,
        cache_read_per_m: 0.50,
        cache_write_5m_per_m: 6.25,
        cache_write_1h_per_m: 10.00,
    },
    ModelPrice {
        prefix: "claude-opus-4-1",
        input_per_m: 15.00,
        output_per_m: 75.00,
        cache_read_per_m: 1.50,
        cache_write_5m_per_m: 18.75,
        cache_write_1h_per_m: 30.00,
    },
    ModelPrice {
        prefix: "claude-opus-4",
        input_per_m: 15.00,
        output_per_m: 75.00,
        cache_read_per_m: 1.50,
        cache_write_5m_per_m: 18.75,
        cache_write_1h_per_m: 30.00,
    },
    ModelPrice {
        prefix: "claude-sonnet-5-5",
        input_per_m: 2.00,
        output_per_m: 10.00,
        cache_read_per_m: 0.10,
        cache_write_5m_per_m: 2.50,
        cache_write_1h_per_m: 4.00,
    },
    ModelPrice {
        prefix: "claude-sonnet-5",
        input_per_m: 2.00,
        output_per_m: 10.00,
        cache_read_per_m: 0.20,
        cache_write_5m_per_m: 2.50,
        cache_write_1h_per_m: 4.00,
    },
    ModelPrice {
        prefix: "claude-sonnet-4-6",
        input_per_m: 3.00,
        output_per_m: 15.00,
        cache_read_per_m: 0.30,
        cache_write_5m_per_m: 3.75,
        cache_write_1h_per_m: 6.00,
    },
    ModelPrice {
        prefix: "claude-sonnet-4-5",
        input_per_m: 3.00,
        output_per_m: 15.00,
        cache_read_per_m: 0.30,
        cache_write_5m_per_m: 3.75,
        cache_write_1h_per_m: 6.00,
    },
    ModelPrice {
        prefix: "claude-sonnet-4",
        input_per_m: 3.00,
        output_per_m: 15.00,
        cache_read_per_m: 0.30,
        cache_write_5m_per_m: 3.75,
        cache_write_1h_per_m: 6.00,
    },
    ModelPrice {
        prefix: "claude-3-7-sonnet",
        input_per_m: 3.00,
        output_per_m: 15.00,
        cache_read_per_m: 0.30,
        cache_write_5m_per_m: 3.75,
        cache_write_1h_per_m: 6.00,
    },
    ModelPrice {
        prefix: "claude-3-5-sonnet",
        input_per_m: 3.00,
        output_per_m: 15.00,
        cache_read_per_m: 0.30,
        cache_write_5m_per_m: 3.75,
        cache_write_1h_per_m: 6.00,
    },
    ModelPrice {
        prefix: "claude-haiku-4-5",
        input_per_m: 1.00,
        output_per_m: 5.00,
        cache_read_per_m: 0.10,
        cache_write_5m_per_m: 1.25,
        cache_write_1h_per_m: 2.00,
    },
    ModelPrice {
        prefix: "claude-3-5-haiku",
        input_per_m: 0.80,
        output_per_m: 4.00,
        cache_read_per_m: 0.08,
        cache_write_5m_per_m: 1.00,
        cache_write_1h_per_m: 1.60,
    },
];

/// Normalizes a Claude model id for prefix lookup:
/// - trim & lowercase
/// - strip leading `anthropic/` (or `anthropic.` after normalization)
/// - replace `.` with `-`
/// - strip trailing `-YYYYMMDD` or `-YYYY-MM-DD` date suffix
pub fn normalize_model_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let without_provider = trimmed.strip_prefix("anthropic/").unwrap_or(&trimmed);
    let dashed = without_provider.replace('.', "-");
    strip_trailing_date(&dashed).to_string()
}

fn strip_trailing_date(s: &str) -> &str {
    // Check for `-YYYYMMDD` (9 chars)
    if s.len() > 9 {
        let tail = &s[s.len() - 9..];
        if tail.starts_with('-') && tail[1..].bytes().all(|b| b.is_ascii_digit()) {
            return &s[..s.len() - 9];
        }
    }
    // Check for `-YYYY-MM-DD` (11 chars)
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
    if normalized == prefix {
        return true;
    }
    normalized
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.starts_with('-'))
}

pub fn lookup_price(model: &str, processed_input_tokens: i64) -> Option<ModelPrice> {
    let normalized = normalize_model_id(model);
    if normalized.is_empty() {
        return None;
    }

    if matches_prefix(&normalized, "claude-haiku-5-5") {
        return Some(if processed_input_tokens <= 100_000 {
            HAIKU_5_5_LOW
        } else {
            HAIKU_5_5_HIGH
        });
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
    cache_creation_tokens: i64,
    cache_creation_1h_tokens: i64,
) -> PricedCost {
    let input = input_tokens.max(0);
    let output = output_tokens.max(0);
    let cache_read = cache_read_tokens.max(0);
    let cache_creation = cache_creation_tokens.max(0);
    let cache_1h = cache_creation_1h_tokens.clamp(0, cache_creation);
    let cache_5m = (cache_creation - cache_1h).max(0);
    let processed_input = input + cache_read + cache_creation;

    let Some(price) = lookup_price(model, processed_input) else {
        return PricedCost {
            cost_usd: 0.0,
            priced: false,
        };
    };

    let cost_usd = (input as f64 * price.input_per_m
        + output as f64 * price.output_per_m
        + cache_read as f64 * price.cache_read_per_m
        + cache_5m as f64 * price.cache_write_5m_per_m
        + cache_1h as f64 * price.cache_write_1h_per_m)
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
    fn normalizes_provider_prefix_dots_and_date_suffix() {
        assert_eq!(
            normalize_model_id("anthropic/claude-sonnet-4-5-20250929"),
            "claude-sonnet-4-5"
        );
        assert_eq!(
            normalize_model_id("Claude-Opus-4.5-2025-11-01"),
            "claude-opus-4-5"
        );
    }

    #[test]
    fn longest_prefix_wins_opus_4_5_over_opus_4() {
        let p45 = lookup_price("claude-opus-4-5-20251101", 1000).expect("opus 4.5");
        assert_eq!(p45.prefix, "claude-opus-4-5");
        assert!((p45.input_per_m - 5.0).abs() < 1e-9);

        let p4 = lookup_price("claude-opus-4-20250514", 1000).expect("opus 4");
        assert_eq!(p4.prefix, "claude-opus-4");
        assert!((p4.input_per_m - 15.0).abs() < 1e-9);
    }

    #[test]
    fn haiku_5_5_tier_switches_above_100k_processed_input() {
        let low = compute_turn_cost("claude-haiku-5-5", 50_000, 1_000, 50_000, 0, 0);
        assert!(low.priced);
        // 50k * 0.10/M + 1k * 0.50/M + 50k * 0.01/M = 0.005 + 0.0005 + 0.0005 = 0.006
        assert!((low.cost_usd - 0.006).abs() < 1e-6);

        let high = compute_turn_cost("claude-haiku-5-5", 50_001, 1_000, 50_000, 0, 0);
        assert!(high.priced);
        // 50001 * 0.50/M + 1k * 2.50/M + 50k * 0.05/M = 0.0250005 + 0.0025 + 0.0025 = 0.0300005
        assert!((high.cost_usd - 0.0300005).abs() < 1e-6);
    }

    #[test]
    fn cache_write_5m_and_1h_split_computes_expected_cost() {
        // claude-sonnet-4-5: in=3, out=15, read=0.3, write_5m=3.75, write_1h=6.0
        let res = compute_turn_cost(
            "claude-sonnet-4-5-20250929",
            1_000_000,
            100_000,
            2_000_000,
            500_000,
            200_000, // 300k 5m + 200k 1h
        );
        assert!(res.priced);
        // 3.0 + 1.5 + 0.6 + 0.3*3.75 (1.125) + 0.2*6.0 (1.2) = 7.425
        assert!((res.cost_usd - 7.425).abs() < 1e-6);
    }

    #[test]
    fn unknown_model_is_unpriced_and_zero_cost() {
        let res = compute_turn_cost("claude-mythos-9-9", 10_000, 1_000, 0, 0, 0);
        assert!(!res.priced);
        assert_eq!(res.cost_usd, 0.0);
    }
}
