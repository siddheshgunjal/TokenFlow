import { memo, useMemo } from "react";

import { RANGE_OPTIONS, rangeFor, type ChartRange } from "../lib/chartRange";
import {
  classNames,
  formatCompact,
  formatDurationSecs,
  formatNumber,
  formatPercent,
  formatRelative,
  formatResetTime,
  formatUsd,
  limitMeterPercent,
} from "../lib/format";
import type { LimitWindow, MistralSnapshot } from "../lib/types";
import { useMistralUsage } from "../lib/useMistralUsage";
import { Icon } from "./Icons";
import { isExpiredVibeSignIn, planLabel } from "./MistralBalanceCard";
import { MistralUsageChart } from "./MistralUsageChart";
import { SelectDropdown } from "./SelectDropdown";

interface MistralCardProps {
  mistral: MistralSnapshot;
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

/**
 * Vibe quota meter. Mirrors the shared LimitMeter's display conventions
 * (percent colour thresholds, reset line, long-window pace line) with the
 * Mistral palette — LimitMeter itself has no `mistral` brand gradient.
 */
function MistralQuotaMeter({
  label,
  window: limitWindow,
  compact = false,
}: {
  label: string;
  window: LimitWindow;
  compact?: boolean;
}) {
  const isLongWindow = limitWindow.windowSecs >= 86_400;
  const pct = limitMeterPercent(label, limitWindow.usedPercent);
  const pctRounded = Math.round(pct);

  const pctColor =
    limitWindow.state === "resetPending"
      ? "text-muted"
      : pct >= 95
        ? "text-danger"
        : pct >= 80
          ? "text-warning"
          : "text-ink";

  const resetLine =
    limitWindow.state === "resetPending"
      ? "New window · refreshing"
      : `resets ${formatResetTime(limitWindow.resetsAt, isLongWindow)} · in ${formatDurationSecs(limitWindow.remainingSecs)}`;

  let pacingLine: string | null = null;
  let pacingWarn = false;

  if (limitWindow.state !== "resetPending") {
    if (isLongWindow) {
      if (
        limitWindow.safePacePerDay !== null &&
        limitWindow.currentPacePerDay !== null
      ) {
        pacingLine = `Safe pace ≈${Math.round(limitWindow.safePacePerDay)}%/day · now ~${Math.round(limitWindow.currentPacePerDay)}%/day`;
      }
    } else if (limitWindow.state === "limitReached") {
      pacingLine = `Limit reached · resets in ${formatDurationSecs(limitWindow.remainingSecs)}`;
      pacingWarn = true;
    } else if (!compact) {
      pacingLine = "Safe until reset";
    }
  }

  return (
    <div className="space-y-1">
      <div className="flex items-baseline justify-between gap-2 text-[12px]">
        <span className="truncate font-medium text-ink/90">{label}</span>
        <span
          className={classNames(
            "shrink-0 font-semibold tabular-nums",
            pctColor,
          )}
        >
          {limitWindow.state === "resetPending" ? "—" : `${pctRounded}%`}
        </span>
      </div>
      <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/[0.06]">
        <div
          className="h-full rounded-full transition-all duration-300"
          style={{
            width: `${limitWindow.state === "resetPending" ? 0 : pct}%`,
            background: "linear-gradient(90deg, #FFAF01 0%, #FA500F 100%)",
          }}
        />
      </div>
      <div className="flex flex-wrap items-center justify-between gap-x-2 text-[11px] text-muted">
        <span className="truncate">{resetLine}</span>
      </div>
      {pacingLine ? (
        <p
          className={classNames(
            "text-[11px]",
            pacingWarn ? "text-warning" : "text-muted",
          )}
        >
          {pacingLine}
        </p>
      ) : null}
    </div>
  );
}

/** Compact credential-source wording for the usage card subtitle. */
const CREDENTIAL_TYPE_LABELS: Record<string, string> = {
  environment: "API key",
  keychain: "API key",
  vibe_env: "API key",
  vibe_keyring: "API key",
  vibe_oidc: "Sign-In",
  cookie: "Web cookie",
};

function credentialTypeLabel(source: string | null): string | null {
  if (source == null) return null;
  return CREDENTIAL_TYPE_LABELS[source] ?? null;
}

export const MistralCard = memo(function MistralCard({
  mistral,
  selectedDate,
  range,
  onRangeChange,
  refreshKey,
  refreshing,
  onRefresh,
  onOpenDetails,
  onOpenSettings,
  compact = false,
}: MistralCardProps) {
  const bounds = useMemo(
    () => rangeFor(range, selectedDate),
    [range, selectedDate],
  );

  const { totals, limits, sync } = mistral;

  // Subtitle: plan + credential type only (e.g. "Free · Sign-In"); omitted
  // entirely until the first successful billing poll reports both.
  const subtitle = [
    planLabel(limits.planName),
    credentialTypeLabel(limits.credentialSource),
  ]
    .filter((value): value is string => value != null)
    .join(" · ");

  // Hour buckets for the Day range, day buckets otherwise — same wiring as
  // the OpenCode/Claude usage cards, served by `get_mistral_usage`.
  const since = Math.floor(bounds.since.getTime() / 1000);
  const until = Math.floor(bounds.until.getTime() / 1000);
  const bucket = range === "day" ? "hour" : "day";

  const { data: usage, loading } = useMistralUsage(
    since,
    until,
    bucket,
    refreshKey,
  );

  // The provider flags which quota windows deserve a meter; the Monthly Vibe
  // window is additionally guaranteed when available so the usage card and
  // widget always surface monthly quota usage.
  const meteredWindows = useMemo(() => {
    const shown = limits.windows.filter((w) => w.showMeter);
    const monthly = limits.windows.find((w) => w.id === "vibe_month");
    return monthly && !shown.includes(monthly) ? [...shown, monthly] : shown;
  }, [limits.windows]);
  const liveQuotaSource =
    limits.source === "standard_api" ||
    limits.source === "web_cookie" ||
    limits.source === "console_trpc";

  const chip = (() => {
    if (limits.status === "unauthorized") {
      return {
        label: "Auth rejected",
        dot: "bg-warning",
        text: "text-warning",
      };
    }
    if (limits.status === "stale" || limits.status === "rate_limited") {
      return { label: "Stale", dot: "bg-warning", text: "text-warning" };
    }
    if (
      liveQuotaSource &&
      limits.status === "ok" &&
      meteredWindows.length > 0
    ) {
      return {
        label: "Exact",
        dot: "bg-mistral shadow-[0_0_8px_rgba(250,80,15,0.7)]",
        text: "text-mistral",
      };
    }
    return { label: "Local only", dot: "bg-muted", text: "text-muted" };
  })();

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
            <Icon name="mistral" className="h-5 w-5" />
          </span>
          <div className="min-w-0">
            <h2 className="truncate text-base font-semibold text-ink">
              Mistral Vibe
            </h2>
            {subtitle ? (
              <p className="truncate text-[12px] text-muted">{subtitle}</p>
            ) : null}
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
            ariaLabel="Mistral token usage range"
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
            {formatCompact(totals.outputTokens)} · Cache{" "}
            {formatPercent(totals.cacheHitRate)}
          </p>
          <p>
            {formatNumber(totals.sessions)} sessions ·{" "}
            {formatNumber(totals.turns)} turns
          </p>
        </div>

        <div className={compact ? "mt-2" : "mt-3"}>
          <MistralUsageChart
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
        <span className="text-[10px] font-semibold uppercase tracking-widest text-mistral/80">
          Now
        </span>
        <span className="h-px flex-1 bg-white/[0.06]" />
      </div>

      {/* Limits / Degraded states */}
      <div className={classNames("space-y-2.5", compact ? "mt-2" : "mt-2.5")}>
        {meteredWindows.length === 0 ? (
          isExpiredVibeSignIn(limits.error) ? (
            <p className="text-[12px] leading-relaxed text-warning">
              Sign-in token expired — open Vibe to refresh, or add an API key in{" "}
              <button
                type="button"
                onClick={onOpenSettings}
                className="font-semibold underline-offset-2 hover:underline"
              >
                Settings
              </button>
              .
            </p>
          ) : limits.status === "unauthorized" ? (
            <p className="text-[12px] leading-relaxed text-warning">
              Mistral rejected the configured credentials. Add an API key in{" "}
              <button
                type="button"
                onClick={onOpenSettings}
                className="font-semibold underline-offset-2 hover:underline"
              >
                Settings
              </button>
              .
            </p>
          ) : (
            <div className="rounded-lg border border-white/[0.07] bg-white/[0.02] px-3 py-2.5">
              <p className="text-[12px] leading-relaxed text-muted">
                Connect Mistral API key in Settings for live Vibe limits. Local
                token usage is still tracked.
              </p>
              <button
                type="button"
                onClick={onOpenSettings}
                className="mt-1.5 inline-flex items-center gap-1.5 text-[12px] font-medium text-mistral hover:underline"
              >
                <Icon name="mistral" className="h-3.5 w-3.5" />
                Set up quota tracking in Settings
              </button>
            </div>
          )
        ) : (
          <>
            {meteredWindows.map((w) => (
              <MistralQuotaMeter
                key={w.id}
                label={w.label}
                window={w.window}
                compact={compact}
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
