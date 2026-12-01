use std::ops::Deref;

use layer_core::color::{RgbSpace, oklab};
use layer_ui::{
    Bounds, PANEL_CONTENT_INSET, PANEL_CONTROL_METRICS, PANEL_EXPANSION_MS, Platform,
    SURFACE_RADIUS, Settings, TAB_BAR_HEIGHT, TILE_GAP, TILE_SIZE, Theme, ThemePalette,
};
use ctk_scene::{Color, Rect};
use ctk::{ResolvedColors, ThemeMetrics};

pub const DRAWER_ANIM_DURATION_NS: u64 = (PANEL_EXPANSION_MS as u64) * 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiTheme {
    pub metrics: ThemeMetrics,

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

impl Deref for UiTheme {
    type Target = ThemeMetrics;

    fn deref(&self) -> &Self::Target {
        &self.metrics
    }
}

impl UiTheme {
    const BASE_METRICS: ThemeMetrics = ThemeMetrics {
        surface_radius: SURFACE_RADIUS,
        panel_content_inset: PANEL_CONTENT_INSET,
        tab_bar_height: TAB_BAR_HEIGHT,
        tile_size: TILE_SIZE,
        tile_gap: TILE_GAP,
        control_height: PANEL_CONTROL_METRICS.control_height,
        control_radius: PANEL_CONTROL_METRICS.control_radius,
        tab_grip_width: PANEL_CONTROL_METRICS.tab_grip_width,
        panel_shadow_offset: PANEL_CONTROL_METRICS.panel_shadow_offset,
        panel_shadow_blur: PANEL_CONTROL_METRICS.panel_shadow_blur,
        panel_shadow_opacity: PANEL_CONTROL_METRICS.panel_shadow_opacity,
        expanded_shadow_offset: PANEL_CONTROL_METRICS.expanded_shadow_offset,
        expanded_shadow_blur: PANEL_CONTROL_METRICS.expanded_shadow_blur,
        expanded_shadow_opacity: PANEL_CONTROL_METRICS.expanded_shadow_opacity,
        drop_hint_radius: PANEL_CONTROL_METRICS.drop_hint_radius,
        drop_hint_border: PANEL_CONTROL_METRICS.drop_hint_border,
        drop_hint_body_alpha: PANEL_CONTROL_METRICS.drop_hint_body_alpha,
        drop_hint_alpha: PANEL_CONTROL_METRICS.drop_hint_alpha,
        ..ThemeMetrics::DEFAULT
    };

    pub const DEFAULT: Self = Self {
        metrics: Self::BASE_METRICS,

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
        prop_toggle_width: Self::BASE_METRICS.toggle_width,
        prop_toggle_height: Self::BASE_METRICS.toggle_height,
        prop_toggle_knob_diameter: Self::BASE_METRICS.toggle_knob_diameter,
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

pub const UI_THEME: UiTheme = UiTheme::DEFAULT;

impl Default for UiTheme {
    fn default() -> Self {
        Self::DEFAULT
    }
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

pub fn colors_from_palette(palette: &ThemePalette, dark: bool) -> ResolvedColors {
    let accent = color_from_hex(palette.accent, 1.0).to_array();
    let destructive_linear = oklab::from_lab(palette.dialogs.destructive_oklab);
    let destructive = [
        RgbSpace::Srgb.encode(destructive_linear[0].clamp(0.0, 1.0)) as f32,
        RgbSpace::Srgb.encode(destructive_linear[1].clamp(0.0, 1.0)) as f32,
        RgbSpace::Srgb.encode(destructive_linear[2].clamp(0.0, 1.0)) as f32,
        1.0,
    ];
    ResolvedColors {
        dark,
        panel_glass: color_from_glass(palette.glass.panel).to_array(),
        strip_glass: color_from_glass(palette.glass.strip).to_array(),
        source_glass: color_from_glass(palette.glass.source).to_array(),
        chip_glass: color_from_glass(palette.glass.chip).to_array(),
        switcher_glass: color_from_glass(palette.glass.switcher).to_array(),
        selection_glass: color_from_glass(palette.glass.selection).to_array(),
        header_selection_glass: color_from_glass(palette.glass.header_selection).to_array(),
        document_tab_glass: color_from_glass(palette.glass.document_tab).to_array(),
        text: color_from_hex(palette.text, 1.0).to_array(),
        secondary_text: color_from_hex(palette.settings_secondary, 1.0).to_array(),
        accent,
        accent_fg: color_from_hex(palette.accent_foreground, 1.0).to_array(),
        dialog_scrim: color_from_glass(palette.dialogs.scrim).to_array(),
        destructive,
        destructive_fill: [destructive[0], destructive[1], destructive[2], 0.15],
        error: color_from_hex(palette.error, 1.0).to_array(),
        control_fill: color_from_glass(palette.control_fill).to_array(),
        control_hover: color_from_glass(palette.controls.hover).to_array(),
        border: if dark {
            [1.0, 1.0, 1.0, 0.10]
        } else {
            [0.0, 0.0, 0.0, 0.10]
        },
        divider_line: if dark {
            [1.0, 1.0, 1.0, 0.14]
        } else {
            [0.0, 0.0, 0.0, 0.14]
        },
        shadow: [0.0, 0.0, 0.0, UI_THEME.panel_shadow_opacity],
        expanded_shadow: [0.0, 0.0, 0.0, UI_THEME.expanded_shadow_opacity],
        drop_hint_body: [accent[0], accent[1], accent[2], UI_THEME.drop_hint_body_alpha],
        drop_hint_border: [accent[0], accent[1], accent[2], UI_THEME.drop_hint_alpha],
    }
}

pub fn colors_for_theme(settings: &Settings, theme: Theme, platform: Platform) -> ResolvedColors {
    let palette = settings.palette(theme, platform, None);
    colors_from_palette(&palette, theme == Theme::Dark)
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
