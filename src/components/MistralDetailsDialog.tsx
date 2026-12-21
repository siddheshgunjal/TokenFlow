import { useCallback, useEffect, useMemo, useState } from "react";
import { createPortal } from "react-dom";

import { getMistralDetails } from "../lib/api";
import { RANGE_OPTIONS, rangeFor, type ChartRange } from "../lib/chartRange";
import {
  classNames,
  formatCompact,
  formatDurationSecs,
  formatPercent,
  formatRelative,
  formatResetTime,
  formatUsd,
  limitMeterPercent,
} from "../lib/format";
import type { MistralDetails } from "../lib/types";
import { Icon } from "./Icons";
import { SelectDropdown } from "./SelectDropdown";

interface MistralDetailsDialogProps {
  open: boolean;
  onClose: () => void;
  selectedDate: string;
  initialRange?: ChartRange;
}

type MistralDetailTab = "sessions" | "projects" | "models" | "vibe";

const TABS: Array<{ id: MistralDetailTab; label: string }> = [
  { id: "sessions", label: "Sessions" },
  { id: "projects", label: "Projects" },
  { id: "models", label: "Models" },
  { id: "vibe", label: "Vibe quota" },
];

const SOURCE_LABELS: Record<string, string> = {
  vibe_v3: "3.x",
  vibe_v2: "2.x",
  vibe_legacy: "legacy",
};

/** Compact Vibe quota meter row for the quota tab (Mistral palette bar). */
function MistralDialogMeter({
  label,
  usedPercent,
  resetsAt,
  remainingSecs,
  windowSecs,
  state,
}: {
  label: string;
  usedPercent: number;
  resetsAt: number;
  remainingSecs: number;
  windowSecs: number;
  state: "ok" | "limitReached" | "resetPending";
}) {
  const isLongWindow = windowSecs >= 86_400;
  const pct = limitMeterPercent(label, usedPercent);
  const pctColor =
    state === "resetPending"
      ? "text-muted"
      : pct >= 95
        ? "text-danger"
        : pct >= 80
          ? "text-warning"
          : "text-ink";
  const resetLine =
    state === "resetPending"
      ? "New window · refreshing"
      : state === "limitReached"
        ? `Limit reached · resets in ${formatDurationSecs(remainingSecs)}`
        : `resets ${formatResetTime(resetsAt, isLongWindow)} · in ${formatDurationSecs(remainingSecs)}`;

  return (
    <div className="space-y-1 px-3 py-2.5">
      <div className="flex items-baseline justify-between gap-2 text-[12px]">
        <span className="truncate font-medium text-ink/90">{label}</span>
        <span
          className={classNames(
            "shrink-0 font-semibold tabular-nums",
            pctColor,
          )}
        >
          {state === "resetPending" ? "—" : `${Math.round(pct)}%`}
        </span>
      </div>
      <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/[0.06]">
        <div
          className="h-full rounded-full"
          style={{
            width: `${state === "resetPending" ? 0 : pct}%`,
            background: "linear-gradient(90deg, #FFAF01 0%, #FA500F 100%)",
          }}
        />
      </div>
      <p className="truncate text-[11px] text-muted">{resetLine}</p>
    </div>
  );
}

export function MistralDetailsDialog({
  open,
  onClose,
  selectedDate,
  initialRange = "day",
}: MistralDetailsDialogProps) {
  const [tab, setTab] = useState<MistralDetailTab>("sessions");
  const [range, setRange] = useState<ChartRange>(initialRange);
  const [details, setDetails] = useState<MistralDetails | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (open) {
      setRange(initialRange);
    }
  }, [open, initialRange]);

  const bounds = useMemo(
    () => rangeFor(range, selectedDate),
    [range, selectedDate],
  );
  const since = Math.floor(bounds.since.getTime() / 1000);
  const until = Math.floor(bounds.until.getTime() / 1000);

  // Unlike the other details dialogs, getMistralDetails returns every
  // section in one payload, so tab switches never refetch.
  const load = useCallback(() => {
    setLoading(true);
    setError(null);
    getMistralDetails({ since, until })
      .then((res) => {
        setDetails(res);
        setLoading(false);
      })
      .catch((err) => {
        setError(String(err));
        setLoading(false);
      });
  }, [since, until]);

  useEffect(() => {
    if (!open) return;
    load();
  }, [open, load]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  if (!open) return null;

  const tabEmpty =
    !details ||
    (tab === "sessions" && details.sessions.length === 0) ||
    (tab === "projects" && details.projects.length === 0) ||
    (tab === "models" && details.models.length === 0) ||
    (tab === "vibe" && details.limits.length === 0);

  const emptyLabels: Record<MistralDetailTab, string> = {
    sessions: "No Mistral Vibe sessions for this period",
    projects: "No Mistral projects for this period",
    models: "No Mistral models for this period",
    vibe: "No Vibe quota windows reported",
  };

  return createPortal(
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4 backdrop-blur-sm"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      role="dialog"
      aria-modal="true"
      aria-label="Mistral details"
    >
      <div className="card flex max-h-[80vh] w-full max-w-2xl flex-col overflow-hidden p-5">
        <div className="flex items-center justify-between gap-3">
          <div>
            <h2 className="text-base font-semibold text-ink">
              Mistral details · {bounds.label}
            </h2>
            <p className="text-[12px] text-muted">
              Parsed from the local Mistral Vibe session logs read-only.
              Nothing leaves this machine.
            </p>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="Close details"
            className="flex h-8 w-8 items-center justify-center rounded-lg text-muted transition hover:bg-white/[0.06] hover:text-ink"
          >
            <Icon name="x" className="h-4 w-4" />
          </button>
        </div>

        <div className="mt-4 flex flex-wrap items-center justify-between gap-2">
          <div className="inline-flex rounded-lg border border-white/[0.08] bg-white/[0.02] p-0.5">
            {TABS.map((t) => (
              <button
                key={t.id}
                type="button"
                onClick={() => setTab(t.id)}
                className={classNames(
                  "rounded-md px-3 py-1 text-[12px] font-medium transition",
                  tab === t.id
                    ? "bg-white/[0.12] text-mistral"
                    : "text-muted hover:text-ink",
                )}
              >
                {t.label}
              </button>
            ))}
          </div>

          <div className="flex items-center gap-2">
            <span className="text-[12px] text-muted">Range:</span>
            <SelectDropdown
              value={range}
              groups={[{ label: "", options: RANGE_OPTIONS }]}
              onChange={(v) => setRange(v as ChartRange)}
              ariaLabel="Mistral details range"
            />
          </div>
        </div>

        <div className="mt-4 min-h-[200px] flex-1 overflow-y-auto rounded-lg border border-white/[0.06] bg-white/[0.015]">
          {loading ? (
            <div className="space-y-2 p-4">
              <div className="h-8 animate-pulse rounded bg-white/[0.04]" />
              <div className="h-8 animate-pulse rounded bg-white/[0.04]" />
              <div className="h-8 animate-pulse rounded bg-white/[0.04]" />
            </div>
          ) : error ? (
            <div className="flex flex-col items-center justify-center gap-2 p-8 text-center text-[13px] text-danger">
              <p>{error}</p>
              <button
                type="button"
                onClick={load}
                className="rounded-lg border border-white/[0.1] px-3 py-1 text-[12px] text-ink hover:bg-white/[0.05]"
              >
                Retry
              </button>
            </div>
          ) : tabEmpty ? (
            <div className="flex items-center justify-center p-10 text-[13px] text-muted">
              {emptyLabels[tab]}
            </div>
          ) : tab === "vibe" && details ? (
            <div className="divide-y divide-white/[0.04]">
              {details.limits.map((w) => (
                <MistralDialogMeter
                  key={w.id}
                  label={w.label}
                  usedPercent={w.window.usedPercent}
                  resetsAt={w.window.resetsAt}
                  remainingSecs={w.window.remainingSecs}
                  windowSecs={w.window.windowSecs}
                  state={w.window.state}
                />
              ))}
            </div>
          ) : (
            <table className="w-full text-left text-[12px]">
              <thead className="sticky top-0 border-b border-white/[0.06] bg-panel text-[11px] uppercase tracking-wider text-muted">
                <tr>
                  {tab === "sessions" ? (
                    <>
                      <th className="px-3 py-2.5 font-medium">Session</th>
                      <th className="px-3 py-2.5 font-medium">Project</th>
                      <th className="px-3 py-2.5 text-right font-medium">
                        Tokens
                      </th>
                      <th className="px-3 py-2.5 text-right font-medium">
                        Cost
                      </th>
                      <th className="px-3 py-2.5 text-right font-medium">
                        Updated
                      </th>
                    </>
                  ) : tab === "projects" ? (
                    <>
                      <th className="px-3 py-2.5 font-medium">Project</th>
                      <th className="px-3 py-2.5 font-medium">Source</th>
                      <th className="px-3 py-2.5 text-right font-medium">
                        Tokens
                      </th>
                      <th className="px-3 py-2.5 text-right font-medium">
                        Cache
                      </th>
                      <th className="px-3 py-2.5 text-right font-medium">
                        Turns
                      </th>
                      <th className="px-3 py-2.5 text-right font-medium">
                        Sessions
                      </th>
                      <th className="px-3 py-2.5 text-right font-medium">
                        API Value
                      </th>
                    </>
                  ) : (
                    <>
                      <th className="px-3 py-2.5 font-medium">Model</th>
                      <th className="px-3 py-2.5 text-right font-medium">
                        Tokens
                      </th>
                      <th className="px-3 py-2.5 text-right font-medium">
                        Cache
                      </th>
                      <th className="px-3 py-2.5 text-right font-medium">
                        Requests
                      </th>
                    </>
                  )}
                </tr>
              </thead>
              <tbody className="divide-y divide-white/[0.04]">
                {tab === "sessions" &&
                  details?.sessions.map((s) => (
                    <tr key={s.sessionId} className="hover:bg-white/[0.02]">
                      <td className="px-3 py-2.5" title={s.sessionId}>
                        <div className="font-medium text-ink">
                          {s.title ?? "Untitled session"}
                        </div>
                        <div className="max-w-[220px] truncate text-[11px] text-muted">
                          {s.model}
                        </div>
                      </td>
                      <td className="px-3 py-2.5 text-muted">
                        {s.projectLabel ?? "—"}
                      </td>
                      <td className="px-3 py-2.5 text-right font-medium text-ink tabular-nums">
                        {formatCompact(s.totalTokens)}
                      </td>
                      <td className="px-3 py-2.5 text-right text-ink tabular-nums">
                        {formatUsd(s.costUsd)}
                      </td>
                      <td className="px-3 py-2.5 text-right text-muted tabular-nums">
                        {formatRelative(s.updatedAt)}
                      </td>
                    </tr>
                  ))}
                {tab === "projects" &&
                  details?.projects.map((row) => (
                    <tr key={row.key} className="hover:bg-white/[0.02]">
                      <td className="px-3 py-2.5" title={row.sublabel ?? row.key}>
                        <div className="font-medium text-ink">{row.label}</div>
                        {row.sublabel ? (
                          <div className="max-w-[220px] truncate text-[11px] text-muted">
                            {row.sublabel}
                          </div>
                        ) : null}
                      </td>
                      <td className="px-3 py-2.5">
                        {row.sourceKind ? (
                          <span className="inline-flex rounded-full border border-white/[0.15] bg-white/[0.06] px-2 py-0.5 text-[10px] font-medium text-mistral">
                            {SOURCE_LABELS[row.sourceKind] ?? row.sourceKind}
                          </span>
                        ) : (
                          <span className="text-[11px] text-muted/60">—</span>
                        )}
                      </td>
                      <td className="px-3 py-2.5 text-right font-medium text-ink tabular-nums">
                        {formatCompact(row.totalTokens)}
                      </td>
                      <td className="px-3 py-2.5 text-right text-muted tabular-nums">
                        {formatPercent(row.cacheHitRate)}
                      </td>
                      <td className="px-3 py-2.5 text-right text-muted tabular-nums">
                        {row.turns}
                      </td>
                      <td className="px-3 py-2.5 text-right text-muted tabular-nums">
                        {row.sessions}
                      </td>
                      <td className="px-3 py-2.5 text-right text-ink tabular-nums">
                        {formatUsd(row.apiValueUsd)}
                      </td>
                    </tr>
                  ))}
                {tab === "models" &&
                  details?.models.map((m) => (
                    <tr key={m.model} className="hover:bg-white/[0.02]">
                      <td className="px-3 py-2.5 font-medium text-ink">
                        {m.model}
                      </td>
                      <td className="px-3 py-2.5 text-right font-medium text-ink tabular-nums">
                        {formatCompact(m.totalTokens)}
                      </td>
                      <td className="px-3 py-2.5 text-right text-muted tabular-nums">
                        {formatPercent(m.cacheHitRate)}
                      </td>
                      <td className="px-3 py-2.5 text-right text-muted tabular-nums">
                        {m.requests}
                      </td>
                    </tr>
                  ))}
              </tbody>
            </table>
          )}
        </div>

        <div className="mt-4 flex items-center justify-between gap-2 text-[12px] text-muted">
          <span>
            {details ? details.sessions.length : 0} sessions ·{" "}
            {details ? details.projects.length : 0} projects
          </span>
        </div>
      </div>
    </div>,
    document.body,
  );
}
