import { formatMoney, formatResetTime, formatTimeUntil } from "../lib/format";
import type { CopilotCreditSnapshot } from "../lib/types";

interface CopilotCreditsWidgetBlockProps {
  credits: CopilotCreditSnapshot | null;
  /** Plan label from the quota snapshot (e.g. "business"), when known. */
  plan?: string | null;
}

/**
 * Single compact Copilot block for the widget: remaining monthly credit
 * value, a usage bar against the monthly pool, and the next quota reset —
 * mirroring the DeepSeek block's compact balance plus one detail line.
 * Like DeepSeek, the balance is live by default and carries no status chip.
 */
export function CopilotCreditsWidgetBlock({
  credits,
  plan = null,
}: CopilotCreditsWidgetBlockProps) {
  const headerTitle = plan ? `Copilot · ${plan}` : "Copilot";

  const pool = credits?.poolUsd ?? 0;
  const used = credits?.grossUsedUsd ?? 0;
  const valid = pool > 0 && Number.isFinite(used);
  const pctUsed = valid ? Math.min(100, Math.max(0, (used / pool) * 100)) : 0;

  return (
    <div className="space-y-1.5 rounded-lg border border-white/[0.06] bg-white/[0.02] px-2.5 py-2">
      <div className="flex items-baseline justify-between gap-2">
        <span className="truncate text-[14px] font-semibold text-ink">
          {headerTitle}
        </span>
        <span className="shrink-0 text-[20px] font-semibold leading-none tracking-tight text-copilot tabular-nums">
          {credits?.isAvailable
            ? formatMoney(
                credits.remainingBalanceUsd.toFixed(2),
                credits.currency,
              )
            : "—"}
        </span>
      </div>

      {credits?.isAvailable && valid ? (
        <>
          <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/[0.06]">
            <div
              className="h-full rounded-full"
              style={{
                width: `${pctUsed}%`,
                background: "linear-gradient(90deg, #6E40C9 0%, #8B5CF6 100%)",
              }}
            />
          </div>
          <p className="text-[11px] text-muted/90 tabular-nums">
            {Math.round(pctUsed)}% used ·{" "}
            {formatMoney(
              credits.remainingBalanceUsd.toFixed(2),
              credits.currency,
            )}{" "}
            left of {formatMoney(pool.toFixed(2), credits.currency)}
            {credits.grossAiCredits != null
              ? ` · ${Math.round(credits.grossAiCredits).toLocaleString()} credits`
              : ""}
          </p>
        </>
      ) : (
        <p className="text-[11px] text-muted">
          {credits?.isAvailable
            ? "No monthly pool configured yet."
            : "Add a Fine-Grained PAT in Settings to track credits."}
        </p>
      )}

      {credits?.isAvailable && credits.resetDate ? (
        <p className="text-[11px] text-muted tabular-nums">
          Resets {formatResetTime(credits.resetDate, true)} ·{" "}
          {formatTimeUntil(credits.resetDate)}
        </p>
      ) : null}
    </div>
  );
}
