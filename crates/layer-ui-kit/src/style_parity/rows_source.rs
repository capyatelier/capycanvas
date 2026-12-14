use ctk::{DialogCatalog, Interaction, ScrollbarCatalog, SliderCatalog, SurfaceCatalog, SurfaceTone, TabBarCatalog};
use ctk_scene::{Color, ShapeKind};
use layer_ui::UI_TEXT_PX;

use super::{Have, OWNER_SOFT_KNOB, OWNER_SQUIRCLE, Row, c, fit, n, s};
use crate::metrics::layers as lm;
use crate::theme::{CapyClass, CapySlider};

pub(super) fn all() -> Vec<Row> {
    let mut rows = Vec::new();
    rows.extend(header());
    rows.extend(bubbles());
    rows.extend(layers());
    rows.extend(numbers());
    rows.extend(scrollbars());
    rows.extend(forms());
    rows.extend(typography());
    rows.extend(palette());
    rows.extend(super::rows_areas::all());
    rows.extend(super::rows_closing::all());
    rows.extend(super::rows_layout::all());
    rows
}

fn header() -> Vec<Row> {
    const H: &str = "components/header.rs";
    vec![
        row!("header.tool.size", ".window-bar windowcontrols button / .zen-capy min-width 36px (TILE_SIZE)", |_d| n(36.0), |d| n(d.theme.metrics.tile_size)),
        src!("header.tool.radius", ".window-bar .header-tool border-radius var(--header-radius) calc(18px*fit)", |_d| n(fit(18.0)), H, "let r = spec.rect.height * 0.5;", |d| n(fit(d.theme.metrics.tile_size * 0.5))),
        src!("header.tool.disabled.alpha", "button:disabled filter opacity(--disabled-opacity 50%)", |_d| n(0.5), H, "c.text.with_alpha(theme.metrics.field.disabled_opacity)", |d| n(d.theme.metrics.field.disabled_opacity)),
        src!("header.tool.unavailable.alpha", "button.flat.unavailable-tool > * color alpha(currentColor,.3)", |_d| n(0.3), "components/controls.rs", "pub const UNAVAILABLE_TOOL_ALPHA: f32 = 0.30;", |_d| n(0.30)),
        src!("header.title.weight", ".document-title font-weight 600", |_d| n(600.0), H, "let style = TypeStyle { weight: 600.0, ..m.typography.body };", |_d| n(600.0)),
        row!("header.title.pad_x", ".document-title padding 6px 8px / .header-clock padding 0 8px", |_d| n(8.0), |d| n(d.theme.metrics.header_title_pad * 0.5)),
        src!("header.tab.radius", ".document-tab border-radius var(--header-radius) calc(18px*fit)", |_d| n(fit(18.0)), H, "let pill_r = rect.height * 0.5;", |d| n(fit(d.theme.metrics.tile_size * 0.5))),
        src!("header.tab.close.size", ".document-tab button.document-tab-close min-width 24px", |_d| n(24.0), H, "const TAB_CLOSE_SIZE: f32 = 24.0;", |_d| n(24.0)),
        src!("header.tab.divider.ratio", ".document-tab + .document-tab background-size 1px 80%", |_d| n(0.8), H, "const TAB_DIVIDER_HEIGHT_RATIO: f32 = 0.80;", |_d| n(0.80)),
        src!("header.canvasbar.height", ".dock-panel.canvas-action-bar button min-height 36px / .canvas-notice min-height 36px", |_d| n(36.0), H, "const CANVAS_BAR_HEIGHT: f32 = 36.0;", |_d| n(36.0)),
        src!("header.canvasbar.clearance", ".canvas-action-bar button.text-tile margin 5px", |_d| n(5.0), H, "const CANVAS_BAR_CLEARANCE: f32 = 5.0;", |_d| n(5.0)),
        src!("header.canvasbar.text_pad", ".dock-panel.canvas-action-bar button.text-tile padding 0 10px", |_d| n(10.0), H, "const CANVAS_BAR_TEXT_PAD_X: f32 = 10.0;", |_d| n(10.0)),
        src!("header.canvasbar.caption.leading", ".canvas-action-bar-label padding 0 8px 0 12px", |_d| n(12.0), H, "const CANVAS_BAR_CAPTION_LEADING: f32 = 12.0;", |_d| n(12.0)),
        src!("header.canvasbar.caption.trailing", ".canvas-action-bar-label padding 0 8px 0 12px", |_d| n(8.0), H, "const CANVAS_BAR_CAPTION_TRAILING: f32 = 8.0;", |_d| n(8.0)),
        src!("header.canvasbar.caption.alpha", ".canvas-action-bar-label opacity .8", |_d| n(0.8), H, "const CAPTION_ALPHA: f32 = 0.80;", |_d| n(0.80)),
        src!("header.notice.pad_y", ".canvas-notice .canvas-action-bar-label padding-top/bottom 6px", |_d| n(6.0), H, "const NOTICE_PAD_Y: f32 = 6.0;", |_d| n(6.0)),
        src!("header.notice.pad_x", ".canvas-notice.text-only .canvas-action-bar-label padding-right 12px", |_d| n(12.0), H, "const NOTICE_PAD_X: f32 = 12.0;", |_d| n(12.0)),
        row!("header.canvasbar.item.hover.fill", ".canvas-action-bar button:hover:not(:active) image(alpha(window-fg,.08))", |d| c(d.fg(0.08)), |d| c(crate::components::header::bar_button_fill(&d.theme, false, false, Interaction::HOVER))),
        row!("header.canvasbar.item.checked.fill", ".canvas-action-bar button:checked background var(--glass-selection)", |d| c(d.glass(d.pal.glass.selection)), |d| c(crate::components::header::bar_button_fill(&d.theme, false, true, Interaction::SELECTED))),
        row!("header.status.radius", ".status-bubble border-radius calc(12px*fit)", |_d| n(fit(12.0)), |d| n(fit(d.theme.metrics.status_radius))),
        src!("header.status.pad_x", ".status-bubble padding 3px 10px", |_d| n(10.0), "components/surface.rs", "const STATUS_PILL_PAD_X: f32 = 10.0;", |_d| n(10.0)),
        src!("header.status.pad_y", ".status-bubble padding 3px 10px", |_d| n(3.0), "components/surface.rs", "const STATUS_PILL_PAD_Y: f32 = 3.0;", |_d| n(3.0)),
        src!("header.grip.alpha", ".dock-panel .panel-grip color alpha(currentColor,.65)", |_d| n(0.65), "components/surface.rs", "pub const TAB_GRIP_ALPHA: f32 = 0.65;", |_d| n(0.65)),
        row!("header.tile.gap", "toolbar tiles abut at layer_ui TILE_GAP", |_d| n(layer_ui::TILE_GAP), |d| n(d.theme.metrics.tile_gap)),
        row!("header.control.height", "--panel-control-height 26", |_d| n(layer_ui::PANEL_CONTROL_METRICS.control_height), |d| n(d.theme.metrics.control_height)),
        row!("header.icon.dockpanel", ".dock-panel image -gtk-icon-size 14px", |_d| n(14.0), |d| n(d.theme.metrics.icon.sm)),
        row!("header.icon.toolbar", ".toolbar-controls image / .canvas-action-bar image -gtk-icon-size 16px", |_d| n(16.0), |d| n(d.theme.metrics.icon.md)),
    ]
}

fn bubbles() -> Vec<Row> {
    const B: &str = "components/bubble.rs";
    vec![
        src!("bubble.face.hover", ".tool-bubble.hovered background-image alpha(window-fg,.07)", |_d| n(0.07), B, "theme.state_tint(face_style.tint, face_state, 0.07, 0.14)", |_d| n(0.07)),
        src!("bubble.face.press", ".tool-bubble.pressed background-image alpha(window-fg,.14)", |_d| n(0.14), B, "theme.state_tint(face_style.tint, face_state, 0.07, 0.14)", |_d| n(0.14)),
        src!("bubble.readout.pad_x", ".bubble-readout padding 2px 7px", |_d| n(7.0), B, "const READOUT_PAD_X: f32 = 7.0;", |_d| n(7.0)),
        src!("bubble.readout.pad_y", ".bubble-readout padding 2px 7px", |_d| n(2.0), B, "const READOUT_PAD_Y: f32 = 2.0;", |_d| n(2.0)),
        src!("bubble.count.height", ".bubble-count min-height 22px", |_d| n(22.0), B, "const COUNT_BADGE_HEIGHT: f32 = 22.0;", |_d| n(22.0)),
        src!("bubble.thumbnail.radius", ".bubble-thumbnail border-radius calc(13px*fit)", |_d| n(fit(13.0)), B, "const LAYER_THUMBNAIL_RADIUS: f32 = 13.0;", |_d| n(fit(13.0))),
        src!("bubble.brushname.alpha", ".bubble-brush-name opacity .8", |_d| n(0.8), B, "const BRUSH_NAME_ALPHA: f32 = 0.8;", |_d| n(0.8)),
        row!("bubble.tag.radius", ".bubble-tag border-radius 9px", |_d| n(9.0), |d| n(d.theme.metrics.bubble_tag_radius)),
        row!("bubble.layers.radius", ".tool-bubble.squircle-bubble border-radius calc(20px*fit)", |_d| n(fit(20.0)), |d| n(fit(d.theme.metrics.bubble_layers_radius))),
        row!("bubble.readout.fill", "window.glass .bubble-readout background-color var(--glass-panel)", |d| c(d.glass(d.pal.glass.panel)), |d| c(d.theme.surface_style(crate::theme::CapySurface::BubbleReadout, SurfaceTone::Glass).tint)),
        row!("bubble.thumbnail.fill", ".bubble-thumbnail background-color white", |_d| c(Color::WHITE), |d| c(d.theme.palette.layer_thumb_backdrop)),
        row!("bubble.thumbnail.ring", ".bubble-thumbnail box-shadow 0 0 0 1px alpha(gray,.28)", |_d| c(Color::rgba(0.5, 0.5, 0.5, 0.28)), |d| c(d.theme.palette.thumbnail_ring)),
        row!("bubble.swatch.ring", ".swatch-selector button box-shadow inset 0 0 0 1px alpha(window-fg,.15)", |_d| n(0.15), |d| n(d.theme.metrics.form.swatch_ring_opacity)),
        row!("bubble.swatch.fill", ".swatch-selector button background-color alpha(window-fg,.1)", |_d| n(0.1), |d| n(d.theme.metrics.form.swatch_empty_opacity)),
        row!("bubble.swatch.size", ".swatch-selector button min-width 32px", |_d| n(32.0), |d| n(d.theme.metrics.form.swatch_size[1])),
        row!("bubble.swatch.size.inline", ".swatch-selector.inline button min-width 28px", |_d| n(28.0), |d| n(d.theme.metrics.form.swatch_size[0])),
        row!("bubble.swatch.outline", ".swatch-selector button:checked outline 2px solid window-fg offset 2px", |_d| n(2.0), |d| n(d.theme.metrics.form.swatch_outline[0])),
        row!("bubble.swatch.outline.offset", ".swatch-selector button:checked outline-offset 2px", |_d| n(2.0), |d| n(d.theme.metrics.form.swatch_outline[1])),
    ]
}

fn layers() -> Vec<Row> {
    const L: &str = "components/layer_row.rs";
    vec![
        row!("layers.row.height", ".layer-row min-height 36px + padding 2px*2", |_d| n(40.0), |d| n(d.theme.metrics.layer_row_height)),
        src!("layers.row.selected.fill", ".layer-row.selected background var(--glass-selection)", |d| c(d.glass(d.pal.glass.selection)), L, "theme.state_tint(c.selection, state, 0.0, press)", |d| c(d.theme.palette.selection)),
        src!("layers.row.selected.hover.fill", ".layer-row.selected has no hover rule (selected fill unchanged)", |d| c(d.glass(d.pal.glass.selection)), L, "theme.state_tint(c.selection, state, 0.0, press)", |d| c(d.theme.state_tint(d.theme.palette.selection, Interaction::HOVER | Interaction::SELECTED, 0.0, crate::theme::LIST_ROW_TINT[1]))),
        src!("layers.row.hover.fill", "listview > row.activatable:hover color-mix(currentColor 4%) (.layer-list ListView items)", |d| c(d.fg(0.04)), L, "c.text.with_alpha(hover)", |d| c(d.text().with_alpha(crate::theme::LIST_ROW_TINT[0]))),
        src!("layers.row.press.fill", "listview > row.activatable:active color-mix(currentColor 8%) (.layer-list ListView items)", |d| c(d.fg(0.08)), L, "c.text.with_alpha(press)", |d| c(d.text().with_alpha(crate::theme::LIST_ROW_TINT[1]))),
        row!("layers.thumb.size", ".layers-panel button.layer-thumbnail min-width 28px + border 1px*2", |_d| n(30.0), |_d| n(lm::THUMB_SIZE)),
        row!("layers.thumb.radius", ".layer-thumbnail border-radius calc(15px*fit)", |_d| n(fit(15.0)), |_d| n(fit(lm::THUMB_RADIUS))),
        row!("layers.thumb.picture.radius", ".layer-thumbnail picture border-radius calc(14px*fit)", |_d| n(fit(14.0)), |_d| n(fit(lm::THUMB_PICTURE_RADIUS))),
        src!("layers.thumb.border.alpha", ".layers-panel button.layer-thumbnail border 1px alpha(window-fg,.10)", |_d| n(0.10), L, "theme.palette.text.with_alpha(0.10) };", |_d| n(0.10)),
        src!("layers.thumb.editing.width", ".layer-editing outline 3px solid accent", |_d| n(3.0), L, ".stroke(accent.with_alpha(accent.0[3] * progress), 3.0 * progress, 4.0 - 6.0 * progress, StrokeAlign::Outside)", |_d| n(3.0)),
        src!("layers.thumb.editing.offset", ".layer-editing outline-offset -2px", |_d| n(-2.0), L, "4.0 - 6.0 * progress", |_d| n(-2.0)),
        src!("layers.thumb.hover", ".layers-panel button.layer-thumbnail:hover image(alpha(window-fg,.08))", |_d| n(0.08), L, "else if state.is_hovered() { 0.08 }", |_d| n(0.08)),
        src!("layers.thumb.press", ".layers-panel button.layer-thumbnail:active image(alpha(window-fg,.16))", |_d| n(0.16), L, "else if state.is_pressed() { 0.16 }", |_d| n(0.16)),
        src!("layers.drop.line.height", ".layer-drop-before box-shadow inset 0 2px accent", |_d| n(2.0), L, "Rect::new(row_rect.x, row_rect.y, row_rect.width, 2.0)", |_d| n(2.0)),
        src!("layers.drop.into.fill", ".layer-drop-into box-shadow inset 0 0 0 2px accent (no fill)", |_d| n(0.0), L, ".stroke(accent, 2.0, 0.0, StrokeAlign::Inside)", |_d| n(0.0)),
        src!("layers.drop.attach.fill", ".layer-drop-attach box-shadow inset 0 0 0 2px accent (no fill)", |_d| n(0.0), L, ".stroke(accent, 2.0, 0.0, StrokeAlign::Inside)", |_d| n(0.0)),
        src!("layers.drop.ring.width", ".layer-drop-into box-shadow inset 0 0 0 2px", |_d| n(2.0), L, ".stroke(accent, 2.0, 0.0, StrokeAlign::Inside)", |_d| n(2.0)),
        src!("layers.badge.radius", ".layer-type-symbol border-radius 2px", |_d| n(2.0), L, "ctx.declare(badge).fill(c.text_input_fill).radii(Radii::uniform(2.0))", |_d| n(2.0)),
        row!("layers.badge.fill", ".layer-type-symbol background var(--input-bg)", |d| c(d.hex(d.pal.input)), |d| c(d.theme.palette.text_input_fill)),
        row!("layers.swipe.delete.fill", ".layer-swipe-actions button.layer-swipe-delete background #c01c28", |_d| c(Color::from_rgb_u8([0xc0, 0x1c, 0x28], 1.0)), |d| c(d.theme.palette.swipe_destructive_fill)),
        src!("layers.swipe.neutral.fill", ".layer-swipe-actions button background mix(@window_bg_color,@window_fg_color,.16)", |d| c(d.mix(d.adw_window_bg(), d.native_fg(), 0.16)), "components/swipe.rs", "SwipeTone::Neutral => (mix(c.swipe_ground, c.view_foreground, 0.16), c.text)", |d| c(d.mix(d.theme.palette.swipe_ground, d.theme.palette.view_foreground, 0.16))),
        src!("layers.swipe.strong.fill", ".layer-swipe-duplicate background mix(@window_bg_color,@window_fg_color,.24)", |d| c(d.mix(d.adw_window_bg(), d.native_fg(), 0.24)), "components/swipe.rs", "SwipeTone::Strong => (mix(c.swipe_ground, c.view_foreground, 0.24), c.text)", |d| c(d.mix(d.theme.palette.swipe_ground, d.theme.palette.view_foreground, 0.24))),
        row!("layers.swipe.width", "layer swipe action width (layer_ui constant read by both hosts)", |_d| n(72.0), |_d| n(lm::SWIPE_ACTION_WIDTH)),
        row!("layers.rename.height", ".layer-name-entry min-height var(--panel-control-height)", |_d| n(26.0), |_d| n(lm::RENAME_BOX_HEIGHT)),
        row!("layers.action.size", ".layers-panel button.layer-icon min-width var(--panel-control-height)", |_d| n(26.0), |_d| n(lm::ACTION_BTN_SIZE)),
        src!("layers.addpaper.hover", ".layer-row#layer-add-paper inside the ListView row: row.activatable:hover 4%", |d| c(d.fg(0.04)), L, "c.text.with_alpha(hover)", |d| c(d.text().with_alpha(crate::theme::LIST_ROW_TINT[0]))),
        src!("layers.addpaper.press", ".layer-row#layer-add-paper inside the ListView row: row.activatable:active 8%", |d| c(d.fg(0.08)), L, "c.text.with_alpha(press)", |d| c(d.text().with_alpha(crate::theme::LIST_ROW_TINT[1]))),
    ]
}

fn numbers() -> Vec<Row> {
    const N: &str = "components/brush_slider.rs";
    vec![
        row!("number.header.height", ".number-panel .number-header min-height var(--panel-control-height)", |_d| n(26.0), |_d| n(crate::components::number_row::NUMBER_HEADER_HEIGHT)),
        row!("number.track.right_inset", ".number-panel .number-track margin 76px right", |_d| n(76.0), |_d| n(crate::components::number_row::NUMBER_TRACK_RIGHT_INSET)),
        row!("number.slider.track.height", ".number-control scale trough min-height 4px", |_d| n(4.0), |d| n(d.theme.slider_style(CapySlider::Labeled, SurfaceTone::Glass, Interaction::NONE).track_height)),
        row!("number.slider.track.fill", ".number-control scale trough background var(--input-bg)", |d| c(d.hex(d.pal.input)), |d| c(d.theme.slider_style(CapySlider::Labeled, SurfaceTone::Glass, Interaction::NONE).track_fill)),
        row!("number.slider.filled", ".dock-panel .number-control scale highlight background mix(var(--panel-bg),var(--window-fg-color),.5)", |d| c(d.mix(d.hex(d.pal.panel), d.text(), 0.5)), |d| c(d.theme.slider_style(CapySlider::Labeled, SurfaceTone::Glass, Interaction::NONE).track_filled)),
        row!("number.slider.thumb", ".dock-panel .number-control scale slider opacity 0 (no thumb)", |_d| n(0.0), |d| n(d.theme.slider_style(CapySlider::Labeled, SurfaceTone::Glass, Interaction::NONE).thumb_diameter)),
        row!("number.slider.disabled.filled", "scale:disabled filter opacity(50%) over highlight", |d| c(d.mix(d.hex(d.pal.panel), d.text(), 0.5).with_alpha(0.5)), |d| c(d.theme.slider_style(CapySlider::Labeled, SurfaceTone::Glass, Interaction::DISABLED).track_filled)),
        src!("number.brush.unit.alpha", ".toolbar-component .slider-unit opacity .65", |_d| n(0.65), N, "const UNIT_ALPHA: f32 = 0.65;", |_d| n(0.65)),
        src!("number.brush.title.ratio", ".toolbar-component .slider-value-title font-size calc(ui*.75)", |_d| n(0.75), N, "const TITLE_FONT_RATIO: f32 = 0.75;", |_d| n(0.75)),
        src!("number.brush.thumb.border.alpha", ".brush-track slider border 1px alpha(currentColor,.6)", |_d| n(0.6), N, "const THUMB_BORDER_ALPHA: f32 = 0.6;", |_d| n(0.6)),
        src!("number.brush.disabled.alpha", "scale:disabled filter opacity(--disabled-opacity 50%)", |_d| n(0.5), N, "let alpha_mul = if disabled { m.form.disabled_opacity } else { 1.0 };", |d| n(d.theme.metrics.form.disabled_opacity)),
        deliberate!("number.brush.thumb.radius", ".brush-track slider border-radius var(--slider-radius)", |_d| n(layer_ui::TOOLBAR_SLIDER_PAINT.radius), OWNER_SOFT_KNOB, |_d| n(layer_ui::TOOLBAR_SLIDER_PAINT.thumb[0] * 0.5)),
        deliberate!("number.brush.thumb.shape", ".brush-track slider squircle corners", |_d| s(ShapeKind::Squircle), OWNER_SOFT_KNOB, |_d| s(ShapeKind::Circle)),
        row!("number.panel.trough.dialog", "window.capy-workspace dialog .number-panel.number-control scale trough background var(--panel-bg)", |d| c(d.hex(d.pal.panel)), |d| c(d.theme.slider_style(CapySlider::Dialog, SurfaceTone::Glass, Interaction::NONE).track_fill)),
        row!("number.preference.trough", ".number-preference scale trough background var(--capy-preference-trough)", |d| c(d.glass(d.pal.controls.preference_trough)), |d| c(d.theme.slider_style(CapySlider::Preference, SurfaceTone::Glass, Interaction::NONE).track_fill)),
        row!("number.brushsettings.trough", "#brush-settings-form .number-control scale trough background alpha(window-fg,.12)", |d| c(d.fg(0.12)), |d| c(d.theme.slider_style(CapySlider::BrushSettings, SurfaceTone::Glass, Interaction::NONE).track_fill)),
        row!("number.brushsettings.highlight", "#brush-settings-form .number-control scale highlight background alpha(window-fg,.45)", |d| c(d.fg(0.45)), |d| c(d.theme.slider_style(CapySlider::BrushSettings, SurfaceTone::Glass, Interaction::NONE).track_filled)),
        src!("number.readout.hover", "button.flat:hover color-mix(currentColor 7%) on .number-value", |_d| n(0.07), "components/number_row.rs", "theme.state_tint(Color::TRANSPARENT, state, 0.08, 0.16)", |_d| n(0.08)),
        src!("number.readout.press", "button.flat:active color-mix(currentColor 16%) on .number-value", |_d| n(0.16), "components/number_row.rs", "theme.state_tint(Color::TRANSPARENT, state, 0.08, 0.16)", |_d| n(0.16)),
        src!("number.readout.disabled.text", "button:disabled filter opacity(50%)", |d| c(d.text().with_alpha(0.5)), "components/number_row.rs", "c.text.with_alpha(c.text.0[3] * m.form.disabled_opacity)", |d| c(d.theme.palette.text.with_alpha(d.theme.palette.text.0[3] * d.theme.metrics.form.disabled_opacity))),
        src!("number.readout.pad_x", ".number-control button.number-value padding 0 6px", |_d| n(6.0), "components/number_row.rs", "pad_x: READOUT_PAD_X,", |_d| n(ctk::widget::READOUT_PAD_X)),
        row!("number.dial.size", ".number-panel .number-dial (dial square)", |_d| n(crate::components::number_row::NUMBER_DIAL_SIZE), |_d| n(crate::components::number_row::NUMBER_DIAL_SIZE)),
    ]
}

fn scrollbars() -> Vec<Row> {
    vec![
        row!("scrollbar.thickness.rest", "scrollbar.overlay-indicator:not(.hovering) slider min-width 3px", |_d| n(3.0), |d| n(d.theme.panel_scrollbar_style(CapyClass, SurfaceTone::Glass, Interaction::NONE).thickness)),
        row!("scrollbar.thickness.hover", "panel scrollbar leaves 1 px clear of the panel edge and the controls: panel inset - 2px", |_d| n(6.0), |d| n(d.theme.panel_scrollbar_style(CapyClass, SurfaceTone::Glass, Interaction::HOVER).thickness)),
        row!("scrollbar.edge.rest", "panel scrollbar centred in the panel margin: (panel inset - thickness) / 2", |_d| n(2.5), |d| n(d.theme.panel_scrollbar_style(CapyClass, SurfaceTone::Glass, Interaction::NONE).edge_inset)),
        row!("scrollbar.edge.hover", "panel scrollbar centred in the panel margin: (panel inset - thickness) / 2", |_d| n(1.0), |d| n(d.theme.panel_scrollbar_style(CapyClass, SurfaceTone::Glass, Interaction::HOVER).edge_inset)),
        row!("scrollbar.end_inset", "scrollbar > range > trough margin 9px", |_d| n(9.0), |d| n(d.theme.panel_scrollbar_style(CapyClass, SurfaceTone::Glass, Interaction::NONE).end_inset)),
        row!("scrollbar.min_length", "scrollbar.overlay-indicator.vertical slider min-height 40px", |_d| n(40.0), |d| n(d.theme.panel_scrollbar_style(CapyClass, SurfaceTone::Glass, Interaction::NONE).min_length)),
        row!("scrollbar.thumb.rest.fill", "scrollbar slider color-mix(currentColor 20%)", |d| c(d.fg(0.20)), |d| c(d.theme.panel_scrollbar_style(CapyClass, SurfaceTone::Glass, Interaction::NONE).thumb_fill)),
        row!("scrollbar.thumb.hover.fill", "scrollbar slider:hover color-mix(currentColor 40%)", |d| c(d.fg(0.40)), |d| c(d.theme.panel_scrollbar_style(CapyClass, SurfaceTone::Glass, Interaction::HOVER).thumb_fill)),
        row!("scrollbar.thumb.press.fill", "scrollbar slider:active color-mix(currentColor 60%)", |d| c(d.fg(0.60)), |d| c(d.theme.panel_scrollbar_style(CapyClass, SurfaceTone::Glass, Interaction::PRESSED).thumb_fill)),
        row!("scrollbar.track.hover.fill", "scrollbar.overlay-indicator.hovering trough color-mix(currentColor 10%)", |d| c(d.fg(0.10)), |d| c(d.theme.panel_scrollbar_style(CapyClass, SurfaceTone::Glass, Interaction::HOVER).track_fill)),
    ]
}

fn forms() -> Vec<Row> {
    const F: &str = "components/form.rs";
    vec![
        row!("form.list.radius", "list.boxed-list border-radius 12px", |_d| n(12.0), |d| n(fit(d.theme.metrics.form.list_radius))),
        deliberate!("form.list.shape", "list.boxed-list circular arc corners", |_d| s(ShapeKind::Circle), OWNER_SQUIRCLE, |d| s(d.theme.metrics.radius.corner_shape)),
        row!("form.list.row.height", "boxed-list row min-height (BOXED_LIST_METRICS 56)", |_d| n(layer_ui::BOXED_LIST_METRICS.row_height), |d| n(d.theme.metrics.boxed_list.row_height)),
        row!("form.list.separator", "list.boxed-list > row border-bottom 1px var(--card-shade-color)", |_d| n(1.0), |d| n(d.theme.metrics.boxed_list.separator)),
        row!("form.list.fill", "list.boxed-list background-color var(--card-bg-color)", |d| c(d.hex(d.pal.card)), |d| c(d.theme.palette.card)),
        row!("form.list.separator.color", "list.boxed-list > row border-bottom-color var(--line-settings-card-shade)", |d| c(d.glass(d.pal.lines.settings.card_shade)), |d| c(d.theme.palette.card_shade)),
        row!("form.list.ring", "list.boxed-list box-shadow 0 0 0 1px var(--line-settings-card-ring)", |d| c(d.glass(d.pal.lines.settings.card_ring)), |d| c(d.theme.palette.card_ring)),
        row!("form.list.shadow.near", "list.boxed-list box-shadow 0 1px 3px 1px var(--line-settings-card-shadow)", |d| c(d.glass(d.pal.lines.settings.card_shadow)), |d| c(d.theme.palette.card_shadow)),
        row!("form.list.shadow.far", "list.boxed-list box-shadow 0 2px 6px 2px var(--line-settings-card-far-shadow)", |d| c(d.glass(d.pal.lines.settings.card_far_shadow)), |d| c(d.theme.palette.card_far_shadow)),
        src!("form.row.hover", "list.boxed-list > row:not(:selected).activatable:hover color-mix(currentColor 3%)", |_d| n(0.03), F, "const ROW_HOVER: f32 = 0.03;", |_d| n(0.03)),
        src!("form.row.press", "list.boxed-list > row:not(:selected).activatable:active color-mix(currentColor 8%)", |_d| n(0.08), F, "const ROW_PRESS: f32 = 0.08;", |_d| n(0.08)),
        row!("form.nav.radius", ".navigation-sidebar > row border-radius 9px", |_d| n(9.0), |d| n(fit(d.theme.metrics.form.nav_row_radius))),
        deliberate!("form.nav.shape", ".navigation-sidebar > row circular arc corners", |_d| s(ShapeKind::Circle), OWNER_SQUIRCLE, |d| s(d.theme.metrics.radius.corner_shape)),
        row!("form.nav.height", "sidebar .navigation-sidebar > row > box min-height 36px + padding 3px*2", |_d| n(42.0), |d| n(d.theme.metrics.form.nav_row_height)),
        row!("form.nav.gap", ".navigation-sidebar > row margin-bottom 2px", |_d| n(2.0), |d| n(d.theme.metrics.form.nav_row_gap)),
        row!("form.nav.margin", ".navigation-sidebar > row margin 0 6px", |_d| n(6.0), |d| n(d.theme.metrics.form.nav_row_margin)),
        row!("form.nav.pad", "sidebar .navigation-sidebar > row > box padding 3px 14px", |_d| n(14.0), |d| n(d.theme.metrics.form.nav_row_pad)),
        src!("form.nav.hover", ".navigation-sidebar row.activatable:hover color-mix(currentColor 7%)", |_d| n(0.07), F, "const NAV_HOVER: f32 = 0.07;", |_d| n(0.07)),
        src!("form.nav.press", ".navigation-sidebar row.activatable:active color-mix(currentColor 16%)", |_d| n(0.16), F, "const NAV_PRESS: f32 = 0.16;", |_d| n(0.16)),
        src!("form.nav.selected", ".navigation-sidebar row:selected color-mix(currentColor 10%)", |_d| n(0.10), F, "const NAV_SELECTED: f32 = 0.10;", |_d| n(0.10)),
        row!("form.dialog.header.height", "adw headerbar min-height 46px (dialog)", |_d| n(46.0), |d| n(d.theme.metrics.form.header_height)),
        row!("form.dialog.header.button", "headerbar button min 34px (adw button)", |_d| n(34.0), |d| n(d.theme.metrics.form.header_button)),
        row!("form.dialog.close.diameter", "windowcontrols > button min-width 24px", |_d| n(24.0), |d| n(d.theme.metrics.form.close_diameter)),
        row!("form.dialog.footer.gap", ".dialog-footer border-spacing 8px", |_d| n(8.0), |d| n(d.theme.metrics.form.footer_gap)),
        row!("form.dialog.footer.pad", ".dialog-footer padding 16px 20px 20px (bottom 20)", |_d| n(20.0), |d| n(d.theme.metrics.form.footer_pad[2])),
        row!("form.dialog.page.pad", ".dialog-page padding 20px", |_d| n(20.0), |d| n(d.theme.metrics.form.page_pad[1])),
        row!("form.dialog.sheet.width", "adw alert dialog width 360px", |_d| n(360.0), |d| n(d.theme.metrics.form.sheet_width)),
        row!("form.dialog.response.height", "dialog.alert .response-area > button 44px", |_d| n(44.0), |d| n(d.theme.metrics.form.response_height)),
        row!("form.dialog.preview.radius", "button.new-drawing-preview border-radius calc(22px*fit)", |_d| n(fit(22.0)), |d| n(fit(d.theme.metrics.form.preview_radius))),
        deliberate!("form.dialog.preview.shape", "button.new-drawing-preview circular arc corners", |_d| s(ShapeKind::Circle), OWNER_SQUIRCLE, |d| s(d.theme.metrics.radius.corner_shape)),
        row!("form.dialog.tile.pad", "button.new-drawing-paper-tile padding 4px 12px 4px 4px", |_d| n(12.0), |d| n(d.theme.metrics.form.tile_pad[1])),
        row!("form.dialog.affix.pad", ".new-drawing-combo > .new-drawing-affix:last-child padding-right 10px", |_d| n(10.0), |d| n(d.theme.metrics.form.affix_pad)),
        row!("form.dialog.swatch.gap", ".palette-panel / swatch flowbox spacing (adw wrapbox)", |_d| n(10.0), |d| n(d.theme.metrics.form.swatch_gap)),
        row!("form.dialog.entry.pad", ".new-drawing-dialog entry padding 0 10px", |_d| n(10.0), |d| n(d.theme.metrics.form.alert_entry_pad)),
        row!("form.dialog.spin.pad", ".new-drawing-field padding-left 10px (entry.number-entry padding 0 10px 0 4px)", |_d| n(10.0), |d| n(d.theme.metrics.form.spin_pad)),
        row!("form.dialog.field.height", ".new-drawing-dialog entry min-height var(--field-height)", |_d| n(34.0), |d| n(d.theme.metrics.form.field_height)),
        row!("form.dialog.field.radius", ".new-drawing-dialog entry border-radius var(--control-radius)", |_d| n(fit(13.0)), |d| n(d.theme.metrics.form.field_radius)),
        row!("form.dialog.disabled.opacity", "adw :disabled filter opacity(50%)", |_d| n(0.5), |d| n(d.theme.metrics.form.disabled_opacity)),
        row!("form.dialog.dim.opacity", "adw --dim-opacity 55%", |_d| n(0.55), |d| n(d.theme.metrics.form.dim_opacity)),
        row!("form.group.gap", "preferencesgroup spacing 24px (adw)", |_d| n(24.0), |d| n(d.theme.metrics.form.group_gap)),
        row!("form.page.margin", "preferencespage clamp margin 24px (adw)", |_d| n(24.0), |d| n(d.theme.metrics.form.page_margin)),
    ]
}

fn typography() -> Vec<Row> {
    vec![
        row!("type.body.size", "window, label, text font-size var(--ui-text-size) 11pt", |_d| n(UI_TEXT_PX), |d| n(d.theme.metrics.typography.body.size)),
        row!("type.body.weight", "label default font-weight 400", |_d| n(400.0), |d| n(d.theme.metrics.typography.body.weight)),
        row!("type.label.weight", ".choice-well button / .dialog-footer > button font-weight 500", |_d| n(500.0), |d| n(d.theme.metrics.typography.label.weight)),
        row!("type.header.weight", ".heading / adw button font-weight 700", |_d| n(700.0), |d| n(d.theme.metrics.typography.header.weight)),
        row!("type.title.weight", ".utility-title font-weight 700", |_d| n(700.0), |d| n(d.theme.metrics.typography.title.weight)),
        row!("type.caption.size", ".caption font-size 82%", |_d| n(UI_TEXT_PX * 0.82), |d| n(d.theme.metrics.typography.sm.size)),
        row!("type.title4.size", "label.title-4 rendered size (GTK capture: the New drawing and Edit Color titles measure the same width as the kit title)", |_d| n(UI_TEXT_PX), |d| n(d.theme.dialog_style(crate::CapyDialog::Modal, SurfaceTone::Opaque, Interaction::NONE).heading.size)),
        src!("type.title2.weight", "label.title-2 font-weight 800", |_d| n(800.0), "components/form.rs", "let title = theme.metrics.display.title2;", |d| n(d.theme.metrics.display.title2.weight)),
        row!("type.captionheading.size", ".caption-heading font-size 82%", |_d| n(UI_TEXT_PX * 0.82), |d| n(d.theme.metrics.typography.sm.size)),
        row!("type.dim.opacity", ".dim-label opacity var(--dim-opacity) 55%", |_d| n(0.55), |d| n(d.theme.metrics.form.dim_opacity)),
        row!("type.small.size", ".new-drawing-small font-size .9em", |_d| n(UI_TEXT_PX * 0.9), |d| n(d.theme.metrics.typography.caption.size)),
        row!("type.subtitle.size", "label.subtitle font-size smaller (x0.8333)", |_d| n(UI_TEXT_PX / 1.2), |d| n(d.theme.metrics.display.subtitle.size)),
        row!("type.xs.size", ".toolbar-component .slider-value-title font-size calc(ui*.75)", |_d| n(UI_TEXT_PX * 0.75), |d| n(d.theme.metrics.typography.xs.size)),
        src!("type.title2.size", "label.title-2 calc(ui*1.36)", |_d| n(UI_TEXT_PX * 1.36), "components/form.rs", "let title = theme.metrics.display.title2;", |d| n(d.theme.metrics.display.title2.size)),
        row!("type.badge.size", "label.badge font-size .85em", |_d| n(UI_TEXT_PX * 0.85), |d| n(d.theme.metrics.display.badge.size)),
        row!("type.brushname.size", ".brush-settings-name font-size 14px bold", |_d| n(14.0), |d| n(d.theme.metrics.display.brush_name.size)),
        src!("type.brushtype.size", ".brush-settings-type-label font-size 12.5px; the owner moved Type into the header on 12-07 (docs/ui/brush-settings.md), so the header label carries it", |_d| n(12.5), "components/header/overlays.rs", "TypeStyle { size: m.form.quiet_label_size", |d| n(d.theme.metrics.form.quiet_label_size)),
        row!("type.eyebrow.size", ".brush-settings-eyebrow font-size 10.5px", |_d| n(10.5), |d| n(d.theme.metrics.display.eyebrow.size)),
        row!("type.hex.size", ".edit-color-hex label font-size calc(ui*1.6)", |_d| n(UI_TEXT_PX * 1.6), |d| n(d.theme.metrics.typography.body.size * d.theme.metrics.form.large_readout[0])),
        row!("type.battery.size", ".battery-percent font-family Capy Battery Numerals 11px bold", |_d| n(11.0), |d| n(d.theme.metrics.display.battery.size)),
    ]
}

fn palette() -> Vec<Row> {
    use crate::theme::CapySurface::{HeaderBar, Panel};
    vec![
        row!("palette.window.fill", "window.background.capy-workspace background var(--window-bg-color) = --capy-bg", |d| c(d.hex(d.pal.bg)), |d| c(d.theme.palette.surround)),
        row!("palette.headerbar.fill", "--headerbar-bg-color var(--capy-panel)", |d| c(d.hex(d.pal.panel)), |d| c(d.theme.palette.panel_opaque)),
        row!("palette.view.fill", "--view-bg-color var(--capy-view)", |d| c(d.hex(d.pal.view)), |d| c(d.theme.palette.view)),
        row!("palette.popover.fill", "--popover-bg-color var(--capy-panel)", |d| c(d.hex(d.pal.panel)), |d| c(d.theme.palette.popup_surface)),
        row!("palette.panel.fill", "--panel-bg var(--capy-panel)", |d| c(d.hex(d.pal.panel)), |d| c(d.theme.palette.panel_opaque)),
        row!("palette.tabbar.fill", "--tabbar-bg var(--capy-tabbar)", |d| c(d.hex(d.pal.tabbar)), |d| c(d.theme.palette.tabbar_opaque)),
        row!("palette.input.fill", "--input-bg var(--capy-input)", |d| c(d.hex(d.pal.input)), |d| c(d.theme.palette.text_input_fill)),
        row!("palette.sidebar.fill", "--sidebar-bg-color var(--capy-sidebar)", |d| c(d.hex(d.pal.sidebar)), |d| c(d.theme.palette.sidebar)),
        row!("palette.dialog.fill", "--dialog-bg-color var(--capy-settings)", |d| c(d.hex(d.pal.settings)), |d| c(d.theme.palette.settings)),
        row!("palette.accent.fill", "--accent-bg-color var(--capy-accent)", |d| c(d.hex(d.pal.accent)), |d| c(d.theme.palette.accent)),
        row!("palette.accent.foreground", "--accent-fg-color var(--capy-accent-foreground)", |d| c(d.hex(d.pal.accent_foreground)), |d| c(d.theme.palette.accent_fg)),
        row!("palette.text.color", "--window-fg-color var(--capy-text)", |d| c(d.hex(d.pal.text)), |d| c(d.theme.palette.text)),
        row!("palette.destructive.color", "button.destructive-action color --destructive-color oklab(from @red_3 light / @red_4 dark, clamped)", |d| c(d.standalone(if d.dark { [0xc0, 0x1c, 0x28] } else { [0xe0, 0x1b, 0x24] })), |d| c(d.theme.palette.destructive)),
        row!("palette.error.adw", ".error / label.error color --error-color oklab(from @red_3 light / @red_4 dark, clamped)", |d| c(d.standalone(if d.dark { [0xc0, 0x1c, 0x28] } else { [0xe0, 0x1b, 0x24] })), |d| c(d.theme.palette.destructive)),
        row!("palette.accent.standalone", "--accent-color oklab(from var(--accent-bg-color) clamped) (links, focus ring, .navigator-overview)", |d| c(d.standalone(d.pal.accent.0)), |d| c(d.theme.palette.standalone_accent)),
        row!("palette.error.color", "--capy-error", |d| c(d.hex(d.pal.error)), |d| c(d.theme.palette.error)),
        row!("palette.relationship.color", ".layer-connections color var(--capy-relationship)", |d| c(d.hex(d.pal.relationship)), |d| c(d.theme.palette.relationship)),
        row!("palette.thumb.fill", "--capy-thumb", |d| c(d.hex(d.pal.thumb)), |d| c(d.theme.palette.thumb)),
        row!("palette.selection.fill", "--selection-bg var(--capy-selection) / window.glass --glass-selection", |d| c(d.glass(d.pal.glass.selection)), |d| c(d.theme.palette.selection)),
        row!("palette.selection.off.fill", "window:not(.glass) --selection-bg var(--capy-selection)", |d| c(d.hex(d.off_pal.selection)), |d| c(d.off_theme.palette.selection)),
        row!("palette.headerselection.fill", "--header-selection var(--capy-header-selection) / glass --glass-header-selection", |d| c(d.glass(d.pal.glass.header_selection)), |d| c(d.theme.palette.header_selection)),
        row!("palette.headerselection.off.fill", "window:not(.glass) --header-selection", |d| c(d.hex(d.off_pal.header_selection)), |d| c(d.off_theme.palette.header_selection)),
        row!("palette.headerselection.hover", "--header-selection-hover var(--capy-header-selection-hover)", |d| c(d.hex(d.pal.header_selection_hover)), |d| c(d.theme.palette.header_selection_hover)),
        row!("palette.line.sidebar_border", "--sidebar-border-color var(--line-sidebar-border)", |d| c(d.glass(d.pal.lines.sidebar_border)), |d| c(d.theme.palette.sidebar_border)),
        row!("palette.line.popover_border", "popover > contents border-color var(--line-popover-border)", |d| c(d.glass(d.pal.lines.popover_border)), |d| c(d.theme.palette.popover_border)),
        row!("palette.line.panel.card_shade", ".panel-configuration --card-shade-color var(--line-panel-card-shade)", |d| c(d.glass(d.pal.lines.panel.card_shade)), |d| c(d.theme.palette.divider)),
        row!("palette.line.panel.border", "window.capy-workspace popover --border-opacity var(--line-panel-border-opacity)", |d| c(d.glass(d.pal.lines.panel.border)), |d| c(d.theme.palette.border)),
        row!("palette.line.settings.highlight", "window.capy-workspace dialog sheet --line-highlight var(--line-settings-highlight)", |d| c(d.glass(d.pal.lines.settings.highlight)), |d| c(d.theme.palette.dialog_highlight)),
        row!("palette.line.settings.card_shade", "window.capy-workspace dialog sheet --card-shade-color var(--line-settings-card-shade)", |d| c(d.glass(d.pal.lines.settings.card_shade)), |d| c(d.theme.palette.card_shade)),
        row!("palette.radius.surface", "--surface-radius calc(18px*fit)", |_d| n(fit(18.0)), |d| n(fit(d.theme.metrics.radius.surface))),
        row!("palette.radius.control", "--control-radius calc(var(--panel-control-radius)*fit)", |_d| n(fit(13.0)), |d| n(fit(d.theme.metrics.radius.control))),
        row!("palette.radius.tile", "--tile-radius 18px (small tiles)", |_d| n(18.0), |d| n(d.theme.metrics.tile_size * 0.5)),
        row!("palette.off.panel.tint", "window:not(.glass) .dock-panel background var(--panel-bg)", |d| c(d.hex(d.off_pal.panel)), |d| c(d.off_theme.surface_style(Panel, SurfaceTone::Opaque).tint)),
        row!("palette.off.headerbar.tint", "window:not(.glass) .window-bar .header-bar background var(--header-control-bg) = --glass-chip", |d| c(d.glass(d.off_pal.glass.chip)), |d| c(d.off_theme.surface_style(HeaderBar, SurfaceTone::Opaque).tint)),
        row!("palette.off.selection.tab", "window:not(.glass) .document-tab.selected background var(--panel-bg)", |d| c(d.hex(d.off_pal.panel)), |d| c(d.off_theme.tab_bar_style(crate::theme::CapyTabBar::Document, SurfaceTone::Opaque, Interaction::SELECTED).tab_fill)),
    ]
}
