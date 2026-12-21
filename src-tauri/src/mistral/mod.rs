//! Mistral provider: read-only Mistral Vibe local session indexing plus the
//! Standard / Enterprise Admin / Admin Web Cookie billing and quota lanes.
//! Exposes the detection/snapshot/worker entry points used by the snapshot
//! service, commands, and `lib.rs` wiring.

pub mod credentials;
pub mod parser;

use std::time::Duration;

use crate::{
    db::Db,
    models::{MistralLimits, MistralLimitsStored, MistralNamedWindow, MistralSnapshot},
    pacing,
    settings::Settings,
    state::AppState,
};

/// Resolves the Vibe session log directory from settings.
pub fn resolve_session_root(settings: &Settings) -> Option<std::path::PathBuf> {
    parser::resolve_session_root(&settings.mistral_vibe_config_dir)
}

/// True when a local Mistral Vibe session directory exists.
pub fn is_detected(settings: &Settings) -> bool {
    resolve_session_root(settings).is_some_and(|root| parser::is_vibe_detected(&root))
}

pub fn build_mistral_snapshot(
    db: &Db,
    settings: &Settings,
    detected: bool,
    configured: bool,
    now: i64,
) -> Option<MistralSnapshot> {
    if !detected || !settings.mistral_enabled {
        return None;
    }

    let totals = db.mistral_today(now).unwrap_or_default();
    let sync = db.mistral_sync_status().unwrap_or_default();
    let stored = db.mistral_latest_limits().ok();
    let limits = build_limits(settings, stored.as_ref(), now);

    let since = now - 30 * 86_400;
    let models = db.mistral_model_usage(since, now).unwrap_or_default();
    let daily = db.mistral_daily_usage(since, now).unwrap_or_default();
    let recent_sessions = db.mistral_recent_sessions(10).unwrap_or_default();

    Some(MistralSnapshot {
        totals,
        models,
        daily,
        recent_sessions,
        limits,
        sync,
        configured,
    })
}

fn build_limits(
    settings: &Settings,
    stored: Option<&MistralLimitsStored>,
    now: i64,
) -> MistralLimits {
    // Account identity + raw credential source travel with every limits
    // state so the UI can show "which account, from where" even when no
    // quota windows exist.
    let identity = stored.map(|s| MistralIdentity {
        account_email: s.state.account_email.clone(),
        plan_name: s.state.plan_name.clone(),
        org_name: s.state.org_name.clone(),
        workspace_name: s.state.workspace_name.clone(),
        credential_source: s.state.credential_source.clone(),
    });

    if settings.mistral_limits_enabled {
        let last_ok_at = stored.and_then(|s| s.last_success_at);
        let last_err = stored.and_then(|s| s.last_error.clone());
        let last_err_at = stored.and_then(|s| s.last_error_at);
        let errored_since_ok = match (last_err_at, last_ok_at) {
            (Some(e), Some(ok)) => e >= ok,
            (Some(_), None) => true,
            _ => false,
        };
        let source = credential_source_label(stored);

        if let Some(stored) = stored {
            if !stored.windows.is_empty() {
                let named: Vec<MistralNamedWindow> = stored
                    .windows
                    .iter()
                    .map(|w| MistralNamedWindow {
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
                return MistralLimits {
                    source,
                    status,
                    windows: named,
                    updated_at: last_ok_at,
                    error: if errored_since_ok { last_err } else { None },
                    ..identity_or_default(&identity)
                };
            }

            if errored_since_ok {
                return MistralLimits {
                    source,
                    status: classify_error_status(last_err.as_deref()),
                    windows: Vec::new(),
                    updated_at: None,
                    error: last_err,
                    ..identity_or_default(&identity)
                };
            }

            // A successful poll with no windows is a valid state (no Vibe
            // quota plan on this account), not an error.
            return MistralLimits {
                source,
                status: "ok".to_string(),
                windows: Vec::new(),
                updated_at: last_ok_at,
                error: None,
                ..identity_or_default(&identity)
            };
        }
    }

    MistralLimits {
        source: "local_only".to_string(),
        status: "not_configured".to_string(),
        windows: Vec::new(),
        updated_at: None,
        error: None,
        ..MistralIdentity::default().to_limits()
    }
}

/// Account-identity slice of [`MistralLimits`], built from the stored limits
/// state and spread into every return path.
#[derive(Debug, Clone, Default)]
struct MistralIdentity {
    account_email: Option<String>,
    plan_name: Option<String>,
    org_name: Option<String>,
    workspace_name: Option<String>,
    credential_source: Option<String>,
}

impl MistralIdentity {
    fn to_limits(&self) -> MistralLimits {
        MistralLimits {
            source: String::new(),
            status: String::new(),
            windows: Vec::new(),
            updated_at: None,
            error: None,
            account_email: self.account_email.clone(),
            plan_name: self.plan_name.clone(),
            org_name: self.org_name.clone(),
            workspace_name: self.workspace_name.clone(),
            credential_source: self.credential_source.clone(),
        }
    }
}

fn identity_or_default(identity: &Option<MistralIdentity>) -> MistralLimits {
    match identity {
        Some(identity) => identity.to_limits(),
        None => MistralIdentity::default().to_limits(),
    }
}

fn credential_source_label(stored: Option<&MistralLimitsStored>) -> String {
    match stored.and_then(|s| s.state.credential_source.as_deref()) {
        Some("cookie") => "web_cookie".to_string(),
        Some("environment") | Some("keychain") | Some("vibe_env") | Some("vibe_keyring")
        | Some("vibe_oidc") => "standard_api".to_string(),
        _ => "local_only".to_string(),
    }
}

fn classify_error_status(err: Option<&str>) -> String {
    let Some(msg) = err else {
        return "not_configured".to_string();
    };
    let low = msg.to_ascii_lowercase();
    if low.contains("unauthorized") || low.contains("401") || low.contains("403") {
        "unauthorized".to_string()
    } else if low.contains("rate") || low.contains("429") {
        "rate_limited".to_string()
    } else if low.contains("challenge") || low.contains("unavailable") {
        "unavailable".to_string()
    } else if low.contains("not found") || low.contains("no credential") {
        "not_configured".to_string()
    } else {
        "stale".to_string()
    }
}

pub fn spawn_parser_worker(state: AppState) {
    tauri::async_runtime::spawn(async move {
        // Short initial delay so window creation / startup finishes first.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut settings_rx = state.subscribe_settings();

        loop {
            let settings = state.settings();
            let mut indexing = false;

            if settings.mistral_enabled {
                if let Some(root) = resolve_session_root(&settings) {
                    let db = state.db.clone();
                    let now = chrono::Utc::now().timestamp();
                    let res = tokio::task::spawn_blocking(move || {
                        parser::scan_session_root(&db, &root, now)
                    })
                    .await;

                    match res {
                        Ok(Ok(report)) => {
                            indexing = report.indexing;
                            tracing::debug!(
                                detected = report.detected,
                                turns_changed = report.turns_changed,
                                files_seen = report.files_seen,
                                files_pending = report.files_pending,
                                parse_errors = report.parse_errors,
                                indexing = report.indexing,
                                "Mistral Vibe session scan complete"
                            );
                            if report.turns_changed > 0 || report.indexing {
                                state.snapshots.mark_dirty();
                            }
                        }
                        Ok(Err(err)) => {
                            tracing::warn!(%err, "Mistral Vibe session scan failed");
                        }
                        Err(err) => {
                            tracing::warn!(%err, "Mistral Vibe session scan panicked");
                        }
                    }
                } else {
                    // No resolvable session root: mark every known file state
                    // missing so stale paths age out (turns are never deleted).
                    let db = state.db.clone();
                    let now = chrono::Utc::now().timestamp();
                    let _ = tokio::task::spawn_blocking(move || {
                        db.mistral_mark_missing_file_states(&[], now)
                    })
                    .await;
                }
            }

            // Vibe sessions grow live, so rescan frequently; settings changes
            // (directory override, enable toggle) wake the loop immediately.
            let sleep_secs = if indexing { 5 } else { 15 };
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(sleep_secs)) => {}
                changed = settings_rx.changed() => {
                    let _ = changed;
                }
            }
        }
    });
}
