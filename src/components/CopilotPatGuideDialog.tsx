import { useEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { openExternal } from "../lib/api";
import { classNames } from "../lib/format";
import { Icon } from "./Icons";

type GuideTab = "personal" | "organization";

const FINE_GRAINED_TOKEN_URL =
  "https://github.com/settings/personal-access-tokens/new";

function Step({ index, children }: { index: number; children: ReactNode }) {
  return (
    <li className="flex items-start gap-3">
      <span className="mt-0.5 grid h-5 w-5 shrink-0 place-items-center rounded-full bg-copilot/15 text-[11px] font-semibold text-copilot ring-1 ring-copilot/30">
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
 * Step-by-step guide for creating the optional Fine-Grained GitHub PAT used
 * for Copilot credit / `$` spend tracking. Two tabs: personal account and
 * organization (requires Org Admin rights).
 */
export function CopilotPatGuideDialog({
  open,
  onClose,
}: {
  open: boolean;
  onClose: () => void;
}) {
  const [tab, setTab] = useState<GuideTab>("personal");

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
      aria-label="How to create a Copilot billing PAT"
    >
      <div className="card flex max-h-[85vh] w-full max-w-xl flex-col overflow-hidden p-5">
        <div className="flex items-start justify-between gap-3">
          <div className="flex min-w-0 items-center gap-2.5">
            <span className="grid h-9 w-9 shrink-0 place-items-center rounded-xl bg-copilot/10 ring-1 ring-copilot/25">
              <Icon name="github" className="h-5 w-5" />
            </span>
            <div className="min-w-0">
              <h2 className="text-base font-semibold text-ink">
                How to create a Copilot billing PAT
              </h2>
              <p className="text-[12px] text-muted">
                Optional · adds discounts & paid-overage detail · read-only
                token stored in the OS keychain only
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="Close PAT guide"
            className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-muted transition hover:bg-white/[0.06] hover:text-ink"
          >
            <Icon name="x" className="h-4 w-4" />
          </button>
        </div>

        <div className="mt-4 inline-flex self-start rounded-lg border border-white/[0.08] bg-white/[0.02] p-0.5">
          {(
            [
              { id: "personal", label: "Personal account" },
              { id: "organization", label: "Organization" },
            ] as const
          ).map((option) => (
            <button
              key={option.id}
              type="button"
              onClick={() => setTab(option.id)}
              className={classNames(
                "rounded-md px-3 py-1 text-[12px] font-medium transition",
                tab === option.id
                  ? "bg-white/[0.12] text-copilot"
                  : "text-muted hover:text-ink",
              )}
            >
              {option.label}
            </button>
          ))}
        </div>

        <div className="mt-4 min-h-0 flex-1 overflow-y-auto rounded-lg border border-white/[0.06] bg-white/[0.015] p-4">
          {tab === "personal" ? (
            <ol className="space-y-3">
              <Step index={1}>
                Click{" "}
                <button
                  type="button"
                  onClick={() =>
                    void openExternal(FINE_GRAINED_TOKEN_URL).catch(() =>
                      window.open(FINE_GRAINED_TOKEN_URL, "_blank"),
                    )
                  }
                  className="inline-flex items-center gap-1 font-medium text-copilot underline decoration-copilot/40 underline-offset-2 hover:text-copilot-soft"
                >
                  Open GitHub Fine-Grained Tokens
                  <Icon name="external" className="h-3 w-3" />
                </button>{" "}
                (or visit{" "}
                <Code>github.com/settings/personal-access-tokens</Code>).
              </Step>
              <Step index={2}>
                Set the <strong>Token name</strong> (e.g.{" "}
                <Code>TokenFlow Billing</Code>), set{" "}
                <strong>Resource owner</strong> to your personal GitHub account,
                and choose an <strong>Expiration</strong>.
              </Step>
              <Step index={3}>
                Under <strong>Repository access</strong>, keep{" "}
                <strong>Public repositories</strong> — no repository access is
                needed.
              </Step>
              <Step index={4}>
                Expand <strong>Account permissions</strong> and set{" "}
                <strong>Plan</strong> to <strong>Read-only</strong>.
              </Step>
              <Step index={5}>
                Click <strong>Generate token</strong>, copy the{" "}
                <Code>github_pat_…</Code> value, and paste it into TokenFlow.
                GitHub shows it only once.
              </Step>
            </ol>
          ) : (
            <ol className="space-y-3">
              <Step index={1}>
                Create the token with your <strong>Organization</strong> as the{" "}
                <strong>Resource owner</strong>.{" "}
                <span className="text-slate-400">
                  Note: if your organization disables Fine-grained PATs, or you
                  are a regular seat member without Org Admin rights, GitHub
                  restricts the billing endpoints — keep using GitHub Sign-In
                  for your seat&apos;s live quota meters instead.
                </span>
              </Step>
              <Step index={2}>
                Under <strong>Organization permissions</strong>, set{" "}
                <strong>Administration</strong> to <strong>Read-only</strong>.
              </Step>
              <Step index={3}>
                If your organization uses <strong>SAML SSO</strong>, authorize
                the token when prompted (token settings →{" "}
                <Code>Configure SSO authorization</Code>).
              </Step>
              <Step index={4}>
                Generate the token, then in TokenFlow set{" "}
                <strong>Billing scope = Organization</strong>, enter your{" "}
                <strong>Organization slug</strong>, and save the PAT.
              </Step>
            </ol>
          )}

          <div className="mt-4 flex items-start gap-2 rounded-xl border border-white/[0.06] bg-white/[0.02] p-3 text-[12px] leading-relaxed text-slate-400">
            <Icon name="shield" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
            <p className="min-w-0">
              The PAT is stored exclusively in your operating system&apos;s
              credential store and is only ever sent to GitHub&apos;s billing
              API for the host it was saved for. TokenFlow never writes it to
              disk or logs.
            </p>
          </div>
        </div>

        <div className="mt-4 flex justify-end">
          <button type="button" onClick={onClose} className="btn-secondary">
            Close
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
