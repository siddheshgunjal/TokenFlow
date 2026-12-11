//! GitHub Copilot enhanced-billing poller (Fine-Grained PAT).
//!
//! Security invariants (mirrors `copilot_limits.rs`):
//! - The Fine-Grained PAT is stored ONLY in the OS keychain under the
//!   host-namespaced account (`secrets::copilot_billing_pat_account`) and is
//!   read fresh for every poll; it is never written to SQLite, settings, or
//!   logs, and never leaves the core across Tauri IPC.
//! - Strict host isolation: every request targets the normalized API host of
//!   the active `copilot_enterprise_host`, so a GHES tenant can never be
//!   polled with credentials resolved for github.com.
//! - Billing errors are user-facing diagnostics only; raw response bodies are
//!   truncated and never logged with the token.
//!
//! The poller queries the enhanced-billing usage endpoints for both Copilot
//! SKUs (`ai_credit` and `premium_request`), projects the monthly pool
//! (`max(included_discount, plan_allowance) + budget`), persists one credit
//! balance sample per poll plus bounded daily backfill samples, and feeds the
//! shared `BalanceChart` through `copilot_credit_balance_history`.

use std::{collections::BTreeSet, sync::atomic::Ordering, time::Duration};

use chrono::{Datelike, TimeZone};
use serde_json::Value;

use crate::{
    copilot_auth::resolve_copilot_hosts,
    db::Db,
    error::AppError,
    models::{
        CopilotBillingStatus, CopilotCreditBalanceInsert, CopilotCreditSnapshot,
        CopilotLimitsStored,
    },
    secrets::Secret,
    settings::Settings,
    state::AppState,
};

/// 1 AI credit = $0.01 (GitHub AI Credits pricing).
const USD_PER_AI_CREDIT: f64 = 0.01;
/// Projected price per premium request (1 credit = $0.01 on every GitHub
/// plan), matching `copilot_limits.rs` (Pro = 300 requests ≈ $3,
/// Pro+ = 1500 requests ≈ $15).
const USD_PER_PREMIUM_REQUEST: f64 = 0.01;
/// Upper bound on daily-history backfill requests per poll (rate-limit guard).
const MAX_BACKFILL_DAYS: usize = 14;

// ============================================================================
// Errors
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopilotBillingError {
    NotFound,
    TokenExpired,
    /// A 403 whose message was already rendered by [`diagnose_403`].
    Forbidden(String),
    RateLimited {
        retry_after_secs: u64,
        message: String,
    },
    Http {
        status: Option<u16>,
        message: String,
    },
    Keychain(String),
}

impl CopilotBillingError {
    /// Status taxonomy kept in parity with the Copilot quota poller. The
    /// `copilot_billing_sync` table persists only the error message, so this
    /// is consumed by tests and future diagnostics only.
    #[allow(dead_code)]
    pub fn status_str(&self) -> &'static str {
        match self {
            Self::NotFound => "not_configured",
            Self::TokenExpired => "token_expired",
            Self::Forbidden(_) => "forbidden",
            Self::RateLimited { .. } => "rate_limited",
            Self::Http { .. } => "stale",
            Self::Keychain(_) => "keychain",
        }
    }

    pub fn user_message(&self) -> String {
        match self {
            Self::NotFound => {
                "No Fine-Grained Copilot billing PAT is configured. Add one in Settings to track credit balances.".to_string()
            }
            Self::TokenExpired => {
                "The stored Copilot billing PAT was rejected (revoked or expired). Replace it in Settings.".to_string()
            }
            Self::Forbidden(message) => truncate_str(message, 500),
            Self::RateLimited { .. } => {
                "GitHub rate-limited the billing check; retrying automatically.".to_string()
            }
            Self::Http { message, .. } => truncate_str(message, 500),
            Self::Keychain(message) => truncate_str(message, 500),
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
// Lenient JSON helpers (billing responses may encode numbers as strings)
// ============================================================================

fn json_f64(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn parse_json(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

/// Extracts a human-readable error from a GitHub JSON or form body.
fn extract_error_message(body: &Value) -> Option<String> {
    for key in ["error_description", "message", "error"] {
        if let Some(Value::String(text)) = body.get(key) {
            if !text.trim().is_empty() {
                return Some(truncate_str(text, 500));
            }
        }
    }
    None
}

// ============================================================================
// Pure billing math (unit-testable without network)
// ============================================================================

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedSkuUsage {
    pub gross: f64,
    pub discount: f64,
    pub net: f64,
    pub has_items: bool,
}

/// Merges the `ai_credit` and `premium_request` usage payloads into one
/// sample and classifies which SKUs the account actually reports.
pub fn merge_sku_usage(
    ai: Option<&Value>,
    premium: Option<&Value>,
) -> (ParsedSkuUsage, Option<&'static str>) {
    let ai_usage = parse_sku_usage(ai);
    let premium_usage = parse_sku_usage(premium);
    let merged = ParsedSkuUsage {
        gross: ai_usage.gross + premium_usage.gross,
        discount: ai_usage.discount + premium_usage.discount,
        net: ai_usage.net + premium_usage.net,
        has_items: ai_usage.has_items || premium_usage.has_items,
    };
    let sku = match (ai_usage.has_items, premium_usage.has_items) {
        (true, true) => Some("mixed"),
        (true, false) => Some("ai_credits"),
        (false, true) => Some("premium_requests"),
        (false, false) => None,
    };
    (merged, sku)
}

fn parse_sku_usage(body: Option<&Value>) -> ParsedSkuUsage {
    let Some(body) = body else {
        return ParsedSkuUsage::default();
    };
    let items = extract_items(body);
    if items.is_empty() {
        // Some hosts report the totals directly on the response object.
        if body.get("grossAmount").is_some() || body.get("netAmount").is_some() {
            return ParsedSkuUsage {
                gross: json_f64(body.get("grossAmount")).unwrap_or(0.0),
                discount: json_f64(body.get("discountAmount")).unwrap_or(0.0),
                net: json_f64(body.get("netAmount")).unwrap_or(0.0),
                has_items: true,
            };
        }
        return ParsedSkuUsage::default();
    }
    let mut usage = ParsedSkuUsage::default();
    for item in &items {
        usage.has_items = true;
        usage.gross += json_f64(item.get("grossAmount")).unwrap_or(0.0);
        usage.discount += json_f64(item.get("discountAmount")).unwrap_or(0.0);
        usage.net += json_f64(item.get("netAmount")).unwrap_or(0.0);
    }
    usage
}

/// The usage payload nests line items under one of several keys depending on
/// SKU/host; fall back to a top-level array or the object itself.
fn extract_items(body: &Value) -> Vec<&Value> {
    for key in ["items", "lineItems", "usageItems", "usage"] {
        if let Some(Value::Array(items)) = body.get(key) {
            return items.iter().collect();
        }
    }
    if let Value::Array(items) = body {
        return items.iter().collect();
    }
    Vec::new()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ComputedBilling {
    /// `max(included_discount, plan_allowance) + budget`.
    pub pool_usd: f64,
    /// `pool - gross`; may go negative once the budget is exhausted.
    pub remaining_usd: f64,
    /// Month-to-date AI credits (`gross / $0.01`) when the account reports
    /// the `ai_credit` SKU.
    pub gross_ai_credits: Option<f64>,
}

pub fn compute_billing(
    usage: &ParsedSkuUsage,
    ai_gross: Option<f64>,
    plan_allowance: f64,
    budget: Option<f64>,
) -> ComputedBilling {
    let included = plan_allowance.max(usage.discount);
    let pool = included + budget.unwrap_or(0.0);
    ComputedBilling {
        pool_usd: pool,
        remaining_usd: pool - usage.gross,
        gross_ai_credits: ai_gross.map(|gross| gross / USD_PER_AI_CREDIT),
    }
}

/// Included plan allowance in USD projected from the stored premium-request
/// entitlement (Pro 300 ≈ $3, Pro+ 1500 ≈ $15). Returns 0 when no limits
/// state is stored — the billing API's own `discountAmount` then owns the
/// included portion via `max(discount, allowance)`.
pub fn plan_allowance_usd(stored: Option<&CopilotLimitsStored>) -> f64 {
    let Some(stored) = stored else {
        return 0.0;
    };
    let premium = stored.windows.iter().find(|window| {
        window
            .window_id
            .eq_ignore_ascii_case("premium_interactions")
            || window
                .window_kind
                .eq_ignore_ascii_case("premium_interactions")
    });
    let entitlement = premium
        .and_then(|window| window.entitlement)
        .filter(|value| *value > 0);
    entitlement
        .map(|entitlement| entitlement as f64 * USD_PER_PREMIUM_REQUEST)
        .unwrap_or(0.0)
}

/// Actionable 403 diagnostics per plan §4.6. The token itself is never
/// included in the message — only its prefix family is inspected.
pub fn diagnose_403(scope: &str, pat: &str) -> String {
    if pat.starts_with("ghp_") {
        return "Enhanced Billing requires a Fine-grained PAT (github_pat_...) with 'Plan: Read-only' permission. Click 'PAT Setup Guide' for step-by-step instructions.".to_string();
    }
    if scope == "organization" {
        return "GitHub returned 403 Forbidden. Organization billing endpoints require an Org Admin token with 'Administration: Read-only' permission (and SAML SSO authorization if enabled). Your Copilot quota meters via GitHub Sign-In remain active.".to_string();
    }
    "GitHub returned 403 Forbidden. The stored token is missing the billing permissions required for Copilot credit tracking. Open the PAT Setup Guide to grant 'Plan: Read-only' (personal) or 'Administration: Read-only' (organization).".to_string()
}

#[allow(clippy::too_many_arguments)]
fn billing_usage_url(
    api_host: &str,
    scope: &str,
    org: &str,
    login: &str,
    sku: &str,
    year: i32,
    month: u32,
    day: Option<u32>,
) -> String {
    let base = if scope == "organization" {
        format!("https://{api_host}/organizations/{org}/settings/billing/{sku}/usage")
    } else {
        format!("https://{api_host}/users/{login}/settings/billing/{sku}/usage")
    };
    let mut query = format!("year={year:04}&month={month:02}");
    if scope == "organization" {
        query.push_str(&format!("&user={login}"));
    }
    if let Some(day) = day {
        query.push_str(&format!("&day={day}"));
    }
    format!("{base}?{query}")
}

// ============================================================================
// HTTP plumbing
// ============================================================================

fn billing_headers(pat: &str) -> reqwest::header::HeaderMap {
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue, USER_AGENT};

    let mut headers = HeaderMap::new();
    // A malformed PAT can never produce a valid header value; skipping it
    // yields a clean 401 instead of panicking in the poller.
    if let Ok(value) = HeaderValue::from_str(&format!("Bearer {pat}")) {
        headers.insert(reqwest::header::AUTHORIZATION, value);
    }
    headers.insert(
        reqwest::header::ACCEPT,
        HeaderValue::from_static("application/vnd.github+json"),
    );
    headers.insert(
        HeaderName::from_static("x-github-api-version"),
        HeaderValue::from_static("2026-03-10"),
    );
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static(concat!("TokenFlow/", env!("CARGO_PKG_VERSION"))),
    );
    headers
}

/// Fetches one billing usage payload. `Ok(None)` means the endpoint is not
/// available for this account/host (404), which is not an error.
async fn fetch_billing_usage(
    client: &reqwest::Client,
    url: &str,
    pat: &str,
    scope: &str,
) -> Result<Option<Value>, CopilotBillingError> {
    let response = client
        .get(url)
        .headers(billing_headers(pat))
        .send()
        .await
        .map_err(|err| CopilotBillingError::Http {
            status: None,
            message: err.to_string(),
        })?;

    let status = response.status();
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    let text = response.text().await.unwrap_or_default();
    let body = parse_json(&text);

    if status == reqwest::StatusCode::NOT_FOUND {
        // A classic PAT also gets 404 on the fine-grained-only endpoints;
        // surface the actionable diagnostic instead of a silent "unavailable".
        if pat.starts_with("ghp_") {
            return Err(CopilotBillingError::Forbidden(diagnose_403(scope, pat)));
        }
        return Ok(None);
    }
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(CopilotBillingError::TokenExpired);
    }
    if status == reqwest::StatusCode::FORBIDDEN {
        return Err(CopilotBillingError::Forbidden(diagnose_403(scope, pat)));
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(CopilotBillingError::RateLimited {
            retry_after_secs: retry_after.unwrap_or(60),
            message: extract_error_message(&body)
                .unwrap_or_else(|| "GitHub rate-limited the Copilot billing check.".to_string()),
        });
    }
    if !status.is_success() {
        let message = extract_error_message(&body).unwrap_or_else(|| {
            format!(
                "GitHub Copilot billing check failed with HTTP {}",
                status.as_u16()
            )
        });
        return Err(CopilotBillingError::Http {
            status: Some(status.as_u16()),
            message,
        });
    }
    Ok(Some(body))
}

/// Resolves the account login via `GET /user` when the limits state has no
/// cached `account_login`.
async fn fetch_account_login(
    client: &reqwest::Client,
    api_host: &str,
    pat: &str,
) -> Result<Option<String>, CopilotBillingError> {
    let url = format!("https://{api_host}/user");
    let response = client
        .get(&url)
        .headers(billing_headers(pat))
        .send()
        .await
        .map_err(|err| CopilotBillingError::Http {
            status: None,
            message: err.to_string(),
        })?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(CopilotBillingError::TokenExpired);
    }
    if !status.is_success() {
        let body = parse_json(&text);
        let message = extract_error_message(&body)
            .unwrap_or_else(|| format!("GitHub user lookup failed with HTTP {}", status.as_u16()));
        return Err(CopilotBillingError::Http {
            status: Some(status.as_u16()),
            message,
        });
    }
    let body = parse_json(&text);
    Ok(body
        .get("login")
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// Best-effort org monthly budget detection via `/organizations/{org}/settings/billing/budgets`.
/// Any failure (403, 404, unexpected shape) yields `None`; personal accounts
/// fall back to the user-configured `copilot_monthly_budget_usd`.
async fn fetch_org_budget(
    client: &reqwest::Client,
    api_host: &str,
    org: &str,
    pat: &str,
) -> Option<f64> {
    let url = format!("https://{api_host}/organizations/{org}/settings/billing/budgets");
    let response = client
        .get(&url)
        .headers(billing_headers(pat))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let text = response.text().await.ok()?;
    let body = parse_json(&text);
    let items = body
        .get("budgets")
        .and_then(Value::as_array)
        .or_else(|| body.as_array())?;
    for item in items {
        let name = ["name", "sku", "kind", "product"]
            .iter()
            .filter_map(|key| item.get(*key))
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        if name.contains("copilot") || name.contains("ai_credit") || name.contains("ai credit") {
            let limit = ["monthlyLimitUsd", "monthly_limit_usd", "limit", "amount"]
                .iter()
                .find_map(|key| item.get(*key))
                .and_then(|value| json_f64(Some(value)));
            if let Some(limit) = limit.filter(|value| *value > 0.0) {
                return Some(limit);
            }
        }
    }
    None
}

// ============================================================================
// Billing poller
// ============================================================================

pub async fn refresh_billing_once(
    state: &AppState,
) -> Result<Option<CopilotCreditSnapshot>, CopilotBillingError> {
    let settings = state.settings();
    if !settings.copilot_enabled {
        return Err(CopilotBillingError::NotFound);
    }
    let Some(pat) = state.copilot_pat_secret() else {
        // A degraded keychain is not a missing PAT: surface the storage error
        // instead of asking the user to add one again.
        return Err(match state.copilot_pat_key_error() {
            Some(error) => CopilotBillingError::Keychain(error),
            None => CopilotBillingError::NotFound,
        });
    };

    let hosts = resolve_copilot_hosts(&settings.copilot_enterprise_host);
    let scope = settings.copilot_billing_scope.clone();
    let org = settings.copilot_billing_org.trim().to_string();
    if scope == "organization" && org.is_empty() {
        return Err(CopilotBillingError::Http {
            status: None,
            message:
                "Organization name is required when the Copilot billing scope is Organization."
                    .to_string(),
        });
    }

    let now_dt = chrono::Utc::now();
    let year = now_dt.year();
    let month = now_dt.month();
    let now = now_dt.timestamp();

    // Resolve the account login: prefer the login cached by the limits
    // poller, fall back to `GET /user` with the PAT.
    let db = state.db.clone();
    let stored_limits = db.copilot_latest_limits().ok();
    let mut login = stored_limits
        .as_ref()
        .and_then(|stored| stored.account_login.clone());
    if login.is_none() {
        login = fetch_account_login(&state.copilot_http, &hosts.api_host, pat.expose()).await?;
    }
    let Some(login) = login else {
        return Err(CopilotBillingError::Http {
            status: None,
            message: "Could not resolve the GitHub account login for billing.".to_string(),
        });
    };

    let ai_url = billing_usage_url(
        &hosts.api_host,
        &scope,
        &org,
        &login,
        "ai_credit",
        year,
        month,
        None,
    );
    let premium_url = billing_usage_url(
        &hosts.api_host,
        &scope,
        &org,
        &login,
        "premium_request",
        year,
        month,
        None,
    );
    let (ai_result, premium_result) = tokio::join!(
        fetch_billing_usage(&state.copilot_http, &ai_url, pat.expose(), &scope),
        fetch_billing_usage(&state.copilot_http, &premium_url, pat.expose(), &scope),
    );
    let ai_body = ai_result?;
    let premium_body = premium_result?;
    if ai_body.is_none() && premium_body.is_none() {
        return Err(CopilotBillingError::Http {
            status: None,
            message: "Enhanced billing is not available for this account.".to_string(),
        });
    }

    // Org budget auto-detection (personal accounts use the configured budget).
    let api_budget = if scope == "organization" {
        fetch_org_budget(&state.copilot_http, &hosts.api_host, &org, pat.expose()).await
    } else {
        None
    };
    let budget = api_budget.or(settings.copilot_monthly_budget_usd);

    let (usage, detected_sku) = merge_sku_usage(ai_body.as_ref(), premium_body.as_ref());

    if !usage.has_items {
        // Both enhanced-billing endpoints were reachable but reported no usage
        // items. This is normal for organization-managed seats: Copilot spend
        // is billed to the org, and GitHub hides org billing from non-admin
        // PATs (the org endpoints 404). Persist and return the included-quota
        // projection instead of a misleading "0 used" billing balance.
        let db_write = db.clone();
        let estimate_settings = settings.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = db_write.copilot_record_billing_success(now, None);
            crate::copilot_limits::persist_quota_estimate_sample(
                &db_write,
                &estimate_settings,
                now,
            );
        })
        .await;
        state
            .refresh
            .copilot_billing_last_refresh_at
            .store(now, Ordering::Relaxed);
        state.snapshots.mark_dirty();
        return Ok(crate::copilot_limits::quota_estimate_credit(
            &db, &settings, false,
        ));
    }

    let ai_usage = parse_sku_usage(ai_body.as_ref());
    let ai_gross = ai_usage.has_items.then_some(ai_usage.gross);
    let allowance = plan_allowance_usd(stored_limits.as_ref());
    let computed = compute_billing(&usage, ai_gross, allowance, budget);

    let scope_label = if scope == "organization" {
        format!("org:{org}")
    } else {
        "personal".to_string()
    };
    let period_key = format!("{year:04}-{month:02}");
    let sample = CopilotCreditBalanceInsert {
        is_available: true,
        source: "billing_api".to_string(),
        scope: scope_label,
        currency: "USD".to_string(),
        remaining_balance: format!("{:.2}", computed.remaining_usd),
        gross_used_usd: format!("{:.2}", usage.gross),
        included_discount_usd: format!("{:.2}", usage.discount),
        net_overage_usd: format!("{:.2}", (usage.gross - computed.pool_usd).max(0.0)),
        gross_ai_credits: computed.gross_ai_credits,
        monthly_budget_usd: budget.map(|value| format!("{:.2}", value)),
        period_key: period_key.clone(),
        sample_at: now,
    };

    let backfill_ctx = BackfillContext {
        db: db.clone(),
        api_host: hosts.api_host.clone(),
        scope: scope.clone(),
        org: org.clone(),
        login: login.clone(),
        year,
        month,
        today_day: now_dt.day(),
        allowance,
        budget,
        period_key: period_key.clone(),
    };

    let _ = tokio::task::spawn_blocking(move || -> Result<(), AppError> {
        db.copilot_insert_credit_balance(&sample)?;
        db.copilot_record_billing_success(now, detected_sku)?;
        Ok(())
    })
    .await;

    // Daily-history backfill for the BalanceChart (best effort, bounded).
    backfill_missing_days(state, &pat, &backfill_ctx).await;

    state
        .refresh
        .copilot_billing_last_refresh_at
        .store(now, Ordering::Relaxed);
    state.snapshots.mark_dirty();

    let included_portion = (computed.pool_usd - budget.unwrap_or(0.0)).max(0.0);
    Ok(Some(CopilotCreditSnapshot {
        is_available: true,
        source: "billing_api".to_string(),
        scope: scope_label_of(&scope, &org),
        currency: "USD".to_string(),
        remaining_balance_usd: computed.remaining_usd,
        pool_usd: computed.pool_usd,
        gross_used_usd: usage.gross,
        included_discount_usd: usage.discount,
        net_overage_usd: (usage.gross - computed.pool_usd).max(0.0),
        included_left_usd: computed.remaining_usd.min(included_portion).max(0.0),
        gross_ai_credits: computed.gross_ai_credits,
        monthly_budget_usd: budget,
        period_key,
        sampled_at: now,
        plan_label: stored_limits
            .as_ref()
            .and_then(|stored| stored.plan_label.clone()),
        reset_date: stored_limits.as_ref().and_then(|stored| stored.reset_date),
        token_based_billing: stored_limits
            .as_ref()
            .map(|stored| stored.token_based_billing)
            .unwrap_or(false),
    }))
}

fn scope_label_of(scope: &str, org: &str) -> String {
    if scope == "organization" {
        format!("org:{org}")
    } else {
        "personal".to_string()
    }
}

/// Everything the daily backfill needs, cloned out of the refresh context so
/// the blocking DB reads can run inside `spawn_blocking`.
struct BackfillContext {
    db: Db,
    api_host: String,
    scope: String,
    org: String,
    login: String,
    year: i32,
    month: u32,
    today_day: u32,
    allowance: f64,
    budget: Option<f64>,
    period_key: String,
}

/// Backfills missing past-day samples of the current billing month so the
/// shared `BalanceChart` immediately plots a smooth curve.
///
/// Assumption (documented per plan §4.6): `?day={D}` slices report
/// month-to-date cumulative amounts as of day D, so each persisted sample is
/// a full period-to-date sample anchored at UTC noon of that day.
async fn backfill_missing_days(state: &AppState, pat: &Secret, ctx: &BackfillContext) {
    let BackfillContext {
        db,
        api_host,
        scope,
        org,
        login,
        year,
        month,
        today_day,
        allowance,
        budget,
        period_key,
    } = ctx;

    let db_read = db.clone();
    let period_key_for_read = period_key.clone();
    let existing: BTreeSet<i64> = tokio::task::spawn_blocking(move || {
        db_read
            .copilot_credit_balance_days(&period_key_for_read)
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default()
    .into_iter()
    .collect();

    let mut missing: Vec<i64> = (1..i64::from(*today_day))
        .filter(|day| !existing.contains(day))
        .collect();
    if missing.len() > MAX_BACKFILL_DAYS {
        let start = missing.len() - MAX_BACKFILL_DAYS;
        missing = missing[start..].to_vec();
    }

    let mut samples: Vec<CopilotCreditBalanceInsert> = Vec::new();
    for day in missing {
        let day = day as u32;
        let ai_url = billing_usage_url(
            api_host,
            scope,
            org,
            login,
            "ai_credit",
            *year,
            *month,
            Some(day),
        );
        let premium_url = billing_usage_url(
            api_host,
            scope,
            org,
            login,
            "premium_request",
            *year,
            *month,
            Some(day),
        );
        let (ai_result, premium_result) = tokio::join!(
            fetch_billing_usage(&state.copilot_http, &ai_url, pat.expose(), scope),
            fetch_billing_usage(&state.copilot_http, &premium_url, pat.expose(), scope),
        );
        let Ok(Some(ai_body)) = ai_result else {
            continue;
        };
        let Ok(Some(premium_body)) = premium_result else {
            continue;
        };

        let (usage, _) = merge_sku_usage(Some(&ai_body), Some(&premium_body));
        let ai_usage = parse_sku_usage(Some(&ai_body));
        let ai_gross = ai_usage.has_items.then_some(ai_usage.gross);
        let computed = compute_billing(&usage, ai_gross, *allowance, *budget);
        let sample_at = chrono::Utc
            .with_ymd_and_hms(*year, *month, day, 12, 0, 0)
            .single()
            .map(|datetime| datetime.timestamp())
            .unwrap_or_else(|| chrono::Utc::now().timestamp());

        samples.push(CopilotCreditBalanceInsert {
            is_available: true,
            source: "billing_api".to_string(),
            scope: scope_label_of(scope, org),
            currency: "USD".to_string(),
            remaining_balance: format!("{:.2}", computed.remaining_usd),
            gross_used_usd: format!("{:.2}", usage.gross),
            included_discount_usd: format!("{:.2}", usage.discount),
            net_overage_usd: format!("{:.2}", (usage.gross - computed.pool_usd).max(0.0)),
            gross_ai_credits: computed.gross_ai_credits,
            monthly_budget_usd: budget.map(|value| format!("{:.2}", value)),
            period_key: period_key.clone(),
            sample_at,
        });
    }

    if samples.is_empty() {
        return;
    }
    let db_write = db.clone();
    let _ = tokio::task::spawn_blocking(move || {
        for sample in &samples {
            let _ = db_write.copilot_insert_credit_balance(sample);
        }
    })
    .await;
}

/// Builds the `CopilotCreditSnapshot` for the dashboard from the latest
/// persisted billing sample. Returns `None` when no sample exists yet.
pub fn billing_credit_snapshot(db: &Db) -> Option<CopilotCreditSnapshot> {
    let row = db
        .copilot_latest_credit_balance()
        .ok()
        .flatten()
        .filter(|row| row.is_available)?;
    let stored = db.copilot_latest_limits().ok();

    let parse = |text: &str| text.trim().parse::<f64>().unwrap_or(0.0);
    let remaining = parse(&row.remaining_balance);
    let gross = parse(&row.gross_used_usd);
    let budget = row
        .monthly_budget_usd
        .as_deref()
        .and_then(|text| text.trim().parse::<f64>().ok())
        .filter(|value| *value >= 0.0);

    let pool = remaining + gross;
    let included_portion = (pool - budget.unwrap_or(0.0)).max(0.0);
    Some(CopilotCreditSnapshot {
        is_available: true,
        source: row.source.clone(),
        scope: row.scope.clone(),
        currency: row.currency.clone(),
        remaining_balance_usd: remaining,
        pool_usd: pool,
        gross_used_usd: gross,
        included_discount_usd: parse(&row.included_discount_usd),
        net_overage_usd: parse(&row.net_overage_usd),
        included_left_usd: remaining.min(included_portion).max(0.0),
        gross_ai_credits: row.gross_ai_credits,
        monthly_budget_usd: budget,
        period_key: row.period_key.clone(),
        sampled_at: row.sample_at,
        plan_label: stored.as_ref().and_then(|stored| stored.plan_label.clone()),
        reset_date: stored.as_ref().and_then(|stored| stored.reset_date),
        token_based_billing: stored
            .map(|stored| stored.token_based_billing)
            .unwrap_or(false),
    })
}

/// Runs a single throttled billing check during a manual `refresh_core`.
/// Returns the user-facing error when the poll failed (None on success or
/// when billing is not configured).
pub async fn refresh_core_step(state: &AppState) -> Option<String> {
    let settings = state.settings();
    if !settings.copilot_enabled || !state.has_copilot_billing_pat() {
        return None;
    }
    let now = chrono::Utc::now().timestamp();
    let last = state
        .refresh
        .copilot_billing_last_refresh_at
        .load(Ordering::Relaxed);
    if now - last < 30 {
        return None;
    }
    match refresh_billing_once(state).await {
        Ok(_) => None,
        Err(err) => {
            let msg = err.user_message();
            let db = state.db.clone();
            let msg_clone = msg.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = db.copilot_record_billing_error(&msg_clone, now);
            })
            .await;
            state.snapshots.mark_dirty();
            Some(msg)
        }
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
                .copilot_billing_poll_interval_secs
                .clamp(60, 86_400);
            let enabled = settings.copilot_enabled && state.has_copilot_billing_pat();

            if enabled && !reschedule_only {
                match refresh_billing_once(&state).await {
                    Ok(_) => {
                        backoff_secs = None;
                    }
                    Err(err) => {
                        let msg = err.user_message();
                        let now = chrono::Utc::now().timestamp();
                        let db = state.db.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = db.copilot_record_billing_error(&msg, now);
                        })
                        .await;
                        state.snapshots.mark_dirty();

                        backoff_secs = match err {
                            CopilotBillingError::RateLimited {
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

pub fn build_billing_status(
    db: &Db,
    settings: &Settings,
    configured: bool,
) -> CopilotBillingStatus {
    let sync = db.copilot_billing_sync_status().unwrap_or_default();
    let credit = if configured {
        billing_credit_snapshot(db)
    } else {
        None
    };
    CopilotBillingStatus {
        configured,
        scope: if settings.copilot_billing_scope == "organization" {
            "organization".to_string()
        } else {
            "personal".to_string()
        },
        org: (!settings.copilot_billing_org.is_empty())
            .then(|| settings.copilot_billing_org.clone()),
        is_available: sync.last_error.is_none() && sync.last_success_at.is_some(),
        credit,
        last_success_at: sync.last_success_at,
        last_error: sync.last_error,
        last_error_at: sync.last_error_at,
        detected_sku: sync.detected_sku,
        poll_interval_secs: settings
            .copilot_billing_poll_interval_secs
            .clamp(60, 86_400),
        monthly_budget_usd: settings.copilot_monthly_budget_usd,
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::CopilotLimitWindowStored;
    use serde_json::json;

    fn limits_with_premium(entitlement: i64) -> CopilotLimitsStored {
        CopilotLimitsStored {
            windows: vec![CopilotLimitWindowStored {
                window_id: "premium_interactions".to_string(),
                window_kind: "premium_interactions".to_string(),
                label: "Premium requests".to_string(),
                sort_order: 0,
                window_secs: 2_592_000,
                used_percent: 25.0,
                entitlement: Some(entitlement),
                remaining: Some(entitlement / 4),
                unlimited: false,
                resets_at: None,
                source: "keychain_oauth".to_string(),
                status: "ok".to_string(),
                sampled_at: 0,
            }],
            plan_label: Some("Copilot Pro".to_string()),
            account_login: Some("octo".to_string()),
            enterprise_host: None,
            token_based_billing: false,
            credential_source: Some("keychain_oauth".to_string()),
            reset_date: None,
            last_success_at: Some(100),
            last_error: None,
            last_error_at: None,
        }
    }

    #[test]
    fn merge_sku_usage_combines_skus_and_classifies_type() {
        // Mixed: both SKUs report items.
        let ai = json!({"items": [
            {"grossAmount": 5.0, "discountAmount": 5.0, "netAmount": 0.0},
            {"grossAmount": "2.50", "discountAmount": "0.00", "netAmount": "2.50"}
        ]});
        let premium = json!({"lineItems": [
            {"grossAmount": 1.20, "discountAmount": 0.0, "netAmount": 1.20}
        ]});
        let (merged, sku) = merge_sku_usage(Some(&ai), Some(&premium));
        assert_eq!(sku, Some("mixed"));
        assert!((merged.gross - 8.70).abs() < 1e-9);
        assert!((merged.discount - 5.0).abs() < 1e-9);
        assert!((merged.net - 3.70).abs() < 1e-9);

        // AI-only with string-encoded amounts.
        let (merged, sku) = merge_sku_usage(Some(&ai), None);
        assert_eq!(sku, Some("ai_credits"));
        assert!((merged.gross - 7.50).abs() < 1e-9);

        // Premium-only.
        let (merged, sku) = merge_sku_usage(None, Some(&premium));
        assert_eq!(sku, Some("premium_requests"));
        assert!((merged.gross - 1.20).abs() < 1e-9);

        // Neither reports items.
        let (merged, sku) = merge_sku_usage(None, None);
        assert_eq!(sku, None);
        assert!(!merged.has_items);
        assert_eq!(merged.gross, 0.0);

        // Empty arrays are not "items present".
        let empty = json!({"items": []});
        let (merged, sku) = merge_sku_usage(Some(&empty), Some(&empty));
        assert_eq!(sku, None);
        assert!(!merged.has_items);
    }

    #[test]
    fn compute_billing_pool_uses_max_of_discount_and_allowance_plus_budget() {
        let usage = ParsedSkuUsage {
            gross: 10.0,
            discount: 4.0,
            net: 6.0,
            has_items: true,
        };

        // Allowance ($12) dominates the reported discount ($4).
        let computed = compute_billing(&usage, None, 12.0, None);
        assert!((computed.pool_usd - 12.0).abs() < 1e-9);
        assert!((computed.remaining_usd - 2.0).abs() < 1e-9);
        assert_eq!(computed.gross_ai_credits, None);

        // Budget extends the pool; remaining may go negative (paid overage).
        let computed = compute_billing(&usage, None, 12.0, Some(5.0));
        assert!((computed.pool_usd - 17.0).abs() < 1e-9);
        let over = compute_billing(
            &ParsedSkuUsage {
                gross: 20.0,
                ..ParsedSkuUsage::default()
            },
            None,
            12.0,
            Some(5.0),
        );
        assert!((over.remaining_usd - (-3.0)).abs() < 1e-9);

        // AI credits convert gross at $0.01 per credit.
        let computed = compute_billing(&usage, Some(3.50), 0.0, None);
        assert_eq!(computed.gross_ai_credits, Some(350.0));
    }

    #[test]
    fn plan_allowance_projects_premium_entitlement_at_one_cent() {
        // Pro: 300 premium requests ≈ $3.
        let pro = limits_with_premium(300);
        assert!((plan_allowance_usd(Some(&pro)) - 3.0).abs() < 1e-9);
        // Pro+: 1500 ≈ $15.
        let pro_plus = limits_with_premium(1500);
        assert!((plan_allowance_usd(Some(&pro_plus)) - 15.0).abs() < 1e-9);
        // No limits state / no premium window → 0.
        assert_eq!(plan_allowance_usd(None), 0.0);
        assert_eq!(plan_allowance_usd(Some(&limits_with_premium(0))), 0.0);
    }

    #[test]
    fn diagnose_403_distinguishes_classic_org_and_generic_tokens() {
        let classic = diagnose_403("personal", "ghp_abc123");
        assert!(classic.contains("Fine-grained PAT"));
        assert!(classic.contains("PAT Setup Guide"));

        let org = diagnose_403("organization", "github_pat_xyz");
        assert!(org.contains("Org Admin token"));
        assert!(org.contains("SAML SSO"));

        let generic = diagnose_403("personal", "github_pat_xyz");
        assert!(generic.contains("403 Forbidden"));

        // The token value itself never appears in the diagnostic.
        assert!(!classic.contains("abc123"));
        assert!(!org.contains("xyz"));
    }

    #[test]
    fn billing_usage_url_builds_personal_and_org_and_daily_urls() {
        let personal = billing_usage_url(
            "api.github.com",
            "personal",
            "",
            "octo",
            "ai_credit",
            2026,
            12,
            None,
        );
        assert_eq!(
            personal,
            "https://api.github.com/users/octo/settings/billing/ai_credit/usage?year=2026&month=12"
        );

        let org = billing_usage_url(
            "api.github.com",
            "organization",
            "acme",
            "octo",
            "premium_request",
            2026,
            12,
            None,
        );
        assert_eq!(
            org,
            "https://api.github.com/organizations/acme/settings/billing/premium_request/usage?year=2026&month=12&user=octo"
        );

        let daily = billing_usage_url(
            "api.github.com",
            "personal",
            "",
            "octo",
            "ai_credit",
            2026,
            12,
            Some(5),
        );
        assert!(daily.ends_with("&day=5"));
    }

    #[test]
    fn billing_credit_snapshot_maps_latest_row_and_limits_state() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let db = crate::db::Db::open(&dir.path().join("test.db")).expect("db");

        // No rows yet → None.
        assert!(billing_credit_snapshot(&db).is_none());

        db.copilot_insert_credit_balance(&CopilotCreditBalanceInsert {
            is_available: true,
            source: "billing_api".to_string(),
            scope: "personal".to_string(),
            currency: "USD".to_string(),
            remaining_balance: "7.00".to_string(),
            gross_used_usd: "5.00".to_string(),
            included_discount_usd: "12.00".to_string(),
            net_overage_usd: "0.00".to_string(),
            gross_ai_credits: Some(350.0),
            monthly_budget_usd: Some("5.00".to_string()),
            period_key: "2026-12".to_string(),
            sample_at: 1_765_000_000,
        })
        .expect("insert balance");

        let snapshot = billing_credit_snapshot(&db).expect("snapshot");
        assert!(snapshot.is_available);
        assert_eq!(snapshot.source, "billing_api");
        assert!((snapshot.remaining_balance_usd - 7.0).abs() < 1e-9);
        // pool = remaining + gross = 12; included portion = pool - budget = 7.
        assert!((snapshot.pool_usd - 12.0).abs() < 1e-9);
        assert!((snapshot.included_left_usd - 7.0).abs() < 1e-9);
        assert_eq!(snapshot.gross_ai_credits, Some(350.0));
        assert_eq!(snapshot.monthly_budget_usd, Some(5.0));
        assert_eq!(snapshot.period_key, "2026-12");
        assert_eq!(snapshot.sampled_at, 1_765_000_000);
    }

    #[test]
    fn copilot_credit_balance_history_maps_to_balance_snapshots() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let db = crate::db::Db::open(&dir.path().join("test.db")).expect("db");

        for (sample_at, remaining, gross) in [
            (1_764_900_000i64, "9.00", "3.00"),
            (1_765_000_000i64, "7.00", "5.00"),
        ] {
            db.copilot_insert_credit_balance(&CopilotCreditBalanceInsert {
                is_available: true,
                source: "billing_api".to_string(),
                scope: "personal".to_string(),
                currency: "USD".to_string(),
                remaining_balance: remaining.to_string(),
                gross_used_usd: gross.to_string(),
                included_discount_usd: "12.00".to_string(),
                net_overage_usd: "0.00".to_string(),
                gross_ai_credits: None,
                monthly_budget_usd: None,
                period_key: "2026-12".to_string(),
                sample_at,
            })
            .expect("insert");
        }

        let history = db
            .copilot_credit_balance_history(0, 2_000_000_000)
            .expect("history");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].total_balance, "9.00");
        assert_eq!(history[1].total_balance, "7.00");
        // peak = remaining + gross per sample.
        assert_eq!(history[0].peak_balance.as_deref(), Some("12.00"));
        assert_eq!(history[1].peak_balance.as_deref(), Some("12.00"));
        assert_eq!(history[0].granted_balance.as_deref(), Some("12.00"));
        assert_eq!(history[0].created_at, 1_764_900_000);

        // Out-of-range window returns nothing.
        let empty = db
            .copilot_credit_balance_history(1_764_950_000, 1_764_990_000)
            .expect("history");
        assert!(empty.is_empty());
    }

    #[test]
    fn billing_sync_status_round_trips_success_and_error() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let db = crate::db::Db::open(&dir.path().join("test.db")).expect("db");

        let status = db.copilot_billing_sync_status().expect("status");
        assert_eq!(status.last_success_at, None);
        assert_eq!(status.detected_sku, None);

        db.copilot_record_billing_success(1_765_000_000, Some("mixed"))
            .expect("success");
        let status = db.copilot_billing_sync_status().expect("status");
        assert_eq!(status.last_success_at, Some(1_765_000_000));
        assert_eq!(status.detected_sku.as_deref(), Some("mixed"));
        assert_eq!(status.last_error, None);

        db.copilot_record_billing_error("boom", 1_765_000_060)
            .expect("error");
        let status = db.copilot_billing_sync_status().expect("status");
        assert_eq!(status.last_error.as_deref(), Some("boom"));
        assert_eq!(status.last_error_at, Some(1_765_000_060));
        // detected_sku survives a later error via COALESCE on success only;
        // errors never clear it.
        assert_eq!(status.detected_sku.as_deref(), Some("mixed"));

        // A later success clears the error and keeps the SKU.
        db.copilot_record_billing_success(1_765_000_120, None)
            .expect("success");
        let status = db.copilot_billing_sync_status().expect("status");
        assert_eq!(status.last_error, None);
        assert_eq!(status.last_success_at, Some(1_765_000_120));
        assert_eq!(status.detected_sku.as_deref(), Some("mixed"));
    }

    #[test]
    fn empty_usage_items_from_the_live_api_report_no_usage() {
        // Exact shape returned for organization-managed seats: the enhanced
        // billing endpoints are reachable but carry an empty `usageItems`.
        let body = json!({
            "timePeriod": { "year": 2026, "month": 12 },
            "user": "octocat",
            "usageItems": []
        });
        let parsed = parse_sku_usage(Some(&body));
        assert!(!parsed.has_items);
        assert_eq!(parsed.gross, 0.0);
        assert_eq!(parsed.discount, 0.0);
        let (merged, sku) = merge_sku_usage(Some(&body), Some(&body));
        assert!(!merged.has_items);
        assert_eq!(sku, None);
    }
}
