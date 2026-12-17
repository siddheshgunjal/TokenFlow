//! Gemini CLI provider: local session-file parsing, pricing, and Cloud Code
//! Assist quota polling. Exposes the detection/snapshot/status/worker entry
//! points used by the snapshot service, commands, and `lib.rs` wiring.

pub mod parser;
pub mod session_parser;

use std::time::Duration;

use crate::{
    db::Db,
    models::{GeminiLimits, GeminiNamedWindow, GeminiSnapshot, GeminiStatus, GeminiUsageTotals},
    pacing,
    settings::Settings,
    state::AppState,
};

/// True when any Gemini CLI session store (or local OAuth creds) is present.
pub fn is_gemini_detected(settings: &Settings) -> bool {
    match session_parser::resolve_gemini_root(&settings.gemini_config_dir) {
        Some(root) => {
            session_parser::is_gemini_detected(&root)
                || session_parser::read_local_oauth_creds(&root).is_some()
        }
        None => false,
    }
}

pub fn build_gemini_snapshot(
    db: &Db,
    settings: &Settings,
    detected: bool,
    now: i64,
) -> Option<GeminiSnapshot> {
    if !detected || !settings.gemini_enabled {
        return None;
    }

    let today: GeminiUsageTotals = db.gemini_today(now).unwrap_or_default();
    let sync = db.gemini_sync_status().unwrap_or_default();
    let stored = db.gemini_latest_limits().ok();

    let plan = stored.as_ref().and_then(|s| s.plan_label.clone());
    let limits = build_limits(settings, stored.as_ref(), now);

    Some(GeminiSnapshot {
        detected: true,
        enabled: true,
        plan,
        account_email: stored.as_ref().and_then(|s| s.account_email.clone()),
        limits,
        today,
        sync,
    })
}

fn build_limits(
    settings: &Settings,
    stored: Option<&crate::models::GeminiLimitsStored>,
    now: i64,
) -> GeminiLimits {
    if settings.gemini_limits_enabled {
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
                let named: Vec<GeminiNamedWindow> = stored
                    .windows
                    .iter()
                    .map(|w| GeminiNamedWindow {
                        id: w.window_id.clone(),
                        kind: w.window_kind.clone(),
                        label: w.label.clone(),
                        window: pacing::compute_window(
                            w.used_percent,
                            w.resets_at.unwrap_or(now),
                            w.window_secs,
                            now,
                            w.window_kind == "weekly",
                        ),
                        show_meter: w.show_meter,
                    })
                    .collect();

                let status = if errored_since_ok {
                    "stale".to_string()
                } else {
                    "ok".to_string()
                };
                return GeminiLimits {
                    source: "exact".to_string(),
                    status,
                    windows: named,
                    updated_at: last_ok_at,
                    error: if errored_since_ok { last_err } else { None },
                };
            }

            if errored_since_ok {
                return GeminiLimits {
                    source: "exact".to_string(),
                    status: classify_error_status(last_err.as_deref()),
                    windows: Vec::new(),
                    updated_at: None,
                    error: last_err,
                };
            }
        }
    }

    GeminiLimits {
        source: "local_only".to_string(),
        status: "not_configured".to_string(),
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

pub fn build_gemini_status(db: &Db, settings: &Settings) -> GeminiStatus {
    let now = chrono::Utc::now().timestamp();
    let root = session_parser::resolve_gemini_root(&settings.gemini_config_dir);
    let resolved_config_dir = root.as_ref().map(|p| p.to_string_lossy().to_string());
    let sources_found = root
        .as_ref()
        .map(|r| !session_parser::discover_session_files(r).is_empty())
        .unwrap_or(false);
    let local_creds_found = root
        .as_ref()
        .map(|r| session_parser::read_local_oauth_creds(r).is_some())
        .unwrap_or(false);

    let stored = db.gemini_latest_limits().ok();
    let limits = build_limits(settings, stored.as_ref(), now);

    let mut auth_source = stored
        .as_ref()
        .and_then(|s| s.credential_source.clone())
        .unwrap_or_else(|| {
            if local_creds_found {
                "local_creds".to_string()
            } else {
                "none".to_string()
            }
        });
    // Mirror the Antigravity provider: when no Gemini-specific credential
    // exists, surface the machine's shared Google login (Antigravity's
    // keychain entry, which is the same Google account) as an account
    // detection signal. Quota still needs CLI creds or a TokenFlow Google
    // sign-in, so `signed_in` deliberately stays false for shared sessions.
    let shared_google = if auth_source == "none" && !settings.gemini_shared_login_hidden {
        crate::antigravity_limits::read_shared_session()
    } else {
        None
    };
    if shared_google.is_some() {
        auth_source = "shared_session".to_string();
    }
    let signed_in = auth_source == "keychain_oauth";
    let detected = sources_found || local_creds_found || shared_google.is_some();

    // Disabling the provider must silence every credential/config error it
    // owns, not just stop new polling.
    let enabled = settings.gemini_enabled;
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
    let last_error_at = if enabled {
        stored.as_ref().and_then(|s| s.last_error_at)
    } else {
        None
    };

    GeminiStatus {
        detected,
        enabled: settings.gemini_enabled,
        sources_found,
        local_creds_found,
        auth_source,
        account_email: stored
            .as_ref()
            .and_then(|s| s.account_email.clone())
            .or_else(|| shared_google.as_ref().and_then(|s| s.email.clone())),
        plan: stored.as_ref().and_then(|s| s.plan_label.clone()),
        limits_status,
        windows: limits.windows,
        last_success_at: stored.as_ref().and_then(|s| s.last_success_at),
        last_error,
        last_error_at,
        resolved_config_dir,
        signed_in,
    }
}

pub fn spawn_parser_worker(state: AppState) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut settings_rx = state.subscribe_settings();

        loop {
            let settings = state.settings();
            let mut indexing = false;

            if settings.gemini_enabled {
                if let Some(root) = session_parser::resolve_gemini_root(&settings.gemini_config_dir)
                {
                    let db = state.db.clone();
                    let now = chrono::Utc::now().timestamp();
                    let res = tokio::task::spawn_blocking(move || {
                        parser::scan_gemini_root(&db, &root, now)
                    })
                    .await;

                    match res {
                        Ok(Ok(report)) => {
                            indexing = report.indexing;
                            if report.turns_changed > 0 || report.indexing {
                                state.snapshots.mark_dirty();
                            }
                        }
                        Ok(Err(err)) => {
                            tracing::warn!(%err, "Gemini session scan failed");
                        }
                        Err(err) => {
                            tracing::warn!(%err, "Gemini session scan panicked");
                        }
                    }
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
