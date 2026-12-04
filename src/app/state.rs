//! What the interface shows ahead of playback and the queue, until the
//! backend reports the same (see `AGENTS.md` on the optimistic interface).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::{ASSUMED_CONTEXT_HOLD, OPTIMISTIC_HOLD, PLAYBACK_HOLD};
use crate::api::models::Track;
use crate::held::{Held, Latest};
use crate::model::Loadable;

/// How long a shuffle change made here outranks the engine's or Spotify's
/// report of the old state.
const SHUFFLE_ECHO_HOLD: Duration = Duration::from_secs(5);

/// Keep the chosen volume until a poll sent after its write completes can
/// replace it. A cached snapshot or an in-flight poll cannot confirm a write.
pub(super) struct PendingRemoteVolume {
    pub(super) percent: u8,
    pub(super) device_id: Option<String>,
    pub(super) request: u64,
    /// Polls already sent when the write completed still describe the past.
    /// None while the write is waiting for Spotify.
    pub(super) after_poll: Option<u64>,
    pub(super) mismatches: u8,
}

/// A context shown as playing before Spotify confirms it.
pub(super) struct AssumedContext {
    pub(super) uri: String,
    /// Shuffle state included in the play request, if any.
    pub(super) shuffle: Option<bool>,
}

/// A track the interface shows before playback has reported its new state.
///
/// Local engine events are ordered, so its next track report settles the
/// intent. Remote playback is polled and may lag; one contradictory poll is
/// ignored and a second one settles on what Spotify actually reports.
pub(super) struct TrackIntent {
    pub(super) uri: String,
    pub(super) position_ms: u32,
    pub(super) confirmation: TrackConfirmation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TrackConfirmation {
    Local,
    Remote { after_poll: u64, mismatches: u8 },
}

/// Upcoming context order before shuffle was toggled, used to detect lagging responses.
#[derive(Clone, Debug)]
pub(super) struct QueueShufflePending {
    pub(super) current_uri: Option<String>,
    pub(super) context_uris: Vec<String>,
}

/// Playback state shown before the engine or Spotify reports it.
pub(super) struct PlaybackHolds {
    /// Play or pause pressed here.
    pub(super) playing: Held<bool>,
    /// A local seek position set here that the engine has not confirmed yet.
    pub(super) local_position: Held<u32>,
    pub(super) remote_position: Held<u32>,
    /// A local volume set here that the engine has not echoed back yet. It
    /// reports `VolumeChanged` asynchronously while position snapshots land
    /// every second, so a snapshot must not undo the change on its way past.
    pub(super) local_volume: Held<u16>,
    /// Settled by poll order rather than by time; see [`PendingRemoteVolume`].
    pub(super) remote_volume: Option<PendingRemoteVolume>,
    pub(super) remote_volume_request: Latest,
    /// Track shown immediately after a play or skip, until playback reports.
    pub(super) intent: Held<TrackIntent>,
    /// Context shown immediately after play, until Spotify confirms it. An
    /// empty URI means a plain track list, whose lack of a context must also
    /// hide stale state.
    pub(super) assumed_context: Held<AssumedContext>,
    /// Last shuffle change made here, used to ignore its echo.
    pub(super) shuffle_echo: Held<()>,
}

impl PlaybackHolds {
    pub(super) const fn new() -> Self {
        Self {
            playing: Held::new(PLAYBACK_HOLD),
            local_position: Held::new(OPTIMISTIC_HOLD),
            remote_position: Held::new(OPTIMISTIC_HOLD),
            local_volume: Held::new(OPTIMISTIC_HOLD),
            remote_volume: None,
            remote_volume_request: Latest::new(),
            intent: Held::new(PLAYBACK_HOLD),
            assumed_context: Held::new(ASSUMED_CONTEXT_HOLD),
            shuffle_echo: Held::new(SHUFFLE_ECHO_HOLD),
        }
    }

    /// Forgets what was shown ahead of the playback engine that is being left.
    pub(super) fn clear_engine_holds(&mut self) {
        self.playing.clear();
        self.local_position.clear();
        self.remote_position.clear();
        self.remote_volume = None;
    }
}

/// The queue's requests, and the changes made here that a lagging fetch
/// must not undo.
pub(super) struct QueueSync {
    pub(super) fetched_at: Option<Instant>,
    /// Latest queue request. Older responses are discarded.
    pub(super) seq: Latest,
    /// When to retry after a stale queue response.
    pub(super) recheck_at: Option<Instant>,
    pub(super) stale_retries: u8,
    /// Rows removed by Clear queue, used to detect stale responses.
    pub(super) cleared: Held<HashSet<String>>,
    /// Upcoming context order before shuffle was toggled, used to detect
    /// lagging responses.
    pub(super) shuffle_pending: Held<QueueShufflePending>,
    /// A local reorder or positional insert landed, used to reject a fetch
    /// whose queued rows still show the pre-move order.
    pub(super) reorder_pending: Held<()>,
    /// Songs taken out of Playing next one by one, used to reject a fetch
    /// that still has one right after the queued rows.
    pub(super) removed: Held<HashSet<String>>,
}

impl QueueSync {
    pub(super) const fn new() -> Self {
        Self {
            fetched_at: None,
            seq: Latest::new(),
            recheck_at: None,
            stale_retries: 0,
            cleared: Held::new(PLAYBACK_HOLD),
            shuffle_pending: Held::new(PLAYBACK_HOLD),
            reorder_pending: Held::new(PLAYBACK_HOLD),
            removed: Held::new(PLAYBACK_HOLD),
        }
    }

    /// A fetch Spotify answered in full has settled every change made here.
    pub(super) fn settle_optimistic(&mut self) {
        self.cleared.clear();
        self.shuffle_pending.clear();
        self.reorder_pending.clear();
        self.removed.clear();
    }
}

/// The proxy policy handed to network workers. Manual form edits are drafts
/// until Apply (or Sign in), so unrelated downloads and engine restarts must
/// not observe them early.
pub(super) struct ProxyState {
    pub(super) applied: crate::settings::ProxyConfig,
    pub(super) applied_preferences: crate::settings::ProxyPreferences,
    /// Preferences sent with each apply request, until its answer lands.
    pub(super) pending_preferences: HashMap<u64, crate::settings::ProxyPreferences>,
    pub(super) request: Latest,
    /// The newest request whose answer was applied; 0 before any.
    pub(super) last_applied: u64,
    /// The manual form was edited since the proxy was last applied.
    pub(super) form_edited: bool,
}

impl ProxyState {
    pub(super) fn new(
        applied: crate::settings::ProxyConfig,
        applied_preferences: crate::settings::ProxyPreferences,
    ) -> Self {
        Self {
            applied,
            applied_preferences,
            pending_preferences: HashMap::new(),
            request: Latest::new(),
            last_applied: 0,
            form_edited: false,
        }
    }
}

/// How much Home's recommendations had to go on when they were asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ForYouInputs {
    pub(super) playback: bool,
    pub(super) new_releases: usize,
    pub(super) likes: usize,
    pub(super) channels: usize,
    pub(super) followed: usize,
    pub(super) artist_news: usize,
}

impl ForYouInputs {
    /// Whether something has arrived since `asked`. Less than before (a list
    /// reloading) is no reason to ask again.
    pub(super) fn knows_more_than(&self, asked: &Self) -> bool {
        (self.playback && !asked.playback)
            || self.new_releases > asked.new_releases
            || self.likes > asked.likes
            || self.channels > asked.channels
            || self.followed > asked.followed
            || self.artist_news > asked.artist_news
    }
}

/// Home's recommendations, the followed artists' new uploads, and when each
/// was asked for.
pub(crate) struct ForYouState {
    pub(crate) shown: Loadable<crate::for_you::ForYou>,
    pub(crate) asked: Option<Instant>,
    /// Which request for Home's recommendations was sent last.
    pub(super) serial: Latest,
    /// What was known when it was sent: asked again once more is known.
    pub(super) inputs: Option<ForYouInputs>,
    /// New SoundCloud uploads from artists the listener follows.
    pub(crate) artist_news: Vec<Track>,
    pub(super) artist_news_asked: Option<Instant>,
}

impl ForYouState {
    pub(super) const fn new() -> Self {
        Self {
            shown: Loadable::NotLoaded,
            asked: None,
            serial: Latest::new(),
            inputs: None,
            artist_news: Vec::new(),
            artist_news_asked: None,
        }
    }
}

/// An automatic update step put off on a metered connection or without
/// internet, taken once the connection is neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HeldUpdate {
    /// Look at how this copy was installed, to see if it can update itself.
    Inspect,
    /// Download the release.
    Download,
}

/// This app's own updates. Public where the binary's entry point sets the
/// update feed and hands over the last install's receipt.
pub struct UpdateState {
    /// A newer release than this build, once GitHub has said so.
    pub(crate) release: Option<crate::updates::Release>,
    pub(super) last_check: Option<Instant>,
    pub(crate) checking: bool,
    pub(crate) show: bool,
    pub(crate) download: crate::updates::DownloadState,
    pub source: crate::updates::Source,
    pub(crate) support: Option<Result<crate::updates::Installation, String>>,
    pub restart_arguments: Vec<String>,
    pub receipt: Option<fastframe_update::Receipt>,
    pub(super) held: Option<HeldUpdate>,
}

impl UpdateState {
    pub(super) fn new() -> Self {
        Self {
            release: None,
            last_check: None,
            checking: false,
            show: false,
            download: crate::updates::DownloadState::Idle,
            source: crate::updates::source(),
            support: None,
            restart_arguments: Vec::new(),
            receipt: None,
            held: None,
        }
    }
}

/// The lyrics shown, the request for them, and how the panel and the
/// fullscreen view show them.
pub(crate) struct LyricsState {
    /// The track the lyrics below are for.
    pub(crate) uri: Option<String>,
    /// `Loaded(None)` when no lyrics are available.
    pub(crate) loaded: Loadable<Option<crate::lyrics::Lyrics>>,
    pub(super) request: Latest,
    pub(crate) query: Option<crate::lyrics::Query>,
    /// Whether the panel follows the current line. Manual scrolling disables
    /// it until Follow is used or the track changes.
    pub(crate) following: bool,
    /// The line the panel last positioned itself for (`Some(None)` before
    /// the first line), so it moves once per change; `None` until it has
    /// positioned itself at all for this track.
    pub(crate) line_shown: Option<Option<usize>>,
    pub(crate) fullscreen: Option<bool>,
    pub(crate) fullscreen_seen: bool,
    pub(super) fullscreen_restoring: Option<bool>,
    pub(super) restore_maximized: bool,
    /// The mode to return the window to when the app closed in
    /// fullscreen lyrics.
    pub(super) session_fullscreen_from: Option<crate::settings::WindowMode>,
    pub(crate) backdrop: crate::images::LyricsBackdrop,
}

impl LyricsState {
    pub(super) fn new(session_fullscreen_from: Option<crate::settings::WindowMode>) -> Self {
        Self {
            uri: None,
            loaded: Loadable::NotLoaded,
            request: Latest::new(),
            query: None,
            following: true,
            line_shown: None,
            fullscreen: None,
            fullscreen_seen: false,
            fullscreen_restoring: None,
            restore_maximized: false,
            session_fullscreen_from,
            backdrop: Default::default(),
        }
    }
}
