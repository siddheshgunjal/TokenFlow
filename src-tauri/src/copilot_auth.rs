//! GitHub Copilot host normalization and credential auto-discovery.
//!
//! Strict host isolation is a security invariant: a credential discovered
//! for `github.com` is never offered to an Enterprise host and vice versa.
//! Discovered credentials (environment variables, Copilot editor config, gh
//! CLI storage) are held in memory only as [`Secret`] and are **never**
//! copied into the TokenFlow keychain — only an explicit Device-Flow
//! sign-in is persisted via [`crate::secrets::store_copilot_credential`].

use std::path::{Path, PathBuf};

use crate::{
    secrets::{Secret, SecretState},
    settings::Settings,
};

/// The GitHub OAuth App client id used across the Copilot ecosystem for
/// Device Flow sign-in (locked in by the implementation plan).
pub const COPILOT_DEVICE_CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";

/// Prefix gh (and its Go keyring extension) uses when a keyring value is
/// stored base64-encoded rather than as plain UTF-8.
const GO_KEYRING_BASE64_PREFIX: &str = "go-keyring-base64:";

// ============================================================================
// Host normalization
// ============================================================================

/// The normalized host triple used for every Copilot network call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopilotHosts {
    /// The host as configured by the user (`github.com` when unset).
    pub display_host: String,
    /// REST/API host: `api.github.com`, `api.tenant.ghe.com`, `api.<ghes>`.
    pub api_host: String,
    /// Device Flow host (the page the user visits to enter the code).
    pub device_host: String,
}

/// Normalizes a user-supplied host into the API/device triple without
/// touching the filesystem:
/// - empty / `github.com` → `github.com` + `api.github.com`
/// - `tenant.ghe.com` → `api.tenant.ghe.com`
/// - already `api.`-prefixed → kept as the API host; the device host is the
///   remainder (`api.github.com` → `github.com`)
/// - any other host → `api.<host>` (GHES)
///
/// Scheme prefixes, trailing slashes, and paths are stripped first. Custom
/// GHES hosts that publish an explicit `api_host` in gh's `hosts.yml` are
/// handled by [`resolve_copilot_hosts`], which overlays that value.
pub fn normalize_copilot_host(raw: &str) -> CopilotHosts {
    let host = clean_host(raw);
    if host.is_empty() || host.eq_ignore_ascii_case("github.com") {
        return CopilotHosts {
            display_host: "github.com".to_string(),
            api_host: "api.github.com".to_string(),
            device_host: "github.com".to_string(),
        };
    }
    if let Some(stripped) = host.strip_prefix("api.") {
        if !stripped.is_empty() {
            return CopilotHosts {
                display_host: stripped.to_string(),
                api_host: host.clone(),
                device_host: stripped.to_string(),
            };
        }
    }
    CopilotHosts {
        display_host: host.clone(),
        api_host: format!("api.{host}"),
        device_host: host,
    }
}

/// Like [`normalize_copilot_host`], but consults `~/.config/gh/hosts.yml`
/// (or the Windows equivalent) for an explicit `api_host` on custom GHES
/// hosts. `github.com` and `*.ghe.com` never need the lookup.
pub fn resolve_copilot_hosts(raw: &str) -> CopilotHosts {
    let mut hosts = normalize_copilot_host(raw);
    let needs_lookup = !hosts.display_host.eq_ignore_ascii_case("github.com")
        && !hosts.display_host.ends_with(".ghe.com");
    if !needs_lookup {
        return hosts;
    }
    if let Some(entry) = gh_hosts_yml_entry(&hosts.display_host) {
        if let Some(api) = entry.api_host {
            hosts.api_host = api;
        }
    }
    hosts
}

/// Strips scheme, path, and surrounding whitespace; lowercases.
fn clean_host(raw: &str) -> String {
    let mut host = raw.trim().to_ascii_lowercase();
    for scheme in ["https://", "http://"] {
        if let Some(stripped) = host.strip_prefix(scheme) {
            host = stripped.to_string();
        }
    }
    if let Some(end) = host.find('/') {
        host.truncate(end);
    }
    host.trim_end_matches(['.', ':']).to_string()
}

// ============================================================================
// Credential discovery
// ============================================================================

/// Where the effective Copilot API credential came from. Only
/// [`CopilotAuthSource::KeychainOauth`] is writable by TokenFlow; every
/// other source is read-only discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopilotAuthSource {
    /// TokenFlow-managed Device-Flow token in the OS keychain.
    KeychainOauth,
    /// `COPILOT_API_TOKEN` / `GITHUB_COPILOT_TOKEN` / host-matched `GH_*`.
    Environment,
    /// `~/.config/github-copilot/{apps,hosts}.json` (Copilot editor config).
    LocalCopilot,
    /// gh CLI keyring entry or `hosts.yml` `oauth_token`.
    GhCli,
}

impl CopilotAuthSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::KeychainOauth => "keychain_oauth",
            Self::Environment => "environment",
            Self::LocalCopilot => "local_copilot",
            Self::GhCli => "gh_cli",
        }
    }
}

/// An in-memory credential. Never serialized, never persisted, never placed
/// in SQLite, settings, or logs; redacted `Debug` via [`Secret`].
pub struct DiscoveredCredential {
    pub token: Secret,
    pub source: CopilotAuthSource,
}

/// Runs the full discovery precedence for the active host:
/// 1. TokenFlow OS keychain (host-namespaced `copilot-oauth-token[:host]`)
/// 2. Environment variables (host-matched)
/// 3. Local Copilot editor config (`apps.json` / `hosts.json`)
/// 4. gh CLI (keyring `gh:<host>`, then `hosts.yml` `oauth_token`)
///
/// Returns `None` when no credential exists for this host — the UI then
/// prompts "Local credentials not found — Sign in with GitHub".
pub fn discover_credential(
    oauth_state: &SecretState,
    settings: &Settings,
    hosts: &CopilotHosts,
) -> Option<DiscoveredCredential> {
    let _ = settings; // Reserved for future per-host overrides.

    // 1. TokenFlow keychain (already host-namespaced by the caller).
    if let Some(token) = oauth_state.key() {
        return Some(DiscoveredCredential {
            token,
            source: CopilotAuthSource::KeychainOauth,
        });
    }

    // 2. Environment variables.
    if let Some(value) = pick_env_credential(hosts) {
        return Some(DiscoveredCredential {
            token: Secret::new(value),
            source: CopilotAuthSource::Environment,
        });
    }

    // 3. Local Copilot editor config: the modern `auth.db` store (VS Code
    //    family + Zed) first, then the legacy `apps.json`/`hosts.json`
    //    files kept by older installs.
    let copilot_dirs = local_copilot_config_dirs();
    if let Some(token) = read_copilot_auth_db_token(&copilot_dirs, &hosts.display_host) {
        return Some(DiscoveredCredential {
            token: Secret::new(token),
            source: CopilotAuthSource::LocalCopilot,
        });
    }
    if let Some(token) = read_local_copilot_token(&copilot_dirs, &hosts.display_host) {
        return Some(DiscoveredCredential {
            token: Secret::new(token),
            source: CopilotAuthSource::LocalCopilot,
        });
    }

    // 4. gh CLI storage.
    if let Some(entry) = gh_hosts_yml_entry(&hosts.display_host) {
        if let Some(token) = entry.oauth_token {
            return Some(DiscoveredCredential {
                token: Secret::new(token),
                source: CopilotAuthSource::GhCli,
            });
        }
        if let Some(user) = entry.user.as_deref() {
            if let Some(token) = gh_keyring_token(&hosts.display_host, Some(user)) {
                return Some(DiscoveredCredential {
                    token: Secret::new(token),
                    source: CopilotAuthSource::GhCli,
                });
            }
        }
    }

    None
}

/// Picks the first usable environment credential for the host, in plan
/// precedence order. Host-matched: generic `GH_TOKEN`/`GITHUB_TOKEN` only
/// apply to `github.com` and `*.ghe.com`; GHES hosts require the explicit
/// `GH_ENTERPRISE_TOKEN`/`GITHUB_ENTERPRISE_TOKEN` so a github.com token is
/// never sent to an Enterprise API.
pub fn pick_env_credential(hosts: &CopilotHosts) -> Option<String> {
    for name in ["COPILOT_API_TOKEN", "GITHUB_COPILOT_TOKEN"] {
        if let Ok(value) = std::env::var(name) {
            if !value.trim().is_empty() {
                return Some(value);
            }
        }
    }

    let generic_host = hosts.display_host.eq_ignore_ascii_case("github.com")
        || hosts.display_host.ends_with(".ghe.com");
    let names: &[&str] = if generic_host {
        &["GH_TOKEN", "GITHUB_TOKEN"]
    } else {
        &["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"]
    };
    for name in names {
        if let Ok(value) = std::env::var(name) {
            if !value.trim().is_empty() {
                return Some(value);
            }
        }
    }
    None
}

// ============================================================================
// Local Copilot editor config (~/.config/github-copilot, %LOCALAPPDATA%)
// ============================================================================

/// Platform-specific `github-copilot` config directories (XDG on Linux,
/// `~/Library/Application Support` on macOS, `%LOCALAPPDATA%` on Windows).
pub fn local_copilot_config_dirs() -> Vec<PathBuf> {
    let Some(home) = dirs_home() else {
        return Vec::new();
    };
    local_copilot_config_dirs_for(&home, xdg_config_home_env().as_deref())
}

/// Pure path resolution for [`local_copilot_config_dirs`], drivable with
/// fake home directories in tests. On Linux both
/// `$XDG_CONFIG_HOME/github-copilot` and `$HOME/.config/github-copilot` are
/// candidates: sandboxed builds (Flatpak/Snap) point `XDG_CONFIG_HOME` at a
/// private app dir while host editor credentials still live under `~/.config`.
/// An XDG value equal to `~/.config` collapses to a single candidate.
pub fn local_copilot_config_dirs_for(home: &Path, xdg_config_home: Option<&Path>) -> Vec<PathBuf> {
    if cfg!(target_os = "windows") {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return vec![PathBuf::from(local).join("github-copilot")];
        }
        return vec![home.join("AppData/Local/github-copilot")];
    }
    if cfg!(target_os = "macos") {
        return vec![home.join("Library/Application Support/github-copilot")];
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(xdg) = xdg_config_home {
        dirs.push(xdg.join("github-copilot"));
    }
    let default = home.join(".config").join("github-copilot");
    if !dirs.contains(&default) {
        dirs.push(default);
    }
    dirs
}

/// `$XDG_CONFIG_HOME` when set and non-empty.
fn xdg_config_home_env() -> Option<PathBuf> {
    match std::env::var("XDG_CONFIG_HOME") {
        Ok(value) if !value.is_empty() => Some(PathBuf::from(value)),
        _ => None,
    }
}

/// Reads `oauth_token` for `host` from `apps.json`/`hosts.json` in each
/// directory. The top-level object is keyed by host; the token may sit
/// directly on the host object or one level deeper (app-nested form).
pub fn read_local_copilot_token(dirs: &[PathBuf], host: &str) -> Option<String> {
    for dir in dirs {
        for name in ["hosts.json", "apps.json"] {
            let path = dir.join(name);
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&content) else {
                continue;
            };
            let Some(object) = value.as_object() else {
                continue;
            };
            for (key, entry) in object {
                if !key.eq_ignore_ascii_case(host) {
                    continue;
                }
                if let Some(token) = extract_oauth_token(entry) {
                    return Some(token);
                }
            }
        }
    }
    None
}

/// Extracts `oauth_token` from a host entry, tolerating the app-nested form
/// (`{ "<app-id>": { "oauth_token": ... } }`).
fn extract_oauth_token(entry: &serde_json::Value) -> Option<String> {
    if let Some(token) = entry.get("oauth_token").and_then(|v| v.as_str()) {
        if !token.trim().is_empty() {
            return Some(token.to_string());
        }
    }
    if let Some(object) = entry.as_object() {
        for value in object.values() {
            if let Some(token) = value.get("oauth_token").and_then(|v| v.as_str()) {
                if !token.trim().is_empty() {
                    return Some(token.to_string());
                }
            }
        }
    }
    None
}

// ============================================================================
// Modern Copilot auth database (auth.db — VS Code family + Zed)
// ============================================================================

/// Reads the freshest OAuth token for `host` from the modern Copilot auth
/// store `auth.db` (SQLite) used by VS Code-family editors and Zed. The
/// `oauth_tokens.token_ciphertext` column is plaintext for schema version 0
/// (observed `ghu_` tokens); newer encrypted schemas may store opaque
/// bytes, which the shape guard in [`looks_like_github_token`] rejects.
/// Strict host isolation: only rows whose `auth_authority` matches `host`
/// (with or without an `api.` prefix) are considered. Degrades to `None`
/// on schema drift, unreadable files, or non-UTF-8 ciphertext — discovery
/// never fails because of this store.
pub fn read_copilot_auth_db_token(dirs: &[PathBuf], host: &str) -> Option<String> {
    for dir in dirs {
        let path = dir.join("auth.db");
        if !path.is_file() {
            continue;
        }
        // Read-only never read-write: the owning editor may be writing.
        let Some(conn) = crate::copilot::cli::open_read_only(&path) else {
            continue;
        };
        if let Some(token) = auth_db_token_for_host(&conn, host) {
            return Some(token);
        }
    }
    None
}

/// Queries `oauth_tokens` for `host`, preferring the most recently used
/// row. Accepts the bare (`github.com`) and `api.`-prefixed spellings of
/// the authority, case-insensitively.
fn auth_db_token_for_host(conn: &rusqlite::Connection, host: &str) -> Option<String> {
    let bare = host.trim().to_ascii_lowercase();
    let api_prefixed = format!("api.{bare}");
    let mut stmt = conn
        .prepare(
            "SELECT token_ciphertext FROM oauth_tokens
             WHERE auth_authority COLLATE NOCASE = ?1
                OR auth_authority COLLATE NOCASE = ?2
             ORDER BY last_used_at DESC, token_id DESC",
        )
        .ok()?;
    let rows = stmt
        .query_map(rusqlite::params![bare, api_prefixed], |row| {
            row.get::<_, rusqlite::types::Value>(0)
        })
        .ok()?;
    for value in rows.flatten() {
        // Real VS Code/Zed stores schema-0 ciphertext as a BLOB; some
        // writers (and older fixtures) use TEXT. Accept both shapes.
        let token = match value {
            rusqlite::types::Value::Text(text) => text,
            rusqlite::types::Value::Blob(bytes) => match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(_) => continue,
            },
            _ => continue,
        };
        let trimmed = token.trim();
        if looks_like_github_token(trimmed) {
            return Some(trimmed.to_string());
        }
    }
    None
}

/// Conservative shape guard for GitHub token material (input assumed
/// trimmed): modern prefixed tokens (`ghu_`, `gho_`, `ghp_`, `ghs_`,
/// `ghr_`, `github_pat_`) or legacy 40-character hex tokens. Keeps opaque
/// / encrypted column values from ever being treated as credentials.
fn looks_like_github_token(token: &str) -> bool {
    const PREFIXES: [&str; 6] = ["ghu_", "gho_", "ghp_", "ghs_", "ghr_", "github_pat_"];
    for prefix in PREFIXES {
        if let Some(rest) = token.strip_prefix(prefix) {
            // Prefixed tokens always carry a random tail.
            return !rest.is_empty();
        }
    }
    token.len() == 40 && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

// ============================================================================
// gh CLI storage (hosts.yml + OS keyring)
// ============================================================================

/// A parsed `hosts.yml` section for one host.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GhHostEntry {
    pub oauth_token: Option<String>,
    pub user: Option<String>,
    pub api_host: Option<String>,
}

/// Candidate `hosts.yml` paths in precedence order. Pure so tests can drive
/// it with fake home directories. On Unix both the XDG location and the
/// default `~/.config/gh/hosts.yml` are candidates: sandboxed builds
/// (Flatpak/Snap) point `XDG_CONFIG_HOME` at a private app dir while the
/// host gh CLI writes under `~/.config`. An XDG value equal to `~/.config`
/// collapses to a single candidate.
pub fn gh_hosts_yml_candidates_for(home: &Path, xdg_config_home: Option<&Path>) -> Vec<PathBuf> {
    if cfg!(target_os = "windows") {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return vec![PathBuf::from(appdata).join("GitHub CLI/hosts.yml")];
        }
        return vec![home.join("AppData/Roaming/GitHub CLI/hosts.yml")];
    }
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Some(xdg) = xdg_config_home {
        paths.push(xdg.join("gh/hosts.yml"));
    }
    let default = home.join(".config").join("gh/hosts.yml");
    if !paths.contains(&default) {
        paths.push(default);
    }
    paths
}

/// Reads and parses the `host` section of gh's `hosts.yml`, trying each
/// candidate location in precedence order until one parses.
pub fn gh_hosts_yml_entry(host: &str) -> Option<GhHostEntry> {
    let home = dirs_home()?;
    for path in gh_hosts_yml_candidates_for(&home, xdg_config_home_env().as_deref()) {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some(entry) = parse_gh_hosts_yml(&content, host) {
            return Some(entry);
        }
    }
    None
}

/// Minimal parser for gh's flat two-level `hosts.yml`:
///
/// ```yaml
/// github.com:
///     oauth_token: ghp_example
///     user: octocat
///     git_protocol: https
/// ghe.corp.com:
///     oauth_token: ghs_example
///     api_host: https://ghe.corp.com/api/v3
/// ```
///
/// Only the requested host's section is returned. Values may be quoted.
pub fn parse_gh_hosts_yml(content: &str, host: &str) -> Option<GhHostEntry> {
    let mut in_section = false;
    let mut entry = GhHostEntry::default();
    let mut found = false;

    for line in content.lines() {
        // A new top-level key (no leading whitespace, ends with ':') ends or
        // starts a section.
        let trimmed = line.trim_end();
        if trimmed.is_empty() || trimmed.trim_start() == trimmed {
            let is_section_start = trimmed.ends_with(':') && !trimmed.starts_with(' ');
            if is_section_start {
                let key = unquote(trimmed.trim_end_matches(':').trim());
                in_section = key.eq_ignore_ascii_case(host);
                if in_section {
                    found = true;
                }
                continue;
            }
        }
        if !in_section {
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let value = unquote(value.trim());
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "oauth_token" => entry.oauth_token = Some(value.to_string()),
            "user" => entry.user = Some(value.to_string()),
            "api_host" => entry.api_host = Some(normalize_api_host_url(value)),
            _ => {}
        }
    }

    found.then_some(entry)
}

/// Extracts the bare host from an `api_host` URL such as
/// `https://ghe.corp.com/api/v3` → `ghe.corp.com`.
fn normalize_api_host_url(value: &str) -> String {
    let mut host = value.trim().to_ascii_lowercase();
    for scheme in ["https://", "http://"] {
        if let Some(stripped) = host.strip_prefix(scheme) {
            host = stripped.to_string();
        }
    }
    if let Some(end) = host.find('/') {
        host.truncate(end);
    }
    host.trim_end_matches(['.', ':']).to_string()
}

fn unquote(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        return &value[1..value.len() - 1];
    }
    value
}

/// Looks up the gh keyring entry for `host`. gh stores service
/// `gh:<host>` with the account login as username; Windows may additionally
/// use the trailing-colon service variant. Values carrying the
/// `go-keyring-base64:` prefix are base64-decoded.
pub fn gh_keyring_token(host: &str, user: Option<&str>) -> Option<String> {
    let Some(user) = user else {
        return None; // keyring entries require a username; no enumeration API.
    };
    let services: Vec<String> = if cfg!(target_os = "windows") {
        vec![format!("gh:{host}:"), format!("gh:{host}")]
    } else {
        vec![format!("gh:{host}")]
    };
    for service in services {
        let Ok(entry) = keyring::Entry::new(&service, user) else {
            continue;
        };
        if let Ok(raw) = entry.get_password() {
            if let Some(token) = decode_go_keyring_value(&raw) {
                return Some(token);
            }
        }
    }
    None
}

/// Strips the `go-keyring-base64:` prefix and decodes the payload; plain
/// UTF-8 values are returned as-is (trimmed).
pub fn decode_go_keyring_value(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if let Some(payload) = raw.strip_prefix(GO_KEYRING_BASE64_PREFIX) {
        return base64_decode(payload);
    }
    if raw.is_empty() {
        return None;
    }
    Some(raw.to_string())
}

/// Tolerant base64 decoder (standard or URL-safe alphabet, padding and
/// whitespace ignored). Used only for the go-keyring prefix form.
fn base64_decode(input: &str) -> Option<String> {
    fn value_of(byte: u8) -> Option<u32> {
        match byte {
            b'A'..=b'Z' => Some((byte - b'A') as u32),
            b'a'..=b'z' => Some((byte - b'a' + 26) as u32),
            b'0'..=b'9' => Some((byte - b'0' + 52) as u32),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }

    let bytes: Vec<u8> = input
        .bytes()
        .filter(|b| *b != b'=' && !b.is_ascii_whitespace())
        .collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let mut accumulator: u32 = 0;
    let mut bits: u32 = 0;
    for byte in bytes {
        accumulator = (accumulator << 6) | value_of(byte)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((accumulator >> bits) as u8);
        }
    }
    String::from_utf8(out).ok()
}

fn dirs_home() -> Option<PathBuf> {
    dirs_or_none()
}

#[cfg(target_os = "windows")]
fn dirs_or_none() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

#[cfg(not(target_os = "windows"))]
fn dirs_or_none() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_github_and_enterprise_hosts() {
        let empty = normalize_copilot_host("");
        assert_eq!(empty.display_host, "github.com");
        assert_eq!(empty.api_host, "api.github.com");
        assert_eq!(empty.device_host, "github.com");

        let ghe = normalize_copilot_host("tenant.ghe.com");
        assert_eq!(ghe.api_host, "api.tenant.ghe.com");
        assert_eq!(ghe.device_host, "tenant.ghe.com");

        let messy = normalize_copilot_host("  HTTPS://Ghe.Corp.com/some/path  ");
        assert_eq!(messy.display_host, "ghe.corp.com");
        assert_eq!(messy.api_host, "api.ghe.corp.com");

        let already_api = normalize_copilot_host("api.github.com");
        assert_eq!(already_api.display_host, "github.com");
        assert_eq!(already_api.api_host, "api.github.com");
    }

    #[test]
    fn gh_hosts_yml_parses_sections_tokens_users_and_api_host() {
        let yaml = "\
github.com:
    oauth_token: ghp_example
    user: octocat
    git_protocol: https
ghe.corp.com:
    oauth_token: \"ghs_example\"
    user: dev
    api_host: https://ghe.corp.com/api/v3
";
        let github = parse_gh_hosts_yml(yaml, "github.com").expect("github section");
        assert_eq!(github.oauth_token.as_deref(), Some("ghp_example"));
        assert_eq!(github.user.as_deref(), Some("octocat"));
        assert_eq!(github.api_host, None);

        let ghes = parse_gh_hosts_yml(yaml, "GHE.CORP.COM").expect("ghes section");
        assert_eq!(ghes.oauth_token.as_deref(), Some("ghs_example"));
        assert_eq!(ghes.user.as_deref(), Some("dev"));
        assert_eq!(ghes.api_host.as_deref(), Some("ghe.corp.com"));

        assert!(parse_gh_hosts_yml(yaml, "missing.com").is_none());
    }

    #[test]
    fn decodes_go_keyring_base64_and_plain_values() {
        // "ghu_secret_token" base64-encoded (standard alphabet).
        let encoded = base64_encode_for_test("ghu_secret_token");
        let decoded = decode_go_keyring_value(&format!("go-keyring-base64:{encoded}"));
        assert_eq!(decoded.as_deref(), Some("ghu_secret_token"));

        // Plain UTF-8 values pass through untouched.
        assert_eq!(
            decode_go_keyring_value("ghp_plain").as_deref(),
            Some("ghp_plain")
        );
        assert_eq!(decode_go_keyring_value("   "), None);
        assert_eq!(
            decode_go_keyring_value("go-keyring-base64:!!!invalid"),
            None
        );
    }

    #[test]
    fn local_copilot_config_extracts_host_token_in_both_shapes() {
        let tmp = tempfile::TempDir::new().expect("tmp");
        let dir = tmp.path();

        // Flat hosts.json form.
        std::fs::write(
            dir.join("hosts.json"),
            r#"{"github.com":{"oauth_token":"ghu_flat"},"other.com":{"oauth_token":"no"}}"#,
        )
        .expect("write hosts.json");
        assert_eq!(
            read_local_copilot_token(&[dir.to_path_buf()], "github.com").as_deref(),
            Some("ghu_flat")
        );

        // App-nested apps.json form.
        let tmp2 = tempfile::TempDir::new().expect("tmp2");
        std::fs::write(
            tmp2.path().join("apps.json"),
            r#"{"github.com":{"github.copilot-chat":{"oauth_token":"ghu_nested"}}}"#,
        )
        .expect("write apps.json");
        assert_eq!(
            read_local_copilot_token(&[tmp2.path().to_path_buf()], "github.com").as_deref(),
            Some("ghu_nested")
        );

        // Wrong host yields nothing (strict isolation).
        assert_eq!(
            read_local_copilot_token(&[dir.to_path_buf()], "corp.ghe.com"),
            None
        );
    }

    #[test]
    fn local_copilot_config_dirs_cover_xdg_and_default_config() {
        let home = Path::new("/fake/home");

        // XDG unset: default ~/.config/github-copilot only.
        assert_eq!(
            local_copilot_config_dirs_for(home, None),
            vec![PathBuf::from("/fake/home/.config/github-copilot")]
        );

        // XDG equal to ~/.config collapses to a single candidate.
        assert_eq!(
            local_copilot_config_dirs_for(home, Some(Path::new("/fake/home/.config"))),
            vec![PathBuf::from("/fake/home/.config/github-copilot")]
        );

        // Sandboxed build (Flatpak): private XDG dir first, then the host
        // ~/.config dir so native editor credentials are still found.
        assert_eq!(
            local_copilot_config_dirs_for(home, Some(Path::new("/var/app/x/config"))),
            vec![
                PathBuf::from("/var/app/x/config/github-copilot"),
                PathBuf::from("/fake/home/.config/github-copilot"),
            ]
        );
    }

    #[test]
    fn gh_hosts_yml_candidates_cover_xdg_and_default_config() {
        let home = Path::new("/fake/home");

        // XDG unset: default ~/.config/gh/hosts.yml only.
        assert_eq!(
            gh_hosts_yml_candidates_for(home, None),
            vec![PathBuf::from("/fake/home/.config/gh/hosts.yml")]
        );

        // XDG equal to ~/.config collapses to a single candidate.
        assert_eq!(
            gh_hosts_yml_candidates_for(home, Some(Path::new("/fake/home/.config"))),
            vec![PathBuf::from("/fake/home/.config/gh/hosts.yml")]
        );

        // Sandboxed build (Flatpak): private XDG dir first, then the host
        // ~/.config dir so a native gh CLI install is still found.
        assert_eq!(
            gh_hosts_yml_candidates_for(home, Some(Path::new("/var/app/x/config"))),
            vec![
                PathBuf::from("/var/app/x/config/gh/hosts.yml"),
                PathBuf::from("/fake/home/.config/gh/hosts.yml"),
            ]
        );
    }

    /// Builds an `auth.db` fixture mirroring the real VS Code/Zed schema.
    fn make_auth_db(dir: &Path, rows: &[(&str, rusqlite::types::Value, i64)]) {
        let conn = rusqlite::Connection::open(dir.join("auth.db")).expect("create auth.db");
        conn.execute_batch(
            "CREATE TABLE oauth_tokens (
                token_id INTEGER PRIMARY KEY AUTOINCREMENT,
                auth_authority TEXT NOT NULL,
                oauth_client_id TEXT,
                user_login TEXT,
                scopes TEXT,
                token_ciphertext BLOB,
                token_schema_version INTEGER DEFAULT 0,
                source_editor_id TEXT,
                created_at INTEGER,
                updated_at INTEGER,
                last_used_at INTEGER
            );",
        )
        .expect("create oauth_tokens");
        for (authority, token, last_used_at) in rows {
            conn.execute(
                "INSERT INTO oauth_tokens (auth_authority, token_ciphertext, last_used_at)
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![authority, token, last_used_at],
            )
            .expect("insert token row");
        }
    }

    #[test]
    fn auth_db_reads_plaintext_token_for_matching_host() {
        let tmp = tempfile::TempDir::new().expect("tmp");
        make_auth_db(
            tmp.path(),
            &[
                (
                    "github.com",
                    rusqlite::types::Value::Text("ghu_old_token".into()),
                    100,
                ),
                (
                    "GitHub.COM",
                    rusqlite::types::Value::Text("ghu_case_token".into()),
                    50,
                ),
            ],
        );
        // Most recently used row wins; host match is case-insensitive.
        assert_eq!(
            read_copilot_auth_db_token(&[tmp.path().to_path_buf()], "github.com").as_deref(),
            Some("ghu_old_token")
        );

        // The `api.`-prefixed authority spelling also matches.
        let tmp2 = tempfile::TempDir::new().expect("tmp2");
        make_auth_db(
            tmp2.path(),
            &[(
                "api.github.com",
                rusqlite::types::Value::Text("ghu_api_form".into()),
                10,
            )],
        );
        assert_eq!(
            read_copilot_auth_db_token(&[tmp2.path().to_path_buf()], "github.com").as_deref(),
            Some("ghu_api_form")
        );
    }

    #[test]
    fn auth_db_reads_blob_ciphertext_stored_by_real_editors() {
        // Real VS Code/Zed store schema-0 ciphertext as a BLOB, not TEXT.
        let tmp = tempfile::TempDir::new().expect("tmp");
        make_auth_db(
            tmp.path(),
            &[
                (
                    "github.com",
                    rusqlite::types::Value::Blob(b"ghu_blob_fresh".to_vec()),
                    100,
                ),
                (
                    "github.com",
                    rusqlite::types::Value::Text("ghu_text_old".into()),
                    50,
                ),
            ],
        );
        // Freshest row wins across storage types.
        assert_eq!(
            read_copilot_auth_db_token(&[tmp.path().to_path_buf()], "github.com").as_deref(),
            Some("ghu_blob_fresh")
        );

        // Ordering still holds when the freshest row is TEXT.
        let tmp2 = tempfile::TempDir::new().expect("tmp2");
        make_auth_db(
            tmp2.path(),
            &[
                (
                    "github.com",
                    rusqlite::types::Value::Text("ghu_text_fresh".into()),
                    100,
                ),
                (
                    "github.com",
                    rusqlite::types::Value::Blob(b"ghu_blob_old".to_vec()),
                    50,
                ),
            ],
        );
        assert_eq!(
            read_copilot_auth_db_token(&[tmp2.path().to_path_buf()], "github.com").as_deref(),
            Some("ghu_text_fresh")
        );
    }

    #[test]
    fn auth_db_enforces_strict_host_isolation() {
        let tmp = tempfile::TempDir::new().expect("tmp");
        make_auth_db(
            tmp.path(),
            &[(
                "github.com",
                rusqlite::types::Value::Text("ghu_github_token".into()),
                100,
            )],
        );
        // A github.com token is never offered to an enterprise host...
        assert_eq!(
            read_copilot_auth_db_token(&[tmp.path().to_path_buf()], "corp.ghe.com"),
            None
        );
        // ...and an enterprise token is never offered to github.com.
        let tmp2 = tempfile::TempDir::new().expect("tmp2");
        make_auth_db(
            tmp2.path(),
            &[(
                "tenant.ghe.com",
                rusqlite::types::Value::Text("ghu_ghe_token".into()),
                100,
            )],
        );
        assert_eq!(
            read_copilot_auth_db_token(&[tmp2.path().to_path_buf()], "github.com"),
            None
        );
        assert_eq!(
            read_copilot_auth_db_token(&[tmp2.path().to_path_buf()], "tenant.ghe.com").as_deref(),
            Some("ghu_ghe_token")
        );
    }

    #[test]
    fn auth_db_skips_encrypted_rows_and_degrades_quietly() {
        // Binary (encrypted-schema) ciphertext is never treated as a token,
        // but a plaintext row alongside it still wins.
        let tmp = tempfile::TempDir::new().expect("tmp");
        make_auth_db(
            tmp.path(),
            &[
                (
                    "github.com",
                    rusqlite::types::Value::Blob(vec![0xFF, 0xFE, 0xFD, 0x9C]),
                    900,
                ),
                (
                    "github.com",
                    rusqlite::types::Value::Text("ghu_plain_row".into()),
                    100,
                ),
            ],
        );
        assert_eq!(
            read_copilot_auth_db_token(&[tmp.path().to_path_buf()], "github.com").as_deref(),
            Some("ghu_plain_row")
        );

        // Only-encrypted rows yield nothing.
        let tmp2 = tempfile::TempDir::new().expect("tmp2");
        make_auth_db(
            tmp2.path(),
            &[(
                "github.com",
                rusqlite::types::Value::Blob(vec![0x00, 0x01, 0x02]),
                10,
            )],
        );
        assert_eq!(
            read_copilot_auth_db_token(&[tmp2.path().to_path_buf()], "github.com"),
            None
        );

        // Schema drift (missing table) and a missing file degrade to None.
        let tmp3 = tempfile::TempDir::new().expect("tmp3");
        rusqlite::Connection::open(tmp3.path().join("auth.db"))
            .expect("create empty db")
            .execute_batch("CREATE TABLE unrelated (x INTEGER);")
            .expect("create unrelated table");
        assert_eq!(
            read_copilot_auth_db_token(&[tmp3.path().to_path_buf()], "github.com"),
            None
        );
        let tmp4 = tempfile::TempDir::new().expect("tmp4");
        assert_eq!(
            read_copilot_auth_db_token(&[tmp4.path().to_path_buf()], "github.com"),
            None
        );
    }

    #[test]
    fn looks_like_github_token_shape_guard() {
        assert!(looks_like_github_token("ghu_abc123"));
        assert!(looks_like_github_token("gho_abc123"));
        assert!(looks_like_github_token("github_pat_abc123"));
        assert!(looks_like_github_token(
            "0123456789abcdef0123456789abcdef01234567"
        ));
        assert!(!looks_like_github_token("ghu_")); // prefix without tail
        assert!(!looks_like_github_token("not-a-token"));
        assert!(!looks_like_github_token(""));
        // Lossy-decoded binary must not pass as a token.
        assert!(!looks_like_github_token("\u{FFFD}\u{FFFD}\u{FFFD}"));
    }

    /// Test-only standard-alphabet base64 encoder.
    fn base64_encode_for_test(input: &str) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let bytes = input.as_bytes();
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let mut buf = [0u8; 3];
            buf[..chunk.len()].copy_from_slice(chunk);
            let n = ((buf[0] as u32) << 16) | ((buf[1] as u32) << 8) | buf[2] as u32;
            out.push(TABLE[(n >> 18) as usize & 63] as char);
            out.push(TABLE[(n >> 12) as usize & 63] as char);
            if chunk.len() > 1 {
                out.push(TABLE[(n >> 6) as usize & 63] as char);
            } else {
                out.push('=');
            }
            if chunk.len() > 2 {
                out.push(TABLE[n as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
        out
    }
}
