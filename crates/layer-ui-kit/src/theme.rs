use std::time::Duration;

use ctk::style::defaults::{
    DefaultActionBarClass, DefaultClass, DefaultDialogClass, DefaultSliderClass,
    DefaultTabBarClass, DefaultTheme, DefaultToastClass,
};
use ctk::{
    ActionBarCatalog, ActionBarStyle, AnimProp, Border, BorderTokens, ButtonCatalog, ButtonStyle,
    CheckboxCatalog, CheckboxStyle, ColorTokens, Curve, DialogCatalog, DialogStyle,
    ElevationTokens, FocusRing, GlassSurfaceStyle, IconNames, IconRole, IconTokens, Interaction,
    MenuButtonCatalog, MenuButtonStyle, MenuCatalog, MenuStyle, MotionTokens, RadiusTokens,
    ScrollbarCatalog, ScrollbarStyle, SegmentedCatalog, SegmentedStyle, SeparatorCatalog,
    SeparatorStyle, Shadow, SliderCatalog, SliderStyle, SpacingTokens, SurfaceCatalog, SurfaceTone,
    TabBarCatalog, TabBarStyle, TextInputCatalog, TextInputStyle, ToastCatalog, ToastStyle,
    ToggleCatalog, ToggleStyle, Tokens, TooltipCatalog, TooltipStyle, Transition, TypeStyle,
    TypographyTokens, WindowControlsCatalog, WindowControlsStyle, hash_key,
};
use ctk_scene::{Color, Rect, ShapeKind};
use layer_core::color::{RgbSpace, oklab};
use layer_ui::{
    Bounds, PANEL_CONTENT_INSET, PANEL_CONTROL_METRICS, PANEL_EXPANSION_MS, Platform,
    SURFACE_RADIUS, Settings, TAB_BAR_HEIGHT, TILE_GAP, TILE_SIZE, Theme, ThemePalette,
};

pub const DRAWER_ANIM_DURATION_NS: u64 = (PANEL_EXPANSION_MS as u64) * 1_000_000;
pub const BUBBLE_SPRING: Curve = Curve::Spring { stiffness: 420.0, damping: 41.0, mass: 1.0 };
const HOVER_TR: Transition =
    Transition::new(AnimProp::Opacity, Curve::Smoothstep, Duration::from_millis(120));

pub const CAPY_ICONS: IconNames = IconNames {
    check: "object-select-symbolic",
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

pub fn platform_tag(platform: Platform) -> &'static str {
    match platform {
        Platform::Gtk => "gtk",
        Platform::Web => "web",
        Platform::Windows => "windows",
        Platform::Mac => "mac",
        Platform::Ios => "ios",
        Platform::Android => "android",
    }
}

pub fn metric_style_tag(platform: Platform, scale: f32, dark: bool) -> String {
    format!("gpu:{}:{}:{dark}", platform_tag(platform), scale.round() as i32)
}

pub fn color_from_hex(hex: layer_color::HexColor, alpha: f32) -> Color {
    Color::from_rgb_u8(hex.0, alpha)
}

pub const fn color_from_glass(glass: layer_color::GlassColor) -> Color {
    Color(glass.0)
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
    Color([mix(src.0[0], dst.0[0]), mix(src.0[1], dst.0[1]), mix(src.0[2], dst.0[2]), out_a])
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapyPalette {
    pub dark: bool,
    pub surface: Color,
    pub surface_strip: Color,
    pub surface_subtle: Color,
    pub source_glass: Color,
    pub switcher_glass: Color,
    pub document_tab_glass: Color,
    pub selection: Color,
    pub text: Color,
    pub secondary_text: Color,
    pub accent: Color,
    pub accent_fg: Color,
    pub scrim: Color,
    pub destructive: Color,
    pub destructive_fill: Color,
    pub error: Color,
    pub control_fill: Color,
    pub control_hover: Color,
    pub border: Color,
    pub divider: Color,
    pub shadow: Color,
    pub expanded_shadow: Color,
    pub drop_hint_body: Color,
    pub drop_hint_border: Color,
    pub popup_surface: Color,
    pub text_input_fill: Color,
    pub layer_thumb_backdrop: Color,
    pub layer_mask_backdrop: Color,
    pub paper_tile_fill: Color,
    pub proof_secondary_arc: Color,
    pub swipe_destructive_fill: Color,
    pub marker_outer_ring: Color,
    pub marker_inner_ring: Color,
    pub default_swatch_fallback: Color,
}

impl CapyPalette {
    pub fn from_palette(palette: &ThemePalette, dark: bool) -> Self {
        let accent = color_from_hex(palette.accent, 1.0);
        let dlin = oklab::from_lab(palette.dialogs.destructive_oklab);
        let [r, g, b] = [0, 1, 2].map(|i| RgbSpace::Srgb.encode(dlin[i].clamp(0.0, 1.0)) as f32);
        let destructive = Color::rgba(r, g, b, 1.0);
        let (ink, m) = (if dark { 1.0 } else { 0.0 }, PANEL_CONTROL_METRICS);
        let (popup_surface, text_input_fill) = if dark {
            (Color([0.14, 0.15, 0.17, 0.96]), Color([0.09, 0.10, 0.12, 0.96]))
        } else {
            (Color([0.97, 0.97, 0.98, 0.97]), Color([1.0, 1.0, 1.0, 0.98]))
        };
        Self {
            dark,
            surface: color_from_glass(palette.glass.panel),
            surface_strip: color_from_glass(palette.glass.strip),
            surface_subtle: color_from_glass(palette.glass.chip),
            source_glass: color_from_glass(palette.glass.source),
            switcher_glass: color_from_glass(palette.glass.switcher),
            document_tab_glass: color_from_glass(palette.glass.document_tab),
            selection: color_from_glass(palette.glass.selection),
            text: color_from_hex(palette.text, 1.0),
            secondary_text: color_from_hex(palette.settings_secondary, 1.0),
            accent,
            accent_fg: color_from_hex(palette.accent_foreground, 1.0),
            scrim: color_from_glass(palette.dialogs.scrim),
            destructive,
            destructive_fill: destructive.with_alpha(0.15),
            error: color_from_hex(palette.error, 1.0),
            control_fill: color_from_glass(palette.control_fill),
            control_hover: color_from_glass(palette.controls.hover),
            border: Color::rgba(ink, ink, ink, 0.10),
            divider: Color::rgba(ink, ink, ink, 0.14),
            shadow: Color::rgba(0.0, 0.0, 0.0, m.panel_shadow_opacity),
            expanded_shadow: Color::rgba(0.0, 0.0, 0.0, m.expanded_shadow_opacity),
            drop_hint_body: accent.with_alpha(m.drop_hint_body_alpha),
            drop_hint_border: accent.with_alpha(m.drop_hint_alpha),
            popup_surface,
            text_input_fill,
            layer_thumb_backdrop: Color([0.82, 0.84, 0.88, 0.22]),
            layer_mask_backdrop: Color([0.92, 0.92, 0.92, 0.35]),
            paper_tile_fill: Color([0.88, 0.87, 0.84, 0.42]),
            proof_secondary_arc: Color([0.92, 0.58, 0.22, 0.95]),
            swipe_destructive_fill: Color([0.82, 0.22, 0.22, 0.92]),
            marker_outer_ring: Color([0.0, 0.0, 0.0, 0.5]),
            marker_inner_ring: Color([1.0, 1.0, 1.0, 1.0]),
            default_swatch_fallback: Color([0.5, 0.5, 0.5, 1.0]),
        }
    }

    pub const fn from_ctk_default(theme: &DefaultTheme) -> Self {
        let (c, m) = (theme.tokens.color, PANEL_CONTROL_METRICS);
        Self {
            dark: c.dark,
            surface: c.surface,
            surface_strip: c.surface_strip,
            surface_subtle: c.surface_subtle,
            source_glass: c.surface,
            switcher_glass: c.surface_subtle,
            document_tab_glass: c.surface_strip,
            selection: c.selection,
            text: c.text,
            secondary_text: c.secondary_text,
            accent: c.accent,
            accent_fg: c.accent_fg,
            scrim: c.scrim,
            destructive: c.destructive,
            destructive_fill: c.destructive_fill,
            error: c.error,
            control_fill: c.control_fill,
            control_hover: c.control_hover,
            border: c.border,
            divider: c.divider,
            shadow: c.shadow,
            expanded_shadow: c.expanded_shadow,
            drop_hint_body: c.accent.with_alpha(m.drop_hint_body_alpha),
            drop_hint_border: c.accent.with_alpha(m.drop_hint_alpha),
            popup_surface: c.surface,
            text_input_fill: c.surface_strip,
            layer_thumb_backdrop: c.surface_subtle.with_alpha(0.22),
            layer_mask_backdrop: c.surface_subtle.with_alpha(0.35),
            paper_tile_fill: c.surface_subtle.with_alpha(0.42),
            proof_secondary_arc: c.destructive.with_alpha(0.95),
            swipe_destructive_fill: c.destructive.with_alpha(0.92),
            marker_outer_ring: c.shadow.with_alpha(0.5),
            marker_inner_ring: c.accent_fg,
            default_swatch_fallback: c.secondary_text,
        }
    }

    const fn to_color_tokens(self) -> ColorTokens {
        ColorTokens {
            dark: self.dark,
            surface: self.surface, surface_strip: self.surface_strip, surface_subtle: self.surface_subtle,
            selection: self.selection, text: self.text, secondary_text: self.secondary_text,
            accent: self.accent, accent_fg: self.accent_fg, scrim: self.scrim,
            destructive: self.destructive, destructive_fill: self.destructive_fill, error: self.error,
            control_fill: self.control_fill, control_hover: self.control_hover,
            border: self.border, divider: self.divider,
            shadow: self.shadow, expanded_shadow: self.expanded_shadow,
        }
    }

    pub fn fingerprint(&self) -> u64 {
        let colors = [
            self.surface, self.surface_strip, self.source_glass, self.surface_subtle,
            self.switcher_glass, self.selection, self.document_tab_glass, self.text,
            self.secondary_text, self.accent, self.accent_fg, self.scrim, self.destructive,
            self.destructive_fill, self.error, self.control_fill, self.control_hover,
            self.border, self.divider, self.shadow, self.expanded_shadow, self.drop_hint_body,
            self.drop_hint_border, self.popup_surface, self.text_input_fill,
            self.layer_thumb_backdrop, self.layer_mask_backdrop, self.paper_tile_fill,
            self.proof_secondary_arc, self.swipe_destructive_fill,
        ];
        hash_key((self.dark, colors.map(|c| c.0.map(f32::to_bits))))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapyMetrics {
    pub typography: TypographyTokens,
    pub spacing: SpacingTokens,
    pub radius: RadiusTokens,
    pub border: BorderTokens,
    pub icon: IconTokens,
    pub icons: IconNames,
    pub elevation: ElevationTokens,
    pub motion: MotionTokens,
    pub tab_bar_height: f32,
    pub tile_size: f32,
    pub tile_gap: f32,
    pub control_height: f32,
    pub tab_grip_width: f32,
    pub drop_hint_radius: f32,
    pub drop_hint_border: f32,
    pub drop_hint_body_alpha: f32,
    pub drop_hint_alpha: f32,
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
    pub divider_hit_thickness: f32,
    pub divider_hit_min_length: f32,
    pub dirty_expand_pad: f32,
    pub pad_drawer: f32,
    pub icon_bubble: f32,
    pub icon_variant_badge: f32,
    pub header_workspaces_width: f32,
    pub header_clock_width: f32,
    pub header_battery_width: f32,
    pub header_title_min_width: f32,
    pub header_title_max_width: f32,
    pub header_title_char_width: f32,
    pub header_title_pad: f32,
    pub header_menu_char_width: f32,
    pub header_menu_item_pad: f32,
    pub header_menu_item_min_width: f32,
    pub header_menu_bar_min_width: f32,
    pub header_menu_bar_pad: f32,
    pub header_menu_bar_gap: f32,
    pub header_compact_menu_threshold: f32,
    pub header_fallback_inset: f32,
    pub header_fallback_height: f32,
    pub drawer_title_gap: f32,
    pub drawer_min_body_height: f32,
    pub layer_row_height: f32,
    pub layer_row_gap: f32,
    pub brush_row_height: f32,
    pub brush_stroke_bar_height: f32,
    pub prop_toggle_width: f32,
    pub prop_toggle_height: f32,
    pub prop_toggle_knob_diameter: f32,
    pub adjustment_preview_height: f32,
    pub histogram_bars: usize,
    pub histogram_checkbox_size: f32,
    pub bubble_history_btn_size: f32,
    pub bubble_ring_thumb_radius: f32,
    pub bubble_ring_hit_expand: f32,
    pub bubble_readout_width: f32,
    pub bubble_readout_height: f32,
}

impl CapyMetrics {
    pub const DEFAULT: Self = {
        let base = Tokens::dark();
        let m = PANEL_CONTROL_METRICS;
        Self {
            typography: base.typography,
            spacing: SpacingTokens { panel_inset: PANEL_CONTENT_INSET, ..base.spacing },
            radius: RadiusTokens { control: m.control_radius, surface: SURFACE_RADIUS, ..base.radius },
            border: base.border,
            icon: base.icon,
            icons: CAPY_ICONS,
            elevation: ElevationTokens {
                panel_offset: m.panel_shadow_offset,
                panel_blur: m.panel_shadow_blur,
                panel_opacity: m.panel_shadow_opacity,
                expanded_offset: m.expanded_shadow_offset,
                expanded_blur: m.expanded_shadow_blur,
                expanded_opacity: m.expanded_shadow_opacity,
            },
            motion: MotionTokens {
                transition: Duration::from_millis(200),
                ease_out: Curve::EASE_OUT_CUBIC,
            },
            tab_bar_height: TAB_BAR_HEIGHT, tile_size: TILE_SIZE, tile_gap: TILE_GAP,
            control_height: m.control_height, tab_grip_width: m.tab_grip_width,
            drop_hint_radius: m.drop_hint_radius, drop_hint_border: m.drop_hint_border,
            drop_hint_body_alpha: m.drop_hint_body_alpha, drop_hint_alpha: m.drop_hint_alpha,
            tab_min_width: 28.0, tab_icon_only_width: 36.0, tab_min_text_width: 56.0,
            tab_natural_min_width: 64.0, tab_natural_max_width: 148.0, tab_char_width: 7.2,
            tab_padding_x: 8.0, tab_icon_gap: 6.0,
            grip_dot_radius: 1.5, grip_dot_spacing: 5.0, grip_dot_alpha: 0.45,
            divider_hit_thickness: 10.0, divider_hit_min_length: 12.0, dirty_expand_pad: 4.0,
            pad_drawer: 8.0, icon_bubble: 22.0, icon_variant_badge: 8.0,
            header_workspaces_width: 144.0, header_clock_width: 56.0, header_battery_width: 44.0,
            header_title_min_width: 140.0, header_title_max_width: 280.0,
            header_title_char_width: 8.4, header_title_pad: 36.0,
            header_menu_char_width: 7.4, header_menu_item_pad: 16.0,
            header_menu_item_min_width: 32.0, header_menu_bar_min_width: 168.0,
            header_menu_bar_pad: 5.0, header_menu_bar_gap: 2.0,
            header_compact_menu_threshold: 120.0,
            header_fallback_inset: 8.0, header_fallback_height: 36.0,
            drawer_title_gap: 22.0, drawer_min_body_height: 260.0,
            layer_row_height: 44.0, layer_row_gap: 4.0,
            brush_row_height: 68.0, brush_stroke_bar_height: 6.0,
            prop_toggle_width: 40.0, prop_toggle_height: 20.0, prop_toggle_knob_diameter: 16.0,
            adjustment_preview_height: 30.0,
            histogram_bars: 32, histogram_checkbox_size: 14.0,
            bubble_history_btn_size: 48.0, bubble_ring_thumb_radius: 9.0,
            bubble_ring_hit_expand: 8.0, bubble_readout_width: 84.0, bubble_readout_height: 24.0,
        }
    };

    pub const fn layer_row_stride(&self) -> f32 { self.layer_row_height + self.layer_row_gap }
}

pub const CAPY_METRICS: CapyMetrics = CapyMetrics::DEFAULT;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CapyClass;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyButton {
    #[default]
    Standard, Accent, Destructive, Pill, Ghost, Tile, CircleIcon,
    ToggleChip, AccentToggle, ListRow, SwipeAction, SwipeDestructive, CompactAction,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapySlider { #[default] Labeled, Compact, AxisVertical, AxisHorizontal, ToolbarOption }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyCheckbox { #[default] Standard, Compact }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyMenuButton { #[default] Standard, LayerBlend, PaletteSelector }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyTabBar { #[default] Dock, Equal, Document }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapySeparator { #[default] Border, Divider }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyDialog { #[default] Modal, Search }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyToast { #[default] Info, Error }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyActionBar { #[default] Standard, Accent }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapyWindowControl { #[default] Standard, Close }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapySurface {
    #[default]
    Panel, PanelElevated, HeaderBar, HeaderDocumentTab, HeaderWorkspaces, CollapsedColumn,
    ZenButton, ZenButtonActive, Sheet, Bridge, BubbleFace, BubbleFaceSelected, BubbleHalo,
    BubbleReadout,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapyTheme {
    pub palette: CapyPalette,
    pub metrics: CapyMetrics,
}

impl Default for CapyTheme {
    fn default() -> Self { Self::dark_default() }
}

impl CapyTheme {
    pub fn dark_default() -> Self {
        Self::for_theme(&Settings::default(), Theme::Dark, default_platform())
    }

    pub fn light_default() -> Self {
        Self::for_theme(&Settings::default(), Theme::Light, default_platform())
    }

    pub fn from_palette(palette: &ThemePalette, dark: bool) -> Self {
        Self { palette: CapyPalette::from_palette(palette, dark), metrics: CAPY_METRICS }
    }

    pub fn for_theme(settings: &Settings, theme: Theme, platform: Platform) -> Self {
        Self::from_palette(&settings.palette(theme, platform, None), theme == Theme::Dark)
    }

    pub const fn from_ctk_default(theme: &DefaultTheme) -> Self {
        Self { palette: CapyPalette::from_ctk_default(theme), metrics: CAPY_METRICS }
    }

    pub fn colors_fingerprint(&self) -> u64 { self.palette.fingerprint() }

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

    pub(crate) const fn body_type(&self, size: f32, line_height: f32) -> TypeStyle {
        TypeStyle { size, line_height, weight: self.metrics.typography.body.weight }
    }

    const fn ctk_base(&self) -> DefaultTheme {
        let m = &self.metrics;
        DefaultTheme::from_tokens(Tokens {
            color: self.palette.to_color_tokens(),
            typography: m.typography, spacing: m.spacing, radius: m.radius, border: m.border,
            icon: m.icon, icons: m.icons, elevation: m.elevation, motion: m.motion,
        })
    }

    fn focus_ring(&self, state: Interaction) -> Option<FocusRing> {
        state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing {
            color: self.palette.accent, width: self.metrics.border.thumb, offset: 2.0,
        })
    }
}

impl ButtonCatalog for CapyTheme {
    type Class = CapyButton;

    fn button_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> ButtonStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let t = &m.typography;
        let dis = state.contains(Interaction::DISABLED);
        let sel = state.contains(Interaction::SELECTED);
        let pre = state.contains(Interaction::PRESSED);
        let hov = state.contains(Interaction::HOVER);
        let boost = if tone == SurfaceTone::Glass { 0.04 } else { 0.0 };
        let boosted = |col: Color| col.with_alpha((col.0[3] + boost).min(1.0));
        let set_fg = |s: &mut ButtonStyle, fg: Color| { s.text_color = fg; s.icon_color = fg; };
        let mut s = ButtonStyle {
            fill: c.control_fill,
            border: Border::NONE,
            focus_ring: self.focus_ring(state),
            radius: m.radius.control,
            shape: ShapeKind::Squircle,
            text_color: c.text,
            icon_color: c.text,
            text: self.body_type(t.body.size, t.label.line_height),
            icon_size: m.icon.md,
            pad_x: m.spacing.lg,
            gap: m.spacing.md,
            hover_overlay: if hov && !dis { c.control_hover } else { Color::TRANSPARENT },
            transition: Some(HOVER_TR),
        };
        match class {
            CapyButton::Accent => {
                s.fill = c.accent;
                s.border = self.std_border(c.accent);
                set_fg(&mut s, c.accent_fg);
                s.text = t.label;
            }
            CapyButton::Destructive => {
                s.fill = c.destructive_fill;
                s.border = self.std_border(c.destructive);
                set_fg(&mut s, c.destructive);
                s.text = t.label;
            }
            CapyButton::Pill => {
                s.fill = if sel { c.accent.with_alpha(0.22) } else { Color::TRANSPARENT };
                s.text = self.body_type(t.caption.size, t.label.line_height);
                s.pad_x = m.spacing.sm;
            }
            CapyButton::Ghost => {
                s.fill = Color::TRANSPARENT;
                if sel {
                    set_fg(&mut s, c.accent);
                }
                s.text = self.body_type(t.label.size, t.label.line_height);
            }
            CapyButton::Tile | CapyButton::AccentToggle => {
                if sel {
                    s.fill = c.accent;
                    set_fg(&mut s, c.accent_fg);
                }
                let sz = if class == CapyButton::Tile { t.caption.size } else { t.body.size };
                s.text = self.body_type(sz, t.label.line_height);
                s.pad_x = m.spacing.md;
            }
            CapyButton::CircleIcon => {
                s.shape = ShapeKind::Circle;
                s.text = t.body;
                s.icon_size = m.icon.sm;
                s.pad_x = m.spacing.sm;
            }
            CapyButton::ToggleChip => {
                s.radius = m.radius.md;
                if sel {
                    s.fill = c.selection;
                    s.border = self.std_border(c.accent);
                    set_fg(&mut s, c.accent);
                }
            }
            CapyButton::ListRow => {
                if sel {
                    s.fill = c.selection;
                    s.border = Border::new(c.accent, m.border.emphasis);
                    s.icon_color = c.accent;
                }
                let weight = if sel { t.title.weight } else { t.body.weight };
                s.text = TypeStyle { weight, ..t.label };
                s.icon_size = m.icon.lg;
            }
            CapyButton::SwipeAction | CapyButton::SwipeDestructive => {
                if class == CapyButton::SwipeDestructive {
                    s.fill = c.swipe_destructive_fill;
                    set_fg(&mut s, c.accent_fg);
                }
                s.text = self.body_type(t.xs.size, t.sm.line_height);
                s.icon_size = m.icon.sm;
                s.pad_x = m.spacing.xs;
            }
            CapyButton::CompactAction => {
                s.pad_x = m.spacing.md;
            }
            CapyButton::Standard => {
                if sel {
                    s.fill = c.selection;
                    s.border = self.std_border(c.accent);
                    s.icon_color = c.accent;
                } else {
                    s.fill = boosted(c.control_fill);
                }
            }
        }
        if dis {
            s.text_color = c.secondary_text;
            s.icon_color = c.secondary_text.with_alpha(0.4);
        } else if pre {
            s.fill = c.accent.with_alpha(0.32);
            s.border = self.std_border(c.accent);
        } else if hov && !matches!(class, CapyButton::Accent | CapyButton::SwipeDestructive) {
            s.fill = boosted(c.control_hover);
        }
        s
    }
}

impl SliderCatalog for CapyTheme {
    type Class = CapySlider;

    fn slider_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> SliderStyle {
        let base_class = match class {
            CapySlider::Labeled | CapySlider::ToolbarOption => DefaultSliderClass::Labeled,
            CapySlider::Compact => DefaultSliderClass::Compact,
            CapySlider::AxisVertical => DefaultSliderClass::AxisVertical,
            CapySlider::AxisHorizontal => DefaultSliderClass::AxisHorizontal,
        };
        let mut s = self.ctk_base().slider_style(base_class, tone, state);
        if state.contains(Interaction::PRESSED)
            && !state.intersects(Interaction::DISABLED | Interaction::HOVER)
        {
            s.bg_fill = self.palette.control_fill;
        }
        if class == CapySlider::ToolbarOption {
            let t = &self.metrics.typography;
            s.track_border = Border::new(self.palette.border, 0.0);
            s.label_text = self.body_type(t.caption.size, t.body.line_height);
            s.readout_text = self.body_type(t.sm.size, t.body.line_height);
        }
        s
    }
}

impl ToggleCatalog for CapyTheme {
    type Class = CapyClass;

    fn toggle_style(&self, _: Self::Class, tone: SurfaceTone, state: Interaction) -> ToggleStyle {
        let mut s = self.ctk_base().toggle_style(DefaultClass, tone, state);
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
        if class == CapyCheckbox::Compact {
            let m = &self.metrics;
            s.box_size = m.histogram_checkbox_size;
            s.check_size = m.icon.xs;
            s.label_text = self.body_type(m.typography.caption.size, m.typography.label.line_height);
        }
        s
    }
}

impl SegmentedCatalog for CapyTheme {
    type Class = CapyClass;

    fn segmented_style(&self, _: Self::Class, tone: SurfaceTone, state: Interaction) -> SegmentedStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let mut s = self.ctk_base().segmented_style(DefaultClass, tone, state);
        s.container_fill = Color::TRANSPARENT;
        s.container_border = Border::NONE;
        s.pad = 0.0;
        s.gap = m.spacing.sm;
        if state.contains(Interaction::DISABLED) {
            s.item_fill = c.control_fill.with_alpha(0.25);
        } else if !state.intersects(Interaction::SELECTED | Interaction::PRESSED | Interaction::HOVER) {
            s.item_fill = c.control_fill;
        }
        s.text = TypeStyle { weight: m.typography.body.weight, ..m.typography.sm };
        s
    }
}

impl MenuButtonCatalog for CapyTheme {
    type Class = CapyMenuButton;

    fn menu_button_style(
        &self, class: Self::Class, tone: SurfaceTone, state: Interaction,
    ) -> MenuButtonStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let mut s = self.ctk_base().menu_button_style(DefaultClass, tone, state);
        s.pad_x = m.spacing.lg;
        s.icon_pad_x = m.spacing.md;
        match class {
            CapyMenuButton::Standard => {}
            CapyMenuButton::LayerBlend => {
                let active = state.intersects(Interaction::PRESSED | Interaction::SELECTED);
                s.border = self.std_border(if active { c.accent } else { c.border });
                if state.contains(Interaction::DISABLED) {
                    s.chevron_color = c.secondary_text.with_alpha(0.4);
                }
                s.text = m.typography.body;
                s.dropdown_icon = "layer-chevron-down-symbolic";
                s.text_gap = 8.0;
            }
            CapyMenuButton::PaletteSelector => {
                s.border = Border::NONE;
                s.text = self.body_type(m.typography.caption.size, m.typography.label.line_height);
                s.chevron_size = m.icon.sm;
                s.dropdown_icon = "pan-up-symbolic";
                s.text_gap = 8.0;
            }
        }
        s
    }
}

impl TextInputCatalog for CapyTheme {
    type Class = CapyClass;

    fn text_input_style(&self, _: Self::Class, tone: SurfaceTone, state: Interaction) -> TextInputStyle {
        let mut s = self.ctk_base().text_input_style(DefaultClass, tone, state);
        let focused = state.intersects(Interaction::FOCUSED | Interaction::SELECTED);
        let bg = self.palette.text_input_fill;
        s.fill = if state.contains(Interaction::DISABLED) {
            bg.with_alpha(0.35)
        } else if state.contains(Interaction::HOVER) && !focused {
            self.palette.control_hover
        } else {
            bg
        };
        s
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
        let m = &self.metrics;
        s.pad_x = m.tab_padding_x;
        s.icon_gap = m.tab_icon_gap;
        s.grip_dot_color = self.palette.secondary_text.with_alpha(m.grip_dot_alpha);
        s.grip_dot_radius = m.grip_dot_radius;
        s.grip_dot_spacing = m.grip_dot_spacing;
        s.grip_min_width = m.tab_grip_width.max(24.0);
        s.min_tab_width = m.tab_min_width;
        s.min_text_width = m.tab_min_text_width;
        s
    }
}

impl ScrollbarCatalog for CapyTheme {
    type Class = CapyClass;

    fn scrollbar_style(&self, _: Self::Class, tone: SurfaceTone, state: Interaction) -> ScrollbarStyle {
        self.ctk_base().scrollbar_style(DefaultClass, tone, state)
    }
}

impl SeparatorCatalog for CapyTheme {
    type Class = CapySeparator;

    fn separator_style(&self, class: Self::Class, _: SurfaceTone) -> SeparatorStyle {
        let color = if class == CapySeparator::Border { self.palette.border } else { self.palette.divider };
        SeparatorStyle { color, thickness: self.metrics.spacing.separator, radius: 0.0 }
    }
}

impl MenuCatalog for CapyTheme {
    type Class = CapyClass;

    fn menu_style(&self, _: Self::Class, tone: SurfaceTone, state: Interaction) -> MenuStyle {
        let mut s = self.ctk_base().menu_style(DefaultClass, tone, state);
        s.surface_fill = self.palette.popup_surface;
        s
    }
}

impl TooltipCatalog for CapyTheme {
    type Class = CapyClass;

    fn tooltip_style(&self, _: Self::Class, tone: SurfaceTone) -> TooltipStyle {
        let mut s = self.ctk_base().tooltip_style(DefaultClass, tone);
        s.surface_fill = self.palette.popup_surface;
        s
    }
}

impl DialogCatalog for CapyTheme {
    type Class = CapyDialog;

    fn dialog_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> DialogStyle {
        use DefaultDialogClass::{Modal, Search};
        let dc = if class == CapyDialog::Search { Search } else { Modal };
        self.ctk_base().dialog_style(dc, tone, state)
    }
}

impl ToastCatalog for CapyTheme {
    type Class = CapyToast;

    fn toast_style(&self, class: Self::Class, tone: SurfaceTone) -> ToastStyle {
        use DefaultToastClass::{Error, Info};
        let tc = if class == CapyToast::Error { Error } else { Info };
        self.ctk_base().toast_style(tc, tone)
    }
}

impl ActionBarCatalog for CapyTheme {
    type Class = CapyActionBar;

    fn action_bar_style(
        &self, class: Self::Class, tone: SurfaceTone, state: Interaction,
    ) -> ActionBarStyle {
        use DefaultActionBarClass::{Accent, Standard};
        let ac = if class == CapyActionBar::Accent { Accent } else { Standard };
        self.ctk_base().action_bar_style(ac, tone, state)
    }
}

impl WindowControlsCatalog for CapyTheme {
    type Class = CapyWindowControl;

    fn window_controls_style(
        &self, _: Self::Class, _: SurfaceTone, state: Interaction,
    ) -> WindowControlsStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let dis = state.contains(Interaction::DISABLED);
        let alpha = if dis {
            0.0
        } else if state.contains(Interaction::PRESSED) {
            0.16
        } else if state.contains(Interaction::HOVER) {
            0.10
        } else {
            0.0
        };
        WindowControlsStyle {
            disc_fill: alpha_over(c.surface_subtle, c.text, alpha),
            disc_border: self.std_border(c.border),
            icon_color: if dis { c.secondary_text } else { c.text },
            icon_size: m.icon.md,
            minimize_icon: m.icons.name(IconRole::WindowMinimize),
            maximize_icon: m.icons.name(IconRole::WindowMaximize),
            restore_icon: m.icons.name(IconRole::WindowRestore),
            close_icon: m.icons.name(IconRole::WindowClose),
            transition: Some(HOVER_TR),
        }
    }
}

impl SurfaceCatalog for CapyTheme {
    type Class = CapySurface;

    fn surface_style(&self, class: Self::Class, _: SurfaceTone) -> GlassSurfaceStyle {
        let (m, c) = (&self.metrics, &self.palette);
        let mut s = GlassSurfaceStyle {
            tint: c.surface,
            border: self.std_border(c.border),
            shadow: self.shadow(false),
            radius: m.radius.surface,
        };
        match class {
            CapySurface::Panel | CapySurface::BubbleFace => {}
            CapySurface::PanelElevated | CapySurface::Sheet => s.shadow = self.shadow(true),
            CapySurface::HeaderBar | CapySurface::ZenButton => s.tint = c.surface_subtle,
            CapySurface::HeaderDocumentTab => s.tint = c.document_tab_glass,
            CapySurface::HeaderWorkspaces => s.tint = c.switcher_glass,
            CapySurface::CollapsedColumn => s.tint = c.source_glass,
            CapySurface::ZenButtonActive => {
                s.tint = c.accent.with_alpha(0.85);
                s.border = self.std_border(c.accent);
            }
            CapySurface::Bridge => {
                s.border = Border::NONE;
                s.shadow = Shadow::default();
                s.radius = 0.0;
            }
            CapySurface::BubbleFaceSelected => {
                s.tint = c.selection;
                s.border = Border::new(c.accent, m.border.emphasis);
            }
            CapySurface::BubbleHalo | CapySurface::BubbleReadout => {
                s.tint = c.surface_subtle;
                s.shadow = Shadow::default();
                if class == CapySurface::BubbleReadout {
                    s.radius = m.bubble_readout_height * 0.5;
                }
            }
        }
        s
    }
}
