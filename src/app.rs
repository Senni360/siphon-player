//! The application: state, event handling, and the actions views ask for.

mod download_actions;
mod edge;
mod extension_bridge;
mod group;
mod hybrid;
mod live;
pub(crate) mod playlist_sources;
pub(crate) mod remote;
mod soundcloud_library;
mod state;
pub mod stats;
mod youtube;
pub use hybrid::{PendingHybridSnapshot, PlaybackOwner};

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::Color32;

use crate::api::PlayRequest;
use crate::api::models::{
    Album, Artist, ArtistRef, Device, PlayableItem, PlaybackState, Playlist, PlaylistItem, Queue,
    Show, Track, TrackCount, User, UserRef, pick_image,
};
use crate::backend::{
    ApiRequest, ApiResponse, AuthStatus, Backend, Command, Event, LocalPlayback, LyricsRequest,
    PLAYLIST_PAGE_SIZE, PlaylistCacheRows, RecentsFor, RemoteAction, Waker,
};
use crate::held::{Held, Latest};
use crate::i18n::{Locale, gettext, ngettext};
use crate::model::QueueTab;
use crate::model::*;
use crate::paths::AppDirs;
use crate::player::{EngineConfig, LoadSpec, LocalState, Playback, PlayerCommand, RepeatMode};
use crate::settings::{CachedRootlist, SessionState, Settings, ThemeChoice};
use crate::single_instance::ControlCommand;
use crate::theme::{self, Palette};
use crate::util;
use fastframe_now_playing::{
    Command as MediaCommand, NowPlaying as MediaControls, Playback as MediaPlayback,
    Repeat as MediaRepeat, State as MediaState, Track as MediaTrack,
};
use state::{
    AssumedContext, ForYouInputs, ForYouState, HeldUpdate, LyricsState, PendingRemoteVolume,
    PlaybackHolds, ProxyState, QueueShufflePending, QueueSync, TrackConfirmation, TrackIntent,
    UpdateState,
};

const REMOTE_POLL_ACTIVE: Duration = Duration::from_secs(4);
const REMOTE_POLL_IDLE: Duration = Duration::from_secs(20);
/// The shortest regular gap between playback polls, which spend the Web API
/// quota.
const REMOTE_POLL_MIN: Duration = Duration::from_secs(15);
/// How long after a command to another device, or a switch to one, polls are
/// not held to `REMOTE_POLL_MIN`, so the result is confirmed before the
/// optimistic holds run out.
const REMOTE_COMMAND_WINDOW: Duration = Duration::from_secs(10);
/// With nobody able to see the window and nothing playing anywhere.
const REMOTE_POLL_UNSEEN: Duration = Duration::from_secs(30);

const REMOTE_FRESH: Duration = Duration::from_secs(60);
/// How often the open Friend activity panel asks for news.
const FRIENDS_POLL: Duration = Duration::from_secs(15);
const DEVICES_FRESH: Duration = Duration::from_secs(12);
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(280);
/// How long a suspend or the end of the session waits for pending file
/// writes. fastframe-power holds the system back for 1.5 s before a
/// suspend (3 s at the end of a session), so a longer wait would only
/// answer after the system has gone ahead without us.
const SUSPEND_FLUSH_TIMEOUT: Duration = Duration::from_millis(1500);
/// How old the saved resume point may grow while music plays.
const SESSION_REFRESH: Duration = Duration::from_secs(30);
/// The longest the app sleeps in the tray with nothing due.
const HEADLESS_SLEEP: Duration = Duration::from_secs(2);
/// How long a playlist list Spotify turned away waits before it is asked
/// for again.
const PLAYLISTS_RETRY: Duration = Duration::from_secs(60);
/// How long background work goes on before the top bar's spinner shows it,
/// so fast answers never flash it.
const BACKGROUND_QUIET: Duration = Duration::from_secs(1);
/// How often coming back to the window reads the playlist tree again.
const ROOTLIST_REFRESH: Duration = Duration::from_secs(5);
/// How far into a song Previous restarts it rather than stepping back,
/// matching what librespot does during playback.
const RESTART_BEFORE_PREVIOUS: u32 = 3_000;

/// Match other interface animations. egui subtracts the predicted frame time
/// from delayed repaints, so 33 ms drives roughly one frame per 16 ms.
const TOAST_FRAME: Duration = Duration::from_millis(33);
const OPTIMISTIC_HOLD: Duration = Duration::from_millis(2500);

/// How long a newly started context remains visible while Spotify catches up.
/// During local takeover, Spotify may briefly alternate between old and new
/// context state.
const ASSUMED_CONTEXT_HOLD: Duration = Duration::from_secs(8);
/// How long the interface trusts its own play/pause over a polled state that
/// has not caught up yet. Spotify can take a moment to report a command it
/// has already carried out.
const PLAYBACK_HOLD: Duration = Duration::from_secs(6);
/// The pending-play key a pause or resume is recorded under. A toggle is
/// not a load: nothing has to be fetched before the state asked for can
/// show, so it never counts as a play waiting to start.
const TOGGLE_PENDING_KEY: &str = "::toggle";
/// Delay before checking playback again after a command.
const REMOTE_RECHECK: Duration = Duration::from_millis(1200);
/// The least time between two playback polls asked for by a push, from
/// Spotify's Connect cluster or from Soloist. A burst of pushes is one poll,
/// and one more after it for whatever came in while it was out.
const REMOTE_PUSH_SPACING: Duration = Duration::from_secs(1);
/// How long after Soloist says it changed that its poll goes out: Soloist
/// tells before the Web API knows.
const SOLOIST_PUSH_DELAY: Duration = Duration::from_millis(700);
/// Delay before checking the queue after a local change.
const QUEUE_RECHECK: Duration = Duration::from_millis(700);
/// Number of stale queue responses accepted before trusting Spotify's state.
const QUEUE_STALE_RETRIES: u8 = 6;
/// Duplicate queue requests within this window count as one click.
const QUEUE_ADD_DEBOUNCE: Duration = Duration::from_millis(1500);
/// How long an activated receiver may take to appear in Spotify's device list.
const TRANSFER_WAIT: Duration = Duration::from_secs(20);
/// How many played contexts the sidebar's Recently played order keeps.
const RECENT_CONTEXTS_KEPT: usize = 60;
const CONTAINS_BATCH: usize = 40;

pub struct RemoteSnapshot {
    pub state: PlaybackState,
    pub received_at: Instant,
}

/// The row a song was started from, so a list holding that song more than
/// once marks only the copy that was chosen.
struct PlayedRow {
    /// The playlist, album or collection the row belongs to.
    context: String,
    /// Whether the row was in a sorted or filtered view, whose indices are
    /// places among the view's playable songs rather than server positions.
    view: bool,
    index: u32,
    uri: String,
}

/// What saving the edit dialog sends: only the details that changed.
struct PlaylistDetailChanges {
    name: Option<String>,
    description: Option<String>,
    public: Option<bool>,
    /// The description was cleared, which Spotify doesn't allow.
    kept_description: bool,
}

/// The playing item as the interface sees it, whichever device plays it.
#[derive(Clone, Debug, PartialEq)]
pub struct NowPlaying {
    pub local: bool,
    pub device_name: Option<String>,
    /// Spotify's device type, such as "Smartphone", for the device's icon.
    pub device_kind: Option<String>,
    pub uri: String,
    pub id: Option<String>,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub subtitle: String,
    pub album_name: String,
    pub album_id: Option<String>,
    pub show_id: Option<String>,
    pub art_url: Option<String>,
    pub art_small: Option<String>,
    pub duration_ms: u32,
    pub position_ms: u32,
    pub playing: bool,
    pub loading: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub volume_percent: u8,
    pub can_control: bool,
    /// Whether Spotify lets this app change the device's volume. A phone
    /// playing over Bluetooth, for one, reports that it does not.
    pub can_set_volume: bool,
    pub is_episode: bool,
    /// The remembered song from the last session, shown paused before a
    /// first press. Nothing is playing yet.
    pub resuming: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Local,
    Remote(Option<String>),
}

struct PendingAlbumQueue {
    id: String,
    label: String,
    target: Target,
    offset: u32,
    tracks: Vec<Track>,
}

struct PendingQueueAdd {
    item: PlayableItem,
    at: Instant,
    /// Position in `manual_queue`, adjusted whenever an earlier row leaves.
    manual_index: usize,
    /// Remote write and position within it, until Spotify accepts this copy.
    write: Option<(u64, usize)>,
}

/// Song links pasted into a playlist, in clipboard order, while some of
/// the songs are still being looked up.
struct PendingPaste {
    playlist_id: String,
    playlist_name: String,
    uris: Vec<String>,
    /// The songs known so far, by the pasted URI.
    found: HashMap<String, PlayableItem>,
    /// Links Spotify had no song for, or that name an unknown episode.
    missing: HashSet<String>,
}

impl PendingPaste {
    fn settled(&self) -> bool {
        self.uris
            .iter()
            .all(|uri| self.found.contains_key(uri) || self.missing.contains(uri))
    }
}

/// How the application is being started.
#[derive(Clone, Copy, Debug)]
pub struct AppOptions {
    /// Demo and isolated tests must not read or migrate real Spotify grants.
    pub restore_sign_in: bool,
    /// Register the MPRIS media-control service, follow the desktop's light
    /// or dark preference (Linux) and the system's power and session state.
    pub media_controls: bool,
    /// Register the system-tray item (Linux).
    pub tray: bool,
    /// Read and change the real login registration. Tests and demo runs
    /// leave it alone.
    pub autostart: bool,
}

impl Default for AppOptions {
    fn default() -> Self {
        Self {
            restore_sign_in: true,
            media_controls: true,
            tray: true,
            autostart: true,
        }
    }
}

/// Listening time for the current track.
///
/// `listened` stores completed intervals. `playing_since` starts the current
/// interval and is `None` while paused.
struct Listening {
    uri: String,
    listened: std::time::Duration,
    playing_since: Option<Instant>,
    recorded: bool,
    /// What goes in the listening log when this song ends.
    play: Option<crate::stats::Play>,
}

/// Where the play counts of one album or artist stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayCountRead {
    Asked,
    Answered,
    /// The read failed then; it is asked again after `PLAY_COUNT_RETRY`.
    Failed(Instant),
}

/// How long a failed play count read waits before a visit asks again.
const PLAY_COUNT_RETRY: Duration = Duration::from_secs(60);

pub struct App {
    pub playback_owner: PlaybackOwner,
    hybrid: hybrid::HybridPlayback,
    /// The beat BPM and key reading, collected from the own engine's audio
    /// (see `crate::beat_analysis`). Shared with the engine's sink and read
    /// by the player bar.
    pub beats: std::sync::Arc<crate::beat_analysis::Collector>,
    /// The track already considered for the beat reading, so the playing
    /// track is only looked up once, not every frame.
    beat_armed: Option<String>,
    pub soundcloud_account: crate::soundcloud::account::Account,
    pub soundcloud_reconnect: bool,
    pub soundcloud_library: crate::soundcloud::library::Library,
    soundcloud_request: Latest,
    soundcloud_account_request: u64,
    pub dirs: AppDirs,
    pub settings: Settings,
    /// The proxy policy handed to network workers, and the requests applying it.
    proxy: ProxyState,
    settings_dirty: bool,
    last_settings_save: Instant,
    pub backend: Backend,
    media_controls: Option<MediaControls>,
    /// The artwork the media controls were last given, and the URL it came
    /// from. Finding the file touches the disk and the controls are synced
    /// every frame, so the answer is kept until the artwork changes.
    media_art: Option<(String, PathBuf)>,
    /// The artwork's disk cache was emptied: the decoded images go at the
    /// next frame, so every cover is read again.
    forget_images: bool,
    tray: Option<fastframe_tray::Tray>,
    /// A hidden start's deadline for a panel to show the tray item: a start
    /// at login can beat the desktop's tray host, and without one by then
    /// the window opens, since nothing else could bring it back.
    tray_wait: Option<Instant>,
    /// What the system has registered to start Siphon at login, as last
    /// read; `None` until the first answer.
    pub autostart: Option<fastframe_autostart::State>,
    /// The person's latest choice of how to start at login, shown until the
    /// system confirms it.
    pub autostart_wanted: Option<Option<fastframe_autostart::Start>>,
    /// A request to the login registration is on its way; the next waits
    /// for its answer, so two changes never race.
    autostart_busy: bool,
    /// Whether this run may touch the real login registration.
    autostart_live: bool,
    /// The requests a run without a live registration would have sent.
    #[cfg(test)]
    autostart_sent: Vec<crate::backend::AutostartRequest>,
    /// The playlist disk cache reads asked for, by id and generation.
    #[cfg(test)]
    playlist_cache_reads: Vec<(String, u64)>,
    /// Whether the tray menu last offered Pause rather than Play.
    tray_playing: bool,
    /// The system's power and session state.
    power: crate::power::Power,
    /// Whether the system's word on reaching the internet goes to the
    /// backend, which then holds reconnection while there is none. macOS
    /// only: Windows's connectivity hint can say "no internet" on networks
    /// where Spotify still answers (a proxy, a blocked probe), and Linux
    /// reports nothing.
    follows_reachability: bool,
    /// The reachability the backend was last told.
    reachable: bool,
    /// Keeps local playback out of App Nap while it plays (macOS).
    playback_activity: Option<crate::power::Activity>,
    /// Keeps the computer from going to sleep on its own while local
    /// playback plays (#962).
    keep_awake: Option<crate::power::KeepAwake>,
    /// What the app may spend on drawing and polling, from the power state
    /// and the window's; worked out in each logic pass.
    pub budget: crate::power::Budget,
    /// How often the monitor showing the main window refreshes, in hertz,
    /// once it has said; 0 before. Not saved: the window may open on
    /// another screen next time.
    pub screen_hz: u32,
    /// Whether the desktop asks for less motion.
    pub motion: crate::motion::Motion,
    /// macOS: whether the Dock shows Siphon as this window last made it,
    /// or `None` until the window applies it (winit puts an unbundled run
    /// back in the Dock as it launches).
    #[cfg(target_os = "macos")]
    dock_icon_shown: Option<bool>,
    pub window_hidden: bool,
    /// The window should close but the process should stay in the tray.
    pub hide_intent: bool,
    /// The outer loop should recreate the hidden window.
    pub wants_show: bool,
    /// The window should close and reopen at once as the other kind: the
    /// big window or the Winamp mini player.
    pub switch_intent: bool,
    /// Commands from control clients (a second `spotifast <verb>` launch,
    /// a Raycast script, a link the desktop opens). Drained every frame.
    control_commands: Option<std::sync::Arc<std::sync::Mutex<Vec<ControlCommand>>>>,
    /// Now-playing snapshot for the control channel.
    control_now_playing: Option<std::sync::Arc<std::sync::Mutex<String>>>,
    /// The same, for its `devices` verb.
    control_devices: Option<std::sync::Arc<std::sync::Mutex<String>>>,
    /// Whether that device slot still matches [`Self::devices`]. The
    /// now-playing snapshot is rebuilt every frame because its position
    /// moves every frame; a device list changes when Spotify answers, which
    /// is seconds apart, so it is written when it changes instead.
    control_devices_stale: bool,
    /// Sample data is loaded; Spotify requests are disabled.
    pub offline: bool,
    /// OS reports network path is available.
    pub network_reachable: bool,
    pub palette: Palette,
    /// The language the interface is drawn in: [`Settings::language`]
    /// resolved against the operating system's preferred languages.
    pub locale: crate::i18n::Locale,
    /// Whether this window's native backend can keep it above other windows.
    pub window_level_supported: bool,
    /// Whether this window's native backend can leave the mini player out of
    /// the taskbar: Windows and X11.
    pub taskbar_hiding_supported: bool,
    #[cfg(any(test, feature = "demo"))]
    pub demo_windows_controls: bool,
    applied_dark: Option<bool>,
    /// Reveals new colours from the middle of the window outwards.
    theme_transition: fastframe_theme::Transition,
    /// Whether colour changes are revealed. Tests that check which palette
    /// applies, on a context that never draws, turn it off.
    pub(crate) reveal_theme_changes: bool,
    pub custom_themes: theme::Catalog,

    pub auth: AuthStatus,
    pub user: Option<User>,
    pub local_device_id: Option<String>,
    /// Ignore the previous local song until a Connect transfer reports its track.
    local_transfer_sequence: Option<u64>,
    /// Local playback is authorized and the engine is connected.
    pub local_ready: bool,
    pub local_playback: LocalPlayback,
    pub soloist_status: crate::soloist::Status,
    pub soloist_key: String,
    pub soloist_device_id: Option<String>,
    pub soloist_update: Option<String>,
    soloist_select: bool,
    /// Soloist is starting again on a new default audio output.
    pub soloist_changing_output: bool,
    /// Soloist was playing when its output moved, so it plays on once back.
    soloist_resume_play: bool,
    pub local: LocalState,
    pub remote: Option<RemoteSnapshot>,
    remote_polled_at: Instant,
    remote_poll_pending: bool,
    /// When the last playback poll actually went out. `remote_polled_at`
    /// is moved back to bring the next one forward, so it cannot pace.
    remote_poll_sent_at: Option<Instant>,
    /// A push said playback changed elsewhere: the poll it asked for goes
    /// out at this time, or once the poll in flight is back if later.
    remote_push_due: Option<Instant>,
    /// When a poll last went out early for the end of a song on another
    /// device.
    remote_end_polled_at: Option<Instant>,
    /// When another device last accepted a command or a switch from here.
    remote_command_at: Option<Instant>,
    /// Serial of the newest playback poll sent; older answers are stale.
    remote_poll_seq: Latest,
    /// The restorable session (sorts, recents, resume point) changed and
    /// should be written shortly, not only at exit.
    pub session_dirty: bool,
    last_session_save: Instant,
    /// Frames left to re-send the Winamp window's always-on-top level after the
    /// window opens. X11 window managers drop `_NET_WM_STATE_ABOVE` set before
    /// the window is mapped, so the creation-time level does not stick; a level
    /// pushed on the first frames after mapping does.
    winamp_level_reassert: u8,
    pub devices: Vec<Device>,
    /// Receivers seen on the local network. Spotify lists a receiver only
    /// once it has an account, so these are the ones it cannot see yet.
    pub receivers: Vec<crate::zeroconf::Receiver>,
    pub device_history: crate::device_history::DeviceHistory,
    /// The receiver currently being handed the account, by name.
    pub activating_receiver: Option<String>,
    /// Whether music was playing when the receiver was chosen. Activation
    /// can stop playback before the receiver is ready, so the transfer after
    /// it plays if music played then or plays now.
    activating_play: bool,
    pub devices_loading: bool,
    /// This computer's audio outputs, listed when the device picker asks.
    pub output_devices: Loadable<Vec<fastframe_audio::DeviceInfo>>,
    devices_fetched_at: Option<Instant>,
    pub selected_device: Option<String>,
    pub queue: Loadable<Queue>,
    /// The queue's requests and the changes made here a late fetch must not undo.
    queue_sync: QueueSync,
    /// What the window's title bar says, as last set.
    window_title: String,

    youtube: youtube::State,
    pub library: Library,
    liked_songs: crate::liked::LikedSongs,
    liked_recheck_at: Option<Instant>,
    pub home: HomeData,
    /// Home's recommendations and the followed artists' new uploads.
    pub(crate) for_you: ForYouState,
    /// A linked phone's connection.
    pub phone: remote::Remote,
    pub edge: edge::Edge,
    /// Which artist each SoundCloud and YouTube account page leads back to.
    pub artist_links: HashMap<String, (String, String)>,
    artist_links_asked: bool,
    /// Account pages already asked about, this run.
    artist_links_sought: std::collections::HashSet<String>,
    /// Local play history. See [`crate::history`].
    pub plays: crate::history::History,
    /// Writes settings, session and history off the UI thread.
    // Background restores may wait for the same writer off the UI thread.
    // This preserves one queue and the existing suspend/exit flush barrier.
    files: std::sync::Arc<fastframe_file::Writer>,
    pub mixed_playlists: crate::mixed_playlists::Store,
    pub playlist_overlay: crate::playlist_overlay::Store,
    mixed_playlists_writable: bool,
    playlist_overlay_writable: bool,
    pub mixed_filters: HashMap<String, String>,
    pub playlist_sources_revision: u64,
    pending_mixed_imports: HashSet<String>,
    /// Spotify playlists being read whole, to share or to make a party's background.
    pending_group_playlists: HashMap<String, (String, crate::model::GroupPlaylistUse)>,
    discord_last: Option<(Instant, Option<crate::discord::Status>)>,
    discord_paused_at: Option<Instant>,
    pending_soundcloud_adds: HashMap<u64, playlist_sources::PendingSoundCloudAdd>,
    /// Current track timing used to decide when a play counts.
    listening: Option<Listening>,
    pub recents: crate::model::CursorList<crate::api::models::PlayHistory>,
    /// The Recent tab's rows: what was played here and what
    /// Spotify knows of the other devices, as one list. Rebuilt when
    /// either side changes rather than every frame, and shared so that
    /// drawing it never copies the list.
    pub recents_view: std::sync::Arc<[crate::api::models::PlayHistory]>,
    /// The newest read of Recently played; older answers are dropped.
    recents_generation: Latest,
    pub queue_tab: QueueTab,
    pub search: SearchState,
    pub soundcloud_pages: HashMap<String, SoundCloudPage>,
    pub playlist_pages: HashMap<String, PlaylistPage>,
    /// One checkpoint snapshot at a time, including pages evicted while it writes.
    playlist_cache_write_in_flight: bool,
    load_generation: u64,
    pub album_pages: HashMap<String, AlbumPage>,
    pub artist_pages: HashMap<String, ArtistPage>,
    pub show_pages: HashMap<String, ShowPage>,
    /// Radio pages by the seed's URI.
    pub radio_pages: HashMap<String, RadioPage>,
    /// Songs the account hid in Spotify's playlists, by playlist URI, as
    /// Spotify's apps hide them with "Hide in this playlist" (#779).
    pub hidden_songs: HashMap<String, HashSet<String>>,
    /// Changes whenever `hidden_songs` does, so playlist tables mark their
    /// rows again.
    pub hidden_songs_revision: u64,
    hidden_songs_generation: Latest,
    hidden_songs_requested: bool,
    pub track_cache: HashMap<String, Track>,
    track_requests: HashSet<String>,
    /// Album URIs already resolved or attempted through librespot this session.
    album_types_requested: HashSet<String>,
    /// Saved shows Spotify marks as audiobooks, which librespot cannot play;
    /// the Podcasts shelf leaves them out.
    pub audiobook_shows: HashSet<String>,
    /// Saved shows already asked about.
    audiobooks_requested: HashSet<String>,
    /// Headers the streaming session read for library playlists the Web API
    /// listed blank, by playlist id, so a reloaded list fills at once.
    playlist_headers: HashMap<String, Playlist>,
    /// Blank library playlists already asked about.
    playlist_headers_requested: HashSet<String>,
    /// Album URIs positively identified as EPs by librespot.
    confirmed_ep_albums: HashSet<String>,
    /// Built table rows, keyed by page. Capped; dropped on reset and eviction.
    pub table_rows: HashMap<Page, TableRowsCache>,
    page_used: HashMap<Page, Instant>,
    track_used: HashMap<String, Instant>,

    pub history: Vec<Page>,
    pub history_index: usize,

    pub saved: HashMap<String, bool>,
    saved_pending: HashSet<String>,
    /// Spotify may expose one recording under several market-specific track
    /// URIs. Map those URIs to the recording identity returned by the API.
    track_recordings: HashMap<String, String>,
    /// `track_recordings` the other way round: each recording's URIs, so
    /// whether a recording is saved is answered from its own few URIs
    /// rather than by scanning every saved URI, once per track of a page.
    recording_uris: HashMap<String, HashSet<String>>,
    /// Known playlist-track availability for this account. Keep positive
    /// answers too, so an older disk cache cannot make a song unavailable
    /// again after the Web API has confirmed it can play.
    playlist_availability: HashMap<String, bool>,
    /// Recording identities for which at least one known URI is saved.
    saved_recordings: HashSet<String>,
    /// Optimistic library writes that a stale contains response must not undo.
    saved_writes: HashMap<String, bool>,
    pub accents: HashMap<String, Color32>,
    /// Each cover's colours, as read from the art, by the same URL.
    art_palettes: HashMap<String, Vec<[u8; 3]>>,
    /// When each cover's colours were last read or used, by the count of
    /// `art_palette_clock`, so the longest unused go first.
    art_palette_seen: HashMap<String, u64>,
    art_palette_clock: u64,
    accent_pending: HashSet<String>,

    pub dialog: Option<Dialog>,
    /// Duplicate questions that arrived while another dialog was open, in
    /// order. Each one shows when the dialog before it closes.
    duplicate_prompts: VecDeque<Dialog>,
    /// The Group page opens on the Shared files tab next time it draws.
    pub open_shared_files: bool,
    cover_request: u64,
    cover_uploads: HashMap<String, u64>,
    /// Successful uploads stay visible while Spotify propagates the new image.
    uploaded_covers: std::collections::HashMap<String, crate::playlist_cover::PendingCover>,
    pub show_queue_panel: bool,
    pub show_lyrics_panel: bool,
    /// Friend activity takes the right panel's place, so at most one of the
    /// Queue, Lyrics and Friend activity is open.
    pub show_friends_panel: bool,
    /// What friends last played. A refresh keeps the last answer on screen.
    pub friends: Loadable<Vec<crate::session_reads::FriendActivity>>,
    pub friends_feed: crate::friends::Model,
    /// Who is playing what in the group, and who this listener is with.
    pub live: crate::friends::live::Model,
    live_driver: live::Driver,
    /// The Group page's statistics.
    pub stats: stats::View,
    /// Downloads in flight that stand for one song, by download id: the
    /// song's link or URI.
    pub(crate) download_keys: HashMap<u64, String>,
    /// Whether the group's saved identity was asked for since start.
    group_opened: bool,
    /// Files downloaded this session, by the song's link or URI, so the
    /// song can offer its file to drag into a DAW.
    pub downloaded_files: HashMap<String, std::path::PathBuf>,
    friends_in_flight: bool,
    friends_fetched_at: Option<Instant>,
    /// Bumped when the account changes, so an answer for the last one is
    /// dropped.
    friends_generation: Latest,
    /// The lyrics shown, their request, and the panel and fullscreen state.
    pub(crate) lyrics: LyricsState,
    pub softened_covers: crate::images::SoftenedCovers,
    pub credits: crate::credits::State,
    /// BPM and key readings worked out on demand, by song. See
    /// [`crate::bpm_key`].
    pub bpm_key: crate::bpm_key::State,
    /// The readings remembered across launches.
    bpm_key_cache: crate::bpm_key::Cache,
    pub show_devices: bool,
    pub toasts: Vec<Toast>,
    pub downloads: crate::downloads::State,
    pub actions: Vec<Action>,
    volume_before_mute: Option<u8>,
    /// Context and track URIs whose pending play buttons show a spinner.
    pending_play_keys: Vec<String>,
    pending_play_at: Option<Instant>,
    /// A play request made while the local engine was still connecting; it
    /// starts the moment the engine reports ready.
    queued_play: Option<PlayRequest>,
    /// Last list sent to local playback. Used for autoplay because librespot
    /// cannot continue a list without a context URI.
    local_list: Option<Vec<String>>,
    /// The friend's share Jev picked to follow the list ending on the first
    /// URI; None while the group is still being asked.
    group_pick: Option<(String, Option<String>)>,
    /// Artwork to fetch ahead for that share, on the next frame.
    group_pick_art: Option<String>,
    /// Activated receiver waiting to appear in Spotify's device list.
    pending_transfer_to: Held<String>,
    /// When to take a confirming look at remote playback after a command.
    remote_recheck_at: Option<Instant>,
    pub seek_preview: Option<f32>,
    pub volume_preview: Option<f32>,
    /// The main window's size, position and maximized state: from the
    /// session file, followed in each logic pass while that window is open,
    /// and given to the next one before it is made.
    pub window_geometry: fastframe_shell::window::Geometry,
    /// Where the open dialog drew itself, so its own layout can be held
    /// to the window it has to fit inside.
    pub dialog_rect: Option<egui::Rect>,
    last_eviction: Instant,
    /// Playback snapshot for the current frame, built once per redraw.
    frame_now: Option<NowPlaying>,
    pub sign_in_url: Option<String>,
    /// The verified personal Web API application, when acceleration is ready.
    pub web_app: Option<String>,
    /// Playback state shown before the engine or Spotify reports it.
    holds: PlaybackHolds,
    /// The row the current song was started from, while it still plays.
    played_row: Option<PlayedRow>,
    /// The songs found in the local files folder, as the `spotify:local:`
    /// URIs a playlist lists them by; `None` until the folder is read.
    pub local_files: Option<(
        std::path::PathBuf,
        std::sync::Arc<HashMap<String, std::path::PathBuf>>,
    )>,
    /// Requested shuffle mode, applied to every context until changed.
    shuffle_wanted: bool,
    /// The repeat mode saved by the last run, which the first local load
    /// starts with: the engine starts at off.
    repeat_wanted: RepeatMode,
    /// When tracks recently came up unavailable, to spot a key-service
    /// cascade and reconnect once instead of skipping through an album.
    unavailable_at: Vec<Instant>,
    last_unavailable_reconnect: Option<Instant>,
    /// The Premium notice has been shown for this sign-in.
    premium_notice_shown: bool,
    /// The banner saying Spotify refused this computer a song's audio key
    /// is up at the top of the page.
    pub audio_key_banner: bool,
    /// The listener closed the audio-key banner, and no song has played
    /// here since: further refusals only toast.
    audio_key_banner_closed: bool,
    last_now_playing_uri: Option<String>,
    last_now_playing_sequence: u64,
    /// A requested start whose effect on the manual queue is already applied.
    /// Context loads keep it; explicit skips consume their rows immediately.
    queue_start_pending: Option<Target>,
    pub playlist_busy: bool,
    pub quit_requested: bool,
    /// Wheel step, Linux touchpad scale and glide, and the axis a gesture
    /// holds, for the window on screen.
    scrolling: fastframe_scroll::Scrolling,
    autoscroll: crate::autoscroll::Autoscroll,
    /// How each table is sorted, per page, for as long as the app runs.
    /// The rows picked out in a track table, and the page they belong to.
    /// One table at a time: picking rows on another page replaces it.
    /// The page it belongs to, what that page's list looked like when the
    /// rows were picked, and the rows.
    pub selection: Option<(Page, String, RowSelection)>,
    pub table_sorts: HashMap<Page, TableSort>,
    /// User ids resolved to display names; `None` while unknown, so an id
    /// is asked about only once per run.
    pub user_names: HashMap<String, Option<String>>,
    pub user_names_revision: u64,
    /// How often Spotify says each song was played, by track URI, for the
    /// albums and artists in `play_count_reads`.
    pub play_counts: HashMap<String, u64>,
    /// Albums and artists whose play counts were asked for, by URI.
    pub play_count_reads: HashMap<String, PlayCountRead>,
    /// User ids resolved to avatar picture urls, asked for alongside the
    /// names; `None` while unknown or when Spotify gives no picture.
    pub user_images: HashMap<String, Option<String>>,
    /// Context URIs most recently played, newest first: the sidebar's
    /// order. Kept with the session, so it survives a restart.
    pub recent_contexts: Vec<String>,
    /// What was playing when the app last closed, to resume from cold.
    pub resume_context: Option<String>,
    pub resume_track: Option<String>,
    pub resume_position_ms: u32,
    /// Manually queued songs restored with the remembered track.
    pub resume_queue: Vec<String>,
    /// Manually queued songs from this session, oldest first.
    pub manual_queue: Vec<String>,
    /// Queue additions shown before Spotify confirms them, with request time.
    pending_queue_adds: Vec<PendingQueueAdd>,
    pending_album_queues: HashMap<u64, PendingAlbumQueue>,
    pending_queue_batches: HashMap<u64, Target>,
    album_queue_serial: u64,
    /// The latest `play-search` command. Its answer plays only while this
    /// still names it: a newer search or anything the user started since
    /// takes precedence over a search that finishes late.
    play_search_serial: Latest,
    /// The album last queued, so a second click soon after counts as one.
    last_album_queue: Held<String>,
    /// The account's playlist tree from Spotify, folders and all; empty
    /// until the session answers.
    pub rootlist: Vec<crate::player::RootlistEntry>,
    /// Last good tree and the account it belongs to, kept across restarts.
    rootlist_cache: Option<CachedRootlist>,
    /// The read of the verified account's cached library on its way.
    account_caches_generation: u64,
    /// A session connected and its account's cache is still to be read,
    /// once `Me` says which account it is.
    account_caches_due: bool,
    /// When the tree was last asked for.
    rootlist_read_at: Option<Instant>,
    /// Whether the window had focus last frame.
    window_focused: bool,
    /// Coming back to the window asked for the tree, and it has not been
    /// read since.
    rootlist_wanted: bool,
    /// Playlists the account may add songs to by Spotify's own word, by
    /// URI: the ones shared with it by invitation, which the Web API's
    /// collaborative flag does not show. Empty until the session answers.
    pub editable_by_grant: std::collections::BTreeSet<String>,
    /// A Spotify link handed over from outside, waiting for the account
    /// to be signed in and, for a song, for its album to be known.
    pending_link: Option<String>,
    pending_playlist_link: Option<extension_bridge::PendingPlaylistLink>,
    /// The pre-release read on its way, if one still is.
    prerelease: Latest,
    /// The songs behind the links last copied from a track table, so a
    /// paste of those links adds rows with their names straight away.
    copied_songs: Vec<PlayableItem>,
    /// Pasted song links waiting for Spotify to describe the songs this
    /// app has not seen, before they are added to their playlist.
    pending_pastes: Vec<PendingPaste>,
    /// Sidebar folders rolled up, by their rootlist ids.
    pub collapsed_folders: Vec<String>,
    /// This app's own updates: the newer release, its check and download.
    pub updates: UpdateState,
    /// When upload titles were last sent to be read.
    last_retitle: Option<Instant>,
    /// Winamp window state and active skin.
    pub winamp: crate::winamp::WinampState,
    /// The spectrum behind the player bar, when that is chosen.
    pub player_bar_analyser: crate::vis::WideAnalyser,
    /// The window's pixels per point when it last drew, so artwork chosen
    /// away from the drawing code fits the display it lands on.
    pub pixels_per_point: f32,
}

/// How many plays the Home shelf asks for: it shows sixteen cards.
const HOME_RECENTS: u32 = 50;
/// How many saved podcasts Home reads new episodes from, most recently
/// saved first. Each costs one request per Home refresh.
const HOME_PODCAST_SHOWS: usize = 8;
/// How many plays the Recents tab asks for at a time. Spotify's own
/// endpoint limit is fifty. A shorter page marks the end.
const RECENTS_PAGE: u32 = 50;

/// Who the desktop's media controls belong to. Links to Spotify, as
/// `spotify:` URIs or web addresses, are what they may ask Siphon to open.
fn media_app() -> fastframe_now_playing::App {
    let mut app = fastframe_now_playing::App::new(crate::brand::SLUG, crate::brand::NAME);
    app.uri_schemes = vec!["spotify".into(), "https".into(), "http".into()];
    app
}

const TRAY_SHOW: &str = "show";
const TRAY_PLAY_PAUSE: &str = "play-pause";
const TRAY_NEXT: &str = "next";
const TRAY_PREVIOUS: &str = "previous";
const TRAY_QUIT: &str = "quit";

/// What the shell around `eframe::run_native` does with the app between
/// windows.
impl fastframe_shell::Resident for App {
    /// Quit wins; switching between the main window and the mini player
    /// opens the other at once; closing to the tray runs without a window.
    fn closed(&self) -> fastframe_shell::Closed {
        use fastframe_shell::Closed;
        if self.quit_requested {
            Closed::Quit
        } else if self.switch_intent {
            Closed::Reopen
        } else if self.hide_intent {
            Closed::Hide
        } else {
            Closed::Quit
        }
    }

    fn window_gone(&mut self) {
        App::window_gone(self);
    }

    /// Audio, MPRIS, the tray and polling keep running until Show or Quit.
    fn headless_frame(&mut self, ctx: &egui::Context) -> fastframe_shell::Headless {
        use fastframe_shell::Headless;
        self.background_frame(ctx);
        let tray_shown = self
            .tray
            .as_ref()
            .is_some_and(fastframe_tray::Tray::is_shown);
        self.check_tray_wait(Instant::now(), tray_shown);
        if self.quit_requested {
            Headless::Quit
        } else if self.wants_show {
            Headless::Show
        } else if self.tray_wait.is_some() {
            // Look for the panel each tick until it shows the item or the
            // wait ends.
            Headless::Wait
        } else {
            self.headless_wait()
        }
    }

    /// A start at login in the tray (`--start-hidden`). Without a tray, or
    /// with "Keep music playing when the window closes" off, closing the
    /// window would quit, so there is no way back to a hidden one: the
    /// window opens instead.
    fn start_hidden(&mut self) -> bool {
        if self.tray.is_none() || !self.settings.keep_playing_in_background {
            log::info!("starting with the window: nothing would keep Siphon in the tray");
            return false;
        }
        self.begin_hidden_start(Instant::now());
        true
    }

    fn shutdown(&mut self) {
        App::shutdown(self);
    }
}

/// How long a hidden start waits for a panel to show the tray item before it
/// opens the window. GNOME's AppIndicator extension, for one, loads after
/// the session's autostart apps.
const TRAY_WAIT: Duration = Duration::from_secs(30);

/// The tray menu's Play or Pause entry, for what is playing.
fn play_pause_label(playing: bool) -> &'static str {
    if playing { "Pause" } else { "Play" }
}

/// macOS: whether the Dock shows Siphon. Settings can take it out, but
/// only while the menu-bar item exists, which is then the way back to a
/// closed window (#837). There is no setting to hide that item, so in
/// practice only a capture run, which has no item, keeps the icon anyway.
pub fn shows_in_dock(setting: bool, menu_bar_item: bool) -> bool {
    setting || !menu_bar_item
}

/// The tray icon's rendition for the Tray icon setting (#128). The macOS
/// menu bar keeps the template image, which it already draws black or white
/// to match itself, so the setting is not offered there.
fn tray_icon_colour(choice: crate::settings::TrayIcon) -> fastframe_tray::IconColour {
    use crate::settings::TrayIcon;
    use fastframe_tray::IconColour;
    if cfg!(target_os = "macos") {
        return IconColour::Original;
    }
    match choice {
        TrayIcon::Colour => IconColour::Original,
        TrayIcon::White => IconColour::White,
        TrayIcon::Black => IconColour::Black,
    }
}

/// The tray item: Siphon's icon, and a menu that shows or hides the
/// window, controls playback and quits.
fn tray_config() -> fastframe_tray::Config {
    use fastframe_tray::MenuItem;
    fastframe_tray::Config {
        id: crate::brand::SLUG,
        title: crate::brand::NAME.into(),
        icon: util::app_icon_rgba,
        template_icon: Some(util::tray_template_rgba),
        themed_icon: true,
        menu: vec![
            MenuItem::action(TRAY_SHOW, "Show or hide Encore"),
            MenuItem::Separator,
            MenuItem::action(TRAY_PLAY_PAUSE, play_pause_label(false)),
            MenuItem::action(TRAY_NEXT, "Next"),
            MenuItem::action(TRAY_PREVIOUS, "Previous"),
            MenuItem::Separator,
            MenuItem::action(TRAY_QUIT, "Quit"),
        ],
    }
}

/// Files `uri` under the recording `key` in `track_recordings` and in its
/// reverse index, `recording_uris`, so the two always agree.
fn link_recording(
    track_recordings: &mut HashMap<String, String>,
    recording_uris: &mut HashMap<String, HashSet<String>>,
    uri: String,
    key: String,
) {
    if let Some(previous) = track_recordings.insert(uri.clone(), key.clone())
        && previous != key
        && let Some(uris) = recording_uris.get_mut(&previous)
    {
        uris.remove(&uri);
        if uris.is_empty() {
            recording_uris.remove(&previous);
        }
    }
    recording_uris.entry(key).or_default().insert(uri);
}

impl App {
    pub fn new(waker: &Waker, dirs: AppDirs, mut settings: Settings, options: AppOptions) -> Self {
        // The legacy password file has no endpoint of its own. Keep the old
        // settings beside it until migration binds that password in the store.
        settings.proxy_password_legacy |= dirs.proxy_secret_file().try_exists().unwrap_or(true);
        let plays = crate::history::History::load(&dirs.history_file());
        if let Ok(bytes) = std::fs::read(dirs.retitles_file()) {
            crate::retitle::load(&bytes);
        }
        let tap = crate::vis::AudioTap::new();
        let beats = crate::beat_analysis::Collector::new();
        beats.set_threshold(settings.beat_key_after_secs.map(u32::from));
        let eq = crate::eq::shared();
        if let Ok(mut shared) = eq.lock() {
            *shared = eq_settings(&settings);
        }
        let applied_proxy_preferences = settings.proxy_preferences();
        let applied_proxy = match settings.proxy_config() {
            Ok(proxy) => proxy,
            Err(error) => crate::settings::ProxyConfig::Invalid(error),
        };
        let engine_config = engine_config(
            &dirs,
            &settings,
            applied_proxy.clone(),
            std::sync::Arc::clone(&tap),
            std::sync::Arc::clone(&beats),
            std::sync::Arc::clone(&eq),
        );
        let backend = Backend::spawn(
            dirs.clone(),
            engine_config,
            settings.web_client_id.clone(),
            waker.clone(),
            options.restore_sign_in,
        );
        let locale = settings.language.resolve();
        let applied_proxy = if options.restore_sign_in {
            crate::settings::ProxyConfig::Invalid(
                gettext(locale, "Restoring proxy settings").into_owned(),
            )
        } else {
            applied_proxy
        };
        let session = SessionState::load(&dirs.session_file());
        let wake = waker.clone();
        let media_controls = options
            .media_controls
            .then(|| MediaControls::start(media_app(), move || wake.wake()));
        #[cfg(target_os = "macos")]
        let media_controls = {
            let mut media_controls = media_controls;
            if let (Some(controls), Some(track)) =
                (&mut media_controls, session.last_track.as_deref())
            {
                controls.claim(
                    track,
                    Duration::from_millis(u64::from(session.last_position_ms)),
                );
            }
            media_controls
        };
        let wake = waker.clone();
        let mut tray = options
            .tray
            .then(|| fastframe_tray::Tray::spawn(tray_config(), move || wake.wake()))
            .flatten();
        if let Some(tray) = &mut tray {
            tray.set_icon_colour(tray_icon_colour(settings.tray_icon));
        }
        let power = if options.media_controls {
            let wake = waker.clone();
            crate::power::Power::spawn(move || wake.wake())
        } else {
            crate::power::Power::fixed(crate::power::Conditions::default())
        };

        let first_page = session
            .last_page
            .as_deref()
            .and_then(Page::decode)
            .filter(|page| !matches!(page, Page::Settings | Page::Queue))
            .unwrap_or(Page::Home);

        let mixed = crate::mixed_playlists::Store::load(&dirs.mixed_playlists_file());
        let overlay = crate::playlist_overlay::Store::load(&dirs.playlist_overlay_file());
        if let Err(error) = &mixed {
            log::error!("Could not load mixed playlists: {error}");
        }
        if let Err(error) = &overlay {
            log::error!("Could not load playlist overlays: {error}");
        }
        let mixed_playlists_writable = mixed.is_ok();
        let playlist_overlay_writable = overlay.is_ok();
        let palette = settings.fixed_palette().unwrap_or_else(Palette::dark);
        let bpm_key_cache = crate::bpm_key::Cache::load(dirs.bpm_key_cache_file());
        let remembered_bpm_key: Vec<(String, crate::bpm_key::Reading)> = bpm_key_cache
            .readings()
            .map(|(uri, reading)| (uri.clone(), *reading))
            .collect();
        let mut app = Self {
            youtube: Default::default(),
            playback_owner: PlaybackOwner::SpotifyConnect,
            hybrid: hybrid::HybridPlayback::default(),
            beats,
            beat_armed: None,
            soundcloud_account: crate::soundcloud::account::Account::Disconnected,
            soundcloud_reconnect: false,
            soundcloud_library: Default::default(),
            soundcloud_request: Latest::new(),
            soundcloud_account_request: 0,
            custom_themes: theme::Catalog::default(),
            dirs,
            settings,
            proxy: ProxyState::new(applied_proxy, applied_proxy_preferences),
            settings_dirty: false,
            last_settings_save: Instant::now(),
            backend,
            media_controls,
            media_art: None,
            forget_images: false,
            tray,
            tray_wait: None,
            autostart: None,
            autostart_wanted: None,
            autostart_busy: false,
            autostart_live: options.autostart,
            #[cfg(test)]
            autostart_sent: Vec::new(),
            #[cfg(test)]
            playlist_cache_reads: Vec::new(),
            tray_playing: false,
            power,
            follows_reachability: cfg!(target_os = "macos"),
            reachable: true,
            playback_activity: None,
            keep_awake: None,
            budget: crate::power::Budget::default(),
            screen_hz: 0,
            motion: crate::motion::Motion::default(),
            #[cfg(target_os = "macos")]
            dock_icon_shown: None,
            window_hidden: false,
            hide_intent: false,
            wants_show: false,
            switch_intent: false,
            control_commands: None,
            control_now_playing: None,
            control_devices: None,
            control_devices_stale: true,
            offline: false,
            network_reachable: true,
            palette,
            locale,
            window_level_supported: true,
            taskbar_hiding_supported: cfg!(windows),
            #[cfg(any(test, feature = "demo"))]
            demo_windows_controls: false,
            applied_dark: None,
            theme_transition: fastframe_theme::Transition::default(),
            reveal_theme_changes: true,
            auth: AuthStatus::Starting,
            user: None,
            local_device_id: None,
            local_transfer_sequence: None,
            local_ready: false,
            local_playback: LocalPlayback::Unavailable,
            soloist_status: crate::soloist::Status::Off,
            soloist_key: String::new(),
            soloist_device_id: None,
            soloist_update: None,
            soloist_select: false,
            soloist_changing_output: false,
            soloist_resume_play: false,
            local: LocalState::default(),
            remote: None,
            remote_polled_at: Instant::now() - REMOTE_POLL_UNSEEN,
            remote_poll_pending: false,
            remote_poll_sent_at: None,
            remote_push_due: None,
            remote_end_polled_at: None,
            remote_command_at: None,
            remote_poll_seq: Latest::new(),
            session_dirty: false,
            last_session_save: Instant::now(),
            winamp_level_reassert: 0,
            devices: Vec::new(),
            receivers: Vec::new(),
            device_history: session.device_history.clone(),
            activating_receiver: None,
            activating_play: false,
            devices_loading: false,
            output_devices: Loadable::NotLoaded,
            devices_fetched_at: None,
            selected_device: None,
            queue: if session.last_track.is_some() && !session.last_queue_rows.is_empty() {
                // The queue as it was at close, shown until something
                // plays; then the live queue takes over.
                Loadable::Loaded(Queue {
                    currently_playing: None,
                    queue: session.last_queue_rows.clone(),
                })
            } else {
                Loadable::NotLoaded
            },
            queue_sync: QueueSync::new(),
            window_title: String::new(),
            library: Library::default(),
            liked_songs: crate::liked::LikedSongs::default(),
            liked_recheck_at: None,
            home: HomeData::default(),
            for_you: ForYouState::new(),
            phone: remote::Remote::default(),
            edge: edge::Edge::default(),
            artist_links: HashMap::new(),
            artist_links_asked: false,
            artist_links_sought: Default::default(),
            plays,
            files: std::sync::Arc::new(fastframe_file::Writer::new()),
            mixed_playlists: mixed.unwrap_or_default(),
            playlist_overlay: overlay.unwrap_or_default(),
            mixed_playlists_writable,
            playlist_overlay_writable,
            mixed_filters: HashMap::new(),
            playlist_sources_revision: 0,
            pending_mixed_imports: HashSet::new(),
            pending_group_playlists: HashMap::new(),
            discord_last: None,
            discord_paused_at: None,
            pending_soundcloud_adds: HashMap::new(),
            listening: None,
            recents: crate::model::CursorList::default(),
            recents_view: std::sync::Arc::from([]),
            recents_generation: Latest::new(),
            queue_tab: session
                .queue_tab
                .as_deref()
                .and_then(QueueTab::decode)
                .unwrap_or_default(),
            search: SearchState::default(),
            soundcloud_pages: HashMap::new(),
            playlist_pages: HashMap::new(),
            playlist_cache_write_in_flight: false,
            load_generation: 0,
            album_pages: HashMap::new(),
            artist_pages: HashMap::new(),
            show_pages: HashMap::new(),
            radio_pages: HashMap::new(),
            hidden_songs: HashMap::new(),
            hidden_songs_revision: 0,
            hidden_songs_generation: Latest::new(),
            hidden_songs_requested: false,
            track_cache: HashMap::new(),
            track_requests: HashSet::new(),
            album_types_requested: HashSet::new(),
            audiobook_shows: HashSet::new(),
            audiobooks_requested: HashSet::new(),
            playlist_headers: HashMap::new(),
            playlist_headers_requested: HashSet::new(),
            confirmed_ep_albums: HashSet::new(),
            table_rows: HashMap::new(),
            page_used: HashMap::new(),
            track_used: HashMap::new(),
            history: vec![first_page],
            history_index: 0,
            saved: HashMap::new(),
            saved_pending: HashSet::new(),
            track_recordings: HashMap::new(),
            recording_uris: HashMap::new(),
            playlist_availability: HashMap::new(),
            saved_recordings: HashSet::new(),
            saved_writes: HashMap::new(),
            accents: HashMap::new(),
            art_palettes: HashMap::new(),
            art_palette_seen: HashMap::new(),
            art_palette_clock: 0,
            accent_pending: HashSet::new(),
            dialog: None,
            duplicate_prompts: VecDeque::new(),
            open_shared_files: false,
            cover_request: 0,
            cover_uploads: HashMap::new(),
            uploaded_covers: Default::default(),
            show_queue_panel: session.queue_open.unwrap_or(false),
            show_lyrics_panel: false,
            show_friends_panel: false,
            friends: Loadable::NotLoaded,
            friends_feed: crate::friends::Model::default(),
            live: crate::friends::live::Model::default(),
            live_driver: live::Driver::default(),
            stats: stats::View::default(),
            download_keys: HashMap::new(),
            group_opened: false,
            downloaded_files: HashMap::new(),
            friends_in_flight: false,
            friends_fetched_at: None,
            friends_generation: Latest::new(),
            lyrics: LyricsState::new(session.lyrics_fullscreen_from),
            softened_covers: Default::default(),
            credits: Default::default(),
            bpm_key: Default::default(),
            bpm_key_cache,
            show_devices: false,
            toasts: Vec::new(),
            downloads: crate::downloads::State::default(),
            actions: Vec::new(),
            volume_before_mute: None,
            pending_play_keys: Vec::new(),
            pending_play_at: None,
            queued_play: None,
            local_list: None,
            group_pick: None,
            group_pick_art: None,
            pending_transfer_to: Held::new(TRANSFER_WAIT),
            remote_recheck_at: None,
            seek_preview: None,
            volume_preview: None,
            window_geometry: fastframe_shell::window::Geometry {
                size: crate::window::usable_size(session.window_size),
                position: session.window_pos,
                maximized: session.window_maximized,
            },
            dialog_rect: None,
            last_eviction: Instant::now(),
            frame_now: None,
            sign_in_url: None,
            web_app: None,
            holds: PlaybackHolds::new(),
            played_row: None,
            local_files: None,
            shuffle_wanted: session.shuffle_on,
            repeat_wanted: RepeatMode::from_api(&session.repeat),
            unavailable_at: Vec::new(),
            last_unavailable_reconnect: None,
            premium_notice_shown: false,
            audio_key_banner: false,
            audio_key_banner_closed: false,
            last_now_playing_uri: None,
            last_now_playing_sequence: 0,
            queue_start_pending: None,
            playlist_busy: false,
            quit_requested: false,
            scrolling: fastframe_scroll::Scrolling::default(),
            autoscroll: crate::autoscroll::Autoscroll::default(),
            selection: None,
            table_sorts: session
                .sorts
                .iter()
                .filter_map(|(page, sort)| Some((Page::decode(page)?, *sort)))
                .collect(),
            user_names: HashMap::new(),
            play_counts: HashMap::new(),
            play_count_reads: HashMap::new(),
            user_names_revision: 0,
            user_images: HashMap::new(),
            recent_contexts: session.recent_contexts.clone(),
            resume_context: session.last_context.clone(),
            resume_track: session.last_track.clone(),
            resume_position_ms: session.last_position_ms,
            resume_queue: session.last_added_queue.clone(),
            manual_queue: Vec::new(),
            pending_queue_adds: Vec::new(),
            pending_album_queues: HashMap::new(),
            pending_queue_batches: HashMap::new(),
            album_queue_serial: 0,
            play_search_serial: Latest::new(),
            last_album_queue: Held::new(QUEUE_ADD_DEBOUNCE),
            rootlist: Vec::new(),
            rootlist_cache: session.rootlist.clone(),
            account_caches_generation: 0,
            account_caches_due: false,
            rootlist_read_at: None,
            window_focused: true,
            rootlist_wanted: false,
            editable_by_grant: std::collections::BTreeSet::new(),
            pending_link: None,
            pending_playlist_link: None,
            prerelease: Latest::new(),
            copied_songs: Vec::new(),
            pending_pastes: Vec::new(),
            collapsed_folders: session.collapsed_folders.clone(),
            updates: UpdateState::new(),
            last_retitle: None,
            winamp: crate::winamp::WinampState::new(session.winamp_pos, tap, eq),
            player_bar_analyser: crate::vis::WideAnalyser::default(),
            pixels_per_point: 1.0,
        };
        app.bpm_key.load(remembered_bpm_key);
        app.local.volume = app.settings.volume;
        app.restore_hybrid(session.hybrid.clone());
        app.restore_hybrid_start(session.hybrid_start.clone());
        if let Some(folder) = app.settings.local_files_folder() {
            // The saved index is right before the window draws, and the walk
            // behind it only probes files that changed.
            app.local_files = crate::local_files::Cache::load(&app.dirs.local_files_cache_file())
                .filter(|cache| cache.folder.as_deref() == Some(folder.as_path()))
                .map(|cache| (folder.clone(), std::sync::Arc::new(cache.uris())));
            app.backend.send(Command::ScanLocalFiles(folder));
        }
        // What was played here is on disk and needs nothing from the
        // network, so the tab has rows before Spotify has answered.
        app.rebuild_recents();
        // Whether Siphon starts at login, for its Settings row; the
        // answer comes from the backend's thread.
        if app.autostart_live {
            app.send_autostart(crate::backend::AutostartRequest::Read);
        }
        app
    }

    /// Watches the queue control clients fill and keeps the snapshots they
    /// read -- now playing, and the device list -- fresh.
    pub fn set_remote_control(&mut self, guard: &crate::single_instance::Guard) {
        self.control_commands = Some(guard.commands());
        self.control_now_playing = Some(guard.now_playing_slot());
        self.control_devices = Some(guard.devices_slot());
    }

    /// Per-window setup: fonts, icons, loaders, theme. Called every time a
    /// window is (re)created around this long-lived application state.
    pub fn attach(&mut self, ctx: &egui::Context) {
        theme::install(ctx);
        ctx.add_bytes_loader(std::sync::Arc::new(self.backend.art().clone()));
        ctx.add_image_loader(std::sync::Arc::new(self.backend.art().scaler()));
        // The covers the last window's egui held are gone with it.
        self.backend.art().forget_textures();
        ctx.set_theme(self.theme_preference());
        self.applied_dark = None;
        self.winamp.forget_textures();
        self.window_hidden = false;
        self.hide_intent = false;
        self.wants_show = false;
        self.switch_intent = false;
        // A window is here, so a hidden start's wait for a panel is over.
        self.tray_wait = None;
        self.winamp_level_reassert = 0;
        // A new window starts titled "Siphon"; name the playing song
        // again rather than trust what the replaced window was told.
        self.window_title.clear();
        // An unbundled run is put back in the Dock as AppKit finishes
        // launching, after main hid it; the window's first pass hides it
        // again.
        #[cfg(target_os = "macos")]
        {
            self.dock_icon_shown = None;
        }
        if let Some(tray) = &mut self.tray {
            tray.attach();
        }
        // eframe restores the full screen fullscreen lyrics left behind when
        // the app closed in them, without the lyrics. The mode they came
        // from is known, or on Windows, where only fullscreen lyrics make
        // the frameless main window full screen and nothing else could
        // leave it, it was an ordinary window.
        let lyrics_left = self.lyrics.session_fullscreen_from.take();
        if self.settings.winamp_window {
            // The mini player sizes itself; the big window's geometry
            // waits here for its return. eframe may have restored the big
            // window's fullscreen/maximized state before creating this one.
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            // Re-assert the on-top level over the
            // first frames, once the window is mapped, because the level set
            // at creation does not stick on X11.
            if self.settings.winamp_on_top && self.window_level_supported {
                self.winamp_level_reassert = 3;
            }
            return;
        }
        let restored_full_screen = ctx.input(|input| input.viewport().fullscreen.unwrap_or(false));
        let lyrics_left = lyrics_left.or_else(|| {
            (cfg!(windows) && restored_full_screen).then(crate::settings::WindowMode::default)
        });
        if let Some(mode) = lyrics_left
            && restored_full_screen
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(mode.fullscreen));
            if mode.maximized {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            }
        }
    }

    /// The window is gone but the process stays: audio, the tray, and the
    /// media controls keep running until Show or Quit.
    pub fn window_gone(&mut self) {
        self.winamp.forget_textures();
        self.window_hidden = true;
        self.hide_intent = false;
        self.wants_show = false;
        // Showing it again is coming back to it.
        self.window_focused = false;
    }

    /// Whether closing the window keeps the app in the tray rather than
    /// quitting.
    pub fn hides_to_tray(&self) -> bool {
        self.tray
            .as_ref()
            .is_some_and(fastframe_tray::Tray::is_shown)
            && self.settings.keep_playing_in_background
    }

    /// Runs without a window from the start. The macOS menu-bar item is
    /// otherwise made when a window attaches the tray, so it is made now;
    /// a tray no panel shows yet gets [`TRAY_WAIT`] to appear.
    fn begin_hidden_start(&mut self, now: Instant) {
        self.window_hidden = true;
        if let Some(tray) = &mut self.tray {
            tray.create_item();
            if !tray.is_shown() {
                self.tray_wait = Some(now + TRAY_WAIT);
            }
        }
    }

    /// Ends a hidden start's wait for a panel: a panel showing the tray
    /// item keeps the window hidden, and none by the deadline shows it.
    fn check_tray_wait(&mut self, now: Instant, tray_shown: bool) {
        let Some(deadline) = self.tray_wait else {
            return;
        };
        if tray_shown {
            self.tray_wait = None;
        } else if now >= deadline {
            log::info!("no panel showed the tray item; showing the window");
            self.tray_wait = None;
            self.wants_show = true;
        }
    }

    /// How the Settings row shows the login registration: the person's
    /// pick while the system catches up, then what the system has.
    pub fn start_with_computer(&self) -> Option<fastframe_autostart::Start> {
        match self.autostart_wanted {
            Some(wanted) => wanted,
            None => self.autostart.and_then(fastframe_autostart::State::start),
        }
    }

    /// Reads the login registration again, so a change made in the
    /// system's own settings shows, unless a change of ours is on its way.
    pub fn refresh_autostart(&mut self) {
        if !self.autostart_busy && self.autostart_wanted.is_none() {
            self.send_autostart(crate::backend::AutostartRequest::Read);
        }
    }

    fn read_playlist_cache(&mut self, id: String, generation: u64) {
        #[cfg(test)]
        self.playlist_cache_reads.push((id.clone(), generation));
        self.backend
            .send(Command::LoadPlaylistCache { id, generation });
    }

    fn send_autostart(&mut self, request: crate::backend::AutostartRequest) {
        self.autostart_busy = true;
        if self.autostart_live {
            self.backend.send(Command::Autostart(request));
        } else {
            #[cfg(test)]
            self.autostart_sent.push(request);
        }
    }

    /// Local playback opened on the device an older build saved by `name`:
    /// the setting holds its id from now on, unless another output was
    /// chosen meanwhile. Nothing restarts; the device is already playing.
    pub(crate) fn on_audio_device_found(&mut self, name: &str, id: String) {
        if self.settings.audio_device.as_deref() == Some(name) {
            self.settings.audio_device = Some(id);
            self.mark_settings_dirty();
        }
    }

    /// Takes the registration's answer, then sends the person's newer pick
    /// if one came while it was on its way.
    fn on_autostart(
        &mut self,
        request: crate::backend::AutostartRequest,
        result: Result<fastframe_autostart::State, String>,
    ) {
        use crate::backend::AutostartRequest;
        self.autostart_busy = false;
        match result {
            Ok(state) => {
                self.autostart = Some(state);
                if let AutostartRequest::Set(asked) = request
                    && self.autostart_wanted == Some(asked)
                {
                    self.autostart_wanted = None;
                }
            }
            Err(error) => {
                log::warn!("couldn't change how Siphon starts at login: {error}");
                self.toast_error(gettext(
                    self.locale,
                    "Couldn't change how Encore starts with your computer.",
                ));
                // Show what the system really has.
                self.autostart_wanted = None;
                self.send_autostart(AutostartRequest::Read);
                return;
            }
        }
        if let Some(wanted) = self.autostart_wanted {
            self.send_autostart(AutostartRequest::Set(wanted));
        }
    }

    // ---- derived state -----------------------------------------------------

    pub fn page(&self) -> &Page {
        &self.history[self.history_index]
    }

    pub fn is_connected(&self) -> bool {
        matches!(self.auth, AuthStatus::Connected { .. })
    }

    pub fn user_id(&self) -> Option<&str> {
        self.user.as_ref().map(|user| user.id.as_str())
    }

    /// The library list's entry for a playlist, when it holds one.
    /// Fills library playlists the Web API listed blank from the headers
    /// the streaming session read, and asks it once about the rest.
    fn fill_blank_playlists(&mut self) {
        let Some(playlists) = self.library.playlists.get_mut() else {
            return;
        };
        let mut unread = Vec::new();
        for playlist in playlists
            .iter_mut()
            .filter(|playlist| playlist.name.is_empty() && !playlist.id.is_empty())
        {
            match self.playlist_headers.get(&playlist.id) {
                Some(header) => playlist.fill_blank_from(header),
                None => {
                    if self.playlist_headers_requested.insert(playlist.id.clone()) {
                        unread.push(playlist.id.clone());
                    }
                }
            }
        }
        if !unread.is_empty() {
            self.backend.send(Command::PlaylistHeaders(unread));
        }
    }

    fn library_entry(&self, id: &str) -> Option<&Playlist> {
        self.library
            .playlists
            .get()?
            .iter()
            .find(|playlist| playlist.id == id)
    }

    /// The signed-in account's display name, when `owner` is that account.
    fn own_name(&self, owner: Option<&str>) -> Option<String> {
        self.user
            .as_ref()
            .filter(|user| Some(user.id.as_str()) == owner)?
            .display_name
            .clone()
    }

    /// Foreign metadata stays keyed by its full URI, including when bare IDs collide.
    fn soundcloud_track(&self, uri: &str) -> Option<&Track> {
        // The shared Spotify cache may contain older restored entries, so always
        // compare the complete URI before using their metadata. Fresh reads
        // keyed by that URI take precedence over legacy copies with bare IDs.
        self.track_cache
            .get(uri)
            .filter(|track| track.uri == uri)
            .or_else(|| self.track_cache.values().find(|track| track.uri == uri))
            .or_else(|| self.youtube_likes()?.iter().find(|track| track.uri == uri))
            .or_else(|| {
                self.search
                    .results
                    .get()?
                    .tracks
                    .as_ref()?
                    .items
                    .iter()
                    .find(|track| track.uri == uri)
            })
            .or_else(|| {
                self.mixed_playlists
                    .playlists
                    .iter()
                    .flat_map(|playlist| &playlist.entries)
                    .map(|entry| &entry.track)
                    .chain(
                        self.playlist_overlay
                            .playlists
                            .values()
                            .flat_map(|overlay| &overlay.entries)
                            .map(|entry| &entry.entry.track),
                    )
                    .find(|track| track.uri == uri)
            })
            .or_else(|| {
                self.plays
                    .plays()
                    .iter()
                    .map(|play| &play.track)
                    .find(|track| track.uri == uri)
            })
            .or_else(|| {
                self.playlist_pages
                    .values()
                    .flat_map(|page| &page.items.items)
                    .filter_map(PlaylistItem::playable)
                    .find_map(|item| match item {
                        PlayableItem::Track(track) if track.uri == uri => Some(track),
                        _ => None,
                    })
            })
            .or_else(|| {
                self.album_pages
                    .values()
                    .flat_map(|page| &page.tracks.items)
                    .chain(self.library.liked.items.iter().map(|saved| &saved.track))
                    .find(|track| track.uri == uri)
            })
            .or_else(|| {
                self.copied_songs.iter().find_map(|item| match item {
                    PlayableItem::Track(track) if track.uri == uri => Some(track),
                    _ => None,
                })
            })
            .or_else(|| {
                self.queue
                    .get()?
                    .queue
                    .iter()
                    .chain(self.queue.get()?.currently_playing.iter())
                    .find_map(|item| match item {
                        PlayableItem::Track(track) if track.uri == uri => Some(track),
                        _ => None,
                    })
            })
    }

    pub fn soundcloud_link(&self, uri: &str) -> Option<String> {
        if let Some(url) =
            crate::youtube::parse(uri).and_then(|uri| crate::youtube::permalink(&uri))
        {
            return Some(url);
        }
        if !crate::soundcloud::is_uri(uri) {
            return None;
        }
        let url = self
            .soundcloud_track(uri)
            .and_then(|track| track.external_urls.spotify.as_deref())
            .or_else(|| {
                self.mixed_playlists
                    .playlists
                    .iter()
                    .flat_map(|playlist| &playlist.entries)
                    .chain(
                        self.playlist_overlay
                            .playlists
                            .values()
                            .flat_map(|overlay| &overlay.entries)
                            .map(|entry| &entry.entry),
                    )
                    .find(|entry| entry.track.uri == uri)?
                    .permalink
                    .as_deref()
            })
            .or_else(|| {
                self.artist_pages
                    .values()
                    .filter_map(|page| page.artist.get())
                    .find(|artist| artist.uri == uri)?
                    .external_urls
                    .spotify
                    .as_deref()
            })
            .or_else(|| {
                self.playlist_pages
                    .values()
                    .filter_map(|page| page.playlist.get())
                    .find(|playlist| playlist.uri == uri)?
                    .external_urls
                    .spotify
                    .as_deref()
            })
            .or_else(|| {
                self.search
                    .results
                    .get()?
                    .artists
                    .as_ref()?
                    .items
                    .iter()
                    .find(|artist| artist.uri == uri)?
                    .external_urls
                    .spotify
                    .as_deref()
            })
            .or_else(|| {
                self.search
                    .results
                    .get()?
                    .playlists
                    .as_ref()?
                    .items
                    .iter()
                    .find(|playlist| playlist.uri == uri)?
                    .external_urls
                    .spotify
                    .as_deref()
            });
        crate::soundcloud::permalink(url).map(str::to_owned)
    }

    /// Spotify Connect, Cast and Sonos cannot receive external-source audio.
    pub fn can_use_spotify_outputs(&self) -> bool {
        !self
            .now_playing()
            .is_some_and(|now| crate::youtube::is_external(&now.uri))
            && !self
                .manual_queue
                .iter()
                .any(|uri| crate::youtube::is_external(uri))
            && !self.queue.get().is_some_and(|queue| {
                queue
                    .queue
                    .iter()
                    .any(|item| crate::youtube::is_external(item.uri()))
            })
            && !self.playing_context_uri().is_some_and(|uri| {
                (crate::youtube::is_external(&uri)
                    || crate::soundcloud::is_uri(&uri)
                    || uri == "youtube:likes")
                    || uri.starts_with("spotifast:")
                    || uri
                        .strip_prefix("spotify:playlist:")
                        .is_some_and(|id| self.playlist_overlay.has_overlay(id))
            })
    }

    pub fn is_saved(&self, uri: &str) -> Option<bool> {
        if crate::youtube::is_track_uri(uri) {
            return self
                .youtube_likes()
                .map(|tracks| tracks.iter().any(|track| track.uri == uri));
        }
        if let Some(id) = crate::soundcloud::track_id(uri) {
            return self
                .can_like_soundcloud()
                .then(|| self.soundcloud_library.is_liked(id));
        }
        util::uri_kind(uri)?;
        let exact = self.saved.get(uri).copied();
        if exact == Some(true)
            || self
                .track_recordings
                .get(uri)
                .is_some_and(|key| self.saved_recordings.contains(key))
        {
            Some(true)
        } else {
            exact
        }
    }

    /// Album, Single, EP, Compilation or Appears On, in the interface language.
    pub(crate) fn album_kind_label(&self, album: &Album) -> Cow<'static, str> {
        if album.is_single_release() && self.confirmed_ep_albums.contains(&album.uri) {
            Cow::Borrowed("EP")
        } else {
            album.kind_label(self.locale)
        }
    }

    /// Whether any URI of the recording is saved.
    fn recording_saved(&self, key: &str) -> bool {
        self.recording_uris
            .get(key)
            .is_some_and(|uris| uris.iter().any(|uri| self.saved.get(uri) == Some(&true)))
    }

    fn remember_track_recording(&mut self, track: &Track) {
        if util::uri_kind(&track.uri) != Some("track") {
            return;
        }
        let Some(key) = track.recording_key() else {
            return;
        };
        link_recording(
            &mut self.track_recordings,
            &mut self.recording_uris,
            track.uri.clone(),
            key.clone(),
        );
        if let Some(linked) = &track.linked_from
            && !linked.uri.is_empty()
        {
            link_recording(
                &mut self.track_recordings,
                &mut self.recording_uris,
                linked.uri.clone(),
                key.clone(),
            );
        }
        if self.recording_saved(&key) {
            self.saved_recordings.insert(key);
        }
    }

    fn set_saved_state(&mut self, uri: String, saved: bool) {
        self.saved.insert(uri.clone(), saved);
        let Some(key) = self.track_recordings.get(&uri).cloned() else {
            return;
        };
        if saved {
            self.saved_recordings.insert(key);
        } else if !self.recording_saved(&key) {
            self.saved_recordings.remove(&key);
        }
    }

    fn saved_toggle_targets(&self, uri: &str) -> Vec<String> {
        let Some(key) = self.track_recordings.get(uri) else {
            return vec![uri.to_string()];
        };
        let equivalents: Vec<String> = self
            .recording_uris
            .get(key)
            .into_iter()
            .flatten()
            .filter(|candidate| self.saved.get(*candidate) == Some(&true))
            .cloned()
            .collect();
        if equivalents.is_empty() {
            vec![uri.to_string()]
        } else {
            equivalents
        }
    }

    fn remote_fresh(&self) -> Option<&RemoteSnapshot> {
        self.remote
            .as_ref()
            .filter(|remote| remote.received_at.elapsed() < REMOTE_FRESH)
    }

    /// Where playback commands go: this computer's player or a remote device.
    pub fn target(&self) -> Target {
        if self.hybrid_owned() {
            return Target::Local;
        }
        if self.local_ready && self.local.is_active() {
            return Target::Local;
        }
        if let Some(selected) = &self.selected_device
            && Some(selected.as_str()) != self.local_device_id.as_deref()
        {
            return Target::Remote(Some(selected.clone()));
        }
        if let Some(remote) = self.remote_fresh() {
            let device = remote.state.device.as_ref();
            let is_local = device
                .and_then(|device| device.id.as_deref())
                .is_some_and(|id| Some(id) == self.local_device_id.as_deref());
            if !is_local && (remote.state.is_playing || remote.state.item.is_some()) {
                return Target::Remote(device.and_then(|device| device.id.clone()));
            }
        }
        if self.local_ready {
            Target::Local
        } else {
            Target::Remote(None)
        }
    }

    /// `text` as streamer mode allows it on screen: an identifier reads "Hidden".
    pub fn private_text(&self, text: &str) -> String {
        if self.settings.streamer_mode {
            gettext(self.locale, "Hidden").into_owned()
        } else {
            text.to_owned()
        }
    }

    /// A path as streamer mode allows it on screen: a Windows path names the
    /// account it is under.
    pub fn private_path(&self, path: &std::path::Path) -> String {
        if self.settings.streamer_mode {
            gettext(self.locale, "a folder on this computer").into_owned()
        } else {
            path.display().to_string()
        }
    }

    /// Whose a playlist is, for a byline. In streamer mode your own name stays
    /// off your own playlists.
    pub fn playlist_owner<'a>(&'a self, playlist: &'a Playlist) -> &'a str {
        if self.settings.streamer_mode && self.owns(playlist) {
            return "You";
        }
        playlist.owner_name()
    }

    fn owns(&self, playlist: &Playlist) -> bool {
        self.user.as_ref().map(|user| user.id.as_str()) == playlist.owner.id.as_deref()
    }

    /// Presentation only: Soloist's own local process still uses the remote
    /// command path and must not inherit librespot's audio/queue capabilities.
    pub fn targets_own_soloist(&self) -> bool {
        matches!(self.target(), Target::Remote(Some(id)) if self.soloist_device_id.as_ref() == Some(&id))
    }

    /// Context shown as playing, including pending local play requests.
    pub fn playing_context_uri(&self) -> Option<String> {
        if self.hybrid_owned() {
            return self.hybrid_context_uri();
        }
        let remote = self
            .remote
            .as_ref()
            .and_then(|remote| remote.state.context.as_ref())
            .map(|context| crate::link::canonical_context_uri(&context.uri));
        if let Some(assumed) = self.holds.assumed_context.peek()
            && let Some(since) = self.holds.assumed_context.since()
        {
            let held = self.holds.assumed_context.is_active();
            // A filtered or sorted context plays as plain tracks and will not
            // report a context URI. Keep the assumed URI unless contradicted
            // by a poll taken since the request: one from before it still
            // tells the story from before, whatever device it describes.
            let contradicted = self.remote.as_ref().is_some_and(|snapshot| {
                snapshot.received_at > since
                    && snapshot.state.context.as_ref().is_some_and(|context| {
                        crate::link::canonical_context_uri(&context.uri) != assumed.uri
                    })
            });
            if held || (!contradicted && self.believed_playing()) {
                return (!assumed.uri.is_empty()).then(|| assumed.uri.clone());
            }
        }
        remote
    }

    /// Track shown as current, including a recent unconfirmed play request.
    pub fn current_track_uri(&self) -> Option<String> {
        if let Some(intent) = self.shown_intent() {
            return Some(intent.uri.clone());
        }
        self.now_playing().map(|now| now.uri)
    }

    /// The requested track while it is shown: until playback had a fair
    /// chance to report it, or for as long as the play waits for the local
    /// engine to connect.
    fn shown_intent(&self) -> Option<&TrackIntent> {
        self.holds
            .intent
            .get()
            .or_else(|| self.queued_play.as_ref().and(self.holds.intent.peek()))
    }

    /// Whether a row holding `uri` may show as the current song. A song
    /// started from a row marks that row alone in its own list; other copies
    /// of the song there are ordinary rows. Anywhere else, and once the
    /// remembered row no longer holds the song, every copy shows it.
    pub fn row_is_played_copy(&self, context: &RowContext, index: usize, uri: &str) -> bool {
        if self.hybrid_owned() {
            return self.hybrid_row_is_played_copy(context, index);
        }
        let Some(played) = self.played_row.as_ref().filter(|played| played.uri == uri) else {
            return true;
        };
        let applies = match context {
            RowContext::Context {
                uri: context_uri, ..
            } => {
                !played.view
                    && played.context == *context_uri
                    && self.context_row_holds(context_uri, played.index, uri) != Some(false)
            }
            RowContext::View {
                uris, context_uri, ..
            } => {
                played.view
                    && played.context == *context_uri
                    && uris
                        .get(played.index as usize)
                        .is_some_and(|held| held == uri)
            }
            RowContext::Uris(_) | RowContext::Queue => false,
        };
        !applies || played.index as usize == index
    }

    /// Whether the loaded playlist or Liked Songs row at `position` holds
    /// `uri`; `None` when that playlist row is not loaded or the context is
    /// neither. Liked Songs rows move as songs are liked and unliked
    /// elsewhere, and a row past the end has moved up: the list holds each
    /// song once, so marking every copy marks the one row.
    fn context_row_holds(&self, context_uri: &str, position: u32, uri: &str) -> Option<bool> {
        if context_uri.ends_with(":collection") {
            let row = self.library.liked.items.get(position as usize);
            return Some(row.is_some_and(|row| row.track.uri == uri));
        }
        let id = context_uri.strip_prefix("spotify:playlist:")?;
        let items = &self.playlist_pages.get(id)?.items;
        let row = items
            .items
            .get(position.checked_sub(items.base_offset)? as usize)?;
        Some(row.playable().is_some_and(|item| item.uri() == uri))
    }

    /// The server position to start a playlist row at, when its song sits in
    /// the loaded rows more than once: by URI, Spotify starts the first copy.
    /// Only a position known to be exact is used. The rows load from the
    /// start, the row holds the song, and every row before it is one both
    /// the Web API and librespot count (no missing or local entries).
    fn repeated_row_position(&self, context_uri: &str, uri: &str, index: u32) -> Option<u32> {
        let id = context_uri.strip_prefix("spotify:playlist:")?;
        let items = &self.playlist_pages.get(id)?.items;
        if items.base_offset != 0 {
            return None;
        }
        let rows = &items.items;
        let row = rows.get(index as usize)?;
        let holds = |row: &crate::api::models::PlaylistItem| {
            row.playable().is_some_and(|item| item.uri() == uri)
        };
        let counted = |row: &crate::api::models::PlaylistItem| {
            !row.is_local
                && row.playable().is_some_and(|item| {
                    !item.uri().is_empty()
                        && !matches!(item, PlayableItem::Track(track) if track.is_local)
                })
        };
        let repeated = rows.iter().filter(|row| holds(row)).count() > 1;
        (holds(row) && repeated && rows[..index as usize].iter().all(counted)).then_some(index)
    }

    /// The song at server `position` of a loaded playlist, so a play started
    /// there by position still shows its song at once.
    fn playlist_track_at(&self, context_uri: &str, position: u32) -> Option<String> {
        let id = context_uri.strip_prefix("spotify:playlist:")?;
        let items = &self.playlist_pages.get(id)?.items;
        let row = items
            .items
            .get(position.checked_sub(items.base_offset)? as usize)?;
        let item = row.playable()?;
        (!row.is_local
            && !item.uri().is_empty()
            && !matches!(item, PlayableItem::Track(track)
                if track.is_local || track.is_playable == Some(false)))
        .then(|| item.uri().to_string())
    }

    /// Shows a user-requested track until the responsible playback surface
    /// has had a chance to report what really started.
    fn expect_track(&mut self, uri: String, position_ms: u32) {
        let confirmation = match self.target() {
            Target::Local => TrackConfirmation::Local,
            Target::Remote(_) => TrackConfirmation::Remote {
                after_poll: self.remote_poll_seq.current(),
                mismatches: 0,
            },
        };
        self.holds.intent.set(TrackIntent {
            uri,
            position_ms,
            confirmation,
        });
    }

    /// The local engine is the playback authority. A real track change wins
    /// even when the queue's optimistic guess named a different track.
    fn reconcile_local_track_intent(&mut self, track_changed: bool, reported: Option<&str>) {
        let settled = self.holds.intent.peek().is_some_and(|intent| {
            matches!(intent.confirmation, TrackConfirmation::Local)
                && (track_changed || reported == Some(intent.uri.as_str()))
        });
        if settled {
            self.holds.intent.clear();
        }
    }

    /// A poll issued before the command cannot settle its intent. Spotify's
    /// first later answer may still describe the old track, so a mismatch is
    /// held and checked once more. Agreement, or two later mismatches, settles
    /// on the reported state.
    fn reconcile_remote_track_intent(&mut self, poll: u64, reported: Option<&str>) {
        let mut settled = false;
        let mut recheck = false;
        if let Some(intent) = self.holds.intent.peek_mut()
            && let TrackConfirmation::Remote {
                after_poll,
                mismatches,
            } = &mut intent.confirmation
            && poll > *after_poll
        {
            if reported == Some(intent.uri.as_str()) || *mismatches > 0 {
                settled = true;
            } else {
                *after_poll = poll;
                *mismatches += 1;
                recheck = true;
            }
        }
        if settled {
            self.holds.intent.clear();
        } else if recheck {
            self.remote_recheck_at = Some(Instant::now() + REMOTE_RECHECK);
        }
    }

    /// Playback state shown by the UI, including a recent local request.
    pub fn believed_playing(&self) -> bool {
        if let Some(playing) = self.holds.playing.get() {
            return *playing;
        }
        self.now_playing().is_some_and(|now| now.playing)
    }

    pub fn playing_context_shuffle(&self) -> bool {
        self.shuffle_wanted
    }

    /// Current item for menus, using cached track details when available.
    /// Whether the playing song can go to the group right now.
    pub fn can_share_playing(&self) -> bool {
        self.friends_feed.profile.is_some()
            && self.now_playing_item().is_some_and(|item| {
                crate::friends::NewPost::from_item(&item).is_ok()
                    || (self.friends_feed.account.is_some()
                        && self.local_file(item.uri()).is_some())
            })
    }

    /// Sends the playing song to the group: a post for a song friends can open
    /// themselves, and the file itself for one only this computer has.
    fn share_playing(&mut self) {
        if !self.can_share_playing() {
            return;
        }
        let Some(item) = self.now_playing_item() else {
            return;
        };
        if let Some(path) = self
            .local_file(item.uri())
            .map(std::path::Path::to_path_buf)
        {
            self.actions
                .push(Action::Friends(crate::friends::Action::UploadSong(path)));
            return;
        }
        if let Ok(post) = crate::friends::NewPost::from_item(&item) {
            self.actions
                .push(Action::Friends(crate::friends::Action::Share(post)));
            self.toast_with(
                gettext(self.locale, "Shared with your group"),
                gettext(self.locale, "Show"),
                Action::Open(Page::Group),
            );
        }
    }

    pub fn now_playing_item(&self) -> Option<PlayableItem> {
        if self.hybrid_owned() {
            return self.hybrid_current_item();
        }
        let now = self.now_playing()?;
        if now.is_episode {
            return None;
        }
        if crate::soundcloud::is_uri(&now.uri)
            && let Some(track) = self.soundcloud_track(&now.uri)
        {
            return Some(PlayableItem::Track(track.clone()));
        }
        if let Some(track) = util::uri_id(&now.uri).and_then(|id| self.track_cache.get(id))
            && util::uri_kind(&track.uri) == Some("track")
        {
            return Some(PlayableItem::Track(track.clone()));
        }
        Some(PlayableItem::Track(Track {
            id: now.id.clone(),
            uri: now.uri.clone(),
            name: now.title.clone(),
            artists: now.artists.clone(),
            duration_ms: now.duration_ms,
            ..Track::default()
        }))
    }

    pub fn now_playing(&self) -> Option<NowPlaying> {
        if let Some(now) = &self.frame_now {
            return Some(now.clone());
        }
        self.requested_track_preview()
            .or_else(|| self.now_playing_live())
            .or_else(|| self.resume_preview())
    }

    fn refresh_frame_now(&mut self) {
        self.frame_now = self
            .requested_track_preview()
            .or_else(|| self.now_playing_live())
            .or_else(|| self.resume_preview());
    }

    /// Keep the player bar on the same requested song as the playlist marker
    /// while the responsible playback surface catches up.
    fn requested_track_preview(&self) -> Option<NowPlaying> {
        if self.hybrid_owned() {
            return None;
        }
        let intent = self.shown_intent()?;
        let mut now = self.cached_track_preview(&intent.uri, intent.position_ms)?;
        let actual = self.now_playing_live();
        now.local = matches!(intent.confirmation, TrackConfirmation::Local);
        now.playing = self
            .holds
            .playing
            .shown(self.queued_play.is_some() || actual.as_ref().is_some_and(|now| now.playing));
        now.loading = true;
        now.resuming = false;
        if let Some(actual) = actual {
            now.device_name = actual.device_name;
            now.device_kind = actual.device_kind;
            now.repeat = actual.repeat;
            now.volume_percent = actual.volume_percent;
            now.can_control = actual.can_control;
            now.can_set_volume = actual.can_set_volume;
        }
        Some(now)
    }

    /// What a device is actually playing, here or elsewhere.
    fn now_playing_live(&self) -> Option<NowPlaying> {
        if self.hybrid_owned() {
            return self.hybrid_now_playing();
        }
        if self.local.is_active() && self.local_transfer_sequence != Some(self.local.track_sequence)
        {
            let track = self.local.track.as_ref()?;
            let cached = util::uri_id(&track.uri)
                .and_then(|id| self.track_cache.get(id))
                .filter(|cached| util::uri_kind(&cached.uri) == Some("track"));
            // Playback already carries artist IDs. Keep those links available
            // while the Web API is loading (or its cached credits have no IDs).
            let artists = if track.artists.iter().any(|artist| artist.id.is_some()) {
                track.artists.clone()
            } else {
                cached
                    .map(|cached| cached.artists.clone())
                    .unwrap_or_else(|| track.artists.clone())
            };
            let playing = self
                .holds
                .playing
                .shown(self.local.playback == Playback::Playing);
            return Some(NowPlaying {
                local: true,
                device_name: None,
                device_kind: None,
                uri: track.uri.clone(),
                id: util::uri_id(&track.uri).map(str::to_string),
                title: track.title.clone(),
                subtitle: track.artist_names(),
                artists,
                album_name: track.album.clone(),
                album_id: cached
                    .and_then(|cached| cached.album.as_ref())
                    .map(|album| album.id.clone()),
                show_id: None,
                art_url: track.art_url.clone().or_else(|| self.local_art(&track.uri)),
                art_small: track
                    .art_small_url
                    .clone()
                    .or_else(|| track.art_url.clone())
                    .or_else(|| self.local_art(&track.uri)),
                duration_ms: track.duration_ms,
                position_ms: match self.holds.local_position.get_with_age() {
                    Some((&position, age)) => {
                        if self.local.playback == Playback::Playing {
                            let elapsed = age.as_millis() as u32;
                            let limit = track.duration_ms.max(position);
                            position.saturating_add(elapsed).min(limit)
                        } else {
                            position
                        }
                    }
                    _ => self.local.position_now(),
                },
                playing,
                // `Playback` keeps reading `Playing` through a load so the
                // controls stay visible; the engine's own loading flag is
                // what the spinner follows.
                loading: self.local.loading,
                shuffle: self.shuffle_wanted,
                repeat: self.local.repeat,
                volume_percent: volume_to_percent(self.local.volume),
                can_control: true,
                can_set_volume: true,
                is_episode: track.is_episode,
                resuming: false,
            });
        }
        let remote = self.remote_fresh()?;
        // Ignore a remote snapshot for this device when the local engine has
        // no track. The snapshot may predate a local stop.
        if self.local_device_id.is_some()
            && remote
                .state
                .device
                .as_ref()
                .and_then(|device| device.id.as_deref())
                == self.local_device_id.as_deref()
        {
            return None;
        }
        let item = remote.state.item.as_ref()?;
        let device = remote.state.device.as_ref();
        let playing = self.holds.playing.shown(remote.state.is_playing);
        let position = match self.holds.remote_position.get() {
            Some(&position) => position,
            None => {
                let base = remote.state.progress_ms.unwrap_or(0);
                if remote.state.is_playing {
                    (base as u64 + remote.received_at.elapsed().as_millis() as u64)
                        .min(item.duration_ms() as u64) as u32
                } else {
                    base
                }
            }
        };
        let volume = match &self.holds.remote_volume {
            Some(pending)
                if pending.device_id.as_deref()
                    == device.and_then(|device| device.id.as_deref()) =>
            {
                pending.percent
            }
            _ => device
                .and_then(|device| device.volume_percent)
                .unwrap_or(50),
        };
        let (artists, album_name, album_id, show_id, is_episode) = match item {
            PlayableItem::Track(track) => (
                track.artists.clone(),
                track
                    .album
                    .as_ref()
                    .map(|album| album.name.clone())
                    .unwrap_or_default(),
                track.album.as_ref().map(|album| album.id.clone()),
                None,
                false,
            ),
            PlayableItem::Episode(episode) => (
                Vec::new(),
                episode
                    .show
                    .as_ref()
                    .map(|show| show.name.clone())
                    .unwrap_or_default(),
                None,
                episode.show.as_ref().map(|show| show.id.clone()),
                true,
            ),
        };
        Some(NowPlaying {
            local: false,
            device_name: device.map(|device| device.name.clone()),
            device_kind: device.map(|device| device.kind.clone()),
            uri: item.uri().to_string(),
            id: item.id().map(str::to_string),
            title: item.name().to_string(),
            subtitle: item.subtitle(),
            artists,
            album_name,
            album_id,
            show_id,
            art_url: self.item_image(item, 640),
            art_small: self.item_image(item, 64),
            duration_ms: item.duration_ms(),
            position_ms: position,
            playing,
            loading: false,
            shuffle: self.shuffle_wanted,
            repeat: RepeatMode::from_api(&remote.state.repeat_state),
            volume_percent: volume,
            // A restricted device is driven over the playback session's
            // Connect link instead, see `crate::sonos`.
            can_control: device.is_none_or(|device| !device.is_restricted || self.local_ready),
            can_set_volume: device.is_none_or(|device| {
                (!device.is_restricted || self.local_ready) && device.supports_volume != Some(false)
            }),
            is_episode,
            resuming: false,
        })
    }

    /// Last session's track, shown paused when no device is playing.
    fn resume_preview(&self) -> Option<NowPlaying> {
        let uri = self.resume_track.as_deref()?;
        self.cached_track_preview(uri, self.resume_position_ms)
    }

    fn cached_track_preview(&self, uri: &str, position_ms: u32) -> Option<NowPlaying> {
        if self.hybrid_owned() && self.hybrid_current_item().is_some_and(|i| i.uri() == uri) {
            let mut now = self.hybrid_now_playing()?;
            now.position_ms = position_ms;
            return Some(now);
        }
        let track = self.track_cache.get(util::uri_id(uri)?)?;
        Some(NowPlaying {
            local: true,
            device_name: None,
            device_kind: None,
            uri: uri.to_string(),
            id: track.id.clone(),
            title: track.name.clone(),
            subtitle: track.artist_names(),
            artists: track.artists.clone(),
            album_name: track
                .album
                .as_ref()
                .map(|album| album.name.clone())
                .unwrap_or_default(),
            album_id: track.album.as_ref().map(|album| album.id.clone()),
            show_id: None,
            art_url: track.image(640).map(str::to_string),
            art_small: track.image(64).map(str::to_string),
            duration_ms: track.duration_ms,
            position_ms: position_ms.min(track.duration_ms),
            playing: false,
            loading: false,
            shuffle: self.shuffle_wanted,
            repeat: self.local_repeat(),
            volume_percent: volume_to_percent(self.local.volume),
            can_control: true,
            can_set_volume: true,
            is_episode: false,
            resuming: true,
        })
    }

    /// The play request for `key` (a context or track URI) is still waiting
    /// for Spotify to react.
    pub fn play_pending(&self, key: &str) -> bool {
        if self.hybrid_owned() {
            return self.hybrid_play_pending(key);
        }
        self.pending_fresh() && self.pending_play_keys.iter().any(|k| k == key)
    }

    /// Records who is behind a user id. A lookup that found nothing never
    /// replaces a name already known: when the session connects, names
    /// still being looked up are asked for again, and the lookup that
    /// failed may answer after the one that found the name.
    pub fn set_user_name(&mut self, id: String, name: Option<String>) {
        if name.is_none() && self.user_names.get(&id).is_some_and(Option::is_some) {
            return;
        }
        if self.user_names.get(&id) != Some(&name) {
            self.user_names.insert(id, name);
            self.user_names_revision = self.user_names_revision.wrapping_add(1);
        }
    }

    /// Records the picture behind a user id, under the same rule as the
    /// name: a lookup that found nothing never replaces one already known.
    pub fn set_user_image(&mut self, id: String, image: Option<String>) {
        if image.is_none() && self.user_images.get(&id).is_some_and(Option::is_some) {
            return;
        }
        if self.user_images.get(&id) != Some(&image) {
            self.user_images.insert(id, image);
        }
    }

    pub fn any_play_pending(&self) -> bool {
        if self.hybrid_owned() {
            return self.now_playing().is_some_and(|n| n.loading);
        }
        // A pause or resume waits for its answer, but nothing has to load:
        // its pseudo-request never counts here, so the player bar keeps
        // showing the state that was asked for instead of a spinner.
        self.pending_fresh()
            && self
                .pending_play_keys
                .iter()
                .any(|key| key != TOGGLE_PENDING_KEY)
    }

    fn pending_fresh(&self) -> bool {
        // A request queued behind a connecting engine stays pending for as
        // long as the engine may take; an ordinary request times out fast.
        self.queued_play.is_some()
            || self
                .pending_play_at
                .is_some_and(|at| at.elapsed() < Duration::from_secs(8))
    }

    fn set_play_pending(&mut self, keys: Vec<String>) {
        self.pending_play_keys = keys;
        self.pending_play_at = Some(Instant::now());
    }

    fn clear_play_pending(&mut self) {
        self.pending_play_keys.clear();
        self.pending_play_at = None;
    }

    /// The artwork width to ask Spotify for, for art drawn `points` wide on
    /// the window's display.
    pub fn art_px(&self, points: f32) -> u32 {
        crate::api::models::art_target(self.pixels_per_point, points)
    }

    /// The playing art for a cover drawn `points` wide: the small rendition
    /// while it is sharp enough, the large one once the display needs more
    /// pixels than the small one has.
    pub fn small_art<'a>(&self, now: &'a NowPlaying, points: f32) -> Option<&'a str> {
        let small = now.art_small.as_deref();
        let large = now.art_url.as_deref();
        if self.art_px(points) > crate::api::models::SMALL_ART_WIDTH {
            large.or(small)
        } else {
            small.or(large)
        }
    }

    /// The colour to tint the interface with, from the playing art.
    pub fn now_playing_tint(&self) -> Option<Color32> {
        if !self.settings.accent_from_art {
            return None;
        }
        let now = self.now_playing()?;
        let url = now.art_small.or(now.art_url)?;
        self.accents.get(&url).copied()
    }

    /// The playing art's colours, the accent first, for the visualizer.
    pub fn now_playing_palette(&self) -> Option<&[[u8; 3]]> {
        if !self.settings.accent_from_art {
            return None;
        }
        let now = self.now_playing()?;
        let url = now.art_small.or(now.art_url)?;
        self.art_palettes.get(&url).map(Vec::as_slice)
    }

    pub fn tint_for(&mut self, url: Option<&str>) -> Option<Color32> {
        let url = url?;
        if let Some(color) = self.accents.get(url).copied() {
            self.note_art_palette_use(url);
            return Some(color);
        }
        if self.accent_pending.insert(url.to_string()) {
            self.backend.send(Command::Accent {
                url: url.to_string(),
            });
        }
        None
    }

    /// The artwork's disk cache was emptied, or partly: what was decoded
    /// from it goes at the next frame, and so does the media controls' path
    /// into it, or the next sync hands the system a file no longer there.
    fn art_cache_cleared(&mut self, result: Result<u64, String>) {
        self.forget_images = true;
        self.media_art = None;
        match result {
            Ok(bytes) => self.toast(
                // Translators: {size} is a size in megabytes, such as 12.5.
                gettext(self.locale, "Cleared {size} MB of artwork")
                    .replace("{size}", &format!("{:.1}", bytes as f64 / 1_048_576.0)),
            ),
            Err(error) => self.toast_error(
                // Translators: {error} is an error message.
                gettext(self.locale, "Couldn't clear artwork: {error}").replace("{error}", &error),
            ),
        }
    }

    /// Forgets the decoded artwork once its disk cache is gone, so a cover
    /// is read again rather than answered from a file that was deleted.
    fn forget_cleared_images(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.forget_images) {
            ctx.forget_all_images();
        }
    }

    /// Marks a cover's colours as just used, so they are among the last to
    /// be let go.
    fn note_art_palette_use(&mut self, url: &str) {
        self.art_palette_clock += 1;
        let clock = self.art_palette_clock;
        if let Some(seen) = self.art_palette_seen.get_mut(url) {
            *seen = clock;
        } else if self.art_palettes.contains_key(url) {
            self.art_palette_seen.insert(url.to_owned(), clock);
        }
    }

    /// Finds a playlist already loaded in the library, search, or a Home shelf.
    pub fn known_playlist(&self, id: &str) -> Option<&Playlist> {
        self.library
            .playlists
            .get()
            .and_then(|playlists| playlists.iter().find(|playlist| playlist.id == id))
            .or_else(|| {
                self.search
                    .results
                    .get()
                    .and_then(|results| results.playlists.as_ref())
                    .and_then(|playlists| playlists.items.iter().find(|playlist| playlist.id == id))
            })
            .or_else(|| {
                self.home
                    .made_for_you
                    .get()
                    .and_then(|playlists| playlists.iter().find(|playlist| playlist.id == id))
            })
            .or_else(|| {
                self.home
                    .top_mixes
                    .get()
                    .and_then(|playlists| playlists.iter().find(|playlist| playlist.id == id))
            })
    }

    pub fn known_album(&self, id: &str) -> Option<&Album> {
        self.library
            .albums
            .items
            .iter()
            .find(|saved| saved.album.id == id)
            .map(|saved| &saved.album)
            .or_else(|| {
                self.home
                    .new_releases
                    .get()
                    .and_then(|albums| albums.iter().find(|album| album.id == id))
            })
            .or_else(|| {
                let results = self.search.results.get()?;
                results
                    .albums
                    .as_ref()
                    .and_then(|albums| albums.items.iter().find(|album| album.id == id))
                    .or_else(|| {
                        results.tracks.as_ref().and_then(|tracks| {
                            tracks
                                .items
                                .iter()
                                .filter_map(|track| track.album.as_ref())
                                .find(|album| album.id == id)
                        })
                    })
            })
            .or_else(|| {
                self.library
                    .liked
                    .items
                    .iter()
                    .filter_map(|saved| saved.track.album.as_ref())
                    .find(|album| album.id == id)
            })
            .or_else(|| {
                self.playlist_pages.values().find_map(|page| {
                    page.items
                        .items
                        .iter()
                        .find_map(|item| match item.playable() {
                            Some(PlayableItem::Track(track)) => {
                                track.album.as_ref().filter(|album| album.id == id)
                            }
                            _ => None,
                        })
                })
            })
            .or_else(|| {
                self.artist_pages.values().find_map(|page| {
                    page.albums
                        .values()
                        .find_map(|albums| albums.items.iter().find(|album| album.id == id))
                })
            })
            .or_else(|| {
                [&self.home.top_tracks, &self.home.top_songs]
                    .into_iter()
                    .find_map(|tracks| {
                        tracks.get().and_then(|tracks| {
                            tracks
                                .iter()
                                .filter_map(|track| track.album.as_ref())
                                .find(|album| album.id == id)
                        })
                    })
            })
    }

    pub fn known_artist(&self, id: &str) -> Option<&Artist> {
        self.library
            .artists
            .items
            .iter()
            .find(|artist| artist.id == id)
            .or_else(|| {
                self.search
                    .results
                    .get()
                    .and_then(|results| results.artists.as_ref())
                    .and_then(|artists| artists.items.iter().find(|artist| artist.id == id))
            })
            .or_else(|| {
                self.home
                    .top_artists
                    .get()
                    .and_then(|artists| artists.iter().find(|artist| artist.id == id))
            })
            .or_else(|| {
                self.artist_pages.values().find_map(|page| {
                    page.related
                        .get()
                        .and_then(|artists| artists.iter().find(|artist| artist.id == id))
                })
            })
    }

    pub fn known_show(&self, id: &str) -> Option<&Show> {
        self.library
            .shows
            .items
            .iter()
            .find(|saved| saved.show.id == id)
            .map(|saved| &saved.show)
            .or_else(|| {
                self.search
                    .results
                    .get()
                    .and_then(|results| results.shows.as_ref())
                    .and_then(|shows| shows.items.iter().find(|show| show.id == id))
            })
            .or_else(|| {
                self.library
                    .episodes
                    .items
                    .iter()
                    .filter_map(|saved| saved.episode.show.as_ref())
                    .find(|show| show.id == id)
            })
            .or_else(|| {
                self.search
                    .results
                    .get()
                    .and_then(|results| results.episodes.as_ref())
                    .and_then(|episodes| {
                        episodes
                            .items
                            .iter()
                            .filter_map(|episode| episode.show.as_ref())
                            .find(|show| show.id == id)
                    })
            })
    }

    // ---- frame ---------------------------------------------------------------

    fn handle_events(&mut self) {
        let events = self.backend.poll();
        self.handle_backend_events(events);
    }

    fn handle_backend_events(&mut self, events: Vec<Event>) {
        for event in events {
            // Offline, as in demo mode, only colours read from cover art and
            // local update checks come through.
            // The demo reads SoundCloud and YouTube for real, like its backend.
            #[cfg(all(feature = "demo", not(test)))]
            let browsing = matches!(
                &event,
                Event::SoundCloudCollection { .. }
                    | Event::SoundCloudSearch { .. }
                    | Event::YouTubeSearch { .. }
                    | Event::ForYou(..)
                    | Event::ArtistSource { .. }
                    | Event::ArtistLinks(..)
                    | Event::ArtistNews(..)
            );
            #[cfg(not(all(feature = "demo", not(test))))]
            let browsing = false;
            if self.offline
                && !browsing
                && !matches!(&event, Event::Accent { .. } | Event::ArtCacheCleared(_))
                && (crate::updates::is_remote(&self.updates.source)
                    || !matches!(
                        &event,
                        Event::UpdateChecked { .. }
                            | Event::UpdateSupport(_)
                            | Event::UpdateProgress { .. }
                            | Event::UpdateDownloaded(_)
                            | Event::UpdateInstalling(_)
                            // A downloaded or local file is measured offline.
                            | Event::BpmKeyProgress { .. }
                            | Event::BpmKey { .. }
                    ))
            {
                continue;
            }
            match event {
                Event::GroupPick { seed, pick } => {
                    if self.group_pick.as_ref().is_some_and(|(asked, _)| *asked == seed) {
                        self.group_pick_art = pick.as_ref().and_then(|uri| {
                            self.friends_feed
                                .posts
                                .iter()
                                .find(|post| crate::friends::pick::track_uri(post).as_ref() == Some(uri))
                                .and_then(|post| post.item.artwork_url.clone())
                        });
                        self.group_pick = Some((seed, pick));
                    }
                }
                Event::Live(event) => self.handle_live_event(event),
                Event::Stats(update) => self.handle_stats_update(update),
                Event::SongsToShare(paths) => {
                    for path in paths {
                        self.actions
                            .push(Action::Friends(crate::friends::Action::UploadSong(path)));
                    }
                }
                Event::Friends(event) => {
                    self.friends_feed.receive(event);
                    self.group_after_event();
                    match self.friends_feed.upload_result.take() {
                        Some(Ok(title)) => self.toast_with(
                            gettext(self.locale, "{title} is shared with your group")
                                .replace("{title}", &title),
                            gettext(self.locale, "Show"),
                            Action::OpenSharedFiles,
                        ),
                        Some(Err(error)) => self.toast_error(error),
                        None => {}
                    }
                    // A write made while another ran goes out now.
                    if let Some(request) = self.friends_feed.next_request() {
                        self.backend.send(Command::Friends(request));
                    }
                }
                Event::PlaylistLinkResolved { request, result } => {
                    self.playlist_link_resolved(request, result);
                }
                Event::Download(event) => self.handle_download_event(event),
                Event::YouTubeTrack { generation, uri, result } => self.youtube_track_received(generation, &uri, result),
                Event::YouTubeLikes { account, generation, result } => self.youtube_likes_received(&account, generation, result),
                Event::YouTubeLikesWriteFailed { account, generation, revision } => self.youtube_likes_write_failed(&account, generation, revision),
                Event::SoundCloudPlaylistAdd {
                    request,
                    complete,
                    result,
                } => {
                    self.soundcloud_playlist_add_finished(request, complete, result);
                }
                Event::YouTubeSearch {
                    serial,
                    more,
                    results,
                } => self.youtube_search_finished(serial, more, *results),
                Event::SoundCloudSearch { request, results } => {
                    self.soundcloud_search_finished(request, *results)
                }
                Event::SoundCloudCollection {
                    uri,
                    generation,
                    more,
                    result,
                } => {
                    if self.soundcloud_pages.get(&uri).is_some_and(|page| page.generation == generation)
                    {
                        if let Ok(value) = &result {
                            self.cache_soundcloud_tracks(&value.tracks);
                        }
                        let page = self.soundcloud_pages.get_mut(&uri).unwrap();
                        page.generation += 1;
                        page.loading = false;
                        match result {
                            Ok(mut value) => {
                                if more && let Some(content) = page.content.get_mut() {
                                    content.tracks.append(&mut value.tracks);
                                    content.cards.append(&mut value.cards);
                                    content.next = value.next;
                                } else {
                                    page.content = Loadable::Loaded(value);
                                }
                                page.error = None;
                            }
                            Err(error) => page.error = Some(error),
                        }
                    }
                }
                Event::PlaylistCoverChecked {
                    id,
                    request,
                    images,
                    result,
                } => {
                    self.cover_checked(&id, request, images, result);
                }
                Event::LocalFilesFolderChosen(Some(folder)) => {
                    self.set_local_files_folder(Some(folder));
                }
                Event::LocalFilesFolderChosen(None) => {}
                Event::DownloadFolderChosen(Some(folder)) => {
                    self.settings.download_folder =
                        Some(folder.to_string_lossy().into_owned());
                    self.settings_dirty = true;
                }
                Event::DownloadFolderChosen(None) => {}
                Event::LocalFiles { folder, uris } => {
                    // A scan of a folder since replaced says nothing now.
                    if self.settings.local_files_folder().as_ref() == Some(&folder) {
                        self.local_files = Some((folder, uris));
                    }
                }
                Event::PlaylistCoverChosen {
                    id,
                    request,
                    result,
                } => {
                    self.cover_chosen(&id, request, result);
                }
                Event::Soloist(update) => self.on_soloist(update),
                Event::RemoteChanged => self.remote_pushed(Duration::ZERO),
                Event::RemoteVolume { device_id, volume } => {
                    self.handle_remote_volume(&device_id, volume)
                }
                Event::Auth(status) => self.handle_auth(status),
                Event::Playback(status) => self.handle_playback(status),
                Event::NetworkStatus(reachable) => {
                    let became_reachable = !self.network_reachable && reachable;
                    self.network_reachable = reachable;
                    if became_reachable {
                        self.on_network_restored();
                    }
                }
                Event::Receivers(receivers) => self.receivers = receivers,
                Event::Autostart { request, result } => self.on_autostart(request, result),
                Event::AudioDeviceFound { name, id } => self.on_audio_device_found(&name, id),
                Event::OutputDevices(result) => {
                    self.output_devices = match result {
                        Ok(devices) => Loadable::Loaded(devices),
                        Err(error) => {
                            log::warn!("couldn't list audio outputs: {error}");
                            Loadable::Failed(error)
                        }
                    };
                }
                Event::ReceiversProgress(updates) => {
                    if let Some(receivers) = updates.take() {
                        crate::zeroconf::merge_discovered(&mut self.receivers, receivers);
                    }
                }
                Event::ReceiverActivated { name, result } => {
                    if self.hybrid_owned() {
                        continue;
                    }
                    self.activating_receiver = None;
                    match result {
                        Ok(()) => {
                            self.toast(
                                // Translators: {name} is the name of a speaker or other playback device.
                                gettext(self.locale, "{name} is ready").replace("{name}", &name),
                            );
                            // It takes a moment to appear in the device list.
                            self.pending_transfer_to.set(name);
                            self.devices_fetched_at = None;
                            self.refresh_devices();
                        }
                        Err(error) => self.toast_error(format!("{name}: {error}")),
                    }
                }
                Event::Hybrid { tag, event } => self.handle_hybrid_event(tag, event),
                Event::HybridContext { generation, result } => {
                    self.handle_hybrid_context(generation, result)
                }
                Event::YouTubeAccount(response) => self.handle_youtube_account(response),
                Event::ArtistSource {
                    artist,
                    ask,
                    side,
                    finding,
                } => self.artist_source_found(artist, ask, side, *finding),
                Event::ArtistLinks(links) => self.artist_links = links,
                Event::ArtistNews(news) => {
                    self.cache_soundcloud_tracks(&news);
                    self.for_you.artist_news = news;
                }
                Event::Remote(event) => self.remote_event(event),
                Event::Edge(event) => self.edge_event(event),
                Event::ForYou(shown) => {
                    let tracks: Vec<Track> = shown
                        .picks
                        .iter()
                        .chain(&shown.beats)
                        .map(|pick| pick.track.clone())
                        .chain(shown.following.iter().cloned())
                        .collect();
                    self.cache_soundcloud_tracks(&tracks);
                    // An answer to an older request than the one shown is stale.
                    if self
                        .for_you.shown
                        .get()
                        .is_none_or(|current| current.asked <= shown.asked)
                    {
                        self.for_you.shown = Loadable::Loaded(*shown);
                    }
                }
                Event::SoundCloudLibrary(response) => self.handle_soundcloud_library(response),
                Event::SoundCloudSaveFailed => self.toast_error(gettext(self.locale, "Could not save the SoundCloud connection or library on this computer. Try again.")),
                Event::SoundCloudConnectFailed { error, request } => {
                    self.soundcloud_connect_failed(error, request)
                }
                Event::SoundCloudAccount { account, request } => {
                    self.accept_soundcloud_account(account, request)
                }
                Event::SoundCloudSessionExpired { request } => {
                    self.expire_soundcloud_session(request)
                }
                Event::Local(state) => self.handle_local(*state),
                Event::Api(response) => self.handle_api(*response),
                Event::ArtCacheCleared(result) => self.art_cache_cleared(result),
                Event::Accent {
                    url,
                    color,
                    palette,
                } => {
                    self.accent_pending.remove(&url);
                    let tint = self.palette.tint_from_art(color);
                    self.art_palettes.insert(url.clone(), palette);
                    self.note_art_palette_use(&url);
                    self.accents.insert(url, tint);
                }
                Event::ProxyRestored { config, password } => {
                    self.handle_proxy_restored(config, password)
                }
                Event::ProxyPasswordStored => self.handle_proxy_password_stored(),
                Event::ProxyStorageFailed(error) => {
                    let message = if self.settings.proxy_password_legacy {
                        gettext(
                            self.locale,
                            // Translators: {error} is a sentence saying why the proxy password could not be stored.
                            "{error} The original settings file is kept intact; changed preferences are not saved yet.",
                        )
                        .replace("{error}", error.proxy_message())
                    } else {
                        error.proxy_message().to_string()
                    };
                    self.toast_error(message);
                }
                Event::ProxyApplied {
                    request,
                    config,
                    result,
                } => self.handle_proxy_applied(request, config, result),
                Event::Error(message) => self.toast_error(message),
                Event::Rootlist { result } => match result {
                    Ok(rootlist) => {
                        let account_id = self.user_id().map(str::to_owned).or_else(|| {
                            if let AuthStatus::Connected { username } = &self.auth {
                                Some(username.clone())
                            } else {
                                None
                            }
                        });
                        self.rootlist = rootlist.entries;
                        self.editable_by_grant = rootlist.editable;
                        if let Some(account_id) = account_id {
                            self.rootlist_cache = Some(CachedRootlist {
                                account_id,
                                entries: self.rootlist.clone(),
                            });
                            self.session_dirty = true;
                        }
                    }
                    Err(error) => log::warn!("rootlist unavailable: {error}"),
                },
                Event::Credits { uri, request, result } => {
                    self.credits.finish(&uri, request, result);
                }
                Event::BpmKeyProgress {
                    uri,
                    request,
                    stage,
                } => self.bpm_key.progress(&uri, request, stage),
                Event::BpmKey {
                    uri,
                    request,
                    result,
                } => self.receive_bpm_key(uri, request, result),
                Event::Lyrics { uri, request, result } => self.receive_lyrics(&uri, request, result),
                Event::PlaylistCache {
                    account_id,
                    id,
                    generation,
                    cache,
                } => {
                    self.receive_playlist_cache(&account_id, &id, generation, cache);
                }
                Event::PlaylistCacheStored {
                    account_id,
                    id,
                    generation,
                    snapshot,
                    success,
                } => {
                    self.receive_playlist_cache_stored(
                        &account_id,
                        &id,
                        generation,
                        &snapshot,
                        success,
                    );
                }
                Event::LikedSongsCache {
                    account_id,
                    generation,
                    cache,
                } => {
                    self.receive_liked_cache(&account_id, generation, cache);
                }
                Event::AccountCaches {
                    account_id,
                    generation,
                    playlists,
                    home,
                } => {
                    self.receive_account_caches(&account_id, generation, playlists, home);
                }
                Event::FriendActivity { generation, result } => {
                    self.receive_friends(generation, result)
                }
                Event::UserName { id, name, image } => {
                    self.set_user_name(id.clone(), name);
                    self.set_user_image(id, image);
                }
                Event::PlayCounts { uri, result } => self.receive_play_counts(uri, result),
                Event::UpcomingReleases {
                    artist_id,
                    generation,
                    result,
                } => self.receive_upcoming(&artist_id, generation, result),
                Event::AudiobookShows(uris) => {
                    self.audiobook_shows.extend(uris);
                }
                Event::PlaylistHeader(header) => {
                    self.playlist_headers.insert(header.id.clone(), *header);
                    self.fill_blank_playlists();
                }
                Event::Radio {
                    seed,
                    generation,
                    result,
                } => self.receive_radio(&seed, generation, result),
                Event::Prerelease {
                    uri,
                    generation,
                    result,
                } => self.receive_prerelease(&uri, generation, result.map(|data| *data)),
                Event::PrereleaseSaved {
                    uri,
                    saved,
                    generation,
                    result,
                } => self.receive_prerelease_saved(&uri, saved, generation, result),
                Event::AlbumType { uri, result } => match result {
                    Ok(true) => {
                        self.confirmed_ep_albums.insert(uri);
                    }
                    Ok(false) => {}
                    Err(error) => log::debug!("album type unavailable for {uri}: {error}"),
                },
                Event::WebApp { client_id } => self.web_app = client_id,
                Event::UpdateSupport(result) => {
                    if result.is_ok()
                        && self.settings.download_updates_automatically
                        && matches!(self.updates.download, crate::updates::DownloadState::Idle)
                    {
                        self.take_update_step(HeldUpdate::Download);
                    }
                    self.updates.support = Some(result);
                }
                Event::UpdateProgress { received, total } => {
                    self.updates.download =
                        crate::updates::DownloadState::Downloading { received, total };
                }
                Event::UpdateDownloaded(result) => {
                    self.updates.download = match result {
                        Ok(prepared) => crate::updates::DownloadState::Ready(prepared),
                        Err(error) => crate::updates::DownloadState::Failed(error),
                    };
                }
                Event::UpdateInstalling(result) => match result {
                    Ok(()) => self.actions.push(Action::Quit),
                    Err(error) => {
                        self.updates.download = crate::updates::DownloadState::Failed(error)
                    }
                },
                Event::UpdateChecked { manual, result } => {
                    self.updates.checking = false;
                    match result {
                        Ok(Some(notice)) => {
                            if manual || self.updates.release.as_ref() != Some(&notice) {
                                self.toast(
                                    // Translators: {version} is a version number such as 1.4.0.
                                    gettext(self.locale, "Encore {version} is available")
                                        .replace("{version}", &notice.version.to_string()),
                                );
                            }
                            self.updates.release = Some(notice);
                            if self.settings.download_updates_automatically
                                && matches!(
                                    self.updates.download,
                                    crate::updates::DownloadState::Idle
                                )
                            {
                                self.take_update_step(HeldUpdate::Inspect);
                            }
                        }
                        Ok(None) => {
                            self.updates.release = None;
                            if manual {
                                self.toast(gettext(self.locale, "Encore is up to date"));
                            } else {
                                log::debug!("this is the newest release");
                            }
                        }
                        Err(error) if manual => {
                            self.toast_error(
                                // Translators: {error} is an error message.
                                gettext(self.locale, "Couldn't check for updates: {error}")
                                    .replace("{error}", &error.to_string()),
                            );
                        }
                        Err(error) => {
                            log::debug!("could not check for a newer release: {error}");
                        }
                    }
                }
            }
        }
    }

    fn clear_soloist_target(&mut self) {
        let Some(id) = self.soloist_device_id.take() else {
            return;
        };
        if self.selected_device.as_deref() == Some(id.as_str()) {
            self.selected_device = None;
        }
        if self
            .remote
            .as_ref()
            .and_then(|remote| remote.state.device.as_ref())
            .and_then(|device| device.id.as_deref())
            == Some(id.as_str())
        {
            self.remote = None;
            self.remote_poll_seq.invalidate();
            self.remote_poll_pending = false;
        }
    }

    fn on_soloist(&mut self, update: crate::soloist::Update) {
        use crate::soloist::{Status, Update};
        match update {
            Update::Status(status) => {
                let ready = matches!(status, Status::Ready { .. });
                if matches!(status, Status::Ready { .. } | Status::Pairing { .. }) { self.soloist_key.clear(); }
                if !ready {
                    self.clear_soloist_target();
                    self.backend.send(Command::SoloistDevice(None));
                }
                if let Status::Ready { version, .. } = &status && self.soloist_update.as_ref() == Some(version) { self.soloist_update = None; }
                if matches!(status, Status::Ready { .. } | Status::Off | Status::Failed(_) | Status::NeedsKey | Status::Pairing { .. }) { self.soloist_changing_output = false; }
                self.soloist_status = status;
                if ready {
                    self.devices_fetched_at = None;
                    self.refresh_devices();
                }
            }
            Update::Changed { queue } => {
                if self.soloist_device_id.is_some() {
                    self.remote_pushed(SOLOIST_PUSH_DELAY);
                    if queue { self.queue_sync.fetched_at = None; }
                }
            }
            // Only a running player moves; one turned off since stays off.
            Update::OutputMoved { playing } => if matches!(self.soloist_status, Status::Ready { .. } | Status::Pairing { .. }) {
                self.on_soloist(Update::Status(Status::Starting));
                self.soloist_changing_output = true;
                // Reselected only when it was playing: an idle Soloist must not
                // take over what another device is playing.
                self.soloist_select |= playing;
                self.soloist_resume_play = playing;
            },
            Update::Volume(level) => {
                if self.settings.soloist_volume != Some(level) {
                    self.settings.soloist_volume = Some(level);
                    self.mark_settings_dirty();
                }
            }
            Update::UpdateReady(version) => self.soloist_update = Some(version),
            Update::UpdateFailed => self.toast_error(gettext(self.locale, "Soloist could not download its renewal. It will retry tomorrow; the current build is still installed.")),
        }
    }

    fn bind_soloist_device(&mut self) {
        let crate::soloist::Status::Ready { name, .. } = &self.soloist_status else {
            return;
        };
        // Authenticated Web API discovery proves the paired player belongs to
        // the account signed in here. Reject ambiguous names and missing IDs.
        let matching: Vec<_> = self
            .devices
            .iter()
            .filter(|device| device.name == *name && device.id.is_some())
            .collect();
        let device = (matching.len() == 1).then(|| matching[0].clone());
        let newly_bound = self.soloist_device_id.is_none();
        self.soloist_device_id = device.as_ref().and_then(|device| device.id.clone());
        self.backend.send(Command::SoloistDevice(device));
        if newly_bound && let Some(id) = self.soloist_device_id.clone() {
            let resume = std::mem::take(&mut self.soloist_resume_play);
            if std::mem::take(&mut self.soloist_select) && !self.hybrid_owned() {
                let play = resume || self.now_playing().is_some_and(|now| now.playing);
                self.transfer_remote(id, play);
            } else if !self.local.is_active()
                && self.selected_device.is_none()
                && self
                    .remote_fresh()
                    .is_none_or(|remote| !remote.state.is_playing)
            {
                self.selected_device = Some(id);
            }
            self.poll_remote_soon();
        }
    }

    fn handle_auth(&mut self, status: AuthStatus) {
        match &status {
            AuthStatus::Connected { .. } => {
                self.sign_in_url = None;
                if self.settings.soloist_enabled {
                    self.backend
                        .send(Command::SoloistVolume(self.settings.soloist_volume));
                    self.backend.send(Command::Soloist {
                        enabled: true,
                        key: None,
                    });
                }
                self.reset_data();
                // `Me` follows and reads the cache, even for the same
                // account signing in again.
                self.account_caches_due = true;
                self.load_playlists();
                self.ensure_loaded(self.page().clone());
                self.poll_remote(true);
            }
            AuthStatus::WaitingForBrowser { url } => self.sign_in_url = Some(url.clone()),
            AuthStatus::SignedOut => {
                self.playlist_link_signed_out();
                if self.hybrid_owned() {
                    self.hybrid_pause_for_signout();
                }
                self.soloist_key.clear();
                self.soloist_device_id = None;
                self.soloist_status = crate::soloist::Status::Off;
                self.soloist_update = None;
                self.soloist_select = false;
                self.soloist_changing_output = false;
                self.soloist_resume_play = false;
                self.audio_key_banner = false;
                self.audio_key_banner_closed = false;
                self.uploaded_covers.clear();
                self.sign_in_url = None;
                self.web_app = None;
                self.user = None;
                self.premium_notice_shown = false;
                self.local = LocalState::default();
                self.local_ready = false;
                self.local_device_id = None;
                self.local_playback = LocalPlayback::Unavailable;
                self.remote = None;
                self.rootlist.clear();
                self.rootlist_cache = None;
                self.device_history = Default::default();
                self.editable_by_grant.clear();
                self.account_caches_due = false;
                self.session_dirty = true;
                self.reset_data();
            }
            AuthStatus::Failed(message) => {
                self.sign_in_url = None;
                self.toast_error(message.clone());
            }
            // The sign-in screen explains it; a toast would say it twice.
            AuthStatus::Refused(_) => self.sign_in_url = None,
            _ => {}
        }
        self.auth = status;
    }

    /// Retries the Home shelf when local playback becomes ready after Home.
    fn handle_playback(&mut self, status: LocalPlayback) {
        match &status {
            LocalPlayback::Ready { device_id } => {
                self.local_device_id = Some(device_id.clone());
                let became_ready = !self.local_ready;
                self.local_ready = true;
                if became_ready
                    && self.home.requested
                    && (!self.home.made_for_you_personalized
                        || !self.home.made_for_you_session_requested)
                {
                    self.load_made_for_you(false);
                }
                if became_ready {
                    self.retry_missing_lyrics();
                    self.reread_playlists_over_session();
                    // The session reads Spotify's own feed of new releases,
                    // which the Web API stand-in only approximates.
                    if self.home.requested {
                        self.load_new_releases();
                    }
                    self.load_hidden_songs();
                }
                self.replay_queued_play();
            }
            LocalPlayback::Unavailable => {
                self.local_ready = false;
                self.local_device_id = None;
            }
            LocalPlayback::Failed(message) => {
                self.local_ready = false;
                if self.queued_play.take().is_some() {
                    self.clear_play_pending();
                    self.holds.intent.clear();
                }
                self.toast_error(
                    // Translators: {error} is an error message from the playback engine.
                    gettext(self.locale, "Local playback: {error}").replace("{error}", message),
                );
            }
            LocalPlayback::Authorizing => {
                if !matches!(self.local_playback, LocalPlayback::Authorizing) {
                    self.toast(gettext(
                        self.locale,
                        "Opening your browser to set up local playback",
                    ));
                }
            }
            LocalPlayback::Connecting | LocalPlayback::WaitingForNetwork => {}
        }
        self.local_playback = status;
    }

    /// Whether the playlist list still waits for an answer, or failed to
    /// get one and is to be asked again.
    fn playlists_unsettled(&self) -> bool {
        self.library.playlists.needs_load()
            || self.library.playlists_retry_at.is_some()
            || self.library.playlists_loading_since.is_some()
    }

    /// Local playback's session reads the whole library without the shared
    /// app's quota. When it comes up while the list still waits on the Web
    /// API, perhaps behind a rate limit, or failed there, the list is read
    /// again through it (#698, #816).
    fn reread_playlists_over_session(&mut self) {
        if self.is_connected() && self.playlists_unsettled() {
            self.load_playlists();
        }
    }

    fn on_network_restored(&mut self) {
        self.retry_missing_lyrics();
        if !self.is_connected() {
            return;
        }
        if self.playlists_unsettled() {
            self.load_playlists();
        }
        let page = self.page().clone();
        match page {
            Page::Home => {
                // A failed answer may have left cached shelves showing.
                let incomplete = self.home.recently_played.get().is_none()
                    || self.home.top_artists.get().is_none()
                    || self.home.top_tracks.get().is_none()
                    || self.home.refresh_failed;
                if incomplete {
                    self.load_home(true);
                }
            }
            Page::TopSongs => {
                if self.home.top_songs.get().is_none() {
                    self.load_top_songs(true);
                }
            }
            Page::NewReleases => {
                if self.home.new_release_tracks.get().is_none() {
                    self.load_new_release_page(true);
                }
            }
            Page::MixedPlaylist(_) | Page::SoundCloud(_) | Page::SoundCloudLikes => {}
            Page::Group => self.open_group_feed(),
            Page::Search => {}
            Page::LikedSongs => {
                if !self.liked_songs.cache_checked {
                    self.ensure_liked_songs();
                } else if !self.library.liked.loaded_once || self.library.liked.error.is_some() {
                    self.library.liked.error = None;
                    self.load_more(Page::LikedSongs);
                }
            }
            Page::Albums => {
                if !self.library.albums.loaded_once || self.library.albums.error.is_some() {
                    self.library.albums.error = None;
                    self.load_more(Page::Albums);
                }
            }
            Page::Artists => {
                if !self.library.artists.loaded_once || self.library.artists.error.is_some() {
                    self.library.artists.error = None;
                    self.load_more(Page::Artists);
                }
            }
            Page::Podcasts => {
                if !self.library.shows.loaded_once || self.library.shows.error.is_some() {
                    self.library.shows.error = None;
                    self.load_more(Page::Podcasts);
                }
            }
            Page::Episodes => {
                if !self.library.episodes.loaded_once || self.library.episodes.error.is_some() {
                    self.library.episodes.error = None;
                    self.load_more(Page::Episodes);
                }
            }
            Page::Playlist(id) => {
                let incomplete = match self.playlist_pages.get(&id) {
                    None => true,
                    Some(page) => {
                        page.playlist.needs_load()
                            || !page.items.loaded_once
                            || page.items.error.is_some()
                    }
                };
                if incomplete {
                    if let Some(page) = self.playlist_pages.get_mut(&id) {
                        page.items.error = None;
                    }
                    self.ensure_loaded(Page::Playlist(id));
                }
            }
            Page::Album(id) => {
                let incomplete = match self.album_pages.get(&id) {
                    None => true,
                    Some(page) => {
                        page.album.needs_load()
                            || !page.tracks.loaded_once
                            || page.tracks.error.is_some()
                    }
                };
                if incomplete {
                    if let Some(page) = self.album_pages.get_mut(&id) {
                        page.tracks.error = None;
                    }
                    self.ensure_loaded(Page::Album(id));
                }
            }
            Page::Artist(id) => {
                let incomplete = match self.artist_pages.get(&id) {
                    None => true,
                    Some(page) => {
                        let filter = page.filter;
                        let albums_need = page
                            .albums
                            .get(filter.groups())
                            .is_none_or(|list| !list.loaded_once || list.error.is_some());
                        page.artist.needs_load() || albums_need || page.related.needs_load()
                    }
                };
                if incomplete {
                    if let Some(page) = self.artist_pages.get_mut(&id) {
                        let filter = page.filter;
                        if let Some(list) = page.albums.get_mut(filter.groups()) {
                            list.error = None;
                        }
                    }
                    self.ensure_loaded(Page::Artist(id));
                }
            }
            Page::Show(id) => {
                let incomplete = match self.show_pages.get(&id) {
                    None => true,
                    Some(page) => {
                        page.show.needs_load()
                            || !page.episodes.loaded_once
                            || page.episodes.error.is_some()
                    }
                };
                if incomplete {
                    if let Some(page) = self.show_pages.get_mut(&id) {
                        page.episodes.error = None;
                    }
                    self.ensure_loaded(Page::Show(id));
                }
            }
            Page::Radio(seed) => {
                let incomplete = self
                    .radio_pages
                    .get(&seed)
                    .is_none_or(|page| page.songs.needs_load());
                if incomplete {
                    self.ensure_loaded(Page::Radio(seed));
                }
            }
            Page::Queue => {
                if self.queue.needs_load() {
                    self.refresh_queue(true);
                }
            }
            Page::Settings => {}
        }
    }

    /// Clears account data while preserving request serials that reject late answers.
    fn reset_data(&mut self) {
        self.reset_youtube();
        // A duplicate question names the signed-out account's playlists.
        self.duplicate_prompts.clear();
        if matches!(self.dialog, Some(Dialog::ConfirmPlaylistDuplicates { .. })) {
            self.dialog = None;
        }
        self.holds.remote_volume = None;
        self.local_transfer_sequence = None;
        self.queue_start_pending = None;
        self.pending_album_queues.clear();
        self.pending_queue_batches.clear();
        self.last_album_queue.clear();
        self.cover_uploads.clear();
        self.uploaded_covers.clear();
        // Pages still on their way belong to the signed-out account's load.
        self.library = Library {
            playlists_generation: self.library.playlists_generation,
            ..Library::default()
        };
        self.liked_songs = crate::liked::LikedSongs::default();
        self.liked_recheck_at = None;
        // Friends belong to the signed-out account; an answer still on its
        // way is dropped.
        self.friends = Loadable::NotLoaded;
        self.reset_track_details();
        self.friends_in_flight = false;
        self.friends_fetched_at = None;
        self.friends_generation.invalidate();
        // Answers still on their way belong to the signed-out account's
        // Home.
        self.home = HomeData {
            generation: self.home.generation,
            top_songs_generation: self.home.top_songs_generation,
            top_tracks_generations: [
                self.home.top_tracks_generations[0] + 1,
                self.home.top_tracks_generations[1] + 1,
                self.home.top_tracks_generations[2] + 1,
            ],
            top_songs_generations: [
                self.home.top_songs_generations[0] + 1,
                self.home.top_songs_generations[1] + 1,
                self.home.top_songs_generations[2] + 1,
            ],
            made_for_you_generation: self.home.made_for_you_generation,
            new_releases_generation: self.home.new_releases_generation,
            new_release_tracks_generation: self.home.new_release_tracks_generation,
            ..HomeData::default()
        };
        self.playlist_pages.clear();
        self.album_pages.clear();
        self.hidden_songs.clear();
        self.hidden_songs_revision = self.hidden_songs_revision.wrapping_add(1);
        self.hidden_songs_requested = false;
        self.prerelease.cancel();
        self.artist_pages.clear();
        self.show_pages.clear();
        self.album_types_requested.clear();
        self.audiobook_shows.clear();
        self.audiobooks_requested.clear();
        self.playlist_headers.clear();
        self.playlist_headers_requested.clear();
        self.confirmed_ep_albums.clear();
        self.saved.clear();
        self.saved_pending.clear();
        self.track_recordings.clear();
        self.recording_uris.clear();
        self.playlist_availability.clear();
        self.saved_recordings.clear();
        self.saved_writes.clear();
        self.queue = Loadable::NotLoaded;
        self.queue_sync.shuffle_pending.clear();
        self.queue_sync.reorder_pending.clear();
        self.queue_sync.removed.clear();
        self.devices.clear();
        self.control_devices_stale = true;
        self.devices_fetched_at = None;
        self.search.results = Loadable::NotLoaded;
        self.search.soundcloud = Loadable::NotLoaded;
        self.search.soundcloud_pending = false;
        self.search.soundcloud_request += 1;
        self.search.committed.clear();
        self.search.committed_run = None;
        self.search.typed_entry = None;
        self.search.serial += 1;
        self.search.catalogue_pending = false;
        self.search.error = None;
        self.table_rows.clear();
        self.page_used.clear();
        self.track_used.clear();
        self.copied_songs.clear();
        self.pending_pastes.clear();
        if self.hybrid_owned() {
            self.project_hybrid();
        }
    }

    /// Drop table-row caches whose pages are gone, and cap what remains.
    pub fn retain_table_rows(&mut self, current: &Page) {
        const MAX_TABLE_ROW_CACHES: usize = 2;
        self.table_rows.retain(|page, _| {
            page == current
                || match page {
                    Page::Playlist(id) => self.playlist_pages.contains_key(id),
                    Page::Album(id) => self.album_pages.contains_key(id),
                    Page::LikedSongs | Page::TopSongs | Page::NewReleases => true,
                    _ => false,
                }
        });
        if self.table_rows.len() <= MAX_TABLE_ROW_CACHES {
            return;
        }
        let mut keep = HashSet::from([current.clone()]);
        if let Some(page) = self.history.get(self.history_index) {
            keep.insert(page.clone());
        }
        if self.history_index > 0
            && let Some(page) = self.history.get(self.history_index - 1)
        {
            keep.insert(page.clone());
        }
        self.table_rows.retain(|page, _| keep.contains(page));
        while self.table_rows.len() > MAX_TABLE_ROW_CACHES {
            let drop = self
                .table_rows
                .keys()
                .find(|page| *page != current)
                .cloned();
            match drop {
                Some(page) => {
                    self.table_rows.remove(&page);
                }
                None => break,
            }
        }
    }

    pub fn table_rows_retained_bytes(&self) -> usize {
        self.table_rows
            .values()
            .map(TableRowsCache::retained_bytes)
            .sum()
    }

    fn handle_local(&mut self, state: LocalState) {
        if self.hybrid_owned() {
            let held = self.held_local_volume(state.volume);
            self.local = state;
            if let Some(volume) = held {
                self.local.volume = volume;
            } else if self.settings.volume != self.local.volume {
                self.settings.volume = self.local.volume;
                self.settings_dirty = true;
            }
            self.frame_now = None;
            return;
        }
        if self
            .local_transfer_sequence
            .is_some_and(|sequence| sequence != state.track_sequence)
        {
            self.local_transfer_sequence = None;
        }
        if state.track_sequence != self.local.track_sequence
            && matches!(self.target(), Target::Local)
        {
            self.stats_finish_listening();
            self.listening = None;
        }
        let track_changed =
            state.track != self.local.track || state.track_sequence != self.local.track_sequence;
        let reconnected = state.connected && !self.local.connected;
        if state.shuffle != self.local.shuffle && !self.holds.shuffle_echo.is_active() {
            // Accept shuffle changes made by another client.
            self.shuffle_wanted = state.shuffle;
        }
        if state.playback != self.local.playback {
            self.holds.playing.clear();
            if matches!(state.playback, Playback::Playing | Playback::Loading) {
                self.clear_play_pending();
            }
        }
        if state.track != self.local.track {
            self.clear_play_pending();
        }
        self.reconcile_local_track_intent(
            track_changed,
            state.track.as_ref().map(|track| track.uri.as_str()),
        );
        let held_volume = self.held_local_volume(state.volume);
        if held_volume.is_none() && state.volume != self.settings.volume {
            self.settings.volume = state.volume;
            self.settings_dirty = true;
        }
        if state.seek_sequence != self.local.seek_sequence || track_changed {
            self.holds.local_position.clear();
        }
        if state.seek_sequence != self.local.seek_sequence
            && let Some(controls) = &self.media_controls
        {
            controls.seeked(Duration::from_millis(u64::from(state.position_ms)));
        }
        if let Some(error) = &state.error
            && self.local.error.as_deref() != Some(error.as_str())
        {
            if error == crate::player::AUDIO_KEY_REFUSED && !self.audio_key_banner_closed {
                // The banner explains it and says what still works.
                self.audio_key_banner = true;
            } else {
                self.toast_error(engine_error_text(self.locale, error));
            }
            // One unavailable track is Spotify's catalogue; several in a
            // row is the session's audio-key service gone bad, which
            // leaves librespot feeding the decoder encrypted bytes and
            // skipping through the whole album. A fresh session cures it.
            if error.starts_with("This item isn't available") {
                let now = Instant::now();
                self.unavailable_at
                    .retain(|at| now.duration_since(*at) < Duration::from_secs(20));
                self.unavailable_at.push(now);
                if self.unavailable_at.len() >= 3
                    && self
                        .last_unavailable_reconnect
                        .is_none_or(|at| at.elapsed() > Duration::from_secs(60))
                {
                    self.unavailable_at.clear();
                    self.last_unavailable_reconnect = Some(now);
                    self.backend.send(Command::Reconnect);
                    self.toast(gettext(
                        self.locale,
                        "Spotify audio disconnected. Reconnecting local playback",
                    ));
                }
            }
        }
        if let Some(seed) = autoplay_seed(
            self.local_list.as_deref(),
            // Listening together, the session says what comes next.
            self.settings.autoplay && !self.live.together(),
            &self.local,
            &state,
        ) {
            // A friend's share Jev picked carries the session on, and
            // Spotify's autoplay follows it in turn.
            let seed = continue_from(seed, self.group_pick.take());
            log::info!("the list ended; playing what Spotify follows {seed} with");
            self.local_list = None;
            self.backend.player(PlayerCommand::Load(LoadSpec {
                context_uri: Some(seed),
                play: true,
                autoplay: true,
                ..LoadSpec::default()
            }));
        }
        // Another device may have taken over while the last poll still
        // names this one.
        if self.local.is_active() && !state.is_active() {
            self.poll_remote_soon();
        }
        self.local = state;
        if self.local.playback == Playback::Playing
            && !self.local.loading
            && self.local.error.is_none()
        {
            // A song plays here again: the next refusal is news.
            self.audio_key_banner = false;
            self.audio_key_banner_closed = false;
        }
        if let Some(volume) = held_volume {
            self.local.volume = volume;
        }
        if track_changed {
            self.frame_now = None;
            self.ask_group_pick();
            self.on_now_playing_changed();
            if self.show_lyrics_panel || self.lyrics.fullscreen.is_some() {
                // Metadata can arrive without changing the URI or occurrence.
                self.request_lyrics();
            }
        }
        if reconnected {
            self.replay_queued_play();
            // Retry names requested before the session connected.
            let unresolved: Vec<String> = self
                .user_names
                .iter()
                .filter(|(_, name)| name.is_none())
                .map(|(id, _)| id.clone())
                .collect();
            for id in &unresolved {
                self.user_names.remove(id);
            }
            self.request_user_names(unresolved);
        }
    }

    /// Loads details for the remembered track before playback starts.
    fn request_resume_track(&mut self) {
        if self.hybrid_owned() {
            return;
        }
        if self.now_playing_live().is_some() {
            return;
        }
        let Some(uri) = self.resume_track.clone() else {
            return;
        };
        // Episodes are not in the track endpoint; the preview skips them.
        if !uri.starts_with("spotify:track:") {
            return;
        }
        let Some(id) = util::uri_id(&uri).map(str::to_string) else {
            return;
        };
        if self.track_cache.contains_key(&id) {
            self.track_used.insert(id, Instant::now());
            return;
        }
        if !self.track_requests.insert(id.clone()) {
            return;
        }
        self.backend.api(ApiRequest::Track { id });
    }

    /// Whether the player bar shows the remembered track without live playback.
    fn resume_only(&self) -> bool {
        self.resume_track.is_some() && self.now_playing_live().is_none()
    }

    /// Loads the remembered context so Previous and Next work before playback.
    fn ensure_resume_context_loaded(&mut self) {
        if !self.resume_only() {
            return;
        }
        let Some(context) = self.resume_context.clone() else {
            return;
        };
        if self.context_track_uris(&context).is_some() {
            return;
        }
        if let Some(page) = Page::decode(&Self::context_page(&context)) {
            self.ensure_loaded(page);
        }
    }

    /// Where the playing songs come from, for the queue's header: the
    /// playlist, album, artist, or podcast with its page, Liked Songs, or
    /// a song radio as plain text because a station has no page. A context
    /// whose name has not loaded is still named by kind so it can open.
    pub fn playing_from(&self) -> Option<PlayingFrom> {
        if self.hybrid_owned() {
            return self.hybrid_playing_from();
        }
        let context = self.playing_context_uri()?;
        if context.ends_with(":collection") {
            return Some(PlayingFrom {
                name: gettext(self.locale, "Liked Songs").into_owned(),
                page: Some(Page::LikedSongs),
            });
        }
        if context.starts_with("spotify:station:") {
            return Some(PlayingFrom {
                name: self
                    .station_name(&context)
                    .unwrap_or_else(|| gettext(self.locale, "Radio").into_owned()),
                page: util::station_seed(&context).map(Page::Radio),
            });
        }
        let kind = util::uri_kind(&context)?;
        let id = util::uri_id(&context)?.to_string();
        let (name, page) = match kind {
            "playlist" => {
                let name = self
                    .library_entry(&id)
                    .map(|playlist| playlist.name.clone())
                    .or_else(|| {
                        self.playlist_pages
                            .get(&id)
                            .and_then(|page| page.playlist.get())
                            .map(|playlist| playlist.name.clone())
                    });
                (
                    name.unwrap_or_else(|| gettext(self.locale, "Playlist").into_owned()),
                    Page::Playlist(id),
                )
            }
            "album" => {
                let name = self
                    .album_pages
                    .get(&id)
                    .and_then(|page| page.album.get())
                    .map(|album| album.name.clone())
                    .or_else(|| {
                        self.now_playing()
                            .filter(|now| now.album_id.as_deref() == Some(id.as_str()))
                            .map(|now| now.album_name)
                    });
                (
                    name.unwrap_or_else(|| gettext(self.locale, "Album").into_owned()),
                    Page::Album(id),
                )
            }
            "artist" => {
                let name = self
                    .artist_pages
                    .get(&id)
                    .and_then(|page| page.artist.get())
                    .map(|artist| artist.name.clone())
                    .or_else(|| {
                        self.now_playing().and_then(|now| {
                            now.artists
                                .into_iter()
                                .find(|artist| artist.id.as_deref() == Some(id.as_str()))
                                .map(|artist| artist.name)
                        })
                    });
                (
                    name.unwrap_or_else(|| gettext(self.locale, "Artist").into_owned()),
                    Page::Artist(id),
                )
            }
            "show" => {
                let name = self
                    .show_pages
                    .get(&id)
                    .and_then(|page| page.show.get())
                    .map(|show| show.name.clone())
                    .or_else(|| {
                        self.library
                            .shows
                            .items
                            .iter()
                            .find(|saved| saved.show.id == id)
                            .map(|saved| saved.show.name.clone())
                    });
                (
                    name.unwrap_or_else(|| gettext(self.locale, "Podcast").into_owned()),
                    Page::Show(id),
                )
            }
            _ => return None,
        };
        Some(PlayingFrom {
            name,
            page: Some(page),
        })
    }

    /// "<Name> Radio" for a station whose seed's name is known.
    fn station_name(&self, context: &str) -> Option<String> {
        self.radio_name(&util::station_seed(context)?)
    }

    /// Encodes a context as a value accepted by `Page::decode`.
    fn context_page(context_uri: &str) -> String {
        if context_uri.ends_with(":collection") {
            return "liked".to_owned();
        }
        match (util::uri_kind(context_uri), util::uri_id(context_uri)) {
            (Some(kind), Some(id)) => format!("{kind}:{id}"),
            _ => String::new(),
        }
    }

    /// Moves the paused remembered track within its context without playing.
    /// Returns `false` when the context is unavailable.
    fn step_resume(&mut self, forward: bool) -> bool {
        let Some(context) = self.resume_context.clone() else {
            return false;
        };
        let Some(uris) = self.context_track_uris(&context) else {
            return false;
        };
        let current = self.resume_track.clone().unwrap_or_default();
        let next = if self.shuffle_wanted && forward {
            // Preserve shuffle behavior before playback resumes.
            let choices: Vec<&String> = uris.iter().filter(|uri| **uri != current).collect();
            if choices.is_empty() {
                return false;
            }
            choices[rand::random_range(0..choices.len())].clone()
        } else {
            let Some(index) = uris.iter().position(|uri| *uri == current) else {
                return false;
            };
            let last = uris.len() - 1;
            let target = match (forward, index) {
                (true, i) if i == last => 0,
                (true, i) => i + 1,
                (false, 0) => last,
                (false, i) => i - 1,
            };
            uris[target].clone()
        };
        self.cache_track_from_context(&context, &next);
        self.resume_track = Some(next);
        self.resume_position_ms = 0;
        self.session_dirty = true;
        true
    }

    /// Caches track details from a loaded context for immediate display.
    fn cache_track_from_context(&mut self, context_uri: &str, uri: &str) {
        let Some(id) = util::uri_id(uri) else {
            return;
        };
        if self.track_cache.contains_key(id) {
            self.track_used.insert(id.to_owned(), Instant::now());
            return;
        }
        let found = if let Some(pid) = context_uri.strip_prefix("spotify:playlist:") {
            self.playlist_pages.get(pid).and_then(|page| {
                page.items
                    .items
                    .iter()
                    .find_map(|item| match item.playable() {
                        Some(PlayableItem::Track(track)) if track.uri == uri => Some(track.clone()),
                        _ => None,
                    })
            })
        } else if let Some(aid) = context_uri.strip_prefix("spotify:album:") {
            self.album_pages.get(aid).and_then(|page| {
                page.tracks
                    .items
                    .iter()
                    .find(|track| track.uri == uri)
                    .cloned()
            })
        } else if context_uri.ends_with(":collection") {
            self.library
                .liked
                .items
                .iter()
                .find(|item| item.track.uri == uri)
                .map(|item| item.track.clone())
        } else {
            None
        };
        if let Some(track) = found {
            self.remember_track_recording(&track);
            self.track_cache.insert(id.to_owned(), track);
            self.track_used.insert(id.to_owned(), Instant::now());
        }
    }

    /// Older playlist caches predate recording identities. Once the current
    /// track supplies an ISRC, refresh only plausible aliases so Spotify can
    /// confirm which market-specific URI is the same recording.
    fn request_recording_candidates(&mut self, track: &Track) {
        if util::uri_kind(&track.uri) != Some("track") || track.recording_key().is_none() {
            return;
        }
        let mut candidates = HashSet::new();
        for page in self.playlist_pages.values() {
            for item in &page.items.items {
                let Some(PlayableItem::Track(candidate)) = item.playable() else {
                    continue;
                };
                if util::uri_kind(&candidate.uri) == Some("track")
                    && same_recording_hint(track, candidate)
                    && let Some(id) = candidate.id.as_ref()
                    && self
                        .track_cache
                        .get(id)
                        .is_none_or(|known| known.recording_key().is_none())
                {
                    candidates.insert(id.clone());
                }
            }
        }
        for id in candidates {
            if self.track_requests.insert(id.clone()) {
                self.backend.api(ApiRequest::Track { id });
            }
        }
    }

    /// When the last song of a list starts, asks Jev, through the group,
    /// which friend's share should carry the session on once it ends. See
    /// [`crate::friends::pick`].
    fn ask_group_pick(&mut self) {
        use crate::friends::pick::{RECENT, Song, candidates};
        let Some(track) = self.local.track.as_ref() else {
            return;
        };
        let Some(list) = self.local_list.as_deref() else {
            return;
        };
        if !self.settings.autoplay
            || self.live.together()
            || self.offline
            || list.last() != Some(&track.uri)
            || self
                .group_pick
                .as_ref()
                .is_some_and(|(seed, _)| *seed == track.uri)
        {
            return;
        }
        let Some(me) = self.friends_feed.profile.as_ref() else {
            return;
        };
        let skip: Vec<&str> = list.iter().map(String::as_str).collect();
        let candidates = candidates(&self.friends_feed.posts, &me.user_id, &skip);
        if candidates.len() < 2 {
            return;
        }
        let mut recent = vec![Song::new(
            &track.title,
            track.artists.iter().map(|a| a.name.as_str()),
        )];
        recent.extend(
            self.plays
                .plays()
                .iter()
                .filter(|play| play.track.uri != track.uri)
                .take(RECENT - 1)
                .map(|play| {
                    Song::new(
                        &play.track.name,
                        play.track.artists.iter().map(|a| a.name.as_str()),
                    )
                }),
        );
        recent.retain(|song| !song.title.is_empty());
        if recent.is_empty() {
            return;
        }
        self.group_pick = Some((track.uri.clone(), None));
        self.backend.send(Command::GroupPick {
            seed: track.uri.clone(),
            recent,
            candidates,
        });
    }

    fn on_now_playing_changed(&mut self) {
        if self.hybrid_owned() {
            return;
        }
        // Queue consumption and saved session state follow confirmed playback,
        // not the song shown optimistically while a command is still pending.
        let Some(now) = self.now_playing_live() else {
            return;
        };
        let same_uri = self.last_now_playing_uri.as_deref() == Some(now.uri.as_str());
        let new_occurrence =
            now.local && self.last_now_playing_sequence != self.local.track_sequence;
        if same_uri && !new_occurrence {
            return;
        }
        // A new track is a new resume point.
        self.session_dirty = true;
        let queue_already_updated =
            self.queue_start_pending.take().as_ref() == Some(&self.target());
        let repeating = same_uri && new_occurrence && now.repeat == RepeatMode::Track;
        // Restore the saved queue only when the remembered track resumes.
        if !self.resume_queue.is_empty() {
            let queued = std::mem::take(&mut self.resume_queue);
            self.session_dirty = true;
            if now.local && self.resume_track.as_deref() == Some(now.uri.as_str()) {
                for uri in queued {
                    self.manual_queue.push(uri.clone());
                    // Spotify's queue refuses local files; the engine
                    // queues them itself.
                    if uri.starts_with(LOCAL_URI_PREFIX) {
                        self.backend.player(PlayerCommand::AddToQueue(uri));
                        continue;
                    }
                    self.backend.api(ApiRequest::AddToQueue {
                        uri,
                        device_id: self.local_device_id.clone(),
                        label: String::new(),
                    });
                }
            }
        }
        // A context load can start the same song as the manual queue's head
        // without consuming that queued copy. Explicit skips have already
        // consumed their rows; only an unrequested advance consumes one here.
        if !queue_already_updated && !repeating {
            self.consume_manual_queue_head(&now.uri);
        }
        if !queue_already_updated
            && !repeating
            && let Loadable::Loaded(queue) = &mut self.queue
        {
            let accounted = queue
                .currently_playing
                .as_ref()
                .is_some_and(|item| item.uri() == now.uri)
                && !(same_uri && new_occurrence);
            if !accounted
                && queue
                    .queue
                    .first()
                    .is_some_and(|item| item.uri() == now.uri)
            {
                let item = queue.queue.remove(0);
                queue.currently_playing = Some(item);
            }
        }
        self.last_now_playing_uri = Some(now.uri.clone());
        if now.local {
            self.last_now_playing_sequence = self.local.track_sequence;
        }
        self.resume_context = self.playing_context_uri();
        self.resume_track = Some(now.uri.clone());
        self.resume_position_ms = 0;
        if now.local
            && util::uri_kind(&now.uri) == Some("track")
            && !now.is_episode
            && let Some(id) = &now.id
            && !self.track_cache.contains_key(id)
            && self.track_requests.insert(id.clone())
        {
            self.backend.api(ApiRequest::Track { id: id.clone() });
        }
        self.request_contains(vec![now.uri.clone()]);
        if let Some(url) = now.art_small.or(now.art_url) {
            self.tint_for(Some(&url));
        }
        if matches!(self.page(), Page::Queue)
            || self.show_queue_panel
            || (self.settings.winamp_window && self.settings.playlist_open)
        {
            self.refresh_queue(true);
        }
        if self.show_lyrics_panel || self.lyrics.fullscreen.is_some() {
            // Fullscreen shows lyrics without the panel flag when the
            // queue column is open; a track change must refresh them.
            self.request_lyrics();
        }
    }

    /// Asks what friends last played, unless an answer is on the way. The
    /// panel keeps showing the last answer meanwhile.
    fn refresh_friends(&mut self) {
        if self.friends_in_flight {
            return;
        }
        self.friends_in_flight = true;
        if !matches!(self.friends, Loadable::Loaded(_)) {
            self.friends = Loadable::Loading;
        }
        self.backend
            .send(Command::FriendActivity(self.friends_generation.current()));
    }

    /// A failed refresh keeps the friends already shown; only a first read
    /// that fails says so.
    fn receive_friends(
        &mut self,
        generation: u64,
        result: Result<Vec<crate::session_reads::FriendActivity>, String>,
    ) {
        if !self.friends_generation.is_current(generation) {
            return;
        }
        self.friends_in_flight = false;
        self.friends_fetched_at = Some(Instant::now());
        match result {
            Ok(friends) => self.friends = Loadable::Loaded(friends),
            Err(error) => {
                if !matches!(self.friends, Loadable::Loaded(_)) {
                    self.friends = Loadable::Failed(error);
                }
            }
        }
    }

    /// Asks for the playing track's lyrics unless they are here or on the
    /// way. Podcasts have no lyrics to ask for.
    pub fn request_lyrics(&mut self) {
        let Some(now) = self.now_playing() else {
            self.clear_lyrics();
            return;
        };
        let query = crate::lyrics::Query {
            artist: now
                .artists
                .first()
                .map(|artist| artist.name.clone())
                .unwrap_or_default(),
            title: now.title,
            album: now.album_name,
            duration_ms: now.duration_ms,
        };
        if self.lyrics.uri.as_deref() == Some(now.uri.as_str())
            && self.lyrics.query.as_ref() == Some(&query)
            && (self.offline
                || !matches!(
                    self.lyrics.loaded,
                    Loadable::NotLoaded | Loadable::Failed(_)
                ))
        {
            return;
        }
        self.lyrics.uri = Some(now.uri.clone());
        let request = self.lyrics.request.next();
        self.lyrics.query = Some(query.clone());
        self.lyrics.following = true;
        self.lyrics.line_shown = None;
        if now.is_episode || !crate::lyrics::supports_uri(&now.uri) || self.offline {
            self.backend.send(Command::CancelLyrics);
            self.lyrics.loaded = Loadable::Loaded(None);
            return;
        }
        self.lyrics.loaded = Loadable::Loading;
        let local_file = self.local_file(&now.uri).map(std::path::Path::to_path_buf);
        self.backend.send(Command::Lyrics(Box::new(LyricsRequest {
            request,
            uri: now.uri,
            query,
            local_file,
        })));
    }

    fn receive_lyrics(
        &mut self,
        uri: &str,
        request: u64,
        result: Result<Option<crate::lyrics::Lyrics>, String>,
    ) {
        if self.lyrics.request.is_current(request) && self.lyrics.uri.as_deref() == Some(uri) {
            self.lyrics.loaded = match result {
                Ok(found) => Loadable::Loaded(found),
                Err(error) => Loadable::Failed(error),
            };
        }
    }

    fn clear_lyrics(&mut self) {
        self.lyrics.request.invalidate();
        self.lyrics.uri = None;
        self.lyrics.query = None;
        self.lyrics.loaded = Loadable::NotLoaded;
        self.backend.send(Command::CancelLyrics);
    }

    fn retry_missing_lyrics(&mut self) {
        if !matches!(self.lyrics.loaded, Loadable::Loaded(Some(_))) {
            self.clear_lyrics();
            if self.show_lyrics_panel || self.lyrics.fullscreen.is_some() {
                self.request_lyrics();
            }
        }
    }

    pub(super) fn reset_track_details(&mut self) {
        self.credits.clear();
        self.frame_now = None;
        self.clear_lyrics();
        if self.show_lyrics_panel || self.lyrics.fullscreen.is_some() {
            self.request_lyrics();
        }
    }

    /// Install an invented paused song and its complete lyrics request state.
    /// This only changes in-memory demo state; no command or file write runs.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn install_demo_track_details(
        &mut self,
        track: &Track,
        lyrics: Loadable<Option<crate::lyrics::Lyrics>>,
    ) {
        self.backend.set_offline(true);
        self.offline = true;
        self.playback_owner = PlaybackOwner::SpotifyConnect;
        self.remote = None;
        self.frame_now = None;
        self.holds.intent.clear();
        self.queued_play = None;
        self.local_transfer_sequence = None;
        self.holds.local_position.clear();
        self.holds.playing.clear();
        self.local_ready = true;
        self.local_device_id = Some("local-demo".into());
        self.local_playback = LocalPlayback::Ready {
            device_id: "local-demo".into(),
        };
        self.local = LocalState {
            playback: Playback::Paused,
            track: Some(crate::player::LocalTrack {
                uri: track.uri.clone(),
                title: track.name.clone(),
                artists: track.artists.clone(),
                album: track
                    .album
                    .as_ref()
                    .map(|album| album.name.clone())
                    .unwrap_or_default(),
                art_url: track
                    .album
                    .as_ref()
                    .and_then(|album| pick_image(&album.images, 640))
                    .map(str::to_owned),
                art_small_url: track
                    .album
                    .as_ref()
                    .and_then(|album| pick_image(&album.images, 64))
                    .map(str::to_owned),
                duration_ms: track.duration_ms,
                is_episode: false,
            }),
            volume: self.settings.volume,
            ..Default::default()
        };
        if let Some(id) = &track.id {
            self.track_cache.insert(id.clone(), track.clone());
        }
        self.install_demo_lyrics(lyrics);
        self.lyrics.following = true;
        self.lyrics.line_shown = None;
    }

    /// Seed lyrics for the current demo song without changing its playback or
    /// follow position. Include the query so opening a panel reuses the fixture.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn install_demo_lyrics(&mut self, lyrics: Loadable<Option<crate::lyrics::Lyrics>>) {
        self.frame_now = None;
        let now = self.now_playing();
        self.lyrics.request.invalidate();
        self.lyrics.uri = now.as_ref().map(|now| now.uri.clone());
        self.lyrics.query = now.map(|now| crate::lyrics::Query {
            artist: now
                .artists
                .first()
                .map(|artist| artist.name.clone())
                .unwrap_or_default(),
            title: now.title,
            album: now.album_name,
            duration_ms: now.duration_ms,
        });
        self.lyrics.loaded = lyrics;
    }

    /// Pushes the Winamp window's always-on-top level to the live window.
    fn push_winamp_level(&self, ctx: &egui::Context) {
        if self.window_level_supported
            && let Some(level) =
                winamp_on_top_level(self.settings.winamp_window, self.settings.winamp_on_top)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
        }
    }

    fn tick(&mut self, ctx: &egui::Context) {
        self.remote_tick(ctx);
        // The group is read while something shows it: its page, Home's
        // shelf, the friends panel, or the sidebar's unread count.
        let feed_visible = (self.show_friends_panel
            || matches!(self.page(), Page::Group | Page::Home)
            || self.settings.sidebar_visible)
            && !self.offline
            && self.budget != crate::power::Budget::Background
            && !ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        // The saved identity is read once after sign-in, so Home and the
        // sidebar know about the group without opening it first.
        if !self.friends_feed.restored
            && !self.friends_feed.busy
            && !self.group_opened
            && !self.offline
            && self.user.is_some()
        {
            self.group_opened = true;
            self.group_restore_choice();
            self.actions
                .push(Action::Friends(crate::friends::Action::Open));
        }
        if self.friends_feed.poll_due(feed_visible) {
            self.actions
                .push(Action::Friends(crate::friends::Action::Refresh));
        }
        if feed_visible && self.friends_feed.profile.is_some() {
            ctx.request_repaint_after(Duration::from_secs(60));
        }
        self.poll_custom_themes(ctx);
        if let Some(wait) = self.window_focus(ctx.input(|input| {
            // A minimised window is away even where it keeps focus.
            let viewport = input.viewport();
            if viewport.minimized == Some(true) {
                Some(false)
            } else {
                viewport.focused
            }
        })) {
            ctx.request_repaint_after(wait);
        }
        let now = Instant::now();
        if self.winamp_level_reassert > 0 {
            self.winamp_level_reassert -= 1;
            self.push_winamp_level(ctx);
            // The window can be idle right after opening, so drive the next
            // frame to make sure the re-assert actually runs.
            if self.winamp_level_reassert > 0 {
                ctx.request_repaint();
            }
        }
        // The zoom is the main window's: a pass without a window, or in the
        // mini player at its own scale, neither applies nor saves it.
        let main_window = !self.window_hidden && !self.settings.winamp_window;
        // Each new main window takes the saved zoom; Ctrl+plus/minus is
        // remembered for the next start.
        if main_window
            && let Some(zoom) = fastframe_shell::window::keep_zoom(ctx, self.settings.zoom)
        {
            self.settings.zoom = zoom;
            self.settings_dirty = true;
        }
        self.toasts
            .retain(|toast| toast.created.elapsed() < toast.lifetime());
        // The chosen row stays marked only while its song is the current
        // one; a later return to that song may be another copy.
        if self
            .played_row
            .as_ref()
            .is_some_and(|played| self.current_track_uri().as_ref() != Some(&played.uri))
        {
            self.played_row = None;
        }

        // Not on a metered connection or without internet: the check waits
        // for a connection that will do, and checking by hand still works.
        if self.settings.check_for_updates
            && !self.offline
            && !self.downloads_wait()
            && self
                .updates
                .last_check
                .is_none_or(|at| at.elapsed() >= crate::updates::CHECK_INTERVAL)
        {
            self.check_for_updates(false);
        }
        // The step stays held while automatic downloads are off, so turning
        // them back on picks it up.
        if !self.downloads_wait()
            && self.settings.download_updates_automatically
            && matches!(self.updates.download, crate::updates::DownloadState::Idle)
            && let Some(step) = self.updates.held.take()
        {
            self.take_update_step(step);
        }

        if self.is_connected() && !self.offline {
            self.request_resume_track();
            self.ensure_resume_context_loaded();
        }

        // The spinner appears once background work outlasts the quiet
        // spell, even when nothing else repaints by then.
        if let Some(remaining) = self
            .background_work_since()
            .into_iter()
            .flatten()
            .map(|since| since.elapsed())
            .filter(|elapsed| *elapsed < BACKGROUND_QUIET)
            .map(|elapsed| BACKGROUND_QUIET - elapsed)
            .min()
        {
            ctx.request_repaint_after(remaining);
        }

        if let Some(at) = self.library.playlists_retry_at {
            if !self.is_connected() || self.offline {
                self.library.playlists_retry_at = None;
            } else if !self.network_reachable {
                // The network coming back asks again.
            } else if Instant::now() >= at {
                self.load_playlists();
            } else {
                ctx.request_repaint_after(at - Instant::now());
            }
        }

        if self.is_connected() && !self.offline {
            self.poll_remote_push_if_due();
            self.poll_remote_if_due();
            if let Some(due) = self.remote_recheck_at
                && Instant::now() >= due
            {
                self.remote_recheck_at = None;
                self.poll_remote(true);
            }
            if (self.show_devices
                || (matches!(self.soloist_status, crate::soloist::Status::Ready { .. })
                    && self.soloist_device_id.is_none()))
                && !self.devices_loading
                && self
                    .devices_fetched_at
                    .is_none_or(|at| at.elapsed() > DEVICES_FRESH)
            {
                self.refresh_devices();
            }
            let playlist_open = self.settings.winamp_window && self.settings.playlist_open;
            if (self.show_queue_panel || matches!(self.page(), Page::Queue) || playlist_open)
                && !self.queue.is_loading()
                && self
                    .queue_sync
                    .fetched_at
                    .is_none_or(|at| at.elapsed() > Duration::from_secs(20))
            {
                self.refresh_queue(false);
            }
            if self.show_friends_panel && !self.friends_in_flight {
                match self.friends_fetched_at.map(|at| at.elapsed()) {
                    Some(elapsed) if elapsed < FRIENDS_POLL => {
                        ctx.request_repaint_after(FRIENDS_POLL - elapsed);
                    }
                    _ => self.refresh_friends(),
                }
            }
            if let Some(due) = self.liked_recheck_at {
                if Instant::now() >= due && !self.liked_songs.refreshing() {
                    self.liked_recheck_at = None;
                    self.refresh_liked_songs();
                } else {
                    ctx.request_repaint_after(
                        due.saturating_duration_since(Instant::now())
                            .max(Duration::from_millis(100)),
                    );
                }
            }
            if let Some(due) = self.queue_sync.recheck_at {
                if Instant::now() >= due {
                    self.queue_sync.recheck_at = None;
                    self.refresh_queue(true);
                } else {
                    ctx.request_repaint_after(
                        (due - Instant::now()).max(Duration::from_millis(50)),
                    );
                }
            }
        }

        if let Some(typed) = self.search.typed_at {
            if typed.elapsed() >= SEARCH_DEBOUNCE {
                self.search.typed_at = None;
                let query = self.search.query.trim().to_string();
                self.run_typed_search(query);
            } else {
                ctx.request_repaint_after(SEARCH_DEBOUNCE - typed.elapsed());
            }
        }

        if self.last_eviction.elapsed() > Duration::from_secs(20) {
            self.last_eviction = now;
            self.backend.art().evict(ctx);
            self.evict_stale_pages();
        }
        self.sync_skin(ctx);
        if self.settings_dirty && self.last_settings_save.elapsed() > Duration::from_secs(2) {
            self.save_settings();
        }
        // The resume point moves while music plays, and nothing else marks the
        // session for saving then. Refresh it now and again so a session that
        // ends without a goodbye (a shutdown, a crash) resumes close by.
        if self.now_playing().is_some_and(|now| now.playing)
            && self.last_session_save.elapsed() > SESSION_REFRESH
        {
            self.session_dirty = true;
        }
        if self.session_dirty && self.last_session_save.elapsed() > Duration::from_secs(2) {
            self.save_session();
        }
    }

    /// Loads and applies the skin selected in settings.
    /// On failure, restores the active skin setting to avoid repeated retries.
    fn sync_skin(&mut self, ctx: &egui::Context) {
        if self.settings.winamp_window
            && !self.winamp.is_loading()
            && self.winamp.worn != self.settings.skin
        {
            match self.settings.skin.clone() {
                None => self.winamp.wear(None, crate::skin::Skin::builtin()),
                Some(name) => self.winamp.load(name, &self.dirs.skins_dir(), ctx),
            }
        }
        if let Some(loaded) = self.winamp.poll() {
            self.skin_loaded(loaded);
        }
    }

    /// How many frames a second the player bar's and mini player's
    /// visualizers draw now, from the user's rate and the power budget;
    /// `None` draws none.
    pub fn visualiser_fps(&self) -> Option<u32> {
        crate::power::visualiser_fps(
            self.budget,
            self.power.conditions(),
            self.settings.visualizer_fps,
        )
    }

    /// The screen rate the visualizers' frame-rate dial offers: the one
    pub fn visualiser_screen_hz(&self) -> u32 {
        match self.screen_hz {
            0 => 0,
            hz => hz,
        }
    }

    /// Creates a config folder if needed and opens it in the file manager.
    fn open_folder(&mut self, folder: std::path::PathBuf) {
        let opened = std::fs::create_dir_all(&folder).and_then(|()| crate::opener::open(&folder));
        if let Err(error) = opened {
            self.toast_error(
                // Translators: {folder} is a folder path and {error} is an error message.
                gettext(self.locale, "Couldn't open {folder}: {error}")
                    .replace("{folder}", &folder.display().to_string())
                    .replace("{error}", &error.to_string()),
            );
        }
    }

    /// Applies a loaded skin. Installed files become the selected skin.
    fn skin_loaded(&mut self, loaded: crate::winamp::Loaded) {
        match loaded.result {
            Ok(skin) => {
                self.winamp
                    .wear(Some(loaded.name.clone()), std::sync::Arc::new(skin));
                if loaded.installed {
                    self.toast(
                        // Translators: {skin} is the name of a Winamp skin.
                        gettext(self.locale, "Added {skin} skin")
                            .replace("{skin}", crate::winamp::label(&loaded.name)),
                    );
                    self.winamp.list_choices(&self.dirs.skins_dir());
                    self.settings.skin = Some(loaded.name);
                    self.settings_dirty = true;
                }
            }
            Err(error) => {
                self.toast_error(format!("{}: {error}", crate::winamp::label(&loaded.name)));
                if !loaded.installed {
                    self.settings.skin = self.winamp.worn.clone();
                    self.settings_dirty = true;
                }
            }
        }
    }

    /// Sends equalizer settings to the player and marks them for saving.
    fn push_eq(&mut self) {
        if let Ok(mut shared) = self.winamp.eq.lock() {
            *shared = eq_settings(&self.settings);
        }
        self.settings_dirty = true;
    }

    /// Note that a setting changed, so the file is saved shortly.
    pub fn mark_settings_dirty(&mut self) {
        self.settings_dirty = true;
    }

    /// Note that the restorable session changed, so it is saved shortly.
    pub fn note_session_change(&mut self) {
        self.session_dirty = true;
    }

    fn handle_proxy_restored(
        &mut self,
        config: crate::settings::ProxyConfig,
        password: Option<crate::credentials::ProxyPassword>,
    ) {
        if self.proxy.last_applied == 0 {
            self.proxy.applied = config;
        }
        if !self.proxy.form_edited
            && !self.proxy.request.issued()
            && let Some(password) = password
        {
            self.settings.restore_proxy_password(&password);
        }
    }

    fn handle_proxy_password_stored(&mut self) {
        if self.settings.proxy_password_legacy {
            self.settings.proxy_password_legacy = false;
            self.save_settings();
        }
    }

    /// Applies a setting changed on the Settings or sign-in page, which draws its
    /// controls from the settings and only asks for the change.
    fn apply_setting(&mut self, change: SettingChange, ctx: &egui::Context) {
        match change {
            SettingChange::WebClientId(id) => self.settings.web_client_id = id,
            SettingChange::DeviceName(name) => self.settings.device_name = name,
            SettingChange::AudioBufferMs(ms) => self.settings.audio_buffer_ms = ms,
            SettingChange::Switch(switch, on) => {
                *switch.field(&mut self.settings) = on;
                if switch == SettingSwitch::EdgeEnabled {
                    // Forget the replies half-done, since nothing is
                    // waiting to hear them any more.
                    self.edge.vault = None;
                    self.edge.uploads = None;
                }
            }
            SettingChange::TrayIcon(icon) => self.settings.tray_icon = icon,
            SettingChange::VaultSignins(on) => self.settings.vault_signins = Some(on),
            SettingChange::Bitrate(kbps) => self.settings.bitrate = kbps,
            SettingChange::BeatKeyAfterSecs(secs) => self.settings.beat_key_after_secs = secs,
            SettingChange::DownloadFormat(format) => self.settings.download_format = Some(format),
            SettingChange::DownloadQuality(quality) => {
                self.settings.download_quality = Some(quality);
            }
            SettingChange::AudioCacheMb(mb) => self.settings.audio_cache_mb = mb,
            SettingChange::Zoom(zoom) => {
                self.settings.zoom = zoom;
                ctx.set_zoom_factor(zoom);
            }
            SettingChange::ProxyMode(mode) => self.settings.proxy_mode = mode,
            SettingChange::ProxyForm(form) => {
                self.settings.proxy_host = form.host;
                self.settings.proxy_port = form.port;
                self.settings.proxy_username = form.username;
                self.settings.proxy_password = form.password;
            }
        }
        self.apply(Action::SettingsChanged, ctx);
    }

    fn request_proxy(&mut self, sign_in: bool) {
        let config = match self.settings.proxy_config() {
            Ok(config) => config,
            Err(error) => {
                self.toast_error(error);
                return;
            }
        };
        let request = self.proxy.request.next();
        self.proxy
            .pending_preferences
            .insert(request, self.settings.proxy_preferences());
        self.backend.send(if sign_in {
            Command::SignIn {
                request,
                config,
                client_id: self.settings.web_client_id.clone(),
            }
        } else {
            Command::ApplyProxy { request, config }
        });
    }

    fn handle_proxy_applied(
        &mut self,
        request: u64,
        config: crate::settings::ProxyConfig,
        result: Result<bool, String>,
    ) {
        let Some(preferences) = self.proxy.pending_preferences.remove(&request) else {
            return;
        };
        if request < self.proxy.last_applied {
            return;
        }
        match result {
            Ok(restarted) => {
                self.proxy.last_applied = request;
                self.proxy.applied = config;
                self.proxy.applied_preferences = preferences;
                self.save_settings();
                if restarted && self.local_ready {
                    self.toast(gettext(self.locale, "Proxy applied. Restarting local playback."));
                } else {
                    self.toast(gettext(self.locale, "Proxy settings applied"));
                }
            }
            Err(error) => self.toast_error(
                gettext(
                    self.locale,
                    // Translators: {error} is an error message.
                    "Proxy could not be applied: {error}. Previous connection settings are still in use.",
                )
                .replace("{error}", &error.to_string()),
            ),
        }
    }

    fn save_settings(&mut self) {
        if self.settings.proxy_password_legacy {
            self.settings_dirty = false;
            self.last_settings_save = Instant::now();
            // Do not erase the sole surviving legacy password when the native
            // store is locked. Its successful callback owns retrying this save.
            return;
        }
        self.settings_dirty = false;
        self.last_settings_save = Instant::now();
        if self.offline {
            // Demo data must never overwrite the person's real preferences.
            return;
        }
        let mut saved = self.settings.clone();
        self.proxy.applied_preferences.apply_to(&mut saved);
        if let Some(text) = saved.encode() {
            self.files.write(
                &self.dirs.settings_file(),
                text,
                fastframe_file::Access::Default,
            );
        }
    }

    /// Called at launch or by the local reload command. Construction and window
    /// attachment never scan theme files.
    pub fn load_custom_themes(&mut self, waker: &Waker) {
        let waker = waker.clone();
        // The saved choices are read first: the one palette, and Follow
        // system's light and dark ones.
        let selected = self
            .settings
            .custom_theme
            .clone()
            .into_iter()
            .chain(self.settings.theme_pair.filenames());
        self.custom_themes.start(
            self.dirs.config.join("themes"),
            selected,
            &fastframe_theme::Waker::new(move || waker.wake()),
        );
    }

    /// Adds the desktop's palettes for a normal launch.
    pub fn enable_desktop_themes(&mut self) {
        theme::enable_desktop_themes(&mut self.custom_themes);
    }

    fn poll_custom_themes(&mut self, ctx: &egui::Context) {
        // The themes folder or Omarchy's current theme changed on disk.
        if self.custom_themes.needs_reload() {
            self.actions.push(Action::ReloadThemes);
        }
        if self.custom_themes.poll() {
            self.adopt_custom_themes(ctx);
        }
    }

    /// Takes the selected and the desktop's palettes from a finished scan.
    fn adopt_custom_themes(&mut self, ctx: &egui::Context) {
        let mut changed = false;
        if let Some(filename) = &self.settings.custom_theme
            && let Some(theme) = self.custom_themes.find(filename)
            && self.settings.custom_theme_cache.as_ref() != Some(theme)
        {
            // Use the current selection, never the selection captured by the scan.
            self.settings.custom_theme_cache = Some(theme.clone());
            changed = true;
        }
        if self.custom_themes.follows_omarchy() {
            if let Some(theme) = self.custom_themes.system_theme()
                && self.settings.system_theme_cache.as_ref() != Some(theme)
            {
                self.settings.system_theme_cache = Some(theme.clone());
                changed = true;
            }
        } else if self.settings.system_theme_cache.take().is_some() {
            changed = true;
        }
        // An edited light or dark palette shows its new colours.
        if self.settings.theme_pair.refresh(&self.custom_themes) {
            changed = true;
        }
        if changed {
            self.mark_settings_dirty();
            ctx.set_theme(self.theme_preference());
        }
    }

    /// The palette file's colours to show while the system is `dark` or
    /// light, `None` for Siphon's own Light or Dark.
    fn custom_palette(&self, dark: bool) -> Option<Palette> {
        self.settings.cached_palette(dark)
    }

    fn theme_preference(&self) -> egui::ThemePreference {
        // One palette fixes light or dark; Follow system's light and dark
        // palettes keep following the system.
        if let Some(palette) = self.settings.fixed_palette() {
            return if palette.dark {
                egui::ThemePreference::Dark
            } else {
                egui::ThemePreference::Light
            };
        }
        match self.settings.theme {
            ThemeChoice::Dark => egui::ThemePreference::Dark,
            ThemeChoice::Light => egui::ThemePreference::Light,
            ThemeChoice::System => egui::ThemePreference::System,
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        let dark = ctx.theme() == egui::Theme::Dark;
        let palette = self.custom_palette(dark).unwrap_or_else(|| {
            if dark {
                Palette::dark()
            } else {
                Palette::light()
            }
        });
        if self.applied_dark != Some(dark) || self.palette != palette {
            // The first colours need no reveal, and the mini player's window
            // is drawn by its skin.
            if self.reveal_theme_changes
                && !self.motion.reduced()
                && self.applied_dark.is_some()
                && !self.settings.winamp_window
            {
                self.theme_transition.begin(ctx);
                if self.theme_transition.holding(ctx) {
                    return;
                }
            }
            self.palette = palette;
            theme::apply(ctx, &self.palette);
            crate::motion::apply(ctx, self.motion.reduced());
            self.applied_dark = Some(dark);
            self.accents.clear();
            self.accent_pending.clear();
        }
    }

    fn handle_tray(&mut self) {
        use fastframe_tray::Event;
        let Some(events) = self.tray.as_ref().map(fastframe_tray::Tray::events) else {
            return;
        };
        for event in events {
            let action = match event {
                Event::Show => Action::ShowWindow,
                Event::Toggle | Event::Menu(TRAY_SHOW) => {
                    if self.window_hidden {
                        Action::ShowWindow
                    } else {
                        Action::HideWindow
                    }
                }
                Event::Menu(TRAY_PLAY_PAUSE) => Action::TogglePlay,
                Event::Menu(TRAY_NEXT) => Action::Next,
                Event::Menu(TRAY_PREVIOUS) => Action::Previous,
                Event::Menu(TRAY_QUIT) => Action::Quit,
                Event::Menu(_) => continue,
            };
            self.actions.push(action);
        }
    }

    /// The Dock menu's playback items, read with or without a window.
    #[cfg(target_os = "macos")]
    fn handle_dock_menu(&mut self) {
        use crate::mac_menu::MenuCommand;
        for command in crate::mac_menu::drain_dock_commands() {
            match command {
                MenuCommand::PlayPause => self.actions.push(Action::TogglePlay),
                MenuCommand::Next => self.actions.push(Action::Next),
                MenuCommand::Previous => self.actions.push(Action::Previous),
                _ => {}
            }
        }
    }

    /// The MacBook notch widget items, read with or without a window.
    #[cfg(target_os = "macos")]
    fn handle_notch_commands(&mut self) {
        for command in crate::notch::drain_commands() {
            self.actions.push(command.action());
        }
    }

    fn handle_control_commands(&mut self) {
        let Some(queue) = &self.control_commands else {
            return;
        };
        let commands: Vec<ControlCommand> =
            std::mem::take(&mut *queue.lock().unwrap_or_else(|p| p.into_inner()));
        for command in commands {
            let playing = self.now_playing().is_some_and(|now| now.playing);
            let action = match command {
                ControlCommand::Show => Some(Action::ShowWindow),
                ControlCommand::ReloadThemes => Some(Action::ReloadThemes),
                ControlCommand::PlayPause => Some(Action::TogglePlay),
                ControlCommand::Play => (!playing).then_some(Action::TogglePlay),
                ControlCommand::Pause => playing.then_some(Action::TogglePlay),
                ControlCommand::Next => Some(Action::Next),
                ControlCommand::Previous => Some(Action::Previous),
                ControlCommand::SeekBy(offset) => Some(Action::SeekBy(offset)),
                ControlCommand::VolumeBy(delta) => Some(Action::VolumeBy(delta)),
                ControlCommand::SetVolume(volume) => Some(Action::SetVolume(volume.min(100))),
                ControlCommand::ToggleMute => Some(Action::ToggleMute),
                ControlCommand::ToggleShuffle => Some(Action::ToggleShuffle),
                ControlCommand::CycleRepeat => Some(Action::CycleRepeat),
                ControlCommand::SetShuffle(shuffle) => Some(Action::SetShuffle(shuffle)),
                ControlCommand::SetRepeat(mode) => Some(Action::SetRepeat(mode)),
                ControlCommand::SeekTo(position) => Some(Action::Seek(position)),
                // Nothing playing is nothing to save, so the verb is a
                // no-op rather than an error the client has to handle.
                ControlCommand::ToggleSaved => {
                    self.now_playing().map(|now| Action::ToggleSaved(now.uri))
                }
                ControlCommand::PlayUri(uri) => Some(Action::PlayContext {
                    uri,
                    offset_uri: None,
                    offset_index: None,
                }),
                ControlCommand::OpenLink(uri) => Some(Action::OpenLink(uri)),
                ControlCommand::AddToPlaylist(item) => Some(Action::AddPlaylistLink(item)),
                ControlCommand::Transfer(device_id) => Some(Action::Transfer(device_id)),
                ControlCommand::PlaySearch { kind, query } => {
                    Some(Action::PlaySearch { kind, query })
                }
                ControlCommand::RefreshDevices => Some(Action::RefreshDevices),
            };
            if let Some(action) = action {
                self.actions.push(action);
            }
        }
    }

    fn handle_media_commands(&mut self) {
        let Some(commands) = self.media_controls.as_ref().map(MediaControls::commands) else {
            return;
        };
        for command in commands {
            let playing = self.now_playing().is_some_and(|now| now.playing);
            let action = match command {
                MediaCommand::Play => (!playing).then_some(Action::TogglePlay),
                MediaCommand::Pause | MediaCommand::Stop => playing.then_some(Action::TogglePlay),
                MediaCommand::PlayPause => Some(Action::TogglePlay),
                MediaCommand::Next => Some(Action::Next),
                MediaCommand::Previous => Some(Action::Previous),
                MediaCommand::SeekBy(offset) => Some(Action::SeekBy(offset)),
                MediaCommand::SetPosition { track_id, position } => self
                    .now_playing()
                    .filter(|now| now.uri == track_id)
                    .map(|_| Action::Seek(u32::try_from(position.as_millis()).unwrap_or(u32::MAX))),
                MediaCommand::SetVolume(volume) => Some(Action::SetVolume(
                    (volume.clamp(0.0, 1.0) * 100.0).round() as u8,
                )),
                MediaCommand::SetShuffle(shuffle) => Some(Action::SetShuffle(shuffle)),
                MediaCommand::SetRepeat(mode) => Some(Action::SetRepeat(match mode {
                    MediaRepeat::Off => RepeatMode::Off,
                    MediaRepeat::Track => RepeatMode::Track,
                    MediaRepeat::Playlist => RepeatMode::Context,
                })),
                MediaCommand::OpenUri(uri) => {
                    if crate::link::search_query(&uri).is_some() {
                        crate::link::parse(&uri).map(Action::OpenLink)
                    } else {
                        Some(Action::PlayContext {
                            uri,
                            offset_uri: None,
                            offset_index: None,
                        })
                    }
                }
                MediaCommand::Raise => Some(Action::ShowWindow),
                MediaCommand::Quit => Some(Action::Quit),
            };
            if let Some(action) = action {
                self.actions.push(action);
            }
        }
    }

    /// The downloaded file for `url`, once the art cache has it.
    ///
    /// Windows and macOS are handed a file rather than the URL, so the disk
    /// is asked until the download lands and the answer remembered after
    /// that; macOS aborts on a remote image that fails to load. The
    /// player bar only ever draws the small cover, so on a miss the full-size
    /// artwork is fetched here -- the one request the controls add. A local
    /// file's cover comes from the copy the art loader keeps of it.
    fn media_art_file(&mut self, ctx: &egui::Context, url: &str) -> Option<PathBuf> {
        let local = url.starts_with(crate::local_tags::ART_SCHEME);
        if let Some((known, file)) = &self.media_art
            && known == url
        {
            return Some(file.clone());
        }
        match self.backend.art().cached_file(url) {
            Some(file) => {
                self.media_art = Some((url.to_owned(), file.clone()));
                Some(file)
            }
            // On a metered connection the controls go without the large
            // cover rather than download one for every song.
            None => {
                if local || !self.metered() {
                    self.backend.art().prefetch(ctx, url);
                }
                None
            }
        }
    }

    pub fn thumb_state(&self, dark: bool) -> crate::thumbbar::ThumbState {
        let now = self.now_playing();
        crate::thumbbar::ThumbState {
            has_track: now.is_some(),
            playing: now.as_ref().is_some_and(|now| now.playing),
            can_control: now.as_ref().is_some_and(|now| now.can_control),
            dark,
        }
    }

    pub fn windows_controls_visible(&self) -> bool {
        #[cfg(any(test, feature = "demo"))]
        {
            cfg!(windows) || self.demo_windows_controls
        }
        #[cfg(not(any(test, feature = "demo")))]
        {
            cfg!(windows)
        }
    }

    /// Whether to offer hiding the mini player's taskbar entry.
    pub fn taskbar_setting_visible(&self) -> bool {
        self.taskbar_hiding_supported || self.windows_controls_visible()
    }

    fn sync_media_controls(&mut self, ctx: &egui::Context) {
        let art_file = self
            .now_playing()
            .and_then(|now| now.art_url)
            .and_then(|url| self.media_art_file(ctx, &url));
        let state = match self.now_playing() {
            Some(now) => MediaState {
                // Still loading reads as paused: Play resumes it.
                playback: if now.playing {
                    MediaPlayback::Playing
                } else {
                    MediaPlayback::Paused
                },
                track: Some(MediaTrack {
                    id: now.uri.clone(),
                    title: now.title.clone(),
                    artists: now
                        .artists
                        .iter()
                        .map(|artist| artist.name.clone())
                        .collect(),
                    album: now.album_name.clone(),
                    duration: Some(Duration::from_millis(u64::from(now.duration_ms))),
                    art_file,
                    art_url: now
                        .art_url
                        .clone()
                        .filter(|url| !url.starts_with(crate::local_tags::ART_SCHEME)),
                    url: Some(now.uri.clone()),
                    ..MediaTrack::default()
                }),
                position: Duration::from_millis(u64::from(now.position_ms)),
                volume: Some(f64::from(now.volume_percent) / 100.0),
                shuffle: Some(now.shuffle),
                repeat: Some(match now.repeat {
                    RepeatMode::Off => MediaRepeat::Off,
                    RepeatMode::Track => MediaRepeat::Track,
                    RepeatMode::Context => MediaRepeat::Playlist,
                }),
                ..MediaState::default()
            },
            None => MediaState {
                volume: Some(1.0),
                shuffle: Some(false),
                repeat: Some(MediaRepeat::Off),
                ..MediaState::default()
            },
        };
        if let Some(controls) = &mut self.media_controls {
            controls.update(state);
        }
        let playing = self.now_playing().is_some_and(|now| now.playing);
        if let Some(tray) = &mut self.tray
            && self.tray_playing != playing
        {
            self.tray_playing = playing;
            tray.set_label(TRAY_PLAY_PAUSE, play_pause_label(playing));
        }
        if let Some(tray) = &mut self.tray {
            // Changes the item only when the setting did.
            tray.set_icon_colour(tray_icon_colour(self.settings.tray_icon));
        }
        #[cfg(target_os = "macos")]
        crate::mac_menu::set_playing(playing);
        if let Some(slot) = &self.control_now_playing {
            let snapshot = self.control_snapshot();
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = snapshot;
        }
        if self.control_devices_stale
            && let Some(slot) = self.control_devices.clone()
        {
            let snapshot = self.control_devices_snapshot();
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = snapshot;
            self.control_devices_stale = false;
        }
    }

    /// One line for the control channel's `nowplaying` verb: tab-separated
    /// `state, title, artists, album, position_ms, duration_ms, volume,
    /// shuffle, repeat, art_url, saved, device`, or
    /// [`crate::single_instance::NOTHING_PLAYING`].
    ///
    /// The last three are what a Stream Deck key needs and a media key does
    /// not: something to draw, whether the heart is filled, and where the
    /// sound is coming out. They are appended rather than woven in, so a
    /// script written against the older nine fields still reads correctly.
    fn control_snapshot(&self) -> String {
        let Some(now) = self.now_playing() else {
            return crate::single_instance::NOTHING_PLAYING.to_owned();
        };
        let state = if now.playing { "playing" } else { "paused" };
        // Not every track has been looked up yet; say so rather than
        // claiming an unsaved track the client would draw as a hollow heart
        // and then watch fill in a moment later.
        let saved = match self.is_saved(&now.uri) {
            Some(true) => "yes",
            Some(false) => "no",
            None => "unknown",
        };
        // Local playback is this computer, which Spotify has not named in
        // the snapshot because it is not a remote device.
        let device = match (&now.device_name, now.local) {
            (Some(name), _) => name.as_str(),
            (None, true) => self.settings.device_name.as_str(),
            (None, false) => "",
        };
        // Tabs separate the fields, so a tab inside one would shift the rest.
        // This runs every frame, and titles almost never contain one, so the
        // usual answer borrows rather than allocating a copy per field.
        fn clean(text: &str) -> std::borrow::Cow<'_, str> {
            match text.contains('\t') {
                true => std::borrow::Cow::Owned(text.replace('\t', " ")),
                false => std::borrow::Cow::Borrowed(text),
            }
        }
        format!(
            "{state}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{saved}\t{}",
            clean(&now.title),
            clean(&now.subtitle),
            clean(&now.album_name),
            now.position_ms,
            now.duration_ms,
            now.volume_percent,
            if now.shuffle { "on" } else { "off" },
            now.repeat.api_name(),
            clean(now.art_url.as_deref().unwrap_or_default()),
            clean(device),
        )
    }

    /// Last Spotify Connect device list as one JSON line.
    ///
    /// JSON safely carries multiple records and free-text device names.
    fn control_devices_snapshot(&self) -> String {
        let devices: Vec<_> = self
            .devices
            .iter()
            .filter_map(|device| {
                Some(serde_json::json!({
                    "id": device.id.as_deref()?,
                    "name": device.name,
                    "kind": device.kind,
                    "active": device.is_active,
                }))
            })
            .collect();
        serde_json::to_string(&devices)
            .unwrap_or_else(|_| crate::single_instance::NO_DEVICES.to_owned())
    }

    // ---- loading ---------------------------------------------------------------

    fn read_rootlist(&mut self) {
        self.rootlist_wanted = false;
        self.rootlist_read_at = Some(Instant::now());
        self.backend.send(Command::Rootlist);
    }

    /// Spotify's own apps can reorder playlists and folders while Siphon
    /// waits behind them, so coming back reads the tree again. The read
    /// goes over the playback session and spends no Web API quota. A return
    /// soon after the last read waits out the rest of `ROOTLIST_REFRESH`,
    /// and the time left is returned so the caller can wake up for it.
    ///
    /// `focused` is `None` on a frame that does not say, such as one run
    /// without a window; that frame neither leaves nor comes back.
    fn window_focus(&mut self, focused: Option<bool>) -> Option<Duration> {
        // Frames without a window have no focus to report.
        if self.window_hidden {
            return None;
        }
        if let Some(focused) = focused {
            if focused && !self.window_focused {
                self.rootlist_wanted = true;
                self.backend.send(Command::DiscoverDownloadHelper);
            }
            self.window_focused = focused;
        }
        // Until every playlist has arrived, the first read is still to come.
        if !self.rootlist_wanted
            || !self.is_connected()
            || !matches!(self.library.playlists, Loadable::Loaded(_))
            || self.library.playlists_next.is_some()
            || self.library.playlists_asked.is_some()
            || self.library.playlists_loading_since.is_some()
        {
            return None;
        }
        let wait = self.rootlist_read_at.map_or(Duration::ZERO, |at| {
            ROOTLIST_REFRESH.saturating_sub(at.elapsed())
        });
        if wait.is_zero() {
            self.read_rootlist();
            return None;
        }
        Some(wait)
    }

    /// Reads the playlists from the top. A list already shown stays until
    /// the new one is whole. A load already on its way is replaced, not
    /// joined: whatever asked again did so after something changed.
    fn load_playlists(&mut self) {
        // Nothing is asked for offline: the list loads once the network is
        // back.
        if !self.network_reachable {
            self.library.playlists_retry_at = Some(Instant::now());
            return;
        }
        let library = &mut self.library;
        if library.playlists.get().is_some() {
            library.playlists_incoming = Some(Vec::new());
        } else {
            library.playlists = Loadable::Loading;
            library.playlists_incoming = None;
            library.playlists_whole = false;
        }
        library.playlists_next = None;
        library.playlists_asked = None;
        library.playlists_retry_at = None;
        library.playlists_loading_since = Some(Instant::now());
        library.playlists_generation += 1;
        self.backend.api(ApiRequest::MyPlaylists {
            offset: 0,
            generation: library.playlists_generation,
        });
    }

    /// Records a playlist created or removed here, replacing an earlier
    /// change to the same playlist.
    fn edit_playlists(&mut self, edit: PlaylistEdit) {
        let edits = &mut self.library.playlists_edits;
        edits.retain(|earlier| earlier.uri != edit.uri);
        edits.push(edit);
        self.apply_playlist_edits();
    }

    /// Marks a removal as confirmed by Spotify: only a load asked for from
    /// now on can show it. A failed one is forgotten, so the next list
    /// shows the playlist again.
    fn settle_playlist_edit(&mut self, uri: &str, confirmed: bool) {
        let settled_by = self.library.playlists_generation + 1;
        let edits = &mut self.library.playlists_edits;
        if confirmed {
            if let Some(edit) = edits.iter_mut().find(|edit| edit.uri == uri) {
                edit.settled_by = Some(settled_by);
            }
        } else {
            edits.retain(|edit| edit.uri != uri);
        }
    }

    fn apply_playlist_edits(&mut self) {
        let library = &mut self.library;
        let Some(playlists) = library.playlists.get_mut() else {
            return;
        };
        for edit in &library.playlists_edits {
            match &edit.added {
                Some(playlist) => {
                    if !playlists.iter().any(|listed| listed.uri == edit.uri) {
                        playlists.insert(0, playlist.clone());
                    }
                }
                None => playlists.retain(|listed| listed.uri != edit.uri),
            }
        }
    }

    /// Takes what a whole list says about each listed playlist.
    fn note_listed_playlists(&mut self) {
        let Some(playlists) = self.library.playlists.get() else {
            return;
        };
        for listed in playlists {
            self.saved.insert(listed.uri.clone(), true);
            // A header read over the streaming session lacks what the list
            // carries; pages that arrived before the list take it now.
            if let Some(playlist) = self
                .playlist_pages
                .get_mut(&listed.id)
                .and_then(|page| page.playlist.get_mut())
            {
                playlist.fill_from(listed);
            }
        }
    }

    /// Saves the shown list for the next start, once it holds nothing
    /// Spotify has yet to confirm.
    fn store_library_cache(&mut self) {
        if self.library.playlists_loading_since.is_some()
            || !self.library.playlists_whole
            || self
                .library
                .playlists_edits
                .iter()
                .any(|edit| edit.settled_by.is_none())
        {
            return;
        }
        if let (Some(account), Some(playlists)) = (self.user_id(), self.library.playlists.get()) {
            self.backend.send(Command::StoreLibraryCache(
                crate::account_cache::Cache::new(account.to_owned(), playlists.clone()),
            ));
        }
    }

    /// Asks for the verified account's cached library, replacing any read
    /// still on its way.
    fn request_account_caches(&mut self) {
        self.load_generation = self.load_generation.wrapping_add(1);
        self.account_caches_generation = self.load_generation;
        self.backend.send(Command::LoadAccountCaches {
            generation: self.account_caches_generation,
        });
    }

    /// Shows the verified account's last playlist list and Home shelves
    /// while they are read again. What Spotify already answered with wins.
    fn receive_account_caches(
        &mut self,
        account: &str,
        generation: u64,
        playlists: Option<Vec<Playlist>>,
        home: Option<HomeSnapshot>,
    ) {
        if self.user_id() != Some(account) || generation != self.account_caches_generation {
            return;
        }
        if let Some(cached) = home {
            self.restore_home(cached);
        }
        if let Some(mut playlists) = playlists
            && self.library.playlists.get().is_none()
        {
            for playlist in &mut playlists {
                self.reconcile_playlist_cover(&playlist.id, &mut playlist.images);
            }
            self.library.playlists = Loadable::Loaded(playlists);
            self.library.playlists_whole = true;
            self.fill_blank_playlists();
            if self.library.playlists_loading_since.is_some() {
                // The load on its way, still before its first page, now
                // refreshes the restored list.
                self.library.playlists_incoming = Some(Vec::new());
            }
            self.apply_playlist_edits();
            self.note_listed_playlists();
        }
    }

    /// When each kind of background work under way began: refreshing the
    /// library, then checking for updates.
    fn background_work_since(&self) -> [Option<Instant>; 2] {
        let home = self.home.loaded_at.filter(|_| self.home.awaiting > 0);
        [
            self.library
                .playlists_loading_since
                .into_iter()
                .chain(home)
                .min(),
            self.updates.last_check.filter(|_| self.updates.checking),
        ]
    }

    /// What the top bar's spinner shows, once background work has gone on
    /// for a while. Refreshing the library comes first, as the work people
    /// wait on; other requests to Spotify come last.
    pub fn background_activity(&self) -> Option<BackgroundActivity> {
        if self.offline {
            return None;
        }
        let long =
            |since: Option<Instant>| since.is_some_and(|at| at.elapsed() >= BACKGROUND_QUIET);
        let [library, updates] = self.background_work_since();
        if long(library) {
            Some(BackgroundActivity::Library)
        } else if long(updates) {
            Some(BackgroundActivity::Updates)
        } else if self.backend.activity().busy(BACKGROUND_QUIET) {
            Some(BackgroundActivity::Spotify)
        } else {
            None
        }
    }

    /// Fills the Home shelves Spotify has not answered for yet.
    fn restore_home(&mut self, cached: HomeSnapshot) {
        let home = &mut self.home;
        if let Some(recent) = cached.recently_played
            && home.recently_played.get().is_none()
        {
            home.recently_played = Loadable::Loaded(recent);
        }
        if let Some(artists) = cached.top_artists
            && home.top_artists.get().is_none()
        {
            home.top_artists = Loadable::Loaded(artists);
        }
        if let Some(tracks) = cached.top_tracks
            && home.top_tracks_by_period[0].get().is_none()
        {
            home.top_tracks_by_period[0] = Loadable::Loaded(tracks);
        }
        if let Some(tracks) = cached.top_tracks_medium
            && home.top_tracks_by_period[1].get().is_none()
        {
            home.top_tracks_by_period[1] = Loadable::Loaded(tracks);
        }
        if let Some(tracks) = cached.top_tracks_long
            && home.top_tracks_by_period[2].get().is_none()
        {
            home.top_tracks_by_period[2] = Loadable::Loaded(tracks);
        }
        if !home.top_period_selected && home.top_tracks.get().is_none() {
            let idx = cached.top_period.index();
            if let Some(tracks) = home.top_tracks_by_period[idx].get().cloned() {
                home.top_period = cached.top_period;
                home.top_tracks = Loadable::Loaded(tracks);
            } else if let Some(tracks) = home.top_tracks_by_period[home.top_period.index()]
                .get()
                .cloned()
            {
                home.top_tracks = Loadable::Loaded(tracks);
            }
        } else if home.top_tracks.get().is_none() {
            let idx = home.top_period.index();
            if let Some(tracks) = home.top_tracks_by_period[idx].get().cloned() {
                home.top_tracks = Loadable::Loaded(tracks);
            }
        }
        if home.made_for_you.get().is_none() {
            let personalized = cached.made_for_you.is_some() && cached.made_for_you_personalized;
            let playlists = cached.made_for_you.or_else(|| {
                (!cached.discover.is_empty()).then(|| {
                    ["Discover Weekly", "Release Radar", "Daily Mix", "daylist"]
                        .iter()
                        .filter_map(|term| cached.discover.get(*term))
                        .flatten()
                        .cloned()
                        .collect()
                })
            });
            if let Some(mut playlists) = playlists {
                playlists
                    .retain(|playlist| playlist.uri != crate::made_for_you::UNSUPPORTED_DJ_URI);
                home.made_for_you = Loadable::Loaded(playlists);
                home.made_for_you_personalized = personalized;
            }
        }
        if let Some(mixes) = cached.top_mixes
            && home.top_mixes.get().is_none()
        {
            home.top_mixes = Loadable::Loaded(mixes);
        }
        if let Some(albums) = cached.new_releases
            && home.new_releases.get().is_none()
        {
            home.new_releases = Loadable::Loaded(albums);
        }
        if !home.podcasts_answered && home.podcasts.is_empty() {
            home.podcasts = cached.podcasts;
        }
        if matches!(self.page(), Page::TopSongs) {
            let idx = self.home.top_period.index();
            self.home.top_songs = self.home.top_songs_by_period[idx].clone();
            self.home.top_songs_loading = self.home.top_songs_by_period_loading[idx];
            self.home.top_songs_complete = self.home.top_songs_by_period_complete[idx];
            self.home.top_songs_generation += 1;
            self.table_rows.remove(&Page::TopSongs);
            if self.network_reachable
                && !self.home.top_songs_by_period_complete[idx]
                && !self.home.top_songs_by_period_loading[idx]
            {
                self.load_top_songs(false);
            }
        }
    }

    /// Counts one answer of the Home refresh, and saves the shelves when
    /// it brought anything new. Saving each one, rather than the whole
    /// refresh, keeps what arrived even when the Web API never answers.
    fn home_answered(&mut self, changed: bool) {
        self.home.awaiting = self.home.awaiting.saturating_sub(1);
        if changed {
            self.store_home_cache();
        }
    }

    /// Saves the visible shelves and their provenance for the verified account.
    fn store_home_cache(&mut self) {
        let Some(account) = self.user_id().map(str::to_owned) else {
            return;
        };
        let home = &self.home;
        let snapshot = HomeSnapshot {
            recently_played: home.recently_played.get().cloned(),
            top_artists: home.top_artists.get().cloned(),
            top_tracks: home.top_tracks_by_period[0].get().cloned().or_else(|| {
                (home.top_period == TopPeriod::ShortTerm)
                    .then(|| home.top_tracks.get().cloned())
                    .flatten()
            }),
            top_tracks_medium: home.top_tracks_by_period[1].get().cloned().or_else(|| {
                (home.top_period == TopPeriod::MediumTerm)
                    .then(|| home.top_tracks.get().cloned())
                    .flatten()
            }),
            top_tracks_long: home.top_tracks_by_period[2].get().cloned().or_else(|| {
                (home.top_period == TopPeriod::LongTerm)
                    .then(|| home.top_tracks.get().cloned())
                    .flatten()
            }),
            top_period: home.top_period,
            made_for_you: home.made_for_you.get().cloned(),
            made_for_you_personalized: home.made_for_you_personalized,
            top_mixes: home.top_mixes.get().cloned(),
            new_releases: home.new_releases.get().cloned(),
            discover: Default::default(),
            podcasts: home.podcasts.clone(),
        };
        self.backend
            .send(Command::StoreHomeCache(crate::account_cache::Cache::new(
                account, snapshot,
            )));
    }

    pub fn ensure_loaded(&mut self, page: Page) {
        if matches!(page, Page::SoundCloudLikes) {
            if !self.soundcloud_library.snapshot.likes_loaded && !self.soundcloud_library.loading {
                self.refresh_soundcloud_library();
            }
            return;
        }
        if let Page::SoundCloud(uri) = &page {
            self.load_soundcloud_page(uri.clone(), false);
            return;
        }
        if matches!(page, Page::MixedPlaylist(_)) {
            return;
        }
        if matches!(&page, Page::Artist(id) | Page::Playlist(id) | Page::Album(id) | Page::Show(id) if id.contains(':'))
        {
            return;
        }

        if !self.is_connected() {
            return;
        }
        match page {
            Page::SoundCloudLikes => {}
            Page::Home => {
                if self.network_reachable {
                    // A refresh that failed behind cached shelves is read
                    // again on opening Home, without waiting ten minutes.
                    self.load_home(self.home.refresh_failed);
                }
            }
            Page::TopSongs => {
                if self.network_reachable {
                    self.load_top_songs(false);
                }
            }
            Page::NewReleases => {
                if self.network_reachable {
                    self.load_new_release_page(false);
                }
            }
            Page::MixedPlaylist(_) | Page::SoundCloud(_) => {}
            Page::Group => self.open_group_feed(),
            Page::Search => {}
            Page::LikedSongs => self.ensure_liked_songs(),
            Page::Albums => {
                if self.network_reachable && !self.library.albums.loaded_once {
                    self.load_more(Page::Albums);
                }
            }
            Page::Artists => {
                if self.network_reachable && !self.library.artists.loaded_once {
                    self.load_more(Page::Artists);
                }
            }
            Page::Podcasts => {
                if self.network_reachable && !self.library.shows.loaded_once {
                    self.load_more(Page::Podcasts);
                }
            }
            Page::Episodes => {
                if self.network_reachable && !self.library.episodes.loaded_once {
                    self.load_more(Page::Episodes);
                }
            }
            Page::Playlist(id) => {
                let needs_generation = self
                    .playlist_pages
                    .get(&id)
                    .is_none_or(|page| page.generation == 0);
                if needs_generation {
                    self.load_generation += 1;
                    self.playlist_pages
                        .entry(id.clone())
                        .or_default()
                        .generation = self.load_generation;
                }
                let page = self.playlist_pages.entry(id.clone()).or_default();
                let generation = page.generation;
                if page.playlist.needs_load() && self.network_reachable {
                    page.playlist = Loadable::Loading;
                    self.backend.api(ApiRequest::Playlist {
                        id: id.clone(),
                        generation,
                    });
                }
                if !page.items.loaded_once && page.items.can_load_more() {
                    if self.network_reachable {
                        page.items.loading = true;
                        self.backend.api(ApiRequest::PlaylistItems {
                            id: id.clone(),
                            offset: 0,
                            generation,
                        });
                    }
                    // Disk progress is adopted only if Spotify's snapshot
                    // still matches. It is read once per generation: a
                    // playlist that never loads is asked for on every pass.
                    if !page.cache_checked && page.cache_requested != Some(generation) {
                        page.cache_requested = Some(generation);
                        self.read_playlist_cache(id.clone(), generation);
                    }
                }
                if self.network_reachable {
                    self.request_contains(vec![format!("spotify:playlist:{id}")]);
                }
            }
            Page::Album(id) => {
                if !self.album_pages.contains_key(&id) {
                    self.load_generation = self.load_generation.wrapping_add(1);
                    self.album_pages.insert(
                        id.clone(),
                        AlbumPage {
                            generation: self.load_generation,
                            ..Default::default()
                        },
                    );
                }
                let page = self.album_pages.entry(id.clone()).or_default();
                if page.album.needs_load() && self.network_reachable {
                    page.album = Loadable::Loading;
                    self.backend.api(ApiRequest::Album { id: id.clone() });
                }
                if self.network_reachable {
                    self.request_contains(vec![format!("spotify:album:{id}")]);
                }
            }
            Page::Artist(id) => {
                let page = self.artist_pages.entry(id.clone()).or_default();
                if self.network_reachable {
                    if page.artist.needs_load() {
                        page.artist = Loadable::Loading;
                        self.backend.api(ApiRequest::Artist { id: id.clone() });
                    }
                    let filter = page.filter;
                    let needs_upcoming = page.upcoming.needs_load();
                    self.load_artist_albums(&id, filter);
                    if page_related_needs_load(&self.artist_pages, &id) {
                        if let Some(page) = self.artist_pages.get_mut(&id) {
                            page.related = Loadable::Loading;
                        }
                        self.backend
                            .api(ApiRequest::RelatedArtists { id: id.clone() });
                    }
                    if needs_upcoming {
                        self.load_generation = self.load_generation.wrapping_add(1);
                        let generation = self.load_generation;
                        if let Some(page) = self.artist_pages.get_mut(&id) {
                            page.upcoming = Loadable::Loading;
                            page.upcoming_generation = generation;
                        }
                        self.backend.send(Command::UpcomingReleases {
                            artist_id: id.clone(),
                            generation,
                        });
                    }
                    self.request_contains(vec![format!("spotify:artist:{id}")]);
                }
            }
            Page::Show(id) => {
                let page = self.show_pages.entry(id.clone()).or_default();
                if page.show.needs_load() && self.network_reachable {
                    page.show = Loadable::Loading;
                    self.backend.api(ApiRequest::Show { id: id.clone() });
                }
                if self.network_reachable {
                    self.request_contains(vec![format!("spotify:show:{id}")]);
                }
            }
            Page::Radio(seed) => {
                if self.network_reachable {
                    self.load_radio(&seed);
                }
            }
            Page::Queue => {
                if self.network_reachable {
                    self.refresh_queue(true);
                }
            }
            Page::Settings => self.refresh_autostart(),
        }
    }

    fn load_artist_albums(&mut self, id: &str, filter: DiscographyFilter) {
        let Some(page) = self.artist_pages.get_mut(id) else {
            return;
        };
        let list = page.albums.entry(filter.groups().to_string()).or_default();
        if !list.loaded_once && list.can_load_more() {
            list.loading = true;
            self.backend.api(ApiRequest::ArtistAlbums {
                id: id.to_string(),
                groups: filter.groups().to_string(),
                offset: 0,
            });
        }
    }

    /// Starts a new Home refresh while preserving cards already on screen.
    /// Asks once what an artist has elsewhere, when their page knows enough of
    /// what Spotify has to tell the two apart.
    pub(crate) fn ask_artist_sources(&mut self, id: &str) {
        if !self.network_reachable {
            return;
        }
        let Some(page) = self.artist_pages.get_mut(id) else {
            return;
        };
        if page.sources.asks != (0, 0) {
            return;
        }
        let Loadable::Loaded(artist) = &page.artist else {
            return;
        };
        let settled = !matches!(page.top_tracks, Loadable::NotLoaded | Loadable::Loading)
            && page
                .albums
                .values()
                .any(|list| list.loaded_once || list.error.is_some());
        if !settled {
            return;
        }
        page.sources.asks = (1, 1);
        page.sources.soundcloud = Loadable::Loading;
        page.sources.youtube = Loadable::Loading;
        let request = artist_request(id, artist.name.clone(), page, 1);
        self.backend.send(Command::ArtistSources(request));
    }

    fn artist_source_found(
        &mut self,
        artist: String,
        ask: u64,
        side: crate::artist_sources::Side,
        mut finding: crate::artist_sources::Finding,
    ) {
        use crate::artist_sources::Side;
        let name = self
            .artist_pages
            .get(&artist)
            .and_then(|page| page.artist.get())
            .map(|artist| artist.name.clone())
            .unwrap_or_default();
        finding.tidy(&name);
        self.cache_soundcloud_tracks(&finding.exclusives);
        self.cache_soundcloud_tracks(&finding.edits);
        self.cache_soundcloud_tracks(&finding.unreleased);
        self.cache_soundcloud_tracks(&finding.produced);
        self.cache_soundcloud_tracks(&finding.alternate_songs);
        let Some(page) = self.artist_pages.get_mut(&artist) else {
            return;
        };
        let current = match side {
            Side::SoundCloud => page.sources.asks.0,
            Side::YouTube => page.sources.asks.1,
        };
        // From before the listener chose another account.
        if ask != current {
            return;
        }
        let name = page.artist.get().map(|artist| artist.name.clone());
        page.sources.reading.remove(&side);
        let finding = Loadable::Loaded(finding);
        match side {
            Side::SoundCloud => page.sources.soundcloud = finding,
            Side::YouTube => page.sources.youtube = finding,
        }
        page.sources.settle(name.as_deref().unwrap_or_default());
    }

    fn choose_artist_account(
        &mut self,
        id: String,
        side: crate::artist_sources::Side,
        choice: crate::model::ArtistChoice,
    ) {
        use crate::artist_sources::{Confidence, Finding, Link, Side};
        use crate::model::ArtistChoice;
        let Some(page) = self.artist_pages.get_mut(&id) else {
            return;
        };
        let Some(name) = page.artist.get().map(|artist| artist.name.clone()) else {
            return;
        };
        let ask = {
            let asks = &mut page.sources.asks;
            let ask = match side {
                Side::SoundCloud => &mut asks.0,
                Side::YouTube => &mut asks.1,
            };
            *ask += 1;
            *ask
        };
        let slot = match side {
            Side::SoundCloud => &mut page.sources.soundcloud,
            Side::YouTube => &mut page.sources.youtube,
        };
        let mut candidates = slot.get().map(|old| {
            let mut all = old.candidates.clone();
            all.extend(old.account.clone());
            all
        });
        let candidates = candidates.take().unwrap_or_default();
        // The page shows the choice at once and fills in behind it.
        let (shown, link) = match choice {
            ArtistChoice::Account(account) => (
                Finding {
                    candidates: candidates
                        .into_iter()
                        .filter(|other| other.uri != account.uri)
                        .collect(),
                    account: Some(account.clone()),
                    confidence: Some(Confidence::Chosen),
                    ..Default::default()
                },
                Some(Link::Chosen(account)),
            ),
            ArtistChoice::NotThere => (
                Finding {
                    not_there: true,
                    ..Default::default()
                },
                Some(Link::NotThere),
            ),
            ArtistChoice::SearchAgain => (Finding::default(), None),
        };
        *slot = Loadable::Loaded(shown);
        page.sources.reading.insert(side);
        page.sources.settle(&name);
        let request = artist_request(&id, name, page, ask);
        self.backend.send(Command::ChooseArtistAccount {
            request,
            side,
            link,
        });
    }

    /// Asks once whether an account with no known artist belongs to one.
    pub(crate) fn seek_artist_for(&mut self, uri: &str, name: &str) {
        let person = uri.starts_with("soundcloud:user:") || uri.starts_with("youtube:channel:");
        if person
            && self.network_reachable
            && !self.artist_links.contains_key(uri)
            && self.artist_links_sought.insert(uri.to_owned())
        {
            self.backend.send(Command::FindArtistFor {
                uri: uri.to_owned(),
                name: name.to_owned(),
            });
        }
    }

    /// Asks now and then what the followed artists' other accounts have posted.
    pub(crate) fn ask_artist_news(&mut self) {
        const FRESH: Duration = Duration::from_secs(30 * 60);
        self.ask_artist_links();
        if self
            .for_you
            .artist_news_asked
            .is_some_and(|at| at.elapsed() < FRESH)
            || !self.network_reachable
        {
            return;
        }
        let accounts: Vec<String> = self
            .artist_links
            .iter()
            .filter(|(uri, (id, _))| {
                crate::soundcloud::user_id(uri).is_some()
                    && self.is_saved(&format!("spotify:artist:{id}")) == Some(true)
            })
            .map(|(uri, _)| uri.clone())
            .take(crate::artist_sources::NEWS_ACCOUNTS)
            .collect();
        // Until the links are known there's nothing to ask about; ask again later.
        if accounts.is_empty() {
            return;
        }
        self.for_you.artist_news_asked = Some(Instant::now());
        self.backend.send(Command::ArtistNews(accounts));
    }

    /// Learns which artists accounts lead back to, the first time it matters.
    pub(crate) fn ask_artist_links(&mut self) {
        if !self.artist_links_asked {
            self.artist_links_asked = true;
            self.backend.send(Command::ArtistLinks);
        }
    }

    /// Asks for Home's recommendations, unless they're fresh.
    /// What Home's recommendations are worked out from, as far as it has
    /// arrived. Everything after the first frame arrives in its own time: the
    /// playback session, Spotify's new releases, the likes.
    fn for_you_inputs(&self) -> ForYouInputs {
        ForYouInputs {
            playback: self.local_ready,
            new_releases: self.home.new_releases.get().map_or(0, Vec::len),
            likes: self.soundcloud_library.snapshot.likes.len()
                + self.youtube_likes().map_or(0, |likes| likes.len()),
            channels: self.youtube_channels().len(),
            followed: self.soundcloud_library.snapshot.following.items.len(),
            artist_news: self.for_you.artist_news.len(),
        }
    }

    /// Asks again as soon as something the last request lacked has arrived, so
    /// Home doesn't sit for half an hour on what it knew in its first second.
    pub(crate) fn refresh_for_you(&mut self) {
        const SETTLE: Duration = Duration::from_secs(8);
        let inputs = self.for_you_inputs();
        let grew = self
            .for_you
            .inputs
            .is_some_and(|asked| inputs.knows_more_than(&asked));
        if grew && self.for_you.asked.is_some_and(|at| at.elapsed() >= SETTLE) {
            self.for_you.asked = None;
            self.ask_for_you();
        }
    }

    pub(crate) fn ask_for_you(&mut self) {
        const FRESH: Duration = Duration::from_secs(30 * 60);
        if self.for_you.asked.is_some_and(|at| at.elapsed() < FRESH) {
            return;
        }
        self.for_you.asked = Some(Instant::now());
        self.for_you.inputs = Some(self.for_you_inputs());
        let asked = self.for_you.serial.next();
        if self.for_you.shown.get().is_none() {
            self.for_you.shown = Loadable::Loading;
        }
        let mut likes = self.soundcloud_library.snapshot.likes.clone();
        likes.extend(self.youtube_likes().unwrap_or_default().iter().cloned());
        let followed_tracks = || {
            self.soundcloud_library
                .snapshot
                .following
                .items
                .iter()
                .filter_map(|item| match &item.content {
                    crate::soundcloud::following::Content::Track(track) => {
                        Some((item.kind, (**track).clone()))
                    }
                    crate::soundcloud::following::Content::Playlist(_) => None,
                })
        };
        let soundcloud_feed = followed_tracks().map(|(_, track)| track).collect();
        let soundcloud_posts = followed_tracks()
            .filter(|(kind, _)| *kind == crate::soundcloud::following::Kind::Posted)
            .map(|(_, track)| track)
            .collect();
        self.backend.send(Command::ForYou(crate::for_you::Request {
            likes,
            // The setting that hid Spotify's shelf keeps its suggestions out of Home.
            soundcloud_feed,
            soundcloud_posts,
            channels: self
                .youtube_channels()
                .iter()
                .map(|channel| channel.id.clone())
                .collect(),
            heard: self.recents_view.to_vec(),
            spotify_new: self.home.new_releases.get().cloned().unwrap_or_default(),
            asked,
            artist_news: self.for_you.artist_news.clone(),
        }));
    }

    fn load_home(&mut self, force: bool) {
        self.ask_for_you();
        if self.home.requested
            && !force
            && self
                .home
                .loaded_at
                .is_some_and(|at| at.elapsed() < Duration::from_secs(600))
        {
            return;
        }
        self.home.requested = true;
        self.home.loaded_at = Some(Instant::now());
        // Stay ahead of generations already issued for any period.
        let issued = self
            .home
            .top_tracks_generations
            .iter()
            .copied()
            .max()
            .unwrap_or(0);
        self.home.generation = self.home.generation.max(issued) + 1;
        // Recently played, top artists and top tracks. The shelf adds its
        // own pending answer; podcasts follow saved shows without a wait.
        self.home.awaiting = 3;
        self.home.made_for_you_loading = false;
        self.home.refresh_failed = false;
        let generation = self.home.generation;
        if self.home.recently_played.get().is_none() {
            self.home.recently_played = Loadable::Loading;
        }
        if self.home.top_artists.get().is_none() {
            self.home.top_artists = Loadable::Loading;
        }
        if self.home.top_tracks.get().is_none() {
            self.home.top_tracks = Loadable::Loading;
        }
        self.backend.api(ApiRequest::RecentlyPlayed {
            who: RecentsFor::Home,
            generation,
            before: None,
            limit: HOME_RECENTS,
        });
        self.backend.api(ApiRequest::TopArtists { generation });
        let period = self.home.top_period;
        let idx = period.index();
        self.home.top_tracks_generations[idx] = generation;
        if self.home.top_tracks_by_period[idx].get().is_none() {
            self.home.top_tracks_by_period[idx] = Loadable::Loading;
        }
        self.backend.api(ApiRequest::TopTracks {
            period,
            offset: 0,
            full: false,
            generation,
        });
        self.load_made_for_you(force);
        self.load_new_releases();
        // The podcast shelf reads from the saved shows. The first page of
        // them is the one the Podcasts shelf of the library asks for.
        if self.library.shows.loaded_once {
            self.request_home_episodes();
        } else if !self.library.shows.loading && self.library.shows.error.is_none() {
            self.load_more(Page::Podcasts);
        }
    }

    /// Asks for the New releases shelf again, keeping the cards it shows.
    fn load_new_releases(&mut self) {
        self.home.new_releases_generation += 1;
        if !self.home.new_releases_loading {
            self.home.awaiting += 1;
        }
        self.home.new_releases_loading = true;
        if self.home.new_releases.get().is_none() {
            self.home.new_releases = Loadable::Loading;
        }
        self.backend.api(ApiRequest::NewReleases {
            generation: self.home.new_releases_generation,
        });
    }

    /// The New releases page: the shelf's releases first, then their songs.
    /// `force` reads the songs again even when they belong to the releases
    /// on the shelf.
    fn load_new_release_page(&mut self, force: bool) {
        let Some(albums) = self.home.new_releases.get().cloned() else {
            if !self.home.new_releases_loading {
                self.load_new_releases();
            }
            return;
        };
        let uris: Vec<String> = albums.iter().map(|album| album.uri.clone()).collect();
        let current = self.home.new_release_tracks_for == uris
            && !matches!(
                self.home.new_release_tracks,
                Loadable::NotLoaded | Loadable::Failed(_)
            );
        if current && !force {
            return;
        }
        self.home.new_release_tracks_generation += 1;
        self.home.new_release_tracks_for = uris;
        if self.home.new_release_tracks.get().is_none() {
            self.home.new_release_tracks = Loadable::Loading;
        }
        self.backend.api(ApiRequest::NewReleaseTracks {
            albums,
            generation: self.home.new_release_tracks_generation,
        });
    }

    /// Reads the songs hidden in Spotify's playlists, once per playback
    /// session.
    fn load_hidden_songs(&mut self) {
        if self.hidden_songs_requested || !self.local_ready {
            return;
        }
        self.hidden_songs_requested = true;
        let generation = self.hidden_songs_generation.next();
        self.backend.api(ApiRequest::HiddenSongs { generation });
    }

    /// Whether `playlist_uri` offers "Hide in this playlist": Spotify offers
    /// it on its own playlists, Discover Weekly and the other mixes made for
    /// the listener, and only the playback session can change it.
    pub fn can_hide_in(&self, playlist_uri: &str) -> bool {
        self.local_ready
            && crate::util::uri_id(playlist_uri)
                .filter(|_| playlist_uri.starts_with("spotify:playlist:"))
                .and_then(|id| self.known_playlist(id))
                .is_some_and(|playlist| playlist.owner.id.as_deref() == Some("spotify"))
    }

    pub fn hidden_in(&self, playlist_uri: &str, track_uri: &str) -> bool {
        self.hidden_songs
            .get(playlist_uri)
            .is_some_and(|songs| songs.contains(track_uri))
    }

    fn mark_hidden(&mut self, playlist_uri: &str, track_uri: &str, hidden: bool) {
        let changed = if hidden {
            self.hidden_songs
                .entry(playlist_uri.to_owned())
                .or_default()
                .insert(track_uri.to_owned())
        } else {
            self.hidden_songs
                .get_mut(playlist_uri)
                .is_some_and(|songs| songs.remove(track_uri))
        };
        if changed {
            self.hidden_songs_revision = self.hidden_songs_revision.wrapping_add(1);
        }
    }

    /// Greys the row out at once and lets the session tell Spotify.
    fn set_hidden_in_playlist(&mut self, playlist_uri: String, track_uri: String, hidden: bool) {
        if util::uri_kind(&track_uri) != Some("track")
            || util::uri_kind(&playlist_uri) != Some("playlist")
        {
            return;
        }
        self.mark_hidden(&playlist_uri, &track_uri, hidden);
        self.backend.api(ApiRequest::SetHiddenInPlaylist {
            playlist_uri,
            track_uri,
            hidden,
        });
    }

    /// Supersedes an older shelf request without clearing its visible cards.
    fn load_made_for_you(&mut self, force: bool) {
        self.home.made_for_you_generation += 1;
        if !self.home.made_for_you_loading {
            self.home.awaiting += 1;
        }
        self.home.made_for_you_loading = true;
        self.home.made_for_you_session_requested = self.local_ready;
        if self.home.made_for_you.get().is_none() {
            self.home.made_for_you = Loadable::Loading;
        }
        self.backend.api(ApiRequest::MadeForYou {
            generation: self.home.made_for_you_generation,
            force,
        });
    }

    /// Asks for the newest episodes of the most recently saved podcasts,
    /// once per Home refresh. Known audiobooks are skipped: librespot cannot
    /// play them.
    fn request_home_episodes(&mut self) {
        if self.home.podcasts_generation == self.home.generation {
            return;
        }
        self.home.podcasts_generation = self.home.generation;
        let shows: Vec<Show> = self
            .library
            .shows
            .items
            .iter()
            .map(|saved| &saved.show)
            .filter(|show| !show.id.is_empty() && !self.audiobook_shows.contains(&show.uri))
            .take(HOME_PODCAST_SHOWS)
            .cloned()
            .collect();
        if shows.is_empty() {
            self.home.podcasts.clear();
            self.home.podcasts_answered = true;
            return;
        }
        self.backend.api(ApiRequest::HomeEpisodes {
            shows,
            generation: self.home.generation,
        });
    }

    fn load_top_songs(&mut self, force: bool) {
        let period = self.home.top_period;
        let idx = period.index();
        if self.home.top_songs_by_period_loading[idx]
            || (!force && self.home.top_songs_by_period_complete[idx])
        {
            return;
        }
        self.home.top_songs_by_period_loading[idx] = true;
        self.home.top_songs_by_period_complete[idx] = false;
        self.home.top_songs_generation += 1;
        let generation = self.home.top_songs_generation;
        self.home.top_songs_generations[idx] = generation;

        self.home.top_songs_loading = true;
        self.home.top_songs_complete = false;
        if force || self.home.top_songs_by_period[idx].get().is_none() {
            self.home.top_songs = Loadable::Loading;
            self.home.top_songs_by_period[idx] = Loadable::Loading;
        }
        self.backend.api(ApiRequest::TopTracks {
            period,
            offset: 0,
            full: true,
            generation,
        });
    }

    pub fn set_top_period(&mut self, period: TopPeriod) {
        self.home.top_period_selected = true;
        if self.home.top_period == period {
            return;
        }
        self.home.top_period = period;
        let idx = period.index();

        match &self.home.top_tracks_by_period[idx] {
            Loadable::Loaded(tracks) => {
                self.home.top_tracks = Loadable::Loaded(tracks.clone());
            }
            Loadable::Loading => {
                self.home.top_tracks = Loadable::Loading;
            }
            Loadable::Failed(err) => {
                self.home.top_tracks = Loadable::Failed(err.clone());
                if self.network_reachable {
                    self.home.top_tracks_by_period[idx] = Loadable::Loading;
                    self.home.top_tracks = Loadable::Loading;
                    let current_max = self
                        .home
                        .top_tracks_generations
                        .iter()
                        .copied()
                        .max()
                        .unwrap_or(0)
                        .max(self.home.generation);
                    self.home.top_tracks_generations[idx] = current_max + 1;
                    let generation = self.home.top_tracks_generations[idx];
                    self.backend.api(ApiRequest::TopTracks {
                        period,
                        offset: 0,
                        full: false,
                        generation,
                    });
                }
            }
            Loadable::NotLoaded => {
                if let Some(songs) = self.home.top_songs_by_period[idx].get() {
                    let preview: Vec<Track> = songs.iter().take(20).cloned().collect();
                    self.home.top_tracks_by_period[idx] = Loadable::Loaded(preview.clone());
                    self.home.top_tracks = Loadable::Loaded(preview);
                } else if self.network_reachable {
                    self.home.top_tracks_by_period[idx] = Loadable::Loading;
                    self.home.top_tracks = Loadable::Loading;
                    let current_max = self
                        .home
                        .top_tracks_generations
                        .iter()
                        .copied()
                        .max()
                        .unwrap_or(0)
                        .max(self.home.generation);
                    self.home.top_tracks_generations[idx] = current_max + 1;
                    let generation = self.home.top_tracks_generations[idx];
                    self.backend.api(ApiRequest::TopTracks {
                        period,
                        offset: 0,
                        full: false,
                        generation,
                    });
                }
            }
        }

        self.home.top_songs = self.home.top_songs_by_period[idx].clone();
        self.home.top_songs_loading = self.home.top_songs_by_period_loading[idx];
        self.home.top_songs_complete = self.home.top_songs_by_period_complete[idx];
        self.home.top_songs_generation += 1;
        self.table_rows.remove(&Page::TopSongs);

        if matches!(self.page(), Page::TopSongs)
            && self.network_reachable
            && !self.home.top_songs_by_period_complete[idx]
            && !self.home.top_songs_by_period_loading[idx]
        {
            self.load_top_songs(false);
        }
    }

    pub fn load_recents(&mut self, force: bool) {
        if !self.network_reachable || self.recents.loading {
            return;
        }
        if self.recents.complete && !force {
            return;
        }
        if force {
            self.recents.reset();
        }
        self.recents.loading = true;
        self.recents.error = None;
        let generation = self.recents_generation.next();
        // This endpoint paginates backwards, so its continuation cursor is
        // named `before`.
        let before = self.recents.after.clone();
        self.backend.api(ApiRequest::RecentlyPlayed {
            who: RecentsFor::Panel,
            generation,
            before,
            limit: RECENTS_PAGE,
        });
    }

    pub fn load_more_recents(&mut self) {
        if !self.recents.can_load_more() {
            return;
        }
        self.load_recents(false);
    }

    pub fn reload_recents(&mut self) {
        self.load_recents(true);
    }

    pub fn load_more(&mut self, page: Page) {
        if page == Page::SoundCloudLikes {
            self.load_more_soundcloud_likes();
            return;
        }
        if matches!(&page, Page::Artist(id) | Page::Playlist(id) | Page::Album(id) | Page::Show(id) if id.contains(':'))
        {
            return;
        }

        if !self.network_reachable {
            if matches!(page, Page::LikedSongs) && !self.liked_songs.cache_checked {
                self.ensure_liked_songs();
            }
            return;
        }
        match page {
            Page::LikedSongs => {
                if !self.liked_songs.cache_checked {
                    self.ensure_liked_songs();
                } else if let Some(offset) = self.liked_songs.request_offset() {
                    self.backend.api(ApiRequest::SavedTracks {
                        offset,
                        generation: self.liked_songs.generation,
                    });
                    self.library.liked.loading = true;
                }
            }
            Page::Albums => {
                let list = &mut self.library.albums;
                if let Some(offset) = list.next_offset.filter(|_| list.can_load_more()) {
                    list.loading = true;
                    self.backend.api(ApiRequest::SavedAlbums { offset });
                }
            }
            Page::Artists => {
                let list = &mut self.library.artists;
                if list.can_load_more() {
                    list.loading = true;
                    self.backend.api(ApiRequest::FollowedArtists {
                        after: list.after.clone(),
                    });
                }
            }
            Page::Podcasts => {
                let list = &mut self.library.shows;
                if let Some(offset) = list.next_offset.filter(|_| list.can_load_more()) {
                    list.loading = true;
                    self.backend.api(ApiRequest::SavedShows { offset });
                }
            }
            Page::Episodes => {
                let list = &mut self.library.episodes;
                if let Some(offset) = list.next_offset.filter(|_| list.can_load_more()) {
                    list.loading = true;
                    self.backend.api(ApiRequest::SavedEpisodes { offset });
                }
            }
            Page::Playlist(id) => {
                if self.playlist_pages.get(&id).is_some_and(|page| {
                    page.pending_writes > 0
                        || page.optimistic_snapshot.is_some()
                        || page.items.error.is_some()
                }) {
                    return;
                }
                let restart_from_top = self.playlist_pages.get(&id).is_some_and(|page| {
                    page.items.base_offset > 0
                        && (self.pending_mixed_imports.contains(&id)
                            || self.pending_group_playlists.contains_key(&id)
                            || self.playlist_overlay.has_overlay(&id)
                            || !page.filter.trim().is_empty()
                            || self.table_sorts.contains_key(&Page::Playlist(id.clone())))
                });
                if restart_from_top {
                    self.load_playlist_items_at(&id, 0);
                    return;
                }
                if let Some(page) = self.playlist_pages.get_mut(&id) {
                    let list = &mut page.items;
                    if let Some(offset) = list
                        .window_request
                        .or(list.next_offset)
                        .filter(|_| list.can_load_more())
                    {
                        list.loading = true;
                        self.backend.api(ApiRequest::PlaylistItems {
                            id,
                            offset,
                            generation: page.generation,
                        });
                    }
                }
            }
            Page::Album(id) => {
                if let Some(page) = self.album_pages.get_mut(&id) {
                    let list = &mut page.tracks;
                    if list.base_offset > 0
                        && self.table_sorts.contains_key(&Page::Album(id.clone()))
                    {
                        self.load_generation = self.load_generation.wrapping_add(1);
                        page.generation = self.load_generation;
                        let total = list.total;
                        list.reset();
                        list.total = total;
                    }
                    if let Some(offset) = list
                        .window_request
                        .or(list.next_offset)
                        .filter(|_| list.can_load_more())
                    {
                        list.loading = true;
                        self.backend.api(ApiRequest::AlbumTracks {
                            id,
                            offset,
                            generation: page.generation,
                        });
                    }
                }
            }
            Page::Show(id) => {
                if let Some(page) = self.show_pages.get_mut(&id) {
                    let list = &mut page.episodes;
                    if let Some(offset) = list.next_offset.filter(|_| list.can_load_more()) {
                        list.loading = true;
                        self.backend.api(ApiRequest::ShowEpisodes { id, offset });
                    }
                }
            }
            Page::Home => {
                if let Some(offset) = self.library.playlists_next.take() {
                    self.library.playlists_asked = Some(offset);
                    self.backend.api(ApiRequest::MyPlaylists {
                        offset,
                        generation: self.library.playlists_generation,
                    });
                }
            }
            _ => {}
        }
    }

    fn load_window(&mut self, page: Page, position: u32) {
        if matches!(&page, Page::Artist(id) | Page::Playlist(id) | Page::Album(id) | Page::Show(id) if id.contains(':'))
        {
            return;
        }

        match page {
            Page::Playlist(id) => {
                let Some(page) = self.playlist_pages.get_mut(&id) else {
                    return;
                };
                if page.pending_writes > 0
                    || page.optimistic_snapshot.is_some()
                    || !page.filter.trim().is_empty()
                    || self.table_sorts.contains_key(&Page::Playlist(id.clone()))
                {
                    return;
                }
                let offset = page.items.window_at(position, PLAYLIST_PAGE_SIZE);
                if let Some(offset) = offset {
                    self.backend.api(ApiRequest::PlaylistItems {
                        id,
                        offset,
                        generation: page.generation,
                    });
                }
            }
            Page::Album(id) => {
                let Some(page) = self.album_pages.get_mut(&id) else {
                    return;
                };
                if self.table_sorts.contains_key(&Page::Album(id.clone())) {
                    return;
                }
                if let Some(offset) = page.tracks.window_at(position, 50) {
                    self.backend.api(ApiRequest::AlbumTracks {
                        id,
                        offset,
                        generation: page.generation,
                    });
                }
            }
            _ => {}
        }
    }

    fn retry_window(&mut self, page: Page) {
        match &page {
            Page::Playlist(id) => {
                let Some(playlist) = self.playlist_pages.get_mut(id) else {
                    return;
                };
                if playlist.pending_writes > 0 || playlist.optimistic_snapshot.is_some() {
                    // A failed snapshot confirmation must retry that confirmation
                    // before any replacement rows can be requested.
                    self.reload(page);
                    return;
                }
                if playlist.items.error.is_none() || !playlist.items.can_load_more() {
                    return;
                }
                playlist.items.error = None;
            }
            Page::Album(id) => {
                let Some(album) = self.album_pages.get_mut(id) else {
                    return;
                };
                if album.tracks.error.is_none() || !album.tracks.can_load_more() {
                    return;
                }
                album.tracks.error = None;
            }
            _ => return,
        }
        self.load_more(page);
    }

    fn load_playlist_items_at(&mut self, id: &str, offset: u32) {
        let generation = {
            let Some(page) = self.playlist_pages.get_mut(id) else {
                return;
            };
            self.load_generation += 1;
            page.generation = self.load_generation;
            let total = page.items.total;
            page.items.reset_at(offset);
            page.items.total = total;
            page.items.loading = true;
            page.tail_checked = false;
            page.cache_restored_through = None;
            page.pending_cache = None;
            page.cache_checked = true;
            page.cache_append_valid = false;
            page.local_additions.clear();
            page.optimistic_snapshot = None;
            page.snapshot_rechecks = 0;
            page.refresh_after_write = false;
            page.generation
        };
        self.clear_picked_rows();
        self.backend.api(ApiRequest::PlaylistItems {
            id: id.to_string(),
            offset,
            generation,
        });
    }

    fn reload(&mut self, page: Page) {
        if page == Page::SoundCloudLikes {
            self.refresh_soundcloud_library();
            return;
        }
        if let Page::SoundCloud(uri) = &page {
            if self.soundcloud_pages.get(uri).is_some_and(|state| {
                state.error.is_some()
                    && state
                        .content
                        .get()
                        .is_some_and(|content| content.next.is_some())
            }) {
                self.load_soundcloud_page(uri.clone(), true);
                return;
            }
            if let Some(state) = self.soundcloud_pages.get_mut(uri) {
                state.content = Loadable::NotLoaded;
                state.loading = false;
            }
            self.load_soundcloud_page(uri.clone(), false);
            return;
        }

        if matches!(&page, Page::Artist(id) | Page::Playlist(id) | Page::Album(id) | Page::Show(id) if id.contains(':'))
        {
            return;
        }

        match &page {
            Page::Home => self.load_home(true),
            Page::TopSongs => self.load_top_songs(true),
            Page::NewReleases => {
                self.load_new_releases();
                self.load_new_release_page(true);
            }
            Page::LikedSongs => {
                self.refresh_liked_songs();
                return;
            }
            Page::Albums => self.library.albums.reset(),
            Page::Artists => self.library.artists.reset(),
            Page::Podcasts => self.library.shows.reset(),
            Page::Episodes => self.library.episodes.reset(),
            Page::Playlist(id) => {
                if let Some(playlist) = self.playlist_pages.get_mut(id) {
                    playlist.items.loading = true;
                    playlist.items.error = None;
                    if playlist.pending_writes > 0 || playlist.optimistic_snapshot.is_some() {
                        // A refresh must not turn pre-write rows into a new,
                        // apparently current generation. Wait for the write's
                        // metadata confirmation before asking for rows.
                        playlist.refresh_after_write = true;
                        playlist.snapshot_rechecks = 0;
                        if playlist.pending_writes == 0 {
                            self.backend.api(ApiRequest::Playlist {
                                id: id.clone(),
                                generation: playlist.generation,
                            });
                        }
                        return;
                    }
                    playlist.refresh_after_write = false;
                    self.load_generation += 1;
                    playlist.generation = self.load_generation;
                    playlist.items.clear_windows();
                    playlist.cache_checked = true;
                    playlist.cache_restored_through = None;
                    playlist.pending_cache = None;
                    playlist.cache_append_valid = false;
                    playlist.local_additions.clear();
                    playlist.optimistic_snapshot = None;
                    playlist.snapshot_rechecks = 0;
                    self.backend.api(ApiRequest::Playlist {
                        id: id.clone(),
                        generation: playlist.generation,
                    });
                    self.backend.api(ApiRequest::PlaylistItems {
                        id: id.clone(),
                        offset: 0,
                        generation: playlist.generation,
                    });
                    return;
                }
            }
            Page::Album(id) => {
                self.album_pages.remove(id);
            }
            Page::Artist(id) => {
                self.artist_pages.remove(id);
            }
            Page::Show(id) => {
                // Refresh keeps the podcast and its episodes on screen; the
                // new episode list replaces them when it arrives.
                if self.network_reachable
                    && let Some(page) = self.show_pages.get_mut(id)
                    && matches!(page.show, Loadable::Loaded(_))
                {
                    page.episodes.loading = true;
                    page.episodes.error = None;
                    page.episodes.window_request = None;
                    self.backend.api(ApiRequest::Show { id: id.clone() });
                    return;
                }
                self.show_pages.remove(id);
            }
            Page::Radio(seed) => {
                // A new mix replaces the songs on screen when it arrives.
                if self.refresh_radio(seed) {
                    return;
                }
                self.radio_pages.remove(seed);
            }
            Page::Queue => self.queue = Loadable::NotLoaded,
            _ => {}
        }
        self.ensure_loaded(page);
    }

    fn poll_remote(&mut self, _immediate: bool) {
        if self.hybrid_owned() {
            return;
        }
        if !self.is_connected() {
            return;
        }
        self.remote_poll_pending = true;
        self.remote_polled_at = Instant::now();
        self.remote_poll_sent_at = Some(Instant::now());
        let seq = self.remote_poll_seq.next();
        self.backend.api(ApiRequest::PlaybackState { seq });
    }

    fn refresh_devices(&mut self) {
        if !self.is_connected() || self.devices_loading {
            return;
        }
        self.devices_loading = true;
        self.backend.api(ApiRequest::Devices);
    }

    fn refresh_queue(&mut self, force: bool) {
        if self.hybrid_owned() {
            self.project_hybrid();
            return;
        }
        if !self.is_connected() || !self.network_reachable {
            return;
        }
        if self.resume_only() && matches!(self.queue, Loadable::Loaded(_)) {
            // Nothing is playing anywhere and the queue on show is the
            // remembered one; a fetch could only replace it with less.
            return;
        }
        if self.queue.is_loading() && !force {
            return;
        }
        if !matches!(self.queue, Loadable::Loaded(_)) {
            self.queue = Loadable::Loading;
        }
        self.queue_sync.fetched_at = Some(Instant::now());
        let seq = self.queue_sync.seq.next();
        self.backend.api(ApiRequest::Queue { seq });
    }

    /// A chosen row of Next up plays at once, and the rows above it go
    /// with it: skips consume the queue, so the playing context and the
    /// songs queued after the chosen one stay intact. Loading the queue's
    /// rows as a fresh list instead used to take seconds, threw the
    /// context away, and left Spotify's copy of the queue to reappear.
    ///
    /// On this computer the rows above are taken out of the player's next
    /// tracks and one Next starts the chosen song, so none of the songs
    /// passed over starts to load or counts as played. Another device takes
    /// one Next per row, the only skip Spotify's API offers.
    fn play_queue_item(&mut self, index: usize, uri: String) {
        if self.resume_only() {
            // Nothing is playing anywhere, so there is no live queue to
            // consume: play the shown rows as a plain list.
            let uris: Vec<String> = self
                .queue
                .get()
                .map(|queue| {
                    queue
                        .queue
                        .iter()
                        .map(|item| item.uri().to_string())
                        .collect()
                })
                .unwrap_or_default();
            if uris.is_empty() {
                return;
            }
            let (uris, index) = cap_uris(&uris, index as u32);
            self.play_request(PlayRequest::tracks(uris).starting_at_index(index), false);
            return;
        }
        let local = matches!(self.target(), Target::Local);
        let current = self.current_track_uri();
        // A row at the top holding the song already playing is that song's
        // passed occurrence (rule 3), shown to no one and skipped by no one.
        let lead = self.stale_queue_lead();
        if local {
            // The player's next tracks follow the song it plays. Rows that
            // follow another song, as a restored or stale list does, would
            // take out the wrong songs: ask for the live queue instead.
            let follows = self.queue.get().is_some_and(|queue| {
                lead > 0
                    || current.as_deref().is_some_and(|current| {
                        queue
                            .currently_playing
                            .as_ref()
                            .is_some_and(|item| item.uri() == current)
                    })
            });
            if !follows {
                self.refresh_queue(true);
                return;
            }
        }
        let mut skips = index + 1;
        let mut skipped: Vec<Vec<String>> = Vec::new();
        let mut chosen_uris: Vec<String> = Vec::new();
        let mut consumed: Vec<String> = Vec::new();
        if let Loadable::Loaded(queue) = &mut self.queue {
            // The click names a song; if the rows shifted under the
            // pointer, the song wins over the row number.
            let position = match queue.queue.get(index) {
                Some(item) if index >= lead && item.uri() == uri => Some(index),
                _ => queue
                    .queue
                    .iter()
                    .skip(lead)
                    .position(|item| item.uri() == uri)
                    .map(|position| position + lead),
            };
            let Some(position) = position else {
                self.refresh_queue(true);
                return;
            };
            skips = position + 1 - lead;
            let mut items: Vec<_> = queue.queue.drain(..=position).collect();
            let chosen = items.pop().expect("the chosen row was just drained");
            skipped = items[lead..].iter().map(player_queue_uris).collect();
            chosen_uris = player_queue_uris(&chosen);
            consumed = items.iter().map(|item| item.uri().to_string()).collect();
            consumed.push(chosen.uri().to_string());
            queue.currently_playing = Some(chosen);
        }
        for gone in &consumed {
            if let Some(at) = self.manual_queue.iter().position(|queued| queued == gone) {
                self.remove_manual_queue_row(at);
            }
        }
        self.expect_track(uri.clone(), 0);
        self.queue_start_pending = Some(self.target());
        self.set_play_pending(vec![uri]);
        self.holds.playing.set(true);
        match self.target() {
            Target::Local => {
                // The player checks its own next tracks against these rows
                // before taking any out; a list that drifted from them, by a
                // song another device queued, falls back to a Next per row.
                self.backend.player(PlayerCommand::JumpNextQueue {
                    skipped,
                    chosen: chosen_uris,
                    fallback_steps: skips,
                });
            }
            Target::Remote(device_id) => {
                // With nothing to act on, one call earns the "pick
                // something first" toast; a skip per row would repeat it.
                if device_id.is_none() && self.remote_fresh().is_none() {
                    self.remote(RemoteAction::Next, None);
                    return;
                }
                for _ in 0..skips {
                    self.remote(RemoteAction::Next, device_id.clone());
                }
            }
        }
    }

    /// How many leading rows of Next up are songs the user queued here,
    /// so the view can give them their own section.
    pub fn queued_rows_len(&self) -> usize {
        // Before resume, use the saved manual queue to split restored rows.
        let manual = if self.manual_queue.is_empty() && self.resume_only() {
            &self.resume_queue
        } else {
            &self.manual_queue
        };
        match &self.queue {
            Loadable::Loaded(queue) => Self::end_of_queued_rows(&queue.queue, manual),
            _ => 0,
        }
    }

    /// How many leading rows of the queue the player has already passed
    /// while the queue still names another song. Spotify can answer one skip
    /// behind the player, so its first row is then the occurrence that is
    /// already playing, not the one that comes next. An anchored queue is
    /// trusted as it is: a repeated song under it really is the next row.
    pub fn stale_queue_lead(&self) -> usize {
        // A queue restored at close is the upcoming rows of a queue whose
        // current song is not live here; its first row is not a stale copy
        // of the remembered one.
        if self.resume_only() {
            return 0;
        }
        let Loadable::Loaded(queue) = &self.queue else {
            return 0;
        };
        let Some(current) = self.current_track_uri() else {
            return 0;
        };
        if queue
            .currently_playing
            .as_ref()
            .is_some_and(|item| item.uri() == current)
        {
            return 0;
        }
        usize::from(
            queue
                .queue
                .first()
                .is_some_and(|item| item.uri() == current),
        )
    }

    /// Whether the local player is the active target, so its queue can be
    /// rewritten directly. Neither the Web API nor librespot can reorder or
    /// insert into a live queue; the only way to change one is to clear it
    /// and re-add its songs in the new order, which only reaches the
    /// engine actually playing them.
    pub fn queue_locally_reorderable(&self) -> bool {
        self.hybrid_owned() || (self.local.is_active() && matches!(self.target(), Target::Local))
    }

    /// Whether the active local queue has rows that can be cleared.
    pub fn can_clear_queue(&self) -> bool {
        self.queue_locally_reorderable() && self.queued_rows_len() > 0
    }

    /// Whether the queue row at `index` is one of the manually queued
    /// songs the active local queue lets the user take out.
    pub fn can_remove_from_queue(&self, index: usize) -> bool {
        self.queue_locally_reorderable() && index < self.queued_rows_len()
    }

    /// Takes the chosen rows out of Playing next. Neither the Web API nor
    /// librespot can remove one queued song, so like a move this rewrites
    /// the local engine's queue, and only that one. A row whose index no
    /// longer holds its song is left alone.
    fn remove_from_queue(&mut self, rows: Vec<(usize, String)>) {
        if !self.queue_locally_reorderable() {
            return;
        }
        let queued_len = self.queued_rows_len();
        let Loadable::Loaded(queue) = &self.queue else {
            return;
        };
        let mut indexes: Vec<usize> = rows
            .into_iter()
            .filter(|(index, uri)| {
                *index < queued_len
                    && queue
                        .queue
                        .get(*index)
                        .is_some_and(|item| item.uri() == uri)
            })
            .map(|(index, _)| index)
            .collect();
        indexes.sort_unstable();
        indexes.dedup();
        let mut removed = std::collections::HashSet::new();
        // From the bottom up, so the rows still to go keep their indexes.
        for index in indexes.into_iter().rev() {
            let Loadable::Loaded(queue) = &mut self.queue else {
                return;
            };
            let uri = queue.queue[index].uri().to_string();
            // Copies of one song are interchangeable: the shown row's
            // occurrence among the queued rows is the same occurrence in
            // `manual_queue`, whatever order Spotify last reported.
            let occurrence = queue.queue[..index]
                .iter()
                .filter(|item| item.uri() == uri)
                .count();
            let Some(manual) = self
                .manual_queue
                .iter()
                .enumerate()
                .filter(|(_, queued)| **queued == uri)
                .nth(occurrence)
                .map(|(manual, _)| manual)
            else {
                continue;
            };
            queue.queue.remove(index);
            self.remove_manual_queue_row(manual);
            removed.insert(uri);
        }
        if removed.is_empty() {
            return;
        }
        if let Some(earlier) = self.queue_sync.removed.take_fresh() {
            removed.extend(earlier);
        }
        self.queue_sync.removed.set(removed);
        self.resync_local_queue();
    }

    /// Clears manually queued tracks while keeping the context's upcoming rows.
    fn clear_queue(&mut self) {
        if !matches!(self.target(), Target::Local) {
            return;
        }
        self.pending_album_queues.clear();
        self.last_album_queue.clear();
        // `queue_one` writes every queued song to both lists, so they hold
        // the same wishes and adding their counts asks for twice the rows
        // Next up was given. The extra row taken is the context's own copy
        // of that song, which stays. Neither list alone is the count
        // either: a pending add outlives its `manual_queue` entry once the
        // song starts.
        // Take as many rows as the longer of the two holds.
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for uri in &self.manual_queue {
            *counts.entry(uri.clone()).or_insert(0) += 1;
        }
        let mut pending: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for addition in &self.pending_queue_adds {
            *pending.entry(addition.item.uri()).or_insert(0) += 1;
        }
        for (uri, count) in pending {
            let held = counts.entry(uri.to_string()).or_insert(0);
            *held = (*held).max(count);
        }
        if let Loadable::Loaded(queue) = &mut self.queue {
            // Remove one row per queued copy, starting at the front.
            queue.queue.retain(|item| match counts.get_mut(item.uri()) {
                Some(left) if *left > 0 => {
                    *left -= 1;
                    false
                }
                _ => true,
            });
        }
        let cleared: std::collections::HashSet<String> = counts.into_keys().collect();
        if !self.manual_queue.is_empty() {
            self.session_dirty = true;
        }
        self.manual_queue.clear();
        self.pending_queue_adds.clear();
        if !cleared.is_empty() {
            self.queue_sync.cleared.set(cleared);
        }
        self.backend.player(PlayerCommand::ClearQueue);
        // Refresh to remove queued tracks added by another client.
        self.queue_sync.recheck_at = Some(Instant::now() + QUEUE_RECHECK);
        self.toast(gettext(self.locale, "Queue cleared"));
    }

    /// Current and upcoming track URIs, deduplicated in playback order.
    pub fn queue_playlist_uris(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut uris = Vec::new();
        let queued = self.queue.get();
        let rows = self.now_playing().map(|now| now.uri).into_iter().chain(
            queued
                .iter()
                .flat_map(|queue| queue.queue.iter().map(|item| item.uri().to_string())),
        );
        for uri in rows {
            if seen.insert(uri.clone()) {
                uris.push(uri);
            }
        }
        uris
    }

    /// Name for a playlist created from the queue.
    pub fn queue_playlist_name(&self) -> String {
        if let Some(context) = self.playing_context_uri()
            && let Some(name) = self.station_name(&context)
        {
            return name;
        }
        let today = jiff::Zoned::now().strftime("%Y-%m-%d").to_string();
        // Translators: Keep {date} unchanged. It is a date in YYYY-MM-DD form.
        gettext(self.locale, "Queue {date}").replace("{date}", &today)
    }

    /// Saves the queue as a new playlist.
    fn save_queue_as_playlist(&mut self) {
        let uris = self.queue_playlist_uris();
        if uris.is_empty() {
            return;
        }
        let name = self.queue_playlist_name();
        self.actions.push(Action::CreatePlaylist {
            name,
            public: false,
            add_uris: uris,
        });
    }

    /// Shows the head of Next up as playing before the engine confirms it.
    fn pop_queue_head(&mut self) {
        // A restored or stale queue has no trustworthy relationship to the
        // current player state. It can stay visible while the live queue is
        // fetched, but must not be used to guess where Next will land.
        let current = self.current_track_uri();
        let Loadable::Loaded(queue) = &mut self.queue else {
            return;
        };
        let anchored =
            current.as_deref() == queue.currently_playing.as_ref().map(PlayableItem::uri);
        if !anchored || queue.queue.is_empty() {
            return;
        }
        let item = queue.queue.remove(0);
        let uri = item.uri().to_string();
        // The queue row already has the song's details, so the player bar
        // can name it now instead of waiting for the engine to load it.
        let track = match &item {
            crate::api::models::PlayableItem::Track(track) => Some(track.clone()),
            crate::api::models::PlayableItem::Episode(_) => None,
        };
        queue.currently_playing = Some(item);
        if let Some(track) = track
            && let Some(id) = util::uri_id(&uri)
        {
            self.track_cache.entry(id.to_owned()).or_insert(track);
        }
        self.consume_manual_queue_head(&uri);
        self.queue_start_pending = Some(self.target());
        self.expect_track(uri, 0);
    }

    /// Consume one queued occurrence, retaining any later copy of this song.
    fn consume_manual_queue_head(&mut self, uri: &str) {
        if self.manual_queue.first().map(String::as_str) == Some(uri) {
            self.remove_manual_queue_row(0);
        }
    }

    fn remove_manual_queue_row(&mut self, index: usize) {
        self.manual_queue.remove(index);
        self.pending_queue_adds.retain_mut(|addition| {
            if addition.manual_index == index {
                return false;
            }
            if addition.manual_index > index {
                addition.manual_index -= 1;
            }
            true
        });
        self.session_dirty = true;
    }

    /// Whether a fetched queue predates the latest local change.
    fn queue_fetch_is_stale(&self, fetched: &Queue) -> bool {
        if self.queue_sync.stale_retries >= QUEUE_STALE_RETRIES {
            return false;
        }
        // A recent play or pop must be reflected in the fetched current row.
        if let Some(intent) = self.shown_intent()
            && fetched
                .currently_playing
                .as_ref()
                .is_none_or(|item| item.uri() != intent.uri)
        {
            return true;
        }
        // For local playback, reject a fetched current row that differs from
        // the engine's current track.
        if self.local.is_active()
            && let Some(track) = &self.local.track
            && fetched
                .currently_playing
                .as_ref()
                .is_some_and(|item| item.uri() != track.uri)
        {
            return true;
        }
        // A cleared row still on top means the clear has not landed yet.
        if let Some(cleared) = self.queue_sync.cleared.get()
            && fetched
                .queue
                .first()
                .is_some_and(|item| cleared.contains(item.uri()))
        {
            return true;
        }
        // An unchanged context order right after toggling shuffle means the
        // reordered queue has not landed yet.
        if let Some(pending) = self.queue_sync.shuffle_pending.get()
            && fetched.currently_playing.as_ref().map(|item| item.uri())
                == pending.current_uri.as_deref()
        {
            let at = Self::end_of_queued_rows(&fetched.queue, &self.manual_queue);
            let fetched_context = &fetched.queue[at..];
            if fetched_context.len() == pending.context_uris.len()
                && fetched_context
                    .iter()
                    .map(|item| item.uri())
                    .eq(pending.context_uris.iter().map(String::as_str))
            {
                return true;
            }
        }
        // A local reorder or positional insert is optimistic; reject a
        // fetch whose queued rows have not caught up to it yet.
        if self.queue_sync.reorder_pending.is_active()
            && !fetched
                .queue
                .iter()
                .take(self.manual_queue.len())
                .map(|item| item.uri())
                .eq(self.manual_queue.iter().map(String::as_str))
        {
            return true;
        }
        // A removed song still right after the queued rows means the
        // removal has not landed yet: the prefix alone cannot tell, since
        // taking out the last queued row leaves the rest of it unchanged.
        if let Some(removed) = self.queue_sync.removed.get()
            && fetched
                .queue
                .get(self.manual_queue.len())
                .is_some_and(|item| removed.contains(item.uri()))
        {
            return true;
        }
        false
    }

    fn run_search(&mut self, query: String) {
        // A channel or playlist link is a place to go, not words to look for.
        if let Some(uri) = crate::youtube::browse::page_for_link(&query) {
            self.open(Page::SoundCloud(uri));
            return;
        }
        if crate::soundcloud::browse::is_url(&query) {
            if self.search.source == SearchSource::Spotify {
                self.search.source = SearchSource::SoundCloud;
            }
            self.search.filter = SearchFilter::All;
        }
        if !query.is_empty()
            && query == self.search.committed
            && !self.search.results.needs_load()
            && self.search.error.is_none()
            && (self.search.source == SearchSource::Spotify
                || self.search.soundcloud_pending
                || self
                    .search
                    .soundcloud
                    .get()
                    .is_none_or(|results| results.errors.is_empty()))
        {
            return;
        }
        self.search.serial += 1;
        self.search.committed = query.clone();
        self.search.committed_run = None;
        self.search.error = None;
        self.search.catalogue_pending = !query.is_empty()
            && !matches!(
                self.search.source,
                SearchSource::SoundCloud | SearchSource::YouTube
            );
        // Results and their query change together. In particular, a failed
        // new query must never inherit the previous query's songs.
        self.search.results = if query.is_empty() {
            Loadable::NotLoaded
        } else {
            Loadable::Loading
        };
        self.search.youtube = Loadable::NotLoaded;
        self.search.youtube_pending = false;
        if !query.is_empty()
            && matches!(
                self.search.source,
                SearchSource::All | SearchSource::YouTube
            )
        {
            self.start_youtube_search(false);
        }
        self.search.soundcloud = Loadable::NotLoaded;
        self.search.soundcloud_request += 1;
        self.search.soundcloud_pending = false;
        self.backend.send(Command::SoundCloudSearch(
            crate::soundcloud::browse::SearchRequest {
                query: String::new(),
                serial: self.search.serial,
                request: self.search.soundcloud_request,
                more: None,
            },
        ));
        if !query.is_empty()
            && !matches!(
                self.search.source,
                SearchSource::Spotify | SearchSource::YouTube
            )
        {
            self.actions.push(Action::SearchSoundCloud {
                query: query.clone(),
                serial: self.search.serial,
            });
        }
        // An empty query also cancels requests waiting on Spotify's quota.
        self.backend.api(ApiRequest::Search {
            query: if matches!(
                self.search.source,
                SearchSource::SoundCloud | SearchSource::YouTube
            ) {
                String::new()
            } else {
                query
            },
            serial: self.search.serial,
        });
    }

    fn start_soundcloud_search(&mut self, more: Option<SoundCloudSearchKind>) {
        if self.search.soundcloud_pending
            || self.search.committed.is_empty()
            || self.search.source == SearchSource::Spotify
        {
            return;
        }
        let more = if let Some(kind) = more {
            let Some(cursor) = self
                .search
                .soundcloud
                .get()
                .and_then(|value| value.next[kind.index()].clone())
            else {
                return;
            };
            Some((kind, cursor))
        } else {
            if self.search.soundcloud.get().is_none() {
                self.search.soundcloud = Loadable::Loading;
            }
            None
        };
        self.search.soundcloud_request += 1;
        self.search.soundcloud_pending = true;
        self.backend.send(Command::SoundCloudSearch(
            crate::soundcloud::browse::SearchRequest {
                query: self.search.committed.clone(),
                serial: self.search.serial,
                request: self.search.soundcloud_request,
                more,
            },
        ));
    }

    fn soundcloud_search_finished(
        &mut self,
        request: crate::soundcloud::browse::SearchRequest,
        mut results: SoundCloudSearchResults,
    ) {
        if request.serial != self.search.serial
            || request.query != self.search.committed
            || request.request != self.search.soundcloud_request
            || self.search.source == SearchSource::Spotify
        {
            return;
        }
        self.search.soundcloud_pending = false;
        let found: Vec<Track> = results
            .tracks
            .iter()
            .chain(
                results
                    .resolved
                    .iter()
                    .flat_map(|value| value.tracks.iter()),
            )
            .cloned()
            .collect();
        self.cache_soundcloud_tracks(&found);
        if results.errors.is_empty() || !results.is_empty() {
            self.remember_search(&request.query);
        }
        if let Some((kind, _)) = request.more
            && let Some(current) = self.search.soundcloud.get_mut()
        {
            // A failed page retains its cursor and rows so Show more can retry.
            if results.errors.is_empty() {
                match kind {
                    SoundCloudSearchKind::Tracks => current.tracks.append(&mut results.tracks),
                    SoundCloudSearchKind::Playlists => {
                        current.playlists.append(&mut results.playlists)
                    }
                    SoundCloudSearchKind::Users => current.users.append(&mut results.users),
                }
                current.next[kind.index()] = results.next[kind.index()].take();
            }
            current.retry_page = (!results.errors.is_empty()).then_some(kind);
            current.errors = results.errors;
        } else {
            self.search.soundcloud = Loadable::Loaded(results);
        }
    }

    fn load_soundcloud_page(&mut self, uri: String, more: bool) {
        if uri == "youtube:likes" {
            self.load_youtube_likes_page();
            return;
        }
        if uri == crate::youtube::browse::HOME {
            self.load_youtube_home();
            return;
        }
        let page = self.soundcloud_pages.entry(uri.clone()).or_default();
        if page.loading {
            return;
        }
        let cursor = if more {
            let Some(cursor) = page.content.get().and_then(|value| value.next.clone()) else {
                return;
            };
            Some(cursor)
        } else {
            if page.content.get().is_some() {
                return;
            }
            page.content = Loadable::Loading;
            None
        };
        page.generation += 1;
        page.loading = true;
        page.error = None;
        self.backend.send(Command::SoundCloudCollection {
            uri,
            generation: page.generation,
            cursor,
        });
    }

    /// A search the debounce started while the user may still be typing.
    fn run_typed_search(&mut self, query: String) {
        let serial = self.search.serial;
        self.run_search(query);
        if self.search.serial != serial {
            self.search.committed_run = Some((self.search.edit_run, true));
        }
    }

    /// Searches for what the field holds, ending its run of typing.
    fn submit_typed_search(&mut self, query: String) {
        let run = self.search.edit_run;
        self.search.edit_run += 1;
        let serial = self.search.serial;
        self.run_search(query);
        if self.search.serial != serial
            || self.search.catalogue_pending
            || self.search.soundcloud_pending
        {
            self.search.committed_run = Some((run, false));
        }
    }

    /// Records a query that found results. While typing, a pause commits
    /// each prefix in turn, so a query that extends or shortens the one the
    /// same run recorded takes its place instead of adding another. Only an
    /// entry the run itself added is replaced.
    fn remember_search(&mut self, query: &str) {
        let query = query.trim();
        if let Some((run, typing)) = self.search.committed_run
            && self.search.typed_entry != Some((run, query.to_string()))
        {
            if let Some((entry_run, entry)) = self.search.typed_entry.take()
                && entry_run == run
                && (query.starts_with(entry.as_str()) || entry.starts_with(query))
                && self.settings.search_history.first() == Some(&entry)
            {
                self.settings.search_history.remove(0);
            }
            let added = !self
                .settings
                .search_history
                .iter()
                .any(|entry| entry == query);
            self.search.typed_entry = (typing && added).then(|| (run, query.to_string()));
        }
        self.settings.remember_search(query);
        self.settings_dirty = true;
    }

    fn search_failed(&mut self, part: &str, error: impl std::fmt::Display) {
        let message = format!("{part}: {error}");
        self.search.error = Some(match self.search.error.take() {
            Some(previous) => format!("{previous}\n{message}"),
            None => message,
        });
        if self.search.results_serial != self.search.serial && !self.search.catalogue_pending {
            self.search.results = Loadable::Failed(self.search.error.clone().unwrap());
        }
    }

    /// Resolves user IDs that do not have a cached display name.
    pub fn request_user_names(&mut self, ids: Vec<String>) {
        let unknown: Vec<String> = ids
            .into_iter()
            .filter(|id| !self.user_names.contains_key(id))
            .collect();
        if unknown.is_empty() {
            return;
        }
        for id in &unknown {
            self.user_names.insert(id.clone(), None);
        }
        self.backend.send(Command::UserNames(unknown));
    }

    /// Asks once for the play counts of the album or artist `uri`, while
    /// the playback session can read them. A read that failed is asked
    /// again on a visit a minute later.
    pub fn request_play_counts(&mut self, uri: &str) {
        if util::uri_kind(uri).is_none() {
            return;
        }
        if !self.local_ready || !self.network_reachable {
            return;
        }
        let due = match self.play_count_reads.get(uri) {
            None => true,
            Some(PlayCountRead::Failed(at)) => at.elapsed() >= PLAY_COUNT_RETRY,
            Some(PlayCountRead::Asked | PlayCountRead::Answered) => false,
        };
        if due {
            self.play_count_reads
                .insert(uri.to_string(), PlayCountRead::Asked);
            self.backend.send(Command::PlayCounts(uri.to_string()));
        }
    }

    /// Whether Spotify's play counts for the album or artist `uri` arrived,
    /// so its list shows them.
    pub fn has_play_counts(&self, uri: &str) -> bool {
        self.play_count_reads.get(uri) == Some(&PlayCountRead::Answered)
    }

    fn receive_play_counts(&mut self, uri: String, result: Result<HashMap<String, u64>, String>) {
        let read = match result {
            // An answer without a single count has nothing to show.
            Ok(counts) if !counts.is_empty() => {
                self.play_counts.extend(counts);
                PlayCountRead::Answered
            }
            Ok(_) | Err(_) => PlayCountRead::Failed(Instant::now()),
        };
        self.play_count_reads.insert(uri, read);
    }

    fn request_album_types<'a>(&mut self, albums: impl IntoIterator<Item = &'a Album>) {
        let mut uris = Vec::new();
        for album in albums {
            if album.is_single_release()
                && !album.uri.is_empty()
                && self.album_types_requested.insert(album.uri.clone())
            {
                uris.push(album.uri.clone());
            }
        }
        if !uris.is_empty() {
            self.backend.album_types(uris);
        }
    }

    pub fn request_contains(&mut self, uris: Vec<String>) {
        let mut batch = Vec::new();
        for uri in uris {
            if util::uri_kind(&uri).is_none()
                || self.saved.contains_key(&uri)
                || self.saved_pending.contains(&uri)
                || uri.starts_with("spotify:local")
            {
                continue;
            }
            self.saved_pending.insert(uri.clone());
            batch.push(uri);
            if batch.len() == CONTAINS_BATCH {
                self.backend.api(ApiRequest::Contains {
                    uris: std::mem::take(&mut batch),
                });
            }
        }
        if !batch.is_empty() {
            self.backend.api(ApiRequest::Contains { uris: batch });
        }
    }

    // ---- api responses -------------------------------------------------------

    fn cover_chosen(
        &mut self,
        id: &str,
        request: u64,
        result: Result<Option<crate::playlist_cover::Cover>, String>,
    ) {
        if let Some(Dialog::EditPlaylist {
            id: current, cover, ..
        }) = &mut self.dialog
            && current == id
            && cover.request == Some(request)
        {
            cover.request = None;
            match result {
                Ok(Some(selected)) => {
                    cover.selection = Some(selected);
                    cover.error = None;
                }
                Ok(None) => {}
                Err(error) => cover.error = Some(error),
            }
        }
    }

    fn set_playlist_cover(&mut self, id: &str, cover: &crate::playlist_cover::Cover) {
        if let Some(page) = self.playlist_pages.get_mut(id)
            && let Some(playlist) = page.playlist.get_mut()
        {
            playlist.images = cover_images(cover);
        }
        if let Some(playlists) = self.library.playlists.get_mut() {
            for playlist in playlists.iter_mut().filter(|playlist| playlist.id == id) {
                playlist.images = cover_images(cover);
            }
        }
    }

    fn reconcile_playlist_cover(&mut self, id: &str, images: &mut Vec<crate::api::models::Image>) {
        let Some(pending) = self.uploaded_covers.get_mut(id) else {
            return;
        };
        let new_urls = !images.is_empty()
            && images
                .iter()
                .all(|image| !pending.previous_urls.contains(&image.url));
        if new_urls {
            if pending.checking.is_none() {
                pending.checking = Some(images.clone());
                self.backend.send(Command::CheckPlaylistCover {
                    id: id.into(),
                    request: pending.request,
                    cover: pending.cover.clone(),
                    images: images.clone(),
                });
            } else if pending.checking.as_ref() != Some(images) {
                // Keep the latest candidate while one image is being checked.
                // Do not start parallel downloads for every metadata reply.
                pending.next_images = Some(images.clone());
            }
        }
        *images = cover_images(&pending.cover);
        if !new_urls {
            self.recheck_playlist_cover(id);
        }
    }

    fn recheck_playlist_cover(&mut self, id: &str) {
        if let Some(pending) = self.uploaded_covers.get_mut(id)
            && pending.rechecks_left > 0
            && let Some(page) = self.playlist_pages.get(id)
        {
            pending.rechecks_left -= 1;
            self.backend.api(ApiRequest::Playlist {
                id: id.into(),
                generation: page.generation,
            });
        }
    }

    fn cover_checked(
        &mut self,
        id: &str,
        request: u64,
        images: Vec<crate::api::models::Image>,
        result: Result<bool, String>,
    ) {
        let Some(pending) = self.uploaded_covers.get_mut(id) else {
            return;
        };
        if pending.request != request || pending.checking.as_ref() != Some(&images) {
            return;
        }
        pending.checking = None;
        let next_images = pending.next_images.take();
        let should_recheck = matches!(result, Ok(false));
        match result {
            Ok(true) => {
                self.uploaded_covers.remove(id);
                if let Some(page) = self.playlist_pages.get_mut(id)
                    && let Some(playlist) = page.playlist.get_mut()
                {
                    playlist.images = images.clone();
                }
                if let Some(playlists) = self.library.playlists.get_mut() {
                    for playlist in playlists.iter_mut().filter(|playlist| playlist.id == id) {
                        playlist.images = images.clone();
                    }
                }
            }
            Ok(false) => {
                pending
                    .previous_urls
                    .extend(images.into_iter().map(|image| image.url));
            }
            // The successful upload stays visible if its artwork cannot be
            // checked. A later metadata refresh can try that URL again.
            Err(_) => {}
        }
        if self.uploaded_covers.contains_key(id) {
            if let Some(mut next) = next_images {
                self.reconcile_playlist_cover(id, &mut next);
            } else if should_recheck {
                self.recheck_playlist_cover(id);
            }
        }
    }

    /// Applies an API response to the current page and ignores stale Home data.
    fn handle_api(&mut self, mut response: ApiResponse) {
        if self.playlist_link_response(&response) {
            return;
        }
        if self.hybrid_owned()
            && matches!(
                response,
                ApiResponse::PlaybackState { .. }
                    | ApiResponse::Queue { .. }
                    | ApiResponse::Transferred { .. }
                    | ApiResponse::Remote { .. }
                    | ApiResponse::QueueAdded { .. }
                    | ApiResponse::QueueBatchAdded { .. }
            )
        {
            self.remote_poll_pending = false;
            return;
        }
        match &mut response {
            ApiResponse::Playlist {
                id,
                result: Ok(playlist),
                generation,
            } => {
                if self
                    .playlist_pages
                    .get(id)
                    .is_some_and(|page| page.generation == *generation)
                {
                    self.reconcile_playlist_cover(id, &mut playlist.images);
                }
            }
            ApiResponse::MyPlaylists {
                result: Ok(page), ..
            } => {
                for playlist in &mut page.items {
                    self.reconcile_playlist_cover(&playlist.id, &mut playlist.images);
                    // A list read over the playback session names no
                    // owners it could not look up and has no mosaic covers;
                    // the list it replaces keeps showing what it had.
                    if let Some(listed) = self.library_entry(&playlist.id) {
                        playlist.fill_from(listed);
                    }
                }
            }
            _ => {}
        }
        match response {
            ApiResponse::Me(result) => match result {
                Ok(user) => {
                    // Spotify only takes playback commands from Premium
                    // accounts, here or on any device, so a Free account
                    // is told once rather than left pressing play.
                    let free = user
                        .product
                        .as_deref()
                        .is_some_and(|product| product != "premium");
                    if free && !self.premium_notice_shown {
                        self.premium_notice_shown = true;
                        self.dialog = Some(Dialog::PremiumNeeded);
                    }
                    let due = std::mem::take(&mut self.account_caches_due);
                    let changed = self.user_id() != Some(user.id.as_str());
                    if changed {
                        self.rootlist = self
                            .rootlist_cache
                            .as_ref()
                            .filter(|cached| cached.account_id == user.id)
                            .map(|cached| cached.entries.clone())
                            .unwrap_or_default();
                        self.editable_by_grant.clear();
                    }
                    if changed || due {
                        self.request_account_caches();
                    }
                    self.user = Some(user);
                    if changed || due {
                        self.request_youtube_likes();
                        // A playlist cache read answered before the profile
                        // arrived was set aside, as it could not be matched
                        // to an account. Those pages read their cache again.
                        for page in self.playlist_pages.values_mut() {
                            if !page.cache_checked {
                                page.cache_requested = None;
                            }
                        }
                    }
                    let page = self.page().clone();
                    self.ensure_loaded(page);
                    if let Some(now) = self.now_playing() {
                        self.request_contains(vec![now.uri]);
                    }
                }
                Err(error) => {
                    if matches!(error, crate::api::ApiError::SignInExpired) {
                        self.auth = AuthStatus::Failed(
                            gettext(
                                self.locale,
                                "Your Spotify sign-in expired. Please sign in again.",
                            )
                            .into_owned(),
                        );
                    } else {
                        self.toast_error(
                            // Translators: {error} is an error message.
                            gettext(self.locale, "Couldn't load your profile: {error}")
                                .replace("{error}", &error.to_string()),
                        );
                    }
                }
            },
            ApiResponse::Devices(result) => {
                self.devices_loading = false;
                self.devices_fetched_at = Some(Instant::now());
                match result {
                    Ok(devices) => {
                        self.devices = devices;
                        self.bind_soloist_device();
                        self.control_devices_stale = true;
                        if let Some(name) = self.pending_transfer_to.peek().cloned() {
                            // The receiver's own id keeps another device of the
                            // same name from taking over. A rescan can drop the
                            // receiver; then the name has to do.
                            let ids: Vec<_> = self
                                .receivers
                                .iter()
                                .filter(|receiver| receiver.name == name)
                                .filter_map(|receiver| receiver.device_id.clone())
                                .collect();
                            let matching = self
                                .devices
                                .iter()
                                .find(|device| {
                                    device.name == name
                                        && (ids.is_empty()
                                            || device
                                                .id
                                                .as_ref()
                                                .is_some_and(|id| ids.contains(id)))
                                })
                                .and_then(|device| device.id.clone());
                            if let Some(id) = matching {
                                self.pending_transfer_to.clear();
                                let play = self.activating_play
                                    || self.now_playing().is_some_and(|now| now.playing);
                                self.transfer_remote(id, play);
                            } else if !self.pending_transfer_to.is_active() {
                                self.pending_transfer_to.clear();
                            } else {
                                self.devices_fetched_at = None;
                            }
                        }
                        if let Some(selected) = &self.selected_device
                            && !self.receivers.iter().any(|receiver| {
                                crate::sonos::is_sonos(receiver)
                                    && receiver.device_id.as_deref() == Some(selected.as_str())
                            })
                            && !self
                                .devices
                                .iter()
                                .any(|device| device.id.as_deref() == Some(selected.as_str()))
                        {
                            self.selected_device = None;
                        }
                    }
                    Err(error) => self.toast_error(
                        // Translators: {error} is an error message.
                        gettext(self.locale, "Couldn't list devices: {error}")
                            .replace("{error}", &error.to_string()),
                    ),
                }
            }
            ApiResponse::PlaybackState { seq, result } => {
                if !self.remote_poll_seq.is_current(seq) {
                    // An older poll finishing late describes the past.
                    return;
                }
                self.remote_poll_pending = false;
                match result {
                    Ok(state) => {
                        self.reconcile_remote_volume(seq, state.as_ref());
                        let previous_uri = self.remote.as_ref().and_then(|remote| {
                            remote
                                .state
                                .item
                                .as_ref()
                                .map(|item| item.uri().to_string())
                        });
                        let previous_shuffle = self
                            .remote
                            .as_ref()
                            .map(|remote| remote.state.shuffle_state);
                        self.remote = state.map(|state| RemoteSnapshot {
                            state,
                            received_at: Instant::now(),
                        });
                        if let (Some(previous), Some(current)) = (
                            previous_shuffle,
                            self.remote
                                .as_ref()
                                .map(|remote| remote.state.shuffle_state),
                        ) && previous != current
                            && !self.holds.shuffle_echo.is_active()
                        {
                            // Accept shuffle changes from another device.
                            self.shuffle_wanted = current;
                        }
                        if let Some(context) = self
                            .remote
                            .as_ref()
                            .and_then(|remote| remote.state.context.as_ref())
                            .map(|context| context.uri.clone())
                        {
                            // Ignore the old context while a takeover settles.
                            let stale = self
                                .holds
                                .assumed_context
                                .get()
                                .is_some_and(|assumed| assumed.uri != context);
                            if !stale {
                                self.note_recent_context(&context);
                            }
                        }
                        let uri = self.remote.as_ref().and_then(|remote| {
                            remote
                                .state
                                .item
                                .as_ref()
                                .map(|item| item.uri().to_string())
                        });
                        self.reconcile_remote_track_intent(seq, uri.as_deref());
                        if let Some(remote) = &self.remote
                            && let Some(device) = &remote.state.device
                            && device.id.is_some()
                            && let Some(known) =
                                self.devices.iter_mut().find(|known| known.id == device.id)
                        {
                            known.is_active = true;
                            known.volume_percent = device.volume_percent;
                        }
                        // Agreement settles a press however long Spotify took.
                        if let Some(remote) = &self.remote {
                            self.holds.playing.resolve(&remote.state.is_playing);
                        }
                        if uri != previous_uri {
                            self.on_now_playing_changed();
                        }
                    }
                    Err(error) => log::debug!("playback state unavailable: {error}"),
                }
                // A push that came in while this poll was out may describe
                // something it missed.
                self.poll_remote_push_if_due();
            }
            ApiResponse::Queue { seq, result } => {
                if !self.queue_sync.seq.is_current(seq) {
                    // A newer request supersedes this response.
                    return;
                }
                // Partial reads and read failures must preserve optimistic
                // additions while Spotify is still accepting their writes.
                let writing_queue = self
                    .pending_queue_batches
                    .values()
                    .any(|target| *target == self.target());
                if writing_queue
                    || result
                        .as_ref()
                        .is_ok_and(|fetched| self.queue_fetch_is_stale(fetched))
                {
                    // Keep the optimistic queue and retry after a stale
                    // response. Accept Spotify's state after the retry limit.
                    self.queue_sync.stale_retries = self.queue_sync.stale_retries.saturating_add(1);
                    self.queue_sync.recheck_at = Some(Instant::now() + QUEUE_RECHECK);
                    return;
                }
                self.queue_sync.stale_retries = 0;
                if result.is_ok() {
                    self.queue_sync.settle_optimistic();
                }
                self.queue = Loadable::from_result(result);
                self.reconcile_pending_queue();
                if let Some(queue) = self.queue.get() {
                    let uris: Vec<String> = queue
                        .queue
                        .iter()
                        .map(|item| item.uri().to_string())
                        .collect();
                    self.request_contains(uris);
                }
            }
            ApiResponse::RecentlyPlayed {
                who,
                generation,
                limit,
                result,
            } => match who {
                RecentsFor::Stats => {
                    if let Ok(page) = &result {
                        self.stats_note_recent(&page.items);
                    }
                }
                RecentsFor::Home => {
                    if let Ok(page) = &result {
                        self.stats_note_recent(&page.items);
                    }
                    if generation != self.home.generation {
                        return;
                    }
                    if let Ok(page) = &result {
                        self.note_recent_contexts(&page.items);
                    }
                    let items = result
                        .as_ref()
                        .map(|page| page.items.clone())
                        .map_err(|error| error.to_string());
                    let changed = items.is_ok();
                    self.home.refresh_failed |= !changed;
                    self.home.recently_played.refresh(items);
                    self.home_answered(changed);
                }
                RecentsFor::Panel => {
                    if !self.recents_generation.is_current(generation) {
                        return;
                    }
                    self.recents.loading = false;
                    self.recents.loaded_once = true;
                    match result {
                        Ok(page) => self.absorb_recents(page, limit),
                        Err(error) => self.recents.error = Some(error.to_string()),
                    }
                }
            },
            ApiResponse::TopTracks {
                period,
                offset,
                full,
                generation,
                result,
            } => {
                let idx = period.index();
                if full {
                    if generation != self.home.top_songs_generations[idx] {
                        return;
                    }
                    match result {
                        Ok(page) => {
                            let received = page.items.len() as u32;
                            let tracks = page.items;
                            let uris: Vec<String> =
                                tracks.iter().map(|track| track.uri.clone()).collect();
                            self.request_contains(uris);
                            if offset == 0 {
                                self.home.top_songs_by_period[idx] = Loadable::Loaded(tracks);
                            } else if let Some(current) =
                                self.home.top_songs_by_period[idx].get_mut()
                            {
                                current.extend(tracks);
                            }
                            if self.home.top_tracks_by_period[idx].get().is_none()
                                && let Some(loaded) = self.home.top_songs_by_period[idx].get()
                            {
                                let preview = loaded.iter().take(20).cloned().collect();
                                self.home.top_tracks_by_period[idx] = Loadable::Loaded(preview);
                                if self.home.top_period == period {
                                    self.home.top_tracks =
                                        self.home.top_tracks_by_period[idx].clone();
                                }
                            }
                            if page.next.is_some() && received > 0 && offset + received < 100 {
                                self.backend.api(ApiRequest::TopTracks {
                                    period,
                                    offset: offset + received,
                                    full: true,
                                    generation,
                                });
                            } else {
                                self.home.top_songs_by_period_loading[idx] = false;
                                self.home.top_songs_by_period_complete[idx] = true;
                            }
                            if self.home.top_period == period {
                                self.home.top_songs = self.home.top_songs_by_period[idx].clone();
                                self.home.top_songs_loading =
                                    self.home.top_songs_by_period_loading[idx];
                                self.home.top_songs_complete =
                                    self.home.top_songs_by_period_complete[idx];
                            }
                        }
                        Err(error) => {
                            self.home.top_songs_by_period[idx].refresh(Err::<Vec<Track>, _>(error));
                            self.home.top_songs_by_period_loading[idx] = false;
                            if self.home.top_period == period {
                                self.home.top_songs = self.home.top_songs_by_period[idx].clone();
                                self.home.top_songs_loading = false;
                            }
                        }
                    }
                } else {
                    if generation != self.home.top_tracks_generations[idx] {
                        return;
                    }
                    match result {
                        Ok(page) => {
                            let tracks = page.items;
                            let uris: Vec<String> =
                                tracks.iter().map(|track| track.uri.clone()).collect();
                            self.request_contains(uris);
                            self.home.top_tracks_by_period[idx] = Loadable::Loaded(tracks.clone());
                            if self.home.top_period == period {
                                self.home.top_tracks = Loadable::Loaded(tracks);
                            }
                            if generation == self.home.generation {
                                self.home_answered(true);
                            } else {
                                self.store_home_cache();
                            }
                        }
                        Err(error) => {
                            self.home.top_tracks_by_period[idx]
                                .refresh(Err::<Vec<Track>, _>(error.to_string()));
                            if self.home.top_period == period
                                && offset == 0
                                && self.home.top_tracks.get().is_none()
                            {
                                self.home.top_tracks = Loadable::Failed(error.to_string());
                            }
                            if generation == self.home.generation {
                                self.home.refresh_failed = true;
                                self.home_answered(false);
                            }
                        }
                    }
                }
            }
            ApiResponse::TopArtists { generation, result } => {
                if generation != self.home.generation {
                    return;
                }
                let changed = result.is_ok();
                self.home.refresh_failed |= !changed;
                self.home.top_artists.refresh(result);
                self.home_answered(changed);
            }
            ApiResponse::MadeForYou {
                generation,
                personalized,
                result,
                top_mixes,
            } => {
                if generation != self.home.made_for_you_generation {
                    return;
                }
                let changed = result.is_ok();
                self.home.refresh_failed |= !changed;
                if changed {
                    self.home.made_for_you_personalized = personalized;
                }
                self.home.made_for_you.refresh(result);
                self.home.top_mixes.refresh(top_mixes);
                if self.home.made_for_you_loading {
                    self.home.made_for_you_loading = false;
                    self.home_answered(changed);
                }
            }
            ApiResponse::NewReleases { generation, result } => {
                if generation != self.home.new_releases_generation {
                    return;
                }
                let changed = result.is_ok();
                self.home.refresh_failed |= !changed;
                self.home.new_releases.refresh(result);
                if self.home.new_releases_loading {
                    self.home.new_releases_loading = false;
                    self.home_answered(changed);
                }
                if *self.page() == Page::NewReleases {
                    self.load_new_release_page(false);
                }
            }
            ApiResponse::NewReleaseTracks { generation, result } => {
                if generation != self.home.new_release_tracks_generation {
                    return;
                }
                if let Ok(tracks) = &result {
                    let uris: Vec<String> = tracks.iter().map(|track| track.uri.clone()).collect();
                    self.request_contains(uris);
                }
                self.home.new_release_tracks.refresh(result);
            }
            ApiResponse::HiddenSongs { generation, result } => {
                if !self.hidden_songs_generation.is_current(generation) {
                    return;
                }
                match result {
                    Ok(pairs) => {
                        let mut hidden: HashMap<String, HashSet<String>> = HashMap::new();
                        for (playlist, track) in pairs {
                            hidden.entry(playlist).or_default().insert(track);
                        }
                        self.hidden_songs = hidden;
                        self.hidden_songs_revision = self.hidden_songs_revision.wrapping_add(1);
                    }
                    Err(error) => {
                        log::warn!("could not read the hidden songs: {error}");
                        self.hidden_songs_requested = false;
                    }
                }
            }
            ApiResponse::HiddenInPlaylistSet {
                playlist_uri,
                track_uri,
                hidden,
                result: Err(error),
            } => {
                // Spotify turned the change away: the row goes back.
                self.mark_hidden(&playlist_uri, &track_uri, !hidden);
                self.toast_error(error.to_string());
            }
            ApiResponse::HiddenInPlaylistSet { .. } => {}
            // A reload reads the playlists from the top again under a new
            // generation, so a page any earlier load asked for no longer
            // continues the list, whatever its offset. Within one load, only
            // the later page on its way is taken, and only once.
            ApiResponse::MyPlaylists {
                offset, generation, ..
            } if generation != self.library.playlists_generation
                || (offset > 0 && self.library.playlists_asked != Some(offset)) => {}
            ApiResponse::MyPlaylists { offset, result, .. } => match result {
                Ok(page) => {
                    self.library.playlists_asked = None;
                    let next_offset = page.next_offset();
                    let shown = match &mut self.library.playlists_incoming {
                        Some(incoming) => {
                            incoming.extend(page.items);
                            false
                        }
                        None => {
                            match &mut self.library.playlists {
                                Loadable::Loaded(existing) if offset > 0 => {
                                    existing.extend(page.items)
                                }
                                slot => *slot = Loadable::Loaded(page.items),
                            }
                            true
                        }
                    };
                    self.library.playlists_next = next_offset;
                    if next_offset.is_some() {
                        self.load_more(Page::Home);
                        if self.library.playlists_asked.is_none() {
                            // Offline, the next page was not asked for. The
                            // load ends with what is shown, and the network
                            // coming back reads the list again.
                            let library = &mut self.library;
                            library.playlists_incoming = None;
                            library.playlists_loading_since = None;
                            library.playlists_retry_at = Some(Instant::now());
                        }
                    } else {
                        let generation = self.library.playlists_generation;
                        let library = &mut self.library;
                        if let Some(incoming) = library.playlists_incoming.take() {
                            library.playlists = Loadable::Loaded(incoming);
                        }
                        library.playlists_whole = true;
                        library.playlists_loading_since = None;
                        // This load was asked for after these changes were
                        // confirmed, so its list tells of them itself.
                        library
                            .playlists_edits
                            .retain(|edit| edit.settled_by.is_none_or(|by| by > generation));
                        // Load folder order after all playlists arrive.
                        self.read_rootlist();
                    }
                    if shown || next_offset.is_none() {
                        self.apply_playlist_edits();
                        self.fill_blank_playlists();
                        self.note_listed_playlists();
                    }
                    if next_offset.is_none() {
                        self.store_library_cache();
                    }
                }
                Err(error) => {
                    let library = &mut self.library;
                    library.playlists_asked = None;
                    library.playlists_loading_since = None;
                    let refreshing = library.playlists_incoming.take().is_some();
                    if matches!(
                        error,
                        crate::api::ApiError::RateLimited | crate::api::ApiError::Network(_)
                    ) || error.status().is_some_and(|status| status >= 500)
                    {
                        library.playlists_retry_at = Some(Instant::now() + PLAYLISTS_RETRY);
                    }
                    if refreshing {
                        // The list shown stays; it is read again later.
                        log::warn!("could not refresh the playlist list: {error}");
                    } else if offset == 0 {
                        library.playlists = Loadable::Failed(error.to_string());
                    } else {
                        self.toast_error(
                            // Translators: {error} is an error message.
                            gettext(self.locale, "Couldn't load more playlists: {error}")
                                .replace("{error}", &error.to_string()),
                        );
                    }
                }
            },
            ApiResponse::Playlist {
                id,
                generation,
                mut result,
            } => {
                if self
                    .playlist_pages
                    .get(&id)
                    .is_none_or(|page| page.generation != generation || page.pending_writes > 0)
                {
                    return;
                }
                let stale_write_snapshot = self.playlist_pages.get_mut(&id).is_some_and(|page| {
                    let Some(expected) = page.optimistic_snapshot.as_deref() else {
                        return false;
                    };
                    let reported = result
                        .as_ref()
                        .ok()
                        .and_then(|playlist| playlist.snapshot_id.as_deref());
                    if reported == Some(expected) {
                        page.optimistic_snapshot = None;
                        page.snapshot_rechecks = 0;
                        false
                    } else if result.is_ok() {
                        page.snapshot_rechecks = page.snapshot_rechecks.saturating_add(1);
                        true
                    } else {
                        false
                    }
                });
                if stale_write_snapshot {
                    let page = self.playlist_pages.get_mut(&id).unwrap();
                    if page.snapshot_rechecks <= 3 {
                        self.backend.api(ApiRequest::Playlist { id, generation });
                    } else {
                        page.refresh_after_write = false;
                        page.items.fail(
                            gettext(
                                self.locale,
                                "Spotify hasn't confirmed your playlist changes yet. Try refreshing again.",
                            )
                            .into_owned(),
                        );
                    }
                    return;
                }
                if let Ok(playlist) = &mut result {
                    // A header read over the streaming session lacks what
                    // the Web API gave: the account's own name, and the
                    // library list's public flag, owner name, and cover.
                    if playlist.owner.display_name.is_none() {
                        playlist.owner.display_name = self.own_name(playlist.owner.id.as_deref());
                    }
                    // The owner's avatar comes from the profile view only
                    // the session can ask, so whoever owns the page shown
                    // is asked about once, next to the names already being
                    // resolved for the songs' adders.
                    if let Some(owner) = playlist.owner.id.clone().filter(|owner| !owner.is_empty())
                    {
                        self.request_user_names(vec![owner]);
                    }
                    if let Some(listed) = self.library_entry(&id) {
                        playlist.fill_from(listed);
                    }
                    if let Some(image) = pick_image(&playlist.images, 64) {
                        self.tint_for(Some(image));
                    }
                }
                let mut refresh_rows = false;
                if let Some(page) = self.playlist_pages.get_mut(&id) {
                    if page.refresh_after_write || page.optimistic_snapshot.is_some() {
                        match &result {
                            Ok(_) => refresh_rows = page.refresh_after_write,
                            Err(error) => {
                                page.refresh_after_write = false;
                                page.items.fail(friendly_page_error(self.locale, error));
                            }
                        }
                    }
                    let old_snapshot = page
                        .playlist
                        .get()
                        .and_then(|playlist| playlist.snapshot_id.as_deref());
                    let new_snapshot = result
                        .as_ref()
                        .ok()
                        .and_then(|playlist| playlist.snapshot_id.as_deref());
                    if old_snapshot.is_some() && old_snapshot != new_snapshot {
                        page.items.clear_windows();
                        page.cache_saved_through = None;
                        page.cache_saved_rows = 0;
                        page.cache_saved_total = None;
                        page.cache_append_valid = false;
                        page.cache_restored_through = None;
                    }
                    if let Ok(playlist) = &result
                        && page.items.loaded_once
                    {
                        page.items.total = Some(playlist.track_total());
                    }
                    page.playlist.refresh(result);
                }
                self.try_adopt_playlist_cache(&id);
                self.checkpoint_playlist_cache(&id);
                if refresh_rows {
                    self.reload(Page::Playlist(id));
                }
            }
            ApiResponse::PlaylistItems {
                id,
                offset,
                generation,
                result,
            } => {
                if self.playlist_pages.get(&id).is_none_or(|page| {
                    page.generation != generation
                        || page.pending_writes > 0
                        || page.optimistic_snapshot.is_some()
                }) {
                    return;
                }
                let mut uris = Vec::new();
                let mut adders: Vec<String> = Vec::new();
                let mut tracks = Vec::new();
                let cache_key = Page::Playlist(id.clone());
                if let Some(page) = self.playlist_pages.get_mut(&id) {
                    match result {
                        _ if page
                            .cache_restored_through
                            .is_some_and(|cached| offset < cached)
                            && page.items.window_request != Some(offset) =>
                        {
                            // The initial request was already in flight when
                            // a longer cached prefix was restored.
                        }
                        Ok(mut items) => {
                            note_availability(&mut self.playlist_availability, &items.items);
                            fill_availability(&self.playlist_availability, &mut items.items);
                            tracks = items
                                .items
                                .iter()
                                .filter_map(|item| match item.playable() {
                                    Some(PlayableItem::Track(track)) => Some(track.clone()),
                                    _ => None,
                                })
                                .collect();
                            uris = items
                                .items
                                .iter()
                                .filter_map(|item| item.playable())
                                .map(|item| item.uri().to_string())
                                .collect();
                            adders = items
                                .items
                                .iter()
                                .filter_map(|item| item.added_by.as_ref()?.id.clone())
                                .filter(|id| !id.is_empty())
                                .collect();
                            page.contributors.extend(adders.iter().cloned());
                            let extends_checkpoint = offset > 0
                                && page.items.base_offset == 0
                                && page.items.loaded_once
                                && page.items.window_request.is_none()
                                && page.items.windows.is_empty()
                                && page.items.next_offset == Some(offset)
                                && page.items.total == Some(items.total)
                                && page.items.items.len() <= offset as usize
                                && page.items_generation == generation;
                            let extends_cached_rows = offset > 0
                                && page.items.loaded_once
                                && page.items.window_request.is_none()
                                && page.items.windows.is_empty()
                                && page.items.next_offset == Some(offset)
                                && page.items.total == Some(items.total)
                                && u32::try_from(page.items.items.len())
                                    .ok()
                                    .and_then(|len| page.items.base_offset.checked_add(len))
                                    == Some(offset)
                                && self.table_rows.get(&cache_key).is_some_and(|cache| {
                                    cache.generation == generation
                                        && cache.items_revision == page.items.revision
                                        && cache.user_names_revision == self.user_names_revision
                                        && cache.playlist_positions.is_some()
                                        && cache.playlist_raw_count == page.items.items.len()
                                });
                            if !extends_checkpoint {
                                page.cache_append_valid = false;
                            }
                            page.items.absorb(offset, items);
                            page.items_generation = generation;
                            if extends_cached_rows
                                && let Some(cache) = self.table_rows.get_mut(&cache_key)
                            {
                                cache.playlist_append_revision = Some(page.items.revision);
                            }
                        }
                        Err(error) => page.items.fail(friendly_page_error(self.locale, &error)),
                    }
                }
                for track in &tracks {
                    self.remember_track_recording(track);
                }
                self.request_contains(uris);
                self.request_user_names(adders);
                if self.playlist_overlay.get(&id).is_some_and(|overlay| {
                    overlay
                        .entries
                        .iter()
                        .any(|entry| entry.anchor.position_only)
                }) && self
                    .playlist_pages
                    .get(&id)
                    .is_some_and(|page| page.items.is_complete())
                {
                    let tracks = self.source_tracks(&id);
                    if self
                        .playlist_overlay
                        .get_mut(&id)
                        .resolve_positions(&tracks)
                    {
                        self.save_playlist_sources();
                    }
                }
                self.sample_playlist_tail(&id);
                self.checkpoint_playlist_cache(&id);
                // A sorted table means the whole list, not the loaded part.
                if self.table_sorts.contains_key(&Page::Playlist(id.clone()))
                    || self.playlist_overlay.has_overlay(&id)
                    || self.pending_mixed_imports.contains(&id)
                    || self.pending_group_playlists.contains_key(&id)
                {
                    self.group_playlists_loaded(&id);
                    if self.pending_mixed_imports.contains(&id)
                        && self
                            .playlist_pages
                            .get(&id)
                            .is_some_and(|page| page.items.is_complete())
                    {
                        self.pending_mixed_imports.remove(&id);
                        self.actions.push(Action::ImportMixedPlaylist(id.clone()));
                    }
                    self.load_more(Page::Playlist(id));
                }
            }
            ApiResponse::PlaylistSample {
                id,
                generation,
                result,
            } => {
                if self
                    .playlist_pages
                    .get(&id)
                    .is_none_or(|page| page.generation != generation)
                {
                    return;
                }
                let mut adders: Vec<String> = Vec::new();
                if let Ok(items) = result
                    && let Some(page) = self.playlist_pages.get_mut(&id)
                {
                    adders = items
                        .items
                        .iter()
                        .filter_map(|item| item.added_by.as_ref()?.id.clone())
                        .filter(|id| !id.is_empty())
                        .collect();
                    page.contributors.extend(adders.iter().cloned());
                }
                self.request_user_names(adders);
            }
            ApiResponse::PlaylistCreated(result) => {
                self.playlist_busy = false;
                match result {
                    Ok(playlist) => {
                        self.toast(
                            // Translators: {name} is a playlist name.
                            gettext(self.locale, "Created {name}")
                                .replace("{name}", &playlist.name),
                        );
                        let settled_by = self.library.playlists_generation + 1;
                        self.edit_playlists(PlaylistEdit {
                            uri: playlist.uri.clone(),
                            added: Some(playlist.clone()),
                            settled_by: Some(settled_by),
                        });
                        self.saved.insert(playlist.uri.clone(), true);
                        self.store_library_cache();
                        if let Some(Dialog::CreatePlaylist { add_uris, .. }) = self.dialog.take()
                            && !add_uris.is_empty()
                        {
                            self.backend.api(ApiRequest::AddToPlaylist {
                                playlist_id: playlist.id.clone(),
                                playlist_name: playlist.name.clone(),
                                uris: add_uris,
                                position: None,
                            });
                        }
                        self.open(Page::Playlist(playlist.id));
                    }
                    Err(error) => {
                        self.toast_error(
                            // Translators: {error} is an error message.
                            gettext(self.locale, "Couldn't create the playlist: {error}")
                                .replace("{error}", &error.to_string()),
                        )
                    }
                }
            }
            ApiResponse::PlaylistCoverUploaded {
                id,
                request,
                previous_urls,
                cover,
                result,
            } => {
                if self.cover_uploads.get(&id) != Some(&request) {
                    return;
                }
                self.cover_uploads.remove(&id);
                if let Some(Dialog::EditPlaylist {
                    id: current,
                    cover: draft,
                    ..
                }) = &mut self.dialog
                    && *current == id
                    && draft.uploading == Some(request)
                {
                    draft.uploading = None;
                    draft.error = result
                        .as_ref()
                        .err()
                        .map(|error| cover_error(self.locale, error));
                    if result.is_ok() {
                        draft.selection = None;
                    }
                }
                match result {
                    Ok(()) => {
                        self.set_playlist_cover(&id, &cover);
                        self.uploaded_covers.insert(
                            id.clone(),
                            crate::playlist_cover::PendingCover {
                                cover,
                                previous_urls,
                                request,
                                checking: None,
                                next_images: None,
                                rechecks_left: 3,
                            },
                        );
                        if let Some(page) = self.playlist_pages.get(&id) {
                            self.backend.api(ApiRequest::Playlist {
                                id,
                                generation: page.generation,
                            });
                        }
                        self.toast(gettext(self.locale, "Playlist cover updated"));
                    }
                    Err(error) => self.toast_error(cover_error(self.locale, &error)),
                }
            }
            ApiResponse::PlaylistUpdated { id, result } => {
                self.playlist_busy = false;
                match result {
                    Ok(()) => {
                        self.toast(gettext(self.locale, "Playlist updated"));
                        self.playlist_pages.remove(&id);
                        self.load_playlists();
                        if matches!(self.page(), Page::Playlist(current) if *current == id) {
                            self.ensure_loaded(Page::Playlist(id));
                        }
                    }
                    Err(error) => {
                        self.toast_error(
                            // Translators: {error} is an error message.
                            gettext(self.locale, "Couldn't update the playlist: {error}")
                                .replace("{error}", &error.to_string()),
                        )
                    }
                }
            }
            ApiResponse::PlaylistDuplicatesChecked {
                playlist_id,
                playlist_name,
                items,
                position,
                result,
            } => match result {
                Ok(duplicate_uris) if duplicate_uris.is_empty() => {
                    self.add_to_playlist_now(playlist_id, playlist_name, items, position)
                }
                Ok(duplicate_uris) => {
                    self.playlist_busy = false;
                    self.confirm_duplicates(Dialog::ConfirmPlaylistDuplicates {
                        playlist_id,
                        playlist_name,
                        items,
                        position,
                        duplicate_uris,
                    });
                }
                Err(error) => {
                    // A failed read must not take away an edit the account is
                    // still allowed to make. The write reports its own error.
                    log::debug!("could not check playlist for duplicates: {error}");
                    self.add_to_playlist_now(playlist_id, playlist_name, items, position);
                }
            },
            ApiResponse::PlaylistItemsChanged {
                id,
                message,
                result,
            } => {
                self.playlist_busy = false;
                if let Some(page) = self.playlist_pages.get_mut(&id) {
                    page.pending_writes = page.pending_writes.saturating_sub(1);
                }
                match result {
                    Ok(snapshot) => {
                        if !message.is_empty() {
                            self.toast(message);
                        }
                        let mut generation = None;
                        if let Some(page) = self.playlist_pages.get_mut(&id) {
                            if let Some(playlist) = page.playlist.get_mut() {
                                playlist.snapshot_id = snapshot.clone();
                            }
                            if snapshot.is_some() {
                                page.optimistic_snapshot = snapshot.clone();
                                page.snapshot_rechecks = 0;
                            }
                            generation = Some(page.generation);
                        }
                        if let Some(playlists) = self.library.playlists.get_mut() {
                            for playlist in playlists.iter_mut().filter(|p| p.id == id) {
                                playlist.snapshot_id = snapshot.clone();
                            }
                        }
                        self.checkpoint_playlist_cache(&id);
                        // Reconcile metadata in the background. The mutation
                        // response and local rows are enough to keep the page;
                        // no item page is discarded or downloaded again.
                        if let Some(generation) = generation {
                            self.backend.api(ApiRequest::Playlist { id, generation });
                        }
                    }
                    Err(error) => {
                        self.toast_error(
                            // Translators: {error} is an error message.
                            gettext(self.locale, "Playlist change failed: {error}")
                                .replace("{error}", &error.to_string()),
                        );
                        if let Some(page) = self.playlist_pages.get_mut(&id) {
                            page.optimistic_snapshot = None;
                            page.snapshot_rechecks = 0;
                        }
                        self.load_playlist_items_at(&id, 0);
                        if let Some(page) = self.playlist_pages.get(&id) {
                            self.backend.api(ApiRequest::Playlist {
                                id,
                                generation: page.generation,
                            });
                        }
                    }
                }
            }
            ApiResponse::PlaylistFollowChanged {
                id,
                followed,
                result,
            } => match result {
                Ok(()) => {
                    self.settle_playlist_edit(&format!("spotify:playlist:{id}"), true);
                    self.saved
                        .insert(format!("spotify:playlist:{id}"), followed);
                    self.toast(if followed {
                        gettext(self.locale, "Added to Your Library")
                    } else {
                        gettext(self.locale, "Removed from Your Library")
                    });
                    self.load_playlists();
                    if !followed && matches!(self.page(), Page::Playlist(current) if *current == id)
                    {
                        self.open(Page::Home);
                    }
                }
                Err(error) => {
                    self.settle_playlist_edit(&format!("spotify:playlist:{id}"), false);
                    self.saved
                        .insert(format!("spotify:playlist:{id}"), !followed);
                    self.toast_error(
                        // Translators: {error} is an error message.
                        gettext(self.locale, "Couldn't update the playlist: {error}")
                            .replace("{error}", &error.to_string()),
                    );
                }
            },
            ApiResponse::SavedTracks {
                offset,
                generation,
                account_id,
                result,
            } => {
                if generation != self.liked_songs.generation
                    || self.user_id() != account_id.as_deref()
                {
                    return;
                }
                let mut more = false;
                let succeeded = result.is_ok();
                match result {
                    Ok(page) => {
                        for item in &page.items {
                            let uri = item.track.uri.clone();
                            self.remember_track_recording(&item.track);
                            if !self.saved_writes.contains_key(&uri)
                                && self.liked_songs.intent(&uri).is_none()
                            {
                                self.set_saved_state(uri, true);
                            }
                        }
                        more = self.liked_songs.absorb(
                            offset,
                            page,
                            jiff::Timestamp::now().as_second(),
                        );
                    }
                    Err(error) => self
                        .liked_songs
                        .fail(friendly_api_error(self.locale, &error)),
                }
                if !more {
                    self.sync_liked_songs();
                    self.checkpoint_liked_songs(false);
                }
                if succeeded && (more || self.table_sorts.contains_key(&Page::LikedSongs)) {
                    self.load_more(Page::LikedSongs);
                }
            }
            // A reset shelf is read again from the top, so a page asked for
            // before the reset no longer continues it.
            ApiResponse::SavedAlbums { offset, .. }
                if self.library.albums.next_offset != Some(offset) => {}
            ApiResponse::SavedAlbums { offset, result } => match result {
                Ok(page) => {
                    self.request_album_types(page.items.iter().map(|item| &item.album));
                    for item in &page.items {
                        self.saved.insert(item.album.uri.clone(), true);
                    }
                    self.library.albums.absorb(offset, page);
                }
                Err(error) => self
                    .library
                    .albums
                    .fail(friendly_api_error(self.locale, &error)),
            },
            ApiResponse::FollowedArtists { after, result } => {
                let list = &mut self.library.artists;
                // A reset shelf is read again from the top, so a page asked
                // for before the reset no longer continues it.
                if after != list.after {
                    return;
                }
                list.loading = false;
                list.loaded_once = true;
                match result {
                    Ok(page) => {
                        if after.is_none() {
                            list.items.clear();
                        }
                        let received = page.items.len();
                        for artist in &page.items {
                            self.saved.insert(artist.uri.clone(), true);
                        }
                        list.items.extend(page.items);
                        let next = page.cursors.and_then(|cursors| cursors.after);
                        list.complete = next.is_none() || received == 0;
                        list.after = next;
                        list.error = None;
                    }
                    Err(error) => list.error = Some(friendly_api_error(self.locale, &error)),
                }
            }
            ApiResponse::SavedShows { offset, .. }
                if self.library.shows.next_offset != Some(offset) => {}
            ApiResponse::SavedShows { offset, result } => match result {
                Ok(page) => {
                    for item in &page.items {
                        self.saved.insert(item.show.uri.clone(), true);
                    }
                    let unknown: Vec<String> = page
                        .items
                        .iter()
                        .map(|item| item.show.uri.clone())
                        .filter(|uri| self.audiobooks_requested.insert(uri.clone()))
                        .collect();
                    if !unknown.is_empty() {
                        self.backend.send(Command::AudiobookShows(unknown));
                    }
                    self.library.shows.absorb(offset, page);
                    if offset == 0 && self.home.requested {
                        self.request_home_episodes();
                    }
                }
                Err(error) => self
                    .library
                    .shows
                    .fail(friendly_api_error(self.locale, &error)),
            },
            ApiResponse::HomeEpisodes { generation, .. } if generation != self.home.generation => {}
            ApiResponse::HomeEpisodes { result, .. } => match result {
                Ok(podcasts) => {
                    self.home.podcasts = podcasts;
                    self.home.podcasts_answered = true;
                    self.store_home_cache();
                }
                // The shelf is an extra: without an answer it keeps what it
                // showed, or stays hidden.
                Err(error) => log::debug!("podcast episodes for Home unavailable: {error}"),
            },
            ApiResponse::SavedEpisodes { offset, .. }
                if self.library.episodes.next_offset != Some(offset) => {}
            ApiResponse::SavedEpisodes { offset, result } => match result {
                Ok(page) => {
                    for item in &page.items {
                        self.saved.insert(item.episode.uri.clone(), true);
                    }
                    self.library.episodes.absorb(offset, page);
                }
                Err(error) => self
                    .library
                    .episodes
                    .fail(friendly_api_error(self.locale, &error)),
            },
            ApiResponse::SavedChanged {
                uris,
                saved,
                result,
            } => {
                let current_uris: Vec<String> = uris
                    .iter()
                    .filter(|uri| {
                        self.saved_writes
                            .get(*uri)
                            .is_none_or(|wanted| *wanted == saved)
                    })
                    .cloned()
                    .collect();
                for uri in &uris {
                    if self.saved_writes.get(uri) == Some(&saved) {
                        self.saved_writes.remove(uri);
                    }
                }
                match result {
                    Ok(()) => {
                        for uri in &current_uris {
                            self.set_saved_state(uri.clone(), saved);
                            match util::uri_kind(uri) {
                                Some("track") => {
                                    if self.liked_songs.intent(uri).is_some() {
                                        self.liked_songs.confirm(uri, saved, true);
                                    } else if !saved {
                                        self.library.liked.retain(|item| item.track.uri != *uri);
                                        if let Some(total) = self.library.liked.total.as_mut() {
                                            *total = total.saturating_sub(1);
                                        }
                                    }
                                }
                                Some("album") => self.library.albums.reset(),
                                Some("artist") => self.library.artists.reset(),
                                Some("show") => self.library.shows.reset(),
                                Some("episode") => self.library.episodes.reset(),
                                _ => {}
                            }
                        }
                        let message = match (
                            current_uris.first().and_then(|uri| util::uri_kind(uri)),
                            saved,
                        ) {
                            (Some("track"), true) => gettext(self.locale, "Added to Liked Songs"),
                            (Some("track"), false) => {
                                gettext(self.locale, "Removed from Liked Songs")
                            }
                            (Some("artist"), true) => gettext(self.locale, "Following artist"),
                            (Some("artist"), false) => gettext(self.locale, "Unfollowed artist"),
                            (_, true) => gettext(self.locale, "Saved to Your Library"),
                            (_, false) => gettext(self.locale, "Removed from Your Library"),
                        };
                        if !current_uris.is_empty() {
                            self.toast(message);
                        }
                    }
                    Err(error) => {
                        for uri in &current_uris {
                            self.set_saved_state(uri.clone(), !saved);
                            self.liked_songs.confirm(uri, saved, false);
                        }
                        if !current_uris.is_empty() {
                            self.toast_error(
                                // Translators: {error} is an error message.
                                gettext(self.locale, "Couldn't update your library: {error}")
                                    .replace("{error}", &error.to_string()),
                            );
                        }
                    }
                }
                if self.liked_songs.cache_checked && self.liked_songs.has_confirmed_changes() {
                    self.sync_liked_songs();
                    self.checkpoint_liked_songs(true);
                    self.liked_recheck_at = Some(Instant::now() + Duration::from_secs(5));
                }
            }
            ApiResponse::Contains { uris, result } => {
                for uri in &uris {
                    self.saved_pending.remove(uri);
                }
                if let Ok(flags) = result {
                    for (uri, flag) in uris.into_iter().zip(flags) {
                        if !self.saved_writes.contains_key(&uri)
                            && self.liked_songs.intent(&uri).is_none()
                        {
                            self.set_saved_state(uri, flag);
                        }
                    }
                }
            }
            ApiResponse::SearchStarted { query, serial } => {
                if serial == self.search.serial && query == self.search.committed {
                    self.search.catalogue_pending = true;
                }
            }
            ApiResponse::PlaySearch {
                query,
                serial,
                result,
            } => {
                if !self.play_search_serial.is_current(serial) {
                    // Superseded by a newer search or by something the
                    // user played meanwhile.
                    return;
                }
                match result {
                    Ok(Some(uri)) => self.actions.push(Action::PlaySearchMatch { uri, serial }),
                    Ok(None) => self.toast(
                        gettext(
                            self.locale,
                            // Translators: {query} is the words someone searched for.
                            "Nothing on Spotify matches \u{201c}{query}\u{201d}",
                        )
                        .replace("{query}", &query),
                    ),
                    Err(error) => self.toast_error(
                        gettext(
                            self.locale,
                            // Translators: {query} is the words someone searched for; {error} is an error message.
                            "Couldn't search for \u{201c}{query}\u{201d}: {error}",
                        )
                        .replace("{query}", &query)
                        .replace("{error}", &error.to_string()),
                    ),
                }
            }
            ApiResponse::Search {
                query,
                serial,
                result,
            } => {
                if serial != self.search.serial
                    || query != self.search.committed
                    || self.search.source == SearchSource::SoundCloud
                    || self.search.source == SearchSource::YouTube
                {
                    return;
                }
                self.search.catalogue_pending = false;
                match result {
                    Ok(results) => {
                        let uris = results
                            .tracks
                            .iter()
                            .flat_map(|page| page.items.iter())
                            .map(|track| track.uri.clone())
                            .collect();
                        self.request_contains(uris);
                        self.remember_search(&query);
                        self.search.results = Loadable::Loaded(results);
                        self.search.results_serial = serial;
                    }
                    Err(error) => self.search_failed(&gettext(self.locale, "Search"), error),
                }
            }
            ApiResponse::Artist { id, result } => {
                if let Ok(artist) = &result {
                    if let Some(image) = pick_image(&artist.images, 64) {
                        self.tint_for(Some(image));
                    }
                    if let Some(page) = self.artist_pages.get_mut(&id)
                        && page.top_tracks.needs_load()
                    {
                        page.top_tracks = Loadable::Loading;
                        self.backend
                            .api(ApiRequest::ArtistTopTracks { id: id.clone() });
                    }
                }
                if let Some(page) = self.artist_pages.get_mut(&id) {
                    page.artist = match result {
                        Ok(artist) => Loadable::Loaded(artist),
                        Err(error) => Loadable::Failed(friendly_api_error(self.locale, &error)),
                    };
                }
            }
            ApiResponse::ArtistTopTracks { id, result } => {
                if let Ok(tracks) = &result {
                    let uris: Vec<String> = tracks.iter().map(|track| track.uri.clone()).collect();
                    self.request_contains(uris);
                }
                if let Some(page) = self.artist_pages.get_mut(&id) {
                    page.top_tracks = match result {
                        Ok(tracks) => Loadable::Loaded(tracks),
                        Err(error) => Loadable::Failed(friendly_api_error(self.locale, &error)),
                    };
                }
            }
            ApiResponse::ArtistAlbums {
                id,
                groups,
                offset,
                result,
            } => {
                if let Ok(albums) = &result {
                    self.request_album_types(albums.items.iter());
                }
                if let Some(page) = self.artist_pages.get_mut(&id) {
                    let list = page.albums.entry(groups).or_default();
                    match result {
                        Ok(albums) => list.absorb(offset, albums),
                        Err(error) => list.fail(friendly_api_error(self.locale, &error)),
                    }
                }
            }
            ApiResponse::RelatedArtists { id, result } => {
                if let Some(page) = self.artist_pages.get_mut(&id) {
                    page.related = match result {
                        Ok(artists) => Loadable::Loaded(artists),
                        Err(error) => Loadable::Failed(friendly_api_error(self.locale, &error)),
                    };
                }
            }
            ApiResponse::Album { id, result } => {
                // An earlier Web API header has no page generation. Once the
                // session resolves a countdown page, its preview and playable
                // cache own this album; a late generic header cannot replace it.
                if self
                    .album_pages
                    .get(&id)
                    .is_some_and(|page| page.prerelease.is_some())
                {
                    return;
                }
                let mut uris = Vec::new();
                if let Ok(album) = &result {
                    self.request_album_types(std::iter::once(album));
                }
                if let Ok(album) = &result
                    && let Some(image) = pick_image(&album.images, 64)
                {
                    self.tint_for(Some(image));
                }
                if let Some(page) = self.album_pages.get_mut(&id) {
                    match result {
                        Ok(mut album) => {
                            if let Some(tracks) = album.tracks.take() {
                                uris = tracks.items.iter().map(|track| track.uri.clone()).collect();
                                page.tracks.absorb(0, tracks);
                            }
                            page.album = Loadable::Loaded(album);
                            if !page.tracks.loaded_once {
                                page.tracks.loading = true;
                                self.backend.api(ApiRequest::AlbumTracks {
                                    id,
                                    offset: 0,
                                    generation: page.generation,
                                });
                            }
                        }
                        Err(error) => {
                            page.album = Loadable::Failed(friendly_api_error(self.locale, &error))
                        }
                    }
                }
                self.request_contains(uris);
            }
            ApiResponse::AlbumTracks {
                id,
                offset,
                generation,
                result,
            } => {
                if self
                    .album_pages
                    .get(&id)
                    .is_none_or(|page| page.generation != generation)
                {
                    return;
                }
                let mut uris = Vec::new();
                if let Some(page) = self.album_pages.get_mut(&id) {
                    match result {
                        Ok(tracks) => {
                            uris = tracks.items.iter().map(|track| track.uri.clone()).collect();
                            page.tracks.absorb(offset, tracks);
                        }
                        Err(error) => page.tracks.fail(friendly_api_error(self.locale, &error)),
                    }
                }
                self.request_contains(uris);
                // A sorted table means the whole list, not the loaded part.
                if self.table_sorts.contains_key(&Page::Album(id.clone())) {
                    self.load_more(Page::Album(id));
                }
            }
            ApiResponse::AlbumQueueTracks {
                request,
                offset,
                result,
            } => {
                self.receive_album_queue(request, offset, result);
            }
            ApiResponse::Show { id, result } => {
                if let Ok(show) = &result
                    && let Some(image) = pick_image(&show.images, 64)
                {
                    self.tint_for(Some(image));
                }
                if let Some(page) = self.show_pages.get_mut(&id) {
                    match result {
                        Ok(mut show) => {
                            if let Some(episodes) = show.episodes.take() {
                                page.episodes.absorb(0, episodes);
                            }
                            page.show = Loadable::Loaded(show);
                            // A first load, or a refresh whose answer carried
                            // no episodes, asks for the list from the start.
                            if !page.episodes.loaded_once || page.episodes.loading {
                                page.episodes.loading = true;
                                self.backend.api(ApiRequest::ShowEpisodes { id, offset: 0 });
                            }
                        }
                        // A failed refresh keeps the podcast on screen.
                        Err(error) if matches!(page.show, Loadable::Loaded(_)) => {
                            page.episodes.fail(friendly_api_error(self.locale, &error));
                        }
                        Err(error) => {
                            page.show = Loadable::Failed(friendly_api_error(self.locale, &error))
                        }
                    }
                }
            }
            ApiResponse::ShowEpisodes { id, offset, result } => {
                if let Some(page) = self.show_pages.get_mut(&id) {
                    match result {
                        Ok(episodes) => page.episodes.absorb(offset, episodes),
                        Err(error) => page.episodes.fail(friendly_api_error(self.locale, &error)),
                    }
                }
            }
            ApiResponse::ArtistGenres { id, result } => {
                if let Ok(artist) = result {
                    self.stats_artist_genres(id, artist.genres);
                }
            }
            ApiResponse::StatsSong { result } => {
                if let Ok(track) = result {
                    self.stats_song_artists(&track);
                }
            }
            ApiResponse::Track { id, result } => {
                self.track_requests.remove(&id);
                match result {
                    Ok(track) => {
                        self.remember_track_recording(&track);
                        self.request_recording_candidates(&track);
                        if self.liked_songs.update_track(&track) {
                            self.sync_liked_songs();
                        }
                        self.resolve_pasted_song(
                            &format!("spotify:track:{id}"),
                            Some(PlayableItem::Track(track.clone())),
                        );
                        self.track_cache.insert(id.clone(), track);
                        let current_lyrics = self.lyrics.uri.as_deref()
                            == Some(format!("spotify:track:{id}").as_str());
                        self.track_used.insert(id, Instant::now());
                        if current_lyrics
                            && (self.show_lyrics_panel || self.lyrics.fullscreen.is_some())
                        {
                            self.frame_now = None;
                            self.request_lyrics();
                        }
                    }
                    Err(error) => {
                        self.resolve_pasted_song(&format!("spotify:track:{id}"), None);
                        if self.pending_link.as_deref()
                            == Some(format!("spotify:track:{id}").as_str())
                        {
                            self.pending_link = None;
                            self.toast_error(
                                // Translators: {error} is an error message.
                                gettext(self.locale, "Cannot open this song: {error}")
                                    .replace("{error}", &error.to_string()),
                            );
                        }
                    }
                }
            }
            // Only a link asks for an episode; its podcast's page is the
            // nearest thing to a page for it.
            ApiResponse::Episode { result, .. } => match result {
                Ok(episode) => match episode.show.filter(|show| !show.id.is_empty()) {
                    Some(show) => self.open(Page::Show(show.id)),
                    None => self.toast_error(gettext(
                        self.locale,
                        "This episode's podcast is not on Spotify",
                    )),
                },
                Err(error) => self.toast_error(
                    // Translators: {error} is an error message.
                    gettext(self.locale, "Cannot open this episode: {error}")
                        .replace("{error}", &error.to_string()),
                ),
            },
            ApiResponse::Remote { action, result } => {
                if let RemoteAction::Volume { request, .. } = action {
                    let Some(pending) = &mut self.holds.remote_volume else {
                        return;
                    };
                    if pending.request != request {
                        // An earlier write must not settle a newer adjustment.
                        return;
                    }
                    if result.is_ok() {
                        pending.after_poll = Some(self.remote_poll_seq.current());
                    }
                }
                if matches!(action, RemoteAction::Play(_) | RemoteAction::Pause) {
                    self.clear_play_pending();
                }
                match result {
                    Ok(()) => {
                        self.remote_recheck_at = Some(Instant::now() + REMOTE_RECHECK);
                        self.remote_command_at = Some(Instant::now());
                        if matches!(action, RemoteAction::Shuffle(_)) {
                            self.queue_sync.recheck_at = Some(Instant::now() + QUEUE_RECHECK);
                            if self.queue_sync.shuffle_pending.is_set() {
                                self.queue_sync.shuffle_pending.touch();
                            } else {
                                self.note_shuffle_pending();
                            }
                        }
                    }
                    Err(error) => {
                        self.holds.playing.clear();
                        self.holds.remote_position.clear();
                        if matches!(action, RemoteAction::Volume { .. }) {
                            self.holds.remote_volume = None;
                        }
                        if matches!(
                            action,
                            RemoteAction::Play(_) | RemoteAction::Next | RemoteAction::Previous
                        ) && self.holds.intent.peek().is_some_and(|intent| {
                            matches!(intent.confirmation, TrackConfirmation::Remote { .. })
                        }) {
                            self.holds.intent.clear();
                        }
                        let hint = if error.status() == Some(404) {
                            format!(
                                " {}",
                                gettext(
                                    self.locale,
                                    "Choose a device from the devices menu first."
                                )
                            )
                        } else {
                            String::new()
                        };
                        self.toast_error(format!(
                            "{}: {error}.{hint}",
                            remote_action_label(self.locale, &action)
                        ));
                    }
                }
                self.poll_remote_soon();
            }
            ApiResponse::Transferred { device_id, result } => match result {
                Ok(()) => {
                    self.selected_device = Some(device_id);
                    self.show_devices = false;
                    self.remote_command_at = Some(Instant::now());
                    self.poll_remote_soon();
                    self.refresh_devices();
                }
                Err(error) => self.toast_error(
                    // Translators: {error} is an error message.
                    gettext(self.locale, "Couldn't switch device: {error}")
                        .replace("{error}", &error.to_string()),
                ),
            },
            ApiResponse::QueueAdded { label: _, result } => match result {
                Ok(()) => {
                    // Refresh the queue after the optimistic update.
                    self.refresh_queue(true);
                }
                Err(error) => self.toast_error(
                    // Translators: {error} is an error message.
                    gettext(self.locale, "Couldn't add to queue: {error}")
                        .replace("{error}", &error.to_string()),
                ),
            },
            ApiResponse::QueueBatchAdded {
                request,
                added,
                result,
            } => {
                if self.pending_queue_batches.remove(&request).as_ref() != Some(&self.target()) {
                    return;
                }
                if result.is_err() {
                    self.remove_failed_queue_adds(request, added);
                }
                for addition in &mut self.pending_queue_adds {
                    if addition.write.is_some_and(|(write, _)| write == request) {
                        addition.write = None;
                        addition.at = Instant::now();
                    }
                }
                if let Err(error) = result {
                    self.toast_error(
                        // Translators: {error} is an error message.
                        gettext(self.locale, "Couldn't add to queue: {error}")
                            .replace("{error}", &error.to_string()),
                    );
                }
                self.refresh_queue(true);
            }
        }
    }

    /// Makes the next poll due within 700 ms, whatever the interval: it
    /// counts back from the longest one, so a window hidden meanwhile does
    /// not put a follow-up poll off.
    fn poll_remote_soon(&mut self) {
        self.remote_polled_at = Instant::now() - REMOTE_POLL_UNSEEN + Duration::from_millis(700);
    }

    /// Playback changed somewhere else, by a push rather than a poll: poll
    /// after `delay`, and no sooner than `REMOTE_PUSH_SPACING` after the
    /// last poll. Pushes before that poll goes out fold into it, and one
    /// arriving while a poll is out brings one more once it is back.
    fn remote_pushed(&mut self, delay: Duration) {
        if self.hybrid_owned() || !self.is_connected() || self.offline {
            return;
        }
        let now = Instant::now();
        let spaced = self
            .remote_poll_sent_at
            .map_or(now, |at| at + REMOTE_PUSH_SPACING);
        let due = spaced.max(now + delay);
        self.remote_push_due = Some(self.remote_push_due.map_or(due, |known| known.min(due)));
        self.poll_remote_push_if_due();
    }

    fn poll_remote_push_if_due(&mut self) {
        let Some(due) = self.remote_push_due else {
            return;
        };
        if self.remote_poll_pending || Instant::now() < due {
            return;
        }
        self.remote_push_due = None;
        self.poll_remote(true);
    }

    /// The active remote device's volume moved elsewhere: shown at once,
    /// unless a volume chosen here is still on its way, which outranks it
    /// until a poll settles it.
    fn handle_remote_volume(&mut self, device_id: &str, volume: u8) {
        if self.hybrid_owned() || self.holds.remote_volume.is_some() {
            return;
        }
        let Some(device) = self
            .remote
            .as_mut()
            .and_then(|remote| remote.state.device.as_mut())
            .filter(|device| device.id.as_deref() == Some(device_id))
        else {
            return;
        };
        device.volume_percent = Some(volume.min(100));
        if let Some(known) = self
            .devices
            .iter_mut()
            .find(|known| known.id.as_deref() == Some(device_id))
        {
            known.volume_percent = Some(volume.min(100));
        }
    }

    // ---- navigation ------------------------------------------------------------

    pub fn open(&mut self, page: Page) {
        self.pending_link = None;
        self.prerelease.cancel();
        self.touch_page(&page);
        if *self.page() == page {
            self.ensure_loaded(page.clone());
            self.retain_table_rows(&page);
            return;
        }
        self.history.truncate(self.history_index + 1);
        self.history.push(page.clone());
        if self.history.len() > 60 {
            self.history.remove(0);
        }
        self.history_index = self.history.len() - 1;
        self.show_devices = false;
        self.ensure_loaded(page.clone());
        self.retain_table_rows(&page);
        self.evict_stale_pages();
    }

    /// Hands the app a Spotify link from outside, a canonical URI as
    /// [`crate::link::parse`] makes it: the window comes forward and the
    /// page opens once the account is signed in.
    pub fn open_link(&mut self, uri: String) {
        self.actions.push(Action::OpenLink(uri));
    }

    /// Opens the page behind the pending link once the account is signed
    /// in. A song and an episode have no page of their own here, so the
    /// album's and the podcast's open, once Spotify has said which.
    fn open_pending_link(&mut self) {
        let Some(uri) = self.pending_link.clone() else {
            return;
        };
        if crate::youtube::is_track_uri(&uri)
            || crate::soundcloud::is_uri(&uri)
            || crate::link::soundcloud_url(&uri).is_some()
        {
            self.pending_link = None;
            self.try_hybrid_start(PlayRequest::context(uri), false, None);
            return;
        }
        if self.user.is_none() {
            return;
        }
        if let Some(query) = crate::link::search_query(&uri) {
            self.pending_link = None;
            self.actions.push(Action::Search(query));
            self.actions.push(Action::FocusSearch);
            return;
        }
        if let Some(page) = Page::from_uri(&uri) {
            self.pending_link = None;
            self.open(page);
            return;
        }
        let id = util::uri_id(&uri).unwrap_or_default().to_string();
        match util::uri_kind(&uri) {
            Some("prerelease") => {
                if !self.prerelease.is_open() {
                    let generation = self.prerelease.next();
                    self.backend.send(Command::Prerelease { uri, generation });
                }
            }
            Some("track") => {
                if let Some(track) = self.read_cached_track(&id) {
                    self.pending_link = None;
                    let album = track
                        .album
                        .as_ref()
                        .map(|album| album.id.clone())
                        .filter(|id| !id.is_empty());
                    match album {
                        Some(album) => self.open(Page::Album(album)),
                        None => self.toast_error(gettext(
                            self.locale,
                            "This song's album is not on Spotify",
                        )),
                    }
                } else if self.track_requests.insert(id.clone()) {
                    // The answer lands in the cache, and the link waits
                    // for the next frame to find it there.
                    self.backend.api(ApiRequest::Track { id });
                }
            }
            Some("episode") => {
                self.pending_link = None;
                self.backend.api(ApiRequest::Episode { id });
            }
            _ => {
                self.pending_link = None;
                self.toast_error(gettext(
                    self.locale,
                    "Encore cannot open this kind of Spotify link",
                ));
            }
        }
    }

    fn receive_prerelease(
        &mut self,
        uri: &str,
        generation: u64,
        result: Result<crate::prerelease::Prerelease, String>,
    ) {
        if self.user.is_none()
            || self.pending_link.as_deref() != Some(uri)
            || !self.prerelease.is_awaiting(generation)
        {
            return;
        }
        self.pending_link = None;
        self.prerelease.cancel();
        match result {
            Ok(data) => {
                let id = data.album.id.clone();
                self.load_generation = self.load_generation.wrapping_add(1);
                let mut tracks = PagedList::default();
                tracks.absorb(
                    0,
                    crate::api::models::Page {
                        items: data
                            .tracks
                            .iter()
                            .flatten()
                            .filter(|track| track.is_playable == Some(true))
                            .cloned()
                            .collect(),
                        total: data
                            .tracks
                            .iter()
                            .flatten()
                            .filter(|track| track.is_playable == Some(true))
                            .count() as u32,
                        ..Default::default()
                    },
                );
                self.album_pages.insert(
                    id.clone(),
                    AlbumPage {
                        generation: self.load_generation,
                        album: Loadable::Loaded(data.album.clone()),
                        prerelease: Some(data),
                        tracks,
                    },
                );
                self.open(Page::Album(id));
            }
            Err(error) => self.toast_error(error),
        }
    }

    fn receive_prerelease_saved(
        &mut self,
        uri: &str,
        saved: bool,
        generation: u64,
        result: Result<(), String>,
    ) {
        for page in self
            .album_pages
            .values_mut()
            .filter(|page| page.generation == generation)
        {
            if let Some(data) = &mut page.prerelease
                && data.album.uri == uri
                && data.saving
                && data.saved == Some(saved)
            {
                settle_presave(
                    &mut data.saved,
                    &mut data.saving,
                    &mut data.save_error,
                    &result,
                );
                return;
            }
        }
        // A pre-save pressed on an artist's upcoming release, answered for
        // the action that sent it. An answer from before that action has
        // another generation and leaves the shown state alone.
        for page in self.artist_pages.values_mut() {
            let Some(releases) = page.upcoming.get_mut() else {
                continue;
            };
            for release in releases {
                if release.save_request == Some(generation)
                    && release.album_uri.as_deref() == Some(uri)
                    && release.saving
                    && release.saved == Some(saved)
                {
                    release.save_request = None;
                    settle_presave(
                        &mut release.saved,
                        &mut release.saving,
                        &mut release.save_error,
                        &result,
                    );
                    return;
                }
            }
        }
    }

    /// An artist page's upcoming release answer. A late answer for an older
    /// request cannot replace what a newer visit asked for.
    fn receive_upcoming(
        &mut self,
        artist_id: &str,
        generation: u64,
        result: Result<Vec<crate::session_reads::Upcoming>, String>,
    ) {
        let Some(page) = self.artist_pages.get_mut(artist_id) else {
            return;
        };
        if page.upcoming_generation != generation {
            return;
        }
        page.upcoming = match result {
            Ok(releases) => Loadable::Loaded(releases),
            Err(error) => {
                log::debug!("upcoming releases unavailable for {artist_id}: {error}");
                Loadable::Failed(error)
            }
        };
    }

    pub fn can_go_back(&self) -> bool {
        self.history_index > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.history_index + 1 < self.history.len()
    }

    fn touch_page(&mut self, page: &Page) {
        self.page_used.insert(page.clone(), Instant::now());
    }

    fn read_cached_track(&mut self, id: &str) -> Option<Track> {
        let track = self
            .track_cache
            .get(id)
            .filter(|track| util::uri_kind(&track.uri) == Some("track"))
            .cloned()?;
        self.track_used.insert(id.to_owned(), Instant::now());
        Some(track)
    }

    /// Drops page caches that exceed the cap, keeping the open page, the
    /// playing context, and the most recently used pages. History does not
    /// protect a page from the cap. Track metadata is an LRU of 800.
    /// Table-row copies of dropped playlist and album pages go with them.
    /// The covers' colours and the accounts' artist links, which only ever
    /// grow, are held to a size too.
    fn evict_stale_pages(&mut self) {
        const MAX_PLAYLIST_PAGES: usize = 12;
        const MAX_ALBUM_PAGES: usize = 16;
        const MAX_ARTIST_PAGES: usize = 10;
        const MAX_SHOW_PAGES: usize = 8;
        const MAX_RADIO_PAGES: usize = 6;
        const MAX_SOUNDCLOUD_PAGES: usize = 8;
        const MAX_TRACK_CACHE: usize = 800;

        let mut protected_playlists = HashSet::new();
        for (id, page) in &self.playlist_pages {
            if page.pending_writes > 0 || page.optimistic_snapshot.is_some() {
                protected_playlists.insert(id.clone());
            }
        }
        let mut protected_albums = HashSet::new();
        let mut protected_artists = HashSet::new();
        let mut protected_shows = HashSet::new();
        let mut protected_radios = HashSet::new();
        let mut protected_soundcloud = HashSet::new();
        if let Some(seed) = self
            .playing_context_uri()
            .and_then(|uri| util::station_seed(&uri))
        {
            protected_radios.insert(seed);
        }
        if let Some(uri) = self.playing_context_uri()
            && self.soundcloud_pages.contains_key(&uri)
        {
            protected_soundcloud.insert(uri);
        }
        // A page still loading would start again from nothing, its answer
        // set aside as stale.
        for (uri, page) in &self.soundcloud_pages {
            if page.loading {
                protected_soundcloud.insert(uri.clone());
            }
        }
        match self.page() {
            Page::Playlist(id) => {
                protected_playlists.insert(id.clone());
            }
            Page::Album(id) => {
                protected_albums.insert(id.clone());
            }
            Page::Artist(id) => {
                protected_artists.insert(id.clone());
            }
            Page::Show(id) => {
                protected_shows.insert(id.clone());
            }
            Page::Radio(seed) => {
                protected_radios.insert(seed.clone());
            }
            Page::SoundCloud(uri) => {
                protected_soundcloud.insert(uri.clone());
            }
            _ => {}
        }
        if let Some(uri) = self.playing_context_uri()
            && let Some(kind) = util::uri_kind(&uri)
            && let Some(id) = util::uri_id(&uri)
        {
            match kind {
                "playlist" => {
                    protected_playlists.insert(id.to_string());
                }
                "album" => {
                    protected_albums.insert(id.to_string());
                }
                "artist" => {
                    protected_artists.insert(id.to_string());
                }
                "show" => {
                    protected_shows.insert(id.to_string());
                }
                _ => {}
            }
        }
        evict_lru_map(
            &mut self.playlist_pages,
            &self.page_used,
            |id| Page::Playlist(id.to_string()),
            &protected_playlists,
            MAX_PLAYLIST_PAGES,
        );
        evict_lru_map(
            &mut self.album_pages,
            &self.page_used,
            |id| Page::Album(id.to_string()),
            &protected_albums,
            MAX_ALBUM_PAGES,
        );
        evict_lru_map(
            &mut self.artist_pages,
            &self.page_used,
            |id| Page::Artist(id.to_string()),
            &protected_artists,
            MAX_ARTIST_PAGES,
        );
        evict_lru_map(
            &mut self.show_pages,
            &self.page_used,
            |id| Page::Show(id.to_string()),
            &protected_shows,
            MAX_SHOW_PAGES,
        );
        evict_lru_map(
            &mut self.radio_pages,
            &self.page_used,
            |seed| Page::Radio(seed.to_string()),
            &protected_radios,
            MAX_RADIO_PAGES,
        );
        evict_lru_map(
            &mut self.soundcloud_pages,
            &self.page_used,
            |uri| Page::SoundCloud(uri.to_string()),
            &protected_soundcloud,
            MAX_SOUNDCLOUD_PAGES,
        );
        self.page_used.retain(|page, _| match page {
            Page::Playlist(id) => self.playlist_pages.contains_key(id),
            Page::Album(id) => self.album_pages.contains_key(id),
            Page::Artist(id) => self.artist_pages.contains_key(id),
            Page::Show(id) => self.show_pages.contains_key(id),
            Page::Radio(seed) => self.radio_pages.contains_key(seed),
            Page::SoundCloud(uri) => self.soundcloud_pages.contains_key(uri),
            _ => true,
        });
        if self.track_cache.len() > MAX_TRACK_CACHE {
            let playing = self.now_playing().and_then(|now| now.id);
            let overflow = self.track_cache.len() - MAX_TRACK_CACHE;
            let mut victims: Vec<(Option<Instant>, String)> = self
                .track_cache
                .keys()
                .filter(|id| playing.as_ref() != Some(*id))
                .map(|id| {
                    let used = self.track_used.get(id).copied();
                    (used, id.clone())
                })
                .collect();
            victims.sort();
            for (_, id) in victims.into_iter().take(overflow) {
                self.track_cache.remove(&id);
                self.track_used.remove(&id);
            }
        }
        self.evict_art_palettes();
        let current = self.page().clone();
        self.retain_table_rows(&current);
    }

    /// Holds the covers' colours to `MAX_ART_PALETTES`, letting the longest
    /// unused go first and keeping the playing cover's. A cover's tint goes
    /// with its palette, so the next time it is shown both are read again
    /// instead of the palette staying lost.
    fn evict_art_palettes(&mut self) {
        const MAX_ART_PALETTES: usize = 512;
        if self.art_palettes.len() <= MAX_ART_PALETTES {
            return;
        }
        let playing: Vec<String> = self
            .now_playing()
            .map(|now| [now.art_small, now.art_url].into_iter().flatten().collect())
            .unwrap_or_default();
        let overflow = self.art_palettes.len() - MAX_ART_PALETTES;
        let mut victims: Vec<(u64, String)> = self
            .art_palettes
            .keys()
            .filter(|url| !playing.contains(url))
            .map(|url| {
                let seen = self.art_palette_seen.get(url).copied().unwrap_or(0);
                (seen, url.clone())
            })
            .collect();
        victims.sort();
        for (_, url) in victims.into_iter().take(overflow) {
            self.art_palettes.remove(&url);
            self.art_palette_seen.remove(&url);
            self.accents.remove(&url);
        }
    }

    // ---- playback --------------------------------------------------------------

    fn remote(&mut self, action: RemoteAction, device_id: Option<String>) {
        if device_id.is_none() && self.remote_fresh().is_none() {
            // Spotify would only answer "no active device found".
            self.clear_play_pending();
            self.toast(gettext(
                self.locale,
                "Nothing is playing. Pick something first",
            ));
            return;
        }
        self.backend.api(ApiRequest::Remote { action, device_id });
    }

    /// Remembers `uri` as the most recently played context, for the
    /// sidebar's order.
    fn note_recent_context(&mut self, uri: &str) {
        self.session_dirty = true;
        if !Self::is_sidebar_context(uri) {
            return;
        }
        self.recent_contexts.retain(|held| held != uri);
        self.recent_contexts.insert(0, uri.to_string());
        self.recent_contexts.truncate(RECENT_CONTEXTS_KEPT);
    }

    /// Whether the sidebar lists `uri`, so its order has a place for it.
    fn is_sidebar_context(uri: &str) -> bool {
        uri.contains(":playlist:") || uri.contains(":album:") || uri.contains(":collection")
    }

    /// Notes the contexts of a page of history older than every play the
    /// order already holds. They go after it, newest first, and a context
    /// already in the order keeps the place a newer play gave it.
    fn note_older_contexts(&mut self, history: &[crate::api::models::PlayHistory]) {
        for play in history {
            let Some(uri) = play.context.as_ref().map(|context| context.uri.as_str()) else {
                continue;
            };
            if self.recent_contexts.len() >= RECENT_CONTEXTS_KEPT {
                break;
            }
            if Self::is_sidebar_context(uri) && !self.recent_contexts.iter().any(|held| held == uri)
            {
                self.recent_contexts.push(uri.to_string());
                self.session_dirty = true;
            }
        }
    }

    /// Notes every context in a page of play history, oldest first, so
    /// the newest ends up at the front of the sidebar's order.
    fn note_recent_contexts(&mut self, history: &[crate::api::models::PlayHistory]) {
        let contexts: Vec<String> = history
            .iter()
            .rev()
            .filter_map(|play| play.context.as_ref().map(|context| context.uri.clone()))
            .collect();
        for context in contexts {
            self.note_recent_context(&context);
        }
    }

    /// Merges local and Spotify history for the Recent tab.
    fn rebuild_recents(&mut self) {
        self.recents_view = crate::history::merged(self.plays.plays(), &self.recents.items).into();
    }

    /// Adds a page of play history to the Recents tab.
    ///
    /// Repeated plays remain separate. Only identical track-and-time entries
    /// are deduplicated across page boundaries.
    ///
    /// Spotify paginates backwards with `before`; a short page ends the list.
    fn absorb_recents(
        &mut self,
        page: crate::api::models::CursorPage<crate::api::models::PlayHistory>,
        limit: u32,
    ) {
        // A page asked for with a cursor is older than the pages before it.
        if self.recents.after.is_some() {
            self.note_older_contexts(&page.items);
        } else {
            self.note_recent_contexts(&page.items);
        }
        self.recents.error = None;
        let short_page = (page.items.len() as u32) < limit;
        let cursor = page.cursors.as_ref().and_then(|c| c.before.clone());
        let mut seen: std::collections::HashSet<(String, Option<String>)> = self
            .recents
            .items
            .iter()
            .map(|play| (play.track.uri.clone(), play.played_at.clone()))
            .collect();
        let fresh: Vec<crate::api::models::PlayHistory> = page
            .items
            .into_iter()
            .filter(|play| seen.insert((play.track.uri.clone(), play.played_at.clone())))
            .collect();
        let uris: Vec<String> = fresh.iter().map(|play| play.track.uri.clone()).collect();
        self.recents.items.extend(fresh);
        match cursor {
            Some(cursor) if !short_page => self.recents.after = Some(cursor),
            _ => {
                self.recents.complete = true;
                self.recents.after = None;
            }
        }
        // Request saved state only for newly added rows.
        if !uris.is_empty() {
            self.request_contains(uris);
        }
        self.rebuild_recents();
    }

    /// Loaded track URIs for a context, in display order.
    fn context_track_uris(&self, context_uri: &str) -> Option<Vec<String>> {
        let uris: Vec<String> = if let Some(id) = context_uri.strip_prefix("spotify:playlist:") {
            self.playlist_pages
                .get(id)?
                .items
                .items
                .iter()
                .filter_map(|item| item.playable())
                .map(|item| item.uri().to_string())
                .collect()
        } else if let Some(id) = context_uri.strip_prefix("spotify:album:") {
            self.album_pages
                .get(id)?
                .tracks
                .items
                .iter()
                .filter(|track| !track.uri.is_empty())
                .map(|track| track.uri.clone())
                .collect()
        } else if context_uri.ends_with(":collection") {
            self.library
                .liked
                .items
                .iter()
                .map(|item| item.track.uri.clone())
                .collect()
        } else {
            return None;
        };
        (!uris.is_empty()).then_some(uris)
    }

    fn random_track_in(&self, context_uri: &str) -> Option<String> {
        let uris = self.context_track_uris(context_uri)?;
        Some(uris[rand::random_range(0..uris.len())].clone())
    }

    /// Last known context length from the library.
    /// Used to choose a random shuffle offset before rows are loaded.
    fn context_len(&self, context_uri: &str) -> Option<u32> {
        if context_uri.ends_with(":collection") {
            return self.library.liked.total;
        }
        match util::uri_kind(context_uri)? {
            "playlist" => self
                .library
                .playlists
                .get()?
                .iter()
                .find(|playlist| playlist.uri == context_uri)?
                .tracks
                .as_ref()
                .map(|tracks| tracks.total),
            "album" => {
                self.library
                    .albums
                    .items
                    .iter()
                    .find(|saved| saved.album.uri == context_uri)?
                    .album
                    .total_tracks
            }
            "show" => {
                self.library
                    .shows
                    .items
                    .iter()
                    .find(|saved| saved.show.uri == context_uri)?
                    .show
                    .total_episodes
            }
            _ => None,
        }
    }

    /// Where a shuffled play of `context_uri` begins, as an offset by
    /// track URI or by position: a random one of the rows the app holds,
    /// or, when it holds none, a random position within the length the
    /// library knows. Neither, and the play carries no offset at all:
    /// librespot then picks its own random track, and only the Web API,
    /// which would start at track one, needs telling where to go.
    fn shuffle_start(&self, context_uri: &str) -> (Option<String>, Option<u32>) {
        if let Some(uri) = self.random_track_in(context_uri) {
            return (Some(uri), None);
        }
        if matches!(self.target(), Target::Remote(Some(_)))
            && let Some(len) = self.context_len(context_uri)
            && len > 0
        {
            return (None, Some(rand::random_range(0..len)));
        }
        (None, None)
    }

    /// Start a playlist at its first available row, not an unspecified place
    /// in the player's resolved context. A loaded range from the middle is
    /// not the playlist's beginning; without its prefix, request position zero.
    fn playlist_start(&self, id: &str) -> (Option<String>, Option<u32>) {
        let first = self
            .playlist_pages
            .get(id)
            .filter(|page| page.items.base_offset == 0)
            .and_then(|page| {
                page.items.items.iter().find_map(|row| {
                    let item = row.playable()?;
                    if row.is_local
                        || item.uri().is_empty()
                        || matches!(item, PlayableItem::Track(track)
                            if track.is_local || track.is_playable == Some(false))
                    {
                        return None;
                    }
                    Some(item.uri().to_string())
                })
            });
        match first {
            Some(uri) => (Some(uri), None),
            None => (None, Some(0)),
        }
    }

    /// With `shuffle_first`, shuffle is turned on before playback starts,
    /// in one ordered exchange: two independent requests race, and shuffle
    /// sometimes lost.
    fn play_request(&mut self, request: PlayRequest, shuffle_first: bool) {
        // Whatever starts now outranks a play-search still in flight.
        self.supersede_play_search();
        // A play from a row names its row again after this.
        self.played_row = None;
        self.start_play(request, shuffle_first);
    }

    /// A playback choice made now: a play-search still in flight must not
    /// undo it when it answers.
    fn supersede_play_search(&mut self) {
        self.play_search_serial.invalidate();
    }

    /// Replays a play that waited for the engine or the session. It keeps
    /// the precedence it took when it was asked for, so a play-search sent
    /// while it waited still plays its match.
    fn replay_queued_play(&mut self) {
        if let Some(request) = self.queued_play.take() {
            self.start_play(request, false);
        }
    }

    fn start_play(&mut self, request: PlayRequest, shuffle_first: bool) {
        crate::player::note_play_clicked();
        log::debug!(
            "Playback timing: click target={:?} context={} tracks={} offset={:?}",
            self.target(),
            request.context_uri.as_deref().unwrap_or_default(),
            request.uris.len(),
            request.offset_uri
        );
        if self.try_hybrid_start(request.clone(), shuffle_first, None) {
            return;
        }
        log::info!(
            "Spotify playback: start target={:?} local_ready={} connected={} context={} track_count={}",
            self.target(),
            self.local_ready,
            self.local.connected,
            request.context_uri.is_some(),
            request.uris.len()
        );
        // Shuffle applies across contexts until disabled. A selected row still
        // starts first; otherwise choose a random starting track.
        let mut request = request;
        self.queue_sync.shuffle_pending.clear();
        if shuffle_first {
            self.shuffle_wanted = true;
            self.holds.shuffle_echo.set(());
            self.queue_sync.recheck_at = Some(Instant::now() + QUEUE_RECHECK);
        }
        let shuffle = shuffle_first || self.shuffle_wanted;
        if request.offset_uri.is_none()
            && request.offset_position.is_none()
            && request.uris.is_empty()
            && let Some(context) = request.context_uri.as_deref()
        {
            if shuffle {
                (request.offset_uri, request.offset_position) = self.shuffle_start(context);
            } else if let Some(id) = context.strip_prefix("spotify:playlist:") {
                (request.offset_uri, request.offset_position) = self.playlist_start(id);
            }
        }
        if let Some(offset) = &mut request.offset_uri {
            // A local row must name the file the player loaded, exactly.
            *offset = normalized_offset_uri(offset);
        }
        let mut keys: Vec<String> = Vec::new();
        if let Some(context) = &request.context_uri {
            keys.push(context.clone());
        }
        if let Some(offset) = &request.offset_uri {
            keys.push(offset.clone());
        } else if request.uris.is_empty()
            && let Some(position) = request.offset_position
            && let Some(uri) = request
                .context_uri
                .as_deref()
                .and_then(|context| self.playlist_track_at(context, position))
        {
            // A playlist started at a position names no song; the loaded
            // row there is the one starting.
            keys.push(uri);
        }
        match request.offset_position {
            // The play starts at a chosen row; only that row is starting.
            Some(position) => {
                if let Some(uri) = request.uris.get(position as usize) {
                    keys.push(uri.clone());
                }
            }
            // No chosen row: the list starts at its first song.
            None if request.offset_uri.is_none() => {
                if let Some(first) = request.uris.first() {
                    keys.push(first.clone());
                }
            }
            None => {}
        }
        let expected_track = keys.iter().find(|key| key.contains(":track:")).cloned();
        if let Some(uri) = expected_track {
            if let Some(context) = &request.context_uri {
                self.cache_track_from_context(context, &uri);
            }
            self.expect_track(uri, request.position_ms);
        } else {
            self.holds.intent.clear();
        }
        self.set_play_pending(keys);
        if let Some(context) = request.context_uri.clone() {
            self.note_recent_context(&context);
        }
        // Show a context as playing at once, or clear the previous context
        // for a plain track list. Spotify's state catches up behind it.
        self.holds.assumed_context.set(AssumedContext {
            uri: request.context_uri.clone().unwrap_or_default(),
            shuffle: shuffle.then_some(true),
        });
        self.queue_start_pending = Some(self.target());
        match self.target() {
            Target::Local if !self.local.connected => {
                // Hold the request while the local engine reconnects.
                self.queued_play = Some(request);
            }
            Target::Local => {
                self.queued_play = None;
                let mut load = local_load(&request, shuffle);
                load.repeat = Some(self.local_repeat());
                self.local_list = load.context_uri.is_none().then(|| load.uris.clone());
                let shuffle_after = shuffle && load.shuffle.is_none() && !load.uris.is_empty();
                self.backend.player(PlayerCommand::Load(load));
                if shuffle_after {
                    self.backend.player(PlayerCommand::Shuffle(true));
                }
                self.holds.playing.set(true);
            }
            Target::Remote(Some(device_id)) => {
                self.queued_play = None;
                let request = self.soloist_play(&device_id, request);
                if shuffle {
                    self.backend.api(ApiRequest::ShufflePlay {
                        device_id: Some(device_id),
                        play: request,
                    });
                } else {
                    self.backend.api(ApiRequest::Remote {
                        action: RemoteAction::Play(Some(request)),
                        device_id: Some(device_id),
                    });
                }
                self.holds.playing.set(true);
            }
            Target::Remote(None) => {
                // No remote device is active, and this computer's player is
                // not ready. Never ask Spotify to play "nowhere": either
                // wait for the connecting engine or ask for a device.
                if matches!(
                    self.local_playback,
                    LocalPlayback::Connecting
                        | LocalPlayback::Authorizing
                        | LocalPlayback::WaitingForNetwork
                ) || (self.settings.playback_authorized
                    && matches!(self.auth, AuthStatus::Starting | AuthStatus::Connecting))
                {
                    self.queued_play = Some(request);
                } else {
                    self.queue_start_pending = None;
                    self.clear_play_pending();
                    self.queued_play = None;
                    self.toast(format!(
                        "{}: {}",
                        gettext(
                            self.locale,
                            "Choose a device, or enable playback on this computer"
                        ),
                        gettext(self.locale, "Set up playback here"),
                    ));
                    self.show_devices = true;
                    self.refresh_devices();
                }
            }
        }
    }

    /// Soloist answers a Liked Songs context with 404 (#1464), so our own
    /// Soloist is sent the songs instead, as a window of the loaded Liked
    /// Songs around the chosen one. Every other device, and this computer,
    /// keeps the context.
    fn soloist_play(&self, device_id: &str, request: PlayRequest) -> PlayRequest {
        let liked = request
            .context_uri
            .as_deref()
            .is_some_and(|context| context.ends_with(":collection"));
        if !liked || self.soloist_device_id.as_deref() != Some(device_id) {
            return request;
        }
        let rows: Vec<&str> = self
            .library
            .liked
            .items
            .iter()
            .map(|item| item.track.uri.as_str())
            .collect();
        soloist_liked_window(&rows, request)
    }

    /// A playlist's disk cache has been read. Whether or not the page
    /// still matches it, what the Web API said about each song's
    /// availability holds, for rows already shown and rows to come.
    fn receive_playlist_cache(
        &mut self,
        account_id: &str,
        id: &str,
        generation: u64,
        mut cache: Option<PlaylistCache>,
    ) {
        if self.user_id() != Some(account_id) {
            return;
        }
        if let Some(page) = self.playlist_pages.get_mut(id) {
            // A read asked again after sign-in can answer twice.
            if page.generation != generation || page.cache_checked {
                return;
            }
            page.cache_checked = true;
            if let Some(cache) = &mut cache {
                for (uri, playable) in known_availability(&cache.items) {
                    self.playlist_availability
                        .entry(uri.to_string())
                        .or_insert(playable);
                }
                // A cache may arrive after a fresh answer from another page.
                // Correct its flags before this prefix can be adopted.
                for row in &mut cache.items {
                    if let Some(PlayableItem::Track(track)) = row.item.as_mut()
                        && let Some(playable) = self.playlist_availability.get(&track.uri)
                    {
                        if track.is_playable != Some(*playable) {
                            cache.appendable = false;
                        }
                        track.is_playable = Some(*playable);
                    }
                }
                if fill_availability(&self.playlist_availability, &mut page.items.items) {
                    page.items.revision = page.items.revision.wrapping_add(1);
                    page.cache_append_valid = false;
                }
            }
            page.pending_cache = cache;
        }
        self.try_adopt_playlist_cache(id);
        self.checkpoint_playlist_cache(id);
    }

    fn receive_playlist_cache_stored(
        &mut self,
        account_id: &str,
        id: &str,
        generation: u64,
        snapshot: &str,
        success: bool,
    ) {
        self.playlist_cache_write_in_flight = false;
        let same_account = self.user_id() == Some(account_id);
        let should_check_again = same_account
            && self.playlist_pages.get_mut(id).is_some_and(|page| {
                let Some(pending) = page.cache_write_pending.take() else {
                    return false;
                };
                if pending.generation != generation || pending.snapshot != snapshot {
                    page.cache_write_pending = Some(pending);
                    return false;
                }
                let current = page.generation == generation
                    && page.items_generation == generation
                    && page.pending_writes == 0
                    && page
                        .playlist
                        .get()
                        .and_then(|playlist| playlist.snapshot_id.as_deref())
                        == Some(snapshot);
                if !current {
                    page.cache_append_valid = false;
                    return true;
                }
                if success && page.cache_append_valid {
                    page.cache_saved_through = Some(pending.through);
                    page.cache_saved_rows = pending.rows;
                    page.cache_saved_total = Some(pending.total);
                } else if !success {
                    page.cache_append_valid = false;
                }
                success || !pending.replacing
            });
        if should_check_again {
            self.checkpoint_playlist_cache(id);
        }
        if !self.playlist_cache_write_in_flight {
            let waiting: Vec<_> = self
                .playlist_pages
                .keys()
                .filter(|waiting| !same_account || waiting.as_str() != id)
                .cloned()
                .collect();
            for waiting in waiting {
                self.checkpoint_playlist_cache(&waiting);
                if self.playlist_cache_write_in_flight {
                    break;
                }
            }
        }
    }

    /// Adopt a playlist's cached prefix once Spotify confirms its snapshot.
    fn try_adopt_playlist_cache(&mut self, id: &str) {
        let mut uris = Vec::new();
        let mut adders: Vec<String> = Vec::new();
        let mut tracks = Vec::new();
        if let Some(page) = self.playlist_pages.get_mut(id) {
            if page.pending_writes > 0 {
                return;
            }
            let Some(snapshot_now) = page
                .playlist
                .get()
                .and_then(|playlist| playlist.snapshot_id.clone())
            else {
                return;
            };
            let confirmed_total = page.playlist.get().and_then(|playlist| {
                playlist
                    .items_count
                    .as_ref()
                    .or(playlist.tracks.as_ref())
                    .map(|count| count.total)
            });
            match &page.pending_cache {
                Some(cache)
                    if cache.snapshot == snapshot_now
                        && confirmed_total.is_none_or(|total| cache.total == total) => {}
                Some(_) => {
                    // A revision alone cannot validate an inconsistent cache.
                    // Let the live item request establish the rows and order.
                    page.pending_cache = None;
                    return;
                }
                None => return,
            }
            let Some(cache) = page.pending_cache.take() else {
                return;
            };
            let cached_through = cache.next_offset.unwrap_or(cache.total);
            let cached_rows = cache.items.len();
            let cached_total = cache.total;
            let cache_appendable = cache.appendable;
            let loaded_through = if page.items.base_offset == 0 {
                page.items.items.len() as u32
            } else {
                page.items
                    .windows
                    .get(&0)
                    .map_or(0, |items| items.len() as u32)
            };
            if loaded_through >= cached_through {
                page.cache_saved_through = Some(cached_through);
                page.cache_saved_rows = cached_rows;
                page.cache_saved_total = Some(cached_total);
                page.cache_append_valid = false;
                page.pending_cache = None;
                return;
            }
            uris = cache
                .items
                .iter()
                .filter_map(|item| item.playable())
                .map(|item| item.uri().to_string())
                .collect();
            tracks = cache
                .items
                .iter()
                .filter_map(|item| match item.playable() {
                    Some(PlayableItem::Track(track)) => Some(track.clone()),
                    _ => None,
                })
                .collect();
            adders = cache
                .items
                .iter()
                .filter_map(|item| item.added_by.as_ref()?.id.clone())
                .filter(|id| !id.is_empty())
                .collect();
            page.contributors.extend(adders.iter().cloned());
            page.items
                .adopt_cached_prefix(cache.items, cache.total, cache.next_offset);
            page.items_generation = page.generation;
            page.cache_saved_through = Some(cached_through);
            page.cache_saved_rows = cached_rows;
            page.cache_saved_total = Some(cached_total);
            page.cache_append_valid = cache_appendable;
            page.cache_restored_through = Some(cached_through);
        }
        for track in &tracks {
            self.remember_track_recording(track);
        }
        self.request_contains(uris);
        self.request_user_names(adders);
        self.sample_playlist_tail(id);
        if self
            .table_sorts
            .contains_key(&Page::Playlist(id.to_string()))
        {
            self.load_more(Page::Playlist(id.to_string()));
        }
    }

    /// Read the final page once for collaborators when the loaded rows do not
    /// already include it. This also runs after a disk cache wins startup.
    fn sample_playlist_tail(&mut self, id: &str) {
        let request = self.playlist_pages.get_mut(id).and_then(|page| {
            if page.tail_checked || !page.items.loaded_once {
                return None;
            }
            page.tail_checked = true;
            let loaded_end = page
                .items
                .base_offset
                .saturating_add(page.items.items.len().try_into().unwrap_or(u32::MAX));
            let total = page.items.total.filter(|total| *total > loaded_end)?;
            Some(ApiRequest::PlaylistSample {
                id: id.to_string(),
                offset: total.saturating_sub(PLAYLIST_PAGE_SIZE),
                generation: page.generation,
            })
        });
        if let Some(request) = request {
            self.backend.api(request);
        }
    }

    /// Save the first page, every ten pages after that, and the completed list.
    /// Only rows added since the confirmed checkpoint are copied on appends.
    fn checkpoint_playlist_cache(&mut self, id: &str) {
        const CHECKPOINT_ITEMS: u32 = PLAYLIST_PAGE_SIZE * 10;

        if self.playlist_cache_write_in_flight {
            return;
        }
        let command = self.playlist_pages.get_mut(id).and_then(|page| {
            let snapshot = page
                .playlist
                .get()
                .and_then(|playlist| playlist.snapshot_id.clone())?;
            if !page.items.loaded_once
                || page.items.items.is_empty()
                || page.items.base_offset != 0
                || page.items_generation != page.generation
                || page.pending_writes > 0
                || page.cache_write_pending.is_some()
            {
                return None;
            }
            if !page.cache_checked {
                return None;
            }
            let total = page.items.total?;
            let next_offset = page.items.next_offset;
            let through = next_offset.unwrap_or(total);
            let previous = page.cache_saved_through.unwrap_or(0);
            let complete = next_offset.is_none();
            let row_count = page.items.items.len();
            if page.cache_append_valid
                && page.cache_saved_through == Some(through)
                && page.cache_saved_rows == row_count
                && page.cache_saved_total == Some(total)
            {
                return None;
            }
            if previous > 0 && through.saturating_sub(previous) < CHECKPOINT_ITEMS && !complete {
                return None;
            }
            let replacing = !page.cache_append_valid
                || page.cache_saved_through.is_none()
                || page.cache_saved_total != Some(total)
                || page.cache_saved_rows > row_count;
            let rows = if replacing {
                PlaylistCacheRows::Replace(page.items.items.clone())
            } else {
                PlaylistCacheRows::Append {
                    previous_rows: page.cache_saved_rows,
                    previous_offset: previous,
                    items: page.items.items[page.cache_saved_rows..].to_vec(),
                }
            };
            page.cache_write_pending = Some(PlaylistCachePending {
                generation: page.generation,
                snapshot: snapshot.clone(),
                through,
                rows: row_count,
                total,
                replacing,
            });
            if replacing {
                page.cache_append_valid = true;
            }
            Some(Command::StorePlaylistCache {
                id: id.to_string(),
                generation: page.generation,
                snapshot,
                rows,
                total,
                next_offset,
            })
        });
        if let Some(command) = command {
            self.playlist_cache_write_in_flight = true;
            self.backend.send(command);
        }
    }

    /// Play what was playing when the app last closed. `false` when
    /// nothing is known to resume.
    fn resume_last(&mut self) -> bool {
        let Some(track) = self.resume_track.clone() else {
            return false;
        };
        let mut request = match self.resume_context.clone() {
            Some(context) => PlayRequest::context(context).starting_at_uri(track),
            None => PlayRequest::tracks(vec![track]),
        };
        request.position_ms = self.resume_position_ms;
        self.play_request(request, false);
        true
    }

    fn toggle_play(&mut self) {
        if self.hybrid_owned() {
            self.hybrid_toggle();
            return;
        }
        let playing = self.now_playing().map(|now| now.playing);
        match self.target() {
            Target::Local => {
                if self.local.is_active() {
                    self.backend.player(PlayerCommand::Toggle);
                } else if let Some(remote) = self.remote_fresh() {
                    // Nothing is playing locally: resume on this computer.
                    let uri = remote
                        .state
                        .item
                        .as_ref()
                        .map(|item| item.uri().to_string());
                    let position = remote.state.progress_ms.unwrap_or(0);
                    if let Some(uri) = uri {
                        let mut request = match &remote.state.context {
                            Some(context) if !context.uri.is_empty() => {
                                PlayRequest::context(context.uri.clone()).starting_at_uri(uri)
                            }
                            _ => PlayRequest::tracks(vec![uri]),
                        };
                        request.position_ms = position;
                        self.play_request(request, false);
                        return;
                    }
                    if !self.resume_last() {
                        self.toast(gettext(self.locale, "Pick something to play"));
                    }
                    return;
                } else {
                    if !self.resume_last() {
                        self.toast(gettext(self.locale, "Pick something to play"));
                    }
                    return;
                }
            }
            Target::Remote(device_id) => {
                if device_id.is_none() && self.remote_fresh().is_none() {
                    // Nothing is known to be playing anywhere, which is how
                    // a fresh start looks before the local engine is ready:
                    // pick up where the last run left off, the way the
                    // local branch does. The engine plays it once it is up.
                    if !self.resume_last() {
                        self.toast(gettext(self.locale, "Pick a song, album, or playlist"));
                    }
                    return;
                }
                self.set_play_pending(vec![TOGGLE_PENDING_KEY.into()]);
                if playing == Some(true) {
                    self.remote(RemoteAction::Pause, device_id);
                } else {
                    self.remote(RemoteAction::Play(None), device_id);
                }
            }
        }
        if let Some(playing) = playing {
            self.holds.playing.set(!playing);
        }
    }

    fn seek(&mut self, position_ms: u32) {
        if self.hybrid_owned() {
            self.hybrid_seek(position_ms);
            return;
        }
        // Dragging the bar under the remembered song moves the point a press
        // of play will resume from; there is no stream to seek yet.
        if self.now_playing_live().is_none() && self.resume_track.is_some() {
            self.resume_position_ms = position_ms;
            self.session_dirty = true;
            return;
        }
        match self.target() {
            Target::Local => {
                self.holds.local_position.set(position_ms);
                self.backend.player(PlayerCommand::Seek(position_ms));
            }
            Target::Remote(device_id) => {
                self.holds.remote_position.set(position_ms);
                self.backend.api(ApiRequest::Remote {
                    action: RemoteAction::Seek(position_ms),
                    device_id,
                });
            }
        }
    }

    /// The volume this side set that the engine has yet to confirm, if the
    /// hold is still good. Clears itself once the engine agrees or it expires.
    fn held_local_volume(&mut self, reported: u16) -> Option<u16> {
        self.holds.local_volume.settle(&reported).copied()
    }

    /// Whether the playing device takes volume changes from Siphon.
    /// Spotify refuses them for some remote devices, so the controls are
    /// disabled for those rather than failing when used.
    pub fn can_set_volume(&self) -> bool {
        self.now_playing().is_none_or(|now| now.can_set_volume)
    }

    /// `settle` is false while the slider is still moving: the level is heard
    /// at once, and Spotify is told where it ended up on release.
    fn set_volume(&mut self, percent: u8, settle: bool) {
        let percent = percent.min(100);
        match self.target() {
            Target::Local => {
                let volume = percent_to_volume(percent);
                self.local.volume = volume;
                self.holds.local_volume.set(volume);
                // The engine echoes `VolumeChanged` only while this device
                // holds the Connect session, so the snapshot that would
                // otherwise persist this may never arrive.
                if self.settings.volume != volume {
                    self.settings.volume = volume;
                    self.settings_dirty = true;
                }
                self.backend.player(if settle {
                    PlayerCommand::Volume(volume)
                } else {
                    PlayerCommand::VolumePreview(volume)
                });
            }
            Target::Remote(_) if !settle || !self.can_set_volume() => {}
            Target::Remote(device_id) => {
                let request = self.holds.remote_volume_request.next();
                self.holds.remote_volume = Some(PendingRemoteVolume {
                    percent,
                    device_id: device_id.clone(),
                    request,
                    after_poll: None,
                    mismatches: 0,
                });
                self.backend.api(ApiRequest::Remote {
                    action: RemoteAction::Volume { percent, request },
                    device_id,
                });
            }
        }
    }

    fn reconcile_remote_volume(&mut self, seq: u64, state: Option<&PlaybackState>) {
        let Some(pending) = &mut self.holds.remote_volume else {
            return;
        };
        if pending
            .after_poll
            .is_none_or(|after_poll| seq <= after_poll)
        {
            return;
        }
        let device = state.and_then(|state| state.device.as_ref());
        // A device change ends this intent. Missing volume on the same
        // device confirms neither the write nor a change made elsewhere.
        if device.and_then(|device| device.id.as_deref()) != pending.device_id.as_deref()
            || device.is_none()
        {
            self.holds.remote_volume = None;
            return;
        }
        let Some(reported) = device.and_then(|device| device.volume_percent) else {
            return;
        };
        if reported == pending.percent || pending.mismatches > 0 {
            self.holds.remote_volume = None;
        } else {
            // Even the first poll after a successful write can lag. Check
            // once more before accepting a volume set elsewhere, as for tracks.
            pending.mismatches += 1;
            pending.after_poll = Some(seq);
            self.remote_recheck_at = Some(Instant::now() + REMOTE_RECHECK);
        }
    }

    fn note_shuffle_pending(&mut self) {
        if let Loadable::Loaded(queue) = &self.queue {
            let at = Self::end_of_queued_rows(&queue.queue, &self.manual_queue);
            let context_uris: Vec<String> = queue.queue[at..]
                .iter()
                .map(|item| item.uri().to_string())
                .collect();
            if context_uris.len() > 1 && context_uris.iter().any(|uri| uri != &context_uris[0]) {
                self.queue_sync.shuffle_pending.set(QueueShufflePending {
                    current_uri: self.current_track_uri(),
                    context_uris,
                });
            } else {
                self.queue_sync.shuffle_pending.clear();
            }
        }
    }

    fn set_shuffle(&mut self, shuffle: bool) {
        if self.hybrid_owned() {
            self.hybrid_shuffle(shuffle);
            return;
        }
        self.shuffle_wanted = shuffle;
        self.holds.shuffle_echo.set(());
        self.session_dirty = true;
        if let Some(assumed) = self.holds.assumed_context.peek_mut() {
            assumed.shuffle = Some(shuffle);
        }
        self.queue_sync.recheck_at = Some(Instant::now() + QUEUE_RECHECK);
        self.note_shuffle_pending();
        match self.target() {
            Target::Local => {
                self.local.shuffle = shuffle;
                self.backend.player(PlayerCommand::Shuffle(shuffle));
            }
            Target::Remote(None) if self.remote_fresh().is_none() => {
                // Keep the mode for Play without requesting an absent device.
            }
            Target::Remote(device_id) => {
                if let Some(remote) = self.remote.as_mut() {
                    remote.state.shuffle_state = shuffle;
                }
                self.backend.api(ApiRequest::Remote {
                    action: RemoteAction::Shuffle(shuffle),
                    device_id,
                });
            }
        }
    }

    /// The repeat mode local playback follows: the engine's once it has a
    /// song, until then the one the last run saved.
    fn local_repeat(&self) -> RepeatMode {
        if self.hybrid_owned() {
            return self.hybrid_repeat_mode();
        }
        if self.local.track.is_some() {
            self.local.repeat
        } else {
            self.repeat_wanted
        }
    }

    /// Whether `action` is the listener choosing another song: Next, a
    /// Previous that steps back rather than restarting, or starting
    /// something to play. A play-search only counts once its match plays.
    fn changes_song_by_hand(&self, action: &Action) -> bool {
        match action {
            Action::Next
            | Action::PlayContext { .. }
            | Action::PlayUris { .. }
            | Action::PlayEpisode { .. }
            | Action::PlayFromRow { .. }
            | Action::ShufflePlay(_) => true,
            Action::PlaySearchMatch { serial, .. } => self.play_search_serial.is_current(*serial),
            Action::Previous => {
                let position = if self.resume_only() {
                    self.resume_position_ms
                } else {
                    self.now_playing().map_or(0, |now| now.position_ms)
                };
                position <= RESTART_BEFORE_PREVIOUS
            }
            _ => false,
        }
    }

    /// Choosing another song ends Repeat One and keeps repeating the rest,
    /// as Spotify's own clients do (#1022). Repeat All and Off stay as they
    /// are.
    fn leave_repeat_one(&mut self) {
        let mode = match self.now_playing() {
            Some(now) => now.repeat,
            None if self.target() == Target::Local => self.local_repeat(),
            None => return,
        };
        if mode == RepeatMode::Track {
            self.set_repeat(RepeatMode::Context);
        }
    }

    fn set_repeat(&mut self, mode: RepeatMode) {
        if self.hybrid_owned() {
            self.hybrid_repeat(mode);
            return;
        }
        match self.target() {
            Target::Local => {
                self.local.repeat = mode;
                self.repeat_wanted = mode;
                self.session_dirty = true;
                self.backend.player(PlayerCommand::Repeat(mode));
            }
            Target::Remote(device_id) => {
                if let Some(remote) = self.remote.as_mut() {
                    remote.state.repeat_state = mode.api_name().to_string();
                }
                self.backend.api(ApiRequest::Remote {
                    action: RemoteAction::Repeat(mode.api_name().to_string()),
                    device_id,
                });
            }
        }
    }

    /// Records only explicit choices for the currently verified account.
    fn remember_device_choice(&mut self, device_id: &str) {
        if let Some(account) = self.user_id().map(str::to_owned) {
            self.device_history.record(&account, device_id);
            self.session_dirty = true;
        }
    }

    fn transfer(&mut self, device_id: String) {
        if self.hybrid_owned() {
            self.toast(gettext(
                self.locale,
                "Mixed playback is available only on this computer",
            ));
            return;
        }
        if self
            .holds
            .remote_volume
            .as_ref()
            .is_some_and(|pending| pending.device_id.as_deref() != Some(device_id.as_str()))
        {
            self.holds.remote_volume = None;
        }
        if Some(device_id.as_str()) == self.local_device_id.as_deref() {
            self.selected_device = None;
            self.show_devices = false;
            if !self.local.is_active() {
                // Connect transfers the active device's full playback state.
                // A Web API snapshot may be stale and cannot recreate its queue.
                self.queue_start_pending = Some(Target::Local);
                self.local_transfer_sequence = Some(self.local.track_sequence);
                self.local_list = None;
                self.resume_queue.clear();
                self.queued_play = None;
                self.holds.intent.clear();
                self.holds.assumed_context.clear();
                self.holds.playing.clear();
                self.clear_play_pending();
                self.backend.player(PlayerCommand::Transfer);
            }
            self.poll_remote_soon();
            return;
        }
        let play = self.now_playing().is_some_and(|now| now.playing);
        self.transfer_remote(device_id, play);
    }

    fn transfer_remote(&mut self, device_id: String, play: bool) {
        self.selected_device = Some(device_id.clone());
        self.backend.api(ApiRequest::Transfer { device_id, play });
    }

    /// Adds a row to Next up immediately, before the context's upcoming rows.
    fn add_to_queue(&mut self, uri: String, label: String) {
        if util::uri_kind(&uri) == Some("album") {
            self.queue_album(uri, label);
            return;
        }
        if self.queued_moments_ago(&uri) {
            return;
        }
        self.queue_one(uri, label, true);
    }

    /// Whether `uri` was queued so recently that asking again is the same
    /// click arriving twice. Later duplicates are separate asks.
    fn queued_moments_ago(&mut self, uri: &str) -> bool {
        self.expire_pending_queue_adds();
        self.pending_queue_adds
            .iter()
            .any(|pending| pending.item.uri() == uri && pending.at.elapsed() < QUEUE_ADD_DEBOUNCE)
    }

    fn queue_album(&mut self, uri: String, label: String) {
        if self.last_album_queue.get() == Some(&uri) {
            return;
        }
        let Some(id) = util::uri_id(&uri).map(str::to_string) else {
            return;
        };
        self.last_album_queue.set(uri);
        if let Some(page) = self.album_pages.get(&id)
            && page.tracks.is_complete()
        {
            self.queue_album_tracks(page.tracks.items.clone(), label);
            return;
        }
        self.album_queue_serial = self.album_queue_serial.wrapping_add(1);
        let request = self.album_queue_serial;
        self.pending_album_queues.insert(
            request,
            PendingAlbumQueue {
                id: id.clone(),
                label: label.clone(),
                target: self.target(),
                offset: 0,
                tracks: Vec::new(),
            },
        );
        self.backend.api(ApiRequest::AlbumQueueTracks {
            id,
            offset: 0,
            request,
        });
        // Translators: {name} is an album name.
        self.toast(gettext(self.locale, "Loading {name} to queue…").replace("{name}", &label));
    }

    fn receive_album_queue(
        &mut self,
        request: u64,
        offset: u32,
        result: crate::api::client::Result<crate::api::models::Page<Track>>,
    ) {
        let Some(pending) = self.pending_album_queues.get(&request) else {
            return;
        };
        if pending.offset != offset {
            return;
        }
        let mut pending = self.pending_album_queues.remove(&request).unwrap();
        if pending.target != self.target() {
            self.toast_error(gettext(
                self.locale,
                "Playback device changed. Add the album to queue again",
            ));
            return;
        }
        let page = match result {
            Ok(page) if page.offset == offset => page,
            Ok(_) => {
                self.toast_error(gettext(
                    self.locale,
                    "Couldn't load the album's songs in order. Try again",
                ));
                return;
            }
            Err(error) => {
                self.toast_error(
                    // Translators: {name} is an album name and {error} is an error message.
                    gettext(self.locale, "Couldn't add {name} to queue: {error}")
                        .replace("{name}", &pending.label)
                        .replace("{error}", &error.to_string()),
                );
                return;
            }
        };
        let next = page.next_offset();
        if page.next.is_some() && next.is_none() {
            self.toast_error(gettext(
                self.locale,
                "Couldn't load the album's songs in order. Try again",
            ));
            return;
        }
        pending.tracks.extend(page.items);
        if let Some(next) = next {
            if next <= offset {
                self.toast_error(gettext(
                    self.locale,
                    "Couldn't load the album's songs in order. Try again",
                ));
                return;
            }
            pending.offset = next;
            self.backend.api(ApiRequest::AlbumQueueTracks {
                id: pending.id.clone(),
                offset: next,
                request,
            });
            self.pending_album_queues.insert(request, pending);
        } else {
            self.queue_album_tracks(pending.tracks, pending.label);
        }
    }

    fn queue_album_tracks(&mut self, tracks: Vec<Track>, label: String) {
        if self.hybrid_owned() {
            self.hybrid_queue_tracks(tracks);
            return;
        }
        let pending_start = self.pending_queue_adds.len();
        let mut uris = Vec::new();
        for track in tracks {
            if track.is_local
                || track.is_playable == Some(false)
                || util::uri_kind(&track.uri) != Some("track")
            {
                continue;
            }
            let uri = track.uri.clone();
            let name = track.name.clone();
            if let Some(id) = util::uri_id(&uri) {
                self.remember_track_recording(&track);
                self.track_cache.insert(id.to_string(), track);
            }
            self.show_queued_song(&uri, &name);
            uris.push(uri);
        }
        if uris.is_empty() {
            self.toast_error(gettext(
                self.locale,
                "This album has no playable songs to queue",
            ));
            return;
        }
        let count = uris.len();
        self.toast(
            ngettext(
                self.locale,
                // Translators: {count} is a number of songs and {name} is an album name.
                "{count} song from {name} added to queue",
                "{count} songs from {name} added to queue",
                count as u32,
            )
            .replace("{count}", &count.to_string())
            .replace("{name}", &label),
        );
        if self.local.is_active() && self.target() == Target::Local {
            for uri in uris {
                self.backend.player(PlayerCommand::AddToQueue(uri));
            }
            self.queue_sync.recheck_at = Some(Instant::now() + QUEUE_RECHECK);
        } else {
            self.write_queue_adds(uris, pending_start);
        }
    }

    /// Queues several songs after the ones already queued, skipping any
    /// queued again within `QUEUE_ADD_DEBOUNCE`, with one combined toast.
    fn queue_many(&mut self, songs: Vec<(String, String)>) {
        if self.dispatch_hybrid_action(&Action::QueueMany {
            songs: songs.clone(),
        }) {
            return;
        }
        // Each picked row is its own ask, so a song picked twice is queued
        // twice. Only an add from an earlier click can make one of them a
        // repeat, so decide that before adding any.
        let songs: Vec<(String, String)> = songs
            .into_iter()
            .filter(|(uri, _)| self.can_queue(uri))
            .collect();
        let repeats: Vec<bool> = songs
            .iter()
            .map(|(uri, _)| self.queued_moments_ago(uri))
            .collect();
        let mut count = 0;
        for ((uri, label), repeat) in songs.into_iter().zip(repeats) {
            if !repeat {
                self.queue_one(uri, label, false);
                count += 1;
            }
        }
        if count > 0 {
            self.queued_toast(count);
        }
    }

    fn queued_toast(&mut self, count: usize) {
        self.toast(
            ngettext(
                self.locale,
                // Translators: {count} is a number of songs.
                "{count} song added to queue",
                "{count} songs added to queue",
                count as u32,
            )
            .replace("{count}", &count.to_string()),
        );
    }

    /// Replays the manually queued songs on the local engine in their
    /// current order. librespot can only append to or clear a live queue,
    /// so a move or positional insert clears it and re-adds every song.
    fn resync_local_queue(&mut self) {
        if self.hybrid_owned() {
            self.project_hybrid();
            return;
        }
        self.backend.player(PlayerCommand::ClearQueue);
        for uri in self.manual_queue.clone() {
            if engine_queues(&uri) {
                self.backend.player(PlayerCommand::AddToQueue(uri));
            }
        }
        // Drop any queue fetch already in flight: it was asked for before
        // the move and would otherwise land with the pre-move order. Each
        // change gets the full allowance of stale answers: the engine
        // reports every step of the clear and re-add, and a budget spent on
        // an earlier move would let one of those half-done answers through.
        self.queue_sync.seq.invalidate();
        self.queue_sync.stale_retries = 0;
        self.queue_sync.reorder_pending.set(());
        self.queue_sync.recheck_at = Some(Instant::now() + QUEUE_RECHECK);
    }

    /// Adds one song after existing manual queue entries.
    ///
    /// `announce` is false when a batch should produce one toast.
    fn queue_one(&mut self, uri: String, label: String, announce: bool) {
        if self.dispatch_hybrid_action(&Action::AddToQueue {
            uri: uri.clone(),
            label: label.clone(),
        }) {
            return;
        }
        if !self.can_queue(&uri) {
            return;
        }
        let pending_start = self.pending_queue_adds.len();
        self.show_queued_song(&uri, &label);
        if announce {
            // Translators: {name} is a song, episode, album, or playlist name.
            self.toast(gettext(self.locale, "{name} added to queue").replace("{name}", &label));
        }
        // Queue tracks, episodes and local files directly on the active
        // local engine. Other targets and item types use the Web API.
        if engine_queues(&uri) && self.queue_locally_reorderable() {
            self.backend.player(PlayerCommand::AddToQueue(uri));
            self.queue_sync.recheck_at = Some(Instant::now() + QUEUE_RECHECK);
            return;
        }
        self.write_queue_adds(vec![uri], pending_start);
    }

    fn show_queued_song(&mut self, uri: &str, label: &str) {
        let item = self.optimistic_queue_item(uri, label);
        self.pending_queue_adds.push(PendingQueueAdd {
            item: item.clone(),
            at: Instant::now(),
            manual_index: self.manual_queue.len(),
            write: None,
        });
        if let Loadable::Loaded(queue) = &self.queue {
            let at = Self::end_of_queued_rows(&queue.queue, &self.manual_queue);
            if let Loadable::Loaded(queue) = &mut self.queue {
                queue.queue.insert(at, item);
            }
        }
        self.manual_queue.push(uri.to_string());
        self.session_dirty = true;
    }

    fn write_queue_adds(&mut self, uris: Vec<String>, pending_start: usize) {
        let target = self.target();
        let device_id = match &target {
            Target::Local => self.local_device_id.clone(),
            Target::Remote(device_id) => device_id.clone(),
        };
        self.album_queue_serial = self.album_queue_serial.wrapping_add(1);
        let request = self.album_queue_serial;
        for (index, addition) in self.pending_queue_adds[pending_start..]
            .iter_mut()
            .enumerate()
        {
            addition.write = Some((request, index));
        }
        self.pending_queue_batches.insert(request, target);
        self.backend.api(ApiRequest::AddManyToQueue {
            request,
            uris,
            device_id,
        });
    }

    /// Roll back only the rejected occurrences, leaving accepted songs,
    /// later additions and matching songs in the playing context intact.
    fn remove_failed_queue_adds(&mut self, request: u64, added: usize) {
        let mut indexes: Vec<_> = self
            .pending_queue_adds
            .iter()
            .filter(|addition| {
                addition
                    .write
                    .is_some_and(|(write, index)| write == request && index >= added)
            })
            .map(|addition| addition.manual_index)
            .collect();
        indexes.sort_unstable();
        for index in indexes.into_iter().rev() {
            let Some(uri) = self.manual_queue.get(index) else {
                continue;
            };
            let occurrence = self.manual_queue[..index]
                .iter()
                .filter(|other| *other == uri)
                .count();
            if let Loadable::Loaded(queue) = &mut self.queue {
                let queued_len = Self::end_of_queued_rows(&queue.queue, &self.manual_queue);
                if let Some(row) = queue.queue[..queued_len]
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.uri() == uri)
                    .nth(occurrence)
                    .map(|(row, _)| row)
                {
                    queue.queue.remove(row);
                }
            }
            self.remove_manual_queue_row(index);
        }
    }

    /// Puts the first `queued_len` rows on show, the Playing next section,
    /// in `manual_queue` order, which is the order the engine is given. A
    /// move works on `manual_queue`; when an accepted answer from Spotify
    /// had those rows in another order, moving the shown row at the same
    /// index would move a different song than the engine does.
    fn show_manual_queue_order(&mut self, queued_len: usize) {
        let Loadable::Loaded(queue) = &mut self.queue else {
            return;
        };
        let queued_len = queued_len.min(queue.queue.len());
        let mut shown: Vec<Option<PlayableItem>> =
            queue.queue.drain(..queued_len).map(Some).collect();
        let mut ordered = Vec::with_capacity(shown.len());
        for uri in &self.manual_queue {
            if let Some(item) = shown
                .iter_mut()
                .find(|item| item.as_ref().is_some_and(|item| item.uri() == uri))
                .and_then(Option::take)
            {
                ordered.push(item);
            }
        }
        ordered.extend(shown.into_iter().flatten());
        queue.queue.splice(0..0, ordered);
    }

    /// Index after manual queue rows and before context rows.
    fn end_of_queued_rows(rows: &[PlayableItem], manual: &[String]) -> usize {
        let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for uri in manual {
            *counts.entry(uri.as_str()).or_insert(0) += 1;
        }
        let mut at = 0;
        for item in rows {
            match counts.get_mut(item.uri()) {
                Some(left) if *left > 0 => {
                    *left -= 1;
                    at += 1;
                }
                _ => break,
            }
        }
        at
    }

    /// Queue row built from cached details or a temporary label.
    fn optimistic_queue_item(&self, uri: &str, label: &str) -> PlayableItem {
        let cached = util::uri_id(uri)
            .and_then(|id| self.track_cache.get(id))
            .cloned();
        if let Some(track) = cached {
            return PlayableItem::Track(track);
        }
        if let Some(item) = self.queue.get().and_then(|queue| {
            queue
                .currently_playing
                .iter()
                .chain(&queue.queue)
                .find(|item| item.uri() == uri)
        }) {
            return item.clone();
        }
        if let Some(item) = self
            .playlist_pages
            .values()
            .flat_map(|page| &page.items.items)
            .filter_map(PlaylistItem::playable)
            .find(|item| item.uri() == uri)
        {
            return item.clone();
        }
        let known = self
            .album_pages
            .values()
            .flat_map(|page| &page.tracks.items)
            .chain(self.library.liked.items.iter().map(|saved| &saved.track))
            .chain(
                self.search
                    .results
                    .get()
                    .into_iter()
                    .flat_map(|results| results.tracks.iter().flat_map(|page| &page.items)),
            )
            .find(|track| track.uri == uri);
        if let Some(track) = known {
            return PlayableItem::Track(track.clone());
        }
        PlayableItem::Track(crate::api::models::Track {
            uri: uri.to_string(),
            name: label.to_string(),
            ..Default::default()
        })
    }

    fn expire_pending_queue_adds(&mut self) {
        if !self.pending_queue_batches.is_empty() {
            return;
        }
        self.pending_queue_adds
            .retain(|addition| addition.at.elapsed() < Duration::from_secs(30));
    }

    /// Restores pending additions missing from a stale fetched queue.
    fn reconcile_pending_queue(&mut self) {
        self.expire_pending_queue_adds();
        if self.pending_queue_adds.is_empty() {
            return;
        }
        let Loadable::Loaded(queue) = &mut self.queue else {
            return;
        };
        let fetched: std::collections::HashSet<String> = queue
            .queue
            .iter()
            .map(|item| item.uri().to_string())
            .collect();
        // A fetched or currently playing addition is no longer pending.
        let current = self.current_track_uri();
        self.pending_queue_adds.retain(|addition| {
            !fetched.contains(addition.item.uri())
                && current.as_deref() != Some(addition.item.uri())
        });
        let missing: Vec<PlayableItem> = self
            .pending_queue_adds
            .iter()
            .map(|addition| addition.item.clone())
            .collect();
        let at = match &self.queue {
            Loadable::Loaded(queue) => Self::end_of_queued_rows(&queue.queue, &self.manual_queue),
            _ => 0,
        };
        if let Loadable::Loaded(queue) = &mut self.queue {
            for item in missing.into_iter().rev() {
                queue.queue.insert(at, item);
            }
        }
    }

    /// Answer from the rows already held locally. A found duplicate is
    /// definitive even for a partial playlist; an empty answer is definitive
    /// only when the whole playlist is present.
    pub(crate) fn local_playlist_duplicates(
        &self,
        id: &str,
        items: &[PlayableItem],
    ) -> Option<Vec<String>> {
        let page = self.playlist_pages.get(id)?;
        let existing: HashSet<&str> = page
            .items
            .items
            .iter()
            .filter_map(PlaylistItem::playable)
            .map(PlayableItem::uri)
            .chain(page.local_additions.iter().map(String::as_str))
            .collect();
        let duplicates: Vec<String> = items
            .iter()
            .map(PlayableItem::uri)
            .filter(|uri| existing.contains(*uri))
            .map(str::to_string)
            .collect();
        if !duplicates.is_empty() || page.items.is_complete() {
            Some(duplicates)
        } else {
            None
        }
    }

    /// Plays a playlist's `spotify:local:` songs from `folder`, or none.
    /// The player reads the folder when it starts, so it restarts.
    pub(crate) fn set_local_files_folder(&mut self, folder: Option<std::path::PathBuf>) {
        self.settings.local_files_folder = folder
            .as_ref()
            .map(|folder| folder.to_string_lossy().into_owned());
        self.local_files = None;
        if let Some(folder) = folder {
            self.backend.send(Command::ScanLocalFiles(folder));
        }
        self.actions.push(Action::RestartEngine);
    }

    /// Whether the song at `uri` can be queued. Spotify's queue refuses a
    /// `spotify:local:` URI, so a local file queues only on this computer's
    /// active player, which plays it from the local files folder, and only
    /// when the folder holds it (#1002).
    pub fn can_queue(&self, uri: &str) -> bool {
        !uri.starts_with(LOCAL_URI_PREFIX)
            || (self.queue_locally_reorderable()
                && self
                    .local_files
                    .as_ref()
                    .is_some_and(|(_, uris)| uris.contains_key(&local_file_key(uri))))
    }

    /// The file in the local files folder that `uri` plays from.
    pub fn local_file(&self, uri: &str) -> Option<&std::path::Path> {
        if !uri.starts_with(LOCAL_URI_PREFIX) {
            return None;
        }
        let (_, files) = self.local_files.as_ref()?;
        files
            .get(&local_file_key(uri))
            .map(std::path::PathBuf::as_path)
    }

    /// The cover embedded in the local file `uri` plays from, unless it
    /// was read and holds none (#1001).
    pub fn local_art(&self, uri: &str) -> Option<String> {
        let url = crate::local_tags::art_url(self.local_file(uri)?);
        (!self.backend.art().is_coverless(&url)).then_some(url)
    }

    /// The cover for `item` drawn about `pixels` wide: Spotify's, or for a
    /// local file the one in the file.
    pub fn item_image(&self, item: &PlayableItem, pixels: u32) -> Option<String> {
        item.image(pixels)
            .map(str::to_string)
            .or_else(|| self.local_art(item.uri()))
    }

    /// Whether `item` can start playback here. A local file is offered
    /// whenever a local files folder is set; the folder scan only decides
    /// whether its file can be found, and a missing one is reported as
    /// unavailable when it plays.
    pub fn row_playable(&self, item: &PlayableItem) -> bool {
        crate::ui::widgets::row_playable(item)
            || (item.uri().starts_with(LOCAL_URI_PREFIX)
                && self.settings.local_files_folder().is_some()
                && (self.local_files.is_none() || self.local_file(item.uri()).is_some()))
    }

    /// The picked rows to remove one by one, when the removal includes a
    /// song the loaded rows hold more than once: by URI, Spotify would
    /// remove every copy (#937). Only rows whose positions are exact count:
    /// the rows load from the start and each position holds its song.
    fn repeated_rows_to_remove(
        &self,
        playlist_id: &str,
        uris: &[String],
        positions: &[u32],
    ) -> Option<Vec<crate::session_reads::RemovedRow>> {
        let items = &self.playlist_pages.get(playlist_id)?.items;
        if positions.is_empty() || positions.len() != uris.len() || items.base_offset != 0 {
            return None;
        }
        let holds = |row: &crate::api::models::PlaylistItem, uri: &str| {
            row.playable().is_some_and(|item| item.uri() == uri)
        };
        let repeated = uris
            .iter()
            .any(|uri| items.items.iter().filter(|row| holds(row, uri)).count() > 1);
        if !repeated {
            return None;
        }
        uris.iter()
            .zip(positions)
            .map(|(uri, &position)| {
                let row = items.items.get(position as usize)?;
                holds(row, uri).then(|| crate::session_reads::RemovedRow {
                    uri: uri.clone(),
                    position,
                    copy: items.items[..position as usize]
                        .iter()
                        .filter(|row| holds(row, uri))
                        .count() as u32,
                })
            })
            .collect()
    }

    /// Removes exactly `rows` from the screen now and from Spotify through
    /// the session; the answer is the usual playlist change.
    /// The rows a removal is about to take, with their positions in the whole list.
    fn playlist_rows_removed(
        &self,
        playlist_id: &str,
        uris: &[String],
        positions: &[u32],
    ) -> Vec<(u32, PlayableItem)> {
        let Some(page) = self.playlist_pages.get(playlist_id) else {
            return Vec::new();
        };
        let base = page.items.base_offset;
        page.items
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                let item = row.playable()?;
                let position = base + index as u32;
                let picked = if positions.is_empty() {
                    uris.iter().any(|uri| uri == item.uri())
                } else {
                    positions.contains(&position)
                };
                picked.then(|| (position, item.clone()))
            })
            .collect()
    }

    fn offer_playlist_undo(&mut self, playlist_id: &str, removed: Vec<(u32, PlayableItem)>) {
        let message = match removed.as_slice() {
            [] => return,
            [(_, item)] => gettext(self.locale, "Removed {name}").replace("{name}", item.name()),
            many => gettext(self.locale, "Removed {count} songs")
                .replace("{count}", &many.len().to_string()),
        };
        let undo = gettext(self.locale, "Undo");
        self.toast_with(
            message,
            undo,
            Action::UndoPlaylistRemoval {
                playlist_id: playlist_id.to_owned(),
                runs: removal_runs(removed),
            },
        );
    }

    fn remove_playlist_rows(
        &mut self,
        playlist_id: String,
        mut rows: Vec<crate::session_reads::RemovedRow>,
    ) {
        rows.sort_by_key(|row| std::cmp::Reverse(row.position));
        rows.dedup_by_key(|row| row.position);
        self.prepare_playlist_mutation(&playlist_id);
        if let Some(page) = self.playlist_pages.get_mut(&playlist_id) {
            for row in &rows {
                if (row.position as usize) < page.items.items.len() {
                    page.items.items.remove(row.position as usize);
                }
            }
            page.items.revision = page.items.revision.wrapping_add(1);
            let removed = rows.len() as u32;
            let items = &page.items.items;
            page.local_additions.retain(|uri| {
                items
                    .iter()
                    .any(|row| row.playable().is_some_and(|item| item.uri() == uri))
            });
            page.items.total = page.items.total.map(|total| total.saturating_sub(removed));
            page.items.next_offset = page
                .items
                .next_offset
                .map(|offset| offset.saturating_sub(removed));
            if let Loadable::Loaded(playlist) = &mut page.playlist
                && let Some(count) = playlist.items_count.as_mut().or(playlist.tracks.as_mut())
            {
                count.total = count.total.saturating_sub(removed);
            }
        }
        self.playlist_busy = true;
        self.backend
            .send(Command::RemovePlaylistRows { playlist_id, rows });
    }

    fn prepare_playlist_mutation(&mut self, id: &str) {
        let Some(page) = self.playlist_pages.get_mut(id) else {
            return;
        };
        page.pending_writes += 1;
        self.load_generation += 1;
        page.generation = self.load_generation;
        page.items_generation = page.generation;
        // Reads issued before the edit describe the old snapshot and must not
        // be allowed to replace the optimistic rows when they arrive.
        page.items.loading = page.refresh_after_write;
        page.items.clear_windows();
        page.cache_saved_through = None;
        page.cache_saved_rows = 0;
        page.cache_saved_total = None;
        // Let the old write finish before checkpointing the edited snapshot.
        page.cache_append_valid = false;
        page.cache_restored_through = None;
        page.pending_cache = None;
    }

    fn request_playlist_add(
        &mut self,
        playlist_id: String,
        playlist_name: String,
        items: Vec<PlayableItem>,
        position: Option<u32>,
    ) {
        if self.add_playlist_sources(&playlist_id, &playlist_name, &items, position) {
            return;
        }
        match self.local_playlist_duplicates(&playlist_id, &items) {
            Some(duplicate_uris) if duplicate_uris.is_empty() => {
                self.add_to_playlist_now(playlist_id, playlist_name, items, position);
            }
            Some(duplicate_uris) => {
                self.confirm_duplicates(Dialog::ConfirmPlaylistDuplicates {
                    playlist_id,
                    playlist_name,
                    items,
                    position,
                    duplicate_uris,
                });
            }
            None => {
                self.playlist_busy = true;
                self.backend.api(ApiRequest::CheckPlaylistDuplicates {
                    playlist_id,
                    playlist_name,
                    items,
                    position,
                });
            }
        }
    }

    /// The heart's checklist, applied in its order: the unlike first, then
    /// out of each playlist that lost its check, then into each new one.
    fn update_playlists(
        &mut self,
        item: PlayableItem,
        unlike: bool,
        add: Vec<(String, String)>,
        remove: Vec<String>,
        ctx: &egui::Context,
    ) {
        let uri = item.uri().to_owned();
        // A like already undone elsewhere must not be liked again.
        if unlike && self.is_saved(&uri) == Some(true) {
            if crate::soundcloud::is_track_uri(&uri) {
                self.toggle_soundcloud_like(&uri);
            } else {
                self.apply(Action::ToggleSaved(uri.clone()), ctx);
            }
        }
        for id in remove {
            if let Some(mixed) = id.strip_prefix(crate::mixed_playlists::PLAYLIST_PREFIX) {
                let positions: Vec<u32> = self
                    .mixed_playlists
                    .get(mixed)
                    .map(|playlist| {
                        playlist
                            .entries
                            .iter()
                            .enumerate()
                            .filter(|(_, entry)| entry.track.uri == uri)
                            .map(|(at, _)| at as u32)
                            .collect()
                    })
                    .unwrap_or_default();
                if !positions.is_empty() {
                    self.apply(
                        Action::RemoveFromPlaylist {
                            playlist_id: id,
                            uris: vec![uri.clone(); positions.len()],
                            positions,
                        },
                        ctx,
                    );
                }
            } else if crate::youtube::is_external(&uri) {
                self.remove_source_song(&id, &uri);
            } else if self
                .local_playlist_duplicates(&id, std::slice::from_ref(&item))
                .is_some_and(|found| !found.is_empty())
            {
                // Only a playlist read far enough to hold the song is
                // written to; an unread one was never checked.
                self.apply(
                    Action::RemoveFromPlaylist {
                        playlist_id: id,
                        uris: vec![uri.clone()],
                        positions: Vec::new(),
                    },
                    ctx,
                );
            }
        }
        for (id, name) in add {
            self.request_playlist_add(id, name, vec![item.clone()], None);
        }
    }

    /// Shows a duplicate question, or keeps it for when the open dialog
    /// closes. Adds to several playlists can each ask one.
    fn confirm_duplicates(&mut self, prompt: Dialog) {
        if self.dialog.is_some() {
            self.duplicate_prompts.push_back(prompt);
        } else {
            self.dialog = Some(prompt);
        }
    }

    fn add_to_playlist_now(
        &mut self,
        playlist_id: String,
        playlist_name: String,
        items: Vec<PlayableItem>,
        position: Option<u32>,
    ) {
        if self.add_playlist_sources(&playlist_id, &playlist_name, &items, position) {
            return;
        }
        if items.is_empty() {
            return;
        }
        self.playlist_busy = true;
        for item in &items {
            if let PlayableItem::Track(track) = item {
                self.remember_track_recording(track);
            }
        }

        self.prepare_playlist_mutation(&playlist_id);
        let added = items.len().try_into().unwrap_or(u32::MAX);
        let added_by = self.user_id().map(|id| UserRef {
            id: Some(id.to_string()),
        });
        let added_at = Some(jiff::Timestamp::now().to_string());
        if let Some(page) = self.playlist_pages.get_mut(&playlist_id) {
            let current_total = page.items.total.unwrap_or_else(|| {
                page.items
                    .base_offset
                    .saturating_add(page.items.items.len() as u32)
            });
            let at = position.unwrap_or(current_total);
            let start = page.items.base_offset;
            let end = start.saturating_add(page.items.items.len() as u32);
            for item in &items {
                page.local_additions.insert(item.uri().to_string());
            }
            if page.items.loaded_once && (start..=end).contains(&at) {
                let relative = (at - start) as usize;
                page.items.items.splice(
                    relative..relative,
                    items.iter().cloned().map(|item| PlaylistItem {
                        added_at: added_at.clone(),
                        added_by: added_by.clone(),
                        is_local: false,
                        item: Some(item),
                        track: None,
                    }),
                );
            } else if at < start {
                // A delayed confirmation can arrive after the user opened a
                // different slice. Keep that slice attached to the same rows.
                page.items.base_offset = start.saturating_add(added);
            }
            if page.items.loaded_once
                && at <= end
                && let Some(next) = &mut page.items.next_offset
            {
                *next = next.saturating_add(added);
            }
            page.items.total = Some(current_total.saturating_add(added));
            page.items.revision = page.items.revision.wrapping_add(1);
            if let Some(playlist) = page.playlist.get_mut() {
                increase_playlist_total(playlist, added);
            }
        }
        if let Some(playlists) = self.library.playlists.get_mut()
            && let Some(playlist) = playlists
                .iter_mut()
                .find(|playlist| playlist.id == playlist_id)
        {
            increase_playlist_total(playlist, added);
        }

        self.backend.api(ApiRequest::AddToPlaylist {
            playlist_id,
            playlist_name,
            uris: items.iter().map(|item| item.uri().to_string()).collect(),
            position,
        });
    }

    /// Appends the songs linked in pasted text to an editable playlist.
    /// Songs this app already knows add their rows at once; the rest are
    /// asked of Spotify first, so that every row has its name.
    fn paste_songs(&mut self, playlist_id: String, text: &str) {
        let playlist_id = playlist_id
            .strip_prefix(playlist_sources::OVERLAY_TARGET)
            .unwrap_or(&playlist_id)
            .to_string();
        let playlist_name =
            if let Some(id) = playlist_id.strip_prefix(crate::mixed_playlists::PLAYLIST_PREFIX) {
                self.mixed_playlists
                    .get(id)
                    .map(|playlist| playlist.name.clone())
            } else {
                self.playlist_pages
                    .get(&playlist_id)
                    .and_then(|page| page.playlist.get())
                    .filter(|playlist| self.can_edit_playlist(playlist))
                    .map(|playlist| playlist.name.clone())
            };
        let Some(playlist_name) = playlist_name else {
            return;
        };
        let uris: Vec<String> = text
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter_map(|text| {
                if crate::soundcloud::track_id(text).is_some() {
                    Some(text.to_string())
                } else if let Some(item) = self
                    .copied_songs
                    .iter()
                    .find(|item| util::item_link(item).as_deref() == Some(text))
                {
                    Some(item.uri().to_string())
                } else {
                    crate::link::parse(text)
                }
            })
            .filter(|uri| {
                crate::youtube::is_external(uri)
                    || matches!(util::uri_kind(uri), Some("track" | "episode"))
            })
            .collect();
        if uris.is_empty() {
            self.toast(gettext(
                self.locale,
                "The clipboard has no known song links",
            ));
            return;
        }
        let mut paste = PendingPaste {
            playlist_id,
            playlist_name,
            uris,
            found: HashMap::new(),
            missing: HashSet::new(),
        };
        for uri in paste.uris.clone() {
            if paste.found.contains_key(&uri) || paste.missing.contains(&uri) {
                continue;
            }
            if let Some(item) = self.known_song(&uri) {
                paste.found.insert(uri, item);
            } else if crate::youtube::is_track_uri(&uri) {
                self.backend.send(Command::YouTubeTrack {
                    uri,
                    generation: self.youtube.generation,
                });
            } else if let Some(id) = uri.strip_prefix("spotify:track:").map(str::to_string) {
                if self.track_requests.insert(id.clone()) {
                    self.backend.api(ApiRequest::Track { id });
                }
            } else {
                // Episodes are only added from what this app has shown.
                paste.missing.insert(uri);
            }
        }
        self.pending_pastes.push(paste);
        self.finish_pastes();
    }

    /// A song this app has already shown, by its URI.
    fn known_song(&mut self, uri: &str) -> Option<PlayableItem> {
        if let Some(item) = self.copied_songs.iter().find(|item| item.uri() == uri) {
            return Some(item.clone());
        }
        if crate::youtube::is_external(uri) {
            return self.soundcloud_track(uri).cloned().map(PlayableItem::Track);
        }
        let id = uri.strip_prefix("spotify:track:")?;
        self.read_cached_track(id).map(PlayableItem::Track)
    }

    /// Records Spotify's answer for a pasted song link: the song, or `None`
    /// when there is no such song.
    fn resolve_pasted_song(&mut self, uri: &str, item: Option<PlayableItem>) {
        if self.pending_pastes.is_empty() {
            return;
        }
        for paste in &mut self.pending_pastes {
            if !paste.uris.iter().any(|pasted| pasted == uri) {
                continue;
            }
            match &item {
                Some(item) => {
                    paste.found.insert(uri.to_string(), item.clone());
                }
                None => {
                    paste.missing.insert(uri.to_string());
                }
            }
        }
        self.finish_pastes();
    }

    /// Adds every paste whose songs are all known, or known to be missing.
    fn finish_pastes(&mut self) {
        let mut index = 0;
        while index < self.pending_pastes.len() {
            if !self.pending_pastes[index].settled() {
                index += 1;
                continue;
            }
            let paste = self.pending_pastes.remove(index);
            let items: Vec<PlayableItem> = paste
                .uris
                .iter()
                .filter_map(|uri| paste.found.get(uri).cloned())
                .collect();
            let skipped = paste.uris.len() - items.len();
            if skipped > 0 {
                self.toast_error(
                    ngettext(
                        self.locale,
                        // Translators: {count} is the number of pasted links that failed.
                        "{count} pasted link could not be added",
                        "{count} pasted links could not be added",
                        skipped as u32,
                    )
                    .replace("{count}", &skipped.to_string()),
                );
            }
            if !items.is_empty() {
                self.request_playlist_add(paste.playlist_id, paste.playlist_name, items, None);
            }
        }
    }

    fn set_saved(&mut self, uri: String, saved: bool) {
        if !uri.starts_with("spotify:")
            || util::uri_kind(&uri).is_none()
            || uri.starts_with("spotify:local:")
        {
            return;
        }
        if uri.starts_with("spotify:playlist:") {
            self.saved.insert(uri.clone(), saved);
            let id = util::uri_id(&uri).unwrap_or_default().to_string();
            self.backend
                .api(ApiRequest::FollowPlaylist { id, follow: saved });
            return;
        }
        self.set_saved_state(uri.clone(), saved);
        self.saved_writes.insert(uri.clone(), saved);
        if self.change_liked_song(&uri, saved) {
            self.sync_liked_songs();
            self.ensure_liked_songs();
        }
        self.backend.api(ApiRequest::SetSaved {
            uris: vec![uri],
            saved,
        });
    }

    // ---- actions -----------------------------------------------------------------

    fn apply_actions(&mut self, ctx: &egui::Context) {
        for cover in self.uploaded_covers.values() {
            ctx.include_bytes(cover.cover.uri.clone(), cover.cover.jpeg.clone());
        }
        self.frame_now = None;
        let mut actions = std::mem::take(&mut self.actions);
        while !actions.is_empty() {
            for action in actions.drain(..) {
                self.apply(action, ctx);
            }
            actions = std::mem::take(&mut self.actions);
        }
        if self.dialog.is_none() {
            self.dialog = self.duplicate_prompts.pop_front();
        }
    }

    /// Applies the pass's actions, then lets the edge look at what they
    /// changed, so a queue or playlist edit is noticed in this pass and its
    /// wait is scheduled, rather than found by a later one.
    fn apply_actions_and_offer_edge(&mut self, ctx: &egui::Context) {
        self.apply_actions(ctx);
        self.edge_tick();
    }

    fn leave_lyrics_fullscreen(&mut self, ctx: &egui::Context) {
        if let Some(was_fullscreen) = self.lyrics.fullscreen.take() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(was_fullscreen));
            if self.lyrics.restore_maximized {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            }
            self.lyrics.fullscreen_restoring = Some(was_fullscreen);
            self.lyrics.fullscreen_seen = false;
            self.lyrics.line_shown = None;
        }
    }

    /// Apply one queued UI action after drawing, updating optimistic local state
    /// and scheduling any backend work or preference persistence it requires.
    pub(crate) fn apply(&mut self, action: Action, ctx: &egui::Context) {
        let Some(action) = self.apply_playlist_source_action(action, ctx) else {
            return;
        };
        if self.live_intercept(&action) {
            return;
        }
        if matches!(
            &action,
            Action::Open(_)
                | Action::OpenSongRadio { .. }
                | Action::OpenUri(_)
                | Action::OpenLink(_)
                | Action::AddPlaylistLink(_)
                | Action::FocusSearch
                | Action::Back
                | Action::Forward
                | Action::SignOut
                | Action::ToggleWinampWindow
                | Action::ToggleFriendsPanel
        ) {
            // ToggleQueuePanel is deliberately absent: in lyrics fullscreen
            // it flips the queue column instead of leaving the view.
            self.leave_lyrics_fullscreen(ctx);
        }
        if self.changes_song_by_hand(&action) {
            self.leave_repeat_one();
        }
        // Pausing or skipping while a play-search is in flight is a newer
        // choice; seeking and volume leave the search to play its match.
        if matches!(
            &action,
            Action::TogglePlay | Action::Next | Action::Previous
        ) {
            self.supersede_play_search();
        }
        if self.dispatch_hybrid_action(&action) {
            return;
        }
        match action {
            Action::SaveMixedPlaylist { .. }
            | Action::DuplicateMixedPlaylist(_)
            | Action::ImportMixedPlaylist(_) => {
                // The source adapter applies these before this match; one
                // reaching it is a bug, logged rather than aborting playback.
                log::error!("a local playlist action reached the general dispatcher");
            }
            Action::Open(page) => self.open(page),
            Action::Live(action) => {
                if matches!(action, crate::friends::live::Action::SetSharing(false)) {
                    self.stats_unshare();
                }
                self.live_action(action);
            }
            Action::Stats(action) => self.stats_action(action),
            Action::GroupPlaylist { uri, name, purpose } => {
                self.group_playlist(uri, name, purpose);
            }
            Action::JoinPartyLink { group, party } => self.join_party_link(group, party),
            Action::SetDiscordPresence(on) => {
                self.settings.discord_presence = on;
                self.mark_settings_dirty();
                self.discord_tick(true);
            }
            Action::ChooseSongsToShare => self.backend.choose_songs_to_share(),
            Action::SharePlaying => self.share_playing(),
            Action::OpenSoloistSetup => {
                crate::ui::settings::jump_to(ctx, &gettext(self.locale, "Spotify Soloist"));
                self.actions.push(Action::Open(Page::Settings));
            }
            Action::OpenSharedFiles => {
                self.open_shared_files = true;
                self.actions.push(Action::Open(Page::Group));
            }
            Action::ShowToast(message) => self.toast(message),
            Action::Friends(action) => {
                if matches!(
                    action,
                    crate::friends::Action::Leave | crate::friends::Action::LeaveGroup
                ) {
                    self.live_forget();
                }
                if (!self.offline
                    || matches!(
                        action,
                        crate::friends::Action::Leave | crate::friends::Action::DismissSecret
                    ))
                    && let Some(request) = self.friends_feed.begin(action)
                {
                    self.backend.send(Command::Friends(request));
                }
            }
            Action::DownloadShare(id) => self.download_share(&id),
            Action::RevealFile(path) => {
                if crate::opener::reveal(&path).is_err() {
                    self.toast_error("The file's folder could not be opened.");
                }
            }
            Action::DragFileOut(path) => {
                if !path.is_file() {
                    self.downloaded_files.retain(|_, file| *file != path);
                    self.toast_error("That file was moved or deleted. Download it again.");
                } else if !crate::drag_out::start(&path) {
                    let _ = crate::opener::reveal(&path);
                }
            }
            Action::Download(items) => self.download_items(items),
            Action::DownloadAll { uri, name } => self.download_all(uri, name),
            Action::CancelDownload(id) => {
                if let Some(progress) = self.downloads.active.get_mut(&id) {
                    progress.cancelling = true;
                    self.backend.send(Command::CancelDownload(id));
                }
            }
            Action::OpenSongRadio { uri, track } => self.open_song_radio(&uri, &track),
            Action::PrepareTint(url) => {
                if self.settings.accent_from_art {
                    self.tint_for(Some(&url));
                }
            }
            Action::OpenUri(uri) => {
                if let Some(page) = Page::from_uri(&uri) {
                    self.open(page);
                }
            }
            Action::OpenLink(uri) if crate::link::party(&uri).is_some() => {
                self.actions.push(Action::ShowWindow);
                if let Some((group, party)) = crate::link::party(&uri) {
                    self.join_party_link(group, party);
                }
            }
            Action::OpenLink(uri) => {
                // The window first: a link is the user asking for the
                // app, signed in or not, and the page follows when it can.
                self.prerelease.cancel();
                self.pending_link = Some(uri);
                self.open_pending_link();
                self.actions.push(Action::ShowWindow);
            }
            Action::AddPlaylistLink(item) => {
                self.apply(Action::ShowWindow, ctx);
                self.open_playlist_link(&item);
            }
            Action::PlaylistLinkChosen => {
                self.pending_playlist_link = None;
                self.dialog = None;
                self.toast("Adding to playlist…");
            }
            Action::Back => {
                if self.can_go_back() {
                    self.pending_link = None;
                    self.prerelease.cancel();
                    self.history_index -= 1;
                    let page = self.page().clone();
                    self.touch_page(&page);
                    self.ensure_loaded(page.clone());
                    self.retain_table_rows(&page);
                    self.evict_stale_pages();
                }
            }
            Action::Forward => {
                if self.can_go_forward() {
                    self.pending_link = None;
                    self.prerelease.cancel();
                    self.history_index += 1;
                    let page = self.page().clone();
                    self.touch_page(&page);
                    self.ensure_loaded(page.clone());
                    self.retain_table_rows(&page);
                    self.evict_stale_pages();
                }
            }
            Action::PlayContext {
                uri,
                offset_uri,
                offset_index,
            } => {
                let mut request = PlayRequest::context(uri);
                request.offset_uri = offset_uri;
                request.offset_position = offset_index;
                self.play_request(request, false);
            }
            // Answered by the search's response, which plays the match.
            // Taking the serial here, not when the command arrives, keeps
            // a play queued before it from superseding it.
            Action::PlaySearch { kind, query } => {
                let serial = self.play_search_serial.next();
                self.backend.api(ApiRequest::PlaySearch {
                    kind,
                    query,
                    serial,
                });
            }
            Action::PlaySearchMatch { uri, serial } => {
                if self.play_search_serial.is_current(serial) {
                    self.play_request(PlayRequest::context(uri), false);
                }
            }
            Action::PlayUris { uris, index } => {
                if uris.is_empty() {
                    return;
                }
                let (uris, index) = cap_uris(&uris, index);
                let request = PlayRequest::tracks(uris).starting_at_index(index);
                self.play_request(request, false);
            }
            Action::PhoneControl(kind) => self.phone_control(kind),
            Action::TakeFromPhone => self.take_from_phone(),
            Action::PlayEpisode { uri, resume_ms } => {
                // A started episode continues from the place the row or card
                // showed as time left. The playing episode is left where it
                // is playing, not sent back to a saved position older than it.
                let mut request = PlayRequest::tracks(vec![uri.clone()]).starting_at_index(0);
                if self.now_playing().is_none_or(|now| now.uri != uri)
                    && let Some(position_ms) = resume_ms
                {
                    request.position_ms = position_ms;
                }
                self.play_request(request, false);
            }
            Action::PlayFromRow {
                context,
                uri,
                index,
            } => match context {
                RowContext::Context {
                    uri: context_uri, ..
                } => {
                    // A song in the playlist more than once starts at the
                    // chosen copy; by URI Spotify would start the first.
                    let request = match self.repeated_row_position(&context_uri, &uri, index) {
                        Some(position) => {
                            PlayRequest::context(context_uri.clone()).starting_at_index(position)
                        }
                        None => PlayRequest::context(context_uri.clone()).starting_at_uri(&uri),
                    };
                    self.play_request(request, false);
                    self.played_row = Some(PlayedRow {
                        context: context_uri,
                        view: false,
                        index,
                        uri,
                    });
                }
                RowContext::Uris(uris) => {
                    // The click names a song. A row that plays a list of its
                    // own, as each Recent row does, still hands over its
                    // place in the list on screen; when that place holds
                    // another song, the song wins, as it does in Next up.
                    let index = if uris.get(index as usize).is_some_and(|held| *held == uri) {
                        index
                    } else {
                        uris.iter()
                            .position(|held| *held == uri)
                            .map_or(index, |position| position as u32)
                    };
                    let (uris, index) = cap_uris(uris.as_ref(), index);
                    let request = PlayRequest::tracks(uris).starting_at_index(index);
                    self.play_request(request, false);
                }
                RowContext::Queue => self.play_queue_item(index as usize, uri),
                RowContext::View {
                    uris, context_uri, ..
                } => {
                    let played = uris.get(index as usize).cloned().map(|uri| PlayedRow {
                        context: context_uri.clone(),
                        view: true,
                        index,
                        uri,
                    });
                    let (uris, index) = cap_uris(uris.as_ref(), index);
                    if let Some(uri) = uris.get(index as usize) {
                        self.cache_track_from_context(&context_uri, uri);
                    }
                    let request = PlayRequest::tracks(uris).starting_at_index(index);
                    self.play_request(request, false);
                    self.played_row = played;
                    self.note_recent_context(&context_uri);
                    self.holds.assumed_context.set(AssumedContext {
                        uri: context_uri,
                        shuffle: self.shuffle_wanted.then_some(true),
                    });
                }
            },
            Action::ShufflePlay(uri) => {
                // The random starting song is picked in `play_request`,
                // which every shuffled play goes through.
                self.play_request(PlayRequest::context(uri), true);
            }
            Action::TogglePlay => self.toggle_play(),
            Action::Next if self.resume_only() => {
                self.step_resume(true);
            }
            Action::Next => {
                // Move the queue head to the playing row immediately. Do not
                // pop when there is no active playback target.
                let target = self.target();
                if !matches!(target, Target::Remote(None)) || self.remote_fresh().is_some() {
                    self.pop_queue_head();
                }
                match target {
                    Target::Local => self.backend.player(PlayerCommand::Next),
                    Target::Remote(device_id) => self.remote(RemoteAction::Next, device_id),
                }
            }
            // Previous restarts after three seconds and otherwise steps back,
            // matching librespot.
            Action::Previous if self.resume_only() => {
                if self.resume_position_ms > RESTART_BEFORE_PREVIOUS {
                    self.resume_position_ms = 0;
                    self.session_dirty = true;
                } else {
                    self.step_resume(false);
                }
            }
            Action::Previous => {
                // Next names its expected destination so the row moves before
                // the engine does. Previous has no forward queue row to name;
                // discard that expectation or a quick Next, Previous leaves
                // the row marker stuck on the skipped-to song.
                self.holds.intent.clear();
                self.queue_start_pending = Some(self.target());
                match self.target() {
                    Target::Local => self.backend.player(PlayerCommand::Previous),
                    Target::Remote(device_id) => self.remote(RemoteAction::Previous, device_id),
                }
            }
            Action::Seek(position_ms) => self.seek(position_ms),
            Action::SeekBy(offset) => {
                if let Some(now) = self.now_playing() {
                    let target = (i64::from(now.position_ms) + offset)
                        .clamp(0, i64::from(now.duration_ms))
                        as u32;
                    self.seek(target);
                }
            }
            Action::SetVolume(percent) => {
                self.volume_before_mute = None;
                self.set_volume(percent, true);
            }
            Action::PreviewVolume(percent) => self.set_volume(percent, false),
            Action::VolumeBy(delta) => {
                if let Some(now) = self.now_playing() {
                    let next =
                        (i16::from(now.volume_percent) + i16::from(delta)).clamp(0, 100) as u8;
                    self.volume_before_mute = None;
                    self.set_volume(next, true);
                } else if self.is_connected() {
                    let current = volume_to_percent(self.local.volume);
                    let next = (i16::from(current) + i16::from(delta)).clamp(0, 100) as u8;
                    self.set_volume(next, true);
                }
            }
            Action::ToggleMute => {
                if !self.can_set_volume() {
                    return;
                }
                let current = self
                    .now_playing()
                    .map(|now| now.volume_percent)
                    .unwrap_or_else(|| volume_to_percent(self.local.volume));
                if current == 0 {
                    let restore = self.volume_before_mute.take().unwrap_or(50).max(5);
                    self.set_volume(restore, true);
                } else {
                    self.volume_before_mute = Some(current);
                    self.set_volume(0, true);
                }
            }
            Action::ToggleShuffle => {
                let shuffle = self
                    .now_playing()
                    .map_or(self.shuffle_wanted, |now| now.shuffle);
                self.set_shuffle(!shuffle);
            }
            Action::SetShuffle(shuffle) => self.set_shuffle(shuffle),
            Action::CycleRepeat => {
                let mode = self.now_playing().map(|now| now.repeat).unwrap_or_default();
                self.set_repeat(mode.next());
            }
            Action::SetRepeat(mode) => self.set_repeat(mode),
            Action::AddToQueue { uri, label } => self.add_to_queue(uri, label),
            Action::QueueMany { songs } => self.queue_many(songs),
            Action::PlayNext { items } => {
                // Unlike a positional drop, Play next must never fall back
                // to appending if the playback target has changed.
                if self.queue_locally_reorderable() {
                    self.apply(Action::InsertInQueue { items, position: 0 }, ctx);
                }
            }
            Action::MoveInQueue { from, to } => {
                if !self.queue_locally_reorderable() {
                    return;
                }
                let queued_len = self.queued_rows_len();
                if from >= queued_len || to > queued_len || from == to || to == from + 1 {
                    return;
                }
                if from < self.manual_queue.len() {
                    let uri = self.manual_queue.remove(from);
                    let at = (if to > from { to - 1 } else { to }).min(self.manual_queue.len());
                    self.manual_queue.insert(at, uri);
                    // Pending additions are tracked by manual_queue index;
                    // shift them the same way the move just shifted the row
                    // they point at, or they end up naming a different song.
                    for addition in &mut self.pending_queue_adds {
                        if addition.manual_index == from {
                            addition.manual_index = at;
                        } else if from < addition.manual_index && addition.manual_index <= at {
                            addition.manual_index -= 1;
                        } else if at <= addition.manual_index && addition.manual_index < from {
                            addition.manual_index += 1;
                        }
                    }
                    self.show_manual_queue_order(queued_len);
                }
                self.session_dirty = true;
                self.resync_local_queue();
            }
            Action::RemoveFromQueue { rows } => self.remove_from_queue(rows),
            Action::InsertInQueue { items, position } => {
                if !self.queue_locally_reorderable() {
                    let songs = items
                        .into_iter()
                        .map(|item| (item.uri().to_string(), item.name().to_string()))
                        .collect();
                    self.queue_many(songs);
                    return;
                }
                let position = position.min(self.queued_rows_len());
                let items: Vec<PlayableItem> = items
                    .into_iter()
                    .filter(|item| self.can_queue(item.uri()))
                    .collect();
                let repeats: Vec<bool> = items
                    .iter()
                    .map(|item| self.queued_moments_ago(item.uri()))
                    .collect();
                let mut inserted = 0;
                for (item, repeat) in items.into_iter().zip(repeats) {
                    if repeat {
                        continue;
                    }
                    let uri = item.uri().to_string();
                    let at = (position + inserted).min(self.manual_queue.len());
                    // Inserting here shifts every later manual_queue row
                    // right by one; keep pending additions pointing at their
                    // own song rather than the one now sitting in their slot.
                    for addition in &mut self.pending_queue_adds {
                        if addition.manual_index >= at {
                            addition.manual_index += 1;
                        }
                    }
                    self.pending_queue_adds.push(PendingQueueAdd {
                        item: item.clone(),
                        at: Instant::now(),
                        manual_index: at,
                        write: None,
                    });
                    if let Loadable::Loaded(queue) = &mut self.queue {
                        queue.queue.insert(at.min(queue.queue.len()), item);
                    }
                    self.manual_queue.insert(at, uri);
                    inserted += 1;
                }
                if inserted > 0 {
                    self.session_dirty = true;
                    self.queued_toast(inserted);
                    self.resync_local_queue();
                }
            }
            Action::SetSavedMany { uris, saved } => {
                let uris: Vec<_> = uris
                    .into_iter()
                    .filter(|uri| {
                        uri.starts_with("spotify:")
                            && matches!(util::uri_kind(uri), Some("track" | "episode"))
                    })
                    .collect();
                let mut changed_tracks = false;
                for uri in &uris {
                    self.set_saved_state(uri.clone(), saved);
                    self.saved_writes.insert(uri.clone(), saved);
                    changed_tracks |= self.change_liked_song(uri, saved);
                }
                if changed_tracks {
                    self.sync_liked_songs();
                    self.ensure_liked_songs();
                }
                if !uris.is_empty() {
                    self.backend.api(ApiRequest::SetSaved { uris, saved });
                }
            }
            Action::ToggleSaved(uri) if crate::youtube::is_track_uri(&uri) => {
                self.toggle_youtube_like(&uri)
            }
            Action::ToggleYouTubeFollow(channel) => self.toggle_youtube_follow(channel),
            Action::ConnectYouTube => self.connect_youtube(),
            Action::CancelYouTubeConnect => {
                self.backend.send(Command::YouTubeAccount(
                    crate::backend::youtube_account::Request::CancelConnect,
                ));
                self.dialog = None;
            }
            Action::DisconnectYouTube => self.disconnect_youtube(),
            Action::SyncYouTube => self.sync_youtube(true),
            Action::SendYouTubeLocalUp => self.send_youtube_local_up(),
            Action::ToggleSoundCloudFollow { id, name, image } => {
                self.toggle_soundcloud_follow(id, name, image)
            }
            Action::SearchYouTube { more } => self.start_youtube_search(more),
            Action::ToggleSoundCloudLike(uri) => self.toggle_soundcloud_like(&uri),
            Action::ToggleSoundCloudRepost(uri) => self.toggle_soundcloud_repost(&uri),
            Action::LoadSoundCloudFollowing { more } => self.load_soundcloud_following(more),
            Action::ToggleSaved(uri) if crate::soundcloud::is_track_uri(&uri) => {
                self.toggle_soundcloud_like(&uri)
            }
            Action::ToggleSaved(uri) => {
                // SoundCloud likes belong at the account-aware action seam.
                // They must never enter Spotify's optimistic library writes.
                if crate::soundcloud::is_uri(&uri) {
                    return;
                }
                let saved = self.is_saved(&uri).unwrap_or(false);
                let targets = if saved {
                    self.saved_toggle_targets(&uri)
                } else {
                    vec![uri]
                };
                let undo = uri_for_undo(saved, &targets);
                for target in targets {
                    self.set_saved(target, !saved);
                }
                if let Some(uri) = undo {
                    let removed = gettext(self.locale, "Removed from your library");
                    let label = gettext(self.locale, "Undo");
                    self.toast_with(removed, label, Action::ToggleSaved(uri));
                }
            }
            Action::AddSoundCloudPlaylist {
                uri,
                playlist_id,
                playlist_name,
            } => {
                self.add_soundcloud_playlist(&uri, playlist_id, playlist_name);
            }
            Action::AddToPlaylist {
                playlist_id,
                playlist_name,
                items,
            } => {
                self.request_playlist_add(playlist_id, playlist_name, items, None);
            }
            Action::InsertInPlaylist {
                playlist_id,
                position,
                items,
            } => {
                let name = self
                    .playlist_pages
                    .get(&playlist_id)
                    .and_then(|page| page.playlist.get())
                    .filter(|playlist| self.can_edit_playlist(playlist))
                    .map(|playlist| playlist.name.clone());
                if let Some(name) = name {
                    self.request_playlist_add(playlist_id, name, items, Some(position));
                }
            }
            Action::ConfirmAddToPlaylist {
                playlist_id,
                playlist_name,
                items,
                position,
            } => {
                // Only the question this answers closes. An add from the
                // phone leaves whatever dialog is open in place.
                if matches!(
                    &self.dialog,
                    Some(Dialog::ConfirmPlaylistDuplicates {
                        playlist_id: asked,
                        items: asked_items,
                        position: asked_position,
                        ..
                    }) if *asked == playlist_id
                        && *asked_items == items
                        && *asked_position == position
                ) {
                    self.dialog = self.duplicate_prompts.pop_front();
                }
                self.add_to_playlist_now(playlist_id, playlist_name, items, position);
            }
            Action::UpdatePlaylists {
                item,
                unlike,
                add,
                remove,
            } => self.update_playlists(*item, unlike, add, remove, ctx),
            Action::RemoveFromPlaylist {
                playlist_id,
                uris,
                positions,
            } => {
                // Taken before anything changes, so Undo knows what and where.
                let removed = self.playlist_rows_removed(&playlist_id, &uris, &positions);
                self.offer_playlist_undo(&playlist_id, removed);
                if let Some(rows) = self.repeated_rows_to_remove(&playlist_id, &uris, &positions) {
                    self.remove_playlist_rows(playlist_id, rows);
                    return;
                }
                let snapshot_id = self
                    .playlist_pages
                    .get(&playlist_id)
                    .and_then(|page| page.playlist.get())
                    .and_then(|playlist| playlist.snapshot_id.clone());
                self.prepare_playlist_mutation(&playlist_id);
                if let Some(page) = self.playlist_pages.get_mut(&playlist_id) {
                    page.local_additions
                        .retain(|uri| !uris.iter().any(|removed| removed == uri));
                    let before = page.items.items.len();
                    page.items.retain(|item| {
                        item.playable()
                            .is_none_or(|playable| !uris.iter().any(|uri| uri == playable.uri()))
                    });
                    let removed = (before - page.items.items.len()) as u32;
                    page.items.total = page.items.total.map(|total| total.saturating_sub(removed));
                    page.items.next_offset = page
                        .items
                        .next_offset
                        .map(|offset| offset.saturating_sub(removed));
                    if let Loadable::Loaded(playlist) = &mut page.playlist
                        && let Some(count) =
                            playlist.items_count.as_mut().or(playlist.tracks.as_mut())
                    {
                        count.total = count.total.saturating_sub(removed);
                    }
                }
                self.playlist_busy = true;
                self.backend.api(ApiRequest::RemoveFromPlaylist {
                    playlist_id,
                    uris,
                    snapshot_id,
                });
            }
            Action::MoveInPlaylist {
                playlist_id,
                from,
                to,
            } => {
                let snapshot_id = self
                    .playlist_pages
                    .get(&playlist_id)
                    .and_then(|page| page.playlist.get())
                    .and_then(|playlist| playlist.snapshot_id.clone());
                self.prepare_playlist_mutation(&playlist_id);
                if let Some(page) = self.playlist_pages.get_mut(&playlist_id) {
                    let base = page.items.base_offset;
                    if from >= base && to >= base {
                        page.items
                            .reorder((from - base) as usize, (to - base) as usize);
                    }
                }
                self.playlist_busy = true;
                self.backend.api(ApiRequest::ReorderPlaylist {
                    playlist_id,
                    range_start: from,
                    insert_before: to,
                    snapshot_id,
                });
            }
            Action::ChoosePlaylistCover(id) => {
                if self.cover_uploads.contains_key(&id) {
                    return;
                }
                if let Some(Dialog::EditPlaylist {
                    id: current, cover, ..
                }) = &mut self.dialog
                    && *current == id
                    && cover.request.is_none()
                    && cover.uploading.is_none()
                {
                    self.cover_request = self.cover_request.wrapping_add(1);
                    cover.request = Some(self.cover_request);
                    cover.error = None;
                    self.backend.choose_playlist_cover(id, self.cover_request);
                }
            }
            Action::UploadPlaylistCover(id) => {
                if self.cover_uploads.contains_key(&id) {
                    return;
                }
                let previous_urls = self
                    .uploaded_covers
                    .get(&id)
                    .map(|pending| pending.previous_urls.clone())
                    .unwrap_or_else(|| {
                        self.playlist_pages
                            .get(&id)
                            .and_then(|page| page.playlist.get())
                            .into_iter()
                            .chain(
                                self.library
                                    .playlists
                                    .get()
                                    .into_iter()
                                    .flatten()
                                    .filter(|playlist| playlist.id == id),
                            )
                            .flat_map(|playlist| {
                                playlist.images.iter().map(|image| image.url.clone())
                            })
                            .collect()
                    });
                if let Some(Dialog::EditPlaylist {
                    id: current, cover, ..
                }) = &mut self.dialog
                    && *current == id
                    && cover.uploading.is_none()
                    && cover.request.is_none()
                    && let Some(selected) = cover.selection.clone()
                {
                    self.cover_request = self.cover_request.wrapping_add(1);
                    cover.uploading = Some(self.cover_request);
                    self.cover_uploads.insert(id.clone(), self.cover_request);
                    cover.error = None;
                    self.backend.api(ApiRequest::UploadPlaylistCover {
                        id,
                        request: self.cover_request,
                        previous_urls,
                        cover: selected,
                    });
                }
            }
            Action::ConnectSoundCloud => {
                if let Some(Dialog::SoundCloudConnect(draft)) = &mut self.dialog
                    && !draft.busy
                {
                    crate::soundcloud::connect::clear_token_editor(ctx);
                    match draft.take_input() {
                        Ok(input) => {
                            draft.busy = true;
                            draft.error = None;
                            let request = self.soundcloud_request.next();
                            self.backend
                                .send(Command::ConnectSoundCloud { input, request });
                        }
                        Err(error) => {
                            draft.error = Some(
                                match error {
                                    crate::soundcloud::account::InputError::Profile => gettext(
                                        self.locale,
                                        "Enter a SoundCloud profile URL or username.",
                                    ),
                                    crate::soundcloud::account::InputError::Token => gettext(
                                        self.locale,
                                        "Paste only the SoundCloud oauth_token cookie value.",
                                    ),
                                }
                                .into_owned(),
                            )
                        }
                    }
                }
            }
            Action::DisconnectSoundCloud => {
                crate::soundcloud::connect::clear_token_editor(ctx);
                self.cancel_soundcloud_playlist_adds();
                self.soundcloud_reconnect = false;
                self.soundcloud_account = crate::soundcloud::account::Account::Disconnected;
                let request = self.soundcloud_request.next();
                self.backend.send(Command::DisconnectSoundCloud(request));
                self.reset_soundcloud_collections();
                self.soundcloud_library.reset();
                self.save_soundcloud_account();
                self.dialog = None;
            }
            Action::ShowDialog(mut dialog) => {
                if matches!(self.dialog, Some(Dialog::SoundCloudConnect(_))) {
                    crate::soundcloud::connect::clear_token_editor(ctx);
                }
                if let Dialog::EditPlaylist { id, cover, .. } = &mut dialog
                    && let Some(request) = self.cover_uploads.get(id)
                {
                    cover.uploading = Some(*request);
                }
                // A duplicate question waits for the new dialog to close
                // rather than going unanswered.
                if let Some(prompt @ Dialog::ConfirmPlaylistDuplicates { .. }) = self.dialog.take()
                {
                    self.duplicate_prompts.push_front(prompt);
                }
                self.dialog = Some(dialog);
            }
            Action::CloseDialog => {
                if matches!(self.dialog, Some(Dialog::SoundCloudConnect(_))) {
                    crate::soundcloud::connect::clear_token_editor(ctx);
                }
                if matches!(&self.dialog, Some(Dialog::SoundCloudConnect(draft)) if draft.busy) {
                    let request = self.soundcloud_request.next();
                    self.backend.send(Command::CancelSoundCloudConnect {
                        account: self.soundcloud_account.clone(),
                        request,
                    });
                }
                self.dialog = self.duplicate_prompts.pop_front();
            }
            Action::CloseAudioKeyBanner => {
                self.audio_key_banner = false;
                self.audio_key_banner_closed = true;
            }
            Action::PlayOnAnotherDevice => {
                if !self.show_devices {
                    self.apply(Action::ToggleDevicesPopup, ctx);
                }
            }
            Action::CreatePlaylist {
                name,
                public,
                add_uris,
            } => {
                self.playlist_busy = true;
                self.dialog = Some(Dialog::CreatePlaylist {
                    name: name.clone(),
                    public,
                    add_uris,
                });
                self.backend.api(ApiRequest::CreatePlaylist {
                    name,
                    public,
                    description: String::new(),
                });
            }
            Action::UpdatePlaylist {
                id,
                name,
                description,
                public,
            } => {
                self.dialog = None;
                let changes = self.changed_playlist_details(&id, name, description, public);
                if changes.kept_description {
                    self.toast_error(gettext(
                        self.locale,
                        "Spotify doesn't let apps remove a playlist description, so it was kept",
                    ));
                }
                if changes.name.is_some()
                    || changes.description.is_some()
                    || changes.public.is_some()
                {
                    self.playlist_busy = true;
                    self.backend.api(ApiRequest::UpdatePlaylist {
                        id,
                        name: changes.name,
                        description: changes.description,
                        public: changes.public,
                    });
                }
            }
            Action::DeletePlaylist(id) => {
                self.dialog = None;
                let uri = format!("spotify:playlist:{id}");
                self.saved.insert(uri.clone(), false);
                self.edit_playlists(PlaylistEdit {
                    uri,
                    added: None,
                    settled_by: None,
                });
                self.backend
                    .api(ApiRequest::FollowPlaylist { id, follow: false });
            }
            Action::Transfer(device_id) => {
                if !self.can_use_spotify_outputs() {
                    return;
                }
                // The listener chose where to play instead.
                self.audio_key_banner = false;
                self.remember_device_choice(&device_id);
                self.transfer(device_id);
            }
            Action::ActivateReceiver(receiver) => {
                if !self.can_use_spotify_outputs() {
                    return;
                }
                self.audio_key_banner = false;
                if self.activating_receiver.is_none() {
                    if let Some(key) = receiver.preference_key() {
                        self.remember_device_choice(&key);
                    }
                    self.activating_receiver = Some(receiver.name.clone());
                    self.activating_play = self.now_playing().is_some_and(|now| now.playing);
                    self.backend.send(Command::ActivateReceiver(receiver));
                }
            }
            Action::RefreshDevices => {
                self.devices_fetched_at = None;
                self.refresh_devices();
                self.backend.send(Command::DiscoverReceivers);
            }
            Action::ClearQueue => self.clear_queue(),
            Action::SaveQueueAsPlaylist => self.save_queue_as_playlist(),
            Action::SaveRadio(seed) => self.save_radio(&seed),
            Action::SetHiddenInPlaylist {
                playlist_uri,
                track_uri,
                hidden,
            } => self.set_hidden_in_playlist(playlist_uri, track_uri, hidden),
            Action::RefreshQueue => self.refresh_queue(true),
            Action::CopyLink(uri) => {
                if let Some(url) = crate::soundcloud::permalink(Some(&uri))
                    .map(str::to_owned)
                    .or_else(|| self.soundcloud_link(&uri))
                    .or_else(|| util::open_spotify_url(&uri))
                {
                    ctx.copy_text(url);
                    self.toast(gettext(self.locale, "Link copied"));
                }
            }
            Action::CopySongs(items) => {
                let links: Vec<String> = items.iter().filter_map(util::item_link).collect();
                if !links.is_empty() {
                    // One link a line, in the platform's own line breaks.
                    let newline = if cfg!(windows) { "\r\n" } else { "\n" };
                    ctx.copy_text(links.join(newline));
                    self.toast(match links.len() {
                        1 => gettext(self.locale, "Link copied").into_owned(),
                        count => ngettext(
                            self.locale,
                            // Translators: {count} is a number of song links, always more than one.
                            "{count} link copied",
                            "{count} links copied",
                            count as u32,
                        )
                        .replace("{count}", &count.to_string()),
                    });
                }
                self.copied_songs = items;
            }
            Action::PasteSongs { playlist_id, text } => self.paste_songs(playlist_id, &text),
            Action::OpenInSpotify(uri) => {
                if let Some(url) = util::open_spotify_url(&uri) {
                    // Through the opener: this means Spotify's page, even when
                    // Encore is the handler for web links.
                    std::thread::spawn(move || {
                        if crate::opener::open(&url).is_err() {
                            log::warn!("unable to open external link");
                        }
                    });
                }
            }
            Action::Search(query) => {
                // Enter submits what was typed; a recent search or a link
                // starts afresh.
                let typed = query == self.search.query;
                self.search.query = query.clone();
                self.search.typed_at = None;
                self.open(Page::Search);
                if typed {
                    self.submit_typed_search(query.trim().to_string());
                } else {
                    self.search.edit_run += 1;
                    self.run_search(query.trim().to_string());
                }
            }
            Action::EndSearchRun => self.search.edit_run += 1,
            Action::ForgetSearch(query) => {
                self.settings.search_history.retain(|entry| entry != &query);
                self.settings_dirty = true;
            }
            Action::SetSearchFilter(filter) => self.search.filter = filter,
            Action::SetSearchSource(source) => {
                if self.search.source == source {
                    return;
                }
                let previous = self.search.source;
                self.search.source = source;
                if matches!(source, SearchSource::All | SearchSource::YouTube)
                    && !self.search.committed.is_empty()
                    && self.search.youtube.needs_load()
                {
                    self.start_youtube_search(false);
                }
                if matches!(source, SearchSource::Spotify | SearchSource::YouTube) {
                    self.search.soundcloud_request += 1;
                    self.search.soundcloud_pending = false;
                    if matches!(self.search.soundcloud, Loadable::Loading) {
                        self.search.soundcloud = Loadable::NotLoaded;
                    }
                    self.backend.send(Command::SoundCloudSearch(
                        crate::soundcloud::browse::SearchRequest {
                            query: String::new(),
                            serial: self.search.serial,
                            request: self.search.soundcloud_request,
                            more: None,
                        },
                    ));
                }
                if matches!(previous, SearchSource::SoundCloud | SearchSource::YouTube)
                    && matches!(source, SearchSource::All | SearchSource::Spotify)
                    && !self.search.committed.is_empty()
                    && self.search.results.get().is_none()
                {
                    self.search.catalogue_pending = true;
                    self.backend.api(ApiRequest::Search {
                        query: self.search.committed.clone(),
                        serial: self.search.serial,
                    });
                }
                if matches!(source, SearchSource::SoundCloud | SearchSource::YouTube) {
                    self.search.catalogue_pending = false;
                    self.backend.api(ApiRequest::Search {
                        query: String::new(),
                        serial: self.search.serial,
                    });
                }
                if !source.supports(self.search.filter) {
                    self.search.filter = SearchFilter::All;
                }
                if matches!(source, SearchSource::All | SearchSource::SoundCloud)
                    && !self.search.committed.is_empty()
                    && self.search.soundcloud.needs_load()
                {
                    self.actions.push(Action::SearchSoundCloud {
                        query: self.search.committed.clone(),
                        serial: self.search.serial,
                    });
                }
            }
            Action::SearchSoundCloud { query, serial } => {
                if serial == self.search.serial
                    && query == self.search.committed
                    && self.search.source != SearchSource::Spotify
                {
                    self.start_soundcloud_search(None);
                }
            }
            Action::MoreSoundCloud(kind) => self.start_soundcloud_search(Some(kind)),
            Action::OpenSoundCloud(uri) => {
                if let Some(page) = Page::from_uri(&uri) {
                    self.open(page);
                }
            }
            Action::SetTopPeriod(period) => self.set_top_period(period),
            Action::FocusSearch => {
                self.search.focus_requested = true;
                if !matches!(self.page(), Page::Search) {
                    self.open(Page::Search);
                }
            }
            Action::LinkPhone => self.remote_ask_code(),
            Action::UndoPlaylistRemoval { playlist_id, runs } => {
                let name = self
                    .playlist_pages
                    .get(&playlist_id)
                    .and_then(|page| page.playlist.get())
                    .map(|playlist| playlist.name.clone())
                    .unwrap_or_default();
                for (position, items) in runs {
                    self.add_to_playlist_now(
                        playlist_id.clone(),
                        name.clone(),
                        items,
                        Some(position),
                    );
                }
            }
            Action::WarmYouTube(uri) => self.backend.send(Command::WarmYouTube(uri)),
            Action::ChooseArtistAccount {
                artist_id,
                side,
                choice,
            } => self.choose_artist_account(artist_id, side, choice),
            Action::SortElsewhereByDate { artist_id, newest } => {
                if let Some(page) = self.artist_pages.get_mut(&artist_id) {
                    page.sources.newest_first = newest;
                }
            }
            Action::ToggleShowAllElsewhere { artist_id, list } => {
                if let Some(page) = self.artist_pages.get_mut(&artist_id)
                    && !page.sources.opened.remove(&list)
                {
                    page.sources.opened.insert(list);
                }
            }
            Action::LoadMore(Page::SoundCloud(uri)) => self.load_soundcloud_page(uri, true),
            Action::LoadMore(page) => self.load_more(page),
            Action::LoadWindow { page, position } => self.load_window(page, position),
            Action::RetryWindow(page) => self.retry_window(page),
            Action::LoadMoreRecents => self.load_more_recents(),
            Action::ReloadRecents => self.reload_recents(),
            Action::SetQueueTab(tab) => {
                self.queue_tab = tab;
                self.session_dirty = true;
                if tab == QueueTab::Recents
                    && self.recents.items.is_empty()
                    && !self.recents.loading
                {
                    self.load_recents(false);
                }
            }
            Action::LoadMoreArtistAlbums(id) => {
                let Some(page) = self.artist_pages.get_mut(&id) else {
                    return;
                };
                let groups = page.filter.groups().to_string();
                let list = page.albums.entry(groups.clone()).or_default();
                if let Some(offset) = list.next_offset.filter(|_| list.can_load_more()) {
                    list.loading = true;
                    self.backend
                        .api(ApiRequest::ArtistAlbums { id, groups, offset });
                }
            }
            Action::SetDiscographyFilter { artist_id, filter } => {
                if let Some(page) = self.artist_pages.get_mut(&artist_id) {
                    page.filter = filter;
                }
                self.load_artist_albums(&artist_id, filter);
            }
            Action::ToggleShowAllTop(id) => {
                if let Some(page) = self.artist_pages.get_mut(&id) {
                    page.show_all_top = !page.show_all_top;
                }
            }
            Action::Reload(page) => self.reload(page),
            Action::SignIn => {
                // The Client ID typed on the sign-in screen is kept for the
                // next sign-in, as Settings keeps it.
                self.save_settings();
                self.request_proxy(true);
            }
            Action::ApplyProxy => self.request_proxy(false),
            Action::ProxyEdited => self.proxy.form_edited = true,
            Action::CancelSignIn => {
                self.backend.send(Command::CancelSignIn);
                self.sign_in_url = None;
                self.auth = AuthStatus::SignedOut;
            }
            Action::ConfigurePersonalWebApp => {
                self.save_settings();
                self.backend.send(Command::ConfigurePersonalWebApp(
                    self.settings.web_client_id.clone(),
                ));
            }
            Action::SignOut => {
                self.cancel_playlist_link();
                self.cancel_soundcloud_playlist_adds();
                if self.hybrid_owned() {
                    self.hybrid_pause_for_signout();
                }
                self.backend.send(Command::SignOut);
                self.show_friends_panel = false;
                self.history = vec![Page::Home];
                self.history_index = 0;
            }
            Action::ToggleSidebar => {
                self.settings.sidebar_visible = !self.settings.sidebar_visible;
                self.settings_dirty = true;
            }
            Action::ToggleQueuePanel => {
                self.show_queue_panel = !self.show_queue_panel;
                if self.show_queue_panel {
                    self.show_lyrics_panel = false;
                    self.show_friends_panel = false;
                    self.refresh_queue(true);
                }
            }
            Action::ToggleLyricsPanel => {
                self.leave_lyrics_fullscreen(ctx);
                self.show_lyrics_panel = !self.show_lyrics_panel;
                if self.show_lyrics_panel {
                    self.show_queue_panel = false;
                    self.show_friends_panel = false;
                    self.lyrics.following = true;
                    self.request_lyrics();
                }
            }
            Action::RequestLyrics => self.request_lyrics(),
            Action::ToggleFriendsPanel => {
                self.show_friends_panel = !self.show_friends_panel;
                if self.show_friends_panel {
                    self.show_queue_panel = false;
                    self.show_lyrics_panel = false;
                    self.refresh_friends();
                    self.actions
                        .push(Action::Friends(crate::friends::Action::Open));
                }
            }
            Action::SetLyricsFullscreen(fullscreen) => {
                if fullscreen && self.lyrics.fullscreen.is_none() {
                    self.lyrics.fullscreen =
                        Some(self.lyrics.fullscreen_restoring.take().unwrap_or_else(|| {
                            ctx.input(|input| input.viewport().fullscreen.unwrap_or(false))
                        }));
                    #[cfg(windows)]
                    {
                        // Winit's undecorated maximized Windows client area is
                        // constrained to the work area, even in fullscreen.
                        // Clear maximization before entering, then restore it
                        // together with the original window mode on exit.
                        self.lyrics.restore_maximized |= self.lyrics.fullscreen == Some(false)
                            && ctx.input(|input| input.viewport().maximized.unwrap_or(false));
                        if self.lyrics.restore_maximized {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
                        }
                    }
                    self.lyrics.fullscreen_seen = false;
                    // The queue flag is preserved: an open side panel becomes
                    // the fullscreen queue column instead of vanishing. The
                    // lyrics panel yields, so normal mode never shows both.
                    if !self.show_queue_panel {
                        self.show_lyrics_panel = true;
                    }
                    self.show_friends_panel = false;
                    self.lyrics.following = true;
                    self.lyrics.line_shown = None;
                    self.request_lyrics();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
                } else if !fullscreen {
                    self.leave_lyrics_fullscreen(ctx);
                }
            }
            Action::LyricsLineShown(line) => {
                // Escape or navigation may already have left the view earlier
                // in this frame. The returning panel still needs to reposition.
                if self.lyrics.fullscreen.is_some() {
                    self.lyrics.line_shown = Some(line);
                }
            }
            Action::FollowLyrics => {
                self.lyrics.following = true;
                self.lyrics.line_shown = None;
            }
            Action::PauseLyricsFollow => self.lyrics.following = false,
            Action::RetryLyrics => {
                self.clear_lyrics();
                self.request_lyrics();
            }
            Action::RequestCredits(uri) => {
                if let Some(request) = self.credits.begin(&uri) {
                    if self.offline {
                        self.credits.finish(
                            &uri,
                            request,
                            Err("Credits are unavailable offline.".into()),
                        );
                    } else {
                        self.backend.send(Command::Credits { uri, request });
                    }
                }
            }
            Action::CancelCredits(uri) => {
                if let Some(request) = self.credits.cancel(&uri) {
                    self.backend.send(Command::CancelCredits { uri, request });
                }
            }
            Action::RequestBpmKey(uri) => self.request_bpm_key(uri),
            Action::CancelBpmKey(uri) => {
                if let Some(request) = self.bpm_key.cancel(&uri) {
                    self.backend.send(Command::CancelBpmKey { request });
                }
            }
            Action::ToggleDevicesPopup => {
                self.show_devices = !self.show_devices;
                if self.show_devices {
                    self.refresh_devices();
                    // Receivers waiting on the network are invisible to the
                    // Web API, so look for them ourselves.
                    self.backend.send(Command::DiscoverReceivers);
                }
            }
            Action::CheckForUpdates => self.check_for_updates(true),
            Action::ShowUpdate => {
                self.updates.show = true;
                if self.updates.support.is_none() {
                    self.backend.send(Command::InspectUpdate);
                }
            }
            Action::DownloadUpdate => {
                if matches!(
                    self.updates.download,
                    crate::updates::DownloadState::Idle | crate::updates::DownloadState::Failed(_)
                ) && let Some(release) = self.updates.release.clone()
                {
                    self.updates.download = crate::updates::DownloadState::Downloading {
                        received: 0,
                        total: 0,
                    };
                    self.backend.send(Command::DownloadUpdate {
                        release,
                        source: self.updates.source.clone(),
                    });
                }
            }
            Action::InstallUpdate => {
                if matches!(
                    self.updates.download,
                    crate::updates::DownloadState::Ready(_)
                ) && let crate::updates::DownloadState::Ready(prepared) = std::mem::replace(
                    &mut self.updates.download,
                    crate::updates::DownloadState::Installing,
                ) {
                    self.backend.send(Command::InstallUpdate {
                        prepared,
                        arguments: self.updates.restart_arguments.clone(),
                    });
                }
            }
            Action::SetLibraryByYou(by_you) => {
                self.settings.library_by_you = by_you;
                self.mark_settings_dirty();
            }
            Action::SetLibrarySort { shelf, sort } => {
                if sort.supports(shelf) {
                    self.settings.library_sort.insert(shelf, sort);
                    match shelf {
                        crate::settings::LibraryShelf::Albums => self.library.albums.error = None,
                        crate::settings::LibraryShelf::Artists => self.library.artists.error = None,
                        crate::settings::LibraryShelf::Podcasts => self.library.shows.error = None,
                        crate::settings::LibraryShelf::Playlists => {}
                    }
                    self.mark_settings_dirty();
                }
            }
            Action::SetLibraryGrid(grid) => {
                self.settings.sidebar_grid = grid;
                self.mark_settings_dirty();
            }
            Action::ToggleLibraryFolder(id) => {
                if self.collapsed_folders.contains(&id) {
                    self.collapsed_folders.retain(|held| held != &id);
                } else {
                    self.collapsed_folders.push(id);
                }
                self.session_dirty = true;
            }
            Action::ArrangeLibrary {
                pinned,
                playlist_order,
            } => {
                self.settings.liked_songs_pinned = pinned
                    .iter()
                    .any(|key| key == crate::settings::LIKED_SONGS_KEY);
                self.settings.pinned_contexts = pinned;
                if let Some(order) = playlist_order {
                    // Spotify doesn't let apps change the playlist order it
                    // keeps, so a drag in that order starts a local one.
                    if crate::ui::sidebar::selected_sort(
                        self,
                        crate::settings::LibraryShelf::Playlists,
                    ) == crate::settings::LibrarySort::Spotify
                    {
                        self.toast(gettext(
                            self.locale,
                            "Spotify doesn't let apps reorder your playlists, so this order is saved on this computer",
                        ));
                    }
                    self.settings.sidebar_order = order;
                    self.settings.library_sort.insert(
                        crate::settings::LibraryShelf::Playlists,
                        crate::settings::LibrarySort::Local,
                    );
                }
                self.settings
                    .sidebar_order
                    .retain(|key| !self.settings.pinned_contexts.contains(key));
                self.mark_settings_dirty();
            }
            Action::SetTheme(choice) => {
                self.settings.theme = choice;
                self.settings.custom_theme = None;
                self.settings.custom_theme_cache = None;
                self.mark_settings_dirty();
                ctx.set_theme(self.theme_preference());
                self.apply_theme(ctx);
            }
            Action::SetLanguage(choice) => {
                self.settings.language = choice;
                self.locale = choice.resolve();
                self.mark_settings_dirty();
                ctx.request_repaint();
            }
            Action::SetCustomTheme(filename) => {
                if let Some(theme) = self.custom_themes.find(&filename) {
                    self.settings.custom_theme_cache = Some(theme.clone());
                    self.settings.custom_theme = Some(filename);
                    self.mark_settings_dirty();
                    ctx.set_theme(self.theme_preference());
                    self.apply_theme(ctx);
                }
            }
            Action::SetPairTheme(base, filename) => {
                // A file that is no longer listed changes nothing.
                let listed = filename
                    .as_deref()
                    .map(|filename| self.custom_themes.find(filename));
                if listed.is_none_or(|theme| theme.is_some())
                    && self.settings.theme_pair.set(base, listed.flatten())
                {
                    self.mark_settings_dirty();
                    self.apply_theme(ctx);
                }
            }
            Action::ReloadThemes => {
                let waker = Waker::default();
                waker.attach(ctx);
                self.load_custom_themes(&waker);
            }
            Action::OpenThemesFolder => {
                self.backend.send(Command::OpenThemesFolder);
            }
            Action::Setting(change) => self.apply_setting(change, ctx),
            Action::SettingsChanged => {
                self.settings_dirty = true;
                // The beat reading reads its waiting time from the shared
                // collector, so a change applies without an engine restart.
                self.beats
                    .set_threshold(self.settings.beat_key_after_secs.map(u32::from));
                ctx.set_theme(self.theme_preference());
            }
            Action::SetStartWithComputer(start) => {
                self.autostart_wanted = Some(start);
                if !self.autostart_busy {
                    self.send_autostart(crate::backend::AutostartRequest::Set(start));
                }
            }
            Action::ListOutputDevices => {
                // An earlier list stays on screen until the new one arrives.
                if !self.output_devices.is_loading() {
                    if self.output_devices.get().is_none() {
                        self.output_devices = Loadable::Loading;
                    }
                    self.backend.send(Command::ListOutputDevices);
                }
            }
            Action::SetAudioDevice(device) => {
                if self.settings.audio_device != device {
                    self.settings.audio_device = device;
                    self.mark_settings_dirty();
                    // The output is chosen when local playback starts, so
                    // it restarts on the new one, keeping its place.
                    self.apply(Action::RestartEngine, ctx);
                }
            }
            Action::SetSoloist(enabled) => {
                if enabled && self.hybrid_owned() {
                    self.toast("Start a Spotify-only playlist before enabling Soloist. Mixed playlists use the built-in player.");
                    return;
                }
                self.settings.soloist_enabled = enabled;
                self.mark_settings_dirty();
                self.soloist_select = enabled;
                self.soloist_changing_output = false;
                self.soloist_resume_play = false;
                self.soloist_update = None;
                let key = if enabled {
                    self.soloist_key.trim().to_owned()
                } else {
                    std::mem::take(&mut self.soloist_key)
                };
                self.soloist_status = if enabled {
                    crate::soloist::Status::Starting
                } else {
                    crate::soloist::Status::Off
                };
                if !enabled {
                    self.clear_soloist_target();
                }
                self.backend
                    .send(Command::SoloistVolume(self.settings.soloist_volume));
                self.backend.send(Command::Soloist {
                    enabled,
                    key: (!key.trim().is_empty()).then_some(key),
                });
            }
            Action::RetrySoloist => self.apply(Action::SetSoloist(true), ctx),
            Action::RestartEngine => {
                self.save_settings();
                let config = engine_config(
                    &self.dirs,
                    &self.settings,
                    self.proxy.applied.clone(),
                    std::sync::Arc::clone(&self.winamp.tap),
                    std::sync::Arc::clone(&self.beats),
                    std::sync::Arc::clone(&self.winamp.eq),
                );
                self.backend.send(Command::RestartEngine(config));
                if self.local_ready {
                    self.toast(gettext(self.locale, "Restarting local playback"));
                }
            }
            Action::ShowWindow => {
                if self.window_hidden {
                    // No window exists; the outer loop creates one.
                    self.wants_show = true;
                } else if fastframe_shell::window::raise_on_compositor() {
                    // Wayland drops a window's own request for focus; niri
                    // focuses it on request, switching to its workspace.
                } else {
                    // A minimized window has to be restored before it can be
                    // focused: Focus alone leaves it in the Dock, and the
                    // platform draws no frames while it is down there, so
                    // nothing arrives to ask a second time.
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            }
            Action::HideWindow => {
                if self
                    .tray
                    .as_ref()
                    .is_some_and(fastframe_tray::Tray::is_shown)
                {
                    self.hide_intent = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Action::EnablePlayback => {
                let free = self
                    .user
                    .as_ref()
                    .and_then(|user| user.product.as_deref())
                    .is_some_and(|product| product != "premium");
                if free {
                    self.toast_error(gettext(self.locale, "Local playback needs Spotify Premium"));
                } else if !self.local_ready
                    && !matches!(
                        self.local_playback,
                        LocalPlayback::Authorizing
                            | LocalPlayback::Connecting
                            | LocalPlayback::WaitingForNetwork
                    )
                {
                    self.settings.playback_authorized = true;
                    self.settings_dirty = true;
                    // The backend tries a saved grant first; the browser
                    // toast follows `LocalPlayback::Authorizing` (#818).
                    self.backend.send(Command::AuthorizePlayback);
                }
            }
            Action::SetPrereleaseSaved { uri, saved } => {
                if self.local_ready {
                    for page in self.album_pages.values_mut() {
                        if let Some(data) = &mut page.prerelease
                            && data.uri == uri
                            && data.saved.is_some()
                            && !data.saving
                        {
                            data.saved = Some(saved);
                            data.saving = true;
                            data.save_error = None;
                            self.backend.send(Command::SetPrereleaseSaved {
                                uri: data.album.uri.clone(),
                                saved,
                                generation: page.generation,
                            });
                            break;
                        }
                    }
                }
            }
            Action::SetUpcomingSaved { album_uri, saved } => {
                let target = self.artist_pages.values().any(|page| {
                    page.upcoming.get().is_some_and(|releases| {
                        releases
                            .iter()
                            .any(|release| can_presave(release, &album_uri))
                    })
                });
                if self.local_ready && target {
                    self.load_generation = self.load_generation.wrapping_add(1);
                    let generation = self.load_generation;
                    for page in self.artist_pages.values_mut() {
                        let Some(releases) = page.upcoming.get_mut() else {
                            continue;
                        };
                        if let Some(release) = releases
                            .iter_mut()
                            .find(|release| can_presave(release, &album_uri))
                        {
                            release.saved = Some(saved);
                            release.saving = true;
                            release.save_error = None;
                            release.save_request = Some(generation);
                            break;
                        }
                    }
                    self.backend.send(Command::SetPrereleaseSaved {
                        uri: album_uri,
                        saved,
                        generation,
                    });
                }
            }
            Action::OpenUrl(url) => {
                // Open links off the UI thread with the platform-specific
                // launcher used elsewhere in the app.
                std::thread::spawn(move || {
                    if crate::opener::open(&url).is_err() {
                        // A shared link may be an unlisted video or carry a
                        // private SoundCloud secret. Keep it out of logs.
                        log::warn!("unable to open external link");
                    }
                });
            }
            Action::ClearPlayHistory => {
                self.plays.clear();
                self.stats_cleared();
                self.plays.save(&self.files, &self.dirs.history_file());
                self.rebuild_recents();
                self.toast(gettext(self.locale, "Play history cleared"));
            }
            // Deleting the files waits for the disk, so the backend does it
            // and answers with `Event::ArtCacheCleared`.
            Action::ClearArtCache => self.backend.send(Command::ClearArtCache),
            Action::ToggleWinampWindow => {
                // One window at a time: this one closes and the loop in
                // `main` opens the other kind where each was last.
                if !self.settings.winamp_window && self.settings.random_skin {
                    self.winamp.refresh_choices(&self.dirs.skins_dir());
                    let candidates: Vec<Option<String>> = std::iter::once(None)
                        .chain(
                            self.winamp
                                .choices
                                .iter()
                                .map(|choice| Some(choice.name.clone())),
                        )
                        .collect();
                    self.settings.skin = crate::winamp::pick_another(
                        &candidates,
                        &self.settings.skin,
                        &mut rand::rng(),
                    );
                }
                self.settings.winamp_window = !self.settings.winamp_window;
                self.settings_dirty = true;
                self.switch_intent = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Action::SetSkin(name) => {
                self.settings.skin = name;
                self.settings.random_skin = false;
                self.settings_dirty = true;
            }
            Action::SetRandomSkin(random) => {
                self.settings.random_skin = random;
                self.settings_dirty = true;
            }
            Action::InstallSkin(path) => {
                self.winamp.install(path, &self.dirs.skins_dir(), ctx);
            }
            Action::SetSkinScale(scale) => {
                self.settings.skin_scale = Some(scale);
                self.settings_dirty = true;
            }
            Action::ToggleWinampOnTop => {
                if self.window_level_supported {
                    self.settings.winamp_on_top = !self.settings.winamp_on_top;
                    self.settings_dirty = true;
                    self.push_winamp_level(ctx);
                }
            }
            Action::SetCustomTitlebar(custom) => {
                if self.settings.custom_titlebar != custom {
                    self.settings.custom_titlebar = custom;
                    fastframe_titlebar::set_enabled(custom);
                    self.mark_settings_dirty();
                    if !self.settings.winamp_window {
                        // Decorations are fixed at creation. Replace only the
                        // native window, keeping the page and playback.
                        self.switch_intent = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
            Action::SetWinampTaskbar(visible) => {
                if self.settings.winamp_show_taskbar != visible {
                    self.settings.winamp_show_taskbar = visible;
                    self.mark_settings_dirty();
                    if self.settings.winamp_window {
                        // This window attribute is fixed at creation. Keep
                        // the visible mini player, its position, and playback
                        // while replacing only its native window.
                        self.switch_intent = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
            Action::ToggleWinampPlaylist => {
                self.settings.playlist_open = !self.settings.playlist_open;
                self.settings_dirty = true;
                if self.settings.playlist_open {
                    self.refresh_queue(false);
                }
            }
            Action::SetPlaylistHeight(height) => {
                self.settings.playlist_height = height.clamp(
                    crate::skin::layout::PLAYLIST_MIN_HEIGHT,
                    crate::skin::layout::PLAYLIST_MAX_HEIGHT,
                );
                self.settings_dirty = true;
            }
            Action::ToggleWinampEq => {
                self.settings.eq_open = !self.settings.eq_open;
                self.settings_dirty = true;
            }
            Action::ToggleEq => {
                self.settings.eq_on = !self.settings.eq_on;
                self.push_eq();
            }
            Action::SetEqBand(band, gain_db) => {
                if let Some(slot) = self.settings.eq_bands_db.get_mut(band) {
                    *slot = gain_db.clamp(-crate::eq::RANGE_DB, crate::eq::RANGE_DB);
                    self.push_eq();
                }
            }
            Action::SetEqPreamp(gain_db) => {
                self.settings.eq_preamp_db =
                    gain_db.clamp(-crate::eq::RANGE_DB, crate::eq::RANGE_DB);
                self.push_eq();
            }
            Action::ApplyUserEqPreset(name) => {
                if let Some(preset) = self
                    .settings
                    .eq_user_presets
                    .iter()
                    .find(|preset| preset.name == name)
                    .cloned()
                {
                    // A preset edited by hand in settings.json stays within
                    // what the equalizer can do.
                    let range = -crate::eq::RANGE_DB..=crate::eq::RANGE_DB;
                    self.settings.eq_preamp_db =
                        preset.preamp_db.clamp(*range.start(), *range.end());
                    self.settings.eq_bands_db = preset
                        .bands_db
                        .map(|band| band.clamp(*range.start(), *range.end()));
                    self.settings.eq_on = true;
                    self.push_eq();
                }
            }
            Action::SaveEqPreset(name) => {
                let name = name.trim();
                if !name.is_empty() {
                    let preset = crate::settings::UserEqPreset {
                        name: name.to_string(),
                        preamp_db: self.settings.eq_preamp_db,
                        bands_db: self.settings.eq_bands_db,
                    };
                    match self
                        .settings
                        .eq_user_presets
                        .iter_mut()
                        .find(|saved| saved.name == name)
                    {
                        Some(saved) => *saved = preset,
                        None => self.settings.eq_user_presets.push(preset),
                    }
                    self.mark_settings_dirty();
                }
            }
            Action::DeleteEqPreset(name) => {
                self.settings
                    .eq_user_presets
                    .retain(|preset| preset.name != name);
                self.mark_settings_dirty();
            }
            Action::ApplyEqPreset(index) => {
                if let Some(preset) = crate::eq::PRESETS.get(index) {
                    self.settings.eq_bands_db = preset.bands_db;
                    self.settings.eq_on = true;
                    self.push_eq();
                }
            }
            Action::SetBalance(balance) => {
                self.settings.balance = balance.clamp(-1.0, 1.0);
                self.push_eq();
            }
            Action::ToggleMono => {
                self.settings.mono = !self.settings.mono;
                self.push_eq();
            }
            Action::ToggleWinampShade => {
                self.settings.winamp_shaded = !self.settings.winamp_shaded;
                self.settings_dirty = true;
            }
            Action::ToggleWinampPlaylistShade => {
                self.settings.playlist_shaded = !self.settings.playlist_shaded;
                self.settings_dirty = true;
            }
            Action::ToggleWinampEqShade => {
                self.settings.eq_shaded = !self.settings.eq_shaded;
                self.settings_dirty = true;
            }
            // The same request the window's own close button makes, so the
            // close-to-tray setting decides what follows.
            Action::CloseWindow => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Action::CyclePlayerBarVis => {
                self.settings.player_bar_vis = self.settings.player_bar_vis.next();
                self.settings_dirty = true;
            }
            Action::CycleVisualiser => {
                self.settings.vis = self.settings.vis.next();
                self.settings_dirty = true;
                self.winamp.analyser.reset();
            }
            Action::SetVisualiser(mode) => {
                if self.settings.vis != mode {
                    self.settings.vis = mode;
                    self.settings_dirty = true;
                    self.winamp.analyser.reset();
                }
            }
            Action::OpenSkinsFolder => self.open_folder(self.dirs.skins_dir()),
            Action::ChooseLocalFilesFolder => self.backend.choose_local_files_folder(),
            Action::ChooseDownloadFolder => self.backend.choose_download_folder(),
            Action::ForgetLocalFilesFolder => self.set_local_files_folder(None),
            Action::OpenLocalFilesFolder => {
                if let Some(folder) = self.settings.local_files_folder() {
                    self.open_folder(folder);
                }
            }
            Action::Quit => {
                self.quit_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// The details the edit dialog actually changed, compared with the
    /// playlist it was opened from. Spotify rejects an empty description
    /// with "Attribute description is empty", so clearing one sends nothing
    /// for it rather than failing the rename saved alongside. The dialog
    /// shows the description without its HTML, so an untouched one is not
    /// sent back stripped either.
    fn changed_playlist_details(
        &self,
        id: &str,
        name: String,
        description: String,
        public: Option<bool>,
    ) -> PlaylistDetailChanges {
        let original = self
            .playlist_pages
            .get(id)
            .and_then(|page| page.playlist.get())
            .or_else(|| {
                self.library
                    .playlists
                    .get()
                    .and_then(|playlists| playlists.iter().find(|playlist| playlist.id == id))
            });
        let original_description = original
            .and_then(|playlist| playlist.description.as_deref())
            .map(util::strip_html)
            .unwrap_or_default();
        let cleared = description.is_empty();
        PlaylistDetailChanges {
            name: original
                .is_none_or(|playlist| playlist.name != name)
                .then_some(name),
            kept_description: cleared && !original_description.is_empty(),
            description: (!cleared && description != original_description).then_some(description),
            public: public
                .filter(|public| original.is_none_or(|playlist| playlist.public != Some(*public))),
        }
    }

    pub fn toast(&mut self, message: impl Into<String>) {
        self.toasts.push(Toast {
            message: message.into(),
            kind: ToastKind::Info,
            created: Instant::now(),
            action: None,
        });
        self.toasts.truncate(4);
    }

    /// Reads the group: the saved identity and feed the first time, the
    /// newest shares after that.
    fn open_group_feed(&mut self) {
        let action = if self.friends_feed.restored {
            crate::friends::Action::Refresh
        } else {
            crate::friends::Action::Open
        };
        self.actions.push(Action::Friends(action));
    }

    /// A toast with one follow-up button, like Show in folder.
    pub fn toast_with(
        &mut self,
        message: impl Into<String>,
        label: impl Into<String>,
        action: Action,
    ) {
        self.toasts.push(Toast {
            message: message.into(),
            kind: ToastKind::Info,
            created: Instant::now(),
            action: Some((label.into(), action)),
        });
        let excess = self.toasts.len().saturating_sub(4);
        drop(self.toasts.drain(..excess));
    }

    pub fn toast_error(&mut self, message: impl Into<String>) {
        let message = message.into();
        log::warn!("{message}");
        self.toasts.push(Toast {
            message,
            kind: ToastKind::Error,
            created: Instant::now(),
            action: None,
        });
    }

    pub fn report_update_failure(&mut self, error: String) {
        self.toast_error(error);
    }

    fn check_for_updates(&mut self, manual: bool) {
        if self.updates.checking
            || (self.offline && crate::updates::is_remote(&self.updates.source))
            || !matches!(
                self.updates.download,
                crate::updates::DownloadState::Idle | crate::updates::DownloadState::Failed(_)
            )
        {
            return;
        }
        self.updates.checking = true;
        self.updates.last_check = Some(Instant::now());
        self.backend.send(Command::CheckForUpdates {
            manual,
            source: self.updates.source.clone(),
        });
    }

    /// Selected row indices for `page`.
    pub fn picked_rows(&self, page: &Page) -> Option<&std::collections::BTreeSet<usize>> {
        self.selection
            .as_ref()
            .filter(|(owner, _, _)| owner == page)
            .map(|(_, _, selection)| &selection.rows)
            .filter(|rows| !rows.is_empty())
    }

    /// Clears selection when the page's rows or order change.
    pub fn keep_picked_rows_for(&mut self, page: &Page, view: &str) {
        let stale = self
            .selection
            .as_ref()
            .is_some_and(|(owner, seen, _)| owner == page && seen != view);
        if stale {
            self.selection = None;
        }
    }

    /// Applies a single, toggle, or range row selection.
    ///
    /// `len` bounds ranges if rows changed after the anchor was set.
    pub fn pick_row(&mut self, page: &Page, view: &str, row: usize, pick: RowPick, len: usize) {
        let mut selection = match self.selection.take() {
            Some((owner, seen, selection)) if owner == *page && seen == view => selection,
            _ => RowSelection::default(),
        };
        match pick {
            RowPick::Only => {
                // Clicking the sole selected row clears the selection.
                let only_this = selection.rows.len() == 1 && selection.rows.contains(&row);
                selection.rows.clear();
                if only_this {
                    selection.anchor = None;
                } else {
                    selection.rows.insert(row);
                    selection.anchor = Some(row);
                }
            }
            RowPick::Toggle => {
                if !selection.rows.remove(&row) {
                    selection.rows.insert(row);
                }
                selection.anchor = Some(row);
            }
            RowPick::Range => {
                // Without an anchor, shift-click selects only this row.
                let anchor = selection.anchor.unwrap_or(row);
                let (from, to) = if anchor <= row {
                    (anchor, row)
                } else {
                    (row, anchor)
                };
                selection.rows.clear();
                selection.rows.extend((from..=to).filter(|row| *row < len));
                selection.anchor = Some(anchor);
            }
        }
        if selection.rows.is_empty() {
            self.selection = None;
        } else {
            self.selection = Some((page.clone(), view.to_string(), selection));
        }
    }

    /// Picks exactly `rows` of the page's list as it looks in `view`: every
    /// song it shows, for Select all.
    pub fn pick_rows(&mut self, page: &Page, view: &str, rows: std::collections::BTreeSet<usize>) {
        let Some(&first) = rows.first() else {
            self.selection = None;
            return;
        };
        self.selection = Some((
            page.clone(),
            view.to_string(),
            RowSelection {
                rows,
                anchor: Some(first),
            },
        ));
    }

    /// Clears the current row selection.
    pub fn clear_picked_rows(&mut self) {
        self.selection = None;
    }

    /// Whether songs may be added to `playlist` from here: the account
    /// owns it, Spotify flags it collaborative, or the rootlist says the
    /// account was invited to it.
    pub fn can_edit_playlist(&self, playlist: &Playlist) -> bool {
        let owned = self.user_id().is_some_and(|user| playlist.owned_by(user));
        owned || playlist.collaborative || self.editable_by_grant.contains(&playlist.uri)
    }

    /// The playing playlist as a row context, when the now-playing track
    /// comes from a playlist the account may edit. The player bar menu
    /// uses this so removal matches a row's URI-based entry; moves need
    /// a row index and stay in the playlist view.
    pub fn editable_context_playlist(&self) -> Option<RowContext> {
        let uri = self.playing_context_uri()?;
        if !uri.starts_with("spotify:playlist:") {
            return None;
        }
        let id = util::uri_id(&uri)?.to_string();
        let playlist = self
            .library_entry(&id)
            .or_else(|| self.playlist_pages.get(&id)?.playlist.get())?;
        if !self.can_edit_playlist(playlist) {
            return None;
        }
        Some(RowContext::Context {
            uri,
            editable_playlist: Some((id, playlist.snapshot_id.clone())),
        })
    }

    /// The library's playlists that take songs, as id and name pairs.
    pub fn editable_playlists(&self) -> Vec<(String, String)> {
        let mut destinations: Vec<_> = self
            .mixed_playlists
            .playlists
            .iter()
            .map(|playlist| {
                (
                    playlist.uri(),
                    format!("{} ({})", playlist.name, gettext(self.locale, "Mixed")),
                )
            })
            .collect();
        if self.user_id().is_none() {
            return destinations;
        }
        let spotify: Vec<_> = self
            .library
            .playlists
            .get()
            .map(|playlists| {
                playlists
                    .iter()
                    .filter(|playlist| self.can_edit_playlist(playlist))
                    .map(|playlist| (playlist.id.clone(), playlist.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        destinations.extend(spotify);
        destinations
    }
}

impl App {
    /// Runs background work with or without a main window.
    pub fn background_frame(&mut self, ctx: &egui::Context) {
        if self.autoscroll.cancel_if_unfocused(ctx) {
            self.scrolling.stop();
        }
        self.handle_control_commands();
        self.handle_events();
        self.forget_cleared_images(ctx);
        // Listening together keeps going with the window hidden.
        let looking = matches!(self.page(), Page::Group)
            && self.budget != crate::power::Budget::Background
            && !ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        self.live_tick(ctx, looking);
        self.discord_tick(false);
        self.stats_tick(looking);
        if let Some(url) = self.group_pick_art.take() {
            self.backend.art().prefetch(ctx, &url);
        }
        // Group members' messy upload titles go to be read in batches.
        if self.friends_feed.profile.is_some()
            && !self.offline
            && self
                .last_retitle
                .is_none_or(|at| at.elapsed() > Duration::from_secs(15))
            && crate::retitle::has_pending()
        {
            self.last_retitle = Some(Instant::now());
            self.backend.send(Command::Retitle);
        }
        self.open_pending_link();
        self.start_pending_playlist_link();
        self.handle_media_commands();
        self.sync_power(ctx);
        self.sync_motion(ctx);
        self.handle_tray();
        #[cfg(target_os = "macos")]
        self.handle_dock_menu();
        #[cfg(target_os = "macos")]
        self.handle_notch_commands();
        self.tick(ctx);
        self.note_listening();
        self.arm_beats();
        // MilkDrop runs in a child process and can outlive the main window.
        // Poll it before applying actions because its keys produce actions.
        self.apply_actions_and_offer_edge(ctx);
        self.sync_media_controls(ctx);
        self.sync_window_title(ctx);
        self.remember_geometry(ctx);
        #[cfg(target_os = "macos")]
        self.sync_notch_widget(ctx);
        #[cfg(target_os = "macos")]
        self.sync_dock_icon(ctx);
        let close_requested = ctx.input(|input| input.viewport().close_requested());
        self.note_close_request(close_requested, self.hides_to_tray());
        self.schedule_next_pass(ctx);
    }

    /// Closing the window keeps the process running in the tray when the
    /// tray is shown and the setting asks for it.
    ///
    /// This runs with the logic, not the drawing: eframe runs only the logic
    /// of a minimised window, and a close decided while drawing let closing a
    /// minimised window quit the app instead.
    fn note_close_request(&mut self, close_requested: bool, hides_to_tray: bool) {
        if close_requested && !self.quit_requested && !self.switch_intent && hides_to_tray {
            self.hide_intent = true;
        }
    }

    /// Follows the open window's size, position and maximized state, so the
    /// next window of its kind opens as it was left. Not while one window
    /// switches to the other, whose closing frames describe the window going
    /// away, nor while fullscreen lyrics own the main window.
    fn remember_geometry(&mut self, ctx: &egui::Context) {
        if self.window_hidden || self.switch_intent {
            return;
        }
        if self.settings.winamp_window {
            self.winamp.geometry.remember(ctx);
        } else if self.lyrics.fullscreen.is_none() && self.lyrics.fullscreen_restoring.is_none() {
            self.window_geometry.remember(ctx);
        }
    }

    /// Whether the system reports the connection as metered or charged by
    /// use, so automatic downloads wait.
    fn metered(&self) -> bool {
        self.power.conditions().metered
    }

    /// Whether automatic downloads wait: on a metered connection, or while
    /// the system reports no way to the internet, where a download would
    /// only fail and stop the next automatic one. That report counts only
    /// where the app follows it (macOS): Windows's hint can say there is no
    /// internet where Spotify and GitHub still answer.
    fn downloads_wait(&self) -> bool {
        let conditions = self.power.conditions();
        conditions.metered || (self.follows_reachability && !conditions.online)
    }

    /// Takes an automatic update step now, or holds it until the connection
    /// is neither metered nor down.
    fn take_update_step(&mut self, step: HeldUpdate) {
        if self.downloads_wait() {
            self.updates.held = Some(step);
            return;
        }
        match step {
            HeldUpdate::Inspect => self.backend.send(Command::InspectUpdate),
            HeldUpdate::Download => self.actions.push(Action::DownloadUpdate),
        }
    }

    /// Follows the desktop's wish for less motion, which egui's easing and
    /// the interface's own animations then honour.
    fn sync_motion(&mut self, ctx: &egui::Context) {
        self.motion.set_always(self.settings.reduce_motion);
        if self.motion.refresh(Instant::now()) {
            log::debug!("reduce motion: {}", self.motion.reduced());
            crate::motion::apply(ctx, self.motion.reduced());
        }
    }

    /// Follows the system's power and session state: works out the budget
    /// for drawing and polling, tells the backend whether the internet can
    /// be reached, keeps local playback out of App Nap, and answers what the
    /// system is about to do.
    fn sync_power(&mut self, ctx: &egui::Context) {
        let conditions = self.power.conditions();
        let shown =
            !self.window_hidden && !ctx.input(|input| input.viewport().minimized.unwrap_or(false));
        let focused = ctx.input(|input| input.viewport().focused.unwrap_or(true));
        let budget = crate::power::budget(conditions, shown, focused);
        // The drawing helpers pace their animations from this pass's budget.
        crate::power::note_budget(ctx, budget);
        if budget != self.budget {
            log::debug!("budget: {budget:?}");
            self.budget = budget;
            self.power
                .set_background(budget == crate::power::Budget::Background);
        }
        if self.follows_reachability && conditions.online != self.reachable {
            self.reachable = conditions.online;
            self.backend.network_status(conditions.online);
        }
        if self.hybrid_needs_activity()
            || (!self.hybrid_owned() && crate::power::playback_needs_activity(&self.local))
        {
            self.playback_activity
                .get_or_insert_with(|| crate::power::Activity::begin("Spotify playback"));
            let power = &self.power;
            self.keep_awake
                .get_or_insert_with(|| power.keep_awake("Playing music"));
        } else {
            self.playback_activity = None;
            self.keep_awake = None;
        }
        for event in self.power.events() {
            use crate::power::Event;
            match event {
                Event::Suspending(ack) | Event::EndingSession(ack) => {
                    self.stats_finish_listening();
                    self.save_state();
                    self.plays.save(&self.files, &self.dirs.history_file());
                    // The system may stop for good after this: the writes
                    // reach the disk before it is told to go ahead, within
                    // the time the system is held for.
                    self.files.flush(SUSPEND_FLUSH_TIMEOUT);
                    ack.done();
                }
                Event::Resumed => {}
            }
        }
    }

    /// Asks for the next pass that playback, pending plays and polling need.
    ///
    /// This runs with the logic, not the drawing: eframe skips drawing a
    /// hidden, minimised or occluded window but still runs its logic, so
    /// a hidden window keeps polling and keeps media controls current.
    fn schedule_next_pass(&self, ctx: &egui::Context) {
        if let Some(due) = self.next_pass() {
            ctx.request_repaint_after(due);
        }
    }

    /// The soonest that playback, a pending play, polling or the edge's copy
    /// of the library and queue needs the logic to run again, if any does.
    fn next_pass(&self) -> Option<Duration> {
        let playing = self
            .now_playing()
            .is_some_and(|now| now.playing)
            .then_some(Duration::from_millis(250));
        let pending = self
            .any_play_pending()
            .then_some(Duration::from_millis(120));
        let polling = self
            .is_connected()
            .then(|| self.connected_repaint_interval());
        let edge = self.edge_next_pass();
        // While a poll is out, its answer wakes the logic.
        let pushed = self
            .remote_push_due
            .filter(|_| self.is_connected() && !self.offline && !self.remote_poll_pending)
            .map(|due| due.saturating_duration_since(Instant::now()));
        [playing, pending, polling, edge, pushed]
            .into_iter()
            .flatten()
            .min()
    }

    /// How long the headless loop may sleep after this tick: until the next
    /// pass is due, and never longer than `HEADLESS_SLEEP`, which keeps the
    fn headless_wait(&self) -> fastframe_shell::Headless {
        use fastframe_shell::{HEADLESS_TICK, Headless};
        let wait = self
            .next_pass()
            .map_or(HEADLESS_SLEEP, |due| due.min(HEADLESS_SLEEP));
        if wait <= HEADLESS_TICK {
            Headless::Wait
        } else {
            Headless::WaitFor(wait)
        }
    }

    /// Tells the beat reading which track is an instrumental worth hearing:
    /// only SoundCloud and YouTube tracks, which play through Encore's own
    /// engine, and only ones `crate::for_you::reads_as_beat` calls a beat. Spotify
    /// audio, podcasts and ordinary songs are never armed, so the collector
    /// never buffers them at all; see `crate::beat_analysis`.
    ///
    /// The lookup of the playing track is done once per track, not once per
    /// frame; a later play of the same track needs no second arm, because
    /// the collector keeps its armed set by URI.
    fn arm_beats(&mut self) {
        let Some(now) = self.now_playing_live() else {
            return;
        };
        if self.beat_armed.as_deref() == Some(now.uri.as_str()) {
            return;
        }
        if !(crate::soundcloud::is_track_uri(&now.uri) || crate::youtube::is_track_uri(&now.uri)) {
            return;
        }
        self.beat_armed = Some(now.uri.clone());
        if self.beats.known(&now.uri).is_some() {
            return;
        }
        let track = self
            .hybrid_current_item()
            .and_then(|item| match item {
                PlayableItem::Track(mut track) => {
                    track.duration_ms = now.duration_ms;
                    Some(track)
                }
                _ => None,
            })
            .or_else(|| {
                crate::soundcloud::is_track_uri(&now.uri)
                    .then(|| self.soundcloud_track(&now.uri).cloned())
                    .flatten()
            })
            .unwrap_or_else(|| crate::history::played_track(&now));
        if crate::for_you::reads_as_beat(&track) {
            self.beats.arm(&now.uri);
        }
    }

    /// The BPM and key known for a track, for the player bar's quiet label and
    /// a row's BPM and key tool: `Some((140, "C♯m"))`. The key is empty when
    /// the analysis could not name one confidently enough to show.
    ///
    /// A reading asked for from a row wins; then one the passive analyser
    /// heard while the song played. A metadata reading from a title or
    /// description still wins over both where it is shown (`src/beats.rs`).
    pub fn known_bpm_key(&self, uri: &str) -> Option<(u16, String)> {
        let reading = self
            .bpm_key
            .reading(uri)
            .or_else(|| self.beats.known(uri))?;
        Some((
            reading.bpm,
            reading
                .key
                .map(|(key, _)| key.compact())
                .unwrap_or_default(),
        ))
    }

    /// Asks the backend to measure `uri`'s BPM and key, from a downloaded or
    /// local file when there is one and otherwise from its stream. A song
    /// whose audio Encore can never hear, such as a Spotify song with no
    /// downloaded copy, fails at once with the reason.
    ///
    /// A reading the passive analyser already made is kept and shown without
    /// another request.
    fn request_bpm_key(&mut self, uri: String) {
        if self.bpm_key.reading(&uri).is_some() {
            return;
        }
        if let Some(reading) = self.beats.known(&uri) {
            self.bpm_key.remember(&uri, reading);
            self.bpm_key_cache.insert(&uri, reading);
            self.save_bpm_key_cache();
            return;
        }
        let file = self
            .local_file(&uri)
            .map(std::path::Path::to_path_buf)
            .or_else(|| self.downloaded_file(&uri));
        let Some(request) = self.bpm_key.begin(&uri) else {
            return;
        };
        if file.is_none()
            && let Some(reason) = crate::bpm_key::unavailable(&uri)
        {
            self.bpm_key.finish(&uri, request, Err(reason.to_owned()));
            return;
        }
        let link = self.soundcloud_link(&uri);
        self.backend.send(Command::AnalyzeBpmKey {
            uri,
            request,
            file,
            link,
        });
    }

    /// Takes an on-demand reading: shows it on the row and remembers it for
    /// the next launch. A late answer for a replaced or cancelled request is
    /// already dropped by `State`, so it never reaches the cache.
    fn receive_bpm_key(
        &mut self,
        uri: String,
        request: u64,
        result: Result<crate::bpm_key::Reading, String>,
    ) {
        let current = self.bpm_key.request(&uri) == Some(request);
        let reading = result.as_ref().ok().copied();
        self.bpm_key.finish(&uri, request, result);
        if current && let Some(reading) = reading {
            self.bpm_key_cache.insert(&uri, reading);
            self.save_bpm_key_cache();
        }
    }

    /// Hands the encoded cache to the file writer. Encoding happens here,
    /// the disk write on the writer's own thread. A cache that will not
    /// encode is not written at all, so the file that is there keeps what it
    /// holds.
    fn save_bpm_key_cache(&self) {
        let Some(path) = self.bpm_key_cache.path().map(std::path::Path::to_path_buf) else {
            return;
        };
        let Some(bytes) = self.bpm_key_cache.encode() else {
            log::warn!("Could not encode the BPM and key cache; keeping the file already there");
            return;
        };
        self.files
            .write(&path, bytes, fastframe_file::Access::Private);
    }

    /// The file a song downloaded to this session, by its URI or by the link
    /// the helper saved it from.
    fn downloaded_file(&self, uri: &str) -> Option<std::path::PathBuf> {
        self.downloaded_files.get(uri).cloned().or_else(|| {
            let link = self.soundcloud_link(uri)?;
            self.downloaded_files.get(&link).cloned()
        })
    }

    /// Records a track after enough active listening time.
    ///
    /// Paused time and seeking do not count. Each track is recorded once.
    fn note_listening(&mut self) {
        if self.hybrid_owned() && !self.hybrid_audible() {
            if let Some(listening) = &mut self.listening
                && let Some(since) = listening.playing_since.take()
            {
                listening.listened += since.elapsed();
            }
            return;
        }
        let Some(now) = self.now_playing_live() else {
            self.stats_finish_listening();
            self.listening = None;
            return;
        };
        let listening = match &mut self.listening {
            Some(held) if held.uri == now.uri => held,
            _ => {
                self.stats_finish_listening();
                let play = self.stats_play_of(&now);
                self.listening = Some(Listening {
                    uri: now.uri.clone(),
                    listened: std::time::Duration::ZERO,
                    playing_since: now.playing.then(Instant::now),
                    recorded: false,
                    play,
                });
                return;
            }
        };
        match (now.playing, listening.playing_since) {
            // Add the completed interval when playback pauses.
            (false, Some(since)) => {
                listening.listened += since.elapsed();
                listening.playing_since = None;
            }
            (true, None) => listening.playing_since = Some(Instant::now()),
            _ => {}
        }
        if listening.recorded {
            return;
        }
        let listened = listening.listened
            + listening
                .playing_since
                .map(|since| since.elapsed())
                .unwrap_or_default();
        if listened < crate::history::counts_after(now.duration_ms) {
            return;
        }
        listening.recorded = true;
        let track = if self.hybrid_owned() {
            self.hybrid_current_item().and_then(|item| match item {
                PlayableItem::Track(mut track) => {
                    track.duration_ms = now.duration_ms;
                    Some(track)
                }
                _ => None,
            })
        } else {
            None
        }
        .or_else(|| {
            crate::soundcloud::is_uri(&now.uri)
                .then(|| self.soundcloud_track(&now.uri).cloned())
                .flatten()
        })
        .unwrap_or_else(|| crate::history::played_track(&now));
        self.plays.record(track, jiff::Timestamp::now());
        self.plays.save(&self.files, &self.dirs.history_file());
        self.rebuild_recents();
    }

    /// Puts Siphon in the Dock or takes it out, as Settings asks, on a
    /// window's first pass and whenever the setting changes (#837).
    #[cfg(target_os = "macos")]
    fn sync_dock_icon(&mut self, ctx: &egui::Context) {
        let shown = shows_in_dock(self.settings.mac_show_in_dock, self.tray.is_some());
        let applied = self.dock_icon_shown.replace(shown);
        if applied == Some(shown) {
            return;
        }
        // fastframe activates the app again after the switch; asking for
        // the focus too keeps this window the key one when the setting was
        // changed in it.
        if fastframe_dock::set_dock_icon_visible(shown) && applied.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    #[cfg(target_os = "macos")]
    fn sync_notch_widget(&mut self, _ctx: &egui::Context) {
        let is_background = _ctx.input(|i| i.viewport().minimized.unwrap_or(false))
            || self.window_hidden
            || !_ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let enabled = self.settings.mac_notch_widget;
        let active = crate::notch::is_active();
        let now_opt = self.now_playing();

        let track_info = now_opt.map(|now| {
            let art_path = now
                .art_url
                .as_deref()
                .or(now.art_small.as_deref())
                .and_then(|url| self.media_art_file(_ctx, url));
            let artist = now
                .artists
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let saved = self.is_saved(&now.uri).unwrap_or(false);
            let tint = self.now_playing_tint().unwrap_or(self.palette.accent);
            let accent = Some([tint.r(), tint.g(), tint.b()]);
            crate::notch::NotchTrackInfo {
                playing: now.playing,
                title: now.title,
                artist,
                album: now.album_name,
                duration_ms: now.duration_ms,
                position_ms: now.position_ms,
                art_path,
                uri: now.uri,
                saved,
                accent,
                is_episode: now.is_episode,
                is_remote: !now.local,
                shuffle: now.shuffle,
                repeat: now.repeat,
            }
        });
        crate::notch::sync_state(enabled, is_background, track_info.as_ref());
        // Only schedule a fast repaint while the card is actively expanded or
        // animating. Hover and state-change callbacks already call notch::wake()
        // which triggers a repaint via the waker, so idle frames are not needed.
        if enabled && active {
            _ctx.request_repaint_after(std::time::Duration::from_millis(33));
        }
    }

    /// Keeps the current track in the window and taskbar title (#94).
    fn sync_window_title(&mut self, ctx: &egui::Context) {
        let title = match self.now_playing().filter(|now| now.playing) {
            Some(now) if now.subtitle.is_empty() => format!("{} - Encore", now.title),
            Some(now) => format!("{} - {}", now.subtitle, now.title),
            None => "Encore".to_string(),
        };
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }

    pub fn frame_ui(&mut self, ui: &mut egui::Ui) {
        // The native close can take another frame. Settings already describe
        // the replacement window, but drawing it here would resize this one
        // before eframe saves its geometry. attach clears the switch intent
        // only once the replacement exists.
        if self.switch_intent {
            return;
        }
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        self.pixels_per_point = ctx.pixels_per_point();
        self.refresh_frame_now();
        self.apply_theme(ctx);
        let autoscroll_on = crate::autoscroll::enabled(self.settings.middle_click_autoscroll);
        self.autoscroll.begin(ctx, autoscroll_on);
        if self.autoscroll.active() {
            self.scrolling.stop();
            ctx.input_mut(|input| input.smooth_scroll_delta = egui::Vec2::ZERO);
        } else {
            self.scrolling.apply(ctx);
        }
        if self.lyrics.fullscreen_restoring.is_some()
            && self.lyrics.fullscreen_restoring == ctx.input(|input| input.viewport().fullscreen)
            && (!self.lyrics.restore_maximized
                || ctx.input(|input| input.viewport().maximized == Some(true)))
        {
            self.lyrics.fullscreen_restoring = None;
            self.lyrics.restore_maximized = false;
        }
        if self.lyrics.fullscreen.is_some() {
            if ctx.input(|input| input.viewport().fullscreen.unwrap_or(false)) {
                self.lyrics.fullscreen_seen = true;
            } else if self.lyrics.fullscreen_seen {
                self.leave_lyrics_fullscreen(ctx);
            }
        }
        // Switch to the main window when sign-in is required.
        let needs_sign_in = !(self.is_connected() && self.user.is_some())
            && !matches!(self.auth, AuthStatus::Connecting | AuthStatus::Starting)
            && !(self.is_connected() && self.user.is_none());
        if self.settings.winamp_window && needs_sign_in && !self.switch_intent {
            self.actions.push(Action::ToggleWinampWindow);
        }
        if self.settings.winamp_window {
            crate::ui::winamp::show(self, ui);
        } else {
            crate::ui::show(self, ui);
        }
        // A click's change reaches the edge in this pass. The logic pass
        // has usually just looked, so the edge puts the look off; the
        // wake scheduled here keeps it from waiting for the next poll.
        // Frames without actions leave the edge alone, so drawing never
        // keeps the app waking each second.
        if self.actions.is_empty() {
            self.apply_actions(ctx);
        } else {
            self.apply_actions_and_offer_edge(ctx);
            self.schedule_next_pass(ctx);
        }
        let autoscroll = self.autoscroll.finish(
            ctx,
            crate::autoscroll::enabled(self.settings.middle_click_autoscroll),
        );
        if autoscroll.scrolling {
            self.scrolling.stop();
        }
        if autoscroll.stop_following_lyrics {
            self.lyrics.following = false;
        }
        if let Some(offset) = autoscroll.playlist_scroll {
            self.winamp.playlist_scroll = offset;
        }
        self.refresh_frame_now();
        self.sync_media_controls(ctx);

        if !self.toasts.is_empty() {
            ctx.request_repaint_after(TOAST_FRAME);
        }
        // While a song plays, only the progress line and the time move; four
        // passes a second keep them honest. Paused or hidden, nothing here
        // asks for a frame, so the window settles.
        let playing = self.frame_now.as_ref().is_some_and(|now| now.playing);
        if let Some(wait) = crate::power::progress_frame(self.budget, playing) {
            ctx.request_repaint_after(wait);
        }
        self.theme_transition.paint(ctx);
        self.frame_now = None;
    }

    /// How soon the window asks for another frame while signed in.
    ///
    /// API polling already uses 20s during local playback. This only changes
    /// the UI deadline. While a track is playing, the 250ms progress refresh
    /// still wins, so the saving is idle-local frames: 4s -> 20s, 80% fewer
    /// wakeups when paused on this device.
    ///
    /// With nobody able to see the window and nothing playing anywhere, the
    /// poll only keeps a hidden device list fresh, so it runs every 30s.
    ///
    /// Playback polls start from this interval too, but outside a command
    /// window they go out no more often than `REMOTE_POLL_MIN`.
    fn connected_repaint_interval(&self) -> Duration {
        let unseen = self.budget == crate::power::Budget::Background
            && !self.now_playing().is_some_and(|now| now.playing);
        match self.target() {
            Target::Local if self.local.is_active() => REMOTE_POLL_IDLE,
            _ if unseen => REMOTE_POLL_UNSEEN,
            _ => REMOTE_POLL_ACTIVE,
        }
    }

    /// The regular gap between playback polls: never shorter than
    /// `REMOTE_POLL_MIN`, except within `REMOTE_COMMAND_WINDOW` of a command
    /// or a switch to another device.
    fn regular_poll_interval(&self) -> Duration {
        let floor = if self
            .remote_command_at
            .is_some_and(|at| at.elapsed() < REMOTE_COMMAND_WINDOW)
        {
            Duration::ZERO
        } else {
            REMOTE_POLL_MIN
        };
        self.connected_repaint_interval().max(floor)
    }

    /// How long after the last playback poll the next one is due, and
    /// whether that is early for the end of a song on another device.
    fn remote_poll_interval(&self) -> (Duration, bool) {
        let interval = self.regular_poll_interval();
        match self.remote_song_end() {
            Some(end) if end < interval => (end, true),
            _ => (interval, false),
        }
    }

    fn poll_remote_if_due(&mut self) {
        let (interval, song_end) = self.remote_poll_interval();
        let elapsed = self.remote_polled_at.elapsed();
        if self.remote_poll_pending || elapsed < interval {
            return;
        }
        if song_end && elapsed < self.regular_poll_interval() {
            self.remote_end_polled_at = Some(Instant::now());
        }
        self.poll_remote(false);
    }

    /// A second after the song playing on another device should be over,
    /// counted from the last poll. At most one early poll goes out for it
    /// every `REMOTE_POLL_MIN`.
    fn remote_song_end(&self) -> Option<Duration> {
        if matches!(self.target(), Target::Local)
            || self
                .remote_end_polled_at
                .is_some_and(|at| at.elapsed() < REMOTE_POLL_MIN)
        {
            return None;
        }
        let remote = self
            .remote_fresh()
            .filter(|remote| remote.state.is_playing)?;
        let left = remote
            .state
            .item
            .as_ref()?
            .duration_ms()
            .checked_sub(remote.state.progress_ms?)
            .filter(|left| *left > 0)?;
        let due = remote.received_at + Duration::from_millis(left.into()) + Duration::from_secs(1);
        due.checked_duration_since(self.remote_polled_at)
    }

    /// Persist state when a window closes (to the tray or for good).
    pub fn save_state(&mut self) {
        self.save_settings();
        self.save_session();
    }

    /// Write the restorable session: page, recents, resume point, sorts.
    fn save_session(&mut self) {
        self.session_dirty = false;
        self.last_session_save = Instant::now();
        if let Some(now) = self.now_playing() {
            self.resume_context = self.playing_context_uri();
            self.resume_track = Some(now.uri.clone());
            self.resume_position_ms = now.position_ms;
        }
        if !self.offline {
            let session = SessionState {
                hybrid: self.hybrid_snapshot(),
                hybrid_start: self.hybrid_start_snapshot(),
                device_history: self.device_history.clone(),
                last_page: Some(self.page().encode()),
                recent_contexts: self.recent_contexts.clone(),
                last_context: self.resume_context.clone(),
                last_track: self.resume_track.clone(),
                last_position_ms: self.resume_position_ms,
                collapsed_folders: self.collapsed_folders.clone(),
                rootlist: self.rootlist_cache.clone(),
                last_added_queue: if self.resume_queue.is_empty() {
                    self.manual_queue.clone()
                } else {
                    // Never resumed this session; the owed queue carries over.
                    self.resume_queue.clone()
                },
                last_queue_rows: self
                    .queue
                    .get()
                    .map(|queue| queue.queue.iter().take(30).cloned().collect())
                    .unwrap_or_default(),
                shuffle_on: self.shuffle_wanted,
                repeat: self.local_repeat().api_name().into(),
                sorts: self
                    .table_sorts
                    .iter()
                    .map(|(page, sort)| (page.encode(), *sort))
                    .collect(),
                window_size: self.window_geometry.size,
                window_pos: self.window_geometry.position,
                window_maximized: self.window_geometry.maximized,
                queue_open: Some(self.show_queue_panel),
                queue_tab: Some(self.queue_tab.encode().to_string()),
                winamp_pos: self.winamp.geometry.position,
                lyrics_fullscreen_from: self.lyrics.fullscreen.map(|fullscreen| {
                    crate::settings::WindowMode {
                        fullscreen,
                        maximized: self.lyrics.restore_maximized,
                    }
                }),
            };
            if let Some(text) = session.encode() {
                self.files.write(
                    &self.dirs.session_file(),
                    text,
                    fastframe_file::Access::Default,
                );
            }
        }
    }

    /// Waits, for a bounded time, until every handed-over file write is on
    /// the disk. Exit calls it; nothing else should. A timeout is logged.
    pub fn flush_files(&self) -> bool {
        self.files.flush(fastframe_file::FLUSH_TIMEOUT)
    }

    /// Final teardown at real quit.
    pub fn shutdown(&mut self) {
        self.stats_finish_listening();
        self.cancel_soundcloud_playlist_adds();
        self.save_state();
        self.flush_files();
        self.backend.shutdown();
    }
}

impl App {
    fn ensure_liked_songs(&mut self) {
        if self.liked_songs.cache_loading || self.liked_songs.refreshing() {
            return;
        }
        if !self.liked_songs.cache_checked {
            if self.user_id().is_none() {
                return;
            }
            self.load_generation = self.load_generation.wrapping_add(1);
            self.liked_songs.generation = self.load_generation;
            self.liked_songs.cache_loading = true;
            self.library.liked.loading = true;
            self.backend.send(Command::LoadLikedSongsCache {
                generation: self.load_generation,
            });
        } else if !self.liked_songs.fresh(jiff::Timestamp::now().as_second())
            && self.library.liked.error.is_none()
            && self.network_reachable
        {
            self.refresh_liked_songs();
        }
    }

    fn receive_liked_cache(
        &mut self,
        account: &str,
        generation: u64,
        cache: Option<crate::liked::Cache>,
    ) {
        if self.user_id() != Some(account)
            || self.liked_songs.generation != generation
            || self.liked_songs.cache_checked
        {
            return;
        }
        self.liked_songs.cache_loading = false;
        self.liked_songs.cache_checked = true;
        if let Some(cache) = cache.filter(|cache| cache.valid_for(account)) {
            self.liked_songs.restore(cache);
        }
        self.sync_liked_songs();
        for item in &self.library.liked.items {
            let uri = &item.track.uri;
            if !self.saved_writes.contains_key(uri) && self.liked_songs.intent(uri).is_none() {
                self.saved.insert(uri.clone(), true);
                if let Some(key) = item.track.recording_key() {
                    link_recording(
                        &mut self.track_recordings,
                        &mut self.recording_uris,
                        uri.clone(),
                        key.clone(),
                    );
                    self.saved_recordings.insert(key);
                }
            }
        }
        if (!self.liked_songs.fresh(jiff::Timestamp::now().as_second())
            || self.liked_songs.has_confirmed_changes())
            && self.network_reachable
        {
            self.refresh_liked_songs();
        } else if self.table_sorts.contains_key(&Page::LikedSongs) && self.network_reachable {
            self.load_more(Page::LikedSongs);
        }
    }

    fn refresh_liked_songs(&mut self) {
        if !self.liked_songs.cache_checked {
            self.ensure_liked_songs();
            return;
        }
        self.load_generation = self.load_generation.wrapping_add(1);
        self.liked_songs.start_refresh(self.load_generation);
        self.library.liked.loading = true;
        self.load_more(Page::LikedSongs);
    }

    /// Whether Liked Songs at `revision` is a prefix of the rows shown now.
    pub(crate) fn liked_view_extends(&self, revision: u64) -> bool {
        self.liked_songs.view_extends(&self.library.liked, revision)
    }

    fn sync_liked_songs(&mut self) {
        self.liked_songs.sync_view(&mut self.library.liked);
        for (uri, saved) in self.liked_songs.intents() {
            self.set_saved_state(uri, saved);
        }
    }

    fn checkpoint_liked_songs(&mut self, force: bool) {
        if let Some(account) = self.user_id().map(str::to_owned)
            && let Some(cache) = self.liked_songs.checkpoint(account, force)
        {
            self.backend.send(Command::StoreLikedSongsCache(cache));
        }
    }

    fn change_liked_song(&mut self, uri: &str, saved: bool) -> bool {
        let Some(id) = uri.strip_prefix("spotify:track:") else {
            return false;
        };
        self.liked_songs.seed(&self.library.liked);
        let track = self
            .track_cache
            .get(id)
            .cloned()
            .or_else(|| {
                self.library
                    .liked
                    .items
                    .iter()
                    .find(|item| item.track.uri == uri)
                    .map(|item| item.track.clone())
            })
            .or_else(|| {
                self.now_playing_item().and_then(|item| match item {
                    PlayableItem::Track(track) if track.uri == uri => Some(track),
                    _ => None,
                })
            })
            .or_else(|| {
                self.table_rows.values().find_map(|table| {
                    table.items.iter().find_map(|(item, _, _)| match item {
                        PlayableItem::Track(track) if track.uri == uri => Some(track.clone()),
                        _ => None,
                    })
                })
            })
            .or_else(|| {
                self.home
                    .top_tracks
                    .get()
                    .and_then(|tracks| tracks.iter().find(|track| track.uri == uri).cloned())
            })
            .or_else(|| {
                self.search
                    .results
                    .get()
                    .and_then(|results| results.tracks.as_ref())
                    .and_then(|tracks| tracks.items.iter().find(|track| track.uri == uri).cloned())
            });
        let missing = track.is_none();
        let track = track.unwrap_or_else(|| Track {
            uri: uri.to_string(),
            id: Some(id.to_string()),
            name: gettext(self.locale, "Loading…").into_owned(),
            ..Default::default()
        });
        self.liked_songs.change(uri.to_string(), saved, track);
        if saved && missing && self.track_requests.insert(id.to_string()) {
            self.backend.api(ApiRequest::Track { id: id.to_string() });
        }
        true
    }
}

fn same_recording_hint(left: &Track, right: &Track) -> bool {
    left.uri != right.uri
        && !left.name.is_empty()
        && left.name == right.name
        && left.duration_ms > 0
        && left.duration_ms == right.duration_ms
        && !left.artists.is_empty()
        && left.artists.len() == right.artists.len()
        && left
            .artists
            .iter()
            .zip(&right.artists)
            .all(|(left, right)| match (&left.id, &right.id) {
                (Some(left), Some(right)) => left == right,
                _ => left.name == right.name,
            })
}

fn increase_playlist_total(playlist: &mut Playlist, added: u32) {
    if let Some(items) = &mut playlist.items_count {
        items.total = items.total.saturating_add(added);
    } else if let Some(tracks) = &mut playlist.tracks {
        tracks.total = tracks.total.saturating_add(added);
    } else {
        playlist.items_count = Some(TrackCount { total: added });
    }
}

const LOCAL_URI_PREFIX: &str = "spotify:local:";

/// Whether the local engine's own queue takes `uri`: a track, an episode or
/// a local file, which librespot plays from the local files folder.
fn engine_queues(uri: &str) -> bool {
    ["spotify:track:", "spotify:episode:", LOCAL_URI_PREFIX]
        .iter()
        .any(|prefix| uri.starts_with(prefix))
}

/// A `spotify:local:` URI as the player keys it, parsed and written back as
/// librespot does; empty for any other URI.
pub(crate) fn local_file_key(uri: &str) -> String {
    if !uri.starts_with(LOCAL_URI_PREFIX) {
        return String::new();
    }
    librespot_core::SpotifyUri::from_uri(uri)
        .map(|uri| uri.to_uri())
        .unwrap_or_default()
}

/// The most Liked Songs sent to Soloist in place of their context.
const SOLOIST_LIKED_WINDOW: usize = 500;

/// Liked Songs as Soloist can play them (#1464): up to
/// [`SOLOIST_LIKED_WINDOW`] of the loaded `rows` around the chosen song, as a
/// list with no context, starting at that song. The chosen song is the
/// request's offset, by URI or by row; with none, the list starts at the
/// first song. A chosen song that is not loaded yet is sent alone, and with
/// nothing loaded and nothing chosen the request is left as it was.
fn soloist_liked_window(rows: &[&str], request: PlayRequest) -> PlayRequest {
    let chosen = request.offset_uri.clone().or_else(|| {
        request
            .offset_position
            .and_then(|position| rows.get(position as usize))
            .map(|uri| (*uri).to_string())
    });
    let songs: Vec<&str> = rows
        .iter()
        .copied()
        .filter(|uri| uri.starts_with("spotify:track:"))
        .collect();
    let index = match &chosen {
        Some(uri) => songs.iter().position(|song| song == uri),
        None => (!songs.is_empty()).then_some(0),
    };
    let Some(index) = index else {
        return match chosen {
            Some(uri) => PlayRequest {
                position_ms: request.position_ms,
                ..PlayRequest::tracks(vec![uri])
            },
            None => request,
        };
    };
    let start = index
        .saturating_sub(SOLOIST_LIKED_WINDOW / 2)
        .min(songs.len().saturating_sub(SOLOIST_LIKED_WINDOW));
    let end = (start + SOLOIST_LIKED_WINDOW).min(songs.len());
    PlayRequest {
        uris: songs[start..end]
            .iter()
            .map(|uri| (*uri).to_string())
            .collect(),
        offset_position: Some((index - start) as u32),
        position_ms: request.position_ms,
        ..PlayRequest::default()
    }
}

/// The URI a load's offset should name: a local file is matched by librespot
/// as the canonical string, so a playlist's spelling must become that first.
fn normalized_offset_uri(uri: &str) -> String {
    if uri.starts_with(LOCAL_URI_PREFIX) {
        let key = local_file_key(uri);
        if !key.is_empty() {
            return key;
        }
    }
    uri.to_string()
}

pub fn engine_config(
    dirs: &AppDirs,
    settings: &Settings,
    proxy: crate::settings::ProxyConfig,
    tap: std::sync::Arc<crate::vis::AudioTap>,
    beats: std::sync::Arc<crate::beat_analysis::Collector>,
    eq: crate::eq::SharedEq,
) -> EngineConfig {
    EngineConfig {
        tap,
        beats,
        eq,
        device_name: settings.device_name.trim().to_string(),
        bitrate_kbps: settings.bitrate,
        normalisation: settings.normalisation,
        autoplay: settings.autoplay,
        gapless: settings.gapless,
        buffer_ms: settings.audio_buffer_ms,
        audio_device: settings
            .audio_device
            .clone()
            .filter(|device| !device.trim().is_empty()),
        initial_volume: settings.volume,
        volume_dir: dirs.volume_dir(),
        audio_cache_dir: settings.audio_cache.then(|| dirs.audio_cache_dir()),
        audio_cache_limit: Some(settings.audio_cache_mb.max(64) * 1024 * 1024),
        proxy,
        local_files: settings.local_files_folder(),
    }
}

/// The equalizer as the settings describe it.
pub fn eq_settings(settings: &Settings) -> crate::eq::EqSettings {
    crate::eq::EqSettings {
        on: settings.eq_on,
        preamp_db: settings.eq_preamp_db,
        bands_db: settings.eq_bands_db,
        balance: settings.balance,
        mono: settings.mono,
    }
    .clamped()
}

pub fn volume_to_percent(volume: u16) -> u8 {
    ((u32::from(volume) * 100 + u32::from(u16::MAX) / 2) / u32::from(u16::MAX)) as u8
}

pub fn percent_to_volume(percent: u8) -> u16 {
    ((u32::from(percent.min(100)) * u32::from(u16::MAX)) / 100) as u16
}

/// The window level for the Winamp window's always-on-top setting. Shared by
/// window creation and the live window, so the mapping is owned in one place.
pub fn on_top_window_level(on_top: bool) -> egui::WindowLevel {
    if on_top {
        egui::WindowLevel::AlwaysOnTop
    } else {
        egui::WindowLevel::Normal
    }
}

/// The window level to push to the live window, or `None` when there is no
/// Winamp window to change. The big window (where Settings lives) keeps its
/// normal level, so toggling the setting there only takes effect once the
/// Winamp window opens.
fn winamp_on_top_level(winamp_window: bool, on_top: bool) -> Option<egui::WindowLevel> {
    winamp_window.then_some(on_top_window_level(on_top))
}

/// What Undo saves again after something was taken out of the library.
fn uri_for_undo(was_saved: bool, targets: &[String]) -> Option<String> {
    if was_saved {
        targets.first().cloned()
    } else {
        None
    }
}

/// Removed rows as runs of neighbours, first to last. Put back in this order at their
/// old positions, each run lands exactly where it was, whatever was between them.
fn removal_runs(mut removed: Vec<(u32, PlayableItem)>) -> Vec<(u32, Vec<PlayableItem>)> {
    removed.sort_by_key(|(position, _)| *position);
    let mut runs: Vec<(u32, Vec<PlayableItem>)> = Vec::new();
    for (position, item) in removed {
        match runs.last_mut() {
            Some((start, items)) if *start + items.len() as u32 == position => items.push(item),
            _ => runs.push((position, vec![item])),
        }
    }
    runs
}

fn artist_request(
    id: &str,
    name: String,
    page: &ArtistPage,
    ask: u64,
) -> crate::artist_sources::Request {
    crate::artist_sources::Request {
        id: id.to_owned(),
        name,
        ask,
        titles: page
            .top_tracks
            .get()
            .map(|tracks| tracks.iter().map(|track| track.name.clone()).collect())
            .unwrap_or_default(),
        albums: page
            .albums
            .values()
            .flat_map(|list| list.items.iter().cloned())
            .collect(),
        fresh: false,
    }
}

/// The answer to one pre-save write, applied to the item whose request it
/// answers. A timeout may have committed remotely, so its state is unknown.
fn settle_presave(
    saved: &mut Option<bool>,
    saving: &mut bool,
    save_error: &mut Option<String>,
    result: &Result<(), String>,
) {
    *saving = false;
    match result {
        Ok(()) => *save_error = None,
        Err(error) => {
            *saved = None;
            *save_error = Some(error.clone());
        }
    }
}

/// Whether this upcoming release can take a pre-save press now: Spotify named
/// its album and the account's current pre-save state, and no write is open.
fn can_presave(release: &crate::session_reads::Upcoming, album_uri: &str) -> bool {
    release.album_uri.as_deref() == Some(album_uri) && release.saved.is_some() && !release.saving
}

fn page_related_needs_load(pages: &HashMap<String, ArtistPage>, id: &str) -> bool {
    pages.get(id).is_some_and(|page| page.related.needs_load())
}

fn remote_action_label(locale: Locale, action: &RemoteAction) -> Cow<'static, str> {
    match action {
        RemoteAction::Play(_) => gettext(locale, "Couldn't start playback"),
        RemoteAction::Pause => gettext(locale, "Couldn't pause"),
        RemoteAction::Next => gettext(locale, "Couldn't skip"),
        RemoteAction::Previous => gettext(locale, "Couldn't go back"),
        RemoteAction::Seek(_) => gettext(locale, "Couldn't seek"),
        RemoteAction::Volume { .. } => gettext(locale, "Couldn't change the volume"),
        RemoteAction::Shuffle(_) => gettext(locale, "Couldn't change shuffle"),
        RemoteAction::Repeat(_) => gettext(locale, "Couldn't change repeat"),
    }
}

/// Availability explicitly reported for a song; session-only rows are unknown.
fn known_availability(items: &[PlaylistItem]) -> impl Iterator<Item = (&str, bool)> {
    items.iter().filter_map(|item| match item.playable()? {
        PlayableItem::Track(track) => Some((track.uri.as_str(), track.is_playable?)),
        _ => None,
    })
}

/// A fresh Web API answer takes precedence over anything remembered from disk.
fn note_availability(availability: &mut HashMap<String, bool>, items: &[PlaylistItem]) {
    availability
        .extend(known_availability(items).map(|(uri, playable)| (uri.to_string(), playable)));
}

/// Grey out the songs the Web API has said this account cannot play,
/// among rows that do not say. A page read over the streaming session
/// says nothing of the account's market; a song the Web API had greyed
/// out stays so wherever it recurs, and rows it never described stay
/// unknown.
fn fill_availability(availability: &HashMap<String, bool>, items: &mut [PlaylistItem]) -> bool {
    let mut changed = false;
    for item in items {
        if let Some(PlayableItem::Track(track)) = item.item.as_mut()
            && track.is_playable.is_none()
            && availability.get(&track.uri) == Some(&false)
        {
            track.is_playable = Some(false);
            changed = true;
        }
    }
    changed
}

/// The playback engine reports in English from its own thread. The
/// messages the interface recognises are shown in the user's language.
fn engine_error_text(locale: Locale, error: &str) -> String {
    if error == crate::player::AUDIO_KEY_REFUSED {
        return gettext(
            locale,
            "Spotify won't let this computer play this song right now.",
        )
        .into_owned();
    }
    if error == crate::sink::NO_DEVICE {
        return gettext(
            locale,
            "No audio output device was found. Connect or enable one, then press play again.",
        )
        .into_owned();
    }
    if error == crate::sink::OUTPUT_INTERRUPTED {
        return gettext(
            locale,
            "Another app is using your audio device. Playback will continue when it is free.",
        )
        .into_owned();
    }
    error.to_owned()
}

fn friendly_page_error(locale: Locale, error: &crate::api::ApiError) -> String {
    if error.is_network() {
        return gettext(locale, "Network connection error. Check your connection.").into_owned();
    }
    match error.status() {
        Some(403) | Some(404) => gettext(
            locale,
            "Spotify doesn't make this playlist's songs available to third-party apps.",
        )
        .into_owned(),
        _ => error.to_string(),
    }
}

fn friendly_api_error(locale: Locale, error: &crate::api::ApiError) -> String {
    if error.is_network() {
        gettext(locale, "Network connection error. Check your connection.").into_owned()
    } else {
        error.to_string()
    }
}

/// What the engine is told to play. A single song goes as a context of
/// its own rather than a list of one: Spotify resolves a track's URI as a
/// context, and a context with a URI is what librespot's autoplay carries
/// on from when it ends, the way one song from a search does in Spotify.
fn local_load(request: &PlayRequest, shuffle: bool) -> LoadSpec {
    let single_song = request.context_uri.is_none()
        && request.uris.len() == 1
        && request.uris[0].contains(":track:");
    if single_song {
        return LoadSpec {
            context_uri: Some(request.uris[0].clone()),
            position_ms: request.position_ms,
            play: true,
            ..LoadSpec::default()
        };
    }
    // A plain track list must not load shuffled when a row was chosen:
    // librespot shuffles the list first and then cannot find the chosen
    // row in it, falls back to nowhere, and replays what was on. The list
    // loads straight and shuffle is switched on right after the load,
    // which also matches Spotify: the chosen song plays, the rest shuffle.
    let chosen = request.offset_uri.is_some() || request.offset_position.is_some();
    let list = request.context_uri.is_none();
    LoadSpec {
        context_uri: request.context_uri.clone(),
        uris: request.uris.clone(),
        offset_uri: request.offset_uri.as_deref().map(normalized_offset_uri),
        offset_index: request.offset_position,
        position_ms: request.position_ms,
        play: true,
        shuffle: (shuffle && !(list && chosen)).then_some(true),
        repeat: None,
        autoplay: false,
    }
}

/// Returns the final track as the autoplay seed when a plain list ends.
fn autoplay_seed(
    list: Option<&[String]>,
    autoplay: bool,
    before: &LocalState,
    after: &LocalState,
) -> Option<String> {
    if !autoplay
        || !after.connected
        || after.playback != Playback::Stopped
        || before.playback != Playback::Playing
    {
        return None;
    }
    let track = before.track.as_ref()?;
    if list?.last() != Some(&track.uri) || track.duration_ms == 0 {
        return None;
    }
    let near_end = before.position_now() + 3_000 >= track.duration_ms;
    near_end.then(|| track.uri.clone())
}

/// What autoplay continues from when a list ends on `seed`: the friend's
/// share Jev picked for this list's ending, or the last song itself.
fn continue_from(seed: String, pick: Option<(String, Option<String>)>) -> String {
    match pick {
        Some((list_end, Some(share))) if list_end == seed => share,
        _ => seed,
    }
}

/// Caps large track lists at 500 items starting from the selected row.
fn cap_uris(uris: &[String], index: u32) -> (Vec<String>, u32) {
    const MAX: usize = 500;
    if uris.len() <= MAX {
        return (uris.to_vec(), index);
    }
    let start = (index as usize).min(uris.len().saturating_sub(1));
    let end = (start + MAX).min(uris.len());
    (uris[start..end].to_vec(), 0)
}

/// Every URI a queue row may carry in the player's next tracks: the Web
/// API's, and for a relinked song the one it was linked from, which is what
/// the player itself may hold.
fn player_queue_uris(item: &PlayableItem) -> Vec<String> {
    let mut uris = vec![item.uri().to_string()];
    if let PlayableItem::Track(track) = item
        && let Some(linked) = track.linked_from.as_ref()
        && !linked.uri.is_empty()
        && linked.uri != track.uri
    {
        uris.push(linked.uri.clone());
    }
    uris
}

fn evict_lru_map<V>(
    map: &mut HashMap<String, V>,
    used: &HashMap<Page, Instant>,
    to_page: impl Fn(&str) -> Page,
    protected: &HashSet<String>,
    max: usize,
) {
    if map.len() <= max {
        return;
    }
    let overflow = map.len() - max;
    let mut victims: Vec<(Option<Instant>, String)> = map
        .keys()
        .filter(|id| !protected.contains(*id))
        .map(|id| {
            let used = used.get(&to_page(id)).copied();
            (used, id.clone())
        })
        .collect();
    victims.sort();
    for (_, id) in victims.into_iter().take(overflow) {
        map.remove(&id);
    }
}

fn cover_images(cover: &crate::playlist_cover::Cover) -> Vec<crate::api::models::Image> {
    vec![crate::api::models::Image {
        url: cover.uri.clone(),
        width: None,
        height: None,
    }]
}

fn cover_error(locale: Locale, error: &crate::api::client::ApiError) -> String {
    match error.status() {
        Some(401) => gettext(
            locale,
            "Spotify sign-in expired. Sign in again, then retry the cover upload.",
        )
        .into_owned(),
        Some(403) => gettext(
            locale,
            "Spotify refused this cover. Check that you own the playlist, then sign in again to grant image upload permission. If using a personal app, reconnect it in Settings too.",
        )
        .into_owned(),
        Some(413) => {
            gettext(locale, "Spotify rejected the image size. Choose a smaller image.").into_owned()
        }
        // Translators: {error} is an error message.
        _ => gettext(locale, "Couldn't upload the cover: {error}. Try again.")
            .replace("{error}", &error.to_string()),
    }
}

mod radio;

#[cfg(test)]
mod tests;
