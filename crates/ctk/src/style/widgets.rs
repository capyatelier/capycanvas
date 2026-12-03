use super::{IconRole, Tokens};

/// Menu and tooltip popup metrics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupStyle {
    pub pad_x: f32,
    pub pad_y: f32,
    pub row_height: f32,
    pub separator_height: f32,
    pub min_width: f32,
    pub max_width: f32,
    pub menu_radius: f32,
    pub item_radius: f32,
    pub tooltip_radius: f32,
    pub tooltip_pad_x: f32,
    pub tooltip_pad_y: f32,
    pub tooltip_min_width: f32,
    pub tooltip_max_width: f32,
    pub tooltip_min_height: f32,
    pub border_width: f32,
    pub font_size: f32,
    pub shortcut_font_size: f32,
    pub tooltip_font_size: f32,
    pub icon_size: f32,
    pub char_width: f32,
    pub shortcut_char_width: f32,
    pub tooltip_char_width: f32,
    pub check_icon: &'static str,
    pub submenu_icon: &'static str,
}

impl PopupStyle {
    pub const fn new(t: &Tokens) -> Self {
        Self {
            pad_x: 6.0,
            pad_y: 6.0,
            row_height: 28.0,
            separator_height: 9.0,
            min_width: 196.0,
            max_width: 280.0,
            menu_radius: t.radius.control + 4.0,
            item_radius: t.radius.control,
            tooltip_radius: t.radius.md,
            tooltip_pad_x: 9.0,
            tooltip_pad_y: 5.0,
            tooltip_min_width: 44.0,
            tooltip_max_width: 260.0,
            tooltip_min_height: 24.0,
            border_width: t.border.standard,
            font_size: t.typography.label.size,
            shortcut_font_size: t.typography.caption.size,
            tooltip_font_size: t.typography.body.size,
            icon_size: t.icon.chevron,
            char_width: 7.2,
            shortcut_char_width: 6.5,
            tooltip_char_width: 6.8,
            check_icon: t.icons.name(IconRole::Check),
            submenu_icon: t.icons.name(IconRole::SubmenuArrow),
        }
    }
}

/// Labeled, compact and toolbar slider metrics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderStyle {
    pub track_height: f32,
    pub thumb_diameter: f32,
    pub toolbar_thumb_diameter: f32,
    pub control_radius: f32,
    pub border_width: f32,
    pub border_thin: f32,
    pub thumb_border_width: f32,
    pub label_font_size: f32,
    pub readout_font_size: f32,
    pub compact_font_size: f32,
    pub toolbar_vertical_font_size: f32,
    pub toolbar_horizontal_font_size: f32,
    pub label_height: f32,
    pub readout_min_width: f32,
    pub readout_max_width: f32,
    pub compact_text_height: f32,
    pub text_inset_x: f32,
}

impl SliderStyle {
    pub const fn new(t: &Tokens) -> Self {
        Self {
            track_height: 6.0,
            thumb_diameter: 14.0,
            toolbar_thumb_diameter: 12.0,
            control_radius: t.radius.control,
            border_width: t.border.standard,
            border_thin: t.border.thin,
            thumb_border_width: t.border.thumb,
            label_font_size: t.typography.body.size,
            readout_font_size: t.typography.caption.size,
            compact_font_size: t.typography.body.size,
            toolbar_vertical_font_size: t.typography.xs.size,
            toolbar_horizontal_font_size: t.typography.sm.size,
            label_height: t.typography.body.line_height,
            readout_min_width: 36.0,
            readout_max_width: 80.0,
            compact_text_height: t.typography.sm.line_height,
            text_inset_x: t.spacing.md,
        }
    }
}

/// Menu button, toggle switch, slider and popup metrics composed for one theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WidgetStyle {
    pub control_radius: f32,
    pub border_width: f32,
    pub border_thin: f32,
    pub icon_size_sm: f32,
    pub icon_size_chevron: f32,
    pub font_body: f32,
    pub line_height_lg: f32,
    pub toggle_width: f32,
    pub toggle_height: f32,
    pub toggle_knob_diameter: f32,
    pub dropdown_icon: &'static str,
    pub slider: SliderStyle,
    pub popup: PopupStyle,
}

impl WidgetStyle {
    pub const fn new(t: &Tokens) -> Self {
        Self {
            control_radius: t.radius.control,
            border_width: t.border.standard,
            border_thin: t.border.thin,
            icon_size_sm: t.icon.sm,
            icon_size_chevron: t.icon.chevron,
            font_body: t.typography.body.size,
            line_height_lg: t.typography.label.line_height,
            toggle_width: 40.0,
            toggle_height: 20.0,
            toggle_knob_diameter: 16.0,
            dropdown_icon: t.icons.name(IconRole::DropdownArrow),
            slider: SliderStyle::new(t),
            popup: PopupStyle::new(t),
        }
    }
}
