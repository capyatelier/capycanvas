use super::new_photo::{capture_ui, ready};
use super::*;
use layer_ui::BrushSettingsSection;

fn editor(w: &Rc<Workspace>) -> gtk::Widget {
    w.brush_settings.root.clone().upcast()
}

fn editor_open(w: &Rc<Workspace>) -> bool {
    w.brush_settings.root.is_mapped() && state(w).brush_settings.is_some()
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
    assert!((pad.height() - layer_ui::BRUSH_SETTINGS_STRIP_HEIGHT).abs() < 1., "{name}: the preview strip keeps its 64 px height ({pad:?})");
    assert!(find_named(&editor(w), "brush-settings-pad-hint").is_none(), "{name}: no drawable pad hint remains");
    capture_ui(w, output, name);
}

fn check_frame(w: &Rc<Workspace>, brush: &str) {
    let edge = bounds(w, &named::<gtk::Widget>(&editor(w), "brush-settings-content"));
    let at = |name: &str| bounds(w, &named::<gtk::Widget>(&editor(w), name));
    assert!((edge.width() - layer_ui::BRUSH_SETTINGS_WIDTH).abs() < 1., "{brush}: desktop panel is 560 px wide ({edge:?})");
    assert!(find_named(&editor(w), "brush-settings-duplicate").is_none(), "{brush}: Duplicate moved to ⋮ menu");
    assert!(find_named(&editor(w), "brush-settings-delete").is_none(), "{brush}: Delete moved to ⋮ menu");
    let order = ["brush-settings-name", "brush-settings-type", "brush-settings-undo", "brush-settings-redo", "brush-settings-more", "brush-settings-close"].map(|name| at(name).x());
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{brush}: the header reads name, Type, Undo, Redo, ⋮, ✕ {order:?}");
    let (name, pad, rail, page) = (at("brush-settings-name"), at("brush-settings-pad"), at("brush-settings-rail"), at("brush-settings-page"));
    assert!(name.y() + name.height() <= pad.y(), "{brush}: one header sits above the preview strip");
    assert!((pad.x() - edge.x() - 12.).abs() < 1. && (edge.x() + edge.width() - pad.x() - pad.width() - 12.).abs() < 1., "{brush}: the strip spans the panel with 12 px margins {pad:?} in {edge:?}");
    assert!((rail.width() - layer_ui::BRUSH_SETTINGS_SIDEBAR_WIDTH).abs() < 1., "{brush}: sidebar is 176 px wide ({rail:?})");
    assert!(pad.y() + pad.height() <= rail.y() && pad.y() + pad.height() <= page.y() && rail.x() + rail.width() <= page.x() + 1., "{brush}: sidebar and settings column share the space below the strip");
    assert!(find_named(&editor(w), "brush-settings-pinned").is_none(), "{brush}: no pinned section exists");
    let heading = descendants::<gtk::Label>(&editor(w)).into_iter().filter(|label| label.widget_name().starts_with("brush-settings-heading-")).collect::<Vec<_>>();
    assert_eq!(heading.len(), 1, "{brush}: one section heading shows");
    if heading[0].widget_name() == "brush-settings-heading-tip" {
        let heading_y = bounds(w, &heading[0]).y();
        let size_y = at("brush-setting-row-size").y();
        let flow_y = at("brush-setting-row-flow").y();
        assert!(heading_y < size_y && size_y < flow_y, "{brush}: Size and Strength lead the Tip page under its heading");
        if let Some(shape) = find_named(&editor(w), "brush-setting-row-tip_shape") {
            assert!(flow_y < bounds(w, &shape).y(), "{brush}: Size and Strength precede Tip shape");
        }
    }
}

const HEADER_SLOTS: [&str; 6] = [
    "brush-settings-titles",
    "brush-settings-type-slot",
    "brush-settings-undo",
    "brush-settings-redo",
    "brush-settings-more",
    "brush-settings-close",
];

fn header_slots(w: &Rc<Workspace>, state: &str) -> Vec<f32> {
    let at = |name: &str| bounds(w, &named::<gtk::Widget>(&editor(w), name));
    let slots = HEADER_SLOTS.map(at);
    let middle = slots[0].y() + slots[0].height() / 2.;
    assert!(slots.iter().all(|slot| (slot.y() + slot.height() / 2. - middle).abs() < 1.5), "{state}: every header item is centred on one line {slots:?}");
    let (eyebrow, name) = (at("brush-settings-changes").y(), at("brush-settings-name"));
    assert!(eyebrow < name.y() && (bounds(w, &named::<gtk::Label>(&editor(w), "brush-settings-name")).x() - slots[0].x()).abs() < 0.5,
        "{state}: the eyebrow sits over the name, both at the title's left edge");
    assert!(slots.windows(2).all(|pair| pair[0].x() + pair[0].width() <= pair[1].x() + 0.5),
        "{state}: header slots never overlap {slots:?}");
    let origin = at("brush-settings-header").x();
    slots.iter().map(|slot| slot.x() - origin).collect()
}

fn same_slots(w: &Rc<Workspace>, reference: &[f32], state: &str) {
    let slots = header_slots(w, state);
    assert!(slots.iter().zip(reference).all(|(a, b)| (a - b).abs() < 0.5), "{state}: no header item moves {slots:?} vs {reference:?}");
}

fn check_pitch(w: &Rc<Workspace>, page: &str) {
    let form = named::<gtk::Widget>(&editor(w), "brush-settings-form");
    let simple = |widget: &gtk::Widget| widget.is_mapped() && widget.ancestor(gtk::Popover::static_type()).is_none() && {
        let name = widget.widget_name();
        name == "brush-settings-more-settings"
            || name.starts_with("brush-pen-row-")
            || name.starts_with("brush-setting-row-") && !["brush-setting-row-tip_shape", "brush-setting-row-tip_images", "brush-setting-row-texture_image"].contains(&name.as_str())
    };
    let rows = descendants::<gtk::Widget>(&form).into_iter().filter(|widget| simple(widget)).collect::<Vec<_>>();
    assert!(!rows.is_empty(), "{page}: the page has rows");
    let height = bounds(w, &rows[0]).height();
    assert!(rows.iter().all(|row| (bounds(w, row).height() - height).abs() < 0.5), "{page}: sliders, dropdowns, switches and More share one row height");
    for row in &rows {
        if let Some(next) = row.next_sibling().filter(|next| simple(next)) {
            let pitch = bounds(w, &next).y() - bounds(w, row).y();
            assert!((pitch - height - 12.).abs() < 0.5, "{page}: {} to {} keeps the 12 px row gap ({pitch} with rows {height} tall)", row.widget_name(), next.widget_name());
        }
    }
}

fn check_tooltips(w: &Rc<Workspace>, root: &gtk::Widget, scope: &str) {
    let interactive = |widget: &gtk::Widget| widget.can_target() && (widget.is::<gtk::Button>() || widget.is::<gtk::MenuButton>() || widget.is::<gtk::DropDown>() || widget.is::<gtk::CheckButton>()
        || widget.is::<gtk::Scale>() || widget.is::<gtk::SearchEntry>() || widget.is::<gtk::ListBoxRow>() || widget.is::<gtk::DrawingArea>());
    let missing = descendants::<gtk::Widget>(root).into_iter()
        .filter(|widget| widget.is_mapped() && interactive(widget) && widget.ancestor(gtk::Popover::static_type()).is_none()
            && !std::iter::successors(widget.parent(), |parent| parent.parent()).any(|parent| ["GtkWindowControls", "AdwSheetControls"].contains(&parent.type_().name()))
            && widget.compute_bounds(&w.window).is_some_and(|b| b.width() > 0.))
        .filter(|widget| !std::iter::successors(Some(widget.clone()), |widget| widget.parent()).take_while(|widget| widget != root)
            .any(|widget| widget.tooltip_text().is_some_and(|text| !text.is_empty())))
        .map(|widget| format!("{}:{} in {}", widget.type_().name(), widget.widget_name(), widget.parent().map_or("".into(), |parent| format!("{}:{}", parent.type_().name(), parent.widget_name())))).collect::<Vec<_>>();
    assert!(missing.is_empty(), "{scope}: every control has a tooltip; missing {missing:?}");
}

fn click_named(w: &Rc<Workspace>, native: &mut RemoteInput, name: &str) {
    let widget = named::<gtk::Widget>(&editor(w), name);
    reveal(w, &widget);
    settle(w, &widget);
    native.click(screen_point(&widget, &w.window, [0.5, 0.5]));
    ready(w);
}

fn canvas_stroke_point(w: &Rc<Workspace>, avoid: &gtk::graphene::Rect) -> [f32; 2] {
    let size = ui_session(w).engine().document().composition().size;
    let (dw, dh) = (size[0] as f32, size[1] as f32);
    let wa = ui_session(w).layout([w.surface.width() as f32, w.surface.height() as f32]).work_area;
    let top_left = w.surface.compute_point(&w.window, &gtk::graphene::Point::new(wa.x, wa.y)).unwrap();
    let clear = |doc: [f32; 2]| {
        let p = super::stamp_brushes::screen(w, doc);
        let in_work = p[0] >= top_left.x() + 40. && p[0] <= top_left.x() + wa.width - 40.
            && p[1] >= top_left.y() + 24. && p[1] <= top_left.y() + wa.height - 24.;
        let hits = p[0] >= avoid.x() - 40. && p[0] <= avoid.x() + avoid.width() + 40.
            && p[1] >= avoid.y() - 24. && p[1] <= avoid.y() + avoid.height() + 24.;
        in_work && !hits
    };
    let candidates = [
        [dw * 0.80, dh * 0.50],
        [dw * 0.50, dh * 0.22],
        [dw * 0.78, dh * 0.25],
        [dw * 0.78, dh * 0.75],
        [dw * 0.22, dh * 0.50],
        [dw * 0.50, dh * 0.78],
        [dw * 0.50, dh * 0.35],
    ];
    let doc = candidates.into_iter().find(|pt| clear(*pt)).unwrap_or([dw * 0.5, dh * 0.25]);
    super::stamp_brushes::screen(w, doc)
}

fn paint_visible_stroke(w: &Rc<Workspace>, native: &mut RemoteInput, center: [f32; 2]) {
    let steps = (0..=8).map(|i| {
        let t = i as f32 / 8.;
        let pt = [center[0] - 32. + 64. * t, center[1] + 12. * (t * std::f32::consts::TAU).sin()];
        if i == 0 { serde_json::json!({"point": pt, "down": true}) } else { serde_json::json!({"point": pt}) }
    }).chain([serde_json::json!({"down": false})]).collect::<Vec<_>>();
    native.perform(serde_json::Value::Array(steps));
    ready(w);
}

fn b2_pages(w: &Rc<Workspace>, native: &mut RemoteInput) {
    use layer_ui::{BrushTipShape, BrushType, PenInput};
    let view = || state(w).brush_settings.clone().unwrap();
    let more = named::<gtk::Button>(&editor(w), "brush-settings-more-settings");
    let hidden = view().more.expect("Spray's Tip page names its other settings");
    let more_label = || descendants::<gtk::Label>(more.upcast_ref())[0].clone();
    let chevron = || descendants::<gtk::Image>(more.upcast_ref()).first().and_then(|image| image.icon_name()).map(|name| name.to_string());
    assert_eq!((more_label().text().as_str(), chevron().as_deref(), more.tooltip_text().as_deref()), ("More settings (5)", Some("pan-down-symbolic"), Some(&*hidden.tooltip)));
    assert!(more_label().has_css_class("dim-label") && more.has_css_class("flat"), "the More row is a quiet flat disclosure");
    let column = bounds(w, &named::<gtk::Widget>(&editor(w), "brush-settings-form")).x() + 36.;
    assert!((bounds(w, &more_label()).x() - column).abs() < 0.5, "the More row starts at the label column");
    check_pitch(w, "Spray Tip with More closed");
    assert!(find_named(&editor(w), "brush-setting-flip_x").is_none(), "Flip waits behind More");
    click_named(w, native, "brush-settings-more-settings");
    until(|| find_named(&editor(w), "brush-setting-flip_x").is_some_and(|row| row.is_mapped()) && more_label().text() == "Fewer settings", "More opens the rest of the page in place");
    assert_eq!(chevron().as_deref(), Some("pan-up-symbolic"), "the chevron flips once open");
    check_grid(w, "Spray Tip with More open");
    check_pitch(w, "Spray Tip with More open");
    check_tooltips(w, &editor(w), "Spray Tip with More open");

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
    assert!(find_named(&editor(w), "brush-setting-size").is_none(), "Size and Strength live on Tip only");
    for name in ["brush-pen-input-pressure", "brush-pen-amount-size@pressure", "brush-pen-remove-size@pressure", "brush-pen-add-pressure", "brush-pen-more-inputs"] {
        assert!(named::<gtk::Widget>(&editor(w), name).is_mapped(), "the Pen page shows {name}");
    }
    w.dispatch(UiAction::SetToolSetting { id: "flow@pressure".into(), value: 0.5 });
    ready(w);
    let form = bounds(w, &named::<gtk::Widget>(&editor(w), "brush-settings-form"));
    let column = form.x() + 36.;
    let mut gaps = Vec::new();
    for remove in descendants::<gtk::Button>(&editor(w)).into_iter().filter(|button| button.is_mapped() && button.widget_name().starts_with("brush-pen-remove-")) {
        let amount = remove.ancestor(crate::number_control::NumberControl::static_type()).and_downcast::<crate::number_control::NumberControl>().expect("the remove button sits in its amount row");
        let (cross, value) = (bounds(w, &remove), outside_popovers::<gtk::Button>(&amount).into_iter().find(|button| button.has_css_class("number-value")).map(|value| bounds(w, &value)).unwrap());
        let trough = outside_popovers::<gtk::Scale>(&amount).first().and_then(|scale| scale.first_child()).map(|trough| bounds(w, &trough)).unwrap();
        assert!((cross.x() + cross.width() - form.x() - form.width()).abs() < 0.5, "{}: × ends at the value column's right edge", remove.widget_name());
        let scale = outside_popovers::<gtk::Scale>(&amount).first().map(|scale| bounds(w, scale));
        let track = outside_popovers::<gtk::Widget>(&amount).into_iter().find(|widget| widget.has_css_class("number-track")).map(|track| bounds(w, &track));
        assert!((cross.y() + cross.height() / 2. - trough.y() - trough.height() / 2.).abs() < 1., "{}: × is centred on the slider line {cross:?} {trough:?} scale {scale:?} track {track:?} control {:?}", remove.widget_name(), bounds(w, &amount));
        assert!((bounds(w, &caption(&amount)).x() - column).abs() < 0.5, "{}: the amount's label starts the label column", remove.widget_name());
        gaps.push(cross.x() - value.x() - value.width());
    }
    assert!(gaps.len() >= 2 && gaps.iter().all(|gap| (gap - gaps[0]).abs() < 0.5), "every × keeps one gap to its value {gaps:?}");
    let section = named::<gtk::Widget>(&editor(w), "brush-pen-input-pressure").parent();
    for name in ["brush-pen-input-pressure", "brush-pen-pressure-graph", "brush-pen-add-pressure", "brush-pen-more-inputs"] {
        let widget = std::iter::successors(Some(named::<gtk::Widget>(&editor(w), name)), |widget| widget.parent()).find(|widget| widget.parent() == section).unwrap();
        assert!((bounds(w, &widget).x() - column).abs() < 0.5, "{name} starts at the page's label column ({} vs {column})", bounds(w, &widget).x());
    }
    check_pitch(w, "Spray Pen");
    check_tooltips(w, &editor(w), "Spray Pen");
    w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::ResetAll });
    ready(w);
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
    w.brush_settings.pad_ink().expect("the strip shows ink")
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
    let expect_sliders = find_named(&form, "brush-settings-heading-tip").is_some();
    let eyes = outside_popovers::<gtk::ToggleButton>(&form).into_iter().filter(|eye| eye.has_css_class("brush-setting-eye")).map(|eye| bounds(w, &eye)).collect::<Vec<_>>();
    assert!((!expect_sliders || !eyes.is_empty()) && eyes.iter().all(|eye| near(eye.x(), edge.x()) && near(eye.width(), 28.)), "{brush}: every eye shares one 28 px column {eyes:?}");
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
    assert!((!expect_sliders || !tracks.is_empty()) && tracks.iter().all(|width| near(*width, tracks[0])), "{brush}: every track has one width {tracks:?}");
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
        w.dispatch(UiAction::Invoke { command: CommandId::FitCanvas });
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
        let add = named::<gtk::MenuButton>(&panel, "tool-setting-inputs-hardness");
        let icons = descendants::<gtk::Image>(add.upcast_ref()).iter().filter_map(crate::icons::name).map(|name| name.to_string()).collect::<Vec<_>>();
        assert!(add.is_mapped() && icons == ["layer-pen-symbolic"] && add.tooltip_text().as_deref() == Some("Pen dynamics"),
            "a row that can follow the pen shows the faint pen-plus, as in Clip Studio Paint: {icons:?}");
        assert!(find_named(&panel, "tool-setting-inputs-smoothing_strength").is_none(), "a row that can't follow the pen shows no pen");
        settle(&w, add.upcast_ref());
        native.click(screen_point(add.upcast_ref(), &w.window, [0.5, 0.5]));
        until(|| add.popover().is_some_and(|popover| popover.is_visible()), "the pen-plus opens the pen dynamics pop-up");
        let amount = named::<crate::number_control::NumberControl>(add.popover().unwrap().upcast_ref(), "brush-setting-hardness@pressure");
        descendants::<gtk::Scale>(amount.upcast_ref())[0].set_value(0.5);
        ready(&w);
        until(|| descendants::<gtk::Image>(add.upcast_ref()).iter().filter_map(crate::icons::name).any(|name| name == "layer-pen-pressure-symbolic"),
            "an amount from the Tool panel's pop-up drives the setting");
        if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
            native.perform(serde_json::json!([{"wait_ms": 150}, {"capture": format!("brush-settings-tool-panel-pen-{}", format!("{theme:?}").to_lowercase())}]));
        }
        add.popdown();
        until(|| !add.popover().is_some_and(|popover| popover.is_visible()), "the pop-up closes");
        w.dispatch(UiAction::Invoke { command: CommandId::ResetBrush });
        ready(&w);
        check_tooltips(&w, &panel, "Tool panel");

        let selected = w.tool_set.buttons.borrow().iter().find(|(item, ..)| item.selected).map(|(_, button, ..)| button.clone()).expect("selected brush");
        settle(&w, selected.upcast_ref());
        native.click(screen_point(selected.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        assert_eq!(state(&w).brush.preset, spray, "the tap landed on the selected brush");
        until(|| editor_open(&w), "tapping the selected brush opens floating Brush Settings");
        let search = named::<gtk::SearchEntry>(&editor(&w), "brush-settings-search");
        let searching = || gtk::prelude::GtkWindowExt::focus(&w.window).is_some_and(|focus| focus.is_ancestor(&search) || focus == *search.upcast_ref::<gtk::Widget>());
        assert!(!searching(), "opening Brush Settings focuses nothing visible");
        until(|| w.brush_settings.shown_pad().is_some() && !w.brush_settings.pad_polling(), "the strip shows the sample stroke");
        pump(250);
        capture_editor(&w, &output, &format!("brush-settings-tip-{theme:?}.png"));
        check_grid(&w, "Spray");
        check_frame(&w, "Spray");
        let reference = header_slots(&w, "Spray");
        check_pitch(&w, "Spray Tip");
        check_tooltips(&w, &editor(&w), "Spray Tip");
        assert!(named::<crate::number_control::NumberControl>(&editor(&w), "brush-setting-size").has_css_class("number-banded"), "pressure sweeps Size, so its track shows the band");

        let panel_rect = bounds(&w, &editor(&w));
        let before_paint = super::editing_tools::raster(&w);
        let pad = named::<gtk::DrawingArea>(&editor(&w), "brush-settings-pad");
        let p0 = screen_point(pad.upcast_ref(), &w.window, [0.2, 0.5]);
        let p1 = screen_point(pad.upcast_ref(), &w.window, [0.8, 0.5]);
        native.perform(serde_json::json!([{"point": p0, "down": true}, {"point": p1}, {"down": false}]));
        ready(&w);
        assert_eq!(super::editing_tools::raster(&w), before_paint, "a stroke starting on the panel never paints the canvas");

        let free_pt = canvas_stroke_point(&w, &panel_rect);
        paint_visible_stroke(&w, &mut native, free_pt);
        until(|| { pump(20); super::editing_tools::raster(&w) != before_paint }, "painting on the canvas works while Brush Settings is open");
        let after_paint = super::editing_tools::raster(&w);

        native.perform(serde_json::json!([{"key": 0xff1b, "down": true}, {"key": 0xff1b, "down": false}]));
        pump(150);
        ready(&w);
        assert!(editor_open(&w), "Esc leaves Brush Settings open after painting on the canvas");

        native.perform(serde_json::json!([{"key": 0xffe3, "down": true}, {"key": 0x7a, "down": true}, {"key": 0x7a, "down": false}, {"key": 0xffe3, "down": false}]));
        until(|| { pump(20); super::editing_tools::raster(&w) == before_paint }, "Ctrl+Z undoes the canvas stroke after painting");
        assert_ne!(after_paint, before_paint);

        let before_drag = bounds(&w, &editor(&w));
        let header = named::<gtk::Widget>(&editor(&w), "brush-settings-header");
        let drag_start = screen_point(&header, &w.window, [0.70, 0.5]);
        let drag_end = [(drag_start[0] + 120.).min(w.window.width() as f32 - 40.), (drag_start[1] + 90.).min(w.window.height() as f32 - 40.)];
        let drag_steps = (0..=4).map(|i| {
            let t = i as f32 / 4.;
            let pt = [drag_start[0] + (drag_end[0] - drag_start[0]) * t, drag_start[1] + (drag_end[1] - drag_start[1]) * t];
            if i == 0 { serde_json::json!({"point": pt, "down": true}) } else { serde_json::json!({"point": pt}) }
        }).chain([serde_json::json!({"down": false})]).collect::<Vec<_>>();
        native.perform(serde_json::Value::Array(drag_steps));
        ready(&w);
        until(|| {
            let now = bounds(&w, &editor(&w));
            (now.x() - before_drag.x()).abs() > 10. || (now.y() - before_drag.y()).abs() > 10.
        }, "dragging the title bar moves the floating panel");
        let dragged = bounds(&w, &editor(&w));
        assert!(dragged.x() >= -0.5 && dragged.x() + dragged.width() <= w.window.width() as f32 + 0.5 && dragged.y() + dragged.height() <= w.window.height() as f32 + 0.5,
            "the dragged panel stays inside the window: {dragged:?}");

        native.perform(serde_json::json!([{"key": 0xff1b, "down": true}, {"key": 0xff1b, "down": false}]));
        until(|| !editor_open(&w), "Esc closes Brush Settings when focused");
        native.perform(serde_json::json!([{"key": 0xffc2, "down": true}, {"key": 0xffc2, "down": false}]));
        until(|| editor_open(&w), "F5 reopens Brush Settings");
        let reopened = bounds(&w, &editor(&w));
        assert!((reopened.x() - dragged.x()).abs() < 2. && (reopened.y() - dragged.y()).abs() < 2.,
            "reopening Brush Settings keeps its dragged position: {reopened:?} vs {dragged:?}");
        native.perform(serde_json::json!([{"key": 0xffc2, "down": true}, {"key": 0xffc2, "down": false}]));
        until(|| !editor_open(&w), "F5 closes Brush Settings");
        native.perform(serde_json::json!([{"key": 0xffc2, "down": true}, {"key": 0xffc2, "down": false}]));
        until(|| editor_open(&w), "F5 opens Brush Settings again");

        until(|| w.window.is_active(), "the window has keyboard focus");
        native.perform(serde_json::json!([{"key": 0xffe3, "down": true}, {"key": 0x66, "down": true}, {"key": 0x66, "down": false}, {"key": 0xffe3, "down": false}]));
        until(searching, "Ctrl+F reaches search");

        let before = w.brush_settings.shown_pad();
        w.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 });
        ready(&w);
        let pb_ink = redrawn_pad(&w, before, "the strip shows the Paintbrush sample");
        same_slots(&w, &reference, "Paintbrush");
        assert!(pb_ink[2] - pb_ink[0] > 0.65 && pb_ink[3] - pb_ink[1] > 0.25, "Paintbrush strip fills width and ~55% height: {pb_ink:?}");

        let before_size = w.brush_settings.shown_pad();
        w.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 200. });
        ready(&w);
        let big_ink = redrawn_pad(&w, before_size, "the strip redraws at 200 px");
        assert!(big_ink[3] - big_ink[1] > 0.25 && big_ink[3] - big_ink[1] < 0.95, "200 px scales to fit the strip: {big_ink:?}");

        w.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Hand } });
        ready(&w);
        until(|| {
            state(&w).brush_settings.as_ref().is_some_and(|v| !v.available)
                && !named::<gtk::Widget>(&editor(&w), "brush-settings-pad").is_mapped()
                && bounds(&w, &editor(&w)).height() <= 96.
        }, "a tool without a brush shrinks the panel to its title bar");
        assert_eq!(named::<gtk::Label>(&editor(&w), "brush-settings-name").text(), "Choose a brush to edit");
        w.dispatch(UiAction::SelectBrush { id: spray });
        ready(&w);
        until(|| state(&w).brush_settings.as_ref().is_some_and(|v| v.available) && named::<gtk::Widget>(&editor(&w), "brush-settings-pad").is_mapped(),
            "returning to a brush expands the panel");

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
        assert!(find_named(&editor(&w), "brush-setting-size").is_none(), "Size and Strength belong only to Tip");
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
        assert!(named::<gtk::Label>(&editor(&w), "brush-settings-changes").text().contains("1 change") && named::<gtk::Button>(&editor(&w), "brush-settings-undo").is_sensitive());
        same_slots(&w, &reference, "Spray with a change and Undo");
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
        native.click(screen_point(eye.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        assert!(eye.is_active() && in_panel(), "the eye shows Spacing in the Tool panel");
        assert_eq!(eye.tooltip_text().as_deref(), Some("Hide from Tool Panel"));
        w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::ShowInToolPanel { setting: "spacing".into() } });
        ready(&w);
        assert!(!eye.is_active() && !in_panel());

        click_named(&w, &mut native, "brush-settings-section-tip");
        until(|| page_shows(&w, "tip"), "Tip opens");
        let always = named::<gtk::ToggleButton>(&editor(&w), "brush-setting-eye-size");
        assert!(always.is_active() && !always.is_sensitive() && always.tooltip_text().as_deref() == Some("Always in the Tool panel"));
        let size_menu = open_row_menu(&w, &mut native, "size");
        assert_eq!(menu_labels(&size_menu), ["Pen Dynamics…"], "Size is always in the Tool panel and unchanged");
        let item = find_menu_item(size_menu.upcast_ref(), "Pen Dynamics…").unwrap();
        native.click(screen_point(&item, &w.window, [0.5, 0.5]));
        let size_pen = named::<gtk::MenuButton>(&editor(&w), "brush-setting-pen-size");
        until(|| size_pen.popover().is_some_and(|popover| popover.is_visible()), "Pen Dynamics… opens the row's pop-up");
        size_pen.popdown();
        pump(100);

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
        pump(150);
        capture_editor(&w, &output, &format!("brush-settings-search-{theme:?}.png"));
        search.set_text("");
        ready(&w);

        let before_dual = w.brush_settings.shown_pad();
        w.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::DualTexture as u32 });
        w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Section { section: BrushSettingsSection::Texture } });
        ready(&w);
        assert!(named::<gtk::DropDown>(&editor(&w), "tool-choice-grain_mode").is_mapped(), "a textured brush shows its texture mode");
        let dual = redrawn_pad(&w, before_dual, "the strip redraws for Dual Texture");
        check_grid(&w, "Dual Texture");
        check_pitch(&w, "Dual Texture texture");
        let well = named::<gtk::Widget>(&editor(&w), "brush-texture-well");
        let tiles = descendants::<gtk::Button>(&well).into_iter().filter(|tile| tile.widget_name().starts_with("brush-texture-tile-")).collect::<Vec<_>>();
        assert!(well.is_mapped() && tiles.len() >= 3 && tiles.iter().all(|tile| descendants::<gtk::Image>(tile.upcast_ref())[0].paintable().is_some()),
            "the texture well shows every texture with its preview");
        let texture = || state(&w).brush_settings.unwrap().texture_well.unwrap();
        assert!(!texture().changed && texture().tiles.iter().filter(|tile| tile.selected).count() == 1);
        let unchosen = texture().tiles.iter().position(|tile| !tile.selected && !tile.imported).unwrap();
        click_named(&w, &mut native, &format!("brush-texture-tile-{unchosen}"));
        until(|| texture().tiles[unchosen].selected && texture().changed, "a tile chooses the brush's texture");
        until(|| named::<gtk::Widget>(&editor(&w), &format!("brush-texture-tile-{unchosen}")).has_css_class("selected"), "the chosen texture is marked");
        check_tooltips(&w, &editor(&w), "Dual Texture texture");
        pump(250);
        capture_editor(&w, &output, &format!("brush-settings-texture-well-{theme:?}.png"));
        w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::ResetAll });
        ready(&w);
        assert!(dual[2] - dual[0] > 0.55, "Dual Texture strip preview spans the sample stroke (got {dual:?})");
        pump(250);
        capture_editor(&w, &output, &format!("brush-settings-texture-{theme:?}.png"));

        for brush in [
            layer_core::DefaultBrushPreset::Paintbrush,
            layer_core::DefaultBrushPreset::Spray,
            layer_core::DefaultBrushPreset::Pencil,
            layer_core::DefaultBrushPreset::Marker,
            layer_core::DefaultBrushPreset::WatercolorWash,
        ] {
            w.dispatch(UiAction::SelectBrush { id: brush as u32 });
            ready(&w);
            pump(120);
            same_slots(&w, &reference, &format!("{brush:?}"));
            let sections = state(&w).brush_settings.unwrap().sections.iter().map(|group| group.section).collect::<Vec<_>>();
            for section in sections {
                w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Section { section } });
                ready(&w);
                pump(120);
                if section != BrushSettingsSection::Pen {
                    check_grid(&w, &format!("{brush:?} {section:?}"));
                    check_pitch(&w, &format!("{brush:?} {section:?}"));
                }
                capture_editor(&w, &output, &format!("p5-{:?}-{brush:?}-{section:?}.png", theme).to_lowercase());
            }
        }
        w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Section { section: BrushSettingsSection::Tip } });
        w.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 });
        ready(&w);
        pump(150);
        assert_eq!(named::<gtk::DropDown>(&editor(&w), "brush-settings-type").selected_item().and_downcast::<gtk::StringObject>().unwrap().string(), "Dry media");
        same_slots(&w, &reference, "Pencil");
        check_pitch(&w, "Pencil Tip");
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
            check_pitch(&w, &format!("Paintbrush {section}"));
        }
        w.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.5 });
        let close = named::<gtk::Button>(&editor(&w), "brush-settings-close");
        native.click(screen_point(close.upcast_ref(), &w.window, [0.5, 0.5]));
        until(|| !editor_open(&w), "closing Brush Settings via ✕ reaches the core");
        ready(&w);
        let reset = named::<gtk::Button>(&panel, "tool-action-ResetBrush");
        until(|| reset.is_mapped(), "a changed brush offers Reset in the Tool panel");
        let edit_mark = named::<gtk::Widget>(&panel, "tool-action-edit-changed");
        assert!(edit_mark.is_mapped() && edit_mark.is_ancestor(&named::<gtk::Widget>(&panel, "tool-action-EditBrush")), "Edit Brush… carries the change dot");
        assert!(descendants::<gtk::Label>(reset.upcast_ref()).iter().any(|label| label.text() == "Reset"), "the footer button reads Reset");
        assert!(footer_shown(&reset) && footer_shown(&named::<gtk::Button>(&panel, "tool-action-EditBrush")), "the footer fits the Tool panel");
        pump(150);
        capture_ui(&w, &output, &format!("brush-settings-tool-panel-{theme:?}.png"));
        settle(&w, reset.upcast_ref());
        native.click(screen_point(reset.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        assert!(!state(&w).commands.iter().find(|command| command.id == CommandId::ResetBrush).unwrap().enabled && !reset.is_visible(),
            "Reset returns the brush to its default with Brush Settings closed");
        assert!(!edit_mark.is_visible(), "an unchanged brush leaves Edit Brush… unmarked");
        w.dispatch(UiAction::Invoke { command: CommandId::EditBrush });
        until(|| editor_open(&w), "Edit Brush reopens Brush Settings");
        let chips = named::<gtk::Widget>(&editor(&w), "brush-settings-chips");
        assert!(!chips.is_mapped(), "a wide panel lists sections beside the page");
        w.window.unmaximize();
        w.window.set_default_size(580, 860);
        until(|| chips.is_mapped() && !named::<gtk::Widget>(&editor(&w), "brush-settings-sections").is_mapped(), "a narrow window turns the sidebar into a chip row");
        settle(&w, &chips);
        let (content, form) = (bounds(&w, &named::<gtk::Widget>(&editor(&w), "brush-settings-content")), bounds(&w, &named::<gtk::Widget>(&editor(&w), "brush-settings-form")));
        assert!(form.x() + form.width() <= content.x() + content.width() + 0.5, "the narrow page fits the panel {form:?} in {content:?}");
        for name in ["brush-settings-undo", "brush-settings-redo", "brush-settings-more", "brush-settings-close", "brush-settings-type"] {
            let button = bounds(&w, &named::<gtk::Widget>(&editor(&w), name));
            assert!(button.width() > 0. && button.x() + button.width() <= content.x() + content.width() + 0.5, "the narrow panel keeps {name}");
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
        until(|| editor_open(&w) && state(&w).customization.drawer.is_none() && w.drawer.is_closed(), "Edit Brush opens floating Brush Settings bottom sheet and dismisses the Tool settings drawer");
        pump(300);
        let at = |name: &str| bounds(&w, &named::<gtk::Widget>(&editor(&w), name));
        let sheet = bounds(&w, &editor(&w));
        let phone = state(&w).phone_presentation([w.surface.width() as f32, w.surface.height() as f32]).unwrap();
        assert!((sheet.height() / phone.work_area.height - layer_ui::BRUSH_SETTINGS_PHONE_HEIGHT_FRACTION).abs() < 0.05,
            "phone sheet sits at ~45% height: {sheet:?} in {:?}", phone.work_area);
        assert!(sheet.y() > phone.work_area.y + phone.work_area.height * 0.45, "canvas remains exposed above the phone sheet: {sheet:?}");

        let before = super::editing_tools::raster(&w);
        let above = canvas_stroke_point(&w, &sheet);
        paint_visible_stroke(&w, &mut d.input, above);
        until(|| { pump(20); super::editing_tools::raster(&w) != before }, "the canvas above the phone sheet is drawable");

        let chips = named::<gtk::Widget>(&editor(&w), "brush-settings-chips");
        assert!(chips.is_mapped() && !named::<gtk::Widget>(&editor(&w), "brush-settings-sections").is_mapped(), "a phone shows the sections as a chip row");
        let (pad, row, page) = (at("brush-settings-pad"), at("brush-settings-chips"), at("brush-settings-scroller"));
        assert!(pad.y() + pad.height() <= row.y() && row.y() + row.height() <= page.y(), "the strip, the chips and the rows stack on one page");
        assert!(chips.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().is_some_and(|scroll| scroll.hscrollbar_policy() != gtk::PolicyType::Never), "the chip row scrolls sideways");
        assert!(at("brush-settings-close").x() > at("brush-settings-more").x(), "✕ ends the header");
        let title = named::<gtk::Label>(&editor(&w), "brush-settings-name");
        assert_eq!(title.text(), "Spray");
        assert!(!title.layout().is_ellipsized(), "the phone header keeps room for the brush name");
        let kind = at("brush-settings-type");
        assert!(kind.y() > at("brush-settings-pad").y() && kind.y() < row.y(), "a phone shows Type below the strip");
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
        d.click(&named::<gtk::Widget>(&editor(&w), "brush-settings-close"));
        until(|| !editor_open(&w), "closing reaches the core");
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
            until(|| editor_open(w), "Brush Settings opens");
            until(|| w.brush_settings.shown_pad().is_some() && !w.brush_settings.pad_polling(), "the strip shows its stroke and stops polling");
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
        let click_menu_item = |native: &mut RemoteInput, label: &str| {
            let (_, popover) = menu(native);
            let entry = find_menu_item(popover.upcast_ref(), label).expect(label);
            native.click(screen_point(&entry, &w.window, [0.5, 0.5]));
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
        let key = |native: &mut RemoteInput, key: u32| { native.perform(serde_json::json!([{"key": key, "down": true}, {"key": key, "down": false}])); ready(&w); };
        let field = || named::<gtk::Entry>(&editor(&w), "brush-settings-name-entry");
        let naming = |text: &str| {
            until(|| field().is_mapped() && field().delegate().is_some_and(|text| text.has_focus()) && state(&w).brush_settings.as_ref().is_some_and(|view| view.naming), "the name opens in place");
            assert_eq!(field().text(), text);
            assert_eq!(field().selection_bounds(), Some((0, text.chars().count() as i32)), "the whole name is selected for typing");
        };
        let brush_menu = |native: &mut RemoteInput, id: u32, item: Option<&str>| {
            let (_, button, _) = row(id).expect("the brush is listed");
            settle(&w, button.upcast_ref());
            native.perform(serde_json::json!([{"point": screen_point(button.upcast_ref(), &w.window, [0.5, 0.5])}, {"button": 273, "down": true}, {"button": 273, "down": false}]));
            let menu = w.tool_set.context_menu();
            until(|| menu.is_visible(), "a right-click opens the brush's menu");
            settle(&w, menu.upcast_ref());
            crate::menu_presentation::assert_declared(menu.upcast_ref());
            let labels = menu_labels(&menu);
            if let Some(item) = item {
                let entry = find_menu_item(menu.upcast_ref(), item).expect(item);
                native.click(screen_point(&entry, &w.window, [0.5, 0.5]));
                ready(&w);
            }
            labels
        };
        open(&w);
        let name = named::<gtk::Label>(&editor(&w), "brush-settings-name");
        assert_eq!(name.tooltip_text().as_deref(), Some("Built-in brushes keep their name. Duplicate this one to make your own."));
        native.click(screen_point(name.upcast_ref(), &w.window, [0.3, 0.5]));
        ready(&w);
        assert!(!field().is_mapped() && !state(&w).brush_settings.unwrap().naming, "a built-in name stays fixed");
        let reference = header_slots(&w, "built-in Spray");
        let (more, popover) = menu(&mut native);
        let item = |label: &str| find_menu_item(popover.upcast_ref(), label);
        assert!(item("Duplicate").is_some() && item("Save Changes as New Brush").is_some() && item("Reset All Changes").is_some()
            && item("Rename…").is_none() && item("Update Default").is_none() && item("Delete").is_none(),
            "a built-in brush's ⋮ menu offers Duplicate, Save Changes as New Brush, Reset All Changes");
        assert!(!item("Save Changes as New Brush").expect("Save Changes as New Brush").is_sensitive(), "Save Changes as New Brush waits for a change");
        if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
            native.perform(serde_json::json!([{"wait_ms": 150}, {"capture": format!("own-brushes-menu-built-in-{}", format!("{theme:?}").to_lowercase())}]));
        }
        more.popdown();
        until(|| !popover.is_visible(), "the brush menu closes");

        click_menu_item(&mut native, "Duplicate");
        until(|| state(&w).brush.preset >= layer_ui::OWN_BRUSH_FIRST, "Duplicate from ⋮ menu selects the copy");
        let copy = state(&w).brush.preset;
        naming("Spray Copy");
        same_slots(&w, &reference, "naming the copy");
        let listed = || w.tool_set.buttons.borrow().iter().filter_map(|(item, ..)| match item.action { UiAction::SelectBrush { id } => Some(id), _ => None }).collect::<Vec<_>>();
        let after_spray = |listed: Vec<u32>| listed.iter().position(|id| *id == spray).and_then(|index| listed.get(index + 1).copied());
        until(|| after_spray(listed()) == Some(copy), "the copy follows its original in Tool Set");
        let shown = || row(copy).is_some_and(|(_, button, _)| {
            let scroller = button.ancestor(gtk::ScrolledWindow::static_type()).unwrap();
            let (button, view) = (bounds(&w, &button), bounds(&w, &scroller));
            button.y() >= view.y() - 0.5 && button.y() + button.height() <= view.y() + view.height() + 0.5
        });
        until(shown, "Tool Set scrolls the copy into view");
        field().set_text("Airbrush");
        let error = named::<gtk::Label>(&editor(&w), "brush-settings-name-error");
        until(|| error.is_mapped() && error.text() == "Another Airbrush brush has this name", "the name rules show under the field");
        until(|| { pump(20); let (under, over) = (bounds(&w, &error), bounds(&w, &field()));
            under.y() >= over.y() + over.height() && (under.x() - over.x()).abs() < 0.5 && under.width() > over.width() / 2. }, "the rule sits under the field");
        pump(150);
        if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
            native.perform(serde_json::json!([{"wait_ms": 150}, {"capture": format!("own-brushes-name-taken-{}", format!("{theme:?}").to_lowercase())}]));
        }
        key(&mut native, 0xff0d);
        assert!(field().is_mapped() && state(&w).brush_settings.unwrap().naming, "Enter keeps a refused name open");
        key(&mut native, 0xff1b);
        until(|| !field().is_mapped() && !error.is_visible(), "Esc closes the field");
        assert!(editor_open(&w), "Esc while naming leaves Brush Settings open");
        assert_eq!(state(&w).brush_settings.unwrap().title.as_ref(), "Spray Copy", "Esc keeps the name");
        header_button(&mut native, "brush-settings-undo");
        until(|| state(&w).brush.preset == spray && row(copy).is_none(), "Undo in the editor removes the copy");
        assert_eq!(state(&w).brush_settings.unwrap().preset, spray, "the editor returns to the original");
        header_button(&mut native, "brush-settings-close");
        until(|| !editor_open(&w), "Brush Settings closes");

        assert_eq!(brush_menu(&mut native, spray, Some("Duplicate")), ["Edit Brush…", "Duplicate"]);
        until(|| state(&w).brush.preset > copy, "Duplicate from the brush's menu selects a new copy");
        let copy = state(&w).brush.preset;
        naming("Spray Copy");
        assert_eq!(after_spray(listed()), Some(copy));
        field().set_text("Mist");
        key(&mut native, 0xff0d);
        until(|| state(&w).brush_settings.as_ref().is_some_and(|view| view.title.as_ref() == "Mist" && !view.naming) && !field().is_mapped(), "Enter saves the name");
        assert_eq!(name.text(), "Mist");
        assert_eq!(name.tooltip_text().as_deref(), Some("Click to rename"));
        same_slots(&w, &reference, "own brush named Mist");
        let (more, popover) = menu(&mut native);
        assert!(find_menu_item(popover.upcast_ref(), "Duplicate").is_some()
            && find_menu_item(popover.upcast_ref(), "Save Changes as New Brush").is_some()
            && find_menu_item(popover.upcast_ref(), "Rename…").is_some()
            && find_menu_item(popover.upcast_ref(), "Update Default").is_some()
            && find_menu_item(popover.upcast_ref(), "Delete").is_some()
            && find_menu_item(popover.upcast_ref(), "Reset All Changes").is_some(),
            "an own brush's ⋮ menu offers all six actions");
        if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
            native.perform(serde_json::json!([{"wait_ms": 150}, {"capture": format!("own-brushes-menu-own-{}", format!("{theme:?}").to_lowercase())}]));
        }
        more.popdown();
        until(|| !popover.is_visible(), "the own brush menu closes");
        pump(250);
        capture_ui(&w, &output, &format!("own-brushes-copy-{theme:?}.png"));
        header_button(&mut native, "brush-settings-close");
        until(|| !editor_open(&w), "closing Brush Settings reaches the core");
        until(|| row(copy).is_some_and(|(item, button, preview)| item.selected && item.label.as_ref() == "Mist" && button.is_mapped()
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

        assert_eq!(brush_menu(&mut native, copy, None), ["Edit Brush…", "Duplicate", "Rename…", "Delete"]);
        if std::env::var_os("LAYER_NATIVE_CAPTURE_DIR").is_some() {
            native.perform(serde_json::json!([{"wait_ms": 150}, {"capture": format!("own-brushes-tool-set-menu-{}", format!("{theme:?}").to_lowercase())}]));
        }
        let rename = find_menu_item(w.tool_set.context_menu().upcast_ref(), "Rename…").unwrap();
        native.click(screen_point(&rename, &w.window, [0.5, 0.5]));
        ready(&w);
        until(|| editor_open(&w), "Rename… opens Brush Settings");
        naming("Mist");
        field().set_text("Fog");
        click_named(&w, &mut native, "brush-settings-section-stroke");
        until(|| state(&w).brush_settings.as_ref().is_some_and(|view| view.title.as_ref() == "Fog" && !view.naming), "clicking away saves the name");
        assert_eq!(row(copy).unwrap().0.label.as_ref(), "Fog");
        check_tooltips(&w, &editor(&w), "own brush");

        assert_eq!(named::<gtk::Label>(&editor(&w), "brush-settings-name").text(), "Fog");
        click_menu_item(&mut native, "Delete");
        until(|| state(&w).brush.preset == spray, "Delete from ⋮ menu returns to the base brush");
        assert!(row(copy).is_none());
        assert_eq!(state(&w).notice.unwrap().text, "Deleted Fog");
        header_button(&mut native, "brush-settings-close");
        until(|| !editor_open(&w) && w.notice.root.is_visible(), "the deletion shows its notice");
        pump(150);
        capture_ui(&w, &output, &format!("own-brushes-deleted-{theme:?}.png"));
        let undo = find_named(w.notice.root.upcast_ref(), "canvas-notice-action").and_downcast::<gtk::Button>().unwrap();
        assert_eq!(undo.label().as_deref(), Some("Undo"));
        settle(&w, undo.upcast_ref());
        native.click(screen_point(undo.upcast_ref(), &w.window, [0.5, 0.5]));
        until(|| state(&w).brush.preset == copy, "Undo restores the brush");
        until(|| row(copy).is_some_and(|(item, ..)| item.selected && item.label.as_ref() == "Fog"), "Tool Set lists the restored brush");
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
    until(|| editor_open(&w), "Brush Settings opens");
    let start = state(&w).brush_settings.unwrap().bounds;
    let viewport = [w.surface.width() as f32, w.surface.height() as f32];
    let origin = [start.x + 80., start.y + 18.];
    let moved_target = [origin[0] + 110., origin[1] + 75.];
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: layer_ui::ContactPhase::Down, position: origin, viewport } });
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: layer_ui::ContactPhase::Up, position: moved_target, viewport } });
    ready(&w);
    let saved_pos = state(&w).workspace.layout.brush_settings_position.expect("dragged position is saved in workspace");
    let expected_bounds = state(&w).brush_settings.unwrap().bounds;
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate });
    until(|| state(&w).brush.preset >= layer_ui::OWN_BRUSH_FIRST, "Duplicate selects the copy");
    let copy = state(&w).brush.preset;
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Rename { id: copy, name: "Night Spray".into() } });
    w.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: 0.5 });
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: "spacing".into() } });
    w.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close });
    until(|| !editor_open(&w), "Brush Settings closes");
    let spacing = |w: &Rc<Workspace>| state(w).tool_settings.iter().find(|setting| setting.id == "spacing").map(|setting| setting.value);
    let label = |w: &Rc<Workspace>| state(w).tool_set.subtools.iter().position(|item| item.action == UiAction::SelectBrush { id: copy })
        .map(|index| (state(w).tool_set.subtools[index - 1].action.clone(), state(w).tool_set.subtools[index].label.to_string()));
    let before = (spacing(&w), state(&w).key_settings.clone(), label(&w));
    assert_eq!(before.2, Some((UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Spray as u32 }, "Night Spray".to_string())), "the copy follows Spray");
    w.window.close();
    until(|| !w.window.is_visible() && windows.borrow().is_empty(), "quitting saves the workspace");
    drop(w);
    pump(100);
    crate::open_workspace(&app, &windows, None);
    until(|| windows.borrow().first().is_some_and(|w| !w.restart.is_restoring(w) && !w.documents.changing.get()), "the session restores");
    let w = windows.borrow()[0].clone();
    ready(&w);
    assert_eq!(state(&w).brush.preset, copy, "the own brush stays selected after a restart");
    assert_eq!((spacing(&w), state(&w).key_settings.clone(), label(&w)), before, "its name, place, settings and Tool panel rows survive a restart");
    assert_eq!(state(&w).workspace.layout.brush_settings_position, Some(saved_pos), "Brush Settings position survives restart");
    w.dispatch(UiAction::Invoke { command: CommandId::EditBrush });
    until(|| editor_open(&w), "Brush Settings reopens after restart");
    let restored_bounds = state(&w).brush_settings.unwrap().bounds;
    assert!((restored_bounds.x - expected_bounds.x).abs() <= 2. && (restored_bounds.y - expected_bounds.y).abs() <= 2.,
        "reopened panel lands at its remembered position after restart: {restored_bounds:?} vs {expected_bounds:?}");
    w.window.close();
    until(|| windows.borrow().is_empty(), "the restored window closes");
}
