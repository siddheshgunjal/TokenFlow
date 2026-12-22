/// Static API-equivalent pricing for Mistral models (USD per million tokens).
///
/// Rates are best-effort static estimates checked against Mistral's published
/// platform pricing (as of the 2026-12-21 planning run). Mistral does not
/// publish a separate cached-input discount for these models, so cached input
/// tokens are conservatively priced at the full input rate. Unknown models are
/// never guessed: they return `priced = false, cost_usd = 0.0`.
pub const PRICING_VERSION: i64 = 1;

#[derive(Debug, Clone, Copy)]
pub struct ModelPrice {
    pub prefix: &'static str,
    pub input_per_m: f64,
    pub cached_input_per_m: f64,
    pub output_per_m: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PricedCost {
    pub cost_usd: f64,
    pub priced: bool,
}

const PRICE_TABLE: &[ModelPrice] = &[
    ModelPrice {
        prefix: "mistral-large",
        input_per_m: 3.00,
        cached_input_per_m: 3.00,
        output_per_m: 3.00,
    },
    ModelPrice {
        prefix: "mistral-medium",
        input_per_m: 0.40,
        cached_input_per_m: 0.40,
        output_per_m: 2.00,
    },
    ModelPrice {
        prefix: "mistral-small",
        input_per_m: 0.10,
        cached_input_per_m: 0.10,
        output_per_m: 0.30,
    },
    ModelPrice {
        prefix: "codestral",
        input_per_m: 0.30,
        cached_input_per_m: 0.30,
        output_per_m: 0.90,
    },
    ModelPrice {
        prefix: "devstral-small",
        input_per_m: 0.10,
        cached_input_per_m: 0.10,
        output_per_m: 0.30,
    },
    ModelPrice {
        prefix: "devstral-medium",
        input_per_m: 0.40,
        cached_input_per_m: 0.40,
        output_per_m: 2.00,
    },
    ModelPrice {
        prefix: "devstral-2",
        input_per_m: 0.40,
        cached_input_per_m: 0.40,
        output_per_m: 2.00,
    },
    ModelPrice {
        prefix: "ministral-8b",
        input_per_m: 0.10,
        cached_input_per_m: 0.10,
        output_per_m: 0.10,
    },
    ModelPrice {
        prefix: "ministral-3b",
        input_per_m: 0.04,
        cached_input_per_m: 0.04,
        output_per_m: 0.04,
    },
    ModelPrice {
        prefix: "magistral-medium",
        input_per_m: 1.50,
        cached_input_per_m: 1.50,
        output_per_m: 4.50,
    },
    ModelPrice {
        prefix: "magistral-small",
        input_per_m: 0.40,
        cached_input_per_m: 0.40,
        output_per_m: 2.00,
    },
    ModelPrice {
        prefix: "pixtral-large",
        input_per_m: 2.00,
        cached_input_per_m: 2.00,
        output_per_m: 6.00,
    },
    ModelPrice {
        prefix: "pixtral-12b",
        input_per_m: 0.15,
        cached_input_per_m: 0.15,
        output_per_m: 0.15,
    },
];

/// Normalizes a Mistral model id for prefix lookup:
/// - trim & lowercase
/// - strip a trailing `-latest` alias
/// - strip trailing `-YYYYMMDD`, `-YYYY-MM-DD`, or `-<4+ digit release>` suffixes
///   (e.g. `-2505`, `-2411`)
pub fn normalize_model_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let without_alias = trimmed.strip_suffix("-latest").unwrap_or(&trimmed);
    strip_release_suffix(without_alias).to_string()
}

fn strip_release_suffix(s: &str) -> &str {
    // `-YYYY-MM-DD` (11 chars)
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
            return strip_release_suffix(&s[..s.len() - 11]);
        }
    }
    // `-YYYYMMDD` (9 chars) or `-NNNN` release tag (e.g. `-2505`)
    if s.len() > 5 {
        let tail = &s[s.len() - 5..];
        if tail.starts_with('-') && tail[1..].bytes().all(|b| b.is_ascii_digit()) {
            return strip_release_suffix(&s[..s.len() - 5]);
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

/// Computes estimated USD cost for one Vibe session row. `input_tokens` is
/// the disjoint uncached input; `cache_read_tokens` is the cached prefix.
pub fn compute_session_cost(
    model: &str,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
) -> PricedCost {
    let input = input_tokens.max(0);
    let output = output_tokens.max(0);
    let cache_read = cache_read_tokens.max(0);

    let Some(price) = lookup_price(model) else {
        return PricedCost {
            cost_usd: 0.0,
            priced: false,
        };
    };

    let cost_usd = (input as f64 * price.input_per_m
        + cache_read as f64 * price.cached_input_per_m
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
    fn normalizes_latest_alias_and_release_suffixes() {
        assert_eq!(normalize_model_id("mistral-large-latest"), "mistral-large");
        assert_eq!(normalize_model_id("codestral-2507"), "codestral");
        assert_eq!(normalize_model_id("devstral-small-2505"), "devstral-small");
        assert_eq!(
            normalize_model_id("Mistral-Small-2025-06-01"),
            "mistral-small"
        );
    }

    #[test]
    fn longest_prefix_wins() {
        let p = lookup_price("devstral-small-2505").expect("devstral-small");
        assert_eq!(p.prefix, "devstral-small");

        let m = lookup_price("magistral-medium-2505").expect("magistral-medium");
        assert_eq!(m.prefix, "magistral-medium");
    }

    #[test]
    fn computes_expected_session_cost() {
        // mistral-small: in=0.10, out=0.30 per M. 1M uncached in + 100k out.
        let res = compute_session_cost("mistral-small-latest", 1_000_000, 100_000, 0);
        assert!(res.priced);
        assert!((res.cost_usd - (0.10 + 0.03)).abs() < 1e-9);

        // Cached tokens priced at the full input rate (no published discount).
        let cached = compute_session_cost("mistral-small-latest", 500_000, 0, 500_000);
        assert!((cached.cost_usd - 0.10).abs() < 1e-9);
    }

    #[test]
    fn unknown_model_is_unpriced_and_zero_cost() {
        let res = compute_session_cost("mistral-mythos-9", 10_000, 1_000, 0);
        assert!(!res.priced);
        assert_eq!(res.cost_usd, 0.0);
    }
}
