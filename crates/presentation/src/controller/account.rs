//! Signing in and out, and the settings.

use std::{sync::Arc, time::Duration};

use sillon_application::{
    AccountState, Notice, PlaybackSnapshot, playback::PlaybackMode, ports::AuthorizationScope,
};

use super::{Controller, LyricsPanel, Patience};
use crate::{
    BusyState, SettingChange, library::LibraryTab, navigation::Navigation, screen::Region,
    search::SearchTab,
};

const DASHBOARD_URL: &str = "https://developer.spotify.com/dashboard";
/// A client id is this many hexadecimal digits.
const CLIENT_ID_LENGTH: usize = 32;
/// Time left to the answer of the browser to follow the user back into the app.
const ANSWER_DELAY: Duration = Duration::from_secs(3);

impl Controller {
    pub(super) fn set_client_id(&mut self, text: &str) {
        self.client_id = text.trim().into();
        self.sign_in_error = None;
        self.touch(&[Region::Onboarding]);
    }

    pub(super) fn is_client_id_valid(&self) -> bool {
        self.client_id.len() == CLIENT_ID_LENGTH
            && self.client_id.bytes().all(|byte| byte.is_ascii_hexdigit())
    }

    pub(super) fn open_dashboard(&mut self) {
        if let Err(error) = self.cases.browser.open(DASHBOARD_URL) {
            self.sign_in_error = Some(error);
            self.touch(&[Region::Onboarding]);
        }
    }

    /// Asks for an authorization in the browser. Again, when the first page brought nothing back.
    pub(super) fn sign_in(&mut self) {
        self.sign_in_error = None;
        self.patience = Patience::Unlimited;
        self.touch(&[Region::Onboarding]);
        if self.is_client_id_valid() {
            let client_id = self.client_id.to_string();
            self.cases.account.begin(AuthorizationScope::Account { client_id });
        }
    }

    /// The user is back in the app: without news of the browser soon, they are told.
    pub(super) fn expect_answer(&mut self) {
        if self.account == AccountState::Authorizing {
            self.patience = Patience::Until(self.now() + ANSWER_DELAY);
            self.touch(&[Region::Onboarding]);
        }
    }

    pub(super) fn sign_out(&mut self) {
        self.cases.preferences.update(|preferences| preferences.in_app_playback = false);
        let account = Arc::clone(&self.cases.account);
        self.cases.player.leave(move || account.sign_out());
    }

    pub(super) fn account_changed(&mut self, state: AccountState) {
        let before = std::mem::replace(&mut self.account, state);
        let was_signed_in = matches!(before, AccountState::SignedIn(_));
        match self.account {
            AccountState::SignedIn(ref profile) => {
                let owner = Some(profile.id.clone());
                if self.owner != owner {
                    // Someone else: neither their music nor their choice of playing here.
                    self.cases
                        .preferences
                        .update(|preferences| preferences.in_app_playback = false);
                    self.forget_user();
                    self.owner = owner;
                }
                if !was_signed_in {
                    let opted_in = self.cases.preferences.get().in_app_playback;
                    self.choosing = before == AccountState::Authorizing && !opted_in;
                    self.sign_in_error = None;
                    self.sync();
                    self.load_home();
                    self.load_page();
                    self.connect_in_app();
                }
                // Told again when the in-app session opens, or is refused. It does not have to be
                // open yet: a track asked for meanwhile waits for it.
                self.cases.player.set_in_app_enabled(self.cases.native.is_available());
            }
            AccountState::SignedOut if was_signed_in => self.forget_user(),
            AccountState::SignedOut | AccountState::Authorizing => {}
        }
        self.touch(&[Region::Shell, Region::Onboarding, Region::Settings, Region::Home]);
        self.touch(&[Region::Devices, Region::Page, Region::Player]);
    }

    /// Nothing of a user remains on screen for the next one.
    fn forget_user(&mut self) {
        self.cases.player.set_in_app_enabled(false);
        self.cases.player.reset();
        self.navigation = Navigation::default();
        self.choosing = false;
        self.home.page.sections.clear();
        self.home.busy = BusyState::Loading;
        self.search = SearchTab::default();
        self.library = LibraryTab::default();
        self.sync_due = None;
        self.page = None;
        self.visit.0 += 1;
        self.refresh = None;
        self.playback = Arc::new(PlaybackSnapshot::default());
        self.origin = None;
        self.lyrics = LyricsPanel::default();
        self.orders.clear();
        self.devices.devices.clear();
        self.sheet = None;
        self.touch(&[Region::Search, Region::Library, Region::Queue, Region::Lyrics]);
        self.touch(&[Region::Sheet]);
    }

    // --- In-app playback -------------------------------------------------------------------------

    /// The user accepts to play inside Sillon. The first time, they authorize it in the browser.
    pub(super) fn enable_in_app(&mut self) {
        self.choosing = false;
        self.cases.preferences.update(|preferences| preferences.in_app_playback = true);
        if self.cases.player.mode() == PlaybackMode::Remote {
            self.cases.player.set_mode(PlaybackMode::Automatic);
        }
        if self.cases.account.connect_in_app() {
            self.cases.player.set_in_app_enabled(true);
        } else {
            self.cases.account.begin(AuthorizationScope::InAppPlayback);
        }
        self.touch(&[Region::Shell, Region::Onboarding, Region::Settings]);
    }

    /// Opens the in-app session if the user wants one and it is not open yet.
    pub(super) fn connect_in_app(&self) {
        if self.cases.preferences.get().in_app_playback && !self.cases.native.is_connected() {
            self.cases.account.connect_in_app();
        }
    }

    // --- Settings --------------------------------------------------------------------------------

    pub(super) fn change(&mut self, change: SettingChange) {
        let mut audio = self.cases.preferences.get().audio;
        match change {
            SettingChange::Mode(mode) => {
                self.choosing = false;
                self.cases.player.set_mode(mode);
                self.touch(&[Region::Shell, Region::Onboarding, Region::Settings]);
                return;
            }
            SettingChange::Autoplay(on) => {
                self.cases.preferences.update(|preferences| preferences.autoplay = on);
                self.cases.player.set_autoplay(on);
            }
            SettingChange::Language(language) => {
                self.cases.preferences.update(|preferences| preferences.language = language);
            }
            SettingChange::CacheLimitMb(limit) => {
                self.cases.preferences.update(|preferences| preferences.cache_limit_mb = limit);
                self.cases.host.set_cache_limit(limit);
            }
            SettingChange::ClearCache => {
                self.cases.host.clear_caches();
                self.notify(Notice::CacheCleared);
            }
            SettingChange::Quality(quality) => audio.quality = quality,
            SettingChange::Crossfade(duration) => audio.crossfade = duration,
            SettingChange::Normalize(on) => audio.normalize = on,
            SettingChange::Mono(on) => audio.mono = on,
            SettingChange::EqualizerBand { band, gain_db } => {
                audio.equalizer = audio.equalizer.with_band(band, gain_db);
            }
            SettingChange::EqualizerPreset(preset) => audio.equalizer = preset.curve(),
        }
        if audio != self.cases.preferences.get().audio {
            let kept = self.cases.preferences.update(|preferences| preferences.audio = audio);
            self.cases.engine.configure(&kept.audio);
        }
        self.touch(&[Region::Settings]);
    }
}
