pub mod parser;

use std::time::Duration;

use crate::{
    codex_limits::{discover_credentials, CodexLimitsError},
    db::Db,
    models::{
        CodexLimits, CodexNamedWindow, CodexResetCredits, CodexSnapshot, CodexStatus,
        CodexUsageTotals,
    },
    pacing::{self, FIVE_HOUR_SECS, ONE_DAY_SECS, SEVEN_DAY_SECS},
    settings::Settings,
    state::AppState,
};

pub fn preset_plan_label(preset: &str) -> Option<String> {
    match preset {
        "plus" => Some("Plus".to_string()),
        "pro100" => Some("Pro 100".to_string()),
        "pro200" => Some("Pro 200".to_string()),
        "pro500" => Some("Pro 500".to_string()),
        "team" => Some("Team".to_string()),
        "custom" => Some("Custom".to_string()),
        _ => None,
    }
}

pub fn default_caps_for_preset(preset: &str) -> (Option<u64>, Option<u64>) {
    match preset {
        "plus" => (Some(1_500_000), Some(8_000_000)),
        "pro100" => (Some(4_000_000), Some(25_000_000)),
        "pro200" | "auto" => (Some(8_000_000), Some(50_000_000)),
        "pro500" => (Some(20_000_000), Some(125_000_000)),
        "team" => (Some(3_000_000), Some(15_000_000)),
        _ => (None, None),
    }
}

pub fn is_detected(settings: &Settings) -> bool {
    parser::resolve_codex_root(&settings.codex_config_dir)
        .as_deref()
        .is_some_and(parser::is_codex_detected)
}

pub fn build_codex_snapshot(
    db: &Db,
    settings: &Settings,
    detected: bool,
    now: i64,
) -> Option<CodexSnapshot> {
    if !detected || !settings.codex_enabled {
        return None;
    }

    let today: CodexUsageTotals = db.codex_today(now).unwrap_or_default();
    let sync = db.codex_sync_status().unwrap_or_default();
    let stored = db.codex_latest_limits().ok();

    let mut plan = stored
        .as_ref()
        .and_then(|s| s.plan_label.clone())
        .or_else(|| preset_plan_label(&settings.codex_plan_preset));

    let limits = build_limits(db, settings, stored.as_ref(), &mut plan, now);

    Some(CodexSnapshot {
        detected: true,
        enabled: true,
        plan,
        limits,
        today,
        sync,
    })
}

fn build_limits(
    db: &Db,
    settings: &Settings,
    stored: Option<&crate::models::CodexLimitsStored>,
    plan: &mut Option<String>,
    now: i64,
) -> CodexLimits {
    if settings.codex_limits_enabled {
        let stored_windows = stored.map(|s| s.windows.as_slice()).unwrap_or(&[]);
        let windows: Vec<CodexNamedWindow> = stored_windows
            .iter()
            .filter_map(|w| {
                let resets_at = w.resets_at?;
                let include_daily = w.window_secs >= ONE_DAY_SECS;
                Some(CodexNamedWindow {
                    id: w.window_id.clone(),
                    kind: w.window_kind.clone(),
                    label: w.label.clone(),
                    is_additional: w.is_additional,
                    window: pacing::compute_window(
                        w.used_percent,
                        resets_at,
                        w.window_secs,
                        now,
                        include_daily,
                    ),
                })
            })
            .collect();

        let reset_credits = stored.and_then(|s| {
            let count = s.reset_credits_count?;
            if count <= 0 {
                return None;
            }
            Some(CodexResetCredits {
                available_count: count,
                next_expires_at: s.reset_credits_expires_at,
            })
        });

        let last_err = stored.and_then(|s| s.last_error.clone());
        let last_err_at = stored.and_then(|s| s.last_error_at);
        let last_ok_at = stored.and_then(|s| s.last_success_at);
        let errored_since_ok = match (last_err_at, last_ok_at) {
            (Some(e), Some(ok)) => e >= ok,
            (Some(_), None) => true,
            _ => false,
        };

        if !windows.is_empty() {
            let status = if errored_since_ok {
                stored_windows
                    .first()
                    .map(|w| w.status.clone())
                    .filter(|s| s != "ok")
                    .unwrap_or_else(|| "stale".to_string())
            } else {
                "ok".to_string()
            };

            return CodexLimits {
                source: "exact".to_string(),
                status,
                windows,
                reset_credits,
                updated_at: last_ok_at.or_else(|| stored_windows.first().map(|w| w.sampled_at)),
                error: if errored_since_ok { last_err } else { None },
            };
        }

        if errored_since_ok {
            let status = classify_error_status(last_err.as_deref());
            if status != "not_configured" {
                return CodexLimits {
                    source: "exact".to_string(),
                    status,
                    windows: Vec::new(),
                    reset_credits,
                    updated_at: None,
                    error: last_err,
                };
            }
        }
    }

    // Fallback to estimated caps if configured or implied by plan preset.
    let (default_5h, default_7d) = default_caps_for_preset(&settings.codex_plan_preset);
    let session_cap = settings.codex_session_token_cap.or(default_5h);
    let weekly_cap = settings.codex_weekly_token_cap.or(default_7d);

    if session_cap.is_some() || weekly_cap.is_some() {
        let turns = db
            .codex_recent_turns_for_estimate(now - 7 * 86_400)
            .unwrap_or_default();
        let (est_5h, est_7d) =
            parser::estimate_limits_from_turns(&turns, now, session_cap, weekly_cap);
        if plan.is_none() {
            *plan = preset_plan_label(&settings.codex_plan_preset);
        }
        let mut windows = Vec::new();
        if let Some(w) = est_5h {
            windows.push(CodexNamedWindow {
                id: "primary".to_string(),
                kind: "session".to_string(),
                label: "Session · 5h".to_string(),
                is_additional: false,
                window: pacing::compute_window(
                    w.used_percent,
                    w.resets_at,
                    FIVE_HOUR_SECS,
                    now,
                    false,
                ),
            });
        }
        if let Some(w) = est_7d {
            windows.push(CodexNamedWindow {
                id: "secondary".to_string(),
                kind: "weekly".to_string(),
                label: "Weekly · 7d".to_string(),
                is_additional: false,
                window: pacing::compute_window(
                    w.used_percent,
                    w.resets_at,
                    SEVEN_DAY_SECS,
                    now,
                    true,
                ),
            });
        }
        return CodexLimits {
            source: "estimated".to_string(),
            status: "ok".to_string(),
            windows,
            reset_credits: None,
            updated_at: Some(now),
            error: None,
        };
    }

    CodexLimits {
        source: "local_only".to_string(),
        status: "not_configured".to_string(),
        windows: Vec::new(),
        reset_credits: None,
        updated_at: None,
        error: None,
    }
}

fn classify_error_status(err: Option<&str>) -> String {
    let Some(msg) = err else {
        return "not_configured".to_string();
    };
    let low = msg.to_ascii_lowercase();
    if low.contains("sign-in") || low.contains("expired") {
        "token_expired".to_string()
    } else if low.contains("subscription") || low.contains("api-key") {
        "api_key_session".to_string()
    } else if low.contains("rate-limited") {
        "rate_limited".to_string()
    } else if low.contains("not found") {
        "not_configured".to_string()
    } else {
        "stale".to_string()
    }
}

pub fn build_codex_status(db: &Db, settings: &Settings) -> CodexStatus {
    let now = chrono::Utc::now().timestamp();
    let root = parser::resolve_codex_root(&settings.codex_config_dir);
    let resolved_config_dir = root.as_ref().map(|p| p.to_string_lossy().to_string());
    let detected = root.as_deref().is_some_and(parser::is_codex_detected);

    let stored = db.codex_latest_limits().ok();
    let mut plan = stored
        .as_ref()
        .and_then(|s| s.plan_label.clone())
        .or_else(|| preset_plan_label(&settings.codex_plan_preset));

    let limits = build_limits(db, settings, stored.as_ref(), &mut plan, now);

    let (credential_source, token_expires_at) = match discover_credentials(settings) {
        Ok(c) => {
            if plan.is_none() {
                plan = c.plan_label;
            }
            (Some(c.source.as_str().to_string()), c.expires_at)
        }
        Err(CodexLimitsError::NotFound) | Err(_) => (
            stored.as_ref().and_then(|s| s.credential_source.clone()),
            None,
        ),
    };

    CodexStatus {
        detected,
        resolved_config_dir,
        plan,
        credential_source,
        limits_enabled: settings.codex_limits_enabled,
        status: limits.status,
        windows: limits.windows,
        reset_credits: limits.reset_credits,
        last_success_at: stored.as_ref().and_then(|s| s.last_success_at),
        last_error: stored.as_ref().and_then(|s| s.last_error.clone()),
        last_error_at: stored.as_ref().and_then(|s| s.last_error_at),
        token_expires_at,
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

            if settings.codex_enabled {
                if let Some(root) = parser::resolve_codex_root(&settings.codex_config_dir) {
                    let db = state.db.clone();
                    let res =
                        tokio::task::spawn_blocking(move || parser::scan_codex_dir(&db, &root))
                            .await;

                    match res {
                        Ok(Ok(report)) => {
                            indexing = report.indexing;
                            if report.turns_changed > 0 || report.indexing {
                                state.snapshots.mark_dirty();
                            }
                        }
                        Ok(Err(err)) => {
                            tracing::warn!(%err, "Codex rollout scan failed");
                        }
                        Err(err) => {
                            tracing::warn!(%err, "Codex rollout scan panicked");
                        }
                    }
                }
            }

            let sleep_secs = if indexing { 30 } else { 60 };
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(sleep_secs)) => {}
                changed = settings_rx.changed() => {
                    // A save may have changed the directory or enabled state;
                    // rescan immediately instead of waiting out the interval.
                    let _ = changed;
                }
            }
        }
    });
}
