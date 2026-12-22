//! Behavior of the sign-in over a simulated authorization server, browser and account.

use std::{
    collections::HashSet,
    sync::{Arc, Barrier, OnceLock},
    thread,
    time::Duration,
};

use parking_lot::Mutex;
use sillon_domain::UserProfile;

use super::{Account, AccountPorts, AccountTokens, TokenPorts};
use crate::{
    AccountState, AppEvent, Notice,
    library::{Library, LibraryPorts, Pages, Search, SearchPorts},
    ports::{
        AccessTokens, AuthorizationScope, LibraryCache, NativeSession, PageCache, PortError,
        RemoteLibrary, Secret, StateStore,
    },
    testing::{
        FakeBrowser, FakeCatalog, FakeClock, FakeIdentity, FakeNativeSession, FakeRedirects,
        FakeRemoteLibrary, FixedEntropy, IdentityCall, LibraryCall, MemoryLibraryCache,
        MemoryPageCache, MemorySecrets, MemoryState, NativeCall, QueuedJobs, RecordedEvents,
        sample,
    },
};

#[derive(Default)]
struct Outside {
    clock: Arc<FakeClock>,
    entropy: Arc<FixedEntropy>,
    jobs: Arc<QueuedJobs>,
    events: RecordedEvents,
    identity: FakeIdentity,
    redirects: Arc<FakeRedirects>,
    browser: Arc<FakeBrowser>,
    secrets: Arc<MemorySecrets>,
    state: Arc<MemoryState>,
    native: Arc<FakeNativeSession>,
    remote: Arc<FakeRemoteLibrary>,
    cache: Arc<MemoryLibraryCache>,
    page_cache: Arc<MemoryPageCache>,
}

/// One run of the app over an [`Outside`] that outlives it.
struct World {
    outside: Outside,
    tokens: Arc<AccountTokens>,
    library: Arc<Library>,
    account: Arc<Account>,
}

impl World {
    fn new() -> Self {
        Self::start(Outside::default())
    }

    fn start(outside: Outside) -> Self {
        let events = outside.events.sink();
        let tokens = AccountTokens::new(TokenPorts {
            identity: Arc::new(outside.identity.clone()),
            secrets: outside.secrets.clone(),
            state: outside.state.clone(),
            clock: outside.clock.clone(),
            events: events.clone(),
        });
        outside.remote.require_tokens(tokens.clone());
        let library = Library::new(LibraryPorts {
            remote: outside.remote.clone(),
            cache: outside.cache.clone(),
            clock: outside.clock.clone(),
            jobs: outside.jobs.clone(),
            events,
        });
        let account = Account::new(AccountPorts {
            tokens: tokens.clone(),
            redirects: outside.redirects.clone(),
            browser: outside.browser.clone(),
            native: outside.native.clone(),
            remote: outside.remote.clone(),
            library: library.clone(),
            pages: Pages::new(outside.page_cache.clone(), outside.clock.clone()),
            entropy: outside.entropy.clone(),
            jobs: outside.jobs.clone(),
        });
        Self { outside, tokens, library, account }
    }

    /// The app is closed and opened again.
    fn restart(self) -> Self {
        self.outside.events.take();
        let world = Self::start(self.outside);
        world.account.restore();
        world
    }

    fn begin(&self) {
        self.account.begin(AuthorizationScope::Account { client_id: "client".into() });
    }

    /// The user accepts on the page the browser shows.
    fn approve(&self) -> bool {
        let redirect = self.outside.identity.approve(&self.outside.browser.current());
        self.outside.redirects.deliver(&redirect)
    }

    fn sign_in(&self) {
        self.begin();
        self.approve();
        self.outside.jobs.run_all();
    }

    fn signed_in() -> Self {
        let world = Self::new();
        world.sign_in();
        world.outside.events.take();
        world
    }

    fn enable_in_app(&self) {
        self.account.begin(AuthorizationScope::InAppPlayback);
        self.approve();
        self.outside.jobs.run_all();
    }

    /// Account states and notices sent since the last call.
    fn news(&self) -> Vec<AppEvent> {
        let mut events = self.outside.events.take();
        events.retain(|event| !matches!(event, AppEvent::LibraryChanged(_)));
        events
    }

    fn token(&self) -> Result<String, PortError> {
        self.tokens.access_token().map(|token| token.expose().to_owned())
    }

    fn refreshes(&self) -> usize {
        self.outside.identity.script.calls(IdentityCall::Refresh)
    }

    fn remember_something(&self) {
        self.outside.cache.put_track(&sample::track("a")).unwrap();
        self.outside.page_cache.put("page", "text", 0).unwrap();
    }

    fn remembers(&self) -> bool {
        !self.outside.cache.is_empty() && !self.outside.page_cache.keys().is_empty()
    }
}

fn signed_in_as(profile: UserProfile) -> AppEvent {
    AppEvent::Account(AccountState::SignedIn(profile))
}

fn failed(error: PortError) -> AppEvent {
    AppEvent::Notice(Notice::ActionFailed(error))
}

fn other_user() -> UserProfile {
    UserProfile { id: "bo".into(), name: "Bo".into(), ..sample::user() }
}

const AUTHORIZING: AppEvent = AppEvent::Account(AccountState::Authorizing);
const SIGNED_OUT: AppEvent = AppEvent::Account(AccountState::SignedOut);

fn parameter(url: &str, name: &str) -> String {
    let query = url.split_once('?').unwrap().1;
    let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    pairs.find(|(key, _)| *key == name).unwrap().1.to_owned()
}

// --- Signing in --------------------------------------------------------------------------------

#[test]
fn signing_in_goes_through_the_browser_and_ends_with_the_profile() {
    let world = World::new();
    assert_eq!(world.account.state(), AccountState::SignedOut);
    world.begin();
    assert_eq!(world.account.state(), AccountState::Authorizing);
    assert!(world.approve());
    world.outside.jobs.run_all();
    assert_eq!(world.news(), [AUTHORIZING, signed_in_as(sample::user())]);
    assert_eq!(world.account.state(), AccountState::SignedIn(sample::user()));
    assert_eq!(world.account.client_id().as_deref(), Some("client"));
    assert_eq!(world.token().unwrap(), "access-2");
}

#[test]
fn a_client_id_pasted_with_spaces_is_accepted() {
    let world = World::new();
    world.account.begin(AuthorizationScope::Account { client_id: " client\n".into() });
    world.approve();
    world.outside.jobs.run_all();
    assert_eq!(world.account.client_id().as_deref(), Some("client"));
}

#[test]
fn every_attempt_uses_new_random_values_from_the_pkce_alphabet() {
    let entropy = FixedEntropy::default();
    let mut seen = HashSet::new();
    for length in [32, 64, 32, 64] {
        let text = super::sign_in::random_text(&entropy, length);
        let text = text.expose();
        assert_eq!(text.len(), length);
        assert!(text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b)), "{text}");
        assert!(seen.insert(text.to_owned()));
    }
    let world = World::new();
    world.begin();
    world.begin();
    let opened = world.outside.browser.opened();
    assert_ne!(parameter(&opened[0], "state"), parameter(&opened[1], "state"));
    assert_ne!(parameter(&opened[0], "challenge"), parameter(&opened[1], "challenge"));
}

#[test]
fn refusing_in_the_browser_goes_back_without_a_message() {
    let world = World::new();
    world.begin();
    let refusal = world.outside.identity.deny(&world.outside.browser.current());
    world.outside.redirects.deliver(&refusal);
    world.outside.jobs.run_all();
    assert_eq!(world.news(), [AUTHORIZING, SIGNED_OUT]);
    assert!(world.outside.secrets.is_empty());
}

#[test]
fn an_answer_is_awaited_until_the_browser_brings_one() {
    let world = World::new();
    assert!(!world.account.awaits_answer(), "nothing was asked");
    world.begin();
    assert!(world.account.awaits_answer());
    world.outside.redirects.deliver("sillon://callback?code=evil&state=guess");
    world.outside.jobs.run_all();
    assert!(world.account.awaits_answer(), "that one answers something else");

    // From its arrival to the profile, there is nothing to ask again.
    let account = world.account.clone();
    world.outside.remote.script.during(LibraryCall::Profile, move || {
        assert!(!account.awaits_answer());
    });
    world.approve();
    assert!(!world.account.awaits_answer());
    world.outside.jobs.run_all();
    assert_eq!(world.account.state(), AccountState::SignedIn(sample::user()));
    assert!(!world.account.awaits_answer());
}

#[test]
fn an_error_of_the_authorization_server_is_reported() {
    let world = World::new();
    world.begin();
    let state = parameter(&world.outside.browser.current(), "state");
    world.outside.redirects.deliver(&format!("sillon://callback?error=server_error&state={state}"));
    world.outside.jobs.run_all();
    let error = PortError::Protocol("authorization refused: server_error".into());
    assert_eq!(world.news(), [AUTHORIZING, SIGNED_OUT, failed(error)]);
}

#[test]
fn redirects_nobody_asked_for_are_ignored_and_the_wait_goes_on() {
    let world = World::new();
    world.begin();
    let good = world.outside.identity.approve(&world.outside.browser.current());
    let state = parameter(&good, "state");
    for forged in [
        "sillon://callback?code=evil&state=guess".to_owned(),
        format!("sillon://callback?code=evil&state={}", &state[1..]),
        format!("sillon://callback?code=evil&state={state}x"),
        "sillon://callback?code=evil".to_owned(),
        "sillon://callback?error=access_denied".to_owned(),
        format!("sillon://callback?state={state}"),
        "sillon://callback".to_owned(),
        String::new(),
    ] {
        assert!(world.outside.redirects.deliver(&forged), "{forged}");
        world.outside.jobs.run_all();
        assert_eq!(world.account.state(), AccountState::Authorizing, "{forged}");
    }
    assert!(world.outside.redirects.deliver(&good));
    world.outside.jobs.run_all();
    assert_eq!(world.account.state(), AccountState::SignedIn(sample::user()));
}

#[test]
fn a_redirect_cannot_be_replayed() {
    let world = World::new();
    world.begin();
    let redirect = world.outside.identity.approve(&world.outside.browser.current());
    world.outside.redirects.deliver(&redirect);
    world.outside.jobs.run_all();
    world.news();
    assert!(!world.outside.redirects.deliver(&redirect), "nobody listens any more");

    world.begin();
    world.outside.redirects.deliver(&redirect);
    world.outside.jobs.run_all();
    assert_eq!(world.news(), [AUTHORIZING], "the old redirect does not answer the new attempt");
}

#[test]
fn values_of_the_redirect_are_decoded() {
    let world = World::new();
    world.begin();
    let good = world.outside.identity.approve(&world.outside.browser.current());
    world.outside.redirects.deliver(&(good.replace("code-", "code%2D") + "#_=_"));
    world.outside.jobs.run_all();
    assert_eq!(world.account.state(), AccountState::SignedIn(sample::user()));
}

#[test]
fn a_failure_at_any_step_goes_back_and_leaves_nothing_behind() {
    type Break = fn(&Outside);
    let steps: [(&str, Break); 4] = [
        ("listen", |outside| outside.redirects.fail_with(Some(PortError::Offline))),
        ("browser", |outside| outside.browser.fail_with(Some(PortError::Offline))),
        ("exchange", |outside| {
            outside.identity.script.fail(IdentityCall::Exchange, PortError::Offline);
        }),
        ("profile", |outside| {
            outside.remote.script.fail(LibraryCall::Profile, PortError::Offline);
        }),
    ];
    for (step, break_it) in steps {
        let world = World::new();
        break_it(&world.outside);
        world.sign_in();
        assert_eq!(world.news(), [AUTHORIZING, SIGNED_OUT, failed(PortError::Offline)], "{step}");
        assert!(world.outside.secrets.is_empty(), "{step}");
        assert_eq!(world.token(), Err(PortError::Unauthorized), "{step}");
        assert!(!world.outside.redirects.is_waiting(), "{step}");
    }
}

#[test]
fn a_failed_attempt_keeps_the_account_already_signed_in() {
    let world = World::signed_in();
    world.outside.remote.script.fail_once(LibraryCall::Profile, PortError::PremiumRequired);
    world.sign_in();
    assert_eq!(
        world.news(),
        [AUTHORIZING, signed_in_as(sample::user()), failed(PortError::PremiumRequired)]
    );
    assert_eq!(world.token().unwrap(), "access-2");
}

#[test]
fn tokens_revoked_before_the_profile_is_known_do_not_touch_the_previous_account() {
    let world = World::signed_in();
    world.outside.identity.set_lifetime(Duration::ZERO);
    world.outside.identity.script.fail_once(IdentityCall::Refresh, PortError::Unauthorized);
    world.sign_in();
    assert_eq!(
        world.news(),
        [AUTHORIZING, signed_in_as(sample::user()), failed(PortError::Unauthorized)]
    );
    assert_eq!(world.token().unwrap(), "access-2");
    assert_eq!(world.restart().account.state(), AccountState::SignedIn(sample::user()));
}

#[test]
fn cancelling_goes_back_at_any_time() {
    let world = World::new();
    world.begin();
    let redirect = world.outside.identity.approve(&world.outside.browser.current());
    world.account.cancel();
    assert_eq!(world.news(), [AUTHORIZING, SIGNED_OUT]);
    assert!(!world.outside.redirects.deliver(&redirect));

    let account = world.account.clone();
    world.outside.identity.script.during(IdentityCall::Exchange, move || account.cancel());
    world.sign_in();
    assert_eq!(world.news(), [AUTHORIZING, SIGNED_OUT]);

    let account = world.account.clone();
    world.outside.remote.script.during(LibraryCall::Profile, move || account.cancel());
    world.sign_in();
    assert_eq!(world.news(), [AUTHORIZING, SIGNED_OUT]);
    assert!(world.outside.secrets.is_empty());
    assert_eq!(world.token(), Err(PortError::Unauthorized));
}

#[test]
fn a_new_attempt_replaces_the_previous_one_even_during_its_exchange() {
    let world = World::new();
    let account = world.account.clone();
    world.outside.remote.script.during(LibraryCall::Profile, move || {
        account.begin(AuthorizationScope::Account { client_id: "second".into() });
    });
    world.sign_in();
    assert_eq!(world.news(), [AUTHORIZING]);
    world.approve();
    world.outside.jobs.run_all();
    assert_eq!(world.news(), [signed_in_as(sample::user())]);
    assert_eq!(world.account.client_id().as_deref(), Some("second"));
}

// --- Access tokens -----------------------------------------------------------------------------

#[test]
fn a_token_is_reused_until_a_minute_before_it_expires() {
    let world = World::signed_in();
    let first = world.token().unwrap();
    world.outside.clock.advance(Duration::from_secs(59 * 60 - 1));
    assert_eq!(world.token().unwrap(), first);
    world.outside.clock.advance(Duration::from_secs(1));
    let second = world.token().unwrap();
    assert_ne!(second, first);
    assert_eq!(world.token().unwrap(), second);
    assert_eq!(world.refreshes(), 1);
}

#[test]
fn a_rejected_token_is_never_handed_out_again() {
    let world = World::signed_in();
    let first = world.token().unwrap();
    world.tokens.reject(&Secret::new("another one"));
    assert_eq!(world.token().unwrap(), first);
    world.tokens.reject(&Secret::new(first.clone()));
    assert_ne!(world.token().unwrap(), first);
}

#[test]
fn many_threads_share_one_refresh() {
    const THREADS: usize = 8;
    let world = World::signed_in();
    world.outside.clock.advance(Duration::from_hours(2));
    let ready = Arc::new(Barrier::new(THREADS));
    let results: Vec<_> = thread::scope(|scope| {
        let handles: Vec<_> = (0..THREADS)
            .map(|_| {
                scope.spawn(|| {
                    ready.wait();
                    world.token()
                })
            })
            .collect();
        handles.into_iter().map(|handle| handle.join().unwrap()).collect()
    });
    assert_eq!(world.refreshes(), 1);
    assert!(results.iter().all(|token| *token == results[0] && token.is_ok()), "{results:?}");
}

#[test]
fn threads_waiting_for_a_refresh_get_its_failure_instead_of_trying_again() {
    let world = World::signed_in();
    world.outside.clock.advance(Duration::from_hours(2));
    world.outside.identity.script.fail(IdentityCall::Refresh, PortError::Offline);
    let (tokens, asking) = (world.tokens.clone(), Arc::new(Barrier::new(2)));
    let (sender, receiver) = std::sync::mpsc::channel();
    let started = asking.clone();
    world.outside.identity.script.during(IdentityCall::Refresh, move || {
        let waiting = tokens.clone();
        let waiter = thread::spawn(move || {
            started.wait();
            waiting.access_token()
        });
        asking.wait();
        while !tokens.has_waiters() {
            thread::yield_now();
        }
        sender.send(waiter).unwrap();
    });
    assert_eq!(world.token(), Err(PortError::Offline));
    let waiter = receiver.recv().unwrap();
    assert_eq!(waiter.join().unwrap(), Err(PortError::Offline));
    assert_eq!(world.refreshes(), 1);
}

#[test]
fn being_offline_does_not_sign_out() {
    let world = World::signed_in();
    world.outside.clock.advance(Duration::from_hours(2));
    world.outside.identity.script.fail(IdentityCall::Refresh, PortError::Offline);
    assert_eq!(world.token(), Err(PortError::Offline));
    assert_eq!(world.news(), []);
    world.outside.identity.script.recover();
    assert!(world.token().is_ok());
}

#[test]
fn a_rotated_refresh_token_is_stored_for_the_next_start() {
    let world = World::signed_in();
    world.outside.identity.rotate_refresh_tokens();
    world.outside.clock.advance(Duration::from_hours(2));
    world.token().unwrap();
    let world = world.restart();
    assert!(world.token().is_ok(), "the first refresh token is dead by now");
}

#[test]
fn a_revoked_authorization_signs_out_but_keeps_the_library() {
    let world = World::signed_in();
    world.remember_something();
    world.outside.identity.revoke();
    world.outside.clock.advance(Duration::from_hours(2));
    assert_eq!(world.token(), Err(PortError::Unauthorized));
    assert_eq!(world.news(), [SIGNED_OUT]);
    assert!(world.outside.secrets.is_empty());
    assert!(world.remembers());
    assert_eq!(world.token(), Err(PortError::Unauthorized));
    assert_eq!(world.refreshes(), 1, "a dead refresh token is not tried again");

    world.sign_in();
    assert!(world.remembers(), "it is still the same account");
}

#[test]
fn another_account_finds_nothing_of_the_previous_one() {
    let world = World::signed_in();
    world.enable_in_app();
    world.remember_something();
    world.outside.identity.revoke();
    world.outside.clock.advance(Duration::from_hours(2));
    world.token().unwrap_err();
    world.outside.remote.set_profile(other_user());
    world.sign_in();
    assert_eq!(world.account.state(), AccountState::SignedIn(other_user()));
    assert!(world.outside.cache.is_empty());
    assert!(world.outside.page_cache.keys().is_empty());
    assert!(!world.outside.native.is_connected());
    assert!(!world.account.connect_in_app());
    let restarted = world.restart();
    assert_eq!(restarted.account.state(), AccountState::SignedIn(other_user()));
}

#[test]
fn listeners_can_call_the_account_back() {
    let outside = Outside::default();
    let slot = Arc::new(OnceLock::<Arc<AccountTokens>>::new());
    let (listener, seen) = (Arc::clone(&slot), Arc::new(Mutex::new(Vec::new())));
    let record = Arc::clone(&seen);
    let tokens = AccountTokens::new(TokenPorts {
        identity: Arc::new(outside.identity.clone()),
        secrets: outside.secrets.clone(),
        state: outside.state.clone(),
        clock: outside.clock.clone(),
        events: Arc::new(move |_| record.lock().push(listener.get().unwrap().access_token())),
    });
    slot.set(tokens.clone()).unwrap();
    tokens.update(|session, _| {
        session.restore("client".into(), Secret::new("dead"), sample::user());
    });
    // Signed in, then out again because the token asked by the first listener is dead.
    let refused = || Err(PortError::Unauthorized);
    assert_eq!(*seen.lock(), [refused(), refused()]);
}

// --- Starting and signing out ------------------------------------------------------------------

#[test]
fn the_session_is_restored_without_network() {
    let world = World::signed_in();
    world.outside.identity.script.fail(IdentityCall::Refresh, PortError::Offline);
    world.outside.remote.script.fail(LibraryCall::Profile, PortError::Offline);
    let world = world.restart();
    assert_eq!(world.account.state(), AccountState::SignedIn(sample::user()));
    assert_eq!(world.news(), [signed_in_as(sample::user())]);
    assert_eq!(world.account.client_id().as_deref(), Some("client"));
    assert!(!world.outside.jobs.run_one());
    world.outside.identity.script.recover();
    assert!(world.token().is_ok());
}

#[test]
fn a_first_start_or_a_damaged_store_is_signed_out() {
    let world = World::new().restart();
    assert_eq!(world.news(), [SIGNED_OUT]);

    let world = World::signed_in();
    world.outside.secrets.fail_with(Some(PortError::Storage("keystore".into())));
    let world = world.restart();
    assert_eq!(world.news(), [SIGNED_OUT]);
}

#[test]
fn signing_out_erases_everything_but_the_client_id() {
    let world = World::signed_in();
    world.enable_in_app();
    world.remember_something();
    let search = Search::new(SearchPorts {
        catalog: Arc::new(FakeCatalog::default()),
        library: world.library.clone(),
        state: world.outside.state.clone(),
        jobs: world.outside.jobs.clone(),
    });
    search.remember("something private");
    world.outside.state.save("settings", "kept").unwrap();
    world.news();

    world.account.sign_out();
    assert_eq!(world.news(), [SIGNED_OUT]);
    assert!(world.outside.secrets.is_empty());
    assert!(world.outside.cache.is_empty());
    assert!(world.outside.page_cache.keys().is_empty());
    assert!(!world.outside.native.is_connected());
    assert_eq!(world.outside.state.keys(), ["account.client-id", "settings"]);
    assert_eq!(world.token(), Err(PortError::Unauthorized));
    assert_eq!(world.restart().account.state(), AccountState::SignedOut);
}

#[test]
fn a_secret_that_cannot_be_erased_is_reported() {
    let world = World::signed_in();
    let broken = PortError::Storage("keystore".into());
    world.outside.secrets.fail_with(Some(broken.clone()));
    world.account.sign_out();
    assert_eq!(world.news(), [failed(broken), SIGNED_OUT]);
}

#[test]
fn signing_out_during_a_refresh_keeps_nothing_of_it() {
    let world = World::signed_in();
    world.outside.identity.rotate_refresh_tokens();
    world.outside.clock.advance(Duration::from_hours(2));
    let account = world.account.clone();
    world.outside.identity.script.during(IdentityCall::Refresh, move || account.sign_out());
    assert_eq!(world.token(), Err(PortError::Unauthorized));
    assert!(world.outside.secrets.is_empty());
}

#[test]
fn signing_out_during_a_sign_in_wins() {
    let world = World::new();
    let account = world.account.clone();
    world.outside.remote.script.during(LibraryCall::Profile, move || account.sign_out());
    world.sign_in();
    assert_eq!(world.account.state(), AccountState::SignedOut);
    assert!(world.outside.secrets.is_empty());
}

#[test]
fn the_grant_set_aside_survives_a_rotation_during_a_failed_attempt() {
    let world = World::signed_in();
    world.outside.identity.rotate_refresh_tokens();
    world.outside.clock.advance(Duration::from_hours(2));
    // The answer to a refresh arrives while another authorization is being tried.
    let (account, outside) = (world.account.clone(), &world.outside);
    let (jobs, identity) = (outside.jobs.clone(), outside.identity.clone());
    let (browser, redirects) = (outside.browser.clone(), outside.redirects.clone());
    outside.remote.script.fail_once(LibraryCall::Profile, PortError::Offline);
    outside.identity.script.during(IdentityCall::Refresh, move || {
        account.begin(AuthorizationScope::Account { client_id: "second".into() });
        redirects.deliver(&identity.approve(&browser.current()));
        jobs.run_all();
    });
    world.token().unwrap();
    world.outside.clock.advance(Duration::from_hours(2));
    assert!(world.token().is_ok());
    assert_eq!(world.account.state(), AccountState::SignedIn(sample::user()));
    assert!(world.restart().token().is_ok());
}

// --- In-app playback ---------------------------------------------------------------------------

#[test]
fn authorizing_in_app_playback_connects_and_keeps_the_credentials() {
    let world = World::signed_in();
    world.enable_in_app();
    assert!(world.outside.native.is_connected());
    assert!(world.outside.secrets.holds("native-1"));
    // The state did not change, but whoever plays music has something to look at.
    assert_eq!(world.news(), [signed_in_as(sample::user())]);
    assert_eq!(world.token().unwrap(), "access-2", "the library keeps its own token");
}

#[test]
fn an_authorization_given_in_the_browser_waits_for_the_app_to_be_back_in_front() {
    let world = World::signed_in();
    let exchanges = world.outside.identity.script.calls(IdentityCall::Exchange);
    world.account.begin(AuthorizationScope::InAppPlayback);
    world.account.set_foreground(false);
    world.approve();
    world.outside.jobs.run_all();
    assert_eq!(world.outside.identity.script.calls(IdentityCall::Exchange), exchanges);

    world.account.set_foreground(true);
    world.outside.jobs.run_all();
    assert!(world.outside.native.is_connected());
    world.account.set_foreground(true);
    assert!(!world.outside.jobs.run_one(), "a code is used once");
}

#[test]
fn in_app_playback_with_another_account_does_not_go_unnoticed() {
    let world = World::signed_in();
    world.outside.native.set_user(other_user().id);
    world.enable_in_app();
    assert!(world.news().contains(&AppEvent::Notice(Notice::InAppAccountDiffers)));
}

#[test]
fn a_refused_in_app_authorization_changes_nothing_else() {
    let world = World::signed_in();
    world.outside.native.script.fail(NativeCall::ConnectWithToken, PortError::PremiumRequired);
    world.enable_in_app();
    assert_eq!(world.news(), [failed(PortError::PremiumRequired)]);
    assert!(!world.outside.secrets.holds("native-1"));
    assert_eq!(world.account.state(), AccountState::SignedIn(sample::user()));
}

#[test]
fn in_app_playback_reconnects_after_a_restart_with_the_stored_credentials() {
    let world = World::signed_in();
    world.enable_in_app();
    world.outside.native.disconnect();
    let world = world.restart();
    world.news();
    assert!(world.account.connect_in_app());
    world.outside.jobs.run_all();
    assert!(world.outside.native.is_connected());
    assert_eq!(world.news(), [signed_in_as(sample::user())]);
}

#[test]
fn in_app_playback_needs_an_authorization_first() {
    let world = World::signed_in();
    assert!(!world.account.connect_in_app());
    assert!(!world.outside.jobs.run_one());
}

#[test]
fn revoked_in_app_credentials_are_forgotten_and_reported() {
    let world = World::signed_in();
    world.enable_in_app();
    world.outside.native.revoke();
    world.news();
    world.account.connect_in_app();
    world.outside.jobs.run_all();
    let news = [signed_in_as(sample::user()), failed(PortError::Unauthorized)];
    assert_eq!(world.news(), news);
    assert!(!world.outside.native.is_available());
    assert!(!world.account.connect_in_app(), "the user has to authorize again");
}

#[test]
fn in_app_credentials_survive_a_missing_network() {
    let world = World::signed_in();
    world.enable_in_app();
    world.outside.native.disconnect();
    world.outside.native.script.fail(NativeCall::Connect, PortError::Offline);
    world.news();
    world.account.connect_in_app();
    world.outside.jobs.run_all();
    assert_eq!(world.news(), []);
    assert!(world.account.connect_in_app());
}

#[test]
fn signing_out_before_in_app_playback_connects_leaves_it_disconnected() {
    let world = World::signed_in();
    world.account.begin(AuthorizationScope::InAppPlayback);
    let account = world.account.clone();
    world.outside.identity.script.during(IdentityCall::Exchange, move || account.sign_out());
    world.approve();
    world.outside.jobs.run_all();
    assert!(!world.outside.native.is_connected());
    assert!(world.outside.secrets.is_empty());

    let world = World::signed_in();
    world.enable_in_app();
    world.outside.native.disconnect();
    let account = world.account.clone();
    let sign_out = move || account.sign_out();
    world.outside.native.script.before(NativeCall::Connect, sign_out);
    world.account.connect_in_app();
    world.outside.jobs.run_all();
    assert!(!world.outside.native.is_connected());
}

#[test]
fn nothing_printed_reveals_a_secret() {
    let world = World::signed_in();
    let text = format!("{:?} {:?} {:?}", world.account, world.tokens, world.outside.secrets);
    for secret in ["access-2", "refresh-2", "code-1"] {
        assert!(!text.contains(secret), "{text}");
    }
}

#[test]
fn requests_use_the_token_of_the_signed_in_account() {
    let world = World::new();
    assert_eq!(world.outside.remote.liked_tracks(None), Err(PortError::Unauthorized));
    world.sign_in();
    assert!(world.outside.remote.liked_tracks(None).is_ok());
}
