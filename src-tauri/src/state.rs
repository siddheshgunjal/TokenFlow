use std::{
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering},
        Arc, RwLock,
    },
    time::Duration,
};

use tauri::{AppHandle, Manager};
use tokio::sync::{watch, Mutex as AsyncMutex, Notify};

use crate::{
    db::Db,
    error::AppError,
    models::ProxyStatus,
    secrets::{self, KeySource, KeyringStore, Secret, SecretState},
    settings::Settings,
    snapshot::SnapshotService,
};

/// Serializes DeepSeek provider refreshes so that double-clicks and two open
/// windows produce one network call, not two. The lock and timestamp are
/// cloned through `Arc`s so the coordinator itself stays cheaply `Clone`.
#[derive(Clone)]
pub struct RefreshCoordinator {
    pub lock: Arc<AsyncMutex<()>>,
    pub last_refresh_at: Arc<AtomicI64>,
    pub claude_last_refresh_at: Arc<AtomicI64>,
    pub codex_last_refresh_at: Arc<AtomicI64>,
}

impl RefreshCoordinator {
    pub fn new() -> Self {
        Self {
            lock: Arc::new(AsyncMutex::new(())),
            last_refresh_at: Arc::new(AtomicI64::new(0)),
            claude_last_refresh_at: Arc::new(AtomicI64::new(0)),
            codex_last_refresh_at: Arc::new(AtomicI64::new(0)),
        }
    }
}

/// Tracks proxy traffic for the idle re-exec.
///
/// The recycle may only run when no request is being forwarded. A guard is
/// held for the whole lifetime of a proxied request, including its streaming
/// response, so a long Ollama generation can never be interrupted. The last
/// activity timestamp is touched on both start and finish, so the idle window
/// also starts after the final stream ends.
#[derive(Default)]
pub struct ProxyActivity {
    in_flight: AtomicU64,
    last_activity: AtomicI64,
}

pub struct ProxyActivityGuard {
    activity: Arc<ProxyActivity>,
}

impl ProxyActivity {
    pub fn begin(self: &Arc<Self>) -> ProxyActivityGuard {
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        self.touch();
        ProxyActivityGuard {
            activity: Arc::clone(self),
        }
    }

    fn touch(&self) {
        self.last_activity
            .store(chrono::Utc::now().timestamp(), Ordering::SeqCst);
    }

    #[cfg(target_os = "linux")]
    pub fn in_flight(&self) -> u64 {
        self.in_flight.load(Ordering::SeqCst)
    }

    /// Unix timestamp of the last request start or finish; `0` before any
    /// request has been proxied.
    #[cfg(target_os = "linux")]
    pub fn last_activity(&self) -> i64 {
        self.last_activity.load(Ordering::SeqCst)
    }
}

impl Drop for ProxyActivityGuard {
    fn drop(&mut self) {
        self.activity.in_flight.fetch_sub(1, Ordering::SeqCst);
        self.activity.touch();
    }
}

/// Where the widget should be anchored.
///
/// Windows, macOS, and Linux tray activations all report physical screen
/// coordinates. Linux uses the pointer position at activation because the
/// status-notifier hint is expressed in logical stage coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayAnchor {
    Physical(f64, f64),
}

/// Per-window visibility plus the "renderer suspended" flag.
///
/// On Linux the windows and their webviews are created once and kept for the
/// app's lifetime: closing a window hides it and kills its web process, and the
/// next reveal reloads the page. That avoids the per-cycle window/webview churn
/// that leaks UI-side memory in wry/Tauri. Other platforms still destroy and
/// recreate the windows, so the suspended flag stays false there.
#[derive(Clone)]
pub struct WindowFlags {
    visible: Arc<AtomicBool>,
    #[cfg(target_os = "linux")]
    suspended: Arc<AtomicBool>,
    /// Generation of the outstanding show request; 0 means nothing pending.
    pending_show: Arc<AtomicU64>,
    show_generation: Arc<AtomicU64>,
    visible_count: Arc<AtomicU32>,
}

impl WindowFlags {
    fn new(visible_count: Arc<AtomicU32>) -> Self {
        Self {
            visible: Arc::new(AtomicBool::new(false)),
            #[cfg(target_os = "linux")]
            suspended: Arc::new(AtomicBool::new(false)),
            pending_show: Arc::new(AtomicU64::new(0)),
            show_generation: Arc::new(AtomicU64::new(0)),
            visible_count,
        }
    }

    /// Marks the window shown/hidden, keeping the shared visible-window count
    /// accurate even when this is called repeatedly with the same value.
    pub fn set_visible(&self, visible: bool) {
        let was = self.visible.swap(visible, Ordering::SeqCst);
        if was == visible {
            return;
        }

        if visible {
            self.visible_count.fetch_add(1, Ordering::SeqCst);
        } else {
            self.visible_count.fetch_sub(1, Ordering::SeqCst);
        }
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn is_visible(&self) -> bool {
        self.visible.load(Ordering::SeqCst)
    }

    #[cfg(target_os = "linux")]
    pub fn set_suspended(&self, suspended: bool) {
        self.suspended.store(suspended, Ordering::SeqCst);
    }

    /// Clears the suspended flag and reports whether the window needs a reload.
    #[cfg(target_os = "linux")]
    pub fn take_suspended(&self) -> bool {
        self.suspended.swap(false, Ordering::SeqCst)
    }

    /// Registers a widget show request whose window must stay hidden until the
    /// page reports that it has content to paint. Returns the request's
    /// generation; a fallback timer from an earlier request is superseded.
    pub fn begin_show(&self) -> u64 {
        let generation = self.show_generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.pending_show.store(generation, Ordering::SeqCst);
        generation
    }

    /// Drops the outstanding show request (hide, or a window already on screen).
    pub fn cancel_pending_show(&self) {
        self.pending_show.store(0, Ordering::SeqCst);
    }

    /// Consumes the pending show request. Only one path (the frontend
    /// readiness signal or the timeout fallback) may reveal the window.
    pub fn take_pending_show(&self) -> bool {
        self.pending_show.swap(0, Ordering::SeqCst) != 0
    }

    /// Consumes the pending show request only if it still belongs to
    /// `generation`, so a fallback timer scheduled for an earlier show cannot
    /// reveal a newer one before its renderer is ready.
    pub fn take_pending_show_for(&self, generation: u64) -> bool {
        self.pending_show
            .compare_exchange(generation, 0, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
}

/// Shared state injected into Tauri commands and background workers.
#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    /// The single core-owned snapshot path. All reads and rebuilds go through
    /// this; the UI never queries the database directly.
    pub snapshots: SnapshotService,
    /// Single-flight guard for DeepSeek and Claude provider refreshes.
    pub refresh: RefreshCoordinator,
    pub deepseek_http: reqwest::Client,
    pub claude_http: reqwest::Client,
    pub codex_http: reqwest::Client,
    /// Lifecycle flags for the dashboard window.
    pub main_window: WindowFlags,
    /// Lifecycle flags for the widget window.
    pub widget_window: WindowFlags,
    /// Last applied physical pixel height for the widget window.
    pub widget_applied_height: Arc<AtomicU32>,
    /// Number of windows currently shown. The snapshot bridge skips emissions
    /// when every window is hidden.
    pub visible_windows: Arc<AtomicU32>,
    /// Proxy request accounting for the idle re-exec.
    pub proxy_activity: Arc<ProxyActivity>,
    /// Set once any webview has been created in this process. Only then can an
    /// idle re-exec release meaningful UI-process memory.
    pub webview_created: Arc<AtomicBool>,
    proxy_status: Arc<RwLock<ProxyStatus>>,
    settings: Arc<RwLock<Settings>>,
    /// Generation counter bumped after every saved settings change. Background
    /// workers subscribe so they can reschedule or rescan without waiting out
    /// their previous sleep.
    settings_changes: watch::Sender<u64>,
    /// Wakes the proxy supervisor so it rebinds with the latest settings.
    proxy_restart: Arc<Notify>,
    secrets: Arc<RwLock<SecretState>>,
    /// Last tray icon activation position.
    tray_anchor: Arc<RwLock<Option<TrayAnchor>>>,
    /// Serializes on-demand window creation so two simultaneous requests do
    /// not build the same window twice. Used by the window lifecycle module.
    pub window_lock: Arc<AsyncMutex<()>>,
    app: AppHandle,
}

impl AppState {
    pub fn initialize(app: &AppHandle) -> Result<Self, AppError> {
        let data_dir = app.path().app_data_dir()?;
        std::fs::create_dir_all(&data_dir)?;
        crate::logging::attach_log_dir(&data_dir);

        let db = Db::open(&data_dir.join("tokenflow.db"))?;
        let settings = Settings::load(&db)?;
        let secret_state = secrets::resolve(&db, &KeyringStore::new());
        if let Some(error) = secret_state.error() {
            tracing::warn!(%error, "DeepSeek key storage is degraded");
        }

        let proxy_status = Arc::new(RwLock::new(ProxyStatus::default()));
        let settings_lock = Arc::new(RwLock::new(settings));
        let secrets_lock = Arc::new(RwLock::new(secret_state));

        let provider_settings = settings_lock.clone();
        let provider_secrets = secrets_lock.clone();
        let snapshots = SnapshotService::with_providers(
            db.clone(),
            proxy_status.clone(),
            Arc::new(move || {
                let deepseek_configured = provider_secrets
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .has_key();
                let s = provider_settings
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                (deepseek_configured, s)
            }),
        );

        let deepseek_http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            // The poller is sequential, so one warm connection covers it.
            // Without a cap reqwest keeps idle connections per host without
            // limit; a desktop process that lives for days should never
            // accumulate them.
            .pool_max_idle_per_host(2)
            .pool_idle_timeout(Duration::from_secs(30))
            .user_agent(concat!("TokenFlow/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|err| AppError::Config(format!("Could not create HTTP client: {err}")))?;

        let claude_http = crate::claude_limits::build_http_client()?;
        let codex_http = crate::codex_limits::build_http_client()?;

        tracing::info!(
            path = %data_dir.display(),
            "TokenFlow storage initialized"
        );

        let visible_windows = Arc::new(AtomicU32::new(0));

        Ok(Self {
            db,
            snapshots,
            refresh: RefreshCoordinator::new(),
            deepseek_http,
            claude_http,
            codex_http,
            main_window: WindowFlags::new(visible_windows.clone()),
            widget_window: WindowFlags::new(visible_windows.clone()),
            widget_applied_height: Arc::new(AtomicU32::new(0)),
            visible_windows,
            proxy_activity: Arc::new(ProxyActivity::default()),
            webview_created: Arc::new(AtomicBool::new(false)),
            proxy_status,
            settings: settings_lock,
            settings_changes: watch::channel(0u64).0,
            proxy_restart: Arc::new(Notify::new()),
            secrets: secrets_lock,
            tray_anchor: Arc::new(RwLock::new(None)),
            window_lock: Arc::new(AsyncMutex::new(())),
            app: app.clone(),
        })
    }

    pub fn settings(&self) -> Settings {
        self.settings
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn app_handle(&self) -> AppHandle {
        self.app.clone()
    }

    pub fn update_settings(&self, settings: Settings) -> Result<(), AppError> {
        settings.save(&self.db)?;
        *self
            .settings
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = settings;

        // Wake background workers so interval changes apply immediately instead
        // of after the previous sleep expires.
        self.settings_changes
            .send_modify(|generation| *generation = generation.wrapping_add(1));
        Ok(())
    }

    /// Subscribe to settings-change generations. The receiver's `changed()`
    /// resolves immediately if a save happened after it was created.
    pub fn subscribe_settings(&self) -> watch::Receiver<u64> {
        self.settings_changes.subscribe()
    }

    /// Ask the proxy supervisor to rebind with the latest settings.
    pub fn request_proxy_restart(&self) {
        self.proxy_restart.notify_one();
    }

    /// Signal the proxy supervisor waits on to rebind.
    pub fn proxy_restart_signal(&self) -> Arc<Notify> {
        self.proxy_restart.clone()
    }

    /// The active DeepSeek key. Cloning creates a new zeroizing allocation; the
    /// original copy in state remains until it is replaced or the app exits.
    pub fn deepseek_secret(&self) -> Option<Secret> {
        self.secrets
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .key()
    }

    pub fn has_deepseek_key(&self) -> bool {
        self.secrets
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .has_key()
    }

    pub fn deepseek_key_source(&self) -> Option<KeySource> {
        self.secrets
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .source()
    }

    pub fn deepseek_key_error(&self) -> Option<String> {
        self.secrets
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .error()
            .map(str::to_string)
    }

    pub fn replace_secret_state(&self, state: SecretState) {
        *self
            .secrets
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
    }

    pub fn proxy_status(&self) -> ProxyStatus {
        self.proxy_status
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn mark_webview_created(&self) {
        self.webview_created.store(true, Ordering::SeqCst);
    }

    #[cfg(target_os = "linux")]
    pub fn has_webview(&self) -> bool {
        self.webview_created.load(Ordering::SeqCst)
    }

    pub fn update_proxy_status(&self, status: ProxyStatus) {
        *self
            .proxy_status
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = status.clone();

        // The proxy status is part of the core snapshot; a change means the
        // next rebuild (and the next `core-snapshot` event) carries it.
        self.snapshots.mark_dirty();
    }

    /// Store a physical-pixel anchor from a tray activation.
    pub fn set_tray_anchor(&self, x: f64, y: f64) {
        *self
            .tray_anchor
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(TrayAnchor::Physical(x, y));
    }

    pub fn tray_anchor(&self) -> Option<TrayAnchor> {
        *self
            .tray_anchor
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget_flags() -> WindowFlags {
        WindowFlags::new(Arc::new(AtomicU32::new(0)))
    }

    #[test]
    fn a_newer_show_supersedes_an_earlier_fallback() {
        let flags = widget_flags();
        let first = flags.begin_show();

        // The widget is closed and reopened before the first fallback fires.
        flags.cancel_pending_show();
        let second = flags.begin_show();

        assert!(!flags.take_pending_show_for(first));
        assert!(flags.take_pending_show_for(second));
    }

    #[test]
    fn readiness_and_fallback_reveal_only_once() {
        let flags = widget_flags();
        let generation = flags.begin_show();

        assert!(flags.take_pending_show());
        assert!(!flags.take_pending_show_for(generation));
    }
}
