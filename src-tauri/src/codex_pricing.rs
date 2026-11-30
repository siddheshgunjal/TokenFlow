/// Static API-equivalent pricing for OpenAI / Codex models (USD per million tokens).
///
/// OpenAI's Responses API `input_tokens` includes `cached_input_tokens`, and
/// `output_tokens` includes `reasoning_output_tokens`. Callers must pass
/// disjoint `new_input_tokens = input_tokens - cached_input_tokens` and
/// `output_tokens` (which already includes `reasoning_tokens` at the output rate).
/// Unknown models are never guessed: they return `priced = false, cost_usd = 0.0`.
pub const PRICING_VERSION: i64 = 1;

#[derive(Debug, Clone, Copy)]
pub struct ModelPrice {
    pub prefix: &'static str,
    pub input_per_m: f64,
    pub cache_read_per_m: f64,
    pub output_per_m: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PricedCost {
    pub cost_usd: f64,
    pub priced: bool,
}

const PRICE_TABLE: &[ModelPrice] = &[
    ModelPrice {
        prefix: "gpt-5-pro",
        input_per_m: 15.00,
        cache_read_per_m: 3.75,
        output_per_m: 120.00,
    },
    ModelPrice {
        prefix: "gpt-5-4",
        input_per_m: 2.50,
        cache_read_per_m: 0.25,
        output_per_m: 15.00,
    },
    ModelPrice {
        prefix: "gpt-5-3-codex",
        input_per_m: 1.75,
        cache_read_per_m: 0.175,
        output_per_m: 14.00,
    },
    ModelPrice {
        prefix: "gpt-5-2-codex",
        input_per_m: 1.75,
        cache_read_per_m: 0.175,
        output_per_m: 14.00,
    },
    ModelPrice {
        prefix: "gpt-5-2",
        input_per_m: 1.75,
        cache_read_per_m: 0.175,
        output_per_m: 14.00,
    },
    ModelPrice {
        prefix: "gpt-5-1-codex-max",
        input_per_m: 1.25,
        cache_read_per_m: 0.125,
        output_per_m: 10.00,
    },
    ModelPrice {
        prefix: "gpt-5-1-codex-mini",
        input_per_m: 0.25,
        cache_read_per_m: 0.025,
        output_per_m: 2.00,
    },
    ModelPrice {
        prefix: "gpt-5-1-codex",
        input_per_m: 1.25,
        cache_read_per_m: 0.125,
        output_per_m: 10.00,
    },
    ModelPrice {
        prefix: "gpt-5-1",
        input_per_m: 1.25,
        cache_read_per_m: 0.125,
        output_per_m: 10.00,
    },
    ModelPrice {
        prefix: "gpt-5-codex",
        input_per_m: 1.25,
        cache_read_per_m: 0.125,
        output_per_m: 10.00,
    },
    ModelPrice {
        prefix: "gpt-5-mini",
        input_per_m: 0.25,
        cache_read_per_m: 0.025,
        output_per_m: 2.00,
    },
    ModelPrice {
        prefix: "gpt-5-nano",
        input_per_m: 0.05,
        cache_read_per_m: 0.005,
        output_per_m: 0.40,
    },
    ModelPrice {
        prefix: "gpt-5",
        input_per_m: 1.25,
        cache_read_per_m: 0.125,
        output_per_m: 10.00,
    },
    ModelPrice {
        prefix: "codex-mini",
        input_per_m: 1.50,
        cache_read_per_m: 0.375,
        output_per_m: 6.00,
    },
    ModelPrice {
        prefix: "o3-pro",
        input_per_m: 20.00,
        cache_read_per_m: 5.00,
        output_per_m: 80.00,
    },
    ModelPrice {
        prefix: "o3-mini",
        input_per_m: 1.10,
        cache_read_per_m: 0.55,
        output_per_m: 4.40,
    },
    ModelPrice {
        prefix: "o3",
        input_per_m: 2.00,
        cache_read_per_m: 0.50,
        output_per_m: 8.00,
    },
    ModelPrice {
        prefix: "o4-mini",
        input_per_m: 1.10,
        cache_read_per_m: 0.275,
        output_per_m: 4.40,
    },
    ModelPrice {
        prefix: "gpt-4-1-mini",
        input_per_m: 0.40,
        cache_read_per_m: 0.10,
        output_per_m: 1.60,
    },
    ModelPrice {
        prefix: "gpt-4-1-nano",
        input_per_m: 0.10,
        cache_read_per_m: 0.025,
        output_per_m: 0.40,
    },
    ModelPrice {
        prefix: "gpt-4-1",
        input_per_m: 2.00,
        cache_read_per_m: 0.50,
        output_per_m: 8.00,
    },
    ModelPrice {
        prefix: "gpt-4o-mini",
        input_per_m: 0.15,
        cache_read_per_m: 0.075,
        output_per_m: 0.60,
    },
    ModelPrice {
        prefix: "gpt-4o",
        input_per_m: 2.50,
        cache_read_per_m: 1.25,
        output_per_m: 10.00,
    },
];

/// Normalizes an OpenAI / Codex model id for prefix lookup:
/// - trim & lowercase
/// - strip leading `openai/` or `azure/`
/// - replace `.` with `-`
/// - strip trailing `-YYYYMMDD` or `-YYYY-MM-DD` snapshot date suffix
pub fn normalize_model_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let without_provider = trimmed
        .strip_prefix("openai/")
        .or_else(|| trimmed.strip_prefix("azure/"))
        .unwrap_or(&trimmed);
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
    new_input_tokens: i64,
    cache_read_tokens: i64,
    output_tokens: i64,
) -> PricedCost {
    let new_input = new_input_tokens.max(0);
    let cache_read = cache_read_tokens.max(0);
    let output = output_tokens.max(0);

    let Some(price) = lookup_price(model) else {
        return PricedCost {
            cost_usd: 0.0,
            priced: false,
        };
    };

    let cost_usd = (new_input as f64 * price.input_per_m
        + cache_read as f64 * price.cache_read_per_m
        + output as f64 * price.output_per_m)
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
            normalize_model_id("openai/gpt-5.3-codex-2026-09-01"),
            "gpt-5-3-codex"
        );
        assert_eq!(normalize_model_id("azure/gpt-5.4-20260901"), "gpt-5-4");
    }

    #[test]
    fn longest_prefix_wins_for_gpt_5_1_family() {
        let mini = lookup_price("gpt-5.1-codex-mini").expect("mini");
        assert_eq!(mini.prefix, "gpt-5-1-codex-mini");
        assert!((mini.input_per_m - 0.25).abs() < 1e-9);

        let codex = lookup_price("gpt-5.1-codex").expect("codex");
        assert_eq!(codex.prefix, "gpt-5-1-codex");
        assert!((codex.input_per_m - 1.25).abs() < 1e-9);

        let base51 = lookup_price("gpt-5.1").expect("5.1");
        assert_eq!(base51.prefix, "gpt-5-1");

        let base5 = lookup_price("gpt-5").expect("5");
        assert_eq!(base5.prefix, "gpt-5");
    }

    #[test]
    fn computes_disjoint_input_cached_and_reasoning_inclusive_output_cost() {
        // gpt-5.3-codex: in=1.75, cached=0.175, out=14.00
        let res = compute_turn_cost("gpt-5.3-codex", 1_000_000, 2_000_000, 500_000);
        assert!(res.priced);
        // 1.75 + 2 * 0.175 (0.35) + 0.5 * 14.0 (7.0) = 9.10
        assert!((res.cost_usd - 9.10).abs() < 1e-6);
    }

    #[test]
    fn unknown_model_is_unpriced_and_zero_cost() {
        let res = compute_turn_cost("custom-local-router-v1", 10_000, 5_000, 1_000);
        assert!(!res.priced);
        assert_eq!(res.cost_usd, 0.0);
    }
}
