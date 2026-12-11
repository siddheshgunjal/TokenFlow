import { classNames } from "../lib/format";
import type {
  ClaudeSnapshot,
  CodexSnapshot,
  CopilotSnapshot,
} from "../lib/types";
import { Icon } from "./Icons";

export type CodingAgentKey = "claude" | "codex" | "copilot";

interface AgentTab {
  key: CodingAgentKey;
  label: string;
  icon: "claude" | "codex" | "copilot";
  /** Primary used-percent badge, when a quota window is known. */
  pct: number | null;
  /** Warning dot: >= 80% used or an expired/missing sign-in. */
  warn: boolean;
  /** Accent classes for the sliding pill when this tab is active. */
  pillClass: string;
  iconClass?: string;
}

interface CodingAgentTabsProps {
  active: CodingAgentKey;
  onChange: (next: CodingAgentKey) => void;
  /** Any 1–3 of the agents; tabs render for the ones present. */
  claude?: ClaudeSnapshot | null;
  codex?: CodexSnapshot | null;
  copilot?: CopilotSnapshot | null;
}

export function CodingAgentTabs({
  active,
  onChange,
  claude = null,
  codex = null,
  copilot = null,
}: CodingAgentTabsProps) {
  const tabs: AgentTab[] = [];

  if (claude) {
    const claudePrimary = claude.limits.fiveHour ?? claude.limits.sevenDay;
    const claudePct = claudePrimary
      ? Math.round(claudePrimary.usedPercent)
      : null;
    tabs.push({
      key: "claude",
      label: "Claude",
      icon: "claude",
      pct: claudePct,
      warn:
        claude.limits.status === "token_expired" ||
        (claudePct !== null && claudePct >= 80),
      pillClass: "bg-claude/15 ring-1 ring-claude/30",
    });
  }

  if (codex) {
    const codexPrimary =
      codex.limits.windows.find((w) => !w.isAdditional) ??
      codex.limits.windows[0];
    const codexPct = codexPrimary
      ? Math.round(codexPrimary.window.usedPercent)
      : null;
    tabs.push({
      key: "codex",
      label: "Codex",
      icon: "codex",
      pct: codexPct,
      warn:
        codex.limits.status === "token_expired" ||
        (codexPct !== null && codexPct >= 80),
      pillClass: "bg-white/[0.1] ring-1 ring-white/25",
      iconClass: "text-codex",
    });
  }

  if (copilot) {
    const premium = copilot.limits.windows.find(
      (w) => w.id === "premium_interactions" || w.kind === "premium",
    );
    const copilotPct =
      premium && !premium.unlimited
        ? Math.round(premium.window.usedPercent)
        : null;
    tabs.push({
      key: "copilot",
      label: "Copilot",
      icon: "copilot",
      pct: copilotPct,
      warn:
        copilot.limits.status === "token_expired" ||
        (copilotPct !== null && copilotPct >= 80),
      pillClass: "bg-copilot/15 ring-1 ring-copilot/30",
      iconClass: "text-copilot",
    });
  }

  if (tabs.length === 0) return null;

  const count = tabs.length;
  // With 3+ agents the icon+label+percent row no longer fits the narrow
  // dashboard column: keep the sliding pill, but inactive tabs render the
  // icon alone (no percent) and only the active tab keeps its name.
  const compact = count >= 3;
  const activeIndex = Math.max(
    0,
    tabs.findIndex((tab) => tab.key === active),
  );

  return (
    <div
      role="tablist"
      aria-label="Coding agents"
      className={classNames(
        "relative grid shrink-0 rounded-xl border border-white/[0.08] bg-white/[0.025] p-1",
        count >= 3 ? "grid-cols-3" : "grid-cols-2",
      )}
    >
      <span
        aria-hidden="true"
        className={classNames(
          "pointer-events-none absolute inset-y-1 left-1 rounded-lg transition-all duration-200 ease-out",
          tabs[activeIndex].pillClass,
        )}
        style={{
          width: `calc((100% - 8px) / ${count})`,
          transform: `translateX(${activeIndex * 100}%)`,
        }}
      />

      {tabs.map((tab) => {
        const isActive = active === tab.key;
        const showLabel = !compact || isActive;
        return (
          <button
            key={tab.key}
            type="button"
            role="tab"
            aria-selected={isActive}
            aria-label={tab.label}
            title={tab.label}
            onClick={() => onChange(tab.key)}
            className={classNames(
              "relative z-10 flex items-center justify-center gap-2 rounded-lg px-3 py-1.5 text-[12px] font-medium transition-colors duration-200",
              isActive ? "text-ink" : "text-muted hover:text-ink",
            )}
          >
            <span className="relative inline-flex shrink-0">
              <Icon
                name={tab.icon}
                className={classNames("h-5 w-5 shrink-0", tab.iconClass)}
              />
              {compact && tab.warn ? (
                <span className="absolute -right-0.5 -top-0.5 h-1.5 w-1.5 rounded-full bg-warning" />
              ) : null}
            </span>
            {showLabel ? <span className="truncate">{tab.label}</span> : null}
            {!compact && tab.pct !== null ? (
              <span
                className={classNames(
                  "inline-flex shrink-0 items-center gap-1 text-[11px] tabular-nums transition-colors duration-200",
                  tab.warn ? "text-warning" : "text-muted",
                )}
              >
                {tab.warn ? (
                  <span className="h-1.5 w-1.5 rounded-full bg-warning" />
                ) : null}
                {tab.pct}%
              </span>
            ) : null}
          </button>
        );
      })}
    </div>
  );
}
