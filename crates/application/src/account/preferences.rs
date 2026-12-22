use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    library::Sequencer,
    ports::{AudioSettings, StateStore},
};

const KEY: &str = "preferences";
/// To raise when a field changes meaning, together with a conversion of the older ones. Adding or
/// removing a field needs neither.
const VERSION: u32 = 1;
const MAX_CROSSFADE: Duration = Duration::from_secs(12);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Language {
    /// Follows the phone.
    #[default]
    System,
    French,
    English,
}

/// How the user likes the app to behave.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub audio: AudioSettings,
    /// Goes on with similar tracks when the queue ends.
    pub autoplay: bool,
    pub language: Language,
    /// The user opted in to in-app playback. It still needs an authorization.
    pub in_app_playback: bool,
    /// Space the caches may take on the phone.
    pub cache_limit_mb: u32,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            audio: AudioSettings::default(),
            autoplay: true,
            language: Language::default(),
            in_app_playback: false,
            cache_limit_mb: 512,
        }
    }
}

#[derive(Serialize)]
struct Stored<'a> {
    version: u32,
    #[serde(flatten)]
    preferences: &'a Preferences,
}

impl Preferences {
    /// Reads every field it can. The others get their default value: one setting written by a
    /// later version must not reset all of them.
    fn parse(text: &str) -> Self {
        let mut stored: Map<String, Value> = serde_json::from_str(text).unwrap_or_default();
        stored.retain(|name, value| {
            let alone = Map::from_iter([(name.clone(), value.clone())]);
            serde_json::from_value::<Self>(Value::Object(alone)).is_ok()
        });
        serde_json::from_value::<Self>(Value::Object(stored)).unwrap_or_default().valid()
    }

    fn valid(mut self) -> Self {
        self.audio.crossfade = self.audio.crossfade.min(MAX_CROSSFADE);
        self
    }
}

/// The preferences, kept from one run to the next.
pub struct PreferencesStore {
    state: Arc<dyn StateStore>,
    current: Sequencer<Preferences>,
}

impl PreferencesStore {
    pub fn load(state: Arc<dyn StateStore>) -> Self {
        let text = state.load(KEY);
        let text = text.inspect_err(|e| log::warn!("the preferences cannot be read: {e}"));
        let current = text.ok().flatten().map(|text| Preferences::parse(&text));
        Self { state, current: Sequencer::new(current.unwrap_or_default()) }
    }

    pub fn get(&self) -> Preferences {
        self.current.read(Clone::clone)
    }

    /// Changes and saves the preferences, and returns them. When they cannot be saved, the change
    /// holds until the app closes.
    pub fn update(&self, change: impl FnOnce(&mut Preferences)) -> Preferences {
        self.current.update(|current, effects| {
            let mut next = current.clone();
            change(&mut next);
            *current = next.valid();
            let (state, preferences) = (Arc::clone(&self.state), current.clone());
            effects.push(move || {
                let stored = Stored { version: VERSION, preferences: &preferences };
                let text = serde_json::to_string(&stored).map_err(|error| error.to_string());
                let saved =
                    text.and_then(|text| state.save(KEY, &text).map_err(|error| error.to_string()));
                if let Err(error) = saved {
                    log::warn!("the preferences cannot be saved: {error}");
                }
            });
            current.clone()
        })
    }
}

#[cfg(test)]
mod tests {
    use sillon_domain::EqPreset;

    use super::*;
    use crate::{
        ports::{AudioQuality, PortError},
        testing::MemoryState,
    };

    fn stored(text: &str) -> Preferences {
        let state = Arc::new(MemoryState::default());
        state.save(KEY, text).unwrap();
        PreferencesStore::load(state).get()
    }

    #[test]
    fn preferences_survive_a_restart() {
        let state = Arc::new(MemoryState::default());
        let store = PreferencesStore::load(state.clone());
        assert_eq!(store.get(), Preferences::default());
        let changed = store.update(|preferences| {
            preferences.audio.quality = AudioQuality::High;
            preferences.audio.equalizer = EqPreset::Bass.curve();
            preferences.autoplay = false;
            preferences.language = Language::French;
            preferences.in_app_playback = true;
            preferences.cache_limit_mb = 64;
        });
        assert_ne!(changed, Preferences::default());
        assert_eq!(store.get(), changed);
        assert_eq!(PreferencesStore::load(state).get(), changed);
    }

    #[test]
    fn missing_fields_get_their_default_value() {
        let expected = Preferences { language: Language::English, ..Preferences::default() };
        assert_eq!(stored(r#"{"version":1,"language":"English"}"#), expected);
        let mut expected = Preferences::default();
        expected.audio.mono = true;
        assert_eq!(stored(r#"{"audio":{"mono":true}}"#), expected);
    }

    #[test]
    fn one_unreadable_field_does_not_reset_the_others() {
        let text = r#"{"version":9,"language":"Klingon","autoplay":false,"new":{"a":1}}"#;
        assert_eq!(stored(text), Preferences { autoplay: false, ..Preferences::default() });
    }

    #[test]
    fn damaged_text_gives_the_defaults() {
        for text in ["", "null", "[1]", "{\"autoplay\":"] {
            assert_eq!(stored(text), Preferences::default(), "{text:?}");
        }
    }

    #[test]
    fn a_crossfade_never_exceeds_twelve_seconds() {
        let store = PreferencesStore::load(Arc::new(MemoryState::default()));
        let changed = store.update(|it| it.audio.crossfade = Duration::from_secs(99));
        assert_eq!(changed.audio.crossfade, Duration::from_secs(12));
        let text = r#"{"audio":{"crossfade":{"secs":99,"nanos":0}}}"#;
        assert_eq!(stored(text).audio.crossfade, Duration::from_secs(12));
    }

    #[test]
    fn a_change_that_cannot_be_saved_still_applies() {
        let state = Arc::new(MemoryState::default());
        state.fail_with(Some(PortError::Storage("disk full".into())));
        let store = PreferencesStore::load(state);
        store.update(|preferences| preferences.autoplay = false);
        assert!(!store.get().autoplay);
    }
}
