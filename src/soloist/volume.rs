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
/// How long to wait for Soloist to confirm the restored level before asking again.
pub const RESTORE_RETRY: Duration = Duration::from_secs(2);
/// How many times to ask before taking Soloist's own level.
pub const RESTORE_TRIES: u32 = 5;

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
}

impl ListeningVolume {
    /// Reads one event from Soloist. `ready` is whether it is signed in and
    /// would take a level; `kept` is the listener's level, if one is known.
    /// Returns the level to send Soloist, and the level the listener has now
    /// chosen, to keep.
    pub fn observe(
        &mut self,
        message: &Value,
        ready: bool,
        kept: Option<u8>,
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
        let Some(kept) = kept.map(|level| level.min(100)) else {
            // Nothing to restore: whatever Soloist plays at is the level.
            self.restored = true;
            return (None, reported);
        };
        if !self.restored {
            if reported == Some(kept) {
                self.restored = true;
                return (None, None);
            }
            if self.tries >= RESTORE_TRIES {
                log::info!("Soloist did not take the kept volume; keeping its own");
                self.restored = true;
            } else {
                if ready
                    && self
                        .asked
                        .is_none_or(|at| now.duration_since(at) >= RESTORE_RETRY)
                {
                    self.asked = Some(now);
                    self.tries += 1;
                    return (Some(kept), None);
                }
                return (None, None);
            }
        }
        let Some(level) = reported else {
            return (None, None);
        };
        if let Some((since, answered)) = self.fresh {
            if now.duration_since(since) < FRESH_STREAM {
                if level != kept && !answered {
                    self.fresh = Some((since, true));
                    return (Some(kept), None);
                }
                return (None, None);
            }
            self.fresh = None;
        }
        (None, Some(level))
    }

    /// A stream started. One already starting keeps its window, so a new song
    /// that then reports it is playing is still answered only once.
    fn arm(&mut self, now: Instant) {
        if self
            .fresh
            .is_none_or(|(since, _)| now.duration_since(since) >= FRESH_STREAM)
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
            volume.observe(&json!({"type":"track_changed"}), true, Some(40), song),
            (None, None)
        );
        // The new stream comes up at full level: answered once, never kept.
        let jump = json!({"type":"volume_changed","volume":100});
        assert_eq!(
            volume.observe(&jump, true, Some(40), song + Duration::from_millis(300)),
            (Some(40), None)
        );
        assert_eq!(
            volume.observe(
                &json!({"type":"playback_state","status":"playing","volume":100}),
                true,
                Some(40),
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
            paused,
        );
        assert_eq!(
            volume.observe(
                &json!({"type":"playback_changed","status":"buffering","volume":90}),
                true,
                Some(40),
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
        volume.observe(&json!({"type":"track_changed"}), true, Some(40), song);
        assert_eq!(
            volume.observe(
                &json!({"type":"volume_changed","volume":65}),
                true,
                Some(40),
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
                start,
            ),
            (None, Some(55))
        );
    }

    #[test]
    fn the_kept_level_is_asked_for_a_few_times_then_let_go() {
        let start = Instant::now();
        let mut volume = ListeningVolume::default();
        let state = json!({"type":"playback_state","status":"paused","volume":100});
        // Not signed in yet: nothing is sent.
        assert_eq!(volume.observe(&state, false, Some(30), start), (None, None));
        let mut sent = 0;
        for second in 0..30 {
            let at = start + Duration::from_secs(second);
            if volume.observe(&state, true, Some(30), at).0 == Some(30) {
                sent += 1;
            }
        }
        assert_eq!(sent, RESTORE_TRIES);
        // Given up: Soloist's level is now the listener's.
        assert_eq!(
            volume.observe(&state, true, Some(30), start + Duration::from_secs(60)),
            (None, Some(100))
        );
    }
}
