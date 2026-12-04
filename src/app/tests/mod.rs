use std::sync::Arc;

use super::*;
use crate::api::models::{
    Episode, Image, Page as ApiPage, ResumePoint, SavedEpisode, SavedTrack, SearchResults,
};

mod home;
mod library;
mod misc;
mod playback;
mod queue;
mod settings;

/// A page of the library's playlists, `limit` 2, that says whether
/// more follow.
fn playlist_page(ids: &[&str], offset: u32, total: u32) -> crate::api::models::Page<Playlist> {
    crate::api::models::Page {
        items: ids
            .iter()
            .map(|id| Playlist {
                id: (*id).into(),
                uri: format!("spotify:playlist:{id}"),
                ..Playlist::default()
            })
            .collect(),
        total,
        limit: 2,
        offset,
        next: (offset + (ids.len() as u32) < total).then(|| "more".to_string()),
    }
}

fn listed_playlists(app: &App) -> Option<Vec<String>> {
    app.library.playlists.get().map(|playlists| {
        playlists
            .iter()
            .map(|playlist| playlist.id.clone())
            .collect::<Vec<_>>()
    })
}

fn playlist_ids(ids: &[&str]) -> Option<Vec<String>> {
    Some(ids.iter().map(|id| (*id).to_string()).collect())
}

fn listener_app() -> App {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.user = Some(User {
        id: "alice".into(),
        ..Default::default()
    });
    app.account_caches_generation = 7;
    app
}

fn cached_playlists(ids: &[&str]) -> Option<Vec<Playlist>> {
    Some(playlist_page(ids, 0, ids.len() as u32).items)
}

fn played(uri: &str) -> crate::api::models::PlayHistory {
    crate::api::models::PlayHistory {
        track: song(uri),
        played_at: None,
        context: None,
    }
}

fn song(uri: &str) -> Track {
    Track {
        id: Some(uri.into()),
        uri: uri.into(),
        ..Track::default()
    }
}

fn connected_listener() -> App {
    let mut app = listener_app();
    app.auth = AuthStatus::Connected {
        username: "alice".into(),
    };
    app
}

fn queued_song(uri: &str) -> crate::api::models::PlayableItem {
    crate::api::models::PlayableItem::Track(crate::api::models::Track {
        uri: uri.into(),
        ..Default::default()
    })
}

fn loaded_queue(current: &str, next: &[&str]) -> Loadable<Queue> {
    Loadable::Loaded(Queue {
        currently_playing: Some(queued_song(current)),
        queue: next.iter().map(|uri| queued_song(uri)).collect(),
    })
}

fn queue_uris(app: &App) -> (Option<String>, Vec<String>) {
    let queue = app.queue.get().expect("the queue stays loaded");
    (
        queue
            .currently_playing
            .as_ref()
            .map(|item| item.uri().to_string()),
        queue
            .queue
            .iter()
            .map(|item| item.uri().to_string())
            .collect(),
    )
}

fn picked(app: &App, page: &Page) -> Vec<usize> {
    app.picked_rows(page)
        .map(|rows| rows.iter().copied().collect())
        .unwrap_or_default()
}

fn searching(app: &mut App, query: &str) -> u64 {
    app.search.query = query.into();
    app.run_search(query.into());
    let serial = app.search.serial;
    app.handle_api(ApiResponse::SearchStarted {
        query: query.into(),
        serial,
    });
    serial
}

pub(super) fn test_app(name: &str) -> App {
    let root =
        crate::test_dirs::temp_dir().join(format!("spotifast-{name}-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut app = App::new(
        &Waker::default(),
        AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        },
        Settings::default(),
        AppOptions {
            media_controls: false,
            restore_sign_in: false,
            tray: false,
            autostart: false,
        },
    );
    app.reveal_theme_changes = false;
    app
}

fn play(uri: &str, at: &str) -> crate::api::models::PlayHistory {
    crate::api::models::PlayHistory {
        track: crate::api::models::Track {
            uri: uri.to_string(),
            ..Default::default()
        },
        played_at: Some(at.to_string()),
        context: None,
    }
}

fn history(
    items: Vec<crate::api::models::PlayHistory>,
    before: Option<&str>,
) -> crate::api::models::CursorPage<crate::api::models::PlayHistory> {
    crate::api::models::CursorPage {
        items,
        cursors: Some(crate::api::models::Cursors {
            before: before.map(str::to_string),
            after: None,
        }),
        ..Default::default()
    }
}

fn headless_app() -> App {
    // Each fixture loads session.json on construction. Sharing a root
    // lets a parallel test's save become this app's resume song, queue
    // or shuffle state, including in tests that never save themselves.
    let root = crate::test_dirs::temp_dir().join(format!(
        "spotifast-headless-test-{}-{:016x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    let dirs = AppDirs {
        config: root.join("config"),
        state: root.join("state"),
        cache: root.join("cache"),
    };
    let mut app = App::new(
        &Waker::default(),
        dirs,
        Settings::default(),
        AppOptions {
            media_controls: false,
            restore_sign_in: false,
            tray: false,
            autostart: false,
        },
    );
    app.local_ready = true;
    app
}

fn web_album(uri: &str, album_type: &str, album_group: Option<&str>) -> Album {
    Album {
        id: uri.rsplit(':').next().unwrap_or_default().into(),
        uri: uri.into(),
        album_type: Some(album_type.into()),
        album_group: album_group.map(str::to_string),
        ..Album::default()
    }
}

fn cached_playlist_row(uri: &str) -> crate::api::models::PlaylistItem {
    crate::api::models::PlaylistItem {
        item: Some(PlayableItem::Track(Track {
            uri: uri.to_string(),
            ..Default::default()
        })),
        ..Default::default()
    }
}

fn local_track(uri: &str) -> PlayableItem {
    PlayableItem::Track(Track {
        uri: uri.into(),
        is_local: true,
        ..Default::default()
    })
}

fn release(id: &str) -> Album {
    Album {
        id: id.into(),
        uri: format!("spotify:album:{id}"),
        name: id.into(),
        ..Default::default()
    }
}

fn hybrid_fixture() -> App {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.offline = true;
    let tracks: Vec<_> = ["spotify:track:a", "soundcloud:track:7", "spotify:track:a"]
        .iter()
        .map(|uri| Track {
            uri: (*uri).into(),
            name: format!("Song {uri}"),
            duration_ms: 120_000,
            ..Track::default()
        })
        .collect();
    for track in &tracks {
        app.track_cache.insert(track.uri.clone(), track.clone());
    }
    app
}

fn start_hybrid_fixture(app: &mut App) {
    app.apply(
        Action::PlayUris {
            uris: vec![
                "spotify:track:a".into(),
                "soundcloud:track:7".into(),
                "spotify:track:a".into(),
            ],
            index: 0,
        },
        &egui::Context::default(),
    );
}

include!("../youtube_tests.rs");
include!("../artist_sources_tests.rs");
include!("../remote_tests.rs");
include!("../hybrid_reliability_tests.rs");
