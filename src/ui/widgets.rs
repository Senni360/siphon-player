//! Widgets shared by every view: covers, cards, track rows, menus, sliders.

use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, Sense, Stroke, Ui, UiBuilder, Vec2,
    pos2, vec2,
};

use std::collections::BTreeSet;

use crate::api::models::*;
use crate::app::App;
use crate::i18n::{Locale, gettext, ngettext, pgettext};
use crate::model::{Action, Dialog, DragEntry, DragTrack, Page, RowContext, RowPick};
use crate::theme::{self, Icon, Palette};
use crate::util;

pub const CARD_WIDTH: f32 = 172.0;
/// The cover inside a card, within its 12 point padding.
pub const CARD_ART: f32 = CARD_WIDTH - 24.0;
pub const CARD_GAP: f32 = 14.0;
pub const PAGE_PADDING: f32 = 24.0;

/// Availability belongs next to the source and artist, before playback.
pub fn preview_badge(ui: &mut Ui, palette: &Palette, locale: Locale) {
    theme::text(
        ui,
        gettext(locale, "Preview only"),
        theme::medium(11.0),
        palette.secondary,
    )
    .on_hover_text(gettext(
        locale,
        "SoundCloud only offers a preview of this track.",
    ));
}

/// A row says its source with the title's colour, so the only marker left
/// beside the artist is SoundCloud's "Preview only".
fn track_source_badges(ui: &mut Ui, palette: &Palette, locale: Locale, track: &Track) {
    if track.preview_only
        && crate::ui::kit::Source::of(&track.uri) == crate::ui::kit::Source::SoundCloud
    {
        preview_badge(ui, palette, locale);
    }
}

/// Draws an image (or a placeholder) in a square.
pub fn cover(
    ui: &mut Ui,
    palette: &Palette,
    url: Option<&str>,
    size: f32,
    radius: f32,
    fallback: Icon,
) -> Rect {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_cover(ui, palette, url, rect, radius, fallback, None);
    rect
}

#[derive(Default)]
pub(super) struct CoverSources<'a> {
    pub requested: Option<&'a str>,
    pub previous: Option<&'a str>,
    pub softened: Option<&'a egui::TextureHandle>,
    pub thumbnail: Option<&'a str>,
    pub align_thumbnail: bool,
}

pub fn paint_cover(
    ui: &Ui,
    palette: &Palette,
    url: Option<&str>,
    rect: Rect,
    radius: f32,
    fallback: Icon,
    art: Option<&crate::images::ArtLoader>,
) {
    paint_cover_with_thumbnail(
        ui,
        palette,
        CoverSources {
            requested: url,
            ..Default::default()
        },
        rect,
        radius,
        fallback,
        art,
    );
}

/// Paints the requested cover, keeping a softened thumbnail visible until it
/// is ready.
pub(super) fn paint_cover_with_thumbnail(
    ui: &Ui,
    palette: &Palette,
    sources: CoverSources<'_>,
    rect: Rect,
    radius: f32,
    fallback: Icon,
    art: Option<&crate::images::ArtLoader>,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let corner = CornerRadius::same(radius.min(127.0) as u8);
    let at = |url| CoverAt { url, rect, corner };
    // A copy at this size, or while it is made, the nearest copy of the
    // same artwork already on the GPU.
    let loaded = sources.requested.is_some_and(|url| {
        paint_cover_url(ui, at(url), art, false) || paint_nearest_copy(ui, at(url), art)
    }) || sources
        .previous
        .is_some_and(|url| paint_ready_cover_url(ui, at(url), art))
        || sources.softened.is_some_and(|texture| {
            paint_cover_texture(
                ui,
                egui::load::SizedTexture::from_handle(texture),
                rect,
                corner,
                sources.align_thumbnail,
            );
            true
        })
        || sources
            .thumbnail
            .is_some_and(|url| paint_cover_url(ui, at(url), art, sources.align_thumbnail));
    // A cover that had to be waited for comes up out of its placeholder.
    let waited = sources
        .requested
        .map(|url| egui::Id::new(("cover-waited", url, rect.width() as u32)));
    if let Some(waited) = waited {
        if !loaded {
            ui.ctx().data_mut(|data| data.insert_temp(waited, true));
        } else if ui
            .ctx()
            .data_mut(|data| data.remove_temp::<bool>(waited))
            .is_some()
        {
            super::kit::motion::begin(ui.ctx(), waited.with("fade"), super::kit::motion::ENTER);
        }
    }
    let revealing =
        waited.and_then(|waited| super::kit::motion::running(ui.ctx(), waited.with("fade")));
    if !loaded || revealing.is_some() {
        let cover = revealing.map_or(1.0, |t| 1.0 - t);
        let painter = ui.painter();
        let fill = theme::frosted(palette, 1.0);
        // Over a cover that is fading in the placeholder is solid, or the
        // cover would show through before its turn.
        let fill = if revealing.is_some() {
            fill.to_opaque().gamma_multiply(cover)
        } else {
            fill
        };
        if radius >= rect.width() / 2.0 - 0.5 {
            painter.circle_filled(rect.center(), rect.width() / 2.0, fill);
        } else {
            painter.rect_filled(rect, corner, fill);
        }
        if revealing.is_none() && radius < rect.width() / 2.0 - 0.5 {
            painter.rect_stroke(
                rect,
                corner,
                theme::frosted_edge(palette),
                egui::StrokeKind::Inside,
            );
            super::glass_sheen(ui, rect, radius);
        }
        let icon_size = (rect.width() * 0.36).clamp(12.0, 56.0);
        theme::paint_icon(
            ui,
            fallback,
            rect,
            icon_size,
            palette.secondary.gamma_multiply(0.7 * cover),
        );
    }
}

/// A cover to paint: its artwork, where it goes, and its corners.
#[derive(Clone, Copy)]
struct CoverAt<'a> {
    url: &'a str,
    rect: Rect,
    corner: CornerRadius,
}

/// Paints `cover`'s artwork only if it needs no wait on the network: a
/// copy made from bytes already loaded, or one already on the GPU.
fn paint_ready_cover_url(
    ui: &Ui,
    cover: CoverAt<'_>,
    art: Option<&crate::images::ArtLoader>,
) -> bool {
    art.is_some_and(|art| art.is_ready(cover.url)) && paint_cover_url(ui, cover, art, false)
        || paint_nearest_copy(ui, cover, art)
}

/// The size of the copy of a cover drawn at `rect`.
fn cover_copy_pixels(ui: &Ui, rect: Rect) -> u32 {
    crate::images::cover_pixels(rect.width().max(rect.height()) * ui.ctx().pixels_per_point())
}

/// Paints the copy of `cover`'s artwork already on the GPU that is nearest
/// the size it is drawn at, without asking for one to be made. The artwork
/// loader's bytes may be on their way back from the disk for another size
/// meanwhile; the copy is the texture egui already holds.
fn paint_nearest_copy(ui: &Ui, cover: CoverAt<'_>, art: Option<&crate::images::ArtLoader>) -> bool {
    let Some(art) = art else {
        return false;
    };
    let Some(uri) = art.nearest_copy(cover.url, cover_copy_pixels(ui, cover.rect)) else {
        return false;
    };
    let image = egui::Image::new(uri.as_str())
        .texture_options(crate::images::COVER_TEXTURE)
        .show_loading_spinner(false);
    let Ok(egui::load::TexturePoll::Ready { texture }) =
        image.load_for_size(ui.ctx(), cover.rect.size())
    else {
        return false;
    };
    art.touch(cover.url);
    let [width, height] = [texture.size.x, texture.size.y].map(|side| side.round() as usize);
    art.note_texture(cover.url, &uri, width, height);
    paint_cover_texture(ui, texture, cover.rect, cover.corner, false);
    true
}

/// How long after it was last the playing song's the last song's cover may
/// stand in for the next one's: long enough for a cover to load, short enough
/// that one which cannot be had, or a song after a gap, shows the placeholder.
const PLAYING_COVER_HOLD: f64 = 2.0;

/// The playing song's cover last shown whole in one place, and the input
/// time it was last the one asked for there.
#[derive(Clone)]
struct ShownCover {
    url: std::sync::Arc<str>,
    seen: f64,
}

/// The cover that stands in for `url`'s while it loads: the last one shown,
/// if it was another song's and it was the one asked for a moment ago.
fn stand_in(
    shown: Option<&ShownCover>,
    url: Option<&str>,
    now: f64,
) -> Option<std::sync::Arc<str>> {
    let shown = shown?;
    (url.is_some_and(|url| *shown.url != *url) && now - shown.seen < PLAYING_COVER_HOLD)
        .then(|| std::sync::Arc::clone(&shown.url))
}

/// Paints the playing song's cover. A new song's cover still being made
/// keeps the last song's in its place for a moment, so a change of song
/// does not pass through the placeholder. `key` tells apart the places that
/// show it.
pub fn playing_cover(
    ui: &Ui,
    palette: &Palette,
    art: &crate::images::ArtLoader,
    key: &str,
    url: Option<&str>,
    rect: Rect,
    radius: f32,
) {
    let id = egui::Id::new(("playing-cover", key));
    let now = ui.input(|input| input.time);
    let shown = ui.ctx().data(|data| data.get_temp::<ShownCover>(id));
    let previous = stand_in(shown.as_ref(), url, now);
    paint_cover_with_thumbnail(
        ui,
        palette,
        CoverSources {
            requested: url,
            previous: previous.as_deref(),
            ..Default::default()
        },
        rect,
        radius,
        Icon::Music,
        Some(art),
    );
    // Remembered while its own cover has a copy, from the frame it shows.
    if let Some(url) = url
        && art.has_copy(url)
    {
        let url = match shown {
            Some(shown) if *shown.url == *url => shown.url,
            _ => std::sync::Arc::from(url),
        };
        ui.ctx()
            .data_mut(|data| data.insert_temp(id, ShownCover { url, seen: now }));
    }
}

/// Paints `cover`'s artwork from a copy scaled on the CPU to the pixels it
/// covers, so the GPU holds no more than the screen shows and fine detail
/// survives. Artwork that is not fetched over the network is drawn as it is.
fn paint_cover_url(
    ui: &Ui,
    cover: CoverAt<'_>,
    art: Option<&crate::images::ArtLoader>,
    shift_thumbnail: bool,
) -> bool {
    let CoverAt { url, rect, corner } = cover;
    if let Some(art) = art {
        art.touch(url);
    }
    let scaled = (url.starts_with("https://") || url.starts_with("http://"))
        .then(|| crate::images::scaled_uri(url, cover_copy_pixels(ui, rect)));
    let uri = scaled.as_deref().unwrap_or(url);
    let image = egui::Image::new(uri)
        .texture_options(crate::images::COVER_TEXTURE)
        .show_loading_spinner(false);
    let Ok(egui::load::TexturePoll::Ready { texture }) = image.load_for_size(ui.ctx(), rect.size())
    else {
        return false;
    };
    match art {
        Some(art) => {
            let [width, height] =
                [texture.size.x, texture.size.y].map(|side| side.round() as usize);
            // Only on the frame this copy's texture first appears: the same
            // artwork can be wanted at another size, a row's and a page
            // header's, and releasing the bytes on every frame of the one
            // already made would snatch them from the other each time they
            // came back from the disk, so it never got made.
            if art.note_texture(url, uri, width, height) {
                art.release_bytes(url);
                crate::images::forget_decoded(ui.ctx(), uri);
            }
        }
        // Nothing tracks this cover's copies, so let go of the decoded one
        // as soon as egui holds the texture.
        None => crate::images::forget_decoded(ui.ctx(), uri),
    }
    paint_cover_texture(ui, texture, rect, corner, shift_thumbnail);
    true
}

fn paint_cover_texture(
    ui: &Ui,
    texture: egui::load::SizedTexture,
    rect: Rect,
    corner: CornerRadius,
    shift_thumbnail: bool,
) {
    let image_aspect = texture.size.x / texture.size.y;
    let rect_aspect = rect.width() / rect.height();
    let mut uv = if image_aspect > rect_aspect {
        let visible_width = rect_aspect / image_aspect;
        let inset = (1.0 - visible_width) / 2.0;
        Rect::from_min_max(pos2(inset, 0.0), pos2(1.0 - inset, 1.0))
    } else {
        let visible_height = image_aspect / rect_aspect;
        let inset = (1.0 - visible_height) / 2.0;
        Rect::from_min_max(pos2(0.0, inset), pos2(1.0, 1.0 - inset))
    };
    if shift_thumbnail {
        // Spotify's larger rendition lands about one thumbnail texel down
        // and right. Crop the preview's last row and column so it starts in
        // that same position and holds still when the full cover replaces it.
        uv.max -= uv.size() / 64.0;
    }
    egui::Image::new(texture)
        .uv(uv)
        .corner_radius(corner)
        .paint_at(ui, rect);
}

/// A soft drop shadow under a cover or card.
pub fn paint_shadow(ui: &Ui, palette: &Palette, rect: Rect, radius: f32) {
    if !palette.dark {
        return;
    }
    let shadow = egui::epaint::Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    ui.painter()
        .add(shadow.as_shape(rect, CornerRadius::same(radius as u8)));
}

/// Fills `rect` with a vertical gradient from `top` to `bottom`.
pub fn paint_vertical_gradient(ui: &Ui, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// Lays out only the rows that intersect the visible area of the enclosing
/// scroll view. Every row must occupy exactly `row_height`.
pub fn virtual_rows(
    ui: &mut Ui,
    count: usize,
    row_height: f32,
    mut row: impl FnMut(&mut Ui, usize),
) {
    if count == 0 {
        return;
    }
    let glide_id = list_id(ui);
    let previous_spacing = ui.spacing().item_spacing;
    ui.spacing_mut().item_spacing.y = 0.0;
    let clip = ui.clip_rect();
    let start_y = ui.cursor().top();
    let width = ui.available_width();
    // Retain a neighbour on either side so Tab can focus it and scroll it in.
    let first = (((clip.top() - start_y) / row_height).floor().max(0.0) as usize)
        .min(count)
        .saturating_sub(1);
    let last = (((clip.bottom() - start_y) / row_height).ceil().max(0.0) as usize + 1).min(count);
    if first > 0 {
        ui.allocate_space(vec2(width, first as f32 * row_height));
    }
    // One light serves the whole list and glides from row to row after the
    // pointer. It is painted behind them, in a place kept for it here.
    let playing_slot = ui.painter().add(egui::Shape::Noop);
    let glide_slot = ui.painter().add(egui::Shape::Noop);
    let outer_glide = ui.ctx().data_mut(|data| {
        let outer = data.remove_temp::<RowGlide>(row_glide_key());
        data.insert_temp(row_glide_key(), RowGlide::default());
        outer
    });
    // Every row on screen when a page opens comes in, top to bottom. The wave
    // goes by where a row sits in the window, not by how many there are, so it
    // reaches the last visible row on any screen and at any zoom.
    let entering = super::rows_enter(ui.ctx());
    let late = if entering {
        list_arrived_late(ui.ctx(), glide_id)
    } else {
        0.0
    };
    let wave = ui
        .ctx()
        .data_mut(|data| data.remove_temp::<WaveStart>(wave_key()))
        .map(|wave| wave.0);
    for index in first..last {
        let top = start_y + index as f32 * row_height;
        let t = if entering {
            // A row first reached by scrolling comes up once, quickly; it never
            // goes fully clear, so a fast scroll still reads.
            let reached = super::kit::motion::appear(
                ui.ctx(),
                glide_id.with(("reached", index)),
                super::kit::motion::POPOVER * 1.3,
                0.0,
            );
            super::entering(ui.ctx(), late + entrance_delay(top, clip)).min(0.35 + 0.65 * reached)
        } else if let Some(wave) = wave {
            wave_progress(ui.ctx(), wave, entrance_delay(top, clip))
        } else {
            1.0
        };
        let opacity = ui.opacity();
        if t >= 1.0 {
            row(ui, index);
            // A row may have dimmed itself as it arrived.
            ui.set_opacity(opacity);
            continue;
        }
        // Never quite nothing: egui leaves out what is wholly transparent.
        ui.multiply_opacity(t.max(0.02));
        let layer = ui.layer_id();
        let start = super::kit::motion::mark(ui.ctx(), layer);
        row(ui, index);
        super::kit::motion::shift_since(ui.ctx(), layer, start, vec2(0.0, (1.0 - t) * 8.0));
        ui.set_opacity(opacity);
    }
    let glide = ui.ctx().data_mut(|data| {
        let glide = data
            .remove_temp::<RowGlide>(row_glide_key())
            .unwrap_or_default();
        if let Some(outer) = outer_glide {
            data.insert_temp(row_glide_key(), outer);
        }
        glide
    });
    paint_row_glide(ui, glide_slot, glide_id, glide, start_y);
    paint_playing_light(ui, playing_slot, glide_id, glide.playing, start_y);
    if last < count {
        ui.allocate_space(vec2(width, (count - last) as f32 * row_height));
    }
    ui.spacing_mut().item_spacing = previous_spacing;
}

/// When a list drawn outside a page's entrance last changed its contents.
#[derive(Clone, Copy, Default)]
struct WaveStart(f64);

fn wave_key() -> egui::Id {
    egui::Id::new("rows-wave")
}

/// Brings the next list in as a wave whenever `key` (what it shows) changes.
pub(crate) fn wave_on_change(ctx: &egui::Context, list: &str, key: String) {
    let id = egui::Id::new(("rows-wave-key", list));
    let before = ctx.data(|data| data.get_temp::<String>(id));
    let now = ctx.input(|input| input.time);
    ctx.data_mut(|data| {
        if before.is_some_and(|before| before != key) {
            data.insert_temp(id.with("at"), now);
        }
        data.insert_temp(id, key);
        if let Some(at) = data.get_temp::<f64>(id.with("at")) {
            data.insert_temp(wave_key(), WaveStart(at));
        }
    });
}

fn wave_progress(ctx: &egui::Context, started: f64, delay: f32) -> f32 {
    use super::kit::motion;
    let length = crate::motion::seconds(ctx, motion::ENTER);
    if length <= 0.0 {
        return 1.0;
    }
    let elapsed = (ctx.input(|input| input.time) - started) as f32 - delay;
    let t = motion::ease(elapsed / length);
    if t < 1.0 {
        ctx.request_repaint();
    }
    t
}

/// A name for this list that stays the same from frame to frame, by its order
/// among the lists its parent draws.
fn list_id(ui: &Ui) -> egui::Id {
    let frame = ui.ctx().cumulative_frame_nr();
    let key = ui.id().with("lists-this-frame");
    let nth = ui.ctx().data_mut(|data| {
        let entry = data.get_temp_mut_or_insert_with(key, || (frame, 0_u32));
        if entry.0 != frame {
            *entry = (frame, 0);
        }
        entry.1 += 1;
        entry.1
    });
    ui.id().with(("row-list", nth))
}

/// How long after its page opened this list first drew rows, so that a list that
/// had to load gets the same entrance when it comes.
fn list_arrived_late(ctx: &egui::Context, list: egui::Id) -> f32 {
    let Some(opened) = super::page_opened(ctx) else {
        return 0.0;
    };
    let now = ctx.input(|input| input.time);
    let key = list.with("arrived");
    let first = ctx.data_mut(|data| {
        let entry = data.get_temp_mut_or_insert_with(key, || (opened, now));
        if entry.0 != opened {
            *entry = (opened, now);
        }
        entry.1
    });
    (first - opened) as f32
}

/// What a list's rows ask of its gliding light this frame.
#[derive(Clone, Copy, Default)]
struct RowGlide {
    /// The row under the pointer or the keyboard.
    target: Option<Rect>,
    color: Option<Color32>,
    /// The row of the song that is playing, while it is on screen.
    playing: Option<Rect>,
}

fn row_glide_key() -> egui::Id {
    egui::Id::new("row-glide-frame")
}

/// Whether a list with a gliding light is being drawn.
fn in_row_list(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp::<RowGlide>(row_glide_key()).is_some())
}

/// Has the list's gliding light come to `rect`, if a list is being drawn.
/// Returns whether it did; a row outside any list lights itself.
pub(crate) fn claim_row_glide(ctx: &egui::Context, rect: Rect, color: Color32) -> bool {
    ctx.data_mut(|data| {
        if data.get_temp::<RowGlide>(row_glide_key()).is_none() {
            return false;
        }
        let glide = data.get_temp_mut_or_default::<RowGlide>(row_glide_key());
        glide.target = Some(rect);
        glide.color = Some(color);
        true
    })
}

/// Marks `rect` as the playing song's row, if a list is being drawn.
fn claim_playing_row(ctx: &egui::Context, rect: Rect) {
    ctx.data_mut(|data| {
        if data.get_temp::<RowGlide>(row_glide_key()).is_some() {
            data.get_temp_mut_or_default::<RowGlide>(row_glide_key())
                .playing = Some(rect);
        }
    });
}

/// A faint band and an accent stroke on the playing song's row. When the song
/// changes they travel down the list to the next song's row.
fn paint_playing_light(
    ui: &Ui,
    slot: egui::layers::ShapeIdx,
    id: egui::Id,
    playing: Option<Rect>,
    start_y: f32,
) {
    use super::kit::motion;
    let ctx = ui.ctx();
    let id = id.with("playing");
    let lit = motion::toward(ctx, id.with("lit"), playing.is_some(), motion::POPOVER);
    if let Some(rect) = playing {
        ctx.data_mut(|data| {
            data.insert_temp(id.with("edges"), (rect.left(), rect.right(), rect.height()));
            data.insert_temp(id.with("aim"), rect.top() - start_y);
        });
        if lit < 0.02 {
            motion::spring_jump(ctx, id.with("top"), rect.top() - start_y);
        }
    }
    if lit <= 0.0 {
        return;
    }
    let edges = ctx.data(|data| data.get_temp::<(f32, f32, f32)>(id.with("edges")));
    let aim = ctx.data(|data| data.get_temp::<f32>(id.with("aim")));
    let (Some((left, right, height)), Some(aim)) = (edges, aim) else {
        return;
    };
    let top = start_y
        + motion::spring(
            ctx,
            id.with("top"),
            aim,
            motion::Spring {
                period: 0.4,
                bounce: 0.1,
            },
        );
    let rect = Rect::from_min_size(pos2(left, top), vec2(right - left, height));
    let accent = ui.visuals().selection.bg_fill;
    ui.painter().set(
        slot,
        egui::Shape::Vec(vec![
            egui::epaint::RectShape::filled(
                rect,
                CornerRadius::same(6),
                accent.gamma_multiply(0.09 * lit),
            )
            .into(),
            egui::epaint::RectShape::filled(
                Rect::from_center_size(
                    pos2(rect.left() + 1.5, rect.center().y),
                    vec2(3.0, (height - 18.0).max(8.0)),
                ),
                CornerRadius::same(2),
                accent.gamma_multiply(lit),
            )
            .into(),
        ]),
    );
}

/// Paints a list's light where its row is, gliding from where it was. It is kept
/// relative to the list so that scrolling carries it along without lag.
fn paint_row_glide(
    ui: &Ui,
    slot: egui::layers::ShapeIdx,
    id: egui::Id,
    glide: RowGlide,
    start_y: f32,
) {
    use super::kit::motion;
    let ctx = ui.ctx();
    let lit = motion::toward(
        ctx,
        id.with("lit"),
        glide.target.is_some(),
        motion::FEEDBACK,
    );
    if let Some(target) = glide.target {
        ctx.data_mut(|data| {
            data.insert_temp(
                id.with("rect"),
                (target.left(), target.right(), target.height()),
            )
        });
        if let Some(color) = glide.color {
            ctx.data_mut(|data| data.insert_temp(id.with("color"), color));
        }
        // The light appears on the row it arrives at, and travels from there.
        if lit < 0.02 {
            motion::spring_jump(ctx, id.with("top"), target.top() - start_y);
        }
    }
    if lit <= 0.0 {
        return;
    }
    let Some((left, right, height)) =
        ctx.data(|data| data.get_temp::<(f32, f32, f32)>(id.with("rect")))
    else {
        return;
    };
    let Some(color) = ctx.data(|data| data.get_temp::<Color32>(id.with("color"))) else {
        return;
    };
    let last = ctx
        .data(|data| data.get_temp::<f32>(id.with("last")))
        .unwrap_or(0.0);
    let aim = glide.target.map_or(last, |target| target.top() - start_y);
    ctx.data_mut(|data| data.insert_temp(id.with("last"), aim));
    let top = start_y + motion::spring(ctx, id.with("top"), aim, motion::FOLLOW);
    let rect = Rect::from_min_size(pos2(left, top), vec2(right - left, height));
    let shape =
        egui::epaint::RectShape::filled(rect, CornerRadius::same(6), color.gamma_multiply(lit));
    ui.painter().set(slot, shape);
}

/// How long the entrance takes to travel from the top of the window to its foot.
const ENTRANCE_WAVE: f32 = 0.34;

/// How long a row whose top is at `top` waits to enter, by where it sits in the
/// visible area `clip`. Anything above or below takes the nearest edge's time.
pub(crate) fn entrance_delay(top: f32, clip: Rect) -> f32 {
    ((top - clip.top()) / clip.height().max(1.0)).clamp(0.0, 1.0) * ENTRANCE_WAVE
}

/// A wrapping grid of cards, laid out row by row so only visible cards are
/// measured and painted.
pub fn virtual_wrapped_cards(
    ui: &mut Ui,
    count: usize,
    card_height: f32,
    mut card: impl FnMut(&mut Ui, usize),
) {
    if count == 0 {
        return;
    }
    let spacing = CARD_GAP / 2.0;
    let row_width = ui.available_width().max(CARD_WIDTH);
    let cards_per_row = ((row_width + spacing) / (CARD_WIDTH + spacing))
        .floor()
        .max(1.0) as usize;
    let row_count = count.div_ceil(cards_per_row);
    // CARD_GAP is already in the row height. Do not also inherit item_spacing.y.
    let previous_spacing = ui.spacing().item_spacing;
    ui.spacing_mut().item_spacing.y = 0.0;
    let grid_id = ui.unique_id().with("virtual-card");
    virtual_rows(ui, row_count, card_height + CARD_GAP, |ui, row| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(spacing, CARD_GAP);
            let start = row * cards_per_row;
            let end = (start + cards_per_row).min(count);
            for index in start..end {
                ui.scope_builder(UiBuilder::new().id(grid_id.with(index)), |ui| {
                    card(ui, index);
                });
            }
        });
        ui.allocate_space(vec2(row_width, CARD_GAP));
    });
    ui.spacing_mut().item_spacing = previous_spacing;
}

/// Asks for the next page when the user scrolls near the end of a list.
pub fn load_more_when_near_end(ui: &Ui, app: &mut App, page: Page, can_load: bool) {
    if !can_load {
        return;
    }
    let clip = ui.clip_rect();
    let cursor = ui.cursor().top();
    if cursor - clip.bottom() < 900.0 {
        app.actions.push(Action::LoadMore(page));
    }
}

/// One entry in a popup menu. Closes the menu when chosen.
pub fn menu_item(ui: &mut Ui, palette: &Palette, icon: Option<Icon>, label: &str) -> bool {
    menu_item_enabled(ui, palette, icon, label, true)
}

pub fn menu_item_enabled(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
) -> bool {
    menu_item_response(ui, palette, icon, label, enabled, false).1
}

/// A menu item that may be highlighted as the keyboard's choice, as the
/// pointer would highlight it. Returns its response and whether it was
/// clicked.
fn menu_item_response(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
    highlighted: bool,
) -> (egui::Response, bool) {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, 28.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if ui.is_rect_visible(rect) {
        settle_menu_row(ui, rect, |ui| {
            let lit = menu_row_light(ui, palette, rect, &response, highlighted, enabled);
            paint_menu_item(ui, palette, rect, icon, label, enabled, lit);
        });
    }
    response.widget_info(|| {
        let mut info =
            egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled && ui.is_enabled(), label);
        if highlighted {
            info.selected = Some(true);
        }
        info
    });
    theme::focus_ring(ui, &response);
    if enabled {
        crate::autoscroll::row(ui, &response);
    }
    let clicked = enabled && response.clicked();
    if clicked {
        ui.close();
    }
    (response, clicked)
}

/// Draws a menu row so that rows settle into place from the top of the
/// menu as it opens.
fn settle_menu_row(ui: &mut Ui, rect: Rect, paint: impl FnOnce(&mut Ui)) {
    use super::kit::motion;
    let opened = motion::opening(ui.ctx(), ui.id().with("menu-opened"), motion::POPOVER * 2.5);
    let down = ((rect.top() - ui.max_rect().top()) / 260.0).clamp(0.0, 0.5);
    let settled = (motion::unease(opened) / (1.0 - down).max(0.5) - down).clamp(0.0, 1.0);
    let settled = motion::ease(settled);
    let opacity = ui.opacity();
    // Never quite nothing: egui leaves out what is wholly transparent.
    ui.multiply_opacity(settled.max(0.02));
    let layer = ui.layer_id();
    let start = motion::mark(ui.ctx(), layer);
    paint(ui);
    motion::shift_since(ui.ctx(), layer, start, vec2(0.0, (1.0 - settled) * 6.0));
    ui.set_opacity(opacity);
}

/// Lights a menu row under the pointer or the keyboard's choice, easing
/// in and out. Returns how lit it is.
fn menu_row_light(
    ui: &Ui,
    palette: &Palette,
    rect: Rect,
    response: &egui::Response,
    highlighted: bool,
    enabled: bool,
) -> f32 {
    use super::kit::motion;
    let lit = motion::toward(
        ui.ctx(),
        response.id.with("menu-lit"),
        (response.hovered() || highlighted) && enabled,
        motion::FEEDBACK * 0.7,
    );
    if lit > 0.0 {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(6),
            palette.surface_hover.gamma_multiply(lit),
        );
    }
    lit
}

fn paint_menu_item(
    ui: &Ui,
    palette: &Palette,
    rect: Rect,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
    lit: f32,
) {
    let color = if enabled { palette.text } else { palette.dim };
    let mut x = rect.left() + 10.0;
    if let Some(icon) = icon {
        let icon_rect = Rect::from_center_size(
            pos2(x + 8.0 + lit * 2.0, rect.center().y),
            Vec2::splat(16.0),
        );
        icon.image(
            if enabled {
                palette.secondary
            } else {
                palette.dim
            },
            16.0,
        )
        .paint_at(ui, icon_rect);
        x += 26.0;
    }
    // A playlist can be named a paragraph; the label ends at the menu's
    // edge instead of running past it.
    let galley = crate::bidi::layout(
        ui.painter(),
        label,
        theme::regular(13.5),
        color,
        (rect.right() - 10.0 - x).max(0.0),
        1,
        Some(crate::bidi::ELLIPSIS),
    );
    let text_rect = Rect::from_min_max(
        pos2(x, rect.center().y - galley.size().y / 2.0),
        pos2(rect.right() - 10.0, rect.center().y + galley.size().y / 2.0),
    );
    ui.painter()
        .galley(crate::bidi::galley_pos(text_rect, &galley), galley, color);
}

/// One entry in a popup menu that opens a child submenu.
pub fn menu_submenu<R>(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<egui::InnerResponse<R>> {
    submenu(ui, palette, icon, label, None, add_contents)
}

/// A submenu that holds a field to type in. A click inside it focuses the
/// field or scrolls its list instead of closing the menu; its entries still
/// close the menu when chosen.
fn menu_submenu_with_field<R>(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<egui::InnerResponse<R>> {
    submenu(
        ui,
        palette,
        icon,
        label,
        Some(egui::PopupCloseBehavior::CloseOnClickOutside),
        add_contents,
    )
}

fn submenu<R>(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    close_behavior: Option<egui::PopupCloseBehavior>,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<egui::InnerResponse<R>> {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    let is_in_menu = egui::menu::is_in_menu(ui);
    let submenu_id = egui::menu::SubMenu::id_from_widget_id(response.id);
    let is_open = if is_in_menu {
        egui::menu::MenuState::from_ui(ui, |state, _| state.open_item == Some(submenu_id))
    } else {
        egui::Popup::menu(&response).is_open()
    };

    if ui.is_rect_visible(rect) {
        if response.hovered() || is_open {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), palette.surface_hover);
        }
        let color = palette.text;
        let mut x = rect.left() + 10.0;
        if let Some(icon) = icon {
            let icon_rect =
                Rect::from_center_size(pos2(x + 8.0, rect.center().y), Vec2::splat(16.0));
            icon.image(palette.secondary, 16.0).paint_at(ui, icon_rect);
            x += 26.0;
        }

        let arrow_galley = crate::bidi::layout(
            ui.painter(),
            egui::menu::SubMenuButton::RIGHT_ARROW,
            theme::regular(11.0),
            palette.secondary,
            16.0,
            1,
            None,
        );
        let arrow_width = arrow_galley.size().x;
        let arrow_rect = Rect::from_min_max(
            pos2(
                rect.right() - 10.0 - arrow_width,
                rect.center().y - arrow_galley.size().y / 2.0,
            ),
            pos2(
                rect.right() - 10.0,
                rect.center().y + arrow_galley.size().y / 2.0,
            ),
        );
        ui.painter().galley(
            crate::bidi::galley_pos(arrow_rect, &arrow_galley),
            arrow_galley,
            palette.secondary,
        );

        let max_text_width = (rect.right() - 10.0 - arrow_width - 6.0 - x).max(0.0);
        let galley = crate::bidi::layout(
            ui.painter(),
            label,
            theme::regular(13.5),
            color,
            max_text_width,
            1,
            Some(crate::bidi::ELLIPSIS),
        );
        let text_rect = Rect::from_min_max(
            pos2(x, rect.center().y - galley.size().y / 2.0),
            pos2(
                rect.right() - 10.0 - arrow_width - 6.0,
                rect.center().y + galley.size().y / 2.0,
            ),
        );
        ui.painter()
            .galley(crate::bidi::galley_pos(text_rect, &galley), galley, color);
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    theme::focus_ring(ui, &response);
    let mut config = egui::menu::MenuConfig::find(ui);
    if let Some(close_behavior) = close_behavior {
        config = config.close_behavior(close_behavior);
    }
    if is_in_menu {
        egui::menu::SubMenu::new()
            .config(config)
            .show(ui, &response, add_contents)
    } else {
        egui::Popup::menu(&response)
            .close_behavior(config.close_behavior)
            .style(config.style.clone())
            .info(
                egui::UiStackInfo::new(egui::UiKind::Menu)
                    .with_tag_value(egui::menu::MenuConfig::MENU_CONFIG_TAG, config),
            )
            .show(add_contents)
    }
}

pub fn menu_separator(ui: &mut Ui, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
    ui.painter().hline(
        rect.x_range().shrink(6.0),
        rect.center().y,
        Stroke::new(1.0, palette.outline),
    );
}

/// The frame every popup menu uses.
pub fn menu_frame(palette: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.overlay)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(egui::Margin::same(6))
        .shadow(egui::epaint::Shadow {
            offset: [0, 6],
            blur: 20,
            spread: 0,
            color: palette.shadow,
        })
}

/// Context menu for actions on selected tracks.
///
/// Tracks stay in table order rather than selection order.
pub fn picked_menu(
    ui: &mut Ui,
    app: &mut App,
    songs: &[PlayableItem],
    positions: &[u32],
    editable_playlist: Option<&(String, Option<String>)>,
) {
    let palette = app.palette;
    let locale = app.locale;
    ui.set_min_width(220.0);
    ui.set_max_width(300.0);
    let count = songs.len();
    let uris: Vec<String> = songs.iter().map(|item| item.uri().to_string()).collect();
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        ui.label(
            egui::RichText::new(
                ngettext(
                    locale,
                    // Translators: Keep {count} exactly as written. It becomes the number of selected songs.
                    "{count} song",
                    "{count} songs",
                    count as u32,
                )
                .replace("{count}", &count.to_string()),
            )
            .font(theme::medium(12.0))
            .color(palette.secondary),
        );
    });
    ui.add_space(4.0);
    menu_separator(ui, &palette);
    // Local files queue only on this computer's player (#1002); the
    // others in the selection still go.
    let queueable = songs.iter().any(|item| app.can_queue(item.uri()));
    if menu_item_enabled(
        ui,
        &palette,
        Some(Icon::SkipForward),
        &gettext(locale, "Play next"),
        app.queue_locally_reorderable() && queueable,
    ) {
        app.actions.push(Action::PlayNext {
            items: songs.to_vec(),
        });
    }
    if menu_item_enabled(
        ui,
        &palette,
        Some(Icon::ListEnd),
        &gettext(locale, "Add to queue"),
        queueable,
    ) {
        app.actions.push(Action::QueueMany {
            songs: songs
                .iter()
                .map(|item| (item.uri().to_string(), item.name().to_string()))
                .collect(),
        });
    }
    // Set one explicit saved state for the full selection.
    let savable: Vec<_> = uris
        .iter()
        .filter(|uri| matches!(util::uri_kind(uri), Some("track" | "episode")))
        .cloned()
        .collect();
    let all_saved = savable.iter().all(|uri| app.is_saved(uri).unwrap_or(false));
    let (icon, text) = if all_saved {
        (
            Icon::HeartFilled,
            gettext(locale, "Remove from Liked Songs"),
        )
    } else {
        (Icon::Heart, gettext(locale, "Save to Liked Songs"))
    };
    let text = if savable.len() < uris.len() {
        let count = savable.len();
        let eligible = ngettext(
            locale,
            "{count} Spotify song",
            "{count} Spotify songs",
            count as u32,
        )
        .replace("{count}", &count.to_string());
        format!("{text} ({eligible})")
    } else {
        text.into_owned()
    };
    if !savable.is_empty() && menu_item(ui, &palette, Some(icon), &text) {
        app.actions.push(Action::SetSavedMany {
            uris: savable,
            saved: !all_saved,
        });
    }
    // One entry covers the whole selection on both the unsorted context and
    // a sorted or filtered view. The caller only passes a playlist when
    // every picked row shares it.
    if let Some((playlist_id, _)) = editable_playlist
        && menu_item(
            ui,
            &palette,
            Some(Icon::Minus),
            &gettext(locale, "Remove from this playlist"),
        )
    {
        app.actions.push(Action::RemoveFromPlaylist {
            playlist_id: playlist_id.clone(),
            uris: uris.clone(),
            positions: positions.to_vec(),
        });
    }
    add_to_playlist_menu(ui, app, songs);
    if songs.iter().any(|item| app.download_source(item).is_some())
        && download_menu_item(ui, app, "Download")
    {
        app.actions.push(Action::Download(songs.to_vec()));
    }
}

/// Common availability and install guidance for rows and collection headers.
fn download_menu_item(ui: &mut Ui, app: &App, label: &str) -> bool {
    let enabled =
        app.downloads.available && app.downloads.active.len() < crate::downloads::MAX_BATCHES;
    let (response, clicked) = menu_item_response(
        ui,
        &app.palette,
        Some(Icon::Download),
        label,
        enabled,
        false,
    );
    if !enabled {
        response.on_hover_text(if app.downloads.available {
            "Wait for a download to finish before starting another."
        } else {
            crate::downloads::INSTALL_HELP
        });
    } else {
        response.on_hover_text("Save audio with the Siphon extension helper. Spotify tracks use a matched YouTube recording.");
    }
    clicked
}

fn add_to_playlist_menu(ui: &mut Ui, app: &mut App, items: &[PlayableItem]) {
    playlist_add_menu(ui, app, items, None);
}

pub(crate) fn soundcloud_playlist_add_menu(ui: &mut Ui, app: &mut App, uri: &str) {
    playlist_add_menu(ui, app, &[], Some(uri));
}

fn playlist_add_menu(ui: &mut Ui, app: &mut App, items: &[PlayableItem], source: Option<&str>) {
    let query_id = ui.make_persistent_id("add-to-playlist-query");
    let palette = app.palette;
    let opened = menu_submenu_with_field(
        ui,
        &palette,
        Some(Icon::ListPlus),
        &gettext(app.locale, "Add to playlist"),
        |ui| {
            let frame = ui.ctx().cumulative_frame_nr();
            let previous = ui
                .data(|data| data.get_temp::<(u64, String)>(query_id))
                .filter(|(last_frame, _)| frame.saturating_sub(*last_frame) <= 1);
            let fresh = previous.is_none();
            let mut query = previous.map(|(_, query)| query).unwrap_or_default();
            let field = playlist_picker_source(ui, app, items, &mut query, source, None);
            if fresh {
                field.request_focus();
            }
            ui.data_mut(|data| data.insert_temp(query_id, (frame, query)));
        },
    );
    if opened.is_none() {
        ui.data_mut(|data| data.remove::<(u64, String)>(query_id));
    }
}

/// How a playlist's row in the heart's checklist is marked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mark {
    /// The song is in it, or goes in on Done.
    Checked,
    Unchecked,
    /// The playlist is not read far enough to say. A check adds the song;
    /// nothing is ever taken out of a playlist marked this way.
    Unknown,
}

/// The heart's checklist for one song: whether it stays liked and which
/// playlists hold it, as when it opened and as the listener has set them.
/// Done turns the difference into one [`Action::UpdatePlaylists`].
#[derive(Clone, Debug)]
pub(crate) struct PlaylistChecks {
    pub uri: String,
    /// The Liked row, or `None` for a song without one: a YouTube song or
    /// a shared song keeps its one-click heart.
    pub liked: Option<bool>,
    holding: BTreeSet<String>,
    unread: BTreeSet<String>,
    chosen: BTreeSet<String>,
}

impl PlaylistChecks {
    /// The checklist of a liked `item`, as the library holds it now.
    pub(crate) fn new(app: &App, item: &PlayableItem) -> Self {
        let uri = item.uri();
        // Not `youtube::is_external`: that counts SoundCloud too, whose
        // songs keep their SoundCloud Likes row.
        let liked = (!crate::youtube::is_track_uri(uri) && !crate::shared_songs::is_song(uri))
            .then_some(true);
        let mut holding = BTreeSet::new();
        let mut unread = BTreeSet::new();
        for (id, _) in app.editable_playlists() {
            // A mixed playlist, and the songs from elsewhere this computer
            // adds to a Spotify playlist, are always here in full. A
            // Spotify playlist's own songs only as far as its page is read.
            let held = if let Some(mixed) = id.strip_prefix(crate::mixed_playlists::PLAYLIST_PREFIX)
            {
                Some(app.mixed_playlists.get(mixed).is_some_and(|playlist| {
                    playlist.entries.iter().any(|entry| entry.track.uri == uri)
                }))
            } else if crate::youtube::is_external(uri) {
                Some(app.playlist_overlay.get(&id).is_some_and(|overlay| {
                    overlay.entries.iter().any(|row| row.entry.track.uri == uri)
                }))
            } else {
                app.local_playlist_duplicates(&id, std::slice::from_ref(item))
                    .map(|found| !found.is_empty())
            };
            match held {
                Some(true) => {
                    holding.insert(id);
                }
                Some(false) => {}
                None => {
                    unread.insert(id);
                }
            }
        }
        Self {
            uri: uri.to_owned(),
            liked,
            chosen: holding.clone(),
            holding,
            unread,
        }
    }

    pub(crate) fn mark(&self, id: &str) -> Mark {
        if self.chosen.contains(id) {
            Mark::Checked
        } else if self.unread.contains(id) {
            Mark::Unknown
        } else {
            Mark::Unchecked
        }
    }

    pub(crate) fn toggle(&mut self, id: &str) {
        if !self.chosen.remove(id) {
            self.chosen.insert(id.to_owned());
        }
    }

    pub(crate) fn toggle_liked(&mut self) {
        if let Some(liked) = &mut self.liked {
            *liked = !*liked;
        }
    }

    /// What Done does, or `None` when nothing changed. `destinations` are
    /// the playlists the song can go into, with their names.
    pub(crate) fn changes(
        &self,
        item: &PlayableItem,
        destinations: &[(String, String)],
    ) -> Option<Action> {
        let unlike = self.liked == Some(false);
        let remove: Vec<String> = self.holding.difference(&self.chosen).cloned().collect();
        let add: Vec<(String, String)> = destinations
            .iter()
            .filter(|(id, _)| self.chosen.contains(id) && !self.holding.contains(id))
            .cloned()
            .collect();
        (unlike || !add.is_empty() || !remove.is_empty()).then(|| Action::UpdatePlaylists {
            item: Box::new(item.clone()),
            unlike,
            add,
            remove,
        })
    }
}

/// What a picker row shows before its name.
#[derive(Clone, Copy)]
enum PickerCover<'a> {
    Playlist(Option<&'a str>),
    Liked,
    SoundCloudLikes,
}

/// A row of the playlist picker: a cover, a name and, in the heart's
/// checklist, a mark. A plain row closes the menu when chosen, as any menu
/// item does; a checklist row toggles and leaves the menu open.
fn picker_row(
    ui: &mut Ui,
    palette: &Palette,
    art: &crate::images::ArtLoader,
    cover: PickerCover<'_>,
    label: &str,
    highlighted: bool,
    mark: Option<Mark>,
) -> (egui::Response, bool) {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
    if ui.is_rect_visible(rect) {
        settle_menu_row(ui, rect, |ui| {
            menu_row_light(ui, palette, rect, &response, highlighted, true);
            let art_rect = Rect::from_center_size(
                pos2(rect.left() + 20.0, rect.center().y),
                Vec2::splat(24.0),
            );
            match cover {
                PickerCover::Playlist(url) => {
                    paint_cover(ui, palette, url, art_rect, 4.0, Icon::Music, Some(art));
                }
                PickerCover::Liked => super::sidebar::liked_cover(ui, art_rect, 4.0),
                PickerCover::SoundCloudLikes => {
                    paint_cover(ui, palette, None, art_rect, 4.0, Icon::Heart, None);
                }
            }
            let x = art_rect.right() + 10.0;
            let right = rect.right() - if mark.is_some() { 36.0 } else { 10.0 };
            let galley = crate::bidi::layout(
                ui.painter(),
                label,
                theme::regular(13.5),
                palette.text,
                (right - x).max(0.0),
                1,
                Some(crate::bidi::ELLIPSIS),
            );
            let text_rect = Rect::from_min_max(
                pos2(x, rect.center().y - galley.size().y / 2.0),
                pos2(right, rect.center().y + galley.size().y / 2.0),
            );
            ui.painter().galley(
                crate::bidi::galley_pos(text_rect, &galley),
                galley,
                palette.text,
            );
            if let Some(mark) = mark {
                let mark_rect = Rect::from_center_size(
                    pos2(rect.right() - 20.0, rect.center().y),
                    Vec2::splat(18.0),
                );
                paint_mark(ui, palette, mark, mark_rect);
            }
        });
    }
    response.widget_info(|| match mark {
        // A screen reader hears a checkbox, and "mixed" for a playlist not
        // read far enough to say.
        Some(mark) => {
            let mut info =
                egui::WidgetInfo::labeled(egui::WidgetType::Checkbox, ui.is_enabled(), label);
            info.selected = match mark {
                Mark::Checked => Some(true),
                Mark::Unchecked => Some(false),
                Mark::Unknown => None,
            };
            info
        }
        None => {
            let mut info =
                egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label);
            if highlighted {
                info.selected = Some(true);
            }
            info
        }
    });
    theme::focus_ring(ui, &response);
    crate::autoscroll::row(ui, &response);
    let clicked = response.clicked();
    if clicked && mark.is_none() {
        ui.close();
    }
    (response, clicked)
}

/// A checklist row's mark: a filled check, an empty ring, or a faint ring
/// for a playlist not read far enough to say.
fn paint_mark(ui: &Ui, palette: &Palette, mark: Mark, rect: Rect) {
    let center = rect.center();
    let radius = rect.width() / 2.0 - 1.0;
    match mark {
        Mark::Checked => {
            ui.painter().circle_filled(center, radius, palette.accent);
            Icon::Check
                .image(palette.on_accent, 12.0)
                .paint_at(ui, Rect::from_center_size(center, Vec2::splat(12.0)));
        }
        Mark::Unchecked => {
            ui.painter()
                .circle_stroke(center, radius - 0.75, Stroke::new(1.5, palette.secondary));
        }
        Mark::Unknown => {
            ui.painter()
                .circle_stroke(center, radius - 0.5, Stroke::new(1.0, palette.dim));
        }
    }
}

/// Every destination's cover by its id: a Spotify playlist its own, a
/// mixed one the first of its songs' covers.
fn playlist_covers(app: &App) -> std::collections::HashMap<String, String> {
    let mut covers: std::collections::HashMap<String, String> = app
        .library
        .playlists
        .get()
        .map(|playlists| {
            playlists
                .iter()
                .filter_map(|playlist| {
                    pick_image(&playlist.images, 64).map(|url| (playlist.id.clone(), url.into()))
                })
                .collect()
        })
        .unwrap_or_default();
    covers.extend(app.mixed_playlists.playlists.iter().filter_map(|playlist| {
        super::sidebar::mixed_cover(app, playlist).map(|url| (playlist.uri(), url))
    }));
    covers
}

/// Shared by single-item and selection menus, including the player bar.
/// With `checks`, it is the heart's checklist: each playlist is marked and
/// toggles in place until Done.
pub(crate) fn playlist_picker(
    ui: &mut Ui,
    app: &mut App,
    items: &[PlayableItem],
    query: &mut String,
    checks: Option<&mut PlaylistChecks>,
) -> egui::Response {
    playlist_picker_source(ui, app, items, query, None, checks)
}

pub(super) fn playlist_picker_source(
    ui: &mut Ui,
    app: &mut App,
    items: &[PlayableItem],
    query: &mut String,
    source: Option<&str>,
    mut checks: Option<&mut PlaylistChecks>,
) -> egui::Response {
    let palette = app.palette;
    let locale = app.locale;
    ui.set_min_width(220.0);
    ui.set_max_width(300.0);
    let width = ui.available_width();
    let field_id = ui.make_persistent_id("playlist-filter");
    let highlight_id = ui.make_persistent_id("playlist-highlight");
    let playlists = app.editable_playlists();
    let matching = |query: &str| {
        let needle = query.trim().to_lowercase();
        playlists
            .iter()
            .filter(move |(_, name)| name.to_lowercase().contains(&needle))
            .count()
    };
    // The keyboard's choice among the matches, for the filter it was made
    // under. Typing chooses the first match; Up and Down move the choice
    // and Enter adds to it. The keys are taken before the field sees them.
    // Like the filter itself, the choice lasts while the menu is drawn.
    let frame = ui.ctx().cumulative_frame_nr();
    let (mut highlighted, chosen_for) = ui
        .data(|data| data.get_temp::<(u64, Option<usize>, String)>(highlight_id))
        .filter(|(last_frame, _, _)| frame.saturating_sub(*last_frame) <= 1)
        .map(|(_, highlighted, query)| (highlighted, query))
        .unwrap_or_default();
    let mut moved = false;
    let mut enter = false;
    if ui.memory(|memory| memory.has_focus(field_id)) {
        let count = matching(query);
        let (down, up, pressed) = ui.input_mut(|input| {
            (
                input.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                input.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                highlighted.is_some_and(|index| index < count)
                    && input.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            )
        });
        enter = pressed;
        if count > 0 && down + up > 0 {
            moved = true;
            let last = count - 1;
            let mut index = highlighted.map(|index| index.min(last));
            for _ in 0..down {
                index = Some(index.map_or(0, |index| (index + 1).min(last)));
            }
            for _ in 0..up {
                index = Some(index.map_or(last, |index| index.saturating_sub(1)));
            }
            highlighted = index;
        }
    }
    let field = search_field(
        ui,
        &palette,
        locale,
        field_id,
        query,
        &gettext(locale, "Filter playlists"),
        width,
    );
    if *query != chosen_for {
        highlighted = (!query.trim().is_empty()).then_some(0);
    }
    ui.add_space(4.0);
    if source.is_none()
        && !items
            .iter()
            .any(|item| item.uri().starts_with("soundcloud:track:"))
        && menu_item(
            ui,
            &palette,
            Some(Icon::Plus),
            &gettext(locale, "New playlist"),
        )
    {
        app.actions.push(Action::ShowDialog(Dialog::CreatePlaylist {
            name: String::new(),
            public: false,
            add_uris: items.iter().map(|item| item.uri().to_string()).collect(),
        }));
    }
    if source.is_none()
        && menu_item(
            ui,
            &palette,
            Some(Icon::Plus),
            &gettext(locale, "New mixed playlist"),
        )
    {
        app.actions.push(Action::ShowDialog(Dialog::MixedPlaylist {
            id: None,
            name: String::new(),
            description: String::new(),
            tracks: items
                .iter()
                .filter_map(|item| match item {
                    PlayableItem::Track(track) => Some(track.clone()),
                    _ => None,
                })
                .collect(),
        }));
    }
    menu_separator(ui, &palette);
    let needle = query.trim().to_lowercase();
    // The song's own like comes first, as Liked Songs or SoundCloud Likes.
    if let Some(checks) = checks.as_deref_mut()
        && let Some(liked) = checks.liked
    {
        let (label, cover) = if crate::soundcloud::is_track_uri(&checks.uri) {
            ("SoundCloud Likes", PickerCover::SoundCloudLikes)
        } else {
            ("Liked Songs", PickerCover::Liked)
        };
        let label = gettext(locale, label);
        if label.to_lowercase().contains(&needle) {
            let mark = if liked {
                Mark::Checked
            } else {
                Mark::Unchecked
            };
            let (_, clicked) = ui
                .push_id("liked-row", |ui| {
                    picker_row(
                        ui,
                        &palette,
                        app.backend.art(),
                        cover,
                        &label,
                        false,
                        Some(mark),
                    )
                })
                .inner;
            if clicked {
                checks.toggle_liked();
            }
        }
    }
    let matches: Vec<_> = playlists
        .iter()
        .filter(|(_, name)| name.to_lowercase().contains(&needle))
        .collect();
    highlighted = highlighted.filter(|index| *index < matches.len());
    ui.data_mut(|data| data.insert_temp(highlight_id, (frame, highlighted, query.clone())));
    if enter && let Some((id, name)) = highlighted.and_then(|index| matches.get(index)) {
        if let Some(checks) = checks.as_deref_mut() {
            checks.toggle(id);
        } else {
            app.actions.push(playlist_add_action(
                source,
                Action::AddToPlaylist {
                    playlist_id: id.clone(),
                    playlist_name: name.clone(),
                    items: items.to_vec(),
                },
            ));
            ui.close();
        }
    }
    if matches.is_empty() {
        theme::subtle(
            ui,
            &palette,
            &if needle.is_empty() {
                gettext(locale, "No editable playlists")
            } else {
                gettext(locale, "No matching playlists")
            },
        );
    }
    let covers = playlist_covers(app);
    // The popup lays out within last frame's size, so a list a filter has
    // shrunk would stay that short once the filter is cleared. Asking for
    // the full height lets it grow back; it still shrinks to fit its rows.
    let list_height = 320.0;
    crate::autoscroll::show(
        ui,
        egui::ScrollArea::vertical()
            .id_salt("filtered-playlists")
            .max_height(list_height)
            .min_scrolled_height(list_height),
        egui::Vec2b::new(false, true),
        |ui| {
            for (index, (id, name)) in matches.into_iter().enumerate() {
                ui.push_id(id, |ui| {
                    let chosen = highlighted == Some(index);
                    let mark = checks.as_deref().map(|checks| checks.mark(id));
                    let (row, clicked) = picker_row(
                        ui,
                        &palette,
                        app.backend.art(),
                        PickerCover::Playlist(covers.get(id).map(String::as_str)),
                        name,
                        chosen,
                        mark,
                    );
                    if chosen && moved {
                        row.scroll_to_me(None);
                    }
                    if !clicked {
                        return;
                    }
                    if let Some(checks) = checks.as_deref_mut() {
                        checks.toggle(id);
                    } else {
                        app.actions.push(playlist_add_action(
                            source,
                            Action::AddToPlaylist {
                                playlist_id: id.clone(),
                                playlist_name: name.clone(),
                                items: items.to_vec(),
                            },
                        ));
                    }
                });
            }
        },
    );
    field
}

fn playlist_add_action(source: Option<&str>, action: Action) -> Action {
    match (source, action) {
        (
            Some(uri),
            Action::AddToPlaylist {
                playlist_id,
                playlist_name,
                ..
            },
        ) => Action::AddSoundCloudPlaylist {
            uri: uri.into(),
            playlist_id,
            playlist_name,
        },
        (_, action) => action,
    }
}

pub fn item_menu(
    ui: &mut Ui,
    app: &mut App,
    item: &PlayableItem,
    context: Option<&RowContext>,
    index: Option<usize>,
) {
    item_menu_at(ui, app, item, context, index, None);
}

/// [`item_menu`] for a playlist row at `position`, so removing it removes
/// that copy of a song the list holds more than once.
fn item_menu_at(
    ui: &mut Ui,
    app: &mut App,
    item: &PlayableItem,
    context: Option<&RowContext>,
    index: Option<usize>,
    position: Option<u32>,
) {
    let palette = app.palette;
    let locale = app.locale;
    ui.set_min_width(220.0);
    ui.set_max_width(300.0);
    let uri = item.uri().to_string();
    let label = item.name().to_string();
    if let Ok(post) = crate::friends::NewPost::from_item(item)
        && menu_item_enabled(
            ui,
            &palette,
            Some(Icon::Users),
            "Share with friends",
            app.friends_feed.profile.is_some(),
        )
    {
        app.actions
            .push(Action::Friends(crate::friends::Action::Share(post)));
    }
    // A file on this computer goes up itself, so friends can play it.
    if let Some(path) = app.local_file(&uri).map(std::path::Path::to_path_buf)
        && app.friends_feed.account.is_some()
        && menu_item(
            ui,
            &palette,
            Some(Icon::Users),
            &gettext(locale, "Share this file with the group"),
        )
    {
        app.actions
            .push(Action::Friends(crate::friends::Action::UploadSong(path)));
    }
    if app.download_source(item).is_some() && download_menu_item(ui, app, "Download") {
        app.actions.push(Action::Download(vec![item.clone()]));
    }
    // A local file queues only on this computer's player (#1002).
    let queueable = app.can_queue(&uri);
    if menu_item_enabled(
        ui,
        &palette,
        Some(Icon::SkipForward),
        &gettext(locale, "Play next"),
        app.queue_locally_reorderable() && queueable,
    ) {
        app.actions.push(Action::PlayNext {
            items: vec![item.clone()],
        });
    }
    if menu_item_enabled(
        ui,
        &palette,
        Some(Icon::ListEnd),
        &gettext(locale, "Add to queue"),
        queueable,
    ) {
        app.actions.push(Action::AddToQueue {
            uri: uri.clone(),
            label: label.clone(),
        });
    }
    // Only a song the user queued, and only on this computer's queue: the
    // context's rows play themselves, and no other queue can be rewritten.
    if let (Some(RowContext::Queue), Some(index)) = (context, index)
        && app.can_remove_from_queue(index)
        && menu_item(
            ui,
            &palette,
            Some(Icon::Minus),
            &gettext(locale, "Remove from queue"),
        )
    {
        app.actions.push(Action::RemoveFromQueue {
            rows: vec![(index, uri.clone())],
        });
    }
    if item.is_track() {
        soundcloud_repost_menu(ui, app, &uri);
        if util::uri_kind(&uri) == Some("track")
            || (crate::youtube::is_track_uri(&uri) && app.is_saved(&uri).is_some())
            || (crate::soundcloud::is_track_uri(&uri) && app.can_like_soundcloud())
        {
            let saved = app.is_saved(&uri).unwrap_or(false);
            let (icon, text) = if crate::soundcloud::is_track_uri(&uri) {
                if saved {
                    (
                        Icon::HeartFilled,
                        gettext(locale, "Remove from SoundCloud Likes"),
                    )
                } else {
                    (Icon::Heart, gettext(locale, "Like on SoundCloud"))
                }
            } else if saved {
                (
                    Icon::HeartFilled,
                    gettext(locale, "Remove from Liked Songs"),
                )
            } else {
                (Icon::Heart, gettext(locale, "Save to Liked Songs"))
            };
            if menu_item(ui, &palette, Some(icon), &text) {
                app.actions.push(if crate::soundcloud::is_track_uri(&uri) {
                    Action::ToggleSoundCloudLike(uri.clone())
                } else {
                    Action::ToggleSaved(uri.clone())
                });
            }
        }
        add_to_playlist_menu(ui, app, std::slice::from_ref(item));
    } else if menu_item(
        ui,
        &palette,
        Some(Icon::Bookmark),
        &gettext(locale, "Save episode"),
    ) {
        app.actions.push(Action::ToggleSaved(uri.clone()));
    }
    // Removal names the row's song and position, so it stays available on
    // a sorted or filtered view. Moves are positional, so they stay on the unsorted
    // context only, where screen positions match server positions.
    let editable = match context {
        Some(RowContext::Context {
            editable_playlist: Some((playlist_id, _)),
            ..
        }) => Some((playlist_id, true)),
        Some(RowContext::View {
            editable_playlist: Some((playlist_id, _)),
            ..
        }) => Some((playlist_id, false)),
        _ => None,
    };
    if let Some((playlist_id, can_move)) = editable {
        if can_move && let Some(index) = index {
            if index > 0
                && menu_item(
                    ui,
                    &palette,
                    Some(Icon::ChevronUp),
                    &gettext(locale, "Move up"),
                )
            {
                app.actions.push(Action::MoveInPlaylist {
                    playlist_id: playlist_id.clone(),
                    from: index as u32,
                    to: index as u32 - 1,
                });
            }
            if menu_item(
                ui,
                &palette,
                Some(Icon::ChevronDown),
                &gettext(locale, "Move down"),
            ) {
                app.actions.push(Action::MoveInPlaylist {
                    playlist_id: playlist_id.clone(),
                    from: index as u32,
                    to: index as u32 + 2,
                });
            }
        }
        if menu_item(
            ui,
            &palette,
            Some(Icon::Minus),
            &gettext(locale, "Remove from this playlist"),
        ) {
            app.actions.push(Action::RemoveFromPlaylist {
                playlist_id: playlist_id.clone(),
                uris: vec![uri.clone()],
                positions: position.into_iter().collect(),
            });
        }
    }
    // Spotify's own mixes hide a song for this listener without removing
    // it from anyone's copy (#779).
    let hide_in = match context {
        Some(RowContext::Context { uri, .. }) => Some(uri),
        Some(RowContext::View { context_uri, .. }) => Some(context_uri),
        _ => None,
    }
    .filter(|playlist| util::uri_kind(&uri) == Some("track") && app.can_hide_in(playlist))
    .cloned();
    if let Some(playlist_uri) = hide_in {
        let hidden = app.hidden_in(&playlist_uri, &uri);
        let (icon, text) = if hidden {
            (Icon::Eye, gettext(locale, "Show in this playlist"))
        } else {
            (Icon::EyeOff, gettext(locale, "Hide in this playlist"))
        };
        if menu_item(ui, &palette, Some(icon), &text) {
            app.actions.push(Action::SetHiddenInPlaylist {
                playlist_uri,
                track_uri: uri.clone(),
                hidden: !hidden,
            });
        }
    }
    menu_separator(ui, &palette);
    match item {
        PlayableItem::Track(track) => {
            if util::uri_kind(&uri) == Some("track")
                && menu_item(
                    ui,
                    &palette,
                    Some(Icon::Radio),
                    &gettext(locale, "Go to song radio"),
                )
            {
                app.actions.push(Action::OpenSongRadio {
                    uri: uri.clone(),
                    track: Box::new(track.clone()),
                });
            }
            // Each source's own way on from a song.
            if let Some(id) = crate::soundcloud::track_id(&uri)
                && menu_item(
                    ui,
                    &palette,
                    Some(Icon::Radio),
                    &gettext(locale, "Related tracks"),
                )
            {
                app.actions.push(Action::Open(Page::SoundCloud(
                    crate::soundcloud::related_uri(id),
                )));
            }
            if let Some(id) = crate::youtube::video_id(&uri)
                && menu_item(
                    ui,
                    &palette,
                    Some(Icon::Radio),
                    &gettext(locale, "Start a mix"),
                )
            {
                app.actions.push(Action::Open(Page::SoundCloud(
                    crate::youtube::browse::mix_uri(id),
                )));
            }
            let artists: Vec<&ArtistRef> = track
                .artists
                .iter()
                .filter(|artist| Page::for_artist(artist).is_some())
                .collect();
            if artists.len() == 1 {
                if menu_item(
                    ui,
                    &palette,
                    Some(Icon::User),
                    &if crate::youtube::is_track_uri(&uri) {
                        gettext(locale, "Go to channel")
                    } else if crate::soundcloud::is_track_uri(&uri) {
                        gettext(locale, "Go to profile")
                    } else {
                        gettext(locale, "Go to artist")
                    },
                ) && let Some(page) = Page::for_artist(artists[0])
                {
                    app.actions.push(Action::Open(page));
                }
            } else if artists.len() > 1 {
                let label = gettext(locale, "Go to artist");
                menu_submenu(ui, &palette, Some(Icon::User), &label, |ui| {
                    ui.set_min_width(200.0);
                    for artist in &artists {
                        if menu_item(ui, &palette, Some(Icon::User), &artist.name)
                            && let Some(page) = Page::for_artist(artist)
                        {
                            app.actions.push(Action::Open(page));
                        }
                    }
                });
            }
            if util::uri_kind(&track.uri) == Some("track")
                && let Some(album) = &track.album
                && !album.id.is_empty()
                && menu_item(
                    ui,
                    &palette,
                    Some(Icon::Disc),
                    &gettext(locale, "Go to album"),
                )
            {
                app.actions
                    .push(Action::Open(Page::Album(album.id.clone())));
            }
            if super::row_tools::has_credits(&uri)
                && menu_item(
                    ui,
                    &palette,
                    Some(Icon::Info),
                    &gettext(locale, "Show credits"),
                )
            {
                super::row_tools::open_credits(ui.ctx(), &uri);
            }
        }
        PlayableItem::Episode(episode) => {
            if let Some(show) = &episode.show
                && menu_item(
                    ui,
                    &palette,
                    Some(Icon::Mic),
                    &gettext(locale, "Go to podcast"),
                )
            {
                app.actions.push(Action::Open(Page::Show(show.id.clone())));
            }
        }
    }
    menu_separator(ui, &palette);
    if crate::youtube::is_external(&uri) {
        soundcloud_link_menu(ui, app, util::item_link(item).as_deref());
        return;
    }
    if menu_item(
        ui,
        &palette,
        Some(Icon::Copy),
        &gettext(locale, "Copy link"),
    ) {
        app.actions.push(Action::CopyLink(uri.clone()));
    }
    if menu_item(
        ui,
        &palette,
        Some(Icon::ExternalLink),
        &gettext(locale, "Open in Spotify"),
    ) {
        app.actions.push(Action::OpenInSpotify(uri));
    }
}

/// SoundCloud shares only the permalink returned by its catalogue.
fn soundcloud_link_menu(ui: &mut Ui, app: &mut App, url: Option<&str>) {
    let palette = app.palette;
    let youtube = url.and_then(crate::youtube::parse).is_some();
    for (icon, label, open) in [
        (
            Icon::Copy,
            if youtube {
                std::borrow::Cow::Borrowed("Copy YouTube link")
            } else {
                gettext(app.locale, "Copy SoundCloud link")
            },
            false,
        ),
        (
            Icon::ExternalLink,
            if youtube {
                std::borrow::Cow::Borrowed("Open on YouTube")
            } else {
                gettext(app.locale, "Open on SoundCloud")
            },
            true,
        ),
    ] {
        let response = ui.add_enabled_ui(url.is_some(), |ui| {
            menu_item(ui, &palette, Some(icon), &label)
        });
        response.response.on_disabled_hover_text(gettext(
            app.locale,
            "SoundCloud did not provide a public link",
        ));
        if response.inner
            && let Some(url) = url
        {
            app.actions.push(if open {
                Action::OpenUrl(url.into())
            } else {
                Action::CopyLink(url.into())
            });
        }
    }
}

fn soundcloud_repost_menu(ui: &mut Ui, app: &mut App, uri: &str) {
    if crate::soundcloud::reposts::Target::from_uri(uri).is_none() {
        return;
    }
    let text = if !app.can_like_soundcloud() {
        "Repost (connect a SoundCloud session)"
    } else if app.soundcloud_reposted(uri) {
        "Remove SoundCloud repost"
    } else {
        "Repost on SoundCloud"
    };
    if menu_item_enabled(ui, &app.palette, None, text, app.can_repost_soundcloud(uri)) {
        app.actions
            .push(Action::ToggleSoundCloudRepost(uri.to_owned()));
    }
}

/// Menu for a context (playlist, album, artist, show).
/// Puts a playlist on the group's shelf, for everyone to play or save.
pub(super) fn share_playlist_item(ui: &mut Ui, app: &mut App, uri: &str, name: &str) {
    let palette = app.palette;
    if menu_item_enabled(
        ui,
        &palette,
        Some(Icon::Users),
        &gettext(app.locale, "Share with friends"),
        app.friends_feed.profile.is_some(),
    ) {
        app.actions.push(Action::GroupPlaylist {
            uri: uri.to_owned(),
            name: name.to_owned(),
            purpose: crate::model::GroupPlaylistUse::Share { to: Vec::new() },
        });
    }
}

pub fn context_menu_items(
    ui: &mut Ui,
    app: &mut App,
    uri: &str,
    name: &str,
    owned_playlist: Option<&Playlist>,
) {
    if let Some(id) = uri.strip_prefix(crate::mixed_playlists::PLAYLIST_PREFIX) {
        super::collection::mixed_playlist_menu(app, ui, id);
        return;
    }
    let palette = app.palette;
    let locale = app.locale;
    ui.set_min_width(200.0);
    ui.set_max_width(300.0);
    let kind = if crate::soundcloud::user_id(uri).is_some() {
        "artist"
    } else {
        util::uri_kind(uri).unwrap_or("")
    };
    if uri.starts_with("spotify:playlist:") {
        share_playlist_item(ui, app, uri, name);
    }
    if (crate::soundcloud::playlist_id(uri).is_some()
        || (uri.starts_with("spotify:") && matches!(kind, "album" | "playlist")))
        && download_menu_item(ui, app, "Download all")
    {
        app.actions.push(Action::DownloadAll {
            uri: uri.into(),
            name: name.into(),
        });
    }
    if menu_item(ui, &palette, Some(Icon::Play), &gettext(locale, "Play")) {
        app.actions.push(Action::PlayContext {
            uri: uri.to_string(),
            offset_uri: None,
            offset_index: None,
        });
    }
    if kind != "artist"
        && menu_item(
            ui,
            &palette,
            Some(Icon::Shuffle),
            &gettext(locale, "Shuffle play"),
        )
    {
        app.actions.push(Action::ShufflePlay(uri.to_string()));
    }
    if crate::soundcloud::is_uri(uri) {
        if crate::soundcloud::playlist_id(uri).is_some() {
            soundcloud_playlist_add_menu(ui, app, uri);
            soundcloud_repost_menu(ui, app, uri);
        }
        let url = app.soundcloud_link(uri);
        soundcloud_link_menu(ui, app, url.as_deref());
        return;
    }
    if kind == "album"
        && menu_item(
            ui,
            &palette,
            Some(Icon::ListEnd),
            &gettext(locale, "Add to queue"),
        )
    {
        app.actions.push(Action::AddToQueue {
            uri: uri.to_string(),
            label: name.to_string(),
        });
    }
    let saved = app.is_saved(uri).unwrap_or(false);
    let (icon, text) = match (kind, saved) {
        ("artist", true) => (Icon::CircleX, pgettext(locale, "artist", "Unfollow")),
        ("artist", false) => (Icon::CirclePlus, pgettext(locale, "artist", "Follow")),
        (_, true) => (Icon::CircleX, gettext(locale, "Remove from Your Library")),
        (_, false) => (Icon::CirclePlus, gettext(locale, "Add to Your Library")),
    };
    if owned_playlist.is_none() && menu_item(ui, &palette, Some(icon), &text) {
        app.actions.push(Action::ToggleSaved(uri.to_string()));
    }
    if let Some(playlist) = owned_playlist {
        if menu_item(
            ui,
            &palette,
            Some(Icon::Pencil),
            &gettext(locale, "Edit details"),
        ) {
            app.actions.push(Action::ShowDialog(Dialog::EditPlaylist {
                cover: Default::default(),
                id: playlist.id.clone(),
                name: playlist.name.clone(),
                description: playlist
                    .description
                    .clone()
                    .map(|d| util::strip_html(&d))
                    .unwrap_or_default(),
                public: playlist.public,
            }));
        }
        if menu_item(ui, &palette, Some(Icon::Trash), &gettext(locale, "Delete")) {
            app.actions
                .push(Action::ShowDialog(Dialog::ConfirmDeletePlaylist {
                    id: playlist.id.clone(),
                    name: playlist.name.clone(),
                    owned: true,
                }));
        }
    }
    menu_separator(ui, &palette);
    let radio = match kind {
        "playlist" => Some(gettext(locale, "Go to playlist radio")),
        "album" => Some(gettext(locale, "Go to album radio")),
        "artist" => Some(gettext(locale, "Go to artist radio")),
        _ => None,
    };
    if let Some(label) = radio
        && util::station_uri(uri).is_some()
        && menu_item(ui, &palette, Some(Icon::Radio), &label)
    {
        app.actions.push(Action::Open(Page::Radio(uri.to_string())));
    }
    if menu_item(
        ui,
        &palette,
        Some(Icon::Copy),
        &gettext(locale, "Copy link"),
    ) {
        app.actions.push(Action::CopyLink(uri.to_string()));
    }
    if menu_item(
        ui,
        &palette,
        Some(Icon::ExternalLink),
        &gettext(locale, "Open in Spotify"),
    ) {
        app.actions.push(Action::OpenInSpotify(uri.to_string()));
    }
}

/// Whether a row can start playback through Spotify. Unknown availability
/// remains playable, while local files and missing entries cannot be requested.
pub(crate) fn row_playable(item: &PlayableItem) -> bool {
    !item.uri().is_empty()
        && !item.uri().starts_with("spotify:local:")
        && !matches!(item, PlayableItem::Track(track)
            if track.is_local || track.is_playable == Some(false))
}

/// Describes one row of a track table.
pub struct TrackRow<'a> {
    pub index: usize,
    pub number: Option<usize>,
    pub item: &'a PlayableItem,
    pub context: &'a RowContext,
    pub show_cover: bool,
    pub show_album: bool,
    pub added_at: Option<&'a str>,
    /// Who put the song here, on playlists made together.
    pub added_by: Option<&'a str>,
    pub show_added_by: bool,
    /// Spotify's play count for the song, on album pages and an artist's
    /// popular songs once the counts arrived.
    pub show_plays: bool,
    pub compact: bool,
    /// One line for the name and the artists in a shorter row without the
    /// cover: the compact track list. `compact` stays the queue's narrow row.
    pub thin: bool,
    /// Vertical offset while rows part around the slot a dragged row
    /// would land in; 0.0 everywhere else.
    pub shift: f32,
    /// Whether this row is one of the picked-out ones.
    pub picked: bool,
    /// Every picked-out song in this table, in the order they sit in it, so
    /// the menu can update a destination playlist before Spotify answers.
    /// Empty where a list does not offer picking.
    pub picked_songs: &'a [PlayableItem],
    /// The playlist position of each of `picked_songs`, when the list is a
    /// playlist that knows them; empty otherwise.
    pub picked_positions: &'a [u32],
    /// This row's position in its playlist, whatever the view's order.
    pub position: Option<u32>,
}

/// Draw each credited artist with its service-aware page link.
pub(crate) fn artist_links(
    ui: &mut Ui,
    app: &mut App,
    artists: &[ArtistRef],
    font: egui::FontId,
    color: Color32,
) -> bool {
    let spacing = ui.spacing().item_spacing;
    let mut clicked = false;
    ui.spacing_mut().item_spacing.x = 0.0;
    for (index, artist) in artists.iter().enumerate() {
        if index > 0 {
            theme::text(ui, ", ", font.clone(), color);
        }
        // egui advances the cursor with the spacing of the widget just
        // drawn. The final artist needs the surrounding gap before the
        // next metadata separator, while commas between artists stay snug.
        if index + 1 == artists.len() {
            ui.spacing_mut().item_spacing = spacing;
        }
        if let Some(page) = Page::for_artist(artist) {
            if theme::link(ui, &artist.name, font.clone(), color).clicked() {
                app.actions.push(Action::Open(page));
                clicked = true;
            }
        } else {
            theme::text(ui, &artist.name, font.clone(), color);
        }
    }
    ui.spacing_mut().item_spacing = spacing;
    clicked
}

/// Column widths of the track table, computed from the available width.
struct Columns {
    number: f32,
    cover: f32,
    album: f32,
    added_by: f32,
    added: f32,
    plays: f32,
    tools: f32,
    heart: f32,
    duration: f32,
    more: f32,
}

/// The narrowest a title gets before a row gives up the album column, and
/// then the tools, to keep it readable.
const TITLE_MIN: f32 = 220.0;

/// The narrowest the album column gets before it gives way entirely.
const ALBUM_MIN: f32 = 140.0;

/// The tools' and album's widths in a list `width` wide, in rows and in the
/// header alike. `fixed` is everything else the row always shows and
/// `optional` the date, adder and plays columns. The album narrows first,
/// down to [`ALBUM_MIN`], then gives way, then the tools do; the title never
/// drops below [`TITLE_MIN`] for them.
fn fit_tools(width: f32, fixed: f32, album: f32, optional: f32) -> (f32, f32) {
    let tools = super::row_tools::WIDTH;
    let title = width - fixed - optional - tools;
    if title - album >= TITLE_MIN {
        (tools, album)
    } else if album > 0.0 && title - ALBUM_MIN >= TITLE_MIN {
        (tools, title - TITLE_MIN)
    } else if album > 0.0 && title >= TITLE_MIN {
        (tools, 0.0)
    } else {
        (0.0, album)
    }
}

/// The play count column's width, in rows and in the header alike.
const PLAYS_WIDTH: f32 = 120.0;

/// Whether a list `width` wide has room for play counts.
fn plays_fit(width: f32) -> bool {
    width > 560.0
}

fn columns(width: f32, row: &TrackRow<'_>) -> Columns {
    let extra_wide = width > 920.0;
    let wide = width > 760.0;
    let medium = width > 560.0;
    let mut cols = Columns {
        number: if row.compact { 0.0 } else { 44.0 },
        cover: if row.show_cover {
            if row.compact { 44.0 } else { 52.0 }
        } else {
            0.0
        },
        album: if row.show_album && medium {
            (width * 0.28).clamp(140.0, 360.0)
        } else {
            0.0
        },
        added_by: if row.show_added_by && extra_wide {
            130.0
        } else {
            0.0
        },
        added: if row.added_at.is_some() && wide {
            120.0
        } else {
            0.0
        },
        plays: if row.show_plays && !row.compact && plays_fit(width) {
            PLAYS_WIDTH
        } else {
            0.0
        },
        tools: 0.0,
        heart: if row.compact { 0.0 } else { 36.0 },
        duration: if row.compact { 44.0 } else { 56.0 },
        more: if row.compact { 0.0 } else { 36.0 },
    };
    if !row.compact {
        let fixed =
            8.0 + cols.number + cols.cover + cols.heart + cols.duration + cols.more + 8.0 + 12.0;
        let optional = cols.added + cols.added_by + cols.plays;
        (cols.tools, cols.album) = fit_tools(width, fixed, cols.album, optional);
    }
    cols
}

/// Shakes the title of the song row `row` once: the answer to playing a
/// song that cannot play, instead of a dialog.
fn refuse(ctx: &egui::Context, row: egui::Id) {
    super::kit::motion::begin(ctx, row.with("refused"), super::kit::motion::REFUSE);
}

/// Sweeps one band of light across the song row `row`: the answer to
/// playing it, so the eye lands on the row that started.
fn sweep(ctx: &egui::Context, row: egui::Id) {
    super::kit::motion::begin(ctx, row.with("played"), super::kit::motion::SWEEP);
    ctx.request_repaint();
}

/// The band of light [`sweep`] moves across `rect` at progress `t`: a soft
/// horizontal gradient in `color` that fades as it travels.
fn paint_sweep(painter: &egui::Painter, rect: Rect, t: f32, color: Color32) {
    const BAND: f32 = 240.0;
    let center = rect.left() - BAND / 2.0 + (rect.width() + BAND) * t;
    let peak = color.gamma_multiply(0.12 * (1.0 - t * t));
    let clear = Color32::TRANSPARENT;
    let mut mesh = egui::Mesh::default();
    for (x, tint) in [
        (center - BAND / 2.0, clear),
        (center, peak),
        (center + BAND / 2.0, clear),
    ] {
        mesh.colored_vertex(pos2(x, rect.top()), tint);
        mesh.colored_vertex(pos2(x, rect.bottom()), tint);
    }
    for left in [0, 2] {
        mesh.add_triangle(left, left + 1, left + 2);
        mesh.add_triangle(left + 1, left + 2, left + 3);
    }
    painter
        .with_clip_rect(rect.intersect(painter.clip_rect()))
        .add(mesh);
}

/// Draws one song in a list.
///
/// Returns the selection behavior for a row-body click. The caller supplies
/// the display index because sorting and filtering change row positions.
pub fn track_row(ui: &mut Ui, app: &mut App, row: TrackRow<'_>) -> Option<RowPick> {
    track_row_response(ui, app, row).1
}

/// Also exposes the row body so a collection can navigate between whole songs.
/// How long the pointer rests on a YouTube song before its link is looked up.
/// Long enough that passing over a list asks for nothing.
const WARM_AFTER: f64 = 0.25;

/// Looks up a YouTube song's link once the pointer has settled on it, which takes
/// about two seconds off a press that follows. Only one song is ever waiting.
pub(crate) fn warm_on_hover(app: &mut App, ctx: &egui::Context, hovered: bool, uri: &str) {
    if !hovered || !crate::youtube::is_track_uri(uri) {
        return;
    }
    let now = ctx.input(|input| input.time);
    let key = egui::Id::new("warm-youtube-row");
    let song = egui::Id::new(uri);
    let (settled_on, since, asked) = ctx.data_mut(|data| {
        let state = data.get_temp_mut_or_insert_with(key, || (song, now, false));
        if state.0 != song {
            *state = (song, now, false);
        }
        *state
    });
    debug_assert_eq!(settled_on, song);
    if asked {
        return;
    }
    if now - since < WARM_AFTER {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(WARM_AFTER));
        return;
    }
    ctx.data_mut(|data| data.insert_temp(key, (song, since, true)));
    app.actions.push(Action::WarmYouTube(uri.to_owned()));
}

pub(crate) fn track_row_response(
    ui: &mut Ui,
    app: &mut App,
    row: TrackRow<'_>,
) -> (egui::Response, Option<RowPick>) {
    let uri = row.item.uri().to_owned();
    // Virtual lists reuse the visible slots as they scroll. Keep focus and
    // accessibility actions attached to the song and its occurrence instead.
    // Now playing and Next up can both contain the same song at index zero.
    // Their actions have different meanings, so they must not share an ID.
    let id = ui.unique_id().with((
        "track-row",
        std::mem::discriminant(row.context),
        row.item.uri(),
        // Playback can omit unavailable rows; the displayed occurrence keeps
        // a distinct identity even when playback positions are compacted.
        row.number
            .map(|number| number.saturating_sub(1))
            .unwrap_or(row.index),
    ));
    // A row outside a list (search results, an artist's top songs) enters by
    // itself, on the same wave as the rows of a list.
    let t = if super::rows_enter(ui.ctx()) && !in_row_list(ui.ctx()) {
        super::entering(
            ui.ctx(),
            entrance_delay(ui.next_widget_position().y, ui.clip_rect()),
        )
    } else {
        1.0
    };
    let layer = ui.layer_id();
    let start = super::kit::motion::mark(ui.ctx(), layer);
    let shown = ui.scope_builder(UiBuilder::new().id(id), |ui| {
        if t < 1.0 {
            ui.multiply_opacity(t);
        }
        track_row_contents(ui, app, row)
    });
    if t < 1.0 {
        super::kit::motion::shift_since(ui.ctx(), layer, start, vec2(0.0, (1.0 - t) * 8.0));
    }
    warm_on_hover(app, ui.ctx(), shown.inner.0.hovered(), &uri);
    shown.inner
}

fn track_row_contents(
    ui: &mut Ui,
    app: &mut App,
    row: TrackRow<'_>,
) -> (egui::Response, Option<RowPick>) {
    let palette = app.palette;
    let row_height = if row.thin {
        theme::THIN_ROW_HEIGHT
    } else if row.compact {
        theme::COMPACT_ROW_HEIGHT
    } else {
        theme::ROW_HEIGHT
    };
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, row_height), Sense::click_and_drag());
    let rect = rect.translate(vec2(0.0, row.shift));
    let unavailable = !app.row_playable(row.item);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            ui.is_enabled() && !unavailable,
            row.picked,
            gettext(
                app.locale,
                // Translators: {title} is a song or episode name, {subtitle} its artists or podcast.
                "Play {title}, {subtitle}",
            )
            .replace("{title}", row.item.name())
            .replace("{subtitle}", &row.item.subtitle()),
        )
    });
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if !ui.is_rect_visible(rect) && !response.has_focus() && !response.clicked() {
        return (response, None);
    }
    // Start a sidebar drag only after egui's drag threshold.
    if ui.is_enabled()
        && row.item.is_track()
        && response.drag_started_by(egui::PointerButton::Primary)
    {
        let items = dragged_items(row.item, row.picked, row.picked_songs);
        let source_playlist = match row.context {
            RowContext::Context {
                editable_playlist: Some((id, _)),
                ..
            }
            | RowContext::View {
                editable_playlist: Some((id, _)),
                ..
            } => Some(id.clone()),
            _ => None,
        };
        // Keep the source index for moves within an editable playlist, or
        // within the manually queued section while it can be rewritten.
        let from = (items.len() == 1)
            .then(|| match row.context {
                RowContext::Context {
                    editable_playlist: Some((id, _)),
                    ..
                } => Some((id.clone(), row.position.unwrap_or(row.index as u32))),
                RowContext::View {
                    editable_playlist: Some((id, _)),
                    ..
                } if id.starts_with("spotifast:") => {
                    row.position.map(|position| (id.clone(), position))
                }
                RowContext::Queue
                    if row.index < app.queued_rows_len() && app.queue_locally_reorderable() =>
                {
                    Some(("queue".to_string(), row.index as u32))
                }
                _ => None,
            })
            .flatten();
        let preview = items.first().unwrap_or(row.item);
        egui::DragAndDrop::set_payload(
            ui.ctx(),
            DragTrack {
                title: preview.name().to_string(),
                image: app.item_image(preview, 64),
                items,
                from,
                source_playlist,
            },
        );
    }
    // A queue row is a position, not the song itself: the same song can
    // sit in the queue while it plays (a repeat wrapping around, a song
    // queued twice), and only the Now playing row is the playing one.
    // A song started from one of its copies in this list marks that copy
    // alone: the others are other places in the list.
    let played_copy = app.row_is_played_copy(row.context, row.index, row.item.uri());
    let is_current = !matches!(row.context, RowContext::Queue)
        && played_copy
        && app
            .current_track_uri()
            .is_some_and(|uri| uri == row.item.uri());
    let pending = played_copy && app.play_pending(row.item.uri());
    let playing = is_current && app.believed_playing();
    if is_current {
        claim_playing_row(ui.ctx(), rect);
    }
    let hovered = ui.is_enabled() && (super::pointer_over(ui, rect) || response.has_focus());
    let picked_in = super::kit::motion::toward(
        ui.ctx(),
        response.id.with("picked"),
        row.picked,
        super::kit::motion::FEEDBACK,
    );
    if row.picked || picked_in > 0.0 {
        // Keep the existing translucent selection, using a neutral palette
        // color so selecting a song does not mark it as playing. It opens from
        // the middle of the row and closes back to it.
        let side = (1.0 - picked_in) * rect.width() * 0.12;
        ui.painter().rect_filled(
            rect.shrink2(vec2(side, 0.0)),
            CornerRadius::same(6),
            palette
                .secondary
                .gamma_multiply(if hovered { 0.30 } else { 0.20 } * picked_in),
        );
    }
    if !row.picked {
        // The hover fill eases in and out, so moving down a list reads as
        // one light passing over the rows.
        let light = palette
            .surface_hover
            .gamma_multiply(if palette.dark { 0.7 } else { 1.0 });
        let lit = super::kit::motion::toward(
            ui.ctx(),
            response.id.with("hover"),
            hovered,
            super::kit::motion::FEEDBACK,
        );
        if !(hovered && claim_row_glide(ui.ctx(), rect, light))
            && lit > 0.0
            && !in_row_list(ui.ctx())
        {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), light.gamma_multiply(lit));
        }
    }
    super::kit::motion::ripple(ui, &response, rect, palette.text);
    if let Some(t) = super::kit::motion::running(ui.ctx(), response.id.with("played")) {
        paint_sweep(ui.painter(), rect, t, palette.text);
    }
    // The row highlight also shows keyboard focus. Do not add an outline
    // when a mouse click gives the row focus for arrow-key navigation.
    let cols = columns(width, &row);
    let painter = ui.painter().clone();
    let mut x = rect.left() + 8.0;

    // Number / play.
    if cols.number > 0.0 {
        let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(cols.number, row_height));
        if pending {
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(cell)
                    .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
            );
            theme::spinner(&mut child, 16.0, palette.accent);
        } else if hovered && !unavailable {
            let icon = if playing {
                Icon::PauseFilled
            } else {
                Icon::PlayFilled
            };
            theme::paint_icon(ui, icon, cell, 14.0, palette.text);
        } else if playing {
            super::kit::motion::equalizer(
                ui,
                Rect::from_center_size(cell.center(), Vec2::splat(16.0)),
                palette.accent,
            );
        } else {
            let color = if is_current {
                palette.accent
            } else {
                palette.secondary
            };
            let label = row.number.unwrap_or(row.index + 1).to_string();
            painter.text(
                cell.center(),
                egui::Align2::CENTER_CENTER,
                label,
                theme::regular(14.0),
                color,
            );
        }
        x += cols.number;
    }
    // Cover.
    if cols.cover > 0.0 {
        let size = if row.compact { 36.0 } else { 40.0 };
        let cover_rect = Rect::from_center_size(
            pos2(x + size / 2.0 + 2.0, rect.center().y),
            Vec2::splat(size),
        );
        // The cover steps forward under the pointer, and pops when the song starts.
        let step = super::kit::motion::spring(
            ui.ctx(),
            response.id.with("cover-step"),
            if hovered { 1.5 } else { 0.0 },
            super::kit::motion::LIVELY,
        );
        let popped = super::kit::motion::running(ui.ctx(), response.id.with("played"))
            .map_or(0.0, |t| (super::kit::motion::pop(t) - 1.0) * 14.0);
        paint_cover(
            ui,
            &palette,
            app.item_image(row.item, app.art_px(size)).as_deref(),
            cover_rect.expand(step + popped),
            4.0,
            if row.item.is_track() {
                Icon::Music
            } else {
                Icon::Mic
            },
            Some(app.backend.art()),
        );
        // Without a number column the cover carries the play control:
        // hover shows it, a click uses it, and what plays shows there.
        if cols.number == 0.0 {
            let scrim = |alpha: u8| {
                painter.rect_filled(
                    cover_rect,
                    CornerRadius::same(4),
                    Color32::from_black_alpha(alpha),
                );
            };
            if pending {
                scrim(140);
                let mut child = ui.new_child(
                    UiBuilder::new()
                        .max_rect(cover_rect)
                        .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
                );
                theme::spinner(&mut child, 16.0, Color32::WHITE);
            } else if hovered && !unavailable {
                scrim(140);
                let icon = if playing {
                    Icon::PauseFilled
                } else {
                    Icon::PlayFilled
                };
                theme::paint_icon(ui, icon, cover_rect, 16.0, Color32::WHITE);
            } else if playing {
                scrim(110);
                super::kit::motion::equalizer(
                    ui,
                    Rect::from_center_size(cover_rect.center(), Vec2::splat(18.0)),
                    palette.accent,
                );
            }
        }
        x += cols.cover;
    }
    let right_fixed = cols.tools + cols.heart + cols.duration + cols.more + 8.0;
    let text_right =
        rect.right() - right_fixed - cols.plays - cols.added - cols.added_by - cols.album;
    // A song that cannot play shakes its title when asked to.
    let refused = super::kit::motion::running(ui.ctx(), response.id.with("refused"))
        .map_or(0.0, super::kit::motion::refuse);
    let title_rect = Rect::from_min_max(
        pos2(x, rect.top()),
        pos2((text_right - 12.0).max(x), rect.bottom()),
    )
    .translate(vec2(refused, 0.0));

    // Title and artists. The title carries its source's colour; the playing
    // row is marked by its cover, not by a different title colour.
    let title_color = if unavailable {
        palette.dim
    } else {
        crate::ui::kit::Source::of(row.item.uri()).color(&palette)
    };
    let subtitle_color = if hovered {
        palette.text
    } else {
        palette.secondary
    };
    if row.thin {
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(title_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        child.set_clip_rect(title_rect.intersect(ui.clip_rect()));
        child.spacing_mut().item_spacing = vec2(6.0, 0.0);
        if let PlayableItem::Track(track) = row.item {
            track_source_badges(&mut child, &palette, app.locale, track);
        }
        theme::text(
            &mut child,
            row.item.name(),
            theme::medium(14.0),
            title_color,
        );
        match row.item {
            PlayableItem::Track(track) => {
                if track.explicit {
                    explicit_badge(&mut child, &palette);
                }
                theme::text(
                    &mut child,
                    "•",
                    theme::regular(12.0),
                    palette.secondary.gamma_multiply(0.6),
                );
                // A beat's second line says who it's for, or how it sounds.
                if let Some(beat) = crate::beats::for_line(track) {
                    theme::text(&mut child, &beat, theme::regular(13.0), subtitle_color);
                    theme::text(
                        &mut child,
                        "•",
                        theme::regular(12.0),
                        palette.secondary.gamma_multiply(0.6),
                    );
                }
                artist_links(
                    &mut child,
                    app,
                    &track.artists,
                    theme::regular(13.0),
                    subtitle_color,
                );
                if let Some(added) = row.added_at.filter(|a| !a.starts_with("1970-01-01"))
                    && cols.added == 0.0
                {
                    let now = jiff::Timestamp::now();
                    let label = util::format_relative_date(app.locale, added, now);
                    theme::text(
                        &mut child,
                        "•",
                        theme::regular(12.0),
                        palette.secondary.gamma_multiply(0.6),
                    );
                    theme::text(&mut child, &label, theme::regular(12.0), palette.secondary);
                    if let Some(wait) = util::relative_date_refresh(added, now) {
                        theme::repaint_after(ui.ctx(), wait);
                    }
                }
            }
            PlayableItem::Episode(episode) => {
                let subtitle = episode
                    .show
                    .as_ref()
                    .map(|show| show.name.clone())
                    .unwrap_or_default();
                if !subtitle.is_empty() {
                    theme::text(
                        &mut child,
                        "•",
                        theme::regular(12.0),
                        palette.secondary.gamma_multiply(0.6),
                    );
                    let show_id = episode.show.as_ref().map(|show| show.id.clone());
                    let response =
                        theme::link(&mut child, subtitle, theme::regular(13.0), subtitle_color);
                    if response.clicked()
                        && let Some(id) = show_id
                    {
                        app.actions.push(Action::Open(Page::Show(id)));
                    }
                }
                if let Some(added) = row.added_at.filter(|a| !a.starts_with("1970-01-01"))
                    && cols.added == 0.0
                {
                    theme::text(
                        &mut child,
                        "•",
                        theme::regular(12.0),
                        palette.secondary.gamma_multiply(0.6),
                    );
                    let now = jiff::Timestamp::now();
                    let label = util::format_relative_date(app.locale, added, now);
                    theme::text(&mut child, &label, theme::regular(12.0), palette.secondary);
                    if let Some(wait) = util::relative_date_refresh(added, now) {
                        theme::repaint_after(ui.ctx(), wait);
                    }
                }
            }
        }
    } else {
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(title_rect)
                .layout(Layout::top_down(Align::LEFT)),
        );
        child.set_clip_rect(title_rect.intersect(ui.clip_rect()));
        child.spacing_mut().item_spacing = vec2(6.0, 1.0);
        child.spacing_mut().interact_size.y = 16.0;
        let vertical_pad = ((row_height - 37.0) / 2.0).max(4.0);
        child.add_space(vertical_pad);
        child.horizontal(|ui| {
            ui.set_max_width(title_rect.width());
            theme::text(ui, row.item.name(), theme::medium(14.5), title_color);
        });
        child.horizontal(|ui| {
            ui.set_max_width(title_rect.width());
            match row.item {
                PlayableItem::Track(track) => {
                    track_source_badges(ui, &palette, app.locale, track);
                    if track.explicit {
                        explicit_badge(ui, &palette);
                    }
                    // A beat's second line says who it's for, or how it sounds.
                    if let Some(beat) = crate::beats::for_line(track) {
                        theme::text(ui, &beat, theme::regular(12.5), subtitle_color);
                    }
                    artist_links(
                        ui,
                        app,
                        &track.artists,
                        theme::regular(12.5),
                        subtitle_color,
                    );
                    if let Some(added) = row.added_at.filter(|a| !a.starts_with("1970-01-01"))
                        && cols.added == 0.0
                    {
                        theme::text(
                            ui,
                            "•",
                            theme::regular(12.0),
                            palette.secondary.gamma_multiply(0.6),
                        );
                        let now = jiff::Timestamp::now();
                        let label = util::format_relative_date(app.locale, added, now);
                        theme::text(ui, &label, theme::regular(12.0), palette.secondary);
                        if let Some(wait) = util::relative_date_refresh(added, now) {
                            theme::repaint_after(ui.ctx(), wait);
                        }
                    }
                }
                PlayableItem::Episode(episode) => {
                    let subtitle = episode
                        .show
                        .as_ref()
                        .map(|show| show.name.clone())
                        .unwrap_or_default();
                    let show_id = episode.show.as_ref().map(|show| show.id.clone());
                    let response = theme::link(ui, subtitle, theme::regular(12.5), subtitle_color);
                    if response.clicked()
                        && let Some(id) = show_id
                    {
                        app.actions.push(Action::Open(Page::Show(id)));
                    }
                    if let Some(added) = row.added_at.filter(|a| !a.starts_with("1970-01-01"))
                        && cols.added == 0.0
                    {
                        theme::text(
                            ui,
                            "•",
                            theme::regular(12.0),
                            palette.secondary.gamma_multiply(0.6),
                        );
                        let now = jiff::Timestamp::now();
                        let label = util::format_relative_date(app.locale, added, now);
                        theme::text(ui, &label, theme::regular(12.0), palette.secondary);
                        if let Some(wait) = util::relative_date_refresh(added, now) {
                            theme::repaint_after(ui.ctx(), wait);
                        }
                    }
                }
            }
        });
    }
    x = text_right;

    // Album.
    if cols.album > 0.0 {
        if let PlayableItem::Track(track) = row.item
            && let Some(album) = &track.album
        {
            let album_rect = Rect::from_min_max(
                pos2(x, rect.top()),
                pos2(x + cols.album - 12.0, rect.bottom()),
            );
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(album_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            child.set_clip_rect(album_rect.intersect(ui.clip_rect()));
            let supported = !crate::youtube::is_external(&track.uri);
            let response = child
                .add_enabled_ui(supported, |ui| {
                    theme::link(ui, album.name.clone(), theme::regular(13.0), subtitle_color)
                })
                .inner
                .on_disabled_hover_text(gettext(
                    app.locale,
                    "Spotify album pages are unavailable for external tracks",
                ));
            if response.clicked()
                && !album.id.is_empty()
                && util::uri_kind(&track.uri) == Some("track")
            {
                app.actions
                    .push(Action::Open(Page::Album(album.id.clone())));
            }
        }
        x += cols.album;
    }
    // Added by.
    if cols.added_by > 0.0 {
        if let Some(adder) = row.added_by {
            let cell = Rect::from_min_max(
                pos2(x, rect.top()),
                pos2(x + cols.added_by - 12.0, rect.bottom()),
            );
            let clipped = painter.with_clip_rect(cell.intersect(ui.clip_rect()));
            crate::bidi::paint_line(
                &clipped,
                cell.left(),
                cell.right(),
                cell.center().y,
                adder,
                theme::regular(13.0),
                palette.secondary,
            );
        }
        x += cols.added_by;
    }
    // Date added.
    if cols.added > 0.0 {
        // Spotify stamps the epoch on dates it never recorded; an empty
        // cell is truer than January 1970.
        if let Some(added) = row
            .added_at
            .filter(|added| !added.starts_with("1970-01-01"))
        {
            let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(cols.added, row_height));
            let now = jiff::Timestamp::now();
            let label = util::format_relative_date(app.locale, added, now);
            painter.text(
                pos2(cell.left(), cell.center().y),
                egui::Align2::LEFT_CENTER,
                &label,
                theme::regular(13.0),
                palette.secondary,
            );
            // Relative labels cross a boundary while the table is idle, so
            // wake the app exactly when this one does.
            if let Some(wait) = util::relative_date_refresh(added, now) {
                theme::repaint_after(ui.ctx(), wait);
            }
        }
        x += cols.added;
    }
    // Plays.
    if cols.plays > 0.0 {
        // Spotify's counts are looked up apart; the other sources' come with the song.
        let plays = app
            .play_counts
            .get(row.item.uri())
            .copied()
            .or(match row.item {
                PlayableItem::Track(track) => track.play_count,
                _ => None,
            });
        if let Some(plays) = plays {
            let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(cols.plays, row_height));
            painter.text(
                pos2(cell.left(), cell.center().y),
                egui::Align2::LEFT_CENTER,
                util::format_count(plays),
                theme::regular(13.0),
                palette.secondary,
            );
        }
        x += cols.plays;
    }

    // Tools: Download, BPM/key, Credits, Add to the last-used playlist.
    if cols.tools > 0.0 {
        let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(cols.tools, row_height));
        let shown = hovered
            || is_current
            || egui::Popup::is_id_open(ui.ctx(), ui.id().with(("row-menu", row.index)));
        super::row_tools::show(ui, app, row.item, cell, shown, unavailable);
        x += cols.tools;
    }

    // Heart.
    if cols.heart > 0.0 {
        let saved = app.is_saved(row.item.uri());
        let heart_rect = Rect::from_min_size(pos2(x, rect.top()), vec2(cols.heart, row_height));
        if row.item.is_track()
            && (util::uri_kind(row.item.uri()) == Some("track")
                || (crate::youtube::is_track_uri(row.item.uri()) && saved.is_some())
                || (crate::soundcloud::is_track_uri(row.item.uri()) && app.can_like_soundcloud()))
        {
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(heart_rect)
                    .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
            );
            if !hovered
                && saved != Some(true)
                && !child.memory(|memory| memory.has_focus(child.next_auto_id()))
            {
                child.set_opacity(0.0);
            }
            if crate::soundcloud::track_id(row.item.uri())
                .is_some_and(|id| app.soundcloud_library.pending.contains_key(&id))
            {
                child.disable();
            }
            // A liked heart stays green under the pointer.
            let (icon, color, hover) = if saved == Some(true) {
                (Icon::HeartFilled, palette.accent, palette.accent_hover)
            } else {
                (Icon::Heart, palette.secondary, palette.text)
            };
            let tooltip = if crate::soundcloud::is_track_uri(row.item.uri()) {
                if saved == Some(true) {
                    gettext(app.locale, "Remove from SoundCloud Likes")
                } else {
                    gettext(app.locale, "Like on SoundCloud")
                }
            } else if saved == Some(true) {
                gettext(app.locale, "Remove from Liked Songs")
            } else {
                gettext(app.locale, "Save to Liked Songs")
            };
            // A heart pops when it is given, not when a liked song scrolls in.
            let given = saved == Some(true);
            let pop = child.ctx().animate_bool_with_time(
                egui::Id::new(("row-heart-pop", row.item.uri())),
                given,
                crate::motion::seconds(child.ctx(), super::kit::motion::POP),
            );
            let size = if given {
                16.0 * super::kit::motion::pop(pop)
            } else {
                16.0
            };
            let heart = theme::icon_button(&mut child, icon, size, color, hover, &tooltip);
            if given {
                super::kit::motion::burst(child.painter(), heart.rect.center(), pop, color);
            }
            if heart.clicked() {
                app.actions
                    .push(if crate::soundcloud::is_track_uri(row.item.uri()) {
                        Action::ToggleSoundCloudLike(row.item.uri().to_owned())
                    } else {
                        Action::ToggleSaved(row.item.uri().to_owned())
                    });
            }
        }
        x += cols.heart;
    }

    // Duration.
    let duration_rect = Rect::from_min_size(pos2(x, rect.top()), vec2(cols.duration, row_height));
    painter.text(
        pos2(duration_rect.right() - 6.0, duration_rect.center().y),
        egui::Align2::RIGHT_CENTER,
        util::format_duration_ms(row.item.duration_ms()),
        theme::regular(13.0),
        palette.secondary,
    );
    x += cols.duration;

    // More.
    // The row's menu stays alive while it is open: when the button existed
    // only on a hovered row, the pointer's trip to the menu could leave
    // the row and close it before anything was clicked.
    let menu_id = ui.id().with(("row-menu", row.index));
    if cols.more > 0.0 {
        let more_rect = Rect::from_min_size(pos2(x, rect.top()), vec2(cols.more, row_height));
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(more_rect)
                .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
        );
        if !hovered
            && !egui::Popup::is_id_open(ui.ctx(), menu_id)
            && !child.memory(|memory| memory.has_focus(child.next_auto_id()))
        {
            child.set_opacity(0.0);
        }
        let more = theme::icon_button(
            &mut child,
            Icon::Ellipsis,
            18.0,
            palette.secondary,
            palette.text,
            &gettext(app.locale, "More"),
        );
        egui::Popup::menu(&more)
            .id(menu_id)
            .frame(menu_frame(&palette))
            .show(|ui| {
                item_menu_at(
                    ui,
                    app,
                    row.item,
                    Some(row.context),
                    Some(row.index),
                    row.position,
                )
            });
    }

    // Row interactions.
    let mut pick = None;
    let accessible_click = response.clicked() && response.interact_pointer_pos().is_none();
    if ui.is_enabled() && (response.double_clicked() || accessible_click) && !unavailable {
        app.actions.push(Action::PlayFromRow {
            context: row.context.clone(),
            uri: row.item.uri().to_string(),
            index: row.index as u32,
        });
        sweep(ui.ctx(), response.id);
    } else if ui.is_enabled() && response.double_clicked() {
        refuse(ui.ctx(), response.id);
    } else if ui.is_enabled() && response.clicked() {
        // The cell that holds the play control: the number column when
        // there is one, the cover when there is not.
        let control = if cols.number > 0.0 {
            Some(vec2(cols.number, row_height))
        } else if cols.cover > 0.0 {
            Some(vec2(cols.cover, row_height))
        } else {
            None
        };
        let on_control = control.is_some_and(|size| {
            let control_rect = Rect::from_min_size(pos2(rect.left() + 8.0, rect.top()), size);
            response
                .interact_pointer_pos()
                .is_some_and(|pos| control_rect.contains(pos))
        });
        if on_control && !unavailable {
            if is_current {
                app.actions.push(Action::TogglePlay);
            } else {
                app.actions.push(Action::PlayFromRow {
                    context: row.context.clone(),
                    uri: row.item.uri().to_string(),
                    index: row.index as u32,
                });
                sweep(ui.ctx(), response.id);
            }
        } else if on_control {
            refuse(ui.ctx(), response.id);
        } else {
            // The body of the row, which plays nothing on a single click.
            response.request_focus();
            let modifiers = ui.input(|input| input.modifiers);
            pick = Some(if modifiers.shift {
                RowPick::Range
            } else if modifiers.command {
                RowPick::Toggle
            } else {
                RowPick::Only
            });
        }
    }
    egui::Popup::context_menu(&response)
        .frame(menu_frame(&palette))
        .show(|ui| {
            // Right-clicking one of several picked rows acts on all of
            // them; on anything else it is the ordinary single-song menu,
            // including a picked row that is the only one picked.
            if row.picked && row.picked_songs.len() > 1 {
                // Every picked row shares this table's context, so one
                // editable playlist covers the whole selection, including
                // a sorted or filtered view where removal stays URI-based.
                let editable = match row.context {
                    RowContext::Context {
                        editable_playlist: Some(playlist),
                        ..
                    }
                    | RowContext::View {
                        editable_playlist: Some(playlist),
                        ..
                    } => Some(playlist),
                    _ => None,
                };
                picked_menu(ui, app, row.picked_songs, row.picked_positions, editable);
            } else {
                item_menu_at(
                    ui,
                    app,
                    row.item,
                    Some(row.context),
                    Some(row.index),
                    row.position,
                );
            }
        });
    crate::autoscroll::row(ui, &response);
    (response, pick)
}

/// Scroll the enclosing list while a held drag approaches its visible edges.
/// Call only from a list that accepts the current payload.
pub(crate) fn scroll_during_drag(ui: &Ui) {
    let viewport = ui.clip_rect();
    let Some(pos) = ui.ctx().pointer_hover_pos() else {
        return;
    };
    if !ui.is_enabled()
        || !ui.rect_contains_pointer(viewport)
        || !ui.input(|input| input.focused && input.pointer.primary_down())
    {
        return;
    }
    // A list runs on behind the player, so its usable edge is where the player starts.
    let bottom = viewport
        .bottom()
        .min(ui.ctx().content_rect().bottom() - crate::theme::PLAYER_BAR_HEIGHT);
    let edge = 48.0_f32.min((bottom - viewport.top()) / 2.0);
    if edge <= 0.0 {
        return;
    }
    let strength = if pos.y < viewport.top() + edge {
        (viewport.top() + edge - pos.y) / edge
    } else if pos.y > bottom - edge {
        -((pos.y - bottom + edge) / edge).min(1.0)
    } else {
        return;
    };
    // Logical pixels per second, independent of display scale and frame rate.
    // No animation tail: moving away from the edge or dropping stops at once.
    let delta = strength * 900.0 * ui.input(|input| input.stable_dt.min(0.05));
    ui.scroll_with_delta_animation(vec2(0.0, delta), egui::style::ScrollAnimation::none());
    ui.ctx().request_repaint();
}

fn dragged_items(
    item: &PlayableItem,
    picked: bool,
    picked_songs: &[PlayableItem],
) -> Vec<PlayableItem> {
    if picked && !picked_songs.is_empty() {
        picked_songs.to_vec()
    } else {
        vec![item.clone()]
    }
}

fn drag_label(locale: Locale, track: &DragTrack) -> String {
    match track.items.as_slice() {
        [] => track.title.clone(),
        [item] => item.name().to_string(),
        [first, rest @ ..] => ngettext(
            locale,
            // Translators: The label beside the pointer while songs are dragged. {name} is the first song's name and {count} how many more songs are dragged with it.
            "{name} + {count} more",
            "{name} + {count} more",
            rest.len() as u32,
        )
        .replace("{name}", first.name())
        .replace("{count}", &rest.len().to_string()),
    }
}

/// The chip that rides the pointer while a song is being dragged.
pub fn drag_ghost(ctx: &egui::Context, palette: &Palette, locale: Locale) {
    // A song and a sidebar row ride the pointer the same way.
    let chip = egui::DragAndDrop::payload::<DragTrack>(ctx)
        .map(|track| (drag_label(locale, &track), track.image.clone()))
        .or_else(|| {
            egui::DragAndDrop::payload::<DragEntry>(ctx)
                .map(|entry| (entry.title.clone(), entry.image.clone()))
        });
    let Some((title, image)) = chip else {
        return;
    };
    // The payload lives through the release frame; the chip should not.
    if !ctx.input(|input| input.pointer.any_down()) {
        return;
    }
    let Some(pos) = ctx.pointer_latest_pos() else {
        return;
    };
    // Picked up, the chip comes up out of the row and trails the pointer a little.
    use super::kit::motion;
    let id = egui::Id::new("drag-ghost-motion");
    let lifted = motion::opening(ctx, id, motion::POPOVER);
    if lifted < 0.02 {
        motion::spring_jump(ctx, id.with("x"), pos.x);
        motion::spring_jump(ctx, id.with("y"), pos.y + 10.0);
    }
    let trail = pos2(
        motion::spring(ctx, id.with("x"), pos.x, motion::FOLLOW),
        motion::spring(ctx, id.with("y"), pos.y, motion::FOLLOW),
    );
    egui::Area::new(egui::Id::new("drag-ghost"))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .fixed_pos(trail + vec2(16.0, 6.0))
        .show(ctx, |ui| {
            ui.set_opacity(0.9 * lifted.max(0.02));
            egui::Frame::new()
                .fill(palette.overlay)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(theme::RADIUS))
                .inner_margin(egui::Margin::symmetric(10, 6))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 4],
                    blur: 16,
                    spread: 0,
                    color: palette.shadow,
                })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_max_width(280.0);
                        ui.spacing_mut().item_spacing.x = 8.0;
                        cover(ui, palette, image.as_deref(), 24.0, 4.0, Icon::Music);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&title)
                                    .font(theme::medium(13.0))
                                    .color(palette.text),
                            )
                            .truncate()
                            .selectable(false),
                        );
                    });
                });
        });
}

pub fn explicit_badge(ui: &mut Ui, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(15.0, 15.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(2), palette.secondary);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "E",
        theme::bold(9.5),
        palette.window,
    );
}

/// A label in Title Case in sentence case, keeping acronyms: "Collaborative
/// Playlist" reads "Collaborative playlist", "EP" stays "EP".
pub fn kind_case(text: &str) -> String {
    text.split(' ')
        .enumerate()
        .map(|(index, word)| {
            let acronym = word.chars().count() > 1 && word.chars().all(|c| !c.is_lowercase());
            if index == 0 || acronym {
                word.to_owned()
            } else {
                word.to_lowercase()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A heading written in capitals, in sentence case: "ADDED BY" reads
/// "Added by". Column headings stay quiet labels, not shouted ones.
pub fn sentence_case(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut chars = lower.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The header row above a track table.
/// The column headings above a track table. Answers with the heading that
/// was clicked, so the table can sort by it.
// The column switches and the language are independent inputs of one
// drawing call; a struct would exist only to carry them here.
/// The sort arrow's wing and tip, as offsets from its middle. Reversing the order
/// turns it over, through flat, instead of swapping it.
fn sort_arrow(ctx: &egui::Context, ascending: bool) -> (f32, f32) {
    let turn = super::kit::motion::spring(
        ctx,
        egui::Id::new("table-sort-arrow"),
        if ascending { 1.0 } else { -1.0 },
        super::kit::motion::LIVELY,
    );
    (2.8 * turn, -3.2 * turn)
}

#[expect(clippy::fn_params_excessive_bools, clippy::too_many_arguments)]
pub fn table_header(
    ui: &mut Ui,
    palette: &Palette,
    locale: Locale,
    show_album: bool,
    show_added: bool,
    show_added_by: bool,
    show_plays: bool,
    show_cover: bool,
    sort: Option<crate::model::TableSort>,
) -> Option<crate::model::SortColumn> {
    use crate::model::SortColumn;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    let font = theme::regular(12.0);
    let color = palette.secondary;
    let mut clicked = None;
    let mut heading = |ui: &mut Ui, x: f32, text: &str, column: SortColumn| {
        let active = sort.filter(|sort| sort.column == column);
        let galley =
            ui.painter()
                .layout_no_wrap(text.to_string(), font.clone(), egui::Color32::PLACEHOLDER);
        let size = galley.size();
        let arrow_room = if active.is_some() { 13.0 } else { 0.0 };
        let top_left = pos2(x, rect.center().y - size.y / 2.0);
        let head =
            Rect::from_min_size(top_left, size + vec2(arrow_room, 0.0)).expand2(vec2(4.0, 8.0));
        let response = ui.interact(head, ui.id().with(("table-header", text)), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                gettext(
                    locale,
                    // Translators: {column} is a column heading of a song list, such as Title.
                    "Sort by {column}",
                )
                .replace("{column}", text),
            )
        });
        theme::focus_ring(ui, &response);
        let color = if active.is_some() {
            palette.accent
        } else if response.hovered() {
            palette.text
        } else {
            color
        };
        ui.painter().galley(top_left, galley, color);
        if let Some(sort) = active {
            // Drawn, not typed: an arrow glyph relies on the loaded fonts
            // and rendered as a hollow box on some machines.
            let center = pos2(top_left.x + size.x + 8.0, rect.center().y);
            let (wing, tip) = sort_arrow(ui.ctx(), sort.ascending);
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    center + vec2(-4.0, wing),
                    center + vec2(4.0, wing),
                    center + vec2(0.0, tip),
                ],
                color,
                egui::Stroke::NONE,
            ));
        }
        if response.clicked() {
            clicked = Some(column);
        }
    };
    let mut number_clicked = false;
    let mut x = rect.left() + 8.0;
    {
        let number = Rect::from_center_size(pos2(x + 22.0, rect.center().y), vec2(30.0, 22.0));
        // With no sort chosen the list already plays its own order, and
        // the # says so: lit, arrow pointing down the list.
        let natural = sort.is_none();
        let active = sort.filter(|sort| sort.column == SortColumn::Index);
        let response = ui.interact(number, ui.id().with("table-header-number"), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                gettext(locale, "Sort by playlist order"),
            )
        });
        theme::focus_ring(ui, &response);
        let number_color = if natural || active.is_some() {
            palette.accent
        } else if response.hovered() {
            palette.text
        } else {
            color
        };
        ui.painter().text(
            number.center(),
            egui::Align2::CENTER_CENTER,
            "#",
            font.clone(),
            number_color,
        );
        if let Some(ascending) = active
            .map(|sort| sort.ascending)
            .or(natural.then_some(true))
        {
            let center = pos2(number.center().x + 12.0, rect.center().y);
            let (wing, tip) = sort_arrow(ui.ctx(), ascending);
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    center + vec2(-4.0, wing),
                    center + vec2(4.0, wing),
                    center + vec2(0.0, tip),
                ],
                number_color,
                egui::Stroke::NONE,
            ));
        }
        if response
            .on_hover_text(gettext(locale, "Original order, reversed"))
            .clicked()
        {
            number_clicked = true;
        }
    }
    x += 44.0;
    if show_cover {
        x += 52.0;
    }
    heading(
        ui,
        x,
        &sentence_case(&pgettext(locale, "column heading", "TITLE")),
        SortColumn::Title,
    );
    let medium = width > 560.0;
    let wide = width > 760.0;
    let album_width = if show_album && medium {
        (width * 0.28).clamp(140.0, 360.0)
    } else {
        0.0
    };
    let added_width = if show_added && wide { 120.0 } else { 0.0 };
    let extra_wide = width > 920.0;
    let added_by_width = if show_added_by && extra_wide {
        130.0
    } else {
        0.0
    };
    let plays_width = if show_plays && plays_fit(width) {
        PLAYS_WIDTH
    } else {
        0.0
    };
    let fixed = 8.0 + 44.0 + if show_cover { 52.0 } else { 0.0 } + 36.0 + 56.0 + 36.0 + 8.0 + 12.0;
    let (tools_width, album_width) = fit_tools(
        width,
        fixed,
        album_width,
        added_width + added_by_width + plays_width,
    );
    let right_fixed = tools_width + 36.0 + 56.0 + 36.0 + 8.0;
    let mut cx =
        rect.right() - right_fixed - plays_width - added_width - added_by_width - album_width;
    if album_width > 0.0 {
        heading(
            ui,
            cx,
            &sentence_case(&pgettext(locale, "column heading", "ALBUM")),
            SortColumn::Album,
        );
        cx += album_width;
    }
    if added_by_width > 0.0 {
        heading(
            ui,
            cx,
            &sentence_case(&pgettext(locale, "column heading", "ADDED BY")),
            SortColumn::AddedBy,
        );
        cx += added_by_width;
    }
    if added_width > 0.0 {
        heading(
            ui,
            cx,
            &sentence_case(&pgettext(locale, "column heading", "DATE ADDED")),
            SortColumn::Added,
        );
        cx += added_width;
    }
    // Spotify's own lists do not sort by plays, and neither does this one.
    if plays_width > 0.0 {
        ui.painter().text(
            pos2(cx, rect.center().y),
            egui::Align2::LEFT_CENTER,
            sentence_case(&pgettext(locale, "column heading", "PLAYS")),
            font.clone(),
            color,
        );
    }
    if number_clicked {
        clicked = Some(SortColumn::Index);
    }
    let clock = Rect::from_center_size(
        pos2(rect.right() - 36.0 - 56.0 / 2.0 - 6.0, rect.center().y),
        Vec2::splat(15.0),
    );
    let duration_active = sort.is_some_and(|sort| sort.column == SortColumn::Duration);
    let response = ui.interact(
        clock.expand(8.0),
        ui.id().with("table-header-duration"),
        Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            gettext(locale, "Sort by duration"),
        )
    });
    theme::focus_ring(ui, &response);
    let clock_color = if duration_active {
        palette.accent
    } else if response.hovered() {
        palette.text
    } else {
        color
    };
    Icon::Clock.image(clock_color, 15.0).paint_at(ui, clock);
    if let Some(sort) = sort.filter(|sort| sort.column == SortColumn::Duration) {
        let center = pos2(clock.right() + 9.0, rect.center().y);
        let (wing, tip) = if sort.ascending {
            (2.8, -3.2)
        } else {
            (-2.8, 3.2)
        };
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                center + vec2(-4.0, wing),
                center + vec2(4.0, wing),
                center + vec2(0.0, tip),
            ],
            clock_color,
            egui::Stroke::NONE,
        ));
    }
    if response
        .on_hover_text(gettext(locale, "Sort by duration"))
        .clicked()
    {
        clicked = Some(SortColumn::Duration);
    }
    ui.painter().hline(
        rect.x_range().shrink(8.0),
        rect.bottom() - 0.5,
        Stroke::new(1.0, palette.outline),
    );
    ui.add_space(6.0);
    clicked
}

/// Lays out text limited to `max_rows` lines, ending with an ellipsis.
pub fn ellipsized(
    ui: &Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
    max_rows: usize,
) -> std::sync::Arc<egui::Galley> {
    crate::bidi::layout(
        ui.painter(),
        text,
        font,
        color,
        width,
        max_rows,
        Some(crate::bidi::ELLIPSIS),
    )
}

pub struct CardResponse {
    /// Give attached menus an item-based ID: hovering a Play button can shift
    /// later cards' automatic response IDs.
    pub response: egui::Response,
    pub clicked: bool,
    pub play: bool,
}

/// The cover a [`card`] shows: its shape and what its play control does.
#[derive(Clone, Copy, Default)]
pub struct CardCover {
    /// A circular cover, as an artist's portrait.
    pub circular: bool,
    /// Hover offers a play control; cards that only navigate leave it off.
    pub playable: bool,
    /// The card's context is the one playing, so the control pauses.
    pub playing: bool,
    /// More than one song: sleeves show behind the cover, as a stack of records.
    pub stacked: bool,
}

impl CardCover {
    /// A square cover that plays on hover.
    pub fn square(playing: bool) -> Self {
        Self {
            playable: true,
            playing,
            ..Self::default()
        }
    }

    /// A circular artist portrait that plays on hover.
    pub fn portrait(playing: bool) -> Self {
        Self {
            circular: true,
            ..Self::square(playing)
        }
    }
}

/// Fixed height of a [`card`] row for virtualised grids.
pub fn card_row_height(ui: &mut Ui) -> f32 {
    const PAD: f32 = 12.0;
    const TITLE_GAP: f32 = 10.0;
    const SUBTITLE_GAP: f32 = 2.0;
    const BOTTOM_PAD: f32 = 8.0;
    let image_size = CARD_ART;
    let title_font = theme::semibold(14.0);
    let subtitle_font = theme::regular(12.5);
    let (title_row, subtitle_row) = ui.fonts_mut(|fonts| {
        (
            fonts.row_height(&title_font),
            fonts.row_height(&subtitle_font),
        )
    });
    PAD + image_size + TITLE_GAP + title_row + SUBTITLE_GAP + 2.0 * subtitle_row + BOTTOM_PAD
}

/// A cover-and-title card for grids and shelves.
/// A card comes in with its page, a beat behind the one on its left.
pub fn card(
    ui: &mut Ui,
    app: &mut App,
    image: Option<&str>,
    title: &str,
    subtitle: &str,
    cover: CardCover,
) -> CardResponse {
    let t = if super::rows_enter(ui.ctx()) {
        let clip = ui.clip_rect();
        let at = ui.next_widget_position();
        let across = ((at.x - clip.left()) / clip.width().max(1.0)).clamp(0.0, 1.0);
        super::entering(ui.ctx(), entrance_delay(at.y, clip) + across * 0.2)
    } else {
        1.0
    };
    if t >= 1.0 {
        return card_body(ui, app, image, title, subtitle, cover);
    }
    let opacity = ui.opacity();
    ui.multiply_opacity(t);
    let layer = ui.layer_id();
    let start = super::kit::motion::mark(ui.ctx(), layer);
    let response = card_body(ui, app, image, title, subtitle, cover);
    super::kit::motion::shift_since(ui.ctx(), layer, start, vec2(0.0, (1.0 - t) * 14.0));
    ui.set_opacity(opacity);
    response
}

fn card_body(
    ui: &mut Ui,
    app: &mut App,
    image: Option<&str>,
    title: &str,
    subtitle: &str,
    cover: CardCover,
) -> CardResponse {
    let CardCover {
        circular,
        playable,
        playing,
        stacked,
    } = cover;
    let palette = app.palette;
    const PAD: f32 = 12.0;
    const TITLE_GAP: f32 = 10.0;
    const SUBTITLE_GAP: f32 = 2.0;
    const BOTTOM_PAD: f32 = 8.0;
    let image_size = CARD_ART;
    let text_width = image_size;
    let title_font = theme::semibold(14.0);
    let subtitle_font = theme::regular(12.5);
    // Every card reserves the title row and two subtitle rows, whatever its
    // own subtitle needs: a two-line subtitle then sits inside the hover
    // background, and a shelf that mixes one- and two-line subtitles keeps
    // its covers on one line instead of centring cards of different heights.
    let (title_row, subtitle_row) = ui.fonts_mut(|fonts| {
        (
            fonts.row_height(&title_font),
            fonts.row_height(&subtitle_font),
        )
    });
    let height =
        PAD + image_size + TITLE_GAP + title_row + SUBTITLE_GAP + 2.0 * subtitle_row + BOTTOM_PAD;
    let (rect, response) = ui.allocate_exact_size(vec2(CARD_WIDTH, height), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            format!("{title}, {subtitle}"),
        )
    });
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let mut play = false;
    if ui.is_rect_visible(rect) {
        let hovered = super::pointer_over(ui, rect);
        // The card lights and its play button rises in as the pointer
        // arrives, and both settle away as it leaves.
        let lit = super::kit::motion::toward(
            ui.ctx(),
            response.id.with("lit"),
            hovered || response.has_focus(),
            super::kit::motion::FEEDBACK,
        );
        if lit > 0.0 {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(theme::RADIUS),
                palette
                    .surface_hover
                    .gamma_multiply(if palette.dark { 0.8 } else { 1.0 } * lit),
            );
        }
        // The light follows the pointer across the card, and the nearest
        // stretch of its edge catches it.
        if let Some((pointer, strength)) =
            super::kit::motion::pointer_light(ui, response.id.with("spotlight"), rect)
        {
            let shine = if palette.dark {
                Color32::from_white_alpha(22)
            } else {
                Color32::from_black_alpha(12)
            };
            super::kit::motion::spotlight(
                ui.painter(),
                rect,
                pointer,
                150.0,
                shine.gamma_multiply(strength),
            );
            super::kit::motion::edge_light(
                ui.painter(),
                rect,
                theme::RADIUS as f32,
                pointer,
                130.0,
                palette.text.gamma_multiply(0.5 * strength),
            );
        }
        // The cover rises out of the card under the pointer and sinks when pressed.
        let lift = super::kit::motion::spring(
            ui.ctx(),
            response.id.with("cover-lift"),
            if response.is_pointer_button_down_on() {
                -3.0
            } else if hovered {
                4.0
            } else {
                0.0
            },
            super::kit::motion::LIVELY,
        );
        let image_rect = Rect::from_min_size(rect.min + vec2(PAD, PAD), Vec2::splat(image_size));
        let radius = if circular { image_size / 2.0 } else { 6.0 };
        let image_rect = image_rect.expand(lift);
        if stacked {
            // Two sleeves stand behind an album's cover, each narrower and
            // fainter than the one before. They part a little under the pointer.
            for (step, alpha) in [(2.0_f32, 26_u8), (1.0, 48)] {
                let rise = step * (4.0 + 1.5 * lit);
                let sleeve = Rect::from_min_max(
                    image_rect.min + vec2(step * 5.0, -rise),
                    pos2(image_rect.right() - step * 5.0, image_rect.top() + radius),
                );
                let fill = if palette.dark {
                    Color32::from_white_alpha(alpha)
                } else {
                    Color32::from_black_alpha(alpha)
                };
                ui.painter().rect_filled(sleeve, 4.0, fill);
            }
        }
        paint_shadow(ui, &palette, image_rect, radius);
        paint_cover(
            ui,
            &palette,
            image,
            image_rect,
            radius,
            if circular { Icon::User } else { Icon::Music },
            Some(app.backend.art()),
        );
        let text_left = rect.left() + PAD;
        let title_galley = ellipsized(ui, title, title_font, palette.text, text_width, 1);
        let title_rect = Rect::from_min_size(
            pos2(text_left, image_rect.bottom() + TITLE_GAP),
            vec2(text_width, title_row),
        );
        let title_pos = match title_galley.job.halign {
            Align::RIGHT => pos2(title_rect.right(), title_rect.top()),
            Align::Center => pos2(title_rect.center().x, title_rect.top()),
            _ => title_rect.min,
        };
        ui.painter().galley(title_pos, title_galley, palette.text);
        let subtitle_galley = ellipsized(
            ui,
            subtitle,
            subtitle_font,
            palette.secondary,
            text_width,
            2,
        );
        let subtitle_rect = Rect::from_min_size(
            pos2(text_left, title_rect.bottom() + SUBTITLE_GAP),
            vec2(text_width, 2.0 * subtitle_row),
        );
        let subtitle_pos = match subtitle_galley.job.halign {
            Align::RIGHT => pos2(subtitle_rect.right(), subtitle_rect.top()),
            Align::Center => pos2(subtitle_rect.center().x, subtitle_rect.top()),
            _ => subtitle_rect.min,
        };
        ui.painter()
            .galley(subtitle_pos, subtitle_galley, palette.secondary);

        if playable && (hovered || lit > 0.01) {
            let button_rect = Rect::from_center_size(
                pos2(
                    image_rect.right() - 26.0,
                    image_rect.bottom() - 26.0 + 8.0 * (1.0 - lit),
                ),
                Vec2::splat(44.0),
            );
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(button_rect)
                    .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
            );
            child.multiply_opacity(lit);
            play = theme::circle_button(
                &mut child,
                if playing {
                    Icon::PauseFilled
                } else {
                    Icon::PlayFilled
                },
                44.0,
                palette.accent,
                palette.accent_hover,
                palette.on_accent,
                &gettext(app.locale, if playing { "Pause" } else { "Play" }),
            )
            .clicked();
        }
    }
    if response.clicked() && !play {
        let image_rect = Rect::from_min_size(rect.min + vec2(PAD, PAD), Vec2::splat(image_size));
        let radius = if circular { image_size / 2.0 } else { 6.0 };
        super::kit::shared::launch(ui.ctx(), image, image_rect, radius);
    }
    super::kit::motion::ripple(ui, &response, rect, palette.text);
    crate::autoscroll::row(ui, &response);
    theme::focus_ring(ui, &response);
    CardResponse {
        clicked: response.clicked() && !play,
        response,
        play,
    }
}

/// A horizontal shelf of cards with a title.
pub fn shelf(
    ui: &mut Ui,
    palette: &Palette,
    id: &str,
    title: &str,
    add_contents: impl FnOnce(&mut Ui),
) {
    ui.add_space(8.0);
    super::rise_here(ui, |ui| theme::section_title(ui, palette, title));
    shelf_cards(ui, id, add_contents);
}

/// Whether shelves drawn now sit in rows that fit the page, as on Home, instead of
/// paging sideways.
pub(crate) fn fit_shelves(ctx: &egui::Context, fit: bool) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::new("shelves-fit"), fit));
}

/// How many rows of cards a shelf that fits shows.
const FIT_ROWS: f32 = 1.0;

fn shelf_cards(ui: &mut Ui, id: &str, add_contents: impl FnOnce(&mut Ui)) {
    ui.add_space(4.0);
    let fit = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(egui::Id::new("shelves-fit")))
        .unwrap_or(false);
    if fit {
        // As many as fit across, and nothing to scroll: the rest stay out of the
        // row, and out of reach of the pointer.
        let height = card_row_height(ui) * FIT_ROWS;
        let step = CARD_WIDTH + CARD_GAP / 2.0;
        let fits = ((ui.available_width() + CARD_GAP / 2.0) / step)
            .floor()
            .max(1.0);
        let area = Rect::from_min_size(
            ui.next_widget_position(),
            vec2(fits * step - CARD_GAP / 2.0, height),
        );
        let mut row = ui.new_child(
            UiBuilder::new()
                .max_rect(area)
                .layout(Layout::left_to_right(Align::Min)),
        );
        row.set_clip_rect(area.intersect(ui.clip_rect()));
        row.spacing_mut().item_spacing.x = CARD_GAP / 2.0;
        add_contents(&mut row);
        ui.allocate_rect(area, Sense::hover());
    } else {
        paged_cards(ui, id, add_contents);
    }
    ui.add_space(12.0);
}

/// Cards in a row that pages sideways with arrows at its ends. There is no
/// scrollbar, and the wheel keeps scrolling the page.
fn paged_cards(ui: &mut Ui, id: &str, add_contents: impl FnOnce(&mut Ui)) {
    use super::kit::motion;
    let shelf = egui::Id::new(("shelf-page", id));
    let aim = ui
        .ctx()
        .data(|data| data.get_temp::<f32>(shelf))
        .unwrap_or(0.0);
    let shown = motion::spring(
        ui.ctx(),
        shelf.with("shown"),
        aim,
        motion::Spring {
            period: 0.45,
            bounce: 0.0,
        },
    );
    let output = egui::ScrollArea::horizontal()
        .id_salt(id)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .scroll_source(egui::scroll_area::ScrollSource::NONE)
        .horizontal_scroll_offset(shown)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = CARD_GAP / 2.0;
                add_contents(ui);
            });
        });
    let view = output.inner_rect;
    let most = (output.content_size.x - view.width()).max(0.0);
    // A page is what fits, in whole cards, so a card is never left cut in half.
    let step = CARD_WIDTH + CARD_GAP / 2.0;
    let page = ((view.width() / step).floor().max(1.0) * step).min(most.max(step));
    let mut next = aim.min(most);
    // Shift and the wheel still move it, for whoever is used to that.
    let sideways = ui.input(|input| input.smooth_scroll_delta.x);
    if sideways != 0.0 && super::pointer_over(ui, view) {
        next = (next - sideways).clamp(0.0, most);
        motion::spring_jump(ui.ctx(), shelf.with("shown"), next);
    }
    let lit = motion::toward(
        ui.ctx(),
        shelf.with("lit"),
        super::pointer_over(ui, view),
        motion::POPOVER,
    );
    let palette = if ui.visuals().dark_mode {
        Palette::dark()
    } else {
        Palette::light()
    };
    let mut arrow = |ui: &mut Ui, x: f32, icon: Icon, label: &str, target: f32| {
        let center = pos2(x, view.top() + CARD_ART / 2.0 + 12.0);
        let rect = Rect::from_center_size(center, Vec2::splat(44.0));
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
        );
        child.multiply_opacity(0.85 + 0.15 * lit);
        paint_shadow(&child, &palette, rect, 22.0);
        if theme::circle_button(
            &mut child,
            icon,
            40.0,
            palette.overlay,
            palette.surface_hover.to_opaque(),
            palette.text,
            label,
        )
        .clicked()
        {
            next = target;
        }
    };
    let locale_back = "Back";
    let locale_more = "More";
    if aim > 1.0 {
        arrow(
            ui,
            view.left() + 24.0,
            Icon::ChevronLeft,
            locale_back,
            (aim - page).max(0.0),
        );
    }
    if aim < most - 1.0 {
        arrow(
            ui,
            view.right() - 24.0,
            Icon::ChevronRight,
            locale_more,
            (aim + page).min(most),
        );
    }
    ui.ctx().data_mut(|data| data.insert_temp(shelf, next));
}

/// A wrapping grid of cards.
pub fn grid(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(CARD_GAP / 2.0, CARD_GAP);
        add_contents(ui);
    });
}

/// The colour of a skeleton's shapes: the surface a loaded row or card
/// draws on, so the page keeps its look while it loads.
fn skeleton_fill(palette: &Palette) -> egui::Color32 {
    palette
        .surface_hover
        .gamma_multiply(if palette.dark { 0.9 } else { 1.0 })
}

/// How wide a skeleton's text bar is, as a share of its room: varied by
/// row so the placeholder reads as a list rather than a grid.
fn skeleton_share(index: usize, line: usize) -> f32 {
    const SHARES: [f32; 5] = [0.62, 0.48, 0.71, 0.55, 0.4];
    SHARES[(index * 2 + line) % SHARES.len()] * if line == 0 { 1.0 } else { 0.7 }
}

/// Placeholder rows shaped like the songs a page is loading, in place of a
/// spinner (#674): a cover and two lines each, with a soft light crossing them
/// a few times a second and still entirely when less motion is asked for.
/// Screen readers hear Loading….
/// A page's title, its words rising into place one after another as the page
/// opens, each out of a mask at its own foot. Afterwards it is ordinary text.
pub fn title_in_words(ui: &mut Ui, title: &str, font: egui::FontId, color: Color32) {
    const BEHIND: f32 = 0.05;
    let words: Vec<&str> = title.split_whitespace().collect();
    let last = super::entering(
        ui.ctx(),
        0.04 + BEHIND * words.len().saturating_sub(1) as f32,
    );
    if last >= 1.0 || crate::bidi::is_rtl(title) {
        theme::text(ui, title, font, color);
        return;
    }
    let whole = crate::bidi::layout_line(ui.painter(), title, font.clone(), color);
    let (rect, response) = ui.allocate_exact_size(whole.size(), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, title));
    let space = ui
        .painter()
        .layout_no_wrap(" ".to_string(), font.clone(), color)
        .size()
        .x;
    let painter = ui
        .painter()
        .with_clip_rect(rect.expand2(vec2(4.0, 0.0)).intersect(ui.clip_rect()));
    let mut x = rect.left();
    for (index, word) in words.iter().enumerate() {
        let t = super::entering(ui.ctx(), 0.04 + BEHIND * index as f32);
        let galley = painter.layout_no_wrap((*word).to_string(), font.clone(), color);
        let width = galley.size().x;
        painter.galley(
            pos2(x, rect.top() + (1.0 - t) * rect.height()),
            galley,
            color.gamma_multiply(t),
        );
        x += width + space;
    }
}

/// A soft light travelling across a skeleton, while there is something to wait
/// for. Nothing moves when less motion is asked for.
fn skeleton_wave(ui: &Ui, rect: Rect, palette: &Palette) {
    if crate::motion::seconds(ui.ctx(), 1.0) <= 0.0 {
        return;
    }
    let t = (ui.input(|input| input.time) * 0.55).fract() as f32;
    let shine = palette
        .text
        .gamma_multiply(if palette.dark { 0.05 } else { 0.08 });
    super::kit::motion::glint(ui.painter(), rect, t, shine);
    theme::animation_frame(ui.ctx(), std::time::Duration::from_millis(16));
}

pub fn skeleton_rows(ui: &mut Ui, palette: &Palette, locale: Locale, count: usize) {
    let fill = skeleton_fill(palette);
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), theme::ROW_HEIGHT * count as f32),
        Sense::hover(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Label, true, gettext(locale, "Loading…"))
    });
    if !ui.is_rect_visible(rect) {
        return;
    }
    skeleton_wave(ui, rect, palette);
    let painter = ui.painter_at(rect);
    for index in 0..count {
        let top = rect.top() + theme::ROW_HEIGHT * index as f32;
        let cover = Rect::from_min_size(
            pos2(rect.left() + 12.0, top + (theme::ROW_HEIGHT - 40.0) / 2.0),
            Vec2::splat(40.0),
        );
        painter.rect_filled(cover, CornerRadius::same(4), fill);
        let room = (rect.right() - cover.right() - 32.0).clamp(0.0, 420.0);
        for (line, (y, height)) in [(top + 18.0, 10.0), (top + 34.0, 8.0)]
            .into_iter()
            .enumerate()
        {
            let bar = Rect::from_min_size(
                pos2(cover.right() + 14.0, y),
                vec2(room * skeleton_share(index, line), height),
            );
            painter.rect_filled(bar, CornerRadius::same(4), fill);
        }
    }
}

/// Placeholder cards for a shelf that is loading, the size of the cards it
/// will show, round for artists. Like [`skeleton_rows`], they do not move.
pub fn skeleton_cards(ui: &mut Ui, palette: &Palette, locale: Locale, count: usize, round: bool) {
    let fill = skeleton_fill(palette);
    const PAD: f32 = 12.0;
    let height = PAD + CARD_ART + 10.0 + 14.0 + 6.0 + 10.0 + PAD;
    for index in 0..count {
        let (rect, response) = ui.allocate_exact_size(vec2(CARD_WIDTH, height), Sense::hover());
        if ui.is_rect_visible(rect) {
            skeleton_wave(ui, rect, palette);
        }
        if index == 0 {
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Label,
                    true,
                    gettext(locale, "Loading…"),
                )
            });
        }
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let painter = ui.painter();
        let art = Rect::from_min_size(rect.min + vec2(PAD, PAD), Vec2::splat(CARD_ART));
        let radius = if round { CARD_ART / 2.0 } else { 6.0 };
        painter.rect_filled(art, CornerRadius::same(radius as u8), fill);
        let title = Rect::from_min_size(
            pos2(art.left(), art.bottom() + 12.0),
            vec2(CARD_ART * skeleton_share(index, 0), 12.0),
        );
        painter.rect_filled(title, CornerRadius::same(4), fill);
        let subtitle = Rect::from_min_size(
            pos2(art.left(), title.bottom() + 8.0),
            vec2(CARD_ART * skeleton_share(index, 1), 9.0),
        );
        painter.rect_filled(subtitle, CornerRadius::same(4), fill);
    }
}

pub fn loading_row(ui: &mut Ui, palette: &Palette, locale: Locale) {
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        theme::spinner(ui, 18.0, palette.accent);
        theme::subtle(ui, palette, &gettext(locale, "Loading…"));
    });
}

pub fn sanitize_error_message<'a>(message: &'a str, locale: Locale) -> std::borrow::Cow<'a, str> {
    // SoundCloud's three search sections may fail together. Keep the
    // recovery message readable and never expose transport diagnostics.
    if message.starts_with("Your SoundCloud session expired.") {
        return gettext(
            locale,
            "Your SoundCloud session expired. Reconnect SoundCloud.",
        );
    }
    if message.contains("SoundCloud request failed (HTTP 404)")
        || message.contains("SoundCloud request failed (HTTP 410)")
        || message.starts_with("SoundCloud did not return track ")
    {
        return gettext(locale, "This SoundCloud item is unavailable.");
    }
    if message.contains("SoundCloud is rate limiting requests")
        || message.contains("SoundCloud request failed (HTTP 429)")
    {
        return gettext(locale, "SoundCloud is busy. Try again later.");
    }
    if message.contains("SoundCloud network error:")
        || message.contains("Unable to discover SoundCloud's public client ID")
    {
        return gettext(locale, "SoundCloud could not be reached. Try again.");
    }
    if message.contains("SoundCloud request failed (HTTP ")
        || message.contains("SoundCloud returned an unexpected response")
    {
        return gettext(
            locale,
            "SoundCloud could not complete this request. Try again.",
        );
    }
    if message.contains("SoundCloud has no supported, unencrypted stream") {
        return gettext(locale, "SoundCloud cannot play this track.");
    }
    if message.contains("http://")
        || message.contains("https://")
        || message.contains("error sending request for url")
        || message.contains("dns error")
        || message.contains("connection closed")
    {
        gettext(locale, "Network connection error. Check your connection.")
    } else {
        std::borrow::Cow::Borrowed(message)
    }
}

pub fn error_row(ui: &mut Ui, app: &mut App, message: &str, retry: Option<Page>) {
    let palette = app.palette;
    let sanitized = sanitize_error_message(message, app.locale);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        theme::icon(ui, Icon::CircleAlert, 16.0, palette.danger);
        theme::text(
            ui,
            sanitized.as_ref(),
            theme::regular(13.0),
            palette.secondary,
        );
        if let Some(page) = retry
            && theme::soft_button(
                ui,
                &palette,
                Some(Icon::Refresh),
                &gettext(app.locale, "Retry"),
                false,
            )
            .clicked()
        {
            app.actions.push(Action::Reload(page));
        }
    });
}

pub fn empty_state(ui: &mut Ui, palette: &Palette, icon: Icon, title: &str, body: &str) {
    use super::kit::motion;
    ui.add_space(48.0);
    let id = egui::Id::new(("empty-state", title));
    let t = motion::opening(ui.ctx(), id, motion::ENTER);
    let settled = t.max(0.02);
    ui.vertical_centered(|ui| {
        // The icon drops in with a little bounce, the words a beat after it.
        ui.multiply_opacity(settled);
        let size = motion::spring(ui.ctx(), id.with("icon"), 40.0, motion::LIVELY);
        let (slot, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
        theme::paint_icon(ui, icon, slot, size * (0.7 + 0.3 * t), palette.dim);
        ui.add_space(8.0);
        let layer = ui.layer_id();
        let start = motion::mark(ui.ctx(), layer);
        theme::text(ui, title, theme::semibold(16.0), palette.text);
        ui.add_space(2.0);
        theme::text(ui, body, theme::regular(13.5), palette.secondary);
        motion::shift_since(ui.ctx(), layer, start, vec2(0.0, (1.0 - t) * 10.0));
    });
}

pub enum SliderEvent {
    None,
    Dragging(f32),
    Committed(f32),
}

/// Whole notches the wheel turned over `response` since last asked, up
/// being positive. A mouse's detent is one event, however many lines the
/// system multiplies it into (Windows says three by default, #103); a
/// free-spinning wheel's fractional lines and a trackpad's points add up
/// to the same steps, fifty points to a notch.
pub fn wheel_notches(ui: &Ui, response: &egui::Response) -> i32 {
    const NOTCH: f32 = 50.0;
    if !response.hovered() {
        return 0;
    }
    let (lines, points) = ui.input(|input| {
        let mut lines = 0.0f32;
        let mut points = 0.0f32;
        for event in &input.events {
            if let egui::Event::MouseWheel { unit, delta, .. } = event {
                match unit {
                    egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                        lines += if delta.y.abs() >= 1.0 {
                            delta.y.signum()
                        } else {
                            delta.y
                        };
                    }
                    egui::MouseWheelUnit::Point => points += delta.y,
                }
            }
        }
        (lines, points)
    });
    let id = response.id.with("wheel");
    let total = ui.data(|data| data.get_temp::<f32>(id)).unwrap_or(0.0) + points + lines * NOTCH;
    let notches = (total / NOTCH).trunc();
    ui.data_mut(|data| data.insert_temp(id, total - notches * NOTCH));
    notches as i32
}

/// A thin horizontal slider whose handle appears on hover, for seeking and
/// volume. `value` is 0..=1.
pub fn thin_slider(
    ui: &mut Ui,
    palette: &Palette,
    id: egui::Id,
    label: &str,
    value: f32,
    width: f32,
    wheel_step: Option<f32>,
) -> SliderEvent {
    let (_, rect) = ui.allocate_space(vec2(width, 16.0));
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let dragging_value = ui.data(|data| data.get_temp::<f32>(id));
    let pointer_value = response
        .interact_pointer_pos()
        .map(|pos| ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0));
    let mut event = SliderEvent::None;
    // Preview on press, before egui's click-or-drag movement threshold.
    if (response.is_pointer_button_down_on() || response.drag_started() || response.dragged())
        && let Some(v) = pointer_value
    {
        ui.data_mut(|data| data.insert_temp(id, v));
        event = SliderEvent::Dragging(v);
    }
    if response.drag_stopped() {
        let v = dragging_value.or(pointer_value).unwrap_or(value);
        ui.data_mut(|data| data.remove::<f32>(id));
        event = SliderEvent::Committed(v);
    } else if response.clicked()
        && let Some(v) = pointer_value
    {
        ui.data_mut(|data| data.remove::<f32>(id));
        event = SliderEvent::Committed(v);
    }
    if let Some(step) = wheel_step
        && response.enabled()
    {
        let notches = wheel_notches(ui, &response);
        if notches != 0 {
            event = SliderEvent::Committed((value + step * notches as f32).clamp(0.0, 1.0));
        }
    }
    let step = wheel_step.unwrap_or(0.01);
    let focused = response.has_focus();
    if focused {
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            )
        });
    }
    if response.enabled() {
        ui.input(|input| {
            use egui::accesskit::{Action, ActionData};
            let mut change = input.num_accesskit_action_requests(response.id, Action::Increment)
                as i32
                - input.num_accesskit_action_requests(response.id, Action::Decrement) as i32;
            if focused {
                change += input.num_presses(egui::Key::ArrowRight) as i32
                    - input.num_presses(egui::Key::ArrowLeft) as i32;
            }
            if change != 0 {
                event = SliderEvent::Committed((value + change as f32 * step).clamp(0.0, 1.0));
            }
            for request in input.accesskit_action_requests(response.id, Action::SetValue) {
                if let Some(ActionData::NumericValue(value)) = request.data
                    && value.is_finite()
                {
                    event = SliderEvent::Committed((value / 100.0).clamp(0.0, 1.0) as f32);
                }
            }
        });
    }
    let shown = match &event {
        SliderEvent::Dragging(v) => *v,
        SliderEvent::Committed(v) => *v,
        SliderEvent::None => dragging_value.unwrap_or(value),
    };
    response
        .widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), f64::from(shown) * 100.0, label));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        use egui::accesskit::Action;
        node.set_min_numeric_value(0.0);
        node.set_max_numeric_value(100.0);
        node.set_numeric_value_step(f64::from(step) * 100.0);
        node.add_action(Action::SetValue);
        if shown > 0.0 {
            node.add_action(Action::Decrement);
        }
        if shown < 1.0 {
            node.add_action(Action::Increment);
        }
    });
    // A click glides the fill to where it landed rather than jumping, so
    // the eye follows the seek; a drag follows the pointer exactly.
    if response.clicked()
        && let SliderEvent::Committed(_) = event
    {
        ui.data_mut(|data| data.insert_temp(id.with("jump-from"), value));
        super::kit::motion::begin(ui.ctx(), id.with("jump"), super::kit::motion::POPOVER);
        super::kit::motion::begin(ui.ctx(), id.with("landed"), super::kit::motion::RIPPLE);
    }
    ui.data_mut(|data| data.insert_temp(id.with("rect"), rect));
    let shown = match super::kit::motion::running(ui.ctx(), id.with("jump")) {
        Some(t) => {
            let from = ui
                .data(|data| data.get_temp::<f32>(id.with("jump-from")))
                .unwrap_or(shown);
            from + (shown - from) * t
        }
        None => shown,
    };
    if ui.is_rect_visible(rect) {
        let active = response.hovered()
            || response.has_focus()
            || response.dragged()
            || dragging_value.is_some();
        // Pointing at it thickens the bar and grows its knob in.
        let lit = super::kit::motion::toward(
            ui.ctx(),
            id.with("lit"),
            active,
            super::kit::motion::FEEDBACK,
        );
        let thickness = 4.0 + 2.0 * lit;
        let bar = Rect::from_center_size(rect.center(), vec2(rect.width(), thickness));
        let track_color = if palette.dark {
            Color32::from_white_alpha(50)
        } else {
            Color32::from_black_alpha(40)
        };
        ui.painter().rect_filled(bar, thickness / 2.0, track_color);
        let filled = Rect::from_min_max(
            bar.min,
            pos2(bar.left() + bar.width() * shown.clamp(0.0, 1.0), bar.max.y),
        );
        let fill = super::blend(palette.text, palette.accent, lit);
        ui.painter().rect_filled(filled, thickness / 2.0, fill);
        if lit > 0.0 {
            // Held, the knob swells under the finger.
            let held = super::kit::motion::spring(
                ui.ctx(),
                id.with("held"),
                if response.is_pointer_button_down_on() {
                    1.5
                } else {
                    0.0
                },
                super::kit::motion::LIVELY,
            );
            ui.painter().circle_filled(
                pos2(filled.right(), bar.center().y),
                (6.0 + held) * lit,
                palette.text,
            );
        }
        if let Some(t) = super::kit::motion::running(ui.ctx(), id.with("landed")) {
            super::kit::motion::ring(
                ui.painter(),
                pos2(filled.right(), bar.center().y),
                6.0,
                20.0,
                t,
                palette.text,
            );
        }
    }
    event
}

/// A tab-like chip row: returns the newly selected index, if any.
pub fn chips<T: PartialEq + Copy>(
    ui: &mut Ui,
    palette: &Palette,
    options: &[(T, &str)],
    current: T,
) -> Option<T> {
    let mut selected = None;
    ui.horizontal_wrapped(|ui| {
        theme::pill_group(ui, palette, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for (value, label) in options {
                if theme::soft_button(ui, palette, None, label, *value == current).clicked() {
                    selected = Some(*value);
                }
            }
        });
    });
    selected
}

/// A text input with the native clipboard actions and a selection-aware menu.
pub fn text_edit(ui: &mut Ui, locale: Locale, edit: egui::TextEdit<'_>) -> egui::Response {
    // Every field draws its own frame around this, so a ring here would be a
    // second border inside the first.
    let mut output = edit.show(ui);
    let response = &output.response;
    let selection_id = response.id.with("edit-menu-selection");
    // egui moves the caret on any mouse-button press and clears a selection
    // when a popup takes focus. Keep the field's previous selection while its
    // edit menu is opening or open.
    let keep_selection = response.context_menu_opened()
        || response.secondary_clicked()
        || (response.contains_pointer()
            && ui.input(|input| input.pointer.button_pressed(egui::PointerButton::Secondary)));
    if keep_selection {
        if let Some(range) = ui.data(|data| data.get_temp::<egui::text::CCursorRange>(selection_id))
        {
            output.state.cursor.set_char_range(Some(range));
            output.state.clone().store(ui.ctx(), response.id);
        }
    } else if let Some(range) = output.state.cursor.char_range() {
        ui.data_mut(|data| data.insert_temp(selection_id, range));
    }
    let selected = output
        .state
        .cursor
        .char_range()
        .is_some_and(|range| !range.is_empty());
    response.context_menu(|ui| {
        for (label, enabled, command) in [
            (
                gettext(locale, "Cut"),
                selected,
                egui::ViewportCommand::RequestCut,
            ),
            (
                gettext(locale, "Copy"),
                selected,
                egui::ViewportCommand::RequestCopy,
            ),
            (
                gettext(locale, "Paste"),
                true,
                egui::ViewportCommand::RequestPaste,
            ),
        ] {
            if ui
                .add_enabled(enabled, egui::Button::new(label.as_ref()))
                .clicked()
            {
                // Menu clicks take focus. Restore this field before the native
                // integration delivers the clipboard event on the next frame.
                response.request_focus();
                ui.ctx().send_viewport_cmd(command);
                ui.close();
            }
        }
        ui.separator();
        if ui.button(gettext(locale, "Select all").as_ref()).clicked() {
            let end = output.galley.job.text.chars().count();
            output
                .state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(end),
                )));
            output.state.clone().store(ui.ctx(), response.id);
            response.request_focus();
            ui.close();
        }
    });
    output.response.response
}

/// A field's focus ring closing in on its edge as it takes focus, and a soft halo
/// outside it. Returns how far it has come, in points of the lean it gives the
/// field's icon.
fn focus_ring_in(ui: &Ui, id: egui::Id, rect: Rect, radius: f32, palette: &Palette) -> f32 {
    use super::kit::motion;
    let focused = ui.memory(|memory| memory.has_focus(id));
    let t = motion::toward(ui.ctx(), id.with("focus-ring"), focused, motion::POPOVER);
    if t > 0.0 {
        ui.painter().rect_stroke(
            rect.expand(3.0 * (1.0 - t)),
            radius + 3.0 * (1.0 - t),
            Stroke::new(1.5, palette.text.gamma_multiply(0.6 * t)),
            egui::StrokeKind::Inside,
        );
    }
    t * 2.0
}

/// A text field with a leading search icon.
pub fn search_field(
    ui: &mut Ui,
    palette: &Palette,
    locale: Locale,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    width: f32,
) -> egui::Response {
    let height = 34.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let has_focus = ui.memory(|memory| memory.has_focus(id));
    let fill = theme::frosted(palette, if has_focus { 1.0 } else { 0.0 });
    ui.painter().rect_filled(rect, height / 2.0, fill);
    // A field, not a line of words, on every surface it sits on.
    ui.painter().rect_stroke(
        rect,
        height / 2.0,
        theme::field_stroke(palette),
        egui::StrokeKind::Inside,
    );
    let focused = focus_ring_in(ui, id, rect, height / 2.0, palette);
    // The glass leans over as the field takes the typing.
    let icon_rect = Rect::from_center_size(
        pos2(rect.left() + 18.0 + focused, rect.center().y),
        Vec2::splat(16.0),
    );
    Icon::Search
        .image(palette.secondary, 16.0)
        .paint_at(ui, icon_rect);
    let field_rect = Rect::from_min_max(
        pos2(rect.left() + 34.0, rect.top() + 1.0),
        pos2(rect.right() - 30.0, rect.bottom() - 1.0),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(field_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    // A right-to-left query is shown in reading order. The glyphs stay in
    // the buffer's order, flagged by direction, so the caret follows them.
    let text_color = palette.text;
    let mut layouter = |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, _wrap_width: f32| {
        let mut galley = ui
            .painter()
            .layout_job(egui::text::LayoutJob::simple_singleline(
                buffer.as_str().to_owned(),
                theme::regular(14.0),
                text_color,
            ));
        crate::bidi::reorder(&mut galley);
        galley
    };
    let response = text_edit(
        &mut child,
        locale,
        egui::TextEdit::singleline(text)
            .id(id)
            .hint_text(egui::RichText::new(hint).color(palette.dim))
            .font(theme::regular(14.0))
            .text_color(palette.text)
            .frame(egui::Frame::NONE)
            .desired_width(field_rect.width())
            .vertical_align(Align::Center)
            .layouter(&mut layouter),
    );
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(hint));
    if !text.is_empty() {
        // The box must fit what `theme::icon_button` allocates around the
        // glyph; a smaller child makes egui clamp its centered layout to
        // the child's top edge, dropping the glyph below the midline.
        let clear_size = 15.0;
        let clear_rect = Rect::from_center_size(
            pos2(rect.right() - 17.0, rect.center().y),
            Vec2::splat(clear_size + theme::ICON_BUTTON_PAD),
        );
        let mut clear = ui.new_child(
            UiBuilder::new()
                .max_rect(clear_rect)
                .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
        );
        if theme::icon_button(
            &mut clear,
            Icon::X,
            clear_size,
            palette.secondary,
            palette.text,
            &gettext(locale, "Clear"),
        )
        .clicked()
        {
            text.clear();
            ui.memory_mut(|memory| memory.request_focus(id));
        }
    }
    response
}

/// A toggle drawn as a switch.
pub fn switch(ui: &mut Ui, palette: &Palette, label: &str, on: &mut bool) -> egui::Response {
    let size = vec2(40.0, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        use super::kit::motion;
        let t = motion::spring(
            ui.ctx(),
            response.id,
            if *on { 1.0 } else { 0.0 },
            motion::LIVELY,
        );
        // Past its ends the bounce stays inside the track, and the colour holds.
        let travel = t.clamp(0.0, 1.0);
        let fill = egui::lerp(
            egui::Rgba::from(palette.surface_active)..=egui::Rgba::from(palette.accent),
            travel,
        );
        ui.painter()
            .rect_filled(rect, rect.height() / 2.0, Color32::from(fill));
        let knob_x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, travel);
        // The knob stretches while it travels and is pressed flat under a finger.
        let stretch = 4.0 * (travel * std::f32::consts::PI).sin()
            + 3.0
                * motion::toward(
                    ui.ctx(),
                    response.id.with("held"),
                    response.is_pointer_button_down_on(),
                    motion::PRESS,
                );
        // The knob takes the colour made for the accent, or a white knob
        // vanishes on a white track.
        let knob = egui::lerp(
            egui::Rgba::from(Color32::WHITE)..=egui::Rgba::from(palette.on_accent),
            t,
        );
        ui.painter().rect_filled(
            Rect::from_center_size(pos2(knob_x, rect.center().y), vec2(16.0 + stretch, 16.0)),
            8.0,
            Color32::from(knob),
        );
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, label)
    });
    theme::focus_ring(ui, &response);
    response
}

/// A switch with its words beside it, for a setting inside a card. The words
/// are part of the control.
pub fn switch_line(ui: &mut Ui, palette: &Palette, label: &str, on: &mut bool) -> egui::Response {
    ui.horizontal(|ui| {
        let mut response = switch(ui, palette, label, on);
        let words = ui.add(
            egui::Label::new(
                egui::RichText::new(label)
                    .font(theme::regular(13.5))
                    .color(palette.text),
            )
            .selectable(false)
            .sense(Sense::click()),
        );
        if words.clicked() {
            *on = !*on;
            response.mark_changed();
        }
        response
    })
    .inner
}

/// The author's website, linked from the credit line.
pub const AUTHOR_URL: &str = "https://paolino.me";

/// "Built with love by Carmine Paolino", with the name linking to
/// [`AUTHOR_URL`]. Returns whether the name was clicked.
pub fn credit(ui: &mut Ui, palette: &Palette, locale: Locale) -> bool {
    // Translators: {name} is replaced by the author's name, shown as a link.
    let sentence = gettext(locale, "Built with love by {name}");
    let (before, after) = sentence.split_once("{name}").unwrap_or((&sentence, ""));
    let mut clicked = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        theme::text(ui, "\u{2665}  ", theme::regular(13.0), palette.danger);
        theme::text(ui, before, theme::regular(13.0), palette.secondary);
        clicked = theme::link(ui, "Carmine Paolino", theme::medium(13.0), palette.text)
            .on_hover_text(AUTHOR_URL)
            .clicked();
        if !after.is_empty() {
            theme::text(ui, after, theme::regular(13.0), palette.secondary);
        }
    });
    clicked
}

/// The width a settings row keeps for its control: switches, fields and
/// buttons fit in it.
const SETTING_CONTROL_WIDTH: f32 = 260.0;

/// The narrowest a settings row's text may get beside its control before
/// the control moves below it.
const SETTING_TEXT_MIN_WIDTH: f32 = 140.0;

/// A labelled row in a settings section.
pub fn setting_row(
    ui: &mut Ui,
    palette: &Palette,
    label: &str,
    description: &str,
    control: impl FnOnce(&mut Ui),
) {
    setting_row_sized(ui, palette, label, description, 0.0, control);
}

/// A settings row whose control needs `control_width` points, such as a
/// row of choices. Its text wraps before a control wider than usual, and
/// in a window too narrow for both, any control goes on its own line below
/// the text. The width comes from the caller, not from the last frame, so
/// the layout never has to settle.
pub fn setting_row_sized(
    ui: &mut Ui,
    palette: &Palette,
    label: &str,
    description: &str,
    control_width: f32,
    control: impl FnOnce(&mut Ui),
) {
    let reserved = (control_width + 16.0).max(SETTING_CONTROL_WIDTH);
    let text = |ui: &mut Ui| {
        theme::text(ui, label, theme::medium(14.0), palette.text);
        if !description.is_empty() {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(description)
                        .font(theme::regular(12.5))
                        .color(palette.secondary),
                )
                .wrap(),
            );
        }
    };
    // The row lights behind its words and control while the pointer is on it,
    // so the eye can follow from a label across to its control.
    let light = ui.painter().add(egui::Shape::Noop);
    let top = ui.cursor().top();
    if ui.available_width() - reserved < SETTING_TEXT_MIN_WIDTH {
        ui.vertical(|ui| {
            text(ui);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), control);
            });
        });
    } else {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                // A frame can arrive before the window has its size (a
                // fullscreen request on Wayland answers a frame late), so
                // never go negative.
                ui.set_width((ui.available_width() - reserved).max(0.0));
                text(ui);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), control);
        });
    }
    let row = Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.cursor().top())
        .expand2(vec2(8.0, 3.0));
    let lit = super::kit::motion::toward(
        ui.ctx(),
        ui.id().with(("setting-row-light", label)),
        super::pointer_over(ui, row),
        super::kit::motion::FEEDBACK,
    );
    if lit > 0.0 {
        ui.painter().set(
            light,
            egui::epaint::RectShape::filled(
                row,
                CornerRadius::same(8),
                palette.surface_hover.gamma_multiply(0.7 * lit),
            ),
        );
    }
    ui.add_space(10.0);
}

/// A labelled text field: the caption sits above the box.
pub fn labeled_field(
    ui: &mut Ui,
    palette: &Palette,
    locale: Locale,
    label: &str,
    value: &mut String,
    hint: &str,
    password: bool,
) -> egui::Response {
    let response = ui
        .vertical(|ui| {
            theme::text(ui, label, theme::medium(13.0), palette.text);
            ui.add_space(6.0);
            Frame::new()
                .fill(palette.surface)
                .stroke(theme::field_stroke(palette))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    text_edit(
                        ui,
                        locale,
                        egui::TextEdit::singleline(value)
                            .hint_text(egui::RichText::new(hint).color(palette.dim))
                            .font(theme::regular(14.0))
                            .password(password)
                            .frame(egui::Frame::NONE)
                            .desired_width(ui.available_width()),
                    )
                })
                .inner
        })
        .inner;
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(label));
    response
}

/// Host, port, username, and password in two columns.
pub fn proxy_manual_form(
    ui: &mut Ui,
    palette: &Palette,
    locale: Locale,
    host: &mut String,
    port: &mut String,
    username: &mut String,
    password: &mut String,
) -> bool {
    let mut changed = false;
    let mut address_changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let half = ((ui.available_width() - 12.0) / 2.0).max(80.0);
        ui.vertical(|ui| {
            ui.set_width(half);
            if labeled_field(
                ui,
                palette,
                locale,
                &gettext(locale, "Host"),
                host,
                "127.0.0.1",
                false,
            )
            .changed()
            {
                changed = true;
                address_changed = true;
            }
        });
        ui.vertical(|ui| {
            ui.set_width(half);
            if labeled_field(
                ui,
                palette,
                locale,
                &gettext(locale, "Port"),
                port,
                "1080",
                false,
            )
            .changed()
            {
                changed = true;
                address_changed = true;
            }
        });
    });
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let half = ((ui.available_width() - 12.0) / 2.0).max(80.0);
        ui.vertical(|ui| {
            ui.set_width(half);
            let label = gettext(locale, "Username");
            if labeled_field(ui, palette, locale, &label, username, &label, false).changed() {
                changed = true;
                address_changed = true;
            }
        });
        ui.vertical(|ui| {
            ui.set_width(half);
            if address_changed {
                password.clear();
            }
            let label = gettext(locale, "Password");
            if labeled_field(ui, palette, locale, &label, password, &label, true).changed() {
                changed = true;
            }
        });
    });
    changed
}

pub fn proxy_scope_note(
    ui: &mut Ui,
    palette: &Palette,
    locale: Locale,
    mode: crate::settings::ProxyMode,
) {
    let note = match mode {
        crate::settings::ProxyMode::Http => gettext(
            locale,
            "Proxy login applies to Web requests. Local playback uses this proxy only without a login.",
        ),
        crate::settings::ProxyMode::Socks => gettext(
            locale,
            "Spotify hostnames are resolved by the proxy. Local playback connects directly.",
        ),
        crate::settings::ProxyMode::Off | crate::settings::ProxyMode::System => return,
    };
    ui.add(
        egui::Label::new(
            egui::RichText::new(note)
                .font(theme::regular(13.0))
                .color(palette.secondary),
        )
        .wrap(),
    );
}

#[cfg(test)]
mod playing_cover_tests {
    use super::*;

    /// The last song's cover stands in for the next one's only right after
    /// the change: not for a song without art, not after a gap, and not for
    /// good when the new cover cannot be had.
    #[test]
    fn the_last_songs_cover_stands_in_only_for_a_moment() {
        let shown = ShownCover {
            url: std::sync::Arc::from("https://i.scdn.co/image/a"),
            seen: 10.0,
        };
        let next = Some("https://i.scdn.co/image/c");
        assert_eq!(
            stand_in(Some(&shown), next, 10.5).as_deref(),
            Some("https://i.scdn.co/image/a")
        );
        assert_eq!(
            stand_in(Some(&shown), None, 10.5),
            None,
            "a song without art"
        );
        assert_eq!(
            stand_in(Some(&shown), Some("https://i.scdn.co/image/a"), 10.5),
            None
        );
        assert_eq!(
            stand_in(Some(&shown), next, 10.0 + PLAYING_COVER_HOLD),
            None,
            "too late"
        );
        assert_eq!(stand_in(None, next, 10.5), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The entrance runs top to bottom over the same time on any screen: the
    /// last row of a tall window waits as long as the last row of a short one,
    /// and however many rows that takes, each waits longer than the one above.
    #[test]
    fn the_row_entrance_reaches_the_foot_of_any_window() {
        for height in [600.0, 1000.0, 1440.0, 2400.0] {
            let clip = Rect::from_min_size(pos2(0.0, 40.0), vec2(1000.0, height));
            assert_eq!(entrance_delay(clip.top(), clip), 0.0);
            assert_eq!(entrance_delay(clip.bottom(), clip), ENTRANCE_WAVE);
            let mut last = -1.0;
            let mut y = clip.top();
            while y < clip.bottom() {
                let delay = entrance_delay(y, clip);
                assert!(delay > last, "row at {y} of {height}");
                last = delay;
                y += theme::ROW_HEIGHT;
            }
        }
    }
    use crate::app::{App, AppOptions};
    use crate::model::{Action, Page};
    use crate::paths::AppDirs;
    use crate::settings::Settings;

    #[test]
    fn soundcloud_errors_offer_recovery_without_transport_details() {
        for (raw, expected) in [
            (
                "SoundCloud request failed (HTTP 503)",
                "SoundCloud could not complete this request. Try again.",
            ),
            (
                "SoundCloud request failed (HTTP 401)",
                "SoundCloud could not complete this request. Try again.",
            ),
            (
                "Could not add SoundCloud playlist: SoundCloud request failed (HTTP 404)",
                "This SoundCloud item is unavailable.",
            ),
            (
                "SoundCloud is rate limiting requests; try again after 3600s",
                "SoundCloud is busy. Try again later.",
            ),
            (
                "SoundCloud network error: dns error with private diagnostics",
                "SoundCloud could not be reached. Try again.",
            ),
            (
                "Your SoundCloud session expired. Reconnect SoundCloud with a current oauth_token cookie.",
                "Your SoundCloud session expired. Reconnect SoundCloud.",
            ),
        ] {
            assert_eq!(sanitize_error_message(raw, Locale::English), expected);
        }
    }

    #[test]
    fn preview_labels_require_soundcloud_and_preview_metadata() {
        for palette in [Palette::dark(), Palette::light()] {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            for (uri, preview_only, expected) in [
                ("soundcloud:track:1", true, true),
                ("soundcloud:track:1", false, false),
                ("spotify:track:1", true, false),
            ] {
                let track = Track {
                    uri: uri.into(),
                    preview_only,
                    ..Default::default()
                };
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    track_source_badges(ui, &palette, Locale::English, &track);
                });
                output.textures_delta.clear();
                assert_eq!(
                    output.shapes.iter().any(|shape| matches!(&shape.shape,
                    egui::Shape::Text(text) if text.galley.text() == "Preview only")),
                    expected
                );
            }
        }
    }

    #[test]
    fn editing_a_proxy_endpoint_clears_its_password_but_password_entry_is_preserved() {
        for label in ["Host", "Port", "Username", "Password"] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            theme::install(&ctx);
            let mut fields = [
                "127.0.0.1".to_string(),
                "8080".into(),
                "dummy-user".into(),
                "dummy-password".into(),
            ];
            let mut frame = |events| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(600.0, 400.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let [host, port, username, password] = &mut fields;
                        proxy_manual_form(
                            ui,
                            &Palette::dark(),
                            Locale::English,
                            host,
                            port,
                            username,
                            password,
                        );
                    },
                );
                output.textures_delta.clear();
                output
            };
            let tree = frame(vec![]).platform_output.accesskit_update.unwrap();
            let target = tree
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.label() == Some(label)
                        && matches!(
                            node.role(),
                            egui::accesskit::Role::TextInput | egui::accesskit::Role::PasswordInput
                        )
                })
                .expect("labeled proxy field")
                .0;
            frame(vec![egui::Event::AccessKitActionRequest(
                egui::accesskit::ActionRequest {
                    target_tree: egui::accesskit::TreeId::ROOT,
                    target_node: target,
                    action: egui::accesskit::Action::Focus,
                    data: None,
                },
            )]);
            frame(vec![egui::Event::Text("x".into())]);
            if label == "Password" {
                assert!(fields[3].contains("dummy-password"));
                assert!(fields[3].contains('x'));
            } else {
                assert!(
                    fields[3].is_empty(),
                    "{label} must clear the previous endpoint's password"
                );
            }
        }
    }

    struct TextMenu {
        ctx: egui::Context,
        text: String,
        multiline: bool,
        response: Option<egui::Response>,
    }

    impl TextMenu {
        fn new(multiline: bool) -> Self {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            theme::install(&ctx);
            let mut menu = Self {
                ctx,
                text: "Björk 音楽".into(),
                multiline,
                response: None,
            };
            menu.frame(vec![]);
            menu
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let mut output = self.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 400.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    self.response = Some(if self.multiline {
                        text_edit(
                            ui,
                            Locale::English,
                            egui::TextEdit::multiline(&mut self.text).id_source("edit"),
                        )
                    } else {
                        search_field(
                            ui,
                            &Palette::dark(),
                            Locale::English,
                            egui::Id::new("edit"),
                            &mut self.text,
                            "Search",
                            300.0,
                        )
                    });
                },
            );
            output.textures_delta.clear();
            output
        }

        fn select(&mut self, start: usize, end: usize) {
            self.response.as_ref().unwrap().request_focus();
            self.frame(vec![]);
            let response = self.response.as_ref().unwrap();
            let mut state = egui::TextEdit::load_state(&self.ctx, response.id).unwrap();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(start),
                    egui::text::CCursor::new(end),
                )));
            state.store(&self.ctx, response.id);
            response.request_focus();
            self.frame(vec![]);
        }

        fn open(&mut self) -> egui::accesskit::TreeUpdate {
            let pos = self.response.as_ref().unwrap().rect.center();
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
            self.frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            self.frame(vec![]).platform_output.accesskit_update.unwrap()
        }

        fn choose(&mut self, label: &str) -> egui::FullOutput {
            let tree = self.open();
            let (target, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label))
                .expect(label);
            assert!(!node.is_disabled(), "{label} is disabled");
            self.frame(vec![egui::Event::AccessKitActionRequest(
                egui::accesskit::ActionRequest {
                    target_tree: egui::accesskit::TreeId::ROOT,
                    target_node: *target,
                    action: egui::accesskit::Action::Click,
                    data: None,
                },
            )])
        }
    }

    #[test]
    fn text_menu_preserves_selection_and_uses_native_clipboard_events() {
        for multiline in [false, true] {
            let mut menu = TextMenu::new(multiline);
            menu.select(6, 8);
            let output = menu.choose("Copy");
            assert!(
                output.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&egui::ViewportCommand::RequestCopy)
            );
            // The native integration delivers these events after reading the
            // clipboard. Keep tests independent of the user's real clipboard.
            let output = menu.frame(vec![egui::Event::Copy]);
            assert!(
                output
                    .platform_output
                    .commands
                    .contains(&egui::OutputCommand::CopyText("音楽".into()))
            );
            assert_eq!(menu.text, "Björk 音楽");

            let output = menu.choose("Cut");
            assert!(
                output.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&egui::ViewportCommand::RequestCut)
            );
            menu.frame(vec![egui::Event::Cut]);
            assert_eq!(menu.text, "Björk ");
            assert!(menu.response.as_ref().unwrap().changed());

            menu.frame(vec![egui::Event::Key {
                key: egui::Key::Z,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }]);
            assert_eq!(menu.text, "Björk 音楽", "menu edits keep keyboard undo");

            menu.select(0, 5);
            let output = menu.choose("Paste");
            assert!(
                output.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&egui::ViewportCommand::RequestPaste)
            );
            menu.frame(vec![egui::Event::Paste("新しい".into())]);
            assert_eq!(menu.text, "新しい 音楽");
            assert!(menu.response.as_ref().unwrap().changed());

            menu.choose("Select all");
            menu.frame(vec![egui::Event::Text("replacement".into())]);
            assert_eq!(menu.text, "replacement");
            assert!(menu.response.as_ref().unwrap().has_focus());
        }
    }

    #[test]
    fn text_menu_disables_cut_and_copy_without_a_selection() {
        let mut menu = TextMenu::new(false);
        menu.select(2, 2);
        let tree = menu.open();
        for label in ["Cut", "Copy"] {
            let (_, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label))
                .unwrap();
            assert!(node.is_disabled(), "{label} needs a selection");
        }
    }

    /// The clear button sits on the search pill's midline. The button
    /// allocates its glyph plus [`theme::ICON_BUTTON_PAD`] on every side,
    /// so the box handed to it must be that wide: in a tighter one egui
    /// clamps the centered layout to the box's top edge and the glyph
    /// lands below the midline.
    #[test]
    fn the_clear_button_sits_on_the_search_pill_midline() {
        use egui::accesskit::Role;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::install(&ctx);
        let mut text = "michael".to_string();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 400.0))),
                ..Default::default()
            },
            |ui| {
                search_field(
                    ui,
                    &Palette::dark(),
                    Locale::English,
                    egui::Id::new("clear-midline"),
                    &mut text,
                    "Search",
                    300.0,
                );
            },
        );
        output.textures_delta.clear();
        let tree = output
            .platform_output
            .accesskit_update
            .expect("screen-reader tree");
        let midline = |label: &str, role: Role| {
            let bounds = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label) && node.role() == role)
                .unwrap_or_else(|| panic!("missing {label:?} {role:?}"))
                .1
                .bounds()
                .expect("bounds");
            (bounds.y0 + bounds.y1) / 2.0
        };
        let field = midline("Search", Role::TextInput);
        let clear = midline("Clear", Role::Button);
        assert!(
            (field - clear).abs() < 0.6,
            "the clear button must sit on the search pill's midline: got {clear}, expected {field}"
        );
    }

    #[test]
    fn soundcloud_set_picker_selects_spotify_and_mixed_destinations() {
        for mixed in [false, true] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            theme::install(&ctx);
            let mut app = test_app();
            app.user = Some(User {
                id: "me".into(),
                ..Default::default()
            });
            app.library.playlists = crate::model::Loadable::Loaded(vec![Playlist {
                id: "spotify-destination".into(),
                name: "Spotify target".into(),
                collaborative: true,
                ..Default::default()
            }]);
            let id = app
                .mixed_playlists
                .create("Mixed target".into(), String::new());
            let mut query = if mixed { "Mixed" } else { "Spotify" }.to_string();
            let mut frame = |events| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(600.0, 500.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        playlist_picker_source(
                            ui,
                            &mut app,
                            &[],
                            &mut query,
                            Some("soundcloud:playlist:7"),
                            None,
                        );
                    },
                );
                output.textures_delta.clear();
                output.platform_output.accesskit_update.unwrap()
            };
            let tree = frame(vec![]);
            let label = if mixed {
                "Mixed target (Mixed)"
            } else {
                "Spotify target"
            };
            assert!(
                !tree
                    .nodes
                    .iter()
                    .any(|(_, node)| node.label() == Some("New playlist"))
            );
            let (node, _) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label))
                .expect("filtered destination");
            frame(vec![egui::Event::AccessKitActionRequest(
                egui::accesskit::ActionRequest {
                    target_tree: egui::accesskit::TreeId::ROOT,
                    target_node: *node,
                    action: egui::accesskit::Action::Click,
                    data: None,
                },
            )]);
            assert!(
                matches!(app.actions.as_slice(), [Action::AddSoundCloudPlaylist { uri, playlist_id, .. }]
                if uri == "soundcloud:playlist:7" && *playlist_id == if mixed { format!("spotifast:playlist:{id}") } else { "spotify-destination".into() })
            );
            app.backend.shutdown();
        }
    }

    #[test]
    fn download_menu_is_disabled_without_a_helper_and_emits_track_and_selection_actions() {
        let mut app = test_app();
        app.backend.set_offline(true);
        let songs = [song("spotify:track:first"), song("spotify:track:second")];
        for (available, selection) in [(false, false), (true, false), (true, true)] {
            app.downloads.available = available;
            app.actions.clear();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            theme::install(&ctx);
            let mut frame = |events| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        if selection {
                            picked_menu(ui, &mut app, &songs, &[], None);
                        } else {
                            item_menu(ui, &mut app, &songs[0], None, None);
                        }
                    },
                );
                output.textures_delta.clear();
                output
            };
            let tree = frame(vec![]).platform_output.accesskit_update.unwrap();
            let (target, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some("Download"))
                .unwrap();
            assert_eq!(node.is_disabled(), !available);
            frame(vec![egui::Event::AccessKitActionRequest(
                egui::accesskit::ActionRequest {
                    target_tree: egui::accesskit::TreeId::ROOT,
                    target_node: *target,
                    action: egui::accesskit::Action::Click,
                    data: None,
                },
            )]);
            if available {
                assert!(matches!(app.actions.as_slice(), [Action::Download(items)]
                    if items.len() == if selection {2} else {1}));
            } else {
                assert!(app.actions.is_empty());
            }
        }
        app.backend.shutdown();
    }

    #[test]
    fn only_album_playlist_and_soundcloud_set_menus_offer_download_all() {
        let mut app = test_app();
        app.backend.set_offline(true);
        app.downloads.available = true;
        for (uri, offered) in [
            ("spotify:album:album", true),
            ("spotify:playlist:list", true),
            ("soundcloud:playlist:12", true),
            ("soundcloud:user:12", false),
            ("spotify:artist:artist", false),
            ("spotify:show:show", false),
        ] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            theme::install(&ctx);
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                context_menu_items(ui, &mut app, uri, "Collection", None);
            });
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.unwrap();
            assert_eq!(
                tree.nodes
                    .iter()
                    .any(|(_, node)| node.label() == Some("Download all")),
                offered,
                "{uri}"
            );
        }
        app.backend.shutdown();
    }

    #[test]
    fn soundcloud_row_menu_omits_spotify_actions_and_names_its_service() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::install(&ctx);
        let mut app = test_app();
        let mut track = Track {
            uri: "soundcloud:track:123".into(),
            name: "SoundCloud song".into(),
            artists: vec![ArtistRef {
                id: Some("123".into()),
                name: "Uploader".into(),
                uri: Some("soundcloud:user:123".into()),
            }],
            album: Some(Album {
                id: "123".into(),
                uri: "soundcloud:playlist:123".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        track.external_urls.spotify = Some("https://soundcloud.com/u/song".into());
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            item_menu(
                ui,
                &mut app,
                &PlayableItem::Track(track.clone()),
                None,
                None,
            );
        });
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.unwrap();
        let labels: Vec<_> = tree
            .nodes
            .iter()
            .filter_map(|(_, node)| node.label())
            .collect();
        for expected in [
            "Copy SoundCloud link",
            "Open on SoundCloud",
            "Go to profile",
            "Repost (connect a SoundCloud session)",
        ] {
            assert!(labels.contains(&expected), "missing {expected}: {labels:?}");
        }
        for absent in [
            "Save to Liked Songs",
            "Remove from Liked Songs",
            "Go to album",
            "Go to song radio",
            "Copy link",
            "Open in Spotify",
        ] {
            assert!(!labels.contains(&absent), "unexpected {absent}");
        }
        app.backend.shutdown();
    }

    #[test]
    fn soundcloud_context_menus_never_offer_spotify_library_or_radio() {
        let mut app = test_app();
        for uri in ["soundcloud:user:123", "soundcloud:playlist:123"] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            theme::install(&ctx);
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                context_menu_items(ui, &mut app, uri, "SoundCloud", None);
            });
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.unwrap();
            let labels: Vec<_> = tree
                .nodes
                .iter()
                .filter_map(|(_, node)| node.label())
                .collect();
            assert!(labels.contains(&"Open on SoundCloud"));
            assert_eq!(
                labels.contains(&"Add to playlist"),
                uri.starts_with("soundcloud:playlist:")
            );
            assert_eq!(
                labels.contains(&"Repost (connect a SoundCloud session)"),
                uri.starts_with("soundcloud:playlist:")
            );
            for absent in [
                "Follow",
                "Add to Your Library",
                "Edit details",
                "Go to artist radio",
                "Go to playlist radio",
                "Copy link",
                "Open in Spotify",
            ] {
                assert!(!labels.contains(&absent), "unexpected {absent} for {uri}");
            }
        }
        app.backend.shutdown();
    }

    /// An app whose library has the Spotify playlists `ids`, all editable.
    fn checklist_app(ids: &[&str]) -> App {
        let mut app = test_app();
        app.backend.set_offline(true);
        app.user = Some(User {
            id: "me".into(),
            ..Default::default()
        });
        app.library.playlists = crate::model::Loadable::Loaded(
            ids.iter()
                .map(|id| Playlist {
                    id: (*id).into(),
                    name: format!("Playlist {id}"),
                    collaborative: true,
                    ..Default::default()
                })
                .collect(),
        );
        app
    }

    /// A Spotify playlist page holding `uris`, read through or only begun.
    fn read_page(app: &mut App, id: &str, uris: &[&str], complete: bool) {
        app.playlist_pages.insert(
            id.into(),
            crate::model::PlaylistPage {
                items: crate::model::PagedList {
                    items: uris
                        .iter()
                        .map(|uri| PlaylistItem {
                            item: Some(song(uri)),
                            ..Default::default()
                        })
                        .collect(),
                    total: Some(if complete { uris.len() as u32 } else { 500 }),
                    next_offset: (!complete).then_some(uris.len() as u32),
                    loaded_once: true,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
    }

    /// Draws the heart's checklist for `item`, and returns its screen-reader
    /// tree.
    fn draw_checklist(
        ctx: &egui::Context,
        app: &mut App,
        item: &PlayableItem,
        checks: &mut PlaylistChecks,
        events: Vec<egui::Event>,
    ) -> egui::accesskit::TreeUpdate {
        let mut query = String::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 700.0))),
                events,
                ..Default::default()
            },
            |ui| {
                playlist_picker(
                    ui,
                    app,
                    std::slice::from_ref(item),
                    &mut query,
                    Some(&mut *checks),
                );
            },
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.unwrap()
    }

    fn checkbox<'a>(
        tree: &'a egui::accesskit::TreeUpdate,
        label: &str,
    ) -> Option<(egui::accesskit::NodeId, &'a egui::accesskit::Node)> {
        tree.nodes
            .iter()
            .find(|(_, node)| {
                node.label() == Some(label) && node.role() == egui::accesskit::Role::CheckBox
            })
            .map(|(id, node)| (*id, node))
    }

    fn click(node: egui::accesskit::NodeId) -> Vec<egui::Event> {
        vec![egui::Event::AccessKitActionRequest(
            egui::accesskit::ActionRequest {
                target_tree: egui::accesskit::TreeId::ROOT,
                target_node: node,
                action: egui::accesskit::Action::Click,
                data: None,
            },
        )]
    }

    /// YouTube and shared songs keep their one-click heart, so they have no
    /// like row; a SoundCloud song's is SoundCloud Likes.
    #[test]
    fn a_youtube_song_has_no_liked_row() {
        use egui::accesskit::Toggled;
        let mut app = checklist_app(&["p"]);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::install(&ctx);
        for uri in [
            "youtube:video:dQw4w9WgXcQ",
            "encore:song:01234567-89ab-cdef-0123-456789abcdef",
        ] {
            let item = song(uri);
            let mut checks = PlaylistChecks::new(&app, &item);
            assert_eq!(checks.liked, None, "{uri}");
            draw_checklist(&ctx, &mut app, &item, &mut checks, vec![]);
            let tree = draw_checklist(&ctx, &mut app, &item, &mut checks, vec![]);
            for label in ["Liked Songs", "SoundCloud Likes"] {
                assert!(checkbox(&tree, label).is_none(), "{uri} has no {label}");
            }
        }

        let item = song("soundcloud:track:7");
        let mut checks = PlaylistChecks::new(&app, &item);
        assert_eq!(checks.liked, Some(true));
        draw_checklist(&ctx, &mut app, &item, &mut checks, vec![]);
        let tree = draw_checklist(&ctx, &mut app, &item, &mut checks, vec![]);
        assert!(checkbox(&tree, "Liked Songs").is_none());
        let (likes, node) = checkbox(&tree, "SoundCloud Likes").expect("SoundCloud Likes row");
        assert_eq!(node.toggled(), Some(Toggled::True));
        draw_checklist(&ctx, &mut app, &item, &mut checks, click(likes));
        assert_eq!(checks.liked, Some(false), "a click unchecks it");
        assert!(app.actions.is_empty(), "nothing happens before Done");
        assert!(matches!(
            checks.changes(&item, &app.editable_playlists()),
            Some(Action::UpdatePlaylists { unlike: true, ref add, ref remove, .. })
                if add.is_empty() && remove.is_empty()
        ));

        let item = song("spotify:track:honey");
        let checks = PlaylistChecks::new(&app, &item);
        assert_eq!(checks.liked, Some(true));
        assert!(checks.changes(&item, &app.editable_playlists()).is_none());
        app.backend.shutdown();
    }

    /// A mixed playlist is on this computer in full, so its mark is always
    /// certain and follows the exact song.
    #[test]
    fn a_mixed_playlist_check_is_exact() {
        use egui::accesskit::Toggled;
        let mut app = checklist_app(&[]);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::install(&ctx);
        let track = |uri: &str| Track {
            uri: uri.into(),
            name: "Honey".into(),
            ..Default::default()
        };
        let holding = app.mixed_playlists.create("Holding".into(), String::new());
        app.mixed_playlists
            .get_mut(&holding)
            .unwrap()
            .add_tracks(&[track("spotify:track:honey")], None);
        let lookalike = app
            .mixed_playlists
            .create("Lookalike".into(), String::new());
        app.mixed_playlists
            .get_mut(&lookalike)
            .unwrap()
            .add_tracks(&[track("soundcloud:track:9")], None);
        let empty = app.mixed_playlists.create("Empty".into(), String::new());
        let uri = |id: &str| format!("{}{id}", crate::mixed_playlists::PLAYLIST_PREFIX);

        let item = song("spotify:track:honey");
        let mut checks = PlaylistChecks::new(&app, &item);

        assert_eq!(checks.mark(&uri(&holding)), Mark::Checked);
        assert_eq!(checks.mark(&uri(&lookalike)), Mark::Unchecked);
        assert_eq!(checks.mark(&uri(&empty)), Mark::Unchecked);

        draw_checklist(&ctx, &mut app, &item, &mut checks, vec![]);
        let tree = draw_checklist(&ctx, &mut app, &item, &mut checks, vec![]);
        let (row, node) = checkbox(&tree, "Empty (Mixed)").expect("mixed row");
        assert_eq!(node.toggled(), Some(Toggled::False));
        draw_checklist(&ctx, &mut app, &item, &mut checks, click(row));
        let (row, _) = checkbox(&tree, "Holding (Mixed)").expect("mixed row");
        draw_checklist(&ctx, &mut app, &item, &mut checks, click(row));
        assert!(app.actions.is_empty(), "a check only changes the list");
        assert_eq!(checks.mark(&uri(&empty)), Mark::Checked);
        assert_eq!(checks.mark(&uri(&holding)), Mark::Unchecked);
        let Some(Action::UpdatePlaylists {
            unlike,
            add,
            remove,
            ..
        }) = checks.changes(&item, &app.editable_playlists())
        else {
            panic!("Done has changes");
        };
        assert!(!unlike);
        assert_eq!(add, [(uri(&empty), "Empty (Mixed)".to_owned())]);
        assert_eq!(remove, [uri(&holding)]);
        app.backend.shutdown();
    }

    /// A SoundCloud or YouTube song in a Spotify playlist lives in this
    /// computer's additions to it, which are always here in full, so its
    /// mark is certain even for a playlist never opened.
    #[test]
    fn an_outside_spotify_song_in_a_spotify_playlist_is_exact() {
        let mut app = checklist_app(&["holding", "unopened", "partial"]);
        let outside = Track {
            uri: "soundcloud:track:7".into(),
            ..Default::default()
        };
        app.playlist_overlay.get_mut("holding").entries.push(
            crate::playlist_overlay::OverlayEntry {
                entry: crate::mixed_playlists::Entry::new(&outside),
                ..Default::default()
            },
        );
        read_page(&mut app, "partial", &["spotify:track:other"], false);

        let checks = PlaylistChecks::new(&app, &PlayableItem::Track(outside));

        assert_eq!(checks.mark("holding"), Mark::Checked);
        assert_eq!(checks.mark("unopened"), Mark::Unchecked);
        assert_eq!(checks.mark("partial"), Mark::Unchecked);
        app.backend.shutdown();
    }

    /// A Spotify song is known to be missing from a Spotify playlist only
    /// once its page is read through. Before that its mark is unknown: a
    /// check adds the song, and nothing is taken out.
    #[test]
    fn a_partly_read_spotify_playlist_is_unknown() {
        use egui::accesskit::Toggled;
        let mut app = checklist_app(&["begun", "found", "read", "unopened"]);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::install(&ctx);
        let uri = "spotify:track:honey";
        read_page(&mut app, "begun", &["spotify:track:other"], false);
        read_page(&mut app, "found", &[uri], false);
        read_page(&mut app, "read", &["spotify:track:other"], true);
        let item = song(uri);

        let mut checks = PlaylistChecks::new(&app, &item);

        assert_eq!(checks.mark("begun"), Mark::Unknown);
        assert_eq!(checks.mark("unopened"), Mark::Unknown);
        assert_eq!(
            checks.mark("found"),
            Mark::Checked,
            "a found song is certain"
        );
        assert_eq!(checks.mark("read"), Mark::Unchecked);
        draw_checklist(&ctx, &mut app, &item, &mut checks, vec![]);
        let tree = draw_checklist(&ctx, &mut app, &item, &mut checks, vec![]);
        let (begun, node) = checkbox(&tree, "Playlist begun").expect("unread row");
        assert_eq!(node.toggled(), Some(Toggled::Mixed));
        let (_, liked) = checkbox(&tree, "Liked Songs").expect("Liked Songs row");
        assert_eq!(liked.toggled(), Some(Toggled::True));

        draw_checklist(&ctx, &mut app, &item, &mut checks, click(begun));
        assert_eq!(checks.mark("begun"), Mark::Checked);
        let Some(Action::UpdatePlaylists { add, remove, .. }) =
            checks.changes(&item, &app.editable_playlists())
        else {
            panic!("a check on an unread playlist adds to it");
        };
        assert_eq!(add, [("begun".to_owned(), "Playlist begun".to_owned())]);
        assert!(remove.is_empty());

        checks.toggle("begun");
        assert_eq!(
            checks.mark("begun"),
            Mark::Unknown,
            "unchecked, it is unknown again"
        );
        assert!(checks.changes(&item, &app.editable_playlists()).is_none());
        app.backend.shutdown();
    }

    fn test_app() -> App {
        let root = crate::test_dirs::temp_dir().join(format!(
            "spotifast-virtual-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        App::new(
            &crate::backend::Waker::default(),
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
        )
    }

    fn run_on(
        ctx: &egui::Context,
        size: Vec2,
        clip: Rect,
        events: Vec<egui::Event>,
        mut f: impl FnMut(&mut Ui),
    ) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_clip_rect(clip);
            f(ui);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn thin_slider_responds_on_press_and_commits_without_movement() {
        for enabled in [true, false] {
            let ctx = egui::Context::default();
            let id = egui::Id::new("press-slider");
            let size = vec2(300.0, 100.0);
            let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
            let frame = |events| {
                let mut event = SliderEvent::None;
                run_on(&ctx, size, clip, events, |ui| {
                    ui.add_enabled_ui(enabled, |ui| {
                        event =
                            thin_slider(ui, &Palette::dark(), id, "Volume", 0.2, 100.0, Some(0.05));
                    });
                });
                event
            };
            frame(Vec::new());
            let rect = ctx.read_response(id).unwrap().rect;
            let pos = pos2(rect.left() + rect.width() * 0.75, rect.center().y);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let pressed = frame(vec![egui::Event::PointerMoved(pos), button(true)]);
            if enabled {
                assert!(
                    matches!(pressed, SliderEvent::Dragging(v) if (v - 0.75).abs() < 0.001),
                    "the initial press must preview volume without any mouse movement"
                );
            } else {
                assert!(matches!(pressed, SliderEvent::None));
            }
            let released = frame(vec![button(false)]);
            if enabled {
                assert!(matches!(released, SliderEvent::Committed(v) if (v - 0.75).abs() < 0.001));
                assert!(ctx.data(|data| data.get_temp::<f32>(id)).is_none());
                // A quick click can arrive entirely within one frame.
                let clicked = frame(vec![button(true), button(false)]);
                assert!(matches!(clicked, SliderEvent::Committed(v) if (v - 0.75).abs() < 0.001));
            } else {
                assert!(matches!(released, SliderEvent::None));
            }
        }
    }
    fn run(size: Vec2, clip: Rect, events: Vec<egui::Event>, f: impl FnMut(&mut Ui)) {
        run_on(&egui::Context::default(), size, clip, events, f);
    }

    #[test]
    fn virtual_rows_only_build_visible_indices() {
        let mut painted = Vec::new();
        let size = vec2(400.0, 240.0);
        let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
        run(size, clip, Vec::new(), |ui| {
            virtual_rows(ui, 10_000, 40.0, |_, index| painted.push(index));
        });
        assert!(
            painted.len() < 20,
            "a long list must not build every row: {} painted",
            painted.len()
        );
        assert!(!painted.is_empty());
        assert_eq!(painted[0], 0);
        assert!(
            painted.windows(2).all(|pair| pair[1] == pair[0] + 1),
            "visible indices must be consecutive"
        );
    }

    #[test]
    fn virtual_rows_keep_full_height_when_scrolled() {
        let mut painted = Vec::new();
        let mut span = 0.0;
        let size = vec2(400.0, 800.0);
        let clip = Rect::from_min_max(pos2(0.0, 400.0), pos2(400.0, 600.0));
        run(size, clip, Vec::new(), |ui| {
            let start = ui.cursor().top();
            virtual_rows(ui, 10_000, 40.0, |ui, index| {
                painted.push(index);
                ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
            });
            span = ui.cursor().top() - start;
        });
        assert!(
            (span - 10_000.0 * 40.0).abs() < 1.0,
            "scroll height must match the full list, got {span}"
        );
        assert!(
            painted.first().copied().unwrap_or(0) >= 8,
            "rows above the clip must be skipped: {painted:?}"
        );
        assert!(
            painted.last().copied().unwrap_or(0) < 20,
            "rows below the clip must be skipped: {painted:?}"
        );
        assert!(painted.len() < 20);
    }

    #[test]
    fn a_click_on_a_visible_virtual_row_still_fires() {
        let ctx = egui::Context::default();
        let size = vec2(400.0, 240.0);
        let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
        let mut row0 = Rect::NOTHING;
        run_on(&ctx, size, clip, Vec::new(), |ui| {
            virtual_rows(ui, 500, 40.0, |ui, index| {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                if index == 0 {
                    row0 = rect;
                }
            });
        });
        let pos = row0.center();
        let mut clicked = None;
        let events = vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        run_on(&ctx, size, clip, events, |ui| {
            virtual_rows(ui, 500, 40.0, |ui, index| {
                let (_, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                if response.clicked() {
                    clicked = Some(index);
                }
            });
        });
        assert_eq!(clicked, Some(0));
    }

    #[test]
    fn load_more_asks_when_the_list_end_is_near() {
        let mut app = test_app();
        let size = vec2(400.0, 800.0);
        let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
        run(size, clip, Vec::new(), |ui| {
            virtual_rows(ui, 5, 40.0, |ui, _| {
                ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
            });
            load_more_when_near_end(ui, &mut app, Page::Albums, true);
        });
        assert!(
            app.actions
                .iter()
                .any(|action| matches!(action, Action::LoadMore(Page::Albums))),
            "a short list must request the next page: {:?}",
            app.actions
        );
    }

    #[test]
    fn load_more_waits_until_a_long_list_is_near_the_end() {
        let mut app = test_app();
        let size = vec2(400.0, 200.0);
        let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
        run(size, clip, Vec::new(), |ui| {
            virtual_rows(ui, 10_000, 40.0, |_, _| {});
            load_more_when_near_end(ui, &mut app, Page::Albums, true);
        });
        assert!(
            app.actions.is_empty(),
            "the top of a long list must not page: {:?}",
            app.actions
        );

        run(
            size,
            Rect::from_min_max(pos2(0.0, 399_200.0), pos2(400.0, 400_000.0)),
            Vec::new(),
            |ui| {
                virtual_rows(ui, 10_000, 40.0, |_, _| {});
                load_more_when_near_end(ui, &mut app, Page::Albums, true);
            },
        );
        assert!(
            app.actions
                .iter()
                .any(|action| matches!(action, Action::LoadMore(Page::Albums))),
            "scrolling near the end must page: {:?}",
            app.actions
        );
    }

    #[test]
    fn virtual_rows_keep_the_gap_a_for_loop_would() {
        let size = vec2(400.0, 800.0);
        let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
        let mut loop_span = 0.0;
        let mut virt_span = 0.0;
        run(size, clip, Vec::new(), |ui| {
            let start = ui.cursor().top();
            for _ in 0..8 {
                ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
            }
            loop_span = ui.cursor().top() - start;
        });
        run(size, clip, Vec::new(), |ui| {
            let start = ui.cursor().top();
            let gap = ui.spacing().item_spacing.y;
            virtual_rows(ui, 8, 40.0 + gap, |ui, _| {
                let width = ui.available_width();
                ui.allocate_exact_size(vec2(width, 40.0), Sense::hover());
                ui.allocate_space(vec2(width, gap));
            });
            virt_span = ui.cursor().top() - start;
        });
        assert!(
            loop_span > 8.0 * 40.0,
            "a for-loop keeps item spacing: {loop_span}"
        );
        assert!(
            (loop_span - virt_span).abs() < 1.0,
            "playing-next style virtual rows must keep that spacing: loop={loop_span} virtual={virt_span}"
        );
    }

    #[test]
    fn virtual_wrapped_cards_keep_widget_ids_when_the_first_row_changes() {
        use std::collections::HashMap;
        let ctx = egui::Context::default();
        let size = vec2(400.0, 800.0);
        let mut top_ids = HashMap::new();
        run_on(
            &ctx,
            size,
            Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 220.0)),
            Vec::new(),
            |ui| {
                virtual_wrapped_cards(ui, 40, 180.0, |ui, index| {
                    let response = ui.button(format!("Card {index}"));
                    top_ids.insert(index, response.id);
                });
            },
        );
        let mut scrolled_ids = HashMap::new();
        run_on(
            &ctx,
            size,
            Rect::from_min_max(pos2(0.0, 400.0), pos2(400.0, 620.0)),
            Vec::new(),
            |ui| {
                virtual_wrapped_cards(ui, 40, 180.0, |ui, index| {
                    let response = ui.button(format!("Card {index}"));
                    scrolled_ids.insert(index, response.id);
                });
            },
        );
        let shared = top_ids
            .keys()
            .find(|index| scrolled_ids.contains_key(index))
            .copied()
            .expect("a card must remain built after the first visible row changes");
        assert_eq!(
            top_ids[&shared], scrolled_ids[&shared],
            "card {shared} must keep its widget id when earlier rows leave the clip"
        );
    }

    #[test]
    fn virtual_wrapped_cards_only_build_visible_rows() {
        let mut painted = Vec::new();
        let size = vec2(400.0, 220.0);
        let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
        run(size, clip, Vec::new(), |ui| {
            virtual_wrapped_cards(ui, 200, 180.0, |_, index| painted.push(index));
        });
        assert!(
            painted.len() < 40,
            "a long grid must not build every card: {} painted",
            painted.len()
        );
        assert!(!painted.is_empty());
        assert_eq!(painted[0], 0);
    }

    fn song(uri: &str) -> PlayableItem {
        PlayableItem::Track(Track {
            uri: uri.to_string(),
            ..Default::default()
        })
    }

    /// Draws one song row, then clicks its body twice or its play control
    /// once. Returns the actions pushed, the context and the row's id.
    fn click_song_row(item: PlayableItem, target: &str) -> (Vec<Action>, egui::Context, egui::Id) {
        let click = |pos: egui::Pos2| {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            vec![egui::Event::PointerMoved(pos), button(true), button(false)]
        };
        let mut app = test_app();
        app.backend.shutdown();
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let context = RowContext::Context {
            uri: "spotify:playlist:rows".into(),
            editable_playlist: None,
        };
        let mut frame = |events: Vec<egui::Event>| {
            let mut row = (Rect::NOTHING, egui::Id::NULL);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 400.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let (response, _) = track_row_response(
                        ui,
                        &mut app,
                        TrackRow {
                            index: 0,
                            number: Some(1),
                            item: &item,
                            context: &context,
                            show_cover: false,
                            show_album: false,
                            added_at: None,
                            added_by: None,
                            show_added_by: false,
                            show_plays: false,
                            compact: false,
                            thin: false,
                            shift: 0.0,
                            picked: false,
                            picked_songs: &[],
                            picked_positions: &[],
                            position: None,
                        },
                    );
                    row = (response.rect, response.id);
                },
            );
            output.textures_delta.clear();
            row
        };
        let (rect, id) = frame(vec![]);
        let at = if target == "body" {
            rect.center()
        } else {
            pos2(rect.left() + 30.0, rect.center().y)
        };
        frame(click(at));
        if target == "body" {
            frame(click(at));
        }
        (std::mem::take(&mut app.actions), ctx, id)
    }

    fn song_named(uri: &str, playable: bool) -> PlayableItem {
        PlayableItem::Track(Track {
            uri: uri.into(),
            name: "Row".into(),
            is_playable: Some(playable),
            ..Default::default()
        })
    }

    fn plays(actions: &[Action]) -> bool {
        actions
            .iter()
            .any(|action| matches!(action, Action::PlayFromRow { .. }))
    }

    /// A song that cannot play answers a double click on its body, or a
    /// click on its play control, with a shake of its title, and plays
    /// nothing.
    #[test]
    fn an_unplayable_song_shakes_instead_of_playing() {
        for target in ["body", "control"] {
            let (actions, ctx, id) =
                click_song_row(song_named("spotify:track:gone", false), target);
            assert!(!plays(&actions), "{target}");
            assert!(
                super::super::kit::motion::running(&ctx, id.with("refused")).is_some(),
                "{target}: the title should be shaking"
            );
            assert!(super::super::kit::motion::running(&ctx, id.with("played")).is_none());
        }
    }

    /// Playing a song from its row sweeps one band of light across that
    /// row, whether by a double click or by its play control.
    #[test]
    fn playing_a_song_sweeps_its_row() {
        for target in ["body", "control"] {
            let (actions, ctx, id) = click_song_row(song_named("spotify:track:here", true), target);
            assert!(plays(&actions), "{target}");
            assert!(
                super::super::kit::motion::running(&ctx, id.with("played")).is_some(),
                "{target}: the row should sweep"
            );
            assert!(super::super::kit::motion::running(&ctx, id.with("refused")).is_none());
        }
    }

    /// The row tools take room only where the title keeps at least
    /// [`TITLE_MIN`] beside them, at and around each breakpoint, on a
    /// playlist, an album and an artist's popular songs; the album column is
    /// the first to give way to them.
    #[test]
    fn row_tools_never_squeeze_the_title_below_its_minimum() {
        let item = song("spotify:track:fit");
        let context = RowContext::Queue;
        // (cover, album, added, added by, plays): a playlist, an album page,
        // an artist's popular songs.
        let lists = [
            (true, true, true, true, false),
            (false, false, false, false, true),
            (true, false, false, false, true),
        ];
        for (cover, album, added, added_by, plays) in lists {
            for width in [560.0, 561.0, 760.0, 761.0, 920.0, 921.0, 1280.0] {
                let row = TrackRow {
                    index: 0,
                    number: Some(1),
                    item: &item,
                    context: &context,
                    show_cover: cover,
                    show_album: album,
                    added_at: added.then_some("2026-10-30T12:00:00Z"),
                    added_by: None,
                    show_added_by: added_by,
                    show_plays: plays,
                    compact: false,
                    thin: false,
                    shift: 0.0,
                    picked: false,
                    picked_songs: &[],
                    picked_positions: &[],
                    position: None,
                };
                let cols = columns(width, &row);
                let left = 8.0 + cols.number + cols.cover;
                let right = cols.tools + cols.heart + cols.duration + cols.more + 8.0;
                let title = width
                    - left
                    - right
                    - cols.plays
                    - cols.added
                    - cols.added_by
                    - cols.album
                    - 12.0;
                assert!(
                    cols.album == 0.0 || cols.album >= ALBUM_MIN,
                    "{width}: album squeezed to {}",
                    cols.album
                );
                if cols.tools > 0.0 {
                    assert!(
                        title >= TITLE_MIN,
                        "{width}: title {title} beside the tools, {lists:?}"
                    );
                } else {
                    assert!(
                        title - super::super::row_tools::WIDTH < TITLE_MIN,
                        "{width}: the tools fit but were left out"
                    );
                }
            }
        }
        // Wide enough for every column, tools and album stay together.
        let wide = columns(
            1280.0,
            &TrackRow {
                index: 0,
                number: Some(1),
                item: &item,
                context: &context,
                show_cover: true,
                show_album: true,
                added_at: Some("2026-10-30T12:00:00Z"),
                added_by: None,
                show_added_by: false,
                show_plays: false,
                compact: false,
                thin: false,
                shift: 0.0,
                picked: false,
                picked_songs: &[],
                picked_positions: &[],
                position: None,
            },
        );
        assert!(wide.tools > 0.0 && wide.album > 0.0);
        // A playlist in a 1280 window beside the docked sidebar keeps its
        // album, narrowed, with the tools.
        let docked = columns(
            960.0,
            &TrackRow {
                index: 0,
                number: Some(1),
                item: &item,
                context: &context,
                show_cover: true,
                show_album: true,
                added_at: Some("2026-10-30T12:00:00Z"),
                added_by: None,
                show_added_by: false,
                show_plays: false,
                compact: false,
                thin: false,
                shift: 0.0,
                picked: false,
                picked_songs: &[],
                picked_positions: &[],
                position: None,
            },
        );
        assert!(docked.tools > 0.0);
        assert!((ALBUM_MIN..960.0 * 0.28).contains(&docked.album));
    }

    #[test]
    fn track_row_selection_preserves_transparency_and_focus_without_an_outline() {
        for mut palette in [Palette::dark(), Palette::light()] {
            // A vivid custom accent must not tint a selected row either.
            palette.accent = Color32::from_rgb(255, 0, 90);
            for (picked, focused) in [(true, false), (true, true), (false, true)] {
                let mut app = test_app();
                app.backend.shutdown();
                app.palette = palette;
                let ctx = egui::Context::default();
                theme::install(&ctx);
                theme::apply(&ctx, &palette);
                let item = song("spotify:track:selected");
                let context = RowContext::Queue;
                let mut rect = Rect::NOTHING;
                let mut id = egui::Id::NULL;
                let mut draw = || {
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(Rect::from_min_size(
                                egui::Pos2::ZERO,
                                vec2(760.0, 520.0),
                            )),
                            events: vec![egui::Event::PointerGone],
                            ..Default::default()
                        },
                        |ui| {
                            let (response, _) = track_row_response(
                                ui,
                                &mut app,
                                TrackRow {
                                    index: 0,
                                    number: Some(1),
                                    item: &item,
                                    context: &context,
                                    show_cover: false,
                                    show_album: false,
                                    added_at: None,
                                    added_by: None,
                                    show_added_by: false,
                                    show_plays: false,
                                    compact: false,
                                    thin: false,
                                    shift: 0.0,
                                    picked,
                                    picked_songs: &[],
                                    picked_positions: &[],
                                    position: None,
                                },
                            );
                            rect = response.rect;
                            id = response.id;
                            if focused {
                                response.request_focus();
                            }
                        },
                    );
                    output.textures_delta.clear();
                    output
                };
                // A focus highlight eases in; let it settle before looking.
                for _ in 0..30 {
                    draw();
                }
                let output = draw();
                let fills: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::epaint::Shape::Rect(shape) if shape.rect == rect => Some(shape.fill),
                        _ => None,
                    })
                    .collect();
                assert_eq!(
                    fills,
                    [if picked {
                        palette
                            .secondary
                            .gamma_multiply(if focused { 0.30 } else { 0.20 })
                    } else {
                        palette
                            .surface_hover
                            .gamma_multiply(if palette.dark { 0.7 } else { 1.0 })
                    }]
                );
                if focused {
                    assert!(ctx.memory(|memory| memory.has_focus(id)));
                }
                assert!(
                    output.shapes.iter().all(|shape| match &shape.shape {
                        egui::epaint::Shape::Rect(shape)
                            if shape.rect == rect || shape.rect == rect.expand(2.0) =>
                        {
                            shape.stroke == Stroke::NONE
                                && (shape.rect != rect
                                    || shape.corner_radius == CornerRadius::same(6))
                        }
                        _ => true,
                    }),
                    "row selection and focus must not add a border or change the row shape"
                );
                assert_eq!(rect.height(), theme::ROW_HEIGHT);
                assert!(app.actions.is_empty());
            }
        }
    }

    #[test]
    fn dragging_a_picked_row_carries_the_whole_selection() {
        let first = song("spotify:track:first");
        let second = song("spotify:track:second");
        let dragged = dragged_items(&second, true, &[first.clone(), second.clone()]);
        assert_eq!(
            dragged.iter().map(PlayableItem::uri).collect::<Vec<_>>(),
            [first.uri(), second.uri()],
            "the sidebar receives every selected row in table order"
        );
    }

    #[test]
    fn dragging_multiple_songs_labels_the_first_and_the_rest() {
        let track = DragTrack {
            title: "Fitraten (VDJ Fly LoFi)".into(),
            image: None,
            items: vec![
                PlayableItem::Track(Track {
                    name: "Kora Panna".into(),
                    ..Default::default()
                }),
                PlayableItem::Track(Track {
                    name: "Fitraten (VDJ Fly LoFi)".into(),
                    ..Default::default()
                }),
            ],
            from: None,
            source_playlist: None,
        };
        assert_eq!(drag_label(Locale::English, &track), "Kora Panna + 1 more");
    }

    #[test]
    fn menu_submenu_registers_focus_and_opens_from_keyboard() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let palette = Palette::dark();
        let mut child_rendered = false;
        let mut target_id = None;

        // Frame 1: secondary click to open context menu
        let input1 = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0))),
            events: vec![egui::Event::PointerButton {
                pos: pos2(50.0, 50.0),
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut output1 = ctx.run_ui(input1, |ui| {
            let res = ui.allocate_response(vec2(100.0, 100.0), Sense::click());
            egui::Popup::menu(&res).open(true).show(|ui| {
                let prev_id = ui.next_auto_id();
                target_id = Some(prev_id);
                menu_submenu(ui, &palette, None, "Submenu", |ui| {
                    child_rendered = true;
                    ui.label("Child content");
                });
            });
        });
        output1.textures_delta.clear();

        let target_id = target_id.expect("context menu must be opened and render submenu button");
        assert!(!child_rendered, "submenu child must be closed initially");

        // Request keyboard focus onto the submenu button
        ctx.memory_mut(|mem| mem.request_focus(target_id));

        // Frame 2: trigger activation via Space key
        let input2 = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0))),
            events: vec![egui::Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut output2 = ctx.run_ui(input2, |ui| {
            let res = ui.allocate_response(vec2(100.0, 100.0), Sense::click());
            egui::Popup::menu(&res).open(true).show(|ui| {
                menu_submenu(ui, &palette, None, "Submenu", |ui| {
                    child_rendered = true;
                    ui.label("Child content");
                });
            });
        });
        output2.textures_delta.clear();

        assert!(
            child_rendered,
            "menu_submenu must open child contents when Space is pressed while focused"
        );

        // Frame 3: toggle closed with Space, then reopen with Enter
        let input3 = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0))),
            events: vec![egui::Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        child_rendered = false;
        let mut output3 = ctx.run_ui(input3, |ui| {
            let res = ui.allocate_response(vec2(100.0, 100.0), Sense::click());
            egui::Popup::menu(&res).open(true).show(|ui| {
                menu_submenu(ui, &palette, None, "Submenu", |ui| {
                    child_rendered = true;
                    ui.label("Child content");
                });
            });
        });
        output3.textures_delta.clear();
        assert!(
            !child_rendered,
            "menu_submenu must close child contents when Space is pressed again"
        );

        // Frame 4: reopen with Enter
        let input4 = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0))),
            events: vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        child_rendered = false;
        let mut output4 = ctx.run_ui(input4, |ui| {
            let res = ui.allocate_response(vec2(100.0, 100.0), Sense::click());
            egui::Popup::menu(&res).open(true).show(|ui| {
                menu_submenu(ui, &palette, None, "Submenu", |ui| {
                    child_rendered = true;
                    ui.label("Child content");
                });
            });
        });
        output4.textures_delta.clear();
        assert!(
            child_rendered,
            "menu_submenu must open child contents when Enter is pressed while focused"
        );
    }

    /// Draws a settings row in a window `width` points wide with a control
    /// `control_width` points wide; returns the description's and the
    /// control's bounds.
    fn setting_row_bounds(
        width: f32,
        control_width: f32,
    ) -> (egui::accesskit::Rect, egui::accesskit::Rect) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::theme::install(&ctx);
        let palette = crate::theme::Palette::dark();
        // Long enough to wrap, as a translation of a short English line can be.
        let description = "Höhere Bitraten verbrauchen mehr Daten und Cache-Speicher, \
            besonders unterwegs, und brauchen länger, bis die Wiedergabe beginnt, wenn die \
            Verbindung langsam ist.";
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 600.0),
                )),
                ..Default::default()
            },
            |ui| {
                super::setting_row_sized(
                    ui,
                    &palette,
                    "Audioqualität",
                    description,
                    control_width,
                    |ui| {
                        let _ = ui.add_sized(
                            [control_width.max(40.0), 28.0],
                            egui::Button::new("The control"),
                        );
                    },
                );
            },
        );
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.unwrap();
        let bounds = |label: &str| {
            tree.nodes
                .iter()
                .find(|(_, node)| {
                    [node.label(), node.value()]
                        .into_iter()
                        .flatten()
                        .any(|text| text.starts_with(label))
                })
                .and_then(|(_, node)| node.bounds())
                .unwrap_or_else(|| panic!("{label} is drawn"))
        };
        (bounds("Höhere Bitraten"), bounds("The control"))
    }

    /// A settings row whose control is wider than the usual 260 points,
    /// like the audio quality choices, wraps its description before the
    /// control instead of running underneath it.
    #[test]
    fn a_setting_row_wraps_its_description_before_a_wide_control() {
        let (text, control) = setting_row_bounds(1000.0, 600.0);
        assert!(
            text.x1 <= control.x0,
            "the description ends at {} but the control starts at {}",
            text.x1,
            control.x0
        );
    }

    /// #574: in a narrow window a wide control leaves no room beside it,
    /// so it goes below the text rather than squeezing the text into a
    /// column one letter wide.
    #[test]
    fn a_setting_row_puts_a_control_that_leaves_no_room_below_its_text() {
        let (text, control) = setting_row_bounds(560.0, 600.0);
        assert!(
            text.width() >= super::SETTING_TEXT_MIN_WIDTH as f64,
            "the description is only {} points wide",
            text.width()
        );
        assert!(
            control.y0 >= text.y1,
            "the control starts at {} but the description ends at {}",
            control.y0,
            text.y1
        );
    }

    /// Ordinary controls stay beside the text while it has room, as they
    /// always did; only a window too narrow for both moves them below.
    #[test]
    fn an_ordinary_setting_row_keeps_its_control_beside_the_text() {
        let (below, beside) = setting_row_bounds(380.0, 0.0);
        assert!(
            beside.y0 >= below.y1,
            "a window too narrow for both puts the control below: {below:?} {beside:?}"
        );
        let (text, control) = setting_row_bounds(460.0, 0.0);
        // Stacked, the description would run under the control's column.
        assert!(
            text.x1 <= control.x0,
            "the control moved: description {text:?}, control {control:?}"
        );
    }

    /// Covers are painted well below their pixel size, so they are sampled
    /// through mipmaps: without them a 640 pixel cover on a 148 point card
    /// shows stair-stepped edges and grain.
    #[test]
    fn covers_are_uploaded_with_mipmaps() {
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(64, 64, image::Rgb([20, 30, 40]))
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let uri = "bytes://mipmapped-cover.png";
        ctx.include_bytes(uri, encoded.into_inner());
        let palette = theme::Palette::dark();
        let started = std::time::Instant::now();
        while !ctx
            .tex_manager()
            .read()
            .allocated()
            .any(|(_, meta)| meta.name == uri)
        {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(10),
                "the cover never loaded"
            );
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(148.0, 148.0));
                paint_cover(ui, &palette, Some(uri), rect, 6.0, Icon::Disc, None);
            });
            output.textures_delta.clear();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let manager = ctx.tex_manager();
        let manager = manager.read();
        let (_, meta) = manager
            .allocated()
            .find(|(_, meta)| meta.name == uri)
            .unwrap();
        assert_eq!(meta.options, crate::images::COVER_TEXTURE);
        assert_eq!(meta.options.mipmap_mode, Some(egui::TextureFilter::Linear));
    }
}

#[cfg(test)]
mod pill_tests {
    use super::*;

    /// The pills drawn this frame, as filled rects in the text colour.
    fn pills(palette: &Palette, shapes: &[egui::epaint::ClippedShape]) -> Vec<Rect> {
        shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == palette.text => Some(rect.rect),
                _ => None,
            })
            .collect()
    }

    /// Search draws two rows of chips in one parent. Each row keeps its own pill
    /// under its own chip, and scrolling the page carries both along exactly: a
    /// pill measured from the window would trail behind, and two sharing one
    /// place would chase each other.
    #[test]
    fn each_row_of_chips_keeps_its_pill_and_scrolls_with_it() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let palette = Palette::dark();
        let frame = |top: f32| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let area = Rect::from_min_size(pos2(0.0, top), vec2(800.0, 100.0));
                let mut child = ui.new_child(UiBuilder::new().max_rect(area));
                child.horizontal_wrapped(|ui| {
                    theme::pill_group(ui, &palette, |ui| {
                        theme::soft_button(ui, &palette, None, "All", true);
                        theme::soft_button(ui, &palette, None, "Spotify", false);
                    });
                    theme::pill_group(ui, &palette, |ui| {
                        theme::soft_button(ui, &palette, None, "Songs", false);
                        theme::soft_button(ui, &palette, None, "Artists", true);
                    });
                });
            });
            output.textures_delta.clear();
            pills(&palette, &output.shapes)
        };
        frame(100.0);
        let at_rest = frame(100.0);
        assert_eq!(at_rest.len(), 2, "one pill for each row: {at_rest:?}");
        assert!(at_rest[1].left() > at_rest[0].right(), "{at_rest:?}");
        let scrolled = frame(40.0);
        for (before, after) in at_rest.iter().zip(&scrolled) {
            assert_eq!(
                after.top(),
                before.top() - 60.0,
                "the pill trailed the page"
            );
            assert_eq!(after.left(), before.left());
        }
    }
}
