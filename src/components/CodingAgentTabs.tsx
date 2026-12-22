import {
  classNames,
  limitMeterIsRemaining,
  limitMeterPercent,
} from "../lib/format";
import type {
  AntigravitySnapshot,
  ClaudeSnapshot,
  CodexSnapshot,
  CopilotSnapshot,
  GeminiSnapshot,
  MistralSnapshot,
  OpenCodeSnapshot,
} from "../lib/types";
import { Icon } from "./Icons";

export type CodingAgentKey =
  | "claude"
  | "codex"
  | "copilot"
  | "antigravity"
  | "gemini"
  | "opencode"
  | "mistral";

interface AgentTab {
  key: CodingAgentKey;
  label: string;
  icon:
    | "claude"
    | "codex"
    | "copilot"
    | "antigravity"
    | "gemini"
    | "opencode"
    | "mistral";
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
  /** Any of the seven agents; tabs render for the ones present. */
  claude?: ClaudeSnapshot | null;
  codex?: CodexSnapshot | null;
  copilot?: CopilotSnapshot | null;
  antigravity?: AntigravitySnapshot | null;
  gemini?: GeminiSnapshot | null;
  opencode?: OpenCodeSnapshot | null;
  mistral?: MistralSnapshot | null;
}

/** The seven agent snapshots, without the tab-selection props. */
type AgentSnapshots = Pick<
  CodingAgentTabsProps,
  | "claude"
  | "codex"
  | "copilot"
  | "antigravity"
  | "gemini"
  | "opencode"
  | "mistral"
>;

// Static grid classes so Tailwind can statically extract them; the count of
// rendered tabs decides which one applies.
const GRID_CLASSES: Record<number, string> = {
  1: "grid-cols-1",
  2: "grid-cols-2",
  3: "grid-cols-3",
  4: "grid-cols-4",
  5: "grid-cols-5",
  6: "grid-cols-6",
  7: "grid-cols-7",
};

function buildAgentTabs({
  claude = null,
  codex = null,
  copilot = null,
  antigravity = null,
  gemini = null,
  opencode = null,
  mistral = null,
}: AgentSnapshots): AgentTab[] {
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

  if (antigravity) {
    const primary = antigravity.limits.windows.find((w) => w.showMeter);
    const antigravityPct = primary
      ? Math.round(limitMeterPercent(primary.label, primary.window.usedPercent))
      : null;
    const antigravityRemaining = primary
      ? limitMeterIsRemaining(primary.label)
      : false;
    tabs.push({
      key: "antigravity",
      label: "Antigravity",
      icon: "antigravity",
      pct: antigravityPct,
      warn:
        antigravity.limits.status === "token_expired" ||
        (antigravityPct !== null &&
          (antigravityRemaining ? antigravityPct <= 20 : antigravityPct >= 80)),
      pillClass: "bg-antigravity/15 ring-1 ring-antigravity/30",
      iconClass: "text-antigravity",
    });
  }

  if (gemini) {
    const primary = gemini.limits.windows.find((w) => w.showMeter);
    const geminiPct = primary
      ? Math.round(limitMeterPercent(primary.label, primary.window.usedPercent))
      : null;
    const geminiRemaining = primary
      ? limitMeterIsRemaining(primary.label)
      : false;
    tabs.push({
      key: "gemini",
      label: "Gemini",
      icon: "gemini",
      pct: geminiPct,
      warn:
        gemini.limits.status === "token_expired" ||
        (geminiPct !== null &&
          (geminiRemaining ? geminiPct <= 20 : geminiPct >= 80)),
      pillClass: "bg-gemini/15 ring-1 ring-gemini/30",
      iconClass: "text-gemini",
    });
  }

  if (opencode) {
    const primary = opencode.limits.windows.find((w) => w.showMeter);
    const opencodePct = primary
      ? Math.round(limitMeterPercent(primary.label, primary.window.usedPercent))
      : null;
    tabs.push({
      key: "opencode",
      label: "OpenCode",
      icon: "opencode",
      pct: opencodePct,
      warn:
        opencode.limits.status === "token_expired" ||
        (opencodePct !== null && opencodePct >= 80),
      pillClass: "bg-white/[0.1] ring-1 ring-white/25",
      iconClass: "text-opencode",
    });
  }

  if (mistral) {
    // Primary indicator: the 5h Vibe window, falling back to week then month.
    const primary =
      mistral.limits.windows.find((w) => w.id === "vibe_5h") ??
      mistral.limits.windows.find((w) => w.id === "vibe_week") ??
      mistral.limits.windows.find((w) => w.id === "vibe_month");
    const mistralPct = primary
      ? Math.round(limitMeterPercent(primary.label, primary.window.usedPercent))
      : null;
    // "expired" also matches the `vibe_oidc_expired` marker the backend
    // surfaces through limits.error when the Vibe sign-in token is stale.
    const mistralError = mistral.limits.error?.toLowerCase() ?? "";
    tabs.push({
      key: "mistral",
      label: "Mistral Vibe",
      icon: "mistral",
      pct: mistralPct,
      warn:
        mistral.limits.status === "unauthorized" ||
        (mistral.limits.status === "stale" && mistral.limits.error !== null) ||
        mistralError.includes("expired") ||
        (mistralPct !== null && mistralPct >= 80),
      pillClass: "bg-mistral/15 ring-1 ring-mistral/30",
      iconClass: "text-mistral",
    });
  }

  return tabs;
}

/**
 * Number of agents whose tab carries a warning (>= 80% of the quota used,
 * or an expired/missing sign-in). The dashboard section header uses this so
 * the "need attention" count always matches the tab bar's warning dots.
 */
export function codingAgentWarningCount(props: AgentSnapshots): number {
  return buildAgentTabs(props).filter((tab) => tab.warn).length;
}

export function CodingAgentTabs({
  active,
  onChange,
  claude = null,
  codex = null,
  copilot = null,
  antigravity = null,
  gemini = null,
  opencode = null,
  mistral = null,
}: CodingAgentTabsProps) {
  const tabs = buildAgentTabs({
    claude,
    codex,
    copilot,
    antigravity,
    gemini,
    opencode,
    mistral,
  });

  if (tabs.length === 0) return null;

  const count = tabs.length;
  // With 4+ agents the icon+label+percent row no longer fits the narrow
  // dashboard column: every tab renders the icon alone (names stay available
  // via aria-label/title). At exactly 3 tabs the sliding pill is kept with
  // inactive tabs icon-only and the active tab keeping its name.
  const iconOnly = count > 3;
  const compact = count === 3;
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
        GRID_CLASSES[count] ?? "grid-cols-6",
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
        const showLabel = !iconOnly && (!compact || isActive);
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
            {!iconOnly && !compact && tab.pct !== null ? (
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
