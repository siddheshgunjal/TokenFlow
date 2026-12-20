import { useEffect, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { Icon } from "./Icons";

function Step({ index, children }: { index: number; children: ReactNode }) {
  return (
    <li className="flex items-start gap-3">
      <span className="mt-0.5 grid h-5 w-5 shrink-0 place-items-center rounded-full bg-accent/15 text-[11px] font-semibold text-accent ring-1 ring-accent/30">
        {index}
      </span>
      <div className="min-w-0 text-[13px] leading-relaxed text-slate-300">
        {children}
      </div>
    </li>
  );
}

function Code({ children }: { children: ReactNode }) {
  return (
    <code className="rounded bg-black/25 px-1.5 py-0.5 font-mono text-[12px] text-slate-200">
      {children}
    </code>
  );
}

/**
 * Helper guide for the Cross origins (CORS) allowlist on the Proxy settings
 * tab. Explains the default `*` behavior, allowlist mode, supported pattern
 * formats (custom schemes + wildcards), and formatting tips.
 */
export function CrossOriginsGuideDialog({
  open,
  onClose,
}: {
  open: boolean;
  onClose: () => void;
}) {
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  if (!open) return null;

  return createPortal(
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4 backdrop-blur-sm"
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
      role="dialog"
      aria-modal="true"
      aria-label="Cross-Origin (CORS) Guide"
    >
      <div className="card flex max-h-[85vh] w-full max-w-xl flex-col overflow-hidden p-5">
        <div className="flex items-start justify-between gap-3">
          <div className="flex min-w-0 items-center gap-2.5">
            <span className="grid h-9 w-9 shrink-0 place-items-center rounded-xl bg-accent/10 ring-1 ring-accent/25">
              <Icon name="shield" className="h-5 w-5" />
            </span>
            <div className="min-w-0">
              <h2 className="text-base font-semibold text-ink">
                Cross-Origin (CORS) Guide
              </h2>
              <p className="text-[12px] text-muted">
                Control which browser and app origins can call TokenFlow proxies
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="Close CORS guide"
            className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-muted transition hover:bg-white/[0.06] hover:text-ink"
          >
            <Icon name="x" className="h-4 w-4" />
          </button>
        </div>

        <div className="mt-4 min-h-0 flex-1 overflow-y-auto rounded-lg border border-white/[0.06] bg-white/[0.015] p-4">
          <ol className="space-y-3">
            <Step index={1}>
              <strong>Default behavior (no cards).</strong> When the list is
              empty, TokenFlow sends{" "}
              <Code>Access-Control-Allow-Origin: *</Code> so any client can
              connect.
            </Step>
            <Step index={2}>
              <strong>Restricting to specific origins.</strong> Adding even one
              card disables <Code>*</Code>. Only listed origins (plus
              TokenFlow&apos;s internal <Code>tauri://localhost</Code> and{" "}
              <Code>*.tauri.localhost</Code> origins) are permitted; anything
              else receives <Code>403 Forbidden</Code>.
            </Step>
            <Step index={3}>
              <strong>Supported formats &amp; wildcards.</strong>
              <ul className="mt-1.5 space-y-1 text-slate-400">
                <li>
                  Standard URLs: <Code>https://openwebui.example.com</Code>
                </li>
                <li>
                  Custom schemes: <Code>app://my-client</Code>,{" "}
                  <Code>vscode-webview://*</Code>
                </li>
                <li>
                  Wildcard ports: <Code>http://localhost:*</Code>
                </li>
                <li>
                  Wildcard domains: <Code>https://*.example.com</Code>
                </li>
              </ul>
            </Step>
            <Step index={4}>
              <strong>Tips.</strong> Omit trailing slashes and paths (use{" "}
              <Code>scheme://host[:port]</Code>), and click{" "}
              <strong>Save settings</strong> — the proxies restart with the new
              policy.
            </Step>
          </ol>

          <div className="mt-4 flex items-start gap-2 rounded-xl border border-white/[0.06] bg-white/[0.02] p-3 text-[12px] leading-relaxed text-slate-400">
            <Icon name="info" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
            <p className="min-w-0">
              Native HTTP clients (curl, SDKs, CLI tools) do not send an{" "}
              <Code>Origin</Code> header and are unaffected by this policy. The
              proxy still validates the <Code>Host</Code> header to block DNS
              rebinding attempts.
            </p>
          </div>
        </div>

        <div className="mt-4 flex justify-end">
          <button type="button" onClick={onClose} className="btn-secondary">
            Got it
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
