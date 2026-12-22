use std::path::Path;

use zeroize::{Zeroize, Zeroizing};

use crate::{db::Db, error::AppError, settings};

/// Keychain service name. This intentionally matches the Tauri/Flatpak app
/// identifier; changing it orphans existing credentials.
pub const SERVICE: &str = "io.github.siddheshgunjal.TokenFlow";
pub const DEEPSEEK_ACCOUNT: &str = "deepseek-api-key";
pub const DEEPSEEK_KEY_ENV: &str = "DEEPSEEK_API_KEY";

/// Keychain accounts for TokenFlow-managed GitHub Copilot credentials. The
/// Device-Flow OAuth token and the Fine-Grained billing PAT are stored
/// exclusively in the OS keychain under these names (host-namespaced for
/// Enterprise accounts). They are never written to SQLite, JSON files, or
/// logs.
pub const COPILOT_OAUTH_ACCOUNT: &str = "copilot-oauth-token";
pub const COPILOT_BILLING_PAT_ACCOUNT: &str = "copilot-billing-pat";
/// Keychain accounts for the optional "Sign in with Google" fallback of the
/// Antigravity and Gemini providers. The stored value is the serialized
/// `GoogleOAuthCredential` JSON (access/refresh tokens, expiry, email,
/// project, OAuth client). They are never written to SQLite, JSON files, or
/// logs, and Google's own local credential files (`~/.gemini/oauth_creds.json`)
/// are only ever read read-only and never copied into these slots.
pub const ANTIGRAVITY_OAUTH_ACCOUNT: &str = "antigravity-google-oauth";
pub const GEMINI_OAUTH_ACCOUNT: &str = "gemini-google-oauth";
/// Ephemeral environment-variable fallbacks named in keychain error guidance.
/// They are read per-request by the auth discovery chain, never persisted.
pub const COPILOT_TOKEN_ENV: &str = "COPILOT_API_TOKEN";
pub const COPILOT_BILLING_PAT_ENV: &str = "GITHUB_COPILOT_BILLING_PAT";
/// Keychain accounts for optional TokenFlow-managed OpenCode credentials:
/// the Go API key (override for the local `opencode-go` DB credential) and
/// the Console session cookie (fallback for OpenCode 1.x or OAuth failures).
/// The primary credentials are discovered read-only from the shared
/// `opencode.db` at request time; these slots are never written to SQLite,
/// JSON files, or logs.
pub const OPENCODE_API_KEY_ACCOUNT: &str = "opencode-api-key";
pub const OPENCODE_CONSOLE_COOKIE_ACCOUNT: &str = "opencode-console-cookie";
/// Ephemeral environment-variable fallbacks for the OpenCode slots above.
pub const OPENCODE_API_KEY_ENV: &str = "OPENCODE_API_KEY";
pub const OPENCODE_CONSOLE_COOKIE_ENV: &str = "OPENCODE_CONSOLE_COOKIE";
/// Keychain account and ephemeral environment-variable override for the
/// OpenRouter API key. The environment value takes precedence over the
/// keychain entry and is never persisted.
pub const OPENROUTER_ACCOUNT: &str = "openrouter_api_key";
pub const OPENROUTER_KEY_ENV: &str = "OPENROUTER_API_KEY";
/// Keychain accounts for TokenFlow-managed Mistral credentials: the Standard
/// API key (`Authorization: Bearer`), the optional Enterprise Admin API key
/// (`x-api-key`), and the optional Admin web cookie (prepaid wallet credit
/// balance plus fallback budgets). They are never written to SQLite, JSON
/// files, or logs. Mistral Vibe's own `.env`, keyring, and OIDC stores are
/// only ever read read-only by the credential discovery chain and are never
/// copied into these slots.
pub const MISTRAL_API_KEY_ACCOUNT: &str = "mistral-api-key";
pub const MISTRAL_ADMIN_API_KEY_ACCOUNT: &str = "mistral-admin-api-key";
pub const MISTRAL_CONSOLE_COOKIE_ACCOUNT: &str = "mistral-console-cookie";
/// Ephemeral environment-variable overrides for the Mistral slots above. The
/// cookie slot also accepts the `TOKEN_MONITOR_MISTRAL_COOKIE` alias.
/// Environment values win over the keychain and are never persisted.
pub const MISTRAL_API_KEY_ENV: &str = "MISTRAL_API_KEY";
pub const MISTRAL_ADMIN_API_KEY_ENV: &str = "MISTRAL_ADMIN_API_KEY";
pub const MISTRAL_COOKIE_ENV: &str = "MISTRAL_COOKIE";
pub const MISTRAL_COOKIE_ENV_ALIAS: &str = "TOKEN_MONITOR_MISTRAL_COOKIE";

/// Where the active DeepSeek key came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    Environment,
    Keychain,
    LegacyDatabase,
}

impl KeySource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Environment => "environment",
            Self::Keychain => "keychain",
            Self::LegacyDatabase => "legacy",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("no OS keychain provider is available")]
    NoProvider,
    #[error("access to the OS keychain was denied")]
    AccessDenied,
    #[error("the OS keychain returned an error: {0}")]
    Backend(String),
}

/// The small surface we need from a credential store. Keeping this behind a
/// trait lets the migration logic run in tests without a real OS keychain.
pub trait SecretStore: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>, SecretError>;
    fn set(&self, account: &str, secret: &str) -> Result<(), SecretError>;
    fn delete(&self, account: &str) -> Result<(), SecretError>;
}

#[derive(Debug, Default)]
pub struct KeyringStore;

impl KeyringStore {
    pub fn new() -> Self {
        Self
    }

    fn entry(&self, account: &str) -> Result<keyring::Entry, SecretError> {
        keyring::Entry::new(SERVICE, account).map_err(map_keyring_error)
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>, SecretError> {
        match self.entry(account)?.get_password() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(map_keyring_error(err)),
        }
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), SecretError> {
        self.entry(account)?
            .set_password(secret)
            .map_err(map_keyring_error)
    }

    fn delete(&self, account: &str) -> Result<(), SecretError> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(map_keyring_error(err)),
        }
    }
}

fn map_keyring_error(err: keyring::Error) -> SecretError {
    match err {
        keyring::Error::NoEntry => SecretError::Backend("no matching keychain entry".to_string()),
        keyring::Error::NoStorageAccess(detail) => {
            tracing::warn!(%detail, "OS keychain storage is not accessible");
            SecretError::AccessDenied
        }
        keyring::Error::PlatformFailure(detail) => {
            let message = detail.to_string();
            if looks_like_missing_provider(&message) {
                SecretError::NoProvider
            } else {
                SecretError::Backend(truncate(&message, 240))
            }
        }
        other => SecretError::Backend(truncate(&other.to_string(), 240)),
    }
}

fn looks_like_missing_provider(message: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        let message = message.to_ascii_lowercase();
        message.contains("dbus")
            || message.contains("d-bus")
            || message.contains("secret service")
            || message.contains("secret-service")
            || message.contains("session bus")
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = message;
        false
    }
}

fn truncate(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        value.to_string()
    } else {
        let mut truncated: String = value.chars().take(max_chars).collect();
        truncated.push('…');
        truncated
    }
}

/// A secret that does not print itself in logs or debug output and is wiped
/// from memory when dropped.
#[derive(Clone)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    fn from_zeroizing(value: Zeroizing<String>) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Secret([REDACTED])")
    }
}

/// The resolved secret plus the state the UI needs to explain it.
#[derive(Debug, Default)]
pub struct SecretState {
    key: Option<Secret>,
    source: Option<KeySource>,
    error: Option<String>,
}

impl SecretState {
    fn new(key: Option<Secret>, source: Option<KeySource>, error: Option<String>) -> Self {
        Self { key, source, error }
    }

    pub fn key(&self) -> Option<Secret> {
        self.key.clone()
    }

    pub fn has_key(&self) -> bool {
        self.key.is_some()
    }

    pub fn source(&self) -> Option<KeySource> {
        self.source
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

/// Resolve the active DeepSeek key and migrate a legacy SQLite copy.
///
/// Precedence is environment → OS keychain → legacy SQLite. Any environment
/// value is never persisted. A legacy SQLite row is migrated to the keychain
/// and then scrubbed; if the keychain is unavailable the row is kept so the
/// user does not lose the key, and the caller surfaces a warning.
pub fn resolve(db: &Db, store: &dyn SecretStore) -> SecretState {
    resolve_with(env_deepseek_key(), db, store)
}

fn resolve_with(env_key: Option<Secret>, db: &Db, store: &dyn SecretStore) -> SecretState {
    let env_present = env_key.is_some();
    let legacy = read_legacy_key(db);
    let keychain = store.get(DEEPSEEK_ACCOUNT);

    match keychain {
        Ok(Some(keychain_value)) => {
            let warning = scrub_legacy(db)
                .err()
                .map(|err| format!("The key is in the OS keychain, but the old SQLite copy could not be removed: {err}"));
            let key = match env_key {
                Some(env) => env,
                None => Secret::from_zeroizing(keychain_value),
            };
            let source = if env_present {
                KeySource::Environment
            } else {
                KeySource::Keychain
            };
            SecretState::new(Some(key), Some(source), warning)
        }
        Ok(None) => match legacy {
            Some(legacy_key) => migrate_legacy(legacy_key, env_key, env_present, db, store),
            None => {
                let source = env_present.then_some(KeySource::Environment);
                SecretState::new(env_key, source, None)
            }
        },
        Err(err) => {
            let warning = user_message(&err);
            let (key, source) = match (env_key, legacy) {
                (Some(env), _) => (Some(env), Some(KeySource::Environment)),
                (None, Some(legacy_key)) => (Some(legacy_key), Some(KeySource::LegacyDatabase)),
                (None, None) => (None, None),
            };
            SecretState::new(key, source, Some(warning))
        }
    }
}

fn migrate_legacy(
    legacy_key: Secret,
    env_key: Option<Secret>,
    env_present: bool,
    db: &Db,
    store: &dyn SecretStore,
) -> SecretState {
    match store.set(DEEPSEEK_ACCOUNT, legacy_key.expose()) {
        Ok(()) => match store.get(DEEPSEEK_ACCOUNT) {
            Ok(Some(read_back)) if read_back.as_str() == legacy_key.expose() => {
                let warning = scrub_legacy(db).err().map(|err| {
                    format!(
                        "The key was moved to the OS keychain, but the SQLite copy could not be removed: {err}"
                    )
                });
                let key = match env_key {
                    Some(env) => env,
                    None => legacy_key,
                };
                let source = if env_present {
                    KeySource::Environment
                } else {
                    KeySource::Keychain
                };
                SecretState::new(Some(key), Some(source), warning)
            }
            Ok(_) => {
                let key = match env_key {
                    Some(env) => env,
                    None => legacy_key,
                };
                let source = if env_present {
                    KeySource::Environment
                } else {
                    KeySource::LegacyDatabase
                };
                SecretState::new(
                    Some(key),
                    Some(source),
                    Some(
                        "The key was written to the OS keychain but could not be verified; the SQLite copy was kept."
                            .to_string(),
                    ),
                )
            }
            Err(err) => {
                let key = match env_key {
                    Some(env) => env,
                    None => legacy_key,
                };
                let source = if env_present {
                    KeySource::Environment
                } else {
                    KeySource::LegacyDatabase
                };
                SecretState::new(
                    Some(key),
                    Some(source),
                    Some(format!("{} The SQLite copy was kept.", user_message(&err))),
                )
            }
        },
        Err(err) => {
            let key = match env_key {
                Some(env) => env,
                None => legacy_key,
            };
            let source = if env_present {
                KeySource::Environment
            } else {
                KeySource::LegacyDatabase
            };
            SecretState::new(Some(key), Some(source), Some(user_message(&err)))
        }
    }
}

fn read_legacy_key(db: &Db) -> Option<Secret> {
    match db.get_setting(settings::LEGACY_DEEPSEEK_KEY) {
        Ok(Some(mut value)) => {
            let trimmed = value.trim().to_string();
            value.zeroize();
            if trimmed.is_empty() {
                None
            } else {
                Some(Secret::new(trimmed))
            }
        }
        Ok(None) => None,
        Err(err) => {
            tracing::warn!(%err, "could not read the legacy DeepSeek API key");
            None
        }
    }
}

fn scrub_legacy(db: &Db) -> Result<(), AppError> {
    db.delete_setting_secure(settings::LEGACY_DEEPSEEK_KEY)
}

/// Remove the legacy plaintext key during an explicit delete. This is public so
/// the Settings action can remove an unmigrated key even when the OS keychain is
/// unavailable.
pub fn remove_legacy_key(db: &Db) -> Result<(), AppError> {
    scrub_legacy(db)
}

fn env_deepseek_key() -> Option<Secret> {
    std::env::var(DEEPSEEK_KEY_ENV).ok().and_then(|mut value| {
        let trimmed = value.trim().to_string();
        value.zeroize();
        if trimmed.is_empty() {
            None
        } else {
            Some(Secret::new(trimmed))
        }
    })
}

/// Turn a keychain failure into a message that points at the right fix for the
/// current platform, including the Flatpak sandbox permission that is required
/// for Secret Service access.
pub fn user_message(err: &SecretError) -> String {
    user_message_for(err, DEEPSEEK_KEY_ENV)
}

/// Like [`user_message`], but names the environment variable the user can set
/// as the ephemeral no-keychain fallback. Used for credentials other than the
/// DeepSeek key (for example the Copilot OAuth token and billing PAT).
pub fn user_message_for(err: &SecretError, env_var_name: &str) -> String {
    let base = match err {
        SecretError::NoProvider => {
            if is_flatpak() {
                "TokenFlow cannot reach the system keyring from this Flatpak sandbox. The Flatpak build must include --talk-name=org.freedesktop.secrets.".to_string()
            } else if cfg!(target_os = "linux") {
                "No Secret Service keyring provider was found. Install and start gnome-keyring or a compatible provider.".to_string()
            } else if cfg!(target_os = "macos") {
                "TokenFlow could not access the macOS Keychain. Unlock the login keychain and try again.".to_string()
            } else {
                "TokenFlow could not access Windows Credential Manager. Check your organization's credential policy.".to_string()
            }
        }
        SecretError::AccessDenied => {
            if is_flatpak() {
                "TokenFlow was denied access to the system keyring from this Flatpak sandbox. The Flatpak build must include --talk-name=org.freedesktop.secrets.".to_string()
            } else if cfg!(target_os = "linux") {
                "Access to the Secret Service keyring was denied. Unlock the keyring or start a Secret Service provider.".to_string()
            } else if cfg!(target_os = "macos") {
                "Access to the macOS Keychain was denied. Unlock the login keychain and allow TokenFlow to access it.".to_string()
            } else {
                "Access to Windows Credential Manager was denied. Check your organization's credential policy.".to_string()
            }
        }
        SecretError::Backend(detail) => {
            format!("The OS keychain rejected the request: {detail}.")
        }
    };

    format!("{base} You can set {env_var_name} to use a key without OS keychain storage.")
}

/// Keychain account for a TokenFlow-managed Copilot credential on the given
/// host. `github.com` (and an empty host) uses the bare account name; any
/// Enterprise host is namespaced with `:<host>` so personal and Enterprise
/// credentials never collide.
pub fn copilot_account(base: &str, host: &str) -> String {
    let host = host.trim();
    if host.is_empty() || host.eq_ignore_ascii_case("github.com") {
        base.to_string()
    } else {
        format!("{base}:{host}")
    }
}

/// Keychain account slot for the GitHub Sign-In (Device Flow) OAuth token.
pub fn copilot_oauth_account(host: &str) -> String {
    copilot_account(COPILOT_OAUTH_ACCOUNT, host)
}

/// Keychain account slot for the Fine-Grained billing PAT.
pub fn copilot_billing_pat_account(host: &str) -> String {
    copilot_account(COPILOT_BILLING_PAT_ACCOUNT, host)
}

/// Store a TokenFlow-managed Copilot credential (Device-Flow OAuth token or
/// Fine-Grained billing PAT) **exclusively** in the OS keychain.
///
/// The incoming value is trimmed, zeroized, wrapped in [`Secret`], written,
/// and then verified with an immediate read-back. On any keychain failure the
/// function fails closed with an actionable platform-specific error: the
/// credential is never persisted to SQLite, files, or logs as a fallback.
pub fn store_copilot_credential(
    store: &dyn SecretStore,
    account: &str,
    incoming: &str,
    env_var_name: &str,
) -> Result<(), AppError> {
    let mut incoming = incoming.to_string();
    let trimmed = incoming.trim().to_string();
    incoming.zeroize();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "The GitHub Copilot credential is empty.".to_string(),
        ));
    }

    let secret = Secret::new(trimmed);
    store
        .set(account, secret.expose())
        .map_err(|err| AppError::Secret(user_message_for(&err, env_var_name)))?;

    match store.get(account) {
        Ok(Some(read_back)) if read_back.as_str() == secret.expose() => Ok(()),
        Ok(_) => Err(AppError::Secret(
            "The credential could not be verified in the OS keychain after writing, so it was not kept. Nothing was saved anywhere else. Please retry.".to_string(),
        )),
        Err(err) => Err(AppError::Secret(user_message_for(&err, env_var_name))),
    }
}

/// Remove a TokenFlow-managed Copilot credential from the OS keychain
/// (sign-out / remove-PAT). Deleting a missing entry is a success.
pub fn delete_copilot_credential(
    store: &dyn SecretStore,
    account: &str,
    env_var_name: &str,
) -> Result<(), AppError> {
    store
        .delete(account)
        .map_err(|err| AppError::Secret(user_message_for(&err, env_var_name)))
}

/// Resolve a TokenFlow-managed Copilot credential from the OS keychain for
/// the UI's status surface.
///
/// Unlike the DeepSeek key there is no environment or legacy-database
/// fallback here: credentials discovered from external tools (`gh` CLI,
/// Copilot extension config, env vars) are used read-only at request time by
/// the auth discovery chain and are never copied into TokenFlow's keychain
/// slots or in-memory state.
pub fn resolve_copilot_secret(store: &dyn SecretStore, account: &str) -> SecretState {
    match store.get(account) {
        Ok(Some(value)) => SecretState::new(
            Some(Secret::from_zeroizing(value)),
            Some(KeySource::Keychain),
            None,
        ),
        Ok(None) => SecretState::default(),
        Err(err) => SecretState::new(None, None, Some(user_message_for(&err, COPILOT_TOKEN_ENV))),
    }
}

/// Store a TokenFlow-managed OpenCode credential (Go API key or Console
/// cookie) **exclusively** in the OS keychain, with the same fail-closed
/// read-back verification as [`store_copilot_credential`].
pub fn store_opencode_credential(
    store: &dyn SecretStore,
    account: &str,
    incoming: &str,
    env_var_name: &str,
) -> Result<(), AppError> {
    let mut incoming = incoming.to_string();
    let trimmed = incoming.trim().to_string();
    incoming.zeroize();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "The OpenCode credential is empty.".to_string(),
        ));
    }

    let secret = Secret::new(trimmed);
    store
        .set(account, secret.expose())
        .map_err(|err| AppError::Secret(user_message_for(&err, env_var_name)))?;

    match store.get(account) {
        Ok(Some(read_back)) if read_back.as_str() == secret.expose() => Ok(()),
        Ok(_) => Err(AppError::Secret(
            "The credential could not be verified in the OS keychain after writing, so it was not kept. Nothing was saved anywhere else. Please retry.".to_string(),
        )),
        Err(err) => Err(AppError::Secret(user_message_for(&err, env_var_name))),
    }
}

/// Remove a TokenFlow-managed OpenCode credential from the OS keychain.
/// Deleting a missing entry is a success.
pub fn delete_opencode_credential(
    store: &dyn SecretStore,
    account: &str,
    env_var_name: &str,
) -> Result<(), AppError> {
    store
        .delete(account)
        .map_err(|err| AppError::Secret(user_message_for(&err, env_var_name)))
}

/// Resolve a TokenFlow-managed OpenCode credential from the OS keychain,
/// falling back to the ephemeral environment variable when the keychain has
/// no entry. Environment values are used read-only and never persisted.
pub fn resolve_opencode_secret(
    store: &dyn SecretStore,
    account: &str,
    env_var_name: &str,
) -> SecretState {
    match store.get(account) {
        Ok(Some(value)) => SecretState::new(
            Some(Secret::from_zeroizing(value)),
            Some(KeySource::Keychain),
            None,
        ),
        Ok(None) => match std::env::var(env_var_name) {
            Ok(value) if !value.trim().is_empty() => {
                SecretState::new(Some(Secret::new(value)), Some(KeySource::Environment), None)
            }
            _ => SecretState::default(),
        },
        Err(err) => SecretState::new(None, None, Some(user_message_for(&err, env_var_name))),
    }
}

fn env_openrouter_key() -> Option<Secret> {
    std::env::var(OPENROUTER_KEY_ENV)
        .ok()
        .and_then(|mut value| {
            let trimmed = value.trim().to_string();
            value.zeroize();
            if trimmed.is_empty() {
                None
            } else {
                Some(Secret::new(trimmed))
            }
        })
}

/// Resolve the active OpenRouter key.
///
/// Precedence is environment → OS keychain, matching the DeepSeek key: any
/// `OPENROUTER_API_KEY` environment value wins and is never persisted.
/// The keychain entry is the fallback.
pub fn resolve_openrouter_secret(store: &dyn SecretStore) -> SecretState {
    resolve_openrouter_with(env_openrouter_key(), store)
}

fn resolve_openrouter_with(env_key: Option<Secret>, store: &dyn SecretStore) -> SecretState {
    if let Some(env) = env_key {
        return SecretState::new(Some(env), Some(KeySource::Environment), None);
    }
    match store.get(OPENROUTER_ACCOUNT) {
        Ok(Some(value)) => SecretState::new(
            Some(Secret::from_zeroizing(value)),
            Some(KeySource::Keychain),
            None,
        ),
        Ok(None) => SecretState::default(),
        Err(err) => SecretState::new(None, None, Some(user_message_for(&err, OPENROUTER_KEY_ENV))),
    }
}

/// Store the TokenFlow-managed OpenRouter API key **exclusively** in the OS
/// keychain, with the same fail-closed read-back verification as
/// [`store_opencode_credential`].
pub fn store_openrouter_credential(
    store: &dyn SecretStore,
    incoming: &str,
) -> Result<(), AppError> {
    let mut incoming = incoming.to_string();
    let trimmed = incoming.trim().to_string();
    incoming.zeroize();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "The OpenRouter API key is empty.".to_string(),
        ));
    }

    let secret = Secret::new(trimmed);
    store
        .set(OPENROUTER_ACCOUNT, secret.expose())
        .map_err(|err| AppError::Secret(user_message_for(&err, OPENROUTER_KEY_ENV)))?;

    match store.get(OPENROUTER_ACCOUNT) {
        Ok(Some(read_back)) if read_back.as_str() == secret.expose() => Ok(()),
        Ok(_) => Err(AppError::Secret(
            "The credential could not be verified in the OS keychain after writing, so it was not kept. Nothing was saved anywhere else. Please retry.".to_string(),
        )),
        Err(err) => Err(AppError::Secret(user_message_for(&err, OPENROUTER_KEY_ENV))),
    }
}

/// Remove the TokenFlow-managed OpenRouter API key from the OS keychain.
/// Deleting a missing entry is a success.
pub fn delete_openrouter_credential(store: &dyn SecretStore) -> Result<(), AppError> {
    store
        .delete(OPENROUTER_ACCOUNT)
        .map_err(|err| AppError::Secret(user_message_for(&err, OPENROUTER_KEY_ENV)))
}

fn env_mistral_value(names: &[&str]) -> Option<Secret> {
    for name in names {
        if let Ok(mut value) = std::env::var(name) {
            let trimmed = value.trim().to_string();
            value.zeroize();
            if !trimmed.is_empty() {
                return Some(Secret::new(trimmed));
            }
        }
    }
    None
}

/// Resolve a TokenFlow-managed Mistral credential (Standard or Admin API key)
/// from the environment and then the OS keychain, mirroring the OpenRouter
/// precedence: any environment value wins and is never persisted.
pub fn resolve_mistral_secret(
    store: &dyn SecretStore,
    account: &str,
    env_var_name: &str,
) -> SecretState {
    resolve_mistral_with(
        env_mistral_value(&[env_var_name]),
        store,
        account,
        env_var_name,
    )
}

/// Resolve the Admin web cookie, checking `MISTRAL_COOKIE` first and then the
/// `TOKEN_MONITOR_MISTRAL_COOKIE` alias before the keychain slot.
pub fn resolve_mistral_cookie_secret(store: &dyn SecretStore) -> SecretState {
    resolve_mistral_with(
        env_mistral_value(&[MISTRAL_COOKIE_ENV, MISTRAL_COOKIE_ENV_ALIAS]),
        store,
        MISTRAL_CONSOLE_COOKIE_ACCOUNT,
        MISTRAL_COOKIE_ENV,
    )
}

fn resolve_mistral_with(
    env_value: Option<Secret>,
    store: &dyn SecretStore,
    account: &str,
    env_var_name: &str,
) -> SecretState {
    if let Some(env) = env_value {
        return SecretState::new(Some(env), Some(KeySource::Environment), None);
    }
    match store.get(account) {
        Ok(Some(value)) => SecretState::new(
            Some(Secret::from_zeroizing(value)),
            Some(KeySource::Keychain),
            None,
        ),
        Ok(None) => SecretState::default(),
        Err(err) => SecretState::new(None, None, Some(user_message_for(&err, env_var_name))),
    }
}

/// Store a TokenFlow-managed Mistral credential (Standard API key, Admin API
/// key, or Admin web cookie) **exclusively** in the OS keychain, with the
/// same fail-closed read-back verification as [`store_opencode_credential`].
pub fn store_mistral_credential(
    store: &dyn SecretStore,
    account: &str,
    incoming: &str,
    env_var_name: &str,
) -> Result<(), AppError> {
    let mut incoming = incoming.to_string();
    let trimmed = incoming.trim().to_string();
    incoming.zeroize();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "The Mistral credential is empty.".to_string(),
        ));
    }

    let secret = Secret::new(trimmed);
    store
        .set(account, secret.expose())
        .map_err(|err| AppError::Secret(user_message_for(&err, env_var_name)))?;

    match store.get(account) {
        Ok(Some(read_back)) if read_back.as_str() == secret.expose() => Ok(()),
        Ok(_) => Err(AppError::Secret(
            "The credential could not be verified in the OS keychain after writing, so it was not kept. Nothing was saved anywhere else. Please retry.".to_string(),
        )),
        Err(err) => Err(AppError::Secret(user_message_for(&err, env_var_name))),
    }
}

/// Remove a TokenFlow-managed Mistral credential from the OS keychain.
/// Deleting a missing entry is a success.
pub fn delete_mistral_credential(
    store: &dyn SecretStore,
    account: &str,
    env_var_name: &str,
) -> Result<(), AppError> {
    store
        .delete(account)
        .map_err(|err| AppError::Secret(user_message_for(&err, env_var_name)))
}

/// A validated Mistral Admin web cookie: the sanitized `name=value` pairs and
/// the optional `csrftoken` extracted for the `X-CSRFTOKEN` header. Cookie
/// values are secrets: the custom `Debug` impl prints only the pair names.
#[derive(Clone, PartialEq, Eq)]
pub struct MistralCookie {
    pairs: Vec<(String, String)>,
    csrftoken: Option<String>,
}

impl MistralCookie {
    /// The sanitized pairs rendered as a `Cookie` header value (for
    /// `admin.mistral.ai`).
    pub fn header_value(&self) -> String {
        render_cookie_pairs(&self.pairs)
    }

    /// The pairs safe to forward to `console.mistral.ai`: only `ory_session_*`
    /// and `csrftoken`, rendered as a `Cookie` header value.
    pub fn console_header_value(&self) -> String {
        let console: Vec<(String, String)> = self
            .pairs
            .iter()
            .filter(|(name, _)| is_ory_session(name) || name == "csrftoken")
            .cloned()
            .collect();
        render_cookie_pairs(&console)
    }

    /// The `csrftoken` value for the `X-CSRFTOKEN` header, when present.
    pub fn csrftoken(&self) -> Option<&str> {
        self.csrftoken.as_deref()
    }
}

fn is_ory_session(name: &str) -> bool {
    name.starts_with("ory_session_")
}

fn render_cookie_pairs(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

impl std::fmt::Debug for MistralCookie {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MistralCookie")
            .field(
                "pair_names",
                &self.pairs.iter().map(|(name, _)| name).collect::<Vec<_>>(),
            )
            .field("has_csrftoken", &self.csrftoken.is_some())
            .finish()
    }
}

/// Validate a raw Mistral Admin web cookie: reject control characters
/// (`\u0000-\u001f`, `\u007f`), strip an optional leading `Cookie:` prefix,
/// split on `;` and trim each `name=value` pair, validate RFC token /
/// cookie-octet syntax, require at least one non-empty `ory_session_*` pair,
/// and extract the optional `csrftoken` for the `X-CSRFTOKEN` header.
/// Returns `None` when the cookie is invalid.
pub fn validate_mistral_cookie(raw: &str) -> Option<MistralCookie> {
    if raw.is_empty() || raw.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}') {
        return None;
    }

    let body = raw.trim();
    let body = if body.len() >= "cookie:".len()
        && body[.."cookie:".len()].eq_ignore_ascii_case("cookie:")
    {
        body["cookie:".len()..].trim()
    } else {
        body
    };

    let mut pairs: Vec<(String, String)> = Vec::new();
    for part in body.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (name, value) = part.split_once('=')?;
        let name = name.trim();
        let value = value.trim();
        if !is_valid_cookie_name(name) || !is_valid_cookie_value(value) {
            return None;
        }
        // First occurrence wins; duplicates are dropped.
        if !pairs.iter().any(|(existing, _)| existing == name) {
            pairs.push((name.to_string(), value.to_string()));
        }
    }

    if !pairs
        .iter()
        .any(|(name, value)| is_ory_session(name) && !value.is_empty())
    {
        return None;
    }

    let csrftoken = pairs
        .iter()
        .find(|(name, _)| name == "csrftoken")
        .map(|(_, value)| value.clone())
        .filter(|value| !value.is_empty());

    Some(MistralCookie { pairs, csrftoken })
}

/// RFC 7230 `tchar` — the only characters allowed in a cookie name.
fn is_valid_cookie_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    '!' | '#'
                        | '$'
                        | '%'
                        | '&'
                        | '\''
                        | '*'
                        | '+'
                        | '-'
                        | '.'
                        | '^'
                        | '_'
                        | '`'
                        | '|'
                        | '~'
                )
        })
}

/// RFC 6265 `cookie-octet`: printable ASCII excluding space, `"`, `,`, `;`,
/// and `\` (control characters were rejected globally).
fn is_valid_cookie_value(value: &str) -> bool {
    value
        .chars()
        .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | ',' | ';' | '\\'))
}

/// Store a TokenFlow-managed Google OAuth credential (Antigravity or Gemini
/// PKCE loopback sign-in) **exclusively** in the OS keychain, with the same
/// fail-closed read-back verification as [`store_copilot_credential`].
pub fn store_google_credential(
    store: &dyn SecretStore,
    account: &str,
    incoming: &str,
) -> Result<(), AppError> {
    let mut incoming = incoming.to_string();
    let trimmed = incoming.trim().to_string();
    incoming.zeroize();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "The Google credential is empty.".to_string(),
        ));
    }

    let secret = Secret::new(trimmed);
    store
        .set(account, secret.expose())
        .map_err(|err| AppError::Secret(google_user_message(&err)))?;

    match store.get(account) {
        Ok(Some(read_back)) if read_back.as_str() == secret.expose() => Ok(()),
        Ok(_) => Err(AppError::Secret(
            "The credential could not be verified in the OS keychain after writing, so it was not kept. Nothing was saved anywhere else. Please retry.".to_string(),
        )),
        Err(err) => Err(AppError::Secret(google_user_message(&err))),
    }
}

/// Remove a TokenFlow-managed Google OAuth credential from the OS keychain
/// (sign-out). Deleting a missing entry is a success.
pub fn delete_google_credential(store: &dyn SecretStore, account: &str) -> Result<(), AppError> {
    store
        .delete(account)
        .map_err(|err| AppError::Secret(google_user_message(&err)))
}

/// Platform-specific keychain failure message without the DeepSeek-style
/// environment-variable hint (Google OAuth credentials have no env fallback).
fn google_user_message(err: &SecretError) -> String {
    match err {
        SecretError::NoProvider => {
            if is_flatpak() {
                "TokenFlow cannot reach the system keyring from this Flatpak sandbox. The Flatpak build must include --talk-name=org.freedesktop.secrets.".to_string()
            } else if cfg!(target_os = "linux") {
                "No Secret Service keyring provider was found. Install and start gnome-keyring or a compatible provider.".to_string()
            } else if cfg!(target_os = "macos") {
                "TokenFlow could not access the macOS Keychain. Unlock the login keychain and try again.".to_string()
            } else {
                "TokenFlow could not access Windows Credential Manager. Check your organization's credential policy.".to_string()
            }
        }
        SecretError::AccessDenied => {
            if cfg!(target_os = "linux") {
                "Access to the Secret Service keyring was denied. Unlock the keyring or start a Secret Service provider.".to_string()
            } else if cfg!(target_os = "macos") {
                "Access to the macOS Keychain was denied. Unlock the login keychain and allow TokenFlow to access it.".to_string()
            } else {
                "Access to Windows Credential Manager was denied. Check your organization's credential policy.".to_string()
            }
        }
        SecretError::Backend(detail) => {
            format!("The OS keychain rejected the request: {detail}.")
        }
    }
}

/// Flatpak does not virtualize Secret Service; the app reaches the host keyring
/// through the sandbox's filtered D-Bus proxy when the manifest grants
/// `--talk-name=org.freedesktop.secrets`.
pub fn is_flatpak() -> bool {
    Path::new("/.flatpak-info").exists() || std::env::var_os("FLATPAK_ID").is_some()
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        path::Path,
        sync::{
            atomic::{AtomicBool, Ordering},
            Mutex,
        },
    };

    use super::*;
    use crate::settings;

    #[derive(Default)]
    struct FakeStore {
        entries: Mutex<HashMap<String, String>>,
        fail_get: AtomicBool,
        fail_set: AtomicBool,
        fail_delete: AtomicBool,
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
    }

    impl SecretStore for FakeStore {
        fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>, SecretError> {
            if self.fail_get.swap(false, Ordering::SeqCst) {
                return Err(SecretError::AccessDenied);
            }
            Ok(self
                .entries
                .lock()
                .expect("entries")
                .get(account)
                .cloned()
                .map(Zeroizing::new))
        }

        fn set(&self, account: &str, secret: &str) -> Result<(), SecretError> {
            if self.fail_set.swap(false, Ordering::SeqCst) {
                return Err(SecretError::Backend("test set failure".to_string()));
            }
            self.entries
                .lock()
                .expect("entries")
                .insert(account.to_string(), secret.to_string());
            Ok(())
        }

        fn delete(&self, account: &str) -> Result<(), SecretError> {
            if self.fail_delete.swap(false, Ordering::SeqCst) {
                return Err(SecretError::Backend("test delete failure".to_string()));
            }
            self.entries.lock().expect("entries").remove(account);
            Ok(())
        }
    }

    fn test_db() -> Db {
        Db::open(Path::new(":memory:")).expect("in-memory database")
    }

    #[test]
    fn migrates_a_legacy_key_to_the_keychain() {
        let db = test_db();
        db.set_setting(settings::LEGACY_DEEPSEEK_KEY, "sk-legacy")
            .expect("legacy key");
        let store = FakeStore::default();

        let state = resolve_with(None, &db, &store);

        assert_eq!(state.source(), Some(KeySource::Keychain));
        assert_eq!(state.key().expect("key").expose(), "sk-legacy");
        assert_eq!(
            store
                .get(DEEPSEEK_ACCOUNT)
                .expect("keychain")
                .expect("stored")
                .as_str(),
            "sk-legacy"
        );
        assert!(db
            .get_setting(settings::LEGACY_DEEPSEEK_KEY)
            .expect("legacy lookup")
            .is_none());
    }

    #[test]
    fn keychain_wins_over_a_legacy_row() {
        let db = test_db();
        db.set_setting(settings::LEGACY_DEEPSEEK_KEY, "sk-legacy")
            .expect("legacy key");
        let store = FakeStore::with_secret(DEEPSEEK_ACCOUNT, "sk-keychain");

        let state = resolve_with(None, &db, &store);

        assert_eq!(state.source(), Some(KeySource::Keychain));
        assert_eq!(state.key().expect("key").expose(), "sk-keychain");
        assert!(db
            .get_setting(settings::LEGACY_DEEPSEEK_KEY)
            .expect("legacy lookup")
            .is_none());
    }

    #[test]
    fn environment_wins_without_being_persisted() {
        let db = test_db();
        db.set_setting(settings::LEGACY_DEEPSEEK_KEY, "sk-legacy")
            .expect("legacy key");
        let store = FakeStore::with_secret(DEEPSEEK_ACCOUNT, "sk-keychain");
        let env = Secret::new("sk-environment".to_string());

        let state = resolve_with(Some(env), &db, &store);

        assert_eq!(state.source(), Some(KeySource::Environment));
        assert_eq!(state.key().expect("key").expose(), "sk-environment");
        assert_eq!(
            store
                .get(DEEPSEEK_ACCOUNT)
                .expect("keychain")
                .expect("stored")
                .as_str(),
            "sk-keychain"
        );
    }

    #[test]
    fn environment_migrates_a_legacy_row_but_keeps_the_env_key() {
        let db = test_db();
        db.set_setting(settings::LEGACY_DEEPSEEK_KEY, "sk-legacy")
            .expect("legacy key");
        let store = FakeStore::default();
        let env = Secret::new("sk-environment".to_string());

        let state = resolve_with(Some(env), &db, &store);

        assert_eq!(state.source(), Some(KeySource::Environment));
        assert_eq!(state.key().expect("key").expose(), "sk-environment");
        assert_eq!(
            store
                .get(DEEPSEEK_ACCOUNT)
                .expect("keychain")
                .expect("stored")
                .as_str(),
            "sk-legacy"
        );
        assert!(db
            .get_setting(settings::LEGACY_DEEPSEEK_KEY)
            .expect("legacy lookup")
            .is_none());
    }

    #[test]
    fn keychain_failure_keeps_the_legacy_key() {
        let db = test_db();
        db.set_setting(settings::LEGACY_DEEPSEEK_KEY, "sk-legacy")
            .expect("legacy key");
        let store = FakeStore::default();
        store.fail_get.store(true, Ordering::SeqCst);

        let state = resolve_with(None, &db, &store);

        assert_eq!(state.source(), Some(KeySource::LegacyDatabase));
        assert_eq!(state.key().expect("key").expose(), "sk-legacy");
        assert!(state.error().is_some());
        assert_eq!(
            db.get_setting(settings::LEGACY_DEEPSEEK_KEY)
                .expect("legacy lookup")
                .as_deref(),
            Some("sk-legacy")
        );
    }

    #[test]
    fn retry_migrates_after_a_transient_failure() {
        let db = test_db();
        db.set_setting(settings::LEGACY_DEEPSEEK_KEY, "sk-legacy")
            .expect("legacy key");
        let store = FakeStore::default();
        store.fail_get.store(true, Ordering::SeqCst);

        let first = resolve_with(None, &db, &store);
        assert_eq!(first.source(), Some(KeySource::LegacyDatabase));

        let second = resolve_with(None, &db, &store);
        assert_eq!(second.source(), Some(KeySource::Keychain));
        assert!(db
            .get_setting(settings::LEGACY_DEEPSEEK_KEY)
            .expect("legacy lookup")
            .is_none());
    }

    #[test]
    fn no_key_is_reported_as_empty() {
        let db = test_db();
        let store = FakeStore::default();

        let state = resolve_with(None, &db, &store);

        assert!(!state.has_key());
        assert_eq!(state.source(), None);
        assert!(state.error().is_none());
    }

    #[test]
    fn deleting_a_missing_entry_is_success() {
        let store = FakeStore::default();
        assert!(store.delete(DEEPSEEK_ACCOUNT).is_ok());
    }

    #[test]
    fn copilot_accounts_namespace_enterprise_hosts() {
        assert_eq!(copilot_oauth_account(""), "copilot-oauth-token");
        assert_eq!(copilot_oauth_account("github.com"), "copilot-oauth-token");
        assert_eq!(copilot_oauth_account("GITHUB.COM"), "copilot-oauth-token");
        assert_eq!(
            copilot_oauth_account("company.ghe.com"),
            "copilot-oauth-token:company.ghe.com"
        );
        assert_eq!(
            copilot_billing_pat_account(" ghe.corp.internal "),
            "copilot-billing-pat:ghe.corp.internal"
        );
        assert_eq!(
            copilot_billing_pat_account("github.com"),
            "copilot-billing-pat"
        );
    }

    #[test]
    fn copilot_credential_round_trips_through_the_keychain() {
        let store = FakeStore::default();
        let account = copilot_oauth_account("github.com");

        store_copilot_credential(&store, &account, "  ghu_test_token  ", COPILOT_TOKEN_ENV)
            .expect("credential stored");

        let state = resolve_copilot_secret(&store, &account);
        assert!(state.has_key());
        assert_eq!(state.key().expect("key").expose(), "ghu_test_token");
        assert_eq!(state.source(), Some(KeySource::Keychain));
        assert!(state.error().is_none());

        // A second credential for a different host lives in its own slot.
        let enterprise = copilot_oauth_account("company.ghe.com");
        store_copilot_credential(&store, &enterprise, "ghu_ent", COPILOT_TOKEN_ENV)
            .expect("enterprise credential stored");
        assert_eq!(
            resolve_copilot_secret(&store, &account)
                .key()
                .expect("github.com key")
                .expose(),
            "ghu_test_token"
        );
        assert_eq!(
            resolve_copilot_secret(&store, &enterprise)
                .key()
                .expect("enterprise key")
                .expose(),
            "ghu_ent"
        );
    }

    #[test]
    fn copilot_credential_fails_closed_when_the_keychain_denies_writes() {
        let store = FakeStore::default();
        store.fail_set.store(true, Ordering::SeqCst);
        let account = copilot_billing_pat_account("github.com");

        let err =
            store_copilot_credential(&store, &account, "github_pat_x", COPILOT_BILLING_PAT_ENV)
                .expect_err("write must fail closed");
        let message = err.to_string();
        assert!(message.contains("GITHUB_COPILOT_BILLING_PAT"));
        // Fail closed: nothing was persisted anywhere as a fallback.
        assert!(store.entries.lock().expect("entries").is_empty());
    }

    #[test]
    fn copilot_credential_rejects_empty_input() {
        let store = FakeStore::default();
        let account = copilot_oauth_account("github.com");

        assert!(store_copilot_credential(&store, &account, "   ", COPILOT_TOKEN_ENV).is_err());
        assert!(store.entries.lock().expect("entries").is_empty());
    }

    #[test]
    fn copilot_secret_resolution_reports_keychain_errors() {
        let store = FakeStore::with_secret(&copilot_oauth_account("github.com"), "ghu_test");
        store.fail_get.store(true, Ordering::SeqCst);

        let state = resolve_copilot_secret(&store, &copilot_oauth_account("github.com"));
        assert!(!state.has_key());
        let error = state.error().expect("keychain error surfaced");
        assert!(error.contains("COPILOT_API_TOKEN"));

        // A missing entry resolves to an empty state, not an error.
        let missing = resolve_copilot_secret(&store, &copilot_billing_pat_account("github.com"));
        assert!(!missing.has_key());
        assert!(missing.error().is_none());
    }

    #[test]
    fn copilot_credential_deletion_is_idempotent() {
        let store = FakeStore::with_secret(&copilot_oauth_account("github.com"), "ghu_test");
        let account = copilot_oauth_account("github.com");

        delete_copilot_credential(&store, &account, COPILOT_TOKEN_ENV).expect("delete");
        assert!(!resolve_copilot_secret(&store, &account).has_key());
        // Deleting a missing entry is a success, matching the DeepSeek store.
        delete_copilot_credential(&store, &account, COPILOT_TOKEN_ENV).expect("idempotent delete");
    }

    #[test]
    fn copilot_user_message_names_the_environment_variable() {
        let message = user_message_for(&SecretError::NoProvider, COPILOT_TOKEN_ENV);
        assert!(message.contains("COPILOT_API_TOKEN"));
        let pat_message = user_message_for(&SecretError::NoProvider, COPILOT_BILLING_PAT_ENV);
        assert!(pat_message.contains("GITHUB_COPILOT_BILLING_PAT"));
        // The DeepSeek message keeps its original wording.
        assert!(user_message(&SecretError::NoProvider).contains("DEEPSEEK_API_KEY"));
    }

    #[test]
    fn openrouter_environment_wins_without_being_persisted() {
        let store = FakeStore::with_secret(OPENROUTER_ACCOUNT, "sk-or-keychain");
        let env = Secret::new("sk-or-environment".to_string());

        let state = resolve_openrouter_with(Some(env), &store);

        assert_eq!(state.source(), Some(KeySource::Environment));
        assert_eq!(state.key().expect("key").expose(), "sk-or-environment");
        // The environment value is never copied into the keychain.
        assert_eq!(
            store
                .get(OPENROUTER_ACCOUNT)
                .expect("keychain")
                .expect("stored")
                .as_str(),
            "sk-or-keychain"
        );
    }

    #[test]
    fn openrouter_credential_round_trips_through_the_keychain() {
        let store = FakeStore::default();

        store_openrouter_credential(&store, "  sk-or-v1-test  ").expect("credential stored");

        let state = resolve_openrouter_with(None, &store);
        assert!(state.has_key());
        assert_eq!(state.key().expect("key").expose(), "sk-or-v1-test");
        assert_eq!(state.source(), Some(KeySource::Keychain));
        assert!(state.error().is_none());
    }

    #[test]
    fn openrouter_credential_fails_closed_when_the_keychain_denies_writes() {
        let store = FakeStore::default();
        store.fail_set.store(true, Ordering::SeqCst);

        let err = store_openrouter_credential(&store, "sk-or-v1-test")
            .expect_err("write must fail closed");
        let message = err.to_string();
        assert!(message.contains("OPENROUTER_API_KEY"));
        // Fail closed: nothing was persisted anywhere as a fallback.
        assert!(store.entries.lock().expect("entries").is_empty());
    }

    #[test]
    fn openrouter_credential_rejects_empty_input() {
        let store = FakeStore::default();

        assert!(store_openrouter_credential(&store, "   ").is_err());
        assert!(store.entries.lock().expect("entries").is_empty());
    }

    #[test]
    fn openrouter_secret_resolution_reports_keychain_errors() {
        let store = FakeStore::with_secret(OPENROUTER_ACCOUNT, "sk-or-v1-test");
        store.fail_get.store(true, Ordering::SeqCst);

        let state = resolve_openrouter_with(None, &store);
        assert!(!state.has_key());
        let error = state.error().expect("keychain error surfaced");
        assert!(error.contains("OPENROUTER_API_KEY"));

        // A missing entry resolves to an empty state, not an error.
        let empty = FakeStore::default();
        let missing = resolve_openrouter_with(None, &empty);
        assert!(!missing.has_key());
        assert!(missing.error().is_none());
    }

    #[test]
    fn openrouter_credential_deletion_is_idempotent() {
        let store = FakeStore::with_secret(OPENROUTER_ACCOUNT, "sk-or-v1-test");

        delete_openrouter_credential(&store).expect("delete");
        assert!(!resolve_openrouter_with(None, &store).has_key());
        // Deleting a missing entry is a success, matching the other stores.
        delete_openrouter_credential(&store).expect("idempotent delete");
    }
}
