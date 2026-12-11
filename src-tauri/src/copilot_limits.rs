//! GitHub Copilot Device Flow sign-in and `/copilot_internal/user` quota poller.
//!
//! Security invariants (mirrors `copilot_auth.rs`):
//! - Only an explicit Device-Flow sign-in is persisted, and only to the OS
//!   keychain (`secrets::store_copilot_credential`, fail-closed with read-back
//!   verification). Credentials discovered from `gh`, environment variables,
//!   or editor config stay in-memory and are never copied into storage.
//! - The Device Flow `verification_uri` returned by GitHub is validated
//!   (https + exact host match + `/login/device` path) before being opened in
//!   the browser, so a compromised or misconfigured endpoint can never
//!   redirect the user to an attacker-controlled page.
//! - Strict host isolation: every request targets the normalized host triple
//!   of the active `copilot_enterprise_host`; secrets are namespaced per host.

use std::{
    collections::BTreeSet,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use serde_json::Value;
use tauri::AppHandle;
use tauri_plugin_shell::ShellExt;

use crate::{
    copilot_auth::{
        discover_credential, resolve_copilot_hosts, CopilotHosts, COPILOT_DEVICE_CLIENT_ID,
    },
    db::Db,
    error::AppError,
    models::{
        CopilotCreditBalanceInsert, CopilotCreditSnapshot, CopilotDeviceLoginPrompt,
        CopilotDeviceLoginState, CopilotLimitWindowStored,
    },
    pacing,
    secrets::{self, KeyringStore, Secret},
    settings::Settings,
    state::AppState,
};

const DEVICE_FLOW_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";
const DEFAULT_DEVICE_CODE_TTL_SECS: i64 = 900;
const DEFAULT_DEVICE_POLL_INTERVAL_SECS: i64 = 5;
/// Projected price per premium request (1 credit = $0.01 on every GitHub
/// plan), used to build a `quota_estimate` credit snapshot when no
/// Fine-Grained billing PAT is configured (plan §4.5).
const USD_PER_PREMIUM_REQUEST: f64 = 0.01;

pub fn build_http_client() -> Result<reqwest::Client, AppError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|err| AppError::Config(format!("Could not create Copilot HTTP client: {err}")))
}

// ============================================================================
// Errors
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopilotLimitsError {
    NotFound,
    TokenExpired,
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

impl CopilotLimitsError {
    /// Status taxonomy kept in parity with the Claude/Codex pollers. The
    /// `copilot_limits_state` table persists only the error message, so this
    /// is currently consumed by tests and future diagnostics only.
    #[allow(dead_code)]
    pub fn status_str(&self) -> &'static str {
        match self {
            Self::NotFound => "not_configured",
            Self::TokenExpired => "token_expired",
            Self::RateLimited { .. } => "rate_limited",
            Self::Http { .. } => "stale",
            Self::Keychain(_) => "keychain",
        }
    }

    pub fn user_message(&self) -> String {
        match self {
            Self::NotFound => "Copilot credentials not found — sign in with GitHub.".to_string(),
            Self::TokenExpired => {
                "Your GitHub sign-in expired. Sign in again to refresh Copilot limits.".to_string()
            }
            Self::RateLimited { .. } => {
                "GitHub rate-limited the last check; retrying automatically.".to_string()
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
// Lenient JSON helpers (responses encode numbers as strings on some hosts)
// ============================================================================

fn json_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|float| float as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn json_f64(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn json_bool(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes"
        ),
        Some(Value::Number(number)) => number.as_f64().is_some_and(|float| float != 0.0),
        _ => false,
    }
}

/// Extracts a human-readable error from a GitHub/GHES JSON or form body.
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

/// Extracts a display login from an identity or quota body, covering the
/// `GET /user` shape (`login`) and the `/copilot_internal/user` shapes
/// (`login` / `user` / `user_login`, including a nested `user.login`).
fn extract_login(body: &Value) -> Option<String> {
    for key in ["login", "user", "user_login"] {
        if let Some(Value::String(text)) = body.get(key) {
            if !text.trim().is_empty() {
                return Some(text.clone());
            }
        }
    }
    if let Some(Value::Object(user)) = body.get("user") {
        if let Some(Value::String(text)) = user.get("login") {
            if !text.trim().is_empty() {
                return Some(text.clone());
            }
        }
    }
    None
}

/// Parses an OAuth response body, tolerating both JSON and
/// form-urlencoded content types (GHES builds differ).
fn parse_oauth_body(text: &str) -> Value {
    let trimmed = text.trim();
    if trimmed.starts_with('{') {
        if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
            return value;
        }
    }
    let mut map = serde_json::Map::new();
    for pair in trimmed.split('&') {
        if let Some((key, value)) = pair.split_once('=') {
            map.insert(
                key.trim().to_string(),
                Value::String(form_decode(value.trim())),
            );
        }
    }
    Value::Object(map)
}

/// Minimal `application/x-www-form-urlencoded` decoder (`+` and `%XX`).
fn form_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let decoded = std::str::from_utf8(&bytes[index + 1..index + 3])
                    .ok()
                    .and_then(|hex| u8::from_str_radix(hex, 16).ok());
                match decoded {
                    Some(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    None => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Converts a reset-date value (seconds, ms, µs, ns, RFC-3339 string, or a
/// small wrapper object) into epoch seconds.
fn extract_reset_epoch_secs(value: Option<&Value>) -> Option<i64> {
    extract_reset_depth(value, 0)
}

fn extract_reset_depth(value: Option<&Value>, depth: usize) -> Option<i64> {
    let value = value?;
    if depth > 2 {
        return None;
    }
    match value {
        Value::Object(map) => {
            for key in [
                "date",
                "reset_date",
                "quota_reset_date",
                "quota_reset_at",
                "timestamp",
                "epoch",
                "value",
                "at",
            ] {
                if let Some(epoch) = extract_reset_depth(map.get(key), depth + 1) {
                    return Some(epoch);
                }
            }
            None
        }
        _ => crate::copilot::parser::as_epoch_ms(value).map(|millis| millis / 1000),
    }
}

// ============================================================================
// Quota parsing
// ============================================================================

struct ParsedQuotas {
    windows: Vec<CopilotLimitWindowStored>,
    plan: Option<String>,
    login: Option<String>,
    token_based_billing: bool,
    reset_date: Option<i64>,
}

/// Pure parse of a `/copilot_internal/user` response into the storage shapes
/// used by the quota poller. Handles the paid `quota_snapshots` map, the
/// free-tier `monthly_quotas` / `limited_user_quotas` maps, and arbitrary
/// dynamic quota keys.
fn parse_quota_response(body: &Value, now: i64) -> ParsedQuotas {
    let plan = ["copilot_plan", "plan"]
        .iter()
        .find_map(|key| body.get(*key))
        .and_then(Value::as_str)
        .map(str::to_string);
    let login = ["login", "user", "user_login"]
        .iter()
        .find_map(|key| body.get(*key))
        .and_then(Value::as_str)
        .map(str::to_string);
    let token_based_billing = json_bool(body.get("token_based_billing"));

    // `/copilot_internal/user` reports the monthly reset as a bare UTC date
    // (`quota_reset_date`) plus a full RFC-3339 stamp (`quota_reset_date_utc`).
    // Prefer the full stamp, then the older fields, then the bare date.
    let shared_reset = extract_reset_epoch_secs(body.get("quota_reset_date_utc"))
        .or_else(|| extract_reset_epoch_secs(body.get("limited_user_reset_date")))
        .or_else(|| extract_reset_epoch_secs(body.get("quota_reset_date")));

    let mut entries: Vec<(String, Value)> = Vec::new();
    let mut seen = BTreeSet::new();
    for key in [
        "quota_snapshots",
        "quota_snapshot",
        "monthly_quotas",
        "limited_user_quotas",
    ] {
        if let Some(Value::Object(map)) = body.get(key) {
            for (name, entry) in map {
                if seen.insert(name.clone()) {
                    entries.push((name.clone(), entry.clone()));
                }
            }
        }
    }

    // Premium first, chat second, then everything else alphabetically so the
    // dashboard ordering stays stable across polls.
    entries.sort_by(|a, b| {
        quota_sort_rank(&a.0)
            .cmp(&quota_sort_rank(&b.0))
            .then_with(|| a.0.cmp(&b.0))
    });

    let mut windows = Vec::new();
    let mut reset_candidates = Vec::new();
    for (index, (name, entry)) in entries.iter().enumerate() {
        // Some plans carry an explicit per-window reset (`quota_reset_at`),
        // which is `0` when unused and then falls back to the shared date.
        let resets_at = extract_reset_epoch_secs(entry.get("quota_reset_at"))
            .or_else(|| extract_reset_epoch_secs(entry.get("quota_reset_date")))
            .or(shared_reset)
            .unwrap_or(now + pacing::THIRTY_DAY_SECS);
        reset_candidates.push(resets_at);
        windows.push(CopilotLimitWindowStored {
            window_id: name.clone(),
            window_kind: name.clone(),
            label: quota_label(name),
            sort_order: index as i64,
            window_secs: pacing::THIRTY_DAY_SECS,
            used_percent: compute_used_percent(entry),
            entitlement: json_i64(entry.get("entitlement")),
            remaining: json_i64(entry.get("remaining")),
            unlimited: json_bool(entry.get("unlimited")),
            resets_at: Some(resets_at),
            source: "copilot_internal".to_string(),
            status: "ok".to_string(),
            sampled_at: now,
        });
    }

    let reset_date = reset_candidates.into_iter().min().or(shared_reset);

    ParsedQuotas {
        windows,
        plan,
        login,
        token_based_billing,
        reset_date,
    }
}

fn quota_sort_rank(key: &str) -> u8 {
    if key.eq_ignore_ascii_case("premium_interactions") {
        0
    } else if key.eq_ignore_ascii_case("chat") {
        1
    } else {
        2
    }
}

fn quota_label(key: &str) -> String {
    match key {
        "premium_interactions" => "Premium requests".to_string(),
        "chat" => "Chat".to_string(),
        _ => humanize_quota_key(key),
    }
}

fn humanize_quota_key(key: &str) -> String {
    key.split(['_', '-', ' '])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut result = String::new();
            if let Some(first) = word.chars().next() {
                result.push(first.to_ascii_uppercase());
                result.push_str(&word[first.len_utf8()..].to_ascii_lowercase());
            }
            result
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn compute_used_percent(entry: &Value) -> f64 {
    if let Some(percent_remaining) = json_f64(entry.get("percent_remaining")) {
        return (100.0 - percent_remaining).clamp(0.0, 100.0);
    }
    if let (Some(entitlement), Some(remaining)) = (
        json_i64(entry.get("entitlement")),
        json_i64(entry.get("remaining")),
    ) {
        if entitlement > 0 {
            let used = entitlement.saturating_sub(remaining.max(0));
            return ((used as f64 / entitlement as f64) * 100.0).clamp(0.0, 100.0);
        }
    }
    0.0
}

// ============================================================================
// Device Flow sign-in
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceLoginStatus {
    Waiting,
    Pending,
    SlowDown,
    Success,
    Expired,
    Cancelled,
    Error(String),
}

impl DeviceLoginStatus {
    fn as_state_str(&self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Pending => "pending",
            Self::SlowDown => "slow_down",
            Self::Success => "success",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
            Self::Error(_) => "error",
        }
    }

    fn is_active(&self) -> bool {
        matches!(self, Self::Waiting | Self::Pending | Self::SlowDown)
    }
}

/// In-memory Device Flow session. Never serialized; it lives only until the
/// browser round-trip completes (or the app exits).
pub struct DeviceLoginSession {
    pub prompt: CopilotDeviceLoginPrompt,
    pub hosts: CopilotHosts,
    pub started_at: i64,
    pub expires_in: i64,
    pub cancel: Arc<AtomicBool>,
    pub status: DeviceLoginStatus,
    pub account_login: Option<String>,
}

impl DeviceLoginSession {
    fn to_state(&self) -> CopilotDeviceLoginState {
        CopilotDeviceLoginState {
            status: self.status.as_state_str().to_string(),
            prompt: Some(self.prompt.clone()),
            account_login: self.account_login.clone(),
            error: match &self.status {
                DeviceLoginStatus::Error(message) => Some(message.clone()),
                _ => None,
            },
        }
    }
}

/// Starts a GitHub Device Flow sign-in for the active host. Opens the
/// validated verification page in the default browser and spawns the
/// background token poll. Idempotent: an in-flight session returns its
/// existing prompt instead of minting a second device code.
pub async fn start_device_login(
    state: &AppState,
    app: &AppHandle,
    enterprise_host: Option<String>,
) -> Result<CopilotDeviceLoginPrompt, AppError> {
    {
        let session_slot = state.copilot_device_login_session();
        let guard = session_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(session) = guard.as_ref().filter(|session| session.status.is_active()) {
            return Ok(session.prompt.clone());
        }
    }

    let settings = state.settings();
    let configured_host = enterprise_host
        .as_deref()
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let host = settings.copilot_enterprise_host.trim().to_string();
            (!host.is_empty()).then_some(host)
        });
    let hosts = resolve_copilot_hosts(configured_host.as_deref().unwrap_or(""));

    let url = format!("https://{}/login/device/code", hosts.device_host);
    let response = state
        .copilot_http
        .post(&url)
        .header("Accept", "application/json")
        .form(&[
            ("client_id", COPILOT_DEVICE_CLIENT_ID),
            ("scope", "read:user"),
        ])
        .send()
        .await
        .map_err(|err| {
            AppError::Config(format!("Could not reach the GitHub device flow: {err}"))
        })?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let body = parse_oauth_body(&text);
    if !status.is_success() {
        let detail =
            extract_error_message(&body).unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
        return Err(AppError::Config(format!(
            "GitHub device flow rejected the request: {detail}"
        )));
    }

    let device_code = body
        .get("device_code")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            AppError::Config("GitHub device flow response is missing device_code".into())
        })?
        .to_string();
    let user_code = body
        .get("user_code")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::Config("GitHub device flow response is missing user_code".into()))?
        .to_string();
    let verification_uri = body
        .get("verification_uri")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            AppError::Config("GitHub device flow response is missing verification_uri".into())
        })?
        .to_string();
    let expires_in = json_i64(body.get("expires_in"))
        .unwrap_or(DEFAULT_DEVICE_CODE_TTL_SECS)
        .clamp(60, 3600);
    let interval = json_i64(body.get("interval"))
        .unwrap_or(DEFAULT_DEVICE_POLL_INTERVAL_SECS)
        .clamp(1, 300);

    validate_verification_uri(&verification_uri, &hosts).map_err(|err| {
        AppError::Config(format!(
            "Refusing to open an untrusted verification URI: {err}"
        ))
    })?;

    let prompt = CopilotDeviceLoginPrompt {
        device_code: device_code.clone(),
        user_code,
        verification_uri: verification_uri.clone(),
        expires_in,
        interval,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let session = DeviceLoginSession {
        prompt: prompt.clone(),
        hosts: hosts.clone(),
        started_at: chrono::Utc::now().timestamp(),
        expires_in,
        cancel: cancel.clone(),
        status: DeviceLoginStatus::Waiting,
        account_login: None,
    };
    let session_slot = state.copilot_device_login_session();
    *session_slot
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(session);

    // Opening the browser is best-effort: the prompt carries the URI, so the
    // user can always open it manually from the dialog.
    #[allow(deprecated)]
    match app.shell().open(verification_uri.as_str(), None) {
        Ok(()) => tracing::debug!("opened the GitHub device verification page"),
        Err(err) => tracing::warn!(
            %err,
            "could not open the browser automatically; the user can open the URI manually"
        ),
    }

    spawn_device_login_poll(state.clone(), device_code, cancel);

    Ok(prompt)
}

/// Validates that GitHub's `verification_uri` is an https URL on the exact
/// configured device host under `/login/device`. Anything else (http, a
/// different host, a look-alike suffix, userinfo tricks, or an unexpected
/// path) is rejected so a malicious or misconfigured response can never
/// phish the user.
fn validate_verification_uri(uri: &str, hosts: &CopilotHosts) -> Result<(), String> {
    let lowered = uri.trim().to_ascii_lowercase();
    let Some(rest) = lowered.strip_prefix("https://") else {
        return Err("verification_uri is not https".to_string());
    };
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    // Strip optional userinfo and the implicit default port.
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let authority = authority.strip_suffix(":443").unwrap_or(authority);
    if authority.is_empty() || authority != hosts.device_host {
        return Err(format!(
            "verification_uri host '{authority}' does not match '{}'",
            hosts.device_host
        ));
    }
    if !path.starts_with("/login/device") {
        return Err(format!(
            "verification_uri path '{path}' is not /login/device"
        ));
    }
    Ok(())
}

pub fn get_device_login_status(state: &AppState) -> CopilotDeviceLoginState {
    let session_slot = state.copilot_device_login_session();
    let guard = session_slot
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match guard.as_ref() {
        Some(session) => session.to_state(),
        None => CopilotDeviceLoginState {
            status: "idle".to_string(),
            ..Default::default()
        },
    }
}

pub fn cancel_device_login(state: &AppState) {
    let session_slot = state.copilot_device_login_session();
    let mut guard = session_slot
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(session) = guard.as_mut() {
        session.cancel.store(true, Ordering::SeqCst);
        if session.status.is_active() {
            session.status = DeviceLoginStatus::Cancelled;
        }
    }
}

fn update_device_session(state: &AppState, update: impl FnOnce(&mut DeviceLoginSession)) {
    let session_slot = state.copilot_device_login_session();
    let mut guard = session_slot
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(session) = guard.as_mut() {
        update(session);
    }
}

fn spawn_device_login_poll(state: AppState, device_code: String, cancel: Arc<AtomicBool>) {
    tauri::async_runtime::spawn(async move {
        let (hosts, expires_in, started_at, initial_interval) = {
            let session_slot = state.copilot_device_login_session();
            let guard = session_slot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match guard.as_ref() {
                Some(session) => (
                    session.hosts.clone(),
                    session.expires_in,
                    session.started_at,
                    session.prompt.interval,
                ),
                None => return,
            }
        };

        let mut interval_secs = (initial_interval as u64).max(1);
        loop {
            tokio::time::sleep(Duration::from_secs(interval_secs)).await;

            if cancel.load(Ordering::SeqCst) {
                update_device_session(&state, |session| {
                    if session.status.is_active() {
                        session.status = DeviceLoginStatus::Cancelled;
                    }
                });
                return;
            }
            if chrono::Utc::now().timestamp() - started_at >= expires_in {
                update_device_session(&state, |session| {
                    session.status = DeviceLoginStatus::Expired;
                });
                return;
            }

            let url = format!("https://{}/login/oauth/access_token", hosts.device_host);
            let response = state
                .copilot_http
                .post(&url)
                .header("Accept", "application/json")
                .form(&[
                    ("client_id", COPILOT_DEVICE_CLIENT_ID),
                    ("device_code", device_code.as_str()),
                    ("grant_type", DEVICE_FLOW_GRANT_TYPE),
                ])
                .send()
                .await;

            let Ok(response) = response else {
                // Transient network failure: keep polling until the code expires.
                continue;
            };
            let text = response.text().await.unwrap_or_default();
            let body = parse_oauth_body(&text);

            if let Some(token) = body
                .get("access_token")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            {
                if cancel.load(Ordering::SeqCst) {
                    update_device_session(&state, |session| {
                        session.status = DeviceLoginStatus::Cancelled;
                    });
                    return;
                }
                let token = Secret::new(token.to_string());
                match finish_device_login(&state, &hosts, token).await {
                    Ok(login) => {
                        let login_clone = login.clone();
                        update_device_session(&state, |session| {
                            if !cancel.load(Ordering::SeqCst) {
                                session.status = DeviceLoginStatus::Success;
                                session.account_login = Some(login_clone);
                            }
                        });
                    }
                    Err(message) => {
                        update_device_session(&state, |session| {
                            session.status = DeviceLoginStatus::Error(message);
                        });
                    }
                }
                return;
            }

            let error = body.get("error").and_then(Value::as_str).unwrap_or("");
            match error {
                "authorization_pending" => {
                    update_device_session(&state, |session| {
                        if session.status.is_active() {
                            session.status = DeviceLoginStatus::Pending;
                        }
                    });
                }
                "slow_down" => {
                    interval_secs += 5;
                    update_device_session(&state, |session| {
                        if session.status.is_active() {
                            session.status = DeviceLoginStatus::SlowDown;
                        }
                    });
                }
                "expired_token" => {
                    update_device_session(&state, |session| {
                        session.status = DeviceLoginStatus::Expired;
                    });
                    return;
                }
                "access_denied" => {
                    update_device_session(&state, |session| {
                        session.status = DeviceLoginStatus::Error(
                            "The sign-in request was denied in the browser.".to_string(),
                        );
                    });
                    return;
                }
                other if !other.is_empty() => {
                    let detail = extract_error_message(&body)
                        .unwrap_or_else(|| format!("Device flow error: {other}"));
                    update_device_session(&state, |session| {
                        session.status = DeviceLoginStatus::Error(detail);
                    });
                    return;
                }
                // Unparseable or unknown response: keep polling until expiry.
                _ => {}
            }
        }
    });
}

/// Completes a successful Device Flow exchange: probes the identity and
/// Copilot endpoints (both best-effort — the token was just issued by
/// GitHub after browser authorization, and Copilot-ecosystem tokens carry
/// the OAuth app's fixed scopes, so `GET /user` can be denied with
/// HTTP 403 for enterprise-managed accounts even though the token is
/// valid for `/copilot_internal/user`), persists the token to the OS
/// keychain (fail-closed), re-resolves the in-memory secret state, enables
/// quota polling, and triggers an immediate quota sync.
async fn finish_device_login(
    state: &AppState,
    hosts: &CopilotHosts,
    token: Secret,
) -> Result<String, String> {
    // 1. Best-effort identity probe. A denial here (e.g. an enterprise
    //    account whose token lacks the `user` scope) must never block
    //    sign-in; it only costs the display login, which step 2 supplies
    //    instead. The GitHub error body is logged (never the token) so a
    //    future denial stays diagnosable.
    let mut login: Option<String> = None;
    let user_url = format!("https://{}/user", hosts.api_host);
    match state
        .copilot_http
        .get(&user_url)
        .header("Authorization", format!("token {}", token.expose()))
        .header("Accept", "application/json")
        .send()
        .await
    {
        Ok(response) => {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            let body = parse_oauth_body(&text);
            if status.is_success() {
                login = extract_login(&body);
            } else {
                tracing::warn!(
                    status = %status.as_u16(),
                    detail = %extract_error_message(&body).unwrap_or_default(),
                    "identity probe GET /user failed; continuing sign-in"
                );
            }
        }
        Err(err) => tracing::warn!(
            %err,
            "identity probe GET /user unreachable; continuing sign-in"
        ),
    }

    // 2. Best-effort Copilot access probe; also feeds the display login
    //    when `/user` was denied. A failure here does not block sign-in:
    //    the quota poller surfaces the specific error (e.g. a missing
    //    Copilot subscription) on the next cycle.
    let copilot_url = format!("https://{}/copilot_internal/user", hosts.api_host);
    match state
        .copilot_http
        .get(&copilot_url)
        .headers(copilot_api_headers(token.expose()))
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => {
            if login.is_none() {
                let text = response.text().await.unwrap_or_default();
                login = extract_login(&parse_oauth_body(&text));
            }
        }
        Ok(response) => tracing::warn!(
            status = %response.status(),
            "signed in, but the Copilot quota endpoint is not yet accessible"
        ),
        Err(err) => tracing::warn!(%err, "signed in, but the Copilot quota probe failed"),
    }
    let login = login.unwrap_or_else(|| "unknown".to_string());

    // 3. Persist to the OS keychain — fail-closed. Never SQLite, never logs.
    let account = secrets::copilot_oauth_account(&hosts.display_host);
    secrets::store_copilot_credential(
        &KeyringStore::new(),
        &account,
        token.expose(),
        secrets::COPILOT_TOKEN_ENV,
    )
    .map_err(|err| format!("Could not store the Copilot credential: {err}"))?;

    // 4. Re-resolve from the keychain so the in-memory state reflects what
    // was actually stored (`store_copilot_credential` read-back verifies).
    let resolution = secrets::resolve_copilot_secret(&KeyringStore::new(), &account);
    state.replace_copilot_oauth_secret(resolution);

    // 5. Enable quota polling and sync immediately.
    let mut settings = state.settings();
    if !settings.copilot_limits_enabled {
        settings.copilot_limits_enabled = true;
        let update_state = state.clone();
        let _ = tokio::task::spawn_blocking(move || update_state.update_settings(settings)).await;
    }
    let _ = refresh_once(state).await;

    Ok(login)
}

/// Standard headers for every `/copilot_internal/user` request.
fn copilot_api_headers(token: &str) -> reqwest::header::HeaderMap {
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue, USER_AGENT};

    let mut headers = HeaderMap::new();
    // A malformed token can never produce a valid header value; skipping it
    // yields a clean 401 instead of panicking in the poller.
    if let Ok(value) = HeaderValue::from_str(&format!("token {token}")) {
        headers.insert(reqwest::header::AUTHORIZATION, value);
    }
    headers.insert(
        reqwest::header::ACCEPT,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        HeaderName::from_static("editor-version"),
        HeaderValue::from_static("vscode/1.96.2"),
    );
    headers.insert(
        HeaderName::from_static("editor-plugin-version"),
        HeaderValue::from_static("copilot-chat/0.26.7"),
    );
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static("GitHubCopilotChat/0.26.7"),
    );
    headers.insert(
        HeaderName::from_static("x-github-api-version"),
        HeaderValue::from_static("2025-04-01"),
    );
    headers
}

// ============================================================================
// Quota poller
// ============================================================================

pub async fn refresh_once(state: &AppState) -> Result<(), CopilotLimitsError> {
    let settings = state.settings();
    let hosts = resolve_copilot_hosts(&settings.copilot_enterprise_host);

    let credential = {
        let oauth_slot = state.copilot_oauth_secret_state();
        let oauth_state = oauth_slot
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let keychain_error = oauth_state.error().map(str::to_string);
        if let Some(credential) = discover_credential(&oauth_state, &settings, &hosts) {
            Some(credential)
        } else if let Some(error) = keychain_error {
            // A degraded keychain is not a missing credential: surface the
            // storage error instead of asking the user to sign in again.
            return Err(CopilotLimitsError::Keychain(error));
        } else {
            None
        }
    };
    let Some(credential) = credential else {
        return Err(CopilotLimitsError::NotFound);
    };

    let url = format!("https://{}/copilot_internal/user", hosts.api_host);
    let response = state
        .copilot_http
        .get(&url)
        .headers(copilot_api_headers(credential.token.expose()))
        .send()
        .await
        .map_err(|err| CopilotLimitsError::Http {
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
    let body = parse_oauth_body(&text);

    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(CopilotLimitsError::TokenExpired);
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(CopilotLimitsError::RateLimited {
            retry_after_secs: retry_after.unwrap_or(60),
            message: extract_error_message(&body)
                .unwrap_or_else(|| "GitHub rate-limited the Copilot quota check.".to_string()),
        });
    }
    if !status.is_success() {
        let message = extract_error_message(&body).unwrap_or_else(|| {
            format!(
                "GitHub Copilot quota check failed with HTTP {}",
                status.as_u16()
            )
        });
        return Err(CopilotLimitsError::Http {
            status: Some(status.as_u16()),
            message,
        });
    }

    let now = chrono::Utc::now().timestamp();
    let parsed = parse_quota_response(&body, now);
    let source = credential.source.as_str().to_string();
    let host = hosts.display_host.clone();
    let db = state.db.clone();
    let pat_configured = state.has_copilot_billing_pat();
    let estimate_settings = settings.clone();

    let _ = tokio::task::spawn_blocking(move || -> Result<(), AppError> {
        db.copilot_replace_limit_windows(&parsed.windows)?;
        for window in &parsed.windows {
            db.copilot_insert_limit_sample(window)?;
        }
        db.copilot_record_limits_success(
            parsed.plan.as_deref(),
            parsed.login.as_deref(),
            Some(host.as_str()),
            parsed.token_based_billing,
            &source,
            parsed.reset_date,
            now,
        )?;
        if !pat_configured {
            // Persist a dollar projection of the quota so the Copilot Credits
            // chart has the same historical series as the billing-PAT path.
            persist_quota_estimate_sample(&db, &estimate_settings, now);
        }
        Ok(())
    })
    .await;

    state
        .refresh
        .copilot_last_refresh_at
        .store(now, Ordering::Relaxed);
    state.snapshots.mark_dirty();
    Ok(())
}

/// Persists a `quota_estimate` credit-balance sample after a successful
/// quota poll so the Credits card's balance chart has a historical series
/// even without a billing PAT. Also used by the billing poller when the
/// enhanced-billing API reports no usage items (org-managed seats).
/// Throttled to one sample per 10 minutes; a missing premium window or any
/// storage error is a quiet no-op.
pub(crate) fn persist_quota_estimate_sample(db: &Db, settings: &Settings, now: i64) {
    const SAMPLE_INTERVAL_SECS: i64 = 600;
    const BACKFILL_LIMIT: i64 = 400;

    if let Ok(Some(latest)) = db.copilot_latest_credit_balance() {
        if latest.source == "quota_estimate" && now - latest.sample_at < SAMPLE_INTERVAL_SECS {
            return;
        }
    }
    let Some(estimate) = quota_estimate_credit(db, settings, false) else {
        return;
    };

    // First run for this period: price the premium-quota samples the limits
    // poller already recorded at the current pool so the chart is populated
    // immediately instead of starting from a single point.
    let period_start =
        chrono::NaiveDate::parse_from_str(&format!("{}-01", estimate.period_key), "%Y-%m-%d")
            .ok()
            .and_then(|date| date.and_hms_opt(0, 0, 0))
            .map(|datetime| datetime.and_utc().timestamp())
            .unwrap_or(now - pacing::THIRTY_DAY_SECS);
    let period_is_empty = db
        .copilot_credit_balance_days(&estimate.period_key)
        .map(|days| days.is_empty())
        .unwrap_or(false);
    if period_is_empty && estimate.pool_usd > 0.0 {
        if let Ok(history) = db.copilot_premium_limit_samples_since(period_start, BACKFILL_LIMIT) {
            for (sampled_at, used_percent) in history {
                if sampled_at >= now - 1 {
                    continue;
                }
                let used_ratio = (used_percent / 100.0).clamp(0.0, 1.0);
                let backfill = CopilotCreditBalanceInsert {
                    is_available: true,
                    source: "quota_estimate".to_string(),
                    scope: estimate.scope.clone(),
                    currency: estimate.currency.clone(),
                    remaining_balance: format!("{:.2}", estimate.pool_usd * (1.0 - used_ratio)),
                    gross_used_usd: format!("{:.2}", estimate.pool_usd * used_ratio),
                    included_discount_usd: "0.00".to_string(),
                    net_overage_usd: "0.00".to_string(),
                    gross_ai_credits: None,
                    monthly_budget_usd: estimate
                        .monthly_budget_usd
                        .map(|value| format!("{value:.2}")),
                    period_key: estimate.period_key.clone(),
                    sample_at: sampled_at,
                };
                let _ = db.copilot_insert_credit_balance(&backfill);
            }
        }
    }

    let sample = CopilotCreditBalanceInsert {
        is_available: true,
        source: "quota_estimate".to_string(),
        scope: estimate.scope,
        currency: estimate.currency,
        remaining_balance: format!("{:.2}", estimate.remaining_balance_usd),
        gross_used_usd: format!("{:.2}", estimate.gross_used_usd),
        included_discount_usd: format!("{:.2}", estimate.included_discount_usd),
        net_overage_usd: format!("{:.2}", estimate.net_overage_usd),
        gross_ai_credits: None,
        monthly_budget_usd: estimate
            .monthly_budget_usd
            .map(|value| format!("{value:.2}")),
        period_key: estimate.period_key,
        sample_at: now,
    };
    let _ = db.copilot_insert_credit_balance(&sample);
}

/// Runs a single throttled Copilot quota check during a manual `refresh_core`.
pub async fn refresh_core_step(state: &AppState) -> Option<String> {
    let settings = state.settings();
    if !settings.copilot_enabled || !settings.copilot_limits_enabled {
        return None;
    }
    let now = chrono::Utc::now().timestamp();
    let last = state
        .refresh
        .copilot_last_refresh_at
        .load(Ordering::Relaxed);
    if now - last < 30 {
        return None;
    }
    match refresh_once(state).await {
        Ok(()) => None,
        Err(err) => {
            let msg = err.user_message();
            let db = state.db.clone();
            let msg_clone = msg.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = db.copilot_record_limits_error(&msg_clone, now);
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
        // save path already refreshed the limits).
        let mut reschedule_only = false;

        loop {
            let settings = state.settings();
            let poll_secs = settings.copilot_poll_interval_secs.clamp(60, 3600);
            let enabled = settings.copilot_enabled && settings.copilot_limits_enabled;

            if enabled && !reschedule_only {
                match refresh_once(&state).await {
                    Ok(()) => {
                        backoff_secs = None;
                    }
                    Err(err) => {
                        let msg = err.user_message();
                        let now = chrono::Utc::now().timestamp();
                        let db = state.db.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = db.copilot_record_limits_error(&msg, now);
                        })
                        .await;
                        state.snapshots.mark_dirty();

                        backoff_secs = match err {
                            CopilotLimitsError::RateLimited {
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

// ============================================================================
// Quota-estimate credit snapshot (fallback when no billing PAT is configured)
// ============================================================================

/// Projects a `quota_estimate` credit snapshot from the stored premium quota
/// window when no Fine-Grained billing PAT is configured (plan §4.5). Returns
/// `None` when the PAT owns the balance, Copilot tracking is off, or no
/// finite premium entitlement is stored.
pub fn quota_estimate_credit(
    db: &Db,
    settings: &Settings,
    pat_configured: bool,
) -> Option<CopilotCreditSnapshot> {
    if pat_configured || !settings.copilot_enabled {
        return None;
    }
    let stored = db.copilot_latest_limits().ok()?;
    let premium = stored.windows.iter().find(|window| {
        window
            .window_id
            .eq_ignore_ascii_case("premium_interactions")
            || window
                .window_kind
                .eq_ignore_ascii_case("premium_interactions")
    })?;
    let entitlement = premium.entitlement.filter(|value| *value > 0)?;
    let remaining = premium.remaining.filter(|value| *value >= 0)?;

    let now = chrono::Utc::now().timestamp();
    let period_key = chrono::DateTime::from_timestamp(now, 0)
        .map(|datetime| datetime.format("%Y-%m").to_string())
        .unwrap_or_default();

    Some(CopilotCreditSnapshot {
        is_available: true,
        source: "quota_estimate".to_string(),
        scope: "personal".to_string(),
        currency: "USD".to_string(),
        remaining_balance_usd: remaining as f64 * USD_PER_PREMIUM_REQUEST,
        pool_usd: entitlement as f64 * USD_PER_PREMIUM_REQUEST,
        gross_used_usd: ((entitlement - remaining) as f64).max(0.0) * USD_PER_PREMIUM_REQUEST,
        included_discount_usd: 0.0,
        net_overage_usd: 0.0,
        included_left_usd: remaining as f64 * USD_PER_PREMIUM_REQUEST,
        gross_ai_credits: None,
        monthly_budget_usd: settings.copilot_monthly_budget_usd,
        period_key,
        sampled_at: now,
        plan_label: stored.plan_label.clone(),
        reset_date: stored.reset_date,
        token_based_billing: stored.token_based_billing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use serde_json::json;
    use tempfile::TempDir;

    #[test]
    fn parses_paid_quota_snapshots_with_labels_and_ordering() {
        let body = json!({
            "copilot_plan": "pro",
            "login": "octocat",
            "token_based_billing": false,
            "quota_snapshots": {
                "chat": {
                    "entitlement": 500,
                    "remaining": 400,
                    "percent_remaining": 80.0,
                    "unlimited": false,
                    "quota_reset_date": "2026-01-15T00:00:00Z"
                },
                "premium_interactions": {
                    "entitlement": 1000,
                    "remaining": 250,
                    "percent_remaining": 25,
                    "unlimited": false,
                    "quota_reset_date": 1767225600
                },
                "code_review": {
                    "entitlement": 100,
                    "remaining": 90,
                    "unlimited": false
                }
            }
        });
        let now = 1_767_225_600;
        let parsed = parse_quota_response(&body, now);
        assert_eq!(parsed.plan.as_deref(), Some("pro"));
        assert_eq!(parsed.login.as_deref(), Some("octocat"));
        assert!(!parsed.token_based_billing);

        // Premium first, chat second, dynamic keys alphabetical after them.
        let ids: Vec<&str> = parsed
            .windows
            .iter()
            .map(|w| w.window_id.as_str())
            .collect();
        assert_eq!(ids, vec!["premium_interactions", "chat", "code_review"]);

        let premium = &parsed.windows[0];
        assert_eq!(premium.label, "Premium requests");
        assert_eq!(premium.entitlement, Some(1000));
        assert_eq!(premium.remaining, Some(250));
        assert!((premium.used_percent - 75.0).abs() < 0.01);
        assert_eq!(premium.window_secs, pacing::THIRTY_DAY_SECS);
        assert_eq!(premium.resets_at, Some(1767225600));

        let chat = &parsed.windows[1];
        assert_eq!(chat.label, "Chat");
        // 100 - percent_remaining (80) = 20 used.
        assert!((chat.used_percent - 20.0).abs() < 0.01);
        assert_eq!(chat.resets_at, Some(1_768_435_200));

        let dynamic = &parsed.windows[2];
        assert_eq!(dynamic.label, "Code Review");
        // Missing reset date falls back to now + 30 days.
        assert_eq!(dynamic.resets_at, Some(now + pacing::THIRTY_DAY_SECS));

        // Global reset date is the earliest window reset.
        assert_eq!(parsed.reset_date, Some(1767225600));
    }

    #[test]
    fn quota_reset_date_utc_drives_window_resets_at_like_the_live_api() {
        // Exact shape observed from GET /copilot_internal/user: the monthly
        // reset is a bare top-level date plus an RFC-3339 stamp, and the
        // per-window `quota_reset_at` is 0 (unused).
        let body = json!({
            "copilot_plan": "business",
            "quota_reset_date": "2027-01-01",
            "quota_reset_date_utc": "2027-01-01T00:00:00.000Z",
            "quota_snapshots": {
                "chat": {
                    "entitlement": 0,
                    "quota_reset_at": 0,
                    "unlimited": true
                },
                "premium_interactions": {
                    "entitlement": 16500,
                    "remaining": 11980,
                    "percent_remaining": 72.6,
                    "quota_reset_at": 0,
                    "unlimited": false
                }
            }
        });
        let now = 1_796_725_135; // 2026-12-08T10:18:55Z
        let parsed = parse_quota_response(&body, now);
        let expected: i64 = chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z")
            .expect("rfc3339")
            .timestamp();

        // The real monthly reset wins over the rolling now + 30d fallback.
        assert!(parsed
            .windows
            .iter()
            .all(|window| window.resets_at == Some(expected)));
        assert_eq!(parsed.reset_date, Some(expected));
        assert_ne!(
            parsed.windows[0].resets_at,
            Some(now + pacing::THIRTY_DAY_SECS)
        );
    }

    #[test]
    fn quota_reset_date_bare_ymd_parses_as_utc_midnight() {
        // Responses that only carry the bare date (no `_utc` stamp) must still
        // anchor the reset at UTC midnight instead of the rolling fallback.
        let body = json!({
            "copilot_plan": "free",
            "monthly_quotas": { "chat": { "entitlement": 500, "remaining": 400 } },
            "quota_reset_date": "2027-02-01"
        });
        let parsed = parse_quota_response(&body, 1_796_725_135);
        let expected: i64 = chrono::DateTime::parse_from_rfc3339("2027-02-01T00:00:00Z")
            .expect("rfc3339")
            .timestamp();
        assert_eq!(parsed.windows[0].resets_at, Some(expected));
        assert_eq!(parsed.reset_date, Some(expected));
    }

    #[test]
    fn parses_free_tier_quotas_dedupes_and_derives_used_percent() {
        let body = json!({
            "copilot_plan": "free",
            "limited_user_quotas": {
                "chat": { "entitlement": 50, "remaining": 50, "percent_remaining": 100 },
                "completions": { "unlimited": true }
            },
            "monthly_quotas": {
                "chat": { "entitlement": 50, "remaining": 10, "percent_remaining": 20 },
                "interactions": { "entitlement": "300", "remaining": "120" }
            },
            "limited_user_reset_date": "2026-02-01T00:00:00Z"
        });
        let now = 1_767_225_600;
        let parsed = parse_quota_response(&body, now);
        assert_eq!(parsed.plan.as_deref(), Some("free"));

        // monthly_quotas wins over limited_user_quotas for duplicate keys;
        // ordering: chat (rank 1), then completions/interactions alphabetically.
        let ids: Vec<&str> = parsed
            .windows
            .iter()
            .map(|w| w.window_id.as_str())
            .collect();
        assert_eq!(ids, vec!["chat", "completions", "interactions"]);

        let chat = &parsed.windows[0];
        assert_eq!(chat.entitlement, Some(50));
        assert_eq!(chat.remaining, Some(10));
        assert!((chat.used_percent - 80.0).abs() < 0.01);

        let completions = &parsed.windows[1];
        assert!(completions.unlimited);
        assert!((completions.used_percent).abs() < 0.01);

        let interactions = &parsed.windows[2];
        // String-encoded numbers parse leniently; used percent is derived
        // from entitlement/remaining when percent_remaining is absent.
        assert_eq!(interactions.entitlement, Some(300));
        assert_eq!(interactions.remaining, Some(120));
        assert!((interactions.used_percent - 60.0).abs() < 0.01);

        // All windows share the limited-user reset date.
        let shared = 1_769_904_000; // 2026-02-01T00:00:00Z
        assert!(parsed.windows.iter().all(|w| w.resets_at == Some(shared)));
        assert_eq!(parsed.reset_date, Some(shared));
    }

    #[test]
    fn token_based_billing_flag_is_lenient() {
        let body = json!({ "token_based_billing": "true" });
        assert!(parse_quota_response(&body, 0).token_based_billing);
        let body = json!({ "token_based_billing": 0 });
        assert!(!parse_quota_response(&body, 0).token_based_billing);
    }

    #[test]
    fn verification_uri_validation_rejects_untrusted_uris() {
        let hosts = CopilotHosts {
            display_host: "github.com".to_string(),
            api_host: "api.github.com".to_string(),
            device_host: "github.com".to_string(),
        };
        assert!(validate_verification_uri("https://github.com/login/device", &hosts).is_ok());
        assert!(validate_verification_uri("https://github.com/login/device/", &hosts).is_ok());
        assert!(validate_verification_uri("https://GitHub.COM/login/device", &hosts).is_ok());
        assert!(validate_verification_uri("https://github.com:443/login/device", &hosts).is_ok());

        assert!(validate_verification_uri("http://github.com/login/device", &hosts).is_err());
        assert!(validate_verification_uri("https://evil.com/login/device", &hosts).is_err());
        assert!(
            validate_verification_uri("https://github.com.evil.com/login/device", &hosts).is_err()
        );
        assert!(
            validate_verification_uri("https://github.com@evil.com/login/device", &hosts).is_err()
        );
        assert!(validate_verification_uri("https://github.com/login/other", &hosts).is_err());
        assert!(validate_verification_uri("https://github.com", &hosts).is_err());

        // Enterprise hosts keep strict isolation: a github.com URI is never
        // accepted for a GHE host and vice versa.
        let ghe = CopilotHosts {
            display_host: "tenant.ghe.com".to_string(),
            api_host: "api.tenant.ghe.com".to_string(),
            device_host: "tenant.ghe.com".to_string(),
        };
        assert!(validate_verification_uri("https://github.com/login/device", &ghe).is_err());
        assert!(validate_verification_uri("https://tenant.ghe.com/login/device", &ghe).is_ok());
    }

    #[test]
    fn extract_login_covers_identity_and_quota_body_shapes() {
        // `GET /user` shape.
        assert_eq!(
            extract_login(&json!({"login": "octocat", "id": 1})).as_deref(),
            Some("octocat")
        );
        // `/copilot_internal/user` shapes.
        assert_eq!(
            extract_login(&json!({"user_login": "copilot-user"})).as_deref(),
            Some("copilot-user")
        );
        assert_eq!(
            extract_login(&json!({"user": "flat-login"})).as_deref(),
            Some("flat-login")
        );
        assert_eq!(
            extract_login(&json!({"user": {"login": "nested-login"}})).as_deref(),
            Some("nested-login")
        );
        // Blank logins and unrelated bodies yield None so callers fall back.
        assert_eq!(extract_login(&json!({"login": "   "})), None);
        assert_eq!(extract_login(&json!({"message": "Forbidden"})), None);
    }

    #[test]
    fn error_status_and_message_mapping() {
        assert_eq!(CopilotLimitsError::NotFound.status_str(), "not_configured");
        assert_eq!(
            CopilotLimitsError::TokenExpired.status_str(),
            "token_expired"
        );
        assert!(CopilotLimitsError::NotFound
            .user_message()
            .contains("sign in with GitHub"));

        let rate = CopilotLimitsError::RateLimited {
            retry_after_secs: 30,
            message: "x".to_string(),
        };
        assert_eq!(rate.status_str(), "rate_limited");
        assert!(rate.user_message().contains("rate-limited"));

        let http = CopilotLimitsError::Http {
            status: Some(403),
            message: "403 Forbidden".to_string(),
        };
        assert_eq!(http.status_str(), "stale");
        assert!(http.user_message().contains("403"));

        let keychain = CopilotLimitsError::Keychain("locked".to_string());
        assert_eq!(keychain.status_str(), "keychain");
    }

    #[test]
    fn oauth_body_parsing_handles_json_and_form_bodies() {
        let json_body = parse_oauth_body(r#"{"access_token":"ghu_abc","token_type":"bearer"}"#);
        assert_eq!(json_body["access_token"], "ghu_abc");
        assert_eq!(json_body["token_type"], "bearer");

        let form_body = parse_oauth_body("access_token=ghu_abc&token_type=bearer&scope=");
        assert_eq!(form_body["access_token"], "ghu_abc");
        assert_eq!(form_body["token_type"], "bearer");

        let percent = parse_oauth_body("error=authorization%5Fpending");
        assert_eq!(percent["error"], "authorization_pending");
    }

    #[test]
    fn reset_dates_accept_seconds_ms_strings_and_objects() {
        assert_eq!(
            extract_reset_epoch_secs(Some(&json!(1767225600))),
            Some(1767225600)
        );
        assert_eq!(
            extract_reset_epoch_secs(Some(&json!("1767225600"))),
            Some(1767225600)
        );
        assert_eq!(
            extract_reset_epoch_secs(Some(&json!("2026-01-01T00:00:00Z"))),
            Some(1767225600)
        );
        assert_eq!(
            extract_reset_epoch_secs(Some(&json!({"date": "2026-01-01T00:00:00Z"}))),
            Some(1767225600)
        );
        assert_eq!(extract_reset_epoch_secs(None), None);
    }

    #[test]
    fn humanizes_dynamic_quota_keys() {
        assert_eq!(humanize_quota_key("code_review"), "Code Review");
        assert_eq!(humanize_quota_key("legacy-chat"), "Legacy Chat");
        assert_eq!(
            humanize_quota_key("premium_interactions"),
            "Premium Interactions"
        );
    }

    #[test]
    fn quota_estimate_projects_premium_balance_and_respects_pat() {
        let dir = TempDir::new().unwrap();
        let db = Db::open(&dir.path().join("test.db")).unwrap();
        let settings = Settings::default();

        // No stored windows -> no estimate.
        assert!(quota_estimate_credit(&db, &settings, false).is_none());

        let window = CopilotLimitWindowStored {
            window_id: "premium_interactions".to_string(),
            window_kind: "premium_interactions".to_string(),
            label: "Premium requests".to_string(),
            sort_order: 0,
            window_secs: pacing::THIRTY_DAY_SECS,
            used_percent: 75.0,
            entitlement: Some(1000),
            remaining: Some(250),
            unlimited: false,
            resets_at: Some(1767225600),
            source: "copilot_internal".to_string(),
            status: "ok".to_string(),
            sampled_at: 1767225600,
        };
        db.copilot_replace_limit_windows(&[window]).unwrap();
        db.copilot_record_limits_success(
            Some("pro"),
            Some("octocat"),
            Some("github.com"),
            false,
            "keychain_oauth",
            Some(1767225600),
            1767225600,
        )
        .unwrap();

        let estimate = quota_estimate_credit(&db, &settings, false).expect("estimate");
        assert_eq!(estimate.source, "quota_estimate");
        assert!((estimate.pool_usd - 10.0).abs() < 0.001); // 1000 * $0.01
        assert!((estimate.remaining_balance_usd - 2.5).abs() < 0.001); // 250 * $0.01
        assert!((estimate.gross_used_usd - 7.5).abs() < 0.001);
        assert_eq!(estimate.plan_label.as_deref(), Some("pro"));
        assert!(estimate.period_key.len() == 7);

        // A configured billing PAT owns the balance; the estimate steps aside.
        assert!(quota_estimate_credit(&db, &settings, true).is_none());
    }
}
