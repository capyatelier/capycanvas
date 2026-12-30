use ctk::{ButtonCatalog, CheckboxCatalog, DialogCatalog, Interaction, MenuCatalog, SegmentedCatalog, SurfaceCatalog, SurfaceTone, TabBarCatalog, TextInputCatalog, ToggleCatalog, TooltipCatalog};
use ctk::style::ButtonStyle;
use ctk::widget::TextFieldKind;
use ctk_scene::{Color, ShapeKind};
use layer_ui::{LEGACY_CSS_CORNER_FIT, UI_TEXT_PX};

use super::{Ctx, Have, OWNER_BUBBLE_GLASS, OWNER_COMMAND_GRID, OWNER_DIALOG_RADIUS, OWNER_MENU_GLASS, OWNER_SQUIRCLE, OWNER_SWITCHER, Row, c, eff, n, s};
use crate::theme::{CapyButton, CapyCheckbox, CapyDialog, CapyMenu, CapySegmented, CapySurface, CapyTabBar, CapyTextInput, CapyToggle};

const REST: Interaction = Interaction::NONE;
const HOVER: Interaction = Interaction::HOVER;
const PRESS: Interaction = Interaction::PRESSED;
const SEL: Interaction = Interaction::SELECTED;
const DIS: Interaction = Interaction::DISABLED;
const FOCUS: Interaction = Interaction::FOCUSED;

pub(super) const PINNED: &[(&str, usize)] = &[];
pub(super) const PINNED_DELIBERATE: &[(&str, usize)] = &[("brushsettings", 1), ("bubble", 1), ("button", 2), ("chip", 1), ("dialog", 5), ("form", 3), ("layout", 4), ("menu", 6), ("surface", 4)];

fn btn(d: &Ctx, class: CapyButton, state: Interaction) -> ButtonStyle {
    d.theme.button_style(class, SurfaceTone::Opaque, state)
}

fn field(d: &Ctx, class: CapyTextInput, kind: TextFieldKind, state: Interaction) -> ctk::style::TextInputStyle {
    d.theme.text_input_style(class, kind, SurfaceTone::Opaque, state)
}

pub(super) fn all() -> Vec<Row> {
    let mut rows = Vec::new();
    rows.extend(buttons());
    rows.extend(fields());
    rows.extend(toggles());
    rows.extend(surfaces());
    rows.extend(tabs());
    rows.extend(segmented());
    rows.extend(popups());
    rows.extend(super::rows_source::all());
    rows
}

fn buttons() -> Vec<Row> {
    vec![
        row!("button.response.rest.fill", "dialog.alert .response-area > button, adw button background 10% of dialog fg", |d| c(d.native_fg().with_alpha(d.native_fg().0[3] * 0.10)), |d| c(btn(d, CapyButton::Response, REST).fill)),
        row!("button.response.hover.fill", "dialog.alert .response-area > button:hover, adw 15%", |d| c(d.native_fg().with_alpha(d.native_fg().0[3] * 0.15)), |d| c(btn(d, CapyButton::Response, HOVER).fill)),
        row!("button.response.active.fill", "dialog.alert .response-area > button:active, adw 30%", |d| c(d.native_fg().with_alpha(d.native_fg().0[3] * 0.30)), |d| c(btn(d, CapyButton::Response, PRESS).fill)),
        row!("button.response.radius", "dialog.alert .response-area > button border-radius 12px", |_d| n(12.0), |d| n(eff(btn(d, CapyButton::Response, REST).radius, btn(d, CapyButton::Response, REST).shape))),
        deliberate!("button.response.shape", "dialog.alert .response-area > button circular arc corners", |_d| s(ShapeKind::Circle), OWNER_SQUIRCLE, |d| s(btn(d, CapyButton::Response, REST).shape)),
        row!("button.response.pad_x", "dialog.alert .response-area > button padding 10px 20px", |_d| n(20.0), |d| n(btn(d, CapyButton::Response, REST).pad_x)),
        row!("button.response.weight", "adw button font-weight bold", |_d| n(700.0), |d| n(btn(d, CapyButton::Response, REST).text.weight)),
        row!("button.response.size", "window font-size var(--ui-text-size) 11pt", |_d| n(UI_TEXT_PX), |d| n(btn(d, CapyButton::Response, REST).text.size)),
        row!("button.response.color", "dialog.alert sheet color dialog-fg-color", |d| c(d.native_fg()), |d| c(btn(d, CapyButton::Response, REST).text_color)),
        row!("button.response.disabled.opacity", "adw button:disabled filter opacity(--disabled-opacity 50%)", |d| c(d.native_fg().with_alpha(d.native_fg().0[3] * 0.5)), |d| c(btn(d, CapyButton::Response, DIS).text_color)),
        row!("button.responsesuggested.rest.fill", "dialog.alert button.suggested-action background accent-bg-color", |d| c(d.hex(d.pal.accent)), |d| c(btn(d, CapyButton::ResponseSuggested, REST).fill)),
        row!("button.responsesuggested.hover.fill", "button.suggested-action:hover image(10% of currentColor accent-fg)", |d| c(d.over(d.hex(d.pal.accent), d.hex(d.pal.accent_foreground).with_alpha(0.10))), |d| c(btn(d, CapyButton::ResponseSuggested, HOVER).fill)),
        row!("button.responsesuggested.active.fill", "button.suggested-action:active image(RGB(0 0 6/20%))", |d| c(d.over(d.hex(d.pal.accent), crate::theme::color_from_hex(layer_color::HexColor([0, 0, 6]), 0.20))), |d| c(btn(d, CapyButton::ResponseSuggested, PRESS).fill)),
        row!("button.responsesuggested.color", "button.suggested-action color accent-fg-color", |d| c(d.hex(d.pal.accent_foreground)), |d| c(btn(d, CapyButton::ResponseSuggested, REST).text_color)),
        row!("button.responsesuggested.radius", "dialog.alert .response-area > button border-radius 12px", |_d| n(12.0), |d| n(eff(btn(d, CapyButton::ResponseSuggested, REST).radius, btn(d, CapyButton::ResponseSuggested, REST).shape))),
        deliberate!("button.responsesuggested.shape", "dialog.alert .response-area > button.suggested-action circular arc corners", |_d| s(ShapeKind::Circle), OWNER_SQUIRCLE, |d| s(btn(d, CapyButton::ResponseSuggested, REST).shape)),
        row!("button.destructive.rest.fill", "button.destructive-action background 15% of destructive-color", |d| c(d.theme.palette.destructive.with_alpha(0.15)), |d| c(btn(d, CapyButton::Destructive, REST).fill)),
        row!("button.destructive.hover.fill", "button.destructive-action:hover 20%", |d| c(d.theme.palette.destructive.with_alpha(0.20)), |d| c(btn(d, CapyButton::Destructive, HOVER).fill)),
        row!("button.destructive.active.fill", "button.destructive-action:active 35%", |d| c(d.theme.palette.destructive.with_alpha(0.35)), |d| c(btn(d, CapyButton::Destructive, PRESS).fill)),
        row!("button.destructive.border", "button.destructive-action has no border", |_d| n(0.0), |d| n(btn(d, CapyButton::Destructive, REST).border.width)),
        row!("button.destructive.color", "button.destructive-action color destructive-color", |d| c(d.theme.palette.destructive), |d| c(btn(d, CapyButton::Destructive, REST).text_color)),
        row!("button.raised.rest.fill", ".dialog-footer > button rendered fill (GTK capture 216,216,219 light / 65,65,65 dark) = shared control fill over dialog bg", |d| c(d.over(d.hex(d.pal.settings), d.glass(d.pal.control_fill))), |d| c(btn(d, CapyButton::Raised, REST).fill)),
        row!("button.raised.hover.fill", ".dialog-footer > button:hover rendered fill (GTK capture 202,202,204 light / 71,71,71 dark; token values allow the ctk renderer offset)", |d| c(Color::from_rgb_u8(if d.dark { [69, 69, 69] } else { [204, 204, 205] }, 1.0)), |d| c(btn(d, CapyButton::Raised, HOVER).fill)),
        row!("button.raised.active.fill", ".dialog-footer > button:active rendered fill (GTK capture 162,162,165 light / 91,91,91 dark; token values allow the ctk renderer offset)", |d| c(Color::from_rgb_u8(if d.dark { [89, 89, 89] } else { [164, 164, 167] }, 1.0)), |d| c(btn(d, CapyButton::Raised, PRESS).fill)),
        row!("button.raised.radius", ".dialog-footer > button border-radius var(--control-radius) 13*0.54", |_d| n(13.0 * LEGACY_CSS_CORNER_FIT), |d| n(eff(btn(d, CapyButton::Raised, REST).radius, btn(d, CapyButton::Raised, REST).shape))),
        row!("button.raised.pad_x", ".dialog-footer > button padding 0 16px", |_d| n(16.0), |d| n(btn(d, CapyButton::Raised, REST).pad_x)),
        row!("button.raised.weight", ".dialog-footer > button font-weight 500", |_d| n(500.0), |d| n(btn(d, CapyButton::Raised, REST).text.weight)),
        row!("button.raised.color", ".dialog-footer button color window-fg-color", |d| c(d.text()), |d| c(btn(d, CapyButton::Raised, REST).text_color)),
        row!("button.suggested.rest.fill", "dialog button.suggested-action background accent-bg-color", |d| c(d.hex(d.pal.accent)), |d| c(btn(d, CapyButton::Suggested, REST).fill)),
        row!("button.suggested.hover.fill", "button.suggested-action:hover image(10% currentColor)", |d| c(d.over(d.hex(d.pal.accent), d.hex(d.pal.accent_foreground).with_alpha(0.10))), |d| c(btn(d, CapyButton::Suggested, HOVER).fill)),
        row!("button.suggested.radius", ".dialog-footer > button border-radius var(--control-radius)", |_d| n(13.0 * LEGACY_CSS_CORNER_FIT), |d| n(eff(btn(d, CapyButton::Suggested, REST).radius, btn(d, CapyButton::Suggested, REST).shape))),
        row!("button.suggested.pad_x", ".dialog-footer > button padding 0 16px", |_d| n(16.0), |d| n(btn(d, CapyButton::Suggested, REST).pad_x)),
        row!("button.suggested.weight", ".dialog-footer > button font-weight 500", |_d| n(500.0), |d| n(btn(d, CapyButton::Suggested, REST).text.weight)),
        row!("button.alertcontrol.rest.fill", "dialog.alert sheet button adw 10% of dialog fg", |d| c(d.native_fg().with_alpha(d.native_fg().0[3] * 0.10)), |d| c(btn(d, CapyButton::AlertControl, REST).fill)),
        row!("button.alertcontrol.hover.fill", "dialog.alert sheet button:hover adw 15%", |d| c(d.native_fg().with_alpha(d.native_fg().0[3] * 0.15)), |d| c(btn(d, CapyButton::AlertControl, HOVER).fill)),
        row!("button.alertcontrol.radius", ".dialog-footer > button border-radius var(--control-radius)", |_d| n(13.0 * LEGACY_CSS_CORNER_FIT), |d| n(eff(btn(d, CapyButton::AlertControl, REST).radius, btn(d, CapyButton::AlertControl, REST).shape))),
        row!("button.standard.rest.fill", "button.flat background transparent", |_d| c(ctk_scene::Color::TRANSPARENT), |d| c(btn(d, CapyButton::Standard, REST).fill)),
        row!("button.standard.hover.fill", "button.flat:hover color-mix(currentColor 7%)", |d| c(d.fg(0.07)), |d| c(btn(d, CapyButton::Standard, HOVER).fill)),
        row!("button.standard.active.fill", "button.flat:active color-mix(currentColor 16%)", |d| c(d.fg(0.16)), |d| c(btn(d, CapyButton::Standard, PRESS).fill)),
        row!("button.standard.checked.fill", "button.flat:checked color-mix(currentColor 10%) / .selection-modes button:checked var(--selection-bg)", |d| c(d.glass(d.pal.glass.selection)), |d| c(btn(d, CapyButton::Standard, SEL).fill)),
        row!("button.standard.radius", ".dock-panel button border-radius var(--control-radius)", |_d| n(13.0 * LEGACY_CSS_CORNER_FIT), |d| n(eff(btn(d, CapyButton::Standard, REST).radius, btn(d, CapyButton::Standard, REST).shape))),
        row!("button.standard.pad_x", ".dock-panel button padding 0 var(--panel-field-padding)", |_d| n(6.0), |d| n(btn(d, CapyButton::Standard, REST).pad_x)),
        row!("button.standard.weight", "adw button font-weight bold (picker-dialog button 400)", |_d| n(400.0), |d| n(btn(d, CapyButton::Standard, REST).text.weight)),
        row!("button.standard.disabled.opacity", "adw button:disabled filter opacity(50%)", |d| c(d.text().with_alpha(0.5)), |d| c(btn(d, CapyButton::Standard, DIS).text_color)),
        row!("button.header.hover.fill", ".window-bar .header-tool:hover image(alpha(window-fg, .10))", |d| c(d.fg(0.10)), |d| c(btn(d, CapyButton::Header, HOVER).fill)),
        row!("button.header.active.fill", ".window-bar .header-tool:active image(alpha(window-fg, .16))", |d| c(d.fg(0.16)), |d| c(btn(d, CapyButton::Header, PRESS).fill)),
        row!("button.header.selected.fill", ".window-bar .header-tool.selected-tool background-image var(--header-selection)", |d| c(d.glass(d.pal.glass.header_selection)), |d| c(btn(d, CapyButton::Header, SEL).fill)),
                row!("button.pill.selected.fill", "window.glass .workspace-switcher button:checked background var(--glass-switcher-selection)", |d| c(d.glass(d.pal.glass.switcher_selection)), |d| c(btn(d, CapyButton::Pill, SEL).fill)),
        row!("button.pill.selected.hover.fill", ".choice-well button:checked:hover:not(:active):not(:disabled) background var(--header-selection-hover)", |d| c(d.hex(d.pal.header_selection_hover)), |d| c(btn(d, CapyButton::Pill, SEL | HOVER).fill)),
        row!("button.pill.hover.fill", ".choice-well button:hover:not(:checked) image(alpha(window-fg,.08))", |d| c(d.fg(0.08)), |d| c(btn(d, CapyButton::Pill, HOVER).fill)),
        row!("button.pill.active.fill", ".choice-well button:active image(alpha(window-fg,.16))", |d| c(d.fg(0.16)), |d| c(btn(d, CapyButton::Pill, PRESS).fill)),
        row!("button.pill.pad_x", ".choice-well button padding 0 8px", |_d| n(8.0), |d| n(btn(d, CapyButton::Pill, REST).pad_x)),
        row!("button.pill.weight", ".choice-well button font-weight 500", |_d| n(500.0), |d| n(btn(d, CapyButton::Pill, REST).text.weight)),
        row!("button.windowclose.rest.fill", "windowcontrols > button.close adw 10% of window fg", |d| c(d.fg(0.10)), |d| c(btn(d, CapyButton::WindowClose, REST).fill)),
        row!("button.windowclose.hover.fill", "windowcontrols > button:hover adw 15%", |d| c(d.fg(0.15)), |d| c(btn(d, CapyButton::WindowClose, HOVER).fill)),
        row!("button.windowclose.active.fill", "windowcontrols > button:active adw 30%", |d| c(d.fg(0.30)), |d| c(btn(d, CapyButton::WindowClose, PRESS).fill)),
        row!("button.windowclose.diameter", "windowcontrols > button min-width 24px (adw)", |_d| n(12.0), |d| n(btn(d, CapyButton::WindowClose, REST).radius)),
    ]
}

fn dim_over(d: &Ctx, base: ctk_scene::Color, fg: ctk_scene::Color, opacity: f32) -> ctk_scene::Color {
    d.over(base, fg.with_alpha(fg.0[3] * opacity))
}

fn fields() -> Vec<Row> {
    use CapyTextInput::{Alert, Field, Page, Spin};
    use TextFieldKind::{Search, Text};
    vec![
        row!("field.panel.rest.fill", ".number-control entry.number-entry, .dock-panel entry background var(--input-bg)", |d| c(d.hex(d.pal.input)), |d| c(field(d, Field, Text, REST).fill)),
        row!("field.panel.height", ".dock-panel entry min-height var(--panel-control-height) 26", |_d| n(26.0), |d| n(field(d, Field, Text, REST).height)),
        row!("field.panel.radius", ".number-control entry.number-entry border-radius var(--control-radius) 13*0.54", |_d| n(13.0 * LEGACY_CSS_CORNER_FIT), |d| n(eff(field(d, Field, Text, REST).radius, ShapeKind::Squircle))),
        row!("field.panel.pad_x", ".dock-panel .number-control entry.number-entry padding 0 6px", |_d| n(6.0), |d| n(field(d, Field, Text, REST).pad_x)),
        row!("field.panel.text.color", "window color var(--window-fg-color)", |d| c(d.text()), |d| c(field(d, Field, Text, REST).text_color)),
        row!("field.panel.text.size", "window, label, text font-size var(--ui-text-size)", |_d| n(UI_TEXT_PX), |d| n(field(d, Field, Text, REST).text.size)),
        row!("field.panel.text.weight", ".number-control entry.number-entry font-weight 400", |_d| n(400.0), |d| n(field(d, Field, Text, REST).text.weight)),
        row!("field.panel.placeholder", "entry > text > placeholder opacity var(--dim-opacity) 55% over input bg", |d| c(dim_over(d, d.hex(d.pal.input), d.text(), 0.55)), |d| c(d.over(d.hex(d.pal.input), field(d, Field, Text, REST).placeholder_color))),
        row!("field.panel.selection", "selection:focus-within accent-bg-color 30%", |d| c(d.hex(d.pal.accent).with_alpha(0.30)), |d| c(field(d, Field, Text, REST).selection_fill)),
        row!("field.panel.caret.color", "entry caret-color currentColor", |d| c(d.text()), |d| c(field(d, Field, Text, REST).caret_color)),
        row!("field.panel.caret.width", "gtk caret 1px", |_d| n(1.0), |d| n(field(d, Field, Text, REST).caret_width)),
        row!("field.panel.focus.width", "entry:focus-within outline-width 2px", |_d| n(2.0), |d| n(field(d, Field, Text, FOCUS).focus_ring.map_or(0.0, |r| r.width))),
        row!("field.panel.focus.offset", "entry:focus-within outline-offset -2px", |_d| n(-2.0), |d| n(field(d, Field, Text, FOCUS).focus_ring.map_or(0.0, |r| r.offset))),
        row!("field.panel.focus.opacity", "entry:focus-within outline-color accent-color 50%", |_d| n(0.5), |d| n(field(d, Field, Text, FOCUS).focus_ring.map_or(0.0, |r| r.color.0[3]))),
        row!("field.panel.focus.color", "entry:focus-within outline-color --accent-color (oklab standalone accent)", |d| c(d.theme.palette.standalone_accent), |d| c(field(d, Field, Text, FOCUS).focus_ring.map_or(ctk_scene::Color::TRANSPARENT, |r| r.color.with_alpha(1.0)))),
        row!("field.panel.error.width", ".number-control.error entry box-shadow inset 0 0 0 var(--field-error-width)", |_d| n(1.0), |d| n(field(d, Field, Text, REST).error_border.width)),
        row!("field.panel.error.color", ".number-control.error entry --field-error-color rgb(238 85 85)", |_d| c(ctk_scene::Color::from_rgb_u8([0xee, 0x55, 0x55], 1.0)), |d| c(field(d, Field, Text, REST).error_border.color)),
        row!("field.panel.disabled.fill", "entry:disabled filter opacity(--disabled-opacity 50%)", |d| c(d.hex(d.pal.input).with_alpha(0.5)), |d| c(field(d, Field, Text, DIS).fill)),
        row!("field.panel.disabled.text", "entry:disabled filter opacity(50%)", |d| c(d.text().with_alpha(0.5)), |d| c(field(d, Field, Text, DIS).text_color)),
        row!("field.panel.hover.fill", "entry has no hover rule (adw entry)", |d| c(d.hex(d.pal.input)), |d| c(field(d, Field, Text, HOVER).fill)),
        row!("field.dialog.rest.fill", ".new-drawing-dialog entry color-mix(window-fg var(--field-fill-opacity) 7%)", |d| c(d.fg(0.07)), |d| c(field(d, Alert, Text, REST).fill)),
        row!("field.dialog.height", ".new-drawing-dialog entry min-height var(--field-height) 34", |_d| n(34.0), |d| n(field(d, Alert, Text, REST).height)),
        row!("field.dialog.radius", ".new-drawing-dialog entry border-radius var(--control-radius) 13*0.54", |_d| n(13.0 * LEGACY_CSS_CORNER_FIT), |d| n(eff(field(d, Alert, Text, REST).radius, ShapeKind::Squircle))),
        row!("field.dialog.pad_x", ".new-drawing-dialog entry padding 0 10px", |_d| n(10.0), |d| n(field(d, Alert, Text, REST).pad_x)),
        row!("field.dialog.text.color", "adw dialog sheet color window-fg-color", |d| c(d.text()), |d| c(field(d, Alert, Text, REST).text_color)),
        row!("field.dialog.focus.width", "entry:focus-within outline-width 2px", |_d| n(2.0), |d| n(field(d, Alert, Text, FOCUS).focus_ring.map_or(0.0, |r| r.width))),
        row!("field.dialog.disabled.fill", "entry:disabled filter opacity 50%", |d| c(d.fg(0.07 * 0.5)), |d| c(field(d, Alert, Text, DIS).fill)),
        row!("field.page.rest.fill", "SearchEntry in a Preferences page rendered fill (GTK capture 216,216,219 light / 65,65,65 dark) = shared control fill over dialog bg", |d| c(d.over(d.hex(d.pal.settings), d.glass(d.pal.control_fill))), |d| c(field(d, Page, Text, REST).fill)),
        row!("field.page.height", "adw entry min-height 34", |_d| n(34.0), |d| n(field(d, Page, Text, REST).height)),
        row!("field.page.radius", "adw entry border-radius 9px", |_d| n(9.0), |d| n(eff(field(d, Page, Text, REST).radius, ShapeKind::Squircle))),
        row!("field.page.pad_x", "adw entry padding-left/right 9px", |_d| n(9.0), |d| n(field(d, Page, Text, REST).pad_x)),
        row!("field.search.height", "adw searchentry min-height 34 (.command-bar entry)", |_d| n(34.0), |d| n(field(d, Field, Search, REST).height)),
        row!("field.search.icon", "entry > image -gtk-icon-size 16px", |_d| n(16.0), |d| n(field(d, Field, Search, REST).icon.map_or(0.0, |i| i.1))),
        row!("field.search.fill", ".command-bar entry background var(--input-bg)", |d| c(d.hex(d.pal.input)), |d| c(field(d, Field, Search, REST).fill)),
        row!("field.search.radius", "adw searchentry border-radius 9px (.filter-picker-header entry var(--control-radius))", |_d| n(9.0), |d| n(eff(field(d, Field, Search, REST).radius, ShapeKind::Squircle))),
        row!("field.spin.rest.fill", ".new-drawing-field button.number-value, entry.number-entry background none", |_d| c(ctk_scene::Color::TRANSPARENT), |d| c(field(d, Spin, Text, REST).fill)),
    ]
}

fn toggles() -> Vec<Row> {
    vec![
        row!("switch.row.width", "switch min-width: knob 20*2 + padding 3*2 + 2*... adw 46px", |_d| n(46.0), |d| n(d.theme.toggle_style(CapyToggle::Row, SurfaceTone::Opaque, REST).width)),
        row!("switch.row.height", "adw switch 20 + 2*3 padding = 26", |_d| n(26.0), |d| n(d.theme.toggle_style(CapyToggle::Row, SurfaceTone::Opaque, REST).height)),
        row!("switch.row.knob", "switch > slider min-width 20px", |_d| n(20.0), |d| n(d.theme.toggle_style(CapyToggle::Row, SurfaceTone::Opaque, REST).knob_diameter)),
        row!("switch.row.off.track", "switch background 15% of currentColor", |d| c(d.over(d.hex(d.pal.settings), d.fg(0.15))), |d| c(d.over(d.hex(d.pal.settings), d.theme.toggle_style(CapyToggle::Row, SurfaceTone::Opaque, REST).track_fill))),
        row!("switch.row.off.hover.track", "switch:hover 20%", |d| c(d.over(d.hex(d.pal.settings), d.fg(0.20))), |d| c(d.over(d.hex(d.pal.settings), d.theme.toggle_style(CapyToggle::Row, SurfaceTone::Opaque, HOVER).track_fill))),
        row!("switch.row.on.track", "switch:checked background accent-bg-color", |d| c(d.hex(d.pal.accent)), |d| c(d.theme.toggle_style(CapyToggle::Row, SurfaceTone::Opaque, SEL).track_fill)),
        row!("switch.row.knob.fill", "switch > slider color-mix(white 80%, view-bg) (checked white)", |_d| c(ctk_scene::Color::WHITE), |d| c(d.theme.toggle_style(CapyToggle::Row, SurfaceTone::Opaque, SEL).knob_fill)),
        row!("switch.row.knob.blur", "switch > slider box-shadow 0 2px 4px", |_d| n(4.0), |d| n(d.theme.toggle_style(CapyToggle::Row, SurfaceTone::Opaque, REST).knob_shadow.blur)),
        row!("switch.panel.width", ".dock-panel switch > slider margin 1 -> 2*(20+2)", |_d| n(44.0), |d| n(d.theme.toggle_style(CapyToggle::Panel, SurfaceTone::Opaque, REST).width)),
        row!("switch.panel.height", ".dock-panel switch min-height var(--panel-control-height) 26", |_d| n(26.0), |d| n(d.theme.toggle_style(CapyToggle::Panel, SurfaceTone::Opaque, REST).height)),
        row!("switch.panel.knob", ".dock-panel switch > slider min-width var(--panel-switch-knob) 20", |_d| n(20.0), |d| n(d.theme.toggle_style(CapyToggle::Panel, SurfaceTone::Opaque, REST).knob_diameter)),
        row!("switch.panel.off.track", "switch background 15% of window fg over panel", |d| c(d.over(d.hex(d.pal.panel), d.fg(0.15))), |d| c(d.over(d.hex(d.pal.panel), d.theme.toggle_style(CapyToggle::Panel, SurfaceTone::Opaque, REST).track_fill))),
        row!("switch.panel.on.track", "switch:checked background accent-bg-color", |d| c(d.hex(d.pal.accent)), |d| c(d.theme.toggle_style(CapyToggle::Panel, SurfaceTone::Opaque, SEL).track_fill)),
        row!("switch.panel.disabled", "switch:disabled filter opacity 50%", |d| c(d.hex(d.pal.accent).with_alpha(0.5)), |d| c(d.theme.toggle_style(CapyToggle::Panel, SurfaceTone::Opaque, SEL | DIS).track_fill)),
        row!("check.panel.size", ".dock-panel checkbutton check min-width 16px", |_d| n(16.0), |d| n(d.theme.checkbox_style(CapyCheckbox::Standard, SurfaceTone::Opaque, REST).box_size)),
        row!("check.panel.radius", ".dock-panel checkbutton check border-radius 4px", |_d| n(4.0), |d| n(eff(d.theme.checkbox_style(CapyCheckbox::Standard, SurfaceTone::Opaque, REST).box_radius, ShapeKind::Squircle))),
        row!("check.panel.off.ring", "check box-shadow inset 0 0 0 2px 15% currentColor", |d| c(d.fg(0.15)), |d| c(d.theme.checkbox_style(CapyCheckbox::Standard, SurfaceTone::Opaque, REST).box_border.color)),
        row!("check.panel.off.ring.width", "check box-shadow inset 2px", |_d| n(2.0), |d| n(d.theme.checkbox_style(CapyCheckbox::Standard, SurfaceTone::Opaque, REST).box_border.width)),
        row!("check.panel.on.fill", "check:checked background accent-bg-color", |d| c(d.hex(d.pal.accent)), |d| c(d.theme.checkbox_style(CapyCheckbox::Standard, SurfaceTone::Opaque, SEL).box_fill)),
        row!("check.panel.icon", ".dock-panel checkbutton check -gtk-icon-size 16px", |_d| n(16.0), |d| n(d.theme.checkbox_style(CapyCheckbox::Standard, SurfaceTone::Opaque, SEL).check_size)),
        row!("check.dialog.size", "adw check min 14 + padding 3*2 = 20", |_d| n(20.0), |d| n(d.theme.checkbox_style(CapyCheckbox::Dialog, SurfaceTone::Opaque, REST).box_size)),
        row!("check.dialog.radius", "adw check border-radius 6px", |_d| n(6.0), |d| n(eff(d.theme.checkbox_style(CapyCheckbox::Dialog, SurfaceTone::Opaque, REST).box_radius, ShapeKind::Squircle))),
        row!("check.dialog.icon", "adw check -gtk-icon-size 14px", |_d| n(14.0), |d| n(d.theme.checkbox_style(CapyCheckbox::Dialog, SurfaceTone::Opaque, SEL).check_size)),
        row!("check.dialog.hover.ring", "check:not(:checked):hover box-shadow inset 0 0 0 2px 20% currentColor", |d| c(d.fg(0.20)), |d| c(d.theme.checkbox_style(CapyCheckbox::Dialog, SurfaceTone::Opaque, HOVER).box_border.color)),
        row!("check.dialog.press.fill", "check:not(:checked):active background 25% currentColor", |d| c(d.fg(0.25)), |d| c(d.theme.checkbox_style(CapyCheckbox::Dialog, SurfaceTone::Opaque, PRESS).box_fill)),
        row!("check.dialog.disabled.ring", "check:disabled filter opacity 50%", |d| c(d.fg(0.15 * 0.5)), |d| c(d.theme.checkbox_style(CapyCheckbox::Dialog, SurfaceTone::Opaque, DIS).box_border.color)),
    ]
}

fn surface(d: &Ctx, class: CapySurface) -> ctk::style::GlassSurfaceStyle {
    d.theme.surface_style(class, SurfaceTone::Glass)
}

fn without_backdrop(d: &Ctx, class: CapySurface) -> ctk_scene::Color {
    let style = surface(d, class);
    style.contrast.map_or(style.tint, |fill| fill.fallback)
}

fn surfaces() -> Vec<Row> {
    use CapySurface::*;
    vec![
        row!("surface.panel.tint", "window.glass .dock-panel background var(--glass-panel)", |d| c(d.glass(d.pal.glass.panel)), |d| c(surface(d, Panel).tint)),
        row!("surface.panel.radius", ".dock-panel border-radius var(--surface-radius) calc(18px*fit)", |_d| n(18.0 * LEGACY_CSS_CORNER_FIT), |d| n(eff(surface(d, Panel).radius, ShapeKind::Squircle))),
        row!("surface.panel.shadow.blur", ".dock-panel box-shadow 0 2px 8px alpha(black,.16)", |_d| n(8.0), |d| n(surface(d, Panel).shadow.blur_radius)),
        row!("surface.panel.shadow.offset", ".dock-panel box-shadow 0 2px", |_d| n(2.0), |d| n(surface(d, Panel).shadow.offset[1])),
        row!("surface.panel.shadow.alpha", ".dock-panel box-shadow alpha(black,.16)", |_d| n(0.16), |d| n(surface(d, Panel).shadow.color.0[3])),
        row!("surface.panel.border", ".dock-panel has no border", |_d| n(0.0), |d| n(surface(d, Panel).border.width)),
        row!("surface.headerbar.tint", ".window-bar .header-bar glass sets its own body; without a backdrop it shows the window background", |d| c(d.hex(d.pal.bg)), |d| c(without_backdrop(d, HeaderBar))),
        row!("surface.headerbar.shadow", ".window-bar .header-bar no shadow", |_d| n(0.0), |d| n(surface(d, HeaderBar).shadow.blur_radius)),
        row!("surface.headerbar.radius", ".window-bar .header-bar border-radius var(--header-radius) 18*fit", |_d| n(18.0 * LEGACY_CSS_CORNER_FIT), |d| n(eff(surface(d, HeaderBar).radius, ShapeKind::Squircle))),
        row!("surface.headerdocumenttab.tint", "window.glass .document-tab.selected background var(--glass-document-tab)", |d| c(d.glass(d.pal.glass.document_tab)), |d| c(surface(d, HeaderDocumentTab).tint)),
        deliberate!("surface.headerworkspaces.tint", ".window-bar .workspace-switcher glass steps away from the text; without a backdrop it shows the tab bar", |d| c(d.hex(d.pal.tabbar)), OWNER_SWITCHER, |d| c(without_backdrop(d, HeaderWorkspaces))),
        row!("surface.zenbutton.tint", ".zen-capy glass sets its own body; without a backdrop it shows the window background", |d| c(d.hex(d.pal.bg)), |d| c(without_backdrop(d, HeaderBar))),
        row!("surface.zenbutton.radius", ".zen-capy border-radius var(--header-radius)", |_d| n(18.0 * LEGACY_CSS_CORNER_FIT), |d| n(eff(surface(d, HeaderBar).radius, ShapeKind::Squircle))),
        row!("surface.collapsedcolumn.tint", "window.glass .dock-panel.collapsed-column background var(--glass-panel)", |d| c(d.glass(d.pal.glass.panel)), |d| c(surface(d, CollapsedColumn).tint)),
        deliberate!("surface.bubbleface.tint", "window.glass .tool-bubble background-color var(--glass-panel)", |d| c(d.glass(d.pal.glass.panel)), OWNER_BUBBLE_GLASS, |d| c(surface(d, BubbleFace).tint)),
        deliberate!("surface.bubbleselected.tint", "window.glass .tool-bubble.selected-tool glass-panel + image(--glass-selection)", |d| c(d.over(d.glass(d.pal.glass.panel), d.glass(d.pal.glass.selection))), OWNER_BUBBLE_GLASS, |d| c(surface(d, BubbleFaceSelected).tint)),
        deliberate!("surface.bubblereadout.tint", "window.glass .bubble-readout background-color var(--glass-panel)", |d| c(d.glass(d.pal.glass.panel)), OWNER_BUBBLE_GLASS, |d| c(surface(d, BubbleReadout).tint)),
        row!("surface.bubblehalo.shadow", ".tool-bubble box-shadow none", |_d| n(0.0), |d| n(surface(d, BubbleHalo).shadow.blur_radius)),
        row!("surface.bridge.tint", "window.glass .drawer-connection color var(--glass-panel)", |d| c(d.glass(d.pal.glass.panel)), |d| c(surface(d, Bridge).tint)),
        row!("surface.bridge.radius", ".drawer-connection joins panel edges (no radius)", |_d| n(0.0), |d| n(surface(d, Bridge).radius)),
    ]
}

fn tab(d: &Ctx, class: CapyTabBar, state: Interaction) -> ctk::style::TabBarStyle {
    d.theme.tab_bar_style(class, SurfaceTone::Glass, state)
}

fn selected_document_tab(d: &Ctx, state: Interaction) -> ctk_scene::Color {
    let style = tab(d, CapyTabBar::Document, SEL | state);
    if style.selected_contrast.is_some() { d.over(d.theme.palette.document_tab_glass, style.tab_fill) } else { style.tab_fill }
}

fn tabs() -> Vec<Row> {
    use CapyTabBar::{Dock, Document};
    vec![
        row!("tab.dock.rest.fill", ".dock-tabs button background transparent", |_d| c(ctk_scene::Color::TRANSPARENT), |d| c(tab(d, Dock, REST).tab_fill)),
        row!("tab.dock.hover.fill", "panel_tabs.rs:118 hover fill button color alpha 0.08", |d| c(d.text().with_alpha(0.08)), |d| c(tab(d, Dock, HOVER).tab_fill)),
        row!("tab.dock.selected.fill", ".dock-tabs button.selected-tool + .tab-foot-tint color var(--glass-panel)", |d| c(d.glass(d.pal.glass.panel)), |d| c(tab(d, Dock, SEL).tab_fill)),
        row!("tab.dock.height", ".dock-tabs button min-height 28 + padding 4*2 = 36 (TAB_BAR_HEIGHT)", |_d| n(36.0), |d| n(d.theme.metrics.tab_bar_height)),
        row!("tab.dock.pad_x", ".dock-tabs button padding 4px 8px", |_d| n(8.0), |d| n(tab(d, Dock, REST).pad_x)),
        row!("tab.dock.text.weight", "button font-weight bold (dock tab label, adw button)", |_d| n(700.0), |d| n(tab(d, Dock, REST).text.weight)),
        row!("tab.dock.strip.fill", "window.glass .tab-strip-end background var(--glass-strip)", |d| c(d.glass(d.pal.glass.strip)), |d| c(tab(d, Dock, REST).strip_fill)),
        row!("tab.dock.minwidth.icononly", ".dock-tabs button.icon-only-tab min-width 20px + padding 8*2", |_d| n(36.0), |d| n(d.theme.metrics.tab_icon_only_width)),
        row!("tab.document.rest.fill", ".document-tab background-color transparent", |_d| c(ctk_scene::Color::TRANSPARENT), |d| c(tab(d, Document, REST).tab_fill)),
        row!("tab.document.hover.fill", ".document-tab.hovered image(alpha(currentColor,.07))", |d| c(d.text().with_alpha(0.07)), |d| c(tab(d, Document, HOVER).tab_fill)),
        row!("tab.document.active.fill", ".document-tab:active image(alpha(currentColor,.16))", |d| c(d.text().with_alpha(0.16)), |d| c(tab(d, Document, PRESS).tab_fill)),
        row!("tab.document.selected.fill", "window.glass .document-tab.selected background-color var(--glass-document-tab)", |d| c(d.glass(d.pal.glass.document_tab)), |d| c(selected_document_tab(d, REST))),
        row!("tab.document.selected.hover.fill", ".document-tab.selected.hovered image(alpha(currentColor,.03))", |d| c(d.over(d.glass(d.pal.glass.document_tab), d.text().with_alpha(0.03))), |d| c(selected_document_tab(d, HOVER))),
        row!("tab.document.selected.active.fill", ".document-tab.selected:active image(alpha(currentColor,.09))", |d| c(d.over(d.glass(d.pal.glass.document_tab), d.text().with_alpha(0.09))), |d| c(selected_document_tab(d, PRESS))),
        row!("tab.document.text.weight", ".document-tab button.document-tab-select font-weight normal", |_d| n(400.0), |d| n(tab(d, Document, REST).text.weight)),
        row!("tab.document.focus.width", ".document-tab:focus-within:focus-visible outline 2px", |_d| n(2.0), |d| n(tab(d, Document, Interaction::FOCUS_VISIBLE).focus_ring.map_or(0.0, |r| r.width))),
        row!("tab.document.focus.opacity", ".document-tab:focus-within:focus-visible outline alpha(accent,.5)", |_d| n(0.5), |d| n(tab(d, Document, Interaction::FOCUS_VISIBLE).focus_ring.map_or(0.0, |r| r.color.0[3]))),
    ]
}

fn seg(d: &Ctx, class: CapySegmented, state: Interaction) -> ctk::style::SegmentedStyle {
    d.theme.segmented_style(class, SurfaceTone::Glass, state)
}

fn segmented() -> Vec<Row> {
    use CapySegmented::{Flat, Linked, Well};
    vec![
        row!("segmented.well.container.fill", ".picker-dialog .choice-well color-mix(window-fg var(--well-fill-opacity) 6%)", |d| c(d.fg(0.06)), |d| c(seg(d, Well, REST).container_fill)),
        row!("segmented.well.pad", ".picker-dialog .choice-well padding var(--well-pad) 4px", |_d| n(4.0), |d| n(seg(d, Well, REST).pad)),
        row!("segmented.well.container.radius", ".choice-well border-radius calc(18px*fit)", |_d| n(18.0 * LEGACY_CSS_CORNER_FIT), |d| n(eff(seg(d, Well, REST).container_radius, ShapeKind::Squircle))),
        row!("segmented.well.item.radius", ".choice-well button border-radius calc(13px*fit)", |_d| n(13.0 * LEGACY_CSS_CORNER_FIT), |d| n(eff(seg(d, Well, REST).item_radius, ShapeKind::Squircle))),
        row!("segmented.well.item.selected.fill", ".choice-well button:checked background var(--header-selection)", |d| c(d.glass(d.pal.glass.header_selection)), |d| c(seg(d, Well, SEL).item_fill)),
        row!("segmented.well.item.selected.hover.fill", ".choice-well button:checked:hover:not(:active) var(--header-selection-hover)", |d| c(d.hex(d.pal.header_selection_hover)), |d| c(seg(d, Well, SEL | HOVER).item_fill)),
        row!("segmented.well.item.hover.fill", ".choice-well button:hover:not(:checked) image(alpha(window-fg,.08))", |d| c(d.text().with_alpha(0.08)), |d| c(seg(d, Well, HOVER).item_fill)),
        row!("segmented.well.item.active.fill", ".choice-well button:active image(alpha(window-fg,.16))", |d| c(d.text().with_alpha(0.16)), |d| c(seg(d, Well, PRESS).item_fill)),
        row!("segmented.well.text.weight", ".choice-well button font-weight 500", |_d| n(500.0), |d| n(seg(d, Well, REST).text.weight)),
        row!("segmented.well.text.color", ".choice-well button:checked color var(--window-fg-color)", |d| c(d.text()), |d| c(seg(d, Well, SEL).text_color)),
        row!("segmented.linked.selected.fill", ".selection-modes button:checked background var(--glass-selection)", |d| c(d.glass(d.pal.glass.selection)), |d| c(seg(d, Linked, SEL).item_fill)),
        row!("segmented.linked.hover.fill", ".selection-modes button:hover:not(:checked) image(alpha(window-fg,.08))", |d| c(d.text().with_alpha(0.08)), |d| c(seg(d, Linked, HOVER).item_fill)),
        row!("segmented.linked.active.fill", ".selection-modes button:active image(alpha(window-fg,.16))", |d| c(d.text().with_alpha(0.16)), |d| c(seg(d, Linked, PRESS).item_fill)),
        row!("segmented.linked.item.radius", ".selection-modes > button:first-child border-radius var(--control-radius)", |_d| n(13.0 * LEGACY_CSS_CORNER_FIT), |d| n(eff(seg(d, Linked, REST).item_radius, ShapeKind::Squircle))),
        row!("segmented.linked.gap", ".selection-modes > button margin 0 (buttons touch)", |_d| n(0.0), |d| n(seg(d, Linked, REST).gap)),
        row!("segmented.linked.text.weight", "adw button font-weight bold", |_d| n(700.0), |d| n(seg(d, Linked, REST).text.weight)),
        row!("segmented.linked.disabled.fill", "button:disabled filter opacity(50%) over 10% fill", |d| c(d.text().with_alpha(0.05)), |d| c(seg(d, Linked, DIS).item_fill)),
        row!("segmented.linked.disabled.text", "button:disabled filter opacity(50%) over window-fg", |d| c(d.text().with_alpha(0.5)), |d| c(seg(d, Linked, DIS).text_color)),
        row!("segmented.linked.disabled.selected.text", "button:checked:disabled filter opacity(50%) over window-fg", |d| c(d.text().with_alpha(0.5)), |d| c(seg(d, Linked, SEL | DIS).text_color)),
        row!("segmented.flat.selected.fill", "button:checked color-mix(currentColor 10%)", |d| c(d.text().with_alpha(0.10)), |d| c(seg(d, Flat, SEL).item_fill)),
    ]
}

fn popups() -> Vec<Row> {
    vec![
        deliberate!("menu.popover.fill", "popover > contents background-color var(--popover-bg-color) = --capy-panel", |d| c(d.hex(d.pal.panel)), OWNER_MENU_GLASS, |d| c(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, REST).surface.tint)),
        deliberate!("menu.popover.border.width", "popover > contents border 1px", |_d| n(1.0), OWNER_MENU_GLASS, |d| n(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, REST).surface.border.width)),
        deliberate!("menu.popover.border.color", "popover > contents border-color var(--line-popover-border)", |d| c(d.glass(d.pal.lines.popover_border)), OWNER_MENU_GLASS, |d| c(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, REST).surface.border.color)),
        row!("menu.popover.radius", "popover > contents border-radius 15px", |_d| n(15.0), |d| { let m = d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, REST); n(eff(m.surface.radius, m.surface_shape)) }),
        deliberate!("menu.popover.shape", "popover > contents circular arc corners", |_d| s(ShapeKind::Circle), OWNER_SQUIRCLE, |d| s(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, REST).surface_shape)),
        row!("menu.row.height", "popover.menu modelbutton min-height 32px", |_d| n(32.0), |d| n(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, REST).row_height)),
        row!("menu.row.pad_x", "popover.menu modelbutton padding 0 12px", |_d| n(12.0), |d| n(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, REST).item_pad_x)),
        row!("menu.row.radius", "popover.menu modelbutton border-radius 9px", |_d| n(9.0), |d| n(eff(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, REST).item_radius, ShapeKind::Squircle))),
        row!("menu.row.hover.fill", "modelbutton:hover background popover fg 10% (adw)", |d| c(d.native_fg().with_alpha(d.native_fg().0[3] * 0.10)), |d| c(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, HOVER).item_fill)),
        row!("menu.row.active.fill", "modelbutton:active background popover fg 19%?", |d| c(d.native_fg().with_alpha(d.native_fg().0[3] * 0.19)), |d| c(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, PRESS).item_fill)),
        row!("menu.row.text.color", "popover > contents color var(--popover-fg-color)", |d| c(d.native_fg()), |d| c(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, REST).text_color)),
        row!("menu.row.disabled.text", "modelbutton:disabled filter opacity 50%", |d| c(d.native_fg().with_alpha(d.native_fg().0[3] * 0.5)), |d| c(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, DIS).text_color)),
        row!("menu.separator.color", "popover separator color-mix(currentColor var(--border-opacity))", |d| c(d.glass(d.pal.lines.panel.border)), |d| c(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, REST).separator_color)),
        deliberate!("menu.shadow.near.alpha", "popover > contents box-shadow 0 1px 5px 1px RGB(0 0 0/9%)", |_d| n(0.09), OWNER_MENU_GLASS, |d| n(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, REST).surface.shadow.color.0[3])),
        deliberate!("menu.shadow.far.blur", "popover > contents box-shadow 0 2px 14px 3px RGB(0 0 0/5%)", |_d| n(14.0), OWNER_MENU_GLASS, |d| n(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, REST).surface.shadow.blur_radius)),
        row!("menu.text.size", "window, label font-size var(--ui-text-size)", |_d| n(UI_TEXT_PX), |d| n(d.theme.menu_style(CapyMenu::Button, SurfaceTone::Opaque, REST).text.size)),
        row!("tooltip.fill", "tooltip.background background-color RGB(0 0 6/80%)", |_d| c(ctk_scene::Color::rgba(0.0, 0.0, 6.0 / 255.0, 0.8)), |d| c(d.theme.tooltip_style(crate::theme::CapyClass, SurfaceTone::Opaque).surface_fill)),
        row!("tooltip.border", "tooltip.background border 1px RGB(255 255 255/10%)", |_d| c(ctk_scene::Color::WHITE.with_alpha(0.10)), |d| c(d.theme.tooltip_style(crate::theme::CapyClass, SurfaceTone::Opaque).surface_border.color)),
        row!("tooltip.radius", "tooltip border-radius 9px", |_d| n(9.0), |d| n(d.theme.tooltip_style(crate::theme::CapyClass, SurfaceTone::Opaque).radius)),
        row!("tooltip.pad_x", "tooltip padding 6px 10px + 1px border", |_d| n(11.0), |d| n(d.theme.tooltip_style(crate::theme::CapyClass, SurfaceTone::Opaque).pad_x)),
        row!("tooltip.pad_y", "tooltip padding 6px 10px + 1px border", |_d| n(7.0), |d| n(d.theme.tooltip_style(crate::theme::CapyClass, SurfaceTone::Opaque).pad_y)),
        row!("tooltip.color", "tooltip.background color white", |_d| c(ctk_scene::Color::WHITE), |d| c(d.theme.tooltip_style(crate::theme::CapyClass, SurfaceTone::Opaque).text_color)),
        row!("dialog.modal.fill", "dialog-host > dialog.background sheet background-color var(--window-bg-color) = dialog bg capy-settings", |d| c(d.hex(d.pal.settings)), |d| c(d.theme.dialog_style(CapyDialog::Modal, SurfaceTone::Opaque, REST).surface_fill)),
        deliberate!("dialog.modal.radius", "floating-sheet > sheet border-radius 15px", |_d| n(15.0), OWNER_DIALOG_RADIUS, |d| { let style = d.theme.dialog_style(CapyDialog::Modal, SurfaceTone::Opaque, REST); n(eff(style.radius, style.shape)) }),
        deliberate!("dialog.modal.shape", "floating-sheet > sheet circular arc corners", |_d| s(ShapeKind::Circle), OWNER_SQUIRCLE, |d| s(d.theme.dialog_style(CapyDialog::Modal, SurfaceTone::Opaque, REST).shape)),
        deliberate!("dialog.alert.radius", "dialog.alert sheet border-radius 18px (adw alert 1.9)", |_d| n(18.0), OWNER_DIALOG_RADIUS, |d| { let style = d.theme.dialog_style(CapyDialog::Alert, SurfaceTone::Opaque, REST); n(eff(style.radius, style.shape)) }),
        deliberate!("dialog.alert.shape", "dialog.alert sheet circular arc corners", |_d| s(ShapeKind::Circle), OWNER_SQUIRCLE, |d| s(d.theme.dialog_style(CapyDialog::Alert, SurfaceTone::Opaque, REST).shape)),
        row!("dialog.alert.fill", "dialog-host > dialog.alert sheet background-color var(--dialog-bg-color)", |d| c(d.hex(d.pal.settings)), |d| c(d.theme.dialog_style(CapyDialog::Alert, SurfaceTone::Opaque, REST).surface_fill)),
        row!("dialog.alert.response.height", "dialog.alert .response-area > button min-height 24 + padding 10*2 = 44", |_d| n(44.0), |d| n(d.theme.dialog_style(CapyDialog::Alert, SurfaceTone::Opaque, REST).response_height)),
        row!("dialog.alert.heading.color", "dialog.alert sheet color var(--dialog-fg-color)", |d| c(d.native_fg()), |d| c(d.theme.dialog_style(CapyDialog::Alert, SurfaceTone::Opaque, REST).heading_color)),
        row!("dialog.modal.shadow.near.alpha", "floating-sheet > sheet box-shadow 0 0 5px 2px RGB(0 0 6/10%)", |_d| n(0.10), |d| n(d.theme.dialog_style(CapyDialog::Modal, SurfaceTone::Opaque, REST).shadows[1].color.0[3])),
        row!("dialog.modal.highlight", "floating-sheet > sheet outline 1px var(--line-highlight)", |d| c(d.glass(d.pal.lines.settings.highlight)), |d| c(d.theme.dialog_style(CapyDialog::Modal, SurfaceTone::Opaque, REST).highlight)),
        row!("dialog.search.fill", "window.glass .command-bar background-color var(--glass-panel)", |d| c(d.glass(d.pal.glass.panel)), |d| c(d.theme.dialog_style(CapyDialog::Search, SurfaceTone::Opaque, REST).surface_fill)),
        deliberate!("dialog.search.radius", ".command-bar border-radius var(--command-radius)", |_d| n(12.0), OWNER_COMMAND_GRID, |d| n(d.theme.for_drawer(Some(layer_ui::DrawerScale::ONE)).dialog_style(CapyDialog::Search, SurfaceTone::Opaque, REST).radius)),
        row!("dialog.search.border", ".command-bar box-shadow 0 0 0 1px var(--line-popover-border)", |d| c(d.glass(d.pal.lines.popover_border)), |d| c(d.theme.dialog_style(CapyDialog::Search, SurfaceTone::Opaque, REST).surface_border.color)),
    ]
}
