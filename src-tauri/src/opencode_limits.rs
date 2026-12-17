//! OpenCode Go quota poller (Usage tab).
//!
//! Security invariants (mirrors `copilot_limits.rs`):
//! - Credentials are discovered read-only per poll: TokenFlow keychain/env Go
//!   API key first, then the local `opencode-go` DB credential, then the local
//!   `opencode` OAuth token, then the optional keychain Console cookie.
//!   Nothing is ever written back to `opencode.db`, settings, or logs.
//! - Every request to `opencode.ai` uses a standard browser `User-Agent`
//!   (Cloudflare Error 1010 blocks non-browser signatures), `Accept:
//!   application/json`, `redirect::Policy::none()`, and a 15 s timeout.
//! - `403` with `error.type == "EntitlementError"` (or `null` from the Console
//!   endpoint) is a valid "no Go plan" state, not an error: windows are
//!   cleared and `has_go_plan` is persisted as false.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::Value;

use crate::{
    error::AppError, models::OpenCodeLimitWindowStored, opencode::credentials, state::AppState,
};

const ZEN_USAGE_URL: &str = "https://opencode.ai/zen/go/v1/usage";
const CONSOLE_GO_STATUS_URL: &str = "https://opencode.ai/console/api/go/status";
/// Cloudflare rejects non-browser client signatures with Error 1010.
const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const FIVE_HOUR_SECS: i64 = 18_000;
const WEEKLY_SECS: i64 = 604_800;
const MONTHLY_SECS: i64 = 2_592_000;

pub fn build_http_client() -> Result<reqwest::Client, AppError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .user_agent(BROWSER_USER_AGENT)
        .build()
        .map_err(|err| AppError::Config(format!("Could not create OpenCode HTTP client: {err}")))
}

// ============================================================================
// Errors
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenCodeLimitsError {
    NoCredential,
    TokenExpired,
    RateLimited {
        retry_after_secs: u64,
        message: String,
    },
    Http {
        status: Option<u16>,
        message: String,
    },
}

impl OpenCodeLimitsError {
    #[cfg(test)]
    pub fn status_str(&self) -> &'static str {
        match self {
            Self::NoCredential => "not_configured",
            Self::TokenExpired => "token_expired",
            Self::RateLimited { .. } => "rate_limited",
            Self::Http { .. } => "unavailable",
        }
    }

    pub fn user_message(&self) -> String {
        match self {
            Self::NoCredential => {
                "No OpenCode credentials were found. Sign in with the OpenCode CLI or Desktop app, or add a Go API key in Settings.".to_string()
            }
            Self::TokenExpired => {
                "The OpenCode token was rejected or expired. Sign in again with the OpenCode CLI or Desktop app.".to_string()
            }
            Self::RateLimited { .. } => {
                "OpenCode rate-limited the quota check; retrying automatically.".to_string()
            }
            Self::Http { message, .. } => truncate_str(message, 500),
        }
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars).collect()
    }
}

// ============================================================================
// Lenient JSON helpers
// ============================================================================

fn json_f64(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn json_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn parse_json(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

fn extract_error_message(body: &Value) -> String {
    for candidate in [
        body.pointer("/error/message"),
        body.get("message"),
        body.get("error").filter(|e| e.is_string()),
    ] {
        if let Some(Value::String(text)) = candidate {
            if !text.trim().is_empty() {
                return truncate_str(text, 500);
            }
        }
    }
    "The OpenCode API returned an unexpected response.".to_string()
}

/// `403` with `error.type == "EntitlementError"` is the documented "no Go
/// subscription" response, not an auth failure.
pub fn is_entitlement_error(body: &Value) -> bool {
    body.pointer("/error/type")
        .and_then(|v| v.as_str())
        .or_else(|| body.get("type").and_then(|v| v.as_str()))
        .is_some_and(|kind| kind.eq_ignore_ascii_case("EntitlementError"))
}

fn parse_reset_epoch(value: Option<&Value>) -> Option<i64> {
    let v = value?;
    if let Some(n) = json_i64(Some(v)) {
        return Some(if n > 1_000_000_000_000 { n / 1000 } else { n });
    }
    if let Some(s) = v.as_str() {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
            return Some(dt.timestamp());
        }
    }
    None
}

fn retry_after_secs(value: Option<&str>) -> u64 {
    value
        .and_then(|text| text.trim().parse::<u64>().ok())
        .unwrap_or(60)
        .clamp(1, 3600)
}

// ============================================================================
// Pure response parsing (unit-testable without network)
// ============================================================================

struct WindowSpec {
    id: &'static str,
    kind: &'static str,
    label: &'static str,
    secs: i64,
    sort: i64,
}

const ZEN_WINDOWS: [WindowSpec; 3] = [
    WindowSpec {
        id: "five_hour",
        kind: "five_hour",
        label: "5 hours",
        secs: FIVE_HOUR_SECS,
        sort: 0,
    },
    WindowSpec {
        id: "weekly",
        kind: "weekly",
        label: "Weekly",
        secs: WEEKLY_SECS,
        sort: 1,
    },
    WindowSpec {
        id: "monthly",
        kind: "monthly",
        label: "Monthly",
        secs: MONTHLY_SECS,
        sort: 2,
    },
];

fn zen_window(
    spec: &WindowSpec,
    bucket: &Value,
    source: &str,
    now: i64,
) -> Option<OpenCodeLimitWindowStored> {
    let mut percent = json_f64(bucket.get("percent"))?;
    let status = bucket.get("status").and_then(|v| v.as_str()).unwrap_or("");
    if status.eq_ignore_ascii_case("rate-limited") {
        percent = 100.0;
    }
    Some(OpenCodeLimitWindowStored {
        window_id: spec.id.to_string(),
        window_kind: spec.kind.to_string(),
        label: spec.label.to_string(),
        sort_order: spec.sort,
        window_secs: spec.secs,
        used_percent: percent.clamp(0.0, 100.0),
        resets_at: parse_reset_epoch(bucket.get("resetsAt")),
        reset_description: None,
        show_meter: true,
        source: source.to_string(),
        status: "ok".to_string(),
        sampled_at: now,
    })
}

/// Parses `GET /zen/go/v1/usage`. `rolling` + `weekly` are required;
/// `monthly` is optional (newer plans may omit it).
pub fn parse_zen_usage(body: &Value, now: i64) -> Option<Vec<OpenCodeLimitWindowStored>> {
    let usage = body.get("usage")?;
    let rolling = usage.get("rolling").filter(|v| !v.is_null())?;
    let weekly = usage.get("weekly").filter(|v| !v.is_null())?;

    let mut out = vec![
        zen_window(&ZEN_WINDOWS[0], rolling, "zen_api", now)?,
        zen_window(&ZEN_WINDOWS[1], weekly, "zen_api", now)?,
    ];
    if let Some(monthly) = usage.get("monthly").filter(|v| !v.is_null()) {
        if let Some(window) = zen_window(&ZEN_WINDOWS[2], monthly, "zen_api", now) {
            out.push(window);
        }
    }
    Some(out)
}

/// Parses `GET /console/api/go/status`. `null` means "no Go plan"; otherwise
/// `access.meters.{fiveHour,week,month}` carry micro-cent usage.
pub fn parse_console_go_status(body: &Value, now: i64) -> Option<Vec<OpenCodeLimitWindowStored>> {
    if body.is_null() {
        return None;
    }
    let access = body.get("access").unwrap_or(body);
    let meters = access.get("meters")?;

    let meter_window =
        |spec: &WindowSpec, meter: Option<&Value>| -> Option<OpenCodeLimitWindowStored> {
            let meter = meter?;
            let used = json_i64(meter.get("usedMicroCents"))? as f64;
            let limit = json_i64(meter.get("limitMicroCents"))? as f64;
            if limit <= 0.0 {
                return None;
            }
            let mut bucket = serde_json::Map::new();
            bucket.insert("percent".into(), Value::from(used / limit * 100.0));
            if let Some(reset) = meter.get("resetsAt") {
                bucket.insert("resetsAt".into(), reset.clone());
            }
            zen_window(spec, &Value::Object(bucket), "console_api", now)
        };

    let mut out = vec![
        meter_window(&ZEN_WINDOWS[0], meters.get("fiveHour"))?,
        meter_window(&ZEN_WINDOWS[1], meters.get("week"))?,
    ];
    if let Some(window) = meter_window(&ZEN_WINDOWS[2], meters.get("month")) {
        out.push(window);
    }
    Some(out)
}

// ============================================================================
// Fetch + persist
// ============================================================================

enum ZenOutcome {
    Windows(Vec<OpenCodeLimitWindowStored>),
    NoPlan,
}

async fn fetch_zen_usage(
    client: &reqwest::Client,
    token: &str,
    org_id: Option<&str>,
    now: i64,
) -> Result<ZenOutcome, OpenCodeLimitsError> {
    let mut request = client
        .get(ZEN_USAGE_URL)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
    if let Some(org) = org_id {
        request = request.header("x-opencode-org-id", org);
    }

    let response = request
        .send()
        .await
        .map_err(|err| OpenCodeLimitsError::Http {
            status: None,
            message: truncate_str(&err.to_string(), 300),
        })?;
    let status = response.status().as_u16();
    let retry_after_header = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body = parse_json(&response.text().await.unwrap_or_default());

    match status {
        200 => {
            if body.is_null() {
                Ok(ZenOutcome::NoPlan)
            } else {
                parse_zen_usage(&body, now)
                    .map(ZenOutcome::Windows)
                    .ok_or_else(|| OpenCodeLimitsError::Http {
                        status: Some(200),
                        message: "The OpenCode Go usage response did not contain rolling and weekly windows.".to_string(),
                    })
            }
        }
        403 if is_entitlement_error(&body) => Ok(ZenOutcome::NoPlan),
        401 => Err(OpenCodeLimitsError::TokenExpired),
        429 => Err(OpenCodeLimitsError::RateLimited {
            retry_after_secs: retry_after_secs(retry_after_header.as_deref()),
            message: extract_error_message(&body),
        }),
        other => Err(OpenCodeLimitsError::Http {
            status: Some(other),
            message: extract_error_message(&body),
        }),
    }
}

async fn fetch_console_go_status(
    client: &reqwest::Client,
    cookie: &str,
    org_id: Option<&str>,
    now: i64,
) -> Result<ZenOutcome, OpenCodeLimitsError> {
    let mut request = client
        .get(CONSOLE_GO_STATUS_URL)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(
            reqwest::header::COOKIE,
            format!("__Host-console_session={cookie}"),
        );
    if let Some(org) = org_id {
        request = request.header("x-org-id", org);
    }

    let response = request
        .send()
        .await
        .map_err(|err| OpenCodeLimitsError::Http {
            status: None,
            message: truncate_str(&err.to_string(), 300),
        })?;
    let status = response.status().as_u16();
    let retry_after_header = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body = parse_json(&response.text().await.unwrap_or_default());

    match status {
        200 => {
            if body.is_null() {
                Ok(ZenOutcome::NoPlan)
            } else {
                parse_console_go_status(&body, now)
                    .map(ZenOutcome::Windows)
                    .ok_or_else(|| OpenCodeLimitsError::Http {
                        status: Some(200),
                        message: "The OpenCode Console response did not contain Go quota meters."
                            .to_string(),
                    })
            }
        }
        401 => Err(OpenCodeLimitsError::TokenExpired),
        403 if is_entitlement_error(&body) => Ok(ZenOutcome::NoPlan),
        429 => Err(OpenCodeLimitsError::RateLimited {
            retry_after_secs: retry_after_secs(retry_after_header.as_deref()),
            message: extract_error_message(&body),
        }),
        other => Err(OpenCodeLimitsError::Http {
            status: Some(other),
            message: extract_error_message(&body),
        }),
    }
}

struct PersistContext<'a> {
    credential_source: &'a str,
    account_email: Option<String>,
    org_id: Option<String>,
    org_name: Option<String>,
}

async fn persist_outcome(
    state: &AppState,
    outcome: ZenOutcome,
    context: &PersistContext<'_>,
) -> Result<(), OpenCodeLimitsError> {
    let now = chrono::Utc::now().timestamp();
    let db = state.db.clone();
    let credential_source = context.credential_source.to_string();
    let account_email = context.account_email.clone();
    let org_id = context.org_id.clone();
    let org_name = context.org_name.clone();

    match outcome {
        ZenOutcome::Windows(windows) => {
            let _ = tokio::task::spawn_blocking(move || -> Result<(), AppError> {
                db.opencode_replace_limit_windows(&windows)?;
                for window in &windows {
                    db.opencode_insert_limit_sample(window)?;
                }
                db.opencode_record_limits_success(
                    true,
                    Some("Go"),
                    account_email.as_deref(),
                    org_id.as_deref(),
                    org_name.as_deref(),
                    &credential_source,
                    now,
                )
            })
            .await
            .map_err(|err| OpenCodeLimitsError::Http {
                status: None,
                message: format!("quota persistence task failed: {err}"),
            })?
            .map_err(|err| OpenCodeLimitsError::Http {
                status: None,
                message: err.to_string(),
            })?;
        }
        ZenOutcome::NoPlan => {
            // Valid "no Go plan" state: clear the Go windows, keep the rest.
            let _ = tokio::task::spawn_blocking(move || -> Result<(), AppError> {
                db.opencode_replace_limit_windows(&[])?;
                db.opencode_record_limits_success(
                    false,
                    Some("Zen"),
                    account_email.as_deref(),
                    org_id.as_deref(),
                    org_name.as_deref(),
                    &credential_source,
                    now,
                )
            })
            .await
            .map_err(|err| OpenCodeLimitsError::Http {
                status: None,
                message: format!("quota persistence task failed: {err}"),
            })?
            .map_err(|err| OpenCodeLimitsError::Http {
                status: None,
                message: err.to_string(),
            })?;
        }
    }

    state
        .refresh
        .opencode_last_refresh_at
        .store(now, Ordering::Relaxed);
    state.snapshots.mark_dirty();
    Ok(())
}

async fn record_error(state: &AppState, err: &OpenCodeLimitsError) {
    let message = err.user_message();
    let now = chrono::Utc::now().timestamp();
    let db = state.db.clone();
    let _ =
        tokio::task::spawn_blocking(move || db.opencode_record_limits_error(&message, now)).await;
    state.snapshots.mark_dirty();
}

/// One quota poll. Errors are recorded in `opencode_limits_state` by the
/// caller-facing steps; this function only returns them.
pub async fn refresh_limits_once(state: &AppState) -> Result<(), OpenCodeLimitsError> {
    let settings = state.settings();
    let workspace_id = settings.opencode_workspace_id.clone();
    let creds = tokio::task::spawn_blocking(move || credentials::read_credentials(&settings))
        .await
        .map_err(|err| OpenCodeLimitsError::Http {
            status: None,
            message: format!("credential read task failed: {err}"),
        })?;

    let now_ms = chrono::Utc::now().timestamp_millis();
    let go_key = credentials::keychain_go_key().or(creds.go_key.clone());
    let oauth = creds.oauth.filter(|oauth| !oauth.is_expired(now_ms));
    let cookie = credentials::keychain_console_cookie();

    let org_id = oauth
        .as_ref()
        .and_then(|oauth| oauth.org_id.clone())
        .or_else(|| (!workspace_id.is_empty()).then(|| workspace_id.clone()));
    let account_email = oauth.as_ref().and_then(|oauth| oauth.email.clone());
    let org_name = oauth.as_ref().and_then(|oauth| oauth.org_name.clone());

    let token = go_key
        .as_deref()
        .or_else(|| oauth.as_ref().map(|oauth| oauth.access.as_str()));
    let credential_source = if go_key.is_some() {
        "go_key"
    } else if oauth.is_some() {
        "oauth"
    } else {
        "cookie"
    };

    let now = chrono::Utc::now().timestamp();

    if let Some(token) = token {
        match fetch_zen_usage(&state.opencode_http, token, org_id.as_deref(), now).await {
            Ok(outcome) => {
                return persist_outcome(
                    state,
                    outcome,
                    &PersistContext {
                        credential_source,
                        account_email,
                        org_id,
                        org_name,
                    },
                )
                .await;
            }
            Err(err) => {
                // The Console endpoint may still answer with a cookie even
                // when the zen endpoint rejects the bearer token.
                if let Some(cookie) = cookie.as_deref() {
                    match fetch_console_go_status(
                        &state.opencode_http,
                        cookie,
                        org_id.as_deref(),
                        now,
                    )
                    .await
                    {
                        Ok(outcome) => {
                            return persist_outcome(
                                state,
                                outcome,
                                &PersistContext {
                                    credential_source: "cookie",
                                    account_email,
                                    org_id,
                                    org_name,
                                },
                            )
                            .await;
                        }
                        Err(console_err) => {
                            record_error(state, &console_err).await;
                            return Err(console_err);
                        }
                    }
                }
                record_error(state, &err).await;
                return Err(err);
            }
        }
    }

    if let Some(cookie) = cookie.as_deref() {
        match fetch_console_go_status(&state.opencode_http, cookie, org_id.as_deref(), now).await {
            Ok(outcome) => {
                return persist_outcome(
                    state,
                    outcome,
                    &PersistContext {
                        credential_source: "cookie",
                        account_email,
                        org_id,
                        org_name,
                    },
                )
                .await;
            }
            Err(err) => {
                record_error(state, &err).await;
                return Err(err);
            }
        }
    }

    let err = OpenCodeLimitsError::NoCredential;
    record_error(state, &err).await;
    Err(err)
}

/// Best-effort quota refresh for the dashboard's manual Refresh button.
/// Skipped when the provider or quota polling is disabled and throttled to
/// one poll per 30 s.
pub async fn refresh_core_step(state: &AppState) -> Option<String> {
    let settings = state.settings();
    if !settings.opencode_enabled || !settings.opencode_limits_enabled {
        return None;
    }
    let now = chrono::Utc::now().timestamp();
    let last = state
        .refresh
        .opencode_last_refresh_at
        .load(Ordering::Relaxed);
    if now - last < 30 {
        return None;
    }
    match refresh_limits_once(state).await {
        Ok(()) => None,
        Err(err) => Some(err.user_message()),
    }
}

pub fn spawn_worker(state: AppState) {
    tauri::async_runtime::spawn(async move {
        let mut settings_rx = state.subscribe_settings();
        let mut backoff_secs: Option<u64> = None;
        // Set when the wait was interrupted by a settings save: reschedule
        // with the new settings without issuing a duplicate provider request.
        let mut reschedule_only = false;

        loop {
            let settings = state.settings();
            let poll_secs = settings.opencode_poll_interval_secs.clamp(60, 3600);
            let enabled = settings.opencode_enabled && settings.opencode_limits_enabled;

            if enabled && !reschedule_only {
                match refresh_limits_once(&state).await {
                    Ok(()) => {
                        backoff_secs = None;
                    }
                    Err(err) => {
                        backoff_secs = match err {
                            OpenCodeLimitsError::RateLimited {
                                retry_after_secs, ..
                            } => Some(retry_after_secs.max(poll_secs)),
                            _ => Some((backoff_secs.unwrap_or(60) * 2).min(900)),
                        };
                    }
                }
            } else if !enabled {
                backoff_secs = None;
            }
            reschedule_only = false;

            let sleep_secs = backoff_secs.unwrap_or(poll_secs);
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
    fn zen_usage_parses_windows_and_requires_rolling_weekly() {
        let body = serde_json::json!({
            "usage": {
                "rolling": { "percent": 42.5, "resetsAt": "2026-12-17T18:00:00Z", "status": "active" },
                "weekly": { "percent": 12.0, "resetsAt": "2026-12-20T18:00:00Z", "status": "active" },
                "monthly": { "percent": 3.0, "resetsAt": "2027-01-15T18:00:00Z", "status": "active" }
            }
        });
        let windows = parse_zen_usage(&body, 1_700_000_000).expect("windows");
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].window_id, "five_hour");
        assert_eq!(windows[0].window_secs, FIVE_HOUR_SECS);
        assert!((windows[0].used_percent - 42.5).abs() < 1e-9);
        assert_eq!(windows[1].window_id, "weekly");
        assert_eq!(windows[2].window_id, "monthly");
        assert!(windows[0].resets_at.is_some());

        // Monthly is optional.
        let no_monthly = serde_json::json!({
            "usage": {
                "rolling": { "percent": 0.0 },
                "weekly": { "percent": 0.0 }
            }
        });
        assert_eq!(parse_zen_usage(&no_monthly, 0).expect("windows").len(), 2);

        // Weekly missing → not parseable.
        let missing = serde_json::json!({ "usage": { "rolling": { "percent": 0.0 } } });
        assert!(parse_zen_usage(&missing, 0).is_none());

        // Rate-limited status pins the meter at 100%.
        let limited = serde_json::json!({
            "usage": {
                "rolling": { "percent": 5.0, "status": "rate-limited" },
                "weekly": { "percent": 0.0 }
            }
        });
        let windows = parse_zen_usage(&limited, 0).expect("windows");
        assert!((windows[0].used_percent - 100.0).abs() < 1e-9);
    }

    #[test]
    fn entitlement_error_detection_is_strict() {
        assert!(is_entitlement_error(
            &serde_json::json!({ "type": "error", "error": { "type": "EntitlementError" } })
        ));
        assert!(!is_entitlement_error(
            &serde_json::json!({ "error": { "type": "AuthenticationError" } })
        ));
        assert!(!is_entitlement_error(&serde_json::json!({})));
    }

    #[test]
    fn console_go_status_parses_null_and_meters() {
        assert!(parse_console_go_status(&serde_json::Value::Null, 0).is_none());

        let body = serde_json::json!({
            "access": {
                "endsAt": "2027-01-01T00:00:00Z",
                "meters": {
                    "fiveHour": { "usedMicroCents": 50_000_000, "limitMicroCents": 100_000_000, "resetsAt": 1_700_018_000 },
                    "week": { "usedMicroCents": 100, "limitMicroCents": 1_000 },
                    "month": { "usedMicroCents": 0, "limitMicroCents": 10_000 }
                }
            }
        });
        let windows = parse_console_go_status(&body, 1_700_000_000).expect("meters");
        assert_eq!(windows.len(), 3);
        assert!((windows[0].used_percent - 50.0).abs() < 1e-9);
        assert_eq!(windows[0].resets_at, Some(1_700_018_000));
        assert!((windows[1].used_percent - 10.0).abs() < 1e-9);
        assert!(windows.iter().all(|w| w.source == "console_api"));
    }

    #[test]
    fn error_status_mapping() {
        assert_eq!(
            OpenCodeLimitsError::NoCredential.status_str(),
            "not_configured"
        );
        assert_eq!(
            OpenCodeLimitsError::TokenExpired.status_str(),
            "token_expired"
        );
        assert_eq!(
            OpenCodeLimitsError::RateLimited {
                retry_after_secs: 30,
                message: String::new()
            }
            .status_str(),
            "rate_limited"
        );
        assert!(!OpenCodeLimitsError::NoCredential.user_message().is_empty());
    }
}
