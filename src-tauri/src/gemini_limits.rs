//! Gemini quota poller (zero-login first).
//!
//! Precedence:
//! 1. Local Gemini CLI credentials — `${GEMINI_CLI_HOME:-~/.gemini}/oauth_creds.json`
//!    read read-only (never copied into the TokenFlow keychain).
//! 2. TokenFlow keychain Google OAuth (`GEMINI_OAUTH_ACCOUNT`).
//!
//! Both paths call Cloud Code Assist `retrieveUserQuota` (falling back from
//! `cloudcode-pa.googleapis.com` to `daily-cloudcode-pa.googleapis.com`) to
//! populate quota buckets and the plan tier.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::Value;

use crate::{
    gemini::session_parser,
    google_oauth::{self, GoogleOAuthCredential},
    models::GeminiLimitWindowStored,
    secrets::{self, SecretStore, GEMINI_OAUTH_ACCOUNT},
    state::AppState,
};

struct QuotaPayload {
    windows: Vec<GeminiLimitWindowStored>,
    plan_label: Option<String>,
    account_email: Option<String>,
    credential_source: &'static str,
    source_detail: Option<String>,
}

type BoxQuotaFut<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<QuotaPayload, String>> + Send + 'a>>;

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("TokenFlow/GeminiLimits")
        .build()
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Lenient quota-bucket normalization (mirrors the Antigravity poller)
// ---------------------------------------------------------------------------

/// Display labels name the *used* quantity. Upstream buckets sometimes name
/// the remaining quantity instead ("Weekly Limit Remaining"); strip that
/// trailing qualifier so the stored label never implies the inverse of
/// `used_percent`. Mirrors the Antigravity poller.
fn canonical_label(raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(prefix) = lower.strip_suffix(" remaining") {
        trimmed[..prefix.len()].trim_end().to_string()
    } else {
        trimmed.to_string()
    }
}

fn first_number(value: &Value, keys: &[&str]) -> Option<f64> {
    for key in keys {
        if let Some(v) = value.get(*key) {
            if let Some(n) = v.as_f64() {
                return Some(n);
            }
        }
    }
    None
}

fn parse_reset(value: Option<&Value>) -> Option<i64> {
    let v = value?;
    if let Some(n) = v.as_i64() {
        return Some(if n > 1_000_000_000_000 { n / 1000 } else { n });
    }
    if let Some(s) = v.as_str() {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
            return Some(dt.timestamp());
        }
    }
    None
}

fn classify_kind(window_secs: i64) -> &'static str {
    if window_secs > 86_400 {
        "weekly"
    } else {
        "session"
    }
}

fn normalize_bucket(
    bucket: &Value,
    group_name: Option<&str>,
    source: &str,
    now: i64,
    sort_order: i64,
) -> Option<GeminiLimitWindowStored> {
    // Explicit used-percentage keys win. Fall back to the inverse
    // (`remaining_fraction`, as the `agy` CLI reports) so a remaining-only
    // bucket is not silently dropped.
    let used = if let Some(n) = first_number(
        bucket,
        &["usedPercent", "used_percent", "utilization", "percent"],
    ) {
        if n <= 1.0 {
            n * 100.0
        } else {
            n
        }
    } else {
        let remaining = first_number(bucket, &["remainingFraction", "remaining_fraction"])?;
        (1.0 - remaining.clamp(0.0, 1.0)) * 100.0
    };
    let used = used.clamp(0.0, 100.0);
    let window_minutes = first_number(
        bucket,
        &["windowMinutes", "window_minutes", "durationMinutes"],
    )
    .unwrap_or(300.0);
    let window_secs = (window_minutes * 60.0) as i64;

    Some(GeminiLimitWindowStored {
        window_id: format!(
            "{}:{}",
            group_name.unwrap_or("default"),
            bucket.get("id").and_then(|v| v.as_str()).unwrap_or("quota")
        ),
        window_kind: classify_kind(window_secs).to_string(),
        group_name: group_name.map(str::to_string),
        label: canonical_label(
            bucket
                .get("label")
                .or_else(|| bucket.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("Quota"),
        ),
        sort_order,
        window_secs,
        used_percent: used,
        resets_at: parse_reset(
            bucket
                .get("resetTime")
                .or_else(|| bucket.get("resetsAt"))
                .or_else(|| bucket.get("reset_time")),
        ),
        reset_description: bucket
            .get("resetDescription")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        show_meter: true,
        source: source.to_string(),
        status: "ok".to_string(),
        sampled_at: now,
    })
}

fn normalize_quota_windows(value: &Value, source: &str, now: i64) -> Vec<GeminiLimitWindowStored> {
    let groups = value
        .get("groups")
        .or_else(|| value.get("data").and_then(|d| d.get("groups")))
        .and_then(|g| g.as_array());
    let Some(groups) = groups else {
        return Vec::new();
    };

    let mut out = Vec::new();
    let mut sort = 0i64;
    for group in groups {
        let group_name = group
            .get("name")
            .or_else(|| group.get("id"))
            .and_then(|v| v.as_str());
        let buckets = group
            .get("buckets")
            .or_else(|| group.get("quotaBuckets"))
            .and_then(|b| b.as_array());
        let Some(buckets) = buckets else {
            sort += 1;
            continue;
        };
        for bucket in buckets {
            if let Some(window) = normalize_bucket(bucket, group_name, source, now, sort) {
                out.push(window);
            }
            sort += 1;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Cloud Code Assist fetch (shared by both credential sources)
// ---------------------------------------------------------------------------

async fn fetch_quota(
    cred: &GoogleOAuthCredential,
    source: &'static str,
    source_detail: Option<String>,
) -> Result<QuotaPayload, String> {
    let client = http_client();
    let cred = google_oauth::ensure_fresh(&client, cred)
        .await
        .map_err(|e| e.to_string())?;

    // Best-effort project resolution; retrieveUserQuota works without it.
    let _ = google_oauth::cloudcode_request_with_fallback(
        &client,
        &cred,
        "loadCodeAssist",
        serde_json::json!({ "metadata": { "ideType": "GEMINI_CLI" } }),
    )
    .await;

    let value = google_oauth::cloudcode_request_with_fallback(
        &client,
        &cred,
        "retrieveUserQuota",
        serde_json::json!({}),
    )
    .await
    .map_err(|e| e.to_string())?;

    let now = chrono::Utc::now().timestamp();
    let windows = normalize_quota_windows(&value, source, now);
    if windows.is_empty() {
        return Err("Cloud Code Assist returned no Gemini quota buckets".to_string());
    }
    Ok(QuotaPayload {
        windows,
        plan_label: value
            .get("planLabel")
            .or_else(|| value.get("tier"))
            .and_then(|v| v.as_str())
            .map(str::to_string),
        account_email: cred.email.clone(),
        credential_source: source,
        source_detail,
    })
}

// ---------------------------------------------------------------------------
// Source 1: local oauth_creds.json (read-only)
// ---------------------------------------------------------------------------

async fn fetch_via_local_creds(root: &std::path::Path) -> Result<QuotaPayload, String> {
    let path = root.join("oauth_creds.json");
    let raw = std::fs::read_to_string(&path)
        .map_err(|_| "no local Gemini oauth_creds.json found".to_string())?;
    let value: Value =
        serde_json::from_str(&raw).map_err(|e| format!("oauth_creds.json is unreadable: {e}"))?;

    let access = value
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "oauth_creds.json has no access_token".to_string())?;
    let cred = GoogleOAuthCredential {
        access_token: access.to_string(),
        refresh_token: value
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        expires_at_ms: value
            .get("expiry")
            .or_else(|| value.get("expires_at"))
            .and_then(|v| v.as_i64())
            .map(|n| if n > 1_000_000_000_000 { n } else { n * 1000 }),
        email: value
            .get("email")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        project_id: None,
        client_id: value
            .get("client_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        client_secret: value
            .get("client_secret")
            .and_then(|v| v.as_str())
            .map(str::to_string),
    };

    fetch_quota(&cred, "local_creds", Some("local_creds".to_string())).await
}

// ---------------------------------------------------------------------------
// Source 2: TokenFlow keychain Google OAuth
// ---------------------------------------------------------------------------

async fn fetch_via_keychain_oauth() -> Result<QuotaPayload, String> {
    let store = secrets::KeyringStore::new();
    let cred_json = store
        .get(GEMINI_OAUTH_ACCOUNT)
        .map_err(|e| format!("keychain read failed: {e}"))?
        .ok_or_else(|| "no Gemini Google sign-in in the keychain".to_string())?;
    let cred: GoogleOAuthCredential =
        google_oauth::GoogleOAuthCredential::from_json(&cred_json).map_err(|e| e.to_string())?;
    fetch_quota(&cred, "keychain_oauth", Some("oauth".to_string())).await
}

// ---------------------------------------------------------------------------
// Orchestration
// ---------------------------------------------------------------------------

pub async fn refresh_gemini_limits(state: &AppState) -> Option<String> {
    let settings = state.settings();
    let root = match session_parser::resolve_gemini_root(&settings.gemini_config_dir) {
        Some(r) => r,
        None => {
            let msg = "Gemini home could not be resolved".to_string();
            let _ = state
                .db
                .gemini_record_limits_error(&msg, chrono::Utc::now().timestamp());
            return Some(msg);
        }
    };
    let now = chrono::Utc::now().timestamp();
    let mut last_error = String::from("no Gemini quota source succeeded");

    // Zero-login local creds first, then the optional keychain sign-in.
    let attempts: [BoxQuotaFut; 2] = [
        Box::pin(fetch_via_local_creds(&root)),
        Box::pin(fetch_via_keychain_oauth()),
    ];
    for attempt in attempts {
        match attempt.await {
            Ok(payload) => {
                let db = &state.db;
                if db.gemini_replace_limit_windows(&payload.windows).is_err() {
                    last_error = "failed to persist Gemini quota windows".to_string();
                    continue;
                }
                for window in &payload.windows {
                    let _ = db.gemini_insert_limit_sample(window);
                }
                let _ = db.gemini_record_limits_success(
                    payload.plan_label.as_deref(),
                    payload.account_email.as_deref(),
                    payload.credential_source,
                    payload.source_detail.as_deref(),
                    now,
                );
                state.snapshots.mark_dirty();
                return None;
            }
            Err(msg) => {
                last_error = msg;
            }
        }
    }

    let _ = state.db.gemini_record_limits_error(&last_error, now);
    Some(last_error)
}

/// Best-effort quota refresh for the dashboard's manual Refresh button.
/// Skipped when the provider or quota polling is disabled and throttled to
/// one poll per 30 s.
pub async fn refresh_core_step(state: &AppState) -> Option<String> {
    let settings = state.settings();
    if !settings.gemini_enabled || !settings.gemini_limits_enabled {
        return None;
    }
    let now = chrono::Utc::now().timestamp();
    let last = state.refresh.gemini_last_refresh_at.load(Ordering::Relaxed);
    if now - last < 30 {
        return None;
    }
    state
        .refresh
        .gemini_last_refresh_at
        .store(now, Ordering::Relaxed);
    refresh_gemini_limits(state).await
}

pub fn spawn_worker(state: AppState) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(7)).await;
        let mut settings_rx = state.subscribe_settings();
        let mut backoff_secs: u64 = 0;
        let mut reschedule_only = false;

        loop {
            let settings = state.settings();
            let poll_interval = settings.gemini_poll_interval_secs.clamp(60, 600);
            let mut sleep_secs = poll_interval;

            if settings.gemini_enabled && settings.gemini_limits_enabled && !reschedule_only {
                let err = refresh_gemini_limits(&state).await;
                state.snapshots.mark_dirty();

                if err.is_some() {
                    backoff_secs = if backoff_secs == 0 {
                        60
                    } else {
                        (backoff_secs * 2).min(900)
                    };
                    sleep_secs = backoff_secs;
                } else {
                    backoff_secs = 0;
                }
            }
            reschedule_only = false;

            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(sleep_secs)) => {}
                changed = settings_rx.changed() => {
                    reschedule_only = changed.is_ok();
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_groups_and_buckets() {
        let value = serde_json::json!({
            "groups": [ {
                "name": "gemini",
                "buckets": [
                    { "id": "b1", "usedPercent": 30.0, "windowMinutes": 300 },
                    { "id": "b2", "usedPercent": 0.5, "windowMinutes": 10080 }
                ]
            } ]
        });
        let windows = normalize_quota_windows(&value, "local_creds", 1700000000);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].window_kind, "session");
        assert!((windows[0].used_percent - 30.0).abs() < 1e-9);
        assert!((windows[1].used_percent - 50.0).abs() < 1e-9);
        assert_eq!(windows[1].window_kind, "weekly");
    }

    #[test]
    fn remaining_fraction_and_name_label_normalize_to_used() {
        let value = serde_json::json!({
            "groups": [ { "name": "Gemini Models", "buckets": [{
                "id": "gemini-weekly",
                "name": "Weekly Limit Remaining",
                "windowMinutes": 10080,
                "remaining_fraction": 0.72
            } ] } ]
        });
        let windows = normalize_quota_windows(&value, "local_creds", 1700000000);
        assert_eq!(windows.len(), 1);
        assert!((windows[0].used_percent - 28.0).abs() < 1e-9);
        assert_eq!(windows[0].label, "Weekly Limit");
        assert_eq!(windows[0].window_kind, "weekly");
    }

    #[test]
    fn canonical_label_strips_remaining_qualifier() {
        assert_eq!(canonical_label("Weekly Limit Remaining"), "Weekly Limit");
        assert_eq!(canonical_label("Gemini 3 Pro"), "Gemini 3 Pro");
    }

    #[test]
    fn empty_payload_yields_no_windows() {
        let value = serde_json::json!({});
        assert!(normalize_quota_windows(&value, "oauth", 0).is_empty());
    }
}
