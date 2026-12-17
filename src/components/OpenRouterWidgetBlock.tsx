import { formatMoney } from "../lib/format";
import type { OpenRouterSnapshot } from "../lib/types";

interface OpenRouterWidgetBlockProps {
  /** Latest OpenRouter snapshot; null while the source is unavailable. */
  snapshot: OpenRouterSnapshot | null;
}

/**
 * One widget usage bar. Bar and percentages always come from the same
 * source so a $0 wallet against a key limit can never read as "100% used".
 */
function UsageBar({
  label,
  pool,
  left,
  currency,
}: {
  label: string;
  pool: number;
  left: number;
  currency: string;
}) {
  const pctUsed = Math.min(100, Math.max(0, ((pool - left) / pool) * 100));
  const pctLeft = Math.min(100, Math.max(0, (left / pool) * 100));
  return (
    <div className="space-y-1">
      <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/[0.06]">
        <div
          className="h-full rounded-full"
          style={{
            width: `${pctUsed}%`,
            background: "linear-gradient(90deg, #A3D900 0%, #C8FF00 100%)",
          }}
        />
      </div>
      <p className="text-[11px] text-muted/90 tabular-nums">
        {label}: {Math.round(pctUsed)}% used · {Math.round(pctLeft)}% left of{" "}
        {formatMoney(pool.toFixed(2), currency)}
      </p>
    </div>
  );
}

/**
 * Single compact OpenRouter block for the widget: headline dollar amount
 * (remaining credits → key-limit remaining → monthly spend), then one bar
 * per active source — the credit pool when it is positive, and separately
 * the key spending limit when one is set. Progress bars live only here; the
 * balance card is the trend/spend view and stays bar-free.
 */
export function OpenRouterWidgetBlock({
  snapshot,
}: OpenRouterWidgetBlockProps) {
  const headline =
    snapshot?.remainingCreditsUsd ??
    snapshot?.keyLimitRemainingUsd ??
    snapshot?.usageMonthlyUsd ??
    0;

  // Credit-based bar only when the account pool is positive; the key limit
  // gets its own bar when set. Neither source may feed the other's numbers.
  const credits =
    snapshot?.totalCreditsUsd != null && snapshot.totalCreditsUsd > 0
      ? {
          pool: snapshot.totalCreditsUsd,
          left: snapshot.remainingCreditsUsd ?? 0,
        }
      : null;
  const limit =
    snapshot?.keyLimitUsd != null && snapshot.keyLimitUsd > 0
      ? {
          pool: snapshot.keyLimitUsd,
          left: snapshot.keyLimitRemainingUsd ?? 0,
        }
      : null;

  const keyTypeLabel =
    snapshot?.keyType === "management" ? "Management key" : "Standard key";

  return (
    <div className="space-y-1.5 rounded-lg border border-white/[0.06] bg-white/[0.02] px-2.5 py-2">
      <div className="flex items-baseline justify-between gap-2">
        <span className="truncate text-[14px] font-semibold text-ink">
          OpenRouter
        </span>
        <span className="shrink-0 text-[20px] font-semibold leading-none tracking-tight text-openrouter tabular-nums">
          {snapshot ? formatMoney(headline.toFixed(2), snapshot.currency) : "—"}
        </span>
      </div>

      {snapshot && credits ? (
        <UsageBar
          label="Credits"
          pool={credits.pool}
          left={credits.left}
          currency={snapshot.currency}
        />
      ) : null}
      {snapshot && limit ? (
        <UsageBar
          label="Key limit"
          pool={limit.pool}
          left={limit.left}
          currency={snapshot.currency}
        />
      ) : null}
      {snapshot && !credits && !limit ? (
        <p className="text-[11px] text-muted">
          No credit pool or key limit configured yet.
        </p>
      ) : null}

      {snapshot ? (
        <p className="text-[11px] text-muted tabular-nums">
          {keyTypeLabel}
          {snapshot.usageDailyUsd != null
            ? ` · ${formatMoney(snapshot.usageDailyUsd.toFixed(2), snapshot.currency)} today`
            : ""}
        </p>
      ) : null}
    </div>
  );
}
