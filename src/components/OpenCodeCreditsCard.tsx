import { memo, Suspense, lazy, useState } from "react";

import { getOpenCodeBalanceHistory, refreshOpenCodeBilling } from "../lib/api";
import { classNames, formatMoney, formatRelative } from "../lib/format";
import type { OpenCodeCreditSnapshot } from "../lib/types";
import { Icon } from "./Icons";

// The balance chart is lazily loaded to keep the dashboard bundle light on
// first paint; the OpenCode credits card reuses the shared chart component.
const BalanceChart = lazy(() =>
  import("./BalanceChart").then((module) => ({
    default: module.BalanceChart,
  })),
);

/**
 * OpenCode Zen credit balance card. Mirrors CopilotCreditsCard's layout:
 * headline prepaid balance, breakdown rows, and the shared balance trend
 * chart fed by the Zen billing history. Only prepaid pay-as-you-go samples
 * are persisted; $0.00 and negative balances are valid states.
 */
export const OpenCodeCreditsCard = memo(function OpenCodeCreditsCard({
  credits,
  selectedDate,
  onRefreshed,
  onOpenSettings,
  error = null,
  refreshing = false,
  compact = false,
}: {
  /** Latest OpenCode Zen credit snapshot; null while the source is unavailable. */
  credits: OpenCodeCreditSnapshot | null;
  /** The selected day (`YYYY-MM-DD`); anchors the balance trend ranges. */
  selectedDate: string;
  onRefreshed: () => void;
  onOpenSettings: () => void;
  /** Non-fatal OpenCode billing error surfaced by the core snapshot refresh. */
  error?: string | null;
  /** Billing refresh-in-progress flag from the core snapshot hook. */
  refreshing?: boolean;
  compact?: boolean;
}) {
  const [busy, setBusy] = useState(false);

  async function handleRefresh() {
    if (busy) return;
    setBusy(true);
    try {
      // Force an un-throttled billing poll first so the sample is fresh,
      // then rebuild the core snapshot so the new value is displayed.
      await refreshOpenCodeBilling();
    } catch {
      // Non-fatal: the core refresh below still rebuilds the snapshot from
      // the latest persisted sample.
    } finally {
      setBusy(false);
    }
    onRefreshed();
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
          <span className="grid h-9 w-9 shrink-0 place-items-center rounded-xl bg-white/[0.08] ring-1 ring-white/15">
            <Icon name="opencode" className="h-5 w-5" />
          </span>
          <div className="min-w-0">
            <h2 className="text-base font-semibold text-ink">
              OpenCode Credits
            </h2>
            <p className="truncate text-[12px] text-muted">
              {credits ? credits.billingMode : "Available credits"}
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
              {formatMoney(credits.balanceUsd.toFixed(2), credits.currency)}
            </p>
            <p className="mt-1.5 text-[12px] leading-4 text-muted">
              Prepaid balance · synced {formatRelative(credits.sampledAt)}
            </p>
          </div>

          <div
            className={classNames(
              "rounded-xl border border-white/[0.06] bg-white/[0.02] text-xs",
              compact ? "mt-3 space-y-1.5 p-2.5" : "mt-4 space-y-2 p-3",
            )}
          >
            <div className="flex items-center justify-between gap-3">
              <span className="text-muted">Billing mode</span>
              <span className="text-ink tabular-nums">
                {credits.billingMode} · {credits.mode}
              </span>
            </div>
            {credits.creditLimitUsd != null ? (
              <div className="flex items-center justify-between gap-3">
                <span className="text-muted">Credit limit</span>
                <span className="text-ink tabular-nums">
                  {formatMoney(
                    credits.creditLimitUsd.toFixed(2),
                    credits.currency,
                  )}
                </span>
              </div>
            ) : null}
            {credits.availableUsd != null ? (
              <div className="flex items-center justify-between gap-3">
                <span className="text-muted">Available</span>
                <span className="text-ink tabular-nums">
                  {formatMoney(
                    credits.availableUsd.toFixed(2),
                    credits.currency,
                  )}
                </span>
              </div>
            ) : null}
          </div>

          <div
            className={classNames(
              "flex min-h-0 flex-1 flex-col",
              compact ? "mt-3" : "mt-5",
            )}
          >
            <Suspense fallback={<OpenCodeChartSkeleton compact={compact} />}>
              <BalanceChart
                currency={credits.currency}
                selectedDate={selectedDate}
                refreshKey={credits.sampledAt}
                compact={compact}
                fetchHistory={getOpenCodeBalanceHistory}
                accentColor="#E5E7EB"
                emptyHint="TokenFlow samples your OpenCode Zen pay-as-you-go credit balance on every billing poll."
              />
            </Suspense>
          </div>
        </>
      ) : (
        <div className="mt-6 rounded-xl border-dashed border-white/10 bg-white/[0.015] p-4">
          <div className="flex items-center gap-2 text-slate-300">
            <Icon name="opencode" className="h-4 w-4 text-opencode" />
            <p className="text-sm font-medium">Track OpenCode credits</p>
          </div>
          <p className="mt-2 text-xs leading-relaxed text-slate-500">
            Your OpenCode Zen pay-as-you-go credit balance is sampled from the
            Console billing API using your OpenCode login. An optional Go API
            key or Console session cookie can be stored in the OS keychain for
            billing access.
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
            onClick={onOpenSettings}
            className="btn-primary"
          >
            {credits ? "Settings" : "Add credential"}
          </button>
        </div>
      ) : null}
    </section>
  );
});

function OpenCodeChartSkeleton({ compact = false }: { compact?: boolean }) {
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
