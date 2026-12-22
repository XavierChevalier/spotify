//! A service that lives in memory, and builders of the messages it answers with.

use std::{
    collections::{HashMap, VecDeque},
    io::Cursor,
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use librespot_audio::AudioDecrypt;
use librespot_core::{FileId, SpotifyId, audio_key::AudioKey};
use librespot_protocol::{
    entity_extension_data::EntityExtensionData,
    extended_metadata::{BatchedEntityRequest, BatchedExtensionResponse, EntityExtensionDataArray},
    metadata::{self, AudioFile, audio_file::Format, image::Size},
};
use parking_lot::Mutex;
use protobuf::{Message, MessageField, well_known_types::any::Any};
use sillon_application::{
    ports::{PortError, PortResult, Secret},
    testing::FakeClock,
};
use sillon_domain::{MediaUri, TrackId};

use crate::{
    error::CallError,
    keeper::{Connector, Login, Opened},
    metadata::base62,
    service::{EncryptedAudio, Listener, Service},
};

pub(crate) const NOW_MS: u64 = FakeClock::EPOCH_MS;
pub(crate) const TOKEN: &str = "t0ken-s3cret";
pub(crate) const CREDENTIALS: &str = "cr3dentials-s3cret";
pub(crate) const USER: &str = "ana";
const KEY: AudioKey = AudioKey(*b"0123456789abcdef");

/// A valid identifier for each number.
pub(crate) fn gid(n: u8) -> Vec<u8> {
    vec![n; 16]
}

pub(crate) fn id(n: u8) -> TrackId {
    TrackId::new(base62(&gid(n)).unwrap())
}

pub(crate) fn file(n: u8, format: Format) -> AudioFile {
    let mut file = AudioFile::new();
    file.set_file_id(vec![n; 20]);
    file.set_format(format);
    file
}

fn image(n: u8, size: Size) -> metadata::Image {
    let mut image = metadata::Image::new();
    image.set_file_id(vec![n; 20]);
    image.set_size(size);
    image
}

pub(crate) fn artist_message(n: u8, name: &str) -> metadata::Artist {
    metadata::Artist {
        gid: Some(gid(n)),
        name: Some(name.into()),
        portrait: vec![image(n, Size::DEFAULT)],
        ..Default::default()
    }
}

/// A track by "Low Tide", without any restriction. Its album has the same number.
pub(crate) fn playable_track(n: u8, files: &[AudioFile]) -> metadata::Track {
    metadata::Track {
        gid: Some(gid(n)),
        name: Some(format!("Tide {n}")),
        artist: vec![artist_message(200, "Low Tide")],
        album: MessageField::some(metadata::Album {
            gid: Some(gid(n)),
            name: Some("Harbour Songs".into()),
            cover: [Size::DEFAULT, Size::SMALL, Size::LARGE].map(|size| image(n, size)).to_vec(),
            ..Default::default()
        }),
        number: Some(i32::from(n)),
        disc_number: Some(1),
        duration: Some(180_000),
        file: files.to_vec(),
        ..Default::default()
    }
}

/// An Ogg file as the service stores it once decrypted: its own page, then `body`.
pub(crate) fn ogg_file(gain_db: f32, body: &[u8]) -> Vec<u8> {
    let mut file = vec![0xee; 0xa7];
    file[144..148].copy_from_slice(&gain_db.to_le_bytes());
    file.extend_from_slice(body);
    file
}

/// `clear` as it travels: encrypted, with the key that opens it.
pub(crate) fn encrypted(clear: &[u8]) -> EncryptedAudio {
    let mut data = Vec::new();
    // The cipher is its own inverse.
    AudioDecrypt::new(Some(KEY), clear).read_to_end(&mut data).unwrap();
    EncryptedAudio {
        len: data.len() as u64,
        data: Box::new(Cursor::new(data)),
        key: KEY,
        cached: false,
        read_ahead: Box::new(|_| ()),
    }
}

/// One session of an in-memory service.
pub(crate) struct FakeService {
    alive: AtomicBool,
    pub listener: Mutex<Listener>,
    entities: Mutex<HashMap<String, Vec<u8>>>,
    /// Number of entities of each metadata request received.
    pub batch_sizes: Mutex<Vec<usize>>,
    pub playlist: Mutex<Result<Vec<u8>, CallError>>,
    pub lyrics: Mutex<Result<Vec<u8>, CallError>>,
    pub station: Mutex<Result<Vec<u8>, CallError>>,
    pub key_error: Mutex<Option<CallError>>,
    /// Tracks whose key was requested.
    pub keys_requested: Mutex<Vec<SpotifyId>>,
    remote_audio: Mutex<HashMap<FileId, Vec<u8>>>,
    local_audio: Mutex<HashMap<FileId, Vec<u8>>>,
}

impl Default for FakeService {
    fn default() -> Self {
        let missing = || Mutex::new(Err(PortError::NotFound.into()));
        Self {
            alive: AtomicBool::new(true),
            listener: Mutex::new(Listener {
                country: "FR".into(),
                catalogue: "premium".into(),
                explicit_allowed: true,
            }),
            entities: Mutex::default(),
            batch_sizes: Mutex::default(),
            playlist: missing(),
            lyrics: missing(),
            station: missing(),
            key_error: Mutex::default(),
            keys_requested: Mutex::default(),
            remote_audio: Mutex::default(),
            local_audio: Mutex::default(),
        }
    }
}

impl FakeService {
    pub fn add_track(&self, track: &metadata::Track) {
        let uri = MediaUri::Track(TrackId::new(base62(track.gid()).unwrap()));
        self.entities.lock().insert(uri.to_string(), track.write_to_bytes().unwrap());
    }

    pub fn add_artist(&self, artist: &metadata::Artist) {
        let uri = MediaUri::Artist(base62(artist.gid()).unwrap().as_str().into());
        self.entities.lock().insert(uri.to_string(), artist.write_to_bytes().unwrap());
    }

    pub fn add_audio(&self, file: u8, clear: &[u8]) {
        self.remote_audio.lock().insert(FileId([file; 20]), clear.to_vec());
    }

    pub fn cache_audio(&self, file: u8, clear: &[u8]) {
        self.local_audio.lock().insert(FileId([file; 20]), clear.to_vec());
    }
}

impl Service for FakeService {
    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn close(&self) {
        self.alive.store(false, Ordering::SeqCst);
    }

    fn listener(&self) -> Listener {
        self.listener.lock().clone()
    }

    fn metadata(
        &self,
        requests: Vec<BatchedEntityRequest>,
    ) -> Result<Vec<BatchedExtensionResponse>, CallError> {
        let entities = self.entities.lock();
        let answer = |request: BatchedEntityRequest| {
            self.batch_sizes.lock().push(request.entity_request.len());
            // As the real one, it lists the entities it does not know, without data.
            let data = request.entity_request.into_iter().map(|entity| EntityExtensionData {
                extension_data: entities
                    .get(&entity.entity_uri)
                    .map(|value| Any { value: value.clone(), ..Default::default() })
                    .into(),
                entity_uri: entity.entity_uri,
                ..Default::default()
            });
            BatchedExtensionResponse {
                extended_metadata: vec![EntityExtensionDataArray {
                    extension_data: data.rev().collect(),
                    ..Default::default()
                }],
                ..Default::default()
            }
        };
        Ok(requests.into_iter().map(answer).collect())
    }

    fn playlist(&self, _: SpotifyId) -> Result<Vec<u8>, CallError> {
        self.playlist.lock().clone()
    }

    fn lyrics(&self, _: SpotifyId) -> Result<Vec<u8>, CallError> {
        self.lyrics.lock().clone()
    }

    fn station(&self, _: &MediaUri) -> Result<Vec<u8>, CallError> {
        self.station.lock().clone()
    }

    fn audio(&self, track: SpotifyId, file: FileId, _: usize) -> Result<EncryptedAudio, CallError> {
        self.keys_requested.lock().push(track);
        if let Some(error) = self.key_error.lock().clone() {
            return Err(error);
        }
        if let Some(clear) = self.local_audio.lock().get(&file) {
            return Ok(EncryptedAudio { cached: true, ..encrypted(clear) });
        }
        let audio = self.remote_audio.lock();
        Ok(encrypted(audio.get(&file).ok_or(PortError::NotFound)?))
    }

    fn discard_audio(&self, file: FileId) {
        self.local_audio.lock().remove(&file);
    }
}

type Hook = Box<dyn Fn() + Send>;

/// Opens [`FakeService`]s: the ones queued, then empty ones. Clones share their state.
#[derive(Clone, Default)]
pub(crate) struct FakeConnector(Arc<ConnectorState>);

#[derive(Default)]
struct ConnectorState {
    next: Mutex<VecDeque<PortResult<Arc<FakeService>>>>,
    logins: Mutex<Vec<String>>,
    opened: Mutex<Vec<Arc<FakeService>>>,
    on_connect: Mutex<Option<Hook>>,
}

impl FakeConnector {
    pub fn fail_next(&self, error: PortError) {
        self.0.next.lock().push_back(Err(error));
    }

    pub fn open_next(&self, service: FakeService) {
        self.0.next.lock().push_back(Ok(Arc::new(service)));
    }

    /// Runs `hook` in the middle of every login.
    pub fn on_connect(&self, hook: impl Fn() + Send + 'static) {
        *self.0.on_connect.lock() = Some(Box::new(hook));
    }

    /// The secrets used to log in, in order.
    pub fn logins(&self) -> Vec<String> {
        self.0.logins.lock().clone()
    }

    pub fn opened(&self) -> Vec<Arc<FakeService>> {
        self.0.opened.lock().clone()
    }
}

impl Connector for FakeConnector {
    fn connect(&self, login: &Login) -> PortResult<Opened> {
        let (Login::AccessToken(secret) | Login::Stored(secret)) = login;
        self.0.logins.lock().push(secret.expose().into());
        // Lets the other threads of a concurrency test run in the middle of a login.
        std::thread::yield_now();
        if let Some(hook) = &*self.0.on_connect.lock() {
            hook();
        }
        let service = self.0.next.lock().pop_front().unwrap_or_else(|| Ok(Arc::default()))?;
        self.0.opened.lock().push(Arc::clone(&service));
        Ok(Opened { service, user: USER.into(), credentials: Secret::new(CREDENTIALS) })
    }
}
