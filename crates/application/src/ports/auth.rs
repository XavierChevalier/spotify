use std::{fmt, sync::Arc, time::Duration};

use sillon_domain::UserId;
use zeroize::Zeroizing;

use super::PortResult;

/// Text that must never reach a log: redacted when printed, wiped from memory when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(Zeroizing::new(text.into()))
    }

    /// The only way to read the value. Keep the borrow short.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessToken {
    pub token: Secret,
    pub expires_in: Duration,
}

/// Result of an authorization or a refresh. `refresh` is `None` when the previous one stays valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorizationGrant {
    pub access: AccessToken,
    pub refresh: Option<Secret>,
}

/// OAuth 2.0 authorization-code flow with PKCE, for one client id.
pub trait IdentityProvider: Send + Sync {
    /// Address to open in the browser. `state` and `verifier` are single-use random values.
    fn authorization_url(&self, state: &str, verifier: &Secret) -> String;

    /// Trades the code received on the redirect for tokens.
    fn exchange(&self, code: &Secret, verifier: &Secret) -> PortResult<AuthorizationGrant>;

    /// `Err(Unauthorized)` means the refresh token itself is dead.
    fn refresh(&self, refresh: &Secret) -> PortResult<AuthorizationGrant>;
}

/// Which authorization the user is asked for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AuthorizationScope {
    /// Library, search and remote control, through the official Web API and the user's own
    /// developer client id.
    Account { client_id: String },
    /// In-app playback through librespot. Optional and unofficial: the user opts in.
    InAppPlayback,
}

pub trait IdentityProviders: Send + Sync {
    fn provider(&self, scope: &AuthorizationScope) -> Arc<dyn IdentityProvider>;
}

/// Receives the browser redirect that ends an authorization.
pub trait RedirectListener: Send + Sync {
    /// Starts waiting for one redirect of `scope`; `on_redirect` gets its full URL. A later call
    /// cancels the previous wait.
    fn listen(
        &self,
        scope: &AuthorizationScope,
        on_redirect: Box<dyn FnOnce(Secret) + Send>,
    ) -> PortResult<()>;

    fn cancel(&self);
}

/// Hands out valid access tokens. Implemented by the sign-in use case, consumed by adapters.
pub trait AccessTokens: Send + Sync {
    /// A token valid for at least a few more seconds, refreshed if needed.
    fn access_token(&self) -> PortResult<Secret>;

    /// The service answered 401 to `token`: never hand it out again.
    fn reject(&self, token: &Secret);
}

/// What an authorization of in-app playback gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeLogin {
    /// The account that granted it: the browser may know another one than Sillon.
    pub user: UserId,
    /// To connect again later.
    pub credentials: Secret,
}

/// The librespot session that makes in-app playback possible. Optional: Sillon works without it.
pub trait NativeSession: Send + Sync {
    /// Opens the session from a fresh access token.
    fn connect_with_token(&self, token: &Secret) -> PortResult<NativeLogin>;

    /// Replaces the account. Does not use the network: the session opens when it is needed, or
    /// with [`connect`](Self::connect).
    fn use_credentials(&self, credentials: &Secret);

    /// Opens the session with the credentials given before, unless it is open.
    fn connect(&self) -> PortResult<()>;

    /// Has credentials that were not refused: a track asked for now will find a session.
    fn is_available(&self) -> bool;

    fn is_connected(&self) -> bool;

    /// Closes the session and forgets the credentials.
    fn disconnect(&self);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_never_prints_its_value() {
        let grant = AuthorizationGrant {
            access: AccessToken {
                token: Secret::new("hunter2"),
                expires_in: Duration::from_secs(1),
            },
            refresh: Some(Secret::new("hunter3")),
        };
        assert!(!format!("{grant:?}").contains("hunter"));
        assert_eq!(grant.access.token.expose(), "hunter2");
    }
}
