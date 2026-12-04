//! Playback controls, devices, Soloist, volume, holds and mixed playback.

use super::*;

/// #623: the missing-output message the sink reports is the one the
/// catalogues translate.
#[test]
fn a_missing_audio_output_is_reported_in_the_users_language() {
    assert_eq!(
        engine_error_text(Locale::English, crate::sink::NO_DEVICE),
        crate::sink::NO_DEVICE
    );
    let german = engine_error_text(Locale::German, crate::sink::NO_DEVICE);
    assert_ne!(german, crate::sink::NO_DEVICE);
    assert!(!german.is_empty());
    assert_eq!(
        engine_error_text(Locale::German, "Something else"),
        "Something else"
    );
}

/// An output taken by another app is a wait, not a crash: the message is
/// translated like the missing-device one.
#[test]
fn an_output_taken_by_another_app_is_explained_in_the_users_language() {
    assert_eq!(
        engine_error_text(Locale::English, crate::sink::OUTPUT_INTERRUPTED),
        crate::sink::OUTPUT_INTERRUPTED
    );
    let german = engine_error_text(Locale::German, crate::sink::OUTPUT_INTERRUPTED);
    assert_ne!(german, crate::sink::OUTPUT_INTERRUPTED);
    assert!(!german.is_empty());
}

/// An output another app took is a wait, not a failed song: the device
/// message is a toast, the song stays where it is, and no device menu
/// opens. Once the loss has been answered, a later one is news again.
#[test]
fn a_taken_audio_device_is_a_wait_not_a_skipped_song() {
    let mut app = test_app("taken-audio-device");
    app.locale = Locale::English;
    let taken = || LocalState {
        playback: Playback::Paused,
        error: Some(crate::sink::OUTPUT_INTERRUPTED.into()),
        track: Some(crate::player::LocalTrack {
            uri: "spotify:track:a".into(),
            duration_ms: 200_000,
            ..crate::player::LocalTrack::default()
        }),
        position_ms: 30_000,
        ..LocalState::default()
    };
    app.handle_local(taken());
    assert_eq!(app.toasts.len(), 1);
    assert_eq!(app.toasts[0].message, crate::sink::OUTPUT_INTERRUPTED);
    assert!(!app.show_devices, "there is nothing to choose");
    assert_eq!(app.current_track_uri().as_deref(), Some("spotify:track:a"));

    // The engine's retry answers the message when the device is back.
    app.handle_local(LocalState {
        error: None,
        ..taken()
    });
    assert!(app.local.error.is_none());

    // The same loss later is news again.
    app.handle_local(taken());
    assert_eq!(app.toasts.len(), 2);
}

/// A song started outside a playlist must turn off the playlist's
/// sidebar light at once, even while Spotify still reports the old
/// context from before the click.
#[test]
fn a_plain_song_clears_the_sidebar_context() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.holds.assumed_context.set(AssumedContext {
        uri: "spotify:playlist:sidebar".into(),
        shuffle: None,
    });
    app.remote = Some(RemoteSnapshot {
        state: PlaybackState {
            context: Some(crate::api::models::Context {
                uri: "spotify:playlist:sidebar".into(),
                ..Default::default()
            }),
            is_playing: true,
            ..Default::default()
        },
        received_at: Instant::now(),
    });

    app.apply(
        Action::PlayUris {
            uris: vec!["spotify:track:standalone".into()],
            index: 0,
        },
        &ctx,
    );

    assert_eq!(app.playing_context_uri(), None);
}

/// The playlist just started stays lit after the first seconds even
/// while the last poll, taken before the click, still names what the
/// phone was playing; only a poll from after the click may say
/// otherwise.
#[test]
fn a_poll_from_before_the_click_does_not_move_the_sidebar_light() {
    // #given a poll from the phone's playlist, then a playlist started here
    let mut app = headless_app();
    app.remote = Some(RemoteSnapshot {
        state: PlaybackState {
            context: Some(crate::api::models::Context {
                uri: "spotify:playlist:phone".into(),
                ..Default::default()
            }),
            is_playing: true,
            ..Default::default()
        },
        received_at: Instant::now() - Duration::from_secs(30),
    });
    app.holds.assumed_context.set(AssumedContext {
        uri: "spotify:playlist:here".into(),
        shuffle: None,
    });
    app.holds
        .assumed_context
        .backdate(ASSUMED_CONTEXT_HOLD + Duration::from_secs(1));
    app.holds.playing.set(true);

    // #then the hold is over, yet the stale poll does not win
    assert_eq!(
        app.playing_context_uri().as_deref(),
        Some("spotify:playlist:here")
    );

    // #when a poll taken after the click still reports the phone's playlist
    app.remote.as_mut().expect("a snapshot").received_at = Instant::now();

    // #then Spotify's word from after the click stands
    assert_eq!(
        app.playing_context_uri().as_deref(),
        Some("spotify:playlist:phone")
    );
}

/// Pressing pause or play shows the state asked for at once, with no
/// spinner standing in for the button: a toggle is not a load. A late
/// answer from before the press does not flip it back, and Spotify's
/// agreement releases the held state without moving it.
#[test]
fn a_toggle_shows_its_state_at_once_and_holds_it_past_a_stale_answer() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local_ready = false;
    app.selected_device = Some("speaker".into());
    let snapshot = |is_playing: bool| RemoteSnapshot {
        state: PlaybackState {
            device: Some(crate::api::models::Device {
                id: Some("speaker".into()),
                name: "Speaker".into(),
                is_active: true,
                ..Default::default()
            }),
            item: Some(queued_song("spotify:track:playing")),
            is_playing,
            ..Default::default()
        },
        received_at: Instant::now(),
    };
    app.remote = Some(snapshot(true));
    assert!(app.believed_playing());

    // Pause on the disc: the pause icon replaces the play at once.
    app.apply(Action::TogglePlay, &ctx);
    assert!(
        !app.believed_playing(),
        "the state the press asked for shows at once"
    );
    assert!(
        !app.any_play_pending(),
        "a pause is not a load, so no spinner waits for the player"
    );

    // A poll taken after the press that still tells the story from
    // before it does not revert the press.
    app.remote = Some(snapshot(true));
    assert!(
        !app.believed_playing(),
        "a stale answer from before the press does not win"
    );

    // Spotify agreeing releases the hold without moving the state.
    app.remote_poll_seq = Latest::awaiting(1);
    app.handle_api(ApiResponse::PlaybackState {
        seq: 1,
        result: Ok(Some(snapshot(false).state)),
    });
    assert!(!app.believed_playing());
    assert!(
        app.holds.playing.peek().is_none(),
        "agreement releases the held state"
    );
}

/// A press stops showing once its hold runs out, but it stays stored:
/// Spotify agreeing much later still releases it, and a poll that
/// disagrees does not.
#[test]
fn spotify_agreeing_releases_a_press_whatever_its_age() {
    let mut app = headless_app();
    app.local_ready = false;
    app.selected_device = Some("speaker".into());
    let state = |is_playing: bool| PlaybackState {
        device: Some(crate::api::models::Device {
            id: Some("speaker".into()),
            name: "Speaker".into(),
            is_active: true,
            ..Default::default()
        }),
        item: Some(queued_song("spotify:track:playing")),
        is_playing,
        ..Default::default()
    };
    app.holds.playing.set(false);
    app.holds.playing.backdate(PLAYBACK_HOLD * 4);

    app.remote_poll_seq = Latest::awaiting(1);
    app.handle_api(ApiResponse::PlaybackState {
        seq: 1,
        result: Ok(Some(state(true))),
    });
    assert_eq!(
        app.holds.playing.peek(),
        Some(&false),
        "a poll that disagrees leaves the press stored"
    );
    assert!(
        app.believed_playing(),
        "past its hold, Spotify's word shows"
    );

    app.remote_poll_seq = Latest::awaiting(2);
    app.handle_api(ApiResponse::PlaybackState {
        seq: 2,
        result: Ok(Some(state(false))),
    });
    assert!(
        app.holds.playing.peek().is_none(),
        "agreement releases even an old press"
    );
}

/// A context started here stays lit after its hold while playback goes
/// on and no poll from after the start says otherwise.
#[test]
fn a_started_context_stays_shown_past_its_hold_while_playing() {
    let mut app = headless_app();
    app.remote = None;
    app.holds.assumed_context.set(AssumedContext {
        uri: "spotify:playlist:started".into(),
        shuffle: None,
    });
    app.holds
        .assumed_context
        .backdate(ASSUMED_CONTEXT_HOLD + Duration::from_secs(1));
    app.holds.playing.set(true);
    assert_eq!(
        app.playing_context_uri().as_deref(),
        Some("spotify:playlist:started"),
        "the expired hold still names what was started"
    );

    app.holds.playing.set(false);
    assert_eq!(
        app.playing_context_uri(),
        None,
        "once nothing plays, the expired hold no longer shows"
    );
    assert!(
        app.holds.assumed_context.is_set(),
        "expiry is lazy: the context stays stored until cleared"
    );
}

/// A song asked for while the local engine connects stays the current
/// song past the usual hold, for as long as the play still waits.
#[test]
fn a_waiting_play_keeps_its_song_shown_past_the_hold() {
    let mut app = headless_app();
    app.remote = None;
    app.holds.intent.set(TrackIntent {
        uri: "spotify:track:asked".into(),
        position_ms: 0,
        confirmation: TrackConfirmation::Local,
    });
    app.holds
        .intent
        .backdate(PLAYBACK_HOLD + Duration::from_secs(1));
    app.queued_play = Some(PlayRequest::tracks(vec!["spotify:track:asked".into()]));
    assert_eq!(
        app.current_track_uri().as_deref(),
        Some("spotify:track:asked")
    );

    app.queued_play = None;
    assert_ne!(
        app.current_track_uri().as_deref(),
        Some("spotify:track:asked"),
        "without a waiting play, the expired intent no longer shows"
    );
}

/// A play that still has to start something keeps its pending sign, so
/// the wait stays visible only where something genuinely loads.
#[test]
fn a_play_waiting_to_start_keeps_its_pending_sign() {
    let mut app = headless_app();
    app.set_play_pending(vec!["spotify:playlist:mix".into()]);
    assert!(
        app.any_play_pending(),
        "a play that must start still shows a sign of waiting"
    );

    // The toggle's own request never reads as a start waiting to happen.
    app.set_play_pending(vec![TOGGLE_PENDING_KEY.into()]);
    assert!(
        !app.any_play_pending(),
        "a plain toggle is not a load and shows no spinner"
    );
}

#[test]
fn explicit_device_choices_are_saved_and_sign_out_clears_the_history() {
    let mut app = test_app("device-choice-history");
    app.backend.set_offline(true);
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    let ctx = egui::Context::default();
    app.apply(Action::Transfer("speaker".into()), &ctx);
    assert!(
        app.device_history.rank(Some("alice"), Some("speaker"))
            < app.device_history.rank(None, None)
    );
    let receiver = crate::zeroconf::Receiver {
        name: "Room".into(),
        device_id: Some(crate::cast::device_id("Room")),
        address: "192.0.2.1".parse().unwrap(),
        port: 8009,
        path: "/".into(),
        cast: true,
    };
    let key = receiver.preference_key().unwrap();
    app.apply(Action::ActivateReceiver(Box::new(receiver.clone())), &ctx);
    assert!(
        app.device_history.rank(Some("alice"), Some(&key)) < app.device_history.rank(None, None)
    );
    assert_eq!(
        app.device_history
            .rank(Some("alice"), receiver.device_id.as_deref()),
        app.device_history.rank(None, None)
    );
    app.save_session();
    app.flush_files();
    assert_eq!(
        SessionState::load(&app.dirs.session_file()).device_history,
        app.device_history
    );
    app.handle_auth(AuthStatus::SignedOut);
    assert_eq!(app.device_history, Default::default());
}

#[test]
fn volume_conversions_round_trip() {
    assert_eq!(volume_to_percent(u16::MAX), 100);
    assert_eq!(volume_to_percent(0), 0);
    assert_eq!(volume_to_percent(percent_to_volume(70)), 70);
    assert_eq!(percent_to_volume(200), u16::MAX);
}

/// The song the last session ended on is shown, paused, at the position
/// it stopped at, so a cold start does not look like an empty player.
#[test]
fn the_remembered_song_is_shown_paused_at_its_position() {
    use crate::api::models::{Album, ArtistRef, Track};
    let mut app = headless_app();
    app.resume_track = Some("spotify:track:abc".into());
    app.resume_position_ms = 19_566;
    assert!(
        app.now_playing().is_none(),
        "nothing to show until the song's details arrive"
    );
    app.track_cache.insert(
        "abc".into(),
        Track {
            id: Some("abc".into()),
            uri: "spotify:track:abc".into(),
            name: "Karma Police".into(),
            artists: vec![ArtistRef {
                id: None,
                name: "Radiohead".into(),
                uri: None,
            }],
            album: Some(Album {
                id: "ok".into(),
                name: "OK Computer".into(),
                ..Default::default()
            }),
            duration_ms: 264_000,
            ..Default::default()
        },
    );
    let now = app.now_playing().expect("the remembered song is shown");
    assert!(now.resuming);
    assert!(!now.playing, "it is shown paused, not played");
    assert_eq!(now.title, "Karma Police");
    assert_eq!(now.subtitle, "Radiohead");
    assert_eq!(now.album_name, "OK Computer");
    assert_eq!(now.duration_ms, 264_000);
    assert_eq!(
        now.position_ms, 19_566,
        "the bar sits where the listener left it, not at zero"
    );
}

/// Drawing the remembered song must not be mistaken for a song that
/// started: that would rewind the very position it exists to show.
#[test]
fn showing_the_remembered_song_keeps_its_position() {
    use crate::api::models::Track;
    let mut app = headless_app();
    app.resume_track = Some("spotify:track:abc".into());
    app.resume_position_ms = 19_566;
    app.track_cache.insert(
        "abc".into(),
        Track {
            id: Some("abc".into()),
            uri: "spotify:track:abc".into(),
            duration_ms: 264_000,
            ..Default::default()
        },
    );
    app.on_now_playing_changed();
    assert_eq!(app.resume_position_ms, 19_566);
    app.save_session();
    app.flush_files();
    assert_eq!(
        app.resume_position_ms, 19_566,
        "closing again must not lose the position"
    );
}

/// Dragging the bar before pressing play moves where play will land.
#[test]
fn seeking_the_remembered_song_moves_the_resume_point() {
    let mut app = headless_app();
    app.resume_track = Some("spotify:track:abc".into());
    app.resume_position_ms = 19_566;
    app.seek(90_000);
    assert_eq!(app.resume_position_ms, 90_000);
}

/// Play resumes the remembered track at its saved position.
#[test]
fn pressing_play_on_a_cold_start_does_not_restart_the_song() {
    let mut app = headless_app();
    app.resume_context = Some("spotify:playlist:pl1".into());
    app.resume_track = Some("spotify:track:abc".into());
    app.resume_position_ms = 19_566;
    app.toggle_play();
    let request = app
        .queued_play
        .as_ref()
        .expect("the resumed play is held for the engine");
    assert_eq!(
        request.context_uri.as_deref(),
        Some("spotify:playlist:pl1"),
        "it resumes inside the playlist it was left in"
    );
    assert_eq!(request.offset_uri.as_deref(), Some("spotify:track:abc"));
    assert_eq!(
        request.position_ms, 19_566,
        "the song resumes where it stopped, not at zero"
    );
}

/// Play on an in-progress episode continues from the place the row or
/// card showed as time left. The playing episode stays where it plays.
#[test]
fn playing_an_in_progress_episode_continues_from_its_resume_point() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    let in_progress = "spotify:episode:mid";
    let play = |app: &mut App, uri: &str, resume_ms: Option<u32>| {
        app.queued_play = None;
        app.apply(
            Action::PlayEpisode {
                uri: uri.into(),
                resume_ms,
            },
            &ctx,
        );
        app.queued_play
            .as_ref()
            .expect("play is held for the engine")
            .position_ms
    };
    assert_eq!(play(&mut app, in_progress, Some(600_000)), 600_000);
    assert_eq!(play(&mut app, "spotify:episode:new", None), 0);

    app.frame_now = Some(NowPlaying {
        local: true,
        device_name: None,
        device_kind: None,
        uri: in_progress.into(),
        id: None,
        title: String::new(),
        artists: Vec::new(),
        subtitle: String::new(),
        album_name: String::new(),
        album_id: None,
        show_id: None,
        art_url: None,
        art_small: None,
        duration_ms: 2_400_000,
        position_ms: 1_000_000,
        playing: true,
        loading: false,
        shuffle: false,
        repeat: RepeatMode::Off,
        volume_percent: 50,
        can_control: true,
        can_set_volume: true,
        is_episode: true,
        resuming: false,
    });
    assert_eq!(
        play(&mut app, in_progress, Some(600_000)),
        0,
        "the playing episode is not sent back to an older saved place"
    );
}

/// A started episode resumes where Spotify left it; a finished or
/// unstarted one starts over, and a place past the end stays inside it.
#[test]
fn an_episode_resumes_only_where_it_was_left_unfinished() {
    let episode = |fully_played: bool, resume_position_ms: u32| Episode {
        duration_ms: 2_400_000,
        resume_point: Some(ResumePoint {
            fully_played,
            resume_position_ms,
        }),
        ..Episode::default()
    };
    assert_eq!(episode(false, 900_000).resume_ms(), Some(900_000));
    assert_eq!(episode(true, 2_390_000).resume_ms(), None);
    assert_eq!(episode(false, 0).resume_ms(), None);
    assert_eq!(episode(false, 9_000_000).resume_ms(), Some(2_399_999));
    assert_eq!(Episode::default().resume_ms(), None);
}

/// A media key can arrive before startup has reported that the saved
/// local player is connecting. Its intent must survive that race.
#[test]
fn pressing_play_while_startup_connects_is_held_for_the_player() {
    let mut app = headless_app();
    app.local_ready = false;
    app.local_playback = LocalPlayback::Unavailable;
    app.auth = AuthStatus::Starting;
    app.settings.playback_authorized = true;
    app.resume_track = Some("spotify:track:abc".into());

    app.toggle_play();

    assert!(app.queued_play.is_some());
    assert!(!app.show_devices, "startup is not a missing-device error");
}

/// Previous and Next move a restored track without starting playback.
#[test]
fn the_transport_works_on_a_restored_song_without_playing_it() {
    use crate::api::models::{PlayableItem, PlaylistItem, Track};
    use crate::model::PagedList;
    let row = |uri: &str| PlaylistItem {
        item: Some(PlayableItem::Track(Track {
            id: Some(uri.rsplit(':').next().unwrap().into()),
            uri: uri.into(),
            name: uri.into(),
            ..Default::default()
        })),
        ..Default::default()
    };
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.playlist_pages.insert(
        "pl1".into(),
        PlaylistPage {
            items: PagedList {
                items: vec![
                    row("spotify:track:one"),
                    row("spotify:track:two"),
                    row("spotify:track:three"),
                ],
                ..Default::default()
            },
            ..Default::default()
        },
    );
    app.resume_context = Some("spotify:playlist:pl1".into());
    app.resume_track = Some("spotify:track:two".into());
    app.resume_position_ms = 19_566;
    assert!(app.resume_only(), "loaded and current, but not playing");

    // Next steps to the following song, at its start, still not playing.
    app.apply(Action::Next, &ctx);
    assert_eq!(app.resume_track.as_deref(), Some("spotify:track:three"));
    assert_eq!(app.resume_position_ms, 0);
    assert!(
        app.queued_play.is_none() && app.local_list.is_none(),
        "skipping must not start the restored song"
    );
    // Use loaded row details for immediate display.
    let now = app.now_playing().expect("the new song is shown");
    assert!(now.resuming && !now.playing);
    assert_eq!(now.uri, "spotify:track:three");

    // Previous steps back from the start of a song.
    app.apply(Action::Previous, &ctx);
    assert_eq!(app.resume_track.as_deref(), Some("spotify:track:two"));

    // Past the threshold, Previous restarts instead, as it does while
    // playing.
    app.resume_position_ms = 19_566;
    app.apply(Action::Previous, &ctx);
    assert_eq!(app.resume_track.as_deref(), Some("spotify:track:two"));
    assert_eq!(app.resume_position_ms, 0, "it restarts the song");

    // The ends of the list wrap rather than dead-ending.
    app.apply(Action::Previous, &ctx);
    assert_eq!(app.resume_track.as_deref(), Some("spotify:track:one"));
    app.apply(Action::Previous, &ctx);
    assert_eq!(app.resume_track.as_deref(), Some("spotify:track:three"));

    // Play starts the selected track in its playlist.
    app.apply(Action::TogglePlay, &ctx);
    let request = app.queued_play.as_ref().expect("play starts it");
    assert_eq!(
        request.context_uri.as_deref(),
        Some("spotify:playlist:pl1"),
        "the playlist it was left in is kept"
    );
    assert_eq!(request.offset_uri.as_deref(), Some("spotify:track:three"));
}

/// A restored repeat mode drives local playback until the engine has a
/// song of its own.
#[test]
fn repeat_survives_a_restart_until_the_engine_has_a_song() {
    let mut app = headless_app();
    app.repeat_wanted = RepeatMode::from_api(RepeatMode::Track.api_name());
    assert_eq!(
        app.local_repeat(),
        RepeatMode::Track,
        "the first load after a restart repeats the song"
    );
    app.local.track = Some(crate::player::LocalTrack::default());
    app.local.repeat = RepeatMode::Off;
    assert_eq!(
        app.local_repeat(),
        RepeatMode::Off,
        "once playing, the engine's mode is the one saved"
    );
}

/// Changing songs by hand ends Repeat One and keeps repeating the
/// context, as Spotify does; restarting the song, or Repeat All, keeps
/// the mode (#1022).
#[test]
fn changing_songs_by_hand_ends_repeat_one() {
    let ctx = egui::Context::default();
    let playing = |repeat, position_ms| {
        let mut app = headless_app();
        app.local_ready = true;
        app.local.track = Some(crate::player::LocalTrack {
            uri: "spotify:track:one".into(),
            duration_ms: 200_000,
            ..Default::default()
        });
        app.local.playback = Playback::Paused;
        app.local.position_ms = position_ms;
        app.local.repeat = repeat;
        app
    };
    let changes = [
        Action::Next,
        Action::Previous,
        Action::PlayUris {
            uris: vec!["spotify:track:two".into()],
            index: 0,
        },
        Action::PlayFromRow {
            context: RowContext::Uris(Arc::from(vec!["spotify:track:two".to_string()])),
            uri: "spotify:track:two".into(),
            index: 0,
        },
        Action::PlayContext {
            uri: "spotify:playlist:pl1".into(),
            offset_uri: None,
            offset_index: None,
        },
        Action::ShufflePlay("spotify:playlist:pl1".into()),
    ];
    for action in changes {
        let label = format!("{action:?}");
        let mut app = playing(RepeatMode::Track, 1_000);
        app.apply(action, &ctx);
        assert_eq!(app.local.repeat, RepeatMode::Context, "{label}");
        assert_eq!(app.repeat_wanted, RepeatMode::Context, "{label}");
        app.backend.shutdown();
    }

    let mut app = playing(RepeatMode::Track, 10_000);
    app.apply(Action::Previous, &ctx);
    assert_eq!(
        app.local.repeat,
        RepeatMode::Track,
        "Previous that restarts the song keeps repeating it"
    );
    app.apply(Action::Seek(0), &ctx);
    assert_eq!(app.local.repeat, RepeatMode::Track, "seeking is no change");
    app.backend.shutdown();

    for repeat in [RepeatMode::Off, RepeatMode::Context] {
        let mut app = playing(repeat, 1_000);
        app.apply(Action::Next, &ctx);
        assert_eq!(app.local.repeat, repeat, "only Repeat One ends");
        app.backend.shutdown();
    }

    // A remote device's Repeat One ends the same way.
    let mut app = headless_app();
    crate::demo::populate(&mut app);
    app.local_ready = false;
    app.remote.as_mut().unwrap().state.repeat_state = "track".into();
    assert!(matches!(app.target(), Target::Remote(_)));
    app.apply(Action::Next, &ctx);
    assert_eq!(app.now_playing().unwrap().repeat, RepeatMode::Context);
    app.backend.shutdown();
}

/// A restored session keeps shuffle enabled when skipping.
#[test]
fn skipping_a_restored_song_keeps_shuffle_on() {
    use crate::api::models::{PlayableItem, PlaylistItem, Track};
    use crate::model::PagedList;
    let row = |uri: &str| PlaylistItem {
        item: Some(PlayableItem::Track(Track {
            uri: uri.into(),
            ..Default::default()
        })),
        ..Default::default()
    };
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.playlist_pages.insert(
        "pl1".into(),
        PlaylistPage {
            items: PagedList {
                items: vec![row("spotify:track:one"), row("spotify:track:two")],
                ..Default::default()
            },
            ..Default::default()
        },
    );
    app.resume_context = Some("spotify:playlist:pl1".into());
    app.resume_track = Some("spotify:track:one".into());
    app.shuffle_wanted = true;
    app.apply(Action::Next, &ctx);
    assert!(app.shuffle_wanted, "shuffle survives the skip");
    assert_eq!(
        app.resume_track.as_deref(),
        Some("spotify:track:two"),
        "a shuffled skip still lands on another song in the context"
    );
}

/// A selected list row loads without shuffle, then enables shuffle.
#[test]
fn a_chosen_row_in_a_list_never_loads_shuffled() {
    let request = PlayRequest::tracks(vec!["spotify:track:a".into(), "spotify:track:b".into()])
        .starting_at_index(1);
    let load = local_load(&request, true);
    assert_eq!(load.shuffle, None);
    assert_eq!(load.offset_index, Some(1));
    // Without a chosen row the list may shuffle from the start.
    let request = PlayRequest::tracks(vec!["spotify:track:a".into(), "spotify:track:b".into()]);
    assert_eq!(local_load(&request, true).shuffle, Some(true));
    // A context play keeps its shuffled load; the offset was already
    // picked to match.
    let request = PlayRequest::context("spotify:playlist:x").starting_at_uri("spotify:track:a");
    assert_eq!(local_load(&request, true).shuffle, Some(true));
}

/// A local row's offset must name the URI the player loaded, or Spirc
/// silently starts the context's first row instead.
#[test]
fn a_local_offset_is_written_as_the_player_keys_it() {
    // librespot reads the duration back as a number, so a padded playlist
    // URI is not the string its own loader produced.
    let raw = "spotify:local:The+Artist:An+Album:A+Song:0215";
    let key = local_file_key(raw);
    assert_eq!(key, "spotify:local:The+Artist:An+Album:A+Song:215");
    let request = PlayRequest::context("spotify:playlist:mix").starting_at_uri(raw);
    let load = local_load(&request, false);
    assert_eq!(load.offset_uri.as_deref(), Some(key.as_str()));
    // Other URIs are left exactly as they were.
    let request = PlayRequest::context("spotify:playlist:mix").starting_at_uri("spotify:track:a");
    assert_eq!(
        local_load(&request, false).offset_uri.as_deref(),
        Some("spotify:track:a")
    );
}

#[test]
fn soloist_binding_requires_one_exact_device_in_the_signed_in_account() {
    let mut app = test_app("soloist-bind");
    app.soloist_status = crate::soloist::Status::Ready {
        name: "Spotifast Soloist (specific)".into(),
        version: "test".into(),
        expires: u64::MAX,
    };
    app.devices = vec![Device {
        id: Some("unrelated".into()),
        name: "Spotifast Soloist".into(),
        ..Default::default()
    }];
    app.bind_soloist_device();
    assert!(app.soloist_device_id.is_none());
    let own = Device {
        id: Some("own".into()),
        name: "Spotifast Soloist (specific)".into(),
        ..Default::default()
    };
    app.devices.push(own.clone());
    app.bind_soloist_device();
    assert_eq!(app.soloist_device_id.as_deref(), Some("own"));
    app.devices.push(Device {
        id: Some("duplicate-name".into()),
        ..own
    });
    app.bind_soloist_device();
    assert!(app.soloist_device_id.is_none());
}

#[test]
fn stopping_soloist_clears_its_stale_snapshot_but_keeps_other_players() {
    let mut app = test_app("soloist-stop");
    for id in ["soloist", "speaker"] {
        app.soloist_device_id = Some("soloist".into());
        app.selected_device = Some(id.into());
        app.remote = Some(RemoteSnapshot {
            state: PlaybackState {
                device: Some(Device {
                    id: Some(id.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            received_at: Instant::now(),
        });
        let seq = app.remote_poll_seq.current();
        app.on_soloist(crate::soloist::Update::Status(
            crate::soloist::Status::Failed("stopped".into()),
        ));
        assert_eq!(app.remote.is_some(), id == "speaker");
        assert_eq!(app.selected_device.is_some(), id == "speaker");
        assert_eq!(
            app.remote_poll_seq.current(),
            seq + u64::from(id == "soloist")
        );
    }
}

/// Shared songs play through the same mixed queue as SoundCloud and YouTube.
#[test]
fn a_shared_song_plays_from_the_groups_list() {
    let mut app = test_app("shared-song");
    let song = crate::shared_songs::SharedSong {
        id: "0f8fad5b-d9cb-469f-a165-70867728950e".into(),
        title: "Midnight".into(),
        duration_ms: 180_000,
        by: "ana".into(),
        ..Default::default()
    };
    app.friends_feed.shared_songs = vec![song.clone()];
    app.apply(
        Action::PlayContext {
            uri: crate::shared_songs::LIBRARY.into(),
            offset_uri: Some(song.uri()),
            offset_index: Some(0),
        },
        &egui::Context::default(),
    );
    assert!(app.hybrid_owned());
    let commands = app.backend.take_hybrid_commands();
    app.backend.shutdown();
    assert!(
        commands.iter().any(|command| matches!(command,
            crate::backend::HybridCommand::Load { track, play: true, .. }
                if track.uri == song.uri() && track.name == "Midnight"
        )),
        "{commands:?}"
    );
}

/// Queued from anywhere, a shared file keeps its artist and length.
#[test]
fn a_queued_shared_song_keeps_its_details() {
    let mut app = test_app("shared-song-queued");
    let song = crate::shared_songs::SharedSong {
        id: "0f8fad5b-d9cb-469f-a165-70867728950e".into(),
        title: "Midnight".into(),
        artists: vec!["Ana".into()],
        duration_ms: 180_000,
        ..Default::default()
    };
    app.friends_feed.shared_songs = vec![song.clone()];
    let track = app.hybrid_track(&song.uri(), Some("Midnight"));
    app.backend.shutdown();
    assert_eq!(track.duration_ms, 180_000);
    assert_eq!(track.artists[0].name, "Ana");
}

/// The level the listener leaves Soloist at is saved for its next start.
#[test]
fn soloist_s_chosen_volume_is_saved() {
    let mut app = test_app("soloist-volume");
    app.settings_dirty = false;
    app.on_soloist(crate::soloist::Update::Volume(35));
    assert_eq!(app.settings.soloist_volume, Some(35));
    assert!(app.settings_dirty);
    app.settings_dirty = false;
    app.on_soloist(crate::soloist::Update::Volume(35));
    assert!(!app.settings_dirty, "the same level is not saved again");
    app.backend.shutdown();
}

/// Soloist starting again on a new default output says so, and carries on
/// playing only when it was playing.
#[test]
fn soloist_moving_to_a_new_output_resumes_only_what_was_playing() {
    use crate::soloist::{Status, Update};
    let ready = || Status::Ready {
        name: "Siphon Soloist (output)".into(),
        version: "test".into(),
        expires: u64::MAX,
    };
    for playing in [true, false] {
        let mut app = test_app("soloist-output");
        app.soloist_status = ready();
        app.devices = vec![Device {
            id: Some("own".into()),
            name: "Siphon Soloist (output)".into(),
            ..Default::default()
        }];
        app.bind_soloist_device();
        assert_eq!(app.soloist_device_id.as_deref(), Some("own"));
        app.backend.take_transfer_requests();

        app.on_soloist(Update::OutputMoved { playing });
        assert!(matches!(app.soloist_status, Status::Starting));
        assert!(app.soloist_changing_output);
        assert!(app.soloist_device_id.is_none());
        app.on_soloist(Update::Status(Status::Pairing {
            name: "Siphon Soloist (output)".into(),
            version: "test".into(),
        }));
        assert!(!app.soloist_changing_output);
        app.on_soloist(Update::Status(ready()));
        app.bind_soloist_device();
        assert_eq!(app.soloist_device_id.as_deref(), Some("own"));
        let transfers = app.backend.take_transfer_requests();
        if playing {
            assert!(
                matches!(transfers.as_slice(), [ApiRequest::Transfer { device_id, play: true }] if device_id == "own"),
                "{transfers:?}"
            );
        } else {
            assert!(transfers.is_empty(), "{transfers:?}");
        }
        assert!(!app.soloist_resume_play);
        app.backend.shutdown();
    }
}

/// Turning Soloist off while it changes output leaves nothing behind.
#[test]
fn turning_soloist_off_while_it_changes_output_clears_the_move() {
    use crate::soloist::{Status, Update};
    let mut app = test_app("soloist-output-off");
    app.soloist_status = Status::Ready {
        name: "Siphon Soloist (output)".into(),
        version: "test".into(),
        expires: u64::MAX,
    };
    app.on_soloist(Update::OutputMoved { playing: true });
    assert!(app.soloist_changing_output && app.soloist_resume_play);
    app.apply(Action::SetSoloist(false), &egui::Context::default());
    assert!(!app.soloist_changing_output);
    assert!(!app.soloist_resume_play);
    // A move reported by a player already turned off changes nothing.
    app.on_soloist(Update::OutputMoved { playing: true });
    assert!(matches!(app.soloist_status, Status::Off));
    assert!(!app.soloist_changing_output);
    app.backend.shutdown();
}

/// Soloist steps aside for a mixed playlist and comes back by itself.
#[test]
fn soloist_comes_back_after_mixed_playback() {
    let mut app = test_app("soloist-returns");
    app.settings.soloist_enabled = true;
    app.playback_owner = PlaybackOwner::SpotifyConnect;
    app.enter_hybrid_for_test();
    assert!(!app.settings.soloist_enabled);
    assert!(app.settings.soloist_resume);
    app.leave_hybrid_for_test();
    assert!(!app.settings.soloist_resume);
    assert!(
        app.actions
            .iter()
            .any(|action| matches!(action, Action::SetSoloist(true)))
    );
    app.backend.shutdown();
}

#[test]
fn mixed_playback_turns_off_soloist_before_taking_output() {
    let mut app = test_app("mixed-soloist-handoff");
    app.settings.soloist_enabled = true;
    app.soloist_device_id = Some("soloist".into());
    app.selected_device = Some("soloist".into());
    start_hybrid_fixture(&mut app);
    assert!(app.hybrid_owned());
    assert!(!app.settings.soloist_enabled);
    assert!(app.soloist_device_id.is_none());
    assert!(matches!(app.soloist_status, crate::soloist::Status::Off));
    app.apply(Action::SetSoloist(true), &egui::Context::default());
    assert!(!app.settings.soloist_enabled);
    assert!(app.hybrid_owned());
    app.backend.shutdown();
}

fn local_refusal(sequence: u64) -> LocalState {
    LocalState {
        playback: Playback::Stopped,
        error: Some(crate::player::AUDIO_KEY_REFUSED.into()),
        track_sequence: sequence,
        ..LocalState::default()
    }
}

fn local_retry(sequence: u64) -> LocalState {
    LocalState {
        playback: Playback::Loading,
        loading: true,
        track_sequence: sequence,
        ..LocalState::default()
    }
}

fn local_playing(sequence: u64) -> LocalState {
    LocalState {
        playback: Playback::Playing,
        position_at: Some(Instant::now()),
        track_sequence: sequence,
        ..LocalState::default()
    }
}

#[test]
fn a_refused_audio_key_brings_up_its_banner_instead_of_a_toast() {
    let mut app = test_app("audio-key-banner");
    app.handle_local(local_refusal(1));
    assert!(app.audio_key_banner);
    assert!(app.toasts.is_empty(), "the banner says it, not a toast");

    // Trying again and failing again keeps the one banner.
    app.handle_local(local_retry(1));
    assert!(app.audio_key_banner, "a retry does not take it away");
    app.handle_local(local_refusal(1));
    assert!(app.audio_key_banner);
    assert!(app.toasts.is_empty());

    // A song that plays here takes it away.
    app.handle_local(local_retry(2));
    app.handle_local(local_playing(2));
    assert!(!app.audio_key_banner);
}

#[test]
fn a_closed_audio_key_banner_waits_for_a_song_to_play() {
    let ctx = egui::Context::default();
    let mut app = test_app("audio-key-banner-closed");
    app.handle_local(local_refusal(1));
    app.apply(Action::CloseAudioKeyBanner, &ctx);
    assert!(!app.audio_key_banner);

    // The same failure again only toasts, in plain words.
    app.handle_local(local_retry(1));
    app.handle_local(local_refusal(1));
    assert!(!app.audio_key_banner, "closed until a song plays");
    assert_eq!(app.toasts.len(), 1);
    assert_eq!(
        app.toasts[0].message,
        "Spotify won't let this computer play this song right now."
    );

    // After a song played, the next refusal is news again.
    app.handle_local(local_retry(2));
    app.handle_local(local_playing(2));
    app.handle_local(local_retry(3));
    app.handle_local(local_refusal(3));
    assert!(app.audio_key_banner);
    assert_eq!(app.toasts.len(), 1);
}

#[test]
fn choosing_a_device_or_signing_out_takes_the_audio_key_banner_away() {
    let ctx = egui::Context::default();
    let mut app = test_app("audio-key-banner-device");
    app.handle_local(local_refusal(1));
    app.apply(Action::PlayOnAnotherDevice, &ctx);
    assert!(app.show_devices, "the device picker opens");
    app.apply(Action::PlayOnAnotherDevice, &ctx);
    assert!(app.show_devices, "and stays open");
    assert!(app.audio_key_banner, "until a device is chosen");
    app.apply(Action::Transfer("phone".into()), &ctx);
    assert!(!app.audio_key_banner);

    app.audio_key_banner = true;
    app.handle_auth(AuthStatus::SignedOut);
    assert!(!app.audio_key_banner);
}

#[test]
fn translated_context_labels_preserve_spotify_names() {
    use crate::i18n::Locale;
    use clap::ValueEnum;
    let mut app = headless_app();
    let today = jiff::Zoned::now().strftime("%Y-%m-%d").to_string();
    let title = "Home {date} 夜";
    app.track_cache.insert(
        "xyz".into(),
        crate::api::models::Track {
            id: Some("xyz".into()),
            uri: "spotify:track:xyz".into(),
            name: title.into(),
            ..Default::default()
        },
    );
    app.library.playlists = Loadable::Loaded(vec![crate::api::models::Playlist {
        id: "pl9".into(),
        uri: "spotify:playlist:pl9".into(),
        name: title.into(),
        ..Default::default()
    }]);
    for &locale in Locale::value_variants() {
        app.locale = locale;
        app.holds.assumed_context.clear();
        assert_eq!(
            app.queue_playlist_name(),
            gettext(locale, "Queue {date}").replace("{date}", &today)
        );
        for (uri, expected, page) in [
            (
                "spotify:playlist:pl9",
                title.into(),
                Some(Page::Playlist("pl9".into())),
            ),
            (
                "spotify:playlist:unloaded",
                gettext(locale, "Playlist").into_owned(),
                Some(Page::Playlist("unloaded".into())),
            ),
            (
                "spotify:user:me:collection",
                gettext(locale, "Liked Songs").into_owned(),
                Some(Page::LikedSongs),
            ),
            (
                "spotify:station:track:xyz",
                gettext(locale, "{track} Radio").replace("{track}", title),
                Some(Page::Radio("spotify:track:xyz".into())),
            ),
        ] {
            app.holds.assumed_context.set(AssumedContext {
                uri: uri.into(),
                shuffle: None,
            });
            let from = app.playing_from().unwrap();
            assert_eq!(from.name, expected);
            assert_eq!(from.page, page);
            if uri.starts_with("spotify:station:") {
                assert_eq!(app.queue_playlist_name(), expected);
            }
        }
    }
}

/// The queue names where the playing song comes from and opens it.
/// A radio has no page; a context whose name has not loaded is still
/// named by kind so it can open.
#[test]
fn playing_from_names_the_context_and_its_page() {
    let mut app = headless_app();
    assert_eq!(app.playing_from(), None, "no context, no line");
    let assume = |app: &mut App, uri: &str| {
        app.holds.assumed_context.set(AssumedContext {
            uri: uri.into(),
            shuffle: None,
        });
    };
    let named = |app: &App| {
        let from = app.playing_from().expect("a context is playing");
        (from.name, from.page)
    };

    app.library.playlists = Loadable::Loaded(vec![crate::api::models::Playlist {
        id: "pl9".into(),
        uri: "spotify:playlist:pl9".into(),
        name: "Long Way Home".into(),
        ..Default::default()
    }]);
    assume(&mut app, "spotify:playlist:pl9");
    assert_eq!(
        named(&app),
        ("Long Way Home".into(), Some(Page::Playlist("pl9".into())))
    );
    assume(&mut app, "spotify:playlist:unloaded");
    assert_eq!(
        named(&app),
        ("Playlist".into(), Some(Page::Playlist("unloaded".into())))
    );

    app.album_pages.insert(
        "alb1".into(),
        AlbumPage {
            album: Loadable::Loaded(crate::api::models::Album {
                id: "alb1".into(),
                uri: "spotify:album:alb1".into(),
                name: "Black Sands".into(),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    assume(&mut app, "spotify:album:alb1");
    assert_eq!(
        named(&app),
        ("Black Sands".into(), Some(Page::Album("alb1".into())))
    );

    assume(&mut app, "spotify:user:me:collection");
    assert_eq!(named(&app), ("Liked Songs".into(), Some(Page::LikedSongs)));

    app.track_cache.insert(
        "xyz".into(),
        crate::api::models::Track {
            id: Some("xyz".into()),
            uri: "spotify:track:xyz".into(),
            name: "Wish You Were Here".into(),
            ..Default::default()
        },
    );
    assume(&mut app, "spotify:station:track:xyz");
    assert_eq!(
        named(&app),
        (
            "Wish You Were Here Radio".into(),
            Some(Page::Radio("spotify:track:xyz".into()))
        )
    );
    assume(&mut app, "spotify:station:track:uncached");
    assert_eq!(
        named(&app),
        (
            "Radio".into(),
            Some(Page::Radio("spotify:track:uncached".into()))
        )
    );
    assume(&mut app, "spotify:station:playlist:pl9");
    assert_eq!(
        named(&app),
        (
            "Long Way Home Radio".into(),
            Some(Page::Radio("spotify:playlist:pl9".into()))
        )
    );
}

#[test]
fn optimistic_local_seek_holds_position_until_player_confirms_seek() {
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:test1234".into(),
        title: "Test Track".into(),
        duration_ms: 180_000,
        ..Default::default()
    });
    app.local.position_ms = 10_000;
    app.local.playback = Playback::Playing;
    app.local.seek_sequence = 1;

    assert!(app.now_playing().is_some_and(|n| n.position_ms >= 10_000));

    app.seek(95_000);
    assert_eq!(app.holds.local_position.peek(), Some(&95_000));

    let now = app.now_playing().expect("now playing");
    assert!(now.position_ms >= 95_000 && now.position_ms < 96_000);

    let mut stale_state = app.local.clone();
    stale_state.position_ms = 11_000;
    app.handle_local(stale_state);
    assert_eq!(app.holds.local_position.peek(), Some(&95_000));
    assert!(app.now_playing().is_some_and(|n| n.position_ms >= 95_000));

    let mut confirmed_state = app.local.clone();
    confirmed_state.seek_sequence = 2;
    confirmed_state.position_ms = 95_200;
    app.handle_local(confirmed_state);
    assert_eq!(app.holds.local_position.peek(), None);
    assert_eq!(app.now_playing().map(|n| n.position_ms), Some(95_200));
}

#[test]
fn two_toggle_play_actions_in_one_batch_return_to_playing() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        title: "A".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.refresh_frame_now();
    assert!(app.now_playing().expect("playing").playing);
    app.actions.push(Action::TogglePlay);
    app.actions.push(Action::TogglePlay);
    app.apply_actions(&ctx);
    assert!(
        app.now_playing().expect("playing").playing,
        "the second toggle must see the first pause, not the drawing snapshot"
    );
}

#[test]
fn transferring_back_takes_the_connect_session_without_replaying_a_snapshot() {
    for playing in [false, true] {
        for snapshot in ["fresh", "stale", "missing"] {
            let mut app = test_app(&format!("transfer-back-{playing}-{snapshot}"));
            app.local_ready = true;
            app.local_device_id = Some("this-computer".into());
            app.local = LocalState {
                connected: true,
                playback: Playback::Stopped,
                track: Some(crate::player::LocalTrack {
                    uri: "spotify:track:bellaire".into(),
                    ..Default::default()
                }),
                track_sequence: 3,
                ..Default::default()
            };
            app.selected_device = Some("phone".into());
            app.remote = Some(RemoteSnapshot {
                state: PlaybackState {
                    is_playing: playing,
                    progress_ms: Some(65_000),
                    item: Some(queued_song("spotify:track:metallica")),
                    device: Some(crate::api::models::Device {
                        id: Some("phone".into()),
                        is_active: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                received_at: Instant::now(),
            });
            app.on_now_playing_changed();
            let upcoming = [
                "spotify:track:metallica",
                "spotify:track:extra",
                "spotify:track:context",
            ];
            app.queue = loaded_queue("spotify:track:metallica", &upcoming);
            app.manual_queue = upcoming[..2].iter().map(|uri| uri.to_string()).collect();
            // Old local restoration data must not be appended to the transfer.
            app.resume_track = Some("spotify:track:metallica".into());
            app.resume_queue = vec!["spotify:track:old-queue".into()];
            app.local_list = Some(vec!["spotify:track:bellaire".into()]);
            match snapshot {
                "stale" => app.remote.as_mut().unwrap().received_at = Instant::now() - REMOTE_FRESH,
                "missing" => app.remote = None,
                _ => {}
            }
            app.backend.take_player_commands();
            app.transfer("this-computer".into());
            assert_eq!(
                app.backend.take_player_commands(),
                [PlayerCommand::Transfer]
            );
            assert!(app.local_list.is_none());
            assert!(app.resume_queue.is_empty());
            assert_eq!(queue_uris(&app).1, upcoming);

            // Loading arrives before TrackChanged and still carries the
            // old local song. Keep showing the remote song through it.
            let loading = LocalState {
                playback: Playback::Loading,
                ..app.local.clone()
            };
            app.handle_local(loading);
            if snapshot == "fresh" {
                assert_eq!(app.now_playing().unwrap().uri, "spotify:track:metallica");
            }
            assert_eq!(queue_uris(&app).1, upcoming);

            let transferred = LocalState {
                connected: true,
                playback: if playing {
                    Playback::Playing
                } else {
                    Playback::Paused
                },
                track: Some(crate::player::LocalTrack {
                    uri: "spotify:track:metallica".into(),
                    duration_ms: 300_000,
                    ..Default::default()
                }),
                position_ms: 65_000,
                track_sequence: 4,
                ..Default::default()
            };
            app.handle_local(transferred.clone());
            let now = app.now_playing().unwrap();
            assert_eq!(now.uri, "spotify:track:metallica");
            assert_eq!(now.position_ms, 65_000);
            assert_eq!(now.playing, playing);
            assert_eq!(app.target(), Target::Local);
            assert_eq!(queue_uris(&app).1, upcoming);
            assert_eq!(
                app.manual_queue.len(),
                2,
                "handoff does not consume a queued copy"
            );
            assert!(app.backend.take_queue_requests().is_empty());
            // Selecting this computer again must not suppress the next advance.
            app.transfer("this-computer".into());
            assert!(app.backend.take_player_commands().is_empty());
            app.handle_local(LocalState {
                track_sequence: 5,
                ..transferred
            });
            assert_eq!(queue_uris(&app).1, upcoming[1..]);
            assert_eq!(app.manual_queue, ["spotify:track:extra"]);
            app.backend.shutdown();
        }
    }
}

#[test]
fn a_frame_snapshot_does_not_freeze_local_after_remote_handoff() {
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:local".into(),
        title: "Local".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.refresh_frame_now();
    assert_eq!(app.now_playing().expect("local").uri, "spotify:track:local");
    app.local.track = None;
    app.local.playback = Playback::Stopped;
    app.remote = Some(RemoteSnapshot {
        state: PlaybackState {
            is_playing: true,
            item: Some(PlayableItem::Track(Track {
                id: Some("remote".into()),
                uri: "spotify:track:remote".into(),
                name: "Remote".into(),
                ..Track::default()
            })),
            ..Default::default()
        },
        received_at: Instant::now(),
    });
    assert_eq!(
        app.now_playing().expect("stale snapshot").uri,
        "spotify:track:local"
    );
    app.refresh_frame_now();
    assert_eq!(
        app.now_playing().expect("handoff").uri,
        "spotify:track:remote"
    );
}

/// Playing music keeps the saved resume point fresh on its own, so a
/// session that ends without a goodbye resumes close to where it was.
#[test]
fn playing_music_saves_the_resume_point_now_and_again() {
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    let ctx = egui::Context::default();
    let pass = |app: &mut App| {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.background_frame(ui.ctx());
        });
        output.textures_delta.clear();
    };
    pass(&mut app);
    let saved = app.last_session_save;

    pass(&mut app);
    assert_eq!(app.last_session_save, saved, "no save while it is fresh");

    app.last_session_save = Instant::now() - SESSION_REFRESH - Duration::from_secs(1);
    app.session_dirty = false;
    pass(&mut app);
    assert!(!app.session_dirty);
    assert!(
        app.last_session_save.elapsed() < SESSION_REFRESH,
        "saved again"
    );
}

/// eframe runs only the logic of a hidden, minimised or occluded window,
/// so the logic pass alone must ask for the next one. Otherwise a window
/// on another workspace sleeps until something else wakes it, and stops
/// polling the playing device and updating the media controls.
#[test]
fn logic_pass_alone_schedules_the_next_one_while_playing() {
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    assert!(app.now_playing().is_some_and(|now| now.playing));

    let ctx = egui::Context::default();
    let delays = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = std::sync::Arc::clone(&delays);
    ctx.set_request_repaint_callback(move |info| {
        seen.lock().unwrap().push(info.delay);
    });
    // The first pass settles start-up work (zoom, fonts) that asks for an
    // immediate pass of its own; the steady state is what matters.
    for _ in 0..3 {
        delays.lock().unwrap().clear();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.background_frame(ui.ctx());
        });
        output.textures_delta.clear();
    }

    let soonest = delays.lock().unwrap().iter().copied().min();
    assert!(
        soonest.is_some_and(|delay| delay > Duration::ZERO && delay <= Duration::from_millis(250)),
        "a hidden window's logic must wake again within 250 ms while playing, \
             without spinning; asked for {soonest:?}"
    );
}

#[test]
fn local_idle_repaint_is_twenty_seconds_not_four() {
    let mut app = headless_app();
    assert_eq!(app.connected_repaint_interval(), REMOTE_POLL_ACTIVE);
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Paused;
    assert_eq!(
        app.connected_repaint_interval(),
        REMOTE_POLL_IDLE,
        "paused local UI wait is 20s (already the API interval); 4s was only a tighter wake-up"
    );
}

/// Nobody can see the window and nothing plays: the poll slows to 30s.
/// Music playing anywhere keeps it at its usual pace, for the media
/// controls.
#[test]
fn an_unseen_idle_window_polls_less_often() {
    let mut app = headless_app();
    app.budget = crate::power::Budget::Background;
    assert_eq!(app.connected_repaint_interval(), REMOTE_POLL_UNSEEN);
    app.budget = crate::power::Budget::Saver;
    assert_eq!(app.connected_repaint_interval(), REMOTE_POLL_ACTIVE);
}

/// A poll asked for soon, after a transfer or a remote command, stays
/// soon while nobody can see the window.
#[test]
fn a_poll_asked_for_soon_is_not_put_off_while_unseen() {
    let mut app = headless_app();
    app.budget = crate::power::Budget::Background;
    app.poll_remote_soon();
    let due_in = app
        .remote_poll_interval()
        .0
        .saturating_sub(app.remote_polled_at.elapsed());
    assert!(due_in <= Duration::from_millis(700), "due in {due_in:?}");
}

/// Playback polls, which spend the Web API quota, run at most every 15s
/// even while the logic wakes more often.
#[test]
fn playback_polls_run_at_most_every_fifteen_seconds() {
    let mut app = headless_app();
    assert_eq!(app.remote_poll_interval(), (REMOTE_POLL_MIN, false));
    app.budget = crate::power::Budget::Background;
    assert_eq!(app.remote_poll_interval(), (REMOTE_POLL_UNSEEN, false));
    app.selected_device = Some("phone".into());
    app.remote = Some(RemoteSnapshot {
        state: PlaybackState {
            is_playing: true,
            item: Some(queued_song("spotify:track:a")),
            ..Default::default()
        },
        received_at: Instant::now(),
    });
    assert_eq!(app.connected_repaint_interval(), REMOTE_POLL_ACTIVE);
    assert_eq!(app.remote_poll_interval(), (REMOTE_POLL_MIN, false));
    app.selected_device = None;
    app.remote = None;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Paused;
    assert_eq!(app.remote_poll_interval(), (REMOTE_POLL_IDLE, false));
}

/// A command or switch another device accepted keeps the usual pace for a
/// while, so a lagging answer is checked again before the optimistic hold
/// ends. A refused command does not.
#[test]
fn a_remote_command_keeps_the_usual_poll_pace_for_a_while() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.selected_device = Some("phone".into());
    assert_eq!(app.remote_poll_interval(), (REMOTE_POLL_MIN, false));

    app.handle_api(ApiResponse::Remote {
        action: RemoteAction::Pause,
        result: Err(crate::api::ApiError::RateLimited),
    });
    app.handle_api(ApiResponse::Transferred {
        device_id: "phone".into(),
        result: Err(crate::api::ApiError::RateLimited),
    });
    assert!(app.remote_command_at.is_none());

    app.handle_api(ApiResponse::Remote {
        action: RemoteAction::Pause,
        result: Ok(()),
    });
    assert_eq!(app.remote_poll_interval(), (REMOTE_POLL_ACTIVE, false));
    app.remote_polled_at = Instant::now() - Duration::from_millis(4_100);
    app.poll_remote_if_due();
    assert!(app.remote_poll_pending, "polled at the usual pace");

    app.remote_poll_pending = false;
    app.remote_polled_at = Instant::now() - Duration::from_millis(4_100);
    app.remote_command_at = Some(Instant::now() - REMOTE_COMMAND_WINDOW);
    assert_eq!(app.remote_poll_interval(), (REMOTE_POLL_MIN, false));
    app.poll_remote_if_due();
    assert!(!app.remote_poll_pending, "back to 15s once the window ends");

    app.handle_api(ApiResponse::Transferred {
        device_id: "phone".into(),
        result: Ok(()),
    });
    assert_eq!(app.remote_poll_interval(), (REMOTE_POLL_ACTIVE, false));
}

/// A song on another device is polled again a second after it should
/// end. An answer that still reports it, a moment from its end, does not
/// bring another early poll within 15s.
#[test]
fn a_remote_song_end_is_polled_early_once() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.selected_device = Some("phone".into());
    let song = |progress_ms, received_at| RemoteSnapshot {
        state: PlaybackState {
            is_playing: true,
            progress_ms: Some(progress_ms),
            item: Some(crate::api::models::PlayableItem::Track(
                crate::api::models::Track {
                    uri: "spotify:track:a".into(),
                    duration_ms: 180_000,
                    ..Default::default()
                },
            )),
            ..Default::default()
        },
        received_at,
    };
    let now = Instant::now();
    app.remote_polled_at = now;
    app.remote = Some(song(175_000, now));
    assert_eq!(app.remote_poll_interval(), (Duration::from_secs(6), true));

    let late = Instant::now() - Duration::from_secs(16);
    app.remote_polled_at = late;
    app.remote = Some(song(175_000, late));
    app.poll_remote_if_due();
    assert!(app.remote_poll_pending, "the regular poll is due");
    assert!(
        app.remote_end_polled_at.is_none(),
        "a late regular poll is not the early one"
    );
    app.remote_poll_pending = false;

    let earlier = Instant::now() - Duration::from_secs(7);
    app.remote_polled_at = earlier;
    app.remote = Some(song(175_000, earlier));
    app.poll_remote_if_due();
    assert!(app.remote_poll_pending, "the song's end is polled");
    assert!(app.remote_end_polled_at.is_some());

    let earlier = Instant::now() - Duration::from_secs(2);
    app.remote_poll_pending = false;
    app.remote_polled_at = earlier;
    app.remote = Some(song(179_500, earlier));
    app.poll_remote_if_due();
    assert!(!app.remote_poll_pending, "no second early poll");
    assert_eq!(app.remote_poll_interval(), (REMOTE_POLL_MIN, false));

    app.remote_end_polled_at = None;
    app.remote.as_mut().unwrap().state.is_playing = false;
    assert_eq!(app.remote_poll_interval(), (REMOTE_POLL_MIN, false));
}

/// Another device taking over stops this computer while the last poll
/// still names it, so playback is polled again at once: otherwise Play
/// would pull the music back from the other device.
#[test]
fn a_takeover_by_another_device_is_polled_at_once() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.local_ready = true;
    app.local_device_id = Some("this-computer".into());
    let playing = LocalState {
        connected: true,
        playback: Playback::Playing,
        track: Some(crate::player::LocalTrack {
            uri: "spotify:track:a".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    app.local = playing.clone();
    app.remote = Some(RemoteSnapshot {
        state: PlaybackState {
            is_playing: true,
            item: Some(queued_song("spotify:track:a")),
            device: Some(crate::api::models::Device {
                id: Some("this-computer".into()),
                is_active: true,
                ..Default::default()
            }),
            ..Default::default()
        },
        received_at: Instant::now(),
    });
    app.remote_polled_at = Instant::now();

    app.handle_local(LocalState {
        playback: Playback::Stopped,
        ..playing
    });
    assert!(matches!(app.target(), Target::Local));
    app.poll_remote_if_due();
    assert!(app.remote_poll_pending, "polled at once");
}

fn draw_collection_actions(
    ctx: &egui::Context,
    app: &mut App,
    uri: &str,
    events: Vec<egui::Event>,
) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            crate::ui::collection::actions_row(
                app,
                ui,
                crate::ui::collection::Actions {
                    play_uri: Some(uri.to_owned()),
                    view: None,
                    saved: None,
                    saved_icons: (
                        crate::theme::Icon::CirclePlus,
                        crate::theme::Icon::CircleCheck,
                    ),
                    saved_tooltips: ("".into(), "".into()),
                    owned_playlist: None,
                    reload: None,
                    name: "Test",
                    save_radio: None,
                    plays_shown_rows: false,
                },
                None,
            );
        },
    );
    output.textures_delta.clear();
    app.apply_actions(ctx);
}

fn click_collection_action(ctx: &egui::Context, app: &mut App, uri: &str, position: egui::Pos2) {
    let click = vec![
        egui::Event::PointerMoved(position),
        egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ];
    draw_collection_actions(ctx, app, uri, vec![]);
    draw_collection_actions(ctx, app, uri, click);
}

#[test]
fn shuffle_selected_without_a_device_applies_when_collection_play_starts() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    let remote = app.remote.take().expect("demo remote playback");
    app.local_ready = false;
    app.local_device_id = None;
    app.local_playback = LocalPlayback::Unavailable;
    app.local.connected = false;
    app.selected_device = None;
    app.shuffle_wanted = false;
    assert!(matches!(app.target(), Target::Remote(None)));

    click_collection_action(
        &ctx,
        &mut app,
        "spotify:playlist:pl0",
        egui::pos2(87.0, 28.0),
    );
    assert!(app.playing_context_shuffle());
    assert!(app.remote.is_none(), "Shuffle must not start playback");
    assert!(app.backend.take_remote_play_requests().is_empty());
    assert!(
        app.backend.take_remote_shuffle_requests().is_empty(),
        "without an active device, Shuffle stays pending instead of calling Spotify"
    );
    assert!(
        app.toasts.is_empty(),
        "selecting a pending mode shows no error"
    );

    let playing_context = remote
        .state
        .context
        .as_ref()
        .expect("demo playing context")
        .uri
        .clone();
    assert_ne!(playing_context, "spotify:playlist:pl0");
    app.remote = Some(remote);
    click_collection_action(
        &ctx,
        &mut app,
        "spotify:playlist:pl0",
        egui::pos2(28.0, 28.0),
    );

    let requests = app.backend.take_remote_play_requests();
    assert!(matches!(
        requests.as_slice(),
        [ApiRequest::ShufflePlay { device_id: Some(device), play }]
            if device == "remote1" && play.context_uri.as_deref() == Some("spotify:playlist:pl0")
    ));
    app.backend.shutdown();
}

#[test]
fn player_bar_uses_pending_shuffle_without_a_device() {
    use egui::accesskit::{Action as AccessibleAction, ActionRequest, Toggled, TreeId};

    fn draw_player_bar(
        ctx: &egui::Context,
        app: &mut App,
        events: Vec<egui::Event>,
    ) -> egui::accesskit::TreeUpdate {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| crate::ui::player_bar::show(app, ui),
        );
        output.textures_delta.clear();
        app.apply_actions(ctx);
        output.platform_output.accesskit_update.unwrap()
    }

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = headless_app();
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    app.remote.take().expect("demo remote playback");
    app.local_ready = false;
    app.local_device_id = None;
    app.local_playback = LocalPlayback::Unavailable;
    app.local.connected = false;
    app.selected_device = None;
    app.shuffle_wanted = false;
    assert!(app.now_playing().is_none());

    click_collection_action(
        &ctx,
        &mut app,
        "spotify:playlist:pl0",
        egui::pos2(87.0, 28.0),
    );
    assert!(app.playing_context_shuffle());

    draw_player_bar(&ctx, &mut app, Vec::new());
    let enabled = draw_player_bar(&ctx, &mut app, Vec::new());
    let (shuffle_id, shuffle_node) = enabled
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Shuffle"))
        .expect("player-bar Shuffle button");
    assert_eq!(shuffle_node.toggled(), Some(Toggled::True));

    draw_player_bar(
        &ctx,
        &mut app,
        vec![egui::Event::AccessKitActionRequest(ActionRequest {
            target_tree: TreeId::ROOT,
            target_node: *shuffle_id,
            action: AccessibleAction::Click,
            data: None,
        })],
    );
    assert!(!app.playing_context_shuffle());

    let disabled = draw_player_bar(&ctx, &mut app, Vec::new());
    let shuffle_node = &disabled
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Shuffle"))
        .expect("player-bar Shuffle button")
        .1;
    assert_eq!(shuffle_node.toggled(), Some(Toggled::False));
    assert!(app.backend.take_remote_shuffle_requests().is_empty());
    app.backend.shutdown();
}

#[test]
fn shuffle_targets_active_remote_playback_without_a_device_id() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    app.local_ready = false;
    app.selected_device = None;
    app.shuffle_wanted = false;
    app.remote
        .as_mut()
        .unwrap()
        .state
        .device
        .as_mut()
        .unwrap()
        .id = None;
    assert!(matches!(app.target(), Target::Remote(None)));

    click_collection_action(
        &ctx,
        &mut app,
        "spotify:playlist:pl0",
        egui::pos2(87.0, 28.0),
    );
    assert!(matches!(
        app.backend.take_remote_shuffle_requests().as_slice(),
        [ApiRequest::Remote {
            action: RemoteAction::Shuffle(true),
            device_id: None,
        }]
    ));
    app.backend.shutdown();
}

fn remote_volume_app() -> App {
    let mut app = headless_app();
    crate::demo::populate(&mut app);
    app.local_ready = false;
    app.frame_now = None;
    app.remote
        .as_mut()
        .unwrap()
        .state
        .device
        .as_mut()
        .unwrap()
        .volume_percent = Some(40);
    app
}

fn report_remote_volume(app: &mut App, seq: u64, percent: Option<u8>) {
    let mut state = app.remote.as_ref().unwrap().state.clone();
    state.device.as_mut().unwrap().volume_percent = percent;
    app.remote_poll_seq = Latest::awaiting(seq);
    app.handle_api(ApiResponse::PlaybackState {
        seq,
        result: Ok(Some(state)),
    });
}

#[test]
fn remote_volume_waits_for_a_poll_sent_after_its_write_completes() {
    let mut app = remote_volume_app();
    app.remote.as_mut().unwrap().received_at = Instant::now() - Duration::from_secs(30);
    app.remote_poll_seq = Latest::awaiting(7);
    app.set_volume(65, true);
    let request = app.holds.remote_volume_request.current();
    assert_eq!(app.now_playing().unwrap().volume_percent, 65);

    // Neither the poll already in flight nor one sent while the write is
    // waiting on Spotify can overrule the volume chosen here.
    for seq in [7, 8] {
        report_remote_volume(&mut app, seq, Some(40));
        assert_eq!(app.now_playing().unwrap().volume_percent, 65);
        assert!(app.holds.remote_volume.is_some());
    }
    app.handle_api(ApiResponse::PlaybackState {
        seq: 8,
        result: Err(crate::api::ApiError::RateLimited),
    });
    assert_eq!(app.now_playing().unwrap().volume_percent, 65);

    app.handle_api(ApiResponse::Remote {
        action: RemoteAction::Volume {
            percent: 65,
            request,
        },
        result: Ok(()),
    });
    report_remote_volume(&mut app, 8, Some(40));
    assert_eq!(app.now_playing().unwrap().volume_percent, 65);
    assert!(app.holds.remote_volume.is_some());

    report_remote_volume(&mut app, 9, Some(40));
    assert_eq!(app.now_playing().unwrap().volume_percent, 65);
    assert!(app.holds.remote_volume.is_some());
    assert!(app.remote_recheck_at.is_some());
    // Receiving that same response again is not a second fresh poll.
    report_remote_volume(&mut app, 9, Some(40));
    assert_eq!(app.now_playing().unwrap().volume_percent, 65);

    report_remote_volume(&mut app, 10, Some(65));
    assert!(app.holds.remote_volume.is_none());
    assert_eq!(app.now_playing().unwrap().volume_percent, 65);
    app.backend.shutdown();
}

#[test]
fn remote_volume_accepts_a_fresh_change_elsewhere_but_not_a_missing_value() {
    let mut app = remote_volume_app();
    app.set_volume(65, true);
    app.handle_api(ApiResponse::Remote {
        action: RemoteAction::Volume {
            percent: 65,
            request: app.holds.remote_volume_request.current(),
        },
        result: Ok(()),
    });
    report_remote_volume(&mut app, 1, None);
    assert_eq!(app.now_playing().unwrap().volume_percent, 65);
    assert!(app.holds.remote_volume.is_some());

    report_remote_volume(&mut app, 2, Some(35));
    assert_eq!(app.now_playing().unwrap().volume_percent, 65);
    assert!(app.holds.remote_volume.is_some());
    report_remote_volume(&mut app, 3, Some(35));
    assert!(app.holds.remote_volume.is_none());
    assert_eq!(app.now_playing().unwrap().volume_percent, 35);
    app.backend.shutdown();
}

#[test]
fn remote_volume_slider_and_relative_adjustments_keep_the_pending_level() {
    fn slider_value(ctx: &egui::Context, app: &mut App) -> u8 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| crate::ui::player_bar::show(app, ui),
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Volume (%)"))
            .expect("player-bar volume slider")
            .1
            .numeric_value()
            .unwrap()
            .round() as u8
    }

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = remote_volume_app();
    app.attach(&ctx);
    slider_value(&ctx, &mut app);
    assert_eq!(slider_value(&ctx, &mut app), 40);
    app.set_volume(65, true);
    report_remote_volume(&mut app, 1, Some(40));
    assert_eq!(slider_value(&ctx, &mut app), 65);

    app.apply(Action::VolumeBy(-5), &ctx);
    assert_eq!(slider_value(&ctx, &mut app), 60);
    app.apply(Action::ToggleMute, &ctx);
    assert_eq!(slider_value(&ctx, &mut app), 0);
    app.apply(Action::ToggleMute, &ctx);
    assert_eq!(slider_value(&ctx, &mut app), 60);
    app.backend.shutdown();
}

#[test]
fn remote_volume_ignores_old_write_results_and_unrelated_failures() {
    for old_result in [Ok(()), Err(crate::api::ApiError::RateLimited)] {
        let mut app = remote_volume_app();
        app.set_volume(50, true);
        let old_request = app.holds.remote_volume_request.current();
        app.set_volume(65, true);
        let request = app.holds.remote_volume_request.current();
        app.handle_api(ApiResponse::Remote {
            action: RemoteAction::Volume {
                percent: 65,
                request: old_request,
            },
            result: old_result,
        });
        report_remote_volume(&mut app, 1, Some(50));
        assert_eq!(app.now_playing().unwrap().volume_percent, 65);
        assert!(
            app.holds
                .remote_volume
                .as_ref()
                .unwrap()
                .after_poll
                .is_none()
        );
        assert!(
            app.toasts.is_empty(),
            "an old write must not report a new failure"
        );

        app.handle_api(ApiResponse::Remote {
            action: RemoteAction::Seek(0),
            result: Err(crate::api::ApiError::RateLimited),
        });
        assert_eq!(app.now_playing().unwrap().volume_percent, 65);

        app.handle_api(ApiResponse::Remote {
            action: RemoteAction::Volume {
                percent: 65,
                request,
            },
            result: Err(crate::api::ApiError::Network("offline".into())),
        });
        assert!(app.holds.remote_volume.is_none());
        assert_eq!(app.now_playing().unwrap().volume_percent, 50);
        assert!(
            app.toasts
                .last()
                .unwrap()
                .message
                .contains("Couldn't change the volume")
        );
        app.backend.shutdown();
    }
}

#[test]
fn remote_volume_is_cleared_when_transferring_or_signing_out() {
    for destination in ["phone", "this-computer", "sign-out"] {
        let mut app = remote_volume_app();
        app.local_device_id = Some("this-computer".into());
        app.set_volume(65, true);
        let request = app.holds.remote_volume_request.current();
        match destination {
            "sign-out" => app.reset_data(),
            _ => app.transfer(destination.into()),
        }
        assert!(app.holds.remote_volume.is_none());
        app.handle_api(ApiResponse::Remote {
            action: RemoteAction::Volume {
                percent: 65,
                request,
            },
            result: Ok(()),
        });
        assert!(
            app.holds.remote_volume.is_none(),
            "a late reply cannot restore it"
        );
        app.backend.shutdown();
    }
}

#[test]
fn remote_volume_does_not_follow_playback_to_another_device() {
    let mut app = remote_volume_app();
    app.set_volume(65, true);
    let request = app.holds.remote_volume_request.current();
    app.remote
        .as_mut()
        .unwrap()
        .state
        .device
        .as_mut()
        .unwrap()
        .id = Some("phone".into());
    assert_eq!(app.now_playing().unwrap().volume_percent, 40);

    app.handle_api(ApiResponse::Remote {
        action: RemoteAction::Volume {
            percent: 65,
            request,
        },
        result: Ok(()),
    });
    report_remote_volume(&mut app, 1, Some(25));
    assert!(app.holds.remote_volume.is_none());
    assert_eq!(app.now_playing().unwrap().volume_percent, 25);
    app.backend.shutdown();
}

#[test]
fn remote_volume_is_cleared_when_fresh_playback_is_empty() {
    let mut app = remote_volume_app();
    app.set_volume(65, true);
    app.handle_api(ApiResponse::Remote {
        action: RemoteAction::Volume {
            percent: 65,
            request: app.holds.remote_volume_request.current(),
        },
        result: Ok(()),
    });
    app.remote_poll_seq = Latest::awaiting(1);
    app.handle_api(ApiResponse::PlaybackState {
        seq: 1,
        result: Ok(None),
    });
    assert!(app.holds.remote_volume.is_none());
    app.backend.shutdown();
}

/// A remote device that refuses volume changes, such as a phone playing
/// over Bluetooth, gets no volume request: Spotify would only answer
/// with an error (#627).
#[test]
fn a_remote_device_without_volume_control_is_not_asked_to_change_it() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    app.local_ready = false;
    app.frame_now = None;
    let device = app.remote.as_mut().unwrap().state.device.as_mut().unwrap();
    device.supports_volume = Some(false);
    device.volume_percent = Some(40);
    assert!(matches!(app.target(), Target::Remote(_)));
    assert!(!app.can_set_volume());
    assert!(!app.now_playing().unwrap().can_set_volume);

    app.apply(Action::SetVolume(10), &ctx);
    app.apply(Action::VolumeBy(-5), &ctx);
    app.apply(Action::ToggleMute, &ctx);
    assert!(app.holds.remote_volume.is_none());
    assert_eq!(app.now_playing().unwrap().volume_percent, 40);

    let device = app.remote.as_mut().unwrap().state.device.as_mut().unwrap();
    device.supports_volume = None;
    assert!(app.can_set_volume());
    app.apply(Action::SetVolume(10), &ctx);
    assert_eq!(app.holds.remote_volume.as_ref().unwrap().percent, 10);
    app.backend.shutdown();
}

/// The "Playing on" badge shows the playing device's own icon, so a
/// phone is drawn as a phone rather than as a speaker.
#[test]
fn remote_playback_reports_the_device_kind_for_its_icon() {
    let mut app = headless_app();
    crate::demo::populate(&mut app);
    app.local_ready = false;
    app.frame_now = None;
    let device = app.remote.as_mut().unwrap().state.device.as_mut().unwrap();
    device.name = "Galaxy S23".into();
    device.kind = "Smartphone".into();

    let now = app.now_playing().unwrap();
    assert!(!now.local);
    assert_eq!(now.device_kind.as_deref(), Some("Smartphone"));
    assert!(matches!(
        crate::ui::devices::device_icon(now.device_kind.as_deref().unwrap()),
        crate::theme::Icon::Smartphone
    ));
    app.backend.shutdown();
}

#[test]
fn shuffle_toggle_on_another_collection_keeps_playing_context_until_play() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    app.shuffle_wanted = true;
    let playing_context = app
        .playing_context_uri()
        .expect("demo is playing a collection");
    let other_collection = "spotify:playlist:pl0";
    assert_ne!(playing_context, other_collection);
    app.open(Page::Playlist("pl0".into()));

    click_collection_action(&ctx, &mut app, other_collection, egui::pos2(87.0, 28.0));
    assert!(!app.playing_context_shuffle());
    assert_eq!(
        app.playing_context_uri().as_deref(),
        Some(playing_context.as_str())
    );
    assert!(
        app.backend.take_remote_play_requests().is_empty(),
        "changing the global mode must not start the viewed collection"
    );

    click_collection_action(&ctx, &mut app, other_collection, egui::pos2(28.0, 28.0));
    let requests = app.backend.take_remote_play_requests();
    assert!(matches!(
        requests.as_slice(),
        [ApiRequest::Remote {
            action: RemoteAction::Play(Some(play)),
            device_id: Some(device),
        }] if device == "remote1" && play.context_uri.as_deref() == Some(other_collection)
    ));
    app.backend.shutdown();
}

#[test]
fn collection_play_starts_at_the_first_available_row_in_the_shown_view() {
    use egui::accesskit::{Action as AccessibleAction, ActionRequest, Role, TreeId};
    for liked in [false, true] {
        for filter in [None, Some("First"), Some("Unavailable"), Some("Missing")] {
            let filtered = filter.is_some();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut app = headless_app();
            app.attach(&ctx);
            crate::demo::populate(&mut app);
            app.remote = None;
            app.selected_device = None;
            app.local.connected = false;
            app.shuffle_wanted = false;
            let track = |id: &str, name: &str, available, local| Track {
                id: Some(id.into()),
                uri: if local {
                    "spotify:local:Artist:Album:Song:180".into()
                } else {
                    format!("spotify:track:{id}")
                },
                name: name.into(),
                is_playable: Some(available),
                is_local: local,
                duration_ms: 180_000,
                ..Default::default()
            };
            let tracks = [
                track("other", "03 Other", true, false),
                track("unavailable", "00 Unavailable", false, false),
                track("local", "01 Local", true, true),
                track("first", "02 First", true, false),
                track("first", "02 First", true, false),
            ];
            let page = if liked {
                Page::LikedSongs
            } else {
                Page::Playlist("pl1".into())
            };
            if liked {
                app.library.liked.items = tracks
                    .iter()
                    .map(|track| crate::api::models::SavedTrack {
                        track: track.clone(),
                        added_at: None,
                    })
                    .collect();
                app.library.liked.total = Some(5);
                app.library.liked.next_offset = None;
                app.library.liked.revision += 1;
                if let Some(filter) = filter {
                    ctx.data_mut(|data| {
                        data.insert_temp(egui::Id::new("liked-filter"), filter.to_string())
                    });
                }
            } else {
                let list = app.playlist_pages.get_mut("pl1").unwrap();
                list.items.items = tracks
                    .iter()
                    .map(|track| PlaylistItem {
                        // Spotify can mark only the enclosing playlist row local.
                        is_local: track.is_local,
                        item: Some(PlayableItem::Track(Track {
                            is_local: false,
                            ..track.clone()
                        })),
                        ..Default::default()
                    })
                    .collect();
                list.items.total = Some(5);
                list.items.next_offset = None;
                list.items.revision += 1;
                if let Some(filter) = filter {
                    list.filter = filter.into();
                }
            }
            if !filtered {
                app.table_sorts.insert(
                    page.clone(),
                    TableSort {
                        column: SortColumn::Title,
                        ascending: true,
                    },
                );
            }
            app.open(page);
            let mut draw = |events| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1280.0, 800.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        if liked {
                            crate::ui::collection::liked(&mut app, ui);
                        } else {
                            crate::ui::collection::playlist(&mut app, ui, "pl1");
                        }
                    },
                );
                output.textures_delta.clear();
                app.apply_actions(&ctx);
                output.platform_output.accesskit_update.unwrap()
            };
            draw(vec![]);
            let tree = draw(vec![]);
            let button = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Play"))
                .expect("collection Play")
                .0;
            draw(vec![egui::Event::AccessKitActionRequest(ActionRequest {
                target_tree: TreeId::ROOT,
                target_node: button,
                action: AccessibleAction::Click,
                data: None,
            })]);
            if matches!(filter, Some("Unavailable" | "Missing")) {
                let play = tree.nodes.iter().find(|(id, _)| *id == button).unwrap();
                assert!(
                    play.1.is_disabled(),
                    "a view without playable songs disables Play"
                );
                assert!(
                    app.queued_play.is_none(),
                    "do not start the unfiltered context when no shown song can play"
                );
                app.backend.shutdown();
                continue;
            }
            let request = app
                .queued_play
                .as_ref()
                .expect("waiting for local playback");
            if filtered {
                assert_eq!(
                    request.uris,
                    vec!["spotify:track:first", "spotify:track:first"],
                    "a filtered view keeps only its shown songs and preserves duplicates"
                );
                assert_eq!(request.offset_position, Some(0));
            } else {
                assert_eq!(
                    request.uris,
                    vec![
                        "spotify:track:first",
                        "spotify:track:first",
                        "spotify:track:other"
                    ]
                );
                assert_eq!(
                    request.offset_position,
                    Some(0),
                    "playback starts at the first playable row"
                );
            }
            assert_eq!(app.now_playing().unwrap().uri, "spotify:track:first");
            let mut settled = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    if liked {
                        crate::ui::collection::liked(&mut app, ui);
                    } else {
                        crate::ui::collection::playlist(&mut app, ui, "pl1");
                    }
                },
            );
            settled.textures_delta.clear();
            app.apply_actions(&ctx);
            let tree = settled.platform_output.accesskit_update.unwrap();
            let second = tree
                .nodes
                .iter()
                .filter(|(_, node)| {
                    node.role() == Role::Button
                        && node
                            .label()
                            .is_some_and(|label| label.starts_with("Play 02 First,"))
                })
                .max_by(|a, b| {
                    a.1.bounds()
                        .unwrap()
                        .y0
                        .total_cmp(&b.1.bounds().unwrap().y0)
                })
                .expect("second duplicate row")
                .0;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    events: vec![egui::Event::AccessKitActionRequest(ActionRequest {
                        target_tree: TreeId::ROOT,
                        target_node: second,
                        action: AccessibleAction::Click,
                        data: None,
                    })],
                    ..Default::default()
                },
                |ui| {
                    if liked {
                        crate::ui::collection::liked(&mut app, ui);
                    } else {
                        crate::ui::collection::playlist(&mut app, ui, "pl1");
                    }
                },
            );
            output.textures_delta.clear();
            assert!(
                app.actions
                    .iter()
                    .any(|action| matches!(action, Action::PlayFromRow { index: 1, .. })),
                "second occurrence action: {:?}",
                app.actions
            );
            app.apply_actions(&ctx);
            assert_eq!(
                app.queued_play.as_ref().unwrap().offset_position,
                Some(1),
                "selecting the second duplicate keeps its occurrence in the playable list"
            );
            app.backend.shutdown();
        }
    }
}

#[test]
fn sorted_view_play_shows_an_uncached_song_while_local_playback_connects() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let ctx = egui::Context::default();
    let first = Track {
        id: Some("first".into()),
        uri: "spotify:track:first".into(),
        name: "First in the sorted view".into(),
        duration_ms: 180_000,
        ..Default::default()
    };
    app.playlist_pages.insert(
        "mix".into(),
        PlaylistPage {
            items: PagedList {
                items: vec![
                    cached_playlist_row("spotify:track:other"),
                    PlaylistItem {
                        item: Some(PlayableItem::Track(first.clone())),
                        ..Default::default()
                    },
                ],
                loaded_once: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    assert!(!app.track_cache.contains_key("first"));
    app.apply(
        Action::PlayFromRow {
            context: RowContext::View {
                context_uri: "spotify:playlist:mix".into(),
                uris: vec![first.uri.clone(), "spotify:track:other".into()].into(),
                editable_playlist: None,
            },
            uri: String::new(),
            index: 0,
        },
        &ctx,
    );
    let now = app
        .now_playing()
        .expect("the requested song appears before the engine connects");
    assert_eq!(now.uri, first.uri);
    assert_eq!(now.title, first.name);
    assert_eq!(now.position_ms, 0);
    assert!(now.loading);
    assert_eq!(
        app.queued_play.as_ref().unwrap().uris,
        vec![first.uri.clone(), "spotify:track:other".into()]
    );
    assert_eq!(
        app.playlist_pages["mix"].items.items[0]
            .playable()
            .unwrap()
            .uri(),
        "spotify:track:other",
        "previewing must not change the playlist order"
    );
    app.holds
        .intent
        .backdate(PLAYBACK_HOLD + Duration::from_secs(1));
    assert_eq!(
        app.now_playing().unwrap().uri,
        first.uri,
        "the preview stays while the play request is pending"
    );
}

#[test]
fn each_repeat_of_a_local_short_song_must_earn_its_own_history_entry() {
    let mut app = headless_app();
    app.remote = None;
    app.selected_device = None;
    app.plays = crate::history::History::default();
    let state_dir = crate::test_dirs::temp_dir()
        .join(format!("spotifast-repeat-history-{}", std::process::id()));
    app.dirs.state = state_dir.clone();
    for sequence in [1, 2] {
        app.handle_local(LocalState {
            connected: true,
            playback: Playback::Playing,
            track_sequence: sequence,
            track: Some(crate::player::LocalTrack {
                uri: "spotify:track:short".into(),
                title: "Short interlude".into(),
                duration_ms: 40_000,
                ..Default::default()
            }),
            ..Default::default()
        });
        app.note_listening();
        assert_eq!(app.plays.plays().len(), sequence as usize - 1);
        let listening = app.listening.as_mut().unwrap();
        assert!(
            !listening.recorded,
            "the new play must be counted separately"
        );
        listening.playing_since = Some(Instant::now() - Duration::from_secs(21));
        app.note_listening();
        assert_eq!(app.plays.plays().len(), sequence as usize);
        assert_eq!(app.recents_view.len(), sequence as usize);

        // Seeking or pausing the same play cannot count it again.
        let mut paused = app.local.clone();
        paused.playback = Playback::Paused;
        paused.seek_sequence += 1;
        app.handle_local(paused);
        app.note_listening();
        let mut resumed = app.local.clone();
        resumed.playback = Playback::Playing;
        app.handle_local(resumed);
        app.note_listening();
        assert_eq!(app.plays.plays().len(), sequence as usize);
    }
    app.backend.shutdown();
    let _ = std::fs::remove_dir_all(state_dir);
}

#[test]
fn playlist_start_preview_waits_for_playback_before_consuming_queue_or_history() {
    let mut app = headless_app();
    crate::demo::populate(&mut app);
    app.remote = None;
    app.selected_device = None;
    app.shuffle_wanted = false;
    let rows = app.context_track_uris("spotify:playlist:pl1").unwrap();
    let old = crate::player::LocalTrack {
        uri: rows[7].clone(),
        duration_ms: 200_000,
        ..Default::default()
    };
    app.local = LocalState {
        connected: true,
        track: Some(old),
        playback: Playback::Playing,
        position_ms: 23_000,
        ..Default::default()
    };
    app.last_now_playing_uri = Some(rows[7].clone());
    app.manual_queue = vec![rows[0].clone()];
    app.play_request(PlayRequest::context("spotify:playlist:pl1"), false);
    assert!(
        app.queued_play.is_none(),
        "the connected engine received it"
    );
    assert_eq!(app.now_playing().unwrap().uri, rows[0]);
    assert!(app.now_playing().unwrap().loading);

    // A progress report for the old song cannot undo the user's start.
    let mut stale = app.local.clone();
    stale.position_ms += 1;
    app.handle_local(stale);
    app.refresh_frame_now();
    assert_eq!(app.now_playing().unwrap().uri, rows[0]);
    app.on_now_playing_changed();
    assert_eq!(app.manual_queue, vec![rows[0].clone()]);
    app.note_listening();
    assert_eq!(app.listening.as_ref().unwrap().uri, rows[7]);

    let mut started = app.local.clone();
    started.track = Some(crate::player::LocalTrack {
        uri: rows[0].clone(),
        duration_ms: 200_000,
        ..Default::default()
    });
    started.position_ms = 0;
    app.handle_local(started);
    app.refresh_frame_now();
    assert_eq!(app.now_playing().unwrap().uri, rows[0]);
    assert!(!app.now_playing().unwrap().loading);
    assert!(app.holds.intent.peek().is_none());
    assert_eq!(
        app.manual_queue,
        vec![rows[0].clone()],
        "starting the playlist preserves the separately queued copy"
    );
    app.note_listening();
    assert_eq!(app.listening.as_ref().unwrap().uri, rows[0]);
    app.backend.shutdown();
}

/// Every skip and end-of-track advance loads the next track while the
/// previous one still shows as playing. The engine's loading report must
/// turn the transport's spinner on without disturbing that playing face,
/// and the track that starts must turn it off again.
#[test]
fn a_load_reported_mid_song_shows_the_button_spinner() {
    let mut app = headless_app();
    app.remote = None;
    app.selected_device = None;
    app.local = LocalState {
        connected: true,
        track: Some(crate::player::LocalTrack {
            uri: "spotify:track:a".into(),
            title: "A".into(),
            duration_ms: 100_000,
            ..Default::default()
        }),
        playback: Playback::Playing,
        position_ms: 30_000,
        ..Default::default()
    };

    let mut loading = app.local.clone();
    loading.loading = true;
    app.handle_local(loading);
    app.refresh_frame_now();
    let now = app.now_playing().unwrap();
    assert!(now.playing, "the transport keeps its playing face");
    assert!(now.loading, "the disc follows the engine's load");

    let mut started = app.local.clone();
    started.loading = false;
    started.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:b".into(),
        title: "B".into(),
        duration_ms: 100_000,
        ..Default::default()
    });
    started.track_sequence += 1;
    app.handle_local(started);
    app.refresh_frame_now();
    assert!(!app.now_playing().unwrap().loading);
    app.backend.shutdown();
}

/// Shuffle picks a random loaded track or Web API offset. Local librespot
/// playback chooses its own starting track.
#[test]
fn a_shuffled_play_does_not_start_at_track_one() {
    use crate::api::models::{
        Album, PlayableItem, Playlist, PlaylistItem, SavedAlbum, Track, TrackCount,
    };
    let track = |uri: &str| {
        Some(PlayableItem::Track(Track {
            uri: uri.into(),
            ..Default::default()
        }))
    };
    let mut app = headless_app();
    app.library.playlists = Loadable::Loaded(vec![
        Playlist {
            uri: "spotify:playlist:open".into(),
            tracks: Some(TrackCount { total: 3 }),
            ..Default::default()
        },
        Playlist {
            uri: "spotify:playlist:unopened".into(),
            tracks: Some(TrackCount { total: 57 }),
            ..Default::default()
        },
    ]);
    app.library.albums.items = vec![SavedAlbum {
        album: Album {
            uri: "spotify:album:saved".into(),
            total_tracks: Some(12),
            ..Default::default()
        },
        ..Default::default()
    }];
    app.library.liked.total = Some(9);
    app.playlist_pages.insert(
        "open".into(),
        PlaylistPage {
            items: PagedList {
                items: vec![
                    PlaylistItem {
                        item: track("spotify:track:one"),
                        ..Default::default()
                    },
                    PlaylistItem {
                        item: track("spotify:track:two"),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            ..Default::default()
        },
    );
    // Playing on a phone: the Web API needs the offset.
    app.selected_device = Some("phone".into());
    assert!(matches!(app.target(), Target::Remote(Some(_))));

    // The playlist on screen: the start is one of its own rows.
    let (uri, position) = app.shuffle_start("spotify:playlist:open");
    assert!(
        matches!(
            uri.as_deref(),
            Some("spotify:track:one" | "spotify:track:two")
        ),
        "the start comes from the rows, got {uri:?}"
    );
    assert_eq!(position, None);

    // Begun from the sidebar or a menu, with no rows loaded: a
    // position inside the length the library reported.
    for (context, len) in [
        ("spotify:playlist:unopened", 57),
        ("spotify:album:saved", 12),
        ("spotify:user:someone:collection", 9),
    ] {
        for _ in 0..50 {
            let (uri, position) = app.shuffle_start(context);
            assert_eq!(uri, None, "{context} has no rows to name");
            let position = position.unwrap_or_else(|| panic!("{context} got no offset"));
            assert!(
                position < len,
                "{context} offset {position} is outside {len}"
            );
        }
    }
    // Over 50 draws a 57-song playlist should not have sat still on
    // one song, let alone on the first.
    let drawn: std::collections::HashSet<Option<u32>> = (0..50)
        .map(|_| app.shuffle_start("spotify:playlist:unopened").1)
        .collect();
    assert!(drawn.len() > 1, "the starting position never moved");

    // Nothing saved, nothing loaded: no offset to give.
    assert_eq!(app.shuffle_start("spotify:playlist:unknown"), (None, None));

    // Local playback: librespot picks the starting track itself.
    app.selected_device = None;
    assert!(matches!(app.target(), Target::Local));
    assert_eq!(
        app.shuffle_start("spotify:playlist:unopened"),
        (None, None),
        "librespot is left to draw its own"
    );
}

#[test]
fn a_free_account_is_told_once_that_it_cannot_play() {
    let me = |product: &str| {
        ApiResponse::Me(Ok(crate::api::models::User {
            id: "someone".into(),
            product: Some(product.into()),
            ..Default::default()
        }))
    };
    let mut app = headless_app();
    app.handle_api(me("free"));
    assert!(matches!(app.dialog, Some(Dialog::PremiumNeeded)));
    app.dialog = None;
    app.handle_api(me("free"));
    assert!(app.dialog.is_none(), "the notice is shown once");

    let mut app = headless_app();
    app.handle_api(me("premium"));
    assert!(app.dialog.is_none());
}

/// One song plays as a context of its own, so librespot's autoplay
/// follows it; a list stays a list.
#[test]
fn one_song_is_loaded_as_a_context() {
    let one = local_load(&PlayRequest::tracks(vec!["spotify:track:a".into()]), false);
    assert_eq!(one.context_uri.as_deref(), Some("spotify:track:a"));
    assert!(one.uris.is_empty() && !one.autoplay);
    let two = local_load(
        &PlayRequest::tracks(vec!["spotify:track:a".into(), "spotify:track:b".into()])
            .starting_at_index(1),
        true,
    );
    assert_eq!(two.context_uri, None);
    assert_eq!(two.uris.len(), 2);
    assert_eq!(two.offset_index, Some(1));
    // A chosen row keeps the list load straight; shuffle follows as a
    // command (see a_chosen_row_in_a_list_never_loads_shuffled).
    assert_eq!(two.shuffle, None);
    let episode = local_load(
        &PlayRequest::tracks(vec!["spotify:episode:e".into()]),
        false,
    );
    assert_eq!(episode.context_uri, None);
    assert_eq!(episode.uris.len(), 1);
}

/// A plain list that plays out seeds autoplay with its last song; a
/// stop anywhere else, a dropped session, or autoplay off does not.
#[test]
fn a_picked_share_carries_on_only_the_list_it_was_picked_for() {
    let seed = || "spotify:track:last".to_owned();
    let share = "spotify:track:share".to_owned();
    assert_eq!(
        continue_from(seed(), Some((seed(), Some(share.clone())))),
        share
    );
    assert_eq!(continue_from(seed(), None), seed());
    assert_eq!(continue_from(seed(), Some((seed(), None))), seed());
    assert_eq!(
        continue_from(seed(), Some(("spotify:track:other".into(), Some(share)))),
        seed()
    );
}

#[test]
fn a_list_that_ends_seeds_autoplay_with_its_last_song() {
    let track = |uri: &str| {
        Some(crate::player::LocalTrack {
            uri: uri.into(),
            duration_ms: 200_000,
            ..Default::default()
        })
    };
    let playing = LocalState {
        playback: Playback::Playing,
        track: track("spotify:track:last"),
        position_ms: 198_500,
        connected: true,
        ..LocalState::default()
    };
    let stopped = LocalState {
        playback: Playback::Stopped,
        track: track("spotify:track:last"),
        connected: true,
        ..LocalState::default()
    };
    let list: Vec<String> = vec!["spotify:track:first".into(), "spotify:track:last".into()];
    assert_eq!(
        autoplay_seed(Some(&list), true, &playing, &stopped).as_deref(),
        Some("spotify:track:last")
    );
    assert_eq!(autoplay_seed(Some(&list), false, &playing, &stopped), None);
    assert_eq!(autoplay_seed(None, true, &playing, &stopped), None);
    let mid_song = LocalState {
        position_ms: 60_000,
        ..playing.clone()
    };
    assert_eq!(autoplay_seed(Some(&list), true, &mid_song, &stopped), None);
    let not_last = LocalState {
        track: track("spotify:track:first"),
        ..playing.clone()
    };
    assert_eq!(autoplay_seed(Some(&list), true, &not_last, &stopped), None);
    let dropped = LocalState {
        connected: false,
        ..stopped.clone()
    };
    assert_eq!(autoplay_seed(Some(&list), true, &playing, &dropped), None);
}

fn snapshot_at(percent: u8) -> LocalState {
    LocalState {
        volume: percent_to_volume(percent),
        ..LocalState::default()
    }
}

#[test]
fn a_volume_set_here_is_saved_immediately() {
    let mut app = headless_app();
    app.set_volume(80, true);
    assert_eq!(volume_to_percent(app.settings.volume), 80);
    assert!(app.settings_dirty);
}

#[test]
fn a_stale_engine_snapshot_does_not_pull_the_volume_back() {
    let mut app = headless_app();
    app.set_volume(80, true);

    // The engine reports `VolumeChanged` asynchronously, so its next
    // snapshot still carries the volume from before the change.
    app.handle_local(snapshot_at(20));
    assert_eq!(volume_to_percent(app.local.volume), 80);
    assert_eq!(volume_to_percent(app.settings.volume), 80);

    // Once it has caught up, its snapshots are trusted again.
    app.handle_local(snapshot_at(80));
    assert_eq!(volume_to_percent(app.local.volume), 80);
}

#[test]
fn a_volume_changed_outside_the_app_is_adopted() {
    let mut app = headless_app();
    app.handle_local(snapshot_at(35));
    assert_eq!(volume_to_percent(app.local.volume), 35);
    assert_eq!(volume_to_percent(app.settings.volume), 35);
}

/// What a Raycast script sends becomes the same action a menu pick or a
/// media key would produce.
#[test]
fn a_control_command_becomes_the_action_it_names() {
    // #given
    let mut app = headless_app();
    let queue: std::sync::Arc<std::sync::Mutex<Vec<ControlCommand>>> = Default::default();
    app.control_commands = Some(std::sync::Arc::clone(&queue));

    // #when
    queue.lock().expect("the queue").extend([
        ControlCommand::Next,
        ControlCommand::Previous,
        ControlCommand::SeekBy(-15_000),
        ControlCommand::VolumeBy(10),
        ControlCommand::SetVolume(240),
        ControlCommand::ToggleShuffle,
        ControlCommand::Show,
    ]);
    app.handle_control_commands();

    // #then
    assert!(
        matches!(
            app.actions.as_slice(),
            [
                Action::Next,
                Action::Previous,
                Action::SeekBy(-15_000),
                Action::VolumeBy(10),
                // A percentage above the scale is clamped, not wrapped.
                Action::SetVolume(100),
                Action::ToggleShuffle,
                Action::ShowWindow,
            ]
        ),
        "{:?}",
        app.actions
    );
    assert!(queue.lock().expect("the queue").is_empty());
}

/// A play-search that finishes late never replaces a newer search or
/// something the user started after it, and a play asked for before it
/// never supersedes it, even within one batch of commands.
#[test]
fn a_late_play_search_never_overrides_a_newer_choice() {
    // #given
    let ctx = egui::Context::default();
    let mut app = headless_app();
    let queue: std::sync::Arc<std::sync::Mutex<Vec<ControlCommand>>> = Default::default();
    app.control_commands = Some(std::sync::Arc::clone(&queue));
    let search = |query: &str| ControlCommand::PlaySearch {
        kind: "track".to_owned(),
        query: query.to_owned(),
    };
    let found = |serial: u64, uri: &str| ApiResponse::PlaySearch {
        query: "words".to_owned(),
        serial,
        result: Ok(Some(uri.to_owned())),
    };
    let send = |app: &mut App, commands: Vec<ControlCommand>| {
        queue.lock().expect("the queue").extend(commands);
        app.handle_control_commands();
        app.apply_actions(&ctx);
        app.play_search_serial.current()
    };
    let answer = |app: &mut App, serial: u64, uri: &str| {
        app.handle_api(found(serial, uri));
        app.apply_actions(&ctx);
    };
    // The context the app last started, shown at once.
    let playing = |app: &App| {
        app.holds
            .assumed_context
            .peek()
            .map(|context| context.uri.clone())
    };

    // #when two searches are sent and the older answers last
    let first = send(&mut app, vec![search("first")]);
    let second = send(&mut app, vec![search("second")]);
    answer(&mut app, second, "spotify:track:second");
    answer(&mut app, first, "spotify:track:first");

    // #then only the newer search plays
    assert_eq!(playing(&app).as_deref(), Some("spotify:track:second"));

    // #when the user plays something before a search answers
    let third = send(&mut app, vec![search("third")]);
    send(
        &mut app,
        vec![ControlCommand::PlayUri("spotify:album:chosen".to_owned())],
    );
    answer(&mut app, third, "spotify:track:third");

    // #then the user's choice stands
    assert_eq!(playing(&app).as_deref(), Some("spotify:album:chosen"));

    // #when one batch asks for a URI and then a search
    queue.lock().expect("the queue").extend([
        ControlCommand::PlayUri("spotify:album:older".to_owned()),
        search("fourth"),
    ]);
    app.handle_control_commands();

    // #then the search takes precedence after the URI, in command order
    assert!(
        matches!(
            app.actions.as_slice(),
            [Action::PlayContext { .. }, Action::PlaySearch { query, .. }] if query == "fourth"
        ),
        "{:?}",
        app.actions
    );
    app.apply_actions(&ctx);
    let fourth = app.play_search_serial.current();
    answer(&mut app, fourth, "spotify:track:fourth");

    // #then the search, asked for last, still plays
    assert_eq!(playing(&app).as_deref(), Some("spotify:track:fourth"));

    // #when a search arrives in the same frame as an older search's answer
    let fifth = send(&mut app, vec![search("fifth")]);
    queue.lock().expect("the queue").push(search("sixth"));
    app.handle_control_commands();
    app.handle_api(found(fifth, "spotify:track:fifth"));
    app.apply_actions(&ctx);
    // The serial the newer search was sent with; a stray play of the
    // older match would have moved the current one past it.
    let sixth = fifth.wrapping_add(1);
    answer(&mut app, sixth, "spotify:track:sixth");

    // #then the older answer, though current when it arrived, never plays
    assert_eq!(playing(&app).as_deref(), Some("spotify:track:sixth"));

    // #when a play waits for the engine and a search is sent meanwhile
    send(
        &mut app,
        vec![ControlCommand::PlayUri("spotify:album:waiting".to_owned())],
    );
    assert!(app.queued_play.is_some(), "the engine is not connected");
    let seventh = send(&mut app, vec![search("seventh")]);
    app.handle_playback(LocalPlayback::Ready {
        device_id: "local".to_owned(),
    });
    answer(&mut app, seventh, "spotify:track:seventh");

    // #then replaying the waiting play does not cancel the newer search
    assert_eq!(playing(&app).as_deref(), Some("spotify:track:seventh"));

    // #when the listener pauses, skips or steps back before a search answers
    for transport in [Action::TogglePlay, Action::Next, Action::Previous] {
        let pending = send(&mut app, vec![search("pending")]);
        app.actions.push(transport.clone());
        app.apply_actions(&ctx);
        answer(&mut app, pending, "spotify:track:pending");

        // #then that choice stands
        assert_eq!(
            playing(&app).as_deref(),
            Some("spotify:track:seventh"),
            "{transport:?}"
        );
    }

    // #when the listener only changes the volume
    let louder = send(&mut app, vec![search("louder")]);
    app.actions.push(Action::SetVolume(80));
    app.apply_actions(&ctx);
    answer(&mut app, louder, "spotify:track:louder");

    // #then the search still plays its match
    assert_eq!(playing(&app).as_deref(), Some("spotify:track:louder"));
}

/// Control clients can set state, seek, play a URI, and transfer playback.
#[test]
fn a_key_can_ask_for_a_state_rather_than_a_toggle() {
    // #given
    let mut app = headless_app();
    let queue: std::sync::Arc<std::sync::Mutex<Vec<ControlCommand>>> = Default::default();
    app.control_commands = Some(std::sync::Arc::clone(&queue));

    // #when
    queue.lock().expect("the queue").extend([
        ControlCommand::SetShuffle(true),
        ControlCommand::SetRepeat(RepeatMode::Track),
        ControlCommand::SeekTo(90_000),
        ControlCommand::PlayUri("spotify:playlist:pl1".to_owned()),
        ControlCommand::Transfer("abc123".to_owned()),
        ControlCommand::RefreshDevices,
        // Nothing is playing in a headless app, so there is no track to
        // save and this one falls away rather than erroring.
        ControlCommand::ToggleSaved,
    ]);
    app.handle_control_commands();

    // #then
    assert!(
        matches!(
            app.actions.as_slice(),
            [
                Action::SetShuffle(true),
                Action::SetRepeat(RepeatMode::Track),
                Action::Seek(90_000),
                Action::PlayContext {
                    offset_uri: None,
                    offset_index: None,
                    ..
                },
                Action::Transfer(_),
                Action::RefreshDevices,
            ]
        ),
        "{:?}",
        app.actions
    );
    assert!(queue.lock().expect("the queue").is_empty());
}

/// New snapshot fields are appended so older clients keep working.
#[test]
fn the_snapshot_appends_what_a_key_needs_without_moving_what_was_there() {
    // #given
    let mut app = headless_app();
    app.handle_local(LocalState {
        playback: Playback::Playing,
        track: Some(crate::player::LocalTrack {
            uri: "spotify:track:t1".to_owned(),
            title: "Go".to_owned(),
            artists: vec![ArtistRef {
                name: "The Band".to_owned(),
                ..ArtistRef::default()
            }],
            album: "First".to_owned(),
            art_url: Some("https://i.scdn.co/image/abc".to_owned()),
            duration_ms: 200_000,
            ..Default::default()
        }),
        position_ms: 20_000,
        volume: percent_to_volume(35),
        shuffle: true,
        repeat: RepeatMode::Track,
        ..LocalState::default()
    });

    // #when
    let snapshot = app.control_snapshot();
    let fields: Vec<&str> = snapshot.split('\t').collect();

    // #then
    assert_eq!(
        fields,
        [
            // The nine a media key or a Raycast script already read.
            "playing",
            "Go",
            "The Band",
            "First",
            "20000",
            "200000",
            "35",
            "on",
            "track",
            // The three a Stream Deck key needs, appended.
            "https://i.scdn.co/image/abc",
            // Saved state is unknown before sign-in.
            "unknown",
            // Local playback is this computer, which Spotify has not
            // named because it is not a remote device.
            "Encore",
        ]
    );
    // No devices seen yet is an empty array, not an empty string, so a
    // client never special-cases the answer.
    assert_eq!(
        app.control_devices_snapshot(),
        crate::single_instance::NO_DEVICES
    );
}

#[test]
fn an_idle_sonos_selection_survives_spotifys_device_list() {
    let mut app = headless_app();
    app.receivers = vec![crate::zeroconf::Receiver {
        name: "Office".into(),
        device_id: Some("office".into()),
        address: "192.168.1.10".parse().unwrap(),
        port: 1400,
        path: "/spotifyzc".into(),
        cast: false,
    }];
    app.selected_device = Some("office".into());
    app.handle_api(ApiResponse::Devices(Ok(Vec::new())));
    assert_eq!(app.selected_device.as_deref(), Some("office"));
    app.selected_device = Some("departed-phone".into());
    app.handle_api(ApiResponse::Devices(Ok(Vec::new())));
    assert_eq!(app.selected_device, None);
    app.backend.shutdown();
}

#[test]
fn restricted_remote_controls_require_a_ready_playback_session() {
    let mut app = headless_app();
    app.remote = Some(RemoteSnapshot {
        state: PlaybackState {
            item: Some(queued_song("spotify:track:song")),
            device: Some(Device {
                id: Some("office".into()),
                is_restricted: true,
                supports_volume: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        },
        received_at: Instant::now(),
    });
    for ready in [false, true] {
        app.local_ready = ready;
        let now = app.now_playing_live().unwrap();
        assert_eq!(now.can_control, ready);
        assert_eq!(now.can_set_volume, ready);
    }
    app.remote
        .as_mut()
        .unwrap()
        .state
        .device
        .as_mut()
        .unwrap()
        .supports_volume = Some(false);
    assert!(!app.now_playing_live().unwrap().can_set_volume);
    app.backend.shutdown();
}

/// Activating a receiver can stop the music before the receiver is
/// ready. The transfer afterwards plays if music played at the click or
/// plays at the transfer.
#[test]
fn a_receiver_plays_once_ready_if_music_played_when_chosen_or_since() {
    let speaker = crate::zeroconf::Receiver {
        name: "nest audio".into(),
        device_id: Some(crate::cast::device_id("nest audio")),
        address: "192.0.2.1".parse().unwrap(),
        port: 8009,
        path: "/".into(),
        cast: true,
    };
    // Playing at the click, playing at the transfer, and the play flag.
    for (at_click, at_transfer, play) in [
        (true, false, true),
        (false, true, true),
        (false, false, false),
    ] {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        let mut now = NowPlaying {
            local: true,
            device_name: None,
            device_kind: None,
            uri: "spotify:track:1".into(),
            id: None,
            title: String::new(),
            artists: Vec::new(),
            subtitle: String::new(),
            album_name: String::new(),
            album_id: None,
            show_id: None,
            art_url: None,
            art_small: None,
            duration_ms: 200_000,
            position_ms: 1_000,
            playing: at_click,
            loading: false,
            shuffle: false,
            repeat: RepeatMode::Off,
            volume_percent: 50,
            can_control: true,
            can_set_volume: true,
            is_episode: false,
            resuming: false,
        };
        app.frame_now = Some(now.clone());

        app.apply(Action::ActivateReceiver(Box::new(speaker.clone())), &ctx);
        now.playing = at_transfer;
        app.frame_now = Some(now);
        app.handle_backend_events(vec![Event::ReceiverActivated {
            name: speaker.name.clone(),
            result: Ok(()),
        }]);
        app.handle_api(ApiResponse::Devices(Ok(vec![Device {
            id: speaker.device_id.clone(),
            name: speaker.name.clone(),
            ..Device::default()
        }])));

        let transfers = app.backend.take_transfer_requests();
        assert!(
            matches!(
                transfers.as_slice(),
                [ApiRequest::Transfer { device_id, play: sent }]
                    if Some(device_id) == speaker.device_id.as_ref() && *sent == play
            ),
            "{at_click} {at_transfer}: {transfers:?}"
        );
        app.backend.shutdown();
    }
}

/// Another Spotify device with the receiver's name does not take over.
#[test]
fn a_receiver_takes_over_by_its_own_id_when_names_clash() {
    let mut app = headless_app();
    let speaker = crate::zeroconf::Receiver {
        name: "nest audio".into(),
        device_id: Some(crate::cast::device_id("nest audio")),
        address: "192.0.2.1".parse().unwrap(),
        port: 8009,
        path: "/".into(),
        cast: true,
    };
    app.receivers = vec![speaker.clone()];
    app.handle_backend_events(vec![Event::ReceiverActivated {
        name: speaker.name.clone(),
        result: Ok(()),
    }]);
    app.handle_api(ApiResponse::Devices(Ok(vec![
        Device {
            id: Some("phone".into()),
            name: speaker.name.clone(),
            ..Device::default()
        },
        Device {
            id: speaker.device_id.clone(),
            name: speaker.name.clone(),
            ..Device::default()
        },
    ])));

    let transfers = app.backend.take_transfer_requests();
    assert!(
        matches!(
            transfers.as_slice(),
            [ApiRequest::Transfer { device_id, .. }] if Some(device_id) == speaker.device_id.as_ref()
        ),
        "{transfers:?}"
    );
    app.backend.shutdown();
}

/// Spotify device responses update the control snapshot.
#[test]
fn a_device_list_reaches_the_slot_when_spotify_answers() {
    // #given
    let mut app = headless_app();
    let slot = std::sync::Arc::new(std::sync::Mutex::new(
        crate::single_instance::NO_DEVICES.to_owned(),
    ));
    app.control_devices = Some(std::sync::Arc::clone(&slot));
    app.control_devices_stale = false;

    // #when
    app.handle_api(ApiResponse::Devices(Ok(vec![Device {
        id: Some("abc123".to_owned()),
        name: "Kitchen\tspeaker".to_owned(),
        kind: "Speaker".to_owned(),
        is_active: true,
        ..Device::default()
    }])));
    app.sync_media_controls(&egui::Context::default());

    // #then
    let written = slot.lock().expect("the slot").clone();
    assert_eq!(
        written, r#"[{"active":true,"id":"abc123","kind":"Speaker","name":"Kitchen\tspeaker"}]"#,
        "a name is carried whole, tab and all, because JSON escapes it \
             where the tab-separated snapshot could not"
    );
    // Written once and not again until the next answer.
    assert!(!app.control_devices_stale);
}

/// `play` and `pause` say what state to end in, so the one that would
/// undo the current state does nothing.
#[test]
fn play_and_pause_do_not_toggle_the_wrong_way() {
    let mut app = headless_app();
    let queue: std::sync::Arc<std::sync::Mutex<Vec<ControlCommand>>> = Default::default();
    app.control_commands = Some(std::sync::Arc::clone(&queue));

    // Nothing is playing in a headless app, so `pause` has nothing to do
    // and `play` asks for the toggle.
    queue
        .lock()
        .expect("the queue")
        .extend([ControlCommand::Pause, ControlCommand::Play]);
    app.handle_control_commands();

    assert!(
        matches!(app.actions.as_slice(), [Action::TogglePlay]),
        "{:?}",
        app.actions
    );
}

/// #789: one App Nap activity is held while local playback plays, and
/// let go once it pauses. #962: the computer is kept awake for as long,
/// with no setting; the test's fixed Power keeps the hold inert.
#[test]
fn local_playback_holds_one_activity_while_it_plays() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.sync_power(&ctx);
    assert!(app.playback_activity.is_none());
    assert!(app.keep_awake.is_none());
    app.local.connected = true;
    app.local.playback = Playback::Playing;
    app.sync_power(&ctx);
    assert!(app.playback_activity.is_some());
    assert!(app.keep_awake.is_some());
    assert!(
        !app.keep_awake.as_ref().is_some_and(|awake| awake.is_held()),
        "tests never keep the real computer awake"
    );
    app.sync_power(&ctx);
    assert!(app.playback_activity.is_some(), "the same one, kept");
    app.local.playback = Playback::Paused;
    app.sync_power(&ctx);
    assert!(app.playback_activity.is_none());
    assert!(app.keep_awake.is_none(), "a paused computer may sleep");
}

#[test]
fn review_hybrid_add_album_expands_tracks_instead_of_queuing_album_uri() {
    let mut app = hybrid_fixture();
    start_hybrid_fixture(&mut app);
    app.album_pages.insert(
        "album".into(),
        AlbumPage {
            tracks: PagedList {
                items: vec![song("spotify:track:one"), song("spotify:track:two")],
                loaded_once: true,
                next_offset: None,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    app.apply(
        Action::AddToQueue {
            uri: "spotify:album:album".into(),
            label: "Album".into(),
        },
        &egui::Context::default(),
    );
    let manual = app.manual_queue.clone();
    app.backend.shutdown();
    assert_eq!(manual, ["spotify:track:one", "spotify:track:two"]);
}

#[test]
fn review_hybrid_pending_next_immediately_consumes_known_manual_head() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    app.playlist_overlay
        .get_mut("cold")
        .insert_at_position(1, &song("soundcloud:track:7"));
    app.apply(
        Action::PlayContext {
            uri: "spotify:playlist:cold".into(),
            offset_uri: Some("spotify:track:a".into()),
            offset_index: Some(0),
        },
        &ctx,
    );
    app.apply(
        Action::AddToQueue {
            uri: "soundcloud:track:9".into(),
            label: "Nine".into(),
        },
        &ctx,
    );
    assert_eq!(app.manual_queue, ["soundcloud:track:9"]);
    app.apply(Action::Next, &ctx);
    let shown = app.current_track_uri();
    let manual = app.manual_queue.clone();
    app.backend.shutdown();
    assert_eq!(shown.as_deref(), Some("soundcloud:track:9"));
    assert!(manual.is_empty());
}

#[test]
fn review_hybrid_stream_failure_keeps_play_intent_for_successor() {
    use crate::player::HybridEvent;
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    start_hybrid_fixture(&mut app);
    app.apply(Action::Next, &ctx);
    let tag = app.hybrid_tag().unwrap();
    let state = LocalState {
        playback: Playback::Playing,
        track: Some(crate::player::LocalTrack {
            uri: "soundcloud:track:7".into(),
            duration_ms: 120_000,
            ..Default::default()
        }),
        ..Default::default()
    };
    app.handle_hybrid_event(tag, HybridEvent::State(Box::new(state.clone())));
    // soundcloud::engine::Worker::failed reports a paused error state
    // before emitting Error. The user has not requested Pause.
    app.handle_hybrid_event(
        tag,
        HybridEvent::State(Box::new(LocalState {
            playback: Playback::Paused,
            position_ms: 8_000,
            error: Some("stream read failed".into()),
            ..state
        })),
    );
    app.backend.take_hybrid_commands();
    app.handle_hybrid_event(tag, HybridEvent::Failed("stream read failed".into()));
    let commands = app.backend.take_hybrid_commands();
    app.backend.shutdown();
    assert!(
        commands.iter().any(|command| matches!(command,
            crate::backend::HybridCommand::Load { track, play: true, .. }
                if track.uri == "spotify:track:a"
        )),
        "a stream failure must not pause the next song: {commands:?}"
    );
}

#[test]
fn review_hybrid_play_next_keeps_episode_items() {
    let mut app = hybrid_fixture();
    start_hybrid_fixture(&mut app);
    app.apply(
        Action::PlayNext {
            items: vec![PlayableItem::Episode(crate::api::models::Episode {
                uri: "spotify:episode:episode".into(),
                name: "Episode".into(),
                ..Default::default()
            })],
        },
        &egui::Context::default(),
    );
    let manual = app.manual_queue.clone();
    app.backend.shutdown();
    assert_eq!(manual, ["spotify:episode:episode"]);
}

#[test]
fn review_hybrid_failed_loads_do_not_loop_forever_on_repeat_all() {
    use crate::player::HybridEvent;
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    app.apply(
        Action::PlayUris {
            uris: vec!["soundcloud:track:1".into(), "soundcloud:track:2".into()],
            index: 0,
        },
        &ctx,
    );
    app.apply(Action::SetRepeat(RepeatMode::Context), &ctx);
    for _ in 0..4 {
        let Some(tag) = app.hybrid_tag() else { break };
        let uri = app.current_track_uri().unwrap();
        // A real failed SoundCloud Load emits this state then Error.
        app.handle_hybrid_event(
            tag,
            HybridEvent::State(Box::new(LocalState {
                playback: Playback::Paused,
                loading: false,
                track: Some(crate::player::LocalTrack {
                    uri,
                    ..Default::default()
                }),
                error: Some("Cannot decode stream".into()),
                ..Default::default()
            })),
        );
        app.handle_hybrid_event(tag, HybridEvent::Failed("Cannot decode stream".into()));
    }
    let playing = app.now_playing().unwrap().playing;
    let tag = app.hybrid_tag();
    app.backend.shutdown();
    assert!(
        !playing && tag.is_none(),
        "a fully failing context must stop retrying"
    );
}

#[test]
fn review_hybrid_failures_do_not_abandon_untried_manual_successor() {
    use crate::player::HybridEvent;
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    app.apply(
        Action::PlayUris {
            uris: vec!["soundcloud:track:1".into()],
            index: 0,
        },
        &ctx,
    );
    app.apply(
        Action::QueueMany {
            songs: vec![
                ("soundcloud:track:2".into(), "Unavailable".into()),
                ("spotify:track:good".into(), "Available".into()),
            ],
        },
        &ctx,
    );
    // Stream resolution can fail before the engine emits any State.
    for _ in 0..2 {
        let tag = app.hybrid_tag().unwrap();
        app.handle_hybrid_event(tag, HybridEvent::Failed("Unavailable".into()));
    }
    let current = app.current_track_uri();
    app.backend.shutdown();
    assert_eq!(current.as_deref(), Some("spotify:track:good"));
}

#[test]
fn review_hybrid_rapid_pause_resume_ignores_intermediate_pause_echo() {
    use crate::player::HybridEvent;
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    start_hybrid_fixture(&mut app);
    let tag = app.hybrid_tag().unwrap();
    let playing = LocalState {
        playback: Playback::Playing,
        track: Some(crate::player::LocalTrack {
            uri: "spotify:track:a".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    app.handle_hybrid_event(tag, HybridEvent::State(Box::new(playing.clone())));
    app.apply(Action::TogglePlay, &ctx);
    app.apply(Action::TogglePlay, &ctx);
    // A periodic snapshot produced before Pause reaches the app after
    // the user's later Play. It cannot acknowledge that later command.
    app.handle_hybrid_event(tag, HybridEvent::State(Box::new(playing.clone())));
    app.handle_hybrid_event(
        tag,
        HybridEvent::State(Box::new(LocalState {
            playback: Playback::Paused,
            ..playing
        })),
    );
    let shown_playing = app.now_playing().unwrap().playing;
    app.backend.shutdown();
    assert!(
        shown_playing,
        "the intermediate Pause must not undo the later Play"
    );
}

#[test]
fn review_hybrid_row_marker_survives_changing_the_display_order() {
    let mut app = hybrid_fixture();
    let tracks = vec![song("spotify:track:a"), song("soundcloud:track:7")];
    let id = app
        .mixed_playlists
        .import("List".into(), String::new(), tracks);
    let uri = format!("spotifast:playlist:{id}");
    let original = RowContext::View {
        uris: Arc::from(vec!["spotify:track:a".into(), "soundcloud:track:7".into()]),
        context_uri: uri.clone(),
        editable_playlist: None,
    };
    app.apply(
        Action::PlayFromRow {
            context: original,
            uri: "soundcloud:track:7".into(),
            index: 1,
        },
        &egui::Context::default(),
    );
    // Re-sort while playback continues. The only SoundCloud row is now 0.
    let sorted = RowContext::View {
        uris: Arc::from(vec!["soundcloud:track:7".into(), "spotify:track:a".into()]),
        context_uri: uri,
        editable_playlist: None,
    };
    let marked = app.row_is_played_copy(&sorted, 0, "soundcloud:track:7");
    app.backend.shutdown();
    assert!(
        marked,
        "the only row of the playing track must retain its marker"
    );
}

#[test]
fn review_hybrid_history_waits_for_audible_state_and_resets_same_uri_occurrences() {
    use crate::player::HybridEvent;
    let mut app = hybrid_fixture();
    app.plays = crate::history::History::default();
    let state_dir = crate::test_dirs::temp_dir().join(format!(
        "spotifast-review-hybrid-history-{}",
        std::process::id()
    ));
    app.dirs.state = state_dir.clone();
    let ctx = egui::Context::default();
    app.apply(
        Action::PlayUris {
            uris: vec!["soundcloud:track:7".into(), "soundcloud:track:7".into()],
            index: 0,
        },
        &ctx,
    );
    app.note_listening();
    assert!(
        app.listening.is_none(),
        "loading must not count as listening"
    );
    for expected in 1..=2 {
        let tag = app.hybrid_tag().unwrap();
        app.handle_hybrid_event(
            tag,
            HybridEvent::State(Box::new(LocalState {
                playback: Playback::Playing,
                track: Some(crate::player::LocalTrack {
                    uri: "soundcloud:track:7".into(),
                    duration_ms: 120_000,
                    ..Default::default()
                }),
                ..Default::default()
            })),
        );
        app.note_listening();
        app.listening.as_mut().unwrap().playing_since =
            Some(Instant::now() - Duration::from_secs(31));
        app.note_listening();
        assert_eq!(app.plays.plays().len(), expected);
        app.handle_hybrid_event(tag, HybridEvent::EndOfTrack);
        assert!(app.listening.is_none());
        let logged: Vec<_> = app
            .backend
            .take_stats_records()
            .into_iter()
            .flatten()
            .collect();
        assert_eq!(logged.len(), 1, "a song heard to its end is logged");
        assert!(!logged[0].estimated);
    }
    app.backend.shutdown();
    app.flush_files();
    let _ = std::fs::remove_dir_all(state_dir);
}

#[test]
fn review_hybrid_soundcloud_metadata_does_not_offer_spotify_navigation() {
    let mut app = hybrid_fixture();
    // These are the album and artist shapes produced by
    // soundcloud::models::Track::to_track(Some(playlist)).
    let track = Track {
        album: Some(Album {
            id: "9".into(),
            uri: "soundcloud:playlist:9".into(),
            name: "SoundCloud set".into(),
            ..Default::default()
        }),
        artists: vec![crate::api::models::ArtistRef {
            id: Some("42".into()),
            uri: Some("soundcloud:user:42".into()),
            name: "Uploader".into(),
        }],
        ..song("soundcloud:track:7")
    };
    app.cache_soundcloud_tracks(&[track]);
    app.apply(
        Action::PlayUris {
            uris: vec!["soundcloud:track:7".into()],
            index: 0,
        },
        &egui::Context::default(),
    );
    let now = app.now_playing().unwrap();
    app.backend.shutdown();
    // The player bar interprets album_id and artist.id as Spotify IDs
    // when opening Page::Album and Page::Artist. Retain full metadata on
    // the queue item, but do not offer those Spotify navigation targets.
    assert!(
        now.album_id.is_none(),
        "SoundCloud set became Spotify album {:?}",
        now.album_id
    );
    assert!(
        now.artists.iter().all(|artist| artist.id.is_none()),
        "SoundCloud uploader became a Spotify artist"
    );
}

#[test]
fn review_hybrid_activity_follows_soundcloud_pause_despite_spotify_echoes() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    start_hybrid_fixture(&mut app);
    app.apply(Action::Next, &ctx);
    let tag = app.hybrid_tag().unwrap();
    app.handle_hybrid_event(
        tag,
        crate::player::HybridEvent::State(Box::new(LocalState {
            playback: Playback::Playing,
            track: Some(crate::player::LocalTrack {
                uri: "soundcloud:track:7".into(),
                ..Default::default()
            }),
            ..Default::default()
        })),
    );
    assert!(app.hybrid_needs_activity());
    app.apply(Action::TogglePlay, &ctx);
    app.handle_local(LocalState {
        playback: Playback::Playing,
        track: Some(crate::player::LocalTrack {
            uri: "spotify:track:stale".into(),
            ..Default::default()
        }),
        ..Default::default()
    });
    assert!(!app.hybrid_needs_activity());
    app.backend.shutdown();
}

#[test]
fn review_hybrid_soundcloud_heart_does_not_submit_a_spotify_save() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    start_hybrid_fixture(&mut app);
    app.apply(Action::Next, &ctx);
    let uri = "soundcloud:track:7";
    // The player bar and the CLI both emit ToggleSaved for the shown URI.
    app.apply(Action::ToggleSaved(uri.into()), &ctx);
    let spotify_write = app.saved_writes.contains_key(uri);
    let shown_saved = app.is_saved(uri);
    app.backend.shutdown();
    assert!(
        !spotify_write,
        "SoundCloud must not enter Spotify's SetSaved request"
    );
    assert_ne!(
        shown_saved,
        Some(true),
        "a rejected save must not display a liked heart"
    );
}

#[test]
fn review_hybrid_start_preserves_an_album_already_being_queued() {
    let mut app = hybrid_fixture();
    app.local.connected = true;
    app.add_to_queue("spotify:album:loading".into(), "Loading album".into());
    let request = app.album_queue_serial;
    assert!(app.pending_album_queues.contains_key(&request));
    start_hybrid_fixture(&mut app);
    app.receive_album_queue(
        request,
        0,
        Ok(crate::api::models::Page::whole(vec![
            song("spotify:track:one"),
            song("spotify:track:two"),
        ])),
    );
    let manual = app.manual_queue.clone();
    app.backend.shutdown();
    assert_eq!(
        manual,
        ["spotify:track:one", "spotify:track:two"],
        "starting another local context must keep the album addition"
    );
}

#[test]
fn hybrid_resolving_context_does_not_reload_consumed_manual_occurrence() {
    for skipped_unknown in [false, true] {
        let mut app = hybrid_fixture();
        let ctx = egui::Context::default();
        app.playlist_overlay
            .get_mut("cold")
            .insert_at_position(1, &song("soundcloud:track:7"));
        app.apply(
            Action::PlayContext {
                uri: "spotify:playlist:cold".into(),
                offset_uri: Some("spotify:track:a".into()),
                offset_index: Some(0),
            },
            &ctx,
        );
        let generation = app
            .backend
            .take_hybrid_commands()
            .into_iter()
            .find_map(|command| match command {
                crate::backend::HybridCommand::Resolve { generation, .. } => Some(generation),
                _ => None,
            })
            .unwrap();
        if skipped_unknown {
            app.apply(Action::Next, &ctx);
        }
        app.apply(
            Action::QueueMany {
                songs: vec![
                    ("soundcloud:track:9".into(), "Nine".into()),
                    ("soundcloud:track:9".into(), "Nine".into()),
                ],
            },
            &ctx,
        );
        app.apply(Action::Next, &ctx);
        let tag = app.hybrid_tag();
        app.backend.take_hybrid_commands();
        if !skipped_unknown {
            app.handle_hybrid_context(generation, Err("Context unavailable".into()));
            assert_eq!(app.hybrid_tag(), tag);
            assert!(app.now_playing().unwrap().playing);
            app.apply(Action::TogglePlay, &ctx);
            app.apply(Action::TogglePlay, &ctx);
            let commands = app.backend.take_hybrid_commands();
            assert!(commands.iter().any(|command| matches!(command, crate::backend::HybridCommand::Resolve { generation: actual, .. } if *actual == generation)));
            assert!(!commands.iter().any(|command| matches!(
                command,
                crate::backend::HybridCommand::Claim | crate::backend::HybridCommand::Load { .. }
            )));
        }
        app.handle_hybrid_context(
            generation,
            Ok(crate::hybrid_queue::Context {
                uri: "spotify:playlist:cold".into(),
                name: "Resolved".into(),
                tracks: vec![song("spotify:track:a"), song("spotify:track:b")],
            }),
        );
        assert_eq!(app.hybrid_tag(), tag);
        assert_eq!(app.manual_queue, ["soundcloud:track:9"]);
        assert!(
            !app.backend
                .take_hybrid_commands()
                .iter()
                .any(|command| matches!(command, crate::backend::HybridCommand::Load { .. }))
        );
        app.apply(Action::Next, &ctx);
        assert_ne!(app.hybrid_tag(), tag);
        assert!(app.manual_queue.is_empty());
        app.apply(Action::Next, &ctx);
        assert_eq!(
            app.current_track_uri().as_deref(),
            Some(if skipped_unknown {
                "spotify:track:b"
            } else {
                "soundcloud:track:7"
            })
        );
        app.backend.shutdown();
    }
}

#[test]
fn hybrid_soundcloud_navigation_uses_full_provider_uris() {
    let mut app = hybrid_fixture();
    let track = Track {
        album: Some(Album {
            uri: "soundcloud:playlist:9".into(),
            ..Default::default()
        }),
        artists: vec![crate::api::models::ArtistRef {
            id: Some("42".into()),
            uri: Some("soundcloud:user:42".into()),
            name: "Uploader".into(),
        }],
        ..song("soundcloud:track:7")
    };
    app.cache_soundcloud_tracks(&[track]);
    app.apply(
        Action::PlayUris {
            uris: vec!["soundcloud:track:7".into()],
            index: 0,
        },
        &egui::Context::default(),
    );
    let now = app.now_playing().unwrap();
    assert_eq!(
        app.now_playing_collection_page(&now),
        Some(Page::SoundCloud("soundcloud:playlist:9".into()))
    );
    assert_eq!(
        Page::for_artist(&now.artists[0]),
        Some(Page::SoundCloud("soundcloud:user:42".into()))
    );
    app.backend.shutdown();
}

#[test]
fn hybrid_connect_stop_retry_keeps_position_pause_intent_and_occurrence() {
    use crate::player::HybridEvent;
    for playing in [true, false] {
        let mut app = hybrid_fixture();
        start_hybrid_fixture(&mut app);
        let tag = app.hybrid_tag().unwrap();
        app.handle_hybrid_event(
            tag,
            HybridEvent::State(Box::new(LocalState {
                playback: Playback::Playing,
                position_ms: 10_000,
                track: Some(crate::player::LocalTrack {
                    uri: "spotify:track:a".into(),
                    ..Default::default()
                }),
                ..Default::default()
            })),
        );
        if !playing {
            app.apply(Action::TogglePlay, &egui::Context::default());
        }
        let queue = queue_uris(&app);
        app.backend.take_hybrid_commands();
        app.handle_hybrid_event(tag, HybridEvent::Interrupted);
        let retry = app.hybrid_tag().unwrap();
        assert_eq!(retry.occurrence, tag.occurrence);
        assert!(retry.generation > tag.generation);
        assert!(matches!(app.backend.take_hybrid_commands().first(),
            Some(crate::backend::HybridCommand::Load { tag: actual, position_ms, play, .. })
                if *actual == retry && (10_000..11_000).contains(position_ms) && *play == playing
        ));
        app.handle_hybrid_event(tag, HybridEvent::EndOfTrack);
        assert_eq!(app.hybrid_tag(), Some(retry));
        assert_eq!(queue_uris(&app), queue);
        assert_eq!(app.now_playing().unwrap().playing, playing);
        app.backend.shutdown();
    }
}

/// Encore: a hybrid Spotify song whose load failed while the session was
/// down comes back from the engine as `Interrupted`, which loads the same
/// row again: nothing is skipped, and nobody is told Spotify plays the song
/// only in its own player. The same failure with the session up is the
/// song's own, and is.
#[test]
fn a_hybrid_retry_after_an_offline_failure_keeps_the_row() {
    use crate::player::HybridEvent;
    let mut app = hybrid_fixture();
    start_hybrid_fixture(&mut app);
    let tag = app.hybrid_tag().unwrap();
    let queue = queue_uris(&app);
    app.backend.take_hybrid_commands();
    app.handle_hybrid_event(tag, HybridEvent::Interrupted);
    let retry = app.hybrid_tag().unwrap();
    assert_eq!(retry.occurrence, tag.occurrence);
    assert!(matches!(app.backend.take_hybrid_commands().first(),
        Some(crate::backend::HybridCommand::Load { tag: actual, track, .. })
            if *actual == retry && track.uri == "spotify:track:a"
    ));
    assert_eq!(queue_uris(&app), queue);
    assert!(!app.hybrid.told_own_player);

    app.handle_hybrid_event(
        retry,
        HybridEvent::Failed(crate::player::SPOTIFY_TRACK_UNAVAILABLE.into()),
    );
    assert!(app.hybrid.told_own_player);
    assert!(
        app.hybrid_tag()
            .is_none_or(|next| next.occurrence != tag.occurrence)
    );
    app.backend.shutdown();
}

#[test]
fn a_song_spotify_refuses_is_skipped_without_stopping_the_queue() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    start_hybrid_fixture(&mut app);
    app.apply(
        Action::AddToQueue {
            uri: "soundcloud:track:9".into(),
            label: "Manual".into(),
        },
        &ctx,
    );
    let tag = app.hybrid_tag().unwrap();
    app.backend.take_hybrid_commands();
    app.handle_hybrid_event(
        tag,
        crate::player::HybridEvent::Failed(crate::player::AUDIO_KEY_REFUSED.into()),
    );
    let commands = app.backend.take_hybrid_commands();
    app.backend.shutdown();
    // The next row plays on: no pause, no device menu, nothing to answer.
    assert!(
        commands.iter().any(|command| matches!(command,
            crate::backend::HybridCommand::Load { track, play: true, .. }
                if track.uri != "spotify:track:a"
        )),
        "a refused audio key must skip to the next song: {commands:?}"
    );
    assert!(!app.show_devices);
    assert!(app.hybrid_tag().is_some());
}

#[test]
fn a_run_of_refused_audio_keys_starts_a_fresh_session() {
    let mut app = hybrid_fixture();
    start_hybrid_fixture(&mut app);
    app.note_spotify_refusal();
    app.note_spotify_refusal();
    let two = app.hybrid.last_refusal_reconnect.is_some();
    app.note_spotify_refusal();
    let three = app.hybrid.last_refusal_reconnect.is_some();
    app.backend.shutdown();
    assert!(!two, "two songs are those songs' own fault");
    assert!(three, "three in a row are the session's fault");
}

/// A new release Spotify lists no audio for here plays only in Spotify's
/// own player. A run of them is not a broken session, so the session is
/// left alone, and the listener is told once where such songs play.
#[test]
fn songs_only_spotifys_own_player_plays_point_to_soloist_once() {
    let mut app = hybrid_fixture();
    start_hybrid_fixture(&mut app);
    let tag = app.hybrid_tag().unwrap();
    app.handle_hybrid_event(
        tag,
        crate::player::HybridEvent::Failed(crate::player::SPOTIFY_TRACK_UNAVAILABLE.into()),
    );
    // The rest of an album of them.
    for _ in 0..3 {
        app.note_own_player_only();
    }
    let told: Vec<_> = app
        .toasts
        .iter()
        .filter(|toast| toast.message.contains("Soloist plays them here"))
        .collect();
    assert_eq!(told.len(), 1, "said once, not per song");
    assert!(matches!(
        told[0].action,
        Some((_, Action::OpenSoloistSetup))
    ));
    assert!(
        app.hybrid.last_refusal_reconnect.is_none(),
        "no fresh session for songs no session can play"
    );
    // With Soloist on there is nothing to point to.
    let mut app2 = hybrid_fixture();
    start_hybrid_fixture(&mut app2);
    app2.settings.soloist_enabled = true;
    app2.note_own_player_only();
    app.backend.shutdown();
    app2.backend.shutdown();
    assert!(app2.toasts.is_empty());
}

#[test]
fn playback_setup_prompt_keeps_hybrid_selection_for_retry() {
    let mut app = hybrid_fixture();
    start_hybrid_fixture(&mut app);
    let tag = app.hybrid_tag().unwrap();
    let selected = app.current_track_uri();
    app.backend.take_hybrid_commands();
    app.handle_hybrid_event(
        tag,
        crate::player::HybridEvent::Failed(crate::player::LOCAL_PLAYBACK_UNAVAILABLE.into()),
    );
    assert!(app.show_devices);
    assert_eq!(app.current_track_uri(), selected);
    assert!(!app.now_playing().unwrap().loading);
    assert!(!app.now_playing().unwrap().playing);
    assert!(
        app.toasts
            .last()
            .unwrap()
            .message
            .contains("Set up playback here")
    );
    assert!(app.backend.take_hybrid_commands().is_empty());
    app.apply(Action::TogglePlay, &egui::Context::default());
    assert!(matches!(app.backend.take_hybrid_commands().first(),
        Some(crate::backend::HybridCommand::Load { tag: retry, .. })
        if retry.occurrence == tag.occurrence && retry.generation > tag.generation
    ));
    app.backend.shutdown();
}

#[test]
fn playback_setup_prompt_for_spotify_without_an_output_names_the_setup_action() {
    let mut app = hybrid_fixture();
    app.local_ready = false;
    app.local_playback = LocalPlayback::Unavailable;
    app.settings.playback_authorized = false;
    app.apply(
        Action::PlayUris {
            uris: vec!["spotify:track:a".into()],
            index: 0,
        },
        &egui::Context::default(),
    );
    assert!(!app.hybrid_owned());
    assert!(app.show_devices);
    assert!(
        app.toasts
            .last()
            .unwrap()
            .message
            .contains("Set up playback here")
    );
    assert!(app.backend.take_player_commands().is_empty());
    app.backend.shutdown();
}

#[test]
fn hybrid_previous_visits_manual_history_before_its_context_resolves() {
    for uris in [
        ["spotify:track:manual", "soundcloud:track:9"],
        ["soundcloud:track:9", "spotify:track:manual"],
    ] {
        let mut app = hybrid_fixture();
        let ctx = egui::Context::default();
        app.apply(
            Action::PlayContext {
                uri: "soundcloud:playlist:unloaded".into(),
                offset_uri: None,
                offset_index: None,
            },
            &ctx,
        );
        app.apply(
            Action::QueueMany {
                songs: uris
                    .iter()
                    .map(|uri| (uri.to_string(), "Manual".into()))
                    .collect(),
            },
            &ctx,
        );
        app.apply(Action::Next, &ctx);
        let first = app.hybrid_tag().unwrap();
        app.apply(Action::Next, &ctx);
        let second = app.hybrid_tag().unwrap();
        let generation = app
            .backend
            .take_hybrid_commands()
            .into_iter()
            .find_map(|command| {
                if let crate::backend::HybridCommand::Resolve { generation, .. } = command {
                    Some(generation)
                } else {
                    None
                }
            })
            .unwrap();
        app.apply(Action::Previous, &ctx);
        let rewound = app.hybrid_tag().unwrap();
        assert_eq!(rewound.occurrence, first.occurrence);
        assert_ne!(rewound.generation, first.generation);
        assert!(
            matches!(app.backend.take_hybrid_commands().first(), Some(crate::backend::HybridCommand::Load { tag, track, .. }) if *tag == rewound && track.uri == uris[0])
        );
        app.handle_hybrid_event(second, crate::player::HybridEvent::EndOfTrack);
        app.handle_hybrid_context(
            generation,
            Ok(crate::hybrid_queue::Context {
                uri: "soundcloud:playlist:unloaded".into(),
                name: "Resolved".into(),
                tracks: vec![song("soundcloud:track:1"), song("spotify:track:a")],
            }),
        );
        assert_eq!(app.hybrid_tag(), Some(rewound));
        assert_eq!(app.current_track_uri().as_deref(), Some(uris[0]));
        assert_eq!(app.manual_queue, [uris[1]]);
        assert!(
            !app.backend
                .take_hybrid_commands()
                .iter()
                .any(|command| matches!(command, crate::backend::HybridCommand::Load { .. }))
        );
        app.backend.shutdown();
    }
}

#[test]
fn hybrid_previous_restarts_a_manual_child_before_its_context_resolves() {
    for uri in ["spotify:track:manual", "soundcloud:track:9"] {
        let mut app = hybrid_fixture();
        let ctx = egui::Context::default();
        app.apply(
            Action::PlayContext {
                uri: "soundcloud:playlist:unloaded".into(),
                offset_uri: None,
                offset_index: None,
            },
            &ctx,
        );
        app.apply(
            Action::AddToQueue {
                uri: uri.into(),
                label: "Manual".into(),
            },
            &ctx,
        );
        app.apply(Action::Next, &ctx);
        let tag = app.hybrid_tag().unwrap();
        app.handle_hybrid_event(
            tag,
            crate::player::HybridEvent::State(Box::new(LocalState {
                track: Some(crate::player::LocalTrack {
                    uri: uri.into(),
                    ..Default::default()
                }),
                playback: Playback::Playing,
                position_ms: 10_000,
                ..Default::default()
            })),
        );
        let generation = app
            .backend
            .take_hybrid_commands()
            .into_iter()
            .find_map(|command| {
                if let crate::backend::HybridCommand::Resolve { generation, .. } = command {
                    Some(generation)
                } else {
                    None
                }
            })
            .unwrap();
        app.apply(Action::Previous, &ctx);
        assert!(app.hybrid_position() < 1_000);
        assert!(matches!(app.backend.take_hybrid_commands().as_slice(),
            [crate::backend::HybridCommand::Seek { tag: actual, position_ms: 0 }] if *actual == tag
        ));
        app.handle_hybrid_context(
            generation,
            Ok(crate::hybrid_queue::Context {
                uri: "soundcloud:playlist:unloaded".into(),
                name: "Resolved".into(),
                tracks: vec![song("soundcloud:track:1"), song("spotify:track:a")],
            }),
        );
        assert_eq!(
            app.hybrid_tag(),
            Some(tag),
            "resolution must not reload the manual row"
        );
        assert_eq!(app.current_track_uri().as_deref(), Some(uri));
        assert!(
            app.backend
                .take_hybrid_commands()
                .iter()
                .all(|command| !matches!(command, crate::backend::HybridCommand::Load { .. }))
        );
        app.backend.shutdown();
    }
}

#[test]
fn playback_setup_prompt_keeps_manual_selection_when_pending_context_arrives() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    app.playlist_overlay
        .get_mut("cold")
        .insert_at_position(1, &song("soundcloud:track:7"));
    app.apply(
        Action::PlayContext {
            uri: "spotify:playlist:cold".into(),
            offset_uri: Some("spotify:track:a".into()),
            offset_index: Some(0),
        },
        &ctx,
    );
    app.apply(
        Action::AddToQueue {
            uri: "soundcloud:track:9".into(),
            label: "Nine".into(),
        },
        &ctx,
    );
    app.apply(Action::Next, &ctx);
    let tag = app.hybrid_tag().unwrap();
    app.handle_hybrid_event(
        tag,
        crate::player::HybridEvent::Failed(crate::player::LOCAL_PLAYBACK_UNAVAILABLE.into()),
    );
    let generation = app
        .backend
        .take_hybrid_commands()
        .into_iter()
        .find_map(|command| {
            if let crate::backend::HybridCommand::Resolve { generation, .. } = command {
                Some(generation)
            } else {
                None
            }
        })
        .expect("pending context resolution");
    app.handle_hybrid_context(
        generation,
        Ok(crate::hybrid_queue::Context {
            uri: "spotify:playlist:cold".into(),
            name: "Cold".into(),
            tracks: vec![song("spotify:track:a"), song("spotify:track:b")],
        }),
    );
    assert_eq!(
        app.current_track_uri().as_deref(),
        Some("soundcloud:track:9")
    );
    assert!(!app.now_playing().unwrap().playing);
    assert!(!app.now_playing().unwrap().loading);
    assert!(app.backend.take_hybrid_commands().is_empty());
    app.backend.shutdown();
}

#[test]
fn playback_spotify_playlist_row_uses_connect_without_claiming_hybrid() {
    let mut app = hybrid_fixture();
    app.local_ready = true;
    app.local.connected = true;
    let context = RowContext::Context {
        uri: "spotify:playlist:plain".into(),
        editable_playlist: None,
    };
    app.apply(
        Action::PlayFromRow {
            context,
            uri: "spotify:track:a".into(),
            index: 2,
        },
        &egui::Context::default(),
    );
    assert!(!app.hybrid_owned());
    assert!(app.backend.take_hybrid_commands().is_empty());
    assert!(matches!(app.backend.take_player_commands().as_slice(),
        [PlayerCommand::Load(spec)] if spec.context_uri.as_deref() == Some("spotify:playlist:plain")
    ));
    app.backend.shutdown();
}

#[test]
fn hybrid_mixed_start_keeps_shuffle_repeat_and_click_occurrence() {
    let mut app = hybrid_fixture();
    app.shuffle_wanted = true;
    app.repeat_wanted = RepeatMode::Context;
    app.apply(
        Action::PlayUris {
            uris: vec![
                "spotify:track:a".into(),
                "soundcloud:track:7".into(),
                "spotify:track:a".into(),
            ],
            index: 2,
        },
        &egui::Context::default(),
    );
    let now = app.now_playing().unwrap();
    assert!(app.hybrid_owned() && now.shuffle);
    assert_eq!(now.repeat, RepeatMode::Context);
    assert_eq!(
        app.hybrid_tag().unwrap().occurrence,
        crate::hybrid_queue::EntryId(3)
    );
    assert!(app.backend.take_player_commands().is_empty());
    let commands = app.backend.take_hybrid_commands();
    assert!(
        matches!(&commands[1], crate::backend::HybridCommand::Load { track, .. } if track.uri == "spotify:track:a")
    );
    assert_eq!(app.queue.get().unwrap().queue.len(), 3);
    app.backend.shutdown();
}

#[test]
fn hybrid_next_previous_and_duplicate_completions_cross_sources_once() {
    use crate::player::HybridEvent;
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    start_hybrid_fixture(&mut app);
    let first = app.hybrid_tag().unwrap();
    app.handle_hybrid_event(first, HybridEvent::EndOfTrack);
    let second = app.hybrid_tag().unwrap();
    assert_eq!(
        app.current_track_uri().as_deref(),
        Some("soundcloud:track:7")
    );
    app.handle_hybrid_event(first, HybridEvent::EndOfTrack);
    assert_eq!(app.hybrid_tag(), Some(second));
    app.handle_hybrid_event(second, HybridEvent::EndOfTrack);
    let third = app.hybrid_tag().unwrap();
    assert_eq!(app.current_track_uri().as_deref(), Some("spotify:track:a"));
    assert_ne!(first, third);
    app.handle_hybrid_event(first, HybridEvent::EndOfTrack);
    app.handle_hybrid_event(second, HybridEvent::EndOfTrack);
    assert_eq!(app.hybrid_tag(), Some(third));
    app.apply(Action::Previous, &ctx);
    assert_eq!(
        app.current_track_uri().as_deref(),
        Some("soundcloud:track:7")
    );
    app.apply(Action::Previous, &ctx);
    assert_eq!(app.current_track_uri().as_deref(), Some("spotify:track:a"));
    app.apply(Action::Next, &ctx);
    assert_eq!(
        app.current_track_uri().as_deref(),
        Some("soundcloud:track:7")
    );
    app.backend.shutdown();
}

#[test]
fn hybrid_spotify_echoes_never_replace_track_order_or_modes() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    start_hybrid_fixture(&mut app);
    app.apply(Action::Next, &ctx);
    app.apply(Action::SetShuffle(true), &ctx);
    app.apply(Action::SetRepeat(RepeatMode::Track), &ctx);
    let before = queue_uris(&app);
    let stale = LocalState {
        playback: Playback::Playing,
        shuffle: false,
        repeat: RepeatMode::Off,
        track: Some(crate::player::LocalTrack {
            uri: "spotify:track:old".into(),
            ..Default::default()
        }),
        ..LocalState::default()
    };
    app.handle_local(stale);
    app.handle_api(ApiResponse::Queue {
        seq: app.queue_sync.seq.current(),
        result: Ok(Queue::default()),
    });
    app.handle_api(ApiResponse::PlaybackState {
        seq: app.remote_poll_seq.current(),
        result: Ok(None),
    });
    app.handle_api(ApiResponse::Transferred {
        device_id: "old-phone".into(),
        result: Ok(()),
    });
    assert!(app.selected_device.is_none());
    let now = app.now_playing().unwrap();
    assert_eq!(now.uri, "soundcloud:track:7");
    assert!(now.shuffle);
    assert_eq!(now.repeat, RepeatMode::Track);
    assert_eq!(queue_uris(&app), before);
    app.backend.shutdown();
}

#[test]
fn hybrid_manual_queue_edits_skip_and_new_context_keep_occurrences() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    start_hybrid_fixture(&mut app);
    app.apply(
        Action::QueueMany {
            songs: vec![
                ("soundcloud:track:9".into(), "Nine".into()),
                ("spotify:track:z".into(), "Zed".into()),
                ("soundcloud:track:9".into(), "Nine".into()),
            ],
        },
        &ctx,
    );
    assert_eq!(app.queued_rows_len(), 3);
    app.apply(Action::MoveInQueue { from: 2, to: 0 }, &ctx);
    app.apply(
        Action::RemoveFromQueue {
            rows: vec![(1, "soundcloud:track:9".into())],
        },
        &ctx,
    );
    app.apply(
        Action::PlayUris {
            uris: vec!["spotify:track:new".into()],
            index: 0,
        },
        &ctx,
    );
    assert!(app.hybrid_owned());
    assert_eq!(app.manual_queue, ["soundcloud:track:9", "spotify:track:z"]);
    app.apply(
        Action::PlayFromRow {
            context: RowContext::Queue,
            uri: "spotify:track:z".into(),
            index: 1,
        },
        &ctx,
    );
    assert!(app.manual_queue.is_empty());
    assert_eq!(app.now_playing().unwrap().uri, "spotify:track:z");
    app.apply(Action::Previous, &ctx);
    assert_eq!(app.now_playing().unwrap().uri, "soundcloud:track:9");
    app.apply(Action::ClearQueue, &ctx);
    assert!(app.manual_queue.is_empty());
    app.backend.shutdown();
}

/// Rule 5 in the queue this computer owns: a jump moves the queue past
/// the rows above without loading any of them; only the chosen entry
/// is handed to the player.
#[test]
fn a_hybrid_queue_jump_loads_only_the_chosen_entry() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    start_hybrid_fixture(&mut app);
    app.apply(
        Action::QueueMany {
            songs: vec![
                ("soundcloud:track:9".into(), "Nine".into()),
                ("spotify:track:z".into(), "Zed".into()),
                ("soundcloud:track:8".into(), "Eight".into()),
            ],
        },
        &ctx,
    );
    app.backend.take_hybrid_commands();
    app.apply(
        Action::PlayFromRow {
            context: RowContext::Queue,
            uri: "soundcloud:track:8".into(),
            index: 2,
        },
        &ctx,
    );
    let loads: Vec<String> = app
        .backend
        .take_hybrid_commands()
        .into_iter()
        .filter_map(|command| match command {
            crate::backend::HybridCommand::Load { track, .. } => Some(track.uri),
            _ => None,
        })
        .collect();
    assert_eq!(loads, ["soundcloud:track:8"]);
    assert_eq!(app.now_playing().unwrap().uri, "soundcloud:track:8");
    assert!(app.manual_queue.is_empty());
    app.backend.shutdown();
}

#[test]
fn hybrid_remote_transfer_is_refused_before_mutating_selection() {
    let mut app = hybrid_fixture();
    start_hybrid_fixture(&mut app);
    app.backend.take_transfer_requests();
    app.apply(
        Action::Transfer("remote-speaker".into()),
        &egui::Context::default(),
    );
    assert!(app.selected_device.is_none());
    assert!(app.backend.take_transfer_requests().is_empty());
    assert!(app.hybrid_owned());
    app.backend.shutdown();
}

#[test]
fn hybrid_snapshot_restores_paused_with_order_position_and_manual_duplicates() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    start_hybrid_fixture(&mut app);
    app.apply(Action::SetShuffle(true), &ctx);
    app.apply(Action::SetRepeat(RepeatMode::Context), &ctx);
    app.apply(
        Action::QueueMany {
            songs: vec![
                ("soundcloud:track:9".into(), "Nine".into()),
                ("soundcloud:track:9".into(), "Nine".into()),
            ],
        },
        &ctx,
    );
    app.apply(Action::Next, &ctx);
    app.apply(Action::Seek(12_345), &ctx);
    let expected_queue = queue_uris(&app);
    let session = SessionState {
        hybrid: app.hybrid_snapshot(),
        ..SessionState::default()
    };
    let decoded: SessionState = serde_json::from_str(&session.encode().unwrap()).unwrap();
    let mut restored = hybrid_fixture();
    restored.restore_hybrid(decoded.hybrid);
    let now = restored.now_playing().unwrap();
    assert_eq!(now.uri, "soundcloud:track:9");
    assert_eq!(now.position_ms, 12_345);
    assert!(!now.playing && now.shuffle);
    assert_eq!(now.repeat, RepeatMode::Context);
    assert_eq!(queue_uris(&restored), expected_queue);
    assert!(restored.backend.take_hybrid_commands().is_empty());
    restored.apply(Action::TogglePlay, &ctx);
    assert!(
        matches!(&restored.backend.take_hybrid_commands()[0], crate::backend::HybridCommand::Load { position_ms: 12_345, play: true, track, .. } if track.uri == "soundcloud:track:9")
    );
    app.backend.shutdown();
    restored.backend.shutdown();
}

#[test]
fn hybrid_local_playlist_keeps_identity_even_with_only_spotify_rows() {
    let mut app = hybrid_fixture();
    let id = app.mixed_playlists.import(
        "Local order".into(),
        String::new(),
        vec![song("spotify:track:a"), song("spotify:track:b")],
    );
    let uri = format!("spotifast:playlist:{id}");
    app.apply(
        Action::PlayContext {
            uri: uri.clone(),
            offset_uri: None,
            offset_index: Some(1),
        },
        &egui::Context::default(),
    );
    assert!(app.hybrid_owned());
    assert_eq!(app.playing_context_uri(), Some(uri));
    assert_eq!(app.playing_from().unwrap().name, "Local order");
    assert_eq!(app.current_track_uri().as_deref(), Some("spotify:track:b"));
    assert!(app.backend.take_player_commands().is_empty());
    app.backend.shutdown();
}

#[test]
fn hybrid_overlay_resolve_retains_transport_and_queue_intents() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    app.playlist_overlay
        .get_mut("cold")
        .insert_at_position(1, &song("soundcloud:track:7"));
    app.apply(
        Action::PlayContext {
            uri: "spotify:playlist:cold".into(),
            offset_uri: Some("spotify:track:a".into()),
            offset_index: Some(0),
        },
        &ctx,
    );
    let generation = app
        .backend
        .take_hybrid_commands()
        .into_iter()
        .find_map(|c| match c {
            crate::backend::HybridCommand::Resolve { generation, .. } => Some(generation),
            _ => None,
        })
        .unwrap();
    assert!(app.play_pending("spotify:playlist:cold"));
    app.apply(
        Action::QueueMany {
            songs: vec![("soundcloud:track:9".into(), "Nine".into())],
        },
        &ctx,
    );
    app.apply(Action::Next, &ctx);
    app.apply(Action::TogglePlay, &ctx);
    app.apply(Action::Seek(7_000), &ctx);
    app.apply(Action::SetRepeat(RepeatMode::Context), &ctx);
    app.handle_hybrid_context(
        generation,
        Ok(crate::hybrid_queue::Context {
            uri: "spotify:playlist:cold".into(),
            name: "Cold playlist".into(),
            tracks: vec![song("spotify:track:a"), song("spotify:track:b")],
        }),
    );
    let now = app.now_playing().unwrap();
    assert_eq!(now.uri, "soundcloud:track:9");
    assert!(!now.playing);
    assert_eq!(now.position_ms, 7_000);
    assert_eq!(now.repeat, RepeatMode::Context);
    assert_eq!(
        queue_uris(&app).1,
        ["soundcloud:track:7", "spotify:track:b", "spotify:track:a"]
    );
    assert_eq!(app.playing_from().unwrap().name, "Cold playlist");
    app.backend.shutdown();
}

#[test]
fn hybrid_stale_seek_and_pause_echoes_hold_the_displayed_intent() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    start_hybrid_fixture(&mut app);
    app.apply(Action::Next, &ctx);
    let tag = app.hybrid_tag().unwrap();
    app.apply(Action::Seek(15_000), &ctx);
    assert!(app.backend.take_hybrid_commands().iter().any(|command| {
        matches!(
            command,
            crate::backend::HybridCommand::Seek {
                position_ms: 15_000,
                ..
            }
        )
    }));
    app.apply(Action::TogglePlay, &ctx);
    // Playback may advance between Seek and Pause. The stale echo must
    // preserve the position Pause froze, not assume both ran in one ms.
    let paused_position = app.now_playing().unwrap().position_ms;
    assert!(paused_position >= 15_000);
    app.handle_hybrid_event(
        tag,
        crate::player::HybridEvent::State(Box::new(LocalState {
            playback: Playback::Playing,
            position_ms: 1_000,
            track: Some(crate::player::LocalTrack {
                uri: "soundcloud:track:7".into(),
                duration_ms: 120_000,
                ..Default::default()
            }),
            ..LocalState::default()
        })),
    );
    let now = app.now_playing().unwrap();
    assert_eq!(now.position_ms, paused_position);
    assert!(!now.playing);
    app.handle_hybrid_event(
        tag,
        crate::player::HybridEvent::State(Box::new(LocalState {
            playback: Playback::Paused,
            position_ms: 15_000,
            track: Some(crate::player::LocalTrack {
                uri: "soundcloud:track:7".into(),
                duration_ms: 120_000,
                ..Default::default()
            }),
            ..Default::default()
        })),
    );
    // librespot can restart a still-loading request at the seek target
    // without emitting Seeked. Its settled position confirms that seek.
    app.handle_hybrid_event(tag, crate::player::HybridEvent::EndOfTrack);
    assert_eq!(app.current_track_uri().as_deref(), Some("spotify:track:a"));
    assert!(!app.now_playing().unwrap().playing);
    app.backend.shutdown();
}

#[test]
fn hybrid_pasted_links_resolve_and_superseded_answers_cannot_start() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    app.apply(
        Action::Search("https://soundcloud.com/artist/song".into()),
        &ctx,
    );
    let generation = app
        .backend
        .take_hybrid_commands()
        .into_iter()
        .find_map(|c| match c {
            crate::backend::HybridCommand::Resolve { generation, .. } => Some(generation),
            _ => None,
        })
        .unwrap();
    start_hybrid_fixture(&mut app);
    let tag = app.hybrid_tag();
    app.handle_hybrid_context(
        generation,
        Ok(crate::hybrid_queue::Context {
            uri: "soundcloud:track:99".into(),
            name: "Old link".into(),
            tracks: vec![song("soundcloud:track:99")],
        }),
    );
    assert_eq!(app.hybrid_tag(), tag);
    assert_eq!(app.current_track_uri().as_deref(), Some("spotify:track:a"));
    app.backend.shutdown();
}

#[test]
fn hybrid_pure_replacement_returns_to_the_local_connect_path() {
    let mut app = hybrid_fixture();
    start_hybrid_fixture(&mut app);
    app.apply(
        Action::SetRepeat(RepeatMode::Context),
        &egui::Context::default(),
    );
    let old = app.hybrid_tag().unwrap();
    app.local_ready = true;
    app.local.connected = true;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.backend.take_hybrid_commands();
    app.apply(
        Action::PlayUris {
            uris: vec!["spotify:track:new".into()],
            index: 0,
        },
        &egui::Context::default(),
    );
    assert!(!app.hybrid_owned());
    assert!(matches!(
        app.backend.take_hybrid_commands().as_slice(),
        [crate::backend::HybridCommand::Release]
    ));
    assert!(matches!(
        app.backend.take_player_commands().as_slice(),
        [PlayerCommand::Load(spec)] if spec.repeat == Some(RepeatMode::Context)
    ));
    app.handle_hybrid_event(old, crate::player::HybridEvent::EndOfTrack);
    assert!(!app.hybrid_owned());
    app.backend.shutdown();
}

#[test]
fn hybrid_unresolved_context_restores_paused_and_resolves_the_full_order_on_play() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    app.apply(
        Action::OpenLink("https://soundcloud.com/u/sets/unloaded".into()),
        &ctx,
    );
    app.apply(
        Action::QueueMany {
            songs: vec![("soundcloud:track:9".into(), "Nine".into())],
        },
        &ctx,
    );
    let saved = SessionState {
        hybrid: app.hybrid_snapshot(),
        hybrid_start: app.hybrid_start_snapshot(),
        ..Default::default()
    };
    let saved: SessionState = serde_json::from_str(&saved.encode().unwrap()).unwrap();
    let mut restored = hybrid_fixture();
    restored.restore_hybrid(saved.hybrid);
    restored.restore_hybrid_start(saved.hybrid_start);
    assert!(restored.hybrid_owned());
    assert!(restored.backend.take_hybrid_commands().is_empty());
    assert_eq!(
        restored.playing_context_uri().as_deref(),
        Some("https://soundcloud.com/u/sets/unloaded")
    );
    restored.apply(Action::TogglePlay, &ctx);
    let generation = restored
        .backend
        .take_hybrid_commands()
        .into_iter()
        .find_map(|c| match c {
            crate::backend::HybridCommand::Resolve { generation, .. } => Some(generation),
            _ => None,
        })
        .unwrap();
    restored.handle_hybrid_context(
        generation,
        Ok(crate::hybrid_queue::Context {
            uri: "soundcloud:playlist:4".into(),
            name: "Complete set".into(),
            tracks: vec![song("soundcloud:track:1"), song("soundcloud:track:2")],
        }),
    );
    assert_eq!(
        restored.current_track_uri().as_deref(),
        Some("soundcloud:track:1")
    );
    assert_eq!(
        queue_uris(&restored).1,
        ["soundcloud:track:9", "soundcloud:track:2"]
    );
    app.backend.shutdown();
    restored.backend.shutdown();
}

#[test]
fn hybrid_filtered_local_rows_keep_metadata_and_queue_gestures_keep_occurrences() {
    let mut app = hybrid_fixture();
    let ctx = egui::Context::default();
    let mut sc = song("soundcloud:track:55");
    sc.name = "Local metadata".into();
    let id = app.mixed_playlists.import(
        "Sorted list".into(),
        String::new(),
        vec![sc.clone(), song("spotify:track:a")],
    );
    app.apply(
        Action::PlayFromRow {
            context: RowContext::View {
                uris: Arc::from(vec![sc.uri.clone()]),
                context_uri: format!("spotifast:playlist:{id}"),
                editable_playlist: None,
            },
            uri: sc.uri.clone(),
            index: 0,
        },
        &ctx,
    );
    assert_eq!(app.now_playing().unwrap().title, "Local metadata");
    app.apply(
        Action::QueueMany {
            songs: vec![
                (sc.uri.clone(), sc.name.clone()),
                (sc.uri.clone(), sc.name.clone()),
            ],
        },
        &ctx,
    );
    assert_eq!(app.queued_rows_len(), 2);
    app.apply(
        Action::QueueMany {
            songs: vec![
                (sc.uri.clone(), sc.name.clone()),
                ("spotify:track:b".into(), "B".into()),
            ],
        },
        &ctx,
    );
    assert_eq!(app.queued_rows_len(), 3);
    app.apply(Action::ClearQueue, &ctx);
    app.apply(
        Action::AddToQueue {
            uri: sc.uri,
            label: sc.name,
        },
        &ctx,
    );
    assert_eq!(app.queued_rows_len(), 1);
    app.backend.shutdown();
}

/// What each remote play sent, shuffled or not, and to which device.
fn sent_plays(app: &App) -> Vec<(Option<String>, PlayRequest)> {
    app.backend
        .take_remote_play_requests()
        .into_iter()
        .filter_map(|request| match request {
            ApiRequest::Remote {
                action: RemoteAction::Play(Some(play)),
                device_id,
            }
            | ApiRequest::ShufflePlay { device_id, play } => Some((device_id, play)),
            _ => None,
        })
        .collect()
}

/// Fills Liked Songs with `count` loaded songs and returns their URIs.
fn liked_rows(app: &mut App, count: usize) -> Vec<String> {
    let uris: Vec<String> = (0..count)
        .map(|row| format!("spotify:track:liked{row:04}"))
        .collect();
    app.library.liked.items = uris
        .iter()
        .map(|uri| crate::api::models::SavedTrack {
            track: Track {
                uri: uri.clone(),
                ..Default::default()
            },
            added_at: None,
        })
        .collect();
    app.library.liked.total = Some(count as u32);
    uris
}

const LIKED_SONGS: &str = "spotify:user:me:collection";

/// #1464: Soloist answers a Liked Songs context with 404, so our own
/// Soloist is sent at most 500 of the loaded songs, centred on the chosen
/// one, which plays first, and never the context.
#[test]
fn liked_songs_on_our_own_soloist_play_as_a_window_of_songs() {
    let mut app = test_app("soloist-liked-window");
    app.soloist_device_id = Some("soloist".into());
    app.selected_device = Some("soloist".into());
    app.shuffle_wanted = false;
    assert!(matches!(app.target(), Target::Remote(Some(ref id)) if id == "soloist"));
    for (count, chosen, start) in [
        (120, 37, 0),
        (500, 499, 0),
        (1_200, 10, 0),
        (1_200, 900, 650),
        (1_200, 1_190, 700),
    ] {
        let rows = liked_rows(&mut app, count);
        let mut request = PlayRequest::context(LIKED_SONGS).starting_at_uri(rows[chosen].clone());
        request.position_ms = 4_000;
        app.play_request(request, false);
        let sent = sent_plays(&app);
        let [(device, play)] = sent.as_slice() else {
            panic!("one play for row {chosen} of {count}: {sent:?}");
        };
        assert_eq!(device.as_deref(), Some("soloist"));
        assert_eq!(play.context_uri, None);
        assert_eq!(play.offset_uri, None);
        assert_eq!(play.uris.len(), count.min(500));
        assert_eq!(play.uris[0], rows[start]);
        assert_eq!(play.offset_position, Some((chosen - start) as u32));
        assert_eq!(
            play.uris[chosen - start],
            rows[chosen],
            "the chosen song plays first"
        );
        assert_eq!(play.position_ms, 4_000);
    }

    // A row chosen by its place plays the same way.
    let rows = liked_rows(&mut app, 30);
    app.play_request(
        PlayRequest::context(LIKED_SONGS).starting_at_index(12),
        false,
    );
    let sent = sent_plays(&app);
    assert!(matches!(sent.as_slice(),
        [(_, play)] if play.context_uri.is_none()
            && play.uris == rows
            && play.offset_position == Some(12)
    ));

    // Before Liked Songs have loaded, the chosen song goes alone.
    app.library.liked.items.clear();
    app.play_request(
        PlayRequest::context(LIKED_SONGS).starting_at_uri("spotify:track:later"),
        false,
    );
    let sent = sent_plays(&app);
    assert!(matches!(sent.as_slice(),
        [(_, play)] if play.context_uri.is_none() && play.uris == ["spotify:track:later"]
    ));
    app.backend.shutdown();
}

/// Only our own Soloist needs the songs: another Connect device and this
/// computer still play Liked Songs as their context.
#[test]
fn liked_songs_elsewhere_keep_their_context() {
    let mut app = test_app("soloist-liked-elsewhere");
    app.soloist_device_id = Some("soloist".into());
    app.shuffle_wanted = false;
    let rows = liked_rows(&mut app, 600);

    app.selected_device = Some("speaker".into());
    app.play_request(
        PlayRequest::context(LIKED_SONGS).starting_at_uri(rows[3].clone()),
        false,
    );
    let sent = sent_plays(&app);
    assert!(matches!(sent.as_slice(),
        [(Some(device), play)] if device == "speaker"
            && play.context_uri.as_deref() == Some(LIKED_SONGS)
            && play.uris.is_empty()
            && play.offset_uri.as_ref() == Some(&rows[3])
    ));

    app.selected_device = None;
    app.local_ready = true;
    app.local.connected = true;
    assert!(matches!(app.target(), Target::Local));
    app.backend.take_player_commands();
    app.play_request(
        PlayRequest::context(LIKED_SONGS).starting_at_uri(rows[3].clone()),
        false,
    );
    assert!(sent_plays(&app).is_empty());
    assert!(
        app.backend
            .take_player_commands()
            .iter()
            .any(|command| matches!(
                command,
                PlayerCommand::Load(load) if load.context_uri.as_deref() == Some(LIKED_SONGS)
            ))
    );
    app.backend.shutdown();
}

fn pushed_app() -> App {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.selected_device = Some("phone".into());
    app
}

fn answer_playback_poll(app: &mut App) {
    let seq = app.remote_poll_seq.current();
    app.handle_api(ApiResponse::PlaybackState {
        seq,
        result: Ok(None),
    });
}

/// #902: a change Spotify's Connect cluster pushes from another device is
/// polled at once, without waiting for the regular 15s poll.
#[test]
fn a_remote_push_polls_playback_at_once() {
    let mut app = pushed_app();
    let before = app.remote_poll_seq.current();
    app.handle_backend_events(vec![Event::RemoteChanged]);
    assert!(app.remote_poll_pending, "polled at once");
    assert_eq!(app.remote_poll_seq.current(), before + 1);
    assert!(app.remote_push_due.is_none());
}

/// #1306: pushes in a burst cost one Web API request, and one more once
/// `REMOTE_PUSH_SPACING` has passed, never one each.
#[test]
fn remote_pushes_within_a_second_fold_into_one_poll() {
    let mut app = pushed_app();
    app.handle_backend_events(vec![Event::RemoteChanged]);
    let first = app.remote_poll_seq.current();
    answer_playback_poll(&mut app);
    assert!(!app.remote_poll_pending);

    app.handle_backend_events(vec![
        Event::RemoteChanged,
        Event::RemoteChanged,
        Event::RemoteChanged,
    ]);
    assert_eq!(app.remote_poll_seq.current(), first, "no request yet");
    assert!(!app.remote_poll_pending);
    let due = app.remote_push_due.expect("one follow-up poll waits");
    // The logic wakes for it rather than waiting for the regular poll.
    let wake = app.next_pass().expect("a pass is due");
    assert!(wake <= REMOTE_PUSH_SPACING, "wakes in {wake:?}");

    app.poll_remote_push_if_due();
    assert_eq!(app.remote_poll_seq.current(), first, "still spaced");
    app.remote_push_due = Some(due - REMOTE_PUSH_SPACING);
    app.poll_remote_push_if_due();
    assert_eq!(app.remote_poll_seq.current(), first + 1, "one follow-up");
    assert!(app.remote_push_due.is_none());
    answer_playback_poll(&mut app);
    app.poll_remote_push_if_due();
    assert_eq!(app.remote_poll_seq.current(), first + 1, "and only one");
}

/// A push arriving while a poll is out may describe something that poll
/// missed: one more poll goes out once it is back, however many came.
#[test]
fn remote_pushes_during_a_poll_bring_one_follow_up() {
    let mut app = pushed_app();
    app.poll_remote(false);
    let in_flight = app.remote_poll_seq.current();
    // The poll has been out longer than the spacing.
    app.remote_poll_sent_at = Some(Instant::now() - Duration::from_secs(2));

    app.handle_backend_events(vec![Event::RemoteChanged, Event::RemoteChanged]);
    assert_eq!(app.remote_poll_seq.current(), in_flight, "waits for it");
    assert!(app.remote_push_due.is_some());
    // Its answer wakes the logic; nothing spins meanwhile.
    assert!(
        app.next_pass()
            .is_some_and(|wake| wake > REMOTE_PUSH_SPACING)
    );

    answer_playback_poll(&mut app);
    assert_eq!(
        app.remote_poll_seq.current(),
        in_flight + 1,
        "one follow-up"
    );
    assert!(app.remote_poll_pending);
    assert!(app.remote_push_due.is_none());
    answer_playback_poll(&mut app);
    assert_eq!(app.remote_poll_seq.current(), in_flight + 1);
    assert!(!app.remote_poll_pending);
}

/// Soloist's change notices share the pushes' pacing: a Soloist notice and
/// a cluster push close together are one poll.
#[test]
fn a_soloist_change_and_a_remote_push_share_one_poll() {
    let mut app = pushed_app();
    app.soloist_device_id = Some("soloist".into());
    let before = app.remote_poll_seq.current();
    app.on_soloist(crate::soloist::Update::Changed { queue: false });
    assert_eq!(
        app.remote_poll_seq.current(),
        before,
        "Soloist waits a moment"
    );
    assert!(app.remote_push_due.is_some());

    app.handle_backend_events(vec![Event::RemoteChanged]);
    assert_eq!(app.remote_poll_seq.current(), before + 1);
    assert!(
        app.remote_push_due.is_none(),
        "the Soloist notice folded in"
    );
    answer_playback_poll(&mut app);
    app.poll_remote_push_if_due();
    assert_eq!(app.remote_poll_seq.current(), before + 1);
}

/// A volume moved on the active remote device shows at once, with no poll.
#[test]
fn a_remote_volume_push_shows_at_once() {
    let mut app = remote_volume_app();
    let before = app.remote_poll_seq.current();
    app.handle_remote_volume("remote1", 72);
    assert_eq!(app.now_playing().unwrap().volume_percent, 72);
    assert_eq!(
        app.devices
            .iter()
            .find(|device| device.id.as_deref() == Some("remote1"))
            .and_then(|device| device.volume_percent),
        Some(72)
    );
    assert_eq!(app.remote_poll_seq.current(), before);
    app.backend.shutdown();
}

/// A volume push for a device other than the one shown playing changes
/// nothing on show.
#[test]
fn a_remote_volume_push_for_another_device_is_ignored() {
    let mut app = remote_volume_app();
    app.handle_remote_volume("speaker-elsewhere", 10);
    assert_eq!(app.now_playing().unwrap().volume_percent, 40);
    app.remote = None;
    app.handle_remote_volume("remote1", 10);
    assert!(app.remote.is_none());
    app.backend.shutdown();
}

/// A volume chosen here and still on its way outranks a push, which may
/// describe the moment before it.
#[test]
fn a_remote_volume_push_keeps_a_volume_chosen_here() {
    let mut app = remote_volume_app();
    app.set_volume(65, true);
    assert!(app.holds.remote_volume.is_some());
    app.handle_remote_volume("remote1", 20);
    assert_eq!(app.now_playing().unwrap().volume_percent, 65);
    assert_eq!(
        app.remote
            .as_ref()
            .and_then(|remote| remote.state.device.as_ref())
            .and_then(|device| device.volume_percent),
        Some(40),
        "the snapshot waits for a poll to settle the write"
    );
    app.backend.shutdown();
}
