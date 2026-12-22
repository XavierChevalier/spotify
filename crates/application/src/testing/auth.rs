//! A simulated sign-in: authorization server, browser, redirect and librespot session.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
    time::Duration,
};

use parking_lot::Mutex;

use sillon_domain::UserId;

use super::{library::Script, sample};
use crate::ports::{
    AccessToken, AuthorizationGrant, AuthorizationScope, BrowserLauncher, IdentityProvider,
    IdentityProviders, NativeLogin, NativeSession, PortError, PortResult, RedirectListener, Secret,
};

/// Requests the simulated authorization server answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IdentityCall {
    Exchange,
    Refresh,
}

#[derive(Debug, Default)]
struct Server {
    issued: u32,
    lifetime: Duration,
    rotates: bool,
    /// Codes not used yet, with the fingerprint of the verifier they were issued for.
    codes: HashMap<String, String>,
    refresh_tokens: HashSet<String>,
}

/// An authorization server that enforces what the real one does: single-use codes bound to their
/// PKCE verifier, refresh tokens that can be rotated or revoked. Clones share the same server.
///
/// Tokens are numbered in the order they are issued: `access-1`, `refresh-1`, `access-2`…
#[derive(Clone, Debug)]
pub struct FakeIdentity {
    server: Arc<Mutex<Server>>,
    pub script: Arc<Script<IdentityCall>>,
}

impl Default for FakeIdentity {
    fn default() -> Self {
        let server = Server { lifetime: Duration::from_hours(1), ..Server::default() };
        Self { server: Arc::new(Mutex::new(server)), script: Arc::default() }
    }
}

impl FakeIdentity {
    /// Lifetime of the access tokens issued from now on (one hour at first).
    pub fn set_lifetime(&self, lifetime: Duration) {
        self.server.lock().lifetime = lifetime;
    }

    /// Every refresh now replaces the refresh token and kills the previous one.
    pub fn rotate_refresh_tokens(&self) {
        self.server.lock().rotates = true;
    }

    /// The user withdraws the authorization: no refresh token works any more.
    pub fn revoke(&self) {
        self.server.lock().refresh_tokens.clear();
    }

    /// The user accepts on the page opened at `authorization_url`. Returns the redirect.
    pub fn approve(&self, authorization_url: &str) -> String {
        let mut server = self.server.lock();
        server.issued += 1;
        let code = format!("code-{}", server.issued);
        let challenge = parameter(authorization_url, "challenge");
        server.codes.insert(code.clone(), challenge);
        format!("sillon://callback?code={code}&state={}", parameter(authorization_url, "state"))
    }

    /// The user refuses on the page opened at `authorization_url`. Returns the redirect.
    pub fn deny(&self, authorization_url: &str) -> String {
        let state = parameter(authorization_url, "state");
        format!("sillon://callback?error=access_denied&state={state}")
    }
}

fn parameter(url: &str, name: &str) -> String {
    let query = url.split_once('?').map_or("", |(_, query)| query);
    let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    pairs.find(|(key, _)| *key == name).map(|(_, value)| value.to_owned()).unwrap_or_default()
}

/// Stands for the S256 challenge: tells verifiers apart without revealing them.
fn challenge(verifier: &Secret) -> String {
    let mut hasher = DefaultHasher::new();
    verifier.expose().hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

impl Server {
    fn grant(&mut self, with_refresh_token: bool) -> AuthorizationGrant {
        self.issued += 1;
        let access = Secret::new(format!("access-{}", self.issued));
        let refresh = with_refresh_token.then(|| format!("refresh-{}", self.issued));
        self.refresh_tokens.extend(refresh.clone());
        AuthorizationGrant {
            access: AccessToken { token: access, expires_in: self.lifetime },
            refresh: refresh.map(Secret::new),
        }
    }
}

impl IdentityProviders for FakeIdentity {
    fn provider(&self, _scope: &AuthorizationScope) -> Arc<dyn IdentityProvider> {
        Arc::new(self.clone())
    }
}

impl IdentityProvider for FakeIdentity {
    fn authorization_url(&self, state: &str, verifier: &Secret) -> String {
        format!("https://login.test/authorize?state={state}&challenge={}", challenge(verifier))
    }

    fn exchange(&self, code: &Secret, verifier: &Secret) -> PortResult<AuthorizationGrant> {
        self.script.play(IdentityCall::Exchange, || {
            let mut server = self.server.lock();
            if server.codes.remove(code.expose()) != Some(challenge(verifier)) {
                return Err(PortError::Protocol("invalid_grant".into()));
            }
            Ok(server.grant(true))
        })
    }

    fn refresh(&self, refresh: &Secret) -> PortResult<AuthorizationGrant> {
        self.script.play(IdentityCall::Refresh, || {
            let mut server = self.server.lock();
            if !server.refresh_tokens.contains(refresh.expose()) {
                return Err(PortError::Unauthorized);
            }
            let rotates = server.rotates;
            if rotates {
                server.refresh_tokens.remove(refresh.expose());
            }
            Ok(server.grant(rotates))
        })
    }
}

type OnRedirect = Box<dyn FnOnce(Secret) + Send>;

/// Hands the redirects delivered by the test to whoever is listening.
#[derive(Default)]
pub struct FakeRedirects {
    waiting: Mutex<Option<OnRedirect>>,
    failure: Mutex<Option<PortError>>,
}

impl fmt::Debug for FakeRedirects {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FakeRedirects(waiting: {})", self.is_waiting())
    }
}

impl FakeRedirects {
    /// Listening fails with `error` from now on; `None` repairs it.
    pub fn fail_with(&self, error: Option<PortError>) {
        *self.failure.lock() = error;
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting.lock().is_some()
    }

    /// The browser comes back to the app. Returns `false` when nobody was listening.
    pub fn deliver(&self, url: &str) -> bool {
        let listener = self.waiting.lock().take();
        listener.map(|on_redirect| on_redirect(Secret::new(url))).is_some()
    }
}

impl RedirectListener for FakeRedirects {
    fn listen(&self, _scope: &AuthorizationScope, on_redirect: OnRedirect) -> PortResult<()> {
        if let Some(error) = self.failure.lock().clone() {
            return Err(error);
        }
        *self.waiting.lock() = Some(on_redirect);
        Ok(())
    }

    fn cancel(&self) {
        self.waiting.lock().take();
    }
}

/// Remembers the addresses it was asked to open.
#[derive(Debug, Default)]
pub struct FakeBrowser {
    opened: Mutex<Vec<String>>,
    failure: Mutex<Option<PortError>>,
}

impl FakeBrowser {
    /// Opening fails with `error` from now on; `None` repairs it.
    pub fn fail_with(&self, error: Option<PortError>) {
        *self.failure.lock() = error;
    }

    pub fn opened(&self) -> Vec<String> {
        self.opened.lock().clone()
    }

    /// The page on screen: empty when nothing was opened.
    pub fn current(&self) -> String {
        self.opened.lock().last().cloned().unwrap_or_default()
    }
}

impl BrowserLauncher for FakeBrowser {
    fn open(&self, url: &str) -> PortResult<()> {
        if let Some(error) = self.failure.lock().clone() {
            return Err(error);
        }
        self.opened.lock().push(url.to_owned());
        Ok(())
    }
}

/// Requests the simulated librespot session answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NativeCall {
    ConnectWithToken,
    Connect,
}

#[derive(Debug, Default)]
struct Native {
    /// `None`: the sample user.
    user: Option<UserId>,
    credentials: Option<String>,
    connected: bool,
    issued: u32,
    valid: HashSet<String>,
}

/// A librespot session that accepts any access token and the credentials it issued:
/// `native-1`, `native-2`…
#[derive(Debug, Default)]
pub struct FakeNativeSession {
    native: Mutex<Native>,
    pub script: Script<NativeCall>,
}

impl FakeNativeSession {
    /// The account the browser is signed in to.
    pub fn set_user(&self, user: UserId) {
        self.native.lock().user = Some(user);
    }

    /// Credentials issued so far stop working, and the session closes.
    pub fn revoke(&self) {
        let mut native = self.native.lock();
        native.valid.clear();
        native.connected = false;
    }
}

impl NativeSession for FakeNativeSession {
    fn connect_with_token(&self, _token: &Secret) -> PortResult<NativeLogin> {
        self.script.play(NativeCall::ConnectWithToken, || {
            let mut native = self.native.lock();
            native.issued += 1;
            let credentials = format!("native-{}", native.issued);
            native.valid.insert(credentials.clone());
            native.credentials = Some(credentials.clone());
            native.connected = true;
            let user = native.user.clone().unwrap_or_else(|| sample::user().id);
            Ok(NativeLogin { user, credentials: Secret::new(credentials) })
        })
    }

    fn use_credentials(&self, credentials: &Secret) {
        let mut native = self.native.lock();
        native.credentials = Some(credentials.expose().to_owned());
        native.connected = false;
    }

    fn connect(&self) -> PortResult<()> {
        self.script.play(NativeCall::Connect, || {
            let mut native = self.native.lock();
            let known = native.credentials.take().filter(|it| native.valid.contains(it));
            if known.is_none() {
                return Err(PortError::Unauthorized);
            }
            native.credentials = known;
            native.connected = true;
            Ok(())
        })
    }

    fn is_available(&self) -> bool {
        self.native.lock().credentials.is_some()
    }

    fn is_connected(&self) -> bool {
        self.native.lock().connected
    }

    fn disconnect(&self) {
        let mut native = self.native.lock();
        native.credentials = None;
        native.connected = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_works_once_and_only_with_its_verifier() {
        let identity = FakeIdentity::default();
        let verifier = Secret::new("verifier");
        let redirect = identity.approve(&identity.authorization_url("s", &verifier));
        let code = Secret::new(parameter(&redirect, "code"));
        assert!(identity.exchange(&code, &verifier).is_ok());
        assert!(identity.exchange(&code, &verifier).is_err());

        let redirect = identity.approve(&identity.authorization_url("s", &verifier));
        let code = Secret::new(parameter(&redirect, "code"));
        assert!(identity.exchange(&code, &Secret::new("another")).is_err());
    }

    #[test]
    fn rotation_kills_the_previous_refresh_token() {
        let identity = FakeIdentity::default();
        identity.rotate_refresh_tokens();
        let first = identity.server.lock().grant(true).refresh.unwrap();
        let second = identity.refresh(&first).unwrap().refresh.unwrap();
        assert_eq!(identity.refresh(&first), Err(PortError::Unauthorized));
        identity.revoke();
        assert_eq!(identity.refresh(&second), Err(PortError::Unauthorized));
    }

    #[test]
    fn a_redirect_reaches_one_listener_once() {
        let redirects = FakeRedirects::default();
        assert!(!redirects.deliver("sillon://callback"));
        redirects.listen(&AuthorizationScope::InAppPlayback, Box::new(|_| {})).unwrap();
        assert!(redirects.deliver("sillon://callback"));
        assert!(!redirects.deliver("sillon://callback"));
    }
}
