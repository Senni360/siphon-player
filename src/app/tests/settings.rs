//! Settings, proxy, updates, themes, skins, the tray and the shell.

use super::*;

/// Toggling always-on-top pushes the matching level to the live Winamp
/// window, so the change takes effect without recreating the window.
#[test]
fn the_winamp_window_follows_the_on_top_toggle_live() {
    assert_eq!(
        winamp_on_top_level(true, true),
        Some(egui::WindowLevel::AlwaysOnTop)
    );
    assert_eq!(
        winamp_on_top_level(true, false),
        Some(egui::WindowLevel::Normal)
    );
}

/// The setting lives in the big window's Settings page. Toggling it there
/// must never force the big window on top, so no level command is sent.
#[test]
fn the_big_window_never_follows_the_on_top_toggle() {
    assert_eq!(winamp_on_top_level(false, true), None);
    assert_eq!(winamp_on_top_level(false, false), None);
}

/// The level set at window creation does not stick on X11, so opening the
/// Winamp window with always-on-top saved must schedule a re-assert.
#[test]
fn opening_the_winamp_window_on_top_schedules_a_reassert() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.settings.winamp_window = true;
    app.settings.winamp_on_top = true;
    app.attach(&ctx);
    assert_eq!(app.winamp_level_reassert, 3);
}

/// Opening the Winamp window without always-on-top re-asserts nothing.
#[test]
fn opening_the_winamp_window_without_on_top_schedules_no_reassert() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.settings.winamp_window = true;
    app.settings.winamp_on_top = false;
    app.attach(&ctx);
    assert_eq!(app.winamp_level_reassert, 0);
}

#[test]
fn unsupported_on_top_controls_keep_the_saved_preference_without_commands() {
    for saved in [false, true] {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.settings.winamp_window = true;
        app.settings.winamp_on_top = saved;
        app.window_level_supported = false;
        app.attach(&ctx);
        assert_eq!(app.winamp_level_reassert, 0);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.apply(Action::ToggleWinampOnTop, ui.ctx());
            app.push_winamp_level(ui.ctx());
        });
        output.textures_delta.clear();
        assert_eq!(app.settings.winamp_on_top, saved);
        assert!(!app.settings_dirty);
        assert!(
            !output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::WindowLevel(_)))
        );
        app.backend.shutdown();
    }
}

/// A pick reaches the registration at once and shows meanwhile; a pick
/// made while the system answers waits for that answer, so two changes
/// never race; the system's answer then is what the row shows.
#[test]
fn start_with_computer_picks_are_sent_one_at_a_time() {
    use crate::backend::AutostartRequest;
    use fastframe_autostart::{Start, State};
    let mut app = test_app("autostart-picks");
    let ctx = egui::Context::default();
    app.autostart = Some(State::Off);
    app.apply(Action::SetStartWithComputer(Some(Start::Hidden)), &ctx);
    assert_eq!(
        app.start_with_computer(),
        Some(Start::Hidden),
        "shown at once"
    );
    app.apply(Action::SetStartWithComputer(Some(Start::Window)), &ctx);
    assert_eq!(app.start_with_computer(), Some(Start::Window));
    assert_eq!(
        app.autostart_sent,
        [AutostartRequest::Set(Some(Start::Hidden))],
        "the second waits for the first"
    );
    app.on_autostart(
        AutostartRequest::Set(Some(Start::Hidden)),
        Ok(State::On(Start::Hidden)),
    );
    assert_eq!(
        app.start_with_computer(),
        Some(Start::Window),
        "the newer pick still shows"
    );
    assert_eq!(
        app.autostart_sent.last(),
        Some(&AutostartRequest::Set(Some(Start::Window)))
    );
    app.on_autostart(
        AutostartRequest::Set(Some(Start::Window)),
        Ok(State::On(Start::Window)),
    );
    assert_eq!(app.autostart_wanted, None);
    assert_eq!(app.start_with_computer(), Some(Start::Window));
    assert_eq!(app.autostart_sent.len(), 2);
    // Opening Settings reads the system again, for changes made there.
    app.refresh_autostart();
    assert_eq!(app.autostart_sent.last(), Some(&AutostartRequest::Read));
    app.on_autostart(AutostartRequest::Read, Ok(State::Off));
    assert_eq!(app.start_with_computer(), None);
    app.backend.shutdown();
}

/// A refusal (the Flatpak portal, a missing agent) puts back what the
/// system has and says so.
#[test]
fn a_failed_start_with_computer_shows_the_systems_state_again() {
    use crate::backend::AutostartRequest;
    use fastframe_autostart::{Start, State};
    let mut app = test_app("autostart-failure");
    let ctx = egui::Context::default();
    app.autostart = Some(State::Off);
    app.apply(Action::SetStartWithComputer(Some(Start::Window)), &ctx);
    app.on_autostart(
        AutostartRequest::Set(Some(Start::Window)),
        Err("not allowed".into()),
    );
    assert_eq!(app.start_with_computer(), None);
    assert_eq!(app.autostart_sent.last(), Some(&AutostartRequest::Read));
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message.contains("starts with your computer"))
    );
    app.backend.shutdown();
}

/// No tray, or closing set to quit: a start in the tray opens the window.
#[test]
fn a_hidden_start_without_a_way_back_opens_the_window() {
    use fastframe_shell::Resident;
    let mut app = test_app("hidden-start-no-tray");
    assert!(app.tray.is_none());
    assert!(!Resident::start_hidden(&mut app));
    assert!(!app.window_hidden);
    app.backend.shutdown();
}

/// A tray no panel shows yet may only be early at login; with none by
/// the deadline the window opens, since nothing could bring it back.
#[test]
fn a_hidden_start_waits_for_a_panel_then_shows_the_window() {
    let mut app = test_app("hidden-start-tray-wait");
    let started = Instant::now();
    app.tray_wait = Some(started + TRAY_WAIT);
    app.check_tray_wait(started + Duration::from_secs(5), false);
    assert!(!app.wants_show, "still early");
    app.check_tray_wait(started + TRAY_WAIT, false);
    assert!(app.wants_show, "no panel came");
    assert_eq!(app.tray_wait, None);

    app.wants_show = false;
    app.tray_wait = Some(started + TRAY_WAIT);
    app.check_tray_wait(started + Duration::from_secs(5), true);
    assert_eq!(app.tray_wait, None, "a panel shows the item");
    app.check_tray_wait(started + TRAY_WAIT, false);
    assert!(!app.wants_show);
    app.backend.shutdown();
}

/// With Random on, each switch to the mini player shows a skin other
/// than the last one, and choosing a skin turns Random off.
#[test]
fn a_random_skin_changes_each_time_the_mini_player_opens() {
    let ctx = egui::Context::default();
    let mut app = test_app("random-skin");
    let skins = app.dirs.skins_dir();
    std::fs::create_dir_all(&skins).unwrap();
    for name in ["A.wsz", "B.wsz"] {
        std::fs::write(skins.join(name), b"skin").unwrap();
    }
    app.apply(Action::SetRandomSkin(true), &ctx);
    for _ in 0..6 {
        let before = app.settings.skin.clone();
        app.settings.winamp_window = false;
        app.switch_intent = false;
        app.apply(Action::ToggleWinampWindow, &ctx);
        assert!(app.settings.winamp_window);
        assert_ne!(app.settings.skin, before, "never the same twice in a row");
    }
    app.apply(Action::SetSkin(Some("B.wsz".into())), &ctx);
    assert!(!app.settings.random_skin);
    app.settings.winamp_window = false;
    app.apply(Action::ToggleWinampWindow, &ctx);
    assert_eq!(
        app.settings.skin.as_deref(),
        Some("B.wsz"),
        "a chosen skin stays"
    );
}

/// A change of colours keeps the old ones until the window's picture of
/// them arrives, or a short wait passes without one, then applies.
#[test]
fn a_colour_change_waits_for_the_picture_of_the_old_colours() {
    let ctx = egui::Context::default();
    let mut app = test_app("theme-reveal");
    app.reveal_theme_changes = true;
    let frame = |app: &mut App, time: f64| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                ..Default::default()
            },
            |ui| app.apply_theme(ui.ctx()),
        );
        output.textures_delta.clear();
        output
    };
    ctx.set_theme(egui::ThemePreference::Dark);
    frame(&mut app, 0.0);
    assert_eq!(app.palette, Palette::dark(), "the first colours at once");

    ctx.set_theme(egui::ThemePreference::Light);
    let output = frame(&mut app, 0.1);
    assert_eq!(app.palette, Palette::dark(), "held for the picture");
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::Screenshot(_)))
    );
    frame(&mut app, 0.2);
    assert_eq!(app.palette, Palette::dark());
    frame(&mut app, 0.5);
    assert_eq!(app.palette, Palette::light(), "no picture came: apply");
}

#[test]
fn custom_theme_cache_preserves_first_frame_and_settings_after_file_removal_or_corruption() {
    let mut app = test_app("custom-theme-restart");
    app.backend.shutdown();
    let ctx = egui::Context::default();
    let directory = app.dirs.config.join("themes");
    let file = directory.join("local.json");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        &file,
        br##"{"base":"light","colors":{"accent":"#8c3fa5"}}"##,
    )
    .unwrap();
    app.settings.theme = ThemeChoice::Dark;
    app.settings.audio_cache_mb = 777;
    app.settings.custom_theme = Some("local.json".into());
    assert!(
        !app.custom_themes.loading(),
        "construction never starts theme discovery"
    );
    app.load_custom_themes(&Waker::default());
    wait_for_custom_themes(&mut app, &ctx);
    app.apply_theme(&ctx);
    let mut expected = Palette::light();
    expected.accent = egui::Color32::from_rgb(140, 63, 165);
    assert_eq!(app.palette, expected);
    app.save_settings();
    app.flush_files();
    let accepted = Settings::load(&app.dirs.settings_file());
    assert!(accepted.custom_theme_cache.is_some());

    for contents in [
        None,
        Some("{broken"),
        Some(r##"{"colors":{"accent":"#bad"}}"##),
    ] {
        if let Some(contents) = contents {
            std::fs::write(&file, contents).unwrap();
        } else {
            std::fs::remove_file(&file).unwrap();
        }
        let mut restored = App::new(
            &Waker::default(),
            app.dirs.clone(),
            Settings::load(&app.dirs.settings_file()),
            AppOptions {
                media_controls: false,
                restore_sign_in: false,
                tray: false,
                autostart: false,
            },
        );
        restored.backend.shutdown();
        assert_eq!(
            restored.palette, expected,
            "even the first window clear uses the accepted palette"
        );
        let ctx = egui::Context::default();
        restored.attach(&ctx);
        restored.apply_theme(&ctx);
        assert_eq!(ctx.theme(), egui::Theme::Light);
        assert_eq!(restored.palette, expected);
        restored.load_custom_themes(&Waker::default());
        wait_for_custom_themes(&mut restored, &ctx);
        restored.apply_theme(&ctx);
        assert_eq!(restored.palette, expected);
        assert!(
            theme::catalog_detail(
                &restored.custom_themes,
                crate::i18n::Locale::English,
                Some("local.json")
            )
            .contains("last usable")
        );
        restored.save_settings();
        restored.flush_files();
        assert_eq!(Settings::load(&restored.dirs.settings_file()), accepted);
    }
    std::fs::remove_dir_all(app.dirs.config.parent().unwrap()).unwrap();
}

#[test]
fn a_chosen_language_applies_at_once_and_survives_a_restart() {
    use crate::i18n::Locale;
    use crate::settings::LanguageChoice;
    let mut app = test_app("language-choice");
    app.backend.shutdown();
    let ctx = egui::Context::default();
    assert_eq!(app.locale, Locale::English);
    let choice = LanguageChoice::Locale(Locale::PortugueseBrazil);
    app.apply(Action::SetLanguage(choice), &ctx);
    assert_eq!(app.locale, Locale::PortugueseBrazil);
    assert!(app.settings_dirty);
    app.save_settings();
    app.flush_files();
    let saved = Settings::load(&app.dirs.settings_file());
    assert_eq!(saved.language, choice);
    let mut restarted = App::new(
        &Waker::default(),
        app.dirs.clone(),
        saved,
        AppOptions {
            media_controls: false,
            restore_sign_in: false,
            tray: false,
            autostart: false,
        },
    );
    restarted.backend.shutdown();
    assert_eq!(restarted.locale, Locale::PortugueseBrazil);
    std::fs::remove_dir_all(app.dirs.config.parent().unwrap()).unwrap();
}

/// What a scan reports when Omarchy is (or is not) followed.
fn show_system_theme(
    app: &mut App,
    ctx: &egui::Context,
    theme: Option<theme::CustomTheme>,
    follows: bool,
) {
    app.custom_themes = theme::Catalog::preview(theme.into_iter().collect(), follows);
    app.adopt_custom_themes(ctx);
}

/// The Tray icon setting picks the tray's rendition on Linux and
/// Windows, Colour being today's icon; the macOS menu bar keeps its
/// template image whatever the file says (#128).
#[test]
fn the_tray_icon_setting_picks_the_rendition_except_on_macos() {
    use crate::settings::TrayIcon;
    use fastframe_tray::IconColour;
    let renditions = [TrayIcon::Colour, TrayIcon::White, TrayIcon::Black].map(tray_icon_colour);
    if cfg!(target_os = "macos") {
        assert_eq!(renditions, [IconColour::Original; 3]);
    } else {
        assert_eq!(
            renditions,
            [IconColour::Original, IconColour::White, IconColour::Black]
        );
    }
}

/// Closing hides to the tray only when the tray can take the app, and
/// never overrides a quit or a switch between windows. The decision runs
/// in the logic pass, so it also holds for a minimised window, whose
/// drawing eframe skips.
#[test]
fn a_close_request_hides_to_the_tray_from_the_logic_pass() {
    use fastframe_shell::{Closed, Resident};
    let mut app = headless_app();
    app.note_close_request(true, false);
    assert_eq!(app.closed(), Closed::Quit, "no tray to hide to");
    app.note_close_request(false, true);
    assert_eq!(app.closed(), Closed::Quit, "nothing asked to close");
    app.note_close_request(true, true);
    assert_eq!(app.closed(), Closed::Hide);

    let mut app = headless_app();
    app.quit_requested = true;
    app.note_close_request(true, true);
    assert_eq!(app.closed(), Closed::Quit, "Quit from the tray wins");
}

/// In the tray the app sleeps as long as nothing is due: until the next
/// progress update while music plays, and a short tick while a play is
#[test]
fn the_tray_sleeps_until_something_is_due() {
    use fastframe_shell::Headless;
    let mut app = headless_app();
    assert_eq!(app.headless_wait(), Headless::WaitFor(HEADLESS_SLEEP));

    app.local.track = Some(crate::player::LocalTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    app.local.playback = Playback::Playing;
    assert_eq!(
        app.headless_wait(),
        Headless::WaitFor(Duration::from_millis(250))
    );
}

/// Quit wins over everything, a switch between the main window and the
/// mini player reopens at once, and closing to the tray runs headless
/// until Show or Quit.
#[test]
fn the_shell_learns_what_a_closed_window_means() {
    use fastframe_shell::{Closed, Headless, Resident};
    let mut app = headless_app();
    let ctx = egui::Context::default();
    assert_eq!(app.closed(), Closed::Quit);
    app.hide_intent = true;
    assert_eq!(app.closed(), Closed::Hide);
    app.switch_intent = true;
    assert_eq!(app.closed(), Closed::Reopen);
    app.quit_requested = true;
    assert_eq!(app.closed(), Closed::Quit);
    app.quit_requested = false;
    Resident::window_gone(&mut app);
    assert!(app.window_hidden && !app.hide_intent);
    assert_eq!(
        app.headless_frame(&ctx),
        Headless::WaitFor(HEADLESS_SLEEP),
        "nothing due: a long sleep that a wake cuts short"
    );
    app.wants_show = true;
    assert_eq!(app.headless_frame(&ctx), Headless::Show);
    app.quit_requested = true;
    assert_eq!(app.headless_frame(&ctx), Headless::Quit);
}

fn wait_for_custom_themes(app: &mut App, ctx: &egui::Context) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while app.custom_themes.loading() {
        app.poll_custom_themes(ctx);
        assert!(Instant::now() < deadline, "theme worker did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn following_omarchy_is_automatic_live_and_never_overrides_an_explicit_choice() {
    let mut app = test_app("system-omarchy");
    app.backend.shutdown();
    let ctx = egui::Context::default();
    app.settings = Settings::default();
    app.window_hidden = true;
    app.resume_track = Some("spotify:track:playing".into());
    app.resume_position_ms = 123_000;
    let theme = theme::CustomTheme {
        filename: "omarchy.json".into(),
        palette: Palette::light(),
    };
    show_system_theme(&mut app, &ctx, Some(theme.clone()), true);
    app.apply_theme(&ctx);
    assert_eq!(app.palette, theme.palette);
    assert_eq!(app.settings.theme, ThemeChoice::System);
    assert!(app.settings.custom_theme.is_none());
    app.save_settings();
    app.flush_files();
    let saved = Settings::load(&app.dirs.settings_file());
    assert_eq!(saved.fixed_palette(), Some(theme.palette));

    show_system_theme(&mut app, &ctx, None, true);
    app.apply_theme(&ctx);
    assert_eq!(
        app.palette, theme.palette,
        "missing colours retain the last palette"
    );
    for (choice, expected) in [
        (ThemeChoice::Dark, Palette::dark()),
        (ThemeChoice::Light, Palette::light()),
    ] {
        app.apply(Action::SetTheme(choice), &ctx);
        let mut updated = theme.clone();
        updated.palette.accent = egui::Color32::RED;
        show_system_theme(&mut app, &ctx, Some(updated), true);
        app.apply_theme(&ctx);
        assert_eq!(app.palette, expected);
    }
    app.apply(Action::SetTheme(ThemeChoice::System), &ctx);
    assert_eq!(app.palette.accent, egui::Color32::RED);
    let custom = theme::CustomTheme {
        filename: "mine.json".into(),
        palette: Palette::dark(),
    };
    app.custom_themes = theme::Catalog::preview(vec![custom.clone()], false);
    app.apply(Action::SetCustomTheme(custom.filename.clone()), &ctx);
    show_system_theme(&mut app, &ctx, Some(theme), true);
    app.apply_theme(&ctx);
    assert_eq!(app.palette, custom.palette);
    app.apply(Action::SetTheme(ThemeChoice::System), &ctx);
    show_system_theme(&mut app, &ctx, None, false);
    assert!(app.settings.system_theme_cache.is_none());
    assert_eq!(app.theme_preference(), egui::ThemePreference::System);
    assert!(app.window_hidden);
    assert_eq!(app.resume_track.as_deref(), Some("spotify:track:playing"));
    assert_eq!(app.resume_position_ms, 123_000);
    std::fs::remove_dir_all(app.dirs.config.parent().unwrap()).unwrap();
}

/// Follow system shows the chosen light palette in light mode and the
/// dark one in dark mode, switching live as the system does; a palette
/// of the other base is refused, and Omarchy still wins (#619).
#[test]
fn follow_system_switches_between_the_chosen_light_and_dark_palettes() {
    let mut app = headless_app();
    app.reveal_theme_changes = false;
    let ctx = egui::Context::default();
    app.settings.theme = ThemeChoice::System;
    let named = |filename: &str, mut palette: Palette, accent| {
        palette.accent = accent;
        theme::CustomTheme {
            filename: filename.into(),
            palette,
        }
    };
    let latte = named("Latte.json", Palette::light(), egui::Color32::RED);
    let mocha = named("Mocha.json", Palette::dark(), egui::Color32::BLUE);
    app.custom_themes = theme::Catalog::preview(vec![latte.clone(), mocha.clone()], false);
    let light = fastframe_theme::Base::Light;
    let dark = fastframe_theme::Base::Dark;
    app.apply(Action::SetPairTheme(light, Some("Mocha.json".into())), &ctx);
    app.apply(Action::SetPairTheme(dark, Some("Latte.json".into())), &ctx);
    app.apply(
        Action::SetPairTheme(dark, Some("missing.json".into())),
        &ctx,
    );
    assert!(
        app.settings.theme_pair.is_default(),
        "each slot takes its own base"
    );
    app.apply(Action::SetPairTheme(light, Some("Latte.json".into())), &ctx);
    app.apply(Action::SetPairTheme(dark, Some("Mocha.json".into())), &ctx);
    assert!(app.settings_dirty);
    assert_eq!(app.theme_preference(), egui::ThemePreference::System);

    let system = |app: &mut App, theme| {
        ctx.options_mut(|options| options.fallback_theme = theme);
        app.apply_theme(&ctx);
    };
    system(&mut app, egui::Theme::Light);
    assert_eq!(ctx.theme(), egui::Theme::Light);
    assert_eq!(app.palette, latte.palette);
    system(&mut app, egui::Theme::Dark);
    assert_eq!(ctx.theme(), egui::Theme::Dark);
    assert_eq!(app.palette, mocha.palette);

    // Siphon's own Light for light mode again.
    app.apply(Action::SetPairTheme(light, None), &ctx);
    system(&mut app, egui::Theme::Light);
    assert_eq!(app.palette, Palette::light());
    assert_eq!(app.settings.theme_pair.filename(dark), Some("Mocha.json"));

    // The dark palette's file disappears: its last colours stay.
    app.custom_themes = theme::Catalog::preview(Vec::new(), false);
    app.adopt_custom_themes(&ctx);
    system(&mut app, egui::Theme::Dark);
    assert_eq!(app.palette, mocha.palette);

    // One palette for everything still overrides the pair.
    app.custom_themes = theme::Catalog::preview(vec![latte.clone()], false);
    app.apply(Action::SetCustomTheme("Latte.json".into()), &ctx);
    system(&mut app, egui::Theme::Dark);
    assert_eq!(app.palette, latte.palette);
    app.apply(Action::SetTheme(ThemeChoice::System), &ctx);
    system(&mut app, egui::Theme::Dark);
    assert_eq!(app.palette, mocha.palette, "the pair comes back");

    // Following Omarchy shows its palette, as before.
    let omarchy = named("omarchy.json", Palette::light(), egui::Color32::GREEN);
    show_system_theme(&mut app, &ctx, Some(omarchy.clone()), true);
    app.apply_theme(&ctx);
    assert_eq!(app.palette, omarchy.palette);
}

#[test]
fn custom_theme_reload_updates_the_selected_palette_without_showing_the_window() {
    let mut app = test_app("custom-theme-reload");
    app.backend.shutdown();
    let ctx = egui::Context::default();
    let directory = app.dirs.config.join("themes");
    let file = directory.join("omarchy.json");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(&file, br#"{"base":"dark"}"#).unwrap();
    app.settings.custom_theme = Some("omarchy.json".into());
    app.load_custom_themes(&Waker::default());
    wait_for_custom_themes(&mut app, &ctx);
    app.apply_theme(&ctx);
    assert_eq!(app.palette, Palette::dark());

    app.window_hidden = true;
    app.settings.volume = 37;
    app.resume_track = Some("spotify:track:playing".into());
    app.resume_position_ms = 123_000;
    let queue: std::sync::Arc<std::sync::Mutex<Vec<ControlCommand>>> = Default::default();
    app.control_commands = Some(queue.clone());
    for (contents, expected) in [
        (r#"{"base":"light"}"#, Palette::light()),
        ("broken", Palette::light()),
        (r#"{"base":"dark"}"#, Palette::dark()),
    ] {
        std::fs::write(&file, contents).unwrap();
        queue.lock().unwrap().push(ControlCommand::ReloadThemes);
        app.handle_control_commands();
        assert!(matches!(app.actions.as_slice(), [Action::ReloadThemes]));
        let action = app.actions.pop().unwrap();
        app.apply(action, &ctx);
        wait_for_custom_themes(&mut app, &ctx);
        app.apply_theme(&ctx);
        assert_eq!(app.palette, expected);
        assert!(app.window_hidden);
        assert_eq!(app.settings.volume, 37);
        assert_eq!(app.resume_track.as_deref(), Some("spotify:track:playing"));
        assert_eq!(app.resume_position_ms, 123_000);
        assert_eq!(app.settings.custom_theme.as_deref(), Some("omarchy.json"));
    }

    app.apply(Action::SetTheme(ThemeChoice::Light), &ctx);
    app.apply(Action::ReloadThemes, &ctx);
    wait_for_custom_themes(&mut app, &ctx);
    app.apply_theme(&ctx);
    assert_eq!(
        app.palette,
        Palette::light(),
        "a hook never selects a custom theme"
    );
    assert!(app.settings.custom_theme.is_none());
    std::fs::remove_dir_all(app.dirs.config.parent().unwrap()).unwrap();
}

#[test]
fn custom_theme_worker_does_not_block_selection_or_restore_a_stale_choice() {
    let mut app = test_app("custom-theme-worker");
    app.backend.shutdown();
    let ctx = egui::Context::default();
    let directory = app.dirs.config.join("themes");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("old.json"), br#"{"base":"dark"}"#).unwrap();
    app.settings.custom_theme = Some("old.json".into());
    app.load_custom_themes(&Waker::default());
    app.apply(Action::SetTheme(ThemeChoice::Light), &ctx);
    assert_eq!(app.palette, Palette::light());
    assert!(app.custom_themes.loading());
    wait_for_custom_themes(&mut app, &ctx);
    app.apply_theme(&ctx);
    assert_eq!(app.palette, Palette::light());
    assert!(app.custom_themes.find("old.json").is_some());
    assert!(app.settings.custom_theme.is_none());
    assert!(app.settings.custom_theme_cache.is_none());
    std::fs::remove_dir_all(app.dirs.config.parent().unwrap()).unwrap();
}

#[test]
fn custom_theme_changes_egui_base_and_colors_together_and_builtin_choices_remain_available() {
    let mut app = test_app("custom-theme");
    let ctx = egui::Context::default();
    app.settings.theme = ThemeChoice::System;
    let mut palette = Palette::light();
    palette.accent = egui::Color32::RED;
    app.custom_themes = theme::Catalog::preview(
        vec![theme::CustomTheme {
            filename: "local.json".into(),
            palette,
        }],
        false,
    );
    app.apply(Action::SetCustomTheme("local.json".into()), &ctx);
    assert_eq!(app.palette, palette);
    assert_eq!(
        app.settings.theme,
        ThemeChoice::System,
        "custom selection preserves the built-in choice"
    );
    assert_eq!(ctx.theme(), egui::Theme::Light);
    assert!(!ctx.global_style().visuals.dark_mode);
    assert_eq!(ctx.global_style().visuals.panel_fill, palette.panel);
    let accepted = app.settings.clone();
    app.apply(Action::SetCustomTheme("missing.json".into()), &ctx);
    assert_eq!(
        app.settings, accepted,
        "an unavailable selection cannot erase usable settings"
    );
    app.apply(Action::SettingsChanged, &ctx);
    assert_eq!(
        ctx.theme(),
        egui::Theme::Light,
        "unrelated settings must keep the custom base"
    );
    for choice in ThemeChoice::ALL {
        app.apply(Action::SetTheme(choice), &ctx);
        assert_eq!(app.settings.theme, choice);
        assert!(app.settings.custom_theme.is_none());
        assert!(app.settings.custom_theme_cache.is_none());
        if choice != ThemeChoice::System {
            assert_eq!(app.palette.dark, choice == ThemeChoice::Dark);
        }
    }
}

/// Changes the conditions as the power reader would.
fn change_power(app: &App, change: impl FnOnce(&mut crate::power::Conditions)) {
    let mut conditions = app.power.conditions();
    change(&mut conditions);
    app.power.set_conditions(conditions);
}

/// On a metered connection the media controls go without the large
/// cover rather than download one for every song.
#[test]
fn a_metered_connection_downloads_no_cover_for_the_controls() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    let url = "https://i.scdn.co/image/metered";
    change_power(&app, |conditions| conditions.metered = true);
    assert_eq!(app.media_art_file(&ctx, url), None);
    assert!(
        app.backend.art().prefetch(&ctx, url),
        "nothing should have asked for it before"
    );
}

/// The daily update check waits for a connection that is not metered,
/// and, where the app follows the system's word on it, for the internet.
/// Where it does not (Windows), a "no internet" hint holds nothing back.
#[test]
fn a_metered_connection_puts_off_the_update_check() {
    for (metered, online, follows, checked, why) in [
        (false, true, true, true, "not checked on a free network"),
        (true, true, false, false, "checked on a metered network"),
        (false, false, true, false, "checked without internet"),
        (
            false,
            false,
            false,
            true,
            "held by a hint it does not follow",
        ),
    ] {
        let mut app = headless_app();
        app.settings.check_for_updates = true;
        app.updates.last_check = None;
        app.follows_reachability = follows;
        change_power(&app, |conditions| {
            conditions.metered = metered;
            conditions.online = online;
        });
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.background_frame(ui.ctx());
        });
        output.textures_delta.clear();
        assert_eq!(app.updates.last_check.is_some(), checked, "{why}");
    }
}

/// An automatic download put off on a metered connection starts once the
/// connection is not, rather than at the next daily check, and not while
/// the connection is down: a download that fails would stop the next
/// automatic one.
#[test]
fn an_update_held_on_a_metered_connection_downloads_when_it_is_not() {
    use crate::updates::{DownloadState, Installation, Kind};
    let mut app = headless_app();
    app.settings.download_updates_automatically = true;
    app.settings.check_for_updates = false;
    // Where the app follows the system's word on reaching the internet.
    app.follows_reachability = true;
    app.updates.release = Some(crate::updates::Release {
        version: "9.9.9".into(),
        url: "https://example.invalid/release".into(),
    });
    change_power(&app, |conditions| conditions.metered = true);
    app.handle_backend_events(vec![Event::UpdateSupport(Ok(Installation {
        executable: "/test/spotifast".into(),
        kind: Kind::Portable,
    }))]);
    let ctx = egui::Context::default();
    let pass = |app: &mut App| {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.background_frame(ui.ctx());
        });
        output.textures_delta.clear();
    };
    pass(&mut app);
    assert!(
        matches!(app.updates.download, DownloadState::Idle),
        "downloaded on a metered network"
    );

    // A metered connection that drops reads as neither metered nor
    // online: still nothing to download over.
    change_power(&app, |conditions| {
        conditions.metered = false;
        conditions.online = false;
    });
    pass(&mut app);
    assert!(
        matches!(app.updates.download, DownloadState::Idle),
        "downloaded without internet"
    );

    change_power(&app, |conditions| conditions.online = true);
    pass(&mut app);
    assert!(matches!(
        app.updates.download,
        DownloadState::Downloading { .. }
    ));
}

/// A step held while automatic downloads are off waits for them to be
/// turned back on, rather than being dropped when the network comes back.
#[test]
fn a_held_update_waits_for_automatic_downloads_to_be_turned_on() {
    use crate::updates::{DownloadState, Installation, Kind};
    let mut app = headless_app();
    app.settings.download_updates_automatically = true;
    app.settings.check_for_updates = false;
    app.updates.release = Some(crate::updates::Release {
        version: "9.9.9".into(),
        url: "https://example.invalid/release".into(),
    });
    change_power(&app, |conditions| conditions.metered = true);
    app.handle_backend_events(vec![Event::UpdateSupport(Ok(Installation {
        executable: "/test/spotifast".into(),
        kind: Kind::Portable,
    }))]);
    let ctx = egui::Context::default();
    let pass = |app: &mut App| {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.background_frame(ui.ctx());
        });
        output.textures_delta.clear();
    };
    pass(&mut app);
    assert!(app.updates.held.is_some());

    app.settings.download_updates_automatically = false;
    change_power(&app, |conditions| conditions.metered = false);
    pass(&mut app);
    assert!(matches!(app.updates.download, DownloadState::Idle));
    assert!(app.updates.held.is_some(), "dropped while turned off");

    app.settings.download_updates_automatically = true;
    pass(&mut app);
    assert!(matches!(
        app.updates.download,
        DownloadState::Downloading { .. }
    ));
}

/// Emptying the artwork cache has to let the cover come back. The files
/// are gone, so what the loader remembers of them goes too: an entry
/// left behind answers the next request with a file that is no longer
/// there, and the playing song stays coverless until the track changes.
#[test]
fn clearing_the_artwork_cache_lets_the_cover_come_back() {
    // #given artwork that has already been asked for
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.attach(&ctx);
    let url = "https://i.scdn.co/image/abc";
    assert!(app.backend.art().prefetch(&ctx, url), "the first request");

    // #when the artwork cache is emptied
    app.actions.push(Action::ClearArtCache);
    app.apply_actions(&ctx);
    app.handle_backend_events(vec![Event::ArtCacheCleared(Ok(0))]);
    app.forget_cleared_images(&ctx);
    assert!(!app.forget_images, "the images are forgotten once");

    // #then the next request downloads it again
    assert!(
        app.backend.art().prefetch(&ctx, url),
        "the loader still remembers artwork that has been deleted"
    );
}

/// The cache is emptied away from the interface, which shows the
/// backend's answer: how much went, or why it could not.
#[test]
fn clearing_the_artwork_cache_reports_what_the_backend_freed() {
    let mut app = headless_app();
    let ctx = egui::Context::default();
    app.actions.push(Action::ClearArtCache);
    app.apply_actions(&ctx);
    assert_eq!(app.backend.take_art_cache_clears(), 1);
    assert!(
        !app.toasts
            .iter()
            .any(|toast| toast.message.contains("artwork")),
        "nothing is reported before the backend answers"
    );
    app.handle_backend_events(vec![Event::ArtCacheCleared(Ok(3 * 1_048_576))]);
    assert_eq!(
        app.toasts.last().map(|toast| toast.message.as_str()),
        Some("Cleared 3.0 MB of artwork")
    );
    assert!(app.forget_images);
    app.handle_backend_events(vec![Event::ArtCacheCleared(Err("access denied".into()))]);
    assert_eq!(
        app.toasts.last().map(|toast| toast.message.as_str()),
        Some("Couldn't clear artwork: access denied")
    );
    app.backend.shutdown();
}

/// Settings takes Siphon out of the Dock only while its menu-bar
/// item is there to bring a closed window back (#837).
#[test]
fn the_dock_icon_goes_only_while_the_menu_bar_item_stays() {
    assert!(super::super::shows_in_dock(true, true));
    assert!(!super::super::shows_in_dock(false, true));
    assert!(
        super::super::shows_in_dock(false, false),
        "no way back without it"
    );
    assert!(super::super::shows_in_dock(true, false));
}

/// Dock menu picks wait in their own queue, which the application reads
/// with or without a window, and never in the menu bar's, which only a
/// window reads. A pick in the tray would otherwise wait for a window.
#[cfg(target_os = "macos")]
#[test]
fn dock_menu_picks_become_playback_actions_without_a_window() {
    use crate::mac_menu::{self, MenuCommand};
    let mut app = headless_app();
    let _ = mac_menu::drain_dock_commands();
    mac_menu::push_dock_command(MenuCommand::PlayPause);
    mac_menu::push_dock_command(MenuCommand::Next);
    mac_menu::push_dock_command(MenuCommand::Previous);
    assert!(mac_menu::drain_commands().is_empty());
    app.actions.clear();
    app.handle_dock_menu();
    assert!(matches!(
        app.actions.as_slice(),
        [Action::TogglePlay, Action::Next, Action::Previous]
    ));
    assert!(mac_menu::drain_dock_commands().is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn notch_commands_become_playback_actions_without_a_window() {
    use crate::notch::{self, NotchCommand};
    let mut app = headless_app();
    let _ = notch::drain_commands();
    notch::push_command(NotchCommand::PlayPause);
    notch::push_command(NotchCommand::Next);
    notch::push_command(NotchCommand::Seek(45_000));
    app.actions.clear();
    app.handle_notch_commands();
    assert!(matches!(
        app.actions.as_slice(),
        [Action::TogglePlay, Action::Next, Action::Seek(45_000)]
    ));
    assert!(notch::drain_commands().is_empty());
}

#[test]
fn update_checks_leave_the_popup_closed_until_requested() {
    for manual in [false, true] {
        let mut app = headless_app();
        app.handle_backend_events(vec![Event::UpdateChecked {
            manual,
            result: Ok(Some(crate::updates::Release {
                version: "1.2.3".into(),
                url: "https://github.com/crmne/spotifast/releases/tag/v1.2.3".into(),
            })),
        }]);
        let ctx = egui::Context::default();
        app.apply_actions(&ctx);
        assert!(app.updates.release.is_some());
        assert!(!app.updates.show);
        app.apply(Action::ShowUpdate, &ctx);
        assert!(app.updates.show);
    }
}

#[test]
fn a_manual_update_check_reports_its_result() {
    let mut app = headless_app();
    app.updates.release = Some(crate::updates::Release {
        version: "1.2.3".into(),
        url: "https://github.com/crmne/spotifast/releases/tag/v1.2.3".into(),
    });
    app.updates.checking = true;
    app.handle_backend_events(vec![Event::UpdateChecked {
        manual: true,
        result: Ok(None),
    }]);

    assert!(!app.updates.checking);
    assert_eq!(app.updates.release, None);
    assert_eq!(
        app.toasts.last().map(|toast| toast.message.as_str()),
        Some("Encore is up to date")
    );

    app.toasts.clear();
    app.updates.checking = true;
    app.handle_backend_events(vec![Event::UpdateChecked {
        manual: true,
        result: Err("GitHub is unavailable".into()),
    }]);

    assert!(!app.updates.checking);
    assert_eq!(
        app.toasts.last().map(|toast| toast.message.as_str()),
        Some("Couldn't check for updates: GitHub is unavailable")
    );
    assert_eq!(
        app.toasts.last().map(|toast| &toast.kind),
        Some(&ToastKind::Error)
    );
}

#[test]
fn the_daily_update_check_only_announces_a_new_release() {
    let mut app = headless_app();
    app.updates.checking = true;
    app.handle_backend_events(vec![Event::UpdateChecked {
        manual: false,
        result: Ok(None),
    }]);
    assert!(
        app.toasts.is_empty(),
        "the current release needs no daily toast"
    );

    app.updates.checking = true;
    app.handle_backend_events(vec![Event::UpdateChecked {
        manual: false,
        result: Ok(Some(crate::updates::Release {
            version: "1.2.3".into(),
            url: "https://github.com/crmne/spotifast/releases/tag/v1.2.3".into(),
        })),
    }]);

    assert_eq!(
        app.updates
            .release
            .as_ref()
            .map(|release| release.version.as_str()),
        Some("1.2.3")
    );
    assert_eq!(
        app.toasts.last().map(|toast| toast.message.as_str()),
        Some("Encore 1.2.3 is available")
    );
}

#[test]
fn failed_proxy_migration_preserves_the_original_until_storage_is_confirmed() {
    let mut app = test_app("proxy-migration-settings");
    app.offline = false;
    std::fs::create_dir_all(&app.dirs.config).unwrap();
    let original = r#"{"proxy_mode":"http","proxy_host":"127.0.0.1","proxy_port":"8080","proxy_password":"dummy-legacy-secret"}"#;
    std::fs::write(app.dirs.settings_file(), original).unwrap();
    app.settings = Settings::load(&app.dirs.settings_file());
    app.proxy.applied_preferences = app.settings.proxy_preferences();
    app.settings.theme = crate::settings::ThemeChoice::Light;
    app.settings.proxy_host = "other.example".into();
    app.save_settings();
    app.flush_files();
    assert_eq!(
        std::fs::read_to_string(app.dirs.settings_file()).unwrap(),
        original
    );
    assert!(
        !app.settings_dirty,
        "do not retry every frame while storage is pending"
    );
    app.handle_proxy_password_stored();
    app.flush_files();
    let saved = Settings::load(&app.dirs.settings_file());
    assert_eq!(saved.theme, crate::settings::ThemeChoice::Light);
    assert_eq!(
        saved.proxy_host, "127.0.0.1",
        "unapplied draft is not saved"
    );
    assert!(saved.proxy_password.is_empty());
    assert!(!saved.proxy_password_legacy);
    assert!(
        !std::fs::read_to_string(app.dirs.settings_file())
            .unwrap()
            .contains("dummy-legacy-secret")
    );
}

#[test]
fn a_separate_legacy_password_cannot_be_rebound_by_saving_a_new_address() {
    let seed = test_app("proxy-migration-separate");
    let dirs = seed.dirs.clone();
    drop(seed);
    std::fs::create_dir_all(&dirs.state).unwrap();
    let settings = Settings {
        proxy_mode: crate::settings::ProxyMode::Http,
        proxy_host: "127.0.0.1".into(),
        proxy_port: "8080".into(),
        ..Default::default()
    };
    settings.save(&dirs.settings_file());
    std::fs::write(dirs.proxy_secret_file(), "dummy-legacy-secret").unwrap();
    let original = std::fs::read(dirs.settings_file()).unwrap();
    let mut app = App::new(
        &Waker::default(),
        dirs,
        settings,
        AppOptions {
            media_controls: false,
            restore_sign_in: false,
            tray: false,
            autostart: false,
        },
    );
    assert!(app.settings.proxy_password_legacy);
    app.settings.proxy_host = "other.example".into();
    app.request_proxy(false);
    app.handle_proxy_applied(
        app.proxy.request.current(),
        app.settings.proxy_config().unwrap(),
        Ok(false),
    );
    app.flush_files();
    assert_eq!(std::fs::read(app.dirs.settings_file()).unwrap(), original);
    // An unlocked native store can finish the launch-time migration while
    // this test runs, in which case deleting the plaintext file is right.
    // If migration is still pending, changing the address must leave the
    // only surviving copy untouched.
    match std::fs::read_to_string(app.dirs.proxy_secret_file()) {
        Ok(password) => assert_eq!(password, "dummy-legacy-secret"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => panic!("could not read the legacy proxy password: {error}"),
    }
}

#[test]
fn late_proxy_password_restore_respects_form_edits_and_applied_settings() {
    for edited in [false, true] {
        let mut app = test_app(if edited {
            "proxy-restored-edit"
        } else {
            "proxy-restored-initial"
        });
        app.settings.proxy_mode = crate::settings::ProxyMode::Http;
        app.settings.proxy_host = "127.0.0.1".into();
        app.settings.proxy_port = "8080".into();
        let mut stored = app.settings.clone();
        stored.proxy_password = "dummy-saved-password".into();
        app.proxy.form_edited = edited;
        app.handle_proxy_restored(
            stored.proxy_config().unwrap(),
            stored.proxy_password_record().unwrap(),
        );
        assert_eq!(app.settings.proxy_password.is_empty(), edited);
        app.settings.proxy_mode = crate::settings::ProxyMode::Off;
        app.request_proxy(false);
        app.handle_proxy_applied(
            app.proxy.request.current(),
            crate::settings::ProxyConfig::Off,
            Ok(false),
        );
        app.settings.proxy_password.clear();
        app.handle_proxy_restored(
            stored.proxy_config().unwrap(),
            stored.proxy_password_record().unwrap(),
        );
        assert_eq!(app.proxy.applied, crate::settings::ProxyConfig::Off);
        assert!(app.settings.proxy_password.is_empty());
    }
}

/// Each change the Settings page asks for lands in its setting, and
/// the settings are then saved.
#[test]
fn a_setting_change_updates_its_setting_and_saves_it() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    let apply = |app: &mut App, change: SettingChange| {
        app.settings_dirty = false;
        app.apply(Action::Setting(change), &ctx);
        assert!(app.settings_dirty, "the change is saved");
    };
    apply(&mut app, SettingChange::WebClientId(Some("client".into())));
    assert_eq!(app.settings.web_client_id.as_deref(), Some("client"));
    apply(&mut app, SettingChange::DeviceName("Desk".into()));
    assert_eq!(app.settings.device_name, "Desk");
    apply(&mut app, SettingChange::AudioBufferMs(200));
    assert_eq!(app.settings.audio_buffer_ms, 200);
    apply(
        &mut app,
        SettingChange::TrayIcon(crate::settings::TrayIcon::Black),
    );
    assert_eq!(app.settings.tray_icon, crate::settings::TrayIcon::Black);
    apply(&mut app, SettingChange::VaultSignins(true));
    assert_eq!(app.settings.vault_signins, Some(true));
    apply(&mut app, SettingChange::Bitrate(96));
    assert_eq!(app.settings.bitrate, 96);
    apply(&mut app, SettingChange::BeatKeyAfterSecs(Some(25)));
    assert_eq!(app.settings.beat_key_after_secs, Some(25));
    apply(&mut app, SettingChange::BeatKeyAfterSecs(None));
    assert_eq!(app.settings.beat_key_after_secs, None);
    apply(&mut app, SettingChange::DownloadFormat("flac".into()));
    assert_eq!(app.settings.download_format.as_deref(), Some("flac"));
    apply(&mut app, SettingChange::DownloadQuality("192".into()));
    assert_eq!(app.settings.download_quality.as_deref(), Some("192"));
    apply(&mut app, SettingChange::AudioCacheMb(512));
    assert_eq!(app.settings.audio_cache_mb, 512);
    apply(
        &mut app,
        SettingChange::ProxyMode(crate::settings::ProxyMode::Socks),
    );
    assert_eq!(app.settings.proxy_mode, crate::settings::ProxyMode::Socks);
    apply(
        &mut app,
        SettingChange::ProxyForm(ProxyForm {
            host: "proxy.example".into(),
            port: "1080".into(),
            username: "me".into(),
            password: "dummy-password".into(),
        }),
    );
    assert_eq!(
        (
            app.settings.proxy_host.as_str(),
            app.settings.proxy_port.as_str(),
            app.settings.proxy_username.as_str(),
            app.settings.proxy_password.as_str(),
        ),
        ("proxy.example", "1080", "me", "dummy-password")
    );
    for switch in [
        SettingSwitch::KeepPlayingInBackground,
        SettingSwitch::MacShowInDock,
        SettingSwitch::MacNotchWidget,
        SettingSwitch::EdgeEnabled,
        SettingSwitch::LocalFilesOnPhone,
        SettingSwitch::Normalisation,
        SettingSwitch::Autoplay,
        SettingSwitch::Gapless,
        SettingSwitch::DownloadTray,
        SettingSwitch::AudioCache,
        SettingSwitch::AccentFromArt,
        SettingSwitch::SidebarCompact,
        SettingSwitch::TracklistCompact,
        SettingSwitch::MiddleClickAutoscroll,
        SettingSwitch::ReduceMotion,
        SettingSwitch::StreamerMode,
        SettingSwitch::CheckForUpdates,
        SettingSwitch::DownloadUpdatesAutomatically,
    ] {
        let on = !switch.get(&app.settings);
        apply(&mut app, SettingChange::Switch(switch, on));
        assert_eq!(switch.get(&app.settings), on, "{switch:?}");
    }
}

/// Turning the phone's server on or off forgets the replies it had
/// half-done.
#[test]
fn switching_the_phone_server_forgets_its_half_done_replies() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    for on in [true, false] {
        app.edge.vault = Some(true);
        app.edge.uploads = Some(true);
        app.apply(
            Action::Setting(SettingChange::Switch(SettingSwitch::EdgeEnabled, on)),
            &ctx,
        );
        assert_eq!(app.settings.edge_enabled, on);
        assert_eq!((app.edge.vault, app.edge.uploads), (None, None));
    }
}

/// Zoom applies to the window at once, not only at the next start.
#[test]
fn a_zoom_change_applies_to_the_window() {
    let ctx = egui::Context::default();
    let mut app = headless_app();
    app.apply(Action::Setting(SettingChange::Zoom(1.5)), &ctx);
    assert!((app.settings.zoom - 1.5).abs() < 1e-6);
    // egui takes a new zoom at the start of the next pass.
    let mut output = ctx.run_ui(Default::default(), |_| {});
    output.textures_delta.clear();
    assert!(
        (ctx.zoom_factor() - 1.5).abs() < 1e-6,
        "{}",
        ctx.zoom_factor()
    );
}

/// The page queues the mode before Apply, so Apply sends the new mode
/// rather than the one before it.
#[test]
fn a_proxy_mode_chosen_before_apply_is_the_one_applied() {
    let ctx = egui::Context::default();
    let mut app = test_app("proxy-mode-setting");
    app.backend.set_offline(true);
    app.settings.proxy_host = "127.0.0.1".into();
    app.settings.proxy_port = "8080".into();
    app.actions.extend([
        Action::Setting(SettingChange::ProxyMode(crate::settings::ProxyMode::Http)),
        Action::ProxyEdited,
        Action::ApplyProxy,
    ]);
    app.apply_actions(&ctx);
    let request = app.proxy.request.current();
    let mut sent = Settings::default();
    app.proxy
        .pending_preferences
        .get(&request)
        .expect("Apply asked for the proxy")
        .apply_to(&mut sent);
    assert_eq!(sent.proxy_mode, crate::settings::ProxyMode::Http);
    assert_eq!(
        (sent.proxy_host.as_str(), sent.proxy_port.as_str()),
        ("127.0.0.1", "8080")
    );
    app.backend.shutdown();
}

/// Actions are formatted into logs and test messages; the Client ID
/// and the proxy's username and password never show there.
#[test]
fn a_setting_change_hides_secrets_when_formatted() {
    let client = format!(
        "{:?}",
        Action::Setting(SettingChange::WebClientId(Some("secret-client-id".into())))
    );
    assert!(!client.contains("secret-client-id"), "{client}");
    assert!(client.contains("<hidden>"), "{client}");
    let form = format!(
        "{:?}",
        [Action::Setting(SettingChange::ProxyForm(ProxyForm {
            host: "proxy.example".into(),
            port: "8080".into(),
            username: "secret-listener".into(),
            password: "secret-password".into(),
        }))]
    );
    assert!(!form.contains("secret-listener"), "{form}");
    assert!(!form.contains("secret-password"), "{form}");
    assert!(form.contains("<hidden>"), "{form}");
    assert!(
        form.contains("proxy.example"),
        "the rest stays readable: {form}"
    );
}

#[test]
fn a_rejected_proxy_change_does_not_announce_success() {
    let mut app = test_app("proxy-rejected");
    app.backend.set_offline(true);
    let original = app.proxy.applied.clone();
    let failed = crate::settings::ProxyConfig::Invalid("Proxy port must be a number".into());
    app.request_proxy(false);
    app.handle_proxy_applied(
        app.proxy.request.current(),
        failed,
        Err("Unable to build the configured client".into()),
    );
    assert_eq!(app.proxy.applied, original);
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message.contains("could not be applied"))
    );
    app.backend.shutdown();
}

#[test]
fn saving_other_settings_keeps_proxy_drafts_out_of_the_next_launch() {
    let mut app = test_app("proxy-persisted-draft");
    app.backend.set_offline(true);
    app.settings.proxy_mode = crate::settings::ProxyMode::Http;
    app.settings.proxy_host = "127.0.0.1".into();
    app.settings.proxy_port = "8080".into();
    app.settings.proxy_password = "dummy-private-password".into();
    app.settings.theme = ThemeChoice::Light;
    app.save_settings();
    app.flush_files();
    let saved = Settings::load(&app.dirs.settings_file());
    assert_eq!(saved.proxy_mode, crate::settings::ProxyMode::System);
    assert_eq!(saved.theme, ThemeChoice::Light);
    assert!(
        !std::fs::read_to_string(app.dirs.settings_file())
            .unwrap()
            .contains("dummy-private-password")
    );
    assert!(
        !app.dirs.proxy_secret_file().exists(),
        "never write a plaintext password beside settings"
    );
    app.request_proxy(false);
    let request = app.proxy.request.current();
    let accepted = app.settings.proxy_config().unwrap();
    // An acknowledgement for port 8080 arrives after another form edit.
    app.settings.proxy_port = "8090".into();
    app.handle_proxy_applied(request, accepted, Ok(false));
    assert_eq!(
        app.settings.proxy_port, "8090",
        "keep the draft being edited"
    );
    app.flush_files();
    assert_eq!(Settings::load(&app.dirs.settings_file()).proxy_port, "8080");
    app.backend.shutdown();
}

#[test]
fn an_old_proxy_acknowledgement_cannot_replace_a_newer_applied_policy() {
    let mut app = test_app("proxy-stale-ack");
    app.backend.set_offline(true);
    app.settings.proxy_mode = crate::settings::ProxyMode::Http;
    app.settings.proxy_host = "127.0.0.1".into();
    app.settings.proxy_port = "8080".into();
    app.request_proxy(false);
    let first = app.proxy.request.current();
    let old = app.settings.proxy_config().unwrap();
    app.settings.proxy_port = "8090".into();
    app.request_proxy(false);
    let newest = app.settings.proxy_config().unwrap();
    app.handle_proxy_applied(app.proxy.request.current(), newest.clone(), Ok(false));
    app.handle_proxy_applied(first, old, Ok(false));
    assert_eq!(app.proxy.applied, newest);
    app.flush_files();
    assert_eq!(Settings::load(&app.dirs.settings_file()).proxy_port, "8090");
    app.backend.shutdown();
}

#[test]
fn manual_proxy_edits_remain_drafts_until_apply() {
    let mut app = test_app("proxy-draft");
    app.backend.set_offline(true);
    let original = app.proxy.applied.clone();
    app.settings.proxy_mode = crate::settings::ProxyMode::Http;
    app.settings.proxy_host = "127.0.0.1".into();
    app.settings.proxy_port = "8080".into();

    app.actions.push(Action::RestartEngine);
    app.apply_actions(&egui::Context::default());
    assert_eq!(app.proxy.applied, original);

    app.actions.push(Action::ApplyProxy);
    app.apply_actions(&egui::Context::default());
    assert_eq!(
        app.proxy.applied, original,
        "wait for the transport to build"
    );
    app.handle_proxy_applied(
        app.proxy.request.current(),
        app.settings.proxy_config().unwrap(),
        Ok(true),
    );
    assert!(matches!(
        app.proxy.applied,
        crate::settings::ProxyConfig::Http(_)
    ));
}

/// A skin with a bitmap in it, for pretending one was read.
fn some_skin(name: &str) -> crate::skin::Skin {
    let image = image::RgbImage::from_pixel(275, 116, image::Rgb([9, 9, 9]));
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let archive = crate::skin::zip::write(&[("main.bmp", png.get_ref(), false)]);
    crate::skin::Skin::from_archive(name, &archive).unwrap()
}

#[test]
fn a_skin_read_late_does_not_override_a_newer_choice() {
    let mut app = headless_app();
    app.settings.winamp_window = true;
    app.settings.skin = Some("B.wsz".into());
    app.skin_loaded(crate::winamp::Loaded {
        name: "A.wsz".into(),
        result: Ok(some_skin("A")),
        installed: false,
    });
    assert_eq!(app.winamp.worn.as_deref(), Some("A.wsz"));
    assert_eq!(app.settings.skin.as_deref(), Some("B.wsz"));
}

#[test]
fn a_dropped_skin_becomes_the_choice_and_a_failed_one_is_forgotten() {
    let mut app = headless_app();
    app.settings.winamp_window = true;
    app.skin_loaded(crate::winamp::Loaded {
        name: "Dropped.wsz".into(),
        result: Ok(some_skin("Dropped")),
        installed: true,
    });
    assert_eq!(app.settings.skin.as_deref(), Some("Dropped.wsz"));
    assert_eq!(app.winamp.worn.as_deref(), Some("Dropped.wsz"));
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message == "Added Dropped skin")
    );

    app.settings.skin = Some("Gone.wsz".into());
    app.skin_loaded(crate::winamp::Loaded {
        name: "Gone.wsz".into(),
        result: Err(crate::skin::SkinError::Empty),
        installed: false,
    });
    assert_eq!(app.settings.skin.as_deref(), Some("Dropped.wsz"));
    assert_eq!(app.winamp.worn.as_deref(), Some("Dropped.wsz"));
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message.starts_with("Gone: "))
    );
}
