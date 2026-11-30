import { memo, useMemo } from "react";

import { RANGE_OPTIONS, rangeFor, type ChartRange } from "../lib/chartRange";
import {
  classNames,
  formatCompact,
  formatPercent,
  formatRelative,
  formatUsd,
} from "../lib/format";
import type { CodexNamedWindow, CodexSnapshot } from "../lib/types";
import { useCodexUsage } from "../lib/useCodexUsage";
import { CodexUsageChart } from "./CodexUsageChart";
import { Icon } from "./Icons";
import { LimitMeter } from "./LimitMeter";
import { SelectDropdown } from "./SelectDropdown";

interface CodexCardProps {
  codex: CodexSnapshot;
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

function formatExpiryDate(unixSecs: number): string {
  return new Date(unixSecs * 1000).toLocaleDateString("en-US", {
    month: "short",
    day: "numeric",
  });
}

export const CodexCard = memo(function CodexCard({
  codex,
  selectedDate,
  range,
  onRangeChange,
  refreshKey,
  refreshing,
  onRefresh,
  onOpenDetails,
  onOpenSettings,
  compact = false,
}: CodexCardProps) {
  const bounds = useMemo(
    () => rangeFor(range, selectedDate),
    [range, selectedDate],
  );
  const since = Math.floor(bounds.since.getTime() / 1000);
  const until = Math.floor(bounds.until.getTime() / 1000);
  const bucket = range === "day" ? "hour" : "day";

  const { data: usage, loading } = useCodexUsage(
    since,
    until,
    bucket,
    refreshKey,
  );

  const totals = usage?.totals ?? codex.today;
  const { limits, plan, sync } = codex;

  const chip = (() => {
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
        dot: "bg-white",
        text: "text-codex",
      };
    }
    if (limits.source === "estimated") {
      return {
        label: "Estimated",
        dot: "bg-warning",
        text: "text-warning",
      };
    }
    return {
      label: "Local only",
      dot: "bg-muted",
      text: "text-muted",
    };
  })();

  const estimated = limits.source === "estimated";
  const canonicalWindows = limits.windows.filter((w) => !w.isAdditional);
  const additionalWindows = limits.windows.filter((w) => w.isAdditional);

  let visibleAdditional: CodexNamedWindow[] = additionalWindows;
  let hiddenAdditionalCount = 0;
  if (compact && additionalWindows.length > 1) {
    const highest = [...additionalWindows].sort(
      (a, b) => b.window.usedPercent - a.window.usedPercent,
    )[0];
    visibleAdditional = highest ? [highest] : [];
    hiddenAdditionalCount = additionalWindows.length - visibleAdditional.length;
  }

  return (
    <section
      className={classNames(
        "card flex shrink-0 flex-col",
        compact ? "p-4" : "flex-1 min-h-0 p-5",
      )}
    >
      {/* Header */}
      <div className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 items-center gap-3">
          <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-white/[0.07] text-codex ring-1 ring-white/[0.16]">
            <Icon name="codex" className="h-5 w-5" />
          </span>
          <div className="min-w-0">
            <h2 className="truncate text-base font-semibold text-ink">
              Codex
            </h2>
            <p className="truncate text-[12px] text-muted">
              {plan ?? "Local transcripts"}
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
            ariaLabel="Codex token usage range"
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
            New {formatCompact(totals.newInputTokens)} · Out{" "}
            {formatCompact(totals.outputTokens)}
            {totals.reasoningTokens > 0
              ? ` (${formatCompact(totals.reasoningTokens)} reasoning)`
              : ""}{" "}
            · Cache {formatPercent(totals.cacheHitRate)}
          </p>
          <p>Cache read {formatCompact(totals.cacheReadTokens)}</p>
        </div>

        <div className={compact ? "mt-2" : "mt-3"}>
          <CodexUsageChart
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
        <span className="text-[10px] font-semibold uppercase tracking-widest text-codex/80">
          Now
        </span>
        <span className="h-px flex-1 bg-white/[0.06]" />
      </div>

      {/* Limits / Degraded states */}
      <div className={classNames("space-y-2.5", compact ? "mt-2" : "mt-2.5")}>
        {limits.status === "token_expired" ? (
          <div className="rounded-lg border border-warning/30 bg-warning/10 px-3 py-2 text-[12px] text-warning">
            Open Codex once to refresh sign-in.
          </div>
        ) : limits.status === "api_key_session" ? (
          <p className="text-[12px] text-muted">
            Exact limits are only available for Codex subscription sign-ins.
          </p>
        ) : limits.source === "local_only" && limits.windows.length === 0 ? (
          <p className="text-[12px] text-muted">
            Exact limits unavailable.{" "}
            <button
              type="button"
              onClick={onOpenSettings}
              className="font-medium text-codex hover:underline"
            >
              Set a budget
            </button>{" "}
            in Settings to estimate.
          </p>
        ) : (
          <>
            {canonicalWindows.map((w) => (
              <LimitMeter
                key={w.id}
                label={w.label}
                window={w.window}
                estimated={estimated}
                compact={compact}
                brand="codex"
              />
            ))}
            {visibleAdditional.map((w) => (
              <LimitMeter
                key={w.id}
                label={w.label}
                window={w.window}
                estimated={estimated}
                compact={compact}
                brand="codex"
              />
            ))}
            {hiddenAdditionalCount > 0 ? (
              <button
                type="button"
                onClick={onOpenSettings}
                className="text-[11px] text-muted hover:text-codex"
              >
                +{hiddenAdditionalCount} more in Settings
              </button>
            ) : null}
            {limits.resetCredits && limits.resetCredits.availableCount > 0 ? (
              <p className="text-[11px] text-codex-soft tabular-nums">
                ↻ {limits.resetCredits.availableCount} reset{" "}
                {limits.resetCredits.availableCount === 1
                  ? "credit"
                  : "credits"}{" "}
                available
                {limits.resetCredits.nextExpiresAt
                  ? ` · next expires ${formatExpiryDate(limits.resetCredits.nextExpiresAt)}`
                  : ""}
              </p>
            ) : null}
            {limits.status === "rate_limited" ? (
              <p className="text-[11px] text-warning">
                OpenAI rate-limited the last check; retrying automatically.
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
