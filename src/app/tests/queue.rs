//! The queue: adding, moving, clearing, shuffling and syncing it.

use super::*;

/// The saved queue is restored only with its remembered track.
#[test]
fn the_saved_queue_follows_the_resumed_song_only() {
    let mut app = headless_app();
    app.resume_track = Some("spotify:track:abc".into());
    app.resume_queue = vec!["spotify:track:q1".into(), "spotify:track:q2".into()];
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:other".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.on_now_playing_changed();
    assert!(
        app.resume_queue.is_empty(),
        "a fresh start lets the saved queue go"
    );
    assert!(app.session_dirty);
}

/// A saved queue that holds a local file restores it on the local
/// engine, since Spotify's queue refuses `spotify:local:` (#1002).
#[test]
fn a_saved_local_file_returns_to_the_engines_queue() {
    let local = "spotify:local:Artist:Album:Song:180";
    let mut app = headless_app();
    app.resume_track = Some("spotify:track:abc".into());
    app.resume_queue = vec!["spotify:track:q1".into(), local.into()];
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:abc".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.backend.take_player_commands();
    app.on_now_playing_changed();
    assert_eq!(app.manual_queue, ["spotify:track:q1", local]);
    assert_eq!(app.backend.take_queued_tracks(), [local]);
    let requests = app.backend.take_queue_requests();
    assert_eq!(requests.len(), 1);
    assert!(!format!("{requests:?}").contains("spotify:local:"));
}

/// Next moves the queue head to the playing row immediately.
#[test]
fn next_pops_the_queue_head_into_now_playing() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue("spotify:track:a", &["spotify:track:b", "spotify:track:c"]);
    app.apply(Action::Next, &ctx);
    let (current, next) = queue_uris(&app);
    assert_eq!(current.as_deref(), Some("spotify:track:b"));
    assert_eq!(next, vec!["spotify:track:c"]);
    assert_eq!(
        app.current_track_uri().as_deref(),
        Some("spotify:track:b"),
        "the popped row is already the one the interface marks as playing"
    );
}

/// Next names the next song in the player bar at once, from the queue
/// row, even when the song was never loaded anywhere else.
#[test]
fn next_shows_the_next_songs_title_before_the_engine_loads_it() {
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = Loadable::Loaded(Queue {
        currently_playing: Some(queued_song("spotify:track:a")),
        queue: vec![crate::api::models::PlayableItem::Track(Track {
            id: Some("b".into()),
            uri: "spotify:track:b".into(),
            name: "Second Song".into(),
            ..Default::default()
        })],
    });
    assert!(!app.track_cache.contains_key("b"));
    app.apply(Action::Next, &egui::Context::default());
    let now = app.now_playing().expect("the next song is on show");
    assert_eq!(now.uri, "spotify:track:b");
    assert_eq!(now.title, "Second Song");
}

#[test]
fn a_pending_next_keeps_paused_playback_paused() {
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Paused;
    app.track_cache.insert(
        "b".into(),
        Track {
            uri: "spotify:track:b".into(),
            ..Default::default()
        },
    );
    app.queue = loaded_queue("spotify:track:a", &["spotify:track:b"]);
    app.apply(Action::Next, &egui::Context::default());
    let now = app.now_playing().unwrap();
    assert_eq!(now.uri, "spotify:track:b");
    assert!(
        !now.playing,
        "Next preserves pause while the engine catches up"
    );
}

/// A queue restored at startup is useful to show, but it is not evidence
/// of what follows the player now and must not drive an optimistic skip.
#[test]
fn next_does_not_guess_from_an_unanchored_queue() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:honey".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = Loadable::Loaded(Queue {
        currently_playing: None,
        queue: vec![queued_song("spotify:track:stale")],
    });

    app.apply(Action::Next, &ctx);

    assert_eq!(
        app.current_track_uri().as_deref(),
        Some("spotify:track:honey"),
        "an unanchored row is not presented as Next's destination"
    );
    assert!(app.holds.intent.peek().is_none());
    assert_eq!(
        queue_uris(&app).1,
        vec!["spotify:track:stale"],
        "the restored queue stays visible until the live queue arrives"
    );
}

/// Spotify's queue can answer one skip behind the player. Its first row
/// is then the occurrence that already started, not the next one, and
/// the list must not show the playing song twice.
#[test]
fn a_lagging_queue_does_not_show_the_playing_song_twice() {
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:b".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = Loadable::Loaded(Queue {
        currently_playing: Some(queued_song("spotify:track:a")),
        queue: vec![
            queued_song("spotify:track:b"),
            queued_song("spotify:track:c"),
        ],
    });
    assert_eq!(app.stale_queue_lead(), 1, "b is already playing");
    assert_eq!(app.queued_rows_len(), 0);

    // Only the leading copy is the stale one; a real repeat stays.
    app.queue = Loadable::Loaded(Queue {
        currently_playing: Some(queued_song("spotify:track:a")),
        queue: vec![
            queued_song("spotify:track:b"),
            queued_song("spotify:track:b"),
        ],
    });
    assert_eq!(app.stale_queue_lead(), 1);

    // An anchored queue is trusted: a second copy under the playing song
    // really is the next occurrence.
    app.queue = Loadable::Loaded(Queue {
        currently_playing: Some(queued_song("spotify:track:b")),
        queue: vec![
            queued_song("spotify:track:b"),
            queued_song("spotify:track:c"),
        ],
    });
    assert_eq!(app.stale_queue_lead(), 0);

    // A queue saved at close is upcoming rows only, so its first row is
    // not a stale copy of the song the bar remembers.
    app.local.track = None;
    app.resume_track = Some("spotify:track:b".into());
    app.queue = Loadable::Loaded(Queue {
        currently_playing: None,
        queue: vec![queued_song("spotify:track:b")],
    });
    assert_eq!(app.stale_queue_lead(), 0);
}

/// The queue can still disagree with librespot after an anchored skip.
/// Once the engine reports the track that started, its report is final.
#[test]
fn an_engine_track_report_overrules_the_optimistic_queue_marker() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:honey".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue("spotify:track:honey", &["spotify:track:guessed"]);

    app.apply(Action::Next, &ctx);
    assert_eq!(
        app.current_track_uri().as_deref(),
        Some("spotify:track:guessed")
    );

    let mut reported = app.local.clone();
    reported.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:black-dove".into(),
        ..Default::default()
    });
    app.handle_local(reported);

    assert_eq!(
        app.current_track_uri().as_deref(),
        Some("spotify:track:black-dove"),
        "the real engine track wins without waiting for a timeout"
    );
    assert!(app.holds.intent.peek().is_none());
}

/// Remote state is polled rather than pushed. Ignore a poll already in
/// flight and one lagging answer, then accept a second report.
#[test]
fn remote_track_intent_waits_for_a_fresh_confirming_poll() {
    let mut app = headless_app();
    app.local_ready = false;
    app.selected_device = Some("phone".into());
    app.remote_poll_seq = Latest::awaiting(7);
    app.expect_track("spotify:track:wanted".into(), 0);

    app.reconcile_remote_track_intent(7, Some("spotify:track:old"));
    assert!(
        app.holds.intent.peek().is_some(),
        "the in-flight poll predates the command"
    );

    app.reconcile_remote_track_intent(8, Some("spotify:track:old"));
    assert!(
        app.holds.intent.peek().is_some(),
        "one stale Spotify answer is retried"
    );

    app.reconcile_remote_track_intent(9, Some("spotify:track:actual"));
    assert!(
        app.holds.intent.peek().is_none(),
        "the second fresh report settles playback"
    );
}

/// Going back cancels Next's speculative destination, even when both
/// commands arrive before the engine has reported either track change.
#[test]
fn previous_discards_an_unconfirmed_next_marker() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue("spotify:track:a", &["spotify:track:b"]);

    app.apply(Action::Next, &ctx);
    assert_eq!(
        app.current_track_uri().as_deref(),
        Some("spotify:track:b"),
        "Next marks its queue head immediately"
    );

    app.apply(Action::Previous, &ctx);
    assert_eq!(
        app.current_track_uri().as_deref(),
        Some("spotify:track:a"),
        "Previous restores the engine's current row instead of holding Next's marker"
    );
}

/// A track is removed from Next up as soon as it starts.
#[test]
fn a_song_starting_consumes_its_queue_row() {
    let mut app = headless_app();
    app.queue = loaded_queue("spotify:track:a", &["spotify:track:b", "spotify:track:c"]);
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:b".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.on_now_playing_changed();
    let (current, next) = queue_uris(&app);
    assert_eq!(current.as_deref(), Some("spotify:track:b"));
    assert_eq!(next, vec!["spotify:track:c"]);
}

/// A stale queue response does not undo an optimistic skip.
#[test]
fn a_stale_queue_answer_does_not_undo_a_skip() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue("spotify:track:a", &["spotify:track:b", "spotify:track:c"]);
    app.apply(Action::Next, &ctx);

    let stale = Queue {
        currently_playing: Some(queued_song("spotify:track:a")),
        queue: vec![
            queued_song("spotify:track:b"),
            queued_song("spotify:track:c"),
        ],
    };
    app.handle_api(ApiResponse::Queue {
        seq: app.queue_sync.seq.current(),
        result: Ok(stale.clone()),
    });
    let (current, next) = queue_uris(&app);
    assert_eq!(
        current.as_deref(),
        Some("spotify:track:b"),
        "the pop stands"
    );
    assert_eq!(next, vec!["spotify:track:c"]);
    assert!(
        app.queue_sync.recheck_at.is_some(),
        "the stale answer is asked again rather than believed"
    );

    // Accept Spotify's state after the retry limit.
    for _ in 0..QUEUE_STALE_RETRIES {
        app.handle_api(ApiResponse::Queue {
            seq: app.queue_sync.seq.current(),
            result: Ok(stale.clone()),
        });
    }
    let (current, _) = queue_uris(&app);
    assert_eq!(current.as_deref(), Some("spotify:track:a"));
}

/// A pending addition is not restored after its track starts.
#[test]
fn a_played_pending_add_is_not_put_back() {
    let mut app = headless_app();
    app.pending_queue_adds = vec![PendingQueueAdd {
        item: queued_song("spotify:track:b"),
        at: Instant::now(),
        manual_index: 0,
        write: None,
    }];
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:b".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue("spotify:track:b", &["spotify:track:c"]);
    app.reconcile_pending_queue();
    let (_, next) = queue_uris(&app);
    assert_eq!(next, vec!["spotify:track:c"], "no resurrected row on top");
    assert!(
        app.pending_queue_adds.is_empty(),
        "the add has been consumed"
    );
}

/// Playing a queue row consumes it and every row before it.
#[test]
fn a_chosen_queue_row_plays_at_once_and_takes_the_rows_above() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.manual_queue = vec!["spotify:track:b".into(), "spotify:track:c".into()];
    app.queue = loaded_queue(
        "spotify:track:a",
        &["spotify:track:b", "spotify:track:c", "spotify:track:d"],
    );
    app.apply(
        Action::PlayFromRow {
            context: RowContext::Queue,
            uri: "spotify:track:c".into(),
            index: 1,
        },
        &ctx,
    );
    let (current, next) = queue_uris(&app);
    assert_eq!(current.as_deref(), Some("spotify:track:c"));
    assert_eq!(
        next,
        vec!["spotify:track:d"],
        "the rows after the chosen one stay"
    );
    assert_eq!(
        app.current_track_uri().as_deref(),
        Some("spotify:track:c"),
        "the chosen row is marked as playing at once"
    );
    assert!(
        app.manual_queue.is_empty(),
        "hand-queued songs consumed by the jump are let go"
    );
    assert!(app.play_pending("spotify:track:c"));
}

/// On this computer the rows above a chosen one are taken out of the
/// player's next tracks and one Next plays it, so none of them starts,
/// loads or counts as played on the way (#1316).
#[test]
fn a_chosen_queue_row_on_this_computer_starts_one_song_not_every_one_above_it() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local_ready = true;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue(
        "spotify:track:a",
        &[
            "spotify:track:b",
            "spotify:track:c",
            "spotify:track:d",
            "spotify:track:e",
        ],
    );
    assert!(matches!(app.target(), Target::Local));
    app.backend.take_player_commands();
    app.apply(
        Action::PlayFromRow {
            context: RowContext::Queue,
            uri: "spotify:track:d".into(),
            index: 2,
        },
        &ctx,
    );
    assert_eq!(
        app.backend.take_player_commands(),
        vec![PlayerCommand::JumpNextQueue {
            skipped: vec![
                vec!["spotify:track:b".to_string()],
                vec!["spotify:track:c".to_string()],
            ],
            chosen: vec!["spotify:track:d".into()],
            fallback_steps: 3,
        }]
    );
    let (current, next) = queue_uris(&app);
    assert_eq!(current.as_deref(), Some("spotify:track:d"));
    assert_eq!(next, vec!["spotify:track:e"]);
    assert!(app.play_pending("spotify:track:d"));
    app.backend.shutdown();
}

/// The Web API names a relinked song by the version it plays, while the
/// player may hold the one it was linked from. Both go to the player,
/// which takes out whichever it holds (#1316).
#[test]
fn a_queue_jump_names_a_relinked_row_by_both_its_uris() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local_ready = true;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    let relinked = |uri: &str, from: &str| {
        crate::api::models::PlayableItem::Track(crate::api::models::Track {
            uri: uri.into(),
            linked_from: Some(Box::new(crate::api::models::LinkedTrack {
                id: None,
                uri: from.into(),
            })),
            ..Default::default()
        })
    };
    app.queue = Loadable::Loaded(Queue {
        currently_playing: Some(queued_song("spotify:track:a")),
        queue: vec![
            relinked("spotify:track:b", "spotify:track:b-original"),
            queued_song("spotify:track:c"),
            relinked("spotify:track:d", "spotify:track:d-original"),
        ],
    });
    app.backend.take_player_commands();
    app.apply(
        Action::PlayFromRow {
            context: RowContext::Queue,
            uri: "spotify:track:d".into(),
            index: 2,
        },
        &ctx,
    );
    assert_eq!(
        app.backend.take_player_commands(),
        vec![PlayerCommand::JumpNextQueue {
            skipped: vec![
                vec![
                    "spotify:track:b".to_string(),
                    "spotify:track:b-original".to_string(),
                ],
                vec!["spotify:track:c".to_string()],
            ],
            chosen: vec![
                "spotify:track:d".to_string(),
                "spotify:track:d-original".to_string(),
            ],
            fallback_steps: 3,
        }],
        "each relinked row is named by both of its URIs"
    );
    let (current, next) = queue_uris(&app);
    assert_eq!(current.as_deref(), Some("spotify:track:d"));
    assert!(next.is_empty());
    app.backend.shutdown();
}

/// A list that does not follow the song this computer plays, such as
/// one restored at close or answered before a skip, names the wrong
/// rows to take out. The click asks for the live queue and plays nothing.
#[test]
fn a_queue_click_on_rows_that_do_not_follow_the_playing_song_sends_nothing() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local_ready = true;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue("spotify:track:old", &["spotify:track:b", "spotify:track:c"]);
    assert!(matches!(app.target(), Target::Local));
    app.backend.take_player_commands();
    app.apply(
        Action::PlayFromRow {
            context: RowContext::Queue,
            uri: "spotify:track:c".into(),
            index: 1,
        },
        &ctx,
    );
    assert!(app.backend.take_player_commands().is_empty());
    let (current, next) = queue_uris(&app);
    assert_eq!(current.as_deref(), Some("spotify:track:old"));
    assert_eq!(next, vec!["spotify:track:b", "spotify:track:c"]);
    assert!(!app.play_pending("spotify:track:c"));
    app.backend.shutdown();
}

/// The click names a song: when the rows have shifted under the
/// pointer, the song wins over the row number.
#[test]
fn a_clicked_queue_row_is_found_by_its_song_when_rows_shifted() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue("spotify:track:a", &["spotify:track:b", "spotify:track:c"]);
    app.apply(
        Action::PlayFromRow {
            context: RowContext::Queue,
            uri: "spotify:track:c".into(),
            index: 0,
        },
        &ctx,
    );
    let (current, next) = queue_uris(&app);
    assert_eq!(current.as_deref(), Some("spotify:track:c"));
    assert!(
        next.is_empty(),
        "the row above the chosen song went with it"
    );
}

/// Clear queue removes manual rows and preserves matching context rows.
#[test]
fn clear_queue_takes_the_hand_queued_rows_and_keeps_the_context() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.manual_queue = vec!["spotify:track:b".into(), "spotify:track:c".into()];
    app.queue = loaded_queue(
        "spotify:track:a",
        &[
            "spotify:track:b",
            "spotify:track:c",
            "spotify:track:c",
            "spotify:track:d",
        ],
    );
    assert!(app.can_clear_queue());
    app.apply(Action::ClearQueue, &ctx);
    let (_, next) = queue_uris(&app);
    assert_eq!(
        next,
        vec!["spotify:track:c", "spotify:track:d"],
        "one queued c goes, the context's own c stays"
    );
    assert!(app.manual_queue.is_empty());
    assert!(
        app.queue_sync.recheck_at.is_some(),
        "a fetch follows to sweep rows queued from other devices"
    );
}

/// Rule: clearing takes back the rows Add to queue added, and the
/// context's own copy of the same song is not one of them, however
/// recently the song was queued.
#[test]
fn clearing_a_just_queued_song_leaves_the_contexts_copy_of_it() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    // What is playing comes to b on its own later on.
    app.queue = loaded_queue(
        "spotify:track:a",
        &[
            "spotify:track:ctx1",
            "spotify:track:b",
            "spotify:track:ctx2",
        ],
    );
    app.apply(
        Action::AddToQueue {
            uri: "spotify:track:b".into(),
            label: "b".into(),
        },
        &ctx,
    );
    let (_, next) = queue_uris(&app);
    assert_eq!(
        next,
        vec![
            "spotify:track:b",
            "spotify:track:ctx1",
            "spotify:track:b",
            "spotify:track:ctx2",
        ],
        "one row queued on top, the context's own b still below"
    );
    assert!(app.can_clear_queue());
    app.apply(Action::ClearQueue, &ctx);
    let (_, next) = queue_uris(&app);
    assert_eq!(
        next,
        vec![
            "spotify:track:ctx1",
            "spotify:track:b",
            "spotify:track:ctx2",
        ],
        "the queued b goes and the context keeps the b it was going to play"
    );
}

/// Add to queue inserts after manual queue rows and before context rows.
#[test]
fn add_to_queue_appends_after_the_songs_already_queued() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue(
        "spotify:track:a",
        &["spotify:track:ctx1", "spotify:track:ctx2"],
    );
    app.apply(
        Action::AddToQueue {
            uri: "spotify:track:b".into(),
            label: "b".into(),
        },
        &ctx,
    );
    app.apply(
        Action::AddToQueue {
            uri: "spotify:track:c".into(),
            label: "c".into(),
        },
        &ctx,
    );
    let (_, next) = queue_uris(&app);
    assert_eq!(
        next,
        vec![
            "spotify:track:b",
            "spotify:track:c",
            "spotify:track:ctx1",
            "spotify:track:ctx2",
        ],
        "queued songs keep their order and stay ahead of the context"
    );
    assert_eq!(
        app.toasts.last().map(|toast| toast.message.as_str()),
        Some("c added to queue")
    );
}

fn album_queue_track(id: &str) -> Track {
    Track {
        uri: format!("spotify:track:{id}"),
        name: id.to_string(),
        ..Default::default()
    }
}

#[test]
fn starting_a_queued_album_preserves_its_manual_copies_and_clear_button() {
    let ctx = egui::Context::default();
    for advance in ["clear", "next", "natural"] {
        let mut app = headless_app();
        app.local.connected = true;
        app.local.track = Some(crate::player::LocalTrack {
            uri: "spotify:track:old".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.queue = loaded_queue("spotify:track:old", &["spotify:track:old-next"]);
        app.on_now_playing_changed();
        app.album_pages.insert(
            "album".into(),
            AlbumPage {
                tracks: PagedList {
                    items: ["intro", "second", "third"]
                        .into_iter()
                        .map(album_queue_track)
                        .collect(),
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
            &ctx,
        );
        app.add_to_queue("spotify:track:extra".into(), "Extra".into());
        let manual = app.manual_queue.clone();
        assert_eq!(manual.len(), 4);
        app.apply(
            Action::PlayContext {
                uri: "spotify:album:album".into(),
                offset_uri: None,
                offset_index: None,
            },
            &ctx,
        );
        let mut started = app.local.clone();
        started.track = Some(crate::player::LocalTrack {
            uri: "spotify:track:intro".into(),
            ..Default::default()
        });
        started.track_sequence += 1;
        app.handle_local(started);
        assert_eq!(
            app.manual_queue, manual,
            "the album start is not a queued play"
        );

        let next = [
            "spotify:track:intro",
            "spotify:track:second",
            "spotify:track:third",
            "spotify:track:extra",
            "spotify:track:second",
            "spotify:track:third",
        ];
        let Loadable::Loaded(fetched) = loaded_queue("spotify:track:intro", &next) else {
            unreachable!();
        };
        app.handle_api(ApiResponse::Queue {
            seq: app.queue_sync.seq.current(),
            result: Ok(fetched),
        });
        assert_eq!(queue_uris(&app).1, next);
        assert_eq!(app.queued_rows_len(), 4);
        assert!(app.can_clear_queue());

        // Restarting the same album also keeps its separate queued copy.
        app.apply(
            Action::PlayContext {
                uri: "spotify:album:album".into(),
                offset_uri: None,
                offset_index: None,
            },
            &ctx,
        );
        let mut restarted = app.local.clone();
        restarted.track_sequence += 1;
        app.handle_local(restarted);
        assert_eq!(app.manual_queue, manual);
        assert_eq!(queue_uris(&app).1, next);

        if advance != "clear" {
            if advance == "next" {
                app.apply(Action::Next, &ctx);
                assert_eq!(app.queued_rows_len(), 3);
            }
            // The queued intro has the same URI and metadata as the album's
            // intro. Both Next and natural completion consume it once.
            let mut queued_intro = app.local.clone();
            queued_intro.track_sequence += 1;
            app.handle_local(queued_intro);
            assert_eq!(app.manual_queue, manual[1..]);
            assert_eq!(queue_uris(&app).1, next[1..]);
            assert_eq!(app.queued_rows_len(), 3);
            assert!(app.can_clear_queue());
        }

        app.apply(Action::ClearQueue, &ctx);
        assert_eq!(queue_uris(&app).1, next[4..]);
        assert!(!app.can_clear_queue());
        app.backend.shutdown();
    }
}

#[test]
fn replaying_a_song_only_consumes_a_queue_copy_when_the_queue_advances() {
    let ctx = egui::Context::default();
    for repeat in [RepeatMode::Off, RepeatMode::Track] {
        let mut app = headless_app();
        app.local = LocalState {
            connected: true,
            playback: Playback::Playing,
            repeat,
            track: Some(crate::player::LocalTrack {
                uri: "spotify:track:a".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        app.on_now_playing_changed();
        app.manual_queue = vec!["spotify:track:b".into(), "spotify:track:b".into()];
        app.queue = loaded_queue(
            "spotify:track:a",
            &[
                "spotify:track:b",
                "spotify:track:b",
                "spotify:track:context",
            ],
        );
        app.apply(Action::Next, &ctx);
        let mut started = app.local.clone();
        started.track = Some(crate::player::LocalTrack {
            uri: "spotify:track:b".into(),
            ..Default::default()
        });
        started.track_sequence += 1;
        app.handle_local(started);
        assert_eq!(app.manual_queue, ["spotify:track:b"]);
        assert_eq!(app.queued_rows_len(), 1);
        // Next ended Repeat One (#1022); the listener turns it back on
        // for the new song.
        app.apply(Action::SetRepeat(repeat), &ctx);

        let mut again = app.local.clone();
        again.track_sequence += 1;
        app.handle_local(again);
        if repeat == RepeatMode::Track {
            assert_eq!(app.manual_queue, ["spotify:track:b"]);
            assert_eq!(
                app.queued_rows_len(),
                1,
                "repeat does not advance the queue"
            );
            app.apply(Action::Next, &ctx);
            let mut skipped = app.local.clone();
            skipped.track_sequence += 1;
            app.handle_local(skipped);
        }
        assert!(app.manual_queue.is_empty());
        assert_eq!(queue_uris(&app).1, ["spotify:track:context"]);
        app.backend.shutdown();
    }
}

#[test]
fn queue_album_uses_every_cached_song_in_order_and_preserves_duplicates() {
    for local in [false, true] {
        let mut app = test_app(if local {
            "album-queue-local"
        } else {
            "album-queue-remote"
        });
        app.local_ready = local;
        app.local.playback = Playback::Playing;
        app.local.connected = local;
        app.local.track = Some(crate::player::LocalTrack {
            uri: "spotify:track:current".into(),
            ..Default::default()
        });
        app.queue = loaded_queue(
            "spotify:track:current",
            &["spotify:track:manual", "spotify:track:context"],
        );
        app.manual_queue.push("spotify:track:manual".into());
        let mut tracks: Vec<_> = (0..120)
            .map(|n| album_queue_track(&format!("song{n}")))
            .collect();
        tracks.push(album_queue_track("song0"));
        let expected: Vec<_> = tracks.iter().map(|track| track.uri.clone()).collect();
        tracks.push(Track {
            is_playable: Some(false),
            ..album_queue_track("unavailable")
        });
        tracks.push(Track::default());
        tracks.push(Track {
            is_local: true,
            ..album_queue_track("local")
        });
        app.album_pages.insert(
            "album".into(),
            AlbumPage {
                tracks: PagedList {
                    items: tracks,
                    loaded_once: true,
                    next_offset: None,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let action = Action::AddToQueue {
            uri: "spotify:album:album".into(),
            label: "Album".into(),
        };
        app.apply(action.clone(), &egui::Context::default());
        app.apply(action, &egui::Context::default());
        let (_, queued) = queue_uris(&app);
        assert_eq!(queued[0], "spotify:track:manual");
        assert_eq!(queued[1..queued.len() - 1], expected);
        assert_eq!(queued.last().unwrap(), "spotify:track:context");
        if local {
            assert_eq!(app.backend.take_queued_tracks(), expected);
            assert!(app.backend.take_queue_requests().is_empty());
        } else {
            let requests = app.backend.take_queue_requests();
            assert_eq!(requests.len(), 1);
            assert!(
                matches!(&requests[0], ApiRequest::AddManyToQueue { uris, .. } if uris == &expected)
            );
        }
        assert!(app.pending_album_queues.is_empty());
        app.add_to_queue("spotify:track:after".into(), "After".into());
        let (_, queued) = queue_uris(&app);
        assert_eq!(
            queued[queued.len() - 2],
            "spotify:track:after",
            "a later song stays after an album longer than 100 tracks"
        );
        app.backend.shutdown();
    }
}

#[test]
fn queue_album_fetches_all_pages_before_appending_and_ignores_old_pages() {
    let mut app = test_app("album-queue-pages");
    app.queue = loaded_queue("spotify:track:current", &["spotify:track:context"]);
    app.add_to_queue("spotify:album:album".into(), "Album".into());
    let request = app.album_queue_serial;
    let requests = app.backend.take_queue_requests();
    assert!(matches!(
        &requests[..],
        [ApiRequest::AlbumQueueTracks { offset: 0, .. }]
    ));
    let page = crate::api::models::Page {
        items: vec![album_queue_track("one"), album_queue_track("two")],
        offset: 0,
        limit: 2,
        total: 3,
        next: Some("next".into()),
    };
    app.handle_api(ApiResponse::AlbumQueueTracks {
        request,
        offset: 0,
        result: Ok(page.clone()),
    });
    assert_eq!(queue_uris(&app).1, ["spotify:track:context"]);
    let requests = app.backend.take_queue_requests();
    assert!(matches!(
        &requests[..],
        [ApiRequest::AlbumQueueTracks { offset: 2, .. }]
    ));
    app.handle_api(ApiResponse::AlbumQueueTracks {
        request,
        offset: 0,
        result: Ok(page),
    });
    assert!(app.backend.take_queue_requests().is_empty());
    app.handle_api(ApiResponse::AlbumQueueTracks {
        request,
        offset: 2,
        result: Ok(crate::api::models::Page {
            items: vec![album_queue_track("one")],
            offset: 2,
            limit: 2,
            total: 3,
            next: None,
        }),
    });
    assert_eq!(
        queue_uris(&app).1,
        [
            "spotify:track:one",
            "spotify:track:two",
            "spotify:track:one",
            "spotify:track:context"
        ]
    );
    assert!(app.pending_album_queues.is_empty());
    app.backend.shutdown();
}

#[test]
fn remote_album_queue_keeps_its_rows_while_rate_limited_writes_are_pending() {
    let mut app = test_app("album-queue-stale");
    app.queue = loaded_queue("spotify:track:current", &["spotify:track:context"]);
    let old = app.queue.get().unwrap().clone();
    app.queue_album_tracks(
        vec![
            album_queue_track("a"),
            album_queue_track("b"),
            album_queue_track("a"),
        ],
        "Album".into(),
    );
    let request = app.album_queue_serial;
    for addition in &mut app.pending_queue_adds {
        addition.at = Instant::now() - Duration::from_secs(60);
    }
    app.expire_pending_queue_adds();
    assert_eq!(app.pending_queue_adds.len(), 3);
    for _ in 0..u16::from(u8::MAX) + 2 {
        app.handle_api(ApiResponse::Queue {
            seq: app.queue_sync.seq.current(),
            result: Ok(old.clone()),
        });
        assert_eq!(
            queue_uris(&app).1,
            [
                "spotify:track:a",
                "spotify:track:b",
                "spotify:track:a",
                "spotify:track:context"
            ]
        );
    }
    app.handle_api(ApiResponse::Queue {
        seq: app.queue_sync.seq.current(),
        result: Err(crate::api::ApiError::RateLimited),
    });
    assert_eq!(
        queue_uris(&app).1,
        [
            "spotify:track:a",
            "spotify:track:b",
            "spotify:track:a",
            "spotify:track:context"
        ]
    );
    app.handle_api(ApiResponse::QueueBatchAdded {
        request,
        added: 3,
        result: Ok(()),
    });
    assert!(app.pending_queue_batches.is_empty());
    assert!(
        app.pending_queue_adds
            .iter()
            .all(|addition| addition.at.elapsed() < Duration::from_secs(1))
    );
    app.backend.shutdown();
}

#[test]
fn rejected_queue_copies_leave_accepted_later_and_context_copies_intact() {
    let mut app = test_app("queue-partial-failure");
    app.queue = loaded_queue("spotify:track:current", &["spotify:track:a"]);
    app.queue_album_tracks(
        vec![
            album_queue_track("a"),
            album_queue_track("a"),
            album_queue_track("b"),
        ],
        "Album".into(),
    );
    let album = app.album_queue_serial;
    // Bypass click debounce: this is a separately selected occurrence.
    app.queue_one("spotify:track:a".into(), "Later A".into(), false);
    let later = app.album_queue_serial;
    app.handle_api(ApiResponse::QueueBatchAdded {
        request: album,
        added: 1,
        result: Err(crate::api::ApiError::Status {
            status: 403,
            message: "Rejected".into(),
        }),
    });
    assert_eq!(app.manual_queue, ["spotify:track:a", "spotify:track:a"]);
    assert_eq!(
        queue_uris(&app).1,
        ["spotify:track:a", "spotify:track:a", "spotify:track:a"]
    );
    assert_eq!(app.pending_queue_adds.len(), 2);
    assert_eq!(app.pending_queue_adds[1].manual_index, 1);
    assert_eq!(app.pending_queue_adds[1].write, Some((later, 0)));
    app.handle_api(ApiResponse::QueueBatchAdded {
        request: later,
        added: 0,
        result: Err(crate::api::ApiError::QuotaExhausted),
    });
    assert_eq!(app.manual_queue, ["spotify:track:a"]);
    assert_eq!(queue_uris(&app).1, ["spotify:track:a", "spotify:track:a"]);
    app.backend.shutdown();
}

#[test]
fn pending_single_keeps_its_name_and_duration_during_and_after_a_cooldown() {
    let mut app = test_app("queue-single-cooldown");
    app.queue = loaded_queue("spotify:track:current", &["spotify:track:context"]);
    let old = app.queue.get().unwrap().clone();
    let track = Track {
        duration_ms: 215_000,
        ..album_queue_track("single")
    };
    app.album_pages.insert(
        "album".into(),
        AlbumPage {
            tracks: PagedList {
                items: vec![track.clone()],
                ..Default::default()
            },
            ..Default::default()
        },
    );
    app.add_to_queue(track.uri.clone(), track.name.clone());
    let request = app.album_queue_serial;
    app.album_pages.clear();
    app.track_cache.clear();
    app.pending_queue_adds[0].at = Instant::now() - Duration::from_secs(90);
    app.handle_api(ApiResponse::Queue {
        seq: app.queue_sync.seq.current(),
        result: Ok(old.clone()),
    });
    let row = &app.queue.get().unwrap().queue[0];
    assert_eq!(row.name(), track.name);
    assert_eq!(row.duration_ms(), track.duration_ms);
    app.handle_api(ApiResponse::QueueBatchAdded {
        request,
        added: 1,
        result: Ok(()),
    });
    app.handle_api(ApiResponse::Queue {
        seq: app.queue_sync.seq.current(),
        result: Ok(old),
    });
    let row = &app.queue.get().unwrap().queue[0];
    assert_eq!(row.uri(), track.uri);
    assert_eq!(row.name(), track.name);
    assert_eq!(row.duration_ms(), track.duration_ms);
    app.backend.shutdown();
}

#[test]
fn pending_album_queue_cannot_survive_clear_sign_out_or_device_change() {
    for cancel in ["clear", "sign-out", "device", "failure"] {
        let mut app = test_app(&format!("album-queue-cancel-{cancel}"));
        app.local_ready = true;
        app.queue = loaded_queue("spotify:track:current", &["spotify:track:context"]);
        app.add_to_queue("spotify:album:album".into(), "Album".into());
        let request = app.album_queue_serial;
        app.backend.take_queue_requests();
        match cancel {
            "clear" => app.clear_queue(),
            "sign-out" => app.reset_data(),
            "device" => app.selected_device = Some("phone".into()),
            "failure" => app.handle_api(ApiResponse::AlbumQueueTracks {
                request,
                offset: 0,
                result: Err(crate::api::ApiError::RateLimited),
            }),
            _ => unreachable!(),
        }
        app.handle_api(ApiResponse::AlbumQueueTracks {
            request,
            offset: 0,
            result: Ok(crate::api::models::Page {
                items: vec![album_queue_track("late")],
                ..Default::default()
            }),
        });
        assert!(app.manual_queue.is_empty());
        assert!(app.pending_album_queues.is_empty());
        assert!(app.backend.take_queue_requests().is_empty());
        assert!(app.backend.take_queued_tracks().is_empty());
        app.backend.shutdown();
    }
}

/// Separate requests may queue duplicates; duplicate click events do not.
#[test]
fn asking_play_next_twice_queues_two_rows() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue("spotify:track:a", &["spotify:track:ctx1"]);
    let add = Action::AddToQueue {
        uri: "spotify:track:b".into(),
        label: "b".into(),
    };
    app.apply(add.clone(), &ctx);
    app.apply(add.clone(), &ctx);
    let (_, next) = queue_uris(&app);
    assert_eq!(
        next,
        vec!["spotify:track:b", "spotify:track:ctx1"],
        "the double-click's second click is not a second wish"
    );
    // Simulate a later request.
    for addition in &mut app.pending_queue_adds {
        addition.at = Instant::now() - QUEUE_ADD_DEBOUNCE;
    }
    app.apply(add, &ctx);
    let (_, next) = queue_uris(&app);
    assert_eq!(
        next,
        vec!["spotify:track:b", "spotify:track:b", "spotify:track:ctx1"],
        "two asks are two rows, one after the other"
    );
}

/// A playlist can hold the same song twice. Picking both rows and
/// choosing Add to queue is one ask for each row, so the song is queued
/// twice, as the notification says.
#[test]
fn a_song_picked_twice_is_queued_twice() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue("spotify:track:a", &["spotify:track:ctx1"]);
    let add = Action::QueueMany {
        songs: vec![
            ("spotify:track:b".into(), "b".into()),
            ("spotify:track:c".into(), "c".into()),
            ("spotify:track:b".into(), "b".into()),
        ],
    };
    app.apply(add.clone(), &ctx);
    // The same click arriving twice is still one ask.
    let toasts = app.toasts.len();
    app.apply(add.clone(), &ctx);
    assert_eq!(app.toasts.len(), toasts, "no second addition to announce");
    let (_, next) = queue_uris(&app);
    assert_eq!(
        next,
        vec![
            "spotify:track:b",
            "spotify:track:c",
            "spotify:track:b",
            "spotify:track:ctx1",
        ],
        "every picked row is queued, in order"
    );
    assert_eq!(
        app.manual_queue,
        vec!["spotify:track:b", "spotify:track:c", "spotify:track:b"]
    );
    assert_eq!(
        app.toasts.last().map(|toast| toast.message.as_str()),
        Some("3 songs added to queue")
    );
    // A later request is separate and must preserve its duplicates too.
    for addition in &mut app.pending_queue_adds {
        addition.at = Instant::now() - QUEUE_ADD_DEBOUNCE;
    }
    app.apply(add, &ctx);
    assert_eq!(
        queue_uris(&app).1,
        [
            "spotify:track:b",
            "spotify:track:c",
            "spotify:track:b",
            "spotify:track:b",
            "spotify:track:c",
            "spotify:track:b",
            "spotify:track:ctx1"
        ]
    );
}

#[test]
fn a_queue_batch_reports_only_rows_it_added() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.queue = loaded_queue("spotify:track:a", &["spotify:track:ctx1"]);
    app.apply(
        Action::AddToQueue {
            uri: "spotify:track:b".into(),
            label: "b".into(),
        },
        &ctx,
    );
    app.apply(
        Action::QueueMany {
            songs: vec![
                ("spotify:track:b".into(), "b".into()),
                ("spotify:track:c".into(), "c".into()),
                ("spotify:track:c".into(), "c".into()),
            ],
        },
        &ctx,
    );
    assert_eq!(
        queue_uris(&app).1,
        [
            "spotify:track:b",
            "spotify:track:c",
            "spotify:track:c",
            "spotify:track:ctx1"
        ]
    );
    assert_eq!(app.toasts.last().unwrap().message, "2 songs added to queue");
    let toasts = app.toasts.len();
    app.apply(Action::QueueMany { songs: vec![] }, &ctx);
    assert_eq!(app.toasts.len(), toasts, "an empty batch adds nothing");
}

/// A response superseded by a newer request is ignored.
#[test]
fn an_overtaken_queue_answer_is_dropped_unread() {
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue("spotify:track:a", &["spotify:track:b"]);
    app.queue_sync.seq = crate::held::Latest::new();
    app.queue_sync.seq.next();
    app.queue_sync.seq.next();
    let old_story = Queue {
        currently_playing: Some(queued_song("spotify:track:a")),
        queue: Vec::new(),
    };
    app.handle_api(ApiResponse::Queue {
        seq: 1,
        result: Ok(old_story),
    });
    let (_, next) = queue_uris(&app);
    assert_eq!(
        next,
        vec!["spotify:track:b"],
        "the overtaken answer changed nothing"
    );
    let current_story = Queue {
        currently_playing: Some(queued_song("spotify:track:a")),
        queue: vec![
            queued_song("spotify:track:b"),
            queued_song("spotify:track:c"),
        ],
    };
    app.handle_api(ApiResponse::Queue {
        seq: 2,
        result: Ok(current_story),
    });
    let (_, next) = queue_uris(&app);
    assert_eq!(next, vec!["spotify:track:b", "spotify:track:c"]);
}

/// Rule: a row you queued is put back until Spotify confirms it, in
/// its place after the queued section, not on top of it.
#[test]
fn a_missing_queued_row_returns_to_its_place() {
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.manual_queue = vec!["spotify:track:b".into(), "spotify:track:c".into()];
    app.pending_queue_adds = vec![PendingQueueAdd {
        item: queued_song("spotify:track:c"),
        at: Instant::now(),
        manual_index: 1,
        write: None,
    }];
    // Spotify's answer knows b already but not c yet.
    app.queue = loaded_queue(
        "spotify:track:a",
        &["spotify:track:b", "spotify:track:ctx1"],
    );
    app.reconcile_pending_queue();
    let (_, next) = queue_uris(&app);
    assert_eq!(
        next,
        vec!["spotify:track:b", "spotify:track:c", "spotify:track:ctx1"],
        "the missing row comes back after the queued section"
    );
}

/// The view splits the queue where the user's own songs end; rows
/// queued elsewhere or belonging to the context stay below the line.
#[test]
fn the_queued_section_covers_only_the_users_own_rows() {
    let mut app = headless_app();
    app.manual_queue = vec!["spotify:track:b".into(), "spotify:track:c".into()];
    app.queue = loaded_queue(
        "spotify:track:a",
        &[
            "spotify:track:b",
            "spotify:track:c",
            "spotify:track:ctx1",
            "spotify:track:c",
        ],
    );
    assert_eq!(
        app.queued_rows_len(),
        2,
        "the context's own copy of c does not count as queued"
    );
    app.manual_queue.clear();
    assert_eq!(app.queued_rows_len(), 0);
}

/// Changing shuffle rechecks the queue to reflect the new playback order.
#[test]
fn changing_shuffle_schedules_a_queue_recheck() {
    let mut app = headless_app();
    app.queue = loaded_queue("spotify:track:a", &["spotify:track:b"]);
    assert!(app.queue_sync.recheck_at.is_none());
    app.set_shuffle(true);
    assert!(
        app.queue_sync.recheck_at.is_some(),
        "toggling shuffle asks Spotify for the reordered queue"
    );
}

/// Toggling shuffle for local playback rechecks the queue, reveals the
/// new playback order without losing hand-queued songs, and ignores an
/// old response from before the toggle.
#[test]
fn shuffling_local_playback_updates_queue_and_keeps_user_songs() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:playing".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.manual_queue = vec!["spotify:track:manual1".into()];
    app.queue = loaded_queue(
        "spotify:track:playing",
        &[
            "spotify:track:manual1",
            "spotify:track:ctx1",
            "spotify:track:ctx2",
            "spotify:track:ctx3",
        ],
    );
    assert_eq!(app.queued_rows_len(), 1);

    // Toggle shuffle on local player.
    app.set_shuffle(true);
    assert!(
        app.queue_sync.recheck_at.is_some(),
        "toggling shuffle schedules a queue recheck"
    );

    // Start the queue refresh with a new sequence number.
    app.refresh_queue(true);
    let seq = app.queue_sync.seq.current();

    // A response from before the shuffle command is dropped unread.
    let old_response = Queue {
        currently_playing: Some(queued_song("spotify:track:playing")),
        queue: vec![
            queued_song("spotify:track:manual1"),
            queued_song("spotify:track:ctx1"),
            queued_song("spotify:track:ctx2"),
            queued_song("spotify:track:ctx3"),
        ],
    };
    app.handle_api(ApiResponse::Queue {
        seq: seq - 1,
        result: Ok(old_response),
    });
    let (_, next) = queue_uris(&app);
    assert_eq!(
        next,
        vec![
            "spotify:track:manual1",
            "spotify:track:ctx1",
            "spotify:track:ctx2",
            "spotify:track:ctx3",
        ],
        "the superseded pre-shuffle response is dropped unread"
    );

    // When the fresh response arrives, the context rows reflect the new shuffle
    // order while manually queued rows stay on top.
    let shuffled_response = Queue {
        currently_playing: Some(queued_song("spotify:track:playing")),
        queue: vec![
            queued_song("spotify:track:manual1"),
            queued_song("spotify:track:ctx3"),
            queued_song("spotify:track:ctx1"),
            queued_song("spotify:track:ctx2"),
        ],
    };
    app.handle_api(ApiResponse::Queue {
        seq,
        result: Ok(shuffled_response),
    });

    let (current, next) = queue_uris(&app);
    assert_eq!(current.as_deref(), Some("spotify:track:playing"));
    assert_eq!(
        next,
        vec![
            "spotify:track:manual1",
            "spotify:track:ctx3",
            "spotify:track:ctx1",
            "spotify:track:ctx2",
        ],
        "the user's song stays on top and the shuffled context order is shown"
    );
    assert_eq!(
        app.queued_rows_len(),
        1,
        "the user's queued section is preserved"
    );
}

/// Toggling shuffle for remote playback rechecks the queue on confirmation,
/// adopts the new shuffle order while keeping hand-queued songs, and drops
/// an overtaken response.
#[test]
fn shuffling_remote_playback_updates_queue_and_keeps_user_songs() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.local_ready = false;
    app.selected_device = Some("speaker".into());
    app.remote = Some(RemoteSnapshot {
        state: PlaybackState {
            device: Some(crate::api::models::Device {
                id: Some("speaker".into()),
                name: "Speaker".into(),
                is_active: true,
                ..Default::default()
            }),
            item: Some(crate::api::models::PlayableItem::Track(
                crate::api::models::Track {
                    uri: "spotify:track:playing".into(),
                    ..Default::default()
                },
            )),
            is_playing: true,
            shuffle_state: false,
            ..Default::default()
        },
        received_at: Instant::now(),
    });
    app.manual_queue = vec!["spotify:track:manual1".into()];
    app.queue = loaded_queue(
        "spotify:track:playing",
        &[
            "spotify:track:manual1",
            "spotify:track:ctx1",
            "spotify:track:ctx2",
        ],
    );
    assert_eq!(app.queued_rows_len(), 1);

    // Turn on shuffle on the remote target.
    app.set_shuffle(true);
    assert!(app.queue_sync.recheck_at.is_some());

    // Spotify confirms the remote shuffle action.
    app.handle_api(ApiResponse::Remote {
        action: RemoteAction::Shuffle(true),
        result: Ok(()),
    });
    assert!(
        app.queue_sync.recheck_at.is_some(),
        "confirmed remote shuffle rechecks the queue"
    );

    // Fetch the queue with a new sequence number.
    app.refresh_queue(true);
    let seq = app.queue_sync.seq.current();

    // An older response is ignored.
    let stale = Queue {
        currently_playing: Some(queued_song("spotify:track:playing")),
        queue: vec![
            queued_song("spotify:track:manual1"),
            queued_song("spotify:track:ctx1"),
            queued_song("spotify:track:ctx2"),
        ],
    };
    app.handle_api(ApiResponse::Queue {
        seq: seq - 1,
        result: Ok(stale),
    });
    assert_eq!(
        queue_uris(&app).1,
        vec![
            "spotify:track:manual1",
            "spotify:track:ctx1",
            "spotify:track:ctx2",
        ]
    );

    // The confirming response shows the new shuffle order.
    let shuffled = Queue {
        currently_playing: Some(queued_song("spotify:track:playing")),
        queue: vec![
            queued_song("spotify:track:manual1"),
            queued_song("spotify:track:ctx2"),
            queued_song("spotify:track:ctx1"),
        ],
    };
    app.handle_api(ApiResponse::Queue {
        seq,
        result: Ok(shuffled),
    });

    let (current, next) = queue_uris(&app);
    assert_eq!(current.as_deref(), Some("spotify:track:playing"));
    assert_eq!(
        next,
        vec![
            "spotify:track:manual1",
            "spotify:track:ctx2",
            "spotify:track:ctx1",
        ],
        "remote shuffle preserves hand-queued songs and updates context rows"
    );
    assert_eq!(app.queued_rows_len(), 1);
}

/// A queue fetch already in flight before a local reorder must not be
/// allowed to land afterwards and undo it. Once resynced with the local
/// engine, a fresh fetch still reporting the pre-drag order is likewise
/// rejected as stale until it catches up.
#[test]
fn stale_queue_response_after_local_reorder_does_not_undo_it() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.local_ready = true;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:playing".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.manual_queue = vec![
        "spotify:track:manual1".into(),
        "spotify:track:manual2".into(),
    ];
    app.queue = loaded_queue(
        "spotify:track:playing",
        &[
            "spotify:track:manual1",
            "spotify:track:manual2",
            "spotify:track:ctx1",
        ],
    );

    // A periodic refresh is already in flight before the drag lands.
    app.refresh_queue(true);
    let outstanding_seq = app.queue_sync.seq.current();

    let ctx = egui::Context::default();
    app.apply(Action::MoveInQueue { from: 0, to: 2 }, &ctx);

    let reordered = vec![
        "spotify:track:manual2".to_string(),
        "spotify:track:manual1".to_string(),
        "spotify:track:ctx1".to_string(),
    ];
    assert_eq!(
        queue_uris(&app).1,
        reordered,
        "the reorder is applied optimistically"
    );

    // The request that was already outstanding lands after the move,
    // still reporting the pre-drag order. It must be superseded.
    let pre_drag_response = Queue {
        currently_playing: Some(queued_song("spotify:track:playing")),
        queue: vec![
            queued_song("spotify:track:manual1"),
            queued_song("spotify:track:manual2"),
            queued_song("spotify:track:ctx1"),
        ],
    };
    app.handle_api(ApiResponse::Queue {
        seq: outstanding_seq,
        result: Ok(pre_drag_response.clone()),
    });
    assert_eq!(
        queue_uris(&app).1,
        reordered,
        "a late pre-drag response must not undo the move"
    );

    // A fresh fetch, issued after the move, still reports the pre-drag
    // order because the local engine has not caught up to the resync
    // yet. It is rejected as stale rather than accepted.
    app.queue_sync.recheck_at = None;
    app.refresh_queue(true);
    let seq = app.queue_sync.seq.current();
    app.handle_api(ApiResponse::Queue {
        seq,
        result: Ok(pre_drag_response),
    });
    assert_eq!(
        queue_uris(&app).1,
        reordered,
        "a lagging fresh response must not undo the move either"
    );
    assert_eq!(app.queue_sync.stale_retries, 1);
    assert!(app.queue_sync.recheck_at.is_some());

    // Once the resync has landed, the confirmed order is accepted.
    let resynced_response = Queue {
        currently_playing: Some(queued_song("spotify:track:playing")),
        queue: vec![
            queued_song("spotify:track:manual2"),
            queued_song("spotify:track:manual1"),
            queued_song("spotify:track:ctx1"),
        ],
    };
    app.handle_api(ApiResponse::Queue {
        seq,
        result: Ok(resynced_response),
    });
    assert_eq!(app.queue_sync.stale_retries, 0);
    assert!(app.queue_sync.reorder_pending.peek().is_none());
    assert_eq!(queue_uris(&app).1, reordered);
}

/// Moving a queued row must keep every pending addition pointing at its
/// own song, not whichever row now sits in its old `manual_queue` slot.
#[test]
fn moving_a_queued_row_keeps_pending_additions_on_their_own_song() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.local_ready = true;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:playing".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.manual_queue = vec![
        "spotify:track:m0".into(),
        "spotify:track:m1".into(),
        "spotify:track:m2".into(),
    ];
    app.queue = loaded_queue(
        "spotify:track:playing",
        &["spotify:track:m0", "spotify:track:m1", "spotify:track:m2"],
    );
    app.pending_queue_adds = vec![
        PendingQueueAdd {
            item: queued_song("spotify:track:m0"),
            at: Instant::now(),
            manual_index: 0,
            write: None,
        },
        PendingQueueAdd {
            item: queued_song("spotify:track:m1"),
            at: Instant::now(),
            manual_index: 1,
            write: None,
        },
        PendingQueueAdd {
            item: queued_song("spotify:track:m2"),
            at: Instant::now(),
            manual_index: 2,
            write: None,
        },
    ];

    let ctx = egui::Context::default();
    // Drag "m0" past the end: it lands last, "m1" and "m2" each shift up one.
    app.apply(Action::MoveInQueue { from: 0, to: 3 }, &ctx);

    assert_eq!(
        app.manual_queue,
        ["spotify:track:m1", "spotify:track:m2", "spotify:track:m0"]
    );
    assert_eq!(app.pending_queue_adds.len(), 3);
    for addition in &app.pending_queue_adds {
        assert_eq!(
            app.manual_queue[addition.manual_index],
            addition.item.uri(),
            "pending addition must still name the song at its own index"
        );
    }
}

/// Local playback with three songs under Playing next and one context
/// row after them, for the repeated-move tests (#598).
fn app_with_local_manual_queue() -> App {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.local_ready = true;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:playing".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.manual_queue = vec![
        "spotify:track:a".into(),
        "spotify:track:b".into(),
        "spotify:track:c".into(),
    ];
    app.queue = loaded_queue(
        "spotify:track:playing",
        &[
            "spotify:track:a",
            "spotify:track:b",
            "spotify:track:c",
            "spotify:track:ctx",
        ],
    );
    app
}

#[test]
fn play_next_preserves_selection_order_and_current_playback() {
    let ctx = egui::Context::default();
    for playback in [Playback::Playing, Playback::Paused] {
        for empty in [false, true] {
            let mut app = app_with_local_manual_queue();
            app.backend.set_offline(true);
            app.local.playback = playback;
            app.local.position_ms = 42_000;
            if empty {
                app.manual_queue.clear();
                app.queue = loaded_queue("spotify:track:playing", &["spotify:track:ctx"]);
            }
            let selection = ["spotify:track:b", "spotify:track:new", "spotify:track:b"];
            let expected: Vec<String> = selection
                .iter()
                .map(|uri| uri.to_string())
                .chain(app.manual_queue.clone())
                .collect();
            let action = Action::PlayNext {
                items: selection.iter().map(|uri| queued_song(uri)).collect(),
            };
            app.backend.take_player_commands();
            app.apply(action.clone(), &ctx);
            assert_eq!(app.manual_queue, expected);
            assert_eq!(
                queue_uris(&app),
                (
                    Some("spotify:track:playing".into()),
                    expected
                        .iter()
                        .cloned()
                        .chain(["spotify:track:ctx".into()])
                        .collect(),
                )
            );
            assert_eq!(app.local.playback, playback);
            assert_eq!(app.local.position_ms, 42_000);
            assert!(app.session_dirty);
            let commands = app.backend.take_player_commands();
            assert!(matches!(commands.first(), Some(PlayerCommand::ClearQueue)));
            assert_eq!(commands.len(), expected.len() + 1);
            for (command, uri) in commands.iter().skip(1).zip(&expected) {
                assert!(matches!(command, PlayerCommand::AddToQueue(queued) if queued == uri));
            }
            // A repeated click does not double the selection or resync again.
            app.apply(action, &ctx);
            assert_eq!(app.manual_queue, expected);
            assert!(app.backend.take_player_commands().is_empty());
            app.backend.shutdown();
        }
    }
}

#[test]
fn play_next_does_nothing_after_the_local_target_stops() {
    let mut app = app_with_local_manual_queue();
    app.backend.set_offline(true);
    let ctx = egui::Context::default();
    let original = queue_uris(&app);
    let manual = app.manual_queue.clone();
    app.backend.take_player_commands();
    app.apply(Action::PlayNext { items: vec![] }, &ctx);
    assert!(app.backend.take_player_commands().is_empty());

    // The menu can have been opened before playback moved to another device.
    app.local.playback = Playback::Stopped;
    app.local_ready = false;
    assert!(!app.queue_locally_reorderable());
    app.apply(
        Action::PlayNext {
            items: vec![queued_song("spotify:track:new")],
        },
        &ctx,
    );
    assert_eq!(queue_uris(&app), original);
    assert_eq!(app.manual_queue, manual);
    assert!(app.pending_queue_adds.is_empty());
    assert!(app.backend.take_player_commands().is_empty());
    assert!(app.backend.take_queue_requests().is_empty());
    app.backend.shutdown();
}

/// Spotify's queue refuses a `spotify:local:` URI ("Invalid track
/// uri"), so a local file the folder holds queues on this computer's
/// own player, which plays it from the folder like a playlist row.
/// Anywhere else it is not queued at all, not shown and then failed
/// (#1002).
#[test]
fn local_files_queue_on_this_computers_player() {
    const HELD: &str = "spotify:local:Leigh-Anne:My+Ego+Told+Me+To:Home:148";
    const ALSO_HELD: &str = "spotify:local:Leigh-Anne:My+Ego+Told+Me+To:Away:201";
    const MISSING: &str = "spotify:local:Someone:Else:Song:100";
    let ctx = egui::Context::default();
    let mut app = app_with_local_manual_queue();
    app.backend.set_offline(true);
    app.settings.local_files_folder = Some("/music".into());
    app.local_files = Some((
        "/music".into(),
        Arc::new(HashMap::from([
            (local_file_key(HELD), "/music/Home.mp3".into()),
            (local_file_key(ALSO_HELD), "/music/Away.mp3".into()),
        ])),
    ));
    assert!(app.can_queue(HELD));
    assert!(!app.can_queue(MISSING));
    assert!(app.can_queue("spotify:track:x"));
    app.backend.take_player_commands();

    app.apply(
        Action::AddToQueue {
            uri: HELD.into(),
            label: "Home".into(),
        },
        &ctx,
    );
    assert_eq!(
        app.manual_queue,
        [
            "spotify:track:a",
            "spotify:track:b",
            "spotify:track:c",
            HELD
        ]
    );
    assert_eq!(queue_uris(&app).1[3], HELD);
    assert_eq!(app.backend.take_queued_tracks(), [HELD]);
    assert!(app.backend.take_queue_requests().is_empty());

    // Play next rewrites the engine's queue with the local file in it.
    app.apply(
        Action::PlayNext {
            items: vec![local_track(ALSO_HELD)],
        },
        &ctx,
    );
    assert_eq!(app.manual_queue[0], ALSO_HELD);
    assert_eq!(
        app.backend.take_queued_tracks(),
        [
            ALSO_HELD,
            "spotify:track:a",
            "spotify:track:b",
            "spotify:track:c",
            HELD
        ]
    );

    // A local file the folder does not hold would never play.
    let before = app.manual_queue.clone();
    app.apply(
        Action::AddToQueue {
            uri: MISSING.into(),
            label: "Song".into(),
        },
        &ctx,
    );
    assert_eq!(app.manual_queue, before);
    assert!(app.backend.take_queued_tracks().is_empty());

    // With another device playing, a selection queues its Spotify songs
    // and leaves the local file out instead of failing on it.
    app.local.playback = Playback::Stopped;
    app.local_ready = false;
    assert!(!app.can_queue(HELD));
    app.apply(
        Action::QueueMany {
            songs: vec![
                ("spotify:track:x".into(), "X".into()),
                (HELD.into(), "Home".into()),
            ],
        },
        &ctx,
    );
    assert_eq!(
        app.manual_queue.last().map(String::as_str),
        Some("spotify:track:x")
    );
    assert!(
        !app.manual_queue[before.len()..]
            .iter()
            .any(|uri| uri == HELD)
    );
    let requests = app.backend.take_queue_requests();
    assert!(
        requests
            .iter()
            .all(|request| !format!("{request:?}").contains("spotify:local:"))
    );
    assert!(app.backend.take_queued_tracks().is_empty());
    app.backend.shutdown();
}

/// Each local move gets the full stale-answer allowance. Moves made in
/// quick succession used to share one budget, so an answer from the
/// middle of the engine's clear-and-re-add was accepted after a later
/// move and dropped the queued songs from Playing next (#598).
#[test]
fn every_local_move_restarts_the_stale_queue_allowance() {
    let mut app = app_with_local_manual_queue();
    let ctx = egui::Context::default();
    // Mid-resync, the engine reports the context with no queued songs.
    let mid_resync = Queue {
        currently_playing: Some(queued_song("spotify:track:playing")),
        queue: vec![queued_song("spotify:track:ctx")],
    };
    let answer_stale = |app: &mut App| {
        app.refresh_queue(true);
        let seq = app.queue_sync.seq.current();
        app.handle_api(ApiResponse::Queue {
            seq,
            result: Ok(mid_resync.clone()),
        });
    };

    app.apply(Action::MoveInQueue { from: 0, to: 2 }, &ctx);
    for _ in 0..QUEUE_STALE_RETRIES - 1 {
        answer_stale(&mut app);
    }
    app.apply(Action::MoveInQueue { from: 2, to: 0 }, &ctx);
    let moved = vec![
        "spotify:track:c".to_string(),
        "spotify:track:b".to_string(),
        "spotify:track:a".to_string(),
        "spotify:track:ctx".to_string(),
    ];
    for _ in 0..QUEUE_STALE_RETRIES - 1 {
        answer_stale(&mut app);
        assert_eq!(
            queue_uris(&app).1,
            moved,
            "a lagging answer must not undo the latest move"
        );
    }
    assert_eq!(app.queued_rows_len(), 3);
}

/// When the queue on show disagrees with the order the engine was
/// given, a move must still move the dragged song, and the rows must
/// then show the order that will actually play (#598).
#[test]
fn moving_a_row_shows_the_order_that_will_play() {
    let mut app = app_with_local_manual_queue();
    // Spotify's answer was accepted with two queued rows swapped.
    app.queue = loaded_queue(
        "spotify:track:playing",
        &[
            "spotify:track:b",
            "spotify:track:a",
            "spotify:track:c",
            "spotify:track:ctx",
        ],
    );
    let ctx = egui::Context::default();
    // The view resolves the dragged "b" to its manual_queue index.
    app.apply(Action::MoveInQueue { from: 1, to: 3 }, &ctx);

    assert_eq!(
        app.manual_queue,
        ["spotify:track:a", "spotify:track:c", "spotify:track:b"]
    );
    assert_eq!(
        queue_uris(&app).1,
        [
            "spotify:track:a",
            "spotify:track:c",
            "spotify:track:b",
            "spotify:track:ctx",
        ],
        "the rows must match the order sent to the engine"
    );
}

/// Remove from queue takes out the chosen row only: other copies of
/// the song stay, and so does the context after Playing next (#721).
#[test]
fn removing_a_queued_row_takes_only_that_row() {
    let mut app = app_with_local_manual_queue();
    app.manual_queue = vec![
        "spotify:track:a".into(),
        "spotify:track:b".into(),
        "spotify:track:a".into(),
    ];
    // Spotify's accepted answer lists the queued rows in another order.
    app.queue = loaded_queue(
        "spotify:track:playing",
        &[
            "spotify:track:a",
            "spotify:track:a",
            "spotify:track:b",
            "spotify:track:ctx",
        ],
    );
    app.pending_queue_adds = vec![PendingQueueAdd {
        item: queued_song("spotify:track:a"),
        at: Instant::now(),
        manual_index: 2,
        write: None,
    }];
    let ctx = egui::Context::default();
    // A Next up row, and an index that no longer holds its song, stay.
    app.apply(
        Action::RemoveFromQueue {
            rows: vec![
                (3, "spotify:track:ctx".into()),
                (0, "spotify:track:b".into()),
            ],
        },
        &ctx,
    );
    assert_eq!(app.manual_queue.len(), 3);
    assert_eq!(queue_uris(&app).1.len(), 4);

    app.apply(
        Action::RemoveFromQueue {
            rows: vec![(2, "spotify:track:b".into())],
        },
        &ctx,
    );
    assert_eq!(app.manual_queue, ["spotify:track:a", "spotify:track:a"]);
    assert_eq!(
        queue_uris(&app).1,
        ["spotify:track:a", "spotify:track:a", "spotify:track:ctx"]
    );
    assert_eq!(app.queued_rows_len(), 2);
    assert_eq!(
        app.pending_queue_adds[0].manual_index, 1,
        "a pending addition must still name its own copy"
    );
}

/// Taking out the last queued row leaves the rest of Playing next as
/// it was, so a lagging answer that still has the song after them
/// must not bring it back (#721).
#[test]
fn stale_queue_response_after_removal_does_not_bring_the_song_back() {
    let mut app = app_with_local_manual_queue();
    let ctx = egui::Context::default();
    app.apply(
        Action::RemoveFromQueue {
            rows: vec![(2, "spotify:track:c".into())],
        },
        &ctx,
    );
    let removed = ["spotify:track:a", "spotify:track:b", "spotify:track:ctx"];
    assert_eq!(queue_uris(&app).1, removed);

    let answer = |app: &mut App, rows: &[&str]| {
        app.refresh_queue(true);
        let seq = app.queue_sync.seq.current();
        app.handle_api(ApiResponse::Queue {
            seq,
            result: Ok(Queue {
                currently_playing: Some(queued_song("spotify:track:playing")),
                queue: rows.iter().map(|uri| queued_song(uri)).collect(),
            }),
        });
    };
    answer(
        &mut app,
        &[
            "spotify:track:a",
            "spotify:track:b",
            "spotify:track:c",
            "spotify:track:ctx",
        ],
    );
    assert_eq!(queue_uris(&app).1, removed, "the song must stay removed");
    assert_eq!(app.queue_sync.stale_retries, 1);

    answer(&mut app, &removed);
    assert!(app.queue_sync.removed.peek().is_none());
    assert_eq!(queue_uris(&app).1, removed);
    assert_eq!(app.queued_rows_len(), 2);
}

/// Another device's queue cannot be rewritten, so its rows stay rather
/// than vanish and come back with the next answer.
#[test]
fn removing_from_another_devices_queue_changes_nothing() {
    let mut app = app_with_local_manual_queue();
    app.local_ready = false;
    app.selected_device = Some("phone".into());
    assert!(!app.can_remove_from_queue(0));
    let ctx = egui::Context::default();
    app.apply(
        Action::RemoveFromQueue {
            rows: vec![(0, "spotify:track:a".into())],
        },
        &ctx,
    );
    assert_eq!(app.manual_queue.len(), 3);
    assert_eq!(queue_uris(&app).1.len(), 4);
}

/// Inserting a dropped song into "Playing next" must keep every earlier
/// pending addition pointing at its own song, not the newly inserted row.
#[test]
fn inserting_in_queue_keeps_pending_additions_on_their_own_song() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.local_ready = true;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:playing".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.manual_queue = vec!["spotify:track:m0".into(), "spotify:track:m1".into()];
    app.queue = loaded_queue(
        "spotify:track:playing",
        &["spotify:track:m0", "spotify:track:m1"],
    );
    app.pending_queue_adds = vec![
        PendingQueueAdd {
            item: queued_song("spotify:track:m0"),
            at: Instant::now(),
            manual_index: 0,
            write: None,
        },
        PendingQueueAdd {
            item: queued_song("spotify:track:m1"),
            at: Instant::now(),
            manual_index: 1,
            write: None,
        },
    ];

    let ctx = egui::Context::default();
    // Drop "new" between "m0" and "m1": "m1"'s pending entry must shift.
    app.apply(
        Action::InsertInQueue {
            items: vec![queued_song("spotify:track:new")],
            position: 1,
        },
        &ctx,
    );

    assert_eq!(
        app.manual_queue,
        ["spotify:track:m0", "spotify:track:new", "spotify:track:m1"]
    );
    assert_eq!(app.pending_queue_adds.len(), 3);
    for addition in &app.pending_queue_adds {
        assert_eq!(
            app.manual_queue[addition.manual_index],
            addition.item.uri(),
            "pending addition must still name the song at its own index"
        );
    }
}

/// A stale queue answer whose current track does not match the active
/// local player is rejected rather than accepted after a shuffle toggle.
#[test]
fn stale_queue_after_shuffle_is_retried_and_not_accepted() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:playing".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue(
        "spotify:track:playing",
        &["spotify:track:ctx1", "spotify:track:ctx2"],
    );

    app.set_shuffle(true);
    app.refresh_queue(true);
    let seq = app.queue_sync.seq.current();

    // A stale response that reports an old playing track is rejected.
    let stale_track_response = Queue {
        currently_playing: Some(queued_song("spotify:track:old_song")),
        queue: vec![
            queued_song("spotify:track:ctx2"),
            queued_song("spotify:track:ctx1"),
        ],
    };
    app.handle_api(ApiResponse::Queue {
        seq,
        result: Ok(stale_track_response),
    });

    assert_eq!(
        queue_uris(&app).1,
        vec!["spotify:track:ctx1", "spotify:track:ctx2"],
        "the queue remains uncorrupted by the stale response"
    );
    assert_eq!(app.queue_sync.stale_retries, 1);
    assert!(app.queue_sync.recheck_at.is_some());
}

/// A lagging queue answer after a shuffle toggle with the same current song
/// and sequence is rejected and retried until the new order arrives.
#[test]
fn lagging_queue_after_shuffle_is_retried_until_new_order_arrives() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:playing".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.manual_queue = vec!["spotify:track:manual1".into()];
    app.queue = loaded_queue(
        "spotify:track:playing",
        &[
            "spotify:track:manual1",
            "spotify:track:ctx1",
            "spotify:track:ctx2",
            "spotify:track:ctx3",
        ],
    );

    app.set_shuffle(true);
    app.refresh_queue(true);
    let seq = app.queue_sync.seq.current();

    // A lagging response arrives with the same currently playing track and
    // the current sequence, but the context rows are still in the old order.
    let lagging_response = Queue {
        currently_playing: Some(queued_song("spotify:track:playing")),
        queue: vec![
            queued_song("spotify:track:manual1"),
            queued_song("spotify:track:ctx1"),
            queued_song("spotify:track:ctx2"),
            queued_song("spotify:track:ctx3"),
        ],
    };

    app.handle_api(ApiResponse::Queue {
        seq,
        result: Ok(lagging_response.clone()),
    });

    // The stale pre-shuffle order is rejected, preserving the existing queue,
    // incrementing the retry counter, and scheduling a prompt recheck.
    assert_eq!(app.queue_sync.stale_retries, 1);
    assert!(app.queue_sync.recheck_at.is_some());
    assert_eq!(
        queue_uris(&app).1,
        vec![
            "spotify:track:manual1",
            "spotify:track:ctx1",
            "spotify:track:ctx2",
            "spotify:track:ctx3",
        ]
    );

    // A second lagging response also retries.
    app.handle_api(ApiResponse::Queue {
        seq,
        result: Ok(lagging_response),
    });
    assert_eq!(app.queue_sync.stale_retries, 2);
    assert!(app.queue_sync.recheck_at.is_some());

    // Once the reordered response arrives, it is accepted and pending state clears.
    let new_order_response = Queue {
        currently_playing: Some(queued_song("spotify:track:playing")),
        queue: vec![
            queued_song("spotify:track:manual1"),
            queued_song("spotify:track:ctx3"),
            queued_song("spotify:track:ctx1"),
            queued_song("spotify:track:ctx2"),
        ],
    };

    app.handle_api(ApiResponse::Queue {
        seq,
        result: Ok(new_order_response),
    });

    assert_eq!(app.queue_sync.stale_retries, 0);
    assert!(app.queue_sync.shuffle_pending.peek().is_none());
    assert_eq!(
        queue_uris(&app).1,
        vec![
            "spotify:track:manual1",
            "spotify:track:ctx3",
            "spotify:track:ctx1",
            "spotify:track:ctx2",
        ]
    );
}

/// If Spotify returns an unchanged queue order after shuffle, Siphon
/// retries up to the limit and then accepts the result as a bounded fallback.
#[test]
fn unchanged_shuffle_result_has_bounded_fallback() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:playing".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue(
        "spotify:track:playing",
        &["spotify:track:ctx1", "spotify:track:ctx2"],
    );

    app.set_shuffle(true);
    app.refresh_queue(true);
    let seq = app.queue_sync.seq.current();

    let unchanged_response = Queue {
        currently_playing: Some(queued_song("spotify:track:playing")),
        queue: vec![
            queued_song("spotify:track:ctx1"),
            queued_song("spotify:track:ctx2"),
        ],
    };

    // Responses with the pre-shuffle order are rejected as stale and scheduled for retry.
    for expected_retries in 1..=QUEUE_STALE_RETRIES {
        app.handle_api(ApiResponse::Queue {
            seq,
            result: Ok(unchanged_response.clone()),
        });
        assert_eq!(app.queue_sync.stale_retries, expected_retries);
        assert!(app.queue_sync.recheck_at.is_some());
    }

    // The next response exceeds the retry limit, so Siphon accepts it.
    app.handle_api(ApiResponse::Queue {
        seq,
        result: Ok(unchanged_response),
    });
    assert_eq!(app.queue_sync.stale_retries, 0);
    assert!(app.queue_sync.shuffle_pending.peek().is_none());
    assert_eq!(
        queue_uris(&app).1,
        vec!["spotify:track:ctx1", "spotify:track:ctx2"]
    );
}

/// Closing and reopening restores queue rows and their manual split.
#[test]
fn the_queue_comes_back_after_a_restart() {
    let root = crate::test_dirs::temp_dir().join(format!(
        "spotifast-queue-restart-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let dirs = AppDirs {
        config: root.join("config"),
        state: root.join("state"),
        cache: root.join("cache"),
    };
    let options = AppOptions {
        media_controls: false,
        restore_sign_in: false,
        tray: false,
        autostart: false,
    };
    let mut app = App::new(
        &Waker::default(),
        dirs.clone(),
        Settings::default(),
        options,
    );
    app.local_ready = true;
    app.resume_track = Some("spotify:track:a".into());
    app.manual_queue = vec!["spotify:track:b".into()];
    app.queue = loaded_queue(
        "spotify:track:a",
        &["spotify:track:b", "spotify:track:ctx1"],
    );
    app.save_session();
    app.flush_files();

    let options = AppOptions {
        media_controls: false,
        restore_sign_in: false,
        tray: false,
        autostart: false,
    };
    let app = App::new(&Waker::default(), dirs, Settings::default(), options);
    let (_, next) = queue_uris(&app);
    assert_eq!(
        next,
        vec!["spotify:track:b", "spotify:track:ctx1"],
        "the queue is shown as it was left"
    );
    assert_eq!(
        app.queued_rows_len(),
        1,
        "the remembered hand-queued song keeps its own section"
    );
}

/// Saving the queue writes the playing song and every row after it,
/// each song once, in playing order.
#[test]
fn saving_the_queue_writes_each_song_once_in_order() {
    let mut app = headless_app();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.queue = loaded_queue(
        "spotify:track:a",
        &[
            "spotify:track:b",
            "spotify:track:a",
            "spotify:track:b",
            "spotify:track:c",
        ],
    );
    assert_eq!(
        app.queue_playlist_uris(),
        vec!["spotify:track:a", "spotify:track:b", "spotify:track:c"],
        "the playing song leads and a repeat wrap adds nothing"
    );
}
