//! OpenCode provider: local transcript parsing from the shared CLI/Desktop
//! SQLite store, Go quota polling, and Zen pay-as-you-go credit balances.
//! Exposes the detection/snapshot/status/worker entry points used by the
//! snapshot service, commands, and `lib.rs` wiring.

pub mod credentials;
pub mod parser;

use std::time::Duration;

use crate::{
    db::Db,
    models::{
        OpenCodeLimits, OpenCodeLimitsStored, OpenCodeNamedWindow, OpenCodeSnapshot,
        OpenCodeStatus, OpenCodeUsageTotals,
    },
    pacing,
    settings::Settings,
    state::AppState,
};

/// True when a local OpenCode store (SQLite DB or legacy `auth.json`) exists.
pub fn is_opencode_detected(settings: &Settings) -> bool {
    credentials::resolve_db_path(settings).is_some() || credentials::legacy_auth_exists(settings)
}

pub fn build_opencode_snapshot(
    db: &Db,
    settings: &Settings,
    detected: bool,
    now: i64,
) -> Option<OpenCodeSnapshot> {
    if !detected || !settings.opencode_enabled {
        return None;
    }

    let today: OpenCodeUsageTotals = db.opencode_today(now).unwrap_or_default();
    let sync = db.opencode_sync_status().unwrap_or_default();
    let stored = db.opencode_latest_limits().ok();

    let plan = stored.as_ref().and_then(|s| s.plan_label.clone());
    let limits = build_limits(settings, stored.as_ref(), now);

    Some(OpenCodeSnapshot {
        detected: true,
        enabled: true,
        plan,
        account_email: stored.as_ref().and_then(|s| s.account_email.clone()),
        org_name: stored.as_ref().and_then(|s| s.org_name.clone()),
        limits,
        today,
        sync,
    })
}

fn build_limits(
    settings: &Settings,
    stored: Option<&OpenCodeLimitsStored>,
    now: i64,
) -> OpenCodeLimits {
    if settings.opencode_limits_enabled {
        let last_ok_at = stored.and_then(|s| s.last_success_at);
        let last_err = stored.and_then(|s| s.last_error.clone());
        let last_err_at = stored.and_then(|s| s.last_error_at);
        let errored_since_ok = match (last_err_at, last_ok_at) {
            (Some(e), Some(ok)) => e >= ok,
            (Some(_), None) => true,
            _ => false,
        };

        if let Some(stored) = stored {
            if !stored.windows.is_empty() {
                let named: Vec<OpenCodeNamedWindow> = stored
                    .windows
                    .iter()
                    .map(|w| OpenCodeNamedWindow {
                        id: w.window_id.clone(),
                        kind: w.window_kind.clone(),
                        label: w.label.clone(),
                        window: pacing::compute_window(
                            w.used_percent,
                            w.resets_at.unwrap_or(now),
                            w.window_secs,
                            now,
                            // Pacing is only meaningful for >= 1-day windows.
                            w.window_kind != "five_hour",
                        ),
                        show_meter: w.show_meter,
                    })
                    .collect();

                let status = if errored_since_ok {
                    "stale".to_string()
                } else {
                    "ok".to_string()
                };
                return OpenCodeLimits {
                    source: "zen_api".to_string(),
                    status,
                    has_go_plan: stored.has_go_plan,
                    windows: named,
                    updated_at: last_ok_at,
                    error: if errored_since_ok { last_err } else { None },
                };
            }

            if errored_since_ok {
                return OpenCodeLimits {
                    source: "zen_api".to_string(),
                    status: classify_error_status(last_err.as_deref()),
                    has_go_plan: stored.has_go_plan,
                    windows: Vec::new(),
                    updated_at: None,
                    error: last_err,
                };
            }

            // A successful poll with no windows is the valid "no OpenCode Go
            // plan" (Zen pay-as-you-go) state, not an error.
            return OpenCodeLimits {
                source: "zen_api".to_string(),
                status: "ok".to_string(),
                has_go_plan: stored.has_go_plan,
                windows: Vec::new(),
                updated_at: last_ok_at,
                error: None,
            };
        }
    }

    OpenCodeLimits {
        source: "local_only".to_string(),
        status: "not_configured".to_string(),
        has_go_plan: false,
        windows: Vec::new(),
        updated_at: None,
        error: None,
    }
}

fn classify_error_status(err: Option<&str>) -> String {
    let Some(msg) = err else {
        return "not_configured".to_string();
    };
    let low = msg.to_ascii_lowercase();
    if low.contains("sign-in") || low.contains("expired") || low.contains("token") {
        "token_expired".to_string()
    } else if low.contains("rate") {
        "rate_limited".to_string()
    } else if low.contains("not found") || low.contains("no credential") {
        "not_configured".to_string()
    } else {
        "stale".to_string()
    }
}

/// Resolves the Settings credential badge. A configured Go API key wins
/// over a previously stored poll source because it is sufficient for both Go
/// quota and exact Zen billing; the Console cookie remains optional.
fn resolve_credential_source(
    stored_source: Option<&str>,
    go_key_configured: bool,
    oauth_fresh: bool,
    cookie_configured: bool,
) -> String {
    if go_key_configured {
        "go_key".to_string()
    } else if let Some(source) = stored_source.filter(|source| !source.is_empty()) {
        source.to_string()
    } else if oauth_fresh {
        "oauth".to_string()
    } else if cookie_configured {
        "cookie".to_string()
    } else {
        "none".to_string()
    }
}

pub fn build_opencode_status(db: &Db, settings: &Settings) -> OpenCodeStatus {
    let now = chrono::Utc::now().timestamp();
    let db_path = credentials::resolve_db_path(settings);
    let db_found = db_path.is_some();
    let legacy_found = credentials::legacy_auth_exists(settings);

    let stored = db.opencode_latest_limits().ok();
    let limits = build_limits(settings, stored.as_ref(), now);

    let now_ms = chrono::Utc::now().timestamp_millis();
    let creds = credentials::read_credentials(settings);
    let oauth_fresh = creds
        .oauth
        .as_ref()
        .map(|oauth| !oauth.is_expired(now_ms))
        .unwrap_or(false);
    let cookie_configured = credentials::keychain_console_cookie().is_some();

    // A configured Go API key is authoritative: it is sufficient for both Go
    // quota and exact Zen billing (the Console cookie is only an optional
    // fallback), even when an older stored poll recorded OAuth.
    let credential_source = resolve_credential_source(
        stored.as_ref().and_then(|s| s.credential_source.as_deref()),
        credentials::keychain_go_key().is_some() || creds.go_key.is_some(),
        oauth_fresh,
        cookie_configured,
    );

    let account_email = stored
        .as_ref()
        .and_then(|s| s.account_email.clone())
        .or_else(|| creds.oauth.as_ref().and_then(|o| o.email.clone()));
    let org_id = stored
        .as_ref()
        .and_then(|s| s.org_id.clone())
        .or_else(|| creds.oauth.as_ref().and_then(|o| o.org_id.clone()));
    let org_name = stored
        .as_ref()
        .and_then(|s| s.org_name.clone())
        .or_else(|| creds.oauth.as_ref().and_then(|o| o.org_name.clone()));

    let enabled = settings.opencode_enabled;
    let billing_sync = db.opencode_billing_sync_status().unwrap_or_default();
    let limits_status = if enabled {
        limits.status
    } else {
        "not_configured".to_string()
    };
    let last_error = if enabled {
        stored.as_ref().and_then(|s| s.last_error.clone())
    } else {
        None
    };

    OpenCodeStatus {
        detected: db_found || legacy_found,
        enabled,
        db_found,
        credential_source,
        account_email,
        org_id,
        org_name,
        has_go_plan: stored.as_ref().map(|s| s.has_go_plan).unwrap_or(false),
        plan_label: stored.as_ref().and_then(|s| s.plan_label.clone()),
        limits_status,
        windows: limits.windows,
        last_success_at: stored.as_ref().and_then(|s| s.last_success_at),
        last_error,
        last_error_at: stored.as_ref().and_then(|s| s.last_error_at),
        resolved_data_dir: credentials::resolve_data_dir(settings)
            .map(|path| path.to_string_lossy().to_string()),
        go_api_key_configured: credentials::keychain_go_key().is_some(),
        console_cookie_configured: cookie_configured,
        billing_last_success_at: billing_sync.last_success_at,
        billing_last_error: billing_sync.last_error,
        billing_last_error_at: billing_sync.last_error_at,
    }
}

pub fn spawn_parser_worker(state: AppState) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut settings_rx = state.subscribe_settings();

        loop {
            let settings = state.settings();
            let mut indexing = false;

            if settings.opencode_enabled {
                if let Some(path) = credentials::resolve_db_path(&settings) {
                    let db = state.db.clone();
                    let now = chrono::Utc::now().timestamp();
                    let res = tokio::task::spawn_blocking(move || {
                        parser::scan_opencode_store(&db, &path, now)
                    })
                    .await;

                    match res {
                        Ok(Ok(report)) => {
                            indexing = report.indexing;
                            tracing::debug!(
                                turns_changed = report.turns_changed,
                                source_kind = ?report.source_kind,
                                indexing = report.indexing,
                                "OpenCode store scan complete"
                            );
                            if report.turns_changed > 0 || report.indexing {
                                state.snapshots.mark_dirty();
                            }
                        }
                        Ok(Err(err)) => {
                            tracing::warn!(%err, "OpenCode store scan failed");
                        }
                        Err(err) => {
                            tracing::warn!(%err, "OpenCode store scan panicked");
                        }
                    }
                } else {
                    // No resolvable store: mark every known file state missing
                    // so stale paths age out (turns are never deleted).
                    let db = state.db.clone();
                    let now = chrono::Utc::now().timestamp();
                    let _ = tokio::task::spawn_blocking(move || {
                        db.opencode_mark_missing_file_states(&[], now)
                    })
                    .await;
                }
            }

            let sleep_secs = if indexing { 30 } else { 60 };
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(sleep_secs)) => {}
                changed = settings_rx.changed() => {
                    let _ = changed;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::resolve_credential_source;

    #[test]
    fn go_key_wins_over_a_previously_stored_oauth_poll_source() {
        assert_eq!(
            resolve_credential_source(Some("oauth"), true, true, true),
            "go_key"
        );
        assert_eq!(
            resolve_credential_source(None, true, false, false),
            "go_key"
        );
    }

    #[test]
    fn credential_source_falls_back_to_stored_oauth_then_cookie_then_none() {
        assert_eq!(
            resolve_credential_source(Some("oauth"), false, false, true),
            "oauth"
        );
        assert_eq!(
            resolve_credential_source(Some(""), false, false, true),
            "cookie"
        );
        assert_eq!(resolve_credential_source(None, false, true, false), "oauth");
        assert_eq!(resolve_credential_source(None, false, false, false), "none");
    }
}
