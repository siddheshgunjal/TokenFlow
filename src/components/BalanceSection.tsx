import { useEffect, useState } from "react";

import { classNames } from "../lib/format";
import type { BalanceSnapshot, CopilotCreditSnapshot } from "../lib/types";
import { CopilotCreditsCard } from "./CopilotCreditsCard";
import { DeepSeekCard } from "./DeepSeekCard";
import { Icon } from "./Icons";

type BalanceTabKey = "deepseek" | "copilot";

const TAB_STORAGE_KEY = "tokenflow.activeBalanceTab";

function readStoredTab(): BalanceTabKey {
  try {
    const stored = window.localStorage.getItem(TAB_STORAGE_KEY);
    return stored === "copilot" ? "copilot" : "deepseek";
  } catch {
    return "deepseek";
  }
}

/**
 * Balance area of the dashboard. Shows a pill tab bar (`DeepSeek` |
 * `Copilot`) when both sources are active, otherwise renders the single
 * active card directly so DeepSeek-only users see zero visual change.
 */
export function BalanceSection({
  deepseekConfigured,
  deepseekBalance,
  deepseekError,
  copilotCredits,
  copilotBillingConfigured,
  copilotPatConfigured = false,
  copilotError = null,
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
  /** The selected day (`YYYY-MM-DD`); anchors the balance trend ranges. */
  selectedDate: string;
  onRefreshed: () => void;
  onOpenSettings: () => void;
  refreshing?: boolean;
  copilotRefreshing?: boolean;
  compact?: boolean;
}) {
  const copilotActive = copilotBillingConfigured || copilotCredits !== null;
  const bothActive = deepseekConfigured && copilotActive;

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
    if (!copilotActive && tab === "copilot") setTab("deepseek");
    if (!deepseekConfigured && tab === "deepseek" && copilotActive) {
      setTab("copilot");
    }
  }, [deepseekConfigured, copilotActive, tab]);

  if (!bothActive) {
    // Single-source users get the card directly; when nothing is configured
    // the section renders nothing so the dashboard layout is unchanged.
    if (deepseekConfigured) {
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
    if (copilotActive) {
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
    return null;
  }

  return (
    <div className="flex min-h-0 min-w-0 flex-col gap-2">
      <div
        role="tablist"
        aria-label="Balance sources"
        className="relative grid shrink-0 grid-cols-2 rounded-xl border border-white/[0.08] bg-white/[0.025] p-1"
      >
        <span
          aria-hidden="true"
          className={classNames(
            "pointer-events-none absolute inset-y-1 left-1 w-[calc(50%-4px)] rounded-lg transition-all duration-200 ease-out",
            tab === "deepseek"
              ? "translate-x-0 bg-[#4D6BFE]/15 ring-1 ring-[#4D6BFE]/30"
              : "translate-x-full bg-copilot/15 ring-1 ring-copilot/30",
          )}
        />
        <button
          type="button"
          role="tab"
          aria-selected={tab === "deepseek"}
          onClick={() => setTab("deepseek")}
          className={classNames(
            "relative z-10 flex items-center justify-center gap-2 rounded-lg px-3 py-1.5 text-[12px] font-medium transition-colors duration-200",
            tab === "deepseek" ? "text-ink" : "text-muted hover:text-ink",
          )}
        >
          <Icon name="deepseek" className="h-3.5 w-3.5 shrink-0" />
          <span className="truncate">DeepSeek</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "copilot"}
          onClick={() => setTab("copilot")}
          className={classNames(
            "relative z-10 flex items-center justify-center gap-2 rounded-lg px-3 py-1.5 text-[12px] font-medium transition-colors duration-200",
            tab === "copilot" ? "text-ink" : "text-muted hover:text-ink",
          )}
        >
          <Icon name="copilot" className="h-3.5 w-3.5 shrink-0 text-copilot" />
          <span className="truncate">Copilot</span>
        </button>
      </div>

      {/* A column flex stretches the active card to the full column width so
          both tabs keep identical card widths regardless of content. */}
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
        ) : (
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
        )}
      </div>
    </div>
  );
}
