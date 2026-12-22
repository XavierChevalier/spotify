//! Invented music. None of these artists, records or words exist.

use std::{
    collections::BTreeSet,
    io::Cursor,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use image::{ImageFormat, Rgb, RgbImage};
use sillon_application::{
    Capabilities, PlaybackStatus,
    account::Language,
    playback::PlaybackMode,
    ports::{ArtworkSource, AudioQuality},
};
use sillon_domain::{AlbumKind, DeviceKind, EntryId, EqualizerCurve, MediaUri, RepeatMode};
use sillon_presentation::{
    ArtistView, BusyState, Card, CardShape, CollectionHeader, CollectionKind, CollectionView,
    DeviceRow, DevicesView, HomeSection, HomeSectionKind, HomeView, ItemAction, LibraryItem,
    LibraryView, LyricsView, MenuEntry, Origin, PlayerView, QueueView, SearchView, SettingsView,
    SheetView, Subtitle, TrackRow, TrackState,
};

/// Draws a pattern for each address, at once, as large as the service does when the address says
/// "full size".
#[derive(Default)]
pub struct Covers {
    unreachable: AtomicBool,
    lost: Mutex<BTreeSet<String>>,
    requests: Mutex<Vec<String>>,
}

impl Covers {
    pub fn set_reachable(&self, reachable: bool) {
        self.unreachable.store(!reachable, Ordering::Relaxed);
    }

    /// The only pictures that cannot be had.
    pub fn lose(&self, urls: &[&str]) {
        *self.lost.lock().unwrap() = urls.iter().map(|url| (*url).to_owned()).collect();
    }

    /// Addresses asked for since the last call, in order.
    pub fn requests(&self) -> Vec<String> {
        std::mem::take(&mut self.requests.lock().unwrap())
    }

    /// The same, whatever the order and the number of times.
    pub fn requested(&self) -> BTreeSet<String> {
        self.requests().into_iter().collect()
    }
}

impl ArtworkSource for Covers {
    fn request(&self, url: &str, done: Box<dyn FnOnce(Option<Vec<u8>>) + Send>) {
        self.requests.lock().unwrap().push(url.to_owned());
        let missing =
            self.unreachable.load(Ordering::Relaxed) || self.lost.lock().unwrap().contains(url);
        done((!missing).then(|| cover(url)));
    }
}

fn cover(url: &str) -> Vec<u8> {
    let side = if url.contains("full size") { 300 } else { 160 };
    let seed = url.bytes().fold(7_u32, |seed, byte| seed.wrapping_mul(31) ^ u32::from(byte));
    let [red, green, blue, width] = seed.wrapping_mul(2_654_435_761).to_be_bytes();
    let width = 14 + u32::from(width % 5) * 6;
    let picture = RgbImage::from_fn(side, side, |x, y| {
        let band = if seed.is_multiple_of(2) { x + y } else { y + (x / 8) * 3 };
        let light = if (band / width).is_multiple_of(2) { 3 } else { 5 };
        Rgb([red, green, blue].map(|channel| 30 + channel / 8 * light))
    });
    let mut bytes = Cursor::new(Vec::new());
    picture.write_to(&mut bytes, ImageFormat::Png).unwrap();
    bytes.into_inner()
}

fn album_subtitle(artists: &str, year: u16) -> Subtitle {
    Subtitle::Album { kind: AlbumKind::Album, artists: artists.into(), year: Some(year) }
}

pub fn album(title: &str, artist: &str) -> Card {
    Card {
        uri: MediaUri::Album(title.into()),
        title: title.into(),
        subtitle: album_subtitle(artist, 2024),
        artwork: Some(title.into()),
        shape: CardShape::Square,
    }
}

fn artist(name: &str) -> Card {
    Card {
        uri: MediaUri::Artist(name.into()),
        title: name.into(),
        subtitle: Subtitle::Artist,
        artwork: Some(name.into()),
        shape: CardShape::Round,
    }
}

fn playlist(name: &str) -> Card {
    Card {
        uri: MediaUri::Playlist(name.into()),
        title: name.into(),
        subtitle: Subtitle::Playlist { owner: "Camille".into() },
        artwork: Some(name.into()),
        shape: CardShape::Square,
    }
}

const TITLES: [(&str, &str, &str); 7] = [
    ("Ligne d’eau", "Ondine Varel", "3:12"),
    ("Marées basses", "Ondine Varel", "3:37"),
    ("Sel gris", "Ondine Varel, Kora Lindqvar", "4:05"),
    ("La digue", "Ondine Varel", "2:58"),
    ("Estran", "Ondine Varel", "5:21"),
    ("Un titre bien trop long pour tenir sur une seule ligne", "Ondine Varel", "3:44"),
    ("Retour du large", "Ondine Varel", "4:18"),
];

/// The second one is playing, the fifth cannot be played.
pub fn tracks() -> Vec<TrackRow> {
    let row = |(index, (title, artists, duration)): (usize, &(&str, &str, &str))| TrackRow {
        uri: MediaUri::Track(format!("track{index}").as_str().into()),
        title: (*title).into(),
        artists: (*artists).into(),
        artwork: None,
        number: u16::try_from(index + 1).unwrap(),
        duration: (*duration).into(),
        explicit: index == 2,
        liked: index % 3 == 1,
        state: match index {
            1 => TrackState::Current,
            4 => TrackState::Unplayable,
            _ => TrackState::Idle,
        },
    };
    TITLES.iter().enumerate().map(row).collect()
}

fn with_covers(rows: Vec<TrackRow>) -> Vec<TrackRow> {
    rows.into_iter().map(|row| TrackRow { artwork: Some(row.title.clone()), ..row }).collect()
}

pub fn home() -> HomeView {
    let resume = vec![
        album("Salins", "Ondine Varel"),
        playlist("Pour courir tôt"),
        artist("Ondine Varel"),
        album("Phare éteint", "Ondine Varel"),
        album("Verre dépoli", "Kora Lindqvar"),
        artist("Kora Lindqvar"),
    ];
    let recent = vec![
        album("Un été immobile", "Théo Lamarque"),
        album("Verre dépoli", "Kora Lindqvar"),
        album("Salins", "Ondine Varel"),
    ];
    let artists = vec![artist("Ondine Varel"), artist("Kora Lindqvar"), artist("Théo Lamarque")];
    HomeView {
        hour: 9,
        user_name: "Camille".into(),
        sections: vec![
            HomeSection { kind: HomeSectionKind::Resume, cards: resume },
            HomeSection { kind: HomeSectionKind::RecentlyPlayed, cards: recent },
            HomeSection { kind: HomeSectionKind::YourArtists, cards: artists },
        ],
        ..HomeView::default()
    }
}

pub fn search() -> SearchView {
    SearchView {
        query: "mar".into(),
        best: Some(album("Marées", "Ondine Varel")),
        tracks: with_covers(tracks().into_iter().take(3).collect()),
        cards: vec![artist("Théo Lamarque"), album("Un été immobile", "Théo Lamarque")],
        ..SearchView::default()
    }
}

pub fn recent_searches() -> SearchView {
    SearchView {
        recent: ["ondine", "verre dépoli", "courir"].map(Into::into).to_vec(),
        ..SearchView::default()
    }
}

pub fn library() -> LibraryView {
    let mut items = vec![LibraryItem::LikedTracks { count: 1_284 }];
    items.extend(
        [
            playlist("Pour courir tôt"),
            album("Salins", "Ondine Varel"),
            artist("Kora Lindqvar"),
            album("Un été immobile", "Théo Lamarque"),
            album("Verre dépoli", "Kora Lindqvar"),
            artist("Théo Lamarque"),
        ]
        .map(LibraryItem::Card),
    );
    LibraryView { items, ..LibraryView::default() }
}

pub fn collection() -> CollectionView {
    CollectionView {
        header: CollectionHeader {
            kind: CollectionKind::Album,
            uri: Some(MediaUri::Album("salins".into())),
            title: "Salins".into(),
            subtitle: album_subtitle("Ondine Varel", 2024),
            artwork: Some("Salins".into()),
            track_count: 7,
            total: Duration::from_mins(27),
            saved: true,
            ..CollectionHeader::default()
        },
        tracks: tracks().into(),
        playing: true,
        ..CollectionView::default()
    }
}

/// A playlist of the user: its rows have covers and can be moved.
pub fn own_playlist() -> CollectionView {
    let album = collection();
    CollectionView {
        header: CollectionHeader {
            kind: CollectionKind::Playlist,
            uri: Some(MediaUri::Playlist("run".into())),
            title: "Pour courir tôt".into(),
            subtitle: Subtitle::Playlist { owner: "Camille".into() },
            description: "Rien au-dessus de six heures.".into(),
            artwork: Some("Pour courir tôt".into()),
            editable: true,
            ..album.header
        },
        tracks: with_covers(tracks()).into(),
        ..album
    }
}

/// A playlist whose name and description take several lines.
pub fn wordy_playlist() -> CollectionView {
    let mut playlist = own_playlist();
    playlist.header.title = "Un titre bien trop long pour tenir sur une seule ligne".into();
    playlist.header.description =
        "Des morceaux inventés pour marcher longtemps, sans jamais regarder l’heure, jusqu’à ce \
         que la pluie s’arrête ou que la batterie se vide."
            .into();
    playlist
}

pub fn artist_page() -> ArtistView {
    ArtistView {
        uri: Some(MediaUri::Artist("ondine".into())),
        name: "Ondine Varel".into(),
        artwork: Some("Ondine Varel".into()),
        followed: true,
        popular: with_covers(tracks().into_iter().take(4).collect()),
        albums: vec![album("Salins", "Ondine Varel"), album("Phare éteint", "Ondine Varel")],
        related: vec![artist("Kora Lindqvar"), artist("Théo Lamarque")],
        ..ArtistView::default()
    }
}

/// What is known of an artist before their music comes.
pub fn awaited_artist() -> ArtistView {
    let nothing = ArtistView { busy: BusyState::Loading, ..ArtistView::default() };
    let ArtistView { uri, name, artwork, followed, .. } = artist_page();
    ArtistView { uri, name, artwork, followed, ..nothing }
}

/// An artist with a long discography.
pub fn prolific_artist() -> ArtistView {
    let records = (0..200).map(|number| album(&format!("full size {number}"), "Ondine Varel"));
    ArtistView { albums: records.collect(), ..artist_page() }
}

pub fn player() -> PlayerView {
    PlayerView {
        visible: true,
        status: PlaybackStatus::Playing,
        uri: Some(MediaUri::Track("track1".into())),
        title: "Marées basses".into(),
        artists: "Ondine Varel".into(),
        artwork: Some("Salins".into()),
        next_artwork: Some("Phare éteint".into()),
        origin: Origin::Named("Salins".into()),
        position: Duration::from_secs(91),
        duration: Duration::from_secs(217),
        liked: true,
        shuffled: true,
        repeat: RepeatMode::Off,
        volume: Some(60),
        device: None,
        has_lyrics: true,
        sleep_minutes: None,
        capabilities: Capabilities { edit_queue: true, ..Capabilities::default() },
    }
}

/// Entries 1 and 2 were added by hand.
pub fn queue() -> QueueView {
    let mut rows = with_covers(tracks()).into_iter().filter(|row| row.state == TrackState::Idle);
    let mut entry = |id| (EntryId(id), rows.next().unwrap());
    QueueView {
        manual: vec![entry(1), entry(2)],
        following: vec![entry(3), entry(4), entry(5)],
        current: with_covers(tracks()).into_iter().nth(1),
        origin: Origin::Named("Salins".into()),
        editable: true,
    }
}

pub fn lyrics() -> LyricsView {
    let lines = [
        "Première ligne inventée",
        "Une deuxième, plus longue, pour voir comment elle passe à la ligne",
        "La troisième",
        "Celle qui est chantée",
        "La cinquième",
        "La sixième",
        "Et la dernière",
    ];
    LyricsView {
        lines: lines.map(Into::into).into(),
        starts: (0..7).map(|line| Duration::from_secs(20 + line * 5)).collect(),
        active: Some(3),
        provider: "Exemple".into(),
        ..LyricsView::default()
    }
}

/// Too long for one screen.
pub fn long_lyrics(active: Option<usize>) -> LyricsView {
    LyricsView {
        lines: (0..40).map(|number| format!("Vers inventé {number}").into()).collect(),
        starts: (0..40).map(|line| Duration::from_secs(20 + line * 5)).collect(),
        active,
        ..LyricsView::default()
    }
}

pub fn devices() -> DevicesView {
    let device =
        |name: &str, kind, active| DeviceRow { id: name.into(), name: name.into(), kind, active };
    DevicesView {
        busy: BusyState::Ready,
        here: Some(false),
        devices: vec![
            device("Cuisine", DeviceKind::Speaker, true),
            device("Ordinateur", DeviceKind::Computer, false),
        ],
    }
}

pub fn actions() -> SheetView {
    let entry = |action| MenuEntry { active: action == ItemAction::ToggleLike, action };
    SheetView::Actions {
        item: album("Marées basses", "Ondine Varel"),
        entries: [
            ItemAction::PlayNext,
            ItemAction::AddToQueue,
            ItemAction::ToggleLike,
            ItemAction::AddToPlaylist,
            ItemAction::StartRadio,
            ItemAction::GoToArtist,
        ]
        .map(entry)
        .to_vec(),
    }
}

pub fn settings(language: Language) -> SettingsView {
    SettingsView {
        user_name: "Camille".into(),
        avatar: None,
        mode: PlaybackMode::Automatic,
        in_app_enabled: true,
        in_app_refused: false,
        quality: AudioQuality::High,
        crossfade: Duration::from_secs(5),
        normalize: true,
        mono: false,
        autoplay: true,
        equalizer: EqualizerCurve::default(),
        preset: None,
        language,
        cache_limit_mb: 512,
        version: "0.0.0",
    }
}
