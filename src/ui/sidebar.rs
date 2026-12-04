//! The left panel: navigation and Your Library.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use egui::{Align, CornerRadius, Frame, Layout, Margin, Rect, Sense, Vec2, pos2, vec2};

use crate::api::models::PlayableItem;
use crate::api::models::pick_image;
use crate::app::App;
use crate::i18n::{Locale, gettext};
use crate::model::{Action, Dialog, DragEntry, DragTrack, Loadable, Page};
use crate::settings::{LIKED_SONGS_KEY, LibraryShelf as Filter, LibrarySort};
use crate::theme::{self, Icon, Palette};

const DEFAULT_ROW_HEIGHT: f32 = 60.0;
const COMPACT_ROW_HEIGHT: f32 = 32.0;

struct Entry {
    image: Option<String>,
    grid_image: Option<String>,
    name: String,
    subtitle: String,
    grid_subtitle: String,
    page: Page,
    uri: String,
    round: bool,
    liked: bool,
    /// The account's own playlist: the one it may rename and delete.
    owned: bool,
    /// A playlist the account may drop songs on.
    editable: bool,
    playlist_index: Option<usize>,
    /// A folder row: its rootlist id, whether it is rolled up, and how
    /// many playlists it holds.
    folder: Option<(String, bool, usize)>,
    /// How deep inside folders the row sits, for the indent.
    depth: u8,
    added_at: Option<i64>,
}

impl Entry {
    fn ordering_key(&self) -> &str {
        if self.liked {
            LIKED_SONGS_KEY
        } else {
            &self.uri
        }
    }
}

/// The context a library row plays, matching the cover play button and the
/// right-click menu. Liked Songs has no URI of its own and plays the
/// account's collection instead.
fn entry_play_uri(app: &App, entry: &Entry) -> Option<String> {
    if entry.liked {
        app.user
            .as_ref()
            .map(|user| crate::link::liked_songs_uri(&user.id))
    } else if entry.uri.is_empty() {
        None
    } else {
        Some(entry.uri.clone())
    }
}

fn entry_is_playing_context(entry: &Entry, context: Option<&str>) -> bool {
    if entry.liked {
        context.is_some_and(|context| context.ends_with(":collection"))
    } else {
        !entry.uri.is_empty() && context == Some(entry.uri.as_str())
    }
}

fn cover_play_button(
    app: &mut App,
    ui: &mut egui::Ui,
    entry: &Entry,
    index: usize,
    cover_rect: Rect,
    parent: &egui::Response,
    current_context: bool,
) -> bool {
    let Some(uri) = entry_play_uri(app, entry) else {
        return false;
    };
    // The control pauses only while this context is actually playing; a
    // paused one keeps the play glyph, but pressing it resumes in place
    // instead of restarting the context.
    let playing = current_context && app.believed_playing();
    let play = ui.interact(
        cover_rect,
        ui.id().with(("library-cover-play", index)),
        Sense::click(),
    );
    let play_hover = play.hovered();
    if play_hover || parent.hovered() {
        let radius = if entry.round {
            (cover_rect.width() / 2.0).min(127.0) as u8
        } else {
            6
        };
        ui.painter().rect_filled(
            cover_rect,
            CornerRadius::same(radius),
            egui::Color32::from_black_alpha(120),
        );
        let icon = if playing {
            Icon::PauseFilled
        } else {
            Icon::PlayFilled
        };
        let icon_size = (cover_rect.width() * 0.24).clamp(18.0, 26.0);
        icon.image(
            if play_hover {
                app.palette.accent
            } else {
                egui::Color32::WHITE
            },
            icon_size,
        )
        .paint_at(
            ui,
            Rect::from_center_size(
                cover_rect.center() + theme::play_glyph_offset(icon, icon_size),
                Vec2::splat(icon_size),
            ),
        );
    }
    if !play.clicked() {
        return false;
    }
    // The first click of a double click plays; the second must not play again.
    if !play.double_clicked() {
        if current_context {
            app.actions.push(Action::TogglePlay);
        } else {
            app.actions.push(Action::PlayContext {
                uri,
                offset_uri: None,
                offset_index: None,
            });
        }
    }
    true
}

fn grid_play_rect(cover_rect: Rect) -> Rect {
    let size = (cover_rect.width() * 0.3).clamp(32.0, 44.0);
    let inset = LIBRARY_ITEM_PADDING + size / 2.0;
    Rect::from_center_size(
        pos2(cover_rect.right() - inset, cover_rect.bottom() - inset),
        Vec2::splat(size),
    )
}

fn grid_pin_rect(cover_rect: Rect) -> Rect {
    Rect::from_center_size(cover_rect.left_top() + Vec2::splat(12.0), Vec2::splat(20.0))
}

fn grid_play_button(
    app: &mut App,
    ui: &mut egui::Ui,
    entry: &Entry,
    cover_rect: Rect,
    parent: &egui::Response,
    playing_here: bool,
) -> bool {
    let Some(uri) = entry_play_uri(app, entry) else {
        return false;
    };
    let rect = grid_play_rect(cover_rect);
    let size = rect.width();
    let button = ui.interact(rect, ui.id().with("library-grid-play"), Sense::click());
    let playing = playing_here && app.believed_playing();
    let label = if playing {
        // Translators: The play button on a Library card. {name} is the playlist, album, artist, or podcast.
        gettext(app.locale, "Pause {name}")
    } else {
        // Translators: The play button on a Library card. {name} is the playlist, album, artist, or podcast.
        gettext(app.locale, "Play {name}")
    }
    .replace("{name}", &entry.name);
    button.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label.clone())
    });
    if parent.hovered() || playing_here || button.has_focus() {
        let fill = if button.hovered() {
            app.palette.accent_hover
        } else {
            app.palette.accent
        };
        ui.painter().add(
            egui::epaint::Shadow {
                offset: [0, 4],
                blur: 12,
                spread: 0,
                color: egui::Color32::from_black_alpha(90),
            }
            .as_shape(rect, egui::CornerRadius::same(127)),
        );
        ui.painter().circle_filled(rect.center(), size / 2.0, fill);
        let icon = if playing {
            Icon::PauseFilled
        } else {
            Icon::PlayFilled
        };
        let icon_size = size * 0.42;
        icon.image(app.palette.on_accent, icon_size).paint_at(
            ui,
            Rect::from_center_size(
                rect.center() + theme::play_glyph_offset(icon, icon_size),
                Vec2::splat(icon_size),
            ),
        );
    }
    if !button.clicked() {
        return false;
    }
    if playing_here {
        app.actions.push(Action::TogglePlay);
    } else {
        app.actions.push(Action::PlayContext {
            uri,
            offset_uri: None,
            offset_index: None,
        });
    }
    true
}

fn finish_entry_interaction(
    app: &mut App,
    ui: &mut egui::Ui,
    response: &egui::Response,
    entry: &Entry,
    cover_took_click: bool,
    custom_order: bool,
    drop_allowed: bool,
) {
    if entry.liked {
        super::kit::flight::target(ui.ctx(), super::kit::flight::LIKED, response.rect);
        super::kit::flight::paint_landing(
            ui,
            &app.palette,
            super::kit::flight::LIKED,
            response.rect,
            8.0,
        );
    }
    // Songs added to this playlist fly here, and the row pulses as they land.
    if !entry.uri.is_empty() {
        super::kit::flight::target(ui.ctx(), &entry.uri, response.rect);
        if let Some(id) = crate::util::uri_id(&entry.uri) {
            super::kit::flight::target(ui.ctx(), id, response.rect);
            super::kit::flight::paint_landing(ui, &app.palette, id, response.rect, 8.0);
        }
    }
    if response.hovered()
        && let Some(image) = &entry.image
    {
        app.actions.push(Action::PrepareTint(image.clone()));
    }
    if !entry.ordering_key().is_empty() && response.drag_started_by(egui::PointerButton::Primary) {
        egui::DragAndDrop::set_payload(
            ui.ctx(),
            DragEntry {
                uri: entry.ordering_key().to_string(),
                title: entry.name.clone(),
                image: entry.image.clone(),
            },
        );
    }
    if drop_allowed
        && (entry.liked || entry.editable)
        && egui::DragAndDrop::has_payload_of_type::<DragTrack>(ui.ctx())
        && let Some(track) = response.dnd_release_payload::<DragTrack>()
    {
        if entry.liked {
            app.actions.push(Action::SetSavedMany {
                uris: track
                    .items
                    .iter()
                    .map(|item| item.uri().to_string())
                    .collect(),
                saved: true,
            });
        } else if let Page::Playlist(id) | Page::MixedPlaylist(id) = &entry.page {
            app.actions.push(Action::AddToPlaylist {
                playlist_id: if matches!(entry.page, Page::MixedPlaylist(_)) {
                    entry.uri.clone()
                } else {
                    id.clone()
                },
                playlist_name: entry.name.clone(),
                items: track.items.clone(),
            });
        }
    }
    theme::focus_ring(ui, response);
    if response.clicked() && !cover_took_click {
        if let Some((folder_id, _, _)) = &entry.folder {
            app.actions
                .push(Action::ToggleLibraryFolder(folder_id.clone()));
        } else {
            app.actions.push(Action::Open(entry.page.clone()));
        }
    }
    if !app.settings.sidebar_grid
        && response.double_clicked()
        && entry.folder.is_none()
        && !cover_took_click
        && let Some(uri) = entry_play_uri(app, entry)
    {
        app.actions.push(Action::PlayContext {
            uri,
            offset_uri: None,
            offset_index: None,
        });
    }
    entry_menu(app, response, entry, custom_order);
    crate::autoscroll::row(ui, response);
}

fn liked_entry(app: &App) -> Entry {
    let subtitle = match app.library.liked.total {
        Some(total) => app.locale.liked_song_count(total),
        None => gettext(app.locale, "Playlist").into_owned(),
    };
    let grid_subtitle = app
        .library
        .liked
        .total
        .map_or_else(String::new, |total| app.locale.song_count(total));
    Entry {
        image: None,
        grid_image: None,
        name: gettext(app.locale, "Liked Songs").into_owned(),
        subtitle,
        grid_subtitle,
        page: Page::LikedSongs,
        uri: String::new(),
        round: false,
        liked: true,
        owned: false,
        editable: false,
        playlist_index: None,
        folder: None,
        depth: 0,
        added_at: None,
    }
}

pub(crate) fn selected_sort(app: &App, shelf: Filter) -> LibrarySort {
    if let Some(sort) = app.settings.library_sort.get(&shelf).copied()
        && sort.supports(shelf)
    {
        return sort;
    }
    if shelf != Filter::Playlists {
        LibrarySort::Library
    } else if !app.settings.sidebar_order.is_empty() {
        LibrarySort::Local
    } else if app
        .rootlist
        .iter()
        .any(|row| matches!(row, crate::player::RootlistEntry::FolderStart { .. }))
    {
        LibrarySort::Spotify
    } else {
        LibrarySort::RecentlyPlayed
    }
}

/// Offer only the sort modes supported by this shelf and queue the selected change.
fn sort_menu(app: &mut App, ui: &mut egui::Ui, shelf: Filter, selected: LibrarySort) {
    let locale = app.locale;
    let labels = [
        (LibrarySort::Library, gettext(locale, "Library order")),
        (
            LibrarySort::RecentlyPlayed,
            gettext(locale, "Recently played"),
        ),
        (LibrarySort::Name, gettext(locale, "Name")),
        (
            LibrarySort::RecentlyAdded,
            gettext(locale, "Recently added"),
        ),
        (LibrarySort::Local, gettext(locale, "Local custom order")),
        (
            LibrarySort::Spotify,
            gettext(locale, "Spotify custom order"),
        ),
    ];
    let label = &labels
        .iter()
        .find(|(sort, _)| *sort == selected)
        .expect("sort label")
        .1;
    let response = ui.add(
        egui::Button::image_and_text(
            Icon::ChevronDown.image(app.palette.text, 15.0),
            egui::RichText::new(label.as_ref()).font(theme::medium(13.0)),
        )
        .wrap()
        .fill(app.palette.surface)
        .corner_radius(12)
        .min_size(vec2(0.0, 28.0)),
    );
    egui::Popup::menu(&response)
        .frame(super::widgets::menu_frame(&app.palette))
        .show(|ui| {
            let width = labels
                .iter()
                .map(|(_, label)| {
                    ui.painter()
                        .layout_no_wrap(label.to_string(), theme::regular(13.5), app.palette.text)
                        .size()
                        .x
                })
                .fold(140.0_f32, f32::max)
                + 52.0;
            ui.set_width(width.min(ui.ctx().content_rect().width() - 24.0));
            for (sort, label) in &labels {
                if !sort.supports(shelf)
                    || (*sort == LibrarySort::Library && shelf == Filter::Playlists)
                    || (*sort == LibrarySort::Local && app.settings.sidebar_order.is_empty())
                {
                    continue;
                }
                if super::widgets::menu_item(
                    ui,
                    &app.palette,
                    (*sort == selected).then_some(Icon::Check),
                    label,
                ) {
                    app.actions
                        .push(Action::SetLibrarySort { shelf, sort: *sort });
                }
            }
        });
}

fn saved_time(value: Option<&str>) -> Option<i64> {
    value
        .and_then(|text| text.parse::<jiff::Timestamp>().ok())
        .map(|time| time.as_millisecond())
}

/// Build the ranks once per frame, keeping the first occurrence just as
/// `position` did. Searching the whole order from a sort comparator makes
/// scrolling a large library quadratic even when only visible rows are drawn.
fn first_ranks<'a>(
    keys: impl Iterator<Item = &'a str>,
) -> std::collections::HashMap<&'a str, usize> {
    let mut ranks = std::collections::HashMap::new();
    for (rank, key) in keys.enumerate() {
        ranks.entry(key).or_insert(rank);
    }
    ranks
}

/// Applies the selected library order, then places pins first in their saved
/// order. New playlists precede a saved local arrangement, and pinned playlists
/// are shown at the top level rather than inside their folders.
fn order_entries(app: &App, shelf: Filter, sort: LibrarySort, entries: &mut [Entry]) {
    match sort {
        LibrarySort::Name => {
            // Each row sorts under the folders that hold it: its key is the
            // path of names down to it, so a folder's rows follow the folder
            // in name order and the folders sort among their siblings.
            let mut folders: Vec<(String, String)> = Vec::new();
            let paths: Vec<Vec<(String, String)>> = entries
                .iter()
                .map(|entry| {
                    folders.truncate(entry.depth as usize);
                    let key = (
                        entry.name.to_lowercase(),
                        match &entry.folder {
                            Some((id, _, _)) => id.clone(),
                            None => entry.uri.clone(),
                        },
                    );
                    let mut path = folders.clone();
                    path.push(key.clone());
                    if entry.folder.is_some() {
                        folders.push(key);
                    }
                    path
                })
                .collect();
            let mut order: Vec<usize> = (0..entries.len()).collect();
            order.sort_by(|a, b| paths[*a].cmp(&paths[*b]));
            permute(entries, &order);
        }
        LibrarySort::RecentlyPlayed => {
            let ranks = first_ranks(app.recent_contexts.iter().map(String::as_str));
            // Play history may name the collection with the id raw or
            // encoded, so Liked Songs compares canonical forms.
            let liked_rank = app
                .user_id()
                .map(crate::link::liked_songs_uri)
                .and_then(|liked| {
                    app.recent_contexts.iter().position(|held| {
                        held.ends_with(":collection")
                            && crate::link::canonical_context_uri(held) == liked
                    })
                });
            entries.sort_by_cached_key(|entry| {
                if entry.liked {
                    liked_rank
                } else {
                    ranks.get(entry.uri.as_str()).copied()
                }
                .unwrap_or(usize::MAX)
            });
        }
        LibrarySort::RecentlyAdded => entries
            .sort_by_key(|entry| (entry.added_at.is_none(), std::cmp::Reverse(entry.added_at))),
        LibrarySort::Local => {
            let ranks = first_ranks(app.settings.sidebar_order.iter().map(String::as_str));
            entries.sort_by_cached_key(|entry| match ranks.get(entry.ordering_key()) {
                Some(&rank) => (1, rank),
                None => (0, entry.playlist_index.unwrap_or(0)),
            });
        }
        LibrarySort::Spotify if !entries.iter().any(|entry| entry.folder.is_some()) => {
            let ranks = first_ranks(app.rootlist.iter().filter_map(|row| match row {
                crate::player::RootlistEntry::Playlist(uri) => Some(uri.as_str()),
                _ => None,
            }));
            entries.sort_by_cached_key(|entry| {
                (
                    entry.liked,
                    ranks.get(entry.uri.as_str()).copied().unwrap_or(usize::MAX),
                )
            });
        }
        LibrarySort::Spotify => entries.sort_by_key(|entry| entry.liked),
        LibrarySort::Library => {}
    }
    let pins = app.settings.library_pins();
    let ranks = first_ranks(pins.iter().map(String::as_str));
    entries.sort_by_cached_key(|entry| {
        ranks
            .get(entry.ordering_key())
            .copied()
            .unwrap_or(usize::MAX)
    });
    if shelf == Filter::Playlists {
        for entry in entries {
            if app.settings.pinned_contexts.contains(&entry.uri) {
                entry.depth = 0;
            }
        }
    }
}

/// Puts `entries[order[i]]` at position `i`.
fn permute<T>(entries: &mut [T], order: &[usize]) {
    let mut place: Vec<usize> = vec![0; order.len()];
    for (to, &from) in order.iter().enumerate() {
        place[from] = to;
    }
    for start in 0..entries.len() {
        while place[start] != start {
            let to = place[start];
            entries.swap(start, to);
            place.swap(start, to);
        }
    }
}

/// The docked sidebar's gap to the window's edges, and its corners.
const CARD_GAP: i8 = 8;
const CARD_RADIUS: u8 = 14;
/// The room between the card's edge and its rows.
const CARD_PAD: Margin = Margin {
    left: 8,
    right: 6,
    top: 0,
    bottom: 6,
};
/// The floating sidebar's width, how close to the window's left edge the
/// pointer has to come to call it, and how long it stays after the pointer
/// leaves it.
const FLOATING_WIDTH: f32 = 264.0;
const FLOATING_EDGE: f32 = 16.0;
const FLOATING_LINGER: f64 = 0.35;
const FLOATING_SLIDE: f32 = 0.26;

/// The sidebar while it is hidden: a thin handle at the window's left edge,
/// and the whole sidebar sliding out over the page when the pointer reaches
/// that edge. It slides away again a moment after the pointer leaves it.
/// `area` is the room between the top of the window and the player.
pub fn floating(app: &mut App, ui: &mut egui::Ui, area: Rect) {
    let ctx = ui.ctx().clone();
    let palette = app.palette;
    let id = egui::Id::new("sidebar-floating");
    let pointer = ctx.pointer_hover_pos();
    let last_rect = ctx.data(|data| data.get_temp::<Rect>(id.with("rect")));
    let near_edge = pointer
        .is_some_and(|at| at.x <= area.left() + FLOATING_EDGE && area.y_range().contains(at.y));
    let over_panel = pointer.is_some_and(|at| last_rect.is_some_and(|rect| rect.contains(at)));
    let now = ctx.input(|input| input.time);
    let mut last = ctx
        .data(|data| data.get_temp::<f64>(id.with("last")))
        .unwrap_or(f64::NEG_INFINITY);
    if near_edge || over_panel {
        last = now;
        ctx.data_mut(|data| data.insert_temp(id.with("last"), last));
    }
    let wanted = now - last < FLOATING_LINGER;
    if wanted && !(near_edge || over_panel) {
        // Nothing else may wake the app when the pointer has left, so ask
        // for the frame that closes it.
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(
            (FLOATING_LINGER - (now - last)).max(0.0),
        ));
    }
    let open = ctx.animate_bool_with_time(
        id.with("open"),
        wanted,
        crate::motion::seconds(&ctx, FLOATING_SLIDE),
    );
    let reach = ctx.animate_bool_with_time(
        id.with("reach"),
        pointer.is_some_and(|at| {
            at.x <= area.left() + FLOATING_EDGE * 4.0 && area.y_range().contains(at.y)
        }),
        crate::motion::seconds(&ctx, super::kit::motion::FEEDBACK * 1.6),
    );

    // The handle grows as the pointer nears it, so the edge reads as a door,
    // and fades as the sidebar it opens slides over it.
    let handle = Rect::from_center_size(
        pos2(area.left() + 5.5, area.center().y),
        vec2(3.0, 36.0 + 60.0 * reach),
    );
    ui.painter().rect_filled(
        handle,
        2.0,
        palette
            .secondary
            .gamma_multiply((0.35 + 0.45 * reach) * (1.0 - open)),
    );

    if open <= 0.0 {
        ctx.data_mut(|data| data.remove::<Rect>(id.with("rect")));
        return;
    }
    let eased = super::kit::motion::ease(open);
    let gap = f32::from(CARD_GAP);
    let rect = Rect::from_min_size(
        pos2(
            area.left() + gap - (1.0 - eased) * (FLOATING_WIDTH + gap * 2.0),
            area.top() + gap,
        ),
        vec2(FLOATING_WIDTH, area.height() - gap * 2.0),
    );
    ctx.data_mut(|data| data.insert_temp(id.with("rect"), rect));
    egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .show(&ctx, |ui| {
            Frame::new()
                // Over the page it must stay readable: mostly solid glass.
                .fill(palette.panel.gamma_multiply(0.94))
                .corner_radius(CARD_RADIUS)
                .stroke(egui::Stroke::new(1.0, palette.outline))
                .shadow(egui::epaint::Shadow {
                    offset: [12, 0],
                    blur: 40,
                    spread: 0,
                    color: palette.shadow,
                })
                .inner_margin(Margin::symmetric(8, 10))
                .show(ui, |ui| {
                    ui.set_width(FLOATING_WIDTH - 16.0);
                    ui.set_height(rect.height() - 20.0);
                    // The sidebar comes out in steps: the card, then the
                    // pages, then the library, then its playlists.
                    ctx.data_mut(|data| data.insert_temp(reveal_id(), open));
                    contents(app, ui, None);
                    ctx.data_mut(|data| data.remove::<f32>(reveal_id()));
                });
        });
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    // The docked sidebar comes in from its edge when the app starts.
    let arriving = super::kit::motion::arrival(
        ui.ctx(),
        egui::Id::new("sidebar-arrives"),
        super::kit::motion::ENTER * 1.3,
        0.0,
    );
    let layer = ui.layer_id();
    let before = super::kit::motion::mark(ui.ctx(), layer);
    docked(app, ui);
    super::kit::motion::shift_since(
        ui.ctx(),
        layer,
        before,
        egui::vec2((arriving - 1.0) * 28.0, 0.0),
    );
}

fn docked(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let expanded_art = has_expanded_art(app);
    let floating_art = app.settings.sidebar_grid && expanded_art;
    // The traffic lights float over the top-left of the sidebar now, so the
    // first nav row has to start below them.
    let top = 12
        + theme::titlebar_inset(ui.ctx()) as i8
        + super::linux_left_controls_inset(ui.ctx()) as i8;
    let beside = if app.show_queue_panel || app.show_lyrics_panel || app.show_friends_panel {
        theme::SIDE_PANEL_MIN_WIDTH
    } else {
        0.0
    };
    let fit = super::yielding_panel(
        ui.ctx(),
        "sidebar",
        super::SIDEBAR_MIN_WIDTH..=600.0,
        app.settings.sidebar_width,
        ui.available_width() - super::topbar::least_width(ui.ctx()) - beside,
    );
    let panel = egui::Panel::left("sidebar")
        .resizable(true)
        .default_size(app.settings.sidebar_width)
        .size_range(fit.range.clone())
        .show_separator_line(false)
        // A card floating inside the window, not a slab against its edge:
        // the panel itself is the window's colour and the card is painted
        // inside it, behind the contents.
        .frame(Frame::new().inner_margin(Margin {
            left: CARD_GAP + CARD_PAD.left,
            right: CARD_PAD.right,
            top: CARD_GAP + top - 4,
            bottom: CARD_GAP + if expanded_art { 0 } else { CARD_PAD.bottom },
        }));
    let response = panel.show(ui, |ui| {
        let inner = ui.max_rect();
        let card = Rect::from_min_max(
            pos2(
                inner.left() - f32::from(CARD_PAD.left),
                inner.top() - f32::from(top - 4),
            ),
            pos2(
                inner.right() + f32::from(CARD_PAD.right),
                inner.bottom()
                    + if expanded_art {
                        0.0
                    } else {
                        f32::from(CARD_PAD.bottom)
                    },
            ),
        );
        ui.painter().rect(
            card,
            CARD_RADIUS,
            super::glass_fill(&palette, palette.panel),
            egui::Stroke::new(1.0, palette.outline),
            egui::StrokeKind::Inside,
        );
        super::glass_sheen(ui, card, f32::from(CARD_RADIUS));
        let art_rect = expanded_art.then(|| expanded_art_rect(ui));
        if let Some(rect) = art_rect.filter(|_| !floating_art) {
            reserve_expanded_art(ui, rect);
        }
        contents(app, ui, art_rect.filter(|_| floating_art));
        if let Some(rect) = art_rect {
            if floating_art {
                paint_grid_art_mask(app, ui, rect);
            }
            paint_expanded_art(app, ui, rect);
        }
    });
    let width = response.response.rect.width();
    if (width - app.settings.sidebar_width).abs() > 1.0
        && super::panel_width_chosen(ui.ctx(), "sidebar", &fit)
    {
        app.settings.sidebar_width = width;
        app.actions.push(Action::SettingsChanged);
    }
}

fn expanded_art_rect(ui: &egui::Ui) -> Rect {
    let side = expanded_art_side(ui);
    Rect::from_min_size(
        pos2(
            ui.max_rect().left(),
            ui.max_rect().bottom() - EXPANDED_ART_GAP - side,
        ),
        Vec2::splat(side),
    )
}

fn reserve_expanded_art(ui: &mut egui::Ui, rect: Rect) {
    egui::Panel::bottom("sidebar-art-space")
        .exact_size(rect.height() + EXPANDED_ART_GAP)
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new())
        .show(ui, |_| {});
}

/// In grid mode content continues behind the shared fixed artwork.
fn paint_grid_art_mask(app: &App, ui: &egui::Ui, rect: Rect) {
    let bottom_fade_rect = Rect::from_min_max(
        pos2(ui.max_rect().left(), rect.bottom() - 64.0),
        pos2(ui.max_rect().right(), rect.bottom()),
    );
    super::widgets::paint_vertical_gradient(
        ui,
        bottom_fade_rect,
        egui::Color32::TRANSPARENT,
        app.palette.panel,
    );
    ui.painter().rect_filled(
        Rect::from_min_max(
            pos2(ui.max_rect().left(), rect.bottom()),
            ui.max_rect().right_bottom(),
        ),
        0.0,
        app.palette.panel,
    );
}

fn has_expanded_art(app: &App) -> bool {
    app.settings.art_expanded
        && app
            .now_playing()
            .is_some_and(|now| now.art_url.is_some() || now.art_small.is_some())
}

fn expanded_art_side(ui: &egui::Ui) -> f32 {
    ui.max_rect()
        .width()
        .min(ui.max_rect().height() * 0.45)
        .max(80.0)
}

fn paint_expanded_art(app: &mut App, ui: &mut egui::Ui, rect: Rect) {
    let Some(now) = app.now_playing() else {
        return;
    };
    let Some(url) = now.art_url.clone().or_else(|| now.art_small.clone()) else {
        return;
    };
    let album_id = now.album_id.clone();
    let show_id = now.show_id.clone();
    let palette = app.palette;
    ui.painter().add(
        egui::epaint::Shadow {
            offset: [0, 0],
            blur: 28,
            spread: 0,
            color: egui::Color32::from_black_alpha(if palette.dark { 120 } else { 40 }),
        }
        .as_shape(rect, egui::CornerRadius::same(8)),
    );
    super::widgets::playing_cover(
        ui,
        &palette,
        app.backend.art(),
        "sidebar-art",
        Some(&url),
        rect,
        8.0,
    );
    let art = ui.interact(rect, egui::Id::new("sidebar-art"), Sense::click());
    let chevron_rect = Rect::from_center_size(
        pos2(rect.right() - 16.0, rect.top() + 16.0),
        Vec2::splat(20.0),
    );
    let over_chevron = ui.rect_contains_pointer(chevron_rect);
    if art.hovered() || over_chevron {
        let chevron = ui.interact(
            chevron_rect,
            egui::Id::new("sidebar-art-collapse"),
            Sense::click(),
        );
        ui.painter().circle_filled(
            chevron_rect.center(),
            10.0,
            palette.panel.gamma_multiply(0.9),
        );
        Icon::ChevronDown.image(palette.text, 14.0).paint_at(
            ui,
            Rect::from_center_size(chevron_rect.center(), Vec2::splat(14.0)),
        );
        if chevron.clicked() {
            app.settings.art_expanded = false;
            app.actions.push(Action::SettingsChanged);
        }
    }
    if art.clicked() && !over_chevron {
        if let Some(id) = album_id
            && crate::util::uri_kind(&now.uri) == Some("track")
        {
            app.actions.push(Action::Open(Page::Album(id)));
        } else if let Some(id) = show_id {
            app.actions.push(Action::Open(Page::Show(id)));
        }
    }
}

/// Project the playlist shelf without changing its saved order or pins.
/// Ownership filtering is flat, like text search, so matching playlists in
/// collapsed folders remain reachable. Liked Songs belongs to the account.
fn playlist_rows(app: &App, sort: LibrarySort, needle: &str, entries: &mut Vec<Entry>) {
    let liked = liked_entry(app);
    if needle.is_empty() || liked.name.to_lowercase().contains(needle) {
        entries.push(liked);
    }
    let user_id = app.user_id().filter(|id| !id.is_empty());
    // Name keeps playlists inside their folders, as Spotify does, and sorts
    // each folder on its own (#651).
    let folders = match sort {
        LibrarySort::Spotify => true,
        LibrarySort::Name => app
            .rootlist
            .iter()
            .any(|row| matches!(row, crate::player::RootlistEntry::FolderStart { .. })),
        _ => false,
    };
    if folders && needle.is_empty() && !app.settings.library_by_you {
        folder_rows(app, user_id.unwrap_or(""), entries);
    } else if let Some(playlists) = app.library.playlists.get() {
        for (index, playlist) in playlists.iter().enumerate() {
            if app.settings.library_by_you && !user_id.is_some_and(|id| playlist.owned_by(id)) {
                continue;
            }
            if !needle.is_empty() && !playlist.name.to_lowercase().contains(needle) {
                continue;
            }
            entries.push(playlist_entry(
                app.locale,
                playlist,
                index,
                user_id.unwrap_or(""),
                app.can_edit_playlist(playlist),
                0,
                EntryArt::of(app),
            ));
        }
    }
    for playlist in &app.mixed_playlists.playlists {
        if !needle.is_empty() && !playlist.name.to_lowercase().contains(needle) {
            continue;
        }
        entries.push(mixed_entry(app, playlist));
    }
}

/// The artwork width a mixed playlist asks of its songs' covers.
const MIXED_ART: u32 = 64;

/// A mixed playlist's cover: the first of its songs' covers to be found.
pub(super) fn mixed_cover(
    app: &App,
    playlist: &crate::mixed_playlists::Playlist,
) -> Option<String> {
    playlist
        .entries
        .iter()
        .find_map(|entry| app.item_image(&PlayableItem::Track(entry.to_track()), MIXED_ART))
}

fn mixed_entry(app: &App, playlist: &crate::mixed_playlists::Playlist) -> Entry {
    let image = mixed_cover(app, playlist);
    Entry {
        image: image.clone(),
        grid_image: image,
        name: playlist.name.clone(),
        subtitle: gettext(app.locale, "Mixed playlist · On this computer").into_owned(),
        grid_subtitle: gettext(app.locale, "Mixed playlist").into_owned(),
        page: Page::MixedPlaylist(playlist.id.clone()),
        uri: playlist.uri(),
        round: false,
        liked: false,
        owned: true,
        editable: true,
        playlist_index: None,
        folder: None,
        depth: 0,
        added_at: Some(playlist.created.saturating_mul(1000)),
    }
}

/// Playlist rows in account order, including collapsible folders (#95).
fn folder_rows(app: &App, user_id: &str, entries: &mut Vec<Entry>) {
    use crate::player::RootlistEntry;
    let Some(playlists) = app.library.playlists.get() else {
        return;
    };
    let by_uri: std::collections::HashMap<&str, (usize, &crate::api::models::Playlist)> = playlists
        .iter()
        .enumerate()
        .map(|(index, playlist)| (playlist.uri.as_str(), (index, playlist)))
        .collect();
    let mut depth = 0u8;
    // Rows inside a rolled-up folder stay off the list; the stack knows
    // how deep the rolled-up one sits.
    let mut hidden_from: Option<u8> = None;
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for row in &app.rootlist {
        match row {
            RootlistEntry::FolderStart { id, name } => {
                let collapsed = app.collapsed_folders.contains(id);
                if hidden_from.is_none() {
                    let count = folder_playlists(&app.rootlist, id);
                    entries.push(Entry {
                        image: None,
                        grid_image: None,
                        name: if name.is_empty() {
                            gettext(app.locale, "Folder").into_owned()
                        } else {
                            name.clone()
                        },
                        subtitle: app.locale.folder_playlist_count(count as u32),
                        grid_subtitle: app.locale.playlist_count(count as u32),
                        page: Page::Home,
                        uri: String::new(),
                        round: false,
                        liked: false,
                        owned: false,
                        editable: false,
                        playlist_index: None,
                        folder: Some((id.clone(), collapsed, count)),
                        depth,
                        added_at: None,
                    });
                    if collapsed {
                        hidden_from = Some(depth);
                    }
                }
                depth += 1;
            }
            RootlistEntry::FolderEnd => {
                depth = depth.saturating_sub(1);
                if hidden_from == Some(depth) {
                    hidden_from = None;
                }
            }
            RootlistEntry::Playlist(uri) => {
                let Some((index, playlist)) = by_uri.get(uri.as_str()) else {
                    continue;
                };
                if !seen.insert(uri.as_str()) {
                    continue;
                }
                if hidden_from.is_some() && !app.settings.pinned_contexts.contains(uri) {
                    continue;
                }
                entries.push(playlist_entry(
                    app.locale,
                    playlist,
                    *index,
                    user_id,
                    app.can_edit_playlist(playlist),
                    depth,
                    EntryArt::of(app),
                ));
            }
        }
    }
    // Playlists the rootlist has not met yet, the newly followed, wait at
    // the end rather than vanish.
    for (index, playlist) in playlists.iter().enumerate() {
        if !seen.contains(playlist.uri.as_str()) {
            entries.push(playlist_entry(
                app.locale,
                playlist,
                index,
                user_id,
                app.can_edit_playlist(playlist),
                0,
                EntryArt::of(app),
            ));
        }
    }
}

/// How many playlists a folder holds, nested ones included.
fn folder_playlists(rootlist: &[crate::player::RootlistEntry], id: &str) -> usize {
    use crate::player::RootlistEntry;
    let mut counting = false;
    let mut depth = 0usize;
    let mut count = 0;
    for row in rootlist {
        match row {
            RootlistEntry::FolderStart { id: this, .. } => {
                if counting {
                    depth += 1;
                } else if this == id {
                    counting = true;
                    depth = 1;
                }
            }
            RootlistEntry::FolderEnd if counting => {
                depth -= 1;
                if depth == 0 {
                    return count;
                }
            }
            RootlistEntry::Playlist(_) if counting => count += 1,
            _ => {}
        }
    }
    count
}

/// The artwork widths a row and a grid card ask for on this display.
#[derive(Clone, Copy)]
struct EntryArt {
    row: u32,
    grid: u32,
    /// Streamer mode: your own name stays off your own playlists.
    hide_own_name: bool,
}

impl EntryArt {
    fn of(app: &App) -> Self {
        Self {
            row: app.art_px(ROW_ART),
            grid: app.art_px(super::widgets::CARD_ART),
            hide_own_name: app.settings.streamer_mode,
        }
    }
}

fn playlist_entry(
    locale: Locale,
    playlist: &crate::api::models::Playlist,
    index: usize,
    user_id: &str,
    editable: bool,
    depth: u8,
    art: EntryArt,
) -> Entry {
    let owner = if art.hide_own_name && playlist.owned_by(user_id) {
        "You"
    } else {
        playlist.owner_name()
    };
    Entry {
        image: pick_image(&playlist.images, art.row).map(str::to_string),
        grid_image: pick_image(&playlist.images, art.grid).map(str::to_string),
        name: playlist.name.clone(),
        // Translators: {owner} is the name of the playlist's owner.
        subtitle: gettext(locale, "Playlist • {owner}").replace("{owner}", owner),
        grid_subtitle: owner.to_string(),
        page: Page::from_uri(&playlist.uri).unwrap_or(Page::Search),
        uri: playlist.uri.clone(),
        round: false,
        liked: false,
        owned: playlist.owned_by(user_id),
        editable,
        playlist_index: Some(index),
        folder: None,
        depth,
        added_at: None,
    }
}

fn nav_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Icon,
    label: &str,
    active: bool,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), NAV_ROW), Sense::click());
    if ui.is_rect_visible(rect) {
        // Pointing lights the row and its label; pressing sinks the icon.
        let hover = super::kit::motion::toward(
            ui.ctx(),
            response.id.with("hover"),
            response.hovered() && !active,
            super::kit::motion::FEEDBACK,
        );
        if hover > 0.0 {
            ui.painter()
                .rect_filled(rect, 8.0, palette.surface_hover.gamma_multiply(hover));
        }
        let color = super::blend(
            palette.secondary,
            palette.text,
            if active { 1.0 } else { hover },
        );
        let arrived = response.id.with("arrived");
        if ui.ctx().data(|data| data.get_temp::<bool>(arrived)) == Some(false) && active {
            super::kit::motion::begin(ui.ctx(), arrived.with("pop"), super::kit::motion::POP);
        }
        ui.ctx().data_mut(|data| data.insert_temp(arrived, active));
        let popped = super::kit::motion::running(ui.ctx(), arrived.with("pop"))
            .map_or(1.0, super::kit::motion::pop);
        let scale = super::kit::motion::press_scale(ui.ctx(), &response) * popped;
        let icon_rect = Rect::from_center_size(
            pos2(rect.left() + 20.0 + hover, rect.center().y),
            Vec2::splat(18.0 * scale),
        );
        icon.image(color, 18.0).paint_at(ui, icon_rect);
        ui.painter().text(
            pos2(rect.left() + 40.0 + 2.0 * hover, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            theme::medium(14.0),
            color,
        );
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), active, label)
    });
    theme::focus_ring(ui, &response);
    response
}

/// The number of new shares and replies at the right of the Group row. It
/// pops in when the first arrives, bumps on each new one, and shrinks away
/// once they are read.
fn unread_badge(ui: &egui::Ui, palette: &Palette, row: Rect, count: usize) {
    let id = egui::Id::new("group-unread-badge");
    let ctx = ui.ctx();
    let shown = super::kit::motion::toward(ctx, id, count > 0, super::kit::motion::POPOVER);
    // The count that was last drawn, so a new arrival can bump the badge.
    let last = ctx
        .data(|data| data.get_temp::<usize>(id.with("count")))
        .unwrap_or(0);
    if count > last {
        super::kit::motion::begin(ctx, id.with("bump"), super::kit::motion::POP);
    }
    if count != last && count > 0 {
        ctx.data_mut(|data| data.insert_temp(id.with("count"), count));
    } else if count == 0 && shown <= 0.0 {
        ctx.data_mut(|data| data.remove::<usize>(id.with("count")));
    }
    if shown <= 0.0 {
        return;
    }
    let figure = last.max(count);
    let bump =
        super::kit::motion::running(ctx, id.with("bump")).map_or(1.0, super::kit::motion::pop);
    let text = if figure > 99 {
        "99+".to_owned()
    } else {
        figure.to_string()
    };
    let galley = ui
        .painter()
        .layout_no_wrap(text, theme::medium(11.0), palette.window);
    let size = vec2((galley.size().x + 10.0).max(18.0), 18.0) * (shown * bump);
    let center = pos2(row.right() - 12.0 - 9.0, row.center().y);
    let badge = Rect::from_center_size(center, size);
    ui.painter()
        .rect_filled(badge, badge.height() / 2.0, palette.text);
    if shown > 0.6 {
        ui.painter()
            .galley(center - galley.size() / 2.0, galley, palette.window);
    }
}

/// The height of a navigation row.
const NAV_ROW: f32 = 36.0;

/// The highlight behind the open page's navigation row, gliding from the
/// row that was open to the new one. Painted into `slot`, reserved before
/// the rows so it sits behind them.
fn nav_highlight(
    ui: &egui::Ui,
    palette: &Palette,
    slot: egui::layers::ShapeIdx,
    active: Option<Rect>,
) {
    let id = egui::Id::new("sidebar-nav-highlight");
    let ctx = ui.ctx();
    let shown = super::kit::motion::toward(
        ctx,
        id.with("shown"),
        active.is_some(),
        super::kit::motion::FEEDBACK,
    );
    let Some(target) = active.or_else(|| ctx.data(|data| data.get_temp::<Rect>(id))) else {
        return;
    };
    let top = super::kit::motion::glide(ctx, id.with("top"), target.top(), HIGHLIGHT_SLIDE);
    let rect = Rect::from_min_size(pos2(target.left(), top), target.size());
    if active.is_some() {
        ctx.data_mut(|data| data.insert_temp(id, target));
    }
    ui.painter().set(
        slot,
        egui::Shape::rect_filled(rect, 8.0, palette.surface_active.gamma_multiply(shown)),
    );
}

/// How long the open page's highlight takes to glide to a new row.
const HIGHLIGHT_SLIDE: f32 = 0.22;

/// Where the library's highlight was and is going: the open page it marks,
/// the row it left, and when it set off.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Highlight {
    key: egui::Id,
    from: Option<Rect>,
    shown: Option<Rect>,
    transition: super::kit::motion::Transition,
}

impl Highlight {
    fn moving_at(&self, now: f64) -> bool {
        self.from.is_some() && !self.transition.finished_at(now)
    }
}

/// Where the highlight is drawn at `now`, for the open page `key` whose row
/// sits at `to` (or is not on screen). Opening another page sets it gliding
/// from where it was drawn to the new row over `duration` seconds; it
/// follows the row while the list scrolls.
fn glide(
    before: Option<Highlight>,
    key: egui::Id,
    to: Option<Rect>,
    now: f64,
    duration: f32,
) -> (Option<Rect>, Highlight) {
    let highlight = match before {
        Some(before) if before.key == key => before,
        before => Highlight {
            key,
            from: before.and_then(|before| before.shown),
            shown: None,
            transition: super::kit::motion::Transition::at(now, duration),
        },
    };
    let shown = to.map(|to| match highlight.from {
        Some(from) if !highlight.transition.finished_at(now) => {
            from.lerp_towards(&to, highlight.transition.progress_at(now))
        }
        _ => to,
    });
    (shown, Highlight { shown, ..highlight })
}

/// Keep SoundCloud identities out of Spotify folders and edit targets.
fn soundcloud_rows(app: &App, needle: &str) -> Vec<(String, Page, Icon)> {
    let Some(user_id) = app.soundcloud_account.user().map(|user| user.user_id) else {
        return Vec::new();
    };
    let mut rows = vec![
        (
            gettext(app.locale, "Discover").into_owned(),
            Page::SoundCloud(crate::soundcloud::HOME.into()),
            Icon::Compass,
        ),
        (
            gettext(app.locale, "Likes").into_owned(),
            Page::SoundCloudLikes,
            Icon::Heart,
        ),
    ];
    if app.can_like_soundcloud() {
        rows.insert(
            1,
            (
                gettext(app.locale, "Your feed").into_owned(),
                Page::SoundCloud(crate::soundcloud::FEED.into()),
                Icon::Users,
            ),
        );
    }
    rows.push((
        if app.can_like_soundcloud() {
            gettext(app.locale, "Your uploads")
        } else {
            gettext(app.locale, "Uploads")
        }
        .into_owned(),
        Page::SoundCloud(crate::soundcloud::user_uri(user_id)),
        Icon::User,
    ));
    rows.extend(
        app.soundcloud_library
            .snapshot
            .playlists
            .iter()
            .filter_map(|playlist| {
                crate::soundcloud::playlist_id(&playlist.uri).map(|id| {
                    (
                        playlist.name.clone(),
                        Page::SoundCloud(crate::soundcloud::playlist_uri(id)),
                        Icon::Music,
                    )
                })
            }),
    );
    rows.extend(
        app.soundcloud_library
            .snapshot
            .artists
            .iter()
            .filter_map(|artist| {
                crate::soundcloud::user_id(&artist.uri).map(|id| {
                    (
                        artist.name.clone(),
                        Page::SoundCloud(crate::soundcloud::user_uri(id)),
                        Icon::User,
                    )
                })
            }),
    );
    rows.retain(|(name, _, _)| name.to_lowercase().contains(needle));
    rows
}

/// YouTube's rows: its page, the likes kept here, and the channels followed.
fn youtube_rows(app: &App, needle: &str) -> Vec<(String, Page, Icon)> {
    let mut rows = vec![
        (
            gettext(app.locale, "New uploads").into_owned(),
            Page::SoundCloud(crate::youtube::browse::HOME.into()),
            Icon::ListVideo,
        ),
        (
            gettext(app.locale, "Likes").into_owned(),
            Page::SoundCloud("youtube:likes".into()),
            Icon::Heart,
        ),
    ];
    rows.extend(app.youtube_channels().iter().map(|channel| {
        (
            channel.name.clone(),
            Page::SoundCloud(crate::youtube::browse::channel_uri(&channel.id)),
            Icon::User,
        )
    }));
    rows.retain(|(name, _, _)| name.to_lowercase().contains(needle));
    rows
}

/// One dropdown for YouTube, as for SoundCloud, closed each time the app starts.
fn youtube_section(app: &mut App, ui: &mut egui::Ui, needle: &str) {
    let palette = app.palette;
    let locale = app.locale;
    let open_id = egui::Id::new("sidebar-youtube-open");
    let open = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(open_id))
        .unwrap_or(false);
    let shown = soundcloud_rows_shown(open, needle);
    let inside = matches!(app.page(), Page::SoundCloud(uri) if uri.starts_with("youtube:"));
    let header = nav_row(
        ui,
        &palette,
        if shown {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        &gettext(locale, "YouTube"),
        inside && !shown,
    );
    if header.clicked() {
        ui.ctx().data_mut(|data| data.insert_temp(open_id, !shown));
    }
    header.context_menu(|ui| {
        let label = if let Some(profile) = app.youtube_account() {
            ui.label(
                gettext(locale, "Connected as {name}")
                    .replace("{name}", &app.private_text(&profile.name)),
            );
            "YouTube account"
        } else {
            "Connect YouTube"
        };
        if super::widgets::menu_item(ui, &palette, Some(Icon::User), label) {
            app.actions.push(Action::ShowDialog(Dialog::YouTubeConnect(
                Default::default(),
            )));
        }
    });
    if shown {
        if app.youtube_account().is_none()
            && needle.is_empty()
            && nav_row(ui, &palette, Icon::User, "Connect YouTube", false).clicked()
        {
            app.actions.push(Action::ShowDialog(Dialog::YouTubeConnect(
                Default::default(),
            )));
        }
        let rows = youtube_rows(app, needle);
        super::widgets::virtual_rows(ui, rows.len(), 40.0, |ui, index| {
            let (name, page, icon) = &rows[index];
            if nav_row(ui, &palette, *icon, name, app.page() == page).clicked() {
                app.actions.push(Action::Open(page.clone()));
            }
        });
    }
}

/// Where the dropdown's state lives. Not in settings: every launch starts with
/// it collapsed, so a long list of follows never fills the sidebar by itself.
fn soundcloud_open_id() -> egui::Id {
    egui::Id::new("sidebar-soundcloud-open")
}

/// Whether the dropdown's rows are on show: a library search always reaches
/// them, open or not.
fn soundcloud_rows_shown(open: bool, needle: &str) -> bool {
    open || !needle.is_empty()
}

fn soundcloud_section(app: &mut App, ui: &mut egui::Ui, needle: &str) {
    let palette = app.palette;
    let locale = app.locale;
    if app.soundcloud_account.user().is_none() {
        // It browses without an account; an account adds likes and a feed.
        let discover = Page::SoundCloud(crate::soundcloud::HOME.into());
        if nav_row(
            ui,
            &palette,
            Icon::Compass,
            &gettext(locale, "SoundCloud"),
            app.page() == &discover,
        )
        .clicked()
        {
            app.actions.push(Action::Open(discover));
        }
        if nav_row(
            ui,
            &palette,
            Icon::Music,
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
        return;
    }
    ui.add_space(8.0);
    let open = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(soundcloud_open_id()))
        .unwrap_or(false);
    let shown = soundcloud_rows_shown(open, needle);
    let playlists = app.soundcloud_library.snapshot.playlists.len();
    let artists = app.soundcloud_library.snapshot.artists.len();
    // Collapsed, the row stands for whichever of its pages is open.
    let inside = match app.page() {
        Page::SoundCloudLikes => true,
        Page::SoundCloud(uri) => crate::soundcloud::is_uri(uri),
        _ => false,
    };
    let header = nav_row(
        ui,
        &palette,
        if shown {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        &gettext(locale, "SoundCloud"),
        inside && !shown,
    )
    .on_hover_text(if shown {
        gettext(locale, "Collapse")
    } else {
        gettext(
            locale,
            "Show your likes, uploads, playlists and the artists you follow",
        )
    });
    if artists + playlists > 0 && !shown {
        ui.painter().text(
            header.rect.right_center() - vec2(10.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            (artists + playlists).to_string(),
            theme::regular(12.0),
            palette.dim,
        );
    }
    if header.clicked() {
        ui.ctx()
            .data_mut(|data| data.insert_temp(soundcloud_open_id(), !shown));
    }
    if app.soundcloud_reconnect
        && nav_row(
            ui,
            &palette,
            Icon::Music,
            &gettext(locale, "Reconnect SoundCloud"),
            false,
        )
        .clicked()
    {
        app.actions
            .push(Action::ShowDialog(Dialog::SoundCloudConnect(
                crate::soundcloud::connect::Draft {
                    advanced: true,
                    ..Default::default()
                },
            )));
    }
    header.context_menu(|ui| {
        if let Some(user) = app.soundcloud_account.user() {
            ui.label(
                gettext(locale, "Connected as {name}")
                    .replace("{name}", &app.private_text(&user.username)),
            );
        }
        if super::widgets::menu_item(
            ui,
            &palette,
            Some(Icon::Music),
            &gettext(locale, "Connect SoundCloud"),
        ) {
            app.actions
                .push(Action::ShowDialog(Dialog::SoundCloudConnect(
                    Default::default(),
                )));
        }
        if super::widgets::menu_item(
            ui,
            &palette,
            Some(Icon::LogOut),
            &gettext(locale, "Disconnect SoundCloud"),
        ) {
            app.actions.push(Action::DisconnectSoundCloud);
        }
    });
    if shown {
        let rows = soundcloud_rows(app, needle);
        super::widgets::virtual_rows(ui, rows.len(), 40.0, |ui, index| {
            let (name, page, icon) = &rows[index];
            if nav_row(ui, &palette, *icon, name, app.page() == page).clicked() {
                app.actions.push(Action::Open(page.clone()));
            }
        });
    }
    ui.add_space(8.0);
    theme::text(
        ui,
        gettext(locale, "Spotify"),
        theme::bold(13.0),
        palette.secondary,
    );
}

/// Draw Library navigation, shelf controls, search, and the visible rows.
/// Playlist ownership and text filters are applied before ordering and pin placement.
/// How far the floating sidebar has come out, while it does.
fn reveal_id() -> egui::Id {
    egui::Id::new("sidebar-reveal")
}

/// How far one step of the sidebar coming out has gone: each step starts
/// when the slide is `start` of the way out and takes the next 45%.
fn reveal_step(reveal: f32, start: f32) -> f32 {
    super::kit::motion::ease(((reveal - start) / 0.45).clamp(0.0, 1.0))
}

/// Starts a step of the sidebar coming out: it fades in and drops the
/// last 8 points into place.
fn begin_step(ui: &mut egui::Ui, reveal: f32, start: f32) {
    let step = reveal_step(reveal, start);
    ui.set_opacity(step);
    if step < 1.0 {
        ui.add_space((1.0 - step) * 8.0);
    }
}

/// Builds the library rows of `filter`, filtered by `needle` and ordered
/// by `sort` with pins first, exactly as the sidebar lists them.
fn build_entries(app: &App, filter: Filter, sort: LibrarySort, needle: &str) -> Vec<Entry> {
    let locale = app.locale;
    let art = EntryArt::of(app);
    let mut entries: Vec<Entry> = Vec::new();
    match filter {
        Filter::Playlists => playlist_rows(app, sort, needle, &mut entries),
        Filter::Albums => {
            for saved in &app.library.albums.items {
                let album = &saved.album;
                if !needle.is_empty()
                    && !album.name.to_lowercase().contains(needle)
                    && !album
                        .artists
                        .iter()
                        .any(|a| a.name.to_lowercase().contains(needle))
                {
                    continue;
                }
                let artists = crate::api::models::join_names(
                    album.artists.iter().map(|artist| artist.name.as_str()),
                );
                entries.push(Entry {
                    image: pick_image(&album.images, art.row).map(str::to_string),
                    grid_image: pick_image(&album.images, art.grid).map(str::to_string),
                    name: album.name.clone(),
                    subtitle: format!("{} • {artists}", app.album_kind_label(album)),
                    grid_subtitle: artists,
                    page: Page::Album(album.id.clone()),
                    uri: album.uri.clone(),
                    round: false,
                    liked: false,
                    owned: false,
                    editable: false,
                    playlist_index: None,
                    folder: None,
                    depth: 0,
                    added_at: saved_time(saved.added_at.as_deref()),
                });
            }
        }
        Filter::Artists => {
            for artist in &app.library.artists.items {
                if !needle.is_empty() && !artist.name.to_lowercase().contains(needle) {
                    continue;
                }
                entries.push(Entry {
                    image: pick_image(&artist.images, art.row).map(str::to_string),
                    grid_image: pick_image(&artist.images, art.grid).map(str::to_string),
                    name: artist.name.clone(),
                    subtitle: gettext(locale, "Artist").into_owned(),
                    grid_subtitle: String::new(),
                    page: Page::from_uri(&artist.uri).unwrap_or(Page::Search),
                    uri: artist.uri.clone(),
                    round: true,
                    liked: false,
                    owned: false,
                    editable: false,
                    playlist_index: None,
                    folder: None,
                    depth: 0,
                    added_at: None,
                });
            }
        }
        Filter::Podcasts => {
            for saved in &app.library.shows.items {
                let show = &saved.show;
                // Audiobooks arrive as shows, but librespot can't play them.
                if app.audiobook_shows.contains(&show.uri) {
                    continue;
                }
                if !needle.is_empty() && !show.name.to_lowercase().contains(needle) {
                    continue;
                }
                entries.push(Entry {
                    image: pick_image(&show.images, art.row).map(str::to_string),
                    grid_image: pick_image(&show.images, art.grid).map(str::to_string),
                    name: show.name.clone(),
                    // Translators: {publisher} is the podcast's publisher.
                    subtitle: gettext(locale, "Podcast • {publisher}")
                        .replace("{publisher}", &show.publisher),
                    grid_subtitle: show.publisher.clone(),
                    page: Page::Show(show.id.clone()),
                    uri: show.uri.clone(),
                    round: false,
                    liked: false,
                    owned: false,
                    editable: false,
                    playlist_index: None,
                    folder: None,
                    depth: 0,
                    added_at: saved_time(saved.added_at.as_deref()),
                });
            }
        }
    }

    order_entries(app, filter, sort, &mut entries);
    entries
}

/// The library rows last built, and the [`entries_key`] they were built for.
#[derive(Clone)]
struct EntriesCache {
    key: u64,
    entries: Arc<Vec<Entry>>,
}

fn entries_cache_id() -> egui::Id {
    egui::Id::new("sidebar-entries-cache")
}

/// The library rows for `key`: the ones built last while nothing they are
/// built from has changed, or fresh ones from `build`. Building and sorting
/// a large library every frame allocates every row's text anew.
fn cached_entries(
    ctx: &egui::Context,
    key: u64,
    build: impl FnOnce() -> Vec<Entry>,
) -> Arc<Vec<Entry>> {
    let id = entries_cache_id();
    if let Some(cache) = ctx
        .data(|data| data.get_temp::<EntriesCache>(id))
        .filter(|cache| cache.key == key)
    {
        return cache.entries;
    }
    let entries = Arc::new(build());
    ctx.data_mut(|data| {
        data.insert_temp(
            id,
            EntriesCache {
                key,
                entries: Arc::clone(&entries),
            },
        );
    });
    entries
}

/// A fingerprint of everything [`build_entries`] reads: the shelf, sort,
/// search, language and artwork sizes, the orders and pins, and each shown
/// field of every row the shelf could list. It hashes in place, without
/// allocating, so it is cheap to take every frame; any change to what a row
/// shows or where it sorts changes it.
fn entries_key(app: &App, filter: Filter, sort: LibrarySort, needle: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    let state = &mut hasher;
    std::mem::discriminant(&filter).hash(state);
    std::mem::discriminant(&sort).hash(state);
    needle.hash(state);
    std::mem::discriminant(&app.locale).hash(state);
    let art = EntryArt::of(app);
    art.row.hash(state);
    art.grid.hash(state);
    art.hide_own_name.hash(state);
    app.user_id().hash(state);
    // What `order_entries` reads beyond the rows themselves.
    app.recent_contexts.hash(state);
    app.settings.sidebar_order.hash(state);
    app.settings.pinned_contexts.hash(state);
    app.settings.liked_songs_pinned.hash(state);
    match filter {
        Filter::Playlists => hash_playlist_shelf(app, art, state),
        Filter::Albums => {
            app.library.albums.items.len().hash(state);
            for saved in &app.library.albums.items {
                let album = &saved.album;
                album.name.hash(state);
                album.artists.len().hash(state);
                for artist in &album.artists {
                    artist.name.hash(state);
                }
                pick_image(&album.images, art.row).hash(state);
                pick_image(&album.images, art.grid).hash(state);
                app.album_kind_label(album).hash(state);
                album.id.hash(state);
                album.uri.hash(state);
                saved.added_at.hash(state);
            }
        }
        Filter::Artists => {
            app.library.artists.items.len().hash(state);
            for artist in &app.library.artists.items {
                artist.name.hash(state);
                pick_image(&artist.images, art.row).hash(state);
                pick_image(&artist.images, art.grid).hash(state);
                artist.uri.hash(state);
            }
        }
        Filter::Podcasts => {
            app.library.shows.items.len().hash(state);
            for saved in &app.library.shows.items {
                let show = &saved.show;
                app.audiobook_shows.contains(&show.uri).hash(state);
                show.name.hash(state);
                show.publisher.hash(state);
                pick_image(&show.images, art.row).hash(state);
                pick_image(&show.images, art.grid).hash(state);
                show.id.hash(state);
                show.uri.hash(state);
                saved.added_at.hash(state);
            }
        }
    }
    hasher.finish()
}

/// The playlist shelf's part of [`entries_key`]: Liked Songs, the folder
/// tree and which folders are rolled up, every library playlist, and the
/// mixed playlists with what picks their covers.
fn hash_playlist_shelf(app: &App, art: EntryArt, state: &mut DefaultHasher) {
    use crate::player::RootlistEntry;
    app.library.liked.total.hash(state);
    app.settings.library_by_you.hash(state);
    app.rootlist.len().hash(state);
    for row in &app.rootlist {
        match row {
            RootlistEntry::Playlist(uri) => {
                0u8.hash(state);
                uri.hash(state);
            }
            RootlistEntry::FolderStart { id, name } => {
                1u8.hash(state);
                id.hash(state);
                name.hash(state);
                app.collapsed_folders.contains(id).hash(state);
            }
            RootlistEntry::FolderEnd => 2u8.hash(state),
        }
    }
    let playlists = app.library.playlists.get();
    playlists.is_some().hash(state);
    for playlist in playlists.into_iter().flatten() {
        playlist.name.hash(state);
        playlist.uri.hash(state);
        pick_image(&playlist.images, art.row).hash(state);
        pick_image(&playlist.images, art.grid).hash(state);
        playlist.owner_name().hash(state);
        playlist.owner.id.hash(state);
        app.can_edit_playlist(playlist).hash(state);
    }
    // A mixed playlist's cover is its first song with one: Spotify's art,
    // or else the cover in a local file, unless that file was found to
    // hold none. Songs after the first with Spotify's art never show.
    app.mixed_playlists.playlists.len().hash(state);
    for playlist in &app.mixed_playlists.playlists {
        playlist.id.hash(state);
        playlist.name.hash(state);
        playlist.created.hash(state);
        playlist.entries.len().hash(state);
        for entry in &playlist.entries {
            entry.track.uri.hash(state);
            let image = entry.track.image(MIXED_ART);
            image.hash(state);
            if image.is_some() {
                break;
            }
        }
    }
    // Which local files there are: one scan of the folder from another, as
    // the track table tells them apart, and the covers found missing so far.
    app.local_files
        .as_ref()
        .map(|(folder, files)| (folder, Arc::as_ptr(files), files.len()))
        .hash(state);
    app.backend.art().coverless_count().hash(state);
}

fn contents(app: &mut App, ui: &mut egui::Ui, grid_art: Option<Rect>) {
    let palette = app.palette;
    let page = app.page().clone();
    let locale = app.locale;
    let reveal = ui
        .ctx()
        .data(|data| data.get_temp::<f32>(reveal_id()))
        .unwrap_or(1.0);
    begin_step(ui, reveal, 0.2);
    ui.add_space(4.0);
    let spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 2.0;
    let highlight = ui.painter().add(egui::Shape::Noop);
    let home = nav_row(
        ui,
        &palette,
        Icon::House,
        &gettext(locale, "Home"),
        page == Page::Home,
    );
    if home.clicked() {
        app.actions.push(Action::Open(Page::Home));
    }
    let search = nav_row(
        ui,
        &palette,
        Icon::Search,
        &gettext(locale, "Search"),
        page == Page::Search,
    );
    if search.clicked() {
        app.actions.push(Action::FocusSearch);
    }
    let unread = super::group::unread(app, ui.ctx());
    let group = nav_row(
        ui,
        &palette,
        Icon::Users,
        &gettext(locale, "Group"),
        page == Page::Group,
    );
    unread_badge(ui, &palette, group.rect, unread);
    super::kit::flight::target(ui.ctx(), super::kit::flight::GROUP, group.rect);
    super::kit::flight::paint_landing(ui, &palette, super::kit::flight::GROUP, group.rect, 8.0);
    if group.clicked() {
        app.actions.push(Action::Open(Page::Group));
    }
    let active = match page {
        Page::Home => Some(home.rect),
        Page::Search => Some(search.rect),
        Page::Group => Some(group.rect),
        _ => None,
    };
    nav_highlight(ui, &palette, highlight, active);
    ui.spacing_mut().item_spacing.y = spacing;
    begin_step(ui, reveal, 0.38);
    ui.add_space(10.0);
    ui.painter().hline(
        ui.max_rect().x_range().shrink(4.0),
        ui.cursor().top(),
        egui::Stroke::new(1.0, palette.outline),
    );
    ui.add_space(10.0);

    let filter_id = egui::Id::new("sidebar-filter");
    let mut filter = ui
        .data(|data| data.get_temp::<Filter>(filter_id))
        .unwrap_or_default();
    let show_search_id = egui::Id::new("sidebar-show-search");
    let mut show_search = ui
        .data(|data| data.get_temp::<bool>(show_search_id))
        .unwrap_or(false);

    let mut focus_search = false;

    ui.horizontal(|ui| {
        ui.add_space(6.0);
        theme::icon(ui, Icon::Library, 22.0, palette.secondary);
        ui.add_space(2.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if theme::icon_button(
                ui,
                Icon::PanelLeft,
                16.0,
                palette.secondary,
                palette.text,
                super::keys::platform_shortcut(
                    &gettext(locale, "Hide sidebar (Ctrl+B)"),
                    &gettext(locale, "Hide sidebar (Cmd+B)"),
                ),
            )
            .clicked()
            {
                app.actions.push(Action::ToggleSidebar);
            }
            let grid = app.settings.sidebar_grid;
            let (icon, label) = if grid {
                (Icon::LayoutList, gettext(locale, "Show as list"))
            } else {
                (Icon::LayoutGrid, gettext(locale, "Show as grid"))
            };
            if theme::icon_button(ui, icon, 16.0, palette.secondary, palette.text, &label).clicked()
            {
                app.actions.push(Action::SetLibraryGrid(!grid));
            }
            let create = theme::icon_button(
                ui,
                Icon::Plus,
                16.0,
                palette.secondary,
                palette.text,
                &gettext(locale, "Create a playlist"),
            );
            egui::Popup::menu(&create)
                .frame(super::widgets::menu_frame(&palette))
                .show(|ui| {
                    if super::widgets::menu_item(
                        ui,
                        &palette,
                        Some(Icon::Plus),
                        &gettext(locale, "New playlist"),
                    ) {
                        app.actions.push(Action::ShowDialog(Dialog::CreatePlaylist {
                            name: String::new(),
                            public: false,
                            add_uris: Vec::new(),
                        }));
                    }
                    if super::widgets::menu_item(
                        ui,
                        &palette,
                        Some(Icon::Plus),
                        &gettext(locale, "New mixed playlist"),
                    ) {
                        app.actions.push(Action::ShowDialog(Dialog::MixedPlaylist {
                            id: None,
                            name: String::new(),
                            description: String::new(),
                            tracks: Vec::new(),
                        }));
                    }
                });
            if theme::icon_button(
                ui,
                Icon::Search,
                16.0,
                palette.secondary,
                palette.text,
                &gettext(locale, "Search Your Library"),
            )
            .clicked()
            {
                show_search = !show_search;
                if show_search {
                    focus_search = true;
                } else {
                    app.library.filter.clear();
                }
            }
            // The buttons come first; the heading takes the space left,
            // a little smaller where a translation runs long, and gives way
            // to them in the narrowest sidebar, where the icon still names
            // the section.
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let heading = gettext(locale, "Library");
                let room = ui.available_width() - 6.0;
                let fits = [15.0, 14.0, 13.0].into_iter().find(|&size| {
                    ui.painter()
                        .layout_no_wrap(heading.to_string(), theme::bold(size), palette.text)
                        .size()
                        .x
                        <= room
                });
                if let Some(size) = fits {
                    theme::text(ui, heading, theme::bold(size), palette.text);
                }
            });
        });
    });
    ui.add_space(6.0);
    if filter == Filter::Podcasts {
        filter = Filter::Playlists;
    }

    ui.horizontal_wrapped(|ui| {
        theme::pill_group(ui, &palette, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (value, label) in [
                (Filter::Playlists, gettext(locale, "Playlists")),
                (Filter::Albums, gettext(locale, "Albums")),
                (Filter::Artists, gettext(locale, "Artists")),
            ] {
                if theme::soft_button(ui, &palette, None, &label, filter == value).clicked() {
                    filter = value;
                }
            }
        })
    });
    let sort = selected_sort(app, filter);
    ui.data_mut(|data| {
        data.insert_temp(filter_id, filter);
        data.insert_temp(show_search_id, show_search);
    });
    if show_search {
        ui.add_space(4.0);
        let opened = super::kit::motion::opening(
            ui.ctx(),
            egui::Id::new("sidebar-search-open"),
            super::kit::motion::POPOVER * 1.5,
        );
        let layer = ui.layer_id();
        let start = super::kit::motion::mark(ui.ctx(), layer);
        let opacity = ui.opacity();
        ui.multiply_opacity(opened.max(0.02));
        let response = super::widgets::search_field(
            ui,
            &palette,
            app.locale,
            egui::Id::new("sidebar-search"),
            &mut app.library.filter,
            &gettext(locale, "Search in Your Library"),
            ui.available_width() - 4.0,
        );
        ui.set_opacity(opacity);
        super::kit::motion::shift_since(ui.ctx(), layer, start, vec2(0.0, (opened - 1.0) * 10.0));
        if focus_search {
            response.request_focus();
        }
    }
    ui.add_space(6.0);

    // Make sure the selected shelf is loading.
    match filter {
        Filter::Playlists => {}
        Filter::Albums => {
            if !app.library.albums.loading
                && app.library.albums.error.is_none()
                && (!app.library.albums.loaded_once
                    || (sort != LibrarySort::Library && app.library.albums.can_load_more()))
            {
                app.actions.push(Action::LoadMore(Page::Albums));
            }
        }
        Filter::Artists => {
            if !app.library.artists.loading
                && app.library.artists.error.is_none()
                && (!app.library.artists.loaded_once
                    || (sort != LibrarySort::Library && app.library.artists.can_load_more()))
            {
                app.actions.push(Action::LoadMore(Page::Artists));
            }
        }
        Filter::Podcasts => {
            if !app.library.shows.loading
                && app.library.shows.error.is_none()
                && (!app.library.shows.loaded_once
                    || (sort != LibrarySort::Library && app.library.shows.can_load_more()))
            {
                app.actions.push(Action::LoadMore(Page::Podcasts));
            }
        }
    }

    let needle = app.library.filter.trim().to_lowercase();
    let mut loading = false;
    let mut error: Option<String> = None;
    let mut more_page: Option<Page> = None;
    match filter {
        Filter::Playlists => match &app.library.playlists {
            Loadable::Loaded(_) => {}
            Loadable::Loading | Loadable::NotLoaded => loading = true,
            Loadable::Failed(message) => error = Some(message.clone()),
        },
        Filter::Albums => {
            loading = app.library.albums.loading && app.library.albums.items.is_empty();
            error = app.library.albums.error.clone();
            if app.library.albums.error.is_none() && app.library.albums.can_load_more() {
                more_page = Some(Page::Albums);
            }
        }
        Filter::Artists => {
            loading = app.library.artists.loading && app.library.artists.items.is_empty();
            error = app.library.artists.error.clone();
            if app.library.artists.error.is_none() && app.library.artists.can_load_more() {
                more_page = Some(Page::Artists);
            }
        }
        Filter::Podcasts => {
            loading = app.library.shows.loading && app.library.shows.items.is_empty();
            error = app.library.shows.error.clone();
            if app.library.shows.error.is_none() && app.library.shows.can_load_more() {
                more_page = Some(Page::Podcasts);
            }
        }
    }

    let key = entries_key(app, filter, sort, &needle);
    let entries = cached_entries(ui.ctx(), key, || build_entries(app, filter, sort, &needle));
    let custom_order = filter == Filter::Playlists && sort == LibrarySort::Local;
    let pins = app.settings.library_pins();
    let pinned_rows = entries
        .iter()
        .take_while(|entry| pins.iter().any(|key| key == entry.ordering_key()))
        .count();
    let playing_context = app.playing_context_uri();
    let context_playing = app.believed_playing();
    let current_page = app.page().clone();

    begin_step(ui, reveal, 0.55);
    crate::autoscroll::show(
        ui,
        egui::ScrollArea::vertical()
            .id_salt("sidebar-list")
            .auto_shrink([false, false])
            // The last row scrolls clear of the player.
            .content_margin(egui::Margin {
                bottom: crate::theme::PLAYER_BAR_HEIGHT as i8,
                ..Default::default()
            }),
        egui::Vec2b::new(false, true),
        |ui| {
            if egui::DragAndDrop::has_payload_of_type::<DragTrack>(ui.ctx())
                || egui::DragAndDrop::has_payload_of_type::<DragEntry>(ui.ctx())
            {
                super::widgets::scroll_during_drag(ui);
            }
            // Scrolls away with the list, so a short window keeps its room for rows.
            ui.horizontal_wrapped(|ui| {
                sort_menu(app, ui, filter, sort);
                if filter == Filter::Playlists {
                    // Translators: Library filter for playlists created by the signed-in user.
                    let label = gettext(locale, "By You");
                    let by_you = app.settings.library_by_you;
                    let response = theme::soft_button(ui, &palette, None, &label, by_you);
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::Button,
                            ui.is_enabled(),
                            by_you,
                            &*label,
                        )
                    });
                    if response.clicked() {
                        app.actions.push(Action::SetLibraryByYou(!by_you));
                    }
                }
            });
            ui.add_space(6.0);
            youtube_section(app, ui, &needle);
            if app.friends_feed.account.is_some()
                && "shared files".contains(&needle)
                && nav_row(
                    ui,
                    &palette,
                    Icon::Users,
                    &gettext(locale, "Shared files"),
                    false,
                )
                .clicked()
            {
                app.actions.push(Action::OpenSharedFiles);
            }
            soundcloud_section(app, ui, &needle);
            if loading {
                super::widgets::loading_row(ui, &palette, app.locale);
            }
            if let Some(error) = &error {
                super::widgets::error_row(ui, app, error, None);
            }
            if entries.is_empty() && !loading && error.is_none() {
                ui.add_space(12.0);
                theme::subtle(
                    ui,
                    &palette,
                    &if needle.is_empty() {
                        gettext(app.locale, "Nothing here yet.")
                    } else {
                        gettext(app.locale, "No matches.")
                    },
                );
            }
            if app.settings.sidebar_grid {
                library_grid(
                    app,
                    ui,
                    &entries,
                    filter,
                    custom_order,
                    pinned_rows,
                    grid_art,
                );
                if let Some(page) = more_page {
                    super::widgets::load_more_when_near_end(ui, app, page, true);
                }
                ui.add_space(grid_art.map_or(0.0, |rect| ui.max_rect().bottom() - rect.top()));
                return;
            }

            let compact = app.settings.sidebar_compact;
            let row_height = if compact {
                COMPACT_ROW_HEIGHT
            } else {
                DEFAULT_ROW_HEIGHT
            };
            // Calculate drop positions from fixed row height because rows shift
            // before drawing.
            let list_top = ui.cursor().top();
            let pointer = ui.ctx().pointer_latest_pos().filter(|pos| {
                pos.y >= list_top
                    && ui.clip_rect().contains(*pos)
                    && ui.rect_contains_pointer(ui.clip_rect())
            });
            // Tracks may drop on Liked Songs or playlists that take songs
            // from this account.
            let dragging_song = egui::DragAndDrop::has_payload_of_type::<DragTrack>(ui.ctx());
            let drop_target = dragging_song
                .then_some(pointer)
                .flatten()
                .map(|pos| ((pos.y - list_top) / row_height).floor())
                .filter(|row| *row >= 0.0 && *row < entries.len() as f32)
                .map(|row| row as usize)
                .filter(|row| entries[*row].liked || entries[*row].editable);
            // Sidebar entries, including Liked Songs, drop between rows.
            let reordering = egui::DragAndDrop::has_payload_of_type::<DragEntry>(ui.ctx());
            let reorder_slot = reordering.then_some(pointer).flatten().map(|pos| {
                (((pos.y - list_top) / row_height).round().max(0.0) as usize).min(entries.len())
            });
            let art = app.backend.art().clone();
            // The open page's highlight is painted under the rows once they
            // are laid out, so it can glide from the row that was open.
            let highlight_slot = ui.painter().add(egui::Shape::Noop);
            let mut active_rect = None;
            super::widgets::wave_on_change(ui.ctx(), "sidebar", format!("{filter:?} {sort:?}"));
            super::widgets::virtual_rows(ui, entries.len(), row_height, |ui, index| {
                let entry = &entries[index];
                if !app.settings.sidebar_compact
                    && let Some(image) = &entry.image
                {
                    // Prepare the enlarged preview before this row is opened.
                    app.softened_covers.texture(ui.ctx(), &art, image);
                }
                let droppable = entry.liked || entry.editable;
                let drop_hover = drop_target == Some(index);
                let active = entry.folder.is_none() && entry.page == current_page;
                // Liked Songs has no URI of its own here; Spotify plays it
                // as the account's collection context.
                let current = entry_is_playing_context(entry, playing_context.as_deref());
                let playing = context_playing && current;
                let pinned = pins.iter().any(|key| key == entry.ordering_key());
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), row_height));
                let id = ui.id().with((
                    "library-row",
                    &entry.uri,
                    entry.liked,
                    entry.folder.as_ref().map(|(id, _, _)| id),
                ));
                let response = ui.interact(rect, id, Sense::click_and_drag());
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        active,
                        if let Some((_, collapsed, _)) = &entry.folder {
                            app.locale.folder_state_label(&entry.name, *collapsed)
                        } else {
                            entry.name.clone()
                        },
                    )
                });
                // Animate rows around the current track or entry drop target.
                let shift = ui.ctx().animate_value_with_time(
                    ui.id().with(("drop-shift", index)),
                    if let Some(slot) = reorder_slot {
                        if index < slot { -4.0 } else { 4.0 }
                    } else {
                        match drop_target {
                            Some(target) if index < target => -4.0,
                            Some(target) if index > target => 4.0,
                            _ => 0.0,
                        }
                    },
                    crate::motion::seconds(ui.ctx(), 0.12),
                );
                let rect = rect.translate(vec2(0.0, shift));
                // Set when the cover play button takes a click, so a double
                // click on it does not also play from the row.
                let mut cover_took_click = false;
                // The open page's own fill is painted under the rows, by
                // `highlight_slot`.
                if active {
                    active_rect = Some(rect);
                }
                if ui.is_rect_visible(rect) {
                    if !active && response.hovered() {
                        let light = palette.surface_hover.gamma_multiply(0.6);
                        if !super::widgets::claim_row_glide(ui.ctx(), rect, light) {
                            ui.painter().rect_filled(rect, CornerRadius::same(6), light);
                        }
                    }
                    super::kit::motion::ripple(ui, &response, rect, palette.text);
                    let held = super::kit::motion::toward(
                        ui.ctx(),
                        response.id.with("drop-held"),
                        drop_hover,
                        super::kit::motion::FEEDBACK,
                    );
                    if held > 0.0 && !drop_hover {
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(6),
                            palette.accent.gamma_multiply(0.18 * held),
                        );
                    }
                    if drop_hover {
                        // It breathes, to say it will take what is held over it.
                        let breath = (ui.input(|input| input.time) * 5.0).sin() as f32 * 0.5 + 0.5;
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(6),
                            palette.accent.gamma_multiply((0.14 + 0.1 * breath) * held),
                        );
                        if crate::motion::seconds(ui.ctx(), 1.0) > 0.0 {
                            theme::animation_frame(ui.ctx(), std::time::Duration::from_millis(16));
                        }
                        ui.painter().rect_stroke(
                            rect,
                            CornerRadius::same(6),
                            egui::Stroke::new(1.5, palette.accent),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let name_color = if playing {
                        palette.accent
                    } else {
                        palette.text
                    };
                    let indent = f32::from(entry.depth) * 14.0;
                    if let Some((_, collapsed, _)) = &entry.folder {
                        let chevron = if *collapsed {
                            Icon::ChevronRight
                        } else {
                            Icon::ChevronDown
                        };
                        let left = rect.left() + LIBRARY_ITEM_PADDING + indent;
                        chevron.image(palette.secondary, 16.0).paint_at(
                            ui,
                            Rect::from_center_size(
                                pos2(left + 8.0, rect.center().y),
                                Vec2::splat(16.0),
                            ),
                        );
                        Icon::Library.image(palette.secondary, 20.0).paint_at(
                            ui,
                            Rect::from_center_size(
                                pos2(left + 30.0, rect.center().y),
                                Vec2::splat(20.0),
                            ),
                        );
                        let text_left = left + 46.0;
                        let text_right = rect.right() - LIBRARY_ITEM_PADDING;
                        let painter = ui.painter().with_clip_rect(Rect::from_min_max(
                            pos2(text_left, rect.top()),
                            pos2(text_right, rect.bottom()),
                        ));
                        crate::bidi::paint_line(
                            &painter,
                            text_left,
                            text_right,
                            rect.center().y - if compact { 0.0 } else { 9.0 },
                            &entry.name,
                            theme::medium(if compact { 13.5 } else { 14.0 }),
                            name_color,
                        );
                        if !compact {
                            crate::bidi::paint_line(
                                &painter,
                                text_left,
                                text_right,
                                rect.center().y + 10.0,
                                &entry.subtitle,
                                theme::regular(12.5),
                                palette.secondary,
                            );
                        }
                    } else if compact {
                        let text_left = rect.left() + LIBRARY_ITEM_PADDING + indent;
                        let text_right = rect.right()
                            - if playing || pinned {
                                28.0
                            } else {
                                LIBRARY_ITEM_PADDING
                            };
                        let painter = ui.painter().with_clip_rect(Rect::from_min_max(
                            pos2(text_left, rect.top()),
                            pos2(text_right, rect.bottom()),
                        ));
                        crate::bidi::paint_line(
                            &painter,
                            text_left,
                            text_right,
                            rect.center().y,
                            &entry.name,
                            theme::medium(13.5),
                            name_color,
                        );
                    } else {
                        let cover_rect = Rect::from_center_size(
                            pos2(
                                rect.left() + LIBRARY_ITEM_PADDING + indent + 22.0,
                                rect.center().y,
                            ),
                            Vec2::splat(ROW_ART),
                        );
                        if response.clicked() && entry.folder.is_none() {
                            super::kit::shared::launch(
                                ui.ctx(),
                                entry.image.as_deref(),
                                cover_rect,
                                if entry.round { 22.0 } else { 6.0 },
                            );
                        }
                        // The cover steps forward under the pointer.
                        let lift = super::kit::motion::spring(
                            ui.ctx(),
                            response.id.with("cover-lift"),
                            if response.hovered() { 1.5 } else { 0.0 },
                            super::kit::motion::LIVELY,
                        );
                        if entry.liked {
                            liked_cover(ui, cover_rect.expand(lift), 6.0);
                        } else {
                            super::widgets::paint_cover(
                                ui,
                                &palette,
                                entry.image.as_deref(),
                                cover_rect.expand(lift),
                                if entry.round { 22.0 } else { 6.0 },
                                if entry.round { Icon::User } else { Icon::Music },
                                Some(app.backend.art()),
                            );
                        }
                        let text_left = cover_rect.right() + 12.0;
                        let text_right = rect.right()
                            - if playing || pinned {
                                28.0
                            } else {
                                LIBRARY_ITEM_PADDING
                            };
                        let painter = ui.painter().with_clip_rect(Rect::from_min_max(
                            pos2(text_left, rect.top()),
                            pos2(text_right, rect.bottom()),
                        ));
                        crate::bidi::paint_line(
                            &painter,
                            text_left,
                            text_right,
                            rect.center().y - 9.0,
                            &entry.name,
                            theme::medium(14.0),
                            name_color,
                        );
                        crate::bidi::paint_line(
                            &painter,
                            text_left,
                            text_right,
                            rect.center().y + 10.0,
                            &entry.subtitle,
                            theme::regular(12.5),
                            palette.secondary,
                        );
                        // Hovering the art offers to play right from here.
                        cover_took_click = cover_play_button(
                            app, ui, entry, index, cover_rect, &response, current,
                        );
                    }
                    if playing {
                        let icon_rect = Rect::from_center_size(
                            pos2(rect.right() - 16.0, rect.center().y),
                            Vec2::splat(16.0),
                        );
                        super::kit::motion::equalizer(ui, icon_rect, palette.accent);
                    } else if pinned {
                        let icon_rect = Rect::from_center_size(
                            pos2(rect.right() - 16.0, rect.center().y),
                            Vec2::splat(13.0),
                        );
                        Icon::Pin
                            .image(palette.secondary, 13.0)
                            .paint_at(ui, icon_rect);
                    }
                    // Rows that cannot take the song step back a little.
                    if dragging_song && !droppable {
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(6),
                            palette.panel.gamma_multiply(0.5),
                        );
                    }
                }
                finish_entry_interaction(
                    app,
                    ui,
                    &response,
                    entry,
                    cover_took_click,
                    custom_order,
                    true,
                );
            });
            let key = egui::Id::new(&current_page);
            let id = ui.id().with("library-highlight");
            let now = ui.input(|input| input.time);
            let duration = crate::motion::seconds(ui.ctx(), HIGHLIGHT_SLIDE);
            let before = ui.ctx().data(|data| data.get_temp::<Highlight>(id));
            let (shown, highlight) = glide(before, key, active_rect, now, duration);
            ui.ctx().data_mut(|data| data.insert_temp(id, highlight));
            if let Some(shown) = shown {
                if highlight.moving_at(now) {
                    ui.ctx().request_repaint();
                }
                ui.painter().set(
                    highlight_slot,
                    // Lighter than whatever is behind it, or the song's glow
                    // can rise to its colour and hide it.
                    egui::Shape::rect_filled(shown, CornerRadius::same(6), palette.surface_active),
                );
            }
            if let Some(slot) = reorder_slot {
                // A line in the gap the rows opened, so the eye lands
                // where the row will.
                let y = list_top + slot as f32 * row_height;
                ui.painter().hline(
                    ui.max_rect().x_range().shrink(6.0),
                    y,
                    egui::Stroke::new(2.0, palette.accent),
                );
                if ui.input(|input| input.pointer.button_released(egui::PointerButton::Primary))
                    && let Some(drag) = egui::DragAndDrop::take_payload::<DragEntry>(ui.ctx())
                {
                    if filter == Filter::Playlists {
                        drop_playlist_row(app, &entries, pinned_rows, slot, &drag.uri);
                    } else {
                        drop_row(app, &entries, pinned_rows, slot, &drag.uri);
                    }
                }
            }
            if let Some(page) = more_page {
                super::widgets::load_more_when_near_end(ui, app, page, true);
            }
        },
    );
}

const EXPANDED_ART_GAP: f32 = 10.0;
const LIBRARY_ITEM_PADDING: f32 = 8.0;
/// The cover of a list row.
const ROW_ART: f32 = 44.0;
const GRID_MIN_CARD_WIDTH: f32 = 108.0;
const GRID_MAX_COLUMNS: usize = 4;
const GRID_TEXT_HEIGHT: f32 = 44.0;

#[derive(Clone, Copy)]
struct GridLayout {
    columns: usize,
    card_width: f32,
    card_height: f32,
    row_height: f32,
}

fn grid_layout(width: f32) -> GridLayout {
    let columns = ((width / GRID_MIN_CARD_WIDTH).floor() as usize).clamp(2, GRID_MAX_COLUMNS);
    let card_width = (width / columns as f32).max(1.0);
    let card_height = card_width + GRID_TEXT_HEIGHT;
    GridLayout {
        columns,
        card_width,
        card_height,
        row_height: card_height,
    }
}

fn paint_grid_text(
    ui: &egui::Ui,
    rect: Rect,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
) {
    let galley = crate::bidi::layout(
        ui.painter(),
        text,
        font,
        color,
        rect.width(),
        1,
        Some(crate::bidi::ELLIPSIS),
    );
    ui.painter()
        .galley(crate::bidi::galley_pos(rect, &galley), galley, color);
}

fn grid_reorder_slot(
    pointer: egui::Pos2,
    origin: egui::Pos2,
    layout: GridLayout,
    count: usize,
) -> usize {
    let row = ((pointer.y - origin.y) / layout.row_height)
        .floor()
        .max(0.0) as usize;
    let column = ((pointer.x - origin.x) / layout.card_width)
        .floor()
        .max(0.0)
        .min((layout.columns - 1) as f32) as usize;
    let after = pointer.x - origin.x - column as f32 * layout.card_width > layout.card_width / 2.0;
    (row * layout.columns + column + usize::from(after)).min(count)
}

fn library_grid(
    app: &mut App,
    ui: &mut egui::Ui,
    entries: &[Entry],
    filter: Filter,
    custom_order: bool,
    pinned_rows: usize,
    grid_art: Option<Rect>,
) {
    if entries.is_empty() {
        return;
    }
    let palette = app.palette;
    let pins = app.settings.library_pins();
    let playing_context = app.playing_context_uri();
    let context_playing = app.believed_playing();
    let current_page = app.page().clone();
    let layout = grid_layout(ui.available_width());
    let origin = ui.cursor().min;
    let pointer = ui.ctx().pointer_latest_pos().filter(|pos| {
        pos.y >= origin.y
            && ui.clip_rect().contains(*pos)
            && ui.rect_contains_pointer(ui.clip_rect())
            && !grid_art.is_some_and(|art| art.contains(*pos))
    });
    let dragging_song = egui::DragAndDrop::has_payload_of_type::<DragTrack>(ui.ctx());
    let reordering = egui::DragAndDrop::has_payload_of_type::<DragEntry>(ui.ctx());
    let reorder_slot = reordering
        .then_some(pointer)
        .flatten()
        .map(|pointer| grid_reorder_slot(pointer, origin, layout, entries.len()));
    let row_count = entries.len().div_ceil(layout.columns);
    let grid_id = ui.unique_id().with("library-grid");

    super::widgets::virtual_rows(ui, row_count, layout.row_height, |ui, row| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let start = row * layout.columns;
            let end = (start + layout.columns).min(entries.len());
            for index in start..end {
                let entry = &entries[index];
                let entry_id = (
                    entry.ordering_key(),
                    entry.liked,
                    entry.folder.as_ref().map(|(id, _, _)| id.as_str()),
                );
                ui.scope_builder(egui::UiBuilder::new().id(grid_id.with(entry_id)), |ui| {
                    let active = entry.folder.is_none() && entry.page == current_page;
                    let playing_here = entry_is_playing_context(entry, playing_context.as_deref());
                    let playing = context_playing && playing_here;
                    let pinned = pins.iter().any(|key| key == entry.ordering_key());
                    let droppable = entry.liked || entry.editable;
                    let (rect, response) = ui.allocate_exact_size(
                        vec2(layout.card_width, layout.card_height),
                        Sense::click_and_drag(),
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::Button,
                            ui.is_enabled(),
                            active,
                            if let Some((_, collapsed, _)) = &entry.folder {
                                app.locale.folder_state_label(&entry.name, *collapsed)
                            } else {
                                entry.name.clone()
                            },
                        )
                    });
                    let cover_rect = Rect::from_min_size(
                        rect.min + Vec2::splat(LIBRARY_ITEM_PADDING),
                        Vec2::splat(layout.card_width - LIBRARY_ITEM_PADDING * 2.0),
                    );
                    let mut cover_took_click = false;
                    if ui.is_rect_visible(rect) {
                        if active {
                            ui.painter()
                                .rect_filled(rect, CornerRadius::same(6), palette.surface);
                        } else if response.hovered() {
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(6),
                                palette.surface_hover.gamma_multiply(0.6),
                            );
                        }
                        if entry.liked {
                            liked_cover(ui, cover_rect, 6.0);
                        } else if entry.folder.is_some() {
                            ui.painter().rect_filled(
                                cover_rect,
                                CornerRadius::same(6),
                                palette.surface,
                            );
                            Icon::Library
                                .image(palette.secondary, layout.card_width * 0.3)
                                .paint_at(
                                    ui,
                                    Rect::from_center_size(
                                        cover_rect.center(),
                                        Vec2::splat(layout.card_width * 0.3),
                                    ),
                                );
                        } else {
                            super::widgets::paint_cover(
                                ui,
                                &palette,
                                entry.grid_image.as_deref().or(entry.image.as_deref()),
                                cover_rect,
                                if entry.round {
                                    layout.card_width / 2.0
                                } else {
                                    6.0
                                },
                                if entry.round { Icon::User } else { Icon::Music },
                                Some(app.backend.art()),
                            );
                        }

                        cover_took_click =
                            grid_play_button(app, ui, entry, cover_rect, &response, playing_here);

                        let text_left = rect.left() + LIBRARY_ITEM_PADDING;
                        let text_width = (rect.width() - LIBRARY_ITEM_PADDING * 2.0).max(0.0);
                        paint_grid_text(
                            ui,
                            Rect::from_min_size(
                                pos2(text_left, cover_rect.bottom() + 4.0),
                                vec2(text_width, 18.0),
                            ),
                            &entry.name,
                            theme::medium(13.5),
                            if playing {
                                palette.accent
                            } else {
                                palette.text
                            },
                        );
                        paint_grid_text(
                            ui,
                            Rect::from_min_size(
                                pos2(text_left, cover_rect.bottom() + 23.0),
                                vec2(text_width, 17.0),
                            ),
                            &entry.grid_subtitle,
                            theme::regular(12.0),
                            palette.secondary,
                        );

                        if pinned {
                            let pin_rect = grid_pin_rect(cover_rect);
                            ui.painter().circle_filled(
                                pin_rect.center(),
                                pin_rect.width() / 2.0,
                                egui::Color32::from_black_alpha(170),
                            );
                            Icon::Pin.image(egui::Color32::WHITE, 12.0).paint_at(
                                ui,
                                Rect::from_center_size(pin_rect.center(), Vec2::splat(12.0)),
                            );
                        }
                        if dragging_song && !droppable {
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(6),
                                palette.panel.gamma_multiply(0.5),
                            );
                        } else if dragging_song
                            && droppable
                            && pointer.is_some_and(|pos| rect.contains(pos))
                        {
                            ui.painter().rect_stroke(
                                cover_rect,
                                CornerRadius::same(6),
                                egui::Stroke::new(2.0, palette.accent),
                                egui::StrokeKind::Inside,
                            );
                        }
                        if reorder_slot == Some(index) {
                            ui.painter().vline(
                                rect.left(),
                                rect.y_range(),
                                egui::Stroke::new(2.0, palette.accent),
                            );
                        }
                        if index + 1 == entries.len() && reorder_slot == Some(entries.len()) {
                            ui.painter().vline(
                                rect.right(),
                                rect.y_range(),
                                egui::Stroke::new(2.0, palette.accent),
                            );
                        }
                    }

                    finish_entry_interaction(
                        app,
                        ui,
                        &response,
                        entry,
                        cover_took_click,
                        custom_order,
                        pointer.is_some(),
                    );
                });
            }
        });
    });

    if let Some(slot) = reorder_slot
        && ui.input(|input| input.pointer.button_released(egui::PointerButton::Primary))
        && let Some(drag) = egui::DragAndDrop::take_payload::<DragEntry>(ui.ctx())
    {
        if filter == Filter::Playlists {
            drop_playlist_row(app, entries, pinned_rows, slot, &drag.uri);
        } else {
            drop_row(app, entries, pinned_rows, slot, &drag.uri);
        }
    }
}

fn entry_menu(app: &mut App, response: &egui::Response, entry: &Entry, custom_order: bool) {
    if !entry.uri.is_empty() {
        let owned_playlist = entry
            .owned
            .then_some(entry.playlist_index)
            .flatten()
            .and_then(|index| {
                app.library
                    .playlists
                    .get()
                    .and_then(|list| list.get(index))
                    .cloned()
            });
        egui::Popup::context_menu(response)
            .frame(super::widgets::menu_frame(&app.palette))
            .show(|ui| {
                super::widgets::context_menu_items(
                    ui,
                    app,
                    &entry.uri,
                    &entry.name,
                    owned_playlist.as_ref(),
                );
                pin_menu(app, ui, entry.ordering_key());
                if custom_order
                    && super::widgets::menu_item(
                        ui,
                        &app.palette,
                        Some(Icon::Clock),
                        &gettext(app.locale, "Sort by recently played"),
                    )
                {
                    app.actions.push(Action::SetLibrarySort {
                        shelf: Filter::Playlists,
                        sort: LibrarySort::RecentlyPlayed,
                    });
                }
            });
    } else if entry.liked {
        egui::Popup::context_menu(response)
            .frame(super::widgets::menu_frame(&app.palette))
            .show(|ui| {
                // The same width as every other menu; without it the menu
                // stretches as wide as the window.
                ui.set_min_width(200.0);
                ui.set_max_width(300.0);
                if super::widgets::menu_item(
                    ui,
                    &app.palette,
                    Some(Icon::Play),
                    &gettext(app.locale, "Play"),
                ) && let Some(user) = &app.user
                {
                    app.actions.push(Action::PlayContext {
                        uri: crate::link::liked_songs_uri(&user.id),
                        offset_uri: None,
                        offset_index: None,
                    });
                }
                pin_menu(app, ui, entry.ordering_key());
            });
    }
}

fn pin_menu(app: &mut App, ui: &mut egui::Ui, key: &str) {
    let mut pins = app.settings.library_pins();
    let pinned = pins.iter().any(|held| held == key);
    let label = if pinned {
        gettext(app.locale, "Unpin")
    } else {
        gettext(app.locale, "Pin to top")
    };
    if super::widgets::menu_item(
        ui,
        &app.palette,
        Some(if pinned { Icon::PinOff } else { Icon::Pin }),
        &label,
    ) {
        if pinned {
            pins.retain(|held| held != key);
        } else {
            pins.push(key.to_string());
        }
        app.actions.push(Action::ArrangeLibrary {
            pinned: pins,
            playlist_order: None,
        });
    }
}

/// Drops within the pin block arrange pins. Below it, a drop unpins the
/// moved row and saves the full playlist arrangement at the chosen gap.
fn drop_playlist_row(app: &mut App, entries: &[Entry], pinned_rows: usize, slot: usize, key: &str) {
    if key != LIKED_SONGS_KEY
        && !app
            .mixed_playlists
            .playlists
            .iter()
            .any(|playlist| playlist.uri() == key)
        && !app
            .library
            .playlists
            .get()
            .is_some_and(|playlists| playlists.iter().any(|playlist| playlist.uri == key))
    {
        return;
    }
    let was_pinned = app.settings.library_pins().iter().any(|held| held == key);
    if slot < pinned_rows || (was_pinned && slot == pinned_rows) {
        drop_row(app, entries, pinned_rows, slot, key);
        return;
    }
    let mut pins = app.settings.library_pins();
    pins.retain(|held| held != key);
    let mut order = full_playlist_order(app);
    let anchor = entries
        .iter()
        .skip(slot)
        .find_map(|entry| {
            if let Some((id, _, _)) = &entry.folder {
                // A drop before a collapsed folder precedes its first child
                // when switching to the flat local arrangement.
                let start = app.rootlist.iter().position(|row| matches!(row, crate::player::RootlistEntry::FolderStart { id: found, .. } if found == id))?;
                app.rootlist[start + 1..].iter().find_map(|row| match row {
                    crate::player::RootlistEntry::Playlist(held) if held != key && order.contains(held) => Some(held.as_str()),
                    _ => None,
                })
            } else {
                let held = entry.ordering_key();
                (!held.is_empty() && held != key).then_some(held)
            }
        })
        .map(str::to_string);
    order.retain(|held| held != key);
    let at = anchor
        .and_then(|anchor| order.iter().position(|held| *held == anchor))
        .unwrap_or(order.len());
    order.insert(at, key.to_string());
    app.actions.push(Action::ArrangeLibrary {
        pinned: pins,
        playlist_order: Some(order),
    });
}

/// Every unpinned loaded playlist in the selected shelf order, including
/// rows hidden by a search or collapsed folder. A drag snapshots this
/// whole arrangement before applying its new local position.
fn full_playlist_order(app: &App) -> Vec<String> {
    let playlists = app
        .library
        .playlists
        .get()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut entries: Vec<_> = playlists
        .iter()
        .enumerate()
        .map(|(index, playlist)| {
            playlist_entry(
                app.locale,
                playlist,
                index,
                app.user_id().unwrap_or(""),
                false,
                0,
                EntryArt::of(app),
            )
        })
        .collect();
    entries.extend(
        app.mixed_playlists
            .playlists
            .iter()
            .map(|playlist| mixed_entry(app, playlist)),
    );
    entries.push(liked_entry(app));
    order_entries(
        app,
        Filter::Playlists,
        selected_sort(app, Filter::Playlists),
        &mut entries,
    );
    let pins = app.settings.library_pins();
    entries
        .iter()
        .map(|entry| entry.ordering_key().to_string())
        .filter(|key| !pins.contains(key))
        .collect()
}

/// Reorders the pin block without disturbing pins on another shelf.
fn drop_row(app: &mut App, entries: &[Entry], pinned_rows: usize, slot: usize, key: &str) {
    let mut pins = app.settings.library_pins();
    pins.retain(|held| held != key);
    if slot <= pinned_rows {
        let anchor = entries[..pinned_rows]
            .iter()
            .skip(slot)
            .map(Entry::ordering_key)
            .find(|held| *held != key);
        let at = anchor
            .and_then(|anchor| pins.iter().position(|held| held == anchor))
            .unwrap_or(pins.len());
        pins.insert(at, key.to_string());
    }
    app.actions.push(Action::ArrangeLibrary {
        pinned: pins,
        playlist_order: None,
    });
}

/// The purple-to-blue Liked Songs tile.
pub fn liked_cover(ui: &egui::Ui, rect: Rect, radius: f32) {
    let texture_id = egui::Id::new("liked-cover-gradient");
    let texture = ui
        .data(|data| data.get_temp::<egui::TextureHandle>(texture_id))
        .unwrap_or_else(|| {
            let size = 64;
            let lerp = |a: u8, b: u8, t: f32| (a as f32 + (b as f32 - a as f32) * t) as u8;
            // A small tone shift inside one graphite, not a purple-to-mint
            // gradient: the heart carries the meaning, the chrome stays quiet.
            let top_left = [0x3c, 0x3c, 0x42];
            let top_right = [0x30, 0x30, 0x35];
            let bottom_left = [0x26, 0x26, 0x2b];
            let bottom_right = [0x1b, 0x1b, 0x1f];
            let pixels = (0..size)
                .flat_map(|y| {
                    let y = y as f32 / (size - 1) as f32;
                    (0..size).map(move |x| {
                        let x = x as f32 / (size - 1) as f32;
                        egui::Color32::from_rgb(
                            lerp(
                                lerp(top_left[0], top_right[0], x),
                                lerp(bottom_left[0], bottom_right[0], x),
                                y,
                            ),
                            lerp(
                                lerp(top_left[1], top_right[1], x),
                                lerp(bottom_left[1], bottom_right[1], x),
                                y,
                            ),
                            lerp(
                                lerp(top_left[2], top_right[2], x),
                                lerp(bottom_left[2], bottom_right[2], x),
                                y,
                            ),
                        )
                    })
                })
                .collect();
            let texture = ui.ctx().load_texture(
                "liked-cover-gradient",
                egui::ColorImage::new([size, size], pixels),
                egui::TextureOptions::LINEAR,
            );
            ui.data_mut(|data| data.insert_temp(texture_id, texture.clone()));
            texture
        });
    egui::Image::new(&texture)
        .corner_radius(CornerRadius::same(radius.min(127.0) as u8))
        .paint_at(ui, rect);
    let size = rect.width() * 0.45;
    let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(size));
    Icon::HeartFilled
        .image(egui::Color32::WHITE, size)
        .paint_at(ui, icon_rect);
}

#[cfg(all(test, feature = "demo"))]
mod ordering_tests {
    use super::*;

    /// Opening another page glides the highlight from the row that was open
    /// to the new one; it then follows its row, and arrives at once under
    /// reduced motion or when nothing was highlighted before.
    #[test]
    fn the_library_highlight_glides_to_the_open_page() {
        let row = |top: f32| Rect::from_min_size(pos2(0.0, top), vec2(200.0, 56.0));
        let (a, b) = (egui::Id::new("a"), egui::Id::new("b"));
        let (shown, first) = glide(None, a, Some(row(0.0)), 0.0, 0.22);
        assert_eq!(shown, Some(row(0.0)), "nothing to glide from");
        let (shown, gliding) = glide(Some(first), b, Some(row(112.0)), 1.0, 0.22);
        assert_eq!(shown, Some(row(0.0)), "sets off from the old row");
        let (shown, _) = glide(Some(gliding), b, Some(row(112.0)), 1.05, 0.22);
        let top = shown.unwrap().top();
        assert!(top > 0.0 && top < 112.0, "on its way: {top}");
        let (shown, settled) = glide(Some(gliding), b, Some(row(112.0)), 1.3, 0.22);
        assert_eq!(shown, Some(row(112.0)));
        let (shown, _) = glide(Some(settled), b, Some(row(80.0)), 2.0, 0.22);
        assert_eq!(
            shown,
            Some(row(80.0)),
            "follows its row as the list scrolls"
        );
        let (shown, _) = glide(Some(settled), a, Some(row(0.0)), 2.0, 0.0);
        assert_eq!(shown, Some(row(0.0)), "reduced motion arrives at once");
    }
    use crate::api::models::Playlist;
    use crate::settings::Settings;

    const TEST_ART: EntryArt = EntryArt {
        row: 64,
        grid: 300,
        hide_own_name: false,
    };

    /// Create an isolated demo application with deliberately nonalphabetical rows
    /// and known recent plays so ordering tests can distinguish each sort mode.
    fn app(name: &str) -> App {
        let root = crate::test_dirs::temp_dir()
            .join(format!("spotifast-order-{name}-{}", std::process::id()));
        let mut app = App::new(
            &crate::backend::Waker::default(),
            crate::paths::AppDirs {
                config: root.join("config"),
                state: root.join("state"),
                cache: root.join("cache"),
            },
            Settings::default(),
            crate::app::AppOptions {
                media_controls: false,
                restore_sign_in: false,
                tray: false,
                autostart: false,
            },
        );
        crate::demo::populate(&mut app);
        app.mixed_playlists = Default::default();
        app.playlist_overlay = Default::default();
        app.library.playlists = Loadable::Loaded(
            [
                ("a", "Zebra"),
                ("b", "Alpha"),
                ("c", "alpha"),
                ("d", "Beta"),
            ]
            .into_iter()
            .map(|(id, name)| Playlist {
                id: id.into(),
                name: name.into(),
                uri: format!("spotify:playlist:{id}"),
                ..Default::default()
            })
            .collect(),
        );
        app.recent_contexts = vec![uri("d"), uri("a")];
        app
    }

    #[test]
    fn soundcloud_starts_collapsed_and_a_library_search_still_reaches_it() {
        assert!(!soundcloud_rows_shown(false, ""));
        assert!(soundcloud_rows_shown(true, ""));
        assert!(soundcloud_rows_shown(false, "sunset"));
        let ctx = egui::Context::default();
        assert_eq!(
            ctx.data(|data| data.get_temp::<bool>(soundcloud_open_id())),
            None
        );
    }

    #[test]
    fn soundcloud_sidebar_lists_only_connected_library_and_filters_names() {
        let mut app = app("soundcloud-sidebar");
        assert!(soundcloud_rows(&app, "").is_empty());
        crate::demo::soundcloud_profile(&mut app);
        let rows = soundcloud_rows(&app, "");
        assert!(
            rows.iter()
                .any(|(_, page, _)| *page == Page::SoundCloudLikes)
        );
        assert!(
            rows.iter()
                .any(|(_, page, _)| *page
                    == Page::SoundCloud(crate::soundcloud::playlist_uri(424244)))
        );
        assert!(
            rows.iter()
                .any(|(_, page, _)| *page == Page::SoundCloud(crate::soundcloud::user_uri(424245)))
        );
        assert_eq!(soundcloud_rows(&app, "sunset").len(), 1);
        app.soundcloud_account = crate::soundcloud::account::Account::Disconnected;
        assert!(soundcloud_rows(&app, "").is_empty());
        app.backend.shutdown();
    }

    /// Drain queued UI actions through the real handler before checking the
    /// resulting saved order, pin state, or filter preference.
    fn apply_actions(app: &mut App) {
        for action in std::mem::take(&mut app.actions) {
            app.apply(action, &egui::Context::default());
        }
    }

    /// Give a fixture playlist the same URI key used by rootlist order and pins.
    fn uri(id: &str) -> String {
        format!("spotify:playlist:{id}")
    }

    /// Project every fixture playlist as a flat row, retaining its library index
    /// and leaving ownership and edit permissions disabled for ordering-only tests.
    fn rows(app: &App) -> Vec<Entry> {
        app.library
            .playlists
            .get()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(index, playlist)| {
                playlist_entry(Locale::English, playlist, index, "", false, 0, TEST_ART)
            })
            .collect()
    }

    /// Extract compact playlist IDs in display order for assertions.
    /// Liked Songs has an empty URI, so its position is represented by an empty ID.
    fn ids(entries: &[Entry]) -> Vec<&str> {
        entries
            .iter()
            .map(|entry| entry.uri.rsplit(':').next().unwrap())
            .collect()
    }

    /// Build a mixed library with two owned playlists, a foreign collaborative
    /// playlist, and an unknown owner, retaining their original library indices.
    fn ownership_app(name: &str) -> App {
        let mut app = app(name);
        let id = app.user_id().unwrap().to_string();
        let playlists = app.library.playlists.get_mut().unwrap();
        playlists[0].owner.id = Some(id.clone());
        playlists[1].owner.id = Some("someone-else".into());
        playlists[1].collaborative = true;
        playlists[2].owner.id = Some(id);
        // The last playlist has no known owner.
        app
    }

    /// Run the production playlist projection and ordering together so assertions
    /// observe the same filtered, sorted, and pinned rows as the sidebar.
    fn projected(app: &App, needle: &str) -> Vec<Entry> {
        let mut entries = Vec::new();
        playlist_rows(
            app,
            selected_sort(app, Filter::Playlists),
            needle,
            &mut entries,
        );
        order_entries(
            app,
            Filter::Playlists,
            selected_sort(app, Filter::Playlists),
            &mut entries,
        );
        entries
    }

    #[test]
    fn mixed_playlists_share_sidebar_sort_filter_and_owned_listing() {
        let mut app = app("mixed-listing");
        let id = app
            .mixed_playlists
            .create("Amber mix".into(), String::new());
        app.settings.library_by_you = true;
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Name);
        let entries = projected(&app, "amber");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].page, Page::MixedPlaylist(id.clone()));
        assert_eq!(entries[0].uri, format!("spotifast:playlist:{id}"));
        assert!(entries[0].owned && entries[0].editable);
        assert!(entries[0].subtitle.contains("Mixed playlist"));
        app.backend.shutdown();
    }

    /// Verify that ownership filtering composes with search and pins while
    /// retaining source indices, sort selection, and the saved local arrangement.
    #[test]
    fn by_you_uses_account_ownership_and_composes_with_search_sort_and_pins() {
        let mut app = ownership_app("by-you");
        app.settings.sidebar_order = [uri("b"), uri("c"), uri("a"), uri("d")].to_vec();
        app.settings.pinned_contexts = [uri("b"), uri("a")].to_vec();
        app.apply(Action::SetLibraryByYou(true), &egui::Context::default());
        let entries = projected(&app, "");
        assert!(entries.iter().any(|entry| entry.liked));
        assert_eq!(
            ids(&entries)
                .into_iter()
                .filter(|id| !id.is_empty())
                .collect::<Vec<_>>(),
            ["a", "c"]
        );
        assert_eq!(
            entries
                .iter()
                .find(|entry| entry.uri == uri("c"))
                .unwrap()
                .playlist_index,
            Some(2)
        );
        assert_eq!(ids(&projected(&app, "alpha")), ["c"]);
        assert!(projected(&app, "no match").is_empty());
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Name);
        assert_eq!(ids(&projected(&app, "alpha")), ["c"]);
        app.settings.pinned_contexts.clear();
        let named = projected(&app, "");
        assert_eq!(
            named
                .iter()
                .filter(|entry| !entry.liked)
                .map(|entry| entry.uri.as_str())
                .collect::<Vec<_>>(),
            [uri("c"), uri("a")]
        );
        app.apply(Action::SetLibraryByYou(false), &egui::Context::default());
        assert_eq!(projected(&app, "").len(), 5);
        assert_eq!(
            app.settings.sidebar_order,
            [uri("b"), uri("c"), uri("a"), uri("d")]
        );
        assert_eq!(selected_sort(&app, Filter::Playlists), LibrarySort::Name);
        app.backend.shutdown();
    }

    /// Ensure changing accounts reevaluates ownership and that missing or empty
    /// account identities never match playlists whose owners are unknown.
    #[test]
    fn by_you_rechecks_ownership_after_account_changes_and_keeps_missing_owners_out() {
        let mut app = ownership_app("by-you-account");
        app.settings.library_by_you = true;
        app.user.as_mut().unwrap().id = "someone-else".into();
        assert_eq!(ids(&projected(&app, "alpha")), ["b"]);
        app.user = None;
        assert!(projected(&app, "").iter().all(|entry| entry.liked));
        app.library.playlists.get_mut().unwrap()[3].owner.id = Some(String::new());
        assert!(projected(&app, "beta").is_empty());
        app.backend.shutdown();
    }

    /// Ensure the flat owned view reveals matching rows inside collapsed folders
    /// and disabling it restores the tree without changing folder expansion state.
    #[test]
    fn by_you_reveals_owned_playlists_in_collapsed_folders_and_restores_the_tree() {
        use crate::player::RootlistEntry;
        let mut app = ownership_app("by-you-folders");
        app.rootlist = vec![
            RootlistEntry::FolderStart {
                id: "folder".into(),
                name: "Folder".into(),
            },
            RootlistEntry::Playlist(uri("c")),
            RootlistEntry::FolderEnd,
        ];
        app.collapsed_folders = vec!["folder".into()];
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Spotify);
        assert!(
            projected(&app, "")
                .iter()
                .any(|entry| entry.folder.is_some())
        );
        assert!(
            !projected(&app, "")
                .iter()
                .any(|entry| entry.uri == uri("c"))
        );
        app.settings.library_by_you = true;
        let entries = projected(&app, "");
        assert!(
            entries
                .iter()
                .all(|entry| entry.folder.is_none() && entry.depth == 0)
        );
        assert!(entries.iter().any(|entry| entry.uri == uri("c")));
        app.settings.library_by_you = false;
        assert!(
            projected(&app, "")
                .iter()
                .any(|entry| entry.folder.is_some())
        );
        assert_eq!(app.collapsed_folders, ["folder"]);
        app.backend.shutdown();
    }

    /// Verify indexed Spotify ordering uses the first duplicate rootlist entry,
    /// keeps unlisted playlists visible, and applies pins without rewriting data.
    #[test]
    fn flat_by_you_spotify_order_keeps_first_occurrences_missing_rows_and_pins() {
        use crate::player::RootlistEntry;
        let mut app = ownership_app("by-you-rootlist-index");
        let owner = app.user_id().unwrap().to_string();
        app.library.playlists.get_mut().unwrap()[3].owner.id = Some(owner);
        app.settings.library_by_you = true;
        app.settings.liked_songs_pinned = false;
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Spotify);
        app.rootlist = vec![
            RootlistEntry::FolderStart {
                id: "folder".into(),
                name: "Folder".into(),
            },
            RootlistEntry::Playlist(uri("c")),
            RootlistEntry::Playlist(uri("b")),
            RootlistEntry::FolderEnd,
            RootlistEntry::Playlist(uri("a")),
            RootlistEntry::Playlist(uri("c")),
        ];
        let rootlist = app.rootlist.clone();
        assert_eq!(ids(&projected(&app, "")), ["c", "a", "d", ""]);
        app.settings.pinned_contexts = vec![uri("a")];
        assert_eq!(ids(&projected(&app, "")), ["a", "c", "d", ""]);
        assert_eq!(app.rootlist, rootlist);
        assert_eq!(
            app.library
                .playlists
                .get()
                .unwrap()
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            ["a", "b", "c", "d"]
        );
        app.backend.shutdown();
    }

    /// Check that pre-filter settings load with By You disabled and an enabled
    /// preference survives serialization without requiring a settings migration.
    #[test]
    fn by_you_defaults_off_in_older_settings_and_round_trips() {
        let mut settings: Settings = serde_json::from_str("{}").unwrap();
        assert!(!settings.library_by_you);
        settings.library_by_you = true;
        let restored: Settings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert!(restored.library_by_you);
    }

    #[test]
    fn grid_cards_use_smaller_art_than_page_headers() {
        let images = [64, 300, 640]
            .map(|width| crate::api::models::Image {
                url: width.to_string(),
                width: Some(width),
                height: Some(width),
            })
            .to_vec();
        let playlist = Playlist {
            images: images.clone(),
            ..Default::default()
        };
        let entry = playlist_entry(Locale::English, &playlist, 0, "", false, 0, TEST_ART);
        assert_eq!(entry.image.as_deref(), Some("64"));
        assert_eq!(entry.grid_image.as_deref(), Some("300"));
        assert_eq!(pick_image(&images, 640), Some("640"));
    }

    #[test]
    fn library_grid_adds_columns_as_the_sidebar_grows() {
        let narrow = grid_layout(230.0);
        let medium = grid_layout(360.0);
        let wide = grid_layout(500.0);
        assert_eq!(narrow.columns, 2);
        assert_eq!(medium.columns, 3);
        assert_eq!(wide.columns, 4);
        for (width, layout) in [(230.0, narrow), (360.0, medium), (500.0, wide)] {
            let filled = layout.card_width * layout.columns as f32;
            assert!((filled - width).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn grid_pin_and_play_controls_keep_opposite_corners() {
        let cover = Rect::from_min_size(pos2(10.0, 20.0), Vec2::splat(GRID_MIN_CARD_WIDTH));
        let pin = grid_pin_rect(cover);
        let play = grid_play_rect(cover);
        assert!(pin.center().x < cover.center().x && pin.center().y < cover.center().y);
        assert!(play.center().x > cover.center().x && play.center().y > cover.center().y);
        assert!(!pin.intersects(play));
    }

    #[test]
    fn grid_drop_positions_follow_visual_row_order() {
        let layout = grid_layout(360.0);
        let origin = pos2(20.0, 40.0);
        assert_eq!(grid_reorder_slot(pos2(21.0, 41.0), origin, layout, 8), 0);
        assert_eq!(
            grid_reorder_slot(
                pos2(origin.x + layout.card_width, origin.y + 1.0),
                origin,
                layout,
                8,
            ),
            1
        );
        assert_eq!(
            grid_reorder_slot(
                pos2(origin.x + 1.0, origin.y + layout.row_height + 1.0),
                origin,
                layout,
                8,
            ),
            3
        );
    }

    #[test]
    fn name_and_recent_sorts_keep_pins_and_do_not_rewrite_library_data() {
        let mut app = app("sorts");
        let mut entries = rows(&app);
        order_entries(
            &app,
            Filter::Playlists,
            LibrarySort::RecentlyPlayed,
            &mut entries,
        );
        assert_eq!(ids(&entries), ["d", "a", "b", "c"]);
        order_entries(&app, Filter::Playlists, LibrarySort::Name, &mut entries);
        assert_eq!(ids(&entries), ["b", "c", "d", "a"]);
        app.settings.pinned_contexts = vec![uri("a")];
        order_entries(&app, Filter::Playlists, LibrarySort::Name, &mut entries);
        assert_eq!(ids(&entries), ["a", "b", "c", "d"]);
        assert_eq!(ids(&rows(&app)), ["a", "b", "c", "d"]);
        app.backend.shutdown();
    }

    /// Duplicate saved keys keep their first rank, while rows absent from
    /// the saved order keep their relative positions without changing source data.
    #[test]
    fn ranked_sorts_keep_first_duplicate_and_stable_order_for_missing_entries() {
        use crate::player::RootlistEntry;

        let mut app = app("ranked-sorts");
        app.settings.liked_songs_pinned = false;
        app.settings.pinned_contexts.clear();
        app.recent_contexts = ["c", "a", "c"].map(uri).to_vec();
        app.settings.sidebar_order = ["c", "a", "c"].map(uri).to_vec();
        app.rootlist = ["c", "a", "c"]
            .map(|id| RootlistEntry::Playlist(uri(id)))
            .to_vec();

        for (sort, expected) in [
            (LibrarySort::RecentlyPlayed, ["c", "a", "b", "d"]),
            (LibrarySort::Local, ["b", "d", "c", "a"]),
            (LibrarySort::Spotify, ["c", "a", "b", "d"]),
        ] {
            let mut entries = rows(&app);
            order_entries(&app, Filter::Playlists, sort, &mut entries);
            assert_eq!(ids(&entries), expected, "{sort:?}");
        }

        app.settings.pinned_contexts = ["c", "a", "c"].map(uri).to_vec();
        let mut entries = rows(&app);
        order_entries(&app, Filter::Playlists, LibrarySort::Library, &mut entries);
        assert_eq!(ids(&entries), ["c", "a", "b", "d"]);
        assert_eq!(ids(&rows(&app)), ["a", "b", "c", "d"]);
        app.backend.shutdown();
    }

    #[test]
    fn switching_sort_and_filtered_drag_preserve_the_full_local_arrangement() {
        let mut app = app("saved");
        app.settings.sidebar_order = ["c", "a", "b", "d"].map(uri).to_vec();
        let saved = app.settings.sidebar_order.clone();
        assert_eq!(selected_sort(&app, Filter::Playlists), LibrarySort::Local);
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Name);
        assert_eq!(full_playlist_order(&app), ["b", "c", "d", "a"].map(uri));
        assert_eq!(app.settings.sidebar_order, saved);
        app.rootlist = vec![crate::player::RootlistEntry::Playlist(uri("d"))];
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Local);
        assert_eq!(
            full_playlist_order(&app),
            saved,
            "a late rootlist cannot replace the chosen local order"
        );
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Name);
        let filtered: Vec<_> = rows(&app)
            .into_iter()
            .filter(|row| row.uri == uri("c") || row.uri == uri("a"))
            .rev()
            .collect();
        drop_playlist_row(&mut app, &filtered, 0, 0, &uri("a"));
        apply_actions(&mut app);
        assert_eq!(app.settings.sidebar_order, ["b", "a", "c", "d"].map(uri));
        assert_eq!(selected_sort(&app, Filter::Playlists), LibrarySort::Local);
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Name);
        drop_playlist_row(&mut app, &filtered, 0, 0, &uri("a"));
        apply_actions(&mut app);
        assert_eq!(app.settings.sidebar_order, ["b", "a", "c", "d"].map(uri));
        assert_eq!(
            selected_sort(&app, Filter::Playlists),
            LibrarySort::Local,
            "recreating a saved arrangement still leaves the automatic sort"
        );
        app.backend.shutdown();
    }

    #[test]
    fn spotify_order_keeps_nested_folders_and_pins_visible_when_collapsed() {
        use crate::player::RootlistEntry::{FolderEnd, FolderStart, Playlist};
        let mut app = app("folders");
        app.rootlist = vec![
            FolderStart {
                id: "outer".into(),
                name: "Outer".into(),
            },
            Playlist(uri("a")),
            FolderStart {
                id: "inner".into(),
                name: "Inner".into(),
            },
            Playlist(uri("b")),
            Playlist(uri("c")),
            FolderEnd,
            FolderEnd,
            Playlist(uri("d")),
            Playlist(uri("b")),
        ];
        app.collapsed_folders = vec!["inner".into()];
        app.settings.pinned_contexts = vec![uri("b")];
        let mut entries = vec![];
        folder_rows(&app, "", &mut entries);
        order_entries(&app, Filter::Playlists, LibrarySort::Spotify, &mut entries);
        assert_eq!(
            entries
                .iter()
                .map(|row| (row.name.as_str(), row.depth))
                .collect::<Vec<_>>(),
            [
                ("Alpha", 0),
                ("Outer", 0),
                ("Zebra", 1),
                ("Inner", 1),
                ("Beta", 0)
            ]
        );
        app.collapsed_folders.clear();
        let mut entries = vec![];
        folder_rows(&app, "", &mut entries);
        order_entries(&app, Filter::Playlists, LibrarySort::Spotify, &mut entries);
        assert_eq!(
            entries
                .iter()
                .map(|row| (row.name.as_str(), row.depth))
                .collect::<Vec<_>>(),
            [
                ("Alpha", 0),
                ("Outer", 0),
                ("Zebra", 1),
                ("Inner", 1),
                ("alpha", 2),
                ("Beta", 0)
            ]
        );
        app.backend.shutdown();
    }

    /// Name keeps playlists in their folders, as Spotify does: each folder's
    /// rows follow it in name order, folders sort among their siblings by
    /// name, and a pin still comes out of its folder to the top (#651).
    #[test]
    fn name_order_sorts_within_each_folder() {
        use crate::player::RootlistEntry::{FolderEnd, FolderStart, Playlist};
        let mut app = app("name-folders");
        app.settings.liked_songs_pinned = false;
        app.settings.pinned_contexts.clear();
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Name);
        app.rootlist = vec![
            FolderStart {
                id: "outer".into(),
                name: "Outer".into(),
            },
            Playlist(uri("a")),
            FolderStart {
                id: "inner".into(),
                name: "Inner".into(),
            },
            Playlist(uri("c")),
            Playlist(uri("b")),
            FolderEnd,
            FolderEnd,
            Playlist(uri("d")),
        ];
        let rows = |app: &App| {
            projected(app, "")
                .iter()
                .map(|row| (row.name.clone(), row.depth))
                .collect::<Vec<_>>()
        };
        let expected = |rows: &[(&str, u8)]| {
            rows.iter()
                .map(|(name, depth)| (name.to_string(), *depth))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rows(&app),
            expected(&[
                ("Beta", 0),
                ("Liked Songs", 0),
                ("Outer", 0),
                ("Inner", 1),
                ("Alpha", 2),
                ("alpha", 2),
                ("Zebra", 1),
            ])
        );
        app.settings.pinned_contexts = vec![uri("b")];
        assert_eq!(
            rows(&app),
            expected(&[
                ("Alpha", 0),
                ("Beta", 0),
                ("Liked Songs", 0),
                ("Outer", 0),
                ("Inner", 1),
                ("alpha", 2),
                ("Zebra", 1),
            ])
        );
        // A search still lists matching playlists flat.
        assert!(projected(&app, "a").iter().all(|row| row.depth == 0));
        app.backend.shutdown();
    }

    #[test]
    fn permute_places_each_entry_at_its_rank() {
        let mut items = ['a', 'b', 'c', 'd', 'e'];
        permute(&mut items, &[3, 0, 4, 1, 2]);
        assert_eq!(items, ['d', 'a', 'e', 'b', 'c']);
    }

    #[test]
    fn dragging_before_a_collapsed_folder_and_unpinning_keep_the_drop_position() {
        use crate::player::RootlistEntry::{FolderEnd, FolderStart, Playlist};
        let mut app = app("folder-drop");
        app.rootlist = vec![
            FolderStart {
                id: "folder".into(),
                name: "Folder".into(),
            },
            Playlist(uri("b")),
            Playlist(uri("c")),
            FolderEnd,
            Playlist(uri("d")),
            Playlist(uri("a")),
        ];
        app.collapsed_folders = vec!["folder".into()];
        let mut entries = vec![];
        folder_rows(&app, "", &mut entries);
        order_entries(&app, Filter::Playlists, LibrarySort::Spotify, &mut entries);
        drop_playlist_row(&mut app, &entries, 0, 0, &uri("a"));
        apply_actions(&mut app);
        assert_eq!(app.settings.sidebar_order, ["a", "b", "c", "d"].map(uri));
        app.settings.sidebar_order.clear();
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Name);
        app.settings.pinned_contexts = vec![uri("a")];
        let mut entries = rows(&app);
        order_entries(&app, Filter::Playlists, LibrarySort::Name, &mut entries);
        drop_playlist_row(&mut app, &entries, 1, 2, &uri("a"));
        apply_actions(&mut app);
        assert_eq!(app.settings.library_pins(), [LIKED_SONGS_KEY]);
        assert_eq!(app.settings.sidebar_order, ["b", "a", "c", "d"].map(uri));
        app.backend.shutdown();
    }

    #[test]
    fn folder_names_and_subtitles_follow_the_locale() {
        use crate::i18n::Locale;
        use crate::player::RootlistEntry::{FolderEnd, FolderStart, Playlist};
        let mut app = app("folder-locale");
        app.locale = Locale::German;
        app.rootlist = vec![
            FolderStart {
                id: "folder".into(),
                name: String::new(),
            },
            Playlist(uri("a")),
            Playlist(uri("b")),
            FolderEnd,
        ];
        let mut entries = vec![];
        folder_rows(&app, "", &mut entries);
        assert_eq!(entries[0].name, "Ordner");
        assert_eq!(entries[0].subtitle, "Ordner • 2 Playlists");
        assert_eq!(entries[0].grid_subtitle, "2 Playlists");
        app.backend.shutdown();
    }

    #[test]
    fn added_sort_uses_actual_instants_and_keeps_missing_dates_last() {
        let mut app = app("dates");
        let mut entries = rows(&app);
        for (row, value) in entries.iter_mut().zip([
            Some("2026-09-09T09:00:00Z"),
            Some("2026-09-09T10:00:00+02:00"),
            None,
            Some("unknown"),
        ]) {
            row.added_at = saved_time(value);
        }
        entries.swap(0, 1);
        order_entries(
            &app,
            Filter::Albums,
            LibrarySort::RecentlyAdded,
            &mut entries,
        );
        assert_eq!(ids(&entries), ["a", "b", "c", "d"]);
        assert!(!LibrarySort::RecentlyAdded.supports(Filter::Playlists));
        assert!(!LibrarySort::RecentlyAdded.supports(Filter::Artists));
        assert!(LibrarySort::RecentlyAdded.supports(Filter::Podcasts));
        app.backend.shutdown();
    }

    #[test]
    fn preferences_round_trip_and_new_playlists_still_precede_saved_order() {
        let mut app = app("migration");
        app.settings = serde_json::from_str(
            r#"{"sidebar_order":["spotify:playlist:c","spotify:playlist:a","spotify:playlist:b"]}"#,
        )
        .unwrap();
        assert_eq!(selected_sort(&app, Filter::Playlists), LibrarySort::Local);
        assert_eq!(selected_sort(&app, Filter::Albums), LibrarySort::Library);
        assert_eq!(full_playlist_order(&app), ["d", "c", "a", "b"].map(uri));
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Spotify);
        app.settings
            .library_sort
            .insert(Filter::Albums, LibrarySort::RecentlyAdded);
        let restored: Settings =
            serde_json::from_str(&serde_json::to_string(&app.settings).unwrap()).unwrap();
        assert_eq!(restored, app.settings);
        app.backend.shutdown();
    }

    #[test]
    fn dropping_at_the_end_of_the_pin_block_keeps_the_item_pinned() {
        let mut app = app("pin-boundary");
        app.settings.pinned_contexts = [uri("d"), uri("a")].to_vec();
        let mut entries = rows(&app);
        entries.push(liked_entry(&app));
        order_entries(
            &app,
            Filter::Playlists,
            selected_sort(&app, Filter::Playlists),
            &mut entries,
        );

        drop_playlist_row(&mut app, &entries, 3, 3, LIKED_SONGS_KEY);
        apply_actions(&mut app);

        assert_eq!(
            app.settings.library_pins(),
            [uri("d"), uri("a"), LIKED_SONGS_KEY.into()]
        );
        app.backend.shutdown();
    }

    #[test]
    fn liked_songs_moves_among_pins_and_retains_its_local_position() {
        let mut app = app("liked-position");
        app.settings.pinned_contexts = [uri("d"), uri("a")].to_vec();
        let ordered = |app: &App| {
            let mut entries = rows(app);
            entries.push(liked_entry(app));
            order_entries(
                app,
                Filter::Playlists,
                selected_sort(app, Filter::Playlists),
                &mut entries,
            );
            entries
        };
        let entries = ordered(&app);
        assert_eq!(entries[0].ordering_key(), LIKED_SONGS_KEY);
        drop_playlist_row(&mut app, &entries, 3, 2, LIKED_SONGS_KEY);
        assert_eq!(
            app.settings.library_pins()[0],
            LIKED_SONGS_KEY,
            "the view only emits an action"
        );
        apply_actions(&mut app);
        assert_eq!(
            app.settings.library_pins(),
            [uri("d"), LIKED_SONGS_KEY.into(), uri("a")]
        );
        assert!(app.settings.sidebar_order.is_empty());
        let entries = ordered(&app);
        drop_playlist_row(&mut app, &entries, 3, 4, LIKED_SONGS_KEY);
        apply_actions(&mut app);
        assert!(!app.settings.liked_songs_pinned);
        let saved = [uri("b"), LIKED_SONGS_KEY.into(), uri("c")];
        assert_eq!(full_playlist_order(&app), saved);
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Name);
        assert_eq!(
            full_playlist_order(&app),
            [uri("b"), uri("c"), LIKED_SONGS_KEY.into()]
        );
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Local);
        app.rootlist = vec![crate::player::RootlistEntry::Playlist(uri("c"))];
        app.user.as_mut().unwrap().id = "another-account".into();
        app.settings =
            serde_json::from_str(&serde_json::to_string(&app.settings).unwrap()).unwrap();
        assert_eq!(
            full_playlist_order(&app),
            saved,
            "restart and account/rootlist changes preserve the local placement"
        );
        let filtered: Vec<_> = ordered(&app)
            .into_iter()
            .filter(|entry| entry.uri == uri("c") || entry.uri == uri("b"))
            .collect();
        drop_playlist_row(&mut app, &filtered, 0, 0, &uri("c"));
        apply_actions(&mut app);
        assert_eq!(
            full_playlist_order(&app),
            [uri("c"), uri("b"), LIKED_SONGS_KEY.into()],
            "a hidden Liked Songs keeps its place in the full arrangement"
        );
        assert!(
            liked_entry(&app).uri.is_empty(),
            "the ordering key is never a Spotify URI"
        );
        app.backend.shutdown();
    }

    #[test]
    fn unpinned_liked_songs_follows_recent_play_and_spotify_order_without_entering_folders() {
        use crate::player::RootlistEntry::{FolderEnd, FolderStart, Playlist};
        let mut app = app("liked-sorts");
        app.settings.liked_songs_pinned = false;
        app.recent_contexts = vec![
            uri("a"),
            crate::link::liked_songs_uri(app.user_id().unwrap()),
            uri("c"),
        ];
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::RecentlyPlayed);
        assert_eq!(
            full_playlist_order(&app),
            [
                uri("a"),
                LIKED_SONGS_KEY.into(),
                uri("c"),
                uri("b"),
                uri("d")
            ]
        );
        app.rootlist = vec![
            FolderStart {
                id: "folder".into(),
                name: "Folder".into(),
            },
            Playlist(uri("c")),
            FolderEnd,
            Playlist(uri("a")),
        ];
        app.collapsed_folders = vec!["folder".into()];
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Spotify);
        let mut entries = vec![liked_entry(&app)];
        folder_rows(&app, "", &mut entries);
        order_entries(&app, Filter::Playlists, LibrarySort::Spotify, &mut entries);
        assert!(entries.last().unwrap().liked);
        assert_eq!(entries.last().unwrap().depth, 0);
        drop_playlist_row(&mut app, &entries, 0, 0, LIKED_SONGS_KEY);
        apply_actions(&mut app);
        assert_eq!(
            full_playlist_order(&app),
            [
                LIKED_SONGS_KEY.into(),
                uri("c"),
                uri("a"),
                uri("b"),
                uri("d")
            ]
        );
        let mut entries = rows(&app);
        entries.push(liked_entry(&app));
        let end = entries.len();
        drop_playlist_row(&mut app, &entries, 0, end, LIKED_SONGS_KEY);
        apply_actions(&mut app);
        assert_eq!(full_playlist_order(&app).last().unwrap(), LIKED_SONGS_KEY);
        app.backend.shutdown();
    }

    /// An account id outside ASCII still finds Liked Songs in the play
    /// history, whether Spotify reported the collection encoded or raw.
    #[test]
    fn recent_play_places_liked_songs_for_a_non_ascii_account() {
        let mut app = app("liked-non-ascii");
        app.settings.liked_songs_pinned = false;
        app.user.as_mut().unwrap().id = "Jürgen 名前".into();
        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::RecentlyPlayed);
        let expected = [
            uri("a"),
            LIKED_SONGS_KEY.into(),
            uri("c"),
            uri("b"),
            uri("d"),
        ];
        for liked in [
            crate::link::liked_songs_uri("Jürgen 名前"),
            "spotify:user:Jürgen 名前:collection".to_string(),
        ] {
            app.recent_contexts = vec![uri("a"), liked.clone(), uri("c")];
            assert_eq!(full_playlist_order(&app), expected, "{liked}");
        }
        app.recent_contexts = vec![
            uri("a"),
            crate::link::liked_songs_uri("someone-else"),
            uri("c"),
        ];
        assert_eq!(
            full_playlist_order(&app).last().unwrap(),
            LIKED_SONGS_KEY,
            "another account's collection is not this one's Liked Songs"
        );
        app.backend.shutdown();
    }

    /// The rows the sidebar shows for `filter` and `needle`, through the
    /// frame cache, counting each time they had to be built.
    fn cached(
        ctx: &egui::Context,
        app: &App,
        filter: Filter,
        needle: &str,
        builds: &std::cell::Cell<usize>,
    ) -> Arc<Vec<Entry>> {
        let sort = selected_sort(app, filter);
        cached_entries(ctx, entries_key(app, filter, sort, needle), || {
            builds.set(builds.get() + 1);
            build_entries(app, filter, sort, needle)
        })
    }

    /// Frames that change nothing the rows are built from draw the rows
    /// built before, and those are the rows a fresh build would make.
    #[test]
    fn unchanged_library_rows_come_from_the_cache() {
        let mut app = app("entries-cache-hit");
        let ctx = egui::Context::default();
        let builds = std::cell::Cell::new(0);
        let first = cached(&ctx, &app, Filter::Playlists, "", &builds);
        let second = cached(&ctx, &app, Filter::Playlists, "", &builds);
        let third = cached(&ctx, &app, Filter::Playlists, "", &builds);
        assert_eq!(builds.get(), 1);
        assert!(Arc::ptr_eq(&first, &second) && Arc::ptr_eq(&second, &third));
        let sort = selected_sort(&app, Filter::Playlists);
        assert_eq!(
            ids(&first),
            ids(&build_entries(&app, Filter::Playlists, sort, ""))
        );
        // How the rows are drawn is not what they hold.
        app.settings.sidebar_grid = !app.settings.sidebar_grid;
        app.settings.sidebar_compact = !app.settings.sidebar_compact;
        let fourth = cached(&ctx, &app, Filter::Playlists, "", &builds);
        assert_eq!(builds.get(), 1);
        assert!(Arc::ptr_eq(&first, &fourth));
        app.backend.shutdown();
    }

    /// Every change to what the rows show, or to where they sort, builds
    /// them again on the very next frame, so no stale row is ever drawn.
    #[test]
    fn library_rows_rebuild_as_soon_as_what_they_show_changes() {
        use crate::api::models::{Album, Artist, Image, SavedAlbum};
        let mut app = app("entries-cache-miss");
        let ctx = egui::Context::default();
        let builds = std::cell::Cell::new(0);
        let mut keys = Vec::new();
        // Each step must give a key no earlier state had, and draw rows
        // built anew for it.
        let mut step = |app: &App, filter: Filter, needle: &str, what: &str| {
            let key = entries_key(app, filter, selected_sort(app, filter), needle);
            assert!(!keys.contains(&key), "{what} kept the old key");
            keys.push(key);
            let before = builds.get();
            let rows = cached(&ctx, app, filter, needle, &builds);
            assert_eq!(builds.get(), before + 1, "{what} drew stale rows");
            rows
        };

        step(&app, Filter::Playlists, "", "the first frame");
        step(&app, Filter::Albums, "", "another shelf");
        step(&app, Filter::Artists, "", "a third shelf");
        let rows = step(&app, Filter::Playlists, "alpha", "a search");
        assert!(
            rows.iter()
                .all(|entry| entry.name.to_lowercase().contains("alpha"))
        );
        step(&app, Filter::Playlists, "alph", "a search typed on");

        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Name);
        let rows = step(&app, Filter::Playlists, "", "another sort");
        let playlists = |rows: &[Entry]| -> Vec<String> {
            ids(rows)
                .into_iter()
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .collect()
        };
        assert_eq!(playlists(rows.as_slice()), ["b", "c", "d", "a"]);

        app.settings.pinned_contexts.push(uri("a"));
        let rows = step(&app, Filter::Playlists, "", "a pin");
        assert_eq!(playlists(rows.as_slice())[0], "a");
        app.settings.liked_songs_pinned = !app.settings.liked_songs_pinned;
        step(&app, Filter::Playlists, "", "pinning Liked Songs");

        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::RecentlyPlayed);
        step(&app, Filter::Playlists, "", "sorting by recent plays");
        app.recent_contexts.insert(0, uri("c"));
        step(&app, Filter::Playlists, "", "a recent play");

        app.settings.sidebar_order = vec![uri("d"), uri("b")];
        step(&app, Filter::Playlists, "", "a saved local order");

        app.locale = Locale::German;
        let rows = step(&app, Filter::Playlists, "", "another language");
        let liked = rows.iter().find(|entry| entry.liked).unwrap();
        assert_eq!(liked.name, gettext(Locale::German, "Liked Songs"));

        app.library.playlists.get_mut().unwrap()[0].name = "Aardvark".into();
        let rows = step(&app, Filter::Playlists, "", "a renamed playlist");
        assert!(rows.iter().any(|entry| entry.name == "Aardvark"));
        app.library.playlists.get_mut().unwrap()[1].images = vec![Image {
            url: "https://i.scdn.co/image/cover".into(),
            width: Some(300),
            height: Some(300),
        }];
        let rows = step(&app, Filter::Playlists, "", "a new cover");
        assert!(
            rows.iter()
                .any(|entry| entry.image.as_deref() == Some("https://i.scdn.co/image/cover"))
        );
        app.library
            .playlists
            .get_mut()
            .unwrap()
            .push(crate::api::models::Playlist {
                id: "e".into(),
                name: "Echo".into(),
                uri: uri("e"),
                ..Default::default()
            });
        let rows = step(&app, Filter::Playlists, "", "a followed playlist");
        assert!(rows.iter().any(|entry| entry.uri == uri("e")));
        let account = app.user_id().map(str::to_string);
        assert!(account.is_some());
        app.library.playlists.get_mut().unwrap()[2].owner.id = account;
        step(&app, Filter::Playlists, "", "a playlist changing hands");
        app.library.playlists.get_mut().unwrap()[3].collaborative = true;
        step(&app, Filter::Playlists, "", "a playlist opened to edits");
        app.library.liked.total = Some(app.library.liked.total.unwrap_or(0) + 1);
        step(&app, Filter::Playlists, "", "another liked song");
        let mixed = app.mixed_playlists.create("Mixed".into(), String::new());
        let rows = step(&app, Filter::Playlists, "", "a mixed playlist");
        assert!(
            rows.iter()
                .any(|entry| entry.page == Page::MixedPlaylist(mixed.clone()))
        );
        app.settings.library_by_you = !app.settings.library_by_you;
        step(&app, Filter::Playlists, "", "By You");
        app.settings.library_by_you = !app.settings.library_by_you;
        app.settings.streamer_mode = !app.settings.streamer_mode;
        step(&app, Filter::Playlists, "", "streamer mode");
        app.pixels_per_point *= 2.0;
        step(&app, Filter::Playlists, "", "another display");

        app.settings
            .library_sort
            .insert(Filter::Playlists, LibrarySort::Spotify);
        step(&app, Filter::Playlists, "", "Spotify's order");
        app.rootlist = vec![
            crate::player::RootlistEntry::FolderStart {
                id: "folder".into(),
                name: "Folder".into(),
            },
            crate::player::RootlistEntry::Playlist(uri("b")),
            crate::player::RootlistEntry::FolderEnd,
            crate::player::RootlistEntry::Playlist(uri("d")),
        ];
        let rows = step(&app, Filter::Playlists, "", "the folder tree");
        assert!(rows.iter().any(|entry| entry.uri == uri("b")));
        app.collapsed_folders.push("folder".into());
        let rows = step(&app, Filter::Playlists, "", "a folder rolled up");
        assert!(
            rows.iter()
                .any(|entry| matches!(&entry.folder, Some((id, true, 1)) if id == "folder"))
        );
        assert!(!rows.iter().any(|entry| entry.uri == uri("b")));

        step(&app, Filter::Albums, "", "the albums now");
        app.library.albums.items.push(SavedAlbum {
            added_at: Some("2026-01-02T03:04:05Z".into()),
            album: Album {
                id: "new".into(),
                name: "New album".into(),
                uri: "spotify:album:new".into(),
                ..Default::default()
            },
        });
        let rows = step(&app, Filter::Albums, "", "a saved album");
        assert!(rows.iter().any(|entry| entry.name == "New album"));
        step(&app, Filter::Artists, "", "the artists now");
        app.library.artists.items.push(Artist {
            name: "New artist".into(),
            uri: "spotify:artist:new".into(),
            ..Default::default()
        });
        let rows = step(&app, Filter::Artists, "", "a followed artist");
        assert!(rows.iter().any(|entry| entry.name == "New artist"));
        app.backend.shutdown();
    }
}
