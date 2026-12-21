//! Mistral billing poller: one coordinated refresh cycle across the
//! Standard API, Enterprise Admin API, and Admin web Cookie lanes
//! (implementation plan §4.4).
//!
//! Lanes run concurrently (Standard + Admin via `tokio::join!`; the Cookie
//! fallbacks follow, since they depend on whether the Standard lane already
//! populated `api_budget`/`vibe_budget`). Any lane with usable data makes the
//! poll succeed: one combined `mistral_balances` row, upserted limit windows +
//! samples, limits state, and billing sync success are persisted together.
//! Only when every configured lane fails is the failure classified
//! (401/403 → auth rejected, 429 → rate limited, else first actionable
//! HTTP/network error), recorded, and returned as a non-fatal error string.
//!
//! Security invariants: the Standard lane uses `Authorization: Bearer` with
//! `redirect::Policy::none()` (OIDC-bearer safety), the Cookie lane uses a
//! browser `User-Agent` + `redirect::Policy::none()` + 15 s timeout, and no
//! secret value or auth-bearing response body is ever logged.

use std::sync::atomic::Ordering;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::Value;

use crate::{
    mistral::{credentials, credentials::StandardCredential},
    mistral_limits::{self, BudgetInfo, Credits, LaneError, MergeError, SpendingPayload},
    models::{MistralBalanceSnapshot, MistralLimitsState},
    secrets::{self, MistralCookie, Secret},
    state::AppState,
};

/// Cloudflare rejects non-browser client signatures with Error 1010.
const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const CREDITS_URL: &str = "https://admin.mistral.ai/api/billing/credits";
const SUBSCRIPTION_URL: &str = "https://admin.mistral.ai/subscription";
/// tRPC v10 batch call with a null input payload.
const TRPC_URL: &str = "https://console.mistral.ai/api-ui/trpc/billing.vibeUsage?batch=1&input=%7B%220%22%3A%7B%22json%22%3Anull%7D%7D";

/// Manual-refresh dedup window (seconds), mirroring `openrouter::refresh_core_step`.
/// The timestamp lives in `RefreshCoordinator::mistral_last_refresh_at`.
const REFRESH_DEDUP_SECS: i64 = 2;

// ============================================================================
// HTTP clients (module-level singletons; hoisting these into AppState was
// deferred so the lane code stays untouched)
// ============================================================================

/// Standard + Admin API lanes. `redirect::Policy::none()` is mandatory so an
/// OIDC bearer token is never followed across hosts.
fn api_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(15))
                .build()
                .map_err(|err| format!("Could not create the Mistral API HTTP client: {err}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// Cookie lane: browser `User-Agent`, `redirect::Policy::none()`, 15 s timeout.
fn cookie_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(15))
                .user_agent(BROWSER_USER_AGENT)
                .build()
                .map_err(|err| format!("Could not create the Mistral cookie HTTP client: {err}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

// ============================================================================
// Lane outcomes + typed lane payloads
// ============================================================================

/// One lane's result: usable data, a classified failure, or neither (lane not
/// configured). `data.is_some() || error.is_some()` is the invariant for
/// configured lanes.
#[derive(Debug, Clone)]
pub struct LaneOutcome<T> {
    pub data: Option<T>,
    pub error: Option<LaneError>,
}

impl<T> LaneOutcome<T> {
    fn not_configured() -> Self {
        Self {
            data: None,
            error: None,
        }
    }
    fn ok(data: T) -> Self {
        Self {
            data: Some(data),
            error: None,
        }
    }
    fn err(error: LaneError) -> Self {
        Self {
            data: None,
            error: Some(error),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct StandardData {
    pub plan: mistral_limits::PlanInfo,
    pub identity: mistral_limits::Identity,
    pub budget: Option<mistral_limits::BudgetPayload>,
    /// `Some` when the Standard lane produced a `vibe_budget` (mapped or
    /// synthesized windows); `None` leaves stored windows untouched.
    pub windows: Option<Vec<crate::models::MistralLimitWindowStored>>,
    pub spending: SpendingPayload,
    /// True when `api_budget` or `vibe_budget` was populated — gates the
    /// Cookie-lane budget fallbacks.
    pub populated: bool,
}

#[derive(Debug, Clone, Default)]
pub struct AdminData {
    pub cap: Option<mistral_limits::AdminCap>,
    pub rps: Option<i64>,
    pub rate_limits_json: Option<String>,
    pub seat_summary_json: Option<String>,
    pub org_limits: Option<Value>,
}

#[derive(Debug, Clone, Default)]
pub struct CookieData {
    pub credits: Option<Credits>,
    pub api_budget: Option<BudgetInfo>,
    pub vibe_budget: Option<BudgetInfo>,
    pub windows: Option<Vec<crate::models::MistralLimitWindowStored>>,
}

// ============================================================================
// Fetchers
// ============================================================================

/// One authenticated API GET (Standard `Authorization: Bearer` / Admin
/// `x-api-key`). Non-2xx responses become classified [`LaneError`]s; a 2xx
/// with an unparseable body is [`LaneError::Empty`]. Never logs the body.
async fn get_api_json(
    client: &reqwest::Client,
    url: &str,
    auth_header: (&'static str, String),
    extra_headers: &[(String, String)],
) -> Result<Value, LaneError> {
    let mut request = client
        .get(url)
        .header(auth_header.0, auth_header.1)
        .header(reqwest::header::ACCEPT, "application/json");
    for (name, value) in extra_headers {
        request = request.header(name.as_str(), value.as_str());
    }
    let response = request.send().await.map_err(|err| {
        tracing::debug!(error = %err, "Mistral API request failed");
        LaneError::Network
    })?;
    let status = response.status().as_u16();
    let body = response.text().await.unwrap_or_default();
    match mistral_limits::classify_api_status(status) {
        Some(error) => {
            tracing::debug!(
                status,
                kind = error.kind_label(),
                "Mistral API endpoint rejected the request"
            );
            Err(error)
        }
        None => serde_json::from_str::<Value>(&body).map_err(|_| {
            tracing::debug!(status, "Mistral API endpoint returned an unparseable body");
            LaneError::Empty
        }),
    }
}

/// One cookie-lane GET. Applies the cookie classification rules: 3xx →
/// Unauthorized (expired cookie), `cf-mitigated: challenge` → Challenge,
/// 429 → RateLimited. Returns the response text for the caller to parse.
async fn get_cookie_text(
    client: &reqwest::Client,
    url: &str,
    cookie_header: &str,
    accept: &str,
    csrf: Option<&str>,
) -> Result<String, LaneError> {
    let mut request = client
        .get(url)
        .header(reqwest::header::COOKIE, cookie_header)
        .header(reqwest::header::ACCEPT, accept);
    if let Some(csrf) = csrf {
        request = request.header("X-CSRFTOKEN", csrf);
    }
    let response = request.send().await.map_err(|err| {
        tracing::debug!(error = %err, "Mistral cookie request failed");
        LaneError::Network
    })?;
    let status = response.status().as_u16();
    let cf_challenge = response
        .headers()
        .get("cf-mitigated")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("challenge"));
    let body = response.text().await.unwrap_or_default();
    match mistral_limits::classify_cookie_status(status, cf_challenge) {
        Some(error) => {
            tracing::debug!(
                status,
                kind = error.kind_label(),
                "Mistral cookie endpoint rejected the request"
            );
            Err(error)
        }
        None => Ok(body),
    }
}

async fn get_cookie_json(
    client: &reqwest::Client,
    url: &str,
    cookie: &MistralCookie,
) -> Result<Value, LaneError> {
    get_cookie_text(
        client,
        url,
        &cookie.header_value(),
        "application/json",
        cookie.csrftoken(),
    )
    .await
    .and_then(|body| {
        serde_json::from_str::<Value>(&body).map_err(|_| {
            tracing::debug!("Mistral cookie endpoint returned an unparseable body");
            LaneError::Empty
        })
    })
}

/// The `console.mistral.ai` forwarding headers: ONLY `ory_session_*` +
/// `csrftoken` pairs (plan §2.2), plus the `X-CSRFTOKEN` header.
pub fn console_request_headers(cookie: &MistralCookie) -> (String, Option<String>) {
    (
        cookie.console_header_value(),
        cookie.csrftoken().map(str::to_string),
    )
}

/// Standard API lane: `/v1/billing/subscription`, `/v1/billing/budget`,
/// `/v1/billing/spending-limits/me` concurrently; `/v1/whoami` is
/// best-effort identity enrichment whose failure never fails the poll.
async fn fetch_standard_lane(
    client: &reqwest::Client,
    base: &str,
    standard: Option<&StandardCredential>,
    now: i64,
) -> LaneOutcome<StandardData> {
    let Some(standard) = standard else {
        return LaneOutcome::not_configured();
    };
    let auth = (
        "Authorization",
        format!("Bearer {}", standard.value.expose()),
    );

    let subscription_url = format!("{base}/v1/billing/subscription");
    let budget_url = format!("{base}/v1/billing/budget");
    let spending_url = format!("{base}/v1/billing/spending-limits/me");
    let whoami_url = format!("{base}/v1/whoami");
    let extra = &standard.extra_headers;
    let (subscription, budget, spending, whoami) = tokio::join!(
        get_api_json(client, &subscription_url, clone_auth(&auth), extra),
        get_api_json(client, &budget_url, clone_auth(&auth), extra),
        get_api_json(client, &spending_url, clone_auth(&auth), extra),
        get_api_json(client, &whoami_url, clone_auth(&auth), extra),
    );
    // Capture the per-endpoint failures before the results are shadowed by
    // their parsed payloads.
    let subscription_err = subscription.as_ref().err().cloned();
    let budget_err = budget.as_ref().err().cloned();
    let spending_err = spending.as_ref().err().cloned();

    let plan = subscription
        .as_ref()
        .ok()
        .map(mistral_limits::parse_subscription)
        .unwrap_or_default();
    // Best-effort: whoami failures are dropped, never surfaced.
    let identity = whoami
        .as_ref()
        .ok()
        .map(mistral_limits::parse_whoami)
        .unwrap_or_default();
    let budget_payload = budget.as_ref().ok().map(mistral_limits::parse_budget);
    let populated = budget_payload
        .as_ref()
        .is_some_and(|payload| payload.api.is_some() || payload.vibe.is_some());
    let windows = budget
        .as_ref()
        .ok()
        .and_then(|body| body.get("vibe_budget").filter(|v| v.is_object()))
        .and_then(|v| mistral_limits::map_vibe_windows(v, "standard_api", now));
    let spending = spending
        .as_ref()
        .ok()
        .map(mistral_limits::parse_spending_limits)
        .unwrap_or_default();

    let usable = populated || spending.has_data() || plan.plan_name.is_some();
    if usable {
        return LaneOutcome::ok(StandardData {
            plan,
            identity,
            budget: budget_payload,
            windows,
            spending,
            populated,
        });
    }
    let error = subscription_err
        .or(budget_err)
        .or(spending_err)
        .unwrap_or(LaneError::Empty);
    LaneOutcome::err(error)
}

fn clone_auth(auth: &(&'static str, String)) -> (&'static str, String) {
    (auth.0, auth.1.clone())
}

/// Enterprise Admin lane: `/v1/admin/spending-cap`,
/// `/v1/admin/spending-limits?page=1&page_size=25`, `/v1/admin/rate-limit`,
/// `/v1/admin/budget/seats?page=1&page_size=25` concurrently.
async fn fetch_admin_lane(
    client: &reqwest::Client,
    base: &str,
    key: Option<&Secret>,
    _now: i64,
) -> LaneOutcome<AdminData> {
    let Some(key) = key else {
        return LaneOutcome::not_configured();
    };
    let auth = ("x-api-key", key.expose().to_string());

    let cap_url = format!("{base}/v1/admin/spending-cap");
    let limits_url = format!("{base}/v1/admin/spending-limits?page=1&page_size=25");
    let rate_url = format!("{base}/v1/admin/rate-limit");
    let seats_url = format!("{base}/v1/admin/budget/seats?page=1&page_size=25");
    let (cap, spending_limits, rate_limit, seats) = tokio::join!(
        get_api_json(client, &cap_url, clone_auth(&auth), &[]),
        get_api_json(client, &limits_url, clone_auth(&auth), &[]),
        get_api_json(client, &rate_url, clone_auth(&auth), &[]),
        get_api_json(client, &seats_url, clone_auth(&auth), &[]),
    );
    let cap_err = cap.as_ref().err().cloned();
    let limits_err = spending_limits.as_ref().err().cloned();
    let rate_err = rate_limit.as_ref().err().cloned();
    let seats_err = seats.as_ref().err().cloned();

    let cap = cap
        .as_ref()
        .ok()
        .and_then(mistral_limits::parse_spending_cap);
    let org_limits = spending_limits
        .as_ref()
        .ok()
        .filter(|value| !value.is_null())
        .cloned();
    let (rps, rate_limits_json) = rate_limit
        .as_ref()
        .ok()
        .map(mistral_limits::parse_rate_limit)
        .unwrap_or((None, None));
    let seat_summary_json = seats
        .as_ref()
        .ok()
        .and_then(mistral_limits::parse_seat_summary);

    let usable = cap.is_some()
        || rps.is_some()
        || rate_limits_json.is_some()
        || seat_summary_json.is_some()
        || org_limits.is_some();
    if usable {
        return LaneOutcome::ok(AdminData {
            cap,
            rps,
            rate_limits_json,
            seat_summary_json,
            org_limits,
        });
    }
    let error = cap_err
        .or(limits_err)
        .or(rate_err)
        .or(seats_err)
        .unwrap_or(LaneError::Empty);
    LaneOutcome::err(error)
}

/// Optional Admin web Cookie lane. Always fetches
/// `admin.mistral.ai/api/billing/credits` ($0.00 and negatives are valid and
/// always persisted). Only when the Standard lane did NOT populate
/// `api_budget`/`vibe_budget`: the Next.js Flight `admin.mistral.ai/subscription`
/// scan, then the `console.mistral.ai` tRPC `billing.vibeUsage` fallback
/// (only `ory_session_*` + `csrftoken` forwarded).
async fn fetch_cookie_lane(
    client: &reqwest::Client,
    cookie: &MistralCookie,
    standard_populated: bool,
    now: i64,
) -> LaneOutcome<CookieData> {
    let mut data = CookieData::default();
    let mut error: Option<LaneError> = None;

    // Credits are always fetched — the wallet balance is the cookie lane's
    // primary payload.
    match get_cookie_json(client, CREDITS_URL, cookie).await {
        Ok(body) => data.credits = mistral_limits::parse_credits(&body),
        Err(err) => error = Some(err),
    }

    if !standard_populated {
        // Flight-record fallback for the included budgets.
        match get_cookie_text(
            client,
            SUBSCRIPTION_URL,
            &cookie.header_value(),
            "text/html",
            cookie.csrftoken(),
        )
        .await
        {
            Ok(html) => {
                let scan = mistral_limits::scan_flight_budgets(&html);
                if let Some(record) = scan.api_budget {
                    data.api_budget = mistral_limits::parse_budget_info(&record);
                }
                if let Some(record) = scan.vibe_budget {
                    data.vibe_budget = mistral_limits::parse_budget_info(&record);
                    data.windows = mistral_limits::map_vibe_windows(&record, "web_cookie", now);
                }
            }
            Err(err) => {
                if error.is_none() {
                    error = Some(err);
                }
            }
        }

        // Last resort: the console tRPC endpoint, forwarding ONLY
        // ory_session_* + csrftoken.
        if data.vibe_budget.is_none() && cookie.csrftoken().is_some() {
            let (cookie_header, csrf) = console_request_headers(cookie);
            match get_cookie_text(
                client,
                TRPC_URL,
                &cookie_header,
                "application/json",
                csrf.as_deref(),
            )
            .await
            {
                Ok(body) => {
                    if let Ok(value) = serde_json::from_str::<Value>(&body) {
                        if let Some(record) = mistral_limits::parse_trpc_vibe_usage(&value) {
                            data.vibe_budget = mistral_limits::parse_budget_info(&record);
                            data.windows =
                                mistral_limits::map_vibe_windows(&record, "console_trpc", now);
                        }
                    }
                }
                Err(err) => {
                    if error.is_none() {
                        error = Some(err);
                    }
                }
            }
        }
    }

    let usable = data.credits.is_some() || data.api_budget.is_some() || data.vibe_budget.is_some();
    if usable {
        LaneOutcome::ok(data)
    } else {
        LaneOutcome::err(error.unwrap_or(LaneError::Empty))
    }
}

// ============================================================================
// Partial-success merge (pure)
// ============================================================================

/// The combined persistence plan for one successful poll.
#[derive(Debug, Clone)]
pub struct MergePlan {
    pub balance: MistralBalanceSnapshot,
    /// `Some` → clear + upsert these windows (an empty vec is a valid "no Vibe
    /// quota plan" state); `None` → leave stored windows untouched.
    pub windows: Option<Vec<crate::models::MistralLimitWindowStored>>,
    pub state: MistralLimitsState,
}

/// Merges the lane outcomes into one combined sample. ANY lane with usable
/// data makes the poll succeed; only when all configured lanes fail is the
/// failure classified. Standard budget fields win over Cookie fallbacks;
/// Standard windows win over Cookie windows.
pub fn merge_lanes(
    standard: &LaneOutcome<StandardData>,
    admin: &LaneOutcome<AdminData>,
    cookie: &LaneOutcome<CookieData>,
    credential_source: Option<&str>,
    now: i64,
) -> Result<MergePlan, MergeError> {
    let std_usable = standard.data.is_some();
    let admin_usable = admin.data.is_some();
    let cookie_usable = cookie.data.is_some();
    if !std_usable && !admin_usable && !cookie_usable {
        let mut errors = Vec::new();
        errors.extend(standard.error.iter().cloned());
        errors.extend(admin.error.iter().cloned());
        errors.extend(cookie.error.iter().cloned());
        return Err(mistral_limits::classify_total_failure(&errors));
    }

    let std_data = standard.data.as_ref();
    let admin_data = admin.data.as_ref();
    let cookie_data = cookie.data.as_ref();

    let std_api = std_data
        .and_then(|d| d.budget.as_ref())
        .and_then(|b| b.api.as_ref());
    let std_vibe = std_data
        .and_then(|d| d.budget.as_ref())
        .and_then(|b| b.vibe.as_ref());
    let cookie_api = cookie_data.and_then(|d| d.api_budget.as_ref());
    let cookie_vibe = cookie_data.and_then(|d| d.vibe_budget.as_ref());
    let api = std_api.or(cookie_api);
    let vibe = std_vibe.or(cookie_vibe);

    let mut balance = MistralBalanceSnapshot::default();
    balance.is_available = true;
    balance.sample_at = now;
    balance.has_standard_access = std_usable;
    balance.has_admin_access = admin_usable;
    balance.has_cookie_access = cookie_usable;

    if let Some(info) = api {
        balance.api_budget_initial = Some(info.initial);
        balance.api_budget_used = Some(info.used);
        balance.api_budget_remaining = Some(info.remaining);
        balance.api_budget_used_pct = Some(info.used_pct);
        balance.api_budget_resets_at = info.resets_at;
    }
    if let Some(info) = vibe {
        balance.vibe_budget_initial = Some(info.initial);
        balance.vibe_budget_used = Some(info.used);
        balance.vibe_budget_remaining = Some(info.remaining);
        balance.vibe_budget_used_pct = Some(info.used_pct);
        balance.vibe_budget_resets_at = info.resets_at;
    }
    if let Some(credits) = cookie_data.and_then(|d| d.credits.as_ref()) {
        balance.wallet_credits_remaining = Some(credits.remaining);
        balance.wallet_currency = credits.currency.clone();
    }
    if let Some(cap) = admin_data.and_then(|d| d.cap.as_ref()) {
        balance.admin_cap_limit = cap.limit;
        balance.admin_cap_used = cap.used;
        balance.admin_cap_no_limit = cap.no_limit;
        balance.admin_cap_reached = cap.reached;
        balance.admin_cap_currency = cap.currency.clone();
        balance.admin_payment_failure = cap.payment_failure;
    }
    if let Some(admin_data) = admin_data {
        balance.admin_rps = admin_data.rps;
        balance.admin_rate_limits_json = admin_data.rate_limits_json.clone();
        balance.admin_seat_summary_json = admin_data.seat_summary_json.clone();
    }
    if let Some(plan) = std_data.map(|d| &d.plan) {
        balance.plan_name = plan.plan_name.clone();
        balance.enterprise = plan.enterprise;
        balance.payg_enabled = plan.payg_enabled;
        balance.vibe_payg_enabled = plan.vibe_payg_enabled;
    }

    let spending = std_data.map(|d| d.spending.clone()).unwrap_or_default();
    balance.spending_limits_json = mistral_limits::spending_limits_json(
        &spending,
        admin_data.and_then(|d| d.org_limits.as_ref()),
    );
    if let Some(block) = spending.blocked_api {
        balance.api_blocked_reason = block.reason;
        balance.api_blocked_message = block.message;
    }
    if let Some(block) = spending.blocked_vibe {
        balance.vibe_blocked_reason = block.reason;
        balance.vibe_blocked_message = block.message;
    }

    balance.currency = api
        .and_then(|info| info.currency.clone())
        .or_else(|| vibe.and_then(|info| info.currency.clone()))
        .or_else(|| {
            cookie_data
                .and_then(|d| d.credits.as_ref())
                .and_then(|credits| credits.currency.clone())
        })
        .or_else(|| {
            admin_data
                .and_then(|d| d.cap.as_ref())
                .and_then(|cap| cap.currency.clone())
        })
        .filter(|currency| !currency.is_empty())
        .unwrap_or_else(|| "EUR".to_string());

    let windows = std_data
        .and_then(|d| d.windows.as_ref())
        .or_else(|| cookie_data.and_then(|d| d.windows.as_ref()))
        .cloned();

    let mut state = MistralLimitsState::default();
    if let Some(plan) = std_data.map(|d| &d.plan) {
        state.plan_name = plan.plan_name.clone();
        state.enterprise = plan.enterprise;
        state.payg_enabled = plan.payg_enabled;
        state.vibe_payg_enabled = plan.vibe_payg_enabled;
    }
    if let Some(identity) = std_data.map(|d| &d.identity) {
        state.account_email = identity.email.clone();
        state.org_id = identity.org_id.clone();
        state.org_name = identity.org_name.clone();
        state.workspace_name = identity.workspace_name.clone();
    }
    state.credential_source = credential_source.map(str::to_string);

    Ok(MergePlan {
        balance,
        windows,
        state,
    })
}

// ============================================================================
// Persistence + coordinated cycle
// ============================================================================

#[derive(Debug, Clone)]
pub struct MistralCycleOutcome {
    /// True when a combined sample was persisted (any lane usable).
    pub persisted: bool,
    /// The Standard credential source used for this cycle (`credential_source`).
    pub standard_source: Option<String>,
}

/// Persists one merged plan: the combined balance row, the limit windows +
/// samples (clear + upsert when the plan carries windows), the limits state,
/// and the billing sync success. Does NOT signal the snapshot service — the
/// caller (worker today, `RefreshCoordinator` in Phase 3) marks dirty.
async fn persist_plan(state: &AppState, plan: &MergePlan, now: i64) -> Result<(), String> {
    let db = state.db.clone();
    let plan = plan.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        db.insert_mistral_balance(&plan.balance)
            .map_err(|err| err.to_string())?;
        if let Some(windows) = &plan.windows {
            db.mistral_clear_limit_windows()
                .map_err(|err| err.to_string())?;
            for window in windows {
                db.mistral_upsert_limit_window(window)
                    .map_err(|err| err.to_string())?;
                db.mistral_insert_limit_sample(window)
                    .map_err(|err| err.to_string())?;
            }
        }
        db.mistral_record_limits_success(&plan.state, now)
            .map_err(|err| err.to_string())?;
        db.mistral_record_billing_success(now)
            .map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| format!("Mistral persistence task failed: {err}"))?
}

/// Records a fully-failed poll in both sync tables (non-fatal).
async fn record_failure(state: &AppState, message: &str, now: i64) {
    let db = state.db.clone();
    let message = message.to_string();
    let _ = tokio::task::spawn_blocking(move || {
        let _ = db.mistral_record_limits_error(&message, now);
        let _ = db.mistral_record_billing_error(&message, now);
    })
    .await;
}

/// One coordinated refresh cycle across all configured lanes. Returns a
/// non-fatal error string when every configured lane failed (already recorded
/// in `mistral_billing_sync` + `mistral_limits_state`); `Ok` with
/// `persisted = false` when Mistral billing is disabled or no credential
/// exists. Never calls `mark_dirty` — the caller decides.
pub async fn run_refresh_cycle(state: &AppState) -> Result<MistralCycleOutcome, String> {
    let settings = state.settings();
    if !settings.mistral_limits_enabled {
        return Ok(MistralCycleOutcome {
            persisted: false,
            standard_source: None,
        });
    }

    // Credentials are re-read per poll (read-only discovery); keyring reads
    // are blocking, so they run off the async runtime.
    let creds = {
        let store = secrets::KeyringStore::new();
        tokio::task::spawn_blocking(move || credentials::resolve_all(&store, true))
            .await
            .map_err(|err| format!("Mistral credential read task failed: {err}"))?
    };
    let standard = creds.standard;
    let admin = creds.admin;
    let cookie = creds.cookie;
    let standard_detection = creds.standard_detection;
    let now = chrono::Utc::now().timestamp();
    if standard.is_none() && admin.is_none() && cookie.is_none() {
        // Detection-only OIDC states surface the plan's actionable hint so the
        // card explains the gap instead of showing a stale auth error.
        if let Some(detection) = standard_detection {
            let hint = if detection == "vibe_oidc_expired" {
                "Mistral Vibe sign-in token expired — open Vibe to refresh, or add an API key in Settings."
            } else {
                "Mistral Vibe sign-in is sealed on this platform — add a Mistral API key in Settings for billing polling."
            };
            record_failure(state, hint, now).await;
        }
        return Ok(MistralCycleOutcome {
            persisted: false,
            standard_source: None,
        });
    }

    let base = settings.mistral_base_url.trim_end_matches('/').to_string();
    let api = api_client()?;

    let (standard_outcome, admin_outcome) = tokio::join!(
        fetch_standard_lane(api, &base, standard.as_ref(), now),
        fetch_admin_lane(api, &base, admin.as_ref().map(|(value, _)| value), now),
    );
    let standard_populated = standard_outcome
        .data
        .as_ref()
        .is_some_and(|data| data.populated);

    let cookie_outcome = match cookie {
        Some((cookie, _)) => {
            let cookie_client = cookie_client()?;
            fetch_cookie_lane(cookie_client, &cookie, standard_populated, now).await
        }
        None => LaneOutcome::not_configured(),
    };

    let credential_source = standard
        .as_ref()
        .map(|cred| cred.source.to_string())
        .or_else(|| cookie_outcome.data.is_some().then(|| "cookie".to_string()));

    match merge_lanes(
        &standard_outcome,
        &admin_outcome,
        &cookie_outcome,
        credential_source.as_deref(),
        now,
    ) {
        Ok(plan) => {
            persist_plan(state, &plan, now).await?;
            tracing::debug!(
                persisted = true,
                standard_source = ?credential_source,
                windows = plan.windows.as_ref().map(Vec::len).unwrap_or(0),
                "Mistral billing cycle persisted"
            );
            Ok(MistralCycleOutcome {
                persisted: true,
                standard_source: credential_source,
            })
        }
        Err(error) => {
            tracing::warn!(
                kind = ?error.kind,
                "Mistral billing cycle failed on every configured lane"
            );
            record_failure(state, &error.message, now).await;
            Err(error.message)
        }
    }
}

/// The manual-refresh step used by `refresh_core`. Skipped when Mistral
/// billing is disabled; acquires the shared refresh coordinator and dedupes
/// to one poll per 2 s via `mistral_last_refresh_at`, mirroring
/// `openrouter::refresh_core_step`.
pub async fn refresh_core_step(state: &AppState) -> Option<String> {
    let _guard = state.refresh.lock.lock().await;
    let settings = state.settings();
    if !settings.mistral_limits_enabled {
        return None;
    }
    let now = chrono::Utc::now().timestamp();
    let last = state.refresh.mistral_last_refresh_at.load(Ordering::SeqCst);
    if now - last < REFRESH_DEDUP_SECS {
        return None;
    }
    state
        .refresh
        .mistral_last_refresh_at
        .store(now, Ordering::SeqCst);
    match run_refresh_cycle(state).await {
        Ok(_) => None,
        Err(message) => Some(message),
    }
}

/// Starts the periodic Mistral billing poller. The first cycle happens shortly
/// after launch; the interval comes from `settings.mistral_poll_interval_secs`
/// (clamped 60..=86_400) and settings saves wake the loop immediately. Cycles
/// only run when `mistral_limits_enabled` and at least one credential exists;
/// every cycle (success or failure) marks the snapshot dirty so error states
/// surface in the UI.
pub fn spawn_worker(state: AppState) {
    tauri::async_runtime::spawn(async move {
        let mut settings_rx = state.subscribe_settings();
        tokio::time::sleep(Duration::from_secs(3)).await;

        loop {
            let settings = state.settings();
            if settings.mistral_limits_enabled {
                let store = secrets::KeyringStore::new();
                let has_credential =
                    tokio::task::spawn_blocking(move || credentials::any_credential(&store, true))
                        .await
                        .unwrap_or(false);
                if has_credential {
                    match run_refresh_cycle(&state).await {
                        Ok(outcome) => {
                            if outcome.persisted {
                                tracing::debug!(
                                    standard_source = ?outcome.standard_source,
                                    "Mistral billing refreshed"
                                );
                            }
                        }
                        Err(message) => {
                            tracing::warn!(error = %message, "Mistral billing refresh failed");
                        }
                    }
                    state.snapshots.mark_dirty();
                }
            }

            let mut interval = settings.mistral_poll_interval_secs.clamp(60, 86_400);
            // Wake on settings saves so a changed interval/enable toggle
            // applies now instead of after the previous sleep expires.
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(interval)) => break,
                    changed = settings_rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        interval = state
                            .settings()
                            .mistral_poll_interval_secs
                            .clamp(60, 86_400);
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mistral_limits::BudgetPayload;

    fn budget_info(initial: f64, pct: f64) -> BudgetInfo {
        mistral_limits::parse_budget_info(&serde_json::json!({
            "initial_budget": initial,
            "usage_percentage": pct,
            "currency": "EUR",
        }))
        .expect("budget info")
    }

    fn standard_with_budget() -> LaneOutcome<StandardData> {
        LaneOutcome::ok(StandardData {
            populated: true,
            budget: Some(BudgetPayload {
                api: Some(budget_info(100.0, 10.0)),
                vibe: Some(budget_info(50.0, 20.0)),
            }),
            windows: Some(vec![crate::models::MistralLimitWindowStored {
                window_id: "vibe_month".to_string(),
                window_kind: "monthly".to_string(),
                scope: "vibe".to_string(),
                label: "Monthly".to_string(),
                sort_order: 2,
                window_secs: 2_592_000,
                used_percent: 20.0,
                used_amount: Some(10.0),
                limit_amount: Some(50.0),
                currency: Some("EUR".to_string()),
                counts_for: None,
                resets_at: None,
                reset_description: None,
                show_meter: true,
                source: "standard_api".to_string(),
                status: "ok".to_string(),
                sampled_at: 0,
            }]),
            ..Default::default()
        })
    }

    fn cookie_with_credits() -> LaneOutcome<CookieData> {
        LaneOutcome::ok(CookieData {
            credits: Some(
                mistral_limits::parse_credits(&serde_json::json!({
                    "wallet_amount": "25.50",
                    "currency": "EUR",
                }))
                .expect("credits"),
            ),
            ..Default::default()
        })
    }

    // -- partial-success matrix ----------------------------------------------

    #[test]
    fn merge_standard_ok_admin_fail_persists() {
        let plan = merge_lanes(
            &standard_with_budget(),
            &LaneOutcome::err(LaneError::Unauthorized),
            &LaneOutcome::not_configured(),
            Some("keychain"),
            1_799_000_000,
        )
        .expect("partial success");
        assert_eq!(plan.balance.api_budget_initial, Some(100.0));
        assert_eq!(plan.balance.vibe_budget_used, Some(10.0));
        assert!(plan.balance.has_standard_access);
        assert!(!plan.balance.has_admin_access);
        assert!(!plan.balance.has_cookie_access);
        assert_eq!(plan.balance.currency, "EUR");
        assert_eq!(plan.windows.expect("windows").len(), 1);
        assert_eq!(plan.state.credential_source.as_deref(), Some("keychain"));
    }

    #[test]
    fn merge_cookie_ok_standard_fail_persists() {
        let plan = merge_lanes(
            &LaneOutcome::err(LaneError::Unauthorized),
            &LaneOutcome::not_configured(),
            &cookie_with_credits(),
            Some("cookie"),
            1_799_000_000,
        )
        .expect("cookie-only success");
        assert_eq!(plan.balance.wallet_credits_remaining, Some(25.50));
        assert_eq!(plan.balance.wallet_currency.as_deref(), Some("EUR"));
        assert!(!plan.balance.has_standard_access);
        assert!(plan.balance.has_cookie_access);
        // No windows from a credits-only sample: stored windows stay untouched.
        assert!(plan.windows.is_none());
    }

    #[test]
    fn merge_all_fail_classifies_auth_vs_rate() {
        // 401/403 everywhere → auth rejected.
        let auth = merge_lanes(
            &LaneOutcome::err(LaneError::Unauthorized),
            &LaneOutcome::err(LaneError::Http { status: 403 }),
            &LaneOutcome::not_configured(),
            None,
            0,
        )
        .expect_err("total failure");
        assert_eq!(auth.kind, mistral_limits::MergeErrorKind::AuthRejected);
        assert!(auth.message.contains("401"));

        // Any 429 → rate limited, even mixed with auth failures.
        let rate = merge_lanes(
            &LaneOutcome::err(LaneError::Unauthorized),
            &LaneOutcome::err(LaneError::RateLimited),
            &LaneOutcome::not_configured(),
            None,
            0,
        )
        .expect_err("total failure");
        assert_eq!(rate.kind, mistral_limits::MergeErrorKind::RateLimited);

        // Mixed non-auth failures → first actionable error.
        let http = merge_lanes(
            &LaneOutcome::err(LaneError::Http { status: 503 }),
            &LaneOutcome::not_configured(),
            &LaneOutcome::not_configured(),
            None,
            0,
        )
        .expect_err("total failure");
        assert_eq!(http.kind, mistral_limits::MergeErrorKind::Other);
        assert!(http.message.contains("503"));
    }

    #[test]
    fn merge_standard_budget_wins_over_cookie_fallback() {
        let mut cookie = cookie_with_credits();
        cookie.data.as_mut().expect("cookie data").vibe_budget = Some(budget_info(999.0, 99.0));
        let plan = merge_lanes(
            &standard_with_budget(),
            &LaneOutcome::not_configured(),
            &cookie,
            Some("environment"),
            0,
        )
        .expect("success");
        assert_eq!(plan.balance.vibe_budget_initial, Some(50.0));
        // Standard windows win over any cookie windows.
        assert_eq!(plan.windows.expect("windows")[0].source, "standard_api");
    }

    #[test]
    fn merge_spending_and_blocks_flow_into_balance_and_state() {
        let mut standard = standard_with_budget();
        standard.data.as_mut().expect("data").spending =
            mistral_limits::parse_spending_limits(&serde_json::json!({
                "api_keys": [ { "name": "default" } ],
                "user": { "limits": [] },
                "blocked": { "api": { "reason": "budget_exceeded", "message": "API blocked" } },
            }));
        let plan = merge_lanes(
            &standard,
            &LaneOutcome::not_configured(),
            &LaneOutcome::not_configured(),
            None,
            0,
        )
        .expect("success");
        let spending = serde_json::from_str::<Value>(
            plan.balance
                .spending_limits_json
                .as_deref()
                .expect("spending json"),
        )
        .expect("json");
        assert!(spending.get("api_keys").is_some());
        assert_eq!(
            plan.balance.api_blocked_reason.as_deref(),
            Some("budget_exceeded")
        );
        assert_eq!(
            plan.balance.api_blocked_message.as_deref(),
            Some("API blocked")
        );
    }

    // -- cookie lane helpers ---------------------------------------------------

    #[test]
    fn cookie_console_headers_filter_ory_and_csrftoken_only() {
        let cookie = secrets::validate_mistral_cookie(
            "Cookie: session_secret=leak; ory_session_verifier=v1; csrftoken=csrf; track=x",
        )
        .expect("valid cookie");
        let (console_cookie, csrf) = console_request_headers(&cookie);
        assert_eq!(console_cookie, "ory_session_verifier=v1; csrftoken=csrf");
        assert_eq!(csrf.as_deref(), Some("csrf"));
        // The admin lane keeps the full sanitized set (no secrets logged).
        assert!(cookie.header_value().contains("session_secret=leak"));
        assert!(!console_cookie.contains("session_secret"));
        assert!(!console_cookie.contains("track="));
    }

    #[test]
    fn cookie_lane_uses_secrets_rs_validation() {
        // Invalid cookies never reach the lane: env override with control
        // characters resolves to nothing.
        assert!(credentials::resolve_cookie_with(
            Some("ory_session_x=1\u{7f}".to_string()),
            &crate::secrets::KeyringStore::new(),
        )
        .is_none());
        // A cookie without an ory_session_* pair is rejected by secrets.rs.
        assert!(credentials::resolve_cookie_with(
            Some("csrftoken=abc".to_string()),
            &crate::secrets::KeyringStore::new(),
        )
        .is_none());
    }
}
