import { Suspense, lazy, useCallback, useMemo, useState } from "react";

import { AntigravityCard } from "../components/AntigravityCard";
import { AntigravityDetailsDialog } from "../components/AntigravityDetailsDialog";
import { BalanceSection } from "../components/BalanceSection";
import { ClaudeCard } from "../components/ClaudeCard";
import { ClaudeDetailsDialog } from "../components/ClaudeDetailsDialog";
import { CodexCard } from "../components/CodexCard";
import { CodexDetailsDialog } from "../components/CodexDetailsDialog";
import {
  CodingAgentTabs,
  codingAgentWarningCount,
  type CodingAgentKey,
} from "../components/CodingAgentTabs";
import { CopilotCard } from "../components/CopilotCard";
import { CopilotDetailsDialog } from "../components/CopilotDetailsDialog";
import { GeminiCard } from "../components/GeminiCard";
import { GeminiDetailsDialog } from "../components/GeminiDetailsDialog";
import { Icon } from "../components/Icons";
import {
  ModelBreakdown,
  type ModelRange,
  type ModelTab,
} from "../components/ModelBreakdown";
import { ModelPlotCard } from "../components/ModelPlotCard";
import { MistralCard } from "../components/MistralCard";
import { MistralDetailsDialog } from "../components/MistralDetailsDialog";
import { OpenCodeCard } from "../components/OpenCodeCard";
import { OpenCodeDetailsDialog } from "../components/OpenCodeDetailsDialog";
import { PerformanceStrip } from "../components/PerformanceStrip";
import { RecentRequests } from "../components/RecentRequests";
import { SectionHeader } from "../components/SectionHeader";
import { StatCard } from "../components/StatCard";
import { rangeFor, toUnixBounds, type ChartRange } from "../lib/chartRange";
import {
  dateKeyForMonthOffset,
  formatCompact,
  formatNumber,
  formatPercent,
  todayKey,
} from "../lib/format";
import { buildModelColorMap } from "../lib/modelColors";
import { useModelPerformance } from "../lib/useModelPerformance";
import { useModelUsageRange } from "../lib/useModelUsageRange";
import type { DashboardSummary, SettingsSection } from "../lib/types";

// The heatmap renders 365 cells; splitting it out of the dashboard bundle
// keeps first paint fast.
const ActivityHeatmap = lazy(() =>
  import("../components/ActivityHeatmap").then((module) => ({
    default: module.ActivityHeatmap,
  })),
);

// Static elements keep the memoized StatCard props referentially stable, so
// a snapshot that changes only some values re-renders only the affected card.
const INPUT_ICON = <Icon name="arrow-down-left" />;
const OUTPUT_ICON = <Icon name="arrow-up-right" />;
const CACHE_ICON = <Icon name="database" />;
const RANGE_ICON = <Icon name="activity" />;

export function Dashboard({
  data,
  onOpenSettings,
  onRefresh,
  error,
  copilotError = null,
  opencodeError = null,
  openrouterError = null,
  refreshing = false,
  onModelsChanged,
}: {
  data: DashboardSummary;
  onOpenSettings: (section: SettingsSection) => void;
  onRefresh: () => void;
  /** Non-fatal DeepSeek error from the core snapshot. */
  error: string | null;
  /** Non-fatal Copilot billing error from the core snapshot. */
  copilotError?: string | null;
  /** Non-fatal OpenCode Zen billing error from the core snapshot. */
  opencodeError?: string | null;
  /** Non-fatal OpenRouter error from the core snapshot. */
  openrouterError?: string | null;
  /** Shared refresh-in-progress flag. */
  refreshing?: boolean;
  onModelsChanged: () => void;
}) {
  const [monthOffset, setMonthOffset] = useState(0);
  const [modelMutationKey, setModelMutationKey] = useState(0);
  // The Models card and the Model plot card share one tab and one time range
  // so both views switch together (Usage/Speed × Day/Week/Month/All time).
  const [modelTab, setModelTab] = useState<ModelTab>("usage");
  const [modelRange, setModelRange] = useState<ModelRange>("month");
  // The selected day defaults to today and is always present: the day-detail
  // panel has no nullable state.
  const [selectedDate, setSelectedDate] = useState<string>(() => todayKey());
  const [claudeRange, setClaudeRange] = useState<ChartRange>("day");
  const [claudeDetailsOpen, setClaudeDetailsOpen] = useState(false);
  const [codexRange, setCodexRange] = useState<ChartRange>("day");
  const [codexDetailsOpen, setCodexDetailsOpen] = useState(false);
  const [copilotRange, setCopilotRange] = useState<ChartRange>("day");
  const [copilotDetailsOpen, setCopilotDetailsOpen] = useState(false);
  const [antigravityRange, setAntigravityRange] = useState<ChartRange>("day");
  const [antigravityDetailsOpen, setAntigravityDetailsOpen] = useState(false);
  const [geminiRange, setGeminiRange] = useState<ChartRange>("day");
  const [geminiDetailsOpen, setGeminiDetailsOpen] = useState(false);
  const [opencodeRange, setOpencodeRange] = useState<ChartRange>("day");
  const [opencodeDetailsOpen, setOpencodeDetailsOpen] = useState(false);
  const [mistralRange, setMistralRange] = useState<ChartRange>("day");
  const [mistralDetailsOpen, setMistralDetailsOpen] = useState(false);
  const [activeAgent, setActiveAgent] = useState<CodingAgentKey>(() => {
    try {
      const saved = localStorage.getItem("tokenflow.activeCodingAgent");
      return saved === "codex" ||
        saved === "copilot" ||
        saved === "antigravity" ||
        saved === "gemini" ||
        saved === "opencode" ||
        saved === "mistral"
        ? saved
        : "claude";
    } catch {
      return "claude";
    }
  });

  const handleSelectAgent = useCallback((next: CodingAgentKey) => {
    setActiveAgent(next);
    try {
      localStorage.setItem("tokenflow.activeCodingAgent", next);
    } catch {
      // ignore storage errors
    }
  }, []);

  const showDeepSeek = data.deepseekConfigured;
  const showClaude = data.claude !== null;
  const showCodex = data.codex !== null;
  const showCopilot = data.copilot !== null;
  const showAntigravity = data.antigravity !== null;
  const showGemini = data.gemini !== null;
  const showOpenCode = data.opencode !== null;
  const showMistral = data.mistral !== null;
  const copilotCreditsActive =
    data.copilotBillingConfigured || data.copilotCredits !== null;
  const opencodeCreditsActive =
    data.opencodeBillingConfigured || data.opencodeCredits !== null;
  const mistralBalanceActive =
    data.mistralBillingConfigured || data.mistralBalance !== null;
  const showOpenRouter = data.openrouterConfigured || data.openrouter !== null;
  const hasCodingAgent =
    showClaude ||
    showCodex ||
    showCopilot ||
    showAntigravity ||
    showGemini ||
    showOpenCode ||
    showMistral;
  // The right column appears whenever it has content: the balance section
  // (DeepSeek and/or Copilot credits) and/or a coding-agent card.
  const providerCount =
    Number(
      showDeepSeek ||
        showOpenRouter ||
        copilotCreditsActive ||
        opencodeCreditsActive ||
        mistralBalanceActive,
    ) + Number(hasCodingAgent);
  const balance = data.latestBalance;

  // Available agents drive the tab bar; resolve a render target so a stale
  // stored selection never leaves the agent pane empty.
  const availableAgents: CodingAgentKey[] = [];
  if (showClaude) availableAgents.push("claude");
  if (showCodex) availableAgents.push("codex");
  if (showCopilot) availableAgents.push("copilot");
  if (showAntigravity) availableAgents.push("antigravity");
  if (showGemini) availableAgents.push("gemini");
  if (showOpenCode) availableAgents.push("opencode");
  if (showMistral) availableAgents.push("mistral");
  const resolvedAgent: CodingAgentKey = availableAgents.includes(activeAgent)
    ? activeAgent
    : (availableAgents[0] ?? "claude");
  // "Need attention" count for the usage-limits section header; shares the
  // tab bar's warning logic so the two can never disagree.
  const agentWarnings = codingAgentWarningCount({
    claude: data.claude,
    codex: data.codex,
    copilot: data.copilot,
    antigravity: data.antigravity,
    gemini: data.gemini,
    opencode: data.opencode,
    mistral: data.mistral,
  });
  const activeProxyUrls = useMemo(() => {
    const running = data.proxy.engines.filter((e) => e.enabled && e.running);
    if (running.length > 0) {
      return running.map(
        (e) => `http://${e.bindAddress.replace("0.0.0.0", "127.0.0.1")}`,
      );
    }
    return data.proxy.bindAddress
      ? [`http://${data.proxy.bindAddress.replace("0.0.0.0", "127.0.0.1")}`]
      : ["http://127.0.0.1:11435"];
  }, [data.proxy]);

  const handleModelsChanged = useCallback(() => {
    setModelMutationKey((v) => v + 1);
    onModelsChanged();
  }, [onModelsChanged]);

  // One color map per snapshot drives both the Models card and the day-detail
  // chart so a model's color is identical in both.
  const modelColors = useMemo(
    () => buildModelColorMap(data.models),
    [data.models],
  );

  const modelBounds = useMemo(
    () => (modelRange === "all" ? null : rangeFor(modelRange, selectedDate)),
    [modelRange, selectedDate],
  );
  const modelWindow = useMemo(
    () => (modelBounds ? toUnixBounds(modelBounds) : null),
    [modelBounds],
  );
  const modelRangeLabel = modelBounds?.label ?? "All time";

  const scopedModels = useModelUsageRange(
    modelWindow?.since,
    modelWindow?.until,
    data.totals.requests,
    modelMutationKey,
  );
  const activeModels =
    modelRange === "all" ? data.models : (scopedModels.models ?? []);

  // The Speed payload is fetched once at the Dashboard level so both the
  // Models card and the Model plot card share a single lazy request.
  const modelPerformance = useModelPerformance(
    modelTab === "speed",
    modelWindow?.since,
    modelWindow?.until,
    data.totals.requests,
    modelMutationKey,
  );

  // Stable identities so the memoized heatmap skips re-renders when its data
  // did not change.
  const handleMonthOffsetChange = useCallback((nextOffset: number) => {
    setMonthOffset(nextOffset);
    setSelectedDate((current) => dateKeyForMonthOffset(current, nextOffset));
  }, []);

  // Kept separate from month navigation so "Today" always selects today, even
  // when the current selection is already in the current month.
  const handleGoToToday = useCallback(() => {
    setMonthOffset(0);
    setSelectedDate(todayKey());
  }, []);

  return (
    <div className="space-y-4">
      {data.proxy.error ? (
        <div className="flex flex-wrap items-center gap-3 rounded-2xl border border-rose-500/20 bg-rose-500/[0.06] px-4 py-3">
          <span className="grid h-9 w-9 shrink-0 place-items-center rounded-xl bg-rose-500/10 text-rose-300">
            <Icon name="alert" />
          </span>
          <div className="min-w-0 flex-1">
            <p className="text-sm font-medium text-rose-200">
              {data.proxy.running
                ? "A local AI engine proxy could not start"
                : "Local AI proxies are offline"}
            </p>
            <p className="mt-0.5 break-words text-xs text-rose-300/70">
              {data.proxy.error}
            </p>
          </div>
          <button
            type="button"
            onClick={() => onOpenSettings("local-ai")}
            className="btn-secondary border-rose-400/20 text-rose-200 hover:bg-rose-500/10"
          >
            Open settings
          </button>
        </div>
      ) : data.proxy.enabledCount === 0 ? (
        <div className="flex flex-wrap items-center gap-3 rounded-2xl border border-amber-400/20 bg-amber-400/[0.05] px-4 py-3">
          <span className="grid h-9 w-9 shrink-0 place-items-center rounded-xl bg-amber-400/10 text-amber-300">
            <Icon name="alert" />
          </span>
          <div className="min-w-0 flex-1">
            <p className="text-sm font-medium text-amber-100">
              Local AI proxies are disabled
            </p>
            <p className="mt-0.5 text-xs text-amber-200/70">
              Enable Ollama, Radiance, llama.cpp, vLLM, Strata, Magnitude, or
              Moltra in Settings to capture new local requests.
            </p>
          </div>
          <button
            type="button"
            onClick={() => onOpenSettings("local-ai")}
            className="btn-secondary border-amber-400/20 text-amber-200 hover:bg-amber-400/10"
          >
            Open settings
          </button>
        </div>
      ) : null}

      {data.totals.totalTokens === 0 && data.proxy.running ? (
        <div className="flex flex-wrap items-center gap-3 rounded-2xl border border-teal-400/15 bg-teal-400/[0.045] px-4 py-3">
          <span className="grid h-9 w-9 shrink-0 place-items-center rounded-xl bg-teal-400/10 text-teal-300">
            <Icon name="terminal" />
          </span>
          <div className="min-w-0 flex-1">
            <p className="text-sm font-medium text-teal-100">
              Start tracking in one step
            </p>
            <p className="mt-0.5 text-xs text-teal-200/60">
              Point your local AI client at{" "}
              {activeProxyUrls.map((url, idx) => (
                <span key={url}>
                  {idx > 0 ? " or " : null}
                  <code className="rounded bg-black/20 px-1.5 py-0.5 font-mono text-[11px] text-teal-200">
                    {url}
                  </code>
                </span>
              ))}
              . No changes to your local AI server are needed.
            </p>
          </div>
          <button
            type="button"
            onClick={() => onOpenSettings("local-ai")}
            className="btn-primary"
          >
            Setup guide
          </button>
        </div>
      ) : null}

      <div className="space-y-2.5">
        <h2 className="text-base font-semibold text-muted">
          Local AI Usage Overview
        </h2>
        <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
          <StatCard
            label="Input today"
            value={formatCompact(data.totals.todayNewInputTokens)}
            hint={`${formatNumber(data.totals.todayRequests)} Requests`}
            icon={INPUT_ICON}
            accent="teal"
          />
          <StatCard
            label="Output today"
            value={formatCompact(data.totals.todayOutputTokens)}
            hint="Generated Tokens"
            icon={OUTPUT_ICON}
            accent="sky"
            delay={0.05}
          />
          <StatCard
            label="Cache hit rate"
            value={formatPercent(data.totals.cacheHitRate)}
            hint={`Today ${formatPercent(data.totals.todayCacheHitRate)} · token-weighted`}
            icon={CACHE_ICON}
            accent="violet"
            delay={0.1}
          />
          <StatCard
            label={`Last ${data.rangeDays} days`}
            value={formatCompact(data.totals.totalTokens)}
            hint={`New in ${formatCompact(
              data.totals.newInputTokens,
            )} · Out ${formatCompact(data.totals.outputTokens)}`}
            icon={RANGE_ICON}
            accent="amber"
            delay={0.15}
          />
        </div>
      </div>

      <div className="grid items-stretch gap-4 lg:grid-cols-5">
        <div
          className={
            providerCount === 0
              ? "min-w-0 lg:col-span-5"
              : "min-w-0 lg:col-span-3"
          }
        >
          <Suspense fallback={<HeatmapSkeleton />}>
            <ActivityHeatmap
              daily={data.daily}
              streakDays={data.streakDays}
              monthOffset={monthOffset}
              onMonthOffsetChange={handleMonthOffsetChange}
              onGoToToday={handleGoToToday}
              selectedDate={selectedDate}
              onSelectDate={setSelectedDate}
              models={data.models}
              modelColors={modelColors}
              detailRefreshKey={data.totals.todayRequests}
              modelMutationKey={modelMutationKey}
            />
          </Suspense>
        </div>
        {providerCount > 0 ? (
          <div className="flex flex-col gap-4 lg:col-span-2">
            <BalanceSection
              deepseekConfigured={showDeepSeek}
              deepseekBalance={balance}
              deepseekError={error}
              openrouterConfigured={showOpenRouter}
              openrouter={data.openrouter}
              openrouterError={openrouterError}
              copilotCredits={data.copilotCredits}
              copilotBillingConfigured={data.copilotBillingConfigured}
              copilotPatConfigured={data.copilotBillingPatConfigured}
              copilotError={copilotError}
              opencodeCredits={data.opencodeCredits}
              opencodeBillingConfigured={data.opencodeBillingConfigured}
              opencodeError={opencodeError}
              mistralBalance={data.mistralBalance}
              mistralBillingConfigured={data.mistralBillingConfigured}
              mistralError={data.mistral?.limits.error ?? null}
              selectedDate={selectedDate}
              onRefreshed={onRefresh}
              onOpenSettings={() => onOpenSettings("frontier-ai")}
              refreshing={refreshing}
              compact={hasCodingAgent}
            />
            {availableAgents.length >= 2 ? (
              <div className="flex flex-1 flex-col gap-2">
                <SectionHeader
                  title="AI Usage Limits"
                  context={
                    <>
                      {agentWarnings > 0 ? (
                        <span className="text-warning">
                          ● {agentWarnings} need attention
                        </span>
                      ) : null}
                      {agentWarnings > 0 ? " · " : null}
                      {availableAgents.length} agent
                      {availableAgents.length === 1 ? "" : "s"}
                    </>
                  }
                />
                <CodingAgentTabs
                  active={resolvedAgent}
                  onChange={handleSelectAgent}
                  claude={data.claude}
                  codex={data.codex}
                  copilot={data.copilot}
                  antigravity={data.antigravity}
                  gemini={data.gemini}
                  opencode={data.opencode}
                  mistral={data.mistral}
                />
                <div
                  key={resolvedAgent}
                  className="flex flex-1 flex-col animate-[fade-up_0.18s_ease-out_both]"
                >
                  {resolvedAgent === "claude" && data.claude ? (
                    <ClaudeCard
                      claude={data.claude}
                      selectedDate={selectedDate}
                      range={claudeRange}
                      onRangeChange={setClaudeRange}
                      refreshKey={data.revision}
                      refreshing={refreshing}
                      onRefresh={onRefresh}
                      onOpenDetails={() => setClaudeDetailsOpen(true)}
                      onOpenSettings={() => onOpenSettings("frontier-ai")}
                      compact={showDeepSeek}
                    />
                  ) : null}
                  {resolvedAgent === "codex" && data.codex ? (
                    <CodexCard
                      codex={data.codex}
                      selectedDate={selectedDate}
                      range={codexRange}
                      onRangeChange={setCodexRange}
                      refreshKey={data.revision}
                      refreshing={refreshing}
                      onRefresh={onRefresh}
                      onOpenDetails={() => setCodexDetailsOpen(true)}
                      onOpenSettings={() => onOpenSettings("frontier-ai")}
                      compact={showDeepSeek}
                    />
                  ) : null}
                  {resolvedAgent === "copilot" && data.copilot ? (
                    <CopilotCard
                      copilot={data.copilot}
                      selectedDate={selectedDate}
                      range={copilotRange}
                      onRangeChange={setCopilotRange}
                      refreshKey={data.revision}
                      refreshing={refreshing}
                      onRefresh={onRefresh}
                      onOpenDetails={() => setCopilotDetailsOpen(true)}
                      onOpenSettings={() => onOpenSettings("frontier-ai")}
                      compact={showDeepSeek}
                    />
                  ) : null}
                  {resolvedAgent === "antigravity" && data.antigravity ? (
                    <AntigravityCard
                      antigravity={data.antigravity}
                      selectedDate={selectedDate}
                      range={antigravityRange}
                      onRangeChange={setAntigravityRange}
                      refreshKey={data.revision}
                      refreshing={refreshing}
                      onRefresh={onRefresh}
                      onOpenDetails={() => setAntigravityDetailsOpen(true)}
                      onOpenSettings={() => onOpenSettings("frontier-ai")}
                      compact={showDeepSeek}
                    />
                  ) : null}
                  {resolvedAgent === "gemini" && data.gemini ? (
                    <GeminiCard
                      gemini={data.gemini}
                      selectedDate={selectedDate}
                      range={geminiRange}
                      onRangeChange={setGeminiRange}
                      refreshKey={data.revision}
                      refreshing={refreshing}
                      onRefresh={onRefresh}
                      onOpenDetails={() => setGeminiDetailsOpen(true)}
                      onOpenSettings={() => onOpenSettings("frontier-ai")}
                      compact={showDeepSeek}
                    />
                  ) : null}
                  {resolvedAgent === "opencode" && data.opencode ? (
                    <OpenCodeCard
                      opencode={data.opencode}
                      selectedDate={selectedDate}
                      range={opencodeRange}
                      onRangeChange={setOpencodeRange}
                      refreshKey={data.revision}
                      refreshing={refreshing}
                      onRefresh={onRefresh}
                      onOpenDetails={() => setOpencodeDetailsOpen(true)}
                      onOpenSettings={() => onOpenSettings("frontier-ai")}
                      compact={showDeepSeek}
                    />
                  ) : null}
                  {resolvedAgent === "mistral" && data.mistral ? (
                    <MistralCard
                      mistral={data.mistral}
                      selectedDate={selectedDate}
                      range={mistralRange}
                      onRangeChange={setMistralRange}
                      refreshKey={data.revision}
                      refreshing={refreshing}
                      onRefresh={onRefresh}
                      onOpenDetails={() => setMistralDetailsOpen(true)}
                      onOpenSettings={() => onOpenSettings("frontier-ai")}
                      compact={showDeepSeek}
                    />
                  ) : null}
                </div>
              </div>
            ) : data.claude ? (
              <ClaudeCard
                claude={data.claude}
                selectedDate={selectedDate}
                range={claudeRange}
                onRangeChange={setClaudeRange}
                refreshKey={data.revision}
                refreshing={refreshing}
                onRefresh={onRefresh}
                onOpenDetails={() => setClaudeDetailsOpen(true)}
                onOpenSettings={() => onOpenSettings("frontier-ai")}
                compact={showDeepSeek}
              />
            ) : data.codex ? (
              <CodexCard
                codex={data.codex}
                selectedDate={selectedDate}
                range={codexRange}
                onRangeChange={setCodexRange}
                refreshKey={data.revision}
                refreshing={refreshing}
                onRefresh={onRefresh}
                onOpenDetails={() => setCodexDetailsOpen(true)}
                onOpenSettings={() => onOpenSettings("frontier-ai")}
                compact={showDeepSeek}
              />
            ) : data.copilot ? (
              <CopilotCard
                copilot={data.copilot}
                selectedDate={selectedDate}
                range={copilotRange}
                onRangeChange={setCopilotRange}
                refreshKey={data.revision}
                refreshing={refreshing}
                onRefresh={onRefresh}
                onOpenDetails={() => setCopilotDetailsOpen(true)}
                onOpenSettings={() => onOpenSettings("frontier-ai")}
                compact={showDeepSeek}
              />
            ) : data.antigravity ? (
              <AntigravityCard
                antigravity={data.antigravity}
                selectedDate={selectedDate}
                range={antigravityRange}
                onRangeChange={setAntigravityRange}
                refreshKey={data.revision}
                refreshing={refreshing}
                onRefresh={onRefresh}
                onOpenDetails={() => setAntigravityDetailsOpen(true)}
                onOpenSettings={() => onOpenSettings("frontier-ai")}
                compact={showDeepSeek}
              />
            ) : data.gemini ? (
              <GeminiCard
                gemini={data.gemini}
                selectedDate={selectedDate}
                range={geminiRange}
                onRangeChange={setGeminiRange}
                refreshKey={data.revision}
                refreshing={refreshing}
                onRefresh={onRefresh}
                onOpenDetails={() => setGeminiDetailsOpen(true)}
                onOpenSettings={() => onOpenSettings("frontier-ai")}
                compact={showDeepSeek}
              />
            ) : data.opencode ? (
              <OpenCodeCard
                opencode={data.opencode}
                selectedDate={selectedDate}
                range={opencodeRange}
                onRangeChange={setOpencodeRange}
                refreshKey={data.revision}
                refreshing={refreshing}
                onRefresh={onRefresh}
                onOpenDetails={() => setOpencodeDetailsOpen(true)}
                onOpenSettings={() => onOpenSettings("frontier-ai")}
                compact={showDeepSeek}
              />
            ) : data.mistral ? (
              <MistralCard
                mistral={data.mistral}
                selectedDate={selectedDate}
                range={mistralRange}
                onRangeChange={setMistralRange}
                refreshKey={data.revision}
                refreshing={refreshing}
                onRefresh={onRefresh}
                onOpenDetails={() => setMistralDetailsOpen(true)}
                onOpenSettings={() => onOpenSettings("frontier-ai")}
                compact={showDeepSeek}
              />
            ) : null}
          </div>
        ) : null}
      </div>

      {showClaude ? (
        <ClaudeDetailsDialog
          open={claudeDetailsOpen}
          onClose={() => setClaudeDetailsOpen(false)}
          selectedDate={selectedDate}
          initialRange={claudeRange}
        />
      ) : null}

      {showCodex ? (
        <CodexDetailsDialog
          open={codexDetailsOpen}
          onClose={() => setCodexDetailsOpen(false)}
          selectedDate={selectedDate}
          initialRange={codexRange}
        />
      ) : null}

      {showCopilot ? (
        <CopilotDetailsDialog
          open={copilotDetailsOpen}
          onClose={() => setCopilotDetailsOpen(false)}
          selectedDate={selectedDate}
          initialRange={copilotRange}
        />
      ) : null}

      {showAntigravity ? (
        <AntigravityDetailsDialog
          open={antigravityDetailsOpen}
          onClose={() => setAntigravityDetailsOpen(false)}
          selectedDate={selectedDate}
          initialRange={antigravityRange}
        />
      ) : null}

      {showGemini ? (
        <GeminiDetailsDialog
          open={geminiDetailsOpen}
          onClose={() => setGeminiDetailsOpen(false)}
          selectedDate={selectedDate}
          initialRange={geminiRange}
        />
      ) : null}

      {showOpenCode ? (
        <OpenCodeDetailsDialog
          open={opencodeDetailsOpen}
          onClose={() => setOpencodeDetailsOpen(false)}
          selectedDate={selectedDate}
          initialRange={opencodeRange}
        />
      ) : null}

      {showMistral ? (
        <MistralDetailsDialog
          open={mistralDetailsOpen}
          onClose={() => setMistralDetailsOpen(false)}
          selectedDate={selectedDate}
          initialRange={mistralRange}
        />
      ) : null}

      <PerformanceStrip
        selectedDate={selectedDate}
        refreshKey={data.totals.requests}
      />

      <div className="grid auto-rows-[24rem] gap-4 lg:grid-cols-5">
        <div className="min-h-0 min-w-0 lg:col-span-3">
          <ModelBreakdown
            models={activeModels}
            modelColors={modelColors}
            onModelsChanged={handleModelsChanged}
            rangeDays={data.rangeDays}
            range={modelRange}
            onRangeChange={setModelRange}
            rangeLabel={modelRangeLabel}
            tab={modelTab}
            onTabChange={setModelTab}
            usageLoading={modelRange !== "all" && scopedModels.loading}
            usageError={modelRange !== "all" ? scopedModels.error : null}
            usageRetry={scopedModels.retry}
            performance={modelPerformance.performance?.models ?? null}
            performanceLoading={modelPerformance.loading}
            performanceError={modelPerformance.error}
            performanceRetry={modelPerformance.retry}
          />
        </div>
        <div className="min-h-0 min-w-0 lg:col-span-2">
          <ModelPlotCard
            tab={modelTab}
            models={activeModels}
            performance={modelPerformance.performance?.models ?? []}
            modelColors={modelColors}
            rangeDays={data.rangeDays}
            range={modelRange}
            rangeLabel={modelRangeLabel}
            loading={
              modelTab === "speed"
                ? modelPerformance.loading
                : modelRange !== "all" && scopedModels.loading
            }
            error={
              modelTab === "speed"
                ? modelPerformance.error
                : modelRange !== "all"
                  ? scopedModels.error
                  : null
            }
            retry={
              modelTab === "speed" ? modelPerformance.retry : scopedModels.retry
            }
          />
        </div>
      </div>

      <div className="h-[24rem]">
        <RecentRequests logs={data.recent} />
      </div>
    </div>
  );
}

function HeatmapSkeleton() {
  return (
    <div className="card h-64 animate-pulse p-5">
      <div className="h-2.5 w-32 rounded bg-white/[0.06]" />
      <div className="mt-4 space-y-2">
        <div className="h-3 w-full rounded bg-white/[0.04]" />
        <div className="h-3 w-full rounded bg-white/[0.04]" />
        <div className="h-3 w-4/5 rounded bg-white/[0.04]" />
      </div>
    </div>
  );
}
