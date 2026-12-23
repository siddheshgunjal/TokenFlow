//! Antigravity quota poller.
//!
//! Precedence is controlled by `settings.antigravity_quota_source`:
//! - `"auto"` (default): Local Language Server RPC → `agy` CLI → keychain OAuth.
//! - `"rpc"` / `"cli"` / `"oauth"`: pin a single source.
//!
//! Independently of quota polling, [`read_shared_session`] surfaces the
//! Antigravity CLI/IDE/App's shared keychain login so the provider can show
//! the signed-in account without a separate TokenFlow sign-in.
//!
//! The RPC and CLI paths are best-effort: they depend on a running Antigravity
//! app/IDE or an installed `agy` CLI, neither of which is guaranteed. Any
//! failure falls through to the next source (or to `"auto"`'s next option) and
//! is recorded via `antigravity_record_limits_error` so the UI can surface it.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::Value;

use crate::{
    antigravity::db_parser,
    google_oauth,
    models::AntigravityLimitWindowStored,
    secrets::{self, SecretStore, ANTIGRAVITY_OAUTH_ACCOUNT},
    state::AppState,
};

const RPC_QUOTA_METHOD: &str =
    "/exa.language_server_pb.LanguageServerService/RetrieveUserQuotaSummary";
const RPC_STATUS_METHOD: &str = "/exa.language_server_pb.LanguageServerService/GetUserStatus";

/// A resolved quota snapshot ready to persist.
struct QuotaPayload {
    windows: Vec<AntigravityLimitWindowStored>,
    plan_label: Option<String>,
    account_email: Option<String>,
    credential_source: &'static str,
    source_detail: Option<String>,
}

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("TokenFlow/AntigravityLimits")
        .build()
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Lenient quota-bucket normalization
// ---------------------------------------------------------------------------

/// Display labels name the *used* quantity. Upstream buckets sometimes name
/// the remaining quantity instead (the `agy` CLI's "Weekly Limit Remaining");
/// strip that trailing qualifier so the stored label never implies the
/// inverse of `used_percent`.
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

fn parse_reset(value: Option<&Value>, now: i64) -> Option<i64> {
    let v = value?;
    if let Some(n) = v.as_i64() {
        // Heuristic: > 1e12 is milliseconds, otherwise seconds.
        return Some(if n > 1_000_000_000_000 { n / 1000 } else { n });
    }
    if let Some(s) = v.as_str() {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
            return Some(dt.timestamp());
        }
        if let Ok(n) = s.parse::<i64>() {
            return Some(if n > 1_000_000_000_000 { n / 1000 } else { n });
        }
    }
    let _ = now;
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
) -> Option<AntigravityLimitWindowStored> {
    // Explicit used-percentage keys win. The `agy` CLI reports the inverse
    // (`remaining_fraction`); that path must bypass the fraction heuristic
    // below so a nearly-unused bucket (e.g. 99.9% remaining) is not
    // misread as a percentage.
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

    // The `agy` CLI names the window ("weekly") instead of giving minutes.
    let window_secs = match bucket.get("window").and_then(|v| v.as_str()) {
        Some("weekly") => 604_800,
        Some("daily") => 86_400,
        _ => {
            let window_minutes = first_number(
                bucket,
                &["windowMinutes", "window_minutes", "durationMinutes"],
            )
            .unwrap_or(300.0);
            (window_minutes * 60.0) as i64
        }
    };

    let resets_at = parse_reset(
        bucket
            .get("resetTime")
            .or_else(|| bucket.get("resetsAt"))
            .or_else(|| bucket.get("reset_time")),
        now,
    );

    Some(AntigravityLimitWindowStored {
        window_id: format!(
            "{}:{}",
            group_name.unwrap_or("default"),
            bucket
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or(&sort_order.to_string())
        ),
        window_kind: classify_kind(window_secs).to_string(),
        group_name: group_name.map(|s| s.to_string()),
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
        resets_at,
        reset_description: bucket
            .get("resetDescription")
            .or_else(|| bucket.get("description"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        show_meter: true,
        source: source.to_string(),
        status: "ok".to_string(),
        sampled_at: now,
    })
}

/// Extracts `groups[].buckets[]` from the various payload shapes the RPC, CLI,
/// and Cloud Code Assist endpoints produce.
fn normalize_quota_windows(
    value: &Value,
    source: &str,
    now: i64,
) -> Vec<AntigravityLimitWindowStored> {
    let groups = value
        .get("groups")
        .or_else(|| value.get("data").and_then(|d| d.get("groups")))
        .or_else(|| {
            value
                .get("command")
                .and_then(|c| c.get("data"))
                .and_then(|d| d.get("groups"))
        })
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
            .or_else(|| group.get("group"))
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
// Source 1: Local Language Server RPC
// ---------------------------------------------------------------------------

struct RpcEndpoint {
    port: u16,
    csrf: String,
    kind: String,
}

/// Discovers a running Antigravity language server and its CSRF token.
fn discover_rpc_endpoint() -> Option<RpcEndpoint> {
    let output = std::process::Command::new("ps")
        .args(["-ax", "-o", "pid=,command="])
        .output()
        .ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();

    // Prioritize app → cli → ide when choosing which process to borrow CSRF from.
    let mut candidates: Vec<(u8, String)> = Vec::new();
    for line in stdout.lines() {
        let lower = line.to_ascii_lowercase();
        let priority = if lower.contains("antigravity") && lower.contains(" app") {
            0
        } else if lower.contains("antigravity-cli") || lower.contains(" agy ") {
            1
        } else if lower.contains("antigravity") {
            2
        } else {
            continue;
        };
        candidates.push((priority, line.to_string()));
    }
    candidates.sort_by_key(|(p, _)| *p);

    for (_, line) in candidates {
        if let Some(csrf) = extract_csrf(&line) {
            // Port discovery: prefer an explicit --port, else the hub json.
            let port = extract_port(&line).or_else(hub_json_port)?;
            let kind = if line.contains("antigravity-cli") {
                "cli"
            } else {
                "app"
            };
            return Some(RpcEndpoint {
                port,
                csrf,
                kind: kind.to_string(),
            });
        }
    }
    None
}

fn extract_csrf(command_line: &str) -> Option<String> {
    for token in command_line.split_whitespace() {
        if let Some(value) = token.strip_prefix("--csrf_token=") {
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    // Token may be passed as a separate argv element.
    let mut iter = command_line.split_whitespace();
    while let Some(token) = iter.next() {
        if token == "--csrf_token" {
            if let Some(value) = iter.next() {
                if !value.is_empty() {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

fn extract_port(command_line: &str) -> Option<u16> {
    let mut iter = command_line.split_whitespace();
    while let Some(token) = iter.next() {
        if let Some(value) = token.strip_prefix("--port=") {
            if let Ok(port) = value.parse() {
                return Some(port);
            }
        } else if token == "--port" || token == "--app-port" {
            if let Some(value) = iter.next() {
                if let Ok(port) = value.parse() {
                    return Some(port);
                }
            }
        }
    }
    None
}

fn hub_json_port() -> Option<u16> {
    let home = crate::claude::parser::home_dir()?;
    let daemon = home.join(".gemini").join("antigravity").join("daemon");
    let entries = std::fs::read_dir(daemon).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if let Some(rest) = name.strip_prefix("hub_") {
            if let Some(port_str) = rest.strip_suffix(".json") {
                if let Ok(port) = port_str.parse() {
                    return Some(port);
                }
            }
        }
    }
    None
}

async fn fetch_via_rpc(endpoint: &RpcEndpoint) -> Result<QuotaPayload, String> {
    let client = http_client();
    let url = format!("http://127.0.0.1:{}{}", endpoint.port, RPC_QUOTA_METHOD);
    let response = client
        .post(&url)
        .header("connect-protocol-version", "1")
        .header("content-type", "application/json")
        .header("x-codeium-csrf-token", &endpoint.csrf)
        .body(r#"{"forceRefresh": true}"#)
        .send()
        .await
        .map_err(|e| format!("Antigravity RPC request failed: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("Antigravity RPC returned {}", response.status()));
    }
    let value: Value = response
        .json()
        .await
        .map_err(|e| format!("Antigravity RPC response was not JSON: {e}"))?;

    // GetUserStatus is best-effort for email/plan.
    let (plan, email) = fetch_rpc_status(client, endpoint)
        .await
        .unwrap_or((None, None));

    let now = chrono::Utc::now().timestamp();
    let windows = normalize_quota_windows(&value, "rpc", now);
    if windows.is_empty() {
        return Err("Antigravity RPC returned no quota buckets".to_string());
    }
    Ok(QuotaPayload {
        windows,
        plan_label: plan,
        account_email: email,
        credential_source: "rpc",
        source_detail: Some(endpoint.kind.clone()),
    })
}

async fn fetch_rpc_status(
    client: reqwest::Client,
    endpoint: &RpcEndpoint,
) -> Result<(Option<String>, Option<String>), String> {
    let url = format!("http://127.0.0.1:{}{}", endpoint.port, RPC_STATUS_METHOD);
    let response = client
        .post(&url)
        .header("connect-protocol-version", "1")
        .header("content-type", "application/json")
        .header("x-codeium-csrf-token", &endpoint.csrf)
        .body("{}")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("status {}", response.status()));
    }
    let value: Value = response.json().await.map_err(|e| e.to_string())?;
    let email = value
        .get("accountEmail")
        .or_else(|| value.get("email"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let plan = value
        .get("planLabel")
        .or_else(|| value.get("plan"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Ok((plan, email))
}

// ---------------------------------------------------------------------------
// Source 2: `agy` CLI
// ---------------------------------------------------------------------------

async fn fetch_via_cli() -> Result<QuotaPayload, String> {
    let agy = db_parser::find_agy_cli().ok_or("agy CLI not found on PATH")?;

    // Require >= 1.1.11; older builds treat `/usage` as a prompt.
    let version = tokio::process::Command::new(&agy)
        .arg("--version")
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .output()
        .await
        .map_err(|e| format!("agy --version failed: {e}"))?;
    let version_text = String::from_utf8_lossy(&version.stdout).to_string();
    if !version_ok(&version_text) {
        return Err(format!(
            "agy version too old or unparseable: {version_text}"
        ));
    }

    let uses_json_flag = version_ge(&version_text, (1, 5, 22));
    let run = if uses_json_flag {
        tokio::process::Command::new(&agy)
            .arg("usage")
            .arg("--json")
            .output()
    } else {
        tokio::process::Command::new(&agy)
            .arg("-p")
            .arg("/usage")
            .arg("--output-format")
            .arg("json")
            .output()
    };
    let output = tokio::time::timeout(Duration::from_secs(20), run)
        .await
        .map_err(|_| "agy usage timed out")?
        .map_err(|e| format!("agy usage failed: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "agy usage exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let value: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("agy usage output was not JSON: {e}"))?;
    let now = chrono::Utc::now().timestamp();
    let windows = normalize_quota_windows(&value, "cli", now);
    if windows.is_empty() {
        return Err("agy usage returned no quota buckets".to_string());
    }
    Ok(QuotaPayload {
        windows,
        plan_label: None,
        account_email: None,
        credential_source: "cli",
        source_detail: None,
    })
}

fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    // Skip any program-name prefix (e.g. "agy ") and parse the first dotted
    // numeric version found.
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let slice = &text[start..];
    let cleaned: String = slice
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let mut parts = cleaned.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

fn version_ok(text: &str) -> bool {
    parse_version(text).is_some_and(|v| v >= (1, 1, 11))
}

fn version_ge(text: &str, target: (u64, u64, u64)) -> bool {
    parse_version(text).is_some_and(|v| v >= target)
}

// ---------------------------------------------------------------------------
// Shared Antigravity login (CLI / IDE / desktop app)
// ---------------------------------------------------------------------------

/// Antigravity's CLI, IDE, and desktop app share one Google login that
/// Antigravity's unified OAuth flow writes to the OS keychain under service
/// `gemini`, account `antigravity-unified`. TokenFlow only reads this entry —
/// it never copies or modifies it — so the provider can surface the signed-in
/// account without requiring a separate TokenFlow sign-in.
const SHARED_SESSION_SERVICE: &str = "gemini";
const SHARED_SESSION_ACCOUNT: &str = "antigravity-unified";

/// The subset of Antigravity's shared keychain entry TokenFlow needs.
pub struct SharedSession {
    /// The signed-in Google account (`id_token_email`).
    pub email: Option<String>,
}

/// Reads Antigravity's shared login from the OS keychain. `None` when the
/// entry is absent, unreadable, or malformed — none of which is an error for
/// the caller (the provider simply falls back to its other sources).
pub fn read_shared_session() -> Option<SharedSession> {
    let entry = keyring::Entry::new(SHARED_SESSION_SERVICE, SHARED_SESSION_ACCOUNT).ok()?;
    let raw = entry.get_password().ok()?;
    parse_shared_session(&raw)
}

/// Pure parsing half of [`read_shared_session`], kept testable without a
/// live keychain. Token expiry is deliberately not surfaced: Antigravity's
/// own tools refresh the token on their next run, and TokenFlow never uses
/// the token directly (quota flows through the RPC/CLI sources).
fn parse_shared_session(raw: &str) -> Option<SharedSession> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let email = value
        .get("id_token_email")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Some(SharedSession { email })
}

// ---------------------------------------------------------------------------
// Source 3: TokenFlow keychain Google OAuth
// ---------------------------------------------------------------------------

async fn fetch_via_oauth(_state: &AppState) -> Result<QuotaPayload, String> {
    let store = secrets::KeyringStore::new();
    let cred_json = store
        .get(ANTIGRAVITY_OAUTH_ACCOUNT)
        .map_err(|e| format!("keychain read failed: {e}"))?
        .ok_or_else(|| "no Antigravity Google sign-in in the keychain".to_string())?;
    let cred: google_oauth::GoogleOAuthCredential = serde_json::from_str(&cred_json)
        .map_err(|e| format!("stored credential is malformed: {e}"))?;

    let client = http_client();
    let cred = google_oauth::ensure_fresh(&client, &cred)
        .await
        .map_err(|e| e.to_string())?;
    let email = cred.email.clone();

    let value = google_oauth::cloudcode_request_with_fallback(
        &client,
        &cred,
        "retrieveUserQuotaSummary",
        serde_json::json!({}),
    )
    .await
    .map_err(|e| e.to_string())?;

    let now = chrono::Utc::now().timestamp();
    let windows = normalize_quota_windows(&value, "oauth", now);
    if windows.is_empty() {
        return Err("Cloud Code Assist returned no quota buckets".to_string());
    }
    Ok(QuotaPayload {
        windows,
        plan_label: value
            .get("planLabel")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        account_email: email,
        credential_source: "keychain_oauth",
        source_detail: Some("oauth".to_string()),
    })
}

// ---------------------------------------------------------------------------
// Orchestration
// ---------------------------------------------------------------------------

/// Ordered list of quota sources to attempt for the configured precedence.
fn source_order(quota_source: &str) -> Vec<&'static str> {
    match quota_source {
        "rpc" => vec!["rpc"],
        "cli" => vec!["cli"],
        "oauth" => vec!["oauth"],
        _ => vec!["rpc", "cli", "oauth"], // "auto"
    }
}

/// Runs the configured quota sources in precedence order and persists the first
/// success. Returns `None` on success, or the final error message to record.
pub async fn refresh_antigravity_limits(state: &AppState) -> Option<String> {
    let settings = state.settings();
    let order = source_order(&settings.antigravity_quota_source);
    let now = chrono::Utc::now().timestamp();
    let mut last_error = String::from("no Antigravity quota source succeeded");

    for source in order {
        let result = match source {
            "rpc" => match discover_rpc_endpoint() {
                Some(endpoint) => fetch_via_rpc(&endpoint).await,
                None => Err("no Antigravity language server process found".to_string()),
            },
            "cli" => fetch_via_cli().await,
            "oauth" => fetch_via_oauth(state).await,
            _ => Err("unknown quota source".to_string()),
        };

        match result {
            Ok(payload) => {
                let db = &state.db;
                if db
                    .antigravity_replace_limit_windows(&payload.windows)
                    .is_err()
                {
                    last_error = "failed to persist Antigravity quota windows".to_string();
                    continue;
                }
                for window in &payload.windows {
                    let _ = db.antigravity_insert_limit_sample(window);
                }
                let _ = db.antigravity_record_limits_success(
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

    let _ = state.db.antigravity_record_limits_error(&last_error, now);
    Some(last_error)
}

/// Best-effort quota refresh for the dashboard's manual Refresh button.
/// Skipped when the provider or quota polling is disabled and throttled to
/// one poll per 30 s so double-clicks never fan out into repeated provider
/// requests.
pub async fn refresh_core_step(state: &AppState) -> Option<String> {
    let settings = state.settings();
    if !settings.antigravity_enabled || !settings.antigravity_limits_enabled {
        return None;
    }
    let now = chrono::Utc::now().timestamp();
    let last = state
        .refresh
        .antigravity_last_refresh_at
        .load(Ordering::Relaxed);
    if now - last < 30 {
        return None;
    }
    state
        .refresh
        .antigravity_last_refresh_at
        .store(now, Ordering::Relaxed);
    refresh_antigravity_limits(state).await
}

pub fn spawn_worker(state: AppState) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(6)).await;
        let mut settings_rx = state.subscribe_settings();
        let mut backoff_secs: u64 = 0;
        let mut reschedule_only = false;

        loop {
            let settings = state.settings();
            let poll_interval = settings.antigravity_poll_interval_secs.clamp(60, 3600);
            let mut sleep_secs = poll_interval;

            if settings.antigravity_enabled
                && settings.antigravity_limits_enabled
                && !reschedule_only
            {
                let err = refresh_antigravity_limits(&state).await;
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
    fn source_order_maps_precedence() {
        assert_eq!(source_order("auto"), vec!["rpc", "cli", "oauth"]);
        assert_eq!(source_order("rpc"), vec!["rpc"]);
        assert_eq!(source_order("cli"), vec!["cli"]);
        assert_eq!(source_order("oauth"), vec!["oauth"]);
    }

    #[test]
    fn normalizes_cli_groups_and_buckets_shape() {
        let value = serde_json::json!({
            "command": { "data": { "groups": [ {
                "name": "gemini",
                "buckets": [
                    { "id": "b1", "usedPercent": 42.0, "windowMinutes": 300, "resetTime": 1700003600 },
                    { "id": "b2", "usedPercent": 0.12, "windowMinutes": 10080, "resetTime": 1700600000 }
                ]
            } ] } }
        });
        let windows = normalize_quota_windows(&value, "cli", 1700000000);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].window_kind, "session");
        assert_eq!(windows[0].window_secs, 300 * 60);
        assert!((windows[0].used_percent - 42.0).abs() < 1e-9);
        // 0.12 fraction becomes 12%.
        assert!((windows[1].used_percent - 12.0).abs() < 1e-9);
        assert_eq!(windows[1].window_kind, "weekly");
    }

    #[test]
    fn normalizes_agy_usage_json_shape() {
        // Verbatim shape of `agy usage --json` output (1.5.x).
        let value = serde_json::json!({
            "status": "SUCCESS",
            "command": { "name": "usage", "data": { "groups": [ {
                "name": "Gemini Models",
                "buckets": [ {
                    "id": "gemini-weekly",
                    "name": "Weekly Limit Remaining",
                    "description": "You have used some of your weekly limit.",
                    "window": "weekly",
                    "remaining_fraction": 0.9799032211303711,
                    "reset_time": "2026-12-23T19:50:29Z"
                } ]
            } ] } }
        });
        let windows = normalize_quota_windows(&value, "cli", 1700000000);
        assert_eq!(windows.len(), 1);
        let w = &windows[0];
        assert_eq!(w.window_id, "Gemini Models:gemini-weekly");
        assert_eq!(w.window_kind, "weekly");
        assert_eq!(w.window_secs, 604_800);
        assert!((w.used_percent - 2.009677886962889).abs() < 1e-6);
        // Label is canonicalized to the used quantity (trailing
        // " Remaining" stripped at ingestion).
        assert_eq!(w.label, "Weekly Limit");
        assert_eq!(
            w.resets_at,
            Some(
                chrono::DateTime::parse_from_rfc3339("2026-12-23T19:50:29Z")
                    .unwrap()
                    .timestamp()
            )
        );
        assert_eq!(
            w.reset_description.as_deref(),
            Some("You have used some of your weekly limit.")
        );
    }

    #[test]
    fn canonical_label_strips_remaining_qualifier() {
        assert_eq!(canonical_label("Weekly Limit Remaining"), "Weekly Limit");
        assert_eq!(canonical_label("Weekly limit remaining"), "Weekly limit");
        assert_eq!(canonical_label("Gemini 3 Pro"), "Gemini 3 Pro");
        assert_eq!(canonical_label("  Weekly Limit  "), "Weekly Limit");
        assert_eq!(canonical_label("Remaining"), "Remaining");
    }

    #[test]
    fn remaining_fraction_bypasses_percentage_heuristic() {
        // 99.9% remaining must read as 0.1% used, not 10%.
        let bucket = serde_json::json!({ "remaining_fraction": 0.999 });
        let windows = normalize_quota_windows(
            &serde_json::json!({ "groups": [ { "buckets": [bucket] } ] }),
            "cli",
            1700000000,
        );
        assert_eq!(windows.len(), 1);
        assert!((windows[0].used_percent - 0.1).abs() < 1e-9);
    }

    #[test]
    fn parses_shared_session_payload() {
        let raw = serde_json::json!({
            "token": {
                "access_token": "ya29.fake",
                "token_type": "Bearer",
                "refresh_token": "1//fake",
                "expiry": "2999-12-17T02:00:23.57214937+05:30"
            },
            "auth_method": "consumer",
            "unified": true,
            "id_token_email": "someone@example.com"
        })
        .to_string();
        let session = parse_shared_session(&raw).expect("valid payload");
        assert_eq!(session.email.as_deref(), Some("someone@example.com"));

        assert!(parse_shared_session("not json").is_none());
        // A payload without the expected fields still yields a (featureless)
        // session rather than an error — absence of email is tolerated.
        assert!(parse_shared_session("{}").is_some());
    }

    #[test]
    fn version_gating_requires_1_1_11_and_detects_json_flag() {
        assert!(version_ok("agy 1.1.11"));
        assert!(!version_ok("agy 1.0.9"));
        assert!(version_ge("agy 1.5.22", (1, 5, 22)));
        assert!(!version_ge("agy 1.5.21", (1, 5, 22)));
    }

    /// Live check against the real OS keychain: verifies the keyring crate's
    /// no-`target`-attribute fallback finds Antigravity's shared entry
    /// (service `gemini`, account `antigravity-unified`). Run with
    /// `cargo test live_shared_session -- --ignored` on a machine signed in to
    /// Antigravity.
    #[test]
    #[ignore = "requires a live Antigravity login in the OS keychain"]
    fn live_shared_session_is_readable() {
        let session =
            read_shared_session().expect("no shared Antigravity session in the OS keychain");
        println!("email={:?}", session.email);
        assert!(session.email.is_some());
    }
}
