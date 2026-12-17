import {
  classNames,
  formatDurationSecs,
  formatResetTime,
  limitMeterIsRemaining,
  limitMeterPercent,
} from "../lib/format";
import type { LimitWindow } from "../lib/types";

export interface LimitMeterProps {
  label: string;
  window: LimitWindow;
  isWeekly?: boolean;
  estimated?: boolean;
  compact?: boolean;
  brand?:
    "claude" | "codex" | "copilot" | "antigravity" | "gemini" | "opencode";
}

export function LimitMeter({
  label,
  window,
  isWeekly,
  estimated = false,
  compact = false,
  brand = "claude",
}: LimitMeterProps) {
  const isLongWindow = isWeekly ?? window.windowSecs >= 86_400;
  // Providers that label a bucket with the remaining quantity (e.g.
  // Antigravity's "Weekly Limit Remaining") want that quantity displayed,
  // matching their official app/CLI; the store still keeps used-percent.
  const remainingSemantics = limitMeterIsRemaining(label);
  const pct = limitMeterPercent(label, window.usedPercent);
  const pctRounded = Math.round(pct);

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

  const resetLine =
    window.state === "resetPending"
      ? "New window · refreshing"
      : `resets ${formatResetTime(window.resetsAt, isLongWindow)} · in ${formatDurationSecs(window.remainingSecs)}${estimated ? " (est.)" : ""}`;

  let pacingLine: string | null = null;
  let pacingWarn = false;

  if (window.state !== "resetPending") {
    if (isLongWindow) {
      if (window.safePacePerDay !== null && window.currentPacePerDay !== null) {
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

  const barGradient =
    brand === "codex"
      ? "linear-gradient(90deg, #CBD5E1 0%, #FFFFFF 100%)"
      : brand === "copilot"
        ? "linear-gradient(90deg, #6E40C9 0%, #8B5CF6 100%)"
        : brand === "antigravity"
          ? "linear-gradient(90deg, #00B95C 0%, #3186FF 55%, #FBBC04 100%)"
          : brand === "gemini"
            ? "linear-gradient(90deg, #4893FC 0%, #969DFF 78%, #BD99FE 100%)"
            : brand === "opencode"
              ? "linear-gradient(90deg, #A3A3A3 0%, #EEEEEE 100%)"
              : "linear-gradient(90deg, #D97757 0%, #E9A08A 100%)";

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
          {window.state === "resetPending" ? "—" : `${pctRounded}%`}
        </span>
      </div>
      <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/[0.06]">
        <div
          className="h-full rounded-full transition-all duration-300"
          style={{
            width: `${window.state === "resetPending" ? 0 : pct}%`,
            background: barGradient,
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
