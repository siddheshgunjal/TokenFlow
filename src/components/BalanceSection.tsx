import { useEffect, useState } from "react";

import { classNames } from "../lib/format";
import type {
  BalanceSnapshot,
  CopilotCreditSnapshot,
  OpenCodeCreditSnapshot,
} from "../lib/types";
import { CopilotCreditsCard } from "./CopilotCreditsCard";
import { DeepSeekCard } from "./DeepSeekCard";
import { Icon } from "./Icons";
import { OpenCodeCreditsCard } from "./OpenCodeCreditsCard";

type BalanceTabKey = "deepseek" | "copilot" | "opencode";

const TAB_STORAGE_KEY = "tokenflow.activeBalanceTab";

/** Stable display order for the pill bar. */
const TAB_ORDER: BalanceTabKey[] = ["deepseek", "copilot", "opencode"];

function readStoredTab(): BalanceTabKey {
  try {
    const stored = window.localStorage.getItem(TAB_STORAGE_KEY);
    return stored === "copilot" || stored === "opencode" ? stored : "deepseek";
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
};

/**
 * Balance area of the dashboard. Shows a pill tab bar (DeepSeek | Copilot |
 * OpenCode) when multiple sources are active, otherwise renders the single
 * active card directly so single-source users see zero visual change.
 */
export function BalanceSection({
  deepseekConfigured,
  deepseekBalance,
  deepseekError,
  copilotCredits,
  copilotBillingConfigured,
  copilotPatConfigured = false,
  copilotError = null,
  opencodeCredits,
  opencodeBillingConfigured,
  opencodeError = null,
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

  const activeKeys = TAB_ORDER.filter((key) =>
    key === "deepseek"
      ? deepseekConfigured
      : key === "copilot"
        ? copilotActive
        : opencodeActive,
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
    return null;
  }

  const activeIndex = Math.max(0, activeKeys.indexOf(tab));

  return (
    <div className="flex min-h-0 min-w-0 flex-col gap-2">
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
              : tab === "copilot"
                ? "bg-copilot/15 ring-1 ring-copilot/30"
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
            onClick={() => setTab(key)}
            className={classNames(
              "relative z-10 flex items-center justify-center gap-2 rounded-lg px-3 py-1.5 text-[12px] font-medium transition-colors duration-200",
              tab === key ? "text-ink" : "text-muted hover:text-ink",
            )}
          >
            {key === "deepseek" ? (
              <Icon name="deepseek" className="h-5 w-5 shrink-0" />
            ) : key === "copilot" ? (
              <Icon name="copilot" className="h-5 w-5 shrink-0 text-copilot" />
            ) : (
              <Icon
                name="opencode"
                className="h-5 w-5 shrink-0 text-opencode"
              />
            )}
            <span className="truncate">
              {key === "deepseek"
                ? "DeepSeek"
                : key === "copilot"
                  ? "Copilot"
                  : "OpenCode"}
            </span>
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
        ) : (
          <OpenCodeCreditsCard
            credits={opencodeCredits}
            selectedDate={selectedDate}
            onRefreshed={onRefreshed}
            onOpenSettings={onOpenSettings}
            error={opencodeError}
            compact={compact}
          />
        )}
      </div>
    </div>
  );
}
