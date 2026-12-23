use serde::{Deserialize, Serialize};

/// Supported local inference engines that TokenFlow can proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LocalEngine {
    #[default]
    Ollama,
    Radiance,
    LlamaCpp,
    Vllm,
    Strata,
    Magnitude,
    Moltra,
}

impl LocalEngine {
    pub const ALL: [Self; 7] = [
        Self::Ollama,
        Self::Radiance,
        Self::LlamaCpp,
        Self::Vllm,
        Self::Strata,
        Self::Magnitude,
        Self::Moltra,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::Radiance => "radiance",
            Self::LlamaCpp => "llamacpp",
            Self::Vllm => "vllm",
            Self::Strata => "strata",
            Self::Magnitude => "magnitude",
            Self::Moltra => "moltra",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ollama => "Ollama",
            Self::Radiance => "Radiance",
            Self::LlamaCpp => "llama.cpp",
            Self::Vllm => "vLLM",
            Self::Strata => "Strata",
            Self::Magnitude => "Magnitude",
            Self::Moltra => "Moltra",
        }
    }

    /// Strata and Magnitude serve their own UI and `/health` schema from the
    /// same server, so `/health` must be forwarded to upstream instead of
    /// answered locally.
    pub fn passthrough_health(self) -> bool {
        matches!(self, Self::Strata | Self::Magnitude)
    }

    /// Strata and Magnitude validate browser/control requests by comparing
    /// `Origin` against the request `Host` (Magnitude's `admitsRequestHost`
    /// and `isSameOrigin` guards). Preserve the client's `Host` only for these
    /// engines.
    pub fn preserve_client_host(self) -> bool {
        matches!(self, Self::Strata | Self::Magnitude)
    }

    pub fn normalize_db(raw: &str) -> String {
        let trimmed = raw.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            "ollama".to_string()
        } else {
            trimmed
        }
    }
}

/// Standardizes a model identifier to its last path segment — the part after
/// the final `/`. Engines report qualified names (Magnitude: `hf:nvidia/.../
/// Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf`, vLLM: `Qwen/Qwen3-0.6B`); recorded rows
/// keep the bare model name across every engine. Names without `/` and names
/// whose last segment is empty are returned trimmed but otherwise unchanged.
pub fn short_model_name(model: &str) -> &str {
    let trimmed = model.trim();
    match trimmed.rsplit_once('/') {
        Some((_, tail)) if !tail.is_empty() => tail,
        _ => trimmed,
    }
}

/// Identifies a specific model on a specific local engine.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelRef {
    pub engine: String,
    pub model: String,
}

/// Where a request's inference timings came from. Native values are reported
/// by Ollama; estimated values are derived from `/v1` stream timing and are
/// always approximate. They are stored and aggregated separately and never
/// blended into a single weighted average.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TimingSource {
    Native,
    Estimated,
}

impl TimingSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Estimated => "estimated",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "native" => Some(Self::Native),
            "estimated" => Some(Self::Estimated),
            _ => None,
        }
    }
}

/// A usage row ready to be written to SQLite.
pub struct OllamaLogInsert {
    pub request_id: String,
    pub engine: String,
    pub model: String,
    pub endpoint: String,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cached_prompt_tokens: i64,
    pub created_at: i64,
    pub duration_ms: Option<i64>,
    /// Native or stream-derived prompt processing time, in nanoseconds.
    pub prompt_eval_duration_ns: Option<i64>,
    /// Native or stream-derived generation time, in nanoseconds.
    pub eval_duration_ns: Option<i64>,
    /// `None` when no timing data was captured for this request.
    pub timing_source: Option<TimingSource>,
}

/// A DeepSeek balance record parsed from the API and ready to persist.
pub struct BalanceInfoInput {
    pub currency: String,
    pub total_balance: String,
    pub granted_balance: Option<String>,
    pub topped_up_balance: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    /// Sum of newly evaluated prompt tokens (uncached) over the range.
    pub new_input_tokens: i64,
    /// Sum of generated tokens over the range.
    pub output_tokens: i64,
    /// `new_input_tokens + output_tokens`.
    pub total_tokens: i64,
    pub requests: i64,
    /// Largest prompt size observed today. Context is a gauge, so it is not
    /// summed across requests.
    pub today_peak_context_tokens: i64,
    /// Prompt size of the most recent request today.
    pub latest_context_tokens: i64,
    /// Cached prefix reported by the most recent request today.
    pub latest_cached_input_tokens: i64,
    pub today_new_input_tokens: i64,
    pub today_output_tokens: i64,
    pub today_tokens: i64,
    pub today_requests: i64,
    /// Token-weighted cache share: sum(cached) / sum(prompt), 0.0–1.0.
    pub cache_hit_rate: f64,
    pub today_cache_hit_rate: f64,
    /// Time-weighted generation rate over native rows in the range.
    pub generation_tokens_per_sec: Option<f64>,
    /// Time-weighted prefill rate over native rows in the range.
    pub prefill_tokens_per_sec: Option<f64>,
    /// Time-weighted generation rate over estimated (`/v1`) rows in the range.
    pub estimated_generation_tokens_per_sec: Option<f64>,
    /// Time-weighted prefill rate over estimated (`/v1`) rows in the range.
    pub estimated_prefill_tokens_per_sec: Option<f64>,
    /// Native rows in the range with any duration.
    pub timed_requests: i64,
    /// Estimated rows in the range with any duration.
    pub estimated_requests: i64,
    /// Time-weighted generation rate over native rows today.
    pub today_generation_tokens_per_sec: Option<f64>,
    /// Time-weighted prefill rate over native rows today.
    pub today_prefill_tokens_per_sec: Option<f64>,
    /// Time-weighted generation rate over estimated (`/v1`) rows today.
    pub today_estimated_generation_tokens_per_sec: Option<f64>,
    /// Time-weighted prefill rate over estimated (`/v1`) rows today.
    pub today_estimated_prefill_tokens_per_sec: Option<f64>,
    /// Native rows today with any duration.
    pub today_timed_requests: i64,
    /// Estimated rows today with any duration.
    pub today_estimated_requests: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUsage {
    pub model: String,
    pub engine: String,
    /// Sum of newly evaluated prompt tokens.
    pub new_input_tokens: i64,
    pub output_tokens: i64,
    /// Largest prompt size observed for this model in the range.
    pub context_tokens: i64,
    /// Cached prefix reported by the request that produced `context_tokens`.
    pub cached_input_tokens: i64,
    /// `new_input_tokens + output_tokens`.
    pub total_tokens: i64,
    pub requests: i64,
    /// Token-weighted cache share: sum(cached) / sum(prompt), 0.0–1.0.
    pub cache_hit_rate: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyUsage {
    /// Local calendar date in `YYYY-MM-DD` format.
    pub date: String,
    /// Sum of newly evaluated prompt tokens that day.
    pub new_input_tokens: i64,
    pub output_tokens: i64,
    /// Largest prompt size observed that day.
    pub context_tokens: i64,
    /// Cached prefix reported by the request that produced `context_tokens`.
    pub cached_input_tokens: i64,
    /// Sum of per-request prompt sizes. Used only as the cache-rate denominator.
    pub context_processed_tokens: i64,
    /// Sum of per-request cached prefixes. Used only as the cache-rate numerator.
    pub cached_processed_tokens: i64,
    /// `new_input_tokens + output_tokens`.
    pub total_tokens: i64,
    pub requests: i64,
    /// Token-weighted cache share for the day, 0.0–1.0.
    pub cache_hit_rate: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OllamaLog {
    pub id: i64,
    pub engine: String,
    pub model: String,
    pub endpoint: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cached_input_tokens: i64,
    pub total_tokens: i64,
    pub cache_hit_rate: f64,
    pub created_at: i64,
    pub duration_ms: Option<i64>,
    /// Per-request generation rate; `None` when no timing was captured.
    pub generation_tokens_per_sec: Option<f64>,
    /// Per-request prefill rate; `None` when no timing was captured.
    pub prefill_tokens_per_sec: Option<f64>,
    /// Prompt processing time, in milliseconds; `None` when not timed.
    pub prompt_eval_duration_ms: Option<i64>,
    /// Generation time, in milliseconds; `None` when not timed.
    pub eval_duration_ms: Option<i64>,
    /// `None` when no timing data was captured for this request.
    pub timing_source: Option<TimingSource>,
}

/// Read-only, lazy per-model performance payload. This is not part of
/// [`DashboardSummary`]; it is built on demand by `get_model_performance`.
/// It covers every distinct model ever recorded, not just the snapshot's
/// top-12.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPerformance {
    pub range_days: u32,
    pub models: Vec<ModelPerformanceEntry>,
}

/// Read-only, lazy overall-speed payload for an arbitrary time window.
/// Anchored to the dashboard's selected day and Day/Week/Month range, so the
/// Model speed card can show dynamic values instead of a fixed range. This is
/// not part of [`DashboardSummary`] and the widget never calls it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedSummary {
    pub since: i64,
    pub until: i64,
    /// Every request in the window, timed or not. Coverage denominator.
    pub requests: i64,
    /// Time-weighted generation rate over native rows.
    pub generation_tokens_per_sec: Option<f64>,
    /// Time-weighted prefill rate over native rows.
    pub prefill_tokens_per_sec: Option<f64>,
    /// Time-weighted generation rate over estimated (`/v1`) rows.
    pub estimated_generation_tokens_per_sec: Option<f64>,
    /// Time-weighted prefill rate over estimated (`/v1`) rows.
    pub estimated_prefill_tokens_per_sec: Option<f64>,
    /// Native rows in the window with any duration.
    pub timed_requests: i64,
    /// Estimated rows in the window with any duration.
    pub estimated_requests: i64,
}

/// One model's usage, cache, and time-weighted speed over the range. Models
/// with no usage in the range have `requests == 0`, zero tokens, `None`
/// speeds, and their all-time `last_seen_at`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPerformanceEntry {
    pub model: String,
    pub engine: String,
    pub requests: i64,
    pub new_input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    /// Token-weighted cache share: sum(cached) / sum(prompt), 0.0–1.0.
    pub cache_hit_rate: f64,
    /// Time-weighted generation rate over native rows.
    pub generation_tokens_per_sec: Option<f64>,
    /// Time-weighted prefill rate over native rows.
    pub prefill_tokens_per_sec: Option<f64>,
    /// Time-weighted generation rate over estimated (`/v1`) rows.
    pub estimated_generation_tokens_per_sec: Option<f64>,
    /// Time-weighted prefill rate over estimated (`/v1`) rows.
    pub estimated_prefill_tokens_per_sec: Option<f64>,
    /// Native rows in the range with any duration.
    pub timed_requests: i64,
    /// Estimated rows in the range with any duration.
    pub estimated_requests: i64,
    /// All-time most recent request, so inactive models still show history.
    pub last_seen_at: i64,
}

/// Per-hour token bucket for a single day. The two denominator fields are
/// mandatory so the UI can compute a token-weighted cache rate for any scope;
/// averaging pre-computed hourly rates would be wrong.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HourlyUsage {
    /// Local hour, 0–23.
    pub hour: u32,
    pub new_input_tokens: i64,
    pub output_tokens: i64,
    /// new_input_tokens + output_tokens.
    pub total_tokens: i64,
    pub requests: i64,
    /// Sum of per-request prompt sizes in this hour. Cache-rate denominator.
    pub context_processed_tokens: i64,
    /// Sum of cached prefixes in this hour. Cache-rate numerator.
    pub cached_processed_tokens: i64,
    /// Token-weighted cache share: sum(cached) / sum(prompt), 0.0–1.0.
    pub cache_hit_rate: f64,
}

/// Per-model hourly buckets for one day. Always 24 entries, hour 0..=23.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelHourlyUsage {
    pub model: String,
    pub engine: String,
    /// Always 24 entries, hour 0..=23.
    pub hours: Vec<HourlyUsage>,
}

/// Read-only, lazy payload for a single calendar day. This is not part of
/// [`DashboardSummary`]; it is built on demand by `get_day_usage_detail`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DayUsageDetail {
    /// Local calendar date in `YYYY-MM-DD` format.
    pub date: String,
    /// Always 24 entries, hour 0..=23, all models combined.
    pub hours: Vec<HourlyUsage>,
    /// Models active that day, sorted by total tokens desc, then model asc.
    pub models: Vec<ModelHourlyUsage>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BalanceSnapshot {
    pub is_available: bool,
    pub total_balance: String,
    pub currency: String,
    pub granted_balance: Option<String>,
    pub topped_up_balance: Option<String>,
    pub peak_balance: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EngineProxyStatus {
    pub engine: String,
    pub enabled: bool,
    pub running: bool,
    pub bind_address: String,
    pub upstream_url: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProxyStatus {
    /// True when at least one enabled engine proxy is bound and serving.
    pub running: bool,
    pub enabled_count: u32,
    pub running_count: u32,
    /// Primary active bind address (first running, else first enabled, else Ollama's).
    pub bind_address: String,
    /// Primary active upstream URL.
    pub upstream_url: String,
    /// First bind error across enabled engines, if any enabled engine failed to bind.
    pub error: Option<String>,
    /// Ordered per-engine statuses: `[ollama, radiance, llamacpp, vllm, strata, magnitude, moltra]`.
    pub engines: Vec<EngineProxyStatus>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekSyncStatus {
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekStatus {
    pub has_api_key: bool,
    pub key_source: Option<String>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
    pub balances: Vec<BalanceSnapshot>,
    pub poll_interval_secs: u64,
}

/// One OpenRouter poll result: account credits (Management keys), the API
/// key's spending limit, and per-period usage. All USD amounts are optional
/// because the two OpenRouter endpoints (`/key`, `/credits`) succeed
/// independently and several fields are absent for Standard API keys.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterSnapshot {
    pub is_available: bool,
    pub currency: String,
    /// `"management"` | `"standard"`.
    pub key_type: String,
    /// `"Management"` | `"Pay-as-you-go"` | `"Free"`, when OpenRouter reports
    /// enough to classify the account.
    pub plan_label: Option<String>,
    /// True when `/credits` answered successfully (Management keys and keys
    /// with the credits scope; Standard API keys get HTTP 403).
    pub has_credits_access: bool,
    pub remaining_credits_usd: Option<f64>,
    pub total_credits_usd: Option<f64>,
    pub total_usage_usd: Option<f64>,
    pub key_limit_usd: Option<f64>,
    pub key_limit_used_usd: Option<f64>,
    pub key_limit_remaining_usd: Option<f64>,
    /// `"daily"` | `"weekly"` | `"monthly"`, or `None` for a lifetime cap.
    pub key_limit_reset: Option<String>,
    pub include_byok_in_limit: Option<bool>,
    pub usage_daily_usd: Option<f64>,
    pub usage_weekly_usd: Option<f64>,
    pub usage_monthly_usd: Option<f64>,
    pub usage_all_time_usd: Option<f64>,
    pub byok_usage_daily_usd: Option<f64>,
    pub byok_usage_weekly_usd: Option<f64>,
    pub byok_usage_monthly_usd: Option<f64>,
    pub byok_usage_all_time_usd: Option<f64>,
    pub sampled_at: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterSyncStatus {
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterStatus {
    pub has_api_key: bool,
    pub key_source: Option<String>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
    pub latest: Option<OpenRouterSnapshot>,
    pub poll_interval_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardSummary {
    /// Monotonic; increments on every rebuild. The UI uses it to discard stale
    /// events that arrive out of order.
    pub revision: u64,
    pub generated_at: i64,
    /// Always [`SNAPSHOT_RANGE_DAYS`]. There is no per-window range parameter.
    pub range_days: u32,
    pub totals: Totals,
    pub streak_days: u32,
    pub models: Vec<ModelUsage>,
    /// Covers the last 365 local days so the heatmap is stable.
    pub daily: Vec<DailyUsage>,
    pub recent: Vec<OllamaLog>,
    pub latest_balance: Option<BalanceSnapshot>,
    pub deepseek_configured: bool,
    pub claude: Option<ClaudeSnapshot>,
    pub codex: Option<CodexSnapshot>,
    /// GitHub Copilot local usage + quota limits. `None` while Copilot
    /// tracking is disabled or no Copilot sources have been detected yet.
    pub copilot: Option<CopilotSnapshot>,
    /// Antigravity local usage + quota limits. `None` while Antigravity
    /// tracking is disabled or no Antigravity sources have been detected yet.
    pub antigravity: Option<AntigravitySnapshot>,
    /// Gemini CLI local usage + quota limits. `None` while Gemini tracking is
    /// disabled or no Gemini sources have been detected yet.
    pub gemini: Option<GeminiSnapshot>,
    /// OpenCode local usage + OpenCode Go quota limits. `None` while OpenCode
    /// tracking is disabled or no OpenCode sources have been detected yet.
    pub opencode: Option<OpenCodeSnapshot>,
    /// OpenCode Zen pay-as-you-go credit balance for the shared `BalanceChart`.
    /// Sampled from the Console billing API with the local OpenCode OAuth
    /// token (or an optional stored Console cookie). `$0.00` is a valid
    /// balance and is always recorded.
    pub opencode_credits: Option<OpenCodeCreditSnapshot>,
    /// True when an OpenCode credit source is active (local OAuth token or a
    /// stored Console cookie). Drives the top-right balance tabs.
    pub opencode_billing_configured: bool,
    /// Copilot credit balance for the shared `BalanceChart`. Populated from
    /// the Fine-Grained PAT billing API, or projected from quota counts as a
    /// `quota_estimate` when only GitHub Sign-In is configured.
    pub copilot_credits: Option<CopilotCreditSnapshot>,
    /// True when a Copilot credit source is active (billing PAT configured or
    /// a quota estimate is available). Drives the top-right balance tabs.
    pub copilot_billing_configured: bool,
    /// True when a Fine-Grained billing PAT is stored. The credit balance is
    /// accurate from GitHub sign-in alone; the PAT only adds billing detail
    /// (included-plan discounts and paid overage).
    pub copilot_billing_pat_configured: bool,
    /// OpenRouter pay-as-you-go credits, key limits, and spend for the shared
    /// `BalanceChart`. Sampled from the `/key` and `/credits` endpoints with
    /// the stored API key. `$0.00` is a valid balance and is always recorded.
    pub openrouter: Option<OpenRouterSnapshot>,
    /// True when an OpenRouter API key is configured. Drives the top-right
    /// balance tabs.
    pub openrouter_configured: bool,
    /// Mistral Vibe local usage + Vibe/API quota limits. `None` while Mistral
    /// tracking is disabled or no Mistral sources have been detected yet.
    pub mistral: Option<MistralSnapshot>,
    /// Combined Mistral balance (plan, included budgets, wallet credits, org
    /// spending cap) for the shared `BalanceChart`. `$0.00` is a valid balance
    /// and is always recorded.
    pub mistral_balance: Option<MistralBalanceSnapshot>,
    /// True when a Mistral credential is configured (Standard API key, Admin
    /// API key, or Admin web cookie). Drives the top-right balance tabs.
    pub mistral_billing_configured: bool,
    /// Bundled UI typeface chosen in Settings (`inter` by default).
    pub ui_font: String,
    pub proxy: ProxyStatus,
}

/// The dashboard range is owned by the core. Windows no longer pass their own
/// window size; they all render the same fixed-range snapshot.
pub const SNAPSHOT_RANGE_DAYS: u32 = 30;

/// Result of a unified manual refresh. The snapshot is always valid; a
/// DeepSeek failure is reported alongside it as a non-fatal error.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshResult {
    pub snapshot: DashboardSummary,
    /// Non-fatal DeepSeek failure. The snapshot is still valid.
    pub deepseek_error: Option<String>,
    /// Non-fatal Copilot billing (Fine-Grained PAT) failure. The snapshot is
    /// still valid.
    pub copilot_billing_error: Option<String>,
    /// Non-fatal OpenCode Go limits poller failure. The snapshot is still valid.
    pub opencode_error: Option<String>,
    /// Non-fatal OpenCode Zen billing failure. The snapshot is still valid.
    pub opencode_billing_error: Option<String>,
    /// Non-fatal OpenRouter credits/limits failure. The snapshot is still
    /// valid.
    pub openrouter_error: Option<String>,
    /// Non-fatal Mistral billing/limits failure. The snapshot is still valid.
    pub mistral_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearDataResult {
    pub ollama_logs: usize,
    pub deepseek_balances: usize,
    pub claude_turns: usize,
    pub claude_limit_samples: usize,
    pub codex_turns: usize,
    pub codex_limit_samples: usize,
    pub copilot_turns: usize,
    pub copilot_limit_samples: usize,
    pub copilot_credit_balances: usize,
    pub opencode_turns: usize,
    pub opencode_limit_samples: usize,
    pub opencode_credit_balances: usize,
    pub openrouter_balances: usize,
    pub mistral_turns: usize,
    pub mistral_limit_samples: usize,
    pub mistral_balances: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum RequestSource {
    #[default]
    Ollama,
    Claude,
    Codex,
    Copilot,
    OpenCode,
}

/// The period a request-history export covers. `Date`, `Week`, and `Month`
/// each require a `YYYY-MM-DD` local anchor; `Week` is Sunday-start and
/// `Month` is a calendar month. `All` is unbounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RequestPeriod {
    All,
    Date,
    Week,
    Month,
}

/// Request-history export filters as sent from the UI. `models` and
/// `endpoints` are empty for "all"; an all-selected list is normalized to
/// empty by the caller before invoking the backend.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestFilters {
    #[serde(default)]
    pub source: RequestSource,
    pub period: RequestPeriod,
    /// `YYYY-MM-DD` local anchor. Required for Date/Week/Month; ignored for All.
    pub date: Option<String>,
    #[serde(default)]
    pub engines: Vec<String>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub endpoints: Vec<String>,
}

/// Distinct engines, models, and endpoints available as export filter options.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestFilterOptions {
    pub engines: Vec<String>,
    pub models: Vec<String>,
    pub endpoints: Vec<String>,
}

/// Live match count for the export dialog, with the resolved half-open window.
/// `since` and `until` are `None` for All time so the bounds serialize safely
/// to JavaScript (avoiding `i64::MAX`, which exceeds `Number.MAX_SAFE_INTEGER`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestCount {
    pub count: i64,
    /// None for All time.
    pub since: Option<i64>,
    /// None for All time.
    pub until: Option<i64>,
}

/// Result of writing a request-history CSV export.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestExportResult {
    pub path: String,
    pub file_name: String,
    pub rows: i64,
    pub since: Option<i64>,
    pub until: Option<i64>,
}

/// Deserialized DeepSeek balance API response.
#[derive(Debug, Deserialize)]
pub struct DeepSeekBalanceResponse {
    pub is_available: bool,
    #[serde(default)]
    pub balance_infos: Vec<DeepSeekBalanceInfo>,
}

#[derive(Debug, Deserialize)]
pub struct DeepSeekBalanceInfo {
    pub currency: String,
    pub total_balance: String,
    #[serde(default)]
    pub granted_balance: Option<String>,
    #[serde(default)]
    pub topped_up_balance: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalogEntry {
    pub model: String,
    pub engine: String,
    pub requests_total: i64,
    pub tokens_total: i64,
    pub requests_recent: i64,
    pub tokens_recent: i64,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelMutationResult {
    /// Rows deleted or relabeled.
    pub rows_affected: usize,
    /// Effective source models after validation and deduplication.
    pub models: Vec<ModelRef>,
    /// `Some(target)` for a merge, `None` for a delete.
    pub target: Option<ModelRef>,
}

// ============================================================================
// Claude DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSnapshot {
    pub detected: bool,
    pub enabled: bool,
    pub plan: Option<String>,
    pub limits: ClaudeLimits,
    pub today: ClaudeUsageTotals,
    pub sync: ClaudeSync,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeLimits {
    /// `"exact"` | `"estimated"` | `"local_only"`
    pub source: String,
    /// `"ok"` | `"stale"` | `"token_expired"` | `"api_key_session"` | `"rate_limited"` | `"not_configured"`
    pub status: String,
    pub five_hour: Option<ClaudeLimitWindow>,
    pub seven_day: Option<ClaudeLimitWindow>,
    pub updated_at: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitWindow {
    pub used_percent: f64,
    pub resets_at: i64,
    pub window_secs: i64,
    pub remaining_secs: i64,
    pub safe_pace_per_day: Option<f64>,
    pub current_pace_per_day: Option<f64>,
    pub forecast_secs: Option<i64>,
    /// `"ok"` | `"limitReached"` | `"resetPending"`
    pub state: String,
}

pub type ClaudeLimitWindow = LimitWindow;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeUsageTotals {
    pub total_tokens: i64,
    pub new_input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub unpriced_tokens: i64,
    pub turns: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSync {
    pub last_scan_at: Option<i64>,
    pub indexing: bool,
    pub files_pending: i64,
    pub parse_errors: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeUsageBucket {
    pub start: i64,
    pub label: String,
    pub total_tokens: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeUsageRange {
    pub since: i64,
    pub until: i64,
    pub bucket: String,
    pub totals: ClaudeUsageTotals,
    pub buckets: Vec<ClaudeUsageBucket>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeDetailRow {
    pub key: String,
    pub label: String,
    pub sublabel: Option<String>,
    pub total_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub turns: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeDetails {
    pub rows: Vec<ClaudeDetailRow>,
    pub session_count: i64,
    pub turns: i64,
    pub tab: String,
    pub since: i64,
    pub until: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeStatus {
    pub detected: bool,
    pub resolved_config_dir: Option<String>,
    pub plan: Option<String>,
    pub credential_source: Option<String>,
    pub limits_enabled: bool,
    pub status: String,
    pub five_hour: Option<ClaudeLimitWindow>,
    pub seven_day: Option<ClaudeLimitWindow>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
    pub token_expires_at: Option<i64>,
}

// Internal DB/worker structs for Claude

#[derive(Debug, Clone)]
pub struct ClaudeTurnInsert {
    pub dedup_key: String,
    pub message_id: Option<String>,
    pub request_id: Option<String>,
    pub session_id: String,
    pub project_key: String,
    pub project_path: Option<String>,
    pub project_label: Option<String>,
    pub model: String,
    pub created_at: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_creation_1h_tokens: i64,
    pub is_sidechain: bool,
    pub agent_type: Option<String>,
    pub cost_usd: f64,
    pub priced: bool,
    pub pricing_version: i64,
    pub source_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ClaudeFileState {
    pub path: String,
    pub size: i64,
    pub mtime: i64,
    pub offset: i64,
    pub last_scanned_at: i64,
    pub parse_errors: i64,
    pub missing_since: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ClaudeLimitWindowStored {
    pub window_kind: String,
    pub used_percent: f64,
    pub resets_at: Option<i64>,
    pub source: String,
    pub status: String,
    pub plan_label: Option<String>,
    pub sampled_at: i64,
}

#[derive(Debug, Clone)]
pub struct ClaudeLimitsStored {
    pub five_hour: Option<ClaudeLimitWindowStored>,
    pub seven_day: Option<ClaudeLimitWindowStored>,
    pub plan_label: Option<String>,
    pub credential_source: Option<String>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
}

// ============================================================================
// Codex DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexSnapshot {
    pub detected: bool,
    pub enabled: bool,
    pub plan: Option<String>,
    pub limits: CodexLimits,
    pub today: CodexUsageTotals,
    pub sync: ClaudeSync,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexNamedWindow {
    pub id: String,
    /// `"session"` | `"daily"` | `"weekly"` | `"monthly"`
    pub kind: String,
    pub label: String,
    pub is_additional: bool,
    pub window: LimitWindow,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexResetCredits {
    pub available_count: i64,
    pub next_expires_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexLimits {
    /// `"exact"` | `"estimated"` | `"local_only"`
    pub source: String,
    /// `"ok"` | `"stale"` | `"token_expired"` | `"api_key_session"` | `"rate_limited"` | `"not_configured"`
    pub status: String,
    pub windows: Vec<CodexNamedWindow>,
    pub reset_credits: Option<CodexResetCredits>,
    pub updated_at: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexUsageTotals {
    pub total_tokens: i64,
    pub new_input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub unpriced_tokens: i64,
    pub turns: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexUsageRange {
    pub since: i64,
    pub until: i64,
    pub bucket: String,
    pub totals: CodexUsageTotals,
    pub buckets: Vec<ClaudeUsageBucket>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexDetailRow {
    pub key: String,
    pub label: String,
    pub sublabel: Option<String>,
    pub total_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub turns: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexDetails {
    pub rows: Vec<CodexDetailRow>,
    pub session_count: i64,
    pub turns: i64,
    pub tab: String,
    pub since: i64,
    pub until: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexStatus {
    pub detected: bool,
    pub resolved_config_dir: Option<String>,
    pub plan: Option<String>,
    pub credential_source: Option<String>,
    pub limits_enabled: bool,
    pub status: String,
    pub windows: Vec<CodexNamedWindow>,
    pub reset_credits: Option<CodexResetCredits>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
    pub token_expires_at: Option<i64>,
}

// Internal DB/worker structs for Codex

#[derive(Debug, Clone)]
pub struct CodexTurnInsert {
    pub dedup_key: String,
    pub session_id: String,
    pub project_key: String,
    pub project_path: Option<String>,
    pub project_label: Option<String>,
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub created_at: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub reasoning_tokens: i64,
    pub is_subagent: bool,
    pub cost_usd: f64,
    pub priced: bool,
    pub pricing_version: i64,
    pub source_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CodexFileState {
    pub path: String,
    pub size: i64,
    pub mtime: i64,
    pub offset: i64,
    pub session_id: Option<String>,
    pub current_model: Option<String>,
    pub current_cwd: Option<String>,
    pub current_effort: Option<String>,
    pub last_cum_input: i64,
    pub last_cum_cached: i64,
    pub last_cum_output: i64,
    pub last_cum_reasoning: i64,
    pub last_cum_total: i64,
    pub last_scanned_at: i64,
    pub parse_errors: i64,
    pub missing_since: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct CodexLimitWindowStored {
    pub window_id: String,
    pub window_kind: String,
    pub label: String,
    pub limit_id: String,
    pub is_additional: bool,
    pub sort_order: i64,
    pub window_secs: i64,
    pub used_percent: f64,
    pub resets_at: Option<i64>,
    pub source: String,
    pub status: String,
    pub sampled_at: i64,
}

#[derive(Debug, Clone)]
pub struct CodexLimitsStored {
    pub windows: Vec<CodexLimitWindowStored>,
    pub plan_label: Option<String>,
    pub credential_source: Option<String>,
    pub reset_credits_count: Option<i64>,
    pub reset_credits_expires_at: Option<i64>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
}

// ============================================================================
// GitHub Copilot DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotSnapshot {
    pub detected: bool,
    pub enabled: bool,
    pub plan: Option<String>,
    pub account_login: Option<String>,
    /// Enterprise host when one is configured; `None`/`Some("github.com")`
    /// for personal accounts.
    pub enterprise_host: Option<String>,
    pub limits: CopilotLimits,
    pub today: CopilotUsageTotals,
    pub sync: ClaudeSync,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotLimits {
    /// `"exact"` (quota poller) | `"local_only"` | `"not_configured"`
    pub source: String,
    /// `"ok"` | `"stale"` | `"token_expired"` | `"rate_limited"` |
    /// `"not_configured"` | `"auth_not_found"`
    pub status: String,
    pub windows: Vec<CopilotNamedWindow>,
    /// `quota_reset_date` from `/copilot_internal/user` (epoch seconds).
    pub reset_date: Option<i64>,
    pub token_based_billing: bool,
    pub updated_at: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotNamedWindow {
    /// Stable quota key, e.g. `premium_interactions`, `chat`, or any dynamic
    /// quota key reported by the API.
    pub id: String,
    /// `"premium"` | `"chat"` | `"custom"`
    pub kind: String,
    pub label: String,
    pub window: LimitWindow,
    pub entitlement: Option<i64>,
    pub remaining: Option<i64>,
    pub unlimited: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotUsageTotals {
    pub total_tokens: i64,
    pub new_input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub unpriced_tokens: i64,
    pub turns: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotUsageRange {
    pub since: i64,
    pub until: i64,
    pub bucket: String,
    pub totals: CopilotUsageTotals,
    pub buckets: Vec<ClaudeUsageBucket>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotDetailRow {
    pub key: String,
    pub label: String,
    pub sublabel: Option<String>,
    /// Origin of the underlying turns: `vscode`, `vscode-insiders`,
    /// `vscodium`, `cli-state`, `cli-store`, `desktop`, `otel`.
    pub source_kind: Option<String>,
    pub total_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub turns: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotDetails {
    pub rows: Vec<CopilotDetailRow>,
    pub session_count: i64,
    pub turns: i64,
    pub tab: String,
    pub since: i64,
    pub until: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotStatus {
    pub detected: bool,
    pub enabled: bool,
    /// VS Code family installations found on disk (e.g. `"vscode"`,
    /// `"vscode-insiders"`, `"vscodium"`).
    pub ide_sources_found: Vec<String>,
    pub cli_found: bool,
    /// `"keychain_oauth"` | `"local_copilot"` | `"gh_cli"` | `"environment"` | `"none"`
    pub auth_source: String,
    pub account_login: Option<String>,
    pub enterprise_host: Option<String>,
    pub plan: Option<String>,
    pub limits_status: String,
    pub windows: Vec<CopilotNamedWindow>,
    pub reset_date: Option<i64>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
    pub resolved_config_dir: Option<String>,
    pub resolved_otel_dir: Option<String>,
}

/// Device Flow prompt shown while the user completes GitHub sign-in in the
/// browser. Contains no secret material — only the one-time user code.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotDeviceLoginPrompt {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: i64,
    pub interval: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotDeviceLoginState {
    /// `"idle"` | `"waiting"` | `"pending"` | `"slow_down"` | `"success"` |
    /// `"error"` | `"expired"` | `"cancelled"`
    pub status: String,
    pub prompt: Option<CopilotDeviceLoginPrompt>,
    pub account_login: Option<String>,
    pub error: Option<String>,
}

/// Credit balance for the shared `BalanceChart`. `source` distinguishes exact
/// billing-API data (Fine-Grained PAT) from the `quota_estimate` projected
/// from `/copilot_internal/user` quota counts when no PAT is configured.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotCreditSnapshot {
    pub is_available: bool,
    /// `"billing_api"` | `"quota_estimate"`
    pub source: String,
    /// `"personal"` or `"org:<org_name>"`
    pub scope: String,
    pub currency: String,
    pub remaining_balance_usd: f64,
    /// Total monthly pool: included plan allowance + configured/org budget.
    pub pool_usd: f64,
    pub gross_used_usd: f64,
    pub included_discount_usd: f64,
    pub net_overage_usd: f64,
    /// Included plan allowance still unused (`pool - gross` clamped to the
    /// included portion).
    pub included_left_usd: f64,
    /// Month-to-date AI credits (`1 credit = $0.01`) when the billing API
    /// reports them.
    pub gross_ai_credits: Option<f64>,
    pub monthly_budget_usd: Option<f64>,
    /// `YYYY-MM` billing period.
    pub period_key: String,
    pub sampled_at: i64,
    pub plan_label: Option<String>,
    pub reset_date: Option<i64>,
    pub token_based_billing: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotBillingStatus {
    /// A Fine-Grained PAT is stored in the OS keychain for the active host.
    pub configured: bool,
    /// `"personal"` | `"organization"`
    pub scope: String,
    pub org: Option<String>,
    /// The last billing poll succeeded.
    pub is_available: bool,
    pub credit: Option<CopilotCreditSnapshot>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
    /// `"ai_credits"` | `"premium_requests"` | `"mixed"`
    pub detected_sku: Option<String>,
    pub poll_interval_secs: u64,
    pub monthly_budget_usd: Option<f64>,
}

// Internal DB/worker structs for Copilot

#[derive(Debug, Clone)]
pub struct CopilotTurnInsert {
    pub dedup_key: String,
    pub source_kind: String,
    pub session_id: String,
    pub project_key: String,
    pub project_path: Option<String>,
    pub project_label: Option<String>,
    pub model: String,
    pub created_at: i64,
    pub created_at_ms: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub duration_ms: Option<i64>,
    pub cost_usd: f64,
    pub premium_multiplier: Option<f64>,
    pub priced: bool,
    pub pricing_version: i64,
    pub source_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CopilotFileState {
    pub path: String,
    pub source_kind: String,
    pub size: i64,
    pub mtime: i64,
    pub offset: i64,
    pub state_json: Option<String>,
    pub last_scanned_at: i64,
    pub parse_errors: i64,
    pub missing_since: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct CopilotLimitWindowStored {
    pub window_id: String,
    pub window_kind: String,
    pub label: String,
    pub sort_order: i64,
    pub window_secs: i64,
    pub used_percent: f64,
    pub entitlement: Option<i64>,
    pub remaining: Option<i64>,
    pub unlimited: bool,
    pub resets_at: Option<i64>,
    pub source: String,
    pub status: String,
    pub sampled_at: i64,
}

#[derive(Debug, Clone)]
pub struct CopilotLimitsStored {
    pub windows: Vec<CopilotLimitWindowStored>,
    pub plan_label: Option<String>,
    pub account_login: Option<String>,
    pub enterprise_host: Option<String>,
    pub token_based_billing: bool,
    pub credential_source: Option<String>,
    pub reset_date: Option<i64>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
}

/// One persisted Copilot credit-balance sample for the shared `BalanceChart`.
/// USD amounts are stored as formatted decimal strings so the exact
/// billing-API values survive a SQLite round-trip without float drift.
#[derive(Debug, Clone, Default)]
pub struct CopilotCreditBalanceInsert {
    pub is_available: bool,
    /// `"billing_api"` | `"quota_estimate"`
    pub source: String,
    /// `"personal"` or `"org:<org_name>"`
    pub scope: String,
    pub currency: String,
    pub remaining_balance: String,
    pub gross_used_usd: String,
    pub included_discount_usd: String,
    pub net_overage_usd: String,
    pub gross_ai_credits: Option<f64>,
    pub monthly_budget_usd: Option<String>,
    /// `YYYY-MM` billing period.
    pub period_key: String,
    pub sample_at: i64,
}

/// Row view of a persisted Copilot credit-balance sample.
#[derive(Debug, Clone, Default)]
pub struct CopilotCreditBalanceRow {
    pub is_available: bool,
    pub source: String,
    pub scope: String,
    pub currency: String,
    pub remaining_balance: String,
    pub gross_used_usd: String,
    pub included_discount_usd: String,
    pub net_overage_usd: String,
    pub gross_ai_credits: Option<f64>,
    pub monthly_budget_usd: Option<String>,
    pub period_key: String,
    pub sample_at: i64,
}

/// Billing poller sync state (single row, `id = 1`).
#[derive(Debug, Clone, Default)]
pub struct CopilotBillingSync {
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
    /// `"ai_credits"` | `"premium_requests"` | `"mixed"`
    pub detected_sku: Option<String>,
}

// ============================================================================
// Antigravity DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravitySnapshot {
    pub detected: bool,
    pub enabled: bool,
    pub plan: Option<String>,
    pub account_email: Option<String>,
    pub limits: AntigravityLimits,
    pub today: AntigravityUsageTotals,
    pub sync: ClaudeSync,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityLimits {
    /// `"exact"` (quota poller) | `"local_only"` | `"not_configured"`
    pub source: String,
    /// `"ok"` | `"stale"` | `"token_expired"` | `"rate_limited"` |
    /// `"not_configured"`
    pub status: String,
    pub windows: Vec<AntigravityNamedWindow>,
    pub updated_at: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityNamedWindow {
    /// Stable quota key from the RPC/CLI/OAuth payload (e.g. a model group id).
    pub id: String,
    /// `"session"` | `"weekly"` | `"custom"`
    pub kind: String,
    pub label: String,
    pub window: LimitWindow,
    /// Whether the provider asks for this bucket to be rendered as a meter.
    pub show_meter: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityUsageTotals {
    pub total_tokens: i64,
    pub new_input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub unpriced_tokens: i64,
    pub turns: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityUsageRange {
    pub since: i64,
    pub until: i64,
    pub bucket: String,
    pub totals: AntigravityUsageTotals,
    pub buckets: Vec<ClaudeUsageBucket>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityDetailRow {
    pub key: String,
    pub label: String,
    pub sublabel: Option<String>,
    /// Origin of the underlying turns: `cli`, `app`, `ide`, `vscode`, `custom`.
    pub source_kind: Option<String>,
    pub total_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub turns: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityDetails {
    pub rows: Vec<AntigravityDetailRow>,
    pub session_count: i64,
    pub turns: i64,
    pub tab: String,
    pub since: i64,
    pub until: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityStatus {
    pub detected: bool,
    pub enabled: bool,
    /// A local Antigravity app/IDE process or a conversation store was found.
    pub sources_found: bool,
    /// The `agy` CLI was located on PATH (or a known install directory).
    pub cli_found: bool,
    /// `"rpc"` | `"cli"` | `"keychain_oauth"` | `"shared_session"` | `"none"`
    pub auth_source: String,
    pub account_email: Option<String>,
    pub plan: Option<String>,
    pub limits_status: String,
    pub windows: Vec<AntigravityNamedWindow>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
    pub resolved_config_dir: Option<String>,
    /// A TokenFlow-managed Google OAuth credential is stored in the keychain.
    pub signed_in: bool,
}

/// Progress of the optional "Sign in with Google" PKCE loopback flow.
/// Contains no secret material.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoogleLoginState {
    /// `"idle"` | `"waiting_for_browser"` | `"exchanging"` | `"succeeded"` |
    /// `"cancelled"` | `"failed"`
    pub status: String,
    pub error: Option<String>,
    pub account_email: Option<String>,
}

// Internal DB/worker structs for Antigravity

#[derive(Debug, Clone)]
pub struct AntigravityTurnInsert {
    pub dedup_key: String,
    pub source_kind: String,
    pub session_id: String,
    pub project_key: String,
    pub project_path: Option<String>,
    pub project_label: Option<String>,
    pub model: String,
    pub created_at: i64,
    pub created_at_ms: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub cost_usd: f64,
    pub priced: bool,
    pub pricing_version: i64,
    pub source_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AntigravityFileState {
    pub path: String,
    pub source_kind: String,
    pub size: i64,
    pub mtime: i64,
    pub wal_size: i64,
    pub wal_mtime: i64,
    /// Highest `gen_metadata.idx` already ingested (`-1` when never parsed).
    pub last_gen_idx: i64,
    pub state_json: Option<String>,
    pub last_scanned_at: i64,
    pub parse_errors: i64,
    pub missing_since: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct AntigravityLimitWindowStored {
    pub window_id: String,
    pub window_kind: String,
    pub group_name: Option<String>,
    pub label: String,
    pub sort_order: i64,
    pub window_secs: i64,
    pub used_percent: f64,
    pub resets_at: Option<i64>,
    pub reset_description: Option<String>,
    pub show_meter: bool,
    pub source: String,
    pub status: String,
    pub sampled_at: i64,
}

#[derive(Debug, Clone)]
pub struct AntigravityLimitsStored {
    pub windows: Vec<AntigravityLimitWindowStored>,
    pub plan_label: Option<String>,
    pub account_email: Option<String>,
    pub credential_source: Option<String>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
}

// ============================================================================
// Gemini DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiSnapshot {
    pub detected: bool,
    pub enabled: bool,
    pub plan: Option<String>,
    pub account_email: Option<String>,
    pub limits: GeminiLimits,
    pub today: GeminiUsageTotals,
    pub sync: ClaudeSync,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiLimits {
    /// `"exact"` (quota poller) | `"local_only"` | `"not_configured"`
    pub source: String,
    /// `"ok"` | `"stale"` | `"token_expired"` | `"rate_limited"` |
    /// `"not_configured"`
    pub status: String,
    pub windows: Vec<GeminiNamedWindow>,
    pub updated_at: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiNamedWindow {
    /// Stable quota key from the Cloud Code Assist payload.
    pub id: String,
    /// `"session"` | `"weekly"` | `"custom"`
    pub kind: String,
    pub label: String,
    pub window: LimitWindow,
    pub show_meter: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiUsageTotals {
    pub total_tokens: i64,
    pub new_input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub unpriced_tokens: i64,
    pub turns: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiUsageRange {
    pub since: i64,
    pub until: i64,
    pub bucket: String,
    pub totals: GeminiUsageTotals,
    pub buckets: Vec<ClaudeUsageBucket>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiDetailRow {
    pub key: String,
    pub label: String,
    pub sublabel: Option<String>,
    /// Origin of the underlying turns: `cli-json` or `cli-jsonl`.
    pub source_kind: Option<String>,
    pub total_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub turns: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiDetails {
    pub rows: Vec<GeminiDetailRow>,
    pub session_count: i64,
    pub turns: i64,
    pub tab: String,
    pub since: i64,
    pub until: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiStatus {
    pub detected: bool,
    pub enabled: bool,
    /// `~/.gemini/tmp` chat files were found.
    pub sources_found: bool,
    /// `${GEMINI_CLI_HOME:-~/.gemini}/oauth_creds.json` exists.
    pub local_creds_found: bool,
    /// `"local_creds"` | `"keychain_oauth"` | `"shared_session"` | `"none"`
    pub auth_source: String,
    pub account_email: Option<String>,
    pub plan: Option<String>,
    pub limits_status: String,
    pub windows: Vec<GeminiNamedWindow>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
    pub resolved_config_dir: Option<String>,
    /// A TokenFlow-managed Google OAuth credential is stored in the keychain.
    pub signed_in: bool,
}

// Internal DB/worker structs for Gemini

#[derive(Debug, Clone)]
pub struct GeminiTurnInsert {
    pub dedup_key: String,
    pub source_kind: String,
    pub session_id: String,
    pub project_key: String,
    pub project_path: Option<String>,
    pub project_label: Option<String>,
    pub model: String,
    pub created_at: i64,
    pub created_at_ms: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub cost_usd: f64,
    pub priced: bool,
    pub pricing_version: i64,
    pub source_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct GeminiFileState {
    pub path: String,
    pub source_kind: String,
    pub size: i64,
    pub mtime: i64,
    pub offset: i64,
    pub state_json: Option<String>,
    pub last_scanned_at: i64,
    pub parse_errors: i64,
    pub missing_since: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct GeminiLimitWindowStored {
    pub window_id: String,
    pub window_kind: String,
    pub group_name: Option<String>,
    pub label: String,
    pub sort_order: i64,
    pub window_secs: i64,
    pub used_percent: f64,
    pub resets_at: Option<i64>,
    pub reset_description: Option<String>,
    pub show_meter: bool,
    pub source: String,
    pub status: String,
    pub sampled_at: i64,
}

#[derive(Debug, Clone)]
pub struct GeminiLimitsStored {
    pub windows: Vec<GeminiLimitWindowStored>,
    pub plan_label: Option<String>,
    pub account_email: Option<String>,
    pub credential_source: Option<String>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
}

// ============================================================================
// OpenCode DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeSnapshot {
    pub detected: bool,
    pub enabled: bool,
    /// `"Go"` when an active OpenCode Go subscription is detected, `"Zen"`
    /// when the account is pay-as-you-go only.
    pub plan: Option<String>,
    pub account_email: Option<String>,
    pub org_name: Option<String>,
    pub limits: OpenCodeLimits,
    pub today: OpenCodeUsageTotals,
    pub sync: ClaudeSync,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeLimits {
    /// `"zen_api"` (quota poller) | `"local_only"` | `"not_configured"`
    pub source: String,
    /// `"ok"` | `"stale"` | `"token_expired"` | `"rate_limited"` |
    /// `"unavailable"` | `"not_configured"`
    pub status: String,
    /// False when the account has no active OpenCode Go subscription
    /// (`403 EntitlementError` / Console `null`). A valid state, not an error.
    pub has_go_plan: bool,
    pub windows: Vec<OpenCodeNamedWindow>,
    pub updated_at: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeNamedWindow {
    /// Stable quota key: `five_hour` | `weekly` | `monthly`.
    pub id: String,
    /// `"five_hour"` | `"weekly"` | `"monthly"`
    pub kind: String,
    pub label: String,
    pub window: LimitWindow,
    /// Whether the provider asks for this bucket to be rendered as a meter.
    pub show_meter: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeUsageTotals {
    pub total_tokens: i64,
    pub new_input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub unpriced_tokens: i64,
    pub turns: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeUsageRange {
    pub since: i64,
    pub until: i64,
    pub bucket: String,
    pub totals: OpenCodeUsageTotals,
    pub buckets: Vec<ClaudeUsageBucket>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeDetailRow {
    pub key: String,
    pub label: String,
    pub sublabel: Option<String>,
    /// Origin of the underlying turns: `v2` or `v1`.
    pub source_kind: Option<String>,
    pub total_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub turns: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeDetails {
    pub rows: Vec<OpenCodeDetailRow>,
    pub session_count: i64,
    pub turns: i64,
    pub tab: String,
    pub since: i64,
    pub until: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeStatus {
    pub detected: bool,
    pub enabled: bool,
    /// A local `opencode.db` (or `opencode-local.db`) store was found.
    pub db_found: bool,
    /// `"oauth"` | `"go_key"` | `"cookie"` | `"none"`
    pub credential_source: String,
    pub account_email: Option<String>,
    pub org_id: Option<String>,
    pub org_name: Option<String>,
    pub has_go_plan: bool,
    pub plan_label: Option<String>,
    pub limits_status: String,
    pub windows: Vec<OpenCodeNamedWindow>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
    pub resolved_data_dir: Option<String>,
    /// A TokenFlow-managed OpenCode Go API key is stored in the keychain.
    pub go_api_key_configured: bool,
    /// A TokenFlow-managed OpenCode Console cookie is stored in the keychain.
    pub console_cookie_configured: bool,
    /// Zen billing sync state from `opencode_billing_sync`.
    pub billing_last_success_at: Option<i64>,
    pub billing_last_error: Option<String>,
    pub billing_last_error_at: Option<i64>,
}

/// Zen pay-as-you-go credit balance for the shared `BalanceChart`.
/// `source` distinguishes the local OAuth Bearer token from the optional
/// stored Console cookie. `$0.00` and negative balances are always valid.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeCreditSnapshot {
    pub is_available: bool,
    /// `"oauth"` | `"go_key"` | `"cookie"`
    pub source: String,
    /// `"prepaid"`
    pub billing_mode: String,
    /// `"pay-as-you-go"`
    pub mode: String,
    pub org_id: Option<String>,
    pub org_name: Option<String>,
    pub currency: String,
    pub balance_usd: f64,
    pub credit_limit_usd: Option<f64>,
    pub available_usd: Option<f64>,
    pub sampled_at: i64,
    /// Highest balance since the most recent top-up (balance-jump detection,
    /// mirroring [`crate::db::compute_last_topup_peak`]). Drives the widget's
    /// consumed-since-last-top-up progress bar. `None` when unknown or zero.
    pub peak_balance: Option<String>,
}

// Internal DB/worker structs for OpenCode

#[derive(Debug, Clone)]
pub struct OpenCodeTurnInsert {
    pub dedup_key: String,
    pub source_kind: String,
    /// Underlying provider recorded by OpenCode (e.g. `opencode`,
    /// `opencode-go`, `anthropic`). Claude Code turns are never inserted.
    pub provider_id: String,
    pub session_id: String,
    pub project_key: String,
    pub project_path: Option<String>,
    pub project_label: Option<String>,
    pub model: String,
    pub created_at: i64,
    pub created_at_ms: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub cost_usd: f64,
    pub priced: bool,
    pub pricing_version: i64,
    pub source_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OpenCodeFileState {
    pub path: String,
    pub source_kind: String,
    pub size: i64,
    pub mtime: i64,
    pub wal_size: i64,
    pub wal_mtime: i64,
    /// Highest `session_message.seq` already ingested (`-1` when never parsed).
    pub last_seq: i64,
    /// Highest `created_at` (ms) already ingested; guards clock-skewed rows.
    pub last_created_ms: i64,
    pub state_json: Option<String>,
    pub last_scanned_at: i64,
    pub parse_errors: i64,
    pub missing_since: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct OpenCodeLimitWindowStored {
    pub window_id: String,
    pub window_kind: String,
    pub label: String,
    pub sort_order: i64,
    pub window_secs: i64,
    pub used_percent: f64,
    pub resets_at: Option<i64>,
    pub reset_description: Option<String>,
    pub show_meter: bool,
    pub source: String,
    pub status: String,
    pub sampled_at: i64,
}

#[derive(Debug, Clone)]
pub struct OpenCodeLimitsStored {
    pub windows: Vec<OpenCodeLimitWindowStored>,
    pub has_go_plan: bool,
    pub plan_label: Option<String>,
    pub account_email: Option<String>,
    pub org_id: Option<String>,
    pub org_name: Option<String>,
    pub credential_source: Option<String>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
}

/// One persisted OpenCode Zen credit-balance sample for the shared
/// `BalanceChart`. USD amounts are stored as formatted decimal strings so the
/// exact billing-API values survive a SQLite round-trip without float drift.
#[derive(Debug, Clone, Default)]
pub struct OpenCodeCreditBalanceInsert {
    pub is_available: bool,
    /// `"oauth"` | `"go_key"` | `"cookie"`
    pub source: String,
    pub billing_mode: String,
    pub mode: String,
    pub org_id: Option<String>,
    pub org_name: Option<String>,
    pub currency: String,
    pub balance_usd: String,
    pub credit_limit_usd: Option<String>,
    pub available_usd: Option<String>,
    pub sample_at: i64,
}

/// Row view of a persisted OpenCode Zen credit-balance sample.
#[derive(Debug, Clone, Default)]
pub struct OpenCodeCreditBalanceRow {
    pub is_available: bool,
    pub source: String,
    pub billing_mode: String,
    pub mode: String,
    pub org_id: Option<String>,
    pub org_name: Option<String>,
    pub currency: String,
    pub balance_usd: String,
    pub credit_limit_usd: Option<String>,
    pub available_usd: Option<String>,
    pub sample_at: i64,
}

/// Billing poller sync state (single row, `id = 1`).
#[derive(Debug, Clone, Default)]
pub struct OpenCodeBillingSync {
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
}

// ============================================================================
// Mistral DTOs
// ============================================================================

/// Mistral Vibe local-usage slice for the Coding Agents tab. Mirrors
/// [`OpenCodeSnapshot`]'s shape: aggregate totals, per-model breakdown, the
/// daily chart, recent sessions, live Vibe/API quota windows, parser sync
/// state, and whether any Mistral credential is configured.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MistralSnapshot {
    pub totals: MistralUsageTotals,
    pub models: Vec<ModelUsage>,
    pub daily: Vec<DailyUsage>,
    pub recent_sessions: Vec<MistralRecentSession>,
    pub limits: MistralLimits,
    pub sync: ClaudeSync,
    /// True when at least one Mistral credential (Standard key, Admin key, or
    /// Admin web cookie) is configured.
    pub configured: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MistralUsageTotals {
    pub total_tokens: i64,
    pub new_input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub unpriced_tokens: i64,
    pub turns: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MistralRecentSession {
    pub session_id: String,
    pub title: Option<String>,
    pub model: String,
    pub project_label: Option<String>,
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MistralLimits {
    /// `"standard_api"` | `"web_cookie"` | `"console_trpc"` |
    /// `"local_only"` | `"not_configured"`
    pub source: String,
    /// `"ok"` | `"stale"` | `"unauthorized"` | `"rate_limited"` |
    /// `"unavailable"` | `"not_configured"`
    pub status: String,
    pub windows: Vec<MistralNamedWindow>,
    pub updated_at: Option<i64>,
    pub error: Option<String>,
    /// Account identity from the latest successful poll (None until the first
    /// successful poll, or when the plan exposes no identity).
    pub account_email: Option<String>,
    pub plan_name: Option<String>,
    pub org_name: Option<String>,
    pub workspace_name: Option<String>,
    /// Raw credential source the latest cycle used:
    /// `"environment"` | `"keychain"` | `"vibe_env"` | `"vibe_keyring"` |
    /// `"vibe_oidc"` | `"cookie"` | `"none"`.
    pub credential_source: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MistralNamedWindow {
    /// Stable quota key: `vibe_5h` | `vibe_week` | `vibe_month` |
    /// `vibe_seat_month` | `api_month`.
    pub id: String,
    /// `"five_hour"` | `"weekly"` | `"monthly"` | `"seat_monthly"`
    pub kind: String,
    pub label: String,
    pub window: LimitWindow,
    /// Whether the provider asks for this bucket to be rendered as a meter.
    pub show_meter: bool,
}

/// Combined Mistral billing/balance sample for the Balance tab and the shared
/// `BalanceChart`. Mirrors the `mistral_balances` table columns one-to-one.
/// `$0.00` and negative balances are valid and always recorded.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MistralBalanceSnapshot {
    pub is_available: bool,
    pub currency: String,
    /// `'FREE'` | `'INDIVIDUAL'` | `'EDU'` | `'TEAM'` | `'Enterprise'`.
    pub plan_name: Option<String>,
    pub enterprise: bool,
    pub payg_enabled: bool,
    pub vibe_payg_enabled: bool,
    /// Auth capabilities active in this sample.
    pub has_standard_access: bool,
    pub has_admin_access: bool,
    pub has_cookie_access: bool,
    /// Standard API / Cookie: Included API monthly budget.
    pub api_budget_initial: Option<f64>,
    pub api_budget_used: Option<f64>,
    pub api_budget_remaining: Option<f64>,
    pub api_budget_used_pct: Option<f64>,
    pub api_budget_resets_at: Option<i64>,
    /// Standard API / Cookie: Included Vibe monthly budget.
    pub vibe_budget_initial: Option<f64>,
    pub vibe_budget_used: Option<f64>,
    pub vibe_budget_remaining: Option<f64>,
    pub vibe_budget_used_pct: Option<f64>,
    pub vibe_budget_resets_at: Option<i64>,
    /// Cookie: Prepaid wallet credit balance.
    pub wallet_credits_remaining: Option<f64>,
    pub wallet_currency: Option<String>,
    /// Admin API: Org PAYG monthly overage spending cap.
    pub admin_cap_limit: Option<f64>,
    pub admin_cap_used: Option<f64>,
    pub admin_cap_no_limit: Option<bool>,
    pub admin_cap_reached: Option<bool>,
    pub admin_cap_currency: Option<String>,
    pub admin_payment_failure: Option<bool>,
    /// Admin API: rate limits and seat summary (serialized JSON for the
    /// details view).
    pub admin_rps: Option<i64>,
    pub admin_rate_limits_json: Option<String>,
    pub admin_seat_summary_json: Option<String>,
    /// Standard + Admin: active spending limits and block status.
    pub spending_limits_json: Option<String>,
    pub api_blocked_reason: Option<String>,
    pub api_blocked_message: Option<String>,
    pub vibe_blocked_reason: Option<String>,
    pub vibe_blocked_message: Option<String>,
    pub sample_at: i64,
}

/// Redacted presence + source for each Mistral credential slot, surfaced by
/// `get_mistral_key_status`. Never contains the secret value itself.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MistralKeyStatus {
    pub standard: MistralKeySlot,
    pub admin: MistralKeySlot,
    pub cookie: MistralKeySlot,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MistralKeySlot {
    pub configured: bool,
    /// `"environment"` | `"keychain"` | `"vibe_env"` | `"vibe_keyring"` |
    /// `"vibe_oidc"` | `"vibe_oidc_expired"` | `"none"`
    pub source: Option<String>,
    /// Best-effort account identity (email/username) decoded locally from the
    /// credential itself (Vibe OIDC JWT claims). `None` for API keys and when
    /// the token carries no identity claim.
    pub account_email: Option<String>,
}

/// Hourly/daily token-usage series for the Mistral usage card, mirroring
/// the OpenCode/Claude usage-range shape so the frontend can share the
/// chart plumbing.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MistralUsageRange {
    pub since: i64,
    pub until: i64,
    pub bucket: String,
    pub buckets: Vec<ClaudeUsageBucket>,
}

/// Payload for the Mistral details dialog: recent sessions, per-project
/// breakdown, per-model usage, and the live Vibe/API quota windows.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MistralDetails {
    pub sessions: Vec<MistralRecentSession>,
    pub projects: Vec<MistralDetailRow>,
    pub models: Vec<ModelUsage>,
    pub limits: Vec<MistralNamedWindow>,
    pub since: i64,
    pub until: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MistralDetailRow {
    pub key: String,
    pub label: String,
    pub sublabel: Option<String>,
    /// Origin of the underlying turns: `vibe_v3` | `vibe_v2` | `vibe_legacy`.
    pub source_kind: Option<String>,
    pub total_tokens: i64,
    pub cache_hit_rate: f64,
    pub api_value_usd: f64,
    pub turns: i64,
    pub sessions: i64,
}

// Internal DB/worker structs for Mistral

#[derive(Debug, Clone)]
pub struct MistralTurnInsert {
    /// `'mistral:session:<session_id>'`; the upsert key for live growing
    /// sessions.
    pub dedup_key: String,
    /// `'vibe_unified'` | `'vibe_v3'` | `'vibe_v2'` | `'vibe_legacy'`
    pub source_kind: String,
    pub session_id: String,
    pub session_title: Option<String>,
    pub project_key: String,
    pub project_path: Option<String>,
    pub project_label: Option<String>,
    pub model: String,
    /// Session start_time (or updated_at) unix seconds.
    pub created_at: i64,
    /// Session end_time (or file mtime) unix seconds.
    pub updated_at: i64,
    /// Disjoint uncached input (prompt minus cached).
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub cost_usd: f64,
    pub priced: bool,
    pub pricing_version: i64,
    pub source_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MistralFileState {
    pub path: String,
    pub source_kind: String,
    pub size: i64,
    pub mtime: i64,
    pub last_scanned_at: i64,
    pub parse_errors: i64,
    pub missing_since: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct MistralLimitWindowStored {
    pub window_id: String,
    pub window_kind: String,
    /// `'vibe'` | `'api'`
    pub scope: String,
    pub label: String,
    pub sort_order: i64,
    pub window_secs: i64,
    pub used_percent: f64,
    pub used_amount: Option<f64>,
    pub limit_amount: Option<f64>,
    /// `'EUR'` | `'USD'`
    pub currency: Option<String>,
    /// `'customer'` | `'seat'` | `'user'`
    pub counts_for: Option<String>,
    pub resets_at: Option<i64>,
    pub reset_description: Option<String>,
    pub show_meter: bool,
    /// `'standard_api'` | `'web_cookie'` | `'console_trpc'`
    pub source: String,
    pub status: String,
    pub sampled_at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct MistralLimitsState {
    pub plan_name: Option<String>,
    pub enterprise: bool,
    pub payg_enabled: bool,
    pub vibe_payg_enabled: bool,
    pub account_email: Option<String>,
    pub org_id: Option<String>,
    pub org_name: Option<String>,
    pub workspace_name: Option<String>,
    pub api_blocked_reason: Option<String>,
    pub api_blocked_message: Option<String>,
    pub vibe_blocked_reason: Option<String>,
    pub vibe_blocked_message: Option<String>,
    /// `'environment'` | `'keychain'` | `'vibe_env'` | `'vibe_keyring'` |
    /// `'vibe_oidc'` | `'cookie'` | `'none'`
    pub credential_source: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct MistralLimitsStored {
    pub windows: Vec<MistralLimitWindowStored>,
    pub state: MistralLimitsState,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
}
