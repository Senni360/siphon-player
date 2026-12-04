//! The player island: a floating card at the foot of the window with the
//! song, the next few songs of the queue, the transport and the extras.
//! A new song slides the old one off the island (`ui::kit::motion::Swipe`).

use egui::{Align, Color32, Layout, Rect, Sense, UiBuilder, Vec2, pos2, vec2};

use crate::api::models::PlayableItem;
use crate::app::{App, NowPlaying};
use crate::i18n::gettext;
use crate::model::{Action, DragTrack, Page};
use crate::player::RepeatMode;
use crate::theme::{self, Icon};
use crate::util;

use super::kit::motion::{self as kit_motion, Swipe, Transition};

use super::widgets::{SliderEvent, thin_slider};

/// How much of the playing art's tint the bar's fill carries.
const TINT_STRENGTH: f32 = 0.12;
/// How long the bar takes to cross over to a new song's tint.
const TINT_FADE_SECONDS: f32 = 0.45;
const TINT_SESSION_ID: &str = "player-bar-tint-session";
/// The Add to playlist menu a liked song's heart opens.
const LIKED_POPUP_ID: &str = "player-bar-liked-playlists";
/// How strongly the visualizer shows through behind the controls: the
/// spectrum's bars fade from their foot to their top, with a glow around
/// them, a brighter cap above, and a pulse along the foot with the bass.
const SPECTRUM_ALPHA: (f32, f32) = (0.28, 0.08);
const GLOW_ALPHA: f32 = 0.12;
const PEAK_ALPHA: f32 = 0.7;
const PULSE_ALPHA: f32 = 0.35;
/// The peak cap's thickness, and its gap above the band.
const PEAK_HEIGHT: f32 = 2.0;
const PEAK_GAP: f32 = 2.0;
/// The waveform's line, as layers from the widest glow to the core, the
/// shading under it, and its mirrored echo.
const WAVE_LAYERS: [(f32, f32); 3] = [(9.0, 0.06), (4.0, 0.16), (1.6, 0.85)];
const WAVE_FILL_ALPHA: f32 = 0.14;
const WAVE_ECHO_ALPHA: f32 = 0.18;
/// How much more strongly the visualizer paints over a light bar.
const LIGHT_STRENGTH: f32 = 1.5;
/// The gap between spectrum bars.
const SPECTRUM_GAP: f32 = 2.0;
/// The island floats this far inside the strip at the window's foot, and
/// grows no wider than this on a wide window.
const ISLAND_MARGIN: f32 = 12.0;
const ISLAND_MAX_WIDTH: f32 = 1120.0;
const ISLAND_RADIUS: f32 = 22.0;
/// The next songs shown as small covers beside the playing one.
const TILE_SIZE: f32 = 26.0;
const TILE_STEP: f32 = 14.0;
const TILE_STEP_SPREAD: f32 = 22.0;
const TILES: usize = 3;
const TILES_WIDTH: f32 = TILE_SIZE + TILE_STEP_SPREAD * (TILES as f32 - 1.0) + 12.0;
/// The narrowest song area that still shows the queue's covers.
const TILES_MIN_REGION: f32 = 320.0;

/// Forget this bar's animation session while the sign-in screen is shown.
pub(crate) fn end_tint_session(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<u64>(egui::Id::new(TINT_SESSION_ID)));
}

/// The player alone along the bottom of `ui`, for tests that draw only it.
#[cfg(test)]
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let rect = ui.max_rect();
    let strip = Rect::from_min_max(
        pos2(rect.left(), rect.bottom() - theme::PLAYER_BAR_HEIGHT),
        rect.max,
    );
    show_in(app, ui, strip);
}

/// Draws the island over the bottom of the panels, which run behind it to the
/// window's edge. Call it after them, so its controls take the clicks.
pub fn show_in(app: &mut App, ui: &mut egui::Ui, strip: Rect) {
    let palette = app.palette;
    let fill = eased_fill(ui.ctx(), palette.panel, app.now_playing_tint());
    // The island rises into place when the app starts.
    let rising = kit_motion::arrival(
        ui.ctx(),
        egui::Id::new("island-rises"),
        kit_motion::ENTER * 1.5,
        0.1,
    );
    // As the page rushes past under it, the whole island (its shadow, its glass
    // and its controls together) settles down a little, and comes back up when
    // the page rests. It never moves sideways: scrolling only goes up and down.
    let scrolled = super::scrolled_page(ui.ctx());
    let was_scrolled = egui::Id::new("island-was-scrolled");
    let was = ui.ctx().data_mut(|data| {
        std::mem::replace(
            data.get_temp_mut_or_insert_with(was_scrolled, || scrolled),
            scrolled,
        )
    });
    let dip = kit_motion::spring(
        ui.ctx(),
        egui::Id::new("island-scroll-dip"),
        scroll_dip(scrolled - was),
        kit_motion::FOLLOW,
    );
    let layer = ui.layer_id();
    let before = kit_motion::mark(ui.ctx(), layer);
    ui.scope_builder(
        UiBuilder::new().id_salt("player-bar").max_rect(strip),
        |ui| {
            let island = island_rect(ui.max_rect());
            ui.ctx()
                .data_mut(|data| data.insert_temp(egui::Id::new(ISLAND_RECT_KEY), island));
            super::widgets::paint_shadow(ui, &palette, island, ISLAND_RADIUS);
            // The page scrolls on behind the island, so what passes under it
            // is frosted before the island's own glass goes on top, and the
            // words stay clear of it. Without the blur the glass is nearly solid.
            super::kit::glass::backdrop(
                ui.ctx(),
                ui.painter(),
                island,
                ISLAND_RADIUS,
                palette.dark,
            );
            ui.painter()
                .rect_filled(island, ISLAND_RADIUS, island_glass(&palette, fill));
            // The island is a surface: a press on its empty space never reaches
            // the row scrolling under it.
            ui.interact(
                island,
                ui.id().with("player-bar-surface"),
                Sense::click_and_drag(),
            );
            super::glass_sheen(ui, island, ISLAND_RADIUS);
            ui.painter().rect_stroke(
                island,
                ISLAND_RADIUS,
                egui::Stroke::new(1.0, palette.outline),
                egui::StrokeKind::Inside,
            );
            // Pointed at, its whole edge lights, brightest nearest the pointer.
            if let Some((pointer, strength)) =
                kit_motion::pointer_light(ui, ui.id().with("island-light"), island)
            {
                kit_motion::edge_ring(
                    ui.painter(),
                    island,
                    ISLAND_RADIUS,
                    pointer,
                    260.0,
                    0.35,
                    palette.text.gamma_multiply(0.5 * strength),
                );
            }
            let rect = island.shrink2(vec2(14.0, 0.0));
            let now = app.now_playing();
            // A new song's colour runs around the island's edge.
            let run_id = ui.id().with("island-edge-run");
            let uri = now.as_ref().map(|now| now.uri.clone());
            let last = ui
                .ctx()
                .data(|data| data.get_temp::<Option<String>>(run_id.with("uri")));
            if last.is_some_and(|last| last != uri && uri.is_some()) {
                kit_motion::begin(ui.ctx(), run_id, kit_motion::EDGE_RUN);
            }
            ui.ctx()
                .data_mut(|data| data.insert_temp(run_id.with("uri"), uri));
            if let Some(t) = kit_motion::running(ui.ctx(), run_id) {
                // The curve eases; the light travels evenly.
                let raw = kit_motion::unease(t);
                let color = app
                    .now_playing_tint()
                    .map_or(palette.text, super::glow_color);
                kit_motion::edge_run(ui.painter(), island, ISLAND_RADIUS, raw, color);
            }
            // The whole island, behind everything else.
            let behind = island;
            if visualizer(app, ui, behind, now.as_ref()) {
                theme::visualiser_frame(ui.ctx(), app.visualiser_fps());
            }
            // Its empty space is the visualizer's control, as Winamp's
            // visualizer was: a click moves to the next mode. The controls
            // drawn after it take their own clicks.
            if app.settings.player_bar_vis_click {
                let empty = ui.interact(
                    behind,
                    ui.id().with("player-bar-visualizer"),
                    Sense::click(),
                );
                // An open tooltip stays while the pointer is inside its widget's
                // rect, and this one spans the bar: offer it only while the empty
                // space itself is hovered, not the controls over it.
                let empty = if empty.hovered() {
                    empty.on_hover_text_at_pointer(gettext(
                        app.locale,
                        "Click to change the visualizer",
                    ))
                } else {
                    empty
                };
                kit_motion::ripple(ui, &empty, behind, palette.text);
                if empty.clicked() {
                    app.actions.push(Action::CyclePlayerBarVis);
                }
            }
            let width = rect.width();
            let side = (width * 0.3).clamp(200.0, 420.0);
            let cy = rect.center().y;
            let left = Rect::from_min_max(rect.min, pos2(rect.left() + side, rect.bottom()));
            let center = Rect::from_min_max(
                pos2(rect.left() + side, rect.top()),
                pos2(rect.right() - side, rect.bottom()),
            );

            // egui's cross-axis centring is unreliable across nested layouts of
            // mixed heights, so each region is placed in an explicit band that
            // is sized to its content and centred on the bar's midline.
            song_with_queue(app, ui, left, now.as_ref());

            transport(app, ui, now.as_ref(), center);

            let right_band =
                Rect::from_min_size(pos2(rect.right() - side, cy - 15.0), vec2(side, 30.0));
            let mut right_ui = ui.new_child(
                UiBuilder::new()
                    .max_rect(right_band)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            let transport_right = center.center().x + transport_width() / 2.0;
            extras(app, &mut right_ui, now.as_ref(), transport_right);
        },
    );
    kit_motion::shift_since(
        ui.ctx(),
        layer,
        before,
        vec2(0.0, (1.0 - rising) * 64.0 + dip),
    );
    phone_capsule(app, ui, island_rect(strip));
}

/// While the linked phone plays something itself, a capsule over the island says
/// so, as Spotify shows another device: the phone's song, its play and pause, and
/// a way to bring it over here.
fn phone_capsule(app: &mut App, ui: &mut egui::Ui, island: Rect) {
    let Some(there) = app.phone.there.clone() else {
        return;
    };
    let palette = app.palette;
    let locale = app.locale;
    const HEIGHT: f32 = 36.0;
    let width = (island.width() - 48.0).clamp(260.0, 560.0);
    let rect = Rect::from_center_size(
        pos2(island.center().x, island.top() - 10.0 - HEIGHT / 2.0),
        vec2(width, HEIGHT),
    );
    let playing = there.playing();
    super::widgets::paint_shadow(ui, &palette, rect, HEIGHT / 2.0);
    ui.painter().rect(
        rect,
        HEIGHT / 2.0,
        palette.panel,
        egui::Stroke::new(1.0, palette.accent.gamma_multiply(0.45)),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .rect_filled(rect, HEIGHT / 2.0, palette.accent.gamma_multiply(0.12));
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(14.0, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 8.0;
    theme::icon(&mut child, Icon::Smartphone, 15.0, palette.accent);
    let label = gettext(
        locale,
        if playing {
            "Playing on your phone"
        } else {
            "Paused on your phone"
        },
    );
    child.add(
        egui::Label::new(
            egui::RichText::new(label.as_ref())
                .font(theme::semibold(12.5))
                .color(palette.accent),
        )
        .selectable(false),
    );
    let mut actions = Vec::new();
    child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if theme::soft_button(
            ui,
            &palette,
            Some(Icon::Laptop),
            &gettext(locale, "Play here"),
            false,
        )
        .on_hover_text(gettext(
            locale,
            "Carries on here from the same place, and stops it on the phone",
        ))
        .clicked()
        {
            actions.push(Action::TakeFromPhone);
        }
        if theme::icon_button(
            ui,
            if playing {
                Icon::PauseFilled
            } else {
                Icon::PlayFilled
            },
            16.0,
            palette.text,
            palette.accent,
            &gettext(
                locale,
                if playing {
                    "Pause on your phone"
                } else {
                    "Play on your phone"
                },
            ),
        )
        .clicked()
        {
            actions.push(Action::PhoneControl("toggle"));
        }
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let artists = there.song.artists.join(", ");
            let song = if artists.is_empty() {
                there.song.name.clone()
            } else {
                format!("{} · {artists}", there.song.name)
            };
            ui.add(
                egui::Label::new(
                    egui::RichText::new(song)
                        .font(theme::regular(12.5))
                        .color(palette.secondary),
                )
                .truncate()
                .selectable(false),
            );
        });
    });
    app.actions.extend(actions);
}

/// How far the island settles down when the page moved by `delta` in a frame. A
/// jump far bigger than scrolling makes is a new page, not movement.
fn scroll_dip(delta: f32) -> f32 {
    const MOST: f32 = 3.0;
    let speed = delta.abs();
    if speed > 400.0 {
        return 0.0;
    }
    (speed / 30.0).min(1.0) * MOST
}

/// Draws the chosen spectrum or waveform of the song playing on this
/// computer across `rect`, in colours drawn from the cover. It reads the
/// same post-equalizer, pre-volume sound as the mini player's visualizer,
/// so the volume never moves it. Returns whether it is still moving.
fn visualizer(app: &mut App, ui: &egui::Ui, rect: Rect, now: Option<&NowPlaying>) -> bool {
    use crate::settings::PlayerBarVis;
    use crate::vis;
    let mode = app.settings.player_bar_vis;
    let sounding = now.is_some_and(|now| (now.playing || now.loading) && now.local);
    let dark = ui.visuals().dark_mode;
    let colours = vis_colours(app.now_playing_palette(), app.palette.accent, dark);
    // Over a light bar the same colour paints more strongly, or white
    // would wash it out.
    let strength = if dark { 1.0 } else { LIGHT_STRENGTH };
    let painter = ui.painter().with_clip_rect(rect);
    match mode {
        PlayerBarVis::Off => false,
        PlayerBarVis::Spectrum => {
            if !sounding && app.player_bar_analyser.settled() {
                return false;
            }
            let samples = if sounding {
                app.winamp.tap.window(vis::WIDE_SAMPLES, vis::LAG)
            } else {
                Vec::new()
            };
            let levels = app
                .player_bar_analyser
                .step(&samples, std::time::Instant::now());
            let peaks = app.player_bar_analyser.peaks();
            spectrum(&painter, rect, &levels, &peaks, &colours, strength);
            sounding || !app.player_bar_analyser.settled()
        }
        PlayerBarVis::Waveform => {
            if !sounding {
                return false;
            }
            // Winamp's scope with a column every eight points or so.
            let count = (rect.width() / 8.0).clamp(75.0, 320.0) as usize;
            let samples = app.winamp.tap.window(count * vis::SCOPE_STEP, vis::LAG);
            waveform(
                &painter,
                rect,
                &vis::scope_line(&samples, count),
                &colours,
                strength,
            );
            true
        }
    }
}

/// The visualizer's colours, swept across from the bass to the treble. With
/// colour from album art they are the cover's own: its hues in the cover's
/// order, then its grey, drawn as a plain grey even when it is a near-black
/// with a cast, so the bass and its pulse carry a hue whenever the cover has
/// one. Otherwise they are the theme's accent for the bass, and the same
/// turned a sixth of the way round the colour wheel for the treble. Each hue
/// is made vivid, then all are kept to a band of
/// brightness, so the words the bars pass behind always stand out: no lighter
/// than [`DARK_CEILING`] under the dark theme's white text, no darker than
/// [`LIGHT_FLOOR`] under the light theme's dark text.
fn vis_colours(art: Option<&[[u8; 3]]>, accent: Color32, dark: bool) -> Vec<Color32> {
    use crate::images::has_hue;
    use egui::ecolor::Hsva;
    let keep = |mut colour: Hsva, vivid: bool| {
        colour.s = if vivid { colour.s.max(0.55) } else { 0.0 };
        colour.v = 1.0;
        colour.a = 1.0;
        within_brightness(Color32::from(colour), dark)
    };
    if let Some(art) = art.filter(|art| !art.is_empty()) {
        let colours = |vivid: bool| {
            art.iter()
                .filter(move |&&rgb| has_hue(rgb) == vivid)
                .map(move |&rgb| keep(Hsva::from_srgb(rgb), vivid))
        };
        return colours(true).chain(colours(false)).collect();
    }
    let low = Hsva::from(accent);
    let mut high = low;
    high.h = (high.h + 1.0 / 6.0).fract();
    vec![keep(low, true), keep(high, true)]
}

/// The colour `at` the given fraction of the way along `colours`, from the
/// first at 0 to the last at 1.
fn swept(colours: &[Color32], at: f32) -> Color32 {
    let Some(last) = colours.len().checked_sub(1) else {
        return Color32::TRANSPARENT;
    };
    if last == 0 {
        return colours[0];
    }
    let place = at.clamp(0.0, 1.0) * last as f32;
    let index = (place as usize).min(last - 1);
    colours[index].lerp_to_gamma(colours[index + 1], place - index as f32)
}

/// The most luminance a visualizer colour has under the dark theme, and the
/// band it is kept in under the light theme, as relative luminance from 0
/// to 1. On white the colour must be dark enough to show at all yet light
/// enough that dark words stay clear over it.
const DARK_CEILING: f32 = 0.35;
const LIGHT_FLOOR: f32 = 0.2;
const LIGHT_CEILING: f32 = 0.4;

/// `colour` with its hue kept and its brightness moved into the band the
/// theme's text reads against: darkened towards black when too light,
/// lightened towards white when too dark.
fn within_brightness(colour: Color32, dark: bool) -> Color32 {
    let linear = egui::Rgba::from(colour);
    let luminance = 0.2126 * linear.r() + 0.7152 * linear.g() + 0.0722 * linear.b();
    let ceiling = if dark { DARK_CEILING } else { LIGHT_CEILING };
    let adjusted = if luminance > ceiling {
        linear * (ceiling / luminance)
    } else if !dark && luminance < LIGHT_FLOOR {
        let toward_white = (LIGHT_FLOOR - luminance) / (1.0 - luminance).max(f32::EPSILON);
        egui::Rgba::from_rgb(
            linear.r() + (1.0 - linear.r()) * toward_white,
            linear.g() + (1.0 - linear.g()) * toward_white,
            linear.b() + (1.0 - linear.b()) * toward_white,
        )
    } else {
        linear
    };
    Color32::from(egui::Rgba::from_rgb(
        adjusted.r(),
        adjusted.g(),
        adjusted.b(),
    ))
}

/// Adds a rectangle shaded from `top` to `bottom`.
fn shaded(mesh: &mut egui::Mesh, rect: Rect, top: Color32, bottom: Color32) {
    let base = mesh.vertices.len() as u32;
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(base, base + 1, base + 2);
    mesh.add_triangle(base, base + 2, base + 3);
}

/// Bars rising from the foot of the player bar, swept across the
/// visualizer's colours from the bass to the treble, with a soft glow, a
/// peak cap hanging above each, and the whole foot of the bar breathing with
/// the bass.
fn spectrum(
    painter: &egui::Painter,
    rect: Rect,
    levels: &[f32],
    peaks: &[f32],
    colours: &[Color32],
    strength: f32,
) {
    let bands = levels.len() as f32;
    let width = (rect.width() - SPECTRUM_GAP * (bands - 1.0)) / bands;
    // A full band reaches the top, with room above for its cap.
    let reach = rect.height() - PEAK_GAP - PEAK_HEIGHT - 1.0;
    let mut mesh = egui::Mesh::default();

    // The bass pulse: a glow along the foot, as strong as the low bands.
    let bass = levels.iter().take(levels.len() / 8).copied().sum::<f32>()
        / (levels.len() / 8).max(1) as f32;
    let pulse = Rect::from_min_max(pos2(rect.left(), rect.center().y), rect.right_bottom());
    shaded(
        &mut mesh,
        pulse,
        Color32::TRANSPARENT,
        swept(colours, 0.0).gamma_multiply(PULSE_ALPHA * strength * bass * bass),
    );

    for (index, (level, peak)) in levels.iter().zip(peaks).enumerate() {
        let left = rect.left() + index as f32 * (width + SPECTRUM_GAP);
        let colour = swept(colours, index as f32 / (bands - 1.0));
        let height = level * reach;
        if height >= 1.0 {
            let bar = Rect::from_min_max(
                pos2(left, rect.bottom() - height),
                pos2(left + width, rect.bottom()),
            );
            // The glow: the bar again, wider and fainter.
            shaded(
                &mut mesh,
                bar.expand2(vec2(SPECTRUM_GAP, 3.0)),
                colour.gamma_multiply(GLOW_ALPHA * strength * 0.3),
                colour.gamma_multiply(GLOW_ALPHA * strength),
            );
            let (foot, top) = (SPECTRUM_ALPHA.0 * strength, SPECTRUM_ALPHA.1 * strength);
            shaded(
                &mut mesh,
                bar,
                colour.gamma_multiply(foot + (top - foot) * level),
                colour.gamma_multiply(foot),
            );
        }
        let cap = peak * reach;
        if cap >= 2.0 {
            let y = rect.bottom() - cap - PEAK_GAP;
            shaded(
                &mut mesh,
                Rect::from_min_max(pos2(left, y - PEAK_HEIGHT), pos2(left + width, y)),
                colour.gamma_multiply(PEAK_ALPHA),
                colour.gamma_multiply(PEAK_ALPHA),
            );
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// The wave as a neon line in layers of glow, swept across the visualizer's
/// colours from the bass to the treble, over a faint shading down to the
/// midline and a dim mirrored echo.
fn waveform(
    painter: &egui::Painter,
    rect: Rect,
    trace: &[f32],
    colours: &[Color32],
    strength: f32,
) {
    if trace.len() < 2 {
        return;
    }
    let reach = rect.height() * 0.46;
    let step = rect.width() / (trace.len() - 1) as f32;
    let midline = rect.center().y;
    let point =
        |index: usize, value: f32| pos2(rect.left() + index as f32 * step, midline - value * reach);
    let colour_at = |index: usize| swept(colours, index as f32 / (trace.len() - 1) as f32);

    // The shading between the wave and the midline.
    let mut mesh = egui::Mesh::default();
    for index in 0..trace.len() - 1 {
        let colour = colour_at(index).gamma_multiply(WAVE_FILL_ALPHA * strength);
        let base = mesh.vertices.len() as u32;
        mesh.colored_vertex(point(index, trace[index]), colour);
        mesh.colored_vertex(point(index + 1, trace[index + 1]), colour);
        mesh.colored_vertex(pos2(point(index + 1, 0.0).x, midline), Color32::TRANSPARENT);
        mesh.colored_vertex(pos2(point(index, 0.0).x, midline), Color32::TRANSPARENT);
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }
    painter.add(egui::Shape::mesh(mesh));

    // Short runs of line, so the colour can sweep along the wave.
    let run = 8;
    let stroke = |mirror: f32, width: f32, alpha: f32| {
        let mut start = 0;
        while start < trace.len() - 1 {
            let end = (start + run).min(trace.len() - 1);
            let points = (start..=end)
                .map(|index| point(index, trace[index] * mirror))
                .collect();
            let colour = colour_at((start + end) / 2).gamma_multiply(alpha);
            painter.add(egui::Shape::line(points, egui::Stroke::new(width, colour)));
            start = end;
        }
    };
    stroke(-0.6, 1.0, WAVE_ECHO_ALPHA);
    for (width, alpha) in WAVE_LAYERS {
        stroke(1.0, width, alpha);
    }
}

/// Ease the final fill's RGB. Untinted custom panels keep their alpha while
/// the colour returns to the panel colour.
fn eased_fill(ctx: &egui::Context, panel: Color32, tint: Option<Color32>) -> Color32 {
    let target = tint.map_or(panel, |tint| super::blend(panel, tint, TINT_STRENGTH));
    // Color32 stores premultiplied RGB, so interpolate unmultiplied channels.
    let [r, g, b, _] = target.to_srgba_unmultiplied();
    // A new pass after sign-out gets new ids without clearing other animations.
    let pass = ctx.cumulative_pass_nr();
    let session = ctx.data_mut(|data| {
        *data.get_temp_mut_or_insert_with(egui::Id::new(TINT_SESSION_ID), || pass)
    });
    let channel = |axis: &'static str, value: u8| {
        ctx.animate_value_with_time(
            egui::Id::new(("player-bar-tint", session, axis)),
            f32::from(value),
            crate::motion::seconds(ctx, TINT_FADE_SECONDS),
        )
        .round() as u8
    };
    let eased = [channel("r", r), channel("g", g), channel("b", b)];
    if eased == [r, g, b] {
        target
    } else {
        Color32::from_rgba_unmultiplied(eased[0], eased[1], eased[2], target.a())
    }
}

/// Where the island was last drawn.
const ISLAND_RECT_KEY: &str = "player-island-rect";

/// Where the island was last drawn.
#[cfg(test)]
pub(crate) fn island_on_screen(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|data| data.get_temp::<Rect>(egui::Id::new(ISLAND_RECT_KEY)))
}

/// Whether the pointer is on the island, so what scrolls under it is not hovered.
pub(crate) fn pointer_on_island(ctx: &egui::Context) -> bool {
    let island = ctx.data(|data| data.get_temp::<Rect>(egui::Id::new(ISLAND_RECT_KEY)));
    let pointer = ctx.input(|input| input.pointer.hover_pos());
    island
        .zip(pointer)
        .is_some_and(|(island, pos)| island.contains(pos))
}

/// The island's fill: glass like the other cards over the frosted backdrop, and
/// nearly solid when there is no blur to keep passing words from showing through.
fn island_glass(palette: &theme::Palette, fill: Color32) -> Color32 {
    let fill = fill.to_opaque();
    if super::kit::glass::available() {
        super::glass_fill(palette, fill)
    } else {
        Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), 235)
    }
}

/// The island inside the strip the bottom panel gives the player.
pub(crate) fn island_rect(strip: Rect) -> Rect {
    let height = theme::PLAYER_BAR_HEIGHT - ISLAND_MARGIN * 2.0;
    let width = (strip.width() - ISLAND_MARGIN * 2.0).clamp(0.0, ISLAND_MAX_WIDTH);
    Rect::from_center_size(
        pos2(
            strip.center().x,
            strip.bottom() - ISLAND_MARGIN - height / 2.0,
        ),
        vec2(width, height),
    )
}

/// What the island showed, kept so the next song can push it off. It
/// belongs to the signed-in account: another account never animates from it.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    owner: Option<String>,
    uri: String,
    title: String,
    subtitle: String,
    art: Option<String>,
    /// The first song of the queue at the time.
    next: Option<String>,
}

/// A song leaving the island, and how.
#[derive(Clone, Debug)]
struct Leaving {
    shown: Shown,
    swipe: Swipe,
    transition: Transition,
}

/// The song still leaving the island at `now`, if it belongs to `owner`:
/// a snapshot from another account is never painted, even when the account
/// changed in the middle of its swipe.
fn still_leaving(leaving: Option<Leaving>, owner: Option<&str>, now: f64) -> Option<Leaving> {
    leaving.filter(|leaving| {
        leaving.shown.owner.as_deref() == owner && !leaving.transition.finished_at(now)
    })
}

const SHOWN_ID: &str = "island-shown";
const LEAVING_ID: &str = "island-leaving";

/// Forgets what the island showed, for sign-out: the next account's first
/// song arrives without sliding a previous account's song off.
pub(crate) fn forget_island(ctx: &egui::Context) {
    ctx.data_mut(|data| {
        data.remove::<Shown>(egui::Id::new(SHOWN_ID));
        data.remove::<Leaving>(egui::Id::new(LEAVING_ID));
    });
}

/// How a change from `before` to the song now playing reads: the queue's
/// first song moving up is Next, the old song coming back as the first of
/// the queue is Previous, anything else replaced what was playing.
fn swipe_for(before: &Shown, uri: &str, next: Option<&str>) -> Swipe {
    if before.next.as_deref() == Some(uri) {
        Swipe::Next
    } else if next == Some(before.uri.as_str()) {
        Swipe::Previous
    } else {
        Swipe::Replace
    }
}

/// The playing song with the next songs of the queue, sliding when the
/// song changes. A swipe starts the frame a new song appears and both
/// songs are drawn until it ends; then only the song, asking for no frames.
fn song_with_queue(app: &mut App, ui: &mut egui::Ui, region: Rect, now: Option<&NowPlaying>) {
    let ctx = ui.ctx().clone();
    let mut upcoming: Vec<PlayableItem> = app
        .queue
        .get()
        .map(|queue| queue.queue.iter().take(TILES).cloned().collect())
        .unwrap_or_default();
    let next_uri = upcoming.first().map(|item| item.uri().to_string());
    let shown_id = egui::Id::new(SHOWN_ID);
    let leaving_id = egui::Id::new(LEAVING_ID);
    let owner = app.user.as_ref().map(|user| user.id.clone());
    if let Some(now) = now {
        let shown = Shown {
            owner: owner.clone(),
            uri: now.uri.clone(),
            title: now.title.clone(),
            subtitle: now.subtitle.clone(),
            art: app.small_art(now, 56.0).map(str::to_string),
            next: next_uri.clone(),
        };
        let before = ctx.data(|data| data.get_temp::<Shown>(shown_id));
        if let Some(before) =
            before.filter(|before| before.owner == shown.owner && before.uri != shown.uri)
        {
            let swipe = swipe_for(&before, &shown.uri, next_uri.as_deref());
            let leaving = Leaving {
                shown: before,
                swipe,
                transition: Transition::start(&ctx, kit_motion::ENTER),
            };
            ctx.data_mut(|data| data.insert_temp(leaving_id, leaving));
        }
        ctx.data_mut(|data| data.insert_temp(shown_id, shown));
    }

    // A narrow island keeps its room for the song's own title.
    if region.width() < TILES_MIN_REGION {
        upcoming.clear();
    }
    let tiles_width = if upcoming.is_empty() {
        0.0
    } else {
        TILES_WIDTH
    };
    let song_region = Rect::from_min_max(
        region.min,
        pos2(region.right() - tiles_width, region.bottom()),
    );
    let tile_dx = song_region.width() - 40.0;
    let now_time = ctx.input(|input| input.time);
    let leaving = still_leaving(
        ctx.data(|data| data.get_temp::<Leaving>(leaving_id)),
        owner.as_deref(),
        now_time,
    );
    let Some(leaving) = leaving else {
        ctx.data_mut(|data| data.remove::<Leaving>(leaving_id));
        now_playing_block(app, ui, song_region, now);
        queue_tiles(app, ui, region, &upcoming, 1.0);
        return;
    };

    let t = leaving.transition.progress(&ctx);
    let clip = song_region
        .expand2(vec2(0.0, 8.0))
        .intersect(ui.clip_rect());
    // The song leaving, drawn from its snapshot.
    let out = leaving.swipe.outgoing(t, tile_dx);
    if out.alpha > 0.0 {
        let mut gone = ui.new_child(UiBuilder::new().max_rect(song_region));
        gone.set_clip_rect(clip);
        gone.multiply_opacity(out.alpha);
        paint_snapshot(
            &gone,
            app,
            &leaving.shown,
            song_region.translate(vec2(out.dx, 0.0)),
            out.scale,
        );
    }
    // The song arriving, fully interactive while it moves.
    let arrive = leaving.swipe.incoming(t, tile_dx);
    let mut arriving = ui.new_child(UiBuilder::new().max_rect(song_region));
    arriving.set_clip_rect(clip);
    arriving.multiply_opacity(arrive.alpha);
    now_playing_block(
        app,
        &mut arriving,
        song_region.translate(vec2(arrive.dx, 0.0)),
        now,
    );
    // The queue moves with the song: in from the right on Replace, one place
    // along on Next and Previous.
    let shift = match leaving.swipe {
        Swipe::Replace => (1.0 - t) * 28.0,
        Swipe::Next => (1.0 - t) * TILE_STEP,
        Swipe::Previous => -(1.0 - t) * TILE_STEP,
    };
    let mut tiles = ui.new_child(UiBuilder::new().max_rect(region));
    if leaving.swipe == Swipe::Replace {
        tiles.multiply_opacity(t);
    }
    queue_tiles(
        app,
        &mut tiles,
        region.translate(vec2(shift, 0.0)),
        &upcoming,
        t,
    );
}

/// A song that has left, as its cover and two lines, at `scale` about the
/// cover's left edge.
fn paint_snapshot(ui: &egui::Ui, app: &App, shown: &Shown, region: Rect, scale: f32) {
    let palette = app.palette;
    let cy = region.center().y;
    let size = 52.0 * scale;
    let cover = Rect::from_min_size(
        pos2(region.left() + 4.0, cy - size / 2.0),
        Vec2::splat(size),
    );
    super::widgets::paint_cover(
        ui,
        &palette,
        shown.art.as_deref(),
        cover,
        8.0 * scale,
        Icon::Music,
        None,
    );
    let left = cover.right() + 12.0;
    let painter = ui.painter();
    painter.text(
        pos2(left, cy - 9.0),
        egui::Align2::LEFT_CENTER,
        &shown.title,
        theme::medium(14.0),
        super::kit::Source::of(&shown.uri).color(&palette),
    );
    painter.text(
        pos2(left, cy + 10.0),
        egui::Align2::LEFT_CENTER,
        &shown.subtitle,
        theme::regular(12.0),
        palette.secondary,
    );
}

/// The next songs of the queue as small overlapping covers at the right of
/// `region`, the next song on top. They spread apart under the pointer; a
/// click opens the queue, where songs can be reordered or played.
/// `settled` runs from 0 to 1 as a song change ends.
fn queue_tiles(
    app: &mut App,
    ui: &mut egui::Ui,
    region: Rect,
    upcoming: &[PlayableItem],
    settled: f32,
) {
    let Some(first) = upcoming.first() else {
        return;
    };
    let palette = app.palette;
    let area = Rect::from_min_max(
        pos2(
            region.right() - TILES_WIDTH + 6.0,
            region.center().y - TILE_SIZE / 2.0 - 4.0,
        ),
        pos2(region.right(), region.center().y + TILE_SIZE / 2.0 + 4.0),
    );
    let response = ui.interact(area, egui::Id::new("island-queue-tiles"), Sense::click());
    super::kit::flight::target(ui.ctx(), super::kit::flight::QUEUE, area);
    super::kit::flight::paint_landing(ui, &palette, super::kit::flight::QUEUE, area, 9.0);
    let spread = ui.ctx().animate_bool_with_time(
        egui::Id::new("island-queue-spread"),
        response.hovered(),
        crate::motion::seconds(ui.ctx(), kit_motion::FEEDBACK * 2.0),
    );
    let step = TILE_STEP + (TILE_STEP_SPREAD - TILE_STEP) * spread;
    // Turning Shuffle on or off deals the tiles again: they hop and cross.
    let deal = kit_motion::running(ui.ctx(), egui::Id::new("island-tiles-deal"));
    for (index, item) in upcoming.iter().enumerate().rev() {
        let settling = if index == 0 {
            (1.0 - settled) * 4.0
        } else {
            0.0
        };
        let left = area.left() + index as f32 * step;
        // The tile the pointer is on rises out of the stack.
        let pointed = response
            .hover_pos()
            .is_some_and(|pos| pos.x >= left && pos.x < left + step.max(TILE_SIZE * 0.6));
        let rise = kit_motion::spring(
            ui.ctx(),
            egui::Id::new(("island-tile-rise", index)),
            if pointed { 5.0 } else { 0.0 },
            kit_motion::LIVELY,
        );
        let (deal_x, deal_y) = deal.map_or((0.0, 0.0), |t| {
            let raw = kit_motion::unease(t);
            let swing = (raw * std::f32::consts::PI).sin();
            let side = 1.0 - index as f32;
            (side * step * swing, -8.0 * swing)
        });
        let rect = Rect::from_min_size(
            pos2(
                left + deal_x,
                area.center().y - TILE_SIZE / 2.0 + settling - rise + deal_y,
            ),
            Vec2::splat(TILE_SIZE),
        );
        // A ring in the island's own colour separates overlapping covers.
        ui.painter()
            .rect_filled(rect.expand(2.0), 9.0, ui.visuals().panel_fill);
        super::widgets::paint_cover(
            ui,
            &palette,
            app.item_image(item, 64).as_deref(),
            rect,
            7.0,
            Icon::Music,
            None,
        );
    }
    let tip = gettext(app.locale, "Next: {title}. Click to see the queue")
        .replace("{title}", first.name());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &tip));
    let response = response.on_hover_text(tip);
    if response.clicked() && !app.show_queue_panel {
        app.actions.push(Action::ToggleQueuePanel);
    }
}

fn now_playing_block(app: &mut App, ui: &mut egui::Ui, region: Rect, now: Option<&NowPlaying>) {
    let palette = app.palette;
    let cy = region.center().y;
    let cover_rect = Rect::from_min_size(pos2(region.left() + 4.0, cy - 26.0), Vec2::splat(52.0));

    let Some(now) = now else {
        super::widgets::paint_cover(ui, &palette, None, cover_rect, 6.0, Icon::Music, None);
        let text_left = cover_rect.right() + 12.0;
        let text_rect = Rect::from_min_size(
            pos2(text_left, cy - 17.0),
            vec2((region.right() - text_left - 8.0).max(40.0), 34.0),
        );
        let mut text_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(text_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        text_ui.spacing_mut().item_spacing.y = 2.0;
        theme::text(
            &mut text_ui,
            gettext(app.locale, "Nothing playing"),
            theme::medium(14.0),
            palette.secondary,
        );
        theme::text(
            &mut text_ui,
            gettext(app.locale, "Pick a song, album, or playlist"),
            theme::regular(12.0),
            palette.dim,
        );
        return;
    };

    // The cover sits back when the song is paused, and steps up when it plays.
    let presence = kit_motion::spring(
        ui.ctx(),
        egui::Id::new("island-cover-presence"),
        if now.playing || now.loading {
            1.0
        } else {
            0.86
        },
        kit_motion::LIVELY,
    );
    super::widgets::playing_cover(
        ui,
        &palette,
        app.backend.art(),
        "player-bar",
        app.small_art(now, cover_rect.width()),
        Rect::from_center_size(cover_rect.center(), cover_rect.size() * presence),
        6.0,
    );
    let song = app.now_playing_item();
    // A beat says who it's for under its name, and its tempo beside them.
    let (beat_line, tempo) = song
        .as_ref()
        .map(|item| match item {
            PlayableItem::Track(track) => (
                crate::beats::for_line(track),
                crate::beats::tempo_key(track),
            ),
            _ => (None, None),
        })
        .unwrap_or((None, None));
    let drag_sense = if song.is_some() {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    let cover_response = ui
        .interact(cover_rect, egui::Id::new("now-playing-cover"), drag_sense)
        .on_hover_cursor(if song.is_some() {
            egui::CursorIcon::Grab
        } else {
            egui::CursorIcon::Default
        });
    // Hovering the cover offers to dock the art large at the sidebar's
    // bottom, the way Spotify expands it. (#92)
    let art_available = now.art_url.is_some() || now.art_small.is_some();
    let expand_rect = Rect::from_center_size(
        pos2(cover_rect.right() - 10.0, cover_rect.top() + 10.0),
        Vec2::splat(18.0),
    );
    let offer_expand = art_available && !app.settings.art_expanded && app.settings.sidebar_visible;
    let over_expand = offer_expand && ui.rect_contains_pointer(expand_rect);
    // The cover opens Now playing, grown out of the island; the title still
    // goes to the album or playlist.
    kit_motion::ripple(ui, &cover_response, cover_rect, palette.text);
    if cover_response.clicked() && !over_expand {
        super::now_playing::toggle(ui.ctx());
    }
    if offer_expand && (cover_response.hovered() || over_expand) {
        let expand = ui.interact(
            expand_rect,
            egui::Id::new("now-playing-art-expand"),
            Sense::click(),
        );
        ui.painter()
            .circle_filled(expand_rect.center(), 9.0, palette.panel.gamma_multiply(0.9));
        Icon::ChevronUp.image(palette.text, 12.0).paint_at(
            ui,
            Rect::from_center_size(expand_rect.center(), Vec2::splat(12.0)),
        );
        if expand.clicked() {
            app.settings.art_expanded = true;
            app.actions.push(Action::SettingsChanged);
        }
    }
    let show_heart = !now.is_episode
        && (crate::util::uri_kind(&now.uri) == Some("track")
            || (crate::youtube::is_track_uri(&now.uri) && app.is_saved(&now.uri).is_some())
            || (crate::soundcloud::is_track_uri(&now.uri) && app.can_like_soundcloud()));
    let heart_width = if show_heart { 42.0 } else { 0.0 };
    let text_left = cover_rect.right() + 12.0;
    let text_width = (region.right() - text_left - heart_width).max(40.0);
    let displayed_text_width: f32 = {
        let title =
            ui.painter()
                .layout_no_wrap(now.title.clone(), theme::medium(14.0), palette.text);
        // The line under the title: who a beat is for, the artists, the tempo.
        let mut shown = String::new();
        for part in [beat_line.clone(), Some(now.subtitle.clone()), tempo.clone()] {
            if let Some(part) = part.filter(|part| !part.is_empty()) {
                if !shown.is_empty() {
                    shown.push_str("  ·  ");
                }
                shown.push_str(&part);
            }
        }
        let subtitle = ui
            .painter()
            .layout_no_wrap(shown, theme::regular(12.0), palette.secondary);
        title.size().x.max(subtitle.size().x).min(text_width)
    };
    let info_rect = Rect::from_min_size(pos2(text_left, cy - 18.0), vec2(text_width, 36.0));

    let mut text_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(info_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    text_ui.set_clip_rect(info_rect.intersect(ui.clip_rect()));
    text_ui.spacing_mut().item_spacing.y = 2.0;
    let title_color = super::kit::Source::of(&now.uri).color(&palette);
    // A title too long for its place slides along while it is pointed at, and
    // comes back when the pointer leaves.
    let title_width = ui
        .painter()
        .layout_no_wrap(now.title.clone(), theme::medium(14.0), title_color)
        .size()
        .x;
    let slide = kit_motion::glide_along(
        ui.ctx(),
        egui::Id::new("island-title-slide"),
        title_width - text_width,
        ui.rect_contains_pointer(info_rect),
    );
    let title_response = text_ui
        .with_visual_transform(
            egui::emath::TSTransform::from_translation(vec2(-slide, 0.0)),
            |ui| theme::link(ui, &now.title, theme::medium(14.0), title_color),
        )
        .inner
        .interact(drag_sense);
    if title_response.clicked()
        && let Some(page) = app.now_playing_collection_page(now)
    {
        app.actions.push(Action::Open(page));
    }
    let mut responses = vec![cover_response, title_response];
    text_ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if super::kit::Source::of(&now.uri) == super::kit::Source::SoundCloud
            && app.now_playing_item().is_some_and(|item| {
                matches!(item, PlayableItem::Track(track) if track.preview_only
                    || (now.duration_ms > 0
                        && crate::soundcloud::models::shortened(now.duration_ms, track.duration_ms)))
            })
        {
            super::widgets::preview_badge(ui, &palette, app.locale);
            ui.add_space(6.0);
        }
        if now.artists.is_empty() {
            let response = theme::link(ui, &now.subtitle, theme::regular(12.0), palette.secondary)
                .interact(drag_sense);
            if response.clicked()
                && let Some(id) = &now.show_id
            {
                app.actions.push(Action::Open(Page::Show(id.clone())));
            }
            responses.push(response);
        } else {
            ui.spacing_mut().item_spacing.x = 0.0;
            // Who the beat is for, before the producer it comes from.
            if let Some(beat) = &beat_line {
                theme::text(ui, beat, theme::regular(12.0), palette.secondary);
                theme::text(
                    ui,
                    "  ·  ",
                    theme::regular(12.0),
                    palette.secondary.gamma_multiply(0.6),
                );
            }
            for (index, artist) in now.artists.iter().enumerate() {
                if index > 0 {
                    theme::text(ui, ", ", theme::regular(12.0), palette.secondary);
                }
                let response = if artist.id.is_some() {
                    theme::link(ui, &artist.name, theme::regular(12.0), palette.secondary)
                } else {
                    theme::text(ui, &artist.name, theme::regular(12.0), palette.secondary)
                }
                .interact(drag_sense);
                if response.clicked()
                    && let Some(page) = Page::for_artist(artist)
                {
                    app.actions.push(Action::Open(page));
                }
                responses.push(response);
            }
            // The tempo the beat states, small beside its other credits.
            if let Some(tempo) = &tempo {
                theme::text(
                    ui,
                    "  ·  ",
                    theme::regular(12.0),
                    palette.secondary.gamma_multiply(0.6),
                );
                theme::text(ui, tempo, theme::regular(12.0), palette.secondary);
            }
        }
        // A beat's tempo and key, heard from the audio, quiet, after they have
        // settled (see `crate::beat_analysis`). What the title or description
        // states wins and shows at once, above; this fills in when they don't.
        if tempo.is_none()
            && let Some((bpm, key)) = app.known_bpm_key(&now.uri)
        {
            let arrived = kit_motion::toward(
                ui.ctx(),
                egui::Id::new("island-beat-key").with(&now.uri),
                true,
                0.3,
            );
            if arrived > 0.0 {
                let label = if key.is_empty() {
                    format!("{bpm} BPM")
                } else {
                    format!("{bpm} BPM · {key}")
                };
                let colour = palette.dim.gamma_multiply(arrived);
                ui.add_space(10.0);
                theme::text(ui, label, theme::medium(11.0), colour);
            }
        }
    });
    if responses
        .iter()
        .any(|response| response.drag_started_by(egui::PointerButton::Primary))
        && let Some(item) = &song
    {
        egui::DragAndDrop::set_payload(
            ui.ctx(),
            DragTrack {
                title: item.name().to_string(),
                image: app.item_image(item, 64),
                items: vec![item.clone()],
                from: None,
                source_playlist: None,
            },
        );
    }

    // The playing thing answers the same right-click menu as a table row,
    // from the cover or the words.
    if let Some(item) = &song {
        let context = app.editable_context_playlist();
        for response in &responses {
            egui::Popup::context_menu(response)
                .frame(super::widgets::menu_frame(&palette))
                .show(|ui| super::widgets::item_menu(ui, app, item, context.as_ref(), None));
        }
    }

    if show_heart {
        let saved = app.is_saved(&now.uri).unwrap_or(false);
        // A liked heart stays green under the pointer, like shuffle.
        let (icon, color, hover, tooltip) = if crate::soundcloud::is_track_uri(&now.uri) {
            if saved {
                (
                    Icon::HeartFilled,
                    palette.accent,
                    palette.accent_hover,
                    gettext(app.locale, "Add to playlist"),
                )
            } else {
                (
                    Icon::Heart,
                    palette.secondary,
                    palette.text,
                    gettext(app.locale, "Like on SoundCloud"),
                )
            }
        } else if saved {
            (
                Icon::HeartFilled,
                palette.accent,
                palette.accent_hover,
                gettext(app.locale, "Add to playlist"),
            )
        } else {
            (
                Icon::Heart,
                palette.secondary,
                palette.text,
                gettext(app.locale, "Save to Liked Songs"),
            )
        };
        // Sit the heart just past the actual text, not at the region's far
        // edge, so it stays visually attached to the title.
        let heart_x = (text_left + displayed_text_width + 21.0).min(region.right() - 21.0);
        let heart_rect = Rect::from_center_size(pos2(heart_x, cy), Vec2::splat(30.0));
        let mut heart_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(heart_rect)
                .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
        );
        let response = theme::icon_button(&mut heart_ui, icon, 17.0, color, hover, &tooltip);
        let popup_id = egui::Id::new(LIKED_POPUP_ID);
        let query_id = popup_id.with("query");
        let checks_id = popup_id.with("checks");
        let forget = |ui: &egui::Ui| {
            ui.data_mut(|data| {
                data.remove::<String>(query_id);
                data.remove::<super::widgets::PlaylistChecks>(checks_id);
            });
        };
        // A liked song's heart opens a checklist, as Spotify's does: Liked
        // Songs (or SoundCloud Likes) and each playlist, checked where the
        // song is, changed together on Done (#792). The first click on a
        // song not yet liked still likes it at once, and a YouTube or
        // shared song's heart stays a one-click toggle.
        match song.as_ref().filter(|_| {
            saved
                && !crate::youtube::is_track_uri(&now.uri)
                && !crate::shared_songs::is_song(&now.uri)
        }) {
            None => {
                egui::Popup::close_id(ui.ctx(), popup_id);
                forget(ui);
                if response.clicked() {
                    app.actions
                        .push(if crate::soundcloud::is_track_uri(&now.uri) {
                            Action::ToggleSoundCloudLike(now.uri.clone())
                        } else {
                            Action::ToggleSaved(now.uri.clone())
                        });
                }
            }
            Some(item) => {
                let shown = egui::Popup::menu(&response)
                    .id(popup_id)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .frame(super::widgets::menu_frame(&palette))
                    .show(|ui| {
                        let stored = ui.data(|data| data.get_temp::<String>(query_id));
                        let fresh = stored.is_none();
                        let mut query = stored.unwrap_or_default();
                        // Read when it opens, and again for another song.
                        let mut checks = ui
                            .data(|data| data.get_temp::<super::widgets::PlaylistChecks>(checks_id))
                            .filter(|checks| checks.uri == item.uri())
                            .unwrap_or_else(|| super::widgets::PlaylistChecks::new(app, item));
                        let before = app.actions.len();
                        let field = super::widgets::playlist_picker(
                            ui,
                            app,
                            std::slice::from_ref(item),
                            &mut query,
                            Some(&mut checks),
                        );
                        if fresh {
                            field.request_focus();
                        }
                        super::widgets::menu_separator(ui, &palette);
                        let done = ui
                            .with_layout(Layout::right_to_left(Align::Center), |ui| {
                                theme::pill_button(ui, &palette, &gettext(app.locale, "Done"), true)
                                    .clicked()
                            })
                            .inner;
                        if done
                            && let Some(action) = checks.changes(item, &app.editable_playlists())
                        {
                            app.actions.push(action);
                        }
                        // Done closes it, and so does New playlist; a check
                        // only changes the list.
                        if done || app.actions.len() > before {
                            ui.close();
                            forget(ui);
                        } else {
                            ui.data_mut(|data| {
                                data.insert_temp(query_id, query);
                                data.insert_temp(checks_id, checks);
                            });
                        }
                    });
                // A click outside drops what was not done.
                if shown.is_none() {
                    forget(ui);
                }
            }
        }
    }
}

/// The transport's button widths: icon buttons occupy icon size + 12; the
/// disc is 36.
const TRANSPORT_WIDTHS: [f32; 5] = [29.0, 30.0, 36.0, 30.0, 29.0];
const TRANSPORT_GAP: f32 = 10.0;

/// The transport's buttons from Shuffle to Repeat, centred in the bar.
fn transport_width() -> f32 {
    TRANSPORT_WIDTHS.iter().sum::<f32>() + TRANSPORT_GAP * 4.0
}

fn transport(app: &mut App, ui: &mut egui::Ui, now: Option<&NowPlaying>, region: Rect) {
    let palette = app.palette;
    // Everything here is placed with explicit rects: egui's implicit rows
    // centre each widget in the row height known when it is added, which
    // left earlier icons riding high next to the play disc.
    //
    // The buttons row (36) and the progress row (~15, after a 6px gap) form
    // one cluster, centred as a group in the 88px bar: the buttons sit 8px
    // above the bar's midline and the progress row 23px below it. Measured
    // on screen this puts equal breathing room above and beneath the
    // cluster.
    let cy = region.center().y - 8.0;
    let enabled = now.is_some_and(|now| now.can_control) || app.is_connected();
    let playing = now.is_some_and(|now| now.playing);
    let loading = now.is_some_and(|now| now.loading);
    let shuffle = now.map_or_else(|| app.playing_context_shuffle(), |now| now.shuffle);
    let repeat = now.map(|now| now.repeat).unwrap_or_default();
    let dim = if enabled {
        palette.secondary
    } else {
        palette.dim
    };

    let widths = TRANSPORT_WIDTHS;
    let mut x = region.center().x - transport_width() / 2.0;
    let mut slot = |width: f32| {
        let rect = Rect::from_center_size(pos2(x + width / 2.0, cy), vec2(width, 36.0));
        x += width + TRANSPORT_GAP;
        rect
    };
    let centered = |ui: &mut egui::Ui, rect: Rect| {
        ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
        )
    };

    let shuffle_color = if shuffle { palette.accent } else { dim };
    let mut cell = centered(ui, slot(widths[0]));
    let shuffle_button = theme::icon_button(
        &mut cell,
        Icon::Shuffle,
        17.0,
        shuffle_color,
        if shuffle {
            palette.accent_hover
        } else {
            palette.text
        },
        &gettext(app.locale, "Shuffle"),
    );
    shuffle_button.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            cell.is_enabled(),
            shuffle,
            gettext(app.locale, "Shuffle"),
        )
    });
    if shuffle_button.clicked() {
        kit_motion::begin(
            ui.ctx(),
            egui::Id::new("island-tiles-deal"),
            kit_motion::GESTURE,
        );
        app.actions.push(Action::ToggleShuffle);
    }

    // Shuffle's state dot grows in under it when it turns on.
    state_dot(ui, shuffle_button.rect, shuffle, &palette, "shuffle-dot");

    // Previous and Next lean the way they skip when pressed.
    let lean = |ui: &egui::Ui, name: &str, direction: f32| {
        super::kit::motion::running(ui.ctx(), egui::Id::new(name))
            .map_or(0.0, |t| super::kit::motion::nudge(t, direction))
    };
    let back = slot(widths[1]).translate(vec2(lean(ui, "previous-lean", -1.0), 0.0));
    let mut cell = centered(ui, back);
    if theme::icon_button(
        &mut cell,
        Icon::SkipBackFilled,
        18.0,
        dim,
        palette.text,
        &locked_hint(app, "Previous"),
    )
    .clicked()
    {
        super::kit::motion::begin(
            ui.ctx(),
            egui::Id::new("previous-lean"),
            super::kit::motion::NUDGE,
        );
        app.actions.push(Action::Previous);
    }

    // The disc answers the press at once. Its icon is the state that was
    // asked for (`now.playing` already carries the optimistic answer), and
    // the button cross-grows the old glyph into the new one, whether it was
    // the pointer, a key or another device that changed it. Only a song
    // still being fetched keeps a sign of waiting: a quiet arc that leaves
    // the target icon in place, instead of the whole button becoming a
    // spinner.
    let disc = slot(widths[2]);
    let icon = if playing {
        Icon::PauseFilled
    } else {
        Icon::PlayFilled
    };
    let hover = if palette.dark {
        egui::Color32::WHITE
    } else {
        palette.text
    };
    let mut cell = centered(ui, disc);
    if theme::circle_button(
        &mut cell,
        icon,
        36.0,
        palette.text,
        hover,
        palette.window,
        &if playing {
            gettext(app.locale, "Pause")
        } else {
            gettext(app.locale, "Play")
        },
    )
    .clicked()
    {
        app.actions.push(Action::TogglePlay);
    }
    if loading || app.any_play_pending() {
        starting_arc(ui, disc.center(), palette.window);
    }

    let forward = slot(widths[3]).translate(vec2(lean(ui, "next-lean", 1.0), 0.0));
    let mut cell = centered(ui, forward);
    if theme::icon_button(
        &mut cell,
        Icon::SkipForwardFilled,
        18.0,
        dim,
        palette.text,
        &locked_hint(app, "Next"),
    )
    .clicked()
    {
        super::kit::motion::begin(
            ui.ctx(),
            egui::Id::new("next-lean"),
            super::kit::motion::NUDGE,
        );
        app.actions.push(Action::Next);
    }

    let (repeat_icon, repeat_color, tooltip) = match repeat {
        RepeatMode::Off => (Icon::Repeat, dim, gettext(app.locale, "Repeat")),
        RepeatMode::Context => (
            Icon::Repeat,
            palette.accent,
            gettext(app.locale, "Repeat one"),
        ),
        RepeatMode::Track => (
            Icon::Repeat1,
            palette.accent,
            gettext(app.locale, "Repeat off"),
        ),
    };
    let mut cell = centered(ui, slot(widths[4]));
    let repeat_button = theme::icon_button(
        &mut cell,
        repeat_icon,
        17.0,
        repeat_color,
        if repeat == RepeatMode::Off {
            palette.text
        } else {
            palette.accent_hover
        },
        &tooltip,
    );
    state_dot(
        ui,
        repeat_button.rect,
        repeat != RepeatMode::Off,
        &palette,
        "repeat-dot",
    );
    if repeat_button.clicked() {
        app.actions.push(Action::CycleRepeat);
    }

    // Progress row, just below the buttons (disc bottom + 6px gap + half of
    // the time text's line height).
    let row_cy = cy + 31.0;
    let slider_width = (region.width() - 120.0).clamp(120.0, 620.0);
    let (position, duration) = now
        .map(|now| (now.position_ms, now.duration_ms))
        .unwrap_or((0, 0));
    let shown_position = match app.seek_preview {
        Some(fraction) => (fraction * duration as f32) as u32,
        None => position,
    };
    let shown_position = ticking_time(ui.ctx(), shown_position, app.seek_preview.is_some());
    let time_color = if now.is_some() {
        palette.secondary
    } else {
        palette.dim
    };
    let slider_left = region.center().x - slider_width / 2.0;
    ui.painter().text(
        pos2(slider_left - 8.0, row_cy),
        egui::Align2::RIGHT_CENTER,
        util::format_duration_ms(shown_position),
        theme::regular(11.5),
        time_color,
    );
    let slider_rect =
        Rect::from_center_size(pos2(region.center().x, row_cy), vec2(slider_width, 16.0));
    let mut slider_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(slider_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let fraction = if duration > 0 {
        position as f32 / duration as f32
    } else {
        0.0
    };
    // A knob that will not move should look it.
    if controls_locked(app) {
        slider_ui.set_opacity(0.45);
    }
    let slider_event = thin_slider(
        &mut slider_ui,
        &palette,
        egui::Id::new("seek-slider"),
        &gettext(app.locale, "Playback position (%)"),
        fraction,
        slider_width,
        None,
    );
    seek_bubble(ui, slider_rect, duration, &palette, controls_locked(app));
    // While the song is being fetched, a light goes along the bar.
    if loading {
        let t = (ui.input(|input| input.time) * 0.9).fract() as f32;
        if crate::motion::seconds(ui.ctx(), 1.0) > 0.0 {
            kit_motion::glint(
                ui.painter(),
                Rect::from_center_size(slider_rect.center(), vec2(slider_width, 6.0)),
                t,
                palette.text.gamma_multiply(0.7),
            );
            theme::animation_frame(ui.ctx(), std::time::Duration::from_millis(16));
        }
    }
    let event_is_commit = matches!(slider_event, SliderEvent::Committed(_));
    match slider_event {
        // In someone else's party the knob stays where the party is.
        SliderEvent::Dragging(_) | SliderEvent::Committed(_) if controls_locked(app) => {
            app.seek_preview = None;
            if event_is_commit {
                app.actions.push(Action::Seek(position));
            }
        }
        SliderEvent::Dragging(value) => app.seek_preview = Some(value),
        SliderEvent::Committed(value) => {
            app.seek_preview = None;
            if duration > 0 {
                app.actions
                    .push(Action::Seek((value * duration as f32) as u32));
            }
        }
        SliderEvent::None => {}
    }
    ui.painter().text(
        pos2(slider_left + slider_width + 8.0, row_cy),
        egui::Align2::LEFT_CENTER,
        util::format_duration_ms(duration),
        theme::regular(11.5),
        time_color,
    );
}

/// The elapsed time, counting quickly through a jump (a seek, a new place from
/// another device) so the eye sees how far it went. Ordinary seconds just tick.
fn ticking_time(ctx: &egui::Context, position: u32, dragging: bool) -> u32 {
    const JUMP_MS: i64 = 3000;
    let id = egui::Id::new("island-time-ticker");
    let last = ctx
        .data(|data| data.get_temp::<u32>(id))
        .unwrap_or(position);
    ctx.data_mut(|data| data.insert_temp(id, position));
    if !dragging && (i64::from(position) - i64::from(last)).abs() > JUMP_MS {
        ctx.data_mut(|data| data.insert_temp(id.with("from"), last));
        kit_motion::begin(ctx, id.with("jump"), kit_motion::POPOVER * 2.0);
    }
    let Some(t) = kit_motion::running(ctx, id.with("jump")) else {
        return position;
    };
    let from = ctx
        .data(|data| data.get_temp::<u32>(id.with("from")))
        .unwrap_or(position);
    (f64::from(from) + (f64::from(position) - f64::from(from)) * f64::from(t)) as u32
}

/// While the pointer is on the seek bar, the time it points at floats above the
/// island, following along it.
fn seek_bubble(ui: &egui::Ui, bar: Rect, duration: u32, palette: &theme::Palette, locked: bool) {
    let pointing = ui
        .input(|input| input.pointer.hover_pos())
        .filter(|pos| bar.expand2(vec2(0.0, 4.0)).contains(*pos) && duration > 0 && !locked);
    floating_value(
        ui,
        egui::Id::new("seek-bubble"),
        bar,
        pointing,
        palette,
        |fraction| util::format_duration_ms((fraction * duration as f32) as u32),
    );
}

/// The value at `pointer` on a slider `bar`, floating above the island.
fn floating_value(
    ui: &egui::Ui,
    id: egui::Id,
    bar: Rect,
    pointer: Option<egui::Pos2>,
    palette: &theme::Palette,
    value: impl FnOnce(f32) -> String,
) {
    let ctx = ui.ctx();
    let shown = kit_motion::toward(ctx, id, pointer.is_some(), kit_motion::FEEDBACK);
    if let Some(pos) = pointer {
        if shown < 0.02 {
            kit_motion::spring_jump(ctx, id.with("x"), pos.x);
        }
        ctx.data_mut(|data| data.insert_temp(id.with("aim"), pos.x));
    }
    if shown <= 0.0 {
        return;
    }
    let Some(aim) = ctx.data(|data| data.get_temp::<f32>(id.with("aim"))) else {
        return;
    };
    let x = kit_motion::spring(ctx, id.with("x"), aim, kit_motion::FOLLOW);
    let fraction = ((aim - bar.left()) / bar.width()).clamp(0.0, 1.0);
    let text = value(fraction);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, id));
    let galley = painter.layout_no_wrap(
        text,
        theme::medium(11.5),
        palette.text.gamma_multiply(shown),
    );
    let top = ctx
        .data(|data| data.get_temp::<Rect>(egui::Id::new(ISLAND_RECT_KEY)))
        .map_or(bar.top() - 40.0, |island| island.top());
    let size = galley.size() + vec2(14.0, 8.0);
    let pill = Rect::from_center_size(
        pos2(x, top - 8.0 - size.y / 2.0 + (1.0 - shown) * 6.0),
        size,
    );
    painter.rect(
        pill,
        size.y / 2.0,
        palette.overlay.gamma_multiply(shown),
        egui::Stroke::new(1.0, palette.outline.gamma_multiply(shown)),
        egui::StrokeKind::Inside,
    );
    painter.galley(pill.min + vec2(7.0, 4.0), galley, palette.text);
    // A fine mark on the bar shows the exact place.
    ui.painter().rect_filled(
        Rect::from_center_size(pos2(x, bar.center().y), vec2(2.0, 10.0)),
        1.0,
        palette.text.gamma_multiply(0.7 * shown),
    );
}

/// The small dot under a toggle that is on, growing in as it turns on and
/// shrinking away as it turns off.
fn state_dot(ui: &egui::Ui, button: Rect, on: bool, palette: &theme::Palette, name: &str) {
    let t = super::kit::motion::toward(
        ui.ctx(),
        egui::Id::new(name),
        on,
        super::kit::motion::POPOVER,
    );
    if t > 0.0 {
        ui.painter().circle_filled(
            pos2(button.center().x, button.bottom() + 1.0),
            2.0 * t,
            palette.accent.gamma_multiply(t),
        );
    }
}

/// A quiet arc circling the disc's icon while the song on its way still has
/// to load: the disc stays the control it always is, showing the state that
/// was asked for, and the arc only says the first sound is a moment away.
/// It loops, so when less motion is asked for it stays off and the icon
/// speaks for itself.
fn starting_arc(ui: &egui::Ui, center: egui::Pos2, color: egui::Color32) {
    if crate::motion::seconds(ui.ctx(), 1.0) <= 0.0 {
        return;
    }
    theme::animation_frame(ui.ctx(), std::time::Duration::from_millis(33));
    let radius = 12.0;
    let sweep = 250_f64.to_radians();
    let rotation = ui.input(|input| input.time) * std::f64::consts::TAU * 1.2;
    let points = (0..20)
        .map(|index| {
            let angle = rotation + sweep * f64::from(index) / 19.0;
            let (sin, cos) = angle.sin_cos();
            center + radius * vec2(cos as f32, sin as f32)
        })
        .collect();
    ui.painter().add(egui::Shape::line(
        points,
        egui::Stroke::new(1.5, color.gamma_multiply(0.3)),
    ));
}

fn extras(app: &mut App, ui: &mut egui::Ui, now: Option<&NowPlaying>, transport_right: f32) {
    let palette = app.palette;
    ui.spacing_mut().item_spacing.x = 6.0;
    if let Some((leave, label)) = super::party_bar::leave_action(app)
        && theme::icon_button(ui, Icon::LogOut, 18.0, palette.accent, palette.text, &label)
            .clicked()
    {
        app.actions.push(leave);
    }
    let volume = now
        .map(|now| now.volume_percent)
        .unwrap_or_else(|| crate::app::volume_to_percent(app.local.volume));
    let shown = match app.volume_preview {
        Some(fraction) => (fraction * 100.0).round() as u8,
        None => volume,
    };
    // Some remote devices, such as a phone playing over Bluetooth, refuse
    // volume changes from other apps: show their volume but don't offer to
    // change it.
    let adjustable = now.is_none_or(|now| now.can_set_volume);
    let controls = ui.add_enabled_ui(adjustable, |ui| {
        let volume_id = egui::Id::new("volume-slider");
        if let Some(bar) = ui
            .ctx()
            .data(|data| data.get_temp::<Rect>(volume_id.with("rect")))
        {
            let changed_id = volume_id.with("changed");
            if ui
                .ctx()
                .data(|data| data.get_temp::<u8>(volume_id.with("last")))
                .is_some_and(|last| last != shown)
            {
                kit_motion::begin(ui.ctx(), changed_id, 1.1);
            }
            ui.ctx()
                .data_mut(|data| data.insert_temp(volume_id.with("last"), shown));
            let knob = pos2(
                bar.left() + bar.width() * f32::from(shown) / 100.0,
                bar.center().y,
            );
            let pointing = ui
                .input(|input| input.pointer.hover_pos())
                .filter(|pos| bar.expand2(vec2(0.0, 4.0)).contains(*pos))
                .or_else(|| kit_motion::running(ui.ctx(), changed_id).map(|_| knob));
            floating_value(
                ui,
                volume_id.with("bubble"),
                bar,
                pointing,
                &palette,
                |fraction| format!("{}%", (fraction * 100.0).round() as u32),
            );
        }
        match thin_slider(
            ui,
            &palette,
            egui::Id::new("volume-slider"),
            &gettext(app.locale, "Volume (%)"),
            shown as f32 / 100.0,
            92.0,
            Some(0.05),
        ) {
            SliderEvent::Dragging(value) => {
                app.volume_preview = Some(value);
                // Local volume is cheap to apply continuously; remote goes on release.
                if now.is_none_or(|now| now.local) {
                    app.actions
                        .push(Action::PreviewVolume((value * 100.0).round() as u8));
                }
            }
            SliderEvent::Committed(value) => {
                app.volume_preview = None;
                app.actions
                    .push(Action::SetVolume((value * 100.0).round() as u8));
            }
            SliderEvent::None => {}
        }
        let volume_icon = match shown {
            0 => Icon::VolumeX,
            1..=33 => Icon::Volume,
            34..=66 => Icon::Volume1,
            _ => Icon::Volume2,
        };
        if theme::icon_button(
            ui,
            volume_icon,
            18.0,
            palette.secondary,
            palette.text,
            &if shown == 0 {
                gettext(app.locale, "Unmute")
            } else {
                gettext(app.locale, "Mute")
            },
        )
        .clicked()
        {
            app.actions.push(Action::ToggleMute);
        }
    });
    if !adjustable {
        ui.interact(
            controls.response.rect,
            egui::Id::new("volume-fixed"),
            egui::Sense::hover(),
        )
        .on_hover_text(gettext(
            app.locale,
            "This device's volume can't be changed from Encore",
        ));
    }
    ui.add_space(4.0);
    let remote = now.is_some_and(|now| !now.local) && !app.targets_own_soloist();
    // Playing elsewhere, the button shows that device's own icon.
    let icon = now
        .filter(|_| remote)
        .and_then(|now| now.device_kind.as_deref())
        .map_or(Icon::Speaker, super::devices::device_icon);
    let devices = theme::icon_button(
        ui,
        icon,
        18.0,
        if remote {
            palette.accent
        } else {
            palette.secondary
        },
        palette.text,
        &gettext(app.locale, "Connect to a device"),
    );
    ui.ctx().data_mut(|data| {
        data.insert_temp(egui::Id::new(super::devices::BUTTON_RECT_ID), devices.rect)
    });
    if devices.clicked() {
        app.actions.push(Action::ToggleDevicesPopup);
    }
    let queue_open = app.show_queue_panel || matches!(app.page(), Page::Queue);
    let queue_button = theme::icon_button(
        ui,
        Icon::ListVideo,
        18.0,
        if queue_open {
            palette.accent
        } else {
            palette.secondary
        },
        palette.text,
        &gettext(app.locale, "Queue"),
    );
    if queue_button.clicked() {
        app.actions.push(Action::ToggleQueuePanel);
    }
    // A dragged song dropped on the queue button queues it, same as the
    // "Add to queue" menu item.
    if let Some(track) = queue_button.dnd_release_payload::<DragTrack>() {
        app.actions.push(Action::QueueMany {
            songs: track
                .items
                .iter()
                .map(|item| (item.uri().to_string(), item.name().to_string()))
                .collect(),
        });
    }
    let lyrics_supported = app
        .now_playing()
        .is_none_or(|now| !now.is_episode && crate::lyrics::supports_uri(&now.uri));
    let lyrics_button = ui
        .add_enabled_ui(lyrics_supported || app.show_lyrics_panel, |ui| {
            theme::icon_button(
                ui,
                Icon::Mic,
                18.0,
                if app.show_lyrics_panel {
                    palette.accent
                } else {
                    palette.secondary
                },
                palette.text,
                &gettext(app.locale, "Lyrics"),
            )
        })
        .inner
        .on_disabled_hover_text(gettext(app.locale, "No lyrics found for this track."));
    if lyrics_button.clicked() {
        app.actions.push(Action::ToggleLyricsPanel);
    }
    // Sharing is what the group is for, so it outlasts the activity button.
    let room = ui.min_rect().left() - ui.spacing().item_spacing.x - (18.0 + theme::ICON_BUTTON_PAD);
    if app.can_share_playing()
        && room - transport_right >= TRANSPORT_GAP
        && theme::icon_button(
            ui,
            Icon::Send,
            18.0,
            palette.secondary,
            palette.text,
            &gettext(app.locale, "Share with your group"),
        )
        .clicked()
    {
        app.actions.push(Action::SharePlaying);
    }
    // The Listening activity button is the first to go in a narrow window,
    // so it never crowds the transport.
    let left = ui.min_rect().left() - ui.spacing().item_spacing.x - (18.0 + theme::ICON_BUTTON_PAD);
    if left - transport_right >= TRANSPORT_GAP
        && theme::icon_button(
            ui,
            Icon::Users,
            18.0,
            if app.show_friends_panel {
                palette.accent
            } else {
                palette.secondary
            },
            palette.text,
            &gettext(app.locale, "Listening activity"),
        )
        .clicked()
    {
        app.actions.push(Action::ToggleFriendsPanel);
    }
}

#[cfg(test)]
mod player_bar_tint_tests {
    use super::*;
    use crate::theme::Palette;

    /// Run one frame at `time` and report the bar's actual fill.
    fn frame(ctx: &egui::Context, time: f64, panel: Color32, tint: Option<Color32>) -> Color32 {
        let mut fill = Color32::PLACEHOLDER;
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                ..Default::default()
            },
            |ui| fill = eased_fill(ui.ctx(), panel, tint),
        );
        output.textures_delta.clear();
        fill
    }

    #[test]
    fn scrolling_only_settles_the_island_a_little() {
        assert_eq!(scroll_dip(0.0), 0.0);
        assert!(scroll_dip(15.0) > 0.0);
        assert_eq!(scroll_dip(-90.0), scroll_dip(90.0));
        assert!(scroll_dip(90.0) <= 3.0);
        assert_eq!(scroll_dip(2000.0), 0.0, "a new page is not scrolling");
    }

    #[test]
    fn a_song_without_art_preserves_translucent_panel() {
        for panel in [
            Palette::dark().panel,
            Palette::light().panel,
            Color32::from_rgba_unmultiplied(80, 120, 180, 128),
        ] {
            let ctx = egui::Context::default();
            assert_eq!(frame(&ctx, 0.0, panel, None), panel);
            let art = Color32::from_rgb(200, 40, 90);
            frame(&ctx, 0.1, panel, Some(art));
            frame(&ctx, 0.6, panel, Some(art));
            assert_eq!(frame(&ctx, 0.7, panel, None).a(), panel.a());
            assert_eq!(frame(&ctx, 1.2, panel, None), panel);
        }
    }

    #[test]
    fn the_first_frame_shows_the_tint_without_fading_in() {
        let ctx = egui::Context::default();
        let panel = Palette::dark().panel;
        let art = Color32::from_rgb(200, 40, 90);
        assert_eq!(
            frame(&ctx, 0.0, panel, Some(art)),
            super::super::blend(panel, art, TINT_STRENGTH)
        );
    }

    #[test]
    fn first_art_after_an_untinted_frame_fades_in() {
        let ctx = egui::Context::default();
        let panel = Palette::dark().panel;
        let art = Color32::from_rgb(220, 140, 160);
        let target = super::super::blend(panel, art, TINT_STRENGTH);
        let fade = f64::from(TINT_FADE_SECONDS);

        assert_eq!(frame(&ctx, 0.0, panel, None), panel);
        assert_eq!(frame(&ctx, 0.1, panel, Some(art)), panel);
        let middle = frame(&ctx, 0.1 + fade / 2.0, panel, Some(art));
        assert_ne!(middle, panel);
        assert_ne!(middle, target);
        assert_eq!(frame(&ctx, 0.1 + fade, panel, Some(art)), target);
    }

    #[test]
    fn changing_songs_mid_fade_continues_from_the_visible_colour() {
        let ctx = egui::Context::default();
        let panel = Palette::dark().panel;
        let first = Color32::from_rgb(20, 40, 60);
        let second = Color32::from_rgb(220, 140, 160);
        let third = Color32::from_rgb(40, 230, 30);
        let first_fill = super::super::blend(panel, first, TINT_STRENGTH);
        let second_fill = super::super::blend(panel, second, TINT_STRENGTH);
        let third_fill = super::super::blend(panel, third, TINT_STRENGTH);
        let fade = f64::from(TINT_FADE_SECONDS);

        assert_eq!(frame(&ctx, 0.0, panel, Some(first)), first_fill);
        assert_eq!(frame(&ctx, 0.05, panel, Some(second)), first_fill);
        let middle = frame(&ctx, 0.2, panel, Some(second));
        assert_ne!(middle, first_fill);
        assert_ne!(middle, second_fill);
        assert_eq!(frame(&ctx, 0.2, panel, Some(third)), middle);
        assert_ne!(frame(&ctx, 0.2 + fade / 2.0, panel, Some(third)), middle);
        assert_eq!(frame(&ctx, 0.2 + fade, panel, Some(third)), third_fill);
    }

    #[test]
    fn a_new_session_does_not_reuse_the_previous_tint() {
        let ctx = egui::Context::default();
        let panel = Palette::dark().panel;
        let first = Color32::from_rgb(20, 40, 60);
        let second = Color32::from_rgb(220, 140, 160);
        let next_session = Color32::from_rgb(40, 230, 30);

        frame(&ctx, 0.0, panel, Some(first));
        frame(&ctx, 0.1, panel, Some(second));
        assert_ne!(
            frame(&ctx, 0.2, panel, Some(second)),
            super::super::blend(panel, second, TINT_STRENGTH)
        );

        end_tint_session(&ctx);
        assert_eq!(
            frame(&ctx, 0.21, panel, Some(next_session)),
            super::super::blend(panel, next_session, TINT_STRENGTH)
        );

        end_tint_session(&ctx);
        assert_eq!(frame(&ctx, 0.22, panel, None), panel);
    }

    /// However light or dark the cover or the theme's accent, the
    /// visualizer's colours stay in the band the theme's text reads against,
    /// and keep their hue.
    #[test]
    fn visualizer_colours_stay_behind_the_words() {
        let luminance = |colour: Color32| {
            let linear = egui::Rgba::from(colour);
            0.2126 * linear.r() + 0.7152 * linear.g() + 0.0722 * linear.b()
        };
        for base in [
            Color32::from_rgb(255, 240, 80),
            Color32::from_rgb(20, 30, 90),
            Color32::WHITE,
            Color32::BLACK,
            Color32::from_rgb(30, 215, 96),
        ] {
            let art = [[base.r(), base.g(), base.b()]];
            for (art, accent) in [(Some(&art[..]), Color32::RED), (None, base)] {
                for colour in vis_colours(art, accent, true) {
                    assert!(
                        luminance(colour) <= DARK_CEILING + 0.01,
                        "{base:?} on dark: {colour:?}"
                    );
                }
                for colour in vis_colours(art, accent, false) {
                    assert!(
                        (LIGHT_FLOOR - 0.01..=LIGHT_CEILING + 0.01).contains(&luminance(colour)),
                        "{base:?} on light: {colour:?}"
                    );
                }
            }
        }
        // A yellow cover stays yellow, only deeper.
        let low = vis_colours(Some(&[[255, 240, 80]]), Color32::RED, true)[0];
        assert!(low.r() > low.b() && low.g() > low.b(), "{low:?}");
    }

    /// With colour from album art the bars take the cover's own colours,
    /// its accent at the bass and its last colour at the treble, and a grey
    /// cover's bars stay grey. Without, they turn the theme's accent.
    #[test]
    fn visualizer_sweeps_across_the_covers_colours() {
        let art = [[200, 40, 40], [40, 200, 60], [40, 40, 200]];
        let colours = vis_colours(Some(&art), Color32::WHITE, true);
        assert_eq!(colours.len(), 3);
        let [red, green, blue] = [colours[0], colours[1], colours[2]];
        assert!(red.r() > red.g() && red.r() > red.b(), "{red:?}");
        assert!(green.g() > green.r() && green.g() > green.b(), "{green:?}");
        assert!(blue.b() > blue.r() && blue.b() > blue.g(), "{blue:?}");
        assert_eq!(swept(&colours, 0.0), red);
        assert_eq!(swept(&colours, 0.5), green);
        assert_eq!(swept(&colours, 1.0), blue);
        assert_eq!(swept(&colours[..1], 0.7), red);

        let spread = |c: Color32| c.r().max(c.g()).max(c.b()) - c.r().min(c.g()).min(c.b());
        for cover in [[150, 140, 140], [40, 20, 8]] {
            let grey = vis_colours(Some(&[cover]), Color32::RED, true)[0];
            assert!(spread(grey) < 4, "{cover:?} stays grey: {grey:?}");
        }
        // A grey accent gives the bass to the cover's hue.
        let colours = vis_colours(
            Some(&[[150, 140, 140], [200, 40, 40]]),
            Color32::WHITE,
            true,
        );
        assert!(colours[0].r() > colours[0].g() * 2, "{colours:?}");
        assert!(spread(colours[1]) < 24, "{colours:?}");

        let accent = Color32::from_rgb(30, 215, 96);
        assert_eq!(vis_colours(None, accent, true).len(), 2);
    }
}

#[cfg(test)]
mod island_tests {
    use super::*;

    fn shown(uri: &str, next: Option<&str>) -> Shown {
        Shown {
            owner: Some("alice".into()),
            uri: uri.into(),
            title: uri.into(),
            subtitle: String::new(),
            art: None,
            next: next.map(str::to_string),
        }
    }

    /// The queue's first song moving up is Next, the old song coming back at
    /// the head of the queue is Previous, and a song from anywhere else
    /// replaced what was playing.
    #[test]
    fn a_song_change_reads_as_next_previous_or_replace() {
        let before = shown("spotify:track:a", Some("spotify:track:b"));
        assert_eq!(
            swipe_for(&before, "spotify:track:b", Some("spotify:track:c")),
            Swipe::Next
        );
        assert_eq!(
            swipe_for(&before, "spotify:track:z", Some("spotify:track:a")),
            Swipe::Previous
        );
        assert_eq!(
            swipe_for(&before, "soundcloud:track:9", None),
            Swipe::Replace
        );
        let alone = shown("spotify:track:a", None);
        assert_eq!(swipe_for(&alone, "spotify:track:b", None), Swipe::Replace);
    }

    /// Account A's song caught mid-swipe is dropped the moment B is the
    /// account, without waiting for a sign-out frame or the swipe's end.
    #[test]
    fn another_account_never_sees_a_song_leaving() {
        let leaving = Leaving {
            shown: shown("spotify:track:a", None),
            swipe: Swipe::Replace,
            transition: Transition::at(10.0, 0.42),
        };
        let mid = 10.2;
        assert!(still_leaving(Some(leaving.clone()), Some("alice"), mid).is_some());
        assert!(still_leaving(Some(leaving.clone()), Some("bob"), mid).is_none());
        assert!(still_leaving(Some(leaving.clone()), None, mid).is_none());
        assert!(still_leaving(Some(leaving), Some("alice"), 11.0).is_none());
    }

    #[test]
    fn the_island_floats_inside_its_strip() {
        let strip = Rect::from_min_size(pos2(0.0, 700.0), vec2(1280.0, theme::PLAYER_BAR_HEIGHT));
        let island = island_rect(strip);
        assert_eq!(island.width(), ISLAND_MAX_WIDTH);
        assert_eq!(island.bottom(), strip.bottom() - ISLAND_MARGIN);
        assert_eq!(island.top(), strip.top() + ISLAND_MARGIN);
        let narrow = island_rect(Rect::from_min_size(strip.min, vec2(600.0, strip.height())));
        assert_eq!(narrow.width(), 600.0 - ISLAND_MARGIN * 2.0);
    }
}

/// Whether the music here is someone else's to move.
fn controls_locked(app: &App) -> bool {
    app.friends_feed
        .profile
        .as_ref()
        .is_some_and(|me| app.live.controls_locked(&me.user_id))
}

/// A control's tooltip, saying what it does in a party rather than what it usually does.
fn locked_hint(app: &App, usual: &'static str) -> String {
    if !controls_locked(app) {
        return gettext(app.locale, usual).into_owned();
    }
    gettext(
        app.locale,
        if usual == "Next" {
            "Ask the host to skip"
        } else {
            "Only the host controls the music"
        },
    )
    .into_owned()
}
