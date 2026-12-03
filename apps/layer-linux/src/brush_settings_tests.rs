use super::new_photo::{capture_ui, ready};
use super::*;
use layer_ui::BrushSettingsSection;

fn editor(w: &Rc<Workspace>) -> gtk::Widget {
    crate::page_dialog::parent(&w.brush_settings.dialog)
}

fn settle(w: &Rc<Workspace>, widget: &gtk::Widget) {
    let mut settled = None;
    until(|| {
        let bounds = widget.compute_bounds(&w.window).map(|b| (b.x(), b.y(), b.width(), b.height()));
        let stable = widget.is_mapped() && bounds.is_some() && settled == bounds;
        settled = bounds;
        pump(50);
        stable
    }, "the widget has settled");
}

fn capture_editor(w: &Rc<Workspace>, output: &std::path::Path, name: &str) {
    let pad = named::<gtk::DrawingArea>(&editor(w), "brush-settings-pad").compute_bounds(&w.window).expect("pad bounds");
    assert_eq!(pad.height(), 148., "{name}: the pad keeps its height");
    let hint = named::<gtk::Label>(&editor(w), "brush-settings-pad-hint");
    if hint.is_visible() {
        let hint = hint.compute_bounds(&w.window).expect("hint bounds");
        assert!(pad.contains_rect(&hint) && hint.x() > pad.x() + pad.width() / 2. && hint.y() > pad.y() + pad.height() / 2.,
            "{name}: the hint {hint:?} sits in the pad's bottom-right corner {pad:?}");
    }
    capture_ui(w, output, name);
}

fn check_frame(w: &Rc<Workspace>, brush: &str) {
    let edge = bounds(w, &named::<gtk::Widget>(&editor(w), "brush-settings-content"));
    let at = |name: &str| bounds(w, &named::<gtk::Widget>(&editor(w), name));
    let order = ["brush-settings-name", "brush-settings-undo", "brush-settings-redo", "brush-settings-duplicate", "brush-settings-more"].map(|name| at(name).x());
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{brush}: the header reads name, Undo, Redo, Duplicate, ⋮ {order:?}");
    let (name, pad, rail, page) = (at("brush-settings-name"), at("brush-settings-pad"), at("brush-settings-rail"), at("brush-settings-page"));
    assert!(name.y() + name.height() <= pad.y(), "{brush}: one header sits above the pad");
    assert!((pad.x() - edge.x() - 10.).abs() < 0.5 && (edge.x() + edge.width() - pad.x() - pad.width() - 10.).abs() < 0.5, "{brush}: the pad spans the dialog {pad:?} in {edge:?}");
    assert!(pad.y() + pad.height() <= rail.y() && pad.y() + pad.height() <= page.y() && rail.x() + rail.width() <= page.x(), "{brush}: sections and the page share the space below the pad");
    let pinned = at("brush-settings-pinned");
    let heading = descendants::<gtk::Label>(&editor(w)).into_iter().filter(|label| label.widget_name().starts_with("brush-settings-heading-")).collect::<Vec<_>>();
    assert!(heading.len() == 1 && bounds(w, &heading[0]).y() > pinned.y() + pinned.height(), "{brush}: Size and Strength sit above the page's one heading");
    for id in ["size", "flow"] {
        assert!(named::<gtk::Widget>(&editor(w), &format!("brush-setting-{id}")).is_ancestor(&named::<gtk::Widget>(&editor(w), "brush-settings-pinned")), "{brush}: {id} is pinned");
    }
}

fn click_named(w: &Rc<Workspace>, native: &mut RemoteInput, name: &str) {
    let widget = named::<gtk::Widget>(&editor(w), name);
    reveal(w, &widget);
    settle(w, &widget);
    native.click(screen_point(&widget, &w.window, [0.5, 0.5]));
    ready(w);
}

fn b2_pages(w: &Rc<Workspace>, native: &mut RemoteInput) {
    use layer_ui::{BrushTipShape, BrushType, PenInput};
    let view = || state(w).brush_settings.clone().unwrap();
    let more = named::<gtk::Button>(&editor(w), "brush-settings-more-settings");
    let hidden = view().more.expect("Spray's Tip page names its other settings");
    assert!(more.is_mapped() && descendants::<gtk::Label>(more.upcast_ref()).iter().any(|label| label.text() == *hidden), "the More line reads {hidden}");
    assert!(find_named(&editor(w), "brush-setting-flip_x").is_none(), "Flip waits behind More");
    click_named(w, native, "brush-settings-more-settings");
    until(|| find_named(&editor(w), "brush-setting-flip_x").is_some_and(|row| row.is_mapped()) && !more.is_visible(), "More opens the rest of the page in place");
    check_grid(w, "Spray Tip with More open");

    click_named(w, native, "brush-tip-shape-image");
    until(|| view().tip_well.is_some_and(|tip| tip.shape == BrushTipShape::Image) && find_named(&editor(w), "brush-tip-well").is_some_and(|well| well.is_mapped()), "Image shows the tip well");
    click_named(w, native, "brush-tip-tile-2");
    until(|| view().tip_well.unwrap().tiles[2].selected, "a tile chooses the tip image");
    assert!(named::<gtk::Widget>(&editor(w), "brush-tip-tile-2").has_css_class("selected"));
    click_named(w, native, "brush-tip-shape-images");
    until(|| view().tip_well.is_some_and(|tip| tip.shape == BrushTipShape::Images && tip.order.is_some()), "Several images adds the order choice");
    for tile in ["brush-tip-tile-4", "brush-tip-tile-5"] { click_named(w, native, tile); }
    until(|| view().tip_well.unwrap().tiles.iter().filter(|tile| tile.order_index.is_some()).count() >= 3, "each tapped tile joins the sequence");
    let order = named::<gtk::DropDown>(&editor(w), "tool-choice-tip_order");
    order.set_selected(2);
    ready(w);
    until(|| view().tip_well.and_then(|tip| tip.order).is_some_and(|order| order.changed), "the order choice edits the sequence");
    check_grid(w, "Spray Tip with several images");
    w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::ResetAll });
    ready(w);

    click_named(w, native, "brush-settings-section-pen");
    until(|| page_shows(w, "pen"), "Pen shows its page");
    for name in ["brush-pen-input-pressure", "brush-pen-amount-size@pressure", "brush-pen-remove-size@pressure", "brush-pen-add-pressure", "brush-pen-more-inputs"] {
        assert!(named::<gtk::Widget>(&editor(w), name).is_mapped(), "the Pen page shows {name}");
    }
    let graph = named::<gtk::Widget>(&editor(w), "brush-pen-pressure-graph");
    reveal(w, &graph);
    settle(w, &graph);
    let changes = view().changes;
    native.perform(serde_json::json!([{"point": screen_point(&graph, &w.window, [0.5, 0.5]), "down": true}, {"wait_ms": 40},
        {"point": screen_point(&graph, &w.window, [0.5, 0.35])}, {"wait_ms": 40}, {"point": screen_point(&graph, &w.window, [0.5, 0.2])}, {"wait_ms": 40}, {"down": false}]));
    ready(w);
    let curved = || view().pen.active.iter().any(|input| input.input == PenInput::Pressure && input.curve_changed);
    until(curved, "dragging the pressure curve edits it");
    assert_eq!(view().changes, changes + 1, "a curve edit counts as one change");
    click_named(w, native, "brush-settings-undo");
    until(|| !curved(), "Undo restores the curve");
    let tilt = view().pen.unused.iter().find(|unused| unused.input == PenInput::Tilt).expect("Tilt waits under More inputs").label.clone();
    let line = named::<gtk::Widget>(&editor(w), "brush-pen-more-inputs");
    let button = descendants::<gtk::Button>(&line).into_iter().find(|button| button.label().as_deref() == Some(&*tilt)).expect("Tilt link");
    reveal(w, &line);
    native.click(screen_point(button.upcast_ref(), &w.window, [0.5, 0.5]));
    ready(w);
    until(|| find_named(&editor(w), "brush-pen-input-tilt").is_some_and(|heading| heading.is_mapped()), "a More inputs link opens that input");

    click_named(w, native, "brush-settings-section-color");
    until(|| page_shows(w, "color"), "Color shows its page");
    let original = view().group(layer_ui::BrushSettingsSection::Color).unwrap().colors[0].color;
    click_named(w, native, "brush-setting-color-secondary_color");
    let picker = crate::color_editor::tests::editor(w);
    crate::color_editor::tests::type_into(w, "edit-color-hex", "#12A5E3");
    picker.apply_button.emit_clicked();
    ready(w);
    let second = || view().group(layer_ui::BrushSettingsSection::Color).unwrap().colors[0].clone();
    until(|| second().color != original && second().changed, "the colour button sets the second colour");
    let hex = second().color.encoded_in(layer_core::color::RgbSpace::Srgb).unwrap();
    assert!(hex.iter().zip([18., 165., 227.]).all(|(channel, expected)| (channel * 255. - expected).abs() < 0.6), "{hex:?}");

    let kind = named::<gtk::DropDown>(&editor(w), "brush-settings-type");
    let current = view().brush_type.unwrap().current;
    let dry = view().brush_type.unwrap().options.iter().position(|option| option.kind == BrushType::DryMedia).unwrap();
    assert!(kind.is_mapped() && kind.selected() as usize == view().brush_type.unwrap().options.iter().position(|option| option.selected).unwrap());
    kind.set_selected(dry as u32);
    ready(w);
    until(|| view().brush_type.is_some_and(|kind| kind.current == BrushType::DryMedia && kind.changed), "Type rebuilds the brush");
    assert!(state(w).notice.is_some_and(|notice| !notice.text.is_empty()), "changing Type names the dropped settings");
    click_named(w, native, "brush-settings-undo");
    until(|| view().brush_type.is_some_and(|kind| kind.current == current), "Undo restores the Type");
    w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::ResetAll });
    w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Section { section: layer_ui::BrushSettingsSection::Tip } });
    ready(w);
}

fn page_shows(w: &Rc<Workspace>, section: &str) -> bool {
    let headings = descendants::<gtk::Label>(&editor(w)).into_iter().filter(|label| label.widget_name().starts_with("brush-settings-heading-") && label.is_mapped())
        .map(|label| label.widget_name().to_string()).collect::<Vec<_>>();
    let row = named::<gtk::ListBoxRow>(&editor(w), &format!("brush-settings-section-{section}"));
    headings == [format!("brush-settings-heading-{section}")] && row.is_selected()
        && named::<gtk::ScrolledWindow>(&editor(w), "brush-settings-scroller").vadjustment().value() == 0.
}

fn redrawn_pad(w: &Rc<Workspace>, before: Option<u64>, message: &str) -> [f32; 4] {
    until(|| w.brush_settings.shown_pad() != before && !w.brush_settings.pad_polling(), message);
    w.brush_settings.pad_ink().expect("the pad shows ink")
}

fn row_changed(w: &Rc<Workspace>, id: &str) -> bool {
    state(w).brush_settings.as_ref().unwrap().row(id).unwrap().changed
}

fn bounds(w: &Rc<Workspace>, widget: &impl IsA<gtk::Widget>) -> gtk::graphene::Rect {
    widget.compute_bounds(&w.window).expect("an allocated widget")
}

fn outside_popovers<T: IsA<gtk::Widget>>(root: &impl IsA<gtk::Widget>) -> Vec<T> {
    descendants::<T>(root.as_ref()).into_iter().filter(|widget| widget.ancestor(gtk::Popover::static_type()).is_none()).collect()
}

fn caption(control: &crate::number_control::NumberControl) -> gtk::Label {
    descendants::<gtk::Label>(control.upcast_ref()).into_iter().find(|label| label.has_css_class("number-title")).expect("caption")
}

fn check_grid(w: &Rc<Workspace>, brush: &str) {
    let form = named::<gtk::Widget>(&editor(w), "brush-settings-form");
    let edge = bounds(w, &form);
    let (left, right) = (edge.x() + 36., edge.x() + edge.width());
    let near = |a: f32, b: f32| (a - b).abs() < 0.5;
    let eyes = outside_popovers::<gtk::ToggleButton>(&form).into_iter().filter(|eye| eye.has_css_class("brush-setting-eye")).map(|eye| bounds(w, &eye)).collect::<Vec<_>>();
    assert!(!eyes.is_empty() && eyes.iter().all(|eye| near(eye.x(), edge.x()) && near(eye.width(), 28.)), "{brush}: every eye shares one 28 px column {eyes:?}");
    let mut tracks = Vec::new();
    let mut heights = Vec::new();
    for control in outside_popovers::<crate::number_control::NumberControl>(&form).into_iter().filter(|control| control.has_css_class("number-panel")) {
        let name = control.widget_name();
        heights.push((name.to_string(), bounds(w, &control).height()));
        let label = bounds(w, &caption(&control)).x();
        assert!(near(label, left), "{brush} {name}: the label starts the label column ({label} vs {left})");
        let value = outside_popovers::<gtk::Button>(&control).into_iter().find(|button| button.has_css_class("number-value")).map(|value| bounds(w, &value)).expect("value");
        assert!(near(value.x() + value.width(), right), "{brush} {name}: the value ends at the form's right edge ({} vs {right})", value.x() + value.width());
        if let Some(trough) = outside_popovers::<gtk::Scale>(&control).first().and_then(|scale| scale.first_child()).map(|trough| bounds(w, &trough)) {
            assert!(near(trough.x(), left), "{brush} {name}: the track starts at its label ({} vs {left})", trough.x());
            tracks.push(trough.width());
        }
    }
    assert!(!tracks.is_empty() && tracks.iter().all(|width| near(*width, tracks[0])), "{brush}: every track has one width {tracks:?}");
    assert!(heights.iter().all(|(_, height)| near(*height, heights[0].1)), "{brush}: every slider row has one height {heights:?}");
    let dropdowns = outside_popovers::<gtk::DropDown>(&form).into_iter().map(|dropdown| bounds(w, &dropdown)).collect::<Vec<_>>();
    assert!(dropdowns.iter().all(|dropdown| near(dropdown.x(), dropdowns[0].x()) && near(dropdown.x() + dropdown.width(), right)),
        "{brush}: dropdowns share one start and end at the right edge {dropdowns:?}");
    if let (Some(bar), Some(first)) = (find_named(&form, "tool-choice-bar-taper"), dropdowns.first()) {
        assert!(near(bounds(w, &bar).x(), first.x()), "{brush}: Taper type starts with the dropdowns");
    }
    for check in outside_popovers::<gtk::CheckButton>(&form) {
        let indicator = bounds(w, &check.first_child().unwrap()).x();
        assert!(near(indicator, left), "{brush} {}: the box sits at the label column ({indicator} vs {left})", check.widget_name());
    }
}

fn reveal(w: &Rc<Workspace>, widget: &gtk::Widget) {
    let scroller = named::<gtk::ScrolledWindow>(&editor(w), "brush-settings-scroller");
    let (top, adjustment) = (bounds(w, widget).y() - bounds(w, &scroller).y(), scroller.vadjustment());
    if top < 0. || f64::from(top + widget.height() as f32) > adjustment.page_size() {
        adjustment.set_value(adjustment.value() + f64::from(top));
        pump(100);
    }
}

fn open_row_menu(w: &Rc<Workspace>, native: &mut RemoteInput, row: &str) -> gtk::PopoverMenu {
    let line = named::<gtk::Widget>(&editor(w), &format!("brush-setting-row-{row}"));
    reveal(w, &line);
    native.perform(serde_json::json!([{"point": screen_point(&line, &w.window, [0.6, 0.3])}, {"button": 273, "down": true}, {"button": 273, "down": false}]));
    let menu = named::<gtk::PopoverMenu>(&editor(w), "brush-setting-menu");
    until(|| menu.is_visible(), "a right-click opens the row's menu");
    settle(w, menu.upcast_ref());
    menu
}

fn menu_labels(menu: &gtk::PopoverMenu) -> Vec<String> {
    let mut labels = Vec::new();
    let mut stack = vec![menu.clone().upcast::<gtk::Widget>()];
    while let Some(widget) = stack.pop() {
        if widget.type_().name() == "GtkModelButton" && widget.is_visible() { labels.push(widget.property::<String>("text")); }
        let mut child = widget.last_child();
        while let Some(next) = child { child = next.prev_sibling(); stack.push(next); }
    }
    labels
}

#[test]
#[ignore = "private Wayland display and hardware GPU"]
fn native_brush_settings_editor() {
    let app = native_test_app("art.capycanvas.BrushSettings");
    let output = std::env::var_os("LAYER_TEST_ARTIFACTS").map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(artifact_dir("../../artifacts/stamp-engine/brush-settings-gtk")));
    std::fs::create_dir_all(&output).unwrap();
    let mut native = RemoteInput::new().timeout_secs(30);
    native.ready();
    for theme in [Theme::Light, Theme::Dark] {
        let project = new_drawing(512, 512, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let w = Workspace::with_project(&app, Some((project, None)));
        w.window.maximize();
        w.window.present();
        ready(&w);
        w.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(layer_ui::WorkspaceState { layout: layer_ui::WorkspacePreset::Illustrator.layout(Platform::Gtk), ..Default::default() }) });
        ready(&w);
        w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        let spray = layer_core::DefaultBrushPreset::Spray as u32;
        w.dispatch(UiAction::SelectBrush { id: spray });
        ready(&w);
        let panel = w.panel_widget(Panel::ToolSettings);
        let edit = named::<gtk::Button>(&panel, "tool-action-EditBrush");
        let footer_shown = |button: &gtk::Button| {
            let scroll = button.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().unwrap();
            let (button, view) = (bounds(&w, button), bounds(&w, &scroll));
            scroll.vadjustment().value() == 0. && button.y() >= view.y() && button.y() + button.height() <= view.y() + view.height() + 0.5
        };
        assert!(edit.is_mapped() && footer_shown(&edit), "the Tool panel shows Edit Brush without scrolling");
        assert!(!named::<gtk::Button>(&panel, "tool-action-ResetBrush").is_visible(), "Reset waits for a change");
        let glyphs = named::<gtk::Widget>(&panel, "tool-setting-inputs-size");
        let icons = descendants::<gtk::Image>(&glyphs).iter().filter_map(crate::icons::name).map(|name| name.to_string()).collect::<Vec<_>>();
        assert!(glyphs.is_mapped() && icons == ["layer-pen-pressure-symbolic"] && glyphs.tooltip_text().as_deref() == Some("Pressure"),
            "the Tool panel shows Size's pen input without an add icon: {icons:?}");
        assert!(find_named(&panel, "tool-setting-inputs-hardness").is_none(), "a setting without pen inputs has no glyphs");
        let selected = w.tool_set.buttons.borrow().iter().find(|(item, ..)| item.selected).map(|(_, button, ..)| button.clone()).expect("selected brush");
        settle(&w, selected.upcast_ref());
        native.click(screen_point(selected.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        assert_eq!(state(&w).brush.preset, spray, "the tap landed on the selected brush");
        until(|| w.visible_dialog().is_some_and(|dialog| dialog == w.brush_settings.dialog), "tapping the selected brush opens Brush Settings");
        let search = named::<gtk::SearchEntry>(&editor(&w), "brush-settings-search");
        let searching = || gtk::prelude::GtkWindowExt::focus(&w.window).is_some_and(|focus| focus.is_ancestor(&search) || focus == *search.upcast_ref::<gtk::Widget>());
        assert!(!searching(), "opening Brush Settings focuses nothing visible");
        until(|| w.brush_settings.shown_pad().is_some(), "the pad shows the sample stroke");
        pump(250);
        capture_editor(&w, &output, &format!("brush-settings-tip-{theme:?}.png"));
        check_grid(&w, "Spray");
        check_frame(&w, "Spray");
        assert!(find_named(&editor(&w), "brush-settings-delete").is_none(), "built-in brushes have no Delete");
        assert!(named::<crate::number_control::NumberControl>(&editor(&w), "brush-setting-size").has_css_class("number-banded"), "pressure sweeps Size, so its track shows the band");
        until(|| w.window.is_active(), "the window has keyboard focus");
        native.perform(serde_json::json!([{"key": 0xffe3, "down": true}, {"key": 0x66, "down": true}, {"key": 0x66, "down": false}, {"key": 0xffe3, "down": false}]));
        until(searching, "Ctrl+F reaches search");
        let before = w.brush_settings.shown_pad();
        w.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 });
        ready(&w);
        redrawn_pad(&w, before, "the pad shows the Paintbrush sample");
        let sample = w.brush_settings.shown_pad();
        let pad = named::<gtk::DrawingArea>(&editor(&w), "brush-settings-pad");
        let along = |i: usize| { let t = i as f32 / 12.; [0.15 + 0.7 * t, 0.5 + 0.3 * (t * std::f32::consts::TAU).sin()] };
        let stroke = |range: std::ops::RangeInclusive<usize>| serde_json::Value::Array(range.flat_map(|i| {
            let point = screen_point(pad.upcast_ref(), &w.window, along(i));
            if i == 0 { vec![serde_json::json!({"point": point, "down": true})] } else { vec![serde_json::json!({"wait_ms": 40}), serde_json::json!({"point": point})] }
        }).collect());
        native.perform(stroke(0..=6));
        until(|| w.brush_settings.pad_ink().is_some_and(|ink| w.brush_settings.shown_pad() != sample
            && ink[0] < along(0)[0] + 0.02 && ink[2] > along(4)[0]), "the pad shows the brush while the pen is down");
        capture_editor(&w, &output, &format!("brush-settings-pad-live-{theme:?}.png"));
        native.perform(stroke(7..=12));
        native.perform(serde_json::json!([{"down": false}]));
        ready(&w);
        until(|| state(&w).brush_settings.as_ref().is_some_and(|view| view.pad_drawn), "a pad stroke replaces the sample");
        let ink = redrawn_pad(&w, None, "the pad redraws the whole stroke");
        assert!((ink[0] - along(0)[0]).abs() < 0.1 && (ink[2] - along(12)[0]).abs() < 0.1, "the ink {ink:?} lands where the stroke was drawn");
        pump(250);
        capture_editor(&w, &output, &format!("brush-settings-pad-{theme:?}.png"));
        let mut heights = Vec::new();
        for size in [20., 40.] {
            let before = w.brush_settings.shown_pad();
            w.dispatch(UiAction::SetToolSetting { id: "size".into(), value: size });
            ready(&w);
            let ink = redrawn_pad(&w, before, "the pad redraws at the new size");
            heights.push(ink[3] - ink[1]);
        }
        assert!(heights[1] > heights[0] + 0.05, "a bigger brush draws a taller stroke: {heights:?}");
        w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::ResetAll });
        w.dispatch(UiAction::SelectBrush { id: spray });
        ready(&w);

        let pen = named::<gtk::MenuButton>(&editor(&w), "brush-setting-pen-size");
        native.click(screen_point(pen.upcast_ref(), &w.window, [0.5, 0.5]));
        until(|| pen.popover().is_some_and(|popover| popover.is_visible()), "the size row opens its pen dynamics");
        let pressure = named::<crate::number_control::NumberControl>(pen.popover().unwrap().upcast_ref(), "brush-setting-size@pressure");
        assert!((pressure.value() - 0.85).abs() < 1e-6);
        w.dispatch(UiAction::SetToolSetting { id: "size@pressure".into(), value: 0.4 });
        ready(&w);
        assert!((pressure.value() - 0.4).abs() < 1e-6 && row_changed(&w, "size"));
        pump(150);
        if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
            native.perform(serde_json::json!([{"wait_ms": 150}, {"capture": format!("brush-settings-dynamics-{}", format!("{theme:?}").to_lowercase())}]));
        }
        pen.popdown();
        pump(100);
        let undo = named::<gtk::Button>(&editor(&w), "brush-settings-undo");
        assert!(undo.is_sensitive());
        native.click(screen_point(undo.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        assert!(!row_changed(&w, "size"), "Undo returns the pressure amount");
        w.dispatch(UiAction::SetToolSetting { id: "hardness@pressure".into(), value: 0.5 });
        ready(&w);
        let hardness_pen = named::<gtk::MenuButton>(&editor(&w), "brush-setting-pen-hardness");
        assert!(descendants::<gtk::Image>(hardness_pen.upcast_ref()).iter().any(|image| crate::icons::name(image).as_deref() == Some("layer-pen-pressure-symbolic")));
        w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::ResetAll });
        ready(&w);
        assert!(!row_changed(&w, "size") && !row_changed(&w, "hardness"));
        b2_pages(&w, &mut native);
        let stroke = named::<gtk::ListBoxRow>(&editor(&w), "brush-settings-section-stroke");
        native.click(screen_point(stroke.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        assert_eq!(state(&w).brush_settings.as_ref().unwrap().section, BrushSettingsSection::Stroke);
        until(|| page_shows(&w, "stroke"), "choosing a section shows its page");
        let spacing = named::<crate::number_control::NumberControl>(&editor(&w), "brush-setting-spacing");
        assert!(spacing.is_mapped() && find_named(&editor(&w), "brush-setting-hardness").is_none(), "Stroke's page holds Spacing and not Tip's rows");
        assert!(named::<gtk::Widget>(&editor(&w), "brush-setting-size").is_mapped(), "Size stays pinned above every page");
        w.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.5 });
        ready(&w);
        w.dispatch(UiAction::ResetToolSetting { id: "spacing".into() });
        ready(&w);
        assert!(page_shows(&w, "stroke"), "a refresh keeps the page");
        let default = state(&w).brush_settings.as_ref().unwrap().group(BrushSettingsSection::Stroke).unwrap()
            .rows.iter().find(|row| row.setting.id == "spacing").unwrap().default;
        let selected = || w.tool_set.buttons.borrow().iter().find(|(item, ..)| item.selected).map(|(_, button, _)| button.clone()).expect("selected brush");
        let sizes = || { let row = selected(); (row.measure(gtk::Orientation::Horizontal, -1), row.measure(gtk::Orientation::Vertical, row.width()), bounds(&w, &row)) };
        let unmarked = sizes();
        w.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: default * 2. });
        ready(&w);
        assert!(row_changed(&w, "spacing"));
        let marked = || find_named(selected().upcast_ref(), "tool-set-changed").is_some_and(|dot| dot.is_mapped() && dot.opacity() == 1.);
        until(marked, "Tool Set marks the changed brush with a dot");
        pump(100);
        assert_eq!(sizes(), unmarked, "the Tool Set dot leaves the row's size alone");
        let row = selected().child().unwrap();
        let (mark, line) = (bounds(&w, &named::<gtk::Widget>(row.upcast_ref(), "tool-set-changed")), bounds(&w, &row.last_child().unwrap()));
        let (icon, label) = (bounds(&w, &row.last_child().unwrap().first_child().unwrap()), bounds(&w, &row.last_child().unwrap().last_child().unwrap()));
        assert!(mark.y() >= line.y() && mark.y() + mark.height() <= line.y() + line.height()
            && mark.x() >= icon.x() + icon.width() && mark.x() + mark.width() <= label.x(), "the dot sits in the caption line before the name {mark:?}");
        let dot = descendants::<gtk::Button>(spacing.upcast_ref()).into_iter()
            .find(|button| button.has_css_class("brush-setting-changed")).expect("change dot");
        assert!(dot.is_mapped() && bounds(&w, &dot).width() >= 20. && bounds(&w, &dot).height() >= 20., "a changed setting shows its dot with a 20 px target");
        assert!(dot.tooltip_text().is_some_and(|tip| tip.starts_with("Default: ") && tip.ends_with("Click to reset.")));
        pump(150);
        capture_editor(&w, &output, &format!("brush-settings-changed-{theme:?}.png"));
        let menu = open_row_menu(&w, &mut native, "spacing");
        assert_eq!(menu_labels(&menu), ["Reset to Default", "Show in Tool Panel", "Pen Dynamics…"], "a changed, hidden row with pen dynamics offers all three");
        if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
            native.perform(serde_json::json!([{"wait_ms": 150}, {"capture": format!("brush-settings-row-menu-{}", format!("{theme:?}").to_lowercase())}]));
        }
        menu.popdown();
        until(|| !menu.is_visible(), "the row menu closes");
        native.click(screen_point(dot.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        assert!(!row_changed(&w, "spacing"), "the dot resets the setting");
        until(|| !marked(), "a reset brush loses its Tool Set dot");
        assert!(!dot.is_mapped());
        w.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: default * 2. });
        ready(&w);
        native.perform(serde_json::json!([{"point": screen_point(caption(&spacing).upcast_ref(), &w.window, [0.3, 0.5])},
            {"down": true}, {"down": false}, {"down": true}, {"down": false}]));
        ready(&w);
        assert!(!row_changed(&w, "spacing"), "double-clicking a label resets its setting");
        let size_menu = open_row_menu(&w, &mut native, "size");
        assert_eq!(menu_labels(&size_menu), ["Pen Dynamics…"], "Size is always in the Tool panel and unchanged");
        let item = find_menu_item(size_menu.upcast_ref(), "Pen Dynamics…").unwrap();
        native.click(screen_point(&item, &w.window, [0.5, 0.5]));
        let size_pen = named::<gtk::MenuButton>(&editor(&w), "brush-setting-pen-size");
        until(|| size_pen.popover().is_some_and(|popover| popover.is_visible()), "Pen Dynamics… opens the row's pop-up");
        size_pen.popdown();
        pump(100);
        let slider = descendants::<gtk::Scale>(spacing.upcast_ref()).into_iter().find(|scale| scale.is_mapped()).expect("spacing slider");
        native.click(screen_point(slider.upcast_ref(), &w.window, [0.85, 0.5]));
        ready(&w);
        assert!(row_changed(&w, "spacing") && slider.has_focus(), "clicking the slider edits Spacing and focuses it");
        until(|| w.window.is_active(), "the window has keyboard focus");
        native.perform(serde_json::json!([{"key": 0xffe3, "down": true}, {"key": 0x7a, "down": true}, {"key": 0x7a, "down": false}, {"key": 0xffe3, "down": false}]));
        pump(400);
        ready(&w);
        assert!(!row_changed(&w, "spacing"), "Ctrl+Z undoes the slider edit in Brush Settings");

        let eye = named::<gtk::ToggleButton>(&editor(&w), "brush-setting-eye-spacing");
        let in_panel = || find_named(&w.panel_widget(Panel::ToolSettings), "tool-setting-spacing").is_some_and(|row| row.is_mapped());
        assert!(!eye.is_active() && !in_panel(), "Spacing starts in Brush Settings only");
        assert_eq!(eye.tooltip_text().as_deref(), Some("Show in Tool Panel"));
        let always = named::<gtk::ToggleButton>(&editor(&w), "brush-setting-eye-size");
        assert!(always.is_active() && !always.is_sensitive() && always.tooltip_text().as_deref() == Some("Always in the Tool panel"));
        native.click(screen_point(eye.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        assert!(eye.is_active() && in_panel(), "the eye shows Spacing in the Tool panel");
        assert_eq!(eye.tooltip_text().as_deref(), Some("Hide from Tool Panel"));
        w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::ShowInToolPanel { setting: "spacing".into() } });
        ready(&w);
        assert!(!eye.is_active() && !in_panel());

        let blending = named::<gtk::ListBoxRow>(&editor(&w), "brush-settings-section-blending");
        native.click(screen_point(blending.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        until(|| page_shows(&w, "blending"), "Blending's page shows");
        let overlap = named::<gtk::DropDown>(&editor(&w), "tool-choice-overlap");
        assert!(overlap.is_mapped() && overlap.selected() == 0);
        overlap.set_selected(1);
        ready(&w);
        assert!(state(&w).brush_settings.as_ref().unwrap().group(BrushSettingsSection::Blending).unwrap().changed);
        assert_eq!(named::<gtk::DropDown>(&editor(&w), "tool-choice-overlap").selected(), 1);
        pump(150);
        capture_editor(&w, &output, &format!("brush-settings-blending-{theme:?}.png"));
        w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::ResetAll });
        ready(&w);
        search.set_text("jitter");
        until(|| state(&w).brush_settings.as_ref().is_some_and(|view| view.query == "jitter"), "search reaches the core");
        ready(&w);
        assert!(named::<crate::number_control::NumberControl>(&editor(&w), "brush-setting-size_jitter").is_mapped());
        assert!(find_named(&editor(&w), "brush-setting-spacing").is_none_or(|row| !row.is_mapped()));
        assert!(find_named(&editor(&w), "tool-check-initial_direction-0").is_none_or(|check| !check.is_mapped()));
        assert!(!blending.is_selected(), "search results belong to no one section");
        assert!(named::<gtk::Widget>(&editor(&w), "brush-setting-size").is_mapped(), "search keeps Size and Strength pinned");
        pump(150);
        capture_editor(&w, &output, &format!("brush-settings-search-{theme:?}.png"));
        search.set_text("");
        ready(&w);

        let before_dual = w.brush_settings.shown_pad();
        w.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::DualTexture as u32 });
        w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Section { section: BrushSettingsSection::Texture } });
        ready(&w);
        assert!(named::<gtk::DropDown>(&editor(&w), "tool-choice-grain_mode").is_mapped(), "a textured brush shows its texture mode");
        let dual = redrawn_pad(&w, before_dual, "the pad redraws for Dual Texture");
        check_grid(&w, "Dual Texture");
        assert!(dual[2] - dual[0] > 0.55, "Dual Texture pad preview spans the drawn stroke (got {dual:?})");
        pump(250);
        capture_editor(&w, &output, &format!("brush-settings-texture-{theme:?}.png"));

        w.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 });
        ready(&w);
        pump(150);
        check_grid(&w, "Paintbrush");
        for section in ["stroke", "texture"] {
            let adjustment = named::<gtk::ScrolledWindow>(&editor(&w), "brush-settings-scroller").vadjustment();
            adjustment.set_value(adjustment.upper());
            let row = named::<gtk::ListBoxRow>(&editor(&w), &format!("brush-settings-section-{section}"));
            native.click(screen_point(row.upcast_ref(), &w.window, [0.5, 0.5]));
            ready(&w);
            until(|| page_shows(&w, section), "each section opens its own page at the top");
            check_grid(&w, &format!("Paintbrush {section}"));
        }
        w.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.5 });
        assert!(crate::page_dialog::close_dialog(&w.brush_settings.dialog));
        until(|| state(&w).brush_settings.is_none(), "closing Brush Settings reaches the core");
        ready(&w);
        let reset = named::<gtk::Button>(&panel, "tool-action-ResetBrush");
        until(|| reset.is_mapped(), "a changed brush offers Reset in the Tool panel");
        assert!(descendants::<gtk::Label>(reset.upcast_ref()).iter().any(|label| label.text() == "Reset"), "the footer button reads Reset");
        assert!(footer_shown(&reset) && footer_shown(&named::<gtk::Button>(&panel, "tool-action-EditBrush")), "the footer fits the Tool panel");
        pump(150);
        capture_ui(&w, &output, &format!("brush-settings-tool-panel-{theme:?}.png"));
        settle(&w, reset.upcast_ref());
        native.click(screen_point(reset.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        assert!(!state(&w).commands.iter().find(|command| command.id == CommandId::ResetBrush).unwrap().enabled && !reset.is_visible(),
            "Reset returns the brush to its default with Brush Settings closed");
        w.dispatch(UiAction::Invoke { command: CommandId::EditBrush });
        until(|| w.visible_dialog().is_some_and(|dialog| dialog == w.brush_settings.dialog), "Edit Brush reopens Brush Settings");
        let chips = named::<gtk::Widget>(&editor(&w), "brush-settings-chips");
        assert!(!chips.is_mapped(), "a wide editor lists sections beside the page");
        w.window.unmaximize();
        w.window.set_default_size(520, 860);
        until(|| chips.is_mapped() && !named::<gtk::Widget>(&editor(&w), "brush-settings-sections").is_mapped(), "a narrow editor turns the list into a chip row");
        settle(&w, &chips);
        let (content, form) = (bounds(&w, &named::<gtk::Widget>(&editor(&w), "brush-settings-content")), bounds(&w, &named::<gtk::Widget>(&editor(&w), "brush-settings-form")));
        assert!(form.x() + form.width() <= content.x() + content.width() + 0.5, "the narrow page fits the dialog {form:?} in {content:?}");
        for name in ["brush-settings-undo", "brush-settings-redo", "brush-settings-more", "brush-settings-type"] {
            let button = bounds(&w, &named::<gtk::Widget>(&editor(&w), name));
            assert!(button.width() > 0. && button.x() + button.width() <= content.x() + content.width(), "the narrow header keeps {name}");
        }
        capture_editor(&w, &output, &format!("brush-settings-narrow-{theme:?}.png"));
        w.window.close();
        pump(100);
    }
    native.finish();
}

#[test]
#[ignore = "private compositor: --native-test=native_brush_settings_phone --native-storage; LAYER_MOTION_VIEWPORT=412x891"]
fn native_brush_settings_phone() {
    let output = std::env::var_os("LAYER_TEST_ARTIFACTS").map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(artifact_dir("../../artifacts/stamp-engine/brush-settings-gtk")));
    std::fs::create_dir_all(&output).unwrap();
    let mut d = super::phone_motion::setup("art.capycanvas.BrushSettingsPhone");
    let w = d.w.clone();
    assert!(state(&w).phone_presentation([w.surface.width() as f32, w.surface.height() as f32]).is_some(), "the phone layout is active");
    w.dispatch(UiAction::Invoke { command: CommandId::Brush });
    w.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Spray as u32 });
    let mapped = |name: &str| find_named(w.window.upcast_ref(), name).filter(|widget| widget.is_mapped() && widget.compute_bounds(&w.window).is_some());
    for theme in [Theme::Light, Theme::Dark] {
        w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        ready(&w);
        let tile = super::canvas_bar_tests::until_some(|| mapped("phone-tool-settings"), "the phone shows the Tool settings tile");
        d.click(&tile);
        until(|| state(&w).customization.drawer.as_ref().is_some_and(|drawer| drawer.columns == vec![vec![Panel::ToolSettings]]), "the tile opens Tool settings");
        let edit = super::canvas_bar_tests::until_some(|| mapped("tool-action-EditBrush"), "Tool settings offers Edit Brush");
        settle(&w, &edit);
        capture_ui(&w, &output, &format!("brush-settings-phone-tool-settings-{theme:?}.png"));
        d.click(&edit);
        ready(&w);
        until(|| w.visible_dialog().is_some_and(|dialog| dialog == w.brush_settings.dialog), "Edit Brush opens Brush Settings");
        pump(300);
        let at = |name: &str| bounds(&w, &named::<gtk::Widget>(&editor(&w), name));
        let chips = named::<gtk::Widget>(&editor(&w), "brush-settings-chips");
        assert!(chips.is_mapped() && !named::<gtk::Widget>(&editor(&w), "brush-settings-sections").is_mapped(), "a phone shows the sections as a chip row, with no list page");
        let (pad, row, page) = (at("brush-settings-pad"), at("brush-settings-chips"), at("brush-settings-scroller"));
        assert!(pad.y() + pad.height() <= row.y() && row.y() + row.height() <= page.y(), "the pad, the chips and the rows stack on one page");
        assert!(chips.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().is_some_and(|scroll| scroll.hscrollbar_policy() != gtk::PolicyType::Never), "the chip row scrolls sideways");
        assert!(!descendants::<gtk::WindowControls>(&editor(&w)).iter().any(|controls| controls.is_mapped() && !controls.is_empty()),
            "the phone page closes with Done alone");
        assert!(at("dialog-end").x() > at("brush-settings-more").x(), "Done ends the header");
        let title = descendants::<gtk::Label>(&editor(&w)).into_iter().find(|label| label.is_mapped() && label.text() == "Spray").expect("the page names the brush");
        assert!(!title.layout().is_ellipsized(), "the phone header keeps room for the brush name");
        let kind = at("brush-settings-type");
        assert!(kind.y() > at("brush-settings-pad").y() && kind.y() < row.y(), "a phone shows Type beside search, below the pad");
        assert!(page_shows(&w, "tip"), "the phone opens on Tip");
        capture_ui(&w, &output, &format!("brush-settings-phone-tip-{theme:?}.png"));
        d.click(&named::<gtk::Widget>(&editor(&w), "brush-settings-chip-stroke"));
        ready(&w);
        until(|| page_shows(&w, "stroke"), "a chip shows its section's page");
        assert!(named::<gtk::Widget>(&editor(&w), "brush-settings-chip-stroke").has_css_class("selected"));
        assert!(named::<crate::number_control::NumberControl>(&editor(&w), "brush-setting-spacing").is_mapped());
        pump(300);
        capture_ui(&w, &output, &format!("brush-settings-phone-stroke-{theme:?}.png"));
        d.click(&named::<gtk::Widget>(&editor(&w), "brush-settings-chip-tip"));
        ready(&w);
        until(|| page_shows(&w, "tip"), "another chip switches the page");
        assert!(crate::page_dialog::close_dialog(&w.brush_settings.dialog));
        until(|| state(&w).brush_settings.is_none() && w.visible_dialog().is_none(), "closing reaches the core");
        if state(&w).customization.drawer.is_some() {
            d.input.key(0xff1b);
            until(|| state(&w).customization.drawer.is_none() && w.drawer.is_closed(), "the Tool settings drawer closes");
        }
    }
    d.finish();
}

#[test]
#[ignore = "private Wayland display and hardware GPU"]
fn native_own_brushes() {
    let app = native_test_app("art.capycanvas.OwnBrushes");
    let output = std::env::var_os("LAYER_TEST_ARTIFACTS").map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(artifact_dir("../../artifacts/stamp-engine/own-brushes-gtk")));
    std::fs::create_dir_all(&output).unwrap();
    let mut native = RemoteInput::new().timeout_secs(30);
    native.ready();
    let spray = layer_core::DefaultBrushPreset::Spray as u32;
    for theme in [Theme::Light, Theme::Dark] {
        let project = new_drawing(512, 512, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let w = Workspace::with_project(&app, Some((project, None)));
        w.window.maximize();
        w.window.present();
        ready(&w);
        w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        w.dispatch(UiAction::SelectBrush { id: spray });
        w.dispatch(UiAction::Invoke { command: CommandId::FitCanvas });
        let open = |w: &Rc<Workspace>| {
            w.dispatch(UiAction::Invoke { command: CommandId::EditBrush });
            ready(w);
            until(|| w.visible_dialog().is_some_and(|dialog| dialog == w.brush_settings.dialog), "Brush Settings opens");
            until(|| w.brush_settings.shown_pad().is_some() && !w.brush_settings.pad_polling(), "the pad shows its stroke and stops polling");
        };
        let menu = |native: &mut RemoteInput| {
            let more = named::<gtk::MenuButton>(&editor(&w), "brush-settings-more");
            settle(&w, more.upcast_ref());
            native.click(screen_point(more.upcast_ref(), &w.window, [0.5, 0.5]));
            until(|| more.popover().is_some_and(|popover| popover.is_visible()), "the brush menu opens");
            let popover = more.popover().unwrap();
            settle(&w, popover.upcast_ref());
            (more, popover)
        };
        let choose = |native: &mut RemoteInput, item: &str, capture: Option<&str>| {
            let (_, popover) = menu(native);
            let button = find_menu_item(popover.upcast_ref(), item).expect(item);
            if let Some(name) = capture && std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
                native.perform(serde_json::json!([{"wait_ms": 150}, {"capture": format!("{name}-{}", format!("{theme:?}").to_lowercase())}]));
            }
            native.click(screen_point(&button, &w.window, [0.5, 0.5]));
            ready(&w);
        };
        let row = |copy: u32| w.tool_set.buttons.borrow().iter().find(|(item, ..)| item.action == UiAction::SelectBrush { id: copy })
            .map(|(item, button, preview)| (item.clone(), button.clone(), preview.clone()));

        let header_button = |native: &mut RemoteInput, name: &str| {
            let button = named::<gtk::Button>(&editor(&w), name);
            settle(&w, button.upcast_ref());
            assert!(button.tooltip_text().is_some(), "{name} has a tooltip");
            native.click(screen_point(button.upcast_ref(), &w.window, [0.5, 0.5]));
            ready(&w);
        };
        open(&w);
        let (more, popover) = menu(&mut native);
        let item = |label: &str| find_menu_item(popover.upcast_ref(), label);
        assert!(item("Duplicate Brush").is_none() && item("Rename Brush…").is_none() && item("Update Default").is_none() && item("Reset All Changes").is_some(),
            "a built-in brush's menu holds saving and resetting, not renaming");
        assert!(!item("Save Changes as New Brush").expect("Save Changes as New Brush").is_sensitive(), "Save Changes as New Brush waits for a change");
        if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
            native.perform(serde_json::json!([{"wait_ms": 150}, {"capture": format!("own-brushes-menu-built-in-{}", format!("{theme:?}").to_lowercase())}]));
        }
        more.popdown();
        until(|| !popover.is_visible(), "the brush menu closes");
        assert!(find_named(&editor(&w), "brush-settings-delete").is_none(), "built-in brushes have no Delete");
        header_button(&mut native, "brush-settings-duplicate");
        until(|| state(&w).brush.preset >= layer_ui::OWN_BRUSH_FIRST, "Duplicate selects the copy");
        let copy = state(&w).brush.preset;
        assert_eq!(state(&w).brush_settings.as_ref().unwrap().title.as_ref(), "Spray Copy");
        pump(250);
        capture_ui(&w, &output, &format!("own-brushes-copy-{theme:?}.png"));
        assert!(crate::page_dialog::close_dialog(&w.brush_settings.dialog));
        until(|| state(&w).brush_settings.is_none(), "closing Brush Settings reaches the core");
        until(|| row(copy).is_some_and(|(item, button, preview)| item.selected && button.is_mapped()
            && preview.is_some_and(|preview| preview.paintable().is_some())), "Tool Set lists the copy with its own preview");
        pump(250);
        capture_ui(&w, &output, &format!("own-brushes-tool-set-{theme:?}.png"));

        until(|| w.window.is_active(), "the window has pointer focus");
        let before = super::editing_tools::raster(&w);
        let points: Vec<_> = (0..=16).map(|i| {
            let t = i as f32 / 16.;
            let point = super::stamp_brushes::screen(&w, [96. + 320. * t, 256. + 60. * (t * std::f32::consts::TAU).sin()]);
            if i == 0 { serde_json::json!({"point": point, "down": true}) } else { serde_json::json!({"point": point}) }
        }).chain([serde_json::json!({"down": false})]).collect();
        native.perform(serde_json::Value::Array(points));
        until(|| { pump(10); super::editing_tools::raster(&w) != before }, "the copy paints a stroke");
        ready(&w);
        pump(250);
        capture_ui(&w, &output, &format!("own-brushes-stroke-{theme:?}.png"));

        open(&w);
        choose(&mut native, "Rename Brush…", Some("own-brushes-menu-own"));
        until(|| w.visible_dialog().is_some_and(|dialog| dialog.is::<adw::AlertDialog>()), "Rename asks for a name");
        let alert = w.visible_dialog().unwrap();
        let entry = named::<gtk::Entry>(alert.upcast_ref(), "brush-settings-name");
        assert_eq!(entry.text(), "Spray Copy");
        entry.set_text("Mist");
        pump(250);
        capture_ui(&w, &output, &format!("own-brushes-rename-{theme:?}.png"));
        let save = find_button(alert.upcast_ref(), "Save").expect("Save");
        settle(&w, save.upcast_ref());
        native.click(screen_point(save.upcast_ref(), &w.window, [0.5, 0.5]));
        until(|| state(&w).brush_settings.as_ref().is_some_and(|view| view.title.as_ref() == "Mist"), "Rename reaches the core");
        assert_eq!(row(copy).unwrap().0.label.as_ref(), "Mist");

        assert_eq!(named::<gtk::Label>(&editor(&w), "brush-settings-name").text(), "Mist");
        header_button(&mut native, "brush-settings-delete");
        until(|| state(&w).brush.preset == spray, "Delete returns to the base brush");
        assert!(row(copy).is_none());
        assert_eq!(state(&w).notice.unwrap().text, "Deleted Mist");
        assert!(crate::page_dialog::close_dialog(&w.brush_settings.dialog));
        until(|| state(&w).brush_settings.is_none() && w.notice.root.is_visible(), "the deletion shows its notice");
        pump(150);
        capture_ui(&w, &output, &format!("own-brushes-deleted-{theme:?}.png"));
        let undo = find_named(w.notice.root.upcast_ref(), "canvas-notice-action").and_downcast::<gtk::Button>().unwrap();
        assert_eq!(undo.label().as_deref(), Some("Undo"));
        settle(&w, undo.upcast_ref());
        native.click(screen_point(undo.upcast_ref(), &w.window, [0.5, 0.5]));
        until(|| state(&w).brush.preset == copy, "Undo restores the brush");
        until(|| row(copy).is_some_and(|(item, ..)| item.selected && item.label.as_ref() == "Mist"), "Tool Set lists the restored brush");
        pump(250);
        capture_ui(&w, &output, &format!("own-brushes-restored-{theme:?}.png"));
        w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Delete });
        ready(&w);
        assert_eq!(state(&w).brush.preset, spray);
        w.window.close();
        pump(100);
    }
    native.finish();
}

#[test]
#[ignore = "private compositor: --native-test=native_own_brushes_restart --native-storage"]
fn native_own_brushes_restart() {
    use layer_ui::BrushSettingsAction;
    let (app, windows) = crate::application("art.capycanvas.OwnBrushesRestart");
    let app = NativeTestApp(app);
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    crate::open_workspace(&app, &windows, Some((new_drawing(256, 256, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap(), None)));
    until(|| windows.borrow().first().is_some_and(|w| w.window.is_mapped()), "the first window maps");
    let w = windows.borrow()[0].clone();
    ready(&w);
    w.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Spray as u32 });
    w.dispatch(UiAction::Invoke { command: CommandId::EditBrush });
    until(|| state(&w).brush_settings.is_some(), "Brush Settings opens");
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    until(|| state(&w).brush.preset >= layer_ui::OWN_BRUSH_FIRST, "Duplicate selects the copy");
    let copy = state(&w).brush.preset;
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Rename { name: "Night Spray".into() } });
    w.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.5 });
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "spacing".into() } });
    assert!(crate::page_dialog::close_dialog(&w.brush_settings.dialog));
    until(|| state(&w).brush_settings.is_none(), "Brush Settings closes");
    let spacing = |w: &Rc<Workspace>| state(w).tool_settings.iter().find(|setting| setting.id == "spacing").map(|setting| setting.value);
    let label = |w: &Rc<Workspace>| state(w).tool_set.subtools.iter().find(|item| item.action == UiAction::SelectBrush { id: copy }).map(|item| item.label.to_string());
    let before = (spacing(&w), state(&w).key_settings.clone(), label(&w));
    assert_eq!(before.2.as_deref(), Some("Night Spray"));
    w.window.close();
    until(|| !w.window.is_visible() && windows.borrow().is_empty(), "quitting saves the workspace");
    drop(w);
    pump(100);
    crate::open_workspace(&app, &windows, None);
    until(|| windows.borrow().first().is_some_and(|w| !w.restart.is_restoring() && !w.documents.changing.get()), "the session restores");
    let w = windows.borrow()[0].clone();
    ready(&w);
    assert_eq!(state(&w).brush.preset, copy, "the own brush stays selected after a restart");
    assert_eq!((spacing(&w), state(&w).key_settings.clone(), label(&w)), before, "its name, settings and Tool panel rows survive a restart");
    w.window.close();
    until(|| windows.borrow().is_empty(), "the restored window closes");
}
