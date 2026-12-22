use std::{
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering},
        Arc, Mutex as StdMutex, RwLock,
    },
    time::Duration,
};

use tauri::{AppHandle, Manager};
use tokio::sync::{watch, Mutex as AsyncMutex};

use crate::{
    copilot_limits::DeviceLoginSession,
    db::Db,
    error::AppError,
    google_login::GoogleLoginSlot,
    models::{EngineProxyStatus, LocalEngine, ProxyStatus},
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
    pub copilot_last_refresh_at: Arc<AtomicI64>,
    pub copilot_billing_last_refresh_at: Arc<AtomicI64>,
    pub antigravity_last_refresh_at: Arc<AtomicI64>,
    pub gemini_last_refresh_at: Arc<AtomicI64>,
    pub opencode_last_refresh_at: Arc<AtomicI64>,
    pub opencode_billing_last_refresh_at: Arc<AtomicI64>,
    pub openrouter_last_refresh_at: Arc<AtomicI64>,
    pub mistral_last_refresh_at: Arc<AtomicI64>,
}

impl RefreshCoordinator {
    pub fn new() -> Self {
        Self {
            lock: Arc::new(AsyncMutex::new(())),
            last_refresh_at: Arc::new(AtomicI64::new(0)),
            claude_last_refresh_at: Arc::new(AtomicI64::new(0)),
            codex_last_refresh_at: Arc::new(AtomicI64::new(0)),
            copilot_last_refresh_at: Arc::new(AtomicI64::new(0)),
            copilot_billing_last_refresh_at: Arc::new(AtomicI64::new(0)),
            antigravity_last_refresh_at: Arc::new(AtomicI64::new(0)),
            gemini_last_refresh_at: Arc::new(AtomicI64::new(0)),
            opencode_last_refresh_at: Arc::new(AtomicI64::new(0)),
            opencode_billing_last_refresh_at: Arc::new(AtomicI64::new(0)),
            openrouter_last_refresh_at: Arc::new(AtomicI64::new(0)),
            mistral_last_refresh_at: Arc::new(AtomicI64::new(0)),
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
    /// Shared client for Copilot quota polling and Device Flow sign-in.
    pub copilot_http: reqwest::Client,
    /// Shared client for Google sign-in (token exchange) used by both the
    /// Antigravity and Gemini PKCE loopback flows.
    pub google_http: reqwest::Client,
    /// Shared client for OpenCode Go quota + Zen billing polling. Requires a
    /// browser `User-Agent` (Cloudflare Error 1010) — see
    /// `opencode_limits::build_http_client`.
    pub opencode_http: reqwest::Client,
    /// Shared client for OpenRouter credits/limits polling.
    pub openrouter_http: reqwest::Client,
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
    /// Generation counter bumped after every proxy-relevant settings change.
    /// Per-engine proxy tasks subscribe so every listener wakes simultaneously.
    proxy_restart: watch::Sender<u64>,
    secrets: Arc<RwLock<SecretState>>,
    /// TokenFlow-managed GitHub Copilot credentials: the Device-Flow OAuth
    /// token and the optional Fine-Grained billing PAT, resolved from the OS
    /// keychain for the active `copilot_enterprise_host`. Raw secrets never
    /// cross Tauri IPC to the renderer.
    copilot_oauth_secret: Arc<RwLock<SecretState>>,
    copilot_pat_secret: Arc<RwLock<SecretState>>,
    /// Optional TokenFlow-managed OpenCode credentials: the Go API key
    /// (override for the local `opencode-go` DB credential) and the Console
    /// session cookie (fallback for OpenCode 1.x or OAuth failures). The
    /// primary credentials are discovered read-only from `opencode.db`.
    opencode_api_key_secret: Arc<RwLock<SecretState>>,
    opencode_console_cookie_secret: Arc<RwLock<SecretState>>,
    /// TokenFlow-managed OpenRouter API key, resolved from the OS keychain
    /// (with `OPENROUTER_API_KEY` as an environment override). Raw secrets
    /// never cross Tauri IPC to the renderer.
    openrouter_secret: Arc<RwLock<SecretState>>,
    /// Optional TokenFlow-managed Mistral credentials: the Standard API key,
    /// the Enterprise Admin API key, and the Admin web session cookie.
    /// Credentials discovered read-only from Mistral Vibe (env file, Vibe
    /// keyring, OIDC) are never copied into these slots. Raw secrets never
    /// cross Tauri IPC to the renderer.
    mistral_api_key_secret: Arc<RwLock<SecretState>>,
    mistral_admin_api_key_secret: Arc<RwLock<SecretState>>,
    mistral_console_cookie_secret: Arc<RwLock<SecretState>>,
    /// Active Copilot Device Flow sign-in session, in memory only. Never
    /// serialized; the device code and token never leave the core.
    pub copilot_device_login: Arc<StdMutex<Option<DeviceLoginSession>>>,
    /// Active Antigravity Google PKCE sign-in session, in memory only.
    pub antigravity_google_login: GoogleLoginSlot,
    /// Active Gemini Google PKCE sign-in session, in memory only.
    pub gemini_google_login: GoogleLoginSlot,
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
        let copilot_enterprise_host = settings.copilot_enterprise_host.clone();
        let secret_state = secrets::resolve(&db, &KeyringStore::new());
        if let Some(error) = secret_state.error() {
            tracing::warn!(%error, "DeepSeek key storage is degraded");
        }

        let initial_engines: Vec<EngineProxyStatus> = settings
            .engine_configs()
            .into_iter()
            .map(|cfg| EngineProxyStatus {
                engine: cfg.engine.as_str().to_string(),
                enabled: cfg.enabled,
                running: false,
                bind_address: cfg.bind_addr().to_string(),
                upstream_url: cfg.upstream_url,
                error: None,
            })
            .collect();
        let proxy_status = Arc::new(RwLock::new(aggregate_proxy_status(initial_engines)));
        let settings_lock = Arc::new(RwLock::new(settings));
        let secrets_lock = Arc::new(RwLock::new(secret_state));

        // Resolve the TokenFlow-managed Copilot credentials for the active
        // host. Keychain-only: credentials discovered from external tools
        // (`gh` CLI, Copilot extension config) stay read-only and are never
        // copied into this state.
        let copilot_keyring = KeyringStore::new();
        let copilot_oauth_secret_state = Arc::new(RwLock::new(secrets::resolve_copilot_secret(
            &copilot_keyring,
            &secrets::copilot_oauth_account(&copilot_enterprise_host),
        )));
        let copilot_pat_secret_state = Arc::new(RwLock::new(secrets::resolve_copilot_secret(
            &copilot_keyring,
            &secrets::copilot_billing_pat_account(&copilot_enterprise_host),
        )));
        if let Some(error) = copilot_oauth_secret_state
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .error()
        {
            tracing::warn!(%error, "Copilot OAuth token storage is degraded");
        }
        if let Some(error) = copilot_pat_secret_state
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .error()
        {
            tracing::warn!(%error, "Copilot billing PAT storage is degraded");
        }

        // Optional TokenFlow-managed OpenCode credentials. The primary
        // credentials live in the shared `opencode.db` and are read read-only
        // per poll; these keychain slots are overrides/fallbacks only.
        let opencode_keyring = KeyringStore::new();
        let opencode_api_key_state = Arc::new(RwLock::new(secrets::resolve_opencode_secret(
            &opencode_keyring,
            secrets::OPENCODE_API_KEY_ACCOUNT,
            secrets::OPENCODE_API_KEY_ENV,
        )));
        let opencode_console_cookie_state =
            Arc::new(RwLock::new(secrets::resolve_opencode_secret(
                &opencode_keyring,
                secrets::OPENCODE_CONSOLE_COOKIE_ACCOUNT,
                secrets::OPENCODE_CONSOLE_COOKIE_ENV,
            )));

        // TokenFlow-managed OpenRouter API key. Precedence is
        // `OPENROUTER_API_KEY` env var → OS keychain, matching DeepSeek.
        let openrouter_secret_state = Arc::new(RwLock::new(secrets::resolve_openrouter_secret(
            &KeyringStore::new(),
        )));
        if let Some(error) = openrouter_secret_state
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .error()
        {
            tracing::warn!(%error, "OpenRouter key storage is degraded");
        }

        // Optional TokenFlow-managed Mistral credentials. The Vibe discovery
        // chain (env file, Vibe keyring, OIDC) stays read-only; these
        // keychain slots are TokenFlow-managed overrides only.
        let mistral_keyring = KeyringStore::new();
        let mistral_api_key_state = Arc::new(RwLock::new(secrets::resolve_mistral_secret(
            &mistral_keyring,
            secrets::MISTRAL_API_KEY_ACCOUNT,
            secrets::MISTRAL_API_KEY_ENV,
        )));
        let mistral_admin_api_key_state = Arc::new(RwLock::new(secrets::resolve_mistral_secret(
            &mistral_keyring,
            secrets::MISTRAL_ADMIN_API_KEY_ACCOUNT,
            secrets::MISTRAL_ADMIN_API_KEY_ENV,
        )));
        let mistral_console_cookie_state = Arc::new(RwLock::new(
            secrets::resolve_mistral_cookie_secret(&mistral_keyring),
        ));
        if let Some(error) = mistral_api_key_state
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .error()
        {
            tracing::warn!(%error, "Mistral key storage is degraded");
        }

        let provider_settings = settings_lock.clone();
        let provider_secrets = secrets_lock.clone();
        let provider_openrouter_secrets = openrouter_secret_state.clone();
        let provider_db = db.clone();
        let provider_pat = copilot_pat_secret_state.clone();
        let snapshots = SnapshotService::with_providers(
            db.clone(),
            proxy_status.clone(),
            Arc::new(move || {
                let s = provider_settings
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                let deepseek_configured = s.deepseek_enabled
                    && provider_secrets
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .has_key();
                let pat_configured = provider_pat
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .has_key();
                // The Fine-Grained PAT owns the balance when configured;
                // otherwise project a `quota_estimate` from the stored
                // premium quota window.
                let copilot_credits = if pat_configured {
                    crate::copilot_billing::billing_credit_snapshot(&provider_db)
                } else {
                    crate::copilot_limits::quota_estimate_credit(&provider_db, &s, pat_configured)
                };
                let billing_configured = pat_configured || copilot_credits.is_some();
                let opencode_credits =
                    crate::opencode_billing::billing_credit_snapshot(&provider_db);
                let opencode_billing_configured =
                    s.opencode_enabled && crate::opencode::credentials::has_billing_credential(&s);
                let openrouter_configured = s.openrouter_enabled
                    && provider_openrouter_secrets
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .has_key();
                crate::snapshot::ProviderContext {
                    deepseek_configured,
                    settings: s,
                    copilot_credits,
                    copilot_billing_configured: billing_configured,
                    copilot_billing_pat_configured: pat_configured,
                    opencode_credits,
                    opencode_billing_configured,
                    openrouter_configured,
                }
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

        let openrouter_http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(2)
            .pool_idle_timeout(Duration::from_secs(30))
            .user_agent(concat!("TokenFlow/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|err| AppError::Config(format!("Could not create HTTP client: {err}")))?;

        let claude_http = crate::claude_limits::build_http_client()?;
        let codex_http = crate::codex_limits::build_http_client()?;
        let copilot_http = crate::copilot_limits::build_http_client()?;
        let opencode_http = crate::opencode_limits::build_http_client()?;
        let google_http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(2)
            .pool_idle_timeout(Duration::from_secs(30))
            .user_agent(concat!("TokenFlow/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|err| AppError::Config(format!("Could not create HTTP client: {err}")))?;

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
            copilot_http,
            google_http,
            opencode_http,
            openrouter_http,
            main_window: WindowFlags::new(visible_windows.clone()),
            widget_window: WindowFlags::new(visible_windows.clone()),
            widget_applied_height: Arc::new(AtomicU32::new(0)),
            visible_windows,
            proxy_activity: Arc::new(ProxyActivity::default()),
            webview_created: Arc::new(AtomicBool::new(false)),
            proxy_status,
            settings: settings_lock,
            settings_changes: watch::channel(0u64).0,
            proxy_restart: watch::channel(0u64).0,
            secrets: secrets_lock,
            copilot_oauth_secret: copilot_oauth_secret_state,
            copilot_pat_secret: copilot_pat_secret_state,
            opencode_api_key_secret: opencode_api_key_state,
            opencode_console_cookie_secret: opencode_console_cookie_state,
            openrouter_secret: openrouter_secret_state,
            mistral_api_key_secret: mistral_api_key_state,
            mistral_admin_api_key_secret: mistral_admin_api_key_state,
            mistral_console_cookie_secret: mistral_console_cookie_state,
            copilot_device_login: Arc::new(StdMutex::new(None)),
            antigravity_google_login: Arc::new(StdMutex::new(None)),
            gemini_google_login: Arc::new(StdMutex::new(None)),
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

    /// Ask all engine proxy tasks to reconcile with the latest settings.
    pub fn request_proxy_restart(&self) {
        self.proxy_restart
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    /// Subscribe to proxy-restart generations. Every engine listener gets its
    /// own receiver so a restart wakes all engines, not just one.
    pub fn subscribe_proxy_restart(&self) -> watch::Receiver<u64> {
        self.proxy_restart.subscribe()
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

    /// The active OpenRouter key. Cloning creates a new zeroizing allocation;
    /// the original copy in state remains until it is replaced or the app
    /// exits.
    pub fn openrouter_secret(&self) -> Option<Secret> {
        self.openrouter_secret
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .key()
    }

    pub fn has_openrouter_key(&self) -> bool {
        self.openrouter_secret
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .has_key()
    }

    pub fn openrouter_key_source(&self) -> Option<KeySource> {
        self.openrouter_secret
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .source()
    }

    pub fn openrouter_key_error(&self) -> Option<String> {
        self.openrouter_secret
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .error()
            .map(str::to_string)
    }

    pub fn replace_openrouter_secret_state(&self, state: SecretState) {
        *self
            .openrouter_secret
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
    }

    pub fn has_copilot_oauth_token(&self) -> bool {
        self.copilot_oauth_secret
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .has_key()
    }

    pub fn copilot_oauth_key_error(&self) -> Option<String> {
        self.copilot_oauth_secret
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .error()
            .map(str::to_string)
    }

    pub fn replace_copilot_oauth_secret(&self, state: SecretState) {
        *self
            .copilot_oauth_secret
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
    }

    /// Shared handle on the Copilot OAuth secret state so credential
    /// discovery can run without cloning the secret itself.
    pub fn copilot_oauth_secret_state(&self) -> Arc<RwLock<SecretState>> {
        self.copilot_oauth_secret.clone()
    }

    /// Handle on the in-memory Device Flow session slot.
    pub fn copilot_device_login_session(&self) -> Arc<StdMutex<Option<DeviceLoginSession>>> {
        self.copilot_device_login.clone()
    }

    /// Handle on the in-memory Antigravity Google sign-in session slot.
    pub fn antigravity_google_login_session(&self) -> GoogleLoginSlot {
        self.antigravity_google_login.clone()
    }

    /// Handle on the in-memory Gemini Google sign-in session slot.
    pub fn gemini_google_login_session(&self) -> GoogleLoginSlot {
        self.gemini_google_login.clone()
    }

    /// The TokenFlow-managed Fine-Grained Copilot billing PAT for the active
    /// host, if one is stored in the OS keychain.
    pub fn copilot_pat_secret(&self) -> Option<Secret> {
        self.copilot_pat_secret
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .key()
    }

    pub fn has_copilot_billing_pat(&self) -> bool {
        self.copilot_pat_secret
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .has_key()
    }

    pub fn copilot_pat_key_error(&self) -> Option<String> {
        self.copilot_pat_secret
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .error()
            .map(str::to_string)
    }

    pub fn replace_copilot_pat_secret(&self, state: SecretState) {
        *self
            .copilot_pat_secret
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
    }

    /// The optional TokenFlow-managed OpenCode Go API key, if stored in the
    /// OS keychain (or the ephemeral env fallback).
    pub fn opencode_api_key_secret(&self) -> Option<Secret> {
        self.opencode_api_key_secret
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .key()
    }

    pub fn replace_opencode_api_key_secret(&self, state: SecretState) {
        *self
            .opencode_api_key_secret
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
    }

    /// The optional TokenFlow-managed OpenCode Console session cookie.
    pub fn opencode_console_cookie_secret(&self) -> Option<Secret> {
        self.opencode_console_cookie_secret
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .key()
    }

    pub fn replace_opencode_console_cookie_secret(&self, state: SecretState) {
        *self
            .opencode_console_cookie_secret
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
    }

    /// The optional TokenFlow-managed Mistral Standard API key, if stored in
    /// the OS keychain (or the ephemeral env fallback).
    pub fn replace_mistral_api_key_secret(&self, state: SecretState) {
        *self
            .mistral_api_key_secret
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
    }

    /// The optional TokenFlow-managed Mistral Enterprise Admin API key.
    pub fn replace_mistral_admin_api_key_secret(&self, state: SecretState) {
        *self
            .mistral_admin_api_key_secret
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
    }

    /// The optional TokenFlow-managed Mistral Admin web session cookie.
    pub fn replace_mistral_console_cookie_secret(&self, state: SecretState) {
        *self
            .mistral_console_cookie_secret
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

    pub fn update_engine_proxy_status(&self, engine: LocalEngine, next: EngineProxyStatus) {
        let mut guard = self
            .proxy_status
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut engines = guard.engines.clone();
        let slug = engine.as_str();
        if let Some(slot) = engines.iter_mut().find(|entry| entry.engine == slug) {
            *slot = next;
        } else {
            engines.push(next);
        }
        *guard = aggregate_proxy_status(engines);
        drop(guard);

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

fn aggregate_proxy_status(engines: Vec<EngineProxyStatus>) -> ProxyStatus {
    let enabled_count = engines.iter().filter(|e| e.enabled).count() as u32;
    let running_count = engines.iter().filter(|e| e.enabled && e.running).count() as u32;
    let primary = engines
        .iter()
        .find(|e| e.enabled && e.running)
        .or_else(|| engines.iter().find(|e| e.enabled))
        .or_else(|| engines.first());

    ProxyStatus {
        running: running_count > 0,
        enabled_count,
        running_count,
        bind_address: primary.map(|e| e.bind_address.clone()).unwrap_or_default(),
        upstream_url: primary.map(|e| e.upstream_url.clone()).unwrap_or_default(),
        error: engines
            .iter()
            .filter(|e| e.enabled)
            .find_map(|e| e.error.clone()),
        engines,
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
