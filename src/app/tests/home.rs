//! Home, For You, New Releases, Top Songs, Recents, radios and hidden songs.

use super::*;

fn cached_home() -> HomeSnapshot {
    HomeSnapshot {
        new_releases: None,
        made_for_you: None,
        made_for_you_personalized: false,
        top_mixes: cached_playlists(&["cached-mix"]),
        recently_played: Some(vec![played("spotify:track:cached-recent")]),
        top_artists: Some(vec![Artist {
            id: "cached-artist".into(),
            ..Artist::default()
        }]),
        top_tracks: Some(vec![song("spotify:track:cached-top")]),
        discover: [(
            "Discover Weekly".to_string(),
            cached_playlists(&["weekly"]).unwrap(),
        )]
        .into(),
        podcasts: vec![(
            Show {
                id: "show".into(),
                ..Show::default()
            },
            Vec::new(),
        )],
        ..Default::default()
    }
}

/// The last Home shows the moment the account is verified. Each shelf
/// Spotify answers for replaces its cached one and is saved; one it
/// turns away keeps it.
#[test]
fn the_cached_home_shows_until_spotify_answers_for_each_shelf() {
    let mut app = listener_app();
    app.load_home(false);
    let generation = app.home.generation;
    app.receive_account_caches("alice", 7, None, Some(cached_home()));
    assert_eq!(
        app.home.recently_played.get(),
        Some(&vec![played("spotify:track:cached-recent")])
    );
    assert!(app.home.made_for_you.get().is_some());
    assert_eq!(app.home.top_mixes.get().map(Vec::len), Some(1));
    assert_eq!(app.home.podcasts.len(), 1);

    app.handle_api(ApiResponse::RecentlyPlayed {
        who: RecentsFor::Home,
        generation,
        limit: HOME_RECENTS,
        result: Ok(crate::api::models::CursorPage {
            items: vec![played("spotify:track:fresh")],
            ..Default::default()
        }),
    });
    app.handle_api(ApiResponse::TopArtists {
        generation,
        result: Err(crate::api::ApiError::RateLimited),
    });
    app.handle_api(ApiResponse::TopTracks {
        period: TopPeriod::ShortTerm,
        offset: 0,
        full: false,
        generation,
        result: Ok(crate::api::models::Page {
            items: vec![song("spotify:track:fresh-top")],
            ..Default::default()
        }),
    });
    app.handle_api(ApiResponse::MadeForYou {
        generation: app.home.made_for_you_generation,
        personalized: false,
        result: Err(crate::api::ApiError::RateLimited),
        top_mixes: Err(crate::api::ApiError::RateLimited),
    });
    assert_eq!(
        app.home.recently_played.get(),
        Some(&vec![played("spotify:track:fresh")])
    );
    assert_eq!(app.home.top_artists.get().map(Vec::len), Some(1));
    assert!(
        app.home.made_for_you.get().is_some(),
        "a turned away search keeps what it showed"
    );
    assert_eq!(app.home.top_mixes.get().map(Vec::len), Some(1));
    app.handle_api(ApiResponse::NewReleases {
        generation: app.home.new_releases_generation,
        result: Err(crate::api::ApiError::RateLimited),
    });

    // The failed shelf refresh keeps its cached cards. Successful
    // recently played and top tracks answers are saved independently.
    let stored = app.backend.take_home_cache_stores();
    assert_eq!(stored.len(), 2);
    assert_eq!(app.home.awaiting, 0);
    let saved = stored.last().unwrap();
    assert_eq!(saved.account_id, "alice");
    assert_eq!(
        saved.data.recently_played,
        Some(vec![played("spotify:track:fresh")])
    );
    assert_eq!(saved.data.top_artists, cached_home().top_artists);
    assert_eq!(
        saved.data.top_tracks,
        Some(vec![song("spotify:track:fresh-top")])
    );
    assert_eq!(saved.data.made_for_you.as_ref().map(Vec::len), Some(1));
    assert_eq!(saved.data.top_mixes, cached_home().top_mixes);
    assert_eq!(saved.data.podcasts.len(), 1);
}

/// A shelf Spotify has not answered for is saved as unanswered, not as
/// empty, so the next start shows it loading, and later its error,
/// rather than an empty shelf. Older files with every shelf read back.
#[test]
fn an_unanswered_home_shelf_is_not_saved_as_empty() {
    let mut app = listener_app();
    app.load_home(false);
    app.handle_api(ApiResponse::RecentlyPlayed {
        who: RecentsFor::Home,
        generation: app.home.generation,
        limit: HOME_RECENTS,
        result: Ok(crate::api::models::CursorPage {
            items: vec![played("spotify:track:fresh")],
            ..Default::default()
        }),
    });
    let saved = app.backend.take_home_cache_stores().pop().unwrap().data;
    assert!(saved.recently_played.is_some());
    assert_eq!(saved.top_artists, None);
    assert_eq!(saved.top_tracks, None);

    let mut next = listener_app();
    next.load_home(false);
    next.receive_account_caches("alice", 7, None, Some(saved));
    assert!(next.home.recently_played.get().is_some());
    assert!(next.home.top_artists.is_loading());
    assert!(next.home.top_tracks.is_loading());

    let older: HomeSnapshot = serde_json::from_str(
        r#"{"recently_played":[],"top_artists":[],"top_tracks":[],"discover":{},"podcasts":[]}"#,
    )
    .unwrap();
    assert_eq!(older.top_artists, Some(Vec::new()));
}

/// Shelves Spotify already answered for are newer than the cache.
#[test]
fn a_late_home_cache_does_not_replace_live_shelves() {
    let mut app = listener_app();
    app.load_home(false);
    app.handle_api(ApiResponse::RecentlyPlayed {
        who: RecentsFor::Home,
        generation: app.home.generation,
        limit: HOME_RECENTS,
        result: Ok(crate::api::models::CursorPage {
            items: vec![played("spotify:track:fresh")],
            ..Default::default()
        }),
    });
    app.receive_account_caches("alice", 7, None, Some(cached_home()));
    assert_eq!(
        app.home.recently_played.get(),
        Some(&vec![played("spotify:track:fresh")])
    );
    assert_eq!(
        app.home.top_tracks.get(),
        Some(&vec![song("spotify:track:cached-top")])
    );
}

#[test]
fn top_period_spotify_mappings_and_labels() {
    assert_eq!(TopPeriod::ShortTerm.as_spotify(), "short_term");
    assert_eq!(TopPeriod::MediumTerm.as_spotify(), "medium_term");
    assert_eq!(TopPeriod::LongTerm.as_spotify(), "long_term");

    assert_eq!(TopPeriod::ShortTerm.index(), 0);
    assert_eq!(TopPeriod::MediumTerm.index(), 1);
    assert_eq!(TopPeriod::LongTerm.index(), 2);

    assert_eq!(TopPeriod::from_index(0), TopPeriod::ShortTerm);
    assert_eq!(TopPeriod::from_index(1), TopPeriod::MediumTerm);
    assert_eq!(TopPeriod::from_index(2), TopPeriod::LongTerm);
    assert_eq!(TopPeriod::from_index(99), TopPeriod::ShortTerm);

    let en = crate::i18n::Locale::English;
    assert_eq!(TopPeriod::ShortTerm.label(en), "Last 4 weeks");
    assert_eq!(TopPeriod::MediumTerm.label(en), "Last 6 months");
    assert_eq!(TopPeriod::LongTerm.label(en), "Past year");

    assert_eq!(
        TopPeriod::ShortTerm.subtitle(en),
        "Calculated from your listening over approximately the last 4 weeks."
    );
    assert_eq!(
        TopPeriod::MediumTerm.subtitle(en),
        "Calculated from your listening over approximately the last 6 months."
    );
    assert_eq!(
        TopPeriod::LongTerm.subtitle(en),
        "Calculated from several years of listening history."
    );
}

#[test]
fn switching_to_cached_period_uses_cache_without_network_request() {
    let mut app = listener_app();
    app.home.top_tracks_by_period[0] = Loadable::Loaded(vec![song("spotify:track:short-1")]);
    app.home.top_tracks_by_period[1] = Loadable::Loaded(vec![song("spotify:track:med-1")]);
    app.home.top_period = TopPeriod::ShortTerm;
    app.home.top_tracks = app.home.top_tracks_by_period[0].clone();

    app.backend.take_top_tracks_requests();

    // Switch to medium term (cached).
    app.actions
        .push(Action::SetTopPeriod(TopPeriod::MediumTerm));
    app.apply_actions(&egui::Context::default());
    assert_eq!(app.home.top_period, TopPeriod::MediumTerm);
    assert_eq!(
        app.home.top_tracks.get(),
        Some(&vec![song("spotify:track:med-1")])
    );

    // No new backend API requests should have been sent.
    let requests = app.backend.take_top_tracks_requests();
    assert!(requests.is_empty(), "cached period requires zero requests");
}

#[test]
fn switching_to_uncached_period_requests_only_that_period_once() {
    let mut app = listener_app();
    app.home.top_tracks_by_period[0] = Loadable::Loaded(vec![song("spotify:track:short-1")]);
    app.home.top_period = TopPeriod::ShortTerm;
    app.home.top_tracks = app.home.top_tracks_by_period[0].clone();

    app.backend.take_top_tracks_requests();

    // Switch to medium term (uncached).
    app.actions
        .push(Action::SetTopPeriod(TopPeriod::MediumTerm));
    app.apply_actions(&egui::Context::default());
    assert_eq!(app.home.top_period, TopPeriod::MediumTerm);
    assert!(app.home.top_tracks.is_loading());

    let requests = app.backend.take_top_tracks_requests();
    assert_eq!(requests.len(), 1);
    let (period, offset, full, _gen) = requests[0];
    assert_eq!(period, TopPeriod::MediumTerm);
    assert_eq!(offset, 0);
    assert!(!full, "Home shelf asks for preview limit, not full list");

    // Selecting the same loading period again does not duplicate the request.
    app.actions
        .push(Action::SetTopPeriod(TopPeriod::MediumTerm));
    app.apply_actions(&egui::Context::default());
    assert!(app.backend.take_top_tracks_requests().is_empty());
}

#[test]
fn stale_responses_do_not_overwrite_newer_selection() {
    let mut app = listener_app();
    app.home.top_period = TopPeriod::ShortTerm;

    // User switches to MediumTerm.
    app.actions
        .push(Action::SetTopPeriod(TopPeriod::MediumTerm));
    app.apply_actions(&egui::Context::default());
    let requests_med = app.backend.take_top_tracks_requests();
    assert_eq!(requests_med.len(), 1);
    let (period_med, _, _, gen_med) = requests_med[0];
    assert_eq!(period_med, TopPeriod::MediumTerm);

    // Before response arrives, user switches to LongTerm.
    app.actions.push(Action::SetTopPeriod(TopPeriod::LongTerm));
    app.apply_actions(&egui::Context::default());
    let requests_long = app.backend.take_top_tracks_requests();
    assert_eq!(requests_long.len(), 1);
    let (period_long, _, _, gen_long) = requests_long[0];
    assert_eq!(period_long, TopPeriod::LongTerm);
    assert!(app.home.top_tracks.is_loading());

    // Stale response for MediumTerm arrives.
    app.handle_api(ApiResponse::TopTracks {
        period: TopPeriod::MediumTerm,
        offset: 0,
        full: false,
        generation: gen_med,
        result: Ok(crate::api::models::Page {
            items: vec![song("spotify:track:med-ans")],
            ..Default::default()
        }),
    });

    // MediumTerm cache is populated, but currently displayed shelf is still LongTerm (Loading).
    assert_eq!(
        app.home.top_tracks_by_period[TopPeriod::MediumTerm.index()].get(),
        Some(&vec![song("spotify:track:med-ans")])
    );
    assert!(
        app.home.top_tracks.is_loading(),
        "stale response must not overwrite the newer period selection"
    );

    // Outdated generation for LongTerm arrives: should be dropped.
    app.handle_api(ApiResponse::TopTracks {
        period: TopPeriod::LongTerm,
        offset: 0,
        full: false,
        generation: gen_long.wrapping_sub(1),
        result: Ok(crate::api::models::Page {
            items: vec![song("spotify:track:long-obsolete")],
            ..Default::default()
        }),
    });
    assert!(app.home.top_tracks.is_loading());

    // Correct generation for LongTerm arrives: active shelf updates.
    app.handle_api(ApiResponse::TopTracks {
        period: TopPeriod::LongTerm,
        offset: 0,
        full: false,
        generation: gen_long,
        result: Ok(crate::api::models::Page {
            items: vec![song("spotify:track:long-ans")],
            ..Default::default()
        }),
    });
    assert_eq!(
        app.home.top_tracks.get(),
        Some(&vec![song("spotify:track:long-ans")])
    );
}

#[test]
fn home_and_top_songs_pages_share_period_selection_consistently() {
    let mut app = connected_listener();
    app.home.top_period = TopPeriod::ShortTerm;

    // Switch to LongTerm.
    app.actions.push(Action::SetTopPeriod(TopPeriod::LongTerm));
    app.apply_actions(&egui::Context::default());
    assert_eq!(app.home.top_period, TopPeriod::LongTerm);

    // Open TopSongs page: ensure_loaded is called.
    app.open(Page::TopSongs);
    assert_eq!(app.home.top_period, TopPeriod::LongTerm);
    let requests = app.backend.take_top_tracks_requests();
    // TopSongs requests the full list for LongTerm.
    assert!(
        requests
            .iter()
            .any(|(p, _, full, _)| *p == TopPeriod::LongTerm && *full)
    );
}

#[test]
fn snapshot_serialization_round_trip_and_backward_compatibility() {
    // Test backwards compatibility with older snapshot containing only top_tracks.
    let older_json = r#"{
            "recently_played": [],
            "top_artists": [],
            "top_tracks": [{"id": "old-track", "uri": "spotify:track:old-track"}],
            "discover": {},
            "podcasts": []
        }"#;
    let restored: HomeSnapshot = serde_json::from_str(older_json).unwrap();
    assert_eq!(restored.top_period, TopPeriod::ShortTerm);
    assert_eq!(
        restored.top_tracks.as_ref().map(|v| v[0].id.as_deref()),
        Some(Some("old-track"))
    );
    assert_eq!(restored.top_tracks_medium, None);
    assert_eq!(restored.top_tracks_long, None);

    // Test restoring into App.
    let mut app = listener_app();
    app.restore_home(restored);
    assert_eq!(
        app.home.top_tracks.get().map(|v| v[0].id.as_deref()),
        Some(Some("old-track"))
    );
    assert_eq!(
        app.home.top_tracks_by_period[0]
            .get()
            .map(|v| v[0].id.as_deref()),
        Some(Some("old-track"))
    );

    // Test round trip with all three periods.
    let full_snapshot = HomeSnapshot {
        top_period: TopPeriod::MediumTerm,
        top_tracks: Some(vec![song("spotify:track:short")]),
        top_tracks_medium: Some(vec![song("spotify:track:med")]),
        top_tracks_long: Some(vec![song("spotify:track:long")]),
        ..Default::default()
    };
    let serialized = serde_json::to_string(&full_snapshot).unwrap();
    let deserialized: HomeSnapshot = serde_json::from_str(&serialized).unwrap();
    assert_eq!(deserialized, full_snapshot);
}

#[test]
fn sign_out_resets_period_caches_and_rejects_in_flight_answers() {
    let mut app = listener_app();
    app.home.top_tracks_by_period[0] = Loadable::Loaded(vec![song("spotify:track:s1")]);
    app.home.top_tracks_by_period[1] = Loadable::Loaded(vec![song("spotify:track:m1")]);
    app.home.top_period = TopPeriod::MediumTerm;
    app.home.top_tracks = app.home.top_tracks_by_period[1].clone();

    let old_gen = app.home.top_tracks_generations[1];

    // Sign out resets data for the signed-out account.
    app.reset_data();
    assert_eq!(app.home.top_tracks.get(), None);
    assert_eq!(app.home.top_tracks_by_period[0].get(), None);
    assert_eq!(app.home.top_tracks_by_period[1].get(), None);

    // Late response from previous account arrives: should not be absorbed.
    app.handle_api(ApiResponse::TopTracks {
        period: TopPeriod::MediumTerm,
        offset: 0,
        full: false,
        generation: old_gen,
        result: Ok(crate::api::models::Page {
            items: vec![song("spotify:track:leaked")],
            ..Default::default()
        }),
    });
    assert_eq!(app.home.top_tracks.get(), None);
    assert_eq!(app.home.top_tracks_by_period[1].get(), None);
}

#[test]
fn failed_refresh_preserves_previously_cached_period_tracks() {
    let mut app = listener_app();
    app.load_home(false);
    let generation = app.home.generation;

    app.home.top_tracks_by_period[0] = Loadable::Loaded(vec![song("spotify:track:existing")]);
    app.home.top_tracks = Loadable::Loaded(vec![song("spotify:track:existing")]);

    // API returns RateLimited error for top tracks.
    app.handle_api(ApiResponse::TopTracks {
        period: TopPeriod::ShortTerm,
        offset: 0,
        full: false,
        generation,
        result: Err(crate::api::ApiError::RateLimited),
    });

    // The cached songs remain visible in both the active shelf and the period cache.
    assert_eq!(
        app.home.top_tracks.get(),
        Some(&vec![song("spotify:track:existing")])
    );
    assert_eq!(
        app.home.top_tracks_by_period[0].get(),
        Some(&vec![song("spotify:track:existing")])
    );
    assert!(app.home.refresh_failed);
}

#[test]
fn home_refresh_generation_stays_strictly_ahead_of_period_switch_generations() {
    let mut app = listener_app();
    app.load_home(false);
    let base_gen = app.home.generation;

    // Switch period to MediumTerm, which advances its per-period generation.
    app.set_top_period(TopPeriod::MediumTerm);
    let gen_med = app.home.top_tracks_generations[TopPeriod::MediumTerm.index()];
    assert!(gen_med > base_gen);

    // Next full Home refresh stays ahead of all per-period generations.
    app.load_home(true);
    let home_gen = app.home.generation;
    assert!(
        home_gen > gen_med,
        "home generation must exceed all previously issued per-period generations"
    );
    assert_eq!(
        app.home.top_tracks_generations[TopPeriod::MediumTerm.index()],
        home_gen
    );

    // A stale in-flight response from the earlier period switch has generation = gen_med.
    // Since home_gen > gen_med, the stale response is rejected by the generation check.
    app.handle_api(ApiResponse::TopTracks {
        period: TopPeriod::MediumTerm,
        offset: 0,
        full: false,
        generation: gen_med,
        result: Ok(crate::api::models::Page {
            items: vec![song("spotify:track:stale-med")],
            ..Default::default()
        }),
    });
    assert_ne!(
        app.home.top_tracks_by_period[TopPeriod::MediumTerm.index()].get(),
        Some(&vec![song("spotify:track:stale-med")]),
        "stale generation from earlier period switch must be dropped"
    );

    // The current Home refresh response arrives and is accepted.
    app.handle_api(ApiResponse::TopTracks {
        period: TopPeriod::MediumTerm,
        offset: 0,
        full: false,
        generation: home_gen,
        result: Ok(crate::api::models::Page {
            items: vec![song("spotify:track:fresh-home")],
            ..Default::default()
        }),
    });
    assert_eq!(
        app.home.top_tracks.get(),
        Some(&vec![song("spotify:track:fresh-home")])
    );
}

#[test]
fn cache_restoration_respects_user_period_choice_and_guards_empty_slots() {
    let mut app = listener_app();

    // 1. Snapshot has top_period = MediumTerm, but medium tracks slot is empty.
    // It must not leave the shelf empty when short term has cached tracks.
    let snapshot = HomeSnapshot {
        top_period: TopPeriod::MediumTerm,
        top_tracks: Some(vec![song("spotify:track:short-cached")]),
        top_tracks_medium: None,
        ..Default::default()
    };
    app.restore_home(snapshot);
    assert_eq!(app.home.top_period, TopPeriod::ShortTerm);
    assert_eq!(
        app.home.top_tracks.get(),
        Some(&vec![song("spotify:track:short-cached")])
    );

    // 2. User explicitly selects LongTerm before cache read finishes.
    let mut user_app = listener_app();
    user_app.set_top_period(TopPeriod::LongTerm);
    assert!(user_app.home.top_period_selected);

    let snapshot = HomeSnapshot {
        top_period: TopPeriod::ShortTerm,
        top_tracks: Some(vec![song("spotify:track:short-cached")]),
        top_tracks_long: Some(vec![song("spotify:track:long-cached")]),
        ..Default::default()
    };
    user_app.restore_home(snapshot);
    assert_eq!(
        user_app.home.top_period,
        TopPeriod::LongTerm,
        "user selection must not be overwritten by cached.top_period"
    );
    assert_eq!(
        user_app.home.top_tracks.get(),
        Some(&vec![song("spotify:track:long-cached")]),
        "shelf should populate from the selected period's cached tracks"
    );
}

#[test]
fn restore_home_while_top_songs_page_open_syncs_and_requests_full_list() {
    let mut app = connected_listener();
    // User opens TopSongs page (starts on default ShortTerm).
    app.open(Page::TopSongs);
    assert_eq!(app.home.top_period, TopPeriod::ShortTerm);
    app.backend.take_top_tracks_requests();

    // Account cache restore later adopts LongTerm which is not yet loaded.
    let snapshot = HomeSnapshot {
        top_period: TopPeriod::LongTerm,
        top_tracks_long: Some(vec![song("spotify:track:long-preview")]),
        ..Default::default()
    };
    app.restore_home(snapshot);
    assert_eq!(app.home.top_period, TopPeriod::LongTerm);
    assert!(app.home.top_songs_loading);

    let requests = app.backend.take_top_tracks_requests();
    assert!(
        requests
            .iter()
            .any(|(p, offset, full, _)| *p == TopPeriod::LongTerm && *offset == 0 && *full),
        "restored period must issue full-list request when TopSongs page is active"
    );
}

#[test]
fn switching_periods_away_and_back_during_home_refresh_reuses_inflight_request() {
    let mut app = connected_listener();
    app.load_home(false);
    let generation = app.home.generation;
    let initial_awaiting = app.home.awaiting;
    assert_eq!(app.home.top_period, TopPeriod::ShortTerm);
    assert!(app.home.top_tracks_by_period[0].is_loading());
    app.backend.take_top_tracks_requests();

    // Switch to MediumTerm, then switch back to ShortTerm while Home refresh is pending.
    app.set_top_period(TopPeriod::MediumTerm);
    app.set_top_period(TopPeriod::ShortTerm);

    // Switching back to ShortTerm must reuse the in-flight request rather than issuing a duplicate.
    let requests = app.backend.take_top_tracks_requests();
    let short_requests = requests
        .iter()
        .filter(|(p, _, full, _)| *p == TopPeriod::ShortTerm && !*full)
        .count();
    assert_eq!(short_requests, 0, "no duplicate request for ShortTerm");

    // The original Home response for ShortTerm arrives.
    app.handle_api(ApiResponse::TopTracks {
        period: TopPeriod::ShortTerm,
        offset: 0,
        full: false,
        generation,
        result: Ok(crate::api::models::Page {
            items: vec![song("spotify:track:short-top-1")],
            ..Default::default()
        }),
    });

    // home.awaiting must be decremented.
    assert_eq!(app.home.awaiting, initial_awaiting - 1);
    assert_eq!(
        app.home.top_tracks.get(),
        Some(&vec![song("spotify:track:short-top-1")])
    );
}

/// Opening Home after a refresh failed behind cached shelves reads it
/// again at once, rather than after ten minutes.
#[test]
fn opening_home_after_a_failed_refresh_reads_it_again() {
    let mut app = connected_listener();
    app.load_home(false);
    let generation = app.home.generation;
    app.handle_api(ApiResponse::TopArtists {
        generation,
        result: Err(crate::api::ApiError::RateLimited),
    });
    app.ensure_loaded(Page::Home);
    assert_ne!(app.home.generation, generation);
    let again = app.home.generation;
    app.ensure_loaded(Page::Home);
    assert_eq!(
        app.home.generation, again,
        "a fresh refresh is not repeated"
    );
}

/// A Home refresh that failed behind cached shelves is read again when
/// the network comes back, though every shelf shows rows.
#[test]
fn a_failed_home_refresh_behind_cached_shelves_is_read_again() {
    let mut app = connected_listener();
    app.load_home(false);
    let generation = app.home.generation;
    app.receive_account_caches("alice", 7, None, Some(cached_home()));
    app.handle_api(ApiResponse::TopArtists {
        generation,
        result: Err(crate::api::ApiError::Network("offline".into())),
    });
    assert!(
        app.home.top_artists.get().is_some(),
        "the cached shelf stays"
    );

    app.handle_backend_events(vec![Event::NetworkStatus(false)]);
    app.handle_backend_events(vec![Event::NetworkStatus(true)]);
    assert_ne!(app.home.generation, generation);
    assert!(!app.home.refresh_failed);
}

/// Podcasts Spotify answered for, even with none, are not replaced by a
/// cache that arrives late.
#[test]
fn a_late_cache_does_not_bring_back_answered_podcasts() {
    let mut app = connected_listener();
    app.load_home(false);
    app.handle_api(ApiResponse::HomeEpisodes {
        generation: app.home.generation,
        result: Ok(Vec::new()),
    });
    app.receive_account_caches("alice", 7, None, Some(cached_home()));
    assert!(app.home.podcasts.is_empty());
}

/// A session connecting reads its account's cache once `Me` names the
/// account, the same one again or another, and only then: a read asked
/// for the account before it would only be thrown away.
#[test]
fn connecting_reads_the_cache_once_for_the_account_me_names() {
    for (account, why) in [("alice", "the same account"), ("bob", "another account")] {
        let mut app = connected_listener();
        app.handle_auth(AuthStatus::Connected {
            username: account.into(),
        });
        assert_eq!(app.account_caches_generation, 7, "{why}: read before Me");
        app.handle_api(ApiResponse::Me(Ok(User {
            id: account.into(),
            ..Default::default()
        })));
        let generation = app.account_caches_generation;
        assert_ne!(generation, 7, "{why}: not read");
        app.handle_api(ApiResponse::Me(Ok(User {
            id: account.into(),
            ..Default::default()
        })));
        assert_eq!(
            app.account_caches_generation, generation,
            "{why}: read again on the next Me"
        );
        app.receive_account_caches(account, generation, cached_playlists(&["x"]), None);
        assert_eq!(listed_playlists(&app), playlist_ids(&["x"]), "{why}");
    }
}

/// Signing out forgets Home, but not which refresh came last: an answer
/// the old account asked for does not fill the next account's Home.
#[test]
fn a_home_answer_asked_for_before_sign_out_is_not_taken() {
    let mut app = listener_app();
    app.load_home(false);
    let old = app.home.generation;
    app.reset_data();
    app.load_home(false);
    assert_ne!(app.home.generation, old);
    app.handle_api(ApiResponse::TopArtists {
        generation: old,
        result: Ok(vec![Artist::default()]),
    });
    assert!(app.home.top_artists.is_loading());
}

/// Signing out removes the account's caches from disk; a read of them
/// that answers after it shows nothing.
#[test]
fn account_caches_read_before_sign_out_show_nothing_after_it() {
    let mut app = listener_app();
    app.handle_auth(AuthStatus::SignedOut);
    app.receive_account_caches("alice", 7, cached_playlists(&["a"]), Some(cached_home()));
    assert!(app.library.playlists.get().is_none());
    assert!(app.home.recently_played.get().is_none());
    assert!(app.home.made_for_you.get().is_none());
}

/// Rule: the Recents tab is a history, so the same song played twice
/// is two rows. Collapsing repeats would lose what the list is for.
#[test]
fn recents_keep_a_song_played_twice() {
    let mut app = test_app("recents-repeat");
    let page = history(
        vec![
            play("spotify:track:a", "2026-09-01T10:00:00Z"),
            play("spotify:track:a", "2026-09-01T09:00:00Z"),
            play("spotify:track:b", "2026-09-01T08:00:00Z"),
        ],
        Some("cursor-1"),
    );
    app.absorb_recents(page, 3);
    assert_eq!(app.recents.items.len(), 3, "both plays of a are kept");
}

/// Duplicate play records across page boundaries are removed.
#[test]
fn recents_drop_a_play_that_arrives_twice() {
    let mut app = test_app("recents-dedup");
    app.absorb_recents(
        history(
            vec![
                play("spotify:track:a", "2026-09-01T10:00:00Z"),
                play("spotify:track:b", "2026-09-01T09:00:00Z"),
            ],
            Some("cursor-1"),
        ),
        2,
    );
    app.absorb_recents(
        history(
            vec![
                play("spotify:track:b", "2026-09-01T09:00:00Z"),
                play("spotify:track:c", "2026-09-01T08:00:00Z"),
            ],
            Some("cursor-2"),
        ),
        2,
    );
    let uris: Vec<&str> = app
        .recents
        .items
        .iter()
        .map(|play| play.track.uri.as_str())
        .collect();
    assert_eq!(
        uris,
        vec!["spotify:track:a", "spotify:track:b", "spotify:track:c"]
    );
}

/// A short page ends history pagination, even with a cursor.
#[test]
fn a_short_page_ends_the_recents_list() {
    let mut app = test_app("recents-short");
    app.absorb_recents(
        history(
            vec![play("spotify:track:a", "2026-09-01T10:00:00Z")],
            Some("more"),
        ),
        50,
    );
    assert!(
        app.recents.complete,
        "a page of one against fifty is the end"
    );
    assert!(
        app.recents.after.is_none(),
        "and there is nothing to ask for"
    );
}

/// A full page with a cursor allows another history request.
#[test]
fn a_full_page_leaves_the_recents_list_open() {
    let mut app = test_app("recents-full");
    app.absorb_recents(
        history(
            vec![
                play("spotify:track:a", "2026-09-01T10:00:00Z"),
                play("spotify:track:b", "2026-09-01T09:00:00Z"),
            ],
            Some("cursor-1"),
        ),
        2,
    );
    assert!(!app.recents.complete);
    assert_eq!(app.recents.after.as_deref(), Some("cursor-1"));
}

/// The sidebar's Recently played order is newest first. Paging back
/// through Recent reaches plays older than every context already in
/// that order, so they go after it rather than ahead of it, and a
/// context played more recently keeps its place.
#[test]
fn older_history_pages_do_not_jump_ahead_in_the_sidebar_order() {
    let ctx = egui::Context::default();
    let mut app = test_app("recents-older-contexts");
    let from = |uri: &str, context: &str, at: &str| crate::api::models::PlayHistory {
        context: Some(crate::api::models::Context {
            uri: context.to_string(),
            kind: "playlist".into(),
        }),
        ..play(uri, at)
    };
    let answer = |app: &mut App, page| {
        app.handle_api(ApiResponse::RecentlyPlayed {
            who: RecentsFor::Panel,
            generation: app.recents_generation.current(),
            limit: 2,
            result: Ok(page),
        });
    };
    app.apply(Action::ReloadRecents, &ctx);
    answer(
        &mut app,
        history(
            vec![
                from(
                    "spotify:track:a",
                    "spotify:playlist:p1",
                    "2026-09-01T10:00:00Z",
                ),
                from(
                    "spotify:track:b",
                    "spotify:playlist:p2",
                    "2026-09-01T09:00:00Z",
                ),
            ],
            Some("cursor-1"),
        ),
    );
    assert_eq!(
        app.recent_contexts,
        ["spotify:playlist:p1", "spotify:playlist:p2"]
    );
    app.apply(Action::LoadMoreRecents, &ctx);
    app.note_recent_context("spotify:album:just-played");
    answer(
        &mut app,
        history(
            vec![
                from(
                    "spotify:track:c",
                    "spotify:playlist:p3",
                    "2026-09-01T08:00:00Z",
                ),
                from(
                    "spotify:track:d",
                    "spotify:artist:x",
                    "2026-09-01T07:30:00Z",
                ),
                from(
                    "spotify:track:e",
                    "spotify:playlist:p2",
                    "2026-09-01T07:00:00Z",
                ),
            ],
            Some("cursor-2"),
        ),
    );
    assert_eq!(app.recents.items.len(), 5, "the older page was taken");
    assert_eq!(
        app.recent_contexts,
        [
            "spotify:album:just-played",
            "spotify:playlist:p1",
            "spotify:playlist:p2",
            "spotify:playlist:p3"
        ],
        "older plays follow the newer ones"
    );

    // A full order has no room left for plays older than all of it.
    app.recent_contexts = (0..RECENT_CONTEXTS_KEPT)
        .map(|index| format!("spotify:playlist:full{index}"))
        .collect();
    let full = app.recent_contexts.clone();
    app.apply(Action::LoadMoreRecents, &ctx);
    answer(
        &mut app,
        history(
            vec![from(
                "spotify:track:f",
                "spotify:playlist:p4",
                "2026-09-01T06:00:00Z",
            )],
            Some("cursor-3"),
        ),
    );
    assert_eq!(app.recents.items.len(), 6, "the oldest page was taken");
    assert_eq!(app.recent_contexts, full);
    app.apply(Action::ReloadRecents, &ctx);
    answer(
        &mut app,
        history(
            vec![from(
                "spotify:track:g",
                "spotify:playlist:p4",
                "2026-09-01T11:00:00Z",
            )],
            None,
        ),
    );
    assert_eq!(app.recent_contexts[0], "spotify:playlist:p4");
    assert_eq!(app.recent_contexts.len(), RECENT_CONTEXTS_KEPT);
}

/// Saving to or removing from the library resets that shelf so it is
/// read again from the top. A page asked for before the reset belongs
/// to the old list: taking it starts the shelf part way through and
/// marks its rows saved again, even one that was just removed.
#[test]
fn a_page_asked_for_before_a_shelf_reset_is_not_taken() {
    use crate::api::models::{
        Artist, CursorPage, Cursors, Page as ApiPage, SavedAlbum, SavedEpisode, SavedShow,
    };
    fn page<T>(items: Vec<T>, offset: u32) -> ApiPage<T> {
        let end = offset + items.len() as u32;
        ApiPage {
            items,
            total: 3,
            limit: 2,
            offset,
            next: (end < 3).then(|| "more".to_string()),
        }
    }
    let ctx = egui::Context::default();
    let mut app = test_app("library-late-pages");
    let changed = |app: &mut App, uri: &str, saved: bool| {
        app.handle_api(ApiResponse::SavedChanged {
            uris: vec![uri.to_string()],
            saved,
            result: Ok(()),
        });
    };

    // Followed artists continue from a cursor.
    let artists = |names: &[&str], after: Option<&str>| CursorPage {
        items: names
            .iter()
            .map(|name| Artist {
                uri: format!("spotify:artist:{name}"),
                ..Artist::default()
            })
            .collect(),
        cursors: Some(Cursors {
            after: after.map(str::to_string),
            before: None,
        }),
        ..CursorPage::default()
    };
    app.apply(Action::LoadMore(Page::Artists), &ctx);
    app.handle_api(ApiResponse::FollowedArtists {
        after: None,
        result: Ok(artists(&["a", "b"], Some("page-2"))),
    });
    app.apply(Action::LoadMore(Page::Artists), &ctx);
    changed(&mut app, "spotify:artist:new", true);
    app.apply(Action::LoadMore(Page::Artists), &ctx);
    app.handle_api(ApiResponse::FollowedArtists {
        after: Some("page-2".into()),
        result: Ok(artists(&["c"], None)),
    });
    assert!(
        app.library.artists.items.is_empty() && app.library.artists.loading,
        "the reset shelf waits for its own first page"
    );
    app.handle_api(ApiResponse::FollowedArtists {
        after: None,
        result: Ok(artists(&["new", "a"], Some("page-2"))),
    });
    let followed: Vec<&str> = app
        .library
        .artists
        .items
        .iter()
        .map(|artist| artist.uri.as_str())
        .collect();
    assert_eq!(followed, ["spotify:artist:new", "spotify:artist:a"]);
    assert_eq!(app.library.artists.after.as_deref(), Some("page-2"));

    // Albums, podcasts and episodes continue from an offset.
    let album = |id: &str| SavedAlbum {
        album: web_album(&format!("spotify:album:{id}"), "album", Some("album")),
        ..SavedAlbum::default()
    };
    app.apply(Action::LoadMore(Page::Albums), &ctx);
    app.handle_api(ApiResponse::SavedAlbums {
        offset: 0,
        result: Ok(page(vec![album("a"), album("b")], 0)),
    });
    app.apply(Action::LoadMore(Page::Albums), &ctx);
    changed(&mut app, "spotify:album:c", false);
    app.handle_api(ApiResponse::SavedAlbums {
        offset: 2,
        result: Ok(page(vec![album("c")], 2)),
    });
    assert!(app.library.albums.items.is_empty());
    assert!(
        !app.library.albums.loaded_once,
        "the shelf still starts from the top"
    );
    assert_eq!(
        app.is_saved("spotify:album:c"),
        Some(false),
        "a removed album stays removed"
    );

    let show = |id: &str| SavedShow {
        show: crate::api::models::Show {
            uri: format!("spotify:show:{id}"),
            ..Default::default()
        },
        ..SavedShow::default()
    };
    app.apply(Action::LoadMore(Page::Podcasts), &ctx);
    app.handle_api(ApiResponse::SavedShows {
        offset: 0,
        result: Ok(page(vec![show("a"), show("b")], 0)),
    });
    app.apply(Action::LoadMore(Page::Podcasts), &ctx);
    changed(&mut app, "spotify:show:new", true);
    app.handle_api(ApiResponse::SavedShows {
        offset: 2,
        result: Ok(page(vec![show("c")], 2)),
    });
    assert!(app.library.shows.items.is_empty() && !app.library.shows.loaded_once);

    let episode = |id: &str| SavedEpisode {
        episode: crate::api::models::Episode {
            uri: format!("spotify:episode:{id}"),
            ..Default::default()
        },
        ..SavedEpisode::default()
    };
    app.apply(Action::LoadMore(Page::Episodes), &ctx);
    app.handle_api(ApiResponse::SavedEpisodes {
        offset: 0,
        result: Ok(page(vec![episode("a"), episode("b")], 0)),
    });
    app.apply(Action::LoadMore(Page::Episodes), &ctx);
    changed(&mut app, "spotify:episode:new", true);
    app.handle_api(ApiResponse::SavedEpisodes {
        offset: 2,
        result: Ok(page(vec![episode("c")], 2)),
    });
    assert!(app.library.episodes.items.is_empty() && !app.library.episodes.loaded_once);
    app.backend.shutdown();
    let _ = std::fs::remove_dir_all(app.dirs.config.parent().unwrap());
}

/// Home's podcast shelf reads a bounded number of saved shows once per
/// Home refresh, skips known audiobooks, and keeps what it shows until
/// the current refresh answers.
#[test]
fn home_reads_a_few_saved_podcasts_once_per_refresh() {
    use crate::api::models::{Episode, Page as ApiPage, SavedShow};
    let mut app = test_app("home-podcasts");
    let show = |index: usize| Show {
        id: format!("s{index}"),
        uri: format!("spotify:show:s{index}"),
        ..Show::default()
    };
    app.load_home(false);
    assert!(app.library.shows.loading, "Home asks for the saved shows");
    assert!(app.backend.take_home_episode_requests().is_empty());

    app.audiobook_shows.insert("spotify:show:s1".into());
    app.handle_api(ApiResponse::SavedShows {
        offset: 0,
        result: Ok(ApiPage {
            items: (0..12)
                .map(|index| SavedShow {
                    show: show(index),
                    ..SavedShow::default()
                })
                .collect(),
            total: 12,
            limit: 50,
            offset: 0,
            next: None,
        }),
    });
    let generation = app.home.generation;
    let expected: Vec<String> = [0, 2, 3, 4, 5, 6, 7, 8]
        .iter()
        .map(|index| format!("s{index}"))
        .collect();
    assert_eq!(
        app.backend.take_home_episode_requests(),
        vec![(expected, generation)]
    );

    // Visiting Home again soon, or another first page of the shows,
    // asks for nothing more.
    app.load_home(false);
    app.library.shows.next_offset = Some(0);
    app.handle_api(ApiResponse::SavedShows {
        offset: 0,
        result: Ok(ApiPage {
            items: vec![SavedShow {
                show: show(0),
                ..SavedShow::default()
            }],
            total: 1,
            limit: 50,
            offset: 0,
            next: None,
        }),
    });
    assert!(app.backend.take_home_episode_requests().is_empty());

    let episodes = |show_index: usize| {
        vec![(
            show(show_index),
            vec![Episode {
                uri: format!("spotify:episode:e{show_index}"),
                ..Episode::default()
            }],
        )]
    };
    app.handle_api(ApiResponse::HomeEpisodes {
        generation,
        result: Ok(episodes(0)),
    });
    assert_eq!(app.home.podcasts, episodes(0));

    app.load_home(true);
    assert_eq!(app.backend.take_home_episode_requests().len(), 1);
    app.handle_api(ApiResponse::HomeEpisodes {
        generation,
        result: Ok(episodes(2)),
    });
    assert_eq!(app.home.podcasts, episodes(0), "an older answer is ignored");
    app.handle_api(ApiResponse::HomeEpisodes {
        generation: app.home.generation,
        result: Err(crate::api::ApiError::RateLimited),
    });
    assert_eq!(app.home.podcasts, episodes(0), "a failure keeps the shelf");
    app.backend.shutdown();
    let _ = std::fs::remove_dir_all(app.dirs.config.parent().unwrap());
}

/// A saved song radio is named after its song; any other queue is
/// named after the day.
#[test]
fn a_saved_radio_is_named_after_its_song() {
    let mut app = headless_app();
    app.track_cache.insert(
        "xyz".into(),
        crate::api::models::Track {
            id: Some("xyz".into()),
            uri: "spotify:track:xyz".into(),
            name: "Wish You Were Here".into(),
            ..Default::default()
        },
    );
    app.holds.assumed_context.set(AssumedContext {
        uri: "spotify:station:track:xyz".into(),
        shuffle: None,
    });
    assert_eq!(app.queue_playlist_name(), "Wish You Were Here Radio");
    app.holds.assumed_context.clear();
    assert!(app.queue_playlist_name().starts_with("Queue "));
}

fn radio_song(id: &str, artist: &str) -> Track {
    Track {
        id: Some(id.into()),
        uri: format!("spotify:track:{id}"),
        name: format!("Song {id}"),
        duration_ms: 200_000,
        artists: vec![crate::api::models::ArtistRef {
            name: artist.into(),
            ..Default::default()
        }],
        ..Default::default()
    }
}

/// Songs in the order the station resolver hands them to the page after
/// its seed-first normalization, through the production helper.
fn normalized_radio_songs(station: &str, raw: &[&str]) -> Vec<Track> {
    crate::session_reads::seed_first(
        station,
        raw.iter()
            .map(|uri| librespot_core::SpotifyUri::from_uri(uri).unwrap())
            .collect(),
    )
    .iter()
    .map(|uri| {
        let uri = uri.to_uri();
        radio_song(crate::util::uri_id(&uri).expect("a song URI"), "Artist")
    })
    .collect()
}

fn draw_radio(
    ctx: &egui::Context,
    app: &mut App,
    seed: &str,
    events: Vec<egui::Event>,
) -> egui::accesskit::TreeUpdate {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1240.0, 800.0),
            )),
            events,
            ..Default::default()
        },
        |ui| crate::ui::radio::radio(app, ui, seed),
    );
    output.textures_delta.clear();
    app.apply_actions(ctx);
    output.platform_output.accesskit_update.unwrap()
}

fn click_labelled(
    ctx: &egui::Context,
    app: &mut App,
    seed: &str,
    label: &str,
) -> egui::accesskit::TreeUpdate {
    use egui::accesskit::{Action as AccessibleAction, ActionRequest, TreeId};
    let tree = draw_radio(ctx, app, seed, Vec::new());
    let id = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(label))
        .unwrap_or_else(|| panic!("a {label} control"))
        .0;
    draw_radio(
        ctx,
        app,
        seed,
        vec![egui::Event::AccessKitActionRequest(ActionRequest {
            target_tree: TreeId::ROOT,
            target_node: id,
            action: AccessibleAction::Click,
            data: None,
        })],
    )
}

/// #369: Go to song radio opens the radio's page, as in Spotify's app,
/// and plays nothing until asked.
#[test]
fn song_radio_opens_its_page_without_playing() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "test".into(),
    };
    app.apply(Action::Open(Page::Radio("spotify:track:xyz".into())), &ctx);
    assert_eq!(app.page(), &Page::Radio("spotify:track:xyz".into()));
    assert!(matches!(
        app.radio_pages["spotify:track:xyz"].songs,
        Loadable::Loading
    ));
    assert!(app.queued_play.is_none());
    assert!(app.holds.playing.peek().is_none());
    assert!(!app.show_queue_panel);
    assert_eq!(
        Page::decode(&Page::Radio("spotify:playlist:pl9".into()).encode()),
        Some(Page::Radio("spotify:playlist:pl9".into()))
    );
    assert_eq!(Page::decode("radio:spotify:show:abc"), None);
}

/// Spotify mixes a station afresh each time it is asked, so the page's
/// Play plays the songs on screen, shuffled or not, as the radio.
#[test]
fn a_radio_plays_the_songs_it_shows() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::theme::install(&ctx);
    let seed = "spotify:playlist:pl9";
    for shuffle in [false, true] {
        let mut app = headless_app();
        app.auth = AuthStatus::Connected {
            username: "test".into(),
        };
        app.backend.set_offline(true);
        app.shuffle_wanted = shuffle;
        app.apply(Action::Open(Page::Radio(seed.into())), &ctx);
        let generation = app.radio_pages[seed].generation;
        let songs = vec![radio_song("a", "Björk"), radio_song("b", "Arca")];
        app.receive_radio(seed, generation, Ok(songs));
        click_labelled(&ctx, &mut app, seed, "Play");
        assert_eq!(
            app.queued_play.as_ref().expect("a play request").uris,
            vec!["spotify:track:a".to_string(), "spotify:track:b".into()],
            "shuffle {shuffle}: the shown songs play"
        );
        assert_eq!(
            app.playing_context_uri().as_deref(),
            Some("spotify:station:playlist:pl9"),
            "the queue names the radio"
        );
        app.backend.shutdown();
    }
}

const RADIO_SEED_ID: &str = "3JA9Jsuxr4xgHXEawAdCp4";
const RADIO_OTHER: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";
const RADIO_THIRD: &str = "spotify:track:7GhIk7Il098yCjg4BQjzvb";

/// Opens a song radio with the resolver's normalized songs, in a fresh
/// app whose song cache starts empty.
fn normalized_song_radio(ctx: &egui::Context) -> (App, String, Vec<String>) {
    let seed = format!("spotify:track:{RADIO_SEED_ID}");
    let station = format!("spotify:station:track:{RADIO_SEED_ID}");
    let expected = vec![seed.clone(), RADIO_OTHER.into(), RADIO_THIRD.into()];
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "test".into(),
    };
    app.backend.set_offline(true);
    app.shuffle_wanted = false;
    app.apply(Action::Open(Page::Radio(seed.clone())), ctx);
    let generation = app.radio_pages[seed.as_str()].generation;
    let songs = normalized_radio_songs(&station, &[RADIO_OTHER, seed.as_str(), RADIO_THIRD]);
    assert_eq!(
        songs
            .iter()
            .map(|song| song.uri.as_str())
            .collect::<Vec<_>>(),
        expected
    );
    app.receive_radio(&seed, generation, Ok(songs));
    (app, seed, expected)
}

/// The normalized resolver list reaches the table and the header Play
/// button in the same order, with a seed that was not already cached.
#[test]
fn a_normalized_song_radio_starts_its_table_and_play_with_the_seed() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::theme::install(&ctx);
    let (mut app, seed, expected) = normalized_song_radio(&ctx);
    assert!(
        app.track_cache.contains_key(RADIO_SEED_ID),
        "the seed came from the resolved list"
    );
    draw_radio(&ctx, &mut app, &seed, Vec::new());
    let displayed: Vec<String> = app.table_rows[&Page::Radio(seed.clone())]
        .items
        .iter()
        .map(|(item, _, _)| item.uri().to_string())
        .collect();
    assert_eq!(displayed, expected);

    click_labelled(&ctx, &mut app, &seed, "Play");
    assert_eq!(
        app.queued_play.as_ref().expect("a play request").uris,
        expected,
        "the header Play uses the displayed order"
    );
    app.backend.shutdown();
}

/// Refresh asks the same resolver again, so the new mix still starts
/// with the seed and follows its new order.
#[test]
fn a_refreshed_song_radio_still_starts_with_its_seed() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::theme::install(&ctx);
    let (mut app, seed, _) = normalized_song_radio(&ctx);
    app.apply(Action::Reload(Page::Radio(seed.clone())), &ctx);
    let generation = app.radio_pages[seed.as_str()].generation;
    let station = format!("spotify:station:track:{RADIO_SEED_ID}");
    let songs = normalized_radio_songs(&station, &[RADIO_THIRD, RADIO_OTHER, seed.as_str()]);
    app.receive_radio(&seed, generation, Ok(songs));
    draw_radio(&ctx, &mut app, &seed, Vec::new());
    let displayed: Vec<String> = app.table_rows[&Page::Radio(seed.clone())]
        .items
        .iter()
        .map(|(item, _, _)| item.uri().to_string())
        .collect();
    assert_eq!(displayed, [seed, RADIO_THIRD.into(), RADIO_OTHER.into()]);
    app.backend.shutdown();
}

/// A later row plays from its place in the normalized list, and Save as
/// playlist exports that same list.
#[test]
fn a_normalized_song_radio_plays_and_saves_the_seed_first_list() {
    use egui::accesskit::{Action as AccessibleAction, ActionRequest, TreeId};

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::theme::install(&ctx);
    let (mut app, seed, expected) = normalized_song_radio(&ctx);

    let tree = draw_radio(&ctx, &mut app, &seed, Vec::new());
    let other_id = crate::util::uri_id(RADIO_OTHER).expect("a song id");
    let label = format!("Play Song {other_id}, Artist");
    let target = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(label.as_str()))
        .expect("the second song's row")
        .0;
    draw_radio(
        &ctx,
        &mut app,
        &seed,
        vec![egui::Event::AccessKitActionRequest(ActionRequest {
            target_tree: TreeId::ROOT,
            target_node: target,
            action: AccessibleAction::Click,
            data: None,
        })],
    );
    let request = app.queued_play.as_ref().expect("a row play request");
    assert_eq!(request.uris, expected);
    assert_eq!(request.offset_position, Some(1), "the second row");
    assert_eq!(
        app.playing_context_uri().as_deref(),
        Some("spotify:station:track:3JA9Jsuxr4xgHXEawAdCp4"),
        "the queue still names the radio"
    );

    let (mut app, seed, expected) = normalized_song_radio(&ctx);
    click_labelled(&ctx, &mut app, &seed, "Save as playlist");
    match &app.dialog {
        Some(Dialog::CreatePlaylist {
            name,
            public: false,
            add_uris,
        }) => {
            assert_eq!(name, "Song 3JA9Jsuxr4xgHXEawAdCp4 Radio");
            assert_eq!(add_uris, &expected);
        }
        other => panic!("no playlist dialog naming the shown songs: {other:?}"),
    }
    app.backend.shutdown();
}

/// An answer for an earlier request does not replace the page, a
/// failure can be retried, and Refresh asks for a new mix.
#[test]
fn a_radio_takes_only_its_latest_answer() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "test".into(),
    };
    let seed = "spotify:album:alb1";
    app.apply(Action::Open(Page::Radio(seed.into())), &ctx);
    let first = app.radio_pages[seed].generation;
    app.receive_radio(
        seed,
        first,
        Err("Couldn't load this radio. Try again.".into()),
    );
    assert!(matches!(app.radio_pages[seed].songs, Loadable::Failed(_)));
    app.apply(Action::Reload(Page::Radio(seed.into())), &ctx);
    let second = app.radio_pages[seed].generation;
    assert_ne!(first, second);
    app.receive_radio(seed, first, Ok(vec![radio_song("old", "Old")]));
    assert!(matches!(app.radio_pages[seed].songs, Loadable::Loading));
    app.receive_radio(seed, second, Ok(vec![radio_song("new", "New")]));
    let songs = app.radio_pages[seed].songs.get().expect("the latest mix");
    assert_eq!(songs[0].uri, "spotify:track:new");
    assert!(app.track_cache.contains_key("new"));
}

/// Refresh keeps the mix on screen until the new one arrives, shows the
/// new songs once it does, and keeps the old ones if it fails.
#[test]
fn refreshing_a_radio_keeps_its_songs_until_the_new_mix_arrives() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::theme::install(&ctx);
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "test".into(),
    };
    let seed = "spotify:artist:art1";
    app.apply(Action::Open(Page::Radio(seed.into())), &ctx);
    let generation = app.radio_pages[seed].generation;
    app.receive_radio(seed, generation, Ok(vec![radio_song("old", "Old")]));
    let rows = |app: &mut App| {
        draw_radio(&ctx, app, seed, Vec::new());
        app.table_rows[&Page::Radio(seed.into())].items[0]
            .0
            .uri()
            .to_string()
    };
    assert_eq!(rows(&mut app), "spotify:track:old");

    app.apply(Action::Reload(Page::Radio(seed.into())), &ctx);
    assert!(app.radio_pages[seed].refreshing);
    assert_eq!(rows(&mut app), "spotify:track:old", "the old mix stays");
    let asked = app.radio_pages[seed].generation;
    app.receive_radio(seed, asked, Ok(vec![radio_song("new", "New")]));
    assert!(!app.radio_pages[seed].refreshing);
    assert_eq!(
        rows(&mut app),
        "spotify:track:new",
        "the table shows the new mix"
    );

    app.apply(Action::Reload(Page::Radio(seed.into())), &ctx);
    let asked = app.radio_pages[seed].generation;
    app.receive_radio(
        seed,
        asked,
        Err("Couldn't load this radio. Try again.".into()),
    );
    assert_eq!(
        rows(&mut app),
        "spotify:track:new",
        "a failed refresh keeps the songs"
    );
    app.backend.shutdown();
}

/// Refresh on a podcast keeps its episodes on screen, asks Spotify
/// again instead of reusing the loaded page, puts the new episodes in
/// place of the old ones, and keeps the podcast if the refresh fails.
#[test]
fn refreshing_a_podcast_replaces_its_episodes_in_place() {
    use crate::api::models::{Episode, Page as ApiPage, Show};
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "test".into(),
    };
    let episodes = |ids: &[&str]| ApiPage {
        items: ids
            .iter()
            .map(|id| Episode {
                id: (*id).into(),
                uri: format!("spotify:episode:{id}"),
                ..Episode::default()
            })
            .collect(),
        total: ids.len() as u32,
        limit: 50,
        offset: 0,
        next: None,
    };
    let show = |ids: &[&str]| Show {
        id: "sh1".into(),
        uri: "spotify:show:sh1".into(),
        name: "Rework".into(),
        episodes: Some(episodes(ids)),
        ..Show::default()
    };
    let shown = |app: &App| {
        app.show_pages["sh1"]
            .episodes
            .items
            .iter()
            .map(|episode| episode.id.clone())
            .collect::<Vec<_>>()
    };
    app.apply(Action::Open(Page::Show("sh1".into())), &ctx);
    app.handle_api(ApiResponse::Show {
        id: "sh1".into(),
        result: Ok(show(&["old"])),
    });
    assert_eq!(shown(&app), ["old"]);

    app.apply(Action::Reload(Page::Show("sh1".into())), &ctx);
    let page = &app.show_pages["sh1"];
    assert!(page.episodes.loading, "the menu item reads Refreshing…");
    assert!(
        matches!(page.show, Loadable::Loaded(_)),
        "the podcast stays"
    );
    assert_eq!(shown(&app), ["old"], "the episodes stay while it loads");

    app.handle_api(ApiResponse::Show {
        id: "sh1".into(),
        result: Ok(show(&["new", "old"])),
    });
    assert_eq!(shown(&app), ["new", "old"], "the new episode appears");
    assert!(!app.show_pages["sh1"].episodes.loading);

    app.apply(Action::Reload(Page::Show("sh1".into())), &ctx);
    app.handle_api(ApiResponse::Show {
        id: "sh1".into(),
        result: Err(crate::api::client::ApiError::Network("offline".into())),
    });
    let page = &app.show_pages["sh1"];
    assert!(
        matches!(page.show, Loadable::Loaded(_)),
        "a failure keeps it"
    );
    assert_eq!(shown(&app), ["new", "old"]);
    assert!(page.episodes.error.is_some(), "and offers Retry");
    app.backend.shutdown();
}

/// Save as playlist keeps the mix on screen, in order, under the
/// radio's name.
#[test]
fn saving_a_radio_makes_a_playlist_of_its_songs() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::theme::install(&ctx);
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "test".into(),
    };
    app.backend.set_offline(true);
    let seed = "spotify:track:xyz";
    app.track_cache.insert("xyz".into(), {
        let mut seed_song = radio_song("xyz", "Pink Floyd");
        seed_song.name = "Wish You Were Here".into();
        seed_song
    });
    app.apply(Action::Open(Page::Radio(seed.into())), &ctx);
    let generation = app.radio_pages[seed].generation;
    app.receive_radio(
        seed,
        generation,
        Ok(vec![radio_song("b", "Camel"), radio_song("a", "Yes")]),
    );
    let tree = draw_radio(&ctx, &mut app, seed, Vec::new());
    assert_eq!(
        app.radio_name(seed).as_deref(),
        Some("Wish You Were Here Radio"),
        "the page is named after its song"
    );
    let id = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Save as playlist"))
        .expect("a Save as playlist button")
        .0;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1240.0, 800.0),
            )),
            events: vec![egui::Event::AccessKitActionRequest(
                egui::accesskit::ActionRequest {
                    target_tree: egui::accesskit::TreeId::ROOT,
                    target_node: id,
                    action: egui::accesskit::Action::Click,
                    data: None,
                },
            )],
            ..Default::default()
        },
        |ui| crate::ui::radio::radio(&mut app, ui, seed),
    );
    output.textures_delta.clear();
    let saved = std::mem::take(&mut app.actions);
    assert!(matches!(saved.as_slice(), [Action::SaveRadio(uri)] if uri == seed));
    app.apply(Action::SaveRadio(seed.into()), &ctx);
    assert!(
        app.actions.iter().any(|action| matches!(
            action,
            Action::CreatePlaylist { name, public: false, add_uris }
                if name == "Wish You Were Here Radio"
                    && add_uris == &["spotify:track:b".to_string(), "spotify:track:a".into()]
        )),
        "{:?}",
        app.actions
    );
    app.backend.shutdown();
}

/// A row in the Recent tab plays its own song. Each row plays a list
/// holding only that song, but it hands over its place in the whole
/// tab, which is past the end of that list for every row but the top.
#[test]
fn a_recent_row_plays_its_own_song() {
    use crate::api::models::{ArtistRef, PlayHistory, Track};
    use egui::accesskit::{Action as AccessibleAction, ActionRequest, Role, TreeId};

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = headless_app();
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    app.remote = None;
    app.selected_device = None;
    app.local.connected = false;
    app.shuffle_wanted = false;
    assert!(matches!(app.target(), Target::Local));
    app.recents.items = ["newest", "middle", "oldest"]
        .iter()
        .enumerate()
        .map(|(index, id)| PlayHistory {
            track: Track {
                id: Some((*id).into()),
                uri: format!("spotify:track:{id}"),
                name: format!("Recent {id}"),
                artists: vec![ArtistRef {
                    name: "Recent Artist".into(),
                    ..Default::default()
                }],
                duration_ms: 200_000,
                ..Default::default()
            },
            played_at: Some(format!("2026-09-01T1{}:00:00Z", 5 - index)),
            context: None,
        })
        .collect();
    app.recents.loaded_once = true;
    app.recents.complete = true;
    app.rebuild_recents();
    app.queue_tab = QueueTab::Recents;
    app.show_queue_panel = true;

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
            |ui| crate::ui::queue::side_panel(&mut app, ui),
        );
        output.textures_delta.clear();
        app.apply_actions(&ctx);
        output.platform_output.accesskit_update.unwrap()
    };
    draw(Vec::new());
    let tree = draw(Vec::new());
    let row = tree
        .nodes
        .iter()
        .find(|(_, node)| {
            node.role() == Role::Button && node.label() == Some("Play Recent middle, Recent Artist")
        })
        .expect("the second row of the Recent tab")
        .0;
    draw(vec![egui::Event::AccessKitActionRequest(ActionRequest {
        target_tree: TreeId::ROOT,
        target_node: row,
        action: AccessibleAction::Click,
        data: None,
    })]);

    let request = app
        .queued_play
        .as_ref()
        .expect("waiting for the local engine");
    assert_eq!(request.uris, ["spotify:track:middle"]);
    assert_eq!(
        request.offset_position,
        Some(0),
        "the song's place in the list it plays from"
    );
    assert_eq!(
        app.holds.intent.peek().map(|intent| intent.uri.as_str()),
        Some("spotify:track:middle"),
        "the chosen song is the one shown as starting"
    );

    // A row whose place holds its own song keeps that place, even when
    // the song is in the list earlier as well.
    app.apply(
        Action::PlayFromRow {
            context: RowContext::Uris(
                vec![
                    "spotify:track:middle".to_string(),
                    "spotify:track:newest".to_string(),
                    "spotify:track:middle".to_string(),
                ]
                .into(),
            ),
            uri: "spotify:track:middle".into(),
            index: 2,
        },
        &ctx,
    );
    assert_eq!(
        app.queued_play
            .as_ref()
            .and_then(|request| request.offset_position),
        Some(2),
        "the second copy of a repeated song plays from its own place"
    );
    // The same row sends a valid one-song request to a Connect device,
    // with either shuffle setting, while its optimistic title stays visible.
    app.selected_device = Some("speaker".into());
    for shuffle in [false, true] {
        app.shuffle_wanted = shuffle;
        app.apply(
            Action::PlayFromRow {
                context: RowContext::Uris(vec!["spotify:track:middle".into()].into()),
                uri: "spotify:track:middle".into(),
                index: 73,
            },
            &ctx,
        );
        let requests = app.backend.take_remote_play_requests();
        assert_eq!(requests.len(), 1);
        let (device, play) = match &requests[0] {
            ApiRequest::Remote {
                action: RemoteAction::Play(Some(play)),
                device_id,
            } if !shuffle => (device_id, play),
            ApiRequest::ShufflePlay { device_id, play } if shuffle => (device_id, play),
            other => panic!("unexpected playback request: {other:?}"),
        };
        assert_eq!(device.as_deref(), Some("speaker"));
        assert_eq!(play.uris, ["spotify:track:middle"]);
        assert_eq!(play.offset_position, Some(0));
        assert_eq!(
            app.holds.intent.peek().map(|intent| intent.uri.as_str()),
            Some("spotify:track:middle")
        );
    }
    app.backend.shutdown();
}

/// A failed refresh retains visible cards and stale responses cannot replace them.
#[test]
fn made_for_you_keeps_the_last_shelf_on_error_and_ignores_old_answers() {
    let mut app = headless_app();
    app.home.made_for_you_generation = 4;
    let playlist = crate::api::models::Playlist {
        id: "1234567890123456789012".into(),
        name: "Your current mix".into(),
        ..Default::default()
    };
    let mix = crate::api::models::Playlist {
        id: "2234567890123456789012".into(),
        name: "Synthpop Mix".into(),
        ..Default::default()
    };
    app.handle_api(ApiResponse::MadeForYou {
        personalized: true,
        generation: 4,
        result: Ok(vec![playlist.clone()]),
        top_mixes: Ok(vec![mix.clone()]),
    });
    assert_eq!(
        app.home.made_for_you.get().unwrap(),
        &vec![playlist.clone()]
    );
    app.handle_api(ApiResponse::MadeForYou {
        personalized: true,
        generation: 4,
        result: Err(crate::api::ApiError::RateLimited),
        top_mixes: Err(crate::api::ApiError::RateLimited),
    });
    assert_eq!(app.home.made_for_you.get().unwrap(), &vec![playlist]);
    assert_eq!(app.home.top_mixes.get().unwrap(), &vec![mix.clone()]);
    app.handle_api(ApiResponse::MadeForYou {
        personalized: true,
        generation: 3,
        result: Ok(vec![]),
        top_mixes: Ok(vec![]),
    });
    assert_eq!(app.home.made_for_you.get().unwrap().len(), 1);
    assert_eq!(app.home.top_mixes.get().unwrap(), &vec![mix]);
}

/// #907: New releases joins the Home refresh, keeps its cards when a
/// refresh is turned away, and ignores an answer to an older request.
#[test]
fn new_releases_join_the_home_refresh_and_keep_their_cards() {
    let mut app = headless_app();
    app.load_home(false);
    assert!(app.home.new_releases.is_loading());
    assert!(app.home.new_releases_loading);
    let first = app.home.new_releases_generation;
    app.handle_api(ApiResponse::NewReleases {
        generation: first,
        result: Ok(vec![release("newest"), release("older")]),
    });
    assert_eq!(app.home.new_releases.get().map(Vec::len), Some(2));
    assert!(!app.home.new_releases_loading);

    app.load_home(true);
    assert!(!app.home.new_releases.is_loading(), "the cards stay up");
    app.handle_api(ApiResponse::NewReleases {
        generation: first,
        result: Ok(Vec::new()),
    });
    app.handle_api(ApiResponse::NewReleases {
        generation: app.home.new_releases_generation,
        result: Err(crate::api::ApiError::RateLimited),
    });
    assert_eq!(app.home.new_releases.get().map(Vec::len), Some(2));
    assert!(app.home.refresh_failed);
    assert_eq!(
        app.known_album("newest").map(|album| album.name.as_str()),
        Some("newest")
    );
}

/// #907: the page reads the songs of the releases on the shelf, once,
/// and again when the shelf brings other releases.
#[test]
fn the_new_releases_page_reads_the_songs_of_the_shelf() {
    let mut app = headless_app();
    app.home.new_releases = Loadable::Loaded(vec![release("a"), release("b")]);
    app.load_new_release_page(false);
    assert!(app.home.new_release_tracks.is_loading());
    assert_eq!(
        app.home.new_release_tracks_for,
        ["spotify:album:a", "spotify:album:b"]
    );
    let generation = app.home.new_release_tracks_generation;
    app.load_new_release_page(false);
    assert_eq!(app.home.new_release_tracks_generation, generation);
    app.handle_api(ApiResponse::NewReleaseTracks {
        generation,
        result: Ok(vec![Track {
            uri: "spotify:track:a1".into(),
            ..Default::default()
        }]),
    });
    assert_eq!(app.home.new_release_tracks.get().map(Vec::len), Some(1));

    app.home.new_releases = Loadable::Loaded(vec![release("c")]);
    app.load_new_release_page(false);
    assert_eq!(app.home.new_release_tracks_generation, generation + 1);
    assert_eq!(
        app.home.new_release_tracks.get().map(Vec::len),
        Some(1),
        "the songs on screen stay until the new ones arrive"
    );
}

/// #779: hiding a song in one of Spotify's playlists greys it out at
/// once, and a refusal brings it back.
#[test]
fn hiding_a_song_shows_at_once_and_a_refusal_undoes_it() {
    let mut app = headless_app();
    let dw = "spotify:playlist:37i9dQZEVXcJZyENOWUFo7";
    app.apply(
        Action::SetHiddenInPlaylist {
            playlist_uri: dw.into(),
            track_uri: "spotify:track:t".into(),
            hidden: true,
        },
        &egui::Context::default(),
    );
    assert!(app.hidden_in(dw, "spotify:track:t"));
    let revision = app.hidden_songs_revision;
    app.handle_api(ApiResponse::HiddenInPlaylistSet {
        playlist_uri: dw.into(),
        track_uri: "spotify:track:t".into(),
        hidden: true,
        result: Err(crate::api::ApiError::RateLimited),
    });
    assert!(!app.hidden_in(dw, "spotify:track:t"));
    assert!(app.hidden_songs_revision > revision);
}

/// #779: the session's hidden songs replace what was known, and an
/// answer to an older read is ignored.
#[test]
fn hidden_songs_come_from_the_latest_read() {
    let mut app = headless_app();
    app.local_ready = true;
    app.load_hidden_songs();
    let generation = app.hidden_songs_generation.current();
    app.load_hidden_songs();
    assert_eq!(
        app.hidden_songs_generation.current(),
        generation,
        "read once"
    );
    app.handle_api(ApiResponse::HiddenSongs {
        generation,
        result: Ok(vec![
            ("spotify:playlist:dw".into(), "spotify:track:a".into()),
            ("spotify:playlist:dw".into(), "spotify:track:b".into()),
        ]),
    });
    assert!(app.hidden_in("spotify:playlist:dw", "spotify:track:b"));
    app.handle_api(ApiResponse::HiddenSongs {
        generation: generation - 1,
        result: Ok(Vec::new()),
    });
    assert!(app.hidden_in("spotify:playlist:dw", "spotify:track:a"));
}

/// #779: Spotify offers hiding on its own playlists only, and only the
/// playback session can do it.
#[test]
fn only_spotify_playlists_offer_hiding() {
    let mut app = headless_app();
    let spotify = Playlist {
        id: "dw".into(),
        uri: "spotify:playlist:dw".into(),
        owner: crate::api::models::Owner {
            id: Some("spotify".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let mine = Playlist {
        id: "mine".into(),
        uri: "spotify:playlist:mine".into(),
        owner: crate::api::models::Owner {
            id: Some("someone".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    app.home.made_for_you = Loadable::Loaded(vec![spotify, mine]);
    app.local_ready = false;
    assert!(!app.can_hide_in("spotify:playlist:dw"));
    app.local_ready = true;
    assert!(app.can_hide_in("spotify:playlist:dw"));
    assert!(!app.can_hide_in("spotify:playlist:mine"));
    assert!(!app.can_hide_in("spotify:album:dw"));
}

/// Without a session read, Your top mixes has nothing to show and no
/// fallback, so the shelf stays hidden while Made for you falls back.
#[test]
fn top_mixes_stay_hidden_until_the_session_reads_them() {
    let mut app = headless_app();
    app.load_home(false);
    assert_eq!(app.home.top_mixes, Loadable::NotLoaded);
    app.handle_api(ApiResponse::MadeForYou {
        generation: app.home.made_for_you_generation,
        personalized: false,
        result: Ok(vec![Playlist {
            id: "fallback".into(),
            ..Default::default()
        }]),
        top_mixes: Err(crate::api::ApiError::RateLimited),
    });
    assert!(app.home.made_for_you.get().is_some());
    assert!(app.home.top_mixes.get().is_none());
    assert!(!app.home.top_mixes.is_loading());
}

/// Playback readiness upgrades fallback cards without blanking or double-counting the shelf.
#[test]
fn playback_ready_replaces_fallback_cards_and_ignores_late_fallbacks() {
    for fallback_finished in [false, true] {
        let mut app = headless_app();
        app.local_ready = false;
        app.load_home(false);
        let old = app.home.made_for_you_generation;
        let fallback = vec![Playlist {
            id: "fallback".into(),
            ..Default::default()
        }];
        if fallback_finished {
            app.handle_api(ApiResponse::MadeForYou {
                generation: old,
                personalized: false,
                result: Ok(fallback.clone()),
                top_mixes: Err(crate::api::ApiError::RateLimited),
            });
        } else {
            app.restore_home(HomeSnapshot {
                made_for_you: Some(fallback.clone()),
                made_for_you_personalized: true,
                ..Default::default()
            });
        }
        app.handle_playback(LocalPlayback::Ready {
            device_id: "local".into(),
        });
        let current = app.home.made_for_you_generation;
        assert!(current > old);
        // Made for you and New releases each count once.
        assert_eq!(app.home.awaiting, 5);
        assert_eq!(app.home.made_for_you.get(), Some(&fallback));
        app.handle_playback(LocalPlayback::Ready {
            device_id: "local".into(),
        });
        assert_eq!(app.home.made_for_you_generation, current);
        app.handle_api(ApiResponse::MadeForYou {
            generation: current,
            personalized: true,
            result: Ok(vec![Playlist {
                id: "personalized".into(),
                ..Default::default()
            }]),
            top_mixes: Ok(Vec::new()),
        });
        app.handle_api(ApiResponse::MadeForYou {
            generation: old,
            personalized: false,
            result: Ok(fallback),
            top_mixes: Err(crate::api::ApiError::RateLimited),
        });
        assert_eq!(app.home.made_for_you.get().unwrap()[0].id, "personalized");
        assert!(app.home.made_for_you_personalized);
        // The three shelves and New releases are still on their way.
        assert_eq!(app.home.awaiting, 4);
    }
}

/// A queued shelf response from before an account reset cannot reuse its request serial.
#[test]
fn made_for_you_request_serial_survives_account_reset() {
    let mut app = headless_app();
    app.load_home(false);
    let old = app.home.made_for_you_generation;
    app.reset_data();
    app.load_home(false);
    assert!(app.home.made_for_you_generation > old);
    app.handle_api(ApiResponse::MadeForYou {
        generation: old,
        personalized: true,
        result: Ok(Vec::new()),
        top_mixes: Ok(Vec::new()),
    });
    assert!(app.home.made_for_you.is_loading());
    // Three shelves, Made for you and New releases.
    assert_eq!(app.home.awaiting, 5);
}

/// Personalized cache order and origin survive a restart; late disk data cannot replace a live shelf.
#[test]
fn personalized_home_cache_preserves_order_and_live_answers() {
    let mut app = listener_app();
    app.load_home(false);
    let cards = vec![
        Playlist {
            id: "second".into(),
            ..Default::default()
        },
        Playlist {
            id: "first".into(),
            ..Default::default()
        },
    ];
    let mixes = vec![Playlist {
        id: "mix".into(),
        ..Default::default()
    }];
    app.handle_api(ApiResponse::MadeForYou {
        generation: app.home.made_for_you_generation,
        personalized: true,
        result: Ok(cards.clone()),
        top_mixes: Ok(mixes.clone()),
    });
    let saved = app.backend.take_home_cache_stores().pop().unwrap().data;
    assert!(saved.made_for_you_personalized);
    assert_eq!(saved.made_for_you, Some(cards.clone()));
    assert_eq!(saved.top_mixes, Some(mixes.clone()));
    let mut next = listener_app();
    next.restore_home(saved);
    assert_eq!(next.home.made_for_you.get(), Some(&cards));
    assert_eq!(next.home.top_mixes.get(), Some(&mixes));
    assert!(next.home.made_for_you_personalized);
    next.restore_home(cached_home());
    assert_eq!(next.home.made_for_you.get(), Some(&cards));
    assert_eq!(next.home.top_mixes.get(), Some(&mixes));
}
