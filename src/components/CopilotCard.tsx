import { memo, useMemo } from "react";

import { RANGE_OPTIONS, rangeFor, type ChartRange } from "../lib/chartRange";
import {
  classNames,
  formatCompact,
  formatPercent,
  formatRelative,
  formatUsd,
} from "../lib/format";
import type { CopilotSnapshot } from "../lib/types";
import { useCopilotUsage } from "../lib/useCopilotUsage";
import { CopilotUsageChart } from "./CopilotUsageChart";
import { Icon } from "./Icons";
import { LimitMeter } from "./LimitMeter";
import { SelectDropdown } from "./SelectDropdown";

interface CopilotCardProps {
  copilot: CopilotSnapshot;
  selectedDate: string;
  range: ChartRange;
  onRangeChange: (next: ChartRange) => void;
  refreshKey: number;
  refreshing: boolean;
  onRefresh: () => void;
  onOpenDetails: () => void;
  onOpenSettings: () => void;
  compact?: boolean;
}

export const CopilotCard = memo(function CopilotCard({
  copilot,
  selectedDate,
  range,
  onRangeChange,
  refreshKey,
  refreshing,
  onRefresh,
  onOpenDetails,
  onOpenSettings,
  compact = false,
}: CopilotCardProps) {
  const bounds = useMemo(
    () => rangeFor(range, selectedDate),
    [range, selectedDate],
  );
  const since = Math.floor(bounds.since.getTime() / 1000);
  const until = Math.floor(bounds.until.getTime() / 1000);
  const bucket = range === "day" ? "hour" : "day";

  const { data: usage, loading } = useCopilotUsage(
    since,
    until,
    bucket,
    refreshKey,
  );

  const totals = usage?.totals ?? copilot.today;
  const { limits, plan, accountLogin, enterpriseHost, sync } = copilot;

  const chip = (() => {
    if (limits.status === "token_expired" || limits.status === "auth_not_found") {
      return {
        label: limits.status === "token_expired" ? "Sign-in expired" : "Not signed in",
        dot: "bg-warning",
        text: "text-warning",
      };
    }
    if (limits.status === "stale" || limits.status === "rate_limited") {
      return {
        label: "Stale",
        dot: "bg-warning",
        text: "text-warning",
      };
    }
    if (limits.source === "exact" && limits.status === "ok") {
      return {
        label: "Exact",
        dot: "bg-copilot shadow-[0_0_8px_rgba(139,92,246,0.7)]",
        text: "text-copilot",
      };
    }
    return {
      label: "Local only",
      dot: "bg-muted",
      text: "text-muted",
    };
  })();

  // Unlimited windows (e.g. free-tier chat) carry no quota signal; only
  // metered windows get a LimitMeter.
  const meteredWindows = limits.windows.filter((w) => !w.unlimited);
  const unlimitedCount = limits.windows.length - meteredWindows.length;

  return (
    <section
      className={classNames(
        "card flex shrink-0 flex-col",
        compact ? "flex-1 p-4" : "flex-1 p-5",
      )}
    >
      {/* Header */}
      <div className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 items-center gap-3">
          <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-copilot/10 text-copilot ring-1 ring-copilot/25">
            <Icon name="copilot" className="h-5 w-5" />
          </span>
          <div className="min-w-0">
            <h2 className="truncate text-base font-semibold text-ink">
              GitHub Copilot
            </h2>
            <p className="truncate text-[12px] text-muted">
              {plan ?? "Local transcripts"}
              {accountLogin ? (
                <span className="text-muted/80"> · @{accountLogin}</span>
              ) : null}
              {enterpriseHost ? (
                <span className="ml-1.5 rounded-full border border-white/[0.1] bg-white/[0.04] px-1.5 py-px text-[10px] text-muted">
                  {enterpriseHost}
                </span>
              ) : null}
            </p>
          </div>
        </div>

        <div className="flex shrink-0 flex-col items-end">
          <span
            className={classNames(
              "inline-flex items-center gap-1.5 rounded-full border border-white/[0.08] bg-white/[0.03] px-2.5 py-0.5 text-[11px] font-medium",
              chip.text,
            )}
          >
            <span
              className={classNames("h-1.5 w-1.5 rounded-full", chip.dot)}
            />
            {chip.label}
          </span>
          {(limits.status === "stale" || limits.status === "rate_limited") &&
          limits.updatedAt ? (
            <span className="mt-1 text-[10px] text-muted">
              stale · synced {formatRelative(limits.updatedAt)}
            </span>
          ) : null}
        </div>
      </div>

      {sync.indexing && sync.filesPending > 0 ? (
        <p className="mt-1.5 text-[11px] text-muted">Indexing history…</p>
      ) : null}

      {/* Token usage */}
      <div className={compact ? "mt-3" : "mt-4"}>
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11px] font-medium uppercase tracking-wider text-muted">
            Token usage · {bounds.label}
          </span>
          <SelectDropdown
            value={range}
            groups={[{ label: "", options: RANGE_OPTIONS }]}
            onChange={(value) => onRangeChange(value as ChartRange)}
            ariaLabel="Copilot token usage range"
          />
        </div>

        <div className="mt-1 flex flex-wrap items-baseline gap-x-2.5 gap-y-0.5">
          <span
            className={classNames(
              "font-semibold tracking-tight text-ink tabular-nums",
              compact
                ? "text-[26px] leading-tight"
                : "text-[30px] leading-tight",
            )}
          >
            {formatCompact(totals.totalTokens)} tokens
          </span>
          <span className="text-[12px] text-muted tabular-nums">
            ≈ {formatUsd(totals.apiValueUsd)} API value
            {totals.unpricedTokens > 0
              ? ` + ${formatCompact(totals.unpricedTokens)} unpriced`
              : ""}
          </span>
        </div>

        <div className="mt-1 space-y-0.5 text-[12px] text-muted tabular-nums">
          <p>
            In {formatCompact(totals.newInputTokens)} · Cached{" "}
            {formatCompact(totals.cacheReadTokens)} · Out{" "}
            {formatCompact(totals.outputTokens)}
            {totals.reasoningTokens > 0
              ? ` (${formatCompact(totals.reasoningTokens)} reasoning)`
              : ""}{" "}
            · Cache {formatPercent(totals.cacheHitRate)}
          </p>
        </div>

        <div className={compact ? "mt-2" : "mt-3"}>
          <CopilotUsageChart
            buckets={usage?.buckets ?? []}
            axis={bounds.axis}
            compact={compact}
            loading={loading}
          />
        </div>
      </div>

      {/* NOW divider */}
      <div
        className={classNames(
          "flex items-center gap-2",
          compact ? "mt-2.5" : "mt-4",
        )}
      >
        <span className="h-px w-3 bg-white/40" />
        <span className="text-[10px] font-semibold uppercase tracking-widest text-copilot/80">
          Now
        </span>
        <span className="h-px flex-1 bg-white/[0.06]" />
      </div>

      {/* Limits / Degraded states */}
      <div className={classNames("space-y-2.5", compact ? "mt-2" : "mt-2.5")}>
        {limits.status === "token_expired" ? (
          <div className="rounded-lg border border-warning/30 bg-warning/10 px-3 py-2 text-[12px] text-warning">
            GitHub sign-in expired.{" "}
            <button
              type="button"
              onClick={onOpenSettings}
              className="font-semibold underline-offset-2 hover:underline"
            >
              Sign in again
            </button>{" "}
            in Settings.
          </div>
        ) : meteredWindows.length === 0 ? (
          <div className="rounded-lg border border-white/[0.07] bg-white/[0.02] px-3 py-2.5">
            <p className="text-[12px] leading-relaxed text-muted">
              {limits.source === "not_configured" ||
              limits.status === "not_configured" ||
              limits.status === "auth_not_found"
                ? "Quota limits need a GitHub sign-in. Local token usage is still tracked."
                : "No metered quota windows reported for this plan."}
            </p>
            <button
              type="button"
              onClick={onOpenSettings}
              className="mt-1.5 inline-flex items-center gap-1.5 text-[12px] font-medium text-copilot hover:underline"
            >
              <Icon name="github" className="h-3.5 w-3.5" />
              Sign in with GitHub in Settings
            </button>
          </div>
        ) : (
          <>
            {meteredWindows.map((w) => (
              <LimitMeter
                key={w.id}
                label={w.label}
                window={w.window}
                compact={compact}
                brand="copilot"
              />
            ))}
            {unlimitedCount > 0 ? (
              <p className="text-[11px] text-muted">
                {unlimitedCount} unlimited{" "}
                {unlimitedCount === 1 ? "window" : "windows"} not metered
              </p>
            ) : null}
            {limits.status === "rate_limited" ? (
              <p className="text-[11px] text-warning">
                GitHub rate-limited the last check; retrying automatically.
              </p>
            ) : null}
            {limits.error ? (
              <p className="break-words text-[11px] text-warning">
                {limits.error}
              </p>
            ) : null}
          </>
        )}
      </div>

      {/* Footer */}
      <div
        className={classNames(
          "flex items-center justify-between gap-2 border-t border-white/[0.05] pt-2.5",
          compact ? "mt-2.5" : "mt-auto pt-3",
        )}
      >
        {!compact ? (
          <button
            type="button"
            onClick={onRefresh}
            disabled={refreshing}
            className="inline-flex items-center gap-1.5 rounded-lg border border-white/[0.08] bg-white/[0.03] px-2.5 py-1 text-[12px] font-medium text-ink transition hover:bg-white/[0.06] disabled:opacity-50"
          >
            <Icon
              name="refresh"
              className={classNames(
                "h-3.5 w-3.5",
                refreshing && "animate-spin",
              )}
            />
            Refresh
          </button>
        ) : (
          <span />
        )}
        <button
          type="button"
          onClick={onOpenDetails}
          className="inline-flex items-center gap-1 text-[12px] font-medium text-muted transition hover:text-ink"
        >
          View details
          <Icon name="chevron-right" className="h-3.5 w-3.5" />
        </button>
      </div>
    </section>
  );
});
