mod antigravity;
mod antigravity_limits;
mod antigravity_pricing;
mod autostart;
mod claude;
mod claude_limits;
mod claude_pricing;
mod codex;
mod codex_limits;
mod codex_pricing;
mod commands;
mod copilot;
mod copilot_auth;
mod copilot_billing;
mod copilot_limits;
mod copilot_pricing;
mod db;
mod deepseek;
mod error;
mod gemini;
mod gemini_limits;
mod gemini_pricing;
mod google_login;
mod google_oauth;
#[cfg(feature = "heap-stats")]
mod heap_stats;
mod logging;
mod logs;
mod memory;
#[cfg(test)]
mod memory_stress;
mod mistral;
mod mistral_billing;
mod mistral_limits;
mod mistral_pricing;
mod models;
mod opencode;
mod opencode_billing;
mod opencode_limits;
mod opencode_pricing;
mod openrouter;
mod pacing;
mod platform;
mod proxy;
mod recycle;
mod secrets;
mod settings;
mod snapshot;
mod startup;
mod state;
mod tray;
mod windows;

use tauri::{Manager, RunEvent};

/// Optional allocation accounting for long-running memory captures. The
/// feature is off by default; the allocator is a plain `System` delegate with
/// counters, so it changes nothing else about the process.
#[cfg(feature = "heap-stats")]
#[global_allocator]
static GLOBAL_ALLOCATOR: heap_stats::CountingAllocator = heap_stats::CountingAllocator;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    configure_linux_backend();

    logging::init();

    // A recycled image inherits the old WebKitNetworkProcess as a child; reap
    // it before Tauri/GTK starts WebKit's own child processes.
    if startup::is_recycled_launch() {
        recycle::reap_inherited_children();
    }

    tauri::Builder::default()
        // The single-instance plugin must be registered before every other
        // plugin so a second launch exits before any worker or tray starts.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if startup::has_autostart_arg(&argv) || startup::has_recycled_arg(&argv) {
                return;
            }

            focus_dashboard(app);
        }))
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .app_name("TokenFlow")
                .arg(startup::AUTOSTART_ARG)
                .build(),
        )
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            let handle = app.handle().clone();
            let state = state::AppState::initialize(&handle)?;
            let _ = app.manage(state.clone());

            tray::create(&handle)?;
            // The core owns all snapshot building and refresh coordination.
            // The scheduler seeds an initial rebuild and coalesces dirty
            // signals; the bridge forwards `core-snapshot` to open windows.
            snapshot::spawn_scheduler(state.snapshots.clone());
            snapshot::spawn_bridge(
                handle.clone(),
                state.snapshots.subscribe(),
                state.visible_windows.clone(),
            );

            // Keep the UI-process caches bounded while no window is visible.
            memory::spawn_idle_cache_trim(handle.clone(), state.visible_windows.clone());
            #[cfg(feature = "heap-stats")]
            heap_stats::spawn_reporter();

            let settings = state.settings();
            if startup::is_autostart_launch() || startup::is_recycled_launch() {
                // An autostart or recycled launch creates no windows at all. The
                // core, tray, and proxy run headless; the user opens the
                // dashboard or widget explicitly from the tray.
                tracing::debug!(
                    recycled = startup::is_recycled_launch(),
                    "starting headless; no windows created"
                );
            } else {
                // Manual launch: create and show the dashboard unless the user
                // prefers to start minimized.
                let startup_handle = handle.clone();
                let show_main = !settings.start_minimized;
                let show_widget = settings.show_widget_on_start;
                tauri::async_runtime::spawn(async move {
                    if show_main {
                        if let Err(err) = commands::show_main_window(startup_handle.clone()).await {
                            tracing::warn!(%err, "could not open dashboard on startup");
                        }
                    }

                    if show_widget {
                        if let Err(err) =
                            commands::toggle_widget_window(&startup_handle, Some(true)).await
                        {
                            tracing::warn!(%err, "could not open widget on startup");
                        }
                    }
                });
            }

            proxy::spawn(state.clone());
            deepseek::spawn_worker(state.clone());
            claude::spawn_parser_worker(state.clone());
            claude_limits::spawn_worker(state.clone());
            codex::spawn_parser_worker(state.clone());
            codex_limits::spawn_worker(state.clone());
            copilot::spawn_parser_worker(state.clone());
            copilot_limits::spawn_worker(state.clone());
            copilot_billing::spawn_worker(state.clone());
            antigravity::spawn_parser_worker(state.clone());
            antigravity_limits::spawn_worker(state.clone());
            gemini::spawn_parser_worker(state.clone());
            gemini_limits::spawn_worker(state.clone());
            opencode::spawn_parser_worker(state.clone());
            opencode_limits::spawn_worker(state.clone());
            opencode_billing::spawn_worker(state.clone());
            openrouter::spawn_worker(state.clone());
            mistral::spawn_parser_worker(state.clone());
            mistral_billing::spawn_worker(state.clone());
            recycle::spawn(handle.clone(), state.clone());

            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                if window.label() == "main" {
                    let state = window.state::<state::AppState>();
                    if !state.settings().close_to_tray {
                        // Explicit quit: `exit(0)` produces an `ExitRequested`
                        // with `code: Some(0)`, which the run handler lets
                        // through.
                        window.app_handle().exit(0);
                        return;
                    }

                    api.prevent_close();
                    state.main_window.set_visible(false);

                    #[cfg(target_os = "linux")]
                    {
                        // Keep the core and the window (hidden) alive, but kill
                        // the dashboard renderer so its ~100 MB web process is
                        // released. The next open reloads the page. Rebuilding
                        // the window/webview per open/close leaks UI-side memory
                        // in wry/Tauri, so Linux never destroys them.
                        let _ = window.hide();
                        if let Some(webview) = window.app_handle().get_webview_window("main") {
                            crate::windows::terminate_web_process(&webview);
                        }
                        state.main_window.set_suspended(true);
                    }

                    #[cfg(not(target_os = "linux"))]
                    {
                        let _ = window.hide();
                        crate::windows::destroy_main_window_on_close(window.app_handle().clone());
                    }
                } else if window.label() == "widget" {
                    api.prevent_close();
                    let app = window.app_handle().clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(err) = commands::toggle_widget_window(&app, Some(false)).await {
                            tracing::warn!(%err, "could not hide widget on close request");
                        }
                    });
                }
            }
            tauri::WindowEvent::Destroyed => {
                // Debug-level so the window lifecycle can be verified with
                // `RUST_LOG=tokenflow=debug` without normal-run noise.
                tracing::debug!(label = window.label(), "window destroyed");
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_core_snapshot,
            commands::refresh_core,
            commands::get_dashboard,
            commands::get_settings,
            commands::save_settings,
            commands::save_deepseek_api_key,
            commands::retry_deepseek_keychain,
            commands::get_deepseek_status,
            commands::get_balance_history,
            commands::refresh_deepseek_balance,
            commands::clear_usage_data,
            commands::get_day_usage_detail,
            commands::get_model_catalog,
            commands::get_model_usage_range,
            commands::get_model_performance,
            commands::get_speed_summary,
            commands::delete_model_data,
            commands::merge_models,
            commands::get_request_filter_options,
            commands::count_requests,
            commands::export_requests,
            commands::export_logs,
            commands::get_claude_usage,
            commands::get_claude_details,
            commands::get_claude_status,
            commands::export_claude_details,
            commands::get_codex_usage,
            commands::get_codex_details,
            commands::get_codex_status,
            commands::export_codex_details,
            commands::get_copilot_usage,
            commands::get_copilot_details,
            commands::get_copilot_status,
            commands::export_copilot_details,
            commands::start_copilot_device_login,
            commands::get_copilot_device_login_status,
            commands::cancel_copilot_device_login,
            commands::sign_out_copilot,
            commands::retry_copilot_keychain,
            commands::save_copilot_billing_pat,
            commands::get_copilot_billing_status,
            commands::get_copilot_balance_history,
            commands::refresh_copilot_billing,
            commands::refresh_antigravity_usage,
            commands::refresh_antigravity_limits,
            commands::get_antigravity_usage,
            commands::get_antigravity_details,
            commands::get_antigravity_status,
            commands::export_antigravity_details,
            commands::start_antigravity_google_login,
            commands::get_antigravity_login_state,
            commands::cancel_antigravity_google_login,
            commands::sign_out_antigravity,
            commands::refresh_gemini_usage,
            commands::refresh_gemini_limits,
            commands::get_gemini_usage,
            commands::get_gemini_details,
            commands::get_gemini_status,
            commands::export_gemini_details,
            commands::start_gemini_google_login,
            commands::get_gemini_login_state,
            commands::cancel_gemini_google_login,
            commands::sign_out_gemini,
            commands::refresh_opencode_usage,
            commands::refresh_opencode_limits,
            commands::refresh_opencode_billing,
            commands::get_opencode_usage,
            commands::get_opencode_details,
            commands::get_opencode_status,
            commands::export_opencode_details,
            commands::get_opencode_balance_history,
            commands::save_opencode_api_key,
            commands::save_opencode_cookie,
            commands::save_openrouter_api_key,
            commands::retry_openrouter_keychain,
            commands::get_openrouter_status,
            commands::refresh_openrouter_balance,
            commands::get_openrouter_balance_history,
            commands::save_mistral_api_key,
            commands::clear_mistral_api_key,
            commands::save_mistral_admin_api_key,
            commands::clear_mistral_admin_api_key,
            commands::save_mistral_cookie,
            commands::clear_mistral_cookie,
            commands::get_mistral_key_status,
            commands::refresh_mistral,
            commands::get_mistral_balance_history,
            commands::get_mistral_usage,
            commands::get_mistral_details,
            commands::export_mistral_details,
            commands::resize_widget,
            commands::get_proxy_status,
            commands::show_main_window,
            commands::toggle_widget,
            commands::widget_ready,
            commands::quit_app,
        ])
        .build(tauri::generate_context!())
        .expect("error while building TokenFlow")
        .run(|app_handle, event| {
            // The last window was destroyed. Keep the core and tray alive; only
            // an explicit quit (code `Some`) may exit the process.
            if let RunEvent::ExitRequested {
                code: None, api, ..
            } = event
            {
                api.prevent_exit();
                return;
            }

            #[cfg(target_os = "macos")]
            if let RunEvent::Reopen { .. } = event {
                // Dock reactivation recreates the dashboard.
                focus_dashboard(app_handle);
            }

            #[cfg(not(target_os = "macos"))]
            {
                let _ = app_handle;
            }
        });
}

/// Brings the dashboard forward for a second launch or a macOS dock reactivation.
///
/// The single-instance listener can run before Tauri has created the windows
/// from the configuration, so retry briefly instead of dropping the request.
fn focus_dashboard(app: &tauri::AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        for _ in 0..40 {
            if commands::show_main_window(app.clone()).await.is_ok() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        tracing::warn!("could not focus the dashboard");
    });
}

/// GNOME (and other Wayland compositors) do not let a client position a regular
/// toplevel window. Running through XWayland restores `set_position`, which is
/// required to anchor the widget to the tray icon. This is Linux-only and can
/// be disabled with `TOKENFLOW_NO_XWAYLAND=1`.
#[cfg(target_os = "linux")]
fn configure_linux_backend() {
    if std::env::var_os("TOKENFLOW_NO_XWAYLAND").is_some()
        || std::env::var_os("GDK_BACKEND").is_some()
    {
        return;
    }

    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let wayland =
        session.eq_ignore_ascii_case("wayland") || std::env::var_os("WAYLAND_DISPLAY").is_some();
    let has_x11 = local_x11_socket_available();

    if wayland && has_x11 {
        // Prefer XWayland, but let GTK fall back to Wayland if X11 is
        // unavailable (for example inside a restricted sandbox).
        std::env::set_var("GDK_BACKEND", "x11,wayland");
        eprintln!("TokenFlow: preferring XWayland for exact widget placement");
    }
}

#[cfg(target_os = "linux")]
fn local_x11_socket_available() -> bool {
    let Ok(display) = std::env::var("DISPLAY") else {
        return false;
    };

    // Remote/TCP displays do not use the local socket directory.
    if !display.starts_with(':') && !display.starts_with("unix:") {
        return true;
    }

    let Some(number) = display
        .rsplit(':')
        .next()
        .and_then(|value| value.split('.').next())
    else {
        return false;
    };

    std::path::Path::new(&format!("/tmp/.X11-unix/X{number}")).exists()
}

#[cfg(not(target_os = "linux"))]
fn configure_linux_backend() {}
