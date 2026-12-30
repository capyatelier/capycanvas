use super::*;

const DESKTOP: [u32; 2] = [1440, 900];
const ROWS: &str = include_str!("action_inventory.rows");
const EXCLUDED_ROWS: usize = 67;

fn px(value: u16) -> f32 { f32::from(value) }

struct InventoryRow<'a> { id: &'a str, area: &'a str, element: &'a str, gesture: &'a str, sites: &'a str, scene: &'a str, locator: &'a str, expect: &'a str }

fn inventory_rows() -> Vec<InventoryRow<'static>> {
    ROWS.lines().filter(|line| !line.is_empty() && !line.starts_with('#')).map(|line| {
        let f: Vec<&str> = line.split('|').map(str::trim).collect();
        assert_eq!(f.len(), 9, "row needs 9 fields: {line}");
        InventoryRow { id: f[0], area: f[1], element: f[2], gesture: f[3], sites: f[5], scene: f[6], locator: f[7], expect: f[8] }
    }).collect()
}

struct Scene { session: UiSession<DummyRenderer>, viewport: [f32; 2], scale: f32, layers: Option<usize>, phone: bool, tabs: usize, float: bool }

const SCENE_ALIASES: &[(&str, &str)] = &[
    ("filtertypes", "workspace>tap@id:application-menu-window>tap@id:menu-filter-type-panel"),
    ("diagnostics", "workspace>tap@id:panel-tab-stats"),
    ("stamp", "brushfull>tap@label:Tip>tap@label:Engine>tap@id:menu-stamp>tap@label:Several images"),
    ("ownbrush", "brushfull>tap@label:More>tap@id:menu-duplicate>key:Escape@id:floating-panel"),
    ("modifierpicker", "shortcuts>tap@button:Modifier keys*>tap@button:Alt>tap@button:Drawing tools*"),
    ("modifieradd", "shortcuts>tap@button:Modifier keys*>tap@button:Add Modifier Key"),
    ("phonemenu", "phone>tap@id:phone-menu-tile"),
    ("phoneswitcher", "phoneswitch>tap@id:phone-menu-tile"),
    ("exportfit", "export>tap@button:Size>tap@label:Size>tap@id:menu-fit-within-bounds"),
    ("feather", "workspace>tap@id:application-menu-select>tap@id:select_all>tap@id:application-menu-select>tap@id:feather_selection"),
    ("paletteprompt", "workspace>tap@id:panel-tab-palettes>tap@id:palette-chooser>tap@label:New or import palette>tap@id:menu-new-palette"),
    ("newtoolbar", "workspace>tap@id:application-menu-window>tap@id:new_toolbar"),
    ("toolpicker", "workspace>secondary@tile:pencil>tap@id:menu-insert-tools"),
    ("tonalcustom", "workspace>secondary@tile:automatic_selection>tap@id:menu-tonal-range>tap@label:Custom*"),
    ("sdrproof", "hdr>tap@id:panel-tab-proof>drag:0,350@id:divider-12"),
    ("proof", "workspace>tap@id:panel-tab-proof"),
    ("print", "workspace>tap@id:panel-tab-proof>tap@button:Print>tap@button:Proof profile>tap@id:menu-srgb"),
];

fn expanded_scene(scene: &str) -> String {
    let (head, tail) = scene.split_once('>').map_or((scene, ""), |(h, t)| (h, t));
    let steps = match head.strip_prefix("fx:").and_then(|filter| filter.split_once('/')) {
        Some((category, filter)) => format!("workspace>tap@label:Add Filter>tap@id:menu-{category}>tap@id:menu-{filter}"),
        None => match SCENE_ALIASES.iter().find(|(name, _)| *name == head) {
            Some((_, steps)) => steps.to_string(),
            None => return scene.to_string(),
        },
    };
    if tail.is_empty() { steps } else { format!("{steps}>{tail}") }
}

fn inventory_scene(key: &str) -> Option<Scene> {
    use layer_ui::SettingsPage as Page;
    let desktop = |setup: &[UiAction], layers: Option<usize>| {
        let mut session = test_session_with_preset(Platform::Gtk, DESKTOP, WorkspacePreset::Illustrator);
        for action in setup { session.dispatch(action.clone()).unwrap(); }
        Scene { session, viewport: DESKTOP.map(|v| v as f32), scale: 1.0, layers, phone: false, tabs: 0, float: false }
    };
    let invoke = |command| UiAction::Invoke { command };
    let settings = |page| UiAction::OpenSettings { page };
    let sketchbook = || layer_ui::built_in("sketchbook-a4", None).unwrap();
    let last_used = |preset| UiAction::NewDocumentPreferences { action: layer_ui::NewDocumentAction::Created { setup: sketchbook(), preset: Some(preset) } };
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
        "newdrawing" => desktop(&[last_used(layer_ui::PresetKey::BuiltIn("sketchbook-a4".into())), invoke(CommandId::NewDocument), UiAction::OpenNewDrawing { screen: None, untitled: 2 }], None),
        "newdrawingown" => desktop(&[UiAction::NewDocumentPreferences { action: layer_ui::NewDocumentAction::SaveSetup { name: "Studio".into(), group: layer_ui::PresetGroup::Yours, setup: sketchbook() } },
            last_used(layer_ui::PresetKey::Saved("Studio".into())), invoke(CommandId::NewDocument), UiAction::OpenNewDrawing { screen: None, untitled: 2 }], None),
        "brushfull" => desktop(&[invoke(CommandId::EditBrush)], None),
        "brush" => Scene { viewport: [px(1000), px(500)], ..desktop(&[invoke(CommandId::EditBrush)], None) },
        "brushnarrow" => Scene { viewport: [px(480), px(1400)], ..desktop(&[invoke(CommandId::EditBrush)], None) },
        "calibration" => {
            let mut scene = desktop(&[], None);
            let viewport = [DESKTOP[0] as f32, px(220)];
            scene.session.set_viewport(viewport, [DESKTOP[0], 220]).unwrap();
            scene.session.dispatch(invoke(CommandId::PenPressure)).unwrap();
            Scene { viewport, ..scene }
        }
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
                scene.session.dispatch(UiAction::Bubble { action: layer_ui::BubbleAction::Drag { grab, phase, position, viewport, velocity: None, drop_under: layer_ui::DropSurface::Canvas } }).unwrap();
            }
            scene
        }
        "layerbubble" => {
            let control = layer_ui::ToolbarControl::Panel { panel: Panel::Layers };
            let mut layout = WorkspacePreset::Illustrator.layout(Platform::Gtk);
            layout.insert_tools(Panel::Toolbar, None, &[control]).unwrap();
            let grab = layout.panels.iter().find_map(|cfg| {
                let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
                tiles.iter().find(|tile| tile.control == control).map(|tile| layer_ui::BubbleGrab::Tile { panel: cfg.id, tile: tile.id })
            }).unwrap();
            let mut scene = desktop(&[invoke(CommandId::AddLayer), invoke(CommandId::AddLayer)], None);
            scene.session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
            let _ = scene.session.finish_workspace_startup();
            let viewport = scene.viewport;
            for (phase, position) in [(ContactPhase::Down, [px(120), px(200)]), (ContactPhase::Move, [px(720), px(450)]), (ContactPhase::Up, [px(720), px(450)])] {
                scene.session.dispatch(UiAction::Bubble { action: layer_ui::BubbleAction::Drag { grab, phase, position, viewport, velocity: None, drop_under: layer_ui::DropSurface::Canvas } }).unwrap();
            }
            scene
        }
        "phone" | "phoneswitch" => {
            let scale = px(21) / px(8);
            let viewport = [px(1080) / scale, px(2280) / scale];
            let mut session = test_session_with_preset(Platform::Android, [1080, 2280], WorkspacePreset::Painter);
            let _ = session.set_host_attention(true);
            if key == "phoneswitch" {
                let switcher = ["sketch", "paint"].map(|id| layer_ui::WorkspaceChoice { id: id.into(), name: id.into() }).to_vec();
                let baseline = session.state().workspace.layout.clone();
                session.configure_workspace_manager(layer_ui::ManagedWorkspace { id: "sketch".into(), name: "sketch".into(), baseline, choices: vec![], switcher, switcher_phone_grids: Default::default() }).unwrap();
            }
            Scene { session, viewport, scale, layers: None, phone: true, tabs: 0, float: false }
        }
        "tabs" => Scene { tabs: 2, ..desktop(&[], None) },
        "manytabs" => Scene { tabs: 14, ..desktop(&[], None) },
        "editingheader" => desktop(&[layer_ui::HeaderAction::Edit { editing: true }.action()], None),
        "hdr" => Scene { float: true, ..desktop(&[], None) },
        "export" | "exportprint" | "exporthdr" => {
            use layer_ui::{ExportDialogCapabilities, ExportDialogContext, ExportFormat, ExportPresets};
            let mut scene = if key == "exporthdr" {
                let mut document = layer_core::Document::new(layer_core::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
                document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F16;
                let mut session = UiSession::new(DummyRenderer { color: document.composition().color, ..Default::default() }, document, DESKTOP, Platform::Gtk).unwrap();
                let layout = WorkspacePreset::Illustrator.layout(Platform::Gtk);
                session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
                let _ = session.finish_workspace_startup();
                Scene { session, viewport: DESKTOP.map(|v| v as f32), scale: 1.0, layers: None, phone: false, tabs: 0, float: true }
            } else { desktop(&[], None) };
            if key == "exportprint" {
                let print = layer_ui::proof_panel::PrintProofSettings { profile: Some(layer_ui::ExportProfile::builtin(layer_core::color::RgbSpace::Srgb)), ..Default::default() };
                scene.session.set_proof_recipe(print.recipe().ok()).unwrap();
            }
            scene.session.dispatch(invoke(CommandId::ExportDocument)).unwrap();
            let id = scene.session.state().requests.last().unwrap().id;
            let source = scene.session.capture_project_export(id).unwrap();
            let capabilities = ExportDialogCapabilities { formats: vec![ExportFormat::Png, ExportFormat::Jpeg, ExportFormat::PngHdr, ExportFormat::Exr], profile_import: false };
            scene.session.begin_export_dialog(id, ExportDialogContext::new(source, capabilities, Vec::new()), ExportPresets::default()).unwrap();
            scene
        }
        _ => return None,
    })
}

struct LiveRig {
    session: UiSession<DummyRenderer>,
    host: WorkspaceHost,
    router: crate::tests::TestRouter,
    real: Arc<UiSnapshot>,
    viewport: [f32; 2],
    scale: f32,
    layers: Option<usize>,
    tabs: usize,
    float: bool,
    print: layer_ui::proof_panel::PrintProofSettings,
    finger: bool,
    now: u64,
    seq: u64,
    frames: u64,
    open_press: Option<[f32; 2]>,
    gestured: [f32; 2],
    actions: Vec<String>,
    ops: Vec<String>,
    handled: std::collections::HashSet<String>,
}

impl LiveRig {
    fn new(scene: Scene) -> Self {
        let Scene { mut session, viewport, scale, layers, phone, tabs, float } = scene;
        let real = apply_host_measurements(&mut session, viewport, scale, 1);
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.set_gesture_policy(ctk::GesturePolicy::logical(scale));
        let mut rig = Self { session, host, router: crate::tests::TestRouter::new(), real, viewport, scale, layers, tabs, float, print: Default::default(), finger: phone, now: 0, seq: 2, frames: 0, open_press: None, gestured: [0.0; 2], actions: Vec::new(), ops: Vec::new(), handled: Default::default() };
        rig.answer_requests();
        rig.publish();
        rig.settle();
        rig
    }

    fn publish(&mut self) {
        self.seq += 1;
        self.real = snap_from(&mut self.session, Some(&self.real), self.seq);
        let mut shown = match self.layers { Some(count) => snap_with_n_layers(&self.real, count), None => self.real.clone() };
        Arc::make_mut(&mut shown).proof_print = Arc::new(self.print.view());
        if self.float {
            let snapshot = Arc::make_mut(&mut shown);
            snapshot.is_float_document = true;
            snapshot.proof_mode = layer_ui::ProofMode::Sdr;
        }
        if self.finger {
            let loc = self.session.localization().clone();
            let label = layer_ui::DocumentTabLabel::new(1, &self.session.state().document_file, &loc);
            let selector = layer_ui::DrawingSelector::new(&[label], 1, &self.session.command(CommandId::NewDocument), &loc);
            Arc::make_mut(&mut shown).phone_menu = self.session.phone_menu().filter(|_| self.session.state().phone.menu)
                .map(|menu| Arc::new(menu.view(&selector, Platform::Gtk, &loc)));
        }
        if self.tabs > 0 {
            let tab = |index: usize| layer_ui::DocumentTab { id: format!("tab-{index}"), title: format!("tab-{index}"), active: index == 1, modified: false, location: String::new(), width: 1000, height: 1000 };
            Arc::make_mut(&mut Arc::make_mut(&mut shown).document).tabs = (1..=self.tabs).map(tab).collect();
            let labels: Vec<_> = (1..=self.tabs as u64).map(|id| layer_ui::DocumentTabLabel { id, title: format!("tab-{id}"), location: String::new(), uri: None, export_uri: None, modified: false }).collect();
            let new_drawing = self.session.command(CommandId::NewDocument);
            Arc::make_mut(&mut shown).drawing_selector_menu = Some(Arc::new(layer_ui::DrawingSelector::new(&labels, 1, &new_drawing, self.session.localization()).with_order_history(true, true, self.session.localization()).context_menu()));
        }
        self.host.update_snapshot(shown, self.now);
    }

    fn settle(&mut self) { self.settle_frames(30, 20_000_000); }

    fn settle_frames(&mut self, frames: usize, step_ns: u64) {
        for _ in 0..frames {
            self.now += step_ns;
            let built = self.host.build_scene(self.viewport, self.scale, Some(true), self.now);
            let actions = built.actions;
            self.router.sync(built.scene.hit_regions);
            self.frames += 1;
            self.host.record_submitted_scene(self.frames);
            self.host.ack_scene_presented(self.frames);
            if !actions.is_empty() {
                for action in actions { let _ = self.session.dispatch(action); }
                self.publish();
            }
        }
    }

    fn apply(&mut self, out: crate::UiEventOutcome) { self.apply_with(out, |rig| rig.settle()); }

    fn apply_with(&mut self, out: crate::UiEventOutcome, settle: impl FnOnce(&mut Self)) {
        self.actions.extend(out.ui_actions().map(|a| format!("{a:?}").chars().take(2000).collect::<String>()));
        for op in &out.ops {
            if let AppOutputOp::Action(crate::SessionCommand::Chrome { event, facts, viewport }) = op { let _ = self.session.input(layer_ui::UiInput::Chrome { event: *event, facts: facts.clone(), viewport: *viewport }); }
            if let AppOutputOp::Action(crate::SessionCommand::Proof(action)) = op { let _ = layer_ui::proof_panel::apply(&mut self.session, action.clone()); }
            let text = format!("{op:?}");
            if text.starts_with("Action(Ui(") { continue; }
            match op {
                AppOutputOp::Action(command) if !format!("{command:?}").starts_with("Chrome") && !format!("{command:?}").starts_with("Ui(") => self.actions.push(format!("{command:?}")),
                _ => self.ops.push(text.chars().take(80).collect()),
            }
        }
        for action in out.into_ui_actions() {
            if let UiAction::PrintProof { edit, .. } = &action {
                self.print.edit(edit.clone());
                if let Ok(recipe) = self.print.recipe() { let _ = self.session.set_proof_recipe(Some(recipe)); }
                continue;
            }
            let _ = self.session.dispatch(action);
        }
        self.answer_requests();
        self.publish();
        settle(self);
    }

    fn answer_requests(&mut self) {
        use layer_ui::{DocumentRequest, HostRequestKind, PaletteCommand};
        enum Answer { Color, Prompt, New }
        for request in self.session.take_saved_profile_requests() {
            if matches!(request, layer_ui::saved_profiles::SavedProfileRequest::List) { self.session.set_saved_profiles(Arc::from([]), None); }
        }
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
                Answer::New => UiAction::OpenNewDrawing { screen: None, untitled: 2 },
            };
            let _ = self.session.dispatch(action);
        }
    }

    fn at(&self, locator: &str) -> Option<[f32; 2]> { locate(&self.host, locator) }

    fn release_open_press(&mut self) {
        let Some(at) = self.open_press.take() else { return };
        self.now += 8_000_000;
        let out = self.press(ContactPhase::Up, at, false);
        self.apply(out);
    }

    fn focus(&mut self, locator: &str) {
        let Some((target_node, _)) = locate_node(&self.host, locator) else { return };
        self.now += 50_000_000;
        let request = accesskit::ActionRequest { action: accesskit::Action::Focus, target_tree: accesskit::TreeId::ROOT, target_node, data: None };
        let out = self.host.apply_accessibility_action(request, self.now);
        self.apply(out);
    }

    fn menu_open(&self) -> bool { self.host.active_menu_popup().is_some() }

    fn click(&mut self, at: [f32; 2]) -> crate::UiEventOutcome {
        self.now += 300_000_000;
        match self.host.menu_placement().filter(|(_, menu)| menu.contains(at)) {
            Some(_) => self.host.popup_pointer_click(at),
            None if self.finger => {
                let mut down = self.router.touch(&mut self.host, 5, ctk::PointerPhase::Down, at, (self.viewport, self.scale), self.now);
                let up = self.router.touch(&mut self.host, 5, ctk::PointerPhase::Up, at, (self.viewport, self.scale), self.now + 40_000_000);
                down.merge_changes(&up);
                down.ops.extend(up.ops);
                down
            }
            None => {
                let _ = self.host.pointer_hover_with(Some(at), Some(ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }), ctk::KeyModifiers::default(), self.now - 1_000_000);
                let mut down = self.router.mouse(&mut self.host, ctk::PointerPhase::Down, at, self.viewport, self.scale, self.now);
                let up = self.router.mouse(&mut self.host, ctk::PointerPhase::Up, at, self.viewport, self.scale, self.now + 1);
                down.merge_changes(&up);
                down.ops.extend(up.ops);
                down
            }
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
        self.gestured = at;
        match name {
            "tap" => { let out = self.click(at); self.apply(out); }
            "hover" => {
                self.now += 300_000_000;
                let out = self.host.pointer_hover_with(Some(at), Some(ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }), KeyModifiers::default(), self.now);
                self.apply(out);
            }
            "dtap" => {
                let first = self.click(at);
                self.apply_with(first, |_| {});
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
            "mdown" => {
                self.now += 300_000_000;
                self.open_press = Some(at);
                let out = self.press(ContactPhase::Down, at, false);
                self.apply_with(out, |rig| rig.settle_frames(1, 8_000_000));
            }
            "mmove" => {
                let delta = vector();
                for step in 1..=6 {
                    self.now += 8_000_000;
                    let f = step as f32 / px(6);
                    let to = [at[0] + delta[0] * f, at[1] + delta[1] * f];
                    self.open_press = Some(to);
                    let out = self.press(ContactPhase::Move, to, false);
                    self.apply_with(out, |rig| rig.settle_frames(1, 8_000_000));
                }
            }
            "down" => {
                self.now += 300_000_000;
                let out = self.press(ContactPhase::Down, at, true);
                self.apply_with(out, |rig| rig.settle_frames(1, 8_000_000));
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
                self.apply_with(out, |rig| rig.settle_frames(1, 8_000_000));
                for step in 1..=12 {
                    self.now += 8_000_000;
                    let f = step as f32 / px(12);
                    let out = self.press(ContactPhase::Move, [at[0] + delta[0] * f, at[1] + delta[1] * f], finger);
                    self.apply_with(out, |rig| rig.settle_frames(1, 8_000_000));
                }
                self.now += 8_000_000;
                let out = self.press(ContactPhase::Up, [at[0] + delta[0], at[1] + delta[1]], finger);
                self.apply(out);
            }
            "pair" => {
                let beside = vector();
                let place = |finger: u64, step: u32| {
                    let spread = px(step as u16 * 6);
                    if finger == 5 { [at[0] - spread, at[1]] } else { [at[0] + beside[0] + spread, at[1] + beside[1]] }
                };
                self.now += 300_000_000;
                let out = self.press(ContactPhase::Down, at, true);
                self.apply_with(out, |rig| rig.settle_frames(1, 8_000_000));
                self.now += 8_000_000;
                let out = self.host.touch_event(6, ContactPhase::Down, place(6, 0), self.viewport, self.now);
                self.apply_with(out, |rig| rig.settle_frames(1, 8_000_000));
                for (phase, step) in (1..=6).map(|step| (ContactPhase::Move, step)).chain([(ContactPhase::Up, 6)]) {
                    self.now += 8_000_000;
                    for finger in [5, 6] {
                        let out = self.host.touch_event(finger, phase, place(finger, step), self.viewport, self.now);
                        self.apply_with(out, |rig| rig.settle_frames(1, 8_000_000));
                    }
                }
            }
            "scroll" => {
                self.now += 300_000_000;
                match self.host.menu_placement().filter(|(_, menu)| menu.contains(at)) {
                    Some(_) => {
                        let _ = self.host.popup_scroll(at, vector()[1]);
                        self.settle();
                    }
                    None => {
                        let out = self.host.scroll_event(at, vector(), self.now);
                        self.apply(out);
                    }
                }
            }
            "key" => self.key(argument),
            "ime" => {
                let (kind, text) = argument.split_once(':').unwrap();
                let ime = if kind == "commit" { ctk::ImeEvent { commit: Some(text.into()), ..Default::default() } } else { ctk::ImeEvent { preedit: Some(text.into()), ..Default::default() } };
                self.now += 50_000_000;
                let out = self.host.ime_event(&ime, self.now);
                self.apply(out);
            }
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

    fn key_press(&mut self, keysym: u32, utf8: &str) { self.key_chord(keysym, utf8, KeyModifiers::default()); }

    fn key_chord(&mut self, keysym: u32, utf8: &str, modifiers: KeyModifiers) {
        self.now += 50_000_000;
        let press = KeyPress { keysym, utf8: utf8.into(), modifiers };
        let out = self.host.key_event(&press, self.now);
        let consumed = out.consumed;
        self.apply(out);
        if consumed { return; }
        let Some(ctk::KeyName { name, latin }) = press.name() else { return };
        let input = layer_ui::UiInput::Key { key: name.clone(), latin, pressed: true, repeat: false, modifiers: crate::command_modifiers(modifiers), editing: false, divider: self.host.focused_divider() };
        if self.session.input(input).is_ok_and(|reply| reply.handled) {
            self.actions.push(format!("Shortcut {name}"));
            self.publish();
            self.settle();
        }
    }

    fn focused_node(&self) -> Option<accesskit::NodeId> { Some(self.host.build_accessibility_tree().focus) }

    fn key(&mut self, name: &str) {
        use ctk::text_edit as k;
        if let Some((modifier, letter)) = name.split_once('+') {
            let modifiers = KeyModifiers { ctrl: modifier == "Ctrl", shift: modifier == "Shift", alt: modifier == "Alt", ..KeyModifiers::default() };
            let letter = letter.to_ascii_lowercase();
            return self.key_chord(letter.chars().next().unwrap() as u32, &letter, modifiers);
        }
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

fn locate(host: &WorkspaceHost, locator: &str) -> Option<[f32; 2]> { locate_node(host, locator).map(|(_, at)| at) }

fn locate_node(host: &WorkspaceHost, locator: &str) -> Option<(accesskit::NodeId, [f32; 2])> {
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
    tree.nodes.iter().filter(|(_, node)| node.bounds().is_some()).filter(|(_, node)| match kind {
        "id" => matches(node.author_id()),
        "tile" => node.author_id().is_some_and(|author| is_tile(host, author, pattern)),
        "any" => matches(node.label()),
        "slider" => role(node) == "Slider" && matches(node.label()),
        "radio" => role(node) == "RadioButton" && matches(node.label()),
        "input" => matches!(role(node).as_str(), "TextInput" | "SearchInput") && matches(node.label()),
        "button" => role(node) == "Button" && matches(node.label()),
        _ => !inert(node) && matches(node.label()),
    }).nth(nth).and_then(|(id, node)| node.bounds().map(|b| (*id, [((b.x0 + b.x1) * 0.5) as f32 + offset[0], ((b.y0 + b.y1) * 0.5) as f32 + offset[1]])))
}

fn tile_name(control: layer_ui::ToolbarControl) -> String {
    let control = serde_json::to_value(control).unwrap();
    ["slot", "command", "kind"].iter().find_map(|field| control[field].as_str()).unwrap().to_owned()
}

fn is_tile(host: &WorkspaceHost, author: &str, name: &str) -> bool {
    let layout = host.latest_layout();
    layout.hits.iter().any(|(_, hit)| matches!(layout.parts.panel(*hit), Some((panel, PanelPart::ToolbarTile { tile_id, control }))
        if tile_name(control) == name && author == format!("tile-{}-{tile_id}", crate::a11y::panel_slug(panel))))
}

fn locate_bounds(host: &WorkspaceHost, locator: &str) -> Option<ctk_scene::Rect> {
    let (node, _) = locate_node(host, locator)?;
    let tree = host.build_accessibility_tree();
    let b = tree.nodes.iter().find(|(id, _)| *id == node)?.1.bounds()?;
    Some(ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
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
            Some(("V", locator)) => locate_bounds(&rig.host, locator).is_some_and(|bounds| !bounds.contains(rig.gestured)),
            Some(("Z", needle)) => !rig.actions.iter().any(|a| a.contains(needle)),
            Some(("F", locator)) => locate_node(&rig.host, locator).map(|(node, _)| node) == rig.focused_node(),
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
    for step in expanded_scene(row.scene).split('>').skip(1) {
        let (gesture, target) = step.split_once('@').unwrap();
        let at = rig.at(target).ok_or_else(|| format!("not mounted ({target}) before the step {gesture}"))?;
        match gesture {
            "focus" => rig.focus(target),
            _ => rig.gesture(gesture, at),
        }
    }
    rig.actions.clear();
    let at = if row.locator == "-" { [0.0, 0.0] } else { rig.at(row.locator).ok_or_else(|| format!("not mounted ({})", row.locator))? };
    if row.gesture.starts_with("key:") && row.locator != "-" && !row.scene.contains(">focus@") {
        rig.gesture("tap", at);
        rig.actions.clear();
    }
    rig.gesture(row.gesture, at);
    rig.release_open_press();
    expectation_met(row.expect, &rig).map_err(|why| format!("{why}; tapped {at:?}, hit {:?}", rig.host.hit_probe(&[at]).first().cloned().flatten()))
}

mod every_gtk_interaction_handler_has_the_same_effect_in_the_ctk_app {
    use super::*;

    shards!(audit_rows:
        shard_00 shard_01 shard_02 shard_03 shard_04 shard_05 shard_06 shard_07 shard_08 shard_09 shard_10 shard_11
        shard_12 shard_13 shard_14 shard_15 shard_16 shard_17 shard_18 shard_19 shard_20 shard_21 shard_22 shard_23
        shard_24 shard_25 shard_26 shard_27 shard_28 shard_29 shard_30 shard_31 shard_32 shard_33 shard_34 shard_35
        shard_36 shard_37 shard_38 shard_39 shard_40 shard_41 shard_42 shard_43 shard_44 shard_45 shard_46 shard_47);

    #[test]
    fn excludes_only_the_pinned_rows() {
        let rows = inventory_rows();
        let excluded: Vec<String> = rows.iter().filter_map(|row| row.scene.strip_prefix("-:").map(|reason| row_line(row, reason))).collect();
        println!("rows {} excluded {}", rows.len(), excluded.len());
        for line in &excluded { println!("EXCLUDED {line}"); }
        assert_eq!(excluded.len(), EXCLUDED_ROWS, "pinned counts may only shrink; lower them when rows land");
    }
}

fn row_line(row: &InventoryRow, why: &str) -> String { format!("{} [{}] {} ({}): {} at {}", row.id, row.area, row.element, row.gesture, why, row.sites) }

fn audit_rows(shard: usize, shards: usize) {
    std::thread::Builder::new().stack_size(256 << 20).spawn(move || audit_every_row(shard, shards)).unwrap().join().unwrap();
}

fn audit_every_row(shard: usize, shards: usize) {
    ctk::with_shared_measurer(|m| m.fonts().wait_until_ready());
    let rows = inventory_rows();
    let active: Vec<&InventoryRow> = rows.iter().skip(shard).step_by(shards).filter(|row| !row.scene.starts_with("-:")).collect();
    let (mut failing, mut unreached) = (Vec::new(), Vec::new());
    for row in &active {
        let Some(scene) = inventory_scene(expanded_scene(row.scene).split('>').next().unwrap()) else { unreached.push(row_line(row, "no scene")); continue };
        if let Err(why) = run_row(row, scene) { failing.push(row_line(row, &why)); }
    }
    println!("shard {shard} of {shards}: active rows {} failing {} unreached {}", active.len(), failing.len(), unreached.len());
    for line in &failing { println!("FAIL {line}"); }
    for line in &unreached { println!("UNREACHED {line}"); }
    assert!(failing.is_empty() && unreached.is_empty(), "every active row reaches its scene and has its GTK effect");
}

#[test]
fn bs_hdr_the_brush_settings_header_keeps_every_slot_fixed_across_brush_type_and_change_count() {
    std::thread::Builder::new().stack_size(256 << 20).spawn(|| {
        ctk::with_shared_measurer(|m| m.fonts().wait_until_ready());
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let mut rig = LiveRig::new(inventory_scene("brushfull").unwrap());
        let slots = |rig: &LiveRig| {
            let view = rig.session.state().brush_settings.clone().expect("Brush Settings is open");
            let tree = rig.host.build_accessibility_tree();
            let find = |role: accesskit::Role, label: &str| tree.nodes.iter().find(|(_, n)| n.role() == role && n.label() == Some(label))
                .and_then(|(_, n)| n.bounds()).unwrap_or_else(|| panic!("no {role:?} {label}"));
            let more = loc.text(layer_ui::MessageId::COMMON_MORE);
            let buttons = [view.undo_tooltip.as_str(), view.redo_tooltip.as_str(), more.as_ref()]
                .map(|label| find(accesskit::Role::Button, label));
            let kind = view.brush_type.as_ref().expect("the brush has a Type");
            (view.title.clone(), view.changes_text.clone(), kind.current, [find(accesskit::Role::ComboBox, &kind.label), buttons[0], buttons[1], buttons[2],
                find(accesskit::Role::Button, &view.close_tooltip)])
        };
        let first = slots(&rig);
        let panel = rig.session.state().brush_settings.as_ref().unwrap().bounds;
        assert!(
            first.3[0].x1 as f32 <= panel.x + layer_ui::DrawerScale::dialog().brush_sidebar_width() + 1.0
                && first.3[0].y0 as f32 > panel.y + 55.0
                && first.3[0].y1 as f32 <= panel.y + panel.height + 1.0,
            "Type sits at the bottom of the editor sidebar: {:?} in {panel:?}",
            first.3[0],
        );
        let kind = rig.session.state().brush_settings.as_ref().unwrap().brush_type.as_ref().unwrap().options.iter().find(|o| !o.selected).unwrap().action.clone();
        let _ = rig.session.dispatch(kind);
        rig.publish();
        rig.settle();
        let typed = slots(&rig);
        let other = layer_ui::brush_catalog_localized(&loc).find(|brush| brush.label.len() > first.0.len() + 6).expect("a brush with a longer name").id;
        let _ = rig.session.dispatch(UiAction::SelectBrush { id: other });
        rig.publish();
        rig.settle();
        let renamed = slots(&rig);
        let _ = rig.session.dispatch(UiAction::SetBrushSize { value: 77.0 });
        let _ = rig.session.dispatch(UiAction::SetBrushOpacity { value: 0.3 });
        rig.publish();
        rig.settle();
        let changed = slots(&rig);
        assert!(typed.2 != first.2 && renamed.0 != first.0 && changed.1 != renamed.1, "the states differ: {:?} {:?} {:?}", (&first.0, &first.1, first.2), (&renamed.0, renamed.2), changed.1);
        for (state, rects) in [("Type", typed.3), ("brush", renamed.3), ("change count", changed.3)] {
            assert_eq!(rects, first.3, "a {state} change moves no header slot");
        }
    }).unwrap().join().unwrap();
}
