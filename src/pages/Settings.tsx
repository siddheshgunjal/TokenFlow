import {
  useCallback,
  useEffect,
  useState,
  type FormEvent,
  type ReactNode,
} from "react";

import packageJson from "../../package.json";

import { CopilotPatGuideDialog } from "../components/CopilotPatGuideDialog";
import { Icon, type IconName } from "../components/Icons";
import { SelectDropdown } from "../components/SelectDropdown";
import { Logo } from "../components/Logo";
import {
  cancelCopilotDeviceLogin,
  clearUsageData,
  copyText,
  getClaudeStatus,
  getCodexStatus,
  getCopilotDeviceLoginStatus,
  getCopilotStatus,
  getDeepSeekStatus,
  getSettings,
  openExternal,
  retryCopilotKeychain,
  retryDeepSeekKeychain,
  saveCopilotBillingPat,
  saveDeepSeekApiKey,
  saveSettings,
  signOutCopilot,
  startCopilotDeviceLogin,
} from "../lib/api";
import { formatRelative } from "../lib/format";
import { UI_FONT_OPTIONS, uiFontStack } from "../lib/font";
import type {
  ClaudeStatus,
  CodexStatus,
  CopilotDeviceLoginState,
  CopilotStatus,
  DeepSeekStatus,
  EngineProxyStatus,
  Settings,
  SettingsView,
} from "../lib/types";

// About/Support metadata. `package.json` is kept in sync with the root VERSION
// file by `npm run version:sync`, so it is the single source for the version.
const APP_VERSION = packageJson.version;
const WEBSITE_URL = packageJson.homepage;
const REPOSITORY_URL = packageJson.repository.url.replace(/\.git$/, "");
const NEW_ISSUE_URL = `${packageJson.bugs.url}/new?template=bug_report.yml`;

// vLLM launch commands per runtime, following vLLM's official quickstart.
// Each command includes the flags TokenFlow needs for accurate accounting
// (native timings, cache hits, streaming usage) plus tool calling, using the
// hermes parser that matches the Qwen model below.
const VLLM_FLAGS =
  "--enable-prompt-tokens-details --enable-force-include-usage --enable-per-request-metrics --enable-auto-tool-choice --tool-call-parser hermes";
const VLLM_MODEL = "Qwen/Qwen3-0.6B";
const VLLM_LAUNCH_OPTIONS: { id: string; label: string; command: string }[] = [
  {
    id: "uv",
    label: "uv",
    command: `uv run --with vllm vllm serve ${VLLM_MODEL} --port 8000 ${VLLM_FLAGS}`,
  },
  {
    id: "docker-nvidia",
    label: "Docker (NVIDIA)",
    command: `docker run --runtime nvidia --gpus all --ipc=host -p 8000:8000 vllm/vllm-openai:latest --model ${VLLM_MODEL} ${VLLM_FLAGS}`,
  },
  {
    id: "docker-amd",
    label: "Docker (AMD)",
    command: `docker run --group-add=video --cap-add=SYS_PTRACE --security-opt seccomp=unconfined --device /dev/kfd --device /dev/dri --ipc=host -p 8000:8000 vllm/vllm-openai-rocm:latest --model ${VLLM_MODEL} ${VLLM_FLAGS}`,
  },
  {
    id: "docker-intel",
    label: "Docker (Intel)",
    command: `docker run --privileged --device /dev/dri:/dev/dri --network=host --ipc=host vllm/vllm-openai-xpu:latest --model ${VLLM_MODEL} ${VLLM_FLAGS}`,
  },
];

export function SettingsPage({
  onSaved,
  onDirtyChange,
}: {
  onSaved: () => void;
  onDirtyChange?: (dirty: boolean) => void;
}) {
  const [view, setView] = useState<SettingsView | null>(null);
  const [form, setForm] = useState<Settings | null>(null);
  const [baseline, setBaseline] = useState<Settings | null>(null);
  const [deepseek, setDeepseek] = useState<DeepSeekStatus | null>(null);
  const [claudeStatus, setClaudeStatus] = useState<ClaudeStatus | null>(null);
  const [codexStatus, setCodexStatus] = useState<CodexStatus | null>(null);
  const [copilotStatus, setCopilotStatus] = useState<CopilotStatus | null>(
    null,
  );
  const [patInput, setPatInput] = useState("");
  const [savingPat, setSavingPat] = useState(false);
  const [patGuideOpen, setPatGuideOpen] = useState(false);
  const [billingExpanded, setBillingExpanded] = useState(false);
  const [deviceLogin, setDeviceLogin] =
    useState<CopilotDeviceLoginState | null>(null);
  const [deviceStarting, setDeviceStarting] = useState(false);
  const [apiKey, setApiKey] = useState("");
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [savingKey, setSavingKey] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const [vllmLaunch, setVllmLaunch] = useState(VLLM_LAUNCH_OPTIONS[0].id);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);

    try {
      const [settingsView, status, claude, codex, copilot] = await Promise.all([
        getSettings(),
        getDeepSeekStatus(),
        getClaudeStatus(),
        getCodexStatus(),
        getCopilotStatus(),
      ]);
      setView(settingsView);
      setForm(settingsView.settings);
      setBaseline(settingsView.settings);
      setDeepseek(status);
      setClaudeStatus(claude);
      setCodexStatus(codex);
      setCopilotStatus(copilot);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  // The dashboard's "PAT Guide" button flags this so the optional billing
  // panel opens expanded with the guide already visible.
  useEffect(() => {
    try {
      if (window.localStorage.getItem("tokenflow.openPatGuide")) {
        window.localStorage.removeItem("tokenflow.openPatGuide");
        setBillingExpanded(true);
        setPatGuideOpen(true);
      }
    } catch {
      // ignore storage errors
    }
  }, []);

  // Poll the GitHub Device Flow while the user authorizes in the browser. The
  // cadence comes from the prompt's `interval`; each response restarts the
  // timer, so polling only resumes after the previous attempt completes.
  useEffect(() => {
    if (!deviceLogin) return;
    const status = deviceLogin.status;
    if (
      status !== "waiting" &&
      status !== "pending" &&
      status !== "slow_down"
    ) {
      return;
    }
    const intervalMs = Math.max(3, deviceLogin.prompt?.interval ?? 5) * 1000;
    const timer = window.setInterval(() => {
      void getCopilotDeviceLoginStatus()
        .then((state) => {
          setDeviceLogin(state);
          if (state.status === "success") {
            // The core auto-enables quota polling on sign-in; resync every
            // panel so the toggles and chips reflect the new state.
            void (async () => {
              try {
                const [nextView, nextStatus] = await Promise.all([
                  getSettings(),
                  getCopilotStatus(),
                ]);
                setView(nextView);
                setForm(nextView.settings);
                setBaseline(nextView.settings);
                setCopilotStatus(nextStatus);
              } catch (err) {
                setError(String(err));
              }
            })();
          }
        })
        .catch((err) => {
          setDeviceLogin((current) =>
            current
              ? { ...current, status: "error", error: String(err) }
              : current,
          );
        });
    }, intervalMs);
    return () => window.clearInterval(timer);
  }, [deviceLogin]);

  // The form is dirty whenever it differs from the last loaded/saved snapshot.
  // Key order is stable because both sides come from the Rust serializer.
  const isDirty = Boolean(
    form && baseline && JSON.stringify(form) !== JSON.stringify(baseline),
  );

  useEffect(() => {
    onDirtyChange?.(isDirty);
  }, [isDirty, onDirtyChange]);

  // Leaving the page must not leave a stale "unsaved" badge behind.
  useEffect(() => {
    return () => onDirtyChange?.(false);
  }, [onDirtyChange]);

  function patch<K extends keyof Settings>(key: K, value: Settings[K]) {
    setForm((current) =>
      current ? ({ ...current, [key]: value } as Settings) : current,
    );
  }

  function openLink(url: string) {
    void openExternal(url).catch((err) => setError(String(err)));
  }

  async function handleSave(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!form) return;

    setSaving(true);
    setError(null);
    setNotice(null);

    try {
      const next = await saveSettings(form);
      // Compare the saved (normalized) values so a raw duplicate such as a
      // trailing slash on an upstream URL does not claim a proxy restart.
      const proxyFieldsChanged =
        view !== null &&
        (next.settings.ollamaEnabled !== view.settings.ollamaEnabled ||
          next.settings.upstreamUrl !== view.settings.upstreamUrl ||
          next.settings.proxyPort !== view.settings.proxyPort ||
          next.settings.radianceEnabled !== view.settings.radianceEnabled ||
          next.settings.radianceUpstreamUrl !==
            view.settings.radianceUpstreamUrl ||
          next.settings.radianceProxyPort !== view.settings.radianceProxyPort ||
          next.settings.llamacppEnabled !== view.settings.llamacppEnabled ||
          next.settings.llamacppUpstreamUrl !==
            view.settings.llamacppUpstreamUrl ||
          next.settings.llamacppProxyPort !== view.settings.llamacppProxyPort ||
          next.settings.vllmEnabled !== view.settings.vllmEnabled ||
          next.settings.vllmUpstreamUrl !== view.settings.vllmUpstreamUrl ||
          next.settings.vllmProxyPort !== view.settings.vllmProxyPort ||
          next.settings.proxyExposeLan !== view.settings.proxyExposeLan);
      setView(next);
      setForm(next.settings);
      setBaseline(next.settings);
      setClaudeStatus(await getClaudeStatus());
      setCodexStatus(await getCodexStatus());
      setCopilotStatus(await getCopilotStatus());
      setNotice(
        next.proxyError
          ? "Settings saved, but the proxy could not bind with the new configuration. See the proxy error above."
          : next.restartRequired
            ? "Settings saved. The proxy is still applying the new configuration; if it does not update shortly, restart TokenFlow."
            : proxyFieldsChanged
              ? "Settings saved. The proxy restarted with the new configuration."
              : "Settings saved.",
      );
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  }

  function handleDiscard() {
    if (!baseline) return;
    setForm(baseline);
    setNotice(null);
    setError(null);
  }

  async function handleSaveKey() {
    setSavingKey(true);
    setError(null);
    setNotice(null);
    const trimmed = apiKey.trim();

    try {
      const next = await saveDeepSeekApiKey(
        trimmed.length > 0 ? trimmed : null,
      );
      setView(next);
      setApiKey("");
      setNotice(
        next.deepseekKeySource === "environment"
          ? "A key is active from DEEPSEEK_API_KEY. The environment value takes precedence over the OS keychain."
          : trimmed.length > 0
            ? "DeepSeek key saved to the OS keychain. Refreshing the account balance…"
            : "DeepSeek key removed from the OS keychain.",
      );
      setDeepseek(await getDeepSeekStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingKey(false);
    }
  }

  async function handleRemoveKey() {
    setSavingKey(true);
    setError(null);
    setNotice(null);

    try {
      const next = await saveDeepSeekApiKey(null);
      setView(next);
      setNotice(
        next.hasDeepseekApiKey
          ? "The saved key was removed from the OS keychain, but DEEPSEEK_API_KEY is still active."
          : "DeepSeek key removed from the OS keychain.",
      );
      setDeepseek(await getDeepSeekStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingKey(false);
    }
  }

  async function handleRetryKeychain() {
    setSavingKey(true);
    setError(null);
    setNotice(null);

    try {
      const next = await retryDeepSeekKeychain();
      setView(next);
      setNotice(
        next.deepseekKeyError
          ? "The OS keychain is still unavailable."
          : "OS keychain connected.",
      );
      // The core refreshes the balance and pushes a new snapshot; we only
      // need to re-read the status for this panel.
      setDeepseek(await getDeepSeekStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingKey(false);
    }
  }

  async function handleRefreshStatus() {
    try {
      setDeepseek(await getDeepSeekStatus());
    } catch (err) {
      setError(String(err));
    }
  }

  async function handleClear() {
    if (
      !window.confirm(
        "Delete all recorded usage history — local AI requests, provider balance snapshots, and coding agent activity? Settings, API keys, and local transcript files are kept. This cannot be undone.",
      )
    ) {
      return;
    }

    setClearing(true);
    setError(null);
    setNotice(null);
    try {
      const result = await clearUsageData();
      const codingAgentRecords =
        result.claudeTurns +
        result.claudeLimitSamples +
        result.codexTurns +
        result.codexLimitSamples;
      setNotice(
        `Deleted ${result.ollamaLogs} local AI usage rows, ${result.deepseekBalances} balance snapshots, and ${codingAgentRecords} coding agent records.`,
      );
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setClearing(false);
    }
  }

  async function handleCopy(id: string, value: string) {
    const copiedOk = await copyText(value);
    if (copiedOk) {
      setCopied(id);
      window.setTimeout(
        () => setCopied((current) => (current === id ? null : current)),
        1600,
      );
    } else {
      setError("Clipboard access is unavailable in this environment.");
    }
  }

  // ------------------------------------------------------------------
  // GitHub Copilot handlers
  // ------------------------------------------------------------------

  async function handleStartDeviceLogin() {
    setDeviceStarting(true);
    setError(null);
    setNotice(null);
    try {
      const prompt = await startCopilotDeviceLogin(
        form?.copilotEnterpriseHost?.trim() || null,
      );
      setDeviceLogin({
        status: "waiting",
        prompt,
        accountLogin: null,
        error: null,
      });
    } catch (err) {
      setError(String(err));
    } finally {
      setDeviceStarting(false);
    }
  }

  async function handleCancelDeviceLogin() {
    try {
      await cancelCopilotDeviceLogin();
    } catch (err) {
      setError(String(err));
    }
    setDeviceLogin(null);
  }

  async function handleCopyUserCodeAndOpen() {
    const userCode = deviceLogin?.prompt?.userCode;
    const uri = deviceLogin?.prompt?.verificationUri;
    if (!userCode || !uri) return;
    await copyText(userCode);
    openLink(uri);
  }

  async function handleSignOutCopilot() {
    setSavingPat(true);
    setError(null);
    setNotice(null);
    try {
      const next = await signOutCopilot();
      setView(next);
      setCopilotStatus(await getCopilotStatus());
      setDeviceLogin(null);
      setNotice("GitHub sign-in removed from the OS keychain.");
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingPat(false);
    }
  }

  async function handleSavePat() {
    setSavingPat(true);
    setError(null);
    setNotice(null);
    const trimmed = patInput.trim();
    try {
      const next = await saveCopilotBillingPat(
        trimmed.length > 0 ? trimmed : null,
      );
      setView(next);
      setPatInput("");
      setNotice(
        trimmed.length > 0
          ? "Copilot billing PAT saved to the OS keychain. Fetching billing detail…"
          : "Copilot billing PAT removed from the OS keychain.",
      );
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingPat(false);
    }
  }

  async function handleRemovePat() {
    setSavingPat(true);
    setError(null);
    setNotice(null);
    try {
      const next = await saveCopilotBillingPat(null);
      setView(next);
      setPatInput("");
      setNotice("Copilot billing PAT removed from the OS keychain.");
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingPat(false);
    }
  }

  async function handleRetryCopilotKeychain() {
    setSavingPat(true);
    setError(null);
    setNotice(null);
    try {
      const next = await retryCopilotKeychain();
      setView(next);
      setNotice(
        next.copilotKeyError
          ? "The OS keychain is still unavailable."
          : "OS keychain connected.",
      );
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingPat(false);
    }
  }

  async function handleRefreshCopilotStatus() {
    try {
      setCopilotStatus(await getCopilotStatus());
    } catch (err) {
      setError(String(err));
    }
  }

  if (loading) {
    return <SettingsSkeleton />;
  }

  if (!form || !view) {
    return (
      <div className="card flex items-center justify-between gap-3 p-5">
        <p className="text-sm text-slate-400">
          {error ?? "Could not load settings."}
        </p>
        <button
          type="button"
          onClick={() => void load()}
          className="btn-secondary"
        >
          Retry
        </button>
      </div>
    );
  }

  const ollamaBaseUrl = `http://127.0.0.1:${form.proxyPort}`;
  const radianceBaseUrl = `http://127.0.0.1:${form.radianceProxyPort}`;
  const llamacppBaseUrl = `http://127.0.0.1:${form.llamacppProxyPort}`;
  const vllmBaseUrl = `http://127.0.0.1:${form.vllmProxyPort}`;
  const ollamaLive = view.proxy.engines.find((e) => e.engine === "ollama");
  const radianceLive = view.proxy.engines.find((e) => e.engine === "radiance");
  const llamacppLive = view.proxy.engines.find((e) => e.engine === "llamacpp");
  const vllmLive = view.proxy.engines.find((e) => e.engine === "vllm");
  const vllmLaunchOption =
    VLLM_LAUNCH_OPTIONS.find((option) => option.id === vllmLaunch) ??
    VLLM_LAUNCH_OPTIONS[0];

  const keySourceLabel =
    view.deepseekKeySource === "environment"
      ? "DEEPSEEK_API_KEY"
      : view.deepseekKeySource === "keychain"
        ? "OS keychain"
        : view.deepseekKeySource === "legacy"
          ? "SQLite (insecure)"
          : null;

  const keyStorageWarning =
    view.deepseekKeyError ??
    (view.deepseekKeySource === "legacy"
      ? "This key is still stored in plaintext in the local SQLite database. TokenFlow will move it to the OS keychain when the keychain becomes available."
      : null);

  return (
    <div className="mx-auto max-w-5xl space-y-4">
      {notice ? (
        <div className="flex items-start gap-3 rounded-xl border border-success/20 bg-success/10 text-success/80 px-4 py-3">
          {notice}
        </div>
      ) : null}

      {error ? (
        <div className="flex items-start gap-3 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3">
          <Icon name="alert" className="mt-0.5 h-4 w-4 shrink-0 text-danger" />
          <p className="text-xs leading-relaxed text-danger">{error}</p>
        </div>
      ) : null}

      {view.restartRequired ? (
        <div className="flex items-start gap-3 rounded-xl border border-warning/20 bg-warning/10 px-4 py-3">
          <Icon
            name="refresh"
            className="mt-0.5 h-4 w-4 shrink-0 text-warning"
          />
          <p className="text-xs leading-relaxed text-warning">
            The running proxy has not picked up these settings yet. It applies
            them automatically once the current listener drains; if this
            persists, restart TokenFlow.
          </p>
        </div>
      ) : null}

      <form id="settings-form" onSubmit={handleSave} className="space-y-4">
        <Section
          title="Local AI engines"
          description="Drop-in local proxies that forward requests unchanged and capture token, cache, and speed metrics from local inference servers."
          icon="zap"
        >
          <div className="space-y-4">
            {/* Ollama engine card */}
            <div className="rounded-xl border border-white/[0.06] bg-white/[0.02] p-4">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="flex items-start gap-2.5">
                  <span className="mt-0.5 grid h-12 w-12 shrink-0 place-items-center rounded-lg bg-white/[0.07]">
                    <Icon name="ollama" className="h-8 w-8" />
                  </span>
                  <div>
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-medium text-white">
                        Ollama
                      </span>
                      <EngineStatusPill
                        enabled={form.ollamaEnabled}
                        live={ollamaLive}
                      />
                    </div>
                    <p className="mt-0.5 text-xs text-muted">
                      Ollama native (/api/*) and OpenAI-compatible (/v1/*) proxy
                    </p>
                  </div>
                </div>
                <label className="relative inline-flex cursor-pointer items-center">
                  <input
                    type="checkbox"
                    className="peer sr-only"
                    aria-label="Enable Ollama proxy"
                    checked={form.ollamaEnabled}
                    onChange={(event) =>
                      patch("ollamaEnabled", event.target.checked)
                    }
                  />
                  <span className="h-5 w-9 rounded-full bg-white/[0.1] transition-colors peer-checked:bg-accent/80" />
                  <span className="absolute left-0.5 top-0.5 h-4 w-4 rounded-full bg-white transition-transform peer-checked:translate-x-4" />
                </label>
              </div>

              <div className="mt-4 grid gap-4 sm:grid-cols-2">
                <label className="block">
                  <span className="label">Upstream URL</span>
                  <input
                    className="input mt-2"
                    value={form.upstreamUrl}
                    onChange={(event) =>
                      patch("upstreamUrl", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Default: http://127.0.0.1:11434
                  </span>
                </label>

                <label className="block">
                  <span className="label">Proxy port</span>
                  <input
                    type="number"
                    min={1024}
                    max={65535}
                    className="input mt-2"
                    value={form.proxyPort}
                    onChange={(event) =>
                      patch("proxyPort", Number(event.target.value))
                    }
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    {form.ollamaEnabled
                      ? "Binds to 127.0.0.1 by default"
                      : "Enable toggle + Save to start"}
                  </span>
                </label>
              </div>

              {ollamaLive?.error ? (
                <div className="mt-3 flex items-start gap-2 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3">
                  <Icon
                    name="alert"
                    className="mt-0.5 h-4 w-4 shrink-0 text-danger"
                  />
                  <p className="text-xs leading-relaxed text-danger/80">
                    {ollamaLive.error}
                  </p>
                </div>
              ) : null}

              {form.ollamaEnabled ? (
                <div className="mt-4 rounded-xl border border-success/20 bg-success/10 px-4 py-3 text-success/80">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div>
                      <p className="text-xs font-medium text-muted">
                        Point your Ollama client here
                      </p>
                      <p className="mt-0.5 text-[12px] text-muted">
                        Use as your Ollama or OpenAI base URL
                      </p>
                    </div>
                    <button
                      type="button"
                      onClick={() =>
                        void handleCopy("ollama-url", ollamaBaseUrl)
                      }
                      className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                    >
                      <Icon
                        name={copied === "ollama-url" ? "check" : "copy"}
                        className="h-3.5 w-3.5"
                      />
                      {copied === "ollama-url" ? "Copied" : "Copy URL"}
                    </button>
                  </div>
                  <code className="mt-2 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                    {ollamaBaseUrl}
                  </code>
                </div>
              ) : null}
            </div>

            {/* Radiance engine card */}
            <div className="rounded-xl border border-white/[0.06] bg-white/[0.015] p-4">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="flex items-start gap-2.5">
                  <span className="mt-0.5 grid h-12 w-12 shrink-0 place-items-center rounded-lg bg-red-500/10">
                    <Icon name="radiance" className="h-8 w-8" />
                  </span>
                  <div>
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-medium text-white">
                        Radiance
                      </span>
                      <EngineStatusPill
                        enabled={form.radianceEnabled}
                        live={radianceLive}
                      />
                    </div>
                    <p className="mt-0.5 text-xs text-muted">
                      OpenAI, Anthropic (/v1/messages), and llama-server
                      compatible proxy
                    </p>
                  </div>
                </div>
                <label className="relative inline-flex cursor-pointer items-center">
                  <input
                    type="checkbox"
                    className="peer sr-only"
                    aria-label="Enable Radiance proxy"
                    checked={form.radianceEnabled}
                    onChange={(event) =>
                      patch("radianceEnabled", event.target.checked)
                    }
                  />
                  <span className="h-5 w-9 rounded-full bg-white/[0.1] transition-colors peer-checked:bg-accent/80" />
                  <span className="absolute left-0.5 top-0.5 h-4 w-4 rounded-full bg-white transition-transform peer-checked:translate-x-4" />
                </label>
              </div>

              <div className="mt-4 grid gap-4 sm:grid-cols-2">
                <label className="block">
                  <span className="label">Upstream URL</span>
                  <input
                    className="input mt-2"
                    value={form.radianceUpstreamUrl}
                    onChange={(event) =>
                      patch("radianceUpstreamUrl", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Default: http://127.0.0.1:8000
                  </span>
                </label>

                <label className="block">
                  <span className="label">Proxy port</span>
                  <input
                    type="number"
                    min={1024}
                    max={65535}
                    className="input mt-2"
                    value={form.radianceProxyPort}
                    onChange={(event) =>
                      patch("radianceProxyPort", Number(event.target.value))
                    }
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    {form.radianceEnabled
                      ? "Binds to 127.0.0.1 by default"
                      : "Enable toggle + Save to start"}
                  </span>
                </label>
              </div>

              {radianceLive?.error ? (
                <div className="mt-3 flex items-start gap-2 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3">
                  <Icon
                    name="alert"
                    className="mt-0.5 h-4 w-4 shrink-0 text-danger"
                  />
                  <p className="text-xs leading-relaxed text-danger/80">
                    {radianceLive.error}
                  </p>
                </div>
              ) : null}

              {form.radianceEnabled ? (
                <div className="mt-4 space-y-3 rounded-xl border border-success/20 bg-success/10 px-4 py-3 text-success/80">
                  <div>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <p className="text-xs font-medium text-muted">
                        OpenAI SDKs (/v1/chat/completions, /v1/responses)
                      </p>
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopy(
                            "radiance-v1",
                            `${radianceBaseUrl}/v1`,
                          )
                        }
                        className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                      >
                        <Icon
                          name={copied === "radiance-v1" ? "check" : "copy"}
                          className="h-3.5 w-3.5"
                        />
                        {copied === "radiance-v1" ? "Copied" : "Copy /v1"}
                      </button>
                    </div>
                    <code className="mt-1.5 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                      {`${radianceBaseUrl}/v1`}
                    </code>
                  </div>

                  <div>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <p className="text-xs font-medium text-muted">
                        Anthropic (/v1/messages) &amp; llama-server
                        (/completion)
                      </p>
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopy("radiance-root", radianceBaseUrl)
                        }
                        className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                      >
                        <Icon
                          name={copied === "radiance-root" ? "check" : "copy"}
                          className="h-3.5 w-3.5"
                        />
                        {copied === "radiance-root" ? "Copied" : "Copy URL"}
                      </button>
                    </div>
                    <code className="mt-1.5 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                      {radianceBaseUrl}
                    </code>
                  </div>
                </div>
              ) : null}
            </div>

            {/* llama.cpp engine card */}
            <div className="rounded-xl border border-white/[0.06] bg-white/[0.015] p-4">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="flex items-start gap-2.5">
                  <span className="mt-0.5 grid h-12 w-12 shrink-0 place-items-center rounded-lg bg-[#EE6C1E]/10">
                    <Icon name="llamacpp" className="h-8 w-8" />
                  </span>
                  <div>
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-medium text-white">
                        llama.cpp
                      </span>
                      <EngineStatusPill
                        enabled={form.llamacppEnabled}
                        live={llamacppLive}
                      />
                    </div>
                    <p className="mt-0.5 text-xs text-muted">
                      llama-server / llama serve compatible proxy (OpenAI /v1,
                      Anthropic /v1/messages, native /completion)
                    </p>
                  </div>
                </div>
                <label className="relative inline-flex cursor-pointer items-center">
                  <input
                    type="checkbox"
                    className="peer sr-only"
                    aria-label="Enable llama.cpp proxy"
                    checked={form.llamacppEnabled}
                    onChange={(event) =>
                      patch("llamacppEnabled", event.target.checked)
                    }
                  />
                  <span className="h-5 w-9 rounded-full bg-white/[0.1] transition-colors peer-checked:bg-accent/80" />
                  <span className="absolute left-0.5 top-0.5 h-4 w-4 rounded-full bg-white transition-transform peer-checked:translate-x-4" />
                </label>
              </div>

              <div className="mt-4 grid gap-4 sm:grid-cols-2">
                <label className="block">
                  <span className="label">Upstream URL</span>
                  <input
                    className="input mt-2"
                    value={form.llamacppUpstreamUrl}
                    onChange={(event) =>
                      patch("llamacppUpstreamUrl", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Default: http://127.0.0.1:9931 (llama-server / llama serve
                    default port)
                  </span>
                </label>

                <label className="block">
                  <span className="label">Proxy port</span>
                  <input
                    type="number"
                    min={1024}
                    max={65535}
                    className="input mt-2"
                    value={form.llamacppProxyPort}
                    onChange={(event) =>
                      patch("llamacppProxyPort", Number(event.target.value))
                    }
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    {form.llamacppEnabled
                      ? "Binds to 127.0.0.1 by default"
                      : "Enable toggle + Save to start"}
                  </span>
                </label>
              </div>

              {llamacppLive?.error ? (
                <div className="mt-3 flex items-start gap-2 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3">
                  <Icon
                    name="alert"
                    className="mt-0.5 h-4 w-4 shrink-0 text-danger"
                  />
                  <p className="text-xs leading-relaxed text-danger/80">
                    {llamacppLive.error}
                  </p>
                </div>
              ) : null}

              {form.llamacppEnabled ? (
                <div className="mt-4 space-y-3 rounded-xl border border-success/20 bg-success/10 px-4 py-3 text-success/80">
                  <div>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <p className="text-xs font-medium text-muted">
                        OpenAI SDKs (/v1/chat/completions, /v1/responses)
                      </p>
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopy(
                            "llamacpp-v1",
                            `${llamacppBaseUrl}/v1`,
                          )
                        }
                        className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                      >
                        <Icon
                          name={copied === "llamacpp-v1" ? "check" : "copy"}
                          className="h-3.5 w-3.5"
                        />
                        {copied === "llamacpp-v1" ? "Copied" : "Copy /v1"}
                      </button>
                    </div>
                    <code className="mt-1.5 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                      {`${llamacppBaseUrl}/v1`}
                    </code>
                  </div>

                  <div>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <p className="text-xs font-medium text-muted">
                        Native (/completion, /infill) &amp; Anthropic
                        (/v1/messages)
                      </p>
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopy("llamacpp-root", llamacppBaseUrl)
                        }
                        className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                      >
                        <Icon
                          name={copied === "llamacpp-root" ? "check" : "copy"}
                          className="h-3.5 w-3.5"
                        />
                        {copied === "llamacpp-root" ? "Copied" : "Copy URL"}
                      </button>
                    </div>
                    <code className="mt-1.5 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                      {llamacppBaseUrl}
                    </code>
                  </div>
                </div>
              ) : null}
            </div>

            {/* vLLM engine card */}
            <div className="rounded-xl border border-white/[0.06] bg-white/[0.015] p-4">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="flex items-start gap-2.5">
                  <span className="mt-0.5 grid h-12 w-12 shrink-0 place-items-center rounded-lg bg-[#FDB515]/10">
                    <Icon name="vllm" className="h-8 w-8" />
                  </span>
                  <div>
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-medium text-white">
                        vLLM
                      </span>
                      <EngineStatusPill
                        enabled={form.vllmEnabled}
                        live={vllmLive}
                      />
                    </div>
                    <p className="mt-0.5 text-xs text-muted">
                      OpenAI-compatible proxy (/v1/chat/completions,
                      /v1/completions, /v1/responses, /v1/embeddings)
                    </p>
                  </div>
                </div>
                <label className="relative inline-flex cursor-pointer items-center">
                  <input
                    type="checkbox"
                    className="peer sr-only"
                    aria-label="Enable vLLM proxy"
                    checked={form.vllmEnabled}
                    onChange={(event) =>
                      patch("vllmEnabled", event.target.checked)
                    }
                  />
                  <span className="h-5 w-9 rounded-full bg-white/[0.1] transition-colors peer-checked:bg-accent/80" />
                  <span className="absolute left-0.5 top-0.5 h-4 w-4 rounded-full bg-white transition-transform peer-checked:translate-x-4" />
                </label>
              </div>

              <div className="mt-4 grid gap-4 sm:grid-cols-2">
                <label className="block">
                  <span className="label">Upstream URL</span>
                  <input
                    className="input mt-2"
                    value={form.vllmUpstreamUrl}
                    onChange={(event) =>
                      patch("vllmUpstreamUrl", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Default: http://127.0.0.1:8000
                  </span>
                </label>

                <label className="block">
                  <span className="label">Proxy port</span>
                  <input
                    type="number"
                    min={1024}
                    max={65535}
                    className="input mt-2"
                    value={form.vllmProxyPort}
                    onChange={(event) =>
                      patch("vllmProxyPort", Number(event.target.value))
                    }
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    {form.vllmEnabled
                      ? "Binds to 127.0.0.1 by default"
                      : "Enable toggle + Save to start"}
                  </span>
                </label>
              </div>

              {vllmLive?.error ? (
                <div className="mt-3 flex items-start gap-2 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3">
                  <Icon
                    name="alert"
                    className="mt-0.5 h-4 w-4 shrink-0 text-danger"
                  />
                  <p className="text-xs leading-relaxed text-danger/80">
                    {vllmLive.error}
                  </p>
                </div>
              ) : null}

              {/* Mandatory accuracy notice */}
              <div className="mt-4 flex items-start gap-2 rounded-xl border border-warning/20 bg-warning/10 px-4 py-3">
                <Icon
                  name="alert"
                  className="mt-0.5 h-4 w-4 shrink-0 text-warning"
                />
                <p className="text-xs leading-relaxed text-warning/80">
                  To capture speed metric run vLLM with below flags, else
                  TokenFlow falls back to estimated speeds and reports 0 cached
                  tokens.
                </p>
              </div>

              {/* Launch command: pick a runtime, then copy */}
              <div className="mt-3">
                <p className="text-xs font-medium text-muted">Launch command</p>
                <div className="mt-2 flex flex-wrap items-center gap-2">
                  <div className="w-1/2 min-w-0">
                    <SelectDropdown
                      value={vllmLaunch}
                      onChange={(value) => setVllmLaunch(value)}
                      ariaLabel="vLLM launch method"
                      variant="input"
                      groups={[
                        {
                          label: "",
                          options: VLLM_LAUNCH_OPTIONS.map((option) => ({
                            value: option.id,
                            label: option.label,
                          })),
                        },
                      ]}
                    />
                  </div>
                  <button
                    type="button"
                    onClick={() =>
                      void handleCopy("vllm-launch", vllmLaunchOption.command)
                    }
                    className="btn-secondary ml-auto border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                  >
                    <Icon
                      name={copied === "vllm-launch" ? "check" : "copy"}
                      className="h-3.5 w-3.5"
                    />
                    {copied === "vllm-launch" ? "Copied" : "Copy command"}
                  </button>
                </div>
                <pre className="mt-2 whitespace-pre-wrap break-words rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-[11px] leading-relaxed text-muted">
                  {vllmLaunchOption.command}
                </pre>
                <p className="mt-1.5 text-[11px] text-slate-600">
                  Commands assume vLLM's default port 8000. If you change
                  --port/-p, update the Upstream URL above to match.
                </p>
              </div>

              {form.vllmEnabled ? (
                <div className="mt-4 space-y-3 rounded-xl border border-success/20 bg-success/10 px-4 py-3 text-success/80">
                  <div>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <p className="text-xs font-medium text-muted">
                        OpenAI SDKs (/v1/chat/completions, /v1/responses)
                      </p>
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopy("vllm-v1", `${vllmBaseUrl}/v1`)
                        }
                        className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                      >
                        <Icon
                          name={copied === "vllm-v1" ? "check" : "copy"}
                          className="h-3.5 w-3.5"
                        />
                        {copied === "vllm-v1" ? "Copied" : "Copy /v1"}
                      </button>
                    </div>
                    <code className="mt-1.5 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                      {`${vllmBaseUrl}/v1`}
                    </code>
                  </div>

                  <div>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <p className="text-xs font-medium text-muted">
                        Root URL (/health, /metrics, native vLLM paths)
                      </p>
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopy("vllm-root", vllmBaseUrl)
                        }
                        className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                      >
                        <Icon
                          name={copied === "vllm-root" ? "check" : "copy"}
                          className="h-3.5 w-3.5"
                        />
                        {copied === "vllm-root" ? "Copied" : "Copy URL"}
                      </button>
                    </div>
                    <code className="mt-1.5 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                      {vllmBaseUrl}
                    </code>
                  </div>
                </div>
              ) : null}
            </div>

            <div className="border-t border-white/[0.06] pt-4">
              <Toggle
                label="Allow local network (LAN) access"
                description="Bind enabled local engine proxies to 0.0.0.0 so other devices on your local network can reach them. Use only on trusted networks."
                checked={form.proxyExposeLan}
                onChange={(value) => patch("proxyExposeLan", value)}
              />
              {form.proxyExposeLan ? (
                <div className="mt-3 flex items-start gap-2 rounded-xl border border-warning/20 bg-warning/10 px-4 py-3">
                  <Icon
                    name="alert"
                    className="mt-0.5 h-4 w-4 shrink-0 text-warning"
                  />
                  <p className="text-xs leading-relaxed text-warning/80">
                    Other devices on your LAN can now reach enabled engine
                    proxies (
                    {[
                      form.ollamaEnabled ? `Ollama :${form.proxyPort}` : null,
                      form.radianceEnabled
                        ? `Radiance :${form.radianceProxyPort}`
                        : null,
                      form.llamacppEnabled
                        ? `llama.cpp :${form.llamacppProxyPort}`
                        : null,
                      form.vllmEnabled ? `vLLM :${form.vllmProxyPort}` : null,
                    ]
                      .filter(Boolean)
                      .join(", ") || "none enabled"}
                    ). Use only on trusted networks.
                  </p>
                </div>
              ) : null}
            </div>
          </div>
        </Section>

        <Section
          title="DeepSeek"
          description="TokenFlow polls the official balance endpoint. The key is only sent to the configured DeepSeek API origin."
          icon="deepseek"
          iconTileClassName="bg-[#4D6BFE]/10 ring-[#4D6BFE]/20"
          action={
            <button
              type="button"
              onClick={() => void handleRefreshStatus()}
              className="btn-ghost"
            >
              <Icon name="refresh" className="h-3.5 w-3.5" />
              Refresh status
            </button>
          }
        >
          <div className="flex flex-wrap items-center gap-2">
            <span className="chip">
              <Icon name="key" className="h-3 w-3" />
              {view.hasDeepseekApiKey ? "Key configured" : "No API key"}
            </span>
            {keySourceLabel ? (
              <span className="chip">{keySourceLabel}</span>
            ) : null}
            {deepseek?.lastSuccessAt ? (
              <span className="chip">
                Last synced {formatRelative(deepseek.lastSuccessAt)}
              </span>
            ) : null}
          </div>

          {view.deepseekKeySource === "environment" ? (
            <div className="mt-3 rounded-xl border border-warning/15 bg-warning/5 px-3.5 py-2.5 text-[12px] leading-relaxed text-muted">
              A key from the <code className="font-mono">DEEPSEEK_API_KEY</code>{" "}
              environment variable is active and takes precedence over any key
              saved here.
            </div>
          ) : null}

          {keyStorageWarning ? (
            <div className="mt-3 rounded-xl border border-warning/15 bg-warning/5 px-3.5 py-2.5">
              <div className="flex flex-wrap items-start justify-between gap-2">
                <p className="max-w-3xl text-[12px] leading-relaxed text-warning">
                  {keyStorageWarning}
                </p>
                <button
                  type="button"
                  onClick={() => void handleRetryKeychain()}
                  disabled={savingKey}
                  className="btn-ghost shrink-0 text-muted"
                >
                  <Icon name="refresh" className="h-3.5 w-3.5" />
                  Retry keychain
                </button>
              </div>
            </div>
          ) : null}

          <div className="mt-4 grid gap-4 sm:grid-cols-[1fr_auto] sm:items-end">
            <label className="block">
              <span className="label">API key</span>
              <input
                type="password"
                className="input mt-2"
                value={apiKey}
                onChange={(event) => setApiKey(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    void handleSaveKey();
                  }
                }}
                placeholder={
                  view.hasDeepseekApiKey ? "•••••••• (saved)" : "sk-…"
                }
                autoComplete="off"
                spellCheck={false}
              />
            </label>
            <div className="flex gap-2">
              <button
                type="button"
                onClick={() => void handleSaveKey()}
                disabled={savingKey}
                className="btn-primary"
              >
                {savingKey ? "Saving…" : "Save key"}
              </button>
              <button
                type="button"
                onClick={() => void handleRemoveKey()}
                disabled={savingKey || !view.hasDeepseekApiKey}
                className="btn-secondary"
              >
                Remove
              </button>
            </div>
          </div>

          <p className="mt-2 text-[11px] leading-relaxed text-slate-600">
            Saved keys are stored in your operating system&apos;s credential
            store. Set{" "}
            <code className="font-mono text-slate-500">DEEPSEEK_API_KEY</code>{" "}
            instead to keep the key out of persistent storage entirely.
          </p>

          {deepseek?.lastError ? (
            <div className="mb-4 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3">
              <p className="text-[12px] leading-relaxed text-warning">
                Last error: {deepseek.lastError}
              </p>
            </div>
          ) : null}

          <div className="mt-4 grid gap-4 sm:grid-cols-2">
            <label className="block">
              <span className="label">Polling interval (seconds)</span>
              <input
                type="number"
                min={60}
                max={86400}
                className="input mt-2"
                value={form.deepseekPollIntervalSecs}
                onChange={(event) =>
                  patch("deepseekPollIntervalSecs", Number(event.target.value))
                }
              />
              <span className="mt-1.5 block text-[11px] text-slate-600">
                60–86400. The default of 900 respects API rate limits.
              </span>
            </label>

            <label className="block">
              <span className="label">DeepSeek base URL</span>
              <input
                className="input mt-2"
                value={form.deepseekBaseUrl}
                onChange={(event) =>
                  patch("deepseekBaseUrl", event.target.value)
                }
                spellCheck={false}
              />
              <span className="mt-1.5 block text-[11px] text-slate-600">
                HTTPS is required except for localhost testing.
              </span>
            </label>
          </div>

          <button
            type="button"
            onClick={() => {
              void openExternal("https://platform.deepseek.com/api_keys").catch(
                (err) => setError(String(err)),
              );
            }}
            className="mt-4 inline-flex items-center gap-1.5 text-xs text-muted transition-colors hover:text-muted"
          >
            Open DeepSeek API keys
            <Icon name="external" className="h-3 w-3" />
          </button>
        </Section>

        <Section
          title="Claude"
          description="Read local Claude transcripts and optionally check your subscription usage limits."
          icon="claude"
          iconTileClassName="bg-claude/10 ring-claude/20"
          action={
            <button
              type="button"
              onClick={() => {
                void getClaudeStatus()
                  .then(setClaudeStatus)
                  .catch((err) => setError(String(err)));
              }}
              className="btn-ghost"
            >
              <Icon name="refresh" className="h-3.5 w-3.5" />
              Check status
            </button>
          }
        >
          <div className="mb-4 flex flex-wrap items-center gap-2">
            <span className="chip">
              Detected: {view.claudeDetected ? "Yes" : "No"}
            </span>
            {claudeStatus?.plan ? (
              <span className="chip">Plan: {claudeStatus.plan}</span>
            ) : null}
            <span className="chip">
              Limits: {claudeStatus?.status ?? "not_configured"}
            </span>
            {claudeStatus?.lastSuccessAt ? (
              <span className="chip">
                Last check: {formatRelative(claudeStatus.lastSuccessAt)}
              </span>
            ) : null}
          </div>

          {claudeStatus?.lastError ? (
            <div className="mb-4 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3 text-[12px] text-warning">
              Error: {claudeStatus.lastError}
            </div>
          ) : null}

          <div className="divide-y divide-white/[0.05]">
            <Toggle
              label="Track Claude usage"
              description="Read local JSONL transcripts under your Claude config directory."
              checked={form.claudeEnabled}
              onChange={(value) => patch("claudeEnabled", value)}
            />
            <Toggle
              label="Use Claude Code sign-in for exact limits"
              description="Read Claude Code's existing sign-in token for accurate current usage. Turn this off to rely on estimates based on local transcripts."
              checked={form.claudeLimitsEnabled}
              onChange={(value) => patch("claudeLimitsEnabled", value)}
            />
          </div>

          <div className="mt-4 grid gap-4 sm:grid-cols-2">
            <label className="block sm:col-span-2">
              <span className="label">Claude config directory</span>
              <input
                className="input mt-2"
                value={form.claudeConfigDir}
                placeholder={view.claudeConfigDirResolved ?? "~/.claude"}
                onChange={(event) =>
                  patch("claudeConfigDir", event.target.value)
                }
                spellCheck={false}
              />
              <span className="mt-1.5 block text-[11px] text-slate-600">
                Leave empty to use ~/.claude (or CLAUDE_CONFIG_DIR).
              </span>
            </label>

            <label className="block">
              <span className="label">Limit check interval</span>
              <input
                type="number"
                min={60}
                max={3600}
                className="input mt-2"
                value={form.claudePollIntervalSecs}
                onChange={(event) =>
                  patch("claudePollIntervalSecs", Number(event.target.value))
                }
              />
              <span className="mt-1.5 block text-[11px] text-slate-600">
                Seconds between checks (60–3600). Default is 300.
              </span>
            </label>

            <div className="block">
              <span className="label">Plan</span>
              <div className="mt-2">
                <SelectDropdown
                  value={form.claudePlanPreset}
                  onChange={(value) => patch("claudePlanPreset", value)}
                  ariaLabel="Claude plan"
                  variant="input"
                  groups={[
                    {
                      label: "",
                      options: [
                        { value: "auto", label: "Auto" },
                        { value: "pro", label: "Pro" },
                        { value: "max", label: "Max" },
                        { value: "max20x", label: "Max 20x" },
                        { value: "custom", label: "Custom" },
                        { value: "none", label: "None" },
                      ],
                    },
                  ]}
                />
              </div>
            </div>

            <label className="block">
              <span className="label">Session token budget</span>
              <input
                type="number"
                min={1}
                placeholder="Optional"
                className="input mt-2"
                value={form.claudeSessionTokenCap ?? ""}
                onChange={(event) => {
                  const raw = event.target.value.trim();
                  patch("claudeSessionTokenCap", raw ? Number(raw) : null);
                }}
              />
            </label>

            <label className="block">
              <span className="label">Weekly token budget</span>
              <input
                type="number"
                min={1}
                placeholder="Optional"
                className="input mt-2"
                value={form.claudeWeeklyTokenCap ?? ""}
                onChange={(event) => {
                  const raw = event.target.value.trim();
                  patch("claudeWeeklyTokenCap", raw ? Number(raw) : null);
                }}
              />
            </label>
          </div>
          <p className="mt-2 text-[11px] text-slate-600">
            Optional. Used only when exact limits are unavailable.
          </p>
        </Section>

        <Section
          title="Codex"
          description="Read local plain-JSONL Codex rollout transcripts and optionally check your subscription usage limits."
          icon="codex"
          iconTileClassName="bg-white/[0.07] text-codex ring-white/[0.16]"
          action={
            <button
              type="button"
              onClick={() => {
                void getCodexStatus()
                  .then(setCodexStatus)
                  .catch((err) => setError(String(err)));
              }}
              className="btn-ghost"
            >
              <Icon name="refresh" className="h-3.5 w-3.5" />
              Check status
            </button>
          }
        >
          <div className="mb-4 flex flex-wrap gap-2">
            <span className="chip">
              Detected: {view.codexDetected ? "Yes" : "No"}
            </span>
            {codexStatus?.plan ? (
              <span className="chip">Plan: {codexStatus.plan}</span>
            ) : null}
            <span className="chip">
              Limits: {codexStatus?.status ?? "not_configured"}
            </span>
            {codexStatus?.resetCredits &&
            codexStatus.resetCredits.availableCount > 0 ? (
              <span className="chip">
                Reset credits: {codexStatus.resetCredits.availableCount}
              </span>
            ) : null}
            {codexStatus?.lastSuccessAt ? (
              <span className="chip">
                Last check: {formatRelative(codexStatus.lastSuccessAt)}
              </span>
            ) : null}
          </div>

          {codexStatus?.lastError ? (
            <div className="mb-4 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3 text-[12px] text-warning">
              Error: {codexStatus.lastError}
            </div>
          ) : null}

          <div className="divide-y divide-white/[0.05]">
            <Toggle
              label="Track Codex usage"
              description="Read local plain-JSONL rollout transcripts under your Codex directory. Recorded history is kept even after sessions are archived."
              checked={form.codexEnabled}
              onChange={(value) => patch("codexEnabled", value)}
            />
            <Toggle
              label="Use Codex sign-in for exact limits"
              description="Read Codex's existing sign-in token from auth.json to check current usage windows, additional quota pools, and reset credits."
              checked={form.codexLimitsEnabled}
              onChange={(value) => patch("codexLimitsEnabled", value)}
            />
          </div>

          <div className="mt-4 grid gap-4 sm:grid-cols-2">
            <label className="block sm:col-span-2">
              <span className="label">Codex directory</span>
              <input
                className="input mt-2"
                value={form.codexConfigDir}
                placeholder={view.codexConfigDirResolved ?? "~/.codex"}
                onChange={(event) =>
                  patch("codexConfigDir", event.target.value)
                }
              />
              <span className="mt-1.5 block text-[11px] text-slate-600">
                Leave empty to use ~/.codex (or CODEX_HOME).
              </span>
            </label>

            <label className="block">
              <span className="label">Limit check interval</span>
              <input
                type="number"
                min={60}
                max={3600}
                className="input mt-2"
                value={form.codexPollIntervalSecs}
                onChange={(event) =>
                  patch("codexPollIntervalSecs", Number(event.target.value))
                }
              />
              <span className="mt-1.5 block text-[11px] text-slate-600">
                Seconds between checks (60–3600).
              </span>
            </label>

            <label className="block">
              <span className="label">Plan</span>
              <div className="mt-2">
                <SelectDropdown
                  value={form.codexPlanPreset}
                  onChange={(value) => patch("codexPlanPreset", value)}
                  ariaLabel="Codex plan"
                  variant="input"
                  groups={[
                    {
                      label: "",
                      options: [
                        { value: "auto", label: "Auto" },
                        { value: "plus", label: "Plus" },
                        { value: "pro100", label: "Pro 100" },
                        { value: "pro200", label: "Pro 200" },
                        { value: "pro500", label: "Pro 500" },
                        { value: "team", label: "Team" },
                        { value: "custom", label: "Custom" },
                        { value: "none", label: "None" },
                      ],
                    },
                  ]}
                />
              </div>
              <span className="mt-1.5 block text-[11px] text-slate-600">
                Used for estimated budgets when exact limits are off.
              </span>
            </label>

            <label className="block">
              <span className="label">Session token budget</span>
              <input
                type="number"
                min={1}
                placeholder="Optional"
                className="input mt-2"
                value={form.codexSessionTokenCap ?? ""}
                onChange={(event) => {
                  const raw = event.target.value.trim();
                  patch("codexSessionTokenCap", raw ? Number(raw) : null);
                }}
              />
            </label>

            <label className="block">
              <span className="label">Weekly token budget</span>
              <input
                type="number"
                min={1}
                placeholder="Optional"
                className="input mt-2"
                value={form.codexWeeklyTokenCap ?? ""}
                onChange={(event) => {
                  const raw = event.target.value.trim();
                  patch("codexWeeklyTokenCap", raw ? Number(raw) : null);
                }}
              />
            </label>
          </div>
          <p className="mt-2 text-[11px] text-slate-600">
            Optional. Used only when exact limits are unavailable.
          </p>
        </Section>

        <Section
          title="GitHub Copilot"
          description="Track Copilot usage from VS Code-family editors and the Copilot CLI/Desktop, and optionally poll live quota limits."
          icon="copilot"
          iconTileClassName="bg-copilot/10 text-copilot ring-copilot/25"
          action={
            <button
              type="button"
              onClick={() => void handleRefreshCopilotStatus()}
              className="btn-ghost"
            >
              <Icon name="refresh" className="h-3.5 w-3.5" />
              Check status
            </button>
          }
        >
          <div className="mb-1 flex flex-wrap items-center gap-2">
            <span className="chip">
              Detected: {copilotStatus?.detected ? "Yes" : "No"}
            </span>
            {copilotStatus?.ideSourcesFound &&
            copilotStatus.ideSourcesFound.length > 0 ? (
              <span className="chip">
                IDEs: {copilotStatus.ideSourcesFound.join(", ")}
              </span>
            ) : null}
            <span className="chip">
              CLI: {copilotStatus?.cliFound ? "Detected" : "Not found"}
            </span>
            {copilotStatus?.plan ? (
              <span className="chip">Plan: {copilotStatus.plan}</span>
            ) : null}
            <span className="chip">
              Limits: {copilotStatus?.limitsStatus ?? "not_configured"}
            </span>
            {copilotStatus?.lastSuccessAt ? (
              <span className="chip">
                Last check: {formatRelative(copilotStatus.lastSuccessAt)}
              </span>
            ) : null}
          </div>

          {copilotStatus?.lastError ? (
            <div className="mb-4 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3 text-[12px] text-warning">
              Error: {copilotStatus.lastError}
            </div>
          ) : null}

          {view.copilotKeyError ? (
            <div className="mt-3 rounded-xl border border-warning/15 bg-warning/5 px-3.5 py-2.5">
              <div className="flex flex-wrap items-start justify-between gap-2">
                <p className="max-w-3xl text-[12px] leading-relaxed text-warning">
                  {view.copilotKeyError}
                </p>
                <button
                  type="button"
                  onClick={() => void handleRetryCopilotKeychain()}
                  disabled={savingPat}
                  className="btn-ghost shrink-0 text-muted"
                >
                  <Icon name="refresh" className="h-3.5 w-3.5" />
                  Retry keychain
                </button>
              </div>
            </div>
          ) : null}

          <CopilotSubPanel
            title="Local usage tracking"
            description="Parse Copilot chat transcripts from local stores only. Nothing is uploaded anywhere."
          >
            <div className="divide-y divide-white/[0.05]">
              <Toggle
                label="Track GitHub Copilot local usage"
                description="Read VS Code chat transcripts and the ~/.copilot CLI and Desktop stores to chart token usage, cache hit rate, and API value."
                checked={form.copilotEnabled}
                onChange={(value) => patch("copilotEnabled", value)}
              />
              <Toggle
                label="Scan VS Code family chat sessions"
                description="Code, Code - Insiders, and VSCodium chat session databases."
                checked={form.copilotScanVscode}
                onChange={(value) => patch("copilotScanVscode", value)}
              />
            </div>

            <div className="mt-4 grid gap-4 sm:grid-cols-2">
              <label className="block">
                <span className="label">Copilot CLI directory</span>
                <input
                  className="input mt-2"
                  value={form.copilotConfigDir}
                  placeholder={copilotStatus?.resolvedConfigDir ?? "~/.copilot"}
                  onChange={(event) =>
                    patch("copilotConfigDir", event.target.value)
                  }
                  spellCheck={false}
                />
                <span className="mt-1.5 block text-[11px] text-slate-600">
                  Leave empty to use ~/.copilot (CLI & Desktop stores).
                </span>
              </label>

              <label className="block">
                <span className="label">OpenTelemetry JSONL directory</span>
                <input
                  className="input mt-2"
                  value={form.copilotOtelDir}
                  placeholder={
                    copilotStatus?.resolvedOtelDir ?? "~/.copilot/otel"
                  }
                  onChange={(event) =>
                    patch("copilotOtelDir", event.target.value)
                  }
                  spellCheck={false}
                />
                <span className="mt-1.5 block text-[11px] text-slate-600">
                  Optional. Used when Copilot OTel exports are enabled.
                </span>
              </label>
            </div>
          </CopilotSubPanel>

          <CopilotSubPanel
            title="Plan, reset date & quota meters (GitHub Sign-In)"
            description="Network quota tracking for premium requests and chat windows."
          >
            <div className="rounded-xl border border-copilot/20 bg-copilot/[0.05] px-3.5 py-2.5 text-[12px] leading-relaxed text-slate-300">
              <strong className="font-semibold text-copilot">
                What this unlocks:
              </strong>{" "}
              Plan tier (<code className="font-mono">Pro</code>,{" "}
              <code className="font-mono">Pro+</code>,{" "}
              <code className="font-mono">Business</code>,{" "}
              <code className="font-mono">Enterprise</code>), quota reset date,
              and live Premium Request / Chat limit meters — works for both
              Personal and Enterprise accounts.
            </div>

            <div className="mt-2 divide-y divide-white/[0.05]">
              <Toggle
                label="Enable Copilot quota limit tracking"
                description="Poll GitHub's internal Copilot endpoint for live premium-request and chat quota windows. Auto-enabled when you sign in with GitHub below."
                checked={form.copilotLimitsEnabled}
                onChange={(value) => patch("copilotLimitsEnabled", value)}
              />
            </div>

            <div className="mt-4 grid gap-4 sm:grid-cols-2">
              <label className="block">
                <span className="label">GitHub host</span>
                <input
                  className="input mt-2"
                  value={form.copilotEnterpriseHost}
                  placeholder="github.com"
                  onChange={(event) =>
                    patch("copilotEnterpriseHost", event.target.value)
                  }
                  spellCheck={false}
                />
                <span className="mt-1.5 block text-[11px] text-slate-600">
                  Leave empty for github.com; set your company host (e.g.
                  company.ghe.com) for GitHub Enterprise.
                </span>
              </label>

              <label className="block">
                <span className="label">Quota check interval</span>
                <input
                  type="number"
                  min={60}
                  max={3600}
                  className="input mt-2"
                  value={form.copilotPollIntervalSecs}
                  onChange={(event) =>
                    patch("copilotPollIntervalSecs", Number(event.target.value))
                  }
                />
                <span className="mt-1.5 block text-[11px] text-slate-600">
                  Seconds between checks (60–3600).
                </span>
              </label>
            </div>

            <div className="mt-4 rounded-xl border border-white/[0.06] bg-white/[0.02] p-4">
              {(() => {
                const authSource = copilotStatus?.authSource ?? "none";
                const accountLabel = copilotStatus?.accountLogin
                  ? `@${copilotStatus.accountLogin}`
                  : null;
                const deviceFlowActive =
                  deviceLogin !== null &&
                  (deviceLogin.status === "waiting" ||
                    deviceLogin.status === "pending" ||
                    deviceLogin.status === "slow_down");
                // Mirror the backend's `classify_error_status` so an
                // auto-detected credential that GitHub rejects re-surfaces
                // the sign-in button (otherwise the user could never recover).
                const lastError = (
                  copilotStatus?.lastError ?? ""
                ).toLowerCase();
                const detectedCredentialLooksAuthBroken =
                  lastError.includes("sign-in") ||
                  lastError.includes("expired") ||
                  lastError.includes("401") ||
                  lastError.includes("403") ||
                  lastError.includes("forbidden") ||
                  lastError.includes("auth");
                const credentialBroken =
                  copilotStatus?.limitsStatus === "token_expired" ||
                  copilotStatus?.limitsStatus === "auth_not_found" ||
                  (copilotStatus?.limitsStatus === "stale" &&
                    detectedCredentialLooksAuthBroken);
                // Sign in with GitHub is the fallback: show it only when no
                // credential was auto-detected, or when the detected one is
                // being rejected by GitHub.
                const showSignInButton =
                  authSource === "none" || credentialBroken;

                return (
                  <>
                    {authSource === "none" ? (
                      <div className="rounded-xl border border-warning/25 bg-warning/10 px-3.5 py-2.5">
                        <p className="text-[12px] font-medium text-warning">
                          Local GitHub Copilot credentials not found on this
                          machine.
                        </p>
                        <p className="mt-1 text-[11px] leading-relaxed text-slate-400">
                          TokenFlow can reuse an existing{" "}
                          <code className="font-mono">gh</code> CLI login or a
                          VS Code / Zed Copilot session when available, or you
                          can sign in with GitHub directly.
                        </p>
                      </div>
                    ) : (
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="inline-flex items-center gap-1.5 rounded-full border border-success/25 bg-success/10 px-2.5 py-1 text-[11px] font-medium text-success">
                          <span className="h-1.5 w-1.5 rounded-full bg-success" />
                          {authSource === "keychain_oauth"
                            ? `Signed in with TokenFlow${accountLabel ? ` (${accountLabel})` : ""}`
                            : authSource === "gh_cli" ||
                                authSource === "local_copilot"
                              ? `Auto-detected${accountLabel ? ` (${accountLabel})` : ""}`
                              : authSource === "environment"
                                ? "Credential from environment variable"
                                : `Credential source: ${authSource}`}
                        </span>
                        {copilotStatus?.enterpriseHost ? (
                          <span className="chip">
                            Host: {copilotStatus.enterpriseHost}
                          </span>
                        ) : null}
                      </div>
                    )}

                    {deviceFlowActive ? (
                      <div className="mt-3 rounded-xl border border-copilot/25 bg-copilot/[0.06] p-4">
                        <p className="text-[12px] text-slate-300">
                          Enter this code at GitHub to finish sign-in:
                        </p>
                        <div className="mt-2 flex flex-wrap items-center gap-2">
                          <span className="rounded-lg border border-copilot/30 bg-black/30 px-4 py-2 font-mono text-2xl font-semibold tracking-[0.2em] text-copilot">
                            {deviceLogin?.prompt?.userCode ?? "…"}
                          </span>
                          <button
                            type="button"
                            onClick={() => void handleCopyUserCodeAndOpen()}
                            className="btn-primary"
                          >
                            <Icon name="copy" className="h-3.5 w-3.5" />
                            Copy & Open GitHub
                          </button>
                          <button
                            type="button"
                            onClick={() => void handleCancelDeviceLogin()}
                            className="btn-secondary"
                          >
                            Cancel
                          </button>
                        </div>
                        <p className="mt-2 flex items-center gap-1.5 text-[11px] text-muted">
                          <Icon
                            name="refresh"
                            className="h-3 w-3 animate-spin"
                          />
                          Waiting for authorization… TokenFlow checks
                          automatically.
                        </p>
                      </div>
                    ) : deviceLogin?.status === "success" ? (
                      <p className="mt-3 text-[12px] text-success">
                        Signed in
                        {deviceLogin.accountLogin
                          ? ` as ${deviceLogin.accountLogin}`
                          : ""}
                        . Quota tracking is enabled.
                      </p>
                    ) : deviceLogin?.status === "expired" ? (
                      <p className="mt-3 text-[12px] text-warning">
                        The sign-in code expired. Start the sign-in again.
                      </p>
                    ) : deviceLogin?.status ===
                      "cancelled" ? null : deviceLogin?.status === "error" ? (
                      <p className="mt-3 text-[12px] text-danger">
                        {deviceLogin.error ?? "Sign-in failed."}
                      </p>
                    ) : null}

                    {!deviceFlowActive &&
                    (showSignInButton || view.hasCopilotOauthToken) ? (
                      <div className="mt-3 flex flex-wrap gap-2">
                        {showSignInButton ? (
                          <button
                            type="button"
                            onClick={() => void handleStartDeviceLogin()}
                            disabled={deviceStarting || savingPat}
                            className="btn-primary"
                          >
                            <Icon name="github" className="h-3.5 w-3.5" />
                            {deviceStarting
                              ? "Starting…"
                              : credentialBroken && authSource !== "none"
                                ? "Re-sign in with GitHub"
                                : "Sign in with GitHub"}
                          </button>
                        ) : null}
                        {view.hasCopilotOauthToken ? (
                          <button
                            type="button"
                            onClick={() => void handleSignOutCopilot()}
                            disabled={savingPat}
                            className="btn-secondary"
                          >
                            Sign out
                          </button>
                        ) : null}
                      </div>
                    ) : null}

                    <p className="mt-3 text-[11px] leading-relaxed text-slate-600">
                      Sign-in tokens are stored exclusively in your operating
                      system&apos;s credential store (Keychain / Secret Service
                      / Credential Manager) and never written to disk.
                    </p>
                  </>
                );
              })()}
            </div>
          </CopilotSubPanel>

          <div className="mt-5 overflow-hidden rounded-xl border border-white/[0.06] bg-white/[0.02]">
            <button
              type="button"
              onClick={() => setBillingExpanded((value) => !value)}
              aria-expanded={billingExpanded}
              className="flex w-full items-center justify-between gap-3 px-4 py-3 text-left transition-colors hover:bg-white/[0.03]"
            >
              <span className="min-w-0">
                <span className="block text-sm font-semibold text-slate-200">
                  Billing detail (optional)
                </span>
                <span className="mt-0.5 block text-xs text-slate-500">
                  A Fine-Grained PAT to get included-plan discounts and paid
                  overage.
                </span>
              </span>
              <span className="flex shrink-0 items-center gap-2">
                <span className="chip">Optional</span>
                <span className="chip">
                  {view.hasCopilotBillingPat ? "Configured" : "Not configured"}
                </span>
                <Icon
                  name="chevron-right"
                  className={`h-4 w-4 text-muted transition-transform duration-200 ${
                    billingExpanded ? "rotate-90" : ""
                  }`}
                />
              </span>
            </button>

            {billingExpanded ? (
              <div className="border-t border-white/[0.05] p-4">
                <div className="rounded-xl border border-copilot/20 bg-copilot/[0.05] px-3.5 py-2.5 text-[12px] leading-relaxed text-slate-300">
                  <strong className="font-semibold text-copilot">
                    Credit balance already works without a PAT
                  </strong>{" "}
                  — it is tracked from your GitHub Copilot sign-in. A
                  Fine-Grained Personal Access Token (PAT) is only for the extra
                  billing breakdown: included-plan discounts and paid overage $,
                  when GitHub exposes them.
                </div>

                <button
                  type="button"
                  onClick={() => setPatGuideOpen(true)}
                  className="btn-secondary mt-3"
                >
                  <Icon name="info" className="h-3.5 w-3.5" />
                  How to create a PAT (Step-by-Step Guide)
                </button>

                <div className="mt-4 grid gap-4 sm:grid-cols-2">
                  <div className="block">
                    <span className="label">Billing scope</span>
                    <div className="mt-2">
                      <SelectDropdown
                        value={form.copilotBillingScope}
                        onChange={(value) =>
                          patch(
                            "copilotBillingScope",
                            value as Settings["copilotBillingScope"],
                          )
                        }
                        ariaLabel="Copilot billing scope"
                        variant="input"
                        groups={[
                          {
                            label: "",
                            options: [
                              {
                                value: "personal",
                                label: "Personal account",
                              },
                              {
                                value: "organization",
                                label: "Organization (requires Org Admin)",
                              },
                            ],
                          },
                        ]}
                      />
                    </div>
                  </div>

                  {form.copilotBillingScope === "organization" ? (
                    <label className="block">
                      <span className="label">Organization name</span>
                      <input
                        className="input mt-2"
                        value={form.copilotBillingOrg}
                        placeholder="your-org-slug"
                        onChange={(event) =>
                          patch("copilotBillingOrg", event.target.value)
                        }
                        spellCheck={false}
                      />
                      <span className="mt-1.5 block text-[11px] text-slate-600">
                        The organization slug that owns the Copilot seats.
                      </span>
                    </label>
                  ) : null}

                  <label className="block">
                    <span className="label">Monthly overage budget (USD)</span>
                    <input
                      type="number"
                      min={0}
                      step="0.01"
                      placeholder="Optional"
                      className="input mt-2"
                      value={form.copilotMonthlyBudgetUsd ?? ""}
                      onChange={(event) => {
                        const raw = event.target.value.trim();
                        patch(
                          "copilotMonthlyBudgetUsd",
                          raw ? Number(raw) : null,
                        );
                      }}
                    />
                    <span className="mt-1.5 block text-[11px] text-slate-600">
                      Optional spending cap used for the budget bar; overrides
                      the organization budget when set.
                    </span>
                  </label>

                  <label className="block">
                    <span className="label">Billing poll interval</span>
                    <input
                      type="number"
                      min={60}
                      max={86400}
                      className="input mt-2"
                      value={form.copilotBillingPollIntervalSecs}
                      onChange={(event) =>
                        patch(
                          "copilotBillingPollIntervalSecs",
                          Number(event.target.value),
                        )
                      }
                    />
                    <span className="mt-1.5 block text-[11px] text-slate-600">
                      Seconds between billing polls (60–86400).
                    </span>
                  </label>
                </div>

                <div className="mt-4 grid gap-4 sm:grid-cols-[1fr_auto] sm:items-end">
                  <label className="block">
                    <span className="label">Fine-Grained PAT</span>
                    <input
                      type="password"
                      className="input mt-2"
                      value={patInput}
                      onChange={(event) => setPatInput(event.target.value)}
                      onKeyDown={(event) => {
                        if (event.key === "Enter") {
                          event.preventDefault();
                          void handleSavePat();
                        }
                      }}
                      placeholder={
                        view.hasCopilotBillingPat
                          ? "•••••••• (saved)"
                          : "github_pat_…"
                      }
                      autoComplete="off"
                      spellCheck={false}
                    />
                  </label>
                  <div className="flex gap-2">
                    <button
                      type="button"
                      onClick={() => void handleSavePat()}
                      disabled={savingPat || patInput.trim().length === 0}
                      className="btn-primary"
                    >
                      {savingPat ? "Saving…" : "Save PAT"}
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleRemovePat()}
                      disabled={savingPat || !view.hasCopilotBillingPat}
                      className="btn-secondary"
                    >
                      Remove
                    </button>
                  </div>
                </div>

                <p className="mt-2 text-[11px] leading-relaxed text-slate-600">
                  Used only for billing detail (discounts and paid overage) —
                  the credit balance works without it. The PAT is stored
                  exclusively in your operating system&apos;s credential store
                  and is only ever sent to GitHub&apos;s billing API for the
                  host it was saved for. There is no plaintext fallback.
                </p>
              </div>
            ) : null}
          </div>
        </Section>

        <CopilotPatGuideDialog
          open={patGuideOpen}
          onClose={() => setPatGuideOpen(false)}
        />

        <Section
          title="Appearance"
          description="The typeface used across the dashboard and the widget. Each bundled font ships with TokenFlow, so it looks the same everywhere."
          icon="settings"
        >
          <div className="grid gap-4 sm:grid-cols-2">
            <label className="block">
              <span className="label">Font</span>
              <div className="mt-2">
                <SelectDropdown
                  value={form.uiFont}
                  onChange={(value) =>
                    patch("uiFont", value as Settings["uiFont"])
                  }
                  ariaLabel="Interface font"
                  variant="input"
                  groups={[{ label: "", options: UI_FONT_OPTIONS }]}
                />
              </div>
              <span className="mt-1.5 block text-[11px] text-slate-600">
                System Font follows your desktop's configured typeface.
              </span>
            </label>

            <div className="rounded-lg border border-white/[0.06] bg-white/[0.02] px-3 py-2.5">
              <p className="text-[11px] font-semibold uppercase tracking-[0.16em] text-muted">
                Preview
              </p>
              <p
                className="mt-2 text-[18px] font-semibold leading-tight text-ink tabular-nums"
                style={{ fontFamily: uiFontStack(form.uiFont) }}
              >
                1.8M tokens ≈ $4.12
              </p>
              <p
                className="mt-1 text-[12px] text-muted tabular-nums"
                style={{ fontFamily: uiFontStack(form.uiFont) }}
              >
                Session · 5h · resets 16:53 · in 3h 12m
              </p>
              <p
                className="mt-0.5 text-[11px] text-muted/80"
                style={{ fontFamily: uiFontStack(form.uiFont) }}
              >
                New 210K · Out 94K (28K reasoning) · Cache 88%
              </p>
            </div>
          </div>
        </Section>

        <Section
          title="Desktop behavior"
          description="Tray, widget, and startup preferences. Changes apply when you save."
          icon="monitor"
        >
          <div className="divide-y divide-white/[0.05]">
            <div>
              <Toggle
                label="Launch at login"
                description={
                  view.launchAtLoginSupported
                    ? "Start TokenFlow automatically when you sign in."
                    : "This build cannot manage a login item."
                }
                checked={form.launchAtLogin}
                onChange={(value) => patch("launchAtLogin", value)}
                disabled={!view.launchAtLoginSupported}
              />
              {view.launchAtLoginError ? (
                <p className="-mt-2 pb-3 text-[12px] leading-relaxed text-danger/80">
                  {view.launchAtLoginError}
                </p>
              ) : null}
            </div>
            <Toggle
              label="Start minimized"
              description="Launch into the system tray without opening the dashboard, including at login."
              checked={form.startMinimized}
              onChange={(value) => patch("startMinimized", value)}
            />
            <Toggle
              label="Close to tray"
              description="Closing the dashboard releases its renderer; TokenFlow keeps running in the tray."
              checked={form.closeToTray}
              onChange={(value) => patch("closeToTray", value)}
            />
            <Toggle
              label="Widget always on top"
              description="Keep the floating token snapshot above other windows."
              checked={form.widgetAlwaysOnTop}
              onChange={(value) => patch("widgetAlwaysOnTop", value)}
            />
            <Toggle
              label="Show widget on launch"
              description="Reveal the floating snapshot automatically when TokenFlow starts."
              checked={form.showWidgetOnStart}
              onChange={(value) => patch("showWidgetOnStart", value)}
            />
          </div>
        </Section>

        <div className="card flex flex-wrap items-center justify-between gap-3 p-4">
          <p className="text-xs leading-relaxed text-slate-500">
            Changes apply when you save. Port, upstream, and LAN changes rebind
            the proxy automatically.
          </p>
          <button type="submit" disabled={saving} className="btn-primary">
            <Icon name="check" className="h-3.5 w-3.5" />
            {saving ? "Saving…" : "Save settings"}
          </button>
        </div>
      </form>

      <section className="card border-danger/15 p-5">
        <div className="flex items-start gap-3">
          <span className="grid h-12 w-12 shrink-0 place-items-center rounded-xl bg-danger/10 text-danger ring-1 ring-danger/20 self-center">
            <Icon name="trash" className="h-8 w-8" />
          </span>
          <div className="min-w-0 flex-1">
            <h2 className="text-sm font-semibold text-slate-200">
              Danger zone
            </h2>
            <p className="mt-1 text-sm leading-relaxed text-slate-500">
              Delete all recorded local AI usage, provider balance history, and
              coding agent activity. Your settings and API keys are kept.
            </p>
          </div>
          <button
            type="button"
            onClick={() => void handleClear()}
            disabled={clearing}
            className="btn-danger shrink-0 self-center"
          >
            <Icon name="trash" className="h-3.5 w-3.5" />
            {clearing ? "Clearing…" : "Clear usage data"}
          </button>
        </div>
      </section>

      <section className="card p-5">
        <div className="flex items-start gap-3">
          <span className="grid h-12 w-12 shrink-0 place-items-center rounded-xl bg-white/[0.04] text-slate-400 ring-1 ring-white/[0.06] self-center">
            <Icon name="alert" className="h-8 w-8" />
          </span>
          <div className="min-w-0 flex-1">
            <h2 className="text-sm font-semibold text-slate-200">Support</h2>
            <p className="mt-1 text-sm leading-relaxed text-slate-500">
              Found a bug or hit a problem? Open an issue on GitHub and include
              your version and the steps to reproduce.
            </p>
          </div>
          <button
            type="button"
            onClick={() => openLink(NEW_ISSUE_URL)}
            className="btn-primary shrink-0 self-center"
          >
            <Icon name="external" className="h-4 w-4" />
            Report a Problem
          </button>
        </div>
      </section>

      <section className="card p-5">
        <div className="flex flex-wrap items-start gap-3 border-b border-white/[0.05] pb-4">
          <span className="grid h-12 w-12 shrink-0 place-items-center rounded-xl bg-white/[0.04] ring-1 ring-white/[0.06] self-center">
            <Logo className="h-10 w-10" />
          </span>
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-sm font-semibold text-slate-200">
                About TokenFlow
              </h2>
              <span className="chip shrink-0 tabular-nums">v{APP_VERSION}</span>
            </div>
            <p className="mt-1 text-sm leading-relaxed text-slate-500">
              Local-first desktop analytics for local AI and frontier provider
              usage.
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-2 self-center">
            <button
              type="button"
              onClick={() => openLink(WEBSITE_URL)}
              className="btn-secondary border-accent/25 text-accent hover:bg-accent/10"
            >
              <Icon name="external" className="h-3.5 w-3.5" />
              Website
            </button>
            <button
              type="button"
              onClick={() => openLink(REPOSITORY_URL)}
              className="btn-secondary border-accent/25 text-accent hover:bg-accent/10"
            >
              <Icon name="external" className="h-3.5 w-3.5" />
              GitHub
            </button>
          </div>
        </div>

        <p className="mt-4 text-xs leading-relaxed text-slate-500">
          Your usage data stays on this device. TokenFlow records local AI
          telemetry through the proxy and only contacts provider APIs when you
          enable them.
        </p>
      </section>

      {/* Pinned while scrolling so a long settings page cannot hide pending
          changes below the fold. */}
      {isDirty ? (
        <div className="sticky bottom-4 z-20">
          <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-warning/30 bg-panel/95 px-4 py-3 shadow-card backdrop-blur">
            <div className="flex items-center gap-2.5">
              <span className="grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-warning/15 text-warning">
                <Icon name="alert" className="h-4 w-4" />
              </span>
              <div>
                <p className="text-xs font-medium text-warning">
                  Unsaved changes
                </p>
                <p className="text-[11px] text-slate-500">
                  Save to apply your settings before leaving this page.
                </p>
              </div>
            </div>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={handleDiscard}
                disabled={saving}
                className="btn-secondary"
              >
                Discard
              </button>
              <button
                type="submit"
                form="settings-form"
                disabled={saving}
                className="btn-primary"
              >
                <Icon name="check" className="h-3.5 w-3.5" />
                {saving ? "Saving…" : "Save settings"}
              </button>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}

function Section({
  title,
  description,
  icon,
  iconTileClassName = "bg-white/[0.04] text-slate-400 ring-white/[0.06]",
  action,
  children,
}: {
  title: string;
  description: string;
  icon: IconName;
  /** Tile tint for the section icon; defaults to the neutral chrome tile.
   * Brand sections pass the same tile treatment as their Dashboard cards. */
  iconTileClassName?: string;
  action?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="card p-5">
      <div className="flex items-start gap-3 border-b border-white/[0.05] pb-4">
        <span
          className={`grid h-12 w-12 shrink-0 place-items-center rounded-xl ring-1 self-center ${iconTileClassName}`}
        >
          <Icon name={icon} className="h-8 w-8" />
        </span>
        <div className="min-w-0 flex-1">
          <h2 className="text-sm font-semibold text-slate-200">{title}</h2>
          <p className="mt-1 text-xs leading-relaxed text-slate-500">
            {description}
          </p>
        </div>
        {action}
      </div>
      <div className="pt-4">{children}</div>
    </section>
  );
}

/**
 * A titled sub-block inside a Settings `Section`, used to split the GitHub
 * Copilot panel into Local usage / Quota limits / Billing PAT areas.
 */
function CopilotSubPanel({
  title,
  description,
  children,
}: {
  title: string;
  description: string;
  children: ReactNode;
}) {
  return (
    <div className="mt-5">
      <div className="border-b border-white/[0.05] pb-2">
        <h3 className="text-sm font-semibold text-slate-200">{title}</h3>
        <p className="mt-0.5 text-xs leading-relaxed text-slate-500">
          {description}
        </p>
      </div>
      <div className="pt-3">{children}</div>
    </div>
  );
}

function EngineStatusPill({
  enabled,
  live,
}: {
  enabled: boolean;
  live?: EngineProxyStatus;
}) {
  if (!enabled && !live?.running) {
    return (
      <span className="inline-flex items-center gap-1.5 rounded-full border border-white/10 bg-white/[0.04] px-2 py-0.5 text-[11px] font-medium text-muted">
        <span className="h-1.5 w-1.5 rounded-full bg-white/30" />
        Disabled
      </span>
    );
  }
  if (live?.error) {
    return (
      <span className="inline-flex items-center gap-1.5 rounded-full border border-danger/25 bg-danger/10 px-2 py-0.5 text-[11px] font-medium text-danger">
        <span className="h-1.5 w-1.5 rounded-full bg-danger" />
        Error
      </span>
    );
  }
  if (live?.running) {
    return (
      <span className="inline-flex items-center gap-1.5 rounded-full border border-success/25 bg-success/10 px-2 py-0.5 text-[11px] font-medium text-success">
        <span className="h-1.5 w-1.5 rounded-full bg-success" />
        Listening · {live.bindAddress}
      </span>
    );
  }
  return (
    <span className="inline-flex items-center gap-1.5 rounded-full border border-warning/25 bg-warning/10 px-2 py-0.5 text-[11px] font-medium text-warning">
      <span className="h-1.5 w-1.5 rounded-full bg-warning" />
      Pending save
    </span>
  );
}

function Toggle({
  label,
  description,
  checked,
  onChange,
  disabled = false,
}: {
  label: string;
  description: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <div
      className={`flex items-start justify-between gap-6 py-3.5 ${
        disabled ? "opacity-60" : ""
      }`}
    >
      <div>
        <p className="text-sm text-slate-300">{label}</p>
        <p className="mt-0.5 text-xs leading-relaxed text-slate-500">
          {description}
        </p>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        disabled={disabled}
        onClick={() => onChange(!checked)}
        className={`relative mt-0.5 h-6 w-11 shrink-0 appearance-none rounded-full border transition-colors duration-200 will-change-transform ${
          disabled ? "cursor-not-allowed" : ""
        } ${
          checked
            ? "border-accent/50 bg-accent"
            : "border-white/10 bg-white/[0.06] hover:bg-white/[0.10]"
        }`}
      >
        <span
          className={`absolute left-[2px] top-[2px] h-[18px] w-[18px] rounded-full bg-white shadow-sm transition-transform duration-200 ease-out will-change-transform ${
            checked ? "translate-x-[20px]" : "translate-x-0"
          }`}
        />
      </button>
    </div>
  );
}

function SettingsSkeleton() {
  return (
    <div className="mx-auto max-w-5xl animate-pulse space-y-4">
      {[0, 1, 2].map((index) => (
        <div key={index} className="card p-5">
          <div className="flex items-center gap-3">
            <div className="h-12 w-12 rounded-xl bg-white/[0.05]" />
            <div className="space-y-2">
              <div className="h-3 w-28 rounded bg-white/[0.06]" />
              <div className="h-2.5 w-64 rounded bg-white/[0.04]" />
            </div>
          </div>
          <div className="mt-5 grid gap-4 sm:grid-cols-2">
            <div className="h-16 rounded-lg bg-white/[0.03]" />
            <div className="h-16 rounded-lg bg-white/[0.03]" />
          </div>
        </div>
      ))}
    </div>
  );
}
