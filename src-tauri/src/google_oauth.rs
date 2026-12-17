//! Shared Google OAuth 2.0 Authorization Code + PKCE helper for the
//! Antigravity and Gemini providers, plus the Cloud Code Assist quota client.
//!
//! Why loopback instead of the Device Authorization Grant: Google's device
//! endpoint (`oauth2.googleapis.com/device/code`) restricts scopes to a
//! narrow TV/limited-input allowlist and rejects
//! `https://www.googleapis.com/auth/cloud-platform` with `invalid_scope`.
//! An ephemeral `127.0.0.1:<port>` loopback listener gives the same
//! one-click browser sign-in UX as `gcloud` and Gemini CLI while allowing the
//! Cloud Code Assist scope.
//!
//! Credentials produced here are persisted **only** in the OS keychain
//! (`secrets.rs`); this module never writes tokens to SQLite, settings, or
//! logs.

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;

use crate::error::AppError;

/// The only authorization endpoint this module will open in a browser.
pub const GOOGLE_AUTH_HOST: &str = "https://accounts.google.com";
pub const GOOGLE_AUTH_PATH: &str = "/o/oauth2/v2/auth";
const GOOGLE_TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_USERINFO_ENDPOINT: &str = "https://www.googleapis.com/oauth2/v2/userinfo";

/// Cloud Code Assist scopes: `cloud-platform` for the quota API plus
/// `userinfo.email` so the signed-in account can be displayed.
pub const CLOUD_PLATFORM_SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
pub const USERINFO_EMAIL_SCOPE: &str = "https://www.googleapis.com/auth/userinfo.email";

/// Cloud Code Assist hosts, tried in order.
pub const CLOUDCODE_HOSTS: [&str; 2] = [
    "daily-cloudcode-pa.googleapis.com",
    "cloudcode-pa.googleapis.com",
];

/// The login flow gives the browser at most this long to complete.
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
/// Refresh tokens are proactively renewed this far before expiry.
pub const REFRESH_MARGIN_MS: i64 = 60_000;

/// The serialized credential stored exclusively in the OS keychain. Never
/// written to SQLite, JSON files, or logs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoogleOAuthCredential {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// Unix epoch milliseconds; `None` when the token response omitted it.
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    #[serde(default)]
    pub email: Option<String>,
    /// Cloud Code Assist project resolved via `loadCodeAssist`/`onboardUser`.
    #[serde(default)]
    pub project_id: Option<String>,
    pub client_id: String,
    #[serde(default)]
    pub client_secret: Option<String>,
}

impl GoogleOAuthCredential {
    pub fn to_json(&self) -> Result<String, AppError> {
        serde_json::to_string(self)
            .map_err(|err| AppError::Config(format!("credential serialization failed: {err}")))
    }

    pub fn from_json(raw: &str) -> Result<Self, AppError> {
        serde_json::from_str(raw).map_err(|err| {
            AppError::Config(format!("stored Google credential is unreadable: {err}"))
        })
    }

    /// True when the access token is expired or expires within the 60 s
    /// safety margin.
    pub fn needs_refresh(&self, now_ms: i64) -> bool {
        match self.expires_at_ms {
            Some(at) => now_ms + REFRESH_MARGIN_MS >= at,
            None => false,
        }
    }
}

/// A PKCE pair plus the anti-CSRF `state` value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

/// Generates a cryptographic `code_verifier` (32 random bytes, URL-safe base64
/// without padding), its S256 `code_challenge`, and a random `state`.
pub fn generate_pkce() -> Result<PkcePair, AppError> {
    let mut verifier_bytes = [0u8; 32];
    OsRng.fill_bytes(&mut verifier_bytes);
    let verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);

    let mut digest = Sha256::new();
    digest.update(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest.finalize());

    let mut state_bytes = [0u8; 16];
    OsRng.fill_bytes(&mut state_bytes);
    let state = URL_SAFE_NO_PAD.encode(state_bytes);

    Ok(PkcePair {
        verifier,
        challenge,
        state,
    })
}

/// The OAuth client (desktop app registration) used for the flow.
#[derive(Debug, Clone)]
pub struct OAuthClientConfig {
    pub client_id: String,
    /// `None` for public desktop clients (PKCE carries the proof).
    pub client_secret: Option<String>,
}

/// Resolves the OAuth client for a provider: an explicit environment override
/// wins, then the caller-supplied discovery result (local Antigravity binary /
/// JS bundle or an existing local credential file), then a hard error. No
/// client id is ever fabricated.
pub fn resolve_client_config(
    provider_label: &str,
    env_client_id: &str,
    env_client_secret: &str,
    discovered: Option<(String, Option<String>)>,
) -> Result<OAuthClientConfig, AppError> {
    let env_id = env_client_id.trim();
    if !env_id.is_empty() {
        let secret = env_client_secret.trim();
        return Ok(OAuthClientConfig {
            client_id: env_id.to_string(),
            client_secret: (!secret.is_empty()).then(|| secret.to_string()),
        });
    }

    if let Some((client_id, client_secret)) = discovered {
        let client_id = client_id.trim();
        if !client_id.is_empty() {
            return Ok(OAuthClientConfig {
                client_id: client_id.to_string(),
                client_secret: client_secret
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
            });
        }
    }

    Err(AppError::Config(format!(
        "No OAuth client id found for {provider_label} sign-in. Set the OAuth client environment variables, or sign in through the provider's own tooling first so TokenFlow can discover its client locally."
    )))
}

/// The official Antigravity Hub desktop OAuth client. Google bundles this
/// client inside the Antigravity app; desktop clients cannot keep their secret
/// confidential (PKCE carries the proof), so embedding the pair is safe and
/// matches what token-monitor publishes. Installed-app discovery runs first so
/// a newer bundled client wins, and the env override wins over everything
/// (see `resolve_client_config`).
pub const OFFICIAL_ANTIGRAVITY_CLIENT_ID: &str =
    "1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com";
pub const OFFICIAL_ANTIGRAVITY_CLIENT_SECRET: &str = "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";

/// Marker token-monitor focuses on when scanning Antigravity artifacts for a
/// newer bundled client (the VS Code cloudCode oauthClient module).
const OAUTH_CLIENT_MARKER: &[u8] = b"vs/platform/cloudCode/common/oauthClient.js";
const MARKER_FOCUS_LEN: usize = 4000;
const MAX_ARTIFACT_BYTES: u64 = 256 * 1024 * 1024;
const CLIENT_ID_SUFFIX: &[u8] = b".apps.googleusercontent.com";
const CLIENT_SECRET_PREFIX: &[u8] = b"GOCSPX-";
const CLIENT_SECRET_LEN: usize = 28;

/// Character class of token-monitor's `OAUTH_CLIENT_ID_PATTERN` lookarounds.
fn is_oauth_id_class(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

fn find_needle(buf: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    if needle.len() > buf.len().saturating_sub(start) {
        return None;
    }
    (start..=buf.len() - needle.len()).find(|&i| buf[i..i + needle.len()] == *needle)
}

/// Collects embedded Google desktop OAuth client ids in order, honoring the
/// boundary rules of token-monitor's `OAUTH_CLIENT_ID_PATTERN`: no id-class
/// byte before the digits, and no id-class or `.` byte after `.com`.
fn scan_client_ids(buf: &[u8]) -> Vec<String> {
    let mut found = Vec::new();
    let mut start = 0usize;
    while let Some(suffix_at) = find_needle(buf, CLIENT_ID_SUFFIX, start) {
        start = suffix_at + 1;
        let end = suffix_at + CLIENT_ID_SUFFIX.len();
        if end < buf.len() && (is_oauth_id_class(buf[end]) || buf[end] == b'.') {
            continue;
        }
        // Walk back over the id class to the start of the maximal run, then
        // require the `<digits>-<token>` shape.
        let mut run_start = suffix_at;
        while run_start > 0 && is_oauth_id_class(buf[run_start - 1]) {
            run_start -= 1;
        }
        let mut digits = run_start;
        while digits < suffix_at && buf[digits].is_ascii_digit() {
            digits += 1;
        }
        if digits == run_start
            || digits >= suffix_at
            || buf[digits] != b'-'
            || digits + 1 >= suffix_at
        {
            continue;
        }
        found.push(String::from_utf8_lossy(&buf[run_start..end]).into_owned());
    }
    found
}

/// Collects embedded client secrets (`GOCSPX-` + 28 id-class bytes) in order,
/// honoring the boundary rules of `OAUTH_CLIENT_SECRET_PATTERN`.
fn scan_client_secrets(buf: &[u8]) -> Vec<String> {
    let mut found = Vec::new();
    let mut start = 0usize;
    while let Some(prefix_at) = find_needle(buf, CLIENT_SECRET_PREFIX, start) {
        start = prefix_at + 1;
        if prefix_at > 0 && is_oauth_id_class(buf[prefix_at - 1]) {
            continue;
        }
        let body_start = prefix_at + CLIENT_SECRET_PREFIX.len();
        let body_end = body_start + CLIENT_SECRET_LEN;
        if body_end > buf.len()
            || !buf[body_start..body_end]
                .iter()
                .all(|b| is_oauth_id_class(*b))
            || (body_end < buf.len() && is_oauth_id_class(buf[body_end]))
        {
            continue;
        }
        // The match includes the `GOCSPX-` prefix, as in token-monitor's pattern.
        found.push(String::from_utf8_lossy(&buf[prefix_at..body_end]).into_owned());
    }
    found
}

fn unique_in_order(values: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for value in values {
        if !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

/// Port of token-monitor's `parseClientFromText`: the official pair when it is
/// fully embedded in the artifact, otherwise the pair found in the cloudCode
/// `oauthClient.js` marker window (whole buffer when the marker is absent),
/// otherwise `None`.
fn parse_client_from_bytes(buf: &[u8]) -> Option<(String, Option<String>)> {
    let ids = unique_in_order(scan_client_ids(buf));
    let secrets = unique_in_order(scan_client_secrets(buf));
    if ids.iter().any(|id| id == OFFICIAL_ANTIGRAVITY_CLIENT_ID)
        && secrets
            .iter()
            .any(|secret| secret == OFFICIAL_ANTIGRAVITY_CLIENT_SECRET)
    {
        return Some(official_antigravity_client());
    }

    let focus: &[u8] = match find_needle(buf, OAUTH_CLIENT_MARKER, 0) {
        Some(at) => &buf[at..(at + MARKER_FOCUS_LEN).min(buf.len())],
        None => buf,
    };
    let ids = unique_in_order(scan_client_ids(focus));
    let secrets = unique_in_order(scan_client_secrets(focus));
    if ids.is_empty() || secrets.is_empty() {
        return None;
    }

    let (client_id, client_secret) = if secrets.len() == 1 && ids.len() > 1 {
        (ids[ids.len() - 1].clone(), secrets[0].clone())
    } else {
        let secret = if secrets.len() == ids.len() && secrets.len() > 1 {
            secrets[secrets.len() - 1].clone()
        } else {
            secrets[0].clone()
        };
        (ids[0].clone(), secret)
    };
    Some((client_id, Some(client_secret)))
}

pub fn official_antigravity_client() -> (String, Option<String>) {
    (
        OFFICIAL_ANTIGRAVITY_CLIENT_ID.to_string(),
        Some(OFFICIAL_ANTIGRAVITY_CLIENT_SECRET.to_string()),
    )
}

/// token-monitor's candidate OAuth artifacts: the macOS app bundles that ship
/// the Antigravity/Gemini desktop clients. On other platforms the paths simply
/// do not exist and discovery falls through to the official client.
fn candidate_oauth_artifacts() -> Vec<PathBuf> {
    let home_apps = crate::claude::parser::home_dir().map(|home| home.join("Applications"));
    let mut roots: Vec<PathBuf> = Vec::new();
    for name in ["Antigravity.app", "Antigravity IDE.app", "Gemini.app"] {
        roots.push(PathBuf::from("/Applications").join(name));
        if let Some(apps) = &home_apps {
            roots.push(apps.join(name));
        }
    }
    let relative = [
        // Prefer the small JavaScript artifact so sign-in never decodes a
        // large language-server binary.
        "Contents/Resources/app/out/main.js",
        "Contents/Resources/app/extensions/antigravity/bin/language_server_macos_arm",
        "Contents/Resources/app/extensions/antigravity/bin/language_server_macos_x64",
        "Contents/Resources/app/extensions/antigravity/bin/language_server_macos",
        "Contents/Resources/bin/language_server",
        "Contents/Resources/bin/language_server_macos",
        "Contents/MacOS/Gemini",
    ];
    roots
        .iter()
        .flat_map(|root| relative.iter().map(move |entry| root.join(entry)))
        .collect()
}

/// Discovers an embedded Antigravity OAuth client from installed app
/// artifacts, falling back to the official Antigravity Hub desktop client.
/// Env overrides win before this result is consulted (`resolve_client_config`).
pub fn discover_antigravity_client() -> (String, Option<String>) {
    discover_antigravity_client_with(&candidate_oauth_artifacts())
}

pub fn discover_antigravity_client_with(artifacts: &[PathBuf]) -> (String, Option<String>) {
    for path in artifacts {
        let Ok(meta) = std::fs::metadata(path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_ARTIFACT_BYTES {
            continue;
        }
        let Ok(buf) = std::fs::read(path) else {
            continue;
        };
        if let Some(client) = parse_client_from_bytes(&buf) {
            return client;
        }
    }
    official_antigravity_client()
}

/// The official Gemini CLI desktop OAuth client, embedded in the open-source
/// `google-gemini/gemini-cli` repo (`packages/core/src/code_assist/oauth2.ts`).
/// Public desktop client: PKCE carries the proof; the secret is shipped in the
/// bundle anyway, so refreshing works without a local artifact.
pub const OFFICIAL_GEMINI_CLIENT_ID: &str =
    "681255809395-oo8ft2oprdrnp9e3aqf6av3hmdib135j.apps.googleusercontent.com";
pub const OFFICIAL_GEMINI_CLIENT_SECRET: &str = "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";

pub fn official_gemini_client() -> (String, Option<String>) {
    (
        OFFICIAL_GEMINI_CLIENT_ID.to_string(),
        Some(OFFICIAL_GEMINI_CLIENT_SECRET.to_string()),
    )
}

/// Discovers the Gemini CLI's own OAuth client from its local credential file
/// (read-only, never copied), falling back to the official Gemini CLI desktop
/// client so the PKCE loopback sign-in works even on machines without the CLI.
pub fn discover_gemini_client(gemini_root: &Path) -> (String, Option<String>) {
    discover_gemini_local_client(gemini_root).unwrap_or_else(official_gemini_client)
}

fn discover_gemini_local_client(gemini_root: &Path) -> Option<(String, Option<String>)> {
    let raw = std::fs::read_to_string(gemini_root.join("oauth_creds.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let client_id = value.get("client_id")?.as_str()?.trim();
    if client_id.is_empty() {
        return None;
    }
    let client_secret = value
        .get("client_secret")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|secret| !secret.is_empty())
        .map(str::to_string);
    Some((client_id.to_string(), client_secret))
}

/// Binds an ephemeral loopback listener and returns it with the exact
/// `http://127.0.0.1:<port>` redirect URI to register in the auth URL.
pub async fn spawn_loopback_listener() -> Result<(TcpListener, String), AppError> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|err| AppError::Config(format!("could not bind the loopback listener: {err}")))?;
    let port = listener
        .local_addr()
        .map_err(|err| AppError::Config(format!("loopback listener has no local address: {err}")))?
        .port();
    Ok((listener, format!("http://127.0.0.1:{port}")))
}

/// Builds the `https://accounts.google.com/o/oauth2/v2/auth` URL. The URL is
/// always constructed from the constants above, so the browser-open step can
/// validate it without parsing user input.
pub fn build_auth_url(
    client: &OAuthClientConfig,
    pkce: &PkcePair,
    redirect_uri: &str,
    scopes: &[String],
) -> String {
    let scope = scopes.join(" ");
    let params = vec![
        ("client_id", client.client_id.as_str()),
        ("response_type", "code"),
        ("redirect_uri", redirect_uri),
        ("scope", scope.as_str()),
        ("state", &pkce.state),
        ("code_challenge", &pkce.challenge),
        ("code_challenge_method", "S256"),
        ("access_type", "offline"),
        ("prompt", "consent"),
    ];

    let query = params
        .into_iter()
        .map(|(key, value)| format!("{}={}", urlencoding_encode(key), urlencoding_encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{GOOGLE_AUTH_HOST}{GOOGLE_AUTH_PATH}?{query}")
}

/// Strict browser-open validation: only the exact Google authorization URL is
/// accepted. Returns the URL when valid.
pub fn validate_auth_url(url: &str) -> Result<&str, AppError> {
    let expected_prefix = format!("{GOOGLE_AUTH_HOST}{GOOGLE_AUTH_PATH}?");
    if url.starts_with(&expected_prefix) {
        Ok(url)
    } else {
        Err(AppError::Config(
            "refusing to open a URL that is not the Google authorization endpoint".to_string(),
        ))
    }
}

fn urlencoding_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Waits for the browser to deliver the authorization code on the loopback
/// listener. Validates `state`, answers the browser with a small HTML page,
/// and honours the cancellation flag and [`LOGIN_TIMEOUT`].
pub async fn wait_for_auth_code(
    listener: &TcpListener,
    expected_state: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<String, AppError> {
    let deadline = tokio::time::Instant::now() + LOGIN_TIMEOUT;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(AppError::Config("sign-in cancelled".to_string()));
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(AppError::Config(
                "the browser sign-in timed out; no authorization code was received".to_string(),
            ));
        }

        let accept =
            tokio::time::timeout(remaining.min(Duration::from_millis(500)), listener.accept())
                .await;
        let (mut stream, _) = match accept {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => return Err(AppError::Config(format!("loopback accept failed: {err}"))),
            Err(_) => continue,
        };

        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut request = vec![0u8; 8192];
        let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut request))
            .await
            .map_err(|_| AppError::Config("the browser sign-in request timed out".to_string()))?
            .map_err(|err| AppError::Config(format!("loopback read failed: {err}")))?;
        let request = String::from_utf8_lossy(&request[..read]).to_string();

        let Some(query) = request
            .split_whitespace()
            .nth(1)
            .and_then(|line| line.split_once('?').map(|(_, q)| q))
        else {
            let _ = stream
                .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                .await;
            continue;
        };

        let mut code = None;
        let mut state = None;
        for pair in query.split('&') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            match urlencoding_decode(value) {
                Some(decoded) => match key {
                    "code" => code = Some(decoded),
                    "state" => state = Some(decoded),
                    _ => {}
                },
                None => {}
            }
        }

        let body = match (&code, &state) {
            (Some(code), Some(state)) if state == expected_state => {
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n\
                          <html><body><p>TokenFlow: sign-in complete. You can close this tab.</p></body></html>",
                    )
                    .await;
                Ok(code.clone())
            }
            _ => {
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 400 Bad Request\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n\
                          <html><body><p>TokenFlow: sign-in failed (state mismatch or missing code).</p></body></html>",
                    )
                    .await;
                continue;
            }
        };
        return body;
    }
}

fn urlencoding_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let high = (bytes[index + 1] as char).to_digit(16)?;
                let low = (bytes[index + 2] as char).to_digit(16)?;
                out.push((high * 16 + low) as u8);
                index += 3;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
}

/// Exchanges the authorization code for tokens.
pub async fn exchange_code(
    http: &reqwest::Client,
    client: &OAuthClientConfig,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> Result<GoogleOAuthCredential, AppError> {
    let mut form = vec![
        ("client_id", client.client_id.as_str()),
        ("code", code),
        ("grant_type", "authorization_code"),
        ("redirect_uri", redirect_uri),
        ("code_verifier", verifier),
    ];
    if let Some(secret) = &client.client_secret {
        form.push(("client_secret", secret.as_str()));
    }

    let response = http
        .post(GOOGLE_TOKEN_ENDPOINT)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .form(&form)
        .send()
        .await
        .map_err(|err| AppError::Config(format!("token exchange request failed: {err}")))?;

    let status = response.status();
    let body: TokenResponse = response.json().await.map_err(|err| {
        AppError::Config(format!(
            "token exchange returned an unreadable response: {err}"
        ))
    })?;

    if !status.is_success() || body.error.is_some() {
        return Err(AppError::Config(format!(
            "Google sign-in failed: {}",
            body.error_description
                .or(body.error)
                .unwrap_or_else(|| format!("HTTP {status}"))
        )));
    }

    Ok(GoogleOAuthCredential {
        access_token: body.access_token,
        refresh_token: body.refresh_token,
        expires_at_ms: body
            .expires_in
            .map(|secs| chrono::Utc::now().timestamp_millis() + secs * 1000),
        email: None,
        project_id: None,
        client_id: client.client_id.clone(),
        client_secret: client.client_secret.clone(),
    })
}

/// Refreshes an access token with 60 s safety margin handling. Google accepts
/// the refresh without a client secret for public PKCE clients.
pub async fn refresh_credential(
    http: &reqwest::Client,
    cred: &GoogleOAuthCredential,
) -> Result<GoogleOAuthCredential, AppError> {
    let refresh_token = cred
        .refresh_token
        .as_deref()
        .filter(|token| !token.trim().is_empty())
        .ok_or_else(|| {
            AppError::Config("the stored Google credential has no refresh token".to_string())
        })?;

    let mut form = vec![
        ("client_id", cred.client_id.as_str()),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
    ];
    if let Some(secret) = &cred.client_secret {
        form.push(("client_secret", secret.as_str()));
    }

    let response = http
        .post(GOOGLE_TOKEN_ENDPOINT)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .form(&form)
        .send()
        .await
        .map_err(|err| AppError::Config(format!("token refresh request failed: {err}")))?;

    let status = response.status();
    let body: TokenResponse = response.json().await.map_err(|err| {
        AppError::Config(format!(
            "token refresh returned an unreadable response: {err}"
        ))
    })?;

    if !status.is_success() || body.error.is_some() {
        return Err(AppError::Config(format!(
            "Google sign-in expired: {}",
            body.error_description
                .or(body.error)
                .unwrap_or_else(|| format!("HTTP {status}"))
        )));
    }

    Ok(GoogleOAuthCredential {
        access_token: body.access_token,
        // Google may omit the refresh token on refresh; keep the old one.
        refresh_token: body.refresh_token.or_else(|| cred.refresh_token.clone()),
        expires_at_ms: body
            .expires_in
            .map(|secs| chrono::Utc::now().timestamp_millis() + secs * 1000),
        email: cred.email.clone(),
        project_id: cred.project_id.clone(),
        client_id: cred.client_id.clone(),
        client_secret: cred.client_secret.clone(),
    })
}

/// Returns the credential with a fresh access token, refreshing when needed.
pub async fn ensure_fresh(
    http: &reqwest::Client,
    cred: &GoogleOAuthCredential,
) -> Result<GoogleOAuthCredential, AppError> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    if cred.needs_refresh(now_ms) {
        refresh_credential(http, cred).await
    } else {
        Ok(cred.clone())
    }
}

#[derive(Deserialize)]
struct UserInfoResponse {
    #[serde(default)]
    email: Option<String>,
}

/// Best-effort identity lookup for the signed-in account.
pub async fn fetch_email(http: &reqwest::Client, access_token: &str) -> Option<String> {
    let response = http
        .get(GOOGLE_USERINFO_ENDPOINT)
        .bearer_auth(access_token)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json::<UserInfoResponse>().await.ok()?.email
}

/// POSTs a Cloud Code Assist `v1internal` method and returns the raw JSON.
/// `method` is one of `loadCodeAssist`, `onboardUser`,
/// `retrieveUserQuotaSummary`, `retrieveUserQuota`, `fetchAvailableModels`.
/// The caller parses the response; this layer only handles auth, host
/// fallback, and error surfaces.
pub async fn cloudcode_request(
    http: &reqwest::Client,
    cred: &GoogleOAuthCredential,
    host: &str,
    method: &str,
    body: serde_json::Value,
) -> Result<serde_json::Value, AppError> {
    let url = format!("https://{host}/v1internal:{method}");
    let response = http
        .post(&url)
        .bearer_auth(&cred.access_token)
        .header("User-Agent", "TokenFlow/1.0")
        .json(&body)
        .send()
        .await
        .map_err(|err| AppError::Config(format!("Cloud Code Assist request failed: {err}")))?;

    let status = response.status();
    let value: serde_json::Value = response.json().await.map_err(|err| {
        AppError::Config(format!(
            "Cloud Code Assist returned an unreadable response: {err}"
        ))
    })?;

    if !status.is_success() {
        let message = value
            .get("error")
            .map(|error| {
                error
                    .get("message")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown error")
                    .to_string()
            })
            .unwrap_or_else(|| format!("HTTP {status}"));
        return Err(AppError::Config(format!(
            "Cloud Code Assist {method} failed: {message}"
        )));
    }

    Ok(value)
}

/// Runs `cloudcode_request` against each Cloud Code Assist host in order,
/// returning the first success. Host fallback mirrors the plan's
/// `daily-cloudcode-pa` → `cloudcode-pa` precedence.
pub async fn cloudcode_request_with_fallback(
    http: &reqwest::Client,
    cred: &GoogleOAuthCredential,
    method: &str,
    body: serde_json::Value,
) -> Result<serde_json::Value, AppError> {
    let mut last_error = None;
    for host in CLOUDCODE_HOSTS {
        match cloudcode_request(http, cred, host, method, body.clone()).await {
            Ok(value) => return Ok(value),
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error
        .unwrap_or_else(|| AppError::Config("no Cloud Code Assist host was tried".to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_generation_matches_rfc7636_appendix_b_vector() {
        // RFC 7636 Appendix B uses this exact verifier/challenge pair. Verify
        // the S256 transform independently of the random generation.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let mut digest = Sha256::new();
        digest.update(verifier.as_bytes());
        let challenge = URL_SAFE_NO_PAD.encode(digest.finalize());
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn generated_pkce_is_url_safe_and_random() {
        let first = generate_pkce().expect("pkce");
        let second = generate_pkce().expect("pkce");
        assert_ne!(first.verifier, second.verifier);
        assert_ne!(first.state, second.state);
        assert!(first.verifier.len() >= 43);
        for pair in [&first, &second] {
            assert!(!pair.verifier.contains('+') && !pair.verifier.contains('/'));
            assert!(!pair.challenge.contains('+') && !pair.challenge.contains('/'));
        }
        // The challenge must be the S256 of the verifier.
        let mut digest = Sha256::new();
        digest.update(first.verifier.as_bytes());
        assert_eq!(first.challenge, URL_SAFE_NO_PAD.encode(digest.finalize()));
    }

    #[test]
    fn auth_url_targets_the_google_endpoint_and_encodes_params() {
        let client = OAuthClientConfig {
            client_id: "client 1".to_string(),
            client_secret: None,
        };
        let pkce = PkcePair {
            verifier: "v".to_string(),
            challenge: "c".to_string(),
            state: "s t".to_string(),
        };
        let url = build_auth_url(
            &client,
            &pkce,
            "http://127.0.0.1:1234",
            &[
                CLOUD_PLATFORM_SCOPE.to_string(),
                USERINFO_EMAIL_SCOPE.to_string(),
            ],
        );
        assert!(validate_auth_url(&url).is_ok());
        assert!(url.contains("client_id=client%201"));
        assert!(url.contains("state=s%20t"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("access_type=offline"));
        // The scope space must be encoded as %20, not a literal space.
        assert!(url.contains("cloud-platform%20https"));
        assert!(validate_auth_url("https://evil.example/o/oauth2/v2/auth?x=1").is_err());
        assert!(validate_auth_url("http://accounts.google.com/o/oauth2/v2/auth?x=1").is_err());
    }

    #[test]
    fn credential_json_round_trips_and_flags_refresh() {
        let cred = GoogleOAuthCredential {
            access_token: "at".to_string(),
            refresh_token: Some("rt".to_string()),
            expires_at_ms: Some(1_000_000),
            email: Some("a@b.c".to_string()),
            project_id: None,
            client_id: "cid".to_string(),
            client_secret: None,
        };
        let json = cred.to_json().expect("serialize");
        let back = GoogleOAuthCredential::from_json(&json).expect("deserialize");
        assert_eq!(back.access_token, "at");
        assert_eq!(back.refresh_token.as_deref(), Some("rt"));
        assert!(back.needs_refresh(1_000_000 - 59_000), "within margin");
        assert!(!back.needs_refresh(1_000_000 - 61_000), "outside margin");
        assert!(!back.needs_refresh(0));
    }

    #[test]
    fn urlencoding_round_trips() {
        let original = "a+b&c=d/e f%";
        let encoded = urlencoding_encode(original);
        assert_eq!(urlencoding_decode(&encoded).as_deref(), Some(original));
    }

    #[test]
    fn client_resolution_prefers_env_then_discovery_then_error() {
        let from_env =
            resolve_client_config("Antigravity", "env-id", "env-secret", None).expect("env client");
        assert_eq!(from_env.client_id, "env-id");
        assert_eq!(from_env.client_secret.as_deref(), Some("env-secret"));

        let from_discovery = resolve_client_config(
            "Gemini",
            "",
            "",
            Some(("disc-id".to_string(), Some("  ".to_string()))),
        )
        .expect("discovery client");
        assert_eq!(from_discovery.client_id, "disc-id");
        assert_eq!(
            from_discovery.client_secret, None,
            "blank secret is dropped"
        );

        assert!(resolve_client_config("Antigravity", "", "", None).is_err());
    }

    #[test]
    fn client_id_scanner_honors_boundary_rules() {
        // A non-id-class byte before the digits and after `.com` is required
        // (the lookbehind/lookahead classes include letters, so `x<ID>!` is
        // correctly rejected, exactly as token-monitor's regex does).
        let clean = format!("\"{OFFICIAL_ANTIGRAVITY_CLIENT_ID}\"");
        assert_eq!(
            scan_client_ids(clean.as_bytes()),
            vec![OFFICIAL_ANTIGRAVITY_CLIENT_ID.to_string()]
        );

        // Preceded by an id-class byte: the lookbehind rejects it.
        let prefixed = format!("a{OFFICIAL_ANTIGRAVITY_CLIENT_ID}!");
        assert!(scan_client_ids(prefixed.as_bytes()).is_empty());

        // Followed by `.` (the lookahead excludes it).
        let dotted = format!("{OFFICIAL_ANTIGRAVITY_CLIENT_ID}.");
        assert!(scan_client_ids(dotted.as_bytes()).is_empty());
    }

    #[test]
    fn secret_scanner_honors_boundary_rules() {
        let clean = format!("pre {} post", OFFICIAL_ANTIGRAVITY_CLIENT_SECRET);
        assert_eq!(
            scan_client_secrets(clean.as_bytes()),
            vec![OFFICIAL_ANTIGRAVITY_CLIENT_SECRET.to_string()]
        );

        let prefixed = format!("z{OFFICIAL_ANTIGRAVITY_CLIENT_SECRET}");
        assert!(scan_client_secrets(prefixed.as_bytes()).is_empty());

        // 29 id-class chars: the exact {28} plus lookahead rejects it.
        let long = format!("{}x", OFFICIAL_ANTIGRAVITY_CLIENT_SECRET);
        assert!(scan_client_secrets(long.as_bytes()).is_empty());
    }

    #[test]
    fn parse_prefers_official_pair_and_marker_window() {
        // Official pair embedded anywhere -> official client.
        let buf = format!(
            "junk {} junk {} end",
            OFFICIAL_ANTIGRAVITY_CLIENT_ID, OFFICIAL_ANTIGRAVITY_CLIENT_SECRET
        );
        assert_eq!(
            parse_client_from_bytes(buf.as_bytes()),
            Some(official_antigravity_client())
        );

        // No official pair: the marker window decides.
        let custom_id = "1234567890-customclient.apps.googleusercontent.com";
        let custom_secret = "GOCSPX-abcdefghijabcdefghijabcdefgh";
        let mut with_marker = Vec::new();
        with_marker.extend_from_slice(b"prefix bytes ");
        with_marker.extend_from_slice(OAUTH_CLIENT_MARKER);
        with_marker.extend_from_slice(format!(" {custom_id} {custom_secret} tail").as_bytes());
        let parsed = parse_client_from_bytes(&with_marker).expect("marker window pair");
        assert_eq!(parsed.0, custom_id);
        assert_eq!(parsed.1.as_deref(), Some(custom_secret));

        // A pair beyond the marker window is invisible.
        let mut far = Vec::new();
        far.extend_from_slice(OAUTH_CLIENT_MARKER);
        far.extend_from_slice(&vec![b'x'; MARKER_FOCUS_LEN + 10]);
        far.extend_from_slice(format!(" {custom_id} {custom_secret}").as_bytes());
        assert_eq!(parse_client_from_bytes(&far), None);

        // No marker at all: the whole buffer is the focus.
        let no_marker = format!(" {custom_id} {custom_secret}").into_bytes();
        let parsed = parse_client_from_bytes(&no_marker).expect("whole-buffer pair");
        assert_eq!(parsed.0, custom_id);
    }

    #[test]
    fn artifact_discovery_scans_then_falls_official() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let missing = tmp.path().join("nope.js");
        // Missing artifacts fall through to the official client.
        assert_eq!(
            discover_antigravity_client_with(&[missing]),
            official_antigravity_client()
        );

        // An artifact embedding the official pair wins.
        let main_js = tmp.path().join("main.js");
        std::fs::write(
            &main_js,
            format!(
                "bundle {} secret {}",
                OFFICIAL_ANTIGRAVITY_CLIENT_ID, OFFICIAL_ANTIGRAVITY_CLIENT_SECRET
            ),
        )
        .expect("write");
        assert_eq!(
            discover_antigravity_client_with(&[main_js]),
            official_antigravity_client()
        );

        // A newer bundled pair is picked up instead.
        let newer = tmp.path().join("newer.js");
        let newer_id = "9876543210-newer.apps.googleusercontent.com";
        std::fs::write(
            &newer,
            format!("{} {}", newer_id, OFFICIAL_ANTIGRAVITY_CLIENT_SECRET),
        )
        .expect("write");
        let parsed = discover_antigravity_client_with(&[newer]);
        assert_eq!(parsed.0, newer_id);
    }

    #[test]
    fn gemini_discovery_prefers_local_creds_then_official() {
        let tmp = tempfile::tempdir().expect("tempdir");
        // No local file -> official Gemini CLI client (sign-in still works).
        assert_eq!(discover_gemini_client(tmp.path()), official_gemini_client());

        let creds = tmp.path().join("oauth_creds.json");
        std::fs::write(
            &creds,
            r#"{"client_id":"cli-id.apps.googleusercontent.com","client_secret":"GOCSPX-aaaaaaaaaaaaaaaaaaaaaaaaaaaa","access_token":"t"}"#,
        )
        .expect("write");
        let pair = discover_gemini_client(tmp.path());
        assert_eq!(pair.0, "cli-id.apps.googleusercontent.com");
        assert_eq!(
            pair.1.as_deref(),
            Some("GOCSPX-aaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );

        // No usable client_id -> official fallback.
        let empty = tmp.path().join("empty");
        std::fs::create_dir(&empty).expect("mkdir");
        std::fs::write(
            empty.join("oauth_creds.json"),
            r#"{"client_id":"  ","access_token":"t"}"#,
        )
        .expect("write");
        assert_eq!(discover_gemini_client(&empty), official_gemini_client());
    }
}
