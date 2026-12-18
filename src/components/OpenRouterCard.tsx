import { memo, Suspense, lazy, useState } from "react";

import {
  getOpenRouterBalanceHistory,
  refreshOpenRouterBalance,
} from "../lib/api";
import { classNames, formatMoney, formatRelative } from "../lib/format";
import type { OpenRouterSnapshot } from "../lib/types";
import { Icon } from "./Icons";

// The balance chart is lazily loaded to keep the dashboard bundle light on
// first paint; the OpenRouter card reuses the shared chart component.
const BalanceChart = lazy(() =>
  import("./BalanceChart").then((module) => ({
    default: module.BalanceChart,
  })),
);

/** Headline period wording for a key limit's reset window. */
function limitPeriod(reset: string | null): {
  headline: string;
  limitRow: string;
  usedRow: string;
} {
  switch (reset) {
    case "daily":
      return {
        headline: "today",
        limitRow: "Daily limit",
        usedRow: "Used today",
      };
    case "weekly":
      return {
        headline: "this week",
        limitRow: "Weekly limit",
        usedRow: "Used this week",
      };
    case "monthly":
      return {
        headline: "this month",
        limitRow: "Monthly limit",
        usedRow: "Used this month",
      };
    default:
      return {
        headline: "on this key",
        limitRow: "API key limit",
        usedRow: "Used on this key",
      };
  }
}

function byokRow(
  include: boolean | null,
): { label: string; value: string } | null {
  if (include == null) return null;
  return { label: "BYOK in limit", value: include ? "Included" : "Excluded" };
}

/**
 * OpenRouter pay-as-you-go card. Mirrors CopilotCreditsCard's layout and
 * adapts to the three states OpenRouter reports: Management-key account
 * credits, a Standard key with a spending limit, and a Standard key with
 * usage only. $0.00 balances are valid states and always rendered.
 */
export const OpenRouterCard = memo(function OpenRouterCard({
  snapshot,
  selectedDate,
  onRefreshed,
  onOpenSettings,
  error = null,
  refreshing = false,
  compact = false,
}: {
  /** Latest OpenRouter snapshot; null while no key is configured. */
  snapshot: OpenRouterSnapshot | null;
  /** The selected day (`YYYY-MM-DD`); anchors the balance trend ranges. */
  selectedDate: string;
  onRefreshed: () => void;
  onOpenSettings: () => void;
  /** Non-fatal OpenRouter error surfaced by the core snapshot refresh. */
  error?: string | null;
  /** Shared refresh-in-progress flag from the core snapshot hook. */
  refreshing?: boolean;
  compact?: boolean;
}) {
  const [busy, setBusy] = useState(false);

  async function handleRefresh() {
    if (busy) return;
    setBusy(true);
    try {
      // Force an un-throttled credits/limits poll first so the sample is
      // fresh, then rebuild the core snapshot so the new value is displayed.
      await refreshOpenRouterBalance();
    } catch {
      // Non-fatal: the core refresh below still rebuilds the snapshot from
      // the latest persisted sample.
    } finally {
      setBusy(false);
    }
    onRefreshed();
  }

  const needsKey = error?.toLowerCase().includes("api key");
  const management =
    snapshot != null &&
    snapshot.hasCreditsAccess &&
    snapshot.remainingCreditsUsd != null;
  const standardWithLimit =
    snapshot != null &&
    !snapshot.hasCreditsAccess &&
    snapshot.keyLimitUsd != null &&
    snapshot.keyLimitUsd > 0 &&
    snapshot.keyLimitRemainingUsd != null;
  const keyTypeLabel =
    snapshot?.keyType === "management" ? "Management key" : "Standard API key";
  const subtitle = snapshot
    ? [snapshot.planLabel, keyTypeLabel].filter(Boolean).join(" · ")
    : "Pay-as-you-go credits";

  // Breakdown rows are mode-agnostic: credits totals for management keys,
  // one Usage/Limit row whenever the key has a limit, and the BYOK flag.
  // Spend-period rows (today/week/month) stay out of the card entirely.
  const usageLimitRow =
    snapshot != null && snapshot.keyLimitUsd != null && snapshot.keyLimitUsd > 0
      ? {
          label: "Usage / Limit",
          value:
            (snapshot.keyLimitUsedUsd != null
              ? formatMoney(
                  snapshot.keyLimitUsedUsd.toFixed(2),
                  snapshot.currency,
                )
              : "—") +
            " / " +
            formatMoney(snapshot.keyLimitUsd.toFixed(2), snapshot.currency),
        }
      : null;
  const totalCreditsRow =
    snapshot != null && snapshot.totalCreditsUsd != null && management
      ? {
          label: "Total credits",
          value: formatMoney(
            snapshot.totalCreditsUsd.toFixed(2),
            snapshot.currency,
          ),
        }
      : null;
  const totalUsageRow =
    snapshot != null && snapshot.totalUsageUsd != null && management
      ? {
          label: "Total usage",
          value: formatMoney(
            snapshot.totalUsageUsd.toFixed(2),
            snapshot.currency,
          ),
        }
      : null;
  const byok = byokRow(snapshot?.includeByokInLimit ?? null);
  const breakdownRows = [
    totalCreditsRow,
    totalUsageRow,
    usageLimitRow,
    byok,
  ].filter((row): row is { label: string; value: string } => row != null);

  return (
    <section
      className={classNames(
        "card flex min-w-0 flex-col",
        compact ? "shrink-0 p-4" : "h-full p-5",
      )}
    >
      <div className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 items-center gap-2.5">
          <span className="grid h-9 w-9 shrink-0 place-items-center rounded-xl bg-openrouter/10 ring-1 ring-openrouter/25">
            <Icon name="openrouter" className="h-5 w-5" />
          </span>
          <div className="min-w-0">
            <h2 className="text-base font-semibold text-ink">OpenRouter</h2>
            <p className="truncate text-[12px] text-muted">{subtitle}</p>
          </div>
        </div>
        <span className="chip shrink-0">
          <span
            className={classNames(
              "h-1.5 w-1.5 rounded-full",
              snapshot?.isAvailable
                ? "bg-success shadow-[0_0_8px_rgba(34,197,95,0.7)]"
                : "bg-muted",
            )}
          />
          {snapshot
            ? snapshot.isAvailable
              ? "Live"
              : "Offline"
            : "Not linked"}
        </span>
      </div>

      {snapshot ? (
        <>
          <div className={compact ? "mt-3" : "mt-5"}>
            <p
              className={classNames(
                "break-words font-semibold leading-none tracking-tight text-white tabular-nums",
                compact ? "text-[26px]" : "text-[30px]",
              )}
            >
              {management
                ? formatMoney(
                    snapshot.remainingCreditsUsd!.toFixed(2),
                    snapshot.currency,
                  )
                : standardWithLimit
                  ? formatMoney(
                      snapshot.keyLimitRemainingUsd!.toFixed(2),
                      snapshot.currency,
                    )
                  : formatMoney(
                      (
                        snapshot.usageMonthlyUsd ??
                        snapshot.usageAllTimeUsd ??
                        0
                      ).toFixed(2),
                      snapshot.currency,
                    )}
            </p>
            <p className="mt-1.5 text-[12px] leading-4 text-muted">
              {management
                ? `Remaining credits · synced ${formatRelative(snapshot.sampledAt)}`
                : standardWithLimit
                  ? `Remaining ${limitPeriod(snapshot.keyLimitReset).headline} · synced ${formatRelative(snapshot.sampledAt)}`
                  : snapshot.usageMonthlyUsd != null
                    ? `Spent this month · synced ${formatRelative(snapshot.sampledAt)}`
                    : `All-time spend · synced ${formatRelative(snapshot.sampledAt)}`}
            </p>
          </div>

          {breakdownRows.length > 0 ? (
            <div
              className={classNames(
                "rounded-xl border border-white/[0.06] bg-white/[0.02] text-xs",
                compact ? "mt-3 space-y-1.5 p-2.5" : "mt-4 space-y-2 p-3",
              )}
            >
              {breakdownRows.map((row) => (
                <div
                  key={row.label}
                  className="flex items-center justify-between gap-3"
                >
                  <span className="text-muted">{row.label}</span>
                  <span className="text-ink tabular-nums">{row.value}</span>
                </div>
              ))}
            </div>
          ) : null}

          {!management && !standardWithLimit ? (
            <p className="mt-2 text-[11px] leading-relaxed text-muted">
              Standard key · no key limit set · switch to a Management key for
              account-wide credits.
            </p>
          ) : null}
          {standardWithLimit ? (
            <p className="mt-2 text-[11px] leading-relaxed text-muted">
              Standard key · switch to a Management key for account-wide
              credits.
            </p>
          ) : null}

          <div
            className={classNames(
              "flex min-h-0 flex-1 flex-col",
              compact ? "mt-3" : "mt-5",
            )}
          >
            <Suspense fallback={<OpenRouterChartSkeleton compact={compact} />}>
              <BalanceChart
                currency={snapshot.currency}
                selectedDate={selectedDate}
                refreshKey={snapshot.sampledAt}
                compact={compact}
                fetchHistory={getOpenRouterBalanceHistory}
                accentColor="#C8FF00"
                emptyHint="TokenFlow samples your OpenRouter credits, key limits, and spend on every balance poll."
              />
            </Suspense>
          </div>
        </>
      ) : (
        <div className="mt-6 rounded-xl border-dashed border-white/10 bg-white/[0.015] p-4">
          <div className="flex items-center gap-2 text-slate-300">
            <Icon name="openrouter" className="h-4 w-4" />
            <p className="text-sm font-medium">Track OpenRouter credits</p>
          </div>
          <p className="mt-2 text-xs leading-relaxed text-slate-500">
            Add an OpenRouter API key to track your pay-as-you-go credits, key
            limits, and spend. Management keys also expose account-wide credit
            balances. The key is only used against openrouter.ai.
          </p>
        </div>
      )}

      {error ? (
        <p className="mt-3 break-words text-[12px] leading-relaxed text-danger">
          {needsKey
            ? "OpenRouter needs an API key. Add one in Settings."
            : error}
        </p>
      ) : null}

      {!compact || !snapshot ? (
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
            onClick={onOpenSettings}
            className="btn-primary"
          >
            {snapshot ? "Settings" : "Add key"}
          </button>
        </div>
      ) : null}
    </section>
  );
});

function OpenRouterChartSkeleton({ compact = false }: { compact?: boolean }) {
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
