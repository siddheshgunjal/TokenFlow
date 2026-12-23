use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, State};
use zeroize::Zeroize;

use chrono::{Datelike, Local, NaiveDate};

use crate::{
    copilot_auth,
    error::AppError,
    logs::LogExportResult,
    models::{
        AntigravityDetails, AntigravityStatus, AntigravityUsageRange, BalanceSnapshot,
        ClaudeDetails, ClaudeStatus, ClaudeUsageRange, ClearDataResult, CodexDetails, CodexStatus,
        CodexUsageRange, CopilotBillingStatus, CopilotCreditSnapshot, CopilotDetails,
        CopilotDeviceLoginPrompt, CopilotDeviceLoginState, CopilotStatus, CopilotUsageRange,
        DashboardSummary, DayUsageDetail, DeepSeekStatus, GeminiDetails, GeminiStatus,
        GeminiUsageRange, GoogleLoginState, MistralDetails, MistralKeyStatus, MistralNamedWindow,
        MistralUsageRange, ModelCatalogEntry, ModelMutationResult, ModelPerformance, ModelRef,
        ModelUsage, OpenCodeCreditSnapshot, OpenCodeDetails, OpenCodeStatus, OpenCodeUsageRange,
        OpenRouterSnapshot, OpenRouterStatus, ProxyStatus, RefreshResult, RequestCount,
        RequestExportResult, RequestFilterOptions, RequestFilters, RequestSource, SpeedSummary,
    },
    secrets::{self, KeyringStore, SecretStore},
    settings::{Settings, SettingsView},
    state::{AppState, TrayAnchor},
};

/// Returns the cached core snapshot, building it if none exists yet.
#[tauri::command]
pub async fn get_core_snapshot(state: State<'_, AppState>) -> Result<DashboardSummary, String> {
    let state = state.inner().clone();
    match state.snapshots.current() {
        Some(snapshot) => Ok((*snapshot).clone()),
        None => state
            .snapshots
            .rebuild()
            .await
            .map(|snapshot| (*snapshot).clone())
            .map_err(|err| err.to_string()),
    }
}

/// Unified manual refresh used by both the dashboard and the widget.
///
/// Acquires the refresh coordinator, performs at most one DeepSeek and one
/// OpenRouter network call each (skipped if a refresh landed within the last
/// 2s), rebuilds the core snapshot, and returns it with any non-fatal
/// provider errors.
#[tauri::command]
pub async fn refresh_core(state: State<'_, AppState>) -> Result<RefreshResult, String> {
    let state = state.inner().clone();

    let deepseek_error = crate::deepseek::refresh_core_step(&state).await;
    let openrouter_error = crate::openrouter::refresh_core_step(&state).await;
    let _claude_error = crate::claude_limits::refresh_core_step(&state).await;
    let _codex_error = crate::codex_limits::refresh_core_step(&state).await;
    let _copilot_error = crate::copilot_limits::refresh_core_step(&state).await;
    let _antigravity_error = crate::antigravity_limits::refresh_core_step(&state).await;
    let _gemini_error = crate::gemini_limits::refresh_core_step(&state).await;
    let opencode_error = crate::opencode_limits::refresh_core_step(&state).await;
    let copilot_billing_error = crate::copilot_billing::refresh_core_step(&state).await;
    let opencode_billing_error = crate::opencode_billing::refresh_core_step(&state).await;
    let mistral_error = crate::mistral_billing::refresh_core_step(&state).await;

    let snapshot = match state.snapshots.rebuild().await {
        Ok(snapshot) => (*snapshot).clone(),
        Err(err) => return Err(err.to_string()),
    };

    Ok(RefreshResult {
        snapshot,
        deepseek_error,
        copilot_billing_error,
        opencode_error,
        opencode_billing_error,
        openrouter_error,
        mistral_error,
    })
}

/// Deprecated alias for [`get_core_snapshot`]. Kept for one release so older
/// UI builds keep working; it ignores `days` and always returns the core-owned
/// fixed-range snapshot.
#[tauri::command]
pub async fn get_dashboard(
    state: State<'_, AppState>,
    _days: Option<u32>,
) -> Result<DashboardSummary, String> {
    get_core_snapshot(state).await
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || settings_view(&state))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let settings = settings.normalized();
    let widget_always_on_top = settings.widget_always_on_top;
    let desired_autostart = settings.launch_at_login;

    settings.validate().map_err(|err| err.to_string())?;

    let previous = state.settings();
    let proxy_changed = previous.proxy_config_differs(&settings);
    let expected_settings = settings.clone();

    let stored_autostart = previous.launch_at_login;
    crate::autostart::apply(&app, stored_autostart, desired_autostart)
        .await
        .map_err(|err| err.to_string())?;

    let snapshots = state.snapshots.clone();
    let update_state = state.clone();
    tokio::task::spawn_blocking(move || update_state.update_settings(settings))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())?;

    // Copilot credentials are host-namespaced in the keychain: a host change
    // must re-resolve both Copilot secrets so a github.com token is never
    // offered to an Enterprise host (or vice versa).
    if previous.copilot_enterprise_host != expected_settings.copilot_enterprise_host {
        let re_state = state.clone();
        let re_host = expected_settings.copilot_enterprise_host.clone();
        tokio::task::spawn_blocking(move || {
            let hosts = copilot_auth::resolve_copilot_hosts(&re_host);
            let store = KeyringStore::new();
            let oauth = secrets::resolve_copilot_secret(
                &store,
                &secrets::copilot_oauth_account(&hosts.display_host),
            );
            re_state.replace_copilot_oauth_secret(oauth);
            let pat = secrets::resolve_copilot_secret(
                &store,
                &secrets::copilot_billing_pat_account(&hosts.display_host),
            );
            re_state.replace_copilot_pat_secret(pat);
        })
        .await
        .map_err(|err| err.to_string())?;
    }

    // Proxy port, upstream, enablement, and LAN changes rebind affected engines
    // in place instead of requiring an app restart. Wait briefly so the returned
    // view reflects the new status (or surfaces a bind error).
    if proxy_changed {
        state.request_proxy_restart();
        wait_for_proxy_rebind(&state, &expected_settings).await;
    }

    // Re-enabling DeepSeek should not wait a full poll interval for its first
    // balance fetch. Mirror the key-save refresh, but only on the false -> true
    // transition so ordinary saves never trigger a network call.
    if !previous.deepseek_enabled && expected_settings.deepseek_enabled && state.has_deepseek_key()
    {
        let refresh_state = state.clone();
        tauri::async_runtime::spawn(async move {
            let _ = crate::deepseek::refresh_guarded(&refresh_state).await;
            refresh_state.snapshots.mark_dirty();
        });
    }

    // Same false -> true refresh for OpenRouter: re-enabling tracking should
    // not wait a full poll interval for the first credits/limits fetch.
    if !previous.openrouter_enabled
        && expected_settings.openrouter_enabled
        && state.has_openrouter_key()
    {
        let refresh_state = state.clone();
        tauri::async_runtime::spawn(async move {
            let _ = crate::openrouter::refresh_guarded(&refresh_state).await;
            refresh_state.snapshots.mark_dirty();
        });
    }

    let view_state = state.clone();
    let view = tokio::task::spawn_blocking(move || settings_view(&view_state))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())?;

    // The proxy/upstream config can change what the snapshot should report.
    snapshots.mark_dirty();

    if let Some(window) = app.get_webview_window("widget") {
        if let Err(err) = window.set_always_on_top(widget_always_on_top) {
            tracing::warn!(%err, "could not apply the widget always-on-top setting");
        }
    }

    Ok(view)
}

/// Waits up to ~3 seconds for every engine proxy task to publish a status
/// matching the saved configuration. A bind error for an enabled engine also
/// satisfies the wait so the error is surfaced immediately.
async fn wait_for_proxy_rebind(state: &AppState, settings: &Settings) {
    let expected = settings.engine_configs();
    for _ in 0..60 {
        let status = state.proxy_status();
        let all_settled = expected.iter().all(|cfg| {
            let slug = cfg.engine.as_str();
            let Some(st) = status.engines.iter().find(|e| e.engine == slug) else {
                return false;
            };
            if cfg.enabled {
                st.enabled
                    && st.bind_address == cfg.bind_addr().to_string()
                    && st.upstream_url == cfg.upstream_url
                    && (st.running || st.error.is_some())
            } else {
                !st.enabled && !st.running
            }
        });
        if all_settled {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    tracing::warn!("proxy supervisor did not publish the new engine configuration in time");
}

#[tauri::command]
pub async fn save_deepseek_api_key(
    state: State<'_, AppState>,
    api_key: Option<String>,
) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let key = api_key
        .map(|mut value| {
            let trimmed = value.trim().to_string();
            value.zeroize();
            zeroize::Zeroizing::new(trimmed)
        })
        .filter(|value| !value.is_empty());

    let view = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let store = KeyringStore::new();
            let mut delete_error = None;
            match key.as_ref() {
                Some(key) => store
                    .set(secrets::DEEPSEEK_ACCOUNT, key.as_str())
                    .map_err(secret_error)?,
                None => {
                    secrets::remove_legacy_key(&state.db).map_err(|err| {
                        AppError::Secret(format!(
                            "The legacy SQLite key could not be removed: {err}"
                        ))
                    })?;
                    delete_error = store.delete(secrets::DEEPSEEK_ACCOUNT).err();
                }
            }

            let resolution = secrets::resolve(&state.db, &store);
            state.replace_secret_state(resolution);
            if let Some(err) = delete_error {
                return Err(secret_error(err));
            }
            settings_view(&state)
        }
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    if view.has_deepseek_api_key {
        let state = state.clone();
        tauri::async_runtime::spawn(async move {
            // Route through the coordinator so this cannot interleave with the
            // periodic worker, and let the snapshot pick up the new balance.
            let _ = crate::deepseek::refresh_guarded(&state).await;
            state.snapshots.mark_dirty();
        });
    } else {
        // Removing the key changes what the snapshot should show.
        state.snapshots.mark_dirty();
    }

    Ok(view)
}

/// Re-reads the OS keychain and retries a pending legacy migration. This is
/// exposed so users can recover from a transiently locked/unavailable keyring
/// without restarting the app.
#[tauri::command]
pub async fn retry_deepseek_keychain(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let view = tokio::task::spawn_blocking(move || {
        let resolution = secrets::resolve(&state.db, &KeyringStore::new());
        state.replace_secret_state(resolution);
        settings_view(&state)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    // A key that was previously unavailable may now resolve, which changes
    // what the snapshot should show.
    snapshots.mark_dirty();

    Ok(view)
}

#[tauri::command]
pub async fn get_deepseek_status(state: State<'_, AppState>) -> Result<DeepSeekStatus, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || build_deepseek_status(&state))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

/// Deprecated; the UI now uses `refresh_core`. Kept for one release. Routes
/// through the coordinator and marks the snapshot dirty so the new balance is
/// picked up by the next `core-snapshot`.
#[tauri::command]
pub async fn refresh_deepseek_balance(
    state: State<'_, AppState>,
) -> Result<Vec<BalanceSnapshot>, String> {
    let state = state.inner().clone();
    match crate::deepseek::refresh_guarded(&state).await {
        Ok(Some(snapshots)) => Ok(snapshots),
        Ok(None) => Ok(Vec::new()),
        Err(err) => Err(err.to_string()),
    }
}

#[tauri::command]
pub async fn get_balance_history(
    state: State<'_, AppState>,
    currency: String,
    since: i64,
    until: i64,
) -> Result<Vec<BalanceSnapshot>, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.balance_history(&currency, since, until))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn save_openrouter_api_key(
    state: State<'_, AppState>,
    api_key: Option<String>,
) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let key = api_key
        .map(|mut value| {
            let trimmed = value.trim().to_string();
            value.zeroize();
            zeroize::Zeroizing::new(trimmed)
        })
        .filter(|value| !value.is_empty());

    let view = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let store = KeyringStore::new();
            match key.as_ref() {
                Some(key) => secrets::store_openrouter_credential(&store, key.as_str())?,
                None => secrets::delete_openrouter_credential(&store)?,
            }

            let resolution = secrets::resolve_openrouter_secret(&store);
            state.replace_openrouter_secret_state(resolution);
            settings_view(&state)
        }
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    if view.has_openrouter_api_key {
        let state = state.clone();
        tauri::async_runtime::spawn(async move {
            // Route through the coordinator so this cannot interleave with the
            // periodic worker, and let the snapshot pick up the new balance.
            let _ = crate::openrouter::refresh_guarded(&state).await;
            state.snapshots.mark_dirty();
        });
    } else {
        // Removing the key changes what the snapshot should show.
        state.snapshots.mark_dirty();
    }

    Ok(view)
}

/// Re-reads the OS keychain for the OpenRouter key. Exposed so users can
/// recover from a transiently locked/unavailable keyring without restarting
/// the app.
#[tauri::command]
pub async fn retry_openrouter_keychain(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let view = tokio::task::spawn_blocking(move || {
        let resolution = secrets::resolve_openrouter_secret(&KeyringStore::new());
        state.replace_openrouter_secret_state(resolution);
        settings_view(&state)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    // A key that was previously unavailable may now resolve, which changes
    // what the snapshot should show.
    snapshots.mark_dirty();

    Ok(view)
}

#[tauri::command]
pub async fn get_openrouter_status(state: State<'_, AppState>) -> Result<OpenRouterStatus, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || build_openrouter_status(&state))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

/// Routes through the refresh coordinator so a manual refresh cannot
/// interleave with the periodic worker, and marks the snapshot dirty so the
/// new balance is picked up by the next `core-snapshot`.
#[tauri::command]
pub async fn refresh_openrouter_balance(
    state: State<'_, AppState>,
) -> Result<Option<OpenRouterSnapshot>, String> {
    let state = state.inner().clone();
    match crate::openrouter::refresh_guarded(&state).await {
        Ok(snapshot) => Ok(snapshot),
        Err(err) => Err(err.to_string()),
    }
}

#[tauri::command]
pub async fn get_openrouter_balance_history(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
) -> Result<Vec<BalanceSnapshot>, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.openrouter_balance_history(since, until))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

/// Builds a read-only, per-hour breakdown for one local calendar day.
///
/// This is a lazy command: the payload is computed on demand and is not part
/// of the core snapshot, so the dashboard and widget are unaffected.
#[tauri::command]
pub async fn get_day_usage_detail(
    state: State<'_, AppState>,
    date: String,
) -> Result<DayUsageDetail, String> {
    let parsed = NaiveDate::parse_from_str(&date, "%Y-%m-%d")
        .map_err(|_| "Invalid date; expected YYYY-MM-DD".to_string())?;
    let state = state.inner().clone();

    tokio::task::spawn_blocking(move || state.db.day_usage_detail(parsed))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn clear_usage_data(state: State<'_, AppState>) -> Result<ClearDataResult, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let result = tokio::task::spawn_blocking(move || state.db.clear_usage_data())
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())?;

    // The usage tables are now empty; the snapshot must be rebuilt.
    snapshots.mark_dirty();

    Ok(result)
}

#[tauri::command]
pub async fn get_model_catalog(
    state: State<'_, AppState>,
) -> Result<Vec<ModelCatalogEntry>, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.model_catalog())
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

/// Lazy, read-only per-model performance payload. This is deliberately not
/// part of the core snapshot: it covers every distinct model ever recorded
/// (not the snapshot's top-12) and is fetched only when the Speed tab is
/// shown. The widget never calls it.
#[tauri::command]
pub async fn get_model_usage_range(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
) -> Result<Vec<ModelUsage>, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.models_between(since, until))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_model_performance(
    state: State<'_, AppState>,
    since: Option<i64>,
    until: Option<i64>,
) -> Result<ModelPerformance, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || match (since, until) {
        (Some(s), Some(u)) => state.db.model_performance_between(s, u),
        _ => state.db.model_performance(),
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())
}

/// Lazy overall-speed summary for an arbitrary `[since, until)` window. The
/// Model speed card uses it to follow the dashboard's selected day and
/// Day/Week/Month range instead of a fixed snapshot range. Not part of the
/// core snapshot; the widget never calls it.
#[tauri::command]
pub async fn get_speed_summary(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
) -> Result<SpeedSummary, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.speed_summary(since, until))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn delete_model_data(
    state: State<'_, AppState>,
    models: Vec<ModelRef>,
) -> Result<ModelMutationResult, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();

    let result = tokio::task::spawn_blocking(move || state.db.delete_model_data(&models))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())?;

    snapshots.mark_dirty();
    if let Err(err) = snapshots.rebuild().await {
        tracing::warn!(%err, "snapshot rebuild after deleting model data failed");
    }

    tracing::info!(
        rows_affected = result.rows_affected,
        models = result.models.len(),
        "deleted model usage"
    );

    Ok(result)
}

#[tauri::command]
pub async fn merge_models(
    state: State<'_, AppState>,
    sources: Vec<ModelRef>,
    target: ModelRef,
) -> Result<ModelMutationResult, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();

    let result = tokio::task::spawn_blocking(move || state.db.merge_models(&sources, &target))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())?;

    snapshots.mark_dirty();
    if let Err(err) = snapshots.rebuild().await {
        tracing::warn!(%err, "snapshot rebuild after merging models failed");
    }

    tracing::info!(
        rows_affected = result.rows_affected,
        sources = result.models.len(),
        "merged model usage"
    );

    Ok(result)
}

#[tauri::command]
pub fn get_proxy_status(state: State<'_, AppState>) -> ProxyStatus {
    state.proxy_status()
}

/// Distinct models and endpoints for the export filter dropdowns.
#[tauri::command]
pub async fn get_request_filter_options(
    state: State<'_, AppState>,
    source: Option<RequestSource>,
) -> Result<RequestFilterOptions, String> {
    let state = state.inner().clone();
    let source = source.unwrap_or_default();
    tokio::task::spawn_blocking(move || state.db.request_filter_options_for(source))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

/// Live match count for the export dialog, with the resolved window.
#[tauri::command]
pub async fn count_requests(
    state: State<'_, AppState>,
    filters: RequestFilters,
) -> Result<RequestCount, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.count_requests(&filters))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

/// Writes the filtered request history to a CSV file in the user's Downloads
/// directory and returns its absolute path and name. No file-dialog plugin is
/// involved: the file is generated and saved in Rust.
#[tauri::command]
pub async fn export_requests(
    app: AppHandle,
    state: State<'_, AppState>,
    filters: RequestFilters,
) -> Result<RequestExportResult, String> {
    let state = state.inner().clone();
    let directory = resolve_export_dir(&app);

    tokio::task::spawn_blocking(move || -> Result<RequestExportResult, AppError> {
        use std::io::Write;
        let directory = directory
            .ok_or_else(|| AppError::Config("Could not determine a download directory".into()))?;
        std::fs::create_dir_all(&directory)?;

        let file_name = export_file_name(&filters);
        let path = unique_export_path(&directory, &file_name);

        let file = std::fs::File::create(&path)?;
        let mut writer = std::io::BufWriter::new(file);
        // UTF-8 BOM so spreadsheets read non-ASCII model names correctly.
        writer.write_all(b"\xEF\xBB\xBF")?;

        let result = state.db.write_requests_csv(&filters, &mut writer)?;
        writer.flush()?;

        Ok(RequestExportResult {
            path: path.to_string_lossy().into_owned(),
            file_name,
            rows: result.rows,
            since: result.since,
            until: result.until,
        })
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())
}

/// Exports the recent application logs to a text file under `TokenFlow/logs`
/// in the user's Downloads directory. The window covers the last `minutes`
/// minutes and keeps whole events (a header line with its RFC3339 timestamp
/// plus all continuation lines beneath it).
#[tauri::command]
pub async fn export_logs(app: AppHandle, minutes: u64) -> Result<LogExportResult, String> {
    match minutes {
        10 | 20 | 30 | 45 | 60 => {}
        _ => return Err("minutes must be one of 10, 20, 30, 45, or 60".to_string()),
    }

    let log_dir = app
        .path()
        .app_data_dir()
        .map_err(|err| format!("Could not determine the app data directory: {err}"))?
        .join("logs");
    let export_dir = resolve_export_dir(&app)
        .ok_or_else(|| "Could not determine a download directory".to_string())?
        .join("logs");

    tokio::task::spawn_blocking(move || -> Result<LogExportResult, AppError> {
        std::fs::create_dir_all(&export_dir)?;

        let filtered = crate::logs::collect_logs(&log_dir, minutes)?;

        let file_name = crate::logs::log_export_file_name(minutes);
        let path = unique_export_path(&export_dir, &file_name);
        std::fs::write(&path, &filtered.text)?;

        let bytes = std::fs::metadata(&path)?.len();
        tracing::info!(
            path = %path.display(),
            lines = filtered.lines,
            bytes,
            minutes,
            "logs exported"
        );

        Ok(LogExportResult {
            path: path.to_string_lossy().into_owned(),
            file_name,
            lines: filtered.lines,
            bytes,
            since: filtered.since,
        })
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())
}

/// Downloads, then document, then home — the first that exists.
/// Exports are always written into a `TokenFlow` subfolder under the resolved
/// base so files accumulate in one place instead of cluttering Downloads.
fn resolve_export_dir(app: &AppHandle) -> Option<std::path::PathBuf> {
    let base = app
        .path()
        .download_dir()
        .ok()
        .or_else(|| app.path().document_dir().ok())
        .or_else(|| app.path().home_dir().ok())?;
    Some(base.join("TokenFlow"))
}

/// `tokenflow-requests_<period>_<models>_<endpoints>_<yyyymmdd-hhmmss>.csv`.
fn export_file_name(filters: &RequestFilters) -> String {
    let period = match filters.period {
        crate::models::RequestPeriod::All => "all-time".to_string(),
        crate::models::RequestPeriod::Date => filters
            .date
            .as_deref()
            .map(sanitize_file_token)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "date".to_string()),
        crate::models::RequestPeriod::Week => {
            match filters
                .date
                .as_deref()
                .and_then(|text| chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").ok())
            {
                Some(anchor) => {
                    let start = anchor
                        - chrono::Duration::days(i64::from(
                            anchor.weekday().num_days_from_sunday(),
                        ));
                    format!("week-of-{}", start.format("%Y-%m-%d"))
                }
                None => "week".to_string(),
            }
        }
        crate::models::RequestPeriod::Month => {
            match filters
                .date
                .as_deref()
                .and_then(|text| chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").ok())
            {
                Some(anchor) => format!("{}", anchor.format("%Y-%m")),
                None => "month".to_string(),
            }
        }
    };

    let has_filter = !filters.models.is_empty()
        || (filters.source == RequestSource::Ollama && !filters.endpoints.is_empty());
    let suffix = if has_filter { "-filtered" } else { "" };

    match filters.source {
        RequestSource::Ollama => format!("ollama-{period}{suffix}.csv"),
        RequestSource::Claude => format!("claude-{period}{suffix}.csv"),
        RequestSource::Codex => format!("codex-{period}{suffix}.csv"),
        RequestSource::Copilot => format!("copilot-{period}{suffix}.csv"),
        RequestSource::OpenCode => format!("opencode-{period}{suffix}.csv"),
    }
}

/// Replaces path-illegal characters (and control bytes) with `-`.
fn sanitize_file_token(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '?' | '*' | '\n' | '\r' => '-',
            _ => c,
        })
        .collect()
}

/// Returns a non-colliding path, appending `-2`, `-3`, … as needed.
fn unique_export_path(directory: &std::path::Path, file_name: &str) -> std::path::PathBuf {
    let ext = std::path::Path::new(file_name)
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_else(|| "csv".to_string());
    let stem = std::path::Path::new(file_name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| file_name.to_string());

    let mut candidate = directory.join(file_name);
    let mut counter = 2u32;
    while candidate.exists() {
        candidate = directory.join(format!("{stem}-{counter}.{ext}"));
        counter += 1;
    }
    candidate
}

#[tauri::command]
pub async fn show_main_window(app: AppHandle) -> Result<(), String> {
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| "core is not ready".to_string())?
        .inner()
        .clone();
    let _guard = state.window_lock.lock().await;
    let window = crate::windows::ensure_window_locked(&app, &state, "main").await?;
    let state_for_main = state.clone();

    crate::windows::run_on_main_thread(&app, move || {
        // On Linux the window is kept after closing; its renderer was terminated
        // while hidden, so reload the page before revealing it.
        #[cfg(target_os = "linux")]
        if state_for_main.main_window.take_suspended() {
            crate::windows::reload_window(&window);
        }

        window.show().map_err(|err| err.to_string())?;
        window.unminimize().map_err(|err| err.to_string())?;
        window.set_focus().map_err(|err| err.to_string())?;
        state_for_main.main_window.set_visible(true);
        Ok::<(), String>(())
    })
    .await?
}

#[tauri::command]
pub async fn toggle_widget(app: AppHandle, visible: Option<bool>) -> Result<bool, String> {
    toggle_widget_window(&app, visible).await
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    app.exit(0);
}

/// Shared by the tray menu and the `toggle_widget` command.
///
/// The widget is created on first open. Hiding it tears down its renderer
/// immediately: Linux keeps the hidden window/webview shell (reloading on the
/// next open) to avoid wry's GObject-cycle leak, while Windows and macOS
/// destroy the window.
///
/// A reopen never maps the window immediately. The shell reloads while hidden
/// and the frontend calls `widget_ready` after the first snapshot is rendered;
/// only then does the window appear. A 2000 ms fallback reveals the loading or
/// error state if the signal never arrives.
pub async fn toggle_widget_window(app: &AppHandle, visible: Option<bool>) -> Result<bool, String> {
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| "core is not ready".to_string())?
        .inner()
        .clone();
    let guard = state.window_lock.clone().lock_owned().await;
    let existing = app.get_webview_window("widget");

    if existing.is_none() && visible == Some(false) {
        state.widget_window.cancel_pending_show();
        state.widget_window.set_visible(false);
        return Ok(false);
    }

    let window = match existing {
        Some(window) => window,
        None => crate::windows::ensure_window_locked(app, &state, "widget").await?,
    };

    let window_for_main = window.clone();
    let app_for_main = app.clone();
    let state_for_main = state.clone();

    let (target, should_destroy) = crate::windows::run_on_main_thread(app, move || {
        let target = match visible {
            Some(value) => value,
            None => !window_for_main.is_visible().unwrap_or(false),
        };

        if target {
            let always_on_top = state_for_main.settings().widget_always_on_top;
            if let Err(err) = window_for_main.set_always_on_top(always_on_top) {
                tracing::warn!(%err, "could not set widget always-on-top");
            }

            if window_for_main.is_visible().unwrap_or(false) {
                // Already on screen; just re-anchor and focus it.
                state_for_main.widget_window.cancel_pending_show();
                reveal_widget(&window_for_main, &state_for_main)?;
                return Ok::<(bool, bool), String>((true, false));
            }

            // Count the window as requested while it loads so the idle recycle
            // cannot replace the core before it is mapped. The hidden window is
            // skipped by the snapshot bridge until it is actually visible.
            state_for_main.widget_window.set_visible(true);
            let show_generation = state_for_main.widget_window.begin_show();

            #[cfg(target_os = "linux")]
            if state_for_main.widget_window.take_suspended() {
                crate::windows::reload_window(&window_for_main);
            }

            schedule_widget_show_fallback(app_for_main, state_for_main, show_generation);
            Ok((true, false))
        } else {
            state_for_main.widget_window.cancel_pending_show();
            window_for_main.hide().map_err(|err| err.to_string())?;
            state_for_main.widget_window.set_visible(false);
            if let Err(err) = app_for_main.emit("widget-hidden", ()) {
                tracing::warn!(%err, "could not emit widget-hidden");
            }

            #[cfg(target_os = "linux")]
            {
                // Kill the renderer now instead of keeping a warm widget. The
                // hidden window and webview shell remain for a leak-free reload;
                // the core recycle releases the UI-process working set later.
                crate::windows::terminate_web_process(&window_for_main);
                state_for_main.widget_window.set_suspended(true);
                Ok((false, false))
            }

            #[cfg(not(target_os = "linux"))]
            {
                Ok((false, true))
            }
        }
    })
    .await??;

    #[cfg(not(target_os = "linux"))]
    if should_destroy {
        crate::windows::schedule_window_destroy(app.clone(), window, guard);
    }

    #[cfg(target_os = "linux")]
    let _ = (should_destroy, guard);

    Ok(target)
}

/// Called by the widget frontend once its first snapshot is rendered.
///
/// The window stays hidden until this signal so the user never sees the blank
/// frame produced by a fresh `WebKitWebProcess`/WebView2 load.
#[tauri::command]
pub async fn widget_ready(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), String> {
    if window.label() != "widget" {
        return Ok(());
    }
    let state = state.inner().clone();
    crate::windows::run_on_main_thread(&app, move || {
        if !state.widget_window.take_pending_show() {
            return Ok(());
        }
        tracing::info!("widget reported ready; revealing");
        reveal_widget(&window, &state)
    })
    .await?
}

/// Maps and focuses the widget at the tray anchor.
fn reveal_widget(window: &tauri::WebviewWindow, state: &AppState) -> Result<(), String> {
    position_widget(window, state);
    window.show().map_err(|err| err.to_string())?;
    window.set_focus().map_err(|err| err.to_string())?;
    position_widget(window, state);
    state.widget_window.set_visible(true);

    // The hook buffers updates while hidden; `widget-shown` tells it to flush
    // the buffer and sync so the reveal is current.
    if let Err(err) = window.app_handle().emit("widget-shown", ()) {
        tracing::warn!(%err, "could not emit widget-shown");
    }
    Ok(())
}

/// Safety net for a missing `widget_ready` signal (page error or IPC failure).
fn schedule_widget_show_fallback(app: AppHandle, state: AppState, generation: u64) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(2000)).await;

        let app_for_task = app.clone();
        let _ = app.run_on_main_thread(move || {
            if !state.widget_window.take_pending_show_for(generation) {
                return;
            }
            let Some(window) = app_for_task.get_webview_window("widget") else {
                return;
            };
            tracing::info!(generation, "widget readiness timed out; revealing");
            if let Err(err) = reveal_widget(&window, &state) {
                tracing::warn!(%err, "could not reveal widget after readiness timeout");
            }
        });
    });
}

/// Widget size from `tauri.conf.json`. `outer_size()` returns zero until the
/// window is mapped, so this is used for the first reveal.
const WIDGET_LOGICAL_WIDTH: f64 = 348.0;
const WIDGET_LOGICAL_HEIGHT: f64 = 320.0;
const WIDGET_MIN_LOGICAL_HEIGHT: f64 = 240.0;

#[tauri::command]
pub async fn get_claude_usage(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    bucket: String,
) -> Result<ClaudeUsageRange, String> {
    if !matches!(bucket.as_str(), "hour" | "day") {
        return Err("Invalid bucket; expected 'hour' or 'day'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.claude_usage_range(since, until, &bucket))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_claude_details(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    tab: String,
) -> Result<ClaudeDetails, String> {
    if !matches!(tab.as_str(), "projects" | "sessions" | "models") {
        return Err("Invalid tab; expected 'projects', 'sessions', or 'models'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.claude_details(since, until, &tab))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_claude_status(state: State<'_, AppState>) -> Result<ClaudeStatus, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let settings = state.settings();
        crate::claude::build_claude_status(&state.db, &settings)
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn export_claude_details(
    app: AppHandle,
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    tab: String,
) -> Result<RequestExportResult, String> {
    if !matches!(tab.as_str(), "projects" | "sessions" | "models") {
        return Err("Invalid tab; expected 'projects', 'sessions', or 'models'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    let directory = resolve_export_dir(&app);

    tokio::task::spawn_blocking(move || -> Result<RequestExportResult, AppError> {
        use std::io::Write;
        let directory = directory
            .ok_or_else(|| AppError::Config("Could not determine a download directory".into()))?;
        std::fs::create_dir_all(&directory)?;

        let date_tag = Local::now().format("%Y%m%d");
        let file_name = format!("claude-{tab}-{date_tag}.csv");
        let path = unique_export_path(&directory, &file_name);

        let file = std::fs::File::create(&path)?;
        let mut writer = std::io::BufWriter::new(file);
        writer.write_all(b"\xEF\xBB\xBF")?;
        let rows = state
            .db
            .claude_write_details_csv(since, until, &tab, &mut writer)?;
        writer.flush()?;

        Ok(RequestExportResult {
            path: path.to_string_lossy().into_owned(),
            file_name,
            rows,
            since: Some(since),
            until: Some(until),
        })
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_codex_usage(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    bucket: String,
) -> Result<CodexUsageRange, String> {
    if !matches!(bucket.as_str(), "hour" | "day") {
        return Err("Invalid bucket; expected 'hour' or 'day'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.codex_usage_range(since, until, &bucket))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_codex_details(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    tab: String,
) -> Result<CodexDetails, String> {
    if !matches!(tab.as_str(), "projects" | "sessions" | "models") {
        return Err("Invalid tab; expected 'projects', 'sessions', or 'models'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.codex_details(since, until, &tab))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_codex_status(state: State<'_, AppState>) -> Result<CodexStatus, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let settings = state.settings();
        crate::codex::build_codex_status(&state.db, &settings)
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn export_codex_details(
    app: AppHandle,
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    tab: String,
) -> Result<RequestExportResult, String> {
    if !matches!(tab.as_str(), "projects" | "sessions" | "models") {
        return Err("Invalid tab; expected 'projects', 'sessions', or 'models'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    let directory = resolve_export_dir(&app);

    tokio::task::spawn_blocking(move || -> Result<RequestExportResult, AppError> {
        use std::io::Write;
        let directory = directory
            .ok_or_else(|| AppError::Config("Could not determine a download directory".into()))?;
        std::fs::create_dir_all(&directory)?;

        let date_tag = Local::now().format("%Y%m%d");
        let file_name = format!("codex-{tab}-{date_tag}.csv");
        let path = unique_export_path(&directory, &file_name);

        let file = std::fs::File::create(&path)?;
        let mut writer = std::io::BufWriter::new(file);
        writer.write_all(b"\xEF\xBB\xBF")?;
        let rows = state
            .db
            .codex_write_details_csv(since, until, &tab, &mut writer)?;
        writer.flush()?;

        Ok(RequestExportResult {
            path: path.to_string_lossy().into_owned(),
            file_name,
            rows,
            since: Some(since),
            until: Some(until),
        })
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_copilot_usage(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    bucket: String,
) -> Result<CopilotUsageRange, String> {
    if !matches!(bucket.as_str(), "hour" | "day") {
        return Err("Invalid bucket; expected 'hour' or 'day'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.copilot_usage_range(since, until, &bucket))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_copilot_details(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    tab: String,
) -> Result<CopilotDetails, String> {
    if !matches!(tab.as_str(), "projects" | "sessions" | "models") {
        return Err("Invalid tab; expected 'projects', 'sessions', or 'models'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.copilot_details(since, until, &tab))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_copilot_status(state: State<'_, AppState>) -> Result<CopilotStatus, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let settings = state.settings();
        let hosts = copilot_auth::resolve_copilot_hosts(&settings.copilot_enterprise_host);
        let oauth_slot = state.copilot_oauth_secret_state();
        let oauth_state = oauth_slot
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let auth_source = copilot_auth::discover_credential(&oauth_state, &settings, &hosts)
            .map(|credential| credential.source.as_str().to_string())
            .unwrap_or_else(|| "none".to_string());
        crate::copilot::build_copilot_status(&state.db, &settings, &auth_source)
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn export_copilot_details(
    app: AppHandle,
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    tab: String,
) -> Result<RequestExportResult, String> {
    if !matches!(tab.as_str(), "projects" | "sessions" | "models") {
        return Err("Invalid tab; expected 'projects', 'sessions', or 'models'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    let directory = resolve_export_dir(&app);

    tokio::task::spawn_blocking(move || -> Result<RequestExportResult, AppError> {
        use std::io::Write;
        let directory = directory
            .ok_or_else(|| AppError::Config("Could not determine a download directory".into()))?;
        std::fs::create_dir_all(&directory)?;

        let date_tag = Local::now().format("%Y%m%d");
        let file_name = format!("copilot-{tab}-{date_tag}.csv");
        let path = unique_export_path(&directory, &file_name);

        let file = std::fs::File::create(&path)?;
        let mut writer = std::io::BufWriter::new(file);
        writer.write_all(b"\xEF\xBB\xBF")?;
        let rows = state
            .db
            .copilot_write_details_csv(since, until, &tab, &mut writer)?;
        writer.flush()?;

        Ok(RequestExportResult {
            path: path.to_string_lossy().into_owned(),
            file_name,
            rows,
            since: Some(since),
            until: Some(until),
        })
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())
}

/// Starts a GitHub Device Flow sign-in for the active Copilot host and opens
/// the validated verification page in the default browser.
#[tauri::command]
pub async fn start_copilot_device_login(
    app: AppHandle,
    state: State<'_, AppState>,
    enterprise_host: Option<String>,
) -> Result<CopilotDeviceLoginPrompt, String> {
    let state = state.inner().clone();
    crate::copilot_limits::start_device_login(&state, &app, enterprise_host)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_copilot_device_login_status(
    state: State<'_, AppState>,
) -> Result<CopilotDeviceLoginState, String> {
    let state = state.inner().clone();
    Ok(crate::copilot_limits::get_device_login_status(&state))
}

#[tauri::command]
pub async fn cancel_copilot_device_login(state: State<'_, AppState>) -> Result<(), String> {
    let state = state.inner().clone();
    crate::copilot_limits::cancel_device_login(&state);
    Ok(())
}

/// Removes the TokenFlow-managed Copilot OAuth token for the active host from
/// the OS keychain, disables quota polling, and re-resolves the secret state.
#[tauri::command]
pub async fn sign_out_copilot(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let view = tokio::task::spawn_blocking(move || {
        let settings = state.settings();
        let hosts = copilot_auth::resolve_copilot_hosts(&settings.copilot_enterprise_host);
        // Stop any in-flight Device Flow poll so it cannot re-store a token
        // after the sign-out.
        crate::copilot_limits::cancel_device_login(&state);
        let account = secrets::copilot_oauth_account(&hosts.display_host);
        let store = KeyringStore::new();
        // Best-effort delete: the entry may never have existed. A locked
        // keychain surfaces through `copilot_key_error` in the settings view.
        let _ = secrets::delete_copilot_credential(&store, &account, secrets::COPILOT_TOKEN_ENV);

        let resolution = secrets::resolve_copilot_secret(&store, &account);
        state.replace_copilot_oauth_secret(resolution);

        let mut updated = state.settings();
        if updated.copilot_limits_enabled {
            updated.copilot_limits_enabled = false;
            let _ = state.update_settings(updated);
        }

        snapshots.mark_dirty();
        settings_view(&state)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    Ok(view)
}

/// Re-reads the OS keychain for both Copilot credentials of the active host.
/// Exposed so users can recover from a transiently locked keyring without
/// restarting the app.
#[tauri::command]
pub async fn retry_copilot_keychain(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let view = tokio::task::spawn_blocking(move || {
        let settings = state.settings();
        let hosts = copilot_auth::resolve_copilot_hosts(&settings.copilot_enterprise_host);
        let store = KeyringStore::new();
        let oauth = secrets::resolve_copilot_secret(
            &store,
            &secrets::copilot_oauth_account(&hosts.display_host),
        );
        state.replace_copilot_oauth_secret(oauth);
        let pat = secrets::resolve_copilot_secret(
            &store,
            &secrets::copilot_billing_pat_account(&hosts.display_host),
        );
        state.replace_copilot_pat_secret(pat);
        settings_view(&state)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    // A key that was previously unavailable may now resolve, which changes
    // what the snapshot should show.
    snapshots.mark_dirty();

    Ok(view)
}

/// Stores (or removes) the Fine-Grained Copilot billing PAT for the active
/// host. The PAT is written to the OS keychain only — fail-closed with
/// read-back verification — and is never persisted elsewhere. Saving a PAT
/// triggers a best-effort first billing poll so the UI shows a balance
/// immediately.
#[tauri::command]
pub async fn save_copilot_billing_pat(
    state: State<'_, AppState>,
    pat: Option<String>,
) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let incoming = pat.map(|value| value.trim().to_string());
    if incoming.as_deref() == Some("") {
        return Err("The Copilot billing PAT cannot be empty.".to_string());
    }
    let should_refresh = incoming.is_some();
    // The closure below moves `state`; keep a handle for the post-save poll.
    let poll_state = state.clone();
    let view = tokio::task::spawn_blocking(move || {
        let settings = state.settings();
        let hosts = copilot_auth::resolve_copilot_hosts(&settings.copilot_enterprise_host);
        let account = secrets::copilot_billing_pat_account(&hosts.display_host);
        let store = KeyringStore::new();

        match incoming {
            Some(token) => {
                // Fail-closed: a keychain that denies the write surfaces the
                // error instead of silently tracking balances with no PAT.
                secrets::store_copilot_credential(
                    &store,
                    &account,
                    &token,
                    secrets::COPILOT_BILLING_PAT_ENV,
                )?;
            }
            None => {
                // Best-effort delete: the entry may never have existed. A
                // locked keychain surfaces through `copilot_key_error` in the
                // settings view.
                let _ = secrets::delete_copilot_credential(
                    &store,
                    &account,
                    secrets::COPILOT_BILLING_PAT_ENV,
                );
            }
        }

        let resolution = secrets::resolve_copilot_secret(&store, &account);
        state.replace_copilot_pat_secret(resolution);
        snapshots.mark_dirty();
        settings_view(&state)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    // Best-effort first poll; the dedicated worker keeps it fresh afterwards.
    if should_refresh && poll_state.has_copilot_billing_pat() {
        let _ = crate::copilot_billing::refresh_billing_once(&poll_state).await;
    }

    Ok(view)
}

/// Billing-poll status for the Settings screen: PAT configured, scope/org,
/// last success/error, detected SKU, and the latest credit snapshot.
#[tauri::command]
pub async fn get_copilot_billing_status(
    state: State<'_, AppState>,
) -> Result<CopilotBillingStatus, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let settings = state.settings();
        let configured = state.has_copilot_billing_pat();
        crate::copilot_billing::build_billing_status(&state.db, &settings, configured)
    })
    .await
    .map_err(|err| err.to_string())
}

/// Copilot credit-balance samples for the shared `BalanceChart`, adapted to
/// the same `BalanceSnapshot` shape DeepSeek uses.
#[tauri::command]
pub async fn get_copilot_balance_history(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
) -> Result<Vec<BalanceSnapshot>, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.copilot_credit_balance_history(since, until))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

/// Forces an immediate billing poll (used by the manual Refresh button).
#[tauri::command]
pub async fn refresh_copilot_billing(
    state: State<'_, AppState>,
) -> Result<Option<CopilotCreditSnapshot>, String> {
    let state = state.inner().clone();
    crate::copilot_billing::refresh_billing_once(&state)
        .await
        .map_err(|err| err.user_message())
}

// ---------------------------------------------------------------------------
// Antigravity (local usage parsing + optional quota polling + Google sign-in)
// ---------------------------------------------------------------------------

/// Forces an immediate scan of the local Antigravity conversation stores and
/// rebuilds the core snapshot. Used by the Settings "Scan now" button.
#[tauri::command]
pub async fn refresh_antigravity_usage(
    state: State<'_, AppState>,
) -> Result<DashboardSummary, String> {
    let state = state.inner().clone();
    let settings = state.settings();
    if !settings.antigravity_enabled {
        return Err("Antigravity usage tracking is disabled.".to_string());
    }
    let roots =
        crate::antigravity::db_parser::resolve_antigravity_roots(&settings.antigravity_config_dir);
    let now = chrono::Utc::now().timestamp();
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || {
        crate::antigravity::parser::scan_antigravity_roots(&db, &roots, now)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    state.snapshots.mark_dirty();
    state
        .snapshots
        .rebuild()
        .await
        .map(|snapshot| (*snapshot).clone())
        .map_err(|err| err.to_string())
}

/// Forces an immediate quota poll using the configured source precedence.
/// Returns `Some(error)` when every source failed; the stored windows (if any)
/// remain untouched.
#[tauri::command]
pub async fn refresh_antigravity_limits(
    state: State<'_, AppState>,
) -> Result<Option<String>, String> {
    let state = state.inner().clone();
    Ok(crate::antigravity_limits::refresh_antigravity_limits(&state).await)
}

#[tauri::command]
pub async fn get_antigravity_usage(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    bucket: String,
) -> Result<AntigravityUsageRange, String> {
    if !matches!(bucket.as_str(), "hour" | "day") {
        return Err("Invalid bucket; expected 'hour' or 'day'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.antigravity_usage_range(since, until, &bucket))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_antigravity_details(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    tab: String,
) -> Result<AntigravityDetails, String> {
    if !matches!(tab.as_str(), "projects" | "sessions" | "models") {
        return Err("Invalid tab; expected 'projects', 'sessions', or 'models'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.antigravity_details(since, until, &tab))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_antigravity_status(
    state: State<'_, AppState>,
) -> Result<AntigravityStatus, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let settings = state.settings();
        crate::antigravity::build_antigravity_status(&state.db, &settings)
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn export_antigravity_details(
    app: AppHandle,
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    tab: String,
) -> Result<RequestExportResult, String> {
    if !matches!(tab.as_str(), "projects" | "sessions" | "models") {
        return Err("Invalid tab; expected 'projects', 'sessions', or 'models'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    let directory = resolve_export_dir(&app);

    tokio::task::spawn_blocking(move || -> Result<RequestExportResult, AppError> {
        use std::io::Write;
        let directory = directory
            .ok_or_else(|| AppError::Config("Could not determine a download directory".into()))?;
        std::fs::create_dir_all(&directory)?;

        let date_tag = Local::now().format("%Y%m%d");
        let file_name = format!("antigravity-{tab}-{date_tag}.csv");
        let path = unique_export_path(&directory, &file_name);

        let file = std::fs::File::create(&path)?;
        let mut writer = std::io::BufWriter::new(file);
        writer.write_all(b"\xEF\xBB\xBF")?;
        let rows = state
            .db
            .antigravity_write_details_csv(since, until, &tab, &mut writer)?;
        writer.flush()?;

        Ok(RequestExportResult {
            path: path.to_string_lossy().into_owned(),
            file_name,
            rows,
            since: Some(since),
            until: Some(until),
        })
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())
}

/// Starts the optional Google PKCE loopback sign-in for Antigravity. The
/// credential is stored only under `ANTIGRAVITY_OAUTH_ACCOUNT` in the OS
/// keychain.
#[tauri::command]
pub async fn start_antigravity_google_login(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<GoogleLoginState, String> {
    let state = state.inner().clone();
    let slot = state.antigravity_google_login_session();
    crate::google_login::start_login(
        &state,
        &app,
        &slot,
        "Antigravity",
        secrets::ANTIGRAVITY_OAUTH_ACCOUNT,
        "ANTIGRAVITY_OAUTH_CLIENT_ID",
        "ANTIGRAVITY_OAUTH_CLIENT_SECRET",
        Some(crate::google_oauth::discover_antigravity_client()),
    )
    .await
}

#[tauri::command]
pub async fn get_antigravity_login_state(
    state: State<'_, AppState>,
) -> Result<GoogleLoginState, String> {
    let state = state.inner().clone();
    let slot = state.antigravity_google_login_session();
    Ok(crate::google_login::get_login_state(&slot))
}

#[tauri::command]
pub async fn cancel_antigravity_google_login(state: State<'_, AppState>) -> Result<(), String> {
    let state = state.inner().clone();
    let slot = state.antigravity_google_login_session();
    crate::google_login::cancel_login(&slot);
    Ok(())
}

/// Removes the TokenFlow-managed Antigravity Google credential from the OS
/// keychain and disables quota polling. Mirrors `sign_out_copilot`.
#[tauri::command]
pub async fn sign_out_antigravity(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let slot = state.antigravity_google_login_session();
    // Stop any in-flight sign-in so it cannot re-store a credential after the
    // sign-out.
    crate::google_login::cancel_login(&slot);
    // Best-effort delete: the entry may never have existed.
    let _ = crate::google_login::sign_out(secrets::ANTIGRAVITY_OAUTH_ACCOUNT);

    let view = tokio::task::spawn_blocking(move || {
        let mut updated = state.settings();
        if updated.antigravity_limits_enabled {
            updated.antigravity_limits_enabled = false;
            let _ = state.update_settings(updated);
        }
        snapshots.mark_dirty();
        settings_view(&state)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    Ok(view)
}

// ---------------------------------------------------------------------------
// Gemini (local usage parsing + optional quota polling + Google sign-in)
// ---------------------------------------------------------------------------

/// Forces an immediate scan of the local Gemini CLI session store and rebuilds
/// the core snapshot.
#[tauri::command]
pub async fn refresh_gemini_usage(state: State<'_, AppState>) -> Result<DashboardSummary, String> {
    let state = state.inner().clone();
    let settings = state.settings();
    if !settings.gemini_enabled {
        return Err("Gemini usage tracking is disabled.".to_string());
    }
    let root = crate::gemini::session_parser::resolve_gemini_root(&settings.gemini_config_dir)
        .ok_or_else(|| "Gemini home could not be resolved.".to_string())?;
    let now = chrono::Utc::now().timestamp();
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || crate::gemini::parser::scan_gemini_root(&db, &root, now))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())?;

    state.snapshots.mark_dirty();
    state
        .snapshots
        .rebuild()
        .await
        .map(|snapshot| (*snapshot).clone())
        .map_err(|err| err.to_string())
}

/// Forces an immediate quota poll (local creds first, then keychain OAuth).
/// Returns `Some(error)` when every source failed.
#[tauri::command]
pub async fn refresh_gemini_limits(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let state = state.inner().clone();
    Ok(crate::gemini_limits::refresh_gemini_limits(&state).await)
}

#[tauri::command]
pub async fn get_gemini_usage(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    bucket: String,
) -> Result<GeminiUsageRange, String> {
    if !matches!(bucket.as_str(), "hour" | "day") {
        return Err("Invalid bucket; expected 'hour' or 'day'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.gemini_usage_range(since, until, &bucket))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_gemini_details(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    tab: String,
) -> Result<GeminiDetails, String> {
    if !matches!(tab.as_str(), "projects" | "sessions" | "models") {
        return Err("Invalid tab; expected 'projects', 'sessions', or 'models'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.gemini_details(since, until, &tab))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_gemini_status(state: State<'_, AppState>) -> Result<GeminiStatus, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let settings = state.settings();
        crate::gemini::build_gemini_status(&state.db, &settings)
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn export_gemini_details(
    app: AppHandle,
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    tab: String,
) -> Result<RequestExportResult, String> {
    if !matches!(tab.as_str(), "projects" | "sessions" | "models") {
        return Err("Invalid tab; expected 'projects', 'sessions', or 'models'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    let directory = resolve_export_dir(&app);

    tokio::task::spawn_blocking(move || -> Result<RequestExportResult, AppError> {
        use std::io::Write;
        let directory = directory
            .ok_or_else(|| AppError::Config("Could not determine a download directory".into()))?;
        std::fs::create_dir_all(&directory)?;

        let date_tag = Local::now().format("%Y%m%d");
        let file_name = format!("gemini-{tab}-{date_tag}.csv");
        let path = unique_export_path(&directory, &file_name);

        let file = std::fs::File::create(&path)?;
        let mut writer = std::io::BufWriter::new(file);
        writer.write_all(b"\xEF\xBB\xBF")?;
        let rows = state
            .db
            .gemini_write_details_csv(since, until, &tab, &mut writer)?;
        writer.flush()?;

        Ok(RequestExportResult {
            path: path.to_string_lossy().into_owned(),
            file_name,
            rows,
            since: Some(since),
            until: Some(until),
        })
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())
}

/// Starts the optional Google PKCE loopback sign-in for Gemini. The credential
/// is stored only under `GEMINI_OAUTH_ACCOUNT` in the OS keychain.
#[tauri::command]
pub async fn start_gemini_google_login(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<GoogleLoginState, String> {
    let state = state.inner().clone();
    let slot = state.gemini_google_login_session();
    crate::google_login::start_login(
        &state,
        &app,
        &slot,
        "Gemini",
        secrets::GEMINI_OAUTH_ACCOUNT,
        "GEMINI_OAUTH_CLIENT_ID",
        "GEMINI_OAUTH_CLIENT_SECRET",
        Some(
            crate::gemini::session_parser::resolve_gemini_root(&state.settings().gemini_config_dir)
                .map(|root| crate::google_oauth::discover_gemini_client(&root))
                .unwrap_or_else(crate::google_oauth::official_gemini_client),
        ),
    )
    .await
}

#[tauri::command]
pub async fn get_gemini_login_state(
    state: State<'_, AppState>,
) -> Result<GoogleLoginState, String> {
    let state = state.inner().clone();
    let slot = state.gemini_google_login_session();
    Ok(crate::google_login::get_login_state(&slot))
}

#[tauri::command]
pub async fn cancel_gemini_google_login(state: State<'_, AppState>) -> Result<(), String> {
    let state = state.inner().clone();
    let slot = state.gemini_google_login_session();
    crate::google_login::cancel_login(&slot);
    Ok(())
}

/// Removes the TokenFlow-managed Gemini Google credential from the OS
/// keychain and disables quota polling. Mirrors `sign_out_copilot`.
#[tauri::command]
pub async fn sign_out_gemini(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let slot = state.gemini_google_login_session();
    crate::google_login::cancel_login(&slot);
    let _ = crate::google_login::sign_out(secrets::GEMINI_OAUTH_ACCOUNT);

    let view = tokio::task::spawn_blocking(move || {
        // Wipe stored Gemini quota rows and stop the shared-login borrow so
        // the removal is complete for this provider. Antigravity's keychain
        // entry and stores are never touched.
        let _ = state.db.gemini_clear_limits();
        let mut updated = state.settings();
        updated.gemini_shared_login_hidden = true;
        updated.gemini_limits_enabled = false;
        let _ = state.update_settings(updated);
        snapshots.mark_dirty();
        settings_view(&state)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    Ok(view)
}

// ---------------------------------------------------------------------------
// OpenCode (local transcript parsing + Go quota + Zen credit balance)
// ---------------------------------------------------------------------------

/// Forces an immediate scan of the shared OpenCode store and rebuilds the
/// core snapshot. Used by the Settings "Scan now" button.
#[tauri::command]
pub async fn refresh_opencode_usage(
    state: State<'_, AppState>,
) -> Result<DashboardSummary, String> {
    let state = state.inner().clone();
    let settings = state.settings();
    if !settings.opencode_enabled {
        return Err("OpenCode usage tracking is disabled.".to_string());
    }
    let path = crate::opencode::credentials::resolve_db_path(&settings)
        .ok_or_else(|| "The OpenCode store could not be resolved.".to_string())?;
    let now = chrono::Utc::now().timestamp();
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || {
        crate::opencode::parser::scan_opencode_store(&db, &path, now)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    state.snapshots.mark_dirty();
    state
        .snapshots
        .rebuild()
        .await
        .map(|snapshot| (*snapshot).clone())
        .map_err(|err| err.to_string())
}

/// Forces an immediate OpenCode Go quota poll. `Ok(None)` covers both a
/// successful poll and the valid "no Go plan" (Zen) state.
#[tauri::command]
pub async fn refresh_opencode_limits(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let state = state.inner().clone();
    match crate::opencode_limits::refresh_limits_once(&state).await {
        Ok(()) => Ok(None),
        Err(err) => Ok(Some(err.user_message())),
    }
}

/// Forces an immediate Zen billing poll; returns the latest credit snapshot.
#[tauri::command]
pub async fn refresh_opencode_billing(
    state: State<'_, AppState>,
) -> Result<Option<OpenCodeCreditSnapshot>, String> {
    let state = state.inner().clone();
    crate::opencode_billing::refresh_billing_once(&state)
        .await
        .map_err(|err| err.user_message())
}

#[tauri::command]
pub async fn get_opencode_usage(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    bucket: String,
) -> Result<OpenCodeUsageRange, String> {
    if !matches!(bucket.as_str(), "hour" | "day") {
        return Err("Invalid bucket; expected 'hour' or 'day'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.opencode_usage_range(since, until, &bucket))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_opencode_details(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    tab: String,
) -> Result<OpenCodeDetails, String> {
    if !matches!(tab.as_str(), "projects" | "sessions" | "models") {
        return Err("Invalid tab; expected 'projects', 'sessions', or 'models'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.opencode_details(since, until, &tab))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_opencode_status(state: State<'_, AppState>) -> Result<OpenCodeStatus, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let settings = state.settings();
        crate::opencode::build_opencode_status(&state.db, &settings)
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn export_opencode_details(
    app: AppHandle,
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    tab: String,
) -> Result<RequestExportResult, String> {
    if !matches!(tab.as_str(), "projects" | "sessions" | "models") {
        return Err("Invalid tab; expected 'projects', 'sessions', or 'models'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    let directory = resolve_export_dir(&app);

    tokio::task::spawn_blocking(move || -> Result<RequestExportResult, AppError> {
        use std::io::Write;
        let directory = directory
            .ok_or_else(|| AppError::Config("Could not determine a download directory".into()))?;
        std::fs::create_dir_all(&directory)?;

        let date_tag = Local::now().format("%Y%m%d");
        let file_name = format!("opencode-{tab}-{date_tag}.csv");
        let path = unique_export_path(&directory, &file_name);

        let file = std::fs::File::create(&path)?;
        let mut writer = std::io::BufWriter::new(file);
        writer.write_all(b"\xEF\xBB\xBF")?;
        let rows = state
            .db
            .opencode_write_details_csv(since, until, &tab, &mut writer)?;
        writer.flush()?;

        Ok(RequestExportResult {
            path: path.to_string_lossy().into_owned(),
            file_name,
            rows,
            since: Some(since),
            until: Some(until),
        })
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())
}

/// OpenCode Zen credit-balance samples for the shared `BalanceChart`, adapted
/// to the same `BalanceSnapshot` shape DeepSeek and Copilot use.
#[tauri::command]
pub async fn get_opencode_balance_history(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
) -> Result<Vec<BalanceSnapshot>, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.opencode_credit_balance_history(since, until))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

/// Stores (or clears, on `None`) the optional TokenFlow-managed OpenCode Go
/// API key in the OS keychain, with fail-closed read-back verification. The
/// primary credential is still the local `opencode.db`; this slot is an
/// override. The key is sufficient on its own for exact Go quota and Zen
/// billing values (the Console cookie is only an optional fallback). Saving
/// triggers best-effort first quota and billing polls.
#[tauri::command]
pub async fn save_opencode_api_key(
    state: State<'_, AppState>,
    api_key: Option<String>,
) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let incoming = api_key.map(|value| value.trim().to_string());
    let should_refresh = incoming.is_some();
    let poll_state = state.clone();
    let view = tokio::task::spawn_blocking(move || {
        let store = KeyringStore::new();
        match incoming {
            Some(key) => {
                secrets::store_opencode_credential(
                    &store,
                    secrets::OPENCODE_API_KEY_ACCOUNT,
                    &key,
                    secrets::OPENCODE_API_KEY_ENV,
                )?;
            }
            None => {
                let _ = secrets::delete_opencode_credential(
                    &store,
                    secrets::OPENCODE_API_KEY_ACCOUNT,
                    secrets::OPENCODE_API_KEY_ENV,
                );
            }
        }

        let resolution = secrets::resolve_opencode_secret(
            &store,
            secrets::OPENCODE_API_KEY_ACCOUNT,
            secrets::OPENCODE_API_KEY_ENV,
        );
        state.replace_opencode_api_key_secret(resolution);
        snapshots.mark_dirty();
        settings_view(&state)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    if should_refresh {
        let _ = crate::opencode_limits::refresh_limits_once(&poll_state).await;
        let _ = crate::opencode_billing::refresh_billing_once(&poll_state).await;
    }

    Ok(view)
}

/// Stores (or clears, on `None`) the optional TokenFlow-managed OpenCode
/// Console session cookie in the OS keychain. Fallback for OpenCode 1.x or
/// OAuth failures. Saving triggers a best-effort first billing poll.
#[tauri::command]
pub async fn save_opencode_cookie(
    state: State<'_, AppState>,
    cookie: Option<String>,
) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let incoming = cookie.map(|value| value.trim().to_string());
    let should_refresh = incoming.is_some();
    let poll_state = state.clone();
    let view = tokio::task::spawn_blocking(move || {
        let store = KeyringStore::new();
        match incoming {
            Some(value) => {
                secrets::store_opencode_credential(
                    &store,
                    secrets::OPENCODE_CONSOLE_COOKIE_ACCOUNT,
                    &value,
                    secrets::OPENCODE_CONSOLE_COOKIE_ENV,
                )?;
            }
            None => {
                let _ = secrets::delete_opencode_credential(
                    &store,
                    secrets::OPENCODE_CONSOLE_COOKIE_ACCOUNT,
                    secrets::OPENCODE_CONSOLE_COOKIE_ENV,
                );
            }
        }

        let resolution = secrets::resolve_opencode_secret(
            &store,
            secrets::OPENCODE_CONSOLE_COOKIE_ACCOUNT,
            secrets::OPENCODE_CONSOLE_COOKIE_ENV,
        );
        state.replace_opencode_console_cookie_secret(resolution);
        snapshots.mark_dirty();
        settings_view(&state)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    if should_refresh {
        let _ = crate::opencode_billing::refresh_billing_once(&poll_state).await;
    }

    Ok(view)
}

// ---------------------------------------------------------------------------
// Mistral (local Vibe session parsing + Standard/Admin/Cookie billing lanes)
// ---------------------------------------------------------------------------

/// Auto-enables Mistral billing/limits polling the first time the user saves
/// a credential (Standard key, Admin key, or Cookie), mirroring the
/// Device-Flow auto-enable for Copilot limits. Persists through the shared
/// settings-save mechanism (`AppState::update_settings`).
fn enable_mistral_limits(state: &AppState) -> Result<(), AppError> {
    let mut settings = state.settings();
    if settings.mistral_limits_enabled {
        return Ok(());
    }
    settings.mistral_limits_enabled = true;
    state.update_settings(settings)
}

/// Stores (or clears, on `None`) the optional TokenFlow-managed Mistral
/// Standard API key in the OS keychain, with fail-closed read-back
/// verification. Credentials discovered read-only from Mistral Vibe stay
/// read-only; this slot is a TokenFlow-managed override. Saving auto-enables
/// billing polling and triggers a best-effort first cycle.
#[tauri::command]
pub async fn save_mistral_api_key(
    state: State<'_, AppState>,
    api_key: Option<String>,
) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let key = api_key
        .map(|mut value| {
            let trimmed = value.trim().to_string();
            value.zeroize();
            zeroize::Zeroizing::new(trimmed)
        })
        .filter(|value| !value.is_empty());
    let should_refresh = key.is_some();

    let view = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let store = KeyringStore::new();
            match key.as_ref() {
                Some(key) => secrets::store_mistral_credential(
                    &store,
                    secrets::MISTRAL_API_KEY_ACCOUNT,
                    key.as_str(),
                    secrets::MISTRAL_API_KEY_ENV,
                )?,
                None => secrets::delete_mistral_credential(
                    &store,
                    secrets::MISTRAL_API_KEY_ACCOUNT,
                    secrets::MISTRAL_API_KEY_ENV,
                )?,
            }

            let resolution = secrets::resolve_mistral_secret(
                &store,
                secrets::MISTRAL_API_KEY_ACCOUNT,
                secrets::MISTRAL_API_KEY_ENV,
            );
            state.replace_mistral_api_key_secret(resolution);
            enable_mistral_limits(&state)?;
            snapshots.mark_dirty();
            settings_view(&state)
        }
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    if should_refresh {
        let _ = crate::mistral_billing::run_refresh_cycle(&state).await;
        state.snapshots.mark_dirty();
    }

    Ok(view)
}

/// Removes the TokenFlow-managed Mistral Standard API key from the OS
/// keychain. Vibe-discovered credentials are never touched.
#[tauri::command]
pub async fn clear_mistral_api_key(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let view = tokio::task::spawn_blocking(move || {
        let store = KeyringStore::new();
        secrets::delete_mistral_credential(
            &store,
            secrets::MISTRAL_API_KEY_ACCOUNT,
            secrets::MISTRAL_API_KEY_ENV,
        )?;

        let resolution = secrets::resolve_mistral_secret(
            &store,
            secrets::MISTRAL_API_KEY_ACCOUNT,
            secrets::MISTRAL_API_KEY_ENV,
        );
        state.replace_mistral_api_key_secret(resolution);
        snapshots.mark_dirty();
        settings_view(&state)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    Ok(view)
}

/// Stores (or clears, on `None`) the optional TokenFlow-managed Mistral
/// Enterprise Admin API key. Same override semantics as the Standard key;
/// saving auto-enables billing polling and triggers a best-effort first
/// cycle.
#[tauri::command]
pub async fn save_mistral_admin_api_key(
    state: State<'_, AppState>,
    api_key: Option<String>,
) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let key = api_key
        .map(|mut value| {
            let trimmed = value.trim().to_string();
            value.zeroize();
            zeroize::Zeroizing::new(trimmed)
        })
        .filter(|value| !value.is_empty());
    let should_refresh = key.is_some();

    let view = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let store = KeyringStore::new();
            match key.as_ref() {
                Some(key) => secrets::store_mistral_credential(
                    &store,
                    secrets::MISTRAL_ADMIN_API_KEY_ACCOUNT,
                    key.as_str(),
                    secrets::MISTRAL_ADMIN_API_KEY_ENV,
                )?,
                None => secrets::delete_mistral_credential(
                    &store,
                    secrets::MISTRAL_ADMIN_API_KEY_ACCOUNT,
                    secrets::MISTRAL_ADMIN_API_KEY_ENV,
                )?,
            }

            let resolution = secrets::resolve_mistral_secret(
                &store,
                secrets::MISTRAL_ADMIN_API_KEY_ACCOUNT,
                secrets::MISTRAL_ADMIN_API_KEY_ENV,
            );
            state.replace_mistral_admin_api_key_secret(resolution);
            enable_mistral_limits(&state)?;
            snapshots.mark_dirty();
            settings_view(&state)
        }
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    if should_refresh {
        let _ = crate::mistral_billing::run_refresh_cycle(&state).await;
        state.snapshots.mark_dirty();
    }

    Ok(view)
}

/// Removes the TokenFlow-managed Mistral Enterprise Admin API key from the
/// OS keychain.
#[tauri::command]
pub async fn clear_mistral_admin_api_key(
    state: State<'_, AppState>,
) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let view = tokio::task::spawn_blocking(move || {
        let store = KeyringStore::new();
        secrets::delete_mistral_credential(
            &store,
            secrets::MISTRAL_ADMIN_API_KEY_ACCOUNT,
            secrets::MISTRAL_ADMIN_API_KEY_ENV,
        )?;

        let resolution = secrets::resolve_mistral_secret(
            &store,
            secrets::MISTRAL_ADMIN_API_KEY_ACCOUNT,
            secrets::MISTRAL_ADMIN_API_KEY_ENV,
        );
        state.replace_mistral_admin_api_key_secret(resolution);
        snapshots.mark_dirty();
        settings_view(&state)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    Ok(view)
}

/// Stores (or clears, on `None`) the optional TokenFlow-managed Mistral
/// Admin web session cookie. A present value is validated with
/// `secrets::validate_mistral_cookie` before storing; an invalid cookie is
/// rejected and nothing is written. Saving auto-enables billing polling and
/// triggers a best-effort first cycle.
#[tauri::command]
pub async fn save_mistral_cookie(
    state: State<'_, AppState>,
    cookie: Option<String>,
) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let key = cookie
        .map(|mut value| {
            let trimmed = value.trim().to_string();
            value.zeroize();
            zeroize::Zeroizing::new(trimmed)
        })
        .filter(|value| !value.is_empty());
    if let Some(value) = key.as_ref() {
        if secrets::validate_mistral_cookie(value).is_none() {
            return Err(
                "The Mistral cookie is invalid: expected `ory_session_*` cookie pairs \
                 (a `csrftoken` pair is optional), with no control characters."
                    .to_string(),
            );
        }
    }
    let should_refresh = key.is_some();

    let view = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let store = KeyringStore::new();
            match key.as_ref() {
                Some(key) => secrets::store_mistral_credential(
                    &store,
                    secrets::MISTRAL_CONSOLE_COOKIE_ACCOUNT,
                    key.as_str(),
                    secrets::MISTRAL_COOKIE_ENV,
                )?,
                None => secrets::delete_mistral_credential(
                    &store,
                    secrets::MISTRAL_CONSOLE_COOKIE_ACCOUNT,
                    secrets::MISTRAL_COOKIE_ENV,
                )?,
            }

            let resolution = secrets::resolve_mistral_cookie_secret(&store);
            state.replace_mistral_console_cookie_secret(resolution);
            enable_mistral_limits(&state)?;
            snapshots.mark_dirty();
            settings_view(&state)
        }
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    if should_refresh {
        let _ = crate::mistral_billing::run_refresh_cycle(&state).await;
        state.snapshots.mark_dirty();
    }

    Ok(view)
}

/// Removes the TokenFlow-managed Mistral Admin web session cookie from the
/// OS keychain.
#[tauri::command]
pub async fn clear_mistral_cookie(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let state = state.inner().clone();
    let snapshots = state.snapshots.clone();
    let view = tokio::task::spawn_blocking(move || {
        let store = KeyringStore::new();
        secrets::delete_mistral_credential(
            &store,
            secrets::MISTRAL_CONSOLE_COOKIE_ACCOUNT,
            secrets::MISTRAL_COOKIE_ENV,
        )?;

        let resolution = secrets::resolve_mistral_cookie_secret(&store);
        state.replace_mistral_console_cookie_secret(resolution);
        snapshots.mark_dirty();
        settings_view(&state)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())?;

    Ok(view)
}

/// Redacted presence + source for each of the three Mistral credential slots
/// (Standard, Admin, Cookie), including the read-only Vibe discovery states
/// (`vibe_env`, `vibe_keyring`, `vibe_oidc`, `vibe_oidc_expired`). Never
/// returns a secret value.
#[tauri::command]
pub async fn get_mistral_key_status(
    state: State<'_, AppState>,
) -> Result<MistralKeyStatus, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let settings = state.settings();
        let store = KeyringStore::new();
        crate::mistral::credentials::key_status(&store, settings.mistral_limits_enabled)
    })
    .await
    .map_err(|err| err.to_string())
}

/// Unthrottled manual Mistral billing/limits refresh. Routes through the
/// refresh coordinator so it cannot interleave with `refresh_core`, but
/// skips the 2 s dedup window. `Ok(None)` covers success and the valid
/// "billing disabled or no credential" no-op; `Ok(Some(message))` is a
/// non-fatal all-lanes failure (already recorded in the sync tables).
#[tauri::command]
pub async fn refresh_mistral(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let state = state.inner().clone();
    let _guard = state.refresh.lock.lock().await;
    let result = crate::mistral_billing::run_refresh_cycle(&state).await;
    state.refresh.mistral_last_refresh_at.store(
        chrono::Utc::now().timestamp(),
        std::sync::atomic::Ordering::SeqCst,
    );
    // Every cycle (success or failure) marks the snapshot dirty so the new
    // balance or error state surfaces in the next `core-snapshot`.
    state.snapshots.mark_dirty();
    match result {
        Ok(_) => Ok(None),
        Err(message) => Ok(Some(message)),
    }
}

/// Mistral balance samples for the shared `BalanceChart`, adapted to the
/// same `BalanceSnapshot` shape DeepSeek, Copilot, OpenCode, and OpenRouter
/// use.
#[tauri::command]
pub async fn get_mistral_balance_history(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
) -> Result<Vec<BalanceSnapshot>, String> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.mistral_balance_history(since, until))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

/// Hourly/daily token-usage buckets for the Mistral usage card chart, in the
/// same shape as `get_opencode_usage`.
#[tauri::command]
pub async fn get_mistral_usage(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    bucket: String,
) -> Result<MistralUsageRange, String> {
    if !matches!(bucket.as_str(), "hour" | "day") {
        return Err("Invalid bucket; expected 'hour' or 'day'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || state.db.mistral_usage_range(since, until, &bucket))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

/// Lazy, read-only Mistral details payload: recent sessions in the selected
/// range, per-project breakdown, per-model usage, and the live Vibe/API quota
/// windows (mapped exactly like the snapshot's `mistral.limits`). Deliberately
/// not part of the core snapshot; fetched only when the details dialog is shown.
#[tauri::command]
pub async fn get_mistral_details(
    state: State<'_, AppState>,
    since: i64,
    until: i64,
) -> Result<MistralDetails, String> {
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || -> Result<MistralDetails, AppError> {
        let now = chrono::Utc::now().timestamp();
        let sessions = state
            .db
            .mistral_sessions_for_range(since, until)?
            .into_iter()
            .take(50)
            .collect::<Vec<_>>();
        let projects = state.db.mistral_projects(since, until)?;
        let models = state.db.mistral_model_usage(since, until)?;
        let limits = state
            .db
            .mistral_latest_limits()
            .ok()
            .map(|stored| {
                stored
                    .windows
                    .iter()
                    .map(|w| MistralNamedWindow {
                        id: w.window_id.clone(),
                        kind: w.window_kind.clone(),
                        label: w.label.clone(),
                        window: crate::pacing::compute_window(
                            w.used_percent,
                            w.resets_at.unwrap_or(now),
                            w.window_secs,
                            now,
                            // Pacing is only meaningful for >= 1-day windows.
                            w.window_kind != "five_hour",
                        ),
                        show_meter: w.show_meter,
                    })
                    .collect()
            })
            .unwrap_or_default();

        Ok(MistralDetails {
            sessions,
            projects,
            models,
            limits,
            since,
            until,
        })
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn export_mistral_details(
    app: AppHandle,
    state: State<'_, AppState>,
    since: i64,
    until: i64,
    tab: String,
) -> Result<RequestExportResult, String> {
    if !matches!(tab.as_str(), "projects" | "sessions" | "models") {
        return Err("Invalid tab; expected 'projects', 'sessions', or 'models'.".to_string());
    }
    if since >= until {
        return Err("Invalid range; 'since' must be before 'until'.".to_string());
    }
    if until - since > 400 * 86_400 {
        return Err("Range too large; maximum span is 400 days.".to_string());
    }

    let state = state.inner().clone();
    let directory = resolve_export_dir(&app);

    tokio::task::spawn_blocking(move || -> Result<RequestExportResult, AppError> {
        use std::io::Write;
        let directory = directory
            .ok_or_else(|| AppError::Config("Could not determine a download directory".into()))?;
        std::fs::create_dir_all(&directory)?;

        let date_tag = Local::now().format("%Y%m%d");
        let file_name = format!("mistral-{tab}-{date_tag}.csv");
        let path = unique_export_path(&directory, &file_name);

        let file = std::fs::File::create(&path)?;
        let mut writer = std::io::BufWriter::new(file);
        writer.write_all(b"\xEF\xBB\xBF")?;
        let rows = state
            .db
            .mistral_write_details_csv(since, until, &tab, &mut writer)?;
        writer.flush()?;

        Ok(RequestExportResult {
            path: path.to_string_lossy().into_owned(),
            file_name,
            rows,
            since: Some(since),
            until: Some(until),
        })
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn resize_widget(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    height: f64,
    ready: Option<bool>,
) -> Result<f64, String> {
    if window.label() != "widget" {
        return Ok(height);
    }

    let state = state.inner().clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let should_reveal = ready.unwrap_or(false);

    app.run_on_main_thread(move || {
        let monitor = if window.is_visible().unwrap_or(false) {
            window.current_monitor().ok().flatten()
        } else {
            None
        }
        .or_else(|| match state.tray_anchor() {
            Some(TrayAnchor::Physical(x, y)) => window.monitor_from_point(x, y).ok().flatten(),
            None => window.current_monitor().ok().flatten(),
        });

        let scale = monitor.as_ref().map(|m| m.scale_factor()).unwrap_or(1.0);
        let max_logical = monitor
            .as_ref()
            .map(|m| (m.size().height as f64 / scale) - 24.0)
            .unwrap_or(720.0)
            .max(WIDGET_MIN_LOGICAL_HEIGHT);

        let clamped_logical = height.clamp(WIDGET_MIN_LOGICAL_HEIGHT, max_logical);
        let physical_width = (WIDGET_LOGICAL_WIDTH * scale).round() as u32;
        let physical_height = (clamped_logical * scale).round() as u32;

        state
            .widget_applied_height
            .store(physical_height, std::sync::atomic::Ordering::SeqCst);

        let size = PhysicalSize::new(physical_width, physical_height);
        #[cfg(target_os = "linux")]
        if window.set_size(size).is_err() {
            let _ = window.set_resizable(true);
            let _ = window.set_size(size);
            let _ = window.set_resizable(false);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = window.set_size(size);
        }

        if should_reveal && state.widget_window.take_pending_show() {
            let _ = reveal_widget(&window, &state);
        } else {
            position_widget(&window, &state);
        }
        let _ = tx.send(clamped_logical);
    })
    .map_err(|err| err.to_string())?;

    rx.await.map_err(|err| err.to_string())
}

/// Anchors the panel to the last tray activation. Falls back to the top-right
/// corner of the current monitor when no tray anchor is available (for example
/// when the widget is shown on launch).
fn position_widget(window: &tauri::WebviewWindow, state: &AppState) {
    let anchor = state.tray_anchor();
    let monitor = match anchor {
        Some(TrayAnchor::Physical(x, y)) => window.monitor_from_point(x, y).ok().flatten(),
        None => window.current_monitor().ok().flatten(),
    };
    let Some(monitor) = monitor else {
        return;
    };

    let scale = monitor.scale_factor();
    let applied_h = state
        .widget_applied_height
        .load(std::sync::atomic::Ordering::SeqCst);
    let size = window
        .outer_size()
        .ok()
        .filter(|size| size.width > 0 && size.height > 0)
        .unwrap_or_else(|| {
            let h = if applied_h > 0 {
                applied_h
            } else {
                (WIDGET_LOGICAL_HEIGHT * scale).round() as u32
            };
            PhysicalSize::new((WIDGET_LOGICAL_WIDTH * scale).round() as u32, h)
        });
    let gap = (10.0 * scale).round() as i32;
    let monitor_position = monitor.position();
    let monitor_size = monitor.size();

    let min_x = monitor_position.x + gap;
    let max_x =
        (monitor_position.x + monitor_size.width as i32 - size.width as i32 - gap).max(min_x);
    let min_y = monitor_position.y + gap;
    let max_y =
        (monitor_position.y + monitor_size.height as i32 - size.height as i32 - gap).max(min_y);

    let (x, y) = match anchor {
        Some(TrayAnchor::Physical(anchor_x, anchor_y)) => {
            let anchor_x = anchor_x.round() as i32;
            let anchor_y = anchor_y.round() as i32;
            let x = (anchor_x - size.width as i32 / 2).clamp(min_x, max_x);

            let panel_zone = (80.0 * scale).round() as i32;
            let top_panel = anchor_y < monitor_position.y + panel_zone;
            let bottom_panel =
                anchor_y > monitor_position.y + monitor_size.height as i32 - panel_zone;

            let y = if top_panel {
                // Clear the top panel instead of hiding behind it. The minimum
                // covers GNOME's default 32 px bar plus a small gap.
                let panel_top = monitor_position.y + (40.0 * scale).round() as i32;
                (anchor_y + (24.0 * scale).round() as i32).max(panel_top)
            } else if bottom_panel {
                anchor_y - size.height as i32 - gap
            } else {
                anchor_y + gap
            };
            (x, y.clamp(min_y, max_y))
        }
        None => (max_x, min_y),
    };

    tracing::debug!(x, y, anchor = ?state.tray_anchor(), "positioned widget window");
    let _ = window.set_position(PhysicalPosition::new(x, y));
}

fn secret_error(err: secrets::SecretError) -> AppError {
    AppError::Secret(secrets::user_message(&err))
}

fn settings_view(state: &AppState) -> Result<SettingsView, AppError> {
    let mut settings = state.settings();
    let (launch_at_login, launch_at_login_error) =
        crate::autostart::status(&state.app_handle(), settings.launch_at_login);
    settings.launch_at_login = launch_at_login;

    let key_source = state.deepseek_key_source();
    let proxy = state.proxy_status();
    let restart_required = settings.engine_configs().iter().any(|cfg| {
        let slug = cfg.engine.as_str();
        let Some(st) = proxy.engines.iter().find(|e| e.engine == slug) else {
            return true;
        };
        if cfg.enabled {
            !st.enabled
                || st.bind_address != cfg.bind_addr().to_string()
                || st.upstream_url != cfg.upstream_url
        } else {
            st.enabled || st.running
        }
    });
    let proxy_error = proxy.error.clone();

    let resolved_dir = crate::claude::parser::resolve_claude_root(&settings.claude_config_dir);
    let claude_detected = resolved_dir
        .as_deref()
        .is_some_and(crate::claude::parser::is_claude_detected);

    let resolved_codex_dir = crate::codex::parser::resolve_codex_root(&settings.codex_config_dir);
    let codex_detected = resolved_codex_dir
        .as_deref()
        .is_some_and(crate::codex::parser::is_codex_detected);

    let resolved_opencode_dir = crate::opencode::credentials::resolve_data_dir(&settings);
    let opencode_detected = crate::opencode::is_opencode_detected(&settings);

    Ok(SettingsView {
        settings,
        has_deepseek_api_key: state.has_deepseek_key(),
        deepseek_key_source: key_source.map(|source| source.as_str().to_string()),
        deepseek_key_error: state.deepseek_key_error(),
        restart_required,
        proxy_error,
        proxy,
        launch_at_login_supported: true,
        launch_at_login_error,
        claude_detected,
        claude_config_dir_resolved: resolved_dir.map(|p| p.to_string_lossy().to_string()),
        codex_detected,
        codex_config_dir_resolved: resolved_codex_dir.map(|p| p.to_string_lossy().to_string()),
        has_copilot_oauth_token: state.has_copilot_oauth_token(),
        has_copilot_billing_pat: state.has_copilot_billing_pat(),
        copilot_key_error: state
            .copilot_oauth_key_error()
            .or_else(|| state.copilot_pat_key_error()),
        opencode_detected,
        opencode_config_dir_resolved: resolved_opencode_dir
            .map(|p| p.to_string_lossy().to_string()),
        has_opencode_api_key: state.opencode_api_key_secret().is_some(),
        has_opencode_console_cookie: state.opencode_console_cookie_secret().is_some(),
        has_openrouter_api_key: state.has_openrouter_key(),
        openrouter_key_source: state
            .openrouter_key_source()
            .map(|source| source.as_str().to_string()),
        openrouter_key_error: state.openrouter_key_error(),
    })
}

fn build_deepseek_status(state: &AppState) -> Result<DeepSeekStatus, AppError> {
    let key_source = state.deepseek_key_source();
    let sync = state.db.deepseek_sync_status()?;
    let balances = state.db.latest_balances()?;

    Ok(DeepSeekStatus {
        has_api_key: state.has_deepseek_key(),
        key_source: key_source.map(|source| source.as_str().to_string()),
        last_success_at: sync.last_success_at,
        last_error: sync.last_error,
        last_error_at: sync.last_error_at,
        balances,
        poll_interval_secs: state.settings().deepseek_poll_interval_secs,
    })
}

fn build_openrouter_status(state: &AppState) -> Result<OpenRouterStatus, AppError> {
    let key_source = state.openrouter_key_source();
    let sync = state.db.openrouter_sync_status()?;
    let latest = state.db.latest_openrouter_balance()?;

    Ok(OpenRouterStatus {
        has_api_key: state.has_openrouter_key(),
        key_source: key_source.map(|source| source.as_str().to_string()),
        last_success_at: sync.last_success_at,
        last_error: sync.last_error,
        last_error_at: sync.last_error_at,
        latest,
        poll_interval_secs: state.settings().openrouter_poll_interval_secs,
    })
}
