use ctk::{ButtonCatalog, DialogCatalog, Interaction, MenuButtonCatalog, MenuCatalog, SurfaceTone, TextInputCatalog};
use ctk::widget::TextFieldKind;
use ctk_scene::Color;
use layer_ui::LEGACY_CSS_CORNER_FIT;

use super::{Ctx, Have, OWNER_SQUIRCLE, Row, c, eff, fit, n, s};

pub(super) fn all() -> Vec<Row> {
    let mut rows = Vec::new();
    rows.extend(editor_and_workspace());
    rows.extend(colour_and_palette());
    rows.extend(chips_and_tiles());
    rows.extend(dialog_areas());
    rows.extend(misc_widgets());
    rows
}

fn editor_and_workspace() -> Vec<Row> {
    const E: &str = "components/header/editor.rs";
    vec![
        src!("editor.fill", ".header-editor background var(--window-bg-color) = --capy-bg", |d| c(d.hex(d.pal.bg)), E, "out.declare(layout.rect).radius(surface).fill(c.surround).finish();", |d| c(d.theme.palette.surround)),
        src!("editor.radius", ".header-editor border-radius var(--surface-radius) calc(18px*fit)", |_d| n(fit(18.0)), E, "out.declare(layout.rect).radius(surface).fill(c.surround).finish();", |d| n(d.theme.metrics.radius.surface * LEGACY_CSS_CORNER_FIT)),
        src!("editor.shadow.blur", ".header-editor box-shadow 0 3px 12px alpha(black,.18)", |_d| n(12.0), E, "blur: he::SHADOW_BLUR, spread: 0.0 };", |_d| n(crate::metrics::header_editor::SHADOW_BLUR)),
        src!("editor.border", ".header-editor has no border", |_d| n(0.0), E, "out.declare(layout.rect).radius(surface).fill(c.surround).finish();", |_d| n(0.0)),
        src!("editor.inset", ".header-editor-content padding 8px 12px", |_d| n(8.0), E, "let [pad_x, pad_y] = he::PAD;", |_d| n(crate::metrics::header_editor::PAD[1])),
        src!("editor.chip.fill", ".header-editor .header-component background alpha(window-fg,.06)", |d| c(d.fg(0.06)), E, "he::CHIP_FILL_ALPHA", |d| c(d.theme.palette.text.with_alpha(d.theme.palette.text.0[3] * crate::metrics::header_editor::CHIP_FILL_ALPHA))),
        src!("editor.chip.radius", ".header-editor .header-component border-radius var(--control-radius)", |_d| n(fit(13.0)), E, "out.declare(rect).radius(m.radius.control).fill(fill).finish();", |d| n(fit(d.theme.metrics.radius.control))),
        src!("editor.chip.border", ".header-editor .header-component has no border", |_d| n(0.0), E, "out.declare(rect).radius(m.radius.control).fill(fill).finish();", |_d| n(0.0)),
        row!("workspace.list.radius", ".workspace-manager-list border-radius var(--control-radius)", |_d| n(fit(13.0)), |d| n(d.theme.metrics.radius.control * LEGACY_CSS_CORNER_FIT)),
        row!("workspace.row.height", ".workspace-row-content min-height var(--boxed-row-height) 56", |_d| n(56.0), |d| n(d.theme.metrics.boxed_list.row_height)),
        row!("workspace.row.pad_x", ".workspace-row-content padding 0 12px", |_d| n(12.0), |d| n(d.theme.metrics.form.ordered_pad)),
        row!("workspace.row.separator", ".workspace-manager-items > row + row box-shadow inset 0 1px var(--card-shade-color)", |d| c(d.glass(d.pal.lines.settings.card_shade)), |d| c(d.theme.palette.card_shade)),
        row!("workspace.actions.size", ".workspace-list-actions button min 34x34", |_d| n(34.0), |d| n(d.theme.metrics.form.header_button)),
        row!("workspace.actions.radius", ".workspace-list-actions button border-radius var(--control-radius)", |_d| n(fit(13.0)), |d| n(eff(d.theme.button_style(crate::theme::CapyButton::AlertControl, SurfaceTone::Opaque, Interaction::NONE).radius, d.theme.button_style(crate::theme::CapyButton::AlertControl, SurfaceTone::Opaque, Interaction::NONE).shape))),
        src!("workspace.state.drop.width", ".workspace-drop-before box-shadow inset 0 2px accent-bg", |_d| n(2.0), "theme.rs", "indicator_border: m.drop_hint_border", |d| n(d.theme.metrics.drop_hint_border)),
        src!("workspace.state.drop.color", ".workspace-drop-before accent-bg-color", |d| c(d.hex(d.pal.accent)), "components/form.rs", "ctx.declare(Rect::new(area.x, edge - 1.0, area.width, 2.0)).fill(c.accent)", |d| c(d.theme.palette.accent)),
        src!("workspace.state.drag.opacity", ".workspace-row-dragging opacity .45", |_d| n(0.45), "components/form.rs", "m.f.drag_source_opacity", |d| n(d.theme.metrics.form.drag_source_opacity)),
        src!("workspace.notice.pad_y", ".workspace-notice padding 6px 12px", |_d| n(6.0), "components/header.rs", "const NOTICE_PAD_Y: f32 = 6.0;", |_d| n(6.0)),
        src!("workspace.notice.pad_x", ".workspace-notice padding 6px 12px", |_d| n(12.0), "components/header.rs", "const NOTICE_PAD_X: f32 = 12.0;", |_d| n(12.0)),
        row!("workspace.notice.radius", ".workspace-notice border-radius var(--surface-radius)", |_d| n(fit(18.0)), |d| n(d.theme.metrics.radius.surface * LEGACY_CSS_CORNER_FIT)),
        excluded!("workspace.status.pad", ".workspace-status padding 0 4px / .workspace-save-status padding 6px 0", |_d| n(4.0), "ctk has no status bar widget: the zoom, proof and screen readouts are separate controls placed from the shared layout status bounds (layer-ui layout.rs)"),
        row!("workspace.handle.size", ".workspace-reorder-handle > button min-width 16px", |_d| n(16.0), |d| n(d.theme.metrics.form.grip_width)),
    ]
}

fn colour_and_palette() -> Vec<Row> {
    const C: &str = "components/charts.rs";
    vec![
        src!("colour.utility.hover", ".color-panel .color-utility:hover background alpha(window-fg,.12)", |_d| n(0.12), C, "c.text.with_alpha(0.12)", |_d| n(0.12)),
        src!("colour.utility.press", ".color-panel .color-utility:active background alpha(window-fg,.16)", |_d| n(0.16), C, "c.text.with_alpha(0.16)", |_d| n(0.16)),
        src!("colour.flat.hover", "button.flat:hover color-mix(currentColor 7%)", |_d| n(0.07), C, "c.text.with_alpha(0.07)", |_d| n(0.07)),
        src!("colour.flat.press", "button.flat:active color-mix(currentColor 16%)", |_d| n(0.16), C, "c.text.with_alpha(0.16)", |_d| n(0.16)),
        src!("colour.swatch.rim.rest", ".swatch-selector button box-shadow inset 0 0 0 1px alpha(window-fg,.15)", |_d| n(0.15), "components/form.rs", "Border::new(c.text.with_alpha(f.swatch_ring_opacity), 1.0)", |d| n(d.theme.metrics.form.swatch_ring_opacity)),
        src!("colour.swatch.rim.checked", ".swatch-selector button:checked outline 2px solid window-fg offset 2px", |_d| n(2.0), C, "(c.text, 2.0)", |_d| n(2.0)),
        src!("palette.tile.inset", ".palette-panel button.palette-tile padding 3px", |_d| n(3.0), C, "pub const PALETTE_TILE_INSET: f32 = 3.0;", |_d| n(3.0)),
        src!("palette.tile.radius", ".palette-tile > * border-radius var(--control-radius)", |_d| n(fit(13.0)), C, "pub const SWATCH_TILE_RADIUS: f32 = layer_ui::PANEL_CONTROL_METRICS.control_radius;", |_d| n(fit(crate::components::charts::SWATCH_TILE_RADIUS))),
        src!("palette.tile.selected.ring", ".palette-tile.selected outline 2px solid accent offset -2px", |_d| n(2.0), C, "(c.accent, 2.0, -2.0, StrokeAlign::Outside)", |_d| n(2.0)),
        src!("palette.tile.hover", ".palette-panel button.palette-tile.hovered image(alpha(window-fg,.08)) fill", |_d| n(0.08), C, ".fill(c.text.with_alpha(PALETTE_TILE_HOVER_ALPHA))", |_d| n(crate::components::charts::PALETTE_TILE_HOVER_ALPHA)),
        src!("palette.empty.fill", ".palette-empty background alpha(currentColor,.05)", |_d| n(0.05), C, ".fill(c.text.with_alpha(0.05))", |_d| n(0.05)),
        src!("palette.add.fill", ".palette-panel button.palette-add background var(--input-bg)", |d| c(d.hex(d.pal.input)), C, "theme.state_tint(c.text_input_fill, state, 0.08, 0.16)", |d| c(d.theme.palette.text_input_fill)),
        src!("palette.add.hover", ".palette-panel button.palette-add.hovered image(alpha(window-fg,.08))", |d| c(d.over(d.hex(d.pal.input), d.fg(0.08))), C, "theme.state_tint(c.text_input_fill, state, 0.08, 0.16)", |d| c(d.theme.state_tint(d.theme.palette.text_input_fill, Interaction::HOVER, 0.08, 0.16))),
        src!("palette.add.radius", ".palette-panel button.palette-add border-radius calc(var(--control-radius) + 3px)", |_d| n(fit(13.0) + 3.0), C, ".radius(layer_ui::squircle_radius(m.radius.control * layer_ui::LEGACY_CSS_CORNER_FIT + PALETTE_ADD_RADIUS_EXTRA))", |d| n(layer_ui::squircle_radius(d.theme.metrics.radius.control * LEGACY_CSS_CORNER_FIT + 3.0) * LEGACY_CSS_CORNER_FIT)),
        src!("palette.checker.border", ".edit-color-pair border 1px alpha(currentColor,.12)", |_d| n(0.12), C, "tile.border(Border::new(c.text.with_alpha(0.12), 1.0))", |_d| n(0.12)),
    ]
}

fn chips_and_tiles() -> Vec<Row> {
    const C: &str = "components/charts.rs";
    vec![
        src!("chip.badge.fill", "label.badge background alpha(currentColor,.1)", |_d| n(0.10), C, "c.text.with_alpha(0.10)", |_d| n(0.10)),
        src!("chip.badge.alert.fill", "label.badge.alert background alpha(var(--capy-error),.16)", |_d| n(0.16), C, "c.error.with_alpha(0.20)", |_d| n(0.20)),
        src!("chip.badge.radius", "label.badge border-radius 999px (pill)", |_d| n(0.5), C, ".radius(rect.height * 0.5)", |_d| n(0.5)),
        src!("chip.badge.size", "label.badge font-size .85em", |_d| n(layer_ui::UI_TEXT_PX * 0.85), C, "theme.metrics.display.badge, ink, TextAlign::Center", |d| n(d.theme.metrics.display.badge.size)),
        src!("chip.badge.weight", "label.badge font-weight 600", |_d| n(600.0), C, "theme.metrics.display.badge, ink, TextAlign::Center", |d| n(d.theme.metrics.display.badge.weight)),
        src!("chip.badge.height", "label.badge font .85em line + padding 0 (adw label line-height)", |_d| n(16.0), C, "pub const STATS_CHIP_HEIGHT: f32 = 16.0;", |_d| n(16.0)),
        src!("tile.preset.hover", ".dock-panel .size-preset:hover (flat 7%)", |_d| n(0.07), C, "c.text.with_alpha(0.06)", |_d| n(0.06)),
        src!("tile.preset.press", ".dock-panel .size-preset:active (flat 16%)", |_d| n(0.16), C, "c.text.with_alpha(0.12)", |_d| n(0.12)),
        src!("tile.preset.radius", ".dock-panel .size-preset border-radius calc(var(--tile-radius)*fit)", |_d| n(fit(18.0)), C, "let radius = if m.drawer.tile_scale.is_some() { m.drawer.row_radius } else { m.radius.surface };\n        ctx.declare(rect)\n            .fill(fill)\n            .radius(radius)\n            .shape(ShapeKind::Squircle)\n            .finish();", |d| n(d.theme.metrics.radius.surface * LEGACY_CSS_CORNER_FIT)),
        row!("tile.preset.selected", ".choice-grid button:checked / .size-preset selected var(--glass-selection)", |d| c(d.glass(d.pal.glass.selection)), |d| c(d.theme.palette.selection)),
        row!("tile.radius.small", ".toolbar-controls button.tile-button border-radius calc(var(--tile-radius)*fit) 18", |_d| n(fit(18.0)), |d| n(d.theme.metrics.tile_size * 0.5 * LEGACY_CSS_CORNER_FIT)),
        row!("tile.size", ".collapsed-column .tile-button min-width 36px", |_d| n(36.0), |d| n(d.theme.metrics.tile_size)),
        row!("tile.drawer.fill", ".toolbar-controls.drawer-source background var(--glass-source)", |d| c(d.glass(d.pal.glass.source)), |d| c(d.theme.palette.source_glass)),
        row!("tile.opentile.fill", "window.glass .toolbar-controls button.drawer-open:not(.selected-tool) background var(--glass-open-tile)", |d| c(d.glass(d.pal.glass.open_tile)), |d| c(d.theme.palette.open_tile_glass)),
        row!("tile.switcher.selection", "window.glass .workspace-switcher button:checked var(--glass-switcher-selection)", |d| c(d.glass(d.pal.glass.switcher_selection)), |d| c(d.theme.palette.switcher_selection_glass)),
        row!("tile.strip.fill", "window.glass .tab-strip-end background var(--glass-strip)", |d| c(d.glass(d.pal.glass.strip)), |d| c(d.theme.palette.surface_strip)),
        row!("dialog.dimming.workspace", "#workspace-layout-history dimming, #workspace-manager dimming background-color rgb(0 0 0 / 12%)", |_d| c(Color::rgba(0.0, 0.0, 0.0, 0.12)), |d| c(d.theme.dialog_style(crate::theme::CapyDialog::Manager, SurfaceTone::Opaque, Interaction::NONE).scrim)),
    ]
}

fn strip(d: &Ctx) -> ctk::DialogStyle {
    d.theme.dialog_style(crate::theme::CapyDialog::Strip, SurfaceTone::Opaque, Interaction::NONE)
}

fn chip(d: &Ctx, state: Interaction) -> ctk::style::ButtonStyle {
    d.theme.button_style(crate::theme::CapyButton::Chip, SurfaceTone::Glass, state)
}

fn selector(d: &Ctx, state: Interaction) -> ctk::style::MenuButtonStyle {
    d.theme.menu_button_style(crate::theme::CapyMenuButton::PaletteSelector, SurfaceTone::Glass, state)
}

fn dialog_areas() -> Vec<Row> {
    const F: &str = "components/form.rs";
    vec![
        row!("chip.brush.rest.fill", ".brush-settings-chip background alpha(currentColor,.08)", |d| c(d.fg(0.08)), |d| c(chip(d, Interaction::NONE).fill)),
        row!("chip.brush.selected.fill", ".brush-settings-chip.selected background var(--accent-bg-color)", |d| c(d.hex(d.pal.accent)), |d| c(chip(d, Interaction::SELECTED).fill)),
        row!("chip.brush.selected.color", ".brush-settings-chip.selected color var(--accent-fg-color)", |d| c(d.hex(d.pal.accent_foreground)), |d| c(chip(d, Interaction::SELECTED).text_color)),
        row!("chip.brush.radius", ".brush-settings-chip border-radius 999px", |_d| n(999.0), |d| n(chip(d, Interaction::NONE).radius)),
        deliberate!("chip.brush.shape", ".brush-settings-chip circular arc corners", |_d| s(ctk_scene::ShapeKind::Circle), OWNER_SQUIRCLE, |d| s(chip(d, Interaction::NONE).shape)),
        row!("chip.brush.height", ".brush-settings-chip min-height 24px", |_d| n(24.0), |d| n(d.theme.metrics.form.chip_height)),
        row!("chip.brush.pad_x", ".brush-settings-chip padding 0 10px", |_d| n(10.0), |d| n(chip(d, Interaction::NONE).pad_x)),
        row!("chip.brush.weight", ".brush-settings-chip font-weight normal", |_d| n(400.0), |d| n(chip(d, Interaction::NONE).text.weight)),
        row!("palette.selector.radius", ".palette-panel button.palette-selector border-radius var(--control-radius)", |_d| n(fit(13.0)), |d| n(selector(d, Interaction::NONE).radius * LEGACY_CSS_CORNER_FIT)),
        row!("palette.selector.pad_x", ".palette-panel button.palette-selector padding 0 6px", |_d| n(6.0), |d| n(selector(d, Interaction::NONE).metrics.pad_x)),
        row!("palette.selector.weight", ".palette-panel button.palette-selector font-weight 400", |_d| n(400.0), |d| n(selector(d, Interaction::NONE).text.weight)),
        row!("palette.selector.rest.fill", ".palette-panel button.palette-selector (no bg rule; button.flat transparent)", |_d| c(Color::TRANSPARENT), |d| c(selector(d, Interaction::NONE).fill)),
        row!("palette.selector.hover.fill", "button.flat:hover color-mix(currentColor 7%)", |d| c(d.fg(0.07)), |d| c(selector(d, Interaction::HOVER).fill)),
        row!("palette.entry.height", ".palette-panel .palette-entry min-height var(--panel-control-height)", |_d| n(26.0), |d| n(d.theme.text_input_style(crate::theme::CapyTextInput::Field, TextFieldKind::Text, SurfaceTone::Glass, Interaction::NONE).height)),
        row!("palette.detail.size", ".palette-panel .palette-detail font-size .9em", |_d| n(layer_ui::UI_TEXT_PX * 0.9), |d| n(d.theme.metrics.typography.caption.size)),
        row!("command.bar.shadow.blur", ".command-bar box-shadow 0 8px 24px alpha(black,.2)", |_d| n(24.0), |d| n(d.theme.dialog_style(crate::theme::CapyDialog::Search, SurfaceTone::Glass, Interaction::NONE).shadows.iter().map(|s| s.blur).fold(0.0, f32::max))),
        row!("command.bar.shadow.alpha", ".command-bar box-shadow 0 8px 24px alpha(black,.2)", |_d| n(0.2), |d| n(d.theme.dialog_style(crate::theme::CapyDialog::Search, SurfaceTone::Glass, Interaction::NONE).shadows.iter().map(|s| s.color.0[3]).fold(0.0, f32::max))),
        row!("command.bar.entry.fill", ".command-bar entry background var(--input-bg)", |d| c(d.hex(d.pal.input)), |d| c(d.theme.text_input_style(crate::theme::CapyTextInput::Field, TextFieldKind::Search, SurfaceTone::Glass, Interaction::NONE).fill)),
        row!("edit.entry.fill", ".edit-color-sheet entry background alpha(currentColor,.10)", |d| c(d.fg(0.10)), |d| c(d.theme.text_input_style(crate::theme::CapyTextInput::Picker, TextFieldKind::Text, SurfaceTone::Glass, Interaction::NONE).fill)),
        row!("edit.entry.height", ".edit-color-sheet entry min-height var(--field-height) 34", |_d| n(34.0), |d| n(d.theme.text_input_style(crate::theme::CapyTextInput::Alert, TextFieldKind::Text, SurfaceTone::Glass, Interaction::NONE).height)),
        row!("edit.number.height", ".picker-dialog button.number-value min-height 28px", |_d| n(28.0), |d| n(d.theme.metrics.form.readout_height[0])),
        row!("edit.number.fill", ".picker-dialog entry.number-entry background alpha(currentColor,.10)", |d| c(d.fg(0.10)), |d| c(d.theme.picker_field_fill())),
        row!("edit.hex.height", ".picker-dialog button.number-value.edit-color-hex min-height 40px", |_d| n(40.0), |d| n(d.theme.metrics.form.readout_height[1])),
        src!("edit.pick.size", "button.edit-color-pick min 48x48 radius var(--control-radius)", |_d| n(48.0), "components/form.rs", "let [side, icon] = m.f.pick_button;", |d| n(d.theme.metrics.form.pick_button[0])),
        src!("edit.pick.radius", "button.edit-color-pick border-radius var(--control-radius)", |_d| n(13.0 * LEGACY_CSS_CORNER_FIT), "components/form.rs", "Button::new(CapyButton::Raised, button).state(state).paint(ctx, theme);", |d| { let s = d.theme.button_style(crate::theme::CapyButton::Raised, SurfaceTone::Opaque, Interaction::NONE); n(eff(s.radius, s.shape)) }),
        src!("edit.copy.size", "button.edit-color-copy min 28x28", |_d| n(28.0), "components/form.rs", "let button = Rect::new(control.max_x() - m.f.copy_button - m.f.copy_margin,", |d| n(d.theme.metrics.form.copy_button)),
        src!("edit.more.size", "button.edit-color-more min 34x34", |_d| n(34.0), "components/form.rs", "} else { m.f.field_height };", |d| n(d.theme.metrics.form.field_height)),
        row!("edit.badge.fill", ".edit-color-badge background alpha(currentColor,.08) padding 0 5 radius calc(8px*fit)", |d| c(d.fg(0.08)), |d| c(d.theme.palette.text.with_alpha(d.theme.palette.text.0[3] * d.theme.metrics.form.badge[1]))),
        row!("edit.strip.shadow", ".edit-color-strip box-shadow 0 2px 12px alpha(black,.25)", |_d| n(12.0), |d| n(strip(d).shadows[0].blur)),
        row!("edit.strip.shadow.offset", ".edit-color-strip box-shadow 0 2px 12px alpha(black,.25)", |_d| n(2.0), |d| n(strip(d).shadows[0].offset[1])),
        row!("edit.strip.shadow.color", ".edit-color-strip box-shadow 0 2px 12px alpha(black,.25)", |_d| c(Color::rgba(0.0, 0.0, 0.0, 0.25)), |d| c(strip(d).shadows[0].color)),
        row!("edit.strip.fill", ".edit-color-strip background var(--dialog-bg-color)", |d| c(d.hex(d.pal.settings)), |d| c(strip(d).surface_fill)),
        row!("edit.strip.rest.fill", ".edit-color-strip button background var(--dialog-bg-color) over adw button", |d| c(d.hex(d.pal.settings)), |d| c(d.theme.button_style(crate::theme::CapyButton::ColorStrip, SurfaceTone::Opaque, Interaction::NONE).fill)),
        row!("edit.strip.hover.fill", ".edit-color-strip is a button; adw button:hover outranks the class background with 15% of the dialog fg", |d| c(d.native_fg().with_alpha(d.native_fg().0[3] * 0.15)), |d| c(d.theme.button_style(crate::theme::CapyButton::ColorStrip, SurfaceTone::Opaque, Interaction::HOVER).fill)),
        row!("edit.strip.active.fill", ".edit-color-strip:active, adw button:active 30% of the dialog fg", |d| c(d.native_fg().with_alpha(d.native_fg().0[3] * 0.30)), |d| c(d.theme.button_style(crate::theme::CapyButton::ColorStrip, SurfaceTone::Opaque, Interaction::PRESSED).fill)),
        row!("edit.strip.color", ".edit-color-strip color var(--dialog-fg-color)", |d| c(d.native_fg()), |d| c(strip(d).body_color)),
        row!("edit.strip.radius", ".edit-color-strip border-radius var(--surface-radius)", |_d| n(fit(18.0)), |d| n(fit(strip(d).radius))),
        row!("edit.strip.weight", ".edit-color-strip font-weight 400", |_d| n(400.0), |d| n(strip(d).body.weight)),
        row!("edit.strip.hex.weight", ".edit-color-strip-hex font-weight 500", |_d| n(500.0), |d| n(strip(d).heading.weight)),
        row!("edit.strip.pair.radius", ".edit-color-strip .edit-color-pair border-radius calc(8px*fit)", |_d| n(8.0), |d| n(d.theme.metrics.form.strip_patch[2])),
        row!("edit.hex.size", ".edit-color-hex label font-size calc(ui*1.6) weight 500", |_d| n(layer_ui::UI_TEXT_PX * 1.6), |d| n(d.theme.metrics.typography.body.size * d.theme.metrics.form.large_readout[0])),
        src!("newdrawing.sheet.shadow.near", ".new-drawing-sheet box-shadow 0 1px 2px alpha(black,.18)", |_d| n(0.18), F, "BoxShadow { color: c.shadow.with_alpha(m.f.sheet_shadow_alpha[0]), offset: [0.0, 1.0], blur: 2.0, spread: 0.0 }", |d| n(d.theme.metrics.form.sheet_shadow_alpha[0])),
        src!("newdrawing.sheet.shadow.far", ".new-drawing-sheet box-shadow 0 4px 14px alpha(black,.14)", |_d| n(0.14), F, "BoxShadow { color: c.shadow.with_alpha(m.f.sheet_shadow_alpha[1]), offset: [0.0, 4.0], blur: 14.0, spread: 0.0 }", |d| n(d.theme.metrics.form.sheet_shadow_alpha[1])),
        src!("newdrawing.small.size", ".new-drawing-small font-size .9em", |_d| n(layer_ui::UI_TEXT_PX * 0.9), F, "detail: m.typography.caption,", |d| n(d.theme.metrics.typography.caption.size)),
        src!("newdrawing.affix.opacity", ".new-drawing-affix opacity .62", |_d| n(0.62), F, "let ink = if row.enabled { m.affix } else { m.off };", |d| n(d.theme.metrics.form.affix_opacity)),
        row!("newdrawing.paper.height", "button.new-drawing-paper-tile min-height 36px", |_d| n(36.0), |d| n(d.theme.metrics.form.tile_thumb)),
        row!("newdrawing.paper.pad", "button.new-drawing-paper-tile padding 4px 12px 4px 4px", |_d| n(4.0), |d| n(d.theme.metrics.form.tile_pad[0])),
        row!("newdrawing.combo.menu.size", ".new-drawing-combo menubutton > button min 26x26 radius calc(var(--control-radius) - 2px)", |_d| n(26.0), |d| n(d.theme.metrics.form.toggle_width)),
        src!("utility.close.radius", ".utility-header button.utility-close border-radius var(--control-radius)", |_d| n(fit(13.0)), "components/header/overlays.rs", "a11y::FloatingPanelId::Calibration if !drawer_header => m.form.utility_button,", |d| n(fit(d.theme.metrics.form.utility_button[1]))),
        row!("utility.close.size", ".utility-header button.utility-close min 24x24", |_d| n(24.0), |d| n(d.theme.metrics.form.close_diameter)),
        row!("phone.menu.arrow.alpha", ".phone-menu-native .menu-arrow opacity .3", |_d| n(0.3), |d| n(d.theme.menu_style(crate::theme::CapyMenu::Phone, SurfaceTone::Glass, Interaction::NONE).submenu_color.0[3] / d.native_fg().0[3])),
        row!("phone.menu.icon.size", ".phone-menu-native .menu-arrow min 16px", |_d| n(16.0), |d| n(d.theme.menu_style(crate::theme::CapyMenu::Phone, SurfaceTone::Glass, Interaction::NONE).icon_size)),
        row!("phone.dialog.fill", ".phone-dialog-page background-color var(--dialog-bg-color)", |d| c(d.hex(d.pal.settings)), |d| c(d.theme.palette.settings)),
        src!("phone.sheet.radius", ".brush-settings-panel.brush-settings-phone border-radius 16px 16px 0 0", |_d| n(16.0), "components/header/overlays.rs", "if panel.narrow && matches!(host, PanelHost::Embedded { .. }) { CapyDialog::FloatingSheet } else { CapyDialog::Floating }", |d| n(d.theme.dialog_style(crate::theme::CapyDialog::FloatingSheet, SurfaceTone::Glass, Interaction::NONE).radius)),
        deliberate!("brushsettings.panel.radius", ".brush-settings-panel uses SURFACE_RADIUS (18px)", |_d| n(layer_ui::SURFACE_RADIUS), super::OWNER_DIALOG_RADIUS, |d| n(d.theme.dialog_style(crate::theme::CapyDialog::Floating, SurfaceTone::Glass, Interaction::NONE).radius)),
        row!("brushsettings.dot.size", ".brush-setting-dot min 6px", |_d| n(6.0), |_d| n(crate::components::controls::BRUSH_SETTING_DOT_SIZE)),
        row!("brushsettings.dot.color", ".brush-setting-dot background var(--accent-color)", |d| c(d.theme.palette.standalone_accent), |d| c(d.theme.palette.standalone_accent)),
        excluded!("brushsettings.pad.fill", ".brush-settings-pad background-color #faf9f6", |_d| c(Color::rgba(250.0 / 255.0, 249.0 / 255.0, 246.0 / 255.0, 1.0)), "owner brush editor redesign: the preview blends into the panel with a soft tint"),
        excluded!("brushsettings.rail.fill", ".brush-settings-rail.pane background-color var(--sidebar-bg-color)", |d| c(d.hex(d.pal.sidebar)), "owner brush editor redesign: Brushes drawer and editor use one surface with no sidebar fill"),
        row!("backdrop.sidebar.fill", ".sidebar-pane:backdrop background-color var(--sidebar-backdrop-color) (libadwaita _sidebars.scss:7)", |d| c(d.hex(d.pal.sidebar_backdrop)), |d| c(d.theme.palette.sidebar_backdrop)),
        src!("backdrop.header.content", "headerbar:backdrop windowhandle filter opacity(0.5) (libadwaita _header-bar.scss:46)", |_d| n(0.5), "theme.rs", "const BACKDROP_CONTENT_OPACITY: f32 = 0.5;", |_d| n(crate::theme::BACKDROP_CONTENT_OPACITY)),
        src!("backdrop.toolbar.content", "toolbarview .top-bar:backdrop > * filter opacity(.5) (libadwaita _toolbars.scss:131)", |_d| n(0.5), "theme.rs", "const BACKDROP_CONTENT_OPACITY: f32 = 0.5;", |_d| n(crate::theme::BACKDROP_CONTENT_OPACITY)),
        src!("brushsettings.rail.row.radius", ".brush-settings-rail list.navigation-sidebar > row border-radius 6px", |_d| n(6.0), "components/form.rs", "if m.panel { m.f.panel_nav_radius }", |d| n(fit(d.theme.metrics.form.panel_nav_radius))),
        src!("brushsettings.tip.radius", ".brush-settings-panel button.brush-tip-tile border-radius 6px", |_d| n(6.0), "components/form.rs", "Radii::uniform(m.f.well_radius)", |d| n(fit(d.theme.metrics.form.well_radius))),
        src!("brushsettings.tip.size", ".brush-settings-panel button.brush-tip-tile min 42x42", |_d| n(42.0), "components/form.rs", "let [tile, gap, _] = self.f.well_tile;", |d| n(d.theme.metrics.form.well_tile[0])),
    ]
}

fn misc_widgets() -> Vec<Row> {
    use ctk::SeparatorCatalog;
    vec![
        row!("progress.track.height", "progressbar.horizontal > trough min-height 8px", |_d| n(8.0), |d| n(d.theme.progress_style(SurfaceTone::Opaque).track_height)),
        row!("progress.fill", "progressbar > trough > progress background accent-bg-color", |d| c(d.hex(d.pal.accent)), |d| c(d.theme.progress_style(SurfaceTone::Opaque).fill)),
        row!("separator.thickness", "separator min-width 1px", |_d| n(1.0), |d| n(d.theme.separator_style(crate::theme::CapySeparator::Border, SurfaceTone::Opaque).thickness)),
        row!("separator.color", "separator background color-mix(currentColor var(--border-opacity)) panel scope", |d| c(d.glass(d.pal.lines.panel.border)), |d| c(d.theme.separator_style(crate::theme::CapySeparator::Border, SurfaceTone::Opaque).color)),
    ]
}
