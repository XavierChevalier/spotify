use std::{sync::Arc, time::Duration};

use sillon_domain::UserProfile;

use super::{redirect::same_secret, tokens::Refresh};
use crate::{
    AccountState,
    ports::{AuthorizationScope, Secret},
};

/// An authorization in progress, from the browser to the profile.
struct Attempt {
    id: u64,
    scope: AuthorizationScope,
    /// Taken by the redirect that answers it, so that none is accepted twice.
    challenge: Option<Challenge>,
    /// Something came back from the browser, and nothing says yet that it was not the answer.
    answered: bool,
}

/// Single-use values that tie a redirect to the attempt it answers.
#[derive(Clone)]
pub(super) struct Challenge {
    pub state: Secret,
    pub verifier: Secret,
}

pub(super) struct Access {
    pub token: Secret,
    /// Monotonic time at which it expires.
    pub until: Duration,
}

/// The right to act for an account.
pub(super) struct Grant {
    pub id: u64,
    pub client_id: String,
    pub refresh: Secret,
    pub access: Option<Access>,
    /// Shared by every thread that needs a token meanwhile.
    pub refreshing: Option<Arc<Refresh>>,
    /// Known once the profile was read: before that the sign-in is not complete.
    pub owner: Option<UserProfile>,
}

/// What to do with a redirect.
pub(super) enum Verdict {
    /// It answers the current attempt.
    Expected { scope: AuthorizationScope, verifier: Secret },
    /// Forged, or left over from an earlier attempt: keep waiting for the right one.
    Unexpected { scope: AuthorizationScope },
    /// Nobody waits for it any more.
    Late,
}

/// Who is signed in, and who is trying to. Pure state: nothing here calls a port.
#[derive(Default)]
pub(super) struct Session {
    last_id: u64,
    attempt: Option<Attempt>,
    /// Answers the requests for tokens, also while its owner is still unknown.
    current: Option<Grant>,
    /// The signed-in account, while another authorization is being tried.
    set_aside: Option<Grant>,
}

impl Session {
    pub fn state(&self) -> AccountState {
        let attempt = self.attempt.as_ref().map(|attempt| &attempt.scope);
        if matches!(attempt, Some(AuthorizationScope::Account { .. })) {
            return AccountState::Authorizing;
        }
        let owner =
            self.set_aside.as_ref().or(self.current.as_ref()).and_then(|it| it.owner.clone());
        owner.map_or(AccountState::SignedOut, AccountState::SignedIn)
    }

    fn next_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    /// Whether an attempt waits for the browser, which has brought nothing back yet.
    pub fn awaits_answer(&self) -> bool {
        self.attempt.as_ref().is_some_and(|attempt| !attempt.answered)
    }

    // --- Attempts --------------------------------------------------------------------------

    /// Starts an attempt in place of the current one, if any.
    pub fn begin(&mut self, scope: AuthorizationScope, challenge: Challenge) -> u64 {
        self.cancel();
        let id = self.next_id();
        self.attempt = Some(Attempt { id, scope, challenge: Some(challenge), answered: false });
        id
    }

    /// Ends the current attempt and goes back to what was before it.
    pub fn cancel(&mut self) -> bool {
        self.withdraw();
        self.attempt.take().is_some()
    }

    /// Same as [`cancel`](Self::cancel), for this attempt only.
    pub fn abandon(&mut self, attempt: u64) -> bool {
        self.is_current(attempt) && self.cancel()
    }

    /// Ends a successful attempt.
    pub fn complete(&mut self, attempt: u64) -> bool {
        self.is_current(attempt) && self.attempt.take().is_some()
    }

    fn is_current(&self, attempt: u64) -> bool {
        self.attempt.as_ref().is_some_and(|current| current.id == attempt)
    }

    /// Takes note that a redirect came for `attempt`. [`check`](Self::check) comes later.
    pub fn hear(&mut self, attempt: u64) {
        if let Some(current) = self.attempt.as_mut().filter(|current| current.id == attempt) {
            current.answered = true;
        }
    }

    /// Checks the `state` of a redirect received for `attempt`.
    pub fn check(&mut self, attempt: u64, state: Option<&Secret>) -> Verdict {
        let Some(current) = self.attempt.as_mut().filter(|current| current.id == attempt) else {
            return Verdict::Late;
        };
        let scope = current.scope.clone();
        let right = |challenge: &mut Challenge| {
            state.is_some_and(|state| same_secret(&challenge.state, state))
        };
        match current.challenge.take_if(right) {
            Some(Challenge { verifier, .. }) => Verdict::Expected { scope, verifier },
            None if current.challenge.is_some() => {
                current.answered = false;
                Verdict::Unexpected { scope }
            }
            None => Verdict::Late,
        }
    }

    // --- Grants ----------------------------------------------------------------------------

    /// Opens a session that was complete when it was stored.
    pub fn restore(&mut self, client_id: String, refresh: Secret, owner: UserProfile) {
        let id = self.next_id();
        let owner = Some(owner);
        self.current =
            Some(Grant { id, client_id, refresh, access: None, refreshing: None, owner });
    }

    /// Uses the tokens obtained by `attempt`, for as long as it lasts.
    pub fn try_grant(
        &mut self,
        attempt: u64,
        client_id: String,
        refresh: Secret,
        access: Access,
    ) -> bool {
        if !self.is_current(attempt) {
            return false;
        }
        let id = self.next_id();
        let access = Some(access);
        let grant = Grant { id, client_id, refresh, access, refreshing: None, owner: None };
        self.set_aside = self.current.replace(grant);
        true
    }

    /// The tokens of `attempt` belong to `owner`, who is now signed in.
    pub fn confirm(&mut self, attempt: u64, owner: UserProfile) -> Option<&Grant> {
        let trial = self.current.as_mut().filter(|grant| grant.owner.is_none())?;
        if self.attempt.as_ref()?.id != attempt {
            return None;
        }
        trial.owner = Some(owner);
        self.attempt = None;
        self.set_aside = None;
        self.current.as_ref()
    }

    /// Drops a grant that is still being tried.
    fn withdraw(&mut self) {
        if self.current.as_ref().is_some_and(|grant| grant.owner.is_none()) {
            self.current = self.set_aside.take();
        }
    }

    pub const fn current(&mut self) -> Option<&mut Grant> {
        self.current.as_mut()
    }

    pub fn grant(&mut self, id: u64) -> Option<&mut Grant> {
        self.current.iter_mut().chain(&mut self.set_aside).find(|grant| grant.id == id)
    }

    /// The service does not honor this grant any more. Tells whether it was a stored one.
    pub fn revoke(&mut self, id: u64) -> bool {
        let known = self.grant(id).is_some_and(|grant| grant.owner.is_some());
        if self.set_aside.as_ref().is_some_and(|grant| grant.id == id) {
            self.set_aside = None;
        } else if self.current.as_ref().is_some_and(|grant| grant.id == id) {
            self.current = self.set_aside.take();
        }
        known
    }

    pub fn sign_out(&mut self) {
        self.attempt = None;
        self.current = None;
        self.set_aside = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::sample;

    fn begin(session: &mut Session, client_id: &str) -> u64 {
        let scope = AuthorizationScope::Account { client_id: client_id.into() };
        let secret = || Secret::new(client_id);
        session.begin(scope, Challenge { state: secret(), verifier: secret() })
    }

    fn try_grant(session: &mut Session, attempt: u64, client_id: &str) -> bool {
        let token = Secret::new(client_id);
        let access = Access { token: token.clone(), until: Duration::MAX };
        session.try_grant(attempt, client_id.into(), token, access)
    }

    #[test]
    fn the_profile_of_an_attempt_never_names_the_tokens_of_another() {
        let mut session = Session::default();
        let first = begin(&mut session, "first");
        assert!(try_grant(&mut session, first, "first"));
        let second = begin(&mut session, "second");
        assert!(!try_grant(&mut session, first, "first"));
        assert!(try_grant(&mut session, second, "second"));
        assert!(session.confirm(first, sample::user()).is_none());
        let grant = session.confirm(second, sample::user()).unwrap();
        assert_eq!(grant.client_id, "second");
        assert_eq!(session.state(), AccountState::SignedIn(sample::user()));
    }

    #[test]
    fn a_redirect_is_accepted_once() {
        let mut session = Session::default();
        let attempt = begin(&mut session, "one");
        let state = Secret::new("one");
        assert!(matches!(session.check(attempt, None), Verdict::Unexpected { .. }));
        assert!(matches!(session.check(attempt, Some(&state)), Verdict::Expected { .. }));
        assert!(matches!(session.check(attempt, Some(&state)), Verdict::Late));
        assert!(matches!(session.check(attempt + 1, Some(&state)), Verdict::Late));
    }
}
