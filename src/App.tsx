import { AnimatePresence, motion } from "framer-motion";
import {
  Suspense,
  useCallback,
  lazy,
  useEffect,
  useRef,
  useState,
} from "react";

import { Icon } from "./components/Icons";
import { Sidebar } from "./components/Sidebar";
import { isTauri, toggleWidget } from "./lib/api";
import { applyUiFont } from "./lib/font";
import type { Page, SettingsSection } from "./lib/types";
import { useCoreSnapshot } from "./lib/useCoreSnapshot";
import { AboutPage } from "./pages/About";
import { Dashboard } from "./pages/Dashboard";

// Settings is only shown on demand; splitting it out of the dashboard bundle
// keeps the initial render light.
const SettingsPage = lazy(() =>
  import("./pages/Settings").then((module) => ({
    default: module.SettingsPage,
  })),
);

const SECTION_META: Record<
  SettingsSection,
  { label: string; subtitle: string }
> = {
  general: {
    label: "General",
    subtitle: "Appearance, desktop behavior, and local data.",
  },
  "local-ai": {
    label: "Local AI",
    subtitle: "Run local proxies and capture token, cache, and speed metrics.",
  },
  proxy: {
    label: "Proxy",
    subtitle: "Global proxy networking, LAN exposure, and cross-origin policy.",
  },
  "frontier-ai": {
    label: "Frontier AI",
    subtitle: "Connect provider accounts and track subscription usage.",
  },
};

export default function App() {
  const [page, setPage] = useState<Page>("dashboard");
  const [settingsSection, setSettingsSection] =
    useState<SettingsSection>("general");
  const [settingsMenuOpen, setSettingsMenuOpen] = useState(false);
  const [settingsDirty, setSettingsDirty] = useState(false);
  const mainRef = useRef<HTMLElement>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const {
    snapshot,
    error,
    copilotError,
    opencodeError,
    openrouterError,
    refreshing,
    refresh,
    sync,
  } = useCoreSnapshot();

  // The snapshot carries the saved typeface, so the dashboard follows Settings
  // as soon as the rebuilt snapshot arrives.
  const uiFont = snapshot?.uiFont;
  useEffect(() => {
    applyUiFont(uiFont);
  }, [uiFont]);

  const handleNavigate = useCallback(
    (next: Page) => {
      if (page === "settings" && next !== "settings" && settingsDirty) {
        const discard = window.confirm(
          "You have unsaved settings changes. Leave without saving?",
        );
        if (!discard) return;
      }

      if (next !== "settings") {
        setSettingsDirty(false);
        setSettingsMenuOpen(false);
      }
      setPage(next);
    },
    [page, settingsDirty],
  );

  function handleToggleSettingsMenu() {
    setSettingsMenuOpen((open) => !open);
  }

  // Section-aware entry point used by the sidebar submenu and the Dashboard
  // CTAs. The sidebar Settings row itself never navigates.
  const handleNavigateSettings = useCallback((section: SettingsSection) => {
    setSettingsSection(section);
    setPage("settings");
    setSettingsMenuOpen(true);
  }, []);

  // Section navigation is deterministic even when the previous section was
  // scrolled: jump the main pane to the top and move focus to the heading.
  useEffect(() => {
    if (page === "dashboard") return;
    mainRef.current?.scrollTo(0, 0);
    headingRef.current?.focus({ preventScroll: true });
  }, [page, settingsSection]);

  const handleModelsChanged = useCallback(() => {
    void sync();
  }, [sync]);

  async function handleOpenWidget() {
    try {
      await toggleWidget(true);
    } catch (err) {
      console.error("could not open widget", err);
    }
  }

  const proxy = snapshot?.proxy ?? {
    running: false,
    enabledCount: 0,
    runningCount: 0,
    bindAddress: "",
    upstreamUrl: "",
    error: null,
    engines: [],
  };

  return (
    <div className="app-surface flex h-screen overflow-hidden">
      <Sidebar
        page={page}
        settingsSection={settingsSection}
        settingsMenuOpen={settingsMenuOpen}
        onToggleSettingsMenu={handleToggleSettingsMenu}
        onNavigate={handleNavigate}
        onNavigateSettings={handleNavigateSettings}
        proxy={proxy}
        settingsDirty={settingsDirty}
      />

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex flex-wrap items-center justify-between gap-3 border-b border-white/[0.06] px-6 py-4">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h1
                ref={headingRef}
                tabIndex={-1}
                className="text-2xl font-semibold tracking-tight text-white outline-none"
              >
                {page === "dashboard"
                  ? "Usage overview"
                  : page === "settings"
                    ? "Settings"
                    : "About"}
              </h1>
              {page === "settings" ? (
                <span className="rounded-full border border-accent/25 bg-accent/10 px-2 py-0.5 text-[10px] font-medium uppercase tracking-[0.14em] text-accent/80">
                  {SECTION_META[settingsSection].label}
                </span>
              ) : null}
              {page === "settings" && settingsDirty ? (
                <span className="rounded-full border border-warning/25 bg-warning/10 px-2 py-0.5 text-[10px] font-medium uppercase tracking-[0.14em] text-warning/80">
                  Unsaved changes
                </span>
              ) : null}
              {!isTauri ? (
                <span className="border-warning/20 bg-warning/10 text-warning/80">
                  Browser preview
                </span>
              ) : null}
            </div>
            <p className="text-sm text-muted">
              {page === "dashboard"
                ? "Local-first telemetry across local AI and frontier API providers."
                : page === "settings"
                  ? SECTION_META[settingsSection].subtitle
                  : "Version, support, and project links."}
            </p>
          </div>

          <div className="flex items-center gap-2">
            {snapshot ? (
              <span className="mr-1 hidden text-[12px] text-ink sm:inline">
                Updated{" "}
                {new Date(snapshot.generatedAt * 1000).toLocaleTimeString(
                  undefined,
                  {
                    hour: "2-digit",
                    minute: "2-digit",
                  },
                )}
              </span>
            ) : null}
            <button
              type="button"
              onClick={() => void handleOpenWidget()}
              className="btn-secondary"
            >
              <Icon name="monitor" className="h-3.5 w-3.5" />
              Widget
            </button>
            <button
              type="button"
              onClick={() => void refresh()}
              disabled={refreshing}
              className="btn-primary"
            >
              <Icon
                name="refresh"
                className={`h-3.5 w-3.5 ${refreshing ? "animate-spin" : ""}`}
              />
              {refreshing ? "Refreshing…" : "Refresh"}
            </button>
          </div>
        </header>

        <main
          ref={mainRef}
          className="min-h-0 flex-1 overflow-y-auto px-6 py-5"
        >
          {error ? (
            <div className="mb-4 flex flex-wrap items-center gap-3 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3">
              <Icon name="alert" className="h-4 w-4 shrink-0 text-danger" />
              <p className="text-[12px] leading-relaxed text-danger">{error}</p>
              <button
                type="button"
                onClick={() => void refresh()}
                className="btn-secondary border-danger/20 text-danger/80 hover:bg-danger/20"
              >
                Retry
              </button>
            </div>
          ) : null}

          <AnimatePresence mode="wait">
            {page === "dashboard" ? (
              <motion.div
                key="dashboard"
                initial={{ opacity: 0, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -4 }}
                transition={{ duration: 0.2 }}
              >
                {snapshot ? (
                  <Dashboard
                    data={snapshot}
                    onOpenSettings={handleNavigateSettings}
                    onRefresh={refresh}
                    error={error}
                    copilotError={copilotError}
                    opencodeError={opencodeError}
                    openrouterError={openrouterError}
                    refreshing={refreshing}
                    onModelsChanged={handleModelsChanged}
                  />
                ) : (
                  <DashboardSkeleton />
                )}
              </motion.div>
            ) : page === "settings" ? (
              <motion.div
                key="settings"
                initial={{ opacity: 0, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -4 }}
                transition={{ duration: 0.2 }}
              >
                <Suspense fallback={<SettingsSkeleton />}>
                  <SettingsPage
                    section={settingsSection}
                    onSaved={() => void refresh()}
                    onDirtyChange={setSettingsDirty}
                  />
                </Suspense>
              </motion.div>
            ) : (
              <motion.div
                key="about"
                initial={{ opacity: 0, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -4 }}
                transition={{ duration: 0.2 }}
              >
                <AboutPage />
              </motion.div>
            )}
          </AnimatePresence>
        </main>
      </div>
    </div>
  );
}

function DashboardSkeleton() {
  return (
    <div className="animate-pulse space-y-4">
      <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
        {[0, 1, 2, 3].map((index) => (
          <div key={index} className="card h-[112px] p-5">
            <div className="h-2.5 w-24 rounded bg-white/[0.06]" />
            <div className="mt-4 h-6 w-20 rounded bg-white/[0.07]" />
            <div className="mt-3 h-2 w-32 rounded bg-white/[0.04]" />
          </div>
        ))}
      </div>
      <div className="grid gap-4 lg:grid-cols-5">
        <div className="card h-64 lg:col-span-3" />
        <div className="card h-64 lg:col-span-2" />
      </div>

      <div className="card p-5">
        <div className="flex items-center justify-between">
          <div className="h-2.5 w-24 rounded bg-white/[0.06]" />
          <div className="h-2.5 w-24 rounded bg-white/[0.06]" />
        </div>
        <div className="mt-4 grid gap-4 sm:grid-cols-2">
          <div className="rounded-xl border border-white/[0.05] bg-white/[0.02] p-4">
            <div className="h-2.5 w-16 rounded bg-white/[0.06]" />
            <div className="mt-3 h-8 w-24 rounded bg-white/[0.07]" />
            <div className="mt-1 h-2 w-32 rounded bg-white/[0.04]" />
          </div>
          <div className="rounded-xl border border-white/[0.05] bg-white/[0.02] p-4">
            <div className="h-2.5 w-16 rounded bg-white/[0.06]" />
            <div className="mt-3 h-8 w-24 rounded bg-white/[0.07]" />
            <div className="mt-1 h-2 w-32 rounded bg-white/[0.04]" />
          </div>
        </div>
      </div>

      <div className="grid auto-rows-[24rem] gap-4 lg:grid-cols-5">
        <div className="card h-full lg:col-span-3" />
        <div className="card h-full lg:col-span-2" />
      </div>

      <div className="card h-[24rem]" />
    </div>
  );
}

function SettingsSkeleton() {
  return (
    <div className="animate-pulse space-y-4">
      <div className="card h-40 p-5">
        <div className="h-2.5 w-40 rounded bg-white/[0.06]" />
        <div className="mt-4 space-y-3">
          <div className="h-8 w-full rounded bg-white/[0.05]" />
          <div className="h-8 w-full rounded bg-white/[0.05]" />
        </div>
      </div>
      <div className="card h-56 p-5">
        <div className="h-2.5 w-48 rounded bg-white/[0.06]" />
        <div className="mt-4 space-y-3">
          <div className="h-8 w-full rounded bg-white/[0.05]" />
          <div className="h-8 w-full rounded bg-white/[0.05]" />
          <div className="h-8 w-2/3 rounded bg-white/[0.05]" />
        </div>
      </div>
    </div>
  );
}
