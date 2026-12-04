pub mod parser;

use std::time::Duration;

use crate::{
    claude_limits::{discover_credentials, ClaudeLimitsError},
    db::Db,
    models::{ClaudeLimits, ClaudeSnapshot, ClaudeStatus, ClaudeUsageTotals},
    pacing::{self, FIVE_HOUR_SECS, SEVEN_DAY_SECS},
    settings::Settings,
    state::AppState,
};

pub fn preset_plan_label(preset: &str) -> Option<String> {
    match preset {
        "pro" => Some("Pro plan".to_string()),
        "max" => Some("Max plan".to_string()),
        "max20x" => Some("Max plan · 20x".to_string()),
        "custom" => Some("Custom".to_string()),
        _ => None,
    }
}

pub fn default_caps_for_preset(preset: &str) -> (Option<u64>, Option<u64>) {
    match preset {
        "pro" => (Some(1_500_000), Some(10_000_000)),
        "max" | "auto" => (Some(2_000_000), Some(10_000_000)),
        "max20x" => (Some(10_000_000), Some(50_000_000)),
        _ => (None, None),
    }
}

pub fn is_detected(settings: &Settings) -> bool {
    parser::resolve_claude_root(&settings.claude_config_dir)
        .as_deref()
        .is_some_and(parser::is_claude_detected)
}

pub fn build_claude_snapshot(
    db: &Db,
    settings: &Settings,
    detected: bool,
    now: i64,
) -> Option<ClaudeSnapshot> {
    if !detected || !settings.claude_enabled {
        return None;
    }

    let today: ClaudeUsageTotals = db.claude_today(now).unwrap_or_default();
    let sync = db.claude_sync_status().unwrap_or_default();
    let stored = db.claude_latest_limits().ok();

    let mut plan = stored
        .as_ref()
        .and_then(|s| s.plan_label.clone())
        .or_else(|| preset_plan_label(&settings.claude_plan_preset));

    let limits = build_limits(db, settings, stored.as_ref(), &mut plan, now);

    Some(ClaudeSnapshot {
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
    stored: Option<&crate::models::ClaudeLimitsStored>,
    plan: &mut Option<String>,
    now: i64,
) -> ClaudeLimits {
    if settings.claude_limits_enabled {
        let five_stored = stored.and_then(|s| s.five_hour.as_ref());
        let seven_stored = stored.and_then(|s| s.seven_day.as_ref());

        let five_hour = five_stored.and_then(|w| {
            w.resets_at
                .map(|r| pacing::compute_window(w.used_percent, r, FIVE_HOUR_SECS, now, false))
        });
        let seven_day = seven_stored.and_then(|w| {
            w.resets_at
                .map(|r| pacing::compute_window(w.used_percent, r, SEVEN_DAY_SECS, now, true))
        });

        let has_any_window = five_hour.is_some() || seven_day.is_some();
        let last_err = stored.and_then(|s| s.last_error.clone());
        let last_err_at = stored.and_then(|s| s.last_error_at);
        let last_ok_at = stored.and_then(|s| s.last_success_at);
        let errored_since_ok = match (last_err_at, last_ok_at) {
            (Some(e), Some(ok)) => e >= ok,
            (Some(_), None) => true,
            _ => false,
        };

        if has_any_window {
            let status = if errored_since_ok {
                five_stored
                    .or(seven_stored)
                    .map(|w| w.status.clone())
                    .filter(|s| s != "ok")
                    .unwrap_or_else(|| "stale".to_string())
            } else {
                "ok".to_string()
            };

            return ClaudeLimits {
                source: "exact".to_string(),
                status,
                five_hour,
                seven_day,
                updated_at: last_ok_at.or_else(|| five_stored.map(|w| w.sampled_at)),
                error: if errored_since_ok { last_err } else { None },
            };
        }

        // No stored exact windows yet. Check if we have a recorded error or credential issue.
        if errored_since_ok {
            let status = classify_error_status(last_err.as_deref());
            if status != "not_configured" {
                return ClaudeLimits {
                    source: "exact".to_string(),
                    status,
                    five_hour: None,
                    seven_day: None,
                    updated_at: None,
                    error: last_err,
                };
            }
        }
    }

    // Fallback to estimated caps if configured or implied by plan preset.
    let (default_5h, default_7d) = default_caps_for_preset(&settings.claude_plan_preset);
    let session_cap = settings.claude_session_token_cap.or(default_5h);
    let weekly_cap = settings.claude_weekly_token_cap.or(default_7d);

    if session_cap.is_some() || weekly_cap.is_some() {
        let turns = db
            .claude_recent_turns_for_estimate(now - 7 * 86_400)
            .unwrap_or_default();
        let (est_5h, est_7d) =
            parser::estimate_limits_from_turns(&turns, now, session_cap, weekly_cap);
        if plan.is_none() {
            *plan = preset_plan_label(&settings.claude_plan_preset);
        }
        return ClaudeLimits {
            source: "estimated".to_string(),
            status: "ok".to_string(),
            five_hour: est_5h.map(|w| {
                pacing::compute_window(w.used_percent, w.resets_at, FIVE_HOUR_SECS, now, false)
            }),
            seven_day: est_7d.map(|w| {
                pacing::compute_window(w.used_percent, w.resets_at, SEVEN_DAY_SECS, now, true)
            }),
            updated_at: Some(now),
            error: None,
        };
    }

    ClaudeLimits {
        source: "local_only".to_string(),
        status: "not_configured".to_string(),
        five_hour: None,
        seven_day: None,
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

pub fn build_claude_status(db: &Db, settings: &Settings) -> ClaudeStatus {
    let now = chrono::Utc::now().timestamp();
    let root = parser::resolve_claude_root(&settings.claude_config_dir);
    let resolved_config_dir = root.as_ref().map(|p| p.to_string_lossy().to_string());
    let detected = root.as_deref().is_some_and(parser::is_claude_detected);

    let stored = db.claude_latest_limits().ok();
    let mut plan = stored
        .as_ref()
        .and_then(|s| s.plan_label.clone())
        .or_else(|| preset_plan_label(&settings.claude_plan_preset));

    let limits = build_limits(db, settings, stored.as_ref(), &mut plan, now);

    let (credential_source, token_expires_at) = match discover_credentials(settings) {
        Ok(c) => {
            if plan.is_none() {
                plan = c.plan_label;
            }
            (Some(c.source.as_str().to_string()), c.expires_at)
        }
        Err(ClaudeLimitsError::NotFound) => (
            stored.as_ref().and_then(|s| s.credential_source.clone()),
            None,
        ),
        Err(_) => (
            stored.as_ref().and_then(|s| s.credential_source.clone()),
            None,
        ),
    };

    ClaudeStatus {
        detected,
        resolved_config_dir,
        plan,
        credential_source,
        limits_enabled: settings.claude_limits_enabled,
        status: limits.status,
        five_hour: limits.five_hour,
        seven_day: limits.seven_day,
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

            if settings.claude_enabled {
                if let Some(root) = parser::resolve_claude_root(&settings.claude_config_dir) {
                    let db = state.db.clone();
                    let now = chrono::Utc::now().timestamp();
                    let res = tokio::task::spawn_blocking(move || {
                        parser::scan_claude_root(&db, &root, now)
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
                            tracing::warn!(%err, "Claude transcript scan failed");
                        }
                        Err(err) => {
                            tracing::warn!(%err, "Claude transcript scan panicked");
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn default_settings_with_sample_claude_dir_produces_estimated_limits() {
        let sample_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join(".claude");
        if !sample_dir.is_dir() {
            return;
        }
        let tmp = tempfile::tempdir().expect("tempdir");
        let db = Db::open(&tmp.path().join("test.db")).expect("db");
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-29T11:00:00Z")
            .unwrap()
            .timestamp();
        let report = parser::scan_claude_root(&db, &sample_dir, now).expect("scan");
        assert!(report.detected);
        assert!(report.turns_changed > 0);

        let settings = Settings::default();
        let snap = build_claude_snapshot(&db, &settings, true, now).expect("snapshot");
        assert_eq!(snap.limits.source, "estimated");
        let fh = snap.limits.five_hour.expect("five_hour window");
        let sd = snap.limits.seven_day.expect("seven_day window");
        assert!(fh.used_percent > 0.0, "5h pct={}", fh.used_percent);
        assert!(sd.used_percent > 0.0, "7d pct={}", sd.used_percent);
        assert!(sd.safe_pace_per_day.is_some());
        assert!(sd.current_pace_per_day.is_some());
    }
}
