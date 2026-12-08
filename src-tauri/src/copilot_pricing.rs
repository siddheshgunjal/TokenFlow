/// Fallback per-token pricing for GitHub Copilot-hosted models (USD per
/// million tokens).
///
/// GitHub does not publish per-token prices for Copilot. These entries are
/// approximate list prices of the underlying vendor APIs and are used *only*
/// when a local transcript omits `copilotUsage.totalNanoAiu` (VS Code
/// `chatSessions` logs never carry it). CLI turns carrying `totalNanoAiu` are
/// priced exactly (`nano_aiu / 1e11`) and never consult this table. Unknown
/// models are never guessed: they return `priced = false, cost_usd = 0.0`.
///
/// `cache_write` tokens are billed at the input rate (no separate write
/// premium is modeled); `cache_read` uses the vendor's cached-input discount.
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
        prefix: "o4-mini",
        input_per_m: 1.10,
        cache_read_per_m: 0.275,
        output_per_m: 4.40,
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
    ModelPrice {
        prefix: "claude-opus-4-1",
        input_per_m: 15.00,
        cache_read_per_m: 1.50,
        output_per_m: 75.00,
    },
    ModelPrice {
        prefix: "claude-opus-4",
        input_per_m: 15.00,
        cache_read_per_m: 1.50,
        output_per_m: 75.00,
    },
    ModelPrice {
        prefix: "claude-sonnet-4-5",
        input_per_m: 3.00,
        cache_read_per_m: 0.30,
        output_per_m: 15.00,
    },
    ModelPrice {
        prefix: "claude-sonnet-4",
        input_per_m: 3.00,
        cache_read_per_m: 0.30,
        output_per_m: 15.00,
    },
    ModelPrice {
        prefix: "claude-3-7-sonnet",
        input_per_m: 3.00,
        cache_read_per_m: 0.30,
        output_per_m: 15.00,
    },
    ModelPrice {
        prefix: "claude-3-5-sonnet",
        input_per_m: 3.00,
        cache_read_per_m: 0.30,
        output_per_m: 15.00,
    },
    ModelPrice {
        prefix: "claude-3-5-haiku",
        input_per_m: 0.80,
        cache_read_per_m: 0.08,
        output_per_m: 4.00,
    },
    ModelPrice {
        prefix: "gemini-2-5-pro",
        input_per_m: 1.25,
        cache_read_per_m: 0.31,
        output_per_m: 10.00,
    },
    ModelPrice {
        prefix: "gemini-2-5-flash",
        input_per_m: 0.30,
        cache_read_per_m: 0.075,
        output_per_m: 2.50,
    },
    ModelPrice {
        prefix: "gemini-2-0-flash",
        input_per_m: 0.10,
        cache_read_per_m: 0.025,
        output_per_m: 0.40,
    },
];

/// Normalizes a Copilot-reported model id for prefix lookup:
/// - trim & lowercase
/// - strip leading `copilot/`, `openai/`, `azure/`, `anthropic/`, `google/`
/// - drop any `@version` suffix (`claude-sonnet-4@20250514` -> `claude-sonnet-4`)
/// - replace `.` with `-`
/// - strip trailing `-YYYYMMDD` or `-YYYY-MM-DD` snapshot date suffix
pub fn normalize_model_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let without_provider = ["copilot/", "openai/", "azure/", "anthropic/", "google/"]
        .iter()
        .fold(trimmed.as_str(), |acc, prefix| {
            acc.strip_prefix(prefix).unwrap_or(acc)
        });
    let without_version = without_provider.split('@').next().unwrap_or("");
    let dashed = without_version.replace('.', "-");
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

/// Computes an approximate API-equivalent cost. `new_input` must already be
/// disjoint from `cache_read`/`cache_write` (callers subtract them).
pub fn compute_turn_cost(
    model: &str,
    new_input_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    output_tokens: i64,
) -> PricedCost {
    let new_input = new_input_tokens.max(0);
    let cache_read = cache_read_tokens.max(0);
    let cache_write = cache_write_tokens.max(0);
    let output = output_tokens.max(0);

    let Some(price) = lookup_price(model) else {
        return PricedCost {
            cost_usd: 0.0,
            priced: false,
        };
    };

    let cost_usd = (new_input as f64 * price.input_per_m
        + cache_read as f64 * price.cache_read_per_m
        + cache_write as f64 * price.input_per_m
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
    fn normalizes_provider_prefixes_versions_and_dates() {
        assert_eq!(normalize_model_id("copilot/gpt-4o"), "gpt-4o");
        assert_eq!(
            normalize_model_id("Claude-Sonnet-4@20250514"),
            "claude-sonnet-4"
        );
        assert_eq!(normalize_model_id("gpt-4.1"), "gpt-4-1");
        assert_eq!(
            normalize_model_id("anthropic/claude-opus-4.1"),
            "claude-opus-4-1"
        );
        assert_eq!(
            normalize_model_id("openai/gpt-5.3-codex-2026-09-01"),
            "gpt-5-3-codex"
        );
        assert_eq!(
            normalize_model_id("google/gemini-2.5-pro"),
            "gemini-2-5-pro"
        );
    }

    #[test]
    fn longest_prefix_wins() {
        let sonnet45 = lookup_price("claude-sonnet-4-5").expect("sonnet 4.5");
        assert_eq!(sonnet45.prefix, "claude-sonnet-4-5");

        let sonnet4 = lookup_price("claude-sonnet-4").expect("sonnet 4");
        assert_eq!(sonnet4.prefix, "claude-sonnet-4");

        let mini = lookup_price("gpt-4.1-mini").expect("4.1 mini");
        assert_eq!(mini.prefix, "gpt-4-1-mini");
    }

    #[test]
    fn computes_disjoint_input_cache_and_output_cost() {
        // gpt-4o: in=2.50, cached=1.25, out=10.00
        let res = compute_turn_cost("copilot/gpt-4o", 1_000_000, 500_000, 0, 500_000);
        assert!(res.priced);
        // 2.50 + 0.5 * 1.25 (0.625) + 0.5 * 10.0 (5.0) = 8.125
        assert!((res.cost_usd - 8.125).abs() < 1e-9);

        // cache_write bills at the input rate: 1M writes on gpt-4o = 2.50
        let writes = compute_turn_cost("gpt-4o", 0, 0, 1_000_000, 0);
        assert!((writes.cost_usd - 2.50).abs() < 1e-9);
    }

    #[test]
    fn unknown_model_is_unpriced_and_zero_cost() {
        let res = compute_turn_cost("some-internal-router-v9", 10_000, 5_000, 1_000, 1_000);
        assert!(!res.priced);
        assert_eq!(res.cost_usd, 0.0);
    }
}
