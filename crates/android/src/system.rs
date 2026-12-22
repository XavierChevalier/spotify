//! The ports that need Android, answered by `Platform.kt` through JNI.

use std::{fmt, path::PathBuf, sync::Arc};

use jni::{
    Env, JavaVM,
    errors::Error as JniError,
    objects::{JByteArray, JString},
    refs::Global,
};
use sillon_application::ports::{
    ArtworkFiles, BrowserLauncher, MediaSession, MediaSessionState, PlayerAppLauncher, PortError,
    PortResult, Secret, SecretStore, SessionActivity,
};

mod java {
    //! `Platform.kt`, as seen from Rust.
    #![allow(clippy::too_many_arguments, reason = "generated: one per Java parameter")]

    use jni::bind_java_type;

    bind_java_type! {
        pub Platform => app.sillon.player.Platform,
        methods {
            fn files_path() -> JString,
            fn cache_path() -> JString,
            fn language_tag() -> JString,
            fn animations_enabled() -> jboolean,
            fn utc_offset_seconds() -> jint,
            fn open_url(url: JString) -> jboolean,
            fn launch_player_app() -> jboolean,
            fn leave(),
            fn save_secret(name: JString, value: jbyte[]) -> jboolean,
            fn load_secret(name: JString) -> jbyte[],
            fn delete_secret(name: JString) -> jboolean,
            fn publish_playback(
                title: JString,
                artist: JString,
                album: JString,
                artwork_path: JString,
                duration_ms: jlong,
                position_ms: jlong,
                activity: jint,
                liked: jboolean,
            ),
            fn end_playback(),
        },
    }
}

pub use java::Platform;

/// The Kotlin side, callable from any thread.
pub struct System {
    vm: JavaVM,
    platform: Global<Platform<'static>>,
}

impl fmt::Debug for System {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("System").finish_non_exhaustive()
    }
}

impl System {
    pub fn new(vm: JavaVM, platform: Global<Platform<'static>>) -> Self {
        Self { vm, platform }
    }

    fn call<T>(
        &self,
        action: impl FnOnce(&mut Env<'_>, &Platform<'_>) -> Result<T, JniError>,
    ) -> PortResult<T> {
        self.vm.attach_current_thread(|env| action(env, &self.platform)).map_err(|error| {
            // Method names and Java exceptions only: arguments are never part of the message.
            log::error!("call to Android failed: {error}");
            PortError::Protocol("Android call failed".into())
        })
    }

    pub fn files_path(&self) -> PortResult<PathBuf> {
        self.call(|env, platform| platform.files_path(env)?.try_to_string(env)).map(PathBuf::from)
    }

    pub fn cache_path(&self) -> PortResult<PathBuf> {
        self.call(|env, platform| platform.cache_path(env)?.try_to_string(env)).map(PathBuf::from)
    }

    /// BCP 47 tag of the system language, such as `fr-CA`.
    pub fn language_tag(&self) -> PortResult<String> {
        self.call(|env, platform| platform.language_tag(env)?.try_to_string(env))
    }

    /// `false` when the user removed animations in the system settings.
    pub fn animations_enabled(&self) -> PortResult<bool> {
        self.call(|env, platform| platform.animations_enabled(env))
    }

    pub fn utc_offset_seconds(&self) -> PortResult<i32> {
        self.call(|env, platform| platform.utc_offset_seconds(env))
    }

    /// Puts the app in the background, like the home button.
    pub fn leave(&self) -> PortResult<()> {
        self.call(|env, platform| platform.leave(env))
    }
}

impl BrowserLauncher for System {
    fn open(&self, url: &str) -> PortResult<()> {
        let opened = self.call(|env, platform| {
            let url = JString::new(env, url)?;
            platform.open_url(env, &url)
        })?;
        opened.then_some(()).ok_or(PortError::Unsupported)
    }
}

impl PlayerAppLauncher for System {
    fn launch(&self) -> PortResult<()> {
        self.call(|env, platform| platform.launch_player_app(env))?
            .then_some(())
            .ok_or(PortError::Unsupported)
    }
}

impl SecretStore for System {
    fn load(&self, key: &str) -> PortResult<Option<Secret>> {
        let bytes = self.call(|env, platform| {
            let name = JString::new(env, key)?;
            let value = platform.load_secret(env, &name)?;
            if value.is_null() { Ok(None) } else { env.convert_byte_array(&value).map(Some) }
        })?;
        // Not text: damaged. The user signs in again, as if it were absent.
        Ok(bytes.and_then(|bytes| String::from_utf8(bytes).ok()).map(Secret::new))
    }

    fn save(&self, key: &str, value: &Secret) -> PortResult<()> {
        self.call(|env, platform| {
            let name = JString::new(env, key)?;
            let value: JByteArray<'_> = env.byte_array_from_slice(value.expose().as_bytes())?;
            platform.save_secret(env, &name, &value)
        })?
        .then_some(())
        .ok_or_else(|| PortError::Storage("the keystore refused a secret".into()))
    }

    fn delete(&self, key: &str) -> PortResult<()> {
        self.call(|env, platform| {
            let name = JString::new(env, key)?;
            platform.delete_secret(env, &name)
        })
        // `false` means that there was nothing to delete.
        .map(|_| ())
    }
}

/// Lock screen, notification and headset, with the artwork taken from the app's own cache.
pub struct SystemMediaSession {
    system: Arc<System>,
    artwork: Arc<dyn ArtworkFiles>,
}

impl fmt::Debug for SystemMediaSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemMediaSession").finish_non_exhaustive()
    }
}

impl SystemMediaSession {
    pub fn new(system: Arc<System>, artwork: Arc<dyn ArtworkFiles>) -> Self {
        Self { system, artwork }
    }
}

impl MediaSession for SystemMediaSession {
    fn publish(&self, state: Option<&MediaSessionState>) {
        let result = match state {
            None => self.system.call(|env, platform| platform.end_playback(env)),
            Some(state) => {
                let artwork = state.artwork_url.as_deref().and_then(|url| self.artwork.path(url));
                self.system.call(|env, platform| {
                    let title = JString::new(env, &*state.title)?;
                    let artist = JString::new(env, &*state.artist)?;
                    let album = JString::new(env, &*state.album)?;
                    let artwork = match artwork.as_deref().and_then(|path| path.to_str()) {
                        Some(path) => JString::new(env, path)?,
                        None => JString::null(),
                    };
                    platform.publish_playback(
                        env,
                        &title,
                        &artist,
                        &album,
                        &artwork,
                        millis(state.duration),
                        millis(state.position),
                        rank(state.activity),
                        state.liked,
                    )
                })
            }
        };
        if let Err(error) = result {
            log::warn!("the system media controls were not updated: {error}");
        }
    }
}

/// Position in the enumeration of the same name in PlaybackService.kt.
const fn rank(activity: SessionActivity) -> i32 {
    match activity {
        SessionActivity::Playing => 0,
        SessionActivity::Loading => 1,
        SessionActivity::Interrupted => 2,
        SessionActivity::Paused => 3,
    }
}

fn millis(duration: std::time::Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}
