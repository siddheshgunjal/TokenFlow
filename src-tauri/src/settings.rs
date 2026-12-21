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
    /// CORS origin patterns for this proxy. Empty = allow all origins (`*`).
    pub allowed_origins: Vec<String>,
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
    pub llamacpp_enabled: bool,
    pub llamacpp_upstream_url: String,
    pub llamacpp_proxy_port: u16,
    pub vllm_enabled: bool,
    pub vllm_upstream_url: String,
    pub vllm_proxy_port: u16,
    pub strata_enabled: bool,
    pub strata_upstream_url: String,
    pub strata_proxy_port: u16,
    pub magnitude_enabled: bool,
    pub magnitude_upstream_url: String,
    pub magnitude_proxy_port: u16,
    pub moltra_enabled: bool,
    pub moltra_upstream_url: String,
    pub moltra_proxy_port: u16,
    /// Bind enabled local proxies to `0.0.0.0` so devices on the local network
    /// can reach them. `false` (default) keeps proxies on `127.0.0.1` only.
    pub proxy_expose_lan: bool,
    /// Allowed CORS origins for local engine proxies. Empty = `*` (all origins).
    /// Non-empty = only listed patterns + internal Tauri origins.
    pub proxy_allowed_origins: Vec<String>,
    /// Poll the DeepSeek balance endpoint. When false the saved key is retained
    /// but no balance requests are made.
    pub deepseek_enabled: bool,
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
    /// Track GitHub Copilot local usage (VS Code family chat transcripts and
    /// `~/.copilot` CLI/Desktop session stores).
    pub copilot_enabled: bool,
    /// Optional override for the Copilot CLI/Desktop config directory
    /// (`~/.copilot` or `$COPILOT_HOME` when empty).
    pub copilot_config_dir: String,
    /// Optional override for the Copilot OpenTelemetry JSONL directory
    /// (`~/.copilot/otel` or `$COPILOT_OTEL_FILE_EXPORTER_PATH` when empty).
    pub copilot_otel_dir: String,
    /// Scan VS Code family chat sessions (`Code`, `Code - Insiders`,
    /// `VSCodium`). Cursor is explicitly excluded.
    pub copilot_scan_vscode: bool,
    /// Opt-in network quota tracking (mirrors `claude_limits_enabled` /
    /// `codex_limits_enabled`); auto-enabled when the user signs in with
    /// GitHub via the Device Flow.
    pub copilot_limits_enabled: bool,
    pub copilot_poll_interval_secs: u64,
    /// Enterprise GitHub host (e.g. `company.ghe.com` or `ghe.corp.internal`).
    /// Empty means `github.com`.
    pub copilot_enterprise_host: String,
    /// `"personal"` (default) or `"organization"` billing scope for the
    /// optional Fine-Grained PAT credit tracking.
    pub copilot_billing_scope: String,
    /// Organization slug used when `copilot_billing_scope == "organization"`.
    pub copilot_billing_org: String,
    pub copilot_billing_poll_interval_secs: u64,
    /// Optional user-configured monthly spending cap / allowance override in
    /// USD for personal accounts where GitHub lacks a personal `/budgets`
    /// REST endpoint.
    pub copilot_monthly_budget_usd: Option<f64>,
    /// Track Antigravity local usage (conversation SQLite stores under the
    /// Antigravity app/IDE/VS Code extension and `agy` CLI roots). Passive
    /// disk scan only; no network access.
    pub antigravity_enabled: bool,
    /// Optional override for the Antigravity config directory root
    /// (`~/.gemini` relatives when empty).
    pub antigravity_config_dir: String,
    /// Opt-in network quota tracking via the local Language Server RPC,
    /// the `agy` CLI, or an optional Google sign-in (mirrors
    /// `copilot_limits_enabled`).
    pub antigravity_limits_enabled: bool,
    pub antigravity_poll_interval_secs: u64,
    /// Quota source precedence: `"auto"` (RPC → CLI → OAuth), `"rpc"`,
    /// `"cli"`, or `"oauth"`.
    pub antigravity_quota_source: String,
    /// Track Gemini CLI local usage (`~/.gemini/tmp/<project>/chats`).
    pub gemini_enabled: bool,
    /// Optional override for the Gemini CLI home directory
    /// (`${GEMINI_CLI_HOME:-~/.gemini}` when empty).
    pub gemini_config_dir: String,
    /// Opt-in network quota tracking via Cloud Code Assist with the local
    /// Gemini CLI credentials or an optional Google sign-in.
    pub gemini_limits_enabled: bool,
    /// Set when the user removes the Gemini sign-in: the Gemini provider then
    /// stops borrowing the machine-wide shared Google login (Antigravity's
    /// keychain entry) for account display. Antigravity's own entry and
    /// stores are never touched.
    pub gemini_shared_login_hidden: bool,
    pub gemini_poll_interval_secs: u64,
    /// Track OpenCode local usage (the shared CLI/Desktop SQLite store under
    /// `~/.local/share/opencode`). Claude Code / Claude Agent turns are
    /// excluded at parse time; the Claude tab owns that history.
    pub opencode_enabled: bool,
    /// Optional override for the OpenCode data directory
    /// (`$XDG_DATA_HOME/opencode` or `~/.local/share/opencode` when empty).
    pub opencode_config_dir: String,
    /// OpenCode Go quota tracking (5-hour / weekly / monthly windows) using
    /// the local OpenCode OAuth token or an optional stored Go API key.
    pub opencode_limits_enabled: bool,
    pub opencode_poll_interval_secs: u64,
    /// OpenCode Zen pay-as-you-go credit balance tracking via the Console
    /// billing API (local OAuth token, optional Console cookie fallback).
    pub opencode_billing_enabled: bool,
    pub opencode_billing_poll_interval_secs: u64,
    /// Optional OpenCode workspace/org id override. Empty resolves the org
    /// from the local credential metadata or `GET /console/api/orgs`.
    pub opencode_workspace_id: String,
    /// Poll the OpenRouter credits/limits endpoints. When false the saved key
    /// is retained but no balance requests are made.
    pub openrouter_enabled: bool,
    pub openrouter_poll_interval_secs: u64,
    pub openrouter_base_url: String,
    /// Track Mistral Vibe local usage (`$VIBE_HOME/logs/session/`, default
    /// `~/.vibe/logs/session/`). Passive disk scan only; no network access.
    pub mistral_enabled: bool,
    /// Optional override for the Mistral Vibe session directory
    /// (`$VIBE_HOME/logs/session` or `~/.vibe/logs/session` when empty).
    pub mistral_vibe_config_dir: String,
    /// Opt-in network polling for Vibe/API budgets & billing (Standard API
    /// key, Enterprise Admin API key, optional Admin web cookie); auto-enabled
    /// when the user saves a credential in Settings.
    pub mistral_limits_enabled: bool,
    pub mistral_poll_interval_secs: u64,
    pub mistral_base_url: String,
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
            llamacpp_enabled: false,
            llamacpp_upstream_url: env::var("TOKENFLOW_LLAMACPP_UPSTREAM_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:9931".to_string()),
            llamacpp_proxy_port: env::var("TOKENFLOW_LLAMACPP_PROXY_PORT")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(11437),
            vllm_enabled: false,
            vllm_upstream_url: env::var("TOKENFLOW_VLLM_UPSTREAM_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:8000".to_string()),
            vllm_proxy_port: env::var("TOKENFLOW_VLLM_PROXY_PORT")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(11438),
            strata_enabled: false,
            strata_upstream_url: env::var("TOKENFLOW_STRATA_UPSTREAM_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:8080".to_string()),
            strata_proxy_port: env::var("TOKENFLOW_STRATA_PROXY_PORT")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(11439),
            magnitude_enabled: false,
            magnitude_upstream_url: env::var("TOKENFLOW_MAGNITUDE_UPSTREAM_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:10100".to_string()),
            magnitude_proxy_port: env::var("TOKENFLOW_MAGNITUDE_PROXY_PORT")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(11440),
            moltra_enabled: false,
            moltra_upstream_url: env::var("TOKENFLOW_MOLTRA_UPSTREAM_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:8080".to_string()),
            moltra_proxy_port: env::var("TOKENFLOW_MOLTRA_PROXY_PORT")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(11441),
            proxy_expose_lan: env::var("TOKENFLOW_PROXY_EXPOSE_LAN")
                .is_ok_and(|v| v.eq_ignore_ascii_case("1") || v.eq_ignore_ascii_case("true")),
            proxy_allowed_origins: Vec::new(),
            deepseek_enabled: true,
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
            copilot_enabled: true,
            copilot_config_dir: String::new(),
            copilot_otel_dir: String::new(),
            copilot_scan_vscode: true,
            copilot_limits_enabled: false,
            copilot_poll_interval_secs: 300,
            copilot_enterprise_host: String::new(),
            copilot_billing_scope: "personal".to_string(),
            copilot_billing_org: String::new(),
            copilot_billing_poll_interval_secs: 900,
            copilot_monthly_budget_usd: None,
            antigravity_enabled: true,
            antigravity_config_dir: String::new(),
            antigravity_limits_enabled: false,
            antigravity_poll_interval_secs: 120,
            antigravity_quota_source: "auto".to_string(),
            gemini_enabled: true,
            gemini_config_dir: String::new(),
            gemini_limits_enabled: false,
            gemini_shared_login_hidden: false,
            gemini_poll_interval_secs: 120,
            opencode_enabled: true,
            opencode_config_dir: String::new(),
            opencode_limits_enabled: true,
            opencode_poll_interval_secs: 300,
            opencode_billing_enabled: true,
            opencode_billing_poll_interval_secs: 900,
            opencode_workspace_id: String::new(),
            openrouter_enabled: true,
            openrouter_poll_interval_secs: 900,
            openrouter_base_url: "https://openrouter.ai/api/v1".to_string(),
            mistral_enabled: true,
            mistral_vibe_config_dir: String::new(),
            mistral_limits_enabled: false,
            mistral_poll_interval_secs: 900,
            mistral_base_url: "https://api.mistral.ai".to_string(),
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
                allowed_origins: self.proxy_allowed_origins.clone(),
            },
            LocalEngine::Radiance => EngineProxyConfig {
                engine,
                enabled: self.radiance_enabled,
                upstream_url: self.radiance_upstream_url.clone(),
                proxy_port: self.radiance_proxy_port,
                expose_lan: self.proxy_expose_lan,
                allowed_origins: self.proxy_allowed_origins.clone(),
            },
            LocalEngine::LlamaCpp => EngineProxyConfig {
                engine,
                enabled: self.llamacpp_enabled,
                upstream_url: self.llamacpp_upstream_url.clone(),
                proxy_port: self.llamacpp_proxy_port,
                expose_lan: self.proxy_expose_lan,
                allowed_origins: self.proxy_allowed_origins.clone(),
            },
            LocalEngine::Vllm => EngineProxyConfig {
                engine,
                enabled: self.vllm_enabled,
                upstream_url: self.vllm_upstream_url.clone(),
                proxy_port: self.vllm_proxy_port,
                expose_lan: self.proxy_expose_lan,
                allowed_origins: self.proxy_allowed_origins.clone(),
            },
            LocalEngine::Strata => EngineProxyConfig {
                engine,
                enabled: self.strata_enabled,
                upstream_url: self.strata_upstream_url.clone(),
                proxy_port: self.strata_proxy_port,
                expose_lan: self.proxy_expose_lan,
                allowed_origins: self.proxy_allowed_origins.clone(),
            },
            LocalEngine::Magnitude => EngineProxyConfig {
                engine,
                enabled: self.magnitude_enabled,
                upstream_url: self.magnitude_upstream_url.clone(),
                proxy_port: self.magnitude_proxy_port,
                expose_lan: self.proxy_expose_lan,
                allowed_origins: self.proxy_allowed_origins.clone(),
            },
            LocalEngine::Moltra => EngineProxyConfig {
                engine,
                enabled: self.moltra_enabled,
                upstream_url: self.moltra_upstream_url.clone(),
                proxy_port: self.moltra_proxy_port,
                expose_lan: self.proxy_expose_lan,
                allowed_origins: self.proxy_allowed_origins.clone(),
            },
        }
    }

    pub fn engine_configs(&self) -> [EngineProxyConfig; 7] {
        [
            self.engine_config(LocalEngine::Ollama),
            self.engine_config(LocalEngine::Radiance),
            self.engine_config(LocalEngine::LlamaCpp),
            self.engine_config(LocalEngine::Vllm),
            self.engine_config(LocalEngine::Strata),
            self.engine_config(LocalEngine::Magnitude),
            self.engine_config(LocalEngine::Moltra),
        ]
    }

    /// The address the primary Ollama proxy should bind to, based on the
    /// LAN-exposure setting.
    #[cfg(test)]
    pub fn proxy_bind_addr(&self) -> SocketAddr {
        self.engine_config(LocalEngine::Ollama).bind_addr()
    }

    /// True when any engine's proxy runtime configuration (enablement, bind
    /// address, upstream, LAN exposure, or allowed CORS origins) differs
    /// between two settings snapshots.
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
        self.llamacpp_upstream_url = self
            .llamacpp_upstream_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        self.vllm_upstream_url = self
            .vllm_upstream_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        self.strata_upstream_url = self
            .strata_upstream_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        self.magnitude_upstream_url = self
            .magnitude_upstream_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        self.moltra_upstream_url = self
            .moltra_upstream_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        // Origin patterns are scheme://host[:port]; trimming, lowercasing, and
        // dropping empties/`*` keeps matching deterministic. An empty list
        // already means "allow all", so a literal `*` entry is redundant.
        let mut seen_origins = std::collections::HashSet::new();
        self.proxy_allowed_origins = self
            .proxy_allowed_origins
            .iter()
            .map(|origin| origin.trim().trim_end_matches('/').to_ascii_lowercase())
            .filter(|origin| !origin.is_empty() && origin != "*")
            .filter(|origin| seen_origins.insert(origin.clone()))
            .collect();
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
        self.copilot_config_dir = self.copilot_config_dir.trim().to_string();
        self.copilot_otel_dir = self.copilot_otel_dir.trim().to_string();
        self.copilot_poll_interval_secs = self.copilot_poll_interval_secs.clamp(60, 3600);
        self.copilot_enterprise_host = normalize_copilot_host(&self.copilot_enterprise_host);
        self.copilot_billing_scope = match self
            .copilot_billing_scope
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "organization" | "org" => "organization".to_string(),
            _ => "personal".to_string(),
        };
        self.copilot_billing_org = self.copilot_billing_org.trim().to_string();
        self.copilot_billing_poll_interval_secs =
            self.copilot_billing_poll_interval_secs.clamp(60, 86_400);
        self.copilot_monthly_budget_usd = self.copilot_monthly_budget_usd.filter(|&v| v > 0.0);
        self.antigravity_config_dir = self.antigravity_config_dir.trim().to_string();
        self.antigravity_poll_interval_secs = self.antigravity_poll_interval_secs.clamp(60, 3600);
        self.antigravity_quota_source = match self
            .antigravity_quota_source
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "auto" | "rpc" | "cli" | "oauth" => {
                self.antigravity_quota_source.trim().to_ascii_lowercase()
            }
            _ => "auto".to_string(),
        };
        self.gemini_config_dir = self.gemini_config_dir.trim().to_string();
        self.gemini_poll_interval_secs = self.gemini_poll_interval_secs.clamp(60, 3600);
        self.opencode_config_dir = self.opencode_config_dir.trim().to_string();
        self.opencode_poll_interval_secs = self.opencode_poll_interval_secs.clamp(60, 3600);
        self.opencode_billing_poll_interval_secs =
            self.opencode_billing_poll_interval_secs.clamp(60, 86_400);
        self.opencode_workspace_id = self.opencode_workspace_id.trim().to_string();
        self.openrouter_base_url = self
            .openrouter_base_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        if self.openrouter_base_url.is_empty() {
            self.openrouter_base_url = "https://openrouter.ai/api/v1".to_string();
        }
        self.openrouter_poll_interval_secs = self.openrouter_poll_interval_secs.clamp(60, 86_400);
        self.mistral_vibe_config_dir = self.mistral_vibe_config_dir.trim().to_string();
        self.mistral_base_url = self
            .mistral_base_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        if self.mistral_base_url.is_empty() {
            self.mistral_base_url = "https://api.mistral.ai".to_string();
        }
        self.mistral_poll_interval_secs = self.mistral_poll_interval_secs.clamp(60, 86_400);
        self.ui_font = match self.ui_font.trim().to_ascii_lowercase().as_str() {
            "manrope" | "inter" | "geist" | "plex" | "system" => {
                self.ui_font.trim().to_ascii_lowercase()
            }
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
                // Strata's and Magnitude's default upstreams are ports 8080 and
                // 10100, and Moltra's default upstream is also 8080. Only reserve
                // them while the engine is enabled so existing configs using
                // those ports elsewhere are not broken merely by the presence
                // of a disabled engine.
                if matches!(
                    cfg.engine,
                    LocalEngine::Strata | LocalEngine::Magnitude | LocalEngine::Moltra
                ) && !cfg.enabled
                {
                    continue;
                }
                if let Some(port) = upstream.port_or_known_default() {
                    loopback_upstreams.push((cfg.engine, port));
                }
            }
        }

        for (index, cfg) in configs.iter().enumerate() {
            for other in configs.iter().skip(index + 1) {
                if cfg.proxy_port == other.proxy_port {
                    return Err(AppError::Config(format!(
                        "{} and {} cannot use the same proxy port.",
                        cfg.engine.label(),
                        other.engine.label()
                    )));
                }
            }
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

        if !(60..=86_400).contains(&self.openrouter_poll_interval_secs) {
            return Err(AppError::Config(
                "OpenRouter polling interval must be between 60 and 86400 seconds.".to_string(),
            ));
        }

        let openrouter = reqwest::Url::parse(&self.openrouter_base_url)
            .map_err(|err| AppError::Config(format!("OpenRouter base URL is invalid: {err}")))?;

        if !matches!(openrouter.scheme(), "http" | "https") {
            return Err(AppError::Config(
                "OpenRouter base URL must use http:// or https://.".to_string(),
            ));
        }

        let openrouter_host = openrouter.host_str().unwrap_or_default();
        if openrouter.scheme() != "https" && !is_loopback(openrouter_host) {
            return Err(AppError::Config(
                "OpenRouter base URL must use HTTPS (except for localhost testing).".to_string(),
            ));
        }

        if !(60..=86_400).contains(&self.mistral_poll_interval_secs) {
            return Err(AppError::Config(
                "Mistral polling interval must be between 60 and 86400 seconds.".to_string(),
            ));
        }

        let mistral = reqwest::Url::parse(&self.mistral_base_url)
            .map_err(|err| AppError::Config(format!("Mistral base URL is invalid: {err}")))?;

        if !matches!(mistral.scheme(), "http" | "https") {
            return Err(AppError::Config(
                "Mistral base URL must use http:// or https://.".to_string(),
            ));
        }

        let mistral_host = mistral.host_str().unwrap_or_default();
        if mistral.scheme() != "https" && !is_loopback(mistral_host) {
            return Err(AppError::Config(
                "Mistral base URL must use HTTPS (except for localhost testing).".to_string(),
            ));
        }

        if !self.mistral_vibe_config_dir.is_empty()
            && !std::path::Path::new(&self.mistral_vibe_config_dir).is_absolute()
        {
            return Err(AppError::Config(
                "Mistral Vibe config directory must be an absolute path.".to_string(),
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

        if !self.copilot_config_dir.is_empty()
            && !std::path::Path::new(&self.copilot_config_dir).is_absolute()
        {
            return Err(AppError::Config(
                "Copilot config directory must be an absolute path.".to_string(),
            ));
        }

        if !self.copilot_otel_dir.is_empty()
            && !std::path::Path::new(&self.copilot_otel_dir).is_absolute()
        {
            return Err(AppError::Config(
                "Copilot OpenTelemetry directory must be an absolute path.".to_string(),
            ));
        }

        if !(60..=3600).contains(&self.copilot_poll_interval_secs) {
            return Err(AppError::Config(
                "Copilot limit check interval must be between 60 and 3600 seconds.".to_string(),
            ));
        }

        if !(60..=86_400).contains(&self.copilot_billing_poll_interval_secs) {
            return Err(AppError::Config(
                "Copilot billing poll interval must be between 60 and 86400 seconds.".to_string(),
            ));
        }

        if self.copilot_billing_scope == "organization" && self.copilot_billing_org.is_empty() {
            return Err(AppError::Config(
                "Organization name is required when the Copilot billing scope is Organization."
                    .to_string(),
            ));
        }

        if !self.antigravity_config_dir.is_empty()
            && !std::path::Path::new(&self.antigravity_config_dir).is_absolute()
        {
            return Err(AppError::Config(
                "Antigravity config directory must be an absolute path.".to_string(),
            ));
        }

        if !(60..=3600).contains(&self.antigravity_poll_interval_secs) {
            return Err(AppError::Config(
                "Antigravity limit check interval must be between 60 and 3600 seconds.".to_string(),
            ));
        }

        if !self.gemini_config_dir.is_empty()
            && !std::path::Path::new(&self.gemini_config_dir).is_absolute()
        {
            return Err(AppError::Config(
                "Gemini config directory must be an absolute path.".to_string(),
            ));
        }

        if !(60..=3600).contains(&self.gemini_poll_interval_secs) {
            return Err(AppError::Config(
                "Gemini limit check interval must be between 60 and 3600 seconds.".to_string(),
            ));
        }

        Ok(())
    }
}

/// Normalize a user-entered Copilot GitHub host: trim, lowercase, strip a
/// pasted URL scheme, trailing slash, and any path. A port (e.g.
/// `ghe.corp.internal:8443`) is preserved; full API-host derivation lives in
/// the Copilot auth module.
fn normalize_copilot_host(host: &str) -> String {
    let mut host = host.trim().to_ascii_lowercase();
    for scheme in ["https://", "http://"] {
        if let Some(stripped) = host.strip_prefix(scheme) {
            host = stripped.to_string();
        }
    }
    if let Some(end) = host.find('/') {
        host.truncate(end);
    }
    host.trim_end_matches('/').to_string()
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
    /// A TokenFlow-managed Device-Flow GitHub sign-in token is stored in the
    /// OS keychain for the active Copilot host.
    pub has_copilot_oauth_token: bool,
    /// A Fine-Grained Copilot billing PAT is stored in the OS keychain for
    /// the active Copilot host.
    pub has_copilot_billing_pat: bool,
    /// A Copilot keychain or storage problem that the Settings screen should
    /// show. Raw secrets never leave the core.
    pub copilot_key_error: Option<String>,
    /// An OpenCode data directory (SQLite store or legacy auth.json) was found.
    pub opencode_detected: bool,
    pub opencode_config_dir_resolved: Option<String>,
    /// A TokenFlow-managed OpenCode Go API key is stored in the OS keychain.
    pub has_opencode_api_key: bool,
    /// A TokenFlow-managed OpenCode Console session cookie is stored in the
    /// OS keychain.
    pub has_opencode_console_cookie: bool,
    /// A TokenFlow-managed OpenRouter API key is stored in the OS keychain
    /// (or supplied through `OPENROUTER_API_KEY`).
    pub has_openrouter_api_key: bool,
    pub openrouter_key_source: Option<String>,
    /// An OpenRouter keychain or storage problem that the Settings screen
    /// should show. Raw secrets never leave the core.
    pub openrouter_key_error: Option<String>,
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

#[cfg(test)]
mod tests {
    use super::{LocalEngine, Settings};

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
    fn proxy_allowed_origins_defaults_empty_and_normalizes() {
        // Old settings blobs written before the allowlist existed inherit the
        // current default (empty) via `#[serde(default)]`.
        let raw = r#"{
            "upstreamUrl": "http://127.0.0.1:11434",
            "proxyPort": 11435
        }"#;
        let settings: Settings = serde_json::from_str(raw).expect("old blob deserializes");
        assert!(settings.proxy_allowed_origins.is_empty());

        // Normalization: trim, strip trailing slashes, lowercase, drop empties
        // and a literal `*`, and deduplicate while preserving order.
        let settings = Settings {
            proxy_allowed_origins: vec![
                "  HTTPS://App.Example.com/ ".to_string(),
                "https://app.example.com".to_string(),
                "".to_string(),
                "*".to_string(),
                "app://my-client/".to_string(),
                "  ".to_string(),
                "http://localhost:*".to_string(),
            ],
            ..Settings::default()
        }
        .normalized();
        assert_eq!(
            settings.proxy_allowed_origins,
            vec![
                "https://app.example.com".to_string(),
                "app://my-client".to_string(),
                "http://localhost:*".to_string(),
            ]
        );

        // The allowlist serializes as camelCase and reaches every engine config.
        let raw = serde_json::to_string(&settings).expect("settings serialize");
        assert!(raw.contains("\"proxyAllowedOrigins\":[\"https://app.example.com\""));
        assert_eq!(
            settings
                .engine_config(LocalEngine::Radiance)
                .allowed_origins,
            settings.proxy_allowed_origins
        );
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

        let mut changed_origins = base.clone();
        changed_origins.proxy_allowed_origins = vec!["https://app.example.com".to_string()];
        assert!(base.proxy_config_differs(&changed_origins));

        let mut changed_strata = base.clone();
        changed_strata.strata_enabled = !base.strata_enabled;
        assert!(base.proxy_config_differs(&changed_strata));

        let mut changed_strata_port = base.clone();
        changed_strata_port.strata_proxy_port = 11998;
        assert!(base.proxy_config_differs(&changed_strata_port));

        let mut changed_strata_upstream = base.clone();
        changed_strata_upstream.strata_upstream_url = "http://127.0.0.1:9080".to_string();
        assert!(base.proxy_config_differs(&changed_strata_upstream));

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
    fn copilot_settings_defaults_normalize_and_serialize() {
        let old: Settings = serde_json::from_str("{}").expect("empty blob deserializes");
        assert!(old.copilot_enabled);
        assert!(old.copilot_scan_vscode);
        assert!(!old.copilot_limits_enabled);
        assert_eq!(old.copilot_poll_interval_secs, 300);
        assert_eq!(old.copilot_billing_poll_interval_secs, 900);
        assert_eq!(old.copilot_billing_scope, "personal");
        assert_eq!(old.copilot_enterprise_host, "");
        assert_eq!(old.copilot_monthly_budget_usd, None);

        let norm = Settings {
            copilot_config_dir: "  /tmp/copilot  ".to_string(),
            copilot_otel_dir: "  ~/.copilot/otel  ".to_string(),
            copilot_poll_interval_secs: 10,
            copilot_billing_poll_interval_secs: u64::MAX,
            copilot_enterprise_host: "  HTTPS://Company.GHE.com/  ".to_string(),
            copilot_billing_scope: " Org ".to_string(),
            copilot_billing_org: "  acme  ".to_string(),
            copilot_monthly_budget_usd: Some(0.0),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(norm.copilot_config_dir, "/tmp/copilot");
        // `~/.copilot/otel` is not an absolute path; normalization keeps it and
        // `validate` rejects it below.
        assert_eq!(norm.copilot_otel_dir, "~/.copilot/otel");
        assert_eq!(norm.copilot_poll_interval_secs, 60);
        assert_eq!(norm.copilot_billing_poll_interval_secs, 86_400);
        assert_eq!(norm.copilot_enterprise_host, "company.ghe.com");
        assert_eq!(norm.copilot_billing_scope, "organization");
        assert_eq!(norm.copilot_billing_org, "acme");
        assert_eq!(norm.copilot_monthly_budget_usd, None);

        let raw = serde_json::to_string(&norm).expect("serialize");
        assert!(raw.contains("\"copilotEnabled\":true"));
        assert!(raw.contains("\"copilotLimitsEnabled\":false"));
        assert!(raw.contains("\"copilotPollIntervalSecs\":60"));
        assert!(raw.contains("\"copilotEnterpriseHost\":\"company.ghe.com\""));
        assert!(raw.contains("\"copilotBillingScope\":\"organization\""));
    }

    #[test]
    fn copilot_settings_validation_rejects_bad_dirs_and_org_scope() {
        let relative_dir = Settings {
            copilot_config_dir: "relative/path".to_string(),
            ..Settings::default()
        };
        assert!(relative_dir.validate().is_err());

        let org_without_name = Settings {
            copilot_billing_scope: "organization".to_string(),
            ..Settings::default()
        };
        assert!(org_without_name.validate().is_err());

        let org_with_name = Settings {
            copilot_billing_scope: "organization".to_string(),
            copilot_billing_org: "acme".to_string(),
            ..Settings::default()
        };
        assert!(org_with_name.validate().is_ok());

        assert!(Settings::default().validate().is_ok());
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
        assert!(!settings.llamacpp_enabled);
        assert_eq!(settings.llamacpp_upstream_url, "http://127.0.0.1:9931");
        assert_eq!(settings.llamacpp_proxy_port, 11437);
        assert!(!settings.vllm_enabled);
        assert_eq!(settings.vllm_upstream_url, "http://127.0.0.1:8000");
        assert_eq!(settings.vllm_proxy_port, 11438);
        assert!(!settings.strata_enabled);
        assert_eq!(settings.strata_upstream_url, "http://127.0.0.1:8080");
        assert_eq!(settings.strata_proxy_port, 11439);
    }

    #[test]
    fn llamacpp_defaults_match_documented_values() {
        let settings = Settings::default();
        assert!(!settings.llamacpp_enabled);
        assert_eq!(settings.llamacpp_upstream_url, "http://127.0.0.1:9931");
        assert_eq!(settings.llamacpp_proxy_port, 11437);

        let configs = settings.engine_configs();
        assert_eq!(configs.len(), 7);
        assert_eq!(configs[2].engine, LocalEngine::LlamaCpp);
        assert_eq!(configs[2].engine.as_str(), "llamacpp");
        assert!(!configs[2].enabled);
        assert_eq!(configs[2].upstream_url, "http://127.0.0.1:9931");
        assert_eq!(configs[2].proxy_port, 11437);
    }

    #[test]
    fn vllm_defaults_match_documented_values() {
        let settings = Settings::default();
        assert!(!settings.vllm_enabled);
        assert_eq!(settings.vllm_upstream_url, "http://127.0.0.1:8000");
        assert_eq!(settings.vllm_proxy_port, 11438);

        let configs = settings.engine_configs();
        assert_eq!(configs.len(), 7);
        assert_eq!(configs[3].engine, LocalEngine::Vllm);
        assert_eq!(configs[3].engine.as_str(), "vllm");
        assert_eq!(configs[3].engine.label(), "vLLM");
        assert!(!configs[3].enabled);
        assert_eq!(configs[3].upstream_url, "http://127.0.0.1:8000");
        assert_eq!(configs[3].proxy_port, 11438);
    }

    #[test]
    fn normalizes_vllm_upstream_url() {
        let settings = Settings {
            vllm_upstream_url: " http://127.0.0.1:8000/ ".to_string(),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(settings.vllm_upstream_url, "http://127.0.0.1:8000");
    }

    #[test]
    fn strata_defaults_match_documented_values() {
        let settings = Settings::default();
        assert!(!settings.strata_enabled);
        assert_eq!(settings.strata_upstream_url, "http://127.0.0.1:8080");
        assert_eq!(settings.strata_proxy_port, 11439);

        let configs = settings.engine_configs();
        assert_eq!(configs.len(), 7);
        assert_eq!(configs[4].engine, LocalEngine::Strata);
        assert_eq!(configs[4].engine.as_str(), "strata");
        assert_eq!(configs[4].engine.label(), "Strata");
        assert!(!configs[4].enabled);
        assert_eq!(configs[4].upstream_url, "http://127.0.0.1:8080");
        assert_eq!(configs[4].proxy_port, 11439);
    }

    #[test]
    fn magnitude_defaults_match_documented_values() {
        let settings = Settings::default();
        assert!(!settings.magnitude_enabled);
        assert_eq!(settings.magnitude_upstream_url, "http://127.0.0.1:10100");
        assert_eq!(settings.magnitude_proxy_port, 11440);

        let configs = settings.engine_configs();
        assert_eq!(configs.len(), 7);
        assert_eq!(configs[5].engine, LocalEngine::Magnitude);
        assert_eq!(configs[5].engine.as_str(), "magnitude");
        assert_eq!(configs[5].engine.label(), "Magnitude");
        assert!(!configs[5].enabled);
        assert_eq!(configs[5].upstream_url, "http://127.0.0.1:10100");
        assert_eq!(configs[5].proxy_port, 11440);
    }

    #[test]
    fn normalizes_magnitude_upstream_url() {
        let settings = Settings {
            magnitude_upstream_url: " http://127.0.0.1:10100/ ".to_string(),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(settings.magnitude_upstream_url, "http://127.0.0.1:10100");
    }

    #[test]
    fn magnitude_upstream_port_10100_is_only_reserved_while_enabled() {
        // Existing configs may use 10100 for another proxy while Magnitude is off.
        let disabled_proxy_10100 = Settings {
            proxy_port: 10100,
            ..Settings::default()
        };
        assert!(disabled_proxy_10100.validate().is_ok());

        let enabled_proxy_10100 = Settings {
            magnitude_enabled: true,
            proxy_port: 10100,
            ..Settings::default()
        };
        assert!(enabled_proxy_10100.validate().is_err());

        // Magnitude's own proxy port must also never collide with its upstream 10100.
        let magnitude_own_proxy_10100 = Settings {
            magnitude_enabled: true,
            magnitude_proxy_port: 10100,
            ..Settings::default()
        };
        assert!(magnitude_own_proxy_10100.validate().is_err());

        let duplicate_proxy = Settings {
            magnitude_proxy_port: 11435,
            ..Settings::default()
        };
        assert!(duplicate_proxy.validate().is_err());

        let bad_url = Settings {
            magnitude_upstream_url: "ftp://127.0.0.1:10100".to_string(),
            ..Settings::default()
        };
        assert!(bad_url.validate().is_err());

        let enabled_default = Settings {
            magnitude_enabled: true,
            ..Settings::default()
        };
        assert!(enabled_default.validate().is_ok());
    }

    #[test]
    fn moltra_defaults_match_documented_values() {
        let settings = Settings::default();
        assert!(!settings.moltra_enabled);
        assert_eq!(settings.moltra_upstream_url, "http://127.0.0.1:8080");
        assert_eq!(settings.moltra_proxy_port, 11441);

        let configs = settings.engine_configs();
        assert_eq!(configs.len(), 7);
        assert_eq!(configs[6].engine, LocalEngine::Moltra);
        assert_eq!(configs[6].engine.as_str(), "moltra");
        assert_eq!(configs[6].engine.label(), "Moltra");
        assert!(!configs[6].enabled);
        assert_eq!(configs[6].upstream_url, "http://127.0.0.1:8080");
        assert_eq!(configs[6].proxy_port, 11441);
    }

    #[test]
    fn normalizes_moltra_upstream_url() {
        let settings = Settings {
            moltra_upstream_url: " http://127.0.0.1:8080/ ".to_string(),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(settings.moltra_upstream_url, "http://127.0.0.1:8080");
    }

    #[test]
    fn moltra_upstream_port_8080_is_only_reserved_while_enabled() {
        // Moltra shares Strata's default upstream port 8080; with both engines
        // disabled, existing configs may still use 8080 for another proxy.
        let disabled_proxy_8080 = Settings {
            proxy_port: 8080,
            ..Settings::default()
        };
        assert!(disabled_proxy_8080.validate().is_ok());

        let enabled_proxy_8080 = Settings {
            moltra_enabled: true,
            proxy_port: 8080,
            ..Settings::default()
        };
        assert!(enabled_proxy_8080.validate().is_err());

        // Moltra's own proxy port must never collide with its upstream 8080.
        let moltra_own_proxy_8080 = Settings {
            moltra_enabled: true,
            moltra_proxy_port: 8080,
            ..Settings::default()
        };
        assert!(moltra_own_proxy_8080.validate().is_err());

        let duplicate_proxy = Settings {
            moltra_proxy_port: 11435,
            ..Settings::default()
        };
        assert!(duplicate_proxy.validate().is_err());

        let enabled_default = Settings {
            moltra_enabled: true,
            ..Settings::default()
        };
        assert!(enabled_default.validate().is_ok());
    }

    #[test]
    fn normalizes_strata_upstream_url() {
        let settings = Settings {
            strata_upstream_url: " http://127.0.0.1:8080/ ".to_string(),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(settings.strata_upstream_url, "http://127.0.0.1:8080");
    }

    #[test]
    fn strata_upstream_port_8080_is_only_reserved_while_enabled() {
        // Existing configs may use 8080 for another proxy while Strata is off.
        let disabled_proxy_8080 = Settings {
            proxy_port: 8080,
            ..Settings::default()
        };
        assert!(disabled_proxy_8080.validate().is_ok());

        let enabled_proxy_8080 = Settings {
            strata_enabled: true,
            proxy_port: 8080,
            ..Settings::default()
        };
        assert!(enabled_proxy_8080.validate().is_err());

        // Strata's own proxy port must also never collide with its upstream 8080.
        let strata_own_proxy_8080 = Settings {
            strata_enabled: true,
            strata_proxy_port: 8080,
            ..Settings::default()
        };
        assert!(strata_own_proxy_8080.validate().is_err());

        let duplicate_proxy = Settings {
            strata_proxy_port: 11435,
            ..Settings::default()
        };
        assert!(duplicate_proxy.validate().is_err());

        let bad_url = Settings {
            strata_upstream_url: "ftp://127.0.0.1:8080".to_string(),
            ..Settings::default()
        };
        assert!(bad_url.validate().is_err());

        let enabled_default = Settings {
            strata_enabled: true,
            ..Settings::default()
        };
        assert!(enabled_default.validate().is_ok());
        assert!(Settings::default().validate().is_ok());
    }

    #[test]
    fn deepseek_defaults_enabled_and_serializes() {
        let settings: Settings = serde_json::from_str("{}").expect("empty blob deserializes");
        assert!(settings.deepseek_enabled);

        let json = serde_json::to_value(&settings).expect("serializes");
        assert_eq!(json["deepseekEnabled"], true);
    }

    #[test]
    fn openrouter_defaults_enabled_and_serializes() {
        let settings: Settings = serde_json::from_str("{}").expect("empty blob deserializes");
        assert!(settings.openrouter_enabled);
        assert_eq!(settings.openrouter_poll_interval_secs, 900);
        assert_eq!(settings.openrouter_base_url, "https://openrouter.ai/api/v1");

        let json = serde_json::to_value(&settings).expect("serializes");
        assert_eq!(json["openrouterEnabled"], true);
        assert_eq!(json["openrouterPollIntervalSecs"], 900);
        assert_eq!(json["openrouterBaseUrl"], "https://openrouter.ai/api/v1");
    }

    #[test]
    fn openrouter_base_url_normalized_and_interval_clamped() {
        let settings = Settings {
            openrouter_base_url: "  https://openrouter.ai/api/v1/  ".to_string(),
            openrouter_poll_interval_secs: 10,
            ..Default::default()
        };
        let normalized = settings.normalized();
        assert_eq!(
            normalized.openrouter_base_url,
            "https://openrouter.ai/api/v1"
        );
        assert_eq!(normalized.openrouter_poll_interval_secs, 60);

        let blank = Settings {
            openrouter_base_url: "   ".to_string(),
            ..Default::default()
        };
        assert_eq!(
            blank.normalized().openrouter_base_url,
            "https://openrouter.ai/api/v1"
        );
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

        let mut same_llamacpp_port = Settings::default();
        same_llamacpp_port.llamacpp_proxy_port = same_llamacpp_port.proxy_port;
        assert!(same_llamacpp_port.validate().is_err());

        // 9931 is the llama.cpp upstream; a proxy port must never collide with it.
        let llamacpp_proxy_matches_upstream = Settings {
            llamacpp_proxy_port: 9931,
            ..Settings::default()
        };
        assert!(llamacpp_proxy_matches_upstream.validate().is_err());

        let bad_llamacpp_url = Settings {
            llamacpp_upstream_url: "ftp://127.0.0.1:9931".to_string(),
            ..Settings::default()
        };
        assert!(bad_llamacpp_url.validate().is_err());

        let mut same_vllm_port = Settings::default();
        same_vllm_port.vllm_proxy_port = same_vllm_port.proxy_port;
        assert!(same_vllm_port.validate().is_err());

        // 8000 is both the vLLM and Radiance upstream; no proxy may use it.
        let vllm_proxy_matches_upstream = Settings {
            vllm_proxy_port: 8000,
            ..Settings::default()
        };
        assert!(vllm_proxy_matches_upstream.validate().is_err());

        let bad_vllm_url = Settings {
            vllm_upstream_url: "ftp://127.0.0.1:8000".to_string(),
            ..Settings::default()
        };
        assert!(bad_vllm_url.validate().is_err());

        assert!(Settings::default().validate().is_ok());
    }
}
