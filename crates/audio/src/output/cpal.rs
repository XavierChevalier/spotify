use std::fmt;

use cpal::{
    BufferSize, Error, ErrorKind, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use sillon_application::ports::{PortError, PortResult};

use super::{LostSignal, OutputDevice};
use crate::{
    outlet::Outlet,
    pcm::{CHANNELS, MIX_RATE},
};

/// The default output of the system: `AAudio` on Android, ALSA on Linux.
#[derive(Default)]
pub struct CpalOutput {
    stream: Option<cpal::Stream>,
}

impl fmt::Debug for CpalOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CpalOutput(open: {})", self.stream.is_some())
    }
}

impl CpalOutput {
    pub fn new() -> Self {
        Self::default()
    }

    fn device() -> PortResult<cpal::Device> {
        cpal::default_host().default_output_device().ok_or(PortError::NoActiveDevice)
    }
}

impl OutputDevice for CpalOutput {
    fn sample_rate(&mut self) -> PortResult<u32> {
        // The rate the system mixes at, so that it does not convert once more. It is the one
        // cpal reports as default; a device that does not say gets the rate of the music.
        let config = Self::device()?.default_output_config();
        Ok(config.map_or(MIX_RATE, |config| config.sample_rate()))
    }

    fn open(&mut self, sample_rate: u32, mut outlet: Outlet, lost: LostSignal) -> PortResult<()> {
        // Closed first: some devices accept a single stream.
        self.stream = None;
        let config = StreamConfig {
            channels: CHANNELS as cpal::ChannelCount,
            sample_rate,
            buffer_size: BufferSize::Default,
        };
        let stream = Self::device()?
            .build_output_stream(
                config,
                move |samples: &mut [f32], _: &cpal::OutputCallbackInfo| outlet.fill(samples),
                move |error| {
                    if is_fatal(&error) {
                        log::warn!("audio output lost: {error}");
                        lost();
                    } else {
                        log::debug!("audio output: {error}");
                    }
                },
                None,
            )
            .map_err(|error| failure("open", &error))?;
        self.stream = Some(stream);
        Ok(())
    }

    fn start(&mut self) -> PortResult<()> {
        let stream = self.stream.as_ref().ok_or(PortError::NoActiveDevice)?;
        stream.play().map_err(|error| failure("start", &error))
    }

    fn stop(&mut self) {
        if let Some(stream) = &self.stream
            && let Err(error) = stream.pause()
        {
            // Not every driver can pause. Closing is the other way to let the phone sleep.
            log::debug!("closing an audio output that cannot pause: {error}");
            self.stream = None;
        }
    }
}

/// Whether the stream is dead. The other reports are about a stream that goes on.
fn is_fatal(error: &Error) -> bool {
    !matches!(error.kind(), ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied | ErrorKind::Xrun)
}

fn failure(action: &str, error: &Error) -> PortError {
    PortError::Protocol(format!("cannot {action} the audio output: {error}"))
}
