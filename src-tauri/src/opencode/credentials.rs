//! Read-only discovery of OpenCode credentials and the shared SQLite store.
//!
//! OpenCode (CLI + Desktop) owns `~/.local/share/opencode/opencode.db`;
//! TokenFlow opens it strictly read-only (`SQLITE_OPEN_READ_ONLY`,
//! `busy_timeout = 250`, `query_only = ON`, immutable-URI fallback) and never
//! writes to it. Credentials are re-read per poll because OpenCode rotates its
//! own OAuth tokens. Nothing discovered here is ever copied into the
//! TokenFlow keychain, SQLite, settings, or logs.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::{secrets, settings::Settings};

/// The OpenCode OAuth credential discovered read-only from the shared store.
#[derive(Debug, Clone)]
pub struct OpenCodeOAuth {
    pub access: String,
    /// Unix milliseconds; `None`/`0` means "no expiry reported".
    pub expires_ms: Option<i64>,
    pub email: Option<String>,
    pub org_id: Option<String>,
    pub org_name: Option<String>,
}

impl OpenCodeOAuth {
    pub fn is_expired(&self, now_ms: i64) -> bool {
        match self.expires_ms {
            Some(exp) if exp > 0 => exp <= now_ms,
            _ => false,
        }
    }
}

/// Everything the pollers need to authenticate against `opencode.ai`.
#[derive(Debug, Default)]
pub struct OpenCodeCredentials {
    pub oauth: Option<OpenCodeOAuth>,
    /// OpenCode Go API key (`credential` row `opencode-go`, legacy
    /// `auth.json`, or the TokenFlow keychain/env override).
    pub go_key: Option<String>,
    /// `"go_key"` when a Go key is present, `"oauth"` for the OAuth token,
    /// `"none"` when neither was found.
    pub source: &'static str,
}

// ---------------------------------------------------------------------------
// Data-dir + DB resolution
// ---------------------------------------------------------------------------

/// `$OPENCODE_DB` handling: `:memory:` disables the store, absolute paths are
/// used as-is, relative paths resolve against the data directory.
///
/// Sandboxed builds (Flatpak/Snap) point `XDG_DATA_HOME` at a private app
/// data dir while the host OpenCode store lives under `~/.local/share` —
/// mirroring the Copilot `XDG_CONFIG_HOME` handling, both candidates are
/// considered and the one that actually holds an OpenCode store wins.
pub fn resolve_data_dir(settings: &Settings) -> Option<PathBuf> {
    let configured = settings.opencode_config_dir.trim();
    if !configured.is_empty() {
        return Some(expand_tilde(PathBuf::from(configured)));
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed).join("opencode"));
        }
    }
    if let Some(home) = crate::claude::parser::home_dir() {
        candidates.push(home.join(".local").join("share").join("opencode"));
    }
    for candidate in &candidates {
        if opencode_store_exists(candidate) {
            return Some(candidate.clone());
        }
    }
    candidates.into_iter().next()
}

/// True when `dir` holds any OpenCode store artifact (SQLite store under the
/// current or legacy name, or the legacy `auth.json` credential file).
fn opencode_store_exists(dir: &Path) -> bool {
    dir.join("opencode.db").exists()
        || dir.join("opencode-local.db").exists()
        || dir.join("auth.json").exists()
}

fn expand_tilde(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy().to_string();
    if text == "~" {
        if let Some(home) = crate::claude::parser::home_dir() {
            return home;
        }
    }
    if let Some(rest) = text.strip_prefix("~/") {
        if let Some(home) = crate::claude::parser::home_dir() {
            return home.join(rest);
        }
    }
    path
}

/// Resolves the shared OpenCode SQLite store: `$OPENCODE_DB` override first,
/// then `opencode.db`, then the legacy `opencode-local.db` name. Returns
/// `None` when no store file exists (`:memory:` counts as "no store").
pub fn resolve_db_path(settings: &Settings) -> Option<PathBuf> {
    let data_dir = resolve_data_dir(settings)?;
    if let Ok(db) = std::env::var("OPENCODE_DB") {
        let trimmed = db.trim();
        if !trimmed.is_empty() {
            if trimmed == ":memory:" {
                return None;
            }
            let candidate = PathBuf::from(trimmed);
            let resolved = if candidate.is_absolute() {
                candidate
            } else {
                data_dir.join(candidate)
            };
            return resolved.exists().then_some(resolved);
        }
    }
    let primary = data_dir.join("opencode.db");
    if primary.exists() {
        return Some(primary);
    }
    let legacy = data_dir.join("opencode-local.db");
    legacy.exists().then_some(legacy)
}

/// True when a legacy OpenCode 1.x `auth.json` (or `$OPENCODE_AUTH_CONTENT`)
/// credential file exists even without a SQLite store.
pub fn legacy_auth_exists(settings: &Settings) -> bool {
    if let Ok(content) = std::env::var("OPENCODE_AUTH_CONTENT") {
        if !content.trim().is_empty() {
            return true;
        }
    }
    resolve_data_dir(settings)
        .map(|dir| dir.join("auth.json").exists())
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Read-only SQLite access
// ---------------------------------------------------------------------------

/// Opens an external SQLite store strictly read-only. The primary open fails
/// on read-only mounts that cannot create the WAL index; the fallback uses an
/// `immutable=1` URI open, which accepts that un-checkpointed WAL commits stay
/// invisible until OpenCode checkpoints them (the file watermark detects the
/// change on the next scan).
pub fn open_read_only(path: &Path) -> Result<Connection, String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .or_else(|_| {
            let uri = format!("file:{}?mode=ro&immutable=1", path.display());
            Connection::open_with_flags(
                uri,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
            )
        })
        .map_err(|err| err.to_string())?;
    conn.busy_timeout(Duration::from_millis(250))
        .map_err(|err| err.to_string())?;
    conn.pragma_update(None, "query_only", true)
        .map_err(|err| err.to_string())?;
    Ok(conn)
}

// ---------------------------------------------------------------------------
// Credential parsing
// ---------------------------------------------------------------------------

fn json_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn metadata_str(metadata: Option<&Value>, key: &str) -> Option<String> {
    metadata?
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_oauth(value: &Value) -> Option<OpenCodeOAuth> {
    let kind = value.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if !kind.eq_ignore_ascii_case("oauth") {
        return None;
    }
    let access = value
        .get("access")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let metadata = value.get("metadata").filter(|m| m.is_object());
    Some(OpenCodeOAuth {
        access: access.to_string(),
        expires_ms: json_i64(value.get("expires")).filter(|n| *n > 0),
        email: metadata_str(metadata, "email"),
        org_id: metadata_str(metadata, "orgID"),
        org_name: metadata_str(metadata, "orgName"),
    })
}

fn parse_go_key(value: &Value) -> Option<String> {
    let kind = value.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if !(kind.eq_ignore_ascii_case("key") || kind.eq_ignore_ascii_case("api")) {
        return None;
    }
    value
        .get("key")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn credential_value(conn: &Connection, integration_id: &str) -> Option<Value> {
    // Missing/legacy schemas simply yield no row.
    let text: String = conn
        .query_row(
            "SELECT value FROM credential
             WHERE integration_id = ?1 AND (active = 1 OR active IS NULL)
             ORDER BY active DESC, time_created DESC, id DESC
             LIMIT 1",
            [integration_id],
            |row| row.get(0),
        )
        .ok()?;
    serde_json::from_str(&text).ok()
}

fn legacy_auth_value(settings: &Settings, integration_id: &str) -> Option<Value> {
    if let Ok(content) = std::env::var("OPENCODE_AUTH_CONTENT") {
        if let Ok(value) = serde_json::from_str::<Value>(content.trim()) {
            if let Some(found) = value.get(integration_id) {
                return Some(found.clone());
            }
        }
    }
    let data_dir = resolve_data_dir(settings)?;
    let raw = std::fs::read_to_string(data_dir.join("auth.json")).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    value.get(integration_id).cloned()
}

/// Reads the OpenCode OAuth token and Go API key from the shared store, with
/// the legacy `auth.json` / `$OPENCODE_AUTH_CONTENT` fallback for OpenCode
/// 1.x installs. Keychain overrides are applied by the callers.
pub fn read_credentials(settings: &Settings) -> OpenCodeCredentials {
    let mut creds = OpenCodeCredentials::default();
    if let Some(path) = resolve_db_path(settings) {
        if let Ok(conn) = open_read_only(&path) {
            creds.oauth = credential_value(&conn, "opencode").and_then(|v| parse_oauth(&v));
            creds.go_key = credential_value(&conn, "opencode-go").and_then(|v| parse_go_key(&v));
        }
    }
    if creds.oauth.is_none() {
        creds.oauth = legacy_auth_value(settings, "opencode").and_then(|v| parse_oauth(&v));
    }
    if creds.go_key.is_none() {
        creds.go_key = legacy_auth_value(settings, "opencode-go").and_then(|v| parse_go_key(&v));
    }
    creds.source = if creds.go_key.is_some() {
        "go_key"
    } else if creds.oauth.is_some() {
        "oauth"
    } else {
        "none"
    };
    creds
}

// ---------------------------------------------------------------------------
// TokenFlow-managed keychain/env slots
// ---------------------------------------------------------------------------

/// TokenFlow-managed OpenCode Go API key (keychain first, ephemeral env
/// fallback). Overrides the local `opencode-go` DB credential.
pub fn keychain_go_key() -> Option<String> {
    let store = secrets::KeyringStore::new();
    secrets::resolve_opencode_secret(
        &store,
        secrets::OPENCODE_API_KEY_ACCOUNT,
        secrets::OPENCODE_API_KEY_ENV,
    )
    .key()
    .map(|secret| secret.expose().to_string())
}

/// TokenFlow-managed OpenCode Console session cookie (keychain first,
/// ephemeral env fallback). Fallback for OpenCode 1.x or OAuth failures.
pub fn keychain_console_cookie() -> Option<String> {
    let store = secrets::KeyringStore::new();
    secrets::resolve_opencode_secret(
        &store,
        secrets::OPENCODE_CONSOLE_COOKIE_ACCOUNT,
        secrets::OPENCODE_CONSOLE_COOKIE_ENV,
    )
    .key()
    .map(|secret| secret.expose().to_string())
}

/// True when any credit-balance credential is usable: a TokenFlow-managed
/// or locally discovered Go API key, a non-expired local OAuth token, or a
/// stored Console cookie. Drives the Balance-tab visibility.
///
/// The Go API key is sufficient on its own for exact billing values — the
/// Console cookie is (and always was) an optional fallback.
pub fn has_billing_credential(settings: &Settings) -> bool {
    let managed = keychain_go_key().is_some() || keychain_console_cookie().is_some();
    let now_ms = chrono::Utc::now().timestamp_millis();
    has_billing_credential_from(&read_credentials(settings), managed, now_ms)
}

/// Pure core of [`has_billing_credential`]. A Go API key — managed in the
/// TokenFlow keychain/env or discovered from `opencode.db` — is sufficient on
/// its own; the Console cookie is only an optional fallback.
pub fn has_billing_credential_from(
    creds: &OpenCodeCredentials,
    managed_credential_configured: bool,
    now_ms: i64,
) -> bool {
    managed_credential_configured
        || creds.go_key.is_some()
        || creds
            .oauth
            .as_ref()
            .is_some_and(|oauth| !oauth.is_expired(now_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oauth_expiry_only_applies_to_positive_expires() {
        let oauth = parse_oauth(&serde_json::json!({
            "type": "oauth",
            "access": "token",
            "expires": 1_000,
            "metadata": { "email": "dev@example.com", "orgID": "org_1", "orgName": "Personal" }
        }))
        .expect("oauth");
        assert!(oauth.is_expired(1_000));
        assert!(!oauth.is_expired(999));
        assert_eq!(oauth.email.as_deref(), Some("dev@example.com"));
        assert_eq!(oauth.org_id.as_deref(), Some("org_1"));

        let no_expiry = parse_oauth(&serde_json::json!({
            "type": "oauth",
            "access": "token",
            "expires": 0
        }))
        .expect("oauth without expiry");
        assert!(!no_expiry.is_expired(i64::MAX));

        assert!(parse_oauth(&serde_json::json!({ "type": "key", "key": "k" })).is_none());
    }

    #[test]
    fn go_key_accepts_key_and_api_types() {
        assert_eq!(
            parse_go_key(&serde_json::json!({ "type": "key", "key": "abc" })).as_deref(),
            Some("abc")
        );
        assert_eq!(
            parse_go_key(&serde_json::json!({ "type": "api", "key": "def" })).as_deref(),
            Some("def")
        );
        assert!(parse_go_key(&serde_json::json!({ "type": "oauth", "access": "x" })).is_none());
        assert!(parse_go_key(&serde_json::json!({ "type": "key", "key": "  " })).is_none());
    }

    #[test]
    fn billing_credential_accepts_a_go_key_without_oauth_or_cookie() {
        let mut creds = OpenCodeCredentials::default();
        assert!(!has_billing_credential_from(&creds, false, 1_000));

        creds.go_key = Some("go-key".to_string());
        assert!(has_billing_credential_from(&creds, false, 1_000));

        // The TokenFlow-managed keychain/env key is sufficient even when the
        // local store has no credential at all.
        let empty = OpenCodeCredentials::default();
        assert!(has_billing_credential_from(&empty, true, 1_000));
    }

    #[test]
    fn billing_credential_ignores_expired_oauth_but_accepts_a_fresh_one() {
        let mut creds = OpenCodeCredentials {
            oauth: Some(OpenCodeOAuth {
                access: "token".to_string(),
                expires_ms: Some(999),
                email: None,
                org_id: None,
                org_name: None,
            }),
            ..OpenCodeCredentials::default()
        };
        assert!(!has_billing_credential_from(&creds, false, 1_000));

        creds.oauth.as_mut().expect("oauth").expires_ms = Some(1_001);
        assert!(has_billing_credential_from(&creds, false, 1_000));
    }

    #[test]
    fn store_exists_detects_db_and_legacy_artifacts() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert!(!opencode_store_exists(dir.path()));
        std::fs::write(dir.path().join("opencode.db"), []).expect("db");
        assert!(opencode_store_exists(dir.path()));

        let dir2 = tempfile::tempdir().expect("temp dir 2");
        std::fs::write(dir2.path().join("auth.json"), []).expect("legacy auth");
        assert!(opencode_store_exists(dir2.path()));
    }
}
