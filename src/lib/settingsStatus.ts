import type {
  AntigravityStatus,
  EngineProxyStatus,
  GeminiStatus,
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
 * Collapsed-card status for Antigravity. The label reflects the strongest
 * credential/quota source discovered so far (local RPC, `agy` CLI, the shared
 * Antigravity CLI/IDE/App login, or the keychain Google OAuth sign-in).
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
  // The detected account email is the label: *who* is signed in matters more
  // than which credential source produced the quota.
  if (status.accountEmail) {
    return { tone: "success", label: status.accountEmail };
  }
  if (status.authSource === "rpc") {
    return { tone: "success", label: "Local RPC" };
  }
  if (status.authSource === "cli") {
    return { tone: "success", label: "CLI" };
  }
  if (status.authSource === "shared_session") {
    return { tone: "success", label: "Shared login" };
  }
  if (status.authSource === "keychain_oauth" || status.signedIn) {
    return { tone: "success", label: "Signed in" };
  }
  return { tone: "success", label: "Local only" };
}

/**
 * Collapsed-card status for Gemini CLI. `local_creds` means the CLI's own
 * `oauth_creds.json` was found; `keychain_oauth` means a TokenFlow-managed
 * Google sign-in is stored.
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
  // Same rule as Antigravity: the detected account email is the label.
  if (status.accountEmail) {
    return { tone: "success", label: status.accountEmail };
  }
  if (status.authSource === "local_creds") {
    return { tone: "success", label: "Local creds" };
  }
  if (status.authSource === "shared_session") {
    return { tone: "success", label: "Shared login" };
  }
  if (status.authSource === "keychain_oauth" || status.signedIn) {
    return { tone: "success", label: "Signed in" };
  }
  return { tone: "success", label: "Local only" };
}
