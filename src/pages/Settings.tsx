import {
  useCallback,
  useEffect,
  useState,
  type FormEvent,
  type ReactNode,
} from "react";

import { CopilotPatGuideDialog } from "../components/CopilotPatGuideDialog";
import { CrossOriginsGuideDialog } from "../components/CrossOriginsGuideDialog";
import { Icon } from "../components/Icons";
import { LogExportSection } from "../components/LogExportSection";
import { SelectDropdown } from "../components/SelectDropdown";
import { ProviderAccordion } from "../components/settings/ProviderAccordion";
import { Section } from "../components/settings/Section";
import { StatusPill } from "../components/settings/StatusPill";
import { Toggle } from "../components/settings/Toggle";
import {
  cancelAntigravityGoogleLogin,
  cancelCopilotDeviceLogin,
  cancelGeminiGoogleLogin,
  clearMistralAdminApiKey,
  clearMistralApiKey,
  clearMistralCookie,
  clearUsageData,
  copyText,
  getAntigravityLoginState,
  getAntigravityStatus,
  getClaudeStatus,
  getCodexStatus,
  getCopilotDeviceLoginStatus,
  getCopilotStatus,
  getDeepSeekStatus,
  getGeminiLoginState,
  getGeminiStatus,
  getMistralKeyStatus,
  getOpenCodeStatus,
  getOpenRouterStatus,
  getSettings,
  openExternal,
  refreshAntigravityUsage,
  refreshGeminiUsage,
  refreshMistral,
  refreshOpenCodeLimits,
  refreshOpenCodeUsage,
  retryCopilotKeychain,
  retryDeepSeekKeychain,
  retryOpenRouterKeychain,
  saveCopilotBillingPat,
  saveDeepSeekApiKey,
  saveMistralAdminApiKey,
  saveMistralApiKey,
  saveMistralCookie,
  saveOpenCodeApiKey,
  saveOpenCodeCookie,
  saveOpenRouterApiKey,
  saveSettings,
  signOutAntigravity,
  signOutCopilot,
  signOutGemini,
  startAntigravityGoogleLogin,
  startCopilotDeviceLogin,
  startGeminiGoogleLogin,
} from "../lib/api";
import { formatRelative } from "../lib/format";
import { UI_FONT_OPTIONS, uiFontStack } from "../lib/font";
import {
  antigravityProviderStatus,
  frontierProviderStatus,
  geminiProviderStatus,
  localEngineStatus,
  openCodeProviderStatus,
} from "../lib/settingsStatus";
import type {
  AntigravityStatus,
  ClaudeStatus,
  CodexStatus,
  CopilotDeviceLoginState,
  CopilotStatus,
  DeepSeekStatus,
  GeminiStatus,
  GoogleLoginState,
  MistralKeyStatus,
  MistralKeySlot,
  OpenCodeStatus,
  OpenRouterStatus,
  Settings,
  SettingsSection,
  SettingsView,
} from "../lib/types";
import { useCoreSnapshot } from "../lib/useCoreSnapshot";

// Which provider accordion is open. Local UI state only; never persisted.
type ProviderId =
  | "ollama"
  | "radiance"
  | "llamacpp"
  | "vllm"
  | "strata"
  | "magnitude"
  | "moltra"
  | "deepseek"
  | "openrouter"
  | "claude"
  | "codex"
  | "copilot"
  | "antigravity"
  | "gemini"
  | "opencode"
  | "mistral";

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

// Strata is launched through its Terminal CLI. TokenFlow only documents the
// commands; it does not manage the Strata process.
const STRATA_LAUNCH_OPTIONS: { id: string; label: string; command: string }[] =
  [
    {
      id: "terminal",
      label: "Terminal (interactive)",
      command: "strata launch",
    },
    {
      id: "terminal-qwen",
      label: "Terminal (non-interactive)",
      command: "strata launch --family qwen --model q2_0 --yes --no-tui",
    },
  ];

// Magnitude is launched through its CLI or the Magnitude Desktop app.
// TokenFlow only documents the commands; it does not manage the process.
const MAGNITUDE_LAUNCH_OPTIONS: {
  id: string;
  label: string;
  command: string;
}[] = [
  {
    id: "terminal",
    label: "Terminal",
    command: "magnitude serve",
  },
];

// Moltra is launched through its CLI. TokenFlow only documents the commands;
// it does not manage the Moltra process. Both variants turn on streaming usage
// reporting server-side so streaming responses carry the terminal usage chunk
// even when the client omits `stream_options.include_usage`.
const MOLTRA_LAUNCH_OPTIONS: {
  id: string;
  label: string;
  command: string;
}[] = [
  {
    id: "flag",
    label: "Terminal (--stream-include-usage)",
    command:
      "moltra serve --model models/<model>.gguf --port 8080 --stream-include-usage",
  },
  {
    id: "env",
    label: "Terminal (PN_STREAM_INCLUDE_USAGE=1)",
    command:
      "PN_STREAM_INCLUDE_USAGE=1 moltra serve --model models/<model>.gguf --port 8080",
  },
];

/** Display labels for each Mistral credential source (Settings pills). */
const MISTRAL_SOURCE_LABELS: Record<string, string> = {
  environment: "Env",
  keychain: "Keychain",
  vibe_env: "Mistral Vibe .env",
  vibe_keyring: "Mistral Vibe Keyring",
  vibe_oidc: "Mistral Vibe Sign-In",
  vibe_oidc_expired: "Sign-In (Expired)",
  vibe_oidc_sealed: "Sign-In (Sealed)",
  none: "Not set",
};

function mistralSlotLabel(slot: MistralKeySlot | undefined): string {
  if (!slot?.configured || slot.source == null) return "Not set";
  return MISTRAL_SOURCE_LABELS[slot.source] ?? slot.source;
}

/** True when the source came from Mistral Vibe (read-only; never overwritten). */
function mistralSlotIsVibeManaged(slot: MistralKeySlot | undefined): boolean {
  return (
    slot?.source === "vibe_env" ||
    slot?.source === "vibe_keyring" ||
    slot?.source === "vibe_oidc" ||
    slot?.source === "vibe_oidc_expired" ||
    slot?.source === "vibe_oidc_sealed"
  );
}

/** Provider base URLs must be HTTPS; loopback HTTP is allowed for testing. */
function isAllowedProviderBaseUrl(value: string): boolean {
  if (/^https:\/\//i.test(value)) return true;
  return /^https?:\/\/(localhost|127\.0\.0\.1|\[::1\])([:/]|$)/i.test(value);
}

export function SettingsPage({
  section,
  onSaved,
  onDirtyChange,
}: {
  section: SettingsSection;
  onSaved: () => void;
  onDirtyChange?: (dirty: boolean) => void;
}) {
  const [view, setView] = useState<SettingsView | null>(null);
  const [form, setForm] = useState<Settings | null>(null);
  const [baseline, setBaseline] = useState<Settings | null>(null);
  const [deepseek, setDeepseek] = useState<DeepSeekStatus | null>(null);
  const [openrouterStatus, setOpenrouterStatus] =
    useState<OpenRouterStatus | null>(null);
  const [claudeStatus, setClaudeStatus] = useState<ClaudeStatus | null>(null);
  const [codexStatus, setCodexStatus] = useState<CodexStatus | null>(null);
  const [copilotStatus, setCopilotStatus] = useState<CopilotStatus | null>(
    null,
  );
  const [antigravityStatus, setAntigravityStatus] =
    useState<AntigravityStatus | null>(null);
  const [geminiStatus, setGeminiStatus] = useState<GeminiStatus | null>(null);
  const [opencodeStatus, setOpenCodeStatus] = useState<OpenCodeStatus | null>(
    null,
  );
  // Optional keychain credentials for OpenCode Zen billing (drafts + save flags).
  const [opencodeApiKeyDraft, setOpencodeApiKeyDraft] = useState("");
  const [opencodeCookieDraft, setOpencodeCookieDraft] = useState("");
  const [opencodeKeySaving, setOpencodeKeySaving] = useState(false);
  const [opencodeCookieSaving, setOpencodeCookieSaving] = useState(false);
  // Mistral credential slots + drafts for the three keychain inputs.
  const [mistralKeyStatus, setMistralKeyStatus] =
    useState<MistralKeyStatus | null>(null);
  const [mistralApiKeyDraft, setMistralApiKeyDraft] = useState("");
  const [mistralAdminKeyDraft, setMistralAdminKeyDraft] = useState("");
  const [mistralCookieDraft, setMistralCookieDraft] = useState("");
  const [savingMistralKey, setSavingMistralKey] = useState(false);
  const [savingMistralAdminKey, setSavingMistralAdminKey] = useState(false);
  const [savingMistralCookie, setSavingMistralCookie] = useState(false);
  // OpenRouter API key draft + save flag, kept separate from the DeepSeek key.
  const [openrouterApiKey, setOpenrouterApiKey] = useState("");
  const [savingOpenrouterKey, setSavingOpenrouterKey] = useState(false);
  // Progress of the optional Google PKCE loopback sign-ins (one per provider).
  const [antigravityLogin, setAntigravityLogin] =
    useState<GoogleLoginState | null>(null);
  const [geminiLogin, setGeminiLogin] = useState<GoogleLoginState | null>(null);
  const [googleLoginStarting, setGoogleLoginStarting] = useState(false);
  const [scanningProvider, setScanningProvider] = useState<ProviderId | null>(
    null,
  );
  const [patInput, setPatInput] = useState("");
  const [savingPat, setSavingPat] = useState(false);
  const [patGuideOpen, setPatGuideOpen] = useState(false);
  // Cross origins allowlist UI state (Proxy tab).
  const [crossOriginsGuideOpen, setCrossOriginsGuideOpen] = useState(false);
  const [originDraft, setOriginDraft] = useState("");
  const [originError, setOriginError] = useState<string | null>(null);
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
  const [strataLaunch, setStrataLaunch] = useState(STRATA_LAUNCH_OPTIONS[0].id);
  const [magnitudeLaunch, setMagnitudeLaunch] = useState(
    MAGNITUDE_LAUNCH_OPTIONS[0].id,
  );
  const [moltraLaunch, setMoltraLaunch] = useState(MOLTRA_LAUNCH_OPTIONS[0].id);
  const [expandedProvider, setExpandedProvider] = useState<ProviderId | null>(
    null,
  );

  // The core snapshot carries the Mistral billing sample (last sync time)
  // and the limits error for the accordion's status rows.
  const { snapshot: coreSnapshot } = useCoreSnapshot();

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);

    try {
      const [
        settingsView,
        status,
        openrouter,
        claude,
        codex,
        copilot,
        antigravity,
        gemini,
        opencode,
        mistralKeys,
      ] = await Promise.all([
        getSettings(),
        getDeepSeekStatus(),
        getOpenRouterStatus(),
        getClaudeStatus(),
        getCodexStatus(),
        getCopilotStatus(),
        getAntigravityStatus(),
        getGeminiStatus(),
        getOpenCodeStatus(),
        getMistralKeyStatus(),
      ]);
      setView(settingsView);
      setForm(settingsView.settings);
      setBaseline(settingsView.settings);
      setDeepseek(status);
      setOpenrouterStatus(openrouter);
      setClaudeStatus(claude);
      setCodexStatus(codex);
      setCopilotStatus(copilot);
      setAntigravityStatus(antigravity);
      setGeminiStatus(gemini);
      setOpenCodeStatus(opencode);
      setMistralKeyStatus(mistralKeys);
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

  // Poll the Google PKCE loopback sign-ins while the user authorizes in the
  // browser. Terminal states (succeeded/cancelled/failed) stop the poll; a
  // successful sign-in also flips the quota-tracking toggle in the draft form
  // so the user only has to save.
  useEffect(() => {
    const isActive = (state: GoogleLoginState | null) =>
      state !== null &&
      (state.status === "waiting_for_browser" || state.status === "exchanging");
    if (!isActive(antigravityLogin) && !isActive(geminiLogin)) return;
    const timer = window.setInterval(() => {
      if (isActive(antigravityLogin)) {
        void getAntigravityLoginState()
          .then((state) => {
            setAntigravityLogin(state);
            if (state.status === "succeeded") {
              void resyncAfterGoogleLogin("antigravity");
            }
          })
          .catch((err) => {
            setAntigravityLogin((current) =>
              current
                ? { ...current, status: "failed", error: String(err) }
                : current,
            );
          });
      }
      if (isActive(geminiLogin)) {
        void getGeminiLoginState()
          .then((state) => {
            setGeminiLogin(state);
            if (state.status === "succeeded") {
              void resyncAfterGoogleLogin("gemini");
            }
          })
          .catch((err) => {
            setGeminiLogin((current) =>
              current
                ? { ...current, status: "failed", error: String(err) }
                : current,
            );
          });
      }
    }, 2000);
    return () => window.clearInterval(timer);
  }, [antigravityLogin, geminiLogin]);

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

  // Switching settings sections resets every provider accordion to collapsed.
  useEffect(() => {
    setExpandedProvider(null);
  }, [section]);

  function patch<K extends keyof Settings>(key: K, value: Settings[K]) {
    setForm((current) =>
      current ? ({ ...current, [key]: value } as Settings) : current,
    );
  }

  function toggleProvider(id: ProviderId) {
    setExpandedProvider((current) => (current === id ? null : id));
  }

  function openLink(url: string) {
    void openExternal(url).catch((err) => setError(String(err)));
  }

  // Adds a cross-origin pattern to the draft allowlist. Mirrors the backend
  // normalization (trim, strip trailing slashes, lowercase) so the UI never
  // shows a value that saving would silently change.
  function addOrigin() {
    if (!form) return;
    const normalized = originDraft.trim().replace(/\/+$/, "").toLowerCase();
    if (!normalized || normalized === "*") {
      setOriginError("Leave the list empty to allow all origins (*).");
      return;
    }
    if (!normalized.includes("://")) {
      setOriginError(
        "Include the scheme, e.g. https://*.example.com or app://client",
      );
      return;
    }
    if (form.proxyAllowedOrigins.includes(normalized)) {
      setOriginError("That origin is already on the list.");
      return;
    }
    patch("proxyAllowedOrigins", [...form.proxyAllowedOrigins, normalized]);
    setOriginDraft("");
    setOriginError(null);
  }

  function removeOrigin(index: number) {
    if (!form) return;
    patch(
      "proxyAllowedOrigins",
      form.proxyAllowedOrigins.filter((_, i) => i !== index),
    );
    setOriginError(null);
  }

  async function persistSettings() {
    if (!form) return;

    // Client-side HTTPS enforcement for the optional Mistral base URL;
    // loopback HTTP stays allowed for local testing.
    const mistralBaseUrl = form.mistralBaseUrl.trim();
    if (
      mistralBaseUrl.length > 0 &&
      !isAllowedProviderBaseUrl(mistralBaseUrl)
    ) {
      setError(
        "Mistral base URL must use HTTPS. HTTP is only allowed for localhost testing.",
      );
      return;
    }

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
          next.settings.strataEnabled !== view.settings.strataEnabled ||
          next.settings.strataUpstreamUrl !== view.settings.strataUpstreamUrl ||
          next.settings.strataProxyPort !== view.settings.strataProxyPort ||
          next.settings.magnitudeEnabled !== view.settings.magnitudeEnabled ||
          next.settings.magnitudeUpstreamUrl !==
            view.settings.magnitudeUpstreamUrl ||
          next.settings.magnitudeProxyPort !==
            view.settings.magnitudeProxyPort ||
          next.settings.moltraEnabled !== view.settings.moltraEnabled ||
          next.settings.moltraUpstreamUrl !== view.settings.moltraUpstreamUrl ||
          next.settings.moltraProxyPort !== view.settings.moltraProxyPort ||
          next.settings.proxyExposeLan !== view.settings.proxyExposeLan ||
          JSON.stringify(next.settings.proxyAllowedOrigins) !==
            JSON.stringify(view.settings.proxyAllowedOrigins));
      setView(next);
      setForm(next.settings);
      setBaseline(next.settings);
      setClaudeStatus(await getClaudeStatus());
      setCodexStatus(await getCodexStatus());
      setCopilotStatus(await getCopilotStatus());
      setAntigravityStatus(await getAntigravityStatus());
      setGeminiStatus(await getGeminiStatus());
      setOpenCodeStatus(await getOpenCodeStatus());
      setMistralKeyStatus(await getMistralKeyStatus());
      const message = next.proxyError
        ? "Settings saved, but the proxy could not bind with the new configuration. See the proxy error above."
        : next.restartRequired
          ? "Settings saved. The proxy is still applying the new configuration; if it does not update shortly, restart TokenFlow."
          : proxyFieldsChanged
            ? "Settings saved. The proxy restarted with the new configuration."
            : "Settings saved.";
      setNotice(message);
      // The save confirmation fades out on its own. The identity guard keeps a
      // newer notice (set by another action) from being cleared by this timer.
      window.setTimeout(
        () => setNotice((current) => (current === message ? null : current)),
        3000,
      );
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  }

  async function handleSave(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    await persistSettings();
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

  async function handleSaveOpenRouterKey() {
    setSavingOpenrouterKey(true);
    setError(null);
    setNotice(null);
    const trimmed = openrouterApiKey.trim();

    try {
      const next = await saveOpenRouterApiKey(
        trimmed.length > 0 ? trimmed : null,
      );
      setView(next);
      setOpenrouterApiKey("");
      setNotice(
        next.openrouterKeySource === "environment"
          ? "A key is active from OPENROUTER_API_KEY. The environment value takes precedence over the OS keychain."
          : trimmed.length > 0
            ? "OpenRouter key saved to the OS keychain. Refreshing credits…"
            : "OpenRouter key removed from the OS keychain.",
      );
      setOpenrouterStatus(await getOpenRouterStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingOpenrouterKey(false);
    }
  }

  async function handleRemoveOpenRouterKey() {
    setSavingOpenrouterKey(true);
    setError(null);
    setNotice(null);

    try {
      const next = await saveOpenRouterApiKey(null);
      setView(next);
      setNotice(
        next.hasOpenrouterApiKey
          ? "The saved key was removed from the OS keychain, but OPENROUTER_API_KEY is still active."
          : "OpenRouter key removed from the OS keychain.",
      );
      setOpenrouterStatus(await getOpenRouterStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingOpenrouterKey(false);
    }
  }

  async function handleRetryOpenrouterKeychain() {
    setSavingOpenrouterKey(true);
    setError(null);
    setNotice(null);

    try {
      const next = await retryOpenRouterKeychain();
      setView(next);
      setNotice(
        next.openrouterKeyError
          ? "The OS keychain is still unavailable."
          : "OS keychain connected.",
      );
      // The core refreshes credits and pushes a new snapshot; we only need to
      // re-read the status for this panel.
      setOpenrouterStatus(await getOpenRouterStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingOpenrouterKey(false);
    }
  }

  async function handleRefreshOpenRouterStatus() {
    try {
      setOpenrouterStatus(await getOpenRouterStatus());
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

  // ------------------------------------------------------------------
  // Antigravity & Gemini handlers
  // ------------------------------------------------------------------

  async function handleRefreshAntigravityStatus() {
    try {
      setAntigravityStatus(await getAntigravityStatus());
    } catch (err) {
      setError(String(err));
    }
  }

  async function handleRefreshGeminiStatus() {
    try {
      setGeminiStatus(await getGeminiStatus());
    } catch (err) {
      setError(String(err));
    }
  }

  async function handleRefreshOpenCodeStatus() {
    try {
      await refreshOpenCodeLimits();
      setOpenCodeStatus(await getOpenCodeStatus());
    } catch (err) {
      setError(String(err));
    }
  }

  async function handleSaveOpenCodeApiKey() {
    setOpencodeKeySaving(true);
    setError(null);
    try {
      const trimmed = opencodeApiKeyDraft.trim();
      const next = await saveOpenCodeApiKey(
        trimmed.length > 0 ? trimmed : null,
      );
      setView(next);
      setOpencodeApiKeyDraft("");
      setNotice(
        trimmed.length > 0
          ? "OpenCode Go API key saved to the OS keychain."
          : "OpenCode Go API key removed from the OS keychain.",
      );
      setOpenCodeStatus(await getOpenCodeStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setOpencodeKeySaving(false);
    }
  }

  async function handleSaveOpenCodeCookie() {
    setOpencodeCookieSaving(true);
    setError(null);
    try {
      const trimmed = opencodeCookieDraft.trim();
      const next = await saveOpenCodeCookie(
        trimmed.length > 0 ? trimmed : null,
      );
      setView(next);
      setOpencodeCookieDraft("");
      setNotice(
        trimmed.length > 0
          ? "OpenCode Console cookie saved to the OS keychain."
          : "OpenCode Console cookie removed from the OS keychain.",
      );
      setOpenCodeStatus(await getOpenCodeStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setOpencodeCookieSaving(false);
    }
  }

  async function handleSaveMistralKey() {
    setSavingMistralKey(true);
    setError(null);
    setNotice(null);
    const trimmed = mistralApiKeyDraft.trim();

    try {
      const next = await saveMistralApiKey(trimmed.length > 0 ? trimmed : null);
      setView(next);
      setMistralApiKeyDraft("");
      setNotice(
        trimmed.length > 0
          ? "Mistral API key saved to the OS keychain."
          : "Mistral API key removed from the OS keychain.",
      );
      setMistralKeyStatus(await getMistralKeyStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingMistralKey(false);
    }
  }

  async function handleClearMistralKey() {
    setSavingMistralKey(true);
    setError(null);
    setNotice(null);

    try {
      const next = await clearMistralApiKey();
      setView(next);
      setNotice("Mistral API key removed from the OS keychain.");
      setMistralKeyStatus(await getMistralKeyStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingMistralKey(false);
    }
  }

  async function handleSaveMistralAdminKey() {
    setSavingMistralAdminKey(true);
    setError(null);
    setNotice(null);
    const trimmed = mistralAdminKeyDraft.trim();

    try {
      const next = await saveMistralAdminApiKey(
        trimmed.length > 0 ? trimmed : null,
      );
      setView(next);
      setMistralAdminKeyDraft("");
      setNotice(
        trimmed.length > 0
          ? "Mistral Enterprise admin key saved to the OS keychain."
          : "Mistral Enterprise admin key removed from the OS keychain.",
      );
      setMistralKeyStatus(await getMistralKeyStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingMistralAdminKey(false);
    }
  }

  async function handleClearMistralAdminKey() {
    setSavingMistralAdminKey(true);
    setError(null);
    setNotice(null);

    try {
      const next = await clearMistralAdminApiKey();
      setView(next);
      setNotice("Mistral Enterprise admin key removed from the OS keychain.");
      setMistralKeyStatus(await getMistralKeyStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingMistralAdminKey(false);
    }
  }

  async function handleSaveMistralCookie() {
    setSavingMistralCookie(true);
    setError(null);
    setNotice(null);
    const trimmed = mistralCookieDraft.trim();

    try {
      const next = await saveMistralCookie(trimmed.length > 0 ? trimmed : null);
      setView(next);
      setMistralCookieDraft("");
      setNotice(
        trimmed.length > 0
          ? "Mistral admin cookie saved to the OS keychain."
          : "Mistral admin cookie removed from the OS keychain.",
      );
      setMistralKeyStatus(await getMistralKeyStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingMistralCookie(false);
    }
  }

  async function handleClearMistralCookie() {
    setSavingMistralCookie(true);
    setError(null);
    setNotice(null);

    try {
      const next = await clearMistralCookie();
      setView(next);
      setNotice("Mistral admin cookie removed from the OS keychain.");
      setMistralKeyStatus(await getMistralKeyStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingMistralCookie(false);
    }
  }

  async function handleRefreshMistralStatus() {
    try {
      await refreshMistral();
      setMistralKeyStatus(await getMistralKeyStatus());
      onSaved();
    } catch (err) {
      setError(String(err));
    }
  }

  async function handleScanNow(
    provider: "antigravity" | "gemini" | "opencode",
  ) {
    setScanningProvider(provider);
    setError(null);
    setNotice(null);
    try {
      if (provider === "antigravity") {
        await refreshAntigravityUsage();
        setAntigravityStatus(await getAntigravityStatus());
      } else if (provider === "gemini") {
        await refreshGeminiUsage();
        setGeminiStatus(await getGeminiStatus());
      } else {
        await refreshOpenCodeUsage();
        setOpenCodeStatus(await getOpenCodeStatus());
      }
      setNotice(
        provider === "antigravity"
          ? "Antigravity local stores rescanned."
          : provider === "gemini"
            ? "Gemini CLI sessions rescanned."
            : "OpenCode local stores rescanned.",
      );
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setScanningProvider(null);
    }
  }

  async function resyncAfterGoogleLogin(provider: "antigravity" | "gemini") {
    try {
      const [nextView, ag, gm] = await Promise.all([
        getSettings(),
        getAntigravityStatus(),
        getGeminiStatus(),
      ]);
      setView(nextView);
      setForm(nextView.settings);
      setBaseline(nextView.settings);
      setAntigravityStatus(ag);
      setGeminiStatus(gm);
      // The core stores the credential but leaves quota polling off until the
      // toggle is saved; flip it in the draft form so one Save is enough.
      setForm((current) =>
        current === null
          ? current
          : provider === "antigravity"
            ? { ...current, antigravityLimitsEnabled: true }
            : { ...current, geminiLimitsEnabled: true },
      );
      setNotice(
        provider === "antigravity"
          ? "Signed in with Google. Quota tracking is enabled — save the settings to apply."
          : "Signed in with Google. Quota tracking is enabled — save the settings to apply.",
      );
    } catch (err) {
      setError(String(err));
    }
  }

  async function handleStartGoogleLogin(provider: "antigravity" | "gemini") {
    setGoogleLoginStarting(true);
    setError(null);
    setNotice(null);
    try {
      const state =
        provider === "antigravity"
          ? await startAntigravityGoogleLogin()
          : await startGeminiGoogleLogin();
      if (provider === "antigravity") {
        setAntigravityLogin(state);
      } else {
        setGeminiLogin(state);
      }
    } catch (err) {
      if (provider === "antigravity") {
        setAntigravityLogin({
          status: "failed",
          error: String(err),
          accountEmail: null,
        });
      } else {
        setGeminiLogin({
          status: "failed",
          error: String(err),
          accountEmail: null,
        });
      }
      setError(String(err));
    } finally {
      setGoogleLoginStarting(false);
    }
  }

  async function handleCancelGoogleLogin(provider: "antigravity" | "gemini") {
    try {
      if (provider === "antigravity") {
        await cancelAntigravityGoogleLogin();
        setAntigravityLogin(null);
      } else {
        await cancelGeminiGoogleLogin();
        setGeminiLogin(null);
      }
    } catch (err) {
      setError(String(err));
    }
  }

  async function handleSignOutGoogle(provider: "antigravity" | "gemini") {
    setGoogleLoginStarting(true);
    setError(null);
    setNotice(null);
    try {
      const next =
        provider === "antigravity"
          ? await signOutAntigravity()
          : await signOutGemini();
      setView(next);
      setForm(next.settings);
      setBaseline(next.settings);
      if (provider === "antigravity") {
        setAntigravityStatus(await getAntigravityStatus());
        setAntigravityLogin(null);
      } else {
        setGeminiStatus(await getGeminiStatus());
        setGeminiLogin(null);
      }
      setNotice(
        provider === "antigravity"
          ? "Antigravity Google sign-in removed from the OS keychain."
          : "Gemini Google sign-in removed from the OS keychain.",
      );
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setGoogleLoginStarting(false);
    }
  }

  if (loading) {
    return <SettingsSkeleton />;
  }

  if (!form || !view || !baseline) {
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
  const strataBaseUrl = `http://127.0.0.1:${form.strataProxyPort}`;
  const magnitudeBaseUrl = `http://127.0.0.1:${form.magnitudeProxyPort}`;
  const moltraBaseUrl = `http://127.0.0.1:${form.moltraProxyPort}`;
  const ollamaLive = view.proxy.engines.find((e) => e.engine === "ollama");
  const radianceLive = view.proxy.engines.find((e) => e.engine === "radiance");
  const llamacppLive = view.proxy.engines.find((e) => e.engine === "llamacpp");
  const vllmLive = view.proxy.engines.find((e) => e.engine === "vllm");
  const strataLive = view.proxy.engines.find((e) => e.engine === "strata");
  const magnitudeLive = view.proxy.engines.find(
    (e) => e.engine === "magnitude",
  );
  const moltraLive = view.proxy.engines.find((e) => e.engine === "moltra");
  const vllmLaunchOption =
    VLLM_LAUNCH_OPTIONS.find((option) => option.id === vllmLaunch) ??
    VLLM_LAUNCH_OPTIONS[0];
  const strataLaunchOption =
    STRATA_LAUNCH_OPTIONS.find((option) => option.id === strataLaunch) ??
    STRATA_LAUNCH_OPTIONS[0];
  const magnitudeLaunchOption =
    MAGNITUDE_LAUNCH_OPTIONS.find((option) => option.id === magnitudeLaunch) ??
    MAGNITUDE_LAUNCH_OPTIONS[0];
  const moltraLaunchOption =
    MOLTRA_LAUNCH_OPTIONS.find((option) => option.id === moltraLaunch) ??
    MOLTRA_LAUNCH_OPTIONS[0];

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

  const openrouterKeySourceLabel = view.hasOpenrouterApiKey
    ? view.openrouterKeySource === "environment"
      ? "Environment (OPENROUTER_API_KEY)"
      : "Saved in keychain"
    : "Not set";

  const openrouterKeyStorageWarning = view.openrouterKeyError;

  // Collapsed-card summaries and statuses read the saved view, not the draft
  // form, so they reflect the running configuration until Save.
  const localRunningCount = view.proxy.engines.filter((e) => e.running).length;
  const anyLocalEngineEnabled =
    view.settings.ollamaEnabled ||
    view.settings.radianceEnabled ||
    view.settings.llamacppEnabled ||
    view.settings.vllmEnabled ||
    view.settings.strataEnabled ||
    view.settings.magnitudeEnabled ||
    view.settings.moltraEnabled;
  const deepseekReady = view.hasDeepseekApiKey;
  const openrouterReady = view.hasOpenrouterApiKey;
  const claudeReady = view.claudeDetected || Boolean(claudeStatus?.plan);
  const codexReady = view.codexDetected;
  const copilotReady =
    Boolean(copilotStatus?.detected) ||
    (copilotStatus?.authSource != null && copilotStatus.authSource !== "none");
  const antigravityReady = Boolean(antigravityStatus?.detected);
  const geminiReady = Boolean(geminiStatus?.detected);
  const opencodeReady = Boolean(opencodeStatus?.detected);
  const mistralReady = Boolean(
    mistralKeyStatus !== null &&
    (mistralKeyStatus.standard.configured ||
      mistralKeyStatus.admin.configured ||
      mistralKeyStatus.cookie.configured),
  );
  const frontierConfiguredCount = [
    view.settings.deepseekEnabled && deepseekReady,
    view.settings.openrouterEnabled && openrouterReady,
    view.settings.claudeEnabled && claudeReady,
    view.settings.codexEnabled && codexReady,
    view.settings.copilotEnabled && copilotReady,
    view.settings.antigravityEnabled && antigravityReady,
    view.settings.geminiEnabled && geminiReady,
    view.settings.opencodeEnabled && opencodeReady,
    view.settings.mistralEnabled && mistralReady,
  ].filter(Boolean).length;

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
        {section === "local-ai" ? (
          <div className="space-y-3">
            <p className="px-1 text-xs text-muted">
              {localRunningCount} of {view.proxy.engines.length} engines
              listening
            </p>

            {/* Ollama engine accordion */}
            <ProviderAccordion
              id="ollama"
              title="Ollama"
              icon="ollama"
              iconTileClassName="bg-white/[0.07]"
              status={
                <StatusPill
                  {...localEngineStatus(
                    form.ollamaEnabled,
                    baseline.ollamaEnabled,
                    ollamaLive,
                  )}
                />
              }
              expanded={expandedProvider === "ollama"}
              onToggle={() => toggleProvider("ollama")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Enable Ollama proxy"
                  description="Ollama native (/api/*) and OpenAI-compatible (/v1/*) proxy"
                  checked={form.ollamaEnabled}
                  onChange={(value) => patch("ollamaEnabled", value)}
                />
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
                        className="h-4 w-4"
                      />
                      {copied === "ollama-url" ? "Copied" : "Copy URL"}
                    </button>
                  </div>
                  <code className="mt-2 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                    {ollamaBaseUrl}
                  </code>
                </div>
              ) : null}
            </ProviderAccordion>

            {/* Radiance engine accordion */}
            <ProviderAccordion
              id="radiance"
              title="Radiance"
              icon="radiance"
              iconTileClassName="bg-red-500/10"
              status={
                <StatusPill
                  {...localEngineStatus(
                    form.radianceEnabled,
                    baseline.radianceEnabled,
                    radianceLive,
                  )}
                />
              }
              expanded={expandedProvider === "radiance"}
              onToggle={() => toggleProvider("radiance")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Enable Radiance proxy"
                  description="OpenAI, Anthropic (/v1/messages), and llama-server compatible proxy"
                  checked={form.radianceEnabled}
                  onChange={(value) => patch("radianceEnabled", value)}
                />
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
                          className="h-4 w-4"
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
                          className="h-4 w-4"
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
            </ProviderAccordion>

            {/* llama.cpp engine accordion */}
            <ProviderAccordion
              id="llamacpp"
              title="llama.cpp"
              icon="llamacpp"
              iconTileClassName="bg-[#EE6C1E]/10"
              status={
                <StatusPill
                  {...localEngineStatus(
                    form.llamacppEnabled,
                    baseline.llamacppEnabled,
                    llamacppLive,
                  )}
                />
              }
              expanded={expandedProvider === "llamacpp"}
              onToggle={() => toggleProvider("llamacpp")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Enable llama.cpp proxy"
                  description="llama-server / llama serve compatible proxy (OpenAI /v1, Anthropic /v1/messages, native /completion)"
                  checked={form.llamacppEnabled}
                  onChange={(value) => patch("llamacppEnabled", value)}
                />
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
                          className="h-4 w-4"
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
                          className="h-4 w-4"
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
            </ProviderAccordion>

            {/* vLLM engine accordion */}
            <ProviderAccordion
              id="vllm"
              title="vLLM"
              icon="vllm"
              iconTileClassName="bg-[#FDB515]/10"
              status={
                <StatusPill
                  {...localEngineStatus(
                    form.vllmEnabled,
                    baseline.vllmEnabled,
                    vllmLive,
                  )}
                />
              }
              expanded={expandedProvider === "vllm"}
              onToggle={() => toggleProvider("vllm")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Enable vLLM proxy"
                  description="OpenAI-compatible proxy (/v1/chat/completions, /v1/completions, /v1/responses, /v1/embeddings)"
                  checked={form.vllmEnabled}
                  onChange={(value) => patch("vllmEnabled", value)}
                />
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
                  To capture speed/cache metric run vLLM with below flags, else
                  TokenFlow falls back to estimated speeds and no cache metric.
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
                      className="h-4 w-4"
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
                          className="h-4 w-4"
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
                          className="h-4 w-4"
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
            </ProviderAccordion>

            {/* Strata engine accordion */}
            <ProviderAccordion
              id="strata"
              title="Strata"
              icon="strata"
              iconTileClassName="bg-[#34D399]/10"
              status={
                <StatusPill
                  {...localEngineStatus(
                    form.strataEnabled,
                    baseline.strataEnabled,
                    strataLive,
                  )}
                />
              }
              expanded={expandedProvider === "strata"}
              onToggle={() => toggleProvider("strata")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Enable Strata proxy"
                  description="Proxies Strata's OpenAI, Anthropic, and Responses APIs."
                  checked={form.strataEnabled}
                  onChange={(value) => patch("strataEnabled", value)}
                />
              </div>

              <div className="mt-4 grid gap-4 sm:grid-cols-2">
                <label className="block">
                  <span className="label">Upstream URL</span>
                  <input
                    className="input mt-2"
                    value={form.strataUpstreamUrl}
                    onChange={(event) =>
                      patch("strataUpstreamUrl", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Default: http://127.0.0.1:8080
                  </span>
                </label>

                <label className="block">
                  <span className="label">Proxy port</span>
                  <input
                    type="number"
                    min={1024}
                    max={65535}
                    className="input mt-2"
                    value={form.strataProxyPort}
                    onChange={(event) =>
                      patch("strataProxyPort", Number(event.target.value))
                    }
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    {form.strataEnabled
                      ? "Binds to 127.0.0.1 by default"
                      : "Enable toggle + Save to start"}
                  </span>
                </label>
              </div>

              {strataLive?.error ? (
                <div className="mt-3 flex items-start gap-2 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3">
                  <Icon
                    name="alert"
                    className="mt-0.5 h-4 w-4 shrink-0 text-danger"
                  />
                  <p className="text-xs leading-relaxed text-danger/80">
                    {strataLive.error}
                  </p>
                </div>
              ) : null}

              {/* API-key pass-through notice */}
              <div className="mt-3 flex items-start gap-2 rounded-xl border border-white/[0.08] bg-white/[0.04] px-4 py-3">
                <Icon
                  name="info"
                  className="mt-0.5 h-4 w-4 shrink-0 text-muted"
                />
                <p className="text-xs leading-relaxed text-muted">
                  API keys pass through unchanged — TokenFlow never stores or
                  injects them.
                </p>
              </div>

              {/* Launch command: pick a runtime, then copy */}
              <div className="mt-3">
                <p className="text-xs font-medium text-muted">Launch command</p>
                <div className="mt-2 flex flex-wrap items-center gap-2">
                  <div className="w-1/2 min-w-0">
                    <SelectDropdown
                      value={strataLaunch}
                      onChange={(value) => setStrataLaunch(value)}
                      ariaLabel="Strata launch command"
                      variant="input"
                      groups={[
                        {
                          label: "",
                          options: STRATA_LAUNCH_OPTIONS.map((option) => ({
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
                      void handleCopy(
                        "strata-launch",
                        strataLaunchOption.command,
                      )
                    }
                    className="btn-secondary ml-auto border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                  >
                    <Icon
                      name={copied === "strata-launch" ? "check" : "copy"}
                      className="h-4 w-4"
                    />
                    {copied === "strata-launch" ? "Copied" : "Copy command"}
                  </button>
                </div>
                <pre className="mt-2 whitespace-pre-wrap break-words rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-[11px] leading-relaxed text-muted">
                  {strataLaunchOption.command}
                </pre>
                <p className="mt-1.5 text-[11px] text-slate-600">
                  Commands assume Strata's default port 8080.
                </p>
              </div>

              {form.strataEnabled ? (
                <div className="mt-4 space-y-3 rounded-xl border border-success/20 bg-success/10 px-4 py-3 text-success/80">
                  <div>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <p className="text-xs font-medium text-muted">
                        OpenAI SDKs (/v1/chat/completions, /v1/responses)
                      </p>
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopy("strata-v1", `${strataBaseUrl}/v1`)
                        }
                        className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                      >
                        <Icon
                          name={copied === "strata-v1" ? "check" : "copy"}
                          className="h-4 w-4"
                        />
                        {copied === "strata-v1" ? "Copied" : "Copy /v1"}
                      </button>
                    </div>
                    <code className="mt-1.5 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                      {`${strataBaseUrl}/v1`}
                    </code>
                  </div>

                  <div>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <p className="text-xs font-medium text-muted">
                        Root URL (Strata UI, CLI, /health)
                      </p>
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopy("strata-root", strataBaseUrl)
                        }
                        className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                      >
                        <Icon
                          name={copied === "strata-root" ? "check" : "copy"}
                          className="h-4 w-4"
                        />
                        {copied === "strata-root" ? "Copied" : "Copy URL"}
                      </button>
                    </div>
                    <code className="mt-1.5 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                      {strataBaseUrl}
                    </code>
                  </div>

                  <button
                    type="button"
                    onClick={() => openLink(strataBaseUrl)}
                    className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                  >
                    <Icon name="external" className="h-4 w-4" />
                    Open Strata UI
                  </button>

                  <p className="text-[11px] leading-relaxed text-muted">
                    TokenFlow preserves the Host header, so Strata's UI works
                    through the proxy.
                  </p>
                </div>
              ) : null}
            </ProviderAccordion>

            {/* Magnitude engine accordion */}
            <ProviderAccordion
              id="magnitude"
              title="Magnitude"
              icon="magnitude"
              iconTileClassName="bg-[#18212F]"
              status={
                <StatusPill
                  {...localEngineStatus(
                    form.magnitudeEnabled,
                    baseline.magnitudeEnabled,
                    magnitudeLive,
                  )}
                />
              }
              expanded={expandedProvider === "magnitude"}
              onToggle={() => toggleProvider("magnitude")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Enable Magnitude proxy"
                  description="Proxies Magnitude's OpenAI, Anthropic, and Responses APIs."
                  checked={form.magnitudeEnabled}
                  onChange={(value) => patch("magnitudeEnabled", value)}
                />
              </div>

              <div className="mt-4 grid gap-4 sm:grid-cols-2">
                <label className="block">
                  <span className="label">Upstream URL</span>
                  <input
                    className="input mt-2"
                    value={form.magnitudeUpstreamUrl}
                    onChange={(event) =>
                      patch("magnitudeUpstreamUrl", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Default: http://127.0.0.1:10100
                  </span>
                </label>

                <label className="block">
                  <span className="label">Proxy port</span>
                  <input
                    type="number"
                    min={1024}
                    max={65535}
                    className="input mt-2"
                    value={form.magnitudeProxyPort}
                    onChange={(event) =>
                      patch("magnitudeProxyPort", Number(event.target.value))
                    }
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    {form.magnitudeEnabled
                      ? "Binds to 127.0.0.1 by default"
                      : "Enable toggle + Save to start"}
                  </span>
                </label>
              </div>

              {magnitudeLive?.error ? (
                <div className="mt-3 flex items-start gap-2 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3">
                  <Icon
                    name="alert"
                    className="mt-0.5 h-4 w-4 shrink-0 text-danger"
                  />
                  <p className="text-xs leading-relaxed text-danger/80">
                    {magnitudeLive.error}
                  </p>
                </div>
              ) : null}

              {/* Launch command: pick a runtime, then copy */}
              <div className="mt-3">
                <p className="text-xs font-medium text-muted">Launch command</p>
                <div className="mt-2 flex flex-wrap items-center gap-2">
                  <div className="w-1/2 min-w-0">
                    <SelectDropdown
                      value={magnitudeLaunch}
                      onChange={(value) => setMagnitudeLaunch(value)}
                      ariaLabel="Magnitude launch command"
                      variant="input"
                      groups={[
                        {
                          label: "",
                          options: MAGNITUDE_LAUNCH_OPTIONS.map((option) => ({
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
                      void handleCopy(
                        "magnitude-launch",
                        magnitudeLaunchOption.command,
                      )
                    }
                    className="btn-secondary ml-auto border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                  >
                    <Icon
                      name={copied === "magnitude-launch" ? "check" : "copy"}
                      className="h-4 w-4"
                    />
                    {copied === "magnitude-launch" ? "Copied" : "Copy command"}
                  </button>
                </div>
                <pre className="mt-2 whitespace-pre-wrap break-words rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-[11px] leading-relaxed text-muted">
                  {magnitudeLaunchOption.command}
                </pre>
                <p className="mt-1.5 text-[11px] text-slate-600">
                  Commands assume Magnitude's default port 10100; the Magnitude
                  Desktop app serves the same APIs.
                </p>
              </div>

              {form.magnitudeEnabled ? (
                <div className="mt-4 space-y-3 rounded-xl border border-success/20 bg-success/10 px-4 py-3 text-success/80">
                  <div>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <p className="text-xs font-medium text-muted">
                        OpenAI SDKs (/inference/v1/chat/completions,
                        /inference/v1/responses)
                      </p>
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopy(
                            "magnitude-inference-v1",
                            `${magnitudeBaseUrl}/inference/v1`,
                          )
                        }
                        className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                      >
                        <Icon
                          name={
                            copied === "magnitude-inference-v1"
                              ? "check"
                              : "copy"
                          }
                          className="h-4 w-4"
                        />
                        {copied === "magnitude-inference-v1"
                          ? "Copied"
                          : "Copy /inference/v1"}
                      </button>
                    </div>
                    <code className="mt-1.5 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                      {`${magnitudeBaseUrl}/inference/v1`}
                    </code>
                  </div>

                  <div>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <p className="text-xs font-medium text-muted">
                        Anthropic SDKs (/inference/anthropic/v1/messages)
                      </p>
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopy(
                            "magnitude-inference-anthropic",
                            `${magnitudeBaseUrl}/inference/anthropic`,
                          )
                        }
                        className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                      >
                        <Icon
                          name={
                            copied === "magnitude-inference-anthropic"
                              ? "check"
                              : "copy"
                          }
                          className="h-4 w-4"
                        />
                        {copied === "magnitude-inference-anthropic"
                          ? "Copied"
                          : "Copy /inference/anthropic"}
                      </button>
                    </div>
                    <code className="mt-1.5 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                      {`${magnitudeBaseUrl}/inference/anthropic`}
                    </code>
                  </div>

                  <div>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <p className="text-xs font-medium text-muted">
                        Root URL (Magnitude UI, CLI, /health)
                      </p>
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopy("magnitude-root", magnitudeBaseUrl)
                        }
                        className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                      >
                        <Icon
                          name={copied === "magnitude-root" ? "check" : "copy"}
                          className="h-4 w-4"
                        />
                        {copied === "magnitude-root" ? "Copied" : "Copy URL"}
                      </button>
                    </div>
                    <code className="mt-1.5 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                      {magnitudeBaseUrl}
                    </code>
                  </div>

                  <button
                    type="button"
                    onClick={() => openLink(magnitudeBaseUrl)}
                    className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                  >
                    <Icon name="external" className="h-4 w-4" />
                    Open Magnitude UI
                  </button>

                  <p className="text-[11px] leading-relaxed text-muted">
                    TokenFlow preserves the Host header, so Magnitude's UI works
                    through the proxy.
                  </p>
                </div>
              ) : null}
            </ProviderAccordion>

            {/* Moltra engine accordion */}
            <ProviderAccordion
              id="moltra"
              title="Moltra"
              icon="moltra"
              iconTileClassName="bg-[#0A0A0C]"
              status={
                <StatusPill
                  {...localEngineStatus(
                    form.moltraEnabled,
                    baseline.moltraEnabled,
                    moltraLive,
                  )}
                />
              }
              expanded={expandedProvider === "moltra"}
              onToggle={() => toggleProvider("moltra")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Enable Moltra proxy"
                  description="Proxies Moltra's OpenAI-compatible APIs (/v1/chat/completions, /v1/completions, /v1/embeddings)"
                  checked={form.moltraEnabled}
                  onChange={(value) => patch("moltraEnabled", value)}
                />
              </div>

              <div className="mt-4 grid gap-4 sm:grid-cols-2">
                <label className="block">
                  <span className="label">Upstream URL</span>
                  <input
                    className="input mt-2"
                    value={form.moltraUpstreamUrl}
                    onChange={(event) =>
                      patch("moltraUpstreamUrl", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Default: http://127.0.0.1:8080
                  </span>
                </label>

                <label className="block">
                  <span className="label">Proxy port</span>
                  <input
                    type="number"
                    min={1024}
                    max={65535}
                    className="input mt-2"
                    value={form.moltraProxyPort}
                    onChange={(event) =>
                      patch("moltraProxyPort", Number(event.target.value))
                    }
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    {form.moltraEnabled
                      ? "Binds to 127.0.0.1 by default"
                      : "Enable toggle + Save to start"}
                  </span>
                </label>
              </div>

              {moltraLive?.error ? (
                <div className="mt-3 flex items-start gap-2 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3">
                  <Icon
                    name="alert"
                    className="mt-0.5 h-4 w-4 shrink-0 text-danger"
                  />
                  <p className="text-xs leading-relaxed text-danger/80">
                    {moltraLive.error}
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
                  To capture speed/cache metric run Moltra with below flag, else
                  TokenFlow falls back to estimated speeds and no cache metric.
                </p>
              </div>

              {/* Launch command: pick a variant, then copy */}
              <div className="mt-3">
                <p className="text-xs font-medium text-muted">Launch command</p>
                <div className="mt-2 flex flex-wrap items-center gap-2">
                  <div className="w-1/2 min-w-0">
                    <SelectDropdown
                      value={moltraLaunch}
                      onChange={(value) => setMoltraLaunch(value)}
                      ariaLabel="Moltra launch command"
                      variant="input"
                      groups={[
                        {
                          label: "",
                          options: MOLTRA_LAUNCH_OPTIONS.map((option) => ({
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
                      void handleCopy(
                        "moltra-launch",
                        moltraLaunchOption.command,
                      )
                    }
                    className="btn-secondary ml-auto border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                  >
                    <Icon
                      name={copied === "moltra-launch" ? "check" : "copy"}
                      className="h-4 w-4"
                    />
                    {copied === "moltra-launch" ? "Copied" : "Copy command"}
                  </button>
                </div>
                <pre className="mt-2 whitespace-pre-wrap break-words rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-[11px] leading-relaxed text-muted">
                  {moltraLaunchOption.command}
                </pre>
                <p className="mt-1.5 text-[11px] text-slate-600">
                  Commands assume Moltra's default port 8080 and a GGUF model
                  under models/. If you change --port, update the Upstream URL
                  above to match.
                </p>
              </div>

              {form.moltraEnabled ? (
                <div className="mt-4 space-y-3 rounded-xl border border-success/20 bg-success/10 px-4 py-3 text-success/80">
                  <div>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <p className="text-xs font-medium text-muted">
                        OpenAI SDKs (/v1/chat/completions, /v1/completions,
                        /v1/embeddings)
                      </p>
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopy("moltra-v1", `${moltraBaseUrl}/v1`)
                        }
                        className="btn-secondary border-muted/20 bg-muted/10 text-muted hover:bg-muted/10"
                      >
                        <Icon
                          name={copied === "moltra-v1" ? "check" : "copy"}
                          className="h-4 w-4"
                        />
                        {copied === "moltra-v1" ? "Copied" : "Copy /v1"}
                      </button>
                    </div>
                    <code className="mt-1.5 block truncate rounded-lg bg-black/25 px-2.5 py-1.5 font-mono text-xs text-muted">
                      {`${moltraBaseUrl}/v1`}
                    </code>
                  </div>
                </div>
              ) : null}
            </ProviderAccordion>

            {!anyLocalEngineEnabled ? (
              <div className="rounded-xl border border-dashed border-white/[0.1] px-4 py-8 text-center">
                <p className="text-sm text-muted">
                  No engines are enabled. Expand an engine above and turn on its
                  proxy to start capturing local requests.
                </p>
              </div>
            ) : null}
          </div>
        ) : null}

        {section === "proxy" ? (
          <div className="space-y-3">
            <Section
              title="Proxy Access"
              description="Local engine proxy bind address and LAN posture."
              icon="shield"
              action={
                <StatusPill
                  tone={form.proxyExposeLan ? "success" : "muted"}
                  label={form.proxyExposeLan ? "LAN enabled" : "Loopback only"}
                />
              }
            >
              <p className="text-xs leading-relaxed text-slate-500">
                {form.proxyExposeLan
                  ? "Other devices on your local network can reach enabled proxies."
                  : "Only this device can reach the local proxies."}
              </p>
              <div className="mt-2">
                <Toggle
                  label="Allow local network (LAN) access"
                  description="Bind enabled local engine proxies to 0.0.0.0 so other devices on your local network can reach them. Use only on trusted networks."
                  checked={form.proxyExposeLan}
                  onChange={(value) => patch("proxyExposeLan", value)}
                />
              </div>
              {form.proxyExposeLan ? (
                <div className="mt-3 flex items-start gap-2 rounded-xl border border-success/20 bg-success/10 px-4 py-3">
                  <Icon
                    name="check"
                    className="mt-0.5 h-4 w-4 shrink-0 text-success"
                  />
                  <p className="text-xs leading-relaxed text-success/80">
                    LAN access is on — other devices on your local network can
                    reach the enabled engine proxies.
                  </p>
                </div>
              ) : null}
            </Section>

            <Section
              title="Cross origins"
              description="Allow specific browser or app origins through the TokenFlow proxy."
              icon="shield"
              action={
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() => setCrossOriginsGuideOpen(true)}
                    aria-label="Cross-origin help"
                    title="Cross-origin guide"
                    className="flex h-7 w-7 items-center justify-center rounded-lg text-muted transition hover:bg-white/[0.06] hover:text-ink"
                  >
                    <Icon name="info" className="h-4 w-4" />
                  </button>
                  <StatusPill
                    tone={
                      form.proxyAllowedOrigins.length === 0
                        ? "muted"
                        : "success"
                    }
                    label={
                      form.proxyAllowedOrigins.length === 0
                        ? "Wildcard (*)"
                        : `${form.proxyAllowedOrigins.length} origin${
                            form.proxyAllowedOrigins.length === 1 ? "" : "s"
                          }`
                    }
                  />
                </div>
              }
            >
              <div className="flex items-center gap-2">
                <input
                  type="text"
                  className="input min-w-0 flex-1 font-mono"
                  value={originDraft}
                  onChange={(event) => {
                    setOriginDraft(event.target.value);
                    setOriginError(null);
                  }}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      // Keep Enter from submitting the outer settings form.
                      event.preventDefault();
                      addOrigin();
                    }
                  }}
                  placeholder="e.g. https://*.example.com, http://localhost:*, app://client"
                  aria-label="New cross-origin pattern"
                  spellCheck={false}
                />
                <button
                  type="button"
                  onClick={addOrigin}
                  className="btn-secondary shrink-0 whitespace-nowrap"
                >
                  + Add origin
                </button>
              </div>
              {originError ? (
                <p className="mt-2 text-xs text-danger">{originError}</p>
              ) : null}

              <div className="mt-3 space-y-2">
                {form.proxyAllowedOrigins.length === 0 ? (
                  <div className="rounded-xl border border-dashed border-white/[0.1] px-4 py-6 text-center">
                    <p className="text-xs leading-relaxed text-muted">
                      No specific cross origins configured.
                      <br />
                      TokenFlow currently defaults to "*" (all origins).
                    </p>
                  </div>
                ) : (
                  form.proxyAllowedOrigins.map((origin, index) => (
                    <div
                      key={`${origin}-${index}`}
                      className="flex items-center justify-between gap-3 rounded-xl border border-white/[0.08] bg-white/[0.03] px-3.5 py-2.5"
                    >
                      <span className="min-w-0 truncate font-mono text-xs text-slate-200">
                        {origin}
                      </span>
                      <button
                        type="button"
                        onClick={() => removeOrigin(index)}
                        aria-label={`Remove ${origin}`}
                        className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-muted transition hover:bg-white/[0.06] hover:text-danger"
                      >
                        <Icon name="x" className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  ))
                )}
              </div>
              <p className="mt-3 text-[11px] leading-relaxed text-slate-600">
                Note: Tauri internal origins remain allowed automatically.
              </p>
            </Section>

            <CrossOriginsGuideDialog
              open={crossOriginsGuideOpen}
              onClose={() => setCrossOriginsGuideOpen(false)}
            />
          </div>
        ) : null}

        {section === "frontier-ai" ? (
          <div className="space-y-3">
            <p className="px-1 text-xs text-muted">
              {frontierConfiguredCount} of 9 providers configured
            </p>

            {/* DeepSeek provider accordion */}
            <ProviderAccordion
              id="deepseek"
              title="DeepSeek"
              icon="deepseek"
              iconTileClassName="bg-[#4D6BFE]/10"
              status={
                <StatusPill
                  {...frontierProviderStatus(
                    form.deepseekEnabled,
                    baseline.deepseekEnabled,
                    deepseekReady,
                  )}
                />
              }
              expanded={expandedProvider === "deepseek"}
              onToggle={() => toggleProvider("deepseek")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Enable DeepSeek balance polling"
                  description="Poll the official balance endpoint while a key is configured. Turning this off keeps the saved key but stops network requests."
                  checked={form.deepseekEnabled}
                  onChange={(value) => patch("deepseekEnabled", value)}
                />
              </div>

              <div className="mt-3 flex flex-wrap items-center gap-2">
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
                <button
                  type="button"
                  onClick={() => void handleRefreshStatus()}
                  className="btn-ghost ml-auto shrink-0"
                >
                  <Icon name="refresh" className="h-4 w-4" />
                  Check status
                </button>
              </div>

              {view.deepseekKeySource === "environment" ? (
                <div className="mt-3 rounded-xl border border-warning/15 bg-warning/5 px-3.5 py-2.5 text-[12px] leading-relaxed text-muted">
                  A key from the{" "}
                  <code className="font-mono">DEEPSEEK_API_KEY</code>{" "}
                  environment variable is active and takes precedence over any
                  key saved here.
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
                      <Icon name="refresh" className="h-4 w-4" />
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
                <code className="font-mono text-slate-500">
                  DEEPSEEK_API_KEY
                </code>{" "}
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
                      patch(
                        "deepseekPollIntervalSecs",
                        Number(event.target.value),
                      )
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
                  void openExternal(
                    "https://platform.deepseek.com/api_keys",
                  ).catch((err) => setError(String(err)));
                }}
                className="mt-4 inline-flex items-center gap-1.5 text-xs text-muted transition-colors hover:text-muted"
              >
                Open DeepSeek API keys
                <Icon name="external" className="h-3 w-3" />
              </button>
            </ProviderAccordion>

            {/* OpenRouter provider accordion */}
            <ProviderAccordion
              id="openrouter"
              title="OpenRouter"
              icon="openrouter"
              iconTileClassName="bg-openrouter/10"
              status={
                <StatusPill
                  {...frontierProviderStatus(
                    form.openrouterEnabled,
                    baseline.openrouterEnabled,
                    openrouterReady,
                  )}
                />
              }
              expanded={expandedProvider === "openrouter"}
              onToggle={() => toggleProvider("openrouter")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Track OpenRouter credits & limits"
                  description="Poll the OpenRouter API for account credits, key limits, and spend. Turning this off keeps the saved key but stops network requests."
                  checked={form.openrouterEnabled}
                  onChange={(value) => patch("openrouterEnabled", value)}
                />
              </div>

              <div className="mt-3 flex flex-wrap items-center gap-2">
                <span className="chip">
                  <Icon name="key" className="h-3 w-3" />
                  {openrouterKeySourceLabel}
                </span>
                {openrouterStatus?.latest?.keyType ? (
                  <span className="chip">
                    {openrouterStatus.latest.keyType === "management"
                      ? "Management key"
                      : "Standard API key"}
                  </span>
                ) : null}
                {openrouterStatus?.latest?.planLabel ? (
                  <span className="chip">
                    {openrouterStatus.latest.planLabel}
                  </span>
                ) : null}
                {openrouterStatus?.lastSuccessAt ? (
                  <span className="chip">
                    Last check {formatRelative(openrouterStatus.lastSuccessAt)}
                  </span>
                ) : null}
                <button
                  type="button"
                  onClick={() => void handleRefreshOpenRouterStatus()}
                  className="btn-ghost ml-auto shrink-0"
                >
                  <Icon name="refresh" className="h-4 w-4" />
                  Check status
                </button>
              </div>

              <div className="mt-3 flex items-start gap-2 rounded-xl border border-white/[0.08] bg-white/[0.04] px-4 py-3">
                <Icon
                  name="info"
                  className="mt-0.5 h-4 w-4 shrink-0 text-muted"
                />
                <p className="text-xs leading-relaxed text-muted">
                  Management keys expose account-wide credits through the
                  OpenRouter credits endpoint. Standard keys receive a 403
                  there, so TokenFlow tracks their key limit and spend only.
                </p>
              </div>

              {view.openrouterKeySource === "environment" ? (
                <div className="mt-3 rounded-xl border border-warning/15 bg-warning/5 px-3.5 py-2.5 text-[12px] leading-relaxed text-muted">
                  A key from the{" "}
                  <code className="font-mono">OPENROUTER_API_KEY</code>{" "}
                  environment variable is active and takes precedence over any
                  key saved here.
                </div>
              ) : null}

              {openrouterKeyStorageWarning ? (
                <div className="mt-3 rounded-xl border border-warning/15 bg-warning/5 px-3.5 py-2.5">
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <p className="max-w-3xl text-[12px] leading-relaxed text-warning">
                      {openrouterKeyStorageWarning}
                    </p>
                    <button
                      type="button"
                      onClick={() => void handleRetryOpenrouterKeychain()}
                      disabled={savingOpenrouterKey}
                      className="btn-ghost shrink-0 text-muted"
                    >
                      <Icon name="refresh" className="h-4 w-4" />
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
                    value={openrouterApiKey}
                    onChange={(event) =>
                      setOpenrouterApiKey(event.target.value)
                    }
                    onKeyDown={(event) => {
                      if (event.key === "Enter") {
                        event.preventDefault();
                        void handleSaveOpenRouterKey();
                      }
                    }}
                    placeholder={
                      view.hasOpenrouterApiKey
                        ? "•••••••• (saved)"
                        : "sk-or-v1-…"
                    }
                    autoComplete="off"
                    spellCheck={false}
                  />
                </label>
                <div className="flex gap-2">
                  <button
                    type="button"
                    onClick={() => void handleSaveOpenRouterKey()}
                    disabled={savingOpenrouterKey}
                    className="btn-primary"
                  >
                    {savingOpenrouterKey ? "Saving…" : "Save key"}
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleRemoveOpenRouterKey()}
                    disabled={savingOpenrouterKey || !view.hasOpenrouterApiKey}
                    className="btn-secondary"
                  >
                    Remove
                  </button>
                </div>
              </div>

              <p className="mt-2 text-[11px] leading-relaxed text-slate-600">
                Saved keys are stored in your operating system&apos;s credential
                store. Set{" "}
                <code className="font-mono text-slate-500">
                  OPENROUTER_API_KEY
                </code>{" "}
                instead to keep the key out of persistent storage entirely.
              </p>

              {openrouterStatus?.lastError ? (
                <div className="mb-4 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3">
                  <p className="text-[12px] leading-relaxed text-warning">
                    Last error: {openrouterStatus.lastError}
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
                    value={form.openrouterPollIntervalSecs}
                    onChange={(event) =>
                      patch(
                        "openrouterPollIntervalSecs",
                        Number(event.target.value),
                      )
                    }
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    60–86400. The default of 900 respects API rate limits.
                  </span>
                </label>

                <label className="block">
                  <span className="label">OpenRouter base URL</span>
                  <input
                    className="input mt-2"
                    value={form.openrouterBaseUrl}
                    onChange={(event) =>
                      patch("openrouterBaseUrl", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Defaults to the official OpenRouter API
                    (https://openrouter.ai/api/v1).
                  </span>
                </label>
              </div>

              <button
                type="button"
                onClick={() => {
                  void openExternal(
                    "https://openrouter.ai/settings/keys",
                  ).catch((err) => setError(String(err)));
                }}
                className="mt-4 inline-flex items-center gap-1.5 text-xs text-muted transition-colors hover:text-muted"
              >
                Open OpenRouter API keys
                <Icon name="external" className="h-3 w-3" />
              </button>
            </ProviderAccordion>

            {/* Claude provider accordion */}
            <ProviderAccordion
              id="claude"
              title="Claude"
              icon="claude"
              iconTileClassName="bg-claude/10"
              status={
                <StatusPill
                  {...frontierProviderStatus(
                    form.claudeEnabled,
                    baseline.claudeEnabled,
                    claudeReady,
                  )}
                />
              }
              expanded={expandedProvider === "claude"}
              onToggle={() => toggleProvider("claude")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Track Claude usage"
                  description="Read local JSONL transcripts under your Claude config directory."
                  checked={form.claudeEnabled}
                  onChange={(value) => patch("claudeEnabled", value)}
                />
              </div>

              <div className="mb-4 mt-3 flex flex-wrap items-center gap-2">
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
                <button
                  type="button"
                  onClick={() => {
                    void getClaudeStatus()
                      .then(setClaudeStatus)
                      .catch((err) => setError(String(err)));
                  }}
                  className="btn-ghost ml-auto shrink-0"
                >
                  <Icon name="refresh" className="h-4 w-4" />
                  Check status
                </button>
              </div>

              {claudeStatus?.lastError ? (
                <div className="mb-4 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3 text-[12px] text-warning">
                  Error: {claudeStatus.lastError}
                </div>
              ) : null}

              <div className="mt-3 divide-y divide-white/[0.05]">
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
                      patch(
                        "claudePollIntervalSecs",
                        Number(event.target.value),
                      )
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
            </ProviderAccordion>

            {/* Codex provider accordion */}
            <ProviderAccordion
              id="codex"
              title="Codex"
              icon="codex"
              iconTileClassName="bg-white/[0.07] text-codex"
              status={
                <StatusPill
                  {...frontierProviderStatus(
                    form.codexEnabled,
                    baseline.codexEnabled,
                    codexReady,
                  )}
                />
              }
              expanded={expandedProvider === "codex"}
              onToggle={() => toggleProvider("codex")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Track Codex usage"
                  description="Read local plain-JSONL rollout transcripts under your Codex directory. Recorded history is kept even after sessions are archived."
                  checked={form.codexEnabled}
                  onChange={(value) => patch("codexEnabled", value)}
                />
              </div>

              <div className="mb-4 mt-3 flex flex-wrap items-center gap-2">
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
                <button
                  type="button"
                  onClick={() => {
                    void getCodexStatus()
                      .then(setCodexStatus)
                      .catch((err) => setError(String(err)));
                  }}
                  className="btn-ghost ml-auto shrink-0"
                >
                  <Icon name="refresh" className="h-4 w-4" />
                  Check status
                </button>
              </div>

              {codexStatus?.lastError ? (
                <div className="mb-4 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3 text-[12px] text-warning">
                  Error: {codexStatus.lastError}
                </div>
              ) : null}

              <div className="mt-3 divide-y divide-white/[0.05]">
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
            </ProviderAccordion>

            {/* GitHub Copilot provider accordion */}
            <ProviderAccordion
              id="copilot"
              title="GitHub Copilot"
              icon="copilot"
              iconTileClassName="bg-copilot/10 text-copilot"
              status={
                <StatusPill
                  {...frontierProviderStatus(
                    form.copilotEnabled,
                    baseline.copilotEnabled,
                    copilotReady,
                  )}
                />
              }
              expanded={expandedProvider === "copilot"}
              onToggle={() => toggleProvider("copilot")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Track GitHub Copilot local usage"
                  description="Read VS Code chat transcripts and the ~/.copilot CLI and Desktop stores to chart token usage, cache hit rate, and API value."
                  checked={form.copilotEnabled}
                  onChange={(value) => patch("copilotEnabled", value)}
                />
              </div>

              <div className="mb-1 mt-3 flex flex-wrap items-center gap-2">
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
                <button
                  type="button"
                  onClick={() => void handleRefreshCopilotStatus()}
                  className="btn-ghost ml-auto shrink-0"
                >
                  <Icon name="refresh" className="h-4 w-4" />
                  Check status
                </button>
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
                      <Icon name="refresh" className="h-4 w-4" />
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
                      placeholder={
                        copilotStatus?.resolvedConfigDir ?? "~/.copilot"
                      }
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
                  <code className="font-mono">Enterprise</code>), quota reset
                  date, and live Premium Request / Chat limit meters — works for
                  both Personal and Enterprise accounts.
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
                        patch(
                          "copilotPollIntervalSecs",
                          Number(event.target.value),
                        )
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
                              <code className="font-mono">gh</code> CLI login or
                              a VS Code / Zed Copilot session when available, or
                              you can sign in with GitHub directly.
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
                                <Icon name="copy" className="h-4 w-4" />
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
                          "cancelled" ? null : deviceLogin?.status ===
                          "error" ? (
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
                                <Icon name="github" className="h-4 w-4" />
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
                          Sign-in tokens are stored exclusively in your
                          operating system&apos;s credential store (Keychain /
                          Secret Service / Credential Manager) and never written
                          to disk.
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
                      {view.hasCopilotBillingPat
                        ? "Configured"
                        : "Not configured"}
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
                      Fine-Grained Personal Access Token (PAT) is only for the
                      extra billing breakdown: included-plan discounts and paid
                      overage $, when GitHub exposes them.
                    </div>

                    <button
                      type="button"
                      onClick={() => setPatGuideOpen(true)}
                      className="btn-secondary mt-3"
                    >
                      <Icon name="info" className="h-4 w-4" />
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
                        <span className="label">
                          Monthly overage budget (USD)
                        </span>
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
                          Optional spending cap used for the budget bar;
                          overrides the organization budget when set.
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
                      Used only for billing detail (discounts and paid overage)
                      — the credit balance works without it. The PAT is stored
                      exclusively in your operating system&apos;s credential
                      store and is only ever sent to GitHub&apos;s billing API
                      for the host it was saved for. There is no plaintext
                      fallback.
                    </p>
                  </div>
                ) : null}
              </div>
            </ProviderAccordion>

            {/* Antigravity provider accordion */}
            <ProviderAccordion
              id="antigravity"
              title="Antigravity"
              icon="antigravity"
              iconTileClassName="bg-antigravity/10 text-antigravity"
              status={
                <StatusPill
                  {...(form.antigravityEnabled ===
                    baseline.antigravityEnabled &&
                  form.antigravityEnabled &&
                  antigravityReady
                    ? antigravityProviderStatus(antigravityStatus)
                    : frontierProviderStatus(
                        form.antigravityEnabled,
                        baseline.antigravityEnabled,
                        antigravityReady,
                      ))}
                />
              }
              expanded={expandedProvider === "antigravity"}
              onToggle={() => toggleProvider("antigravity")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Track Antigravity local usage"
                  description="Read local Antigravity conversation stores and agent CLI state to chart token usage, cache hit rate, and API value."
                  checked={form.antigravityEnabled}
                  onChange={(value) => patch("antigravityEnabled", value)}
                />
              </div>

              <div className="mb-1 mt-3 flex flex-wrap items-center gap-2">
                <span className="chip">
                  Detected: {antigravityStatus?.detected ? "Yes" : "No"}
                </span>
                <span className="chip">
                  Sources: {antigravityStatus?.sourcesFound ? "Found" : "None"}
                </span>
                <span className="chip">
                  CLI: {antigravityStatus?.cliFound ? "Detected" : "Not found"}
                </span>
                {antigravityStatus?.plan ? (
                  <span className="chip">Plan: {antigravityStatus.plan}</span>
                ) : null}
                <span className="chip">
                  Limits: {antigravityStatus?.limitsStatus ?? "not_configured"}
                </span>
                {antigravityStatus?.signedIn ? (
                  <span className="chip">Signed in</span>
                ) : null}
                {antigravityStatus?.lastSuccessAt ? (
                  <span className="chip">
                    Last check:{" "}
                    {formatRelative(antigravityStatus.lastSuccessAt)}
                  </span>
                ) : null}
                <div className="ml-auto flex shrink-0 items-center gap-2">
                  <button
                    type="button"
                    onClick={() => void handleScanNow("antigravity")}
                    disabled={scanningProvider === "antigravity"}
                    className="btn-ghost"
                  >
                    <Icon
                      name="refresh"
                      className={`h-4 w-4 ${scanningProvider === "antigravity" ? "animate-spin" : ""}`}
                    />
                    {scanningProvider === "antigravity"
                      ? "Scanning…"
                      : "Scan now"}
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleRefreshAntigravityStatus()}
                    className="btn-ghost"
                  >
                    <Icon name="refresh" className="h-4 w-4" />
                    Check status
                  </button>
                </div>
              </div>

              {antigravityStatus?.lastError ? (
                <div className="mb-4 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3 text-[12px] text-warning">
                  Error: {antigravityStatus.lastError}
                </div>
              ) : null}

              <CopilotSubPanel
                title="Local usage tracking"
                description="Parse Antigravity conversation databases locally only. Nothing is uploaded anywhere."
              >
                <label className="block">
                  <span className="label">Antigravity config directory</span>
                  <input
                    className="input mt-2"
                    value={form.antigravityConfigDir}
                    placeholder={
                      antigravityStatus?.resolvedConfigDir ??
                      "~/.gemini/antigravity"
                    }
                    onChange={(event) =>
                      patch("antigravityConfigDir", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Leave empty to auto-discover the Antigravity config roots.
                  </span>
                </label>
              </CopilotSubPanel>

              <CopilotSubPanel
                title="Quota limits (RPC → CLI → Google sign-in)"
                description="Optional network quota tracking via the local Antigravity RPC, the agy CLI, or a Google sign-in."
              >
                <div className="rounded-xl border border-antigravity/20 bg-antigravity/[0.05] px-3.5 py-2.5 text-[12px] leading-relaxed text-slate-300">
                  <strong className="font-semibold text-antigravity">
                    What this unlocks:
                  </strong>{" "}
                  live quota meters for Antigravity model groups. The poller
                  tries the local RPC first, then the{" "}
                  <code className="font-mono">agy</code> CLI, then the Google
                  OAuth credential — in the order selected below.
                </div>

                <div className="mt-2 divide-y divide-white/[0.05]">
                  <Toggle
                    label="Enable Antigravity quota limit tracking"
                    description="Poll the selected quota source for live limit windows. Requires one of the credential sources below."
                    checked={form.antigravityLimitsEnabled}
                    onChange={(value) =>
                      patch("antigravityLimitsEnabled", value)
                    }
                  />
                </div>

                <div className="mt-4 grid gap-4 sm:grid-cols-2">
                  <div className="block">
                    <span className="label">Quota source</span>
                    <div className="mt-2">
                      <SelectDropdown
                        value={form.antigravityQuotaSource}
                        onChange={(value) =>
                          patch("antigravityQuotaSource", value)
                        }
                        ariaLabel="Antigravity quota source"
                        variant="input"
                        groups={[
                          {
                            label: "",
                            options: [
                              {
                                value: "auto",
                                label: "Auto (RPC → CLI → OAuth)",
                              },
                              {
                                value: "rpc",
                                label: "Local RPC only",
                              },
                              {
                                value: "cli",
                                label: "CLI (agy) only",
                              },
                              {
                                value: "oauth",
                                label: "Google sign-in only",
                              },
                            ],
                          },
                        ]}
                      />
                    </div>
                  </div>

                  <label className="block">
                    <span className="label">Quota check interval</span>
                    <input
                      type="number"
                      min={60}
                      max={3600}
                      className="input mt-2"
                      value={form.antigravityPollIntervalSecs}
                      onChange={(event) =>
                        patch(
                          "antigravityPollIntervalSecs",
                          Number(event.target.value),
                        )
                      }
                    />
                    <span className="mt-1.5 block text-[11px] text-slate-600">
                      Seconds between checks (60–3600).
                    </span>
                  </label>
                </div>

                <div className="mt-4 rounded-xl border border-white/[0.06] bg-white/[0.02] p-4">
                  {(() => {
                    const authSource = antigravityStatus?.authSource ?? "none";
                    const accountLabel =
                      antigravityStatus?.accountEmail ?? null;
                    const loginActive =
                      antigravityLogin !== null &&
                      (antigravityLogin.status === "waiting_for_browser" ||
                        antigravityLogin.status === "exchanging");
                    return (
                      <>
                        {form.antigravityEnabled &&
                        authSource === "none" &&
                        !antigravityStatus?.signedIn ? (
                          <div className="rounded-xl border border-warning/25 bg-warning/10 px-3.5 py-2.5">
                            <p className="text-[12px] font-medium text-warning">
                              No Antigravity quota credential found on this
                              machine.
                            </p>
                            <p className="mt-1 text-[11px] leading-relaxed text-slate-400">
                              No Antigravity login was detected. Sign in with
                              the Antigravity CLI/IDE/App, or use the Google
                              sign-in below, to enable quota polling. Local
                              token usage is tracked regardless.
                            </p>
                          </div>
                        ) : (
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="inline-flex items-center gap-1.5 rounded-full border border-success/25 bg-success/10 px-2.5 py-1 text-[11px] font-medium text-success">
                              <span className="h-1.5 w-1.5 rounded-full bg-success" />
                              {accountLabel
                                ? `Auto-detected (${accountLabel})`
                                : authSource === "keychain_oauth" ||
                                    antigravityStatus?.signedIn
                                  ? "Signed in with Google"
                                  : "Auto-detected"}
                            </span>
                          </div>
                        )}

                        {loginActive ? (
                          <div className="mt-3 rounded-xl border border-antigravity/25 bg-antigravity/[0.06] p-4">
                            <p className="text-[12px] text-slate-300">
                              Complete the sign-in in the browser window that
                              just opened.
                            </p>
                            <p className="mt-2 flex items-center gap-1.5 text-[11px] text-muted">
                              <Icon
                                name="refresh"
                                className="h-3 w-3 animate-spin"
                              />
                              {antigravityLogin?.status === "exchanging"
                                ? "Exchanging the authorization code…"
                                : "Waiting for Google authorization…"}
                            </p>
                            <button
                              type="button"
                              onClick={() =>
                                void handleCancelGoogleLogin("antigravity")
                              }
                              className="btn-secondary mt-3"
                            >
                              Cancel
                            </button>
                          </div>
                        ) : antigravityLogin?.status === "succeeded" ? (
                          <p className="mt-3 text-[12px] text-success">
                            Signed in
                            {antigravityLogin.accountEmail
                              ? ` as ${antigravityLogin.accountEmail}`
                              : ""}
                            . Quota tracking is enabled — save the settings to
                            apply.
                          </p>
                        ) : antigravityLogin?.status ===
                          "cancelled" ? null : antigravityLogin?.status ===
                          "failed" ? (
                          <p className="mt-3 text-[12px] text-danger">
                            {antigravityLogin.error ?? "Sign-in failed."}
                          </p>
                        ) : null}

                        {!loginActive &&
                        (!antigravityStatus?.signedIn ||
                          antigravityStatus?.authSource === "none") ? (
                          <div className="mt-3 flex flex-wrap gap-2">
                            <button
                              type="button"
                              onClick={() =>
                                void handleStartGoogleLogin("antigravity")
                              }
                              disabled={googleLoginStarting}
                              className="btn-primary"
                            >
                              <Icon name="google" className="h-4 w-4" />
                              {googleLoginStarting
                                ? "Starting…"
                                : "Sign in with Google"}
                            </button>
                            {antigravityStatus?.signedIn ? (
                              <button
                                type="button"
                                onClick={() =>
                                  void handleSignOutGoogle("antigravity")
                                }
                                disabled={googleLoginStarting}
                                className="btn-secondary"
                              >
                                Sign out
                              </button>
                            ) : null}
                          </div>
                        ) : null}

                        <p className="mt-3 text-[11px] leading-relaxed text-slate-600">
                          TokenFlow auto-detects Antigravity&apos;s own
                          CLI/IDE/App login (read-only from your OS credential
                          store). This optional Google sign-in is a fallback;
                          its tokens are stored exclusively in the OS credential
                          store (Keychain / Secret Service / Credential Manager)
                          and never written to disk.
                        </p>
                      </>
                    );
                  })()}
                </div>
              </CopilotSubPanel>
            </ProviderAccordion>

            {/* Gemini CLI provider accordion */}
            <ProviderAccordion
              id="gemini"
              title="Gemini CLI"
              icon="gemini"
              iconTileClassName="bg-gemini/10 text-gemini"
              status={
                <StatusPill
                  {...(form.geminiEnabled === baseline.geminiEnabled &&
                  form.geminiEnabled &&
                  geminiReady
                    ? geminiProviderStatus(geminiStatus)
                    : frontierProviderStatus(
                        form.geminiEnabled,
                        baseline.geminiEnabled,
                        geminiReady,
                      ))}
                />
              }
              expanded={expandedProvider === "gemini"}
              onToggle={() => toggleProvider("gemini")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Track Gemini CLI local usage"
                  description="Read Gemini CLI session files under the CLI home directory to chart token usage, cache hit rate, and API value."
                  checked={form.geminiEnabled}
                  onChange={(value) => patch("geminiEnabled", value)}
                />
              </div>

              <div className="mb-1 mt-3 flex flex-wrap items-center gap-2">
                <span className="chip">
                  Detected: {geminiStatus?.detected ? "Yes" : "No"}
                </span>
                <span className="chip">
                  Local creds:{" "}
                  {geminiStatus?.localCredsFound ? "Found" : "Not found"}
                </span>
                {geminiStatus?.plan ? (
                  <span className="chip">Plan: {geminiStatus.plan}</span>
                ) : null}
                <span className="chip">
                  Limits: {geminiStatus?.limitsStatus ?? "not_configured"}
                </span>
                {geminiStatus?.signedIn ? (
                  <span className="chip">Signed in</span>
                ) : null}
                {geminiStatus?.lastSuccessAt ? (
                  <span className="chip">
                    Last check: {formatRelative(geminiStatus.lastSuccessAt)}
                  </span>
                ) : null}
                <div className="ml-auto flex shrink-0 items-center gap-2">
                  <button
                    type="button"
                    onClick={() => void handleScanNow("gemini")}
                    disabled={scanningProvider === "gemini"}
                    className="btn-ghost"
                  >
                    <Icon
                      name="refresh"
                      className={`h-4 w-4 ${scanningProvider === "gemini" ? "animate-spin" : ""}`}
                    />
                    {scanningProvider === "gemini" ? "Scanning…" : "Scan now"}
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleRefreshGeminiStatus()}
                    className="btn-ghost"
                  >
                    <Icon name="refresh" className="h-4 w-4" />
                    Check status
                  </button>
                </div>
              </div>

              {geminiStatus?.lastError ? (
                <div className="mb-4 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3 text-[12px] text-warning">
                  Error: {geminiStatus.lastError}
                </div>
              ) : null}

              <CopilotSubPanel
                title="Local usage tracking"
                description="Parse Gemini CLI JSON/JSONL session files locally only. Nothing is uploaded anywhere."
              >
                <label className="block">
                  <span className="label">
                    Gemini CLI home (GEMINI_CLI_HOME)
                  </span>
                  <input
                    className="input mt-2"
                    value={form.geminiConfigDir}
                    placeholder={geminiStatus?.resolvedConfigDir ?? "~/.gemini"}
                    onChange={(event) =>
                      patch("geminiConfigDir", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Leave empty to use $GEMINI_CLI_HOME or ~/.gemini.
                  </span>
                </label>
              </CopilotSubPanel>

              <CopilotSubPanel
                title="Quota limits (local creds or Google sign-in)"
                description="Optional network quota tracking via the CLI's own OAuth credentials or a TokenFlow Google sign-in."
              >
                <div className="rounded-xl border border-gemini/20 bg-gemini/[0.05] px-3.5 py-2.5 text-[12px] leading-relaxed text-slate-300">
                  <strong className="font-semibold text-gemini">
                    What this unlocks:
                  </strong>{" "}
                  live Cloud Code Assist quota meters for Gemini models. The
                  poller reuses the CLI&apos;s local{" "}
                  <code className="font-mono">oauth_creds.json</code> when
                  present, otherwise a TokenFlow-managed Google sign-in.
                </div>

                <div className="mt-2 divide-y divide-white/[0.05]">
                  <Toggle
                    label="Enable Gemini quota limit tracking"
                    description="Poll the quota endpoint for live limit windows. Requires local CLI credentials or a Google sign-in."
                    checked={form.geminiLimitsEnabled}
                    onChange={(value) => patch("geminiLimitsEnabled", value)}
                  />
                </div>

                <div className="mt-4 grid gap-4 sm:grid-cols-2">
                  <label className="block">
                    <span className="label">Quota check interval</span>
                    <input
                      type="number"
                      min={60}
                      max={3600}
                      className="input mt-2"
                      value={form.geminiPollIntervalSecs}
                      onChange={(event) =>
                        patch(
                          "geminiPollIntervalSecs",
                          Number(event.target.value),
                        )
                      }
                    />
                    <span className="mt-1.5 block text-[11px] text-slate-600">
                      Seconds between checks (60–3600).
                    </span>
                  </label>
                </div>

                <div className="mt-4 rounded-xl border border-white/[0.06] bg-white/[0.02] p-4">
                  {(() => {
                    const authSource = geminiStatus?.authSource ?? "none";
                    const accountLabel = geminiStatus?.accountEmail ?? null;
                    const loginActive =
                      geminiLogin !== null &&
                      (geminiLogin.status === "waiting_for_browser" ||
                        geminiLogin.status === "exchanging");
                    return (
                      <>
                        {form.geminiEnabled &&
                        authSource === "none" &&
                        !geminiStatus?.signedIn ? (
                          <div className="rounded-xl border border-warning/25 bg-warning/10 px-3.5 py-2.5">
                            <p className="text-[12px] font-medium text-warning">
                              No Gemini quota credential found on this machine.
                            </p>
                            <p className="mt-1 text-[11px] leading-relaxed text-slate-400">
                              Quota polling needs the CLI&apos;s local{" "}
                              <code className="font-mono">
                                oauth_creds.json
                              </code>{" "}
                              or a Google sign-in. Local token usage is tracked
                              regardless.
                            </p>
                          </div>
                        ) : (
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="inline-flex items-center gap-1.5 rounded-full border border-success/25 bg-success/10 px-2.5 py-1 text-[11px] font-medium text-success">
                              <span className="h-1.5 w-1.5 rounded-full bg-success" />
                              {accountLabel
                                ? `Auto-detected (${accountLabel})`
                                : authSource === "keychain_oauth" ||
                                    geminiStatus?.signedIn
                                  ? "Signed in with Google"
                                  : "Auto-detected"}
                            </span>
                          </div>
                        )}

                        {loginActive ? (
                          <div className="mt-3 rounded-xl border border-gemini/25 bg-gemini/[0.06] p-4">
                            <p className="text-[12px] text-slate-300">
                              Complete the sign-in in the browser window that
                              just opened.
                            </p>
                            <p className="mt-2 flex items-center gap-1.5 text-[11px] text-muted">
                              <Icon
                                name="refresh"
                                className="h-3 w-3 animate-spin"
                              />
                              {geminiLogin?.status === "exchanging"
                                ? "Exchanging the authorization code…"
                                : "Waiting for Google authorization…"}
                            </p>
                            <button
                              type="button"
                              onClick={() =>
                                void handleCancelGoogleLogin("gemini")
                              }
                              className="btn-secondary mt-3"
                            >
                              Cancel
                            </button>
                          </div>
                        ) : geminiLogin?.status === "succeeded" ? (
                          <p className="mt-3 text-[12px] text-success">
                            Signed in
                            {geminiLogin.accountEmail
                              ? ` as ${geminiLogin.accountEmail}`
                              : ""}
                            . Quota tracking is enabled — save the settings to
                            apply.
                          </p>
                        ) : geminiLogin?.status ===
                          "cancelled" ? null : geminiLogin?.status ===
                          "failed" ? (
                          <p className="mt-3 text-[12px] text-danger">
                            {geminiLogin.error ?? "Sign-in failed."}
                          </p>
                        ) : null}

                        {!loginActive ? (
                          <div className="mt-3 flex flex-wrap gap-2">
                            {!geminiStatus?.signedIn ? (
                              <button
                                type="button"
                                onClick={() =>
                                  void handleStartGoogleLogin("gemini")
                                }
                                disabled={googleLoginStarting}
                                className="btn-primary"
                              >
                                <Icon name="google" className="h-4 w-4" />
                                {googleLoginStarting
                                  ? "Starting…"
                                  : "Sign in with Google"}
                              </button>
                            ) : null}
                            {geminiStatus?.signedIn ||
                            geminiStatus?.accountEmail ||
                            geminiStatus?.authSource === "shared_session" ? (
                              <button
                                type="button"
                                onClick={() =>
                                  void handleSignOutGoogle("gemini")
                                }
                                disabled={googleLoginStarting}
                                className="btn-secondary"
                              >
                                Remove sign-in
                              </button>
                            ) : null}
                          </div>
                        ) : null}

                        <p className="mt-3 text-[11px] leading-relaxed text-slate-600">
                          Google sign-in tokens are stored exclusively in your
                          operating system&apos;s credential store (Keychain /
                          Secret Service / Credential Manager) and never written
                          to disk.
                        </p>
                      </>
                    );
                  })()}
                </div>
              </CopilotSubPanel>
            </ProviderAccordion>

            {/* OpenCode provider accordion */}
            <ProviderAccordion
              id="opencode"
              title="OpenCode"
              icon="opencode"
              iconTileClassName="bg-white/[0.08] text-opencode ring-1 ring-white/15"
              status={
                <StatusPill
                  {...(form.opencodeEnabled === baseline.opencodeEnabled &&
                  form.opencodeEnabled &&
                  opencodeReady
                    ? openCodeProviderStatus(opencodeStatus)
                    : frontierProviderStatus(
                        form.opencodeEnabled,
                        baseline.opencodeEnabled,
                        opencodeReady,
                      ))}
                />
              }
              expanded={expandedProvider === "opencode"}
              onToggle={() => toggleProvider("opencode")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Track OpenCode usage"
                  description="Read the local OpenCode SQLite store (opencode.db) read-only to chart token usage, cache hit rate, and API value."
                  checked={form.opencodeEnabled}
                  onChange={(value) => patch("opencodeEnabled", value)}
                />
              </div>

              <div className="mb-1 mt-3 flex flex-wrap items-center gap-2">
                <span className="chip">
                  Detected: {opencodeStatus?.detected ? "Yes" : "No"}
                </span>
                <span className="chip">
                  Credential: {opencodeStatus?.credentialSource ?? "none"}
                </span>
                {opencodeStatus?.planLabel ? (
                  <span className="chip">Plan: {opencodeStatus.planLabel}</span>
                ) : null}
                <span className="chip">
                  Limits: {opencodeStatus?.limitsStatus ?? "not_configured"}
                </span>
                {opencodeStatus?.lastSuccessAt ? (
                  <span className="chip">
                    Last check: {formatRelative(opencodeStatus.lastSuccessAt)}
                  </span>
                ) : null}
                <div className="ml-auto flex shrink-0 items-center gap-2">
                  <button
                    type="button"
                    onClick={() => void handleScanNow("opencode")}
                    disabled={scanningProvider === "opencode"}
                    className="btn-ghost"
                  >
                    <Icon
                      name="refresh"
                      className={`h-4 w-4 ${scanningProvider === "opencode" ? "animate-spin" : ""}`}
                    />
                    {scanningProvider === "opencode" ? "Scanning…" : "Scan now"}
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleRefreshOpenCodeStatus()}
                    className="btn-ghost"
                  >
                    <Icon name="refresh" className="h-4 w-4" />
                    Check status
                  </button>
                </div>
              </div>

              {opencodeStatus?.lastError ? (
                <div className="mb-2 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3 text-[12px] text-warning">
                  Limits error: {opencodeStatus.lastError}
                </div>
              ) : null}
              {opencodeStatus?.billingLastError ? (
                <div className="mb-4 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3 text-[12px] text-warning">
                  Billing error: {opencodeStatus.billingLastError}
                </div>
              ) : null}
              <div className="mt-3 divide-y divide-white/[0.05]">
                <Toggle
                  label="Use OpenCode sign-in for exact limits"
                  description="Poll the OpenCode Zen usage API for live Go quota windows when a Go plan is active."
                  checked={form.opencodeLimitsEnabled}
                  onChange={(value) => patch("opencodeLimitsEnabled", value)}
                />
              </div>

              <div className="mt-3 divide-y divide-white/[0.05]">
                <Toggle
                  label="Track OpenCode Zen credit balance"
                  description="Poll the Console billing API and persist a balance sample for the trend chart."
                  checked={form.opencodeBillingEnabled}
                  onChange={(value) => patch("opencodeBillingEnabled", value)}
                />
              </div>

              <div className="mt-4 grid gap-4 sm:grid-cols-2">
                <label className="block sm:col-span-2">
                  <span className="label">OpenCode data directory</span>
                  <input
                    className="input mt-2"
                    value={form.opencodeConfigDir}
                    placeholder={
                      opencodeStatus?.resolvedDataDir ??
                      "~/.local/share/opencode"
                    }
                    onChange={(event) =>
                      patch("opencodeConfigDir", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Leave empty to auto-detect the OpenCode data directory
                    (opencode.db, or the legacy auth.json store).
                  </span>
                </label>

                <label className="block">
                  <span className="label">Quota check interval</span>
                  <input
                    type="number"
                    min={60}
                    max={3600}
                    className="input mt-2"
                    value={form.opencodePollIntervalSecs}
                    onChange={(event) =>
                      patch(
                        "opencodePollIntervalSecs",
                        Number(event.target.value),
                      )
                    }
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Seconds between checks (60–3600).
                  </span>
                </label>

                <label className="block">
                  <span className="label">Billing check interval</span>
                  <input
                    type="number"
                    min={60}
                    max={3600}
                    className="input mt-2"
                    value={form.opencodeBillingPollIntervalSecs}
                    onChange={(event) =>
                      patch(
                        "opencodeBillingPollIntervalSecs",
                        Number(event.target.value),
                      )
                    }
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Seconds between checks (60–3600).
                  </span>
                </label>

                <label className="block sm:col-span-2">
                  <span className="label">Workspace / org ID override</span>
                  <input
                    className="input mt-2"
                    value={form.opencodeWorkspaceId}
                    placeholder="Auto-resolve from the login"
                    onChange={(event) =>
                      patch("opencodeWorkspaceId", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Leave empty to resolve the org automatically.
                  </span>
                </label>
              </div>

              <div className="mt-4 rounded-xl border border-white/[0.06] bg-white/[0.02] p-4">
                {opencodeStatus &&
                opencodeStatus.credentialSource !== "none" ? (
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="inline-flex items-center gap-1.5 rounded-full border border-success/25 bg-success/10 px-2.5 py-1 text-[11px] font-medium text-success">
                      <span className="h-1.5 w-1.5 rounded-full bg-success" />
                      {opencodeStatus.accountEmail
                        ? `Auto-detected (${opencodeStatus.accountEmail})`
                        : opencodeStatus.credentialSource === "oauth"
                          ? "Auto-detected (OpenCode login)"
                          : opencodeStatus.credentialSource === "go_key"
                            ? "Auto-detected (Go API key)"
                            : opencodeStatus.credentialSource === "cookie"
                              ? "Auto-detected (Console cookie)"
                              : `Credential source: ${opencodeStatus.credentialSource}`}
                    </span>
                  </div>
                ) : (
                  <div className="rounded-xl border border-warning/25 bg-warning/10 px-3.5 py-2.5">
                    <p className="text-[12px] font-medium text-warning">
                      No OpenCode credential found on this machine.
                    </p>
                    <p className="mt-1 text-[11px] leading-relaxed text-slate-400">
                      Local token usage is tracked from the SQLite store
                      regardless. Billing sampling needs an OpenCode login, Go
                      API key, or Console cookie — stored below in the OS
                      keychain when provided.
                    </p>
                  </div>
                )}

                <label className="mt-4 block">
                  <span className="label">OpenCode Go API key (optional)</span>
                  <div className="mt-2 flex gap-2">
                    <input
                      className="input min-w-0 flex-1"
                      type="password"
                      value={opencodeApiKeyDraft}
                      onChange={(event) =>
                        setOpencodeApiKeyDraft(event.target.value)
                      }
                      placeholder={
                        view.hasOpencodeApiKey
                          ? "Stored in the OS keychain"
                          : "Paste a Go API key"
                      }
                      spellCheck={false}
                      autoComplete="off"
                    />
                    <button
                      type="button"
                      onClick={() => void handleSaveOpenCodeApiKey()}
                      disabled={
                        opencodeKeySaving ||
                        (opencodeApiKeyDraft.trim().length === 0 &&
                          !view.hasOpencodeApiKey)
                      }
                      className="btn-secondary shrink-0"
                    >
                      {opencodeKeySaving ? "Saving…" : "Save"}
                    </button>
                  </div>
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Stored in the OS keychain only. Optional fallback credential
                    for Go quota polling; save an empty value to remove it.
                  </span>
                </label>

                <label className="mt-4 block">
                  <span className="label">
                    OpenCode Console cookie (optional)
                  </span>
                  <div className="mt-2 flex gap-2">
                    <input
                      className="input min-w-0 flex-1"
                      type="password"
                      value={opencodeCookieDraft}
                      onChange={(event) =>
                        setOpencodeCookieDraft(event.target.value)
                      }
                      placeholder={
                        view.hasOpencodeConsoleCookie
                          ? "Stored in the OS keychain"
                          : "Paste a Console session cookie"
                      }
                      spellCheck={false}
                      autoComplete="off"
                    />
                    <button
                      type="button"
                      onClick={() => void handleSaveOpenCodeCookie()}
                      disabled={
                        opencodeCookieSaving ||
                        (opencodeCookieDraft.trim().length === 0 &&
                          !view.hasOpencodeConsoleCookie)
                      }
                      className="btn-secondary shrink-0"
                    >
                      {opencodeCookieSaving ? "Saving…" : "Save"}
                    </button>
                  </div>
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Stored in the OS keychain only. Used as a billing fallback
                    when the local login cannot reach the Console API; save an
                    empty value to remove it.
                  </span>
                </label>
              </div>
            </ProviderAccordion>

            {/* Mistra provider accordion */}
            <ProviderAccordion
              id="mistral"
              title="Mistral"
              icon="mistral"
              iconTileClassName="bg-mistral/10"
              status={
                <StatusPill
                  {...frontierProviderStatus(
                    form.mistralEnabled,
                    baseline.mistralEnabled,
                    mistralReady,
                  )}
                />
              }
              expanded={expandedProvider === "mistral"}
              onToggle={() => toggleProvider("mistral")}
            >
              <div className="border-b border-white/[0.05] pb-1">
                <Toggle
                  label="Track Mistral Vibe usage"
                  description="Read the local Mistral Vibe session store ($VIBE_HOME/logs/session) read-only to chart token usage, cache hit rate, and API value."
                  checked={form.mistralEnabled}
                  onChange={(value) => patch("mistralEnabled", value)}
                />
              </div>

              {form.mistralEnabled &&
              !mistralReady &&
              !coreSnapshot?.mistral ? (
                <div className="mt-3 rounded-xl border border-warning/25 bg-warning/10 px-3.5 py-2.5">
                  <p className="text-[12px] font-medium text-warning">
                    No Mistral Vibe session store or API credential found on
                    this machine.
                  </p>
                  <p className="mt-1 text-[11px] leading-relaxed text-slate-400">
                    Local usage tracking needs Mistral Vibe installed
                    ($VIBE_HOME/logs/session). Billing and quota polling
                    additionally needs a Mistral API key configured below.
                  </p>
                </div>
              ) : null}

              <div className="mt-3 flex flex-wrap items-center gap-2">
                <span className="chip">
                  <Icon name="key" className="h-3 w-3" />
                  Standard: {mistralSlotLabel(mistralKeyStatus?.standard)}
                </span>
                <span className="chip">
                  Admin: {mistralSlotLabel(mistralKeyStatus?.admin)}
                </span>
                <span className="chip">
                  Cookie: {mistralSlotLabel(mistralKeyStatus?.cookie)}
                </span>
                {coreSnapshot?.mistralBalance ? (
                  <span className="chip">
                    Last synced{" "}
                    {formatRelative(coreSnapshot.mistralBalance.sampleAt)}
                  </span>
                ) : null}
                <button
                  type="button"
                  onClick={() => void handleRefreshMistralStatus()}
                  className="btn-ghost ml-auto shrink-0"
                >
                  <Icon name="refresh" className="h-4 w-4" />
                  Check status
                </button>
              </div>

              {coreSnapshot?.mistral?.limits.error ? (
                <div className="mb-2 mt-3 rounded-xl border border-danger/20 bg-danger/10 px-4 py-3 text-[12px] text-warning">
                  Limits error: {coreSnapshot.mistral.limits.error}
                </div>
              ) : null}

              <div className="mt-3 divide-y divide-white/[0.05]">
                <Toggle
                  label="Poll live limits & billing"
                  description="Poll the Mistral API for Vibe quota windows, included budgets, wallet credits, and org spending when a credential is configured."
                  checked={form.mistralLimitsEnabled}
                  onChange={(value) => patch("mistralLimitsEnabled", value)}
                />
              </div>

              <div className="mt-4 grid gap-4 sm:grid-cols-2">
                <label className="block sm:col-span-2">
                  <span className="label">Mistral Vibe session directory</span>
                  <input
                    className="input mt-2"
                    value={form.mistralVibeConfigDir}
                    placeholder="$VIBE_HOME/logs/session"
                    onChange={(event) =>
                      patch("mistralVibeConfigDir", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Leave empty to auto-detect the Mistral Vibe session
                    directory.
                  </span>
                </label>

                <label className="block">
                  <span className="label">Polling interval (seconds)</span>
                  <input
                    type="number"
                    min={60}
                    max={86400}
                    className="input mt-2"
                    value={form.mistralPollIntervalSecs}
                    onChange={(event) =>
                      patch(
                        "mistralPollIntervalSecs",
                        Number(event.target.value),
                      )
                    }
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    60–86400. The default of 900 respects API rate limits.
                  </span>
                </label>

                <label className="block">
                  <span className="label">Mistral base URL</span>
                  <input
                    className="input mt-2"
                    value={form.mistralBaseUrl}
                    onChange={(event) =>
                      patch("mistralBaseUrl", event.target.value)
                    }
                    spellCheck={false}
                  />
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Defaults to the official Mistral API
                    (https://api.mistral.ai). HTTPS is required except for
                    localhost testing.
                  </span>
                </label>
              </div>

              <div className="mt-4 rounded-xl border border-white/[0.06] bg-white/[0.02] p-4">
                {(() => {
                  const standard = mistralKeyStatus?.standard;
                  const autoDetected =
                    standard?.configured === true &&
                    (mistralSlotIsVibeManaged(standard) ||
                      standard.source === "environment");
                  if (!autoDetected) return null;
                  const email =
                    standard?.accountEmail ??
                    coreSnapshot?.mistral?.limits?.accountEmail ??
                    null;
                  return (
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="inline-flex items-center gap-1.5 rounded-full border border-success/25 bg-success/10 px-2.5 py-1 text-[11px] font-medium text-success">
                        <span className="h-1.5 w-1.5 rounded-full bg-success" />
                        {email ? `Auto-detected (${email})` : "Auto-detected"}
                      </span>
                    </div>
                  );
                })()}

                <label className="mt-4 block">
                  <span className="label">Standard API key</span>
                  <div className="mt-2 flex gap-2">
                    <input
                      className="input min-w-0 flex-1"
                      type="password"
                      value={mistralApiKeyDraft}
                      onChange={(event) =>
                        setMistralApiKeyDraft(event.target.value)
                      }
                      placeholder={
                        mistralKeyStatus?.standard.configured
                          ? `•••••••• (${mistralSlotLabel(mistralKeyStatus.standard)})`
                          : "Paste a Mistral API key"
                      }
                      spellCheck={false}
                      autoComplete="off"
                    />
                    <button
                      type="button"
                      onClick={() => void handleSaveMistralKey()}
                      disabled={
                        savingMistralKey ||
                        mistralApiKeyDraft.trim().length === 0
                      }
                      className="btn-secondary shrink-0"
                    >
                      {savingMistralKey ? "Saving…" : "Save"}
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleClearMistralKey()}
                      disabled={
                        savingMistralKey ||
                        !mistralKeyStatus?.standard.configured
                      }
                      className="btn-secondary shrink-0"
                    >
                      Clear
                    </button>
                  </div>
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Stored in the OS keychain only. Used for live Vibe quota
                    windows, included budgets, and spending limits.
                  </span>
                </label>

                <label className="mt-4 block">
                  <span className="label">
                    Enterprise admin API key (optional)
                  </span>
                  <div className="mt-2 flex gap-2">
                    <input
                      className="input min-w-0 flex-1"
                      type="password"
                      value={mistralAdminKeyDraft}
                      onChange={(event) =>
                        setMistralAdminKeyDraft(event.target.value)
                      }
                      placeholder={
                        mistralKeyStatus?.admin.configured
                          ? `•••••••• (${mistralSlotLabel(mistralKeyStatus.admin)})`
                          : "Paste an Enterprise admin API key"
                      }
                      spellCheck={false}
                      autoComplete="off"
                    />
                    <button
                      type="button"
                      onClick={() => void handleSaveMistralAdminKey()}
                      disabled={
                        savingMistralAdminKey ||
                        mistralAdminKeyDraft.trim().length === 0
                      }
                      className="btn-secondary shrink-0"
                    >
                      {savingMistralAdminKey ? "Saving…" : "Save"}
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleClearMistralAdminKey()}
                      disabled={
                        savingMistralAdminKey ||
                        !mistralKeyStatus?.admin.configured
                      }
                      className="btn-secondary shrink-0"
                    >
                      Clear
                    </button>
                  </div>
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Enterprise only. Adds the org PAYG overage cap, rate limits,
                    and seat budget summary.
                  </span>
                </label>

                <label className="mt-4 block">
                  <span className="label">Admin web cookie (optional)</span>
                  <div className="mt-2 flex gap-2">
                    <input
                      className="input min-w-0 flex-1"
                      type="password"
                      value={mistralCookieDraft}
                      onChange={(event) =>
                        setMistralCookieDraft(event.target.value)
                      }
                      placeholder={
                        mistralKeyStatus?.cookie.configured
                          ? "•••••••• (stored)"
                          : "Paste ory_session_* cookies"
                      }
                      spellCheck={false}
                      autoComplete="off"
                    />
                    <button
                      type="button"
                      onClick={() => void handleSaveMistralCookie()}
                      disabled={
                        savingMistralCookie ||
                        mistralCookieDraft.trim().length === 0
                      }
                      className="btn-secondary shrink-0"
                    >
                      {savingMistralCookie ? "Saving…" : "Save"}
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleClearMistralCookie()}
                      disabled={
                        savingMistralCookie ||
                        !mistralKeyStatus?.cookie.configured
                      }
                      className="btn-secondary shrink-0"
                    >
                      Clear
                    </button>
                  </div>
                  <span className="mt-1.5 block text-[11px] text-slate-600">
                    Copy the <code className="font-mono">ory_session_*</code>{" "}
                    cookies from admin.mistral.ai (browser devtools →
                    Application → Cookies) to track the prepaid wallet credit
                    balance.
                  </span>
                </label>
              </div>
            </ProviderAccordion>

            <CopilotPatGuideDialog
              open={patGuideOpen}
              onClose={() => setPatGuideOpen(false)}
            />
          </div>
        ) : null}

        {section === "general" ? (
          <>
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
          </>
        ) : null}
      </form>

      {section === "general" ? (
        <LogExportSection
          heading="h2"
          description="Export recent application logs to include with a bug report, or to review them in a text editor."
        />
      ) : null}

      {section === "general" ? (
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
                Delete all recorded local AI usage, provider balance history,
                and coding agent activity. Your settings and API keys are kept.
              </p>
            </div>
            <button
              type="button"
              onClick={() => void handleClear()}
              disabled={clearing}
              className="btn-danger shrink-0 self-center"
            >
              <Icon name="trash" className="h-4 w-4" />
              {clearing ? "Clearing…" : "Clear usage data"}
            </button>
          </div>
        </section>
      ) : null}

      {/* Pinned while scrolling so a long settings page cannot hide pending
          changes below the fold. Same card geometry and warning-toned border
          as the other sections; the pinned behaviour floats it at the bottom
          of the viewport, so it never sits inside the section flow. */}
      {isDirty ? (
        <div className="sticky bottom-4 z-20 !mt-8 flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-warning/30 bg-panel/80 px-4 py-3 shadow-card backdrop-blur-sm">
          <div className="flex items-center gap-2.5">
            <span className="grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-warning/15 text-warning">
              <Icon name="alert" className="h-4 w-4" />
            </span>
            <div>
              <p className="text-xs font-medium text-warning">
                Unsaved changes
              </p>
              <p className="text-[11px] text-slate-500">
                Save to apply your settings before leaving this page. Port,
                upstream, and LAN changes rebind the proxy automatically.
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
              <Icon name="check" className="h-4 w-4" />
              {saving ? "Saving…" : "Save settings"}
            </button>
          </div>
        </div>
      ) : null}
    </div>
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
