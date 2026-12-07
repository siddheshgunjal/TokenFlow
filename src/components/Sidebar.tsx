import { classNames } from "../lib/format";
import type { ProxyStatus } from "../lib/types";
import { formatEngineLabel } from "./EngineBadge";
import { Icon, type IconName } from "./Icons";
import { Logo, Wordmark } from "./Logo";

export type Page = "dashboard" | "settings";

const NAV_ITEMS: Array<{ id: Page; label: string; icon: IconName }> = [
  { id: "dashboard", label: "Dashboard", icon: "grid" },
  { id: "settings", label: "Settings", icon: "settings" },
];

export function Sidebar({
  page,
  onNavigate,
  proxy,
  settingsDirty = false,
}: {
  page: Page;
  onNavigate: (page: Page) => void;
  proxy: ProxyStatus;
  settingsDirty?: boolean;
}) {
  return (
    <aside className="flex w-[208px] shrink-0 flex-col border-r border-white/[0.06] bg-[#080d16]/70">
      <div className="flex items-center gap-2.5 px-5 pb-6 pt-6">
        <Logo className="h-9 w-9" />
        <div className="min-w-0">
          <Wordmark className="text-base font-semibold tracking-tight text-white" />
        </div>
      </div>

      <nav className="space-y-1 px-3" aria-label="Primary">
        {NAV_ITEMS.map((item) => {
          const active = page === item.id;
          return (
            <button
              key={item.id}
              type="button"
              onClick={() => onNavigate(item.id)}
              className={classNames(
                "nav-item",
                active &&
                  "text-white bg-accent/20 ring-1 ring-inset ring-accent/40",
              )}
              aria-current={active ? "page" : undefined}
            >
              <Icon name={item.icon} className="relative h-4 w-4" />
              <span className="relative">{item.label}</span>
              {settingsDirty && item.id === "settings" ? (
                <span
                  className="relative h-1.5 w-1.5 rounded-full bg-warning"
                  title="Unsaved settings changes"
                />
              ) : null}
              {active ? (
                <Icon
                  name="chevron-right"
                  className="relative ml-auto h-3.5 w-3.5 text-accent/70"
                />
              ) : null}
            </button>
          );
        })}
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
      : proxy.enabledCount === 1 && proxy.runningCount === 1 && runningEngines[0]
        ? `${formatEngineLabel(runningEngines[0].engine)} · ${runningEngines[0].bindAddress}`
        : proxy.enabledCount >= 2 && proxy.runningCount === proxy.enabledCount
          ? runningEngines
              .map((e) => `:${e.bindAddress.split(":").pop() ?? ""}`)
              .join(" · ")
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
        className="mt-1.5 truncate font-mono text-xs text-slate-600"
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
