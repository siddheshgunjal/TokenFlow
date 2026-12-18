import { useState } from "react";

import { copyText, exportLogs } from "../lib/api";
import { formatNumber } from "../lib/format";
import type { LogExportResult } from "../lib/types";
import { Icon } from "./Icons";
import { SelectDropdown } from "./SelectDropdown";

const MINUTE_OPTIONS = [
  { value: "10", label: "Last 10 minutes" },
  { value: "20", label: "Last 20 minutes" },
  { value: "30", label: "Last 30 minutes" },
  { value: "45", label: "Last 45 minutes" },
  { value: "60", label: "Last 60 minutes" },
];

/**
 * A complete "Export Logs" card matching the surrounding support and settings
 * cards: icon tile and title on the left, window dropdown and Export button
 * on the right (vertically centered), and the result banner below. Rendering
 * the whole card keeps the layout identical on the About page and in General
 * settings. Fully self-contained via `lib/api`; in the browser demo there is
 * no client-side log file, so the export fails with a clear "desktop app only"
 * error instead of pretending to succeed.
 */
export function LogExportSection({
  description,
  heading = "h3",
  title = "Export Logs",
}: {
  description: string;
  /** Heading level — `h2` in General settings, `h3` on the About page. */
  heading?: "h2" | "h3";
  title?: string;
}) {
  const [minutes, setMinutes] = useState(30);
  const [exporting, setExporting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<LogExportResult | null>(null);
  const [copied, setCopied] = useState(false);

  const handleExport = async () => {
    setExporting(true);
    setError(null);
    try {
      const response = await exportLogs(minutes);
      setResult(response);
    } catch (err: unknown) {
      setError(errorMessage(err));
    } finally {
      setExporting(false);
    }
  };

  const handleCopy = async () => {
    if (!result) return;
    const ok = await copyText(result.path);
    setCopied(ok);
    window.setTimeout(() => setCopied(false), 1500);
  };

  // Coverage: `since` is the unix second of the earliest included event, so
  // now - since is how much of the selected window actually made it into the
  // file (bounded above by the log rotation budget).
  const coveredMinutes =
    result && result.since !== null
      ? Math.max(1, Math.round((Date.now() / 1000 - result.since) / 60))
      : null;

  const Heading = heading;

  return (
    <div className="card flex flex-col gap-3 p-5">
      <div className="flex items-start gap-3">
        <span className="grid h-12 w-12 shrink-0 place-items-center rounded-xl bg-white/[0.04] text-slate-400 ring-1 ring-white/[0.06] self-center">
          <Icon name="download" className="h-8 w-8" />
        </span>
        <div className="min-w-0 flex-1">
          <Heading className="text-sm font-semibold text-slate-200">
            {title}
          </Heading>
          <p className="mt-1 text-sm leading-relaxed text-slate-500">
            {description}
          </p>
        </div>
        <div className="flex shrink-0 flex-wrap items-center gap-2 self-center">
          <div className="w-44 shrink-0">
            <SelectDropdown
              value={String(minutes)}
              onChange={(value) => setMinutes(Number(value))}
              ariaLabel="Log export window"
              variant="input"
              groups={[{ label: "", options: MINUTE_OPTIONS }]}
            />
          </div>
          <button
            type="button"
            onClick={() => void handleExport()}
            disabled={exporting}
            className="btn-secondary shrink-0"
          >
            <Icon name="download" className="h-4 w-4" />
            {exporting ? "Exporting…" : "Export"}
          </button>
        </div>
      </div>

      {error ? (
        <div className="rounded-md border border-red-500/30 bg-red-500/20 p-3 text-sm text-red-400">
          {error}
        </div>
      ) : null}

      {result ? (
        <div className="rounded-md border border-accent/30 bg-accent/10 p-4">
          <div className="flex items-center gap-2 text-accent">
            <Icon name="check" className="h-4 w-4" />
            <span className="text-[13px] font-semibold">
              Exported {formatNumber(result.lines)} log line
              {result.lines === 1 ? "" : "s"}
            </span>
          </div>
          <dl className="mt-2 space-y-1 text-sm">
            <div className="flex gap-2">
              <dt className="w-20 shrink-0 text-muted">File</dt>
              <dd className="break-all font-mono text-[12px] text-ink">
                {result.fileName}
              </dd>
            </div>
            <div className="flex gap-2">
              <dt className="w-20 shrink-0 text-muted">Saved to</dt>
              <dd className="break-all font-mono text-[12px] text-ink">
                {result.path}
              </dd>
            </div>
            {coveredMinutes !== null ? (
              <div className="flex gap-2">
                <dt className="w-20 shrink-0 text-muted">Covered</dt>
                <dd className="text-[12px] text-ink">
                  the last {coveredMinutes} minute
                  {coveredMinutes === 1 ? "" : "s"}
                </dd>
              </div>
            ) : null}
          </dl>
          <button
            type="button"
            onClick={() => void handleCopy()}
            className="mt-3 inline-flex items-center gap-1.5 rounded-md border border-white/10 bg-white/5 px-3 py-1.5 text-[12px] font-medium text-ink transition-colors hover:bg-white/10"
          >
            <Icon name="copy" className="h-3.5 w-3.5" />
            {copied ? "Copied" : "Copy path"}
          </button>
        </div>
      ) : null}
    </div>
  );
}

function errorMessage(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (typeof err === "string") return err;
  return "Something went wrong. Please try again.";
}
