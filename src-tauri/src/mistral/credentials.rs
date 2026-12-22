//! Read-only Mistral credential discovery (implementation plan §2.2).
//!
//! Standard-scope precedence: `MISTRAL_API_KEY` env → TokenFlow keychain
//! (`mistral-api-key`) → `$VIBE_HOME/.env` → Vibe API-key keyring
//! (`ai.mistral.vibe`, legacy `vibe`) → Vibe OIDC session (`oidc_tokens.json`
//! file, then the `ai.mistral.vibe.oidc` keyring). The Vibe keyring/OIDC steps
//! are probed ONLY when `mistral_limits_enabled` is true and steps 1–3 found
//! nothing (macOS Keychain hygiene: avoid unnecessary prompts).
//!
//! Admin scope: env → TokenFlow keychain only (Vibe never stores an admin key).
//! Cookie scope: `MISTRAL_COOKIE` (alias `TOKEN_MONITOR_MISTRAL_COOKIE`) env →
//! TokenFlow keychain, always validated with [`secrets::validate_mistral_cookie`].
//!
//! SAFETY INVARIANTS (BLOCKER-level, from plan §2.2):
//! - NEVER call OIDC token refresh with Vibe's `refresh_token` (Vibe uses
//!   rotating refresh tokens; refreshing here would log the user out).
//! - NEVER write, migrate, or delete Vibe keyring or file entries.
//! - Validate `expires_at > now + 30s` before using an `access_token` as a
//!   Bearer; an expired token is reported as `"vibe_oidc_expired"` and never
//!   sent.
//! - OIDC-bearer and cookie HTTP lanes must use `redirect::Policy::none()`
//!   (enforced by the clients in `mistral_billing`).
//! - Secret values are never logged; only presence + source labels surface.

use std::path::Path;

use serde_json::Value;

use crate::{
    mistral::parser,
    models::{MistralKeySlot, MistralKeyStatus},
    secrets::{self, MistralCookie, Secret, SecretStore},
};

/// Vibe's own keyring service/account names — read-only, never written.
const VIBE_KEYRING_SERVICE: &str = "ai.mistral.vibe";
const VIBE_KEYRING_LEGACY_SERVICE: &str = "vibe";
const VIBE_KEYRING_ACCOUNT: &str = "MISTRAL_API_KEY";
const VIBE_OIDC_SERVICE: &str = "ai.mistral.vibe.oidc";
const VIBE_OIDC_ACCOUNT: &str = "cli-oidc:v1:tokens";

const OIDC_FILE_NAME: &str = "oidc_tokens.json";
const OIDC_SEALED_FILE_NAME: &str = "oidc_tokens.sealed.json";
const OIDC_TOKENS_KEY: &str = "cli-oidc:v1:tokens";
const OIDC_FALLBACK_KEY: &str = "cli-oidc:v1:tokens:fallback";
const OIDC_OVERFLOW_KEY: &str = "cli-oidc:v1:tokens:overflow";

/// Never send an OIDC access token that expires within this margin.
const OIDC_EXPIRY_MARGIN_SECS: i64 = 30;

// ============================================================================
// Discovery results
// ============================================================================

/// The effective Standard-scope credential and where it came from.
///
/// `Expired` / `Sealed` are detection-only states: the token is never sent.
/// `Expired` → UI hint "Mistral Vibe sign-in token expired — open Vibe to
/// refresh, or add an API key in Settings". `Sealed` → Vibe 3.x on Windows
/// stores an encrypted bundle in `oidc_tokens.sealed.json`; prompt the user to
/// configure a Standard API key instead of duplicating Vibe's seal crypto.
#[derive(Debug, Clone)]
pub enum StandardDiscovery {
    Usable {
        value: Secret,
        source: &'static str,
        /// Best-effort account identity (email/username) from local JWT claims.
        account_email: Option<String>,
        /// Additional request headers the platform requires for this
        /// credential (OIDC tenant scoping); empty for API keys.
        extra_headers: Vec<(String, String)>,
    },
    Expired,
    Sealed,
    Absent,
}

/// OIDC step outcome (file store → keyring → sealed-only fallback).
#[derive(Debug, Clone)]
pub enum OidcChoice {
    Usable { bundle: OidcBundle },
    Expired,
    Sealed,
    Absent,
}

/// One parsed Vibe OIDC bundle.
#[derive(Debug, Clone)]
pub struct OidcBundle {
    /// The ID token (JWT) — the only credential the Mistral platform gateway
    /// accepts for browser sign-in. The bundle's `access_token` (Ory format)
    /// is never accepted, so a bundle without an ID token is not usable.
    pub id_token: Option<String>,
    /// Unix seconds (milliseconds are normalized down); `None` when the bundle
    /// does not report an expiry.
    pub expires_at: Option<i64>,
    /// ID token expiry (unix seconds); the binding validity window when
    /// present — it is typically shorter than `expires_at`.
    pub id_token_expires_at: Option<i64>,
    /// JWT `iat` (unix seconds) used for freshness ordering when no expiry is
    /// reported.
    pub issued_at: Option<i64>,
    /// Tenant scoping from the bundle's `tenant` field; the gateway requires
    /// these as `x-external-*` headers on org-scoped endpoints.
    pub tenant_org: Option<String>,
    pub tenant_workspace: Option<String>,
}

impl OidcBundle {
    /// The token the platform gateway accepts for sign-in users.
    pub fn credential(&self) -> Option<&str> {
        self.id_token.as_deref().filter(|token| !token.is_empty())
    }

    /// Binding expiry for the credential: `id_token_expires_at` when present,
    /// else the bundle `expires_at`.
    fn effective_expiry(&self) -> Option<i64> {
        self.id_token_expires_at.or(self.expires_at)
    }

    /// True when the bundle is usable at `now`: an ID token must be present
    /// (the gateway rejects the Ory `access_token`), and a known expiry must
    /// satisfy `expiry > now + 30s`; a missing expiry cannot be proven
    /// expired, so the bundle stays usable (ordered by freshness).
    pub fn is_valid(&self, now: i64) -> bool {
        if self.credential().is_none() {
            return false;
        }
        match self.effective_expiry() {
            Some(expires_at) => expires_at > now + OIDC_EXPIRY_MARGIN_SECS,
            None => true,
        }
    }

    /// Freshness ordering key: prefer the binding expiry, fall back to JWT
    /// `iat`.
    fn freshness(&self) -> i64 {
        self.effective_expiry().or(self.issued_at).unwrap_or(0)
    }

    /// Tenant headers the platform gateway requires for org-scoped endpoints.
    pub fn tenant_headers(&self) -> Vec<(String, String)> {
        let mut headers = Vec::new();
        if let Some(org) = self.tenant_org.as_deref().filter(|org| !org.is_empty()) {
            headers.push(("x-external-organization-id".to_string(), org.to_string()));
        }
        if let Some(workspace) = self.tenant_workspace.as_deref().filter(|ws| !ws.is_empty()) {
            headers.push(("x-external-workspace-id".to_string(), workspace.to_string()));
        }
        headers
    }
}

/// The usable Standard-scope credential plus the request headers the
/// platform requires for it (empty for API keys).
#[derive(Debug, Clone)]
pub struct StandardCredential {
    pub value: Secret,
    pub source: &'static str,
    pub extra_headers: Vec<(String, String)>,
}

/// All three Mistral credential slots resolved for one poll.
#[derive(Debug, Default)]
pub struct MistralCredentials {
    pub standard: Option<StandardCredential>,
    pub admin: Option<(Secret, &'static str)>,
    pub cookie: Option<(MistralCookie, &'static str)>,
    /// Detection-only Standard state marker (`"vibe_oidc_expired"` /
    /// `"vibe_oidc_sealed"`) when no usable credential resolved.
    pub standard_detection: Option<&'static str>,
}

// ============================================================================
// Vibe keyring probes (read-only; injectable for tests)
// ============================================================================

/// The read-only Vibe keyring probes the production chain uses. Tests inject
/// fakes through the same chain function to verify gating and precedence
/// without a real OS keyring.
pub struct VibeProbes {
    pub api_key: fn() -> Option<String>,
    pub oidc: fn() -> Option<Value>,
}

pub fn production_probes() -> VibeProbes {
    VibeProbes {
        api_key: probe_vibe_api_key,
        oidc: probe_vibe_oidc_keyring,
    }
}

#[cfg(test)]
fn no_probe() -> Option<Value> {
    None
}

/// Vibe API-key keyring: primary service `ai.mistral.vibe`, legacy fallback
/// `vibe`, account `MISTRAL_API_KEY`. Strictly read-only.
pub fn probe_vibe_api_key() -> Option<String> {
    keyring_password(VIBE_KEYRING_SERVICE, VIBE_KEYRING_ACCOUNT)
        .or_else(|| keyring_password(VIBE_KEYRING_LEGACY_SERVICE, VIBE_KEYRING_ACCOUNT))
}

/// Vibe OIDC keyring: service `ai.mistral.vibe.oidc`, account
/// `cli-oidc:v1:tokens`. The value is plain JSON, or hex-decoded UTF-8 JSON
/// when macOS `security -w` encoding produced non-ASCII bytes. Strictly
/// read-only.
pub fn probe_vibe_oidc_keyring() -> Option<Value> {
    keyring_password(VIBE_OIDC_SERVICE, VIBE_OIDC_ACCOUNT).and_then(|raw| decode_keyring_blob(&raw))
}

fn keyring_password(service: &str, account: &str) -> Option<String> {
    match keyring::Entry::new(service, account) {
        Ok(entry) => match entry.get_password() {
            Ok(value) if !value.trim().is_empty() => Some(value),
            _ => None,
        },
        // A missing keyring backend is a normal "no entry" outcome, not an error.
        Err(_) => None,
    }
}

// ============================================================================
// Standard discovery chain
// ============================================================================

/// Full Standard-scope discovery with every source explicit. Production reads
/// the env/keychain/`$VIBE_HOME` itself via [`discover_standard`]; tests drive
/// this function directly (no env mutation, fake keyring probes).
pub fn discover_standard_with(
    env_key: Option<String>,
    store: &dyn SecretStore,
    limits_enabled: bool,
    vibe_home: Option<&Path>,
    probes: VibeProbes,
) -> StandardDiscovery {
    // 1. Environment override (never persisted).
    let env_key = env_key
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(value) = env_key {
        return StandardDiscovery::Usable {
            value: Secret::new(value),
            source: "environment",
            account_email: None,
            extra_headers: Vec::new(),
        };
    }

    // 2. TokenFlow keychain.
    if let Some(value) = keychain_value(store, secrets::MISTRAL_API_KEY_ACCOUNT) {
        return StandardDiscovery::Usable {
            value: Secret::new(value),
            source: "keychain",
            account_email: None,
            extra_headers: Vec::new(),
        };
    }

    // 3. Vibe `.env` file (regular files only; FIFOs and devices are skipped).
    if let Some(home) = vibe_home {
        if let Some(value) = read_vibe_env_key(home) {
            return StandardDiscovery::Usable {
                value: Secret::new(value),
                source: "vibe_env",
                account_email: None,
                extra_headers: Vec::new(),
            };
        }
    }

    // macOS Keychain hygiene: probe Vibe's keyring/OIDC stores ONLY when quota
    // polling is enabled and steps 1–3 found nothing.
    if !limits_enabled {
        return StandardDiscovery::Absent;
    }

    // 4. Vibe API-key keyring (read-only, never write or migrate).
    let keyring_key = (probes.api_key)()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(value) = keyring_key {
        return StandardDiscovery::Usable {
            value: Secret::new(value),
            source: "vibe_keyring",
            account_email: None,
            extra_headers: Vec::new(),
        };
    }

    // 5. Vibe browser sign-in / OIDC session (ID token only — NEVER refresh).
    //    The gateway authenticates sign-in users with the bundle's `id_token`
    //    (JWT) plus tenant headers; the Ory `access_token` is never accepted.
    match discover_oidc(vibe_home, probes.oidc) {
        OidcChoice::Usable { bundle } => {
            let token = bundle
                .credential()
                .expect("valid bundle carries an id token")
                .to_string();
            let account_email = jwt_identity(&token);
            let extra_headers = bundle.tenant_headers();
            StandardDiscovery::Usable {
                value: Secret::new(token),
                source: "vibe_oidc",
                account_email,
                extra_headers,
            }
        }
        OidcChoice::Expired => StandardDiscovery::Expired,
        OidcChoice::Sealed => StandardDiscovery::Sealed,
        OidcChoice::Absent => StandardDiscovery::Absent,
    }
}

/// Production Standard discovery: env + TokenFlow keychain + real `$VIBE_HOME`.
pub fn discover_standard(store: &dyn SecretStore, limits_enabled: bool) -> StandardDiscovery {
    let env_key = std::env::var(secrets::MISTRAL_API_KEY_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    discover_standard_with(
        env_key,
        store,
        limits_enabled,
        parser::resolve_vibe_home().as_deref(),
        production_probes(),
    )
}

/// OIDC discovery: plain file store first (zero-prompt read), then the keyring,
/// then the sealed-only fallback. Never refreshes, never writes.
fn discover_oidc(vibe_home: Option<&Path>, oidc_probe: fn() -> Option<Value>) -> OidcChoice {
    let now = chrono::Utc::now().timestamp();
    let sealed_present = vibe_home
        .map(|home| home.join(OIDC_SEALED_FILE_NAME).exists())
        .unwrap_or(false);

    // 1. Plain file store.
    if let Some(home) = vibe_home {
        if let Some(content) = read_regular_file(&home.join(OIDC_FILE_NAME)) {
            if let Ok(value) = serde_json::from_str::<Value>(&content) {
                if let Some(choice) = pick_from_bundles(&parse_oidc_bundles(&value), now) {
                    return choice;
                }
            }
        }
    }

    // 2. OS keyring.
    if let Some(value) = oidc_probe() {
        if let Some(choice) = pick_from_bundles(&parse_oidc_bundles(&value), now) {
            return choice;
        }
    }

    // 3. Sealed-only fallback (Windows Vibe 3.x): detection-only.
    if sealed_present {
        return OidcChoice::Sealed;
    }
    OidcChoice::Absent
}

/// Chooses the freshest valid bundle; `Expired` when bundles exist but are all
/// past expiry; `Sealed`/`Absent` fallbacks for the no-bundle case.
#[cfg(test)]
pub fn choose_oidc(bundles: &[OidcBundle], sealed_present: bool, now: i64) -> OidcChoice {
    pick_from_bundles(bundles, now).unwrap_or(if sealed_present {
        OidcChoice::Sealed
    } else {
        OidcChoice::Absent
    })
}

fn pick_from_bundles(bundles: &[OidcBundle], now: i64) -> Option<OidcChoice> {
    let valid: Vec<&OidcBundle> = bundles
        .iter()
        .filter(|bundle| bundle.is_valid(now))
        .collect();
    if !valid.is_empty() {
        let freshest = valid
            .into_iter()
            .max_by_key(|bundle| bundle.freshness())
            .expect("non-empty");
        return Some(OidcChoice::Usable {
            bundle: freshest.clone(),
        });
    }
    if !bundles.is_empty() {
        return Some(OidcChoice::Expired);
    }
    None
}

/// Parses an OIDC store value: either a bare bundle (keyring form) or the file
/// map with the `cli-oidc:v1:tokens`, `:fallback`, and `:overflow` entries.
pub fn parse_oidc_bundles(value: &Value) -> Vec<OidcBundle> {
    if let Some(bundle) = parse_oidc_bundle(value) {
        return vec![bundle];
    }
    [OIDC_TOKENS_KEY, OIDC_FALLBACK_KEY, OIDC_OVERFLOW_KEY]
        .iter()
        .filter_map(|key| value.get(key))
        .filter_map(parse_oidc_bundle)
        .collect()
}

fn parse_oidc_bundle(value: &Value) -> Option<OidcBundle> {
    let access_token = value
        .get("access_token")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let id_token = value
        .get("id_token")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let tenant = value.get("tenant");
    let tenant_str = |key: &str| -> Option<String> {
        tenant?
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Some(OidcBundle {
        id_token,
        expires_at: normalize_epoch(value.get("expires_at")),
        id_token_expires_at: normalize_epoch(value.get("id_token_expires_at")),
        issued_at: jwt_iat(access_token),
        tenant_org: tenant_str("organization_id"),
        tenant_workspace: tenant_str("workspace_id"),
    })
}

/// Unix seconds from a JSON number or numeric string (integer or fractional —
/// Vibe writes float epochs like `1797848847.0`, which `as_i64` alone would
/// silently drop); millisecond epochs are normalized down.
fn normalize_epoch(value: Option<&Value>) -> Option<i64> {
    let raw = match value? {
        Value::Number(number) => match number.as_i64() {
            Some(int) => int,
            None => number.as_f64()?.trunc() as i64,
        },
        Value::String(text) => {
            let trimmed = text.trim();
            match trimmed.parse::<i64>() {
                Ok(int) => int,
                Err(_) => trimmed.parse::<f64>().ok()?.trunc() as i64,
            }
        }
        _ => return None,
    };
    Some(if raw > 1_000_000_000_000 {
        raw / 1000
    } else {
        raw
    })
}

/// Decodes the JWT payload (second segment) of an access token. Never
/// verifies the signature — this is read-only local metadata extraction.
fn jwt_payload(token: &str) -> Option<Value> {
    use base64::{engine::general_purpose, Engine as _};

    let payload = token.split('.').nth(1)?;
    let decoded = general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .or_else(|_| general_purpose::URL_SAFE.decode(payload))
        .ok()?;
    serde_json::from_slice(&decoded).ok()
}

/// JWT `iat` (unix seconds) from an access token, for freshness ordering when
/// the bundle does not report `expires_at`.
fn jwt_iat(token: &str) -> Option<i64> {
    normalize_epoch(jwt_payload(token)?.get("iat"))
}

/// Best-effort account identity (email → username) from JWT identity claims.
/// Returns `None` for opaque API keys and tokens without identity claims.
fn jwt_identity(token: &str) -> Option<String> {
    let payload = jwt_payload(token)?;
    ["email", "preferred_username"]
        .iter()
        .filter_map(|claim| payload.get(claim))
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|claim| !claim.is_empty())
        .map(str::to_string)
}

/// Decodes a keyring payload: plain JSON, or hex-decoded UTF-8 JSON when
/// macOS `security -w` encoding produced non-ASCII bytes.
pub fn decode_keyring_blob(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Some(value);
    }
    let hex = trimmed.strip_prefix("0x").unwrap_or(trimmed);
    if !hex.len().is_multiple_of(2) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    let mut cursor = hex.as_bytes();
    while cursor.len() >= 2 {
        let pair = std::str::from_utf8(&cursor[..2]).ok()?;
        bytes.push(u8::from_str_radix(pair, 16).ok()?);
        cursor = &cursor[2..];
    }
    let text = String::from_utf8(bytes).ok()?;
    serde_json::from_str(&text).ok()
}

// ============================================================================
// Vibe `.env` file (read-only)
// ============================================================================

/// Reads `MISTRAL_API_KEY` from `$VIBE_HOME/.env`. Non-regular files (FIFOs,
/// directories, devices) are ignored.
pub fn read_vibe_env_key(vibe_home: &Path) -> Option<String> {
    read_regular_file(&vibe_home.join(".env")).and_then(|content| parse_env_file(&content))
}

/// Parses `MISTRAL_API_KEY=...` from dotenv content: optional `export `
/// prefix, matching single/double quotes stripped, inline comments stripped
/// from unquoted values.
pub fn parse_env_file(content: &str) -> Option<String> {
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        let (Some((key, value)), true) = (line.split_once('='), true) else {
            continue;
        };
        if key.trim() != secrets::MISTRAL_API_KEY_ENV {
            continue;
        }
        if let Some(value) = clean_env_value(value.trim()) {
            return Some(value);
        }
    }
    None
}

fn clean_env_value(value: &str) -> Option<String> {
    // Quoted values keep their inner content verbatim (no comment stripping).
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        let quoted = (bytes[0] == b'"' && bytes[value.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[value.len() - 1] == b'\'');
        if quoted {
            let inner = &value[1..value.len() - 1];
            if !inner.is_empty() {
                return Some(inner.to_string());
            }
        }
    }
    // Unquoted: strip an inline ` # comment`, then strip surrounding quotes
    // left over from e.g. `key="value" # comment`.
    let unquoted = match value.find(" #") {
        Some(index) => value[..index].trim_end(),
        None => value,
    };
    let unquoted = unquoted.trim();
    if unquoted.len() >= 2 {
        let bytes = unquoted.as_bytes();
        let quoted = (bytes[0] == b'"' && bytes[unquoted.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[unquoted.len() - 1] == b'\'');
        if quoted {
            let inner = &unquoted[1..unquoted.len() - 1];
            if !inner.is_empty() {
                return Some(inner.to_string());
            }
            return None;
        }
    }
    if unquoted.is_empty() {
        None
    } else {
        Some(unquoted.to_string())
    }
}

/// Reads a regular file only: `fs::metadata` rejects FIFOs, directories, and
/// devices before any open() can block. Symlinks to regular files are followed.
fn read_regular_file(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn keychain_value(store: &dyn SecretStore, account: &str) -> Option<String> {
    store
        .get(account)
        .ok()
        .flatten()
        .map(|value| value.as_str().to_string())
        .filter(|value| !value.trim().is_empty())
}

// ============================================================================
// Admin + Cookie slots
// ============================================================================

/// Admin API key: env (caller-supplied) → TokenFlow keychain. Vibe never
/// stores an admin key, so there is no Vibe lookup.
pub fn resolve_admin(store: &dyn SecretStore) -> Option<(Secret, &'static str)> {
    let env_key = std::env::var(secrets::MISTRAL_ADMIN_API_KEY_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    resolve_admin_with(env_key, store)
}

pub fn resolve_admin_with(
    env_key: Option<String>,
    store: &dyn SecretStore,
) -> Option<(Secret, &'static str)> {
    if let Some(value) = env_key
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        return Some((Secret::new(value), "environment"));
    }
    keychain_value(store, secrets::MISTRAL_ADMIN_API_KEY_ACCOUNT)
        .map(|value| (Secret::new(value), "keychain"))
}

/// Admin web cookie: env (caller-supplied, `MISTRAL_COOKIE` before the
/// `TOKEN_MONITOR_MISTRAL_COOKIE` alias) → TokenFlow keychain, always
/// validated with [`secrets::validate_mistral_cookie`]. An invalid cookie is
/// treated as not configured.
pub fn resolve_cookie(store: &dyn SecretStore) -> Option<(MistralCookie, &'static str)> {
    let env_key = [
        secrets::MISTRAL_COOKIE_ENV,
        secrets::MISTRAL_COOKIE_ENV_ALIAS,
    ]
    .iter()
    .find_map(|name| {
        std::env::var(name)
            .ok()
            .map(|value| (name, value))
            .filter(|(_, value)| !value.trim().is_empty())
    })
    .map(|(_, value)| value);
    resolve_cookie_with(env_key, store)
}

pub fn resolve_cookie_with(
    env_key: Option<String>,
    store: &dyn SecretStore,
) -> Option<(MistralCookie, &'static str)> {
    if let Some(value) = env_key {
        if let Some(cookie) = secrets::validate_mistral_cookie(&value) {
            return Some((cookie, "environment"));
        }
        // An invalid env cookie does not fall through to the keychain: the
        // user's explicit override is broken and must be fixed, not masked.
        return None;
    }
    keychain_value(store, secrets::MISTRAL_CONSOLE_COOKIE_ACCOUNT)
        .and_then(|value| secrets::validate_mistral_cookie(&value))
        .map(|cookie| (cookie, "keychain"))
}

/// Resolves all three slots for one poll cycle.
pub fn resolve_all(store: &dyn SecretStore, limits_enabled: bool) -> MistralCredentials {
    let discovery = discover_standard(store, limits_enabled);
    let standard_detection = match discovery {
        StandardDiscovery::Expired => Some("vibe_oidc_expired"),
        StandardDiscovery::Sealed => Some("vibe_oidc_sealed"),
        _ => None,
    };
    let standard = match discovery {
        StandardDiscovery::Usable {
            value,
            source,
            extra_headers,
            ..
        } => Some(StandardCredential {
            value,
            source,
            extra_headers,
        }),
        _ => None,
    };
    MistralCredentials {
        standard,
        admin: resolve_admin(store),
        cookie: resolve_cookie(store),
        standard_detection,
    }
}

/// True when at least one credential is usable (drives the worker gate).
pub fn any_credential(store: &dyn SecretStore, limits_enabled: bool) -> bool {
    let creds = resolve_all(store, limits_enabled);
    creds.standard.is_some() || creds.admin.is_some() || creds.cookie.is_some()
}

// ============================================================================
// Settings UI status (redacted: presence + source only)
// ============================================================================

/// Redacted presence + source for each slot. Never contains a secret value.
pub fn key_status(store: &dyn SecretStore, limits_enabled: bool) -> MistralKeyStatus {
    key_status_with(
        store,
        limits_enabled,
        parser::resolve_vibe_home().as_deref(),
        production_probes(),
    )
}

/// [`key_status`] with explicit `$VIBE_HOME` and keyring probes (tests).
pub fn key_status_with(
    store: &dyn SecretStore,
    limits_enabled: bool,
    vibe_home: Option<&Path>,
    probes: VibeProbes,
) -> MistralKeyStatus {
    let standard =
        match discover_standard_with(store_env_key(), store, limits_enabled, vibe_home, probes) {
            StandardDiscovery::Usable {
                source,
                account_email,
                ..
            } => MistralKeySlot {
                configured: true,
                source: Some(source.to_string()),
                account_email,
            },
            StandardDiscovery::Expired => slot(false, "vibe_oidc_expired"),
            StandardDiscovery::Sealed => slot(false, "vibe_oidc_sealed"),
            StandardDiscovery::Absent => slot(false, "none"),
        };
    let admin = match resolve_admin(store) {
        Some((_, source)) => slot(true, source),
        None => slot(false, "none"),
    };
    let cookie = match resolve_cookie(store) {
        Some((_, source)) => slot(true, source),
        None => slot(false, "none"),
    };
    MistralKeyStatus {
        standard,
        admin,
        cookie,
    }
}

fn store_env_key() -> Option<String> {
    std::env::var(secrets::MISTRAL_API_KEY_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn slot(configured: bool, source: &str) -> MistralKeySlot {
    MistralKeySlot {
        configured,
        source: Some(source.to_string()),
        account_email: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Mutex, MutexGuard};

    use zeroize::Zeroizing;

    use crate::secrets::SecretError;

    #[derive(Default)]
    struct FakeStore {
        entries: Mutex<HashMap<String, String>>,
    }

    impl FakeStore {
        fn with_secret(account: &str, secret: &str) -> Self {
            let store = Self::default();
            store
                .entries
                .lock()
                .expect("entries")
                .insert(account.to_string(), secret.to_string());
            store
        }

        fn guard(&self) -> MutexGuard<'_, HashMap<String, String>> {
            self.entries.lock().expect("entries")
        }
    }

    impl SecretStore for FakeStore {
        fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>, SecretError> {
            Ok(self.guard().get(account).cloned().map(Zeroizing::new))
        }
        fn set(&self, account: &str, secret: &str) -> Result<(), SecretError> {
            self.guard().insert(account.to_string(), secret.to_string());
            Ok(())
        }
        fn delete(&self, account: &str) -> Result<(), SecretError> {
            self.guard().remove(account);
            Ok(())
        }
    }

    fn probes() -> VibeProbes {
        VibeProbes {
            api_key: || None,
            oidc: no_probe,
        }
    }

    fn keyring_probe(value: &'static str) -> VibeProbes {
        // `fn()` probes cannot capture, so stage the value in a thread-local
        // the test thread reads back through the probe.
        KEYRING_PROBE_VALUE.with(|slot| *slot.borrow_mut() = Some(value.to_string()));
        VibeProbes {
            api_key: probe_staged_keyring,
            oidc: no_probe,
        }
    }

    fn oidc_probe(value: Value) -> VibeProbes {
        // `fn()` probes cannot capture, so stage the value in a thread-local
        // the test thread reads back through the probe.
        OIDC_PROBE_VALUE.with(|slot| *slot.borrow_mut() = Some(value));
        VibeProbes {
            api_key: || None,
            oidc: probe_staged_oidc,
        }
    }

    thread_local! {
        static OIDC_PROBE_VALUE: std::cell::RefCell<Option<Value>> = const { std::cell::RefCell::new(None) };
        static KEYRING_PROBE_VALUE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    }

    fn probe_staged_keyring() -> Option<String> {
        KEYRING_PROBE_VALUE.with(|slot| slot.borrow().clone())
    }

    fn probe_staged_oidc() -> Option<Value> {
        OIDC_PROBE_VALUE.with(|slot| slot.borrow().clone())
    }

    // -- precedence ---------------------------------------------------------

    #[test]
    fn env_wins_over_keychain_and_vibe_sources() {
        let store = FakeStore::with_secret(secrets::MISTRAL_API_KEY_ACCOUNT, "sk-keychain");
        let found = discover_standard_with(
            Some("sk-env".to_string()),
            &store,
            true,
            None,
            keyring_probe("sk-vibe-keyring"),
        );
        match found {
            StandardDiscovery::Usable { value, source, .. } => {
                assert_eq!(value.expose(), "sk-env");
                assert_eq!(source, "environment");
            }
            other => panic!("expected usable, got {other:?}"),
        }
    }

    #[test]
    fn keychain_wins_over_vibe_env_keyring_and_oidc() {
        let tmp = tempfile::tempdir().expect("temp dir");
        std::fs::write(tmp.path().join(".env"), "MISTRAL_API_KEY=sk-vibe-env\n").expect("env file");
        let store = FakeStore::with_secret(secrets::MISTRAL_API_KEY_ACCOUNT, "sk-keychain");

        let found = discover_standard_with(
            None,
            &store,
            true,
            Some(tmp.path()),
            keyring_probe("sk-vibe-keyring"),
        );
        match found {
            StandardDiscovery::Usable { value, source, .. } => {
                assert_eq!(value.expose(), "sk-keychain");
                assert_eq!(source, "keychain");
            }
            other => panic!("expected usable, got {other:?}"),
        }
    }

    #[test]
    fn vibe_env_wins_over_keyring_and_oidc() {
        let tmp = tempfile::tempdir().expect("temp dir");
        std::fs::write(
            tmp.path().join(".env"),
            "OTHER_KEY=x\nMISTRAL_API_KEY='sk-vibe-env' # inline comment\n",
        )
        .expect("env file");
        let store = FakeStore::default();

        let found = discover_standard_with(
            None,
            &store,
            true,
            Some(tmp.path()),
            keyring_probe("sk-vibe-keyring"),
        );
        match found {
            StandardDiscovery::Usable { value, source, .. } => {
                assert_eq!(value.expose(), "sk-vibe-env");
                assert_eq!(source, "vibe_env");
            }
            other => panic!("expected usable, got {other:?}"),
        }
    }

    #[test]
    fn keyring_used_when_gating_allows_and_earlier_sources_empty() {
        let store = FakeStore::default();
        let found =
            discover_standard_with(None, &store, true, None, keyring_probe("sk-vibe-keyring"));
        match found {
            StandardDiscovery::Usable { value, source, .. } => {
                assert_eq!(value.expose(), "sk-vibe-keyring");
                assert_eq!(source, "vibe_keyring");
            }
            other => panic!("expected usable, got {other:?}"),
        }
    }

    #[test]
    fn oidc_used_when_earlier_sources_empty() {
        let store = FakeStore::default();
        let value = serde_json::json!({
            "access_token": "ory-access",
            "id_token": "oidc-id",
            "expires_at": chrono::Utc::now().timestamp() + 3600,
        });
        let found = discover_standard_with(None, &store, true, None, oidc_probe(value));
        match found {
            StandardDiscovery::Usable {
                value,
                source,
                account_email,
                extra_headers,
            } => {
                // The ID token — not the Ory access token — is the credential.
                assert_eq!(value.expose(), "oidc-id");
                assert_eq!(source, "vibe_oidc");
                // Opaque non-JWT tokens carry no local identity claim.
                assert_eq!(account_email, None);
                assert!(extra_headers.is_empty());
            }
            other => panic!("expected usable, got {other:?}"),
        }
    }

    #[test]
    fn keyring_probe_gated_by_limits_enabled() {
        let store = FakeStore::default();
        // Steps 1–3 empty + limits disabled → no keyring/OIDC probe at all.
        let found =
            discover_standard_with(None, &store, false, None, keyring_probe("sk-vibe-keyring"));
        assert!(matches!(found, StandardDiscovery::Absent));

        // Same probes with limits enabled → the keyring hit is used.
        let found =
            discover_standard_with(None, &store, true, None, keyring_probe("sk-vibe-keyring"));
        assert!(matches!(found, StandardDiscovery::Usable { .. }));
    }

    #[test]
    fn expired_oidc_is_never_usable() {
        let store = FakeStore::default();
        let value = serde_json::json!({
            "access_token": "oidc-expired",
            "id_token": "oidc-id",
            "id_token_expires_at": chrono::Utc::now().timestamp() - 10,
        });
        let found = discover_standard_with(None, &store, true, None, oidc_probe(value));
        // The Expired state is detection-only: the poller never receives it.
        assert!(matches!(found, StandardDiscovery::Expired));
    }

    #[test]
    fn oidc_id_token_expiry_binds_even_when_access_token_valid() {
        let store = FakeStore::default();
        let now = chrono::Utc::now().timestamp();
        let value = serde_json::json!({
            "access_token": "ory-access",
            "id_token": "oidc-id",
            "expires_at": now + 3600,
            "id_token_expires_at": now - 10,
        });
        let found = discover_standard_with(None, &store, true, None, oidc_probe(value));
        // The ID token is the binding credential; its expiry dominates.
        assert!(matches!(found, StandardDiscovery::Expired));
    }

    #[test]
    fn oidc_tenant_fields_become_platform_headers() {
        let store = FakeStore::default();
        let value = serde_json::json!({
            "access_token": "ory-access",
            "id_token": "oidc-id",
            "expires_at": chrono::Utc::now().timestamp() + 3600,
            "tenant": { "organization_id": "org-1", "workspace_id": "ws-1" },
        });
        let found = discover_standard_with(None, &store, true, None, oidc_probe(value));
        match found {
            StandardDiscovery::Usable { extra_headers, .. } => {
                assert_eq!(
                    extra_headers,
                    vec![
                        (
                            "x-external-organization-id".to_string(),
                            "org-1".to_string()
                        ),
                        ("x-external-workspace-id".to_string(), "ws-1".to_string()),
                    ]
                );
            }
            other => panic!("expected usable, got {other:?}"),
        }
    }

    #[test]
    fn oidc_bundle_without_id_token_is_not_usable() {
        let store = FakeStore::default();
        let value = serde_json::json!({
            "access_token": "ory-access",
            "expires_at": chrono::Utc::now().timestamp() + 3600,
        });
        let found = discover_standard_with(None, &store, true, None, oidc_probe(value));
        // The gateway never accepts the Ory access token → detection-only.
        assert!(matches!(found, StandardDiscovery::Expired));
    }

    #[test]
    fn sealed_only_oidc_reports_sealed() {
        let tmp = tempfile::tempdir().expect("temp dir");
        std::fs::write(tmp.path().join(OIDC_SEALED_FILE_NAME), b"sealed").expect("sealed file");
        let store = FakeStore::default();
        let found = discover_standard_with(None, &store, true, Some(tmp.path()), probes());
        assert!(matches!(found, StandardDiscovery::Sealed));
    }

    // -- .env parsing -------------------------------------------------------

    #[test]
    fn vibe_env_parses_quotes_comments_and_export() {
        assert_eq!(
            parse_env_file("MISTRAL_API_KEY=sk-plain # trailing comment\n").as_deref(),
            Some("sk-plain")
        );
        assert_eq!(
            parse_env_file("export MISTRAL_API_KEY=\"sk-double\"\n").as_deref(),
            Some("sk-double")
        );
        assert_eq!(
            parse_env_file("MISTRAL_API_KEY='sk-single # not a comment'\n").as_deref(),
            Some("sk-single # not a comment")
        );
        assert_eq!(
            parse_env_file("MISTRAL_API_KEY=\"sk-quoted\" # trailing\n").as_deref(),
            Some("sk-quoted")
        );
        assert_eq!(
            parse_env_file("# comment\nOTHER=1\nMISTRAL_API_KEY=\n").as_deref(),
            None
        );
        assert_eq!(
            parse_env_file("MISTRAL_API_KEY=sk-first\nMISTRAL_API_KEY=sk-second\n").as_deref(),
            Some("sk-first")
        );
    }

    #[test]
    fn vibe_env_file_ignores_non_regular_files() {
        let tmp = tempfile::tempdir().expect("temp dir");
        // A directory named `.env` is not a regular file → ignored.
        std::fs::create_dir(tmp.path().join(".env")).expect("dir");
        assert!(read_vibe_env_key(tmp.path()).is_none());

        // A regular file works.
        std::fs::remove_dir(tmp.path().join(".env")).expect("remove dir");
        std::fs::write(tmp.path().join(".env"), "MISTRAL_API_KEY=sk-ok\n").expect("env");
        assert_eq!(read_vibe_env_key(tmp.path()).as_deref(), Some("sk-ok"));

        // A missing file is ignored.
        let empty = tempfile::tempdir().expect("temp dir 2");
        assert!(read_vibe_env_key(empty.path()).is_none());
    }

    // -- OIDC parsing -------------------------------------------------------

    #[test]
    fn oidc_file_selects_freshest_valid_bundle() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let now = chrono::Utc::now().timestamp();
        let file = serde_json::json!({
            OIDC_TOKENS_KEY: { "access_token": "stale", "id_token": "id-stale", "expires_at": now + 60 },
            OIDC_FALLBACK_KEY: { "access_token": "expired", "id_token": "id-expired", "expires_at": now - 10 },
            OIDC_OVERFLOW_KEY: { "access_token": "freshest", "id_token": "id-freshest", "expires_at": now + 7200 },
        });
        std::fs::write(
            tmp.path().join(OIDC_FILE_NAME),
            serde_json::to_vec(&file).expect("json"),
        )
        .expect("oidc file");

        let store = FakeStore::default();
        let found = discover_standard_with(None, &store, true, Some(tmp.path()), probes());
        match found {
            StandardDiscovery::Usable { value, source, .. } => {
                assert_eq!(value.expose(), "id-freshest");
                assert_eq!(source, "vibe_oidc");
            }
            other => panic!("expected usable, got {other:?}"),
        }
    }

    #[test]
    fn oidc_all_expired_reports_expired() {
        let now = chrono::Utc::now().timestamp();
        let bundles = parse_oidc_bundles(&serde_json::json!({
            OIDC_TOKENS_KEY: { "access_token": "a", "expires_at": now - 100 },
            OIDC_FALLBACK_KEY: { "access_token": "b", "expires_at": now - 5 },
        }));
        assert!(matches!(
            choose_oidc(&bundles, false, now),
            OidcChoice::Expired
        ));
        // Sealed presence only matters when no bundles exist at all.
        assert!(matches!(
            choose_oidc(&bundles, true, now),
            OidcChoice::Expired
        ));
        assert!(matches!(choose_oidc(&[], true, now), OidcChoice::Sealed));
        assert!(matches!(choose_oidc(&[], false, now), OidcChoice::Absent));
    }

    #[test]
    fn oidc_jwt_iat_used_for_ordering_without_expires_at() {
        use base64::{engine::general_purpose, Engine as _};

        let payload = general_purpose::URL_SAFE_NO_PAD.encode(r#"{"iat": 1700000000}"#);
        let token = format!("header.{payload}.sig");
        assert_eq!(jwt_iat(&token), Some(1700000000));

        let bundles = parse_oidc_bundles(&serde_json::json!({
            OIDC_TOKENS_KEY: { "access_token": token, "id_token": token },
            OIDC_FALLBACK_KEY: {
                "access_token": format!("header.{}.", general_purpose::URL_SAFE_NO_PAD.encode(r#"{"iat": 1600000000}"#)),
                "id_token": "id-fallback",
                "expires_at": 1_800_000_000,
            },
        }));
        assert_eq!(bundles.len(), 2);
        assert_eq!(bundles[0].issued_at, Some(1700000000));
        assert_eq!(bundles[1].expires_at, Some(1_800_000_000));
        // The bundle with an explicit future expiry wins over the iat-only one.
        let choice = choose_oidc(&bundles, false, 1_700_000_100);
        assert!(matches!(choice, OidcChoice::Usable { .. }));
    }

    #[test]
    fn normalize_epoch_accepts_float_timestamps() {
        // Vibe writes float epochs (`1797848847.0`, `1797841689.9374785`);
        // `as_i64` alone would silently drop them and disable the expiry guard.
        assert_eq!(
            normalize_epoch(Some(&serde_json::json!(1797848847.0))),
            Some(1797848847)
        );
        assert_eq!(
            normalize_epoch(Some(&serde_json::json!(1797841689.9374785))),
            Some(1797841689)
        );
        assert_eq!(
            normalize_epoch(Some(&serde_json::json!("1797848847.5"))),
            Some(1797848847)
        );
        assert_eq!(
            normalize_epoch(Some(&serde_json::json!(1797848847))),
            Some(1797848847)
        );
        // Millisecond epochs normalize down.
        assert_eq!(
            normalize_epoch(Some(&serde_json::json!(1797848847123.5))),
            Some(1797848847)
        );
        assert_eq!(normalize_epoch(None), None);
    }

    #[test]
    fn jwt_identity_reads_email_then_username_claims() {
        use base64::{engine::general_purpose, Engine as _};

        let token_with = |claims: &str| {
            let payload = general_purpose::URL_SAFE_NO_PAD.encode(claims);
            format!("header.{payload}.sig")
        };

        assert_eq!(
            jwt_identity(&token_with(
                r#"{"email":"dev@example.com","preferred_username":"dev"}"#
            )),
            Some("dev@example.com".to_string())
        );
        assert_eq!(
            jwt_identity(&token_with(r#"{"preferred_username":"dev"}"#)),
            Some("dev".to_string())
        );
        // Blank claims fall through to the next identity claim.
        assert_eq!(
            jwt_identity(&token_with(r#"{"email":"  ","preferred_username":"dev"}"#)),
            Some("dev".to_string())
        );
        // Opaque API keys and malformed tokens carry no identity.
        assert_eq!(jwt_identity("sk-opaque-key"), None);
        assert_eq!(jwt_identity("header.not-base64.sig"), None);
        assert_eq!(jwt_identity(&token_with(r#"{"sub":"user-123"}"#)), None);
    }

    #[test]
    fn keyring_blob_decodes_plain_and_hex_json() {
        let plain = r#"{"access_token": "tok", "expires_at": 12345}"#;
        assert!(decode_keyring_blob(plain).is_some());

        // macOS `security -w` hex-encoded UTF-8 JSON.
        let hex: String = plain
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<_>>()
            .concat();
        let decoded = decode_keyring_blob(&hex).expect("hex-decoded");
        assert_eq!(decoded["access_token"], "tok");
        assert_eq!(decoded["expires_at"], 12345);

        // Non-hex garbage and odd-length hex are rejected.
        assert!(decode_keyring_blob("not json at all").is_none());
        assert!(decode_keyring_blob("abc").is_none());
    }

    // -- admin + cookie -----------------------------------------------------

    #[test]
    fn admin_resolution_follows_env_then_keychain() {
        let store = FakeStore::with_secret(secrets::MISTRAL_ADMIN_API_KEY_ACCOUNT, "sk-admin");
        let (value, source) = resolve_admin_with(None, &store).expect("admin");
        assert_eq!(value.expose(), "sk-admin");
        assert_eq!(source, "keychain");

        let (value, source) =
            resolve_admin_with(Some("sk-admin-env".to_string()), &store).expect("admin env");
        assert_eq!(value.expose(), "sk-admin-env");
        assert_eq!(source, "environment");

        assert!(resolve_admin_with(None, &FakeStore::default()).is_none());
    }

    #[test]
    fn cookie_validation_rejects_control_chars_and_filters_console_headers() {
        // Control characters are rejected outright.
        assert!(resolve_cookie_with(
            Some("ory_session_x=1\u{1}".to_string()),
            &FakeStore::default()
        )
        .is_none());

        // `Cookie:` prefix stripping + ory_session requirement (secrets.rs).
        let cookie = secrets::validate_mistral_cookie(
            "Cookie: other=2; ory_session_verifier=abc; csrftoken=csrf-1; junk=x",
        )
        .expect("valid cookie");
        assert_eq!(cookie.csrftoken(), Some("csrf-1"));
        // Console forwarding carries ONLY ory_session_* + csrftoken.
        assert_eq!(
            cookie.console_header_value(),
            "ory_session_verifier=abc; csrftoken=csrf-1"
        );
        // The admin lane forwards the full sanitized pair set.
        assert_eq!(
            cookie.header_value(),
            "other=2; ory_session_verifier=abc; csrftoken=csrf-1; junk=x"
        );

        // A cookie without any ory_session_* pair is invalid.
        assert!(secrets::validate_mistral_cookie("csrftoken=abc; other=2").is_none());

        // Keychain fallback validates too.
        let store = FakeStore::with_secret(
            secrets::MISTRAL_CONSOLE_COOKIE_ACCOUNT,
            "ory_session_k=9; csrftoken=c9",
        );
        let (cookie, source) = resolve_cookie_with(None, &store).expect("keychain cookie");
        assert_eq!(source, "keychain");
        assert_eq!(cookie.csrftoken(), Some("c9"));
    }

    // -- key_status ---------------------------------------------------------

    #[test]
    fn key_status_reports_redacted_presence_and_sources() {
        let tmp = tempfile::tempdir().expect("temp dir");
        std::fs::write(tmp.path().join(".env"), "MISTRAL_API_KEY=sk-vibe-env\n").expect("env file");
        let store = FakeStore::with_secret(
            secrets::MISTRAL_CONSOLE_COOKIE_ACCOUNT,
            "ory_session_k=9; csrftoken=c9",
        );

        let status = key_status_with(&store, true, Some(tmp.path()), probes());
        assert!(status.standard.configured);
        assert_eq!(status.standard.source.as_deref(), Some("vibe_env"));
        // API-key sources carry no local identity claim.
        assert_eq!(status.standard.account_email, None);
        assert!(!status.admin.configured);
        assert_eq!(status.admin.source.as_deref(), Some("none"));
        assert!(status.cookie.configured);
        assert_eq!(status.cookie.source.as_deref(), Some("keychain"));

        // Expired OIDC surfaces as a detection-only state.
        let expired_home = tempfile::tempdir().expect("temp dir 2");
        let expired_file = serde_json::json!({
            OIDC_TOKENS_KEY: {
                "access_token": "oidc-expired",
                "expires_at": chrono::Utc::now().timestamp() - 10,
            },
        });
        std::fs::write(
            expired_home.path().join(OIDC_FILE_NAME),
            serde_json::to_vec(&expired_file).expect("json"),
        )
        .expect("oidc file");
        let status = key_status_with(
            &FakeStore::default(),
            true,
            Some(expired_home.path()),
            probes(),
        );
        assert!(!status.standard.configured);
        assert_eq!(status.standard.source.as_deref(), Some("vibe_oidc_expired"));
    }
}
