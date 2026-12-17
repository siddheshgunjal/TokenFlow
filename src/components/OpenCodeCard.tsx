import { memo, useMemo } from "react";

import { RANGE_OPTIONS, rangeFor, type ChartRange } from "../lib/chartRange";
import {
  classNames,
  formatCompact,
  formatPercent,
  formatRelative,
  formatUsd,
} from "../lib/format";
import type { OpenCodeSnapshot } from "../lib/types";
import { useOpenCodeUsage } from "../lib/useOpenCodeUsage";
import { Icon } from "./Icons";
import { LimitMeter } from "./LimitMeter";
import { OpenCodeUsageChart } from "./OpenCodeUsageChart";
import { SelectDropdown } from "./SelectDropdown";

interface OpenCodeCardProps {
  opencode: OpenCodeSnapshot;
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

export const OpenCodeCard = memo(function OpenCodeCard({
  opencode,
  selectedDate,
  range,
  onRangeChange,
  refreshKey,
  refreshing,
  onRefresh,
  onOpenDetails,
  onOpenSettings,
  compact = false,
}: OpenCodeCardProps) {
  const bounds = useMemo(
    () => rangeFor(range, selectedDate),
    [range, selectedDate],
  );
  const since = Math.floor(bounds.since.getTime() / 1000);
  const until = Math.floor(bounds.until.getTime() / 1000);
  const bucket = range === "day" ? "hour" : "day";

  const { data: usage, loading } = useOpenCodeUsage(
    since,
    until,
    bucket,
    refreshKey,
  );

  const totals = usage?.totals ?? opencode.today;
  const { limits, plan, accountEmail, sync } = opencode;

  const chip = (() => {
    if (limits.status === "token_expired") {
      return {
        label: "Sign-in expired",
        dot: "bg-warning",
        text: "text-warning",
      };
    }
    if (limits.status === "stale" || limits.status === "rate_limited") {
      return { label: "Stale", dot: "bg-warning", text: "text-warning" };
    }
    if (
      limits.source === "zen_api" &&
      limits.status === "ok" &&
      limits.hasGoPlan
    ) {
      return {
        label: "Exact",
        dot: "bg-opencode shadow-[0_0_8px_rgba(238,238,238,0.7)]",
        text: "text-opencode",
      };
    }
    return { label: "Estimate", dot: "bg-warning", text: "text-warning" };
  })();

  // The provider flags which quota buckets deserve a meter; the rest carry no
  // display signal and are skipped.
  const meteredWindows = limits.windows.filter((w) => w.showMeter);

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
          <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-white/[0.08] ring-1 ring-white/15">
            <Icon name="opencode" className="h-5 w-5" />
          </span>
          <div className="min-w-0">
            <h2 className="truncate text-base font-semibold text-ink">
              OpenCode
            </h2>
            <p className="truncate text-[12px] text-muted">
              {plan ?? "Local sessions"}
              {accountEmail ? (
                <span className="text-muted/80"> · {accountEmail}</span>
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
            ariaLabel="OpenCode token usage range"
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
          <OpenCodeUsageChart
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
        <span className="text-[10px] font-semibold uppercase tracking-widest text-opencode/80">
          Now
        </span>
        <span className="h-px flex-1 bg-white/[0.06]" />
      </div>

      {/* Limits / Degraded states */}
      <div className={classNames("space-y-2.5", compact ? "mt-2" : "mt-2.5")}>
        {limits.status === "token_expired" ? (
          <div className="rounded-lg border border-warning/30 bg-warning/10 px-3 py-2 text-[12px] text-warning">
            OpenCode sign-in expired.{" "}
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
          !limits.hasGoPlan && limits.status !== "not_configured" ? (
            <div className="rounded-lg border border-white/[0.07] bg-white/[0.02] px-3 py-2.5">
              <p className="text-[12px] leading-relaxed text-muted">
                No OpenCode Go plan detected. Usage limits cannot be tracked.
              </p>
            </div>
          ) : (
            <div className="rounded-lg border border-white/[0.07] bg-white/[0.02] px-3 py-2.5">
              <p className="text-[12px] leading-relaxed text-muted">
                {limits.source === "not_configured" ||
                limits.status === "not_configured"
                  ? "Quota limits need an OpenCode Go plan or a stored API key. Local token usage is still tracked."
                  : "No metered quota windows reported for this plan."}
              </p>
              <button
                type="button"
                onClick={onOpenSettings}
                className="mt-1.5 inline-flex items-center gap-1.5 text-[12px] font-medium text-opencode hover:underline"
              >
                <Icon name="opencode" className="h-3.5 w-3.5" />
                Set up quota tracking in Settings
              </button>
            </div>
          )
        ) : (
          <>
            {meteredWindows.map((w) => (
              <LimitMeter
                key={w.id}
                label={w.label}
                window={w.window}
                compact={compact}
                brand="opencode"
              />
            ))}
            {limits.status === "rate_limited" ? (
              <p className="text-[11px] text-warning">
                The quota endpoint rate-limited the last check; retrying
                automatically.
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
