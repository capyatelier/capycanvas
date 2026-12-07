use ctk::{ButtonCatalog, CheckboxCatalog, Interaction, MenuCatalog, ReorderCatalog, SegmentedCatalog, SurfaceCatalog, SurfaceTone, TabBarCatalog, TextInputCatalog, ToggleCatalog, TooltipCatalog};
use ctk::widget::TextFieldKind;
use ctk_scene::Color;
use layer_ui::TOOL_PREVIEW_METRICS;

use super::{Have, Row, c, fit, n};
use crate::theme::{CapyButton, CapyCheckbox, CapyClass, CapySegmented, CapySurface, CapyTabBar, CapyTextInput, CapyToggle};

const REST: Interaction = Interaction::NONE;
const HOVER: Interaction = Interaction::HOVER;
const FOCUS_VISIBLE: Interaction = Interaction::FOCUS_VISIBLE;
const REST_TONE: SurfaceTone = SurfaceTone::Opaque;

pub(super) fn all() -> Vec<Row> {
    let mut rows = Vec::new();
    rows.extend(resets());
    rows.extend(image_grid());
    rows.extend(tool_preview());
    rows.extend(singles());
    rows.extend(high_contrast());
    rows.extend(widget_types());
    rows.extend(painted());
    rows
}

fn resets() -> Vec<Row> {
    use CapyButton::{Ghost, Header, PanelAction, Pill, Standard, Tile};
    vec![
        row!("reset.border.width", "border: 0 resets on flat controls", |_d| n(0.0), |d| n([Standard, Header, Pill, Ghost, Tile, PanelAction].into_iter().map(|class| d.theme.button_style(class, SurfaceTone::Glass, REST).border.width).fold(0.0, f32::max))),
        row!("reset.fill.rest", "background: transparent/none resets on flat controls", |_d| n(0.0), |d| n([Standard, Header, Pill, Ghost, Tile].into_iter().map(|class| d.theme.button_style(class, SurfaceTone::Glass, REST).fill.0[3]).fold(0.0, f32::max))),
        row!("reset.shadow.blur", "box-shadow: none resets on header chrome", |_d| n(0.0), |d| n([CapySurface::HeaderBar, CapySurface::ZenButton, CapySurface::HeaderDocumentTab, CapySurface::HeaderWorkspaces, CapySurface::Bridge].into_iter().map(|class| d.theme.surface_style(class, SurfaceTone::Glass).shadow.blur_radius).fold(0.0, f32::max))),
    ]
}

fn image_grid() -> Vec<Row> {
    const F: &str = "components/form.rs";
    vec![
        src!("imagegrid.tile.hover", ".texture-grid flowboxchild:hover .texture-tile background alpha(currentColor,.10)", |_d| n(0.10), F, "(theme.state_tint(base, state, 0.08, 0.16), border)", |_d| n(0.08)),
        src!("imagegrid.tile.selected.ring", ".texture-grid flowboxchild:selected .texture-tile outline 2px solid accent offset -2px", |_d| n(2.0), F, "Border::new(c.accent, m.f.tile_ring)", |d| n(d.theme.metrics.form.tile_ring)),
        src!("imagegrid.tile.radius", ".texture-tile border-radius calc(51px*fit)", |_d| n(fit(51.0)), F, "TileSize::Medium => (m.f.paper_tile_radius[0]", |d| n(fit(d.theme.metrics.form.paper_tile_radius[0]))),
        src!("imagegrid.stage.radius", ".texture-tile .paper-preview border-radius calc(48px*fit)", |_d| n(fit(48.0)), F, "m.f.paper_tile_radius[1]", |d| n(fit(d.theme.metrics.form.paper_tile_radius[1]))),
        src!("imagegrid.stage.fill", ".texture-tile .paper-preview background alpha(window-fg,.06)", |d| c(d.fg(0.06)), F, "c.text.with_alpha(c.text.0[3] * m.f.paper_stage_fill)", |d| c(d.theme.palette.text.with_alpha(d.theme.palette.text.0[3] * d.theme.metrics.form.paper_stage_fill))),
        src!("imagegrid.preview.radius", ".paper-preview border-radius calc(14px*fit)", |_d| n(fit(14.0)), "components/layer_row.rs", "let picture = ctx.declare(inset).radii(Radii::uniform(lm::THUMB_PICTURE_RADIUS))", |_d| n(fit(crate::metrics::layers::THUMB_PICTURE_RADIUS))),
        src!("imagegrid.preset.radius", ".new-drawing-preset-frame border-radius calc(26px*fit)", |_d| n(fit(26.0)), F, "TileSize::Large => (m.f.preset_tile_radius", |d| n(fit(d.theme.metrics.form.preset_tile_radius))),
        row!("imagegrid.selector.fill", ".image-selector button background alpha(window-fg,.04), radius calc(32px*fit), checked inset 2px accent", |d| c(d.fg(0.04)), |d| c(d.theme.button_style(CapyButton::ImageChoice, SurfaceTone::Opaque, REST).fill)),
        src!("imagegrid.paper.fill", "button.new-drawing-paper-tile background color-mix(window-fg var(--field-fill-opacity) 7%)", |d| c(d.fg(0.07)), F, "frame.paint_fill(ctx, theme);", |d| c(d.theme.text_input_style(CapyTextInput::Alert, TextFieldKind::Text, SurfaceTone::Opaque, REST).fill)),
        src!("imagegrid.paper.preview.radius", "button.new-drawing-paper-tile .paper-preview border-radius calc(var(--control-radius) - 1px)", |_d| n(fit(13.0) - 1.0), F, "let radii = Radii::uniform(m.f.field_radius - 1.0);", |d| n(d.theme.metrics.form.field_radius - 1.0)),
    ]
}

fn tool_preview() -> Vec<Row> {
    const C: &str = "components/controls.rs";
    vec![
        src!("toolpreview.caption.fill", ".tool-caption-surface background alpha(var(--panel-bg), var(--tool-caption-opacity))", |d| c(d.hex(d.pal.panel).with_alpha(TOOL_PREVIEW_METRICS.caption_opacity)), C, "if selected { c.selection_solid } else { c.panel_opaque }", |d| c(d.theme.palette.panel_opaque.with_alpha(TOOL_PREVIEW_METRICS.caption_opacity))),
        src!("toolpreview.caption.selected.fill", ".tool-preview-choice.selected-tool .tool-caption-surface background alpha(var(--selection-bg), opacity)", |d| c(d.hex(d.pal.selection).with_alpha(TOOL_PREVIEW_METRICS.caption_opacity)), C, "if selected { c.selection_solid } else { c.panel_opaque }", |d| c(d.theme.palette.selection_solid.with_alpha(TOOL_PREVIEW_METRICS.caption_opacity))),
        src!("toolpreview.caption.radius", ".tool-caption-surface border-radius var(--control-radius)", |_d| n(fit(13.0)), C, "ctx.declare(icon_pill).radius(m.radius.control).fill(caption_bg).finish();", |d| n(fit(d.theme.metrics.radius.control))),
        src!("toolpreview.caption.hover", ".tool-preview-choice:hover --tool-caption-bg mix(row base, window-fg, .08)", |_d| n(0.08), C, "CapyTheme::state_amount(spec.state, 0.08, 0.16)", |_d| n(0.08)),
        src!("toolpreview.caption.press", ".tool-preview-choice:active --tool-caption-bg mix(row base, window-fg, .16)", |_d| n(0.16), C, "CapyTheme::state_amount(spec.state, 0.08, 0.16)", |_d| n(0.16)),
        src!("toolpreview.pad_x", ".dock-panel .tool-preview-choice padding 0 6px", |_d| n(6.0), C, "let pad_x = m.spacing.md;", |d| n(d.theme.metrics.spacing.md)),
        row!("toolpreview.caption.height", ".tool-caption-surface min-height var(--panel-control-height)", |_d| n(26.0), |_d| n(layer_ui::PANEL_CONTROL_METRICS.control_height)),
        src!("toolpreview.opacity", "--tool-caption-opacity from TOOL_PREVIEW_METRICS", |_d| n(TOOL_PREVIEW_METRICS.caption_opacity), C, "TOOL_PREVIEW_METRICS.caption_opacity", |_d| n(TOOL_PREVIEW_METRICS.caption_opacity)),
    ]
}

fn singles() -> Vec<Row> {
    vec![
        src!("layers.swipe.ink", ".layer-swipe-actions button.layer-swipe-delete color white", |_d| c(Color::WHITE), "components/swipe.rs", "SwipeTone::Destructive => (c.swipe_destructive_fill, Color::WHITE)", |_d| c(Color::WHITE)),
        excluded!("editor.selection.outline", ".window-bar .header-item.editing-selection outline 1px alpha(window-fg,.45)", |d| c(d.fg(0.45)), "header item selection is GTK header editor state (apps/layer-linux workspace_header_editor.rs); the shared header model and the ctk editor have no selected item"),
        src!("drawer.divider.color", ".content-drawer > scrolledwindow + scrolledwindow border-left 1px alpha(window-fg,.12)", |d| c(d.fg(0.12)), "components/surface.rs", "ink.with_alpha(ink.0[3] * DRAWER_DIVIDER_ALPHA)", |d| c(d.theme.palette.text.with_alpha(d.theme.palette.text.0[3] * crate::components::surface::DRAWER_DIVIDER_ALPHA))),
        src!("choice.icon.rest.alpha", ".choice-grid button image color alpha(currentColor,.45) when unchecked", |_d| n(0.45), "components/controls.rs", "fg.with_alpha(fg.0[3] * m.form.choice_icon_alpha)", |d| n(d.theme.metrics.form.choice_icon_alpha)),
        row!("tooltip.key.alpha", ".tip-key opacity .75", |_d| n(0.75), |d| n(d.theme.tooltip_style(CapyClass, SurfaceTone::Opaque).key_color.0[3] / d.theme.tooltip_style(CapyClass, SurfaceTone::Opaque).text_color.0[3])),
        src!("tab.document.divider.color", ".document-tab + .document-tab background-image color-mix(currentColor var(--border-opacity) 15%)", |d| c(d.fg(0.15)), "components/header.rs", ".fill(c.text.with_alpha(c.text.0[3] * TAB_DIVIDER_ALPHA))", |d| c(d.theme.palette.text.with_alpha(d.theme.palette.text.0[3] * 0.15))),
        src!("tab.document.close.radius", ".document-tab button.document-tab-close border-radius calc(12px*fit)", |_d| n(fit(12.0)), "components/header.rs", ".shape(close_style.shape).radius(cr.width * 0.5)", |_d| n(fit(TAB_CLOSE))),
        src!("palette.preview.radius", ".palette-preview-strip border-radius 3px", |_d| n(3.0), "components/charts.rs", "Radii::uniform(PALETTE_PREVIEW_RADIUS)", |_d| n(crate::components::charts::PALETTE_PREVIEW_RADIUS)),
        src!("newdrawing.combo.menu.radius", ".new-drawing-combo menubutton > button border-radius calc(var(--control-radius) - 2px)", |_d| n(fit(13.0) - 2.0), "components/form.rs", ".radius(m.f.affix_menu_radius)", |d| n(fit(d.theme.metrics.form.affix_menu_radius))),
        src!("newdrawing.link.color", "button.new-drawing-link color alpha(currentColor,.62), checked accent-color, icon 12px", |d| c(d.fg(0.62)), "components/form.rs", "ToggleInk::Link => text.with_alpha(text.0[3] * f.link_toggle_alpha)", |d| c(d.theme.palette.text.with_alpha(d.theme.palette.text.0[3] * d.theme.metrics.form.link_toggle_alpha))),
        src!("brushsettings.dot.radius", ".brush-setting-dot border-radius 3px", |_d| n(3.0), "components/controls.rs", "pub const BRUSH_SETTING_DOT_SIZE: f32 = 6.0;", |_d| n(crate::components::controls::BRUSH_SETTING_DOT_SIZE * 0.5)),
        src!("brushsettings.eye.opacity", ".brush-setting-eye:not(:checked) image opacity .35, hover .7", |_d| n(0.35), "components/form.rs", "f.toggle_fade[usize::from(state.is_hovered()", |d| n(d.theme.metrics.form.toggle_fade[0])),
        src!("brushsettings.header.button.radius", ".brush-settings-header-button border-radius 6px", |_d| n(6.0), "components/header/overlays.rs", "a11y::FloatingPanelId::BrushSettings => m.form.panel_header_button,", |d| n(fit(d.theme.metrics.form.panel_header_button[1]))),
        src!("brushsettings.pad.look", ".brush-settings-pad border 1px alpha(black,.10) radius 8px", |_d| n(8.0), "components/header/overlays.rs", "Radii::uniform(m.form.pad_radius)", |d| n(fit(d.theme.metrics.form.pad_radius))),
        excluded!("brushsettings.nameerror.look", ".brush-settings-name-error radius 6px, shadow 0 1px 5px", |_d| n(6.0), "the ctk brush name field is painted with invalid: false and shows no error text; the name check runs only in the GTK host (apps/layer-linux brush_settings.rs show_name_error)"),
        src!("brushsettings.tip.selected.ring", ".brush-tip-tile.selected inset 2px accent-bg-color", |_d| n(2.0), "components/form.rs", "Border::new(c.accent, m.f.tile_ring)", |d| n(d.theme.metrics.form.tile_ring)),
        src!("brushsettings.pen.add.opacity", ".brush-setting-pen-add opacity .45", |_d| n(0.45), "components/number_row.rs", "dim * theme.metrics.form.pen_add_opacity", |d| n(d.theme.metrics.form.pen_add_opacity)),
    ]
}

const TAB_CLOSE: f32 = 24.0 * 0.5;

fn high_contrast() -> Vec<Row> {
    vec![
        row!("hc.button.border.width", "@media (prefers-contrast: more) button box-shadow inset 0 0 0 1px border", |_d| n(1.0), |d| n(d.hc_theme.button_style(CapyButton::Standard, SurfaceTone::Glass, REST).border.width)),
        row!("hc.button.border.alpha", "button box-shadow color-mix(currentColor var(--border-opacity) 50%)", |_d| n(0.50), |d| n(d.hc_theme.button_style(CapyButton::Standard, SurfaceTone::Glass, REST).border.color.0[3])),
        row!("hc.button.focus.alpha", "button:focus:focus-visible outline-color accent 80%", |_d| n(0.8), |d| n(d.hc_theme.button_style(CapyButton::Standard, SurfaceTone::Glass, FOCUS_VISIBLE).focus_ring.map_or(0.0, |r| r.color.0[3]))),
        row!("hc.field.focus.alpha", "entry:focus-within outline-color accent 80%", |_d| n(0.8), |d| n(d.hc_theme.text_input_style(CapyTextInput::Field, TextFieldKind::Text, SurfaceTone::Glass, Interaction::FOCUSED).focus_ring.map_or(0.0, |r| r.color.0[3]))),
        row!("hc.field.border.width", "entry box-shadow inset 0 0 0 1px border", |_d| n(1.0), |d| n(d.hc_theme.text_input_style(CapyTextInput::Field, TextFieldKind::Text, SurfaceTone::Glass, REST).border.width)),
        row!("hc.tab.focus.alpha", ".document-tab:focus-within:focus-visible outline-color accent 80%", |_d| n(0.8), |d| n(d.hc_theme.tab_bar_style(CapyTabBar::Document, SurfaceTone::Glass, FOCUS_VISIBLE).focus_ring.map_or(0.0, |r| r.color.0[3]))),
        row!("hc.tab.border.width", ".document-tab.selected box-shadow inset 0 0 0 1px border", |_d| n(1.0), |d| n(d.hc_theme.tab_bar_style(CapyTabBar::Document, SurfaceTone::Glass, Interaction::SELECTED).tab_border.width)),
        row!("hc.check.ring.rest", "check box-shadow inset 2px color-mix(currentColor var(--border-opacity) 50%)", |d| c(d.fg(0.50)), |d| c(d.hc_theme.checkbox_style(CapyCheckbox::Dialog, SurfaceTone::Glass, REST).box_border.color)),
        row!("hc.check.ring.hover", "check:hover box-shadow inset 2px currentColor 60%", |d| c(d.fg(0.60)), |d| c(d.hc_theme.checkbox_style(CapyCheckbox::Dialog, SurfaceTone::Glass, HOVER).box_border.color)),
        row!("hc.switch.track", "switch background currentColor 30%", |d| c(d.over(d.hex(d.pal.settings), d.fg(0.30))), |d| c(d.over(d.hex(d.pal.settings), d.hc_theme.toggle_style(CapyToggle::Row, SurfaceTone::Glass, REST).track_fill))),
        row!("hc.segmented.border.width", "button:checked box-shadow inset 0 0 0 1px border", |_d| n(1.0), |d| n(d.hc_theme.segmented_style(CapySegmented::Linked, SurfaceTone::Glass, Interaction::SELECTED).item_border.width)),
        row!("hc.disabled.opacity", "@media (prefers-contrast: more) --disabled-opacity 40%", |_d| n(0.40), |d| n(d.hc_theme.metrics.form.disabled_opacity)),
        row!("hc.dim.opacity", "@media (prefers-contrast: more) --dim-opacity 90%", |_d| n(0.90), |d| n(d.hc_theme.metrics.form.dim_opacity)),
        row!("hc.menu.radio.ring", "popover.menu radio ring currentColor 80% in high contrast", |d| c(d.native_fg().with_alpha(d.native_fg().0[3] * 0.80)), |d| c(d.hc_theme.menu_style(crate::theme::CapyMenu::Context, SurfaceTone::Glass, REST).radio_ring.color)),
    ]
}

fn widget_types() -> Vec<Row> {
    vec![
        row!("widget.expander.arrow", "row.expander image.expander-row-arrow -gtk-icon-size 16px (.normal-icons)", |_d| n(16.0), |d| n(d.theme.metrics.icon.md)),
        src!("widget.expander.nested.fill", "row.expander list.nested background color-mix(card-shade-color 50%)", |d| c(d.glass(d.pal.lines.settings.card_shade).with_alpha(d.glass(d.pal.lines.settings.card_shade).0[3] * 0.5)), "components/form.rs", "c.card_shade.0[3] * m.f.nested_fill", |d| c(d.theme.palette.card_shade.with_alpha(d.theme.palette.card_shade.0[3] * d.theme.metrics.form.nested_fill))),
        src!("widget.buttonrow.height", "row.button > box min-height 40px, margin 0 12px", |_d| n(40.0), "components/form.rs", "return m.f.button_row_height;", |d| n(d.theme.metrics.form.button_row_height)),
        excluded!("widget.statuspage.icon", "statuspage icon -gtk-icon-size 128px (compact 96px), title-1 type", |_d| n(128.0), "ctk empty states are a heading and a note (layer-ui-app dialogs/shortcuts.rs) and opening shows the launch cover; there is no icon status page"),
        excluded!("widget.statuspage.compact.icon", "statuspage.compact icon -gtk-icon-size 96px", |_d| n(96.0), "ctk empty states are a heading and a note (layer-ui-app dialogs/shortcuts.rs); there is no icon status page"),
        excluded!("widget.spinner.opacity", "spinner:checked opacity 1 with a 1s spin", |_d| n(1.0), "ctk reports print preparation as a status line (layer-ui-app panels/proof.rs paint_proof_status), not a spinner"),
        src!("widget.searchbar.reveal", "searchbar > revealer > box padding 6px", |_d| n(6.0), "components/header/overlays.rs", "let [pad_y, pad_x] = f.top_bar_pad;", |d| n(d.theme.metrics.form.top_bar_pad[0])),
        excluded!("widget.textview.caret", "textview caret-color currentColor, text background transparent", |d| c(d.text()), "the GTK app never creates a gtk::TextView, it only tests focus for one, and ctk has no multi-line text view"),
        src!("widget.link.color", "link, button.link color var(--accent-color) with underline", |d| c(d.theme.palette.standalone_accent), "components/form.rs", "theme.state_tint(theme.palette.standalone_accent, state, 0.16, 0.32)", |d| c(d.theme.palette.standalone_accent)),
        src!("widget.circular.size", "button.circular min 34x34 border-radius 9999px", |_d| n(34.0), "components/form.rs", "let size = m.f.circular_button;", |d| n(d.theme.metrics.form.circular_button)),
        src!("widget.warning.color", ".warning color --warning-color oklab(from yellow_5 / #cd9309 clamped)", |d| c(d.standalone(if d.dark { [0xcd, 0x93, 0x09] } else { [0xe5, 0xa5, 0x0a] })), "components/form.rs", "theme.palette.warning", |d| c(d.theme.palette.warning)),
    ]
}

fn painted() -> Vec<Row> {
    const C: &str = "components/charts.rs";
    const F: &str = "components/form.rs";
    vec![
        src!("painted.arcreadout.alpha.text", "color_readout.rs and hdr_color_scale.rs ink.set_alpha(0.9)", |_d| n(0.9), C, "text(label, style, ink.with_alpha(0.9), TextAlign::Start)", |_d| n(0.9)),
        src!("painted.arcreadout.alpha.glyph", "color_readout.rs and hdr_color_scale.rs ink.set_alpha(0.8)", |_d| n(0.8), C, "c, ink.with_alpha(0.8))", |_d| n(0.8)),
        src!("painted.histogram.alpha", "histogram.rs set_source_rgba(r, g, b, 0.55)", |_d| n(0.55), C, "theme.palette.histogram_colors[channel.min(3)].with_alpha(0.55)", |_d| n(0.55)),
        src!("painted.opacity.ramp.low", "toolbar_components.rs add_color_stop_rgba(0., r, g, b, 0.06 * alpha)", |_d| n(0.06), "components/brush_slider.rs", "const OPACITY_LOW_ALPHA: f32 = 0.06;", |_d| n(0.06)),
        src!("painted.opacity.ramp.high", "toolbar_components.rs add_color_stop_rgba(1., r, g, b, 0.28 * alpha)", |_d| n(0.28), "components/brush_slider.rs", "const OPACITY_HIGH_ALPHA: f32 = 0.28;", |_d| n(0.28)),
        row!("painted.marker.outer.color", "display_color.rs outer ring RGBA(0, 0, 0, 0.5)", |_d| c(Color::rgba(0.0, 0.0, 0.0, 0.5)), |d| c(d.theme.palette.marker_outer_ring)),
        row!("painted.marker.inner.color", "display_color.rs inner ring RGBA::WHITE", |_d| c(Color::WHITE), |d| c(d.theme.palette.marker_inner_ring)),
        row!("painted.shadow.expanded.alpha", "workspace.rs expanded panel shadow RGBA(0, 0, 0, 0.4)", |_d| n(0.4), |d| n(d.theme.palette.expanded_shadow.0[3])),
        row!("painted.shadow.panel.alpha", "squircle.rs panel OutsetShadowNode RGBA(0, 0, 0, 0.16)", |_d| n(0.16), |d| n(d.theme.palette.shadow.0[3])),
        row!("painted.shadow.panel.blur", "squircle.rs panel OutsetShadowNode blur 8", |_d| n(8.0), |d| n(d.theme.metrics.elevation.panel_blur)),
        row!("painted.shadow.panel.offset", "squircle.rs panel OutsetShadowNode dy 2", |_d| n(2.0), |d| n(d.theme.metrics.elevation.panel_offset)),
        src!("painted.connection.width.layer", "layers/connections.rs set_line_width(2.)", |_d| n(2.0), "components/layer_row.rs", "Rect::new(thumb_x - 3.5, y_top, 2.0, y_bottom - y_top)", |_d| n(2.0)),
        src!("painted.connection.width.effect", "layers/connections.rs set_line_width(1.)", |_d| n(1.0), "components/layer_row.rs", "ctx.declare(Rect::new(x - 0.5, y_top, 1.0, upper_h))", |_d| n(1.0)),
        src!("painted.swatch.rim.alpha", "tool_panels.rs ink.set_alpha(ink.alpha() * 0.25) when not highlighted", |_d| n(0.25), C, "(c.text.with_alpha(0.25), 1.0)", |_d| n(0.25)),
        src!("painted.glass.tint.light", "transparency_choice.rs tint 0.8 on a light panel", |_d| n(0.8), F, "const GLASS_TINT: [f32; 2] = [0.8, 0.55];", |_d| n(0.8)),
        src!("painted.glass.tint.dark", "transparency_choice.rs tint 0.55 on a dark panel", |_d| n(0.55), F, "const GLASS_TINT: [f32; 2] = [0.8, 0.55];", |_d| n(0.55)),
        src!("painted.glass.sheen", "transparency_choice.rs sheen alpha 0.25 + 1.2 * clear", |_d| n(0.25), F, "const GLASS_SHEEN: [f32; 2] = [0.25, 1.2];", |_d| n(0.25)),
        src!("painted.glass.sheen.gain", "transparency_choice.rs sheen alpha 0.25 + 1.2 * clear", |_d| n(1.2), F, "const GLASS_SHEEN: [f32; 2] = [0.25, 1.2];", |_d| n(1.2)),
        src!("painted.glass.sheen.centre", "transparency_choice.rs RadialGradient centre 0.32, 0.26", |_d| n(0.32), F, "const GLASS_SHEEN_CENTER: [f32; 2] = [0.32, 0.26];", |_d| n(0.32)),
        src!("painted.glass.ring", "transparency_choice.rs set_source_rgba(0.5, 0.5, 0.5, 0.45)", |_d| c(Color::rgba(0.5, 0.5, 0.5, 0.45)), F, "const GLASS_RING: Color = Color::rgba(0.5, 0.5, 0.5, 0.45);", |_d| c(Color::rgba(0.5, 0.5, 0.5, 0.45))),
        row!("painted.drag.remove.color", "workspace_header_drag.rs removal marker RGBA(0.95, 0.38, 0.36)", |_d| c(Color::rgba(0.95, 0.38, 0.36, 1.0)), |d| c(d.theme.reorder_style(REST_TONE).remove)),
        row!("painted.drag.accent.color", "workspace_header_drag.rs and workspace_drawer.rs insertion marker RGBA(0.35, 0.65, 1.0)", |_d| c(Color::rgba(0.35, 0.65, 1.0, 1.0)), |d| c(d.theme.reorder_style(REST_TONE).accent)),
        src!("painted.calibration.accent", "pressure_calibration.rs adjusted curve RGB(0.16, 0.52, 0.95)", |_d| c(Color::rgba(0.16, 0.52, 0.95, 1.0)), "components/curve.rs", "(self.adjusted, c.calibration_curve, 2.5)", |d| c(d.theme.palette.calibration_curve)),
        row!("painted.proof.marker.outer.alpha", "proof_dial.rs marker outer ring RGBA(0, 0, 0, 0.65)", |_d| n(0.65), |d| n(d.theme.palette.dial_marker_ring.0[3])),
        row!("painted.proof.marker.inner.alpha", "proof_dial.rs marker inner ring set_source_rgb(1, 1, 1)", |_d| n(1.0), |d| n(d.theme.palette.marker_inner_ring.0[3])),
        src!("painted.proof.marker.outer.width", "proof_dial.rs marker outer ring set_line_width(4.)", |_d| n(4.0), C, ".stroke(theme.palette.dial_marker_ring, MARKER_OUTER_WIDTH, 0.0, StrokeAlign::Center)", |_d| n(crate::components::charts::MARKER_OUTER_WIDTH)),
        src!("painted.proof.marker.inner.width", "proof_dial.rs marker inner ring set_line_width(2.)", |_d| n(2.0), C, ".stroke(theme.palette.marker_inner_ring, MARKER_INNER_WIDTH, 0.0, StrokeAlign::Center)", |_d| n(crate::components::charts::MARKER_INNER_WIDTH)),
        excluded!("painted.proof.marker.focus", "proof_dial.rs focus ring RGBA(1, 1, 1, 0.65) width 1 at radius + 3", |_d| n(0.65), "the ctk proof dial is a pointer-only part (layer-ui-app panels/proof.rs push_part_cursor); its markers take no keyboard focus"),
        src!("painted.proof.arc.primary", "proof_dial.rs exposure arc ramp 0.04 to 1.0 grey (midpoint 0.55)", |_d| c(Color::rgba(0.55, 0.55, 0.55, 1.0)), C, "let arc_colors = c.proof_arcs;", |d| c(d.theme.palette.proof_arcs[0])),
        src!("painted.proof.arc.secondary", "proof_dial.rs highlight arc ramp 0.95 grey to (0.15, 0.55, 0.85)", |_d| c(Color::rgba(0.15, 0.55, 0.85, 1.0)), C, "let arc_colors = c.proof_arcs;", |d| c(d.theme.palette.proof_arcs[1])),
        src!("painted.stats.budget.alpha", "effects.rs frame budget line set_source_rgba(.., 0.3)", |_d| n(0.3), C, ".fill(ink.with_alpha(0.3)).finish();", |_d| n(0.3)),
        src!("painted.stats.budget.width", "effects.rs frame budget line set_line_width(1.)", |_d| n(1.0), C, "Rect::new(x, y, (rect.max_x() - x).min(3.), 1.)", |_d| n(1.0)),
        src!("painted.stats.curve.alpha", "effects.rs frame time curve set_source_rgba(.., 0.9)", |_d| n(0.9), C, "1.5, ink.with_alpha(0.9).0,", |_d| n(0.9)),
        src!("painted.stats.curve.width", "effects.rs frame time curve set_line_width(1.5)", |_d| n(1.5), C, "1.5, ink.with_alpha(0.9).0,", |_d| n(1.5)),
        src!("painted.meter.limit.alpha", "meter.rs tint(ink, 0.12) below the limit", |_d| n(0.12), C, ".fill(c.text.with_alpha(0.12))", |_d| n(0.12)),
        src!("painted.meter.rest.alpha", "meter.rs tint(ink, 0.06) above the limit", |_d| n(0.06), C, ".fill(c.text.with_alpha(0.06))", |_d| n(0.06)),
        src!("painted.meter.soft.alpha", "meter.rs tint(accent, 0.4) soft segment", |_d| n(0.4), C, "MeterTone::Soft => c.accent.with_alpha(0.40),", |_d| n(0.40)),
        src!("painted.meter.tone.alpha", "meter.rs tint(ink, 0.32) rest segment", |_d| n(0.32), C, "MeterTone::Rest => c.text.with_alpha(0.32),", |_d| n(0.32)),
        src!("painted.meter.marker.alpha", "meter.rs tint(ink, 0.6) limit marker", |_d| n(0.6), C, ".fill(c.text.with_alpha(0.6))", |_d| n(0.6)),
        src!("painted.meter.bar.height", "meter.rs BAR 6", |_d| n(6.0), C, "let bar_h = 6.0_f32.min(rect.height);", |_d| n(6.0)),
        row!("painted.meter.colour.fill", "meter.rs colors() accent from palette.accent", |d| c(d.hex(d.pal.accent)), |d| c(d.theme.palette.accent)),
        row!("painted.meter.colour.over", "meter.rs colors() error from palette.error", |d| c(d.hex(d.pal.error)), |d| c(d.theme.palette.error)),
        src!("painted.range.track.alpha", "range_control.rs ink.set_alpha(0.2) track", |_d| n(0.2), "components/number_row.rs", "track_fill: c.text.with_alpha(0.20 * alpha),", |_d| n(0.20)),
        src!("painted.range.fill.alpha", "range_control.rs ink.set_alpha(0.65) range", |_d| n(0.65), "components/number_row.rs", "range_fill: c.text.with_alpha(0.65 * alpha),", |_d| n(0.65)),
        src!("painted.range.disabled.alpha", "range_control.rs handle alpha 1.0, disabled 0.4", |_d| n(0.4), "components/number_row.rs", "let alpha = if disabled { 0.4 } else { 1.0 };", |_d| n(0.4)),
        src!("painted.range.track.height", "range_control.rs track rect height 4", |_d| n(4.0), "components/number_row.rs", "track_height: 4.0,", |_d| n(4.0)),
        src!("painted.curve.grid.alpha", "curve_editor.rs grid and white-point guides color(0.2)", |_d| n(0.2), "components/curve.rs", "let grid = c.text.with_alpha(CURVE_GRID_ALPHA);", |_d| n(crate::components::curve::CURVE_GRID_ALPHA)),
        src!("painted.curve.grid.width", "curve_editor.rs grid set_line_width(1.)", |_d| n(1.0), "components/curve.rs", "ctx.declare(Rect::new(inner.x + inner.width * f, inner.y, 1.0, inner.height))", |_d| n(1.0)),
        src!("painted.curve.polygon.alpha", "curve_editor.rs control polygon color(0.35)", |_d| n(0.35), "components/curve.rs", "let poly_col = c.text.with_alpha(CURVE_POLYGON_ALPHA).0;", |_d| n(crate::components::curve::CURVE_POLYGON_ALPHA)),
        src!("painted.curve.polygon.width", "curve_editor.rs control polygon set_line_width(1.)", |_d| n(1.0), "components/curve.rs", "PolylineVertex::new(to_xy(p), 1.0, poly_col)", |_d| n(1.0)),
        src!("painted.curve.stroke.width", "curve_editor.rs curve set_line_width(1.5)", |_d| n(1.5), "components/curve.rs", "PolylineVertex::new(to_xy(p), 1.5, stroke.0)", |_d| n(1.5)),
        src!("painted.curve.stroke.color", "curve_editor.rs curve color(1.) = currentColor", |d| c(d.hex(d.pal.text)), "components/curve.rs", "let stroke = if self.disabled { c.secondary_text.with_alpha(0.5) } else { c.text };", |d| c(d.theme.palette.text)),
        src!("painted.calibration.circle.alpha", "pressure_calibration.rs reference circle alpha 0.18", |_d| n(0.18), "components/curve.rs", ".stroke(c.text.with_alpha(0.18), 1.0, 0.0, StrokeAlign::Center)", |_d| n(0.18)),
        src!("painted.calibration.input.alpha", "pressure_calibration.rs raw vector alpha 0.55", |_d| n(0.55), "components/curve.rs", "(self.input, c.text.with_alpha(0.55), 1.5), (self.adjusted, c.calibration_curve, 2.5)", |_d| n(0.55)),
        src!("painted.battery.stroke", "system_status.rs charging bolt outline set_line_width(1.75), miter join", |_d| n(1.75), "components/header.rs", "BATTERY_BOLT_STROKE * scale", |_d| n(crate::components::header::BATTERY_BOLT_STROKE)),
        src!("painted.header.guide.alpha", "workspace_header.rs divider tool line set_source_rgba(.., 0.5), 1px wide", |_d| n(0.5), "components/header.rs", "m.header_divider_alpha", |d| n(d.theme.metrics.header_divider_alpha)),
        src!("painted.header.zone.color", "workspace_header.rs drop zone RGBA(0.4, 0.65, 0.9)", |_d| c(Color::rgba(0.4, 0.65, 0.9, 1.0)), "components/header/mounted.rs", "theme.palette.header_zone.with_alpha(", |d| c(d.theme.palette.header_zone)),
        row!("painted.header.zone.alpha.active", "workspace_header.rs drop zone alpha 0.8 over the target", |_d| n(0.8), |d| n(d.theme.metrics.header_zone_alpha[0])),
        row!("painted.header.zone.alpha.rest", "workspace_header.rs drop zone alpha 0.35 elsewhere", |_d| n(0.35), |d| n(d.theme.metrics.header_zone_alpha[1])),
        row!("painted.brush.ink", "tool_panels.rs and brush_settings.rs brush ink RGBA(0.965, 0.961, 0.957) dark, RGBA(0.141, 0.122, 0.192) light", |d| if d.dark { c(Color::rgba(0.965, 0.961, 0.957, 1.0)) } else { c(Color::rgba(0.141, 0.122, 0.192, 1.0)) }, |d| c(d.theme.palette.brush_ink)),
        src!("painted.calibration.width.input", "pressure_calibration.rs set_line_width(1.5) for the raw curve", |_d| n(1.5), "components/curve.rs", "(self.input, c.text.with_alpha(0.55), 1.5), (self.adjusted, c.calibration_curve, 2.5)", |_d| n(1.5)),
        src!("painted.calibration.width.adjusted", "pressure_calibration.rs set_line_width(2.5) for the adjusted curve", |_d| n(2.5), "components/curve.rs", "(self.input, c.text.with_alpha(0.55), 1.5), (self.adjusted, c.calibration_curve, 2.5)", |_d| n(2.5)),
        row!("painted.palette.drag.shadow.alpha", "palette_drag.rs drag ghost shadow RGBA(0, 0, 0, 0.35)", |_d| n(0.35), |d| n(d.theme.reorder_style(REST_TONE).ghost_shadow.color.0[3])),
        row!("painted.bubble.text.color", "workspace_bubbles.rs rgb(palette.text)", |d| c(d.hex(d.pal.text)), |d| c(d.theme.palette.text)),
        row!("painted.bubble.thumb.color", "workspace_bubbles.rs rgb(palette.thumb)", |d| c(d.hex(d.pal.thumb)), |d| c(d.theme.palette.thumb)),
        row!("painted.surround.color", "workspace.rs --capy-launch-surround from palette.surround_linear", |d| c(d.hex(d.pal.bg)), |d| c(d.theme.palette.surround)),
    ]
}
