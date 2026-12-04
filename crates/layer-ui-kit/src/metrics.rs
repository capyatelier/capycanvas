pub mod panel {
    pub const DEFAULT_MEASURE_WIDTH: f32 = 100.0;
    pub const DEFAULT_MEASURE_INNER_MIN: f32 = 32.0;
    pub const DEFAULT_MEASURE_HEIGHT: f32 = 200.0;
    pub const SEPARATOR_STEP: f32 = 7.0;
    pub const MIN_BODY_EXTENT: f32 = 4.0;
}

pub mod adjustments {
    pub const ROW_HEIGHT: f32 = 60.0;
    pub const MEASURE_UNIT: f32 = 64.0;
    pub const MIN_BODY_WIDTH: f32 = 32.0;
    pub const MIN_BODY_HEIGHT: f32 = 40.0;
    pub const MIN_HEADER_WIDTH: f32 = 20.0;
    pub const MIN_DROPDOWN_WIDTH: f32 = 40.0;
    pub const MIN_LIST_HEIGHT: f32 = 20.0;
}

pub mod brushes {
    pub const GROUP_CHIP_TARGET_WIDTH: f32 = 84.0;
    pub const ROW_GAP: f32 = 2.0;
    pub const MIN_BODY_SIZE: f32 = 24.0;
    pub const MIN_VIEWPORT_SIZE: f32 = 16.0;
    pub const SEPARATOR_MIN_WIDTH: f32 = 4.0;
}

pub mod bubble {
    pub const FALLBACK_CENTER: [f32; 2] = [120.0, 120.0];
}

pub mod color {
    pub const MIN_MEASURE_WIDTH: f32 = 128.0;
    pub const MEASURE_EXTRA_HEIGHT: f32 = 14.0;
    pub const MIN_BODY_SIZE: f32 = 48.0;
    pub const FALLBACK_MIN_SIZE: f32 = 128.0;
    pub const FALLBACK_MAX_SIZE: f32 = 260.0;
    pub const HDR_CAPTION_GAP: f32 = 3.0;
    pub const HDR_CAPTION_MIN_FONT: f32 = 9.0;
    pub const READOUT_MAX_WIDTH: f32 = 140.0;
}

pub mod dialog {
    pub const CLOSE_CONFIRM_CARD_WIDTH: f32 = 420.0;
    pub const CLOSE_CONFIRM_BTN_GAP: f32 = 8.0;
    pub const RECOVERY_CARD_WIDTH: f32 = 400.0;
    pub const RECOVERY_BTN_GAP: f32 = 10.0;
}

pub mod drawer {
    pub const VIEWPORT_RESERVE_HEIGHT: f32 = 96.0;
    pub const MIN_MAX_HEIGHT: f32 = 160.0;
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
    pub const WINDOW_CONTROL_ICON_SMALL: f32 = 16.0;
    pub const WINDOW_CONTROL_ICON_MEDIUM: f32 = 20.0;
    pub const WINDOW_CONTROL_ICON_LARGE: f32 = 24.0;
    pub const FALLBACK_MIN_WIDTH: f32 = 64.0;
    pub const WORKSPACE_ITEM_PAD: f32 = 18.0;
    pub const WORKSPACE_ITEM_MIN_WIDTH: f32 = 48.0;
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
    pub const CHART_MIN_HEIGHT: f32 = 48.0;
    pub const CHART_MAX_HEIGHT: f32 = 160.0;
    pub const TOGGLE_WIDTH: f32 = 28.0;
    pub const MEASURE_LOG_ROW_HEIGHT: f32 = 24.0;
    pub const MEASURE_GAP_COUNT: f32 = 5.0;
    pub const MIN_BODY_WIDTH: f32 = 32.0;
    pub const MIN_BODY_HEIGHT: f32 = 64.0;
    pub const MIN_CONTENT_WIDTH: f32 = 24.0;
    pub const MIN_DROPDOWN_WIDTH: f32 = 32.0;
    pub const FOOTER_LOG_RESERVE: f32 = 22.0;
    pub const LOG_LABEL_OFFSET: f32 = 22.0;
    pub const LOG_LABEL_MIN_WIDTH: f32 = 16.0;
    pub const LOG_ROW_STEP: f32 = 24.0;
    pub const STATUS_MIN_WIDTH: f32 = 20.0;
}

pub mod layers {
    use layer_ui::PANEL_CONTROL_METRICS;

    pub const HEADER_HEIGHT: f32 = 56.0;
    pub const FOOTER_HEIGHT: f32 = 28.0;
    pub const HEADER_ROW1_HEIGHT: f32 = 28.0;
    pub const THUMB_SIZE: f32 = 30.0;
    pub const MASK_WIDTH: f32 = 26.0;
    pub const PAPER_SIZE: f32 = 28.0;
    pub const ACTION_BTN_SIZE: f32 = PANEL_CONTROL_METRICS.control_height;
    pub const INDENT_STEP: f32 = 12.0;
    pub const INDENT_MAX: f32 = 48.0;
    pub const DEPTH_STEP: f32 = 8.0;
    pub const DEPTH_MAX: f32 = 24.0;
    pub const SWIPE_ACTION_WIDTH: f32 = PANEL_CONTROL_METRICS.layer_swipe_action_width;
    pub const SWIPE_REVEAL_WIDTH: f32 = PANEL_CONTROL_METRICS.layer_swipe_action_width * 2.0;
    pub const RENAME_BOX_HEIGHT: f32 = PANEL_CONTROL_METRICS.control_height;
    pub const RENAME_BOX_MIN_HEIGHT: f32 = 18.0;
    pub const RENAME_FONT_SIZE: f32 = crate::theme::UI_FONT_PX;
    pub const BLEND_MIN_WIDTH: f32 = 52.0;
    pub const BLEND_MAX_WIDTH: f32 = 140.0;
    pub const TOGGLE_MIN_SIZE: f32 = 20.0;
    pub const TOGGLE_MAX_SIZE: f32 = PANEL_CONTROL_METRICS.control_height;
    pub const THUMB_TAP_ZONE_WIDTH: f32 = 44.0;
    pub const MEASURE_EXTRA_HEIGHT: f32 = 16.0;
    pub const MIN_BODY_WIDTH: f32 = 32.0;
    pub const MIN_BODY_HEIGHT: f32 = 48.0;
    pub const HEADER_MIN_WIDTH: f32 = 20.0;
    pub const FOOTER_SHOW_MIN_LIST_HEIGHT: f32 = 52.0;
    pub const LIST_MIN_HEIGHT: f32 = 24.0;
    pub const ROW_MIN_WIDTH: f32 = 32.0;
    pub const DROP_INDICATOR_HEIGHT: f32 = 3.0;
    pub const OPACITY_SLIDER_MIN_WIDTH: f32 = 36.0;
    pub const HEADER_ROW2_GAP: f32 = 3.0;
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
    pub const CAMERA_BADGE_WIDTH: f32 = 96.0;
    pub const CAMERA_BADGE_HEIGHT: f32 = 24.0;
    pub const CAMERA_BADGE_STATUS_MIN_WIDTH: f32 = 48.0;
    pub const CAMERA_BADGE_STATUS_MIN_HEIGHT: f32 = 16.0;
    pub const CAMERA_BADGE_STATUS_INSET_X: f32 = 4.0;
    pub const CAMERA_BADGE_STATUS_INSET_Y: f32 = 2.0;
    pub const CAMERA_BADGE_VIEWPORT_INSET: f32 = 8.0;
    pub const DIVIDER_TARGET_MIN_WIDTH: f32 = 6.0;
}

pub mod palettes {
    pub const MEASURE_VISIBLE_ROWS: f32 = 4.0;
    pub const MEASURE_SWATCH_GAP: f32 = 4.0;
    pub const MEASURE_CHROME_EXTRA: f32 = 28.0;
    pub const MIN_BODY_WIDTH: f32 = 32.0;
    pub const MIN_BODY_HEIGHT: f32 = 48.0;
    pub const MIN_INNER_WIDTH: f32 = 24.0;
    pub const SELECTOR_WIDTH_RATIO: f32 = 0.48;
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
    pub const MIN_BODY_SIZE: f32 = 48.0;
    pub const MIN_AVAIL_WIDTH: f32 = 32.0;
}

pub mod properties {
    pub const NUMBER_ROW_HEIGHT: f32 = 44.0;
    pub const NUMBER_MEASURE_HEIGHT: f32 = 46.0;
    pub const CURVE_PLOT_HEIGHT: f32 = 124.0;
    pub const CURVE_ROW_HEIGHT: f32 = 152.0;
    pub const CURVE_MEASURE_HEIGHT: f32 = 160.0;
    pub const GRADIENT_BAR_HEIGHT: f32 = 28.0;
    pub const GRADIENT_ROW_HEIGHT: f32 = 68.0;
    pub const GRADIENT_MEASURE_HEIGHT: f32 = 72.0;
    pub const SECTION_HEIGHT: f32 = 20.0;
    pub const SWATCH_WIDTH: f32 = 36.0;
    pub const MEASURE_TITLE_HEIGHT: f32 = 22.0;
    pub const MIN_BODY_SIZE: f32 = 32.0;
    pub const MIN_VIEWPORT_SIZE: f32 = 16.0;
    pub const TITLE_ROW_HEIGHT: f32 = 24.0;
    pub const CONTENT_BOTTOM_PAD: f32 = 12.0;
    pub const ADD_FILTER_WIDTH_RATIO: f32 = 0.56;
    pub const ADD_FILTER_MIN_WIDTH: f32 = 84.0;
    pub const ADD_FILTER_MAX_WIDTH: f32 = 148.0;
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
    pub const CHOICE_LABEL_RATIO: f32 = 0.42;
    pub const CHOICE_LABEL_MIN_WIDTH: f32 = 48.0;
    pub const CHOICE_LABEL_MAX_WIDTH: f32 = 108.0;
    pub const CHOICE_MENU_MIN_WIDTH: f32 = 40.0;
    pub const COLOR_TRAIL_RESERVE: f32 = 48.0;
    pub const COLOR_LABEL_MIN_WIDTH: f32 = 24.0;
    pub const GRADIENT_LABEL_GAP: f32 = 14.0;
}

pub mod sizes {
    pub const TILE_HEIGHT: f32 = 44.0;
    pub const SLIDER_HEIGHT: f32 = 48.0;
    pub const GRID_TOP_GAP: f32 = 10.0;
    pub const MEASURE_GAP: f32 = 12.0;
    pub const MIN_BODY_SIZE: f32 = 24.0;
    pub const MIN_VIEWPORT_SIZE: f32 = 16.0;
    pub const MIN_CELL_WIDTH: f32 = 28.0;
}

pub mod slider {
    pub const LABELED_MIN_WIDTH: f32 = 24.0;
    pub const LABELED_MIN_HEIGHT: f32 = 18.0;
    pub const COMPACT_MIN_WIDTH: f32 = 24.0;
    pub const COMPACT_MIN_HEIGHT: f32 = 14.0;
}

pub mod stats {
    pub const CONTENT_HEIGHT: f32 = 260.0;
    pub const PLOT_HEIGHT: f32 = 46.0;
    pub const ROW_HEIGHT: f32 = 22.0;
    pub const MEM_BAR_HEIGHT: f32 = 12.0;
    pub const MEASURE_METRICS_HEIGHT: f32 = 72.0;
    pub const MEASURE_PLOT_HEIGHT: f32 = 54.0;
    pub const MEASURE_MEMORY_HEIGHT: f32 = 96.0;
    pub const MEASURE_FOOTER_EXTRA: f32 = 24.0;
    pub const MIN_BODY_WIDTH: f32 = 32.0;
    pub const MIN_BODY_HEIGHT: f32 = 48.0;
    pub const MIN_VIEWPORT_SIZE: f32 = 20.0;
    pub const REC_LABEL_MIN_WIDTH: f32 = 12.0;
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
    pub const GRADIENT_HEIGHT: f32 = 36.0;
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
    pub const OPTION_LABEL_CHAR_WIDTH: f32 = 6.8;
    pub const OPTION_LABEL_PAD_MEASURE: f32 = 8.0;
    pub const OPTION_LABEL_MIN_MEASURE: f32 = 36.0;
    pub const OPTION_LABEL_MAX_MEASURE: f32 = 96.0;
    pub const OPTION_ICON_ONLY_LABEL_WIDTH: f32 = 22.0;
    pub const OPTION_SLIDER_WIDTH: f32 = 92.0;
    pub const OPTION_COMPACT_WIDTH: f32 = 48.0;
    pub const OPTION_VALUE_RESERVE: f32 = 44.0;
    pub const OPTION_SEG_ITEM_WIDTH: f32 = 28.0;
    pub const OPTION_SEG_PAD: f32 = 8.0;
    pub const OPTION_DROPDOWN_WIDTH: f32 = 104.0;
    pub const OPTION_ACTION_CHAR_WIDTH: f32 = 6.5;
    pub const OPTION_ACTION_PAD: f32 = 24.0;
    pub const OPTION_ACTION_MAX_WIDTH: f32 = 116.0;
    pub const OPTION_FALLBACK_WIDTH: f32 = 96.0;
    pub const OPTION_LABEL_PAD_PAINT: f32 = 4.0;
    pub const OPTION_LABEL_MIN_PAINT: f32 = 32.0;
    pub const OPTION_LABEL_MAX_RATIO: f32 = 0.4;
    pub const OPTION_TRACK_MIN_WIDTH: f32 = 24.0;
    pub const OPTION_SEG_MIN_SIZE: f32 = 20.0;
    pub const OPTION_BTN_MIN_HEIGHT: f32 = 22.0;
    pub const OPTION_BTN_TEXT_MIN_WIDTH: f32 = 8.0;
}

pub mod workspace {
    pub const FLOATING_MIN_HEIGHT: f32 = 80.0;
    pub const TAB_GRIP_MIN_WIDTH: f32 = 24.0;
    pub const TAB_CLIP_MIN_WIDTH: f32 = 32.0;
    pub const TAB_A11Y_BAR_HEIGHT: f32 = 28.0;
    pub const TAB_LABEL_EXTRA_PAD: f32 = 34.0;
}
