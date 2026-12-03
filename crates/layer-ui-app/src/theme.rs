use std::ops::Deref;

use layer_core::color::{RgbSpace, oklab};
use layer_ui::{
    Bounds, PANEL_CONTENT_INSET, PANEL_CONTROL_METRICS, PANEL_EXPANSION_MS, Platform,
    SURFACE_RADIUS, Settings, TAB_BAR_HEIGHT, TILE_GAP, TILE_SIZE, Theme, ThemePalette,
};
use ctk_scene::{Color, Rect};
use ctk::{
    ColorTokens, Curve, ElevationTokens, IconNames, Interaction, RadiusTokens, SpacingTokens,
    StateStyle, Tokens, Variant, WidgetStyle,
};

pub const DRAWER_ANIM_DURATION_NS: u64 = (PANEL_EXPANSION_MS as u64) * 1_000_000;
pub const BUBBLE_SPRING: Curve = Curve::Spring { stiffness: 420.0, damping: 41.0, mass: 1.0 };

pub const CAPY_ICONS: IconNames = IconNames {
    check: "object-select-symbolic",
    submenu_arrow: "go-next-symbolic",
    dropdown_arrow: "pan-down-symbolic",
    window_minimize: "window-minimize",
    window_maximize: "window-maximize",
    window_restore: "window-restore",
    window_close: "window-close",
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapyColors {
    pub source_glass: Color,
    pub switcher_glass: Color,
    pub document_tab_glass: Color,
    pub drop_hint_body: Color,
    pub drop_hint_border: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapyTokens {
    pub ctk: Tokens,
    pub capy_color: CapyColors,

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
    pub tab_measure_char_width: f32,
    pub tab_measure_min_width: f32,
    pub tab_padding_x: f32,
    pub tab_icon_gap: f32,
    pub grip_dot_radius: f32,
    pub grip_dot_spacing: f32,
    pub grip_dot_alpha: f32,
    pub divider_hit_thickness: f32,
    pub divider_hit_min_length: f32,
    pub dirty_expand_pad: f32,
    pub pad_drawer: f32,

    pub pad_tool_settings: f32,
    pub pad_proof: f32,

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
    pub layer_header_height: f32,
    pub layer_footer_height: f32,
    pub layer_header_row1_height: f32,
    pub layer_thumb_size: f32,
    pub layer_mask_width: f32,
    pub layer_paper_size: f32,
    pub layer_action_btn_size: f32,
    pub layer_indent_step: f32,
    pub layer_indent_max: f32,
    pub layer_depth_step: f32,
    pub layer_depth_max: f32,
    pub layer_swipe_action_width: f32,
    pub layer_rename_box_height: f32,
    pub layer_blend_min_width: f32,
    pub layer_blend_max_width: f32,
    pub layer_toggle_min_size: f32,
    pub layer_toggle_max_size: f32,

    pub brush_row_height: f32,
    pub brush_row_gap: f32,
    pub tool_set_group_row_height: f32,
    pub brush_group_chip_target_width: f32,
    pub brush_stroke_bar_height: f32,

    pub tool_settings_heading_height: f32,
    pub tool_settings_slider_height: f32,
    pub tool_settings_segmented_height: f32,
    pub tool_settings_choice_height: f32,
    pub tool_settings_check_height: f32,
    pub tool_settings_gradient_height: f32,
    pub tool_settings_seg_btn_size: f32,
    pub tool_settings_measure_row_height: f32,

    pub size_tile_height: f32,
    pub size_slider_height: f32,
    pub size_grid_top_gap: f32,

    pub prop_number_row_height: f32,
    pub prop_number_measure_height: f32,
    pub prop_curve_plot_height: f32,
    pub prop_curve_row_height: f32,
    pub prop_curve_measure_height: f32,
    pub prop_gradient_bar_height: f32,
    pub prop_gradient_row_height: f32,
    pub prop_gradient_measure_height: f32,
    pub prop_section_height: f32,
    pub prop_toggle_width: f32,
    pub prop_toggle_height: f32,
    pub prop_toggle_knob_diameter: f32,
    pub prop_swatch_width: f32,

    pub adjustment_row_height: f32,
    pub adjustment_preview_height: f32,
    pub adjustment_measure_unit: f32,
    pub filter_type_row_height: f32,

    pub histogram_chart_min_height: f32,
    pub histogram_chart_max_height: f32,
    pub histogram_bars: usize,
    pub histogram_checkbox_size: f32,
    pub histogram_toggle_width: f32,

    pub proof_dial_min: f32,
    pub proof_dial_max: f32,
    pub proof_sliders_min_body_height: f32,
    pub proof_sliders_reserve_height: f32,
    pub proof_slider_height: f32,

    pub stats_content_height: f32,
    pub stats_plot_height: f32,
    pub stats_row_height: f32,
    pub stats_mem_bar_height: f32,

    pub bubble_history_btn_size: f32,
    pub bubble_ring_thumb_radius: f32,
    pub bubble_ring_hit_expand: f32,
    pub bubble_readout_width: f32,
    pub bubble_readout_height: f32,
}

impl Deref for CapyTokens {
    type Target = Tokens;

    fn deref(&self) -> &Self::Target {
        &self.ctk
    }
}

impl CapyTokens {
    const BASE: Tokens = {
        let t = Tokens::new(ColorTokens::dark_default()).with_icons(CAPY_ICONS);
        let m = PANEL_CONTROL_METRICS;
        Tokens {
            spacing: SpacingTokens { panel_inset: PANEL_CONTENT_INSET, ..t.spacing },
            radius: RadiusTokens { surface: SURFACE_RADIUS, control: m.control_radius, ..t.radius },
            elevation: ElevationTokens {
                panel_offset: m.panel_shadow_offset,
                panel_blur: m.panel_shadow_blur,
                panel_opacity: m.panel_shadow_opacity,
                expanded_offset: m.expanded_shadow_offset,
                expanded_blur: m.expanded_shadow_blur,
                expanded_opacity: m.expanded_shadow_opacity,
            },
            ..t
        }
    };

    pub const DEFAULT: Self = Self {
        ctk: Self::BASE,
        capy_color: CapyColors {
            source_glass: Self::BASE.color.surface,
            switcher_glass: Self::BASE.color.surface,
            document_tab_glass: Self::BASE.color.surface,
            drop_hint_body: Self::BASE.color.accent.with_alpha(PANEL_CONTROL_METRICS.drop_hint_body_alpha),
            drop_hint_border: Self::BASE.color.accent.with_alpha(PANEL_CONTROL_METRICS.drop_hint_alpha),
        },

        tab_bar_height: TAB_BAR_HEIGHT,
        tile_size: TILE_SIZE,
        tile_gap: TILE_GAP,
        control_height: PANEL_CONTROL_METRICS.control_height,
        tab_grip_width: PANEL_CONTROL_METRICS.tab_grip_width,
        drop_hint_radius: PANEL_CONTROL_METRICS.drop_hint_radius,
        drop_hint_border: PANEL_CONTROL_METRICS.drop_hint_border,
        drop_hint_body_alpha: PANEL_CONTROL_METRICS.drop_hint_body_alpha,
        drop_hint_alpha: PANEL_CONTROL_METRICS.drop_hint_alpha,
        tab_min_width: 28.0,
        tab_icon_only_width: 36.0,
        tab_min_text_width: 56.0,
        tab_natural_min_width: 64.0,
        tab_natural_max_width: 148.0,
        tab_char_width: 7.2,
        tab_measure_char_width: 7.4,
        tab_measure_min_width: 52.0,
        tab_padding_x: 8.0,
        tab_icon_gap: 6.0,
        grip_dot_radius: 1.5,
        grip_dot_spacing: 5.0,
        grip_dot_alpha: 0.45,
        divider_hit_thickness: 10.0,
        divider_hit_min_length: 12.0,
        dirty_expand_pad: 4.0,
        pad_drawer: 8.0,
        pad_tool_settings: 8.0,
        pad_proof: 8.0,

        icon_bubble: 22.0,
        icon_variant_badge: 8.0,

        header_workspaces_width: 144.0,
        header_clock_width: 56.0,
        header_battery_width: 44.0,
        header_title_min_width: 140.0,
        header_title_max_width: 280.0,
        header_title_char_width: 8.4,
        header_title_pad: 36.0,
        header_menu_char_width: 7.4,
        header_menu_item_pad: 16.0,
        header_menu_item_min_width: 32.0,
        header_menu_bar_min_width: 168.0,
        header_menu_bar_pad: 5.0,
        header_menu_bar_gap: 2.0,
        header_compact_menu_threshold: 120.0,
        header_fallback_inset: 8.0,
        header_fallback_height: 36.0,

        drawer_title_gap: 22.0,
        drawer_min_body_height: 260.0,

        layer_row_height: 44.0,
        layer_row_gap: 4.0,
        layer_header_height: 56.0,
        layer_footer_height: 28.0,
        layer_header_row1_height: 28.0,
        layer_thumb_size: 32.0,
        layer_mask_width: 26.0,
        layer_paper_size: 28.0,
        layer_action_btn_size: 24.0,
        layer_indent_step: 12.0,
        layer_indent_max: 48.0,
        layer_depth_step: 8.0,
        layer_depth_max: 24.0,
        layer_swipe_action_width: 48.0,
        layer_rename_box_height: 24.0,
        layer_blend_min_width: 52.0,
        layer_blend_max_width: 140.0,
        layer_toggle_min_size: 20.0,
        layer_toggle_max_size: 25.0,

        brush_row_height: 68.0,
        brush_row_gap: 2.0,
        tool_set_group_row_height: 44.0,
        brush_group_chip_target_width: 84.0,
        brush_stroke_bar_height: 6.0,

        tool_settings_heading_height: 18.0,
        tool_settings_slider_height: 36.0,
        tool_settings_segmented_height: 28.0,
        tool_settings_choice_height: 38.0,
        tool_settings_check_height: 26.0,
        tool_settings_gradient_height: 36.0,
        tool_settings_seg_btn_size: 26.0,
        tool_settings_measure_row_height: 48.0,

        size_tile_height: 44.0,
        size_slider_height: 48.0,
        size_grid_top_gap: 10.0,

        prop_number_row_height: 44.0,
        prop_number_measure_height: 46.0,
        prop_curve_plot_height: 124.0,
        prop_curve_row_height: 152.0,
        prop_curve_measure_height: 160.0,
        prop_gradient_bar_height: 28.0,
        prop_gradient_row_height: 68.0,
        prop_gradient_measure_height: 72.0,
        prop_section_height: 20.0,
        prop_toggle_width: WidgetStyle::new(&Self::BASE).toggle_width,
        prop_toggle_height: WidgetStyle::new(&Self::BASE).toggle_height,
        prop_toggle_knob_diameter: WidgetStyle::new(&Self::BASE).toggle_knob_diameter,
        prop_swatch_width: 36.0,

        adjustment_row_height: 60.0,
        adjustment_preview_height: 30.0,
        adjustment_measure_unit: 64.0,
        filter_type_row_height: 44.0,

        histogram_chart_min_height: 48.0,
        histogram_chart_max_height: 160.0,
        histogram_bars: 32,
        histogram_checkbox_size: 14.0,
        histogram_toggle_width: 28.0,

        proof_dial_min: 96.0,
        proof_dial_max: 280.0,
        proof_sliders_min_body_height: 260.0,
        proof_sliders_reserve_height: 96.0,
        proof_slider_height: 40.0,

        stats_content_height: 260.0,
        stats_plot_height: 46.0,
        stats_row_height: 22.0,
        stats_mem_bar_height: 12.0,

        bubble_history_btn_size: 48.0,
        bubble_ring_thumb_radius: 9.0,
        bubble_ring_hit_expand: 8.0,
        bubble_readout_width: 84.0,
        bubble_readout_height: 24.0,
    };

    pub const fn layer_row_stride(&self) -> f32 {
        self.layer_row_height + self.layer_row_gap
    }

    pub const fn brush_row_stride(&self) -> f32 {
        self.brush_row_height + self.brush_row_gap
    }
}

pub const CAPY_TOKENS: CapyTokens = CapyTokens::DEFAULT;

/// Fill, border colour and border width of a selectable surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outline {
    pub fill: Color,
    pub border: Color,
    pub width: f32,
}

/// Colour and weight of a label or icon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub color: Color,
    pub weight: f32,
}

/// Capy surfaces whose outline follows selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceVariant {
    BubbleFace,
    Bead,
    ZenButton,
}

impl Variant for SurfaceVariant {
    type Style = StateStyle<Outline>;

    fn resolve(self, t: &Tokens) -> Self::Style {
        let (c, b) = (t.color, t.border);
        let (base, selected) = match self {
            Self::BubbleFace => (
                Outline { fill: c.surface, border: c.border, width: b.standard },
                Outline { fill: c.selection, border: c.accent, width: b.emphasis },
            ),
            Self::Bead => (
                Outline { fill: c.control_fill, border: c.border, width: b.standard },
                Outline { fill: c.control_fill, border: c.accent, width: b.thumb },
            ),
            Self::ZenButton => (
                Outline { fill: c.surface_subtle, border: c.border, width: b.standard },
                Outline { fill: c.accent.with_alpha(0.85), border: c.accent, width: b.standard },
            ),
        };
        StateStyle { selected: Some(selected), ..StateStyle::uniform(base) }
    }
}

/// Capy labels and icons whose ink follows selection or availability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InkVariant {
    Tab,
    Icon,
    ZenIcon,
}

impl Variant for InkVariant {
    type Style = StateStyle<Ink>;

    fn resolve(self, t: &Tokens) -> Self::Style {
        let (c, regular) = (t.color, t.typography.body.weight);
        let ink = |color| Ink { color, weight: regular };
        match self {
            Self::Tab => StateStyle {
                selected: Some(Ink { color: c.text, weight: t.typography.title.weight }),
                ..StateStyle::uniform(ink(c.secondary_text))
            },
            Self::Icon => StateStyle {
                selected: Some(ink(c.accent)),
                disabled: Some(ink(c.secondary_text)),
                ..StateStyle::uniform(ink(c.text))
            },
            Self::ZenIcon => StateStyle { selected: Some(ink(c.accent_fg)), ..StateStyle::uniform(ink(c.text)) },
        }
    }
}

pub const fn selected_if(on: bool) -> Interaction {
    Interaction::NONE.with(Interaction::SELECTED, on)
}

pub const fn default_platform() -> Platform {
    #[cfg(target_arch = "wasm32")]
    {
        Platform::Web
    }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]
    {
        Platform::Windows
    }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
    {
        Platform::Mac
    }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "ios"))]
    {
        Platform::Ios
    }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "android"))]
    {
        Platform::Android
    }
    #[cfg(all(
        not(target_arch = "wasm32"),
        not(target_os = "windows"),
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android")
    ))]
    {
        Platform::Gtk
    }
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
    format!(
        "gpu:{}:{}:{dark}",
        platform_tag(platform),
        scale.round() as i32
    )
}

pub fn color_from_hex(hex: layer_color::HexColor, alpha: f32) -> Color {
    Color::rgba(
        f32::from(hex.0[0]) / 255.0,
        f32::from(hex.0[1]) / 255.0,
        f32::from(hex.0[2]) / 255.0,
        alpha,
    )
}

pub const fn color_from_glass(glass: layer_color::GlassColor) -> Color {
    Color(glass.0)
}

impl CapyTokens {
    pub fn from_palette(palette: &ThemePalette, dark: bool) -> Self {
        let accent = color_from_hex(palette.accent, 1.0);
        let destructive_linear = oklab::from_lab(palette.dialogs.destructive_oklab);
        let [r, g, b] = [0, 1, 2].map(|i| RgbSpace::Srgb.encode(destructive_linear[i].clamp(0.0, 1.0)) as f32);
        let destructive = Color::rgba(r, g, b, 1.0);
        let ink = if dark { 1.0 } else { 0.0 };
        let base = Self::DEFAULT;
        Self {
            ctk: Tokens {
                color: ColorTokens {
                    dark,
                    surface: color_from_glass(palette.glass.panel),
                    surface_strip: color_from_glass(palette.glass.strip),
                    surface_subtle: color_from_glass(palette.glass.chip),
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
                    shadow: Color::rgba(0.0, 0.0, 0.0, base.elevation.panel_opacity),
                    expanded_shadow: Color::rgba(0.0, 0.0, 0.0, base.elevation.expanded_opacity),
                },
                ..base.ctk
            },
            capy_color: CapyColors {
                source_glass: color_from_glass(palette.glass.source),
                switcher_glass: color_from_glass(palette.glass.switcher),
                document_tab_glass: color_from_glass(palette.glass.document_tab),
                drop_hint_body: accent.with_alpha(base.drop_hint_body_alpha),
                drop_hint_border: accent.with_alpha(base.drop_hint_alpha),
            },
            ..base
        }
    }

    pub fn for_theme(settings: &Settings, theme: Theme, platform: Platform) -> Self {
        Self::from_palette(&settings.palette(theme, platform, None), theme == Theme::Dark)
    }
}

pub fn bounds_to_rect(b: Bounds) -> Rect {
    Rect::new(b.x, b.y, b.width.max(0.0), b.height.max(0.0))
}

pub fn rect_to_bounds(r: Rect) -> Bounds {
    Bounds {
        x: r.x,
        y: r.y,
        width: r.width.max(0.0),
        height: r.height.max(0.0),
    }
}

#[cfg(test)]
mod tests {
    use ctk::{Tokens, WidgetStyle};
    use ctk_scene::Color;
    use layer_ui::{Platform, Theme};

    use super::{CAPY_TOKENS, CapyTokens, color_from_glass, color_from_hex};

    #[test]
    fn tokens_keep_every_old_theme_value_in_light_and_dark() {
        let (t, ws) = (CAPY_TOKENS, WidgetStyle::new(&CAPY_TOKENS));
        let capy = [
            (t.radius.surface, 18.0), (t.spacing.panel_inset, 8.0), (t.tab_bar_height, 36.0), (t.tile_size, 36.0),
            (t.tile_gap, 2.0), (t.control_height, 26.0), (t.radius.control, 13.0), (t.tab_grip_width, 20.0),
            (t.elevation.panel_offset, 2.0), (t.elevation.panel_blur, 8.0), (t.elevation.panel_opacity, 0.16), (t.elevation.expanded_offset, 8.0),
            (t.elevation.expanded_blur, 24.0), (t.elevation.expanded_opacity, 0.4), (t.drop_hint_radius, 0.0), (t.drop_hint_border, 2.0),
            (t.drop_hint_body_alpha, 0.25), (t.drop_hint_alpha, 0.95), (t.border.thin, 0.75), (t.border.standard, 1.0),
            (t.border.selected, 1.25), (t.border.emphasis, 1.5), (t.border.thumb, 2.0), (t.radius.hairline, 0.5),
            (t.radius.tiny, 1.0), (t.radius.xs, 2.0), (t.radius.sm, 3.0), (t.radius.input, 5.0),
            (t.radius.md, 6.0), (t.radius.tab, 8.0), (t.spacing.xs, 2.0), (t.spacing.sm, 4.0),
            (t.spacing.md, 6.0), (t.spacing.lg, 8.0), (t.spacing.xl, 10.0), (t.spacing.pad_compact, 5.0),
            (t.pad_drawer, 8.0), (t.spacing.separator, 1.0), (t.typography.xs.size, 10.0), (t.typography.sm.size, 10.5),
            (t.typography.caption.size, 11.0), (t.typography.body.size, 11.5), (t.typography.label.size, 12.0), (t.typography.header.size, 12.5),
            (t.typography.title.size, 13.0), (t.typography.body.weight, 400.0), (t.typography.label.weight, 500.0), (t.typography.title.weight, 600.0),
            (t.typography.xs.line_height, 13.0), (t.typography.sm.line_height, 14.0), (t.typography.body.line_height, 15.0), (t.typography.label.line_height, 16.0),
            (t.typography.header.line_height, 18.0), (t.typography.title.line_height, 20.0), (t.icon.xs, 10.0), (t.icon.chevron, 12.0),
            (t.icon.sm, 14.0), (t.icon.md, 16.0), (t.icon.lg, 18.0), (t.icon.xl, 20.0),
            (t.tab_min_width, 28.0), (t.tab_icon_only_width, 36.0), (t.tab_min_text_width, 56.0), (t.tab_natural_min_width, 64.0),
            (t.tab_natural_max_width, 148.0), (t.tab_char_width, 7.2), (t.tab_measure_char_width, 7.4), (t.tab_measure_min_width, 52.0),
            (t.tab_padding_x, 8.0), (t.tab_icon_gap, 6.0), (t.grip_dot_radius, 1.5), (t.grip_dot_spacing, 5.0),
            (t.grip_dot_alpha, 0.45), (t.divider_hit_thickness, 10.0), (t.divider_hit_min_length, 12.0), (ws.slider.track_height, 6.0),
            (ws.slider.thumb_diameter, 14.0), (ws.slider.toolbar_thumb_diameter, 12.0), (ws.slider.readout_min_width, 36.0), (ws.slider.readout_max_width, 80.0),
            (ws.toggle_width, 40.0), (ws.toggle_height, 20.0), (ws.toggle_knob_diameter, 16.0), (ws.popup.pad_x, 6.0),
            (ws.popup.pad_y, 6.0), (ws.popup.row_height, 28.0), (ws.popup.separator_height, 9.0), (ws.popup.min_width, 196.0),
            (ws.popup.max_width, 280.0), (ws.popup.tooltip_pad_x, 9.0), (ws.popup.tooltip_pad_y, 5.0), (ws.popup.tooltip_min_width, 44.0),
            (ws.popup.tooltip_max_width, 260.0), (ws.popup.tooltip_min_height, 24.0), (t.dirty_expand_pad, 4.0),
        ];
        let (t, ws) = (Tokens::dark(), WidgetStyle::new(&Tokens::dark()));
        let ctk = [
            (t.radius.surface, 14.0), (t.spacing.panel_inset, 6.0), (t.radius.control, 8.0), (t.elevation.panel_offset, 2.0),
            (t.elevation.panel_blur, 6.0), (t.elevation.panel_opacity, 0.24), (t.elevation.expanded_offset, 6.0), (t.elevation.expanded_blur, 14.0),
            (t.elevation.expanded_opacity, 0.34), (t.border.thin, 0.75), (t.border.standard, 1.0), (t.border.selected, 1.25),
            (t.border.emphasis, 1.5), (t.border.thumb, 2.0), (t.radius.hairline, 0.5), (t.radius.tiny, 1.0),
            (t.radius.xs, 2.0), (t.radius.sm, 3.0), (t.radius.input, 5.0), (t.radius.md, 6.0),
            (t.radius.tab, 8.0), (t.spacing.xs, 2.0), (t.spacing.sm, 4.0), (t.spacing.md, 6.0),
            (t.spacing.lg, 8.0), (t.spacing.xl, 10.0), (t.spacing.pad_compact, 5.0), (t.spacing.separator, 1.0),
            (t.typography.xs.size, 10.0), (t.typography.sm.size, 10.5), (t.typography.caption.size, 11.0), (t.typography.body.size, 11.5),
            (t.typography.label.size, 12.0), (t.typography.header.size, 12.5), (t.typography.title.size, 13.0), (t.typography.body.weight, 400.0),
            (t.typography.label.weight, 500.0), (t.typography.title.weight, 600.0), (t.typography.xs.line_height, 13.0), (t.typography.sm.line_height, 14.0),
            (t.typography.body.line_height, 15.0), (t.typography.label.line_height, 16.0), (t.typography.header.line_height, 18.0), (t.typography.title.line_height, 20.0),
            (t.icon.xs, 10.0), (t.icon.chevron, 12.0), (t.icon.sm, 14.0), (t.icon.md, 16.0),
            (t.icon.lg, 18.0), (t.icon.xl, 20.0), (ws.slider.track_height, 6.0), (ws.slider.thumb_diameter, 14.0),
            (ws.slider.toolbar_thumb_diameter, 12.0), (ws.slider.readout_min_width, 36.0), (ws.slider.readout_max_width, 80.0), (ws.toggle_width, 40.0),
            (ws.toggle_height, 20.0), (ws.toggle_knob_diameter, 16.0), (ws.popup.pad_x, 6.0), (ws.popup.pad_y, 6.0),
            (ws.popup.row_height, 28.0), (ws.popup.separator_height, 9.0), (ws.popup.min_width, 196.0), (ws.popup.max_width, 280.0),
            (ws.popup.tooltip_pad_x, 9.0), (ws.popup.tooltip_pad_y, 5.0), (ws.popup.tooltip_min_width, 44.0), (ws.popup.tooltip_max_width, 260.0),
            (ws.popup.tooltip_min_height, 24.0),
        ];
        for (i, &(new, old)) in capy.iter().chain(ctk.iter()).enumerate() {
            assert_eq!(new.to_bits(), f32::to_bits(old), "token {i}");
        }
        for platform in [Platform::Gtk, Platform::Web, Platform::Windows, Platform::Mac, Platform::Ios, Platform::Android] {
            for theme in [Theme::Dark, Theme::Light] {
                let (settings, dark) = (layer_ui::Settings::default(), theme == Theme::Dark);
                let p = settings.palette(theme, platform, None);
                let n = CapyTokens::for_theme(&settings, theme, platform);
                let (c, x, accent) = (n.color, n.capy_color, color_from_hex(p.accent, 1.0));
                let ink = if dark { 1.0 } else { 0.0 };
                let glass = |g| color_from_glass(g);
                for (new, old) in [
                    (c.surface, glass(p.glass.panel)), (c.surface_strip, glass(p.glass.strip)), (c.surface_subtle, glass(p.glass.chip)),
                    (c.selection, glass(p.glass.selection)), (c.text, color_from_hex(p.text, 1.0)),
                    (c.secondary_text, color_from_hex(p.settings_secondary, 1.0)), (c.accent, accent),
                    (c.accent_fg, color_from_hex(p.accent_foreground, 1.0)), (c.scrim, glass(p.dialogs.scrim)),
                    (c.destructive_fill, c.destructive.with_alpha(0.15)), (c.error, color_from_hex(p.error, 1.0)),
                    (c.control_fill, glass(p.control_fill)), (c.control_hover, glass(p.controls.hover)),
                    (c.border, Color::rgba(ink, ink, ink, 0.10)), (c.divider, Color::rgba(ink, ink, ink, 0.14)),
                    (c.shadow, Color::rgba(0.0, 0.0, 0.0, 0.16)), (c.expanded_shadow, Color::rgba(0.0, 0.0, 0.0, 0.4)),
                    (x.source_glass, glass(p.glass.source)), (x.switcher_glass, glass(p.glass.switcher)),
                    (x.document_tab_glass, glass(p.glass.document_tab)), (x.drop_hint_body, accent.with_alpha(0.25)),
                    (x.drop_hint_border, accent.with_alpha(0.95)),
                ] {
                    assert_eq!(new, old, "{platform:?} {theme:?}");
                }
                assert_eq!((c.dark, c.destructive.0[3]), (dark, 1.0));
            }
        }
    }
}
