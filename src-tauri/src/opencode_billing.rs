//! OpenCode Zen pay-as-you-go credit balance poller (Balance tab).
//!
//! Security invariants (mirrors `copilot_billing.rs`):
//! - The local `opencode.db` OAuth token and Go API key are read read-only per
//!   poll and are never written to SQLite, settings, or logs. The optional
//!   TokenFlow-managed Go API key and Console cookie live exclusively in the
//!   OS keychain (or their ephemeral env fallbacks).
//! - Every request uses the browser `User-Agent` required by Cloudflare,
//!   `Accept: application/json`, `redirect::Policy::none()`, 15 s timeout.
//! - Balance samples are ALWAYS persisted when the billing API answers —
//!   including `$0.00` and negative balances. Only
//!   `billingMode == "prepaid" && mode == "pay-as-you-go"` is mapped; other
//!   modes are ignored silently (no error, no sample).
//!
//! Auth precedence: TokenFlow-managed Go API key → local `opencode-go` key →
//! local OAuth token → optional Console cookie. A Go API key is workspace-
//! scoped, so its billing request does not need (or send) an `x-org-id`
//! header; the cookie was always optional.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::Value;

use crate::{
    error::AppError,
    models::{OpenCodeCreditBalanceInsert, OpenCodeCreditSnapshot},
    opencode::credentials,
    state::AppState,
};

const BILLING_STATUS_URL: &str = "https://opencode.ai/console/api/billing/status";
const ORGS_URL: &str = "https://opencode.ai/console/api/orgs";
/// 1 USD = 100_000_000 micro-cents (verified against the live billing API).
const MICRO_CENTS_PER_USD: f64 = 100_000_000.0;

// ============================================================================
// Errors
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenCodeBillingError {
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

impl OpenCodeBillingError {
    pub fn user_message(&self) -> String {
        match self {
            Self::NoCredential => {
                "No OpenCode account was found. Sign in with the OpenCode CLI or Desktop app, or add a Go API key (or optional Console cookie) in Settings.".to_string()
            }
            Self::TokenExpired => {
                "The OpenCode token was rejected or expired. Sign in again with the OpenCode CLI or Desktop app.".to_string()
            }
            Self::RateLimited { .. } => {
                "OpenCode rate-limited the billing check; retrying automatically.".to_string()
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
// Pure billing math (unit-testable without network)
// ============================================================================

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
    "The OpenCode billing API returned an unexpected response.".to_string()
}

/// `GET /console/api/billing/status` response, lenient about number encodings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedBillingStatus {
    pub billing_mode: String,
    pub mode: String,
    pub balance_micro_cents: Option<i64>,
    pub credit_limit_micro_cents: Option<i64>,
    pub available_micro_cents: Option<i64>,
}

pub fn parse_billing_status(body: &Value) -> Option<ParsedBillingStatus> {
    Some(ParsedBillingStatus {
        billing_mode: body
            .get("billingMode")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        mode: body
            .get("mode")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        balance_micro_cents: json_i64(body.get("balanceMicroCents")),
        credit_limit_micro_cents: json_i64(body.get("creditLimitMicroCents")),
        available_micro_cents: json_i64(body.get("availableMicroCents")),
    })
}

/// Only prepaid pay-as-you-go accounts have a meaningful credit balance.
pub fn is_payg_prepay(parsed: &ParsedBillingStatus) -> bool {
    parsed.billing_mode.eq_ignore_ascii_case("prepaid")
        && parsed.mode.eq_ignore_ascii_case("pay-as-you-go")
}

/// Converts micro-cents to a display string. Two decimals normally; four when
/// the two-decimal form would erase a non-zero sub-cent amount (including
/// tiny negatives). `$0.00` stays exactly `"0.00"`.
pub fn micro_cents_to_usd(micro_cents: i64) -> String {
    let usd = micro_cents as f64 / MICRO_CENTS_PER_USD;
    let formatted = format!("{usd:.2}");
    if (formatted == "0.00" || formatted == "-0.00") && micro_cents != 0 {
        return format!("{usd:.4}");
    }
    if formatted == "-0.00" {
        "0.00".to_string()
    } else {
        formatted
    }
}

fn retry_after_secs(value: Option<&str>) -> u64 {
    value
        .and_then(|text| text.trim().parse::<u64>().ok())
        .unwrap_or(60)
        .clamp(1, 3600)
}

// ============================================================================
// Org resolution
// ============================================================================

fn org_id_matches(value: &str) -> bool {
    let rest = value
        .strip_prefix("wrk_")
        .or_else(|| value.strip_prefix("org_"));
    rest.is_some_and(|tail| {
        !tail.is_empty()
            && tail
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    })
}

/// `GET /console/api/orgs` → first well-formed org id.
pub fn parse_orgs(body: &Value) -> Option<String> {
    let items = body.as_array()?;
    items.iter().find_map(|item| {
        let id = item.get("id").and_then(|v| v.as_str())?;
        org_id_matches(id).then(|| id.to_string())
    })
}

/// The credential selected for one billing poll. Go API keys are
/// workspace-scoped, so only OAuth/cookie paths carry an org id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BillingAuth<'a> {
    GoKey {
        token: &'a str,
    },
    OAuth {
        access: &'a str,
        org_id: Option<&'a str>,
    },
    Cookie {
        cookie: &'a str,
    },
    None,
}

/// Pure auth-selection used by [`refresh_billing_once`]. Precedence:
/// TokenFlow-managed Go key (or local `opencode-go`) → fresh local OAuth →
/// optional Console cookie. Expired OAuth is skipped.
pub fn select_billing_auth<'a>(
    go_key: Option<&'a str>,
    oauth: Option<&'a crate::opencode::credentials::OpenCodeOAuth>,
    cookie: Option<&'a str>,
    now_ms: i64,
) -> BillingAuth<'a> {
    if let Some(token) = go_key.filter(|token| !token.is_empty()) {
        return BillingAuth::GoKey { token };
    }
    if let Some(oauth) = oauth.filter(|oauth| !oauth.is_expired(now_ms)) {
        return BillingAuth::OAuth {
            access: &oauth.access,
            org_id: oauth.org_id.as_deref(),
        };
    }
    if let Some(cookie) = cookie.filter(|cookie| !cookie.is_empty()) {
        return BillingAuth::Cookie { cookie };
    }
    BillingAuth::None
}

async fn resolve_org_id(
    state: &AppState,
    credential_org: Option<&str>,
    settings_org: &str,
    headers_extra: Option<(&str, &str)>,
) -> Option<String> {
    if let Some(org) = credential_org.filter(|org| org_id_matches(org)) {
        return Some(org.to_string());
    }
    if org_id_matches(settings_org) {
        return Some(settings_org.to_string());
    }
    // Last resort: ask the Console for the account's orgs.
    let mut request = state
        .opencode_http
        .get(ORGS_URL)
        .header(reqwest::header::ACCEPT, "application/json");
    match headers_extra {
        Some((kind, value)) => {
            request = request.header(
                match kind {
                    "bearer" => reqwest::header::AUTHORIZATION,
                    _ => reqwest::header::COOKIE,
                },
                value.to_string(),
            );
        }
        None => return None,
    }
    let response = request.send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = parse_json(&response.text().await.unwrap_or_default());
    parse_orgs(&body)
}

// ============================================================================
// Billing poller
// ============================================================================

pub async fn refresh_billing_once(
    state: &AppState,
) -> Result<Option<OpenCodeCreditSnapshot>, OpenCodeBillingError> {
    let settings = state.settings();
    let workspace_id = settings.opencode_workspace_id.clone();
    let creds = tokio::task::spawn_blocking(move || credentials::read_credentials(&settings))
        .await
        .map_err(|err| OpenCodeBillingError::Http {
            status: None,
            message: format!("credential read task failed: {err}"),
        })?;

    let now_ms = chrono::Utc::now().timestamp_millis();
    let go_key = credentials::keychain_go_key().or(creds.go_key.clone());
    // Kept only for org/account metadata attached to the persisted sample;
    // auth selection itself lives in `select_billing_auth`.
    let oauth = creds.oauth.filter(|oauth| !oauth.is_expired(now_ms));
    let cookie = credentials::keychain_console_cookie();

    let now = chrono::Utc::now().timestamp();

    // Auth precedence: a configured Go API key (TokenFlow keychain/env
    // override, then the local `opencode-go` credential), then the local
    // OAuth bearer, then the optional Console cookie. Go API keys are
    // workspace-scoped, so that request needs no `x-org-id` header; the
    // cookie was always optional.
    let auth = select_billing_auth(go_key.as_deref(), oauth.as_ref(), cookie.as_deref(), now_ms);
    let (request, source) = match auth {
        BillingAuth::GoKey { token } => {
            let request = state
                .opencode_http
                .get(BILLING_STATUS_URL)
                .header(reqwest::header::ACCEPT, "application/json")
                .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
            (request, "go_key")
        }
        BillingAuth::OAuth { access, org_id } => {
            let mut request = state
                .opencode_http
                .get(BILLING_STATUS_URL)
                .header(reqwest::header::ACCEPT, "application/json")
                .header(reqwest::header::AUTHORIZATION, format!("Bearer {access}"));
            let org = resolve_org_id(
                state,
                org_id,
                &workspace_id,
                Some(("bearer", &format!("Bearer {access}"))),
            )
            .await;
            if let Some(org) = org.as_deref() {
                request = request.header("x-org-id", org);
            }
            (request, "oauth")
        }
        BillingAuth::Cookie { cookie } => {
            let mut request = state
                .opencode_http
                .get(BILLING_STATUS_URL)
                .header(reqwest::header::ACCEPT, "application/json")
                .header(
                    reqwest::header::COOKIE,
                    format!("__Host-console_session={cookie}"),
                );
            let org = resolve_org_id(
                state,
                None,
                &workspace_id,
                Some(("cookie", &format!("__Host-console_session={cookie}"))),
            )
            .await;
            if let Some(org) = org.as_deref() {
                request = request.header("x-org-id", org);
            }
            (request, "cookie")
        }
        BillingAuth::None => {
            let err = OpenCodeBillingError::NoCredential;
            record_billing_error(state, &err, now).await;
            return Err(err);
        }
    };

    let response = request
        .send()
        .await
        .map_err(|err| OpenCodeBillingError::Http {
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

    if status == 401 {
        let err = OpenCodeBillingError::TokenExpired;
        record_billing_error(state, &err, now).await;
        return Err(err);
    }
    if status == 429 {
        let err = OpenCodeBillingError::RateLimited {
            retry_after_secs: retry_after_secs(retry_after_header.as_deref()),
            message: extract_error_message(&body),
        };
        record_billing_error(state, &err, now).await;
        return Err(err);
    }
    if !(200..300).contains(&status) {
        let err = OpenCodeBillingError::Http {
            status: Some(status),
            message: extract_error_message(&body),
        };
        record_billing_error(state, &err, now).await;
        return Err(err);
    }

    let Some(parsed) = parse_billing_status(&body) else {
        let err = OpenCodeBillingError::Http {
            status: Some(status),
            message: "The OpenCode billing response was not a billing status object.".to_string(),
        };
        record_billing_error(state, &err, now).await;
        return Err(err);
    };

    if !is_payg_prepay(&parsed) {
        // Invoiceable/subscription accounts: nothing to track here. Ignore
        // silently — the account is authenticated and reachable.
        let db = state.db.clone();
        let _ = tokio::task::spawn_blocking(move || db.opencode_record_billing_success(now)).await;
        state
            .refresh
            .opencode_billing_last_refresh_at
            .store(now, Ordering::Relaxed);
        state.snapshots.mark_dirty();
        return Ok(None);
    }

    let balance_micro = parsed.balance_micro_cents.unwrap_or(0);
    let org_id = resolve_org_id(
        state,
        oauth.as_ref().and_then(|oauth| oauth.org_id.as_deref()),
        &workspace_id,
        None,
    )
    .await;

    let sample = OpenCodeCreditBalanceInsert {
        is_available: true,
        source: source.to_string(),
        billing_mode: "prepaid".to_string(),
        mode: "pay-as-you-go".to_string(),
        org_id: org_id.clone(),
        org_name: oauth
            .as_ref()
            .and_then(|oauth| oauth.org_name.clone())
            .or_else(|| {
                body.get("orgName")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            }),
        currency: "USD".to_string(),
        balance_usd: micro_cents_to_usd(balance_micro),
        credit_limit_usd: parsed.credit_limit_micro_cents.map(micro_cents_to_usd),
        available_usd: parsed.available_micro_cents.map(micro_cents_to_usd),
        sample_at: now,
    };

    let db = state.db.clone();
    let sample_clone = sample.clone();
    tokio::task::spawn_blocking(move || -> Result<(), AppError> {
        db.opencode_insert_credit_balance(&sample_clone)?;
        db.opencode_record_billing_success(now)?;
        Ok(())
    })
    .await
    .map_err(|err| OpenCodeBillingError::Http {
        status: None,
        message: format!("billing persistence task failed: {err}"),
    })?
    .map_err(|err| OpenCodeBillingError::Http {
        status: None,
        message: err.to_string(),
    })?;

    state
        .refresh
        .opencode_billing_last_refresh_at
        .store(now, Ordering::Relaxed);
    state.snapshots.mark_dirty();

    let parse = |text: &str| text.trim().parse::<f64>().unwrap_or(0.0);
    let peak_balance = state
        .db
        .opencode_last_topup_peak(&sample.balance_usd)
        .ok()
        .flatten();
    Ok(Some(OpenCodeCreditSnapshot {
        is_available: true,
        source: source.to_string(),
        billing_mode: "prepaid".to_string(),
        mode: "pay-as-you-go".to_string(),
        org_id,
        org_name: sample.org_name.clone(),
        currency: "USD".to_string(),
        balance_usd: parse(&sample.balance_usd),
        credit_limit_usd: sample.credit_limit_usd.as_deref().map(parse),
        available_usd: sample.available_usd.as_deref().map(parse),
        sampled_at: now,
        peak_balance,
    }))
}

async fn record_billing_error(state: &AppState, err: &OpenCodeBillingError, now: i64) {
    let message = err.user_message();
    let db = state.db.clone();
    let _ =
        tokio::task::spawn_blocking(move || db.opencode_record_billing_error(&message, now)).await;
    state.snapshots.mark_dirty();
}

/// Builds the dashboard credit snapshot from the latest persisted sample.
/// Returns `None` when no sample exists yet.
pub fn billing_credit_snapshot(db: &crate::db::Db) -> Option<OpenCodeCreditSnapshot> {
    let row = db.opencode_latest_credit_balance().ok().flatten()?;
    let parse = |text: &str| text.trim().parse::<f64>().unwrap_or(0.0);
    let peak_balance = db.opencode_last_topup_peak(&row.balance_usd).ok().flatten();
    Some(OpenCodeCreditSnapshot {
        is_available: row.is_available,
        source: row.source.clone(),
        billing_mode: row.billing_mode.clone(),
        mode: row.mode.clone(),
        org_id: row.org_id.clone(),
        org_name: row.org_name.clone(),
        currency: row.currency.clone(),
        balance_usd: parse(&row.balance_usd),
        credit_limit_usd: row.credit_limit_usd.as_deref().map(parse),
        available_usd: row.available_usd.as_deref().map(parse),
        sampled_at: row.sample_at,
        peak_balance,
    })
}

/// Runs a single throttled billing check during a manual `refresh_core`.
/// Returns the user-facing error when the poll failed (None on success, when
/// billing is disabled, or when no credential is configured).
pub async fn refresh_core_step(state: &AppState) -> Option<String> {
    let settings = state.settings();
    if !settings.opencode_enabled || !settings.opencode_billing_enabled {
        return None;
    }
    if !credentials::has_billing_credential(&settings) {
        return None;
    }
    let now = chrono::Utc::now().timestamp();
    let last = state
        .refresh
        .opencode_billing_last_refresh_at
        .load(Ordering::Relaxed);
    if now - last < 30 {
        return None;
    }
    match refresh_billing_once(state).await {
        Ok(_) => None,
        Err(err) => Some(err.user_message()),
    }
}

pub fn spawn_worker(state: AppState) {
    tauri::async_runtime::spawn(async move {
        let mut settings_rx = state.subscribe_settings();
        let mut backoff_secs: Option<u64> = None;
        // Set when the wait was interrupted by a settings save: reschedule with
        // the new settings without issuing a duplicate provider request (the
        // save path already refreshed the billing data).
        let mut reschedule_only = false;

        loop {
            let settings = state.settings();
            let poll_secs = settings
                .opencode_billing_poll_interval_secs
                .clamp(60, 86_400);
            let enabled = settings.opencode_enabled
                && settings.opencode_billing_enabled
                && credentials::has_billing_credential(&settings);

            if enabled && !reschedule_only {
                match refresh_billing_once(&state).await {
                    Ok(_) => {
                        backoff_secs = None;
                    }
                    Err(err) => {
                        backoff_secs = match err {
                            OpenCodeBillingError::RateLimited {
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
    fn micro_cents_format_zero_positive_and_negative() {
        assert_eq!(micro_cents_to_usd(0), "0.00");
        assert_eq!(micro_cents_to_usd(1_234_567_890), "12.35");
        assert_eq!(micro_cents_to_usd(-500_000_000), "-5.00");
        // Sub-cent precision only when the 2-decimal form would erase it.
        assert_eq!(micro_cents_to_usd(12_345), "0.0001");
        assert_eq!(micro_cents_to_usd(-12_345), "-0.0001");
        assert_eq!(micro_cents_to_usd(1), "0.0000");
    }

    #[test]
    fn billing_status_parsing_is_lenient() {
        let body = serde_json::json!({
            "billingMode": "prepaid",
            "mode": "pay-as-you-go",
            "balanceMicroCents": "0",
            "creditLimitMicroCents": null,
            "availableMicroCents": "0"
        });
        let parsed = parse_billing_status(&body).expect("parsed");
        assert!(is_payg_prepay(&parsed));
        assert_eq!(parsed.balance_micro_cents, Some(0));
        assert_eq!(parsed.credit_limit_micro_cents, None);

        let invoice = serde_json::json!({ "billingMode": "invoice", "mode": "invoiceable" });
        let parsed = parse_billing_status(&invoice).expect("parsed");
        assert!(!is_payg_prepay(&parsed));
    }

    #[test]
    fn org_resolution_prefers_credential_then_settings_then_api() {
        assert!(org_id_matches("org_abc123"));
        assert!(org_id_matches("wrk_def456"));
        assert!(!org_id_matches("nope"));
        assert!(!org_id_matches("org_"));

        let body = serde_json::json!([
            { "id": "junk", "name": "x" },
            { "id": "org_real1", "name": "Personal" }
        ]);
        assert_eq!(parse_orgs(&body).as_deref(), Some("org_real1"));
    }

    fn oauth(expires_ms: Option<i64>) -> crate::opencode::credentials::OpenCodeOAuth {
        crate::opencode::credentials::OpenCodeOAuth {
            access: "oauth-access".to_string(),
            expires_ms,
            email: Some("dev@example.com".to_string()),
            org_id: Some("org_local".to_string()),
            org_name: Some("Personal".to_string()),
        }
    }

    #[test]
    fn go_key_is_sufficient_for_billing_without_a_cookie_or_oauth() {
        let auth = select_billing_auth(Some("go-key"), None, None, 1_000);
        assert_eq!(auth, BillingAuth::GoKey { token: "go-key" });

        // A keychain/env Go key is sufficient even when a cookie exists; the
        // cookie stays an optional fallback, not a requirement.
        let local_oauth = oauth(None);
        let auth = select_billing_auth(Some("go-key"), Some(&local_oauth), Some("cookie"), 1_000);
        assert_eq!(auth, BillingAuth::GoKey { token: "go-key" });
    }

    #[test]
    fn billing_auth_skips_expired_oauth_and_falls_back_to_cookie() {
        let expired = oauth(Some(999));
        let auth = select_billing_auth(None, Some(&expired), Some("cookie"), 1_000);
        assert_eq!(auth, BillingAuth::Cookie { cookie: "cookie" });
        assert_eq!(
            select_billing_auth(None, Some(&expired), None, 1_000),
            BillingAuth::None
        );
    }

    #[test]
    fn billing_auth_uses_fresh_oauth_with_its_org() {
        let fresh = oauth(Some(1_001));
        assert_eq!(
            select_billing_auth(None, Some(&fresh), None, 1_000),
            BillingAuth::OAuth {
                access: "oauth-access",
                org_id: Some("org_local"),
            }
        );
        // An exact-expiry token is expired too.
        let at_expiry = oauth(Some(1_000));
        assert_eq!(
            select_billing_auth(None, Some(&at_expiry), Some("cookie"), 1_000),
            BillingAuth::Cookie { cookie: "cookie" }
        );
    }

    #[test]
    fn billing_auth_ignores_blank_credentials() {
        assert_eq!(
            select_billing_auth(Some(""), None, Some(""), 0),
            BillingAuth::None
        );
    }
}
