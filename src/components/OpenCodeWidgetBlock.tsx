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
  LimitWindow,
  OpenCodeNamedWindow,
  OpenCodeSnapshot,
} from "../lib/types";

interface OpenCodeWidgetBlockProps {
  opencode: OpenCodeSnapshot;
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
            background:
              "linear-gradient(90deg, #A3A3A3 0%, #EEEEEE 100%)",
          }}
        />
      </div>
      <p className="truncate text-[11px] text-muted/90">{resetText}</p>
    </div>
  );
}

export function OpenCodeWidgetBlock({ opencode }: OpenCodeWidgetBlockProps) {
  const { limits, today, plan } = opencode;
  const headerTitle = plan ? `OpenCode · ${plan}` : "OpenCode";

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

  return (
    <div className="space-y-2 rounded-lg border border-white/[0.06] bg-white/[0.02] px-2.5 py-2">
      <div className="flex items-center justify-between gap-2">
        <span className="truncate text-[14px] font-semibold text-ink">
          {headerTitle}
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
          Sign in again from Settings to refresh quota tracking.
        </p>
      ) : metered.length === 0 ? (
        <p className="text-[11px] text-muted">
          {limits.hasGoPlan
            ? "Enable quota tracking in Settings for live limit meters."
            : "No OpenCode Go plan · local usage only"}
        </p>
      ) : (
        <>
          {metered.map((w) => (
            <OpenCodeWidgetMeter key={w.id} label={w.label} window={w.window} />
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
