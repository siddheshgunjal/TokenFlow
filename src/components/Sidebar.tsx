import { classNames } from "../lib/format";
import type { Page, ProxyStatus, SettingsSection } from "../lib/types";
import { formatEngineLabel } from "./EngineBadge";
import { Icon, type IconName } from "./Icons";
import { Logo, Wordmark } from "./Logo";

const SETTINGS_SECTIONS: Array<{
  id: SettingsSection;
  label: string;
  icon: IconName;
}> = [
  { id: "general", label: "General", icon: "settings" },
  { id: "local-ai", label: "Local AI", icon: "monitor" },
  { id: "frontier-ai", label: "Frontier AI", icon: "sparkles" },
  { id: "proxy", label: "Proxy", icon: "shield" },
];

export function Sidebar({
  page,
  settingsSection,
  settingsMenuOpen,
  onToggleSettingsMenu,
  onNavigate,
  onNavigateSettings,
  proxy,
  settingsDirty = false,
}: {
  page: Page;
  settingsSection: SettingsSection;
  settingsMenuOpen: boolean;
  onToggleSettingsMenu: () => void;
  onNavigate: (page: Page) => void;
  onNavigateSettings: (section: SettingsSection) => void;
  proxy: ProxyStatus;
  settingsDirty?: boolean;
}) {
  const settingsActive = page === "settings";
  return (
    <aside className="flex w-[208px] shrink-0 flex-col border-r border-white/[0.06] bg-[#080d16]/70">
      <div className="flex items-center gap-2.5 px-5 pb-6 pt-6">
        <Logo className="h-9 w-9" />
        <div className="min-w-0">
          <Wordmark className="text-base font-semibold tracking-tight text-white" />
        </div>
      </div>

      <nav className="space-y-1 px-3" aria-label="Primary">
        <button
          type="button"
          onClick={() => onNavigate("dashboard")}
          className={classNames(
            "nav-item",
            page === "dashboard" &&
              "text-white bg-accent/20 ring-1 ring-inset ring-accent/40",
          )}
          aria-current={page === "dashboard" ? "page" : undefined}
        >
          <Icon name="grid" className="relative h-4 w-4" />
          <span className="relative">Dashboard</span>
        </button>

        {/* Settings is expand-only: clicking it toggles the inline submenu and
            never navigates by itself. */}
        <button
          type="button"
          onClick={onToggleSettingsMenu}
          aria-expanded={settingsMenuOpen}
          aria-controls="settings-submenu"
          className={classNames(
            "nav-item",
            settingsActive
              ? "text-white bg-accent/20 ring-1 ring-inset ring-accent/40"
              : settingsMenuOpen
                ? "bg-white/[0.03] text-ink"
                : "",
          )}
        >
          <Icon name="settings" className="relative h-4 w-4" />
          <span className="relative">Settings</span>
          {settingsDirty ? (
            <span
              className="relative h-1.5 w-1.5 rounded-full bg-warning"
              title="Unsaved settings changes"
            />
          ) : null}
          <Icon
            name="chevron-right"
            className={classNames(
              "relative ml-auto h-3.5 w-3.5 text-accent/70 transition-transform duration-200",
              settingsMenuOpen && "rotate-90",
            )}
          />
        </button>

        {settingsMenuOpen ? (
          <div
            id="settings-submenu"
            role="group"
            aria-label="Settings sections"
            className="ml-5 mt-1 space-y-0.5 border-l border-white/[0.06] pl-3"
          >
            {SETTINGS_SECTIONS.map((item) => {
              const active = page === "settings" && settingsSection === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  onClick={() => onNavigateSettings(item.id)}
                  aria-current={active ? "page" : undefined}
                  className={classNames(
                    "flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-[13px] transition-colors",
                    active
                      ? "bg-accent/15 text-white ring-1 ring-inset ring-accent/25"
                      : "text-muted hover:bg-white/[0.04] hover:text-ink",
                  )}
                >
                  <Icon name={item.icon} className="h-3.5 w-3.5 shrink-0" />
                  {item.label}
                </button>
              );
            })}
          </div>
        ) : null}

        <button
          type="button"
          onClick={() => onNavigate("about")}
          className={classNames(
            "nav-item",
            page === "about" &&
              "text-white bg-accent/20 ring-1 ring-inset ring-accent/40",
          )}
          aria-current={page === "about" ? "page" : undefined}
        >
          <Icon name="info" className="relative h-4 w-4" />
          <span className="relative">About</span>
        </button>
      </nav>

      <div className="mt-auto p-3">
        <SidebarProxyCard proxy={proxy} />
      </div>
    </aside>
  );
}

function SidebarProxyCard({ proxy }: { proxy: ProxyStatus }) {
  const runningEngines = proxy.engines.filter((e) => e.enabled && e.running);
  const dotClass =
    proxy.enabledCount === 0
      ? "bg-white/30"
      : proxy.runningCount === proxy.enabledCount
        ? "bg-success shadow-[0_0_8px_rgba(34,197,95,0.7)]"
        : proxy.runningCount > 0
          ? "bg-warning"
          : "bg-danger";

  const label =
    proxy.enabledCount === 0
      ? "Proxy disabled"
      : proxy.enabledCount === 1 && proxy.runningCount === 1
        ? "Proxy online"
        : proxy.enabledCount >= 2 && proxy.runningCount === proxy.enabledCount
          ? `${proxy.runningCount} proxies online`
          : proxy.runningCount > 0
            ? `${proxy.runningCount}/${proxy.enabledCount} proxies online`
            : "Proxy offline";

  const subtext =
    proxy.enabledCount === 0
      ? "Enable in Settings"
      : proxy.enabledCount === 1 &&
          proxy.runningCount === 1 &&
          runningEngines[0]
        ? `${formatEngineLabel(runningEngines[0].engine)} · ${runningEngines[0].bindAddress}`
        : proxy.enabledCount >= 2 && proxy.runningCount === proxy.enabledCount
          ? runningEngines.map((e) => formatEngineLabel(e.engine)).join(" · ")
          : (proxy.error ?? "Starting…");

  const tooltip =
    proxy.error ??
    (runningEngines.length > 0
      ? runningEngines
          .map((e) => `${formatEngineLabel(e.engine)} ${e.bindAddress}`)
          .join(" · ")
      : subtext);

  return (
    <div className="rounded-xl border border-white/[0.06] bg-white/[0.02] p-3">
      <div className="flex items-center gap-2 text-xs uppercase tracking-[0.16em] text-muted">
        <span className={classNames("h-1.5 w-1.5 rounded-full", dotClass)} />
        {label}
      </div>
      <p
        className="mt-1.5 break-words font-mono text-xs leading-relaxed text-slate-600"
        title={tooltip}
      >
        {subtext}
      </p>
      <div className="mt-3 flex items-center gap-1.5 text-xs text-slate-600">
        <Icon name="shield" className="h-3 w-3" />
        Stored on this device
      </div>
    </div>
  );
}
