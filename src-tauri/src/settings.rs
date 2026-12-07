use std::{env, net::SocketAddr};

use serde::{Deserialize, Serialize};

use crate::{
    db::Db,
    error::AppError,
    models::{LocalEngine, ProxyStatus},
};

const SETTINGS_KEY: &str = "app_settings";
/// Legacy plaintext storage key. It is read only to migrate the key into the OS
/// keychain and is deleted immediately afterwards.
pub const LEGACY_DEEPSEEK_KEY: &str = "deepseek_api_key";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineProxyConfig {
    pub engine: LocalEngine,
    pub enabled: bool,
    pub upstream_url: String,
    pub proxy_port: u16,
    pub expose_lan: bool,
}

impl EngineProxyConfig {
    pub fn bind_addr(&self) -> SocketAddr {
        if self.expose_lan {
            SocketAddr::from(([0, 0, 0, 0], self.proxy_port))
        } else {
            SocketAddr::from(([127, 0, 0, 1], self.proxy_port))
        }
    }
}

/// User-facing configuration.
///
/// Environment variables are used only as first-launch defaults (except for the
/// DeepSeek key, which is resolved separately: the environment takes precedence
/// over the OS keychain and is never persisted).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub ollama_enabled: bool,
    pub upstream_url: String,
    pub proxy_port: u16,
    pub radiance_enabled: bool,
    pub radiance_upstream_url: String,
    pub radiance_proxy_port: u16,
    /// Bind enabled local proxies to `0.0.0.0` so devices on the local network
    /// can reach them. `false` (default) keeps proxies on `127.0.0.1` only.
    pub proxy_expose_lan: bool,
    pub deepseek_poll_interval_secs: u64,
    pub deepseek_base_url: String,
    pub start_minimized: bool,
    pub close_to_tray: bool,
    pub widget_always_on_top: bool,
    pub show_widget_on_start: bool,
    /// Re-exec the Linux core after every window has been hidden and the proxy
    /// has been quiet for this many seconds. The widget renderer is killed
    /// immediately on hide; this window releases the UI-process library working
    /// set. `0` disables the recycle.
    pub idle_recycle_secs: u64,
    pub launch_at_login: bool,
    pub claude_enabled: bool,
    pub claude_config_dir: String,
    pub claude_limits_enabled: bool,
    pub claude_poll_interval_secs: u64,
    pub claude_plan_preset: String,
    pub claude_session_token_cap: Option<u64>,
    pub claude_weekly_token_cap: Option<u64>,
    pub codex_enabled: bool,
    pub codex_config_dir: String,
    pub codex_limits_enabled: bool,
    pub codex_poll_interval_secs: u64,
    pub codex_plan_preset: String,
    pub codex_session_token_cap: Option<u64>,
    pub codex_weekly_token_cap: Option<u64>,
    /// Bundled UI typeface: `"inter" | "manrope" | "geist" | "plex" | "system"`.
    pub ui_font: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ollama_enabled: true,
            upstream_url: env::var("TOKENFLOW_UPSTREAM_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:11434".to_string()),
            proxy_port: env::var("TOKENFLOW_PROXY_PORT")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(11435),
            radiance_enabled: false,
            radiance_upstream_url: env::var("TOKENFLOW_RADIANCE_UPSTREAM_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:8000".to_string()),
            radiance_proxy_port: env::var("TOKENFLOW_RADIANCE_PROXY_PORT")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(11436),
            proxy_expose_lan: env::var("TOKENFLOW_PROXY_EXPOSE_LAN")
                .is_ok_and(|v| v.eq_ignore_ascii_case("1") || v.eq_ignore_ascii_case("true")),
            deepseek_poll_interval_secs: env::var("TOKENFLOW_DEEPSEEK_POLL_SECS")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(900),
            deepseek_base_url: env::var("TOKENFLOW_DEEPSEEK_BASE_URL")
                .unwrap_or_else(|_| "https://api.deepseek.com".to_string()),
            start_minimized: false,
            close_to_tray: true,
            widget_always_on_top: true,
            show_widget_on_start: false,
            idle_recycle_secs: env::var("TOKENFLOW_IDLE_RECYCLE_SECS")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(60),
            launch_at_login: false,
            claude_enabled: true,
            claude_config_dir: String::new(),
            claude_limits_enabled: false,
            claude_poll_interval_secs: 300,
            claude_plan_preset: "auto".to_string(),
            claude_session_token_cap: None,
            claude_weekly_token_cap: None,
            codex_enabled: true,
            codex_config_dir: String::new(),
            codex_limits_enabled: false,
            codex_poll_interval_secs: 300,
            codex_plan_preset: "auto".to_string(),
            codex_session_token_cap: None,
            codex_weekly_token_cap: None,
            ui_font: "inter".to_string(),
        }
    }
}

impl Settings {
    pub fn load(db: &Db) -> Result<Self, AppError> {
        match db.get_setting(SETTINGS_KEY)? {
            Some(raw) => match serde_json::from_str::<Self>(&raw) {
                Ok(settings) => Ok(settings.normalized()),
                Err(err) => {
                    tracing::warn!(%err, "invalid settings blob; falling back to defaults");
                    Ok(Self::default().normalized())
                }
            },
            None => Ok(Self::default().normalized()),
        }
    }

    pub fn save(&self, db: &Db) -> Result<(), AppError> {
        let raw = serde_json::to_string(self)?;
        db.set_setting(SETTINGS_KEY, &raw)?;
        Ok(())
    }

    pub fn engine_config(&self, engine: LocalEngine) -> EngineProxyConfig {
        match engine {
            LocalEngine::Ollama => EngineProxyConfig {
                engine,
                enabled: self.ollama_enabled,
                upstream_url: self.upstream_url.clone(),
                proxy_port: self.proxy_port,
                expose_lan: self.proxy_expose_lan,
            },
            LocalEngine::Radiance => EngineProxyConfig {
                engine,
                enabled: self.radiance_enabled,
                upstream_url: self.radiance_upstream_url.clone(),
                proxy_port: self.radiance_proxy_port,
                expose_lan: self.proxy_expose_lan,
            },
        }
    }

    pub fn engine_configs(&self) -> [EngineProxyConfig; 2] {
        [
            self.engine_config(LocalEngine::Ollama),
            self.engine_config(LocalEngine::Radiance),
        ]
    }

    /// The address the primary Ollama proxy should bind to, based on the
    /// LAN-exposure setting.
    #[cfg(test)]
    pub fn proxy_bind_addr(&self) -> SocketAddr {
        self.engine_config(LocalEngine::Ollama).bind_addr()
    }

    /// True when any engine's proxy runtime configuration (enablement, bind
    /// address, upstream, or LAN exposure) differs between two settings
    /// snapshots.
    pub fn proxy_config_differs(&self, other: &Self) -> bool {
        self.engine_configs() != other.engine_configs()
    }

    pub fn normalized(mut self) -> Self {
        self.upstream_url = self.upstream_url.trim().trim_end_matches('/').to_string();
        self.radiance_upstream_url = self
            .radiance_upstream_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        self.deepseek_base_url = self
            .deepseek_base_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        self.deepseek_poll_interval_secs = self.deepseek_poll_interval_secs.clamp(60, 86_400);
        self.idle_recycle_secs = self.idle_recycle_secs.min(86_400);
        self.claude_config_dir = self.claude_config_dir.trim().to_string();
        self.claude_poll_interval_secs = self.claude_poll_interval_secs.clamp(60, 3600);
        self.claude_plan_preset = match self.claude_plan_preset.trim().to_ascii_lowercase().as_str()
        {
            "auto" | "pro" | "max" | "max20x" | "custom" | "none" => {
                self.claude_plan_preset.trim().to_ascii_lowercase()
            }
            _ => "auto".to_string(),
        };
        self.claude_session_token_cap = self.claude_session_token_cap.filter(|&v| v > 0);
        self.claude_weekly_token_cap = self.claude_weekly_token_cap.filter(|&v| v > 0);
        self.codex_config_dir = self.codex_config_dir.trim().to_string();
        self.codex_poll_interval_secs = self.codex_poll_interval_secs.clamp(60, 3600);
        self.codex_plan_preset = match self.codex_plan_preset.trim().to_ascii_lowercase().as_str() {
            "auto" | "plus" | "pro100" | "pro200" | "pro500" | "team" | "custom" | "none" => {
                self.codex_plan_preset.trim().to_ascii_lowercase()
            }
            _ => "auto".to_string(),
        };
        self.codex_session_token_cap = self.codex_session_token_cap.filter(|&v| v > 0);
        self.codex_weekly_token_cap = self.codex_weekly_token_cap.filter(|&v| v > 0);
        self.ui_font = match self.ui_font.trim().to_ascii_lowercase().as_str() {
            "manrope" | "geist" | "plex" | "system" => self.ui_font.trim().to_ascii_lowercase(),
            _ => "inter".to_string(),
        };
        self
    }

    pub fn validate(&self) -> Result<(), AppError> {
        let configs = self.engine_configs();
        let mut loopback_upstreams: Vec<(LocalEngine, u16)> = Vec::new();

        for cfg in &configs {
            if !(1024..=65_535).contains(&cfg.proxy_port) {
                return Err(AppError::Config(format!(
                    "{} proxy port must be between 1024 and 65535.",
                    cfg.engine.label()
                )));
            }

            let upstream = reqwest::Url::parse(&cfg.upstream_url).map_err(|err| {
                AppError::Config(format!(
                    "{} upstream URL is invalid: {err}",
                    cfg.engine.label()
                ))
            })?;

            if !matches!(upstream.scheme(), "http" | "https") {
                return Err(AppError::Config(format!(
                    "{} upstream URL must use http:// or https://.",
                    cfg.engine.label()
                )));
            }

            let upstream_host = upstream.host_str().unwrap_or_default();
            if is_loopback(upstream_host) {
                if let Some(port) = upstream.port_or_known_default() {
                    loopback_upstreams.push((cfg.engine, port));
                }
            }
        }

        if self.proxy_port == self.radiance_proxy_port {
            return Err(AppError::Config(
                "Ollama and Radiance cannot use the same proxy port.".to_string(),
            ));
        }

        for cfg in &configs {
            for (up_engine, up_port) in &loopback_upstreams {
                if cfg.proxy_port == *up_port {
                    return Err(AppError::Config(format!(
                        "{} proxy port ({}) cannot match {}'s upstream port ({}).",
                        cfg.engine.label(),
                        cfg.proxy_port,
                        up_engine.label(),
                        up_port
                    )));
                }
            }
        }

        if !(60..=86_400).contains(&self.deepseek_poll_interval_secs) {
            return Err(AppError::Config(
                "DeepSeek polling interval must be between 60 and 86400 seconds.".to_string(),
            ));
        }

        if self.idle_recycle_secs > 86_400 {
            return Err(AppError::Config(
                "Idle recycle must be 0 (disabled) or at most 86400 seconds.".to_string(),
            ));
        }

        let deepseek = reqwest::Url::parse(&self.deepseek_base_url)
            .map_err(|err| AppError::Config(format!("DeepSeek base URL is invalid: {err}")))?;

        if !matches!(deepseek.scheme(), "http" | "https") {
            return Err(AppError::Config(
                "DeepSeek base URL must use http:// or https://.".to_string(),
            ));
        }

        let deepseek_host = deepseek.host_str().unwrap_or_default();
        if deepseek.scheme() != "https" && !is_loopback(deepseek_host) {
            return Err(AppError::Config(
                "DeepSeek base URL must use HTTPS (except for localhost testing).".to_string(),
            ));
        }

        if !self.claude_config_dir.is_empty()
            && !std::path::Path::new(&self.claude_config_dir).is_absolute()
        {
            return Err(AppError::Config(
                "Claude config directory must be an absolute path.".to_string(),
            ));
        }

        if !(60..=3600).contains(&self.claude_poll_interval_secs) {
            return Err(AppError::Config(
                "Claude limit check interval must be between 60 and 3600 seconds.".to_string(),
            ));
        }

        if let Some(cap) = self.claude_session_token_cap {
            if cap == 0 {
                return Err(AppError::Config(
                    "Session token budget must be greater than zero.".to_string(),
                ));
            }
        }

        if let Some(cap) = self.claude_weekly_token_cap {
            if cap == 0 {
                return Err(AppError::Config(
                    "Weekly token budget must be greater than zero.".to_string(),
                ));
            }
        }

        if !self.codex_config_dir.is_empty()
            && !std::path::Path::new(&self.codex_config_dir).is_absolute()
        {
            return Err(AppError::Config(
                "Codex config directory must be an absolute path.".to_string(),
            ));
        }

        if !(60..=3600).contains(&self.codex_poll_interval_secs) {
            return Err(AppError::Config(
                "Codex limit check interval must be between 60 and 3600 seconds.".to_string(),
            ));
        }

        if let Some(cap) = self.codex_session_token_cap {
            if cap == 0 {
                return Err(AppError::Config(
                    "Session token budget must be greater than zero.".to_string(),
                ));
            }
        }

        if let Some(cap) = self.codex_weekly_token_cap {
            if cap == 0 {
                return Err(AppError::Config(
                    "Weekly token budget must be greater than zero.".to_string(),
                ));
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub settings: Settings,
    pub has_deepseek_api_key: bool,
    pub deepseek_key_source: Option<String>,
    /// A keychain or migration problem that the Settings screen should show.
    pub deepseek_key_error: Option<String>,
    pub restart_required: bool,
    /// A proxy bind or restart error the Settings screen should show.
    pub proxy_error: Option<String>,
    /// Live per-engine proxy statuses.
    pub proxy: ProxyStatus,
    /// Whether this build can manage an OS login item.
    pub launch_at_login_supported: bool,
    /// A portal or platform error the Settings screen should show next to the
    /// launch-at-login toggle.
    pub launch_at_login_error: Option<String>,
    pub claude_detected: bool,
    pub claude_config_dir_resolved: Option<String>,
    pub codex_detected: bool,
    pub codex_config_dir_resolved: Option<String>,
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

#[cfg(test)]
mod tests {
    use super::Settings;

    #[test]
    fn old_settings_blob_without_launch_at_login_defaults_to_false() {
        let raw = r#"{
            "upstreamUrl": "http://127.0.0.1:11434",
            "proxyPort": 11435,
            "deepseekPollIntervalSecs": 900,
            "deepseekBaseUrl": "https://api.deepseek.com",
            "startMinimized": true,
            "closeToTray": false,
            "widgetAlwaysOnTop": false,
            "showWidgetOnStart": true
        }"#;

        let settings: Settings = serde_json::from_str(raw).expect("old settings blob deserializes");
        assert!(!settings.launch_at_login);
        assert!(settings.start_minimized);
        // A settings blob written before the idle recycle existed inherits the
        // current default via `#[serde(default)]`.
        assert_eq!(
            settings.idle_recycle_secs,
            Settings::default().idle_recycle_secs
        );
        // Blobs written before LAN exposure existed default to loopback-only.
        assert!(!settings.proxy_expose_lan);
    }

    #[test]
    fn idle_recycle_serializes_as_camel_case() {
        let settings = Settings {
            idle_recycle_secs: 90,
            ..Settings::default()
        };

        let raw = serde_json::to_string(&settings).expect("settings serialize");
        assert!(raw.contains("\"idleRecycleSecs\":90"));
    }

    #[test]
    fn proxy_bind_addr_reflects_lan_exposure() {
        let default = Settings::default();
        assert!(!default.proxy_expose_lan);
        assert_eq!(default.proxy_bind_addr().to_string(), "127.0.0.1:11435");

        let exposed = Settings {
            proxy_expose_lan: true,
            ..Settings::default()
        };
        assert_eq!(exposed.proxy_bind_addr().to_string(), "0.0.0.0:11435");

        let raw = serde_json::to_string(&exposed).expect("settings serialize");
        assert!(raw.contains("\"proxyExposeLan\":true"));
    }

    #[test]
    fn proxy_config_differs_only_on_proxy_fields() {
        let base = Settings::default();

        let mut changed_port = base.clone();
        changed_port.proxy_port = 11999;
        assert!(base.proxy_config_differs(&changed_port));

        let mut changed_upstream = base.clone();
        changed_upstream.upstream_url = "http://127.0.0.1:12000".to_string();
        assert!(base.proxy_config_differs(&changed_upstream));

        let mut changed_lan = base.clone();
        changed_lan.proxy_expose_lan = !base.proxy_expose_lan;
        assert!(base.proxy_config_differs(&changed_lan));

        let mut non_proxy = base.clone();
        non_proxy.ui_font = "system".to_string();
        non_proxy.deepseek_poll_interval_secs = 300;
        assert!(!base.proxy_config_differs(&non_proxy));
    }

    #[test]
    fn idle_recycle_is_clamped_to_a_day() {
        let settings = Settings {
            idle_recycle_secs: u64::MAX,
            ..Settings::default()
        }
        .normalized();
        assert_eq!(settings.idle_recycle_secs, 86_400);
    }

    #[test]
    fn launch_at_login_serializes_as_camel_case() {
        let settings = Settings {
            launch_at_login: true,
            ..Settings::default()
        };

        let raw = serde_json::to_string(&settings).expect("settings serialize");
        assert!(raw.contains("\"launchAtLogin\":true"));
    }

    #[test]
    fn claude_settings_defaults_normalize_and_serialize() {
        let old: Settings = serde_json::from_str("{}").expect("empty blob deserializes");
        assert!(old.claude_enabled);
        assert!(!old.claude_limits_enabled);
        assert_eq!(old.claude_poll_interval_secs, 300);
        assert_eq!(old.claude_plan_preset, "auto");

        let norm = Settings {
            claude_config_dir: "  /tmp/claude  ".to_string(),
            claude_poll_interval_secs: 10,
            claude_plan_preset: "invalid".to_string(),
            claude_session_token_cap: Some(0),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(norm.claude_config_dir, "/tmp/claude");
        assert_eq!(norm.claude_poll_interval_secs, 60);
        assert_eq!(norm.claude_plan_preset, "auto");
        assert_eq!(norm.claude_session_token_cap, None);

        let raw = serde_json::to_string(&norm).expect("serialize");
        assert!(raw.contains("\"claudeEnabled\":true"));
        assert!(raw.contains("\"claudeLimitsEnabled\":false"));
        assert!(raw.contains("\"claudePollIntervalSecs\":60"));
    }

    #[test]
    fn codex_settings_defaults_normalize_and_serialize() {
        let old: Settings = serde_json::from_str("{}").expect("empty blob deserializes");
        assert!(old.codex_enabled);
        assert!(!old.codex_limits_enabled);
        assert_eq!(old.codex_poll_interval_secs, 300);
        assert_eq!(old.codex_plan_preset, "auto");

        let norm = Settings {
            codex_config_dir: "  /tmp/codex  ".to_string(),
            codex_poll_interval_secs: 10,
            codex_plan_preset: "invalid".to_string(),
            codex_session_token_cap: Some(0),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(norm.codex_config_dir, "/tmp/codex");
        assert_eq!(norm.codex_poll_interval_secs, 60);
        assert_eq!(norm.codex_plan_preset, "auto");
        assert_eq!(norm.codex_session_token_cap, None);

        let raw = serde_json::to_string(&norm).expect("serialize");
        assert!(raw.contains("\"codexEnabled\":true"));
        assert!(raw.contains("\"codexLimitsEnabled\":false"));
        assert!(raw.contains("\"codexPollIntervalSecs\":60"));
    }

    #[test]
    fn ui_font_defaults_to_inter_and_rejects_unknown_values() {
        let old: Settings = serde_json::from_str("{}").expect("empty blob deserializes");
        assert_eq!(old.ui_font, "inter");

        let norm = Settings {
            ui_font: "  Geist  ".to_string(),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(norm.ui_font, "geist");

        let manrope = Settings {
            ui_font: "Manrope".to_string(),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(manrope.ui_font, "manrope");

        let system = Settings {
            ui_font: "system".to_string(),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(system.ui_font, "system");

        let fallback = Settings {
            ui_font: "comic-sans".to_string(),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(fallback.ui_font, "inter");

        let raw = serde_json::to_string(&system).expect("serialize");
        assert!(raw.contains("\"uiFont\":\"system\""));
    }

    #[test]
    fn legacy_settings_enable_ollama_and_disable_radiance() {
        let raw = r#"{
            "upstreamUrl": "http://127.0.0.1:11434",
            "proxyPort": 11435
        }"#;

        let settings: Settings = serde_json::from_str(raw).expect("legacy blob deserializes");
        assert!(settings.ollama_enabled);
        assert!(!settings.radiance_enabled);
        assert_eq!(settings.radiance_upstream_url, "http://127.0.0.1:8000");
        assert_eq!(settings.radiance_proxy_port, 11436);
    }

    #[test]
    fn validates_multi_engine_port_collisions_and_urls() {
        let mut same_proxy_ports = Settings::default();
        same_proxy_ports.radiance_proxy_port = same_proxy_ports.proxy_port;
        assert!(same_proxy_ports.validate().is_err());

        let collide_with_radiance_upstream = Settings {
            radiance_proxy_port: 8000,
            ..Settings::default()
        };
        assert!(collide_with_radiance_upstream.validate().is_err());

        let cross_engine_collision = Settings {
            radiance_proxy_port: 11434,
            ..Settings::default()
        };
        assert!(cross_engine_collision.validate().is_err());

        let bad_url = Settings {
            radiance_upstream_url: "ftp://127.0.0.1:8000".to_string(),
            ..Settings::default()
        };
        assert!(bad_url.validate().is_err());

        assert!(Settings::default().validate().is_ok());
    }
}
