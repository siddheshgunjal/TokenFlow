//! Shared Google PKCE loopback sign-in for the Antigravity and Gemini
//! providers.
//!
//! Mirrors the Copilot Device Flow lifecycle: an in-memory session slot on
//! [`AppState`], a cancellation flag honoured by the loopback listener, and a
//! background task that exchanges the authorization code and stores the
//! credential exclusively in the OS keychain. Nothing here is ever persisted
//! outside the keychain slot.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};

use tauri::AppHandle;
use tauri_plugin_shell::ShellExt;

use crate::{
    google_oauth,
    models::GoogleLoginState,
    secrets::{self, KeyringStore},
    state::AppState,
};

/// Where a shared Google sign-in currently is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoogleLoginStatus {
    WaitingForBrowser,
    Exchanging,
    Succeeded,
    Cancelled,
    Failed(String),
}

impl GoogleLoginStatus {
    fn is_active(&self) -> bool {
        matches!(self, Self::WaitingForBrowser | Self::Exchanging)
    }

    fn as_state_str(&self) -> &'static str {
        match self {
            Self::WaitingForBrowser => "waiting_for_browser",
            Self::Exchanging => "exchanging",
            Self::Succeeded => "succeeded",
            Self::Cancelled => "cancelled",
            Self::Failed(_) => "failed",
        }
    }
}

/// In-memory state of one provider's Google sign-in. Never serialized; the
/// PKCE verifier and tokens only live here and in the keychain slot.
pub struct GoogleLoginSession {
    pub cancel: Arc<AtomicBool>,
    pub status: GoogleLoginStatus,
    pub account_email: Option<String>,
}

impl GoogleLoginSession {
    fn to_state(&self) -> GoogleLoginState {
        GoogleLoginState {
            status: self.status.as_state_str().to_string(),
            error: match &self.status {
                GoogleLoginStatus::Failed(message) => Some(message.clone()),
                _ => None,
            },
            account_email: self.account_email.clone(),
        }
    }
}

pub type GoogleLoginSlot = Arc<StdMutex<Option<GoogleLoginSession>>>;

fn session_guard(slot: &GoogleLoginSlot) -> MutexGuard<'_, Option<GoogleLoginSession>> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn get_login_state(slot: &GoogleLoginSlot) -> GoogleLoginState {
    session_guard(slot)
        .as_ref()
        .map(GoogleLoginSession::to_state)
        .unwrap_or(GoogleLoginState {
            status: "idle".to_string(),
            error: None,
            account_email: None,
        })
}

pub fn cancel_login(slot: &GoogleLoginSlot) {
    let mut guard = session_guard(slot);
    if let Some(session) = guard.as_mut() {
        session.cancel.store(true, Ordering::SeqCst);
        if session.status.is_active() {
            session.status = GoogleLoginStatus::Cancelled;
        }
    }
}

fn set_status(slot: &GoogleLoginSlot, status: GoogleLoginStatus, email: Option<String>) {
    let mut guard = session_guard(slot);
    if let Some(session) = guard.as_mut() {
        session.status = status;
        if email.is_some() {
            session.account_email = email;
        }
    }
}

/// Starts a Google PKCE loopback sign-in for one provider. Opens the validated
/// Google authorization URL in the default browser and spawns the background
/// code-wait/exchange task. Idempotent: an in-flight session returns its
/// current state instead of minting a second PKCE pair.
#[allow(clippy::too_many_arguments)]
pub async fn start_login(
    state: &AppState,
    app: &AppHandle,
    slot: &GoogleLoginSlot,
    provider_label: &'static str,
    account: &'static str,
    env_client_id: &str,
    env_client_secret: &str,
    discovered: Option<(String, Option<String>)>,
) -> Result<GoogleLoginState, String> {
    {
        let guard = session_guard(slot);
        if let Some(session) = guard.as_ref().filter(|session| session.status.is_active()) {
            return Ok(session.to_state());
        }
    }

    let client = google_oauth::resolve_client_config(
        provider_label,
        &std::env::var(env_client_id).unwrap_or_default(),
        &std::env::var(env_client_secret).unwrap_or_default(),
        discovered,
    )
    .map_err(|err| err.to_string())?;

    let (listener, redirect_uri) = google_oauth::spawn_loopback_listener()
        .await
        .map_err(|err| err.to_string())?;
    let pkce = google_oauth::generate_pkce().map_err(|err| err.to_string())?;
    let scopes = vec![
        google_oauth::CLOUD_PLATFORM_SCOPE.to_string(),
        google_oauth::USERINFO_EMAIL_SCOPE.to_string(),
    ];
    let auth_url = google_oauth::build_auth_url(&client, &pkce, &redirect_uri, &scopes);
    google_oauth::validate_auth_url(&auth_url).map_err(|err| err.to_string())?;

    let cancel = Arc::new(AtomicBool::new(false));
    let session = GoogleLoginSession {
        cancel: cancel.clone(),
        status: GoogleLoginStatus::WaitingForBrowser,
        account_email: None,
    };
    *session_guard(slot) = Some(session);

    // Opening the browser is best-effort: the URL is deterministic and the
    // session keeps waiting on the loopback listener either way.
    #[allow(deprecated)]
    match app.shell().open(auth_url.as_str(), None) {
        Ok(()) => tracing::debug!(%provider_label, "opened the Google sign-in page"),
        Err(err) => tracing::warn!(
            %err,
            %provider_label,
            "could not open the browser automatically for sign-in"
        ),
    }

    spawn_wait_exchange_store(
        state.google_http.clone(),
        slot.clone(),
        provider_label,
        account,
        client,
        pkce,
        redirect_uri,
        listener,
        cancel,
    );

    Ok(get_login_state(slot))
}

#[allow(clippy::too_many_arguments)]
fn spawn_wait_exchange_store(
    http: reqwest::Client,
    slot: GoogleLoginSlot,
    provider_label: &'static str,
    account: &'static str,
    client: google_oauth::OAuthClientConfig,
    pkce: google_oauth::PkcePair,
    redirect_uri: String,
    listener: tokio::net::TcpListener,
    cancel: Arc<AtomicBool>,
) {
    tauri::async_runtime::spawn(async move {
        let code = match google_oauth::wait_for_auth_code(&listener, &pkce.state, &cancel).await {
            Ok(code) => code,
            Err(err) => {
                let status = if cancel.load(Ordering::SeqCst) {
                    GoogleLoginStatus::Cancelled
                } else {
                    tracing::warn!(%provider_label, %err, "Google sign-in did not complete");
                    GoogleLoginStatus::Failed(err.to_string())
                };
                set_status(&slot, status, None);
                return;
            }
        };

        set_status(&slot, GoogleLoginStatus::Exchanging, None);
        match google_oauth::exchange_code(&http, &client, &code, &redirect_uri, &pkce.verifier)
            .await
        {
            Ok(mut credential) => {
                credential.email = google_oauth::fetch_email(&http, &credential.access_token).await;
                let stored = credential.to_json().and_then(|json| {
                    secrets::store_google_credential(&KeyringStore::new(), account, &json)
                });
                match stored {
                    Ok(()) => {
                        tracing::info!(%provider_label, "Google sign-in completed");
                        set_status(
                            &slot,
                            GoogleLoginStatus::Succeeded,
                            credential.email.clone(),
                        );
                    }
                    Err(err) => {
                        tracing::error!(%provider_label, %err, "could not store the Google credential");
                        set_status(&slot, GoogleLoginStatus::Failed(err.to_string()), None);
                    }
                }
            }
            Err(err) => {
                tracing::warn!(%provider_label, %err, "Google token exchange failed");
                set_status(&slot, GoogleLoginStatus::Failed(err.to_string()), None);
            }
        }
    });
}

/// Removes the provider's keychain credential. Best-effort: a missing entry is
/// not an error (mirrors `sign_out_copilot`).
pub fn sign_out(account: &str) -> Result<(), String> {
    let store = KeyringStore::new();
    secrets::delete_google_credential(&store, account).map_err(|err| err.to_string())
}
