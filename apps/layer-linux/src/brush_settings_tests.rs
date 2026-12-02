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

fn row_changed(w: &Rc<Workspace>, id: &str) -> bool {
    state(w).brush_settings.as_ref().unwrap().sections.iter().flat_map(|group| &group.rows)
        .find(|row| row.setting.id == id).unwrap().changed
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
        w.dispatch(UiAction::SetTheme { theme: Some(theme) });
        let spray = layer_core::DefaultBrushPreset::Spray as u32;
        w.dispatch(UiAction::SelectBrush { id: spray });
        ready(&w);
        let selected = w.tool_set.buttons.borrow().iter().find(|(item, ..)| item.selected).map(|(_, button, ..)| button.clone()).expect("selected brush");
        settle(&w, selected.upcast_ref());
        native.click(screen_point(selected.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        pump(400);
        assert_eq!(state(&w).brush.preset, spray, "the tap landed on the selected brush");
        assert!(state(&w).brush_settings.is_none(), "a single tap only selects");
        let edit = named::<gtk::Button>(&w.panel_widget(Panel::ToolSettings), "tool-action-EditBrush");
        if let Some(scroll) = edit.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>() {
            let adjustment = scroll.vadjustment();
            adjustment.set_value(adjustment.upper());
        }
        pump(250);
        assert!(edit.is_mapped() && edit.is_visible());
        native.click(screen_point(edit.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        until(|| w.visible_dialog().is_some_and(|dialog| dialog == w.brush_settings.dialog), "Brush Settings opens");
        until(|| w.brush_settings.shown_pad().is_some(), "the pad shows the sample stroke");
        let sample = w.brush_settings.shown_pad();
        pump(250);
        capture_ui(&w, &output, &format!("brush-settings-tip-{theme:?}.png"));
        let pad = named::<gtk::DrawingArea>(&editor(&w), "brush-settings-pad");
        let points: Vec<_> = (0..=12).map(|i| {
            let t = i as f32 / 12.;
            let point = screen_point(pad.upcast_ref(), &w.window, [0.15 + 0.7 * t, 0.5 + 0.3 * (t * 6.28).sin()]);
            if i == 0 { serde_json::json!({"point": point, "down": true}) } else { serde_json::json!({"point": point}) }
        }).chain([serde_json::json!({"down": false})]).collect();
        native.perform(serde_json::Value::Array(points));
        ready(&w);
        until(|| state(&w).brush_settings.as_ref().is_some_and(|view| view.pad_drawn), "a pad stroke replaces the sample");
        until(|| w.brush_settings.shown_pad() != sample, "the pad redraws the new stroke");
        let spray_span = w.brush_settings.pad_alpha_span();
        assert!(spray_span > 0.25, "the drawn pad stroke spans the pad (got {spray_span:.2})");
        pump(250);
        capture_ui(&w, &output, &format!("brush-settings-pad-{theme:?}.png"));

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
        let stroke = named::<gtk::ListBoxRow>(&editor(&w), "brush-settings-section-stroke");
        native.click(screen_point(stroke.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        assert_eq!(state(&w).brush_settings.as_ref().unwrap().section, BrushSettingsSection::Stroke);
        let spacing = named::<crate::number_control::NumberControl>(&editor(&w), "brush-setting-spacing");
        assert!(spacing.is_mapped(), "Stroke shows Spacing");
        let default = state(&w).brush_settings.as_ref().unwrap().group(BrushSettingsSection::Stroke).unwrap()
            .rows.iter().find(|row| row.setting.id == "spacing").unwrap().default;
        w.dispatch(UiAction::SetToolSetting { id: "spacing".into(), value: default * 2. });
        ready(&w);
        assert!(row_changed(&w, "spacing"));
        let dot = descendants::<gtk::Button>(spacing.upcast_ref()).into_iter()
            .find(|button| button.has_css_class("brush-setting-changed")).expect("change dot");
        assert!(dot.is_mapped(), "a changed setting shows its dot");
        pump(150);
        capture_ui(&w, &output, &format!("brush-settings-changed-{theme:?}.png"));
        native.click(screen_point(dot.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        assert!(!row_changed(&w, "spacing"), "the dot resets the setting");
        assert!(!dot.is_visible());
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
        native.click(screen_point(eye.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        assert!(eye.is_active() && in_panel(), "the eye shows Spacing in the Tool panel");
        w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::ShowInToolPanel { setting: "spacing".into() } });
        ready(&w);
        assert!(!eye.is_active() && !in_panel());

        let blending = named::<gtk::ListBoxRow>(&editor(&w), "brush-settings-section-blending");
        native.click(screen_point(blending.upcast_ref(), &w.window, [0.5, 0.5]));
        ready(&w);
        let overlap = named::<gtk::DropDown>(&editor(&w), "tool-choice-overlap");
        assert!(overlap.is_mapped() && overlap.selected() == 0);
        overlap.set_selected(1);
        ready(&w);
        assert!(state(&w).brush_settings.as_ref().unwrap().group(BrushSettingsSection::Blending).unwrap().changed);
        assert_eq!(named::<gtk::DropDown>(&editor(&w), "tool-choice-overlap").selected(), 1);
        pump(150);
        capture_ui(&w, &output, &format!("brush-settings-blending-{theme:?}.png"));
        w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::ResetAll });
        ready(&w);
        let search = named::<gtk::SearchEntry>(&editor(&w), "brush-settings-search");
        search.set_text("jitter");
        until(|| state(&w).brush_settings.as_ref().is_some_and(|view| view.query == "jitter"), "search reaches the core");
        ready(&w);
        assert!(named::<crate::number_control::NumberControl>(&editor(&w), "brush-setting-size_jitter").is_mapped());
        assert!(find_named(&editor(&w), "brush-setting-spacing").is_none_or(|row| !row.is_mapped()));
        assert!(find_named(&editor(&w), "tool-check-initial_direction-0").is_none_or(|check| !check.is_mapped()));
        assert!(!blending.is_selected(), "search results belong to no one section");
        pump(150);
        capture_ui(&w, &output, &format!("brush-settings-search-{theme:?}.png"));
        search.set_text("");
        ready(&w);

        let before_dual = w.brush_settings.shown_pad();
        w.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::DualTexture as u32 });
        w.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Section { section: BrushSettingsSection::Texture } });
        ready(&w);
        assert!(named::<gtk::DropDown>(&editor(&w), "tool-choice-grain_mode").is_mapped(), "a textured brush shows its texture mode");
        until(|| w.brush_settings.shown_pad() != before_dual, "the pad redraws for Dual Texture");
        let dual_span = w.brush_settings.pad_alpha_span();
        assert!(dual_span > 0.55, "Dual Texture pad preview spans the drawn stroke (got {dual_span:.2})");
        pump(250);
        capture_ui(&w, &output, &format!("brush-settings-texture-{theme:?}.png"));

        assert!(crate::page_dialog::close_dialog(&w.brush_settings.dialog));
        until(|| state(&w).brush_settings.is_none(), "closing Brush Settings reaches the core");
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
        let split = descendant::<adw::NavigationSplitView>(&editor(&w)).expect("split view");
        assert!(split.is_collapsed() && !split.shows_content(), "a phone starts on the section list");
        assert!(!descendants::<gtk::WindowControls>(&editor(&w)).iter().any(|controls| controls.is_mapped() && !controls.is_empty()),
            "the phone page closes with Done alone");
        capture_ui(&w, &output, &format!("brush-settings-phone-sections-{theme:?}.png"));
        let stroke = named::<gtk::ListBoxRow>(&editor(&w), "brush-settings-section-stroke");
        d.click(stroke.upcast_ref());
        ready(&w);
        until(|| split.shows_content(), "choosing a section shows its settings");
        assert!(named::<crate::number_control::NumberControl>(&editor(&w), "brush-setting-spacing").is_mapped());
        pump(300);
        capture_ui(&w, &output, &format!("brush-settings-phone-stroke-{theme:?}.png"));
        split.set_show_content(false);
        ready(&w);
        assert!(!state(&w).brush_settings.as_ref().unwrap().section_requested, "Back returns to the sections");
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

        open(&w);
        let (more, popover) = menu(&mut native);
        let item = |label: &str| find_menu_item(popover.upcast_ref(), label);
        assert!(item("Duplicate Brush").is_some() && item("Rename Brush…").is_none() && item("Delete Brush").is_none(),
            "built-in brushes can be copied, not renamed or deleted");
        assert!(!item("Save as New Brush").expect("Save as New").is_sensitive(), "Save as New waits for a change");
        more.popdown();
        until(|| !popover.is_visible(), "the brush menu closes");
        choose(&mut native, "Duplicate Brush", Some("own-brushes-menu-built-in"));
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

        choose(&mut native, "Delete Brush", None);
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
