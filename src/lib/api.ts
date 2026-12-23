import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-shell";

import {
  mockAntigravityDetails,
  mockAntigravityStatus,
  mockAntigravityUsage,
  mockBalanceHistory,
  mockClaudeDetails,
  mockClaudeStatus,
  mockClaudeUsage,
  mockCodexDetails,
  mockCodexStatus,
  mockCodexUsage,
  mockCopilotBalanceHistory,
  mockCopilotBillingStatus,
  mockCopilotCreditSnapshot,
  mockCopilotDetails,
  mockCopilotDeviceLoginState,
  mockCopilotStatus,
  mockCopilotUsage,
  mockCoreSnapshot,
  mockDayUsageDetail,
  mockDeepSeekStatus,
  mockGeminiDetails,
  mockGeminiStatus,
  mockGeminiUsage,
  mockGoogleLoginState,
  mockMistralBalanceHistory,
  mockMistralDetails,
  mockMistralKeyStatus,
  mockMistralUsage,
  mockOpenCodeBalanceHistory,
  mockOpenCodeCreditSnapshot,
  mockOpenCodeDetails,
  mockOpenCodeStatus,
  mockOpenCodeUsage,
  mockOpenRouterBalanceHistory,
  mockOpenRouterStatus,
  mockSettingsView,
  mockModelCatalog,
  mockModelPerformance,
  mockModelUsageRange,
  mockSpeedSummary,
  mockDeleteModelData,
  mockMergeModels,
  mockRequestFilterOptions,
  mockCountRequests,
  mockExportRequests,
} from "./mock";
import type {
  AntigravityDetails,
  AntigravityStatus,
  AntigravityUsageRange,
  BalanceSnapshot,
  ClaudeDetails,
  ClaudeDetailsTab,
  ClaudeStatus,
  ClaudeUsageRange,
  ClearDataResult,
  CodexDetails,
  CodexStatus,
  CodexUsageRange,
  CopilotBillingStatus,
  CopilotCreditSnapshot,
  CopilotDetails,
  CopilotDeviceLoginPrompt,
  CopilotDeviceLoginState,
  CopilotStatus,
  CopilotUsageRange,
  DayUsageDetail,
  DashboardSummary,
  DeepSeekStatus,
  GeminiDetails,
  GeminiStatus,
  GeminiUsageRange,
  GoogleLoginState,
  LogExportResult,
  ModelCatalogEntry,
  ModelMutationResult,
  ModelPerformance,
  ModelRef,
  ModelUsage,
  MistralDetails,
  MistralKeyStatus,
  MistralUsageRange,
  OpenCodeCreditSnapshot,
  OpenCodeDetails,
  OpenCodeStatus,
  OpenCodeUsageRange,
  OpenRouterSnapshot,
  OpenRouterStatus,
  RefreshResult,
  RequestCount,
  RequestExportResult,
  RequestFilterOptions,
  RequestFilters,
  RequestSource,
  Settings,
  SettingsView,
  SpeedSummary,
} from "./types";

export const isTauri =
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const delay = (milliseconds: number) =>
  new Promise((resolve) => window.setTimeout(resolve, milliseconds));

/**
 * Returns the core-owned snapshot, building it if absent. This is the single
 * data path for both windows; there is no per-window range parameter.
 */
export async function getCoreSnapshot(): Promise<DashboardSummary> {
  if (!isTauri) {
    await delay(120);
    return mockCoreSnapshot();
  }
  return invoke<DashboardSummary>("get_core_snapshot");
}

/**
 * Unified manual refresh. Produces at most one DeepSeek network call and
 * returns the fresh snapshot plus any non-fatal DeepSeek error.
 */
export async function refreshCore(): Promise<RefreshResult> {
  if (!isTauri) {
    await delay(500);
    return {
      snapshot: mockCoreSnapshot(),
      deepseekError: null,
      copilotBillingError: null,
      opencodeError: null,
      opencodeBillingError: null,
      openrouterError: null,
      mistralError: null,
    };
  }
  return invoke<RefreshResult>("refresh_core");
}

/**
 * Subscribes to core snapshot events. The handler receives the full
 * `DashboardSummary` payload. Returns an unsubscribe function.
 */
export async function subscribeToCoreSnapshot(
  handler: (snapshot: DashboardSummary) => void,
): Promise<() => void> {
  if (!isTauri) return () => undefined;
  return listen<DashboardSummary>("core-snapshot", (event) => {
    handler(event.payload);
  });
}

/**
 * @deprecated Use `getCoreSnapshot`. Kept for one release so older UI builds
 * keep working; it ignores `days` and always returns the core-owned range.
 */
export async function getDashboard(_days = 30): Promise<DashboardSummary> {
  return getCoreSnapshot();
}

export async function getSettings(): Promise<SettingsView> {
  if (!isTauri) {
    await delay(80);
    return mockSettingsView;
  }
  return invoke<SettingsView>("get_settings");
}

export async function saveSettings(settings: Settings): Promise<SettingsView> {
  if (!isTauri) {
    await delay(220);
    return {
      settings,
      hasDeepseekApiKey: true,
      deepseekKeySource: "keychain",
      deepseekKeyError: null,
      restartRequired: false,
      proxyError: null,
      proxy: {
        running:
          settings.ollamaEnabled ||
          settings.radianceEnabled ||
          settings.llamacppEnabled ||
          settings.vllmEnabled ||
          settings.strataEnabled ||
          settings.magnitudeEnabled ||
          settings.moltraEnabled,
        enabledCount:
          (settings.ollamaEnabled ? 1 : 0) +
          (settings.radianceEnabled ? 1 : 0) +
          (settings.llamacppEnabled ? 1 : 0) +
          (settings.vllmEnabled ? 1 : 0) +
          (settings.strataEnabled ? 1 : 0) +
          (settings.magnitudeEnabled ? 1 : 0) +
          (settings.moltraEnabled ? 1 : 0),
        runningCount:
          (settings.ollamaEnabled ? 1 : 0) +
          (settings.radianceEnabled ? 1 : 0) +
          (settings.llamacppEnabled ? 1 : 0) +
          (settings.vllmEnabled ? 1 : 0) +
          (settings.strataEnabled ? 1 : 0) +
          (settings.magnitudeEnabled ? 1 : 0) +
          (settings.moltraEnabled ? 1 : 0),
        bindAddress: `${settings.proxyExposeLan ? "0.0.0.0" : "127.0.0.1"}:${
          settings.ollamaEnabled
            ? settings.proxyPort
            : settings.radianceEnabled
              ? settings.radianceProxyPort
              : settings.llamacppEnabled
                ? settings.llamacppProxyPort
                : settings.vllmEnabled
                  ? settings.vllmProxyPort
                  : settings.strataEnabled
                    ? settings.strataProxyPort
                    : settings.magnitudeEnabled
                      ? settings.magnitudeProxyPort
                      : settings.moltraProxyPort
        }`,
        upstreamUrl: settings.ollamaEnabled
          ? settings.upstreamUrl
          : settings.radianceEnabled
            ? settings.radianceUpstreamUrl
            : settings.llamacppEnabled
              ? settings.llamacppUpstreamUrl
              : settings.vllmEnabled
                ? settings.vllmUpstreamUrl
                : settings.strataEnabled
                  ? settings.strataUpstreamUrl
                  : settings.magnitudeEnabled
                    ? settings.magnitudeUpstreamUrl
                    : settings.moltraUpstreamUrl,
        error: null,
        engines: [
          {
            engine: "ollama",
            enabled: settings.ollamaEnabled,
            running: settings.ollamaEnabled,
            bindAddress: `${settings.proxyExposeLan ? "0.0.0.0" : "127.0.0.1"}:${settings.proxyPort}`,
            upstreamUrl: settings.upstreamUrl,
            error: null,
          },
          {
            engine: "radiance",
            enabled: settings.radianceEnabled,
            running: settings.radianceEnabled,
            bindAddress: `${settings.proxyExposeLan ? "0.0.0.0" : "127.0.0.1"}:${settings.radianceProxyPort}`,
            upstreamUrl: settings.radianceUpstreamUrl,
            error: null,
          },
          {
            engine: "llamacpp",
            enabled: settings.llamacppEnabled,
            running: settings.llamacppEnabled,
            bindAddress: `${settings.proxyExposeLan ? "0.0.0.0" : "127.0.0.1"}:${settings.llamacppProxyPort}`,
            upstreamUrl: settings.llamacppUpstreamUrl,
            error: null,
          },
          {
            engine: "vllm",
            enabled: settings.vllmEnabled,
            running: settings.vllmEnabled,
            bindAddress: `${settings.proxyExposeLan ? "0.0.0.0" : "127.0.0.1"}:${settings.vllmProxyPort}`,
            upstreamUrl: settings.vllmUpstreamUrl,
            error: null,
          },
          {
            engine: "strata",
            enabled: settings.strataEnabled,
            running: settings.strataEnabled,
            bindAddress: `${settings.proxyExposeLan ? "0.0.0.0" : "127.0.0.1"}:${settings.strataProxyPort}`,
            upstreamUrl: settings.strataUpstreamUrl,
            error: null,
          },
          {
            engine: "magnitude",
            enabled: settings.magnitudeEnabled,
            running: settings.magnitudeEnabled,
            bindAddress: `${settings.proxyExposeLan ? "0.0.0.0" : "127.0.0.1"}:${settings.magnitudeProxyPort}`,
            upstreamUrl: settings.magnitudeUpstreamUrl,
            error: null,
          },
          {
            engine: "moltra",
            enabled: settings.moltraEnabled,
            running: settings.moltraEnabled,
            bindAddress: `${settings.proxyExposeLan ? "0.0.0.0" : "127.0.0.1"}:${settings.moltraProxyPort}`,
            upstreamUrl: settings.moltraUpstreamUrl,
            error: null,
          },
        ],
      },
      launchAtLoginSupported: true,
      launchAtLoginError: null,
      claudeDetected: true,
      claudeConfigDirResolved: "~/.claude",
      codexDetected: true,
      codexConfigDirResolved: "~/.codex",
      hasCopilotOauthToken: true,
      hasCopilotBillingPat: false,
      copilotKeyError: null,
      opencodeDetected: true,
      opencodeConfigDirResolved: "~/.local/share/opencode",
      hasOpencodeApiKey: false,
      hasOpencodeConsoleCookie: false,
      hasOpenrouterApiKey: true,
      openrouterKeySource: "keychain",
      openrouterKeyError: null,
    };
  }
  return invoke<SettingsView>("save_settings", { settings });
}

export async function saveDeepSeekApiKey(
  apiKey: string | null,
): Promise<SettingsView> {
  if (!isTauri) {
    await delay(180);
    return {
      ...mockSettingsView,
      hasDeepseekApiKey: Boolean(apiKey),
      deepseekKeySource: apiKey ? "keychain" : null,
      deepseekKeyError: null,
    };
  }
  return invoke<SettingsView>("save_deepseek_api_key", { apiKey });
}

export async function retryDeepSeekKeychain(): Promise<SettingsView> {
  if (!isTauri) {
    await delay(180);
    return { ...mockSettingsView, deepseekKeyError: null };
  }
  return invoke<SettingsView>("retry_deepseek_keychain");
}

export async function getDeepSeekStatus(): Promise<DeepSeekStatus> {
  if (!isTauri) {
    await delay(80);
    return mockDeepSeekStatus;
  }
  return invoke<DeepSeekStatus>("get_deepseek_status");
}

export async function getBalanceHistory({
  currency,
  since,
  until,
}: {
  currency: string;
  since: number;
  until: number;
}): Promise<BalanceSnapshot[]> {
  if (!isTauri) {
    await delay(120);
    return mockBalanceHistory(since, until, currency);
  }
  return invoke<BalanceSnapshot[]>("get_balance_history", {
    currency,
    since,
    until,
  });
}

export async function clearUsageData(): Promise<ClearDataResult> {
  if (!isTauri) {
    await delay(250);
    return {
      ollamaLogs: 1284,
      deepseekBalances: 96,
      claudeTurns: 42,
      claudeLimitSamples: 18,
      codexTurns: 36,
      codexLimitSamples: 14,
      copilotTurns: 27,
      copilotLimitSamples: 9,
      copilotCreditBalances: 5,
      opencodeTurns: 31,
      opencodeLimitSamples: 12,
      opencodeCreditBalances: 7,
      openrouterBalances: 5,
    };
  }
  return invoke<ClearDataResult>("clear_usage_data");
}

/**
 * Lazy, read-only per-hour breakdown for one local calendar day. Not part of
 * the core snapshot; computed on demand for the day drill-down panel.
 */
export async function getDayUsageDetail(date: string): Promise<DayUsageDetail> {
  if (!isTauri) {
    await delay(120);
    return mockDayUsageDetail(date);
  }
  return invoke<DayUsageDetail>("get_day_usage_detail", { date });
}

export async function getModelCatalog(): Promise<ModelCatalogEntry[]> {
  if (!isTauri) {
    await delay(80);
    return mockModelCatalog();
  }
  return invoke<ModelCatalogEntry[]>("get_model_catalog");
}

export async function getModelUsageRange(
  since: number,
  until: number,
): Promise<ModelUsage[]> {
  if (!isTauri) {
    await delay(100);
    return mockModelUsageRange(since, until);
  }
  return invoke<ModelUsage[]>("get_model_usage_range", { since, until });
}

/**
 * Lazy, read-only per-model performance payload. Covers every distinct model
 * ever recorded (not the snapshot's top-12) when `since`/`until` are omitted,
 * or models active within `[since, until)` when provided.
 */
export async function getModelPerformance(
  since?: number,
  until?: number,
): Promise<ModelPerformance> {
  if (!isTauri) {
    await delay(120);
    return mockModelPerformance(since, until);
  }
  return invoke<ModelPerformance>("get_model_performance", {
    since: since ?? null,
    until: until ?? null,
  });
}

/**
 * Lazy overall-speed summary for an arbitrary `[since, until)` window. The
 * Model speed card uses it to follow the dashboard's selected day and
 * Day/Week/Month range. Not part of the core snapshot; the widget never calls
 * it.
 */
export async function getSpeedSummary(
  since: number,
  until: number,
): Promise<SpeedSummary> {
  if (!isTauri) {
    await delay(120);
    return mockSpeedSummary(since, until);
  }
  return invoke<SpeedSummary>("get_speed_summary", { since, until });
}

export async function deleteModelData(
  models: ModelRef[],
): Promise<ModelMutationResult> {
  if (!isTauri) {
    await delay(180);
    return mockDeleteModelData(models);
  }
  return invoke<ModelMutationResult>("delete_model_data", { models });
}

export async function mergeModels(
  sources: ModelRef[],
  target: ModelRef,
): Promise<ModelMutationResult> {
  if (!isTauri) {
    await delay(180);
    return mockMergeModels(sources, target);
  }
  return invoke<ModelMutationResult>("merge_models", {
    sources,
    target,
  });
}

/** Distinct models and endpoints for the export filter dropdowns. */
export async function getRequestFilterOptions(
  source: RequestSource = "ollama",
): Promise<RequestFilterOptions> {
  if (!isTauri) {
    await delay(80);
    return mockRequestFilterOptions(source);
  }
  return invoke<RequestFilterOptions>("get_request_filter_options", { source });
}

export async function getClaudeUsage({
  since,
  until,
  bucket,
}: {
  since: number;
  until: number;
  bucket: "hour" | "day";
}): Promise<ClaudeUsageRange> {
  if (!isTauri) {
    await delay(100);
    return mockClaudeUsage(since, until, bucket);
  }
  return invoke<ClaudeUsageRange>("get_claude_usage", { since, until, bucket });
}

export async function getClaudeDetails({
  since,
  until,
  tab,
}: {
  since: number;
  until: number;
  tab: ClaudeDetailsTab;
}): Promise<ClaudeDetails> {
  if (!isTauri) {
    await delay(100);
    return mockClaudeDetails(since, until, tab);
  }
  return invoke<ClaudeDetails>("get_claude_details", { since, until, tab });
}

export async function getClaudeStatus(): Promise<ClaudeStatus> {
  if (!isTauri) {
    await delay(80);
    return mockClaudeStatus();
  }
  return invoke<ClaudeStatus>("get_claude_status");
}

export async function exportClaudeDetails({
  since,
  until,
  tab,
}: {
  since: number;
  until: number;
  tab: ClaudeDetailsTab;
}): Promise<RequestExportResult> {
  if (!isTauri) {
    await delay(200);
    const details = mockClaudeDetails(since, until, tab);
    const header =
      "tab,label,sublabel,total_tokens,cache_hit_rate,api_value_usd,turns,sessions";
    const lines = details.rows.map((r) =>
      [
        tab,
        JSON.stringify(r.label),
        JSON.stringify(r.sublabel ?? ""),
        r.totalTokens,
        r.cacheHitRate.toFixed(4),
        r.apiValueUsd.toFixed(6),
        r.turns,
        r.sessions,
      ].join(","),
    );
    const fileName = `claude-${tab}.csv`;
    triggerBlobDownload([header, ...lines].join("\n"), fileName);
    return {
      path: fileName,
      fileName,
      rows: details.rows.length,
      since,
      until,
    };
  }
  return invoke<RequestExportResult>("export_claude_details", {
    since,
    until,
    tab,
  });
}

export async function getCodexUsage({
  since,
  until,
  bucket,
}: {
  since: number;
  until: number;
  bucket: "hour" | "day";
}): Promise<CodexUsageRange> {
  if (!isTauri) {
    await delay(100);
    return mockCodexUsage(since, until, bucket);
  }
  return invoke<CodexUsageRange>("get_codex_usage", { since, until, bucket });
}

export async function getCodexDetails({
  since,
  until,
  tab,
}: {
  since: number;
  until: number;
  tab: ClaudeDetailsTab;
}): Promise<CodexDetails> {
  if (!isTauri) {
    await delay(100);
    return mockCodexDetails(since, until, tab);
  }
  return invoke<CodexDetails>("get_codex_details", { since, until, tab });
}

export async function getCodexStatus(): Promise<CodexStatus> {
  if (!isTauri) {
    await delay(80);
    return mockCodexStatus();
  }
  return invoke<CodexStatus>("get_codex_status");
}

export async function exportCodexDetails({
  since,
  until,
  tab,
}: {
  since: number;
  until: number;
  tab: ClaudeDetailsTab;
}): Promise<RequestExportResult> {
  if (!isTauri) {
    await delay(200);
    const details = mockCodexDetails(since, until, tab);
    const header =
      "tab,label,sublabel,total_tokens,reasoning_tokens,cache_hit_rate,api_value_usd,turns,sessions";
    const lines = details.rows.map((r) =>
      [
        tab,
        JSON.stringify(r.label),
        JSON.stringify(r.sublabel ?? ""),
        r.totalTokens,
        r.reasoningTokens,
        r.cacheHitRate.toFixed(4),
        r.apiValueUsd.toFixed(6),
        r.turns,
        r.sessions,
      ].join(","),
    );
    const fileName = `codex-${tab}.csv`;
    triggerBlobDownload([header, ...lines].join("\n"), fileName);
    return {
      path: fileName,
      fileName,
      rows: details.rows.length,
      since,
      until,
    };
  }
  return invoke<RequestExportResult>("export_codex_details", {
    since,
    until,
    tab,
  });
}

export async function getCopilotUsage({
  since,
  until,
  bucket,
}: {
  since: number;
  until: number;
  bucket: "hour" | "day";
}): Promise<CopilotUsageRange> {
  if (!isTauri) {
    await delay(100);
    return mockCopilotUsage(since, until, bucket);
  }
  return invoke<CopilotUsageRange>("get_copilot_usage", {
    since,
    until,
    bucket,
  });
}

export async function getCopilotDetails({
  since,
  until,
  tab,
}: {
  since: number;
  until: number;
  tab: ClaudeDetailsTab;
}): Promise<CopilotDetails> {
  if (!isTauri) {
    await delay(100);
    return mockCopilotDetails(since, until, tab);
  }
  return invoke<CopilotDetails>("get_copilot_details", { since, until, tab });
}

export async function getCopilotStatus(): Promise<CopilotStatus> {
  if (!isTauri) {
    await delay(80);
    return mockCopilotStatus();
  }
  return invoke<CopilotStatus>("get_copilot_status");
}

export async function exportCopilotDetails({
  since,
  until,
  tab,
}: {
  since: number;
  until: number;
  tab: ClaudeDetailsTab;
}): Promise<RequestExportResult> {
  if (!isTauri) {
    await delay(200);
    const details = mockCopilotDetails(since, until, tab);
    const header =
      "tab,label,sublabel,source_kinds,total_tokens,reasoning_tokens,cache_hit_rate,api_value_usd,turns,sessions";
    const lines = details.rows.map((r) =>
      [
        tab,
        JSON.stringify(r.label),
        JSON.stringify(r.sublabel ?? ""),
        JSON.stringify(r.sourceKind ?? ""),
        r.totalTokens,
        r.reasoningTokens,
        r.cacheHitRate.toFixed(4),
        r.apiValueUsd.toFixed(6),
        r.turns,
        r.sessions,
      ].join(","),
    );
    const fileName = `copilot-${tab}.csv`;
    triggerBlobDownload([header, ...lines].join("\n"), fileName);
    return {
      path: fileName,
      fileName,
      rows: details.rows.length,
      since,
      until,
    };
  }
  return invoke<RequestExportResult>("export_copilot_details", {
    since,
    until,
    tab,
  });
}

/**
 * Starts a GitHub Device Flow sign-in for the active Copilot host. In the
 * browser a synthetic prompt is returned so the sign-in dialog renders.
 */
export async function startCopilotDeviceLogin(
  enterpriseHost?: string | null,
): Promise<CopilotDeviceLoginPrompt> {
  if (!isTauri) {
    await delay(150);
    return {
      deviceCode: "mock-device-code",
      userCode: "TFLOW-MOCK",
      verificationUri: "https://github.com/login/device",
      expiresIn: 900,
      interval: 5,
    };
  }
  return invoke<CopilotDeviceLoginPrompt>("start_copilot_device_login", {
    enterpriseHost: enterpriseHost ?? null,
  });
}

export async function getCopilotDeviceLoginStatus(): Promise<CopilotDeviceLoginState> {
  if (!isTauri) {
    await delay(80);
    return mockCopilotDeviceLoginState();
  }
  return invoke<CopilotDeviceLoginState>("get_copilot_device_login_status");
}

export async function cancelCopilotDeviceLogin(): Promise<void> {
  if (!isTauri) return;
  return invoke<void>("cancel_copilot_device_login");
}

/** Removes the TokenFlow-managed Copilot OAuth token for the active host. */
export async function signOutCopilot(): Promise<SettingsView> {
  if (!isTauri) {
    await delay(100);
    return mockSettingsView;
  }
  return invoke<SettingsView>("sign_out_copilot");
}

/** Re-reads both Copilot keychain credentials after a transient failure. */
export async function retryCopilotKeychain(): Promise<SettingsView> {
  if (!isTauri) {
    await delay(100);
    return mockSettingsView;
  }
  return invoke<SettingsView>("retry_copilot_keychain");
}

/**
 * Stores (or removes, when `pat` is null) the Fine-Grained Copilot billing
 * PAT. The secret is written to the OS keychain only and never crosses IPC.
 */
export async function saveCopilotBillingPat(
  pat: string | null,
): Promise<SettingsView> {
  if (!isTauri) {
    await delay(200);
    return {
      ...mockSettingsView,
      hasCopilotBillingPat: Boolean(pat),
      copilotKeyError: null,
    };
  }
  return invoke<SettingsView>("save_copilot_billing_pat", { pat });
}

/** Billing-poll status for the Settings screen. */
export async function getCopilotBillingStatus(): Promise<CopilotBillingStatus> {
  if (!isTauri) {
    await delay(80);
    return mockCopilotBillingStatus();
  }
  return invoke<CopilotBillingStatus>("get_copilot_billing_status");
}

/** Copilot credit-balance points for the shared BalanceChart. */
export async function getCopilotBalanceHistory({
  since,
  until,
}: {
  since: number;
  until: number;
}): Promise<BalanceSnapshot[]> {
  if (!isTauri) {
    await delay(120);
    return mockCopilotBalanceHistory(since, until);
  }
  return invoke<BalanceSnapshot[]>("get_copilot_balance_history", {
    since,
    until,
  });
}

/** Forces an immediate Copilot billing poll (manual refresh). */
export async function refreshCopilotBilling(): Promise<CopilotCreditSnapshot | null> {
  if (!isTauri) {
    await delay(400);
    return mockCopilotCreditSnapshot();
  }
  return invoke<CopilotCreditSnapshot | null>("refresh_copilot_billing");
}

// ---------------------------------------------------------------------------
// Antigravity
// ---------------------------------------------------------------------------

/** Manual rescan of the local Antigravity conversation stores. */
export async function refreshAntigravityUsage(): Promise<DashboardSummary> {
  if (!isTauri) {
    await delay(300);
    return mockCoreSnapshot();
  }
  return invoke<DashboardSummary>("refresh_antigravity_usage");
}

/** Forced quota poll via the configured source precedence (RPC → CLI → OAuth). */
export async function refreshAntigravityLimits(): Promise<string | null> {
  if (!isTauri) {
    await delay(300);
    return null;
  }
  return invoke<string | null>("refresh_antigravity_limits");
}

export async function getAntigravityUsage({
  since,
  until,
  bucket,
}: {
  since: number;
  until: number;
  bucket: "hour" | "day";
}): Promise<AntigravityUsageRange> {
  if (!isTauri) {
    await delay(100);
    return mockAntigravityUsage(since, until, bucket);
  }
  return invoke<AntigravityUsageRange>("get_antigravity_usage", {
    since,
    until,
    bucket,
  });
}

export async function getAntigravityDetails({
  since,
  until,
  tab,
}: {
  since: number;
  until: number;
  tab: ClaudeDetailsTab;
}): Promise<AntigravityDetails> {
  if (!isTauri) {
    await delay(100);
    return mockAntigravityDetails(since, until, tab);
  }
  return invoke<AntigravityDetails>("get_antigravity_details", {
    since,
    until,
    tab,
  });
}

export async function getAntigravityStatus(): Promise<AntigravityStatus> {
  if (!isTauri) {
    await delay(80);
    return mockAntigravityStatus();
  }
  return invoke<AntigravityStatus>("get_antigravity_status");
}

export async function exportAntigravityDetails({
  since,
  until,
  tab,
}: {
  since: number;
  until: number;
  tab: ClaudeDetailsTab;
}): Promise<RequestExportResult> {
  if (!isTauri) {
    await delay(200);
    const details = mockAntigravityDetails(since, until, tab);
    const header =
      "tab,label,sublabel,source_kinds,total_tokens,reasoning_tokens,cache_hit_rate,api_value_usd,turns,sessions";
    const lines = details.rows.map((r) =>
      [
        tab,
        JSON.stringify(r.label),
        JSON.stringify(r.sublabel ?? ""),
        JSON.stringify(r.sourceKind ?? ""),
        r.totalTokens,
        r.reasoningTokens,
        r.cacheHitRate.toFixed(4),
        r.apiValueUsd.toFixed(6),
        r.turns,
        r.sessions,
      ].join(","),
    );
    const fileName = `antigravity-${tab}.csv`;
    triggerBlobDownload([header, ...lines].join("\n"), fileName);
    return {
      path: fileName,
      fileName,
      rows: details.rows.length,
      since,
      until,
    };
  }
  return invoke<RequestExportResult>("export_antigravity_details", {
    since,
    until,
    tab,
  });
}

/**
 * Starts the optional Google PKCE loopback sign-in. The browser opens on the
 * local loopback redirect; no secret material crosses IPC.
 */
export async function startAntigravityGoogleLogin(): Promise<GoogleLoginState> {
  if (!isTauri) {
    await delay(150);
    return { status: "waiting_for_browser", error: null, accountEmail: null };
  }
  return invoke<GoogleLoginState>("start_antigravity_google_login");
}

export async function getAntigravityLoginState(): Promise<GoogleLoginState> {
  if (!isTauri) {
    await delay(80);
    return mockGoogleLoginState();
  }
  return invoke<GoogleLoginState>("get_antigravity_login_state");
}

export async function cancelAntigravityGoogleLogin(): Promise<void> {
  if (!isTauri) return;
  return invoke<void>("cancel_antigravity_google_login");
}

/** Removes the TokenFlow-managed Antigravity Google OAuth credential. */
export async function signOutAntigravity(): Promise<SettingsView> {
  if (!isTauri) {
    await delay(100);
    return mockSettingsView;
  }
  return invoke<SettingsView>("sign_out_antigravity");
}

// ---------------------------------------------------------------------------
// Gemini CLI
// ---------------------------------------------------------------------------

/** Manual rescan of the local Gemini CLI session files. */
export async function refreshGeminiUsage(): Promise<DashboardSummary> {
  if (!isTauri) {
    await delay(300);
    return mockCoreSnapshot();
  }
  return invoke<DashboardSummary>("refresh_gemini_usage");
}

/** Forced quota poll via local creds, keychain OAuth, or cloudcode API. */
export async function refreshGeminiLimits(): Promise<string | null> {
  if (!isTauri) {
    await delay(300);
    return null;
  }
  return invoke<string | null>("refresh_gemini_limits");
}

export async function getGeminiUsage({
  since,
  until,
  bucket,
}: {
  since: number;
  until: number;
  bucket: "hour" | "day";
}): Promise<GeminiUsageRange> {
  if (!isTauri) {
    await delay(100);
    return mockGeminiUsage(since, until, bucket);
  }
  return invoke<GeminiUsageRange>("get_gemini_usage", {
    since,
    until,
    bucket,
  });
}

export async function getGeminiDetails({
  since,
  until,
  tab,
}: {
  since: number;
  until: number;
  tab: ClaudeDetailsTab;
}): Promise<GeminiDetails> {
  if (!isTauri) {
    await delay(100);
    return mockGeminiDetails(since, until, tab);
  }
  return invoke<GeminiDetails>("get_gemini_details", { since, until, tab });
}

export async function getGeminiStatus(): Promise<GeminiStatus> {
  if (!isTauri) {
    await delay(80);
    return mockGeminiStatus();
  }
  return invoke<GeminiStatus>("get_gemini_status");
}

export async function exportGeminiDetails({
  since,
  until,
  tab,
}: {
  since: number;
  until: number;
  tab: ClaudeDetailsTab;
}): Promise<RequestExportResult> {
  if (!isTauri) {
    await delay(200);
    const details = mockGeminiDetails(since, until, tab);
    const header =
      "tab,label,sublabel,source_kinds,total_tokens,reasoning_tokens,cache_hit_rate,api_value_usd,turns,sessions";
    const lines = details.rows.map((r) =>
      [
        tab,
        JSON.stringify(r.label),
        JSON.stringify(r.sublabel ?? ""),
        JSON.stringify(r.sourceKind ?? ""),
        r.totalTokens,
        r.reasoningTokens,
        r.cacheHitRate.toFixed(4),
        r.apiValueUsd.toFixed(6),
        r.turns,
        r.sessions,
      ].join(","),
    );
    const fileName = `gemini-${tab}.csv`;
    triggerBlobDownload([header, ...lines].join("\n"), fileName);
    return {
      path: fileName,
      fileName,
      rows: details.rows.length,
      since,
      until,
    };
  }
  return invoke<RequestExportResult>("export_gemini_details", {
    since,
    until,
    tab,
  });
}

/** Starts the optional Google PKCE loopback sign-in for Gemini CLI. */
export async function startGeminiGoogleLogin(): Promise<GoogleLoginState> {
  if (!isTauri) {
    await delay(150);
    return { status: "waiting_for_browser", error: null, accountEmail: null };
  }
  return invoke<GoogleLoginState>("start_gemini_google_login");
}

export async function getGeminiLoginState(): Promise<GoogleLoginState> {
  if (!isTauri) {
    await delay(80);
    return mockGoogleLoginState();
  }
  return invoke<GoogleLoginState>("get_gemini_login_state");
}

export async function cancelGeminiGoogleLogin(): Promise<void> {
  if (!isTauri) return;
  return invoke<void>("cancel_gemini_google_login");
}

/** Removes the TokenFlow-managed Gemini Google OAuth credential. */
export async function signOutGemini(): Promise<SettingsView> {
  if (!isTauri) {
    await delay(100);
    return mockSettingsView;
  }
  return invoke<SettingsView>("sign_out_gemini");
}

// ---------------------------------------------------------------------------
// OpenCode
// ---------------------------------------------------------------------------

/** Manual rescan of the local OpenCode SQLite store. */
export async function refreshOpenCodeUsage(): Promise<DashboardSummary> {
  if (!isTauri) {
    await delay(300);
    return mockCoreSnapshot();
  }
  return invoke<DashboardSummary>("refresh_opencode_usage");
}

/** Forced OpenCode Go quota poll via the Zen usage API (or Console fallback). */
export async function refreshOpenCodeLimits(): Promise<string | null> {
  if (!isTauri) {
    await delay(300);
    return null;
  }
  return invoke<string | null>("refresh_opencode_limits");
}

/** Forced Zen pay-as-you-go credit balance poll. */
export async function refreshOpenCodeBilling(): Promise<OpenCodeCreditSnapshot | null> {
  if (!isTauri) {
    await delay(300);
    return mockOpenCodeCreditSnapshot();
  }
  return invoke<OpenCodeCreditSnapshot | null>("refresh_opencode_billing");
}

export async function getOpenCodeUsage({
  since,
  until,
  bucket,
}: {
  since: number;
  until: number;
  bucket: "hour" | "day";
}): Promise<OpenCodeUsageRange> {
  if (!isTauri) {
    await delay(100);
    return mockOpenCodeUsage(since, until, bucket);
  }
  return invoke<OpenCodeUsageRange>("get_opencode_usage", {
    since,
    until,
    bucket,
  });
}

export async function getOpenCodeDetails({
  since,
  until,
  tab,
}: {
  since: number;
  until: number;
  tab: ClaudeDetailsTab;
}): Promise<OpenCodeDetails> {
  if (!isTauri) {
    await delay(100);
    return mockOpenCodeDetails(since, until, tab);
  }
  return invoke<OpenCodeDetails>("get_opencode_details", {
    since,
    until,
    tab,
  });
}

export async function getOpenCodeStatus(): Promise<OpenCodeStatus> {
  if (!isTauri) {
    await delay(80);
    return mockOpenCodeStatus();
  }
  return invoke<OpenCodeStatus>("get_opencode_status");
}

export async function exportOpenCodeDetails({
  since,
  until,
  tab,
}: {
  since: number;
  until: number;
  tab: ClaudeDetailsTab;
}): Promise<RequestExportResult> {
  if (!isTauri) {
    await delay(200);
    const details = mockOpenCodeDetails(since, until, tab);
    const header =
      "tab,label,sublabel,source_kinds,total_tokens,reasoning_tokens,cache_hit_rate,api_value_usd,turns,sessions";
    const lines = details.rows.map((r) =>
      [
        tab,
        JSON.stringify(r.label),
        JSON.stringify(r.sublabel ?? ""),
        JSON.stringify(r.sourceKind ?? ""),
        r.totalTokens,
        r.reasoningTokens,
        r.cacheHitRate.toFixed(4),
        r.apiValueUsd.toFixed(6),
        r.turns,
        r.sessions,
      ].join(","),
    );
    const fileName = `opencode-${tab}.csv`;
    triggerBlobDownload([header, ...lines].join("\n"), fileName);
    return {
      path: fileName,
      fileName,
      rows: details.rows.length,
      since,
      until,
    };
  }
  return invoke<RequestExportResult>("export_opencode_details", {
    since,
    until,
    tab,
  });
}

export async function getOpenCodeBalanceHistory({
  since,
  until,
}: {
  since: number;
  until: number;
}): Promise<BalanceSnapshot[]> {
  if (!isTauri) {
    await delay(120);
    return mockOpenCodeBalanceHistory(since, until);
  }
  return invoke<BalanceSnapshot[]>("get_opencode_balance_history", {
    since,
    until,
  });
}

/** Stores (or clears with null) the optional TokenFlow-managed Go API key. */
export async function saveOpenCodeApiKey(
  apiKey: string | null,
): Promise<SettingsView> {
  if (!isTauri) {
    await delay(180);
    return {
      ...mockSettingsView,
      hasOpencodeApiKey: Boolean(apiKey),
    };
  }
  return invoke<SettingsView>("save_opencode_api_key", { apiKey });
}

/** Stores (or clears with null) the optional Console session cookie. */
export async function saveOpenCodeCookie(
  cookie: string | null,
): Promise<SettingsView> {
  if (!isTauri) {
    await delay(180);
    return {
      ...mockSettingsView,
      hasOpencodeConsoleCookie: Boolean(cookie),
    };
  }
  return invoke<SettingsView>("save_opencode_cookie", { cookie });
}

/** Stores (or clears with null) the TokenFlow-managed OpenRouter API key. */
export async function saveOpenRouterApiKey(
  apiKey: string | null,
): Promise<SettingsView> {
  if (!isTauri) {
    await delay(180);
    return {
      ...mockSettingsView,
      hasOpenrouterApiKey: Boolean(apiKey),
      openrouterKeySource: apiKey ? "keychain" : null,
      openrouterKeyError: null,
    };
  }
  return invoke<SettingsView>("save_openrouter_api_key", { apiKey });
}

/** Re-reads the OS keychain for the OpenRouter key after a storage problem. */
export async function retryOpenRouterKeychain(): Promise<SettingsView> {
  if (!isTauri) {
    await delay(180);
    return { ...mockSettingsView, openrouterKeyError: null };
  }
  return invoke<SettingsView>("retry_openrouter_keychain");
}

export async function getOpenRouterStatus(): Promise<OpenRouterStatus> {
  if (!isTauri) {
    await delay(80);
    return mockOpenRouterStatus();
  }
  return invoke<OpenRouterStatus>("get_openrouter_status");
}

/**
 * One-shot OpenRouter balance refresh routed through the refresh
 * coordinator. Returns the fresh snapshot, or null when OpenRouter is
 * disabled or no key is configured.
 */
export async function refreshOpenRouterBalance(): Promise<OpenRouterSnapshot | null> {
  if (!isTauri) {
    await delay(300);
    return mockOpenRouterStatus().latest;
  }
  return invoke<OpenRouterSnapshot | null>("refresh_openrouter_balance");
}

export async function getOpenRouterBalanceHistory({
  since,
  until,
}: {
  since: number;
  until: number;
}): Promise<BalanceSnapshot[]> {
  if (!isTauri) {
    await delay(120);
    return mockOpenRouterBalanceHistory(since, until);
  }
  return invoke<BalanceSnapshot[]>("get_openrouter_balance_history", {
    since,
    until,
  });
}

// ---------------------------------------------------------------------------
// Mistral
// ---------------------------------------------------------------------------

/** Stores (or clears with null) the TokenFlow-managed Mistral Standard API key. */
export async function saveMistralApiKey(
  apiKey: string | null,
): Promise<SettingsView> {
  if (!isTauri) {
    await delay(180);
    return { ...mockSettingsView };
  }
  return invoke<SettingsView>("save_mistral_api_key", { apiKey });
}

/** Removes the TokenFlow-managed Mistral Standard API key. */
export async function clearMistralApiKey(): Promise<SettingsView> {
  if (!isTauri) {
    await delay(180);
    return { ...mockSettingsView };
  }
  return invoke<SettingsView>("clear_mistral_api_key");
}

/** Stores (or clears with null) the optional Enterprise Admin API key. */
export async function saveMistralAdminApiKey(
  apiKey: string | null,
): Promise<SettingsView> {
  if (!isTauri) {
    await delay(180);
    return { ...mockSettingsView };
  }
  return invoke<SettingsView>("save_mistral_admin_api_key", { apiKey });
}

/** Removes the TokenFlow-managed Mistral Admin API key. */
export async function clearMistralAdminApiKey(): Promise<SettingsView> {
  if (!isTauri) {
    await delay(180);
    return { ...mockSettingsView };
  }
  return invoke<SettingsView>("clear_mistral_admin_api_key");
}

/** Stores (or clears with null) the optional Admin web session cookie. */
export async function saveMistralCookie(
  cookie: string | null,
): Promise<SettingsView> {
  if (!isTauri) {
    await delay(180);
    return { ...mockSettingsView };
  }
  return invoke<SettingsView>("save_mistral_cookie", { cookie });
}

/** Removes the TokenFlow-managed Mistral Admin web session cookie. */
export async function clearMistralCookie(): Promise<SettingsView> {
  if (!isTauri) {
    await delay(180);
    return { ...mockSettingsView };
  }
  return invoke<SettingsView>("clear_mistral_cookie");
}

/** Redacted presence + source for each Mistral credential slot. */
export async function getMistralKeyStatus(): Promise<MistralKeyStatus> {
  if (!isTauri) {
    await delay(80);
    return mockMistralKeyStatus();
  }
  return invoke<MistralKeyStatus>("get_mistral_key_status");
}

/**
 * Unthrottled manual refresh of Mistral billing/limits. Returns null on
 * success, or a non-fatal error message when the poll cycle failed.
 */
export async function refreshMistral(): Promise<string | null> {
  if (!isTauri) {
    await delay(300);
    return null;
  }
  return invoke<string | null>("refresh_mistral");
}

export async function getMistralBalanceHistory({
  since,
  until,
}: {
  since: number;
  until: number;
}): Promise<BalanceSnapshot[]> {
  if (!isTauri) {
    await delay(120);
    return mockMistralBalanceHistory(since, until);
  }
  return invoke<BalanceSnapshot[]>("get_mistral_balance_history", {
    since,
    until,
  });
}

export async function getMistralUsage({
  since,
  until,
  bucket,
}: {
  since: number;
  until: number;
  bucket: "hour" | "day";
}): Promise<MistralUsageRange> {
  if (!isTauri) {
    await delay(100);
    return mockMistralUsage(since, until, bucket);
  }
  return invoke<MistralUsageRange>("get_mistral_usage", {
    since,
    until,
    bucket,
  });
}

export async function getMistralDetails({
  since,
  until,
}: {
  since: number;
  until: number;
}): Promise<MistralDetails> {
  if (!isTauri) {
    await delay(100);
    return mockMistralDetails(since, until);
  }
  return invoke<MistralDetails>("get_mistral_details", {
    since,
    until,
  });
}

export async function exportMistralDetails({
  since,
  until,
  tab,
}: {
  since: number;
  until: number;
  tab: ClaudeDetailsTab;
}): Promise<RequestExportResult> {
  if (!isTauri) {
    await delay(200);
    const details = mockMistralDetails(since, until);
    let csv: string;
    let rows: number;

    if (tab === "sessions") {
      const header =
        "tab,session_id,title,model,project,total_tokens,cost_usd,updated_at";
      const lines = details.sessions.map((s) =>
        [
          tab,
          JSON.stringify(s.sessionId),
          JSON.stringify(s.title ?? ""),
          JSON.stringify(s.model),
          JSON.stringify(s.projectLabel ?? ""),
          s.totalTokens,
          s.costUsd.toFixed(6),
          s.updatedAt,
        ].join(","),
      );
      csv = [header, ...lines].join("\n");
      rows = details.sessions.length;
    } else if (tab === "projects") {
      const header =
        "tab,label,sublabel,source_kinds,total_tokens,cache_hit_rate,api_value_usd,turns,sessions";
      const lines = details.projects.map((r) =>
        [
          tab,
          JSON.stringify(r.label),
          JSON.stringify(r.sublabel ?? ""),
          JSON.stringify(r.sourceKind ?? ""),
          r.totalTokens,
          r.cacheHitRate.toFixed(4),
          r.apiValueUsd.toFixed(6),
          r.turns,
          r.sessions,
        ].join(","),
      );
      csv = [header, ...lines].join("\n");
      rows = details.projects.length;
    } else {
      const header =
        "tab,model,engine,new_input_tokens,output_tokens,context_tokens,cached_input_tokens,total_tokens,requests,cache_hit_rate";
      const lines = details.models.map((m) =>
        [
          tab,
          JSON.stringify(m.model),
          JSON.stringify(m.engine),
          m.newInputTokens,
          m.outputTokens,
          m.contextTokens,
          m.cachedInputTokens,
          m.totalTokens,
          m.requests,
          m.cacheHitRate.toFixed(4),
        ].join(","),
      );
      csv = [header, ...lines].join("\n");
      rows = details.models.length;
    }

    const fileName = `mistral-${tab}.csv`;
    triggerBlobDownload(csv, fileName);
    return {
      path: fileName,
      fileName,
      rows,
      since,
      until,
    };
  }
  return invoke<RequestExportResult>("export_mistral_details", {
    since,
    until,
    tab,
  });
}

export async function resizeWidget(
  height: number,
  ready?: boolean,
): Promise<number> {
  if (!isTauri) return height;
  return invoke<number>("resize_widget", { height, ready });
}

/** Live match count for the export dialog, with the resolved window. */
export async function countRequests(
  filters: RequestFilters,
): Promise<RequestCount> {
  if (!isTauri) {
    await delay(120);
    return mockCountRequests(filters);
  }
  return invoke<RequestCount>("count_requests", { filters });
}

/**
 * Exports the filtered request history to CSV. Under Tauri the file is
 * generated and saved in Rust under a `TokenFlow` subfolder of the Downloads
 * directory; in the browser the CSV is built in memory and downloaded via a Blob, returning a synthetic
 * result so the success UI renders identically.
 */
export async function exportRequests(
  filters: RequestFilters,
): Promise<RequestExportResult> {
  if (!isTauri) {
    await delay(250);
    const { csv, result } = mockExportRequests(filters);
    triggerBlobDownload(csv, result.fileName);
    return result;
  }
  return invoke<RequestExportResult>("export_requests", { filters });
}

/**
 * Exports the recent application logs (startup, proxy, database, and process
 * activity) to a text file in the TokenFlow data directory. Under Tauri, Rust
 * collects and writes the file and returns its path, line count, and size. In
 * the browser there is no client-side log file to read, so this throws a
 * clear error instead of pretending an export succeeded.
 */
export async function exportLogs(minutes: number): Promise<LogExportResult> {
  if (!isTauri) {
    throw new Error("Log export is only available in the desktop app.");
  }
  return invoke<LogExportResult>("export_logs", { minutes });
}

function triggerBlobDownload(csv: string, fileName: string): void {
  // A UTF-8 BOM so spreadsheet apps read non-ASCII model names correctly.
  const blob = new Blob(["\uFEFF", csv], { type: "text/csv;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = fileName;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export async function showMainWindow(): Promise<void> {
  if (!isTauri) return;
  await invoke("show_main_window");
}

export async function toggleWidget(visible?: boolean): Promise<boolean> {
  if (!isTauri) return Boolean(visible);
  return invoke<boolean>("toggle_widget", { visible });
}

/**
 * Tells the core that the widget page has rendered its first snapshot. The
 * core keeps the window hidden until this signal so a fresh webview is never
 * mapped with a blank frame.
 */
export async function markWidgetReady(): Promise<void> {
  if (!isTauri) return;
  await invoke("widget_ready");
}

export async function quitApp(): Promise<void> {
  if (!isTauri) return;
  await invoke("quit_app");
}

export async function openExternal(url: string): Promise<void> {
  if (!isTauri) {
    window.open(url, "_blank", "noopener,noreferrer");
    return;
  }
  await open(url);
}

export async function copyText(value: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(value);
    return true;
  } catch {
    const textarea = document.createElement("textarea");
    textarea.value = value;
    textarea.style.position = "fixed";
    textarea.style.opacity = "0";
    document.body.appendChild(textarea);
    textarea.focus();
    textarea.select();
    const copied = document.execCommand("copy");
    textarea.remove();
    return copied;
  }
}

export async function subscribeToWidgetShown(
  handler: () => void,
): Promise<() => void> {
  if (!isTauri) return () => undefined;
  return listen("widget-shown", handler);
}

export async function subscribeToWidgetHidden(
  handler: () => void,
): Promise<() => void> {
  if (!isTauri) return () => undefined;
  return listen("widget-hidden", handler);
}
