import { memo, Suspense, lazy, useState } from "react";

import { getMistralBalanceHistory, refreshMistral } from "../lib/api";
import {
  classNames,
  formatCompact,
  formatMoney,
  formatRelative,
} from "../lib/format";
import type { MistralBalanceSnapshot } from "../lib/types";
import { Icon } from "./Icons";

// The balance chart is lazily loaded to keep the dashboard bundle light on
// first paint; the Mistral card reuses the shared chart component.
const BalanceChart = lazy(() =>
  import("./BalanceChart").then((module) => ({
    default: module.BalanceChart,
  })),
);

/** Plan badge wording from the raw `/v1/billing/subscription` plan name. */
const PLAN_LABELS: Record<string, string> = {
  FREE: "Free",
  INDIVIDUAL: "Pro",
  EDU: "Edu",
  TEAM: "Team",
  ENTERPRISE: "Enterprise",
};

export function planLabel(planName: string | null): string | null {
  if (planName == null || planName.trim().length === 0) return null;
  return PLAN_LABELS[planName.trim().toUpperCase()] ?? planName;
}

export interface MistralHeadline {
  /** Raw headline amount; null when only "No cap" applies (admin no-limit). */
  amount: number | null;
  /** Display text for the headline slot (already money-formatted). */
  display: string;
  /** Short label naming the headline source. */
  label: string;
  /** Currency the display text is formatted in. */
  currency: string;
  /** Meter pool for a budget bar; null when no budget bar applies. */
  pool: number | null;
  /** Meter remaining for a budget bar; null when no budget bar applies. */
  left: number | null;
}

/**
 * Headline selection per the adaptive UI matrix, adapting to any credential
 * combination: the Standard included API budget first (only when its pool is
 * positive — a $0 Free-plan API budget must not outrank the Vibe budget),
 * then the included Vibe budget, then the Enterprise PAYG cap spend, then
 * the prepaid wallet. `$0.00` and negative balances are valid and always
 * rendered.
 */
export function selectMistralHeadline(
  snapshot: MistralBalanceSnapshot | null,
): MistralHeadline | null {
  if (snapshot == null) return null;
  const currency = snapshot.currency;

  if (
    snapshot.hasStandardAccess &&
    (snapshot.apiBudgetInitial ?? 0) > 0 &&
    snapshot.apiBudgetRemaining != null
  ) {
    return {
      amount: snapshot.apiBudgetRemaining,
      display: formatMoney(snapshot.apiBudgetRemaining.toFixed(2), currency),
      label: "Included API budget remaining",
      currency,
      pool: snapshot.apiBudgetInitial,
      left: snapshot.apiBudgetRemaining,
    };
  }

  if (snapshot.vibeBudgetRemaining != null) {
    return {
      amount: snapshot.vibeBudgetRemaining,
      display: formatMoney(snapshot.vibeBudgetRemaining.toFixed(2), currency),
      label: "Remaining Vibe Budget",
      currency,
      pool: snapshot.vibeBudgetInitial,
      left: snapshot.vibeBudgetRemaining,
    };
  }

  if (
    snapshot.hasAdminAccess &&
    (snapshot.adminCapNoLimit === true || snapshot.adminCapLimit != null)
  ) {
    const capCurrency = snapshot.adminCapCurrency ?? currency;
    const used = snapshot.adminCapUsed;
    return {
      amount: used,
      display:
        snapshot.adminCapNoLimit === true
          ? "No cap"
          : formatMoney((used ?? 0).toFixed(2), capCurrency),
      label: "Monthly PAYG overage spend",
      currency: capCurrency,
      pool: snapshot.adminCapLimit,
      left:
        snapshot.adminCapLimit != null && used != null
          ? Math.max(0, snapshot.adminCapLimit - used)
          : null,
    };
  }

  if (snapshot.hasCookieAccess && snapshot.walletCreditsRemaining != null) {
    const walletCurrency = snapshot.walletCurrency ?? currency;
    return {
      amount: snapshot.walletCreditsRemaining,
      display: formatMoney(
        snapshot.walletCreditsRemaining.toFixed(2),
        walletCurrency,
      ),
      label: "Prepaid wallet credits",
      currency: walletCurrency,
      pool: null,
      left: null,
    };
  }

  // Defensive fallback: any usable numeric balance, whichever source reported.
  const fallback =
    snapshot.apiBudgetRemaining ??
    snapshot.vibeBudgetRemaining ??
    snapshot.walletCreditsRemaining ??
    snapshot.adminCapUsed;
  if (fallback == null) return null;
  return {
    amount: fallback,
    display: formatMoney(fallback.toFixed(2), currency),
    label: "Mistral balance",
    currency,
    pool: null,
    left: null,
  };
}

function finiteNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

/**
 * True when the recorded poll error is the actionable Vibe OIDC hint (the
 * sign-in token expired). Both the balance and usage cards surface that
 * message instead of the generic "needs an API key" copy.
 */
export function isExpiredVibeSignIn(error: string | null | undefined): boolean {
  return error != null && error.toLowerCase().includes("sign-in token expired");
}

interface SpendingLimitRow {
  label: string;
  value: string;
}

/**
 * Lenient renderer for `spendingLimitsJson` (`{ api_keys, user_limits,
 * org_limits }`). Each entry renders as two rows — the cap ("Key limit")
 * and the spend ("Usage") — so the two numbers never share one combined
 * cell. Entries are raw provider payloads, so every field is optional;
 * rows only render for array entries that parse as objects.
 */
function spendingLimitRows(
  snapshot: MistralBalanceSnapshot,
): SpendingLimitRow[] {
  const raw = snapshot.spendingLimitsJson;
  if (raw == null) return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [];
  }
  if (parsed == null || typeof parsed !== "object") return [];
  const root = parsed as Record<string, unknown>;
  const rows: SpendingLimitRow[] = [];

  const add = (key: string, prefix: string) => {
    const entries = root[key];
    if (!Array.isArray(entries)) return;
    entries.forEach((entry, index) => {
      if (entry == null || typeof entry !== "object") return;
      const record = entry as Record<string, unknown>;
      const suffix = entries.length > 1 ? ` ${index + 1}` : "";
      const currency =
        typeof record.currency === "string" && record.currency.length > 0
          ? record.currency
          : snapshot.currency;
      const limit =
        finiteNumber(record.limit) ??
        finiteNumber(record.amount) ??
        finiteNumber(record.usage_limit);
      const used =
        finiteNumber(record.used) ?? finiteNumber(record.total_usage);
      const pct = finiteNumber(record.usage_percentage);
      rows.push({
        label: `${prefix}${suffix}`,
        value:
          limit != null && limit > 0
            ? formatMoney(limit.toFixed(2), currency)
            : "—",
      });
      rows.push({
        label: `Usage${suffix}`,
        value:
          used != null
            ? formatMoney(used.toFixed(2), currency)
            : pct != null
              ? `${Math.round(pct)}%`
              : "—",
      });
    });
  };

  add("api_keys", "Key limit");
  add("user_limits", "User limit");
  add("org_limits", "Org limit");
  return rows;
}

/** Top per-model token limit from `adminRateLimitsJson`. */
function topModelTpm(
  raw: string | null,
): { model: string; tpm: number } | null {
  if (raw == null) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (parsed == null || typeof parsed !== "object") return null;
  const models = (parsed as Record<string, unknown>).tokens_limits_by_model;
  if (models == null || typeof models !== "object") return null;
  let best: { model: string; tpm: number } | null = null;
  for (const [model, value] of Object.entries(
    models as Record<string, unknown>,
  )) {
    const tpm = finiteNumber(value);
    if (tpm != null && (best == null || tpm > best.tpm)) {
      best = { model, tpm };
    }
  }
  return best;
}

/** Compact `{ total_seats, unassigned_seats }` summary from the admin lane. */
function seatSummary(
  raw: string | null,
): { total: number; unassigned: number } | null {
  if (raw == null) return null;
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    const total = finiteNumber(parsed.total_seats);
    if (total == null) return null;
    return { total, unassigned: finiteNumber(parsed.unassigned_seats) ?? 0 };
  } catch {
    return null;
  }
}

/**
 * Mistral billing card. Mirrors OpenRouterCard's layout and adapts to any
 * credential combination: Standard key (included API budget headline),
 * Vibe budget headline for Vibe-managed accounts, Enterprise Admin key
 * (PAYG overage headline), admin web cookie (prepaid wallet headline), or
 * all three (unified breakdown rows). Progress bars live only in the widget;
 * the balance card is the trend view. $0.00 and negative balances are valid
 * states and always rendered.
 */
export const MistralBalanceCard = memo(function MistralBalanceCard({
  snapshot,
  selectedDate,
  onRefreshed,
  onOpenSettings,
  error = null,
  refreshing = false,
  compact = false,
}: {
  /** Latest Mistral balance snapshot; null while no billing source is configured. */
  snapshot: MistralBalanceSnapshot | null;
  /** The selected day (`YYYY-MM-DD`); anchors the balance trend ranges. */
  selectedDate: string;
  onRefreshed: () => void;
  onOpenSettings: () => void;
  /** Non-fatal Mistral error surfaced by the core snapshot refresh. */
  error?: string | null;
  /** Shared refresh-in-progress flag from the core snapshot hook. */
  refreshing?: boolean;
  compact?: boolean;
}) {
  const [busy, setBusy] = useState(false);

  async function handleRefresh() {
    if (busy) return;
    setBusy(true);
    try {
      // Force an un-throttled billing/limits poll first so the sample is
      // fresh, then rebuild the core snapshot so the new value is displayed.
      await refreshMistral();
    } catch {
      // Non-fatal: the core refresh below still rebuilds the snapshot from
      // the latest persisted sample.
    } finally {
      setBusy(false);
    }
    onRefreshed();
  }

  const needsKey = error?.toLowerCase().includes("api key");
  const expiredSignIn = isExpiredVibeSignIn(error);
  const headline = selectMistralHeadline(snapshot);
  const plan = planLabel(snapshot?.planName ?? null);
  const activeSources = snapshot
    ? [
        snapshot.hasStandardAccess ? "Standard key" : null,
        snapshot.hasAdminAccess ? "Admin key" : null,
        snapshot.hasCookieAccess ? "Web cookie" : null,
      ].filter((value): value is string => value != null)
    : [];
  const subtitle = snapshot
    ? [plan, ...activeSources].filter(Boolean).join(" · ") || "Mistral billing"
    : "Included budgets, wallet credits, and org spend";

  // "Subscription required" API blocks (e.g. no_api_budget_configured) are
  // not actionable inside TokenFlow — hide them. Vibe blocks stay visible.
  const apiBlockedReason =
    snapshot?.apiBlockedReason != null &&
    !snapshot.apiBlockedReason.includes("no_api_budget_configured") &&
    !snapshot.apiBlockedReason.toLowerCase().includes("subscription")
      ? snapshot.apiBlockedReason
      : null;

  // Breakdown rows are mode-agnostic: wallet credits when the cookie lane
  // reported, every parsed spending-limit entry, and the Enterprise rate
  // limit / seat summary when the admin lane reported.
  const breakdownRows: SpendingLimitRow[] = [];
  if (snapshot?.hasCookieAccess && snapshot.walletCreditsRemaining != null) {
    breakdownRows.push({
      label: "Wallet credits",
      value: formatMoney(
        snapshot.walletCreditsRemaining.toFixed(2),
        snapshot.walletCurrency ?? snapshot.currency,
      ),
    });
  }
  if (snapshot != null) {
    breakdownRows.push(...spendingLimitRows(snapshot));
  }
  if (snapshot?.hasAdminAccess) {
    const top = topModelTpm(snapshot.adminRateLimitsJson);
    const rateParts: string[] = [];
    if (snapshot.adminRps != null) {
      rateParts.push(`${snapshot.adminRps} req/s`);
    }
    if (top != null) {
      rateParts.push(`top model ${top.model} · ${formatCompact(top.tpm)} TPM`);
    }
    if (rateParts.length > 0) {
      breakdownRows.push({ label: "Rate limit", value: rateParts.join(" · ") });
    }
    const seats = seatSummary(snapshot.adminSeatSummaryJson);
    if (seats != null) {
      breakdownRows.push({
        label: "Seats",
        value: `${seats.total} total · ${seats.unassigned} unassigned`,
      });
    }
  }

  return (
    <section
      className={classNames(
        "card flex min-w-0 flex-col",
        compact ? "shrink-0 p-4" : "h-full p-5",
      )}
    >
      <div className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 items-center gap-2.5">
          <span className="grid h-9 w-9 shrink-0 place-items-center rounded-xl bg-mistral/10 ring-1 ring-mistral/25">
            <Icon name="mistral" className="h-5 w-5" />
          </span>
          <div className="min-w-0">
            <h2 className="text-base font-semibold text-ink">Mistral</h2>
            <p className="truncate text-[12px] text-muted">{subtitle}</p>
          </div>
        </div>
        <span className="chip shrink-0">
          <span
            className={classNames(
              "h-1.5 w-1.5 rounded-full",
              snapshot?.isAvailable
                ? "bg-success shadow-[0_0_8px_rgba(34,197,95,0.7)]"
                : "bg-muted",
            )}
          />
          {snapshot
            ? snapshot.isAvailable
              ? "Live"
              : "Offline"
            : "Not linked"}
        </span>
      </div>

      {snapshot ? (
        <>
          <div className={compact ? "mt-3" : "mt-5"}>
            <p
              className={classNames(
                "break-words font-semibold leading-none tracking-tight text-white tabular-nums",
                compact ? "text-[26px]" : "text-[30px]",
              )}
            >
              {headline ? headline.display : "—"}
            </p>
            <p className="mt-1.5 text-[12px] leading-4 text-muted">
              {headline
                ? `${headline.label} · synced ${formatRelative(snapshot.sampleAt)}`
                : `synced ${formatRelative(snapshot.sampleAt)}`}
            </p>
          </div>

          {apiBlockedReason || snapshot.vibeBlockedReason ? (
            <div className="mt-3 space-y-1.5">
              {apiBlockedReason ? (
                <div className="rounded-xl border border-danger/25 bg-danger/10 px-3.5 py-2.5">
                  <p className="text-[12px] font-medium text-danger">
                    API blocked · {apiBlockedReason}
                  </p>
                  {snapshot.apiBlockedMessage ? (
                    <p className="mt-0.5 text-[11px] leading-relaxed text-danger/80">
                      {snapshot.apiBlockedMessage}
                    </p>
                  ) : null}
                </div>
              ) : null}
              {snapshot.vibeBlockedReason ? (
                <div className="rounded-xl border border-danger/25 bg-danger/10 px-3.5 py-2.5">
                  <p className="text-[12px] font-medium text-danger">
                    Vibe blocked · {snapshot.vibeBlockedReason}
                  </p>
                  {snapshot.vibeBlockedMessage ? (
                    <p className="mt-0.5 text-[11px] leading-relaxed text-danger/80">
                      {snapshot.vibeBlockedMessage}
                    </p>
                  ) : null}
                </div>
              ) : null}
            </div>
          ) : null}

          {snapshot.adminPaymentFailure ? (
            <div className="mt-3 rounded-xl border border-warning/25 bg-warning/10 px-3.5 py-2.5">
              <p className="text-[12px] font-medium text-warning">
                Last org payment failed
              </p>
              <p className="mt-0.5 text-[11px] leading-relaxed text-warning/80">
                Update the payment method in the Mistral console to restore PAYG
                overage billing.
              </p>
            </div>
          ) : null}

          {breakdownRows.length > 0 ? (
            <div
              className={classNames(
                "rounded-xl border border-white/[0.06] bg-white/[0.02] text-xs",
                compact ? "mt-3 space-y-1.5 p-2.5" : "mt-4 space-y-2 p-3",
              )}
            >
              {breakdownRows.map((row) => (
                <div
                  key={row.label}
                  className="flex items-center justify-between gap-3"
                >
                  <span className="text-muted">{row.label}</span>
                  <span className="text-ink tabular-nums">{row.value}</span>
                </div>
              ))}
            </div>
          ) : null}

          <div
            className={classNames(
              "flex min-h-0 flex-1 flex-col",
              compact ? "mt-3" : "mt-5",
            )}
          >
            <Suspense fallback={<MistralChartSkeleton compact={compact} />}>
              <BalanceChart
                currency={snapshot.currency}
                selectedDate={selectedDate}
                refreshKey={snapshot.sampleAt}
                compact={compact}
                fetchHistory={getMistralBalanceHistory}
                accentColor="#FA500F"
                emptyHint="TokenFlow samples your Mistral included budgets, wallet credits, and org spend on every billing poll."
              />
            </Suspense>
          </div>
        </>
      ) : (
        <div className="mt-6 rounded-xl border-dashed border-white/10 bg-white/[0.015] p-4">
          <div className="flex items-center gap-2 text-slate-300">
            <Icon name="mistral" className="h-4 w-4" />
            <p className="text-sm font-medium">Track Mistral budgets</p>
          </div>
          <p className="mt-2 text-xs leading-relaxed text-slate-500">
            No billing source configured yet. Add a Mistral API key, an
            Enterprise admin key, or an admin web cookie in Settings to track
            included budgets, wallet credits, and org spending.
          </p>
        </div>
      )}

      {error ? (
        <p
          className={classNames(
            "mt-3 break-words text-[12px] leading-relaxed",
            expiredSignIn ? "text-warning" : "text-danger",
          )}
        >
          {expiredSignIn
            ? "Sign-in token expired — open Vibe to refresh, or add an API key in Settings."
            : needsKey
              ? "Mistral needs an API key. Add one in Settings."
              : error}
        </p>
      ) : null}

      {!compact || !snapshot ? (
        <div className="mt-auto flex flex-wrap items-center gap-2 pt-4">
          {!compact ? (
            <button
              type="button"
              onClick={handleRefresh}
              disabled={refreshing || busy}
              className="btn-secondary flex-1"
            >
              <Icon
                name="refresh"
                className={`h-3.5 w-3.5 ${
                  refreshing || busy ? "animate-spin" : ""
                }`}
              />
              {refreshing || busy ? "Refreshing…" : "Refresh"}
            </button>
          ) : null}
          <button
            type="button"
            onClick={onOpenSettings}
            className="btn-primary"
          >
            {snapshot ? "Settings" : "Add key"}
          </button>
        </div>
      ) : null}
    </section>
  );
});

function MistralChartSkeleton({ compact = false }: { compact?: boolean }) {
  return (
    <div
      className={classNames(
        "h-full animate-pulse rounded-xl border border-white/[0.06] bg-white/[0.02] p-3",
        compact ? "min-h-[72px]" : "min-h-[160px]",
      )}
    >
      <div className="h-2.5 w-24 rounded bg-white/[0.06]" />
      <div className="mt-4 h-24 w-full rounded bg-white/[0.04]" />
    </div>
  );
}
