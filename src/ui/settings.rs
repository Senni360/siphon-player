//! The Settings page.

use egui::{Align, CornerRadius, Frame, Layout, Margin, Stroke, Vec2};

use crate::api::models::pick_image;
use crate::app::App;
use crate::i18n::{gettext, ngettext, pgettext};
use crate::model::{Action, Dialog, ProxyForm, SettingChange, SettingSwitch};
use crate::settings::{ProxyMode, ThemeChoice};
use crate::theme::{self, Icon, Palette};

use super::widgets;

const PLAYBACK_DIRTY_ID: &str = "playback-settings-dirty";
const SETTINGS_FILTER_ID: &str = "settings-filter";
const SETTINGS_JUMP_ID: &str = "settings-jump";

/// Whether a settings row matches the filter query (case-insensitive).
/// An empty query matches everything, so the page reads exactly as
/// before when the search field is empty.
pub(crate) fn row_matches(needle: &str, title: &str, description: &str) -> bool {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    title.to_lowercase().contains(&needle) || description.to_lowercase().contains(&needle)
}

/// Text shared by section selection and the rendered row. Conditional rows
/// participate only on the platforms and account states where they exist.
struct RowText<'a> {
    title: std::borrow::Cow<'a, str>,
    description: std::borrow::Cow<'a, str>,
    available: bool,
}

impl<'a> RowText<'a> {
    fn new(
        title: impl Into<std::borrow::Cow<'a, str>>,
        description: impl Into<std::borrow::Cow<'a, str>>,
    ) -> Self {
        Self {
            title: title.into(),
            description: description.into(),
            available: true,
        }
    }

    fn when(mut self, available: bool) -> Self {
        self.available = available;
        self
    }

    fn matches(&self, needle: &str, section: &str) -> bool {
        self.available
            && (needle.is_empty()
                || section.to_lowercase().contains(needle)
                || row_matches(needle, &self.title, &self.description))
    }
}

/// The guide to writing a palette file for the themes folder.
const THEMES_GUIDE_URL: &str = "https://spotifast.rocks/settings-and-files/#custom-themes";
/// Saving the equalizer as a named preset, and deleting the saved preset
/// that is in use (#702).
fn eq_preset_controls(app: &mut App, ui: &mut egui::Ui, current: Option<&str>) {
    let palette = app.palette;
    let locale = app.locale;
    let name_id = ui.make_persistent_id("eq-preset-name");
    let mut name = ui.data(|data| data.get_temp::<String>(name_id).unwrap_or_default());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(8.0);
        let field = Frame::new()
            .fill(palette.surface)
            .stroke(theme::field_stroke(&palette))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                widgets::text_edit(
                    ui,
                    locale,
                    egui::TextEdit::singleline(&mut name)
                        .hint_text(gettext(locale, "Preset name"))
                        .font(theme::regular(14.0))
                        .frame(egui::Frame::NONE)
                        .desired_width(160.0),
                )
            })
            .inner;
        let entered = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let ready = !name.trim().is_empty();
        let saved = ui
            .add_enabled_ui(ready, |ui| {
                theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Plus),
                    &gettext(locale, "Save preset"),
                    false,
                )
            })
            .inner
            .clicked();
        if ready && (saved || entered) {
            app.actions
                .push(Action::SaveEqPreset(name.trim().to_string()));
            name.clear();
        }
        if let Some(current) = current
            && theme::soft_button(
                ui,
                &palette,
                Some(Icon::Trash),
                // Translators: {name} is the name of an equalizer preset the user saved.
                &gettext(locale, "Delete “{name}”").replace("{name}", current),
                false,
            )
            .clicked()
        {
            app.actions
                .push(Action::DeleteEqPreset(current.to_string()));
        }
    });
    ui.data_mut(|data| data.insert_temp(name_id, name));
}

/// The running version's release notes on the update feed, opened by About's
/// Release notes button. Every release is tagged `v` and its version.
const RELEASE_NOTES_URL: &str = concat!(
    "https://siphon-friends.vercel.app/updates/notes/v",
    env!("CARGO_PKG_VERSION")
);

fn section_matches(needle: &str, title: &str, rows: &[RowText<'_>]) -> bool {
    let needle = needle.trim().to_lowercase();
    rows.iter().any(|row| row.matches(&needle, title))
}

fn filtered_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    needle: &str,
    section: &str,
    row: &RowText<'_>,
    control: impl FnOnce(&mut egui::Ui),
) {
    if row.matches(needle, section) {
        widgets::setting_row(ui, palette, &row.title, &row.description, control);
    }
}

/// `filtered_row` for a control that needs `control_width` points.
fn filtered_row_sized(
    ui: &mut egui::Ui,
    palette: &Palette,
    needle: &str,
    section: &str,
    row: &RowText<'_>,
    control_width: f32,
    control: impl FnOnce(&mut egui::Ui),
) {
    if row.matches(needle, section) {
        widgets::setting_row_sized(
            ui,
            palette,
            &row.title,
            &row.description,
            control_width,
            control,
        );
    }
}

/// Fills a settings slider's rail up to the handle with the accent. The
/// rail keeps the theme's colours and rounding: egui carries that fill past
/// the handle's centre by the widgets' corner radius, so a pill radius here
/// would show the accent beyond the handle.
fn slider_rail_style(style: &mut egui::Style, palette: &Palette) {
    style.visuals.selection.bg_fill = palette.accent;
    style.visuals.slider_trailing_fill = true;
}

/// Shapes a settings slider's value box like the pill-shaped buttons in the
/// other settings rows.
fn slider_value_style(style: &mut egui::Style, palette: &Palette) {
    style.visuals.widgets.inactive.bg_fill = palette.surface;
    style.visuals.widgets.hovered.bg_fill = palette.surface_hover;
    style.visuals.widgets.active.bg_fill = palette.surface_active;
    let pill = CornerRadius::same(14);
    for widget in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.open,
    ] {
        widget.corner_radius = pill;
    }
    style
        .text_styles
        .insert(egui::TextStyle::Button, theme::medium(13.0));
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
}

/// A settings slider with its value box beside it, where egui's own slider
/// would put it. The two are drawn apart so each keeps its own rounding;
/// `slider` and `value` set up each part for `number` over `range`.
fn setting_slider<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    palette: &Palette,
    number: &mut N,
    range: std::ops::RangeInclusive<N>,
    slider: impl FnOnce(egui::Slider<'_>) -> egui::Slider<'_>,
    value: impl FnOnce(egui::DragValue<'_>) -> egui::DragValue<'_>,
) -> egui::Response {
    ui.horizontal(|ui| {
        let moved = ui
            .scope(|ui| {
                slider_rail_style(ui.style_mut(), palette);
                ui.add(slider(egui::Slider::new(number, range.clone())).show_value(false))
            })
            .inner;
        let typed = ui
            .scope(|ui| {
                slider_value_style(ui.style_mut(), palette);
                ui.add(value(egui::DragValue::new(number).range(range)))
            })
            .inner;
        moved | typed
    })
    .inner
}

const PROXY_DIRTY_ID: &str = "proxy-settings-dirty";

/// Scrolls Settings to the section with this exact title when it next draws.
pub(crate) fn jump_to(ctx: &egui::Context, title: &str) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::new(SETTINGS_JUMP_ID), title.to_owned()));
}

/// The page is long: these go straight to a section, as searching does for a
/// setting. Each jumps to the section with that exact title.
fn jump_chips(ui: &mut egui::Ui, palette: &Palette, locale: crate::i18n::Locale, built_in: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        let mut sections = vec![
            ("Account", "Account"),
            ("Devices", "Devices"),
            ("Playback", "Playback"),
        ];
        // Only the built-in player has an equalizer, so the chip follows it.
        if built_in {
            sections.push(("Equalizer", "Equalizer"));
        }
        sections.extend([
            ("Downloads & files", "Downloads & files"),
            ("Appearance", "Appearance"),
            ("Privacy", "Privacy"),
            ("Network", "Network"),
            ("Updates", "Updates"),
            ("About", "About"),
        ]);
        for (label, title) in sections {
            if theme::soft_button(ui, palette, None, &gettext(locale, label), false).clicked() {
                let title = gettext(locale, title).into_owned();
                ui.data_mut(|data| data.insert_temp(egui::Id::new(SETTINGS_JUMP_ID), title));
            }
        }
    });
}

fn section(
    ui: &mut egui::Ui,
    palette: &Palette,
    title: &str,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let jump = egui::Id::new(SETTINGS_JUMP_ID);
    if ui.data(|data| data.get_temp::<String>(jump)).as_deref() == Some(title) {
        ui.scroll_to_cursor(Some(egui::Align::TOP));
        ui.data_mut(|data| data.remove_temp::<String>(jump));
        super::kit::motion::begin(ui.ctx(), jump.with(title), 1.1);
    }
    ui.add_space(10.0);
    let heading = super::rise_here(ui, |ui| {
        theme::text(ui, title, theme::bold(18.0), palette.text)
    });
    // The section jumped to lights up, so the eye lands on it.
    if let Some(t) = super::kit::motion::running(ui.ctx(), jump.with(title)) {
        let rect = heading
            .rect
            .expand2(egui::vec2(10.0, 3.0))
            .translate(egui::vec2(6.0 * (1.0 - t), 0.0));
        ui.painter()
            .rect_filled(rect, 6.0, palette.text.gamma_multiply(0.14 * (1.0 - t)));
    }
    ui.add_space(8.0);
    Frame::new()
        .fill(
            palette
                .surface
                .gamma_multiply(if palette.dark { 0.7 } else { 1.0 }),
        )
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(theme::RADIUS + 2))
        // Every row leaves 10 points below itself for the next one, so the
        // bottom margin is that much less than the top one (#1037).
        .inner_margin(Margin {
            left: 20,
            right: 20,
            top: 16,
            bottom: 6,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width().min(760.0));
            add_contents(ui);
        });
    ui.add_space(8.0);
}

/// A heading inside a section, for a group of rows that is not a section of
/// its own. A jump can land on it, as on a section.
fn subheading(ui: &mut egui::Ui, palette: &Palette, title: &str) {
    let jump = egui::Id::new(SETTINGS_JUMP_ID);
    if ui.data(|data| data.get_temp::<String>(jump)).as_deref() == Some(title) {
        ui.scroll_to_cursor(Some(egui::Align::TOP));
        ui.data_mut(|data| data.remove_temp::<String>(jump));
        super::kit::motion::begin(ui.ctx(), jump.with(title), 1.1);
    }
    ui.add_space(10.0);
    let heading = theme::text(ui, title, theme::medium(15.0), palette.text);
    if let Some(t) = super::kit::motion::running(ui.ctx(), jump.with(title)) {
        let rect = heading
            .rect
            .expand2(egui::vec2(10.0, 3.0))
            .translate(egui::vec2(6.0 * (1.0 - t), 0.0));
        ui.painter()
            .rect_filled(rect, 6.0, palette.text.gamma_multiply(0.14 * (1.0 - t)));
    }
    ui.add_space(4.0);
}

/// What the local files row says: the folder and how many songs it holds,
/// or what a folder is for.
fn local_files_detail(app: &App) -> String {
    let locale = app.locale;
    let Some(folder) = app.settings.local_files_folder() else {
        return gettext(
            locale,
            "Play the local files your playlists list from a folder on this computer.",
        )
        .into_owned();
    };
    let folder = app.private_path(&folder);
    match &app.local_files {
        Some((_, uris)) => ngettext(
            locale,
            // Translators: {count} is a number of songs, {folder} a folder on this computer.
            "{count} song in {folder}",
            "{count} songs in {folder}",
            uris.len() as u32,
        )
        .replace("{count}", &uris.len().to_string())
        .replace("{folder}", &folder),
        // Translators: {folder} is a folder on this computer.
        None => gettext(locale, "Looking for songs in {folder}…").replace("{folder}", &folder),
    }
}

/// A switch for one setting. It draws the setting's value and queues a
/// change as an action, so nothing is written while the page draws.
/// Returns whether it was switched.
fn setting_switch(
    app: &mut App,
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    which: SettingSwitch,
) -> bool {
    let mut on = which.get(&app.settings);
    let switched = widgets::switch(ui, palette, label, &mut on).changed();
    if switched {
        app.actions
            .push(Action::Setting(SettingChange::Switch(which, on)));
    }
    switched
}

/// What the sections of the page share while it draws: how it looks, what is
/// searched for, and the changes still waiting to be applied, which `show`
/// records once every section has drawn. The settings themselves change
/// through `Action::Setting`, after the page draws.
struct SettingsView<'a> {
    palette: Palette,
    locale: crate::i18n::Locale,
    /// The search text, trimmed and lowercased.
    needle: &'a str,
    /// The built-in player plays, rather than Soloist.
    built_in: bool,
    /// Some section matched the search.
    any_visible: bool,
    /// A setting changed that playback applies only once it restarts.
    playback_dirty: bool,
    /// A manual proxy setting changed and is not applied yet.
    proxy_dirty: bool,
}

/// The page's title and search field, then, while nothing is searched for,
/// the chips that jump to a section. Returns the search text, trimmed and
/// lowercased.
fn header(
    ui: &mut egui::Ui,
    palette: Palette,
    locale: crate::i18n::Locale,
    built_in: bool,
) -> String {
    ui.add_space(8.0);
    theme::text(
        ui,
        gettext(locale, "Settings"),
        theme::bold(28.0),
        palette.text,
    );
    ui.add_space(4.0);
    let mut filter = ui
        .data(|data| data.get_temp::<String>(egui::Id::new(SETTINGS_FILTER_ID)))
        .unwrap_or_default();
    widgets::search_field(
        ui,
        &palette,
        locale,
        egui::Id::new("settings-search-field"),
        &mut filter,
        &gettext(locale, "Search settings"),
        ui.available_width().min(400.0),
    );
    let needle = filter.trim().to_lowercase();
    ui.data_mut(|data| data.insert_temp(egui::Id::new(SETTINGS_FILTER_ID), filter));
    ui.add_space(8.0);
    if needle.is_empty() {
        jump_chips(ui, &palette, locale, built_in);
    }
    ui.add_space(4.0);
    needle
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let built_in = !app.settings.soloist_enabled;
    let needle = header(ui, palette, locale, built_in);
    let dirty_id = egui::Id::new(PLAYBACK_DIRTY_ID);
    let proxy_dirty_id = egui::Id::new(PROXY_DIRTY_ID);
    let mut view = SettingsView {
        palette,
        locale,
        needle: &needle,
        built_in,
        any_visible: false,
        playback_dirty: ui
            .data(|data| data.get_temp::<bool>(dirty_id))
            .unwrap_or(false),
        proxy_dirty: ui
            .data(|data| data.get_temp::<bool>(proxy_dirty_id))
            .unwrap_or(false),
    };

    account_section(app, ui, &mut view);
    devices_section(app, ui, &mut view);
    playback_section(app, ui, &mut view);
    equalizer_section(app, ui, &mut view);
    downloads_section(app, ui, &mut view);
    appearance_section(app, ui, &mut view);
    privacy_section(app, ui, &mut view);
    network_section(app, ui, &mut view);
    updates_section(app, ui, &mut view);
    about_section(app, ui, &mut view);

    if !needle.is_empty() && !view.any_visible {
        widgets::empty_state(
            ui,
            &palette,
            Icon::Search,
            // Translators: {query} is the text typed into the settings search field.
            &gettext(locale, "No settings for “{query}”").replace("{query}", &needle),
            &gettext(locale, "Try fewer words, or check the spelling."),
        );
    }

    ui.data_mut(|data| data.insert_temp(dirty_id, view.playback_dirty));
    ui.data_mut(|data| data.insert_temp(proxy_dirty_id, view.proxy_dirty));
}

/// Account: who is signed in, and the accounts Encore can play from.
fn account_section(app: &mut App, ui: &mut egui::Ui, view: &mut SettingsView<'_>) {
    let (palette, locale, needle) = (view.palette, view.locale, view.needle);
    let wanted = app
        .settings
        .web_client_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let in_use = wanted
        .as_deref()
        .is_some_and(|wanted| app.web_app.as_deref() == Some(wanted));
    let account = gettext(locale, "Account");
    let sign_out = gettext(locale, "Sign out");
    let soundcloud_name = app
        .soundcloud_account
        .user()
        .map(|user| app.private_text(&user.username));
    let youtube_name = app
        .youtube_account()
        .map(|profile| app.private_text(&profile.name));
    let account_rows = [
        RowText::new(
            gettext(locale, "Personal Spotify app"),
            gettext(locale, "Encore signs in through your own free Spotify app."),
        ),
        RowText::new(
            gettext(locale, "Create an app"),
            gettext(
                locale,
                "Create one for free in Spotify's developer dashboard.",
            ),
        )
        .when(!in_use),
        RowText::new(
            gettext(locale, "Personal app ready"),
            gettext(locale, "Encore uses your app for Spotify's Web API."),
        )
        .when(in_use),
        RowText::new(
            gettext(locale, "Authorize your personal app"),
            gettext(
                locale,
                "Spotify opens in your browser to verify the account.",
            ),
        )
        .when(!in_use && wanted.is_some()),
        RowText::new(sign_out.clone(), account.clone()),
        RowText::new(
            gettext(locale, "SoundCloud"),
            match &soundcloud_name {
                // Translators: {name} is the SoundCloud account's user name.
                Some(name) => gettext(locale, "Connected as {name}").replace("{name}", name),
                None => {
                    gettext(locale, "An account adds likes, follows and your feed.").into_owned()
                }
            },
        ),
        RowText::new(
            gettext(locale, "YouTube"),
            match &youtube_name {
                // Translators: {name} is the YouTube account's name.
                Some(name) => gettext(locale, "Connected as {name}").replace("{name}", name),
                None => gettext(
                    locale,
                    "Optional. Your subscriptions and likes sync with your account.",
                )
                .into_owned(),
            },
        ),
    ];
    if !section_matches(needle, &account, &account_rows) {
        return;
    }
    view.any_visible = true;
    section(ui, &palette, &account, |ui| {
        if row_matches(needle, &format!("{sign_out} {account}"), "") {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let avatar = app
                    .user
                    .as_ref()
                    .filter(|_| !app.settings.streamer_mode)
                    .and_then(|user| {
                        pick_image(&user.images, app.art_px(56.0)).map(str::to_string)
                    });
                widgets::cover(ui, &palette, avatar.as_deref(), 56.0, 28.0, Icon::User);
                ui.vertical(|ui| {
                    let name = app
                        .user
                        .as_ref()
                        .map(|user| app.private_text(user.name()))
                        .unwrap_or_default();
                    theme::text(ui, name, theme::semibold(16.0), palette.text);
                    let product = app
                        .user
                        .as_ref()
                        .and_then(|user| user.product.clone())
                        .map(|product| match product.as_str() {
                            "premium" => "Spotify Premium".to_string(),
                            "free" | "open" => {
                                gettext(locale, "Spotify Free, local playback needs Premium")
                                    .into_owned()
                            }
                            other => other.to_string(),
                        })
                        .unwrap_or_default();
                    theme::text(ui, product, theme::regular(13.0), palette.secondary);
                    if let Some(username) = app.local.connected.then(|| app.local.username.clone())
                        && !username.is_empty()
                    {
                        theme::text(
                            ui,
                            // Translators: {username} is the Spotify account's user name.
                            gettext(locale, "Connected as {username}")
                                .replace("{username}", &app.private_text(&username)),
                            theme::regular(12.0),
                            palette.dim,
                        );
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::pill_button(ui, &palette, &sign_out, false).clicked() {
                        app.actions.push(Action::SignOut);
                    }
                });
            });
            ui.add_space(10.0);
        }
        // What is typed stays a draft while it is empty: clearing the
        // field must not forget the app the session signs in with.
        let draft_id = egui::Id::new("personal-web-client-id-draft");
        let mut client_id = ui
            .data(|data| data.get_temp::<String>(draft_id))
            .unwrap_or_else(|| app.settings.web_client_id.clone().unwrap_or_default());
        filtered_row(ui, &palette, needle, &account, &account_rows[0], |ui| {
            let response = Frame::new()
                .fill(palette.surface)
                .stroke(theme::field_stroke(&palette))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    widgets::text_edit(
                        ui,
                        app.locale,
                        egui::TextEdit::singleline(&mut client_id)
                            .id(egui::Id::new("personal-web-client-id"))
                            .password(app.settings.streamer_mode)
                            .hint_text(
                                egui::RichText::new(gettext(locale, "Client ID"))
                                    .color(palette.dim),
                            )
                            .font(theme::regular(13.0))
                            .frame(egui::Frame::NONE)
                            .desired_width(200.0),
                    )
                })
                .inner;
            if response.changed() {
                let trimmed = client_id.trim().to_string();
                if trimmed.is_empty() {
                    ui.data_mut(|data| data.insert_temp(draft_id, client_id.clone()));
                } else {
                    ui.data_mut(|data| data.remove_temp::<String>(draft_id));
                    app.actions
                        .push(Action::Setting(SettingChange::WebClientId(Some(trimmed))));
                }
            }
        });
        filtered_row(ui, &palette, needle, &account, &account_rows[1], |ui| {
            if theme::pill_button(ui, &palette, &gettext(locale, "Setup guide"), false).clicked() {
                app.actions.push(Action::OpenUrl(
                    "https://spotifast.rocks/getting-started/#make-a-spotify-app".into(),
                ));
            }
        });
        if in_use {
            filtered_row(ui, &palette, needle, &account, &account_rows[2], |_| {});
        } else if wanted.is_some() {
            filtered_row(ui, &palette, needle, &account, &account_rows[3], |ui| {
                if theme::pill_button(ui, &palette, &gettext(locale, "Authorize"), true).clicked() {
                    app.actions.push(Action::ConfigurePersonalWebApp);
                }
            });
        }
        filtered_row(ui, &palette, needle, &account, &account_rows[5], |ui| {
            if soundcloud_name.is_some() {
                if theme::pill_button(
                    ui,
                    &palette,
                    &gettext(locale, "Disconnect SoundCloud"),
                    false,
                )
                .clicked()
                {
                    app.actions.push(Action::DisconnectSoundCloud);
                }
            } else if theme::pill_button(
                ui,
                &palette,
                &gettext(locale, "Connect SoundCloud"),
                false,
            )
            .clicked()
            {
                app.actions
                    .push(Action::ShowDialog(Dialog::SoundCloudConnect(
                        Default::default(),
                    )));
            }
        });
        filtered_row(ui, &palette, needle, &account, &account_rows[6], |ui| {
            if youtube_name.is_some() {
                if theme::pill_button(ui, &palette, &gettext(locale, "Disconnect YouTube"), false)
                    .clicked()
                {
                    app.actions.push(Action::DisconnectYouTube);
                }
            } else if theme::pill_button(ui, &palette, &gettext(locale, "Connect YouTube"), false)
                .clicked()
            {
                app.actions.push(Action::ShowDialog(Dialog::YouTubeConnect(
                    Default::default(),
                )));
            }
        });
    });
}

/// Devices: this computer as a player, and the phones linked to it.
fn devices_section(app: &mut App, ui: &mut egui::Ui, view: &mut SettingsView<'_>) {
    let (palette, locale, needle) = (view.palette, view.locale, view.needle);
    let built_in = view.built_in;
    let mut playback_dirty = view.playback_dirty;
    let keep_playing = gettext(locale, "Keep music playing when the window closes");
    let show_in_dock = gettext(locale, "Show in Dock");
    let start_with_computer = gettext(locale, "Start with your computer");
    let devices = gettext(locale, "Devices");
    let phone = gettext(locale, "Your phone");
    let link_a_phone_detail = gettext(
        locale,
        "Use this account on your phone at encore.senni.dev, and play on this computer from it.",
    );
    let start_choice = app.start_with_computer();
    let start_detail = start_with_computer_detail(
        locale,
        app.autostart,
        start_choice,
        app.settings.keep_playing_in_background,
    );
    let start_available = app
        .autostart
        .is_some_and(|state| state != fastframe_autostart::State::Unsupported);
    let devices_rows = [
        RowText::new(
            gettext(locale, "Device name"),
            gettext(locale, "How this computer appears in Spotify Connect."),
        )
        .when(built_in),
        RowText::new(
            gettext(locale, "Output buffer"),
            gettext(
                locale,
                "More buffering can prevent clicks on busy computers. Less buffering makes controls respond sooner.",
            ),
        )
        .when(cfg!(windows) && built_in),
        RowText::new(start_with_computer.clone(), start_detail).when(start_available),
        RowText::new(
            keep_playing.clone(),
            super::keys::platform_shortcut(
                &gettext(
                    locale,
                    "Encore hides to the system tray. Quit from the tray menu or with Ctrl+Q.",
                ),
                // macOS has a menu bar where the others have a tray (#1006).
                &gettext(
                    locale,
                    "Encore hides to the menu bar. Quit from its menu-bar icon or with Cmd+Q.",
                ),
            )
            .to_owned(),
        ),
        // The macOS menu bar already draws its icon black or white to match.
        RowText::new(
            gettext(locale, "Tray icon"),
            gettext(locale, "White or black can match your panel or taskbar."),
        )
        .when(!cfg!(target_os = "macos")),
        RowText::new(
            show_in_dock.clone(),
            gettext(
                locale,
                "When off, Encore lives in the menu bar and leaves Cmd+Tab. Open it from its menu-bar icon.",
            ),
        )
        .when(cfg!(target_os = "macos")),
        RowText::new(
            gettext(locale, "MacBook notch widget"),
            gettext(
                locale,
                "Show interactive Now Playing widget when hovering over the notch.",
            ),
        )
        .when(cfg!(target_os = "macos")),
        RowText::new(phone.clone(), link_a_phone_detail.clone()),
        RowText::new(
            gettext(locale, "Linked devices"),
            gettext(locale, "Other phones and browsers signed in to your account."),
        ),
        RowText::new(
            gettext(locale, "Use my server while this computer is off"),
            gettext(
                locale,
                "Your phone keeps your playlists, queue and saved matches on your server, and pause, play and seek reach it at once. Off: your phone works only while this computer is on.",
            ),
        ),
        RowText::new(
            gettext(locale, "Play my local files on my phone"),
            gettext(
                locale,
                "Songs from your playlists are stored on your server so your phone can play them while this computer is off.",
            ),
        )
        .when(app.settings.edge_enabled),
        RowText::new(
            gettext(
                locale,
                "Keep my sign-ins on my server so my phone works when this computer is off",
            ),
            gettext(
                locale,
                "Your Spotify and SoundCloud sign-ins are stored encrypted on your server. Off: they stay only on this computer.",
            ),
        )
        .when(app.settings.edge_enabled),
    ];
    if !section_matches(needle, &devices, &devices_rows) {
        return;
    }
    view.any_visible = true;
    section(ui, &palette, &devices, |ui| {
        filtered_row(ui, &palette, needle, &devices, &devices_rows[0], |ui| {
            let mut device_name = app.settings.device_name.clone();
            let response = Frame::new()
                .fill(palette.surface)
                .stroke(theme::field_stroke(&palette))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    widgets::text_edit(
                        ui,
                        locale,
                        egui::TextEdit::singleline(&mut device_name)
                            .password(app.settings.streamer_mode)
                            .font(theme::regular(14.0))
                            .frame(egui::Frame::NONE)
                            .desired_width(200.0),
                    )
                })
                .inner;
            if response.changed() {
                app.actions
                    .push(Action::Setting(SettingChange::DeviceName(device_name)));
                playback_dirty = true;
            }
        });
        #[cfg(windows)]
        filtered_row(ui, &palette, needle, &devices, &devices_rows[1], |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let current = app.settings.audio_buffer_ms;
                for ms in [50u32, 100, 200] {
                    let label = format!("{ms} ms");
                    if theme::soft_button(ui, &palette, None, &label, current == ms).clicked()
                        && current != ms
                    {
                        app.actions
                            .push(Action::Setting(SettingChange::AudioBufferMs(ms)));
                        playback_dirty = true;
                    }
                }
            });
        });
        if start_available {
            start_with_computer_row(
                app,
                ui,
                &palette,
                needle,
                &devices,
                &devices_rows[2],
                start_choice,
            );
        }
        filtered_row(ui, &palette, needle, &devices, &devices_rows[3], |ui| {
            setting_switch(
                app,
                ui,
                &palette,
                &keep_playing,
                SettingSwitch::KeepPlayingInBackground,
            );
        });
        {
            use crate::settings::TrayIcon;
            let choices = [
                (TrayIcon::Colour, pgettext(locale, "tray icon", "Colour")),
                (TrayIcon::White, pgettext(locale, "tray icon", "White")),
                (TrayIcon::Black, pgettext(locale, "tray icon", "Black")),
            ];
            let choice_gap = 6.0;
            let choices_width = choices
                .iter()
                .map(|(_, label)| theme::soft_button_width(ui, label))
                .sum::<f32>()
                + choice_gap * (choices.len() - 1) as f32;
            filtered_row_sized(
                ui,
                &palette,
                needle,
                &devices,
                &devices_rows[4],
                choices_width,
                |ui| {
                    let mut choose = |ui: &mut egui::Ui, icon: TrayIcon, label: &str| {
                        if theme::soft_button(
                            ui,
                            &palette,
                            None,
                            label,
                            app.settings.tray_icon == icon,
                        )
                        .clicked()
                            && app.settings.tray_icon != icon
                        {
                            app.actions
                                .push(Action::Setting(SettingChange::TrayIcon(icon)));
                        }
                    };
                    if ui.available_width() >= choices_width {
                        // Laid right to left, so the last choice goes first.
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = choice_gap;
                            for (icon, label) in choices.iter().rev() {
                                choose(ui, *icon, label);
                            }
                        });
                    } else {
                        ui.with_layout(Layout::top_down(Align::Max), |ui| {
                            ui.spacing_mut().item_spacing.y = choice_gap;
                            for (icon, label) in &choices {
                                choose(ui, *icon, label);
                            }
                        });
                    }
                },
            );
        }
        // Applied by the app's next pass (App::sync_dock_icon).
        #[cfg(target_os = "macos")]
        filtered_row(ui, &palette, needle, &devices, &devices_rows[5], |ui| {
            setting_switch(
                app,
                ui,
                &palette,
                &show_in_dock,
                SettingSwitch::MacShowInDock,
            );
        });
        #[cfg(target_os = "macos")]
        filtered_row(ui, &palette, needle, &devices, &devices_rows[6], |ui| {
            setting_switch(
                app,
                ui,
                &palette,
                &gettext(locale, "MacBook notch widget"),
                SettingSwitch::MacNotchWidget,
            );
        });
        let phone_visible = devices_rows[7].matches(needle, &devices)
            || devices_rows[8].matches(needle, &devices)
            || devices_rows[9].matches(needle, &devices)
            || devices_rows[10].matches(needle, &devices)
            || devices_rows[11].matches(needle, &devices);
        if phone_visible {
            subheading(ui, &palette, &phone);
            theme::text(
                ui,
                link_a_phone_detail.as_ref(),
                theme::regular(13.0),
                palette.secondary,
            );
            ui.add_space(6.0);
            let mut actions = Vec::new();
            super::group_account::link_a_phone(app, ui, &mut actions);
            super::group_account::linked_devices(app, ui, &mut actions);
            app.actions.extend(actions);
            filtered_row(ui, &palette, needle, &devices, &devices_rows[9], |ui| {
                // The change also forgets the replies half-done.
                setting_switch(
                    app,
                    ui,
                    &palette,
                    &gettext(locale, "Use my server while this computer is off"),
                    SettingSwitch::EdgeEnabled,
                );
            });
            filtered_row(ui, &palette, needle, &devices, &devices_rows[10], |ui| {
                setting_switch(
                    app,
                    ui,
                    &palette,
                    &gettext(locale, "Play my local files on my phone"),
                    SettingSwitch::LocalFilesOnPhone,
                );
            });
            let mut vault_signins = app.vault_signins_enabled().unwrap_or(false);
            filtered_row(ui, &palette, needle, &devices, &devices_rows[11], |ui| {
                if widgets::switch(
                    ui,
                    &palette,
                    &gettext(
                        locale,
                        "Keep my sign-ins on my server so my phone works when this computer is off",
                    ),
                    &mut vault_signins,
                )
                .changed()
                {
                    app.actions
                        .push(Action::Setting(SettingChange::VaultSignins(vault_signins)));
                }
            });
        }
    });
    view.playback_dirty = playback_dirty;
}

/// Playback: the built-in player, then the optional Soloist setup.
fn playback_section(app: &mut App, ui: &mut egui::Ui, view: &mut SettingsView<'_>) {
    let (palette, locale, needle) = (view.palette, view.locale, view.needle);
    let built_in = view.built_in;
    let mut playback_dirty = view.playback_dirty;
    let normalize_volume = gettext(locale, "Normalize volume");
    let autoplay = gettext(locale, "Autoplay");
    let gapless = gettext(locale, "Gapless playback");
    let beat_key_title = gettext(locale, "Show a beat's tempo and key");
    let apply_playback = gettext(locale, "Apply and restart playback");
    let apply_playback_note = gettext(locale, "Restart local playback to apply these settings.");
    let (status, detail, action) = match &app.local_playback {
        crate::backend::LocalPlayback::Ready { .. } => (
            pgettext(locale, "playback status", "Ready"),
            gettext(locale, "This computer is a Spotify Connect device."),
            None,
        ),
        crate::backend::LocalPlayback::Authorizing => (
            pgettext(locale, "playback status", "Setting up"),
            gettext(locale, "Finish authorizing in your browser."),
            None,
        ),
        crate::backend::LocalPlayback::Connecting => (
            pgettext(locale, "playback status", "Connecting"),
            gettext(locale, "Connecting to Spotify…"),
            None,
        ),
        crate::backend::LocalPlayback::WaitingForNetwork => (
            pgettext(locale, "playback status", "Waiting for network"),
            gettext(
                locale,
                "Waiting for network connectivity to resume playback.",
            ),
            None,
        ),
        crate::backend::LocalPlayback::Failed(message) => (
            pgettext(locale, "playback status", "Unavailable"),
            message.clone().into(),
            Some(gettext(locale, "Try again")),
        ),
        crate::backend::LocalPlayback::Unavailable => (
            pgettext(locale, "playback status", "Not set up"),
            gettext(
                locale,
                "Requires Spotify Premium and a one-time browser sign-in.",
            ),
            Some(gettext(locale, "Enable playback here")),
        ),
    };
    let playback = gettext(locale, "Playback");
    let soloist = gettext(locale, "Spotify Soloist");
    let playback_rows = [
        RowText::new(
            // Translators: {status} is a playback state such as Ready or Not set up.
            gettext(locale, "Status: {status}").replace("{status}", &status),
            detail,
        )
        .when(built_in),
        RowText::new(
            gettext(locale, "Audio quality"),
            gettext(locale, "Higher bitrates use more data and cache space."),
        )
        .when(built_in),
        RowText::new(
            normalize_volume.clone(),
            gettext(locale, "Keep loud and quiet tracks at a similar level."),
        )
        .when(built_in),
        RowText::new(
            autoplay.clone(),
            gettext(locale, "Keep playing similar songs when your music ends."),
        )
        .when(built_in),
        RowText::new(
            gapless.clone(),
            gettext(locale, "Play tracks without silence between them."),
        )
        .when(built_in),
        RowText::new(
            beat_key_title,
            gettext(
                locale,
                "After a while listening to an instrumental from SoundCloud or YouTube, work out and show its BPM and key.",
            ),
        )
        .when(built_in),
        RowText::new(apply_playback.clone(), apply_playback_note.clone()).when(playback_dirty),
        RowText::new(gettext(locale, "Playback settings applied"), "").when(!playback_dirty),
        RowText::new(
            soloist.clone(),
            gettext(locale, "Playback lossless setup key download updates"),
        ),
    ];
    if !section_matches(needle, &playback, &playback_rows) {
        return;
    }
    view.any_visible = true;
    section(ui, &palette, &playback, |ui| {
        filtered_row(ui, &palette, needle, &playback, &playback_rows[0], |ui| {
            if let Some(label) = &action {
                if theme::pill_button(ui, &palette, label, true).clicked() {
                    app.actions.push(Action::EnablePlayback);
                }
            } else if app.local_ready
                && theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Refresh),
                    &gettext(locale, "Reconnect"),
                    false,
                )
                .clicked()
            {
                app.actions.push(Action::RestartEngine);
            }
        });
        // Normal to Very high, left to right when side by side and top
        // to bottom in a column.
        let choices = [
            (96u16, gettext(locale, "Normal · 96 kbps")),
            (160, gettext(locale, "High · 160 kbps")),
            (320, gettext(locale, "Very high · 320 kbps")),
        ];
        let choice_gap = 6.0;
        let choices_width = choices
            .iter()
            .map(|(_, label)| theme::soft_button_width(ui, label))
            .sum::<f32>()
            + choice_gap * (choices.len() - 1) as f32;
        filtered_row_sized(
            ui,
            &palette,
            needle,
            &playback,
            &playback_rows[1],
            choices_width,
            |ui| {
                let mut choose = |ui: &mut egui::Ui, kbps: u16, label: &str| {
                    if theme::soft_button(ui, &palette, None, label, app.settings.bitrate == kbps)
                        .clicked()
                        && app.settings.bitrate != kbps
                    {
                        app.actions
                            .push(Action::Setting(SettingChange::Bitrate(kbps)));
                        playback_dirty = true;
                    }
                };
                if ui.available_width() >= choices_width {
                    // Laid right to left, so the last choice goes first.
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = choice_gap;
                        for (kbps, label) in choices.iter().rev() {
                            choose(ui, *kbps, label);
                        }
                    });
                } else {
                    // Too narrow even for a line of their own: a column.
                    ui.with_layout(Layout::top_down(Align::Max), |ui| {
                        ui.spacing_mut().item_spacing.y = choice_gap;
                        for (kbps, label) in &choices {
                            choose(ui, *kbps, label);
                        }
                    });
                }
            },
        );
        filtered_row(ui, &palette, needle, &playback, &playback_rows[2], |ui| {
            if setting_switch(
                app,
                ui,
                &palette,
                &normalize_volume,
                SettingSwitch::Normalisation,
            ) {
                playback_dirty = true;
            }
        });
        filtered_row(ui, &palette, needle, &playback, &playback_rows[3], |ui| {
            if setting_switch(app, ui, &palette, &autoplay, SettingSwitch::Autoplay) {
                playback_dirty = true;
            }
        });
        filtered_row(ui, &palette, needle, &playback, &playback_rows[4], |ui| {
            if setting_switch(app, ui, &palette, &gapless, SettingSwitch::Gapless) {
                playback_dirty = true;
            }
        });
        // The beat reading's waiting time, and Never. Moving the slider
        // turns the feature back on where it was left.
        filtered_row(ui, &palette, needle, &playback, &playback_rows[5], |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let never = gettext(locale, "Never");
                let off = app.settings.beat_key_after_secs.is_none();
                if theme::soft_button(ui, &palette, None, &never, off).changed() && !off {
                    app.actions
                        .push(Action::Setting(SettingChange::BeatKeyAfterSecs(None)));
                }
                let mut seconds = app.settings.beat_key_after_secs.unwrap_or(10);
                let moved = ui
                    .add_enabled_ui(!off, |ui| {
                        setting_slider(
                            ui,
                            &palette,
                            &mut seconds,
                            0..=60,
                            |slider| slider,
                            |value| value.suffix(" s"),
                        )
                        .changed()
                    })
                    .inner;
                if moved {
                    app.actions
                        .push(Action::Setting(SettingChange::BeatKeyAfterSecs(Some(
                            seconds,
                        ))));
                }
            });
        });
        if playback_rows[8].matches(needle, &playback) {
            subheading(ui, &palette, &soloist);
            super::soloist::show(app, ui);
        }
        ui.add_space(4.0);
        if built_in
            && (playback_dirty
                || playback_rows[6].matches(needle, &playback)
                || playback_rows[7].matches(needle, &playback))
        {
            ui.horizontal(|ui| {
                if playback_dirty {
                    if theme::pill_button(ui, &palette, &apply_playback, true).clicked() {
                        app.actions.push(Action::RestartEngine);
                        playback_dirty = false;
                    }
                    theme::subtle(ui, &palette, &apply_playback_note);
                } else {
                    theme::subtle(ui, &palette, &gettext(locale, "Playback settings applied."));
                }
            });
        }
    });
    view.playback_dirty = playback_dirty;
}

/// Equalizer: only the built-in player has one.
fn equalizer_section(app: &mut App, ui: &mut egui::Ui, view: &mut SettingsView<'_>) {
    let (palette, locale, needle) = (view.palette, view.locale, view.needle);
    let built_in = view.built_in;
    let equalizer = gettext(locale, "Equalizer");
    let equalizer_rows = [
        RowText::new(
            equalizer.clone(),
            gettext(
                locale,
                "A ten-band equalizer for playback on this computer. It does not affect other devices.",
            ),
        ),
        RowText::new(
            format!(
                "{} {} {} dB",
                gettext(locale, "Presets"),
                // Translators: a search keyword for the equalizer's preamplifier slider.
                gettext(locale, "Preamp"),
                // Translators: a search keyword for the equalizer's frequency band sliders.
                gettext(locale, "Bands"),
            ),
            crate::eq::PRESETS
                .iter()
                .map(|preset| preset.name)
                .chain(
                    app.settings
                        .eq_user_presets
                        .iter()
                        .map(|preset| preset.name.as_str()),
                )
                .chain([
                    // Translators: a search keyword for saving equalizer presets.
                    gettext(locale, "Save preset").as_ref(),
                ])
                .collect::<Vec<_>>()
                .join(" "),
        ),
    ];
    if !(built_in && section_matches(needle, &equalizer, &equalizer_rows)) {
        return;
    }
    view.any_visible = true;
    section(ui, &palette, &equalizer, |ui| {
        filtered_row(ui, &palette, needle, &equalizer, &equalizer_rows[0], |ui| {
            let mut on = app.settings.eq_on;
            if widgets::switch(ui, &palette, &equalizer, &mut on).changed() {
                app.actions.push(Action::ToggleEq);
            }
        });
        // The built-in presets, then the ones saved here (#702), which
        // carry their preamp too and are the current one when both match.
        let built_in = crate::eq::PRESETS.len();
        let user_presets = app.settings.eq_user_presets.clone();
        let names: Vec<(usize, &str)> = crate::eq::PRESETS
            .iter()
            .map(|preset| preset.name)
            .chain(user_presets.iter().map(|preset| preset.name.as_str()))
            .enumerate()
            .collect();
        let current_user = user_presets.iter().position(|preset| {
            preset.bands_db == app.settings.eq_bands_db
                && preset.preamp_db == app.settings.eq_preamp_db
        });
        let current = current_user
            .map(|index| built_in + index)
            .or_else(|| {
                crate::eq::PRESETS
                    .iter()
                    .position(|preset| preset.bands_db == app.settings.eq_bands_db)
            })
            .unwrap_or(usize::MAX);
        let eq_extra_visible = equalizer_rows[1].matches(needle, &equalizer);
        if eq_extra_visible {
            if let Some(picked) = widgets::chips(ui, &palette, &names, current) {
                app.actions.push(match picked.checked_sub(built_in) {
                    Some(user) => Action::ApplyUserEqPreset(user_presets[user].name.clone()),
                    None => Action::ApplyEqPreset(picked),
                });
            }
            ui.add_space(8.0);
            eq_preset_controls(
                app,
                ui,
                current_user.map(|index| user_presets[index].name.as_str()),
            );
            ui.add_space(10.0);
            eq_curve(ui, &palette, &crate::app::eq_settings(&app.settings));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let on = app.settings.eq_on;
                let mut preamp = app.settings.eq_preamp_db;
                if eq_slider(
                    ui,
                    &palette,
                    // Translators: short label under the equalizer's preamplifier slider.
                    &pgettext(locale, "equalizer", "Pre"),
                    &mut preamp,
                    on,
                ) {
                    app.actions.push(Action::SetEqPreamp(preamp));
                }
                for (band, hz) in crate::eq::BANDS.iter().enumerate() {
                    let mut gain = app.settings.eq_bands_db[band];
                    if eq_slider(ui, &palette, &hertz(*hz), &mut gain, on) {
                        app.actions.push(Action::SetEqBand(band, gain));
                    }
                }
            });
        }
    });
}

/// Downloads & files: what lands on disk, and where.
fn downloads_section(app: &mut App, ui: &mut egui::Ui, view: &mut SettingsView<'_>) {
    let (palette, locale, needle) = (view.palette, view.locale, view.needle);
    let built_in = view.built_in;
    let mut playback_dirty = view.playback_dirty;
    let open_folder = gettext(locale, "Open folder");
    let audio_cache = gettext(locale, "Audio cache");
    let downloads = gettext(locale, "Downloads & files");
    let drag_tray = gettext(locale, "Show downloads in the drag tray");
    let choose_folder = gettext(locale, "Choose folder");
    let folder_detail = match app.settings.download_folder() {
        Some(folder) => app.private_path(&folder),
        None => gettext(locale, "Music\\Siphon in your user folder.").into_owned(),
    };
    let audio_cache_detail = format!(
        "{} {}",
        gettext(locale, "Save downloaded audio for later playback."),
        gettext(locale, "Stored in {folder}")
            .replace("{folder}", &app.private_path(&app.dirs.audio_cache_dir())),
    );
    let downloads_rows = [
        RowText::new(gettext(locale, "Download folder"), folder_detail),
        RowText::new(
            gettext(locale, "Format"),
            gettext(
                locale,
                "The audio format new downloads are saved in: MP3, M4A, Opus, FLAC or WAV.",
            ),
        ),
        RowText::new(
            gettext(locale, "Quality"),
            gettext(
                locale,
                "The bitrate for lossy formats. FLAC and WAV keep their own quality.",
            ),
        ),
        RowText::new(
            drag_tray.clone(),
            gettext(
                locale,
                "Offer each finished file to the Siphon drag tray, to drop straight into your DAW.",
            ),
        ),
        RowText::new(gettext(locale, "Local files"), local_files_detail(app)).when(built_in),
        RowText::new(audio_cache.clone(), audio_cache_detail).when(built_in),
        RowText::new(
            gettext(locale, "Artwork cache"),
            // Translators: {folder} is the path of a cache folder.
            gettext(locale, "Stored in {folder}")
                .replace("{folder}", &app.private_path(&app.dirs.art_cache_dir())),
        ),
        RowText::new(
            gettext(locale, "Play history"),
            gettext(
                locale,
                // Translators: {file} is the path of the play history file.
                "Tracks played here are stored in {file}. This file is never uploaded.",
            )
            .replace("{file}", &app.private_path(&app.dirs.history_file())),
        ),
        RowText::new(
            gettext(locale, "Sign-in"),
            gettext(
                locale,
                "Sign-ins are saved in the system credential store when available.",
            ),
        ),
    ];
    if !section_matches(needle, &downloads, &downloads_rows) {
        return;
    }
    view.any_visible = true;
    section(ui, &palette, &downloads, |ui| {
        let folder_width = theme::soft_button_width(ui, &choose_folder) + 16.0;
        filtered_row_sized(
            ui,
            &palette,
            needle,
            &downloads,
            &downloads_rows[0],
            folder_width,
            |ui| {
                if theme::pill_button(ui, &palette, &choose_folder, false).clicked() {
                    app.actions.push(Action::ChooseDownloadFolder);
                }
            },
        );
        let format_labels = [
            ("mp3", "MP3"),
            ("m4a", "M4A"),
            ("opus", "Opus"),
            ("flac", "FLAC"),
            ("wav", "WAV"),
        ];
        let quality_labels = [
            ("320", "320 kbps"),
            ("256", "256 kbps"),
            ("192", "192 kbps"),
            ("128", "128 kbps"),
        ];
        let current_format = app.settings.download_format().to_owned();
        let current_quality = app.settings.download_quality().to_owned();
        let choice_gap = 6.0;
        let format_width = format_labels
            .iter()
            .map(|(_, label)| theme::soft_button_width(ui, label))
            .sum::<f32>()
            + choice_gap * (format_labels.len() - 1) as f32;
        filtered_row_sized(
            ui,
            &palette,
            needle,
            &downloads,
            &downloads_rows[1],
            format_width,
            |ui| {
                ui.spacing_mut().item_spacing.x = choice_gap;
                // The control area lays out right to left.
                for (value, label) in format_labels.iter().rev() {
                    if theme::soft_button(ui, &palette, None, label, current_format == *value)
                        .clicked()
                        && current_format != *value
                    {
                        app.actions
                            .push(Action::Setting(SettingChange::DownloadFormat(
                                (*value).into(),
                            )));
                    }
                }
            },
        );
        let quality_width = quality_labels
            .iter()
            .map(|(_, label)| theme::soft_button_width(ui, label))
            .sum::<f32>()
            + choice_gap * (quality_labels.len() - 1) as f32;
        filtered_row_sized(
            ui,
            &palette,
            needle,
            &downloads,
            &downloads_rows[2],
            quality_width,
            |ui| {
                ui.spacing_mut().item_spacing.x = choice_gap;
                for (value, label) in quality_labels.iter().rev() {
                    if theme::soft_button(ui, &palette, None, label, current_quality == *value)
                        .clicked()
                        && current_quality != *value
                    {
                        app.actions
                            .push(Action::Setting(SettingChange::DownloadQuality(
                                (*value).into(),
                            )));
                    }
                }
            },
        );
        filtered_row(ui, &palette, needle, &downloads, &downloads_rows[3], |ui| {
            setting_switch(app, ui, &palette, &drag_tray, SettingSwitch::DownloadTray);
        });
        let remove_folder = gettext(locale, "Remove");
        let has_folder = app.settings.local_files_folder().is_some();
        // Pill buttons are a little wider than soft ones; the open
        // button carries an icon. Narrow windows put them under the text.
        let pill_width = |label: &str| theme::soft_button_width(ui, label) + 16.0;
        let folder_controls_width = pill_width(&choose_folder)
            + if has_folder {
                pill_width(&remove_folder)
                    + theme::soft_button_width(ui, &open_folder)
                    + 22.0
                    + 12.0
            } else {
                0.0
            };
        filtered_row_sized(
            ui,
            &palette,
            needle,
            &downloads,
            &downloads_rows[4],
            folder_controls_width,
            |ui| {
                // The control area lays out right-to-left: add the rightmost item first.
                ui.spacing_mut().item_spacing.x = 6.0;
                if has_folder {
                    if theme::pill_button(ui, &palette, &remove_folder, false).clicked() {
                        app.actions.push(Action::ForgetLocalFilesFolder);
                    }
                    if theme::soft_button(
                        ui,
                        &palette,
                        Some(Icon::ExternalLink),
                        &open_folder,
                        false,
                    )
                    .clicked()
                    {
                        app.actions.push(Action::OpenLocalFilesFolder);
                    }
                }
                if theme::pill_button(ui, &palette, &choose_folder, false).clicked() {
                    app.actions.push(Action::ChooseLocalFilesFolder);
                }
            },
        );
        filtered_row(ui, &palette, needle, &downloads, &downloads_rows[5], |ui| {
            // The control area lays out right-to-left: add the rightmost item first.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if setting_switch(app, ui, &palette, &audio_cache, SettingSwitch::AudioCache) {
                    playback_dirty = true;
                }
                if app.settings.audio_cache {
                    ui.add_space(6.0);
                    for (mb, label) in [(4096u64, "4 GB"), (1024, "1 GB"), (512, "512 MB")] {
                        if theme::soft_button(
                            ui,
                            &palette,
                            None,
                            label,
                            app.settings.audio_cache_mb == mb,
                        )
                        .clicked()
                            && app.settings.audio_cache_mb != mb
                        {
                            app.actions
                                .push(Action::Setting(SettingChange::AudioCacheMb(mb)));
                            playback_dirty = true;
                        }
                    }
                }
            });
        });
        filtered_row(ui, &palette, needle, &downloads, &downloads_rows[6], |ui| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Trash),
                &gettext(locale, "Clear artwork"),
                false,
            )
            .clicked()
            {
                app.actions.push(Action::ClearArtCache);
            }
        });
        filtered_row(ui, &palette, needle, &downloads, &downloads_rows[7], |ui| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Trash),
                &gettext(locale, "Clear history"),
                false,
            )
            .clicked()
            {
                app.actions.push(Action::ClearPlayHistory);
            }
        });
        filtered_row(ui, &palette, needle, &downloads, &downloads_rows[8], |_| {});
    });
    view.playback_dirty = playback_dirty;
}

/// Appearance: how the window looks.
fn appearance_section(app: &mut App, ui: &mut egui::Ui, view: &mut SettingsView<'_>) {
    let (palette, locale, needle) = (view.palette, view.locale, view.needle);
    let appearance = gettext(locale, "Appearance");
    let theme_title = gettext(locale, "Theme");
    let theme_guide = gettext(locale, "How to make a theme");
    let themes_folder = gettext(locale, "Open themes folder");
    let accent_from_art = gettext(locale, "Colour from album art");
    let sidebar_compact = gettext(locale, "Compact library sidebar");
    let tracklist_compact = gettext(locale, "Compact track list");
    let middle_click = gettext(locale, "Middle-click autoscroll");
    let custom_titlebar = gettext(locale, "Custom title bar");
    let show_custom_titlebar = cfg!(target_os = "linux") || app.windows_controls_visible();
    // Follow system's own light and dark palettes. Omarchy's palette already
    // follows the desktop, so they are offered only without it.
    let show_pair = app.settings.custom_theme.is_none()
        && app.settings.theme == ThemeChoice::System
        && !app.custom_themes.follows_omarchy();
    let pair_row = |base: fastframe_theme::Base| {
        let (title, usage) = match base {
            fastframe_theme::Base::Light => (
                gettext(locale, "Light mode theme"),
                gettext(
                    locale,
                    "Used while your computer is in light mode. Only light themes are listed.",
                ),
            ),
            fastframe_theme::Base::Dark => (
                gettext(locale, "Dark mode theme"),
                gettext(
                    locale,
                    "Used while your computer is in dark mode. Only dark themes are listed.",
                ),
            ),
        };
        let detail = theme::pair_detail(&app.custom_themes, locale, &app.settings.theme_pair, base);
        RowText::new(title, if detail.is_empty() { usage } else { detail }).when(show_pair)
    };
    let appearance_rows = [
        RowText::new(theme_title.clone(), {
            let detail = theme::catalog_detail(
                &app.custom_themes,
                locale,
                app.settings.custom_theme.as_deref(),
            );
            if !detail.is_empty() {
                detail
            } else if app.custom_themes.follows_omarchy() {
                gettext(locale, "Follow system uses your Omarchy colours.")
            } else {
                gettext(
                    locale,
                    "Follow system uses your desktop's light or dark appearance.",
                )
            }
        }),
        pair_row(fastframe_theme::Base::Light),
        pair_row(fastframe_theme::Base::Dark),
        RowText::new(
            accent_from_art.clone(),
            gettext(
                locale,
                "Use the current cover's colour on pages and the player bar.",
            ),
        ),
        RowText::new(
            sidebar_compact.clone(),
            gettext(locale, "Show names without covers in the sidebar."),
        ),
        RowText::new(
            tracklist_compact.clone(),
            gettext(locale, "Show each track on one line without a cover."),
        ),
        RowText::new(
            gettext(locale, "Interface zoom"),
            super::keys::platform_shortcut(
                &gettext(
                    locale,
                    "Ctrl+Plus and Ctrl+Minus work anywhere; Ctrl+0 resets.",
                ),
                &gettext(
                    locale,
                    "Cmd+Plus and Cmd+Minus work anywhere; Cmd+0 resets.",
                ),
            )
            .to_owned(),
        ),
        RowText::new(
            middle_click.clone(),
            gettext(
                locale,
                "Middle-click a list, then move the pointer to scroll it. Off by default, because a middle click usually pastes on Linux.",
            ),
        )
        .when(cfg!(target_os = "linux")),
        RowText::new(
            custom_titlebar.clone(),
            gettext(
                locale,
                "Draw Encore's own title bar and window buttons instead of the desktop's.",
            ),
        )
        .when(show_custom_titlebar),
        RowText::new(
            gettext(locale, "Reduce motion"),
            gettext(locale, "Keep animations to a minimum, even if Windows allows them."),
        ),
    ];
    if !section_matches(needle, &appearance, &appearance_rows) {
        return;
    }
    view.any_visible = true;
    section(ui, &palette, &appearance, |ui| {
        // Wide enough for the theme's two buttons side by side.
        let theme_buttons_width = theme::soft_button_width(ui, &theme_guide)
            + theme::soft_button_width(ui, &themes_folder)
            + 6.0;
        filtered_row_sized(
            ui,
            &palette,
            needle,
            &appearance,
            &appearance_rows[0],
            theme_buttons_width,
            |ui| {
                ui.with_layout(Layout::top_down(Align::Max), |ui| {
                    let selected = app
                        .settings
                        .custom_theme
                        .as_deref()
                        .map(|filename| fastframe_theme::display_name(filename).into())
                        .unwrap_or_else(|| app.settings.theme.label(locale));
                    let response = egui::ComboBox::from_id_salt("appearance_theme")
                        .selected_text(selected.as_ref())
                        .width(200.0_f32.min(ui.available_width()))
                        .show_ui(ui, |ui| {
                            for choice in ThemeChoice::ALL {
                                if ui
                                    .selectable_label(
                                        app.settings.custom_theme.is_none()
                                            && app.settings.theme == choice,
                                        choice.label(locale).as_ref(),
                                    )
                                    .clicked()
                                {
                                    app.actions.push(Action::SetTheme(choice));
                                }
                            }
                            if app.custom_themes.picker_themes().next().is_some() {
                                ui.separator();
                            }
                            for theme in app.custom_themes.picker_themes() {
                                if ui
                                    .selectable_label(
                                        app.settings.custom_theme.as_deref()
                                            == Some(theme.filename.as_str()),
                                        fastframe_theme::display_name(&theme.filename),
                                    )
                                    .clicked()
                                {
                                    app.actions
                                        .push(Action::SetCustomTheme(theme.filename.clone()));
                                }
                            }
                        });
                    response.response.widget_info(|| {
                        let mut info = egui::WidgetInfo::labeled(
                            egui::WidgetType::ComboBox,
                            ui.is_enabled(),
                            theme_title.as_ref(),
                        );
                        info.current_text_value = Some(selected.to_string());
                        info
                    });
                    // The guide to writing a theme sits beside the folder
                    // it goes in, and above it when both do not fit.
                    let (guide, folder) = (&theme_guide, &themes_folder);
                    let gap = 6.0;
                    let mut buttons = |ui: &mut egui::Ui| {
                        if theme::soft_button(ui, &palette, Some(Icon::Globe), guide, false)
                            .clicked()
                        {
                            app.actions.push(Action::OpenUrl(THEMES_GUIDE_URL.into()));
                        }
                        if theme::soft_button(ui, &palette, Some(Icon::ExternalLink), folder, false)
                            .clicked()
                        {
                            app.actions.push(Action::OpenThemesFolder);
                        }
                    };
                    let both = theme::soft_button_width(ui, guide)
                        + theme::soft_button_width(ui, folder)
                        + gap;
                    if ui.available_width() >= both {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            buttons(ui);
                        });
                    } else {
                        ui.spacing_mut().item_spacing.y = gap;
                        buttons(ui);
                    }
                });
            },
        );
        for (row, base) in [
            (&appearance_rows[1], fastframe_theme::Base::Light),
            (&appearance_rows[2], fastframe_theme::Base::Dark),
        ] {
            filtered_row(ui, &palette, needle, &appearance, row, |ui| {
                pair_picker(app, ui, base, &row.title);
            });
        }
        filtered_row(
            ui,
            &palette,
            needle,
            &appearance,
            &appearance_rows[3],
            |ui| {
                setting_switch(
                    app,
                    ui,
                    &palette,
                    &accent_from_art,
                    SettingSwitch::AccentFromArt,
                );
            },
        );
        filtered_row(
            ui,
            &palette,
            needle,
            &appearance,
            &appearance_rows[4],
            |ui| {
                setting_switch(
                    app,
                    ui,
                    &palette,
                    &sidebar_compact,
                    SettingSwitch::SidebarCompact,
                );
            },
        );
        filtered_row(
            ui,
            &palette,
            needle,
            &appearance,
            &appearance_rows[5],
            |ui| {
                setting_switch(
                    app,
                    ui,
                    &palette,
                    &tracklist_compact,
                    SettingSwitch::TracklistCompact,
                );
            },
        );
        filtered_row(
            ui,
            &palette,
            needle,
            &appearance,
            &appearance_rows[6],
            |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let mut zoom = app.settings.zoom;
                    if theme::soft_button(ui, &palette, None, "+", false).clicked() {
                        zoom = (zoom + 0.1).min(2.5);
                    }
                    theme::text(
                        ui,
                        format!("{:.0}%", zoom * 100.0),
                        theme::medium(13.5),
                        palette.text,
                    );
                    if theme::soft_button(ui, &palette, None, "-", false).clicked() {
                        zoom = (zoom - 0.1).max(0.5);
                    }
                    if (zoom - app.settings.zoom).abs() > 0.001 {
                        app.actions.push(Action::Setting(SettingChange::Zoom(zoom)));
                    }
                });
            },
        );
        if cfg!(target_os = "linux") {
            filtered_row(
                ui,
                &palette,
                needle,
                &appearance,
                &appearance_rows[7],
                |ui| {
                    setting_switch(
                        app,
                        ui,
                        &palette,
                        &middle_click,
                        SettingSwitch::MiddleClickAutoscroll,
                    );
                },
            );
        }
        if show_custom_titlebar {
            filtered_row(
                ui,
                &palette,
                needle,
                &appearance,
                &appearance_rows[8],
                |ui| {
                    let mut custom = app.settings.custom_titlebar;
                    if widgets::switch(ui, &palette, &custom_titlebar, &mut custom).changed() {
                        app.actions.push(Action::SetCustomTitlebar(custom));
                    }
                },
            );
        }
        filtered_row(
            ui,
            &palette,
            needle,
            &appearance,
            &appearance_rows[9],
            |ui| {
                let label = gettext(locale, "Reduce motion");
                setting_switch(app, ui, &palette, &label, SettingSwitch::ReduceMotion);
            },
        );
    });
}

/// Privacy: what other people can see.
fn privacy_section(app: &mut App, ui: &mut egui::Ui, view: &mut SettingsView<'_>) {
    let (palette, locale, needle) = (view.palette, view.locale, view.needle);
    let discord_presence = gettext(locale, "Show what I'm playing on Discord");
    let privacy = gettext(locale, "Privacy");
    let streamer = gettext(locale, "Streamer mode");
    let privacy_rows = [
        RowText::new(
            streamer.clone(),
            gettext(
                locale,
                "Hide your Client ID, account names, invite codes and device names, so they don't show on a stream.",
            ),
        ),
        RowText::new(
            discord_presence.clone(),
            gettext(
                locale,
                "While Discord is open, your profile shows your song. Songs from private SoundCloud links stay hidden.",
            ),
        ),
    ];
    if !section_matches(needle, &privacy, &privacy_rows) {
        return;
    }
    view.any_visible = true;
    section(ui, &palette, &privacy, |ui| {
        filtered_row(ui, &palette, needle, &privacy, &privacy_rows[0], |ui| {
            setting_switch(app, ui, &palette, &streamer, SettingSwitch::StreamerMode);
        });
        filtered_row(ui, &palette, needle, &privacy, &privacy_rows[1], |ui| {
            let mut shown = app.settings.discord_presence;
            if widgets::switch(ui, &palette, &discord_presence, &mut shown).changed() {
                app.actions.push(Action::SetDiscordPresence(shown));
            }
        });
    });
}

/// Network: the proxy every request goes through.
fn network_section(app: &mut App, ui: &mut egui::Ui, view: &mut SettingsView<'_>) {
    let (palette, locale, needle) = (view.palette, view.locale, view.needle);
    let mut proxy_dirty = view.proxy_dirty;
    let network = gettext(locale, "Network");
    let proxy = gettext(locale, "Proxy");
    let proxy_rows = [RowText::new(
        proxy,
        format!(
            "{} {}",
            gettext(locale, "Mode, host, port, username and password"),
            gettext(
                locale,
                "Off, System, HTTP or SOCKS5 proxy for network requests.",
            ),
        ),
    )];
    if !section_matches(needle, &network, &proxy_rows) {
        return;
    }
    view.any_visible = true;
    ui.push_id("proxy-settings", |ui| {
        section(ui, &palette, &network, |ui| {
            widgets::setting_row(
                ui,
                &palette,
                &pgettext(locale, "proxy", "Mode"),
                &gettext(
                    locale,
                    "Off ignores environment variables. System uses them, and the OS proxy on macOS and Windows.",
                ),
                |_| {},
            );
            // The row's control slot is right-to-left and too narrow for four
            // choices; they sit on this line so they read Off, System, HTTP, SOCKS5.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for choice in ProxyMode::ALL {
                    if theme::soft_button(
                        ui,
                        &palette,
                        None,
                        &choice.label(locale),
                        app.settings.proxy_mode == choice,
                    )
                    .clicked()
                        && app.settings.proxy_mode != choice
                    {
                        // The mode goes first, so Apply below reads it.
                        app.actions
                            .push(Action::Setting(SettingChange::ProxyMode(choice)));
                        app.actions.push(Action::ProxyEdited);
                        if choice.is_manual() {
                            proxy_dirty = true;
                        } else {
                            proxy_dirty = false;
                            app.actions.push(Action::ApplyProxy);
                        }
                    }
                }
            });
            ui.add_space(10.0);
            if app.settings.proxy_mode.is_manual() {
                let mut form = ProxyForm {
                    host: app.settings.proxy_host.clone(),
                    port: app.settings.proxy_port.clone(),
                    username: app.settings.proxy_username.clone(),
                    password: app.settings.proxy_password.clone(),
                };
                if widgets::proxy_manual_form(
                    ui,
                    &palette,
                    app.locale,
                    &mut form.host,
                    &mut form.port,
                    &mut form.username,
                    &mut form.password,
                ) {
                    app.actions
                        .push(Action::Setting(SettingChange::ProxyForm(form)));
                    app.actions.push(Action::ProxyEdited);
                    proxy_dirty = true;
                }
                ui.add_space(6.0);
                widgets::proxy_scope_note(ui, &palette, app.locale, app.settings.proxy_mode);
                ui.add_space(10.0);
            }
            if app.settings.proxy_mode.is_manual() {
                ui.horizontal(|ui| {
                    if theme::pill_button(ui, &palette, &gettext(locale, "Apply settings"), true)
                        .clicked()
                    {
                        app.actions.push(Action::ApplyProxy);
                        if app.settings.proxy_config().is_ok() {
                            proxy_dirty = false;
                        }
                    }
                });
            } else {
                theme::subtle(
                    ui,
                    &palette,
                    &match app.settings.proxy_mode {
                        ProxyMode::Off => gettext(locale, "Not using a proxy."),
                        ProxyMode::System => gettext(locale, "Using the system proxy."),
                        ProxyMode::Http | ProxyMode::Socks => "".into(),
                    },
                );
            }
        });
    });
    view.proxy_dirty = proxy_dirty;
}

/// Updates: the checks, and what a new version brings.
fn updates_section(app: &mut App, ui: &mut egui::Ui, view: &mut SettingsView<'_>) {
    let (palette, locale, needle) = (view.palette, view.locale, view.needle);
    let update_checks = gettext(locale, "Automatic update checks");
    let download_updates = gettext(locale, "Download updates automatically");
    let updates = gettext(locale, "Updates");
    let check_for_updates = gettext(locale, "Check for updates");
    let checking = gettext(locale, "Checking…");
    let release_notes = gettext(locale, "Release notes");
    let updates_rows = [
        RowText::new(
            update_checks.clone(),
            gettext(
                locale,
                "Checks GitHub once a day. No personal data is sent.",
            ),
        ),
        RowText::new(
            download_updates.clone(),
            gettext(
                locale,
                "Downloads in the background. You choose when to restart.",
            ),
        ),
        RowText::new(
            check_for_updates.clone(),
            gettext(locale, "Look for a newer version of Encore now."),
        ),
        RowText::new(
            release_notes.clone(),
            gettext(locale, "What changed in each version."),
        ),
    ];
    if !section_matches(needle, &updates, &updates_rows) {
        return;
    }
    view.any_visible = true;
    section(ui, &palette, &updates, |ui| {
        filtered_row(ui, &palette, needle, &updates, &updates_rows[0], |ui| {
            setting_switch(
                app,
                ui,
                &palette,
                &update_checks,
                SettingSwitch::CheckForUpdates,
            );
        });
        filtered_row(ui, &palette, needle, &updates, &updates_rows[1], |ui| {
            setting_switch(
                app,
                ui,
                &palette,
                &download_updates,
                SettingSwitch::DownloadUpdatesAutomatically,
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(8.0);
            let check_label = if app.updates.checking {
                &checking
            } else {
                &check_for_updates
            };
            if updates_rows[2].matches(needle, &updates)
                && theme::soft_button(ui, &palette, Some(Icon::Refresh), check_label, false)
                    .clicked()
                && !app.updates.checking
            {
                app.actions.push(Action::CheckForUpdates);
            }
            if updates_rows[3].matches(needle, &updates)
                && theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::ExternalLink),
                    &release_notes,
                    false,
                )
                .clicked()
            {
                app.actions
                    .push(Action::OpenUrl(RELEASE_NOTES_URL.to_owned()));
            }
        });
    });
}

/// About: what this is, and where its code lives.
fn about_section(app: &mut App, ui: &mut egui::Ui, view: &mut SettingsView<'_>) {
    let (palette, locale, needle) = (view.palette, view.locale, view.needle);
    let about = gettext(locale, "About");
    let built_with = gettext(
        locale,
        "Built with Rust, egui, and librespot. Not affiliated with Spotify.",
    );
    let keyboard_shortcuts = gettext(locale, "Keyboard shortcuts");
    let source_code = gettext(locale, "Source code");
    let about_rows = [
        RowText::new(
            format!("{} {}", crate::brand::FULL_NAME, env!("CARGO_PKG_VERSION")),
            built_with.clone(),
        ),
        RowText::new(
            keyboard_shortcuts.clone(),
            gettext(locale, "See every shortcut Encore listens for."),
        ),
        RowText::new(
            source_code.clone(),
            gettext(locale, "Encore's code on GitHub."),
        ),
    ];
    if !section_matches(needle, &about, &about_rows) {
        return;
    }
    view.any_visible = true;
    section(ui, &palette, &about, |ui| {
        ui.horizontal(|ui| {
            let (logo, _) = ui.allocate_exact_size(Vec2::splat(44.0), egui::Sense::hover());
            theme::logo(ui, logo.center(), 40.0);
            ui.vertical(|ui| {
                theme::text(
                    ui,
                    format!("Encore {}", env!("CARGO_PKG_VERSION")),
                    theme::semibold(15.0),
                    palette.text,
                );
                theme::text(
                    ui,
                    built_with.as_ref(),
                    theme::regular(13.0),
                    palette.secondary,
                );
            });
        });
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(8.0);
            if about_rows[1].matches(needle, &about)
                && theme::soft_button(ui, &palette, Some(Icon::Info), &keyboard_shortcuts, false)
                    .clicked()
            {
                app.actions.push(Action::ShowDialog(Dialog::Shortcuts));
            }
            if about_rows[2].matches(needle, &about)
                && theme::soft_button(ui, &palette, Some(Icon::ExternalLink), &source_code, false)
                    .clicked()
            {
                ui.ctx()
                    .open_url(egui::OpenUrl::new_tab(env!("CARGO_PKG_REPOSITORY")));
            }
        });
        ui.add_space(14.0);
        if widgets::credit(ui, &palette, locale) {
            app.actions
                .push(Action::OpenUrl(widgets::AUTHOR_URL.to_owned()));
        }
    });
}

/// The choices for starting with the computer, left to right when side by
/// side and top to bottom in a column.
fn start_with_computer_choices(
    locale: crate::i18n::Locale,
) -> [(
    Option<fastframe_autostart::Start>,
    std::borrow::Cow<'static, str>,
); 3] {
    use fastframe_autostart::Start;
    [
        (None, pgettext(locale, "start with your computer", "Off")),
        (Some(Start::Window), gettext(locale, "With the window")),
        (
            Some(Start::Hidden),
            if cfg!(target_os = "macos") {
                gettext(locale, "In the menu bar")
            } else {
                gettext(locale, "In the tray")
            },
        ),
    ]
}

/// What the row says under its title: how to finish a registration the
/// system holds for approval, why a start in the tray opens the window
/// while nothing keeps Siphon there, or what the choices do.
fn start_with_computer_detail(
    locale: crate::i18n::Locale,
    state: Option<fastframe_autostart::State>,
    choice: Option<fastframe_autostart::Start>,
    keeps_running: bool,
) -> std::borrow::Cow<'static, str> {
    use fastframe_autostart::{Start, State};
    if matches!(state, Some(State::NeedsApproval(_))) && choice.is_some() {
        gettext(
            locale,
            "Allow Encore in System Settings, General, Login Items.",
        )
    } else if choice == Some(Start::Hidden) && !keeps_running {
        if cfg!(target_os = "macos") {
            gettext(
                locale,
                "Starting in the menu bar needs Keep music playing when the window closes. Until then, the window opens.",
            )
        } else {
            gettext(
                locale,
                "Starting in the tray needs Keep music playing when the window closes. Until then, the window opens.",
            )
        }
    } else if cfg!(target_os = "macos") {
        gettext(
            locale,
            "Open Encore when you log in, with its window or in the menu bar.",
        )
    } else {
        gettext(
            locale,
            "Open Encore when you log in, with its window or in the tray.",
        )
    }
}

fn start_with_computer_row(
    app: &mut App,
    ui: &mut egui::Ui,
    palette: &Palette,
    needle: &str,
    section: &str,
    row: &RowText<'_>,
    current: Option<fastframe_autostart::Start>,
) {
    let choices = start_with_computer_choices(app.locale);
    let gap = 6.0;
    let width = choices
        .iter()
        .map(|(_, label)| theme::soft_button_width(ui, label))
        .sum::<f32>()
        + gap * (choices.len() - 1) as f32;
    filtered_row_sized(ui, palette, needle, section, row, width, |ui| {
        let mut choose =
            |ui: &mut egui::Ui, start: Option<fastframe_autostart::Start>, label: &str| {
                if theme::soft_button(ui, palette, None, label, current == start).clicked()
                    && current != start
                {
                    app.actions.push(Action::SetStartWithComputer(start));
                }
            };
        if ui.available_width() >= width {
            // Laid right to left, so the last choice goes first.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (start, label) in choices.iter().rev() {
                    choose(ui, *start, label);
                }
            });
        } else {
            ui.with_layout(Layout::top_down(Align::Max), |ui| {
                ui.spacing_mut().item_spacing.y = gap;
                for (start, label) in &choices {
                    choose(ui, *start, label);
                }
            });
        }
    });
}

/// A band's frequency the short way: 60, 170, 1K, 16K.
/// The interface language: System first, then each language by its own name,
/// so a reader can find theirs whatever language the app is showing.
/// Follow system's palette for light or dark mode: Siphon's own, or a
/// palette file of that base.
fn pair_picker(app: &mut App, ui: &mut egui::Ui, base: fastframe_theme::Base, name: &str) {
    let locale = app.locale;
    let own = match base {
        fastframe_theme::Base::Light => ThemeChoice::Light,
        fastframe_theme::Base::Dark => ThemeChoice::Dark,
    }
    .label(locale);
    let current = app.settings.theme_pair.filename(base).map(str::to_owned);
    let selected = current.as_deref().map_or_else(
        || own.clone(),
        |filename| fastframe_theme::display_name(filename).to_owned().into(),
    );
    let salt = match base {
        fastframe_theme::Base::Light => "appearance_light_theme",
        fastframe_theme::Base::Dark => "appearance_dark_theme",
    };
    let response = egui::ComboBox::from_id_salt(salt)
        .selected_text(selected.as_ref())
        .width(200.0_f32.min(ui.available_width()))
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(current.is_none(), own.as_ref())
                .clicked()
                && current.is_some()
            {
                app.actions.push(Action::SetPairTheme(base, None));
            }
            let mut themes = app.custom_themes.pair_themes(base).peekable();
            if themes.peek().is_some() {
                ui.separator();
            }
            for theme in themes {
                let chosen = current.as_deref() == Some(theme.filename.as_str());
                if ui
                    .selectable_label(chosen, fastframe_theme::display_name(&theme.filename))
                    .clicked()
                    && !chosen
                {
                    app.actions
                        .push(Action::SetPairTheme(base, Some(theme.filename.clone())));
                }
            }
        });
    response.response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, ui.is_enabled(), name);
        info.current_text_value = Some(selected.to_string());
        info
    });
}

fn hertz(hz: f32) -> String {
    if hz >= 1000.0 {
        format!("{}K", (hz / 1000.0).round() as u32)
    } else {
        format!("{}", hz.round() as u32)
    }
}

/// One vertical slider in the app's own style: the track filled from
/// 0 dB, the handle in the middle when flat, a double-click to put it
/// back there. Returns whether it moved.
fn eq_slider(ui: &mut egui::Ui, palette: &Palette, label: &str, value: &mut f32, on: bool) -> bool {
    use egui::{Rect, Stroke, pos2, vec2};
    let range = crate::eq::RANGE_DB;
    ui.vertical(|ui| {
        let (rect, response) =
            ui.allocate_exact_size(vec2(30.0, 118.0), egui::Sense::click_and_drag());
        let track = Rect::from_center_size(rect.center(), vec2(4.0, rect.height() - 20.0));
        let y_of = |db: f32| track.bottom() - (db + range) / (2.0 * range) * track.height();
        let mut changed = false;
        if response.double_clicked() {
            *value = 0.0;
            changed = true;
        } else if (response.dragged() || response.clicked())
            && let Some(pos) = response.interact_pointer_pos()
        {
            let db = (track.bottom() - pos.y) / track.height() * 2.0 * range - range;
            let db = (db.clamp(-range, range) * 10.0).round() / 10.0;
            if db != *value {
                *value = db;
                changed = true;
            }
        }
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            painter.rect_filled(track, 2.0, palette.surface_active);
            let fill = if on { palette.accent } else { palette.dim };
            let (top, bottom) = (y_of(value.max(0.0)), y_of(value.min(0.0)));
            painter.rect_filled(
                Rect::from_min_max(pos2(track.left(), top), pos2(track.right(), bottom)),
                2.0,
                fill,
            );
            painter.hline(
                (track.left() - 3.0)..=(track.right() + 3.0),
                y_of(0.0),
                Stroke::new(1.0, palette.dim),
            );
            let handle = pos2(track.center().x, y_of(*value));
            painter.circle_filled(handle, 7.0, palette.text);
            if response.hovered() || response.dragged() {
                painter.text(
                    pos2(track.center().x, rect.top() + 2.0),
                    egui::Align2::CENTER_TOP,
                    format!("{value:+.1}"),
                    theme::regular(11.0),
                    palette.secondary,
                );
            }
        }
        theme::text(ui, label, theme::regular(11.5), palette.secondary);
        changed
    })
    .inner
}

/// The equalizer's response over the audible range, the bands marked on
/// it: the shape says what a row of numbers cannot.
fn eq_curve(ui: &mut egui::Ui, palette: &Palette, settings: &crate::eq::EqSettings) {
    use egui::{Shape, Stroke, pos2, vec2};
    let width = ui.available_width().min(720.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 120.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, theme::RADIUS as f32, palette.surface);
    let plot = rect.shrink2(vec2(10.0, 12.0));
    let (low, high) = (20f32.log10(), 20_000f32.log10());
    let x_of = |hz: f32| plot.left() + (hz.log10() - low) / (high - low) * plot.width();
    let y_of = |db: f32| {
        plot.center().y
            - db.clamp(-crate::eq::RANGE_DB, crate::eq::RANGE_DB) / crate::eq::RANGE_DB
                * plot.height()
                / 2.0
    };
    for db in [-12.0, -6.0, 0.0, 6.0, 12.0] {
        let color = if db == 0.0 {
            palette.dim
        } else {
            palette.outline
        };
        painter.hline(plot.x_range(), y_of(db), Stroke::new(1.0, color));
    }
    for hz in crate::eq::BANDS {
        painter.vline(x_of(hz), plot.y_range(), Stroke::new(1.0, palette.outline));
    }
    let curve = settings.curve();
    let points: Vec<egui::Pos2> = (0..=240)
        .map(|step| {
            let t = step as f32 / 240.0;
            let hz = 10f32.powf(low + t * (high - low));
            pos2(plot.left() + t * plot.width(), y_of(curve.db_at(hz)))
        })
        .collect();
    let color = if settings.on {
        palette.accent
    } else {
        palette.dim
    };
    painter.add(Shape::line(points, Stroke::new(2.0, color)));
    for (hz, db) in crate::eq::BANDS.iter().zip(settings.bands_db) {
        painter.circle_filled(pos2(x_of(*hz), y_of(db + settings.preamp_db)), 3.0, color);
    }
}

#[cfg(test)]
mod tests {
    use super::{RELEASE_NOTES_URL, RowText, row_matches, section_matches};

    /// macOS has a menu bar where Linux and Windows have a tray, and the
    /// start-up choices say so (#1006).
    #[test]
    fn starting_hidden_names_the_menu_bar_on_macos_and_the_tray_elsewhere() {
        use fastframe_autostart::{Start, State};
        let locale = crate::i18n::Locale::English;
        let [_, _, (_, hidden)] = super::start_with_computer_choices(locale);
        let texts = [
            hidden.into_owned(),
            super::start_with_computer_detail(
                locale,
                Some(State::On(Start::Hidden)),
                Some(Start::Hidden),
                false,
            )
            .into_owned(),
            super::start_with_computer_detail(locale, Some(State::Off), None, true).into_owned(),
        ];
        for text in texts {
            if cfg!(target_os = "macos") {
                assert!(
                    text.contains("menu bar") && !text.contains("tray"),
                    "{text}"
                );
            } else {
                assert!(
                    text.contains("tray") && !text.contains("menu bar"),
                    "{text}"
                );
            }
        }
    }

    /// Save preset saves the typed name, and the saved preset in use offers
    /// its Delete (#702).
    #[test]
    fn equalizer_preset_controls_save_and_delete_by_name() {
        use crate::model::Action;
        use egui::accesskit::{Action as AccessibleAction, ActionRequest, TreeId};
        let root = crate::test_dirs::temp_dir().join(format!(
            "spotifast-eq-presets-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let mut app = crate::app::App::new(
            &crate::backend::Waker::default(),
            crate::paths::AppDirs {
                config: root.join("config"),
                state: root.join("state"),
                cache: root.join("cache"),
            },
            crate::settings::Settings::default(),
            crate::app::AppOptions {
                media_controls: false,
                restore_sign_in: false,
                tray: false,
                autostart: false,
            },
        );
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::theme::install(&ctx);
        let frame = |app: &mut crate::app::App, current: Option<&str>, events| {
            app.actions.clear();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| super::eq_preset_controls(app, ui, current),
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let click = |tree: &egui::accesskit::TreeUpdate, label: &str| {
            let (id, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label))
                .unwrap_or_else(|| panic!("missing {label}"));
            assert!(!node.is_disabled(), "{label} is enabled");
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                target_tree: TreeId::ROOT,
                target_node: *id,
                action: AccessibleAction::Click,
                data: None,
            })]
        };
        let tree = frame(&mut app, None, vec![]);
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Save preset") && node.is_disabled()),
            "nothing to save without a name"
        );
        assert!(
            !tree.nodes.iter().any(|(_, node)| node
                .label()
                .is_some_and(|label| label.starts_with("Delete"))),
            "a built-in preset cannot be deleted"
        );
        // Type into the field: focus it first, then send the text.
        let field = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == egui::accesskit::Role::TextInput)
            .map(|(id, _)| *id)
            .expect("the name field");
        frame(
            &mut app,
            None,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                target_tree: TreeId::ROOT,
                target_node: field,
                action: AccessibleAction::Focus,
                data: None,
            })],
        );
        frame(&mut app, None, vec![egui::Event::Text("AirPods".into())]);
        let tree = frame(&mut app, None, vec![]);
        frame(&mut app, None, click(&tree, "Save preset"));
        assert!(
            app.actions
                .iter()
                .any(|action| matches!(action, Action::SaveEqPreset(name) if name == "AirPods")),
            "{:?}",
            app.actions
        );
        let tree = frame(&mut app, Some("AirPods"), vec![]);
        frame(&mut app, Some("AirPods"), click(&tree, "Delete “AirPods”"));
        assert!(
            app.actions
                .iter()
                .any(|action| matches!(action, Action::DeleteEqPreset(name) if name == "AirPods"))
        );
        app.backend.shutdown();
    }

    /// A switch on the page asks for its change and leaves the settings as
    /// they were while the page draws; the app applies it afterwards.
    #[test]
    fn a_switch_queues_its_setting_and_leaves_the_settings_alone_while_drawing() {
        use crate::model::{Action, SettingChange, SettingSwitch};
        use egui::accesskit::{Action as AccessibleAction, ActionRequest, Role, TreeId};
        let root = crate::test_dirs::temp_dir().join(format!(
            "spotifast-settings-switch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let mut app = crate::app::App::new(
            &crate::backend::Waker::default(),
            crate::paths::AppDirs {
                config: root.join("config"),
                state: root.join("state"),
                cache: root.join("cache"),
            },
            crate::settings::Settings::default(),
            crate::app::AppOptions {
                media_controls: false,
                restore_sign_in: false,
                tray: false,
                autostart: false,
            },
        );
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::theme::install(&ctx);
        let frame = |app: &mut crate::app::App, events| {
            app.actions.clear();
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
                    let mut view = super::SettingsView {
                        palette: app.palette,
                        locale: app.locale,
                        needle: "",
                        built_in: true,
                        any_visible: false,
                        playback_dirty: false,
                        proxy_dirty: false,
                    };
                    super::privacy_section(app, ui, &mut view);
                },
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let tree = frame(&mut app, vec![]);
        let switch = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == Role::CheckBox && node.label() == Some("Streamer mode")
            })
            .map(|(id, _)| *id)
            .expect("the Streamer mode switch");
        let before = app.settings.streamer_mode;
        frame(
            &mut app,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                target_tree: TreeId::ROOT,
                target_node: switch,
                action: AccessibleAction::Click,
                data: None,
            })],
        );
        assert_eq!(
            app.settings.streamer_mode, before,
            "drawing the page changes no setting"
        );
        assert!(
            app.actions.iter().any(|action| matches!(
                action,
                Action::Setting(SettingChange::Switch(SettingSwitch::StreamerMode, on))
                    if *on != before
            )),
            "{:?}",
            app.actions
        );
        app.backend.shutdown();
    }

    /// The page's controls ask for setting changes through actions; none
    /// writes a setting itself while the page draws.
    #[test]
    fn the_page_writes_no_setting_while_it_draws() {
        let source = include_str!("settings.rs");
        let page = &source[..source.find("\nmod tests {").expect("the tests")];
        let needle = ["app", ".settings"].concat();
        let borrowed = format!("&mut {needle}");
        assert!(
            !page.contains(&borrowed),
            "a control borrows the settings to write them"
        );
        for (number, line) in page.lines().enumerate() {
            for (at, _) in line.match_indices(&format!("{needle}.")) {
                let rest = &line[at + needle.len() + 1..];
                let field = rest
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                let after = rest[field..].trim_start();
                let assigns = (after.starts_with('=') && !after.starts_with("=="))
                    || ["+=", "-=", "*=", "/=", "|=", "&=", "^="]
                        .iter()
                        .any(|operator| after.starts_with(operator));
                assert!(!assigns, "line {} writes a setting: {line}", number + 1);
            }
        }
    }

    #[test]
    fn release_notes_open_the_running_version_release_page() {
        assert_eq!(
            RELEASE_NOTES_URL,
            format!(
                "{}/notes/v{}",
                crate::updates::FEED,
                env!("CARGO_PKG_VERSION")
            )
        );
    }

    #[test]
    fn empty_filter_matches_everything() {
        assert!(row_matches(
            "",
            "Normalize volume",
            "Keep loud tracks level"
        ));
        assert!(section_matches(
            "",
            "Playback",
            &[RowText::new("Status", "Spotify")]
        ));
    }

    #[test]
    fn row_matches_title_or_description_case_insensitively() {
        assert!(row_matches(
            "volume",
            "Normalize volume",
            "Keep loud tracks level"
        ));
        assert!(row_matches(
            "VOLUME",
            "Normalize volume",
            "Keep loud tracks level"
        ));
        assert!(row_matches(
            "quiet",
            "Normalize volume",
            "Keep loud and quiet tracks level"
        ));
        assert!(!row_matches(
            "theme",
            "Normalize volume",
            "Keep loud tracks level"
        ));
    }

    #[test]
    fn section_matches_title_or_any_row() {
        let rows = [
            RowText::new("Normalize volume", "Keep loud and quiet tracks level"),
            RowText::new("Autoplay", "Keep playing similar songs"),
        ];
        assert!(section_matches("playback", "Playback", &rows));
        assert!(section_matches("autoplay", "Playback", &rows));
        assert!(section_matches("quiet", "Playback", &rows));
        assert!(!section_matches("theme", "Playback", &rows));
    }

    #[test]
    fn the_slider_fill_stops_under_its_handle() {
        let ctx = egui::Context::default();
        let palette = crate::theme::Palette::dark();
        crate::theme::install(&ctx);
        crate::theme::apply(&ctx, &palette);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let mut style = (**ui.style()).clone();
            super::slider_rail_style(&mut style, &palette);
            // egui paints the accent fill this far past the handle's centre,
            // and the handle's radius is at least this for a slider of the
            // settings' height.
            let overshoot = f32::from(style.visuals.widgets.inactive.corner_radius.nw);
            let handle = style.spacing.interact_size.y / 2.5;
            assert!(overshoot < handle, "{overshoot} >= {handle}");

            super::slider_value_style(&mut style, &palette);
            assert_eq!(
                style.visuals.widgets.inactive.corner_radius,
                egui::CornerRadius::same(14)
            );
        });
        output.textures_delta.clear();
    }

    #[test]
    fn a_setting_slider_draws_its_rail_and_value_box() {
        let ctx = egui::Context::default();
        let palette = crate::theme::Palette::dark();
        crate::theme::install(&ctx);
        crate::theme::apply(&ctx, &palette);
        let mut value = 42u32;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let response =
                super::setting_slider(ui, &palette, &mut value, 2..=300, |s| s, |v| v.suffix(" s"));
            // The rail and the box sit side by side, so together they are
            // wider than the rail alone.
            assert!(response.rect.width() > ui.spacing().slider_width);
        });
        output.textures_delta.clear();
    }
}
