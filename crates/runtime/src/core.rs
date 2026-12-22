use std::{
    fmt, io,
    path::PathBuf,
    sync::{Arc, OnceLock},
    thread::{self, JoinHandle},
};

use sillon_application::{
    EventSink,
    account::{Account, AccountPorts, AccountTokens, PreferencesStore, TokenPorts},
    library::{
        Browse, BrowsePorts, Home, HomePorts, Library, LibraryPorts, Pages, Playlists,
        PlaylistsPorts, Search, SearchPorts,
    },
    playback::{Player, PlayerPorts},
    ports::{
        ArtworkFiles, ArtworkSource, BrowserLauncher, Clock, EngineEventSink, Entropy, JobRunner,
        MediaSession, PlayerAppLauncher, PortError, PortResult, SecretStore, StateStore,
    },
};
use sillon_audio::{Engine, output::OutputDevice};
use sillon_presentation::{Controller, Post, UseCases, View};
use sillon_session::{AudioCache, LibrespotAdapter, LibrespotConfig};
use sillon_storage::Database;
use sillon_web_api::{ACCOUNTS_URL, API_URL, Accounts, ApiClient, IN_APP_CLIENT_ID};

use crate::{
    ArtworkCache, HttpsDownload, Inbox, Mailbox, Order, SystemClock, SystemEntropy, WorkerPool,
    host::{MEGABYTE, Machine},
};

const ARTWORK_BUDGET: u64 = 96 * MEGABYTE;
/// Pages are text: this is thousands of them.
const PAGE_BUDGET: u64 = 24 * MEGABYTE;
const JOBS_AT_ONCE: usize = 4;
const DOWNLOADS_AT_ONCE: usize = 4;
const DEVICE_KEY: &str = "device.id";

/// Creates the media controls of the system, given the artwork already on the device.
pub type MediaSessionFactory =
    Box<dyn FnOnce(Arc<dyn ArtworkFiles>) -> Arc<dyn MediaSession> + Send>;

/// What the device offers.
pub struct Platform {
    /// Private directory that is kept: library, queue and settings.
    pub files: PathBuf,
    /// Private directory that the system may empty.
    pub cache: PathBuf,
    pub secrets: Arc<dyn SecretStore>,
    pub browser: Arc<dyn BrowserLauncher>,
    pub player_app: Arc<dyn PlayerAppLauncher>,
    pub media_session: MediaSessionFactory,
    pub output: Box<dyn OutputDevice>,
    pub utc_offset_seconds: Arc<dyn Fn() -> i32 + Send + Sync>,
}

impl fmt::Debug for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Platform")
            .field("files", &self.files)
            .field("cache", &self.cache)
            .finish_non_exhaustive()
    }
}

/// Where the service answers.
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub api: String,
    pub accounts: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self { api: API_URL.into(), accounts: ACCOUNTS_URL.into() }
    }
}

/// The app without its window.
#[derive(Debug)]
pub struct Core {
    platform: Platform,
    endpoints: Endpoints,
    artwork: Arc<ArtworkCache>,
}

impl Core {
    /// Prepares what the window needs to exist. Everything slower waits for
    /// [`launch`](Self::launch).
    pub fn open(platform: Platform, endpoints: Endpoints) -> io::Result<Self> {
        choose_cryptography();
        let downloads = WorkerPool::new("artwork", DOWNLOADS_AT_ONCE, Order::NewestFirst)?;
        let artwork = ArtworkCache::open(
            platform.cache.join("artwork"),
            ARTWORK_BUDGET,
            Arc::new(HttpsDownload::new()),
            Arc::new(downloads),
        )?;
        Ok(Self { platform, endpoints, artwork: Arc::new(artwork) })
    }

    pub fn artwork(&self) -> Arc<dyn ArtworkSource> {
        self.artwork.clone()
    }

    /// Runs the app on its own thread until the returned value is dropped.
    pub fn launch(self, inbox: Inbox, view: Arc<dyn View>) -> io::Result<Running> {
        let mailbox = inbox.mailbox();
        let thread = thread::Builder::new().name("sillon-core".into()).spawn(move || match self
            .assemble(&inbox.mailbox(), view)
        {
            Ok(controller) => run(controller, &inbox),
            Err(error) => log::error!("Sillon cannot start: {error}"),
        })?;
        Ok(Running { mailbox, thread: Some(thread) })
    }

    fn assemble(self, mailbox: &Mailbox, view: Arc<dyn View>) -> PortResult<Controller> {
        let Platform { files, cache, secrets, browser, player_app, media_session, output, .. } =
            self.platform;
        let post: Post = {
            let mailbox = mailbox.clone();
            Arc::new(move |message| mailbox.send(message))
        };
        let events: EventSink = {
            let mailbox = mailbox.clone();
            Arc::new(move |event| mailbox.send(event))
        };
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let entropy: Arc<dyn Entropy> = Arc::new(SystemEntropy);
        let jobs: Arc<dyn JobRunner> =
            Arc::new(WorkerPool::new("jobs", JOBS_AT_ONCE, Order::OldestFirst).map_err(
                |error| PortError::Protocol(format!("no thread for the jobs: {}", error.kind())),
            )?);
        let database = open_database(&files)?;
        let state: Arc<dyn StateStore> = database.clone();
        let preferences = Arc::new(PreferencesStore::load(state.clone()));

        let tokens = AccountTokens::new(TokenPorts {
            identity: Arc::new(Accounts::new(self.endpoints.accounts)),
            secrets,
            state: state.clone(),
            clock: clock.clone(),
            events: events.clone(),
        });
        let api = Arc::new(ApiClient::new(self.endpoints.api, tokens.clone()));
        let audio_limit = u64::from(preferences.get().cache_limit_mb) * MEGABYTE;
        let audio = Arc::new(AudioCache::open(cache.join("audio"), audio_limit)?);
        let session = Arc::new(LibrespotAdapter::new(
            LibrespotConfig {
                client_id: IN_APP_CLIENT_ID.into(),
                device_id: device_id(&*state, &*entropy),
                audio_cache: audio.clone(),
            },
            clock.clone(),
        )?);

        let library = Library::new(LibraryPorts {
            remote: api.clone(),
            cache: database.clone(),
            clock: clock.clone(),
            jobs: jobs.clone(),
            events: events.clone(),
        });
        let pages = Pages::new(database, clock.clone());

        // The engine reports to the player, which drives the engine.
        let listener: Arc<OnceLock<Player>> = Arc::default();
        let engine_events: EngineEventSink = {
            let listener = listener.clone();
            Arc::new(move |event| {
                if let Some(player) = listener.get() {
                    player.on_engine_event(event);
                }
            })
        };
        let engine = Engine::start(session.clone(), output, engine_events).map_err(|error| {
            PortError::Protocol(format!("no thread for the sound: {}", error.kind()))
        })?;
        let engine = Arc::new(engine);
        let player = Player::new(PlayerPorts {
            clock: clock.clone(),
            entropy: entropy.clone(),
            jobs: jobs.clone(),
            engine: engine.clone(),
            remote: api.clone(),
            radio: session.clone(),
            store: state.clone(),
            media_session: media_session(self.artwork.clone()),
            launcher: player_app,
            events: events.clone(),
        });
        let _ = listener.set(player.clone());

        let host = Machine {
            utc_offset_seconds: self.platform.utc_offset_seconds,
            clock: clock.clone(),
            audio,
            artwork: self.artwork,
            pages: pages.clone(),
        };
        let cases = UseCases {
            account: Account::new(AccountPorts {
                tokens,
                redirects: mailbox.redirects(),
                browser: browser.clone(),
                native: session.clone(),
                remote: api.clone(),
                library: library.clone(),
                pages: pages.clone(),
                entropy,
                jobs: jobs.clone(),
            }),
            preferences,
            playlists: Playlists::new(PlaylistsPorts {
                editor: api.clone(),
                library: library.clone(),
                pages: pages.clone(),
                jobs: jobs.clone(),
                events,
            }),
            browse: Browse::new(BrowsePorts {
                catalog: api.clone(),
                insights: session.clone(),
                lyrics: session.clone(),
                hidden_playlists: Some(session.clone()),
                library: library.clone(),
                pages: pages.clone(),
                jobs: jobs.clone(),
            }),
            search: Search::new(SearchPorts {
                catalog: api.clone(),
                library: library.clone(),
                state: state.clone(),
                jobs: jobs.clone(),
            }),
            home: Home::new(HomePorts {
                history: api,
                library: library.clone(),
                pages,
                state,
                clock: clock.clone(),
                jobs,
            }),
            library,
            player,
            native: session,
            engine,
            browser,
            clock,
            host: Arc::new(host),
        };
        Ok(Controller::new(cases, view, post))
    }
}

/// Before the first request: `rustls` panics when nobody chose.
#[expect(deprecated, reason = "ring is the one librespot is built with")]
fn choose_cryptography() {
    // An error means that it was already chosen.
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Without a usable file, the app still works: it only forgets everything when it closes.
fn open_database(files: &std::path::Path) -> PortResult<Arc<Database>> {
    let database = Database::open(&files.join("sillon.db"), PAGE_BUDGET).or_else(|error| {
        log::error!("nothing will be kept: {error}");
        Database::in_memory(PAGE_BUDGET)
    })?;
    Ok(Arc::new(database))
}

/// Drawn at the first start. Says nothing about the phone nor its owner.
fn device_id(state: &dyn StateStore, entropy: &dyn Entropy) -> String {
    if let Some(known) = state.load(DEVICE_KEY).ok().flatten() {
        return known;
    }
    let mut bytes = [0; 20];
    entropy.fill(&mut bytes);
    let id = bytes.iter().fold(String::new(), |id, byte| id + &format!("{byte:02x}"));
    if let Err(error) = state.save(DEVICE_KEY, &id) {
        log::warn!("the name of this player will change at the next start: {error}");
    }
    id
}

fn run(mut controller: Controller, inbox: &Inbox) {
    controller.start();
    while let Some(message) = inbox.next(controller.next_wakeup()) {
        controller.handle(message);
    }
}

/// The app at work. Dropping it stops the music and waits for the core to end.
#[derive(Debug)]
pub struct Running {
    mailbox: Mailbox,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.mailbox.stop();
        if let Some(Err(_)) = self.thread.take().map(JoinHandle::join) {
            log::error!("the core stopped on a bug");
        }
    }
}

#[cfg(test)]
mod tests {
    use sillon_application::testing::{FixedEntropy, MemoryState};

    use super::*;

    #[test]
    fn the_player_keeps_the_same_random_name() {
        let state = MemoryState::default();
        let first = device_id(&state, &SystemEntropy);
        assert_eq!(first.len(), 40);
        assert_eq!(device_id(&state, &FixedEntropy::default()), first);
        assert_ne!(device_id(&MemoryState::default(), &SystemEntropy), first);
    }

    #[test]
    fn an_unusable_file_does_not_prevent_from_starting() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("file");
        std::fs::write(&file, "").unwrap();
        let database = open_database(&file).unwrap();
        database.save("key", "value").unwrap();
        assert_eq!(StateStore::load(&*database, "key").unwrap().as_deref(), Some("value"));
    }
}
