import {
  classNames,
  formatCompact,
  formatDurationSecs,
  formatMoney,
  formatPercent,
  formatResetTime,
  formatUsd,
  limitMeterPercent,
} from "../lib/format";
import type {
  LimitWindow,
  MistralBalanceSnapshot,
  MistralSnapshot,
} from "../lib/types";
import { Icon } from "./Icons";
import {
  isExpiredVibeSignIn,
  planLabel,
  selectMistralHeadline,
} from "./MistralBalanceCard";

interface MistralWidgetBlockProps {
  /** Local Vibe usage snapshot; null while no sessions are detected. */
  mistral: MistralSnapshot | null;
  /** Latest combined billing sample; null while no billing source reported. */
  balance: MistralBalanceSnapshot | null;
}

/**
 * Compact Vibe quota meter (Monthly window). Bar and percentages always
 * come from the same window so the widget never mixes budget and quota
 * sources.
 */
function QuotaMeter({
  label,
  window: limitWindow,
}: {
  label: string;
  window: LimitWindow;
}) {
  const isLongWindow = limitWindow.windowSecs >= 86_400;
  const pct = limitMeterPercent(label, limitWindow.usedPercent);
  const pctColor =
    limitWindow.state === "resetPending"
      ? "text-muted"
      : pct >= 95
        ? "text-danger"
        : pct >= 80
          ? "text-warning"
          : "text-ink";

  const resetText =
    limitWindow.state === "resetPending"
      ? "New window · refreshing"
      : limitWindow.state === "limitReached"
        ? `Limit reached · resets in ${formatDurationSecs(limitWindow.remainingSecs)}`
        : `resets ${formatResetTime(limitWindow.resetsAt, isLongWindow)} · in ${formatDurationSecs(limitWindow.remainingSecs)}`;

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
          {limitWindow.state === "resetPending" ? "—" : `${Math.round(pct)}%`}
        </span>
      </div>
      <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/[0.06]">
        <div
          className="h-full rounded-full"
          style={{
            width: `${limitWindow.state === "resetPending" ? 0 : pct}%`,
            background: "linear-gradient(90deg, #FFAF01 0%, #FA500F 100%)",
          }}
        />
      </div>
      <p className="truncate text-[11px] text-muted/90">{resetText}</p>
    </div>
  );
}

/**
 * One widget budget bar. Bar and percentages always come from the same
 * source so a $0 pool can never read as "100% used" — mirrors
 * OpenRouterWidgetBlock's UsageBar.
 */
function BudgetBar({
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
            background: "linear-gradient(90deg, #FFAF01 0%, #FA500F 100%)",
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
 * Single compact Mistral block for the widget: headline dollar amount
 * (included API budget → Vibe budget → PAYG spend → wallet credits), then
 * one bar per included budget — the Vibe budget and the subscription
 * (included API) budget, each only when its pool is positive. Progress bars
 * live only here; the balance card is the trend view and stays bar-free.
 */
export function MistralWidgetBlock({
  mistral,
  balance,
}: MistralWidgetBlockProps) {
  const headline = selectMistralHeadline(balance);
  const limits = mistral?.limits ?? null;
  // Plan badge in the card's top-right corner (OpenCode-widget pattern);
  // replaces the old "Live" indicator.
  const plan = planLabel(balance?.planName ?? null);

  const chip = !limits
    ? null
    : limits.status === "unauthorized" || isExpiredVibeSignIn(limits.error)
      ? { label: "Auth needed", dot: "bg-warning", text: "text-warning" }
      : limits.status === "stale" || limits.status === "rate_limited"
        ? { label: "Stale", dot: "bg-warning", text: "text-warning" }
        : null;

  const currency = balance?.currency ?? "USD";
  const monthly = limits?.windows.find((w) => w.id === "vibe_month") ?? null;
  const vibe =
    balance?.vibeBudgetInitial != null && balance.vibeBudgetInitial > 0
      ? {
          pool: balance.vibeBudgetInitial,
          left: balance.vibeBudgetRemaining ?? 0,
        }
      : null;
  const api =
    balance?.apiBudgetInitial != null && balance.apiBudgetInitial > 0
      ? {
          pool: balance.apiBudgetInitial,
          left: balance.apiBudgetRemaining ?? 0,
        }
      : null;

  return (
    <div className="space-y-1.5 rounded-lg border border-white/[0.06] bg-white/[0.02] px-2.5 py-2">
      <div className="flex items-center justify-between gap-2">
        <span className="inline-flex min-w-0 items-center gap-1.5 text-[14px] font-semibold text-ink">
          <Icon name="mistral" className="h-4 w-4 shrink-0" />
          <span className="truncate">Mistral</span>
        </span>
        {plan ? (
          <span className="inline-flex shrink-0 items-center gap-1 text-[11px] font-medium text-mistral">
            <span className="h-1.5 w-1.5 rounded-full bg-mistral" />
            {plan}
          </span>
        ) : null}
      </div>
      {headline ? (
        <p className="text-right text-[20px] font-semibold leading-none tracking-tight text-mistral tabular-nums">
          {headline.display}
        </p>
      ) : null}

      {vibe ? (
        <BudgetBar
          label="Vibe budget"
          pool={vibe.pool}
          left={vibe.left}
          currency={currency}
        />
      ) : null}
      {api ? (
        <BudgetBar
          label="Subscription budget"
          pool={api.pool}
          left={api.left}
          currency={currency}
        />
      ) : null}
      {balance && !vibe && !api ? (
        <p className="text-[11px] text-muted">
          No included budget configured yet.
        </p>
      ) : null}

      {monthly ? (
        <QuotaMeter label={monthly.label} window={monthly.window} />
      ) : null}

      {mistral ? (
        <div className="flex items-center justify-between gap-2">
          {chip ? (
            <span
              className={classNames(
                "inline-flex shrink-0 items-center gap-1 text-[11px] font-medium",
                chip.text,
              )}
            >
              <span
                className={classNames("h-1.5 w-1.5 rounded-full", chip.dot)}
              />
              {chip.label}
            </span>
          ) : (
            <span className="shrink-0 text-[11px] font-medium text-muted">
              Local only
            </span>
          )}
          <p className="truncate text-[11px] text-muted tabular-nums">
            {formatCompact(mistral.totals.totalTokens)} tokens · cache hit{" "}
            {formatPercent(mistral.totals.cacheHitRate)} · ≈{" "}
            {formatUsd(mistral.totals.apiValueUsd)} est.
          </p>
        </div>
      ) : null}
    </div>
  );
}
