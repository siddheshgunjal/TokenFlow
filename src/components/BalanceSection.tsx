import { useEffect, useState } from "react";

import { classNames, formatMoney } from "../lib/format";
import type {
  BalanceSnapshot,
  CopilotCreditSnapshot,
  MistralBalanceSnapshot,
  OpenCodeCreditSnapshot,
  OpenRouterSnapshot,
} from "../lib/types";
import { CopilotCreditsCard } from "./CopilotCreditsCard";
import { DeepSeekCard } from "./DeepSeekCard";
import { Icon } from "./Icons";
import {
  MistralBalanceCard,
  selectMistralHeadline,
} from "./MistralBalanceCard";
import { OpenCodeCreditsCard } from "./OpenCodeCreditsCard";
import { OpenRouterCard } from "./OpenRouterCard";
import { SectionHeader } from "./SectionHeader";

type BalanceTabKey =
  "deepseek" | "openrouter" | "copilot" | "opencode" | "mistral";

const TAB_STORAGE_KEY = "tokenflow.activeBalanceTab";

/** Stable display order for the pill bar. */
const TAB_ORDER: BalanceTabKey[] = [
  "deepseek",
  "openrouter",
  "copilot",
  "opencode",
  "mistral",
];

/** Display names for the pill bar (aria-label/title when icon-only). */
const TAB_LABELS: Record<BalanceTabKey, string> = {
  deepseek: "DeepSeek",
  openrouter: "OpenRouter",
  copilot: "Copilot",
  opencode: "OpenCode",
  mistral: "Mistral",
};

function readStoredTab(): BalanceTabKey {
  try {
    const stored = window.localStorage.getItem(TAB_STORAGE_KEY);
    return stored === "openrouter" ||
      stored === "copilot" ||
      stored === "opencode" ||
      stored === "mistral"
      ? stored
      : "deepseek";
  } catch {
    return "deepseek";
  }
}

// Static grid classes so Tailwind can statically extract them; the count of
// active sources decides which one applies.
const GRID_CLASSES: Record<number, string> = {
  1: "grid-cols-1",
  2: "grid-cols-2",
  3: "grid-cols-3",
  4: "grid-cols-4",
  5: "grid-cols-5",
};

/**
 * Balance area of the dashboard. Shows a pill tab bar (DeepSeek | OpenRouter
 * | Copilot | OpenCode) when multiple sources are active, otherwise renders
 * the single active card directly so single-source users see zero visual
 * change.
 */
export function BalanceSection({
  deepseekConfigured,
  deepseekBalance,
  deepseekError,
  openrouterConfigured,
  openrouter,
  openrouterError = null,
  copilotCredits,
  copilotBillingConfigured,
  copilotPatConfigured = false,
  copilotError = null,
  opencodeCredits,
  opencodeBillingConfigured,
  opencodeError = null,
  mistralBalance,
  mistralBillingConfigured,
  mistralError = null,
  selectedDate,
  onRefreshed,
  onOpenSettings,
  refreshing = false,
  copilotRefreshing = false,
  compact = false,
}: {
  /** True when a DeepSeek API key is stored; drives tab visibility. */
  deepseekConfigured: boolean;
  deepseekBalance: BalanceSnapshot | null;
  /** Non-fatal DeepSeek error surfaced by the core snapshot refresh. */
  deepseekError: string | null;
  /** True when an OpenRouter API key is configured; drives tab visibility. */
  openrouterConfigured: boolean;
  /** Latest OpenRouter snapshot; null while the source is unavailable. */
  openrouter: OpenRouterSnapshot | null;
  /** Non-fatal OpenRouter error surfaced by the core snapshot refresh. */
  openrouterError?: string | null;
  copilotCredits: CopilotCreditSnapshot | null;
  /** True when a Copilot credit source (PAT or quota estimate) is active. */
  copilotBillingConfigured: boolean;
  /** True when a Fine-Grained billing PAT is stored (detail-only source). */
  copilotPatConfigured?: boolean;
  /** Non-fatal Copilot billing error surfaced by the core snapshot refresh. */
  copilotError?: string | null;
  opencodeCredits: OpenCodeCreditSnapshot | null;
  /** True when an OpenCode Zen credit source is active. */
  opencodeBillingConfigured: boolean;
  /** Non-fatal OpenCode Zen billing error surfaced by the core refresh. */
  opencodeError?: string | null;
  /** Latest Mistral billing snapshot; null while the source is unavailable. */
  mistralBalance: MistralBalanceSnapshot | null;
  /** True when a Mistral credential is configured; drives tab visibility. */
  mistralBillingConfigured: boolean;
  /** Non-fatal Mistral billing error surfaced by the core refresh. */
  mistralError?: string | null;
  /** The selected day (`YYYY-MM-DD`); anchors the balance trend ranges. */
  selectedDate: string;
  onRefreshed: () => void;
  onOpenSettings: () => void;
  refreshing?: boolean;
  copilotRefreshing?: boolean;
  compact?: boolean;
}) {
  const copilotActive = copilotBillingConfigured || copilotCredits !== null;
  const opencodeActive = opencodeBillingConfigured || opencodeCredits !== null;
  const openrouterActive = openrouterConfigured || openrouter !== null;
  const mistralActive = mistralBillingConfigured || mistralBalance !== null;

  const activeKeys = TAB_ORDER.filter((key) =>
    key === "deepseek"
      ? deepseekConfigured
      : key === "openrouter"
        ? openrouterActive
        : key === "copilot"
          ? copilotActive
          : key === "opencode"
            ? opencodeActive
            : mistralActive,
  );
  const activeKey = activeKeys.join(",");
  const multi = activeKeys.length > 1;

  const [tab, setTab] = useState<BalanceTabKey>(readStoredTab);

  // Persist the chosen tab and keep it valid when a source becomes inactive.
  useEffect(() => {
    try {
      window.localStorage.setItem(TAB_STORAGE_KEY, tab);
    } catch {
      // Private browsing / storage disabled: tab state is session-only.
    }
  }, [tab]);

  useEffect(() => {
    const keys = activeKey.split(",") as BalanceTabKey[];
    if (keys.length > 0 && !keys.includes(tab)) {
      setTab(keys[0]);
    }
  }, [activeKey, tab]);

  if (!multi) {
    // Single-source users get the card directly; when nothing is configured
    // the section renders nothing so the dashboard layout is unchanged.
    const only = activeKeys[0];
    if (only === "deepseek") {
      return (
        <DeepSeekCard
          balance={deepseekBalance}
          selectedDate={selectedDate}
          onRefreshed={onRefreshed}
          onOpenSettings={onOpenSettings}
          error={deepseekError}
          refreshing={refreshing}
          compact={compact}
        />
      );
    }
    if (only === "openrouter") {
      return (
        <OpenRouterCard
          snapshot={openrouter}
          selectedDate={selectedDate}
          onRefreshed={onRefreshed}
          onOpenSettings={onOpenSettings}
          error={openrouterError}
          refreshing={refreshing}
          compact={compact}
        />
      );
    }
    if (only === "copilot") {
      return (
        <CopilotCreditsCard
          credits={copilotCredits}
          selectedDate={selectedDate}
          onRefreshed={onRefreshed}
          onOpenSettings={onOpenSettings}
          error={copilotError}
          refreshing={copilotRefreshing}
          compact={compact}
          patConfigured={copilotPatConfigured}
        />
      );
    }
    if (only === "opencode") {
      return (
        <OpenCodeCreditsCard
          credits={opencodeCredits}
          selectedDate={selectedDate}
          onRefreshed={onRefreshed}
          onOpenSettings={onOpenSettings}
          error={opencodeError}
          compact={compact}
        />
      );
    }
    if (only === "mistral") {
      return (
        <MistralBalanceCard
          snapshot={mistralBalance}
          selectedDate={selectedDate}
          onRefreshed={onRefreshed}
          onOpenSettings={onOpenSettings}
          error={mistralError}
          refreshing={refreshing}
          compact={compact}
        />
      );
    }
    return null;
  }

  const activeIndex = Math.max(0, activeKeys.indexOf(tab));
  // With 4+ active sources the icon+label pills no longer fit the narrow
  // dashboard column: every tab renders the icon alone, mirroring the
  // coding-agent (usage limits) tab strip. Names stay available via
  // aria-label/title.
  const iconOnly = activeKeys.length > 3;

  // Live summary for the header: the source count plus the summed headline
  // balance/credit of every source that has a usable sample. DeepSeek,
  // OpenRouter, Copilot, and OpenCode report USD today; the Mistral sample
  // only joins the sum when it is also USD so the total never mixes
  // currencies.
  const mistralHeadlineAmount = mistralActive
    ? (selectMistralHeadline(mistralBalance)?.amount ?? null)
    : null;
  const sourceTotals = [
    deepseekConfigured && deepseekBalance?.isAvailable
      ? Number.parseFloat(deepseekBalance.totalBalance)
      : null,
    openrouterActive && openrouter != null
      ? openrouter.hasCreditsAccess && openrouter.remainingCreditsUsd != null
        ? openrouter.remainingCreditsUsd
        : openrouter.keyLimitRemainingUsd
      : null,
    copilotActive && copilotCredits?.isAvailable
      ? copilotCredits.remainingBalanceUsd
      : null,
    opencodeActive && opencodeCredits?.isAvailable
      ? opencodeCredits.balanceUsd
      : null,
    mistralActive &&
    mistralBalance?.isAvailable &&
    mistralBalance.currency === "USD"
      ? mistralHeadlineAmount
      : null,
  ].filter((value): value is number => value != null && Number.isFinite(value));
  const balanceTotal =
    sourceTotals.length > 0
      ? sourceTotals.reduce((sum, value) => sum + value, 0)
      : null;

  return (
    <div className="flex min-h-0 min-w-0 flex-col gap-2">
      <SectionHeader
        title="AI Credits"
        context={
          <>
            {activeKeys.length} source{activeKeys.length === 1 ? "" : "s"}
            {balanceTotal != null
              ? ` · ${formatMoney(balanceTotal.toFixed(2), "USD")} total`
              : null}
          </>
        }
      />
      <div
        role="tablist"
        aria-label="Balance sources"
        className={classNames(
          "relative grid shrink-0 rounded-xl border border-white/[0.08] bg-white/[0.025] p-1",
          GRID_CLASSES[activeKeys.length] ?? "grid-cols-3",
        )}
      >
        <span
          aria-hidden="true"
          className={classNames(
            "pointer-events-none absolute inset-y-1 left-1 rounded-lg transition-all duration-200 ease-out",
            tab === "deepseek"
              ? "bg-[#4D6BFE]/15 ring-1 ring-[#4D6BFE]/30"
              : tab === "openrouter"
                ? "bg-openrouter/15 ring-1 ring-openrouter/30"
                : tab === "copilot"
                  ? "bg-copilot/15 ring-1 ring-copilot/30"
                  : tab === "mistral"
                    ? "bg-mistral/15 ring-1 ring-mistral/30"
                    : "bg-white/[0.1] ring-1 ring-white/25",
          )}
          style={{
            width: `calc((100% - 8px) / ${activeKeys.length})`,
            transform: `translateX(${activeIndex * 100}%)`,
          }}
        />
        {activeKeys.map((key) => (
          <button
            key={key}
            type="button"
            role="tab"
            aria-selected={tab === key}
            aria-label={TAB_LABELS[key]}
            title={TAB_LABELS[key]}
            onClick={() => setTab(key)}
            className={classNames(
              "relative z-10 flex items-center justify-center gap-2 rounded-lg py-1.5 text-[12px] font-medium transition-colors duration-200",
              activeKeys.length >= 4 ? "px-2" : "px-3",
              tab === key ? "text-ink" : "text-muted hover:text-ink",
            )}
          >
            {key === "deepseek" ? (
              <Icon name="deepseek" className="h-5 w-5 shrink-0" />
            ) : key === "openrouter" ? (
              <Icon name="openrouter" className="h-5 w-5 shrink-0" />
            ) : key === "copilot" ? (
              <Icon name="copilot" className="h-5 w-5 shrink-0 text-copilot" />
            ) : key === "mistral" ? (
              <Icon name="mistral" className="h-5 w-5 shrink-0 text-mistral" />
            ) : (
              <Icon
                name="opencode"
                className="h-5 w-5 shrink-0 text-opencode"
              />
            )}
            {!iconOnly ? (
              <span className="truncate">{TAB_LABELS[key]}</span>
            ) : null}
          </button>
        ))}
      </div>

      {/* A column flex stretches the active card to the full column width so
          all tabs keep identical card widths regardless of content. */}
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        {tab === "deepseek" ? (
          <DeepSeekCard
            balance={deepseekBalance}
            selectedDate={selectedDate}
            onRefreshed={onRefreshed}
            onOpenSettings={onOpenSettings}
            error={deepseekError}
            refreshing={refreshing}
            compact={compact}
          />
        ) : tab === "openrouter" ? (
          <OpenRouterCard
            snapshot={openrouter}
            selectedDate={selectedDate}
            onRefreshed={onRefreshed}
            onOpenSettings={onOpenSettings}
            error={openrouterError}
            refreshing={refreshing}
            compact={compact}
          />
        ) : tab === "copilot" ? (
          <CopilotCreditsCard
            credits={copilotCredits}
            selectedDate={selectedDate}
            onRefreshed={onRefreshed}
            onOpenSettings={onOpenSettings}
            error={copilotError}
            refreshing={copilotRefreshing}
            compact={compact}
            patConfigured={copilotPatConfigured}
          />
        ) : tab === "opencode" ? (
          <OpenCodeCreditsCard
            credits={opencodeCredits}
            selectedDate={selectedDate}
            onRefreshed={onRefreshed}
            onOpenSettings={onOpenSettings}
            error={opencodeError}
            compact={compact}
          />
        ) : (
          <MistralBalanceCard
            snapshot={mistralBalance}
            selectedDate={selectedDate}
            onRefreshed={onRefreshed}
            onOpenSettings={onOpenSettings}
            error={mistralError}
            refreshing={refreshing}
            compact={compact}
          />
        )}
      </div>
    </div>
  );
}
