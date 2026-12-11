import { useCallback, useEffect, useMemo, useState } from "react";
import { createPortal } from "react-dom";

import { exportCopilotDetails, getCopilotDetails } from "../lib/api";
import { RANGE_OPTIONS, rangeFor, type ChartRange } from "../lib/chartRange";
import {
  classNames,
  formatCompact,
  formatPercent,
  formatUsd,
} from "../lib/format";
import type {
  ClaudeDetailsTab,
  CopilotDetails,
  CopilotSourceKind,
} from "../lib/types";
import { Icon } from "./Icons";
import { SelectDropdown } from "./SelectDropdown";

interface CopilotDetailsDialogProps {
  open: boolean;
  onClose: () => void;
  selectedDate: string;
  initialRange?: ChartRange;
}

const TABS: Array<{ id: ClaudeDetailsTab; label: string }> = [
  { id: "projects", label: "Projects" },
  { id: "sessions", label: "Sessions" },
  { id: "models", label: "Models" },
];

const SOURCE_LABELS: Record<CopilotSourceKind, string> = {
  vscode: "VS Code",
  "vscode-insiders": "Insiders",
  vscodium: "VSCodium",
  "cli-state": "CLI",
  "cli-store": "CLI",
  desktop: "Desktop",
  otel: "OTel",
};

export function CopilotDetailsDialog({
  open,
  onClose,
  selectedDate,
  initialRange = "day",
}: CopilotDetailsDialogProps) {
  const [tab, setTab] = useState<ClaudeDetailsTab>("projects");
  const [range, setRange] = useState<ChartRange>(initialRange);
  const [details, setDetails] = useState<CopilotDetails | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [exportNotice, setExportNotice] = useState<string | null>(null);
  const [exporting, setExporting] = useState(false);

  useEffect(() => {
    if (open) {
      setRange(initialRange);
      setExportNotice(null);
    }
  }, [open, initialRange]);

  const bounds = useMemo(
    () => rangeFor(range, selectedDate),
    [range, selectedDate],
  );
  const since = Math.floor(bounds.since.getTime() / 1000);
  const until = Math.floor(bounds.until.getTime() / 1000);

  const load = useCallback(() => {
    setLoading(true);
    setError(null);
    getCopilotDetails({ since, until, tab })
      .then((res) => {
        setDetails(res);
        setLoading(false);
      })
      .catch((err) => {
        setError(String(err));
        setLoading(false);
      });
  }, [since, until, tab]);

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

  const handleExport = async () => {
    setExporting(true);
    setExportNotice(null);
    try {
      const res = await exportCopilotDetails({ since, until, tab });
      setExportNotice(`Exported ${res.rows} rows to ${res.fileName}`);
    } catch (err) {
      setError(String(err));
    } finally {
      setExporting(false);
    }
  };

  if (!open) return null;

  return createPortal(
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4 backdrop-blur-sm"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      role="dialog"
      aria-modal="true"
      aria-label="Copilot details"
    >
      <div className="card flex max-h-[80vh] w-full max-w-2xl flex-col overflow-hidden p-5">
        <div className="flex items-center justify-between gap-3">
          <div>
            <h2 className="text-base font-semibold text-ink">
              Copilot details · {bounds.label}
            </h2>
            <p className="text-[12px] text-muted">
              Parsed from VS Code-family sessions, the Copilot CLI/Desktop
              stores, and optional OTel exports.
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
                    ? "bg-white/[0.12] text-copilot"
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
              ariaLabel="Copilot details range"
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
          ) : !details || details.rows.length === 0 ? (
            <div className="flex items-center justify-center p-10 text-[13px] text-muted">
              No Copilot usage for this period
            </div>
          ) : (
            <table className="w-full text-left text-[12px]">
              <thead className="sticky top-0 border-b border-white/[0.06] bg-panel text-[11px] uppercase tracking-wider text-muted">
                <tr>
                  <th className="px-3 py-2.5 font-medium">
                    {tab === "projects"
                      ? "Project"
                      : tab === "sessions"
                        ? "Session"
                        : "Model"}
                  </th>
                  <th className="px-3 py-2.5 font-medium">Source</th>
                  <th className="px-3 py-2.5 text-right font-medium">Tokens</th>
                  <th className="px-3 py-2.5 text-right font-medium">Cache</th>
                  {tab !== "projects" ? (
                    <th className="px-3 py-2.5 text-right font-medium">
                      Reasoning
                    </th>
                  ) : null}
                  <th className="px-3 py-2.5 text-right font-medium">
                    API Value
                  </th>
                  {tab !== "projects" ? (
                    <th className="px-3 py-2.5 text-right font-medium">
                      Turns
                    </th>
                  ) : null}
                </tr>
              </thead>
              <tbody className="divide-y divide-white/[0.04]">
                {details.rows.map((row) => (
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
                        <span className="inline-flex rounded-full border border-copilot/25 bg-copilot/10 px-2 py-0.5 text-[10px] font-medium text-copilot">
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
                    {tab !== "projects" ? (
                      <td className="px-3 py-2.5 text-right text-muted tabular-nums">
                        {formatCompact(row.reasoningTokens)}
                      </td>
                    ) : null}
                    <td className="px-3 py-2.5 text-right text-ink tabular-nums">
                      {formatUsd(row.apiValueUsd)}
                    </td>
                    {tab !== "projects" ? (
                      <td className="px-3 py-2.5 text-right text-muted tabular-nums">
                        {row.turns}
                      </td>
                    ) : null}
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>

        {exportNotice ? (
          <p className="mt-2 text-[12px] text-accent">{exportNotice}</p>
        ) : null}

        <div className="mt-4 flex items-center justify-between gap-2 text-[12px] text-muted">
          <span>
            {details ? details.sessionCount : 0} sessions ·{" "}
            {details ? details.turns : 0} turns
          </span>
          <button
            type="button"
            onClick={handleExport}
            disabled={exporting || !details || details.rows.length === 0}
            className="inline-flex items-center gap-1.5 rounded-lg border border-white/[0.1] bg-white/[0.03] px-3 py-1.5 font-medium text-ink transition hover:bg-white/[0.07] disabled:opacity-50"
          >
            <Icon name="download" className="h-3.5 w-3.5" />
            {exporting ? "Exporting…" : "Export CSV"}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
