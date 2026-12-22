//! The line between decisions, tested without a network, and librespot.

use std::io::{Read, Seek};

use librespot_core::{FileId, SpotifyId, audio_key::AudioKey};
use librespot_protocol::extended_metadata::{BatchedEntityRequest, BatchedExtensionResponse};
use sillon_domain::MediaUri;

use crate::error::CallError;

/// What one open session offers. Calls block and return the raw answers of the service.
pub(crate) trait Service: Send + Sync {
    /// `false` once the connection is closed. A dead session never comes back.
    fn is_alive(&self) -> bool;
    fn close(&self);

    fn listener(&self) -> Listener;

    fn metadata(
        &self,
        requests: Vec<BatchedEntityRequest>,
    ) -> Result<Vec<BatchedExtensionResponse>, CallError>;
    fn playlist(&self, id: SpotifyId) -> Result<Vec<u8>, CallError>;
    fn lyrics(&self, id: SpotifyId) -> Result<Vec<u8>, CallError>;
    /// The station the service builds around `seed`.
    fn station(&self, seed: &MediaUri) -> Result<Vec<u8>, CallError>;

    /// Opens `file` and asks for its key, at the same time.
    fn audio(
        &self,
        track: SpotifyId,
        file: FileId,
        bytes_per_second: usize,
    ) -> Result<EncryptedAudio, CallError>;
    /// Drops the local copy of `file`, found to be damaged.
    fn discard_audio(&self, file: FileId);
}

/// What the service knows about the signed-in account and decides what it may play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listener {
    /// Two-letter code. Empty while the service has not told it.
    pub country: String,
    pub catalogue: String,
    pub explicit_allowed: bool,
}

pub(crate) trait ReadSeek: Read + Seek + Send + Sync {}

impl<T: Read + Seek + Send + Sync> ReadSeek for T {}

/// An encrypted file and its key. No `Debug`: librespot prints keys in clear.
pub(crate) struct EncryptedAudio {
    pub data: Box<dyn ReadSeek>,
    pub len: u64,
    pub key: AudioKey,
    /// Read from the local copy, not from the network.
    pub cached: bool,
    /// Turns downloading ahead of the reader on or off.
    pub read_ahead: Box<dyn Fn(bool) + Send + Sync>,
}
