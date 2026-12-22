use std::{fmt, sync::Arc};

use librespot_core::SpotifyId;
use sillon_application::library::HiddenPlaylists;
use sillon_application::ports::{
    ArtistInsights, AudioQuality, Clock, LyricsProvider, NativeLogin, NativeSession, PortError,
    PortResult, RadioProvider, Secret, TrackStream, TrackStreams,
};
use sillon_domain::{Artist, ArtistId, Lyrics, MediaUri, PlaylistId, Track, TrackId};

use crate::{
    AudioCache, audio, discovery,
    error::CallError,
    keeper::{Connector, SessionKeeper},
    live::LiveConnector,
    lyrics,
    service::Service,
};

#[derive(Clone, Debug)]
pub struct LibrespotConfig {
    /// The client id that issued the access tokens given to
    /// [`connect_with_token`](NativeSession::connect_with_token). The service ties credentials to
    /// it: with another one, every request after the login is refused.
    pub client_id: String,
    /// Random, but the same at every start of the application.
    pub device_id: String,
    pub audio_cache: Arc<AudioCache>,
}

/// Every port librespot can implement, over one session kept open while an account is signed in.
///
/// Credentials given to [`use_credentials`](NativeSession::use_credentials) are kept until the
/// service rejects them or [`disconnect`](NativeSession::disconnect) is called. The session opens
/// by itself at the first request that finds a network, and again after it dies.
///
/// Methods block. They run on an internal runtime and must not be called from a `tokio` task.
/// Streams stop receiving data when the adapter is dropped.
pub struct LibrespotAdapter {
    sessions: SessionKeeper,
    clock: Arc<dyn Clock>,
}

impl LibrespotAdapter {
    /// Prepares the cache and the runtime. Does not connect.
    pub fn new(config: LibrespotConfig, clock: Arc<dyn Clock>) -> PortResult<Self> {
        Ok(Self::with_connector(Box::new(LiveConnector::new(config)?), clock))
    }

    fn with_connector(connector: Box<dyn Connector>, clock: Arc<dyn Clock>) -> Self {
        Self { sessions: SessionKeeper::new(connector), clock }
    }

    /// Tracks of any playlist, including those whose content the Web API hides.
    pub fn playlist_tracks(&self, id: &PlaylistId) -> PortResult<Vec<Track>> {
        let now_ms = self.clock.unix_ms();
        self.call(|service| discovery::playlist_tracks(service, id, now_ms))
    }

    /// Runs `operation`, once more on a new session if the current one turns out to be dead.
    fn call<T>(&self, operation: impl Fn(&dyn Service) -> Result<T, CallError>) -> PortResult<T> {
        let service = self.sessions.current()?;
        match operation(&*service) {
            Err(error) if error.session_lost => {
                service.close();
                operation(&*self.sessions.current()?).map_err(|error| error.error)
            }
            result => result.map_err(|error| error.error),
        }
    }
}

impl fmt::Debug for LibrespotAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LibrespotAdapter").field("sessions", &self.sessions).finish_non_exhaustive()
    }
}

impl HiddenPlaylists for LibrespotAdapter {
    fn tracks(&self, id: &PlaylistId) -> PortResult<Vec<Track>> {
        self.playlist_tracks(id)
    }
}

impl NativeSession for LibrespotAdapter {
    fn connect_with_token(&self, token: &Secret) -> PortResult<NativeLogin> {
        self.sessions.sign_in(token)
    }

    fn use_credentials(&self, credentials: &Secret) {
        self.sessions.use_credentials(credentials);
    }

    fn connect(&self) -> PortResult<()> {
        self.sessions.current().map(drop)
    }

    fn is_available(&self) -> bool {
        self.sessions.is_available()
    }

    fn is_connected(&self) -> bool {
        self.sessions.is_connected()
    }

    fn disconnect(&self) {
        self.sessions.sign_out();
    }
}

impl TrackStreams for LibrespotAdapter {
    fn open(&self, id: &TrackId, quality: AudioQuality) -> PortResult<TrackStream> {
        let now_ms = self.clock.unix_ms();
        self.call(|service| audio::open(service, id, quality, now_ms))
    }
}

impl LyricsProvider for LibrespotAdapter {
    fn lyrics(&self, id: &TrackId) -> PortResult<Option<Arc<Lyrics>>> {
        let id = SpotifyId::from_base62(id.as_str()).map_err(|_| PortError::NotFound)?;
        match self.call(|service| service.lyrics(id)) {
            Ok(json) => Ok(lyrics::parse(&json)?.map(Arc::new)),
            Err(PortError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl RadioProvider for LibrespotAdapter {
    fn similar_tracks(&self, seed: &MediaUri) -> PortResult<Vec<Track>> {
        let now_ms = self.clock.unix_ms();
        self.call(|service| discovery::similar_tracks(service, seed, now_ms))
    }
}

impl ArtistInsights for LibrespotAdapter {
    fn popular_tracks(&self, artist: &Artist) -> PortResult<Vec<Track>> {
        let now_ms = self.clock.unix_ms();
        self.call(|service| discovery::popular_tracks(service, &artist.id, now_ms))
    }

    fn related_artists(&self, id: &ArtistId) -> PortResult<Vec<Artist>> {
        self.call(|service| discovery::related_artists(service, id))
    }
}

#[cfg(test)]
mod tests {
    use librespot_protocol::metadata::audio_file::Format;
    use sillon_application::testing::FakeClock;

    use super::*;
    use crate::testing::{
        CREDENTIALS, FakeConnector, FakeService, TOKEN, file, id, ogg_file, playable_track,
    };

    fn adapter(connector: &FakeConnector) -> LibrespotAdapter {
        LibrespotAdapter::with_connector(Box::new(connector.clone()), Arc::<FakeClock>::default())
    }

    /// A service able to play track 1.
    fn playing_service() -> FakeService {
        let service = FakeService::default();
        service.add_track(&playable_track(1, &[file(9, Format::OGG_VORBIS_160)]));
        service.add_audio(9, &ogg_file(0.0, b"OggS"));
        service
    }

    fn refusing(error: CallError) -> FakeService {
        let service = playing_service();
        *service.key_error.lock() = Some(error);
        service
    }

    /// Opens track 1 with each session of `services` in turn.
    fn open_with(services: impl IntoIterator<Item = FakeService>) -> (PortResult<()>, usize) {
        let connector = FakeConnector::default();
        services.into_iter().for_each(|service| connector.open_next(service));
        let adapter = adapter(&connector);
        adapter.connect_with_token(&Secret::new(TOKEN)).unwrap();
        let result = adapter.open(&id(1), AudioQuality::Normal).map(drop);
        (result, connector.logins().len())
    }

    #[test]
    fn a_refused_key_is_final() {
        let refusal = || refusing(PortError::NativePlaybackRefused.into());
        let (result, logins) = open_with([refusal(), playing_service()]);
        assert_eq!(result, Err(PortError::NativePlaybackRefused));
        assert_eq!(logins, 1, "no other session is tried to get around a refusal");
    }

    #[test]
    fn a_dead_session_is_replaced_once_without_the_caller_noticing() {
        let dead = || refusing(CallError::session_lost(PortError::Offline));
        assert_eq!(open_with([dead(), playing_service()]), (Ok(()), 2));
        assert_eq!(open_with([dead(), dead()]), (Err(PortError::Offline), 2));
    }

    #[test]
    fn nothing_works_without_an_account() {
        let adapter = adapter(&FakeConnector::default());
        let unauthorized = Some(PortError::Unauthorized);
        assert_eq!(adapter.open(&id(1), AudioQuality::Low).err(), unauthorized);
        assert_eq!(adapter.lyrics(&id(1)).err(), unauthorized);
        assert_eq!(adapter.playlist_tracks(&id(1).as_str().into()).err(), unauthorized);
    }

    #[test]
    fn signing_out_closes_the_session() {
        let adapter = adapter(&FakeConnector::default());
        adapter.use_credentials(&Secret::new(CREDENTIALS));
        assert!(adapter.is_available() && !adapter.is_connected());
        adapter.connect().unwrap();
        assert!(adapter.is_connected());
        adapter.disconnect();
        assert!(!adapter.is_connected() && !adapter.is_available());
    }

    #[test]
    fn missing_lyrics_are_not_an_error_but_a_failure_is() {
        let lyrics = |answer| {
            let service = FakeService::default();
            *service.lyrics.lock() = answer;
            let connector = FakeConnector::default();
            connector.open_next(service);
            let adapter = adapter(&connector);
            adapter.connect_with_token(&Secret::new(TOKEN)).unwrap();
            adapter.lyrics(&id(1))
        };
        assert_eq!(lyrics(Err(PortError::NotFound.into())), Ok(None));
        assert_eq!(lyrics(Err(PortError::Offline.into())), Err(PortError::Offline));
        let json = br#"{"lyrics":{"lines":[{"words":"la la"}],"provider":"acme"}}"#;
        let found = lyrics(Ok(json.to_vec())).unwrap().unwrap();
        assert_eq!(found.lines()[0].text.as_ref(), "la la");
    }

    #[test]
    fn debug_output_holds_no_secret() {
        let adapter = adapter(&FakeConnector::default());
        adapter.connect_with_token(&Secret::new(TOKEN)).unwrap();
        let text = format!("{adapter:?}");
        assert!(!text.contains(TOKEN) && !text.contains(CREDENTIALS), "{text}");
    }
}
