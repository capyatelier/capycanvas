pub mod panel {
    pub const DEFAULT_MEASURE_WIDTH: f32 = 100.0;
    pub const DEFAULT_MEASURE_INNER_MIN: f32 = 32.0;
    pub const DEFAULT_MEASURE_HEIGHT: f32 = 200.0;
    pub const SEPARATOR_STEP: f32 = 7.0;
    pub const MIN_BODY_EXTENT: f32 = 4.0;
}

pub mod configuration {
    pub const MARGIN: f32 = 12.0;
    pub const GAP: f32 = 12.0;
    pub const ROW_SPACING: f32 = 6.0;
    pub const CHECK_MARGIN: f32 = 9.0;
    pub const BUTTON_ROW_HEIGHT: f32 = 34.0;
    pub const JOIN: f32 = 8.0;
    pub const COMMAND_GAP: f32 = 2.0;
    pub const COMMAND_COLUMNS: [usize; 2] = [2, 6];
}

pub mod adjustments {
    pub const CARD_VERTICAL_PADDING: f32 = 3.0;
    pub const MIN_BODY_WIDTH: f32 = 32.0;
    pub const MIN_BODY_HEIGHT: f32 = 40.0;
    pub const MIN_HEADER_WIDTH: f32 = 20.0;
    pub const MIN_DROPDOWN_WIDTH: f32 = 40.0;
    pub const MIN_LIST_HEIGHT: f32 = 20.0;
}

pub mod brush_settings_header {
    pub const TITLES_WIDTH: f32 = 156.0;
    pub const TYPE_SLOT_WIDTH: f32 = 198.0;
    pub const TYPE_MENU_WIDTH: f32 = 140.0;
    pub const TYPE_GAP: f32 = 6.0;
    pub const GAP: f32 = 4.0;
    pub const BACK_GAP: f32 = 6.0;
    pub const RULE_HEIGHT: f32 = 18.0;
    pub const RULE_MARGIN: f32 = 6.0;
}

pub mod brush_library {
    pub const SET_ROW_HEIGHT: f32 = 34.0;
    pub const SET_ROW_GAP: f32 = 2.0;
    pub const HEADER_ROW_HEIGHT: f32 = 36.0;
    pub const BRUSH_ROW_COMPACT: f32 = 54.0;
    pub const BRUSH_ROW_LARGE: f32 = 76.0;
    pub const BRUSH_ROW_GAP: f32 = 4.0;
    pub const SELECTION_BAR_HEIGHT: f32 = 42.0;
    pub const CHIP_STRIP_HEIGHT: f32 = 34.0;
    pub const CHIP_GAP: f32 = 6.0;
    pub const CHIP_PAD_X: f32 = 10.0;
    pub const GRIP_WIDTH: f32 = 18.0;
    pub const CHECK_WIDTH: f32 = 24.0;
    pub const CHEVRON_WIDTH: f32 = 28.0;
    pub const SHOW_AGAIN_PAD_X: f32 = 10.0;
    pub const COUNT_WIDTH: f32 = 28.0;
    pub const EMPTY_BUTTON_HEIGHT: f32 = 34.0;
    pub const TITLE_PICKER_MIN_WIDTH: f32 = 120.0;
    pub const TITLE_PICKER_MAX_WIDTH: f32 = 210.0;
    pub const PLUS_CHIP_WIDTH: f32 = 36.0;
    pub const SEARCH_HEIGHT: f32 = 32.0;
    pub const DROP_PILL_MAX_WIDTH: f32 = 260.0;
    pub const DRAG_GHOST_WIDTH: f32 = 220.0;
}

pub mod brushes {
    pub const GROUP_CHIP_TARGET_WIDTH: f32 = 84.0;
    pub const MIN_BODY_SIZE: f32 = 24.0;
    pub const MIN_VIEWPORT_SIZE: f32 = 16.0;
    pub const SEPARATOR_MIN_WIDTH: f32 = 4.0;
}

pub mod bubble {
    pub const FALLBACK_CENTER: [f32; 2] = [120.0, 120.0];
}

pub mod color {
    pub const MIN_BODY_SIZE: f32 = 48.0;
    pub const HDR_CAPTION_MIN_FONT: f32 = 9.0;
    pub const READOUT_MAX_WIDTH: f32 = 140.0;
}

pub mod filter_types {
    pub const ROW_HEIGHT: f32 = 44.0;
    pub const MIN_BODY_WIDTH: f32 = 32.0;
    pub const MIN_BODY_HEIGHT: f32 = 40.0;
    pub const MIN_LIST_WIDTH: f32 = 20.0;
    pub const MIN_LIST_HEIGHT: f32 = 24.0;
    pub const CANCEL_LABEL_MIN_WIDTH: f32 = 12.0;
}

pub mod header {
    pub const FALLBACK_MIN_WIDTH: f32 = 64.0;
    pub const WORKSPACE_ITEM_PAD: f32 = 18.0;
    pub const WORKSPACE_ITEM_MAX_WIDTH: f32 = 130.0;
    pub const MENU_BAR_MIN_ITEM_WIDTH: f32 = 24.0;
    pub const WORKSPACE_TITLE_INSET: f32 = 12.0;
    pub const PILL_MIN_HEIGHT: f32 = 20.0;
    pub const PILL_MIN_ITEM_WIDTH: f32 = 24.0;
    pub const PILL_MIN_AVAIL_WIDTH: f32 = 24.0;
    pub const PILL_MIN_TEXT_WIDTH: f32 = 12.0;
    pub const A11Y_FALLBACK_HEIGHT: f32 = 44.0;
}

pub mod histogram {
    pub const CHART_HEIGHT: f32 = 160.0;
    pub const MIN_BODY_WIDTH: f32 = 32.0;
    pub const MIN_BODY_HEIGHT: f32 = 64.0;
    pub const MIN_CONTENT_WIDTH: f32 = 24.0;
    pub const MIN_DROPDOWN_WIDTH: f32 = 32.0;
}

pub mod layers {
    use layer_ui::PANEL_CONTROL_METRICS;

    pub const HEADER_HEIGHT: f32 = 2. * PANEL_CONTROL_METRICS.control_height + PANEL_CONTROL_METRICS.compound_spacing;
    pub const FOOTER_HEIGHT: f32 = PANEL_CONTROL_METRICS.control_height;
    pub const THUMB_SIZE: f32 = 30.0;
    pub const THUMB_RADIUS: f32 = 15.0;
    pub const THUMB_PICTURE_RADIUS: f32 = 14.0;
    pub const MASK_WIDTH: f32 = 26.0;
    pub const PAPER_SIZE: f32 = 28.0;
    pub const ACTION_BTN_SIZE: f32 = PANEL_CONTROL_METRICS.control_height;
    pub const INDENT_STEP: f32 = 12.0;
    pub const INDENT_MAX: f32 = 48.0;
    pub const DEPTH_STEP: f32 = 8.0;
    pub const DEPTH_MAX: f32 = 24.0;
    pub const SWIPE_ACTION_WIDTH: f32 = PANEL_CONTROL_METRICS.layer_swipe_action_width;
    pub const SWIPE_ACTION_PAD: f32 = 4.0;
    pub const RENAME_BOX_HEIGHT: f32 = PANEL_CONTROL_METRICS.control_height;
    pub const RENAME_BOX_MIN_HEIGHT: f32 = 18.0;
    pub const RENAME_FONT_SIZE: f32 = layer_ui::UI_TEXT_PX;
    pub const THUMB_TAP_ZONE_WIDTH: f32 = 44.0;
    pub const MEASURE_EXTRA_HEIGHT: f32 = 16.0;
    pub const MIN_BODY_WIDTH: f32 = 32.0;
    pub const MIN_BODY_HEIGHT: f32 = 48.0;
    pub const FOOTER_SHOW_MIN_LIST_HEIGHT: f32 = 52.0;
    pub const LIST_MIN_HEIGHT: f32 = 24.0;
    pub const ROW_MIN_WIDTH: f32 = 32.0;
    pub const DROP_INDICATOR_HEIGHT: f32 = 3.0;
    pub const LABEL_MIN_WIDTH: f32 = 16.0;
    pub const PASS_THROUGH_BADGE_END: f32 = 13.0;
    pub const SUBTITLE_TOP_OFFSET: f32 = 21.0;
    pub const BODY_HIT_MIN_WIDTH: f32 = 12.0;
    pub const FOOTER_BTN_MIN_SIZE: f32 = 24.0;
    pub const FOOTER_BTN_MAX_SIZE: f32 = 28.0;
}

pub mod navigator {
    pub const MIN_BODY_WIDTH: f32 = 32.0;
    pub const MIN_BODY_HEIGHT: f32 = 40.0;
    pub const MIN_OVERVIEW_SIZE: f32 = 24.0;
    pub const MIN_BUTTON_WIDTH: f32 = 16.0;
}

pub mod overlay {
    pub const DIVIDER_TARGET_MIN_WIDTH: f32 = 6.0;
}

pub mod palettes {
    pub const MIN_BODY_WIDTH: f32 = 32.0;
    pub const MIN_BODY_HEIGHT: f32 = 48.0;
    pub const MIN_INNER_WIDTH: f32 = 24.0;
    pub const SELECTOR_MIN_WIDTH: f32 = 64.0;
    pub const INFO_MIN_WIDTH: f32 = 20.0;
}

pub mod proof {
    pub const PAD: f32 = 8.0;
    pub const DIAL_MIN: f32 = 96.0;
    pub const DIAL_MAX: f32 = 280.0;
    pub const SLIDERS_MIN_BODY_HEIGHT: f32 = 260.0;
    pub const SLIDERS_RESERVE_HEIGHT: f32 = 96.0;
    pub const SLIDER_HEIGHT: f32 = 40.0;
    pub const MEASURE_SLIDERS_EXTRA: f32 = 104.0;
    pub const MIN_BODY_WIDTH: f32 = 48.0;
    pub const MIN_AVAIL_WIDTH: f32 = 32.0;
}

pub mod properties {
    pub const NUMBER_MEASURE_HEIGHT: f32 = 46.0;
    pub const CURVE_PLOT_HEIGHT: f32 = 124.0;
    pub const CURVE_ROW_HEIGHT: f32 = 152.0;
    pub const CURVE_MEASURE_HEIGHT: f32 = 160.0;
    pub const SECTION_HEIGHT: f32 = 20.0;
    pub const SWATCH_WIDTH: f32 = 36.0;
    pub const MEASURE_TITLE_HEIGHT: f32 = 22.0;
    pub const MIN_BODY_SIZE: f32 = 32.0;
    pub const MIN_VIEWPORT_SIZE: f32 = 16.0;
    pub const LAYER_TYPE_MIN_WIDTH: f32 = 24.0;
    pub const PAGE_MENU_WIDTH_RATIO: f32 = 0.45;
    pub const PAGE_MENU_MIN_WIDTH: f32 = 64.0;
    pub const PAGE_MENU_MAX_WIDTH: f32 = 140.0;
    pub const ACTION_BTN_CHAR_WIDTH: f32 = 7.0;
    pub const ACTION_BTN_PAD_X: f32 = 20.0;
    pub const ACTION_BTN_MIN_WIDTH: f32 = 36.0;
    pub const ACTION_BTN_MAX_WIDTH: f32 = 110.0;
    pub const ACTION_BTN_TEXT_MIN_WIDTH: f32 = 8.0;
    pub const TOGGLE_TRAIL_RESERVE: f32 = 48.0;
    pub const TOGGLE_LABEL_MIN_WIDTH: f32 = 20.0;
    pub const COLOR_TRAIL_RESERVE: f32 = 48.0;
    pub const COLOR_LABEL_MIN_WIDTH: f32 = 24.0;
}

pub mod sizes {
    pub const SLIDER_HEIGHT: f32 = 48.0;
    pub const MIN_BODY_SIZE: f32 = 24.0;
    pub const MIN_VIEWPORT_SIZE: f32 = 16.0;
}

pub mod slider {
    pub const LABELED_MIN_WIDTH: f32 = 24.0;
    pub const LABELED_MIN_HEIGHT: f32 = 18.0;
}

pub mod stats {
    pub const PLOT_HEIGHT: f32 = 46.0;
    pub const MEM_BAR_HEIGHT: f32 = 12.0;
    pub const MIN_BODY_WIDTH: f32 = 32.0;
    pub const MIN_BODY_HEIGHT: f32 = 48.0;
    pub const MIN_VIEWPORT_SIZE: f32 = 20.0;
}

pub mod tabs {
    pub const MEASURE_CHAR_WIDTH: f32 = 7.4;
    pub const MEASURE_MIN_WIDTH: f32 = 52.0;
    pub const MEASURE_PAD_WIDTH: f32 = 38.0;
}

pub mod tool_set {
    pub const GROUP_ROW_HEIGHT: f32 = 44.0;
    pub const MIN_BODY_SIZE: f32 = 24.0;
    pub const MIN_VIEWPORT_SIZE: f32 = 16.0;
}

pub mod tool_settings {
    pub const PAD: f32 = 8.0;
    pub const HEADING_HEIGHT: f32 = 18.0;
    pub const SLIDER_HEIGHT: f32 = 36.0;
    pub const SEGMENTED_HEIGHT: f32 = 28.0;
    pub const CHOICE_HEIGHT: f32 = 38.0;
    pub const CHECK_HEIGHT: f32 = 26.0;
    pub const SEG_BTN_SIZE: f32 = 26.0;
    pub const MEASURE_ROW_HEIGHT: f32 = 48.0;
    pub const MIN_BODY_SIZE: f32 = 24.0;
    pub const MIN_VIEWPORT_WIDTH: f32 = 16.0;
    pub const MIN_VIEWPORT_HEIGHT: f32 = 8.0;
    pub const HEADING_TOP_OFFSET: f32 = 3.0;
    pub const LABELED_SEG_MAX_RATIO: f32 = 0.65;
    pub const LABELED_SEG_MIN_CELL: f32 = 18.0;
    pub const LABELED_SEG_LABEL_MIN_WIDTH: f32 = 24.0;
    pub const CHOICE_SEG_HEIGHT: f32 = 22.0;
}

pub mod toolbar {
    pub const OPTION_COMPACT_WIDTH: f32 = 48.0;
    pub const OPTION_SEG_ITEM_WIDTH: f32 = 28.0;
    pub const OPTION_SEG_PAD: f32 = 8.0;
    pub const OPTION_DROPDOWN_WIDTH: f32 = 104.0;
    pub const OPTION_ACTION_CHAR_WIDTH: f32 = 6.5;
    pub const OPTION_ACTION_PAD: f32 = 24.0;
    pub const OPTION_ACTION_MAX_WIDTH: f32 = 116.0;
    pub const OPTION_FALLBACK_WIDTH: f32 = 96.0;
    pub const OPTION_SEG_MIN_SIZE: f32 = 20.0;
    pub const OPTION_BTN_MIN_HEIGHT: f32 = 22.0;
    pub const OPTION_BTN_TEXT_MIN_WIDTH: f32 = 8.0;
    pub const VERTICAL_CHOICE_PAD: f32 = 2.0;
}

pub mod workspace {
    pub const FLOATING_MIN_HEIGHT: f32 = 80.0;
    pub const TAB_GRIP_MIN_WIDTH: f32 = 24.0;
    pub const TAB_CLIP_MIN_WIDTH: f32 = 32.0;
}

pub mod header_editor {
    pub const PAD: [f32; 2] = [12.0, 8.0];
    pub const SHADOW_OFFSET: f32 = 3.0;
    pub const SHADOW_BLUR: f32 = 12.0;
    pub const SHADOW_ALPHA: f32 = 0.18;
    pub const CHIP_FILL_ALPHA: f32 = 0.06;
    pub const CHIP_HEIGHT: f32 = 24.0;
}

pub mod breadcrumb {
    pub const PAD_X: f32 = 8.0;
    pub const SEPARATOR_WIDTH: f32 = 14.0;
    pub const SEPARATOR_ICON: f32 = 14.0;
    pub const CURRENT_WEIGHT: f32 = 600.0;
}

pub mod gallery {
    pub const PHONE_TOP_BAR_HEIGHT: f32 = 48.0;
    pub const PHONE_BOTTOM_BAR_HEIGHT: f32 = 56.0;
    pub const PHONE_BAR_GAP: f32 = 2.0;
    pub const PHONE_TITLE_PAD_X: f32 = 6.0;
    pub const SIDEBAR_MIN_VIEWPORT_WIDTH: f32 = 720.0;
    pub const SIDEBAR_MIN_GRID_WIDTH: f32 = 280.0;
    pub const SIDEBAR_WIDTH_STEP: f32 = 16.0;
    pub const SIDEBAR_DIVIDER_REACH: f32 = layer_ui::WORKSPACE_SPACING * 0.5;
    pub const PHONE_TOP_PAD_X: f32 = 4.0;
    pub const PHONE_BAR_PAD_X: f32 = 12.0;
    pub const BAR_GAP: f32 = 8.0;
    pub const BAR_BUTTON_HEIGHT: f32 = 34.0;
    pub const PHONE_TOUCH_TARGET: f32 = 44.0;
    pub const BAR_BUTTON_PAD_X: f32 = 14.0;
    pub const BAR_BUTTON_MIN_WIDTH: f32 = 44.0;
    pub const GRID_PAD_DESKTOP: f32 = 24.0;
    pub const GRID_PAD_PHONE: f32 = 12.0;
    pub const GRID_GAP_DESKTOP: f32 = 18.0;
    pub const GRID_GAP_PHONE: f32 = 12.0;
    pub const MIN_CELL_DESKTOP: f32 = 216.0;
    pub const MIN_CELL_PHONE: f32 = 156.0;
    pub const DESKTOP_MIN_COLUMNS: usize = 2;
    pub const DESKTOP_MAX_COLUMNS: usize = 8;
    pub const PHONE_PORTRAIT_COLUMNS: usize = 2;
    pub const PHONE_LANDSCAPE_MIN_COLUMNS: usize = 3;
    pub const PHONE_LANDSCAPE_MAX_COLUMNS: usize = 4;
    pub const PREVIEW_ASPECT_HEIGHT_RATIO: f32 = 0.75;
    pub const CAPTION_HEIGHT_DESKTOP: f32 = 46.0;
    pub const CAPTION_HEIGHT_PHONE: f32 = 58.0;
    pub const CAPTION_GAP: f32 = 8.0;
    pub const TILE_HOVER_TINT: f32 = 0.06;
    pub const TILE_PRESS_TINT: f32 = 0.12;
    pub const PILL_RADIUS: f32 = 999.0;
    pub const PILL_HEIGHT: f32 = 22.0;
    pub const PILL_PAD_X: f32 = 8.0;
    pub const PILL_INSET: f32 = 8.0;
    pub const PILL_GAP: f32 = 6.0;
    pub const CHECK_SIZE: f32 = 24.0;
    pub const CLOUD_ICON_SIZE: f32 = 18.0;
    pub const STACK_SHEET_RISE: f32 = 6.0;
    pub const STACK_SHEET_INSET: f32 = 8.0;
    pub const STACK_FRONT_SCALE: f32 = 0.9;
    pub const STACK_TILT_DEGREES: f32 = 5.0;
    pub const STACK_TILT_VARIATION: f32 = 0.2;
    pub const STACK_CARD_SHIFT: f32 = 3.0;
    pub const DRAG_GHOST_SCALE: f32 = 0.9;
    pub const DRAG_GHOST_OPACITY: f32 = 0.85;
    pub const BANNER_HEIGHT: f32 = 44.0;
    pub const BANNER_PAD_X: f32 = 16.0;
    pub const BANNER_GAP: f32 = 10.0;
    pub const TRASH_NOTE_HEIGHT: f32 = 34.0;
    pub const EMPTY_MARK_SIZE: f32 = 112.0;
    pub const EMPTY_GAP: f32 = 16.0;
    pub const EMPTY_BUTTON_HEIGHT: f32 = 40.0;
    pub const EMPTY_BUTTON_WIDTH: f32 = 184.0;
    pub const RENAME_FIELD_HEIGHT: f32 = 28.0;
    pub const RENAME_ERROR_HEIGHT: f32 = 16.0;
    pub const IMPORT_PROGRESS_HEIGHT: f32 = 46.0;
    pub const IMPORT_PROGRESS_BAR_HEIGHT: f32 = 5.0;
    pub const IMPORT_PROGRESS_BAR_MIN_WIDTH: f32 = 80.0;
    pub const IMPORT_NOTE_BADGE_SIZE: f32 = 18.0;
    pub const IMPORTABLE_ASPECT: f32 = 0.78;
    pub const IMPORTABLE_ICON_SIZE: f32 = 40.0;
}
