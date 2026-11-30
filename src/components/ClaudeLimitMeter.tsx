import { classNames, formatDurationSecs, formatResetTime } from "../lib/format";
import type { ClaudeLimitWindow } from "../lib/types";

interface ClaudeLimitMeterProps {
  label: string;
  window: ClaudeLimitWindow;
  isWeekly?: boolean;
  estimated?: boolean;
  compact?: boolean;
}

export function ClaudeLimitMeter({
  label,
  window,
  isWeekly = false,
  estimated = false,
  compact = false,
}: ClaudeLimitMeterProps) {
  const pct = Math.min(100, Math.max(0, window.usedPercent));
  const pctRounded = Math.round(pct);

  const pctColor =
    window.state === "resetPending"
      ? "text-muted"
      : pct >= 95
        ? "text-danger"
        : pct >= 80
          ? "text-warning"
          : "text-ink";

  const resetLine =
    window.state === "resetPending"
      ? "New window · refreshing"
      : `resets ${formatResetTime(window.resetsAt, isWeekly)} · in ${formatDurationSecs(window.remainingSecs)}${estimated ? " (est.)" : ""}`;

  let pacingLine: string | null = null;
  let pacingWarn = false;

  if (window.state !== "resetPending") {
    if (isWeekly) {
      if (
        window.safePacePerDay !== null &&
        window.currentPacePerDay !== null
      ) {
        pacingLine = `Safe pace ≈${Math.round(window.safePacePerDay)}%/day · now ~${Math.round(window.currentPacePerDay)}%/day`;
      }
    } else {
      if (window.state === "limitReached") {
        pacingLine = `Limit reached · resets in ${formatDurationSecs(window.remainingSecs)}`;
        pacingWarn = true;
      } else if (
        window.forecastSecs !== null &&
        window.forecastSecs <= window.remainingSecs
      ) {
        pacingLine = `Forecast: 5h limit in ~${formatDurationSecs(window.forecastSecs)}`;
        pacingWarn = true;
      } else if (!compact) {
        pacingLine = "Safe until reset";
      }
    }
  }

  return (
    <div className="space-y-1">
      <div className="flex items-baseline justify-between gap-2 text-[12px]">
        <span className="font-medium text-ink/90">{label}</span>
        <span className={classNames("font-semibold tabular-nums", pctColor)}>
          {window.state === "resetPending" ? "—" : `${pctRounded}%`}
        </span>
      </div>
      <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/[0.05]">
        <div
          className="h-full rounded-full transition-all duration-300"
          style={{
            width: `${window.state === "resetPending" ? 0 : pct}%`,
            background: "linear-gradient(90deg, #D97757 0%, #E9A08A 100%)",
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
