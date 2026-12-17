import type {
  AntigravityStatus,
  EngineProxyStatus,
  GeminiStatus,
  OpenCodeStatus,
} from "./types";

export type StatusTone = "success" | "warning" | "danger" | "muted";

export interface ProviderStatus {
  tone: StatusTone;
  label: string;
}

/**
 * Collapsed-card status for a local engine proxy. `Pending save` wins over the
 * live status whenever the draft toggle differs from the saved baseline, so
 * the UI never claims a change was applied before Save.
 */
export function localEngineStatus(
  formEnabled: boolean,
  savedEnabled: boolean,
  live: EngineProxyStatus | undefined,
): ProviderStatus {
  if (formEnabled !== savedEnabled) {
    return { tone: "warning", label: "Pending save" };
  }
  if (!formEnabled) {
    return { tone: "muted", label: "Disabled" };
  }
  if (live?.error) {
    return { tone: "danger", label: "Error" };
  }
  if (live?.running) {
    return { tone: "success", label: `Listening · ${live.bindAddress}` };
  }
  return { tone: "warning", label: "Starting…" };
}

/**
 * Collapsed-card status for a frontier provider. Readiness comes from the
 * saved view (not the draft form); only the enable toggle participates in the
 * `Pending save` comparison.
 */
export function frontierProviderStatus(
  formEnabled: boolean,
  savedEnabled: boolean,
  ready: boolean,
): ProviderStatus {
  if (formEnabled !== savedEnabled) {
    return { tone: "warning", label: "Pending save" };
  }
  if (!formEnabled) {
    return { tone: "muted", label: "Disabled" };
  }
  if (!ready) {
    return { tone: "warning", label: "Needs setup" };
  }
  return { tone: "success", label: "Configured" };
}

/**
 * Collapsed-card status for Antigravity. Like the other frontier providers,
 * a ready card reads "Configured"; credential-source detail lives in the
 * expanded card.
 */
export function antigravityProviderStatus(
  status: AntigravityStatus | null,
): ProviderStatus {
  if (!status) {
    return { tone: "muted", label: "Unknown" };
  }
  if (status.limitsStatus === "token_expired") {
    return { tone: "danger", label: "Sign-in expired" };
  }
  if (!status.enabled) {
    return { tone: "muted", label: "Disabled" };
  }
  if (!status.detected) {
    return { tone: "warning", label: "Not found" };
  }
  return { tone: "success", label: "Configured" };
}

/**
 * Collapsed-card status for Gemini. A ready card reads "Configured" like the
 * other frontier providers; credential-source detail lives in the expanded
 * card.
 */
export function geminiProviderStatus(
  status: GeminiStatus | null,
): ProviderStatus {
  if (!status) {
    return { tone: "muted", label: "Unknown" };
  }
  if (status.limitsStatus === "token_expired") {
    return { tone: "danger", label: "Sign-in expired" };
  }
  if (!status.enabled) {
    return { tone: "muted", label: "Disabled" };
  }
  if (!status.detected) {
    return { tone: "warning", label: "Not found" };
  }
  return { tone: "success", label: "Configured" };
}

/**
 * Collapsed-card status for OpenCode. A ready card reads "Configured" like
 * the other frontier providers; credential-source detail lives in the
 * expanded card.
 */
export function openCodeProviderStatus(
  status: OpenCodeStatus | null,
): ProviderStatus {
  if (!status) {
    return { tone: "muted", label: "Unknown" };
  }
  if (status.limitsStatus === "token_expired") {
    return { tone: "danger", label: "Sign-in expired" };
  }
  if (!status.enabled) {
    return { tone: "muted", label: "Disabled" };
  }
  if (!status.detected) {
    return { tone: "warning", label: "Not found" };
  }
  return { tone: "success", label: "Configured" };
}
