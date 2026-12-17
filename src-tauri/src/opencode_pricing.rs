/// Static API-equivalent pricing for OpenCode models (USD per million tokens).
///
/// OpenCode records a native `cost` per turn for most models; this table is
/// the fallback used ONLY when the store reported no cost and the model is not
/// a free tier. Rates are API-equivalent estimates used to express the "value"
/// of local usage; they are never billed. Unknown models are never guessed:
/// they return `priced = false, cost_usd = 0.0`.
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
        prefix: "claude-opus-4-5",
        input_per_m: 15.00,
        output_per_m: 75.00,
        cache_read_per_m: 1.50,
        cache_write_per_m: 18.75,
    },
    ModelPrice {
        prefix: "claude-opus-4-1",
        input_per_m: 15.00,
        output_per_m: 75.00,
        cache_read_per_m: 1.50,
        cache_write_per_m: 18.75,
    },
    ModelPrice {
        prefix: "claude-sonnet-4-5",
        input_per_m: 3.00,
        output_per_m: 15.00,
        cache_read_per_m: 0.30,
        cache_write_per_m: 3.75,
    },
    ModelPrice {
        prefix: "claude-sonnet-4",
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
    ModelPrice {
        prefix: "gpt-5-mini",
        input_per_m: 0.25,
        output_per_m: 2.00,
        cache_read_per_m: 0.03,
        cache_write_per_m: 0.25,
    },
    ModelPrice {
        prefix: "gpt-5",
        input_per_m: 1.25,
        output_per_m: 10.00,
        cache_read_per_m: 0.13,
        cache_write_per_m: 1.25,
    },
    ModelPrice {
        prefix: "gpt-4-1",
        input_per_m: 2.00,
        output_per_m: 8.00,
        cache_read_per_m: 0.50,
        cache_write_per_m: 2.00,
    },
    ModelPrice {
        prefix: "gemini-2-5-pro",
        input_per_m: 1.25,
        output_per_m: 10.00,
        cache_read_per_m: 0.13,
        cache_write_per_m: 1.25,
    },
    ModelPrice {
        prefix: "gemini-2-5-flash",
        input_per_m: 0.30,
        output_per_m: 2.50,
        cache_read_per_m: 0.03,
        cache_write_per_m: 0.30,
    },
    ModelPrice {
        prefix: "grok-4",
        input_per_m: 3.00,
        output_per_m: 15.00,
        cache_read_per_m: 0.75,
        cache_write_per_m: 3.00,
    },
    ModelPrice {
        prefix: "deepseek-chat",
        input_per_m: 0.27,
        output_per_m: 1.10,
        cache_read_per_m: 0.07,
        cache_write_per_m: 0.27,
    },
];

pub fn normalize_model_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let without_vendor = trimmed
        .split_once('/')
        .map(|(_, rest)| rest)
        .unwrap_or(&trimmed);
    without_vendor.replace('.', "-").to_string()
}

/// OpenCode free-tier model ids end in `-free` (e.g. `grok-code-free`). They
/// are never priced: a missing native cost stays "unpriced" instead of
/// inventing $0 value.
pub fn is_free_model(model: &str) -> bool {
    let normalized = normalize_model_id(model);
    normalized == "free" || normalized.ends_with("-free")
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
    fn normalizes_vendor_prefixes_and_dots() {
        assert_eq!(
            normalize_model_id("anthropic/claude-sonnet-4.5"),
            "claude-sonnet-4-5"
        );
        assert_eq!(normalize_model_id("openai/gpt-5"), "gpt-5");
    }

    #[test]
    fn longest_prefix_wins() {
        let price = lookup_price("claude-opus-4-5").expect("opus");
        assert_eq!(price.prefix, "claude-opus-4-5");
        let gpt = lookup_price("gpt-5-mini").expect("mini");
        assert_eq!(gpt.prefix, "gpt-5-mini");
    }

    #[test]
    fn unknown_and_free_models_are_unpriced() {
        assert!(!compute_turn_cost("mystery-model", 1000, 1000, 0, 0).priced);
        assert!(is_free_model("xai/grok-code-free"));
        assert!(is_free_model("glm-4-free"));
        assert!(!is_free_model("glm-4"));
    }

    #[test]
    fn computes_expected_cost() {
        // claude-sonnet-4-5: in 3.00/M, out 15.00/M, read 0.30/M
        let res = compute_turn_cost(
            "anthropic/claude-sonnet-4-5",
            1_000_000,
            100_000,
            500_000,
            0,
        );
        assert!(res.priced);
        assert!((res.cost_usd - 4.65).abs() < 1e-9);
    }
}
