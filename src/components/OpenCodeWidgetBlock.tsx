import {
  classNames,
  formatCompact,
  formatDurationSecs,
  formatMoney,
  formatPercent,
  formatResetTime,
  limitMeterIsRemaining,
  limitMeterPercent,
} from "../lib/format";
import type {
  LimitWindow,
  OpenCodeCreditSnapshot,
  OpenCodeNamedWindow,
  OpenCodeSnapshot,
} from "../lib/types";

interface OpenCodeWidgetBlockProps {
  opencode: OpenCodeSnapshot;
  /** Latest Zen credit snapshot; null while the credit source is unavailable. */
  credits: OpenCodeCreditSnapshot | null;
}

function OpenCodeWidgetMeter({
  label,
  window,
}: {
  label: string;
  window: LimitWindow;
}) {
  const isLongWindow = window.windowSecs >= 86_400;
  const remainingSemantics = limitMeterIsRemaining(label);
  const pct = limitMeterPercent(label, window.usedPercent);
  const pctColor =
    window.state === "resetPending"
      ? "text-muted"
      : remainingSemantics
        ? pct <= 5
          ? "text-danger"
          : pct <= 20
            ? "text-warning"
            : "text-ink"
        : pct >= 95
          ? "text-danger"
          : pct >= 80
            ? "text-warning"
            : "text-ink";

  const resetText =
    window.state === "resetPending"
      ? "New window · refreshing"
      : window.state === "limitReached"
        ? `Limit reached · resets in ${formatDurationSecs(window.remainingSecs)}`
        : `resets ${formatResetTime(window.resetsAt, isLongWindow)} · in ${formatDurationSecs(window.remainingSecs)}`;

  return (
    <div className="space-y-1">
      <div className="flex items-baseline justify-between gap-2 text-[12px]">
        <span className="truncate text-muted">{label}</span>
        <span
          className={classNames(
            "shrink-0 font-semibold tabular-nums",
            pctColor,
          )}
        >
          {window.state === "resetPending" ? "—" : `${Math.round(pct)}%`}
        </span>
      </div>
      <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/[0.06]">
        <div
          className="h-full rounded-full"
          style={{
            width: `${window.state === "resetPending" ? 0 : pct}%`,
            background: "linear-gradient(90deg, #A3A3A3 0%, #EEEEEE 100%)",
          }}
        />
      </div>
      <p className="truncate text-[11px] text-muted/90">{resetText}</p>
    </div>
  );
}

/**
 * Zen pay-as-you-go balance sub-block: current balance, consumed-since-last-
 * top-up progress bar (peak from balance-jump detection), and the last top-up
 * amount — mirroring the DeepSeek widget block's balance rendering.
 */
function OpenCodeZenBalance({ credits }: { credits: OpenCodeCreditSnapshot }) {
  const cur = credits.balanceUsd;
  const peak = credits.peakBalance
    ? Number.parseFloat(credits.peakBalance)
    : Number.NaN;
  const valid = Number.isFinite(peak) && peak > 0 && Number.isFinite(cur);
  const pctLeft = valid ? Math.min(100, Math.max(0, (cur / peak) * 100)) : 100;
  const pctUsed = valid
    ? Math.min(100, Math.max(0, ((peak - cur) / peak) * 100))
    : 0;

  return (
    <div className="space-y-1">
      <div className="flex items-baseline justify-between gap-2">
        <span className="text-[12px] text-muted">Zen balance</span>
        <span className="shrink-0 text-[16px] font-semibold leading-none tracking-tight text-ink tabular-nums">
          {formatMoney(cur.toFixed(2), credits.currency)}
        </span>
      </div>
      {valid ? (
        <>
          <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/[0.06]">
            <div
              className="h-full rounded-full"
              style={{
                width: `${pctUsed}%`,
                background: "linear-gradient(90deg, #A3A3A3 0%, #EEEEEE 100%)",
              }}
            />
          </div>
          <p className="text-[11px] text-muted/90 tabular-nums">
            {Math.round(pctUsed)}% used · {Math.round(pctLeft)}% left of{" "}
            {formatMoney(peak.toFixed(2), credits.currency)}
          </p>
          <p className="text-[11px] text-muted tabular-nums">
            Last top-up {formatMoney(peak.toFixed(2), credits.currency)}
          </p>
        </>
      ) : null}
    </div>
  );
}

export function OpenCodeWidgetBlock({
  opencode,
  credits,
}: OpenCodeWidgetBlockProps) {
  // The plan (Go/Zen) is already surfaced by the top-right chip, so the
  // header stays just the provider name.
  const { limits, today } = opencode;
  const planDetected = limits.hasGoPlan;

  const chip =
    limits.source === "zen_api" && limits.status === "ok"
      ? limits.hasGoPlan
        ? { label: "Go", dot: "bg-success", text: "text-success" }
        : { label: "Zen", dot: "bg-opencode", text: "text-opencode" }
      : limits.status === "stale" || limits.status === "rate_limited"
        ? { label: "Stale", dot: "bg-warning", text: "text-warning" }
        : { label: "Local only", dot: "bg-muted", text: "text-muted" };

  const metered: OpenCodeNamedWindow[] = limits.windows.filter(
    (w) => w.showMeter,
  );
  const zenCredits = credits?.isAvailable ? credits : null;

  return (
    <div className="space-y-2 rounded-lg border border-white/[0.06] bg-white/[0.02] px-2.5 py-2">
      <div className="flex items-center justify-between gap-2">
        <span className="truncate text-[14px] font-semibold text-ink">
          OpenCode
        </span>
        <span
          className={classNames(
            "inline-flex shrink-0 items-center gap-1 text-[11px] font-medium",
            chip.text,
          )}
        >
          <span className={classNames("h-1.5 w-1.5 rounded-full", chip.dot)} />
          {chip.label}
        </span>
      </div>

      {zenCredits ? <OpenCodeZenBalance credits={zenCredits} /> : null}

      {planDetected ? (
        limits.status === "token_expired" ? (
          <p className="rounded border border-warning/30 bg-warning/10 px-2 py-1 text-[11px] text-warning">
            Sign in again from Settings to refresh quota tracking.
          </p>
        ) : metered.length === 0 ? (
          <p className="text-[11px] text-muted">
            Enable quota tracking in Settings for live limit meters.
          </p>
        ) : (
          metered.map((w) => (
            <OpenCodeWidgetMeter key={w.id} label={w.label} window={w.window} />
          ))
        )
      ) : !zenCredits ? (
        <p className="text-[11px] text-muted">
          No OpenCode Go plan · Zen balance unavailable
        </p>
      ) : null}

      {planDetected ? (
        <p className="truncate text-[11px] text-muted tabular-nums">
          Today {formatCompact(today.totalTokens)} tokens · cache hit{" "}
          {formatPercent(today.cacheHitRate)}
        </p>
      ) : null}
    </div>
  );
}
