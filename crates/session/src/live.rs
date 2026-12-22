//! The real service, through librespot. Nothing is decided here: without a network, the tests only
//! reach the failures.

use std::{fs, future::Future, io, path::Path, sync::Arc, time::Duration};

use librespot_audio::AudioFile;
use librespot_core::{
    Error, FileId, Session, SessionConfig, SpotifyId, authentication::Credentials, cache::Cache,
    spclient::RequestStrategy,
};
use librespot_protocol::extended_metadata::{BatchedEntityRequest, BatchedExtensionResponse};
use sillon_application::ports::{PortError, PortResult};
use sillon_domain::MediaUri;
use tokio::{
    runtime::{Handle, Runtime},
    time::timeout,
};

use crate::{
    LibrespotConfig,
    bounded::run_bounded,
    credentials,
    error::{CallError, access_point_error, http_error, login_error, storage_error},
    keeper::{Connector, Login, Opened},
    service::{EncryptedAudio, Listener, Service},
};

/// librespot may try six access points; the user is not that patient.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(20);
const COUNTRY_TIMEOUT: Duration = Duration::from_secs(2);
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
/// Requests over the access point connection either answer at once or never.
const MERCURY_TIMEOUT: Duration = Duration::from_secs(5);
const CONCURRENT_REQUESTS: usize = 4;

/// Three tries on one server, then one on another. librespot's default of ten, without pause,
/// is too hard on both the battery and the service.
const HTTP_STRATEGY: RequestStrategy = RequestStrategy::TryTimes(4);

pub(crate) struct LiveConnector {
    config: SessionConfig,
    cache: Cache,
    runtime: Runtime,
}

impl LiveConnector {
    pub fn new(config: LibrespotConfig) -> PortResult<Self> {
        choose_tls_backend();
        let partial = config.audio_cache.join("partial");
        reset_dir(&partial).map_err(|error| storage_error(&error))?;
        let files = config.audio_cache.join("files");
        // No credentials path: librespot must never write them to a file.
        let cache = Cache::new(None, None, Some(files), Some(config.audio_cache_limit))
            .map_err(|error| PortError::Storage(error.kind.to_string()))?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("librespot")
            .enable_all()
            .build()
            .map_err(|error| PortError::Protocol(format!("runtime: {}", error.kind())))?;
        let config = SessionConfig {
            client_id: config.client_id,
            device_id: config.device_id,
            proxy: None,
            ap_port: None,
            tmp_dir: partial,
            autoplay: None,
        };
        Ok(Self { config, cache, runtime })
    }
}

/// librespot relies on rustls to pick its cryptography, which panics when several are compiled in.
/// That happens as soon as another crate of the application prefers a different one.
#[expect(deprecated, reason = "ring is the one librespot is built with")]
fn choose_tls_backend() {
    // An error means that the application already chose.
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Empties `dir`: downloads interrupted by the end of the process are never resumed.
fn reset_dir(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    fs::create_dir_all(dir)
}

impl Connector for LiveConnector {
    fn connect(&self, login: &Login) -> PortResult<Opened> {
        let credentials = match login {
            Login::AccessToken(token) => Credentials::with_access_token(token.expose()),
            Login::Stored(credentials) => credentials::from_secret(credentials)?,
        };
        let session = self.runtime.block_on(async {
            let session = Session::new(self.config.clone(), Some(self.cache.clone()));
            session.spclient().set_strategy(HTTP_STRATEGY);
            timeout(LOGIN_TIMEOUT, session.connect(credentials, false))
                .await
                .map_err(|_| PortError::Offline)?
                .map_err(|error| login_error(&error))?;
            // Sent right after the welcome, and needed to know what can be played. Without it,
            // tracks are assumed to be available.
            let _ = timeout(COUNTRY_TIMEOUT, country_known(&session)).await;
            Ok::<_, PortError>(session)
        })?;
        let credentials = credentials::to_secret(session.username(), session.auth_data())?;
        let handle = self.runtime.handle().clone();
        Ok(Opened { service: Arc::new(LiveService { session, handle }), credentials })
    }
}

/// librespot offers no way to be told.
async fn country_known(session: &Session) {
    while session.country().is_empty() && !session.is_invalid() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

struct LiveService {
    session: Session,
    handle: Handle,
}

impl LiveService {
    fn http<T>(
        &self,
        operation: &'static str,
        request: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, CallError> {
        self.handle.block_on(http(operation, request))
    }

    async fn mercury(&self, operation: &'static str, uri: String) -> Result<Vec<u8>, CallError> {
        let lost = |_| CallError::session_lost(PortError::Offline);
        let failed = |error| access_point_error(operation, &error);
        let request = self.session.mercury().get(uri).map_err(failed)?;
        let response = timeout(MERCURY_TIMEOUT, request).await.map_err(lost)?.map_err(failed)?;
        let payload = response.payload.into_iter().next();
        payload.ok_or_else(|| PortError::Protocol(format!("{operation}: empty answer")).into())
    }
}

async fn http<T>(
    operation: &'static str,
    request: impl Future<Output = Result<T, Error>>,
) -> Result<T, CallError> {
    timeout(HTTP_TIMEOUT, request)
        .await
        .map_err(|_| PortError::Offline)?
        .map_err(|error| http_error(operation, &error))
}

impl Service for LiveService {
    fn is_alive(&self) -> bool {
        !self.session.is_invalid()
    }

    fn close(&self) {
        if self.is_alive() {
            self.session.shutdown();
        }
    }

    fn listener(&self) -> Listener {
        let catalogue = self.session.get_user_attribute("catalogue");
        Listener {
            country: self.session.country(),
            catalogue: catalogue.unwrap_or_else(|| "premium".into()),
            explicit_allowed: !self.session.filter_explicit_content(),
        }
    }

    fn metadata(
        &self,
        requests: Vec<BatchedEntityRequest>,
    ) -> Result<Vec<BatchedExtensionResponse>, CallError> {
        self.handle.block_on(run_bounded(requests, CONCURRENT_REQUESTS, |request| {
            let session = self.session.clone();
            async move { http("metadata", session.spclient().get_extended_metadata(request)).await }
        }))
    }

    fn playlist(&self, id: SpotifyId) -> Result<Vec<u8>, CallError> {
        self.http("playlist", self.session.spclient().get_playlist(&id)).map(Into::into)
    }

    fn lyrics(&self, id: SpotifyId) -> Result<Vec<u8>, CallError> {
        self.http("lyrics", self.session.spclient().get_lyrics(&id)).map(Into::into)
    }

    fn station(&self, seed: &MediaUri) -> Result<Vec<u8>, CallError> {
        self.handle.block_on(async {
            let query = format!("hm://autoplay-enabled/query?uri={seed}");
            let station = String::from_utf8(self.mercury("radio", query).await?)
                .map_err(|_| PortError::Protocol("radio: unreadable station name".into()))?;
            self.mercury("radio", format!("hm://radio-apollo/v3/stations/{station}")).await
        })
    }

    fn audio(
        &self,
        track: SpotifyId,
        file: FileId,
        bytes_per_second: usize,
    ) -> Result<EncryptedAudio, CallError> {
        // The system may have emptied the cache directory since the last download.
        fs::create_dir_all(&self.session.config().tmp_dir)
            .map_err(|error| storage_error(&error))?;

        let (key, data) = self.handle.block_on(async {
            let key = async {
                let key = self.session.audio_key().request(track, file).await;
                key.map_err(|error| access_point_error("audio key", &error))
            };
            let data = http("audio", AudioFile::open(&self.session, file, bytes_per_second));
            tokio::try_join!(key, data)
        })?;
        let cached = data.is_cached();
        let download =
            data.get_stream_loader_controller().map_err(|error| http_error("audio", &error))?;
        Ok(EncryptedAudio {
            len: download.len() as u64,
            data: Box::new(data),
            key,
            cached,
            read_ahead: Box::new(move |on| {
                if on {
                    download.set_stream_mode();
                } else {
                    download.set_random_access_mode();
                }
            }),
        })
    }

    fn discard_audio(&self, file: FileId) {
        let removed = self.session.cache().map(|cache| cache.remove_file(file));
        if let Some(Err(error)) = removed {
            log::warn!("damaged audio file not removed: {}", error.kind);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use sillon_application::ports::Secret;

    use super::*;

    fn config(audio_cache: PathBuf) -> LibrespotConfig {
        LibrespotConfig {
            client_id: "client".into(),
            device_id: "device".into(),
            audio_cache,
            audio_cache_limit: 1_000,
        }
    }

    #[test]
    fn the_session_identifies_itself_as_configured() {
        let dir = tempfile::tempdir().unwrap();
        let connector = LiveConnector::new(config(dir.path().into())).unwrap();
        assert_eq!(connector.config.client_id, "client");
        assert_eq!(connector.config.device_id, "device");
        assert!(connector.config.tmp_dir.starts_with(dir.path()));
    }

    #[test]
    fn downloads_left_by_a_killed_process_are_removed_and_finished_files_kept() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["partial/left", "files/aa/finished"] {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "encrypted").unwrap();
        }
        LiveConnector::new(config(dir.path().into())).unwrap();
        assert!(!dir.path().join("partial/left").exists());
        assert!(dir.path().join("files/aa/finished").exists());
    }

    #[test]
    fn an_unusable_cache_directory_is_a_storage_error() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let error = LiveConnector::new(config(file.path().into())).err().unwrap();
        assert!(matches!(error, PortError::Storage(_)), "{error:?}");
    }

    #[test]
    fn a_tls_backend_is_chosen_before_librespot_needs_one() {
        let dir = tempfile::tempdir().unwrap();
        LiveConnector::new(config(dir.path().into())).unwrap();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
    }

    /// Every connection goes to a local port that nobody listens to.
    fn offline_connector(dir: &tempfile::TempDir) -> LiveConnector {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut connector = LiveConnector::new(config(dir.path().into())).unwrap();
        connector.config.proxy = format!("http://127.0.0.1:{port}").parse().ok();
        assert!(connector.config.proxy.is_some());
        connector
    }

    #[test]
    fn a_login_without_network_is_offline_and_not_refused() {
        let dir = tempfile::tempdir().unwrap();
        let connector = offline_connector(&dir);
        let error = connector.connect(&Login::AccessToken(Secret::new("token"))).err();
        assert_eq!(error, Some(PortError::Offline));
    }

    #[test]
    fn requests_on_a_closed_connection_ask_for_a_new_session() {
        let dir = tempfile::tempdir().unwrap();
        let connector = offline_connector(&dir);
        let session = connector.runtime.block_on(async {
            Session::new(connector.config.clone(), Some(connector.cache.clone()))
        });
        let service = LiveService { session, handle: connector.runtime.handle().clone() };
        let lost = Some(CallError::session_lost(PortError::Offline));
        let seed = MediaUri::Track("seed".into());
        assert_eq!(service.station(&seed).err(), lost);
        assert_eq!(service.audio(SpotifyId { id: 1 }, FileId([1; 20]), 1).err(), lost);

        assert!(service.is_alive());
        service.close();
        assert!(!service.is_alive());
    }
}
