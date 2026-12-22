use std::{sync::Arc, time::Duration};

use parking_lot::{Condvar, Mutex};

use super::{
    session::{Access, Session},
    vault::Vault,
};
use crate::{
    AccountState, AppEvent, EventSink, Notice,
    library::{Effects, Sequencer},
    ports::{
        AccessTokens, AuthorizationScope, Clock, IdentityProviders, PortError, PortResult, Secret,
        SecretStore, StateStore,
    },
};

/// A token is replaced when it has less than this left, so that it outlives the request it is for.
const MARGIN: Duration = Duration::from_mins(1);

pub struct TokenPorts {
    pub identity: Arc<dyn IdentityProviders>,
    pub secrets: Arc<dyn SecretStore>,
    pub state: Arc<dyn StateStore>,
    pub clock: Arc<dyn Clock>,
    pub events: EventSink,
}

/// The tokens of the signed-in account.
///
/// Separate from [`Account`](super::Account) because adapters need tokens to exist, and signing in
/// needs those adapters.
pub struct AccountTokens {
    pub(super) identity: Arc<dyn IdentityProviders>,
    pub(super) vault: Vault,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) events: EventSink,
    session: Sequencer<Tracked>,
}

struct Tracked {
    session: Session,
    /// Last state sent to the outside.
    announced: AccountState,
}

/// A refresh in progress and the threads that wait for it.
#[derive(Default)]
pub(super) struct Refresh {
    outcome: Mutex<Option<Outcome>>,
    done: Condvar,
}

#[derive(Clone)]
enum Outcome {
    Answered(PortResult<Secret>),
    /// The account changed meanwhile: the token would be someone else's.
    Obsolete,
}

impl Refresh {
    fn wait(&self) -> Outcome {
        let mut outcome = self.outcome.lock();
        loop {
            if let Some(outcome) = &*outcome {
                return outcome.clone();
            }
            self.done.wait(&mut outcome);
        }
    }

    fn finish(&self, outcome: Outcome) {
        *self.outcome.lock() = Some(outcome);
        self.done.notify_all();
    }
}

enum Next {
    Ready(PortResult<Secret>),
    Wait(Arc<Refresh>),
    Lead { refresh: Arc<Refresh>, grant: u64, client_id: String, token: Secret },
}

impl AccountTokens {
    pub fn new(ports: TokenPorts) -> Arc<Self> {
        let TokenPorts { identity, secrets, state, clock, events } = ports;
        let tracked = Tracked { session: Session::default(), announced: AccountState::SignedOut };
        let session = Sequencer::new(tracked);
        Arc::new(Self { identity, vault: Vault { secrets, state }, clock, events, session })
    }

    pub(super) fn state(&self) -> AccountState {
        self.session.read(|tracked| tracked.session.state())
    }

    pub(super) fn awaits_answer(&self) -> bool {
        self.session.read(|tracked| tracked.session.awaits_answer())
    }

    /// Changes the session, then runs `effects` and tells the new state if it differs, in order.
    pub(super) fn update<R>(&self, change: impl FnOnce(&mut Session, &mut Effects) -> R) -> R {
        self.session.update(|tracked, effects| {
            let result = change(&mut tracked.session, effects);
            let state = tracked.session.state();
            if state != tracked.announced {
                tracked.announced = state.clone();
                self.emit(effects, AppEvent::Account(state));
            }
            result
        })
    }

    /// Tells the state even if it did not change.
    pub(super) fn announce(&self) {
        self.session.update(|tracked, effects| {
            self.emit(effects, AppEvent::Account(tracked.announced.clone()));
        });
    }

    pub(super) fn emit(&self, effects: &mut Effects, event: AppEvent) {
        let events = Arc::clone(&self.events);
        effects.push(move || events(event));
    }

    /// Changes what is stored. A failure is reported: the user would find themselves signed out,
    /// or worse, still signed in.
    pub(super) fn store(
        &self,
        effects: &mut Effects,
        write: impl FnOnce(&Vault) -> PortResult<()> + Send + 'static,
    ) {
        let (vault, events) = (self.vault.clone(), Arc::clone(&self.events));
        effects.push(move || {
            if let Err(error) = write(&vault) {
                events(AppEvent::Notice(Notice::ActionFailed(error)));
            }
        });
    }

    fn next(&self) -> Next {
        let now = self.clock.monotonic();
        self.update(|session, _| {
            let Some(grant) = session.current() else {
                return Next::Ready(Err(PortError::Unauthorized));
            };
            if let Some(access) = &grant.access
                && now + MARGIN < access.until
            {
                return Next::Ready(Ok(access.token.clone()));
            }
            if let Some(refresh) = &grant.refreshing {
                return Next::Wait(Arc::clone(refresh));
            }
            let refresh = Arc::new(Refresh::default());
            grant.refreshing = Some(Arc::clone(&refresh));
            let (client_id, token) = (grant.client_id.clone(), grant.refresh.clone());
            Next::Lead { refresh, grant: grant.id, client_id, token }
        })
    }

    fn refresh(&self, grant: u64, client_id: String, token: &Secret) -> Outcome {
        let asked_at = self.clock.monotonic();
        let provider = self.identity.provider(&AuthorizationScope::Account { client_id });
        let answer = provider.refresh(token);
        self.update(|session, effects| {
            let is_current = session.current().is_some_and(|current| current.id == grant);
            let Some(known) = session.grant(grant) else { return Outcome::Obsolete };
            known.refreshing = None;
            let result = match answer {
                Ok(answer) => {
                    let token = answer.access.token;
                    let until = asked_at + answer.access.expires_in;
                    known.access = Some(Access { token: token.clone(), until });
                    if let Some(refresh) = answer.refresh {
                        known.refresh = refresh.clone();
                        if known.owner.is_some() {
                            self.store(effects, move |vault| vault.save_refresh(&refresh));
                        }
                    }
                    Ok(token)
                }
                Err(PortError::Unauthorized) => {
                    if session.revoke(grant) {
                        self.store(effects, Vault::delete_refresh);
                    }
                    Err(PortError::Unauthorized)
                }
                Err(error) => Err(error),
            };
            if is_current { Outcome::Answered(result) } else { Outcome::Obsolete }
        })
    }

    /// Whether some thread waits for the refresh in progress.
    #[cfg(test)]
    pub(super) fn has_waiters(&self) -> bool {
        self.update(|session, _| {
            let refreshing = session.current().and_then(|grant| grant.refreshing.as_ref());
            // The grant and the thread that refreshes hold one reference each.
            refreshing.is_some_and(|refresh| Arc::strong_count(refresh) > 2)
        })
    }
}

impl AccessTokens for AccountTokens {
    fn access_token(&self) -> PortResult<Secret> {
        loop {
            let outcome = match self.next() {
                Next::Ready(result) => return result,
                Next::Wait(refresh) => refresh.wait(),
                Next::Lead { refresh, grant, client_id, token } => {
                    let outcome = self.refresh(grant, client_id, &token);
                    refresh.finish(outcome.clone());
                    outcome
                }
            };
            if let Outcome::Answered(result) = outcome {
                return result;
            }
        }
    }

    fn reject(&self, token: &Secret) {
        self.update(|session, _| {
            if let Some(grant) = session.current() {
                grant.access.take_if(|access| access.token == *token);
            }
        });
    }
}
