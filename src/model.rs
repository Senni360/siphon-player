//! UI state, loaded data, and pending actions.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use crate::api::models::*;

/// One table row: the playable, when it was added, who added it.
pub type TableItem = (PlayableItem, Option<String>, Option<String>);

/// Cached track-table rows for one page.
///
/// Lives on the app, not in egui temp data, so it dies with page eviction,
/// sign-out, and `reset_data`. A generation token stops a recreated page
/// from reusing a stale copy that still has the old revision number.
pub struct TableRowsCache {
    pub generation: u64,
    pub items_revision: u64,
    pub user_names_revision: u64,
    pub items: Arc<Vec<TableItem>>,
    /// Playlist rows retain their server slots, including gaps for unavailable items.
    pub playlist_positions: Option<Arc<Vec<usize>>>,
    pub playlist_raw_count: usize,
    pub playlist_duration_ms: u64,
    pub playlist_owner: Option<(Option<String>, String)>,
    /// Set only when the next revision extends this cached playlist prefix.
    pub playlist_append_revision: Option<u64>,
}

impl TableRowsCache {
    /// Retained heap for this cache: nested track/episode metadata, not just
    /// the top-level URI and title.
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.items.capacity() * std::mem::size_of::<TableItem>()
            + self.playlist_positions.as_ref().map_or(0, |positions| {
                positions.capacity() * std::mem::size_of::<usize>()
            })
            + self.playlist_owner.as_ref().map_or(0, |(id, name)| {
                id.as_ref().map_or(0, String::len) + name.len()
            })
            + self
                .items
                .iter()
                .map(|(item, added, by)| {
                    playable_retained_bytes(item)
                        + added.as_ref().map(String::len).unwrap_or(0)
                        + by.as_ref().map(String::len).unwrap_or(0)
                })
                .sum::<usize>()
    }
}

fn playable_retained_bytes(item: &PlayableItem) -> usize {
    match item {
        PlayableItem::Track(track) => track_retained_bytes(track),
        PlayableItem::Episode(episode) => episode_retained_bytes(episode),
    }
}

fn artist_ref_retained_bytes(artist: &ArtistRef) -> usize {
    artist.name.len()
        + artist.id.as_ref().map(String::len).unwrap_or(0)
        + artist.uri.as_ref().map(String::len).unwrap_or(0)
}

fn image_retained_bytes(images: &[Image]) -> usize {
    images.iter().map(|image| image.url.len()).sum()
}

fn album_retained_bytes(album: &Album) -> usize {
    album.id.len()
        + album.name.len()
        + album.uri.len()
        + album.album_type.as_ref().map(String::len).unwrap_or(0)
        + album.release_date.as_ref().map(String::len).unwrap_or(0)
        + album.external_urls.spotify.as_ref().map_or(0, String::len)
        + image_retained_bytes(&album.images)
        + album
            .artists
            .iter()
            .map(artist_ref_retained_bytes)
            .sum::<usize>()
}

fn track_retained_bytes(track: &Track) -> usize {
    std::mem::size_of::<Track>()
        + track.name.len()
        + track.uri.len()
        + track.id.as_ref().map(String::len).unwrap_or(0)
        + track.release_date.as_ref().map_or(0, String::len)
        + track.label_name.as_ref().map_or(0, String::len)
        + track.publisher_metadata.as_ref().map_or(0, |metadata| {
            std::mem::size_of::<PublisherMetadata>()
                + [
                    &metadata.isrc,
                    &metadata.artist,
                    &metadata.album_title,
                    &metadata.release_title,
                    &metadata.writer_composer,
                    &metadata.publisher,
                    &metadata.p_line,
                    &metadata.upc_or_ean,
                ]
                .iter()
                .map(|value| value.as_ref().map_or(0, String::len))
                .sum::<usize>()
        })
        + track.external_ids.isrc.as_ref().map_or(0, String::len)
        + track.linked_from.as_ref().map_or(0, |linked| {
            std::mem::size_of::<LinkedTrack>()
                + linked.id.as_ref().map_or(0, String::len)
                + linked.uri.len()
        })
        + track.external_urls.spotify.as_ref().map_or(0, String::len)
        + track
            .artists
            .iter()
            .map(artist_ref_retained_bytes)
            .sum::<usize>()
        + track.album.as_ref().map(album_retained_bytes).unwrap_or(0)
}

fn episode_retained_bytes(episode: &Episode) -> usize {
    std::mem::size_of::<Episode>()
        + episode.id.len()
        + episode.name.len()
        + episode.uri.len()
        + episode.description.len()
        + image_retained_bytes(&episode.images)
}

/// Every screen the central panel can show.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Home,
    TopSongs,
    /// The songs of the latest releases from followed artists.
    NewReleases,
    Search,
    LikedSongs,
    SoundCloudLikes,
    Albums,
    Artists,
    Podcasts,
    Episodes,
    Playlist(String),
    MixedPlaylist(String),
    SoundCloud(String),
    Album(String),
    Artist(String),
    Show(String),
    /// Spotify's radio seeded by a song, playlist, album, or artist, by the
    /// seed's URI.
    Radio(String),
    Queue,
    Settings,
    /// The Siphon group: what friends shared, threads and the composer.
    Group,
}

impl Page {
    pub fn encode(&self) -> String {
        match self {
            Page::Home => "home".into(),
            Page::TopSongs => "top-songs".into(),
            Page::NewReleases => "new-releases".into(),
            Page::Search => "search".into(),
            Page::LikedSongs => "liked".into(),
            Page::SoundCloudLikes => "soundcloud-likes".into(),
            Page::Albums => "albums".into(),
            Page::Artists => "artists".into(),
            Page::Podcasts => "podcasts".into(),
            Page::Episodes => "episodes".into(),
            Page::Playlist(id) => format!("playlist:{id}"),
            Page::MixedPlaylist(id) => format!("mixed-playlist:{id}"),
            Page::SoundCloud(uri) => uri.clone(),
            Page::Album(id) => format!("album:{id}"),
            Page::Artist(id) => format!("artist:{id}"),
            Page::Show(id) => format!("show:{id}"),
            Page::Radio(seed) => format!("radio:{seed}"),
            Page::Queue => "queue".into(),
            Page::Settings => "settings".into(),
            Page::Group => "group".into(),
        }
    }

    pub fn decode(text: &str) -> Option<Self> {
        if text == "youtube:likes"
            || crate::youtube::browse::is_page(text)
            || crate::soundcloud::is_page(text)
        {
            return Some(Page::SoundCloud(text.into()));
        }
        Some(match text {
            "home" => Page::Home,
            "top-songs" => Page::TopSongs,
            "new-releases" => Page::NewReleases,
            "search" => Page::Search,
            "liked" => Page::LikedSongs,
            "soundcloud-likes" => Page::SoundCloudLikes,
            "albums" => Page::Albums,
            "artists" => Page::Artists,
            "podcasts" => Page::Podcasts,
            "episodes" => Page::Episodes,
            "queue" => Page::Queue,
            "group" => Page::Group,
            "settings" => Page::Settings,
            other => {
                let (kind, id) = other.split_once(':')?;
                match kind {
                    "playlist" => Page::Playlist(id.into()),
                    "mixed-playlist" => Page::MixedPlaylist(id.into()),
                    "album" => Page::Album(id.into()),
                    "artist" => Page::Artist(id.into()),
                    "show" => Page::Show(id.into()),
                    "radio" if crate::util::station_uri(id).is_some() => Page::Radio(id.into()),
                    _ => return None,
                }
            }
        })
    }

    /// Keep foreign schemes in page keys, never reinterpret their numeric IDs.
    pub fn from_uri(uri: &str) -> Option<Self> {
        if uri == "youtube:likes" || crate::youtube::browse::is_page(uri) {
            return Some(Page::SoundCloud(uri.into()));
        }
        if crate::soundcloud::is_uri(uri) {
            return Self::decode(uri);
        }
        if let Some(id) = uri.strip_prefix(crate::mixed_playlists::PLAYLIST_PREFIX) {
            return Some(Page::MixedPlaylist(id.into()));
        }
        let mut parts = uri.split(':');
        if parts.next()? != "spotify" {
            return None;
        }
        let kind = parts.next()?;
        let id = parts.next()?.to_string();
        if id.is_empty() || parts.next().is_some() {
            return None;
        }
        Some(match kind {
            "playlist" => Page::Playlist(id),
            "album" => Page::Album(id),
            "artist" => Page::Artist(id),
            "show" => Page::Show(id),
            _ => return None,
        })
    }

    pub fn for_artist(artist: &ArtistRef) -> Option<Self> {
        if let Some(uri) = &artist.uri {
            return Self::from_uri(uri);
        }
        artist.id.as_ref().map(|id| Page::Artist(id.clone()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum QueueTab {
    #[default]
    Queue,
    Recents,
}

impl QueueTab {
    pub fn encode(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Recents => "recents",
        }
    }

    pub fn decode(text: &str) -> Option<Self> {
        match text {
            "queue" => Some(Self::Queue),
            "recents" => Some(Self::Recents),
            // Backward compatibility with the old tab name.
            "recently_played" => Some(Self::Recents),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Loadable<T> {
    #[default]
    NotLoaded,
    Loading,
    Loaded(T),
    Failed(String),
}

impl<T> Loadable<T> {
    pub fn get(&self) -> Option<&T> {
        match self {
            Loadable::Loaded(value) => Some(value),
            _ => None,
        }
    }

    pub fn get_mut(&mut self) -> Option<&mut T> {
        match self {
            Loadable::Loaded(value) => Some(value),
            _ => None,
        }
    }

    pub fn is_loading(&self) -> bool {
        matches!(self, Loadable::Loading)
    }

    pub fn needs_load(&self) -> bool {
        matches!(self, Loadable::NotLoaded | Loadable::Failed(_))
    }

    pub fn from_result<E: std::fmt::Display>(result: Result<T, E>) -> Self {
        match result {
            Ok(value) => Loadable::Loaded(value),
            Err(error) => Loadable::Failed(error.to_string()),
        }
    }

    /// Keeps an already loaded value when a refresh fails.
    pub fn refresh<E: std::fmt::Display>(&mut self, result: Result<T, E>) {
        if result.is_ok() || self.get().is_none() {
            *self = Self::from_result(result);
        }
    }
}

/// An offset-paginated list that loads on demand as the user scrolls.
#[derive(Clone, Debug)]
pub struct PagedList<T> {
    pub items: Vec<T>,
    /// Spotify offset of the first item. Nonzero for a directly opened page.
    pub base_offset: u32,
    pub windows: std::collections::BTreeMap<u32, Vec<T>>,
    pub window_request: Option<u32>,
    pub total: Option<u32>,
    pub next_offset: Option<u32>,
    pub loading: bool,
    pub error: Option<String>,
    pub loaded_once: bool,
    pub revision: u64,
}

impl<T> Default for PagedList<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            base_offset: 0,
            windows: Default::default(),
            window_request: None,
            total: None,
            next_offset: Some(0),
            loading: false,
            error: None,
            loaded_once: false,
            revision: 0,
        }
    }
}

impl<T> PagedList<T> {
    /// Select a cached window, or reserve a direct request for the visible row.
    /// Adjacent windows merge on arrival, so a viewport can cross page edges.
    pub fn window_at(&mut self, position: u32, size: u32) -> Option<u32> {
        if self.loading
            || self.error.is_some()
            || size == 0
            || self.total.is_none_or(|total| position >= total)
            || (self.base_offset..self.base_offset.saturating_add(self.items.len() as u32))
                .contains(&position)
        {
            return None;
        }
        let cached = self
            .windows
            .range(..=position)
            .next_back()
            .filter(|(start, items)| position < start.saturating_add(items.len() as u32))
            .map(|(start, _)| *start);
        if let Some(start) = cached {
            self.save_window();
            self.items = self.windows.remove(&start).unwrap();
            self.base_offset = start;
            self.loaded_once = true;
            self.join_windows();
            self.revision = self.revision.wrapping_add(1);
            return None;
        }
        let offset = position / size * size;
        let end = self.base_offset.saturating_add(self.items.len() as u32);
        // Adjacent reads extend the visible window; only a distant jump swaps it.
        if offset > end || offset.saturating_add(size) < self.base_offset {
            self.save_window();
            self.base_offset = offset;
            self.loaded_once = false;
            self.next_offset = Some(offset);
            self.revision = self.revision.wrapping_add(1);
        }
        self.window_request = Some(offset);
        self.loading = true;
        Some(offset)
    }

    fn save_window(&mut self) {
        if !self.items.is_empty() {
            self.windows
                .insert(self.base_offset, std::mem::take(&mut self.items));
        }
    }

    /// Edits or refreshes invalidate other windows' server positions.
    pub fn clear_windows(&mut self) {
        self.windows.clear();
        self.window_request = None;
    }

    fn join_windows(&mut self) {
        // The incoming page wins overlaps; retain cached rows on either side.
        loop {
            let end = self.base_offset.saturating_add(self.items.len() as u32);
            let adjacent = self
                .windows
                .iter()
                .find(|(start, items)| {
                    **start <= end && start.saturating_add(items.len() as u32) >= self.base_offset
                })
                .map(|(start, _)| *start);
            let Some(start) = adjacent else {
                break;
            };
            let mut other = self.windows.remove(&start).unwrap();
            let other_end = start.saturating_add(other.len() as u32);
            if start < self.base_offset {
                let tail = if other_end > end {
                    other.split_off((end - start) as usize)
                } else {
                    Vec::new()
                };
                other.truncate((self.base_offset - start) as usize);
                other.append(&mut self.items);
                other.extend(tail);
                self.items = other;
                self.base_offset = start;
            } else if other_end > end {
                self.items
                    .extend(other.into_iter().skip((end - start) as usize));
            }
        }
        self.next_offset = Some(self.base_offset.saturating_add(self.items.len() as u32))
            .filter(|end| self.total.is_some_and(|total| *end < total));
    }

    pub fn reset(&mut self) {
        *self = Self {
            revision: self.revision.wrapping_add(1),
            ..Default::default()
        };
    }

    pub fn can_load_more(&self) -> bool {
        !self.loading && (self.window_request.is_some() || self.next_offset.is_some())
    }

    pub fn is_complete(&self) -> bool {
        self.loaded_once && self.base_offset == 0 && self.next_offset.is_none()
    }

    pub fn absorb(&mut self, offset: u32, page: Page_<T>) {
        let window = self.window_request.take().is_some();
        let next_offset = page.next_offset();
        if window {
            if self.total.is_some_and(|total| total != page.total) {
                self.clear_windows();
                self.items.clear();
            } else {
                self.save_window();
            }
            self.base_offset = offset;
            self.items = page.items;
        } else {
            if offset == 0 {
                self.clear_windows();
                self.items.clear();
                self.base_offset = 0;
            } else if !self.loaded_once {
                self.items.clear();
                self.base_offset = offset;
            }
            let relative = offset.saturating_sub(self.base_offset) as usize;
            if relative < self.items.len() {
                self.items.truncate(relative);
            }
            self.items.extend(page.items);
        }
        self.total = Some(page.total);
        self.next_offset = next_offset;
        if window || !self.windows.is_empty() {
            self.join_windows();
        }
        self.loading = false;
        self.error = None;
        self.loaded_once = true;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn retain<F>(&mut self, f: F)
    where
        F: FnMut(&T) -> bool,
    {
        self.items.retain(f);
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn reorder(&mut self, from: usize, to: usize) {
        if from < self.items.len() && to <= self.items.len() {
            let item = self.items.remove(from);
            let insert_at = if to > from { to - 1 } else { to };
            self.items.insert(insert_at.min(self.items.len()), item);
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Adopt a disk prefix without replacing a distant viewport or its request.
    pub fn adopt_cached_prefix(&mut self, items: Vec<T>, total: u32, next_offset: Option<u32>) {
        if self.base_offset == 0 && self.window_request.is_none() {
            self.restore_cached(items, total, next_offset);
        } else {
            if self.base_offset == 0 {
                self.items = items;
                self.next_offset = next_offset;
                self.loaded_once = true;
            } else {
                self.windows.insert(0, items);
            }
            self.total = Some(total);
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn restore_cached(&mut self, items: Vec<T>, total: u32, next_offset: Option<u32>) {
        self.clear_windows();
        self.items = items;
        self.base_offset = 0;
        self.total = Some(total);
        self.next_offset = next_offset;
        self.loading = false;
        self.loaded_once = true;
        self.error = None;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn fail(&mut self, error: String) {
        self.loading = false;
        self.error = Some(error);
        self.loaded_once = true;
    }

    pub fn reset_at(&mut self, offset: u32) {
        self.reset();
        self.base_offset = offset;
        self.next_offset = Some(offset);
    }
}

type Page_<T> = crate::api::models::Page<T>;

/// Selected track-table rows for batch actions.
///
/// Selection belongs to one page and clears when sorting, filtering, or paging
/// changes the row order.
#[derive(Clone, Debug, Default)]
pub struct RowSelection {
    pub rows: std::collections::BTreeSet<usize>,
    /// Row used as the anchor for shift-click ranges.
    pub anchor: Option<usize>,
}

/// Selection behavior for a row click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowPick {
    /// Select only this row.
    Only,
    /// Toggle this row.
    Toggle,
    /// Everything from the anchor to here.
    Range,
}

/// A cursor-paginated list (followed artists).
#[derive(Clone, Debug)]
pub struct CursorList<T> {
    pub items: Vec<T>,
    pub after: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    pub loaded_once: bool,
    pub complete: bool,
}

impl<T> Default for CursorList<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            after: None,
            loading: false,
            error: None,
            loaded_once: false,
            complete: false,
        }
    }
}

impl<T> CursorList<T> {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn can_load_more(&self) -> bool {
        !self.loading && !self.complete
    }
}

#[derive(Default)]
pub struct Library {
    pub playlists: Loadable<Vec<Playlist>>,
    pub playlists_next: Option<u32>,
    /// Which load of the playlists the pages on their way belong to. Every
    /// load from the top takes a new one, so a page asked for by an earlier
    /// load is not taken into the new list, even at the same offset.
    pub playlists_generation: u64,
    /// The later playlist page on its way, so a second answer for a page
    /// already taken adds nothing.
    pub playlists_asked: Option<u32>,
    /// When the load on its way began, or `None` when none is.
    pub playlists_loading_since: Option<Instant>,
    /// The pages of a reload while the previous list stays shown. The new
    /// list replaces it whole once its last page arrives, so the sidebar
    /// never shrinks to the first page and grows back.
    pub playlists_incoming: Option<Vec<Playlist>>,
    /// Playlists created or removed here, held over loads that may not
    /// show the change yet.
    pub playlists_edits: Vec<PlaylistEdit>,
    /// When a load that Spotify turned away is asked for again.
    pub playlists_retry_at: Option<Instant>,
    /// The list shown is whole: every page of one load, or a restored
    /// cache. Only a whole list is saved for the next start.
    pub playlists_whole: bool,
    pub liked: PagedList<SavedTrack>,
    pub albums: PagedList<SavedAlbum>,
    pub artists: CursorList<Artist>,
    pub shows: PagedList<SavedShow>,
    pub episodes: PagedList<SavedEpisode>,
    pub filter: String,
}

/// A playlist created or removed here, shown that way whatever a load that
/// began before Spotify confirmed it says.
#[derive(Clone, Debug)]
pub struct PlaylistEdit {
    pub uri: String,
    /// The playlist to list, or `None` when it was removed.
    pub added: Option<Playlist>,
    /// The first load that can tell of the change: one asked for after
    /// Spotify confirmed it. `None` while it is unconfirmed.
    pub settled_by: Option<u64>,
}

/// Time range for top tracks affinity rankings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TopPeriod {
    #[default]
    ShortTerm,
    MediumTerm,
    LongTerm,
}

impl TopPeriod {
    pub const ALL: [TopPeriod; 3] = [Self::ShortTerm, Self::MediumTerm, Self::LongTerm];

    pub fn as_spotify(self) -> &'static str {
        match self {
            Self::ShortTerm => "short_term",
            Self::MediumTerm => "medium_term",
            Self::LongTerm => "long_term",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::ShortTerm => 0,
            Self::MediumTerm => 1,
            Self::LongTerm => 2,
        }
    }

    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::MediumTerm,
            2 => Self::LongTerm,
            _ => Self::ShortTerm,
        }
    }

    pub fn label(self, locale: crate::i18n::Locale) -> std::borrow::Cow<'static, str> {
        use crate::i18n::gettext;
        match self {
            Self::ShortTerm => gettext(locale, "Last 4 weeks"),
            Self::MediumTerm => gettext(locale, "Last 6 months"),
            Self::LongTerm => gettext(locale, "Past year"),
        }
    }

    pub fn subtitle(self, locale: crate::i18n::Locale) -> std::borrow::Cow<'static, str> {
        use crate::i18n::gettext;
        match self {
            Self::ShortTerm => gettext(
                locale,
                "Calculated from your listening over approximately the last 4 weeks.",
            ),
            Self::MediumTerm => gettext(
                locale,
                "Calculated from your listening over approximately the last 6 months.",
            ),
            Self::LongTerm => gettext(
                locale,
                "Calculated from several years of listening history.",
            ),
        }
    }
}

#[derive(Default)]
pub struct HomeData {
    pub recently_played: Loadable<Vec<PlayHistory>>,
    pub top_artists: Loadable<Vec<Artist>>,
    /// Active period selected for top songs.
    pub top_period: TopPeriod,
    /// Whether the user has chosen a period during this session, preventing
    /// late cache restoration from overriding their selection.
    pub top_period_selected: bool,
    /// The 20-track preview shown on Home for the active period.
    pub top_tracks: Loadable<Vec<Track>>,
    /// Cached 20-track previews for each period.
    pub top_tracks_by_period: [Loadable<Vec<Track>>; 3],
    /// Generations for each period's Home top tracks requests.
    pub top_tracks_generations: [u64; 3],
    /// The separately loaded, complete ranking shown by the Top Songs page for the active period.
    pub top_songs: Loadable<Vec<Track>>,
    /// Cached complete rankings for each period.
    pub top_songs_by_period: [Loadable<Vec<Track>>; 3],
    pub top_songs_loading: bool,
    pub top_songs_complete: bool,
    pub top_songs_by_period_loading: [bool; 3],
    pub top_songs_by_period_complete: [bool; 3],
    pub made_for_you: Loadable<Vec<Playlist>>,
    /// Whether the displayed cards came from the personalized session route.
    pub made_for_you_personalized: bool,
    /// Independent request serial: playback readiness can supersede a fallback.
    pub made_for_you_generation: u64,
    /// One outstanding shelf answer counts toward the Home refresh.
    pub made_for_you_loading: bool,
    /// Whether playback was ready when the current shelf request began.
    pub made_for_you_session_requested: bool,
    pub top_mixes: Loadable<Vec<Playlist>>,
    /// The latest releases from followed artists, newest first.
    pub new_releases: Loadable<Vec<Album>>,
    pub new_releases_generation: u64,
    /// One outstanding New releases answer counts toward the Home refresh.
    pub new_releases_loading: bool,
    /// The songs of `new_releases`, for the New releases page, and the
    /// releases they were read for.
    pub new_release_tracks: Loadable<Vec<Track>>,
    pub new_release_tracks_for: Vec<String>,
    pub new_release_tracks_generation: u64,
    /// Saved podcasts with their newest episodes, in library order, for the
    /// podcast shelf. A refresh replaces them only once it answers.
    pub podcasts: Vec<(Show, Vec<Episode>)>,
    /// The Home generation whose podcast episodes were last asked for.
    pub podcasts_generation: u64,
    pub generation: u64,
    pub top_songs_generation: u64,
    pub top_songs_generations: [u64; 3],
    pub requested: bool,
    pub loaded_at: Option<Instant>,
    /// Answers the current refresh still waits for.
    pub awaiting: usize,
    /// An answer of the current refresh failed, so the shelves may show
    /// older, cached rows: the network coming back reads them again.
    pub refresh_failed: bool,
    /// Spotify answered for the podcasts, or there are none to ask about,
    /// so a late cache does not bring back what it showed before.
    pub podcasts_answered: bool,
}

/// What the top bar's spinner says the app is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundActivity {
    /// The playlist list or Home is being read again behind what it shows.
    Library,
    /// A check for a newer release.
    Updates,
    /// Any other request to Spotify.
    Spotify,
}

/// What Home last showed for one account, shown at the next start while
/// Home is read again.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HomeSnapshot {
    /// `None` for a shelf Spotify had not answered for, so it loads again
    /// at the next start instead of showing as empty.
    pub recently_played: Option<Vec<PlayHistory>>,
    pub top_artists: Option<Vec<Artist>>,
    /// Last 4 weeks top tracks preview (retained for backward compatibility).
    pub top_tracks: Option<Vec<Track>>,
    /// Last 6 months top tracks preview.
    pub top_tracks_medium: Option<Vec<Track>>,
    /// Past year top tracks preview.
    pub top_tracks_long: Option<Vec<Track>>,
    /// Active period selected for top songs.
    pub top_period: TopPeriod,
    /// The ordered shelf and its origin, retained across restarts.
    pub made_for_you: Option<Vec<Playlist>>,
    pub made_for_you_personalized: bool,
    pub top_mixes: Option<Vec<Playlist>>,
    pub new_releases: Option<Vec<Album>>,
    /// Legacy search shelves, read for compatibility with older cache files.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub discover: std::collections::BTreeMap<String, Vec<Playlist>>,
    pub podcasts: Vec<(Show, Vec<Episode>)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchFilter {
    #[default]
    All,
    Songs,
    Artists,
    Albums,
    Playlists,
    Podcasts,
    Episodes,
}

impl SearchFilter {
    pub const ALL: [SearchFilter; 7] = [
        Self::All,
        Self::Songs,
        Self::Artists,
        Self::Albums,
        Self::Playlists,
        Self::Podcasts,
        Self::Episodes,
    ];

    pub fn label(self, locale: crate::i18n::Locale) -> std::borrow::Cow<'static, str> {
        use crate::i18n::{gettext, pgettext};
        match self {
            Self::All => pgettext(locale, "filter", "All types"),
            Self::Songs => gettext(locale, "Songs"),
            Self::Artists => gettext(locale, "Artists"),
            Self::Albums => gettext(locale, "Albums"),
            Self::Playlists => gettext(locale, "Playlists"),
            Self::Podcasts => gettext(locale, "Podcasts"),
            Self::Episodes => gettext(locale, "Episodes"),
        }
    }
}

/// A search's service scope, independent of its content filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchSource {
    #[default]
    All,
    Spotify,
    SoundCloud,
    YouTube,
}

impl SearchSource {
    pub const ALL: [Self; 4] = [Self::All, Self::Spotify, Self::SoundCloud, Self::YouTube];

    pub fn label(self, locale: crate::i18n::Locale) -> std::borrow::Cow<'static, str> {
        use crate::i18n::{gettext, pgettext};
        match self {
            Self::All => pgettext(locale, "filter", "All sources"),
            Self::Spotify => gettext(locale, "Spotify"),
            Self::SoundCloud => gettext(locale, "SoundCloud"),
            Self::YouTube => gettext(locale, "YouTube"),
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Spotify,
            Self::Spotify => Self::SoundCloud,
            Self::SoundCloud => Self::YouTube,
            Self::YouTube => Self::All,
        }
    }

    pub fn supports(self, filter: SearchFilter) -> bool {
        !matches!(self, Self::SoundCloud | Self::YouTube)
            || matches!(
                filter,
                SearchFilter::All
                    | SearchFilter::Songs
                    | SearchFilter::Artists
                    | SearchFilter::Playlists
            )
    }
}

/// UI summaries deliberately independent of the SoundCloud client's wire models.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SoundCloudPlaylistSummary {
    pub id: u64,
    pub name: String,
    pub creator: String,
    pub image: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SoundCloudUserSummary {
    pub id: u64,
    pub name: String,
    pub image: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SoundCloudSearchResults {
    pub tracks: Vec<Track>,
    pub playlists: Vec<SoundCloudPlaylistSummary>,
    pub users: Vec<SoundCloudUserSummary>,
    pub next: [Option<String>; 3],
    pub errors: Vec<String>,
    pub retry_page: Option<SoundCloudSearchKind>,
    pub resolved: Option<Box<SoundCloudSearchResults>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundCloudSearchKind {
    Tracks,
    Playlists,
    Users,
}

impl SoundCloudSearchKind {
    pub fn index(self) -> usize {
        match self {
            Self::Tracks => 0,
            Self::Playlists => 1,
            Self::Users => 2,
        }
    }
}

/// Who a SoundCloud profile or YouTube channel page is about.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceProfile {
    /// The source's own id for them, to follow them by.
    pub id: String,
    pub name: String,
    pub image: Option<String>,
    pub banner: Option<String>,
    /// One line of figures: a handle, followers, where they are.
    pub details: String,
    pub about: String,
    pub link: Option<String>,
}

/// A card opening another page of a source: a channel, a person, a set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceCard {
    pub uri: String,
    pub title: String,
    pub subtitle: String,
    pub image: Option<String>,
    pub round: bool,
}

/// A named row of cards on a source's home page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceShelf {
    pub title: String,
    pub cards: Vec<SourceCard>,
}

/// One page of a source other than Spotify: what it lists, and its cursor.
#[derive(Clone, Debug, Default)]
pub struct SoundCloudCollection {
    pub title: String,
    pub tracks: Vec<Track>,
    pub next: Option<String>,
    pub profile: Option<SourceProfile>,
    /// The page's own picture, for a set or a playlist.
    pub image: Option<String>,
    pub cards: Vec<SourceCard>,
    pub shelves: Vec<SourceShelf>,
}

/// What a YouTube search found. A further page holds only `videos`.
#[derive(Clone, Debug, Default)]
pub struct YouTubeSearchResults {
    pub videos: Vec<Track>,
    pub channels: Vec<SourceCard>,
    pub playlists: Vec<SourceCard>,
    pub next: Option<String>,
    pub error: Option<String>,
}

impl YouTubeSearchResults {
    pub fn is_empty(&self) -> bool {
        self.videos.is_empty() && self.channels.is_empty() && self.playlists.is_empty()
    }
}

#[derive(Default)]
pub struct SoundCloudPage {
    pub content: Loadable<SoundCloudCollection>,
    pub generation: u64,
    pub loading: bool,
    pub error: Option<String>,
}

impl SoundCloudSearchResults {
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
            && self.playlists.is_empty()
            && self.users.is_empty()
            && self.resolved.as_ref().is_none_or(|value| value.is_empty())
    }
}

#[derive(Default)]
pub struct SearchState {
    pub query: String,
    pub committed: String,
    pub serial: u64,
    pub results: Loadable<SearchResults>,
    pub results_serial: u64,
    pub catalogue_pending: bool,
    pub error: Option<String>,
    pub filter: SearchFilter,
    pub source: SearchSource,
    /// Replace only when the request's serial equals `serial`, just like Spotify.
    pub soundcloud: Loadable<SoundCloudSearchResults>,
    pub soundcloud_request: u64,
    pub soundcloud_pending: bool,
    pub youtube: Loadable<YouTubeSearchResults>,
    pub youtube_pending: bool,
    pub typed_at: Option<Instant>,
    /// Counts runs of typing in the search field. A run ends when the field
    /// is emptied, its selected text is typed over, or the query is
    /// submitted.
    pub edit_run: u64,
    /// The run the committed query came from, and whether it is still being
    /// typed. None for a recent search or a link.
    pub committed_run: Option<(u64, bool)>,
    /// The Recent searches entry a run recorded. A pause while typing commits
    /// a prefix; the next query of the same run replaces it.
    pub typed_entry: Option<(u64, String)>,
    pub focus_requested: bool,
}

#[derive(Default)]
pub struct PlaylistPage {
    pub generation: u64,
    /// Generation that produced the rows, which may lag during refresh.
    pub items_generation: u64,
    pub playlist: Loadable<Playlist>,
    pub items: PagedList<PlaylistItem>,
    pub filter: String,
    /// Contributor IDs from loaded pages and a sample of the final page.
    pub contributors: std::collections::BTreeSet<String>,
    /// Whether contributors were sampled from the final page.
    pub tail_checked: bool,
    /// Whether this generation's disk cache read has finished.
    pub cache_checked: bool,
    /// The generation whose disk cache read was asked for. A playlist that
    /// never loads is opened again and again; its cache is read once.
    pub cache_requested: Option<u64>,
    /// The Spotify offset through which this snapshot is saved on disk.
    pub cache_saved_through: Option<u32>,
    pub cache_saved_total: Option<u32>,
    /// Number of rows in that checkpoint. Spotify offsets may skip positions.
    pub cache_saved_rows: usize,
    /// Identifies an in-flight checkpoint across generation resets until it completes.
    /// One checkpoint at a time lets failed appends be retried safely.
    pub cache_write_pending: Option<PlaylistCachePending>,
    /// False when existing rows may have changed since the saved checkpoint.
    pub cache_append_valid: bool,
    /// End of the prefix restored for this generation. An initial response
    /// below it is stale and must not replace the longer cached prefix.
    pub cache_restored_through: Option<u32>,
    /// Items read from disk, waiting for the live snapshot to confirm.
    pub pending_cache: Option<PlaylistCache>,
    /// Songs added here that may sit beyond the loaded prefix. They are known
    /// members immediately, even before Spotify's next read catches up.
    pub local_additions: std::collections::BTreeSet<String>,
    /// Snapshot returned by the latest successful write. A lagging metadata
    /// read must not replace it with the snapshot from before that write.
    pub optimistic_snapshot: Option<String>,
    /// Writes still awaiting a result. Keep their optimistic rows in memory
    /// even when navigation moves beyond the usual page-cache limit.
    pub pending_writes: usize,
    /// A manual refresh waiting for pending writes and their snapshot to be
    /// confirmed before requesting replacement rows.
    pub refresh_after_write: bool,
    /// Number of immediate metadata reads made while Spotify still reported
    /// the pre-write snapshot.
    pub snapshot_rechecks: u8,
}

/// A contiguous playlist prefix on disk, valid for exactly one snapshot.
#[derive(Clone, Debug)]
pub struct PlaylistCache {
    pub snapshot: String,
    pub items: Vec<PlaylistItem>,
    pub total: u32,
    pub next_offset: Option<u32>,
    /// The on-disk prefix can accept new blocks without a full rewrite.
    pub appendable: bool,
}

pub struct PlaylistCachePending {
    pub generation: u64,
    pub snapshot: String,
    pub through: u32,
    pub rows: usize,
    pub total: u32,
    pub replacing: bool,
}

#[derive(Default)]
pub struct AlbumPage {
    pub generation: u64,
    pub album: Loadable<Album>,
    pub prerelease: Option<crate::prerelease::Prerelease>,
    pub tracks: PagedList<Track>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiscographyFilter {
    #[default]
    All,
    Albums,
    Singles,
    AppearsOn,
}

impl DiscographyFilter {
    pub const ALL: [DiscographyFilter; 4] =
        [Self::All, Self::Albums, Self::Singles, Self::AppearsOn];

    pub fn label(self, locale: crate::i18n::Locale) -> std::borrow::Cow<'static, str> {
        use crate::i18n::{gettext, pgettext};
        match self {
            Self::All => pgettext(locale, "filter", "All"),
            Self::Albums => gettext(locale, "Albums"),
            Self::Singles => gettext(locale, "Singles & EPs"),
            Self::AppearsOn => gettext(locale, "Appears On"),
        }
    }

    pub fn groups(self) -> &'static str {
        match self {
            Self::All => "album,single,compilation",
            Self::Albums => "album",
            Self::Singles => "single",
            Self::AppearsOn => "appears_on",
        }
    }
}

#[derive(Default)]
pub struct ArtistPage {
    pub artist: Loadable<Artist>,
    pub top_tracks: Loadable<Vec<Track>>,
    pub albums: HashMap<String, PagedList<Album>>,
    pub related: Loadable<Vec<Artist>>,
    /// The artist's announced but unreleased release, with its pre-save state.
    pub upcoming: Loadable<Vec<crate::session_reads::Upcoming>>,
    /// The backend request whose answer may replace `upcoming`.
    pub upcoming_generation: u64,
    pub filter: DiscographyFilter,
    pub show_all_top: bool,
    pub sources: ArtistSources,
}

/// What an artist has beyond Spotify, on their page.
#[derive(Default)]
pub struct ArtistSources {
    /// The latest ask for SoundCloud and YouTube. None yet is (0, 0).
    pub asks: (u64, u64),
    pub soundcloud: Loadable<crate::artist_sources::Finding>,
    pub youtube: Loadable<crate::artist_sources::Finding>,
    /// A choice was made and its songs are on their way.
    pub reading: std::collections::HashSet<crate::artist_sources::Side>,
    /// Both sources' songs as one list, and likewise each kind of list after it.
    pub songs: Vec<Track>,
    pub edits: Vec<Track>,
    pub unreleased: Vec<Track>,
    pub produced: Vec<Track>,
    /// Accounts that keep posting their unreleased songs.
    pub archives: Vec<crate::artist_sources::Account>,
    /// Their sets and mixtapes that Spotify lacks.
    pub sets: Vec<crate::artist_sources::Set>,
    /// Other accounts they post on themselves, and what's on them.
    pub alternates: Vec<crate::artist_sources::Account>,
    pub alternate_songs: Vec<Track>,
    /// The lists opened past their first few.
    pub opened: std::collections::HashSet<ElsewhereList>,
    /// "Not on Spotify" by date rather than plays.
    pub newest_first: bool,
}

/// One of the lists of what an artist has beyond Spotify.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ElsewhereList {
    Songs,
    Alternates,
    Edits,
    Unreleased,
    Produced,
}

impl ArtistSources {
    pub fn finding(
        &self,
        side: crate::artist_sources::Side,
    ) -> &Loadable<crate::artist_sources::Finding> {
        match side {
            crate::artist_sources::Side::SoundCloud => &self.soundcloud,
            crate::artist_sources::Side::YouTube => &self.youtube,
        }
    }

    /// Whether something is still on its way that could add to the lists.
    pub fn looking(&self) -> bool {
        !self.reading.is_empty()
            || matches!(self.soundcloud, Loadable::Loading)
            || matches!(self.youtube, Loadable::Loading)
    }

    /// Makes the lists from what each source has so far.
    pub fn settle(&mut self, artist: &str) {
        let sound = self.soundcloud.get();
        let video = self.youtube.get();
        let both = |pick: fn(&crate::artist_sources::Finding) -> &Vec<Track>| {
            let empty = Vec::new();
            [
                sound.map_or(empty.clone(), |found| pick(found).clone()),
                video.map_or(empty, |found| pick(found).clone()),
            ]
        };
        let songs = both(|found| &found.exclusives);
        let edits = both(|found| &found.edits);
        let unreleased = both(|found| &found.unreleased);
        let produced = both(|found| &found.produced);
        let archives = [sound, video]
            .into_iter()
            .flatten()
            .flat_map(|found| found.archives.iter().cloned())
            .collect();
        let merged_songs = crate::artist_sources::merged(artist, [&songs[0][..], &songs[1][..]]);
        self.unreleased = crate::artist_sources::without_songs(
            artist,
            crate::artist_sources::merged(artist, [&unreleased[0][..], &unreleased[1][..]]),
            &merged_songs,
        );
        self.songs = merged_songs;
        self.edits = crate::artist_sources::merged_edits([&edits[0][..], &edits[1][..]]);
        self.produced = crate::artist_sources::enough_produced(crate::artist_sources::merged(
            artist,
            [&produced[0][..], &produced[1][..]],
        ));
        self.archives = archives;
        self.sets = sound.map(|found| found.sets.clone()).unwrap_or_default();
        // Songs on their other accounts are theirs, so they aren't also listed as
        // something someone else posted or that they produced for someone.
        let alternate = sound
            .map(|found| found.alternate_songs.clone())
            .unwrap_or_default();
        let theirs: std::collections::HashSet<&str> =
            alternate.iter().map(|track| track.uri.as_str()).collect();
        self.produced
            .retain(|track| !theirs.contains(track.uri.as_str()));
        self.unreleased
            .retain(|track| !theirs.contains(track.uri.as_str()));
        self.alternates = sound
            .map(|found| found.alternates.clone())
            .unwrap_or_default();
        self.alternate_songs = crate::artist_sources::without_songs(artist, alternate, &self.songs);
    }
}

/// What the listener says about an artist's account on a source.
#[derive(Clone, Debug, PartialEq)]
pub enum ArtistChoice {
    Account(crate::artist_sources::Account),
    NotThere,
    SearchAgain,
}

/// A radio page: the songs Spotify mixed for its seed, which are the songs
/// its Play button plays.
#[derive(Default)]
pub struct RadioPage {
    pub songs: Loadable<Vec<Track>>,
    /// The name and artwork known when the page opened, kept should the
    /// seed's own details be let go while the page stays.
    pub name: Option<String>,
    pub images: Vec<crate::api::models::Image>,
    /// Identifies the request whose answer may fill `songs`.
    pub generation: u64,
    /// A new mix is on its way; the songs shown stay until it arrives.
    pub refreshing: bool,
}

#[derive(Default)]
pub struct ShowPage {
    pub show: Loadable<Show>,
    pub episodes: PagedList<Episode>,
}

/// A table's sort, chosen by clicking a column heading.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TableSort {
    pub column: SortColumn,
    pub ascending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum SortColumn {
    Title,
    Album,
    Added,
    Duration,
    AddedBy,
    /// The list's own order, for playing it reversed from the # heading.
    Index,
}

/// Playback and action context for a track row.
#[derive(Clone, Debug, PartialEq)]
pub enum RowContext {
    /// A Spotify context (playlist, album) that can be played from an offset.
    Context {
        uri: String,
        /// The playlist id when the user owns it, enabling removal.
        editable_playlist: Option<(String, Option<String>)>,
    },
    /// A loose list of tracks, played as a queue of URIs.
    Uris(Arc<[String]>),
    /// A Next up row. Playing it consumes that row and all rows before it.
    Queue,
    /// A sorted or filtered context view that plays the displayed rows.
    View {
        uris: Arc<[String]>,
        context_uri: String,
        /// The playlist id when the user can edit it, enabling removal.
        /// Screen positions no longer match server positions, so moves
        /// stay disabled; removal is URI-based and safe.
        editable_playlist: Option<(String, Option<String>)>,
    },
}

/// Track data held during a drag.
#[derive(Clone, Debug)]
pub struct DragTrack {
    pub title: String,
    /// Cover art for the drag preview.
    pub image: Option<String>,
    /// Full row data, so dropping can update an open playlist immediately.
    /// A picked table row carries the whole selection in table order.
    pub items: Vec<PlayableItem>,
    /// Source playlist ID and row index for moves within an editable playlist.
    pub from: Option<(String, u32)>,
    /// The editable playlist the rows were dragged from, however many there
    /// are. Several rows have no `from`, and dropping them back into their
    /// own playlist must not add copies of them (#669).
    pub source_playlist: Option<String>,
}

/// Where the playing songs come from, as the queue's header names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayingFrom {
    pub name: String,
    /// The page that opens on click, when there is one.
    pub page: Option<Page>,
}

/// Sidebar entry held during a drag.
#[derive(Clone, Debug)]
pub struct DragEntry {
    pub uri: String,
    pub title: String,
    pub image: Option<String>,
}

/// What a playlist is being read whole for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupPlaylistUse {
    Share { to: Vec<String> },
    PartyBackground,
}

/// What's typed into the YouTube connection dialog. Debug leaves the keys out.
#[derive(Clone, Default)]
pub struct YouTubeDraft {
    pub client_id: String,
    pub client_secret: String,
    pub busy: bool,
    pub error: Option<String>,
}

impl std::fmt::Debug for YouTubeDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("YouTubeDraft")
            .field("busy", &self.busy)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub enum Dialog {
    YouTubeConnect(YouTubeDraft),
    /// Are you sure, for anything that cannot be taken back or that starts by itself.
    Confirm {
        title: String,
        message: String,
        confirm: String,
        action: Box<Action>,
    },
    /// The ordinary playlist picker, opened by an external item request.
    AddToPlaylist {
        request: u64,
        name: String,
        items: Vec<PlayableItem>,
        source: Option<String>,
        query: String,
        loading: bool,
    },
    SoundCloudConnect(crate::soundcloud::connect::Draft),
    /// A page's header cover, enlarged. Clicking anywhere or Esc closes it.
    CoverArt {
        /// The largest artwork Spotify has.
        url: String,
        /// The header's own artwork, already loaded, shown until `url` is.
        shown: Option<String>,
        title: String,
    },
    MixedPlaylist {
        id: Option<String>,
        name: String,
        description: String,
        tracks: Vec<Track>,
    },
    CreatePlaylist {
        name: String,
        public: bool,
        add_uris: Vec<String>,
    },
    EditPlaylist {
        cover: crate::playlist_cover::Draft,
        id: String,
        name: String,
        description: String,
        /// `None` while nothing has said whether the playlist is public;
        /// left untouched on save unless the switch is used.
        public: Option<bool>,
    },
    ConfirmDeletePlaylist {
        id: String,
        name: String,
        owned: bool,
    },
    ConfirmPlaylistDuplicates {
        playlist_id: String,
        playlist_name: String,
        items: Vec<PlayableItem>,
        position: Option<u32>,
        duplicate_uris: Vec<String>,
    },
    Shortcuts,
    /// The signed-in account is not Premium, so nothing will play.
    PremiumNeeded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Error,
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub message: String,
    pub kind: ToastKind,
    pub created: Instant,
    /// At most one follow-up, like Show in folder or Undo, drawn as a
    /// button on the toast. A toast with one stays a little longer.
    pub action: Option<(String, Action)>,
}

impl Toast {
    /// How long this toast stays on screen.
    pub fn lifetime(&self) -> std::time::Duration {
        if self.action.is_some() {
            std::time::Duration::from_millis(6_000)
        } else {
            std::time::Duration::from_millis(3_200)
        }
    }
}

/// One setting changed on the Settings page or the sign-in page.
///
/// `Debug` is written by hand: actions are formatted into test messages and
/// logs, and the Client ID and the proxy's sign-in must never show there.
#[derive(Clone)]
pub enum SettingChange {
    /// The personal Spotify app's Client ID, trimmed and not empty. `None`
    /// clears it, which only the sign-in page's field does.
    WebClientId(Option<String>),
    DeviceName(String),
    /// The audio output's buffer, which only Windows offers.
    AudioBufferMs(u32),
    /// A setting that is on or off.
    Switch(SettingSwitch, bool),
    TrayIcon(crate::settings::TrayIcon),
    VaultSignins(bool),
    Bitrate(u16),
    /// How long a song plays before its beat is read, or never.
    BeatKeyAfterSecs(Option<u8>),
    DownloadFormat(String),
    DownloadQuality(String),
    AudioCacheMb(u64),
    /// The interface's zoom, which applies at once.
    Zoom(f32),
    ProxyMode(crate::settings::ProxyMode),
    /// The manual proxy's fields as typed; a draft until Apply.
    ProxyForm(ProxyForm),
}

impl std::fmt::Debug for SettingChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WebClientId(_) => f.debug_tuple("WebClientId").field(&HIDDEN).finish(),
            Self::DeviceName(name) => f.debug_tuple("DeviceName").field(name).finish(),
            Self::AudioBufferMs(ms) => f.debug_tuple("AudioBufferMs").field(ms).finish(),
            Self::Switch(switch, on) => f.debug_tuple("Switch").field(switch).field(on).finish(),
            Self::TrayIcon(icon) => f.debug_tuple("TrayIcon").field(icon).finish(),
            Self::VaultSignins(on) => f.debug_tuple("VaultSignins").field(on).finish(),
            Self::Bitrate(kbps) => f.debug_tuple("Bitrate").field(kbps).finish(),
            Self::BeatKeyAfterSecs(secs) => f.debug_tuple("BeatKeyAfterSecs").field(secs).finish(),
            Self::DownloadFormat(format) => f.debug_tuple("DownloadFormat").field(format).finish(),
            Self::DownloadQuality(quality) => {
                f.debug_tuple("DownloadQuality").field(quality).finish()
            }
            Self::AudioCacheMb(mb) => f.debug_tuple("AudioCacheMb").field(mb).finish(),
            Self::Zoom(zoom) => f.debug_tuple("Zoom").field(zoom).finish(),
            Self::ProxyMode(mode) => f.debug_tuple("ProxyMode").field(mode).finish(),
            Self::ProxyForm(form) => f.debug_tuple("ProxyForm").field(form).finish(),
        }
    }
}

/// What a redacted value prints as.
const HIDDEN: &str = "<hidden>";

/// The manual proxy form's fields. `Debug` hides the username and password.
#[derive(Clone)]
pub struct ProxyForm {
    pub host: String,
    pub port: String,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for ProxyForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyForm")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &HIDDEN)
            .field("password", &HIDDEN)
            .finish()
    }
}

/// The settings the Settings page turns on and off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingSwitch {
    KeepPlayingInBackground,
    /// macOS only.
    MacShowInDock,
    /// macOS only.
    MacNotchWidget,
    EdgeEnabled,
    LocalFilesOnPhone,
    Normalisation,
    Autoplay,
    Gapless,
    DownloadTray,
    AudioCache,
    AccentFromArt,
    SidebarCompact,
    TracklistCompact,
    MiddleClickAutoscroll,
    ReduceMotion,
    StreamerMode,
    CheckForUpdates,
    DownloadUpdatesAutomatically,
}

impl SettingSwitch {
    /// Whether the setting is on.
    pub fn get(self, settings: &crate::settings::Settings) -> bool {
        match self {
            Self::KeepPlayingInBackground => settings.keep_playing_in_background,
            Self::MacShowInDock => settings.mac_show_in_dock,
            Self::MacNotchWidget => settings.mac_notch_widget,
            Self::EdgeEnabled => settings.edge_enabled,
            Self::LocalFilesOnPhone => settings.local_files_on_phone,
            Self::Normalisation => settings.normalisation,
            Self::Autoplay => settings.autoplay,
            Self::Gapless => settings.gapless,
            Self::DownloadTray => settings.download_tray,
            Self::AudioCache => settings.audio_cache,
            Self::AccentFromArt => settings.accent_from_art,
            Self::SidebarCompact => settings.sidebar_compact,
            Self::TracklistCompact => settings.tracklist_compact,
            Self::MiddleClickAutoscroll => settings.middle_click_autoscroll,
            Self::ReduceMotion => settings.reduce_motion,
            Self::StreamerMode => settings.streamer_mode,
            Self::CheckForUpdates => settings.check_for_updates,
            Self::DownloadUpdatesAutomatically => settings.download_updates_automatically,
        }
    }

    /// The setting itself, to turn on or off.
    pub fn field(self, settings: &mut crate::settings::Settings) -> &mut bool {
        match self {
            Self::KeepPlayingInBackground => &mut settings.keep_playing_in_background,
            Self::MacShowInDock => &mut settings.mac_show_in_dock,
            Self::MacNotchWidget => &mut settings.mac_notch_widget,
            Self::EdgeEnabled => &mut settings.edge_enabled,
            Self::LocalFilesOnPhone => &mut settings.local_files_on_phone,
            Self::Normalisation => &mut settings.normalisation,
            Self::Autoplay => &mut settings.autoplay,
            Self::Gapless => &mut settings.gapless,
            Self::DownloadTray => &mut settings.download_tray,
            Self::AudioCache => &mut settings.audio_cache,
            Self::AccentFromArt => &mut settings.accent_from_art,
            Self::SidebarCompact => &mut settings.sidebar_compact,
            Self::TracklistCompact => &mut settings.tracklist_compact,
            Self::MiddleClickAutoscroll => &mut settings.middle_click_autoscroll,
            Self::ReduceMotion => &mut settings.reduce_motion,
            Self::StreamerMode => &mut settings.streamer_mode,
            Self::CheckForUpdates => &mut settings.check_for_updates,
            Self::DownloadUpdatesAutomatically => &mut settings.download_updates_automatically,
        }
    }
}

/// Actions emitted while drawing and applied afterward to avoid borrow conflicts.
#[derive(Clone, Debug)]
pub enum Action {
    /// Make a code for a phone to type.
    LinkPhone,
    /// Works the linked phone's own player while it plays there: `toggle`,
    /// `next` or `previous`.
    PhoneControl(&'static str),
    /// Brings what the phone plays itself over here, from where it is, and stops it there.
    TakeFromPhone,
    /// Puts songs just removed from a playlist back where they were.
    UndoPlaylistRemoval {
        playlist_id: String,
        /// Runs of neighbouring songs by their old position, first to last, so each
        /// goes back into the list as it stood when it was removed.
        runs: Vec<(u32, Vec<PlayableItem>)>,
    },
    /// Get a YouTube song ready, since the pointer has settled on it.
    WarmYouTube(String),
    ChooseArtistAccount {
        artist_id: String,
        side: crate::artist_sources::Side,
        choice: ArtistChoice,
    },
    ToggleShowAllElsewhere {
        artist_id: String,
        list: ElsewhereList,
    },
    SortElsewhereByDate {
        artist_id: String,
        newest: bool,
    },
    Friends(crate::friends::Action),
    /// Listening together with the group. See [`crate::friends::live`].
    Live(crate::friends::live::Action),
    /// Read a playlist whole, to share it or make it a party's background.
    GroupPlaylist {
        uri: String,
        name: String,
        purpose: GroupPlaylistUse,
    },
    /// A party's link was opened: ask first, then join.
    JoinPartyLink {
        group: String,
        party: String,
    },
    SetDiscordPresence(bool),
    ShowToast(String),
    /// The Group page's statistics.
    Stats(crate::stats::Action),
    /// Download a song a friend shared, by the share's id, so it lands as
    /// a file ready to drag into a DAW.
    DownloadShare(String),
    /// Show a downloaded file in its folder.
    RevealFile(std::path::PathBuf),
    /// Drag a downloaded file out of the window, into a DAW or a folder.
    /// Falls back to showing it where dragging out is not supported.
    DragFileOut(std::path::PathBuf),
    Download(Vec<PlayableItem>),
    DownloadAll {
        uri: String,
        name: String,
    },
    CancelDownload(u64),
    ConnectSoundCloud,
    ToggleSoundCloudLike(String),
    ToggleSoundCloudRepost(String),
    LoadSoundCloudFollowing {
        more: bool,
    },
    DisconnectSoundCloud,
    Open(Page),
    /// Opens the radio of a song shown in a list, after caching the row's
    /// song so the page has its name and cover (#644).
    OpenSongRadio {
        uri: String,
        track: Box<Track>,
    },
    /// Extracts a page's tint while its library row is hovered.
    PrepareTint(String),
    OpenUri(String),
    /// A Spotify link from outside the app: its page opens and the window
    /// comes forward, once the account is signed in.
    OpenLink(String),
    AddPlaylistLink(String),
    /// Close an external picker before applying its selected destination.
    PlaylistLinkChosen,
    Back,
    Forward,
    PlayContext {
        uri: String,
        offset_uri: Option<String>,
        offset_index: Option<u32>,
    },
    /// Search one kind of thing and play the best match, as
    /// `spotifast play-search` asks. Queued like the other play actions so
    /// it takes precedence in the order it was asked for.
    PlaySearch {
        kind: String,
        query: String,
    },
    /// The match a play-search found, played only if nothing has taken
    /// precedence since: a newer play queued in the same frame as the
    /// answer must still win.
    PlaySearchMatch {
        uri: String,
        serial: u64,
    },
    /// Play one episode, from `resume_ms` when the row, card or button
    /// that asked showed it as started.
    PlayEpisode {
        uri: String,
        resume_ms: Option<u32>,
    },
    /// Open the file dialog for songs to share with the group.
    ChooseSongsToShare,
    /// Go to Soloist's setup steps in Settings.
    OpenSoloistSetup,
    /// Send the playing song to the group.
    SharePlaying,
    /// Go to the songs people shared from their own files.
    OpenSharedFiles,
    PlayUris {
        uris: Vec<String>,
        index: u32,
    },
    PlayFromRow {
        context: RowContext,
        uri: String,
        index: u32,
    },
    ShufflePlay(String),
    TogglePlay,
    Next,
    Previous,
    Seek(u32),
    SeekBy(i64),
    SetVolume(u8),
    /// Preview volume locally during a drag; send it to Spotify on release.
    PreviewVolume(u8),
    VolumeBy(i8),
    ToggleMute,
    ToggleShuffle,
    CycleRepeat,
    SetShuffle(bool),
    SetRepeat(crate::player::RepeatMode),
    AddToQueue {
        uri: String,
        label: String,
    },
    ToggleSaved(String),
    /// Queue several songs in order and show one notification.
    QueueMany {
        songs: Vec<(String, String)>,
    },
    /// Put songs first in the manual queue, in order, only on this computer.
    PlayNext {
        items: Vec<PlayableItem>,
    },
    /// Move a row within the manually queued "Playing next" section, from a
    /// drag dropped back on the queue. Only applied while the local player
    /// is the active target; see [`crate::app::App::queue_locally_reorderable`].
    MoveInQueue {
        from: usize,
        to: usize,
    },
    /// Insert dragged songs into "Playing next" at a position, instead of
    /// always appending like `QueueMany`. Falls back to appending when the
    /// local player is not the active target.
    InsertInQueue {
        items: Vec<PlayableItem>,
        position: usize,
    },
    /// Take rows out of the manually queued "Playing next" section, each
    /// named by its index in the queue and the song it holds there. Only
    /// applied while the local player is the active target; see
    /// [`crate::app::App::queue_locally_reorderable`].
    RemoveFromQueue {
        rows: Vec<(usize, String)>,
    },
    /// Set saved state for several songs explicitly.
    SetSavedMany {
        uris: Vec<String>,
        saved: bool,
    },
    /// Copy a complete SoundCloud set into local playlist storage only.
    AddSoundCloudPlaylist {
        uri: String,
        playlist_id: String,
        playlist_name: String,
    },
    AddToPlaylist {
        playlist_id: String,
        playlist_name: String,
        items: Vec<PlayableItem>,
    },
    /// Copy dragged songs into an open playlist at an absolute position.
    InsertInPlaylist {
        playlist_id: String,
        position: u32,
        items: Vec<PlayableItem>,
    },
    ConfirmAddToPlaylist {
        playlist_id: String,
        playlist_name: String,
        items: Vec<PlayableItem>,
        position: Option<u32>,
    },
    /// Done in the heart's checklist: unlike first, then out of `remove`,
    /// then into `add`.
    UpdatePlaylists {
        item: Box<PlayableItem>,
        unlike: bool,
        add: Vec<(String, String)>,
        remove: Vec<String>,
    },
    RemoveFromPlaylist {
        playlist_id: String,
        uris: Vec<String>,
        /// The picked rows' server positions, one for each of `uris`, when
        /// the view knows them; empty otherwise. With them, a song the list
        /// holds more than once loses only the picked copies.
        positions: Vec<u32>,
    },
    MoveInPlaylist {
        playlist_id: String,
        from: u32,
        to: u32,
    },
    SaveMixedPlaylist {
        id: Option<String>,
        name: String,
        description: String,
        tracks: Vec<Track>,
    },
    DuplicateMixedPlaylist(String),
    ImportMixedPlaylist(String),
    ShowDialog(Dialog),
    CloseDialog,
    CreatePlaylist {
        name: String,
        public: bool,
        add_uris: Vec<String>,
    },
    ChoosePlaylistCover(String),
    UploadPlaylistCover(String),
    UpdatePlaylist {
        id: String,
        name: String,
        description: String,
        public: Option<bool>,
    },
    DeletePlaylist(String),
    Transfer(String),
    /// Send the account to a receiver found on the local network.
    ActivateReceiver(Box<crate::zeroconf::Receiver>),
    RefreshDevices,
    /// List this computer's audio outputs for the device picker.
    ListOutputDevices,
    /// Start Siphon when the person logs in, this way, or not at all.
    SetStartWithComputer(Option<fastframe_autostart::Start>),
    /// Play through this output, by name; `None` is the system default.
    SetAudioDevice(Option<String>),
    /// Empty Next up of its queued songs, keeping the context's own.
    ClearQueue,
    /// Save the current and upcoming queue as a playlist.
    SaveQueueAsPlaylist,
    /// Save a radio page's songs to a new playlist, by the seed's URI.
    SaveRadio(String),
    /// Hide a song in one of Spotify's playlists, or show it again (#779).
    SetHiddenInPlaylist {
        playlist_uri: String,
        track_uri: String,
        hidden: bool,
    },
    RefreshQueue,
    CopyLink(String),
    /// Copy picked songs' links, one per line, and remember the songs so a
    /// paste of the same links can show their rows at once.
    CopySongs(Vec<PlayableItem>),
    /// Append the Spotify song links in pasted text to an editable playlist.
    PasteSongs {
        playlist_id: String,
        text: String,
    },
    /// Open a web page in the browser.
    OpenUrl(String),
    SetPrereleaseSaved {
        uri: String,
        saved: bool,
    },
    /// Pre-save an upcoming release, or remove its pre-save, by the resolved
    /// album URI Spotify's collection names.
    SetUpcomingSaved {
        album_uri: String,
        saved: bool,
    },
    OpenInSpotify(String),
    Search(String),
    /// The search field was emptied or its selection typed over, so the
    /// next query starts a new run of typing.
    EndSearchRun,
    ForgetSearch(String),
    SetSearchFilter(SearchFilter),
    SetSearchSource(SearchSource),
    /// Start an independent runtime search under the current query serial.
    SearchSoundCloud {
        query: String,
        serial: u64,
    },
    /// Open a native SoundCloud playlist or uploader page.
    OpenSoundCloud(String),
    /// Follow someone on SoundCloud, or stop.
    ToggleSoundCloudFollow {
        id: u64,
        name: String,
        image: Option<String>,
    },
    /// Sign in to YouTube with the keys in the dialog.
    ConnectYouTube,
    CancelYouTubeConnect,
    DisconnectYouTube,
    SyncYouTube,
    /// Add the follows and likes kept only here to the connected account.
    SendYouTubeLocalUp,
    /// Follow a YouTube channel, here in the app, or stop.
    ToggleYouTubeFollow(crate::youtube::likes::Channel),
    /// Search YouTube for the committed query, or its next page.
    SearchYouTube {
        more: bool,
    },
    MoreSoundCloud(SoundCloudSearchKind),
    SetTopPeriod(TopPeriod),
    FocusSearch,
    LoadMore(Page),
    LoadWindow {
        page: Page,
        position: u32,
    },
    RetryWindow(Page),
    LoadMoreRecents,
    ReloadRecents,
    SetQueueTab(QueueTab),
    LoadMoreArtistAlbums(String),
    SetDiscographyFilter {
        artist_id: String,
        filter: DiscographyFilter,
    },
    ToggleShowAllTop(String),
    Reload(Page),
    SignIn,
    CancelSignIn,
    SignOut,
    /// Add, replace, or remove the optional personal Web API app.
    ConfigurePersonalWebApp,
    /// The listener closed the banner saying Spotify refused a song's
    /// audio key.
    CloseAudioKeyBanner,
    /// Opens the device picker, to play on a device that fetches its own
    /// audio. Unlike [`Action::ToggleDevicesPopup`] it never closes it.
    PlayOnAnotherDevice,
    ToggleSidebar,
    ToggleQueuePanel,
    ToggleLyricsPanel,
    /// The Lyrics tab in Now playing is open: fetch this song's words there,
    /// without opening the side panel.
    RequestLyrics,
    /// Show or hide what friends are listening to, in the right panel.
    ToggleFriendsPanel,
    SetLyricsFullscreen(bool),
    LyricsLineShown(Option<usize>),
    FollowLyrics,
    PauseLyricsFollow,
    RetryLyrics,
    /// Credits for any track row, independent of current playback.
    RequestCredits(String),
    CancelCredits(String),
    /// Work out a song's BPM and key from its audio, for any row or the
    /// player bar. Answered by the backend off the UI thread.
    RequestBpmKey(String),
    /// Stop a BPM and key read that is still running.
    CancelBpmKey(String),
    ToggleDevicesPopup,
    /// Ask GitHub for the latest release and report the result to the user.
    CheckForUpdates,
    ShowUpdate,
    DownloadUpdate,
    InstallUpdate,
    SettingsChanged,
    /// A control on the Settings page changed one setting. Applied after
    /// the page draws, and then saved like [`Action::SettingsChanged`].
    Setting(SettingChange),
    SetTheme(crate::settings::ThemeChoice),
    /// Draw the interface in this language from the next frame on.
    SetLanguage(crate::settings::LanguageChoice),
    OpenThemesFolder,
    SetCustomTheme(String),
    /// Follow system shows this palette file (or Siphon's own with
    /// `None`) while the system is in this appearance.
    SetPairTheme(fastframe_theme::Base, Option<String>),
    ReloadThemes,
    SetLibraryByYou(bool),
    SetLibrarySort {
        shelf: crate::settings::LibraryShelf,
        sort: crate::settings::LibrarySort,
    },
    SetLibraryGrid(bool),
    ToggleLibraryFolder(String),
    ArrangeLibrary {
        pinned: Vec<String>,
        /// A drag outside the pin block selects this local playlist order.
        playlist_order: Option<Vec<String>>,
    },
    SetSoloist(bool),
    RetrySoloist,
    RestartEngine,
    /// Rebuild the HTTP client with the proxy in settings. Local playback
    /// restarts only when its HTTP proxy changed.
    ApplyProxy,
    ProxyEdited,
    EnablePlayback,
    ShowWindow,
    HideWindow,
    ClearArtCache,
    /// Clear local play history.
    ClearPlayHistory,
    /// Open or close the Winamp window.
    ToggleWinampWindow,
    /// Select a skin, or the built-in skin for `None`.
    SetSkin(Option<String>),
    /// Install and select a skin file.
    InstallSkin(std::path::PathBuf),
    /// Screen pixels per skin pixel in the Winamp window.
    SetSkinScale(u8),
    ToggleWinampOnTop,
    SetWinampTaskbar(bool),
    /// Windows: draw Siphon's own title bar instead of the standard one.
    SetCustomTitlebar(bool),
    OpenSkinsFolder,
    /// Pick the folder a playlist's local files play from.
    ChooseLocalFilesFolder,
    /// Pick the folder the Siphon helper saves downloads in.
    ChooseDownloadFolder,
    /// Stop playing local files.
    ForgetLocalFilesFolder,
    OpenLocalFilesFolder,
    /// Pick a different skin each time the mini player opens.
    SetRandomSkin(bool),
    /// Cycle bars, scope, and off.
    CycleVisualiser,
    /// A click on the player bar's empty space: spectrum, waveform, off.
    CyclePlayerBarVis,
    /// Set the visualizer mode directly.
    SetVisualiser(crate::settings::VisMode),
    /// Open or close the playlist window under the mini player.
    ToggleWinampPlaylist,
    /// The playlist window's height, in skin pixels.
    SetPlaylistHeight(u32),
    /// Open or close the equalizer window under the mini player.
    ToggleWinampEq,
    /// Switch the equalizer's effect on the sound on or off.
    ToggleEq,
    SetEqBand(usize, f32),
    SetEqPreamp(f32),
    /// One of Winamp's presets, by its place in the list.
    ApplyEqPreset(usize),
    /// A preset saved here, by name: its preamp and bands.
    ApplyUserEqPreset(String),
    /// Save the preamp and bands as a preset of this name, replacing one
    /// already saved under it.
    SaveEqPreset(String),
    /// Forget a saved preset, by name.
    DeleteEqPreset(String),
    /// The balance, -1 all left to 1 all right.
    SetBalance(f32),
    ToggleMono,
    /// Roll the playlist window up to its title bar, or down again.
    ToggleWinampPlaylistShade,
    /// Roll the equalizer window up to its title bar, or down again.
    ToggleWinampEqShade,
    /// Close the window the way its close button does: into the tray when
    /// that is on, out of the app otherwise.
    CloseWindow,
    /// Roll the main window up to its title bar, or down again.
    ToggleWinampShade,
    Quit,
}

#[cfg(test)]
mod finite_scroll_tests {
    use super::*;

    #[test]
    fn soundcloud_collection_pages_preserve_source_and_round_trip() {
        for uri in ["soundcloud:playlist:12", "soundcloud:user:34"] {
            let page = Page::SoundCloud(uri.into());
            assert_eq!(Page::decode(&page.encode()), Some(page.clone()));
            assert_eq!(Page::from_uri(uri), Some(page));
        }
        assert_eq!(Page::from_uri("soundcloud:track:12"), None);
        assert_eq!(Page::from_uri("soundcloud:playlist:invalid"), None);
        assert_eq!(
            Page::from_uri("spotify:playlist:12"),
            Some(Page::Playlist("12".into()))
        );
    }

    fn page(offset: u32, count: u32, total: u32) -> Page_<u32> {
        Page_ {
            items: (offset..offset + count).collect(),
            offset,
            limit: count,
            total,
            next: (offset + count < total).then(|| "next".into()),
        }
    }

    #[test]
    fn a_failed_backward_window_can_retry_from_the_end() {
        let mut list = PagedList::default();
        list.absorb(950, page(950, 50, 1000));
        assert_eq!(list.next_offset, None);
        assert_eq!(list.window_at(920, 50), Some(900));
        list.fail("Offline".into());
        assert!(list.can_load_more());
        assert_eq!(list.window_request, Some(900));
    }

    #[test]
    fn late_cache_preserves_an_adjacent_request_and_its_cached_tail() {
        let mut list = PagedList::default();
        list.absorb(0, page(0, 50, 1000));
        list.window_at(60, 50);
        list.adopt_cached_prefix((0..500).collect(), 1000, Some(500));
        assert!(list.loading);
        list.absorb(50, page(50, 50, 1000));
        assert_eq!(list.items.len(), 500);
        assert_eq!(list.items[60], 60);
    }

    #[test]
    fn catalog_pages_keep_rows_when_nulls_shorten_a_page() {
        let mut list = PagedList::default();
        list.absorb(0, page(0, 49, 100));
        list.absorb(50, page(50, 50, 100));
        assert_eq!(list.base_offset, 0);
        assert_eq!(list.items.len(), 99);
        assert_eq!(list.items[0], 0);
    }

    #[test]
    fn distant_windows_keep_the_total_and_return_without_a_request() {
        let mut list = PagedList::default();
        list.absorb(0, page(0, 50, 1000));
        assert_eq!(list.window_at(720, 50), Some(700));
        assert_eq!(list.total, Some(1000));
        list.absorb(700, page(700, 50, 1000));
        assert_eq!(list.items[20], 720);
        assert_eq!(list.window_at(10, 50), None);
        assert_eq!(list.base_offset, 0);
        assert_eq!(list.items[10], 10);
        assert_eq!(list.window_at(720, 50), None);
        assert_eq!(list.base_offset, 700);
    }

    #[test]
    fn adjacent_windows_join_in_both_directions() {
        let mut list = PagedList::default();
        list.absorb(0, page(0, 50, 200));
        assert_eq!(list.window_at(55, 50), Some(50));
        list.absorb(50, page(50, 50, 200));
        assert_eq!(list.base_offset, 0);
        assert_eq!(list.items, (0..100).collect::<Vec<_>>());
        assert_eq!(list.window_at(155, 50), Some(150));
        list.absorb(150, page(150, 50, 200));
        assert!(!list.is_complete());
        assert_eq!(list.window_at(120, 50), Some(100));
        list.absorb(100, page(100, 50, 200));
        assert_eq!(list.items, (0..200).collect::<Vec<_>>());
        assert!(list.is_complete());
    }

    #[test]
    fn overlapping_initial_album_page_is_replaced_by_the_full_window() {
        let mut list = PagedList::default();
        list.absorb(0, page(0, 20, 200));
        assert_eq!(list.window_at(25, 50), Some(0));
        list.absorb(0, page(0, 50, 200));
        assert!(
            list.windows.is_empty(),
            "superseded prefix must not stay cached"
        );
    }

    #[test]
    fn filling_a_partial_window_keeps_existing_rows_visible() {
        let mut list = PagedList::default();
        list.absorb(0, page(0, 49, 1000));
        assert_eq!(list.window_at(49, 50), Some(0));
        assert_eq!(list.items, (0..49).collect::<Vec<_>>());
        list.absorb(0, page(0, 50, 1000));
        assert_eq!(list.items, (0..50).collect::<Vec<_>>());
    }

    #[test]
    fn overlapping_windows_keep_server_positions_after_an_edit() {
        let mut list = PagedList::default();
        list.absorb(701, page(701, 50, 1000));
        assert_eq!(list.window_at(700, 50), Some(700));
        assert_eq!(
            list.items[0], 701,
            "loaded songs stay visible during the request"
        );
        list.absorb(700, page(700, 50, 1000));
        assert_eq!(list.base_offset, 700);
        assert_eq!(list.items, (700..751).collect::<Vec<_>>());
    }

    #[test]
    fn failed_window_does_not_retry_every_frame() {
        let mut list = PagedList::default();
        list.absorb(0, page(0, 50, 200));
        assert_eq!(list.window_at(150, 50), Some(150));
        assert_eq!(list.window_at(150, 50), None);
        list.fail("offline".into());
        assert_eq!(list.window_at(150, 50), None);
    }
}

#[cfg(test)]
mod source_guard_tests {
    use super::*;

    #[test]
    fn retained_row_budget_includes_publisher_metadata_and_share_links() {
        let baseline = track_retained_bytes(&Track::default());
        let mut track: Track = serde_json::from_value(serde_json::json!({
            "publisher_metadata": {
                "isrc":"USAAA2600001", "artist":"Artist", "album_title":"Album",
                "release_title":"Release", "writer_composer":"Writer", "publisher":"Publisher",
                "p_line":"2026 Label", "upc_or_ean":"0123456789012"
            },
            "linked_from":{"id":"original", "uri":"spotify:track:original"},
            "release_date":"2026-10-30", "label_name":"Label",
            "external_ids":{"isrc":"USAAA2600001"},
            "external_urls":{"spotify":"https://soundcloud.com/artist/private/s-fixture"}
        }))
        .unwrap();
        let metadata_bytes = track_retained_bytes(&track);
        assert!(metadata_bytes > baseline + std::mem::size_of::<PublisherMetadata>());
        track.publisher_metadata.as_mut().unwrap().publisher = Some("x".repeat(4096));
        assert!(track_retained_bytes(&track) >= metadata_bytes + 4096 - "Publisher".len());
        let without_set = track_retained_bytes(&track);
        let set_url = "https://soundcloud.com/artist/sets/private/s-fixture";
        track.album = Some(Album {
            external_urls: crate::api::models::ExternalUrls {
                spotify: Some(set_url.into()),
            },
            ..Default::default()
        });
        assert_eq!(track_retained_bytes(&track), without_set + set_url.len());
        let json = serde_json::to_value(&track).unwrap();
        assert_eq!(json["publisher_metadata"]["isrc"], "USAAA2600001");
        assert_eq!(json["linked_from"]["uri"], "spotify:track:original");
    }

    #[test]
    fn soundcloud_pages_preserve_scheme_and_history_keys() {
        for (uri, expected) in [
            (
                "soundcloud:user:123",
                Page::SoundCloud("soundcloud:user:123".into()),
            ),
            (
                "soundcloud:playlist:123",
                Page::SoundCloud("soundcloud:playlist:123".into()),
            ),
            ("spotify:artist:123", Page::Artist("123".into())),
            ("spotifast:playlist:123", Page::MixedPlaylist("123".into())),
        ] {
            assert_eq!(Page::from_uri(uri), Some(expected.clone()));
            assert_eq!(Page::decode(&expected.encode()), Some(expected));
        }
        assert_eq!(Page::from_uri("soundcloud:album:123"), None);
        assert_eq!(Page::from_uri("spotify:artist:123:456"), None);
        let artist = ArtistRef {
            id: Some("123".into()),
            uri: Some("soundcloud:user:123".into()),
            ..Default::default()
        };
        assert_eq!(
            Page::for_artist(&artist),
            Some(Page::SoundCloud("soundcloud:user:123".into()))
        );
    }
}
