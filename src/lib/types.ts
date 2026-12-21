export type TimingSource = "native" | "estimated";

export interface Totals {
  newInputTokens: number;
  outputTokens: number;
  totalTokens: number;
  requests: number;
  todayPeakContextTokens: number;
  latestContextTokens: number;
  latestCachedInputTokens: number;
  todayNewInputTokens: number;
  todayOutputTokens: number;
  todayTokens: number;
  todayRequests: number;
  cacheHitRate: number;
  todayCacheHitRate: number;
  /** Time-weighted generation rate over native rows in the range. */
  generationTokensPerSec: number | null;
  /** Time-weighted prefill rate over native rows in the range. */
  prefillTokensPerSec: number | null;
  /** Time-weighted generation rate over estimated (`/v1`) rows in the range. */
  estimatedGenerationTokensPerSec: number | null;
  /** Time-weighted prefill rate over estimated (`/v1`) rows in the range. */
  estimatedPrefillTokensPerSec: number | null;
  /** Native rows in the range with any duration. */
  timedRequests: number;
  /** Estimated rows in the range with any duration. */
  estimatedRequests: number;
  /** Time-weighted generation rate over native rows today. */
  todayGenerationTokensPerSec: number | null;
  /** Time-weighted prefill rate over native rows today. */
  todayPrefillTokensPerSec: number | null;
  /** Time-weighted generation rate over estimated (`/v1`) rows today. */
  todayEstimatedGenerationTokensPerSec: number | null;
  /** Time-weighted prefill rate over estimated (`/v1`) rows today. */
  todayEstimatedPrefillTokensPerSec: number | null;
  /** Native rows today with any duration. */
  todayTimedRequests: number;
  /** Estimated rows today with any duration. */
  todayEstimatedRequests: number;
}

export type LocalEngine =
  | "ollama"
  | "radiance"
  | "llamacpp"
  | "vllm"
  | "strata"
  | "magnitude"
  | "moltra";

export interface ModelRef {
  engine: string;
  model: string;
}

export interface ModelUsage {
  model: string;
  engine: string;
  newInputTokens: number;
  outputTokens: number;
  contextTokens: number;
  cachedInputTokens: number;
  totalTokens: number;
  requests: number;
  cacheHitRate: number;
}

export interface DailyUsage {
  date: string;
  newInputTokens: number;
  outputTokens: number;
  contextTokens: number;
  cachedInputTokens: number;
  contextProcessedTokens: number;
  cachedProcessedTokens: number;
  totalTokens: number;
  requests: number;
  cacheHitRate: number;
}

/** Per-hour token bucket for a single day. */
export interface HourlyUsage {
  /** Local hour, 0–23. */
  hour: number;
  newInputTokens: number;
  outputTokens: number;
  /** newInputTokens + outputTokens. */
  totalTokens: number;
  requests: number;
  /** Sum of per-request prompt sizes this hour. Cache-rate denominator. */
  contextProcessedTokens: number;
  /** Sum of cached prefixes this hour. Cache-rate numerator. */
  cachedProcessedTokens: number;
  /** Token-weighted cache share, 0.0–1.0. */
  cacheHitRate: number;
}

/** Per-model hourly buckets for one day. Always 24 entries, hour 0–23. */
export interface ModelHourlyUsage {
  model: string;
  engine: string;
  hours: HourlyUsage[];
}

/** Read-only, lazy payload for one calendar day. Not part of `DashboardSummary`. */
export interface DayUsageDetail {
  /** Local calendar date in `YYYY-MM-DD` format. */
  date: string;
  /** Always 24 entries, hour 0–23, all models combined. */
  hours: HourlyUsage[];
  /** Models active that day, sorted by total tokens desc, then model asc. */
  models: ModelHourlyUsage[];
}

export interface OllamaLog {
  id: number;
  engine: string;
  model: string;
  endpoint: string;
  inputTokens: number;
  outputTokens: number;
  cachedInputTokens: number;
  totalTokens: number;
  cacheHitRate: number;
  createdAt: number;
  durationMs: number | null;
  /** Per-request generation rate; `null` when no timing was captured. */
  generationTokensPerSec: number | null;
  /** Per-request prefill rate; `null` when no timing was captured. */
  prefillTokensPerSec: number | null;
  /** Prompt processing time, in milliseconds; `null` when not timed. */
  promptEvalDurationMs: number | null;
  /** Generation time, in milliseconds; `null` when not timed. */
  evalDurationMs: number | null;
  /** `null` when no timing data was captured for this request. */
  timingSource: TimingSource | null;
}

export interface BalanceSnapshot {
  isAvailable: boolean;
  totalBalance: string;
  currency: string;
  grantedBalance: string | null;
  toppedUpBalance: string | null;
  peakBalance?: string | null;
  createdAt: number;
}

export interface EngineProxyStatus {
  engine: string;
  enabled: boolean;
  running: boolean;
  bindAddress: string;
  upstreamUrl: string;
  error: string | null;
}

export interface ProxyStatus {
  running: boolean;
  enabledCount: number;
  runningCount: number;
  bindAddress: string;
  upstreamUrl: string;
  error: string | null;
  engines: EngineProxyStatus[];
}

export interface DashboardSummary {
  /** Monotonic; increments on every core rebuild. Used to discard stale events. */
  revision: number;
  generatedAt: number;
  rangeDays: number;
  totals: Totals;
  streakDays: number;
  models: ModelUsage[];
  daily: DailyUsage[];
  recent: OllamaLog[];
  latestBalance: BalanceSnapshot | null;
  deepseekConfigured: boolean;
  claude: ClaudeSnapshot | null;
  codex: CodexSnapshot | null;
  /** GitHub Copilot local usage + quota limits; null while disabled/undetected. */
  copilot: CopilotSnapshot | null;
  /** Antigravity local usage + quota limits; null while disabled/undetected. */
  antigravity: AntigravitySnapshot | null;
  /** Gemini CLI local usage + quota limits; null while disabled/undetected. */
  gemini: GeminiSnapshot | null;
  /** OpenCode local usage + OpenCode Go quota limits; null while disabled/undetected. */
  opencode: OpenCodeSnapshot | null;
  /** OpenCode Zen pay-as-you-go credit balance for the shared BalanceChart. */
  opencodeCredits: OpenCodeCreditSnapshot | null;
  /** True when an OpenCode credit source is active; drives the balance tabs. */
  opencodeBillingConfigured: boolean;
  /** Copilot credit balance for the shared BalanceChart (billing API or quota estimate). */
  copilotCredits: CopilotCreditSnapshot | null;
  /** True when a Copilot credit source is active; drives the balance tabs. */
  copilotBillingConfigured: boolean;
  /**
   * True when a Fine-Grained billing PAT is stored. The credit balance is
   * accurate from GitHub sign-in alone; the PAT only adds billing detail
   * (included-plan discounts and paid overage).
   */
  copilotBillingPatConfigured: boolean;
  /** OpenRouter pay-as-you-go credits, key limits, and spend for the shared BalanceChart. */
  openrouter: OpenRouterSnapshot | null;
  /** True when an OpenRouter API key is configured; drives the balance tabs. */
  openrouterConfigured: boolean;
  /** Mistral Vibe local usage + Vibe/API quota limits; null while disabled or undetected. */
  mistral: MistralSnapshot | null;
  /** Combined Mistral balance (plan, included budgets, wallet credits, org spending cap) for the shared BalanceChart. */
  mistralBalance: MistralBalanceSnapshot | null;
  /** True when a Mistral credential is configured; drives the balance tabs. */
  mistralBillingConfigured: boolean;
  /** Typeface chosen in Settings, applied to both windows. */
  uiFont: UiFont;
  proxy: ProxyStatus;
}

/** Result of a unified manual refresh. The snapshot is always valid. */
export interface RefreshResult {
  snapshot: DashboardSummary;
  /** Non-fatal DeepSeek failure. The snapshot is still valid. */
  deepseekError: string | null;
  /** Non-fatal Copilot billing (Fine-Grained PAT) failure. */
  copilotBillingError: string | null;
  /** Non-fatal OpenCode Go limits poller failure. The snapshot is still valid. */
  opencodeError: string | null;
  /** Non-fatal OpenCode Zen billing failure. The snapshot is still valid. */
  opencodeBillingError: string | null;
  /** Non-fatal OpenRouter credits/limits failure. The snapshot is still valid. */
  openrouterError: string | null;
  /** Non-fatal Mistral billing/limits failure. The snapshot is still valid. */
  mistralError: string | null;
}

export type Page = "dashboard" | "settings" | "about";

export type SettingsSection = "general" | "local-ai" | "proxy" | "frontier-ai";

export interface Settings {
  ollamaEnabled: boolean;
  upstreamUrl: string;
  proxyPort: number;
  radianceEnabled: boolean;
  radianceUpstreamUrl: string;
  radianceProxyPort: number;
  llamacppEnabled: boolean;
  llamacppUpstreamUrl: string;
  llamacppProxyPort: number;
  vllmEnabled: boolean;
  vllmUpstreamUrl: string;
  vllmProxyPort: number;
  strataEnabled: boolean;
  strataUpstreamUrl: string;
  strataProxyPort: number;
  magnitudeEnabled: boolean;
  magnitudeUpstreamUrl: string;
  magnitudeProxyPort: number;
  moltraEnabled: boolean;
  moltraUpstreamUrl: string;
  moltraProxyPort: number;
  /**
   * Bind enabled local proxies to `0.0.0.0` so devices on the local network
   * can reach them. `false` (default) keeps proxies on `127.0.0.1` only.
   */
  proxyExposeLan: boolean;
  /**
   * Allowed CORS origins for local engine proxies. Empty = `*` (all origins).
   * Non-empty = only listed patterns + internal Tauri origins.
   */
  proxyAllowedOrigins: string[];
  /** Poll the DeepSeek balance endpoint. The saved key is kept when false. */
  deepseekEnabled: boolean;
  deepseekPollIntervalSecs: number;
  deepseekBaseUrl: string;
  startMinimized: boolean;
  closeToTray: boolean;
  widgetAlwaysOnTop: boolean;
  showWidgetOnStart: boolean;
  /**
   * Re-exec the Linux core after this many seconds with no visible window and
   * no proxy traffic; 0 disables the recycle.
   */
  idleRecycleSecs: number;
  launchAtLogin: boolean;
  claudeEnabled: boolean;
  claudeConfigDir: string;
  claudeLimitsEnabled: boolean;
  claudePollIntervalSecs: number;
  claudePlanPreset: string;
  claudeSessionTokenCap: number | null;
  claudeWeeklyTokenCap: number | null;
  codexEnabled: boolean;
  codexConfigDir: string;
  codexLimitsEnabled: boolean;
  codexPollIntervalSecs: number;
  codexPlanPreset: string;
  codexSessionTokenCap: number | null;
  codexWeeklyTokenCap: number | null;
  /** Track GitHub Copilot local usage (VS Code family + ~/.copilot CLI/Desktop). */
  copilotEnabled: boolean;
  /** Optional override for the Copilot CLI/Desktop config directory. */
  copilotConfigDir: string;
  /** Optional override for the Copilot OpenTelemetry JSONL directory. */
  copilotOtelDir: string;
  /** Scan VS Code family chat sessions (Code, Insiders, VSCodium; Cursor excluded). */
  copilotScanVscode: boolean;
  /** Opt-in network quota tracking; auto-enabled on GitHub Device-Flow sign-in. */
  copilotLimitsEnabled: boolean;
  copilotPollIntervalSecs: number;
  /** Enterprise GitHub host (e.g. company.ghe.com); empty means github.com. */
  copilotEnterpriseHost: string;
  /** "personal" | "organization" billing scope for the optional billing PAT. */
  copilotBillingScope: CopilotBillingScope;
  /** Organization slug used when copilotBillingScope is "organization". */
  copilotBillingOrg: string;
  copilotBillingPollIntervalSecs: number;
  /** Optional user-configured monthly spending cap / allowance override (USD). */
  copilotMonthlyBudgetUsd: number | null;
  /** Track Antigravity local usage (conversation DBs + `agy` CLI state). */
  antigravityEnabled: boolean;
  /** Optional override for the Antigravity config root directory. */
  antigravityConfigDir: string;
  /** Opt-in network quota tracking via local RPC, `agy` CLI, or Google OAuth. */
  antigravityLimitsEnabled: boolean;
  antigravityPollIntervalSecs: number;
  /** Quota source precedence: "auto" | "rpc" | "cli" | "oauth". */
  antigravityQuotaSource: string;
  /** Track Gemini CLI local usage (~/.gemini session files). */
  geminiEnabled: boolean;
  /** Optional override for the Gemini CLI home (GEMINI_CLI_HOME). */
  geminiConfigDir: string;
  /** Opt-in network quota tracking via local creds or Google OAuth. */
  geminiLimitsEnabled: boolean;
  geminiPollIntervalSecs: number;
  /** Track OpenCode local usage (~/.local/share/opencode/opencode.db). */
  opencodeEnabled: boolean;
  /** Optional override for the OpenCode data directory. */
  opencodeConfigDir: string;
  /** Opt-in OpenCode Go quota tracking (5-hour / weekly / monthly windows). */
  opencodeLimitsEnabled: boolean;
  opencodePollIntervalSecs: number;
  /** Track the OpenCode Zen pay-as-you-go credit balance via the Console API. */
  opencodeBillingEnabled: boolean;
  opencodeBillingPollIntervalSecs: number;
  /** Optional OpenCode workspace/org id override; empty resolves automatically. */
  opencodeWorkspaceId: string;
  /** Track OpenRouter pay-as-you-go credits, key limits, and spend. */
  openrouterEnabled: boolean;
  openrouterPollIntervalSecs: number;
  openrouterBaseUrl: string;
  /** Track Mistral Vibe local usage (`$VIBE_HOME/logs/session/`). */
  mistralEnabled: boolean;
  /** Optional override for the Mistral Vibe session directory. */
  mistralVibeConfigDir: string;
  /** Opt-in network polling for Vibe/API budgets & billing. */
  mistralLimitsEnabled: boolean;
  mistralPollIntervalSecs: number;
  mistralBaseUrl: string;
  uiFont: UiFont;
}

/** Bundled UI typefaces plus the host system font. */
export type UiFont = "manrope" | "inter" | "geist" | "plex" | "system";

export type DeepSeekKeySource = "environment" | "keychain" | "legacy";

export interface SettingsView {
  settings: Settings;
  hasDeepseekApiKey: boolean;
  deepseekKeySource: DeepSeekKeySource | null;
  deepseekKeyError: string | null;
  restartRequired: boolean;
  /** A proxy bind or restart error to show in the Local AI engines section. */
  proxyError: string | null;
  proxy: ProxyStatus;
  launchAtLoginSupported: boolean;
  launchAtLoginError: string | null;
  claudeDetected: boolean;
  claudeConfigDirResolved: string | null;
  codexDetected: boolean;
  codexConfigDirResolved: string | null;
  /** A TokenFlow-managed Device-Flow GitHub sign-in token is in the OS keychain. */
  hasCopilotOauthToken: boolean;
  /** A Fine-Grained Copilot billing PAT is in the OS keychain. */
  hasCopilotBillingPat: boolean;
  /** A Copilot keychain/storage problem to show in Settings. Secrets never leave the core. */
  copilotKeyError: string | null;
  /** An OpenCode data directory (SQLite store or legacy auth.json) was found. */
  opencodeDetected: boolean;
  opencodeConfigDirResolved: string | null;
  /** A TokenFlow-managed OpenCode Go API key is in the OS keychain. */
  hasOpencodeApiKey: boolean;
  /** A TokenFlow-managed OpenCode Console session cookie is in the OS keychain. */
  hasOpencodeConsoleCookie: boolean;
  /** A TokenFlow-managed OpenRouter API key is in the OS keychain (or supplied via OPENROUTER_API_KEY). */
  hasOpenrouterApiKey: boolean;
  openrouterKeySource: DeepSeekKeySource | null;
  /** An OpenRouter keychain/storage problem to show in Settings. Secrets never leave the core. */
  openrouterKeyError: string | null;
}

export interface DeepSeekStatus {
  hasApiKey: boolean;
  keySource: DeepSeekKeySource | null;
  lastSuccessAt: number | null;
  lastError: string | null;
  lastErrorAt: number | null;
  balances: BalanceSnapshot[];
  pollIntervalSecs: number;
}

/** OpenRouter key classification reported by /key. */
export type OpenRouterKeyType = "management" | "standard";

/**
 * One OpenRouter poll result: account credits (Management keys), the API
 * key's spending limit, and per-period usage. All USD amounts are optional
 * because the two endpoints (/key, /credits) succeed independently.
 */
export interface OpenRouterSnapshot {
  isAvailable: boolean;
  currency: string;
  keyType: OpenRouterKeyType;
  /** "Management" | "Pay-as-you-go" | "Free", when OpenRouter reports enough to classify. */
  planLabel: string | null;
  /** True when /credits answered (Management keys; Standard keys get 403). */
  hasCreditsAccess: boolean;
  remainingCreditsUsd: number | null;
  totalCreditsUsd: number | null;
  totalUsageUsd: number | null;
  keyLimitUsd: number | null;
  keyLimitUsedUsd: number | null;
  keyLimitRemainingUsd: number | null;
  /** "daily" | "weekly" | "monthly", or null for a lifetime cap. */
  keyLimitReset: string | null;
  includeByokInLimit: boolean | null;
  usageDailyUsd: number | null;
  usageWeeklyUsd: number | null;
  usageMonthlyUsd: number | null;
  usageAllTimeUsd: number | null;
  byokUsageDailyUsd: number | null;
  byokUsageWeeklyUsd: number | null;
  byokUsageMonthlyUsd: number | null;
  byokUsageAllTimeUsd: number | null;
  sampledAt: number;
}

export interface OpenRouterStatus {
  hasApiKey: boolean;
  keySource: DeepSeekKeySource | null;
  lastSuccessAt: number | null;
  lastError: string | null;
  lastErrorAt: number | null;
  latest: OpenRouterSnapshot | null;
  pollIntervalSecs: number;
}

export interface ModelCatalogEntry {
  model: string;
  engine: string;
  requestsTotal: number;
  tokensTotal: number;
  requestsRecent: number;
  tokensRecent: number;
  firstSeenAt: number;
  lastSeenAt: number;
}

export interface ModelMutationResult {
  rowsAffected: number;
  models: ModelRef[];
  target: ModelRef | null;
}

/** One model's usage, cache, and time-weighted speed over the range. */
export interface ModelPerformanceEntry {
  model: string;
  engine: string;
  requests: number;
  newInputTokens: number;
  outputTokens: number;
  totalTokens: number;
  cacheHitRate: number;
  /** Time-weighted generation rate over native rows. */
  generationTokensPerSec: number | null;
  /** Time-weighted prefill rate over native rows. */
  prefillTokensPerSec: number | null;
  /** Time-weighted generation rate over estimated (`/v1`) rows. */
  estimatedGenerationTokensPerSec: number | null;
  /** Time-weighted prefill rate over estimated (`/v1`) rows. */
  estimatedPrefillTokensPerSec: number | null;
  /** Native rows in the range with any duration. */
  timedRequests: number;
  /** Estimated rows in the range with any duration. */
  estimatedRequests: number;
  /** All-time most recent request, so inactive models still show history. */
  lastSeenAt: number;
}

/**
 * Read-only, lazy overall-speed payload for an arbitrary time window. Anchored
 * to the dashboard's selected day and Day/Week/Month range so the Model speed
 * card shows dynamic values instead of a fixed range. Not part of the core
 * snapshot; the widget never calls it.
 */
export interface SpeedSummary {
  since: number;
  until: number;
  /** Every request in the window, timed or not. Coverage denominator. */
  requests: number;
  /** Time-weighted generation rate over native rows. */
  generationTokensPerSec: number | null;
  /** Time-weighted prefill rate over native rows. */
  prefillTokensPerSec: number | null;
  /** Time-weighted generation rate over estimated (`/v1`) rows. */
  estimatedGenerationTokensPerSec: number | null;
  /** Time-weighted prefill rate over estimated (`/v1`) rows. */
  estimatedPrefillTokensPerSec: number | null;
  /** Native rows in the window with any duration. */
  timedRequests: number;
  /** Estimated rows in the window with any duration. */
  estimatedRequests: number;
}

/**
 * Read-only, lazy per-model performance payload. Covers every distinct model
 * ever recorded (not just the snapshot's top-12); fetched on demand for the
 * Speed tab.
 */
export interface ModelPerformance {
  rangeDays: number;
  models: ModelPerformanceEntry[];
}

export interface ClearDataResult {
  ollamaLogs: number;
  deepseekBalances: number;
  claudeTurns: number;
  claudeLimitSamples: number;
  codexTurns: number;
  codexLimitSamples: number;
  copilotTurns: number;
  copilotLimitSamples: number;
  copilotCreditBalances: number;
  opencodeTurns: number;
  opencodeLimitSamples: number;
  opencodeCreditBalances: number;
  openrouterBalances: number;
}

export type RequestSource =
  "ollama" | "claude" | "codex" | "copilot" | "openCode";

/** Period a request-history export covers. */
export type RequestPeriod = "all" | "date" | "week" | "month";

/**
 * Request-history export filters. `models` and `endpoints` are empty for
 * "all"; a fully-selected list is normalized to empty before invoking the
 * backend so "all selected" and "All" behave identically.
 */
export interface RequestFilters {
  source?: RequestSource;
  period: RequestPeriod;
  /** YYYY-MM-DD local anchor; null for All time. */
  date: string | null;
  /** Empty = all engines. */
  engines?: string[];
  /** Empty = all models. */
  models: string[];
  /** Empty = all endpoints. */
  endpoints: string[];
}

/** Distinct engines, models, and endpoints available as export filter options. */
export interface RequestFilterOptions {
  engines: string[];
  models: string[];
  endpoints: string[];
}

/** Live match count for the export dialog, with the resolved window. */
export interface RequestCount {
  count: number;
  /** null for All time. */
  since: number | null;
  /** null for All time. */
  until: number | null;
}

/** Result of writing a request-history CSV export. */
export interface RequestExportResult {
  path: string;
  fileName: string;
  rows: number;
  since: number | null;
  until: number | null;
}

/** Result of writing the recent application logs to a text file. */
export interface LogExportResult {
  path: string;
  fileName: string;
  lines: number;
  bytes: number;
  /** unix seconds of earliest included event; null when unresolved. */
  since: number | null;
}

export interface OllamaUsageEvent {
  type: string;
  model: string;
  inputTokens: number;
  outputTokens: number;
  cachedInputTokens: number;
  totalTokens: number;
  timestamp: number;
}

export interface DeepSeekBalanceEvent {
  type: string;
  isAvailable: boolean;
  balance: string;
  currency: string;
  timestamp: number;
}

// ============================================================================
// Claude Types
// ============================================================================

export interface LimitWindow {
  usedPercent: number;
  resetsAt: number;
  windowSecs: number;
  remainingSecs: number;
  safePacePerDay: number | null;
  currentPacePerDay: number | null;
  forecastSecs: number | null;
  state: "ok" | "limitReached" | "resetPending";
}

export type ClaudeLimitWindow = LimitWindow;

export interface ClaudeLimits {
  source: "exact" | "estimated" | "local_only";
  status:
    | "ok"
    | "stale"
    | "token_expired"
    | "api_key_session"
    | "rate_limited"
    | "not_configured";
  fiveHour: ClaudeLimitWindow | null;
  sevenDay: ClaudeLimitWindow | null;
  updatedAt: number | null;
  error: string | null;
}

export interface ClaudeUsageTotals {
  totalTokens: number;
  newInputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  unpricedTokens: number;
  turns: number;
  sessions: number;
}

export interface ClaudeSync {
  lastScanAt: number | null;
  indexing: boolean;
  filesPending: number;
  parseErrors: number;
}

export interface ClaudeSnapshot {
  detected: boolean;
  enabled: boolean;
  plan: string | null;
  limits: ClaudeLimits;
  today: ClaudeUsageTotals;
  sync: ClaudeSync;
}

export interface ClaudeUsageBucket {
  start: number;
  label: string;
  totalTokens: number;
}

export interface ClaudeUsageRange {
  since: number;
  until: number;
  bucket: "hour" | "day";
  totals: ClaudeUsageTotals;
  buckets: ClaudeUsageBucket[];
}

export type ClaudeDetailsTab = "projects" | "sessions" | "models";

export interface ClaudeDetailRow {
  key: string;
  label: string;
  sublabel: string | null;
  totalTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  turns: number;
  sessions: number;
}

export interface ClaudeDetails {
  rows: ClaudeDetailRow[];
  sessionCount: number;
  turns: number;
  tab: ClaudeDetailsTab;
  since: number;
  until: number;
}

export interface ClaudeStatus {
  detected: boolean;
  resolvedConfigDir: string | null;
  plan: string | null;
  credentialSource: string | null;
  limitsEnabled: boolean;
  status: string;
  fiveHour: ClaudeLimitWindow | null;
  sevenDay: ClaudeLimitWindow | null;
  lastSuccessAt: number | null;
  lastError: string | null;
  lastErrorAt: number | null;
  tokenExpiresAt: number | null;
}

// ============================================================================
// Codex Types
// ============================================================================

export interface CodexNamedWindow {
  id: string;
  kind: "session" | "daily" | "weekly" | "monthly" | string;
  label: string;
  isAdditional: boolean;
  window: LimitWindow;
}

export interface CodexResetCredits {
  availableCount: number;
  nextExpiresAt: number | null;
}

export interface CodexLimits {
  source: "exact" | "estimated" | "local_only";
  status:
    | "ok"
    | "stale"
    | "token_expired"
    | "api_key_session"
    | "rate_limited"
    | "not_configured";
  windows: CodexNamedWindow[];
  resetCredits: CodexResetCredits | null;
  updatedAt: number | null;
  error: string | null;
}

export interface CodexUsageTotals {
  totalTokens: number;
  newInputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  reasoningTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  unpricedTokens: number;
  turns: number;
  sessions: number;
}

export interface CodexSnapshot {
  detected: boolean;
  enabled: boolean;
  plan: string | null;
  limits: CodexLimits;
  today: CodexUsageTotals;
  sync: ClaudeSync;
}

export interface CodexUsageRange {
  since: number;
  until: number;
  bucket: "hour" | "day";
  totals: CodexUsageTotals;
  buckets: ClaudeUsageBucket[];
}

export interface CodexDetailRow {
  key: string;
  label: string;
  sublabel: string | null;
  totalTokens: number;
  reasoningTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  turns: number;
  sessions: number;
}

export interface CodexDetails {
  rows: CodexDetailRow[];
  sessionCount: number;
  turns: number;
  tab: ClaudeDetailsTab;
  since: number;
  until: number;
}

export interface CodexStatus {
  detected: boolean;
  resolvedConfigDir: string | null;
  plan: string | null;
  credentialSource: string | null;
  limitsEnabled: boolean;
  status: string;
  windows: CodexNamedWindow[];
  resetCredits: CodexResetCredits | null;
  lastSuccessAt: number | null;
  lastError: string | null;
  lastErrorAt: number | null;
  tokenExpiresAt: number | null;
}

// ============================================================================
// GitHub Copilot Types
// ============================================================================

/** Origin of a parsed Copilot turn. Cursor is explicitly excluded. */
export type CopilotSourceKind =
  | "vscode"
  | "vscode-insiders"
  | "vscodium"
  | "cli-state"
  | "cli-store"
  | "desktop"
  | "otel";

/** Billing scope for the optional Fine-Grained PAT credit tracking. */
export type CopilotBillingScope = "personal" | "organization";

export interface CopilotNamedWindow {
  /** Stable quota key, e.g. `premium_interactions`, `chat`, or a dynamic key. */
  id: string;
  kind: "premium" | "chat" | "custom" | string;
  label: string;
  window: LimitWindow;
  entitlement: number | null;
  remaining: number | null;
  unlimited: boolean;
}

export interface CopilotLimits {
  source: "exact" | "local_only" | "not_configured";
  status:
    | "ok"
    | "stale"
    | "token_expired"
    | "rate_limited"
    | "not_configured"
    | "auth_not_found";
  windows: CopilotNamedWindow[];
  /** quota_reset_date from /copilot_internal/user (epoch seconds). */
  resetDate: number | null;
  tokenBasedBilling: boolean;
  updatedAt: number | null;
  error: string | null;
}

export interface CopilotUsageTotals {
  totalTokens: number;
  newInputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  reasoningTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  unpricedTokens: number;
  turns: number;
  sessions: number;
}

export interface CopilotSnapshot {
  detected: boolean;
  enabled: boolean;
  plan: string | null;
  accountLogin: string | null;
  /** Enterprise host when configured; null for github.com. */
  enterpriseHost: string | null;
  limits: CopilotLimits;
  today: CopilotUsageTotals;
  sync: ClaudeSync;
}

export interface CopilotUsageRange {
  since: number;
  until: number;
  bucket: "hour" | "day";
  totals: CopilotUsageTotals;
  buckets: ClaudeUsageBucket[];
}

export type CopilotDetailsTab = ClaudeDetailsTab;

export interface CopilotDetailRow {
  key: string;
  label: string;
  sublabel: string | null;
  /** Origin of the underlying turns (VS Code family / CLI / Desktop / OTel). */
  sourceKind: CopilotSourceKind | null;
  totalTokens: number;
  reasoningTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  turns: number;
  sessions: number;
}

export interface CopilotDetails {
  rows: CopilotDetailRow[];
  sessionCount: number;
  turns: number;
  tab: ClaudeDetailsTab;
  since: number;
  until: number;
}

/** Where the effective Copilot API credential came from (read-only discovery). */
export type CopilotAuthSource =
  "keychain_oauth" | "local_copilot" | "gh_cli" | "environment" | "none";

export interface CopilotStatus {
  detected: boolean;
  enabled: boolean;
  /** VS Code family installations found on disk. */
  ideSourcesFound: string[];
  cliFound: boolean;
  authSource: CopilotAuthSource | string;
  accountLogin: string | null;
  enterpriseHost: string | null;
  plan: string | null;
  limitsStatus: string;
  windows: CopilotNamedWindow[];
  resetDate: number | null;
  lastSuccessAt: number | null;
  lastError: string | null;
  lastErrorAt: number | null;
  resolvedConfigDir: string | null;
  resolvedOtelDir: string | null;
}

/** Device Flow prompt shown while sign-in completes in the browser. */
export interface CopilotDeviceLoginPrompt {
  deviceCode: string;
  userCode: string;
  verificationUri: string;
  expiresIn: number;
  interval: number;
}

export type CopilotDeviceLoginStatus =
  | "idle"
  | "waiting"
  | "pending"
  | "slow_down"
  | "success"
  | "error"
  | "expired"
  | "cancelled";

export interface CopilotDeviceLoginState {
  status: CopilotDeviceLoginStatus | string;
  prompt: CopilotDeviceLoginPrompt | null;
  accountLogin: string | null;
  error: string | null;
}

/**
 * Credit balance for the shared BalanceChart. `billing_api` data comes from
 * the Fine-Grained PAT endpoints; `quota_estimate` is projected from
 * /copilot_internal/user quota counts when no PAT is configured.
 */
export interface CopilotCreditSnapshot {
  isAvailable: boolean;
  source: "billing_api" | "quota_estimate";
  /** "personal" or "org:<org_name>". */
  scope: string;
  currency: string;
  remainingBalanceUsd: number;
  /** Total monthly pool: included plan allowance + configured/org budget. */
  poolUsd: number;
  grossUsedUsd: number;
  includedDiscountUsd: number;
  netOverageUsd: number;
  /** Included plan allowance still unused. */
  includedLeftUsd: number;
  /** Month-to-date AI credits (1 credit = $0.01) when reported. */
  grossAiCredits: number | null;
  monthlyBudgetUsd: number | null;
  /** YYYY-MM billing period. */
  periodKey: string;
  sampledAt: number;
  planLabel: string | null;
  resetDate: number | null;
  tokenBasedBilling: boolean;
}

export interface CopilotBillingStatus {
  /** A Fine-Grained PAT is stored in the OS keychain for the active host. */
  configured: boolean;
  scope: CopilotBillingScope;
  org: string | null;
  /** The last billing poll succeeded. */
  isAvailable: boolean;
  credit: CopilotCreditSnapshot | null;
  lastSuccessAt: number | null;
  lastError: string | null;
  lastErrorAt: number | null;
  /** "ai_credits" | "premium_requests" | "mixed" */
  detectedSku: string | null;
  pollIntervalSecs: number;
  monthlyBudgetUsd: number | null;
}

// ---------------------------------------------------------------------------
// Antigravity
// ---------------------------------------------------------------------------

export interface AntigravityNamedWindow {
  /** Stable quota key from the RPC/CLI/OAuth payload (e.g. a model group id). */
  id: string;
  kind: "session" | "weekly" | "custom" | string;
  label: string;
  window: LimitWindow;
  /** Whether the provider asks for this bucket to be rendered as a meter. */
  showMeter: boolean;
}

export interface AntigravityLimits {
  /** "exact" (quota poller) | "local_only" | "not_configured" */
  source: string;
  /** "ok" | "stale" | "token_expired" | "rate_limited" | "not_configured" */
  status: string;
  windows: AntigravityNamedWindow[];
  updatedAt: number | null;
  error: string | null;
}

export interface AntigravityUsageTotals {
  totalTokens: number;
  newInputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  reasoningTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  unpricedTokens: number;
  turns: number;
  sessions: number;
}

export interface AntigravitySnapshot {
  detected: boolean;
  enabled: boolean;
  plan: string | null;
  accountEmail: string | null;
  limits: AntigravityLimits;
  today: AntigravityUsageTotals;
  sync: ClaudeSync;
}

export interface AntigravityUsageRange {
  since: number;
  until: number;
  bucket: "hour" | "day";
  totals: AntigravityUsageTotals;
  buckets: ClaudeUsageBucket[];
}

export type AntigravityDetailsTab = ClaudeDetailsTab;

export interface AntigravityDetailRow {
  key: string;
  label: string;
  sublabel: string | null;
  /** Origin of the underlying turns: cli, app, ide, vscode, custom. */
  sourceKind: string | null;
  totalTokens: number;
  reasoningTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  turns: number;
  sessions: number;
}

export interface AntigravityDetails {
  rows: AntigravityDetailRow[];
  sessionCount: number;
  turns: number;
  tab: ClaudeDetailsTab;
  since: number;
  until: number;
}

export interface AntigravityStatus {
  detected: boolean;
  enabled: boolean;
  /** A local Antigravity app/IDE process or a conversation store was found. */
  sourcesFound: boolean;
  /** The `agy` CLI was located on PATH (or a known install directory). */
  cliFound: boolean;
  /** "rpc" | "cli" | "keychain_oauth" | "shared_session" | "none" */
  authSource: string;
  accountEmail: string | null;
  plan: string | null;
  limitsStatus: string;
  windows: AntigravityNamedWindow[];
  lastSuccessAt: number | null;
  lastError: string | null;
  lastErrorAt: number | null;
  resolvedConfigDir: string | null;
  /**
   * A Google sign-in is available: either a TokenFlow-managed OAuth
   * credential in the keychain, or Antigravity's own shared CLI/IDE/App login
   * (`shared_session`).
   */
  signedIn: boolean;
}

// ---------------------------------------------------------------------------
// Gemini
// ---------------------------------------------------------------------------

export interface GeminiNamedWindow {
  /** Stable quota key from the Cloud Code Assist payload. */
  id: string;
  kind: "session" | "weekly" | "custom" | string;
  label: string;
  window: LimitWindow;
  showMeter: boolean;
}

export interface GeminiLimits {
  source: string;
  status: string;
  windows: GeminiNamedWindow[];
  updatedAt: number | null;
  error: string | null;
}

export interface GeminiUsageTotals {
  totalTokens: number;
  newInputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  reasoningTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  unpricedTokens: number;
  turns: number;
  sessions: number;
}

export interface GeminiSnapshot {
  detected: boolean;
  enabled: boolean;
  plan: string | null;
  accountEmail: string | null;
  limits: GeminiLimits;
  today: GeminiUsageTotals;
  sync: ClaudeSync;
}

export interface GeminiUsageRange {
  since: number;
  until: number;
  bucket: "hour" | "day";
  totals: GeminiUsageTotals;
  buckets: ClaudeUsageBucket[];
}

export type GeminiDetailsTab = ClaudeDetailsTab;

export interface GeminiDetailRow {
  key: string;
  label: string;
  sublabel: string | null;
  /** Origin of the underlying turns: cli-json or cli-jsonl. */
  sourceKind: string | null;
  totalTokens: number;
  reasoningTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  turns: number;
  sessions: number;
}

export interface GeminiDetails {
  rows: GeminiDetailRow[];
  sessionCount: number;
  turns: number;
  tab: ClaudeDetailsTab;
  since: number;
  until: number;
}

export interface GeminiStatus {
  detected: boolean;
  enabled: boolean;
  /** ~/.gemini/tmp chat files were found. */
  sourcesFound: boolean;
  /** ${GEMINI_CLI_HOME:-~/.gemini}/oauth_creds.json exists. */
  localCredsFound: boolean;
  /**
   * "local_creds" | "keychain_oauth" | "shared_session" | "none".
   * `shared_session` = the machine's shared Google login (Antigravity's
   * keychain entry) was detected for account display; quota still needs CLI
   * creds or a Google sign-in.
   */
  authSource: string;
  accountEmail: string | null;
  plan: string | null;
  limitsStatus: string;
  windows: GeminiNamedWindow[];
  lastSuccessAt: number | null;
  lastError: string | null;
  lastErrorAt: number | null;
  resolvedConfigDir: string | null;
  signedIn: boolean;
}

// ---------------------------------------------------------------------------
// Shared Google sign-in (Antigravity + Gemini)
// ---------------------------------------------------------------------------

export type GoogleLoginStatus =
  | "idle"
  | "waiting_for_browser"
  | "exchanging"
  | "succeeded"
  | "cancelled"
  | "failed";

export interface GoogleLoginState {
  status: GoogleLoginStatus | string;
  error: string | null;
  accountEmail: string | null;
}

// ---------------------------------------------------------------------------
// OpenCode
// ---------------------------------------------------------------------------

export interface OpenCodeNamedWindow {
  /** Stable quota key from the Zen Go usage payload. */
  id: string;
  kind: "five_hour" | "weekly" | "monthly" | string;
  label: string;
  window: LimitWindow;
  showMeter: boolean;
}

export interface OpenCodeLimits {
  source: string;
  status: string;
  /** False when the account has no active OpenCode Go subscription; valid state. */
  hasGoPlan: boolean;
  windows: OpenCodeNamedWindow[];
  updatedAt: number | null;
  error: string | null;
}

export interface OpenCodeUsageTotals {
  totalTokens: number;
  newInputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  reasoningTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  unpricedTokens: number;
  turns: number;
  sessions: number;
}

export interface OpenCodeSnapshot {
  detected: boolean;
  enabled: boolean;
  /** "Go" when subscribed, "Zen" when pay-as-you-go only. */
  plan: string | null;
  accountEmail: string | null;
  orgName: string | null;
  limits: OpenCodeLimits;
  today: OpenCodeUsageTotals;
  sync: ClaudeSync;
}

export interface OpenCodeUsageRange {
  since: number;
  until: number;
  bucket: "hour" | "day";
  totals: OpenCodeUsageTotals;
  buckets: ClaudeUsageBucket[];
}

export type OpenCodeDetailsTab = ClaudeDetailsTab;

export interface OpenCodeDetailRow {
  key: string;
  label: string;
  sublabel: string | null;
  /** Origin of the underlying turns: v2 or v1. */
  sourceKind: string | null;
  totalTokens: number;
  reasoningTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  turns: number;
  sessions: number;
}

export interface OpenCodeDetails {
  rows: OpenCodeDetailRow[];
  sessionCount: number;
  turns: number;
  tab: ClaudeDetailsTab;
  since: number;
  until: number;
}

export interface OpenCodeStatus {
  detected: boolean;
  enabled: boolean;
  /** A local `opencode.db` (or `opencode-local.db`) store was found. */
  dbFound: boolean;
  /** "oauth" | "go_key" | "cookie" | "none" */
  credentialSource: string;
  accountEmail: string | null;
  orgId: string | null;
  orgName: string | null;
  hasGoPlan: boolean;
  planLabel: string | null;
  limitsStatus: string;
  windows: OpenCodeNamedWindow[];
  lastSuccessAt: number | null;
  lastError: string | null;
  lastErrorAt: number | null;
  resolvedDataDir: string | null;
  /** A TokenFlow-managed OpenCode Go API key is stored in the keychain. */
  goApiKeyConfigured: boolean;
  /** A TokenFlow-managed OpenCode Console cookie is stored in the keychain. */
  consoleCookieConfigured: boolean;
  /** Zen billing sync state. */
  billingLastSuccessAt: number | null;
  billingLastError: string | null;
  billingLastErrorAt: number | null;
}

/** Zen pay-as-you-go credit balance. $0.00 and negative balances are valid. */
export interface OpenCodeCreditSnapshot {
  isAvailable: boolean;
  /** "oauth" | "cookie" */
  source: string;
  /** "prepaid" */
  billingMode: string;
  /** "pay-as-you-go" */
  mode: string;
  orgId: string | null;
  orgName: string | null;
  currency: string;
  balanceUsd: number;
  creditLimitUsd: number | null;
  availableUsd: number | null;
  sampledAt: number;
  /** Highest balance since the last top-up (balance-jump detection). */
  peakBalance?: string | null;
}

// ---------------------------------------------------------------------------
// Mistral
// ---------------------------------------------------------------------------

export interface MistralUsageTotals {
  totalTokens: number;
  newInputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  unpricedTokens: number;
  turns: number;
  sessions: number;
}

export interface MistralRecentSession {
  sessionId: string;
  title: string | null;
  model: string;
  projectLabel: string | null;
  totalTokens: number;
  costUsd: number;
  updatedAt: number;
}

export interface MistralNamedWindow {
  /** Stable quota key: `vibe_5h` | `vibe_week` | `vibe_month` | `vibe_seat_month` | `api_month`. */
  id: string;
  kind: "five_hour" | "weekly" | "monthly" | "seat_monthly" | string;
  label: string;
  window: LimitWindow;
  showMeter: boolean;
}

export interface MistralLimits {
  source:
    | "standard_api"
    | "web_cookie"
    | "console_trpc"
    | "local_only"
    | "not_configured"
    | string;
  status:
    | "ok"
    | "stale"
    | "unauthorized"
    | "rate_limited"
    | "unavailable"
    | "not_configured"
    | string;
  windows: MistralNamedWindow[];
  updatedAt: number | null;
  error: string | null;
  /** Account identity from the latest successful poll (null until then). */
  accountEmail: string | null;
  planName: string | null;
  orgName: string | null;
  workspaceName: string | null;
  /** Raw credential source: environment | keychain | vibe_env | vibe_keyring | vibe_oidc | cookie | none. */
  credentialSource: string | null;
}

export interface MistralSnapshot {
  totals: MistralUsageTotals;
  models: ModelUsage[];
  daily: DailyUsage[];
  recentSessions: MistralRecentSession[];
  limits: MistralLimits;
  sync: ClaudeSync;
  /** True when at least one Mistral credential is configured. */
  configured: boolean;
}

/** Combined Mistral billing sample. `$0.00` and negative balances are valid. */
export interface MistralBalanceSnapshot {
  isAvailable: boolean;
  currency: string;
  /** `FREE` | `INDIVIDUAL` | `EDU` | `TEAM` | `Enterprise`. */
  planName: string | null;
  enterprise: boolean;
  paygEnabled: boolean;
  vibePaygEnabled: boolean;
  /** Auth capabilities active in this sample. */
  hasStandardAccess: boolean;
  hasAdminAccess: boolean;
  hasCookieAccess: boolean;
  /** Included API monthly budget (Standard API / Cookie). */
  apiBudgetInitial: number | null;
  apiBudgetUsed: number | null;
  apiBudgetRemaining: number | null;
  apiBudgetUsedPct: number | null;
  apiBudgetResetsAt: number | null;
  /** Included Vibe monthly budget (Standard API / Cookie). */
  vibeBudgetInitial: number | null;
  vibeBudgetUsed: number | null;
  vibeBudgetRemaining: number | null;
  vibeBudgetUsedPct: number | null;
  vibeBudgetResetsAt: number | null;
  /** Prepaid wallet credit balance (Admin web cookie). */
  walletCreditsRemaining: number | null;
  walletCurrency: string | null;
  /** Org PAYG monthly overage spending cap (Admin API). */
  adminCapLimit: number | null;
  adminCapUsed: number | null;
  adminCapNoLimit: boolean | null;
  adminCapReached: boolean | null;
  adminCapCurrency: string | null;
  adminPaymentFailure: boolean | null;
  /** Serialized rate limits / seat summary for the details view (Admin API). */
  adminRps: number | null;
  adminRateLimitsJson: string | null;
  adminSeatSummaryJson: string | null;
  /** Active spending limits and block status (Standard + Admin). */
  spendingLimitsJson: string | null;
  apiBlockedReason: string | null;
  apiBlockedMessage: string | null;
  vibeBlockedReason: string | null;
  vibeBlockedMessage: string | null;
  sampleAt: number;
}

export interface MistralKeySlot {
  configured: boolean;
  source:
    | "environment"
    | "keychain"
    | "vibe_env"
    | "vibe_keyring"
    | "vibe_oidc"
    | "vibe_oidc_expired"
    | "vibe_oidc_sealed"
    | "none"
    | null;
  /** Best-effort account identity decoded locally from the credential. */
  accountEmail: string | null;
}

/** Redacted presence + source for each Mistral credential slot. */
export interface MistralKeyStatus {
  standard: MistralKeySlot;
  admin: MistralKeySlot;
  cookie: MistralKeySlot;
}

/** Hourly/daily token-usage buckets for the Mistral usage card chart. */
export interface MistralUsageRange {
  since: number;
  until: number;
  bucket: "hour" | "day";
  buckets: ClaudeUsageBucket[];
}

export interface MistralDetailRow {
  key: string;
  label: string;
  sublabel: string | null;
  /** Origin of the underlying turns: `vibe_v3` | `vibe_v2` | `vibe_legacy`. */
  sourceKind: string | null;
  totalTokens: number;
  cacheHitRate: number;
  apiValueUsd: number;
  turns: number;
  sessions: number;
}

export interface MistralDetails {
  sessions: MistralRecentSession[];
  projects: MistralDetailRow[];
  models: ModelUsage[];
  limits: MistralNamedWindow[];
  since: number;
  until: number;
}
