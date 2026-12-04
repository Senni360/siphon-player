//! Shared palette, typography, icons, and base widgets.
//!
//! Inter provides real font weights, and Lucide provides a consistent icon set.
//! All colors use [`Palette`] so light, dark, and album-art-tinted themes stay
//! consistent.

use crate::i18n::{Locale, gettext};
use egui::{Color32, CornerRadius, Response, Sense, Stroke, Vec2};
use std::borrow::Cow;

/// A palette file from the themes directory.
pub type CustomTheme = fastframe_theme::CustomTheme<Palette>;
/// The palette files, and the Omarchy palette where the desktop has one.
pub type Catalog = fastframe_theme::Catalog<Palette>;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Palette {
    pub dark: bool,
    pub window: Color32,
    pub panel: Color32,
    pub surface: Color32,
    pub surface_hover: Color32,
    pub surface_active: Color32,
    pub outline: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub on_accent: Color32,
    pub danger: Color32,
    pub warning: Color32,
    pub overlay: Color32,
    pub shadow: Color32,
    /// The colour a page's header fades from when album art does not tint
    /// it; its alpha is the strength. Transparent leaves the plain window.
    #[serde(default)]
    pub tint: Color32,
}

impl Palette {
    /// Siphon's dark theme: a neutral zinc ramp. The only hues in the
    /// chrome are the source colours on titles (`ui::kit::source`), so the
    /// accent is the text colour itself rather than a brand green.
    pub fn dark() -> Self {
        Self {
            dark: true,
            window: Color32::from_rgb(0x0b, 0x0b, 0x0c),
            panel: Color32::from_rgb(0x12, 0x12, 0x14),
            surface: Color32::from_rgb(0x17, 0x17, 0x1a),
            surface_hover: Color32::from_rgb(0x1f, 0x1f, 0x23),
            surface_active: Color32::from_rgb(0x28, 0x28, 0x2d),
            outline: Color32::from_rgb(0x23, 0x23, 0x27),
            text: Color32::from_rgb(0xed, 0xed, 0xef),
            secondary: Color32::from_rgb(0xa1, 0xa1, 0xaa),
            dim: Color32::from_rgb(0x8a, 0x8a, 0x93),
            accent: Color32::from_rgb(0xfa, 0xfa, 0xfa),
            accent_hover: Color32::WHITE,
            on_accent: Color32::from_rgb(0x09, 0x09, 0x0b),
            danger: Color32::from_rgb(0xf5, 0x71, 0x7f),
            warning: Color32::from_rgb(0xf2, 0xb8, 0x5c),
            overlay: Color32::from_rgb(0x18, 0x18, 0x1b),
            shadow: Color32::from_black_alpha(140),
            tint: Color32::TRANSPARENT,
        }
    }

    /// Siphon's light theme, the same ramp from the other end.
    pub fn light() -> Self {
        Self {
            dark: false,
            window: Color32::from_rgb(0xf6, 0xf6, 0xf7),
            panel: Color32::from_rgb(0xff, 0xff, 0xff),
            surface: Color32::from_rgb(0xef, 0xef, 0xf1),
            surface_hover: Color32::from_rgb(0xe7, 0xe7, 0xea),
            surface_active: Color32::from_rgb(0xde, 0xde, 0xe2),
            outline: Color32::from_rgb(0xe4, 0xe4, 0xe7),
            text: Color32::from_rgb(0x09, 0x09, 0x0b),
            secondary: Color32::from_rgb(0x52, 0x52, 0x5b),
            dim: Color32::from_rgb(0x6b, 0x6b, 0x73),
            accent: Color32::from_rgb(0x18, 0x18, 0x1b),
            accent_hover: Color32::from_rgb(0x27, 0x27, 0x2a),
            on_accent: Color32::from_rgb(0xfa, 0xfa, 0xfa),
            danger: Color32::from_rgb(0xd6, 0x3b, 0x4c),
            warning: Color32::from_rgb(0x9a, 0x64, 0x00),
            overlay: Color32::from_rgb(0xff, 0xff, 0xff),
            shadow: Color32::from_black_alpha(50),
            tint: Color32::TRANSPARENT,
        }
    }

    /// A colour derived from album art, softened so it can sit behind text.
    pub fn tint_from_art(&self, rgb: [u8; 3]) -> Color32 {
        let [r, g, b] = rgb.map(|c| c as f32 / 255.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let lightness = (max + min) / 2.0;
        let target = if self.dark { 0.30 } else { 0.72 };
        let (r, g, b) = if lightness < 0.01 {
            (target, target, target)
        } else {
            let scale = target / lightness;
            (
                (r * scale).min(1.0),
                (g * scale).min(1.0),
                (b * scale).min(1.0),
            )
        };
        Color32::from_rgb((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
    }
}

impl fastframe_theme::Palette for Palette {
    fn base(base: fastframe_theme::Base) -> Self {
        match base {
            fastframe_theme::Base::Dark => Self::dark(),
            fastframe_theme::Base::Light => Self::light(),
        }
    }

    fn set(&mut self, name: &str, color: Color32) -> bool {
        match name {
            "window" => self.window = color,
            "panel" => self.panel = color,
            "surface" => self.surface = color,
            "surface_hover" => self.surface_hover = color,
            "surface_active" => self.surface_active = color,
            "outline" => self.outline = color,
            "text" => self.text = color,
            "secondary" => self.secondary = color,
            "dim" => self.dim = color,
            "accent" => self.accent = color,
            "accent_hover" => self.accent_hover = color,
            "on_accent" => self.on_accent = color,
            "danger" => self.danger = color,
            "warning" => self.warning = color,
            "overlay" => self.overlay = color,
            "shadow" => self.shadow = color,
            "tint" => self.tint = color,
            _ => return false,
        }
        true
    }

    /// Menus, tooltips and dialogs follow a file's window when it leaves
    /// `overlay` out, as Omarchy's template and the shared palettes do:
    /// otherwise they kept Siphon's own blue-grey on every other theme.
    /// The proportions are the built-in palettes': a step above the window
    /// toward the text in dark ones, the panel in light ones.
    fn derive(&mut self, given: &std::collections::BTreeSet<&str>) {
        if given.contains("overlay") || !given.contains("window") {
            return;
        }
        self.overlay = if self.dark {
            self.window.lerp_to_gamma(self.text, 0.08)
        } else {
            self.panel
        };
    }
}

impl fastframe_theme::PaletteBase for Palette {
    fn palette_base(&self) -> fastframe_theme::Base {
        fastframe_theme::Base::from_dark(self.dark)
    }
}

/// The palettes Follow system shows in light and dark mode.
pub type ThemePair = fastframe_theme::Pair<Palette>;

/// Adds the desktop's palettes to a normal launch: the eight shared palettes,
/// installed into the themes folder as files on the first launch, and
/// Omarchy's on Linux, with the packaged template and hook installed for the
/// user.
pub fn enable_desktop_themes(catalog: &mut Catalog) {
    catalog.enable_desktop_themes(fastframe_theme::DesktopThemes {
        slug: "siphon",
        omarchy_template: include_str!("../contrib/omarchy/siphon.json.tpl"),
        // The template has not changed since it first shipped.
        omarchy_previous_templates: &[],
        presets: true,
    });
}

/// The status line under the Theme setting, empty when all is well.
pub fn catalog_detail(
    catalog: &Catalog,
    locale: Locale,
    selected: Option<&str>,
) -> Cow<'static, str> {
    status_detail(catalog.status(selected), locale)
}

/// The status line under a Follow system light or dark theme setting.
pub fn pair_detail(
    catalog: &Catalog,
    locale: Locale,
    pair: &ThemePair,
    base: fastframe_theme::Base,
) -> Cow<'static, str> {
    status_detail(pair.status(base, catalog), locale)
}

fn status_detail(status: Option<fastframe_theme::Status>, locale: Locale) -> Cow<'static, str> {
    use fastframe_theme::{Problem, Status};
    let Some(status) = status else {
        return Cow::Borrowed("");
    };
    match status {
        Status::Loading => gettext(locale, "Loading local themes…"),
        Status::SelectedUnavailable => gettext(
            locale,
            "The selected theme is unavailable. Keeping the last usable appearance. See the log for details.",
        ),
        Status::Problem(Problem::Unreadable) => gettext(
            locale,
            "The themes folder could not be read. See the log for details.",
        ),
        Status::Problem(Problem::TooManyEntries) => gettext(
            locale,
            "The themes folder has more than 512 entries. Keep fewer files there to list the custom palettes.",
        ),
        Status::Problem(Problem::TooManyThemes) => gettext(
            locale,
            "Only 128 custom palettes can be listed. Keep fewer JSON files in the themes folder to see the rest.",
        ),
        Status::Problem(Problem::OmarchyUnreadable) => gettext(
            locale,
            "The Omarchy palette could not be loaded. Keeping the last usable appearance. See the log for details.",
        ),
        Status::Problem(_) => gettext(
            locale,
            "Custom themes could not be loaded. Run siphon reload-themes to try again.",
        ),
    }
}

pub const RADIUS: u8 = 8;
pub const RADIUS_SMALL: u8 = 4;
pub const ROW_HEIGHT: f32 = 56.0;
pub const COMPACT_ROW_HEIGHT: f32 = 48.0;
/// The compact track list: one line, no cover.
pub const THIN_ROW_HEIGHT: f32 = 36.0;
/// The strip at the window's foot that holds the floating player island.
pub const PLAYER_BAR_HEIGHT: f32 = 100.0;
/// The narrowest either right-hand panel goes. The queue and the lyrics
/// take the same edge and swap places there, so a width that suits one
/// has to suit the other, or the window would jump on the swap.
pub const SIDE_PANEL_MIN_WIDTH: f32 = 280.0;
pub const TOP_BAR_HEIGHT: f32 = 56.0;
pub const CUSTOM_TOP_BAR_HEIGHT: f32 = 48.0;

/// Keep the custom Windows header close to its 36-point caption controls.
/// Linux's custom title bar keeps the ordinary height.
pub fn top_bar_height() -> f32 {
    if cfg!(windows) && fastframe_titlebar::enabled() {
        CUSTOM_TOP_BAR_HEIGHT
    } else {
        TOP_BAR_HEIGHT
    }
}

/// macOS hides the titlebar and draws the window content all the way to the
/// top edge, so whatever sits at the top of the window has to leave room for
/// the traffic lights. Zero everywhere else, and in fullscreen, where the
/// buttons are gone.
pub fn titlebar_inset(ctx: &egui::Context) -> f32 {
    if cfg!(target_os = "macos") && !ctx.input(|input| input.viewport().fullscreen.unwrap_or(false))
    {
        28.0
    } else {
        0.0
    }
}

pub fn regular(size: f32) -> egui::FontId {
    fastframe_fonts::Weight::Regular.font_id(size)
}

pub fn medium(size: f32) -> egui::FontId {
    fastframe_fonts::Weight::Medium.font_id(size)
}

pub fn semibold(size: f32) -> egui::FontId {
    fastframe_fonts::Weight::SemiBold.font_id(size)
}

pub fn bold(size: f32) -> egui::FontId {
    fastframe_fonts::Weight::Bold.font_id(size)
}

/// How the desktop renders text, read once per process.
///
/// Tests use the platform's default instead of asking the desktop, so they
/// neither wait on D-Bus nor depend on the machine's settings.
pub fn text_rendering() -> fastframe_text::TextRendering {
    static RENDERING: std::sync::OnceLock<fastframe_text::TextRendering> =
        std::sync::OnceLock::new();
    *RENDERING.get_or_init(|| {
        if cfg!(test) {
            fastframe_text::TextRendering::platform_default()
        } else {
            fastframe_text::detect()
        }
    })
}

/// Install fonts, icons, and the base style once.
pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    egui_extras::install_image_loaders(ctx);
    fastframe_icons::install::<Icon>(ctx);
    fastframe_titlebar::install(ctx);
    // Colour emoji over every text egui draws (see `crate::emoji`).
    ctx.add_plugin(fastframe_emoji::EmojiPlugin::default());
}

/// Applies the palette to egui's own widgets so dialogs, menus, and text
/// fields agree with the custom views.
pub fn apply(ctx: &egui::Context, palette: &Palette) {
    let mut style = (*ctx.global_style()).clone();
    apply_to_style(&mut style, palette);
    ctx.set_global_style(style);
}

/// Applies a palette to this view and children without changing global style.
pub fn apply_local(ui: &mut egui::Ui, palette: &Palette) {
    apply_to_style(ui.style_mut(), palette);
}

fn apply_to_style(style: &mut egui::Style, palette: &Palette) {
    let visuals = &mut style.visuals;
    *visuals = if palette.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.dark_mode = palette.dark;
    // Glyph coverage, hinting and sub-pixel positions as the desktop draws
    // them: linear coverage in both themes on Linux, where egui's dark curve
    // (2c - c²) made text heavier than GTK's.
    text_rendering().apply_to_visuals(visuals);
    visuals.panel_fill = palette.panel;
    visuals.window_fill = palette.overlay;
    visuals.extreme_bg_color = palette.surface;
    visuals.faint_bg_color = palette.surface;
    visuals.code_bg_color = palette.surface;
    visuals.override_text_color = Some(palette.text);
    visuals.weak_text_color = Some(palette.secondary);
    visuals.hyperlink_color = palette.text;
    visuals.selection.bg_fill = palette.accent.gamma_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, palette.accent);
    visuals.window_stroke = Stroke::new(1.0, palette.outline);
    visuals.window_corner_radius = CornerRadius::same(RADIUS + 2);
    visuals.menu_corner_radius = CornerRadius::same(RADIUS);
    visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 24,
        spread: 0,
        color: palette.shadow,
    };
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: palette.shadow,
    };
    let corner = CornerRadius::same(RADIUS_SMALL + 2);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = corner;
        widget.bg_stroke = Stroke::NONE;
        widget.fg_stroke = Stroke::new(1.0, palette.text);
        widget.expansion = 0.0;
    }
    visuals.widgets.noninteractive.corner_radius = corner;
    visuals.widgets.noninteractive.bg_fill = palette.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.outline);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.inactive.bg_fill = palette.surface;
    visuals.widgets.inactive.weak_bg_fill = palette.surface;
    visuals.widgets.hovered.bg_fill = palette.surface_hover;
    visuals.widgets.hovered.weak_bg_fill = palette.surface_hover;
    visuals.widgets.active.bg_fill = palette.surface_active;
    visuals.widgets.active.weak_bg_fill = palette.surface_active;
    visuals.widgets.open.bg_fill = palette.surface_hover;
    visuals.widgets.open.weak_bg_fill = palette.surface_hover;
    visuals.text_cursor.stroke = Stroke::new(2.0, palette.accent);
    visuals.striped = false;
    visuals.slider_trailing_fill = true;
    visuals.handle_shape = egui::style::HandleShape::Circle;

    use egui::FontFamily::{Monospace, Proportional};
    use egui::{FontId, TextStyle};
    style.text_styles = [
        (TextStyle::Small, FontId::new(11.5, Proportional)),
        (TextStyle::Body, FontId::new(14.0, Proportional)),
        (TextStyle::Button, FontId::new(14.0, Proportional)),
        (TextStyle::Heading, FontId::new(22.0, Proportional)),
        (TextStyle::Monospace, FontId::new(13.0, Monospace)),
    ]
    .into();
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.interact_size = Vec2::new(40.0, 28.0);
    style.spacing.menu_margin = egui::Margin::same(6);
    style.spacing.window_margin = egui::Margin::same(16);
    style.spacing.scroll = egui::style::ScrollStyle {
        bar_width: 8.0,
        floating_width: 6.0,
        floating_allocated_width: 0.0,
        handle_min_length: 28.0,
        bar_inner_margin: 3.0,
        bar_outer_margin: 2.0,
        dormant_background_opacity: 0.0,
        dormant_handle_opacity: 0.0,
        active_background_opacity: 0.0,
        active_handle_opacity: 0.55,
        interact_handle_opacity: 0.85,
        foreground_color: true,
        ..egui::style::ScrollStyle::floating()
    };
    style.interaction.selectable_labels = false;
    style.interaction.tooltip_delay = 0.4;
    style.animation_time = crate::motion::ANIMATION_TIME;
    style.url_in_tooltip = false;
}

/// The monochrome emoji face, shared by egui's fonts and the Winamp playlist's
/// pixel text so the binary carries it once.
pub(crate) const NOTO_EMOJI: &[u8] = include_bytes!("../assets/fonts/NotoEmoji.ttf");

/// Inter at its four weights with the monochrome emoji face right behind it
/// (so every emoji wears the same style, ahead of egui's own pair), then the
/// installed faces for the scripts Inter lacks, drawn the way the desktop
/// renders text.
fn install_fonts(ctx: &egui::Context) {
    let emoji = egui::FontData::from_static(NOTO_EMOJI);
    let mut fonts = fastframe_fonts::FontSetup::default()
        .companion("noto_emoji", std::sync::Arc::new(emoji))
        .definitions();
    text_rendering().apply_to(&mut fonts);
    ctx.set_fonts(fonts);
}

fastframe_icons::icons! {
    /// Every icon the interface draws. The shared Lucide icons come from
    /// fastframe-icons; the rest are Siphon's own files.
    pub enum Icon {
        prefix: "spotifast-icon-",
        directory: "../assets/icons/",
        Activity => "activity",
        ArrowLeft => lucide "arrow-left",
        ArrowRight => "arrow-right",
        AudioLines => "audio-lines",
        BadgeCheck => "badge-check",
        Bookmark => "bookmark",
        BookmarkFilled => "bookmark-filled",
        Car => "car",
        Cast => "cast",
        Check => lucide "check",
        ChevronDown => lucide "chevron-down",
        ChevronLeft => lucide "chevron-left",
        ChevronRight => lucide "chevron-right",
        ChevronUp => lucide "chevron-up",
        CircleAlert => lucide "circle-alert",
        CircleCheck => lucide "circle-check",
        CirclePlay => "circle-play",
        CirclePlus => "circle-plus",
        CircleX => lucide "circle-x",
        Clock => lucide "clock",
        Compass => "compass",
        Copy => lucide "copy",
        Disc => "disc-3",
        Download => "download",
        Ellipsis => lucide "ellipsis",
        Expand => "expand",
        Eye => "eye",
        EyeOff => "eye-off",
        ExternalLink => lucide "external-link",
        FileText => "file-text",
        Gamepad => "gamepad-2",
        Globe => "globe",
        GripVertical => "grip-vertical",
        Headphones => "headphones",
        Heart => "heart",
        HeartFilled => "heart-filled",
        House => "house",
        Info => lucide "info",
        Laptop => "laptop",
        Library => "library",
        LayoutGrid => "layout-grid",
        LayoutList => "layout-list",
        ListEnd => "list-end",
        ListMusic => "list-music",
        ListPlus => "list-plus",
        ListVideo => "list-video",
        Loader => "loader-circle",
        Lock => lucide "lock",
        LogOut => lucide "log-out",
        Mic => lucide "mic",
        Minus => lucide "minus",
        Monitor => lucide "monitor",
        Moon => lucide "moon",
        Music => "music",
        Pause => lucide "pause",
        PauseFilled => "pause-filled",
        PanelLeft => lucide "panel-left",
        Pin => lucide "pin",
        PinOff => lucide "pin-off",
        Pencil => lucide "pencil",
        Play => lucide "play",
        PlayFilled => "play-filled",
        Plus => lucide "plus",
        Radio => "radio",
        Refresh => lucide "refresh-cw",
        Repeat => "repeat",
        Repeat1 => "repeat-1",
        Search => lucide "search",
        Settings => lucide "settings",
        Shrink => "shrink",
        Shuffle => "shuffle",
        SkipBack => "skip-back",
        SkipBackFilled => "skip-back-filled",
        SkipForward => "skip-forward",
        SkipForwardFilled => "skip-forward-filled",
        Smartphone => lucide "smartphone",
        Sparkles => "sparkles",
        Speaker => "speaker",
        Square => "square",
        SquarePen => lucide "square-pen",
        Sun => lucide "sun",
        Tablet => "tablet",
        Trash => lucide "trash-2",
        TrendingUp => "trending-up",
        Tv => "tv",
        User => lucide "user",
        Users => lucide "users",
        MessageCircle => "message-circle",
        Send => "send",
        FileAudio => "grip-file",
        Volume => "volume",
        Volume1 => "volume-1",
        Volume2 => lucide "volume-2",
        VolumeX => lucide "volume-x",
        Watch => "watch",
        WifiOff => "wifi-off",
        X => lucide "x",
        Zap => "zap",
    }
}

/// A static icon.
pub fn icon(ui: &mut egui::Ui, icon: Icon, size: f32, color: Color32) -> Response {
    ui.add(icon.image(color, size))
}

/// Paints an icon centred in `rect` without allocating space.
pub fn paint_icon(ui: &egui::Ui, icon: Icon, rect: egui::Rect, size: f32, color: Color32) {
    let icon_rect = egui::Rect::from_center_size(
        rect.center() + play_glyph_offset(icon, size),
        Vec2::splat(size),
    );
    icon.image(color, size).paint_at(ui, icon_rect);
}

/// Make keyboard focus visible without changing the control's layout.
pub fn focus_ring(ui: &egui::Ui, response: &Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(2.0),
            4.0,
            ui.visuals().selection.stroke,
            egui::StrokeKind::Outside,
        );
    }
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
}

/// The padding [`icon_button`] keeps around its glyph on every side. A
/// caller that places an icon button inside a fixed box must give the box
/// at least `size + ICON_BUTTON_PAD`: in a tighter one, egui clamps the
/// centered layout to the box's top edge and the glyph lands off-center.
pub const ICON_BUTTON_PAD: f32 = 12.0;

/// What `icon` does when it is pointed at and pressed.
fn icon_gesture(icon: Icon) -> crate::ui::kit::motion::Gesture {
    use crate::ui::kit::motion::Gesture;
    let turn = |hover_turn, press_turn| Gesture {
        hover_turn,
        press_turn,
        ..Default::default()
    };
    let lean = |x, y| Gesture {
        hover_move: (x, y),
        ..Default::default()
    };
    match icon {
        Icon::Settings => turn(40.0, 90.0),
        Icon::Refresh | Icon::Repeat | Icon::Repeat1 => turn(16.0, 360.0),
        Icon::Plus | Icon::CirclePlus | Icon::X | Icon::CircleX => turn(90.0, 0.0),
        Icon::Sun | Icon::Moon => turn(24.0, 180.0),
        Icon::Compass | Icon::Disc | Icon::Globe => turn(30.0, 0.0),
        Icon::Search | Icon::Pencil | Icon::SquarePen => turn(-12.0, 0.0),
        Icon::Pin | Icon::PinOff => turn(18.0, 0.0),
        Icon::ChevronLeft | Icon::ArrowLeft => lean(-2.0, 0.0),
        Icon::ChevronRight | Icon::ArrowRight | Icon::LogOut | Icon::ListEnd => lean(2.0, 0.0),
        Icon::ChevronUp => lean(0.0, -2.0),
        Icon::ChevronDown => lean(0.0, 2.0),
        Icon::ExternalLink | Icon::Send => Gesture {
            hover_move: (1.5, -1.5),
            ..Default::default()
        },
        Icon::Mic => lean(0.0, -1.5),
        Icon::Download => Gesture {
            hover_move: (0.0, 1.5),
            press_dip: 4.0,
            ..Default::default()
        },
        Icon::Copy | Icon::ListPlus => Gesture {
            press_dip: 3.0,
            ..Default::default()
        },
        Icon::Shuffle => Gesture {
            press_flip: true,
            ..Default::default()
        },
        Icon::Trash => Gesture {
            hover_turn: -8.0,
            press_shake: 2.5,
            ..Default::default()
        },
        _ => Gesture::default(),
    }
}

/// A frameless icon control whose colour lifts on hover.
pub fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    size: f32,
    color: Color32,
    hover: Color32,
    tooltip: &str,
) -> Response {
    let edge = size + ICON_BUTTON_PAD;
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(edge), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tooltip)
    });
    if ui.is_rect_visible(rect) {
        // The colour eases to its hover shade, and a press sinks the icon
        // and lets it spring back on release.
        let motion = crate::ui::kit::motion::FEEDBACK;
        let lit = crate::ui::kit::motion::toward(
            ui.ctx(),
            response.id.with("lit"),
            response.hovered() || response.has_focus(),
            motion,
        );
        let tint = crate::ui::blend(color, hover, lit);
        // Pointing lifts the icon a little and pressing sinks it, both on a
        // spring, so it bounces back into place when released.
        let scale = crate::ui::kit::motion::spring(
            ui.ctx(),
            response.id.with("scale"),
            if response.is_pointer_button_down_on() {
                0.84
            } else if response.hovered() {
                1.1
            } else {
                1.0
            },
            crate::ui::kit::motion::LIVELY,
        );
        use crate::ui::kit::motion;
        let gesture = icon_gesture(icon);
        // A control that changes its icon (a heart filling, volume muted) pops
        // the new one up through the old.
        let swap_id = response.id.with("swap");
        let was = ui.ctx().data(|data| data.get_temp::<Icon>(swap_id));
        if was.is_some_and(|was| was != icon) {
            ui.ctx()
                .data_mut(|data| data.insert_temp(swap_id.with("from"), was));
            let takes = if gesture.press_turn != 0.0 {
                motion::GESTURE
            } else if icon == Icon::HeartFilled {
                motion::LIKE
            } else {
                motion::POP
            };
            motion::begin(ui.ctx(), swap_id.with("run"), takes);
        }
        ui.ctx().data_mut(|data| data.insert_temp(swap_id, icon));
        let swapping = motion::running(ui.ctx(), swap_id.with("run"));
        if let Some(t) = swapping {
            let from = ui
                .ctx()
                .data(|data| data.get_temp::<Icon>(swap_id.with("from")));
            if gesture.press_turn != 0.0 {
                // A control that turns (Repeat changing mode) keeps turning
                // while its glyph changes, rather than popping in place.
                let angle = gesture.press_turn.to_radians() * t;
                let at = egui::Rect::from_center_size(rect.center(), Vec2::splat(size));
                if let Some(from) = from {
                    from.image(tint.gamma_multiply(1.0 - t), size)
                        .rotate(angle, Vec2::splat(0.5))
                        .paint_at(ui, at);
                }
                icon.image(tint.gamma_multiply(t), size)
                    .rotate(angle, Vec2::splat(0.5))
                    .paint_at(ui, at);
            } else {
                if let Some(from) = from {
                    paint_icon(
                        ui,
                        from,
                        rect,
                        size * (1.0 - 0.5 * t),
                        tint.gamma_multiply(1.0 - t),
                    );
                }
                if icon == Icon::HeartFilled {
                    motion::sparks(ui.painter(), rect.center(), size * 1.05, t, tint);
                }
                paint_icon(
                    ui,
                    icon,
                    rect,
                    size * (0.5 + 0.5 * t) * motion::pop(t),
                    tint.gamma_multiply(t),
                );
            }
        } else if gesture == motion::Gesture::default() {
            paint_icon(ui, icon, rect, size * scale, tint);
        } else {
            let hover = motion::spring(
                ui.ctx(),
                response.id.with("gesture-hover"),
                if response.hovered() { 1.0 } else { 0.0 },
                motion::LIVELY,
            );
            let press_id = response.id.with("gesture-press");
            if response.clicked() {
                let started = motion::Transition::at(
                    ui.input(|input| input.time),
                    crate::motion::seconds(ui.ctx(), motion::GESTURE),
                );
                ui.ctx()
                    .data_mut(|data| data.insert_temp(press_id, started));
            }
            // The raw progress: the shake and dip have their own shapes.
            let press = motion::running(ui.ctx(), press_id).map(motion::unease);
            let (offset, angle) = motion::gesture_pose(gesture, hover, press);
            let shown = size * scale;
            // A flip narrows the glyph to its edge, and shows its mirror
            // through the middle half of the turn.
            let flip = press
                .filter(|_| gesture.press_flip)
                .map(|t| (t.clamp(0.0, 1.0) * std::f32::consts::TAU).cos());
            let width = flip.map_or(shown, |flip| shown * flip.abs().max(0.08));
            let at = egui::Rect::from_center_size(
                rect.center() + offset + play_glyph_offset(icon, shown),
                Vec2::new(width, shown),
            );
            let mut image = icon.image(tint, shown);
            if flip.is_some_and(|flip| flip < 0.0) {
                image = image.uv(egui::Rect::from_min_max(
                    egui::pos2(1.0, 0.0),
                    egui::pos2(0.0, 1.0),
                ));
            }
            if angle == 0.0 {
                image.paint_at(ui, at);
            } else {
                image.rotate(angle, Vec2::splat(0.5)).paint_at(ui, at);
            }
        }
    }
    focus_ring(ui, &response);
    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
}

/// How long Play takes to turn into Pause.
const PLAY_MORPH: f32 = 0.24;

/// Play as two pieces of one triangle, and Pause as two bars, corner for
/// corner, in fractions of the icon's size. Clockwise, as filling needs.
const PLAY_SHAPE: [[(f32, f32); 4]; 2] = [
    [(-0.28, -0.40), (0.07, -0.20), (0.07, 0.20), (-0.28, 0.40)],
    [(0.07, -0.20), (0.42, -0.01), (0.42, 0.01), (0.07, 0.20)],
];
const PAUSE_SHAPE: [[(f32, f32); 4]; 2] = [
    [(-0.30, -0.38), (-0.08, -0.38), (-0.08, 0.38), (-0.30, 0.38)],
    [(0.08, -0.38), (0.30, -0.38), (0.30, 0.38), (0.08, 0.38)],
];

/// Play at `pause` 0 and Pause at 1, the one reshaping into the other.
fn paint_play_pause(ui: &egui::Ui, center: egui::Pos2, size: f32, pause: f32, color: Color32) {
    let lerp = |a: f32, b: f32| a + (b - a) * pause;
    for (play, bar) in PLAY_SHAPE.iter().zip(PAUSE_SHAPE.iter()) {
        let points = play
            .iter()
            .zip(bar.iter())
            .map(|(from, to)| center + Vec2::new(lerp(from.0, to.0), lerp(from.1, to.1)) * size)
            .collect();
        // The outline rounds the corners a touch and hides the join between
        // the triangle's two pieces.
        ui.painter().add(egui::Shape::convex_polygon(
            points,
            color,
            Stroke::new(size * 0.05, color),
        ));
    }
}

/// The fill of a small control or tile: a thin veil that lets the page's
/// colour through, as the glass cards do. `lit` is 0 at rest and 1 pointed at.
pub fn frosted(palette: &Palette, lit: f32) -> Color32 {
    let (rest, hover) = if palette.dark {
        (20.0, 36.0)
    } else {
        (14.0, 26.0)
    };
    let alpha = (rest + (hover - rest) * lit.clamp(0.0, 1.0)) as u8;
    if palette.dark {
        Color32::from_white_alpha(alpha)
    } else {
        Color32::from_black_alpha(alpha)
    }
}

/// The hairline that keeps a [`frosted`] shape's edge readable.
pub fn frosted_edge(palette: &Palette) -> Stroke {
    let color = if palette.dark {
        Color32::from_white_alpha(16)
    } else {
        Color32::from_black_alpha(14)
    };
    Stroke::new(1.0, color)
}

/// Horizontal offset that optically centers play triangles.
///
/// Lucide includes a 1/24-width shift; a measured 3% shift centers the icon at
/// Siphon's sizes. Use this everywhere instead of per-call adjustments.
pub fn play_glyph_offset(icon: Icon, icon_size: f32) -> Vec2 {
    if matches!(icon, Icon::PlayFilled | Icon::Play) {
        Vec2::new(icon_size * (0.03 - 1.0 / 24.0), 0.0)
    } else {
        Vec2::ZERO
    }
}

/// The app's nested-U mark, shared with the Siphon extension, rasterised by
/// `util::app_icon_rgba` and drawn wherever the app shows its logo.
pub fn logo(ui: &egui::Ui, center: egui::Pos2, diameter: f32) {
    let ppp = ui.ctx().pixels_per_point();
    // The raster keeps two pixels of margin on each side of the mark.
    let pixels = (diameter * ppp).round() as usize + 4;
    let id = egui::Id::new(("spotifast-logo", pixels));
    let texture = ui
        .ctx()
        .data(|data| data.get_temp::<egui::TextureHandle>(id))
        .unwrap_or_else(|| {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [pixels, pixels],
                &crate::util::app_icon_rgba(pixels),
            );
            let texture =
                ui.ctx()
                    .load_texture("spotifast-logo", image, egui::TextureOptions::LINEAR);
            ui.ctx()
                .data_mut(|data| data.insert_temp(id, texture.clone()));
            texture
        });
    let side = pixels as f32 / ppp;
    let rect = egui::Rect::from_center_size(center, Vec2::splat(side));
    ui.painter().image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

pub fn circle_button(
    ui: &mut egui::Ui,
    icon: Icon,
    diameter: f32,
    fill: Color32,
    fill_hover: Color32,
    icon_color: Color32,
    tooltip: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tooltip)
    });
    if ui.is_rect_visible(rect) {
        use crate::ui::kit::motion;
        let ctx = ui.ctx();
        // The disc swells a little under the pointer and dips when pressed.
        let hovered = motion::toward(
            ctx,
            response.id.with("hover"),
            response.hovered(),
            motion::FEEDBACK,
        );
        let pressed = motion::toward(
            ctx,
            response.id.with("press"),
            response.is_pointer_button_down_on(),
            motion::PRESS,
        );
        // It stays exactly where it is: the disc only swells and brightens
        // under the pointer, and sinks a little while held.
        let radius = diameter / 2.0 * (1.0 + 0.04 * hovered - 0.06 * pressed);
        let fill = crate::ui::blend(fill, fill_hover, hovered);
        ui.painter().circle_filled(rect.center(), radius, fill);
        let icon_size = diameter * 0.46;
        if matches!(icon, Icon::PlayFilled | Icon::PauseFilled) {
            let pause = motion::toward(
                ctx,
                response.id.with("morph"),
                icon == Icon::PauseFilled,
                PLAY_MORPH,
            );
            let size = icon_size * (1.0 - 0.06 * pressed);
            paint_play_pause(ui, rect.center(), size, pause, icon_color);
            focus_ring(ui, &response);
            return if tooltip.is_empty() {
                response
            } else {
                response.on_hover_text(tooltip)
            };
        }
        // Any other icon grows in while the old one shrinks away.
        let swap_id = response.id.with("icon");
        let previous = ctx.data(|data| data.get_temp::<Icon>(swap_id));
        if previous.is_some_and(|previous| previous != icon) {
            ctx.data_mut(|data| data.insert_temp(swap_id.with("from"), previous));
            motion::begin(ctx, swap_id.with("swap"), motion::FEEDBACK);
        }
        ctx.data_mut(|data| data.insert_temp(swap_id, icon));
        let paint = |icon: Icon, scale: f32, alpha: f32| {
            let size = icon_size * scale;
            let offset = play_glyph_offset(icon, size);
            let icon_rect = egui::Rect::from_center_size(rect.center() + offset, Vec2::splat(size));
            icon.image(icon_color.gamma_multiply(alpha), size)
                .paint_at(ui, icon_rect);
        };
        match motion::running(ctx, swap_id.with("swap")) {
            Some(t) => {
                if let Some(from) = ctx.data(|data| data.get_temp::<Icon>(swap_id.with("from"))) {
                    paint(from, 1.0 - 0.5 * t, 1.0 - t);
                }
                paint(icon, 0.5 + 0.5 * t, t);
            }
            None => paint(icon, 1.0 - 0.06 * pressed, 1.0),
        }
    }
    focus_ring(ui, &response);
    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
}

/// A disc the size of a [`circle_button`] whose icon is replaced by a
/// spinner: the pressed play button itself shows that Spotify is reacting.
pub fn circle_spinner(
    ui: &mut egui::Ui,
    diameter: f32,
    fill: Color32,
    spin: Color32,
    tooltip: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::hover());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::ProgressIndicator,
            ui.is_enabled(),
            tooltip,
        )
    });
    if ui.is_rect_visible(rect) {
        ui.painter()
            .circle_filled(rect.center(), diameter / 2.0, fill);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
        ));
        spinner(&mut child, diameter * 0.55, spin);
    }
    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
}

/// The edge of a text field, plain enough to see on any surface, so a field
/// never reads as a line of text.
pub fn field_stroke(palette: &Palette) -> Stroke {
    Stroke::new(1.0, palette.text.gamma_multiply(0.16))
}

/// A pill-shaped text button: filled for the primary action, outlined otherwise.
pub fn pill_button(ui: &mut egui::Ui, palette: &Palette, label: &str, primary: bool) -> Response {
    let font = semibold(13.0);
    let color = if primary {
        palette.on_accent
    } else {
        palette.text
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, color);
    let padding = Vec2::new(18.0, 8.0);
    let size = galley.size() + padding * 2.0;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        use crate::ui::kit::motion;
        let lit = motion::toward(
            ui.ctx(),
            response.id.with("lit"),
            response.hovered(),
            motion::FEEDBACK,
        );
        let pressed = motion::toward(
            ui.ctx(),
            response.id.with("press"),
            response.is_pointer_button_down_on(),
            motion::PRESS,
        );
        let shown =
            egui::Rect::from_center_size(rect.center(), rect.size() * (1.0 - 0.03 * pressed));
        let radius = shown.height() / 2.0;
        if primary {
            let fill = crate::ui::blend(palette.accent, palette.accent_hover, lit);
            ui.painter().rect_filled(shown, radius, fill);
            if let Some(t) = motion::glint_on_hover(ui.ctx(), response.id, response.hovered()) {
                let shine = if palette.dark {
                    Color32::from_black_alpha(26)
                } else {
                    Color32::from_white_alpha(56)
                };
                motion::glint(ui.painter(), shown.shrink(1.0), t, shine);
            }
        } else {
            let stroke_color = crate::ui::blend(palette.dim, palette.text, lit);
            ui.painter().rect_stroke(
                shown,
                radius,
                Stroke::new(1.0, stroke_color),
                egui::StrokeKind::Inside,
            );
        }
        let pos = rect.center() - galley.size() / 2.0;
        ui.painter().galley(pos, galley, color);
    }
    focus_ring(ui, &response);
    response
}

/// What a [`pill_group`]'s chips ask of its pill this frame.
#[derive(Clone, Copy, Default)]
struct PillGroup {
    selected: Option<egui::Rect>,
}

fn pill_group_key() -> egui::Id {
    egui::Id::new("theme-pill-group")
}

/// Draws a row of [`soft_button`]s of which one is on, with one pill that slides
/// from chip to chip instead of each lighting by itself.
pub fn pill_group<R>(
    ui: &mut egui::Ui,
    palette: &Palette,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    use crate::ui::kit::motion;
    // Several groups can share a parent, as Search's two rows do: each has its
    // own pill, by its order among them.
    let frame = ui.ctx().cumulative_frame_nr();
    let count = ui.id().with("pill-groups-this-frame");
    let nth = ui.ctx().data_mut(|data| {
        let entry = data.get_temp_mut_or_insert_with(count, || (frame, 0_u32));
        if entry.0 != frame {
            *entry = (frame, 0);
        }
        entry.1 += 1;
        entry.1
    });
    let id = ui.id().with(("pill-group", nth));
    let origin = ui.max_rect().min;
    let slot = ui.painter().add(egui::Shape::Noop);
    ui.ctx()
        .data_mut(|data| data.insert_temp(pill_group_key(), PillGroup::default()));
    let result = add(ui);
    let group = ui
        .ctx()
        .data_mut(|data| data.remove_temp::<PillGroup>(pill_group_key()));
    if let Some(selected) = group.and_then(|group| group.selected) {
        let ctx = ui.ctx();
        let glide =
            |name: &str, target: f32| motion::spring(ctx, id.with(name), target, motion::LIVELY);
        // Measured from the row, not the window, so scrolling carries the pill
        // along exactly: only a change of chip moves it.
        let left = origin.x + glide("left", selected.left() - origin.x);
        let right = origin.x + glide("right", selected.right() - origin.x);
        let top = origin.y + glide("top", selected.top() - origin.y);
        let rect = egui::Rect::from_min_size(
            egui::pos2(left, top),
            egui::vec2(right - left, selected.height()),
        );
        ui.painter().set(
            slot,
            egui::epaint::RectShape::filled(rect, rect.height() / 2.0, palette.text),
        );
    }
    result
}

/// A muted button with an icon and label, for row and header actions.
pub fn soft_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    active: bool,
) -> Response {
    soft_button_inner(ui, palette, icon, label, active, false).0
}

/// A [`soft_button`] whose icon turns into a cross on hover, allowing the
/// entry to be dismissed. The returned flag reports clicks on that cross.
pub fn soft_button_dismiss(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Icon,
    label: &str,
) -> (Response, bool) {
    soft_button_inner(ui, palette, Some(icon), label, false, true)
}

/// The width `soft_button` gives a button without an icon, for laying out
/// a row of them before drawing it.
pub fn soft_button_width(ui: &egui::Ui, label: &str) -> f32 {
    let galley = crate::bidi::layout_line(ui.painter(), label, medium(13.0), Color32::WHITE);
    galley.size().x + 24.0
}

fn soft_button_inner(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    active: bool,
    dismissible: bool,
) -> (Response, bool) {
    let font = medium(13.0);
    let color = if active { palette.window } else { palette.text };
    let galley = crate::bidi::layout_line(ui.painter(), label, font, color);
    let icon_size = 15.0;
    let icon_width = if icon.is_some() { icon_size + 6.0 } else { 0.0 };
    let padding = Vec2::new(12.0, 7.0);
    let size = Vec2::new(galley.size().x + icon_width, galley.size().y) + padding * 2.0;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + padding.x + icon_size / 2.0, rect.center().y),
        Vec2::splat(icon_size),
    );
    // Claimed after the button, so the cross sits on top and keeps its own click.
    let dismiss = (dismissible && icon.is_some()).then(|| {
        let dismiss = ui.interact(
            icon_rect.expand(3.0),
            response.id.with("dismiss"),
            Sense::click(),
        );
        dismiss.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                format!("Remove {label}"),
            )
        });
        dismiss
    });
    let dismissed = dismiss.as_ref().is_some_and(Response::clicked);
    let over_dismiss = dismiss
        .as_ref()
        .is_some_and(|dismiss| dismiss.hovered() || dismiss.has_focus());
    if ui.is_rect_visible(rect) {
        use crate::ui::kit::motion;
        let hovered = response.hovered() || over_dismiss;
        // Turning on fills the button in; pointing lightens it; pressing
        // presses it in a little.
        let on = motion::toward(ui.ctx(), response.id.with("on"), active, motion::FEEDBACK);
        let lit = motion::toward(ui.ctx(), response.id.with("lit"), hovered, motion::FEEDBACK);
        let pressed = motion::toward(
            ui.ctx(),
            response.id.with("press"),
            response.is_pointer_button_down_on(),
            motion::PRESS,
        );
        let rest = frosted(palette, lit);
        // In a group the one pill slides under the chip that is on.
        let in_group = ui.ctx().data_mut(|data| {
            let group = data.get_temp::<PillGroup>(pill_group_key());
            if group.is_some() && active {
                data.insert_temp(
                    pill_group_key(),
                    PillGroup {
                        selected: Some(rect),
                    },
                );
            }
            group.is_some()
        });
        let fill = if in_group {
            rest.gamma_multiply(1.0 - on)
        } else {
            crate::ui::blend(rest, palette.text, on)
        };
        let color = crate::ui::blend(palette.text, palette.window, on);
        let was_on = response.id.with("was-on");
        if ui.ctx().data(|data| data.get_temp::<bool>(was_on)) == Some(false) && active {
            motion::begin(ui.ctx(), was_on.with("pop"), motion::POP);
        }
        ui.ctx().data_mut(|data| data.insert_temp(was_on, active));
        let popped = motion::running(ui.ctx(), was_on.with("pop"))
            .map_or(0.0, |t| (motion::pop(t) - 1.0) * 0.18);
        let shown = egui::Rect::from_center_size(
            rect.center(),
            rect.size() * (1.0 - 0.03 * pressed + popped),
        );
        ui.painter().rect_filled(shown, shown.height() / 2.0, fill);
        motion::ripple(ui, &response, shown, color);
        let mut x = rect.left() + padding.x;
        if let Some(icon) = icon {
            let icon = if dismiss.is_some() && hovered {
                Icon::X
            } else {
                icon
            };
            icon.image(color, icon_size).paint_at(ui, icon_rect);
            x += icon_width;
        }
        let pos = egui::pos2(x, rect.center().y - galley.size().y / 2.0);
        ui.painter()
            .galley_with_override_text_color(pos, galley, color);
    }
    focus_ring(ui, &response);
    if let Some(dismiss) = dismiss {
        focus_ring(ui, &dismiss);
    }
    (response, dismissed)
}

/// Asks for the next frame `interval` from now.
///
/// egui takes one predicted frame off every delayed repaint, and egui-winit
/// leaves that prediction at 1/60 s whatever the display, so asking egui for
/// 33 ms brought the frame back after 16 ms. The prediction is added back
/// here, for animations that mean to run slower than the display.
pub fn repaint_after(ctx: &egui::Context, interval: std::time::Duration) {
    let predicted = ctx.input(|input| input.predicted_dt);
    ctx.request_repaint_after(interval + std::time::Duration::from_secs_f32(predicted));
}

/// Asks for the next frame of a continuous animation that wants one every
/// `interval`, within this pass's power budget: nothing while nobody can see
/// the window, and half as often out of focus or while saving energy. Brief,
/// user-started transitions keep asking for their own frames.
pub fn animation_frame(ctx: &egui::Context, interval: std::time::Duration) {
    let budget = crate::power::frame_budget(ctx);
    if let Some(interval) = crate::power::animation_interval(budget, interval) {
        repaint_after(ctx, interval);
    }
}

/// Asks for a moving visualiser's next frame at `rate` frames a second, from
/// [`crate::power::visualiser_fps`]: 0 is the display's own rate, and `None`
/// asks for nothing, since nobody can see it.
pub fn visualiser_frame(ctx: &egui::Context, rate: Option<u32>) {
    let Some(rate) = rate else {
        return;
    };
    if rate == 0 {
        // The display paces it, through the vsync swap or, on Wayland, the
        // compositor's frame callback that eframe waits for.
        ctx.request_repaint();
        return;
    }
    let interval = 1.0 / f64::from(rate);
    let id = egui::Id::new("visualiser-frame-due");
    let now = ctx.input(|input| input.time);
    let pass = ctx.cumulative_pass_nr();
    let (mut due, seen) = ctx
        .data(|data| data.get_temp::<(f64, u64)>(id))
        .unwrap_or((now, u64::MAX));
    // Count each pass once, however many visualisers it draws.
    if seen != pass {
        due = next_beat(due, now, interval);
    }
    ctx.data_mut(|data| data.insert_temp(id, (due, pass)));
    let wait = due - now;
    if wait <= 0.0 {
        ctx.request_repaint();
    } else {
        repaint_after(ctx, std::time::Duration::from_secs_f64(wait));
    }
}

/// When the frame after one drawn at `now` is due, when this one was `due`.
///
/// Frames are due on a fixed beat, each one interval after the last was due
/// rather than after it was drawn, so a rate the display does not divide
/// evenly (60 on a 144 Hz screen) still averages out to the rate asked for,
/// and a rate equal to the display's does not slip to every other refresh.
/// A frame up to a millisecond early counts as on time; one drawn before
/// that (something else asked for it) keeps the beat; and after a pause
/// the beat starts again from now rather than rushing to catch up.
fn next_beat(due: f64, now: f64, interval: f64) -> f64 {
    if now + 0.001 < due {
        due
    } else if now - due > interval {
        now + interval
    } else {
        due + interval
    }
}

/// An animated busy indicator paced independently of the graphics driver.
pub fn spinner(ui: &mut egui::Ui, size: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        animation_frame(ui.ctx(), std::time::Duration::from_millis(33));
        let radius = size / 2.0 - 2.0;
        let start = ui.input(|input| input.time) * std::f64::consts::TAU * 1.2;
        let sweep = 250_f64.to_radians();
        let points = (0..20)
            .map(|index| {
                let angle = start + sweep * f64::from(index) / 19.0;
                let (sin, cos) = angle.sin_cos();
                rect.center() + radius * egui::vec2(cos as f32, sin as f32)
            })
            .collect();
        ui.painter()
            .add(egui::Shape::line(points, Stroke::new(2.0, color)));
    }
    response
}

/// Truncated single-line text in a given font and colour.
pub fn text(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    font: egui::FontId,
    color: Color32,
) -> Response {
    let text = text.into();
    if crate::bidi::is_rtl(&text) {
        // Laid out here so a cut lands at the reading end, on the left.
        let galley = crate::bidi::layout(
            ui.painter(),
            &text,
            font,
            color,
            ui.available_width(),
            1,
            Some(crate::bidi::ELLIPSIS),
        );
        return ui.add(egui::Label::new(galley).selectable(false));
    }
    ui.add(
        egui::Label::new(egui::RichText::new(text).font(font).color(color))
            .truncate()
            .selectable(false),
    )
}

/// Single-line text that acts like a link: underlines on hover, clickable.
pub fn link(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    font: egui::FontId,
    color: Color32,
) -> Response {
    let text = text.into();
    let response = if crate::bidi::is_rtl(&text) {
        let galley = crate::bidi::layout(
            ui.painter(),
            &text,
            font,
            color,
            ui.available_width(),
            1,
            Some(crate::bidi::ELLIPSIS),
        );
        ui.add(
            egui::Label::new(galley)
                .selectable(false)
                .sense(Sense::click()),
        )
    } else {
        ui.add(
            egui::Label::new(egui::RichText::new(text.clone()).font(font).color(color))
                .truncate()
                .selectable(false)
                .sense(Sense::click()),
        )
    };
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, ui.is_enabled(), &text));
    focus_ring(ui, &response);
    // The underline draws out from the start of the words, and back when left.
    let drawn = crate::ui::kit::motion::toward(
        ui.ctx(),
        response.id.with("underline"),
        response.hovered(),
        crate::ui::kit::motion::POPOVER,
    );
    if drawn > 0.0 {
        let rect = response.rect;
        let end = rect.left() + rect.width() * drawn;
        ui.painter().hline(
            rect.left()..=end,
            rect.bottom() - 1.0,
            Stroke::new(1.0, color),
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn section_title(ui: &mut egui::Ui, palette: &Palette, label: &str) -> Response {
    // Hierarchy from size, not weight: 600 at most.
    text(ui, label, semibold(17.0), palette.text)
}

pub fn subtle(ui: &mut egui::Ui, palette: &Palette, label: &str) -> Response {
    text(ui, label, regular(13.0), palette.secondary)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The logo drawn in the app is the app icon's own picture, not a
    /// disc in the theme's accent colour: it uploads the icon's pixels.
    #[test]
    fn the_logo_in_the_app_is_the_app_icon() {
        // #given the logo drawn 40 points wide at twice the pixel density
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(2.0);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            logo(ui, egui::pos2(40.0, 40.0), 40.0);
        });

        // #then the frame uploads the icon rasterised at that size
        let uploaded = output
            .textures_delta
            .set
            .values()
            .flat_map(|deltas| deltas.iter())
            .find_map(|delta| match &delta.image {
                egui::ImageData::Color(image) if image.size == [84, 84] => Some(image.clone()),
                _ => None,
            })
            .expect("the logo's texture");
        let icon = crate::util::app_icon_rgba(84);
        for (x, y) in [(42, 10), (47, 42), (42, 4)] {
            let expected = &icon[(y * 84 + x) * 4..(y * 84 + x) * 4 + 4];
            let got = uploaded.pixels[y * 84 + x].to_srgba_unmultiplied();
            assert_eq!(&got[..], expected, "pixel {x},{y}");
        }
        output.textures_delta.clear();
    }

    /// Palette files name the sixteen colours every app shares and
    /// Siphon's own `tint`, and only those: a typo is an invalid file,
    /// not an ignored colour.
    #[test]
    fn palette_files_set_every_base_colour() {
        use fastframe_theme::Palette as _;
        for name in fastframe_theme::BASE_COLORS.iter().chain(&["tint"]) {
            let mut palette = Palette::dark();
            assert!(palette.set(name, Color32::from_rgb(1, 2, 3)), "{name}");
            assert_ne!(palette, Palette::dark(), "{name}");
        }
        assert!(!Palette::dark().set("typo", Color32::RED));
        assert_eq!(Palette::dark().tint, Color32::TRANSPARENT);
        assert_eq!(Palette::light().tint, Color32::TRANSPARENT);
        let light: Palette =
            fastframe_theme::parse_palette(r##"{"base":"light","colors":{"accent":"#8c3fa5"}}"##)
                .unwrap();
        assert!(!light.dark);
        assert_eq!(light.accent, Color32::from_rgb(140, 63, 165));
        assert_eq!(light.window, Palette::light().window);
    }

    /// Ristretto's brown window must not open blue-grey menus.
    #[test]
    fn menus_follow_a_palette_that_leaves_overlay_out() {
        let shared: Palette = fastframe_theme::presets::themes()
            .find(|theme: &CustomTheme| theme.filename == "Ristretto.json")
            .unwrap()
            .palette;
        let [r, _, b, _] = shared.overlay.to_array();
        assert!(r > b, "{:?}", shared.overlay);
        assert_ne!(shared.overlay, Palette::dark().overlay);

        let latte: Palette = fastframe_theme::parse_palette(
            r##"{"base":"light","colors":{"window":"#eff1f5","panel":"#edeff3"}}"##,
        )
        .unwrap();
        assert_eq!(latte.overlay, latte.panel);

        let own: Palette = fastframe_theme::parse_palette(
            r##"{"colors":{"window":"#2c2525","overlay":"#010203"}}"##,
        )
        .unwrap();
        assert_eq!(own.overlay, Color32::from_rgb(1, 2, 3));
        let accent_only: Palette =
            fastframe_theme::parse_palette(r##"{"colors":{"accent":"#8c3fa5"}}"##).unwrap();
        assert_eq!(accent_only.overlay, Palette::dark().overlay);
    }

    /// Compared line by line: a Windows checkout may turn the files' line
    /// endings into CRLF, which no Linux package ships.
    #[test]
    fn the_shipped_omarchy_files_are_the_shared_ones() {
        let lines = |text: &str| text.replace("\r\n", "\n");
        assert_eq!(
            lines(include_str!("../contrib/omarchy/siphon-theme")),
            lines(
                &fastframe_theme::omarchy::hook_script("siphon")
                    .replace("/siphon/themes", "/siphonplayer/themes")
            )
        );
        assert_eq!(
            lines(include_str!("../contrib/omarchy/siphon.json.tpl")),
            lines(fastframe_theme::omarchy::BASE_TEMPLATE)
        );
    }

    #[test]
    fn every_catalog_problem_has_a_sentence() {
        let catalog = Catalog::default();
        assert_eq!(catalog_detail(&catalog, Locale::English, None), "");
        assert!(
            catalog_detail(&catalog, Locale::English, Some("gone.json")).contains("last usable")
        );
    }

    /// A palette replaces egui's visuals, which must not take back the
    /// desktop's text rendering: on Linux, linear coverage in both themes.
    #[test]
    fn palettes_keep_the_desktops_text_rendering() {
        for palette in [Palette::dark(), Palette::light()] {
            let ctx = egui::Context::default();
            apply(&ctx, &palette);
            let options = ctx.global_style().visuals.text_options;
            assert_eq!(
                options.color_transfer_function,
                text_rendering().color_transfer_function(palette.dark),
                "dark: {}",
                palette.dark
            );
            if cfg!(target_os = "linux") {
                assert_eq!(
                    options.color_transfer_function,
                    egui::epaint::FontColorTransferFunction::Off
                );
            }
            assert!(options.subpixel_binning);
        }
    }

    /// Native desktop apps keep the arrow over buttons and switch to the
    /// hand only over links (#508).
    #[test]
    fn only_links_show_the_hand_cursor() {
        let ctx = egui::Context::default();
        install(&ctx);
        let palette = Palette::dark();
        let draw = |ctx: &egui::Context, pointer: Option<egui::Pos2>| {
            let mut rects = (egui::Rect::NOTHING, egui::Rect::NOTHING);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 200.0),
                )),
                events: pointer
                    .map(|at| vec![egui::Event::PointerMoved(at)])
                    .unwrap_or_default(),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                rects.0 = pill_button(ui, &palette, "Play", true).rect;
                rects.1 = link(ui, "Bonobo", regular(14.0), palette.text).rect;
            });
            output.textures_delta.clear();
            (rects, output.platform_output.cursor_icon)
        };
        draw(&ctx, None);
        let ((button, link_rect), _) = draw(&ctx, None);
        let (_, over_button) = draw(&ctx, Some(button.center()));
        assert_eq!(over_button, egui::CursorIcon::Default);
        let (_, over_link) = draw(&ctx, Some(link_rect.center()));
        assert_eq!(over_link, egui::CursorIcon::PointingHand);
    }

    #[test]
    fn a_local_palette_keeps_spotifasts_widget_style_local() {
        let ctx = egui::Context::default();
        apply(&ctx, &Palette::light());
        let dark = Palette::dark();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            apply_local(ui, &dark);
            let style = ui.style();
            assert!(style.visuals.dark_mode);
            assert_eq!(
                style.visuals.widgets.inactive.corner_radius,
                CornerRadius::same(RADIUS_SMALL + 2)
            );
            assert_eq!(
                style.visuals.selection.stroke,
                Stroke::new(1.0, dark.accent)
            );
            assert_eq!(style.spacing.button_padding, Vec2::new(12.0, 6.0));
        });
        output.textures_delta.clear();
        assert!(!ctx.global_style().visuals.dark_mode);
    }

    #[test]
    fn fonts_install_and_layout_emojis() {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let galley = ui.painter().layout_no_wrap(
                "Rosewood 🔥 Otomo 🎵 ❤️ 🚀".to_string(),
                regular(14.0),
                Color32::WHITE,
            );
            assert!(galley.rows[0].glyphs.len() >= 5);
        });
        output.textures_delta.clear();
    }

    /// The monochrome emoji face comes right after Inter at every weight
    /// and in the monospace family, ahead of egui's own emoji pair.
    #[test]
    fn the_emoji_face_follows_inter_everywhere() {
        let ctx = egui::Context::default();
        install(&ctx);
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        let fonts = ctx.fonts(|fonts| fonts.definitions().clone());
        for weight in fastframe_fonts::Weight::ALL {
            let family = &fonts.families[&weight.family()];
            assert_eq!(family[..2], [weight.name(), "noto_emoji"], "{weight:?}");
        }
        assert_eq!(
            fonts.families[&egui::FontFamily::Monospace][1],
            "noto_emoji"
        );
    }

    #[test]
    fn fonts_install_and_layout_mixed_cjk() {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let galley = ui.painter().layout_no_wrap(
                "Track 87: 恋におちて -Fall in love- (Live)".to_string(),
                regular(14.0),
                Color32::WHITE,
            );
            assert!(!galley.rows.is_empty());
            assert!(galley.rows[0].glyphs.len() >= 10);
        });
        output.textures_delta.clear();
    }

    /// An animation asking for its next frame in 33 ms gets it in 33 ms, not
    /// in the 16 ms left after egui's predicted frame.
    #[test]
    fn a_timed_repaint_waits_the_whole_interval() {
        let ctx = egui::Context::default();
        let delays = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = std::sync::Arc::clone(&delays);
        ctx.set_request_repaint_callback(move |info| seen.lock().unwrap().push(info.delay));
        repaint_after(&ctx, std::time::Duration::from_millis(33));
        let delays = delays.lock().unwrap();
        assert_eq!(delays.len(), 1);
        let ms = delays[0].as_secs_f64() * 1_000.0;
        assert!((ms - 33.0).abs() < 0.5, "{ms} ms");
    }

    /// A decoration's frames follow the pass's budget: none while nobody can
    /// see the window, half as often out of focus or saving energy.
    #[test]
    fn animation_frames_follow_the_budget() {
        let ctx = egui::Context::default();
        let delays = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = std::sync::Arc::clone(&delays);
        ctx.set_request_repaint_callback(move |info| seen.lock().unwrap().push(info.delay));
        crate::power::note_budget(&ctx, crate::power::Budget::Background);
        animation_frame(&ctx, std::time::Duration::from_millis(66));
        assert!(delays.lock().unwrap().is_empty(), "nobody can see it");
        crate::power::note_budget(&ctx, crate::power::Budget::Saver);
        animation_frame(&ctx, std::time::Duration::from_millis(66));
        let delays = delays.lock().unwrap();
        let ms = delays[0].as_secs_f64() * 1_000.0;
        assert!((ms - 132.0).abs() < 0.5, "{ms} ms out of focus");
    }

    /// A visualiser nobody can see asks for no frames at all.
    #[test]
    fn an_unseen_visualiser_asks_for_no_frame() {
        let ctx = egui::Context::default();
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let seen = std::sync::Arc::clone(&asked);
        ctx.set_request_repaint_callback(move |_| {
            seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        visualiser_frame(&ctx, None);
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 0);
        visualiser_frame(&ctx, Some(30));
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    /// Frames drawn in one second of a display refreshing `hz` times, when
    /// the visualiser asks for `rate`: each frame lands on the first refresh
    /// at or after it is due.
    fn frames_in_a_second(hz: u32, rate: u32) -> u32 {
        let refresh = 1.0 / f64::from(hz);
        let interval = 1.0 / f64::from(rate);
        let mut due = 0.0;
        let mut drawn = 0;
        for tick in 0..hz {
            let now = f64::from(tick) * refresh;
            if now + 0.001 >= due {
                drawn += 1;
                due = next_beat(due, now, interval);
            }
        }
        drawn
    }

    /// The beat holds the rate asked for whether or not the display divides
    /// it, and a rate equal to the display's draws every refresh.
    #[test]
    fn the_visualiser_keeps_its_beat_on_any_display() {
        assert_eq!(frames_in_a_second(144, 144), 144, "no slipped refreshes");
        assert_eq!(frames_in_a_second(60, 60), 60);
        assert_eq!(frames_in_a_second(144, 72), 72);
        let sixty = frames_in_a_second(144, 60);
        assert!((59..=61).contains(&sixty), "60 on 144 Hz drew {sixty}");
        let thirty = frames_in_a_second(165, 30);
        assert!((29..=31).contains(&thirty), "30 on 165 Hz drew {thirty}");
        assert_eq!(frames_in_a_second(60, 144), 60, "never above the display");
    }

    /// A frame something else asked for keeps the beat, and a pause starts
    /// it again from now instead of rushing frames to catch up.
    #[test]
    fn the_visualiser_beat_ignores_extra_frames_and_restarts_after_a_pause() {
        let interval = 1.0 / 60.0;
        assert_eq!(next_beat(1.0, 0.99, interval), 1.0, "early frame");
        assert_eq!(next_beat(1.0, 1.0, interval), 1.0 + interval);
        assert_eq!(
            next_beat(1.0, 5.0, interval),
            5.0 + interval,
            "after a pause"
        );
    }
}
