use tauri::{AppHandle, Manager, WebviewWindow, WebviewWindowBuilder};

use crate::state::AppState;

/// Terminates the WebKit web process backing `window` while keeping the (hidden)
/// window and its webview object alive.
///
/// wry's IPC handler keeps the webview's GObject alive through a reference
/// cycle, so destroying the window does not reliably reclaim it and repeated
/// create/destroy cycles leak UI-side memory. Instead, Linux keeps one window
/// per role for the app's lifetime and only kills the renderer process; the
/// next reveal reloads the page. This releases the expensive web process and JS
/// heap without churning windows.
///
/// Must be called while the window still exists. `with_webview` executes
/// inline on the main thread, which is where callers run it.
#[cfg(target_os = "linux")]
pub fn terminate_web_process(window: &WebviewWindow) {
    use webkit2gtk::WebViewExt;

    if let Err(err) = window.with_webview(|webview| {
        webview.inner().terminate_web_process();
    }) {
        tracing::warn!(
            %err,
            label = window.label(),
            "could not terminate the window's web process"
        );
    }
}

#[cfg(not(target_os = "linux"))]
pub fn terminate_web_process(_window: &WebviewWindow) {}

/// Reloads a window whose renderer was terminated while hidden.
///
/// WebKit cannot reload a crashed page without a URL if it lost the last
/// committed one, so prefer `load_uri` with the remembered URI and fall back to
/// `reload`.
#[cfg(target_os = "linux")]
pub fn reload_window(window: &WebviewWindow) {
    use webkit2gtk::WebViewExt;

    if let Err(err) = window.with_webview(|webview| {
        let view = webview.inner();
        match view.uri() {
            Some(uri) if !uri.is_empty() => view.load_uri(&uri),
            _ => view.reload(),
        }
    }) {
        tracing::warn!(%err, label = window.label(), "could not reload the window webview");
    }
}

#[cfg(not(target_os = "linux"))]
pub fn reload_window(_window: &WebviewWindow) {}

/// Runs `task` on the OS main event-loop thread and awaits its result from an
/// async context without blocking Tokio worker threads.
pub async fn run_on_main_thread<T, F>(app: &AppHandle, task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(task());
    })
    .map_err(|err| err.to_string())?;
    rx.await.map_err(|err| err.to_string())
}

/// Ensures a window with `label` exists, building it from `tauri.conf.json` on
/// a background blocking thread if absent.
///
/// Caller MUST hold `state.window_lock` so concurrent requests cannot race
/// creation or observe a window currently scheduled for destruction.
///
/// IMPORTANT: `WebviewWindowBuilder::build()` MUST run off the main thread
/// (`spawn_blocking`). Calling `build()` on the main Win32 STA thread inside a
/// tray event or synchronous IPC handler deadlocks WebView2's message pump.
pub async fn ensure_window_locked(
    app: &AppHandle,
    state: &AppState,
    label: &str,
) -> Result<WebviewWindow, String> {
    if let Some(window) = app.get_webview_window(label) {
        return Ok(window);
    }

    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == label)
        .ok_or_else(|| format!("missing window config: {label}"))?
        .clone();

    let label_owned = label.to_string();
    let build_app = app.clone();
    tracing::info!(label = %label_owned, "creating window on demand");

    let window = tokio::task::spawn_blocking(move || {
        WebviewWindowBuilder::from_config(&build_app, &config)
            .map_err(|err| err.to_string())?
            .build()
            .map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| format!("window creation task failed for {label}: {err}"))??;

    state.mark_webview_created();
    tracing::info!(label, "created window on demand");

    if label == "widget" {
        let always_on_top = state.settings().widget_always_on_top;
        let window_for_top = window.clone();
        let _ = run_on_main_thread(app, move || {
            let _ = window_for_top.set_always_on_top(always_on_top);
        })
        .await;
    }

    Ok(window)
}

#[cfg(not(target_os = "linux"))]
pub fn schedule_window_destroy(
    app: AppHandle,
    window: WebviewWindow,
    guard: tokio::sync::OwnedMutexGuard<()>,
) {
    tauri::async_runtime::spawn(async move {
        let _guard = guard;
        // Let any in-flight IPC response flush to the webview before tearing down its controller.
        tokio::time::sleep(std::time::Duration::from_millis(16)).await;
        let _ = run_on_main_thread(&app, move || {
            let label = window.label().to_string();
            if let Err(err) = window.destroy() {
                tracing::warn!(%err, %label, "could not destroy window");
            } else {
                tracing::info!(%label, "destroyed window");
            }
        })
        .await;
    });
}

#[cfg(not(target_os = "linux"))]
pub fn destroy_main_window_on_close(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<AppState>().map(|s| s.inner().clone()) else {
            return;
        };
        let _guard = state.window_lock.lock().await;
        if state.main_window.is_visible() {
            return;
        }
        if let Some(window) = app.get_webview_window("main") {
            let _ = run_on_main_thread(&app, move || {
                if let Err(err) = window.destroy() {
                    tracing::warn!(%err, label = "main", "could not destroy dashboard window");
                } else {
                    tracing::info!(
                        label = "main",
                        "destroyed dashboard window on close-to-tray"
                    );
                }
            })
            .await;
        }
    });
}
