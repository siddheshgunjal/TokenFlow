use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::Deserialize;

use crate::{error::AppError, models::OpenRouterSnapshot, state::AppState};

#[derive(Debug, thiserror::Error)]
pub enum OpenRouterError {
    #[error("No OpenRouter API key is configured")]
    MissingKey,

    #[error("OpenRouter request failed: {0}")]
    Request(#[from] reqwest::Error),

    #[error("OpenRouter returned HTTP {status}: {body}")]
    Http { status: u16, body: String },

    #[error("OpenRouter rejected the API key (HTTP 401/403)")]
    Unauthorized,

    #[error("OpenRouter rate-limited the request (HTTP 429)")]
    RateLimited,

    #[error("OpenRouter returned no balance information")]
    Empty,

    #[error(transparent)]
    Database(#[from] AppError),
}

/// Starts the periodic balance poller. The first refresh happens shortly after
/// launch so the dashboard has data without waiting a full polling interval.
///
/// Balance pruning for `openrouter_balances` lives in the shared
/// `Db::run_maintenance`, which the DeepSeek worker already drives once per
/// cycle, so this worker does not run maintenance itself.
pub fn spawn_worker(state: AppState) {
    tauri::async_runtime::spawn(async move {
        let mut settings_rx = state.subscribe_settings();
        tokio::time::sleep(Duration::from_secs(3)).await;

        loop {
            match refresh_guarded(&state).await {
                Ok(Some(_)) => {
                    tracing::debug!("OpenRouter balance refreshed");
                }
                Ok(None) => {}
                Err(err) => {
                    tracing::warn!(%err, "OpenRouter balance refresh failed");
                }
            }

            let mut interval = state
                .settings()
                .openrouter_poll_interval_secs
                .clamp(60, 86_400);

            // Wake on settings saves so a changed poll interval applies now
            // instead of after the previous sleep expires. The save path
            // already refreshes balances, so this only reschedules.
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(interval)) => break,
                    changed = settings_rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        interval = state
                            .settings()
                            .openrouter_poll_interval_secs
                            .clamp(60, 86_400);
                    }
                }
            }
        }
    });
}

/// Acquires the refresh coordinator, performs a balance refresh when
/// OpenRouter is enabled and a key is configured, and records the attempt
/// time. The periodic worker uses this so a concurrent manual refresh cannot
/// interleave a second network call, and the recorded time lets
/// `refresh_core` skip a duplicate fetch within its 2s window.
pub async fn refresh_guarded(
    state: &AppState,
) -> Result<Option<OpenRouterSnapshot>, OpenRouterError> {
    let _guard = state.refresh.lock.lock().await;
    let settings = state.settings();
    if !settings.openrouter_enabled || !state.has_openrouter_key() {
        return Ok(None);
    }

    let result = refresh(state).await;
    state
        .refresh
        .openrouter_last_refresh_at
        .store(chrono::Utc::now().timestamp(), Ordering::SeqCst);

    result.map(Some)
}

/// The manual-refresh step used by the `refresh_core` command.
///
/// Acquires the refresh coordinator and performs an OpenRouter refresh only
/// when OpenRouter is enabled, a key exists, and the last refresh landed more
/// than 2 seconds ago. Returns a non-fatal error string when the refresh
/// fails; the snapshot is still valid either way.
pub async fn refresh_core_step(state: &AppState) -> Option<String> {
    let _guard = state.refresh.lock.lock().await;
    let settings = state.settings();

    if !settings.openrouter_enabled || !state.has_openrouter_key() {
        return None;
    }

    let now = chrono::Utc::now().timestamp();
    let last = state
        .refresh
        .openrouter_last_refresh_at
        .load(Ordering::SeqCst);
    if now - last < 2 {
        // A refresh just landed (worker or a racing manual refresh); skip the
        // duplicate network call and let the snapshot rebuild pick up state.
        return None;
    }

    let result = refresh(state).await;
    state
        .refresh
        .openrouter_last_refresh_at
        .store(chrono::Utc::now().timestamp(), Ordering::SeqCst);

    match result {
        Ok(_) => None,
        Err(err) => Some(err.to_string()),
    }
}

/// Fetches `/key` and `/credits` concurrently and persists the combined
/// snapshot. Either endpoint answering is enough for the poll to succeed;
/// only when both fail is the failure recorded and returned. Callers mark
/// the snapshot dirty so the new balance is picked up by the next
/// `core-snapshot`.
pub async fn refresh(state: &AppState) -> Result<OpenRouterSnapshot, OpenRouterError> {
    let api_key = state
        .openrouter_secret()
        .ok_or(OpenRouterError::MissingKey)?;
    let settings = state.settings();
    let base = settings.openrouter_base_url.trim_end_matches('/');
    let key_url = format!("{base}/key");
    let credits_url = format!("{base}/credits");

    let (key_result, credits_result) = tokio::join!(
        fetch::<KeyResponse>(&state.openrouter_http, &key_url, api_key.expose()),
        fetch::<CreditsResponse>(&state.openrouter_http, &credits_url, api_key.expose()),
    );

    let now = chrono::Utc::now().timestamp();

    // Borrow the payloads without moving the results so both endpoints'
    // failures remain available for classification when both are missing.
    let key_data = key_result
        .as_ref()
        .ok()
        .and_then(|payload| payload.data.as_ref());
    let credits_data = credits_result
        .as_ref()
        .ok()
        .and_then(|payload| payload.data.as_ref());

    if key_data.is_none() && credits_data.is_none() {
        // Both endpoints answered 2xx but produced no usable payload: there
        // is nothing to record. Otherwise classify the pair's failures.
        let err = if key_result.is_ok() && credits_result.is_ok() {
            OpenRouterError::Empty
        } else {
            classify_pair(key_result.err(), credits_result.err())
        };
        let _ = state.db.record_openrouter_error(&err.to_string(), now);
        return Err(err);
    }

    let snapshot = build_snapshot(key_data, credits_data, now);
    state.db.insert_openrouter_balance(&snapshot)?;
    state.db.record_openrouter_success(now)?;

    // The snapshot service coalesces this with other dirty signals into a
    // single rebuild; the new balances are picked up on the next `core-snapshot`.
    state.snapshots.mark_dirty();

    Ok(snapshot)
}

/// One OpenRouter endpoint call outcome. Kept separate from
/// [`OpenRouterError`] so the partial-success classifier can inspect both
/// endpoints' failures before deciding which error to surface.
#[derive(Debug)]
enum FetchError {
    Http { status: u16, body: String },
    Network(reqwest::Error),
}

/// Issues one authenticated GET against OpenRouter and deserializes the
/// `{"data": ...}` envelope. Non-2xx responses and unreadable bodies become
/// [`FetchError::Http`] so auth/rate-limit classification stays uniform.
async fn fetch<T: for<'de> Deserialize<'de>>(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
) -> Result<T, FetchError> {
    let response = client
        .get(url)
        .bearer_auth(api_key)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(
            "HTTP-Referer",
            "https://github.com/siddheshgunjal/TokenFlow",
        )
        .header("X-OpenRouter-Title", "TokenFlow")
        .send()
        .await
        .map_err(FetchError::Network)?;

    let status = response.status();
    if !status.is_success() {
        let body = truncate(&response.text().await.unwrap_or_default(), 500);
        return Err(FetchError::Http {
            status: status.as_u16(),
            body,
        });
    }

    response.json::<T>().await.map_err(|err| FetchError::Http {
        status: 0,
        body: format!("could not parse the OpenRouter response: {err}"),
    })
}

/// Builds the error for a poll where both endpoints failed. Both auth
/// failures mean the key itself was rejected; any 429 means rate limiting;
/// otherwise the `/key` error is preferred because `/key` works with every
/// key type and is therefore the more actionable failure.
fn classify_pair(key: Option<FetchError>, credits: Option<FetchError>) -> OpenRouterError {
    let status_of = |err: Option<&FetchError>| match err {
        Some(FetchError::Http { status, .. }) => Some(*status),
        _ => None,
    };
    let statuses = [status_of(key.as_ref()), status_of(credits.as_ref())];

    let rejected = statuses
        .iter()
        .all(|status| matches!(status, Some(401) | Some(403)));
    if rejected {
        return OpenRouterError::Unauthorized;
    }
    if statuses.iter().any(|status| *status == Some(429)) {
        return OpenRouterError::RateLimited;
    }

    // Prefer the /key error: /key works with every key type, so its error is
    // the more actionable failure.
    match key.or(credits) {
        Some(FetchError::Http { status, body }) => OpenRouterError::Http { status, body },
        Some(FetchError::Network(err)) => OpenRouterError::Request(err),
        None => OpenRouterError::Http {
            status: 0,
            body: "OpenRouter returned no data".to_string(),
        },
    }
}

/// `GET /key` envelope. Every field is optional: Standard API keys miss the
/// BYOK and management counters, and a fresh account may have no limit.
#[derive(Debug, Deserialize)]
struct KeyResponse {
    data: Option<KeyData>,
}

#[derive(Debug, Deserialize)]
struct KeyData {
    #[serde(default)]
    usage: Option<f64>,
    #[serde(default)]
    usage_daily: Option<f64>,
    #[serde(default)]
    usage_weekly: Option<f64>,
    #[serde(default)]
    usage_monthly: Option<f64>,
    #[serde(default)]
    byok_usage: Option<f64>,
    #[serde(default)]
    byok_usage_daily: Option<f64>,
    #[serde(default)]
    byok_usage_weekly: Option<f64>,
    #[serde(default)]
    byok_usage_monthly: Option<f64>,
    #[serde(default)]
    limit: Option<f64>,
    #[serde(default)]
    limit_remaining: Option<f64>,
    #[serde(default)]
    limit_reset: Option<String>,
    #[serde(default)]
    include_byok_in_limit: Option<bool>,
    #[serde(default)]
    is_management_key: Option<bool>,
    #[serde(default)]
    is_free_tier: Option<bool>,
}

/// `GET /credits` envelope. Management keys (and keys with the credits
/// scope) get the account totals; Standard API keys get HTTP 403 instead.
#[derive(Debug, Deserialize)]
struct CreditsResponse {
    data: Option<CreditsData>,
}

#[derive(Debug, Deserialize)]
struct CreditsData {
    #[serde(default)]
    total_credits: Option<f64>,
    #[serde(default)]
    total_usage: Option<f64>,
}

/// Pure snapshot builder: folds the two endpoint payloads into one
/// [`OpenRouterSnapshot`]. `key` / `credits` are `None` when the respective
/// endpoint failed. All parsing edge cases are unit-tested here without
/// network.
fn build_snapshot(
    key: Option<&KeyData>,
    credits: Option<&CreditsData>,
    now: i64,
) -> OpenRouterSnapshot {
    // Credits access is granted whenever /credits answered, even if the
    // payload totals are unusable; the derived credit amounts below stay
    // `None` in that case.
    let has_credits_access = credits.is_some();
    let credits = credits.filter(|credits| {
        credits.total_credits.is_some_and(|value| value >= 0.0)
            && credits.total_usage.is_some_and(|value| value >= 0.0)
    });
    let (total_credits_usd, total_usage_usd, remaining_credits_usd) = match credits {
        Some(credits) => {
            // total_credits == 0.0 is a valid $0.00 balance (fully used),
            // not missing data.
            let total = credits.total_credits.unwrap_or(0.0);
            let usage = credits.total_usage.unwrap_or(0.0);
            (Some(total), Some(usage), Some((total - usage).max(0.0)))
        }
        None => (None, None, None),
    };

    let is_management = key.and_then(|key| key.is_management_key) == Some(true);
    let key_type = if is_management {
        "management"
    } else {
        "standard"
    };
    let plan_label = match key {
        Some(key) if key.is_management_key == Some(true) => Some("Management".to_string()),
        Some(key) if key.is_free_tier == Some(true) => Some("Free".to_string()),
        Some(key) if key.is_free_tier == Some(false) => Some("Pay-as-you-go".to_string()),
        _ => None,
    };

    let limit = key.and_then(|key| key.limit).filter(|value| *value > 0.0);
    let key_limit_reset = key.and_then(|key| normalize_reset(key.limit_reset.as_deref()));
    let include_byok_in_limit = key.and_then(|key| key.include_byok_in_limit);

    let (key_limit_used_usd, key_limit_remaining_usd) = match (limit, key) {
        (Some(limit), Some(key)) => {
            // limit_remaining is authoritative whenever it is present.
            if let Some(remaining) = key.limit_remaining.filter(|value| *value >= 0.0) {
                (Some((limit - remaining).max(0.0)), Some(remaining.max(0.0)))
            } else {
                // Fallback: derive usage from the period matching the reset
                // window. When BYOK counts toward the limit, both counters
                // are required — a missing one must not fabricate a zero
                // meter.
                let used = period_usage(key, key_limit_reset.as_deref())
                    .zip(if include_byok_in_limit == Some(true) {
                        byok_period_usage(key, key_limit_reset.as_deref())
                    } else {
                        Some(0.0)
                    })
                    .map(|(usage, byok)| usage.max(0.0) + byok.max(0.0));
                let remaining = used.map(|used| (limit - used).max(0.0));
                (used, remaining)
            }
        }
        _ => (None, None),
    };

    let (
        usage_daily_usd,
        usage_weekly_usd,
        usage_monthly_usd,
        usage_all_time_usd,
        byok_usage_daily_usd,
        byok_usage_weekly_usd,
        byok_usage_monthly_usd,
        byok_usage_all_time_usd,
    ) = match key {
        Some(key) => (
            key.usage_daily,
            key.usage_weekly,
            key.usage_monthly,
            key.usage,
            key.byok_usage_daily,
            key.byok_usage_weekly,
            key.byok_usage_monthly,
            key.byok_usage,
        ),
        None => (None, None, None, None, None, None, None, None),
    };

    OpenRouterSnapshot {
        is_available: true,
        currency: "USD".to_string(),
        key_type: key_type.to_string(),
        plan_label,
        has_credits_access,
        remaining_credits_usd,
        total_credits_usd,
        total_usage_usd,
        key_limit_usd: limit,
        key_limit_used_usd,
        key_limit_remaining_usd,
        key_limit_reset,
        include_byok_in_limit,
        usage_daily_usd,
        usage_weekly_usd,
        usage_monthly_usd,
        usage_all_time_usd,
        byok_usage_daily_usd,
        byok_usage_weekly_usd,
        byok_usage_monthly_usd,
        byok_usage_all_time_usd,
        sampled_at: now,
    }
}

/// The usage counter matching the key's reset window; `None` reset means the
/// lifetime (all-time) cap.
fn period_usage(key: &KeyData, reset: Option<&str>) -> Option<f64> {
    match reset {
        Some("daily") => key.usage_daily,
        Some("weekly") => key.usage_weekly,
        Some("monthly") => key.usage_monthly,
        _ => key.usage,
    }
}

/// The BYOK usage counter matching the key's reset window.
fn byok_period_usage(key: &KeyData, reset: Option<&str>) -> Option<f64> {
    match reset {
        Some("daily") => key.byok_usage_daily,
        Some("weekly") => key.byok_usage_weekly,
        Some("monthly") => key.byok_usage_monthly,
        _ => key.byok_usage,
    }
}

/// Lowercases the reset window and keeps only the known values; anything
/// else (`"never"`, unknown strings) means a lifetime cap.
fn normalize_reset(value: Option<&str>) -> Option<String> {
    let normalized = value?.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "daily" | "weekly" | "monthly" => Some(normalized),
        _ => None,
    }
}

/// Keeps error text bounded and prevents multi-byte characters from being cut.
fn truncate(value: &str, max_chars: usize) -> String {
    let mut out: String = value.chars().take(max_chars).collect();
    if value.chars().count() > max_chars {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_data(json: &str) -> KeyData {
        serde_json::from_str(json).expect("key data parses")
    }

    fn credits_data(json: &str) -> CreditsData {
        serde_json::from_str(json).expect("credits data parses")
    }

    #[test]
    fn management_key_with_both_endpoints_succeeds() {
        let key = key_data(
            r#"{
                "usage": 42.5, "usage_daily": 1.25, "usage_monthly": 9.75,
                "byok_usage": 3.0, "byok_usage_monthly": 1.5,
                "limit": 30.0, "limit_remaining": 20.25, "limit_reset": "monthly",
                "include_byok_in_limit": true,
                "is_management_key": true, "is_free_tier": false
            }"#,
        );
        let credits = credits_data(r#"{"total_credits": 100.0, "total_usage": 40.0}"#);

        let snapshot = build_snapshot(Some(&key), Some(&credits), 1_700_000_000);

        assert!(snapshot.is_available);
        assert_eq!(snapshot.currency, "USD");
        assert_eq!(snapshot.key_type, "management");
        assert_eq!(snapshot.plan_label.as_deref(), Some("Management"));
        assert!(snapshot.has_credits_access);
        assert_eq!(snapshot.remaining_credits_usd, Some(60.0));
        assert_eq!(snapshot.total_credits_usd, Some(100.0));
        assert_eq!(snapshot.total_usage_usd, Some(40.0));
        assert_eq!(snapshot.key_limit_usd, Some(30.0));
        // limit_remaining is authoritative: used = 30 - 20.25.
        assert_eq!(snapshot.key_limit_used_usd, Some(9.75));
        assert_eq!(snapshot.key_limit_remaining_usd, Some(20.25));
        assert_eq!(snapshot.key_limit_reset.as_deref(), Some("monthly"));
        assert_eq!(snapshot.include_byok_in_limit, Some(true));
        assert_eq!(snapshot.usage_all_time_usd, Some(42.5));
        assert_eq!(snapshot.usage_daily_usd, Some(1.25));
        assert_eq!(snapshot.usage_monthly_usd, Some(9.75));
        assert_eq!(snapshot.byok_usage_all_time_usd, Some(3.0));
        assert_eq!(snapshot.sampled_at, 1_700_000_000);
    }

    #[test]
    fn standard_key_without_credits_access_keeps_key_fields() {
        let key = key_data(
            r#"{
                "usage": 5.0, "usage_monthly": 5.0,
                "limit": 10.0, "limit_remaining": 4.0, "limit_reset": "weekly",
                "is_management_key": false, "is_free_tier": false
            }"#,
        );

        let snapshot = build_snapshot(Some(&key), None, 100);

        assert_eq!(snapshot.key_type, "standard");
        assert_eq!(snapshot.plan_label.as_deref(), Some("Pay-as-you-go"));
        assert!(!snapshot.has_credits_access);
        assert_eq!(snapshot.remaining_credits_usd, None);
        assert_eq!(snapshot.key_limit_usd, Some(10.0));
        assert_eq!(snapshot.key_limit_used_usd, Some(6.0));
        assert_eq!(snapshot.key_limit_remaining_usd, Some(4.0));
        assert_eq!(snapshot.key_limit_reset.as_deref(), Some("weekly"));
    }

    #[test]
    fn zero_credits_is_a_valid_zero_balance() {
        let credits = credits_data(r#"{"total_credits": 0.0, "total_usage": 0.0}"#);

        let snapshot = build_snapshot(None, Some(&credits), 100);

        assert!(snapshot.has_credits_access);
        assert_eq!(snapshot.total_credits_usd, Some(0.0));
        assert_eq!(snapshot.remaining_credits_usd, Some(0.0));
        assert_eq!(snapshot.key_type, "standard");
        assert_eq!(snapshot.plan_label, None);
    }

    #[test]
    fn credits_with_negative_totals_are_rejected() {
        let credits = credits_data(r#"{"total_credits": -1.0, "total_usage": 0.0}"#);

        let snapshot = build_snapshot(None, Some(&credits), 100);

        assert!(snapshot.has_credits_access);
        assert_eq!(snapshot.remaining_credits_usd, None);
        assert_eq!(snapshot.total_credits_usd, None);
    }

    #[test]
    fn reset_windows_pick_the_matching_usage_period() {
        let cases = [
            (r#""daily""#, "usage_daily", 1.0),
            (r#""weekly""#, "usage_weekly", 2.0),
            (r#""monthly""#, "usage_monthly", 3.0),
        ];
        for (reset, field, expected) in cases {
            let key = key_data(&format!(
                r#"{{
                    "usage": 99.0, "usage_daily": 1.0, "usage_weekly": 2.0,
                    "usage_monthly": 3.0,
                    "limit": 10.0, "limit_reset": {reset}
                }}"#
            ));
            let snapshot = build_snapshot(Some(&key), None, 100);
            assert_eq!(
                snapshot.key_limit_used_usd,
                Some(expected),
                "{field} should drive the used amount"
            );
            assert_eq!(snapshot.key_limit_remaining_usd, Some(10.0 - expected));
        }

        // Lifetime cap: all-time usage drives the meter.
        let key =
            key_data(r#"{"usage": 4.0, "usage_daily": 1.0, "limit": 10.0, "limit_reset": null}"#);
        let snapshot = build_snapshot(Some(&key), None, 100);
        assert_eq!(snapshot.key_limit_reset, None);
        assert_eq!(snapshot.key_limit_used_usd, Some(4.0));
        assert_eq!(snapshot.key_limit_remaining_usd, Some(6.0));

        // "never" normalizes to a lifetime cap too.
        let key = key_data(r#"{"usage": 4.0, "limit": 10.0, "limit_reset": "Never"}"#);
        let snapshot = build_snapshot(Some(&key), None, 100);
        assert_eq!(snapshot.key_limit_reset, None);
        assert_eq!(snapshot.key_limit_used_usd, Some(4.0));
    }

    #[test]
    fn byok_included_limit_requires_both_counters() {
        // Both counters present: used = usage + byok.
        let key = key_data(
            r#"{"usage": 2.0, "byok_usage": 1.5, "limit": 10.0,
                "include_byok_in_limit": true}"#,
        );
        let snapshot = build_snapshot(Some(&key), None, 100);
        assert_eq!(snapshot.key_limit_used_usd, Some(3.5));
        assert_eq!(snapshot.key_limit_remaining_usd, Some(6.5));

        // BYOK counter missing: do not fabricate a zero meter.
        let key = key_data(r#"{"usage": 2.0, "limit": 10.0, "include_byok_in_limit": true}"#);
        let snapshot = build_snapshot(Some(&key), None, 100);
        assert_eq!(snapshot.key_limit_used_usd, None);
        assert_eq!(snapshot.key_limit_remaining_usd, None);

        // BYOK excluded: usage alone drives the meter.
        let key = key_data(
            r#"{"usage": 2.0, "byok_usage": 1.5, "limit": 10.0,
                "include_byok_in_limit": false}"#,
        );
        let snapshot = build_snapshot(Some(&key), None, 100);
        assert_eq!(snapshot.key_limit_used_usd, Some(2.0));
        assert_eq!(snapshot.key_limit_remaining_usd, Some(8.0));
    }

    #[test]
    fn zero_or_negative_limits_are_not_meters() {
        let key = key_data(r#"{"usage": 2.0, "limit": 0.0}"#);
        let snapshot = build_snapshot(Some(&key), None, 100);
        assert_eq!(snapshot.key_limit_usd, None);
        assert_eq!(snapshot.key_limit_used_usd, None);
        assert_eq!(snapshot.key_limit_remaining_usd, None);
    }

    #[test]
    fn both_endpoints_rejecting_the_key_is_unauthorized() {
        let err = classify_pair(
            Some(FetchError::Http {
                status: 401,
                body: "invalid key".to_string(),
            }),
            Some(FetchError::Http {
                status: 403,
                body: "forbidden".to_string(),
            }),
        );
        assert!(matches!(err, OpenRouterError::Unauthorized));
        assert_eq!(
            err.to_string(),
            "OpenRouter rejected the API key (HTTP 401/403)"
        );
    }

    #[test]
    fn any_rate_limit_is_reported_as_rate_limited() {
        let err = classify_pair(
            Some(FetchError::Http {
                status: 500,
                body: "boom".to_string(),
            }),
            Some(FetchError::Http {
                status: 429,
                body: "slow down".to_string(),
            }),
        );
        assert!(matches!(err, OpenRouterError::RateLimited));
    }

    #[test]
    fn mixed_failures_prefer_the_key_endpoint_error() {
        let err = classify_pair(
            Some(FetchError::Http {
                status: 500,
                body: "boom".to_string(),
            }),
            Some(FetchError::Http {
                status: 403,
                body: "forbidden".to_string(),
            }),
        );
        match err {
            OpenRouterError::Http { status, body } => {
                assert_eq!(status, 500);
                assert_eq!(body, "boom");
            }
            other => panic!("expected Http, got {other:?}"),
        }
    }

    #[test]
    fn truncate_bounds_error_text() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abcdef", 5), "abcde…");
    }
}
