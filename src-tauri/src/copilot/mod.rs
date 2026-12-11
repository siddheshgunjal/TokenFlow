pub mod cli;
pub mod otel;
pub mod parser;
pub mod vscode;

use std::time::Duration;

use crate::{
    copilot_auth::normalize_copilot_host,
    db::Db,
    models::{
        CopilotLimits, CopilotLimitsStored, CopilotNamedWindow, CopilotSnapshot, CopilotStatus,
        CopilotUsageTotals,
    },
    pacing,
    settings::Settings,
    state::AppState,
};

pub use parser::{resolve_copilot_root, CopilotScanReport as ScanReport, PER_CYCLE_BYTE_BUDGET};

/// True when any trackable Copilot source exists: a VS Code-family install
/// (when VS Code scanning is enabled) or a `~/.copilot` CLI/Desktop root.
pub fn is_copilot_detected(settings: &Settings) -> bool {
    if settings.copilot_scan_vscode && vscode::any_user_dir_exists() {
        return true;
    }
    resolve_copilot_root(&settings.copilot_config_dir)
        .as_deref()
        .is_some_and(cli::is_cli_detected)
}

/// Builds the dashboard Copilot snapshot, or `None` while tracking is
/// disabled or no source has been detected yet.
pub fn build_copilot_snapshot(
    db: &Db,
    settings: &Settings,
    detected: bool,
    now: i64,
) -> Option<CopilotSnapshot> {
    if !detected || !settings.copilot_enabled {
        return None;
    }

    let today: CopilotUsageTotals = db.copilot_today(now).unwrap_or_default();
    let sync = db.copilot_sync_status().unwrap_or_default();
    let stored = db
        .copilot_latest_limits()
        .ok()
        .filter(|s| stored_limits_match_host(settings, s));

    let limits = build_limits(settings, stored.as_ref(), now);
    let enterprise_host = (!settings.copilot_enterprise_host.trim().is_empty())
        .then(|| settings.copilot_enterprise_host.trim().to_string());

    Some(CopilotSnapshot {
        detected: true,
        enabled: true,
        plan: stored.as_ref().and_then(|s| s.plan_label.clone()),
        account_login: stored.as_ref().and_then(|s| s.account_login.clone()),
        enterprise_host,
        limits,
        today,
        sync,
    })
}

/// True when the stored quota row belongs to the currently configured GitHub
/// host. Stored windows/plan/login were fetched with credentials for the host
/// recorded in the row, so after a host switch they must not be surfaced
/// until a fresh poll for the new host succeeds (strict host isolation).
/// A missing host cannot occur in practice — the poller always records the
/// host it polled — and is treated as a match defensively.
fn stored_limits_match_host(settings: &Settings, stored: &CopilotLimitsStored) -> bool {
    match stored.enterprise_host.as_deref() {
        None => true,
        Some(host) => host.eq_ignore_ascii_case(
            &normalize_copilot_host(&settings.copilot_enterprise_host).display_host,
        ),
    }
}

/// Maps stored quota windows onto paced [`crate::models::LimitWindow`]s.
/// Phase 2 only surfaces exact windows once the quota poller (Phase 3)
/// populates `copilot_limit_windows`; otherwise limits report
/// `local_only`/`not_configured`.
fn build_limits(
    settings: &Settings,
    stored: Option<&CopilotLimitsStored>,
    now: i64,
) -> CopilotLimits {
    if settings.copilot_limits_enabled {
        if let Some(s) = stored {
            if !s.windows.is_empty() {
                let windows: Vec<CopilotNamedWindow> = s
                    .windows
                    .iter()
                    .filter_map(|w| {
                        let resets_at = w.resets_at?;
                        Some(CopilotNamedWindow {
                            id: w.window_id.clone(),
                            kind: classify_window_kind(&w.window_kind),
                            label: w.label.clone(),
                            window: pacing::compute_window(
                                w.used_percent,
                                resets_at,
                                w.window_secs,
                                now,
                                false,
                            ),
                            entitlement: w.entitlement,
                            remaining: w.remaining,
                            unlimited: w.unlimited,
                        })
                    })
                    .collect();

                if !windows.is_empty() {
                    let errored_since_ok =
                        errored_since_last_ok(s.last_error_at, s.last_success_at);
                    return CopilotLimits {
                        source: "exact".to_string(),
                        status: if errored_since_ok {
                            "stale".to_string()
                        } else {
                            "ok".to_string()
                        },
                        windows,
                        reset_date: s.reset_date,
                        token_based_billing: s.token_based_billing,
                        updated_at: s
                            .last_success_at
                            .or_else(|| s.windows.first().map(|w| w.sampled_at)),
                        error: if errored_since_ok {
                            s.last_error.clone()
                        } else {
                            None
                        },
                    };
                }
            }

            let errored_since_ok = errored_since_last_ok(s.last_error_at, s.last_success_at);
            if errored_since_ok {
                return CopilotLimits {
                    source: "exact".to_string(),
                    status: classify_error_status(s.last_error.as_deref()),
                    windows: Vec::new(),
                    reset_date: s.reset_date,
                    token_based_billing: s.token_based_billing,
                    updated_at: None,
                    error: s.last_error.clone(),
                };
            }
        }
    }

    CopilotLimits {
        source: "local_only".to_string(),
        status: "not_configured".to_string(),
        windows: Vec::new(),
        reset_date: None,
        token_based_billing: false,
        updated_at: None,
        error: None,
    }
}

fn errored_since_last_ok(last_error_at: Option<i64>, last_success_at: Option<i64>) -> bool {
    match (last_error_at, last_success_at) {
        (Some(err), Some(ok)) => err >= ok,
        (Some(_), None) => true,
        _ => false,
    }
}

fn classify_window_kind(window_kind: &str) -> String {
    let lower = window_kind.to_ascii_lowercase();
    if lower.contains("premium") {
        "premium".to_string()
    } else if lower == "chat" {
        "chat".to_string()
    } else {
        "custom".to_string()
    }
}

fn classify_error_status(err: Option<&str>) -> String {
    let Some(msg) = err else {
        return "not_configured".to_string();
    };
    let low = msg.to_ascii_lowercase();
    if low.contains("sign-in") || low.contains("expired") || low.contains("401") {
        "token_expired".to_string()
    } else if low.contains("403") || low.contains("forbidden") || low.contains("auth") {
        "auth_not_found".to_string()
    } else if low.contains("rate-limited") || low.contains("429") {
        "rate_limited".to_string()
    } else if low.contains("not found") {
        "not_configured".to_string()
    } else {
        "stale".to_string()
    }
}

/// Builds the full Copilot status payload for the Settings screen.
/// `auth_source` is the credential-discovery result from
/// [`crate::copilot_auth`] (`"keychain_oauth" | "environment" |
/// "local_copilot" | "gh_cli" | "none"`); callers pass `"none"` when no
/// discovery pipeline is available. When discovery finds nothing, the
/// credential source recorded by the last successful quota poll for this
/// host is used as the fallback (mirroring the Claude/Codex builders).
pub fn build_copilot_status(db: &Db, settings: &Settings, auth_source: &str) -> CopilotStatus {
    let now = chrono::Utc::now().timestamp();
    let root = resolve_copilot_root(&settings.copilot_config_dir);
    let resolved_config_dir = root.as_ref().map(|p| p.to_string_lossy().to_string());

    let ide_sources_found = if settings.copilot_scan_vscode {
        vscode::found_flavors()
    } else {
        Vec::new()
    };
    let cli_found = root.as_deref().is_some_and(cli::is_cli_detected);
    let detected = !ide_sources_found.is_empty() || cli_found;

    let stored = db
        .copilot_latest_limits()
        .ok()
        .filter(|s| stored_limits_match_host(settings, s));
    let limits = build_limits(settings, stored.as_ref(), now);
    let enterprise_host = (!settings.copilot_enterprise_host.trim().is_empty())
        .then(|| settings.copilot_enterprise_host.trim().to_string());

    let auth_source = if auth_source == "none" {
        stored
            .as_ref()
            .and_then(|s| s.credential_source.clone())
            .unwrap_or_else(|| "none".to_string())
    } else {
        auth_source.to_string()
    };

    CopilotStatus {
        detected,
        enabled: settings.copilot_enabled,
        ide_sources_found,
        cli_found,
        auth_source,
        account_login: stored.as_ref().and_then(|s| s.account_login.clone()),
        enterprise_host,
        plan: stored.as_ref().and_then(|s| s.plan_label.clone()),
        limits_status: limits.status,
        windows: limits.windows,
        reset_date: limits.reset_date,
        last_success_at: stored.as_ref().and_then(|s| s.last_success_at),
        last_error: stored.as_ref().and_then(|s| s.last_error.clone()),
        last_error_at: stored.as_ref().and_then(|s| s.last_error_at),
        resolved_config_dir,
        resolved_otel_dir: otel::resolve_otel_path(settings, root.as_deref())
            .map(|p| p.to_string_lossy().to_string()),
    }
}

/// Full local-usage scan cycle: VS Code family chatSessions + CLI
/// `events.jsonl` + OTel exports under a shared byte budget, then the CLI
/// Desktop SQLite stores (read-only, watermark-reconciled).
pub fn scan_copilot_sources(
    db: &Db,
    settings: &Settings,
) -> Result<ScanReport, crate::error::AppError> {
    let now = chrono::Utc::now().timestamp();
    let root = resolve_copilot_root(&settings.copilot_config_dir);

    let mut files = Vec::new();
    let mut detected = false;

    if settings.copilot_scan_vscode {
        let vscode_files = vscode::discover_files();
        detected |= !vscode_files.is_empty();
        files.extend(vscode_files);
    }

    if let Some(root) = root.as_deref() {
        if cli::is_cli_detected(root) {
            detected = true;
            files.extend(cli::discover_cli_files(root));
        }
    }

    if let Some(otel_path) = otel::resolve_otel_path(settings, root.as_deref()) {
        let otel_files = otel::discover_otel_files(&otel_path);
        detected |= !otel_files.is_empty();
        files.extend(otel_files);
    }

    // Store databases are tracked for missing-file pruning even though they
    // are not stream-scanned.
    let mut seen_paths: Vec<String> = files.iter().map(|f| f.path_str.clone()).collect();
    if let Some(root) = root.as_deref() {
        for name in ["session-store.db", "data.db"] {
            let candidate = root.join(name);
            if candidate.is_file() {
                seen_paths.push(candidate.to_string_lossy().to_string());
            }
        }
    }

    if !detected && files.is_empty() {
        db.copilot_update_sync(now, 0, 0, false, None)?;
        return Ok(ScanReport {
            detected: false,
            ..Default::default()
        });
    }

    // Process newest-modified files first so recent turns appear immediately.
    files.sort_by_key(|a| std::cmp::Reverse(a.mtime));
    db.copilot_mark_missing_file_states(&seen_paths, now)?;

    let outcome = parser::scan_stream_files(db, &files, PER_CYCLE_BYTE_BUDGET)?;
    let store_turns = match root.as_deref() {
        Some(root) => cli::scan_cli_stores(db, root)?,
        None => 0,
    };

    let files_pending = outcome.files_pending;
    let indexing = files_pending > 0;
    db.copilot_update_sync(now, files.len(), files_pending, indexing, None)?;

    Ok(ScanReport {
        detected: true,
        files_seen: files.len(),
        files_pending,
        indexing,
        turns_changed: outcome.turns_changed + store_turns,
        parse_errors: outcome.parse_errors,
    })
}

/// Background worker mirroring `codex::spawn_parser_worker`: a short startup
/// delay, then a scan loop that re-runs immediately on settings changes and
/// tightens to 30 s while a backlog is still indexing.
pub fn spawn_parser_worker(state: AppState) {
    tauri::async_runtime::spawn(async move {
        // Short initial delay so window creation / startup finishes first.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut settings_rx = state.subscribe_settings();

        loop {
            let settings = state.settings();
            let mut indexing = false;

            if settings.copilot_enabled {
                let db = state.db.clone();
                let res =
                    tokio::task::spawn_blocking(move || scan_copilot_sources(&db, &settings)).await;

                match res {
                    Ok(Ok(report)) => {
                        indexing = report.indexing;
                        if report.turns_changed > 0 || report.indexing {
                            state.snapshots.mark_dirty();
                        }
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, "Copilot source scan failed");
                    }
                    Err(err) => {
                        tracing::warn!(%err, "Copilot source scan panicked");
                    }
                }
            }

            let sleep_secs = if indexing { 30 } else { 60 };
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(sleep_secs)) => {}
                changed = settings_rx.changed() => {
                    // A save may have changed the directories or enabled state;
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
    use crate::models::CopilotLimitWindowStored;
    use crate::settings::Settings;

    fn premium_window() -> CopilotLimitWindowStored {
        CopilotLimitWindowStored {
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
        }
    }

    fn isolated_settings() -> Settings {
        // Keep detection deterministic: no real Copilot sources on the host.
        Settings {
            copilot_config_dir: "/nonexistent/copilot-root".to_string(),
            copilot_otel_dir: "/nonexistent/copilot-otel".to_string(),
            copilot_scan_vscode: false,
            copilot_limits_enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn copilot_limits_state_round_trips_host_and_credential_source() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = crate::db::Db::open(&dir.path().join("test.db")).unwrap();

        db.copilot_record_limits_success(
            Some("pro+"),
            Some("octocat"),
            Some("tenant.ghe.com"),
            true,
            "gh_cli",
            None,
            1767225600,
        )
        .unwrap();

        let stored = db.copilot_latest_limits().unwrap();
        assert_eq!(stored.enterprise_host.as_deref(), Some("tenant.ghe.com"));
        assert_eq!(stored.credential_source.as_deref(), Some("gh_cli"));
        assert!(stored.token_based_billing);
    }

    #[test]
    fn stored_limits_from_another_host_are_not_surfaced() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = crate::db::Db::open(&dir.path().join("test.db")).unwrap();
        let settings = isolated_settings();

        db.copilot_replace_limit_windows(&[premium_window()])
            .unwrap();
        db.copilot_record_limits_success(
            Some("pro"),
            Some("octocat"),
            Some("tenant.ghe.com"),
            false,
            "keychain_oauth",
            Some(1767225600),
            1767225600,
        )
        .unwrap();

        // The row belongs to tenant.ghe.com; the default github.com
        // configuration must not surface its plan, login, or quota windows,
        // and the recorded credential source (which belongs to the other
        // host) must not leak into the fallback either.
        let status = build_copilot_status(&db, &settings, "none");
        assert!(status.windows.is_empty());
        assert_eq!(status.plan, None);
        assert_eq!(status.account_login, None);
        assert_eq!(status.auth_source, "none");

        // With the matching host configured, the same row is surfaced and the
        // recorded credential source is the fallback when live discovery
        // finds nothing.
        let mut ghe_settings = isolated_settings();
        ghe_settings.copilot_enterprise_host = "tenant.ghe.com".to_string();
        let status = build_copilot_status(&db, &ghe_settings, "none");
        assert!(!status.windows.is_empty());
        assert_eq!(status.plan.as_deref(), Some("pro"));
        assert_eq!(status.account_login.as_deref(), Some("octocat"));
        assert_eq!(status.auth_source, "keychain_oauth");

        // A live discovery result always wins over the recorded source.
        let status = build_copilot_status(&db, &ghe_settings, "gh_cli");
        assert_eq!(status.auth_source, "gh_cli");
    }

    #[test]
    fn credential_source_fallback_requires_no_live_discovery_match() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = crate::db::Db::open(&dir.path().join("test.db")).unwrap();
        let settings = isolated_settings();

        // No stored row at all: the honest answer stays "none".
        let status = build_copilot_status(&db, &settings, "none");
        assert_eq!(status.auth_source, "none");

        db.copilot_record_limits_success(
            None,
            None,
            None,
            false,
            "local_copilot",
            None,
            1767225600,
        )
        .unwrap();
        let status = build_copilot_status(&db, &settings, "none");
        assert_eq!(status.auth_source, "local_copilot");
    }

    #[test]
    fn detection_requires_sources_and_respects_vscode_toggle() {
        // No real Copilot sources should exist for a synthetic empty config
        // dir; point everything at a non-existent path to stay deterministic.
        let mut settings = Settings {
            copilot_config_dir: "/nonexistent/copilot-root".to_string(),
            copilot_otel_dir: "/nonexistent/copilot-otel".to_string(),
            copilot_scan_vscode: false,
            ..Default::default()
        };

        // CLI root missing -> not detected regardless of the VS Code toggle.
        assert!(!is_copilot_detected(&settings));

        settings.copilot_scan_vscode = true;
        // Detection now also depends on real VS Code installs on the host;
        // the result must at least equal `vscode::any_user_dir_exists()`.
        assert_eq!(
            is_copilot_detected(&settings),
            vscode::any_user_dir_exists()
        );
    }

    #[test]
    fn window_kind_classification() {
        assert_eq!(classify_window_kind("premium_interactions"), "premium");
        assert_eq!(classify_window_kind("chat"), "chat");
        assert_eq!(classify_window_kind("some_dynamic_quota"), "custom");
    }

    #[test]
    fn error_status_classification() {
        assert_eq!(
            classify_error_status(Some("Token expired, sign in again")),
            "token_expired"
        );
        assert_eq!(
            classify_error_status(Some("HTTP 401 Unauthorized")),
            "token_expired"
        );
        assert_eq!(
            classify_error_status(Some("403 Forbidden")),
            "auth_not_found"
        );
        assert_eq!(
            classify_error_status(Some("rate-limited by API")),
            "rate_limited"
        );
        assert_eq!(classify_error_status(None), "not_configured");
    }
}
