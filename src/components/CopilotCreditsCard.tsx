import { memo, Suspense, lazy, useState } from "react";

import { getCopilotBalanceHistory, refreshCopilotBilling } from "../lib/api";
import {
  classNames,
  formatCalendarDate,
  formatMoney,
  formatRelative,
  formatTimeUntil,
} from "../lib/format";
import type { CopilotCreditSnapshot } from "../lib/types";
import { Icon } from "./Icons";

// The balance chart is lazily loaded to keep the dashboard bundle light on
// first paint; the Copilot credits card reuses the shared chart component.
const BalanceChart = lazy(() =>
  import("./BalanceChart").then((module) => ({
    default: module.BalanceChart,
  })),
);

function scopeLabel(credits: CopilotCreditSnapshot): string {
  if (credits.source === "quota_estimate") return "Included plan quota";
  if (credits.scope.startsWith("org:")) {
    return `Org · ${credits.scope.slice("org:".length)}`;
  }
  return "Personal billing";
}

/**
 * Copilot credit balance card. Mirrors DeepSeekCard's layout: headline
 * remaining balance, breakdown rows, and the shared balance trend chart fed
 * by the Copilot billing history. The balance is accurate from GitHub
 * sign-in alone; an optional Fine-Grained PAT adds billing detail (discounts
 * and paid overage) when GitHub exposes it.
 */
export const CopilotCreditsCard = memo(function CopilotCreditsCard({
  credits,
  selectedDate,
  onRefreshed,
  onOpenSettings,
  error = null,
  refreshing = false,
  compact = false,
  patConfigured = false,
}: {
  /** Latest Copilot credit snapshot; null while the source is unavailable. */
  credits: CopilotCreditSnapshot | null;
  /** The selected day (`YYYY-MM-DD`); anchors the balance trend ranges. */
  selectedDate: string;
  onRefreshed: () => void;
  onOpenSettings: () => void;
  /** Non-fatal Copilot billing error surfaced by the core snapshot refresh. */
  error?: string | null;
  /** Billing refresh-in-progress flag from the core snapshot hook. */
  refreshing?: boolean;
  compact?: boolean;
  /** True when a Fine-Grained billing PAT is stored (detail-only source). */
  patConfigured?: boolean;
}) {
  const isEstimate = credits?.source === "quota_estimate";
  const [busy, setBusy] = useState(false);

  async function handleRefresh() {
    if (busy) return;
    setBusy(true);
    try {
      // Force an un-throttled billing poll first so the sample is fresh,
      // then rebuild the core snapshot so the new value is displayed.
      await refreshCopilotBilling();
    } catch {
      // Non-fatal: the core refresh below still rebuilds the snapshot from
      // the latest persisted sample.
    } finally {
      setBusy(false);
    }
    onRefreshed();
  }

  function openSettingsWithGuide() {
    // Flag the Settings page to auto-expand the optional billing panel and
    // open the PAT guide (see SettingsPage's deep-link effect).
    try {
      window.localStorage.setItem("tokenflow.openPatGuide", "1");
    } catch {
      // Storage unavailable: Settings still opens, just without the guide.
    }
    onOpenSettings();
  }

  return (
    <section
      className={classNames(
        "card flex min-w-0 flex-col",
        compact ? "shrink-0 p-4" : "h-full p-5",
      )}
    >
      <div className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 items-center gap-2.5">
          <span className="grid h-9 w-9 shrink-0 place-items-center rounded-xl bg-copilot/10 ring-1 ring-copilot/25">
            <Icon name="copilot" className="h-5 w-5" />
          </span>
          <div className="min-w-0">
            <h2 className="text-base font-semibold text-ink">
              Copilot Credits
            </h2>
            <p className="truncate text-[12px] text-muted">
              {credits
                ? [credits.planLabel, scopeLabel(credits)]
                    .filter(Boolean)
                    .join(" · ")
                : "Available credits"}
            </p>
          </div>
        </div>
        <span className="chip shrink-0">
          <span
            className={classNames(
              "h-1.5 w-1.5 rounded-full",
              credits?.isAvailable
                ? "bg-success shadow-[0_0_8px_rgba(34,197,95,0.7)]"
                : "bg-muted",
            )}
          />
          {credits ? "Live" : "Not linked"}
        </span>
      </div>

      {credits && credits.isAvailable ? (
        <>
          <div className={compact ? "mt-3" : "mt-5"}>
            <p
              className={classNames(
                "break-words font-semibold leading-none tracking-tight text-white tabular-nums",
                compact ? "text-[26px]" : "text-[30px]",
              )}
            >
              {formatMoney(
                credits.remainingBalanceUsd.toFixed(2),
                credits.currency,
              )}
            </p>
            <p className="mt-1.5 text-[12px] leading-4 text-muted">
              {credits.grossAiCredits != null
                ? `${Math.round(credits.grossAiCredits).toLocaleString()} AI credits left`
                : isEstimate
                  ? "Included allowance left"
                  : "Remaining this month"}
              {credits.resetDate
                ? ` · resets ${formatCalendarDate(credits.resetDate)} (${formatTimeUntil(credits.resetDate)})`
                : ""}
              {" · "}synced {formatRelative(credits.sampledAt)}
            </p>
          </div>

          <div
            className={classNames(
              "rounded-xl border border-white/[0.06] bg-white/[0.02] text-xs",
              compact ? "mt-3 space-y-1.5 p-2.5" : "mt-4 space-y-2 p-3",
            )}
          >
            <div className="flex items-center justify-between gap-3">
              <span className="text-muted">Month used</span>
              <span className="text-ink tabular-nums">
                {formatMoney(credits.grossUsedUsd.toFixed(2), credits.currency)}
                {credits.grossAiCredits != null
                  ? ` · ${Math.round(credits.grossAiCredits).toLocaleString()} credits`
                  : ""}
              </span>
            </div>
            <div className="flex items-center justify-between gap-3">
              <span className="text-muted">Plan covered</span>
              <span className="text-ink tabular-nums">
                {formatMoney(
                  credits.includedDiscountUsd.toFixed(2),
                  credits.currency,
                )}
              </span>
            </div>
            <div className="flex items-center justify-between gap-3">
              <span className="text-muted">Paid overage</span>
              <span className="text-ink tabular-nums">
                {credits.netOverageUsd > 0
                  ? formatMoney(
                      credits.netOverageUsd.toFixed(2),
                      credits.currency,
                    )
                  : "—"}
              </span>
            </div>
            {credits.monthlyBudgetUsd != null &&
            credits.monthlyBudgetUsd > 0 ? (
              <div className="pt-1">
                <div className="flex items-center justify-between gap-3">
                  <span className="text-muted">Budget</span>
                  <span className="text-ink tabular-nums">
                    {formatMoney(
                      Math.min(
                        credits.grossUsedUsd,
                        credits.monthlyBudgetUsd,
                      ).toFixed(2),
                      credits.currency,
                    )}{" "}
                    /{" "}
                    {formatMoney(
                      credits.monthlyBudgetUsd.toFixed(2),
                      credits.currency,
                    )}
                  </span>
                </div>
                <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-white/[0.06]">
                  <div
                    className="h-full rounded-full bg-copilot transition-[width]"
                    style={{
                      width: `${Math.min(
                        100,
                        (credits.grossUsedUsd / credits.monthlyBudgetUsd) * 100,
                      )}%`,
                    }}
                  />
                </div>
              </div>
            ) : null}
          </div>

          <div
            className={classNames(
              "flex min-h-0 flex-1 flex-col",
              compact ? "mt-3" : "mt-5",
            )}
          >
            <Suspense fallback={<CopilotChartSkeleton compact={compact} />}>
              <BalanceChart
                currency={credits.currency}
                selectedDate={selectedDate}
                refreshKey={credits.sampledAt}
                compact={compact}
                fetchHistory={getCopilotBalanceHistory}
                accentColor="#8B5CF6"
                emptyHint="TokenFlow records a credit sample every time it polls your Copilot credit balance."
              />
            </Suspense>
          </div>

          {isEstimate && patConfigured ? (
            <div className="mt-3 flex items-start gap-2 rounded-xl border border-white/[0.06] bg-white/[0.02] p-3 text-[12px] leading-relaxed text-slate-400">
              <Icon name="info" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
              <p className="min-w-0">
                Accurate credit balance from GitHub sign-in. Your billing PAT
                only adds discounts and paid-overage detail, which GitHub
                isn&apos;t exposing for this account — organization-managed
                seats are billed to the org.
              </p>
            </div>
          ) : null}
        </>
      ) : (
        <div className="mt-6 rounded-xl border-dashed border-white/10 bg-white/[0.015] p-4">
          <div className="flex items-center gap-2 text-slate-300">
            <Icon name="copilot" className="h-4 w-4 text-copilot" />
            <p className="text-sm font-medium">Track Copilot credits</p>
          </div>
          <p className="mt-2 text-xs leading-relaxed text-slate-500">
            Your Copilot credit balance is tracked automatically from your
            GitHub sign-in. A Fine-Grained PAT is optional and only adds billing
            detail — included-plan discounts and paid overage $ — when GitHub
            exposes it. It is stored in the OS keychain only.
          </p>
        </div>
      )}

      {error ? (
        <p className="mt-3 break-words text-[12px] leading-relaxed text-danger">
          {error}
        </p>
      ) : null}

      {!compact || !credits ? (
        <div className="mt-auto flex flex-wrap items-center gap-2 pt-4">
          {!compact ? (
            <button
              type="button"
              onClick={handleRefresh}
              disabled={refreshing || busy}
              className="btn-secondary flex-1"
            >
              <Icon
                name="refresh"
                className={`h-3.5 w-3.5 ${
                  refreshing || busy ? "animate-spin" : ""
                }`}
              />
              {refreshing || busy ? "Refreshing…" : "Refresh"}
            </button>
          ) : null}
          <button
            type="button"
            onClick={openSettingsWithGuide}
            className="btn-primary"
          >
            {credits ? "PAT Guide" : "Add PAT"}
          </button>
        </div>
      ) : null}
    </section>
  );
});

function CopilotChartSkeleton({ compact = false }: { compact?: boolean }) {
  return (
    <div
      className={classNames(
        "h-full animate-pulse rounded-xl border border-white/[0.06] bg-white/[0.02] p-3",
        compact ? "min-h-[72px]" : "min-h-[160px]",
      )}
    >
      <div className="h-2.5 w-24 rounded bg-white/[0.06]" />
      <div className="mt-4 h-24 w-full rounded bg-white/[0.04]" />
    </div>
  );
}
