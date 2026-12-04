use std::{
    path::PathBuf,
    sync::atomic::Ordering,
    time::{Duration, UNIX_EPOCH},
};

use chrono::DateTime;
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::{
    claude::parser::{home_dir, is_claude_detected, resolve_claude_root},
    models::ClaudeLimitWindowStored,
    settings::Settings,
    state::AppState,
};

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage?cedar_ember=1";
const ANTHROPIC_BETA: &str = "oauth-2025-04-20";
const CLAUDE_CLI_USER_AGENT: &str = "claude-cli/2.1.280 (external, cli)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum CredentialSource {
    Env,
    File,
    WinCred,
    Keychain,
}

impl CredentialSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Env => "env",
            Self::File => "file",
            Self::WinCred => "wincred",
            Self::Keychain => "keychain",
        }
    }
}

pub struct ClaudeCredentials {
    pub access_token: Zeroizing<String>,
    pub expires_at: Option<i64>,
    pub plan_label: Option<String>,
    pub source: CredentialSource,
    #[allow(dead_code)]
    pub file_mtime: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeLimitsError {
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

impl ClaudeLimitsError {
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
            Self::NotFound => "Claude credentials not found.".to_string(),
            Self::TokenExpired => "Open Claude once to refresh sign-in.".to_string(),
            Self::ApiKeySession => {
                "Exact limits are only available for Claude subscription sign-ins.".to_string()
            }
            Self::RateLimited { .. } => {
                "Anthropic rate-limited the last check; retrying automatically.".to_string()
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

pub fn discover_credentials(settings: &Settings) -> Result<ClaudeCredentials, ClaudeLimitsError> {
    if let Ok(tok) = std::env::var("CLAUDE_CODE_OAUTH_TOKEN") {
        let trimmed = tok.trim();
        if !trimmed.is_empty() {
            return Ok(ClaudeCredentials {
                access_token: Zeroizing::new(trimmed.to_string()),
                expires_at: None,
                plan_label: None,
                source: CredentialSource::Env,
                file_mtime: None,
            });
        }
    }

    if let Some(creds) = read_credentials_files(settings) {
        return Ok(creds);
    }

    #[cfg(target_os = "windows")]
    if let Some(creds) = read_windows_credentials() {
        return Ok(creds);
    }

    #[cfg(target_os = "macos")]
    if let Some(creds) = read_macos_keychain_credentials() {
        return Ok(creds);
    }

    Err(ClaudeLimitsError::NotFound)
}

fn credential_file_candidates(settings: &Settings) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(root) = resolve_claude_root(&settings.claude_config_dir) {
        paths.push(root.join(".credentials.json"));
    }
    if let Ok(env_dir) = std::env::var("CLAUDE_CONFIG_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed).join(".credentials.json");
            if !paths.contains(&p) {
                paths.push(p);
            }
        }
    }
    if let Some(home) = home_dir() {
        let p = home.join(".claude").join(".credentials.json");
        if !paths.contains(&p) {
            paths.push(p);
        }
    }
    paths
}

fn read_credentials_files(settings: &Settings) -> Option<ClaudeCredentials> {
    let mut best: Option<(i64, PathBuf)> = None;
    for path in credential_file_candidates(settings) {
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if best.as_ref().is_none_or(|(m, _)| mtime > *m) {
            best = Some((mtime, path));
        }
    }

    let (mtime, path) = best?;
    let raw = std::fs::read_to_string(&path).ok()?;
    parse_credentials_json(&raw, CredentialSource::File, Some(mtime))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CredentialEnvelope {
    claude_ai_oauth: Option<OAuthPayload>,
    access_token: Option<String>,
    expires_at: Option<serde_json::Value>,
    subscription_type: Option<String>,
    rate_limit_tier: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OAuthPayload {
    access_token: Option<String>,
    expires_at: Option<serde_json::Value>,
    subscription_type: Option<String>,
    rate_limit_tier: Option<String>,
}

pub fn parse_credentials_json(
    raw: &str,
    source: CredentialSource,
    file_mtime: Option<i64>,
) -> Option<ClaudeCredentials> {
    let env: CredentialEnvelope = serde_json::from_str(raw).ok()?;
    let (token, expires_val, sub_type, tier) = if let Some(inner) = env.claude_ai_oauth {
        (
            inner.access_token?,
            inner.expires_at,
            inner.subscription_type,
            inner.rate_limit_tier,
        )
    } else {
        (
            env.access_token?,
            env.expires_at,
            env.subscription_type,
            env.rate_limit_tier,
        )
    };

    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }

    let expires_at = expires_val.and_then(parse_timestamp_value);
    let plan_label = format_plan_label(sub_type.as_deref(), tier.as_deref());

    Some(ClaudeCredentials {
        access_token: Zeroizing::new(trimmed.to_string()),
        expires_at,
        plan_label,
        source,
        file_mtime,
    })
}

fn parse_timestamp_value(v: serde_json::Value) -> Option<i64> {
    match v {
        serde_json::Value::Number(n) => {
            let raw = n.as_i64()?;
            // Heuristic: > 1e12 is milliseconds
            if raw > 1_000_000_000_000 {
                Some(raw / 1000)
            } else {
                Some(raw)
            }
        }
        serde_json::Value::String(s) => DateTime::parse_from_rfc3339(s.trim())
            .ok()
            .map(|dt| dt.timestamp())
            .or_else(|| s.trim().parse::<i64>().ok()),
        _ => None,
    }
}

pub fn format_plan_label(sub_type: Option<&str>, tier: Option<&str>) -> Option<String> {
    let sub = sub_type.map(str::trim).filter(|s| !s.is_empty())?;
    let low = sub.to_ascii_lowercase();
    let base = if low.contains("max") {
        "Max plan"
    } else if low.contains("pro") {
        "Pro plan"
    } else if low.contains("team") {
        "Team plan"
    } else if low.contains("enterprise") {
        "Enterprise"
    } else {
        sub
    };
    if let Some(t) = tier.map(str::trim).filter(|s| !s.is_empty()) {
        if t.to_ascii_lowercase().contains("20x") {
            return Some(format!("{base} · 20x"));
        }
        if t.to_ascii_lowercase().contains("5x") {
            return Some(format!("{base} · 5x"));
        }
    }
    Some(base.to_string())
}

#[cfg(target_os = "macos")]
fn read_macos_keychain_credentials() -> Option<ClaudeCredentials> {
    let output = std::process::Command::new("security")
        .args([
            "find-generic-password",
            "-s",
            "Claude Code-credentials",
            "-w",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8(output.stdout).ok()?;
    parse_credentials_json(raw.trim(), CredentialSource::Keychain, None)
}

#[cfg(target_os = "windows")]
fn read_windows_credentials() -> Option<ClaudeCredentials> {
    let user = std::env::var("USERNAME").unwrap_or_default();
    let mut targets = vec!["Claude Code-credentials".to_string()];
    if !user.is_empty() {
        targets.push(format!("Claude Code-credentials:{user}"));
        targets.push(format!("Claude Code-credentials/{user}"));
    }
    for target in targets {
        if let Ok(entry) = keyring::Entry::new(&target, &user) {
            if let Ok(secret) = entry.get_password() {
                if let Some(creds) =
                    parse_credentials_json(&secret, CredentialSource::WinCred, None)
                {
                    return Some(creds);
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedUsageWindow {
    pub used_percent: f64,
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedUsageResponse {
    pub five_hour: Option<ParsedUsageWindow>,
    pub seven_day: Option<ParsedUsageWindow>,
}

pub fn parse_usage_response(raw: &str) -> Result<ParsedUsageResponse, ClaudeLimitsError> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| ClaudeLimitsError::Http {
            status: None,
            message: format!("Invalid usage JSON: {e}"),
        })?;

    Ok(ParsedUsageResponse {
        five_hour: val.get("five_hour").and_then(parse_single_window),
        seven_day: val.get("seven_day").and_then(parse_single_window),
    })
}

fn parse_single_window(v: &serde_json::Value) -> Option<ParsedUsageWindow> {
    let obj = v.as_object()?;
    let pct_val = obj.get("utilization").or_else(|| obj.get("percent"))?;
    let used_percent = pct_val.as_f64()?.clamp(0.0, 100.0);
    let resets_at = obj
        .get("resets_at")
        .cloned()
        .and_then(parse_timestamp_value);
    Some(ParsedUsageWindow {
        used_percent,
        resets_at,
    })
}

pub fn build_http_client() -> Result<reqwest::Client, crate::error::AppError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(1)
        .pool_idle_timeout(Duration::from_secs(30))
        .build()
        .map_err(|err| crate::error::AppError::Config(format!("Claude HTTP client error: {err}")))
}

fn resolve_usage_url() -> String {
    if let Ok(raw) = std::env::var("TOKENFLOW_CLAUDE_USAGE_URL") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            if let Ok(parsed) = reqwest::Url::parse(trimmed) {
                let host = parsed.host_str().unwrap_or_default();
                let is_loopback = matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]");
                if parsed.scheme() == "https" || (parsed.scheme() == "http" && is_loopback) {
                    return trimmed.to_string();
                }
            }
        }
    }
    USAGE_URL.to_string()
}

pub async fn fetch_exact_limits(
    client: &reqwest::Client,
    creds: &ClaudeCredentials,
    now: i64,
) -> Result<ParsedUsageResponse, ClaudeLimitsError> {
    if let Some(exp) = creds.expires_at {
        if exp <= now {
            return Err(ClaudeLimitsError::TokenExpired);
        }
    }

    let url = resolve_usage_url();
    let resp = client
        .get(&url)
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {}", creds.access_token.as_str()),
        )
        .header(reqwest::header::ACCEPT, "application/json")
        .header("anthropic-beta", ANTHROPIC_BETA)
        .header(reqwest::header::USER_AGENT, CLAUDE_CLI_USER_AGENT)
        .send()
        .await
        .map_err(|err| ClaudeLimitsError::Http {
            status: None,
            message: format!("Network error: {err}"),
        })?;

    let status = resp.status();
    let retry_after = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|s| s.max(60))
        .unwrap_or(60);

    let body = resp.text().await.unwrap_or_default();

    if status.as_u16() == 401 {
        return Err(ClaudeLimitsError::TokenExpired);
    }
    if matches!(status.as_u16(), 403 | 404) && body.to_ascii_lowercase().contains("api") {
        return Err(ClaudeLimitsError::ApiKeySession);
    }
    if status.as_u16() == 429 {
        return Err(ClaudeLimitsError::RateLimited {
            retry_after_secs: retry_after,
            message: truncate_str(&body, 500),
        });
    }
    if !status.is_success() {
        return Err(ClaudeLimitsError::Http {
            status: Some(status.as_u16()),
            message: format!("HTTP {}: {}", status.as_u16(), truncate_str(&body, 450)),
        });
    }

    parse_usage_response(&body)
}

pub async fn refresh_core_step(state: &AppState) -> Option<String> {
    let _guard = state.refresh.lock.lock().await;

    let settings = state.settings();
    if !settings.claude_enabled || !settings.claude_limits_enabled {
        return None;
    }
    let root = resolve_claude_root(&settings.claude_config_dir);
    let detected = root.as_deref().is_some_and(is_claude_detected);
    if !detected {
        return None;
    }

    let now = chrono::Utc::now().timestamp();
    let last = state.refresh.claude_last_refresh_at.load(Ordering::SeqCst);
    if now - last < 2 {
        return None;
    }
    state
        .refresh
        .claude_last_refresh_at
        .store(now, Ordering::SeqCst);

    let creds = match discover_credentials(&settings) {
        Ok(c) => c,
        Err(err) => {
            let msg = err.user_message();
            let _ = state
                .db
                .claude_record_limits_error(&msg, now, err.status_str());
            return Some(msg);
        }
    };

    match fetch_exact_limits(&state.claude_http, &creds, now).await {
        Ok(parsed) => {
            let plan = creds.plan_label.as_deref();
            if let Some(w) = parsed.five_hour {
                let win = ClaudeLimitWindowStored {
                    window_kind: "five_hour".to_string(),
                    used_percent: w.used_percent,
                    resets_at: w.resets_at,
                    source: "exact".to_string(),
                    status: "ok".to_string(),
                    plan_label: creds.plan_label.clone(),
                    sampled_at: now,
                };
                let _ = state.db.claude_upsert_limit_window(&win);
                let _ = state.db.claude_insert_limit_sample(&win);
            }
            if let Some(w) = parsed.seven_day {
                let win = ClaudeLimitWindowStored {
                    window_kind: "seven_day".to_string(),
                    used_percent: w.used_percent,
                    resets_at: w.resets_at,
                    source: "exact".to_string(),
                    status: "ok".to_string(),
                    plan_label: creds.plan_label.clone(),
                    sampled_at: now,
                };
                let _ = state.db.claude_upsert_limit_window(&win);
                let _ = state.db.claude_insert_limit_sample(&win);
            }
            let _ = state
                .db
                .claude_record_limits_success(now, plan, creds.source.as_str());
            None
        }
        Err(err) => {
            let msg = err.user_message();
            let _ = state
                .db
                .claude_record_limits_error(&msg, now, err.status_str());
            Some(msg)
        }
    }
}

pub fn spawn_worker(state: AppState) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let mut settings_rx = state.subscribe_settings();
        let mut backoff_secs: u64 = 0;
        // Set when the wait was interrupted by a settings save: reschedule with
        // the new settings without issuing a duplicate provider request (the
        // save path already refreshed the limits).
        let mut reschedule_only = false;

        loop {
            let settings = state.settings();
            let poll_interval = settings.claude_poll_interval_secs.clamp(60, 3600);
            let root = resolve_claude_root(&settings.claude_config_dir);
            let detected = root.as_deref().is_some_and(is_claude_detected);

            let mut sleep_secs = poll_interval;

            if settings.claude_enabled
                && settings.claude_limits_enabled
                && detected
                && !reschedule_only
            {
                let err = refresh_core_step(&state).await;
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
                    // Wake at earliest resets_at + 1s if sooner than poll_interval.
                    if let Ok(stored) = state.db.claude_latest_limits() {
                        let now = chrono::Utc::now().timestamp();
                        let earliest_reset = [
                            stored.five_hour.and_then(|w| w.resets_at),
                            stored.seven_day.and_then(|w| w.resets_at),
                        ]
                        .into_iter()
                        .flatten()
                        .filter(|&r| r > now)
                        .min();
                        if let Some(r) = earliest_reset {
                            let delta = (r - now + 1).max(5) as u64;
                            sleep_secs = sleep_secs.min(delta);
                        }
                    }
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
    fn parses_nested_and_flat_credential_shapes() {
        let nested = r#"{
            "claudeAiOauth": {
                "accessToken": "sk-ant-oat01-test",
                "expiresAt": 1900000000000,
                "subscriptionType": "max",
                "rateLimitTier": "default_claude_max_20x"
            }
        }"#;
        let c1 = parse_credentials_json(nested, CredentialSource::File, Some(100))
            .expect("nested parses");
        assert_eq!(c1.access_token.as_str(), "sk-ant-oat01-test");
        assert_eq!(c1.expires_at, Some(1_900_000_000));
        assert_eq!(c1.plan_label.as_deref(), Some("Max plan · 20x"));

        let flat = r#"{
            "accessToken": "sk-ant-oat01-flat",
            "expiresAt": 1900000000,
            "subscriptionType": "pro"
        }"#;
        let c2 = parse_credentials_json(flat, CredentialSource::File, Some(100)).expect("flat");
        assert_eq!(c2.access_token.as_str(), "sk-ant-oat01-flat");
        assert_eq!(c2.expires_at, Some(1_900_000_000));
        assert_eq!(c2.plan_label.as_deref(), Some("Pro plan"));
    }

    #[test]
    fn parses_usage_response_and_clamps_utilization() {
        let raw = r#"{
            "five_hour": { "utilization": 21, "resets_at": "2026-11-22T14:00:00Z" },
            "seven_day": { "percent": 135.5, "resets_at": 1795500000 }
        }"#;
        let parsed = parse_usage_response(raw).expect("parses");
        let fh = parsed.five_hour.expect("five_hour");
        assert!((fh.used_percent - 21.0).abs() < 1e-9);
        assert!(fh.resets_at.is_some());

        let sd = parsed.seven_day.expect("seven_day");
        assert!((sd.used_percent - 100.0).abs() < 1e-9);
        assert_eq!(sd.resets_at, Some(1_795_500_000));
    }

    #[test]
    fn skips_invalid_window_without_dropping_valid_one() {
        let raw = r#"{
            "five_hour": { "utilization": 35, "resets_at": "2026-11-22T14:00:00Z" },
            "seven_day": { "bad": true }
        }"#;
        let parsed = parse_usage_response(raw).expect("parses");
        assert!(parsed.five_hour.is_some());
        assert!(parsed.seven_day.is_none());
    }

    #[tokio::test]
    async fn expired_token_returns_token_expired_without_network() {
        let client = build_http_client().expect("client");
        let creds = ClaudeCredentials {
            access_token: Zeroizing::new("secret".to_string()),
            expires_at: Some(1_700_000_000),
            plan_label: None,
            source: CredentialSource::File,
            file_mtime: None,
        };
        let err = fetch_exact_limits(&client, &creds, 1_700_000_000)
            .await
            .expect_err("must reject expired");
        assert_eq!(err, ClaudeLimitsError::TokenExpired);
    }
}
