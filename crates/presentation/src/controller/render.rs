//! From the state of the controller to the views.

use std::{sync::Arc, time::Duration};

use sillon_application::{AccountState, Output, PlaybackStatus};
use sillon_domain::{EqPreset, MediaUri, PlayContext, QueueEntry, Track};

use super::{Controller, Patience};
use crate::{
    BusyState, DevicesView, HomeSection, HomeSectionKind, HomeView, LyricsView, OnboardingStep,
    OnboardingView, Origin, PlayerView, QueueView, SettingsView, ShellView, TrackRow, ViewUpdate,
    describe::{device_row, home_item, item_card, large, small, track_row},
    page::Page,
    screen::Region,
};

/// Entries shown in the queue: nobody scrolls further, and a long playlist would cost a lot to
/// draw again at every track.
const QUEUE_ROWS: usize = 100;

impl Controller {
    /// Draws the regions that changed and can be seen. The others wait until they can.
    pub(super) fn render(&mut self) {
        if !self.visible {
            return;
        }
        let (queue, lyrics) = (self.navigation.is_queue_open(), self.navigation.is_lyrics_open());
        let seen = |region| match region {
            Region::Queue => queue,
            Region::Lyrics => lyrics,
            _ => true,
        };
        while let Some(region) = self.screen.take_stale(seen) {
            if let Some(update) = self.draw(region) {
                self.screen.show(update);
            }
        }
    }

    fn draw(&self, region: Region) -> Option<ViewUpdate> {
        Some(match region {
            Region::Shell => ViewUpdate::Shell(self.shell_view()),
            Region::Onboarding => ViewUpdate::Onboarding(self.onboarding_view()),
            Region::Home => ViewUpdate::Home(self.home_view()),
            Region::Search => {
                ViewUpdate::Search(self.search.view(self.rows(self.search.tracks().iter())))
            }
            Region::Library => ViewUpdate::Library(self.library.view()),
            Region::Page => self.page_view()?,
            Region::Player => ViewUpdate::Player(self.player_view()),
            Region::Queue => ViewUpdate::Queue(self.queue_view()),
            Region::Lyrics => ViewUpdate::Lyrics(self.lyrics_view()),
            Region::Devices => ViewUpdate::Devices(self.devices_view()),
            Region::Settings => ViewUpdate::Settings(self.settings_view()),
            Region::Sheet => ViewUpdate::Sheet(self.sheet_view()),
            Region::Notice => ViewUpdate::Notice(self.notice.clone()),
        })
    }

    fn rows<'a>(&self, tracks: impl Iterator<Item = &'a Track>) -> Vec<TrackRow> {
        let tracks: Vec<&Track> = tracks.collect();
        let uris: Vec<MediaUri> = tracks.iter().map(|track| track.uri()).collect();
        let liked = self.cases.library.liked(&uris).unwrap_or_default();
        let liked = liked.into_iter().chain(std::iter::repeat(false));
        let current = self.playback.current.as_ref().map(|entry| &entry.track.id);
        tracks
            .into_iter()
            .zip(liked)
            .map(|(track, liked)| track_row(track, liked, current))
            .collect()
    }

    fn shell_view(&self) -> ShellView {
        ShellView {
            signed_in: self.is_signed_in() && !self.choosing,
            tab: self.navigation.tab(),
            page: self.navigation.page().cloned(),
            depth: self.navigation.depth(),
            player_open: self.navigation.is_player_open(),
            queue_open: self.navigation.is_queue_open(),
            lyrics_open: self.navigation.is_lyrics_open(),
            offline: !self.online,
            refreshing: self.refresh.is_some(),
        }
    }

    fn onboarding_view(&self) -> OnboardingView {
        OnboardingView {
            step: match self.account {
                AccountState::SignedOut => OnboardingStep::ClientId,
                AccountState::Authorizing => OnboardingStep::Authorizing,
                AccountState::SignedIn(_) => OnboardingStep::Playback,
            },
            unanswered: self.patience == Patience::Over && self.cases.account.awaits_answer(),
            client_id: Arc::clone(&self.client_id),
            client_id_valid: self.is_client_id_valid(),
            error: self.sign_in_error.clone(),
        }
    }

    fn home_view(&self) -> HomeView {
        use sillon_application::library::HomeSectionKind as Kind;
        let sections = self.home.page.sections.iter().map(|section| HomeSection {
            kind: match section.kind {
                Kind::Resume => HomeSectionKind::Resume,
                Kind::RecentlyPlayed => HomeSectionKind::RecentlyPlayed,
                Kind::OnRepeat => HomeSectionKind::OnRepeat,
                Kind::YourArtists => HomeSectionKind::YourArtists,
                Kind::Rediscover => HomeSectionKind::Rediscover,
            },
            cards: section.items.iter().map(|item| item_card(&home_item(item))).collect(),
        });
        HomeView {
            busy: self.home.busy.clone(),
            hour: self.cases.host.local_hour(),
            user_name: self.user_name(),
            sections: sections.collect(),
        }
    }

    fn user_name(&self) -> Arc<str> {
        match &self.account {
            AccountState::SignedIn(user) => Arc::clone(&user.name),
            _ => Arc::default(),
        }
    }

    fn page_view(&self) -> Option<ViewUpdate> {
        let page = self.page.as_ref()?;
        let saved = page.uri().is_some_and(|uri| self.is_saved(&uri));
        let playing = self.is_active() && self.playback.context.as_ref() == Some(&page.context());
        Some(match page {
            Page::Collection(collection) => {
                let editable = page.item().is_some_and(|item| self.is_editable(&item));
                let rows = self.rows(collection.shown());
                ViewUpdate::Collection(collection.view(rows, saved, editable, playing))
            }
            Page::Artist(artist) => {
                let popular = self.rows(artist.popular().iter());
                ViewUpdate::Artist(artist.view(popular, saved, playing))
            }
        })
    }

    fn is_active(&self) -> bool {
        matches!(self.playback.status, PlaybackStatus::Playing | PlaybackStatus::Buffering)
    }

    // --- Playback --------------------------------------------------------------------------------

    fn player_view(&self) -> PlayerView {
        let playback = &self.playback;
        let Some(entry) = &playback.current else { return PlayerView::default() };
        let (now, track) = (self.now(), &entry.track);
        PlayerView {
            visible: true,
            status: playback.status,
            uri: Some(track.uri()),
            title: Arc::clone(&track.title),
            artists: track.artist_line().into(),
            artwork: large(&track.album.artwork),
            next_artwork: playback
                .upcoming
                .first()
                .and_then(|next| large(&next.track.album.artwork)),
            origin: self.origin_view(),
            position: playback.position_at(now),
            duration: track.duration,
            liked: self.is_saved(&track.uri()),
            shuffled: playback.shuffled,
            repeat: playback.repeat,
            volume: playback.volume,
            device: match &playback.output {
                Output::InApp | Output::Remote(None) => None,
                Output::Remote(Some(device)) => Some(Arc::clone(&device.name)),
            },
            has_lyrics: self.lyrics.track.as_ref() == Some(&track.id)
                && self.lyrics.lyrics.is_some(),
            sleep_minutes: self.sleep_minutes(now),
            capabilities: playback.capabilities,
        }
    }

    /// Rounded up: the timer reads "1" until it stops the music.
    pub(super) fn sleep_minutes(&self, now: Duration) -> Option<u32> {
        let left = self.playback.sleep_at?.saturating_sub(now);
        Some(left.as_secs_f64().div_euclid(60.0) as u32 + u32::from(left.as_secs() % 60 > 0))
    }

    fn origin_view(&self) -> Origin {
        let Some(context) = &self.playback.context else { return Origin::None };
        let remembered = self.origin.as_ref().filter(|(known, _)| known == context);
        if let Some((_, name)) = remembered {
            return Origin::Named(Arc::clone(name));
        }
        // Started before Sillon did, or from another player.
        let current = self.playback.current.as_ref().map(|entry| &entry.track);
        let name = match context {
            PlayContext::LikedTracks => return Origin::LikedTracks,
            PlayContext::Radio(_) => return Origin::Radio,
            PlayContext::Tracks => None,
            PlayContext::Album(id) => current
                .filter(|track| track.album.id == *id)
                .map(|track| Arc::clone(&track.album.title)),
            PlayContext::Artist(id) => current
                .and_then(|track| track.artists.iter().find(|artist| artist.id == *id))
                .map(|artist| Arc::clone(&artist.name)),
            PlayContext::Playlist(id) => {
                let mut known = self.library.playlists().iter();
                known.find(|playlist| playlist.id == *id).map(|it| Arc::clone(&it.name))
            }
        };
        name.map_or(Origin::None, Origin::Named)
    }

    fn queue_view(&self) -> QueueView {
        let playback = &self.playback;
        let shown = &playback.upcoming[..playback.upcoming.len().min(QUEUE_ROWS)];
        let (manual, following) = shown.split_at(playback.manual_len.min(shown.len()));
        let rows = |entries: &[QueueEntry]| {
            let rows = self.rows(entries.iter().map(|entry| &*entry.track));
            entries.iter().map(|entry| entry.id).zip(rows).collect()
        };
        QueueView {
            current: self.rows(playback.current.iter().map(|entry| &*entry.track)).pop(),
            manual: rows(manual),
            following: rows(following),
            origin: self.origin_view(),
            editable: playback.capabilities.edit_queue,
        }
    }

    fn lyrics_view(&self) -> LyricsView {
        let busy = self.lyrics.busy.clone();
        let Some(lyrics) = &self.lyrics.lyrics else {
            return LyricsView { busy, ..LyricsView::default() };
        };
        let starts = lyrics.lines().iter().map(|line| line.start);
        LyricsView {
            busy,
            lines: lyrics.lines().iter().map(|line| Arc::clone(&line.text)).collect(),
            starts: if lyrics.is_synced() { starts.collect() } else { Arc::default() },
            active: lyrics.active_line(self.playback.position_at(self.now())),
            provider: lyrics.provider().into(),
        }
    }

    fn devices_view(&self) -> DevicesView {
        let ready = self.cases.native.is_connected() && !self.cases.player.is_in_app_refused();
        let mut devices: Vec<_> = self.devices.devices.iter().map(device_row).collect();
        // The list is a moment old, the output is not.
        let active = match &self.playback.output {
            Output::Remote(device) => device.as_ref().map(|device| &device.id),
            Output::InApp => None,
        };
        for device in &mut devices {
            device.active = active == Some(&device.id);
        }
        DevicesView {
            busy: if devices.is_empty() { self.devices.busy.clone() } else { BusyState::Ready },
            here: ready.then_some(self.playback.output == Output::InApp),
            devices,
        }
    }

    // --- Settings --------------------------------------------------------------------------------

    fn settings_view(&self) -> SettingsView {
        let preferences = self.cases.preferences.get();
        let audio = preferences.audio;
        SettingsView {
            user_name: self.user_name(),
            avatar: match &self.account {
                AccountState::SignedIn(user) => small(&user.artwork),
                _ => None,
            },
            mode: self.cases.player.mode(),
            in_app_enabled: preferences.in_app_playback,
            in_app_refused: self.cases.player.is_in_app_refused(),
            quality: audio.quality,
            crossfade: audio.crossfade,
            normalize: audio.normalize,
            mono: audio.mono,
            autoplay: preferences.autoplay,
            preset: EqPreset::matching(&audio.equalizer),
            equalizer: audio.equalizer,
            language: preferences.language,
            cache_limit_mb: preferences.cache_limit_mb,
            version: env!("CARGO_PKG_VERSION"),
        }
    }
}
