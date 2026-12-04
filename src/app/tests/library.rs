//! Playlists, albums, artists, liked songs, their caches and eviction.

use super::*;

/// A song the Web API had greyed out stays greyed out when the session
/// reads the rows, at every place it recurs, whether the Web API's word
/// came from an earlier page or from the disk cache of a visit the
/// playlist has changed since. Rows it never described stay unknown,
/// and a song it later calls playable is no longer greyed out.
#[test]
fn a_session_read_keeps_a_songs_known_unavailability() {
    let mut app = headless_app();
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    let row = |uri: &str, is_playable: Option<bool>| crate::api::models::PlaylistItem {
        item: Some(PlayableItem::Track(Track {
            uri: uri.into(),
            is_playable,
            ..Default::default()
        })),
        ..Default::default()
    };
    let items =
        |id: &str, rows: Vec<crate::api::models::PlaylistItem>| ApiResponse::PlaylistItems {
            id: id.into(),
            offset: 0,
            generation: 0,
            result: Ok(crate::api::models::Page {
                total: rows.len() as u32,
                limit: 50,
                items: rows,
                ..Default::default()
            }),
        };
    let rows = |app: &App, id: &str| {
        app.playlist_pages[id]
            .items
            .items
            .iter()
            .map(|item| match item.playable() {
                Some(PlayableItem::Track(track)) => track.is_playable,
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    // The Web API's word from an earlier page of the same list.
    app.playlist_pages
        .insert("pl1".into(), PlaylistPage::default());
    app.handle_api(items(
        "pl1",
        vec![
            row("spotify:track:gone", Some(false)),
            row("spotify:track:fine", Some(true)),
            row("spotify:track:gone", Some(false)),
        ],
    ));
    app.handle_api(items(
        "pl1",
        vec![
            row("spotify:track:gone", None),
            row("spotify:track:fine", None),
            row("spotify:track:new", None),
            row("spotify:track:gone", None),
        ],
    ));
    assert_eq!(rows(&app, "pl1"), [Some(false), None, None, Some(false)]);

    // The Web API's word from the disk cache of another visit, read
    // after the session page arrived and never adopted, the playlist
    // having changed since.
    app.playlist_pages.insert(
        "pl2".into(),
        PlaylistPage {
            playlist: Loadable::Loaded(Playlist {
                id: "pl2".into(),
                snapshot_id: Some("now".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    app.handle_api(items(
        "pl2",
        vec![
            row("spotify:track:other", None),
            row("spotify:track:fine", None),
        ],
    ));
    app.receive_playlist_cache(
        "alice",
        "pl2",
        0,
        Some(PlaylistCache {
            snapshot: "then".into(),
            items: vec![row("spotify:track:other", Some(false))],
            total: 1,
            next_offset: None,
            appendable: false,
        }),
    );
    assert_eq!(
        rows(&app, "pl2"),
        [Some(false), None],
        "the cache's word reaches the rows already shown"
    );
    assert!(
        app.playlist_pages["pl2"].pending_cache.is_none(),
        "though the stale cache itself is not adopted"
    );

    // A song the Web API later calls playable is no longer greyed out.
    app.handle_api(items("pl2", vec![row("spotify:track:other", Some(true))]));
    app.handle_api(items("pl2", vec![row("spotify:track:other", None)]));
    assert_eq!(rows(&app, "pl2"), [None]);
}

fn availability_row(playable: Option<bool>) -> PlaylistItem {
    PlaylistItem {
        item: Some(PlayableItem::Track(Track {
            uri: "spotify:track:availability".into(),
            is_playable: playable,
            ..Default::default()
        })),
        ..Default::default()
    }
}

fn receive_availability_rows(app: &mut App, id: &str, playable: Option<bool>) {
    app.playlist_pages
        .entry(id.into())
        .or_insert_with(|| PlaylistPage {
            playlist: Loadable::Loaded(Playlist {
                id: id.into(),
                snapshot_id: Some("now".into()),
                ..Default::default()
            }),
            ..Default::default()
        });
    app.handle_api(ApiResponse::PlaylistItems {
        id: id.into(),
        offset: 0,
        generation: 0,
        result: Ok(crate::api::models::Page {
            items: vec![availability_row(playable)],
            total: 1,
            limit: 50,
            ..Default::default()
        }),
    });
}

fn shown_availability(app: &mut App, id: &str) -> Option<bool> {
    let page = &app.playlist_pages[id];
    let generation = page.generation;
    let revision = page.items.revision;
    let rows = page
        .items
        .items
        .iter()
        .filter_map(|row| row.playable().cloned().map(|item| (item, None, None)))
        .collect();
    let rows = crate::ui::collection::cached_table_items(
        app,
        Page::Playlist(id.into()),
        generation,
        revision,
        app.user_names_revision,
        || rows,
    );
    match &rows[0].0 {
        PlayableItem::Track(track) => track.is_playable,
        _ => panic!("a track row"),
    }
}

fn old_availability_cache(playable: bool) -> Option<PlaylistCache> {
    Some(PlaylistCache {
        snapshot: "then".into(),
        items: vec![availability_row(Some(playable))],
        total: 1,
        next_offset: None,
        appendable: false,
    })
}

#[test]
fn playlist_availability_does_not_follow_an_account_switch() {
    let mut app = headless_app();
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    receive_availability_rows(&mut app, "pl1", Some(false));
    app.handle_auth(AuthStatus::SignedOut);
    app.handle_auth(AuthStatus::Connected {
        username: "bob".into(),
    });
    app.user = Some(User {
        id: "bob".into(),
        ..Default::default()
    });
    receive_availability_rows(&mut app, "pl1", None);
    app.receive_playlist_cache("alice", "pl1", 0, old_availability_cache(false));
    assert_eq!(shown_availability(&mut app, "pl1"), None);
}

#[test]
fn playlist_availability_prefers_fresh_answers_to_late_disk_caches() {
    for fresh in [true, false] {
        let mut app = headless_app();
        app.user = Some(User {
            id: "alice".into(),
            ..Default::default()
        });
        receive_availability_rows(&mut app, "pl1", Some(fresh));
        receive_availability_rows(&mut app, "pl2", None);
        app.receive_playlist_cache("alice", "pl2", 0, old_availability_cache(!fresh));
        receive_availability_rows(&mut app, "pl3", None);
        assert_eq!(
            shown_availability(&mut app, "pl3"),
            (!fresh).then_some(false)
        );
    }
}

#[test]
fn playlist_availability_from_disk_reaches_rows_already_drawn() {
    let mut app = headless_app();
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    receive_availability_rows(&mut app, "pl1", None);
    assert_eq!(shown_availability(&mut app, "pl1"), None);
    app.receive_playlist_cache("alice", "pl1", 0, old_availability_cache(false));
    assert_eq!(shown_availability(&mut app, "pl1"), Some(false));
}

#[test]
fn playlist_availability_stays_fresh_when_a_cached_prefix_is_adopted() {
    let mut app = headless_app();
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    receive_availability_rows(&mut app, "pl1", Some(true));
    app.playlist_pages.insert(
        "pl2".into(),
        PlaylistPage {
            playlist: Loadable::Loaded(Playlist {
                id: "pl2".into(),
                snapshot_id: Some("then".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    app.receive_playlist_cache("alice", "pl2", 0, old_availability_cache(false));
    assert_eq!(shown_availability(&mut app, "pl2"), Some(true));
}

/// Saving the edit dialog sends the public flag only when its switch
/// was used; a playlist nothing has described keeps whatever it was.
#[test]
fn saving_playlist_details_leaves_an_unknown_public_flag_alone() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    let save = |app: &mut App, public| {
        app.apply(
            Action::UpdatePlaylist {
                id: "pl1".into(),
                name: "Renamed".into(),
                description: String::new(),
                public,
            },
            &ctx,
        );
        match app.backend.take_playlist_add_requests().as_slice() {
            [ApiRequest::UpdatePlaylist { public, .. }] => *public,
            sent => panic!("{sent:?}"),
        }
    };
    assert_eq!(save(&mut app, None), None);
    assert_eq!(save(&mut app, Some(false)), Some(false));
}

/// Saving sends only what the dialog changed. Spotify refuses an empty
/// description, so clearing one keeps it and says why instead of
/// failing a rename saved at the same time.
/// Spotify's playlist order can't be changed by apps, so dragging a
/// playlist in it switches to the local order and says why, once.
#[test]
fn dragging_in_spotify_order_switches_to_a_local_order_and_says_why() {
    use crate::settings::{LibraryShelf, LibrarySort};
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.settings
        .library_sort
        .insert(LibraryShelf::Playlists, LibrarySort::Spotify);
    let arrange = |app: &mut App| {
        app.apply(
            Action::ArrangeLibrary {
                pinned: Vec::new(),
                playlist_order: Some(vec![
                    "spotify:playlist:b".into(),
                    "spotify:playlist:a".into(),
                ]),
            },
            &ctx,
        );
    };
    let toasts = app.toasts.len();
    arrange(&mut app);
    assert_eq!(
        app.settings.library_sort.get(&LibraryShelf::Playlists),
        Some(&LibrarySort::Local)
    );
    assert_eq!(app.toasts.len(), toasts + 1);
    assert!(app.toasts.last().unwrap().message.contains("Spotify"));

    arrange(&mut app);
    assert_eq!(
        app.toasts.len(),
        toasts + 1,
        "already local, nothing to explain"
    );
}

#[test]
fn saving_playlist_details_sends_only_what_changed() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.library.playlists = Loadable::Loaded(vec![Playlist {
        id: "pl1".into(),
        name: "Mix".into(),
        description: Some("<b>Old</b> notes".into()),
        public: Some(true),
        ..Playlist::default()
    }]);
    let save = |app: &mut App, name: &str, description: &str, public| {
        app.apply(
            Action::UpdatePlaylist {
                id: "pl1".into(),
                name: name.into(),
                description: description.into(),
                public,
            },
            &ctx,
        );
        match app.backend.take_playlist_add_requests().as_slice() {
            [] => None,
            [
                ApiRequest::UpdatePlaylist {
                    name,
                    description,
                    public,
                    ..
                },
            ] => Some((name.clone(), description.clone(), *public)),
            sent => panic!("{sent:?}"),
        }
    };

    assert_eq!(
        save(&mut app, "Renamed", "Old notes", Some(true)),
        Some((Some("Renamed".into()), None, None)),
        "an untouched description is not sent back without its HTML"
    );
    assert_eq!(
        save(&mut app, "Mix", "New notes", Some(true)),
        Some((None, Some("New notes".into()), None))
    );
    assert_eq!(
        save(&mut app, "Mix", "Old notes", Some(false)),
        Some((None, None, Some(false)))
    );

    app.playlist_busy = false;
    let toasts = app.toasts.len();
    assert_eq!(save(&mut app, "Mix", "", Some(true)), None);
    assert!(!app.playlist_busy, "nothing was sent, so nothing waits");
    assert_eq!(app.toasts.len(), toasts + 1);
    assert_eq!(
        save(&mut app, "Renamed", "", Some(true)),
        Some((Some("Renamed".into()), None, None)),
        "clearing the description does not fail the rename"
    );
}

/// A header read over the streaming session carries no public flag,
/// and the edit dialog fills its switch from it, so the library list's
/// answer stands in.
#[test]
fn a_header_without_a_public_flag_takes_the_library_lists() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.library.playlists = Loadable::Loaded(vec![Playlist {
        id: "pl1".into(),
        public: Some(true),
        ..Playlist::default()
    }]);
    app.playlist_pages.insert(
        "pl1".into(),
        PlaylistPage {
            generation: 1,
            ..Default::default()
        },
    );
    app.handle_api(ApiResponse::Playlist {
        id: "pl1".into(),
        generation: 1,
        result: Ok(Playlist {
            id: "pl1".into(),
            name: "Mine".into(),
            ..Playlist::default()
        }),
    });
    let playlist = app.playlist_pages["pl1"].playlist.get().unwrap();
    assert_eq!(playlist.public, Some(true));
    assert_eq!(playlist.name, "Mine", "the rest is Spotify's answer");

    // Spotify's own answer outranks the list, and a playlist the list
    // does not hold stays unknown rather than guessed.
    app.handle_api(ApiResponse::Playlist {
        id: "pl1".into(),
        generation: 1,
        result: Ok(Playlist {
            id: "pl1".into(),
            public: Some(false),
            ..Playlist::default()
        }),
    });
    assert_eq!(
        app.playlist_pages["pl1"].playlist.get().unwrap().public,
        Some(false)
    );
    app.playlist_pages.insert(
        "pl2".into(),
        PlaylistPage {
            generation: 1,
            ..Default::default()
        },
    );
    app.handle_api(ApiResponse::Playlist {
        id: "pl2".into(),
        generation: 1,
        result: Ok(Playlist {
            id: "pl2".into(),
            ..Playlist::default()
        }),
    });
    assert_eq!(
        app.playlist_pages["pl2"].playlist.get().unwrap().public,
        None
    );

    // The list can arrive after the header: the page takes the flag
    // then, and a flag Spotify already gave stays.
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Ok(crate::api::models::Page {
            items: vec![
                Playlist {
                    id: "pl1".into(),
                    public: Some(true),
                    ..Playlist::default()
                },
                Playlist {
                    id: "pl2".into(),
                    public: Some(true),
                    ..Playlist::default()
                },
            ],
            ..Default::default()
        }),
    });
    assert_eq!(
        app.playlist_pages["pl2"].playlist.get().unwrap().public,
        Some(true)
    );
    assert_eq!(
        app.playlist_pages["pl1"].playlist.get().unwrap().public,
        Some(false)
    );
}

/// Spotify's Web API lists some of its own playlists, "This Is" ones
/// among them, with no name, cover or songs, which drew a blank sidebar
/// row. The streaming session reads their headers whole: each row takes
/// its header as it arrives, is asked about once, and a reloaded list
/// fills at once.
#[test]
fn a_playlist_the_library_lists_blank_takes_its_session_header() {
    let mut app = headless_app();
    let listed = || {
        Ok(crate::api::models::Page {
            items: vec![
                Playlist {
                    id: "blank".into(),
                    uri: "spotify:playlist:blank".into(),
                    description: Some(String::new()),
                    items_count: Some(TrackCount { total: 0 }),
                    ..Playlist::default()
                },
                Playlist {
                    id: "later".into(),
                    uri: "spotify:playlist:later".into(),
                    ..Playlist::default()
                },
                Playlist {
                    id: "named".into(),
                    name: "Mix".into(),
                    ..Playlist::default()
                },
            ],
            ..Default::default()
        })
    };
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: listed(),
    });
    assert_eq!(
        app.playlist_headers_requested,
        HashSet::from(["blank".to_string(), "later".to_string()]),
        "only the blank entries are asked about"
    );

    let cover = Image {
        url: "https://i.scdn.co/image/this-is".into(),
        width: Some(300),
        height: None,
    };
    app.handle_backend_events(vec![Event::PlaylistHeader(Box::new(Playlist {
        id: "blank".into(),
        name: "This Is TUYU".into(),
        description: Some("The essential tracks.".into()),
        images: vec![cover.clone()],
        items_count: Some(TrackCount { total: 50 }),
        ..Playlist::default()
    }))]);
    let entry = app.library_entry("blank").unwrap();
    assert_eq!(entry.name, "This Is TUYU");
    assert_eq!(entry.images, vec![cover.clone()]);
    assert_eq!(entry.description.as_deref(), Some("The essential tracks."));
    assert_eq!(entry.track_total(), 50);
    assert_eq!(
        app.library_entry("later").unwrap().name,
        "",
        "a row fills when its own header arrives, not before"
    );
    assert_eq!(app.library_entry("named").unwrap().name, "Mix");

    app.handle_backend_events(vec![Event::PlaylistHeader(Box::new(Playlist {
        id: "later".into(),
        name: "This Is YOASOBI".into(),
        ..Playlist::default()
    }))]);
    assert_eq!(app.library_entry("later").unwrap().name, "This Is YOASOBI");

    app.load_playlists();
    app.playlist_headers_requested.clear();
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: listed(),
    });
    assert_eq!(app.library_entry("blank").unwrap().name, "This Is TUYU");
    assert_eq!(app.library_entry("later").unwrap().name, "This Is YOASOBI");
    assert!(
        app.playlist_headers_requested.is_empty(),
        "a header already read is not asked for again"
    );
}

/// Following, unfollowing or editing a playlist reads the library's
/// playlists again from the top, while the list shown stays. A later
/// page asked for before that belongs to the old list: taking it made
/// that page the whole list, and the pages it led on to ran beside the
/// new ones and repeated them.
#[test]
fn a_playlist_page_asked_for_before_a_reload_is_not_taken() {
    let mut app = headless_app();
    app.backend.set_offline(true);

    app.load_playlists();
    let old = app.library.playlists_generation;
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: old,
        result: Ok(playlist_page(&["a", "b"], 0, 3)),
    });
    // The second page is on its way when following a playlist reloads.
    app.handle_api(ApiResponse::PlaylistFollowChanged {
        id: "new".into(),
        followed: true,
        result: Ok(()),
    });
    let shown = playlist_ids(&["a", "b"]);
    assert_eq!(listed_playlists(&app), shown, "the list shown stays");
    let new = app.library.playlists_generation;
    assert_ne!(new, old, "a reload is a new load");
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 2,
        generation: old,
        result: Ok(playlist_page(&["c"], 2, 3)),
    });
    assert_eq!(
        listed_playlists(&app),
        shown,
        "the late page is not the reloaded list"
    );
    assert_eq!(app.library.playlists_next, None, "and asks for nothing");

    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: new,
        result: Ok(playlist_page(&["new", "a"], 0, 4)),
    });
    assert_eq!(
        listed_playlists(&app),
        shown,
        "the reloaded list replaces it only once whole"
    );
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 2,
        generation: new,
        result: Ok(playlist_page(&["b", "c"], 2, 4)),
    });
    let whole = playlist_ids(&["new", "a", "b", "c"]);
    assert_eq!(listed_playlists(&app), whole);
    // Another answer for a page already taken adds nothing.
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 2,
        generation: new,
        result: Ok(playlist_page(&["b", "c"], 2, 4)),
    });
    assert_eq!(listed_playlists(&app), whole);
}

/// An offset does not say which load a page belongs to. Once the
/// reloaded list has asked for its own second page, the old load's
/// second page, arriving late at the same offset, is still not taken:
/// taking it ended the list early and dropped the real second page.
#[test]
fn an_old_playlist_page_at_the_offset_the_reload_asked_for_is_not_taken() {
    let mut app = headless_app();
    app.backend.set_offline(true);

    app.load_playlists();
    let old = app.library.playlists_generation;
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: old,
        result: Ok(playlist_page(&["a", "b"], 0, 3)),
    });
    assert_eq!(app.library.playlists_asked, Some(2));
    app.handle_api(ApiResponse::PlaylistFollowChanged {
        id: "new".into(),
        followed: true,
        result: Ok(()),
    });
    let new = app.library.playlists_generation;
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: new,
        result: Ok(playlist_page(&["new", "a"], 0, 4)),
    });
    assert_eq!(
        app.library.playlists_asked,
        Some(2),
        "the reloaded list asks for the same offset"
    );

    app.handle_api(ApiResponse::MyPlaylists {
        offset: 2,
        generation: old,
        result: Ok(playlist_page(&["c"], 2, 3)),
    });
    assert_eq!(
        listed_playlists(&app),
        playlist_ids(&["a", "b"]),
        "the old load's page is not taken, and the list shown stays"
    );
    assert_eq!(
        app.library.playlists_asked,
        Some(2),
        "the reloaded list still waits for its own page"
    );

    app.handle_api(ApiResponse::MyPlaylists {
        offset: 2,
        generation: new,
        result: Ok(playlist_page(&["b", "c"], 2, 4)),
    });
    assert_eq!(
        listed_playlists(&app),
        playlist_ids(&["new", "a", "b", "c"])
    );
}

/// A later page that failed is no longer on its way, so another answer
/// for it is not taken into the list.
#[test]
fn a_failed_playlist_page_is_no_longer_awaited() {
    let mut app = headless_app();
    app.backend.set_offline(true);

    app.load_playlists();
    let generation = app.library.playlists_generation;
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation,
        result: Ok(playlist_page(&["a", "b"], 0, 3)),
    });
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 2,
        generation,
        result: Err(crate::api::ApiError::RateLimited),
    });
    assert_eq!(app.library.playlists_asked, None);
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 2,
        generation,
        result: Ok(playlist_page(&["c"], 2, 3)),
    });
    assert_eq!(listed_playlists(&app), playlist_ids(&["a", "b"]));
}

/// Signing out forgets the library, but not which load came last: a
/// page the old account asked for does not become the next account's
/// list.
#[test]
fn a_playlist_page_asked_for_before_sign_out_is_not_taken() {
    let mut app = headless_app();
    app.backend.set_offline(true);

    app.load_playlists();
    let old = app.library.playlists_generation;
    app.reset_data();
    app.load_playlists();
    assert_ne!(app.library.playlists_generation, old);
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: old,
        result: Ok(playlist_page(&["theirs"], 0, 1)),
    });
    assert!(app.library.playlists.is_loading());
}

fn stored_playlists(app: &App) -> Vec<(String, Vec<String>)> {
    app.backend
        .take_library_cache_stores()
        .into_iter()
        .map(|cache| {
            let ids = cache.data.into_iter().map(|playlist| playlist.id).collect();
            (cache.account_id, ids)
        })
        .collect()
}

/// The last list Spotify gave shows the moment the account is
/// verified, and only for that account. The reload behind it replaces
/// it once whole, and that list is what the next start shows.
#[test]
fn the_cached_playlist_list_shows_until_its_reload_is_whole() {
    let mut app = listener_app();
    app.load_playlists();
    app.receive_account_caches("bob", 7, cached_playlists(&["theirs"]), None);
    app.receive_account_caches("alice", 6, cached_playlists(&["earlier"]), None);
    assert!(app.library.playlists.is_loading(), "neither is this list");

    app.receive_account_caches("alice", 7, cached_playlists(&["x", "y"]), None);
    assert_eq!(listed_playlists(&app), playlist_ids(&["x", "y"]));
    assert_eq!(app.saved.get("spotify:playlist:x"), Some(&true));

    let generation = app.library.playlists_generation;
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation,
        result: Ok(playlist_page(&["a", "b"], 0, 3)),
    });
    assert_eq!(listed_playlists(&app), playlist_ids(&["x", "y"]));
    assert!(stored_playlists(&app).is_empty(), "nothing whole to save");
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 2,
        generation,
        result: Ok(playlist_page(&["c"], 2, 3)),
    });
    assert_eq!(listed_playlists(&app), playlist_ids(&["a", "b", "c"]));
    assert_eq!(app.library.playlists_loading_since, None);
    assert_eq!(
        stored_playlists(&app),
        vec![(
            "alice".to_string(),
            vec!["a".into(), "b".into(), "c".into()]
        )]
    );
}

/// A list Spotify already answered with is newer than any cache.
#[test]
fn a_late_cache_does_not_replace_the_live_playlist_list() {
    let mut app = listener_app();
    app.load_playlists();
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Ok(playlist_page(&["a"], 0, 1)),
    });
    app.receive_account_caches("alice", 7, cached_playlists(&["x"]), None);
    assert_eq!(listed_playlists(&app), playlist_ids(&["a"]));
}

/// Spotify turning a reload away leaves the list shown and asks again
/// later; with nothing to show, the error shows and is retried too. An
/// answer that will not change by waiting is not asked again.
#[test]
fn a_turned_away_playlist_load_keeps_the_list_and_asks_again() {
    let mut app = listener_app();
    app.load_playlists();
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Err(crate::api::ApiError::RateLimited),
    });
    assert!(matches!(app.library.playlists, Loadable::Failed(_)));
    assert!(app.library.playlists_retry_at.is_some());

    app.receive_account_caches("alice", 7, cached_playlists(&["x"]), None);
    assert_eq!(listed_playlists(&app), playlist_ids(&["x"]));
    app.load_playlists();
    assert_eq!(app.library.playlists_retry_at, None);
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Err(crate::api::ApiError::Network("offline".into())),
    });
    assert_eq!(listed_playlists(&app), playlist_ids(&["x"]));
    assert!(app.library.playlists_retry_at.is_some());
    assert_eq!(app.library.playlists_loading_since, None);

    app.load_playlists();
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Err(crate::api::ApiError::Status {
            status: 403,
            message: "forbidden".into(),
        }),
    });
    assert_eq!(listed_playlists(&app), playlist_ids(&["x"]));
    assert_eq!(app.library.playlists_retry_at, None);
}

/// A playlist created or deleted while a reload is on its way stays
/// that way when the reload, asked for before, answers without it.
/// Once a load asked for after Spotify confirmed it answers, the change
/// is Spotify's own and the list is saved.
#[test]
fn playlists_created_or_deleted_during_a_reload_do_not_come_back() {
    let mut app = listener_app();
    let ctx = egui::Context::default();
    app.receive_account_caches("alice", 7, cached_playlists(&["a", "b"]), None);
    app.load_playlists();
    let before = app.library.playlists_generation;

    app.apply(Action::DeletePlaylist("a".into()), &ctx);
    app.handle_api(ApiResponse::PlaylistCreated(Ok(Playlist {
        id: "n".into(),
        uri: "spotify:playlist:n".into(),
        ..Playlist::default()
    })));
    assert_eq!(listed_playlists(&app), playlist_ids(&["n", "b"]));

    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: before,
        result: Ok(playlist_page(&["a", "b"], 0, 2)),
    });
    assert_eq!(listed_playlists(&app), playlist_ids(&["n", "b"]));
    assert_eq!(app.saved.get("spotify:playlist:a"), Some(&false));
    assert!(
        stored_playlists(&app).is_empty(),
        "an unconfirmed deletion is not saved"
    );

    app.handle_api(ApiResponse::PlaylistFollowChanged {
        id: "a".into(),
        followed: false,
        result: Ok(()),
    });
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Ok(playlist_page(&["n", "b"], 0, 2)),
    });
    assert_eq!(listed_playlists(&app), playlist_ids(&["n", "b"]));
    assert!(app.library.playlists_edits.is_empty());
    assert_eq!(
        stored_playlists(&app),
        vec![("alice".to_string(), vec!["n".into(), "b".into()])]
    );
}

/// Offline, a list Spotify could not be reached for is not asked for
/// again each minute; the network coming back asks at once, and the
/// list shown stays meanwhile.
#[test]
fn a_turned_away_playlist_list_is_asked_again_when_the_network_is_back() {
    let mut app = listener_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.receive_account_caches("alice", 7, cached_playlists(&["x"]), None);
    app.load_playlists();
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Err(crate::api::ApiError::Network("offline".into())),
    });
    assert!(app.library.playlists_retry_at.is_some());

    app.handle_backend_events(vec![Event::NetworkStatus(false)]);
    let offline = app.library.playlists_generation;
    app.load_playlists();
    assert_eq!(
        app.library.playlists_generation, offline,
        "nothing is asked for offline"
    );

    app.handle_backend_events(vec![Event::NetworkStatus(true)]);
    assert_ne!(app.library.playlists_generation, offline);
    assert!(app.library.playlists_loading_since.is_some());
    assert_eq!(listed_playlists(&app), playlist_ids(&["x"]));
}

/// The playlist list waiting on a rate-limited Web API is read again
/// once local playback's session is up, which lists it without the Web
/// API (#698, #816). The Web API's late answer is not shown over the
/// session's; a list already whole is not read again.
#[test]
fn local_playback_coming_up_rereads_a_waiting_playlist_list() {
    let ready = || LocalPlayback::Ready {
        device_id: "here".into(),
    };
    let mut app = listener_app();
    app.local_ready = false;
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    let mut cached = cached_playlists(&["a"]).unwrap();
    cached[0].owner.display_name = Some("Bob".into());
    cached[0].images = vec![crate::api::models::Image {
        url: "https://mosaic.scdn.co/300/a".into(),
        ..Default::default()
    }];
    app.receive_account_caches("alice", 7, Some(cached.clone()), None);
    app.load_playlists();
    let waiting = app.library.playlists_generation;

    app.handle_playback(ready());
    let reread = app.library.playlists_generation;
    assert_ne!(reread, waiting, "the list is asked for again");
    assert_eq!(listed_playlists(&app), playlist_ids(&["a"]));

    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: reread,
        result: Ok(crate::api::models::Page::whole(
            playlist_page(&["a", "b", "c"], 0, 3).items,
        )),
    });
    assert_eq!(listed_playlists(&app), playlist_ids(&["a", "b", "c"]));
    assert_eq!(app.library.playlists_loading_since, None);
    // The session's row keeps the owner's name and mosaic shown before.
    let shown = app.library_entry("a").unwrap();
    assert_eq!(shown.owner_name(), "Bob");
    assert_eq!(shown.images, cached[0].images);
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: waiting,
        result: Ok(playlist_page(&["a"], 0, 1)),
    });
    assert_eq!(listed_playlists(&app), playlist_ids(&["a", "b", "c"]));

    app.handle_playback(LocalPlayback::Unavailable);
    app.handle_playback(ready());
    assert_eq!(
        app.library.playlists_generation, reread,
        "a whole list is not read again"
    );
}

/// A deletion Spotify refused is forgotten: the next list shows the
/// playlist again.
#[test]
fn a_refused_playlist_deletion_lists_the_playlist_again() {
    let mut app = listener_app();
    let ctx = egui::Context::default();
    app.receive_account_caches("alice", 7, cached_playlists(&["a", "b"]), None);
    app.apply(Action::DeletePlaylist("a".into()), &ctx);
    app.handle_api(ApiResponse::PlaylistFollowChanged {
        id: "a".into(),
        followed: false,
        result: Err(crate::api::ApiError::RateLimited),
    });
    assert!(app.library.playlists_edits.is_empty());
    app.load_playlists();
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Ok(playlist_page(&["a", "b"], 0, 2)),
    });
    assert_eq!(listed_playlists(&app), playlist_ids(&["a", "b"]));
}

/// The network dropping between two pages ends the load with the list
/// shown, so the spinner stops, and its return reads the list again.
#[test]
fn a_playlist_load_cut_off_between_pages_ends_and_resumes_with_the_network() {
    let mut app = connected_listener();
    app.receive_account_caches("alice", 7, cached_playlists(&["x"]), None);
    app.load_playlists();
    app.handle_backend_events(vec![Event::NetworkStatus(false)]);
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Ok(playlist_page(&["a", "b"], 0, 3)),
    });
    assert_eq!(listed_playlists(&app), playlist_ids(&["x"]));
    assert_eq!(app.library.playlists_loading_since, None);
    assert_eq!(app.library.playlists_incoming, None);
    assert_ne!(app.background_activity(), Some(BackgroundActivity::Library));

    let cut_off = app.library.playlists_generation;
    app.handle_backend_events(vec![Event::NetworkStatus(true)]);
    assert_ne!(app.library.playlists_generation, cut_off);
    assert!(app.library.playlists_loading_since.is_some());
}

/// With no list shown yet, a load cut off between pages keeps the pages
/// that arrived, is not saved as the account's list, and is read again
/// once the network is back.
#[test]
fn a_first_load_cut_off_between_pages_keeps_its_pages_and_resumes() {
    let mut app = connected_listener();
    app.load_playlists();
    app.handle_backend_events(vec![Event::NetworkStatus(false)]);
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Ok(playlist_page(&["a", "b"], 0, 3)),
    });
    assert_eq!(listed_playlists(&app), playlist_ids(&["a", "b"]));
    assert!(!app.library.playlists_whole);
    assert_eq!(app.library.playlists_loading_since, None);
    assert!(app.library.playlists_retry_at.is_some());
    assert!(stored_playlists(&app).is_empty());

    let cut_off = app.library.playlists_generation;
    app.handle_backend_events(vec![Event::NetworkStatus(true)]);
    assert_ne!(app.library.playlists_generation, cut_off);
    assert_eq!(
        listed_playlists(&app),
        playlist_ids(&["a", "b"]),
        "the pages shown stay while the list is read again"
    );
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Ok(playlist_page(&["a", "b", "c"], 0, 3)),
    });
    assert!(app.library.playlists_whole);
    assert_eq!(
        stored_playlists(&app),
        vec![(
            "alice".to_string(),
            vec!["a".into(), "b".into(), "c".into()]
        )]
    );
}

/// Starting offline, the cached list shows and is read again once the
/// network is back.
#[test]
fn a_cached_list_restored_offline_is_read_again_with_the_network() {
    let mut app = connected_listener();
    app.handle_backend_events(vec![Event::NetworkStatus(false)]);
    let offline = app.library.playlists_generation;
    app.load_playlists();
    app.receive_account_caches("alice", 7, cached_playlists(&["x"]), None);
    assert_eq!(listed_playlists(&app), playlist_ids(&["x"]));
    assert_eq!(app.library.playlists_generation, offline);

    app.handle_backend_events(vec![Event::NetworkStatus(true)]);
    assert_ne!(app.library.playlists_generation, offline);
}

/// A list that stopped short of its last page is never saved as the
/// account's list, even when a playlist created afterwards would save
/// a whole one.
#[test]
fn a_partial_playlist_list_is_not_saved() {
    let mut app = connected_listener();
    app.load_playlists();
    let generation = app.library.playlists_generation;
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation,
        result: Ok(playlist_page(&["a", "b"], 0, 3)),
    });
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 2,
        generation,
        result: Err(crate::api::ApiError::Status {
            status: 403,
            message: "forbidden".into(),
        }),
    });
    app.handle_api(ApiResponse::PlaylistCreated(Ok(Playlist {
        id: "n".into(),
        uri: "spotify:playlist:n".into(),
        ..Playlist::default()
    })));
    assert_eq!(listed_playlists(&app), playlist_ids(&["n", "a", "b"]));
    assert!(stored_playlists(&app).is_empty());
}

/// The streaming session does not always name a playlist's owner. The
/// account's own name stands in for its own lists, the library list's
/// for the rest it holds, in whichever order the answers arrive, and
/// a name Spotify gave stays.
#[test]
fn a_header_without_an_owner_name_takes_a_known_one() {
    use crate::api::models::{Owner, User};
    let owned_by = |id: &str, name: Option<&str>| Owner {
        id: Some(id.into()),
        display_name: name.map(str::to_string),
        uri: None,
    };
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.user = Some(User {
        id: "me".into(),
        display_name: Some("Mine".into()),
        ..User::default()
    });
    app.library.playlists = Loadable::Loaded(vec![Playlist {
        id: "pl2".into(),
        owner: owned_by("other", Some("Molly C.")),
        ..Playlist::default()
    }]);
    for id in ["pl1", "pl2", "pl3"] {
        app.playlist_pages.insert(
            id.into(),
            PlaylistPage {
                generation: 1,
                ..Default::default()
            },
        );
    }
    let header = |id: &str, owner: Owner| ApiResponse::Playlist {
        id: id.into(),
        generation: 1,
        result: Ok(Playlist {
            id: id.into(),
            owner,
            ..Playlist::default()
        }),
    };
    let shown = |app: &App, id: &str| {
        app.playlist_pages[id]
            .playlist
            .get()
            .unwrap()
            .owner_name()
            .to_string()
    };
    app.handle_api(header("pl1", owned_by("me", None)));
    app.handle_api(header("pl2", owned_by("other", None)));
    app.handle_api(header("pl3", owned_by("nobody", None)));
    assert_eq!(shown(&app, "pl1"), "Mine", "the account's own name");
    assert_eq!(shown(&app, "pl2"), "Molly C.", "the library list's");
    assert_eq!(
        shown(&app, "pl3"),
        "nobody",
        "the id until someone names them"
    );

    // The list can arrive after the header: the page takes the name
    // then, and a name Spotify already gave stays.
    app.handle_api(header("pl2", owned_by("other", Some("Molly"))));
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Ok(crate::api::models::Page {
            items: vec![
                Playlist {
                    id: "pl2".into(),
                    owner: owned_by("other", Some("Molly C.")),
                    ..Playlist::default()
                },
                Playlist {
                    id: "pl3".into(),
                    owner: owned_by("nobody", Some("Nobody")),
                    ..Playlist::default()
                },
            ],
            ..Default::default()
        }),
    });
    assert_eq!(shown(&app, "pl3"), "Nobody");
    assert_eq!(shown(&app, "pl2"), "Molly");
}

/// Opening a playlist asks about its owner once, so the profile view's
/// picture can stand beside the name; a header without an owner asks
/// about nobody, and the answers land as a name and a picture.
#[test]
fn a_playlist_page_asks_about_its_owner() {
    use crate::api::models::Owner;
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_pages.insert(
        "pl1".into(),
        PlaylistPage {
            generation: 1,
            ..Default::default()
        },
    );
    let header = |owner: Option<&str>| ApiResponse::Playlist {
        id: "pl1".into(),
        generation: 1,
        result: Ok(Playlist {
            id: "pl1".into(),
            owner: Owner {
                id: owner.map(str::to_string),
                ..Default::default()
            },
            ..Playlist::default()
        }),
    };
    app.handle_api(header(Some("alice")));
    assert!(
        app.user_names.contains_key("alice"),
        "the owner was asked about"
    );
    app.handle_api(header(None));
    assert!(
        !app.user_names.contains_key(""),
        "nobody to ask without an owner"
    );
    app.set_user_name("alice".into(), Some("Alice".into()));
    app.set_user_image("alice".into(), Some("https://i.scdn.co/image/a".into()));
    assert_eq!(
        app.user_names.get("alice").and_then(Option::as_deref),
        Some("Alice")
    );
    assert_eq!(
        app.user_images.get("alice").and_then(Option::as_deref),
        Some("https://i.scdn.co/image/a")
    );
}

/// The streaming session carries no cover for a playlist without one
/// of its own, where the Web API composes a mosaic; the library list
/// holds that mosaic, in whichever order the answers arrive.
#[test]
fn a_header_without_a_cover_takes_the_library_lists() {
    let cover = |url: &str| {
        vec![Image {
            url: url.into(),
            width: Some(640),
            height: Some(640),
        }]
    };
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.library.playlists = Loadable::Loaded(vec![Playlist {
        id: "pl1".into(),
        images: cover("https://mosaic.scdn.co/640/pl1"),
        ..Playlist::default()
    }]);
    for id in ["pl1", "pl2", "pl3"] {
        app.playlist_pages.insert(
            id.into(),
            PlaylistPage {
                generation: 1,
                ..Default::default()
            },
        );
    }
    let header = |id: &str, images: Vec<Image>| ApiResponse::Playlist {
        id: id.into(),
        generation: 1,
        result: Ok(Playlist {
            id: id.into(),
            images,
            ..Playlist::default()
        }),
    };
    let shown = |app: &App, id: &str| {
        app.playlist_pages[id]
            .playlist
            .get()
            .unwrap()
            .images
            .iter()
            .map(|image| image.url.clone())
            .collect::<Vec<_>>()
    };
    app.handle_api(header("pl1", Vec::new()));
    app.handle_api(header("pl2", cover("https://i.scdn.co/image/own")));
    app.handle_api(header("pl3", Vec::new()));
    assert_eq!(
        shown(&app, "pl1"),
        ["https://mosaic.scdn.co/640/pl1"],
        "the library list's mosaic"
    );
    assert_eq!(
        shown(&app, "pl2"),
        ["https://i.scdn.co/image/own"],
        "a cover of its own stays"
    );
    assert!(shown(&app, "pl3").is_empty(), "nothing to take it from");

    // The list can arrive after the header: the page takes the cover
    // then, and one the header carried stays.
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Ok(crate::api::models::Page {
            items: vec![
                Playlist {
                    id: "pl2".into(),
                    images: cover("https://mosaic.scdn.co/640/pl2"),
                    ..Playlist::default()
                },
                Playlist {
                    id: "pl3".into(),
                    images: cover("https://mosaic.scdn.co/640/pl3"),
                    ..Playlist::default()
                },
            ],
            ..Default::default()
        }),
    });
    assert_eq!(shown(&app, "pl3"), ["https://mosaic.scdn.co/640/pl3"]);
    assert_eq!(shown(&app, "pl2"), ["https://i.scdn.co/image/own"]);
}

#[test]
fn soundcloud_save_commands_and_contains_do_not_touch_spotify_state() {
    let ctx = egui::Context::default();
    let mut app = test_app("soundcloud-source-guards");
    let uri = "soundcloud:track:123";
    app.saved.insert(uri.into(), true);
    assert_eq!(app.is_saved(uri), None);
    app.saved.clear();
    app.request_contains(vec![uri.into()]);
    assert!(app.saved_pending.is_empty());
    app.apply(Action::ToggleSaved(uri.into()), &ctx);
    app.apply(
        Action::SetSavedMany {
            uris: vec![uri.into()],
            saved: true,
        },
        &ctx,
    );
    assert!(app.saved.is_empty());
    assert!(app.saved_writes.is_empty());
    assert!(app.library.liked.items.is_empty());
    app.open_song_radio(
        uri,
        &Track {
            uri: uri.into(),
            ..Default::default()
        },
    );
    assert_ne!(app.page(), &Page::Radio(uri.into()));
    app.apply(
        Action::SetSavedMany {
            uris: vec![uri.into(), "spotify:track:123".into(), uri.into()],
            saved: true,
        },
        &ctx,
    );
    assert_eq!(app.saved_writes.len(), 1);
    assert_eq!(app.saved_writes.get("spotify:track:123"), Some(&true));
    app.track_cache.insert(
        "123".into(),
        Track {
            uri: "spotify:track:123".into(),
            ..Default::default()
        },
    );
    let mut now = app.cached_track_preview("spotify:track:123", 0).unwrap();
    now.uri = uri.into();
    now.id = Some("123".into());
    app.frame_now = Some(now);
    assert_eq!(app.now_playing_item().unwrap().uri(), uri);
    assert!(!app.can_use_spotify_outputs());
    app.apply(Action::Transfer("spotify-speaker".into()), &ctx);
    assert!(app.backend.take_transfer_requests().is_empty());
    assert!(app.selected_device.is_none());
    let mut spotify_now = app.frame_now.clone().unwrap();
    spotify_now.uri = "spotify:track:123".into();
    app.frame_now = Some(spotify_now);
    app.manual_queue.push(uri.into());
    assert!(!app.can_use_spotify_outputs());
    app.manual_queue.clear();
    app.queue = Loadable::Loaded(Queue {
        queue: vec![PlayableItem::Track(Track {
            uri: uri.into(),
            ..Default::default()
        })],
        ..Default::default()
    });
    assert!(!app.can_use_spotify_outputs());
    let mut track = Track {
        uri: uri.into(),
        ..Default::default()
    };
    track.external_urls.spotify = Some("https://soundcloud.com/u/song".into());
    let playlist = app.mixed_playlists.create("Mixed".into(), String::new());
    app.mixed_playlists
        .get_mut(&playlist)
        .unwrap()
        .entries
        .push(crate::mixed_playlists::Entry::new(&track));
    assert_eq!(
        app.soundcloud_link(uri).as_deref(),
        Some("https://soundcloud.com/u/song")
    );
    for action in [
        Action::CopyLink(uri.into()),
        Action::CopySongs(vec![PlayableItem::Track(track)]),
    ] {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.apply(action.clone(), ui.ctx())
        });
        output.textures_delta.clear();
        assert!(
            output
                .platform_output
                .commands
                .contains(&egui::OutputCommand::CopyText(
                    "https://soundcloud.com/u/song".into()
                ))
        );
    }
    app.apply(
        Action::Open(Page::Artist("soundcloud:user:123".into())),
        &ctx,
    );
    assert_eq!(app.page(), &Page::Artist("soundcloud:user:123".into()));
    assert!(!app.artist_pages.contains_key("123"));
    app.backend.shutdown();
}

#[test]
fn prerelease_answers_cannot_replace_newer_links_or_manual_navigation() {
    let mut app = test_app("prerelease-stale");
    let uri = "spotify:prerelease:0kRaNkRxpO16BjxJU0IQAL";
    let data = || {
        crate::prerelease::Prerelease::decode(include_bytes!("../../testdata/prerelease.pb"), uri)
            .unwrap()
    };
    app.user = Some(crate::api::models::User::default());
    app.pending_link = Some(uri.into());
    app.prerelease = Latest::awaiting(2);
    app.receive_prerelease(uri, 1, Ok(data()));
    assert!(app.album_pages.is_empty());
    assert_eq!(app.pending_link.as_deref(), Some(uri));
    app.open(Page::Home);
    app.receive_prerelease(uri, 2, Ok(data()));
    assert!(
        app.album_pages.is_empty(),
        "manual navigation cancels the external link"
    );
    app.pending_link = Some(uri.into());
    app.prerelease = Latest::awaiting(3);
    app.receive_prerelease(uri, 3, Ok(data()));
    assert_eq!(app.page(), &Page::Album("5BYKG4MHfySZthe2W6r7n4".into()));
    assert!(app.pending_link.is_none());
    assert!(
        app.album_pages["5BYKG4MHfySZthe2W6r7n4"]
            .prerelease
            .is_some()
    );
}

#[test]
fn uncertain_presave_does_not_claim_the_library_changed_or_replay() {
    let mut app = test_app("prerelease-presave");
    let uri = "spotify:prerelease:0kRaNkRxpO16BjxJU0IQAL";
    let mut data =
        crate::prerelease::Prerelease::decode(include_bytes!("../../testdata/prerelease.pb"), uri)
            .unwrap();
    data.saved = Some(true);
    data.saving = true;
    app.album_pages.insert(
        data.album.id.clone(),
        AlbumPage {
            generation: 7,
            prerelease: Some(data),
            ..Default::default()
        },
    );
    app.receive_prerelease_saved(
        "spotify:album:5BYKG4MHfySZthe2W6r7n4",
        true,
        6,
        Err("stale".into()),
    );
    assert!(
        app.album_pages["5BYKG4MHfySZthe2W6r7n4"]
            .prerelease
            .as_ref()
            .unwrap()
            .saving
    );
    app.receive_prerelease_saved(
        "spotify:album:5BYKG4MHfySZthe2W6r7n4",
        true,
        7,
        Err("confirmation timed out".into()),
    );
    let data = app.album_pages["5BYKG4MHfySZthe2W6r7n4"]
        .prerelease
        .as_ref()
        .unwrap();
    assert_eq!(data.saved, None);
    assert!(!data.saving);
    assert_eq!(data.save_error.as_deref(), Some("confirmation timed out"));
}

fn upcoming_release() -> crate::session_reads::Upcoming {
    crate::session_reads::Upcoming {
        uri: "spotify:prerelease:0kRaNkRxpO16BjxJU0IQAL".into(),
        album_uri: Some("spotify:album:5BYKG4MHfySZthe2W6r7n4".into()),
        name: "Grand Theft Auto VI: The Album".into(),
        release: Some(1_795_129_200),
        kind: Some("album".into()),
        saved: Some(false),
        ..Default::default()
    }
}

#[test]
fn an_artist_page_loads_its_upcoming_release_once() {
    let mut app = artist_page_app("artist-upcoming-load");
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.artist_pages.get_mut("art").unwrap().upcoming = Loadable::NotLoaded;
    app.ensure_loaded(Page::Artist("art".into()));
    let page = &app.artist_pages["art"];
    assert!(matches!(page.upcoming, Loadable::Loading));
    let generation = page.upcoming_generation;
    assert_ne!(generation, 0);
    app.receive_upcoming("art", generation, Ok(vec![upcoming_release()]));
    assert_eq!(app.artist_pages["art"].upcoming.get().unwrap().len(), 1);
    // An answer from another visit cannot replace this one.
    app.receive_upcoming("art", generation.wrapping_sub(1), Ok(Vec::new()));
    assert_eq!(app.artist_pages["art"].upcoming.get().unwrap().len(), 1);
    app.backend.shutdown();
}

#[test]
fn pre_saving_an_upcoming_release_is_optimistic_and_a_late_answer_cannot_undo_it() {
    let album = "spotify:album:5BYKG4MHfySZthe2W6r7n4";
    let mut app = artist_page_app("artist-upcoming-presave");
    app.local_ready = true;
    app.artist_pages.get_mut("art").unwrap().upcoming = Loadable::Loaded(vec![upcoming_release()]);
    let ctx = egui::Context::default();
    app.apply(
        Action::SetUpcomingSaved {
            album_uri: album.into(),
            saved: true,
        },
        &ctx,
    );
    let release = &app.artist_pages["art"].upcoming.get().unwrap()[0];
    assert_eq!(release.saved, Some(true), "shown pre-saved at once");
    assert!(release.saving);
    let generation = release.save_request.unwrap();

    // An answer from before the press, and one for another state, leave
    // what the listener did on screen.
    app.receive_prerelease_saved(album, true, generation.wrapping_sub(1), Err("stale".into()));
    assert_eq!(
        app.artist_pages["art"].upcoming.get().unwrap()[0].saved,
        Some(true)
    );
    app.receive_prerelease_saved(album, false, generation, Ok(()));
    let release = &app.artist_pages["art"].upcoming.get().unwrap()[0];
    assert_eq!(release.saved, Some(true));
    assert!(release.saving);

    app.receive_prerelease_saved(album, true, generation, Ok(()));
    let release = &app.artist_pages["art"].upcoming.get().unwrap()[0];
    assert_eq!(release.saved, Some(true));
    assert!(!release.saving);
    assert!(release.save_error.is_none());

    // Pressing again removes the pre-save, shown at once too.
    app.apply(
        Action::SetUpcomingSaved {
            album_uri: album.into(),
            saved: false,
        },
        &ctx,
    );
    let release = &app.artist_pages["art"].upcoming.get().unwrap()[0];
    assert_eq!(release.saved, Some(false));
    assert!(release.saving);
    app.receive_prerelease_saved(
        album,
        false,
        release.save_request.unwrap(),
        Err("timeout".into()),
    );
    let release = &app.artist_pages["art"].upcoming.get().unwrap()[0];
    assert_eq!(release.saved, None, "unknown rather than a guessed state");
    assert!(!release.saving);
    assert_eq!(release.save_error.as_deref(), Some("timeout"));
    app.backend.shutdown();
}

#[test]
fn history_and_logout_cancel_pending_prerelease_navigation() {
    let mut app = test_app("prerelease-history");
    let uri = "spotify:prerelease:0kRaNkRxpO16BjxJU0IQAL";
    app.user = Some(crate::api::models::User::default());
    app.open(Page::Search);
    let ctx = egui::Context::default();
    for (action, generation) in [(Action::Back, 1), (Action::Forward, 2)] {
        app.pending_link = Some(uri.into());
        app.prerelease = Latest::awaiting(generation);
        app.apply(action, &ctx);
        let page = app.page().clone();
        let data = crate::prerelease::Prerelease::decode(
            include_bytes!("../../testdata/prerelease.pb"),
            uri,
        )
        .unwrap();
        app.receive_prerelease(uri, generation, Ok(data));
        assert_eq!(app.page(), &page);
        assert!(app.album_pages.is_empty());
    }
    app.pending_link = Some(uri.into());
    app.prerelease = Latest::awaiting(3);
    app.reset_data();
    let data =
        crate::prerelease::Prerelease::decode(include_bytes!("../../testdata/prerelease.pb"), uri)
            .unwrap();
    app.receive_prerelease(uri, 3, Ok(data));
    assert!(app.album_pages.is_empty());
}

#[test]
fn cold_prerelease_link_waits_for_backend_playback_restore_once() {
    let mut app = test_app("prerelease-cold-start");
    let uri = "spotify:prerelease:0kRaNkRxpO16BjxJU0IQAL";
    app.user = Some(crate::api::models::User::default());
    app.local_playback = LocalPlayback::Unavailable;
    app.pending_link = Some(uri.into());
    app.open_pending_link();
    assert_eq!(app.pending_link.as_deref(), Some(uri));
    let request = app.prerelease;
    assert!(request.is_open());
    app.open_pending_link();
    assert_eq!(app.prerelease, request);
    app.handle_playback(LocalPlayback::Ready {
        device_id: "local".into(),
    });
    app.open_pending_link();
    assert_eq!(
        app.prerelease, request,
        "readiness must not duplicate the queued request"
    );
}

#[test]
fn generic_album_playback_excludes_unreleased_preview_rows() {
    let mut app = test_app("prerelease-playable-context");
    let uri = "spotify:prerelease:0kRaNkRxpO16BjxJU0IQAL";
    let mut data =
        crate::prerelease::Prerelease::decode(include_bytes!("../../testdata/prerelease.pb"), uri)
            .unwrap();
    let body = serde_json::from_str(include_str!("../../testdata/prerelease-album.json")).unwrap();
    let (tracks, _) = data.album_preview(&body).unwrap();
    data.tracks = tracks;
    let expected: Vec<_> = data
        .tracks
        .iter()
        .flatten()
        .filter(|track| track.is_playable == Some(true))
        .map(|track| track.uri.clone())
        .collect();
    app.user = Some(crate::api::models::User::default());
    app.pending_link = Some(uri.into());
    app.prerelease = Latest::awaiting(1);
    let album_uri = data.album.uri.clone();
    app.receive_prerelease(uri, 1, Ok(data));
    assert_eq!(app.context_track_uris(&album_uri), Some(expected.clone()));
    assert!(
        app.album_pages["5BYKG4MHfySZthe2W6r7n4"]
            .prerelease
            .as_ref()
            .unwrap()
            .tracks
            .len()
            > expected.len()
    );
    app.handle_api(ApiResponse::Album {
        id: "5BYKG4MHfySZthe2W6r7n4".into(),
        result: Ok(crate::api::models::Album {
            tracks: Some(crate::api::models::Page {
                items: vec![crate::api::models::Track {
                    uri: "spotify:track:unavailable".into(),
                    is_playable: Some(false),
                    ..Default::default()
                }],
                total: 1,
                ..Default::default()
            }),
            ..Default::default()
        }),
    });
    assert_eq!(
        app.context_track_uris(&album_uri),
        Some(expected),
        "a late generic header cannot restore hidden playback rows"
    );
}

#[test]
fn known_albums_include_liked_and_playlist_tracks() {
    let mut app = test_app("known-track-albums");
    let album = |id: &str| Album {
        id: id.to_string(),
        ..Default::default()
    };
    app.library.liked.items.push(SavedTrack {
        track: Track {
            album: Some(album("liked-album")),
            ..Default::default()
        },
        ..Default::default()
    });
    app.playlist_pages.insert(
        "playlist".to_string(),
        PlaylistPage {
            items: PagedList {
                items: vec![PlaylistItem {
                    item: Some(PlayableItem::Track(Track {
                        album: Some(album("playlist-album")),
                        ..Default::default()
                    })),
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        },
    );

    assert_eq!(app.known_album("liked-album").unwrap().id, "liked-album");
    assert_eq!(
        app.known_album("playlist-album").unwrap().id,
        "playlist-album"
    );
    app.backend.shutdown();
}

#[test]
fn known_shows_include_saved_and_search_episodes() {
    let mut app = test_app("known-episode-shows");
    let show = |id: &str| Show {
        id: id.to_string(),
        ..Default::default()
    };
    app.library.episodes.items.push(SavedEpisode {
        episode: Episode {
            show: Some(show("saved-show")),
            ..Default::default()
        },
        ..Default::default()
    });
    app.search.results = Loadable::Loaded(SearchResults {
        episodes: Some(ApiPage {
            items: vec![Episode {
                show: Some(show("search-show")),
                ..Default::default()
            }],
            ..Default::default()
        }),
        ..Default::default()
    });

    assert_eq!(app.known_show("saved-show").unwrap().id, "saved-show");
    assert_eq!(app.known_show("search-show").unwrap().id, "search-show");
    app.backend.shutdown();
}

fn seed_playlist(app: &mut App, id: &str) {
    app.playlist_pages
        .insert(id.to_string(), PlaylistPage::default());
    app.open(Page::Playlist(id.to_string()));
    std::thread::sleep(Duration::from_millis(1));
}

fn store_track(app: &mut App, id: &str) {
    app.track_cache.insert(
        id.to_string(),
        Track {
            id: Some(id.to_string()),
            uri: format!("spotify:track:{id}"),
            ..Track::default()
        },
    );
}

#[test]
fn precise_album_types_are_requested_only_for_web_singles_and_once_per_uri() {
    use crate::api::models::{Page as ApiPage, SavedAlbum};

    let mut app = headless_app();
    app.backend.set_offline(true);
    let first = web_album("spotify:album:first", "single", Some("single"));
    let second = web_album("spotify:album:second", "single", Some("single"));
    let detail = web_album("spotify:album:detail", "single", None);
    let album = web_album("spotify:album:album", "album", Some("album"));
    let compilation = web_album(
        "spotify:album:compilation",
        "compilation",
        Some("compilation"),
    );
    let appears_on = web_album("spotify:album:appears", "single", Some("appears_on"));

    app.handle_api(ApiResponse::SavedAlbums {
        offset: 0,
        result: Ok(ApiPage {
            items: vec![
                SavedAlbum {
                    album: first.clone(),
                    ..SavedAlbum::default()
                },
                SavedAlbum {
                    album: compilation,
                    ..SavedAlbum::default()
                },
                SavedAlbum {
                    album,
                    ..SavedAlbum::default()
                },
            ],
            ..ApiPage::default()
        }),
    });
    assert_eq!(
        app.backend.take_album_type_requests(),
        vec![vec![first.uri.clone()]]
    );

    app.artist_pages
        .insert("artist".into(), ArtistPage::default());
    app.handle_api(ApiResponse::ArtistAlbums {
        id: "artist".into(),
        groups: "album,single,compilation,appears_on".into(),
        offset: 0,
        result: Ok(ApiPage {
            items: vec![first, second.clone(), appears_on],
            ..ApiPage::default()
        }),
    });
    assert_eq!(
        app.backend.take_album_type_requests(),
        vec![vec![second.uri.clone()]]
    );

    app.album_pages
        .insert(detail.id.clone(), AlbumPage::default());
    app.handle_api(ApiResponse::Album {
        id: detail.id.clone(),
        result: Ok(detail.clone()),
    });
    assert_eq!(
        app.backend.take_album_type_requests(),
        vec![vec![detail.uri.clone()]]
    );

    app.handle_api(ApiResponse::Album {
        id: detail.id.clone(),
        result: Ok(detail),
    });
    assert!(app.backend.take_album_type_requests().is_empty());
}

#[test]
fn precise_ep_confirmation_preserves_fallback_and_web_kind_precedence() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let ep = web_album("spotify:album:ep", "single", Some("single"));
    let failed = web_album("spotify:album:failed", "single", Some("single"));
    let timed_out = web_album("spotify:album:timeout", "single", Some("single"));
    let regular = web_album("spotify:album:regular", "single", Some("single"));

    app.request_album_types([&ep, &failed, &timed_out, &regular]);
    let _ = app.backend.take_album_type_requests();
    app.handle_backend_events(vec![
        Event::AlbumType {
            uri: ep.uri.clone(),
            result: Ok(true),
        },
        Event::AlbumType {
            uri: failed.uri.clone(),
            result: Err("unavailable".into()),
        },
        Event::AlbumType {
            uri: timed_out.uri.clone(),
            result: Err("album metadata timed out".into()),
        },
        Event::AlbumType {
            uri: regular.uri.clone(),
            result: Ok(false),
        },
    ]);

    assert_eq!(app.album_kind_label(&ep), "EP");
    assert_eq!(app.album_kind_label(&failed), "Single");
    assert_eq!(app.album_kind_label(&timed_out), "Single");
    assert_eq!(app.album_kind_label(&regular), "Single");
    let appears_on = web_album(&ep.uri, "single", Some("appears_on"));
    let compilation = web_album(&ep.uri, "single", Some("compilation"));
    let album = web_album(&ep.uri, "single", Some("album"));
    assert_eq!(app.album_kind_label(&appears_on), "Appears On");
    assert_eq!(app.album_kind_label(&compilation), "Compilation");
    assert_eq!(app.album_kind_label(&album), "Album");

    app.request_album_types([&failed, &timed_out]);
    assert!(
        app.backend.take_album_type_requests().is_empty(),
        "failed lookups are terminal for this session"
    );

    app.handle_auth(AuthStatus::SignedOut);
    assert_eq!(app.album_kind_label(&ep), "Single");
    app.handle_auth(AuthStatus::Connected {
        username: "next-session".into(),
    });
    app.request_album_types([&ep]);
    assert_eq!(app.backend.take_album_type_requests(), vec![vec![ep.uri]]);
}

#[test]
fn page_cache_stays_bounded_when_history_is_long() {
    let mut app = headless_app();
    for i in 0..20 {
        seed_playlist(&mut app, &format!("pl{i}"));
    }
    assert!(
        app.playlist_pages.len() <= 12,
        "history must not protect more pages than the cap: {}",
        app.playlist_pages.len()
    );
    assert!(
        app.playlist_pages.contains_key("pl19"),
        "the open page stays"
    );
    assert!(
        !app.playlist_pages.contains_key("pl0"),
        "the oldest page is dropped"
    );
}

#[test]
fn navigating_past_the_cache_limit_keeps_edits_until_every_write_and_snapshot_is_confirmed() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_pages.insert(
        "edited".into(),
        PlaylistPage {
            playlist: Loadable::Loaded(Playlist {
                id: "edited".into(),
                snapshot_id: Some("old".into()),
                items_count: Some(TrackCount { total: 1 }),
                ..Default::default()
            }),
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:first")],
                total: Some(1),
                next_offset: None,
                loaded_once: true,
                ..Default::default()
            },
            cache_checked: true,
            ..Default::default()
        },
    );
    app.open(Page::Playlist("edited".into()));
    for uri in ["spotify:track:second", "spotify:track:third"] {
        app.apply(
            Action::ConfirmAddToPlaylist {
                position: None,
                playlist_id: "edited".into(),
                playlist_name: "Edited".into(),
                items: vec![cached_playlist_row(uri).playable().unwrap().clone()],
            },
            &egui::Context::default(),
        );
    }
    assert_eq!(app.playlist_pages["edited"].pending_writes, 2);
    for i in 0..25 {
        seed_playlist(&mut app, &format!("other-{i}"));
    }
    app.open(Page::Playlist("edited".into()));
    let rows = |app: &App| {
        app.playlist_pages["edited"]
            .items
            .items
            .iter()
            .filter_map(|item| item.playable().map(|item| item.uri().to_string()))
            .collect::<Vec<_>>()
    };
    let expected = [
        "spotify:track:first",
        "spotify:track:second",
        "spotify:track:third",
    ];
    assert_eq!(rows(&app), expected);
    app.handle_api(ApiResponse::PlaylistItemsChanged {
        id: "edited".into(),
        message: String::new(),
        result: Ok(Some("first-write".into())),
    });
    let generation = app.playlist_pages["edited"].generation;
    let metadata = |snapshot: &str| ApiResponse::Playlist {
        id: "edited".into(),
        generation,
        result: Ok(Playlist {
            id: "edited".into(),
            snapshot_id: Some(snapshot.into()),
            items_count: Some(TrackCount { total: 3 }),
            ..Default::default()
        }),
    };
    app.handle_api(metadata("first-write"));
    assert_eq!(app.playlist_pages["edited"].pending_writes, 1);
    assert_eq!(
        app.playlist_pages["edited"].optimistic_snapshot.as_deref(),
        Some("first-write"),
        "metadata cannot confirm the page while another write is pending"
    );
    for i in 25..50 {
        seed_playlist(&mut app, &format!("other-{i}"));
    }
    assert_eq!(rows(&app), expected, "one write is still pending");
    app.handle_api(ApiResponse::PlaylistItemsChanged {
        id: "edited".into(),
        message: String::new(),
        result: Ok(Some("second-write".into())),
    });
    app.handle_api(metadata("first-write"));
    for i in 50..75 {
        seed_playlist(&mut app, &format!("other-{i}"));
    }
    app.open(Page::Playlist("edited".into()));
    assert_eq!(
        rows(&app),
        expected,
        "lagging metadata cannot lose the edit"
    );
    app.handle_api(metadata("second-write"));
    for i in 75..100 {
        seed_playlist(&mut app, &format!("other-{i}"));
    }
    assert!(
        !app.playlist_pages.contains_key("edited"),
        "confirmed edits stop protecting an old page"
    );
    assert!(app.playlist_pages.len() <= 12);
}

#[test]
fn going_back_refreshes_page_recency() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    for i in 0..12 {
        seed_playlist(&mut app, &format!("pl{i}"));
    }
    for _ in 0..11 {
        app.apply(Action::Back, &ctx);
    }
    assert_eq!(app.page(), &Page::Playlist("pl0".into()));
    seed_playlist(&mut app, "pl12");
    assert!(
        app.playlist_pages.contains_key("pl0"),
        "a playlist revisited through Back must not be the oldest"
    );
    assert!(
        !app.playlist_pages.contains_key("pl11"),
        "the page left behind by history is the one that goes"
    );
}

#[test]
fn page_cache_trims_data_that_arrives_after_navigation() {
    let mut app = headless_app();
    for i in 0..12 {
        seed_playlist(&mut app, &format!("pl{i}"));
    }
    app.open(Page::Playlist("current".into()));
    app.playlist_pages
        .insert("current".into(), PlaylistPage::default());
    app.playlist_pages
        .insert("late".into(), PlaylistPage::default());
    app.evict_stale_pages();
    assert!(app.playlist_pages.len() <= 12);
    assert!(app.playlist_pages.contains_key("current"));
    assert!(
        !app.playlist_pages.contains_key("late"),
        "a page that arrived after browsing still counts toward the cap"
    );
}

/// Play counts are asked for once, shown once they arrive, and a read
/// that failed is not asked again on every frame.
#[test]
fn play_counts_are_asked_once_and_shown_once_answered() {
    let mut app = headless_app();
    let album = "spotify:album:a";
    app.network_reachable = true;
    app.local_ready = false;
    app.request_play_counts(album);
    assert_eq!(app.play_count_reads.get(album), None);

    app.local_ready = true;
    app.request_play_counts(album);
    assert_eq!(app.play_count_reads.get(album), Some(&PlayCountRead::Asked));
    assert!(!app.has_play_counts(album));

    app.receive_play_counts(album.into(), Err("unavailable".into()));
    app.request_play_counts(album);
    assert!(matches!(
        app.play_count_reads.get(album),
        Some(PlayCountRead::Failed(_))
    ));
    assert!(!app.has_play_counts(album));

    app.receive_play_counts(
        album.into(),
        Ok(HashMap::from([("spotify:track:t".to_string(), 5)])),
    );
    assert!(app.has_play_counts(album));
    assert_eq!(app.play_counts.get("spotify:track:t"), Some(&5));

    // An answer with no counts shows no column.
    app.receive_play_counts("spotify:artist:b".into(), Ok(HashMap::new()));
    assert!(!app.has_play_counts("spotify:artist:b"));
}

#[test]
fn reset_data_drops_table_row_caches() {
    let mut app = headless_app();
    crate::ui::collection::cached_table_items(&mut app, Page::LikedSongs, 0, 0, 0, || {
        vec![(
            PlayableItem::Track(Track {
                name: "Hold".into(),
                uri: "spotify:track:hold".into(),
                ..Track::default()
            }),
            None,
            None,
        )]
    });
    assert!(!app.table_rows.is_empty());
    app.reset_data();
    assert!(app.table_rows.is_empty());
    crate::ui::collection::cached_table_items(&mut app, Page::LikedSongs, 0, 0, 0, || {
        vec![(
            PlayableItem::Track(Track {
                name: "Fresh".into(),
                uri: "spotify:track:fresh".into(),
                ..Track::default()
            }),
            None,
            None,
        )]
    });
    let name = app.table_rows[&Page::LikedSongs].items[0].0.name();
    assert_eq!(
        name, "Fresh",
        "reused revision 0 must not keep the old rows"
    );
}

#[test]
fn track_cache_is_an_lru_of_eight_hundred() {
    let mut app = headless_app();
    for i in 0..900 {
        store_track(&mut app, &format!("t{i}"));
    }
    for i in 100..900 {
        let _ = app.read_cached_track(&format!("t{i}"));
    }
    app.evict_stale_pages();
    assert_eq!(app.track_cache.len(), 800);
    assert!(
        app.track_cache.contains_key("t899"),
        "a cache hit must keep that track"
    );
    assert!(!app.track_cache.contains_key("t0"));
}

#[test]
fn reset_data_clears_cache_recency() {
    let mut app = headless_app();
    seed_playlist(&mut app, "pl0");
    store_track(&mut app, "t0");
    let _ = app.read_cached_track("t0");
    assert!(!app.page_used.is_empty());
    assert!(!app.track_used.is_empty());
    app.reset_data();
    assert!(app.page_used.is_empty());
    assert!(app.track_used.is_empty());
}

#[test]
fn stepping_resume_keeps_a_cached_preview() {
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
    let mut app = headless_app();
    let ctx = egui::Context::default();
    store_track(&mut app, "one");
    store_track(&mut app, "two");
    for i in 0..798 {
        store_track(&mut app, &format!("old{i}"));
        let _ = app.read_cached_track(&format!("old{i}"));
    }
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
    app.apply(Action::Next, &ctx);
    assert_eq!(app.resume_track.as_deref(), Some("spotify:track:two"));
    store_track(&mut app, "overflow");
    let _ = app.read_cached_track("overflow");
    app.evict_stale_pages();
    assert!(
        app.track_cache.contains_key("two"),
        "a cache hit while stepping resume must keep the song just previewed"
    );
    assert!(
        !app.track_cache.contains_key("one"),
        "the song left behind can go"
    );
}

#[test]
fn requesting_a_cached_resume_track_keeps_it() {
    let mut app = headless_app();
    store_track(&mut app, "resume");
    store_track(&mut app, "decoy");
    for i in 0..798 {
        store_track(&mut app, &format!("old{i}"));
        let _ = app.read_cached_track(&format!("old{i}"));
    }
    app.resume_track = Some("spotify:track:resume".into());
    app.request_resume_track();
    store_track(&mut app, "overflow");
    let _ = app.read_cached_track("overflow");
    app.evict_stale_pages();
    assert!(
        app.track_cache.contains_key("resume"),
        "a cache hit on the resume URI must keep that track"
    );
    assert!(
        !app.track_cache.contains_key("decoy"),
        "an untouched cached track can go"
    );
}

#[test]
fn evict_stale_pages_drops_table_row_copies() {
    let mut app = headless_app();
    for i in 0..12 {
        seed_playlist(&mut app, &format!("pl{i}"));
    }
    crate::ui::collection::cached_table_items(
        &mut app,
        Page::Playlist("pl0".into()),
        0,
        0,
        0,
        || {
            vec![(
                PlayableItem::Track(Track {
                    name: "Old".into(),
                    uri: "spotify:track:old".into(),
                    ..Track::default()
                }),
                None,
                None,
            )]
        },
    );
    assert!(app.table_rows.contains_key(&Page::Playlist("pl0".into())));
    seed_playlist(&mut app, "pl12");
    assert!(
        !app.playlist_pages.contains_key("pl0"),
        "the oldest playlist page is dropped"
    );
    assert!(
        !app.table_rows.contains_key(&Page::Playlist("pl0".into())),
        "its table-row copy must go with it"
    );
}

/// SoundCloud and YouTube pages are held to a size like the others: the
/// least recently used go, never the open page or the playing context.
#[test]
fn evict_stale_pages_drops_old_soundcloud_pages_but_not_the_open_or_playing_one() {
    let mut app = headless_app();
    let base = Instant::now();
    let uri = |i: u64| format!("soundcloud:playlist:{i}");
    for i in 0..12 {
        app.soundcloud_pages
            .insert(uri(i), crate::model::SoundCloudPage::default());
        app.page_used
            .insert(Page::SoundCloud(uri(i)), base + Duration::from_millis(i));
    }
    // The oldest two are the open page and the playing context.
    app.history.push(Page::SoundCloud(uri(0)));
    app.history_index = app.history.len() - 1;
    app.holds.assumed_context.set(AssumedContext {
        uri: uri(1),
        shuffle: None,
    });
    app.evict_stale_pages();
    assert_eq!(app.soundcloud_pages.len(), 8);
    assert!(app.soundcloud_pages.contains_key(&uri(0)), "the open page");
    assert!(
        app.soundcloud_pages.contains_key(&uri(1)),
        "the playing one"
    );
    for i in 2..6 {
        assert!(!app.soundcloud_pages.contains_key(&uri(i)), "{i} is oldest");
        assert!(!app.page_used.contains_key(&Page::SoundCloud(uri(i))));
    }
    for i in 6..12 {
        assert!(app.soundcloud_pages.contains_key(&uri(i)), "{i} is recent");
    }
    app.backend.shutdown();
}

/// A SoundCloud or YouTube page still loading is kept: dropped, it
/// would start over and set its own answer aside as stale.
#[test]
fn evict_stale_pages_keeps_a_soundcloud_page_that_is_still_loading() {
    let mut app = headless_app();
    let base = Instant::now();
    let uri = |i: u64| format!("soundcloud:playlist:{i}");
    for i in 0..12 {
        app.soundcloud_pages
            .insert(uri(i), crate::model::SoundCloudPage::default());
        app.page_used
            .insert(Page::SoundCloud(uri(i)), base + Duration::from_millis(i));
    }
    for i in [0, 1] {
        let page = app.soundcloud_pages.get_mut(&uri(i)).unwrap();
        page.loading = true;
        page.generation = 7;
    }
    app.evict_stale_pages();
    assert_eq!(app.soundcloud_pages.len(), 8);
    for i in [0, 1] {
        let page = &app.soundcloud_pages[&uri(i)];
        assert!(page.loading, "{i} is still loading");
        assert_eq!(page.generation, 7, "{i} keeps its load");
        assert!(app.page_used.contains_key(&Page::SoundCloud(uri(i))));
    }
    for i in 2..6 {
        assert!(!app.soundcloud_pages.contains_key(&uri(i)), "{i} is oldest");
    }
    for i in 6..12 {
        assert!(app.soundcloud_pages.contains_key(&uri(i)), "{i} is recent");
    }
    app.backend.shutdown();
}

/// The covers' colours only ever grew. They are held to a size, the
/// longest unused going first, never the playing cover's.
#[test]
fn evict_stale_pages_holds_cover_colours_to_a_size_longest_unused_first() {
    let mut app = headless_app();
    let art = |i: usize| format!("https://art.example/{i:04}");
    // Read newest name first, so the order of use is not the order of
    // the names.
    for i in (0..520).rev() {
        app.art_palettes.insert(art(i), vec![[1, 2, 3]]);
        app.note_art_palette_use(&art(i));
        app.accents.insert(art(i), egui::Color32::WHITE);
    }
    // A cover shown again is the most recently used.
    assert_eq!(app.tint_for(Some(&art(515))), Some(egui::Color32::WHITE));
    // The playing cover is among the longest unused.
    app.local_ready = true;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        art_url: Some(art(518)),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.evict_stale_pages();
    assert_eq!(app.art_palettes.len(), 512);
    assert!(
        app.art_palettes.contains_key(&art(518)),
        "the playing cover"
    );
    assert!(app.now_playing_palette().is_some());
    assert!(app.art_palettes.contains_key(&art(515)), "shown again");
    for i in [519, 517, 516, 514, 513, 512, 511, 510] {
        assert!(!app.art_palettes.contains_key(&art(i)), "{i} is unused");
        assert!(!app.art_palette_seen.contains_key(&art(i)));
        assert!(
            !app.accents.contains_key(&art(i)),
            "a tint goes with its palette, so both are read again"
        );
    }
    for i in 0..510 {
        assert!(app.art_palettes.contains_key(&art(i)), "{i} is recent");
    }
    app.backend.shutdown();
}

#[test]
fn playlist_row_cache_extends_without_cloning_old_rows_or_losing_null_slots() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_pages.insert(
        "rows".into(),
        PlaylistPage {
            items: PagedList {
                items: vec![
                    cached_playlist_row("spotify:track:first"),
                    Default::default(),
                ],
                total: Some(100),
                next_offset: Some(2),
                loaded_once: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let cached = |app: &mut App| {
        let page = app.playlist_pages.remove("rows").unwrap();
        let result = crate::ui::collection::playlist_cached_table_items(
            app,
            "rows",
            page.generation,
            &page.items,
            None,
            "",
        );
        app.playlist_pages.insert("rows".into(), page);
        result
    };
    let (rows, positions, _) = cached(&mut app);
    assert_eq!(positions.as_slice(), [0]);
    let old_rows = Arc::as_ptr(&rows);
    let old_positions = Arc::as_ptr(&positions);
    drop(rows);
    drop(positions);

    app.handle_api(ApiResponse::PlaylistItems {
        id: "rows".into(),
        offset: 2,
        generation: 0,
        result: Ok(crate::api::models::Page {
            items: vec![
                cached_playlist_row("spotify:track:second"),
                Default::default(),
            ],
            total: 100,
            limit: 2,
            offset: 2,
            next: Some("next".into()),
        }),
    });
    let (rows, positions, _) = cached(&mut app);
    assert_eq!(Arc::as_ptr(&rows), old_rows, "old rows were rebuilt");
    assert_eq!(Arc::as_ptr(&positions), old_positions);
    assert_eq!(positions.as_slice(), [0, 2]);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].0.uri(), "spotify:track:second");
}

#[test]
fn playlist_row_cache_rebuilds_for_edits_refreshes_and_window_jumps() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_pages.insert(
        "rows".into(),
        PlaylistPage {
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:first")],
                total: Some(100),
                next_offset: Some(1),
                loaded_once: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let cached = |app: &mut App, owner_name: &str| {
        let page = app.playlist_pages.remove("rows").unwrap();
        let result = crate::ui::collection::playlist_cached_table_items(
            app,
            "rows",
            page.generation,
            &page.items,
            None,
            owner_name,
        );
        app.playlist_pages.insert("rows".into(), page);
        result
    };
    let (rows, _, _) = cached(&mut app, "");
    let first = Arc::as_ptr(&rows);
    drop(rows);

    let (rows, _, _) = cached(&mut app, "renamed owner");
    assert_ne!(Arc::as_ptr(&rows), first);
    let first = Arc::as_ptr(&rows);
    drop(rows);

    let page = app.playlist_pages.get_mut("rows").unwrap();
    page.items
        .items
        .insert(0, cached_playlist_row("spotify:track:added"));
    page.items.revision += 1;
    let (rows, positions, _) = cached(&mut app, "renamed owner");
    assert_ne!(Arc::as_ptr(&rows), first);
    assert_eq!(rows[0].0.uri(), "spotify:track:added");
    assert_eq!(positions.as_slice(), [0, 1]);
    drop(rows);
    drop(positions);

    app.handle_api(ApiResponse::PlaylistItems {
        id: "rows".into(),
        offset: 0,
        generation: 0,
        result: Ok(crate::api::models::Page {
            items: vec![cached_playlist_row("spotify:track:refreshed")],
            total: 100,
            limit: 1,
            offset: 0,
            next: Some("next".into()),
        }),
    });
    let (rows, positions, _) = cached(&mut app, "renamed owner");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0.uri(), "spotify:track:refreshed");
    assert_eq!(positions.as_slice(), [0]);
    drop(rows);
    drop(positions);

    app.playlist_pages
        .get_mut("rows")
        .unwrap()
        .items
        .window_request = Some(50);
    app.handle_api(ApiResponse::PlaylistItems {
        id: "rows".into(),
        offset: 50,
        generation: 0,
        result: Ok(crate::api::models::Page {
            items: vec![cached_playlist_row("spotify:track:window")],
            total: 100,
            limit: 1,
            offset: 50,
            next: Some("next".into()),
        }),
    });
    let (rows, positions, _) = cached(&mut app, "renamed owner");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0.uri(), "spotify:track:window");
    assert_eq!(positions.as_slice(), [0]);
}

#[test]
fn changing_playlist_items_keeps_the_library_visible() {
    let mut app = headless_app();
    app.library.playlists = Loadable::Loaded(vec![
        Playlist {
            id: "changed".into(),
            snapshot_id: Some("old".into()),
            ..Default::default()
        },
        Playlist {
            id: "untouched".into(),
            snapshot_id: Some("same".into()),
            ..Default::default()
        },
    ]);
    app.playlist_pages.insert(
        "changed".into(),
        PlaylistPage {
            playlist: Loadable::Loaded(Playlist {
                id: "changed".into(),
                snapshot_id: Some("old".into()),
                ..Default::default()
            }),
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:held")],
                total: Some(1),
                next_offset: None,
                loaded_once: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );

    app.handle_api(ApiResponse::PlaylistItemsChanged {
        id: "changed".into(),
        message: "Added to Playlist".into(),
        result: Ok(Some("new".into())),
    });

    let playlists = app
        .library
        .playlists
        .get()
        .expect("the loaded library stays on screen");
    assert_eq!(playlists.len(), 2);
    assert_eq!(playlists[0].snapshot_id.as_deref(), Some("new"));
    assert_eq!(playlists[1].snapshot_id.as_deref(), Some("same"));
    let open = app.playlist_pages["changed"]
        .playlist
        .get()
        .expect("the playlist page");
    assert_eq!(open.snapshot_id.as_deref(), Some("new"));
    assert_eq!(
        app.playlist_pages["changed"].items.items.len(),
        1,
        "a successful write does not throw away the loaded playlist"
    );
}

#[test]
fn a_known_duplicate_opens_the_dialog_without_a_spotify_scan() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let honey = cached_playlist_row("spotify:track:honey");
    app.playlist_pages.insert(
        "best".into(),
        PlaylistPage {
            items: PagedList {
                items: vec![honey.clone()],
                total: Some(1),
                next_offset: None,
                loaded_once: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );

    app.apply(
        Action::AddToPlaylist {
            playlist_id: "best".into(),
            playlist_name: "The best music ever".into(),
            items: vec![honey.playable().unwrap().clone()],
        },
        &egui::Context::default(),
    );

    assert!(!app.playlist_busy, "there is no duplicate scan to wait for");
    assert!(matches!(
        app.dialog,
        Some(Dialog::ConfirmPlaylistDuplicates {
            ref duplicate_uris,
            ..
        }) if duplicate_uris == &["spotify:track:honey"]
    ));
}

#[test]
fn adding_to_a_loaded_playlist_is_immediate_and_keeps_its_cache() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    app.library.playlists = Loadable::Loaded(vec![Playlist {
        id: "best".into(),
        snapshot_id: Some("old".into()),
        items_count: Some(TrackCount { total: 1 }),
        ..Default::default()
    }]);
    app.playlist_pages.insert(
        "best".into(),
        PlaylistPage {
            generation: 7,
            items_generation: 7,
            playlist: Loadable::Loaded(Playlist {
                id: "best".into(),
                snapshot_id: Some("old".into()),
                items_count: Some(TrackCount { total: 1 }),
                ..Default::default()
            }),
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:one")],
                total: Some(1),
                next_offset: None,
                loaded_once: true,
                ..Default::default()
            },
            cache_checked: true,
            cache_saved_through: Some(1),
            ..Default::default()
        },
    );
    let added = cached_playlist_row("spotify:track:honey")
        .playable()
        .unwrap()
        .clone();

    app.apply(
        Action::ConfirmAddToPlaylist {
            position: None,
            playlist_id: "best".into(),
            playlist_name: "The best music ever".into(),
            items: vec![added],
        },
        &egui::Context::default(),
    );

    let page = &app.playlist_pages["best"];
    assert_eq!(page.items.items.len(), 2, "the new row is shown at once");
    assert_eq!(page.items.total, Some(2));
    assert_eq!(page.items.next_offset, None);
    assert_eq!(
        page.items.items[0].playable().map(PlayableItem::uri),
        Some("spotify:track:one"),
        "the held rows are not discarded"
    );
    assert!(page.local_additions.contains("spotify:track:honey"));
    assert_eq!(page.cache_saved_through, None);

    app.handle_api(ApiResponse::PlaylistItemsChanged {
        id: "best".into(),
        message: "Added to The best music ever".into(),
        result: Ok(Some("new".into())),
    });

    let page = &app.playlist_pages["best"];
    assert_eq!(page.items.items.len(), 2);
    assert_eq!(
        page.playlist
            .get()
            .and_then(|playlist| playlist.snapshot_id.as_deref()),
        Some("new")
    );
    assert_eq!(page.cache_saved_through, None);
    assert!(page.cache_write_pending.is_some());
    let generation = page.generation;
    app.receive_playlist_cache_stored("alice", "best", generation, "new", true);
    assert_eq!(app.playlist_pages["best"].cache_saved_through, Some(2));
    assert_eq!(app.library.playlists.get().unwrap()[0].track_total(), 2);
}

#[test]
fn confirmed_playlist_edit_waits_for_old_checkpoint_then_saves_new_snapshot() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    app.playlist_pages.insert(
        "best".into(),
        PlaylistPage {
            generation: 7,
            items_generation: 7,
            playlist: Loadable::Loaded(Playlist {
                id: "best".into(),
                snapshot_id: Some("old".into()),
                items_count: Some(TrackCount { total: 1 }),
                ..Default::default()
            }),
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:one")],
                total: Some(1),
                next_offset: None,
                loaded_once: true,
                ..Default::default()
            },
            cache_checked: true,
            ..Default::default()
        },
    );
    app.checkpoint_playlist_cache("best");
    let old_generation = app.playlist_pages["best"].generation;
    assert_eq!(
        app.playlist_pages["best"]
            .cache_write_pending
            .as_ref()
            .map(|write| write.snapshot.as_str()),
        Some("old")
    );

    let added = cached_playlist_row("spotify:track:honey")
        .playable()
        .unwrap()
        .clone();
    app.apply(
        Action::ConfirmAddToPlaylist {
            position: None,
            playlist_id: "best".into(),
            playlist_name: "The best music ever".into(),
            items: vec![added],
        },
        &egui::Context::default(),
    );
    app.handle_api(ApiResponse::PlaylistItemsChanged {
        id: "best".into(),
        message: String::new(),
        result: Ok(Some("new".into())),
    });
    assert_eq!(
        app.playlist_pages["best"]
            .cache_write_pending
            .as_ref()
            .map(|write| write.snapshot.as_str()),
        Some("old"),
        "the confirmed edit must wait for the older disk write"
    );

    app.receive_playlist_cache_stored("alice", "best", old_generation, "old", true);
    let page = &app.playlist_pages["best"];
    assert_eq!(page.items.items.len(), 2);
    assert_eq!(page.cache_saved_through, None);
    assert_eq!(
        page.cache_write_pending
            .as_ref()
            .map(|write| write.snapshot.as_str()),
        Some("new"),
        "the stale completion must request the edited snapshot"
    );
    let new_generation = page.generation;
    app.receive_playlist_cache_stored("alice", "best", new_generation, "new", true);
    assert_eq!(app.playlist_pages["best"].cache_saved_through, Some(2));
}

#[test]
fn positioned_playlist_additions_keep_partial_pages_and_ignore_old_reads() {
    for (base, position, scan_fails) in [
        (0, 1, false),
        (100, 101, false),
        (100, 102, true),
        (100, 50, false),
    ] {
        let mut app = headless_app();
        app.backend.set_offline(true);
        app.playlist_pages.insert(
            "target".into(),
            PlaylistPage {
                generation: 9,
                items_generation: 9,
                items: PagedList {
                    base_offset: base,
                    items: vec![
                        cached_playlist_row("spotify:track:a"),
                        cached_playlist_row("spotify:track:b"),
                    ],
                    total: Some(200),
                    next_offset: Some(base + 2),
                    loaded_once: true,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let item = cached_playlist_row("spotify:track:new")
            .playable()
            .unwrap()
            .clone();
        app.request_playlist_add("target".into(), "Target".into(), vec![item], Some(position));
        let mut sent = app.backend.take_playlist_add_requests();
        assert_eq!(sent.len(), 1);
        let ApiRequest::CheckPlaylistDuplicates {
            playlist_id,
            playlist_name,
            items,
            position: requested,
        } = sent.pop().unwrap()
        else {
            panic!("expected duplicate check");
        };
        assert_eq!(requested, Some(position));
        app.handle_api(ApiResponse::PlaylistDuplicatesChecked {
            playlist_id,
            playlist_name,
            items,
            position: requested,
            result: if scan_fails {
                Err(crate::api::ApiError::Network("offline".into()))
            } else {
                Ok(vec![])
            },
        });
        let page = &app.playlist_pages["target"];
        assert_eq!(page.items.total, Some(201));
        assert_eq!(page.items.next_offset, Some(base + 3));
        assert_eq!(
            page.items.base_offset,
            if position < base { base + 1 } else { base }
        );
        if position >= base {
            assert_eq!(page.items.items.len(), 3);
            assert_eq!(
                page.items.items[(position - base) as usize]
                    .playable()
                    .unwrap()
                    .uri(),
                "spotify:track:new"
            );
        } else {
            assert_eq!(page.items.items.len(), 2);
        }
        let held: Vec<_> = page
            .items
            .items
            .iter()
            .map(|row| row.playable().unwrap().uri().to_string())
            .collect();
        let sent = app.backend.take_playlist_add_requests();
        assert!(
            matches!(sent.as_slice(), [ApiRequest::AddToPlaylist { position: Some(at), .. }] if *at == position)
        );
        app.handle_api(ApiResponse::PlaylistItems {
            id: "target".into(),
            offset: base,
            generation: 9,
            result: Ok(crate::api::models::Page {
                items: vec![cached_playlist_row("spotify:track:old")],
                total: 200,
                ..Default::default()
            }),
        });
        assert_eq!(
            app.playlist_pages["target"]
                .items
                .items
                .iter()
                .map(|row| row.playable().unwrap().uri().to_string())
                .collect::<Vec<_>>(),
            held
        );
        app.handle_api(ApiResponse::PlaylistItemsChanged {
            id: "target".into(),
            message: String::new(),
            result: Ok(Some("new-snapshot".into())),
        });
        assert_eq!(
            app.playlist_pages["target"]
                .items
                .items
                .iter()
                .map(|row| row.playable().unwrap().uri().to_string())
                .collect::<Vec<_>>(),
            held
        );
    }
}

#[test]
fn duplicate_confirmation_keeps_the_requested_insertion_position() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_pages.insert(
        "target".into(),
        PlaylistPage {
            items: PagedList {
                items: vec![
                    cached_playlist_row("spotify:track:a"),
                    cached_playlist_row("spotify:track:b"),
                ],
                total: Some(2),
                next_offset: None,
                loaded_once: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let item = cached_playlist_row("spotify:track:b")
        .playable()
        .unwrap()
        .clone();
    app.request_playlist_add(
        "target".into(),
        "Target".into(),
        vec![item.clone()],
        Some(0),
    );
    assert!(app.backend.take_playlist_add_requests().is_empty());
    app.apply(Action::CloseDialog, &egui::Context::default());
    assert_eq!(app.playlist_pages["target"].items.items.len(), 2);
    app.request_playlist_add("target".into(), "Target".into(), vec![item], Some(0));
    let Some(Dialog::ConfirmPlaylistDuplicates {
        playlist_id,
        playlist_name,
        items,
        position,
        ..
    }) = app.dialog.take()
    else {
        panic!("duplicate confirmation");
    };
    assert_eq!(position, Some(0));
    app.apply(
        Action::ConfirmAddToPlaylist {
            playlist_id,
            playlist_name,
            items,
            position,
        },
        &egui::Context::default(),
    );
    assert_eq!(
        app.playlist_pages["target"]
            .items
            .items
            .iter()
            .map(|row| row.playable().unwrap().uri())
            .collect::<Vec<_>>(),
        ["spotify:track:b", "spotify:track:a", "spotify:track:b"]
    );
    assert!(matches!(
        app.backend.take_playlist_add_requests().as_slice(),
        [ApiRequest::AddToPlaylist {
            position: Some(0),
            ..
        }]
    ));
}

/// Copying picked songs puts their links on the clipboard, one per
/// line. Pasting links into an editable playlist appends the songs:
/// ones this app has shown get their rows at once, and the rest wait
/// only for Spotify to name them. Links that are not songs are left out.
#[test]
fn copied_and_pasted_song_links_append_to_an_editable_playlist() {
    // #given an editable playlist with one song
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_pages.insert(
        "target".into(),
        PlaylistPage {
            playlist: Loadable::Loaded(Playlist {
                id: "target".into(),
                name: "Target".into(),
                collaborative: true,
                ..Default::default()
            }),
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:old")],
                total: Some(1),
                next_offset: None,
                loaded_once: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let track = |id: &str| Track {
        id: Some(id.into()),
        uri: format!("spotify:track:{id}"),
        name: format!("Song {id}"),
        ..Default::default()
    };
    let song = |id: &str| PlayableItem::Track(track(id));
    let rows = |app: &App| {
        app.playlist_pages["target"]
            .items
            .items
            .iter()
            .map(|row| row.playable().unwrap().name().to_string())
            .collect::<Vec<_>>()
    };
    let ctx = egui::Context::default();

    // #when two songs are copied
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.apply(Action::CopySongs(vec![song("aaa"), song("bbb")]), ui.ctx());
    });
    output.textures_delta.clear();

    // #then their links are on the clipboard, one per line
    assert!(
        output
            .platform_output
            .commands
            .contains(&egui::OutputCommand::CopyText(
                [
                    "https://open.spotify.com/track/aaa",
                    "https://open.spotify.com/track/bbb"
                ]
                .join(if cfg!(windows) { "\r\n" } else { "\n" })
            ))
    );

    // #when those links are pasted into the playlist
    app.apply(
        Action::PasteSongs {
            playlist_id: "target".into(),
            text: "https://open.spotify.com/track/aaa?si=x\r\nspotify:track:bbb\n".into(),
        },
        &ctx,
    );

    // #then their rows appear at once, named, and Spotify is asked to add them
    assert_eq!(rows(&app), ["", "Song aaa", "Song bbb"]);
    assert!(matches!(
        app.backend.take_playlist_add_requests().as_slice(),
        [ApiRequest::AddToPlaylist { uris, position: None, .. }]
            if uris == &["spotify:track:aaa", "spotify:track:bbb"]
    ));
    app.handle_api(ApiResponse::PlaylistItemsChanged {
        id: "target".into(),
        message: String::new(),
        result: Ok(Some("after-paste".into())),
    });

    // #when links to songs this app has not seen are pasted, with an album
    app.apply(
        Action::PasteSongs {
            playlist_id: "target".into(),
            text: "spotify:track:ccc https://open.spotify.com/album/xyz, spotify:track:ddd".into(),
        },
        &ctx,
    );

    // #then Spotify is asked about the songs, and nothing is added yet
    assert!(app.track_requests.contains("ccc"));
    assert!(app.track_requests.contains("ddd"));
    assert_eq!(rows(&app).len(), 3);
    assert!(app.backend.take_playlist_add_requests().is_empty());

    // #when Spotify names one song and has no other
    app.handle_api(ApiResponse::Track {
        id: "ccc".into(),
        result: Ok(track("ccc")),
    });
    assert!(app.backend.take_playlist_add_requests().is_empty());
    app.handle_api(ApiResponse::Track {
        id: "ddd".into(),
        result: Err(crate::api::client::ApiError::Status {
            status: 404,
            message: "not found".into(),
        }),
    });

    // #then the named song is appended and the other is reported
    assert_eq!(rows(&app), ["", "Song aaa", "Song bbb", "Song ccc"]);
    assert!(matches!(
        app.backend.take_playlist_add_requests().as_slice(),
        [ApiRequest::AddToPlaylist { uris, .. }] if uris == &["spotify:track:ccc"]
    ));
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message == "1 pasted link could not be added")
    );
    assert!(app.pending_pastes.is_empty());

    // #when the clipboard holds no song links
    app.apply(
        Action::PasteSongs {
            playlist_id: "target".into(),
            text: "just some words".into(),
        },
        &ctx,
    );

    // #then nothing is added, and the user is told why
    assert!(app.backend.take_playlist_add_requests().is_empty());
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message == "The clipboard has no known song links")
    );

    // #when the playlist cannot be edited
    if let Loadable::Loaded(playlist) = &mut app.playlist_pages.get_mut("target").unwrap().playlist
    {
        playlist.collaborative = false;
    }
    app.apply(
        Action::PasteSongs {
            playlist_id: "target".into(),
            text: "spotify:track:aaa".into(),
        },
        &ctx,
    );

    // #then nothing is added to it
    assert_eq!(rows(&app).len(), 4);
    assert!(app.backend.take_playlist_add_requests().is_empty());
}

#[test]
fn appending_before_any_playlist_page_is_loaded_keeps_the_first_page_offset() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_pages
        .insert("target".into(), PlaylistPage::default());
    app.add_to_playlist_now(
        "target".into(),
        "Target".into(),
        vec![
            cached_playlist_row("spotify:track:new")
                .playable()
                .unwrap()
                .clone(),
        ],
        None,
    );
    assert_eq!(app.playlist_pages["target"].items.next_offset, Some(0));
    assert!(matches!(
        app.backend.take_playlist_add_requests().as_slice(),
        [ApiRequest::AddToPlaylist { position: None, .. }]
    ));
}

#[test]
fn playlist_refresh_preserves_the_view_and_failed_reads_keep_its_rows() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let page = Page::Playlist("best".into());
    app.playlist_pages.insert(
        "best".into(),
        PlaylistPage {
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:first")],
                total: Some(1),
                loaded_once: true,
                ..Default::default()
            },
            filter: "first".into(),
            ..Default::default()
        },
    );
    let sort = TableSort {
        column: SortColumn::Title,
        ascending: false,
    };
    app.table_sorts.insert(page.clone(), sort);
    app.pick_row(&page, "best", 0, RowPick::Only, 1);
    app.reload(page.clone());
    let generation = app.playlist_pages["best"].generation;
    assert_eq!(
        app.backend.take_playlist_item_requests(),
        [("best".into(), 0, generation)]
    );
    assert_eq!(app.table_sorts[&page], sort);
    assert_eq!(picked(&app, &page), [0]);
    assert_eq!(app.playlist_pages["best"].filter, "first");
    app.handle_api(ApiResponse::PlaylistItems {
        id: "best".into(),
        offset: 0,
        generation,
        result: Err(crate::api::ApiError::Network("offline".into())),
    });
    let playlist = &app.playlist_pages["best"];
    assert_eq!(playlist.items.items.len(), 1);
    assert!(!playlist.items.loading);
    assert!(playlist.items.error.is_some());
    app.reload(page);
    assert!(app.playlist_pages["best"].items.loading);
    assert!(app.playlist_pages["best"].items.error.is_none());
    assert_eq!(app.backend.take_playlist_item_requests().len(), 1);
}

#[test]
fn failed_playlist_write_finishes_a_waiting_refresh_with_the_recovery_read() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_pages.insert(
        "edited".into(),
        PlaylistPage {
            pending_writes: 1,
            ..Default::default()
        },
    );
    app.reload(Page::Playlist("edited".into()));
    assert!(app.backend.take_playlist_item_requests().is_empty());
    app.handle_api(ApiResponse::PlaylistItemsChanged {
        id: "edited".into(),
        message: String::new(),
        result: Err(crate::api::ApiError::Network("offline".into())),
    });
    let generation = app.playlist_pages["edited"].generation;
    assert_eq!(
        app.backend.take_playlist_item_requests(),
        [("edited".into(), 0, generation)]
    );
    app.handle_api(ApiResponse::Playlist {
        id: "edited".into(),
        generation,
        result: Ok(Playlist::default()),
    });
    assert!(
        app.backend.take_playlist_item_requests().is_empty(),
        "the recovery read already handles the waiting refresh"
    );
    app.handle_api(ApiResponse::PlaylistItems {
        id: "edited".into(),
        offset: 0,
        generation,
        result: Ok(crate::api::models::Page::default()),
    });
    assert!(!app.playlist_pages["edited"].items.loading);
}

#[test]
fn playlist_refresh_waits_for_all_writes_and_their_confirmed_snapshot() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_pages.insert(
        "edited".into(),
        PlaylistPage {
            playlist: Loadable::Loaded(Playlist {
                id: "edited".into(),
                snapshot_id: Some("old".into()),
                items_count: Some(TrackCount { total: 1 }),
                ..Default::default()
            }),
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:first")],
                total: Some(1),
                loaded_once: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    for uri in ["spotify:track:second", "spotify:track:third"] {
        app.add_to_playlist_now(
            "edited".into(),
            "Edited".into(),
            vec![cached_playlist_row(uri).playable().unwrap().clone()],
            None,
        );
    }
    let generation = app.playlist_pages["edited"].generation;
    app.reload(Page::Playlist("edited".into()));
    assert!(
        app.backend.take_playlist_item_requests().is_empty(),
        "refresh must not read the rows before the pending writes finish"
    );
    let metadata = |snapshot: &str, total| ApiResponse::Playlist {
        id: "edited".into(),
        generation,
        result: Ok(Playlist {
            id: "edited".into(),
            snapshot_id: Some(snapshot.into()),
            items_count: Some(TrackCount { total }),
            ..Default::default()
        }),
    };
    app.handle_api(ApiResponse::PlaylistItemsChanged {
        id: "edited".into(),
        message: String::new(),
        result: Ok(Some("first-write".into())),
    });
    app.handle_api(metadata("first-write", 2));
    assert_eq!(app.playlist_pages["edited"].items.total, Some(3));
    assert!(app.backend.take_playlist_item_requests().is_empty());
    app.handle_api(ApiResponse::PlaylistItemsChanged {
        id: "edited".into(),
        message: String::new(),
        result: Ok(Some("second-write".into())),
    });
    app.handle_api(metadata("first-write", 2));
    assert_eq!(app.playlist_pages["edited"].items.total, Some(3));
    assert!(app.backend.take_playlist_item_requests().is_empty());
    assert!(app.playlist_pages["edited"].items.loading);

    app.handle_api(metadata("second-write", 3));
    let refreshed_generation = app.playlist_pages["edited"].generation;
    assert!(refreshed_generation > generation);
    assert_eq!(
        app.backend.take_playlist_item_requests(),
        [("edited".into(), 0, refreshed_generation)]
    );
    let rows = |generation, uris: &[&str]| ApiResponse::PlaylistItems {
        id: "edited".into(),
        offset: 0,
        generation,
        result: Ok(crate::api::models::Page {
            total: uris.len() as u32,
            items: uris.iter().map(|uri| cached_playlist_row(uri)).collect(),
            ..Default::default()
        }),
    };
    app.handle_api(rows(generation, &["spotify:track:first"]));
    assert_eq!(app.playlist_pages["edited"].items.items.len(), 3);
    assert!(app.playlist_pages["edited"].items.loading);
    let expected = [
        "spotify:track:first",
        "spotify:track:second",
        "spotify:track:third",
        "spotify:track:added-elsewhere",
    ];
    app.handle_api(rows(refreshed_generation, &expected));
    let page = &app.playlist_pages["edited"];
    assert!(!page.items.loading);
    assert_eq!(
        page.items
            .items
            .iter()
            .map(|row| row.playable().unwrap().uri())
            .collect::<Vec<_>>(),
        expected
    );
}

#[test]
fn playlist_window_reads_wait_for_an_optimistic_snapshot_to_be_confirmed() {
    for unconfirmed in [false, true] {
        let mut app = headless_app();
        app.backend.set_offline(true);
        app.playlist_pages.insert(
            "edited".into(),
            PlaylistPage {
                generation: 7,
                items: PagedList {
                    items: (0..50)
                        .map(|index| cached_playlist_row(&format!("spotify:track:edited_{index}")))
                        .collect(),
                    total: Some(1_000),
                    next_offset: Some(50),
                    loaded_once: true,
                    ..Default::default()
                },
                optimistic_snapshot: unconfirmed.then(|| "written".into()),
                ..Default::default()
            },
        );
        app.load_window(Page::Playlist("edited".into()), 750);
        if unconfirmed {
            assert!(
                app.backend.take_playlist_item_requests().is_empty(),
                "a distant read would describe the old playlist snapshot"
            );
            let rows = &app.playlist_pages["edited"].items;
            assert_eq!(rows.base_offset, 0);
            assert_eq!(rows.items.len(), 50);
            assert_eq!(
                rows.items[0].playable().unwrap().uri(),
                "spotify:track:edited_0"
            );
            assert!(!rows.loading);
        } else {
            assert_eq!(
                app.backend.take_playlist_item_requests(),
                [("edited".into(), 750, 7)]
            );
        }
        app.backend.shutdown();
    }
}

#[test]
fn playlist_refresh_can_retry_unconfirmed_edits_without_losing_them() {
    for (network_failure, manual_refresh, window_retry) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, true, false),
        (false, false, true),
        (false, true, true),
        (true, false, true),
        (true, true, true),
    ] {
        let mut app = headless_app();
        app.backend.set_offline(true);
        app.playlist_pages.insert(
            "edited".into(),
            PlaylistPage {
                playlist: Loadable::Loaded(Playlist {
                    id: "edited".into(),
                    snapshot_id: Some("written".into()),
                    items_count: Some(TrackCount { total: 1 }),
                    ..Default::default()
                }),
                items: PagedList {
                    items: vec![cached_playlist_row("spotify:track:new")],
                    total: Some(1),
                    loaded_once: true,
                    ..Default::default()
                },
                optimistic_snapshot: Some("written".into()),
                local_additions: ["spotify:track:new".into()].into(),
                ..Default::default()
            },
        );
        if manual_refresh {
            app.reload(Page::Playlist("edited".into()));
        }
        assert!(app.backend.take_playlist_item_requests().is_empty());
        let generation = app.playlist_pages["edited"].generation;
        let metadata = |snapshot: &str| ApiResponse::Playlist {
            id: "edited".into(),
            generation,
            result: Ok(Playlist {
                snapshot_id: Some(snapshot.into()),
                items_count: Some(TrackCount { total: 1 }),
                ..Default::default()
            }),
        };
        if network_failure {
            app.handle_api(ApiResponse::Playlist {
                id: "edited".into(),
                generation,
                result: Err(crate::api::ApiError::Network("offline".into())),
            });
        } else {
            for _ in 0..4 {
                app.handle_api(metadata("old"));
            }
        }
        let page = &app.playlist_pages["edited"];
        assert!(!page.items.loading, "failed refresh must stop spinning");
        assert!(page.items.error.is_some());
        assert_eq!(page.items.items.len(), 1);
        assert!(page.local_additions.contains("spotify:track:new"));
        assert_eq!(page.optimistic_snapshot.as_deref(), Some("written"));
        app.load_more(Page::Playlist("edited".into()));
        assert!(app.backend.take_playlist_item_requests().is_empty());

        let page = Page::Playlist("edited".into());
        app.apply(
            if window_retry {
                Action::RetryWindow(page)
            } else {
                Action::Reload(page)
            },
            &egui::Context::default(),
        );
        assert!(app.backend.take_playlist_item_requests().is_empty());
        assert!(app.playlist_pages["edited"].items.loading);
        assert!(app.playlist_pages["edited"].items.error.is_none());
        app.handle_api(metadata("written"));
        assert_eq!(app.backend.take_playlist_item_requests().len(), 1);
    }
}

#[test]
fn stale_playlist_metadata_cannot_undo_a_successful_write() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_pages.insert(
        "best".into(),
        PlaylistPage {
            generation: 4,
            playlist: Loadable::Loaded(Playlist {
                id: "best".into(),
                snapshot_id: Some("before".into()),
                items_count: Some(TrackCount { total: 2 }),
                ..Default::default()
            }),
            items: PagedList {
                items: vec![
                    cached_playlist_row("spotify:track:one"),
                    cached_playlist_row("spotify:track:honey"),
                ],
                total: Some(2),
                next_offset: None,
                loaded_once: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    app.handle_api(ApiResponse::PlaylistItemsChanged {
        id: "best".into(),
        message: String::new(),
        result: Ok(Some("after".into())),
    });

    app.handle_api(ApiResponse::Playlist {
        id: "best".into(),
        generation: 4,
        result: Ok(Playlist {
            id: "best".into(),
            snapshot_id: Some("before".into()),
            items_count: Some(TrackCount { total: 1 }),
            ..Default::default()
        }),
    });

    let page = &app.playlist_pages["best"];
    assert_eq!(
        page.playlist
            .get()
            .and_then(|playlist| playlist.snapshot_id.as_deref()),
        Some("after")
    );
    assert_eq!(page.items.total, Some(2));
    assert_eq!(page.items.items.len(), 2);
    assert_eq!(page.snapshot_rechecks, 1);

    app.handle_api(ApiResponse::Playlist {
        id: "best".into(),
        generation: 4,
        result: Ok(Playlist {
            id: "best".into(),
            snapshot_id: Some("after".into()),
            items_count: Some(TrackCount { total: 2 }),
            ..Default::default()
        }),
    });

    let page = &app.playlist_pages["best"];
    assert_eq!(page.optimistic_snapshot, None);
    assert_eq!(page.snapshot_rechecks, 0);
    assert_eq!(page.items.total, Some(2));
}

#[test]
fn market_specific_track_uris_share_the_liked_state() {
    let mut app = headless_app();
    let recording = |uri: &str| Track {
        uri: uri.into(),
        external_ids: Box::new(crate::api::models::ExternalIds {
            isrc: Some("GBUM71029604".into()),
        }),
        ..Default::default()
    };
    let saved_uri = "spotify:track:original";
    let playing_uri = "spotify:track:playable";

    app.remember_track_recording(&recording(saved_uri));
    app.set_saved_state(saved_uri.into(), true);
    app.remember_track_recording(&recording(playing_uri));

    assert_eq!(app.is_saved(playing_uri), Some(true));
    assert_eq!(app.saved_toggle_targets(playing_uri), vec![saved_uri]);
}

#[test]
fn a_recording_follows_its_uris_when_they_move_or_change() {
    let mut app = headless_app();
    let recording = |uri: &str, isrc: &str| Track {
        uri: uri.into(),
        external_ids: Box::new(crate::api::models::ExternalIds {
            isrc: Some(isrc.into()),
        }),
        ..Default::default()
    };
    let (first, second) = ("spotify:track:first", "spotify:track:second");
    app.remember_track_recording(&recording(first, "AAA"));
    app.remember_track_recording(&recording(second, "AAA"));
    app.set_saved_state(first.into(), true);
    assert_eq!(app.is_saved(second), Some(true));
    // The liked URI turns out to be another recording: the old one
    // keeps nothing of it.
    app.remember_track_recording(&recording(first, "BBB"));
    app.set_saved_state(first.into(), true);
    app.set_saved_state(second.into(), false);
    assert_eq!(app.is_saved(second), Some(false));
    assert_eq!(app.saved_toggle_targets(second), vec![second]);
    assert_eq!(app.recording_uris["isrc:AAA"].len(), 1);
    // A URI marked saved directly still counts for its recording.
    app.saved.insert(second.into(), true);
    app.remember_track_recording(&recording("spotify:track:third", "AAA"));
    assert_eq!(app.is_saved("spotify:track:third"), Some(true));
    app.set_saved_state(first.into(), false);
    app.remember_track_recording(&recording(first, "BBB"));
    assert_eq!(app.is_saved(first), Some(false));
    app.reset_data();
    assert!(app.recording_uris.is_empty());
}

#[test]
fn a_stale_contains_answer_does_not_undo_a_liked_song() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let uri = "spotify:track:honey";
    app.apply(Action::ToggleSaved(uri.into()), &egui::Context::default());
    assert_eq!(app.is_saved(uri), Some(true));

    app.handle_api(ApiResponse::Contains {
        uris: vec![uri.into()],
        result: Ok(vec![false]),
    });

    assert_eq!(
        app.is_saved(uri),
        Some(true),
        "the answer from before the click cannot make the heart flicker"
    );
}

#[test]
fn adding_an_existing_song_asks_before_writing_it_again() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_busy = true;

    app.handle_api(ApiResponse::PlaylistDuplicatesChecked {
        position: None,
        playlist_id: "mix".into(),
        playlist_name: "Night mix".into(),
        items: vec![
            cached_playlist_row("spotify:track:again")
                .playable()
                .unwrap()
                .clone(),
        ],
        result: Ok(vec!["spotify:track:again".into()]),
    });

    assert!(!app.playlist_busy, "the confirmation is interactive");
    assert!(matches!(
        app.dialog,
        Some(Dialog::ConfirmPlaylistDuplicates {
            ref playlist_id,
            ref duplicate_uris,
            ..
        }) if playlist_id == "mix" && duplicate_uris.len() == 1
    ));

    app.apply(
        Action::ConfirmAddToPlaylist {
            position: None,
            playlist_id: "mix".into(),
            playlist_name: "Night mix".into(),
            items: vec![
                cached_playlist_row("spotify:track:again")
                    .playable()
                    .unwrap()
                    .clone(),
            ],
        },
        &egui::Context::default(),
    );

    assert!(app.dialog.is_none());
    assert!(app.playlist_busy, "the confirmed write is in flight");
}

#[test]
fn a_song_not_in_the_playlist_needs_no_confirmation() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_busy = true;

    app.handle_api(ApiResponse::PlaylistDuplicatesChecked {
        position: None,
        playlist_id: "mix".into(),
        playlist_name: "Night mix".into(),
        items: vec![
            cached_playlist_row("spotify:track:new")
                .playable()
                .unwrap()
                .clone(),
        ],
        result: Ok(Vec::new()),
    });

    assert!(app.dialog.is_none());
    assert!(app.playlist_busy, "the playlist write follows the check");
}

#[test]
fn playlist_cache_count_must_match_spotify_before_it_can_choose_the_first_song() {
    for cache_first in [true, false] {
        let mut app = headless_app();
        app.backend.set_offline(true);
        app.user = Some(User {
            id: "alice".into(),
            ..Default::default()
        });
        app.playlist_pages
            .insert("mix".into(), PlaylistPage::default());
        let header = ApiResponse::Playlist {
            id: "mix".into(),
            generation: 0,
            result: Ok(Playlist {
                id: "mix".into(),
                snapshot_id: Some("same-revision".into()),
                items_count: Some(TrackCount { total: 3 }),
                ..Default::default()
            }),
        };
        let cache = Some(PlaylistCache {
            snapshot: "same-revision".into(),
            items: vec![cached_playlist_row("spotify:track:wrong"); 4],
            total: 4,
            next_offset: None,
            appendable: false,
        });
        if cache_first {
            app.receive_playlist_cache("alice", "mix", 0, cache);
            app.handle_api(header);
        } else {
            app.handle_api(header);
            app.receive_playlist_cache("alice", "mix", 0, cache);
        }
        assert_eq!(
            app.playlist_start("mix"),
            (None, Some(0)),
            "a matching revision cannot make a cache with the wrong count authoritative"
        );
        app.handle_api(ApiResponse::PlaylistItems {
            id: "mix".into(),
            offset: 0,
            generation: 0,
            result: Ok(crate::api::models::Page {
                items: vec![cached_playlist_row("spotify:track:right"); 3],
                total: 3,
                limit: 50,
                ..Default::default()
            }),
        });
        assert_eq!(
            app.playlist_start("mix"),
            (Some("spotify:track:right".into()), None)
        );
        assert_eq!(app.playlist_pages["mix"].items.items.len(), 3);
    }
}

#[test]
fn playlist_cache_waits_until_all_optimistic_writes_are_confirmed() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    app.playlist_pages.insert(
        "mix".into(),
        PlaylistPage {
            playlist: Loadable::Loaded(Playlist {
                id: "mix".into(),
                snapshot_id: Some("before".into()),
                items_count: Some(TrackCount { total: 2 }),
                ..Default::default()
            }),
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:shown"); 2],
                total: Some(2),
                next_offset: None,
                loaded_once: true,
                ..Default::default()
            },
            cache_checked: true,
            pending_writes: 2,
            ..Default::default()
        },
    );
    app.checkpoint_playlist_cache("mix");
    assert_eq!(app.playlist_pages["mix"].cache_saved_through, None);
    for (snapshot, saved) in [("first-write", None), ("both-writes", None)] {
        app.handle_api(ApiResponse::PlaylistItemsChanged {
            id: "mix".into(),
            message: String::new(),
            result: Ok(Some(snapshot.into())),
        });
        assert_eq!(app.playlist_pages["mix"].cache_saved_through, saved);
        assert_eq!(
            app.playlist_pages["mix"].items.items.len(),
            2,
            "pending edits stay visible while disk persistence waits"
        );
    }
    assert!(app.playlist_pages["mix"].cache_write_pending.is_some());
    app.receive_playlist_cache_stored("alice", "mix", 0, "both-writes", true);
    assert_eq!(app.playlist_pages["mix"].cache_saved_through, Some(2));
}

#[test]
fn a_matching_partial_playlist_cache_resumes_at_its_next_page() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_pages.insert(
        "large".into(),
        PlaylistPage {
            generation: 7,
            playlist: Loadable::Loaded(Playlist {
                snapshot_id: Some("current".into()),
                ..Default::default()
            }),
            items: PagedList {
                loading: true,
                ..Default::default()
            },
            pending_cache: Some(PlaylistCache {
                snapshot: "current".into(),
                items: vec![
                    cached_playlist_row("spotify:track:one"),
                    cached_playlist_row("spotify:track:two"),
                ],
                total: 10_000,
                next_offset: Some(500),
                appendable: true,
            }),
            cache_checked: true,
            ..Default::default()
        },
    );

    app.try_adopt_playlist_cache("large");

    let page = &app.playlist_pages["large"];
    assert_eq!(page.items.items.len(), 2);
    assert_eq!(page.items.total, Some(10_000));
    assert_eq!(page.items.next_offset, Some(500));
    assert_eq!(page.cache_saved_through, Some(500));
    assert_eq!(page.cache_restored_through, Some(500));
    assert!(page.cache_append_valid);
    assert!(page.items.can_load_more());
    assert_eq!(
        app.backend.take_playlist_sample_requests(),
        vec![("large".into(), 9_950, 7)],
        "restoring a prefix still samples the final page once"
    );

    // The offset-zero request starts alongside the cache read. Its late
    // answer must not replace the longer prefix that was restored.
    app.handle_api(ApiResponse::PlaylistItems {
        id: "large".into(),
        offset: 0,
        generation: 7,
        result: Ok(crate::api::models::Page {
            items: vec![cached_playlist_row("spotify:track:stale")],
            total: 10_000,
            limit: PLAYLIST_PAGE_SIZE,
            offset: 0,
            next: Some("next".into()),
        }),
    });
    let page = &app.playlist_pages["large"];
    assert_eq!(page.items.items.len(), 2);
    assert_eq!(
        page.items.items[0].playable().map(PlayableItem::uri),
        Some("spotify:track:one")
    );
    assert_eq!(page.items.next_offset, Some(500));

    // Reopening a valid incremental cache must not rewrite its prefix.
    app.checkpoint_playlist_cache("large");
    assert!(app.playlist_pages["large"].cache_write_pending.is_none());
    let page = app.playlist_pages.get_mut("large").unwrap();
    page.items
        .items
        .push(cached_playlist_row("spotify:track:three"));
    page.items.next_offset = Some(1_000);
    app.checkpoint_playlist_cache("large");
    assert!(
        app.playlist_pages["large"]
            .cache_write_pending
            .as_ref()
            .is_some_and(|pending| !pending.replacing)
    );
}

#[test]
fn a_partial_playlist_cache_from_an_old_snapshot_is_not_shown() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_pages.insert(
        "changed".into(),
        PlaylistPage {
            playlist: Loadable::Loaded(Playlist {
                snapshot_id: Some("new".into()),
                ..Default::default()
            }),
            pending_cache: Some(PlaylistCache {
                snapshot: "old".into(),
                items: vec![cached_playlist_row("spotify:track:old")],
                total: 10_000,
                next_offset: Some(500),
                appendable: false,
            }),
            cache_checked: true,
            ..Default::default()
        },
    );

    app.try_adopt_playlist_cache("changed");

    let page = &app.playlist_pages["changed"];
    assert!(page.items.items.is_empty());
    assert!(page.pending_cache.is_none());
    assert_eq!(page.cache_saved_through, None);
    assert_eq!(page.cache_restored_through, None);
}

#[test]
fn playlist_cache_checkpoints_are_periodic_and_include_completion() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    app.playlist_pages.insert(
        "large".into(),
        PlaylistPage {
            playlist: Loadable::Loaded(Playlist {
                snapshot_id: Some("current".into()),
                ..Default::default()
            }),
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:one")],
                total: Some(10_000),
                next_offset: Some(50),
                loaded_once: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );

    app.checkpoint_playlist_cache("large");
    assert_eq!(
        app.playlist_pages["large"].cache_saved_through, None,
        "a short new prefix must not overwrite a longer cache before it is read"
    );
    app.playlist_pages
        .get_mut("large")
        .expect("the playlist")
        .cache_checked = true;
    app.checkpoint_playlist_cache("large");
    assert_eq!(app.playlist_pages["large"].cache_saved_through, None);
    assert!(
        app.playlist_pages["large"]
            .cache_write_pending
            .as_ref()
            .is_some_and(|pending| pending.replacing)
    );
    app.receive_playlist_cache_stored("alice", "large", 0, "current", true);
    assert_eq!(app.playlist_pages["large"].cache_saved_through, Some(50));

    app.playlist_pages
        .get_mut("large")
        .expect("the playlist")
        .items
        .next_offset = Some(100);
    app.checkpoint_playlist_cache("large");
    assert_eq!(
        app.playlist_pages["large"].cache_saved_through,
        Some(50),
        "one more page is too small to rewrite the growing cache"
    );

    app.playlist_pages
        .get_mut("large")
        .expect("the playlist")
        .items
        .items
        .push(cached_playlist_row("spotify:track:two"));
    app.playlist_pages
        .get_mut("large")
        .expect("the playlist")
        .items
        .next_offset = Some(550);
    app.checkpoint_playlist_cache("large");
    assert_eq!(app.playlist_pages["large"].cache_saved_through, Some(50));
    assert!(
        app.playlist_pages["large"]
            .cache_write_pending
            .as_ref()
            .is_some_and(|pending| !pending.replacing)
    );
    app.receive_playlist_cache_stored("alice", "large", 0, "current", true);
    assert_eq!(app.playlist_pages["large"].cache_saved_through, Some(550));
    assert_eq!(app.playlist_pages["large"].cache_saved_rows, 2);

    let page = app.playlist_pages.get_mut("large").expect("the playlist");
    page.items.total = Some(575);
    page.items.next_offset = None;
    app.checkpoint_playlist_cache("large");
    assert_eq!(app.playlist_pages["large"].cache_saved_through, Some(550));
    assert!(
        app.playlist_pages["large"]
            .cache_write_pending
            .as_ref()
            .is_some_and(|pending| pending.replacing)
    );
    app.receive_playlist_cache_stored("alice", "large", 0, "current", true);
    assert_eq!(
        app.playlist_pages["large"].cache_saved_through,
        Some(575),
        "the final short interval is still saved"
    );
}

#[test]
fn playlist_cache_waits_for_the_previous_playlist_write() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    for id in ["first", "second"] {
        app.playlist_pages.insert(
            id.into(),
            PlaylistPage {
                playlist: Loadable::Loaded(Playlist {
                    id: id.into(),
                    snapshot_id: Some("current".into()),
                    ..Default::default()
                }),
                items: PagedList {
                    items: vec![cached_playlist_row("spotify:track:one")],
                    total: Some(1),
                    next_offset: None,
                    loaded_once: true,
                    ..Default::default()
                },
                cache_checked: true,
                ..Default::default()
            },
        );
    }

    app.checkpoint_playlist_cache("first");
    app.checkpoint_playlist_cache("second");
    assert!(app.playlist_pages["first"].cache_write_pending.is_some());
    assert!(app.playlist_pages["second"].cache_write_pending.is_none());

    // A page may be evicted while its disk write is still in progress.
    app.playlist_pages.remove("first");
    app.receive_playlist_cache_stored("alice", "first", 0, "current", true);
    assert!(app.playlist_pages["second"].cache_write_pending.is_some());
    app.receive_playlist_cache_stored("alice", "second", 0, "current", true);
    assert_eq!(app.playlist_pages["second"].cache_saved_through, Some(1));
}

#[test]
fn stale_cache_write_completion_checkpoints_rows_after_playlist_resets() {
    #[derive(Clone, Copy, Debug)]
    enum Reset {
        WindowJump,
        Reload,
        SnapshotChange,
    }

    for reset in [Reset::WindowJump, Reset::Reload, Reset::SnapshotChange] {
        let mut app = headless_app();
        app.backend.set_offline(true);
        app.user = Some(User {
            id: "alice".into(),
            ..Default::default()
        });
        let old_generation = 7;
        app.load_generation = old_generation;
        app.playlist_pages.insert(
            "best".into(),
            PlaylistPage {
                generation: old_generation,
                items_generation: old_generation,
                playlist: Loadable::Loaded(Playlist {
                    id: "best".into(),
                    snapshot_id: Some("old".into()),
                    items_count: Some(TrackCount { total: 1 }),
                    ..Default::default()
                }),
                items: PagedList {
                    items: vec![cached_playlist_row("spotify:track:old")],
                    total: Some(1),
                    next_offset: None,
                    loaded_once: true,
                    ..Default::default()
                },
                cache_checked: true,
                ..Default::default()
            },
        );

        // Start an old-snapshot write, then invalidate its displayed rows.
        app.checkpoint_playlist_cache("best");
        assert!(app.playlist_cache_write_in_flight);
        assert_eq!(
            app.playlist_pages["best"]
                .cache_write_pending
                .as_ref()
                .map(|pending| pending.snapshot.as_str()),
            Some("old")
        );

        let current_snapshot = match reset {
            Reset::WindowJump => {
                app.load_playlist_items_at("best", 0);
                "old"
            }
            Reset::Reload => {
                app.reload(Page::Playlist("best".into()));
                let generation = app.playlist_pages["best"].generation;
                app.handle_api(ApiResponse::Playlist {
                    id: "best".into(),
                    generation,
                    result: Ok(Playlist {
                        id: "best".into(),
                        snapshot_id: Some("old".into()),
                        items_count: Some(TrackCount { total: 1 }),
                        ..Default::default()
                    }),
                });
                "old"
            }
            Reset::SnapshotChange => {
                app.handle_api(ApiResponse::Playlist {
                    id: "best".into(),
                    generation: old_generation,
                    result: Ok(Playlist {
                        id: "best".into(),
                        snapshot_id: Some("new".into()),
                        items_count: Some(TrackCount { total: 1 }),
                        ..Default::default()
                    }),
                });
                "new"
            }
        };
        let generation = app.playlist_pages["best"].generation;

        // The refreshed rows arrive while the old disk write still runs.
        app.handle_api(ApiResponse::PlaylistItems {
            id: "best".into(),
            offset: 0,
            generation,
            result: Ok(ApiPage {
                items: vec![cached_playlist_row("spotify:track:new")],
                total: 1,
                limit: PLAYLIST_PAGE_SIZE,
                offset: 0,
                next: None,
            }),
        });
        assert_eq!(
            app.playlist_pages["best"]
                .cache_write_pending
                .as_ref()
                .map(|pending| pending.snapshot.as_str()),
            Some("old"),
            "{reset:?} must retain the in-flight write marker"
        );

        app.receive_playlist_cache_stored("alice", "best", old_generation, "old", true);
        let pending = app.playlist_pages["best"]
            .cache_write_pending
            .as_ref()
            .unwrap_or_else(|| panic!("{reset:?} lost its refreshed checkpoint"));
        assert_eq!(pending.generation, generation, "{reset:?}");
        assert_eq!(pending.snapshot, current_snapshot, "{reset:?}");
        assert!(app.playlist_cache_write_in_flight, "{reset:?}");
    }
}

#[test]
fn failed_playlist_cache_append_rebuilds_from_the_last_confirmed_checkpoint() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    app.playlist_pages.insert(
        "large".into(),
        PlaylistPage {
            playlist: Loadable::Loaded(Playlist {
                snapshot_id: Some("current".into()),
                ..Default::default()
            }),
            items: PagedList {
                items: vec![
                    cached_playlist_row("spotify:track:one"),
                    cached_playlist_row("spotify:track:two"),
                ],
                total: Some(1_000),
                next_offset: Some(550),
                loaded_once: true,
                ..Default::default()
            },
            cache_checked: true,
            cache_saved_through: Some(50),
            cache_saved_rows: 1,
            cache_saved_total: Some(1_000),
            cache_append_valid: true,
            ..Default::default()
        },
    );

    app.checkpoint_playlist_cache("large");
    assert!(
        app.playlist_pages["large"]
            .cache_write_pending
            .as_ref()
            .is_some_and(|pending| !pending.replacing)
    );
    app.receive_playlist_cache_stored("alice", "large", 0, "current", false);
    assert_eq!(app.playlist_pages["large"].cache_saved_through, Some(50));
    assert!(
        app.playlist_pages["large"]
            .cache_write_pending
            .as_ref()
            .is_some_and(|pending| pending.replacing)
    );
    app.receive_playlist_cache_stored("alice", "large", 0, "current", true);
    assert_eq!(app.playlist_pages["large"].cache_saved_through, Some(550));
    assert_eq!(app.playlist_pages["large"].cache_saved_rows, 2);
}

#[test]
fn removing_a_song_updates_the_finite_extent_immediately() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let mut items = PagedList::default();
    items.restore_cached(
        vec![
            cached_playlist_row("spotify:track:remove"),
            cached_playlist_row("spotify:track:keep"),
        ],
        2,
        None,
    );
    app.playlist_pages.insert(
        "edit".into(),
        PlaylistPage {
            items,
            playlist: Loadable::Loaded(Playlist {
                items_count: Some(TrackCount { total: 2 }),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    app.apply(
        Action::RemoveFromPlaylist {
            playlist_id: "edit".into(),
            uris: vec!["spotify:track:remove".into()],
            positions: vec![0],
        },
        &egui::Context::default(),
    );
    let page = &app.playlist_pages["edit"];
    assert_eq!(page.items.total, Some(1));
    assert_eq!(page.items.items.len(), 1);
    assert_eq!(page.items.next_offset, None);
    assert_eq!(
        page.playlist
            .get()
            .unwrap()
            .items_count
            .as_ref()
            .unwrap()
            .total,
        1
    );
}

fn playlist_with_rows(app: &mut App, uris: &[&str]) {
    let mut items = PagedList::default();
    items.restore_cached(
        uris.iter().map(|uri| cached_playlist_row(uri)).collect(),
        uris.len() as u32,
        None,
    );
    app.playlist_pages.insert(
        "edit".into(),
        PlaylistPage {
            items,
            playlist: Loadable::Loaded(Playlist {
                items_count: Some(TrackCount {
                    total: uris.len() as u32,
                }),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
}

fn row_uris(app: &App) -> Vec<String> {
    app.playlist_pages["edit"]
        .items
        .items
        .iter()
        .map(|row| row.playable().unwrap().uri().to_string())
        .collect()
}

/// A playlist's local row is offered as soon as a local files folder is
/// set; finding its file only decides what plays. Queueing still needs
/// the folder's mapping, because the engine queues local files itself.
#[test]
fn local_rows_play_with_a_folder_and_queue_only_when_held() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let held = local_track("spotify:local:The+Artist:An+Album:A+Song:215");
    let spelled = local_track("spotify:local:The%20Artist:An%20Album:A%20Song:215");
    let missing = local_track("spotify:local:Someone:Else:Song:100");
    assert!(!app.row_playable(&held));
    app.settings.local_files_folder = Some("/music".into());
    // No scan has answered yet, and the row already starts.
    assert!(app.row_playable(&held));
    assert!(app.row_playable(&spelled));
    assert!(app.row_playable(&missing));
    // Spotify's own songs are untouched.
    assert!(app.row_playable(&PlayableItem::Track(Track {
        uri: "spotify:track:abc".into(),
        ..Default::default()
    })));

    // Queueing a local file still needs the file, keyed as the player
    // keys it.
    app.local_ready = true;
    app.local.connected = true;
    app.local.playback = Playback::Playing;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:abc".into(),
        ..Default::default()
    });
    assert!(!app.can_queue(held.uri()));
    let folder = std::path::PathBuf::from("/music");
    let uris = Arc::new(HashMap::from([(
        local_file_key("spotify:local:The+Artist:An+Album:A+Song:215"),
        std::path::PathBuf::from("/music/A Song.mp3"),
    )]));
    // A scan of a folder since replaced is ignored.
    app.handle_backend_events(vec![Event::LocalFiles {
        folder: "/elsewhere".into(),
        uris: Arc::clone(&uris),
    }]);
    assert!(app.local_files.is_none());
    app.handle_backend_events(vec![Event::LocalFiles { folder, uris }]);
    assert!(app.can_queue(held.uri()));
    assert!(!app.can_queue(spelled.uri()));
    assert!(!app.can_queue(missing.uri()));
}

/// A local file's cover comes from the file it plays from, on its row
/// and as the playing cover, and a file read and found to hold none
/// keeps the placeholder (#1001).
#[test]
fn a_local_file_shows_the_cover_in_its_file() {
    let uri = "spotify:local:The+Artist:An+Album:A+Song:215";
    let file = std::path::PathBuf::from("/music/A Song.mp3");
    let mut app = headless_app();
    app.backend.set_offline(true);
    assert_eq!(app.item_image(&local_track(uri), 64), None);
    app.settings.local_files_folder = Some("/music".into());
    app.local_files = Some((
        "/music".into(),
        Arc::new(HashMap::from([(local_file_key(uri), file.clone())])),
    ));
    let url = crate::local_tags::art_url(&file);
    assert_eq!(app.item_image(&local_track(uri), 64), Some(url.clone()));
    assert_eq!(app.local_file(uri), Some(file.as_path()));
    assert_eq!(app.local_file("spotify:track:abc"), None);
    assert_eq!(app.local_art("spotify:local:Someone:Else:Song:100"), None);
    app.local_ready = true;
    app.local.playback = Playback::Playing;
    app.local.track = Some(crate::player::LocalTrack {
        uri: uri.into(),
        title: "A Song".into(),
        ..Default::default()
    });
    let now = app.now_playing().unwrap();
    assert_eq!(now.art_url.as_deref(), Some(url.as_str()));
    assert_eq!(now.art_small.as_deref(), Some(url.as_str()));
}

/// Choosing or removing the folder saves it and restarts local playback,
/// whose player reads the folder when it starts.
#[test]
fn changing_the_local_files_folder_restarts_playback() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.handle_backend_events(vec![Event::LocalFilesFolderChosen(Some("/music".into()))]);
    assert_eq!(app.settings.local_files_folder.as_deref(), Some("/music"));
    assert!(matches!(app.actions.as_slice(), [Action::RestartEngine]));
    app.actions.clear();
    app.handle_backend_events(vec![Event::LocalFilesFolderChosen(None)]);
    assert_eq!(app.settings.local_files_folder.as_deref(), Some("/music"));
    assert!(app.actions.is_empty());
    app.apply(Action::ForgetLocalFilesFolder, &egui::Context::default());
    assert_eq!(app.settings.local_files_folder, None);
    assert!(app.local_files.is_none());
    assert!(matches!(app.actions.as_slice(), [Action::RestartEngine]));
}

/// Removing one copy of a song the list holds twice removes that row
/// alone, on screen at once and through the session's by-index change,
/// never by URI, which would take every copy (#937).
#[test]
fn removing_one_copy_of_a_repeated_song_keeps_the_other() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    playlist_with_rows(
        &mut app,
        &[
            "spotify:track:twice",
            "spotify:track:keep",
            "spotify:track:twice",
        ],
    );
    app.apply(
        Action::RemoveFromPlaylist {
            playlist_id: "edit".into(),
            uris: vec!["spotify:track:twice".into()],
            positions: vec![2],
        },
        &egui::Context::default(),
    );
    assert_eq!(
        row_uris(&app),
        ["spotify:track:twice", "spotify:track:keep"]
    );
    let page = &app.playlist_pages["edit"];
    assert_eq!(page.items.total, Some(2));
    assert_eq!(page.pending_writes, 1);
    assert_eq!(
        app.backend.take_playlist_row_removals(),
        [(
            "edit".to_string(),
            vec![crate::session_reads::RemovedRow {
                uri: "spotify:track:twice".into(),
                position: 2,
                copy: 1,
            }]
        )]
    );
}

/// A song held once, or a removal whose rows are unknown or do not hold
/// the song, keeps the Web API's removal by URI.
#[test]
fn removing_without_a_repeated_known_row_still_removes_by_uri() {
    let once = "spotify:track:once";
    let twice = "spotify:track:twice";
    for (uri, positions, left) in [
        (once, vec![0], vec![twice, twice]),
        (twice, vec![], vec![once]),
        (twice, vec![0], vec![once]),
    ] {
        let mut app = headless_app();
        app.backend.set_offline(true);
        playlist_with_rows(&mut app, &[once, twice, twice]);
        app.apply(
            Action::RemoveFromPlaylist {
                playlist_id: "edit".into(),
                uris: vec![uri.into()],
                positions,
            },
            &egui::Context::default(),
        );
        assert_eq!(row_uris(&app), left);
        assert!(app.backend.take_playlist_row_removals().is_empty());
    }
}

#[test]
fn an_overlapping_window_can_extend_a_restored_partial_prefix() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let mut items = PagedList::default();
    items.restore_cached(
        vec![cached_playlist_row("spotify:track:cached"); 499],
        1000,
        Some(499),
    );
    app.playlist_pages.insert(
        "overlap".into(),
        PlaylistPage {
            items,
            cache_restored_through: Some(499),
            tail_checked: true,
            ..Default::default()
        },
    );
    app.load_window(Page::Playlist("overlap".into()), 499);
    app.handle_api(ApiResponse::PlaylistItems {
        id: "overlap".into(),
        offset: 450,
        generation: 0,
        result: Ok(crate::api::models::Page {
            items: vec![cached_playlist_row("spotify:track:fresh"); 50],
            total: 1000,
            offset: 450,
            limit: 50,
            next: Some("next".into()),
        }),
    });
    let items = &app.playlist_pages["overlap"].items;
    assert!(!items.loading);
    assert_eq!(items.items.len(), 500);
    assert_eq!(items.next_offset, Some(500));
}

#[test]
fn late_disk_prefix_does_not_replace_a_pending_distant_window() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let mut items = PagedList::default();
    items.restore_cached(
        vec![cached_playlist_row("spotify:track:first"); 50],
        1000,
        Some(50),
    );
    items.window_at(720, 50);
    app.playlist_pages.insert(
        "late".into(),
        PlaylistPage {
            generation: 7,
            items_generation: 7,
            tail_checked: true,
            playlist: Loadable::Loaded(Playlist {
                snapshot_id: Some("same".into()),
                ..Default::default()
            }),
            items,
            pending_cache: Some(PlaylistCache {
                snapshot: "same".into(),
                items: vec![cached_playlist_row("spotify:track:cached"); 500],
                total: 1000,
                next_offset: Some(500),
                appendable: false,
            }),
            ..Default::default()
        },
    );
    app.try_adopt_playlist_cache("late");
    let page = &app.playlist_pages["late"];
    assert_eq!(page.items.base_offset, 700);
    assert!(page.items.loading);
    assert_eq!(page.items.windows.get(&0).map(Vec::len), Some(500));
}

#[test]
fn scrollbar_windows_share_the_cache_and_deduplicate_pending_requests() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let first = cached_playlist_row("spotify:track:first");
    app.playlist_pages.insert(
        "scroll".into(),
        PlaylistPage {
            generation: 7,
            items_generation: 7,
            tail_checked: true,
            cache_checked: true,
            items: PagedList {
                items: vec![first; 50],
                total: Some(1000),
                next_offset: Some(50),
                loaded_once: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    app.load_window(Page::Playlist("scroll".into()), 720);
    app.load_window(Page::Playlist("scroll".into()), 730);
    assert_eq!(
        app.backend.take_playlist_item_requests(),
        vec![("scroll".into(), 700, 7)]
    );
    app.handle_api(ApiResponse::PlaylistItems {
        id: "scroll".into(),
        offset: 700,
        generation: 7,
        result: Ok(crate::api::models::Page {
            items: vec![cached_playlist_row("spotify:track:distant"); 50],
            total: 1000,
            offset: 700,
            limit: 50,
            next: Some("next".into()),
        }),
    });
    app.load_window(Page::Playlist("scroll".into()), 10);
    assert!(app.backend.take_playlist_item_requests().is_empty());
    assert_eq!(app.playlist_pages["scroll"].items.base_offset, 0);
    assert_eq!(app.playlist_pages["scroll"].items.total, Some(1000));
}

#[test]
fn sorting_an_album_invalidates_the_in_flight_window() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.load_generation = 7;
    app.album_pages.insert(
        "album".into(),
        AlbumPage {
            generation: 7,
            tracks: PagedList {
                base_offset: 150,
                total: Some(200),
                loading: true,
                window_request: Some(150),
                next_offset: Some(150),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    app.table_sorts.insert(
        Page::Album("album".into()),
        TableSort {
            column: SortColumn::Title,
            ascending: true,
        },
    );
    app.load_more(Page::Album("album".into()));
    let generation = app.album_pages["album"].generation;
    app.handle_api(ApiResponse::AlbumTracks {
        id: "album".into(),
        offset: 0,
        generation,
        result: Ok(crate::api::models::Page {
            items: vec![Track::default(); 50],
            total: 200,
            offset: 0,
            limit: 50,
            next: Some("next".into()),
        }),
    });
    app.handle_api(ApiResponse::AlbumTracks {
        id: "album".into(),
        offset: 150,
        generation: 7,
        result: Ok(crate::api::models::Page {
            items: vec![Track::default(); 50],
            total: 200,
            offset: 150,
            limit: 50,
            next: None,
        }),
    });
    assert_eq!(app.album_pages["album"].tracks.items.len(), 50);
    assert_eq!(app.album_pages["album"].tracks.next_offset, Some(50));
}

#[test]
fn null_album_slots_are_not_shuffle_candidates() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let album: crate::api::models::Album = serde_json::from_str(r#"{"tracks":{"items":[{"uri":"spotify:track:a"},null,{"uri":"spotify:track:c"}],"total":3}}"#).unwrap();
    let mut page = AlbumPage::default();
    page.tracks.absorb(0, album.tracks.unwrap());
    app.album_pages.insert("album".into(), page);
    assert_eq!(
        app.context_track_uris("spotify:album:album"),
        Some(vec!["spotify:track:a".into(), "spotify:track:c".into()])
    );
}

#[test]
fn album_window_from_an_evicted_generation_cannot_replace_current_rows() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.album_pages.insert(
        "album".into(),
        AlbumPage {
            generation: 8,
            ..Default::default()
        },
    );
    app.handle_api(ApiResponse::AlbumTracks {
        id: "album".into(),
        offset: 150,
        generation: 7,
        result: Ok(crate::api::models::Page {
            items: vec![Track::default()],
            total: 200,
            ..Default::default()
        }),
    });
    assert!(app.album_pages["album"].tracks.items.is_empty());
}

#[test]
fn a_distant_playlist_position_needs_one_direct_request() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.playlist_pages.insert(
        "large".into(),
        PlaylistPage {
            generation: 3,
            playlist: Loadable::Loaded(Playlist {
                snapshot_id: Some("current".into()),
                ..Default::default()
            }),
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:first")],
                total: Some(10_000),
                next_offset: Some(50),
                loaded_once: true,
                ..Default::default()
            },
            items_generation: 3,
            cache_checked: true,
            tail_checked: true,
            ..Default::default()
        },
    );
    let _ = app.backend.take_playlist_item_requests();

    // Dragging the scrollbar far down asks for that window directly.
    app.apply(
        Action::LoadWindow {
            page: Page::Playlist("large".into()),
            position: 6_906,
        },
        &egui::Context::default(),
    );

    let requests = app.backend.take_playlist_item_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, "large");
    assert_eq!(requests[0].1, 6_900);
    let generation = requests[0].2;
    let page = &app.playlist_pages["large"];
    assert_eq!(page.generation, generation);
    assert_eq!(page.items.base_offset, 6_900);
    assert_eq!(page.items.next_offset, Some(6_900));
    assert!(page.items.items.is_empty());

    app.handle_api(ApiResponse::PlaylistItems {
        id: "large".into(),
        offset: 6_900,
        generation,
        result: Ok(crate::api::models::Page {
            items: vec![cached_playlist_row("spotify:track:6901")],
            total: 10_000,
            limit: PLAYLIST_PAGE_SIZE,
            offset: 6_900,
            next: Some("next".into()),
        }),
    });
    let page = &app.playlist_pages["large"];
    assert_eq!(page.items.base_offset, 6_900);
    assert_eq!(page.items.items.len(), 1);
    assert_eq!(page.items_generation, generation);

    // Filtering keeps its existing whole-list meaning. It restarts from
    // the beginning instead of pretending the distant window is all.
    app.playlist_pages
        .get_mut("large")
        .expect("the playlist")
        .filter = "track".into();
    let _ = app.backend.take_playlist_item_requests();
    app.load_more(Page::Playlist("large".into()));
    let requests = app.backend.take_playlist_item_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].1, 0);
    assert_eq!(app.playlist_pages["large"].items.base_offset, 0);
}

#[test]
fn refresh_metadata_cannot_cache_rows_from_the_previous_generation() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    app.playlist_pages.insert(
        "changed".into(),
        PlaylistPage {
            generation: 9,
            items_generation: 8,
            playlist: Loadable::Loaded(Playlist {
                snapshot_id: Some("old".into()),
                ..Default::default()
            }),
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:old")],
                total: Some(500),
                next_offset: Some(50),
                loaded_once: true,
                ..Default::default()
            },
            cache_checked: true,
            tail_checked: true,
            ..Default::default()
        },
    );

    app.handle_api(ApiResponse::Playlist {
        id: "changed".into(),
        generation: 9,
        result: Ok(Playlist {
            snapshot_id: Some("new".into()),
            ..Default::default()
        }),
    });

    let page = &app.playlist_pages["changed"];
    assert_eq!(page.cache_saved_through, None);
    assert_eq!(page.items_generation, 8);
    assert_eq!(
        page.items.items[0].playable().map(PlayableItem::uri),
        Some("spotify:track:old")
    );

    app.handle_api(ApiResponse::PlaylistItems {
        id: "changed".into(),
        offset: 0,
        generation: 9,
        result: Ok(crate::api::models::Page {
            items: vec![cached_playlist_row("spotify:track:new")],
            total: 500,
            limit: PLAYLIST_PAGE_SIZE,
            offset: 0,
            next: Some("next".into()),
        }),
    });
    let page = &app.playlist_pages["changed"];
    assert_eq!(page.items_generation, 9);
    assert_eq!(page.cache_saved_through, None);
    assert!(page.cache_write_pending.is_some());
    app.receive_playlist_cache_stored("alice", "changed", 9, "new", true);
    let page = &app.playlist_pages["changed"];
    assert_eq!(page.cache_saved_through, Some(50));
    assert_eq!(
        page.items.items[0].playable().map(PlayableItem::uri),
        Some("spotify:track:new")
    );
}

/// Opens the demo playlist with its second song repeated at row 3 and
/// clicks one row the way a screen reader or a double-click does.
fn click_playlist_row(row: usize) -> (App, Vec<String>) {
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
    {
        let items = &mut app.playlist_pages.get_mut("pl1").unwrap().items;
        items.items[3] = items.items[1].clone();
        items.revision = items.revision.wrapping_add(1);
    }
    let rows = app.context_track_uris("spotify:playlist:pl1").unwrap();
    assert_eq!(rows[1], rows[3]);
    app.open(Page::Playlist("pl1".into()));
    let song = app.playlist_pages["pl1"].items.items[row]
        .playable()
        .unwrap()
        .clone();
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
            |ui| crate::ui::collection::playlist(&mut app, ui, "pl1"),
        );
        output.textures_delta.clear();
        app.apply_actions(&ctx);
        output.platform_output.accesskit_update.unwrap()
    };
    draw(Vec::new());
    let tree = draw(Vec::new());
    let label = format!("Play {}, {}", song.name(), song.subtitle());
    let mut copies: Vec<_> = tree
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Button && node.label() == Some(&label))
        .map(|(id, node)| (*id, node.bounds().unwrap().y0))
        .collect();
    copies.sort_by(|a, b| a.1.total_cmp(&b.1));
    let target = match row {
        1 => copies[0].0,
        3 => copies[1].0,
        _ => copies[0].0,
    };
    draw(vec![egui::Event::AccessKitActionRequest(ActionRequest {
        target_tree: TreeId::ROOT,
        target_node: target,
        action: AccessibleAction::Click,
        data: None,
    })]);
    (app, rows)
}

fn pl1_row() -> RowContext {
    RowContext::Context {
        uri: "spotify:playlist:pl1".into(),
        editable_playlist: None,
    }
}

#[test]
fn the_second_copy_of_a_repeated_song_starts_there_and_alone_shows_playing() {
    let (mut app, rows) = click_playlist_row(3);
    let request = app.queued_play.as_ref().expect("waiting for the engine");
    assert_eq!(request.context_uri.as_deref(), Some("spotify:playlist:pl1"));
    assert_eq!(
        request.offset_uri, None,
        "by URI Spotify would start the first copy"
    );
    assert_eq!(request.offset_position, Some(3));
    assert_eq!(local_load(request, false).offset_index, Some(3));
    // The interface names the song at once and spins on its row alone.
    assert_eq!(app.current_track_uri().as_deref(), Some(rows[3].as_str()));
    assert!(app.play_pending(&rows[3]));
    assert!(app.row_is_played_copy(&pl1_row(), 3, &rows[3]));
    assert!(!app.row_is_played_copy(&pl1_row(), 1, &rows[3]));
    // Another list holding the song still shows it as playing.
    let elsewhere = RowContext::Uris(Arc::from([rows[3].clone()]));
    assert!(app.row_is_played_copy(&elsewhere, 0, &rows[3]));
    app.backend.shutdown();
}

#[test]
fn the_first_copy_of_a_repeated_song_leaves_the_second_an_ordinary_row() {
    let (mut app, rows) = click_playlist_row(1);
    let request = app.queued_play.as_ref().expect("waiting for the engine");
    assert_eq!(request.offset_position, Some(1));
    assert_eq!(app.current_track_uri().as_deref(), Some(rows[1].as_str()));
    assert!(app.row_is_played_copy(&pl1_row(), 1, &rows[1]));
    assert!(!app.row_is_played_copy(&pl1_row(), 3, &rows[1]));

    // A song in the playlist once still starts by its URI, and no
    // remembered row outlives the play that set it.
    app.actions.push(Action::PlayFromRow {
        context: pl1_row(),
        uri: rows[5].clone(),
        index: 5,
    });
    app.apply_actions(&egui::Context::default());
    let request = app.queued_play.as_ref().expect("waiting for the engine");
    assert_eq!(request.offset_uri.as_deref(), Some(rows[5].as_str()));
    assert_eq!(request.offset_position, None);
    assert!(app.row_is_played_copy(&pl1_row(), 1, &rows[1]));
    assert!(app.row_is_played_copy(&pl1_row(), 3, &rows[1]));
    app.backend.shutdown();
}

#[test]
fn a_liked_row_keeps_showing_playing_after_a_song_above_it_is_unliked() {
    let mut app = headless_app();
    crate::demo::populate(&mut app);
    app.remote = None;
    app.selected_device = None;
    app.local.connected = false;
    let liked = RowContext::Context {
        uri: "spotify:user:demo:collection".into(),
        editable_playlist: None,
    };
    // A middle row, and the last row, whose old place is then past the end.
    for last in [false, true] {
        let row = if last {
            app.library.liked.items.len() - 1
        } else {
            1
        };
        let song = app.library.liked.items[row].track.uri.clone();
        app.actions.push(Action::PlayFromRow {
            context: liked.clone(),
            uri: song.clone(),
            index: row as u32,
        });
        app.apply_actions(&egui::Context::default());
        assert!(app.row_is_played_copy(&liked, row, &song));
        assert!(!app.row_is_played_copy(&liked, 0, &song));

        // Unliking the song above moves the playing song up a row.
        let rows = &mut app.library.liked;
        rows.items.remove(0);
        rows.revision = rows.revision.wrapping_add(1);
        assert!(app.row_is_played_copy(&liked, row - 1, &song));
    }
    app.backend.shutdown();
}

#[test]
fn playlist_play_button_starts_at_the_first_row_instead_of_the_resume_track() {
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
    let context = "spotify:playlist:pl1";
    let rows = app.context_track_uris(context).unwrap();
    app.resume_context = Some(context.into());
    app.resume_track = Some(rows[7].clone());
    app.resume_position_ms = 23_000;
    app.open(Page::Playlist("pl1".into()));
    assert!(matches!(app.target(), Target::Local));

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
            |ui| crate::ui::collection::playlist(&mut app, ui, "pl1"),
        );
        output.textures_delta.clear();
        app.apply_actions(&ctx);
        output.platform_output.accesskit_update.unwrap()
    };
    draw(Vec::new());
    let tree = draw(Vec::new());
    let button = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Play"))
        .expect("the playlist Play button")
        .0;
    draw(vec![egui::Event::AccessKitActionRequest(ActionRequest {
        target_tree: TreeId::ROOT,
        target_node: button,
        action: AccessibleAction::Click,
        data: None,
    })]);

    let request = app
        .queued_play
        .as_ref()
        .expect("waiting for the local engine");
    assert_eq!(request.context_uri.as_deref(), Some(context));
    assert_eq!(request.offset_uri.as_deref(), Some(rows[0].as_str()));
    assert_eq!(request.position_ms, 0);
    assert!(
        request.uris.is_empty(),
        "retain the full Spotify playlist context"
    );
    let load = local_load(request, false);
    assert_eq!(load.offset_uri, Some(rows[0].clone()));
    assert_eq!(load.context_uri.as_deref(), Some(context));
    assert_eq!(app.now_playing().unwrap().uri, rows[0]);
    assert_eq!(app.now_playing().unwrap().position_ms, 0);
    app.holds
        .intent
        .backdate(PLAYBACK_HOLD + Duration::from_secs(1));
    assert_eq!(app.now_playing().unwrap().uri, rows[0]);
    assert_eq!(app.current_track_uri().as_deref(), Some(rows[0].as_str()));

    // A ready notification may replay the pending request before the
    // engine connects. Keep the song chosen at the click even if the
    // playlist has refreshed in the meantime.
    app.playlist_pages
        .get_mut("pl1")
        .unwrap()
        .items
        .items
        .swap(0, 7);
    app.handle_playback(LocalPlayback::Ready {
        device_id: "demo-local".into(),
    });
    assert_eq!(
        app.queued_play.as_ref().unwrap().offset_uri.as_deref(),
        Some(rows[0].as_str())
    );
    app.handle_playback(LocalPlayback::Failed("test connection failure".into()));
    assert!(app.requested_track_preview().is_none());
    app.backend.shutdown();
}

#[test]
fn playlist_play_without_its_prefix_requests_position_zero() {
    for base_offset in [None, Some(0), Some(6_900)] {
        let mut app = headless_app();
        if let Some(base_offset) = base_offset {
            app.playlist_pages.insert(
                "large".into(),
                PlaylistPage {
                    items: PagedList {
                        base_offset,
                        items: if base_offset == 0 {
                            Vec::new()
                        } else {
                            vec![cached_playlist_row("spotify:track:middle")]
                        },
                        ..Default::default()
                    },
                    ..Default::default()
                },
            );
        }
        app.play_request(PlayRequest::context("spotify:playlist:large"), false);
        let request = app.queued_play.as_ref().unwrap();
        assert_eq!(request.offset_uri, None, "base offset {base_offset:?}");
        assert_eq!(request.offset_position, Some(0));
        let load = local_load(request, false);
        assert_eq!(load.context_uri.as_deref(), Some("spotify:playlist:large"));
        assert_eq!(load.offset_index, Some(0));
        assert!(load.uris.is_empty());
    }
}

#[test]
fn playlist_play_skips_missing_local_and_unavailable_prefix_rows() {
    let mut app = headless_app();
    let mut local = cached_playlist_row("spotify:local:artist:album:track");
    local.is_local = true;
    let mut unavailable = cached_playlist_row("spotify:track:unavailable");
    let Some(PlayableItem::Track(track)) = unavailable.item.as_mut() else {
        panic!("a track fixture");
    };
    track.is_playable = Some(false);
    app.playlist_pages.insert(
        "playlist".into(),
        PlaylistPage {
            items: PagedList {
                items: vec![
                    Default::default(),
                    local,
                    unavailable,
                    cached_playlist_row("spotify:track:first"),
                    cached_playlist_row("spotify:track:second"),
                ],
                ..Default::default()
            },
            ..Default::default()
        },
    );
    app.play_request(PlayRequest::context("spotify:playlist:playlist"), false);
    assert_eq!(
        app.queued_play.as_ref().unwrap().offset_uri.as_deref(),
        Some("spotify:track:first")
    );
}

#[test]
fn playlist_start_keeps_explicit_rows_and_shuffle_choices() {
    let mut app = headless_app();
    app.playlist_pages.insert(
        "playlist".into(),
        PlaylistPage {
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:first")],
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let context = "spotify:playlist:playlist";
    for shuffle in [false, true] {
        app.shuffle_wanted = shuffle;
        for request in [
            PlayRequest::context(context).starting_at_uri("spotify:track:chosen"),
            PlayRequest::context(context).starting_at_index(7),
            PlayRequest::tracks(vec!["spotify:track:sorted-first".into()]).starting_at_index(0),
        ] {
            app.play_request(request.clone(), false);
            let queued = app.queued_play.as_ref().unwrap();
            assert_eq!(queued.offset_uri, request.offset_uri);
            assert_eq!(queued.offset_position, request.offset_position);
            assert_eq!(queued.uris, request.uris);
        }
    }
    // With no loaded prefix, local shuffle must still choose its own
    // random start, rather than receiving the unshuffled position zero.
    app.playlist_pages.clear();
    app.play_request(PlayRequest::context(context), false);
    let request = app.queued_play.as_ref().unwrap();
    assert_eq!(request.offset_uri, None);
    assert_eq!(request.offset_position, None);
}

/// A playlist shared by invitation takes songs once Spotify's rootlist
/// says so, though the Web API calls it neither owned nor collaborative.
#[test]
fn a_playlist_shared_by_invitation_takes_songs() {
    // #given a friend's playlist in the library
    let mut app = headless_app();
    app.user = Some(User {
        id: "me".into(),
        ..User::default()
    });
    let theirs = Playlist {
        id: "shared".into(),
        name: "the Best Music Ever".into(),
        uri: "spotify:playlist:shared".into(),
        owner: crate::api::models::Owner {
            id: Some("friend".into()),
            ..Default::default()
        },
        ..Playlist::default()
    };
    let mut mine = theirs.clone();
    mine.id = "mine".into();
    mine.uri = "spotify:playlist:mine".into();
    mine.owner.id = Some("me".into());
    let mut public = theirs.clone();
    public.id = "public".into();
    public.uri = "spotify:playlist:public".into();
    app.library.playlists = Loadable::Loaded(vec![theirs.clone(), mine.clone(), public]);

    // #then only the account's own takes songs before Spotify's word
    assert!(app.can_edit_playlist(&mine));
    assert!(!app.can_edit_playlist(&theirs));
    assert_eq!(
        app.editable_playlists(),
        vec![("mine".to_string(), "the Best Music Ever".to_string())]
    );

    // #when the rootlist names the friend's playlist among the editable
    app.handle_backend_events(vec![Event::Rootlist {
        result: Ok(crate::player::Rootlist {
            entries: vec![crate::player::RootlistEntry::Playlist(
                "spotify:playlist:shared".into(),
            )],
            editable: ["spotify:playlist:shared".to_string()]
                .into_iter()
                .collect(),
        }),
    }]);

    // #then it takes songs, and the followed public one still does not
    assert!(app.can_edit_playlist(&theirs));
    let editable: Vec<String> = app
        .editable_playlists()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(editable, ["shared", "mine"]);
}

/// The player bar menu offers removal only while the playing track
/// comes from a playlist the account may edit.
#[test]
fn player_bar_menu_knows_its_editable_playlist() {
    // #given an owned playlist, a friend's, and one known by its page
    let mut app = headless_app();
    app.user = Some(User {
        id: "me".into(),
        ..User::default()
    });
    let mine = Playlist {
        id: "mine".into(),
        name: "Mine".into(),
        uri: "spotify:playlist:mine".into(),
        owner: crate::api::models::Owner {
            id: Some("me".into()),
            ..Default::default()
        },
        snapshot_id: Some("snap1".into()),
        ..Playlist::default()
    };
    let theirs = Playlist {
        id: "theirs".into(),
        name: "Theirs".into(),
        uri: "spotify:playlist:theirs".into(),
        owner: crate::api::models::Owner {
            id: Some("friend".into()),
            ..Default::default()
        },
        ..Playlist::default()
    };
    app.library.playlists = Loadable::Loaded(vec![mine.clone(), theirs]);
    app.playlist_pages.insert(
        "paged".into(),
        PlaylistPage {
            playlist: Loadable::Loaded(Playlist {
                id: "paged".into(),
                uri: "spotify:playlist:paged".into(),
                owner: crate::api::models::Owner {
                    id: Some("me".into()),
                    ..Default::default()
                },
                snapshot_id: Some("snap9".into()),
                ..Playlist::default()
            }),
            ..Default::default()
        },
    );
    let assume = |app: &mut App, uri: &str| {
        app.holds.assumed_context.set(AssumedContext {
            uri: uri.into(),
            shuffle: None,
        });
    };

    // #when the owned playlist plays, its snapshot rides along
    assume(&mut app, "spotify:playlist:mine");
    assert_eq!(
        app.editable_context_playlist(),
        Some(RowContext::Context {
            uri: "spotify:playlist:mine".into(),
            editable_playlist: Some(("mine".into(), Some("snap1".into()))),
        })
    );

    // #when the page alone knows the playlist, it still counts
    assume(&mut app, "spotify:playlist:paged");
    assert_eq!(
        app.editable_context_playlist(),
        Some(RowContext::Context {
            uri: "spotify:playlist:paged".into(),
            editable_playlist: Some(("paged".into(), Some("snap9".into()))),
        })
    );

    // #then anything else stays quiet: a friend's list, an album,
    // Liked Songs, radio, and an unknown playlist
    for uri in [
        "spotify:playlist:theirs",
        "spotify:album:alb1",
        "spotify:user:me:collection",
        "spotify:station:track:xyz",
        "spotify:playlist:unloaded",
    ] {
        assume(&mut app, uri);
        assert_eq!(app.editable_context_playlist(), None, "{uri}");
    }
    app.holds.assumed_context.clear();
    assert_eq!(app.editable_context_playlist(), None, "no context");
}

/// Spotify's own apps reorder playlists while Siphon is in the
/// background (#683); coming back reads the tree again, at most every
/// `ROOTLIST_REFRESH`, once every playlist has arrived.
#[test]
fn returning_to_the_window_reads_the_playlist_tree_again() {
    let mut app = test_app("rootlist-focus");
    app.auth = AuthStatus::Connected {
        username: "listener".into(),
    };
    let reads = |app: &mut App, focused: bool| {
        let before = app.rootlist_read_at;
        let wait = app.window_focus(Some(focused));
        (app.rootlist_read_at != before, wait)
    };
    app.window_focus(Some(false));
    assert_eq!(reads(&mut app, true), (false, None), "playlists loading");
    app.library.playlists = Loadable::Loaded(Vec::new());
    app.library.playlists_next = Some(50);
    assert_eq!(reads(&mut app, true), (false, None), "more to come");
    app.load_more(Page::Home);
    assert_eq!(app.library.playlists_asked, Some(50));
    assert_eq!(reads(&mut app, true), (false, None), "page on its way");
    app.library.playlists_asked = None;
    // The first read clears the request.
    app.read_rootlist();
    assert_eq!(reads(&mut app, true), (false, None), "already read");

    // Coming back soon after a read waits for the rest of the interval,
    // then reads while the window stays focused.
    app.window_focus(Some(false));
    let (read, wait) = reads(&mut app, true);
    assert!(!read);
    assert!(wait.is_some_and(|wait| wait <= ROOTLIST_REFRESH));
    app.rootlist_read_at = Some(Instant::now() - ROOTLIST_REFRESH);
    assert_eq!(reads(&mut app, true), (true, None));
    assert_eq!(reads(&mut app, true), (false, None), "staying focused");

    // A frame that does not say whether it has focus, such as one run
    // without a window, is no return.
    app.rootlist_read_at = Some(Instant::now() - ROOTLIST_REFRESH);
    app.window_focus(Some(false));
    assert_eq!(app.window_focus(None), None);
    assert!(!app.rootlist_wanted, "no word on focus");

    // A return long after the last read reads at once.
    app.rootlist_read_at = Some(Instant::now() - ROOTLIST_REFRESH);
    app.window_focus(Some(false));
    assert_eq!(reads(&mut app, true), (true, None));

    // Closing to the tray and showing the window again is a return,
    // even when it had focus as it closed; hidden frames read nothing.
    app.rootlist_read_at = Some(Instant::now() - ROOTLIST_REFRESH);
    app.window_gone();
    assert_eq!(reads(&mut app, true), (false, None), "hidden");
    app.window_hidden = false;
    assert_eq!(reads(&mut app, true), (true, None), "shown again");

    app.auth = AuthStatus::SignedOut;
    app.rootlist_read_at = Some(Instant::now() - ROOTLIST_REFRESH);
    app.window_focus(Some(false));
    assert_eq!(reads(&mut app, true), (false, None), "signed out");
    app.backend.shutdown();
}

/// Folder order survives a restart, but only for the account that
/// supplied it; edit grants wait for a fresh session answer.
#[test]
fn the_last_playlist_tree_stays_visible_for_its_account() {
    let root = crate::test_dirs::temp_dir().join(format!(
        "spotifast-rootlist-restart-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let dirs = AppDirs {
        config: root.join("config"),
        state: root.join("state"),
        cache: root.join("cache"),
    };
    let options = || AppOptions {
        media_controls: false,
        restore_sign_in: false,
        tray: false,
        autostart: false,
    };
    let entries = vec![
        crate::player::RootlistEntry::FolderStart {
            id: "folder".into(),
            name: "Favorites".into(),
        },
        crate::player::RootlistEntry::Playlist("spotify:playlist:one".into()),
        crate::player::RootlistEntry::FolderEnd,
    ];
    let mut app = App::new(
        &Waker::default(),
        dirs.clone(),
        Settings::default(),
        options(),
    );
    app.auth = AuthStatus::Connected {
        username: "listener".into(),
    };
    app.user = Some(User {
        id: "listener".into(),
        ..User::default()
    });
    app.handle_backend_events(vec![Event::Rootlist {
        result: Ok(crate::player::Rootlist {
            entries: entries.clone(),
            editable: ["spotify:playlist:one".to_string()].into_iter().collect(),
        }),
    }]);
    assert!(app.session_dirty);
    app.save_session();
    app.flush_files();
    drop(app);

    let mut restored = App::new(
        &Waker::default(),
        dirs.clone(),
        Settings::default(),
        options(),
    );
    restored.handle_api(ApiResponse::Me(Ok(User {
        id: "someone-else".into(),
        ..User::default()
    })));
    assert!(
        restored.rootlist.is_empty(),
        "another account sees no cached tree"
    );
    restored.handle_api(ApiResponse::Me(Ok(User {
        id: "listener".into(),
        ..User::default()
    })));
    assert_eq!(restored.rootlist, entries);
    assert!(
        restored.editable_by_grant.is_empty(),
        "cached order must not cache a stale edit grant"
    );
    restored.handle_auth(AuthStatus::SignedOut);
    assert!(restored.rootlist.is_empty());
    assert_eq!(
        restored.rootlist_cache, None,
        "signing out removes the account's cached tree"
    );
    drop(restored);
    let _ = std::fs::remove_dir_all(root);
}

fn cached_liked_app() -> App {
    use crate::api::models::SavedTrack;
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app.liked_songs.cache_checked = true;
    app.load_generation = 1;
    app.liked_songs.start_refresh(1);
    app.liked_songs.absorb(
        0,
        crate::api::models::Page {
            items: (0..100)
                .map(|n| SavedTrack {
                    track: Track {
                        uri: format!("spotify:track:{n}"),
                        id: Some(n.to_string()),
                        name: format!("Song {n}"),
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .collect(),
            total: 100,
            limit: 100,
            ..Default::default()
        },
        jiff::Timestamp::now().as_second(),
    );
    app.sync_liked_songs();
    app
}

#[test]
fn liked_cache_ignores_another_account_and_late_responses_after_sign_out() {
    let mut app = cached_liked_app();
    let cache = app.liked_songs.checkpoint("alice".into(), true).unwrap();
    app.reset_data();
    app.user = Some(User {
        id: "bob".into(),
        ..Default::default()
    });
    app.ensure_liked_songs();
    let generation = app.liked_songs.generation;
    app.receive_liked_cache("alice", generation, Some(cache.clone()));
    assert!(app.library.liked.items.is_empty());
    app.handle_api(ApiResponse::SavedTracks {
        offset: 0,
        generation,
        account_id: Some("alice".into()),
        result: Ok(crate::api::models::Page {
            items: vec![crate::api::models::SavedTrack::default()],
            ..Default::default()
        }),
    });
    assert!(app.library.liked.items.is_empty());
    app.reset_data();
    app.user = None;
    app.receive_liked_cache("bob", generation, Some(cache));
    assert!(!app.liked_songs.cache_checked);
    assert!(app.library.liked.items.is_empty());
}

#[test]
fn liked_rows_added_page_by_page_match_rows_made_at_once() {
    use crate::api::models::SavedTrack;
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    app.liked_songs.cache_checked = true;
    app.liked_songs.generation = 1;
    let ctx = egui::Context::default();
    crate::theme::install(&ctx);
    let song = |n: u32| SavedTrack {
        track: Track {
            uri: format!("spotify:track:{n}"),
            name: format!("Song {n}"),
            ..Default::default()
        },
        ..Default::default()
    };
    let pages = 6;
    for page in 0..pages {
        let offset = page * 50;
        app.handle_api(ApiResponse::SavedTracks {
            offset,
            generation: 1,
            account_id: Some("alice".into()),
            result: Ok(crate::api::models::Page {
                items: (offset..offset + 50).map(song).collect(),
                total: pages * 50,
                limit: 50,
                offset,
                next: (page + 1 < pages).then(|| "next".into()),
            }),
        });
        if page == 3 {
            // An unlike between pages; through the model, since a click
            // would also start a refresh of a list this old.
            app.liked_songs
                .change("spotify:track:20".into(), false, song(20).track);
            app.sync_liked_songs();
        }
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::ui::collection::liked(&mut app, ui)
        });
        output.textures_delta.clear();
        let shown: Vec<String> = app.table_rows[&Page::LikedSongs]
            .items
            .iter()
            .map(|(item, _, _)| item.uri().to_string())
            .collect();
        let expected: Vec<String> = app
            .library
            .liked
            .items
            .iter()
            .map(|saved| saved.track.uri.clone())
            .collect();
        assert_eq!(shown, expected, "after page {page}");
    }
    assert_eq!(app.library.liked.items.len(), 299);
    app.backend.shutdown();
}

#[test]
fn liking_and_unliking_update_rows_before_the_network_answers() {
    let mut app = cached_liked_app();
    app.set_saved("spotify:track:0".into(), false);
    assert_eq!(app.library.liked.items.len(), 99);
    assert!(
        !app.library
            .liked
            .items
            .iter()
            .any(|item| item.track.uri == "spotify:track:0")
    );
    app.set_saved("spotify:track:new".into(), true);
    assert_eq!(app.library.liked.items.len(), 100);
    assert_eq!(app.library.liked.items[0].track.uri, "spotify:track:new");
    app.handle_api(ApiResponse::SavedChanged {
        uris: vec!["spotify:track:new".into()],
        saved: true,
        result: Ok(()),
    });
    assert_eq!(
        app.library.liked.items.len(),
        100,
        "acknowledging a like does not clear the list"
    );
    assert_eq!(app.library.liked.items[0].track.uri, "spotify:track:new");
    app.handle_api(ApiResponse::Contains {
        uris: vec!["spotify:track:new".into()],
        result: Ok(vec![false]),
    });
    assert_eq!(app.is_saved("spotify:track:new"), Some(true));
}

#[test]
fn manual_liked_refresh_keeps_rows_sort_and_selection_while_loading() {
    let mut app = cached_liked_app();
    let sort = TableSort {
        column: SortColumn::Title,
        ascending: false,
    };
    app.table_sorts.insert(Page::LikedSongs, sort);
    app.pick_row(&Page::LikedSongs, "liked", 7, RowPick::Only, 100);
    let revision = app.library.liked.revision;
    app.refresh_liked_songs();
    assert_eq!(app.library.liked.items.len(), 100);
    assert_eq!(app.library.liked.revision, revision);
    assert_eq!(app.table_sorts[&Page::LikedSongs], sort);
    assert_eq!(picked(&app, &Page::LikedSongs), vec![7]);
    assert!(app.library.liked.loading);
    app.handle_api(ApiResponse::SavedTracks {
        offset: 0,
        generation: 1,
        account_id: Some("alice".into()),
        result: Ok(crate::api::models::Page::default()),
    });
    assert_eq!(
        app.library.liked.items.len(),
        100,
        "a previous load cannot replace current rows"
    );
}

/// Unliking a song shortens Liked Songs. The table caches its row order
/// against the list's revision, so a silent removal leaves the cache
/// pointing past the end of the rows and the next frame panics.
#[test]
fn unliking_a_song_moves_the_liked_revision() {
    use crate::api::models::SavedTrack;

    let saved = |uri: &str| SavedTrack {
        added_at: None,
        track: Track {
            uri: uri.into(),
            ..Default::default()
        },
    };
    let mut app = headless_app();
    app.library.liked.items = vec![saved("spotify:track:stays"), saved("spotify:track:goes")];
    app.library.liked.total = Some(2);
    app.library.liked.loaded_once = true;
    let before = app.library.liked.revision;

    app.handle_api(ApiResponse::SavedChanged {
        uris: vec!["spotify:track:goes".into()],
        saved: false,
        result: Ok(()),
    });

    let uris: Vec<&str> = app
        .library
        .liked
        .items
        .iter()
        .map(|item| item.track.uri.as_str())
        .collect();
    assert_eq!(uris, vec!["spotify:track:stays"], "the song is gone");
    assert_eq!(app.library.liked.total, Some(1));
    assert_ne!(
        app.library.liked.revision, before,
        "the shorter list must invalidate the table's cached row order"
    );
}

#[test]
fn offline_ensure_loaded_suppresses_network_requests() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "listener".into(),
    };
    app.network_reachable = false;
    app.ensure_loaded(Page::Playlist("offline_playlist".into()));

    assert!(app.backend.take_playlist_item_requests().is_empty());
    assert_eq!(
        app.playlist_pages["offline_playlist"].playlist,
        Loadable::NotLoaded
    );
    assert!(!app.playlist_pages["offline_playlist"].items.loading);
}

/// A playlist whose rows never arrive is asked for again on every pass;
/// its disk cache is read once per generation, not on every pass.
#[test]
fn a_playlist_that_never_loads_reads_its_disk_cache_once() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "listener".into(),
    };
    let id = "never_loads".to_string();
    app.network_reachable = false;
    for _ in 0..3 {
        app.ensure_loaded(Page::Playlist(id.clone()));
    }
    let generation = app.playlist_pages[&id].generation;
    assert_eq!(app.playlist_cache_reads, vec![(id.clone(), generation)]);
    // Online, each failed read of the rows asks again; the cache does not.
    app.network_reachable = true;
    for _ in 0..3 {
        app.ensure_loaded(Page::Playlist(id.clone()));
        let page = app.playlist_pages.get_mut(&id).unwrap();
        page.items.loading = false;
        page.playlist = Loadable::NotLoaded;
    }
    assert_eq!(app.backend.take_playlist_item_requests().len(), 3);
    assert_eq!(app.playlist_cache_reads.len(), 1);
    // A new generation reads its own cache once.
    app.playlist_pages.get_mut(&id).unwrap().generation = generation + 1;
    app.ensure_loaded(Page::Playlist(id.clone()));
    app.ensure_loaded(Page::Playlist(id.clone()));
    assert_eq!(
        app.playlist_cache_reads,
        vec![(id.clone(), generation), (id, generation + 1)]
    );
    app.backend.shutdown();
}

/// A playlist opened before the profile arrived has its cache answer
/// set aside, as it cannot be matched to an account yet. Signing in
/// reads the cache again rather than leaving the page without it.
#[test]
fn a_playlist_opened_before_the_profile_reads_its_disk_cache_again() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "listener".into(),
    };
    let id = "opened_early".to_string();
    app.network_reachable = false;
    app.ensure_loaded(Page::Playlist(id.clone()));
    let generation = app.playlist_pages[&id].generation;
    app.receive_playlist_cache("listener", &id, generation, None);
    assert!(!app.playlist_pages[&id].cache_checked);
    app.ensure_loaded(Page::Playlist(id.clone()));
    assert_eq!(app.playlist_cache_reads.len(), 1);

    app.handle_api(ApiResponse::Me(Ok(User {
        id: "listener".into(),
        ..User::default()
    })));
    app.ensure_loaded(Page::Playlist(id.clone()));
    assert_eq!(
        app.playlist_cache_reads,
        vec![(id.clone(), generation), (id.clone(), generation)]
    );
    app.receive_playlist_cache("listener", &id, generation, None);
    assert!(app.playlist_pages[&id].cache_checked);

    // Once answered, the profile coming again reads nothing more.
    app.handle_api(ApiResponse::Me(Ok(User {
        id: "listener".into(),
        ..User::default()
    })));
    app.ensure_loaded(Page::Playlist(id.clone()));
    assert_eq!(app.playlist_cache_reads.len(), 2);
    app.backend.shutdown();
}

#[test]
fn offline_cached_playlist_preserves_content() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "listener".into(),
    };
    let page = PlaylistPage {
        playlist: Loadable::Loaded(Playlist {
            id: "cached_pl".into(),
            name: "Cached Playlist".into(),
            ..Default::default()
        }),
        items: PagedList {
            items: vec![cached_playlist_row("spotify:track:cached_song")],
            total: Some(1),
            loaded_once: true,
            ..Default::default()
        },
        ..Default::default()
    };
    app.playlist_pages.insert("cached_pl".into(), page);
    app.network_reachable = false;

    app.ensure_loaded(Page::Playlist("cached_pl".into()));

    assert!(app.backend.take_playlist_item_requests().is_empty());
    assert_eq!(app.playlist_pages["cached_pl"].items.items.len(), 1);
    assert!(app.playlist_pages["cached_pl"].playlist.get().is_some());
}

#[test]
fn offline_load_more_is_suppressed() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "listener".into(),
    };
    let page = PlaylistPage {
        items: PagedList {
            items: vec![],
            total: Some(100),
            next_offset: Some(50),
            loaded_once: true,
            ..Default::default()
        },
        ..Default::default()
    };
    app.playlist_pages.insert("cached_pl".into(), page);
    app.network_reachable = false;

    app.load_more(Page::Playlist("cached_pl".into()));

    assert!(app.backend.take_playlist_item_requests().is_empty());
    assert!(!app.playlist_pages["cached_pl"].items.loading);
}

#[test]
fn network_restored_recovers_incomplete_active_page() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "listener".into(),
    };
    app.network_reachable = false;
    app.open(Page::Playlist("incomplete_pl".into()));

    assert!(app.backend.take_playlist_item_requests().is_empty());

    app.handle_backend_events(vec![Event::NetworkStatus(true)]);

    assert!(app.network_reachable);
    assert_eq!(app.backend.take_playlist_item_requests().len(), 1);
}

#[test]
fn network_restored_does_not_refetch_complete_cached_page() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "listener".into(),
    };
    let page = PlaylistPage {
        playlist: Loadable::Loaded(Playlist {
            id: "complete_pl".into(),
            ..Default::default()
        }),
        items: PagedList {
            items: vec![cached_playlist_row("spotify:track:1")],
            total: Some(1),
            loaded_once: true,
            next_offset: None,
            ..Default::default()
        },
        ..Default::default()
    };
    app.playlist_pages.insert("complete_pl".into(), page);
    app.open(Page::Playlist("complete_pl".into()));
    let _ = app.backend.take_playlist_item_requests();

    app.network_reachable = false;
    app.handle_backend_events(vec![Event::NetworkStatus(true)]);

    assert!(app.network_reachable);
    assert!(
        app.backend.take_playlist_item_requests().is_empty(),
        "complete cached page must not be refetched on network restoration"
    );
    assert_eq!(app.playlist_pages["complete_pl"].items.items.len(), 1);
}

#[test]
fn duplicate_network_reachability_events_do_not_refetch() {
    let mut app = headless_app();
    app.auth = AuthStatus::Connected {
        username: "listener".into(),
    };
    app.open(Page::Playlist("incomplete_pl".into()));
    app.network_reachable = true;
    let _ = app.backend.take_playlist_item_requests();

    // Already reachable: duplicate reachability event must not trigger recovery
    app.handle_backend_events(vec![Event::NetworkStatus(true)]);

    assert!(app.backend.take_playlist_item_requests().is_empty());
}

#[test]
fn fresh_soundcloud_metadata_wins_over_legacy_cache_copies() {
    let mut app = headless_app();
    let uri = "soundcloud:track:7";
    let old = Track {
        name: "Old details".into(),
        ..song(uri)
    };
    app.track_cache.insert("7".into(), old.clone());
    let fresh = Track {
        name: "Current details".into(),
        preview_only: true,
        ..old.clone()
    };
    app.cache_soundcloud_tracks(std::slice::from_ref(&fresh));
    assert_eq!(app.soundcloud_track(uri), Some(&fresh));
    app.track_cache.remove(uri);
    assert_eq!(
        app.soundcloud_track(uri),
        Some(&old),
        "old caches remain readable"
    );
    app.track_cache.insert(uri.into(), song("spotify:track:7"));
    assert_eq!(
        app.soundcloud_track(uri),
        Some(&old),
        "a mismatched URI cannot supply metadata"
    );
    app.backend.shutdown();
}

/// A complete page for the Spotify playlist `id` holding `uris`.
fn read_playlist(app: &mut App, id: &str, uris: &[&str]) {
    app.playlist_pages.insert(
        id.into(),
        PlaylistPage {
            items: PagedList {
                items: uris.iter().copied().map(cached_playlist_row).collect(),
                total: Some(uris.len() as u32),
                next_offset: None,
                loaded_once: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
}

fn duplicates_found(app: &mut App, playlist_id: &str, uri: &str) {
    app.handle_api(ApiResponse::PlaylistDuplicatesChecked {
        position: None,
        playlist_id: playlist_id.into(),
        playlist_name: playlist_id.to_uppercase(),
        items: vec![cached_playlist_row(uri).playable().unwrap().clone()],
        result: Ok(vec![uri.into()]),
    });
}

fn confirm_add(app: &mut App, playlist_id: &str, uri: &str) {
    app.apply(
        Action::ConfirmAddToPlaylist {
            position: None,
            playlist_id: playlist_id.into(),
            playlist_name: playlist_id.to_uppercase(),
            items: vec![cached_playlist_row(uri).playable().unwrap().clone()],
        },
        &egui::Context::default(),
    );
}

fn asking_about(app: &App) -> Option<&str> {
    match &app.dialog {
        Some(Dialog::ConfirmPlaylistDuplicates { playlist_id, .. }) => Some(playlist_id.as_str()),
        _ => None,
    }
}

fn update_playlists(app: &mut App, uri: &str, unlike: bool, add: &[(&str, &str)], remove: &[&str]) {
    app.apply(
        Action::UpdatePlaylists {
            item: Box::new(cached_playlist_row(uri).playable().unwrap().clone()),
            unlike,
            add: add
                .iter()
                .map(|(id, name)| ((*id).into(), (*name).into()))
                .collect(),
            remove: remove.iter().map(|id| (*id).into()).collect(),
        },
        &egui::Context::default(),
    );
}

/// Adding a song to several playlists that already hold it, as the heart's
/// checklist can, asks about each in turn: answering one shows the next.
#[test]
fn duplicate_questions_for_several_playlists_follow_one_another() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let uri = "spotify:track:again";

    duplicates_found(&mut app, "first", uri);
    duplicates_found(&mut app, "second", uri);
    duplicates_found(&mut app, "third", uri);

    assert_eq!(asking_about(&app), Some("first"));
    confirm_add(&mut app, "first", uri);
    assert_eq!(
        asking_about(&app),
        Some("second"),
        "Add anyway shows the next"
    );
    app.apply(Action::CloseDialog, &egui::Context::default());
    assert_eq!(asking_about(&app), Some("third"), "so does Cancel");
    confirm_add(&mut app, "third", uri);
    assert!(app.dialog.is_none());
    app.backend.shutdown();
}

/// A question that arrives while New playlist is open waits for it, and
/// a dialog opened over a question puts the question back behind it.
#[test]
fn a_duplicate_question_waits_for_new_playlist() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let ctx = egui::Context::default();
    let uri = "spotify:track:again";
    let create = Dialog::CreatePlaylist {
        name: String::new(),
        public: false,
        add_uris: vec![uri.into()],
    };
    app.apply(Action::ShowDialog(create.clone()), &ctx);

    duplicates_found(&mut app, "mix", uri);

    assert!(matches!(app.dialog, Some(Dialog::CreatePlaylist { .. })));
    app.apply(Action::CloseDialog, &ctx);
    assert_eq!(asking_about(&app), Some("mix"));

    app.apply(Action::ShowDialog(create), &ctx);
    assert!(matches!(app.dialog, Some(Dialog::CreatePlaylist { .. })));
    // Whatever closes the dialog, the question comes back once the pass
    // has run.
    app.actions.push(Action::PlaylistLinkChosen);
    app.apply_actions(&ctx);
    assert_eq!(asking_about(&app), Some("mix"));
    app.backend.shutdown();
}

#[test]
fn reset_data_drops_duplicate_questions() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let uri = "spotify:track:again";
    duplicates_found(&mut app, "first", uri);
    duplicates_found(&mut app, "second", uri);

    app.reset_data();

    assert!(
        app.dialog.is_none(),
        "the shown question names the old account's playlist"
    );
    assert!(app.duplicate_prompts.is_empty());

    app.dialog = Some(Dialog::Shortcuts);
    duplicates_found(&mut app, "first", uri);
    app.reset_data();
    assert!(
        matches!(app.dialog, Some(Dialog::Shortcuts)),
        "another dialog stays"
    );
    app.apply(Action::CloseDialog, &egui::Context::default());
    assert!(app.dialog.is_none(), "no question is left behind it");
    app.backend.shutdown();
}

/// A phone adds with ConfirmAddToPlaylist too. That closes only the
/// question it answers, never another one or an unrelated dialog.
#[test]
fn a_phone_add_does_not_dismiss_a_waiting_duplicate_question() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    duplicates_found(&mut app, "mix", "spotify:track:again");
    duplicates_found(&mut app, "later", "spotify:track:again");

    confirm_add(&mut app, "phone-target", "spotify:track:from-phone");
    assert_eq!(asking_about(&app), Some("mix"));
    confirm_add(&mut app, "mix", "spotify:track:from-phone");
    assert_eq!(
        asking_about(&app),
        Some("mix"),
        "the same playlist with another song is another question"
    );

    app.dialog = Some(Dialog::Shortcuts);
    confirm_add(&mut app, "phone-target", "spotify:track:from-phone");
    assert!(matches!(app.dialog, Some(Dialog::Shortcuts)));
    assert_eq!(app.duplicate_prompts.len(), 1, "the question waits");
    app.backend.shutdown();
}

#[test]
fn update_playlists_removes_mixed_entries_by_position() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let id = app.mixed_playlists.create("Mix".into(), String::new());
    let track = |uri: &str| Track {
        uri: uri.into(),
        ..Default::default()
    };
    app.mixed_playlists.get_mut(&id).unwrap().add_tracks(
        &[
            track("spotify:track:gone"),
            track("soundcloud:track:7"),
            track("spotify:track:gone"),
        ],
        None,
    );
    let uri = format!("{}{id}", crate::mixed_playlists::PLAYLIST_PREFIX);

    update_playlists(&mut app, "spotify:track:gone", false, &[], &[uri.as_str()]);

    let left: Vec<_> = app
        .mixed_playlists
        .get(&id)
        .unwrap()
        .entries
        .iter()
        .map(|entry| entry.track.uri.as_str())
        .collect();
    assert_eq!(left, ["soundcloud:track:7"], "every copy, and only those");
    app.backend.shutdown();
}

/// A song from elsewhere sits in this computer's additions to a Spotify
/// playlist, so unchecking it takes it out of those, not out of Spotify.
#[test]
fn update_playlists_takes_an_outside_song_out_of_this_computers_additions() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let outside = Track {
        uri: "soundcloud:track:7".into(),
        ..Default::default()
    };
    let other = Track {
        uri: "soundcloud:track:8".into(),
        ..Default::default()
    };
    for track in [&outside, &other, &outside] {
        app.playlist_overlay
            .get_mut("road")
            .entries
            .push(crate::playlist_overlay::OverlayEntry {
                entry: crate::mixed_playlists::Entry::new(track),
                ..Default::default()
            });
    }

    update_playlists(&mut app, &outside.uri, false, &[], &["road"]);

    let left: Vec<_> = app
        .playlist_overlay
        .get("road")
        .unwrap()
        .entries
        .iter()
        .map(|row| row.entry.track.uri.as_str())
        .collect();
    assert_eq!(left, [other.uri.as_str()]);
    assert!(!app.playlist_busy, "Spotify is not asked");
    app.backend.shutdown();
}

/// Unchecking a playlist whose page was not read far enough would remove
/// a song nobody saw there; only a read playlist is written to.
#[test]
fn update_playlists_never_removes_from_an_unread_spotify_playlist() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let uri = "spotify:track:honey";
    app.playlist_pages.insert(
        "partial".into(),
        PlaylistPage {
            items: PagedList {
                items: vec![cached_playlist_row("spotify:track:other")],
                total: Some(80),
                next_offset: Some(1),
                loaded_once: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    read_playlist(&mut app, "read", &[uri, "spotify:track:other"]);

    update_playlists(&mut app, uri, false, &[], &["partial", "unopened"]);

    assert!(!app.playlist_busy, "nothing is written");
    assert_eq!(app.playlist_pages["partial"].items.items.len(), 1);

    update_playlists(&mut app, uri, false, &[], &["read"]);

    assert!(app.playlist_busy, "a read playlist is written to");
    let left: Vec<_> = app.playlist_pages["read"]
        .items
        .items
        .iter()
        .filter_map(|row| row.playable().map(|item| item.uri().to_owned()))
        .collect();
    assert_eq!(left, ["spotify:track:other"]);
    app.backend.shutdown();
}

/// Done unlikes before it touches a playlist, and an unlike already made
/// elsewhere is not turned back into a like.
#[test]
fn update_playlists_unlikes_first() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let ctx = egui::Context::default();
    let uri = "spotify:track:honey";
    app.apply(Action::ToggleSaved(uri.into()), &ctx);
    assert_eq!(app.is_saved(uri), Some(true));
    let mix = app.mixed_playlists.create("Mix".into(), String::new());
    let mix_uri = format!("{}{mix}", crate::mixed_playlists::PLAYLIST_PREFIX);

    update_playlists(&mut app, uri, true, &[(mix_uri.as_str(), "Mix")], &[]);

    assert_eq!(app.is_saved(uri), Some(false));
    assert_eq!(
        app.mixed_playlists.get(&mix).unwrap().entries.len(),
        1,
        "and adds after"
    );

    update_playlists(&mut app, uri, true, &[], &[]);
    assert_eq!(
        app.is_saved(uri),
        Some(false),
        "a stale unlike stays unliked"
    );

    let soundcloud = "soundcloud:track:42";
    app.soundcloud_account = crate::soundcloud::account::Account::Session {
        user: crate::soundcloud::account::Profile {
            user_id: 4242,
            username: "Carmine".into(),
            permalink: "demo-listener".into(),
            avatar: None,
        },
        token: crate::soundcloud::account::SessionToken::parse("2-000000-dummy_session_token")
            .unwrap(),
    };
    app.soundcloud_library.edits.insert(42, true);
    assert_eq!(app.is_saved(soundcloud), Some(true));

    update_playlists(&mut app, soundcloud, true, &[], &[]);

    assert_eq!(
        app.is_saved(soundcloud),
        Some(false),
        "SoundCloud Likes too"
    );
    app.soundcloud_library.pending.clear();
    update_playlists(&mut app, soundcloud, true, &[], &[]);
    assert_eq!(
        app.is_saved(soundcloud),
        Some(false),
        "a stale unlike stays unliked"
    );
    app.backend.shutdown();
}
