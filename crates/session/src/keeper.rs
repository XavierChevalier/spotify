//! Keeps one session open for the signed-in account.
//!
//! A librespot session cannot be reused once disconnected, which on a phone happens with every
//! change of network. The keeper opens a new one from the stored credentials when it is needed.

use std::{
    fmt,
    sync::{Arc, OnceLock},
};

use parking_lot::Mutex;
use sillon_application::ports::{NativeLogin, PortError, PortResult, Secret};
use sillon_domain::UserId;

use crate::service::Service;

#[derive(Debug)]
pub(crate) enum Login {
    AccessToken(Secret),
    /// Credentials returned by an earlier login.
    Stored(Secret),
}

pub(crate) struct Opened {
    pub service: Arc<dyn Service>,
    /// Reusable for later logins.
    pub user: UserId,
    pub credentials: Secret,
}

pub(crate) trait Connector: Send + Sync {
    /// Opens a new session. Slow: always called without any lock held.
    fn connect(&self, login: &Login) -> PortResult<Opened>;
}

/// One try to open a session. Those who need it while it runs wait for its result.
type Attempt = OnceLock<PortResult<Arc<dyn Service>>>;

#[derive(Default)]
struct State {
    credentials: Option<Secret>,
    attempt: Arc<Attempt>,
    /// Changes with every sign-in and sign-out: tells a slow login that it is outdated.
    account: u64,
}

pub(crate) struct SessionKeeper {
    connector: Box<dyn Connector>,
    state: Mutex<State>,
}

impl SessionKeeper {
    pub fn new(connector: Box<dyn Connector>) -> Self {
        Self { connector, state: Mutex::default() }
    }

    /// Opens a session from a fresh access token. The previous one stays until this succeeds.
    pub fn sign_in(&self, token: &Secret) -> PortResult<NativeLogin> {
        let account = self.state.lock().account;
        let opened = self.connector.connect(&Login::AccessToken(token.clone()))?;
        let credentials = Some(opened.credentials.clone());
        if !self.replace(Some(account), credentials, Some(&opened.service)) {
            // The user signed out, or in again, in the meantime.
            opened.service.close();
            return Err(PortError::Unauthorized);
        }
        Ok(NativeLogin { user: opened.user, credentials: opened.credentials })
    }

    /// Replaces the account by the one of credentials returned by [`sign_in`](Self::sign_in). The
    /// session opens when it is needed.
    pub fn use_credentials(&self, credentials: &Secret) {
        self.replace(None, Some(credentials.clone()), None);
    }

    /// Closes the session and forgets the account.
    pub fn sign_out(&self) {
        self.replace(None, None, None);
    }

    /// Has credentials, and the service did not refuse them.
    pub fn is_available(&self) -> bool {
        self.state.lock().credentials.is_some()
    }

    pub fn is_connected(&self) -> bool {
        self.state.lock().attempt.get().is_some_and(is_usable)
    }

    /// The open session, or a new one if it died.
    pub fn current(&self) -> PortResult<Arc<dyn Service>> {
        let (attempt, credentials, account) = {
            let mut state = self.state.lock();
            let credentials = state.credentials.clone().ok_or(PortError::Unauthorized)?;
            if state.attempt.get().is_some_and(|outcome| !is_usable(outcome)) {
                state.attempt = Arc::default();
            }
            (Arc::clone(&state.attempt), credentials, state.account)
        };
        let outcome = attempt.get_or_init(|| {
            self.connector.connect(&Login::Stored(credentials)).map(|opened| opened.service)
        });
        if matches!(outcome, Err(PortError::Unauthorized)) {
            // Dead credentials stay dead: do not hammer the service with them.
            self.replace(Some(account), None, None);
        }
        outcome.clone()
    }

    /// Switches to another account, or to none, and closes the previous session.
    ///
    /// With `only_from`, does nothing and returns `false` when the account already changed.
    fn replace(
        &self,
        only_from: Option<u64>,
        credentials: Option<Secret>,
        service: Option<&Arc<dyn Service>>,
    ) -> bool {
        let previous = {
            let mut state = self.state.lock();
            if only_from.is_some_and(|account| account != state.account) {
                return false;
            }
            let attempt = Attempt::new();
            if let Some(service) = service {
                attempt.get_or_init(|| Ok(Arc::clone(service)));
            }
            let next =
                State { credentials, attempt: Arc::new(attempt), account: state.account + 1 };
            std::mem::replace(&mut *state, next)
        };
        if let Some(Ok(service)) = previous.attempt.get() {
            service.close();
        }
        true
    }
}

impl fmt::Debug for SessionKeeper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionKeeper")
            .field("connected", &self.is_connected())
            .finish_non_exhaustive()
    }
}

fn is_usable(outcome: &PortResult<Arc<dyn Service>>) -> bool {
    outcome.as_ref().is_ok_and(|service| service.is_alive())
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use super::*;
    use crate::testing::{CREDENTIALS, FakeConnector, FakeService, TOKEN, USER};

    fn keeper(connector: &FakeConnector) -> SessionKeeper {
        SessionKeeper::new(Box::new(connector.clone()))
    }

    #[test]
    fn a_token_opens_a_session_and_yields_reusable_credentials() {
        let connector = FakeConnector::default();
        let keeper = keeper(&connector);
        assert!(!keeper.is_connected());
        let login = keeper.sign_in(&Secret::new(TOKEN)).unwrap();
        assert_eq!((login.user.as_str(), login.credentials.expose()), (USER, CREDENTIALS));
        assert!(keeper.is_connected());
        assert_eq!(connector.logins(), [TOKEN]);
    }

    #[test]
    fn a_live_session_is_shared_and_a_dead_one_is_rebuilt_from_the_credentials() {
        let connector = FakeConnector::default();
        let keeper = keeper(&connector);
        keeper.sign_in(&Secret::new(TOKEN)).unwrap();
        keeper.current().unwrap();
        keeper.current().unwrap().close();
        assert!(!keeper.is_connected());
        assert!(keeper.current().unwrap().is_alive());
        assert_eq!(connector.logins(), [TOKEN, CREDENTIALS]);
    }

    #[test]
    fn nothing_opens_without_an_account() {
        let connector = FakeConnector::default();
        let keeper = keeper(&connector);
        assert_eq!(keeper.current().err(), Some(PortError::Unauthorized));
        keeper.use_credentials(&Secret::new(CREDENTIALS));
        assert!(keeper.is_available() && !keeper.is_connected());
        keeper.current().unwrap();
        let service = keeper.current().unwrap();
        keeper.sign_out();
        assert!(!service.is_alive());
        assert_eq!(keeper.current().err(), Some(PortError::Unauthorized));
        assert_eq!(connector.logins(), [CREDENTIALS]);
    }

    #[test]
    fn a_session_resumed_without_network_opens_once_it_is_back() {
        let connector = FakeConnector::default();
        let keeper = keeper(&connector);
        connector.fail_next(PortError::Offline);
        keeper.use_credentials(&Secret::new(CREDENTIALS));
        assert_eq!(keeper.current().err(), Some(PortError::Offline));
        assert!(keeper.is_available() && !keeper.is_connected());
        assert!(keeper.current().is_ok());
    }

    #[test]
    fn revoked_credentials_are_not_tried_twice() {
        let connector = FakeConnector::default();
        let keeper = keeper(&connector);
        connector.fail_next(PortError::Unauthorized);
        keeper.use_credentials(&Secret::new(CREDENTIALS));
        for _ in 0..2 {
            assert_eq!(keeper.current().err(), Some(PortError::Unauthorized));
        }
        assert!(!keeper.is_available());
        assert_eq!(connector.logins(), [CREDENTIALS]);
    }

    #[test]
    fn a_failed_sign_in_keeps_the_open_session() {
        let connector = FakeConnector::default();
        let keeper = keeper(&connector);
        keeper.use_credentials(&Secret::new(CREDENTIALS));
        keeper.current().unwrap();
        connector.fail_next(PortError::Offline);
        assert_eq!(keeper.sign_in(&Secret::new(TOKEN)), Err(PortError::Offline));
        assert!(keeper.is_connected());
    }

    #[test]
    fn signing_out_wins_over_a_sign_in_still_running() {
        let connector = FakeConnector::default();
        let keeper = Arc::new(keeper(&connector));
        let interrupted = Arc::clone(&keeper);
        connector.on_connect(move || interrupted.sign_out());
        assert_eq!(keeper.sign_in(&Secret::new(TOKEN)), Err(PortError::Unauthorized));
        assert!(!keeper.is_connected());
        assert!(connector.opened().iter().all(|service: &Arc<FakeService>| !service.is_alive()));
    }

    #[test]
    fn concurrent_callers_share_one_login() {
        const CALLERS: usize = 8;
        let connector = FakeConnector::default();
        let keeper = keeper(&connector);
        keeper.sign_in(&Secret::new(TOKEN)).unwrap();
        keeper.current().unwrap().close();

        let start = Barrier::new(CALLERS);
        std::thread::scope(|scope| {
            for _ in 0..CALLERS {
                scope.spawn(|| {
                    start.wait();
                    assert!(keeper.current().unwrap().is_alive());
                });
            }
        });
        assert_eq!(connector.logins(), [TOKEN, CREDENTIALS]);
    }

    #[test]
    fn debug_output_holds_no_secret() {
        let connector = FakeConnector::default();
        let keeper = keeper(&connector);
        keeper.sign_in(&Secret::new(TOKEN)).unwrap();
        let logins = [Login::AccessToken(Secret::new(TOKEN)), Login::Stored(Secret::new(TOKEN))];
        let text = format!("{keeper:?} {logins:?}");
        assert!(!text.contains(TOKEN) && !text.contains(CREDENTIALS), "{text}");
    }
}
