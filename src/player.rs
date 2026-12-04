//! Local Spotify Connect playback through librespot.
//!
//! The engine owns one librespot session, player, mixer, and Spirc (the
//! Connect state machine). Player events are folded into a [`LocalState`]
//! snapshot that is pushed to the interface whenever something changed;
//! commands from the interface go straight to Spirc, which keeps Spotify's
//! cluster state in sync so phones and other clients see what this device
//! is doing.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use librespot_connect::{
    ConnectConfig, LoadContextOptions, LoadRequest, LoadRequestOptions, Options, PlayingTrack,
    Spirc,
};
use librespot_core::{
    SpotifyUri,
    authentication::Credentials,
    cache::Cache,
    config::{DeviceType, SessionConfig},
    error::ErrorKind,
    session::Session,
    spotify_id::SpotifyId,
};
use librespot_metadata::{
    Album as MetadataAlbum, Metadata,
    album::AlbumType,
    audio::{AudioItem, UniqueFields},
};
use librespot_playback::{
    audio_backend::Sink,
    config::{Bitrate, NormalisationMethod, NormalisationType, PlayerConfig, VolumeCtrl},
    mixer::{self, Mixer, MixerConfig, NoOpVolume, VolumeGetter},
    player::{Player, PlayerEvent},
};
use sha1::{Digest, Sha1};

use crate::api::models::ArtistRef;
use crate::audio_recovery::Wanted;
use crate::sink::{AudioControl, DeviceHook, ErrorHook, RodioSink};
use crate::vis::{AudioTap, Tapped};

#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub device_name: String,
    pub bitrate_kbps: u16,
    pub normalisation: bool,
    pub autoplay: bool,
    pub gapless: bool,
    /// The saved output, an id or an older build's name (`crate::sink::Saved`).
    pub audio_device: Option<String>,
    pub initial_volume: u16,
    pub volume_dir: PathBuf,
    pub audio_cache_dir: Option<PathBuf>,
    pub audio_cache_limit: Option<u64>,
    /// Output buffer length in milliseconds.
    pub buffer_ms: u32,
    pub tap: Arc<AudioTap>,
    /// The beat BPM and key reading's collector, tapped by the external
    /// (SoundCloud and YouTube) branch of the sink only.
    pub beats: Arc<crate::beat_analysis::Collector>,
    /// The equalizer's settings, shared with the window that sets them.
    pub eq: crate::eq::SharedEq,
    /// Proxy used by the Web API client. Librespot only uses the HTTP form.
    pub proxy: crate::settings::ProxyConfig,
    /// The folder a playlist's `spotify:local:` songs play from.
    pub local_files: Option<PathBuf>,
}

impl EngineConfig {
    /// A stable Connect device id derived from the name, so Spotify keeps
    /// recognising this computer across restarts.
    pub fn device_id(&self) -> String {
        hex(&Sha1::digest(self.device_name.as_bytes()))
    }

    pub fn open_cache(&self) -> Result<Cache> {
        Cache::new(
            None,
            Some(self.volume_dir.as_path()),
            self.audio_cache_dir.as_deref(),
            self.audio_cache_limit,
        )
        .map(Cache::with_memory_credentials)
        .context("unable to open the playback cache")
    }

    fn bitrate(&self) -> Bitrate {
        match self.bitrate_kbps {
            96 => Bitrate::Bitrate96,
            160 => Bitrate::Bitrate160,
            _ => Bitrate::Bitrate320,
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Playback {
    #[default]
    Stopped,
    Loading,
    Playing,
    Paused,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RepeatMode {
    #[default]
    Off,
    Context,
    Track,
}

impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Context,
            Self::Context => Self::Track,
            Self::Track => Self::Off,
        }
    }

    pub fn api_name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Context => "context",
            Self::Track => "track",
        }
    }

    pub fn from_api(name: &str) -> Self {
        match name {
            "context" => Self::Context,
            "track" => Self::Track,
            _ => Self::Off,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalTrack {
    pub uri: String,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub album: String,
    pub art_url: Option<String>,
    pub art_small_url: Option<String>,
    pub duration_ms: u32,
    pub is_episode: bool,
}

impl LocalTrack {
    pub fn artist_names(&self) -> String {
        crate::api::models::join_names(self.artists.iter().map(|artist| artist.name.as_str()))
    }
}

/// The engine error for a song whose decryption key Spotify refused. The app
/// answers it with a banner explaining what still works, rather than the
/// text itself.
pub const AUDIO_KEY_REFUSED: &str = "Spotify refused the audio key. Try again later";

/// The engine error for a song Spotify will not play at all. It is skipped
/// like a dead row, because asking for it again cannot change the answer.
pub const SPOTIFY_TRACK_UNAVAILABLE: &str = "This Spotify track is unavailable";

pub const LOCAL_PLAYBACK_UNAVAILABLE: &str = "Playback on this computer is not ready. Open the device menu and choose \"Set up playback here\" or \"Try again\".";

/// How often the stall watch looks at a playing Connect song.
pub(crate) const WATCH_EVERY: Duration = Duration::from_millis(250);

/// How long a playing or loading Connect song may go without progress
/// before it is taken for stalled. librespot gives up on a fetch after eight
/// seconds and skips the song; a second earlier the song is held where it
/// stopped and picked up again on a new session (#999, #763).
pub(crate) const STALL_AFTER: Duration = Duration::from_secs(7);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalState {
    pub playback: Playback,
    pub track: Option<LocalTrack>,
    pub position_ms: u32,
    /// When `position_ms` was observed; `None` while not advancing.
    pub position_at: Option<Instant>,
    pub volume: u16,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    /// The librespot engine's Spotify session is alive. Connect device
    /// activity is separate: Spotify may make this device inactive while the
    /// session remains ready to be activated by the next load.
    pub connected: bool,
    pub username: String,
    pub active_client: String,
    pub error: Option<String>,
    pub seek_sequence: u64,
    /// The engine is fetching a track right now, even when the previous
    /// track's `playback` still reads `Playing` so its controls stay visible
    /// through the swap.
    pub loading: bool,
    /// A newly loaded track, including another play of the same URI.
    pub track_sequence: u64,
    /// Another play of the same track started, and its start position has
    /// not arrived yet. The track looks unchanged, so the `Playing` or
    /// `Paused` that brings the position counts as a seek for media
    /// controls, which would otherwise count on past the end (#587).
    pub replay_pending: bool,
}

/// What local playback was doing when its session ended, so the engine
/// can pick it up again after reconnecting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interrupted {
    pub uri: String,
    pub position_ms: u32,
    /// Playing or loading, as opposed to paused.
    pub playing: bool,
}

impl LocalState {
    /// The track and position to come back to, if something was on.
    pub fn interrupted(&self) -> Option<Interrupted> {
        let track = self.track.as_ref()?;
        if self.playback == Playback::Stopped {
            return None;
        }
        Some(Interrupted {
            uri: track.uri.clone(),
            position_ms: self.position_now(),
            playing: matches!(self.playback, Playback::Playing | Playback::Loading),
        })
    }

    /// The position now, interpolated from the last report while playing.
    pub fn position_now(&self) -> u32 {
        match (self.playback, self.position_at) {
            (Playback::Playing, Some(at)) => {
                let elapsed = at.elapsed().as_millis() as u32;
                let limit = self
                    .track
                    .as_ref()
                    .map_or(u32::MAX, |track| track.duration_ms.max(self.position_ms));
                self.position_ms.saturating_add(elapsed).min(limit)
            }
            _ => self.position_ms,
        }
    }

    pub fn is_active(&self) -> bool {
        self.track.is_some() && self.playback != Playback::Stopped
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoadSpec {
    pub context_uri: Option<String>,
    pub uris: Vec<String>,
    pub offset_uri: Option<String>,
    pub offset_index: Option<u32>,
    pub position_ms: u32,
    pub play: bool,
    pub shuffle: Option<bool>,
    /// Explicit repeat preference for a new load. Otherwise retain the
    /// engine's current preference instead of librespot's default (off).
    pub repeat: Option<RepeatMode>,
    /// Play what Spotify would follow `context_uri` with, its autoplay
    /// station, rather than the context itself.
    pub autoplay: bool,
}

/// A dropped Connect session retains its complete playback state. Live
/// replacement for an audio-settings change still uses a track pickup.
#[derive(Clone, Debug)]
pub enum PlaybackResume {
    Session(Arc<librespot_connect::PlaybackSnapshot>),
    Track(LoadSpec),
}

impl LoadSpec {
    pub(crate) fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            self.context_uri.is_some() || !self.uris.is_empty(),
            "nothing to play"
        );
        Ok(())
    }

    fn hybrid_track(&self) -> Result<SpotifyUri> {
        anyhow::ensure!(
            self.context_uri.is_none()
                && self.uris.len() == 1
                && self.shuffle == Some(false)
                && self.repeat == Some(RepeatMode::Off)
                && !self.autoplay,
            "Hybrid Spotify playback requires one explicit track with continuation disabled"
        );
        SpotifyUri::from_uri(&self.uris[0]).map_err(Into::into)
    }

    fn context_options(&self, current_repeat: RepeatMode) -> LoadContextOptions {
        if self.autoplay {
            LoadContextOptions::Autoplay
        } else {
            let repeat = self.repeat.unwrap_or(current_repeat);
            LoadContextOptions::Options(Options {
                shuffle: self.shuffle.unwrap_or(false),
                repeat: repeat == RepeatMode::Context,
                repeat_track: repeat == RepeatMode::Track,
            })
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlayerCommand {
    Toggle,
    Next,
    Previous,
    /// Remove manually queued tracks and keep context tracks.
    ClearQueue,
    /// Queue a track, episode or local file after the ones already queued.
    AddToQueue(String),
    /// Play a queue row further down without starting the rows above it.
    /// `skipped` holds, for each row passed over in order, every URI it may
    /// carry in the player's next tracks: the Web API's and the one it was
    /// relinked from; `chosen` holds the chosen row's. The player finds the
    /// chosen song in its own next tracks, past any context delimiter: where
    /// they begin with exactly those rows, there, and otherwise, as when
    /// another device queued a song in between, at its first appearance.
    /// The songs before it are taken out and one `Next` plays it. A song it
    /// cannot name back exactly takes a `Next` per song instead, and a
    /// chosen song beyond the next tracks it holds `fallback_steps` Nexts.
    JumpNextQueue {
        skipped: Vec<Vec<String>>,
        chosen: Vec<String>,
        fallback_steps: usize,
    },
    Seek(u32),
    /// The volume to keep: applied at once and told to Spotify Connect.
    Volume(u16),
    /// The slider mid-drag: applied at once, nothing sent. Every Connect
    /// update costs a round trip to Spotify, and librespot makes them one
    /// after another, so dragging through fifty values lagged by seconds.
    VolumePreview(u16),
    Shuffle(bool),
    Repeat(RepeatMode),
    Load(LoadSpec),
    /// Take over the active Connect session, including its queue and position.
    Transfer,
}

/// Whether `command` is the listener choosing another song than the one
/// playing, so a stall's pickup that has not sounded yet will not.
fn chooses_song(command: &PlayerCommand) -> bool {
    matches!(
        command,
        PlayerCommand::Load(_)
            | PlayerCommand::Transfer
            | PlayerCommand::Next
            | PlayerCommand::Previous
            | PlayerCommand::JumpNextQueue { .. }
    )
}

#[allow(clippy::large_enum_variant)]
pub enum EngineEvent {
    Hybrid {
        tag: PlaybackTag,
        event: HybridEvent,
    },
    State(LocalState),
    SessionEnded,
    /// The Connect song stopped making progress with nothing to excuse it.
    /// It is held where it stopped, showing as loading, until the backend
    /// picks it up on a new session or gives up on it.
    Stalled,
    /// A song sounds again after a stall: one recovery to count.
    StallRecovered,
    /// The output opened on the device an older build saved by `name`;
    /// the setting holds its `id` from now on.
    AudioDevice {
        name: String,
        id: String,
    },
    /// Spotify's Connect cluster says playback on another device changed:
    /// its song, context, play state, options or position. The app asks the
    /// Web API for the whole picture, paced so a burst is one request.
    RemoteChanged,
    /// Only the active remote device's volume moved, in percent like
    /// `NowPlaying::volume_percent`. Shown at once, with no poll.
    RemoteVolume {
        device_id: String,
        volume: u8,
    },
}

/// A queue occurrence can play several times. Both values must match before
/// a child engine may confirm state or advance the app-owned queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaybackTag {
    pub generation: u64,
    pub occurrence: crate::hybrid_queue::EntryId,
}

pub enum HybridEvent {
    State(Box<LocalState>),
    /// The runtime accepted this numbered app transport command.
    PlayingAcknowledged {
        sequence: u64,
    },
    EndOfTrack,
    Failed(String),
    /// Another Connect client tried to replace the single child load. The
    /// app retains its context and explicitly reasserts local ownership.
    Interrupted,
}

pub type Notify = Arc<dyn Fn(EngineEvent) + Send + Sync>;

/// When the listener last pressed play, so each stage can report how far it
/// got from that click without threading a timestamp through every command.
static PLAY_CLICKED_AT: Mutex<Option<Instant>> = Mutex::new(None);

pub(crate) fn note_play_clicked() {
    *PLAY_CLICKED_AT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Instant::now());
}

pub(crate) fn clicked_ago_ms() -> u128 {
    PLAY_CLICKED_AT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .map_or(0, |at| at.elapsed().as_millis())
}

/// The parts of an engine that outlive its session (#268). librespot's
/// player keeps playing what it has already fetched when the session drops;
/// handed to the next engine, the song carries on through the reconnect
/// instead of stopping until the new session has loaded it again.
///
/// A stalled song travels the same way: its stall hold goes with the
/// player, so the engine that picks it up finds it held where it stopped,
/// paused if the listener paused it meanwhile.
#[derive(Clone)]
pub struct KeptPlayer {
    player: Arc<Player>,
    mixer: Arc<dyn Mixer>,
    state: Arc<Mutex<LocalState>>,
    audio: Arc<AudioControl>,
    hold: Arc<Mutex<StallHold>>,
    notify: Notify,
}

impl KeptPlayer {
    /// Stops the song, when nothing is going to pick it up. A held song
    /// is let go first, so its stop is shown.
    pub fn stop(&self) {
        lock(&self.hold).release();
        self.player.stop();
    }

    /// Pauses the song or plays it again, while there is no session to ask.
    /// False when it has no song left to pause or play.
    pub fn toggle(&self) -> bool {
        let held = lock(&self.hold).held();
        let Some(snapshot) = toggle_kept(&self.state, held, |play| {
            if play {
                self.player.play();
            } else {
                self.player.pause();
            }
        }) else {
            return false;
        };
        // A held song's own events are hidden, so nothing else would say so.
        (self.notify)(EngineEvent::State(snapshot));
        true
    }

    /// The listener chose another song: whatever sounds next is theirs,
    /// not a stall's recovery.
    pub fn forget_stall_recovery(&self) {
        lock(&self.hold).forget_recovery();
    }

    /// Whether the player still has a song, playing or paused.
    pub fn has_song(&self) -> bool {
        self.now().is_some()
    }

    /// Where the song is now and whether it plays, or `None` once the
    /// player has nothing left.
    fn now(&self) -> Option<Interrupted> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .interrupted()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What the stall watch keeps with the player: the play request the player
/// is on, and the one that stalled. A stalled request is held: what its
/// torn-down session still says about it, a pause, a stop, an unavailable
/// fetch, is its last words and is hidden, so the song keeps showing as
/// loading where it stopped until something new is loaded, the pickup or
/// the listener's own choice.
#[derive(Debug, Default)]
pub(crate) struct StallHold {
    /// The play request the player is on, as its events name it.
    request: Option<u64>,
    /// A stalled song is held for its pickup.
    held: bool,
    /// The request that stalled; `None` hides every request's events.
    held_request: Option<u64>,
    /// A stall is being recovered: the next song that sounds is its recovery.
    recovering: bool,
}

impl StallHold {
    pub(crate) fn held(&self) -> bool {
        self.held
    }

    /// The song on the current request stalled: hold it for its pickup.
    fn stall(&mut self) {
        self.held = true;
        self.held_request = self.request;
        self.recovering = true;
    }

    /// Nothing is held any longer, and the song's own events show again.
    fn release(&mut self) {
        self.held = false;
        self.held_request = None;
    }

    /// The stall will not be recovered: no sound that follows counts.
    fn give_up(&mut self) {
        self.release();
        self.recovering = false;
    }

    /// The listener chose another song instead of waiting for the stall's
    /// pickup: when it sounds, that is not the stall recovering.
    fn forget_recovery(&mut self) {
        self.recovering = false;
    }

    /// The player moved to another play request: the pickup, or a song the
    /// listener chose. Either ends the hold.
    fn follow_request(&mut self, request: u64) {
        self.request = Some(request);
        if self.held && self.held_request != Some(request) {
            self.release();
        }
    }

    /// Whether `event` is the held request's and so hidden.
    fn hides(&self, event: &PlayerEvent) -> bool {
        self.held
            && event_request_id(event)
                .is_some_and(|id| self.held_request.is_none_or(|held| held == id))
    }

    /// Whether a song sounding now is a stall's recovery, counted once.
    fn take_recovery(&mut self) -> bool {
        std::mem::take(&mut self.recovering)
    }
}

/// Returns the play request an event belongs to, including `PositionChanged`
/// which pinned librespot leaves out of `PlayerEvent::get_play_request_id`.
fn event_request_id(event: &PlayerEvent) -> Option<u64> {
    match event {
        PlayerEvent::PositionChanged {
            play_request_id, ..
        } => Some(*play_request_id),
        _ => event.get_play_request_id(),
    }
}

/// Pauses or plays a song with no session to ask, shown at once. A held
/// stalled song keeps its frozen position either way, and shows as loading
/// only while it is meant to play. `Some(play)` says what the player is to
/// do, `None` that there is nothing to pause or play.
fn toggle_shown(state: &mut LocalState, held: bool) -> Option<bool> {
    state.track.as_ref()?;
    match state.playback {
        Playback::Playing => {
            state.position_ms = state.position_now();
            state.position_at = None;
            state.playback = Playback::Paused;
            if held {
                state.loading = false;
            }
            Some(false)
        }
        // A song that stalled while it loaded can be paused too, so the
        // pickup loads it paused.
        Playback::Loading if held => {
            state.playback = Playback::Paused;
            state.loading = false;
            Some(false)
        }
        Playback::Paused => {
            state.playback = Playback::Playing;
            if held {
                state.loading = true;
            } else {
                state.position_at = Some(Instant::now());
            }
            Some(true)
        }
        Playback::Stopped | Playback::Loading => None,
    }
}

/// Pauses or plays a kept song, shown at once, and tells its `decoder`
/// what to do: `true` to play, `false` to pause. A second toggle before the
/// player answers undoes the first instead of repeating it. A held stalled
/// song's decoder is paused but never played: it was stopped on purpose
/// and its session is going, so a play waits, shown as loading, for the
/// pickup on the next session. `None` when there is nothing to toggle.
fn toggle_kept(
    state: &Mutex<LocalState>,
    held: bool,
    decoder: impl FnOnce(bool),
) -> Option<LocalState> {
    let (play, snapshot) = {
        let mut state = lock(state);
        let play = toggle_shown(&mut state, held)?;
        (play, state.clone())
    };
    if !(play && held) {
        decoder(play);
    }
    Some(snapshot)
}

/// Gives a held stalled song up: it is paused where it stopped and stays
/// held, so what its hung session still says about it stays hidden until
/// the next session picks it up, paused. No sound that follows is the
/// stall's recovery.
fn give_up_held(state: &mut LocalState, hold: &mut StallHold) {
    hold.forget_recovery();
    state.position_ms = state.position_now();
    state.position_at = None;
    state.loading = false;
    if matches!(state.playback, Playback::Playing | Playback::Loading) {
        state.playback = Playback::Paused;
    }
}

/// Holds a stalled song where it stopped: the position stops counting, and
/// the song shows as loading until the pickup.
fn freeze(state: &mut LocalState) {
    state.position_ms = state.position_now();
    state.position_at = None;
    state.loading = true;
}

/// What the stall watch compares between looks: any change is progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Progress {
    playback: Playback,
    loading: bool,
    position_ms: u32,
    track_sequence: u64,
    seek_sequence: u64,
}

impl Progress {
    pub(crate) fn of(state: &LocalState) -> Self {
        Self {
            playback: state.playback,
            loading: state.loading,
            position_ms: state.position_ms,
            track_sequence: state.track_sequence,
            seek_sequence: state.seek_sequence,
        }
    }

    /// The song is meant to be heard: playing, or being loaded. A paused
    /// song is not, even while it loads.
    fn wants_sound(self) -> bool {
        match self.playback {
            Playback::Playing | Playback::Loading => true,
            Playback::Paused => false,
            Playback::Stopped => self.loading,
        }
    }
}

/// Whether the Connect stall watch looks at all. Only a Connect song that
/// plays or loads can stall. A hybrid Spotify child, SoundCloud and YouTube
/// have their own recovery and never arm it, and a song already held waits
/// for its pickup instead of stalling again.
pub(crate) fn watch_armed(progress: Progress, hybrid: bool, inhibited: bool, held: bool) -> bool {
    progress.wants_sound() && !hybrid && !inhibited && !held
}

/// Whether a quiet player is waiting rather than stalled: its output is
/// being opened, reopened or waited for (a device another app took), or
/// Spotify refused an audio key and the session is backing off before it
/// asks again.
fn stall_excused(audio: &AudioControl, keys_backing_off: impl FnOnce() -> bool) -> bool {
    audio.output_busy() || keys_backing_off()
}

/// Counts how long an armed player has gone without progress.
#[derive(Debug, Default)]
pub(crate) struct StallWatch {
    seen: Option<Progress>,
    quiet_since: Option<Instant>,
}

impl StallWatch {
    /// One look at the player. True once an armed player has gone
    /// [`STALL_AFTER`] without progress. An excuse, an output being opened
    /// or waited for, or Spotify's audio keys backing off, starts the count
    /// again: that player is waiting, not stalled.
    pub(crate) fn look(
        &mut self,
        progress: Progress,
        armed: bool,
        excused: bool,
        now: Instant,
    ) -> bool {
        let moved = self.seen.replace(progress) != Some(progress);
        if !armed {
            self.quiet_since = None;
            return false;
        }
        let quiet_since = match self.quiet_since {
            Some(since) if !moved && !excused => since,
            _ => {
                self.quiet_since = Some(now);
                return false;
            }
        };
        if now.duration_since(quiet_since) < STALL_AFTER {
            return false;
        }
        self.quiet_since = None;
        true
    }
}

/// What the stall watch looks at, for as long as its engine's session is on.
struct Eyes {
    state: Arc<Mutex<LocalState>>,
    hold: Arc<Mutex<StallHold>>,
    audio: Arc<AudioControl>,
    session: Session,
    hybrid: Arc<AtomicBool>,
    over: Arc<AtomicBool>,
    notify: Notify,
}

/// Watches the Connect song for a stall every [`WATCH_EVERY`], until the
/// engine's session is over. A stall freezes the song where it stopped,
/// holds its request, and tells the backend, which picks it up on a new
/// session.
async fn watch_for_stalls(eyes: Eyes) {
    let mut ticks = tokio::time::interval(WATCH_EVERY);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut watch = StallWatch::default();
    loop {
        ticks.tick().await;
        if eyes.over.load(Ordering::SeqCst) {
            return;
        }
        let held = lock(&eyes.hold).held();
        let progress = Progress::of(&lock(&eyes.state));
        let armed = watch_armed(
            progress,
            eyes.hybrid.load(Ordering::SeqCst),
            eyes.audio.spotify_inhibited(),
            held,
        );
        let excused =
            armed && stall_excused(&eyes.audio, || eyes.session.audio_key().is_backing_off());
        if !watch.look(progress, armed, excused, Instant::now()) {
            continue;
        }
        log::warn!(
            "Spotify playback: no progress for {} s; holding the song for a new session",
            STALL_AFTER.as_secs()
        );
        lock(&eyes.hold).stall();
        let snapshot = {
            let mut state = lock(&eyes.state);
            freeze(&mut state);
            state.clone()
        };
        (eyes.notify)(EngineEvent::State(snapshot));
        (eyes.notify)(EngineEvent::Stalled);
    }
}

/// What Spotify's Connect cluster says is playing, reduced to what the
/// interface shows of another device. librespot publishes each cluster
/// snapshot it receives through `Spirc::watch_player_state` and
/// `Spirc::watch_cluster_state`, while this device is inactive too, so a
/// change made on a phone reaches the app without waiting for a poll.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClusterView {
    pub active_device: Option<String>,
    pub context: Option<String>,
    pub track: Option<String>,
    pub playing: bool,
    pub shuffle: bool,
    pub repeat_context: bool,
    pub repeat_track: bool,
    /// The active device's volume in percent, on the scale of
    /// `crate::app::volume_to_percent`.
    pub volume: Option<u8>,
}

impl ClusterView {
    fn read(
        player: Option<&librespot_protocol::player::PlayerState>,
        cluster: &librespot_connect::ClusterState,
    ) -> Self {
        let active_device = cluster.active_device_id.clone();
        let volume = active_device
            .as_ref()
            .and_then(|id| cluster.devices.get(id))
            .map(|device| cluster_volume_percent(device.volume));
        let Some(player) = player else {
            return Self {
                active_device,
                volume,
                ..Self::default()
            };
        };
        let options = player.options.as_ref();
        Self {
            active_device,
            context: Some(player.context_uri.clone()).filter(|uri| !uri.is_empty()),
            track: player
                .track
                .as_ref()
                .map(|track| track.uri.clone())
                .filter(|uri| !uri.is_empty()),
            playing: player.is_playing && !player.is_paused,
            shuffle: options.is_some_and(|options| options.shuffling_context),
            repeat_context: options.is_some_and(|options| options.repeating_context),
            repeat_track: options.is_some_and(|options| options.repeating_track),
            volume,
        }
    }

    fn elsewhere(&self, local_device_id: &str) -> bool {
        self.active_device.as_deref() != Some(local_device_id)
    }

    /// Playback on another device changed in a way a poll should fetch.
    /// While this device plays, its own engine reports everything, so the
    /// cluster echoing it back asks for nothing. A volume change alone is
    /// [`Self::volume_only`]'s.
    pub fn changed_elsewhere(&self, prev: &Self, local_device_id: &str) -> bool {
        self.elsewhere(local_device_id)
            && Self {
                volume: None,
                ..self.clone()
            } != Self {
                volume: None,
                ..prev.clone()
            }
    }

    /// The new volume of the same active remote device, when nothing but its
    /// volume changed.
    pub fn volume_only(&self, prev: &Self, local_device_id: &str) -> Option<u8> {
        if !self.elsewhere(local_device_id)
            || self.volume == prev.volume
            || self.changed_elsewhere(prev, local_device_id)
        {
            return None;
        }
        self.volume
    }
}

/// librespot's volume, 0 to 65535, in the app's percent.
fn cluster_volume_percent(volume: u32) -> u8 {
    crate::app::volume_to_percent(volume.min(u32::from(u16::MAX)) as u16)
}

/// Where the song on the active device stood when its last snapshot was
/// taken, to tell a seek made there from the clock running on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClusterPosition {
    pub track: Option<String>,
    /// Milliseconds into the song at `timestamp`.
    pub position_ms: i64,
    /// Spotify's clock when the position was taken, in milliseconds.
    pub timestamp: i64,
    pub playing: bool,
}

impl ClusterPosition {
    /// A jump by more than this from where the song should be by now is a
    /// seek. Snapshots and clocks wobble by less.
    pub const SEEK_TOLERANCE_MS: i64 = 2_000;

    fn read(player: Option<&librespot_protocol::player::PlayerState>) -> Self {
        let Some(player) = player else {
            return Self::default();
        };
        Self {
            track: player
                .track
                .as_ref()
                .map(|track| track.uri.clone())
                .filter(|uri| !uri.is_empty()),
            position_ms: player.position_as_of_timestamp,
            timestamp: player.timestamp,
            playing: player.is_playing && !player.is_paused,
        }
    }

    /// The same song moved somewhere its own playing would not have taken
    /// it since `prev`: somebody seeked.
    pub fn jumped_to(&self, prev: &Self) -> bool {
        if self.track.is_none() || self.track != prev.track {
            return false;
        }
        let ran = if prev.playing {
            self.timestamp.saturating_sub(prev.timestamp).max(0)
        } else {
            0
        };
        let expected = prev.position_ms.saturating_add(ran);
        (self.position_ms - expected).abs() > Self::SEEK_TOLERANCE_MS
    }
}

type PlayerStates = tokio::sync::watch::Receiver<Option<librespot_protocol::player::PlayerState>>;
type ClusterStates = tokio::sync::watch::Receiver<librespot_connect::ClusterState>;

/// The latest snapshot of both, marked seen.
fn read_cluster(
    players: &mut PlayerStates,
    clusters: &mut ClusterStates,
) -> (ClusterView, ClusterPosition) {
    let player = players.borrow_and_update();
    let cluster = clusters.borrow_and_update();
    (
        ClusterView::read((*player).as_ref(), &cluster),
        ClusterPosition::read((*player).as_ref()),
    )
}

/// Tells the app when playback on another device changes, from the
/// cluster snapshots Spirc publishes, until the session is over.
async fn watch_cluster(
    mut players: PlayerStates,
    mut clusters: ClusterStates,
    local_device_id: String,
    over: Arc<AtomicBool>,
    notify: Notify,
) {
    let (mut view, mut position) = read_cluster(&mut players, &mut clusters);
    loop {
        let changed = tokio::select! {
            changed = players.changed() => changed,
            changed = clusters.changed() => changed,
        };
        if changed.is_err() || over.load(Ordering::SeqCst) {
            return;
        }
        // Both are read at once, so the pair Spirc publishes for one
        // snapshot wakes this only once.
        let (next_view, next_position) = read_cluster(&mut players, &mut clusters);
        if next_view.changed_elsewhere(&view, &local_device_id)
            || (next_view.elsewhere(&local_device_id) && next_position.jumped_to(&position))
        {
            notify(EngineEvent::RemoteChanged);
        } else if let Some(volume) = next_view.volume_only(&view, &local_device_id)
            && let Some(device_id) = next_view.active_device.clone()
        {
            notify(EngineEvent::RemoteVolume { device_id, volume });
        }
        view = next_view;
        position = next_position;
    }
}

pub struct Engine {
    hybrid_events: Mutex<Option<tokio::task::AbortHandle>>,
    player: Arc<Player>,
    spirc: Arc<Spirc>,
    session: Session,
    mixer: Arc<dyn Mixer>,
    device_id: String,
    state: Arc<Mutex<LocalState>>,
    /// What was playing when the session ended on its own.
    interrupted: Arc<Mutex<Option<Interrupted>>>,
    shutting_down: Arc<std::sync::atomic::AtomicBool>,
    /// The session is being ended while its player plays on.
    closing: Arc<std::sync::atomic::AtomicBool>,
    audio: Arc<AudioControl>,
    /// The player came from a dropped session and still plays what that
    /// session left it, until something is loaded through this one.
    carrying: std::sync::atomic::AtomicBool,
    /// How this engine tells the interface what it is doing, for the states
    /// no librespot event brings: the device coming back, or a pause that
    /// ends the wait for it.
    notify: Notify,
    /// The stall watch's hold, which goes with the player.
    hold: Arc<Mutex<StallHold>>,
    /// A hybrid Spotify child plays: the Connect stall watch stands down.
    hybrid_active: Arc<AtomicBool>,
    /// This engine's session is over, or being given up: the stall watch
    /// ends, and a hybrid child that fails now failed for the session.
    over: Arc<AtomicBool>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.over.store(true, Ordering::SeqCst);
        self.cancel_hybrid_events();
    }
}

impl Engine {
    /// The shared output, once the player's sink has been constructed.
    /// Pause Spotify before handing it to the SoundCloud engine.
    pub fn external_output(&self) -> Option<crate::sink::ExternalOutput> {
        self.audio.external_output()
    }

    /// The pinned player indexes local files before constructing its sink or
    /// processing commands. Session readiness alone is not decoder readiness.
    pub(crate) async fn wait_for_output(&self) {
        self.audio.wait_for_external_output().await;
    }
    pub(crate) fn credentials(&self) -> Option<Credentials> {
        self.session.cache().and_then(|cache| cache.credentials())
    }
    /// Connects to Spotify and announces this device on Spotify Connect.
    /// A player `kept` from an engine whose session dropped plays on, and
    /// this engine takes it over, instead of starting a player of its own.
    pub async fn connect(
        config: &EngineConfig,
        proxy: Option<reqwest::Url>,
        credentials: Credentials,
        cache: Cache,
        notify: Notify,
        kept: Option<KeptPlayer>,
    ) -> Result<Self> {
        let session_config = SessionConfig {
            device_id: config.device_id(),
            autoplay: Some(config.autoplay),
            proxy,
            ..SessionConfig::default()
        };
        let session = Session::new(session_config, Some(cache));
        let carrying = kept.is_some();
        let (player, mixer, state, audio, hold) = match kept {
            Some(kept) => (kept.player, kept.mixer, kept.state, kept.audio, kept.hold),
            None => Self::start_player(config, &session, &notify)?,
        };

        let connect_config = ConnectConfig {
            name: config.device_name.clone(),
            device_type: DeviceType::Computer,
            initial_volume: config.initial_volume,
            disable_volume: false,
            volume_steps: 64,
            ..ConnectConfig::default()
        };
        let (spirc, spirc_task) = Spirc::new(
            connect_config,
            session.clone(),
            credentials,
            Arc::clone(&player),
            Arc::clone(&mixer),
        )
        .await
        .context("unable to connect to Spotify")?;
        if carrying {
            // Before Spirc's task runs, so everything it loads comes through
            // the new session. The song already playing keeps fetching the
            // rest of its file as it did.
            player.set_session(session.clone());
        }

        {
            let mut current = state.lock().unwrap_or_else(|p| p.into_inner());
            current.connected = true;
            current.username = session.username();
            notify(EngineEvent::State(current.clone()));
        }

        let shutting_down = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let closing = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let interrupted: Arc<Mutex<Option<Interrupted>>> = Arc::default();
        let ended_flag = Arc::clone(&shutting_down);
        let ended_closing = Arc::clone(&closing);
        let ended_notify = Arc::clone(&notify);
        let ended_state = Arc::clone(&state);
        let ended_interrupted = Arc::clone(&interrupted);
        let ended_hold = Arc::clone(&hold);
        let over = Arc::new(AtomicBool::new(false));
        let ended_over = Arc::clone(&over);
        tokio::spawn(async move {
            spirc_task.await;
            ended_over.store(true, Ordering::SeqCst);
            let shut_down = ended_flag.load(std::sync::atomic::Ordering::SeqCst);
            if ended_closing.load(std::sync::atomic::Ordering::SeqCst) {
                // The player plays on under another engine, which owns its
                // state now: a session given up ends without a word.
                return;
            }
            {
                let held = lock(&ended_hold).held();
                let mut current = ended_state.lock().unwrap_or_else(|p| p.into_inner());
                // Kept before the state is marked stopped, so a reconnect
                // knows what to pick up.
                *ended_interrupted.lock().unwrap_or_else(|p| p.into_inner()) =
                    current.interrupted();
                session_ended(&mut current, shut_down, held);
                ended_notify(EngineEvent::State(current.clone()));
            }
            if !shut_down {
                ended_notify(EngineEvent::SessionEnded);
            }
        });

        let device_id = config.device_id();
        log::info!(
            "Spotify playback: session connected; decoder_ready={}",
            audio.external_output().is_some()
        );
        // A device taken by another app pauses the song, and librespot never
        // writes again, so this task is what brings the music back.
        spawn_device_recovery(
            Arc::downgrade(&player),
            Arc::clone(&audio),
            Arc::clone(&state),
            Arc::clone(&notify),
        );
        tokio::spawn(watch_cluster(
            spirc.watch_player_state(),
            spirc.watch_cluster_state(),
            device_id.clone(),
            Arc::clone(&over),
            Arc::clone(&notify),
        ));
        let hybrid_active = Arc::new(AtomicBool::new(false));
        tokio::spawn(watch_for_stalls(Eyes {
            state: Arc::clone(&state),
            hold: Arc::clone(&hold),
            audio: Arc::clone(&audio),
            session: session.clone(),
            hybrid: Arc::clone(&hybrid_active),
            over: Arc::clone(&over),
            notify: Arc::clone(&notify),
        }));
        Ok(Self {
            hybrid_events: Mutex::new(None),
            player,
            spirc: Arc::new(spirc),
            session,
            mixer,
            device_id,
            state,
            interrupted,
            shutting_down,
            closing,
            audio,
            carrying: std::sync::atomic::AtomicBool::new(carrying),
            notify,
            hold,
            hybrid_active,
            over,
        })
    }

    /// A new player, with the mixer, output and state it plays through.
    #[allow(clippy::type_complexity)]
    fn start_player(
        config: &EngineConfig,
        session: &Session,
        notify: &Notify,
    ) -> Result<(
        Arc<Player>,
        Arc<dyn Mixer>,
        Arc<Mutex<LocalState>>,
        Arc<AudioControl>,
        Arc<Mutex<StallHold>>,
    )> {
        let normalisation_factor = Arc::new(std::sync::atomic::AtomicU64::new(1.0f64.to_bits()));
        let player_config = PlayerConfig {
            bitrate: config.bitrate(),
            gapless: config.gapless,
            normalisation: config.normalisation,
            // Track gain matches external R128 track loudness in mixed queues.
            normalisation_type: NormalisationType::Track,
            normalisation_method: NormalisationMethod::Dynamic,
            normalisation_pregain_db: crate::loudness::PREGAIN_DB,
            position_update_interval: Some(Duration::from_secs(1)),
            // The fork reports each track's normalisation factor here, so
            // the tap can undo it for the visualisers: they show the music,
            // not the loudness housekeeping.
            normalisation_report: Some(Arc::clone(&normalisation_factor)),
            // librespot reads this folder's tags on its own player thread
            // when the engine starts, never on the UI thread.
            local_file_directories: config.local_files.iter().cloned().collect(),
            ..PlayerConfig::default()
        };

        if config.local_files.is_some() {
            log::info!(
                "Spotify decoder: indexing the configured local-file folder before processing playback commands"
            );
        }

        let mixer_builder =
            mixer::find(Some("softvol")).ok_or_else(|| anyhow!("soft volume mixer missing"))?;
        // librespot's default curve spans 60 dB logarithmically, which puts
        // half the slider below -30 dB and every level anyone wants in its
        // top quarter. The cubic curve reaches -16 dB at the middle and -7 dB
        // at three quarters, spreading the useful range across the slider.
        let mixer = mixer_builder(MixerConfig {
            volume_ctrl: VolumeCtrl::Cubic(VolumeCtrl::DEFAULT_DB_RANGE),
            ..MixerConfig::default()
        })
        .context("unable to create the mixer")?;

        let state = Arc::new(Mutex::new(LocalState {
            volume: config.initial_volume,
            ..LocalState::default()
        }));
        let audio = AudioControl::new(config.buffer_ms);
        let (sink_builder, volume) = sink_builder(
            config,
            Arc::clone(&state),
            Arc::clone(notify),
            &mixer,
            Arc::clone(&normalisation_factor),
            Arc::clone(&audio),
        );
        let player = Player::new(player_config, session.clone(), volume, sink_builder);
        let events = player.get_player_event_channel();
        let hold = Arc::new(Mutex::new(StallHold::default()));
        tokio::spawn(run_events(
            events,
            Arc::clone(&state),
            Arc::clone(&hold),
            Arc::clone(notify),
            Arc::clone(&audio),
            Arc::downgrade(&player),
        ));
        Ok((player, mixer, state, audio, hold))
    }

    /// The player and what it plays through, for the engine that replaces
    /// this one after its session dropped. Nothing stops it: the song plays
    /// on until the next engine takes it over or [`KeptPlayer::stop`].
    pub fn keep_player(&self) -> KeptPlayer {
        self.cancel_hybrid_events();
        self.kept()
    }

    fn kept(&self) -> KeptPlayer {
        KeptPlayer {
            player: Arc::clone(&self.player),
            mixer: Arc::clone(&self.mixer),
            state: Arc::clone(&self.state),
            audio: Arc::clone(&self.audio),
            hold: Arc::clone(&self.hold),
            notify: Arc::clone(&self.notify),
        }
    }

    /// Whether this engine's song stalled and is held for its pickup.
    pub fn stalled(&self) -> bool {
        lock(&self.hold).held()
    }

    /// Pauses or plays a held stalled song on its own player: its session
    /// is going, and the pickup keeps the listener's choice. False when
    /// nothing is held.
    pub fn toggle_held(&self) -> bool {
        self.stalled() && self.kept().toggle()
    }

    /// Ends the session a stalled song is held on, so the backend's
    /// reconnect picks the song up on a new one. The decoder is paused
    /// first: when librespot gives up on the fetch it must not skip the
    /// song, nor play on behind the pickup. An invalid session is a dropped
    /// one to Connect, which keeps the playback, queue and all, to restore.
    pub fn end_stalled_session(&self) {
        self.player.pause();
        self.session.shutdown();
    }

    /// Gives up the session of a stall that has not ended in time: whenever
    /// a hung socket lets it end, it ends without a word, and the engine
    /// that replaces this one owns the player.
    pub fn abandon_session(&self) {
        self.closing.store(true, Ordering::SeqCst);
        self.over.store(true, Ordering::SeqCst);
        self.session.shutdown();
    }

    /// Too many stalls: the held song is paused where it stopped, for the
    /// listener to play again, and its hung session is ended like any
    /// stalled one. Spirc goes with the session, so librespot's own give-up
    /// on the fetch cannot skip to the next song, and the reconnect picks
    /// the song up paused on a fresh session, where play plays it.
    pub fn give_up_stall(&self) {
        let snapshot = {
            let mut hold = lock(&self.hold);
            let mut state = lock(&self.state);
            give_up_held(&mut state, &mut hold);
            state.clone()
        };
        self.note_output_choice(Wanted::playing(false));
        (self.notify)(EngineEvent::State(snapshot));
        self.end_stalled_session();
    }

    /// Whether this engine's session is over or going: anything loaded on
    /// it now fails for the session, not for the song.
    pub fn session_down(&self) -> bool {
        self.over.load(Ordering::SeqCst) || self.session.is_invalid()
    }

    /// Whether the player still plays only what a dropped session left it:
    /// nothing has been loaded or picked up through this engine yet.
    pub fn carrying(&self) -> bool {
        self.carrying.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn stop_carrying(&self) {
        self.carrying
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    /// Playback state to resume after replacing this engine.
    pub fn interrupted(&self) -> Option<Interrupted> {
        let ended = self
            .interrupted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        ended.or_else(|| {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .interrupted()
        })
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    /// What this engine is heard at, kept past the engine itself: the next
    /// engine starts there.
    pub(crate) fn heard(&self) -> Heard {
        Heard {
            state: Arc::clone(&self.state),
        }
    }

    /// Applies a level set here to the mixer and the state at once, so the
    /// engine is heard at it from now on. Connect is told on release, not
    /// while the slider is still moving.
    fn note_volume(&self, volume: u16, preview: bool) -> Result<()> {
        self.mixer.set_volume(volume);
        self.state.lock().unwrap_or_else(|p| p.into_inner()).volume = volume;
        if !preview {
            self.spirc.set_volume(volume)?;
        }
        Ok(())
    }

    /// Whether Spotify classifies this album as an EP in its internal metadata.
    pub(crate) async fn album_is_ep(&self, album_uri: &str) -> Result<bool> {
        let uri = SpotifyUri::from_uri(album_uri).context("invalid album URI")?;
        let album = MetadataAlbum::get(&self.session, &uri)
            .await
            .context("album metadata")?;
        Ok(album.album_type == AlbumType::EP)
    }

    /// Spotify's own transcription of a track, as the raw JSON its clients
    /// read; `Ok(None)` when Spotify has none, an error when asking failed.
    pub async fn lyrics_json(&self, track_uri: &str) -> Result<Option<serde_json::Value>> {
        let Some(id) = track_uri
            .strip_prefix("spotify:track:")
            .and_then(|id| SpotifyId::from_base62(id).ok())
        else {
            return Ok(None);
        };
        match self.session.spclient().get_lyrics(&id).await {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
            Err(error) if error.kind == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(anyhow!("spotify lyrics: {error}")),
        }
    }

    /// Account playlist tree in Spotify order, including folder markers,
    /// and which of its playlists the account may add songs to.
    pub async fn rootlist(&self) -> Result<Rootlist> {
        let mut uris = Vec::new();
        let mut editable = std::collections::BTreeSet::new();
        for contents in crate::session_reads::rootlist(&self.session).await? {
            editable.extend(editable_uris(&contents));
            uris.extend(contents.items.into_iter().filter_map(|item| item.uri));
        }
        Ok(Rootlist {
            entries: parse_rootlist(&uris),
            editable,
        })
    }

    /// The streaming session, for reads that need no Web API quota.
    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn shutdown(&self) {
        self.cancel_hybrid_events();
        self.over.store(true, Ordering::SeqCst);
        self.shutting_down
            .store(true, std::sync::atomic::Ordering::SeqCst);
        // Nothing picks a held song up now: its stop is shown.
        lock(&self.hold).give_up();
        let _ = self.spirc.shutdown();
        self.player.stop();
    }

    /// Ends the session but leaves the player playing, for an engine that
    /// is not kept while the song it carries is (#268).
    pub fn close_session(&self) {
        self.closing
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.over.store(true, Ordering::SeqCst);
        let _ = self.spirc.shutdown();
    }

    pub fn resume_point(&self) -> Option<PlaybackResume> {
        if let Some(snapshot) = self.spirc.disconnected_playback() {
            return Some(PlaybackResume::Session(snapshot));
        }
        self.interrupted().map(|interrupted| {
            PlaybackResume::Track(LoadSpec {
                uris: vec![interrupted.uri],
                position_ms: interrupted.position_ms,
                play: interrupted.playing,
                ..LoadSpec::default()
            })
        })
    }

    pub fn resume(&self, resume: PlaybackResume) -> Result<()> {
        // A carried song is picked up where it has got to, playing or
        // paused as it is now, not where the session dropped: the player
        // already has it, so the restore only lines its decoder up.
        let now = self.carrying().then(|| self.keep_player().now()).flatten();
        self.stop_carrying();
        match resume_from(resume, now.as_ref()) {
            PlaybackResume::Session(snapshot) => {
                self.spirc.restore_playback(snapshot).map_err(Into::into)
            }
            PlaybackResume::Track(spec) => self.send_command(PlayerCommand::Load(spec)),
        }
    }

    pub fn command(&self, command: PlayerCommand) -> Result<()> {
        if self.audio.spotify_inhibited()
            && let PlayerCommand::Load(spec) = &command
        {
            spec.validate()?;
        }

        if matches!(command, PlayerCommand::Load(_) | PlayerCommand::Transfer) {
            self.cancel_hybrid_events();
        }
        if matches!(command, PlayerCommand::Load(_) | PlayerCommand::Transfer) {
            // Something else chosen replaces the song a dropped session left.
            self.stop_carrying();
        }
        if chooses_song(&command) {
            lock(&self.hold).forget_recovery();
        }
        let interrupts_audio = command_interrupts_audio(
            &self.state.lock().unwrap_or_else(|p| p.into_inner()),
            &command,
        );
        let load_started = matches!(&command, PlayerCommand::Load(_)).then(Instant::now);
        if load_started.is_some() {
            log::debug!(
                "Playback timing: engine load command start after {} ms",
                clicked_ago_ms()
            );
        }
        if interrupts_audio {
            if matches!(&command, PlayerCommand::Load(_)) {
                self.audio.interrupt_for_load();
            } else {
                self.audio.interrupt();
            }
        }
        let spotify_load = matches!(command, PlayerCommand::Load(_));
        let was_inhibited = self.audio.spotify_inhibited();
        if spotify_load {
            log::info!(
                "Spotify playback: queueing Connect load; releasing_output_inhibition={was_inhibited}"
            );
            self.audio.inhibit_spotify(false);
        }
        let result = self.send_command(command);
        if let Some(started) = load_started {
            log::debug!(
                "Playback timing: engine load command sent in {} ms (click {} ms)",
                started.elapsed().as_millis(),
                clicked_ago_ms()
            );
        }
        if spotify_load && result.is_err() && was_inhibited {
            self.audio.inhibit_spotify(true);
        }
        if interrupts_audio && result.is_err() {
            self.audio.stopped();
        }
        result
    }

    fn cancel_hybrid_events(&self) {
        self.hybrid_active.store(false, Ordering::SeqCst);
        if let Some(task) = self
            .hybrid_events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            task.abort();
        }
    }

    /// Disconnect Connect and acknowledge the decoder's stop before an
    /// external producer may claim its output. Runs only on the runtime.
    pub async fn stop_for_handoff(&self) -> Result<()> {
        self.audio.inhibit_spotify(true);
        self.cancel_hybrid_events();
        // Another player takes the output: a stalled Connect song is let go,
        // not picked up behind it, and its stop is shown.
        lock(&self.hold).give_up();
        // Decoder activity is not Connect activity: a hybrid Spotify child
        // plays directly while Spirc is inactive. Never activate Connect just
        // to disconnect it, or wait for an ack it cannot emit while inactive.
        let active = self
            .spirc
            .watch_cluster_state()
            .borrow()
            .active_device_id
            .as_deref()
            == Some(self.device_id.as_str());
        disconnect_for_handoff(
            active,
            self.audio.spotify_inhibited(),
            |pause| self.spirc.disconnect(pause).map_err(Into::into),
            self.player.get_player_event_channel(),
            Duration::from_millis(500),
        )
        .await;
        self.stop_decoder().await?;
        log::debug!("Playback handoff: decoder stopped; Spotify output inhibited");
        Ok(())
    }

    async fn stop_decoder(&self) -> Result<()> {
        self.cancel_hybrid_events();
        // A switch discards the queued audio instead of playing it out.
        self.audio.interrupt_output();
        self.player.stop();
        // Player processes commands in order. Subscribing after Stop and
        // requesting an unchanged volume echo is a barrier even when the
        // decoder was already stopped, which emits no Stopped event. Without
        // it, the old song's last events could be credited to the next one.
        // Commands are quick, so this costs milliseconds, not the deadline.
        let mut events = self.player.get_player_event_channel();
        let volume = self.state.lock().unwrap_or_else(|p| p.into_inner()).volume;
        self.player.emit_volume_changed_event(volume);
        tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(event) = events.recv().await {
                if matches!(event, PlayerEvent::VolumeChanged { .. }) {
                    return Ok(());
                }
            }
            anyhow::bail!("Spotify's decoder stopped responding")
        })
        .await
        .context("Spotify did not acknowledge stopping")?
    }

    /// Explicit single-item list: Spirc has no context to resolve or autoplay.
    /// Stop acknowledgement also drains the previous play request before the
    /// tagged observer subscribes, including an A, B, A sequence.
    pub async fn hybrid_load(
        &self,
        tag: PlaybackTag,
        spec: LoadSpec,
        notify: Notify,
    ) -> Result<()> {
        let track = spec.hybrid_track()?;
        self.stop_for_handoff().await?;
        if self.session_down() {
            // Loaded now, the child would fail at once for the session and
            // be retried against it again. The engine that replaces this
            // one says Interrupted when it is ready, which loads the row's
            // latest intent there.
            log::info!(
                "Spotify playback: the session is down; the hybrid child waits for the next one"
            );
            return Ok(());
        }
        // A child is never the Connect song: the stall watch stands down
        // until the app loads through Connect again.
        self.hybrid_active.store(true, Ordering::SeqCst);
        let events = self.player.get_player_event_channel();
        let expected = spec.uris.first().cloned().context("Missing hybrid track")?;
        // Spirc's from_tracks creates a synthetic context and still resolves
        // autoplay when SessionConfig enables it. Keep Spirc detached and
        // give the decoder exactly this list's sole track instead.
        self.audio.inhibit_spotify(false);
        // The row's own answer for whether the song plays when the device
        // that was taken comes back.
        self.note_output_choice(Wanted::playing(spec.play));
        log::info!(
            "Spotify playback: loading hybrid child generation={}",
            tag.generation
        );
        log::debug!(
            "Playback timing: engine hybrid load start after {} ms",
            clicked_ago_ms()
        );
        let started = Instant::now();
        self.player.load(track, spec.play, spec.position_ms);
        log::debug!(
            "Playback timing: engine hybrid load sent in {} ms (click {} ms)",
            started.elapsed().as_millis(),
            clicked_ago_ms()
        );
        let session = self.session.clone();
        let over = Arc::clone(&self.over);
        let session_down = move || over.load(Ordering::SeqCst) || session.is_invalid();
        let task = tokio::spawn(run_hybrid_events(
            events,
            expected,
            tag,
            notify,
            session_down,
        ));
        *self.hybrid_events.lock().unwrap_or_else(|p| p.into_inner()) = Some(task.abort_handle());
        Ok(())
    }

    pub fn hybrid_transport(&self, playing: bool) {
        // The listener chose: Spotify's device wait follows their answer, and
        // the output message has been answered.
        self.note_output_choice(Wanted::playing(playing));
        if playing {
            self.player.play();
        } else {
            self.player.pause();
        }
    }

    pub fn hybrid_seek(&self, position_ms: u32) {
        self.player.seek(position_ms);
    }

    pub fn preload(&self, uri: &str) -> Result<()> {
        self.player.preload(SpotifyUri::from_uri(uri)?);
        Ok(())
    }

    /// The listener's choice reaches the output wait, which a device that was
    /// taken may be holding: a pause stops the retries, a play keeps them, and
    /// the loss that showed the device message has been answered, so the next
    /// one speaks again.
    fn note_output_choice(&self, wanted: Wanted) {
        self.audio.choose_output(wanted);
        forget_output_message(&self.state, &self.notify);
    }

    fn send_command(&self, command: PlayerCommand) -> Result<()> {
        match &command {
            PlayerCommand::Toggle => {
                let playing = self
                    .state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .playback
                    == Playback::Playing;
                self.note_output_choice(Wanted::playing(!playing));
            }
            PlayerCommand::Load(spec) => self.note_output_choice(Wanted::playing(spec.play)),
            _ => {}
        }
        let spirc = &self.spirc;
        match command {
            PlayerCommand::Toggle => spirc.play_pause()?,
            PlayerCommand::Next => spirc.next()?,
            PlayerCommand::Previous => spirc.prev()?,
            PlayerCommand::ClearQueue => spirc.clear_queue()?,
            PlayerCommand::AddToQueue(uri) => spirc.add_to_queue(SpotifyUri::from_uri(&uri)?)?,
            PlayerCommand::JumpNextQueue {
                skipped,
                chosen,
                fallback_steps,
            } => {
                let next_tracks = spirc.watch_queue_list().borrow().next_tracks.clone();
                match plan_queue_jump(&next_tracks, &skipped, &chosen, fallback_steps) {
                    QueueJump::Remove(removals) => {
                        // Each removal takes the first visible next track,
                        // which is then the next song passed over.
                        for uri in removals {
                            spirc.remove_next_track(0, uri)?;
                        }
                        spirc.next()?;
                    }
                    QueueJump::Steps(steps) => {
                        for _ in 0..steps {
                            spirc.next()?;
                        }
                    }
                }
            }
            PlayerCommand::Seek(position_ms) => spirc.set_position_ms(position_ms)?,
            PlayerCommand::Volume(volume) => self.note_volume(volume, false)?,
            PlayerCommand::VolumePreview(volume) => self.note_volume(volume, true)?,
            PlayerCommand::Shuffle(enabled) => spirc.shuffle(enabled)?,
            PlayerCommand::Repeat(mode) => match mode {
                RepeatMode::Off => {
                    spirc.repeat_track(false)?;
                    spirc.repeat(false)?;
                }
                RepeatMode::Context => {
                    spirc.repeat_track(false)?;
                    spirc.repeat(true)?;
                }
                RepeatMode::Track => {
                    spirc.repeat(false)?;
                    spirc.repeat_track(true)?;
                }
            },
            PlayerCommand::Transfer => spirc.transfer(None)?,
            PlayerCommand::Load(spec) => {
                let playing_track = spec
                    .offset_uri
                    .clone()
                    .map(PlayingTrack::Uri)
                    .or_else(|| spec.offset_index.map(PlayingTrack::Index));
                // A load resets librespot's options, including repeat. Pass
                // the user's preference even when shuffle is off.
                let repeat = self.state.lock().unwrap_or_else(|p| p.into_inner()).repeat;
                let context_options = Some(spec.context_options(repeat));
                let options = LoadRequestOptions {
                    start_playing: spec.play,
                    seek_to: spec.position_ms,
                    playing_track,
                    context_options,
                };
                let request = if let Some(context) = spec.context_uri {
                    LoadRequest::from_context_uri(context, options)
                } else if !spec.uris.is_empty() {
                    LoadRequest::from_tracks(spec.uris, options)
                } else {
                    anyhow::bail!("nothing to play");
                };
                spirc.activate()?;
                spirc.load(request)?;
            }
        }
        Ok(())
    }
}

/// The output gate is already closed. Connect's ack is best effort because
/// the pinned fork emits it only after network notification succeeds.
async fn disconnect_for_handoff(
    active: bool,
    output_closed: bool,
    disconnect: impl FnOnce(bool) -> Result<()>,
    mut events: tokio::sync::mpsc::UnboundedReceiver<PlayerEvent>,
    wait: Duration,
) {
    if !active {
        log::debug!("Playback handoff: Connect already inactive; stopping decoder directly");
        return;
    }
    // The ordered decoder Stop below owns transport. A queued Disconnect
    // can run after this timeout and after the next hybrid Spotify Load;
    // asking Spirc to pause then would pause that replacement instead.
    if let Err(error) = disconnect(false) {
        log::warn!("Playback handoff: Connect disconnect unavailable ({error}); output inhibited");
        return;
    }
    if output_closed {
        // Nothing the disconnect says can reach the speakers, so the next
        // owner need not wait for its network round trip.
        log::debug!("Playback handoff: output gate closed; not waiting for Connect's ack");
        return;
    }
    let acknowledged = tokio::time::timeout(wait, async {
        while let Some(event) = events.recv().await {
            if matches!(event, PlayerEvent::SessionDisconnected { .. }) {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    if !acknowledged {
        log::warn!(
            "Playback handoff: no Connect disconnect acknowledgement; continuing with output inhibited"
        );
    }
}

/// What to pick up: `resume` as it was when the session dropped, or where a
/// song the player carried through the reconnect is `now`.
fn resume_from(resume: PlaybackResume, now: Option<&Interrupted>) -> PlaybackResume {
    let Some(now) = now else {
        return resume;
    };
    match resume {
        PlaybackResume::Session(snapshot) => {
            PlaybackResume::Session(Arc::new(snapshot.at_position(now.position_ms, now.playing)))
        }
        PlaybackResume::Track(mut spec) => {
            if spec.uris.first() == Some(&now.uri) {
                spec.position_ms = now.position_ms;
                spec.play = now.playing;
            }
            PlaybackResume::Track(spec)
        }
    }
}

/// The session is gone. librespot's player does not stop with it, so a
/// song playing or paused stays as it is until the next session takes it
/// over or the player is stopped (#268); a shutdown asked for stops it. A
/// `held` stalled song keeps showing as loading where it stopped, for the
/// pickup on the next session.
fn session_ended(state: &mut LocalState, shut_down: bool, held: bool) {
    state.connected = false;
    if held && !shut_down {
        return;
    }
    if shut_down || !matches!(state.playback, Playback::Playing | Playback::Paused) {
        state.playback = Playback::Stopped;
        state.loading = false;
        state.position_at = None;
    }
}

fn command_interrupts_audio(state: &LocalState, command: &PlayerCommand) -> bool {
    state.playback == Playback::Playing
        && matches!(
            command,
            PlayerCommand::Next
                | PlayerCommand::Previous
                | PlayerCommand::JumpNextQueue { .. }
                | PlayerCommand::Load(_)
        )
}

/// The hidden entry librespot puts in its next tracks where a repeating
/// context starts over. Removals count past it and `Next` steps over it, so
/// it is no row of the queue.
const QUEUE_DELIMITER_URI: &str = "spotify:delimiter";

/// How the player reaches a queue row further down.
enum QueueJump {
    /// Take these out of the next tracks, each then the first one shown,
    /// and one `Next` plays the chosen song.
    Remove(Vec<SpotifyUri>),
    /// Press `Next` this many times.
    Steps(usize),
}

/// Finds the chosen row in the player's own next tracks, leaving out
/// librespot's hidden delimiters. Where they begin with every skipped row,
/// in order, and then the chosen one, it is there; otherwise, as when
/// another device queued a song in between, it is the first song the chosen
/// row may be. The songs before it are taken out by the URI the player holds
/// for each, which librespot compares written out again with its own; when
/// one would not compare equal, a `Next` per song reaches it instead. A
/// chosen song the player does not hold yet takes `fallback_steps` Nexts.
fn plan_queue_jump(
    next_tracks: &[String],
    skipped: &[Vec<String>],
    chosen: &[String],
    fallback_steps: usize,
) -> QueueJump {
    let visible: Vec<&String> = next_tracks
        .iter()
        .filter(|uri| *uri != QUEUE_DELIMITER_URI)
        .collect();
    let follows_shown = visible
        .get(skipped.len())
        .is_some_and(|live| chosen.contains(live))
        && skipped
            .iter()
            .zip(&visible)
            .all(|(candidates, live)| candidates.contains(live));
    let at = if follows_shown {
        Some(skipped.len())
    } else {
        visible.iter().position(|live| chosen.contains(live))
    };
    let Some(at) = at else {
        let steps = fallback_steps.max(1);
        log::info!(
            "the chosen song is not among the player's next tracks; skipping {steps} rows one at a time"
        );
        return QueueJump::Steps(steps);
    };
    if !follows_shown {
        log::info!(
            "the player's next tracks differ from the queue shown; the chosen song is {at} songs down"
        );
    }
    let removals: Option<Vec<SpotifyUri>> = visible[..at]
        .iter()
        .map(|live| {
            let uri = SpotifyUri::from_uri(live).ok()?;
            (uri.to_uri() == **live).then_some(uri)
        })
        .collect();
    match removals {
        Some(removals) => QueueJump::Remove(removals),
        None => {
            log::info!(
                "a song passed over cannot be taken out by its URI; skipping {} songs one at a time",
                at + 1
            );
            QueueJump::Steps(at + 1)
        }
    }
}

/// Builds the audio sink and chooses where volume is applied.
///
/// The default sink opens the device on playback and reports errors instead
/// of panicking. It applies volume at output so changes affect queued audio.
/// It is the only sink: librespot's own backends are not built in.
type SinkAndVolume = (
    Box<dyn FnOnce() -> Box<dyn Sink> + Send>,
    Box<dyn VolumeGetter + Send>,
);

fn sink_builder(
    config: &EngineConfig,
    state: Arc<Mutex<LocalState>>,
    notify: Notify,
    mixer: &Arc<dyn Mixer>,
    normalisation: Arc<std::sync::atomic::AtomicU64>,
    audio: Arc<AudioControl>,
) -> SinkAndVolume {
    let device = config.audio_device.clone();
    let buffer_ms = config.buffer_ms;
    let tap = Arc::clone(&config.tap);
    let beats = Arc::clone(&config.beats);
    let eq = Arc::clone(&config.eq);
    let notify_device = Arc::clone(&notify);
    let report: ErrorHook = Arc::new(move |message: String| {
        let snapshot = {
            let mut current = state.lock().unwrap_or_else(|p| p.into_inner());
            current.error = Some(message);
            current.clone()
        };
        notify(EngineEvent::State(snapshot));
    });
    let saved: DeviceHook = Arc::new(move |name, id| {
        notify_device(EngineEvent::AudioDevice {
            name,
            id: id.as_str().to_string(),
        });
    });
    let volume = mixer.get_soft_volume();
    // The output applies volume to queued audio. The wrapper reads the same
    // value to calculate the pre-volume limiter ceiling.
    let ceiling = mixer.get_soft_volume();
    let external_ceiling = mixer.get_soft_volume();
    let normalise_external = config.normalisation;
    let loudness_directory = config.volume_dir.join("loudness");
    let initialized_at = Instant::now();
    (
        Box::new(move || {
            let sink = Arc::new(Mutex::new(
                RodioSink::new(device, report, volume, buffer_ms, Arc::clone(&audio))
                    .on_device(saved),
            ));
            // The engine's retry opens this output itself after a loss,
            // without waiting for librespot to write again.
            audio.watch_output(&sink);
            let external = crate::sink::ExternalPcm {
                sink: Arc::clone(&sink),
                control: Arc::clone(&audio),
                tap: Arc::clone(&tap),
                beats: Arc::clone(&beats),
                volume: external_ceiling,
                eq: crate::eq::Processor::new(Arc::clone(&eq)),
                limiter: crate::limiter::Limiter::new(f64::from(librespot_playback::SAMPLE_RATE)),
                loudness: crate::loudness::Processor::new(
                    normalise_external,
                    Some(&loudness_directory),
                ),
            };
            let spotify = Box::new(Tapped::new(
                Box::new(crate::sink::LockedSink(sink)),
                Arc::clone(&audio),
                tap,
                ceiling,
                false,
                eq,
                normalisation,
            ));
            let shared = crate::sink::SharedSink::new(spotify, external, audio);
            log::info!(
                "Spotify decoder: initialized shared output after {} ms",
                initialized_at.elapsed().as_millis()
            );
            Box::new(shared) as Box<dyn Sink>
        }),
        Box::new(NoOpVolume),
    )
}

/// Spawns the task that brings the music back after a device goes away,
/// taking over from the session's own so two do not open the device at once.
fn spawn_device_recovery(
    player: Weak<Player>,
    audio: Arc<AudioControl>,
    state: Arc<Mutex<LocalState>>,
    notify: Notify,
) {
    let task = tokio::spawn(device_recovery(player, Arc::clone(&audio), state, notify));
    audio.own_recovery(task.abort_handle());
}

/// Waits for the output device to come back, then plays on from where the
/// music stopped.
///
/// A write that finds the device gone pauses librespot, which is what the
/// song needs: it would otherwise run on silently to its end. But nothing
/// would try the device again, because the sink only opens it while librespot
/// is writing, so this task owns the retries: quickly at first, then every
/// few seconds, until the app that took the speakers lets go or Windows moves
/// the default output to another device. Every attempt runs off the runtime,
/// because asking the sound system waits, and sleeps in between, so nothing
/// spins.
async fn device_recovery(
    player: Weak<Player>,
    audio: Arc<AudioControl>,
    state: Arc<Mutex<LocalState>>,
    notify: Notify,
) {
    loop {
        audio.wait_for_output_loss().await;
        while let Some(delay) = audio.next_output_attempt() {
            tokio::time::sleep(delay).await;
            if !audio.output_waiting() {
                // The listener paused, or the sink opened the device itself
                // while librespot was still being written to.
                break;
            }
            let attempt = Arc::clone(&audio);
            match tokio::task::spawn_blocking(move || attempt.reopen_output()).await {
                Ok(Ok(())) => {}
                // Still busy: said once already, and the schedule goes on.
                Ok(Err(error)) => {
                    log::debug!("the audio output is still not available: {error}");
                    continue;
                }
                // Opening panicked. Retrying cannot help, and holding the
                // song would spin this loop.
                Err(error) => {
                    log::error!("opening the audio output again failed: {error}");
                    break;
                }
            }
            // Opening asks the sound system and takes a moment: the listener
            // may have paused, or another engine taken the output, since.
            let play = audio.recovered_output() && !audio.spotify_inhibited();
            forget_output_message(&state, &notify);
            if play && let Some(player) = player.upgrade() {
                // librespot paused for the lost write: the song carries on
                // from the position it stopped at.
                player.play();
            }
            break;
        }
        // Whatever ended the wait, the next failure starts a fresh schedule
        // and wakes this loop again.
        audio.end_output_wait();
    }
}

/// The loss has been answered: the interface stops showing the device
/// message, so a later loss says so again.
fn forget_output_message(state: &Mutex<LocalState>, notify: &Notify) {
    let snapshot = {
        let mut current = state.lock().unwrap_or_else(|p| p.into_inner());
        if !current.error.as_deref().is_some_and(is_output_message) {
            return;
        }
        current.error = None;
        current.clone()
    };
    notify(EngineEvent::State(snapshot));
}

/// Whether an engine error is about the output device rather than a song.
fn is_output_message(error: &str) -> bool {
    error == crate::sink::NO_DEVICE || error == crate::sink::OUTPUT_INTERRUPTED
}

/// What an engine is heard at, for the engine that replaces it.
#[derive(Clone)]
pub(crate) struct Heard {
    state: Arc<Mutex<LocalState>>,
}

impl Heard {
    /// The level set last, which the state holds exactly: a level set here
    /// goes into the state with the mixer, and Connect reports every other
    /// change of the level.
    pub(crate) fn level(&self) -> u16 {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).volume
    }

    /// An engine heard at `volume`, for tests that have no engine.
    #[cfg(test)]
    pub(crate) fn at(volume: u16) -> Self {
        Self {
            state: Arc::new(Mutex::new(LocalState {
                volume,
                ..LocalState::default()
            })),
        }
    }
}

async fn run_events(
    mut events: tokio::sync::mpsc::UnboundedReceiver<PlayerEvent>,
    state: Arc<Mutex<LocalState>>,
    hold: Arc<Mutex<StallHold>>,
    notify: Notify,
    audio: Arc<AudioControl>,
    player: std::sync::Weak<Player>,
) {
    let mut play_request_id = None;
    while let Some(event) = events.recv().await {
        if let PlayerEvent::PlayRequestIdChanged {
            play_request_id: next,
        } = &event
        {
            play_request_id = Some(*next);
            lock(&hold).follow_request(*next);
            // Connect can still replace a detached player. Stop that decoder
            // while the independent output gate keeps every packet silent.
            if let Some(player) = player.upgrade() {
                audio.while_spotify_inhibited(|| player.stop());
            }
            continue;
        }
        if let (Some(current), Some(incoming)) = (play_request_id, event_request_id(&event))
            && current != incoming
        {
            continue;
        }
        match &event {
            PlayerEvent::Playing {
                play_request_id, ..
            } => {
                log::info!("Spotify decoder: playing request={play_request_id}");
                log::debug!("Playback timing: first sound after {} ms", clicked_ago_ms());
            }
            PlayerEvent::Loading {
                play_request_id, ..
            } => log::debug!("Spotify decoder: loading request={play_request_id}"),
            PlayerEvent::Paused {
                play_request_id, ..
            } => log::debug!("Spotify decoder: paused request={play_request_id}"),
            PlayerEvent::Stopped {
                play_request_id, ..
            } => log::debug!("Spotify decoder: stopped request={play_request_id}"),
            _ => {}
        }
        audio.handle_player_event(&event);
        // The retry that opens a taken device follows the decoder too: a song
        // that plays again carries on when the device is back, and a pause
        // from elsewhere ends the waiting.
        audio.note_output_event(&event);
        let (snapshot, recovered) = {
            let mut hold = lock(&hold);
            let mut current = state.lock().unwrap_or_else(|p| p.into_inner());
            apply_watched(&mut current, &mut hold, event)
        };
        if let Some(snapshot) = snapshot {
            notify(EngineEvent::State(snapshot));
        }
        if recovered {
            log::info!("Spotify playback: sounding again after a stall");
            notify(EngineEvent::StallRecovered);
        }
    }
}

/// Applies a player event unless it is a held stalled request's last words.
/// Returns the state to show, if it changed, and whether the song sounding
/// now recovers a stall.
fn apply_watched(
    state: &mut LocalState,
    hold: &mut StallHold,
    event: PlayerEvent,
) -> (Option<LocalState>, bool) {
    if hold.hides(&event) {
        return (None, false);
    }
    let sounds = matches!(event, PlayerEvent::Playing { .. });
    let snapshot = apply_event(state, event).then(|| state.clone());
    (snapshot, sounds && hold.take_recovery())
}

async fn run_hybrid_events(
    mut events: tokio::sync::mpsc::UnboundedReceiver<PlayerEvent>,
    expected: String,
    tag: PlaybackTag,
    notify: Notify,
    session_down: impl Fn() -> bool,
) {
    let mut request = None;
    let mut state = LocalState::default();
    let mut ended = false;
    while let Some(event) = events.recv().await {
        if let PlayerEvent::PlayRequestIdChanged { play_request_id } = &event {
            if request.is_some_and(|current| current != *play_request_id) {
                notify(EngineEvent::Hybrid {
                    tag,
                    event: HybridEvent::Interrupted,
                });
                break;
            }
            request = Some(*play_request_id);
            continue;
        }
        if request.is_none() || event_request_id(&event).is_some_and(|id| Some(id) != request) {
            continue;
        }
        if let PlayerEvent::TrackChanged { audio_item } = &event
            && local_track(audio_item).uri != expected
        {
            continue;
        }
        if let PlayerEvent::EndOfTrack { track_id, .. }
        | PlayerEvent::Stopped { track_id, .. }
        | PlayerEvent::Unavailable { track_id, .. }
        | PlayerEvent::AudioKeyUnavailable { track_id, .. } = &event
            && track_id.to_uri() != expected
        {
            continue;
        }
        // The pinned Spirc still handles EOF while inactive. Its empty queue
        // sends Stop to this decoder. Do not expose completion (and allow B's
        // Load) until that Stop has actually been processed for A. Explicit
        // handoffs cancel this observer before sending their own Stop.
        if matches!(event, PlayerEvent::EndOfTrack { .. }) {
            ended = true;
            continue;
        }
        if ended {
            if matches!(&event, PlayerEvent::Stopped { track_id, .. } if track_id.to_uri() == expected)
            {
                notify(EngineEvent::Hybrid {
                    tag,
                    event: HybridEvent::EndOfTrack,
                });
                break;
            }
            continue;
        }
        if matches!(event, PlayerEvent::Stopped { .. }) {
            // A cluster disconnect already in progress can send Stop after
            // its network wait, even after our decoder barrier and Load.
            // This was not EOF or an explicit handoff (which cancels this
            // observer). Retry the same occurrence with the latest intent.
            notify(EngineEvent::Hybrid {
                tag,
                event: HybridEvent::Interrupted,
            });
            break;
        }
        let completion = match &event {
            // A fetch that failed because the session went down says nothing
            // about the song: the same occurrence is tried again, on the
            // session that replaces this one, instead of being skipped as a
            // song Spotify plays only in its own player.
            PlayerEvent::Unavailable { .. } | PlayerEvent::AudioKeyUnavailable { .. }
                if session_down() =>
            {
                log::info!("Spotify playback: a child failed while the session was down; retrying");
                Some(HybridEvent::Interrupted)
            }
            PlayerEvent::Unavailable { .. } => {
                Some(HybridEvent::Failed(SPOTIFY_TRACK_UNAVAILABLE.into()))
            }
            PlayerEvent::AudioKeyUnavailable { .. } => {
                Some(HybridEvent::Failed(AUDIO_KEY_REFUSED.into()))
            }
            _ => None,
        };
        if let Some(event) = completion {
            notify(EngineEvent::Hybrid { tag, event });
            break;
        }
        if matches!(event, PlayerEvent::Playing { .. }) {
            log::debug!(
                "Playback timing: first sound after {} ms (mixed)",
                clicked_ago_ms()
            );
        }
        if apply_event(&mut state, event) {
            notify(EngineEvent::Hybrid {
                tag,
                event: HybridEvent::State(Box::new(state.clone())),
            });
        }
    }
}

fn set<T: PartialEq>(target: &mut T, value: T) -> bool {
    if *target == value {
        false
    } else {
        *target = value;
        true
    }
}

/// Reports a replay's start position as a seek, once.
fn start_replay(state: &mut LocalState) -> bool {
    if std::mem::take(&mut state.replay_pending) {
        state.seek_sequence = state.seek_sequence.wrapping_add(1);
        true
    } else {
        false
    }
}

fn apply_event(state: &mut LocalState, event: PlayerEvent) -> bool {
    match event {
        PlayerEvent::Stopped { .. } => {
            let mut changed = set(&mut state.playback, Playback::Stopped);
            changed |= set(&mut state.loading, false);
            changed |= set(&mut state.position_ms, 0);
            changed |= set(&mut state.position_at, None);
            changed
        }
        PlayerEvent::Loading { position_ms, .. } => {
            let mut changed = if state.playback == Playback::Stopped {
                set(&mut state.playback, Playback::Loading)
            } else {
                false
            };
            changed |= set(&mut state.loading, true);
            changed |= set(&mut state.position_ms, position_ms);
            changed |= set(&mut state.position_at, None);
            changed |= set(&mut state.error, None);
            changed
        }
        PlayerEvent::Playing { position_ms, .. } => {
            set(&mut state.playback, Playback::Playing);
            set(&mut state.position_ms, position_ms);
            state.position_at = Some(Instant::now());
            state.loading = false;
            start_replay(state);
            true
        }
        PlayerEvent::Paused { position_ms, .. } => {
            let mut changed = set(&mut state.playback, Playback::Paused);
            changed |= set(&mut state.loading, false);
            changed |= set(&mut state.position_ms, position_ms);
            changed |= set(&mut state.position_at, None);
            changed | start_replay(state)
        }
        PlayerEvent::PositionCorrection { position_ms, .. }
        | PlayerEvent::PositionChanged { position_ms, .. } => {
            state.position_ms = position_ms;
            if state.playback == Playback::Playing {
                state.position_at = Some(Instant::now());
            }
            true
        }
        PlayerEvent::Seeked { position_ms, .. } => {
            state.position_ms = position_ms;
            if state.playback == Playback::Playing {
                state.position_at = Some(Instant::now());
            }
            state.seek_sequence = state.seek_sequence.wrapping_add(1);
            true
        }
        PlayerEvent::TrackChanged { audio_item } => {
            let track = local_track(&audio_item);
            state.replay_pending = state
                .track
                .as_ref()
                .is_some_and(|previous| previous.uri == track.uri);
            state.track = Some(track);
            state.error = None;
            // librespot emits this when a loaded track starts, including a
            // repeat whose URI and metadata are identical to the previous play.
            state.track_sequence = state.track_sequence.wrapping_add(1);
            true
        }
        PlayerEvent::Unavailable { track_id, .. } => {
            // A failed load never reaches Playing, so nothing else would
            // turn the spinner off.
            let mut changed = set(
                &mut state.error,
                Some(format!(
                    "This item isn't available: {}",
                    track_id.to_uri()
                )),
            );
            changed |= set(&mut state.loading, false);
            changed
        }
        PlayerEvent::AudioKeyUnavailable { .. } => {
            let mut changed = set(&mut state.error, Some(AUDIO_KEY_REFUSED.into()));
            changed |= set(&mut state.loading, false);
            changed
        }
        PlayerEvent::VolumeChanged { volume } => set(&mut state.volume, volume),
        PlayerEvent::SessionConnected { user_name, .. } => {
            let mut changed = set(&mut state.connected, true);
            changed |= set(&mut state.username, user_name);
            changed
        }
        // In librespot this event means the Connect device became inactive,
        // usually because another device took over. The engine session is
        // still alive, and `Load` activates it again before starting a track.
        PlayerEvent::SessionDisconnected { .. } => set(&mut state.active_client, String::new()),
        PlayerEvent::SessionClientChanged { client_name, .. } => {
            set(&mut state.active_client, client_name)
        }
        PlayerEvent::ShuffleChanged { shuffle } => set(&mut state.shuffle, shuffle),
        PlayerEvent::RepeatChanged { context, track } => {
            let mode = if track {
                RepeatMode::Track
            } else if context {
                RepeatMode::Context
            } else {
                RepeatMode::Off
            };
            set(&mut state.repeat, mode)
        }
        PlayerEvent::Preloading { .. }
        | PlayerEvent::TimeToPreloadNextTrack { .. }
        | PlayerEvent::EndOfTrack { .. }
        | PlayerEvent::PlayRequestIdChanged { .. }
        | PlayerEvent::AutoPlayChanged { .. }
        | PlayerEvent::FilterExplicitContentChanged { .. }
        // Only sent when `ConnectConfig::emit_set_queue_events` asks for it.
        | PlayerEvent::SetQueue { .. } => false,
    }
}

fn local_track(item: &AudioItem) -> LocalTrack {
    let (artists, album, is_episode) = match &item.unique_fields {
        UniqueFields::Track { artists, album, .. } => (
            artists
                .iter()
                .map(|artist| {
                    let uri = Some(artist.id.to_uri());
                    ArtistRef {
                        id: uri
                            .as_deref()
                            .and_then(crate::util::uri_id)
                            .map(str::to_string),
                        name: artist.name.clone(),
                        uri,
                    }
                })
                .collect(),
            album.clone(),
            false,
        ),
        UniqueFields::Episode { show_name, .. } => (
            vec![ArtistRef {
                name: show_name.clone(),
                ..ArtistRef::default()
            }],
            show_name.clone(),
            true,
        ),
        UniqueFields::Local { artists, album, .. } => (
            artists
                .iter()
                .map(|name| ArtistRef {
                    name: name.clone(),
                    ..ArtistRef::default()
                })
                .collect(),
            album.clone().unwrap_or_default(),
            false,
        ),
    };
    let mut covers: Vec<_> = item.covers.iter().collect();
    covers.sort_by_key(|cover| std::cmp::Reverse(cover.width));
    let art_url = covers.first().map(|cover| cover.url.clone());
    let art_small_url = covers
        .iter()
        .rev()
        .find(|cover| cover.width >= 64)
        .or(covers.last())
        .map(|cover| cover.url.clone());
    LocalTrack {
        uri: item.uri.clone(),
        title: item.name.clone(),
        artists,
        album,
        art_url,
        art_small_url,
        duration_ms: item.duration_ms,
        is_episode,
    }
}

/// The account's playlist tree, and what Spotify lets the account do to
/// the playlists in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rootlist {
    /// The rows in Spotify's order, folder markers included.
    pub entries: Vec<RootlistEntry>,
    /// Playlists the account may add songs to, by URI, as Spotify's own
    /// permission service decorates the rootlist. The Web API's
    /// `collaborative` flag stays false for a playlist shared by
    /// invitation, so this is the only word on those.
    pub editable: std::collections::BTreeSet<String>,
}

/// The playlists in one rootlist page the account may add songs to, read
/// from the `capabilities` Spotify puts beside each row.
pub fn editable_uris(
    contents: &librespot_protocol::playlist4_external::ListItems,
) -> impl Iterator<Item = String> + '_ {
    contents
        .items
        .iter()
        .zip(&contents.meta_items)
        .filter(|(_, meta)| meta.capabilities.can_edit_items())
        .filter_map(|(item, _)| item.uri.clone())
}

/// One row of the account's playlist tree.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RootlistEntry {
    /// A playlist, by its URI.
    Playlist(String),
    /// A folder opens; everything until its end sits inside it.
    FolderStart {
        id: String,
        name: String,
    },
    FolderEnd,
}

/// The rootlist's rows from its URIs: playlists pass through, and the
/// `start-group`/`end-group` markers Spotify brackets folders with become
/// folder rows, their names percent-decoded.
pub fn parse_rootlist(uris: &[String]) -> Vec<RootlistEntry> {
    let mut entries = Vec::new();
    let mut depth = 0usize;
    for uri in uris {
        if let Some(rest) = uri.strip_prefix("spotify:start-group:") {
            let (id, name) = match rest.split_once(':') {
                Some((id, name)) => (id.to_string(), decode_folder_name(name)),
                None => (rest.to_string(), String::new()),
            };
            entries.push(RootlistEntry::FolderStart { id, name });
            depth += 1;
        } else if uri.starts_with("spotify:end-group:") {
            if depth > 0 {
                entries.push(RootlistEntry::FolderEnd);
                depth -= 1;
            }
        } else if uri.starts_with("spotify:playlist:") {
            entries.push(RootlistEntry::Playlist(uri.clone()));
        }
    }
    // A folder Spotify never closed still closes here.
    entries.extend(std::iter::repeat_n(RootlistEntry::FolderEnd, depth));
    entries
}

/// Folder names arrive percent-encoded, with `+` for a space.
fn decode_folder_name(encoded: &str) -> String {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            // The digits are read from the bytes this loop is already
            // walking. Taking them by slicing the text instead put the end
            // of the slice two bytes past a `%`, which is inside a character
            // whenever the next one is not ASCII: a panic rather than the
            // parse error the arm below is written for, on exactly the names
            // that arm exists for.
            b'%' if i + 2 < bytes.len() => {
                let digit = |byte: u8| (byte as char).to_digit(16);
                match (digit(bytes[i + 1]), digit(bytes[i + 2])) {
                    (Some(high), Some(low)) => {
                        out.push((high << 4 | low) as u8);
                        i += 3;
                    }
                    _ => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn late_connect_disconnect_cannot_pause_the_replacement_child() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let (events_tx, events) = tokio::sync::mpsc::unbounded_channel();
        let (release, delayed) = tokio::sync::oneshot::channel();
        let playing = Arc::new(AtomicBool::new(false));
        let decoder = Arc::clone(&playing);
        let mut disconnect_task = None;
        disconnect_for_handoff(
            true,
            false,
            |pause| {
                // Model Spirc blocked on an earlier network request. Its
                // Disconnect reaches handle_pause only after the next Load.
                disconnect_task = Some(tokio::spawn(async move {
                    delayed.await.unwrap();
                    if pause {
                        decoder.store(false, Ordering::SeqCst);
                    }
                    events_tx
                        .send(PlayerEvent::SessionDisconnected {
                            connection_id: "test".into(),
                            user_name: "test".into(),
                        })
                        .ok();
                }));
                Ok(())
            },
            events,
            Duration::from_millis(1),
        )
        .await;
        // The mandatory decoder Stop barrier and replacement Load completed.
        playing.store(true, Ordering::SeqCst);
        release.send(()).unwrap();
        disconnect_task.unwrap().await.unwrap();
        assert!(playing.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn handoff_does_not_activate_or_disconnect_inactive_connect() {
        let (_sender, events) = tokio::sync::mpsc::unbounded_channel();
        disconnect_for_handoff(
            false,
            false,
            |_| panic!("inactive Connect must not receive Disconnect"),
            events,
            Duration::from_millis(10),
        )
        .await;
    }

    #[tokio::test]
    async fn handoff_continues_when_connect_never_acknowledges() {
        let (_sender, events) = tokio::sync::mpsc::unbounded_channel();
        let mut disconnected = false;
        tokio::time::timeout(
            Duration::from_secs(1),
            disconnect_for_handoff(
                true,
                false,
                |_| {
                    disconnected = true;
                    Ok(())
                },
                events,
                Duration::from_millis(10),
            ),
        )
        .await
        .expect("handoff must remain bounded even with a live, silent event channel");
        assert!(disconnected);
    }

    #[tokio::test]
    async fn a_closed_output_does_not_wait_for_connects_ack() {
        let (_sender, events) = tokio::sync::mpsc::unbounded_channel();
        let mut disconnected = false;
        tokio::time::timeout(
            Duration::from_millis(200),
            disconnect_for_handoff(
                true,
                true,
                |_| {
                    disconnected = true;
                    Ok(())
                },
                events,
                Duration::from_secs(30),
            ),
        )
        .await
        .expect("a closed output must not wait for Connect's network ack");
        assert!(disconnected);
    }

    #[tokio::test]
    async fn handoff_accepts_disconnect_ack_without_waiting_for_channel_close() {
        let (sender, events) = tokio::sync::mpsc::unbounded_channel();
        disconnect_for_handoff(
            true,
            false,
            |_| {
                sender
                    .send(PlayerEvent::SessionDisconnected {
                        connection_id: "test".into(),
                        user_name: "test".into(),
                    })
                    .unwrap();
                Ok(())
            },
            events,
            Duration::from_secs(1),
        )
        .await;
    }

    #[test]
    fn loading_another_song_keeps_repeat_with_or_without_shuffle() {
        for shuffle in [None, Some(false), Some(true)] {
            for mode in [RepeatMode::Off, RepeatMode::Context, RepeatMode::Track] {
                let mut spec = LoadSpec {
                    shuffle,
                    ..LoadSpec::default()
                };
                let LoadContextOptions::Options(options) = spec.context_options(mode) else {
                    panic!("ordinary playback must supply repeat options");
                };
                assert_eq!(options.shuffle, shuffle.unwrap_or(false));
                assert_eq!(options.repeat, mode == RepeatMode::Context);
                assert_eq!(options.repeat_track, mode == RepeatMode::Track);

                // A user's new preference wins over an older player event,
                // including turning repeat off immediately before a load.
                spec.repeat = Some(mode);
                let LoadContextOptions::Options(options) = spec.context_options(mode.next()) else {
                    panic!("ordinary playback must supply repeat options");
                };
                assert_eq!(options.repeat, mode == RepeatMode::Context);
                assert_eq!(options.repeat_track, mode == RepeatMode::Track);
            }
        }
        assert!(matches!(
            LoadSpec {
                autoplay: true,
                ..LoadSpec::default()
            }
            .context_options(RepeatMode::Context),
            LoadContextOptions::Autoplay
        ));
    }

    #[test]
    fn playback_metadata_preserves_each_artist_id_and_name() {
        use librespot_metadata::artist::{ArtistWithRole, ArtistsWithRole};

        let credits = [
            (
                "spotify:artist:0000000000000000000001",
                "Tyler, the Creator",
            ),
            ("spotify:artist:0000000000000000000002", "Guest"),
        ];
        let item = AudioItem {
            track_id: uri(),
            uri: uri().to_uri(),
            files: Default::default(),
            name: "Song".into(),
            covers: vec![],
            language: vec![],
            duration_ms: 200_000,
            is_explicit: false,
            availability: Ok(()),
            alternatives: None,
            unique_fields: UniqueFields::Track {
                artists: ArtistsWithRole(
                    credits
                        .iter()
                        .map(|(uri, name)| ArtistWithRole {
                            id: librespot_core::SpotifyUri::from_uri(uri).unwrap(),
                            name: (*name).into(),
                            role: Default::default(),
                        })
                        .collect(),
                ),
                album: "Album".into(),
                album_artists: vec![],
                popularity: 0,
                number: 1,
                disc_number: 1,
            },
        };

        let track = local_track(&item);
        assert_eq!(track.artist_names(), "Tyler, the Creator, Guest");
        assert_eq!(track.artists.len(), 2);
        for (artist, (uri, name)) in track.artists.iter().zip(credits) {
            assert_eq!(artist.id.as_deref(), crate::util::uri_id(uri));
            assert_eq!(artist.uri.as_deref(), Some(uri));
            assert_eq!(artist.name, name);
        }
    }

    #[test]
    fn the_rootlist_markers_become_folders() {
        let uris: Vec<String> = [
            "spotify:playlist:aaa",
            "spotify:start-group:f1:Late%20Night+Mix",
            "spotify:playlist:bbb",
            "spotify:playlist:ccc",
            "spotify:end-group:f1",
            "spotify:playlist:ddd",
            "spotify:start-group:f2:Open",
            "spotify:playlist:eee",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let rows = parse_rootlist(&uris);
        assert_eq!(
            rows[0],
            RootlistEntry::Playlist("spotify:playlist:aaa".into())
        );
        assert_eq!(
            rows[1],
            RootlistEntry::FolderStart {
                id: "f1".into(),
                name: "Late Night Mix".into()
            }
        );
        assert_eq!(rows[4], RootlistEntry::FolderEnd);
        // The unclosed folder still closes.
        assert_eq!(rows.last(), Some(&RootlistEntry::FolderEnd));
        assert_eq!(rows.len(), 9);
    }

    #[test]
    fn a_folder_name_with_a_bare_percent_keeps_its_percent() {
        // The decoder already has an answer for a `%` that begins no escape:
        // it keeps the `%` and moves on. That answer could not be reached
        // when the next character was multi-byte, because the two digits
        // were taken by slicing the `&str` and the second byte of a slice
        // that lands inside a character is a panic, not a parse error.
        let uris: Vec<String> = ["spotify:start-group:f1:100%25 \u{c548}\u{b155}"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            parse_rootlist(&uris)[0],
            RootlistEntry::FolderStart {
                id: "f1".into(),
                name: "100% \u{c548}\u{b155}".into()
            }
        );

        // The same shape with nothing to decode at all.
        let raw: Vec<String> = ["spotify:start-group:f2:100% \u{c548}\u{b155}"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            parse_rootlist(&raw)[0],
            RootlistEntry::FolderStart {
                id: "f2".into(),
                name: "100% \u{c548}\u{b155}".into()
            }
        );
    }

    /// A playlist shared by invitation is editable by Spotify's word in the
    /// rootlist, never by the Web API's collaborative flag.
    #[test]
    fn the_rootlist_says_which_playlists_take_songs() {
        use librespot_protocol::playlist_permission::Capabilities;
        use librespot_protocol::playlist4_external::{Item, ListItems, MetaItem};

        // #given
        let mut contents = ListItems::new();
        for (uri, can_edit) in [
            ("spotify:playlist:mine", Some(true)),
            ("spotify:playlist:theirs", Some(false)),
            ("spotify:playlist:shared", Some(true)),
            ("spotify:playlist:undecorated", None),
        ] {
            let mut item = Item::new();
            item.set_uri(uri.to_string());
            contents.items.push(item);
            let mut meta = MetaItem::new();
            if let Some(can_edit) = can_edit {
                let mut capabilities = Capabilities::new();
                capabilities.set_can_edit_items(can_edit);
                meta.capabilities = protobuf::MessageField::some(capabilities);
            }
            contents.meta_items.push(meta);
        }

        // #when
        let editable: Vec<String> = editable_uris(&contents).collect();

        // #then
        assert_eq!(
            editable,
            ["spotify:playlist:mine", "spotify:playlist:shared"]
        );
    }

    use super::*;
    use librespot_core::SpotifyUri;

    /// #268: a dropped session leaves the song playing or paused where it
    /// is, for the next session to pick up; a shutdown stops it.
    #[test]
    fn a_dropped_session_keeps_the_song_and_a_shutdown_stops_it() {
        let playing = LocalState {
            connected: true,
            playback: Playback::Playing,
            track: Some(LocalTrack {
                uri: "spotify:track:left".into(),
                ..LocalTrack::default()
            }),
            position_ms: 61_000,
            position_at: Some(Instant::now()),
            ..LocalState::default()
        };
        for playback in [Playback::Playing, Playback::Paused] {
            let mut dropped = LocalState {
                playback,
                ..playing.clone()
            };
            session_ended(&mut dropped, false, false);
            assert!(!dropped.connected);
            assert_eq!(dropped.playback, playback);
            assert!(dropped.interrupted().is_some());
        }

        let mut shut = playing.clone();
        session_ended(&mut shut, true, false);
        assert_eq!(shut.playback, Playback::Stopped);
        assert_eq!(shut.position_at, None);

        let mut loading = LocalState {
            playback: Playback::Loading,
            loading: true,
            ..playing
        };
        session_ended(&mut loading, false, false);
        assert_eq!(loading.playback, Playback::Stopped);
        assert!(!loading.loading);
    }

    /// #268: the pickup of a song the player carried through the reconnect
    /// starts where the song has got to, as it plays now; another song's
    /// pickup is left as it was.
    #[test]
    fn a_carried_song_is_picked_up_where_it_has_got_to() {
        let spec = LoadSpec {
            uris: vec!["spotify:track:left".into()],
            position_ms: 42_000,
            play: true,
            ..LoadSpec::default()
        };
        let now = Interrupted {
            uri: "spotify:track:left".into(),
            position_ms: 47_500,
            playing: false,
        };
        let PlaybackResume::Track(picked) =
            resume_from(PlaybackResume::Track(spec.clone()), Some(&now))
        else {
            panic!("a track pickup stays one");
        };
        assert_eq!((picked.position_ms, picked.play), (47_500, false));

        let elsewhere = Interrupted {
            uri: "spotify:track:other".into(),
            ..now
        };
        let PlaybackResume::Track(kept) =
            resume_from(PlaybackResume::Track(spec.clone()), Some(&elsewhere))
        else {
            panic!("a track pickup stays one");
        };
        assert_eq!(kept, spec);

        let PlaybackResume::Track(untouched) =
            resume_from(PlaybackResume::Track(spec.clone()), None)
        else {
            panic!("a track pickup stays one");
        };
        assert_eq!(untouched, spec);
    }

    /// A Connect song playing at `position_ms`, as the stall watch sees it.
    fn song_at(position_ms: u32) -> LocalState {
        LocalState {
            playback: Playback::Playing,
            connected: true,
            track: Some(LocalTrack {
                uri: uri().to_uri(),
                duration_ms: 200_000,
                ..LocalTrack::default()
            }),
            position_ms,
            position_at: Some(Instant::now()),
            track_sequence: 1,
            ..LocalState::default()
        }
    }

    /// A song held after stalling on play request `request`.
    fn held(request: u64) -> (LocalState, StallHold) {
        let mut state = song_at(61_000);
        freeze(&mut state);
        let mut hold = StallHold::default();
        hold.follow_request(request);
        hold.stall();
        (state, hold)
    }

    fn paused(request: u64, position_ms: u32) -> PlayerEvent {
        PlayerEvent::Paused {
            play_request_id: request,
            track_id: uri(),
            position_ms,
        }
    }

    fn playing(request: u64, position_ms: u32) -> PlayerEvent {
        PlayerEvent::Playing {
            play_request_id: request,
            track_id: uri(),
            position_ms,
        }
    }

    fn unavailable(request: u64) -> PlayerEvent {
        PlayerEvent::Unavailable {
            play_request_id: request,
            track_id: uri(),
        }
    }

    fn stopped(request: u64) -> PlayerEvent {
        PlayerEvent::Stopped {
            play_request_id: request,
            track_id: uri(),
        }
    }

    /// #999: a song that plays or loads and makes no progress for seven
    /// seconds is stalled, a second before librespot would skip it.
    #[test]
    fn a_quiet_player_is_taken_for_stalled_after_seven_seconds() {
        let start = Instant::now();
        let quiet = Progress::of(&song_at(30_000));
        let mut watch = StallWatch::default();
        let stalled_after = (0..=40u32)
            .find(|tick| watch.look(quiet, true, false, start + WATCH_EVERY * *tick))
            .map(|tick| WATCH_EVERY * tick);
        assert_eq!(stalled_after, Some(STALL_AFTER));

        // A song that moves on every second never stalls.
        let mut watch = StallWatch::default();
        for tick in 0..=240u32 {
            let progress = Progress::of(&song_at(30_000 + 1_000 * (tick / 4)));
            assert!(!watch.look(progress, true, false, start + WATCH_EVERY * tick));
        }

        // A load that never starts stalls just the same.
        let loading = Progress::of(&LocalState {
            playback: Playback::Loading,
            loading: true,
            ..song_at(0)
        });
        assert!(watch_armed(loading, false, false, false));
        let mut watch = StallWatch::default();
        assert!((0..=40u32).any(|tick| watch.look(
            loading,
            true,
            false,
            start + WATCH_EVERY * tick
        )));

        // A paused or stopped song is not meant to be heard.
        for playback in [Playback::Paused, Playback::Stopped] {
            let still = Progress::of(&LocalState {
                playback,
                ..song_at(30_000)
            });
            assert!(!watch_armed(still, false, false, false));
        }
        // A paused song never stalls, even while it loads.
        let paused_load = Progress::of(&LocalState {
            playback: Playback::Paused,
            loading: true,
            ..song_at(30_000)
        });
        assert!(!watch_armed(paused_load, false, false, false));
    }

    /// A slow network still makes progress, and an output being opened or
    /// waited for, or Spotify's audio keys backing off, is waiting, not a
    /// stall: each starts the count again.
    #[test]
    fn a_slow_network_an_output_or_a_key_back_off_is_not_a_stall() {
        let start = Instant::now();
        let mut watch = StallWatch::default();
        for tick in 0..=480u32 {
            let progress = Progress::of(&song_at(1_000 * (tick / 24)));
            assert!(
                !watch.look(progress, true, false, start + WATCH_EVERY * tick),
                "progress every six seconds is slow, not stalled"
            );
        }

        let audio = AudioControl::new(100);
        assert!(!stall_excused(&audio, || false));
        assert!(stall_excused(&audio, || true), "a key back-off excuses");
        audio.note_output_lost();
        assert!(
            stall_excused(&audio, || false),
            "a song held for a taken device excuses"
        );

        let quiet = Progress::of(&song_at(20_000));
        let mut watch = StallWatch::default();
        for tick in 0..=240u32 {
            assert!(!watch.look(quiet, true, true, start + WATCH_EVERY * tick));
        }
        // Once nothing excuses it, the whole seven seconds start over.
        let free = start + WATCH_EVERY * 240;
        let stalled_after = (1..=40u32)
            .find(|tick| watch.look(quiet, true, false, free + WATCH_EVERY * *tick))
            .map(|tick| WATCH_EVERY * tick);
        assert_eq!(stalled_after, Some(STALL_AFTER));
    }

    /// The watch belongs to Connect. A hybrid Spotify child, SoundCloud and
    /// YouTube (which close Spotify's output gate) have their own recovery,
    /// and a held song waits for its pickup.
    #[test]
    fn a_hybrid_child_never_arms_the_connect_watch() {
        let quiet = Progress::of(&song_at(12_000));
        assert!(watch_armed(quiet, false, false, false));
        let start = Instant::now();
        for (hybrid, inhibited, held) in [
            (true, false, false),
            (false, true, false),
            (true, true, false),
            (false, false, true),
        ] {
            let armed = watch_armed(quiet, hybrid, inhibited, held);
            assert!(!armed);
            let mut watch = StallWatch::default();
            assert!(!(0..=240u32).any(|tick| watch.look(
                quiet,
                armed,
                false,
                start + WATCH_EVERY * tick
            )));
        }

        let audio = AudioControl::new(100);
        assert!(watch_armed(quiet, false, audio.spotify_inhibited(), false));
        audio.inhibit_spotify(true);
        assert!(!watch_armed(quiet, false, audio.spotify_inhibited(), false));
    }

    /// A listener who pauses a held song gets it back paused, where it
    /// stopped: the pickup keeps their choice, and playing it again keeps
    /// the frozen position until the pickup sounds.
    #[test]
    fn a_pause_during_a_stall_is_kept_by_the_pickup() {
        let (mut state, mut hold) = held(5);
        let frozen = state.position_ms;
        assert!(frozen >= 61_000);
        assert!(state.loading);
        assert_eq!(state.position_at, None);

        assert_eq!(toggle_shown(&mut state, hold.held()), Some(false));
        assert_eq!(state.playback, Playback::Paused);
        assert!(!state.loading);
        // The torn-down session pauses and stops the decoder: last words.
        for event in [paused(5, 1_000), stopped(5)] {
            assert_eq!(apply_watched(&mut state, &mut hold, event), (None, false));
        }
        session_ended(&mut state, false, hold.held());
        assert_eq!(state.playback, Playback::Paused);

        let now = state.interrupted().expect("a held song is picked up");
        assert_eq!((now.position_ms, now.playing), (frozen, false));
        let spec = LoadSpec {
            uris: vec![uri().to_uri()],
            position_ms: 70_000,
            play: true,
            ..LoadSpec::default()
        };
        let PlaybackResume::Track(pickup) = resume_from(PlaybackResume::Track(spec), Some(&now))
        else {
            panic!("a track pickup stays one");
        };
        assert_eq!((pickup.position_ms, pickup.play), (frozen, false));

        // Played again before the pickup, it loads from the same spot.
        assert_eq!(toggle_shown(&mut state, hold.held()), Some(true));
        assert!(state.loading);
        assert_eq!(state.position_at, None);
        assert_eq!(state.position_now(), frozen);

        // A song that stalled while it loaded can be paused for its pickup.
        let mut loading = LocalState {
            playback: Playback::Loading,
            ..state.clone()
        };
        assert_eq!(toggle_shown(&mut loading, true), Some(false));
        assert_eq!(loading.playback, Playback::Paused);
    }

    /// Play pressed on a held stalled song shows at once and waits for the
    /// pickup: the decoder that was stopped on purpose, on a session that
    /// is going, is never played. A pause still reaches it.
    #[test]
    fn play_on_a_held_song_never_plays_its_stalled_decoder() {
        let (state, hold) = held(5);
        let state = Mutex::new(state);
        let mut told = Vec::new();
        let paused =
            toggle_kept(&state, hold.held(), |play| told.push(play)).expect("a held song toggles");
        assert_eq!(paused.playback, Playback::Paused);
        assert_eq!(told, [false], "a pause reaches the stalled decoder");

        let played =
            toggle_kept(&state, hold.held(), |play| told.push(play)).expect("a held song toggles");
        assert_eq!(played.playback, Playback::Playing);
        assert!(played.loading, "it shows as loading until the pickup");
        assert_eq!(played.position_at, None);
        assert_eq!(told, [false], "play never reaches the stalled decoder");

        // A song that is not held plays on its player as before.
        let free = Mutex::new(LocalState {
            playback: Playback::Paused,
            ..song_at(10_000)
        });
        let mut told = Vec::new();
        assert!(toggle_kept(&free, false, |play| told.push(play)).is_some());
        assert_eq!(told, [true]);
    }

    /// A song the listener chooses after a stall is not the stall's
    /// recovery: its first sound counts for nothing.
    #[test]
    fn a_new_song_chosen_after_a_stall_is_no_recovery() {
        for command in [
            PlayerCommand::Load(LoadSpec::default()),
            PlayerCommand::Transfer,
            PlayerCommand::Next,
            PlayerCommand::Previous,
            PlayerCommand::JumpNextQueue {
                skipped: vec![],
                chosen: vec![],
                fallback_steps: 1,
            },
        ] {
            assert!(chooses_song(&command));
        }
        for command in [
            PlayerCommand::Toggle,
            PlayerCommand::Seek(1),
            PlayerCommand::Volume(3),
        ] {
            assert!(!chooses_song(&command));
        }

        let (mut state, mut hold) = held(5);
        hold.forget_recovery();
        hold.follow_request(6);
        assert!(!hold.held(), "the listener's song ends the hold");
        let (snapshot, recovered) = apply_watched(&mut state, &mut hold, playing(6, 0));
        assert!(snapshot.is_some());
        assert!(!recovered, "the listener's song sounding is no recovery");
    }

    /// Given up after too many stalls, the song is paused where it stopped
    /// and stays held: its hung session's last words (librespot giving up
    /// on the fetch) stay hidden while that session ends, so nothing skips,
    /// and the next session picks the song up paused. Play then waits for
    /// that pickup, and its first sound is no recovery.
    #[test]
    fn giving_a_stall_up_pauses_it_for_the_next_session() {
        let (mut state, mut hold) = held(9);
        let frozen = state.position_ms;
        give_up_held(&mut state, &mut hold);
        assert_eq!(state.playback, Playback::Paused);
        assert!(!state.loading);
        assert_eq!(state.position_at, None);
        assert_eq!(state.position_ms, frozen);
        assert!(hold.held(), "the hung session's words stay hidden");
        for event in [unavailable(9), stopped(9), paused(9, 1_000)] {
            assert_eq!(apply_watched(&mut state, &mut hold, event), (None, false));
        }
        session_ended(&mut state, false, hold.held());
        assert_eq!(state.playback, Playback::Paused);

        // The next session picks it up paused, where it stopped.
        let now = state.interrupted().expect("the paused song is kept");
        assert_eq!((now.position_ms, now.playing), (frozen, false));
        let spec = LoadSpec {
            uris: vec![uri().to_uri()],
            position_ms: 1_000,
            play: true,
            ..LoadSpec::default()
        };
        let PlaybackResume::Track(pickup) = resume_from(PlaybackResume::Track(spec), Some(&now))
        else {
            panic!("a track pickup stays one");
        };
        assert_eq!((pickup.position_ms, pickup.play), (frozen, false));

        // Play before the pickup waits for it; the stalled decoder is left.
        let shown = Mutex::new(state);
        let mut told = Vec::new();
        let played = toggle_kept(&shown, hold.held(), |play| told.push(play)).unwrap();
        assert_eq!(played.playback, Playback::Playing);
        assert!(played.loading);
        assert!(told.is_empty());

        hold.follow_request(10);
        let mut state = shown.into_inner().unwrap();
        assert!(!apply_watched(&mut state, &mut hold, playing(10, frozen)).1);
    }

    /// What the stalled session says after the stall is hidden; the reload
    /// is a new play request, and everything it says shows, its own failure
    /// included. Its first sound is the stall's recovery, counted once.
    #[test]
    fn a_reload_hides_only_the_stalled_requests_last_words() {
        let (mut state, mut hold) = held(7);
        let shown = state.clone();
        for event in [
            paused(7, 1_000),
            PlayerEvent::PositionChanged {
                play_request_id: 7,
                track_id: uri(),
                position_ms: 99_000,
            },
            unavailable(7),
            stopped(7),
        ] {
            assert_eq!(apply_watched(&mut state, &mut hold, event), (None, false));
        }
        assert_eq!(state, shown);
        // Nothing tied to a request is no request's last words.
        assert!(!hold.hides(&PlayerEvent::VolumeChanged { volume: 9 }));

        hold.follow_request(8);
        assert!(!hold.held(), "the pickup ends the hold");
        let loading = PlayerEvent::Loading {
            play_request_id: 8,
            track_id: uri(),
            position_ms: shown.position_ms,
        };
        assert!(!hold.hides(&loading), "the reload's loading is not hidden");
        let (snapshot, recovered) = apply_watched(&mut state, &mut hold, loading);
        assert!(snapshot.is_none() && !recovered);
        let (snapshot, recovered) =
            apply_watched(&mut state, &mut hold, playing(8, shown.position_ms));
        assert!(snapshot.is_some());
        assert!(recovered, "the pickup sounding is the recovery");
        apply_watched(&mut state, &mut hold, paused(8, 63_000));
        assert!(
            !apply_watched(&mut state, &mut hold, playing(8, 63_000)).1,
            "counted once"
        );
        apply_watched(&mut state, &mut hold, unavailable(8));
        assert!(state.error.is_some(), "the reload's own failure shows");
    }

    /// An unavailable fetch from the request held after a stall is the
    /// torn-down session failing, not the song: no error flashes, and the
    /// song shows as loading through the session's end.
    #[test]
    fn an_unavailable_load_while_held_does_not_flash_an_error() {
        let (mut state, mut hold) = held(3);
        let shown = state.clone();
        for event in [
            unavailable(3),
            PlayerEvent::AudioKeyUnavailable {
                play_request_id: 3,
                track_id: uri(),
            },
        ] {
            assert_eq!(apply_watched(&mut state, &mut hold, event), (None, false));
        }
        assert_eq!(state.error, None);
        session_ended(&mut state, false, hold.held());
        assert_eq!(state.playback, Playback::Playing);
        assert!(state.loading);
        assert_eq!(state.position_ms, shown.position_ms);

        // A hold before any request was seen hides every request's words.
        let mut early = StallHold::default();
        early.stall();
        assert!(early.hides(&unavailable(11)));

        // A hold given up shows the stop that follows.
        hold.give_up();
        let (snapshot, recovered) = apply_watched(&mut state, &mut hold, stopped(3));
        assert!(snapshot.is_some_and(|state| state.playback == Playback::Stopped));
        assert!(!recovered);
        // A shutdown stops a held song too.
        let (mut state, _) = held(4);
        session_ended(&mut state, true, true);
        assert_eq!(state.playback, Playback::Stopped);
    }

    /// Encore: a hybrid Spotify child that fails while the Spotify session
    /// is down failed for the session, not for the song. The same
    /// occurrence is tried again instead of skipped as a song only
    /// Spotify's own player plays.
    #[tokio::test]
    async fn a_hybrid_load_failing_while_offline_retries_instead_of_skipping() {
        for down in [true, false] {
            let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
            let recorded = Arc::new(Mutex::new(Vec::new()));
            let events = Arc::clone(&recorded);
            let notify: Notify = Arc::new(move |event| events.lock().unwrap().push(event));
            let tag = PlaybackTag {
                generation: 4,
                occurrence: crate::hybrid_queue::EntryId(9),
            };
            sender
                .send(PlayerEvent::PlayRequestIdChanged {
                    play_request_id: 42,
                })
                .unwrap();
            sender.send(unavailable(42)).unwrap();
            drop(sender);
            run_hybrid_events(receiver, uri().to_uri(), tag, notify, move || down).await;
            let events = recorded.lock().unwrap();
            if down {
                assert!(matches!(events.as_slice(),
                    [EngineEvent::Hybrid { tag: actual, event: HybridEvent::Interrupted }] if *actual == tag
                ));
            } else {
                assert!(matches!(events.as_slice(),
                    [EngineEvent::Hybrid { tag: actual, event: HybridEvent::Failed(error) }]
                        if *actual == tag && error == SPOTIFY_TRACK_UNAVAILABLE
                ));
            }
        }
    }

    /// A refused audio key while the session is down failed for the
    /// session too: the same occurrence is tried again on the next one.
    #[tokio::test]
    async fn a_hybrid_key_refused_while_offline_retries_instead_of_skipping() {
        for down in [true, false] {
            let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
            let recorded = Arc::new(Mutex::new(Vec::new()));
            let events = Arc::clone(&recorded);
            let notify: Notify = Arc::new(move |event| events.lock().unwrap().push(event));
            let tag = PlaybackTag {
                generation: 4,
                occurrence: crate::hybrid_queue::EntryId(9),
            };
            sender
                .send(PlayerEvent::PlayRequestIdChanged {
                    play_request_id: 42,
                })
                .unwrap();
            sender
                .send(PlayerEvent::AudioKeyUnavailable {
                    play_request_id: 42,
                    track_id: uri(),
                })
                .unwrap();
            drop(sender);
            run_hybrid_events(receiver, uri().to_uri(), tag, notify, move || down).await;
            let events = recorded.lock().unwrap();
            if down {
                assert!(matches!(events.as_slice(),
                    [EngineEvent::Hybrid { tag: actual, event: HybridEvent::Interrupted }] if *actual == tag
                ));
            } else {
                assert!(matches!(events.as_slice(),
                    [EngineEvent::Hybrid { tag: actual, event: HybridEvent::Failed(error) }]
                        if *actual == tag && error == AUDIO_KEY_REFUSED
                ));
            }
        }
    }

    fn uri() -> SpotifyUri {
        SpotifyUri::from_uri("spotify:track:14XWXWv5FoCbFzLksawpEe").unwrap()
    }

    fn interlude() -> AudioItem {
        AudioItem {
            track_id: uri(),
            uri: uri().to_uri(),
            files: Default::default(),
            name: "Short interlude".into(),
            covers: vec![],
            language: vec![],
            duration_ms: 40_000,
            is_explicit: false,
            availability: Ok(()),
            alternatives: None,
            unique_fields: UniqueFields::Track {
                artists: librespot_metadata::artist::ArtistsWithRole(vec![]),
                album: "Album".into(),
                album_artists: vec![],
                popularity: 0,
                number: 1,
                disc_number: 1,
            },
        }
    }

    #[tokio::test]
    async fn hybrid_observer_tags_completion_and_ignores_old_requests() {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let events = Arc::clone(&recorded);
        let notify: Notify = Arc::new(move |event| events.lock().unwrap().push(event));
        let tag = PlaybackTag {
            generation: 3,
            occurrence: crate::hybrid_queue::EntryId(7),
        };
        for event in [
            PlayerEvent::PlayRequestIdChanged {
                play_request_id: 42,
            },
            PlayerEvent::PlayRequestIdChanged {
                play_request_id: 42,
            },
            PlayerEvent::TrackChanged {
                audio_item: Box::new(interlude()),
            },
            PlayerEvent::EndOfTrack {
                play_request_id: 41,
                track_id: uri(),
            },
            PlayerEvent::EndOfTrack {
                play_request_id: 42,
                track_id: SpotifyUri::from_uri("spotify:track:6rqhFgbbKwnb9MLmUQDhG6").unwrap(),
            },
            PlayerEvent::EndOfTrack {
                play_request_id: 42,
                track_id: uri(),
            },
            PlayerEvent::EndOfTrack {
                play_request_id: 42,
                track_id: uri(),
            },
            PlayerEvent::Stopped {
                play_request_id: 42,
                track_id: uri(),
            },
        ] {
            sender.send(event).unwrap();
        }
        drop(sender);
        run_hybrid_events(receiver, uri().to_uri(), tag, notify, || false).await;
        let events = recorded.lock().unwrap();
        assert_eq!(events.iter().filter(|e| matches!(e, EngineEvent::Hybrid { tag: actual, event: HybridEvent::EndOfTrack } if *actual == tag)).count(), 1);
        assert!(!events.iter().any(|e| matches!(
            e,
            EngineEvent::Hybrid {
                event: HybridEvent::Interrupted,
                ..
            }
        )));
    }

    #[tokio::test]
    async fn hybrid_observer_retries_a_late_connect_stop_without_advancing() {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let events = Arc::clone(&recorded);
        let notify: Notify = Arc::new(move |event| events.lock().unwrap().push(event));
        let tag = PlaybackTag {
            generation: 8,
            occurrence: crate::hybrid_queue::EntryId(2),
        };
        for event in [
            PlayerEvent::PlayRequestIdChanged {
                play_request_id: 42,
            },
            PlayerEvent::Stopped {
                play_request_id: 41,
                track_id: uri(),
            },
            PlayerEvent::Stopped {
                play_request_id: 42,
                track_id: SpotifyUri::from_uri("spotify:track:6rqhFgbbKwnb9MLmUQDhG6").unwrap(),
            },
            PlayerEvent::Stopped {
                play_request_id: 42,
                track_id: uri(),
            },
        ] {
            sender.send(event).unwrap();
        }
        drop(sender);
        run_hybrid_events(receiver, uri().to_uri(), tag, notify, || false).await;
        assert!(matches!(recorded.lock().unwrap().as_slice(),
            [EngineEvent::Hybrid { tag: actual, event: HybridEvent::Interrupted }] if *actual == tag
        ));
    }

    #[tokio::test]
    async fn hybrid_completion_waits_for_spirc_stop_before_successor_load() {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let loaded = Arc::new(Mutex::new(Vec::new()));
        let commands = Arc::clone(&loaded);
        let notify: Notify = Arc::new(move |event| {
            if matches!(
                event,
                EngineEvent::Hybrid {
                    event: HybridEvent::EndOfTrack,
                    ..
                }
            ) {
                commands.lock().unwrap().push("Load B");
            }
        });
        let tag = PlaybackTag {
            generation: 1,
            occurrence: crate::hybrid_queue::EntryId(1),
        };
        let mut observer = Box::pin(run_hybrid_events(
            receiver,
            uri().to_uri(),
            tag,
            notify,
            || false,
        ));
        for event in [
            PlayerEvent::PlayRequestIdChanged {
                play_request_id: 42,
            },
            PlayerEvent::EndOfTrack {
                play_request_id: 42,
                track_id: uri(),
            },
            // Neither an old Stop nor a different track acknowledges A's EOF.
            PlayerEvent::Stopped {
                play_request_id: 41,
                track_id: uri(),
            },
            PlayerEvent::Stopped {
                play_request_id: 42,
                track_id: SpotifyUri::from_uri("spotify:track:6rqhFgbbKwnb9MLmUQDhG6").unwrap(),
            },
        ] {
            sender.send(event).unwrap();
        }
        std::future::poll_fn(|cx| {
            assert!(std::future::Future::poll(observer.as_mut(), cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        assert!(
            loaded.lock().unwrap().is_empty(),
            "the observer ran before Spirc consumed EOF"
        );
        loaded.lock().unwrap().push("Spirc Stop A");
        sender
            .send(PlayerEvent::Stopped {
                play_request_id: 42,
                track_id: uri(),
            })
            .unwrap();
        observer.await;
        assert_eq!(*loaded.lock().unwrap(), ["Spirc Stop A", "Load B"]);
    }

    #[test]
    fn hybrid_child_load_rejects_contexts_and_every_form_of_continuation() {
        let spec = LoadSpec {
            uris: vec![uri().to_uri()],
            shuffle: Some(false),
            repeat: Some(RepeatMode::Off),
            ..Default::default()
        };
        assert_eq!(spec.hybrid_track().unwrap(), uri());
        for invalid in [
            LoadSpec {
                context_uri: Some("spotify:playlist:context".into()),
                ..spec.clone()
            },
            LoadSpec {
                uris: vec![uri().to_uri(), uri().to_uri()],
                ..spec.clone()
            },
            LoadSpec {
                autoplay: true,
                ..spec.clone()
            },
            LoadSpec {
                shuffle: Some(true),
                ..spec.clone()
            },
            LoadSpec {
                repeat: Some(RepeatMode::Track),
                ..spec.clone()
            },
            LoadSpec {
                repeat: Some(RepeatMode::Context),
                ..spec.clone()
            },
        ] {
            assert!(invalid.hybrid_track().is_err());
        }
    }

    #[tokio::test]
    async fn hybrid_observer_reports_a_connect_replacement_without_adopting_it() {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let events = Arc::clone(&recorded);
        let notify: Notify = Arc::new(move |event| events.lock().unwrap().push(event));
        let tag = PlaybackTag {
            generation: 8,
            occurrence: crate::hybrid_queue::EntryId(2),
        };
        sender
            .send(PlayerEvent::PlayRequestIdChanged { play_request_id: 1 })
            .unwrap();
        sender
            .send(PlayerEvent::PlayRequestIdChanged { play_request_id: 2 })
            .unwrap();
        sender
            .send(PlayerEvent::EndOfTrack {
                play_request_id: 2,
                track_id: uri(),
            })
            .unwrap();
        drop(sender);
        run_hybrid_events(receiver, uri().to_uri(), tag, notify, || false).await;
        assert!(
            matches!(recorded.lock().unwrap().as_slice(), [EngineEvent::Hybrid { tag: actual, event: HybridEvent::Interrupted }] if *actual == tag)
        );
    }

    #[test]
    fn each_loaded_track_has_a_new_history_sequence_but_seek_and_pause_do_not() {
        let item = interlude();
        let mut state = LocalState::default();
        for sequence in [1, 2] {
            assert!(apply_event(
                &mut state,
                PlayerEvent::TrackChanged {
                    audio_item: Box::new(item.clone())
                }
            ));
            assert_eq!(state.track_sequence, sequence);
            for event in [
                PlayerEvent::Playing {
                    play_request_id: sequence,
                    track_id: uri(),
                    position_ms: 0,
                },
                PlayerEvent::Paused {
                    play_request_id: sequence,
                    track_id: uri(),
                    position_ms: 20_000,
                },
                PlayerEvent::Seeked {
                    play_request_id: sequence,
                    track_id: uri(),
                    position_ms: 0,
                },
                PlayerEvent::Playing {
                    play_request_id: sequence,
                    track_id: uri(),
                    position_ms: 0,
                },
            ] {
                apply_event(&mut state, event);
                assert_eq!(state.track_sequence, sequence);
            }
        }
    }

    /// A track on repeat plays again with the same metadata, so only a
    /// seek tells media controls that the position went back to the start
    /// (#587). The position arrives with `Playing`, after `TrackChanged`.
    #[test]
    fn a_replay_of_the_same_track_reports_its_start_as_a_seek() {
        let mut state = LocalState::default();
        apply_event(
            &mut state,
            PlayerEvent::TrackChanged {
                audio_item: Box::new(interlude()),
            },
        );
        apply_event(
            &mut state,
            PlayerEvent::Playing {
                play_request_id: 1,
                track_id: uri(),
                position_ms: 0,
            },
        );
        let first_play = state.seek_sequence;
        apply_event(
            &mut state,
            PlayerEvent::PositionChanged {
                play_request_id: 1,
                track_id: uri(),
                position_ms: 39_900,
            },
        );

        apply_event(
            &mut state,
            PlayerEvent::TrackChanged {
                audio_item: Box::new(interlude()),
            },
        );
        assert_eq!(
            state.seek_sequence, first_play,
            "the start position is not known yet"
        );
        apply_event(
            &mut state,
            PlayerEvent::Playing {
                play_request_id: 2,
                track_id: uri(),
                position_ms: 0,
            },
        );
        assert_eq!(state.seek_sequence, first_play + 1);
        assert_eq!(state.position_ms, 0);

        apply_event(
            &mut state,
            PlayerEvent::Paused {
                play_request_id: 2,
                track_id: uri(),
                position_ms: 1_000,
            },
        );
        assert_eq!(state.seek_sequence, first_play + 1, "reported once");
    }
    #[test]
    fn position_interpolates_only_while_playing() {
        let mut state = LocalState {
            playback: Playback::Paused,
            position_ms: 5_000,
            position_at: Some(Instant::now() - Duration::from_secs(2)),
            ..LocalState::default()
        };
        assert_eq!(state.position_now(), 5_000);
        state.playback = Playback::Playing;
        assert!(state.position_now() >= 7_000);
    }

    #[test]
    fn loading_keeps_a_playing_state_visible() {
        let mut state = LocalState {
            playback: Playback::Playing,
            ..LocalState::default()
        };
        apply_event(
            &mut state,
            PlayerEvent::Loading {
                play_request_id: 1,
                track_id: uri(),
                position_ms: 0,
            },
        );
        assert_eq!(state.playback, Playback::Playing);
    }

    /// Every skip and end-of-track advance loads while the previous track
    /// still shows as playing. The load itself is carried by `loading`, so
    /// the button spinner follows the engine without flipping the transport.
    #[test]
    fn a_mid_song_load_marks_the_state_loading_until_it_starts() {
        let mut state = LocalState {
            playback: Playback::Playing,
            ..LocalState::default()
        };
        assert!(apply_event(
            &mut state,
            PlayerEvent::Loading {
                play_request_id: 2,
                track_id: uri(),
                position_ms: 30_000,
            },
        ));
        assert_eq!(state.playback, Playback::Playing);
        assert!(state.loading);

        apply_event(
            &mut state,
            PlayerEvent::Playing {
                play_request_id: 2,
                track_id: uri(),
                position_ms: 0,
            },
        );
        assert!(!state.loading);

        apply_event(
            &mut state,
            PlayerEvent::Loading {
                play_request_id: 3,
                track_id: uri(),
                position_ms: 0,
            },
        );
        assert!(state.loading);
        apply_event(
            &mut state,
            PlayerEvent::Stopped {
                play_request_id: 3,
                track_id: uri(),
            },
        );
        assert!(!state.loading);

        // A load that fails has no Playing to clear the spinner, so the
        // failure events must do it themselves.
        for failure in 4..=5 {
            apply_event(
                &mut state,
                PlayerEvent::Loading {
                    play_request_id: failure,
                    track_id: uri(),
                    position_ms: 0,
                },
            );
            assert!(state.loading);
            let failed = if failure == 4 {
                PlayerEvent::Unavailable {
                    play_request_id: failure,
                    track_id: uri(),
                }
            } else {
                PlayerEvent::AudioKeyUnavailable {
                    play_request_id: failure,
                    track_id: uri(),
                }
            };
            apply_event(&mut state, failed);
            assert!(!state.loading, "failure {failure} stops the spinner");
            assert!(state.error.is_some(), "failure {failure} reports why");
        }
    }

    #[test]
    fn replacing_a_playing_track_interrupts_queued_audio() {
        let playing = LocalState {
            playback: Playback::Playing,
            ..LocalState::default()
        };
        let stopped = LocalState::default();
        let load = PlayerCommand::Load(LoadSpec::default());

        assert!(command_interrupts_audio(&playing, &PlayerCommand::Next));
        assert!(command_interrupts_audio(&playing, &PlayerCommand::Previous));
        assert!(command_interrupts_audio(&playing, &load));
        assert!(command_interrupts_audio(
            &playing,
            &PlayerCommand::JumpNextQueue {
                skipped: Vec::new(),
                chosen: Vec::new(),
                fallback_steps: 1,
            }
        ));
        assert!(!command_interrupts_audio(&stopped, &PlayerCommand::Next));
        assert!(!command_interrupts_audio(
            &playing,
            &PlayerCommand::Seek(10)
        ));
    }

    fn track_uri(n: u8) -> String {
        format!("spotify:track:00000000000000000000{n:02}")
    }

    #[derive(Debug, PartialEq)]
    enum Jump {
        Remove(Vec<String>),
        Steps(usize),
    }

    const FALLBACK: usize = 7;

    fn jump(next: &[String], skipped: &[Vec<String>], chosen: &[String]) -> Jump {
        match plan_queue_jump(next, skipped, chosen, FALLBACK) {
            QueueJump::Remove(uris) => Jump::Remove(uris.iter().map(SpotifyUri::to_uri).collect()),
            QueueJump::Steps(steps) => Jump::Steps(steps),
        }
    }

    /// #1316: the rows passed over are taken out by the URI the player holds
    /// for them, which for a relinked song is the one it was linked from.
    #[test]
    fn a_queue_jump_takes_out_the_rows_passed_over_by_the_players_own_uri() {
        let next = [track_uri(1), track_uri(2), track_uri(3), track_uri(4)];
        // The Web API names song 2 by its relinked URI, 12; the player kept 2.
        let skipped = [vec![track_uri(1)], vec![track_uri(12), track_uri(2)]];
        assert_eq!(
            jump(&next, &skipped, &[track_uri(3)]),
            Jump::Remove(vec![track_uri(1), track_uri(2)])
        );
        // The chosen row matches by the URI it was linked from as well.
        assert_eq!(
            jump(&next, &skipped, &[track_uri(13), track_uri(3)]),
            Jump::Remove(vec![track_uri(1), track_uri(2)])
        );
        // The first row needs no removals.
        assert_eq!(jump(&next, &[], &[track_uri(1)]), Jump::Remove(Vec::new()));
        // A song chosen again further down is found where the rows put it,
        // not where it first appears.
        let again = [track_uri(3), track_uri(2), track_uri(3)];
        let skipped = [vec![track_uri(3)], vec![track_uri(2)]];
        assert_eq!(
            jump(&again, &skipped, &[track_uri(3)]),
            Jump::Remove(vec![track_uri(3), track_uri(2)])
        );
    }

    /// librespot's next tracks hold a hidden delimiter where a repeating
    /// context starts over. Its removals and Next both pass over it, so it
    /// is no row: matching counts past it and it is never taken out.
    #[test]
    fn a_queue_jump_passes_over_the_players_hidden_delimiters() {
        let delimiter = QUEUE_DELIMITER_URI.to_string();
        let next = [track_uri(1), delimiter.clone(), track_uri(2), track_uri(3)];
        let skipped = [vec![track_uri(1)], vec![track_uri(2)]];
        assert_eq!(
            jump(&next, &skipped, &[track_uri(3)]),
            Jump::Remove(vec![track_uri(1), track_uri(2)])
        );
        // A delimiter first is passed over as well.
        let first = [delimiter, track_uri(1), track_uri(3)];
        assert_eq!(
            jump(&first, &[vec![track_uri(1)]], &[track_uri(3)]),
            Jump::Remove(vec![track_uri(1)])
        );
    }

    /// A player whose next tracks no longer follow the queue shown, as when
    /// another device queued a song in between, still lands on the chosen
    /// song: everything before it in the player's own list goes, not a
    /// count of rows taken from the queue shown.
    #[test]
    fn a_queue_jump_finds_the_chosen_song_in_next_tracks_that_differ() {
        let skipped = [vec![track_uri(1)], vec![track_uri(2)]];
        let chosen = [track_uri(3)];
        // Another device's song came first: three rows shown would stop on 2.
        let added = [track_uri(9), track_uri(1), track_uri(2), track_uri(3)];
        assert_eq!(
            jump(&added, &skipped, &chosen),
            Jump::Remove(vec![track_uri(9), track_uri(1), track_uri(2)])
        );
        // One came between the rows passed over and the chosen one.
        let between = [track_uri(1), track_uri(2), track_uri(9), track_uri(3)];
        assert_eq!(
            jump(&between, &skipped, &chosen),
            Jump::Remove(vec![track_uri(1), track_uri(2), track_uri(9)])
        );
        // A song the player cannot name back exactly is stepped over with
        // Next, one per song down to the chosen one.
        let unreadable = [
            track_uri(9),
            "spotify:track:nonsense".to_string(),
            track_uri(2),
            track_uri(3),
        ];
        assert_eq!(jump(&unreadable, &skipped, &chosen), Jump::Steps(4));
        assert_eq!(
            jump(
                &["spotify:track:nonsense".to_string(), track_uri(3)],
                &[vec!["spotify:track:nonsense".to_string()]],
                &chosen
            ),
            Jump::Steps(2)
        );
    }

    /// A chosen song the player does not hold yet, further down than the
    /// next tracks librespot keeps, is reached by a Next per row shown.
    #[test]
    fn a_queue_jump_steps_row_by_row_to_a_song_beyond_the_next_tracks() {
        let skipped = [vec![track_uri(1)], vec![track_uri(2)]];
        let short = [track_uri(1), track_uri(2)];
        assert_eq!(
            jump(&short, &skipped, &[track_uri(3)]),
            Jump::Steps(FALLBACK)
        );
        assert_eq!(jump(&[], &[], &[track_uri(3)]), Jump::Steps(FALLBACK));
        // At least one Next, whatever the count asked for.
        assert!(matches!(
            plan_queue_jump(&[], &[], &[track_uri(3)], 0),
            QueueJump::Steps(1)
        ));
    }

    /// Spotify making this Connect device inactive must not be mistaken for
    /// the engine session ending. A later playlist load can activate the same
    /// Spirc instance; marking it disconnected makes the UI hold that load
    /// forever while waiting for a reconnect that will never happen.
    #[test]
    fn an_inactive_connect_device_keeps_its_engine_session() {
        let mut state = LocalState {
            connected: true,
            active_client: "Siphon".into(),
            ..LocalState::default()
        };

        assert!(apply_event(
            &mut state,
            PlayerEvent::SessionDisconnected {
                connection_id: "connection".into(),
                user_name: "listener".into(),
            },
        ));

        assert!(state.connected, "the Spotify session is still usable");
        assert!(state.active_client.is_empty());
    }

    #[test]
    fn a_rejected_audio_key_has_its_own_error() {
        let mut state = LocalState::default();

        assert!(apply_event(
            &mut state,
            PlayerEvent::AudioKeyUnavailable {
                play_request_id: 1,
                track_id: uri(),
            },
        ));
        assert_eq!(state.error.as_deref(), Some(AUDIO_KEY_REFUSED));
        assert!(!state.loading);
    }

    #[test]
    fn repeat_cycles_and_maps() {
        assert_eq!(RepeatMode::Off.next(), RepeatMode::Context);
        assert_eq!(RepeatMode::Track.next(), RepeatMode::Off);
        assert_eq!(RepeatMode::from_api("track"), RepeatMode::Track);
        assert_eq!(RepeatMode::Context.api_name(), "context");
    }

    #[test]
    fn device_id_is_stable_hex() {
        let config = EngineConfig {
            buffer_ms: crate::sink::DEFAULT_BUFFER_MS,
            tap: AudioTap::new(),
            beats: crate::beat_analysis::Collector::new(),
            eq: crate::eq::shared(),
            device_name: "Siphon".into(),
            bitrate_kbps: 320,
            normalisation: false,
            autoplay: true,
            gapless: true,
            audio_device: None,
            initial_volume: 1,
            volume_dir: PathBuf::new(),
            audio_cache_dir: None,
            audio_cache_limit: None,
            proxy: crate::settings::ProxyConfig::Off,
            local_files: None,
        };
        let id = config.device_id();
        assert_eq!(id.len(), 40);
        assert_eq!(id, config.device_id());
    }

    /// A track that was playing or paused is remembered with its position;
    /// nothing is once playback has stopped.
    #[test]
    fn an_interrupted_track_is_remembered_with_its_position() {
        let mut state = LocalState {
            track: Some(LocalTrack {
                uri: "spotify:track:x".into(),
                duration_ms: 200_000,
                ..LocalTrack::default()
            }),
            playback: Playback::Playing,
            position_ms: 10_000,
            position_at: Some(Instant::now()),
            ..LocalState::default()
        };
        let resume = state.interrupted().expect("playing");
        assert_eq!(resume.uri, "spotify:track:x");
        assert!(resume.playing);
        assert!(resume.position_ms >= 10_000);
        state.playback = Playback::Paused;
        assert!(!state.interrupted().expect("paused").playing);
        state.playback = Playback::Stopped;
        assert!(state.interrupted().is_none());
        state.playback = Playback::Playing;
        state.track = None;
        assert!(state.interrupted().is_none());
    }

    /// The next engine starts at the level set last, exactly.
    #[test]
    fn an_engine_is_heard_at_the_level_set_last() {
        let set_here = 3276;
        assert_eq!(Heard::at(set_here).level(), set_here);
    }

    /// A device loss is said once. The engine retires the message when the
    /// loss is answered, so a later one speaks again, and a song's own
    /// failure is not the device's to retire.
    #[test]
    fn the_output_message_is_retired_so_a_later_loss_speaks_again() {
        let state = Mutex::new(LocalState {
            error: Some(crate::sink::OUTPUT_INTERRUPTED.into()),
            ..LocalState::default()
        });
        let seen: Arc<Mutex<Vec<Option<String>>>> = Arc::default();
        let store = Arc::clone(&seen);
        let notify: Notify = Arc::new(move |event| {
            if let EngineEvent::State(state) = event {
                store
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(state.error);
            }
        });
        forget_output_message(&state, &notify);
        assert!(state.lock().unwrap().error.is_none());
        assert_eq!(seen.lock().unwrap().as_slice(), [None]);

        let state = Mutex::new(LocalState {
            error: Some(AUDIO_KEY_REFUSED.into()),
            ..LocalState::default()
        });
        forget_output_message(&state, &notify);
        assert_eq!(
            state.lock().unwrap().error.as_deref(),
            Some(AUDIO_KEY_REFUSED)
        );
        assert_eq!(seen.lock().unwrap().len(), 1, "nothing new was said");
    }

    fn remote_view(track: &str) -> ClusterView {
        ClusterView {
            active_device: Some("phone".into()),
            context: Some("spotify:playlist:p".into()),
            track: Some(track.into()),
            playing: true,
            volume: Some(40),
            ..ClusterView::default()
        }
    }

    #[test]
    fn cluster_change_on_another_device_asks_for_a_poll() {
        let before = remote_view("spotify:track:a");
        for after in [
            remote_view("spotify:track:b"),
            ClusterView {
                playing: false,
                ..before.clone()
            },
            ClusterView {
                shuffle: true,
                ..before.clone()
            },
            ClusterView {
                repeat_track: true,
                ..before.clone()
            },
            ClusterView {
                active_device: Some("speaker".into()),
                ..before.clone()
            },
            // Nothing plays anywhere any more.
            ClusterView::default(),
        ] {
            assert!(after.changed_elsewhere(&before, "this-pc"), "{after:?}");
            assert_eq!(after.volume_only(&before, "this-pc"), None);
        }
        assert!(!before.changed_elsewhere(&before, "this-pc"));
    }

    #[test]
    fn cluster_echo_of_this_device_asks_for_nothing() {
        let before = ClusterView {
            active_device: Some("this-pc".into()),
            ..remote_view("spotify:track:a")
        };
        let after = ClusterView {
            track: Some("spotify:track:b".into()),
            volume: Some(80),
            ..before.clone()
        };
        assert!(!after.changed_elsewhere(&before, "this-pc"));
        assert_eq!(after.volume_only(&before, "this-pc"), None);
        // Playback leaving this device for another one is a change.
        let moved = ClusterView {
            active_device: Some("phone".into()),
            ..after.clone()
        };
        assert!(moved.changed_elsewhere(&after, "this-pc"));
    }

    #[test]
    fn cluster_volume_change_alone_is_shown_without_a_poll() {
        let before = remote_view("spotify:track:a");
        let after = ClusterView {
            volume: Some(65),
            ..before.clone()
        };
        assert!(!after.changed_elsewhere(&before, "this-pc"));
        assert_eq!(after.volume_only(&before, "this-pc"), Some(65));
        assert_eq!(before.volume_only(&before, "this-pc"), None);
    }

    #[test]
    fn cluster_volume_reads_on_the_app_percent_scale() {
        use librespot_connect::{ClusterDeviceInfo, ClusterState};
        let mut player = librespot_protocol::player::PlayerState::new();
        player.context_uri = "spotify:album:x".into();
        player.track.mut_or_insert_default().uri = "spotify:track:a".into();
        player.is_playing = true;
        player.options.mut_or_insert_default().repeating_context = true;
        let device = |volume| ClusterDeviceInfo {
            device_id: "phone".into(),
            device_alias: "Phone".into(),
            device_type: Default::default(),
            volume,
            is_active: true,
        };
        let cluster = |volume| ClusterState {
            devices: [("phone".to_string(), device(volume))].into(),
            active_device_id: Some("phone".into()),
        };
        let view = ClusterView::read(Some(&player), &cluster(u32::from(u16::MAX)));
        assert_eq!(view.volume, Some(100));
        assert_eq!(view.track.as_deref(), Some("spotify:track:a"));
        assert_eq!(view.context.as_deref(), Some("spotify:album:x"));
        assert!(view.playing && view.repeat_context && !view.shuffle);
        for percent in [0, 1, 37, 50, 99] {
            let volume = crate::app::percent_to_volume(percent);
            assert_eq!(
                ClusterView::read(Some(&player), &cluster(u32::from(volume))).volume,
                Some(percent)
            );
        }
    }

    #[test]
    fn cluster_seek_is_told_from_the_clock_running_on() {
        let before = ClusterPosition {
            track: Some("spotify:track:a".into()),
            position_ms: 10_000,
            timestamp: 1_000_000,
            playing: true,
        };
        let ran_on = ClusterPosition {
            position_ms: 15_000,
            timestamp: 1_005_000,
            ..before.clone()
        };
        assert!(!ran_on.jumped_to(&before));
        let wobbled = ClusterPosition {
            position_ms: 16_500,
            ..ran_on.clone()
        };
        assert!(!wobbled.jumped_to(&before));
        let seeked = ClusterPosition {
            position_ms: 60_000,
            ..ran_on.clone()
        };
        assert!(seeked.jumped_to(&before));
        let back = ClusterPosition {
            position_ms: 2_000,
            ..ran_on.clone()
        };
        assert!(back.jumped_to(&before));
        // A paused song stays where it is however long it waits.
        let paused = ClusterPosition {
            playing: false,
            ..before.clone()
        };
        let still = ClusterPosition {
            timestamp: 1_060_000,
            ..paused.clone()
        };
        assert!(!still.jumped_to(&paused));
        assert!(
            ClusterPosition {
                position_ms: 40_000,
                ..still.clone()
            }
            .jumped_to(&paused)
        );
        // Another song starting is a change, not a seek.
        let next = ClusterPosition {
            track: Some("spotify:track:b".into()),
            position_ms: 0,
            ..ran_on
        };
        assert!(!next.jumped_to(&before));
    }
}
