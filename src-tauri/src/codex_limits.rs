use std::{
    path::PathBuf,
    sync::atomic::Ordering,
    time::{Duration, UNIX_EPOCH},
};

use chrono::DateTime;
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::{
    codex::parser::{is_codex_detected, resolve_codex_root},
    models::CodexLimitWindowStored,
    pacing::{FIVE_HOUR_SECS, ONE_DAY_SECS, SEVEN_DAY_SECS, THIRTY_DAY_SECS},
    settings::Settings,
    state::AppState,
};

const DEFAULT_CHATGPT_BASE: &str = "https://chatgpt.com/backend-api";
const RESET_CREDITS_TIMEOUT: Duration = Duration::from_secs(4);

pub fn build_http_client() -> Result<reqwest::Client, crate::error::AppError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|err| {
            crate::error::AppError::Config(format!("Could not create Codex HTTP client: {err}"))
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialSource {
    AuthJson,
}

impl CredentialSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AuthJson => "auth.json",
        }
    }
}

pub struct CodexCredentials {
    pub access_token: Zeroizing<String>,
    pub account_id: Option<String>,
    pub fedramp: bool,
    pub expires_at: Option<i64>,
    pub plan_label: Option<String>,
    pub source: CredentialSource,
    #[allow(dead_code)]
    pub file_mtime: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodexLimitsError {
    NotFound,
    TokenExpired,
    ApiKeySession,
    RateLimited {
        retry_after_secs: u64,
        message: String,
    },
    Http {
        status: Option<u16>,
        message: String,
    },
}

impl CodexLimitsError {
    pub fn status_str(&self) -> &'static str {
        match self {
            Self::NotFound => "not_configured",
            Self::TokenExpired => "token_expired",
            Self::ApiKeySession => "api_key_session",
            Self::RateLimited { .. } => "rate_limited",
            Self::Http { .. } => "stale",
        }
    }

    pub fn user_message(&self) -> String {
        match self {
            Self::NotFound => "Codex sign-in credentials not found.".to_string(),
            Self::TokenExpired => "Open Codex once to refresh sign-in.".to_string(),
            Self::ApiKeySession => {
                "Exact limits are only available for Codex subscription sign-ins.".to_string()
            }
            Self::RateLimited { .. } => {
                "OpenAI rate-limited the last check; retrying automatically.".to_string()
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

pub fn resolve_auth_path(settings: &Settings) -> Option<PathBuf> {
    resolve_codex_root(&settings.codex_config_dir).map(|r| r.join("auth.json"))
}

#[derive(Deserialize)]
struct RawAuthJson {
    #[serde(rename = "OPENAI_API_KEY")]
    openai_api_key: Option<String>,
    account_id: Option<String>,
    tokens: Option<RawAuthTokens>,
}

#[derive(Deserialize)]
struct RawAuthTokens {
    id_token: Option<String>,
    access_token: Option<String>,
    account_id: Option<String>,
}

#[derive(Default)]
struct JwtClaims {
    exp: Option<i64>,
    plan_type: Option<String>,
    account_id: Option<String>,
    is_fedramp: bool,
}

fn decode_base64url(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

fn parse_jwt_claims(id_token: &str) -> JwtClaims {
    let mut parts = id_token.split('.');
    let _header = parts.next();
    let Some(payload_b64) = parts.next() else {
        return JwtClaims::default();
    };
    let Some(bytes) = decode_base64url(payload_b64) else {
        return JwtClaims::default();
    };
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return JwtClaims::default();
    };

    let auth_ns = val.get("https://api.openai.com/auth");
    let exp = val.get("exp").and_then(|v| v.as_i64());

    let plan_type = val
        .get("chatgpt_plan_type")
        .and_then(|v| v.as_str())
        .or_else(|| {
            auth_ns
                .and_then(|ns| ns.get("chatgpt_plan_type"))
                .and_then(|v| v.as_str())
        })
        .map(str::to_string);

    let account_id = val
        .get("chatgpt_account_id")
        .and_then(|v| v.as_str())
        .or_else(|| {
            auth_ns
                .and_then(|ns| ns.get("chatgpt_account_id"))
                .and_then(|v| v.as_str())
        })
        .map(str::to_string);

    let is_fedramp = val
        .get("chatgpt_account_is_fedramp")
        .and_then(|v| v.as_bool())
        .or_else(|| {
            auth_ns
                .and_then(|ns| ns.get("chatgpt_account_is_fedramp"))
                .and_then(|v| v.as_bool())
        })
        .unwrap_or(false);

    JwtClaims {
        exp,
        plan_type,
        account_id,
        is_fedramp,
    }
}

pub fn map_plan_label(raw: &str) -> Option<String> {
    let low = raw.trim().to_ascii_lowercase();
    if low.is_empty() {
        return None;
    }
    let label = match low.as_str() {
        "free" => "Free",
        "plus" => "Plus",
        "prolite" | "pro_lite" | "pro-lite" => "Pro 100",
        "pro" => "Pro 200",
        "promax" | "pro_max" | "pro-max" => "Pro 500",
        "team" | "teams" => "Team",
        s if s.contains("enterprise") => "Enterprise",
        s if s.contains("business") => "Business",
        other => return Some(other.to_string()),
    };
    Some(label.to_string())
}

pub fn discover_credentials(settings: &Settings) -> Result<CodexCredentials, CodexLimitsError> {
    let Some(auth_path) = resolve_auth_path(settings) else {
        return Err(CodexLimitsError::NotFound);
    };
    let Ok(raw_text) = std::fs::read_to_string(&auth_path) else {
        return Err(CodexLimitsError::NotFound);
    };
    let file_mtime = std::fs::metadata(&auth_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);

    let parsed: RawAuthJson =
        serde_json::from_str(&raw_text).map_err(|_| CodexLimitsError::NotFound)?;

    let tokens = parsed.tokens.unwrap_or(RawAuthTokens {
        id_token: None,
        access_token: None,
        account_id: None,
    });

    let access_token = tokens
        .access_token
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let Some(token) = access_token else {
        if parsed
            .openai_api_key
            .as_deref()
            .is_some_and(|k| !k.trim().is_empty())
        {
            return Err(CodexLimitsError::ApiKeySession);
        }
        return Err(CodexLimitsError::NotFound);
    };

    let claims = tokens
        .id_token
        .as_deref()
        .map(parse_jwt_claims)
        .unwrap_or_default();

    let now = chrono::Utc::now().timestamp();
    if let Some(exp) = claims.exp {
        if exp <= now {
            return Err(CodexLimitsError::TokenExpired);
        }
    }

    let account_id = tokens
        .account_id
        .or(parsed.account_id)
        .or_else(|| claims.account_id.clone())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let fedramp = claims.is_fedramp
        && account_id.is_some()
        && account_id.as_deref() == claims.account_id.as_deref();

    let plan_label = claims.plan_type.as_deref().and_then(map_plan_label);

    Ok(CodexCredentials {
        access_token: Zeroizing::new(token),
        account_id,
        fedramp,
        expires_at: claims.exp,
        plan_label,
        source: CredentialSource::AuthJson,
        file_mtime,
    })
}

pub fn resolve_base_url_from_config(config_toml: &str) -> String {
    for raw_line in config_toml.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == "chatgpt_base_url" {
                let val = v.trim().trim_matches('"').trim_matches('\'').trim();
                if !val.is_empty() {
                    return normalize_chatgpt_base_url(val);
                }
            }
        }
    }
    DEFAULT_CHATGPT_BASE.to_string()
}

pub fn normalize_chatgpt_base_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    let lower = trimmed.to_ascii_lowercase();
    if lower == "https://chatgpt.com"
        || lower == "https://chat.openai.com"
        || lower == "https://chatgpt.openai.com"
    {
        format!("{trimmed}/backend-api")
    } else {
        trimmed.to_string()
    }
}

pub fn resolve_usage_endpoints(settings: &Settings) -> Result<(String, String), CodexLimitsError> {
    let base = resolve_codex_root(&settings.codex_config_dir)
        .map(|r| r.join("config.toml"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|raw| resolve_base_url_from_config(&raw))
        .unwrap_or_else(|| DEFAULT_CHATGPT_BASE.to_string());

    let parsed = reqwest::Url::parse(&base).map_err(|e| CodexLimitsError::Http {
        status: None,
        message: format!("Invalid Codex base URL: {e}"),
    })?;
    let host = parsed.host_str().unwrap_or_default();
    let is_loopback = matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]");
    if parsed.scheme() != "https" && !is_loopback {
        return Err(CodexLimitsError::Http {
            status: None,
            message: "Codex base URL must use HTTPS.".to_string(),
        });
    }

    if base.contains("/backend-api") {
        Ok((
            format!("{base}/wham/usage"),
            format!("{base}/wham/rate-limit-reset-credits"),
        ))
    } else {
        Ok((
            format!("{base}/api/codex/usage"),
            format!("{base}/api/codex/rate-limit-reset-credits"),
        ))
    }
}

#[derive(Deserialize)]
struct WhamUsageResponse {
    plan_type: Option<String>,
    rate_limit: Option<WhamRateLimit>,
    #[serde(default)]
    additional_rate_limits: Vec<WhamAdditionalRateLimit>,
}

#[derive(Deserialize)]
struct WhamRateLimit {
    #[serde(default)]
    limit_reached: bool,
    primary_window: Option<WhamWindow>,
    secondary_window: Option<WhamWindow>,
}

#[derive(Deserialize)]
struct WhamAdditionalRateLimit {
    limit_name: Option<String>,
    metered_feature: Option<String>,
    rate_limit: Option<WhamRateLimit>,
}

#[derive(Deserialize)]
struct WhamWindow {
    used_percent: Option<f64>,
    reset_at: Option<i64>,
    limit_window_seconds: Option<i64>,
}

#[derive(Deserialize)]
struct WhamResetCreditsResponse {
    available_count: Option<i64>,
    #[serde(default)]
    credits: Vec<WhamResetCreditEntry>,
}

#[derive(Deserialize)]
struct WhamResetCreditEntry {
    status: Option<String>,
    expires_at: Option<String>,
}

pub fn window_kind_and_short_label(window_secs: i64) -> (&'static str, &'static str) {
    if window_secs <= FIVE_HOUR_SECS + 300 {
        ("session", "5h")
    } else if window_secs <= ONE_DAY_SECS + 3600 {
        ("daily", "1d")
    } else if window_secs <= SEVEN_DAY_SECS + 3600 {
        ("weekly", "7d")
    } else {
        ("monthly", "30d")
    }
}

fn canonical_window_label(kind: &str) -> &'static str {
    match kind {
        "session" => "Session · 5h",
        "daily" => "Daily · 1d",
        "weekly" => "Weekly · 7d",
        _ => "Monthly · 30d",
    }
}

pub fn parse_usage_response(
    body: &str,
    now: i64,
) -> Result<(Option<String>, Vec<CodexLimitWindowStored>), CodexLimitsError> {
    let parsed: WhamUsageResponse =
        serde_json::from_str(body).map_err(|e| CodexLimitsError::Http {
            status: Some(200),
            message: format!("Invalid Codex usage JSON: {e}"),
        })?;

    let plan_label = parsed.plan_type.as_deref().and_then(map_plan_label);
    let mut windows = Vec::new();
    let mut sort_order = 0i64;

    if let Some(rl) = parsed.rate_limit {
        for (slot, win_opt) in [
            ("primary", rl.primary_window),
            ("secondary", rl.secondary_window),
        ] {
            if let Some(w) = win_opt {
                let Some(used_raw) = w.used_percent else {
                    continue;
                };
                let window_secs = w.limit_window_seconds.unwrap_or(FIVE_HOUR_SECS).max(1);
                let (kind, _) = window_kind_and_short_label(window_secs);
                let used_percent = if rl.limit_reached && slot == "primary" && used_raw < 100.0 {
                    100.0
                } else {
                    used_raw.clamp(0.0, 100.0)
                };
                windows.push(CodexLimitWindowStored {
                    window_id: slot.to_string(),
                    window_kind: kind.to_string(),
                    label: canonical_window_label(kind).to_string(),
                    limit_id: "codex".to_string(),
                    is_additional: false,
                    sort_order,
                    window_secs,
                    used_percent,
                    resets_at: w.reset_at,
                    source: "exact".to_string(),
                    status: "ok".to_string(),
                    sampled_at: now,
                });
                sort_order += 1;
            }
        }
    }

    for add in parsed.additional_rate_limits {
        let Some(rl) = add.rate_limit else {
            continue;
        };
        let feature_id = add
            .metered_feature
            .clone()
            .or_else(|| add.limit_name.clone())
            .unwrap_or_else(|| format!("pool_{sort_order}"));
        let base_name = add.limit_name.clone().unwrap_or_else(|| feature_id.clone());

        for (slot, win_opt) in [
            ("primary", rl.primary_window),
            ("secondary", rl.secondary_window),
        ] {
            if let Some(w) = win_opt {
                let Some(used_raw) = w.used_percent else {
                    continue;
                };
                let window_secs = w.limit_window_seconds.unwrap_or(THIRTY_DAY_SECS).max(1);
                let (kind, short) = window_kind_and_short_label(window_secs);
                windows.push(CodexLimitWindowStored {
                    window_id: format!("additional:{feature_id}:{slot}"),
                    window_kind: kind.to_string(),
                    label: format!("{base_name} · {short}"),
                    limit_id: feature_id.clone(),
                    is_additional: true,
                    sort_order,
                    window_secs,
                    used_percent: used_raw.clamp(0.0, 100.0),
                    resets_at: w.reset_at,
                    source: "exact".to_string(),
                    status: "ok".to_string(),
                    sampled_at: now,
                });
                sort_order += 1;
            }
        }
    }

    Ok((plan_label, windows))
}

pub fn parse_reset_credits_response(body: &str, now: i64) -> Option<(i64, Option<i64>)> {
    let parsed: WhamResetCreditsResponse = serde_json::from_str(body).ok()?;
    let active_expiries: Vec<i64> = parsed
        .credits
        .iter()
        .filter(|c| {
            c.status
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case("available"))
        })
        .filter_map(|c| {
            c.expires_at
                .as_deref()
                .and_then(|ts| DateTime::parse_from_rfc3339(ts.trim()).ok())
                .map(|dt| dt.timestamp())
        })
        .filter(|&exp| exp > now)
        .collect();

    let count = parsed
        .available_count
        .unwrap_or(active_expiries.len() as i64)
        .max(0);
    let next_expires_at = active_expiries.into_iter().min();
    Some((count, next_expires_at))
}

async fn fetch_usage(
    client: &reqwest::Client,
    usage_url: &str,
    creds: &CodexCredentials,
) -> Result<(Option<String>, Vec<CodexLimitWindowStored>), CodexLimitsError> {
    let mut req = client
        .get(usage_url)
        .header(
            "Authorization",
            format!("Bearer {}", creds.access_token.as_str()),
        )
        .header("Accept", "application/json");
    if let Some(ref acct) = creds.account_id {
        req = req.header("ChatGPT-Account-Id", acct);
    }
    if creds.fedramp {
        req = req.header("x-openai-fedramp", "true");
    }

    let resp = req.send().await.map_err(|e| CodexLimitsError::Http {
        status: None,
        message: format!("Network error reaching Codex usage API: {e}"),
    })?;

    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        return Err(CodexLimitsError::TokenExpired);
    }
    if status == 429 {
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(60)
            .clamp(30, 3600);
        return Err(CodexLimitsError::RateLimited {
            retry_after_secs: retry_after,
            message: "OpenAI rate-limited the last check; retrying automatically.".to_string(),
        });
    }
    if !resp.status().is_success() {
        return Err(CodexLimitsError::Http {
            status: Some(status),
            message: format!("Codex usage API returned HTTP {status}"),
        });
    }

    let body = resp.text().await.map_err(|e| CodexLimitsError::Http {
        status: Some(status),
        message: format!("Failed reading Codex usage response: {e}"),
    })?;
    let now = chrono::Utc::now().timestamp();
    parse_usage_response(&body, now)
}

async fn fetch_reset_credits(
    client: &reqwest::Client,
    credits_url: &str,
    creds: &CodexCredentials,
) -> Option<(i64, Option<i64>)> {
    let mut req = client
        .get(credits_url)
        .timeout(RESET_CREDITS_TIMEOUT)
        .header(
            "Authorization",
            format!("Bearer {}", creds.access_token.as_str()),
        )
        .header("Accept", "application/json")
        .header("openai-beta", "codex-1")
        .header("originator", "Codex Desktop");
    if let Some(ref acct) = creds.account_id {
        req = req.header("ChatGPT-Account-Id", acct);
    }
    if creds.fedramp {
        req = req.header("x-openai-fedramp", "true");
    }

    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = resp.text().await.ok()?;
    let now = chrono::Utc::now().timestamp();
    parse_reset_credits_response(&body, now)
}

pub async fn refresh_once(state: &AppState) -> Result<(), CodexLimitsError> {
    let settings = state.settings();
    if !settings.codex_enabled || !settings.codex_limits_enabled {
        return Ok(());
    }
    let detected = resolve_codex_root(&settings.codex_config_dir)
        .as_deref()
        .is_some_and(is_codex_detected);
    if !detected {
        return Ok(());
    }

    let creds = discover_credentials(&settings)?;
    let (usage_url, credits_url) = resolve_usage_endpoints(&settings)?;
    let (plan_opt, windows) = fetch_usage(&state.codex_http, &usage_url, &creds).await?;
    let credits = fetch_reset_credits(&state.codex_http, &credits_url, &creds).await;

    let now = chrono::Utc::now().timestamp();
    let plan = plan_opt.or(creds.plan_label);
    let db = state.db.clone();
    let source_str = creds.source.as_str().to_string();
    let (credits_count, credits_exp) = match credits {
        Some((c, exp)) => (Some(c), exp),
        None => (None, None),
    };

    let _ = tokio::task::spawn_blocking(move || -> Result<(), crate::error::AppError> {
        db.codex_replace_limit_windows(&windows)?;
        for w in &windows {
            db.codex_insert_limit_sample(w)?;
        }
        db.codex_record_limits_success(
            now,
            plan.as_deref(),
            &source_str,
            credits_count,
            credits_exp,
        )?;
        Ok(())
    })
    .await;

    state
        .refresh
        .codex_last_refresh_at
        .store(now, Ordering::Relaxed);
    state.snapshots.mark_dirty();
    Ok(())
}

/// Runs a single throttled Codex limits check during a manual `refresh_core`.
pub async fn refresh_core_step(state: &AppState) -> Option<String> {
    let settings = state.settings();
    if !settings.codex_enabled || !settings.codex_limits_enabled {
        return None;
    }
    let now = chrono::Utc::now().timestamp();
    let last = state.refresh.codex_last_refresh_at.load(Ordering::Relaxed);
    if now - last < 30 {
        return None;
    }
    match refresh_once(state).await {
        Ok(()) => None,
        Err(err) => {
            let msg = err.user_message();
            let status = err.status_str().to_string();
            let db = state.db.clone();
            let msg_clone = msg.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = db.codex_record_limits_error(&msg_clone, now, &status);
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
            let poll_secs = settings.codex_poll_interval_secs.clamp(60, 3600);
            let enabled = settings.codex_enabled
                && settings.codex_limits_enabled
                && resolve_codex_root(&settings.codex_config_dir)
                    .as_deref()
                    .is_some_and(is_codex_detected);

            if enabled && !reschedule_only {
                match refresh_once(&state).await {
                    Ok(()) => {
                        backoff_secs = None;
                    }
                    Err(err) => {
                        let now = chrono::Utc::now().timestamp();
                        let msg = err.user_message();
                        let status = err.status_str().to_string();
                        let db = state.db.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = db.codex_record_limits_error(&msg, now, &status);
                        })
                        .await;
                        state.snapshots.mark_dirty();

                        backoff_secs = match err {
                            CodexLimitsError::RateLimited {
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
    use crate::db::Db;
    use tempfile::TempDir;

    fn make_jwt(claims_json: &str) -> String {
        fn b64url(data: &[u8]) -> String {
            const TABLE: &[u8; 64] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
            let mut out = String::new();
            let mut i = 0;
            while i < data.len() {
                let b0 = data[i];
                let b1 = if i + 1 < data.len() { data[i + 1] } else { 0 };
                let b2 = if i + 2 < data.len() { data[i + 2] } else { 0 };
                out.push(TABLE[(b0 >> 2) as usize] as char);
                out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
                if i + 1 < data.len() {
                    out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
                }
                if i + 2 < data.len() {
                    out.push(TABLE[(b2 & 0x3f) as usize] as char);
                }
                i += 3;
            }
            out
        }
        format!(
            "{}.{}.sig",
            b64url(br#"{"alg":"RS256"}"#),
            b64url(claims_json.as_bytes())
        )
    }

    #[test]
    fn discovers_auth_json_jwt_claims_and_detects_api_key_or_expired() {
        let dir = TempDir::new().expect("tempdir");
        let future_exp = chrono::Utc::now().timestamp() + 3600;
        let jwt = make_jwt(&format!(
            r#"{{"exp":{future_exp},"https://api.openai.com/auth":{{"chatgpt_plan_type":"pro","chatgpt_account_id":"acct_123","chatgpt_account_is_fedramp":true}}}}"#
        ));
        std::fs::write(
            dir.path().join("auth.json"),
            format!(
                r#"{{"OPENAI_API_KEY":null,"tokens":{{"id_token":"{jwt}","access_token":"tok_abc","account_id":"acct_123"}}}}"#
            ),
        )
        .expect("write");

        let settings = Settings {
            codex_config_dir: dir.path().to_string_lossy().to_string(),
            ..Settings::default()
        };
        let creds = discover_credentials(&settings).expect("creds");
        assert_eq!(creds.access_token.as_str(), "tok_abc");
        assert_eq!(creds.account_id.as_deref(), Some("acct_123"));
        assert!(creds.fedramp);
        assert_eq!(creds.plan_label.as_deref(), Some("Pro 200"));

        // API-key-only session
        std::fs::write(
            dir.path().join("auth.json"),
            r#"{"OPENAI_API_KEY":"sk-test","tokens":null}"#,
        )
        .expect("write");
        assert_eq!(
            discover_credentials(&settings).err(),
            Some(CodexLimitsError::ApiKeySession)
        );

        // Expired JWT
        let expired_jwt = make_jwt(r#"{"exp":1000}"#);
        std::fs::write(
            dir.path().join("auth.json"),
            format!(r#"{{"tokens":{{"id_token":"{expired_jwt}","access_token":"tok_old"}}}}"#),
        )
        .expect("write");
        assert_eq!(
            discover_credentials(&settings).err(),
            Some(CodexLimitsError::TokenExpired)
        );
    }

    #[test]
    fn resolves_config_toml_base_url_and_endpoints() {
        let dir = TempDir::new().expect("tempdir");
        std::fs::write(
            dir.path().join("config.toml"),
            "# comment\nchatgpt_base_url = \"https://chatgpt.com/\"\n",
        )
        .expect("write");
        let settings = Settings {
            codex_config_dir: dir.path().to_string_lossy().to_string(),
            ..Settings::default()
        };
        let (u, c) = resolve_usage_endpoints(&settings).expect("endpoints");
        assert_eq!(u, "https://chatgpt.com/backend-api/wham/usage");
        assert_eq!(
            c,
            "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits"
        );

        std::fs::write(
            dir.path().join("config.toml"),
            "chatgpt_base_url = \"https://custom.example.com\"\n",
        )
        .expect("write");
        let (u2, c2) = resolve_usage_endpoints(&settings).expect("endpoints");
        assert_eq!(u2, "https://custom.example.com/api/codex/usage");
        assert_eq!(
            c2,
            "https://custom.example.com/api/codex/rate-limit-reset-credits"
        );
    }

    #[test]
    fn parses_wham_usage_additional_pools_plan_labels_and_reset_credits() {
        let now = 1_770_000_000;
        let payload = r#"{
            "plan_type": "pro_max",
            "rate_limit": {
                "limit_reached": false,
                "primary_window": {"used_percent": 12.5, "reset_at": 1770010000, "limit_window_seconds": 18000},
                "secondary_window": {"used_percent": 34.0, "reset_at": 1770500000, "limit_window_seconds": 604800}
            },
            "additional_rate_limits": [
                {
                    "limit_name": "Codex Spark",
                    "metered_feature": "codex_spark",
                    "rate_limit": {
                        "primary_window": {"used_percent": 20.0, "reset_at": 1770010000, "limit_window_seconds": 18000}
                    }
                }
            ]
        }"#;
        let (plan, windows) = parse_usage_response(payload, now).expect("parse");
        assert_eq!(plan.as_deref(), Some("Pro 500"));
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].label, "Session · 5h");
        assert_eq!(windows[1].label, "Weekly · 7d");
        assert_eq!(windows[2].label, "Codex Spark · 5h");
        assert!(windows[2].is_additional);

        assert_eq!(map_plan_label("free").as_deref(), Some("Free"));
        assert_eq!(map_plan_label("plus").as_deref(), Some("Plus"));
        assert_eq!(map_plan_label("prolite").as_deref(), Some("Pro 100"));
        assert_eq!(map_plan_label("pro").as_deref(), Some("Pro 200"));
        assert_eq!(map_plan_label("team").as_deref(), Some("Team"));

        let credits_json = r#"{
            "available_count": 2,
            "credits": [
                {"id": "c1", "status": "used", "expires_at": "2026-12-01T00:00:00Z"},
                {"id": "c2", "status": "available", "expires_at": "2026-12-18T00:39:53Z"},
                {"id": "c3", "status": "available", "expires_at": "2026-12-25T00:00:00Z"}
            ]
        }"#;
        let (count, next_exp) = parse_reset_credits_response(credits_json, now).expect("credits");
        assert_eq!(count, 2);
        assert!(next_exp.is_some());

        // Verify atomic window replacement and stale error preservation in DB
        let dir = TempDir::new().expect("tempdir");
        let db = Db::open(&dir.path().join("test.db")).expect("db");
        db.codex_replace_limit_windows(&windows).expect("replace");
        db.codex_record_limits_error("rate limited", now + 10, "rate_limited")
            .expect("err");
        let stored = db.codex_latest_limits().expect("latest");
        assert_eq!(stored.windows.len(), 3);
        assert_eq!(stored.windows[0].status, "rate_limited");
    }
}
