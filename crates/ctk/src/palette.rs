#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedColors {
    pub dark: bool,
    pub panel_glass: [f32; 4],
    pub strip_glass: [f32; 4],
    pub source_glass: [f32; 4],
    pub chip_glass: [f32; 4],
    pub switcher_glass: [f32; 4],
    pub selection_glass: [f32; 4],
    pub header_selection_glass: [f32; 4],
    pub document_tab_glass: [f32; 4],
    pub text: [f32; 4],
    pub secondary_text: [f32; 4],
    pub accent: [f32; 4],
    pub accent_fg: [f32; 4],
    pub dialog_scrim: [f32; 4],
    pub destructive: [f32; 4],
    pub destructive_fill: [f32; 4],
    pub error: [f32; 4],
    pub control_fill: [f32; 4],
    pub control_hover: [f32; 4],
    pub border: [f32; 4],
    pub divider_line: [f32; 4],
    pub shadow: [f32; 4],
    pub expanded_shadow: [f32; 4],
    pub drop_hint_body: [f32; 4],
    pub drop_hint_border: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupStyle {
    pub(crate) pad_x: f32,
    pub(crate) pad_y: f32,
    pub(crate) row_height: f32,
    pub(crate) separator_height: f32,
    pub(crate) min_width: f32,
    pub(crate) max_width: f32,
    pub(crate) menu_radius: f32,
    pub(crate) item_radius: f32,
    pub(crate) tooltip_radius: f32,
    pub(crate) tooltip_pad_x: f32,
    pub(crate) tooltip_pad_y: f32,
    pub(crate) tooltip_min_width: f32,
    pub(crate) tooltip_max_width: f32,
    pub(crate) tooltip_min_height: f32,
    pub(crate) border_width: f32,
    pub(crate) font_size: f32,
    pub(crate) shortcut_font_size: f32,
    pub(crate) tooltip_font_size: f32,
    pub(crate) icon_size: f32,
    pub(crate) char_width: f32,
    pub(crate) shortcut_char_width: f32,
    pub(crate) tooltip_char_width: f32,
}

impl Default for PopupStyle {
    fn default() -> Self {
        Self {
            pad_x: 6.0,
            pad_y: 6.0,
            row_height: 28.0,
            separator_height: 9.0,
            min_width: 196.0,
            max_width: 280.0,
            menu_radius: 12.0,
            item_radius: 8.0,
            tooltip_radius: 6.0,
            tooltip_pad_x: 9.0,
            tooltip_pad_y: 5.0,
            tooltip_min_width: 44.0,
            tooltip_max_width: 260.0,
            tooltip_min_height: 24.0,
            border_width: 1.0,
            font_size: 12.0,
            shortcut_font_size: 11.0,
            tooltip_font_size: 11.5,
            icon_size: 12.0,
            char_width: 7.2,
            shortcut_char_width: 6.5,
            tooltip_char_width: 6.8,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderStyle {
    pub track_height: f32,
    pub thumb_diameter: f32,
    pub(crate) toolbar_thumb_diameter: f32,
    pub(crate) control_radius: f32,
    pub(crate) border_width: f32,
    pub(crate) border_thin: f32,
    pub(crate) thumb_border_width: f32,
    pub(crate) label_font_size: f32,
    pub(crate) readout_font_size: f32,
    pub(crate) compact_font_size: f32,
    pub(crate) toolbar_vertical_font_size: f32,
    pub(crate) toolbar_horizontal_font_size: f32,
    pub label_height: f32,
    pub(crate) readout_min_width: f32,
    pub(crate) readout_max_width: f32,
    pub(crate) compact_text_height: f32,
    pub(crate) text_inset_x: f32,
}

impl Default for SliderStyle {
    fn default() -> Self {
        Self {
            track_height: 6.0,
            thumb_diameter: 14.0,
            toolbar_thumb_diameter: 12.0,
            control_radius: 8.0,
            border_width: 1.0,
            border_thin: 0.75,
            thumb_border_width: 2.0,
            label_font_size: 11.5,
            readout_font_size: 11.0,
            compact_font_size: 11.5,
            toolbar_vertical_font_size: 10.0,
            toolbar_horizontal_font_size: 10.5,
            label_height: 15.0,
            readout_min_width: 36.0,
            readout_max_width: 80.0,
            compact_text_height: 14.0,
            text_inset_x: 6.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WidgetStyle {
    pub(crate) control_radius: f32,
    pub(crate) border_width: f32,
    pub(crate) border_thin: f32,
    pub(crate) icon_size_sm: f32,
    pub(crate) icon_size_chevron: f32,
    pub(crate) font_body: f32,
    pub(crate) line_height_lg: f32,
    pub(crate) toggle_width: f32,
    pub(crate) toggle_height: f32,
    pub(crate) toggle_knob_diameter: f32,
    pub(crate) slider: SliderStyle,
    pub(crate) popup: PopupStyle,
}

impl Default for WidgetStyle {
    fn default() -> Self {
        Self {
            control_radius: 8.0,
            border_width: 1.0,
            border_thin: 0.75,
            icon_size_sm: 14.0,
            icon_size_chevron: 12.0,
            font_body: 11.5,
            line_height_lg: 16.0,
            toggle_width: 40.0,
            toggle_height: 20.0,
            toggle_knob_diameter: 16.0,
            slider: SliderStyle::default(),
            popup: PopupStyle::default(),
        }
    }
}
