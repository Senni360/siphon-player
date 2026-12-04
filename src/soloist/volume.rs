//! Soloist's listening level, kept across its restarts and its new streams.
//!
//! A started Soloist plays at its own level, not the one the listener left
//! it at, and a new song's stream can come up louder for a moment when
//! Spotify hands over a level of its own. Encore keeps the last level the
//! listener chose, sets it again after each start, and answers a jump that
//! comes with a new stream instead of taking it as the listener's choice.
use serde_json::Value;
use std::time::{Duration, Instant};

/// How long after a stream starts a level Soloist reports is the stream's,
/// not the listener's.
pub const FRESH_STREAM: Duration = Duration::from_secs(2);
/// How long to wait for Soloist to confirm the restored level before asking
/// again, and after the last ask before letting the restore go.
pub const RESTORE_RETRY: Duration = Duration::from_secs(2);
/// How many times to ask before letting the restore go.
pub const RESTORE_TRIES: u32 = 5;
/// How long a level the listener asked Soloist for outranks the kept one:
/// Soloist reporting it is the listener's choice, and a report of anything
/// else meanwhile is from before the ask.
pub const LISTENER_ASK: Duration = Duration::from_secs(4);

/// Whether Soloist reports `level` for `wanted`: its percent goes through a
/// 16-bit level and back, so it can come back one off.
fn same_level(level: u8, wanted: u8) -> bool {
    level.abs_diff(wanted) <= 1
}

/// Follows one running Soloist's level. A new player starts a new one.
#[derive(Debug, Default)]
pub struct ListeningVolume {
    /// Soloist has reported the kept level, or has been asked often enough.
    restored: bool,
    /// When the kept level was last sent.
    asked: Option<Instant>,
    tries: u32,
    /// The last playback status Soloist reported.
    status: String,
    /// When the current stream started, and whether its jump was answered.
    fresh: Option<(Instant, bool)>,
    /// The level Soloist last reported.
    last: Option<u8>,
    /// Soloist's own level after a restore it never confirmed. Reporting it
    /// again is not a choice anyone made; a change from it is.
    unconfirmed: Option<u8>,
}

impl ListeningVolume {
    /// Reads one event from Soloist. `ready` is whether it is signed in and
    /// would take a level; `kept` is the listener's level, if one is known;
    /// `listener` is a level the listener asked Soloist for within
    /// [`LISTENER_ASK`]. Returns the level to send Soloist, and the level the
    /// listener has now chosen, to keep.
    pub fn observe(
        &mut self,
        message: &Value,
        ready: bool,
        kept: Option<u8>,
        listener: Option<u8>,
        now: Instant,
    ) -> (Option<u8>, Option<u8>) {
        let kind = message["type"].as_str().unwrap_or_default();
        if matches!(kind, "playback_state" | "playback_changed")
            && let Some(status) = message["status"].as_str()
            && status != self.status
        {
            if streaming(status) && !streaming(&self.status) {
                self.arm(now);
            }
            self.status = status.into();
        }
        if kind == "track_changed" {
            self.arm(now);
        }
        let reported = matches!(
            kind,
            "playback_state" | "playback_changed" | "volume_changed"
        )
        .then(|| message["volume"].as_u64())
        .flatten()
        .filter(|level| *level <= 100)
        .map(|level| level as u8);
        if reported.is_some() {
            self.last = reported;
        }
        let mut kept = kept;
        if let Some(listener) = listener.map(|level| level.min(100)) {
            // The listener's own change outranks the kept level, during a
            // restore and a new stream's window as well: it is never sent
            // back to what it was.
            if let Some(level) = reported {
                if same_level(level, listener) {
                    self.restored = true;
                    self.unconfirmed = None;
                    return (None, Some(listener));
                }
                // A new stream's jump is answered with the listener's level;
                // anything else is from before the ask.
                if let Some((since, false)) = self.fresh
                    && now.saturating_duration_since(since) < FRESH_STREAM
                {
                    self.fresh = Some((since, true));
                    return (Some(listener), None);
                }
                return (None, None);
            }
            // An event with no level, such as a sign-in or a new song, still
            // counts: a restore it makes due sets the level the listener
            // asked for, not the older kept one.
            kept = Some(listener);
        }
        let Some(kept) = kept.map(|level| level.min(100)) else {
            // Nothing to restore: whatever Soloist plays at is the level.
            self.restored = true;
            return (None, reported);
        };
        if !self.restored {
            if reported.is_some_and(|level| same_level(level, kept)) {
                self.restored = true;
                return (None, None);
            }
            let due = self
                .asked
                .is_none_or(|at| now.saturating_duration_since(at) >= RESTORE_RETRY);
            if !due {
                return (None, None);
            }
            if self.tries >= RESTORE_TRIES {
                // The kept level stays the listener's: Soloist's own is not
                // a choice anyone made.
                log::info!("Soloist did not confirm the kept volume; leaving it be");
                self.restored = true;
                self.unconfirmed = self.last;
                return (None, None);
            }
            if ready {
                self.asked = Some(now);
                self.tries += 1;
                return (Some(kept), None);
            }
            return (None, None);
        }
        let Some(level) = reported else {
            return (None, None);
        };
        if let Some((since, answered)) = self.fresh {
            if now.saturating_duration_since(since) < FRESH_STREAM {
                // Soloist's own level from a restore it never confirmed has
                // played a whole song already: a new song reporting it is no
                // jump, and answering it would turn the music down mid-play.
                let own = self.unconfirmed.is_some_and(|own| same_level(level, own));
                if !same_level(level, kept) && !answered && !own {
                    self.fresh = Some((since, true));
                    return (Some(kept), None);
                }
                return (None, None);
            }
            self.fresh = None;
        }
        if let Some(own) = self.unconfirmed {
            if same_level(level, own) {
                return (None, None);
            }
            self.unconfirmed = None;
        }
        if same_level(level, kept) {
            // The kept level as Soloist rounds it, not a new choice.
            return (None, None);
        }
        (None, Some(level))
    }

    /// A stream started. One already starting keeps its window, so a new song
    /// that then reports it is playing is still answered only once.
    fn arm(&mut self, now: Instant) {
        if self
            .fresh
            .is_none_or(|(since, _)| now.saturating_duration_since(since) >= FRESH_STREAM)
        {
            self.fresh = Some((now, false));
        }
    }
}

fn streaming(status: &str) -> bool {
    matches!(status, "playing" | "buffering")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn restored(kept: u8, now: Instant) -> ListeningVolume {
        let mut volume = ListeningVolume::default();
        assert_eq!(
            volume.observe(
                &json!({"type":"auth_state","logged_in":true}),
                true,
                Some(kept),
                None,
                now
            ),
            (Some(kept), None),
            "a started Soloist is given the kept level"
        );
        assert_eq!(
            volume.observe(
                &json!({"type":"playback_state","status":"paused","volume":kept}),
                true,
                Some(kept),
                None,
                now,
            ),
            (None, None)
        );
        volume
    }

    #[test]
    fn a_new_song_s_stream_does_not_turn_the_kept_level_up() {
        let start = Instant::now();
        let mut volume = restored(40, start);
        let song = start + Duration::from_secs(30);
        assert_eq!(
            volume.observe(&json!({"type":"track_changed"}), true, Some(40), None, song),
            (None, None)
        );
        // The new stream comes up at full level: answered once, never kept.
        let jump = json!({"type":"volume_changed","volume":100});
        assert_eq!(
            volume.observe(
                &jump,
                true,
                Some(40),
                None,
                song + Duration::from_millis(300)
            ),
            (Some(40), None)
        );
        assert_eq!(
            volume.observe(
                &json!({"type":"playback_state","status":"playing","volume":100}),
                true,
                Some(40),
                None,
                song + Duration::from_millis(600),
            ),
            (None, None)
        );
        // Playing again after a pause is a fresh stream too.
        let paused = song + Duration::from_secs(10);
        volume.observe(
            &json!({"type":"playback_changed","status":"paused","volume":40}),
            true,
            Some(40),
            None,
            paused,
        );
        assert_eq!(
            volume.observe(
                &json!({"type":"playback_changed","status":"buffering","volume":90}),
                true,
                Some(40),
                None,
                paused + Duration::from_secs(5),
            ),
            (Some(40), None)
        );
    }

    #[test]
    fn a_phone_change_after_the_window_is_kept() {
        let start = Instant::now();
        let mut volume = restored(40, start);
        let song = start + Duration::from_secs(30);
        volume.observe(&json!({"type":"track_changed"}), true, Some(40), None, song);
        assert_eq!(
            volume.observe(
                &json!({"type":"volume_changed","volume":65}),
                true,
                Some(40),
                None,
                song + FRESH_STREAM + Duration::from_millis(1),
            ),
            (None, Some(65))
        );
        // Nothing kept yet: Soloist's own level is taken at once.
        let mut fresh = ListeningVolume::default();
        assert_eq!(
            fresh.observe(
                &json!({"type":"playback_state","status":"playing","volume":55}),
                true,
                None,
                None,
                start,
            ),
            (None, Some(55))
        );
    }

    /// Muting just after a song starts is the listener's choice, not the
    /// new stream's jump: it is kept, and never sent back to the old level.
    #[test]
    fn the_listener_s_change_during_a_new_stream_is_kept() {
        let start = Instant::now();
        let mut volume = restored(40, start);
        let song = start + Duration::from_secs(30);
        volume.observe(&json!({"type":"track_changed"}), true, Some(40), None, song);
        let at = |millis| song + Duration::from_millis(millis);
        // The stream's jump lands before the mute: answered with the mute.
        assert_eq!(
            volume.observe(
                &json!({"type":"volume_changed","volume":100}),
                true,
                Some(40),
                Some(0),
                at(200),
            ),
            (Some(0), None)
        );
        assert_eq!(
            volume.observe(
                &json!({"type":"volume_changed","volume":0}),
                true,
                Some(40),
                Some(0),
                at(400),
            ),
            (None, Some(0))
        );
        // A report from before the ask is not taken, nor answered again.
        assert_eq!(
            volume.observe(
                &json!({"type":"playback_state","status":"playing","volume":40}),
                true,
                Some(0),
                Some(0),
                at(600),
            ),
            (None, None)
        );
        // Once the ask is old, the mute is simply the kept level.
        assert_eq!(
            volume.observe(
                &json!({"type":"playback_state","status":"playing","volume":0}),
                true,
                Some(0),
                None,
                at(1_000),
            ),
            (None, None)
        );
    }

    /// A level the listener sets while the kept one is being restored wins.
    #[test]
    fn the_listener_s_change_during_the_restore_is_kept() {
        let start = Instant::now();
        let mut volume = ListeningVolume::default();
        let login = json!({"type":"auth_state","logged_in":true});
        assert_eq!(
            volume.observe(&login, true, Some(30), None, start),
            (Some(30), None)
        );
        let at = |millis| start + Duration::from_millis(millis);
        // Soloist's own level, from before the listener's ask: not sent
        // back to the kept level, which would undo the ask.
        assert_eq!(
            volume.observe(
                &json!({"type":"playback_state","status":"paused","volume":100}),
                true,
                Some(30),
                Some(60),
                at(2_500),
            ),
            (None, None)
        );
        assert_eq!(
            volume.observe(
                &json!({"type":"volume_changed","volume":60}),
                true,
                Some(30),
                Some(60),
                at(2_700),
            ),
            (None, Some(60))
        );
        // The restore is over: nothing more is sent.
        assert_eq!(
            volume.observe(&login, true, Some(60), None, at(20_000)),
            (None, None)
        );
    }

    /// The fifth ask gets as long to be answered as the others, and a
    /// restore that is never confirmed keeps the listener's level: Soloist's
    /// own is not something anyone chose.
    #[test]
    fn the_kept_level_is_asked_for_a_few_times_then_let_go() {
        let start = Instant::now();
        let mut volume = ListeningVolume::default();
        let state = json!({"type":"playback_state","status":"paused","volume":100});
        // Not signed in yet: nothing is sent.
        assert_eq!(
            volume.observe(&state, false, Some(30), None, start),
            (None, None)
        );
        let mut asks = Vec::new();
        for tenth in 0..=200 {
            let at = start + Duration::from_millis(tenth * 100);
            let (send, chosen) = volume.observe(&state, true, Some(30), None, at);
            assert_eq!(chosen, None, "Soloist's own level is never kept");
            if send == Some(30) {
                asks.push(at);
            }
            if let Some(last) = asks.last()
                && asks.len() as u32 == RESTORE_TRIES
                && at.duration_since(*last) < RESTORE_RETRY
            {
                assert!(!volume.restored, "the last ask is still waited for");
            }
        }
        assert_eq!(asks.len() as u32, RESTORE_TRIES);
        assert!(volume.restored);
        // Soloist going on reporting its own level does not make it the
        // listener's; a change from it does.
        let later = start + Duration::from_secs(60);
        assert_eq!(
            volume.observe(&state, true, Some(30), None, later),
            (None, None)
        );
        assert_eq!(
            volume.observe(
                &json!({"type":"volume_changed","volume":70}),
                true,
                Some(30),
                None,
                later + Duration::from_secs(1),
            ),
            (None, Some(70))
        );
    }

    /// After a restore Soloist never confirmed, its own level has played a
    /// whole song. The next song reporting that level again is not a new
    /// stream's jump, so it is not turned down to the kept level.
    #[test]
    fn a_restore_let_go_is_not_forced_on_the_next_song() {
        let start = Instant::now();
        let mut volume = ListeningVolume::default();
        let state = json!({"type":"playback_state","status":"playing","volume":100});
        for tenth in 0..=200 {
            let at = start + Duration::from_millis(tenth * 100);
            volume.observe(&state, true, Some(30), None, at);
        }
        assert!(volume.restored);
        let song = start + Duration::from_secs(240);
        assert_eq!(
            volume.observe(&json!({"type":"track_changed"}), true, Some(30), None, song),
            (None, None)
        );
        assert_eq!(
            volume.observe(
                &json!({"type":"volume_changed","volume":100}),
                true,
                Some(30),
                None,
                song + Duration::from_millis(300),
            ),
            (None, None),
            "Soloist's own level is left as it was"
        );
        assert_eq!(
            volume.observe(
                &json!({"type":"playback_state","status":"playing","volume":99}),
                true,
                Some(30),
                None,
                song + Duration::from_millis(600),
            ),
            (None, None)
        );
    }

    /// An event with no level during the listener's ask is still read: a
    /// started Soloist is given the level the listener just asked for, and
    /// a new song's jump is answered with it.
    #[test]
    fn events_without_a_level_count_during_the_listener_s_ask() {
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let mut volume = ListeningVolume::default();
        assert_eq!(
            volume.observe(
                &json!({"type":"auth_state","logged_in":true}),
                true,
                Some(30),
                Some(60),
                start,
            ),
            (Some(60), None),
            "the restore sets the asked level, not the older kept one"
        );
        assert_eq!(
            volume.observe(
                &json!({"type":"volume_changed","volume":60}),
                true,
                Some(30),
                Some(60),
                at(300),
            ),
            (None, Some(60))
        );
        // A song starts while the ask is recent, with no level in the event.
        assert_eq!(
            volume.observe(
                &json!({"type":"playback_changed","status":"playing"}),
                true,
                Some(60),
                Some(60),
                at(1_000),
            ),
            (None, None)
        );
        assert_eq!(
            volume.observe(
                &json!({"type":"volume_changed","volume":100}),
                true,
                Some(60),
                Some(60),
                at(1_300),
            ),
            (Some(60), None)
        );
    }

    /// Soloist's percent goes through a 16-bit level and can come back one
    /// off. That is the kept level, confirmed, and not a new choice.
    #[test]
    fn a_level_one_off_confirms_the_restore() {
        let start = Instant::now();
        let mut volume = ListeningVolume::default();
        assert_eq!(
            volume.observe(
                &json!({"type":"auth_state","logged_in":true}),
                true,
                Some(41),
                None,
                start,
            ),
            (Some(41), None)
        );
        assert_eq!(
            volume.observe(
                &json!({"type":"volume_changed","volume":40}),
                true,
                Some(41),
                None,
                start + Duration::from_millis(300),
            ),
            (None, None)
        );
        assert!(volume.restored);
        assert_eq!(
            volume.observe(
                &json!({"type":"playback_state","status":"paused","volume":42}),
                true,
                Some(41),
                None,
                start + Duration::from_secs(30),
            ),
            (None, None)
        );
    }
}
