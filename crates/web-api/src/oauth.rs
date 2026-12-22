//! OAuth 2.0 authorization-code flow with PKCE (RFC 7636): no client secret, nothing to hide in
//! the application.

use std::{fmt, sync::Arc, time::Duration};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sillon_application::ports::{
    AccessToken, AuthorizationGrant, AuthorizationScope, IdentityProvider, IdentityProviders,
    PortError, PortResult, Secret,
};
use ureq::{
    Agent,
    http::{Request as HttpRequest, header},
};
use zeroize::Zeroizing;

use crate::http::{self, Answer, escape};

/// Address of the service, for [`Accounts::new`].
pub const ACCOUNTS_URL: &str = "https://accounts.spotify.com";

/// What the user registers in their developer dashboard, and Sillon in its Android manifest.
pub const ACCOUNT_REDIRECT_URI: &str = "sillon://callback";

/// The redirect librespot uses, the one registered for its client id.
pub const IN_APP_REDIRECT_URI: &str = "http://127.0.0.1:8898/login";

/// Public client id librespot uses by default (`KEYMASTER_CLIENT_ID`).
pub const IN_APP_CLIENT_ID: &str = "65b708073fc0480ea92a077233ca87bd";

/// One line per feature that needs it. Neither the e-mail address nor the profile is asked for.
const ACCOUNT_PERMISSIONS: &[&str] = &[
    "user-library-read user-library-modify",
    "user-follow-read user-follow-modify",
    "playlist-read-private playlist-read-collaborative",
    "playlist-modify-private playlist-modify-public",
    "user-read-recently-played user-top-read",
    "user-read-playback-state user-read-currently-playing user-modify-playback-state",
];

/// All librespot needs to open a session.
const IN_APP_PERMISSIONS: &[&str] = &["streaming"];

/// The value the service documents, for an answer that would not say.
const DEFAULT_LIFETIME: Duration = Duration::from_hours(1);

/// Whether `text` has the format of a client id: 32 hexadecimal digits.
pub fn is_valid_client_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The accounts service of Spotify.
#[derive(Clone)]
pub struct Accounts {
    agent: Agent,
    base_url: Arc<str>,
}

impl fmt::Debug for Accounts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Accounts").field("base_url", &self.base_url).finish_non_exhaustive()
    }
}

impl Accounts {
    /// `base_url` is [`ACCOUNTS_URL`], except in tests.
    pub fn new(base_url: impl Into<Arc<str>>) -> Self {
        let base_url = base_url.into();
        Self { agent: http::agent(&base_url), base_url }
    }
}

impl IdentityProviders for Accounts {
    fn provider(&self, scope: &AuthorizationScope) -> Arc<dyn IdentityProvider> {
        let (client_id, redirect_uri, permissions) = match scope {
            AuthorizationScope::Account { client_id } => {
                (client_id.as_str(), ACCOUNT_REDIRECT_URI, ACCOUNT_PERMISSIONS)
            }
            AuthorizationScope::InAppPlayback => {
                (IN_APP_CLIENT_ID, IN_APP_REDIRECT_URI, IN_APP_PERMISSIONS)
            }
        };
        Arc::new(PkceClient {
            accounts: self.clone(),
            client_id: client_id.to_owned(),
            redirect_uri,
            permissions,
        })
    }
}

struct PkceClient {
    accounts: Accounts,
    client_id: String,
    redirect_uri: &'static str,
    permissions: &'static [&'static str],
}

impl IdentityProvider for PkceClient {
    fn authorization_url(&self, state: &str, verifier: &Secret) -> String {
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.expose()));
        let query = form(&[
            ("response_type", "code"),
            ("client_id", &self.client_id),
            ("redirect_uri", self.redirect_uri),
            ("scope", &self.permissions.join(" ")),
            ("state", state),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        format!("{}/authorize?{}", self.accounts.base_url, *query)
    }

    fn exchange(&self, code: &Secret, verifier: &Secret) -> PortResult<AuthorizationGrant> {
        self.token(&[
            ("grant_type", "authorization_code"),
            ("code", code.expose()),
            ("redirect_uri", self.redirect_uri),
            ("client_id", &self.client_id),
            ("code_verifier", verifier.expose()),
        ])
    }

    fn refresh(&self, refresh: &Secret) -> PortResult<AuthorizationGrant> {
        self.token(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh.expose()),
            ("client_id", &self.client_id),
        ])
    }
}

impl PkceClient {
    /// Never repeated after a failure: codes are used once, and so may refresh tokens be.
    fn token(&self, fields: &[(&str, &str)]) -> PortResult<AuthorizationGrant> {
        let form = form(fields);
        let request = HttpRequest::post(format!("{}/api/token", self.accounts.base_url))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(form.as_bytes())
            .map_err(|_| failure("unusable request"))?;
        let answer = http::exchange(&self.accounts.agent, request)?;
        if !answer.is_success() {
            return Err(refusal(&answer));
        }
        let body = Zeroizing::new(answer.body);
        // The cause stays out of the error: it may quote a token.
        let dto: TokenDto = serde_json::from_slice(&body).map_err(|_| failure("not a token"))?;
        Ok(AuthorizationGrant {
            access: AccessToken {
                token: Secret::new(dto.access_token),
                expires_in: dto.expires_in.map_or(DEFAULT_LIFETIME, Duration::from_secs),
            },
            refresh: dto.refresh_token.map(Secret::new),
        })
    }
}

#[derive(Deserialize)]
struct TokenDto {
    access_token: String,
    expires_in: Option<u64>,
    refresh_token: Option<String>,
}

#[derive(Default, Deserialize)]
struct RefusalDto {
    error: String,
}

fn failure(text: &str) -> PortError {
    PortError::Protocol(format!("token: {text}"))
}

fn refusal(answer: &Answer) -> PortError {
    let dto = serde_json::from_slice(&answer.body).unwrap_or_else(|_| RefusalDto::default());
    match (answer.status, dto.error.as_str()) {
        // The code or the refresh token is dead, or the user deleted their client id: in every
        // case the way out is to sign in again.
        (400 | 401, "invalid_grant" | "invalid_client" | "unauthorized_client") => {
            PortError::Unauthorized
        }
        (429, _) => PortError::RateLimited { retry_after: answer.retry_after },
        (status, _) => failure(&format!("status {status}")),
    }
}

/// `application/x-www-form-urlencoded`, wiped after use since it can hold a code or a token.
fn form(fields: &[(&str, &str)]) -> Zeroizing<String> {
    // Escaping makes a text three times longer at worst. A buffer that never grows leaves no
    // copy behind.
    let capacity = fields.iter().map(|(name, value)| name.len() + 3 * value.len() + 2).sum();
    let mut text = Zeroizing::new(String::with_capacity(capacity));
    for (name, value) in fields {
        if !text.is_empty() {
            text.push('&');
        }
        text.push_str(name);
        text.push('=');
        text.extend(escape(value));
    }
    text
}
