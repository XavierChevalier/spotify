use std::sync::Arc;

use parking_lot::Mutex;
use sillon_domain::UserProfile;

use super::{
    redirect::{Answer, Redirect},
    session::{Access, Challenge, Verdict},
    tokens::AccountTokens,
    vault::{StoredSession, Vault},
};
use crate::{
    AccountState, AppEvent, Notice,
    library::{Library, Pages},
    ports::{
        AuthorizationScope, BrowserLauncher, Entropy, Job, JobRunner, NativeLogin, NativeSession,
        PortError, PortResult, RedirectListener, RemoteLibrary, Secret,
    },
};

pub struct AccountPorts {
    pub tokens: Arc<AccountTokens>,
    pub redirects: Arc<dyn RedirectListener>,
    pub browser: Arc<dyn BrowserLauncher>,
    pub native: Arc<dyn NativeSession>,
    pub remote: Arc<dyn RemoteLibrary>,
    pub library: Arc<Library>,
    pub pages: Arc<Pages>,
    pub entropy: Arc<dyn Entropy>,
    pub jobs: Arc<dyn JobRunner>,
}

/// Signs in and out. Results arrive as [`AppEvent::Account`], failures as a notice.
pub struct Account {
    ports: AccountPorts,
    door: Mutex<Door>,
}

/// Android 15 cuts the network of an app that is behind another one, and the user authorizes Sillon
/// in the browser: what the browser brings back has to wait for their return.
struct Door {
    open: bool,
    waiting: Option<Job>,
}

/// Longest that fits comfortably in RFC 7636 (43 to 128 characters).
const VERIFIER_LENGTH: usize = 64;
const STATE_LENGTH: usize = 32;

/// Unguessable text made of characters RFC 7636 allows. There are 64 of them, so that every byte
/// drawn gives one without favoring any.
pub(super) fn random_text(entropy: &dyn Entropy, length: usize) -> Secret {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = zeroize::Zeroizing::new(vec![0; length]);
    entropy.fill(&mut bytes);
    Secret::new(bytes.iter().map(|b| char::from(ALPHABET[usize::from(b % 64)])).collect::<String>())
}

impl Account {
    pub fn new(ports: AccountPorts) -> Arc<Self> {
        Arc::new(Self { ports, door: Mutex::new(Door { open: true, waiting: None }) })
    }

    pub fn state(&self) -> AccountState {
        self.ports.tokens.state()
    }

    /// Whether an authorization was asked for and the browser has brought nothing back yet.
    pub fn awaits_answer(&self) -> bool {
        self.ports.tokens.awaits_answer()
    }

    /// The client id of the last sign-in, to offer it again.
    pub fn client_id(&self) -> Option<String> {
        self.ports.tokens.vault.client_id()
    }

    /// Whose data is on this phone. Outlives a session that was revoked or could not be read.
    pub fn last_owner(&self) -> Option<UserProfile> {
        self.ports.tokens.vault.owner().ok().flatten()
    }

    /// Opens the session left by the previous run, without network. Always tells the state.
    pub fn restore(&self) {
        let tokens = &self.ports.tokens;
        let stored = tokens.vault.session();
        let stored = stored.inspect_err(|e| log::error!("the session cannot be read: {e}"));
        match stored.ok().flatten() {
            Some(StoredSession { client_id, refresh, owner }) => {
                tokens.update(|session, _| session.restore(client_id, refresh, owner));
            }
            None => tokens.announce(),
        }
    }

    // --- Authorizing -----------------------------------------------------------------------

    /// Asks the user for an authorization in the browser. Replaces an attempt in progress.
    ///
    /// The account state only follows an [`AuthorizationScope::Account`]; when in-app playback is
    /// ready, the unchanged state is told again.
    pub fn begin(self: &Arc<Self>, scope: AuthorizationScope) {
        let scope = match scope {
            AuthorizationScope::Account { client_id } => {
                AuthorizationScope::Account { client_id: client_id.trim().to_owned() }
            }
            AuthorizationScope::InAppPlayback => scope,
        };
        let entropy = self.ports.entropy.as_ref();
        let state = random_text(entropy, STATE_LENGTH);
        let verifier = random_text(entropy, VERIFIER_LENGTH);
        let provider = self.ports.tokens.identity.provider(&scope);
        let url = provider.authorization_url(state.expose(), &verifier);
        let challenge = Challenge { state, verifier };
        let attempt =
            self.ports.tokens.update(|session, _| session.begin(scope.clone(), challenge));
        let started = self.listen(attempt, &scope).and_then(|()| self.ports.browser.open(&url));
        if let Err(error) = started {
            self.ports.redirects.cancel();
            self.abandon(attempt, Some(error));
        }
    }

    /// The user gives up. Whatever was signed in before stays so.
    pub fn cancel(&self) {
        if self.ports.tokens.update(|session, _| session.cancel()) {
            self.ports.redirects.cancel();
        }
    }

    fn listen(self: &Arc<Self>, attempt: u64, scope: &AuthorizationScope) -> PortResult<()> {
        let account = Arc::clone(self);
        let on_redirect = move |url| {
            account.ports.tokens.update(|session, _| session.hear(attempt));
            // Leaves the listener at once: what follows waits for the network.
            let visitor = Arc::clone(&account);
            account.run_in_foreground(Box::new(move || visitor.redirected(attempt, &url)));
        };
        self.ports.redirects.listen(scope, Box::new(on_redirect))
    }

    /// Whether the app is in front of the user. It is at first.
    pub fn set_foreground(&self, visible: bool) {
        let waiting = {
            let mut door = self.door.lock();
            door.open = visible;
            if visible { door.waiting.take() } else { None }
        };
        if let Some(job) = waiting {
            self.ports.jobs.run(job);
        }
    }

    fn run_in_foreground(&self, job: Job) {
        let mut door = self.door.lock();
        if door.open {
            drop(door);
            self.ports.jobs.run(job);
        } else {
            door.waiting = Some(job);
        }
    }

    fn redirected(self: &Arc<Self>, attempt: u64, url: &Secret) {
        let redirect = Redirect::parse(url);
        let state = redirect.as_ref().map(|redirect| &redirect.state);
        let verdict = self.ports.tokens.update(|session, _| session.check(attempt, state));
        match (verdict, redirect) {
            (Verdict::Expected { scope, verifier }, Some(redirect)) => match redirect.answer {
                Answer::Code(code) => self.exchange(attempt, scope, &code, &verifier),
                // Their own choice: no need to tell them.
                Answer::Refused(error) if error == "access_denied" => self.abandon(attempt, None),
                Answer::Refused(error) => {
                    let error = PortError::Protocol(format!("authorization refused: {error}"));
                    self.abandon(attempt, Some(error));
                }
            },
            (Verdict::Unexpected { scope }, _) => {
                log::warn!("a redirect that does not answer the current authorization was ignored");
                if let Err(error) = self.listen(attempt, &scope) {
                    self.abandon(attempt, Some(error));
                }
            }
            (Verdict::Late | Verdict::Expected { .. }, _) => {}
        }
    }

    fn exchange(&self, attempt: u64, scope: AuthorizationScope, code: &Secret, verifier: &Secret) {
        let asked_at = self.ports.tokens.clock.monotonic();
        let answer = self.ports.tokens.identity.provider(&scope).exchange(code, verifier);
        let result = answer.and_then(|grant| match scope {
            AuthorizationScope::InAppPlayback => self.enable_in_app(attempt, &grant.access.token),
            AuthorizationScope::Account { client_id } => {
                let until = asked_at + grant.access.expires_in;
                let access = Access { token: grant.access.token, until };
                let refresh = grant.refresh.ok_or_else(|| {
                    PortError::Protocol("the authorization came without a refresh token".into())
                })?;
                self.sign_in(attempt, client_id, refresh, access)
            }
        });
        if let Err(error) = result {
            self.abandon(attempt, Some(error));
        }
    }

    fn abandon(&self, attempt: u64, error: Option<PortError>) {
        let tokens = &self.ports.tokens;
        let abandoned = tokens.update(|session, _| session.abandon(attempt));
        if let Some(error) = error.filter(|_| abandoned) {
            (tokens.events)(AppEvent::Notice(Notice::ActionFailed(error)));
        }
    }

    // --- The account -----------------------------------------------------------------------

    /// Learns whose tokens these are, then keeps them. Being signed in means both.
    fn sign_in(
        &self,
        attempt: u64,
        client_id: String,
        refresh: Secret,
        access: Access,
    ) -> PortResult<()> {
        let tokens = &self.ports.tokens;
        if !tokens.update(|session, _| session.try_grant(attempt, client_id, refresh, access)) {
            return Ok(());
        }
        let owner = self.ports.remote.profile()?;
        tokens.update(|session, effects| {
            // Cancelled or signed out meanwhile.
            let Some(grant) = session.confirm(attempt, owner.clone()) else { return };
            let (client_id, refresh) = (grant.client_id.clone(), grant.refresh.clone());
            let stored = StoredSession { client_id, refresh, owner };
            let forget_user = self.forget_user();
            tokens.store(effects, move |vault| {
                let previous = vault.owner().ok().flatten();
                if previous.is_none_or(|previous| previous.id != stored.owner.id) {
                    forget_user(vault)?;
                }
                vault.save_session(&stored)
            });
        });
        Ok(())
    }

    /// Forgets the account: tokens, credentials, library, pages and habits.
    pub fn sign_out(&self) {
        self.ports.redirects.cancel();
        let tokens = &self.ports.tokens;
        tokens.update(|session, effects| {
            session.sign_out();
            tokens.store(effects, self.forget_user());
        });
    }

    fn forget_user(&self) -> impl FnOnce(&Vault) -> PortResult<()> + Send + use<> {
        let AccountPorts { native, library, pages, .. } = &self.ports;
        let (native, library, pages) = (Arc::clone(native), Arc::clone(library), Arc::clone(pages));
        move |vault| {
            native.disconnect();
            library.clear();
            pages.clear();
            vault.erase()
        }
    }

    // --- In-app playback -------------------------------------------------------------------

    fn enable_in_app(&self, attempt: u64, token: &Secret) -> PortResult<()> {
        let NativeLogin { user, credentials } = self.ports.native.connect_with_token(token)?;
        let tokens = &self.ports.tokens;
        let completed = tokens.update(|session, effects| {
            let completed = session.complete(attempt);
            if completed {
                tokens.store(effects, move |vault| vault.save_in_app_credentials(&credentials));
                // Their choice, since they approved it, but not one to make without noticing.
                let same =
                    |owner: &UserProfile| owner.id.as_str().eq_ignore_ascii_case(user.as_str());
                if !matches!(session.state(), AccountState::SignedIn(ref owner) if same(owner)) {
                    tokens.emit(effects, AppEvent::Notice(Notice::InAppAccountDiffers));
                }
            }
            completed
        });
        if completed {
            tokens.announce();
        } else {
            self.ports.native.disconnect();
        }
        Ok(())
    }

    /// Opens the in-app session in the background with the credentials kept from an earlier
    /// authorization. Returns `false` when there are none: the user must authorize it with
    /// [`begin`](Self::begin).
    pub fn connect_in_app(self: &Arc<Self>) -> bool {
        let credentials = self.ports.tokens.vault.in_app_credentials();
        let credentials = credentials.inspect_err(|e| log::warn!("no in-app credentials: {e}"));
        let Some(credentials) = credentials.ok().flatten() else { return false };
        self.ports.native.use_credentials(&credentials);
        let account = Arc::clone(self);
        self.ports.jobs.run(Box::new(move || account.open_in_app_session()));
        true
    }

    fn open_in_app_session(&self) {
        let AccountPorts { tokens, native, .. } = &self.ports;
        let result = native.connect();
        if self.state() == AccountState::SignedOut {
            // Signed out while it was connecting.
            native.disconnect();
            return;
        }
        match result {
            Ok(()) => tokens.announce(),
            // It will be tried again.
            Err(error) if error.is_transient() => log::info!("in-app playback waits: {error}"),
            Err(error) => {
                if error == PortError::Unauthorized {
                    tokens.update(|_, effects| {
                        tokens.store(effects, Vault::delete_in_app_credentials);
                    });
                    tokens.announce();
                }
                (tokens.events)(AppEvent::Notice(Notice::ActionFailed(error)));
            }
        }
    }
}
