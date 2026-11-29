import {
  classNames,
  formatCompact,
  formatDurationSecs,
  formatPercent,
  formatResetTime,
} from "../lib/format";
import type { ClaudeLimitWindow, ClaudeSnapshot } from "../lib/types";

interface ClaudeWidgetBlockProps {
  claude: ClaudeSnapshot;
}

function WidgetMeter({
  label,
  window,
  isWeekly = false,
}: {
  label: string;
  window: ClaudeLimitWindow;
  isWeekly?: boolean;
}) {
  const pct = Math.min(100, Math.max(0, window.usedPercent));
  const pctColor =
    window.state === "resetPending"
      ? "text-muted"
      : pct >= 95
        ? "text-danger"
        : pct >= 80
          ? "text-warning"
          : "text-ink";

  const resetText =
    window.state === "resetPending"
      ? "New window · refreshing"
      : `resets ${formatResetTime(window.resetsAt, isWeekly)} · in ${formatDurationSecs(window.remainingSecs)}`;

  let forecastText: string | null = null;
  let forecastWarn = false;

  if (window.state !== "resetPending") {
    if (isWeekly) {
      if (window.safePacePerDay !== null && window.currentPacePerDay !== null) {
        forecastText = `Safe pace ≈${Math.round(window.safePacePerDay)}%/day · now ~${Math.round(window.currentPacePerDay)}%/day`;
      }
    } else if (window.state === "limitReached") {
      forecastText = `Limit reached · resets in ${formatDurationSecs(window.remainingSecs)}`;
      forecastWarn = true;
    } else if (
      window.forecastSecs !== null &&
      window.forecastSecs <= window.remainingSecs
    ) {
      forecastText = `Forecast: 5h limit in ~${formatDurationSecs(window.forecastSecs)}`;
      forecastWarn = true;
    } else {
      forecastText = "Safe until reset";
    }
  }

  return (
    <div className="space-y-1">
      <div className="flex items-baseline justify-between gap-2 text-[12px]">
        <span className="text-muted">{label}</span>
        <span className={classNames("font-semibold tabular-nums", pctColor)}>
          {window.state === "resetPending" ? "—" : `${Math.round(pct)}%`}
        </span>
      </div>
      <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/[0.06]">
        <div
          className="h-full rounded-full"
          style={{
            width: `${window.state === "resetPending" ? 0 : pct}%`,
            background: "linear-gradient(90deg, #D97757 0%, #E9A08A 100%)",
          }}
        />
      </div>
      <p className="text-[11px] text-muted/90">{resetText}</p>
      {forecastText ? (
        <p
          className={classNames(
            "text-[11px]",
            forecastWarn ? "text-warning" : "text-muted",
          )}
        >
          {forecastText}
        </p>
      ) : null}
    </div>
  );
}

export function ClaudeWidgetBlock({ claude }: ClaudeWidgetBlockProps) {
  const { limits, today, plan } = claude;
  const headerTitle = plan ? `Claude Code · ${plan}` : "Claude Code";

  const chip =
    limits.source === "exact" && limits.status === "ok"
      ? { label: "Exact", dot: "bg-claude", text: "text-claude" }
      : limits.status === "stale" || limits.status === "rate_limited"
        ? { label: "Stale", dot: "bg-warning", text: "text-warning" }
        : limits.source === "estimated"
          ? { label: "Estimated", dot: "bg-warning", text: "text-warning" }
          : { label: "Local only", dot: "bg-muted", text: "text-muted" };

  return (
    <div className="space-y-2 rounded-lg border border-white/[0.06] bg-white/[0.02] px-2.5 py-2">
      <div className="flex items-center justify-between gap-2">
        <span className="truncate text-[13px] font-semibold text-ink">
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
          Open Claude Code once to refresh sign-in.
        </p>
      ) : limits.status === "api_key_session" ? (
        <p className="text-[11px] text-muted">
          Exact limits are only available for Claude subscription sign-ins.
        </p>
      ) : !limits.fiveHour && !limits.sevenDay ? (
        <p className="text-[11px] text-muted">
          Set a session or weekly budget in Settings to estimate limits.
        </p>
      ) : (
        <>
          {limits.fiveHour ? (
            <WidgetMeter label="Session · 5h" window={limits.fiveHour} />
          ) : null}
          {limits.sevenDay ? (
            <WidgetMeter
              label="Weekly · 7d"
              window={limits.sevenDay}
              isWeekly
            />
          ) : null}
        </>
      )}

      <p className="text-[11px] text-muted tabular-nums">
        Today {formatCompact(today.totalTokens)} tokens · cache hit{" "}
        {formatPercent(today.cacheHitRate)}
      </p>
    </div>
  );
}
