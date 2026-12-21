import type {
  AntigravityDetails,
  AntigravitySnapshot,
  AntigravityStatus,
  AntigravityUsageRange,
  BalanceSnapshot,
  ClaudeDetails,
  ClaudeDetailsTab,
  ClaudeSnapshot,
  ClaudeStatus,
  ClaudeUsageRange,
  CodexDetails,
  CodexSnapshot,
  CodexStatus,
  CodexUsageRange,
  CopilotBillingStatus,
  CopilotCreditSnapshot,
  CopilotDetails,
  CopilotDeviceLoginState,
  CopilotSnapshot,
  CopilotStatus,
  CopilotUsageRange,
  DailyUsage,
  DashboardSummary,
  DayUsageDetail,
  DeepSeekStatus,
  GeminiDetails,
  GeminiSnapshot,
  GeminiStatus,
  GeminiUsageRange,
  GoogleLoginState,
  ModelCatalogEntry,
  ModelHourlyUsage,
  ModelMutationResult,
  ModelPerformance,
  ModelPerformanceEntry,
  ModelRef,
  ModelUsage,
  MistralBalanceSnapshot,
  MistralDetails,
  MistralKeyStatus,
  MistralSnapshot,
  MistralUsageRange,
  OllamaLog,
  OpenCodeCreditSnapshot,
  OpenCodeDetails,
  OpenCodeSnapshot,
  OpenCodeStatus,
  OpenCodeUsageRange,
  OpenRouterSnapshot,
  OpenRouterStatus,
  RequestCount,
  RequestExportResult,
  RequestFilterOptions,
  RequestFilters,
  RequestSource,
  Settings,
  SettingsView,
  SpeedSummary,
} from "./types";
import { parseDateKey, toDateKey, todayKey } from "./format";

const MOCK_MODELS: Array<{
  name: string;
  engine:
    | "ollama"
    | "radiance"
    | "llamacpp"
    | "vllm"
    | "strata"
    | "magnitude"
    | "moltra";
  share: number;
}> = [
  { name: "llama3.2:latest", engine: "ollama", share: 0.36 },
  { name: "qwen3.8-27b-iq8r", engine: "radiance", share: 0.32 },
  { name: "qwen2.5-coder:7b", engine: "ollama", share: 0.2 },
  { name: "deepseek-r1:8b", engine: "radiance", share: 0.12 },
  {
    name: "qwen2.5-coder-14b-instruct-q4_k_m",
    engine: "llamacpp",
    share: 0.14,
  },
  {
    name: "meta-llama/Llama-3.1-8B-Instruct",
    engine: "vllm",
    share: 0.1,
  },
  { name: "qwen3.8-flash-next", engine: "strata", share: 0.08 },
  { name: "qwen3-30b-a3b", engine: "magnitude", share: 0.06 },
];

interface MockModel {
  name: string;
  engine: string;
  share: number;
  deleted: boolean;
}

// In-memory model state so the browser preview reflects delete/merge actions
// across the dashboard, models card, and day drill-down.
let mockModelState: MockModel[] = MOCK_MODELS.map((item) => ({
  name: item.name,
  engine: item.engine,
  share: item.share,
  deleted: false,
}));

// Monotonic revision for the mock snapshot. It must increase on every call so
// the snapshot revision guard accepts fresh mock payloads (a constant revision
// would be dropped after the first load).
let mockRev = 0;
function mockRevision(): number {
  mockRev += 1;
  return mockRev;
}

// Deterministic pseudo-random values keep the browser preview stable across
// refreshes. Real data always comes from the Rust backend.
function noise(seed: number): number {
  const value = Math.sin(seed * 12.9898 + 78.233) * 43_758.5453;
  return value - Math.floor(value);
}

// Stable numeric seed from a model name, so per-model jitter and speeds stay
// deterministic across calls and refreshes.
function mockSeed(text: string): number {
  let seed = 7;
  for (let i = 0; i < text.length; i += 1) {
    seed = (seed * 31 + text.charCodeAt(i)) % 1_000_003;
  }
  return seed;
}

function dateKeyDaysAgo(daysAgo: number): string {
  const date = new Date();
  date.setHours(12, 0, 0, 0);
  date.setDate(date.getDate() - daysAgo);
  return toDateKey(date);
}

function buildDaily(): DailyUsage[] {
  const daily: DailyUsage[] = [];

  for (let offset = 364; offset >= 0; offset -= 1) {
    const seed = 364 - offset;
    const weekday = new Date(
      new Date().setDate(new Date().getDate() - offset),
    ).getDay();
    const weekendFactor = weekday === 0 || weekday === 6 ? 0.35 : 1;
    const active = noise(seed) > 0.24;
    const total = active
      ? Math.floor((700 + noise(seed + 11) * 16_000) * weekendFactor)
      : 0;
    const newInput = Math.floor(total * (0.62 + noise(seed + 3) * 0.18));
    const output = Math.max(0, total - newInput);
    // Context is a per-request gauge, so the mock stores one peak prompt.
    const context = active
      ? newInput + Math.floor(newInput * (1.4 + noise(seed + 5) * 2.6)) + 512
      : 0;
    const cached = Math.floor(context * (0.18 + noise(seed + 7) * 0.5));

    daily.push({
      date: dateKeyDaysAgo(offset),
      newInputTokens: newInput,
      outputTokens: output,
      contextTokens: context,
      cachedInputTokens: cached,
      contextProcessedTokens: context,
      cachedProcessedTokens: cached,
      totalTokens: newInput + output,
      requests: active ? 1 + Math.floor(noise(seed + 17) * 9) : 0,
      cacheHitRate: context > 0 ? cached / context : 0,
    });
  }

  return daily;
}

function activeMockModels() {
  return mockModelState.filter((model) => !model.deleted);
}

function retainedMockShare() {
  return mockModelState.reduce(
    (sum, model) => (model.deleted ? sum : sum + model.share),
    0,
  );
}

function normalizeMockShares() {
  const retained = retainedMockShare();
  if (retained === 0) return [];
  // Deterministic per-model jitter on top of the configured share: without it
  // every model's usage is strictly proportional to its share, which reads as
  // an unnaturally linear split.
  const jittered = mockModelState
    .filter((model) => !model.deleted)
    .map((model) => {
      const factor = 0.55 + noise(mockSeed(model.name) + 21) * 0.9;
      return (model.share / retained) * factor;
    });
  const sum = jittered.reduce((total, value) => total + value, 0);
  return jittered.map((value) => value / sum);
}

// The daily series after accounting for deleted models: every day's token
// and request fields scale by the retained share. A merge does not change the
// retained share, so totals stay constant.
function mockDaily(): DailyUsage[] {
  const baseDaily = buildDaily();
  const retained = retainedMockShare();
  if (retained === 0) {
    return baseDaily.map((day) => ({
      ...day,
      newInputTokens: 0,
      outputTokens: 0,
      totalTokens: 0,
      requests: 0,
      contextProcessedTokens: 0,
      cachedProcessedTokens: 0,
    }));
  }
  return baseDaily.map((day) => ({
    ...day,
    newInputTokens: Math.floor(day.newInputTokens * retained),
    outputTokens: Math.floor(day.outputTokens * retained),
    totalTokens: Math.floor(day.totalTokens * retained),
    requests: Math.floor(day.requests * retained),
    contextProcessedTokens: Math.floor(day.contextProcessedTokens * retained),
    cachedProcessedTokens: Math.floor(day.cachedProcessedTokens * retained),
  }));
}

function buildModels(
  totalTokens: number,
  newInputTokens: number,
  totalRequests: number,
): ModelUsage[] {
  const active = activeMockModels();
  if (active.length === 0) return [];
  const shares = normalizeMockShares();

  // Largest-remainder allocation so the per-model totals sum exactly to the
  // grand totals (no token is lost to rounding).
  const totals = distribute(totalTokens, shares);
  const newInputs = distribute(newInputTokens, shares);
  const requests = distribute(totalRequests, shares);

  return active.map((model, index) => {
    const total = totals[index];
    const newInput = newInputs[index];
    const output = Math.max(0, total - newInput);
    const context = Math.floor(newInput * (2.2 + index * 0.6)) + 512;
    const cached = Math.floor(context * (0.24 + index * 0.07));
    return {
      model: model.name,
      engine: model.engine,
      newInputTokens: newInput,
      outputTokens: output,
      contextTokens: context,
      cachedInputTokens: cached,
      totalTokens: total,
      requests: requests[index],
      cacheHitRate: context > 0 ? Math.min(1, cached / context) : 0,
    };
  });
}

/**
 * Deterministically distributes `total` across `weights.length` slots weighted
 * by `weights`, using a largest-remainder allocation so the integer sum is
 * exactly `total`.
 */
function distribute(total: number, weights: number[]): number[] {
  if (total <= 0 || weights.length === 0)
    return new Array(weights.length).fill(0);
  const weightSum = weights.reduce((sum, weight) => sum + weight, 0);
  if (weightSum <= 0) return new Array(weights.length).fill(0);

  const raw = weights.map((weight) => (total * weight) / weightSum);
  const allocated = raw.map((value) => Math.floor(value));
  let remainder = total - allocated.reduce((sum, value) => sum + value, 0);

  const byFraction = raw
    .map((value, index) => ({ index, fraction: value - Math.floor(value) }))
    .sort((left, right) => right.fraction - left.fraction);

  let position = 0;
  while (remainder > 0) {
    allocated[byFraction[position % byFraction.length].index] += 1;
    remainder -= 1;
    position += 1;
  }

  return allocated;
}

/**
 * A deterministic 24-hour activity curve: low overnight, peaking in the late
 * morning and evening. Seeded per day so the browser preview is stable.
 */
function activityWeights(seed: number): number[] {
  const weights: number[] = [];
  for (let hour = 0; hour < 24; hour += 1) {
    const dayness = Math.sin(((hour - 6) / 24) * Math.PI * 2);
    weights.push(0.15 + Math.max(0, dayness) + noise(seed + hour) * 0.4);
  }
  return weights;
}

function seedForDateKey(date: string): number {
  let seed = 0;
  for (let index = 0; index < date.length; index += 1) {
    seed = (seed * 31 + date.charCodeAt(index)) % 1_000_000;
  }
  return seed;
}

function zeroedHours(): ModelHourlyUsage["hours"] {
  return new Array(24).fill(0).map((_, hour) => ({
    hour,
    newInputTokens: 0,
    outputTokens: 0,
    totalTokens: 0,
    requests: 0,
    contextProcessedTokens: 0,
    cachedProcessedTokens: 0,
    cacheHitRate: 0,
  }));
}

export function mockModelCatalog(): ModelCatalogEntry[] {
  const daily = mockDaily();
  const active = activeMockModels();
  if (active.length === 0) return [];

  const totalTokens = daily.reduce((sum, day) => sum + day.totalTokens, 0);
  const totalRequests = daily.reduce((sum, day) => sum + day.requests, 0);
  const recentDaily = daily.slice(-30);
  const recentTokens = recentDaily.reduce(
    (sum, day) => sum + day.totalTokens,
    0,
  );
  const recentRequests = recentDaily.reduce(
    (sum, day) => sum + day.requests,
    0,
  );

  const now = Date.now();
  const yearAgo = now - 365 * 24 * 60 * 60 * 1000;
  const shares = normalizeMockShares();

  // Largest-remainder allocation so the per-model figures sum exactly to the
  // all-time and recent grand totals.
  const tokensTotal = distribute(totalTokens, shares);
  const requestsTotal = distribute(totalRequests, shares);
  const tokensRecent = distribute(recentTokens, shares);
  const requestsRecent = distribute(recentRequests, shares);

  return active
    .map((model, index) => ({
      model: model.name,
      engine: model.engine,
      requestsTotal: requestsTotal[index],
      tokensTotal: tokensTotal[index],
      requestsRecent: requestsRecent[index],
      tokensRecent: tokensRecent[index],
      firstSeenAt: Math.floor(yearAgo / 1000),
      lastSeenAt: Math.floor(now / 1000),
    }))
    .sort(
      (a, b) => b.tokensTotal - a.tokensTotal || a.model.localeCompare(b.model),
    );
}

export function mockModelUsageRange(
  since: number,
  until: number,
): ModelUsage[] {
  const daily = mockDaily();
  const inWindow = daily.filter((day) => {
    const ts = Math.floor(parseDateKey(day.date).getTime() / 1000);
    return ts >= since && ts < until;
  });
  const totalTokens = inWindow.reduce((sum, day) => sum + day.totalTokens, 0);
  const newInputTokens = inWindow.reduce(
    (sum, day) => sum + day.newInputTokens,
    0,
  );
  const requests = inWindow.reduce((sum, day) => sum + day.requests, 0);
  if (requests === 0) return [];
  return buildModels(totalTokens, newInputTokens, requests);
}

/**
 * Deterministic per-model performance payload for the browser preview. Mirrors
 * the active mock models, adds one estimated-only model (to demo `~` and
 * `Approx`) and one inactive model with `requests: 0` and an older
 * `lastSeenAt` when unfiltered (`since`/`until` omitted).
 */
export function mockModelPerformance(
  since?: number,
  until?: number,
): ModelPerformance {
  const active = activeMockModels();
  const now = Math.floor(Date.now() / 1000);
  const shares = normalizeMockShares();
  const daily = mockDaily();
  const scopedDaily =
    since != null && until != null
      ? daily.filter((day) => {
          const ts = Math.floor(parseDateKey(day.date).getTime() / 1000);
          return ts >= since && ts < until;
        })
      : daily.slice(-30);
  const recentTokens = scopedDaily.reduce(
    (sum, day) => sum + day.totalTokens,
    0,
  );
  const recentRequests = scopedDaily.reduce(
    (sum, day) => sum + day.requests,
    0,
  );

  if (since != null && until != null && recentRequests === 0) {
    const days = Math.max(1, Math.round((until - since) / 86_400));
    return { rangeDays: days, models: [] };
  }

  const tokensRecent = distribute(recentTokens, shares);
  const requestsRecent = distribute(recentRequests, shares);

  const entries: ModelPerformanceEntry[] = active
    .map((model, index) => {
      const outputTokens = Math.round(tokensRecent[index] * 0.18);
      const newInputTokens = tokensRecent[index] - outputTokens;
      const promptTokens =
        newInputTokens / Math.max(0.05, 1 - 0.5 * noise(index + 9));
      const cacheHitRate = 1 - newInputTokens / Math.max(1, promptTokens);
      // Deterministic, varied tok/s per model; the last model is estimated-only.
      const estimatedOnly = index === active.length - 1;
      const seed = mockSeed(model.name);
      const generation = Math.round((24 + noise(seed + 1) * 64) * 10) / 10;
      const prefill = Math.round((320 + noise(seed + 2) * 2100) * 10) / 10;
      const timed = Math.round(requestsRecent[index] * 0.72);
      const estimated = Math.round(requestsRecent[index] * 0.14);
      return {
        model: model.name,
        engine: model.engine,
        requests: requestsRecent[index],
        newInputTokens,
        outputTokens,
        totalTokens: tokensRecent[index],
        cacheHitRate: Math.min(1, Math.max(0, cacheHitRate)),
        generationTokensPerSec: estimatedOnly ? null : generation,
        prefillTokensPerSec: estimatedOnly ? null : prefill,
        estimatedGenerationTokensPerSec: estimatedOnly
          ? Math.round((30 + noise(seed + 3) * 30) * 10) / 10
          : null,
        estimatedPrefillTokensPerSec: estimatedOnly
          ? Math.round(600 + noise(seed + 4) * 900)
          : null,
        timedRequests: estimatedOnly ? 0 : timed,
        estimatedRequests: estimatedOnly ? estimated : 0,
        lastSeenAt: now - index * 5400,
      };
    })
    .filter((entry) => since == null || entry.requests > 0);

  if (since == null || until == null) {
    // Inactive model: no usage in the range, older last-seen, no speeds.
    entries.push({
      model: "old-model:latest",
      engine: "ollama",
      requests: 0,
      newInputTokens: 0,
      outputTokens: 0,
      totalTokens: 0,
      cacheHitRate: 0,
      generationTokensPerSec: null,
      prefillTokensPerSec: null,
      estimatedGenerationTokensPerSec: null,
      estimatedPrefillTokensPerSec: null,
      timedRequests: 0,
      estimatedRequests: 0,
      lastSeenAt: now - 45 * 24 * 60 * 60,
    });
  }

  const rangeDays =
    since != null && until != null
      ? Math.max(1, Math.round((until - since) / 86_400))
      : 30;

  return { rangeDays, models: entries };
}

/**
 * Browser-preview stand-in for `get_speed_summary`. Returns deterministic but
 * window-dependent values so the Day/Week/Month selector visibly changes and
 * refreshed windows move slightly, mirroring real aggregate behavior.
 */
export function mockSpeedSummary(since: number, until: number): SpeedSummary {
  const days = Math.max(1, Math.round((until - since) / 86_400));
  // Longer windows average over more requests, so they trend toward a stable
  // mid-range rate; tiny windows get a deterministic per-window wobble.
  const wobble = ((since / 3600) % 7) / 7;
  const requests = Math.round(days * 18 * (0.9 + wobble * 0.2));
  const timed = Math.round(requests * 0.82);
  const estimated = Math.round(requests * 0.11);
  return {
    since,
    until,
    requests,
    generationTokensPerSec: 38.6 + wobble * 6.4,
    prefillTokensPerSec: 980 + wobble * 260,
    estimatedGenerationTokensPerSec: 34.2 + wobble * 4.8,
    estimatedPrefillTokensPerSec: 890 + wobble * 210,
    timedRequests: timed,
    estimatedRequests: estimated,
  };
}

export function mockDeleteModelData(models: ModelRef[]): ModelMutationResult {
  if (models.length === 0) {
    throw new Error("Select at least one model to delete.");
  }

  const catalogBefore = mockModelCatalog();
  const targetKeys = new Set(models.map((m) => `${m.engine}\0${m.model}`));
  const affectedModels: ModelRef[] = catalogBefore
    .filter((entry) => targetKeys.has(`${entry.engine}\0${entry.model}`))
    .map((entry) => ({ engine: entry.engine, model: entry.model }));

  const rowsAffected = affectedModels.length * 10;

  affectedModels.forEach((ref) => {
    const index = mockModelState.findIndex(
      (model) => model.name === ref.model && model.engine === ref.engine,
    );
    if (index !== -1) mockModelState[index].deleted = true;
  });

  return { rowsAffected, models: affectedModels, target: null };
}

export function mockMergeModels(
  sources: ModelRef[],
  target: ModelRef,
): ModelMutationResult {
  const targetModel = target.model.trim();
  const targetEngine = target.engine.trim().toLowerCase() || "ollama";
  if (!targetModel) throw new Error("A target model name is required.");

  const normalizedTarget: ModelRef = {
    engine: targetEngine,
    model: targetModel,
  };
  const effectiveSources = sources.filter(
    (source) =>
      source.model !== normalizedTarget.model ||
      source.engine !== normalizedTarget.engine,
  );
  if (effectiveSources.length === 0) {
    throw new Error("Select at least one model other than the target.");
  }

  if (
    !mockModelState.some(
      (model) =>
        model.name === normalizedTarget.model &&
        model.engine === normalizedTarget.engine,
    )
  ) {
    mockModelState.push({
      name: normalizedTarget.model,
      engine: normalizedTarget.engine,
      share: 0,
      deleted: false,
    });
  }

  const targetIdx = mockModelState.findIndex(
    (model) =>
      model.name === normalizedTarget.model &&
      model.engine === normalizedTarget.engine,
  );
  let combinedShare = 0;

  effectiveSources.forEach((source) => {
    const sourceIdx = mockModelState.findIndex(
      (model) => model.name === source.model && model.engine === source.engine,
    );
    if (sourceIdx !== -1) {
      combinedShare += mockModelState[sourceIdx].share;
      mockModelState[sourceIdx].deleted = true;
    }
  });

  mockModelState[targetIdx].share += combinedShare;

  return {
    rowsAffected: effectiveSources.length * 10,
    models: effectiveSources,
    target: normalizedTarget,
  };
}

/**
 * Browser-preview stand-in for `get_day_usage_detail`. Splits the matching
 * `DailyUsage` day across 24 hours and the active mock models so panel totals
 * exactly match the calendar day.
 */
export function mockDayUsageDetail(date: string): DayUsageDetail {
  const daily = mockDaily();
  const day = daily.find((entry) => entry.date === date);
  const active = activeMockModels();

  if (!day || day.requests === 0 || active.length === 0) {
    return { date, hours: zeroedHours(), models: [] };
  }

  const seed = seedForDateKey(date);
  const hourWeights = activityWeights(seed);
  const shares = normalizeMockShares();

  const modelTotals = distribute(day.totalTokens, shares);
  const modelNewInput = distribute(day.newInputTokens, shares);
  const modelContext = distribute(day.contextProcessedTokens, shares);
  const modelCached = distribute(day.cachedProcessedTokens, shares);
  const modelRequests = distribute(day.requests, shares);

  const models: ModelHourlyUsage[] = active.map((model, index) => {
    const hourTotals = distribute(modelTotals[index], hourWeights);
    const hourNewInput = distribute(modelNewInput[index], hourWeights);
    const hourContext = distribute(modelContext[index], hourWeights);
    const hourCached = distribute(modelCached[index], hourWeights);
    const hourRequests = distribute(modelRequests[index], hourWeights);

    const hours = hourTotals.map((total, hour) => {
      const newInputTokens = hourNewInput[hour];
      const contextProcessedTokens = hourContext[hour];
      const cachedProcessedTokens = Math.min(
        contextProcessedTokens,
        hourCached[hour],
      );
      return {
        hour,
        newInputTokens,
        outputTokens: total - newInputTokens,
        totalTokens: total,
        requests: hourRequests[hour],
        contextProcessedTokens,
        cachedProcessedTokens,
        cacheHitRate:
          contextProcessedTokens > 0
            ? cachedProcessedTokens / contextProcessedTokens
            : 0,
      };
    });

    return { model: model.name, engine: model.engine, hours };
  });

  // All-model hours are derived by summing the per-model buckets so the panel
  // totals always match the calendar day.
  const hours: DayUsageDetail["hours"] = new Array(24)
    .fill(0)
    .map((_, hour) => {
      const newInputTokens = models.reduce(
        (sum, model) => sum + model.hours[hour].newInputTokens,
        0,
      );
      const outputTokens = models.reduce(
        (sum, model) => sum + model.hours[hour].outputTokens,
        0,
      );
      const requests = models.reduce(
        (sum, model) => sum + model.hours[hour].requests,
        0,
      );
      const contextProcessedTokens = models.reduce(
        (sum, model) => sum + model.hours[hour].contextProcessedTokens,
        0,
      );
      const cachedProcessedTokens = models.reduce(
        (sum, model) => sum + model.hours[hour].cachedProcessedTokens,
        0,
      );
      const totalTokens = newInputTokens + outputTokens;
      return {
        hour,
        newInputTokens,
        outputTokens,
        totalTokens,
        requests,
        contextProcessedTokens,
        cachedProcessedTokens,
        cacheHitRate:
          contextProcessedTokens > 0
            ? cachedProcessedTokens / contextProcessedTokens
            : 0,
      };
    });

  return { date, hours, models };
}

export function mockCoreSnapshot(): DashboardSummary {
  return mockDashboard(30);
}

export function mockDashboard(rangeDays = 30): DashboardSummary {
  const daily = mockDaily();
  const active = activeMockModels();
  const range = daily.slice(-Math.min(Math.max(rangeDays, 1), 365));
  const newInputTokens = range.reduce(
    (sum, day) => sum + day.newInputTokens,
    0,
  );
  const outputTokens = range.reduce((sum, day) => sum + day.outputTokens, 0);
  const totalTokens = newInputTokens + outputTokens;
  const processedContext = range.reduce(
    (sum, day) => sum + day.contextProcessedTokens,
    0,
  );
  const processedCached = range.reduce(
    (sum, day) => sum + day.cachedProcessedTokens,
    0,
  );
  const requests = range.reduce((sum, day) => sum + day.requests, 0);
  const today = daily[daily.length - 1] ?? {
    date: todayKey(),
    newInputTokens: 0,
    outputTokens: 0,
    contextTokens: 0,
    cachedInputTokens: 0,
    contextProcessedTokens: 0,
    cachedProcessedTokens: 0,
    totalTokens: 0,
    requests: 0,
    cacheHitRate: 0,
  };
  const cacheHitRate =
    processedContext > 0 ? processedCached / processedContext : 0;
  const todayCacheHitRate =
    today.contextProcessedTokens > 0
      ? today.cachedProcessedTokens / today.contextProcessedTokens
      : 0;

  let streakDays = 0;
  for (let index = daily.length - 1; index >= 0; index -= 1) {
    if (daily[index].totalTokens > 0) streakDays += 1;
    else break;
  }

  const recent: OllamaLog[] =
    active.length === 0
      ? []
      : Array.from({ length: 15 }, (_, index) => {
          const item = active[index % active.length];
          const model = item.name;
          const engine = item.engine;
          const prompt = 240 + Math.floor(noise(index + 31) * 1800);
          const completion =
            index % 3 === 0 ? 0 : Math.floor(noise(index + 47) * 900);
          const cached = Math.floor(prompt * (0.15 + noise(index + 53) * 0.5));
          // Every fourth row is an estimated `/v1` streaming request so the
          // preview demonstrates the `~` prefix and `Approx` chip.
          const estimated = index % 4 === 3;
          const hasTimings = completion > 0;
          const evalMs = 600 + Math.floor(noise(index + 71) * 5000);
          const promptMs = 120 + Math.floor(noise(index + 77) * 900);
          const generationTokensPerSec = hasTimings
            ? completion / (evalMs / 1000)
            : null;
          const newInput = Math.max(0, prompt - cached);
          const prefillTokensPerSec =
            hasTimings && newInput > 0 ? newInput / (promptMs / 1000) : null;
          return {
            id: 1000 - index,
            engine,
            model,
            endpoint:
              engine === "radiance"
                ? estimated
                  ? "/v1/messages"
                  : "/v1/chat/completions"
                : engine === "llamacpp"
                  ? estimated
                    ? "/v1/messages"
                    : "/v1/chat/completions"
                  : engine === "vllm"
                    ? "/v1/chat/completions"
                    : engine === "strata"
                      ? estimated
                        ? "/v1/messages"
                        : "/v1/chat/completions"
                      : engine === "magnitude"
                        ? estimated
                          ? "/inference/anthropic/v1/messages"
                          : "/inference/v1/chat/completions"
                        : estimated
                          ? "/v1/chat/completions"
                          : "/api/chat",
            inputTokens: prompt,
            outputTokens: completion,
            cachedInputTokens: cached,
            totalTokens: prompt + completion,
            cacheHitRate: prompt > 0 ? Math.min(1, cached / prompt) : 0,
            createdAt: Math.floor(Date.now() / 1000) - index * 780,
            durationMs: 900 + Math.floor(noise(index + 61) * 7000),
            generationTokensPerSec,
            prefillTokensPerSec,
            promptEvalDurationMs: hasTimings ? promptMs : null,
            evalDurationMs: hasTimings ? evalMs : null,
            timingSource: hasTimings
              ? estimated
                ? "estimated"
                : "native"
              : null,
          };
        });

  return {
    revision: mockRevision(),
    generatedAt: Math.floor(Date.now() / 1000),
    rangeDays,
    totals: {
      newInputTokens,
      outputTokens,
      totalTokens,
      requests,
      todayPeakContextTokens: today.contextTokens,
      latestContextTokens: today.contextTokens,
      latestCachedInputTokens: today.cachedInputTokens,
      todayNewInputTokens: today.newInputTokens,
      todayOutputTokens: today.outputTokens,
      todayTokens: today.totalTokens,
      todayRequests: today.requests,
      cacheHitRate,
      todayCacheHitRate,
      generationTokensPerSec: 42.3,
      prefillTokensPerSec: 1200,
      estimatedGenerationTokensPerSec: 38.1,
      estimatedPrefillTokensPerSec: 980,
      timedRequests: Math.round(requests * 0.78),
      estimatedRequests: Math.round(requests * 0.14),
      todayGenerationTokensPerSec: 38.1,
      todayPrefillTokensPerSec: 980,
      todayEstimatedGenerationTokensPerSec: 35.4,
      todayEstimatedPrefillTokensPerSec: 920,
      todayTimedRequests: Math.round(today.requests * 0.72),
      todayEstimatedRequests: Math.round(today.requests * 0.18),
    },
    streakDays,
    models: buildModels(totalTokens, newInputTokens, requests),
    daily,
    recent,
    latestBalance: {
      isAvailable: true,
      totalBalance: "24.86",
      currency: "USD",
      grantedBalance: "3.20",
      toppedUpBalance: "21.66",
      peakBalance: "30.00",
      createdAt: Math.floor(Date.now() / 1000) - 420,
    },
    deepseekConfigured: true,
    claude: mockClaudeSnapshot(),
    codex: mockCodexSnapshot(),
    copilot: mockCopilotSnapshot(),
    antigravity: mockAntigravitySnapshot(),
    gemini: mockGeminiSnapshot(),
    opencode: mockOpenCodeSnapshot(),
    opencodeCredits: mockOpenCodeCreditSnapshot(),
    opencodeBillingConfigured: true,
    copilotCredits: mockCopilotCreditSnapshot(),
    copilotBillingConfigured: true,
    copilotBillingPatConfigured: true,
    openrouter: mockOpenRouterSnapshot(),
    openrouterConfigured: true,
    mistral: mockMistralSnapshot(),
    mistralBalance: mockMistralBalanceSnapshot(),
    mistralBillingConfigured: true,
    uiFont: "inter",
    proxy: {
      running: true,
      enabledCount: 1,
      runningCount: 1,
      bindAddress: "127.0.0.1:11435",
      upstreamUrl: "http://127.0.0.1:11434",
      error: null,
      engines: [
        {
          engine: "ollama",
          enabled: true,
          running: true,
          bindAddress: "127.0.0.1:11435",
          upstreamUrl: "http://127.0.0.1:11434",
          error: null,
        },
        {
          engine: "radiance",
          enabled: false,
          running: false,
          bindAddress: "127.0.0.1:11436",
          upstreamUrl: "http://127.0.0.1:8000",
          error: null,
        },
        {
          engine: "llamacpp",
          enabled: false,
          running: false,
          bindAddress: "127.0.0.1:11437",
          upstreamUrl: "http://127.0.0.1:9931",
          error: null,
        },
        {
          engine: "vllm",
          enabled: false,
          running: false,
          bindAddress: "127.0.0.1:11438",
          upstreamUrl: "http://127.0.0.1:8000",
          error: null,
        },
        {
          engine: "strata",
          enabled: false,
          running: false,
          bindAddress: "127.0.0.1:11439",
          upstreamUrl: "http://127.0.0.1:8080",
          error: null,
        },
        {
          engine: "magnitude",
          enabled: false,
          running: false,
          bindAddress: "127.0.0.1:11440",
          upstreamUrl: "http://127.0.0.1:10100",
          error: null,
        },
        {
          engine: "moltra",
          enabled: false,
          running: false,
          bindAddress: "127.0.0.1:11441",
          upstreamUrl: "http://127.0.0.1:8080",
          error: null,
        },
      ],
    },
  };
}

export function mockBalanceHistory(
  since: number,
  until: number,
  currency = "USD",
): BalanceSnapshot[] {
  const step = 3_600;
  const first = Math.ceil(since / step) * step;
  // The requested `until` is the end of the selected period, which can be in
  // the future. Only synthesize samples that could exist today.
  const last = Math.min(until, Math.floor(Date.now() / 1000));
  if (last <= first) return [];

  const count = Math.floor((last - first) / step);
  const snapshots: BalanceSnapshot[] = [];
  // Walk backwards from the latest snapshot so the chart ends at the balance
  // shown on the card.
  let balance = 24.86;

  for (let index = count; index >= 0; index -= 1) {
    const at = first + index * step;
    const seed = Math.floor(at / step);
    const spend = noise(seed) * 0.045;
    const topUp = noise(seed + 41) > 0.997 ? 5 + noise(seed + 43) * 5 : 0;

    snapshots.push({
      isAvailable: true,
      totalBalance: balance.toFixed(2),
      currency,
      grantedBalance: "3.20",
      toppedUpBalance: Math.max(0, balance - 3.2).toFixed(2),
      createdAt: at,
    });

    balance = Math.max(0.5, balance + spend - topUp);
  }

  return snapshots.reverse();
}

export const mockSettings: Settings = {
  ollamaEnabled: true,
  upstreamUrl: "http://127.0.0.1:11434",
  proxyPort: 11435,
  radianceEnabled: false,
  radianceUpstreamUrl: "http://127.0.0.1:8000",
  radianceProxyPort: 11436,
  llamacppEnabled: false,
  llamacppUpstreamUrl: "http://127.0.0.1:9931",
  llamacppProxyPort: 11437,
  vllmEnabled: false,
  vllmUpstreamUrl: "http://127.0.0.1:8000",
  vllmProxyPort: 11438,
  strataEnabled: false,
  strataUpstreamUrl: "http://127.0.0.1:8080",
  strataProxyPort: 11439,
  magnitudeEnabled: false,
  magnitudeUpstreamUrl: "http://127.0.0.1:10100",
  magnitudeProxyPort: 11440,
  moltraEnabled: false,
  moltraUpstreamUrl: "http://127.0.0.1:8080",
  moltraProxyPort: 11441,
  proxyExposeLan: false,
  proxyAllowedOrigins: [],
  deepseekEnabled: true,
  deepseekPollIntervalSecs: 900,
  deepseekBaseUrl: "https://api.deepseek.com",
  startMinimized: false,
  closeToTray: true,
  widgetAlwaysOnTop: true,
  showWidgetOnStart: false,
  idleRecycleSecs: 60,
  launchAtLogin: false,
  claudeEnabled: true,
  claudeConfigDir: "",
  claudeLimitsEnabled: true,
  claudePollIntervalSecs: 300,
  claudePlanPreset: "auto",
  claudeSessionTokenCap: null,
  claudeWeeklyTokenCap: null,
  codexEnabled: true,
  codexConfigDir: "",
  codexLimitsEnabled: true,
  codexPollIntervalSecs: 300,
  codexPlanPreset: "auto",
  codexSessionTokenCap: null,
  codexWeeklyTokenCap: null,
  copilotEnabled: true,
  copilotConfigDir: "",
  copilotOtelDir: "",
  copilotScanVscode: true,
  copilotLimitsEnabled: true,
  copilotPollIntervalSecs: 300,
  copilotEnterpriseHost: "",
  copilotBillingScope: "personal",
  copilotBillingOrg: "",
  copilotBillingPollIntervalSecs: 900,
  copilotMonthlyBudgetUsd: null,
  antigravityEnabled: true,
  antigravityConfigDir: "",
  antigravityLimitsEnabled: false,
  antigravityPollIntervalSecs: 300,
  antigravityQuotaSource: "auto",
  geminiEnabled: true,
  geminiConfigDir: "",
  geminiLimitsEnabled: false,
  geminiPollIntervalSecs: 300,
  opencodeEnabled: true,
  opencodeConfigDir: "",
  opencodeLimitsEnabled: true,
  opencodePollIntervalSecs: 300,
  opencodeBillingEnabled: true,
  opencodeBillingPollIntervalSecs: 900,
  opencodeWorkspaceId: "",
  openrouterEnabled: true,
  openrouterPollIntervalSecs: 900,
  openrouterBaseUrl: "https://openrouter.ai/api/v1",
  mistralEnabled: true,
  mistralVibeConfigDir: "",
  mistralLimitsEnabled: true,
  mistralPollIntervalSecs: 900,
  mistralBaseUrl: "https://api.mistral.ai",
  uiFont: "inter",
};

export const mockSettingsView: SettingsView = {
  settings: mockSettings,
  hasDeepseekApiKey: true,
  deepseekKeySource: "keychain",
  deepseekKeyError: null,
  restartRequired: false,
  proxyError: null,
  proxy: {
    running: true,
    enabledCount: 1,
    runningCount: 1,
    bindAddress: "127.0.0.1:11435",
    upstreamUrl: "http://127.0.0.1:11434",
    error: null,
    engines: [
      {
        engine: "ollama",
        enabled: true,
        running: true,
        bindAddress: "127.0.0.1:11435",
        upstreamUrl: "http://127.0.0.1:11434",
        error: null,
      },
      {
        engine: "radiance",
        enabled: false,
        running: false,
        bindAddress: "127.0.0.1:11436",
        upstreamUrl: "http://127.0.0.1:8000",
        error: null,
      },
      {
        engine: "llamacpp",
        enabled: false,
        running: false,
        bindAddress: "127.0.0.1:11437",
        upstreamUrl: "http://127.0.0.1:9931",
        error: null,
      },
      {
        engine: "vllm",
        enabled: false,
        running: false,
        bindAddress: "127.0.0.1:11438",
        upstreamUrl: "http://127.0.0.1:8000",
        error: null,
      },
      {
        engine: "strata",
        enabled: false,
        running: false,
        bindAddress: "127.0.0.1:11439",
        upstreamUrl: "http://127.0.0.1:8080",
        error: null,
      },
      {
        engine: "magnitude",
        enabled: false,
        running: false,
        bindAddress: "127.0.0.1:11440",
        upstreamUrl: "http://127.0.0.1:10100",
        error: null,
      },
      {
        engine: "moltra",
        enabled: false,
        running: false,
        bindAddress: "127.0.0.1:11441",
        upstreamUrl: "http://127.0.0.1:8080",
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

export const mockDeepSeekStatus: DeepSeekStatus = {
  hasApiKey: true,
  keySource: "keychain",
  lastSuccessAt: Math.floor(Date.now() / 1000) - 420,
  lastError: null,
  lastErrorAt: null,
  balances: [
    {
      isAvailable: true,
      totalBalance: "24.86",
      currency: "USD",
      grantedBalance: "3.20",
      toppedUpBalance: "21.66",
      createdAt: Math.floor(Date.now() / 1000) - 420,
    },
  ],
  pollIntervalSecs: 900,
};

// ---------------------------------------------------------------------------
// Request-history export mocks (browser preview only). The real data always
// comes from the Rust backend; these stand in so the dialog works in a plain
// browser and on the website demo.
// ---------------------------------------------------------------------------

const MOCK_ENDPOINTS = ["/api/chat", "/api/generate", "/v1/chat/completions"];

/** Distinct model names plus the common endpoints, for the filter dropdowns. */
export function mockRequestFilterOptions(
  source: RequestSource = "ollama",
): RequestFilterOptions {
  if (source === "claude") {
    return {
      engines: [],
      models: [
        "claude-opus-4-6",
        "claude-sonnet-4-5-20250929",
        "claude-haiku-4-5",
      ],
      endpoints: [],
    };
  }
  if (source === "codex") {
    return {
      engines: [],
      models: ["gpt-5.3-codex", "gpt-5.1-codex-mini", "o3"],
      endpoints: [],
    };
  }
  return {
    engines: [
      "ollama",
      "radiance",
      "llamacpp",
      "vllm",
      "strata",
      "magnitude",
      "moltra",
    ],
    models: activeMockModels().map((model) => model.name),
    endpoints: MOCK_ENDPOINTS.slice(),
  };
}

/**
 * Resolves a `YYYY-MM-DD` anchor to a half-open `[since, until)` window in
 * local epoch seconds, mirroring the Rust backend. Weeks start on Sunday.
 */
function mockWindow(
  period: RequestFilters["period"],
  anchor: string | null,
): [number, number] {
  if (period === "all" || !anchor)
    return [0, Math.floor(Date.now() / 1000) + 86_400];

  const date = parseDateKey(anchor);
  const startOfDay = (d: Date) =>
    new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime() / 1000;

  if (period === "date") {
    const start = startOfDay(date);
    return [start, start + 86_400];
  }
  if (period === "week") {
    const daysFromSunday = date.getDay();
    const start = startOfDay(date) - daysFromSunday * 86_400;
    return [start, start + 7 * 86_400];
  }
  // month
  const first =
    new Date(date.getFullYear(), date.getMonth(), 1).getTime() / 1000;
  const nextMonth =
    new Date(date.getFullYear(), date.getMonth() + 1, 1).getTime() / 1000;
  return [first, nextMonth];
}

function mockLogMatches(
  log: OllamaLog,
  filters: RequestFilters,
  since: number,
  until: number,
): boolean {
  if (log.createdAt < since || log.createdAt >= until) return false;
  if (
    filters.engines &&
    filters.engines.length > 0 &&
    !filters.engines.includes(log.engine)
  )
    return false;
  if (filters.models.length > 0 && !filters.models.includes(log.model))
    return false;
  if (filters.endpoints.length > 0 && !filters.endpoints.includes(log.endpoint))
    return false;
  return true;
}

/** Filters `mockCoreSnapshot().recent` by period, model, and endpoint. */
export function mockCountRequests(filters: RequestFilters): RequestCount {
  const [since, until] = mockWindow(filters.period, filters.date);
  if (filters.source === "claude") {
    return { count: 42, since, until };
  }
  if (filters.source === "codex") {
    return { count: 36, since, until };
  }
  if (filters.source === "openCode") {
    return { count: 31, since, until };
  }
  const rows = mockCoreSnapshot().recent.filter((log) =>
    mockLogMatches(log, filters, since, until),
  );
  return { count: rows.length, since, until };
}

/**
 * Builds the same CSV string the Rust backend writes (minus the BOM), used
 * for the browser Blob download. Columns match the backend exactly.
 */
export function buildRequestCsv(logs: OllamaLog[]): string {
  const header = [
    "created_at_local",
    "created_at_unix",
    "request_id",
    "engine",
    "model",
    "endpoint",
    "input_tokens",
    "cached_input_tokens",
    "new_input_tokens",
    "output_tokens",
    "total_tokens",
    "cache_hit_rate",
    "duration_ms",
    "prompt_eval_duration_ms",
    "eval_duration_ms",
    "generation_tokens_per_sec",
    "prefill_tokens_per_sec",
    "timing_source",
  ].join(",");

  const lines = logs.map((log) => {
    const local = new Date(log.createdAt * 1000).toISOString().replace("Z", "");
    const newInput = Math.max(0, log.inputTokens - log.cachedInputTokens);
    const cells = [
      local,
      String(log.createdAt),
      String(log.id),
      log.engine,
      log.model,
      log.endpoint,
      String(log.inputTokens),
      String(log.cachedInputTokens),
      String(newInput),
      String(log.outputTokens),
      String(log.totalTokens),
      log.cacheHitRate.toFixed(4),
      log.durationMs == null ? "" : String(log.durationMs),
      log.promptEvalDurationMs == null ? "" : String(log.promptEvalDurationMs),
      log.evalDurationMs == null ? "" : String(log.evalDurationMs),
      log.generationTokensPerSec == null
        ? ""
        : log.generationTokensPerSec.toFixed(4),
      log.prefillTokensPerSec == null ? "" : log.prefillTokensPerSec.toFixed(4),
      log.timingSource ?? "",
    ];
    return cells.map((cell) => csvEscape(cell)).join(",");
  });

  return [header, ...lines].join("\n");
}

function csvEscape(value: string): string {
  if (/[",\n\r]/.test(value)) {
    return `"${value.replace(/"/g, '""')}"`;
  }
  return value;
}

/**
 * Returns the CSV rows and a synthetic export result for the browser. The
 * Blob download is triggered by the caller.
 */
export function mockExportRequests(filters: RequestFilters): {
  csv: string;
  result: RequestExportResult;
} {
  const [since, until] = mockWindow(filters.period, filters.date);
  if (filters.source === "claude") {
    const csv = [
      "created_at,project,session_id,model,input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens,cache_creation_1h_tokens,total_tokens,cache_hit_rate,api_value_usd,is_sidechain,agent_type",
      `${new Date().toISOString()},tokenflow,sess_mock_1,claude-sonnet-4-5-20250929,41000,58000,2200000,96000,0,2395000,0.9414,9.800000,false,`,
    ].join("\n");
    const fileName = `claude-${filters.period}.csv`;
    return {
      csv,
      result: {
        path: fileName,
        fileName,
        rows: 1,
        since,
        until,
      },
    };
  }
  if (filters.source === "codex") {
    const csv = [
      "created_at,project,session_id,model,reasoning_effort,new_input_tokens,output_tokens,cache_read_tokens,reasoning_tokens,total_tokens,cache_hit_rate,api_value_usd,is_subagent",
      `${new Date().toISOString()},tokenflow,sess_codex_1,gpt-5.3-codex,high,210000,94000,1500000,28000,1804000,0.8772,4.120000,false`,
    ].join("\n");
    const fileName = `codex-${filters.period}.csv`;
    return {
      csv,
      result: {
        path: fileName,
        fileName,
        rows: 1,
        since,
        until,
      },
    };
  }
  if (filters.source === "openCode") {
    const csv = [
      "created_at,source_kind,provider_id,project,session_id,model,new_input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,reasoning_tokens,total_tokens,cache_hit_rate,api_value_usd,priced",
      `${new Date().toISOString()},v2,anthropic,TokenFlow,sess_oc_mock_1,claude-sonnet-4-5,41000,58000,220000,96000,38000,415000,0.6162,3.940000,true`,
    ].join("\n");
    const fileName = `opencode-${filters.period}.csv`;
    return {
      csv,
      result: {
        path: fileName,
        fileName,
        rows: 1,
        since,
        until,
      },
    };
  }
  const rows = mockCoreSnapshot().recent.filter((log) =>
    mockLogMatches(log, filters, since, until),
  );
  const csv = buildRequestCsv(rows);
  const fileName = mockExportFileName(filters);
  return {
    csv,
    result: {
      path: fileName,
      fileName,
      rows: rows.length,
      since,
      until,
    },
  };
}

// ---------------------------------------------------------------------------
// Claude mocks
// ---------------------------------------------------------------------------

export function mockClaudeSnapshot(): ClaudeSnapshot {
  const now = Math.floor(Date.now() / 1000);
  return {
    detected: true,
    enabled: true,
    plan: "Max plan",
    limits: {
      source: "exact",
      status: "ok",
      fiveHour: {
        usedPercent: 78,
        resetsAt: now + 6120,
        windowSecs: 18_000,
        remainingSecs: 6120,
        safePacePerDay: null,
        currentPacePerDay: null,
        forecastSecs: 3350,
        state: "ok",
      },
      sevenDay: {
        usedPercent: 31,
        resetsAt: now + 334_800,
        windowSecs: 604_800,
        remainingSecs: 334_800,
        safePacePerDay: 18,
        currentPacePerDay: 10,
        forecastSecs: 1_200_000,
        state: "ok",
      },
      updatedAt: now - 120,
      error: null,
    },
    today: {
      totalTokens: 2_395_000,
      newInputTokens: 41_000,
      outputTokens: 58_000,
      cacheReadTokens: 2_200_000,
      cacheCreationTokens: 96_000,
      cacheHitRate: 0.94,
      apiValueUsd: 9.8,
      unpricedTokens: 0,
      turns: 42,
      sessions: 6,
    },
    sync: {
      lastScanAt: now - 25,
      indexing: false,
      filesPending: 0,
      parseErrors: 0,
    },
  };
}

export function mockClaudeUsage(
  since: number,
  until: number,
  bucket: "hour" | "day",
): ClaudeUsageRange {
  const buckets = [];
  if (bucket === "hour") {
    for (let i = 0; i < 24; i += 1) {
      const start = since + i * 3600;
      if (start >= until) break;
      const weight = i >= 9 && i <= 21 ? ((i * 37) % 100) + 25 : 5;
      buckets.push({
        start,
        label: `${i % 12 === 0 ? 12 : i % 12}${i < 12 ? "am" : "pm"}`,
        totalTokens: weight * 2400,
      });
    }
  } else {
    const days = Math.max(
      1,
      Math.min(31, Math.round((until - since) / 86_400)),
    );
    for (let i = 0; i < days; i += 1) {
      const start = since + i * 86_400;
      const d = new Date(start * 1000);
      buckets.push({
        start,
        label: `${d.getDate()} ${d.toLocaleString("en-US", { month: "short" })}`,
        totalTokens: ((((i + 3) * 53) % 100) + 20) * 18_000,
      });
    }
  }
  const totalTokens = buckets.reduce((s, b) => s + b.totalTokens, 0);
  return {
    since,
    until,
    bucket,
    totals: {
      totalTokens,
      newInputTokens: Math.round(totalTokens * 0.02),
      outputTokens: Math.round(totalTokens * 0.025),
      cacheReadTokens: Math.round(totalTokens * 0.915),
      cacheCreationTokens: Math.round(totalTokens * 0.04),
      cacheHitRate: 0.94,
      apiValueUsd: Number(((totalTokens / 1_000_000) * 4.1).toFixed(2)),
      unpricedTokens: 0,
      turns: Math.max(1, Math.round(totalTokens / 55_000)),
      sessions: Math.max(1, Math.round(buckets.length / 2)),
    },
    buckets,
  };
}

export function mockClaudeDetails(
  since: number,
  until: number,
  tab: ClaudeDetailsTab,
): ClaudeDetails {
  const rowsByTab: Record<ClaudeDetailsTab, ClaudeDetails["rows"]> = {
    projects: [
      {
        key: "-home-user-tokenflow",
        label: "tokenflow",
        sublabel: "/home/user/tokenflow",
        totalTokens: 1_400_000,
        cacheHitRate: 0.95,
        apiValueUsd: 5.1,
        turns: 24,
        sessions: 6,
      },
      {
        key: "-home-user-token-monitor",
        label: "token-monitor",
        sublabel: "/home/user/token-monitor",
        totalTokens: 620_000,
        cacheHitRate: 0.92,
        apiValueUsd: 2.3,
        turns: 11,
        sessions: 4,
      },
      {
        key: "-home-user-website",
        label: "website",
        sublabel: "/home/user/website",
        totalTokens: 310_000,
        cacheHitRate: 0.96,
        apiValueUsd: 1.1,
        turns: 5,
        sessions: 3,
      },
      {
        key: "unknown",
        label: "(no project)",
        sublabel: null,
        totalTokens: 70_000,
        cacheHitRate: 0.9,
        apiValueUsd: 0.3,
        turns: 2,
        sessions: 1,
      },
    ],
    sessions: [
      {
        key: "sess_8f2a1c90",
        label: "sess_8f2a1c90",
        sublabel: "tokenflow",
        totalTokens: 980_000,
        cacheHitRate: 0.95,
        apiValueUsd: 3.6,
        turns: 18,
        sessions: 1,
      },
      {
        key: "sess_4b19e711",
        label: "sess_4b19e711",
        sublabel: "token-monitor",
        totalTokens: 620_000,
        cacheHitRate: 0.92,
        apiValueUsd: 2.3,
        turns: 11,
        sessions: 1,
      },
    ],
    models: [
      {
        key: "claude-sonnet-4-5-20250929",
        label: "claude-sonnet-4-5-20250929",
        sublabel: null,
        totalTokens: 1_850_000,
        cacheHitRate: 0.95,
        apiValueUsd: 6.4,
        turns: 34,
        sessions: 10,
      },
      {
        key: "claude-opus-4-6",
        label: "claude-opus-4-6",
        sublabel: null,
        totalTokens: 545_000,
        cacheHitRate: 0.91,
        apiValueUsd: 3.4,
        turns: 8,
        sessions: 4,
      },
    ],
  };

  return {
    rows: rowsByTab[tab],
    sessionCount: 14,
    turns: 42,
    tab,
    since,
    until,
  };
}

export function mockClaudeStatus(): ClaudeStatus {
  const snap = mockClaudeSnapshot();
  return {
    detected: true,
    resolvedConfigDir: "~/.claude",
    plan: snap.plan,
    credentialSource: "file",
    limitsEnabled: true,
    status: snap.limits.status,
    fiveHour: snap.limits.fiveHour,
    sevenDay: snap.limits.sevenDay,
    lastSuccessAt: snap.limits.updatedAt,
    lastError: null,
    lastErrorAt: null,
    tokenExpiresAt: Math.floor(Date.now() / 1000) + 86_400,
  };
}

function mockExportFileName(filters: RequestFilters): string {
  const period =
    filters.period === "all"
      ? "all-time"
      : filters.period === "week"
        ? `week-of-${filters.date ?? "week"}`
        : filters.period === "month"
          ? (filters.date ?? "month").slice(0, 7)
          : (filters.date ?? "date");
  const models =
    filters.models.length === 0
      ? "all-models"
      : `models-${filters.models.length}`;
  const endpoints =
    filters.endpoints.length === 0
      ? "all-endpoints"
      : `endpoints-${filters.endpoints.length}`;
  const now = new Date();
  const pad = (n: number) => String(n).padStart(2, "0");
  const stamp = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
  return `tokenflow-requests_${period}_${models}_${endpoints}_${stamp}.csv`;
}

// ---------------------------------------------------------------------------
// Codex mocks
// ---------------------------------------------------------------------------

export function mockCodexSnapshot(): CodexSnapshot {
  const now = Math.floor(Date.now() / 1000);
  return {
    detected: true,
    enabled: true,
    plan: "Pro 200",
    limits: {
      source: "exact",
      status: "ok",
      windows: [
        {
          id: "primary",
          kind: "session",
          label: "Session · 5h",
          isAdditional: false,
          window: {
            usedPercent: 34,
            resetsAt: now + 11_520,
            windowSecs: 18_000,
            remainingSecs: 11_520,
            safePacePerDay: null,
            currentPacePerDay: null,
            forecastSecs: 22_000,
            state: "ok",
          },
        },
        {
          id: "secondary",
          kind: "weekly",
          label: "Weekly · 7d",
          isAdditional: false,
          window: {
            usedPercent: 19,
            resetsAt: now + 378_000,
            windowSecs: 604_800,
            remainingSecs: 378_000,
            safePacePerDay: 19,
            currentPacePerDay: 7,
            forecastSecs: 1_500_000,
            state: "ok",
          },
        },
        {
          id: "additional:codex_spark:primary",
          kind: "session",
          label: "Codex Spark · 5h",
          isAdditional: true,
          window: {
            usedPercent: 20,
            resetsAt: now + 11_520,
            windowSecs: 18_000,
            remainingSecs: 11_520,
            safePacePerDay: null,
            currentPacePerDay: null,
            forecastSecs: null,
            state: "ok",
          },
        },
      ],
      resetCredits: {
        availableCount: 2,
        nextExpiresAt: now + 18 * 86_400,
      },
      updatedAt: now - 90,
      error: null,
    },
    today: {
      totalTokens: 1_804_000,
      newInputTokens: 210_000,
      outputTokens: 94_000,
      cacheReadTokens: 1_500_000,
      reasoningTokens: 28_000,
      cacheHitRate: 0.88,
      apiValueUsd: 4.12,
      unpricedTokens: 0,
      turns: 36,
      sessions: 4,
    },
    sync: {
      lastScanAt: now - 20,
      indexing: false,
      filesPending: 0,
      parseErrors: 0,
    },
  };
}

export function mockCodexUsage(
  since: number,
  until: number,
  bucket: "hour" | "day",
): CodexUsageRange {
  const base = mockClaudeUsage(since, until, bucket);
  const totalTokens = Math.round(base.totals.totalTokens * 0.75);
  return {
    since,
    until,
    bucket,
    totals: {
      totalTokens,
      newInputTokens: Math.round(totalTokens * 0.11),
      outputTokens: Math.round(totalTokens * 0.05),
      cacheReadTokens: Math.round(totalTokens * 0.84),
      reasoningTokens: Math.round(totalTokens * 0.015),
      cacheHitRate: 0.88,
      apiValueUsd: Number(((totalTokens / 1_000_000) * 2.3).toFixed(2)),
      unpricedTokens: 0,
      turns: Math.max(1, Math.round(totalTokens / 50_000)),
      sessions: Math.max(1, Math.round(base.buckets.length / 2)),
    },
    buckets: base.buckets.map((b) => ({
      ...b,
      totalTokens: Math.round(b.totalTokens * 0.75),
    })),
  };
}

export function mockCodexDetails(
  since: number,
  until: number,
  tab: ClaudeDetailsTab,
): CodexDetails {
  const rowsByTab: Record<ClaudeDetailsTab, CodexDetails["rows"]> = {
    projects: [
      {
        key: "/home/user/tokenflow",
        label: "tokenflow",
        sublabel: "/home/user/tokenflow",
        totalTokens: 1_120_000,
        reasoningTokens: 18_000,
        cacheHitRate: 0.89,
        apiValueUsd: 2.65,
        turns: 22,
        sessions: 3,
      },
      {
        key: "/home/user/codex-cli",
        label: "codex-cli",
        sublabel: "/home/user/codex-cli",
        totalTokens: 684_000,
        reasoningTokens: 10_000,
        cacheHitRate: 0.86,
        apiValueUsd: 1.47,
        turns: 14,
        sessions: 1,
      },
    ],
    sessions: [
      {
        key: "sess_codex_01",
        label: "sess_codex_0",
        sublabel: "tokenflow",
        totalTokens: 920_000,
        reasoningTokens: 14_500,
        cacheHitRate: 0.9,
        apiValueUsd: 2.1,
        turns: 18,
        sessions: 1,
      },
      {
        key: "sess_codex_02",
        label: "sess_codex_0",
        sublabel: "codex-cli",
        totalTokens: 684_000,
        reasoningTokens: 10_000,
        cacheHitRate: 0.86,
        apiValueUsd: 1.47,
        turns: 14,
        sessions: 1,
      },
    ],
    models: [
      {
        key: "gpt-5.3-codex",
        label: "gpt-5.3-codex",
        sublabel: null,
        totalTokens: 1_420_000,
        reasoningTokens: 24_000,
        cacheHitRate: 0.89,
        apiValueUsd: 3.65,
        turns: 28,
        sessions: 4,
      },
      {
        key: "gpt-5.1-codex-mini",
        label: "gpt-5.1-codex-mini",
        sublabel: null,
        totalTokens: 384_000,
        reasoningTokens: 4_000,
        cacheHitRate: 0.84,
        apiValueUsd: 0.47,
        turns: 8,
        sessions: 2,
      },
    ],
  };

  return {
    rows: rowsByTab[tab],
    sessionCount: 4,
    turns: 36,
    tab,
    since,
    until,
  };
}

export function mockCodexStatus(): CodexStatus {
  const snap = mockCodexSnapshot();
  return {
    detected: true,
    resolvedConfigDir: "~/.codex",
    plan: snap.plan,
    credentialSource: "auth.json",
    limitsEnabled: true,
    status: snap.limits.status,
    windows: snap.limits.windows,
    resetCredits: snap.limits.resetCredits,
    lastSuccessAt: snap.limits.updatedAt,
    lastError: null,
    lastErrorAt: null,
    tokenExpiresAt: Math.floor(Date.now() / 1000) + 86_400,
  };
}

// ============================================================================
// GitHub Copilot mock data
// ============================================================================

export function mockCopilotSnapshot(): CopilotSnapshot {
  const now = Math.floor(Date.now() / 1000);
  return {
    detected: true,
    enabled: true,
    plan: "Pro+",
    accountLogin: "octocat",
    enterpriseHost: null,
    limits: {
      source: "exact",
      status: "ok",
      windows: [
        {
          id: "premium_interactions",
          kind: "premium",
          label: "Premium requests",
          window: {
            usedPercent: 42,
            resetsAt: now + 12 * 86_400,
            windowSecs: 30 * 86_400,
            remainingSecs: 12 * 86_400,
            safePacePerDay: 1.6,
            currentPacePerDay: 2.4,
            forecastSecs: 20 * 86_400,
            state: "ok",
          },
          entitlement: 1500,
          remaining: 870,
          unlimited: false,
        },
        {
          id: "chat",
          kind: "chat",
          label: "Chat",
          window: {
            usedPercent: 18,
            resetsAt: now + 12 * 86_400,
            windowSecs: 30 * 86_400,
            remainingSecs: 12 * 86_400,
            safePacePerDay: 12,
            currentPacePerDay: 9,
            forecastSecs: null,
            state: "ok",
          },
          entitlement: 1000,
          remaining: 820,
          unlimited: false,
        },
      ],
      resetDate: now + 12 * 86_400,
      tokenBasedBilling: false,
      updatedAt: now - 120,
      error: null,
    },
    today: {
      totalTokens: 1_240_000,
      newInputTokens: 164_000,
      outputTokens: 71_000,
      cacheReadTokens: 1_005_000,
      cacheWriteTokens: 0,
      reasoningTokens: 19_000,
      cacheHitRate: 0.86,
      apiValueUsd: 2.84,
      unpricedTokens: 0,
      turns: 27,
      sessions: 3,
    },
    sync: {
      lastScanAt: now - 30,
      indexing: false,
      filesPending: 0,
      parseErrors: 0,
    },
  };
}

export function mockCopilotUsage(
  since: number,
  until: number,
  bucket: "hour" | "day",
): CopilotUsageRange {
  const base = mockClaudeUsage(since, until, bucket);
  const totalTokens = Math.round(base.totals.totalTokens * 0.6);
  return {
    since,
    until,
    bucket,
    totals: {
      totalTokens,
      newInputTokens: Math.round(totalTokens * 0.13),
      outputTokens: Math.round(totalTokens * 0.06),
      cacheReadTokens: Math.round(totalTokens * 0.81),
      cacheWriteTokens: 0,
      reasoningTokens: Math.round(totalTokens * 0.015),
      cacheHitRate: 0.86,
      apiValueUsd: Number(((totalTokens / 1_000_000) * 2.1).toFixed(2)),
      unpricedTokens: 0,
      turns: Math.max(1, Math.round(totalTokens / 46_000)),
      sessions: Math.max(1, Math.round(base.buckets.length / 2)),
    },
    buckets: base.buckets.map((b) => ({
      ...b,
      totalTokens: Math.round(b.totalTokens * 0.6),
    })),
  };
}

export function mockCopilotDetails(
  since: number,
  until: number,
  tab: ClaudeDetailsTab,
): CopilotDetails {
  const rowsByTab: Record<ClaudeDetailsTab, CopilotDetails["rows"]> = {
    projects: [
      {
        key: "/home/user/tokenflow",
        label: "tokenflow",
        sublabel: "/home/user/tokenflow",
        sourceKind: "vscode",
        totalTokens: 820_000,
        reasoningTokens: 12_000,
        cacheHitRate: 0.87,
        apiValueUsd: 1.72,
        turns: 16,
        sessions: 2,
      },
      {
        key: "~/.copilot/cli-session",
        label: "copilot-cli",
        sublabel: "GitHub Copilot CLI",
        sourceKind: "cli-state",
        totalTokens: 420_000,
        reasoningTokens: 7_000,
        cacheHitRate: 0.84,
        apiValueUsd: 1.12,
        turns: 11,
        sessions: 1,
      },
    ],
    sessions: [
      {
        key: "sess_copilot_01",
        label: "refactor-auth",
        sublabel: "tokenflow",
        sourceKind: "vscode",
        totalTokens: 640_000,
        reasoningTokens: 9_500,
        cacheHitRate: 0.88,
        apiValueUsd: 1.4,
        turns: 13,
        sessions: 1,
      },
      {
        key: "sess_copilot_02",
        label: "cli:fix-flaky-tests",
        sublabel: "copilot-cli",
        sourceKind: "cli-state",
        totalTokens: 420_000,
        reasoningTokens: 7_000,
        cacheHitRate: 0.84,
        apiValueUsd: 1.12,
        turns: 11,
        sessions: 1,
      },
    ],
    models: [
      {
        key: "claude-sonnet-4.5",
        label: "claude-sonnet-4.5",
        sublabel: null,
        sourceKind: null,
        totalTokens: 900_000,
        reasoningTokens: 14_000,
        cacheHitRate: 0.87,
        apiValueUsd: 2.1,
        turns: 19,
        sessions: 2,
      },
      {
        key: "gpt-5.1-copilot",
        label: "gpt-5.1-copilot",
        sublabel: null,
        sourceKind: null,
        totalTokens: 340_000,
        reasoningTokens: 5_000,
        cacheHitRate: 0.83,
        apiValueUsd: 0.74,
        turns: 8,
        sessions: 1,
      },
    ],
  };

  return {
    rows: rowsByTab[tab],
    sessionCount: 3,
    turns: 27,
    tab,
    since,
    until,
  };
}

export function mockCopilotStatus(): CopilotStatus {
  const snap = mockCopilotSnapshot();
  return {
    detected: true,
    enabled: true,
    ideSourcesFound: ["vscode", "vscode-insiders"],
    cliFound: true,
    authSource: "keychain_oauth",
    accountLogin: snap.accountLogin,
    enterpriseHost: snap.enterpriseHost,
    plan: snap.plan,
    limitsStatus: snap.limits.status,
    windows: snap.limits.windows,
    resetDate: snap.limits.resetDate,
    lastSuccessAt: snap.limits.updatedAt,
    lastError: null,
    lastErrorAt: null,
    resolvedConfigDir: "~/.copilot",
    resolvedOtelDir: null,
  };
}

export function mockCopilotCreditSnapshot(): CopilotCreditSnapshot {
  const now = Math.floor(Date.now() / 1000);
  const period = new Date(now * 1000).toISOString().slice(0, 7);
  return {
    isAvailable: true,
    source: "billing_api",
    scope: "personal",
    currency: "USD",
    remainingBalanceUsd: 14.8,
    poolUsd: 28.0,
    grossUsedUsd: 13.2,
    includedDiscountUsd: 10.0,
    netOverageUsd: 3.2,
    includedLeftUsd: 2.0,
    grossAiCredits: 1320,
    monthlyBudgetUsd: null,
    periodKey: period,
    sampledAt: now - 120,
    planLabel: "Pro+",
    resetDate: now + 12 * 86_400,
    tokenBasedBilling: false,
  };
}

export function mockCopilotBillingStatus(): CopilotBillingStatus {
  return {
    configured: true,
    scope: "personal",
    org: null,
    isAvailable: true,
    credit: mockCopilotCreditSnapshot(),
    lastSuccessAt: Math.floor(Date.now() / 1000) - 120,
    lastError: null,
    lastErrorAt: null,
    detectedSku: "mixed",
    pollIntervalSecs: 900,
    monthlyBudgetUsd: null,
  };
}

export function mockCopilotDeviceLoginState(): CopilotDeviceLoginState {
  // Sticky "waiting" so the browser preview demos the full Device Flow UI
  // (code pill, copy & open, polling spinner, cancel) instead of dropping
  // straight back to idle.
  return {
    status: "waiting",
    prompt: {
      deviceCode: "mock-device-code",
      userCode: "TFLOW-MOCK",
      verificationUri: "https://github.com/login/device",
      expiresIn: 900,
      interval: 5,
    },
    accountLogin: null,
    error: null,
  };
}

/** Daily credit-balance points for the shared BalanceChart (browser mock).
 * Interpolates linearly between the period pool and the current remaining
 * balance so the chart renders a smooth decline. */
export function mockCopilotBalanceHistory(
  since: number,
  until: number,
): BalanceSnapshot[] {
  const credit = mockCopilotCreditSnapshot();
  const step = 86_400;
  const first = Math.ceil(since / step) * step;
  const last = Math.min(until, Math.floor(Date.now() / 1000));
  if (last <= first) return [];
  const span = Math.max(1, Math.round((last - first) / step));
  const out: BalanceSnapshot[] = [];
  let index = 0;
  for (let ts = first; ts <= last; ts += step) {
    const progress = index / span;
    const remaining =
      credit.poolUsd - (credit.poolUsd - credit.remainingBalanceUsd) * progress;
    out.push({
      isAvailable: true,
      totalBalance: remaining.toFixed(2),
      currency: credit.currency,
      grantedBalance: credit.includedDiscountUsd.toFixed(2),
      toppedUpBalance: credit.monthlyBudgetUsd?.toFixed(2) ?? null,
      peakBalance: credit.poolUsd.toFixed(2),
      createdAt: ts,
    });
    index += 1;
  }
  return out;
}

// ============================================================================
// Antigravity mock data
// ============================================================================

export function mockAntigravitySnapshot(): AntigravitySnapshot {
  const now = Math.floor(Date.now() / 1000);
  return {
    detected: true,
    enabled: true,
    plan: "pro",
    accountEmail: "octocat@example.com",
    limits: {
      source: "exact",
      status: "ok",
      windows: [
        {
          id: "gemini-3-pro",
          kind: "session",
          label: "Gemini 3 Pro",
          window: {
            usedPercent: 37,
            resetsAt: now + 4 * 3600,
            windowSecs: 5 * 3600,
            remainingSecs: 3 * 3600 + 3600,
            safePacePerDay: null,
            currentPacePerDay: null,
            forecastSecs: null,
            state: "ok",
          },
          showMeter: true,
        },
        {
          id: "claude-sonnet",
          kind: "weekly",
          label: "Claude Sonnet",
          window: {
            usedPercent: 22,
            resetsAt: now + 5 * 86_400,
            windowSecs: 7 * 86_400,
            remainingSecs: 5 * 86_400,
            safePacePerDay: 14.3,
            currentPacePerDay: 3.1,
            forecastSecs: null,
            state: "ok",
          },
          showMeter: true,
        },
      ],
      updatedAt: now - 90,
      error: null,
    },
    today: {
      totalTokens: 2_310_000,
      newInputTokens: 214_000,
      outputTokens: 96_000,
      cacheReadTokens: 1_940_000,
      cacheWriteTokens: 12_000,
      reasoningTokens: 48_000,
      cacheHitRate: 0.84,
      apiValueUsd: 5.12,
      unpricedTokens: 0,
      turns: 41,
      sessions: 4,
    },
    sync: {
      lastScanAt: now - 45,
      indexing: false,
      filesPending: 0,
      parseErrors: 0,
    },
  };
}

export function mockAntigravityUsage(
  since: number,
  until: number,
  bucket: "hour" | "day",
): AntigravityUsageRange {
  const base = mockClaudeUsage(since, until, bucket);
  const totalTokens = Math.round(base.totals.totalTokens * 0.75);
  return {
    since,
    until,
    bucket,
    totals: {
      totalTokens,
      newInputTokens: Math.round(totalTokens * 0.09),
      outputTokens: Math.round(totalTokens * 0.04),
      cacheReadTokens: Math.round(totalTokens * 0.84),
      cacheWriteTokens: Math.round(totalTokens * 0.005),
      reasoningTokens: Math.round(totalTokens * 0.02),
      cacheHitRate: 0.84,
      apiValueUsd: Number(((totalTokens / 1_000_000) * 2.4).toFixed(2)),
      unpricedTokens: 0,
      turns: Math.max(1, Math.round(totalTokens / 56_000)),
      sessions: Math.max(1, Math.round(base.buckets.length / 2)),
    },
    buckets: base.buckets.map((b) => ({
      ...b,
      totalTokens: Math.round(b.totalTokens * 0.75),
    })),
  };
}

export function mockAntigravityDetails(
  since: number,
  until: number,
  tab: ClaudeDetailsTab,
): AntigravityDetails {
  const rowsByTab: Record<ClaudeDetailsTab, AntigravityDetails["rows"]> = {
    projects: [
      {
        key: "tokenflow",
        label: "TokenFlow",
        sublabel: "~/Projects/TokenFlow",
        sourceKind: "ide",
        totalTokens: 4_820_000,
        reasoningTokens: 96_000,
        cacheHitRate: 0.86,
        apiValueUsd: 11.42,
        turns: 87,
        sessions: 5,
      },
      {
        key: "sideproject",
        label: "sideproject",
        sublabel: "~/Projects/sideproject",
        sourceKind: "cli",
        totalTokens: 1_240_000,
        reasoningTokens: 18_000,
        cacheHitRate: 0.71,
        apiValueUsd: 3.18,
        turns: 24,
        sessions: 3,
      },
    ],
    sessions: [
      {
        key: "session-a",
        label: "Refactor dashboard layout",
        sublabel: "TokenFlow",
        sourceKind: "ide",
        totalTokens: 2_140_000,
        reasoningTokens: 52_000,
        cacheHitRate: 0.88,
        apiValueUsd: 5.02,
        turns: 38,
        sessions: 1,
      },
      {
        key: "session-b",
        label: "Fix parser dedup bug",
        sublabel: "TokenFlow",
        sourceKind: "cli",
        totalTokens: 980_000,
        reasoningTokens: 21_000,
        cacheHitRate: 0.74,
        apiValueUsd: 2.44,
        turns: 19,
        sessions: 1,
      },
    ],
    models: [
      {
        key: "gemini-3-pro",
        label: "Gemini 3 Pro",
        sublabel: null,
        sourceKind: "ide",
        totalTokens: 3_910_000,
        reasoningTokens: 84_000,
        cacheHitRate: 0.85,
        apiValueUsd: 9.31,
        turns: 71,
        sessions: 6,
      },
      {
        key: "claude-sonnet-4-5",
        label: "Claude Sonnet 4.5",
        sublabel: null,
        sourceKind: "cli",
        totalTokens: 2_150_000,
        reasoningTokens: 30_000,
        cacheHitRate: 0.82,
        apiValueUsd: 5.29,
        turns: 40,
        sessions: 2,
      },
    ],
  };
  const rows = rowsByTab[tab];
  return {
    rows,
    sessionCount: rows.reduce((sum, row) => sum + row.sessions, 0),
    turns: rows.reduce((sum, row) => sum + row.turns, 0),
    tab,
    since,
    until,
  };
}

export function mockAntigravityStatus(): AntigravityStatus {
  const snap = mockAntigravitySnapshot();
  return {
    detected: snap.detected,
    enabled: snap.enabled,
    sourcesFound: true,
    cliFound: false,
    authSource: "rpc",
    accountEmail: snap.accountEmail,
    plan: snap.plan,
    limitsStatus: snap.limits.status,
    windows: snap.limits.windows,
    lastSuccessAt: snap.limits.updatedAt,
    lastError: null,
    lastErrorAt: null,
    resolvedConfigDir: "~/.gemini/antigravity",
    signedIn: false,
  };
}

// ============================================================================
// Gemini CLI mock data
// ============================================================================

export function mockGeminiSnapshot(): GeminiSnapshot {
  const now = Math.floor(Date.now() / 1000);
  return {
    detected: true,
    enabled: true,
    plan: "Gemini Code Assist",
    accountEmail: "octocat@example.com",
    limits: {
      source: "exact",
      status: "ok",
      windows: [
        {
          id: "gemini-2-5-pro",
          kind: "session",
          label: "Gemini 2.5 Pro",
          window: {
            usedPercent: 51,
            resetsAt: now + 3 * 3600,
            windowSecs: 5 * 3600,
            remainingSecs: 3 * 3600,
            safePacePerDay: null,
            currentPacePerDay: null,
            forecastSecs: null,
            state: "ok",
          },
          showMeter: true,
        },
        {
          id: "gemini-2-5-flash",
          kind: "weekly",
          label: "Gemini 2.5 Flash",
          window: {
            usedPercent: 12,
            resetsAt: now + 6 * 86_400,
            windowSecs: 7 * 86_400,
            remainingSecs: 6 * 86_400,
            safePacePerDay: 14.3,
            currentPacePerDay: 2.0,
            forecastSecs: null,
            state: "ok",
          },
          showMeter: true,
        },
      ],
      updatedAt: now - 60,
      error: null,
    },
    today: {
      totalTokens: 1_680_000,
      newInputTokens: 158_000,
      outputTokens: 74_000,
      cacheReadTokens: 1_410_000,
      cacheWriteTokens: 0,
      reasoningTokens: 38_000,
      cacheHitRate: 0.84,
      apiValueUsd: 3.46,
      unpricedTokens: 0,
      turns: 33,
      sessions: 3,
    },
    sync: {
      lastScanAt: now - 20,
      indexing: false,
      filesPending: 0,
      parseErrors: 0,
    },
  };
}

export function mockGeminiUsage(
  since: number,
  until: number,
  bucket: "hour" | "day",
): GeminiUsageRange {
  const base = mockClaudeUsage(since, until, bucket);
  const totalTokens = Math.round(base.totals.totalTokens * 0.55);
  return {
    since,
    until,
    bucket,
    totals: {
      totalTokens,
      newInputTokens: Math.round(totalTokens * 0.095),
      outputTokens: Math.round(totalTokens * 0.045),
      cacheReadTokens: Math.round(totalTokens * 0.84),
      cacheWriteTokens: 0,
      reasoningTokens: Math.round(totalTokens * 0.023),
      cacheHitRate: 0.84,
      apiValueUsd: Number(((totalTokens / 1_000_000) * 1.9).toFixed(2)),
      unpricedTokens: 0,
      turns: Math.max(1, Math.round(totalTokens / 51_000)),
      sessions: Math.max(1, Math.round(base.buckets.length / 2)),
    },
    buckets: base.buckets.map((b) => ({
      ...b,
      totalTokens: Math.round(b.totalTokens * 0.55),
    })),
  };
}

export function mockGeminiDetails(
  since: number,
  until: number,
  tab: ClaudeDetailsTab,
): GeminiDetails {
  const rowsByTab: Record<ClaudeDetailsTab, GeminiDetails["rows"]> = {
    projects: [
      {
        key: "tokenflow",
        label: "TokenFlow",
        sublabel: "~/Projects/TokenFlow",
        sourceKind: "cli-json",
        totalTokens: 3_260_000,
        reasoningTokens: 71_000,
        cacheHitRate: 0.85,
        apiValueUsd: 6.84,
        turns: 62,
        sessions: 4,
      },
      {
        key: "scratchpad",
        label: "scratchpad",
        sublabel: "~/Projects/scratchpad",
        sourceKind: "cli-jsonl",
        totalTokens: 820_000,
        reasoningTokens: 12_000,
        cacheHitRate: 0.68,
        apiValueUsd: 1.72,
        turns: 17,
        sessions: 2,
      },
    ],
    sessions: [
      {
        key: "session-a",
        label: "Draft release notes",
        sublabel: "TokenFlow",
        sourceKind: "cli-json",
        totalTokens: 1_420_000,
        reasoningTokens: 34_000,
        cacheHitRate: 0.87,
        apiValueUsd: 2.98,
        turns: 27,
        sessions: 1,
      },
      {
        key: "session-b",
        label: "Triage CI failure",
        sublabel: "TokenFlow",
        sourceKind: "cli-json",
        totalTokens: 760_000,
        reasoningTokens: 15_000,
        cacheHitRate: 0.79,
        apiValueUsd: 1.61,
        turns: 14,
        sessions: 1,
      },
    ],
    models: [
      {
        key: "gemini-2-5-pro",
        label: "Gemini 2.5 Pro",
        sublabel: null,
        sourceKind: "cli-json",
        totalTokens: 2_880_000,
        reasoningTokens: 64_000,
        cacheHitRate: 0.86,
        apiValueUsd: 6.05,
        turns: 55,
        sessions: 5,
      },
      {
        key: "gemini-2-5-flash",
        label: "Gemini 2.5 Flash",
        sublabel: null,
        sourceKind: "cli-jsonl",
        totalTokens: 1_200_000,
        reasoningTokens: 19_000,
        cacheHitRate: 0.72,
        apiValueUsd: 2.51,
        turns: 24,
        sessions: 1,
      },
    ],
  };
  const rows = rowsByTab[tab];
  return {
    rows,
    sessionCount: rows.reduce((sum, row) => sum + row.sessions, 0),
    turns: rows.reduce((sum, row) => sum + row.turns, 0),
    tab,
    since,
    until,
  };
}

export function mockGeminiStatus(): GeminiStatus {
  const snap = mockGeminiSnapshot();
  return {
    detected: snap.detected,
    enabled: snap.enabled,
    sourcesFound: true,
    localCredsFound: true,
    authSource: "local_creds",
    accountEmail: snap.accountEmail,
    plan: snap.plan,
    limitsStatus: snap.limits.status,
    windows: snap.limits.windows,
    lastSuccessAt: snap.limits.updatedAt,
    lastError: null,
    lastErrorAt: null,
    resolvedConfigDir: "~/.gemini",
    signedIn: false,
  };
}

/** Shared Google PKCE sign-in state for the browser preview. */
export function mockGoogleLoginState(): GoogleLoginState {
  return { status: "idle", error: null, accountEmail: null };
}

// ============================================================================
// OpenCode mock data
// ============================================================================

export function mockOpenCodeSnapshot(): OpenCodeSnapshot {
  const now = Math.floor(Date.now() / 1000);
  return {
    detected: true,
    enabled: true,
    plan: "Go",
    accountEmail: "octocat@example.com",
    orgName: "TokenFlow Org",
    limits: {
      source: "zen_api",
      status: "ok",
      hasGoPlan: true,
      windows: [
        {
          id: "five_hour",
          kind: "five_hour",
          label: "5-hour limit",
          window: {
            usedPercent: 42,
            resetsAt: now + 2 * 3600,
            windowSecs: 5 * 3600,
            remainingSecs: 2 * 3600,
            safePacePerDay: null,
            currentPacePerDay: null,
            forecastSecs: null,
            state: "ok",
          },
          showMeter: true,
        },
        {
          id: "weekly",
          kind: "weekly",
          label: "Weekly limit",
          window: {
            usedPercent: 18,
            resetsAt: now + 5 * 86_400,
            windowSecs: 7 * 86_400,
            remainingSecs: 5 * 86_400,
            safePacePerDay: 96.0,
            currentPacePerDay: 21.4,
            forecastSecs: null,
            state: "ok",
          },
          showMeter: true,
        },
        {
          id: "monthly",
          kind: "monthly",
          label: "Monthly limit",
          window: {
            usedPercent: 9,
            resetsAt: now + 18 * 86_400,
            windowSecs: 30 * 86_400,
            remainingSecs: 18 * 86_400,
            safePacePerDay: null,
            currentPacePerDay: null,
            forecastSecs: null,
            state: "ok",
          },
          showMeter: false,
        },
      ],
      updatedAt: now - 90,
      error: null,
    },
    today: {
      totalTokens: 2_940_000,
      newInputTokens: 214_000,
      outputTokens: 96_000,
      cacheReadTokens: 2_510_000,
      cacheWriteTokens: 120_000,
      reasoningTokens: 51_000,
      cacheHitRate: 0.86,
      apiValueUsd: 5.12,
      unpricedTokens: 0,
      turns: 47,
      sessions: 4,
    },
    sync: {
      lastScanAt: now - 30,
      indexing: false,
      filesPending: 0,
      parseErrors: 0,
    },
  };
}

export function mockOpenCodeUsage(
  since: number,
  until: number,
  bucket: "hour" | "day",
): OpenCodeUsageRange {
  const base = mockClaudeUsage(since, until, bucket);
  const totalTokens = Math.round(base.totals.totalTokens * 0.38);
  return {
    since,
    until,
    bucket,
    totals: {
      totalTokens,
      newInputTokens: Math.round(totalTokens * 0.075),
      outputTokens: Math.round(totalTokens * 0.035),
      cacheReadTokens: Math.round(totalTokens * 0.85),
      cacheWriteTokens: Math.round(totalTokens * 0.04),
      reasoningTokens: Math.round(totalTokens * 0.018),
      cacheHitRate: 0.86,
      apiValueUsd: Number(((totalTokens / 1_000_000) * 1.7).toFixed(2)),
      unpricedTokens: 0,
      turns: Math.max(1, Math.round(totalTokens / 62_000)),
      sessions: Math.max(1, Math.round(base.buckets.length / 2)),
    },
    buckets: base.buckets.map((b) => ({
      ...b,
      totalTokens: Math.round(b.totalTokens * 0.38),
    })),
  };
}

export function mockMistralUsage(
  since: number,
  until: number,
  bucket: "hour" | "day",
): MistralUsageRange {
  const base = mockClaudeUsage(since, until, bucket);
  return {
    since,
    until,
    bucket,
    buckets: base.buckets.map((b) => ({
      ...b,
      totalTokens: Math.round(b.totalTokens * 0.12),
    })),
  };
}

export function mockOpenCodeDetails(
  since: number,
  until: number,
  tab: ClaudeDetailsTab,
): OpenCodeDetails {
  const rowsByTab: Record<ClaudeDetailsTab, OpenCodeDetails["rows"]> = {
    projects: [
      {
        key: "tokenflow",
        label: "TokenFlow",
        sublabel: "~/Projects/TokenFlow",
        sourceKind: "v2",
        totalTokens: 4_120_000,
        reasoningTokens: 88_000,
        cacheHitRate: 0.87,
        apiValueUsd: 7.42,
        turns: 78,
        sessions: 5,
      },
      {
        key: "scratchpad",
        label: "scratchpad",
        sublabel: "~/Projects/scratchpad",
        sourceKind: "v1",
        totalTokens: 640_000,
        reasoningTokens: 9_000,
        cacheHitRate: 0.71,
        apiValueUsd: 1.18,
        turns: 13,
        sessions: 2,
      },
    ],
    sessions: [
      {
        key: "session-a",
        label: "Refactor proxy engine",
        sublabel: "TokenFlow",
        sourceKind: "v2",
        totalTokens: 1_860_000,
        reasoningTokens: 41_000,
        cacheHitRate: 0.88,
        apiValueUsd: 3.34,
        turns: 32,
        sessions: 1,
      },
      {
        key: "session-b",
        label: "Debug CSV export",
        sublabel: "TokenFlow",
        sourceKind: "v2",
        totalTokens: 940_000,
        reasoningTokens: 18_000,
        cacheHitRate: 0.81,
        apiValueUsd: 1.69,
        turns: 19,
        sessions: 1,
      },
    ],
    models: [
      {
        key: "claude-sonnet-4-5",
        label: "Claude Sonnet 4.5",
        sublabel: null,
        sourceKind: "v2",
        totalTokens: 3_480_000,
        reasoningTokens: 76_000,
        cacheHitRate: 0.87,
        apiValueUsd: 6.27,
        turns: 68,
        sessions: 6,
      },
      {
        key: "gpt-5.2-codex",
        label: "GPT-5.2 Codex",
        sublabel: null,
        sourceKind: "v1",
        totalTokens: 1_280_000,
        reasoningTokens: 21_000,
        cacheHitRate: 0.74,
        apiValueUsd: 2.33,
        turns: 23,
        sessions: 1,
      },
    ],
  };
  const rows = rowsByTab[tab];
  return {
    rows,
    sessionCount: rows.reduce((sum, row) => sum + row.sessions, 0),
    turns: rows.reduce((sum, row) => sum + row.turns, 0),
    tab,
    since,
    until,
  };
}

export function mockOpenCodeStatus(): OpenCodeStatus {
  const snap = mockOpenCodeSnapshot();
  const now = Math.floor(Date.now() / 1000);
  return {
    detected: snap.detected,
    enabled: snap.enabled,
    dbFound: true,
    credentialSource: "oauth",
    accountEmail: snap.accountEmail,
    orgId: "org_tokenflow",
    orgName: snap.orgName,
    hasGoPlan: snap.limits.hasGoPlan,
    planLabel: snap.plan,
    limitsStatus: snap.limits.status,
    windows: snap.limits.windows,
    lastSuccessAt: snap.limits.updatedAt,
    lastError: null,
    lastErrorAt: null,
    resolvedDataDir: "~/.local/share/opencode",
    goApiKeyConfigured: false,
    consoleCookieConfigured: false,
    billingLastSuccessAt: now - 240,
    billingLastError: null,
    billingLastErrorAt: null,
  };
}

export function mockOpenCodeCreditSnapshot(): OpenCodeCreditSnapshot {
  return {
    isAvailable: true,
    source: "oauth",
    billingMode: "prepaid",
    mode: "pay-as-you-go",
    orgId: "org_tokenflow",
    orgName: "TokenFlow Org",
    currency: "USD",
    balanceUsd: 18.42,
    creditLimitUsd: 50.0,
    availableUsd: 18.42,
    sampledAt: Math.floor(Date.now() / 1000) - 180,
    peakBalance: "25.00",
  };
}

/** Daily credit-balance points for the shared BalanceChart (browser mock).
 * Interpolates linearly between the credit limit and the current balance. */
export function mockOpenCodeBalanceHistory(
  since: number,
  until: number,
): BalanceSnapshot[] {
  const credit = mockOpenCodeCreditSnapshot();
  const step = 86_400;
  const first = Math.ceil(since / step) * step;
  const last = Math.min(until, Math.floor(Date.now() / 1000));
  if (last <= first) return [];
  const span = Math.max(1, Math.round((last - first) / step));
  const out: BalanceSnapshot[] = [];
  let index = 0;
  const pool = credit.creditLimitUsd ?? credit.balanceUsd * 2.5;
  for (let ts = first; ts <= last; ts += step) {
    const progress = index / span;
    const remaining = pool - (pool - credit.balanceUsd) * progress;
    out.push({
      isAvailable: true,
      totalBalance: remaining.toFixed(2),
      currency: credit.currency,
      grantedBalance: null,
      toppedUpBalance: credit.creditLimitUsd?.toFixed(2) ?? null,
      peakBalance: pool.toFixed(2),
      createdAt: ts,
    });
    index += 1;
  }
  return out;
}

export function mockOpenRouterSnapshot(): OpenRouterSnapshot {
  return {
    isAvailable: true,
    currency: "USD",
    keyType: "management",
    planLabel: "Management",
    hasCreditsAccess: true,
    remainingCreditsUsd: 60.0,
    totalCreditsUsd: 100.0,
    totalUsageUsd: 40.0,
    keyLimitUsd: 30.0,
    keyLimitUsedUsd: 9.75,
    keyLimitRemainingUsd: 20.25,
    keyLimitReset: "monthly",
    includeByokInLimit: true,
    usageDailyUsd: 1.25,
    usageWeeklyUsd: 4.5,
    usageMonthlyUsd: 9.75,
    usageAllTimeUsd: 42.5,
    byokUsageDailyUsd: 0.5,
    byokUsageWeeklyUsd: 1.5,
    byokUsageMonthlyUsd: 3.0,
    byokUsageAllTimeUsd: 3.0,
    sampledAt: Math.floor(Date.now() / 1000) - 180,
  };
}

export function mockOpenRouterStatus(): OpenRouterStatus {
  const now = Math.floor(Date.now() / 1000);
  return {
    hasApiKey: true,
    keySource: "keychain",
    lastSuccessAt: now - 240,
    lastError: null,
    lastErrorAt: null,
    latest: mockOpenRouterSnapshot(),
    pollIntervalSecs: 900,
  };
}

/** Daily remaining-credit points for the shared BalanceChart (browser mock).
 * Interpolates linearly between the total credits and the current balance. */
export function mockOpenRouterBalanceHistory(
  since: number,
  until: number,
): BalanceSnapshot[] {
  const snap = mockOpenRouterSnapshot();
  const step = 86_400;
  const first = Math.ceil(since / step) * step;
  const last = Math.min(until, Math.floor(Date.now() / 1000));
  if (last <= first) return [];
  const span = Math.max(1, Math.round((last - first) / step));
  const out: BalanceSnapshot[] = [];
  let index = 0;
  const pool = snap.totalCreditsUsd ?? (snap.remainingCreditsUsd ?? 0) * 2;
  for (let ts = first; ts <= last; ts += step) {
    const progress = index / span;
    const remaining =
      pool - (pool - (snap.remainingCreditsUsd ?? 0)) * progress;
    out.push({
      isAvailable: true,
      totalBalance: remaining.toFixed(2),
      currency: snap.currency,
      grantedBalance: null,
      toppedUpBalance: snap.totalCreditsUsd?.toFixed(2) ?? null,
      peakBalance: pool.toFixed(2),
      createdAt: ts,
    });
    index += 1;
  }
  return out;
}

// ============================================================================
// Mistral mock data
// ============================================================================

export function mockMistralSnapshot(): MistralSnapshot {
  const now = Math.floor(Date.now() / 1000);
  const daily: DailyUsage[] = [];
  for (let offset = 6; offset >= 0; offset -= 1) {
    const seed = mockSeed(`mistral-daily-${offset}`);
    const newInput = 120_000 + Math.floor(noise(seed) * 150_000);
    const output = 28_000 + Math.floor(noise(seed + 1) * 42_000);
    // Context is a per-request gauge, so the mock stores one peak prompt.
    const context =
      newInput + Math.floor(newInput * (1.4 + noise(seed + 2) * 2.2)) + 512;
    // Vibe cache hit hovers around 35%.
    const cached = Math.floor(context * (0.28 + noise(seed + 3) * 0.14));
    daily.push({
      date: dateKeyDaysAgo(offset),
      newInputTokens: newInput,
      outputTokens: output,
      contextTokens: context,
      cachedInputTokens: cached,
      contextProcessedTokens: context,
      cachedProcessedTokens: cached,
      totalTokens: newInput + output,
      requests: 3 + Math.floor(noise(seed + 4) * 9),
      cacheHitRate: context > 0 ? cached / context : 0,
    });
  }
  return {
    totals: {
      totalTokens: 2_304_000,
      newInputTokens: 1_240_000,
      outputTokens: 310_000,
      cacheReadTokens: 668_000,
      cacheWriteTokens: 86_000,
      cacheHitRate: 0.35,
      apiValueUsd: 6.42,
      unpricedTokens: 142_000,
      turns: 63,
      sessions: 6,
    },
    models: [
      {
        model: "mistral-large-latest",
        engine: "mistral",
        newInputTokens: 420_000,
        outputTokens: 96_000,
        contextTokens: 1_180_000,
        cachedInputTokens: 300_000,
        totalTokens: 816_000,
        requests: 18,
        cacheHitRate: 0.417,
      },
      {
        model: "devstral-medium-latest",
        engine: "mistral",
        newInputTokens: 380_000,
        outputTokens: 118_000,
        contextTokens: 940_000,
        cachedInputTokens: 196_000,
        totalTokens: 694_000,
        requests: 21,
        cacheHitRate: 0.34,
      },
      {
        model: "mistral-small-latest",
        engine: "mistral",
        newInputTokens: 298_000,
        outputTokens: 64_000,
        contextTokens: 720_000,
        cachedInputTokens: 106_000,
        totalTokens: 468_000,
        requests: 17,
        cacheHitRate: 0.263,
      },
      {
        // Not in the local pricing table: counts toward unpricedTokens.
        model: "mistral-mythos-9",
        engine: "mistral",
        newInputTokens: 142_000,
        outputTokens: 32_000,
        contextTokens: 310_000,
        cachedInputTokens: 66_000,
        totalTokens: 240_000,
        requests: 7,
        cacheHitRate: 0.317,
      },
    ],
    daily,
    recentSessions: [
      {
        sessionId: "9f2c81d4-6b0a-4c2e-9d1f-5a83e0b7c412",
        title: "Refactor billing poller retry path",
        model: "mistral-large-latest",
        projectLabel: "tokenflow",
        totalTokens: 842_000,
        costUsd: 2.94,
        updatedAt: now - 900,
      },
      {
        sessionId: "1c77b0aa-3e58-4f91-b2d6-0c47a9e1f803",
        title: null,
        model: "devstral-medium-latest",
        projectLabel: "mistral-vibe-playground",
        totalTokens: 315_000,
        costUsd: 0.51,
        updatedAt: now - 5_400,
      },
      {
        sessionId: "77e0d3c9-8a14-4b60-9f2e-c1d5b7a3e964",
        title: "Docs pass for Vibe quota meters",
        model: "mistral-small-latest",
        projectLabel: "tokenflow-docs",
        totalTokens: 96_000,
        costUsd: 0.04,
        updatedAt: now - 21_600,
      },
      {
        sessionId: "b51a09ef-2d73-4e08-a6c1-8f92d4b0e517",
        title: null,
        model: "mistral-mythos-9",
        projectLabel: null,
        totalTokens: 240_000,
        costUsd: 0.0,
        updatedAt: now - 86_400,
      },
      {
        sessionId: "e42f7710-5c96-4a3d-b8e2-1d06f3a9c278",
        title: "Tighten cookie parse fallbacks",
        model: "devstral-medium-latest",
        projectLabel: "tokenflow",
        totalTokens: 458_000,
        costUsd: 0.77,
        updatedAt: now - 172_800,
      },
    ],
    limits: {
      source: "standard_api",
      status: "ok",
      windows: [
        {
          id: "vibe_5h",
          kind: "five_hour",
          label: "5 hours",
          window: {
            usedPercent: 42.5,
            resetsAt: now + 2 * 3600,
            windowSecs: 18_000,
            remainingSecs: 2 * 3600,
            safePacePerDay: null,
            currentPacePerDay: null,
            forecastSecs: null,
            state: "ok",
          },
          showMeter: true,
        },
        {
          id: "vibe_week",
          kind: "weekly",
          label: "Weekly",
          window: {
            usedPercent: 18.0,
            resetsAt: now + 5 * 86_400,
            windowSecs: 604_800,
            remainingSecs: 5 * 86_400,
            safePacePerDay: 96.0,
            currentPacePerDay: 21.4,
            forecastSecs: null,
            state: "ok",
          },
          showMeter: true,
        },
        {
          id: "vibe_month",
          kind: "monthly",
          label: "Monthly",
          window: {
            usedPercent: 9.5,
            resetsAt: now + 18 * 86_400,
            windowSecs: 2_592_000,
            remainingSecs: 18 * 86_400,
            safePacePerDay: null,
            currentPacePerDay: null,
            forecastSecs: null,
            state: "ok",
          },
          showMeter: false,
        },
      ],
      updatedAt: now - 120,
      error: null,
      accountEmail: "dev@tokenflow.local",
      planName: "TEAM",
      orgName: "TokenFlow Labs",
      workspaceName: null,
      credentialSource: "vibe_keyring",
    },
    sync: {
      lastScanAt: now - 45,
      indexing: false,
      filesPending: 0,
      parseErrors: 0,
    },
    configured: true,
  };
}

export function mockMistralBalanceSnapshot(): MistralBalanceSnapshot {
  const now = Math.floor(Date.now() / 1000);
  return {
    isAvailable: true,
    currency: "EUR",
    planName: "INDIVIDUAL",
    enterprise: false,
    paygEnabled: true,
    vibePaygEnabled: true,
    hasStandardAccess: true,
    hasAdminAccess: false,
    hasCookieAccess: false,
    apiBudgetInitial: 20.0,
    apiBudgetUsed: 7.35,
    apiBudgetRemaining: 12.65,
    apiBudgetUsedPct: 36.75,
    apiBudgetResetsAt: now + 12 * 86_400,
    vibeBudgetInitial: 10.0,
    vibeBudgetUsed: 2.1,
    vibeBudgetRemaining: 7.9,
    vibeBudgetUsedPct: 21.0,
    vibeBudgetResetsAt: now + 12 * 86_400,
    walletCreditsRemaining: 12.5,
    walletCurrency: "EUR",
    adminCapLimit: null,
    adminCapUsed: null,
    adminCapNoLimit: null,
    adminCapReached: null,
    adminCapCurrency: null,
    adminPaymentFailure: null,
    adminRps: null,
    adminRateLimitsJson: null,
    adminSeatSummaryJson: null,
    spendingLimitsJson: JSON.stringify({
      api_keys: [
        {
          name: "TokenFlow",
          limit: 50.0,
          used: 7.35,
          currency: "EUR",
          period: "monthly",
        },
      ],
      user_limits: [],
    }),
    apiBlockedReason: null,
    apiBlockedMessage: null,
    vibeBlockedReason: null,
    vibeBlockedMessage: null,
    sampleAt: now - 210,
  };
}

export function mockMistralKeyStatus(): MistralKeyStatus {
  return {
    standard: { configured: true, source: "vibe_env", accountEmail: null },
    admin: { configured: false, source: "none", accountEmail: null },
    cookie: { configured: false, source: "none", accountEmail: null },
  };
}

export function mockMistralDetails(
  since: number,
  until: number,
): MistralDetails {
  const snap = mockMistralSnapshot();
  return {
    sessions: snap.recentSessions,
    projects: [
      {
        key: "tokenflow",
        label: "tokenflow",
        sublabel: "~/projects/tokenflow",
        sourceKind: "vibe_v3",
        totalTokens: 1_300_000,
        cacheHitRate: 0.38,
        apiValueUsd: 3.71,
        turns: 34,
        sessions: 2,
      },
      {
        key: "mistral-vibe-playground",
        label: "mistral-vibe-playground",
        sublabel: null,
        sourceKind: "vibe_v2",
        totalTokens: 773_000,
        cacheHitRate: 0.31,
        apiValueUsd: 1.28,
        turns: 19,
        sessions: 2,
      },
      {
        key: "tokenflow-docs",
        label: "tokenflow-docs",
        sublabel: "~/projects/tokenflow-docs",
        sourceKind: "vibe_legacy",
        totalTokens: 96_000,
        cacheHitRate: 0.29,
        apiValueUsd: 0.04,
        turns: 8,
        sessions: 1,
      },
    ],
    models: snap.models,
    limits: snap.limits.windows,
    since,
    until,
  };
}

/** Daily included-API-budget points for the shared BalanceChart (browser mock).
 * Interpolates linearly between the monthly budget and the current balance. */
export function mockMistralBalanceHistory(
  since: number,
  until: number,
): BalanceSnapshot[] {
  const snap = mockMistralBalanceSnapshot();
  const step = 86_400;
  const first = Math.ceil(since / step) * step;
  const last = Math.min(until, Math.floor(Date.now() / 1000));
  if (last <= first) return [];
  const span = Math.max(1, Math.round((last - first) / step));
  const out: BalanceSnapshot[] = [];
  let index = 0;
  const pool = snap.apiBudgetInitial ?? (snap.apiBudgetRemaining ?? 0) * 2;
  for (let ts = first; ts <= last; ts += step) {
    const progress = index / span;
    const remaining = pool - (pool - (snap.apiBudgetRemaining ?? 0)) * progress;
    out.push({
      isAvailable: true,
      totalBalance: remaining.toFixed(2),
      currency: snap.currency,
      grantedBalance: null,
      toppedUpBalance: snap.apiBudgetInitial?.toFixed(2) ?? null,
      peakBalance: pool.toFixed(2),
      createdAt: ts,
    });
    index += 1;
  }
  return out;
}
