use super::*;

const DESKTOP: [u32; 2] = [1440, 900];
const ROWS: &str = include_str!("action_inventory.rows");
const FAILING_ROWS: usize = 7;
const UNREACHED_ROWS: usize = 149;
const EXCLUDED_ROWS: usize = 59;

fn px(value: u16) -> f32 { f32::from(value) }

struct InventoryRow<'a> { id: &'a str, area: &'a str, element: &'a str, gesture: &'a str, sites: &'a str, scene: &'a str, locator: &'a str, expect: &'a str }

fn inventory_rows() -> Vec<InventoryRow<'static>> {
    ROWS.lines().filter(|line| !line.is_empty() && !line.starts_with('#')).map(|line| {
        let f: Vec<&str> = line.split('|').map(str::trim).collect();
        assert_eq!(f.len(), 9, "row needs 9 fields: {line}");
        InventoryRow { id: f[0], area: f[1], element: f[2], gesture: f[3], sites: f[5], scene: f[6], locator: f[7], expect: f[8] }
    }).collect()
}

struct Scene { session: UiSession<DummyRenderer>, viewport: [f32; 2], scale: f32, layers: Option<usize>, phone: bool, tabs: bool }

fn inventory_scene(key: &str) -> Option<Scene> {
    use layer_ui::SettingsPage as Page;
    let desktop = |setup: &[UiAction], layers: Option<usize>| {
        let mut session = test_session_with_preset(Platform::Gtk, DESKTOP, WorkspacePreset::Illustrator);
        for action in setup { session.dispatch(action.clone()).unwrap(); }
        Scene { session, viewport: DESKTOP.map(|v| v as f32), scale: 1.0, layers, phone: false, tabs: false }
    };
    let invoke = |command| UiAction::Invoke { command };
    let settings = |page| UiAction::OpenSettings { page };
    let paper_layer = |session: &mut UiSession<DummyRenderer>| {
        let layer = layer_ui::occurrence_token(session.engine().document().bottom_paper().unwrap());
        session.dispatch(UiAction::SelectLayer { id: layer }).unwrap();
        layer
    };
    Some(match key {
        "workspace" => desktop(&[invoke(CommandId::AddLayer), invoke(CommandId::AddLayer), invoke(CommandId::AddLayer)], None),
        "document" => {
            let mut scene = desktop(&[], None);
            paper_layer(&mut scene.session);
            scene
        }
        "appearance" => desktop(&[settings(Page::Appearance)], None),
        "color" => desktop(&[settings(Page::Color)], None),
        "touch" => desktop(&[settings(Page::Touch)], None),
        "input" => desktop(&[settings(Page::Input)], None),
        "shortcuts" => desktop(&[settings(Page::Shortcuts)], None),
        "about" => desktop(&[settings(Page::About)], None),
        "imagesize" => desktop(&[invoke(CommandId::ImageSize)], None),
        "canvassize" => desktop(&[invoke(CommandId::CanvasSize)], None),
        "search" => desktop(&[invoke(CommandId::SearchCommands)], None),
        "managetoolbars" => desktop(&[invoke(CommandId::ManageToolbars)], None),
        "newdrawing" => desktop(&[invoke(CommandId::NewDocument), UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Open { screen: None, untitled: 2 } }], None),
        "newdrawingown" => desktop(&[UiAction::NewDocumentPreferences { action: layer_ui::NewDocumentAction::SaveSetup { name: "Studio".into(), group: layer_ui::PresetGroup::Yours, setup: layer_ui::default_setup() } },
            invoke(CommandId::NewDocument), UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Open { screen: None, untitled: 2 } }], None),
        "brush" => Scene { viewport: [px(1000), px(500)], ..desktop(&[invoke(CommandId::EditBrush)], None) },
        "calibration" => Scene { viewport: [DESKTOP[0] as f32, px(220)], ..desktop(&[invoke(CommandId::PenPressure)], None) },
        "paper" => {
            let mut scene = desktop(&[], None);
            let layer = paper_layer(&mut scene.session);
            let preview: std::sync::Arc<[u8]> = vec![128; layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE].into();
            scene.session.set_paper_library(vec![layer_ui::paper_library::PaperEntry { id: "0123456789abcdef".repeat(4), name: "Scan".into(), bytes: 1, preview }]).unwrap();
            scene.session.dispatch(UiAction::PaperPicker { action: layer_ui::PaperPickerAction::Open { layer } }).unwrap();
            scene
        }
        "coloreditor" => desktop(&[UiAction::ColorSlotMenu { slot: layer_ui::ColorSlot::Foreground, library: false }], None),
        "histogram" => desktop(&[invoke(CommandId::Histogram)], None),
        "customize" => desktop(&[invoke(CommandId::CustomizeWorkspaceUi)], None),
        "gradient" => desktop(&[invoke(CommandId::Gradient)], None),
        "masked" => desktop(&[invoke(CommandId::AddLayer), UiAction::Layer { action: LayerAction::AddMask { id: 3, replace: false } }], None),
        "selectionlayer" => desktop(&[invoke(CommandId::AddLayer), invoke(CommandId::NewSelectionLayer)], None),
        "bubbles" => {
            let mut scene = desktop(&[], None);
            let viewport = scene.viewport;
            let grab = layer_ui::BubbleGrab::Variant { variant: layer_ui::ToolVariant::BrushPreset { id: 1 } };
            for (phase, position) in [(ContactPhase::Down, [px(120), px(200)]), (ContactPhase::Move, [px(700), px(360)]), (ContactPhase::Up, [px(700), px(360)])] {
                scene.session.dispatch(UiAction::Bubble { action: layer_ui::BubbleAction::Drag { grab, phase, position, viewport } }).unwrap();
            }
            scene
        }
        "phone" => {
            let scale = px(21) / px(8);
            let viewport = [px(1080) / scale, px(2280) / scale];
            let mut session = test_session_with_preset(Platform::Android, [1080, 2280], WorkspacePreset::Painter);
            let _ = session.set_host_attention(true);
            Scene { session, viewport, scale, layers: None, phone: true, tabs: false }
        }
        "tabs" => Scene { tabs: true, ..desktop(&[], None) },
        "editingheader" => desktop(&[layer_ui::HeaderAction::Edit { editing: true }.action()], None),
        "export" => {
            use layer_ui::{ExportDialogCapabilities, ExportDialogContext, ExportFormat, ExportPresets};
            let mut scene = desktop(&[invoke(CommandId::ExportDocument)], None);
            let id = scene.session.state().requests.last().unwrap().id;
            let source = scene.session.capture_project_export(id).unwrap();
            let capabilities = ExportDialogCapabilities { formats: vec![ExportFormat::Png, ExportFormat::Jpeg], profile_import: false };
            scene.session.begin_export_dialog(id, ExportDialogContext::new(source, capabilities, Vec::new()), ExportPresets::default()).unwrap();
            scene
        }
        _ => return None,
    })
}

struct LiveRig {
    session: UiSession<DummyRenderer>,
    host: WorkspaceHost,
    real: Arc<UiSnapshot>,
    viewport: [f32; 2],
    scale: f32,
    layers: Option<usize>,
    tabs: bool,
    finger: bool,
    now: u64,
    seq: u64,
    actions: Vec<String>,
    ops: Vec<String>,
    handled: std::collections::HashSet<String>,
}

impl LiveRig {
    fn new(scene: Scene) -> Self {
        let Scene { mut session, viewport, scale, layers, phone, tabs } = scene;
        let real = apply_host_measurements(&mut session, viewport, scale, 1);
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.set_gesture_policy(ctk::GesturePolicy::logical(scale));
        let mut rig = Self { session, host, real, viewport, scale, layers, tabs, finger: phone, now: 0, seq: 2, actions: Vec::new(), ops: Vec::new(), handled: Default::default() };
        rig.answer_requests();
        rig.publish();
        rig.settle();
        rig
    }

    fn publish(&mut self) {
        self.seq += 1;
        self.real = snap_from(&mut self.session, Some(&self.real), self.seq);
        let mut shown = match self.layers { Some(count) => snap_with_n_layers(&self.real, count), None => self.real.clone() };
        if self.finger {
            let loc = self.session.localization().clone();
            let label = layer_ui::DocumentTabLabel::new(1, &self.session.state().document_file, &loc);
            let selector = layer_ui::DrawingSelector::new(&[label], 1, &self.session.command(CommandId::NewDocument), &loc);
            Arc::make_mut(&mut shown).phone_menu = self.session.phone_menu().filter(|_| self.session.state().phone.menu)
                .map(|menu| Arc::new(menu.view(&selector, Platform::Gtk, &loc)));
        }
        if self.tabs {
            let tab = |id: &str, active: bool| layer_ui::DocumentTab { id: id.into(), title: id.into(), active, modified: false, location: String::new(), width: 1000, height: 1000 };
            Arc::make_mut(&mut Arc::make_mut(&mut shown).document).tabs = vec![tab("tab-1", true), tab("tab-2", false)];
        }
        self.host.update_snapshot(shown, self.now);
    }

    fn settle(&mut self) {
        for _ in 0..30 {
            self.now += 20_000_000;
            let actions = self.host.build_scene(self.viewport, self.scale, Some(true), self.now).actions;
            if !actions.is_empty() {
                for action in actions { let _ = self.session.dispatch(action); }
                self.publish();
            }
        }
    }

    fn apply(&mut self, out: crate::UiEventOutcome) {
        self.apply_unsettled(out);
        self.settle();
    }

    fn apply_unsettled(&mut self, out: crate::UiEventOutcome) {
        self.actions.extend(out.ui_actions().map(|a| format!("{a:?}").chars().take(2000).collect::<String>()));
        for op in &out.ops {
            let text = format!("{op:?}");
            if text.starts_with("Action(Chrome") || text.starts_with("Action(Ui(") { continue; }
            match op {
                AppOutputOp::Action(command) if !format!("{command:?}").starts_with("Chrome") && !format!("{command:?}").starts_with("Ui(") => self.actions.push(format!("{command:?}")),
                _ => self.ops.push(text.chars().take(80).collect()),
            }
        }
        for action in out.into_ui_actions() { let _ = self.session.dispatch(action); }
        self.answer_requests();
        self.publish();
    }

    fn answer_requests(&mut self) {
        use layer_ui::{DocumentRequest, HostRequestKind, PaletteCommand};
        enum Answer { Color, Prompt, New }
        loop {
            let next = self.session.state().requests.iter().filter(|r| !self.handled.contains(&format!("{:?}", r.id))).find_map(|r| match &r.kind {
                HostRequestKind::ColorSlot { .. } | HostRequestKind::PropertyColor { .. } | HostRequestKind::GradientColor { .. } => Some((r.id, Answer::Color)),
                HostRequestKind::PaletteCommand { command } if !matches!(command, PaletteCommand::ImportPalette | PaletteCommand::ExportPalette { .. }) => Some((r.id, Answer::Prompt)),
                HostRequestKind::Document { request: DocumentRequest::New } => Some((r.id, Answer::New)),
                _ => None,
            });
            let Some((request, answer)) = next else { return };
            self.handled.insert(format!("{request:?}"));
            let action = match answer {
                Answer::Color => UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Open { request } },
                Answer::Prompt => UiAction::PalettePrompt { action: layer_ui::PalettePromptAction::Open { request } },
                Answer::New => UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Open { screen: None, untitled: 2 } },
            };
            let _ = self.session.dispatch(action);
        }
    }

    fn at(&self, locator: &str) -> Option<[f32; 2]> { locate(&self.host, locator) }

    fn menu_open(&self) -> bool { self.host.active_menu_popup().is_some() }

    fn click(&mut self, at: [f32; 2]) -> crate::UiEventOutcome {
        self.now += 300_000_000;
        match self.host.menu_placement().filter(|(_, menu)| menu.contains(at)) {
            Some((_, menu)) => self.host.popup_pointer_click([at[0] - menu.x, at[1] - menu.y]),
            None if self.finger => {
                let mut down = self.press(ContactPhase::Down, at, true);
                let up = self.host.touch_event(5, ContactPhase::Up, at, self.viewport, self.now + 40_000_000);
                down.merge_changes(&up);
                down.ops.extend(up.ops);
                down
            }
            None => self.host.pointer_click(at, self.viewport, self.now),
        }
    }

    fn press(&mut self, phase: ContactPhase, at: [f32; 2], finger: bool) -> crate::UiEventOutcome {
        if phase == ContactPhase::Down {
            let source = if finger { ctk::PointerSource::Touch { id: 5 } } else { ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary } };
            let grant = ctk::PressGrant::from_native_boundary(ctk::PressAuthority::new(1, self.now).with_native_serial(0, self.now as u32));
            return self.host.dispatch_pointer(ctk::PointerEvent::from_source(source, ctk::PointerPhase::Down, at, self.viewport, self.now).with_press_grant(Some(grant)));
        }
        if finger { return self.host.touch_event(5, phase, at, self.viewport, self.now); }
        self.host.pointer_event(phase, PointerButton::Primary, at, self.viewport, self.now)
    }

    fn gesture(&mut self, gesture: &str, at: [f32; 2]) {
        let (name, argument) = gesture.split_once(':').unwrap_or((gesture, ""));
        let vector = || {
            let (x, y) = argument.split_once(',').unwrap();
            [x.parse::<f32>().unwrap(), y.parse::<f32>().unwrap()]
        };
        match name {
            "tap" => { let out = self.click(at); self.apply(out); }
            "dtap" => {
                let first = self.click(at);
                self.apply_unsettled(first);
                let second = self.click(at);
                self.apply(second);
            }
            "hold" => {
                self.now += 300_000_000;
                let mut out = self.press(ContactPhase::Down, at, true);
                let due = self.host.next_timer_ns().unwrap_or(self.now + 1_000_000_000).max(self.now + ctk::LONG_PRESS_NS);
                let ticked = self.host.tick_timers(due);
                out.merge_changes(&ticked);
                out.ops.extend(ticked.ops);
                self.now = due + 1;
                let up = self.host.touch_event(5, ContactPhase::Up, at, self.viewport, self.now);
                out.merge_changes(&up);
                out.ops.extend(up.ops);
                self.apply(out);
            }
            "secondary" => {
                self.now += 300_000_000;
                let out = self.host.secondary_click(at, self.now);
                self.apply(out);
            }
            "drag" | "fdrag" => {
                let finger = name == "fdrag" || self.finger;
                let delta = vector();
                self.now += 300_000_000;
                let out = self.press(ContactPhase::Down, at, finger);
                self.apply(out);
                for step in 1..=12 {
                    self.now += 8_000_000;
                    let f = step as f32 / px(12);
                    let out = self.press(ContactPhase::Move, [at[0] + delta[0] * f, at[1] + delta[1] * f], finger);
                    self.apply(out);
                }
                self.now += 8_000_000;
                let out = self.press(ContactPhase::Up, [at[0] + delta[0], at[1] + delta[1]], finger);
                self.apply(out);
            }
            "scroll" => {
                self.now += 300_000_000;
                let out = self.host.scroll_event(at, vector(), self.now);
                self.apply(out);
            }
            "key" => self.key(argument),
            "type" => {
                let out = self.click(at);
                self.apply(out);
                for _ in 0..12 { self.key_press(ctk::text_edit::KEYSYM_BACKSPACE, ""); }
                for ch in argument.chars() { self.key_press(ch as u32, &ch.to_string()); }
                self.key("Return");
            }
            other => panic!("gesture {other}"),
        }
    }

    fn key_press(&mut self, keysym: u32, utf8: &str) {
        self.now += 50_000_000;
        let out = self.host.key_event(&KeyPress { keysym, utf8: utf8.into(), modifiers: KeyModifiers::default() }, self.now);
        self.apply(out);
    }

    fn key(&mut self, name: &str) {
        use ctk::text_edit as k;
        let keysym = match name {
            "Escape" => k::KEYSYM_ESCAPE,
            "Return" => k::KEYSYM_RETURN,
            "Menu" => k::KEYSYM_MENU,
            "Tab" => k::KEYSYM_TAB,
            "Up" => k::KEYSYM_UP,
            "Down" => k::KEYSYM_DOWN,
            "Left" => k::KEYSYM_LEFT,
            "Right" => k::KEYSYM_RIGHT,
            "Delete" => k::KEYSYM_DELETE,
            other => panic!("key {other}"),
        };
        self.key_press(keysym, "");
    }
}

fn locate(host: &WorkspaceHost, locator: &str) -> Option<[f32; 2]> {
    let (kind, rest) = locator.split_once(':')?;
    let (rest, offset) = rest.split_once('+').map_or((rest, [0.0, 0.0]), |(r, o)| {
        let (x, y) = o.split_once(',').unwrap();
        (r, [x.parse().unwrap(), y.parse().unwrap()])
    });
    let (pattern, nth) = rest.split_once('@').map_or((rest, 0), |(p, n)| (p, n.parse::<usize>().unwrap()));
    let tree = host.build_accessibility_tree();
    let matches = |value: Option<&str>| value.is_some_and(|v| glob(pattern, v));
    let role = |node: &accesskit::Node| format!("{:?}", node.role());
    let inert = |node: &accesskit::Node| matches!(role(node).as_str(), "Group" | "GenericContainer" | "TabList" | "Toolbar" | "Label" | "TextRun" | "Image");
    tree.nodes.iter().filter(|(_, node)| match kind {
        "id" => matches(node.author_id()),
        "any" => matches(node.label()),
        "button" => role(node) == "Button" && matches(node.label()),
        _ => !inert(node) && matches(node.label()),
    }).nth(nth).and_then(|(_, node)| node.bounds()).map(|b| [((b.x0 + b.x1) * 0.5) as f32 + offset[0], ((b.y0 + b.y1) * 0.5) as f32 + offset[1]])
}

fn glob(pattern: &str, value: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap();
    if !value.starts_with(first) { return false; }
    let mut rest = &value[first.len()..];
    let tail: Vec<&str> = parts.collect();
    let Some((last, middle)) = tail.split_last() else { return rest.is_empty() };
    for part in middle {
        let Some(found) = rest.find(part) else { return false };
        rest = &rest[found + part.len()..];
    }
    rest.ends_with(last)
}

fn expectation_met(expect: &str, rig: &LiveRig) -> Result<(), String> {
    for clause in expect.split(" & ") {
        let met = match clause.split_once(':') {
            Some(("A", needle)) => rig.actions.iter().any(|a| a.contains(needle)),
            Some(("O", locator)) => rig.at(locator).is_some(),
            Some(("X", locator)) => rig.at(locator).is_none(),
            Some(("P", needle)) => rig.ops.iter().any(|op| op.contains(needle)),
            _ if clause == "S" => ClaimRig::swiped(&rig.host),
            _ if clause == "M" => rig.menu_open() || rig.actions.iter().any(|a| a.contains("ContextMenu")),
            _ => rig.actions.iter().any(|a| !a.starts_with("DragWorkspace")) || rig.menu_open(),
        };
        if !met { return Err(format!("no effect ({clause}), saw {:?} ops {:?} menu {}", rig.actions, rig.ops, rig.menu_open())); }
    }
    Ok(())
}

fn run_row(row: &InventoryRow, scene: Scene) -> Result<(), String> {
    let mut rig = LiveRig::new(scene);
    for step in row.scene.split('>').skip(1) {
        let (gesture, target) = step.split_once('@').unwrap();
        let at = rig.at(target).ok_or_else(|| format!("not mounted ({target}) before the step {gesture}"))?;
        rig.gesture(gesture, at);
    }
    rig.actions.clear();
    let at = if row.locator == "-" { [0.0, 0.0] } else { rig.at(row.locator).ok_or_else(|| format!("not mounted ({})", row.locator))? };
    if row.gesture.starts_with("key:") && row.locator != "-" {
        rig.gesture("tap", at);
        rig.actions.clear();
    }
    rig.gesture(row.gesture, at);
    expectation_met(row.expect, &rig).map_err(|why| format!("{why}; tapped {at:?}, hit {:?}", rig.host.hit_probe(&[at]).first().cloned().flatten()))
}

#[test]
fn every_gtk_interaction_handler_has_the_same_effect_in_the_ctk_app() {
    std::thread::Builder::new().stack_size(256 << 20).spawn(audit_every_row).unwrap().join().unwrap();
}

fn audit_every_row() {
    ctk::with_shared_measurer(|m| m.fonts().wait_until_ready());
    let rows = inventory_rows();
    let (mut failing, mut unreached, mut excluded) = (Vec::new(), Vec::new(), Vec::new());
    for row in &rows {
        let line = |why: &str| format!("{} [{}] {} ({}): {} at {}", row.id, row.area, row.element, row.gesture, why, row.sites);
        if let Some(reason) = row.scene.strip_prefix("-:") { excluded.push(line(reason)); continue }
        let Some(scene) = inventory_scene(row.scene.split('>').next().unwrap()) else { unreached.push(line("no scene")); continue };
        if let Err(why) = run_row(row, scene) { failing.push(line(&why)); }
    }
    println!("rows {} failing {} unreached {} excluded {}", rows.len(), failing.len(), unreached.len(), excluded.len());
    for line in &failing { println!("FAIL {line}"); }
    for line in &unreached { println!("UNREACHED {line}"); }
    for line in &excluded { println!("EXCLUDED {line}"); }
    assert_eq!((failing.len(), unreached.len(), excluded.len()), (FAILING_ROWS, UNREACHED_ROWS, EXCLUDED_ROWS), "pinned counts may only shrink; lower them when rows land");
}
