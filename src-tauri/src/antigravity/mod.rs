//! Antigravity provider: local conversation-DB parsing, pricing, and quota
//! polling. Exposes the detection/snapshot/status/worker entry points used by
//! the snapshot service, commands, and `lib.rs` wiring.

pub mod db_parser;
pub mod parser;
pub mod proto;

use std::time::Duration;

use crate::{
    db::Db,
    models::{
        AntigravityLimits, AntigravityNamedWindow, AntigravitySnapshot, AntigravityStatus,
        AntigravityUsageTotals,
    },
    pacing,
    settings::Settings,
    state::AppState,
};

/// True when any trackable Antigravity source exists (conversation DBs or the
/// `agy` CLI).
pub fn is_antigravity_detected(settings: &Settings) -> bool {
    let roots = db_parser::resolve_antigravity_roots(&settings.antigravity_config_dir);
    db_parser::is_antigravity_detected(&roots)
}

pub fn build_antigravity_snapshot(
    db: &Db,
    settings: &Settings,
    detected: bool,
    now: i64,
) -> Option<AntigravitySnapshot> {
    if !detected || !settings.antigravity_enabled {
        return None;
    }

    let today: AntigravityUsageTotals = db.antigravity_today(now).unwrap_or_default();
    let sync = db.antigravity_sync_status().unwrap_or_default();
    let stored = db.antigravity_latest_limits().ok();

    let plan = stored.as_ref().and_then(|s| s.plan_label.clone());
    let limits = build_limits(db, settings, stored.as_ref(), now);

    Some(AntigravitySnapshot {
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
    _db: &Db,
    settings: &Settings,
    stored: Option<&crate::models::AntigravityLimitsStored>,
    now: i64,
) -> AntigravityLimits {
    if settings.antigravity_limits_enabled {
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
                let named: Vec<AntigravityNamedWindow> = stored
                    .windows
                    .iter()
                    .map(|w| AntigravityNamedWindow {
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
                return AntigravityLimits {
                    source: "exact".to_string(),
                    status,
                    windows: named,
                    updated_at: last_ok_at,
                    error: if errored_since_ok { last_err } else { None },
                };
            }

            if errored_since_ok {
                return AntigravityLimits {
                    source: "exact".to_string(),
                    status: classify_error_status(last_err.as_deref()),
                    windows: Vec::new(),
                    updated_at: None,
                    error: last_err,
                };
            }
        }
    }

    AntigravityLimits {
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

pub fn build_antigravity_status(db: &Db, settings: &Settings) -> AntigravityStatus {
    let now = chrono::Utc::now().timestamp();
    let roots = db_parser::resolve_antigravity_roots(&settings.antigravity_config_dir);
    let resolved_config_dir = roots.first().map(|(p, _)| p.to_string_lossy().to_string());
    let sources_found = !db_parser::discover_conversation_dbs(&roots).is_empty();
    let cli_found = db_parser::find_agy_cli().is_some();
    let detected = sources_found || cli_found;

    let stored = db.antigravity_latest_limits().ok();
    let limits = build_limits(db, settings, stored.as_ref(), now);

    // Antigravity's CLI/IDE/App share one keychain login. Surfacing it means
    // the provider shows the signed-in account even before a quota poll has
    // run (and even when no Language Server is up to borrow).
    let shared = crate::antigravity_limits::read_shared_session();

    let auth_source = stored
        .as_ref()
        .and_then(|s| s.credential_source.clone())
        .or_else(|| shared.as_ref().map(|_| "shared_session".to_string()))
        .unwrap_or_else(|| "none".to_string());
    let account_email = stored
        .as_ref()
        .and_then(|s| s.account_email.clone())
        .or_else(|| shared.as_ref().and_then(|s| s.email.clone()));
    // A keychain-managed TokenFlow credential OR the shared Antigravity login
    // both count as signed in.
    let signed_in = auth_source == "keychain_oauth" || shared.is_some();

    // Disabling the provider must silence every credential/config error it
    // owns, not just stop new polling.
    let enabled = settings.antigravity_enabled;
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

    AntigravityStatus {
        detected,
        enabled: settings.antigravity_enabled,
        sources_found,
        cli_found,
        auth_source,
        account_email,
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

            if settings.antigravity_enabled {
                let roots = db_parser::resolve_antigravity_roots(&settings.antigravity_config_dir);
                let db = state.db.clone();
                let now = chrono::Utc::now().timestamp();
                let res = tokio::task::spawn_blocking(move || {
                    parser::scan_antigravity_roots(&db, &roots, now)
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
                        tracing::warn!(%err, "Antigravity conversation scan failed");
                    }
                    Err(err) => {
                        tracing::warn!(%err, "Antigravity conversation scan panicked");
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
