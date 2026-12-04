//! Windows, panels, lyrics, search, covers, friends and the rest.

use super::*;

#[test]
fn middle_clicking_a_playlist_row_autoscrolls_only_on_windows_by_default() {
    middle_click_a_playlist_row(false);
}

/// A narrow window takes width from the side panels before the top bar
/// runs out of room (#624), and the widths the listener chose come back
/// once the window widens. With the Queue open, the window's minimum
/// grows to the panels' least widths and the page's.
#[test]
fn side_panels_give_the_top_bar_its_room_and_keep_their_widths() {
    fn draw(ctx: &egui::Context, app: &mut App, width: f32) -> Vec<egui::ViewportCommand> {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 700.0),
                )),
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        output.textures_delta.clear();
        output
            .viewport_output
            .remove(&egui::ViewportId::ROOT)
            .map(|viewport| viewport.commands)
            .unwrap_or_default()
    }
    let panel = |ctx: &egui::Context, id: &str| {
        egui::containers::panel::PanelState::load(ctx, egui::Id::new(id))
            .unwrap()
            .size()
            .x
    };
    let ctx = egui::Context::default();
    let mut app = test_app("panels-give-way");
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    app.settings.sidebar_width = 400.0;
    app.settings.queue_width = 500.0;
    app.show_queue_panel = true;

    let mut commands = Vec::new();
    for _ in 0..3 {
        commands.extend(draw(&ctx, &mut app, 1000.0));
    }
    let least = crate::ui::topbar::least_width(&ctx);
    let sidebar = panel(&ctx, "sidebar");
    let queue = panel(&ctx, "queue-panel");
    assert!(
        sidebar + queue + least <= 1000.5,
        "the page keeps {} of the {least} points its bar needs",
        1000.0 - sidebar - queue
    );
    assert!(sidebar >= 210.0 && queue >= crate::theme::SIDE_PANEL_MIN_WIDTH);
    assert_eq!(app.settings.sidebar_width, 400.0);
    assert_eq!(app.settings.queue_width, 500.0);
    let min = (210.0 + crate::theme::SIDE_PANEL_MIN_WIDTH + least).round();
    assert!(
        commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::MinInnerSize(size) if size.x == min
        )),
        "the window's minimum makes room for the Queue: {commands:?}"
    );

    for _ in 0..2 {
        draw(&ctx, &mut app, 1800.0);
    }
    assert_eq!(panel(&ctx, "sidebar"), 400.0);
    assert_eq!(panel(&ctx, "queue-panel"), 500.0);

    // Closing the Queue gives the window its usual minimum back.
    app.show_queue_panel = false;
    let commands = draw(&ctx, &mut app, 1800.0);
    assert!(commands.iter().any(|command| matches!(
        command,
        egui::ViewportCommand::MinInnerSize(size)
            if size.x == crate::window::MAIN_MIN_SIZE[0]
    )));
}

/// Full-screen lyrics show no sidebar or side panel, so the window stops
/// asking for their room while they are up: a portrait screen narrower
/// than that room must still hold the full-screen window (#783). The
/// panels' minimum comes back when full screen ends.
#[test]
fn full_screen_lyrics_drop_the_side_panels_minimum_width() {
    fn draw(ctx: &egui::Context, app: &mut App, fullscreen: bool) -> Option<f32> {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 1700.0),
            )),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .fullscreen = Some(fullscreen);
        let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
        output.textures_delta.clear();
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .rev()
            .find_map(|command| match command {
                egui::ViewportCommand::MinInnerSize(size) => Some(size.x),
                _ => None,
            })
    }
    let ctx = egui::Context::default();
    let mut app = test_app("full-screen-lyrics-min-width");
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    app.settings.sidebar_visible = true;
    app.show_lyrics_panel = true;

    let panels = draw(&ctx, &mut app, false).expect("the panels raise the minimum");
    assert!(panels > crate::window::MAIN_MIN_SIZE[0], "{panels}");

    app.actions.push(Action::SetLyricsFullscreen(true));
    draw(&ctx, &mut app, false);
    assert!(app.lyrics.fullscreen.is_some());
    assert_eq!(
        draw(&ctx, &mut app, true),
        Some(crate::window::MAIN_MIN_SIZE[0]),
        "full screen asks for no room for panels it does not show"
    );
    assert_eq!(draw(&ctx, &mut app, true), None, "sent once");

    app.actions.push(Action::SetLyricsFullscreen(false));
    draw(&ctx, &mut app, true);
    assert!(app.lyrics.fullscreen.is_none());
    assert_eq!(draw(&ctx, &mut app, false), Some(panels));
    app.backend.shutdown();
}

/// Linux autoscrolls once the listener turns it on; macOS never does.
#[test]
fn middle_clicking_a_playlist_row_autoscrolls_on_linux_when_chosen() {
    middle_click_a_playlist_row(true);
}

/// Middle-clicks a real playlist row, moves over the queue, and checks
/// that the list scrolls exactly where autoscroll is on, and that the
/// click never plays the row.
fn middle_click_a_playlist_row(chosen: bool) {
    use egui::accesskit::Role;
    let on = crate::autoscroll::enabled(chosen);
    fn draw(
        ctx: &egui::Context,
        app: &mut App,
        time: u32,
        events: Vec<egui::Event>,
    ) -> egui::accesskit::TreeUpdate {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                time: Some(time as f64 / 60.0),
                events,
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.unwrap()
    }
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = test_app(if chosen {
        "autoscroll-playlist-row-chosen"
    } else {
        "autoscroll-playlist-row"
    });
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    app.settings.middle_click_autoscroll = chosen;
    app.open(Page::Playlist("pl1".into()));
    app.show_queue_panel = true;
    let playing = app.now_playing().unwrap().uri.clone();
    draw(&ctx, &mut app, 0, vec![]);
    let tree = draw(&ctx, &mut app, 1, vec![]);
    let (id, node) = tree
        .nodes
        .iter()
        .find(|(_, node)| {
            node.role() == Role::Button
                && node
                    .label()
                    .is_some_and(|label| label.starts_with("Play ") && label.contains(','))
                && node.bounds().is_some_and(|rect| {
                    rect.x0 > 250.0
                        && rect.x0 < 700.0
                        && rect.width() > 400.0
                        && rect.y0 > 60.0
                        && rect.y1 < 700.0
                })
        })
        .expect("a visible playlist row");
    let id = *id;
    let before = node.bounds().unwrap();
    let anchor = egui::pos2(before.x0 as f32 + 120.0, before.y0 as f32 + 12.0);
    draw(
        &ctx,
        &mut app,
        2,
        vec![
            egui::Event::PointerMoved(anchor),
            egui::Event::PointerButton {
                pos: anchor,
                button: egui::PointerButton::Middle,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert_eq!(
        app.autoscroll.active(),
        on,
        "only an enabled autoscroll arms the real row's scroll area"
    );
    draw(
        &ctx,
        &mut app,
        3,
        vec![egui::Event::PointerButton {
            pos: anchor,
            button: egui::PointerButton::Middle,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    for frame in 4..8 {
        draw(
            &ctx,
            &mut app,
            frame,
            // Close to the anchor, so the row scrolls but stays on screen.
            vec![egui::Event::PointerMoved(anchor + egui::vec2(300.0, 60.0))],
        );
    }
    let tree = draw(&ctx, &mut app, 8, vec![]);
    let after = tree
        .nodes
        .iter()
        .find(|(node_id, _)| *node_id == id)
        .expect("the same displayed occurrence")
        .1
        .bounds()
        .unwrap();
    if on {
        assert!(
            after.y0 < before.y0,
            "the playlist must scroll while the pointer is over Queue"
        );
    } else {
        assert_eq!(after.y0, before.y0, "middle-click must not move the list");
    }
    assert_eq!(app.now_playing().unwrap().uri, playing);
    assert_eq!(app.autoscroll.active(), on);
}

/// A press on a link or a button inside a row starts autoscroll like
/// one on the row itself: none of them uses the middle button.
#[test]
fn middle_clicking_a_link_or_button_in_a_playlist_row_autoscrolls() {
    use egui::accesskit::Role;
    let on = crate::autoscroll::enabled(true);
    fn draw(
        ctx: &egui::Context,
        app: &mut App,
        time: u32,
        events: Vec<egui::Event>,
    ) -> egui::accesskit::TreeUpdate {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                time: Some(time as f64 / 60.0),
                events,
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.unwrap()
    }
    for (role, label) in [
        (Role::Link, None),
        (Role::Button, Some("Save to Liked Songs")),
        (Role::Button, Some("More")),
    ] {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = test_app("autoscroll-row-controls");
        app.attach(&ctx);
        crate::demo::populate(&mut app);
        app.settings.middle_click_autoscroll = true;
        app.open(Page::Playlist("pl1".into()));
        draw(&ctx, &mut app, 0, vec![]);
        let tree = draw(&ctx, &mut app, 1, vec![]);
        let control = tree
            .nodes
            .iter()
            .filter_map(|(_, node)| Some((node, node.bounds()?)))
            .find(|(node, rect)| {
                node.role() == role
                    && label.is_none_or(|label| node.label() == Some(label))
                    && rect.x0 > 300.0
                    && rect.y0 > 300.0
                    && rect.y1 < 650.0
            })
            .map(|(_, rect)| egui::pos2(rect.x0 as f32 + 4.0, (rect.y0 + rect.y1) as f32 / 2.0))
            .unwrap_or_else(|| panic!("a visible {role:?} {label:?} in a row"));
        draw(&ctx, &mut app, 2, vec![egui::Event::PointerMoved(control)]);
        draw(
            &ctx,
            &mut app,
            3,
            vec![egui::Event::PointerButton {
                pos: control,
                button: egui::PointerButton::Middle,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(app.autoscroll.active(), on, "{role:?} {label:?}");
        app.backend.shutdown();
    }
}

#[test]
fn autoscroll_updates_the_real_lyrics_and_skinned_playlist_without_changing_playback() {
    for (skinned, chosen) in [(false, false), (true, false), (false, true), (true, true)] {
        let on = crate::autoscroll::enabled(chosen);
        let ctx = egui::Context::default();
        let mut app = test_app(match (skinned, chosen) {
            (false, false) => "autoscroll-lyrics",
            (true, false) => "autoscroll-skin",
            (false, true) => "autoscroll-lyrics-chosen",
            (true, true) => "autoscroll-skin-chosen",
        });
        app.attach(&ctx);
        crate::demo::populate(&mut app);
        app.settings.middle_click_autoscroll = chosen;
        app.show_queue_panel = false;
        app.show_lyrics_panel = !skinned;
        app.settings.winamp_window = skinned;
        app.settings.playlist_open = skinned;
        app.settings.skin_scale = Some(2);
        if let Loadable::Loaded(queue) = &mut app.queue {
            queue.queue = queue.queue.iter().cycle().take(80).cloned().collect();
        }
        app.lyrics.loaded = Loadable::Loaded(Some(crate::lyrics::Lyrics {
            lines: (0..80)
                .map(|i| crate::lyrics::Line {
                    at_ms: Some(i * 5000),
                    text: format!("Autoscroll lyric line {i}"),
                })
                .collect(),
            synced: true,
            instrumental: false,
        }));
        if let Some(remote) = &mut app.remote {
            remote.state.is_playing = false;
            remote.state.progress_ms = Some(0);
        }
        let playing = app.now_playing().unwrap().uri.clone();
        let mut frame = 0;
        let mut draw = |app: &mut App, events: Vec<egui::Event>| {
            frame += 1;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        if skinned {
                            egui::vec2(550.0, 580.0)
                        } else {
                            egui::vec2(1280.0, 800.0)
                        },
                    )),
                    time: Some(frame as f64 / 60.0),
                    events,
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            output.textures_delta.clear();
        };
        draw(&mut app, vec![]);
        draw(&mut app, vec![]);
        let anchor = if skinned {
            ctx.read_response(egui::Id::new(("playlist-row", 0_usize)))
                .unwrap()
                .rect
                .center()
        } else {
            egui::pos2(1120.0, 100.0)
        };
        let press = |button, pressed| egui::Event::PointerButton {
            pos: anchor,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(
            &mut app,
            vec![
                egui::Event::PointerMoved(anchor),
                press(egui::PointerButton::Middle, true),
            ],
        );
        assert_eq!(
            app.autoscroll.active(),
            on,
            "real surface, skinned={skinned}"
        );
        if !skinned {
            assert_eq!(app.lyrics.following, !on);
        }
        draw(&mut app, vec![press(egui::PointerButton::Middle, false)]);
        for _ in 0..5 {
            draw(
                &mut app,
                vec![egui::Event::PointerMoved(anchor + egui::vec2(0.0, 120.0))],
            );
        }
        if skinned {
            if on {
                assert!(app.winamp.playlist_scroll > 0);
            } else {
                assert_eq!(app.winamp.playlist_scroll, 0);
            }
            assert!(
                app.winamp.playlist_selection.is_empty(),
                "middle-click must not select a row"
            );
        } else {
            assert_eq!(app.lyrics.following, !on);
        }
        assert_eq!(app.now_playing().unwrap().uri, playing);
        draw(&mut app, vec![press(egui::PointerButton::Primary, true)]);
        assert!(!app.autoscroll.active());
        draw(&mut app, vec![press(egui::PointerButton::Primary, false)]);
        if skinned {
            // After cancelling, a normal click selects the visible row.
            draw(&mut app, vec![egui::Event::PointerMoved(anchor)]);
            draw(&mut app, vec![press(egui::PointerButton::Primary, true)]);
            draw(&mut app, vec![press(egui::PointerButton::Primary, false)]);
            assert_eq!(
                app.winamp.playlist_selection.len(),
                1,
                "ordinary row selection must still work after cancellation"
            );
        }
        app.backend.shutdown();
    }
}

#[test]
fn shift_wheel_moves_the_shelf_without_scrolling_the_page() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut shelf_left = 0.0;
    let mut initial_left = 0.0;
    let mut page_offset = 0.0;
    for frame in 0..6 {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 400.0),
            )),
            time: Some(frame as f64 / 60.0),
            ..Default::default()
        };
        input
            .events
            .push(egui::Event::PointerMoved(egui::pos2(100.0, 70.0)));
        if frame == 2 {
            input.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, -3.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::SHIFT,
            });
        }
        let mut output = ctx.run_ui(input, |ui| {
            app.scrolling.apply(ui.ctx());
            let page = egui::ScrollArea::vertical().show(ui, |ui| {
                crate::ui::widgets::shelf(ui, &app.palette, "wheel-test-shelf", "Shelf", |ui| {
                    shelf_left = ui.allocate_space(egui::vec2(1600.0, 100.0)).1.left();
                });
                ui.allocate_space(egui::vec2(100.0, 1200.0));
            });
            page_offset = page.state.offset.y;
        });
        output.textures_delta.clear();
        if frame == 0 {
            initial_left = shelf_left;
        }
    }
    assert!(shelf_left < initial_left, "Shift+wheel must move the shelf");
    assert_eq!(page_offset, 0.0, "the enclosing page must stay put");
}

/// The title bar choice is saved and, because decorations are fixed when
/// a window is created, replaces only the main window's native window.
/// The mini player picks it up the next time the main window opens.
#[test]
fn choosing_the_custom_title_bar_recreates_only_the_main_window() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    // It is on by default, so this is someone turning it on after turning it off.
    app.settings.custom_titlebar = false;
    app.apply(Action::SetCustomTitlebar(true), &ctx);
    assert!(app.settings.custom_titlebar);
    assert!(app.switch_intent, "the main window is replaced");
    assert_eq!(fastframe_titlebar::enabled(), cfg!(windows));

    app.switch_intent = false;
    app.apply(Action::SetCustomTitlebar(true), &ctx);
    assert!(!app.switch_intent, "an unchanged choice keeps the window");

    app.settings.winamp_window = true;
    app.apply(Action::SetCustomTitlebar(false), &ctx);
    assert!(!app.settings.custom_titlebar);
    assert!(!app.switch_intent, "the mini player is not the main window");
    assert!(!fastframe_titlebar::enabled());
}

/// Q in lyrics fullscreen flips the queue column without leaving
/// the view, and entering fullscreen preserves an open queue.
#[test]
fn queue_toggle_in_fullscreen_keeps_the_view() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.lyrics.fullscreen = Some(false);
    app.apply(Action::ToggleQueuePanel, &ctx);
    assert!(app.lyrics.fullscreen.is_some(), "Q stays in fullscreen");
    assert!(app.show_queue_panel, "Q opens the queue column");
    app.apply(Action::ToggleQueuePanel, &ctx);
    assert!(!app.show_queue_panel, "Q closes the queue column");
    assert!(
        app.lyrics.fullscreen.is_some(),
        "closing the column stays in fullscreen"
    );
    app.lyrics.fullscreen = None;
    app.show_queue_panel = true;
    app.apply(Action::SetLyricsFullscreen(true), &ctx);
    assert!(app.lyrics.fullscreen.is_some());
    assert!(
        app.show_queue_panel,
        "entering fullscreen keeps the open queue as its column"
    );
}

/// Entering fullscreen never leaves both side panels open: the
/// queue wins when it is already showing, otherwise lyrics opens.
#[test]
fn entering_fullscreen_keeps_a_single_panel() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.show_queue_panel = true;
    app.show_lyrics_panel = false;
    app.apply(Action::SetLyricsFullscreen(true), &ctx);
    assert!(app.show_queue_panel);
    assert!(
        !app.show_lyrics_panel,
        "an open queue yields the lyrics panel"
    );
    app.lyrics.fullscreen = None;
    app.show_queue_panel = false;
    app.show_lyrics_panel = false;
    app.apply(Action::SetLyricsFullscreen(true), &ctx);
    assert!(
        app.show_lyrics_panel,
        "without a queue, entering still opens lyrics"
    );
    assert!(!app.show_queue_panel);
}

/// Narrowing the fullscreen queue column survives leaving fullscreen:
/// the returning side panel draws around the narrowed width instead
/// of writing its remembered width back over the setting.
#[test]
fn leaving_fullscreen_keeps_the_narrowed_queue_width() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    crate::theme::install(&ctx);
    let panel = |app: &mut App, ctx: &egui::Context| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1600.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| crate::ui::queue::side_panel(app, ui),
        );
        output.textures_delta.clear();
    };
    let stored_width = |ctx: &egui::Context| {
        egui::containers::panel::PanelState::load(ctx, egui::Id::new("queue-panel"))
            .map(|state| state.outer_rect.width())
            .unwrap_or(0.0)
    };
    panel(&mut app, &ctx);
    assert!(
        (app.settings.queue_width - 360.0).abs() < 1.0,
        "the panel opens at the default width"
    );
    assert!(
        (stored_width(&ctx) - 360.0).abs() < 1.0,
        "the panel draws at the default width"
    );
    // A fullscreen drag narrows the shared width while the side panel
    // is hidden, so egui still remembers the old width here.
    app.settings.queue_width = 300.0;
    panel(&mut app, &ctx);
    assert!(
        (app.settings.queue_width - 300.0).abs() < 1.0,
        "the returning panel keeps the narrowed width"
    );
    assert!(
        (stored_width(&ctx) - 300.0).abs() < 1.0,
        "the returning panel draws at the narrowed width"
    );
    // Below the side panel minimum the panel still draws at its own
    // minimum, but the remembered width stays at the column floor, so
    // reopening fullscreen shows the narrowed column again.
    app.settings.queue_width = crate::ui::queue::FULLSCREEN_COLUMN_MIN;
    panel(&mut app, &ctx);
    assert!(
        (app.settings.queue_width - crate::ui::queue::FULLSCREEN_COLUMN_MIN).abs() < 1.0,
        "the returning panel keeps the floor width"
    );
    assert!(
        (stored_width(&ctx) - crate::theme::SIDE_PANEL_MIN_WIDTH).abs() < 1.0,
        "the panel draws at its own minimum"
    );
    app.backend.shutdown();
}

#[test]
fn lyrics_retries_reject_late_answers_for_the_same_uri() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:4uLU6hMCjMI75M1A2tKUQC".into(),
        duration_ms: 200_000,
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.request_lyrics();
    let first = app.lyrics.request.current();
    let uri = app.lyrics.uri.clone().unwrap();
    app.apply(Action::RetryLyrics, &egui::Context::default());
    let current = app.lyrics.request.current();
    assert_ne!(first, current);
    app.receive_lyrics(&uri, first, Ok(None));
    assert!(matches!(app.lyrics.loaded, Loadable::Loading));
    app.receive_lyrics(&uri, current, Err("Fixture failure".into()));
    assert!(matches!(app.lyrics.loaded, Loadable::Failed(_)));
    app.backend.shutdown();
}

#[test]
fn opening_lyrics_preserves_all_installed_demo_read_states() {
    let mut app = headless_app();
    let track = Track {
        id: Some("0000000000000000000001".into()),
        uri: "spotify:track:0000000000000000000001".into(),
        name: "Invented fixture song".into(),
        artists: vec![crate::api::models::ArtistRef {
            name: "Demo Artist".into(),
            ..Default::default()
        }],
        duration_ms: 180_000,
        ..Default::default()
    };
    let states = [
        Loadable::Loading,
        Loadable::Loaded(None),
        Loadable::Failed("Fixture failure".into()),
        Loadable::Loaded(Some(crate::lyrics::Lyrics {
            lines: vec![crate::lyrics::Line {
                at_ms: Some(0),
                text: "Invented fixture lyric".into(),
            }],
            synced: true,
            instrumental: false,
        })),
    ];
    let ctx = egui::Context::default();
    for state in states {
        app.install_demo_track_details(&track, state.clone());
        let request = app.lyrics.request.current();
        app.show_lyrics_panel = false;
        app.apply(Action::ToggleLyricsPanel, &ctx);
        assert_eq!(app.now_playing().unwrap().uri, track.uri);
        assert_eq!(app.lyrics.request.current(), request);
        assert_eq!(
            app.lyrics.loaded, state,
            "opening the panel replaced the fixture state"
        );
    }
    app.backend.shutdown();
}

#[test]
fn switching_siphon_demo_scenarios_clears_previous_private_models() {
    use crate::demo::siphon::{Scenario, apply};
    let mut app = headless_app();
    crate::demo::populate(&mut app);
    apply(&mut app, Scenario::Ready);
    assert_eq!(app.youtube_likes().unwrap().len(), 1);
    assert_eq!(app.friends_feed.posts.len(), 3);
    assert_eq!(app.soundcloud_library.snapshot.following.items.len(), 1);
    assert_eq!(
        app.mixed_playlists
            .get("demo-siphon")
            .unwrap()
            .entries
            .len(),
        3
    );
    apply(&mut app, Scenario::Unavailable);
    assert!(app.youtube_likes().is_none());
    assert!(app.friends_feed.posts.is_empty());
    assert!(app.friends_feed.profile.is_none());
    assert!(app.soundcloud_library.snapshot.following.items.is_empty());
    assert!(app.soundcloud_account.token().is_none());
    apply(&mut app, Scenario::Empty);
    assert!(
        app.mixed_playlists
            .get("demo-siphon")
            .unwrap()
            .entries
            .is_empty()
    );
    assert_eq!(
        app.mixed_playlists
            .playlists
            .iter()
            .filter(|p| p.id == "demo-siphon")
            .count(),
        1
    );
    assert!(app.offline);
    app.backend.shutdown();
}

#[test]
fn lyrics_metadata_changes_retry_a_previous_unavailable_result() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:4uLU6hMCjMI75M1A2tKUQC".into(),
        duration_ms: 0,
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.request_lyrics();
    let first = app.lyrics.request.current();
    let uri = app.lyrics.uri.clone().unwrap();
    app.receive_lyrics(&uri, first, Ok(None));
    app.local.track.as_mut().unwrap().duration_ms = 200_000;
    app.request_lyrics();
    assert_ne!(first, app.lyrics.request.current());
    assert!(matches!(app.lyrics.loaded, Loadable::Loading));
    app.backend.shutdown();
}

#[test]
fn soundcloud_account_reset_discards_credits_and_retries_lyrics() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.show_lyrics_panel = true;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "soundcloud:track:123".into(),
        duration_ms: 200_000,
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    let credits_request = app.credits.begin("soundcloud:track:123").unwrap();
    app.request_lyrics();
    let previous = app.lyrics.request.current();
    app.receive_lyrics("soundcloud:track:123", previous, Ok(None));
    app.reset_soundcloud_collections();
    app.credits
        .finish("soundcloud:track:123", credits_request, Ok(None));
    app.receive_lyrics("soundcloud:track:123", previous, Ok(None));
    assert!(app.credits.get("soundcloud:track:123").is_none());
    assert!(matches!(app.lyrics.loaded, Loadable::Loading));
    assert_ne!(previous, app.lyrics.request.current());
    app.backend.shutdown();
}

/// A 16-bit mono WAV of clicks at `bpm`, for the analyser to read.
fn click_wav(rate: u32, seconds: f64, bpm: f64) -> Vec<u8> {
    let frames = (f64::from(rate) * seconds) as usize;
    let period = f64::from(rate) * 60.0 / bpm;
    let onset = 512_usize;
    let mut samples = vec![0_i16; frames];
    let mut next = 0.0_f64;
    while next < frames as f64 {
        let at = next.round() as usize;
        for i in 0..onset {
            if at + i < frames {
                let decay = (-(i as f32) / onset as f32 * 7.0).exp();
                let noise = (((i * 2654435761_usize) % 1000) as f32 / 1000.0) - 0.5;
                let value = 2.0 * noise * decay;
                samples[at + i] = (value * f32::from(i16::MAX)) as i16;
            }
        }
        next += period;
    }
    let mut data = Vec::with_capacity(samples.len() * 2);
    for sample in samples {
        data.extend_from_slice(&sample.to_le_bytes());
    }
    let mut bytes = Vec::with_capacity(44 + data.len());
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&data);
    bytes
}

/// The row's BPM and key tool goes the whole way: the action reaches the
/// backend, the file is measured off the UI thread, and the reading
/// shows from then on, in the row and the player bar alike.
#[test]
fn a_bpm_key_request_runs_from_the_tool_to_the_reading() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    let folder = crate::test_dirs::temp_dir().join(format!(
        "spotifast-bpm-key-test-{}-{:016x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("Click track.wav");
    std::fs::write(&file, click_wav(11_025, 20.0, 140.0)).unwrap();
    let uri = "spotify:local:Me:Beats:Click+track:20000";
    let folder = folder.to_string_lossy().into_owned();
    app.settings.local_files_folder = Some(folder.clone());
    app.local_files = Some((
        std::path::PathBuf::from(&folder),
        Arc::new(HashMap::from([(local_file_key(uri), file.clone())])),
    ));
    app.apply(Action::RequestBpmKey(uri.into()), &ctx);
    assert!(matches!(app.bpm_key.get(uri), Some(Loadable::Loading)));
    for _ in 0..500 {
        app.handle_events();
        if app.known_bpm_key(uri).is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let (bpm, _key) = app
        .known_bpm_key(uri)
        .expect("the analysis answers for the file");
    assert!(
        (i32::from(bpm) - 140).abs() <= 2,
        "clicked at 140, read {bpm}"
    );
    // Asking again keeps the answer instead of starting another read.
    app.apply(Action::RequestBpmKey(uri.into()), &ctx);
    assert_eq!(
        app.bpm_key.reading(uri).map(|reading| reading.bpm),
        Some(bpm)
    );
    app.backend.shutdown();
}

/// A Spotify song with no download and no remembered match explains
/// itself: the backend has nothing to decode and says why.
#[test]
fn a_spotify_song_without_a_download_says_why_it_cannot_be_measured() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    let uri = "spotify:track:no-audio";
    app.apply(Action::RequestBpmKey(uri.into()), &ctx);
    assert!(matches!(app.bpm_key.get(uri), Some(Loadable::Loading)));
    for _ in 0..500 {
        app.handle_events();
        if matches!(app.bpm_key.get(uri), Some(Loadable::Failed(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let Some(Loadable::Failed(reason)) = app.bpm_key.get(uri) else {
        panic!("the row should hold the reason, not a reading");
    };
    assert!(reason.contains("never hears its audio"), "{reason}");
    assert_eq!(app.known_bpm_key(uri), None);
    assert!(
        app.bpm_key.request(uri).is_none(),
        "nothing is left running"
    );
    app.backend.shutdown();
}

/// A Spotify song with a download the app already has is measured from
/// that file, and the reading is handed to the cache writer, never
/// written on the drawing thread.
#[test]
fn a_downloaded_spotify_song_is_measured_and_cached() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    let folder = crate::test_dirs::temp_dir().join(format!(
        "spotifast-bpm-key-cache-test-{}-{:016x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("Click track.wav");
    std::fs::write(&file, click_wav(11_025, 20.0, 120.0)).unwrap();
    let uri = "soundcloud:track:123";
    app.downloaded_files.insert(uri.into(), file);
    let written = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = Arc::clone(&written);
    app.files = Arc::new(fastframe_file::Writer::with_write(
        move |path, bytes, _access| {
            seen.lock()
                .unwrap()
                .push((path.to_path_buf(), bytes.to_vec()));
            Ok(())
        },
    ));
    app.apply(Action::RequestBpmKey(uri.into()), &ctx);
    for _ in 0..500 {
        app.handle_events();
        if app.known_bpm_key(uri).is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let (bpm, _) = app.known_bpm_key(uri).expect("the file answers");
    assert!((i32::from(bpm) - 120).abs() <= 2, "read {bpm}");
    app.files.flush(Duration::from_secs(2));
    let written = written.lock().unwrap();
    let (path, bytes) = written
        .iter()
        .find(|(path, _)| *path == app.dirs.bpm_key_cache_file())
        .expect("the cache is written through the writer");
    let file: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    assert_eq!(
        file["readings"][uri]["bpm"].as_u64(),
        Some(u64::from(bpm)),
        "{}",
        path.display()
    );
    app.backend.shutdown();
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn playback_session_ready_retries_missing_lyrics() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.show_lyrics_panel = true;
    app.local_ready = false;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:4uLU6hMCjMI75M1A2tKUQC".into(),
        duration_ms: 200_000,
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.request_lyrics();
    let previous = app.lyrics.request.current();
    let uri = app.lyrics.uri.clone().unwrap();
    app.receive_lyrics(&uri, previous, Ok(None));
    app.handle_playback(LocalPlayback::Ready {
        device_id: "fixture-device".into(),
    });
    assert_ne!(previous, app.lyrics.request.current());
    assert!(matches!(app.lyrics.loaded, Loadable::Loading));
    app.backend.shutdown();
}

/// A track change requests fresh lyrics while fullscreen shows the
/// queue column: the lyrics panel flag stays off there, so gating on
/// it alone would leave the previous track's words up.
#[test]
fn track_change_requests_lyrics_with_fullscreen_queue_open() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.on_now_playing_changed();
    app.show_queue_panel = true;
    app.apply(Action::SetLyricsFullscreen(true), &ctx);
    assert!(
        !app.show_lyrics_panel,
        "the queue column leaves the lyrics panel off"
    );
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:b".into(),
        ..Default::default()
    });
    app.on_now_playing_changed();
    assert_eq!(
        app.lyrics.uri.as_deref(),
        Some("spotify:track:b"),
        "fullscreen requests the new track's lyrics"
    );
    app.backend.shutdown();
}

/// The Lyrics tab in Now playing asks for the playing song's words
/// itself; before this it only said to open the side panel.
#[test]
fn the_lyrics_tab_requests_and_keeps_the_playing_songs_words() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        duration_ms: 200_000,
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    app.apply(Action::RequestLyrics, &ctx);
    assert_eq!(app.lyrics.uri.as_deref(), Some("spotify:track:a"));
    assert!(matches!(app.lyrics.loaded, Loadable::Loading));
    // An answer of no words becomes the tab's own state, and asking again
    // for the same song does not look it up a second time.
    let request = app.lyrics.request.current();
    app.receive_lyrics("spotify:track:a", request, Ok(None));
    assert!(matches!(app.lyrics.loaded, Loadable::Loaded(None)));
    app.apply(Action::RequestLyrics, &ctx);
    assert_eq!(
        app.lyrics.request.current(),
        request,
        "the same answer is not asked for twice"
    );
    app.backend.shutdown();
}

/// The fullscreen drag starts from the drawn column width: with 500
/// saved, the column draws 380, and a 10-point inward drag narrows
/// it at once instead of being swallowed by the clamp.
#[test]
fn fullscreen_column_drag_starts_from_the_drawn_width() {
    use crate::ui::queue::{
        FULLSCREEN_COLUMN_MAX, FULLSCREEN_COLUMN_MIN, fullscreen_column_drag_width,
    };
    assert_eq!(fullscreen_column_drag_width(500.0, 10.0), 370.0);
    assert_eq!(
        fullscreen_column_drag_width(500.0, -10.0),
        FULLSCREEN_COLUMN_MAX
    );
    assert_eq!(fullscreen_column_drag_width(300.0, 10.0), 290.0);
    assert_eq!(
        fullscreen_column_drag_width(FULLSCREEN_COLUMN_MIN, 10.0),
        FULLSCREEN_COLUMN_MIN
    );
}

/// The top bar's spinner names the background work that has gone on
/// for a moment, the library before an update check, and none of it
/// while the app is offline.
#[test]
fn the_spinner_names_background_work_that_outlasts_a_moment() {
    let mut app = listener_app();
    let a_while_ago = || Some(Instant::now() - BACKGROUND_QUIET);
    assert_eq!(app.background_activity(), None);

    app.updates.checking = true;
    app.updates.last_check = Some(Instant::now());
    assert_eq!(app.background_activity(), None, "a fast check never shows");
    app.updates.last_check = a_while_ago();
    assert_eq!(app.background_activity(), Some(BackgroundActivity::Updates));

    app.load_playlists();
    assert_eq!(
        app.background_activity(),
        Some(BackgroundActivity::Updates),
        "a reload that has just begun does not show yet"
    );
    app.library.playlists_loading_since = a_while_ago();
    assert_eq!(app.background_activity(), Some(BackgroundActivity::Library));
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Ok(playlist_page(&["a"], 0, 1)),
    });
    assert_eq!(
        app.background_activity(),
        Some(BackgroundActivity::Updates),
        "a whole list ends the library's work"
    );

    app.load_home(false);
    app.home.loaded_at = a_while_ago();
    assert_eq!(app.background_activity(), Some(BackgroundActivity::Library));
    app.offline = true;
    assert_eq!(app.background_activity(), None);
}

#[test]
fn returning_to_the_mini_player_restores_its_position_and_shade() {
    let mut app = headless_app();
    app.settings.winamp_window = true;
    app.settings.winamp_shaded = true;
    app.winamp.geometry.position = Some([300.0, 200.0]);
    let main = fastframe_shell::window::Geometry {
        size: Some([1024.0, 768.0]),
        position: Some([100.0, 100.0]),
        maximized: false,
    };
    app.window_geometry = main;

    let main_ctx = egui::Context::default();
    app.apply(Action::ToggleWinampWindow, &main_ctx);
    app.attach(&main_ctx);
    app.apply(Action::ToggleWinampWindow, &main_ctx);

    let mini_ctx = egui::Context::default();
    let mut output = mini_ctx.run_ui(Default::default(), |_ui| app.attach(&mini_ctx));
    output.textures_delta.clear();
    let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(app.settings.winamp_window);
    assert!(app.settings.winamp_shaded);
    assert!(commands.contains(&egui::ViewportCommand::Fullscreen(false)));
    assert!(commands.contains(&egui::ViewportCommand::Maximized(false)));
    // The position goes to the window's builder before it exists
    // (entrypoint's native_options), not after it in a command.
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::OuterPosition(_)))
    );
    assert_eq!(app.winamp.geometry.position, Some([300.0, 200.0]));
    assert_eq!(app.window_geometry, main);
}

/// #704: a window size saved below the minimum is not restored, so the
/// window opens at its default size. The position is kept.
#[test]
fn a_saved_window_below_its_minimum_opens_at_the_default_size() {
    let root = crate::test_dirs::temp_dir().join(format!(
        "spotifast-undersized-window-test-{}",
        std::process::id()
    ));
    let dirs = || AppDirs {
        config: root.join("config"),
        state: root.join("state"),
        cache: root.join("cache"),
    };
    std::fs::create_dir_all(&dirs().state).unwrap();
    for (saved, expected) in [
        (Some([64.0, 64.0]), None),
        (Some([1240.0, 800.0]), Some([1240.0, 800.0])),
    ] {
        SessionState {
            window_size: saved,
            window_pos: Some([100.0, 150.0]),
            ..SessionState::default()
        }
        .save(&dirs().session_file());
        let mut app = App::new(
            &Waker::default(),
            dirs(),
            Settings::default(),
            AppOptions {
                media_controls: false,
                restore_sign_in: false,
                tray: false,
                autostart: false,
            },
        );
        assert_eq!(app.window_geometry.size, expected, "{saved:?}");
        assert_eq!(app.window_geometry.position, Some([100.0, 150.0]));
        app.backend.shutdown();
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// A window left maximized or full screen comes back that way, instead of
/// being restored down by the session's size and position.
#[test]
fn a_window_that_fills_the_screen_keeps_its_state_over_the_session_geometry() {
    // On Windows only fullscreen lyrics make the frameless main window
    // full screen, so a restored full screen is left instead; see
    // a_window_closed_in_fullscreen_lyrics_returns_to_its_previous_mode.
    let cases: &[(&str, Option<bool>, Option<bool>)] = if cfg!(windows) {
        &[("maximized", Some(true), None)]
    } else {
        &[
            ("maximized", Some(true), None),
            ("full screen", None, Some(true)),
        ]
    };
    for &(name, maximized, fullscreen) in cases {
        let mut app = headless_app();
        app.window_geometry.size = Some([1024.0, 768.0]);
        app.window_geometry.position = Some([100.0, 150.0]);

        let ctx = egui::Context::default();
        let mut raw_input = egui::RawInput::default();
        let viewport = raw_input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default();
        viewport.maximized = maximized;
        viewport.fullscreen = fullscreen;

        let mut output = ctx.run_ui(raw_input, |_ui| app.attach(&ctx));
        output.textures_delta.clear();
        let commands = &output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .expect("the root viewport")
            .commands;
        assert!(
            !commands.iter().any(|command| matches!(
                command,
                egui::ViewportCommand::InnerSize(_) | egui::ViewportCommand::OuterPosition(_)
            )),
            "a {name} window is neither resized nor moved: {commands:?}"
        );
        app.backend.shutdown();
    }
}

/// Closing the app in fullscreen lyrics leaves eframe to restore the
/// window full screen without them, and on Windows nothing else could
/// leave it. The next start returns it to the mode the lyrics came from.
#[test]
fn a_window_closed_in_fullscreen_lyrics_returns_to_its_previous_mode() {
    use crate::settings::WindowMode;
    use egui::ViewportCommand::{Fullscreen, InnerSize, Maximized};
    let ordinary = WindowMode::default();
    let maximized = WindowMode {
        maximized: true,
        ..WindowMode::default()
    };
    let full_screen = WindowMode {
        fullscreen: true,
        ..WindowMode::default()
    };
    for (left, expected) in [
        (Some(ordinary), vec![Fullscreen(false)]),
        (Some(maximized), vec![Fullscreen(false), Maximized(true)]),
        (Some(full_screen), vec![Fullscreen(true)]),
        // A session from before this was remembered: Windows can only
        // have been in fullscreen lyrics, other desktops keep the state.
        (
            None,
            if cfg!(windows) {
                vec![Fullscreen(false)]
            } else {
                vec![]
            },
        ),
    ] {
        let mut app = headless_app();
        app.window_geometry.size = Some([1024.0, 768.0]);
        app.lyrics.session_fullscreen_from = left;

        let ctx = egui::Context::default();
        let mut raw_input = egui::RawInput::default();
        raw_input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .fullscreen = Some(true);
        let mut output = ctx.run_ui(raw_input, |_ui| app.attach(&ctx));
        output.textures_delta.clear();
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        let modes: Vec<_> = commands
            .iter()
            .filter(|command| matches!(command, Fullscreen(_) | Maximized(_)))
            .cloned()
            .collect();
        assert_eq!(modes, expected, "{left:?}");
        assert!(
            !commands
                .iter()
                .any(|command| matches!(command, InnerSize(_))),
            "{left:?}: the size was the builder's, before the window existed"
        );
        assert_eq!(app.lyrics.session_fullscreen_from, None);
        app.backend.shutdown();
    }
}

/// A save that waits for the disk on the UI thread fails debug builds
/// and tests, so one that would freeze the window cannot come back
/// unnoticed. (A release build logs it and still writes.)
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "UI thread")]
fn a_save_that_waits_for_the_disk_is_refused_on_the_ui_thread() {
    let dir = crate::test_dirs::temp_dir().join(format!(
        "spotifast-ui-thread-save-{:016x}",
        rand::random::<u64>()
    ));
    fastframe_file::mark_ui_thread();
    Settings::default().save(&dir.join("settings.json"));
}

/// Settings, session and history saved on the UI thread are handed to
/// the file writer: the thread never waits for the disk (which panics
/// in tests), and everything is on the disk after a flush.
#[test]
fn saving_from_the_ui_thread_never_waits_for_the_disk() {
    let mut app = test_app("saves-off-the-ui-thread");
    fastframe_file::mark_ui_thread();
    app.settings.theme = ThemeChoice::Light;
    app.plays.record(
        crate::api::models::Track {
            uri: "spotify:track:a".into(),
            ..Default::default()
        },
        jiff::Timestamp::now(),
    );
    app.save_state();
    app.flush_files();
    app.plays.save(&app.files, &app.dirs.history_file());
    assert!(app.flush_files());
    assert_eq!(
        Settings::load(&app.dirs.settings_file()).theme,
        ThemeChoice::Light
    );
    assert!(app.dirs.session_file().exists());
    assert_eq!(
        crate::history::History::load(&app.dirs.history_file())
            .plays()
            .len(),
        1
    );
    app.backend.shutdown();
    let _ = std::fs::remove_dir_all(app.dirs.config.parent().unwrap());
}

/// The session remembers fullscreen lyrics and the mode they left, and a
/// session file from before the field existed still loads.
#[test]
fn the_session_remembers_the_mode_fullscreen_lyrics_left() {
    let mut app = test_app("lyrics-fullscreen-session");
    app.lyrics.fullscreen = Some(false);
    app.lyrics.restore_maximized = true;
    app.save_session();
    app.flush_files();
    let session = SessionState::load(&app.dirs.session_file());
    assert_eq!(
        session.lyrics_fullscreen_from,
        Some(crate::settings::WindowMode {
            fullscreen: false,
            maximized: true,
        })
    );

    app.lyrics.fullscreen = None;
    app.save_session();
    app.flush_files();
    let text = std::fs::read_to_string(app.dirs.session_file()).unwrap();
    assert!(!text.contains("lyrics_fullscreen_from"));
    assert_eq!(
        SessionState::load(&app.dirs.session_file()).lyrics_fullscreen_from,
        None
    );
    app.backend.shutdown();
    let _ = std::fs::remove_dir_all(app.dirs.config.parent().unwrap());
}

#[test]
fn a_demo_window_keeps_its_requested_geometry_over_the_saved_session() {
    let mut app = headless_app();
    crate::demo::populate(&mut app);
    app.window_geometry.size = Some([1100.0, 700.0]);
    app.window_geometry.position = Some([100.0, 150.0]);

    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(Default::default(), |_ui| app.attach(&ctx));
    output.textures_delta.clear();
    let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(
        !commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::InnerSize(_) | egui::ViewportCommand::OuterPosition(_)
        )),
        "the last real session must not move or resize the demo: {commands:?}"
    );
    app.backend.shutdown();
}

/// A plain click selects one row; clicking it again clears selection.
#[test]
fn a_plain_click_picks_one_row_and_a_second_lets_it_go() {
    let mut app = test_app("pick-one");
    let page = Page::LikedSongs;
    app.pick_row(&page, "v", 3, RowPick::Only, 10);
    assert_eq!(picked(&app, &page), vec![3]);
    app.pick_row(&page, "v", 5, RowPick::Only, 10);
    assert_eq!(picked(&app, &page), vec![5], "the first one is dropped");
    app.pick_row(&page, "v", 5, RowPick::Only, 10);
    assert!(picked(&app, &page).is_empty(), "clicking it again lets go");
}

/// Ctrl-click toggles one row.
#[test]
fn ctrl_click_adds_and_removes_one_row() {
    let mut app = test_app("pick-toggle");
    let page = Page::LikedSongs;
    app.pick_row(&page, "v", 1, RowPick::Only, 10);
    app.pick_row(&page, "v", 4, RowPick::Toggle, 10);
    app.pick_row(&page, "v", 7, RowPick::Toggle, 10);
    assert_eq!(picked(&app, &page), vec![1, 4, 7]);
    app.pick_row(&page, "v", 4, RowPick::Toggle, 10);
    assert_eq!(
        picked(&app, &page),
        vec![1, 7],
        "the same click takes it out"
    );
}

/// Shift-click selects from the anchor without exceeding the list.
#[test]
fn shift_click_takes_the_run_back_to_the_anchor() {
    let mut app = test_app("pick-range");
    let page = Page::LikedSongs;
    app.pick_row(&page, "v", 2, RowPick::Only, 10);
    app.pick_row(&page, "v", 5, RowPick::Range, 10);
    assert_eq!(picked(&app, &page), vec![2, 3, 4, 5]);
    // Back the other way, from the same anchor.
    app.pick_row(&page, "v", 0, RowPick::Range, 10);
    assert_eq!(picked(&app, &page), vec![0, 1, 2]);
    // A list that has since shrunk cannot be reached past its end.
    app.pick_row(&page, "v", 9, RowPick::Range, 4);
    assert_eq!(picked(&app, &page), vec![2, 3]);
}

/// Shift-click without an anchor selects one row.
#[test]
fn shift_click_with_no_anchor_picks_one_row() {
    let mut app = test_app("pick-no-anchor");
    let page = Page::LikedSongs;
    app.pick_row(&page, "v", 6, RowPick::Range, 10);
    assert_eq!(picked(&app, &page), vec![6]);
}

/// Selection clears when sorting, filtering, or paging changes the rows.
#[test]
fn the_rows_let_go_when_the_list_moves_underneath() {
    let mut app = test_app("pick-stale");
    let page = Page::LikedSongs;
    app.pick_row(&page, "by-name|", 3, RowPick::Only, 10);
    app.keep_picked_rows_for(&page, "by-name|");
    assert_eq!(picked(&app, &page), vec![3], "the same list keeps them");
    app.keep_picked_rows_for(&page, "by-date|");
    assert!(picked(&app, &page).is_empty(), "a re-sort lets them go");
}

/// Selecting rows in another table replaces the current selection.
#[test]
fn picking_rows_on_another_page_replaces_the_first() {
    let mut app = test_app("pick-other-page");
    let liked = Page::LikedSongs;
    let album = Page::Album("a".to_string());
    app.pick_row(&liked, "v", 1, RowPick::Only, 10);
    app.pick_row(&album, "v", 2, RowPick::Only, 10);
    assert_eq!(picked(&app, &album), vec![2]);
    assert!(picked(&app, &liked).is_empty());
}

fn catalogue_answer() -> crate::api::models::SearchResults {
    crate::api::models::SearchResults {
        tracks: Some(crate::api::models::Page {
            items: vec![Track::default()],
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn a_failed_search_finishes_loading_and_the_same_query_can_retry() {
    let mut app = test_app("search-fails");
    let serial = searching(&mut app, "new");
    app.handle_api(ApiResponse::Search {
        query: "new".into(),
        serial,
        result: Err(crate::api::ApiError::RateLimited),
    });
    assert!(matches!(app.search.results, Loadable::Failed(_)));
    assert!(!app.search.catalogue_pending);
    app.run_search("new".into());
    assert!(app.search.serial > serial);
    assert!(app.search.error.is_none());
    assert!(matches!(app.search.results, Loadable::Loading));
    app.backend.shutdown();
}

#[test]
fn clearing_or_signing_out_rejects_a_late_search_answer() {
    for sign_out in [false, true] {
        let mut app = test_app("search-cancel");
        let serial = searching(&mut app, "old");
        app.search.soundcloud = Loadable::Loaded(SoundCloudSearchResults::default());
        if sign_out {
            app.reset_data();
        } else {
            app.run_search(String::new());
        }
        app.handle_api(ApiResponse::Search {
            query: "old".into(),
            serial,
            result: Ok(catalogue_answer()),
        });
        assert!(matches!(app.search.results, Loadable::NotLoaded));
        assert!(matches!(app.search.soundcloud, Loadable::NotLoaded));
        assert!(!app.search.catalogue_pending);
        app.backend.shutdown();
    }
}

fn answer_search(app: &mut App, query: &str, serial: u64) {
    app.handle_api(ApiResponse::Search {
        query: query.into(),
        serial,
        result: Ok(catalogue_answer()),
    });
}

#[test]
fn changing_search_source_preserves_results_and_resets_only_unsupported_filters() {
    let mut app = test_app("soundcloud-search-source");
    app.search.committed = "Bonobo".into();
    app.search.filter = SearchFilter::Albums;
    app.search.soundcloud = Loadable::Loaded(SoundCloudSearchResults::default());
    let ctx = egui::Context::default();
    app.actions
        .push(Action::SetSearchSource(SearchSource::SoundCloud));
    app.apply_actions(&ctx);
    assert_eq!(app.search.source, SearchSource::SoundCloud);
    assert_eq!(app.search.filter, SearchFilter::All);
    assert_eq!(app.search.committed, "Bonobo");
    assert!(app.search.soundcloud.get().is_some());
    app.search.filter = SearchFilter::Playlists;
    app.actions
        .push(Action::SetSearchSource(SearchSource::Spotify));
    app.apply_actions(&ctx);
    assert_eq!(app.search.filter, SearchFilter::Playlists);
    assert!(app.search.soundcloud.get().is_some());
    app.backend.shutdown();
}

#[test]
fn a_new_search_drops_previous_soundcloud_results_and_emits_a_serialled_hook() {
    let mut app = test_app("soundcloud-search-hook");
    app.backend.set_offline(true);
    app.search.soundcloud = Loadable::Loaded(SoundCloudSearchResults::default());
    app.run_search("Bonobo".into());
    assert!(matches!(app.search.soundcloud, Loadable::NotLoaded));
    assert!(
        matches!(app.actions.as_slice(), [Action::SearchSoundCloud { query, serial }]
        if query == "Bonobo" && *serial == app.search.serial)
    );
    app.actions.clear();
    app.search.source = SearchSource::Spotify;
    app.run_search("another query".into());
    assert!(app.actions.is_empty());
    app.apply(
        Action::SetSearchSource(SearchSource::All),
        &egui::Context::default(),
    );
    assert!(
        matches!(app.actions.as_slice(), [Action::SearchSoundCloud { query, serial }]
        if query == "another query" && *serial == app.search.serial)
    );
    app.apply_actions(&egui::Context::default());
    assert!(app.actions.is_empty());
    assert!(matches!(app.search.soundcloud, Loadable::Loading));
    app.backend.shutdown();
}

fn sc_request(app: &App) -> crate::soundcloud::browse::SearchRequest {
    crate::soundcloud::browse::SearchRequest {
        query: app.search.committed.clone(),
        serial: app.search.serial,
        request: app.search.soundcloud_request,
        more: None,
    }
}

#[test]
fn soundcloud_search_discards_old_queries_sources_and_requests() {
    let mut app = test_app("sc-stale-search");
    app.backend.set_offline(true);
    app.run_search("first".into());
    app.apply_actions(&egui::Context::default());
    let first = sc_request(&app);
    app.run_search("second".into());
    app.apply_actions(&egui::Context::default());
    let current = sc_request(&app);
    let answer = SoundCloudSearchResults {
        tracks: vec![Track {
            uri: "soundcloud:track:1".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    app.soundcloud_search_finished(first, answer.clone());
    assert!(app.search.soundcloud_pending);
    assert!(app.search.soundcloud.get().is_none());
    let mut wrong_query = current.clone();
    wrong_query.query = "other".into();
    app.soundcloud_search_finished(wrong_query, answer.clone());
    assert!(app.search.soundcloud_pending);
    app.apply(
        Action::SetSearchSource(SearchSource::Spotify),
        &egui::Context::default(),
    );
    app.apply(
        Action::SetSearchSource(SearchSource::All),
        &egui::Context::default(),
    );
    app.apply_actions(&egui::Context::default());
    app.soundcloud_search_finished(current, answer.clone());
    assert!(app.search.soundcloud.get().is_none());
    app.soundcloud_search_finished(sc_request(&app), answer);
    assert_eq!(app.search.soundcloud.get().unwrap().tracks.len(), 1);
    assert!(!app.search.soundcloud_pending);
    assert!(app.track_cache.contains_key("soundcloud:track:1"));
    assert_eq!(app.settings.search_history, ["second"]);
    app.backend.shutdown();
}

#[test]
fn soundcloud_pages_append_only_the_requested_kind_and_failed_pages_can_retry() {
    let mut app = test_app("sc-search-paging");
    app.backend.set_offline(true);
    app.search.committed = "ambient".into();
    let first = Track {
        uri: "soundcloud:track:1".into(),
        ..Default::default()
    };
    app.search.soundcloud = Loadable::Loaded(SoundCloudSearchResults {
        tracks: vec![first.clone()],
        users: vec![SoundCloudUserSummary {
            id: 9,
            ..Default::default()
        }],
        next: [
            Some("search/tracks?cursor=one".into()),
            None,
            Some("search/users?cursor=two".into()),
        ],
        ..Default::default()
    });
    app.start_soundcloud_search(Some(SoundCloudSearchKind::Tracks));
    let mut request = sc_request(&app);
    request.more = Some((
        SoundCloudSearchKind::Tracks,
        "search/tracks?cursor=one".into(),
    ));
    app.soundcloud_search_finished(
        request.clone(),
        SoundCloudSearchResults {
            errors: vec!["Temporary failure".into()],
            ..Default::default()
        },
    );
    let state = app.search.soundcloud.get().unwrap();
    assert_eq!(state.tracks.as_slice(), std::slice::from_ref(&first));
    assert_eq!(state.next[0].as_deref(), Some("search/tracks?cursor=one"));
    assert_eq!(state.retry_page, Some(SoundCloudSearchKind::Tracks));
    app.start_soundcloud_search(Some(SoundCloudSearchKind::Tracks));
    request.request = app.search.soundcloud_request;
    let second = Track {
        uri: "soundcloud:track:2".into(),
        ..Default::default()
    };
    app.soundcloud_search_finished(
        request,
        SoundCloudSearchResults {
            tracks: vec![second.clone()],
            ..Default::default()
        },
    );
    let state = app.search.soundcloud.get().unwrap();
    assert_eq!(state.tracks, [first, second]);
    assert_eq!(state.users[0].id, 9);
    assert_eq!(state.next[0], None);
    assert_eq!(state.next[2].as_deref(), Some("search/users?cursor=two"));
    assert!(state.errors.is_empty());
    assert_eq!(state.retry_page, None);
    app.backend.shutdown();
}

#[test]
fn soundcloud_only_search_cancels_spotify_and_keeps_typing_history() {
    let mut app = test_app("sc-only-search");
    app.backend.set_offline(true);
    app.search.source = SearchSource::SoundCloud;
    app.run_typed_search("ambient".into());
    app.apply_actions(&egui::Context::default());
    assert!(!app.search.catalogue_pending);
    let serial = app.search.serial;
    app.handle_api(ApiResponse::Search {
        query: "ambient".into(),
        serial,
        result: Ok(catalogue_answer()),
    });
    assert!(app.search.results.get().is_none());
    app.soundcloud_search_finished(sc_request(&app), SoundCloudSearchResults::default());
    assert_eq!(app.settings.search_history, ["ambient"]);
    app.apply(
        Action::SetSearchSource(SearchSource::All),
        &egui::Context::default(),
    );
    assert!(app.search.catalogue_pending);
    app.backend.shutdown();
}

#[test]
fn soundcloud_collection_pages_ignore_old_generations_and_append_uploads() {
    let mut app = test_app("sc-collection-paging");
    app.backend.set_offline(true);
    let uri = crate::soundcloud::user_uri(9);
    app.open(Page::SoundCloud(uri.clone()));
    let generation = app.soundcloud_pages[&uri].generation;
    let content = SoundCloudCollection {
        title: "Uploader".into(),
        tracks: vec![Track {
            uri: "soundcloud:track:1".into(),
            ..Default::default()
        }],
        next: Some("users/9/tracks?cursor=one".into()),
        ..Default::default()
    };
    app.handle_backend_events(vec![Event::SoundCloudCollection {
        uri: uri.clone(),
        generation: generation + 1,
        more: false,
        result: Ok(content.clone()),
    }]);
    assert!(app.soundcloud_pages[&uri].loading);
    app.handle_backend_events(vec![Event::SoundCloudCollection {
        uri: uri.clone(),
        generation,
        more: false,
        result: Ok(content),
    }]);
    let before = app.soundcloud_pages[&uri].generation;
    app.load_soundcloud_page(uri.clone(), true);
    let generation = app.soundcloud_pages[&uri].generation;
    app.handle_backend_events(vec![Event::SoundCloudCollection {
        uri: uri.clone(),
        generation,
        more: true,
        result: Err("Temporary failure".into()),
    }]);
    app.apply(
        Action::Reload(Page::SoundCloud(uri.clone())),
        &egui::Context::default(),
    );
    assert_eq!(
        app.soundcloud_pages[&uri]
            .content
            .get()
            .unwrap()
            .tracks
            .len(),
        1
    );
    let generation = app.soundcloud_pages[&uri].generation;
    app.handle_backend_events(vec![Event::SoundCloudCollection {
        uri: uri.clone(),
        generation,
        more: true,
        result: Ok(SoundCloudCollection {
            tracks: vec![Track {
                uri: "soundcloud:track:2".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
    }]);
    let page = &app.soundcloud_pages[&uri];
    assert!(!page.loading);
    assert!(page.generation > before);
    let content = page.content.get().unwrap();
    assert_eq!(content.title, "Uploader");
    assert_eq!(content.tracks.len(), 2);
    assert!(content.next.is_none());
    app.backend.shutdown();
}

#[test]
fn pasting_a_soundcloud_link_reveals_its_source_and_entity_kind() {
    let mut app = test_app("sc-paste-link");
    app.backend.set_offline(true);
    app.search.source = SearchSource::Spotify;
    app.search.filter = SearchFilter::Albums;
    app.run_search("https://soundcloud.com/uploader/track".into());
    app.apply_actions(&egui::Context::default());
    assert_eq!(app.search.source, SearchSource::SoundCloud);
    assert_eq!(app.search.filter, SearchFilter::All);
    assert!(app.search.soundcloud_pending);
    assert!(!app.search.catalogue_pending);
    app.backend.shutdown();
}

#[test]
fn resubmitting_a_query_can_refresh_an_expired_soundcloud_cursor() {
    let mut app = test_app("sc-refresh-cursor");
    app.backend.set_offline(true);
    app.search.committed = "ambient".into();
    app.search.results = Loadable::Loaded(Default::default());
    app.search.soundcloud = Loadable::Loaded(SoundCloudSearchResults {
        errors: vec!["Expired cursor".into()],
        retry_page: Some(SoundCloudSearchKind::Tracks),
        ..Default::default()
    });
    let serial = app.search.serial;
    app.run_search("ambient".into());
    app.apply_actions(&egui::Context::default());
    assert!(app.search.serial > serial);
    assert!(app.search.soundcloud_pending);
    assert!(matches!(app.search.soundcloud, Loadable::Loading));
    app.backend.shutdown();
}

/// A query the debounce committed after a pause, answered with results.
fn typed_search(app: &mut App, query: &str) {
    app.backend.set_offline(true);
    app.search.query = query.into();
    app.run_typed_search(query.into());
    let serial = app.search.serial;
    answer_search(app, query, serial);
}

/// The field emptied, or its selection typed over.
fn end_search_run(app: &mut App) {
    app.actions.push(Action::EndSearchRun);
    app.apply_actions(&egui::Context::default());
}

/// Enter in the search field.
fn submit_search(app: &mut App, query: &str) {
    app.backend.set_offline(true);
    app.search.query = query.into();
    app.actions.push(Action::Search(query.into()));
    app.apply_actions(&egui::Context::default());
}

#[test]
fn pauses_while_typing_record_only_the_final_query() {
    let mut app = test_app("search-typing-prefixes");
    app.settings.search_history = vec!["older".into()];
    for query in ["ab", "abs", "absolut", "abso", "absolutely"] {
        typed_search(&mut app, query);
    }
    assert_eq!(app.settings.search_history, ["absolutely", "older"]);

    // Enter on a query whose typed search is still on its way ends the
    // run, and its answer still replaces the run's prefix.
    end_search_run(&mut app);
    app.settings.search_history.clear();
    typed_search(&mut app, "abs");
    app.search.query = "absolutely".into();
    app.run_typed_search("absolutely".into());
    let serial = app.search.serial;
    submit_search(&mut app, "absolutely");
    assert_eq!(app.search.serial, serial);
    answer_search(&mut app, "absolutely", serial);
    assert_eq!(app.settings.search_history, ["absolutely"]);
    typed_search(&mut app, "absolutely sweet");
    assert_eq!(
        app.settings.search_history,
        ["absolutely sweet", "absolutely"]
    );
    app.backend.shutdown();
}

#[test]
fn a_new_query_or_a_finished_search_keeps_its_own_recent_entry() {
    let mut app = test_app("search-typing-separate");
    // Typing over the whole query starts a different search, even when
    // the new query is a prefix of the old one.
    typed_search(&mut app, "beatles");
    end_search_run(&mut app);
    typed_search(&mut app, "beat");
    assert_eq!(app.settings.search_history, ["beat", "beatles"]);

    // A different query typed after deleting the old one.
    typed_search(&mut app, "queen");
    assert_eq!(app.settings.search_history, ["queen", "beat", "beatles"]);

    // Emptying the field ends the run.
    app.settings.search_history.clear();
    typed_search(&mut app, "ab");
    end_search_run(&mut app);
    app.run_typed_search(String::new());
    typed_search(&mut app, "abba");
    assert_eq!(app.settings.search_history, ["abba", "ab"]);

    // A search submitted with Enter is kept even if typing extends it.
    end_search_run(&mut app);
    app.settings.search_history.clear();
    submit_search(&mut app, "ab");
    let serial = app.search.serial;
    answer_search(&mut app, "ab", serial);
    typed_search(&mut app, "abba");
    assert_eq!(app.settings.search_history, ["abba", "ab"]);

    // So is Enter on a query that already has results.
    end_search_run(&mut app);
    app.settings.search_history.clear();
    typed_search(&mut app, "ab");
    submit_search(&mut app, "ab");
    typed_search(&mut app, "abba");
    assert_eq!(app.settings.search_history, ["abba", "ab"]);
    app.backend.shutdown();
}

#[test]
fn typing_never_replaces_a_recent_search_it_did_not_add() {
    let mut app = test_app("search-typing-existing");
    app.settings.search_history = vec!["older".into(), "ab".into()];
    typed_search(&mut app, "ab");
    typed_search(&mut app, "abc");
    assert_eq!(app.settings.search_history, ["abc", "ab", "older"]);

    // An answer for the run before a selection was typed over belongs
    // to that run.
    app.settings.search_history.clear();
    app.search.query = "beatles".into();
    app.run_typed_search("beatles".into());
    let serial = app.search.serial;
    end_search_run(&mut app);
    answer_search(&mut app, "beatles", serial);
    typed_search(&mut app, "beat");
    assert_eq!(app.settings.search_history, ["beat", "beatles"]);
    app.backend.shutdown();
}

fn cover_dialog(request: Option<u64>) -> Dialog {
    Dialog::EditPlaylist {
        id: "pl1".into(),
        name: "Test".into(),
        description: String::new(),
        public: Some(false),
        cover: crate::playlist_cover::Draft {
            request,
            ..Default::default()
        },
    }
}

fn test_cover() -> crate::playlist_cover::Cover {
    test_cover_color([220, 20, 40])
}

fn test_cover_color(color: [u8; 3]) -> crate::playlist_cover::Cover {
    let pixels = image::RgbImage::from_pixel(16, 16, image::Rgb(color));
    let mut bytes = std::io::Cursor::new(Vec::new());
    pixels
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    crate::playlist_cover::prepare(bytes.get_ref()).unwrap()
}

#[test]
fn reopening_cover_details_does_not_start_a_second_upload() {
    let mut app = test_app("cover-reopened-in-flight");
    app.backend.set_offline(true);
    let ctx = egui::Context::default();
    app.dialog = Some(cover_dialog(None));
    if let Some(Dialog::EditPlaylist { cover, .. }) = &mut app.dialog {
        cover.selection = Some(test_cover());
    }
    app.apply(Action::UploadPlaylistCover("pl1".into()), &ctx);
    let request = app.cover_request;
    app.apply(Action::CloseDialog, &ctx);
    app.apply(Action::ShowDialog(cover_dialog(None)), &ctx);
    // A stale action or another UI entry point cannot overlap that PUT.
    if let Some(Dialog::EditPlaylist { cover, .. }) = &mut app.dialog {
        cover.selection = Some(test_cover());
    }
    app.apply(Action::UploadPlaylistCover("pl1".into()), &ctx);
    assert_eq!(
        app.cover_request, request,
        "the first upload still owns the playlist"
    );
    let Some(Dialog::EditPlaylist { cover, .. }) = &app.dialog else {
        panic!()
    };
    assert_eq!(cover.uploading, Some(request));
    app.backend.shutdown();
}

#[test]
fn cover_picker_cancellation_and_stale_completion_preserve_the_dialog() {
    let mut app = test_app("cover-picker");
    app.dialog = Some(cover_dialog(Some(2)));
    app.cover_chosen("pl1", 1, Ok(Some(test_cover())));
    let Some(Dialog::EditPlaylist { cover, .. }) = &app.dialog else {
        panic!()
    };
    assert!(cover.selection.is_none());
    assert_eq!(cover.request, Some(2));
    app.cover_chosen("pl1", 2, Ok(None));
    let Some(Dialog::EditPlaylist { cover, .. }) = &app.dialog else {
        panic!()
    };
    assert!(cover.request.is_none());
    assert!(cover.error.is_none());
    app.dialog = None;
    app.cover_chosen("pl1", 2, Ok(Some(test_cover())));
    assert!(app.dialog.is_none());
    app.backend.shutdown();
}

#[test]
fn failed_cover_upload_preserves_preview_and_success_refreshes_library_art() {
    let mut app = test_app("cover-upload");
    app.dialog = Some(cover_dialog(None));
    let cover = test_cover();
    if let Some(Dialog::EditPlaylist { cover: draft, .. }) = &mut app.dialog {
        draft.selection = Some(cover.clone());
        draft.uploading = Some(1);
    }
    app.cover_uploads.insert("pl1".into(), 1);
    app.handle_api(ApiResponse::PlaylistCoverUploaded {
        id: "pl1".into(),
        request: 1,
        previous_urls: vec![],
        cover: cover.clone(),
        result: Err(crate::api::ApiError::Status {
            status: 403,
            message: "Forbidden".into(),
        }),
    });
    let Some(Dialog::EditPlaylist { cover: draft, .. }) = &app.dialog else {
        panic!()
    };
    assert!(draft.uploading.is_none());
    assert!(draft.selection.is_some());
    assert!(draft.error.as_ref().unwrap().contains("sign in again"));
    app.library.playlists = Loadable::Loaded(vec![Playlist {
        id: "pl1".into(),
        ..Default::default()
    }]);
    if let Some(Dialog::EditPlaylist { cover: draft, .. }) = &mut app.dialog {
        draft.uploading = Some(2);
    }
    app.cover_uploads.insert("pl1".into(), 2);
    app.handle_api(ApiResponse::PlaylistCoverUploaded {
        id: "pl1".into(),
        request: 2,
        previous_urls: vec![],
        cover: cover.clone(),
        result: Ok(()),
    });
    assert_eq!(
        app.library.playlists.get().unwrap()[0].images[0].url,
        cover.uri
    );
    assert!(app.uploaded_covers.contains_key("pl1"));
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Ok(crate::api::models::Page {
            items: vec![Playlist {
                id: "pl1".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
    });
    assert_eq!(
        app.library.playlists.get().unwrap()[0].images[0].url,
        cover.uri,
        "lagging metadata must not undo the uploaded artwork"
    );
    let Some(Dialog::EditPlaylist { cover: draft, .. }) = &app.dialog else {
        panic!()
    };
    assert!(draft.selection.is_none());
    assert!(draft.error.is_none());
    app.backend.shutdown();
}

#[test]
fn old_upload_completion_does_not_change_a_reopened_dialog() {
    for succeeds in [false, true] {
        for newer_upload in [None, Some(2)] {
            let mut app = test_app("reopened-cover-upload");
            app.dialog = Some(cover_dialog(None));
            let selected = test_cover();
            if let Some(Dialog::EditPlaylist { cover, .. }) = &mut app.dialog {
                cover.selection = Some(selected.clone());
                cover.uploading = Some(1);
            }
            app.dialog = None;
            app.dialog = Some(cover_dialog(Some(3)));
            if let Some(Dialog::EditPlaylist { cover, .. }) = &mut app.dialog {
                cover.selection = Some(selected.clone());
                cover.uploading = newer_upload;
                cover.error = Some("Newer selection error".into());
            }
            app.cover_uploads
                .insert("pl1".into(), newer_upload.unwrap_or(1));
            app.handle_api(ApiResponse::PlaylistCoverUploaded {
                id: "pl1".into(),
                request: 1,
                previous_urls: vec![],
                cover: selected.clone(),
                result: if succeeds {
                    Ok(())
                } else {
                    Err(crate::api::ApiError::Status {
                        status: 403,
                        message: "Forbidden".into(),
                    })
                },
            });
            let Some(Dialog::EditPlaylist { cover, .. }) = &app.dialog else {
                panic!()
            };
            assert_eq!(cover.selection.as_ref().unwrap().uri, selected.uri);
            assert_eq!(cover.uploading, newer_upload);
            assert_eq!(cover.request, Some(3));
            assert_eq!(cover.error.as_deref(), Some("Newer selection error"));
            app.backend.shutdown();
        }
    }
}

#[test]
fn a_late_url_from_an_earlier_upload_cannot_replace_the_new_cover() {
    let mut app = test_app("cover-lagging-earlier-upload");
    app.backend.set_offline(true);
    app.library.playlists = Loadable::Loaded(vec![Playlist {
        id: "pl1".into(),
        images: vec![Image {
            url: "original".into(),
            ..Default::default()
        }],
        ..Default::default()
    }]);
    let current = test_cover_color([20, 40, 220]);
    for request in [1, 2] {
        app.cover_uploads.insert("pl1".into(), request);
        app.handle_api(ApiResponse::PlaylistCoverUploaded {
            id: "pl1".into(),
            request,
            previous_urls: vec!["original".into()],
            cover: if request == 1 {
                test_cover()
            } else {
                current.clone()
            },
            result: Ok(()),
        });
    }
    app.handle_api(ApiResponse::MyPlaylists {
        offset: 0,
        generation: app.library.playlists_generation,
        result: Ok(crate::api::models::Page {
            items: vec![Playlist {
                id: "pl1".into(),
                images: vec![Image {
                    url: "https://art.example/earlier-upload.jpg".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }),
    });
    assert_eq!(
        app.library.playlists.get().unwrap()[0].images[0].url,
        current.uri,
        "a new URL does not establish which upload it contains"
    );
    let earlier = vec![Image {
        url: "https://art.example/earlier-upload.jpg".into(),
        ..Default::default()
    }];
    // A check started for the superseded upload cannot confirm request 2.
    app.cover_checked("pl1", 1, earlier.clone(), Ok(true));
    assert_eq!(app.uploaded_covers["pl1"].request, 2);
    let latest = vec![Image {
        url: "https://art.example/current-upload.jpg".into(),
        ..Default::default()
    }];
    let mut latest_reply = latest.clone();
    app.reconcile_playlist_cover("pl1", &mut latest_reply);
    assert_eq!(latest_reply[0].url, current.uri);
    assert_eq!(app.uploaded_covers["pl1"].checking, Some(earlier.clone()));
    assert_eq!(app.uploaded_covers["pl1"].next_images, Some(latest.clone()));
    app.cover_checked("pl1", 2, earlier, Ok(false));
    assert_eq!(app.uploaded_covers["pl1"].checking, Some(latest.clone()));
    assert_eq!(
        app.library.playlists.get().unwrap()[0].images[0].url,
        current.uri
    );
    // A failed download also preserves the preview and remains retryable.
    app.cover_checked("pl1", 2, latest.clone(), Err("offline".into()));
    assert!(app.uploaded_covers["pl1"].checking.is_none());
    app.reconcile_playlist_cover("pl1", &mut latest.clone());
    app.cover_checked("pl1", 2, latest.clone(), Ok(true));
    assert!(!app.uploaded_covers.contains_key("pl1"));
    assert_eq!(app.library.playlists.get().unwrap()[0].images, latest);
    app.backend.shutdown();
}

#[test]
fn confirmed_spotify_art_retires_the_override_and_accepts_later_changes() {
    for confirm_from_library in [false, true] {
        let mut app = test_app("confirmed-cover");
        let remote = |url: &str| {
            vec![crate::api::models::Image {
                url: url.into(),
                width: None,
                height: None,
            }]
        };
        let playlist = |url: &str| Playlist {
            id: "pl1".into(),
            images: remote(url),
            ..Default::default()
        };
        app.library.playlists = Loadable::Loaded(vec![playlist("old")]);
        let page = app.playlist_pages.entry("pl1".into()).or_default();
        page.playlist = Loadable::Loaded(playlist("old"));
        let generation = page.generation;
        let cover = test_cover();
        app.cover_uploads.insert("pl1".into(), 1);
        app.handle_api(ApiResponse::PlaylistCoverUploaded {
            id: "pl1".into(),
            request: 1,
            previous_urls: vec!["old".into()],
            cover: cover.clone(),
            result: Ok(()),
        });
        app.handle_api(ApiResponse::Playlist {
            id: "pl1".into(),
            generation: generation + 1,
            result: Ok(playlist("stale-generation")),
        });
        assert!(app.uploaded_covers.contains_key("pl1"));
        for url in ["old", "confirmed", "changed-elsewhere"] {
            if confirm_from_library {
                app.handle_api(ApiResponse::MyPlaylists {
                    offset: 0,
                    generation: app.library.playlists_generation,
                    result: Ok(crate::api::models::Page {
                        items: vec![playlist(url)],
                        ..Default::default()
                    }),
                });
            } else {
                app.handle_api(ApiResponse::Playlist {
                    id: "pl1".into(),
                    generation,
                    result: Ok(playlist(url)),
                });
            }
            if url == "confirmed" {
                assert_eq!(
                    app.library.playlists.get().unwrap()[0].images[0].url,
                    cover.uri
                );
                app.cover_checked("pl1", 1, remote(url), Ok(true));
            }
            let expected = if url == "old" { &cover.uri } else { url };
            if confirm_from_library {
                assert_eq!(
                    app.library.playlists.get().unwrap()[0].images[0].url,
                    expected
                );
            } else {
                assert_eq!(
                    app.playlist_pages["pl1"].playlist.get().unwrap().images[0].url,
                    expected
                );
            }
            assert_eq!(app.uploaded_covers.contains_key("pl1"), url == "old");
            if url == "confirmed" {
                assert_eq!(app.library.playlists.get().unwrap()[0].images[0].url, url);
                assert_eq!(
                    app.playlist_pages["pl1"].playlist.get().unwrap().images[0].url,
                    url
                );
            }
        }
        app.backend.shutdown();
    }
}

#[test]
fn friends_can_forget_identity_and_dismiss_secret_while_offline() {
    let ctx = egui::Context::default();
    let mut app = test_app("friends-offline-leave");
    app.offline = true;
    app.friends_feed.profile = Some(crate::friends::Profile {
        user_id: "fixture-user".into(),
        display_name: "Fixture".into(),
    });
    app.friends_feed.recovery_secret = Some("fixture-secret".into());
    app.apply(Action::Friends(crate::friends::Action::DismissSecret), &ctx);
    assert!(app.friends_feed.recovery_secret.is_none());
    app.apply(Action::Friends(crate::friends::Action::Leave), &ctx);
    assert!(app.friends_feed.profile.is_none());
    assert!(app.friends_feed.posts.is_empty());
    app.backend.shutdown();
}

/// Friend activity takes the right panel's place: opening it closes the
/// Queue and Lyrics, and opening either of them closes it.
#[test]
fn friend_activity_swaps_places_with_the_queue_and_lyrics() {
    let ctx = egui::Context::default();
    let mut app = test_app("friends-panel-swap");
    app.show_queue_panel = true;
    app.apply(Action::ToggleFriendsPanel, &ctx);
    assert!(app.show_friends_panel && !app.show_queue_panel);
    app.apply(Action::ToggleQueuePanel, &ctx);
    assert!(app.show_queue_panel && !app.show_friends_panel);
    app.apply(Action::ToggleFriendsPanel, &ctx);
    app.apply(Action::ToggleLyricsPanel, &ctx);
    assert!(app.show_lyrics_panel && !app.show_friends_panel);
    app.apply(Action::ToggleFriendsPanel, &ctx);
    assert!(app.show_friends_panel && !app.show_lyrics_panel);
    app.apply(Action::ToggleFriendsPanel, &ctx);
    assert!(!app.show_friends_panel && !app.show_queue_panel && !app.show_lyrics_panel);
    app.backend.shutdown();
}

/// The Listening activity button sits in the player bar beside Lyrics,
/// and gives way in a narrow window before it crowds Repeat.
#[cfg(feature = "demo")]
#[test]
fn the_listening_activity_button_never_crowds_the_transport() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = test_app("friends-button-room");
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    let mut shown_at = None;
    for width in (760..=1600).step_by(8) {
        let width = width as f32;
        let mut tree = None;
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            output.textures_delta.clear();
            tree = output.platform_output.accesskit_update;
        }
        let tree = tree.unwrap();
        let button = |label: &str| {
            tree.nodes.iter().find_map(|(_, node)| {
                (node.role() == egui::accesskit::Role::Button
                    && node.label().is_some_and(|text| text.starts_with(label)))
                .then(|| node.bounds().unwrap())
            })
        };
        let repeat = button("Repeat").expect("Repeat");
        let lyrics = button("Lyrics").expect("Lyrics");
        if let Some(friends) = button("Listening activity") {
            shown_at.get_or_insert(width);
            assert!(friends.y0 > 700.0, "in the player bar at {width}");
            assert!(friends.x1 <= lyrics.x0, "before Lyrics at {width}");
            assert!(friends.x0 - repeat.x1 >= 10.0, "clear of Repeat at {width}");
        } else {
            assert!(shown_at.is_none(), "it stays once shown, gone at {width}");
        }
    }
    assert!(
        shown_at.is_some_and(|width| width > 760.0 && width <= 900.0),
        "first shown at {shown_at:?}"
    );
    app.backend.shutdown();
}

/// Long titles truncate instead of widening Friend activity: the panel
/// keeps the narrow width chosen for it.
#[cfg(feature = "demo")]
#[test]
fn long_friend_titles_never_widen_the_panel() {
    let ctx = egui::Context::default();
    let mut app = test_app("friends-panel-width");
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    app.settings.queue_width = crate::theme::SIDE_PANEL_MIN_WIDTH;
    app.show_friends_panel = true;
    let long = "A very long song title that never ends ".repeat(4);
    app.friends = Loadable::Loaded(vec![crate::session_reads::FriendActivity {
        user_uri: "spotify:user:a".into(),
        user_name: long.clone(),
        image_url: None,
        timestamp_ms: 1,
        playing: true,
        track_uri: "spotify:track:1".into(),
        track_name: long.clone(),
        artist_uri: Some("spotify:artist:1".into()),
        artist_name: long.clone(),
        album_uri: Some("spotify:album:1".into()),
        cover_url: None,
        context_uri: Some("spotify:playlist:1".into()),
        context_name: Some(long),
    }]);
    for _ in 0..4 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        output.textures_delta.clear();
    }
    let width = egui::containers::panel::PanelState::load(&ctx, egui::Id::new("friends-panel"))
        .unwrap()
        .size()
        .x;
    assert!(
        width <= crate::theme::SIDE_PANEL_MIN_WIDTH + 1.0,
        "the panel grew to {width}"
    );
    app.backend.shutdown();
}

/// A refresh that fails keeps the friends already on screen, and only one
/// request is in flight at a time.
#[test]
fn a_failed_friend_refresh_keeps_the_last_answer() {
    let mut app = test_app("friends-refresh");
    let friend = crate::session_reads::FriendActivity {
        user_uri: "spotify:user:a".into(),
        user_name: "Ann".into(),
        image_url: None,
        timestamp_ms: 1,
        playing: false,
        track_uri: "spotify:track:1".into(),
        track_name: "Song".into(),
        artist_uri: None,
        artist_name: "Band".into(),
        album_uri: None,
        cover_url: None,
        context_uri: None,
        context_name: None,
    };
    app.refresh_friends();
    assert!(app.friends.is_loading());
    app.receive_friends(app.friends_generation.current(), Ok(vec![friend.clone()]));
    app.refresh_friends();
    assert!(app.friends_in_flight);
    assert_eq!(app.friends.get(), Some(&vec![friend.clone()]));
    app.receive_friends(app.friends_generation.current(), Err("offline".into()));
    assert_eq!(app.friends.get(), Some(&vec![friend]));
    assert!(!app.friends_in_flight);
    app.backend.shutdown();
}

/// An answer for the account that signed out never fills the panel for
/// the next one.
#[test]
fn friends_from_a_signed_out_account_are_dropped() {
    let mut app = test_app("friends-account");
    let friend = crate::session_reads::FriendActivity {
        user_uri: "spotify:user:a".into(),
        user_name: "Ann".into(),
        image_url: None,
        timestamp_ms: 1,
        playing: false,
        track_uri: "spotify:track:1".into(),
        track_name: "Song".into(),
        artist_uri: None,
        artist_name: "Band".into(),
        album_uri: None,
        cover_url: None,
        context_uri: None,
        context_name: None,
    };
    app.refresh_friends();
    let asked = app.friends_generation.current();
    app.receive_friends(asked, Ok(vec![friend.clone()]));
    app.refresh_friends();
    app.reset_data();
    assert!(!app.friends_in_flight);
    assert_eq!(app.friends, Loadable::NotLoaded);
    app.receive_friends(asked, Ok(vec![friend]));
    assert_eq!(app.friends, Loadable::NotLoaded);
    app.backend.shutdown();
}

/// Demo mode is offline, but it reads cover art and its colours like
/// the real app: the page header and the player bar take their tint.
#[test]
fn an_offline_app_keeps_the_colours_read_from_cover_art() {
    let mut app = test_app("offline-accent");
    app.offline = true;
    // The colour arrives as the backend reports it; nothing is fetched.
    let url = "https://i.scdn.co/image/offline-accent";
    app.handle_backend_events(vec![Event::Accent {
        url: url.into(),
        color: [200, 40, 40],
        palette: vec![[200, 40, 40], [40, 40, 200]],
    }]);
    assert_eq!(
        app.tint_for(Some(url)),
        Some(app.palette.tint_from_art([200, 40, 40]))
    );
    assert_eq!(
        app.art_palettes.get(url).map(Vec::as_slice),
        Some(&[[200, 40, 40], [40, 40, 200]][..])
    );
}

/// Two lookups of one adder can overlap; the one that found nothing
/// must not turn a shown name back into the bare id.
#[test]
fn a_failed_name_lookup_keeps_the_name_already_found() {
    let mut app = test_app("adder-name-race");
    app.request_user_names(vec!["kasia-id".into()]);
    app.set_user_name("kasia-id".into(), Some("Kasia".into()));
    let revision = app.user_names_revision;
    app.set_user_name("kasia-id".into(), None);
    assert_eq!(
        app.user_names.get("kasia-id"),
        Some(&Some("Kasia".to_string()))
    );
    assert_eq!(app.user_names_revision, revision, "nothing to redraw");
    // A renamed account still shows its new name.
    app.set_user_name("kasia-id".into(), Some("Kasia M.".into()));
    assert_eq!(
        app.user_names.get("kasia-id"),
        Some(&Some("Kasia M.".to_string()))
    );
    // An id nobody could name stays unnamed, to be shown as the id.
    app.set_user_name("nobody".into(), None);
    assert_eq!(app.user_names.get("nobody"), Some(&None));
    app.backend.shutdown();
}

/// The avatar a lookup found is kept like the name: a later lookup of
/// the same id that found nothing must not take the picture away, and
/// a new picture replaces an old one.
#[test]
fn an_avatar_lookup_keeps_the_picture_already_found() {
    let mut app = test_app("adder-avatar-race");
    app.set_user_image("kasia-id".into(), Some("https://i.scdn.co/image/a".into()));
    app.set_user_image("kasia-id".into(), None);
    assert_eq!(
        app.user_images.get("kasia-id").and_then(Option::as_deref),
        Some("https://i.scdn.co/image/a")
    );
    // A renamed account's new picture shows instead.
    app.set_user_image("kasia-id".into(), Some("https://i.scdn.co/image/b".into()));
    assert_eq!(
        app.user_images.get("kasia-id").and_then(Option::as_deref),
        Some("https://i.scdn.co/image/b")
    );
    // An id with no picture stays without one.
    app.set_user_image("nobody".into(), None);
    assert_eq!(app.user_images.get("nobody"), Some(&None));
    app.backend.shutdown();
}

/// A replaced window, as when the mini player's taskbar setting
/// changes, is titled with the playing song again, not left as
/// "Siphon".
#[test]
fn a_new_window_is_titled_with_the_playing_song() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.attach(&ctx);
    app.window_title = "Bonobo - Rosewood".into();
    app.attach(&ctx);
    assert!(
        app.window_title.is_empty(),
        "the next frame sends the title again"
    );
}

/// A saved equalizer preset keeps the preamp with the bands, replaces
/// one of the same name, comes back exactly when chosen, turning the
/// equalizer on, and can be deleted (#702).
#[test]
fn saved_equalizer_presets_keep_their_preamp_and_bands() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    let correction = [1.2, 0.0, -1.9, -2.0, 0.0, 1.6, 1.6, 2.6, 0.0, -4.4];
    app.settings.eq_preamp_db = -3.0;
    app.settings.eq_bands_db = correction;
    app.apply(Action::SaveEqPreset("  AirPods ".into()), &ctx);
    app.apply(Action::SaveEqPreset("   ".into()), &ctx);
    assert_eq!(
        app.settings.eq_user_presets,
        [crate::settings::UserEqPreset {
            name: "AirPods".into(),
            preamp_db: -3.0,
            bands_db: correction,
        }]
    );

    app.apply(Action::ApplyEqPreset(0), &ctx);
    app.settings.eq_preamp_db = 0.0;
    app.settings.eq_on = false;
    app.apply(Action::ApplyUserEqPreset("AirPods".into()), &ctx);
    assert_eq!(app.settings.eq_bands_db, correction);
    assert_eq!(app.settings.eq_preamp_db, -3.0);
    assert!(app.settings.eq_on);
    assert_eq!(app.winamp.eq.lock().unwrap().bands_db, correction);

    app.settings.eq_preamp_db = -6.0;
    app.apply(Action::SaveEqPreset("AirPods".into()), &ctx);
    assert_eq!(
        app.settings.eq_user_presets.len(),
        1,
        "saved again in place"
    );
    assert_eq!(app.settings.eq_user_presets[0].preamp_db, -6.0);

    app.apply(Action::DeleteEqPreset("AirPods".into()), &ctx);
    assert!(app.settings.eq_user_presets.is_empty());
    assert_eq!(app.settings.eq_bands_db, correction, "the sound stays");
    app.backend.shutdown();
}

/// The visualizers' dial offers the rate of the screen showing the main
#[test]
fn the_visualizer_dial_offers_the_main_windows_screen() {
    let mut app = headless_app();
    assert_eq!(app.visualiser_screen_hz(), 0, "no screen has said");
    assert_eq!(app.visualiser_screen_hz(), 0, "no screen yet");
    app.screen_hz = 165;
    assert_eq!(app.visualiser_screen_hz(), 165, "the window's own");
    app.screen_hz = 0;
    assert_eq!(app.visualiser_screen_hz(), 0, "an unusable answer");
}

/// A window in the Dock is drawn no frames, so the one frame a Show
/// request buys has to be the frame that brings it back. Focus alone
/// leaves it down there, and nothing asks again.
#[test]
fn showing_a_minimized_window_restores_it_before_focusing_it() {
    // #given a window exists, minimized rather than closed
    let mut app = headless_app();
    let ctx = egui::Context::default();
    assert!(!app.window_hidden, "a window this app still owns");

    // #when something asks for the window: the Dock, the tray, or
    // `spotifast show`
    let mut output = ctx.run_ui(Default::default(), |ui| {
        app.apply(Action::ShowWindow, ui.ctx());
    });
    output.textures_delta.clear();

    // #then
    let commands = &output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .expect("the root viewport")
        .commands;
    assert!(
        commands.contains(&egui::ViewportCommand::Minimized(false)),
        "asked to show, but never asked to come out of the Dock: {commands:?}"
    );
    assert!(
        commands.contains(&egui::ViewportCommand::Focus),
        "restored but left behind whatever is in front of it: {commands:?}"
    );
}

#[test]
fn repeated_show_requests_never_close_or_hide_the_window() {
    for hidden in [false, true] {
        let mut app = headless_app();
        app.window_hidden = hidden;
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            app.apply(Action::ShowWindow, ui.ctx());
            app.apply(Action::ShowWindow, ui.ctx());
        });
        output.textures_delta.clear();
        assert!(!app.hide_intent);
        assert_eq!(app.wants_show, hidden);
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(!commands.contains(&egui::ViewportCommand::Close));
        if !hidden {
            assert!(commands.contains(&egui::ViewportCommand::Focus));
        }
        app.backend.shutdown();
    }
}

/// The media controls are handed a downloaded file, never a URL: macOS
/// loads cover art itself and dereferences a failed load without
/// checking it, so a URL that does not answer aborts the process. The
/// sync runs every frame, so the answer is remembered -- which means
/// emptying the cache has to forget it, or the path outlives the file.
#[test]
fn the_media_controls_only_hear_about_artwork_that_exists() {
    // #given
    let mut app = headless_app();
    let ctx = egui::Context::default();
    let url = "https://i.scdn.co/image/abc";
    let file = app.dirs.cache.join("art").join("0badc0de");
    std::fs::create_dir_all(file.parent().expect("a parent")).expect("the art cache");
    std::fs::write(&file, b"jpeg-ish").expect("a cached file");

    // #then nothing has been downloaded for this song yet
    assert_eq!(app.media_art_file(&ctx, url), None);
    assert!(
        !app.backend.art().prefetch(&ctx, url),
        "the miss should have started the download"
    );

    // #when the cache holds it, that file is what the controls are told
    app.media_art = Some((url.to_owned(), file.clone()));
    assert_eq!(app.media_art_file(&ctx, url), Some(file.clone()));

    // #then another song is not covered by what is remembered
    assert_eq!(
        app.media_art_file(&ctx, "https://i.scdn.co/image/def"),
        None
    );

    // #when the artwork cache is emptied, the backend is asked to do it
    // and the remembered path waits for its answer
    app.actions.push(Action::ClearArtCache);
    app.apply_actions(&ctx);
    assert_eq!(app.backend.take_art_cache_clears(), 1);
    assert_eq!(app.media_art, Some((url.to_owned(), file.clone())));
    app.handle_backend_events(vec![Event::ArtCacheCleared(Ok(8))]);
    assert_eq!(app.media_art, None, "a path into a deleted cache");

    let _ = std::fs::remove_file(&file);
}

#[test]
fn thumbnail_transport_tracks_optimistic_pause_and_window_recreation() {
    use crate::thumbbar::{Icon, ThumbCommand, buttons};
    let mut app = headless_app();
    app.backend.set_offline(true);
    let ctx = egui::Context::default();
    assert!(!app.thumb_state(true).has_track);
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:thumbnail".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    let state = app.thumb_state(true);
    assert!(state.has_track && state.playing && state.can_control);
    assert_eq!(buttons(&state)[1].icon, Icon::Pause);
    app.apply(ThumbCommand::PlayPause.action(&state).unwrap(), &ctx);
    assert_eq!(
        buttons(&app.thumb_state(true))[1].icon,
        Icon::Play,
        "pause updates before a backend reply"
    );
    app.window_gone();
    app.attach(&ctx);
    assert_eq!(buttons(&app.thumb_state(false))[1].icon, Icon::Play);
    assert!(!app.thumb_state(false).dark);
    app.backend.shutdown();
}

#[test]
fn changing_mini_taskbar_visibility_recreates_only_an_open_mini_window() {
    let mut app = headless_app();
    app.backend.set_offline(true);
    let ctx = egui::Context::default();
    app.apply(Action::SetWinampTaskbar(false), &ctx);
    assert!(!app.settings.winamp_show_taskbar);
    assert!(!app.switch_intent, "settings do not close the main window");
    app.settings.winamp_window = true;
    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:continues".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    let mut output = ctx.run_ui(egui::RawInput::default(), |_ui| {
        app.apply(Action::SetWinampTaskbar(true), &ctx);
    });
    output.textures_delta.clear();
    assert!(app.settings.winamp_window && app.switch_intent);
    assert!(!app.hide_intent && !app.quit_requested);
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::Close))
    );
    assert_eq!(app.local.playback, Playback::Playing);
    assert_eq!(
        app.local.track.as_ref().unwrap().uri,
        "spotify:track:continues"
    );
    app.switch_intent = false;
    let mut output = ctx.run_ui(egui::RawInput::default(), |_ui| {
        app.apply(Action::SetWinampTaskbar(true), &ctx);
    });
    output.textures_delta.clear();
    assert!(!app.switch_intent);
    assert!(
        !output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::Close))
    );
    app.apply(Action::ToggleWinampWindow, &ctx);
    assert!(
        !app.settings.winamp_window,
        "returning to the main interface remains available"
    );
    app.backend.shutdown();
}

#[test]
fn lyrics_fullscreen_restores_the_previous_window_mode() {
    for was_fullscreen in [false, true] {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .fullscreen = Some(was_fullscreen);
        let mut output = ctx.run_ui(input, |ui| {
            app.apply(Action::SetLyricsFullscreen(true), ui.ctx());
            assert!(app.show_lyrics_panel);
            assert_eq!(app.lyrics.fullscreen, Some(was_fullscreen));
            app.apply(Action::SetLyricsFullscreen(true), ui.ctx());
            assert_eq!(app.lyrics.fullscreen, Some(was_fullscreen));
            app.apply(Action::SetLyricsFullscreen(false), ui.ctx());
            assert!(app.show_lyrics_panel);
            assert_eq!(app.lyrics.fullscreen, None);
        });
        output.textures_delta.clear();
        let commands: Vec<_> = output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter_map(|command| {
                if let egui::ViewportCommand::Fullscreen(value) = command {
                    Some(*value)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(commands, vec![true, was_fullscreen]);
    }
}

#[test]
fn native_fullscreen_exit_restores_the_previous_window_mode() {
    for was_fullscreen in [false, true] {
        let mut app = headless_app();
        app.lyrics.fullscreen = Some(was_fullscreen);
        app.lyrics.fullscreen_seen = true;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .fullscreen = Some(false);
        let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
        output.textures_delta.clear();
        assert_eq!(app.lyrics.fullscreen, None);
        assert!(!app.lyrics.fullscreen_seen);
        let commands: Vec<_> = output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter_map(|command| {
                if let egui::ViewportCommand::Fullscreen(value) = command {
                    Some(*value)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(commands, vec![was_fullscreen]);
    }
}

#[test]
fn leaving_lyrics_fullscreen_keeps_window_bounds_until_native_restore() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    crate::theme::install(&ctx);
    app.lyrics.fullscreen = Some(false);
    app.lyrics.fullscreen_seen = true;
    app.window_geometry.size = Some([900.0, 650.0]);
    app.window_geometry.position = Some([100.0, 80.0]);
    // Escape is applied while the viewport still reports the old screen.
    app.actions.push(Action::SetLyricsFullscreen(false));
    for _ in 0..2 {
        let mut input = egui::RawInput::default();
        let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        viewport.fullscreen = Some(true);
        viewport.inner_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1920.0, 1080.0),
        ));
        viewport.outer_rect = viewport.inner_rect;
        let mut output = ctx.run_ui(input, |ui| {
            app.frame_ui(ui);
            app.remember_geometry(ui.ctx());
        });
        output.textures_delta.clear();
        assert_eq!(app.lyrics.fullscreen, None);
        assert_eq!(app.window_geometry.size, Some([900.0, 650.0]));
        assert_eq!(app.window_geometry.position, Some([100.0, 80.0]));
    }
    let mut input = egui::RawInput::default();
    let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
    viewport.fullscreen = Some(false);
    viewport.inner_rect = Some(egui::Rect::from_min_size(
        egui::pos2(120.0, 100.0),
        egui::vec2(940.0, 680.0),
    ));
    viewport.outer_rect = viewport.inner_rect;
    let mut output = ctx.run_ui(input, |ui| {
        app.frame_ui(ui);
        app.remember_geometry(ui.ctx());
    });
    output.textures_delta.clear();
    assert_eq!(app.window_geometry.size, Some([940.0, 680.0]));
    assert_eq!(app.window_geometry.position, Some([120.0, 100.0]));
    app.backend.shutdown();
}

#[test]
fn reopening_lyrics_during_native_exit_keeps_the_original_window_mode() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.lyrics.fullscreen = Some(false);
    let mut input = egui::RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .fullscreen = Some(true);
    let mut output = ctx.run_ui(input, |ui| {
        app.apply(Action::SetLyricsFullscreen(false), ui.ctx());
        app.apply(Action::SetLyricsFullscreen(true), ui.ctx());
    });
    output.textures_delta.clear();
    assert_eq!(app.lyrics.fullscreen, Some(false));
    assert_eq!(app.lyrics.fullscreen_restoring, None);
    app.backend.shutdown();
}

#[cfg(windows)]
#[test]
fn lyrics_fullscreen_clears_and_restores_windows_maximization() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    crate::theme::install(&ctx);
    let mut input = egui::RawInput::default();
    let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
    viewport.fullscreen = Some(false);
    viewport.maximized = Some(true);
    let mut output = ctx.run_ui(input, |ui| {
        app.apply(Action::SetLyricsFullscreen(true), ui.ctx());
        app.apply(Action::SetLyricsFullscreen(false), ui.ctx());
    });
    output.textures_delta.clear();
    assert_eq!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter(|command| {
                matches!(
                    command,
                    egui::ViewportCommand::Maximized(_) | egui::ViewportCommand::Fullscreen(_)
                )
            })
            .cloned()
            .collect::<Vec<_>>(),
        vec![
            egui::ViewportCommand::Maximized(false),
            egui::ViewportCommand::Fullscreen(true),
            egui::ViewportCommand::Fullscreen(false),
            egui::ViewportCommand::Maximized(true),
        ]
    );
    app.window_geometry.size = Some([900.0, 650.0]);
    // A native exit can report windowed before maximization catches up.
    // Do not save that intermediate size over the restored geometry.
    for maximized in [false, true] {
        let mut input = egui::RawInput::default();
        let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        viewport.fullscreen = Some(false);
        viewport.maximized = Some(maximized);
        viewport.inner_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 852.0),
        ));
        let mut output = ctx.run_ui(input, |ui| {
            app.frame_ui(ui);
            app.remember_geometry(ui.ctx());
        });
        output.textures_delta.clear();
        assert_eq!(app.lyrics.fullscreen_restoring.is_none(), maximized);
        // Maximized keeps the normal size behind it, to restore to.
        assert_eq!(app.window_geometry.size, Some([900.0, 650.0]));
        assert_eq!(app.window_geometry.maximized, maximized);
    }
    app.backend.shutdown();
}

#[cfg(feature = "demo")]
#[test]
fn escape_from_fullscreen_repositions_the_returning_lyrics_panel() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    crate::demo::apply_flags(&mut app, None, Some("lyrics"));
    app.lyrics.fullscreen = Some(false);
    let mut input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(760.0, 520.0),
        )),
        events: vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .fullscreen = Some(true);
    let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
    output.textures_delta.clear();
    assert_eq!(app.lyrics.fullscreen, None);
    assert_eq!(
        app.lyrics.line_shown, None,
        "the fullscreen line cannot stop the returning panel from positioning itself"
    );
    app.backend.shutdown();
}

#[test]
fn closing_lyrics_leaves_fullscreen() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(Default::default(), |ui| {
        app.apply(Action::SetLyricsFullscreen(true), ui.ctx());
        app.apply(Action::ToggleLyricsPanel, ui.ctx());
    });
    output.textures_delta.clear();
    assert!(!app.show_lyrics_panel);
    assert_eq!(app.lyrics.fullscreen, None);
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&egui::ViewportCommand::Fullscreen(false))
    );
}

#[test]
fn headless_apps_do_not_restore_another_fixtures_session() {
    let mut first = headless_app();
    first.resume_track = Some("spotify:track:another-tests-song".into());
    first.resume_context = Some("spotify:album:another-tests-album".into());
    first.shuffle_wanted = true;
    first.save_session();
    assert!(first.flush_files());

    let mut second = headless_app();
    assert_ne!(first.dirs.state, second.dirs.state);
    assert_eq!(second.resume_track, None);
    assert_eq!(second.resume_context, None);
    assert!(!second.shuffle_wanted);

    for app in [&mut first, &mut second] {
        app.backend.shutdown();
        std::fs::remove_dir_all(app.dirs.config.parent().unwrap()).ok();
    }
}

#[test]
fn downloads_are_optimistic_cancellable_and_ignore_late_completion() {
    use crate::downloads::{Event as DownloadEvent, Progress, Summary};
    let mut app = headless_app();
    app.backend.set_offline(true);
    app.downloads.available = true;
    app.apply(
        Action::Download(vec![PlayableItem::Track(song("spotify:track:download"))]),
        &egui::Context::default(),
    );
    let id = *app
        .downloads
        .active
        .keys()
        .next()
        .expect("visible immediately");
    assert_eq!(app.downloads.active[&id].stage, "queued");
    app.apply(Action::CancelDownload(id), &egui::Context::default());
    assert!(app.downloads.active[&id].cancelling);
    app.handle_download_event(DownloadEvent::Progress {
        id,
        progress: Progress::queued("Song".into()),
    });
    assert!(app.downloads.active[&id].cancelling);
    app.handle_download_event(DownloadEvent::Finished {
        id,
        result: Ok(Summary {
            cancelled: true,
            ..Default::default()
        }),
    });
    assert!(app.downloads.active.is_empty());
    let toasts = app.toasts.len();
    app.handle_download_event(DownloadEvent::Finished {
        id,
        result: Err("late error".into()),
    });
    assert_eq!(app.toasts.len(), toasts);
    let batch = app
        .downloads
        .enqueue(
            "Album".into(),
            crate::downloads::Target::Items(vec![]),
            crate::downloads::Preferences::default(),
        )
        .unwrap();
    app.downloads
        .progress(batch.id, Progress::queued("Last song".into()));
    app.handle_download_event(DownloadEvent::Finished {
        id: batch.id,
        result: Ok(Summary {
            downloaded: 3,
            ..Default::default()
        }),
    });
    assert_eq!(app.toasts.last().unwrap().message, "Downloaded 3 files");
    app.backend.shutdown();
}

/// A link from outside waits for the account and then opens its page;
/// a song's link opens the album the song is on.
#[test]
fn a_link_waits_for_the_account_and_then_opens_its_page() {
    use crate::api::models::{Album, Track};

    // #given a signed-out app handed a playlist link
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.actions
        .push(Action::OpenLink("spotify:playlist:pl1".into()));
    app.apply_actions(&ctx);

    // #then the window is asked for but the page waits
    assert_eq!(*app.page(), Page::Home);
    assert_eq!(app.pending_link.as_deref(), Some("spotify:playlist:pl1"));

    // #when the account arrives
    app.user = Some(User {
        id: "me".into(),
        ..User::default()
    });
    app.open_pending_link();

    // #then the playlist opens, once
    assert_eq!(*app.page(), Page::Playlist("pl1".into()));
    assert_eq!(app.pending_link, None);

    // #when a song whose album is known is linked
    app.track_cache.insert(
        "t1".into(),
        Track {
            id: Some("t1".into()),
            uri: "spotify:track:t1".into(),
            album: Some(Album {
                id: "al1".into(),
                ..Album::default()
            }),
            ..Track::default()
        },
    );
    app.actions
        .push(Action::OpenLink("spotify:track:t1".into()));
    app.apply_actions(&ctx);

    // #then its album's page opens
    assert_eq!(*app.page(), Page::Album("al1".into()));
    assert_eq!(app.pending_link, None);

    // #when a song still unknown is linked
    app.actions
        .push(Action::OpenLink("spotify:track:t2".into()));
    app.apply_actions(&ctx);

    // #then the link waits for Spotify's answer rather than guessing
    assert_eq!(*app.page(), Page::Album("al1".into()));
    assert_eq!(app.pending_link.as_deref(), Some("spotify:track:t2"));
    assert!(app.track_requests.contains("t2"));

    // #when Spotify has no such song
    app.handle_api(ApiResponse::Track {
        id: "t2".into(),
        result: Err(crate::api::client::ApiError::Status {
            status: 404,
            message: "not found".into(),
        }),
    });

    // #then the link is given up on and the user told
    assert_eq!(app.pending_link, None);
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message.contains("Cannot open"))
    );
}

/// A link to something the app has no page for is refused with a word,
/// not held forever.
#[test]
fn a_link_to_nothing_the_app_shows_says_so() {
    // #given
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.user = Some(User {
        id: "me".into(),
        ..User::default()
    });

    // #when
    app.actions
        .push(Action::OpenLink("spotify:station:track:t1".into()));
    app.apply_actions(&ctx);

    // #then
    assert_eq!(app.pending_link, None);
    assert_eq!(*app.page(), Page::Home);
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message.contains("cannot open"))
    );
}

#[test]
fn search_links_wait_for_sign_in_and_open_the_latest_query_once() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    for link in [
        "https://open.spotify.com/search/old",
        "https://open.spotify.com/search/artist%3ABj%C3%B6rk",
    ] {
        app.open_link(crate::link::parse(link).unwrap());
        app.apply_actions(&ctx);
    }
    assert_eq!(*app.page(), Page::Home);
    assert!(app.search.query.is_empty());
    assert!(app.pending_link.is_some());

    app.user = Some(User {
        id: "me".into(),
        ..User::default()
    });
    app.open_pending_link();
    app.apply_actions(&ctx);
    assert_eq!(*app.page(), Page::Search);
    assert_eq!(app.search.query, "artist:Björk");
    assert_eq!(app.search.committed, "artist:Björk");
    assert!(app.search.focus_requested);
    assert!(app.pending_link.is_none());
    assert!(app.now_playing().is_none());
    let serial = app.search.serial;
    app.open_pending_link();
    app.apply_actions(&ctx);
    assert_eq!(app.search.serial, serial);

    app.open_link(crate::link::parse("https://open.spotify.com/search").unwrap());
    app.apply_actions(&ctx);
    assert_eq!(*app.page(), Page::Search);
    assert!(app.search.query.is_empty());
    assert!(app.search.committed.is_empty());
    assert!(matches!(app.search.results, Loadable::NotLoaded));
}

#[test]
fn a_closing_main_window_never_takes_the_mini_players_size() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    app.actions.push(Action::ToggleWinampWindow);
    app.apply_actions(&ctx);
    assert!(app.switch_intent && app.settings.winamp_window);

    // Native close events may leave another UI frame to draw. It still
    // belongs to the main window, whose geometry eframe will save.
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| app.frame_ui(ui));
    output.textures_delta.clear();
    let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(
        !commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::InnerSize(_)
                | egui::ViewportCommand::MinInnerSize(_)
                | egui::ViewportCommand::MaxInnerSize(_)
                | egui::ViewportCommand::Maximized(_)
        )),
        "the retiring main window must keep its geometry: {commands:?}"
    );
}

/// Switching from Winamp back to the main window preserves the main
/// window's size and position across the closing mini-window frame,
/// and the mini player's position across the main window's.
#[test]
fn closing_winamp_frame_does_not_overwrite_main_window_geometry() {
    let mut app = headless_app();
    let main = fastframe_shell::window::Geometry {
        size: Some([1024.0, 768.0]),
        position: Some([100.0, 150.0]),
        maximized: false,
    };
    app.window_geometry = main;
    let frame = |app: &mut App, ctx: &egui::Context, rect: egui::Rect| {
        let mut raw_input = egui::RawInput::default();
        let viewport = raw_input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default();
        viewport.inner_rect = Some(rect);
        viewport.outer_rect = Some(rect);
        let mut output = ctx.run_ui(raw_input, |ui| {
            app.frame_ui(ui);
            app.remember_geometry(ui.ctx());
        });
        output.textures_delta.clear();
    };

    // Toggle from main window to Winamp window
    let ctx = egui::Context::default();
    app.actions.push(Action::ToggleWinampWindow);
    app.apply_actions(&ctx);
    assert!(app.settings.winamp_window);
    assert!(app.switch_intent);

    // The main window's closing frame is not the mini player's position.
    let big = egui::Rect::from_min_size(egui::pos2(100.0, 150.0), egui::vec2(1024.0, 768.0));
    frame(&mut app, &ctx, big);
    assert_eq!(app.winamp.geometry.position, None);

    // Attach the Winamp window, which follows its own position.
    let mini_ctx = egui::Context::default();
    app.attach(&mini_ctx);
    assert!(!app.switch_intent);
    let mini_rect = egui::Rect::from_min_size(egui::pos2(50.0, 50.0), egui::vec2(275.0, 116.0));
    frame(&mut app, &mini_ctx, mini_rect);
    assert_eq!(app.winamp.geometry.position, Some([50.0, 50.0]));
    assert_eq!(app.window_geometry, main);

    // Switch back: the closing mini frame arms switch_intent, which
    // keeps its tiny rectangle out of the main window's geometry.
    app.actions.push(Action::ToggleWinampWindow);
    frame(&mut app, &mini_ctx, mini_rect);
    assert!(!app.settings.winamp_window);
    assert!(app.switch_intent);
    assert_eq!(app.window_geometry, main);

    // The new main window opens from it (entrypoint's native_options),
    // so attaching sends no size or position after the fact.
    let main_ctx = egui::Context::default();
    let mut output = main_ctx.run_ui(Default::default(), |_ui| {
        app.attach(&main_ctx);
    });
    output.textures_delta.clear();
    let commands = &output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .expect("the root viewport")
        .commands;
    assert!(
        !commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::InnerSize(_) | egui::ViewportCommand::OuterPosition(_)
        )),
        "{commands:?}"
    );
    assert_eq!(app.window_geometry, main);
    app.backend.shutdown();
}

/// The system's word on reaching the internet (fastframe-power, on
/// macOS) goes to the backend once per change, and not at all where the
/// app does not follow it.
#[test]
fn the_internet_coming_and_going_reaches_the_backend_once_per_change() {
    use crate::power::{Conditions, Power};
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.power = Power::fixed(Conditions::default());
    app.follows_reachability = true;
    app.sync_power(&ctx);
    assert!(app.backend.take_network_statuses().is_empty(), "online");

    let offline = Conditions {
        online: false,
        ..Conditions::default()
    };
    app.power.set_conditions(offline);
    app.sync_power(&ctx);
    app.sync_power(&ctx);
    assert_eq!(app.backend.take_network_statuses(), [false]);
    app.power.set_conditions(Conditions::default());
    app.sync_power(&ctx);
    assert_eq!(app.backend.take_network_statuses(), [true]);

    app.follows_reachability = false;
    app.power.set_conditions(offline);
    app.sync_power(&ctx);
    assert!(app.backend.take_network_statuses().is_empty());
}

#[test]
fn network_error_sanitization_never_exposes_raw_url() {
    use crate::api::ApiError;
    use crate::i18n::Locale;
    use crate::ui::widgets;

    let raw_network_err = ApiError::Network(
        "error sending request for url (https://api.spotify.com/v1/playlists/xyz): dns error"
            .into(),
    );

    let page_err = friendly_page_error(Locale::English, &raw_network_err);
    assert_eq!(page_err, "Network connection error. Check your connection.");
    assert!(!page_err.contains("https://"));
    assert!(!page_err.contains("api.spotify.com"));
    assert!(!page_err.contains("dns error"));

    let api_err = friendly_api_error(Locale::English, &raw_network_err);
    assert_eq!(api_err, "Network connection error. Check your connection.");
    assert!(!api_err.contains("https://"));
    assert!(!api_err.contains("api.spotify.com"));

    let sanitized = widgets::sanitize_error_message(
        "error sending request for url (https://api.spotify.com/v1/me): connection closed",
        Locale::English,
    );
    assert_eq!(
        sanitized.as_ref(),
        "Network connection error. Check your connection."
    );

    let server_err = widgets::sanitize_error_message("500 Internal Server Error", Locale::English);
    assert_eq!(server_err.as_ref(), "500 Internal Server Error");
}
