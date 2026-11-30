import { classNames } from "../lib/format";
import type { ClaudeSnapshot, CodexSnapshot } from "../lib/types";
import { Icon } from "./Icons";

export type CodingAgentKey = "claude" | "codex";

interface CodingAgentTabsProps {
  active: CodingAgentKey;
  onChange: (next: CodingAgentKey) => void;
  claude: ClaudeSnapshot;
  codex: CodexSnapshot;
}

export function CodingAgentTabs({
  active,
  onChange,
  claude,
  codex,
}: CodingAgentTabsProps) {
  const claudePrimary = claude.limits.fiveHour ?? claude.limits.sevenDay;
  const claudePct = claudePrimary ? Math.round(claudePrimary.usedPercent) : null;
  const claudeWarn =
    claude.limits.status === "token_expired" ||
    (claudePct !== null && claudePct >= 80);

  const codexPrimary =
    codex.limits.windows.find((w) => !w.isAdditional) ?? codex.limits.windows[0];
  const codexPct = codexPrimary
    ? Math.round(codexPrimary.window.usedPercent)
    : null;
  const codexWarn =
    codex.limits.status === "token_expired" ||
    (codexPct !== null && codexPct >= 80);

  return (
    <div
      role="tablist"
      aria-label="Coding agents"
      className="grid grid-cols-2 gap-1.5 rounded-xl border border-white/[0.08] bg-white/[0.025] p-1"
    >
      <button
        type="button"
        role="tab"
        aria-selected={active === "claude"}
        onClick={() => onChange("claude")}
        className={classNames(
          "flex items-center justify-between gap-2 rounded-lg px-3 py-1.5 text-[12px] font-medium transition",
          active === "claude"
            ? "bg-claude/15 text-ink ring-1 ring-claude/30"
            : "text-muted hover:bg-white/[0.04] hover:text-ink",
        )}
      >
        <span className="flex min-w-0 items-center gap-2">
          <Icon name="claude" className="h-3.5 w-3.5 shrink-0" />
          <span className="truncate">Claude</span>
        </span>
        {claudePct !== null ? (
          <span
            className={classNames(
              "inline-flex shrink-0 items-center gap-1 text-[11px] tabular-nums",
              claudeWarn ? "text-warning" : "text-muted",
            )}
          >
            {claudeWarn ? (
              <span className="h-1.5 w-1.5 rounded-full bg-warning" />
            ) : null}
            {claudePct}%
          </span>
        ) : claudeWarn ? (
          <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-warning" />
        ) : null}
      </button>

      <button
        type="button"
        role="tab"
        aria-selected={active === "codex"}
        onClick={() => onChange("codex")}
        className={classNames(
          "flex items-center justify-between gap-2 rounded-lg px-3 py-1.5 text-[12px] font-medium transition",
          active === "codex"
            ? "bg-white/[0.1] text-ink ring-1 ring-white/25"
            : "text-muted hover:bg-white/[0.04] hover:text-ink",
        )}
      >
        <span className="flex min-w-0 items-center gap-2">
          <Icon name="codex" className="h-3.5 w-3.5 shrink-0 text-codex" />
          <span className="truncate">Codex</span>
        </span>
        {codexPct !== null ? (
          <span
            className={classNames(
              "inline-flex shrink-0 items-center gap-1 text-[11px] tabular-nums",
              codexWarn ? "text-warning" : "text-muted",
            )}
          >
            {codexWarn ? (
              <span className="h-1.5 w-1.5 rounded-full bg-warning" />
            ) : null}
            {codexPct}%
          </span>
        ) : codexWarn ? (
          <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-warning" />
        ) : null}
      </button>
    </div>
  );
}
