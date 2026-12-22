import {
  classNames,
  formatCompact,
  formatDurationSecs,
  formatPercent,
  formatResetTime,
  limitMeterIsRemaining,
  limitMeterPercent,
} from "../lib/format";
import type {
  AntigravityNamedWindow,
  AntigravitySnapshot,
  LimitWindow,
} from "../lib/types";

interface AntigravityWidgetBlockProps {
  antigravity: AntigravitySnapshot;
}

function AntigravityWidgetMeter({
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
            background:
              "linear-gradient(90deg, #00B95C 0%, #3186FF 55%, #FBBC04 100%)",
          }}
        />
      </div>
      <p className="truncate text-[11px] text-muted/90">{resetText}</p>
    </div>
  );
}

export function AntigravityWidgetBlock({
  antigravity,
}: AntigravityWidgetBlockProps) {
  const { limits, today, plan } = antigravity;

  // Plan badge in the card's top-right corner (OpenCode/Mistral-widget
  // pattern); falls back to the data-freshness chip when no plan is known.
  const chip = plan
    ? { label: plan, dot: "bg-antigravity", text: "text-antigravity" }
    : limits.status === "stale" || limits.status === "rate_limited"
      ? { label: "Stale", dot: "bg-warning", text: "text-warning" }
      : { label: "Local only", dot: "bg-muted", text: "text-muted" };

  const metered: AntigravityNamedWindow[] = limits.windows.filter(
    (w) => w.showMeter,
  );

  return (
    <div className="space-y-2 rounded-lg border border-white/[0.06] bg-white/[0.02] px-2.5 py-2">
      <div className="flex items-center justify-between gap-2">
        <span className="truncate text-[14px] font-semibold text-ink">
          Antigravity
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

      {limits.status === "token_expired" ? (
        <p className="rounded border border-warning/30 bg-warning/10 px-2 py-1 text-[11px] text-warning">
          Open Antigravity once to refresh sign-in.
        </p>
      ) : metered.length === 0 ? (
        <p className="text-[11px] text-muted">
          Enable quota tracking in Settings for live limit meters.
        </p>
      ) : (
        <>
          {metered.map((w) => (
            <AntigravityWidgetMeter
              key={w.id}
              label={w.label}
              window={w.window}
            />
          ))}
        </>
      )}

      <p className="truncate text-[11px] text-muted tabular-nums">
        Today {formatCompact(today.totalTokens)} tokens · cache hit{" "}
        {formatPercent(today.cacheHitRate)}
      </p>
    </div>
  );
}
