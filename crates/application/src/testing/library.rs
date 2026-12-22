//! A simulated account: library, playlists and listening history behind one consistent state.

use std::{
    collections::{HashMap, VecDeque},
    fmt,
    hash::Hash,
    sync::Arc,
};

use parking_lot::Mutex;
use sillon_domain::{
    Album, AlbumId, Artist, ArtistId, MediaUri, Playlist, PlaylistId, Track, TrackId, UserProfile,
    UserRef,
};

use super::sample;
use crate::ports::{
    AccessTokens, Cursor, History, Page, PlaylistEditor, PortError, PortResult, RemoteLibrary,
    TimeRange,
};

type Hook = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Line {
    calls: usize,
    failure: Option<PortError>,
    failures: VecDeque<PortError>,
    before: VecDeque<Hook>,
    during: VecDeque<Hook>,
}

/// How a simulated service behaves, call by call: failures on demand, things that happen while an
/// answer travels, and how many requests were made.
pub struct Script<K>(Mutex<HashMap<K, Line>>);

impl<K> Default for Script<K> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<K> fmt::Debug for Script<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Script")
    }
}

impl<K: Copy + Eq + Hash> Script<K> {
    /// Every later `call` fails, until [`recover`](Self::recover).
    pub fn fail(&self, call: K, error: PortError) {
        self.0.lock().entry(call).or_default().failure = Some(error);
    }

    /// The next `call` fails, the following ones do not.
    pub fn fail_once(&self, call: K, error: PortError) {
        self.0.lock().entry(call).or_default().failures.push_back(error);
    }

    pub fn recover(&self) {
        for line in self.0.lock().values_mut() {
            line.failure = None;
            line.failures.clear();
        }
    }

    /// Runs `hook` when the next `call` leaves: the service has not heard of it yet.
    pub fn before(&self, call: K, hook: impl FnOnce() + Send + 'static) {
        self.0.lock().entry(call).or_default().before.push_back(Box::new(hook));
    }

    /// Runs `hook` during the next `call`: the service has answered, the caller does not know yet.
    pub fn during(&self, call: K, hook: impl FnOnce() + Send + 'static) {
        self.0.lock().entry(call).or_default().during.push_back(Box::new(hook));
    }

    /// How many times `call` was made, failures included.
    pub fn calls(&self, call: K) -> usize {
        self.0.lock().get(&call).map_or(0, |line| line.calls)
    }

    /// Plays one call. `work` is what the service does when nothing makes it fail.
    pub(super) fn play<T>(&self, call: K, work: impl FnOnce() -> PortResult<T>) -> PortResult<T> {
        let (failure, before, during) = {
            let mut lines = self.0.lock();
            let line = lines.entry(call).or_default();
            line.calls += 1;
            let failure = line.failures.pop_front().or_else(|| line.failure.clone());
            (failure, line.before.pop_front(), line.during.pop_front())
        };
        if let Some(hook) = before {
            hook();
        }
        let answer = failure.map_or_else(work, Err);
        if let Some(hook) = during {
            hook();
        }
        answer
    }
}

/// Requests the simulated account answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryCall {
    Profile,
    LikedTracks,
    Albums,
    Artists,
    Playlists,
    Add,
    Remove,
    Contains,
    CreatePlaylist,
    RenamePlaylist,
    AppendTracks,
    RemoveTracks,
    MoveTrack,
    RecentlyPlayed,
    TopTracks,
    TopArtists,
}

struct Account {
    profile: UserProfile,
    page_size: usize,
    /// Entries counted in every total but never described.
    unlisted: usize,
    known_tracks: HashMap<TrackId, Track>,
    known_albums: HashMap<AlbumId, Album>,
    known_artists: HashMap<ArtistId, Artist>,
    known_playlists: HashMap<PlaylistId, Playlist>,
    tracks: Vec<Track>,
    albums: Vec<Album>,
    artists: Vec<Artist>,
    playlists: Vec<Playlist>,
    playlist_tracks: HashMap<PlaylistId, Vec<Track>>,
    recently_played: Vec<Track>,
    top_tracks: HashMap<TimeRange, Vec<Track>>,
    top_artists: HashMap<TimeRange, Vec<Artist>>,
    /// Makes ids and snapshots unique.
    revision: u32,
}

/// The library, the playlists and the history of one simulated account.
///
/// Whatever is written through [`RemoteLibrary`] and [`PlaylistEditor`] is read back through them.
/// Liking something the account never heard of creates it as the [`sample`] of that id.
pub struct FakeRemoteLibrary {
    account: Mutex<Account>,
    tokens: Mutex<Option<Arc<dyn AccessTokens>>>,
    pub script: Script<LibraryCall>,
}

impl fmt::Debug for FakeRemoteLibrary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FakeRemoteLibrary")
    }
}

impl Default for FakeRemoteLibrary {
    fn default() -> Self {
        Self {
            account: Mutex::new(Account {
                profile: sample::user(),
                page_size: 50,
                unlisted: 0,
                known_tracks: HashMap::new(),
                known_albums: HashMap::new(),
                known_artists: HashMap::new(),
                known_playlists: HashMap::new(),
                tracks: Vec::new(),
                albums: Vec::new(),
                artists: Vec::new(),
                playlists: Vec::new(),
                playlist_tracks: HashMap::new(),
                recently_played: Vec::new(),
                top_tracks: HashMap::new(),
                top_artists: HashMap::new(),
                revision: 0,
            }),
            tokens: Mutex::default(),
            script: Script::default(),
        }
    }
}

// --- What the test sets up and reads back ----------------------------------------------------

impl FakeRemoteLibrary {
    /// Requires a valid access token for every request, like the real service.
    pub fn require_tokens(&self, tokens: Arc<dyn AccessTokens>) {
        *self.tokens.lock() = Some(tokens);
    }

    pub fn set_profile(&self, profile: UserProfile) {
        self.account.lock().profile = profile;
    }

    pub fn set_page_size(&self, size: usize) {
        self.account.lock().page_size = size.max(1);
    }

    /// Totals now count `count` entries that no page describes, as the real service does for what
    /// left the catalog.
    pub fn set_unlisted(&self, count: usize) {
        self.account.lock().unlisted = count;
    }

    pub fn set_liked(&self, tracks: Vec<Track>) {
        let mut account = self.account.lock();
        account.known_tracks.extend(tracks.iter().map(|track| (track.id.clone(), track.clone())));
        account.tracks = tracks;
    }

    pub fn set_albums(&self, albums: Vec<Album>) {
        let mut account = self.account.lock();
        account.known_albums.extend(albums.iter().map(|album| (album.id.clone(), album.clone())));
        account.albums = albums;
    }

    pub fn set_artists(&self, artists: Vec<Artist>) {
        let mut account = self.account.lock();
        account.known_artists.extend(artists.iter().map(|one| (one.id.clone(), one.clone())));
        account.artists = artists;
    }

    pub fn set_playlists(&self, playlists: Vec<Playlist>) {
        let mut account = self.account.lock();
        account.known_playlists.extend(playlists.iter().map(|one| (one.id.clone(), one.clone())));
        account.playlists = playlists;
    }

    /// Fills a playlist set by [`set_playlists`](Self::set_playlists), as if from another app.
    pub fn set_playlist_tracks(&self, id: &PlaylistId, tracks: Vec<Track>) {
        self.account.lock().rewrite(id, tracks);
    }

    pub fn set_recently_played(&self, tracks: Vec<Track>) {
        self.account.lock().recently_played = tracks;
    }

    pub fn set_top_tracks(&self, range: TimeRange, tracks: Vec<Track>) {
        self.account.lock().top_tracks.insert(range, tracks);
    }

    pub fn set_top_artists(&self, range: TimeRange, artists: Vec<Artist>) {
        self.account.lock().top_artists.insert(range, artists);
    }

    pub fn liked(&self) -> Vec<Track> {
        self.account.lock().tracks.clone()
    }

    /// Whether the account holds this item, whatever its kind.
    pub fn holds(&self, uri: &MediaUri) -> bool {
        self.account.lock().holds(uri)
    }

    pub fn playlist(&self, id: &PlaylistId) -> Option<Playlist> {
        self.account.lock().playlists.iter().find(|playlist| playlist.id == *id).cloned()
    }

    pub fn playlist_tracks(&self, id: &PlaylistId) -> Vec<Track> {
        self.account.lock().playlist_tracks.get(id).cloned().unwrap_or_default()
    }

    fn answer<T>(
        &self,
        call: LibraryCall,
        work: impl FnOnce(&mut Account) -> PortResult<T>,
    ) -> PortResult<T> {
        let tokens = self.tokens.lock().clone();
        if let Some(tokens) = tokens {
            tokens.access_token()?;
        }
        self.script.play(call, || work(&mut self.account.lock()))
    }
}

// --- What the service does -------------------------------------------------------------------

fn put_first<T>(items: &mut Vec<T>, item: T, same: impl Fn(&T) -> bool) {
    if !items.iter().any(same) {
        items.insert(0, item);
    }
}

impl Account {
    fn page<T: Clone>(&self, items: &[T], cursor: Option<&Cursor>) -> PortResult<Page<T>> {
        let start = cursor
            .map_or(Ok(0), |cursor| cursor.0.parse::<usize>())
            .map_err(|_| PortError::Protocol("unknown cursor".into()))?;
        let end = (start + self.page_size).min(items.len());
        Ok(Page {
            items: items.get(start..end).unwrap_or_default().to_vec(),
            next: (end < items.len()).then(|| Cursor(end.to_string())),
            total: Some((items.len() + self.unlisted) as u32),
        })
    }

    fn track(&self, id: &TrackId) -> Track {
        self.known_tracks.get(id).cloned().unwrap_or_else(|| sample::track(id.as_str()))
    }

    fn holds(&self, uri: &MediaUri) -> bool {
        match uri {
            MediaUri::Track(id) => self.tracks.iter().any(|track| track.id == *id),
            MediaUri::Album(id) => self.albums.iter().any(|album| album.id == *id),
            MediaUri::Artist(id) => self.artists.iter().any(|artist| artist.id == *id),
            MediaUri::Playlist(id) => self.playlists.iter().any(|playlist| playlist.id == *id),
        }
    }

    fn add(&mut self, uri: &MediaUri) {
        match uri {
            MediaUri::Track(id) => {
                let track = self.track(id);
                put_first(&mut self.tracks, track, |other| other.id == *id);
            }
            MediaUri::Album(id) => {
                let known = self.known_albums.get(id).cloned();
                let album = known.unwrap_or_else(|| sample::album(id.as_str()));
                put_first(&mut self.albums, album, |other| other.id == *id);
            }
            MediaUri::Artist(id) => {
                let known = self.known_artists.get(id).cloned();
                let artist = known.unwrap_or_else(|| sample::artist(id.as_str()));
                put_first(&mut self.artists, artist, |other| other.id == *id);
            }
            MediaUri::Playlist(id) => {
                let known = self.known_playlists.get(id).cloned();
                let playlist = known.unwrap_or_else(|| sample::playlist(id.as_str()));
                put_first(&mut self.playlists, playlist, |other| other.id == *id);
            }
        }
    }

    fn remove(&mut self, uri: &MediaUri) {
        match uri {
            MediaUri::Track(id) => self.tracks.retain(|track| track.id != *id),
            MediaUri::Album(id) => self.albums.retain(|album| album.id != *id),
            MediaUri::Artist(id) => self.artists.retain(|artist| artist.id != *id),
            MediaUri::Playlist(id) => self.playlists.retain(|playlist| playlist.id != *id),
        }
    }

    fn next_revision(&mut self) -> u32 {
        self.revision += 1;
        self.revision
    }

    fn editable(&mut self, id: &PlaylistId) -> PortResult<&mut Playlist> {
        let user = self.profile.id.clone();
        let found = self.playlists.iter_mut().find(|playlist| playlist.id == *id);
        let playlist = found.ok_or(PortError::NotFound)?;
        if playlist.is_editable_by(&user) { Ok(playlist) } else { Err(PortError::Forbidden) }
    }

    fn rewrite(&mut self, id: &PlaylistId, tracks: Vec<Track>) {
        let snapshot = format!("snapshot-{}", self.next_revision());
        if let Some(playlist) = self.playlists.iter_mut().find(|playlist| playlist.id == *id) {
            playlist.total_tracks = tracks.len() as u32;
            playlist.snapshot = snapshot.into();
        }
        self.playlist_tracks.insert(id.clone(), tracks);
    }
}

impl RemoteLibrary for FakeRemoteLibrary {
    fn profile(&self) -> PortResult<UserProfile> {
        self.answer(LibraryCall::Profile, |account| Ok(account.profile.clone()))
    }

    fn liked_tracks(&self, cursor: Option<&Cursor>) -> PortResult<Page<Track>> {
        self.answer(LibraryCall::LikedTracks, |all| all.page(&all.tracks, cursor))
    }

    fn saved_albums(&self, cursor: Option<&Cursor>) -> PortResult<Page<Album>> {
        self.answer(LibraryCall::Albums, |all| all.page(&all.albums, cursor))
    }

    fn followed_artists(&self, cursor: Option<&Cursor>) -> PortResult<Page<Artist>> {
        self.answer(LibraryCall::Artists, |all| all.page(&all.artists, cursor))
    }

    fn playlists(&self, cursor: Option<&Cursor>) -> PortResult<Page<Playlist>> {
        self.answer(LibraryCall::Playlists, |all| all.page(&all.playlists, cursor))
    }

    fn add(&self, uris: &[MediaUri]) -> PortResult<()> {
        self.answer(LibraryCall::Add, |account| {
            for uri in uris {
                account.add(uri);
            }
            Ok(())
        })
    }

    fn remove(&self, uris: &[MediaUri]) -> PortResult<()> {
        self.answer(LibraryCall::Remove, |account| {
            for uri in uris {
                account.remove(uri);
            }
            Ok(())
        })
    }

    fn contains(&self, uris: &[MediaUri]) -> PortResult<Vec<bool>> {
        self.answer(LibraryCall::Contains, |account| {
            Ok(uris.iter().map(|uri| account.holds(uri)).collect())
        })
    }
}

impl PlaylistEditor for FakeRemoteLibrary {
    fn create(&self, name: &str, description: &str) -> PortResult<Playlist> {
        self.answer(LibraryCall::CreatePlaylist, |account| {
            let revision = account.next_revision();
            let playlist = Playlist {
                name: name.into(),
                description: description.into(),
                owner: UserRef {
                    id: account.profile.id.clone(),
                    name: Arc::clone(&account.profile.name),
                },
                ..sample::playlist(&format!("created{revision}"))
            };
            account.known_playlists.insert(playlist.id.clone(), playlist.clone());
            account.playlists.insert(0, playlist.clone());
            Ok(playlist)
        })
    }

    fn update_details(&self, id: &PlaylistId, name: &str, description: &str) -> PortResult<()> {
        self.answer(LibraryCall::RenamePlaylist, |account| {
            let playlist = account.editable(id)?;
            playlist.name = name.into();
            playlist.description = description.into();
            Ok(())
        })
    }

    fn append(&self, id: &PlaylistId, tracks: &[MediaUri]) -> PortResult<()> {
        self.answer(LibraryCall::AppendTracks, |account| {
            account.editable(id)?;
            let mut content = account.playlist_tracks.remove(id).unwrap_or_default();
            for uri in tracks {
                let MediaUri::Track(track) = uri else {
                    return Err(PortError::Protocol("only tracks can be added".into()));
                };
                content.push(account.track(track));
            }
            account.rewrite(id, content);
            Ok(())
        })
    }

    fn remove(&self, id: &PlaylistId, tracks: &[MediaUri]) -> PortResult<()> {
        self.answer(LibraryCall::RemoveTracks, |account| {
            account.editable(id)?;
            let mut content = account.playlist_tracks.remove(id).unwrap_or_default();
            content.retain(|track| !tracks.contains(&track.uri()));
            account.rewrite(id, content);
            Ok(())
        })
    }

    fn move_track(&self, id: &PlaylistId, from: usize, to: usize) -> PortResult<()> {
        self.answer(LibraryCall::MoveTrack, |account| {
            account.editable(id)?;
            let mut content = account.playlist_tracks.get(id).cloned().unwrap_or_default();
            if from.max(to) >= content.len() {
                return Err(PortError::Protocol("index out of range".into()));
            }
            let track = content.remove(from);
            content.insert(to, track);
            account.rewrite(id, content);
            Ok(())
        })
    }
}

impl History for FakeRemoteLibrary {
    fn recently_played(&self) -> PortResult<Vec<Track>> {
        self.answer(LibraryCall::RecentlyPlayed, |account| Ok(account.recently_played.clone()))
    }

    fn top_tracks(&self, range: TimeRange) -> PortResult<Vec<Track>> {
        self.answer(LibraryCall::TopTracks, |account| {
            Ok(account.top_tracks.get(&range).cloned().unwrap_or_default())
        })
    }

    fn top_artists(&self, range: TimeRange) -> PortResult<Vec<Artist>> {
        self.answer(LibraryCall::TopArtists, |account| {
            Ok(account.top_artists.get(&range).cloned().unwrap_or_default())
        })
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn read_all(remote: &FakeRemoteLibrary) -> Vec<Track> {
        let mut all = Vec::new();
        let mut cursor = None;
        loop {
            let page = remote.liked_tracks(cursor.as_ref()).unwrap();
            all.extend(page.items);
            match page.next {
                Some(next) => cursor = Some(next),
                None => return all,
            }
        }
    }

    proptest! {
        #[test]
        fn paging_returns_every_item_once(count in 0usize..30, size in 1usize..12) {
            let remote = FakeRemoteLibrary::default();
            let tracks: Vec<_> = (0..count).map(|i| sample::track(&i.to_string())).collect();
            remote.set_liked(tracks.clone());
            remote.set_page_size(size);
            prop_assert_eq!(read_all(&remote), tracks);
        }
    }

    #[test]
    fn what_is_added_is_read_back_until_removed() {
        let remote = FakeRemoteLibrary::default();
        let uris = ["spotify:track:a", "spotify:album:b", "spotify:artist:c", "spotify:playlist:d"]
            .map(|uri| uri.parse().unwrap());
        RemoteLibrary::add(&remote, &uris).unwrap();
        assert_eq!(remote.contains(&uris).unwrap(), [true; 4]);
        RemoteLibrary::remove(&remote, &uris[..1]).unwrap();
        assert_eq!(remote.contains(&uris).unwrap(), [false, true, true, true]);
        assert_eq!(remote.saved_albums(None).unwrap().items, [sample::album("b")]);
    }

    #[test]
    fn editing_a_playlist_changes_its_content_and_its_snapshot() {
        let remote = FakeRemoteLibrary::default();
        let playlist = remote.create("Evening", "").unwrap();
        let uris = sample::tracks("a b a c").iter().map(Track::uri).collect::<Vec<_>>();
        remote.append(&playlist.id, &uris).unwrap();
        remote.move_track(&playlist.id, 3, 0).unwrap();
        PlaylistEditor::remove(&remote, &playlist.id, &uris[..1]).unwrap();
        assert_eq!(remote.playlist_tracks(&playlist.id), sample::tracks("c b"));
        let edited = remote.playlist(&playlist.id).unwrap();
        assert_eq!(edited.total_tracks, 2);
        assert_ne!(edited.snapshot, playlist.snapshot);
    }

    #[test]
    fn a_playlist_of_someone_else_cannot_be_edited() {
        let remote = FakeRemoteLibrary::default();
        let mut playlist = sample::playlist("theirs");
        playlist.owner.id = "ana".into();
        remote.set_playlists(vec![playlist.clone()]);
        assert_eq!(remote.append(&playlist.id, &[]), Err(PortError::Forbidden));
        assert_eq!(remote.append(&"gone".into(), &[]), Err(PortError::NotFound));
    }

    #[test]
    fn a_script_fails_calls_on_demand_and_counts_them() {
        let remote = FakeRemoteLibrary::default();
        remote.script.fail_once(LibraryCall::Profile, PortError::Offline);
        assert_eq!(remote.profile(), Err(PortError::Offline));
        assert_eq!(remote.profile(), Ok(sample::user()));
        remote.script.fail(LibraryCall::Profile, PortError::Unauthorized);
        assert_eq!(remote.profile(), Err(PortError::Unauthorized));
        assert_eq!(remote.profile(), Err(PortError::Unauthorized));
        remote.script.recover();
        assert_eq!(remote.profile(), Ok(sample::user()));
        assert_eq!(remote.script.calls(LibraryCall::Profile), 5);
    }
}
