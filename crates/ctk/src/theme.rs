use ctk_scene::Rect;

use crate::palette::{PopupStyle, SliderStyle, WidgetStyle};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeMetrics {
    pub surface_radius: f32,
    pub panel_content_inset: f32,
    pub tab_bar_height: f32,
    pub tile_size: f32,
    pub tile_gap: f32,
    pub control_height: f32,
    pub control_radius: f32,
    pub tab_grip_width: f32,
    pub panel_shadow_offset: f32,
    pub panel_shadow_blur: f32,
    pub panel_shadow_opacity: f32,
    pub expanded_shadow_offset: f32,
    pub expanded_shadow_blur: f32,
    pub expanded_shadow_opacity: f32,
    pub drop_hint_radius: f32,
    pub drop_hint_border: f32,
    pub drop_hint_body_alpha: f32,
    pub drop_hint_alpha: f32,

    pub border_thin: f32,
    pub border_standard: f32,
    pub border_selected: f32,
    pub border_emphasis: f32,
    pub border_thumb: f32,

    pub radius_hairline: f32,
    pub radius_tiny: f32,
    pub radius_xs: f32,
    pub radius_sm: f32,
    pub radius_input: f32,
    pub radius_md: f32,
    pub radius_tab: f32,
    pub radius_toggle: f32,
    pub radius_pill: f32,

    pub gap_xs: f32,
    pub gap_sm: f32,
    pub gap_md: f32,
    pub gap_lg: f32,
    pub gap_xl: f32,
    pub pad_compact: f32,
    pub pad_drawer: f32,
    pub separator_thickness: f32,

    pub font_xs: f32,
    pub font_sm: f32,
    pub font_caption: f32,
    pub font_body: f32,
    pub font_label: f32,
    pub font_header: f32,
    pub font_title: f32,
    pub weight_regular: f32,
    pub weight_medium: f32,
    pub weight_semibold: f32,
    pub line_height_xs: f32,
    pub line_height_sm: f32,
    pub line_height_md: f32,
    pub line_height_lg: f32,
    pub line_height_title: f32,
    pub line_height_heading: f32,

    pub icon_xs: f32,
    pub icon_chevron: f32,
    pub icon_sm: f32,
    pub icon_md: f32,
    pub icon_lg: f32,
    pub icon_xl: f32,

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

    pub slider_track_height: f32,
    pub slider_thumb_diameter: f32,
    pub slider_toolbar_thumb_diameter: f32,
    pub slider_readout_min_width: f32,
    pub slider_readout_max_width: f32,

    pub toggle_width: f32,
    pub toggle_height: f32,
    pub toggle_knob_diameter: f32,

    pub menu_pad_x: f32,
    pub menu_pad_y: f32,
    pub menu_row_height: f32,
    pub menu_sep_height: f32,
    pub menu_min_width: f32,
    pub menu_max_width: f32,
    pub tooltip_pad_x: f32,
    pub tooltip_pad_y: f32,
    pub tooltip_min_width: f32,
    pub tooltip_max_width: f32,
    pub tooltip_min_height: f32,

    pub dirty_expand_pad: f32,
}

impl ThemeMetrics {
    pub const DEFAULT: Self = Self {
        surface_radius: 14.0,
        panel_content_inset: 6.0,
        tab_bar_height: 32.0,
        tile_size: 40.0,
        tile_gap: 4.0,
        control_height: 28.0,
        control_radius: 8.0,
        tab_grip_width: 24.0,
        panel_shadow_offset: 2.0,
        panel_shadow_blur: 6.0,
        panel_shadow_opacity: 0.24,
        expanded_shadow_offset: 6.0,
        expanded_shadow_blur: 14.0,
        expanded_shadow_opacity: 0.34,
        drop_hint_radius: 10.0,
        drop_hint_border: 2.0,
        drop_hint_body_alpha: 0.16,
        drop_hint_alpha: 0.72,

        border_thin: 0.75,
        border_standard: 1.0,
        border_selected: 1.25,
        border_emphasis: 1.5,
        border_thumb: 2.0,

        radius_hairline: 0.5,
        radius_tiny: 1.0,
        radius_xs: 2.0,
        radius_sm: 3.0,
        radius_input: 5.0,
        radius_md: 6.0,
        radius_tab: 8.0,
        radius_toggle: 10.0,
        radius_pill: 12.0,

        gap_xs: 2.0,
        gap_sm: 4.0,
        gap_md: 6.0,
        gap_lg: 8.0,
        gap_xl: 10.0,
        pad_compact: 5.0,
        pad_drawer: 8.0,
        separator_thickness: 1.0,

        font_xs: 10.0,
        font_sm: 10.5,
        font_caption: 11.0,
        font_body: 11.5,
        font_label: 12.0,
        font_header: 12.5,
        font_title: 13.0,
        weight_regular: 400.0,
        weight_medium: 500.0,
        weight_semibold: 600.0,
        line_height_xs: 13.0,
        line_height_sm: 14.0,
        line_height_md: 15.0,
        line_height_lg: 16.0,
        line_height_title: 18.0,
        line_height_heading: 20.0,

        icon_xs: 10.0,
        icon_chevron: 12.0,
        icon_sm: 14.0,
        icon_md: 16.0,
        icon_lg: 18.0,
        icon_xl: 20.0,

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

        slider_track_height: 6.0,
        slider_thumb_diameter: 14.0,
        slider_toolbar_thumb_diameter: 12.0,
        slider_readout_min_width: 36.0,
        slider_readout_max_width: 80.0,

        toggle_width: 40.0,
        toggle_height: 20.0,
        toggle_knob_diameter: 16.0,

        menu_pad_x: 6.0,
        menu_pad_y: 6.0,
        menu_row_height: 28.0,
        menu_sep_height: 9.0,
        menu_min_width: 196.0,
        menu_max_width: 280.0,
        tooltip_pad_x: 9.0,
        tooltip_pad_y: 5.0,
        tooltip_min_width: 44.0,
        tooltip_max_width: 260.0,
        tooltip_min_height: 24.0,

        dirty_expand_pad: 4.0,
    };

    pub const fn slider_style(&self) -> SliderStyle {
        SliderStyle {
            track_height: self.slider_track_height,
            thumb_diameter: self.slider_thumb_diameter,
            toolbar_thumb_diameter: self.slider_toolbar_thumb_diameter,
            control_radius: self.control_radius,
            border_width: self.border_standard,
            border_thin: self.border_thin,
            thumb_border_width: self.border_thumb,
            label_font_size: self.font_body,
            readout_font_size: self.font_caption,
            compact_font_size: self.font_body,
            toolbar_vertical_font_size: self.font_xs,
            toolbar_horizontal_font_size: self.font_sm,
            label_height: self.line_height_md,
            readout_min_width: self.slider_readout_min_width,
            readout_max_width: self.slider_readout_max_width,
            compact_text_height: self.line_height_sm,
            text_inset_x: self.gap_md,
        }
    }

    pub const fn popup_style(&self) -> PopupStyle {
        PopupStyle {
            pad_x: self.menu_pad_x,
            pad_y: self.menu_pad_y,
            row_height: self.menu_row_height,
            separator_height: self.menu_sep_height,
            min_width: self.menu_min_width,
            max_width: self.menu_max_width,
            menu_radius: self.control_radius + 4.0,
            item_radius: self.control_radius,
            tooltip_radius: self.radius_md,
            tooltip_pad_x: self.tooltip_pad_x,
            tooltip_pad_y: self.tooltip_pad_y,
            tooltip_min_width: self.tooltip_min_width,
            tooltip_max_width: self.tooltip_max_width,
            tooltip_min_height: self.tooltip_min_height,
            border_width: self.border_standard,
            font_size: self.font_label,
            shortcut_font_size: self.font_caption,
            tooltip_font_size: self.font_body,
            icon_size: self.icon_chevron,
            char_width: self.tab_char_width,
            shortcut_char_width: 6.5,
            tooltip_char_width: 6.8,
        }
    }

    pub const fn widget_style(&self) -> WidgetStyle {
        WidgetStyle {
            control_radius: self.control_radius,
            border_width: self.border_standard,
            border_thin: self.border_thin,
            icon_size_sm: self.icon_sm,
            icon_size_chevron: self.icon_chevron,
            font_body: self.font_body,
            line_height_lg: self.line_height_lg,
            toggle_width: self.toggle_width,
            toggle_height: self.toggle_height,
            toggle_knob_diameter: self.toggle_knob_diameter,
            slider: self.slider_style(),
            popup: self.popup_style(),
        }
    }

    pub fn shadow_bounds(&self, rect: Rect, elevated: bool) -> Rect {
        if rect.is_empty() {
            return Rect::ZERO;
        }
        let (offset, blur) = if elevated {
            (self.expanded_shadow_offset, self.expanded_shadow_blur)
        } else {
            (self.panel_shadow_offset, self.panel_shadow_blur)
        };
        let spread = (blur.max(0.0) * 2.5).ceil() + 2.0;
        let shadow_rect = rect.translate(0.0, offset).expand(spread);
        rect.union(shadow_rect).expand(2.0)
    }
}

impl Default for ThemeMetrics {
    fn default() -> Self {
        Self::DEFAULT
    }
}
