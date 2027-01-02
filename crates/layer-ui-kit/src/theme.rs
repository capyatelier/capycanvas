use std::time::Duration;

use ctk::style::defaults::{
    DefaultClass, DefaultDialogClass, DefaultSliderClass,
    DefaultTabBarClass, DefaultTheme, DefaultToastClass,
};
use ctk::{
    AnimProp, Border, BorderTokens, Curve, Transition, BoxShadow, ButtonCatalog, ButtonStyle,
    CheckboxCatalog, CheckboxStyle, ColorTokens, ContrastFill, DialogCatalog, DialogStyle,
    ElevationTokens, FocusRing, GlassSurfaceStyle, IconNames, IconRole, IconTokens, Interaction,
    MenuButtonCatalog, MenuButtonStyle, MenuCatalog, MenuStyle, MotionTokens, RadiusTokens, ReorderCatalog, ReorderStyle,
    ScrollbarCatalog, ScrollbarStyle, SegmentedCatalog, SegmentedStyle, SeparatorCatalog,
    SeparatorStyle, Shadow, SliderCatalog, SliderStyle, SpacingTokens, SurfaceCatalog, SurfaceTone,
    TabBarCatalog, TabBarStyle, TextFieldKind, TextInputCatalog, TextInputStyle, ToastCatalog, ToastStyle,
    ToggleCatalog, ToggleStyle, Tokens, TooltipCatalog, TooltipStyle, TypeStyle,
    TypographyTokens, WindowControlsCatalog, WindowControlsStyle, hash_key,
};
use ctk_scene::{Color, ContrastSide, ContrastStep, GlassContrast, GlassMode, Rect, ShapeKind, StepDirection, StepMode};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProgressStyle {
    pub track_height: f32,
    pub track_fill: Color,
    pub fill: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GalleryTokens {
    pub background: Color,
    pub sidebar_fill: Color,
    pub bar_fill: Color,
    pub bar_border: Color,
    pub tile_edge: Border,
    pub blank_card_fill: Color,
    pub card_selected_border: Border,
    pub stack_sheet_fills: [Color; 2],
    pub preview_overlay: Color,
    pub preview_placeholder: Color,
    pub preview_paper: Color,
    pub open_pill_fill: Color,
    pub open_pill_text: Color,
    pub device_pill_fill: Color,
    pub device_pill_text: Color,
    pub cloud_scrim: Color,
    pub cloud_icon: Color,
    pub check_fill: Color,
    pub check_border: Border,
    pub check_selected_fill: Color,
    pub check_selected_icon: Color,
    pub banner_fill: Color,
    pub banner_warning_fill: Color,
    pub banner_text: Color,
    pub error_text: Color,
    pub title_style: TypeStyle,
    pub title_color: Color,
    pub detail_style: TypeStyle,
    pub detail_color: Color,
    pub badge_style: TypeStyle,
    pub heading_style: TypeStyle,
    pub card_radius: f32,
    pub pill_radius: f32,
    pub focus_ring_color: Color,
    pub focus_ring_width: f32,
}

impl GalleryTokens {
    pub fn focus_ring(&self, state: Interaction) -> Option<FocusRing> {
        state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing {
            color: self.focus_ring_color,
            width: self.focus_ring_width,
            offset: -self.focus_ring_width,
        })
    }
}
use layer_core::color::{RgbSpace, oklab, srgb_decode};
use layer_ui::{
    BOXED_LIST_METRICS, Bounds, BoxedListMetrics, FIELD_METRICS, FieldMetrics, PANEL_CONTENT_INSET, SEGMENTED_METRICS, SegmentedMetrics, PANEL_CONTROL_METRICS, PANEL_EXPANSION_MS, Platform,
    SURFACE_RADIUS, Settings, TAB_BAR_HEIGHT, TILE_GAP, TILE_SIZE, TOOLBAR_SLIDER_PAINT, Theme, ThemePalette,
    LEGACY_CSS_CORNER_FIT, UI_TEXT_PX, squircle_radius,
};

const BODY_LINE_SCALE: f32 = 1.4;
pub const FLAT_BUTTON_TINT: [f32; 2] = [0.07, 0.16];
pub const LIST_ROW_TINT: [f32; 2] = [0.04, 0.08];
const ADW_WINDOW_BG: [Color; 2] = [Color::rgba(0xfa as f32 / 255.0, 0xfa as f32 / 255.0, 0xfb as f32 / 255.0, 1.0), Color::rgba(0x22 as f32 / 255.0, 0x22 as f32 / 255.0, 0x26 as f32 / 255.0, 1.0)];
const PILL_RADIUS: f32 = 999.0;
const MENU_ANCHOR_GAP: f32 = 6.0;
const MENU_POINTER_LENGTH: f32 = 12.0;
const RAISED_FILL_ALPHA: [[f32; 2]; 2] = [[0.2255, 0.4216], [0.0905, 0.1910]];
const BRUSH_SETTINGS_TROUGH_ALPHA: f32 = 0.12;
const BRUSH_SETTINGS_HIGHLIGHT_ALPHA: f32 = 0.45;
const COMMAND_BAR_SHADOW: [f32; 3] = [8.0, 24.0, 0.20];
const COLOR_STRIP_SHADOW: [f32; 3] = [2.0, 12.0, 0.25];
const DIAL_MARKER_RING_ALPHA: f32 = 0.65;
const STACK_SHEET_TINTS: [f32; 2] = [0.7, 0.4];
const GALLERY_SIDEBAR_SHADE: [f32; 3] = [8.0, 8.0, 4.0];
const PROGRESS_TRACK_HEIGHT: f32 = 8.0;
const HIGH_CONTRAST_BORDER_ALPHA: f32 = 0.50;
const HIGH_CONTRAST_SWITCH_ALPHA: f32 = 0.30;
pub(crate) const BACKDROP_CONTENT_OPACITY: f32 = 0.5;
const WINDOW_OUTLINE: f32 = 0.07;
const WINDOW_OUTLINE_HIGH_CONTRAST: f32 = 0.3;
const BREEZE_OUTLINE_MIX: f32 = 0.2;
const BREEZE_BUTTON_DISC: f32 = 18.0;
const BREEZE_CLOSE_HOVER: Color = Color::rgba(0xFF as f32 / 255.0, 0x98 as f32 / 255.0, 0xA2 as f32 / 255.0, 1.0);
const BREEZE_CLOSE_PRESSED: Color = Color::rgba(0x6D as f32 / 255.0, 0x22 as f32 / 255.0, 0x29 as f32 / 255.0, 1.0);
const CAPTION_TINT_LIGHT: [f32; 2] = [0x09 as f32 / 255.0, 0x06 as f32 / 255.0];
const CAPTION_TINT_DARK: [f32; 2] = [0x0F as f32 / 255.0, 0x0A as f32 / 255.0];
const CAPTION_CLOSE_FILL: Color = Color::rgba(0xC4 as f32 / 255.0, 0x2B as f32 / 255.0, 0x1C as f32 / 255.0, 1.0);
const CAPTION_CLOSE_PRESSED_ALPHA: f32 = 0.9;
const CAPTION_CLOSE_PRESSED_GLYPH: f32 = 0.7;
const CAPTION_GLYPH_PRESSED_LIGHT: f32 = 0.6;
const CAPTION_GLYPH_PRESSED_DARK: f32 = 0.78;
const CAPTION_GLYPH_INACTIVE: f32 = 0.36;
const HIGH_CONTRAST_DISABLED_OPACITY: f32 = 0.40;
const HIGH_CONTRAST_DIM_OPACITY: f32 = 0.90;
const SWITCH_TRACK_ALPHA: [f32; 2] = [0.15, 0.20];
const SCROLLBAR_THUMB_ALPHA: [f32; 3] = [0.20, 0.40, 0.60];
const SCROLLBAR_TRACK_HOVER_ALPHA: f32 = 0.10;
pub const SCROLLBAR_SLIDER: Transition = Transition::new(AnimProp::Scale, Curve::CubicBezier { x1: 0.0, y1: 0.0, x2: 1.0, y2: 1.0 }, CAPY_METRICS.motion.emphasized);
pub const SCROLLBAR_FADE: Transition = Transition::new(AnimProp::Opacity, Curve::EASE_OUT_CUBIC, Duration::from_nanos(ctk::SCROLLBAR_FADE_NS));
const CHIP_FILL_ALPHA: f32 = 0.08;
const SECONDARY_BUTTON_FILL_ALPHA: [f32; 2] = [0.19, 0.10];
const ACCENT_BUTTON_HOVER_ALPHA: f32 = 0.10;
const ACCENT_BUTTON_PRESS_SHADE: Color = Color::rgba(0.0, 0.0, 6.0 / 255.0, 0.20);
const DESTRUCTIVE_BUTTON_FILL_ALPHA: [f32; 3] = [0.15, 0.20, 0.35];
const NO_SHADOW: Shadow = Shadow { color: Color::TRANSPARENT, offset: [0.0, 0.0], blur_radius: 0.0 };

pub const CAPY_ICONS: IconNames = IconNames {
    check: "layer-check-symbolic",
    submenu_back: "go-previous-symbolic",
    submenu_arrow: "go-next-symbolic",
    dropdown_arrow: "pan-down-symbolic",
    menu: "menu",
    window_minimize: "window-minimize",
    window_maximize: "window-maximize",
    window_restore: "window-restore",
    window_close: "window-close",
};

pub const fn default_platform() -> Platform {
    #[cfg(target_arch = "wasm32")]
    { Platform::Web }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]
    { Platform::Windows }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
    { Platform::Mac }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "ios"))]
    { Platform::Ios }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "android"))]
    { Platform::Android }
    #[cfg(all(
        not(target_arch = "wasm32"),
        not(target_os = "windows"),
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android")
    ))]
    { Platform::Gtk }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Backdrop {
    #[default]
    Active,
    DimHeader,
    DimWindowControls,
}

impl Backdrop {
    pub const fn for_window(platform: Platform, controls: ctk::WindowControlShape, active: bool) -> Self {
        match platform {
            _ if active => Self::Active,
            Platform::Gtk if matches!(controls, ctk::WindowControlShape::Breeze) => Self::Active,
            Platform::Gtk | Platform::Mac => Self::DimHeader,
            Platform::Windows => Self::DimWindowControls,
            Platform::Web | Platform::WebApple | Platform::Ios | Platform::Android => Self::Active,
        }
    }
}

pub fn platform_tag(platform: Platform) -> &'static str {
    match platform {
        Platform::Gtk => "gtk",
        Platform::Web | Platform::WebApple => "web",
        Platform::Windows => "windows",
        Platform::Mac => "mac",
        Platform::Ios => "ios",
        Platform::Android => "android",
    }
}

pub fn metric_style_tag(platform: Platform, scale: f32, dark: bool) -> String {
    format!("gpu:{}:{}:{dark}", platform_tag(platform), scale.round() as i32)
}

pub fn linear_srgb_from_rgb_color(c: layer_core::color::RgbColor) -> [f32; 4] {
    c.linear_in(RgbSpace::Srgb).unwrap_or(c.rgba)
}

pub fn srgb_from_rgb_color(c: layer_core::color::RgbColor) -> [f32; 4] {
    let enc = c.encoded_in(RgbSpace::Srgb).unwrap_or(c.rgba);
    [enc[0].clamp(0.0, 1.0), enc[1].clamp(0.0, 1.0), enc[2].clamp(0.0, 1.0), 1.0]
}

const BRUSH_PAD_TINT: [Color; 2] = [Color::rgba(1.0, 1.0, 1.0, 0.45), Color::rgba(1.0, 1.0, 1.0, 0.07)];
const MANAGER_SCRIM: Color = Color::rgba(0.0, 0.0, 0.0, 0.12);
const PICKUP_ACCENT: Color = Color::rgba(0.35, 0.65, 1.0, 1.0);
const PICKUP_REMOVAL: Color = Color::rgba(0.95, 0.38, 0.36, 1.0);
const CALIBRATION_CURVE: Color = Color::rgba(0.16, 0.52, 0.95, 1.0);
const HEADER_ZONE: Color = Color::rgba(0.4, 0.65, 0.9, 1.0);
const PROOF_ARCS: [Color; 2] = [Color::rgba(0.55, 0.55, 0.55, 1.0), Color::rgba(0.15, 0.55, 0.85, 1.0)];
const BRUSH_INK: [Color; 2] = [Color::rgba(0.141, 0.122, 0.192, 1.0), Color::rgba(0.965, 0.961, 0.957, 1.0)];
const ERASER_BAND: [Color; 2] = [Color::rgba(0.549, 0.549, 0.549, 1.0), Color::rgba(0.635, 0.635, 0.635, 1.0)];
const fn rgb_color(hex: u32) -> Color {
    Color::rgba(((hex >> 16) & 0xff) as f32 / 255.0, ((hex >> 8) & 0xff) as f32 / 255.0, (hex & 0xff) as f32 / 255.0, 1.0)
}

pub const COLOR_DOT_SPECTRUM: [Color; 6] = [
    rgb_color(0xe0433a), rgb_color(0xe8c52e), rgb_color(0x3fae5a),
    rgb_color(0x19b5c9), rgb_color(0x3a62d8), rgb_color(0xc040b8),
];
pub const TONE_DOT_SPLIT: [Color; 2] = [Color::WHITE, rgb_color(0x222222)];
pub const LEVELS_MARKER_COLORS: [(Color, Color); 3] = [
    (rgb_color(0x1d1d1f), Color::WHITE),
    (rgb_color(0x808084), Color::WHITE),
    (rgb_color(0xf4f4f5), rgb_color(0x555555)),
];

pub fn swatch_color(
    color: Option<layer_core::color::RgbColor>,
    display: crate::components::charts::ColorDisplay,
    alpha: f32,
) -> Color {
    let [r, g, b, a] = color.map_or([0.5, 0.5, 0.5, 1.0], |c| display.preview_srgb(c));
    Color::rgba(r, g, b, a * alpha)
}

pub fn color_dot_color(role: layer_ui::ColorDotRole) -> Color {
    use layer_ui::ColorDotRole as R;
    rgb_color(match role {
        R::Red => 0xe0433a,
        R::Yellow => 0xe8c52e,
        R::Green => 0x3fae5a,
        R::Cyan => 0x19b5c9,
        R::Blue => 0x3a62d8,
        R::Magenta => 0xc040b8,
        R::White => 0xffffff,
        R::Black => 0x111111,
        R::Neutral | R::Spectrum | R::Tone => 0x8a8a8a,
    })
}

pub fn color_track_stops(kind: layer_ui::ColorTrackKind) -> &'static [(f32, Color)] {
    use layer_ui::ColorTrackKind as K;
    const HUE: [(f32, Color); 7] = [
        (0.0, rgb_color(0x19b5c9)), (1.0 / 6.0, rgb_color(0x3a62d8)), (2.0 / 6.0, rgb_color(0xc040b8)),
        (0.5, rgb_color(0xe0433a)), (4.0 / 6.0, rgb_color(0xe8c52e)), (5.0 / 6.0, rgb_color(0x3fae5a)),
        (1.0, rgb_color(0x19b5c9)),
    ];
    const SAT: [(f32, Color); 2] = [(0.0, rgb_color(0x8b8b8f)), (1.0, rgb_color(0x2f7fdc))];
    const LIGHT: [(f32, Color); 3] = [(0.0, rgb_color(0x111111)), (0.5, rgb_color(0x8a8a8a)), (1.0, Color::WHITE)];
    const TEMP: [(f32, Color); 3] = [(0.0, rgb_color(0x4a86e0)), (0.5, rgb_color(0xdcdcdc)), (1.0, rgb_color(0xf0a030))];
    const TINT: [(f32, Color); 3] = [(0.0, rgb_color(0x3fae5a)), (0.5, rgb_color(0xdcdcdc)), (1.0, rgb_color(0xc040b8))];
    const CR: [(f32, Color); 3] = [(0.0, rgb_color(0x19b5c9)), (0.5, rgb_color(0xdcdcdc)), (1.0, rgb_color(0xe0433a))];
    const MG: [(f32, Color); 3] = [(0.0, rgb_color(0xc040b8)), (0.5, rgb_color(0xdcdcdc)), (1.0, rgb_color(0x3fae5a))];
    const YB: [(f32, Color); 3] = [(0.0, rgb_color(0xe8c52e)), (0.5, rgb_color(0xdcdcdc)), (1.0, rgb_color(0x3a62d8))];
    const CYAN: [(f32, Color); 3] = [(0.0, rgb_color(0xe0433a)), (0.5, rgb_color(0xdcdcdc)), (1.0, rgb_color(0x19b5c9))];
    const YELLOW: [(f32, Color); 3] = [(0.0, rgb_color(0x3a62d8)), (0.5, rgb_color(0xdcdcdc)), (1.0, rgb_color(0xe8c52e))];
    const BLACK: [(f32, Color); 3] = [(0.0, Color::WHITE), (0.5, rgb_color(0x8a8a8a)), (1.0, rgb_color(0x111111))];
    const RED: [(f32, Color); 2] = [(0.0, rgb_color(0x8a8a8a)), (1.0, rgb_color(0xe0433a))];
    const GREEN: [(f32, Color); 2] = [(0.0, rgb_color(0x8a8a8a)), (1.0, rgb_color(0x3fae5a))];
    const BLUE: [(f32, Color); 2] = [(0.0, rgb_color(0x8a8a8a)), (1.0, rgb_color(0x3a62d8))];
    match kind {
        K::Hue => &HUE,
        K::Saturation => &SAT,
        K::Lightness | K::Constant => &LIGHT,
        K::Temperature => &TEMP,
        K::Tint | K::Magenta => &TINT,
        K::CyanRed => &CR,
        K::MagentaGreen => &MG,
        K::YellowBlue => &YB,
        K::Cyan => &CYAN,
        K::Yellow => &YELLOW,
        K::Black => &BLACK,
        K::Red => &RED,
        K::Green => &GREEN,
        K::Blue => &BLUE,
    }
}

const TONAL_SWATCHES: [Color; 6] = [
    Color::rgba(0.11, 0.11, 0.12, 1.0),
    Color::rgba(0.30, 0.30, 0.32, 1.0),
    Color::rgba(0.51, 0.51, 0.54, 1.0),
    Color::rgba(0.74, 0.74, 0.76, 1.0),
    Color::rgba(0.95, 0.95, 0.97, 1.0),
    Color::rgba(1.0, 1.0, 1.0, 1.0),
];
const TONAL_HDR_GLYPH: Color = Color::rgba(0.12, 0.12, 0.14, 0.55);
const PICKUP_SHADOW: Shadow = Shadow { color: Color::rgba(0.0, 0.0, 0.0, 0.35), offset: [0.0, 3.0], blur_radius: 8.0 };

pub fn color_from_hex(hex: layer_color::HexColor, alpha: f32) -> Color {
    Color::from_rgb_u8(hex.0, alpha)
}

pub fn hex_from_color(color: Color) -> layer_color::HexColor {
    layer_color::HexColor(std::array::from_fn(|channel| (color.0[channel].clamp(0.0, 1.0) * 255.0).round() as u8))
}

pub const fn color_from_glass(glass: layer_color::GlassColor) -> Color {
    Color(glass.0)
}

fn opaque_over(glass: layer_color::GlassColor, base: layer_color::HexColor) -> Color {
    let [r, g, b, _] = color_from_hex(base, 1.0).0;
    let [r, g, b] = glass.composite([r, g, b]);
    Color::rgba(r, g, b, 1.0)
}

pub fn bounds_to_rect(b: Bounds) -> Rect {
    Rect::new(b.x, b.y, b.width.max(0.0), b.height.max(0.0))
}

pub fn rect_to_bounds(r: Rect) -> Bounds {
    Bounds { x: r.x, y: r.y, width: r.width.max(0.0), height: r.height.max(0.0) }
}

pub const fn selected_if(on: bool) -> Interaction {
    Interaction::NONE.with(Interaction::SELECTED, on)
}

fn alpha_over(dst: Color, src: Color, alpha: f32) -> Color {
    if alpha <= 0.0 {
        return dst;
    }
    let a = alpha.clamp(0.0, 1.0);
    let out_a = (a + dst.0[3] * (1.0 - a)).clamp(0.0, 1.0);
    if out_a <= 1e-6 {
        return Color::TRANSPARENT;
    }
    let mix = |s: f32, d: f32| (s * a + d * dst.0[3] * (1.0 - a)) / out_a;
    Color::rgba(mix(src.0[0], dst.0[0]), mix(src.0[1], dst.0[1]), mix(src.0[2], dst.0[2]), out_a)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeaderGlass {
    pub pill: GlassContrast,
    pub hover: GlassContrast,
    pub switcher: GlassContrast,
    pub strip: GlassContrast,
    pub tab_hover: GlassContrast,
    pub panel: GlassContrast,
    pub hover_fallback: Color,
    pub switcher_fallback: Color,
    pub strip_fallback: Color,
    pub panel_fallback: Color,
}

impl HeaderGlass {
    fn new(contrast: layer_ui::GlassContrast, surround: Color, [tabbar, panel]: [Color; 2], text: Color) -> Self {
        let pill = GlassContrast {
            ink: contrast.ink,
            side: if contrast.lighter { ContrastSide::Lighter } else { ContrastSide::Darker },
            gap: contrast.gap,
            floor: contrast.floor,
            headroom: 0.0,
            chroma_falloff: contrast.chroma_falloff,
            chroma_cut: 0.0,
            step: None,
        };
        let stepped = |magnitude, prefer, mode| GlassContrast { step: Some(ContrastStep { magnitude, prefer, mode }), ..pill };
        let panel_prefer = if contrast.panel_toward > 0.0 { StepDirection::TowardInk } else { StepDirection::AwayFromInk };
        let switcher = if contrast.lighter {
            stepped(contrast.switcher, StepDirection::AwayFromInk, StepMode::SurroundOnly)
        } else {
            GlassContrast {
                headroom: contrast.panel_headroom,
                chroma_cut: contrast.panel_chroma_cut,
                ..stepped(contrast.panel_toward.abs(), panel_prefer, StepMode::SurroundOnly)
            }
        };
        Self {
            pill,
            hover: stepped(contrast.hover, StepDirection::TowardInk, StepMode::Probed),
            switcher,
            strip: GlassContrast { floor: contrast.strip_floor, headroom: contrast.strip_headroom, chroma_cut: contrast.strip_chroma_cut, ..stepped(contrast.switcher, StepDirection::AwayFromInk, StepMode::Fixed) },
            tab_hover: GlassContrast { headroom: contrast.strip_headroom + contrast.hover, chroma_cut: contrast.strip_chroma_cut, ..stepped(contrast.hover, StepDirection::TowardInk, StepMode::Fixed) },
            panel: GlassContrast {
                floor: contrast.panel_floor,
                headroom: contrast.panel_headroom,
                chroma_cut: contrast.panel_chroma_cut,
                step: Some(ContrastStep { magnitude: contrast.panel_toward.abs(), prefer: panel_prefer, mode: StepMode::Fixed }),
                ..pill
            },
            hover_fallback: alpha_over(surround, text, HEADER_HOVER_TINT),
            switcher_fallback: if contrast.lighter { tabbar } else { panel },
            strip_fallback: tabbar,
            panel_fallback: panel,
        }
    }

    fn key(&self) -> ([[[u32; 4]; 2]; 6], [[u32; 4]; 4]) {
        let bits = |values: [f32; 4]| values.map(f32::to_bits);
        ([self.pill, self.hover, self.switcher, self.strip, self.tab_hover, self.panel].map(|rule| [bits(rule.rule()), bits(rule.options())]),
            [self.hover_fallback, self.switcher_fallback, self.strip_fallback, self.panel_fallback].map(|color| bits(color.0)))
    }
}

pub const HEADER_HOVER_TINT: f32 = 0.10;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapyPalette {
    pub dark: bool,
    pub surround: Color,
    pub panel_opaque: Color,
    pub tabbar_opaque: Color,
    pub view: Color,
    pub card: Color,
    pub thumb: Color,
    pub surface: Color,
    pub surface_strip: Color,
    pub surface_subtle: Color,
    pub source_glass: Color,
    pub open_tile_glass: Color,
    pub switcher_glass: Color,
    pub switcher_selection_glass: Color,
    pub document_tab_glass: Color,
    pub selection: Color,
    pub selection_solid: Color,
    pub header_selection: Color,
    pub header_selection_hover: Color,
    pub histogram_colors: [Color; 4],
    pub text: Color,
    pub view_foreground: Color,
    pub preference_trough: Color,
    pub secondary_text: Color,
    pub accent: Color,
    pub accent_fg: Color,
    pub standalone_accent: Color,
    pub relationship: Color,
    pub scrim: Color,
    pub destructive: Color,
    pub warning: Color,
    pub destructive_fill: Color,
    pub error: Color,
    pub control_fill: Color,
    pub native_control_fill: Color,
    pub alert_controls: [Color; 3],
    pub control_hover: Color,
    pub control_active: Color,
    pub switch_track: Color,
    pub border: Color,
    pub divider: Color,
    pub popover_border: Color,
    pub shadow: Color,
    pub expanded_shadow: Color,
    pub drop_hint_body: Color,
    pub drop_hint_border: Color,
    pub popup_surface: Color,
    pub tooltip_bg: Color,
    pub tooltip_fg: Color,
    pub text_input_fill: Color,
    pub checker_light: Color,
    pub checker_dark: Color,
    pub layer_thumb_backdrop: Color,
    pub thumbnail_ring: Color,
    pub layer_mask_backdrop: Color,
    pub paper_tile_fill: Color,
    pub brush_pad_fill: Color,
    pub brush_ink: Color,
    pub eraser_band: Color,
    pub pickup_accent: Color,
    pub pickup_removal: Color,
    pub calibration_curve: Color,
    pub header_zone: Color,
    pub proof_arcs: [Color; 2],
    pub swipe_destructive_fill: Color,
    pub swipe_ground: Color,
    pub marker_outer_ring: Color,
    pub dial_marker_ring: Color,
    pub marker_inner_ring: Color,
    pub default_swatch_fallback: Color,
    pub settings: Color,
    pub sidebar: Color,
    pub sidebar_backdrop: Color,
    pub sidebar_border: Color,
    pub card_shade: Color,
    pub raised_bar: Color,
    pub card_ring: Color,
    pub card_shadow: Color,
    pub card_far_shadow: Color,
    pub dialog_highlight: Color,
    pub header_glass: Option<HeaderGlass>,
    pub blur_levels: u32,
    pub blur_offset: f32,
}

const WARNING_LIGHT: Color = Color::rgba(144.0 / 255.0, 84.0 / 255.0, 0.0, 1.0);
const WARNING_DARK: Color = Color::rgba(1.0, 194.0 / 255.0, 82.0 / 255.0, 1.0);
const SWIPE_DESTRUCTIVE_FILL: Color = Color::rgba(192.0 / 255.0, 28.0 / 255.0, 40.0 / 255.0, 1.0);
pub(crate) const QUICK_MENU_LIGHT_PAPER: Color = Color::rgba(247.0 / 255.0, 246.0 / 255.0, 242.0 / 255.0, 1.0);

impl CapyPalette {
    pub fn from_palette(palette: &ThemePalette, dark: bool) -> Self {
        let accent = color_from_hex(palette.accent, 1.0);
        let from_oklab = |lab| {
            let linear = oklab::from_lab(lab);
            let [r, g, b] = [0, 1, 2].map(|i| RgbSpace::Srgb.encode(linear[i].clamp(0.0, 1.0)) as f32);
            Color::rgba(r, g, b, 1.0)
        };
        let destructive = from_oklab(palette.dialogs.destructive_oklab);
        let m = PANEL_CONTROL_METRICS;
        let panel_opaque = color_from_hex(palette.panel, 1.0);
        let view = color_from_hex(palette.view, 1.0);
        let card = color_from_hex(palette.card, 1.0);
        let checker_light = color_from_hex(palette.checker_light, 1.0);
        let checker_dark = color_from_hex(palette.checker_dark, 1.0);
        let relationship = color_from_hex(palette.relationship, 1.0);
        let error = color_from_hex(palette.error, 1.0);
        let secondary_text = color_from_hex(palette.settings_secondary, 1.0);
        Self {
            dark,
            surround: color_from_hex(palette.bg, 1.0),
            panel_opaque,
            tabbar_opaque: color_from_hex(palette.tabbar, 1.0),
            view,
            card,
            thumb: color_from_hex(palette.thumb, 1.0),
            surface: color_from_glass(palette.glass.panel),
            surface_strip: color_from_glass(palette.glass.strip),
            surface_subtle: color_from_glass(palette.glass.chip),
            source_glass: color_from_glass(palette.glass.source),
            open_tile_glass: color_from_glass(palette.glass.open_tile),
            switcher_glass: color_from_glass(palette.glass.switcher),
            switcher_selection_glass: color_from_glass(palette.glass.switcher_selection),
            document_tab_glass: color_from_glass(palette.glass.document_tab),
            selection: color_from_glass(palette.glass.selection),
            selection_solid: color_from_hex(palette.selection, 1.0),
            header_selection: color_from_glass(palette.glass.header_selection),
            header_selection_hover: color_from_hex(palette.header_selection_hover, 1.0),
            histogram_colors: palette.histogram_colors().map(|h| color_from_hex(h, 1.0)),
            text: color_from_hex(palette.text, 1.0),
            view_foreground: color_from_glass(palette.controls.foreground),
            preference_trough: color_from_glass(palette.controls.preference_trough),
            secondary_text,
            accent,
            accent_fg: color_from_hex(palette.accent_foreground, 1.0),
            standalone_accent: from_oklab(palette.link_oklab),
            relationship,
            scrim: color_from_glass(palette.dialogs.scrim),
            destructive,
            warning: if dark { WARNING_DARK } else { WARNING_LIGHT },
            destructive_fill: destructive.with_alpha(0.15),
            error,
            control_fill: color_from_glass(palette.control_fill),
            native_control_fill: color_from_hex(palette.text, 0.10),
            alert_controls: [palette.controls.fill, palette.controls.hover, palette.controls.active].map(color_from_glass),
            control_hover: color_from_hex(palette.text, 0.15),
            control_active: color_from_hex(palette.text, 0.30),
            switch_track: color_from_glass(palette.controls.switch_track),
            border: color_from_glass(palette.lines.panel.border),
            divider: color_from_glass(palette.lines.panel.card_shade),
            popover_border: color_from_glass(palette.lines.popover_border),
            shadow: Color::rgba(0.0, 0.0, 0.0, m.panel_shadow_opacity),
            expanded_shadow: Color::rgba(0.0, 0.0, 0.0, m.expanded_shadow_opacity),
            drop_hint_body: accent.with_alpha(m.drop_hint_body_alpha),
            drop_hint_border: accent.with_alpha(m.drop_hint_alpha),
            popup_surface: panel_opaque,
            tooltip_bg: Color::rgba(0.0, 0.0, 6.0 / 255.0, 0.8),
            tooltip_fg: Color::WHITE,
            text_input_fill: color_from_hex(palette.input, 1.0),
            checker_light,
            checker_dark,
            layer_thumb_backdrop: checker_light,
            thumbnail_ring: Color::rgba(0.5, 0.5, 0.5, 0.28),
            layer_mask_backdrop: view,
            paper_tile_fill: card,
            brush_pad_fill: BRUSH_PAD_TINT[dark as usize],
            brush_ink: BRUSH_INK[dark as usize],
            eraser_band: ERASER_BAND[dark as usize],
            pickup_accent: PICKUP_ACCENT,
            pickup_removal: PICKUP_REMOVAL,
            calibration_curve: CALIBRATION_CURVE,
            header_zone: HEADER_ZONE,
            proof_arcs: PROOF_ARCS,
            swipe_destructive_fill: SWIPE_DESTRUCTIVE_FILL,
            swipe_ground: ADW_WINDOW_BG[dark as usize],
            marker_outer_ring: Color::rgba(0.0, 0.0, 0.0, 0.5),
            dial_marker_ring: Color::rgba(0.0, 0.0, 0.0, DIAL_MARKER_RING_ALPHA),
            marker_inner_ring: Color::WHITE,
            default_swatch_fallback: secondary_text,
            settings: color_from_hex(palette.settings, 1.0),
            sidebar: color_from_hex(palette.sidebar, 1.0),
            sidebar_backdrop: color_from_hex(palette.sidebar_backdrop, 1.0),
            sidebar_border: color_from_glass(palette.lines.sidebar_border),
            card_shade: color_from_glass(palette.lines.settings.card_shade),
            raised_bar: color_from_glass(palette.lines.settings.raised),
            card_ring: color_from_glass(palette.lines.settings.card_ring),
            card_shadow: color_from_glass(palette.lines.settings.card_shadow),
            card_far_shadow: color_from_glass(palette.lines.settings.card_far_shadow),
            dialog_highlight: color_from_glass(palette.lines.settings.highlight),
            header_glass: palette.glass.contrast.map(|contrast| HeaderGlass::new(
                contrast, color_from_hex(palette.bg, 1.0), [color_from_hex(palette.tabbar, 1.0), opaque_over(palette.glass.panel, palette.bg)], color_from_hex(palette.text, 1.0))),
            blur_levels: palette.glass.blur.levels,
            blur_offset: palette.glass.blur.offset,
        }
    }

    pub const fn from_ctk_default(theme: &DefaultTheme) -> Self {
        let (c, m) = (theme.tokens.color, PANEL_CONTROL_METRICS);
        Self {
            dark: c.dark,
            surround: c.surface_strip,
            panel_opaque: c.surface,
            tabbar_opaque: c.surface_strip,
            view: c.surface_strip,
            card: c.surface,
            thumb: c.text,
            surface: c.surface,
            surface_strip: c.surface_strip,
            surface_subtle: c.surface_subtle,
            source_glass: c.surface,
            open_tile_glass: c.surface,
            switcher_glass: c.surface_subtle,
            switcher_selection_glass: c.selection,
            document_tab_glass: c.surface_strip,
            selection: c.selection,
            selection_solid: c.selection,
            header_selection: c.selection,
            header_selection_hover: c.selection,
            histogram_colors: [c.destructive, c.accent, c.selection, c.text],
            text: c.text,
            view_foreground: c.text,
            preference_trough: c.control_fill,
            secondary_text: c.secondary_text,
            accent: c.accent,
            accent_fg: c.accent_fg,
            standalone_accent: c.accent,
            relationship: c.accent,
            scrim: c.scrim,
            destructive: c.destructive,
            warning: if c.dark { WARNING_DARK } else { WARNING_LIGHT },
            destructive_fill: c.destructive_fill,
            error: c.error,
            control_fill: c.control_fill,
            native_control_fill: c.control_fill,
            alert_controls: [c.control_fill, c.control_hover, c.control_hover],
            control_hover: c.control_hover,
            control_active: c.control_hover,
            switch_track: c.control_fill,
            border: c.border,
            divider: c.divider,
            popover_border: c.border,
            shadow: c.shadow,
            expanded_shadow: c.expanded_shadow,
            drop_hint_body: c.accent.with_alpha(m.drop_hint_body_alpha),
            drop_hint_border: c.accent.with_alpha(m.drop_hint_alpha),
            popup_surface: c.surface,
            tooltip_bg: c.shadow.with_alpha(0.8),
            tooltip_fg: Color::WHITE,
            text_input_fill: c.surface_strip,
            checker_light: c.surface_subtle,
            checker_dark: c.surface_strip,
            layer_thumb_backdrop: c.surface_subtle,
            thumbnail_ring: Color::rgba(0.5, 0.5, 0.5, 0.28),
            layer_mask_backdrop: c.surface_strip,
            paper_tile_fill: c.surface,
            brush_pad_fill: BRUSH_PAD_TINT[c.dark as usize],
            brush_ink: BRUSH_INK[c.dark as usize],
            eraser_band: ERASER_BAND[c.dark as usize],
            pickup_accent: PICKUP_ACCENT,
            pickup_removal: PICKUP_REMOVAL,
            calibration_curve: CALIBRATION_CURVE,
            header_zone: HEADER_ZONE,
            proof_arcs: PROOF_ARCS,
            swipe_destructive_fill: SWIPE_DESTRUCTIVE_FILL,
            swipe_ground: c.surface_strip,
            marker_outer_ring: c.shadow.with_alpha(0.5),
            dial_marker_ring: c.shadow.with_alpha(DIAL_MARKER_RING_ALPHA),
            marker_inner_ring: c.accent_fg,
            default_swatch_fallback: c.secondary_text,
            settings: c.surface,
            sidebar: c.surface_strip,
            sidebar_backdrop: c.surface_strip,
            sidebar_border: c.divider,
            card_shade: c.divider,
            raised_bar: c.shadow,
            card_ring: c.border,
            card_shadow: c.shadow,
            card_far_shadow: c.shadow,
            dialog_highlight: Color::TRANSPARENT,
            header_glass: None,
            blur_levels: ctk_scene::DEFAULT_BACKDROP_BLUR_LEVELS,
            blur_offset: ctk_scene::DEFAULT_BACKDROP_BLUR_OFFSET,
        }
    }

    const fn to_color_tokens(self) -> ColorTokens {
        ColorTokens {
            dark: self.dark,
            surface: self.surface,
            surface_strip: self.surface_strip,
            surface_subtle: self.surface_subtle,
            selection: self.selection,
            text: self.text,
            secondary_text: self.secondary_text,
            accent: self.accent,
            accent_fg: self.accent_fg,
            scrim: self.scrim,
            destructive: self.destructive,
            destructive_fill: self.destructive_fill,
            error: self.error,
            control_fill: self.control_fill,
            control_hover: self.control_hover,
            border: self.border,
            divider: self.divider,
            shadow: self.shadow,
            expanded_shadow: self.expanded_shadow,
        }
    }

    pub fn tonal_swatch(&self, icon: &str) -> (Color, Option<Color>) {
        match icon {
            "tonal-shadows" => (TONAL_SWATCHES[0], None),
            "tonal-mid-shadows" => (TONAL_SWATCHES[1], None),
            "tonal-midtones" => (TONAL_SWATCHES[2], None),
            "tonal-mid-highlights" => (TONAL_SWATCHES[3], None),
            "tonal-highlights" => (TONAL_SWATCHES[4], None),
            "tonal-bright-hdr" => (TONAL_SWATCHES[5], Some(TONAL_HDR_GLYPH)),
            _ => (self.control_fill, Some(self.text)),
        }
    }

    pub fn fingerprint(&self) -> u64 {
        let colors = [
            self.surround, self.panel_opaque, self.tabbar_opaque, self.view, self.card,
            self.thumb, self.surface, self.surface_strip, self.source_glass, self.open_tile_glass,
            self.surface_subtle, self.switcher_glass, self.switcher_selection_glass,
            self.selection, self.header_selection, self.header_selection_hover,
            self.document_tab_glass, self.text, self.view_foreground, self.secondary_text, self.accent, self.accent_fg, self.standalone_accent,
            self.relationship, self.scrim, self.destructive, self.destructive_fill, self.error,
            self.control_fill, self.native_control_fill, self.alert_controls[0], self.alert_controls[1], self.alert_controls[2],
            self.control_hover, self.control_active, self.switch_track,
            self.border, self.divider, self.popover_border, self.shadow, self.expanded_shadow,
            self.drop_hint_body, self.drop_hint_border, self.popup_surface, self.text_input_fill,
            self.checker_light, self.checker_dark, self.swipe_destructive_fill,
            self.settings, self.sidebar, self.sidebar_backdrop, self.sidebar_border, self.card_shade, self.card_ring,
            self.card_shadow, self.card_far_shadow, self.dialog_highlight,
            self.brush_ink, self.eraser_band, self.brush_pad_fill, self.pickup_accent, self.pickup_removal, self.calibration_curve, self.header_zone,
            self.proof_arcs[0], self.proof_arcs[1],
        ];
        hash_key((self.dark, colors.map(|c| c.0.map(f32::to_bits)), self.header_glass.map(|glass| glass.key())))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FormMetrics {
    pub dialog_radius: f32,
    pub header_height: f32,
    pub header_button: f32,
    pub close_diameter: f32,
    pub sidebar_fraction: f32,
    pub sidebar_width: [f32; 2],
    pub sidebar_pad: f32,
    pub sidebar_bar_gap: f32,
    pub top_bar_width: f32,
    pub top_bar_pad: [f32; 2],
    pub nav_row_height: f32,
    pub nav_row_gap: f32,
    pub nav_row_margin: f32,
    pub nav_row_pad: f32,
    pub nav_row_radius: f32,
    pub nav_icon_gap: f32,
    pub page_margin: f32,
    pub group_gap: f32,
    pub group_header: f32,
    pub group_header_gap: f32,
    pub list_radius: f32,
    pub row_height: f32,
    pub row_pad: [f32; 2],
    pub row_spacing: f32,
    pub subtitle_gap: f32,
    pub suffix_gap: f32,
    pub switch_size: [f32; 2],
    pub switch_knob: f32,
    pub field_height: f32,
    pub field_radius: f32,
    pub dim_opacity: f32,
    pub affix_opacity: f32,
    pub disabled_opacity: f32,
    pub sheet_margin: f32,
    pub sheet_gap: f32,
    pub response_height: f32,
    pub response_radius_pad: [f32; 2],
    pub alert_spacing: [ctk::AlertSpacing; 2],
    pub sheet_width: f32,
    pub footer_pad: [f32; 3],
    pub footer_gap: f32,
    pub footer_button_pad: f32,
    pub chip_height: f32,
    pub stage_pad: f32,
    pub ordered_pad: f32,
    pub grip_width: f32,
    pub slot_gap: f32,
    pub sheet_shadow_alpha: [f32; 2],
    pub spin_pad: f32,
    pub entry_pad: f32,
    pub alert_entry_pad: f32,
    pub check_box: [f32; 3],
    pub check_gap: f32,
    pub check_pad: f32,
    pub spin_button: f32,
    pub swatch_size: [f32; 2],
    pub swatch_gap: f32,
    pub icon_tile: [f32; 3],
    pub image_choice_fill: f32,
    pub image_choice_ring: f32,
    pub image_choice_radius: f32,
    pub paper_tile_radius: [f32; 2],
    pub paper_stage_fill: f32,
    pub preset_tile_radius: f32,
    pub tile_ring: f32,
    pub copy_button: f32,
    pub well_tile: [f32; 3],
    pub well_radius: f32,
    pub tip_order_margin: [f32; 2],
    pub name_error_radius: f32,
    pub panel_header_button: [f32; 2],
    pub pad_radius: f32,
    pub panel_nav_radius: f32,
    pub panel_nav_pad: [f32; 2],
    pub panel_rail_pad: [f32; 2],
    pub panel_header_pad: [f32; 4],
    pub toggle_fade: [f32; 2],
    pub phone_gutter_gap: f32,
    pub scale_pad: f32,
    pub scale_knob_margin: f32,
    pub phone_switcher_pad: f32,
    pub pill_height: f32,
    pub copy_margin: f32,
    pub quiet_label_size: f32,
    pub phone_panel_radius: f32,
    pub pen_add_opacity: f32,
    pub utility_button: [f32; 2],
    pub affix_menu_radius: f32,
    pub nested_fill: f32,
    pub button_row_height: f32,
    pub change_button: f32,
    pub eye_width: f32,
    pub input_button: f32,
    pub chip_row_inset: f32,
    pub link_toggle_alpha: f32,
    pub circular_button: f32,
    pub drag_source_opacity: f32,
    pub choice_icon_alpha: f32,
    pub large_readout: [f32; 2],
    pub flat_menu_height: f32,
    pub flat_menu_pad: f32,
    pub readout_height: [f32; 2],
    pub readout_row_gap: f32,
    pub badge: [f32; 3],
    pub swatch_rows: [f32; 2],
    pub image_row_top: f32,
    pub swatch_ring_opacity: f32,
    pub swatch_empty_opacity: f32,
    pub swatch_outline: [f32; 2],
    pub pane_gap: f32,
    pub cell_gap: f32,
    pub caption_gap: f32,
    pub caption_indent: f32,
    pub affix_pad: f32,
    pub toggle_width: f32,
    pub tile_thumb: f32,
    pub tile_pad: [f32; 2],
    pub pair_patch: [f32; 2],
    pub pick_button: [f32; 2],
    pub strip_pad: [f32; 2],
    pub strip_width: f32,
    pub strip_patch: [f32; 3],
    pub strip_gap: [f32; 3],
    pub faded_opacity: f32,
    pub number_pad: [f32; 2],
    pub number_track_top: f32,
    pub preview_radius: f32,
    pub preview_gap: f32,
    pub page_pad: [f32; 3],
    pub page_title_gap: f32,
    pub footer_rule_pad: f32,
    pub chip_strip_height: f32,
    pub brush_slider_slots: ctk::SliderRowSlots,
    pub editor_pen_button: [f32; 3],
}

impl FormMetrics {
    pub const ADWAITA: Self = Self {
        dialog_radius: squircle_radius(15.0),
        header_height: 46.0,
        header_button: 34.0,
        close_diameter: 24.0,
        sidebar_fraction: 0.26,
        sidebar_width: [190.0, 210.0],
        sidebar_pad: 6.0,
        sidebar_bar_gap: 8.0,
        top_bar_width: 400.0,
        top_bar_pad: [6.0, 12.0],
        nav_row_height: 42.0,
        nav_row_gap: 2.0,
        nav_row_margin: 6.0,
        nav_row_pad: 14.0,
        nav_row_radius: squircle_radius(9.0),
        nav_icon_gap: 12.0,
        page_margin: 24.0,
        group_gap: 24.0,
        group_header: 34.0,
        group_header_gap: 6.0,
        list_radius: squircle_radius(12.0),
        row_height: 54.0,
        row_pad: [14.0, 8.0],
        row_spacing: 6.0,
        subtitle_gap: 3.0,
        suffix_gap: 8.0,
        switch_size: [46.0, 26.0],
        switch_knob: 20.0,
        field_height: FIELD_METRICS.dialog_height,
        field_radius: PANEL_CONTROL_METRICS.control_radius * LEGACY_CSS_CORNER_FIT,
        dim_opacity: 0.55,
        affix_opacity: 0.62,
        disabled_opacity: FIELD_METRICS.disabled_opacity,
        sheet_margin: 18.0,
        sheet_gap: 12.0,
        response_height: 44.0,
        response_radius_pad: [squircle_radius(12.0), 20.0],
        sheet_width: 360.0,
        footer_pad: [0.0, 20.0, 20.0],
        footer_gap: 8.0,
        footer_button_pad: 16.0,
        chip_height: 24.0,
        chip_strip_height: 0.0,
        brush_slider_slots: ctk::SliderRowSlots::GTK,
        editor_pen_button: [
            crate::components::number_row::EDITOR_PEN_HEIGHT,
            crate::components::number_row::EDITOR_PEN_PAD_X,
            14.0,
        ],
        stage_pad: 3.0,
        ordered_pad: 12.0,
        grip_width: 16.0,
        slot_gap: 8.0,
        sheet_shadow_alpha: [0.18, 0.14],
        alert_spacing: [
            ctk::AlertSpacing { inset: 24.0, top: 32.0, heading_body: 10.0, before_child: [24.0, 18.0], before_responses: 21.0 },
            ctk::AlertSpacing { inset: 18.0, top: 24.0, heading_body: 6.0, before_child: [18.0, 14.0], before_responses: 18.0 },
        ],
        spin_pad: 10.0,
        entry_pad: 9.0,
        alert_entry_pad: 10.0,
        check_box: [20.0, squircle_radius(6.0), 14.0],
        check_gap: 4.0,
        check_pad: 3.0,
        spin_button: 32.0,
        swatch_size: [28.0, 32.0],
        swatch_gap: 10.0,
        icon_tile: [64.0, 48.0, 6.0],
        image_choice_fill: 0.04,
        image_choice_ring: 2.0,
        image_choice_radius: 32.0,
        paper_tile_radius: [51.0, 48.0],
        paper_stage_fill: 0.06,
        preset_tile_radius: 26.0,
        tile_ring: 2.0,
        copy_button: 28.0,
        well_tile: [42.0, 4.0, 2.0],
        well_radius: squircle_radius(6.0),
        tip_order_margin: [2.0, 4.0],
        name_error_radius: squircle_radius(6.0),
        panel_header_button: [30.0, squircle_radius(6.0)],
        pad_radius: squircle_radius(8.0),
        panel_nav_radius: squircle_radius(6.0),
        panel_nav_pad: [6.0, 6.0],
        panel_rail_pad: [6.0, 10.0],
        panel_header_pad: [10.0, 10.0, 8.0, 14.0],
        toggle_fade: [0.35, 0.7],
        phone_gutter_gap: 2.0,
        scale_pad: 8.0,
        scale_knob_margin: -6.0,
        phone_switcher_pad: 12.0,
        pill_height: 28.0,
        copy_margin: -6.0,
        quiet_label_size: 12.5,
        phone_panel_radius: 16.0,
        pen_add_opacity: 0.45,
        utility_button: [24.0, 13.0],
        affix_menu_radius: 13.0 - 2.0 / LEGACY_CSS_CORNER_FIT,
        nested_fill: 0.5,
        button_row_height: 40.0,
        change_button: 20.0,
        eye_width: 28.0,
        input_button: 24.0,
        chip_row_inset: 10.0,
        link_toggle_alpha: 0.62,
        circular_button: 34.0,
        drag_source_opacity: 0.45,
        choice_icon_alpha: 0.45,
        large_readout: [1.6, 500.0],
        flat_menu_height: 28.0,
        flat_menu_pad: 6.0,
        readout_height: [28.0, 40.0],
        readout_row_gap: 2.0,
        badge: [5.0, 0.08, 8.0],
        swatch_rows: [58.0, 52.0],
        image_row_top: 12.0,
        swatch_ring_opacity: 0.15,
        swatch_empty_opacity: 0.1,
        swatch_outline: [2.0, 2.0],
        pane_gap: 24.0,
        cell_gap: 6.0,
        caption_gap: 10.0,
        caption_indent: 6.0,
        affix_pad: 10.0,
        toggle_width: 26.0,
        tile_thumb: 36.0,
        tile_pad: [4.0, 12.0],
        pair_patch: [54.0, 46.0],
        pick_button: [48.0, 24.0],
        strip_pad: [8.0, 12.0],
        strip_width: 248.0,
        strip_patch: [20.0, 40.0, 8.0],
        strip_gap: [10.0, 8.0, 2.0],
        faded_opacity: 0.4,
        number_pad: [12.0, 14.0],
        number_track_top: 3.0,
        preview_radius: 22.0,
        preview_gap: 8.0,
        page_pad: [18.0, 20.0, 16.0],
        page_title_gap: 14.0,
        footer_rule_pad: 16.0,
    };

    pub fn sidebar_width(&self, dialog_width: f32) -> f32 {
        (dialog_width * self.sidebar_fraction).clamp(self.sidebar_width[0], self.sidebar_width[1])
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickerMetrics {
    pub spin_pad: f32,
    pub fill_opacity: f32,
}

impl PickerMetrics {
    pub const DEFAULT: Self = Self { spin_pad: 4.0, fill_opacity: 0.10 };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayType {
    pub title2: TypeStyle,
    pub subtitle: TypeStyle,
    pub badge: TypeStyle,
    pub brush_name: TypeStyle,
    pub eyebrow: TypeStyle,
    pub hex: TypeStyle,
}

impl DisplayType {
    pub const DEFAULT: Self = Self {
        title2: TypeStyle { size: UI_TEXT_PX * 1.36, line_height: 26.0, weight: 800.0 },
        subtitle: TypeStyle { size: UI_TEXT_PX / 1.2, line_height: 15.0, weight: 400.0 },
        badge: TypeStyle { size: UI_TEXT_PX * 0.85, line_height: 16.0, weight: 600.0 },
        brush_name: TypeStyle { size: 14.0, line_height: 18.0, weight: 700.0 },
        eyebrow: TypeStyle { size: 10.5, line_height: 14.0, weight: 400.0 },
        hex: TypeStyle { size: UI_TEXT_PX * 1.6, line_height: 30.0, weight: 500.0 },
    };
}

const DRAWER_TITLE_SIZE: f32 = 15.0;
const DRAWER_TITLE_LINE_RATIO: f32 = 1.3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawerMetrics {
    pub tile_scale: Option<layer_ui::DrawerScale>,
    pub title: TypeStyle,
    pub padding: f32,
    pub row_radius: f32,
    pub set_row_height: f32,
    pub set_row_gap: f32,
    pub brush_row_gap: f32,
    pub sidebar_width: f32,
    pub section_row_height: f32,
    pub header_height: f32,
    pub header_button_visual: f32,
    pub header_button_hit: f32,
    pub header_button_radius: f32,
    pub chip_strip_height: f32,
    pub chip_gap: f32,
    pub chip_pad_x: f32,
    pub layer_thumb_size: f32,
    pub layer_edge_inset: f32,
    pub layer_depth_step: f32,
    pub layer_depth_max: f32,
    pub layer_mask_link_width: f32,
    pub layer_type_badge_size: f32,
    pub layer_type_badge_icon: f32,
    pub layer_import_note_badge_size: f32,
    pub layer_disclosure_footer_height: f32,
    pub palette_tile: i32,
    pub palette_gap: i32,
    pub palette_tile_inset: f32,
    pub palette_swatches_flush: bool,
    pub palette_swatch_span: Option<f32>,
}

impl DrawerMetrics {
    pub const fn title_inset(&self, narrow: bool) -> f32 { self.padding + if narrow { self.chip_pad_x } else { self.padding } }

    pub const fn title_style(scale: f32) -> TypeStyle {
        let size = (DRAWER_TITLE_SIZE * scale + 0.5) as u32 as f32;
        let line_height = (size * DRAWER_TITLE_LINE_RATIO + 0.5) as u32 as f32;
        TypeStyle { size, line_height, weight: DisplayType::DEFAULT.brush_name.weight }
    }

    pub const DEFAULT: Self = Self {
        tile_scale: None,
        title: Self::title_style(1.0),
        padding: PANEL_CONTROL_METRICS.group_spacing,
        row_radius: PANEL_CONTROL_METRICS.control_radius,
        set_row_height: crate::metrics::brush_library::SET_ROW_HEIGHT,
        set_row_gap: crate::metrics::brush_library::SET_ROW_GAP,
        brush_row_gap: crate::metrics::brush_library::BRUSH_ROW_GAP,
        sidebar_width: layer_ui::BRUSH_SETTINGS_SIDEBAR_WIDTH,
        section_row_height: 0.0,
        header_height: 55.0,
        header_button_visual: FormMetrics::ADWAITA.panel_header_button[0],
        header_button_hit: FormMetrics::ADWAITA.panel_header_button[0],
        header_button_radius: FormMetrics::ADWAITA.panel_header_button[1],
        chip_strip_height: crate::metrics::brush_library::CHIP_STRIP_HEIGHT,
        chip_gap: crate::metrics::brush_library::CHIP_GAP,
        chip_pad_x: crate::metrics::brush_library::CHIP_PAD_X,
        layer_thumb_size: crate::metrics::layers::THUMB_SIZE,
        layer_edge_inset: layer_ui::LAYER_EDGE_INSET,
        layer_depth_step: crate::metrics::layers::DEPTH_STEP,
        layer_depth_max: crate::metrics::layers::DEPTH_MAX,
        layer_mask_link_width: 10.0,
        layer_type_badge_size: crate::components::layer_row::LAYER_TYPE_BADGE_SIZE,
        layer_type_badge_icon: crate::components::layer_row::LAYER_TYPE_BADGE_ICON,
        layer_import_note_badge_size: crate::components::layer_row::LAYER_IMPORT_NOTE_BADGE_SIZE,
        layer_disclosure_footer_height: layer_ui::LayerDrawerSizing::FOOTER_HEIGHT,
        palette_tile: layer_ui::PaletteGridLayout::TILE,
        palette_gap: layer_ui::PaletteGridLayout::GAP,
        palette_tile_inset: crate::components::charts::PALETTE_TILE_INSET,
        palette_swatches_flush: false,
        palette_swatch_span: None,
    };

    pub const fn layer_thumb_radius(self) -> f32 {
        self.layer_thumb_size * 0.5
    }

    pub const fn layer_thumb_picture_radius(self) -> f32 {
        let r = self.layer_thumb_radius() - 1.0;
        if r > 0.0 { r } else { 0.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhoneMotionTokens {
    pub edge_sheet_spring: ctk::SpringParams,
    pub edge_sheet_fling: f32,
    pub edge_sheet_close_fling: f32,
    pub edge_slider_in: ctk::SpringParams,
    pub edge_slider_out: ctk::SpringParams,
    pub workspace_pager_spring: ctk::SpringParams,
    pub workspace_pager_fling: f32,
    pub workspace_pager_resistance: f32,
    pub menu_back_fling: f32,
    pub name_bar_hold_ns: u64,
}

impl PhoneMotionTokens {
    pub const DEFAULT: Self = Self {
        edge_sheet_spring: ctk::SpringParams::new(0.9, 1.0, 700.0),
        edge_sheet_fling: 800.0,
        edge_sheet_close_fling: 700.0,
        edge_slider_in: ctk::SpringParams::new(1.0, 1.0, 580.0),
        edge_slider_out: ctk::SpringParams::new(1.0, 1.0, 240.0),
        workspace_pager_spring: ctk::settle::CAROUSEL_SPRING,
        workspace_pager_fling: 300.0,
        workspace_pager_resistance: 0.10,
        menu_back_fling: 300.0,
        name_bar_hold_ns: 700_000_000,
    };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapyMetrics {
    pub typography: TypographyTokens,
    pub display: DisplayType,
    pub picker: PickerMetrics,
    pub spacing: SpacingTokens,
    pub radius: RadiusTokens,
    pub border: BorderTokens,
    pub icon: IconTokens,
    pub icons: IconNames,
    pub elevation: ElevationTokens,
    pub motion: MotionTokens,
    pub phone_motion: PhoneMotionTokens,
    pub tab_bar_height: f32,
    pub tile_size: f32,
    pub tile_gap: f32,
    pub control_height: f32,
    pub tab_grip_width: f32,
    pub drop_hint_radius: f32,
    pub drop_hint_border: f32,
    pub drop_hint_body_alpha: f32,
    pub drop_hint_alpha: f32,
    pub header_zone_alpha: [f32; 2],
    pub header_divider_inset: f32,
    pub header_divider_alpha: f32,
    pub tab_min_width: f32,
    pub tab_icon_only_width: f32,
    pub tab_min_text_width: f32,
    pub tab_natural_min_width: f32,
    pub tab_natural_max_width: f32,
    pub tab_char_width: f32,
    pub tab_padding_x: f32,
    pub tab_icon_gap: f32,
    pub grip_dot_radius: f32,
    pub grip_dot_spacing: f32,
    pub grip_dot_alpha: f32,
    pub dirty_expand_pad: f32,
    pub pad_drawer: f32,
    pub icon_bubble: f32,
    pub header_workspaces_width: f32,
    pub header_clock_width: f32,
    pub header_battery_width: f32,
    pub header_title_pad: f32,
    pub header_tab_select_pad: f32,
    pub header_menu_item_pad: f32,
    pub header_chrome_pad: f32,
    pub header_tool_pad: f32,
    pub header_title_pad_y: f32,
    pub badge_pad_x: f32,
    pub header_menu_bar_pad: f32,
    pub header_menu_bar_gap: f32,
    pub header_compact_menu_threshold: f32,
    pub header_fallback_inset: f32,
    pub header_fallback_height: f32,
    pub drawer_title_gap: f32,
    pub drawer_min_body_height: f32,
    pub layer_row_height: f32,
    pub prop_toggle_width: f32,
    pub prop_toggle_height: f32,
    pub prop_toggle_knob_diameter: f32,
    pub histogram_bars: usize,
    pub histogram_checkbox_size: f32,
    pub bubble_history_btn_size: f32,
    pub bubble_ring_thumb_radius: f32,
    pub bubble_ring_hit_expand: f32,
    pub bubble_readout_width: f32,
    pub bubble_readout_height: f32,
    pub bubble_layers_radius: f32,
    pub bubble_tag_radius: f32,
    pub status_radius: f32,
    pub brush_thumb_radius: f32,
    pub menu_radio_ring: f32,
    pub menu_radio_dot: f32,
    pub menu_check_row: MenuCheckRowMetrics,
    pub window_control_disc_padding: f32,
    pub form: FormMetrics,
    pub field: FieldMetrics,
    pub segmented: SegmentedMetrics,
    pub boxed_list: BoxedListMetrics,
    pub drawer: DrawerMetrics,
}

impl CapyMetrics {
    pub fn for_drawer(mut self, scale: layer_ui::DrawerScale) -> Self {
        let k = scale.factor();
        let pad = scale.padding();
        let corner = scale.corner_radius();
        let row_radius = scale.row_radius();
        let row_h = scale.row_height();
        let icon = scale.icon_size();
        let header_h = scale.header_height();
        let btn_visual = scale.header_button_visual();
        let btn_hit = scale.header_button_hit();
        let header_pad_y = ((header_h - btn_visual) * 0.5).max(0.0);
        let row_gap = (4.0 * k).round().max(2.0);

        self.control_height = scale.layer_action_button();
        self.drawer_min_body_height = (self.drawer_min_body_height * k).round();
        self.layer_row_height = scale.layer_row_height();
        self.form.field_height = self.form.field_height.max(self.control_height);
        self.field.icon_size = icon;
        self.field.dialog_height = self.field.dialog_height.max(self.control_height);
        self.field.dialog_radius = (self.field.dialog_radius * k).round();
        self.radius.surface = corner;
        self.radius.control = (self.radius.control * k).round();
        self.spacing.xs = scale.layer_gap_xs();
        self.spacing.sm = (self.spacing.sm * k).round();
        self.spacing.md = scale.layer_gap_md();
        self.spacing.lg = (self.spacing.lg * k).round();
        self.spacing.xl = (self.spacing.xl * k).round();
        self.spacing.panel_inset = pad;
        self.icon.xs = (self.icon.xs * k).round();
        self.icon.sm = (self.icon.sm * k).round();
        self.icon.md = icon;
        self.icon.lg = (self.icon.lg * k).round();
        self.icon.xl = (self.icon.xl * k).round();
        self.icon.chevron = scale.layer_lock_icon();

        self.form.panel_nav_radius = row_radius;
        self.form.panel_nav_pad = [pad, self.form.panel_nav_pad[1]];
        self.form.nav_row_gap = row_gap;
        self.form.panel_rail_pad = [pad, pad];
        self.form.chip_row_inset = pad;
        self.form.pad_radius = row_radius;
        self.form.panel_header_pad = [header_pad_y, pad, header_pad_y, pad];
        self.form.panel_header_button = [btn_visual, row_radius];

        self.drawer = DrawerMetrics {
            tile_scale: Some(scale),
            title: DrawerMetrics::title_style(k),
            padding: pad,
            row_radius,
            set_row_height: row_h,
            set_row_gap: row_gap,
            brush_row_gap: pad,
            sidebar_width: scale.brush_sidebar_width(),
            section_row_height: row_h,
            header_height: header_h,
            header_button_visual: btn_visual,
            header_button_hit: btn_hit,
            header_button_radius: row_radius,
            chip_strip_height: row_h,
            chip_gap: (crate::metrics::brush_library::CHIP_GAP * k).round(),
            chip_pad_x: (crate::metrics::brush_library::CHIP_PAD_X * k).round(),
            layer_thumb_size: scale.layer_thumb_size(),
            layer_edge_inset: scale.layer_edge_inset(),
            layer_depth_step: scale.layer_depth_step(),
            layer_depth_max: scale.layer_depth_max(),
            layer_mask_link_width: scale.layer_mask_link_width(),
            layer_type_badge_size: (crate::components::layer_row::LAYER_TYPE_BADGE_SIZE * k).round(),
            layer_type_badge_icon: (crate::components::layer_row::LAYER_TYPE_BADGE_ICON * k).round(),
            layer_import_note_badge_size: (crate::components::layer_row::LAYER_IMPORT_NOTE_BADGE_SIZE * k).round(),
            layer_disclosure_footer_height: scale.layer_disclosure_footer_height(),
            palette_tile: scale.palette_tile_size(),
            palette_gap: scale.palette_gap(),
            palette_tile_inset: (crate::components::charts::PALETTE_TILE_INSET * k).round(),
            palette_swatches_flush: false,
            palette_swatch_span: None,
        };
        self
    }

    pub fn with_palette_swatch_span(mut self, span: Option<f32>) -> Self {
        self.drawer.palette_swatch_span = span;
        self
    }

    pub fn for_drawer_opt(self, scale: Option<layer_ui::DrawerScale>) -> Self {
        match scale {
            Some(scale) => self.for_drawer(scale),
            None => self,
        }
    }

    pub fn for_phone_sheet_scale(self, scale: layer_ui::PhoneSheetScale) -> Self {
        match scale {
            layer_ui::PhoneSheetScale::Plain => self.for_phone_sheet(),
            layer_ui::PhoneSheetScale::List => self.for_drawer(layer_ui::PhoneLayout::drawer_scale()),
            layer_ui::PhoneSheetScale::Controls => self.for_phone_controls(),
        }
    }

    fn for_phone_controls(self) -> Self {
        let mut out = self.for_drawer(layer_ui::PhoneLayout::drawer_scale());
        out.drawer.palette_swatches_flush = true;
        out.form.brush_slider_slots = out.slider_row_slots();
        out.form.editor_pen_button = out.form.editor_pen_button.map(|v| out.drawer_scaled(v));
        out.form.chip_height = out.control_height;
        out.form.chip_strip_height = out.drawer.chip_strip_height;
        out.form.eye_width = out.drawer_scaled(out.form.eye_width);
        out.form.input_button = out.drawer_scaled(out.form.input_button);
        out.form.change_button = out.drawer_scaled(out.form.change_button);
        out.form.well_tile = out.form.well_tile.map(|v| out.drawer_scaled(v));
        out.form.well_radius = out.drawer_scaled(out.form.well_radius);
        out.prop_toggle_width = out.drawer_scaled(out.prop_toggle_width);
        out.prop_toggle_height = out.control_height;
        out.prop_toggle_knob_diameter = out.drawer_scaled(out.prop_toggle_knob_diameter);
        out
    }

    pub fn phone_menu_layout_style(&self) -> MenuStyle {
        let mut s = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        apply_menu_layout(self, CapyMenu::Phone, &mut s);
        s
    }

    pub fn for_phone_sheet(mut self) -> Self {
        let DrawerMetrics { padding: pad, title, header_height, .. } = self.for_drawer(layer_ui::PhoneLayout::drawer_scale()).drawer;
        (self.drawer.padding, self.drawer.title, self.drawer.header_height) = (pad, title, header_height);
        self.drawer.layer_edge_inset = pad;
        self.drawer.palette_swatches_flush = true;
        self.form.chip_row_inset = pad;
        self.form.panel_header_pad = [pad, pad, self.form.panel_header_pad[2], pad];
        self
    }

    pub fn drawer_scaled(&self, length: f32) -> f32 {
        match self.drawer.tile_scale {
            Some(scale) => (length * scale.factor()).round(),
            None => length,
        }
    }

    pub fn slider_row_slots(&self) -> ctk::SliderRowSlots {
        ctk::SliderRowSlots {
            label: self.control_height,
            band: self.drawer_scaled(ctk::SliderRowSlots::GTK.band),
            overlap: self.drawer_scaled(ctk::SliderRowSlots::GTK.overlap),
        }
    }

    pub fn slider_row_height(&self) -> f32 {
        self.slider_row_slots().row_height()
    }

    pub fn fit_layer_row_width(&self, row_width: f32) -> Self {
        let Some(scale) = self.drawer.tile_scale else { return *self; };
        let fitted = scale.fit_layers_width(row_width);
        if (fitted.factor() - scale.factor()).abs() < 1e-4 {
            return *self;
        }
        let mut out = CAPY_METRICS.for_drawer(fitted);
        out.layer_row_height = self.layer_row_height;
        out.drawer.layer_disclosure_footer_height = self.drawer.layer_disclosure_footer_height;
        out
    }

    pub(crate) fn choice_field_metrics(&self) -> ctk::style::MenuButtonMetrics {
        let pad = PANEL_CONTROL_METRICS.field_padding;
        ctk::style::MenuButtonMetrics { pad_x: pad, icon_pad_x: pad, icon_size: self.icon.md,
            icon_gap: self.spacing.md, chevron_size: self.icon.md, text_gap: self.spacing.md,
            label_ink: Some(self.typography.header.size * (UI_FONT_CAP_HEIGHT_EM + 2.0 * UI_FONT_SIDE_BEARING_EM)) }
    }

    pub(crate) fn standard_menu_button_metrics(&self) -> ctk::style::MenuButtonMetrics {
        ctk::style::MenuButtonMetrics {
            pad_x: self.spacing.md,
            icon_pad_x: self.spacing.md,
            icon_size: self.icon.md,
            icon_gap: self.spacing.sm,
            chevron_size: self.icon.md,
            text_gap: self.spacing.md,
            label_ink: None,
        }
    }

    pub const DEFAULT: Self = {
        let base = Tokens::dark();
        let m = PANEL_CONTROL_METRICS;
        let typography = TypographyTokens {
            xs: TypeStyle { size: UI_TEXT_PX * 0.75, line_height: 14.0, weight: 400.0 },
            sm: TypeStyle { size: UI_TEXT_PX * 9.0 / 11.0, line_height: 15.0, weight: 400.0 },
            caption: TypeStyle { size: UI_TEXT_PX * 0.9, line_height: 16.0, weight: 400.0 },
            body: TypeStyle { size: UI_TEXT_PX, line_height: 18.0, weight: 400.0 },
            label: TypeStyle { size: UI_TEXT_PX, line_height: 18.0, weight: 500.0 },
            header: TypeStyle { size: UI_TEXT_PX, line_height: 18.0, weight: 700.0 },
            title: TypeStyle { size: UI_TEXT_PX, line_height: 18.0, weight: 700.0 },
        };
        let spacing = SpacingTokens {
            xs: m.compound_spacing,
            sm: m.control_spacing,
            md: m.group_spacing,
            lg: m.inset,
            xl: 10.0,
            panel_inset: PANEL_CONTENT_INSET,
            pad_compact: 5.0,
            separator: 1.0,
        };
        Self {
            typography,
            display: DisplayType::DEFAULT,
            picker: PickerMetrics::DEFAULT,
            spacing,
            radius: RadiusTokens { control: m.control_radius, surface: SURFACE_RADIUS, ..base.radius },
            border: base.border,
            icon: IconTokens { md: m.icon_size, ..base.icon },
            icons: CAPY_ICONS,
            elevation: ElevationTokens {
                panel_offset: m.panel_shadow_offset,
                panel_blur: m.panel_shadow_blur,
                panel_opacity: m.panel_shadow_opacity,
                expanded_offset: m.expanded_shadow_offset,
                expanded_blur: m.expanded_shadow_blur,
                expanded_opacity: m.expanded_shadow_opacity,
            },
            motion: MotionTokens { emphasized: Duration::from_millis(PANEL_EXPANSION_MS as u64), shared_element_radius: SURFACE_RADIUS, ..MotionTokens::DEFAULT },
            phone_motion: PhoneMotionTokens::DEFAULT,
            tab_bar_height: TAB_BAR_HEIGHT,
            tile_size: TILE_SIZE,
            tile_gap: TILE_GAP,
            control_height: m.control_height,
            tab_grip_width: m.tab_grip_width,
            drop_hint_radius: m.drop_hint_radius,
            drop_hint_border: m.drop_hint_border,
            drop_hint_body_alpha: m.drop_hint_body_alpha,
            drop_hint_alpha: m.drop_hint_alpha,
            header_zone_alpha: [0.8, 0.35],
            header_divider_inset: 10.0,
            header_divider_alpha: 0.5,
            tab_min_width: 28.0,
            tab_icon_only_width: 36.0,
            tab_min_text_width: 56.0,
            tab_natural_min_width: 64.0,
            tab_natural_max_width: 148.0,
            tab_char_width: 8.2,
            tab_padding_x: m.inset,
            tab_icon_gap: m.group_spacing,
            grip_dot_radius: 1.5,
            grip_dot_spacing: 5.0,
            grip_dot_alpha: 0.45,
            dirty_expand_pad: 4.0,
            pad_drawer: m.inset,
            icon_bubble: 22.0,
            header_workspaces_width: 144.0,
            header_clock_width: 56.0,
            header_battery_width: 44.0,
            header_title_pad: 16.0,
            header_tab_select_pad: 4.0,
            header_menu_item_pad: 16.0,
            header_chrome_pad: 6.0,
            header_tool_pad: 4.0,
            header_title_pad_y: 6.0,
            badge_pad_x: 7.0,
            header_menu_bar_pad: 5.0,
            header_menu_bar_gap: 2.0,
            header_compact_menu_threshold: 120.0,
            header_fallback_inset: m.inset,
            header_fallback_height: TILE_SIZE,
            drawer_title_gap: 22.0,
            drawer_min_body_height: 260.0,
            layer_row_height: m.layer_unit_height + 2. * m.compound_spacing,
            prop_toggle_width: m.switch_size()[0],
            prop_toggle_height: m.switch_size()[1],
            prop_toggle_knob_diameter: m.switch_knob,
            histogram_bars: 32,
            histogram_checkbox_size: 16.0,
            bubble_history_btn_size: 48.0,
            bubble_ring_thumb_radius: 9.0,
            bubble_ring_hit_expand: 8.0,
            bubble_readout_width: 84.0,
            bubble_readout_height: 24.0,
            bubble_layers_radius: 20.0,
            bubble_tag_radius: 9.0,
            status_radius: 12.0,
            brush_thumb_radius: squircle_radius(TOOLBAR_SLIDER_PAINT.radius),
            menu_radio_ring: 18.0,
            menu_radio_dot: 8.0,
            menu_check_row: MenuCheckRowMetrics { height: 30.0, pad_x: 8.0, hover_alpha: 0.07, label_indent: 18.0 },
            window_control_disc_padding: 4.0,
            form: FormMetrics::ADWAITA,
            field: FIELD_METRICS,
            segmented: SEGMENTED_METRICS,
            boxed_list: BOXED_LIST_METRICS,
            drawer: DrawerMetrics::DEFAULT,
        }
    };

}

pub const CAPY_METRICS: CapyMetrics = CapyMetrics::DEFAULT;

pub(crate) const UI_FONT_CAP_HEIGHT_EM: f32 = 0.7275;
pub(crate) const UI_FONT_SIDE_BEARING_EM: f32 = 0.0879;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CapyClass;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyTextInput { #[default] Field, Page, Alert, Picker, Spin, CommandBar }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyButton {
    #[default]
    Standard,
    Header,
    Accent,
    Destructive,
    Pill,
    Ghost,
    GhostDestructive,
    Tile,
    ImageChoice,
    CircleIcon,
    Glyph,
    AccentToggle,
    ListRow,
    CompactAction,
    PanelAction,
    Chip,
    Raised,
    Secondary,
    SecondaryDestructive,
    AlertControl,
    Suggested,
    Response,
    ResponseSuggested,
    WindowClose,
    PaneHeader,
    ColorStrip,
    CardAction,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapySlider {
    #[default]
    Labeled,
    Dialog,
    Preference,
    BrushSettings,
    Editor,
    Compact,
    AxisVertical,
    AxisHorizontal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyToggle { #[default] Panel, Row, Editor }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapySegmented { #[default] Linked, Flat, Well }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyCheckbox {
    #[default]
    Standard,
    Compact,
    Strip,
    Dialog,
    Radio,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyMenuButton {
    #[default]
    Standard,
    PaletteSelector,
    ChoiceMenu,
    ChoiceField,
    AlertChoice,
    VerticalChoice,
    Flat,
    Title,
    Secondary,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyTabBar {
    #[default]
    Dock,
    Equal,
    Document,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapySeparator {
    #[default]
    Border,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyDialog {
    #[default]
    Modal,
    Manager,
    Alert,
    Search,
    Sheet,
    Floating,
    FloatingSheet,
    Strip,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyToast {
    #[default]
    Info,
    Error,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyWindowControl {
    #[default]
    Standard,
    Close,
    PhoneClose,
    Flat,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapySurface {
    #[default]
    Panel,
    PanelElevated,
    Overlay,
    HeaderBar,
    HeaderDocumentTab,
    HeaderWorkspaces,
    MenuWorkspaces,
    CollapsedColumn,
    Sheet,
    Bridge,
    BubbleFace,
    BubbleFaceSelected,
    BubbleHalo,
    BubbleReadout,
    LayersBubbleFace,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuCheckRowMetrics { pub height: f32, pub pad_x: f32, pub hover_alpha: f32, pub label_indent: f32 }

pub fn linear_luminance(rgb: [f32; 3]) -> f32 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

pub fn relative_luminance(c: Color) -> f32 {
    linear_luminance([srgb_decode(c.0[0]), srgb_decode(c.0[1]), srgb_decode(c.0[2])])
}

pub fn contrast_ratio_luminance(l1: f32, l2: f32) -> f32 {
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

pub fn contrast_ratio(fg: Color, bg: Color) -> f32 {
    contrast_ratio_luminance(relative_luminance(fg), relative_luminance(bg))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapyTheme {
    pub palette: CapyPalette,
    pub metrics: CapyMetrics,
    pub high_contrast: bool,
    pub backdrop: Backdrop,
    pub hdr_headroom: f32,
    tokens: Tokens,
}

impl Default for CapyTheme {
    fn default() -> Self {
        Self::dark_default()
    }
}

pub static UI_FONT: ctk::style::text_measure::BundledFontFamily = ctk::style::text_measure::BundledFontFamily {
    name: layer_ui::ColorArcCaption::FONT_FAMILY,
    faces: &[
        include_bytes!("../fonts/adwaita-sans/AdwaitaSans-Regular.ttf"),
        #[cfg(not(target_arch = "wasm32"))]
        include_bytes!("../fonts/adwaita-sans/AdwaitaSans-Italic.ttf"),
    ],
    fallbacks: &[
        #[cfg(not(target_arch = "wasm32"))]
        include_bytes!("../fonts/noto-sans-cjk/NotoSansCJK-VF-Subset.otf"),
        include_bytes!("../fonts/noto-sans-thai/NotoSansThai-VF.ttf"),
        include_bytes!("../fonts/noto-sans-math/NotoSansMath-Subset.ttf"),
    ],
};

impl CapyTheme {
    pub fn launch_background(&self, screen: layer_ui::gallery::ScreenMode) -> Color {
        match screen {
            layer_ui::gallery::ScreenMode::Gallery => self.gallery_tokens().background,
            layer_ui::gallery::ScreenMode::Canvas => self.palette.surround,
        }
    }
    pub fn launch_trough(&self) -> SliderStyle {
        self.slider_style(CapySlider::BrushSettings, SurfaceTone::Opaque, Interaction::NONE)
    }
    pub fn progress_style(&self, tone: SurfaceTone) -> ProgressStyle {
        let c = &self.palette;
        let track_fill = if tone == SurfaceTone::Opaque { c.text_input_fill } else { c.text.with_alpha(0.12) };
        ProgressStyle { track_height: PROGRESS_TRACK_HEIGHT, track_fill, fill: c.accent }
    }

    pub fn menu_button_natural_width(&self, class: CapyMenuButton, tone: SurfaceTone, has_icon: bool, height: f32, label: impl FnOnce(TypeStyle) -> f32) -> f32 {
        let style = self.menu_button_style(class, tone, Interaction::default());
        style.metrics.natural_width(has_icon, label(style.text), height)
    }

    pub fn button_natural_width(&self, class: CapyButton, tone: SurfaceTone, label: impl FnOnce(TypeStyle) -> f32) -> f32 {
        let style = self.button_style(class, tone, Interaction::default());
        label(style.text) + style.pad_x * 2.0
    }

    pub fn popup_menu_style(&self, class: CapyMenu, presentation: Option<layer_ui::MenuPresentation>) -> MenuStyle {
        let mut style = self.menu_style(class, SurfaceTone::Opaque, Interaction::default());
        if matches!(class, CapyMenu::ChoiceList | CapyMenu::Dropdown) {
            style.anchor_align = ctk::PlacementAlign::Start;
        } else if class == CapyMenu::Value {
            style.anchor_align = ctk::PlacementAlign::End;
        } else if class == CapyMenu::Button || presentation.is_some_and(|p| p.has_arrow) {
            (style.has_pointer, style.anchor_gap) = (true, MENU_POINTER_LENGTH);
        }
        style
    }


    const fn build_tokens(palette: CapyPalette, m: CapyMetrics) -> Tokens {
        Tokens {
            color: palette.to_color_tokens(),
            typography: m.typography,
            spacing: m.spacing,
            radius: m.radius,
            border: m.border,
            icon: m.icon,
            icons: m.icons,
            elevation: m.elevation,
            motion: m.motion,
        }
    }

    pub fn dark_default() -> Self {
        Self::for_theme(&Settings::default(), Theme::Dark, default_platform())
    }

    pub fn light_default() -> Self {
        Self::for_theme(&Settings::default(), Theme::Light, default_platform())
    }

    pub fn install_ui_font() {
        static RESIDENT: std::sync::Once = std::sync::Once::new();
        RESIDENT.call_once(|| UI_FONT.install_as_sans(ctk::style::text_measure::shared_resident_fonts()));
    }

    pub fn from_palette(palette: &ThemePalette, dark: bool) -> Self {
        Self::install_ui_font();
        let capy = CapyPalette::from_palette(palette, dark);
        let metrics = CAPY_METRICS;
        Self {
            tokens: Self::build_tokens(capy, metrics),
            palette: capy,
            metrics,
            high_contrast: false,
            backdrop: Backdrop::Active,
            hdr_headroom: 1.0,
        }
    }

    pub fn for_theme(settings: &Settings, theme: Theme, platform: Platform) -> Self {
        Self::from_palette(&settings.palette(theme, platform, None), theme == Theme::Dark)
    }

    pub fn from_ctk_default(theme: &DefaultTheme) -> Self {
        let capy = CapyPalette::from_ctk_default(theme);
        let metrics = CAPY_METRICS;
        Self {
            tokens: Self::build_tokens(capy, metrics),
            palette: capy,
            metrics,
            high_contrast: false,
            backdrop: Backdrop::Active,
            hdr_headroom: 1.0,
        }
    }

    pub fn with_opaque_panels(mut self) -> Self {
        self.palette.surface = self.palette.panel_opaque;
        self.palette.surface_strip = self.palette.tabbar_opaque;
        self.palette.header_glass = None;
        self.tokens = Self::build_tokens(self.palette, self.metrics);
        self
    }

    pub fn with_hdr_headroom(mut self, headroom: f32) -> Self {
        self.hdr_headroom = headroom.max(1.0);
        self
    }

    pub const fn uses_glass(&self) -> bool {
        !self.high_contrast && self.palette.header_glass.is_some()
    }

    pub const fn with_backdrop(mut self, backdrop: Backdrop) -> Self {
        self.backdrop = backdrop;
        self
    }

    pub fn for_drawer(&self, scale: Option<layer_ui::DrawerScale>) -> Self {
        let Some(scale) = scale else { return *self };
        let metrics = self.metrics.for_drawer(scale);
        Self {
            tokens: Self::build_tokens(self.palette, metrics),
            metrics,
            ..*self
        }
    }

    pub fn with_palette_swatch_span(&self, span: Option<f32>) -> Self {
        if self.metrics.drawer.palette_swatch_span == span {
            return *self;
        }
        let metrics = self.metrics.with_palette_swatch_span(span);
        Self { metrics, ..*self }
    }

    pub fn for_phone_sheet_scale(&self, scale: layer_ui::PhoneSheetScale) -> Self {
        let metrics = self.metrics.for_phone_sheet_scale(scale);
        Self {
            tokens: Self::build_tokens(self.palette, metrics),
            metrics,
            ..*self
        }
    }

    pub(crate) fn without_drawer_scale(&self) -> Self {
        if self.metrics.drawer.tile_scale.is_none() {
            return *self;
        }
        let mut metrics = CAPY_METRICS;
        metrics.typography = self.metrics.typography;
        metrics.display = self.metrics.display;
        Self {
            tokens: Self::build_tokens(self.palette, metrics),
            metrics,
            ..*self
        }
    }

    pub fn fit_layer_row_width(&self, row_width: f32) -> Self {
        let metrics = self.metrics.fit_layer_row_width(row_width);
        if metrics == self.metrics {
            return *self;
        }
        Self {
            tokens: Self::build_tokens(self.palette, metrics),
            metrics,
            ..*self
        }
    }

    pub fn paint_window_outline<T, O>(&self, ctx: &mut ctk::PaintCtx<'_, T, O>, viewport: [f32; 2], radius: f32, shape: ctk::WindowControlShape) {
        let alpha = if self.high_contrast { WINDOW_OUTLINE_HIGH_CONTRAST } else { WINDOW_OUTLINE };
        let color = if shape == ctk::WindowControlShape::Breeze {
            ctk::Lerp::lerp(self.surface_style(CapySurface::HeaderBar, SurfaceTone::Opaque).tint.with_alpha(1.0), self.palette.text, BREEZE_OUTLINE_MIX)
        } else {
            Color::WHITE.with_alpha(alpha)
        };
        ctx.declare(Rect::new(0.0, 0.0, viewport[0], viewport[1])).radius(radius).shape(ShapeKind::Circle).border(Border::new(color, 1.0)).finish();
    }

    pub fn backdrop_amount<T, O>(&self, ctx: &mut ctk::PaintCtx<'_, T, O>, part: impl std::hash::Hash) -> f32 {
        let dimmed = self.backdrop == Backdrop::DimHeader;
        ctx.transition_value(("backdrop", part), f32::from(u8::from(dimmed)), Some(self.metrics.motion.tint()))
    }

    pub fn backdrop_sidebar<T, O>(&self, ctx: &mut ctk::PaintCtx<'_, T, O>, part: impl std::hash::Hash) -> Color {
        ctk::Lerp::lerp(self.palette.sidebar, self.palette.sidebar_backdrop, self.backdrop_amount(ctx, part))
    }

    pub fn backdrop_content_opacity<T, O>(&self, ctx: &mut ctk::PaintCtx<'_, T, O>, part: impl std::hash::Hash) -> f32 {
        ctk::Lerp::lerp(1.0, BACKDROP_CONTENT_OPACITY, self.backdrop_amount(ctx, part))
    }

    pub fn header_edge_rule(&self, surface: Color) -> Color {
        let line = if self.high_contrast { self.palette.border } else { self.palette.raised_bar };
        alpha_over(surface.with_alpha(1.0), line, line.0[3])
    }

    pub fn with_high_contrast(mut self, high_contrast: bool) -> Self {
        self.high_contrast = high_contrast;
        let defaults = FormMetrics::ADWAITA;
        self.metrics.form.disabled_opacity = if high_contrast { HIGH_CONTRAST_DISABLED_OPACITY } else { defaults.disabled_opacity };
        self.metrics.form.dim_opacity = if high_contrast { HIGH_CONTRAST_DIM_OPACITY } else { defaults.dim_opacity };
        self
    }

    pub fn colors_fingerprint(&self) -> u64 {
        hash_key((self.palette.fingerprint(), self.high_contrast, self.hdr_headroom.to_bits()))
    }

    pub fn shadow_bounds(&self, rect: Rect, elevated: bool) -> Rect {
        self.metrics.elevation.shadow_bounds(rect, elevated)
    }

    pub const fn shadow(&self, elevated: bool) -> Shadow {
        let e = self.metrics.elevation;
        let (color, offset, blur_radius) = if elevated {
            (self.palette.expanded_shadow, e.expanded_offset, e.expanded_blur)
        } else {
            (self.palette.shadow, e.panel_offset, e.panel_blur)
        };
        Shadow { color, offset: [0.0, offset], blur_radius }
    }

    pub(crate) const fn std_border(&self, color: Color) -> Border {
        Border::new(color, self.metrics.border.standard)
    }

    pub(crate) const fn high_contrast_border(&self) -> Border {
        if self.high_contrast {
            let text = self.palette.text;
            self.std_border(text.with_alpha(text.0[3] * HIGH_CONTRAST_BORDER_ALPHA))
        } else {
            Border::NONE
        }
    }

    pub(crate) const fn body_type(&self, size: f32, line_height: f32) -> TypeStyle {
        TypeStyle { size, line_height, weight: self.metrics.typography.body.weight }
    }

    const fn ctk_base(&self) -> DefaultTheme {
        DefaultTheme::from_tokens(self.tokens)
    }

    pub fn page_control_fill(&self) -> Color {
        let c = &self.palette;
        alpha_over(c.settings, c.control_fill.with_alpha(1.0), c.control_fill.0[3])
    }

    pub fn picker_field_fill(&self) -> Color {
        let text = self.palette.text;
        text.with_alpha(text.0[3] * self.metrics.picker.fill_opacity)
    }

    fn raised_fill(&self, step: usize) -> Color {
        let c = &self.palette;
        alpha_over(c.settings, c.text, RAISED_FILL_ALPHA[usize::from(c.dark)][step])
    }

    pub fn dialog_field_fill(&self) -> Color {
        let text = self.palette.text;
        text.with_alpha(text.0[3] * self.metrics.field.fill_opacity)
    }

    pub fn field_focus_ring(&self, state: Interaction) -> Option<FocusRing> {
        let f = &self.metrics.field;
        state.intersects(Interaction::FOCUSED | Interaction::SELECTED).then_some(FocusRing {
            color: self.palette.standalone_accent.with_alpha(if self.high_contrast { 0.8 } else { f.focus_ring_opacity }),
            width: f.focus_ring_width,
            offset: -f.focus_ring_width,
        })
    }

    pub(crate) fn focus_ring(&self, state: Interaction) -> Option<FocusRing> {
        state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing {
            color: self.palette.accent.with_alpha(if self.high_contrast { 0.8 } else { 0.5 }),
            width: self.metrics.border.thumb,
            offset: -self.metrics.border.thumb,
        })
    }

    pub fn flat_tint(&self, state: Interaction) -> Color {
        let [hover, press] = FLAT_BUTTON_TINT;
        self.state_tint(Color::TRANSPARENT, state, hover, press)
    }

    pub fn state_amount(state: Interaction, hover_alpha: f32, press_alpha: f32) -> f32 {
        if state.contains(Interaction::DISABLED) {
            0.0
        } else if state.contains(Interaction::PRESSED) {
            press_alpha
        } else if state.contains(Interaction::HOVER) {
            hover_alpha
        } else {
            0.0
        }
    }

    pub fn tinted(&self, base: Color, amount: f32) -> Color { alpha_over(base, self.palette.text, amount) }

    pub fn state_tint(&self, base: Color, state: Interaction, hover_alpha: f32, press_alpha: f32) -> Color {
        self.tinted(base, Self::state_amount(state, hover_alpha, press_alpha))
    }

    pub fn bubble_state_fill(&self, selected: bool, state: Interaction) -> Color {
        let base = if selected { self.palette.switcher_selection_glass } else { Color::TRANSPARENT };
        self.state_tint(base, state, 0.07, 0.14)
    }

    pub fn press(&self) -> ctk::PressStyle {
        ctk::PressStyle {
            depth: 0.94,
            max_inset: 6.0,
            press: ctk::Curve::critical_spring(56.0),
            release: ctk::Curve::critical_spring(38.0),
        }
    }

    pub fn gallery_tokens(&self) -> GalleryTokens {
        let (m, c) = (&self.metrics, &self.palette);
        let t = &m.typography;
        let background = alpha_over(c.view, c.panel_opaque, 0.5);
        let [red, green, blue, alpha] = background.0;
        let [shade_red, shade_green, shade_blue] = GALLERY_SIDEBAR_SHADE.map(|levels| levels / 255.0);
        GalleryTokens {
            background,
            sidebar_fill: Color::rgba(red - shade_red, green - shade_green, blue - shade_blue, alpha),
            bar_fill: c.panel_opaque,
            bar_border: c.border,
            tile_edge: Border::new(c.text.with_alpha(0.16), m.border.standard),
            blank_card_fill: alpha_over(background, c.card, 0.78),
            card_selected_border: Border::new(c.accent, m.border.thumb),
            stack_sheet_fills: STACK_SHEET_TINTS.map(|tint| alpha_over(background, if c.dark { c.panel_opaque } else { c.card }, tint)),
            preview_overlay: Color::TRANSPARENT,
            preview_placeholder: c.view,
            preview_paper: c.paper_tile_fill,
            open_pill_fill: c.accent,
            open_pill_text: c.accent_fg,
            device_pill_fill: c.popup_surface.with_alpha(0.92),
            device_pill_text: c.view_foreground,
            cloud_scrim: c.scrim,
            cloud_icon: c.accent_fg,
            check_fill: Color::rgba(0.0, 0.0, 0.0, 0.24),
            check_border: Border::new(Color::WHITE, m.border.thumb),
            check_selected_fill: c.accent,
            check_selected_icon: c.accent_fg,
            banner_fill: c.panel_opaque,
            banner_warning_fill: alpha_over(c.panel_opaque, c.warning, 0.14),
            banner_text: c.text,
            error_text: c.error,
            title_style: t.label,
            title_color: c.text,
            detail_style: t.caption,
            detail_color: c.secondary_text,
            badge_style: TypeStyle { weight: t.label.weight, ..t.xs },
            heading_style: t.title,
            card_radius: m.radius.surface,
            pill_radius: crate::metrics::gallery::PILL_RADIUS,
            focus_ring_color: c.accent.with_alpha(if self.high_contrast { 0.8 } else { 0.5 }),
            focus_ring_width: m.border.thumb,
        }
    }
}

impl ButtonCatalog for CapyTheme {
    type Class = CapyButton;

    fn button_style(&self, class: Self::Class, _tone: SurfaceTone, state: Interaction) -> ButtonStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let t = &m.typography;
        let dis = state.contains(Interaction::DISABLED);
        let sel = state.contains(Interaction::SELECTED);
        let pre = state.contains(Interaction::PRESSED);
        let hov = state.contains(Interaction::HOVER);
        let set_fg = |s: &mut ButtonStyle, fg: Color| {
            s.text_color = fg;
            s.icon_color = fg;
        };
        let mut s = ButtonStyle {
            fill: Color::TRANSPARENT,
            border: self.high_contrast_border(),
            focus_ring: self.focus_ring(state),
            radius: m.radius.control,
            pill: true,
            shape: ShapeKind::Squircle,
            text_color: c.text,
            icon_color: c.text,
            text: t.body,
            icon_size: m.icon.md,
            pad_x: m.spacing.md,
            gap: m.spacing.md,
            transition: Some(m.motion.control_state()),
        };
        let (hover_a, press_a) = match class {
            CapyButton::Header | CapyButton::PaneHeader => (0.10, 0.16),
            CapyButton::Standard => (FLAT_BUTTON_TINT[0], FLAT_BUTTON_TINT[1]),
            CapyButton::CardAction => (0.05, 0.11),
            _ => (0.08, 0.16),
        };
        match class {
            CapyButton::Accent | CapyButton::Suggested | CapyButton::ResponseSuggested => {
                s.fill = c.accent;
                s.border = if self.high_contrast { self.std_border(c.accent_fg) } else { Border::NONE };
                set_fg(&mut s, c.accent_fg);
                s.text = t.header;
                if class == CapyButton::Suggested {
                    s.text = t.label;
                    s.pad_x = m.form.footer_button_pad;
                } else if class == CapyButton::ResponseSuggested {
                    [s.radius, s.pad_x] = m.form.response_radius_pad;
                }
            }
            CapyButton::Destructive | CapyButton::SecondaryDestructive => {
                let [rest, hover, press] = DESTRUCTIVE_BUTTON_FILL_ALPHA;
                s.fill = c.destructive.with_alpha(if pre { press } else if hov { hover } else { rest });
                s.border = if self.high_contrast { self.std_border(c.destructive) } else { Border::NONE };
                set_fg(&mut s, c.destructive);
                if class == CapyButton::SecondaryDestructive {
                    s.text = t.label;
                    s.pad_x = m.form.footer_button_pad;
                } else {
                    s.text = t.header;
                }
            }
            CapyButton::Header | CapyButton::PaneHeader => {
                s.fill = if sel { c.header_selection } else { Color::TRANSPARENT };
                s.text = t.label;
                s.pad_x = m.spacing.lg;
                if class == CapyButton::PaneHeader { set_fg(&mut s, c.view_foreground); }
            }
            CapyButton::Pill => {
                s.fill = if sel {
                    if hov && !pre && !dis {
                        c.header_selection_hover
                    } else {
                        c.switcher_selection_glass
                    }
                } else {
                    Color::TRANSPARENT
                };
                s.text = t.label;
                s.pad_x = m.spacing.lg;
            }
            CapyButton::Ghost | CapyButton::GhostDestructive => {
                s.fill = Color::TRANSPARENT;
                if class == CapyButton::GhostDestructive {
                    set_fg(&mut s, c.destructive);
                } else if sel {
                    set_fg(&mut s, c.accent);
                }
                s.text = t.label;
            }
            CapyButton::ImageChoice => {
                let f = &m.form;
                s.fill = if sel { c.selection } else { c.text.with_alpha(c.text.0[3] * f.image_choice_fill) };
                if sel { s.border = Border::new(c.accent, f.image_choice_ring); }
                s.radius = f.image_choice_radius;
            }
            CapyButton::Tile => {
                if sel {
                    s.fill = c.selection;
                }
                s.text = t.caption;
                s.pad_x = m.spacing.md;
            }
            CapyButton::AccentToggle => {
                if sel {
                    s.fill = c.accent;
                    set_fg(&mut s, c.accent_fg);
                }
                s.text = t.body;
                s.pad_x = m.spacing.md;
            }
            CapyButton::CircleIcon => {
                s.shape = ShapeKind::Circle;
                s.text = t.body;
                s.icon_size = m.icon.sm;
                s.pad_x = m.spacing.sm;
            }
            CapyButton::Glyph => {}
            CapyButton::ListRow => {
                s.radius = m.drawer.row_radius;
                if sel {
                    s.fill = c.selection;
                }
                s.text = t.header;
                s.icon_size = m.icon.lg;
            }
            CapyButton::PanelAction => {
                s.fill = if sel { c.selection } else { c.control_fill };
            }
            CapyButton::Chip => {
                s.radius = PILL_RADIUS;
                s.pad_x = m.spacing.xl;
                if sel {
                    s.fill = c.accent;
                    set_fg(&mut s, c.accent_fg);
                } else {
                    s.fill = c.text.with_alpha(c.text.0[3] * CHIP_FILL_ALPHA);
                }
            }
            CapyButton::CompactAction => {
                s.pad_x = m.spacing.sm;
            }
            CapyButton::Secondary => {
                s.fill = c.text.with_alpha(c.text.0[3] * SECONDARY_BUTTON_FILL_ALPHA[usize::from(c.dark)]);
                s.text = t.label;
                s.pad_x = m.form.footer_button_pad;
            }
            CapyButton::Standard => {
                if sel {
                    s.fill = c.selection;
                }
            }
            CapyButton::ColorStrip => {
                s.fill = if sel || pre { c.alert_controls[2] } else if hov { c.alert_controls[1] } else { c.settings };
                (s.shape, s.radius) = (ShapeKind::Squircle, m.radius.surface);
                set_fg(&mut s, c.view_foreground);
            }
            CapyButton::CardAction => {
                s.fill = alpha_over(c.panel_opaque, c.text, if c.dark { 0.09 } else { 0.05 });
                s.pill = false;
                s.text = TypeStyle { size: 14.0, line_height: 18.0, weight: 600.0 };
                s.pad_x = m.spacing.xs;
            }
            CapyButton::Raised | CapyButton::AlertControl | CapyButton::WindowClose | CapyButton::Response => {
                s.fill = match class {
                    CapyButton::Raised if sel => c.control_active,
                    CapyButton::Raised if pre => self.raised_fill(1),
                    CapyButton::Raised if hov => self.raised_fill(0),
                    CapyButton::Raised => self.page_control_fill(),
                    CapyButton::WindowClose if sel || pre => c.control_active,
                    CapyButton::WindowClose if hov => c.control_hover,
                    CapyButton::WindowClose => c.native_control_fill,
                    _ if sel || pre => c.alert_controls[2],
                    _ if hov => c.alert_controls[1],
                    _ => c.alert_controls[0],
                };
                if matches!(class, CapyButton::Raised | CapyButton::AlertControl) {
                    s.text = t.label;
                    s.pad_x = m.form.footer_button_pad;
                } else {
                    s.text = t.header;
                    s.pad_x = m.form.row_pad[0] + 3.0;
                }
                if class == CapyButton::WindowClose {
                    s.shape = ShapeKind::Squircle;
                    s.radius = m.form.close_diameter * 0.5;
                    s.icon_size = layer_ui::PANEL_CONTROL_METRICS.icon_size;
                } else if class == CapyButton::Response {
                    [s.radius, s.pad_x] = m.form.response_radius_pad;
                }
                if matches!(class, CapyButton::Response | CapyButton::AlertControl) {
                    set_fg(&mut s, c.view_foreground);
                }
            }
        }
        if dis {
            let fade = |color: Color| color.with_alpha(color.0[3] * m.form.disabled_opacity);
            (s.text_color, s.icon_color, s.fill) = (fade(s.text_color), fade(s.icon_color), fade(s.fill));
        } else if matches!(class, CapyButton::Accent | CapyButton::Suggested | CapyButton::ResponseSuggested) || (class == CapyButton::Chip && sel) {
            if pre {
                s.fill = alpha_over(s.fill, ACCENT_BUTTON_PRESS_SHADE, ACCENT_BUTTON_PRESS_SHADE.0[3]);
            } else if hov {
                s.fill = alpha_over(s.fill, c.accent_fg, ACCENT_BUTTON_HOVER_ALPHA);
            }
        } else if !matches!(class, CapyButton::Destructive | CapyButton::SecondaryDestructive | CapyButton::Glyph) && (sel || !matches!(class, CapyButton::AlertControl | CapyButton::WindowClose | CapyButton::Response | CapyButton::Raised | CapyButton::ColorStrip)) {
            if pre {
                s.fill = alpha_over(s.fill, c.text, press_a);
            } else if hov && !(class == CapyButton::Pill && sel) {
                s.fill = alpha_over(s.fill, c.text, hover_a);
            }
        }
        s
    }
}

impl SliderCatalog for CapyTheme {
    type Class = CapySlider;

    fn slider_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> SliderStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let t = &m.typography;
        let base_class = match class {
            CapySlider::Labeled | CapySlider::Dialog | CapySlider::Preference | CapySlider::BrushSettings | CapySlider::Editor => DefaultSliderClass::Labeled,
            CapySlider::Compact => DefaultSliderClass::Compact,
            CapySlider::AxisVertical => DefaultSliderClass::AxisVertical,
            CapySlider::AxisHorizontal => DefaultSliderClass::AxisHorizontal,
        };
        let mut s = self.ctk_base().slider_style(base_class, tone, state);
        let neutral_fill = alpha_over(c.panel_opaque, c.text, 0.5);
        s.focus_ring = self.focus_ring(state);
        s.bg_fill = Color::TRANSPARENT;
        s.bg_border = Border::NONE;
        match class {
            CapySlider::Labeled | CapySlider::Dialog | CapySlider::Preference | CapySlider::BrushSettings | CapySlider::Editor | CapySlider::Compact => {
                if matches!(class, CapySlider::Compact) {
                    s.bg_fill = self.state_tint(c.control_fill, state, 0.08, 0.16);
                }
                s.track_height = 4.0;
                s.track_fill = self.state_tint(c.text_input_fill, state, 0.08, 0.16);
                s.track_filled = if state.contains(Interaction::DISABLED) {
                    neutral_fill.with_alpha(m.form.disabled_opacity)
                } else {
                    neutral_fill
                };
                match class {
                    CapySlider::Dialog => s.track_fill = c.panel_opaque,
                    CapySlider::Preference => s.track_fill = c.preference_trough,
                    CapySlider::BrushSettings | CapySlider::Editor => {
                        let fade = if class == CapySlider::Editor && state.contains(Interaction::DISABLED) { m.form.disabled_opacity } else { 1.0 };
                        s.track_fill = c.text.with_alpha(c.text.0[3] * BRUSH_SETTINGS_TROUGH_ALPHA * fade);
                        s.track_filled = c.text.with_alpha(c.text.0[3] * BRUSH_SETTINGS_HIGHLIGHT_ALPHA * fade);
                    }
                    _ => {}
                }
                s.track_border = self.high_contrast_border();
                s.thumb_diameter = 0.0;
                s.thumb_border = Border::NONE;
                s.label_text = t.body;
                s.readout_text = t.body;
            }
            CapySlider::AxisVertical | CapySlider::AxisHorizontal => {
                s.track_height = 4.0;
                s.track_fill = self.state_tint(c.text_input_fill, state, 0.08, 0.16);
                s.track_filled = if state.contains(Interaction::DISABLED) {
                    neutral_fill.with_alpha(0.35)
                } else {
                    neutral_fill
                };
                s.track_border = self.high_contrast_border();
                s.thumb_fill = c.thumb;
                s.thumb_border = self.std_border(c.border);
            }
        }
        s
    }
}

impl ToggleCatalog for CapyTheme {
    type Class = CapyToggle;

    fn toggle_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> ToggleStyle {
        let dimmed = class == CapyToggle::Editor && state.contains(Interaction::DISABLED);
        let state = if dimmed { state & Interaction::SELECTED } else { state };
        let mut s = self.ctk_base().toggle_style(DefaultClass, tone, state);
        let c = &self.palette;
        if state.contains(Interaction::SELECTED) {
            if state.contains(Interaction::DISABLED) {
                s.track_fill = c.accent.with_alpha(self.metrics.form.disabled_opacity);
            }
        } else if self.high_contrast {
            s.track_fill = c.text.with_alpha(c.text.0[3] * HIGH_CONTRAST_SWITCH_ALPHA);
        } else if state.contains(Interaction::HOVER) && !state.intersects(Interaction::PRESSED | Interaction::DISABLED) {
            let [rest, hover] = SWITCH_TRACK_ALPHA;
            s.track_fill = c.switch_track.with_alpha(c.switch_track.0[3] * hover / rest);
        } else {
            s.track_fill = self.state_tint(c.switch_track, state, 0.08, 0.16);
        }
        s.focus_ring = self.focus_ring(state);
        if class == CapyToggle::Row {
            let f = &self.metrics.form;
            s.knob_fill = Color::WHITE;
            s.knob_shadow = BoxShadow { color: Color::rgba(0.0, 0.0, 6.0 / 255.0, 0.2), offset: [0.0, 2.0], blur: 4.0, spread: 0.0 };
            [s.width, s.height] = f.switch_size;
            s.knob_diameter = f.switch_knob;
            return s;
        }
        if dimmed {
            for color in [&mut s.track_fill, &mut s.knob_fill, &mut s.knob_shadow.color] {
                color.0[3] *= self.metrics.form.disabled_opacity;
            }
        }
        s.knob_diameter = self.metrics.prop_toggle_knob_diameter;
        s.width = self.metrics.prop_toggle_width;
        s.height = self.metrics.prop_toggle_height;
        s
    }
}

impl CheckboxCatalog for CapyTheme {
    type Class = CapyCheckbox;

    fn checkbox_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> CheckboxStyle {
        let mut s = self.ctk_base().checkbox_style(DefaultClass, tone, state);
        let m = &self.metrics;
        s.box_size = 16.0;
        s.box_radius = squircle_radius(4.0);
        s.check_size = m.icon.md;
        if state.is_selected() {
            s.box_border = Border::NONE;
        } else {
            let base: f32 = match (self.high_contrast, state.is_pressed(), state.is_hovered()) {
                (true, true, _) | (true, _, true) => 0.60,
                (true, _, _) => 0.50,
                (_, true, _) => 0.25,
                (_, _, true) => 0.20,
                _ => 0.15,
            };
            let opacity = if class == CapyCheckbox::Strip {
                (base * (0.32 / 0.15)).min(1.0)
            } else {
                base
            };
            let ink = self.palette.text.with_alpha(opacity * if state.is_disabled() { 0.5 } else { 1. });
            s.box_fill = if state.is_pressed() { ink } else { Color::TRANSPARENT };
            s.box_border = if state.is_pressed() { Border::NONE } else { Border::new(ink, 2.) };
        }
        s.focus_ring = self.focus_ring(state);
        if matches!(class, CapyCheckbox::Compact | CapyCheckbox::Strip) {
            s.box_size = m.histogram_checkbox_size;
            s.check_size = m.icon.sm;
            s.label_text = m.typography.caption;
        }
        if matches!(class, CapyCheckbox::Dialog | CapyCheckbox::Radio) {
            [s.box_size, s.box_radius, s.check_size] = m.form.check_box;
        }
        if class == CapyCheckbox::Radio {
            s.box_radius = s.box_size * 0.5;
            s.radio_dot = Some(m.menu_radio_dot);
        }
        s
    }
}

impl SegmentedCatalog for CapyTheme {
    type Class = CapySegmented;

    fn segmented_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> SegmentedStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let mut s = self.ctk_base().segmented_style(DefaultClass, tone, state);
        s.icon_size = m.icon.md;
        s.container_fill = Color::TRANSPARENT;
        s.container_border = Border::NONE;
        s.pad = 0.0;
        s.gap = if class == CapySegmented::Flat { m.spacing.separator + 2.0 } else { 0.0 };
        s.item_radius = m.radius.control;
        s.focus_ring = self.focus_ring(state);
        if class == CapySegmented::Well {
            let selected = state.contains(Interaction::SELECTED);
            s.container_fill = c.text.with_alpha(c.text.0[3] * m.segmented.well_fill_opacity);
            s.container_radius = m.radius.surface;
            s.pad = m.segmented.well_pad;
            s.gap = 0.0;
            s.item_fill = if state.contains(Interaction::DISABLED) { Color::TRANSPARENT }
                else if selected && state.contains(Interaction::HOVER) && !state.contains(Interaction::PRESSED) { c.header_selection_hover }
                else if selected { self.state_tint(c.header_selection, state, 0.0, 0.08) }
                else { self.state_tint(Color::TRANSPARENT, state, 0.08, 0.16) };
            s.text_color = c.text;
            s.icon_color = c.text;
            s.text = m.typography.label;
            return s;
        }
        if state.contains(Interaction::DISABLED) {
            s.item_fill = c.native_control_fill.with_alpha(c.native_control_fill.0[3] * m.form.disabled_opacity);
            s.text_color = c.text.with_alpha(c.text.0[3] * m.form.disabled_opacity);
        } else if state.contains(Interaction::SELECTED) {
            let selected = if class == CapySegmented::Flat { c.native_control_fill } else { c.selection };
            s.item_fill = self.state_tint(selected, state, 0.08, 0.16);
            s.text_color = c.text;
        } else {
            s.item_fill = self.state_tint(Color::TRANSPARENT, state, 0.08, 0.16);
            s.text_color = c.text;
        }
        s.icon_color = s.text_color;
        s.text = m.typography.header;
        if state.contains(Interaction::SELECTED) {
            s.item_border = self.high_contrast_border();
        }
        s
    }
}

impl MenuButtonCatalog for CapyTheme {
    type Class = CapyMenuButton;

    fn menu_button_style(
        &self,
        class: Self::Class,
        tone: SurfaceTone,
        state: Interaction,
    ) -> MenuButtonStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let mut s = self.ctk_base().menu_button_style(DefaultClass, tone, state);
        let dis = state.contains(Interaction::DISABLED);
        let sel = state.contains(Interaction::SELECTED);
        s.fill = if dis {
            let base = if sel { c.selection } else { c.native_control_fill };
            base.with_alpha(base.0[3] * 0.5)
        } else if sel {
            self.state_tint(c.selection, state, 0.08, 0.16)
        } else if state.contains(Interaction::PRESSED) {
            c.control_active
        } else if state.contains(Interaction::HOVER) {
            c.control_hover
        } else {
            c.native_control_fill
        };
        s.border = self.high_contrast_border();
        s.focus_ring = self.focus_ring(state);
        s.radius = m.radius.control;
        s.metrics.pad_x = m.spacing.md;
        s.metrics.icon_pad_x = m.spacing.md;
        if dis {
            let fade = |color: Color| color.with_alpha(color.0[3] * m.form.disabled_opacity);
            (s.text_color, s.chevron_color) = (fade(s.text_color), fade(s.chevron_color));
        }
        match class {
            CapyMenuButton::Standard | CapyMenuButton::AlertChoice | CapyMenuButton::ChoiceMenu | CapyMenuButton::ChoiceField | CapyMenuButton::VerticalChoice => {
                if matches!(class, CapyMenuButton::VerticalChoice | CapyMenuButton::AlertChoice) {
                    let base = if class == CapyMenuButton::VerticalChoice { Color::TRANSPARENT } else { self.dialog_field_fill() };
                    s.fill = if dis { base.with_alpha(base.0[3] * m.field.disabled_opacity) } else { self.state_tint(base, state, 0.08, 0.16) };
                }
                s.text = m.typography.header;
                s.dropdown_icon = "layer-chevron-down-symbolic";
                s.chevron_color = s.text_color;
                s.metrics.chevron_size = if class == CapyMenuButton::VerticalChoice { 0. } else { m.icon.md };
                if class == CapyMenuButton::VerticalChoice {
                    (s.metrics.pad_x, s.metrics.icon_pad_x) = (crate::metrics::toolbar::VERTICAL_CHOICE_PAD, crate::metrics::toolbar::VERTICAL_CHOICE_PAD);
                }
                s.metrics.text_gap = m.spacing.sm;
                if matches!(class, CapyMenuButton::ChoiceField | CapyMenuButton::ChoiceMenu) { s.metrics = m.choice_field_metrics(); }
                if class == CapyMenuButton::Standard {
                    s.metrics = m.standard_menu_button_metrics();
                } else if class == CapyMenuButton::AlertChoice {
                    s.metrics = m.standard_menu_button_metrics();
                    s.metrics.pad_x = m.form.alert_entry_pad;
                    s.metrics.icon_pad_x = m.form.alert_entry_pad;
                }
            }
            CapyMenuButton::Secondary => {
                let button = self.button_style(CapyButton::Secondary, tone, state);
                (s.fill, s.text, s.text_color, s.radius) = (button.fill, button.text, button.text_color, PILL_RADIUS);
                (s.metrics.pad_x, s.metrics.icon_pad_x) = (button.pad_x, button.pad_x);
                s.dropdown_icon = "layer-chevron-down-symbolic";
                s.chevron_color = s.text_color;
                s.metrics.chevron_size = m.icon.chevron;
                s.metrics.text_gap = m.spacing.sm;
            }
            CapyMenuButton::Flat => {
                s.fill = self.flat_tint(state);
                s.border = Border::NONE;
                s.text = m.typography.body;
                s.dropdown_icon = "layer-chevron-down-symbolic";
                s.chevron_color = s.text_color;
                s.metrics.chevron_size = m.icon.md;
                s.metrics.text_gap = m.spacing.sm;
                s.metrics.pad_x = m.form.flat_menu_pad;
            }
            CapyMenuButton::Title => {
                s.fill = self.flat_tint(state);
                s.border = Border::NONE;
                s.text = m.drawer.title;
                s.dropdown_icon = "layer-chevron-down-symbolic";
                s.chevron_color = s.text_color;
                s.metrics.chevron_size = m.icon.chevron;
                s.metrics.text_gap = m.spacing.xs;
                s.metrics.pad_x = m.spacing.sm;
            }
            CapyMenuButton::PaletteSelector => {
                s.fill = self.flat_tint(state);
                s.border = Border::NONE;
                s.text = m.typography.body;
                s.metrics.chevron_size = m.icon.sm;
                s.chevron_color = s.text_color;
                s.dropdown_icon = "pan-up-symbolic";
                s.metrics.text_gap = m.spacing.sm;
            }
        }
        s
    }
}

impl TextInputCatalog for CapyTheme {
    type Class = CapyTextInput;

    fn text_input_style(&self, class: Self::Class, kind: TextFieldKind, _: SurfaceTone, state: Interaction) -> TextInputStyle {
        let (m, c, f) = (&self.metrics, &self.palette, &self.metrics.field);
        let disabled = state.contains(Interaction::DISABLED);
        let dim = |color: Color| if disabled { color.with_alpha(color.0[3] * f.disabled_opacity) } else { color };
        let dialog = matches!(class, CapyTextInput::Page | CapyTextInput::Alert | CapyTextInput::Picker) || kind == TextFieldKind::Search;
        let fill = match class {
            CapyTextInput::Field | CapyTextInput::CommandBar => c.text_input_fill,
            CapyTextInput::Page => self.page_control_fill(),
            CapyTextInput::Alert => self.dialog_field_fill(),
            CapyTextInput::Picker => self.picker_field_fill(),
            CapyTextInput::Spin => Color::TRANSPARENT,
        };
        let ink = if matches!(class, CapyTextInput::Field | CapyTextInput::CommandBar | CapyTextInput::Alert | CapyTextInput::Picker) { c.text } else { c.view_foreground };
        let [red, green, blue] = f.error_color.map(|channel| channel as f32 / 255.0);
        TextInputStyle {
            fill: dim(fill),
            border: self.high_contrast_border(),
            error_border: Border::new(Color::rgba(red, green, blue, 1.0), f.error_width),
            radius: if class == CapyTextInput::CommandBar {
                m.drawer.row_radius
            } else if dialog && !matches!(class, CapyTextInput::Alert | CapyTextInput::Picker) {
                squircle_radius(f.dialog_radius)
            } else {
                m.radius.control
            },
            icon: (kind == TextFieldKind::Search).then_some(("system-search-symbolic", f.icon_size)),
            clear: (kind == TextFieldKind::Search).then_some(("edit-clear-symbolic", f.icon_size)),
            text_color: dim(ink),
            placeholder_color: dim(ink.with_alpha(ink.0[3] * m.form.dim_opacity)),
            selection_fill: c.accent.with_alpha(f.selection_opacity),
            preedit_color: c.accent,
            caret_color: ink,
            caret_width: f.caret_width,
            text: m.typography.body,
            pad_x: match class {
                CapyTextInput::Field => PANEL_CONTROL_METRICS.field_padding,
                CapyTextInput::Spin => m.form.spin_pad,
                CapyTextInput::Page => m.form.entry_pad,
                CapyTextInput::Alert | CapyTextInput::Picker => m.form.alert_entry_pad,
                CapyTextInput::CommandBar => PANEL_CONTROL_METRICS.field_padding.max((m.drawer.set_row_height - f.icon_size) * 0.5),
            },
            height: if class == CapyTextInput::CommandBar { m.drawer.set_row_height } else if dialog { f.dialog_height } else { m.control_height },
            focus_ring: (class != CapyTextInput::Spin).then(|| self.field_focus_ring(state)).flatten(),
            transition: Some(m.motion.control_state()),
        }
    }
}

impl TabBarCatalog for CapyTheme {
    type Class = CapyTabBar;

    fn tab_bar_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> TabBarStyle {
        let base_class = match class {
            CapyTabBar::Dock => DefaultTabBarClass::Dock,
            CapyTabBar::Equal => DefaultTabBarClass::Equal,
            CapyTabBar::Document => DefaultTabBarClass::Document,
        };
        let mut s = self.ctk_base().tab_bar_style(base_class, tone, state);
        let (m, c) = (&self.metrics, &self.palette);
        let sel = state.contains(Interaction::SELECTED);
        s.pad_x = m.tab_padding_x;
        s.icon_gap = m.tab_icon_gap;
        s.grip_dot_color = c.secondary_text.with_alpha(m.grip_dot_alpha);
        s.grip_dot_radius = m.grip_dot_radius;
        s.grip_dot_spacing = m.grip_dot_spacing;
        s.grip_min_width = m.tab_grip_width.max(24.0);
        s.min_tab_width = m.tab_min_width;
        s.min_text_width = m.tab_min_text_width;
        s.focus_ring = self.focus_ring(state);
        match class {
            CapyTabBar::Dock => {
                s.tab_fill = if sel {
                    c.surface
                } else if state.contains(Interaction::HOVER) && !state.contains(Interaction::DISABLED) {
                    c.text.with_alpha(0.08)
                } else {
                    Color::TRANSPARENT
                };
                if let Some(glass) = c.header_glass {
                    s.strip_contrast = Some(ContrastFill { rule: glass.strip, fallback: glass.strip_fallback });
                    s.tab_contrast = Some(ContrastFill { rule: glass.tab_hover, fallback: glass.hover_fallback });
                    s.selected_contrast = Some(ContrastFill { rule: glass.panel, fallback: glass.panel_fallback });
                }
                s.text_color = c.text;
                s.icon_color = c.text;
                s.text = m.typography.header;
            }
            CapyTabBar::Document => {
                let (hov_a, pre_a) = if sel { (0.03, 0.09) } else { (0.07, 0.16) };
                s.selected_contrast = c.header_glass.filter(|_| sel && tone == SurfaceTone::Glass)
                    .map(|glass| ContrastFill { rule: glass.panel, fallback: glass.panel_fallback });
                let base = if !sel || s.selected_contrast.is_some() {
                    Color::TRANSPARENT
                } else if tone == SurfaceTone::Opaque {
                    c.panel_opaque
                } else {
                    c.document_tab_glass
                };
                s.tab_fill = self.state_tint(base, state, hov_a, pre_a);
                s.transition = Some(m.motion.tab_state());
                if sel {
                    s.tab_border = self.high_contrast_border();
                }
                s.text_color = c.text;
                s.text = if sel { TypeStyle { weight: 600.0, ..m.typography.body } } else { m.typography.body };
            }
            CapyTabBar::Equal => {
                s.tab_fill = if sel {
                    c.selection
                } else {
                    self.state_tint(Color::TRANSPARENT, state, 0.08, 0.16)
                };
                s.text = if sel { m.typography.header } else { m.typography.body };
            }
        }
        s
    }
}

impl ScrollbarCatalog for CapyTheme {
    type Class = CapyClass;

    fn scrollbar_style(&self, _: Self::Class, tone: SurfaceTone, state: Interaction) -> ScrollbarStyle {
        self.ctk_base().scrollbar_style(DefaultClass, tone, state)
    }
    fn panel_scrollbar_style(&self, _: Self::Class, _: SurfaceTone, state: Interaction) -> ScrollbarStyle {
        let expanded = state.is_hovered() || state.is_pressed();
        let ink = |alpha: f32| self.palette.text.with_alpha(self.palette.text.0[3] * alpha);
        let [rest, hover, press] = SCROLLBAR_THUMB_ALPHA;
        let margin = self.metrics.spacing.panel_inset;
        let thickness = if expanded { margin - 2. } else { 3. };
        ScrollbarStyle { end_inset: 9., edge_inset: (margin - thickness) * 0.5, min_length: 40.,
            thickness, transition: Some(SCROLLBAR_SLIDER), fade: Some(SCROLLBAR_FADE),
            thumb_fill: ink(if state.is_pressed() { press } else if state.is_hovered() { hover } else { rest }),
            track_fill: if expanded { ink(SCROLLBAR_TRACK_HOVER_ALPHA) } else { Color::TRANSPARENT } }
    }

}

impl SeparatorCatalog for CapyTheme {
    type Class = CapySeparator;

    fn separator_style(&self, _: Self::Class, _: SurfaceTone) -> SeparatorStyle {
        SeparatorStyle { color: self.palette.border, thickness: self.metrics.spacing.separator, radius: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CapyMenu { #[default] Context, Visibility, Button, ChoiceList, Dropdown, Value, Phone }

impl CapyMenuButton {
    pub fn popup(self) -> CapyMenu {
        match self {
            Self::ChoiceField | Self::VerticalChoice => CapyMenu::ChoiceList,
            Self::ChoiceMenu | Self::Standard | Self::AlertChoice | Self::PaletteSelector | Self::Flat | Self::Secondary | Self::Title => CapyMenu::Dropdown,
        }
    }
}

fn apply_menu_layout(m: &CapyMetrics, class: CapyMenu, s: &mut MenuStyle) {
    let phone = class == CapyMenu::Phone;
    let pad = if phone { layer_ui::PhoneLayout::drawer_scale().padding() } else { 7.0 };
    s.anchor_align = ctk::PlacementAlign::Center;
    (s.anchor_gap, s.submenu_gap) = (MENU_ANCHOR_GAP, MENU_ANCHOR_GAP);
    (s.min_width, s.max_width) = (122.0, 360.0);
    s.label_list = class == CapyMenu::ChoiceList;
    s.row_height = if s.label_list { m.typography.body.line_height + 18. } else { 32. };
    (s.pad_x, s.pad_y) = (pad, pad);
    s.separator_height = 13.0;
    s.item_radius = squircle_radius(9.0);
    s.item_pad_x = 12.0;
    s.arrow_outset = if phone { 2.0 } else { 0.0 };
    if phone { s.gutter_gap = m.form.phone_gutter_gap; }
    s.shortcut_gap = 12.0;
    (s.text, s.shortcut_text) = (m.typography.body, m.typography.body);
    s.icon_size = m.icon.md;
    (s.radio_diameter, s.radio_ring_diameter) = (m.menu_radio_dot, m.menu_radio_ring);
    s.radio_as_check = !s.label_list;
    s.item_focus_ring = false;
    s.check_row = None;
}

impl MenuCatalog for CapyTheme {
    type Class = CapyMenu;

    fn menu_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> MenuStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let mut s = self.ctk_base().menu_style(DefaultClass, tone, state);
        s.surface = GlassSurfaceStyle { radius: squircle_radius(15.0), ..self.surface_style(CapySurface::Sheet, tone) };
        s.surface_glass = Some(GlassMode::ElevatedBlur);
        s.background_clip = ctk_scene::BackgroundClip::PaddingBox;
        apply_menu_layout(m, class, &mut s);
        let foreground = c.view_foreground;
        let opacity = if state.contains(Interaction::DISABLED) { 0.5 } else { 1. };
        s.text_color = foreground.with_alpha(foreground.0[3] * opacity);
        s.check_color = s.text_color;
        s.icon_color = s.text_color;
        s.shortcut_color = foreground.with_alpha(foreground.0[3] * m.form.dim_opacity * opacity);
        s.separator_color = c.border;
        s.radio_ring = Border::new(foreground.with_alpha(s.text_color.0[3] * if self.high_contrast { 0.80 } else { 0.30 }), m.border.standard);
        s.submenu_color = foreground.with_alpha(s.text_color.0[3] * 0.30);
        let mix = if state.is_disabled() { 0. } else if state.is_pressed() { 0.19 } else if state.is_hovered() { 0.10 } else { 0. };
        s.item_fill = foreground.with_alpha(foreground.0[3] * mix);
        s.chosen_fill = self.state_tint(c.selection, state, 0.08, 0.16);
        if class == CapyMenu::Phone {
            return s;
        }
        s.check_row = matches!(class, CapyMenu::Context | CapyMenu::Visibility | CapyMenu::Value).then(|| {
            let mut check = self.checkbox_style(CapyCheckbox::Dialog, tone, state);
            check.gap = m.form.check_gap;
            check.label_text = m.typography.body;
            check.label_color = s.text_color;
            let hover = c.text.with_alpha(c.text.0[3] * m.menu_check_row.hover_alpha);
            ctk::MenuCheckRow {
                height: m.menu_check_row.height, pad_x: m.menu_check_row.pad_x, radius: m.radius.control,
                fill: if state.is_hovered() && !state.is_disabled() { hover } else { Color::TRANSPARENT }, check,
                label_indent: if class == CapyMenu::Visibility { m.menu_check_row.label_indent } else { 0.0 },
            }
        });
        s
    }
}

impl TooltipCatalog for CapyTheme {
    type Class = CapyClass;

    fn tooltip_style(&self, _: Self::Class, tone: SurfaceTone) -> TooltipStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let mut s = self.ctk_base().tooltip_style(DefaultClass, tone);
        s.surface_fill = c.tooltip_bg;
        s.surface_border = Border::new(c.tooltip_fg.with_alpha(0.10), m.border.standard);
        s.text_color = c.tooltip_fg;
        s.key_color = c.tooltip_fg.with_alpha(c.tooltip_fg.0[3] * 0.75);
        s.text = m.typography.body;
        s.figure = TypeStyle { weight: 500.0, ..m.typography.body };
        s.radius = 9.0;
        s.pad_x = 10.0 + s.surface_border.width;
        s.pad_y = 6.0 + s.surface_border.width;
        s.max_width = 320.0;
        s
    }
}

impl DialogCatalog for CapyTheme {
    type Class = CapyDialog;

    fn dialog_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> DialogStyle {
        use DefaultDialogClass::{Modal, Search};
        let dc = if class == CapyDialog::Search { Search } else { Modal };
        let mut s = self.ctk_base().dialog_style(dc, tone, state);
        let dialog_radius = layer_ui::DrawerScale::dialog().corner_radius();
        if matches!(class, CapyDialog::Search | CapyDialog::Floating | CapyDialog::FloatingSheet) {
            (s.surface_fill, s.glass) = (self.palette.surface, Some(GlassMode::ElevatedBlur));
            s.surface_border = self.std_border(self.palette.popover_border);
            if matches!(class, CapyDialog::Floating | CapyDialog::Search) {
                s.radius = if self.metrics.drawer.tile_scale.is_some() { self.metrics.radius.surface } else { dialog_radius };
                if self.metrics.drawer.tile_scale.is_some() {
                    s.response_height = self.metrics.form.field_height;
                }
            }
            if class == CapyDialog::FloatingSheet {
                s.radius = if self.metrics.drawer.tile_scale.is_some() {
                    self.metrics.radius.surface
                } else {
                    self.metrics.form.phone_panel_radius
                };
            }
            if class == CapyDialog::Search {
                s.row_fill = self.state_tint(Color::TRANSPARENT, state, 0.08, 0.16);
                s.row_selected_fill = self.state_tint(s.row_selected_fill, state, 0.08, 0.16);
                if self.metrics.drawer.tile_scale.is_some() {
                    (s.row_radius, s.row_selected_border, s.row_text) = (self.metrics.drawer.row_radius, Border::NONE, self.metrics.typography.body);
                }
                let close = self.button_style(CapyButton::Header, tone, state);
                (s.close_fill, s.close_border, s.close_icon_color) = (close.fill, close.border, close.icon_color);
                let [offset, blur, alpha] = COMMAND_BAR_SHADOW;
                s.shadows = [BoxShadow { color: self.palette.shadow.with_alpha(alpha), offset: [0.0, offset], blur, spread: 0.0 }; 3];
            }
            return s;
        }
        if class == CapyDialog::Strip {
            let [offset, blur, alpha] = COLOR_STRIP_SHADOW;
            s.surface_fill = self.palette.settings;
            s.radius = self.metrics.radius.surface;
            s.shadows = [BoxShadow { color: Color::rgba(0.0, 0.0, 0.0, alpha), offset: [0.0, offset], blur, spread: 0.0 }, BoxShadow::NONE, BoxShadow::NONE];
            s.body = TypeStyle { weight: 400.0, ..self.metrics.typography.body };
            s.heading = TypeStyle { weight: 500.0, ..self.metrics.typography.body };
            s.body_color = self.palette.view_foreground;
            s.heading_color = self.palette.view_foreground;
            return s;
        }
        let shade = |alpha: f32| Color::rgba(0.0, 0.0, 6.0 / 255.0, alpha);
        s.surface_fill = self.palette.settings;
        s.surface_border = self.high_contrast_border();
        let alert = matches!(class, CapyDialog::Alert | CapyDialog::Sheet);
        s.radius = dialog_radius;
        if alert {
            s.response_height = self.metrics.form.response_height;
            let t = &self.metrics.typography;
            s.heading = t.header;
            s.body = TypeStyle { line_height: t.body.size * BODY_LINE_SCALE, ..t.body };
            s.heading_color = self.palette.view_foreground;
            s.body_color = self.palette.view_foreground;
        }
        s.shadows = [
            BoxShadow { color: shade(0.03), offset: [0.0; 2], blur: 14.0, spread: 2.0 },
            BoxShadow { color: shade(0.10), offset: [0.0; 2], blur: 5.0, spread: 2.0 },
            BoxShadow { color: Color::rgba(0.0, 0.0, 0.0, 0.05), offset: [0.0; 2], blur: 0.0, spread: 1.0 },
        ];
        s.page_shadow = BoxShadow { color: shade(if self.palette.dark { 0.28 } else { 0.14 }), offset: [0.0; 2], blur: 16.0, spread: 0.0 };
        s.highlight = self.palette.dialog_highlight;
        if matches!(class, CapyDialog::Modal | CapyDialog::Manager) {
            s.heading = self.metrics.typography.title;
            s.heading_color = self.palette.text;
        }
        if class == CapyDialog::Sheet { s.scrim = Color::TRANSPARENT; }
        if class == CapyDialog::Manager { s.scrim = MANAGER_SCRIM; }
        s
    }
}

impl ReorderCatalog for CapyTheme {
    fn reorder_style(&self, tone: SurfaceTone) -> ReorderStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let elevated = self.surface_style(CapySurface::PanelElevated, tone);
        ReorderStyle {
            ghost_fill: c.popup_surface.with_alpha(1.0), ghost_shadow: PICKUP_SHADOW, ghost_border: 2.0, corner_fit: 1.0,
            shape: ShapeKind::Squircle,
            accent: c.pickup_accent, remove: c.pickup_removal,
            indicator: c.drop_hint_border, indicator_fill: c.drop_hint_body,
            indicator_border: m.drop_hint_border, indicator_radius: m.drop_hint_radius,
            copy_badge_size: 18.0, copy_badge_icon_size: 12.0, copy_badge_border: 1.5,
            copy_badge_offset: [14.0, -14.0], copy_badge_fill: c.accent, copy_badge_fg: c.accent_fg,
            copy_badge_icon: "layer-plus-symbolic",
            bin_fill: elevated.tint, bin_border: elevated.border, bin_shadow: elevated.shadow, bin_icon_color: c.text,
            bin_hover_fill: c.destructive, bin_hover_border: Border::new(c.destructive, 1.0), bin_hover_icon_color: c.accent_fg,
            bin_icon: "user-trash-symbolic", bin_icon_size: 20.0,
        }
    }
}

impl ToastCatalog for CapyTheme {
    type Class = CapyToast;

    fn toast_style(&self, class: Self::Class, tone: SurfaceTone) -> ToastStyle {
        use DefaultToastClass::{Error, Info};
        let tc = if class == CapyToast::Error { Error } else { Info };
        let mut s = self.ctk_base().toast_style(tc, tone);
        if class == CapyToast::Info {
            s.fill = self.palette.popup_surface;
            s.border = self.std_border(self.palette.popover_border);
        }
        s
    }
}

impl WindowControlsCatalog for CapyTheme {
    type Class = CapyWindowControl;

    fn window_controls_style(
        &self,
        class: Self::Class,
        button: ctk::WindowControlButton,
        shape: ctk::WindowControlShape,
        tone: SurfaceTone,
        state: Interaction,
    ) -> WindowControlsStyle {
        match shape {
            ctk::WindowControlShape::Caption => return self.caption_button_style(button, state),
            ctk::WindowControlShape::Breeze => return self.breeze_button_style(button, state),
            ctk::WindowControlShape::Disc => {}
        }
        let (m, c) = (&self.metrics, &self.palette);
        let dis = state.contains(Interaction::DISABLED);
        let on_glass = tone == SurfaceTone::Glass && c.header_glass.is_some() && matches!(class, CapyWindowControl::Standard | CapyWindowControl::Close);
        let disc = match class {
            CapyWindowControl::PhoneClose => ctk::Lerp::lerp(c.surface_subtle, c.text, 0.1),
            CapyWindowControl::Flat => Color::TRANSPARENT,
            CapyWindowControl::Standard | CapyWindowControl::Close if on_glass => Color::TRANSPARENT,
            CapyWindowControl::Standard | CapyWindowControl::Close => c.surface_subtle,
        };
        let disc_fill = if dis || on_glass {
            Color::TRANSPARENT
        } else {
            self.state_tint(disc, state, 0.10, 0.16)
        };

        WindowControlsStyle {
            disc_fill,
            disc_border: if on_glass { Border::NONE } else { self.high_contrast_border() },
            focus_ring: self.focus_ring(state),
            icon_color: if dis { c.secondary_text.with_alpha(0.4) } else { c.text },
            icon_size: m.icon.md,
            disc_padding: m.window_control_disc_padding,
            minimize_icon: m.icons.name(IconRole::WindowMinimize),
            maximize_icon: m.icons.name(IconRole::WindowMaximize),
            restore_icon: m.icons.name(IconRole::WindowRestore),
            close_icon: m.icons.name(IconRole::WindowClose),
            transition: Some(m.motion.control_state()),
        }
    }
}

impl CapyTheme {
    fn breeze_button_style(&self, button: ctk::WindowControlButton, state: Interaction) -> WindowControlsStyle {
        let c = &self.palette;
        let (dis, pressed, hovered) = (state.is_disabled(), state.is_pressed(), state.is_hovered());
        let close = button == ctk::WindowControlButton::Close;
        let backing = self.surface_style(CapySurface::HeaderBar, SurfaceTone::Opaque).tint.with_alpha(1.0);
        let disc_fill = match (dis, close, pressed, hovered) {
            (true, ..) | (false, _, false, false) => Color::TRANSPARENT,
            (false, true, true, _) => BREEZE_CLOSE_PRESSED,
            (false, true, false, true) => BREEZE_CLOSE_HOVER,
            (false, false, true, _) => ctk::Lerp::lerp(backing, c.text, 0.3),
            (false, false, false, true) => c.text,
        };
        WindowControlsStyle {
            disc_fill,
            disc_border: self.high_contrast_border(),
            focus_ring: self.focus_ring(state),
            icon_color: if dis { c.text.with_alpha(CAPTION_GLYPH_INACTIVE) } else if pressed || hovered { backing } else { c.text },
            icon_size: BREEZE_BUTTON_DISC,
            disc_padding: 0.0,
            minimize_icon: "window-breeze-minimize",
            maximize_icon: "window-breeze-maximize",
            restore_icon: "window-breeze-restore",
            close_icon: "window-breeze-close",
            transition: None,
        }
    }

    fn caption_button_style(&self, button: ctk::WindowControlButton, state: Interaction) -> WindowControlsStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let (dis, pressed, hovered) = (state.is_disabled(), state.is_pressed(), state.is_hovered());
        let close = button == ctk::WindowControlButton::Close;
        let [hover, press] = if c.dark { CAPTION_TINT_DARK } else { CAPTION_TINT_LIGHT };
        let disc_fill = match (dis, close, pressed, hovered) {
            (true, ..) | (false, _, false, false) => Color::TRANSPARENT,
            (false, true, true, _) => CAPTION_CLOSE_FILL.with_alpha(CAPTION_CLOSE_PRESSED_ALPHA),
            (false, true, false, true) => CAPTION_CLOSE_FILL,
            (false, false, true, _) => c.text.with_alpha(press),
            (false, false, false, true) => c.text.with_alpha(hover),
        };
        let inactive = self.backdrop == Backdrop::DimWindowControls && !pressed && !hovered;
        let icon_color = match (dis || inactive, close && (pressed || hovered)) {
            (true, _) => c.text.with_alpha(CAPTION_GLYPH_INACTIVE),
            (false, true) => Color::WHITE.with_alpha(if pressed { CAPTION_CLOSE_PRESSED_GLYPH } else { 1.0 }),
            (false, false) if pressed => c.text.with_alpha(if c.dark { CAPTION_GLYPH_PRESSED_DARK } else { CAPTION_GLYPH_PRESSED_LIGHT }),
            (false, false) => c.text,
        };
        WindowControlsStyle {
            disc_fill,
            disc_border: self.high_contrast_border(),
            focus_ring: self.focus_ring(state),
            icon_color,
            icon_size: m.icon.md,
            disc_padding: 0.0,
            minimize_icon: "window-caption-minimize",
            maximize_icon: "window-caption-maximize",
            restore_icon: "window-caption-restore",
            close_icon: "window-caption-close",
            transition: Some(m.motion.control_state()),
        }
    }
}

impl SurfaceCatalog for CapyTheme {
    type Class = CapySurface;

    fn surface_style(&self, class: Self::Class, _: SurfaceTone) -> GlassSurfaceStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let hc_border = self.high_contrast_border();
        let glass = c.header_glass;
        let panel = glass.map(|glass| ContrastFill { rule: glass.panel, fallback: glass.panel_fallback });
        let mut s = GlassSurfaceStyle {
            tint: c.surface,
            border: hc_border,
            shadow: self.shadow(false),
            radius: m.radius.surface,
            contrast: None,
        };
        match class {
            CapySurface::Panel | CapySurface::CollapsedColumn => s.contrast = panel,
            CapySurface::PanelElevated => s.shadow = self.shadow(true),
            CapySurface::Overlay | CapySurface::Sheet | CapySurface::LayersBubbleFace => {}
            CapySurface::HeaderBar => {
                s.tint = c.surface_subtle;
                s.shadow = NO_SHADOW;
                s.contrast = glass.map(|glass| ContrastFill { rule: glass.pill, fallback: c.surround });
            }
            CapySurface::HeaderDocumentTab => {
                s.tint = c.document_tab_glass;
                s.shadow = NO_SHADOW;
            }
            CapySurface::HeaderWorkspaces | CapySurface::MenuWorkspaces | CapySurface::BubbleFace | CapySurface::BubbleFaceSelected
            | CapySurface::BubbleHalo | CapySurface::BubbleReadout => {
                s.tint = c.switcher_glass;
                s.shadow = NO_SHADOW;
                s.contrast = glass.filter(|_| class != CapySurface::MenuWorkspaces)
                    .map(|glass| ContrastFill { rule: glass.switcher, fallback: glass.switcher_fallback });
                if class == CapySurface::BubbleFaceSelected {
                    s.border = if self.high_contrast { Border::new(c.accent, m.border.thumb) } else { Border::NONE };
                }
            }
            CapySurface::Bridge => {
                s.shadow = NO_SHADOW;
                s.radius = 0.0;
            }
        }
        s
    }
}
