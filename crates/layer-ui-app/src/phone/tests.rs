use std::sync::Arc;

use layer_ui::{Bounds, ContactPhase, PhoneAction, PhoneLayout, Platform, UiAction, UiSession, UiSnapshot, WorkspacePreset};
use layer_ui_kit::components::header::phone::PhonePart;

use crate::WorkspaceHost;
use crate::tests::{DummyRenderer, OutcomeActions, apply_host_measurements, snap_from, test_session_with_preset};

pub(super) const PHONES: [[f32; 2]; 2] = [[390., 844.], [430., 932.]];

pub(super) struct Phone {
    pub session: UiSession<DummyRenderer>,
    pub host: WorkspaceHost,
    pub snap: Arc<UiSnapshot>,
    pub viewport: [f32; 2],
    pub scale: f32,
    pub seq: u64,
    pub now: u64,
}

impl Phone {
    pub fn new(viewport: [f32; 2], insets: ctk::WindowInsets) -> Self { Self::on(Platform::Gtk, 1., viewport, insets) }

    pub fn paint(viewport: [f32; 2], insets: ctk::WindowInsets) -> Self {
        Self::on_preset(Platform::Gtk, 1., viewport, insets, WorkspacePreset::Illustrator)
    }

    pub fn note10() -> Self {
        Self::note10_preset(WorkspacePreset::Painter)
    }

    pub fn note10_preset(preset: WorkspacePreset) -> Self {
        let insets = ctk::WindowInsets { safe_area: ctk::EdgeInsets { top: 30., bottom: 48., ..Default::default() }, ..Default::default() };
        Self::on_preset(Platform::Android, 2.625, [1080. / 2.625, 2280. / 2.625], insets, preset)
    }

    pub fn on(platform: Platform, scale: f32, viewport: [f32; 2], insets: ctk::WindowInsets) -> Self {
        Self::on_preset(platform, scale, viewport, insets, WorkspacePreset::Painter)
    }

    pub fn on_preset(platform: Platform, scale: f32, viewport: [f32; 2], insets: ctk::WindowInsets, preset: WorkspacePreset) -> Self {
        let mut session = test_session_with_preset(platform, viewport.map(|v| (v * scale) as u32), preset);
        let snap = apply_host_measurements(&mut session, viewport, scale, 1);
        let mut host = WorkspaceHost::new();
        let mut chrome = ctk::WindowChromeState::from_flags(false, false, Default::default(), Default::default());
        chrome.insets = insets;
        host.set_window_chrome(chrome);
        host.update_snapshot(snap.clone(), 0);
        let mut phone = Self { session, host, snap, viewport, scale, seq: 2, now: 0 };
        phone.settle();
        phone
    }

    pub fn settle(&mut self) {
        for _ in 0..4 {
            self.now += 1_000_000;
            let actions = self.host.build_scene(self.viewport, self.scale, Some(false), self.now).actions;
            if actions.is_empty() { return; }
            for action in actions { self.session.dispatch(action).unwrap(); }
            self.publish();
        }
    }

    pub fn publish(&mut self) {
        self.seq += 1;
        let mut snap = snap_from(&mut self.session, Some(&self.snap), self.seq);
        let loc = self.session.localization().clone();
        let label = layer_ui::DocumentTabLabel::new(1, &self.session.state().document_file, &loc);
        let selector = layer_ui::DrawingSelector::new(&[label], 1, &self.session.command(layer_ui::CommandId::NewDocument), &loc);
        Arc::make_mut(&mut snap).phone_menu = self.session.phone_menu().filter(|_| self.session.state().phone.menu)
            .map(|menu| Arc::new(menu.view(&selector, Platform::Gtk, &loc)));
        self.snap = snap;
        self.host.update_snapshot(self.snap.clone(), self.now);
    }

    pub fn apply(&mut self, actions: impl IntoIterator<Item = UiAction>) {
        for action in actions { self.session.dispatch(action).unwrap(); }
        self.publish();
        self.settle();
    }

    pub fn layout(&self) -> PhoneLayout { self.session.phone_layout().expect("phone presentation") }

    pub fn part_rect(&self, part: PhonePart) -> Option<ctk_scene::Rect> {
        let layout = self.host.latest_layout();
        layout.hits.iter().find_map(|(rect, hit)| (layout.parts.phone(*hit) == Some(part)).then_some(*rect))
    }

    pub fn tap(&mut self, point: [f32; 2]) -> Vec<UiAction> {
        self.now += 1_000_000;
        let down = self.host.touch_event(1, ContactPhase::Down, point, self.viewport, self.now);
        let mut actions = self.deliver(down);
        self.now += 20_000_000;
        let up = self.host.touch_event(1, ContactPhase::Up, point, self.viewport, self.now);
        actions.extend(self.deliver(up));
        actions
    }

    pub fn deliver(&mut self, out: crate::UiEventOutcome) -> Vec<UiAction> {
        out.ops.into_iter().filter_map(|op| match op {
            crate::AppOutputOp::Action(crate::SessionCommand::Chrome { event, facts, viewport }) => {
                self.session.input(layer_ui::UiInput::Chrome { event, facts, viewport }).unwrap();
                None
            }
            crate::AppOutputOp::Action(crate::SessionCommand::Ui(action)) => Some(action),
            _ => None,
        }).collect()
    }
}

pub(super) fn iphone_portrait() -> ctk::WindowInsets {
    ctk::WindowInsets {
        safe_area: ctk::EdgeInsets { top: 47., bottom: 34., ..Default::default() },
        cutout: ctk::EdgeInsets { top: 47., ..Default::default() },
        ..Default::default()
    }
}

pub(super) fn center(rect: Bounds) -> [f32; 2] { [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5] }

fn to_bounds(rect: ctk_scene::Rect) -> Bounds { Bounds { x: rect.x, y: rect.y, width: rect.width, height: rect.height } }

#[test]
fn phone_bars_mount_the_shared_layout_inside_shell_insets_and_tap_through_shared_actions() {
    for viewport in PHONES {
        let mut phone = Phone::paint(viewport, iphone_portrait());
        assert_eq!(phone.session.state().phone.insets, [0., 47., 0., 0.], "{viewport:?}: the bars clear only the camera side");
        assert_eq!(phone.session.state().phone.safe_area, [0., 47., 0., 34.], "{viewport:?}: pages keep the whole safe area");
        let layout = phone.layout();
        assert_eq!(layout.edge, layer_ui::Edge::Top);
        let presented = phone.host.latest_layout().resolved.as_ref().and_then(|r| r.phone.clone()).unwrap();
        assert_eq!(presented.bars, layout.bars);
        assert!(layout.bars[0].y >= 47. && (layout.bars[1].y + layout.bars[1].height - (viewport[1] - 8.)).abs() < 0.5,
            "{viewport:?}: the Capy bar sits over the home indicator like the native host's: {:?}", layout.bars[1]);
        let hits = phone.host.latest_layout();
        assert!(hits.hits.iter().all(|(_, hit)| hits.parts.header(*hit).is_none()), "the title bar yields to the phone bars");
        let tiles = phone.session.state().workspace.layout.phone.clone().unwrap();
        for (index, tile) in tiles.iter().enumerate().filter(|(_, t)| t.control != layer_ui::ToolbarControl::Divider) {
            assert_eq!(phone.part_rect(PhonePart::Tool(tile.id)).map(to_bounds), Some(layout.tool_hits[index]), "{viewport:?} tile {index}");
        }
        assert_eq!(phone.part_rect(PhonePart::Capy).map(to_bounds), Some(layout.capy_target));
        assert_eq!(phone.part_rect(PhonePart::Settings).map(to_bounds), Some(layout.settings_hit));
        assert_eq!(phone.part_rect(PhonePart::Slider(0)).map(to_bounds), Some(layout.size));
        assert_eq!(phone.part_rect(PhonePart::Slider(1)).map(to_bounds), Some(layout.strength));
        let tree = phone.host.latest_layout();
        let mut capy_bar: Vec<String> = tree.hits.iter().filter(|(rect, _)| layout.bars[1].contains(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5))
            .filter_map(|(_, hit)| tree.parts.phone(*hit)).map(|part| format!("{part:?}")).collect();
        capy_bar.sort();
        capy_bar.dedup();
        assert_eq!(capy_bar, ["Bar(1)", "Capy", "Settings", "Slider(0)", "Slider(1)"], "{viewport:?}: Gallery sits in Capy's menu, not on the bar");

        let tool = tiles.iter().position(|t| matches!(t.control, layer_ui::ToolbarControl::Command { .. })).unwrap();
        let actions = phone.tap(center(layout.tools[tool]));
        assert!(actions.contains(&UiAction::Phone { action: PhoneAction::Tool { tile: tiles[tool].id } }), "{viewport:?}: {actions:?}");
        let actions = phone.tap(center(layout.capy));
        assert_eq!(actions, [UiAction::Phone { action: PhoneAction::Capy }]);
        phone.apply(actions);
        assert!(phone.session.state().phone.menu);
        let actions = phone.tap(center(layout.settings));
        assert!(actions.is_empty(), "a tap outside the open menu only closes it: {actions:?}");
        phone.apply(actions);
        assert!(!phone.session.state().phone.menu);
        let actions = phone.tap(center(layout.settings));
        assert_eq!(actions, [UiAction::Phone { action: PhoneAction::ToolSettings }]);

        let sketch = Phone::new(viewport, iphone_portrait());
        assert_eq!(sketch.part_rect(PhonePart::Settings), None);
        let stree = sketch.host.latest_layout();
        let mut sketch_bar: Vec<String> = stree.hits.iter().filter(|(rect, _)| sketch.layout().bars[1].contains(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5))
            .filter_map(|(_, hit)| stree.parts.phone(*hit)).map(|part| format!("{part:?}")).collect();
        sketch_bar.sort();
        sketch_bar.dedup();
        assert_eq!(sketch_bar, ["Bar(1)", "Capy", "Slider(0)", "Slider(1)"]);
    }
}

#[test]
fn phone_sliders_scrub_the_brush_and_stretch_over_two_tiles() {
    let mut phone = Phone::new(PHONES[0], ctk::WindowInsets::default());
    let layout = phone.layout();
    let size = layout.size;
    let start = [size.x + size.width * 0.5, size.y + size.height * 0.5];
    phone.now += 1_000_000;
    let down: Vec<_> = phone.host.touch_event(1, ContactPhase::Down, start, phone.viewport, phone.now).into_ui_actions().collect();
    assert!(down.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::Slider { control, phase: ContactPhase::Down, .. } } if *control == PhoneLayout::SLIDERS[0])), "{down:?}");
    let before = phone.session.state().brush.diameter;
    let far = [size.x + size.width, start[1] + 2. * layout.tile];
    phone.now += 16_000_000;
    let moved: Vec<_> = phone.host.touch_event(1, ContactPhase::Move, far, phone.viewport, phone.now).into_ui_actions().collect();
    phone.now += 16_000_000;
    let up: Vec<_> = phone.host.touch_event(1, ContactPhase::Up, far, phone.viewport, phone.now).into_ui_actions().collect();
    assert!(up.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::Slider { control, phase: ContactPhase::Up, .. } } if *control == PhoneLayout::SLIDERS[0])), "{up:?}");
    phone.apply(down.into_iter().chain(moved).chain(up));
    let after = phone.session.state().brush.diameter;
    assert!(after > before, "dragging right and two tiles away grows the brush: {before} -> {after}");
    let geometry = layer_ui_kit::components::header::phone::phone_slider_geometry(&layout, 0);
    assert_eq!(geometry.stretch_distance, layout.slider_stretch_distance());
}

fn touch(phone: &mut Phone, phase: ContactPhase, point: [f32; 2], after: u64) -> Vec<UiAction> {
    phone.now += after;
    let out = phone.host.touch_event(1, phase, point, phone.viewport, phone.now);
    phone.deliver(out)
}

#[test]
fn holding_a_phone_tile_opens_its_menu_and_dragging_on_moves_it_once() {
    for viewport in PHONES {
        let mut phone = Phone::new(viewport, ctk::WindowInsets::default());
        let layout = phone.layout();
        let order = |phone: &Phone| phone.session.state().workspace.layout.phone.clone().unwrap().iter().map(|t| t.id).collect::<Vec<_>>();
        let before = order(&phone);
        let mut actions = touch(&mut phone, ContactPhase::Down, center(layout.tools[1]), 1_000_000);
        let due = phone.host.next_timer_ns().expect("a held phone tile has a hold deadline");
        phone.now = due;
        assert!(phone.host.tick_timers(due).popup_changed);
        let menu = phone.host.active_menu_popup().expect("holding a phone tile opens its menu");
        let expected = phone.snap.context_menu(layer_ui::ContextTarget::PhoneTile { tile: before[1] }).unwrap();
        assert_eq!(menu.items.iter().filter(|row| !row.heading).map(|row| row.label.as_str()).collect::<Vec<_>>(),
            expected.sections.iter().flatten().filter(|item| !item.is_heading()).map(|item| item.label.as_str()).collect::<Vec<_>>());
        let to = center(layout.tools[4]);
        actions.extend(touch(&mut phone, ContactPhase::Move, [to[0], to[1] + 2.], 16_000_000));
        assert!(phone.host.active_menu_popup().is_none(), "dragging on closes the tile's menu");
        actions.extend(touch(&mut phone, ContactPhase::Up, to, 16_000_000));
        let moves: Vec<_> = actions.iter().filter(|a| matches!(a, UiAction::Phone { action: PhoneAction::MoveTool { .. } })).cloned().collect();
        assert_eq!(moves, [UiAction::Phone { action: PhoneAction::MoveTool { tile: before[1], before: Some(before[5]) } }], "{viewport:?}: {actions:?}");
        phone.apply(moves);
        let after = order(&phone);
        assert_eq!(after.iter().position(|id| *id == before[1]), Some(4), "{after:?}");
    }
}

#[test]
fn holding_capy_and_dropping_it_on_the_toolbar_swaps_the_bars() {
    let mut phone = Phone::new(PHONES[0], ctk::WindowInsets::default());
    let layout = phone.layout();
    let mut actions = touch(&mut phone, ContactPhase::Down, center(layout.capy), 1_000_000);
    let due = phone.host.next_timer_ns().expect("Capy has a hold deadline");
    phone.now = due;
    actions.extend(phone.host.tick_timers(due).into_ui_actions());
    assert!(actions.contains(&UiAction::Phone { action: PhoneAction::CapyHold }), "{actions:?}");
    let bar = center(layout.bars[0]);
    actions.extend(touch(&mut phone, ContactPhase::Move, bar, 16_000_000));
    actions.extend(touch(&mut phone, ContactPhase::Up, bar, 16_000_000));
    assert!(actions.contains(&UiAction::Phone { action: PhoneAction::CapyDrop { position: bar } }), "{actions:?}");
    phone.apply(actions);
    assert!(phone.session.state().phone.swapped);
}

#[test]
fn phone_drawers_open_from_their_tile_along_the_bar() {
    for viewport in PHONES {
        let mut phone = Phone::new(viewport, ctk::WindowInsets::default());
        let layout = phone.layout();
        let tiles = phone.session.state().workspace.layout.phone.clone().unwrap();
        let index = tiles.iter().position(|t| t.control == layer_ui::ToolbarControl::Panel { panel: layer_ui::Panel::Layers }).unwrap();
        let actions = phone.tap(center(layout.tools[index]));
        phone.apply(actions);
        let drawer = phone.session.state().customization.drawer.clone().expect("the Layers tile opens its drawer");
        assert_eq!(drawer.anchor, layer_ui::DrawerAnchor::Phone { anchor: layer_ui::PhoneDrawerAnchor::Tool(tiles[index].id) });
        phone.now += 1_000_000_000;
        phone.host.build_scene(viewport, 1., Some(false), phone.now);
        let tree = phone.host.latest_layout();
        let body = tree.hits.iter().find_map(|(rect, hit)| matches!(tree.parts.workspace(*hit),
            Some(crate::workspace::WorkspacePart::DrawerBody { id: crate::hit::DrawerId::Phone, .. })).then_some(*rect))
            .expect("the phone drawer is presented");
        let tile = layout.tools[index];
        assert!((body.y - (tile.y + tile.height + 8.)).abs() < 1., "{viewport:?}: the drawer hangs below its tile: {body:?}");
        assert!(body.x >= layout.bars[0].x - 0.5 && body.max_x() <= layout.bars[0].x + layout.bars[0].width + 0.5, "{viewport:?}: {body:?}");
        assert!(body.max_y() <= layout.capy.y, "{viewport:?}: the drawer stays above the Capy bar: {body:?}");
    }
}

#[test]
fn a_quick_drag_from_a_phone_tile_capy_or_settings_moves_the_window_and_a_tap_still_activates() {
    use ctk::{PressAuthority, PressGrant};
    use crate::AppOutputOp;
    let mut phone = Phone::paint(PHONES[0], ctk::WindowInsets::default());
    let layout = phone.layout();
    for (index, start) in [center(layout.tools[1]), center(layout.capy), center(layout.settings)].into_iter().enumerate() {
        let serial = 20 + index as u32;
        phone.now += 1_000_000_000;
        let grant = PressGrant::from_native_boundary(PressAuthority::new(1, u64::from(serial)).with_native_serial(0, serial));
        phone.host.dispatch_pointer(ctk::PointerEvent::touch(5, ctk::PointerPhase::Down, start, phone.viewport, phone.now).with_press_grant(Some(grant)));
        let mut ops = Vec::new();
        for step in 1..=4 {
            phone.now += 8_000_000;
            ops.extend(phone.host.touch_event(5, ContactPhase::Move, [start[0] + 6. * step as f32, start[1]], phone.viewport, phone.now).ops);
        }
        assert!(ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(ctk::WindowCommand::StartMove(g)) if g.serial() == Some(serial))),
            "a drag from bar button {index} moves the window: {:?}", ops.iter().map(|op| format!("{op:?}")).collect::<Vec<_>>());
        phone.now += 8_000_000;
        phone.host.touch_event(5, ContactPhase::Up, [start[0] + 24., start[1]], phone.viewport, phone.now);
    }
    let actions = phone.tap(center(layout.settings));
    assert_eq!(actions, [UiAction::Phone { action: PhoneAction::ToolSettings }]);
}

#[test]
fn crossing_the_phone_line_closes_menus_whose_openers_move() {
    let mut phone = Phone::new(PHONES[0], ctk::WindowInsets::default());
    let layout = phone.layout();
    touch(&mut phone, ContactPhase::Down, center(layout.tools[1]), 1_000_000);
    let due = phone.host.next_timer_ns().unwrap();
    phone.now = due;
    phone.host.tick_timers(due);
    touch(&mut phone, ContactPhase::Up, center(layout.tools[1]), 1_000_000);
    assert!(phone.host.active_menu_popup().is_some(), "the held tile's menu is open");
    let desktop = [1200., 900.];
    phone.session.set_viewport(desktop, desktop.map(|v| v as u32)).unwrap();
    phone.viewport = desktop;
    phone.publish();
    phone.settle();
    assert!(phone.host.active_menu_popup().is_none(), "leaving the phone frame closes the phone tile's menu");

    let edit = phone.host.target_rect(crate::TargetQuery::MainMenu).expect("the title bar is back");
    let point = [edit.x + edit.width * 0.5, edit.y + edit.height * 0.5];
    phone.now += 1_000_000;
    phone.host.pointer_event(ContactPhase::Down, layer_ui::PointerButton::Primary, point, desktop, phone.now);
    phone.now += 1_000_000;
    phone.host.pointer_event(ContactPhase::Up, layer_ui::PointerButton::Primary, point, desktop, phone.now);
    assert!(phone.host.active_menu_popup().is_some(), "the main menu is open");
    let short = [1200., 300.];
    phone.session.set_viewport(short, short.map(|v| v as u32)).unwrap();
    phone.viewport = short;
    phone.publish();
    phone.settle();
    assert!(phone.session.phone_layout().is_some());
    assert!(phone.host.active_menu_popup().is_none(), "entering the phone frame closes the title bar's menu");
}

fn menu_rect(phone: &Phone, part: layer_ui_kit::components::header::phone_menu::PhoneMenuPart) -> Option<ctk_scene::Rect> {
    let layout = phone.host.latest_layout();
    layout.hits.iter().find_map(|(rect, hit)| (layout.parts.phone_menu(*hit) == Some(part)).then_some(*rect))
}

#[test]
fn capy_menu_pages_open_in_place_go_back_by_swipe_and_keep_the_strip_beside_capy() {
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart as M;
    for viewport in PHONES {
        let mut phone = Phone::new(viewport, ctk::WindowInsets::default());
        let switcher = ["sketch", "paint"].map(|id| layer_ui::WorkspaceChoice { id: id.into(), name: id.into() }).to_vec();
        phone.session.configure_workspace_manager(layer_ui::ManagedWorkspace { id: "sketch".into(), name: "sketch".into(),
            baseline: phone.session.state().workspace.layout.clone(), choices: vec![], switcher }).unwrap();
        phone.publish();
        let layout = phone.layout();
        let actions = phone.tap(center(layout.capy));
        phone.apply(actions);
        let view = phone.snap.phone_menu.clone().expect("Capy opens its menu");
        let root = view.pages.iter().find(|page| page.parent.is_none()).unwrap();
        let (position, target) = root.sections.iter().enumerate().flat_map(|(s, section)| section.iter().enumerate().map(move |(i, row)| ([s, i], row)))
            .find_map(|(position, row)| row.target.clone().filter(|route| route.page == Some(layer_ui::MenuPageId::Application(layer_ui::ApplicationMenu::File))).map(|route| (position, route)))
            .expect("the main page lists File");
        let switcher = view.switcher.as_ref().expect("the main page carries the workspace switcher");
        let other = switcher.choices.iter().position(|choice| choice.selected != Some(true)).unwrap();
        let [choice, options, row] = [M::SwitcherChoice(other), M::SwitcherOptions, M::Switcher].map(|part| menu_rect(&phone, part).expect("the switcher sits inline"));
        assert!((menu_rect(&phone, M::Row([0, 0])).unwrap().y - row.max_y() - 4.).abs() < 1., "{viewport:?}: the switcher row keeps its own slot and GTK's 4 px gap above the drawing row");
        let inside = |r: ctk_scene::Rect| r.x >= row.x && r.max_x() <= row.max_x() && r.y >= row.y && r.max_y() <= row.max_y();
        assert!(inside(choice) && inside(options) && options.max_x() < row.max_x() - row.width * 0.1, "{viewport:?}: the switcher sits inside its row, clear of the chevron");
        assert_eq!(phone.tap([choice.x + choice.width * 0.5, choice.y + choice.height * 0.5]), [switcher.choices[other].action.clone().unwrap()]);
        assert_eq!(phone.tap([options.x + options.width * 0.5, options.y + options.height * 0.5]), [switcher.options.action.clone().unwrap()]);
        let menu = menu_rect(&phone, M::Page).expect("the menu is presented");
        let scene = phone.host.build_scene(phone.viewport, 1., Some(false), phone.now).scene;
        let in_menu = |r: &ctk_scene::Rect| r.x >= menu.x && r.max_x() <= menu.max_x() && r.y >= menu.y && r.max_y() <= menu.max_y();
        let menu_start = scene.display_list.commands.iter()
            .position(|cmd| matches!(cmd, ctk_scene::DrawCmd::GlassPanel { rect, .. } if *rect == menu))
            .expect("the menu paints its own glass backing");
        let glass: Vec<_> = scene.display_list.commands[menu_start..].iter().filter_map(|cmd| match cmd {
            ctk_scene::DrawCmd::GlassPanel { rect, contrast, .. } if in_menu(rect) => Some(contrast.is_some()), _ => None }).collect();
        assert!(!glass.is_empty() && !glass.contains(&true), "{viewport:?}: glass inside the menu keeps the menu's look: {glass:?}");
        let strip = menu_rect(&phone, M::Strip(0)).unwrap();
        assert!(menu.max_y() <= layout.capy.y && (strip.y - menu.y) > menu.height * 0.5, "{viewport:?}: the strip sits beside the Capy bar: {strip:?} in {menu:?}");
        let row = menu_rect(&phone, M::Row(position)).expect("File is a row");
        let actions = phone.tap([row.x + row.width * 0.5, row.y + row.height * 0.5]);
        assert_eq!(actions, [UiAction::Phone { action: PhoneAction::MenuSelect { route: target.clone() } }]);
        phone.apply(actions);
        assert_eq!(phone.session.state().phone.menu_navigation.current(), target);
        let back = menu_rect(&phone, M::Back).expect("a subpage has a Back row");
        let start = [back.x + 8., back.y + back.height * 2.5];
        let width = menu.width;
        let mut actions: Vec<UiAction> = Vec::new();
        phone.now += 1_000_000;
        actions.extend(phone.host.touch_event(2, ContactPhase::Down, start, viewport, phone.now).into_ui_actions());
        for step in 1..=6 {
            phone.now += 16_000_000;
            actions.extend(phone.host.touch_event(2, ContactPhase::Move, [start[0] + width * 0.08 * step as f32, start[1]], viewport, phone.now).into_ui_actions());
        }
        phone.host.build_scene(viewport, 1., Some(false), phone.now);
        phone.now += 16_000_000;
        actions.extend(phone.host.touch_event(2, ContactPhase::Up, [start[0] + width * 0.48, start[1]], viewport, phone.now).into_ui_actions());
        assert_eq!(actions, [UiAction::Phone { action: PhoneAction::MenuBack { route: target } }], "{viewport:?}");
        phone.apply(actions);
        assert!(phone.session.state().phone.menu_navigation.is_root() && phone.session.state().phone.menu);
        let swap = view.strip.iter().position(|item| item.action == Some(UiAction::Phone { action: PhoneAction::SwapSides })).unwrap();
        let swap = menu_rect(&phone, M::Strip(swap)).unwrap();
        let actions = phone.tap([swap.x + swap.width * 0.5, swap.y + swap.height * 0.5]);
        assert_eq!(actions.len(), 1, "{actions:?}");
        phone.apply(actions);
        assert!(phone.session.state().phone.swapped && phone.session.state().phone.menu, "Swap Sides keeps the menu open");
    }
}

#[test]
fn the_capy_menu_strip_leads_with_gallery_which_closes_the_menu_and_opens_the_gallery() {
    use layer_ui::CommandId;
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart as M;
    for viewport in PHONES {
        let mut phone = Phone::new(viewport, iphone_portrait());
        let actions = phone.tap(center(phone.layout().capy));
        phone.apply(actions);
        let strip: Vec<_> = phone.snap.phone_menu.as_ref().expect("Capy opens its menu").strip.iter().map(|item| item.action.clone()).collect();
        assert_eq!(strip[..2], [Some(UiAction::Invoke { command: CommandId::Gallery }), Some(UiAction::Invoke { command: CommandId::Settings })], "{viewport:?}");
        let gallery = menu_rect(&phone, M::Strip(0)).expect("the strip shows Gallery");
        let actions = phone.tap([gallery.x + gallery.width * 0.5, gallery.y + gallery.height * 0.5]);
        assert_eq!(actions, [UiAction::Invoke { command: CommandId::Gallery }], "{viewport:?}");
        phone.apply(actions);
        assert!(!phone.session.state().phone.menu, "{viewport:?}: Gallery closes the menu");
        assert!(phone.session.state().requests.iter().any(|request| matches!(request.kind,
            layer_ui::HostRequestKind::Gallery { action: layer_ui::gallery::GalleryAction::OpenScreen })), "{viewport:?}: and opens the gallery");
    }
}

#[test]
fn mob_7_rounded_display_corners_and_the_keyboard_reach_the_phone_layout() {
    let corners = ctk::CornerRadii { top_left: 40., top_right: 40., bottom_right: 32., bottom_left: 32. };
    let keyboard = ctk::EdgeInsets { bottom: 300., ..Default::default() };
    let phone = Phone::new(PHONES[0], ctk::WindowInsets { corners, keyboard, ..iphone_portrait() });
    let state = &phone.session.state().phone;
    assert_eq!((state.corners, state.keyboard), ([40., 40., 32., 32.], 300.));
}

#[test]
fn insert_tools_opens_the_tool_picker_page_inside_the_phone_frame() {
    for viewport in PHONES {
        let mut phone = Phone::new(viewport, iphone_portrait());
        phone.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None } }]);
        assert!(phone.snap.tool_picker.is_some());
        phone.now += 1_000_000_000;
        phone.host.build_scene(viewport, 1., Some(false), phone.now);
        let probe = |y: f32| crate::targets::hit_probe(phone.host.latest_layout(), &[[viewport[0] * 0.5, y]], &[]).remove(0).unwrap_or_default();
        assert!(probe(viewport[1] * 0.5).contains("Form("), "{viewport:?}: the tool picker page mounts: {}", probe(viewport[1] * 0.5));
        assert!(!probe(20.).contains("Form("), "{viewport:?}: the page keeps out of the status bar: {}", probe(20.));
        assert!(!probe(viewport[1] - 12.).contains("Form("), "{viewport:?}: the list stops at the home indicator: {}", probe(viewport[1] - 12.));
        assert!(phone.tap([viewport[0] * 0.5, viewport[1] - 12.]).is_empty(), "{viewport:?}: a tap on the home indicator picks nothing");
    }
}

#[test]
fn long_menu_pages_scroll_under_the_finger_and_wheel_and_keys_walk_and_leave_pages() {
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart as M;
    let mut phone = Phone::new(PHONES[0], ctk::WindowInsets::default());
    let layout = phone.layout();
    let actions = phone.tap(center(layout.capy));
    phone.apply(actions);
    let view = phone.snap.phone_menu.clone().unwrap();
    let longest = view.pages.iter().filter(|page| page.parent.is_some()).max_by_key(|page| page.sections.iter().flatten().count()).unwrap().id.clone();
    phone.apply([UiAction::Phone { action: PhoneAction::MenuSelect { route: longest.clone() } }]);
    let page = menu_rect(&phone, M::Page).unwrap();
    let rows = phone.snap.phone_menu.as_ref().unwrap().pages.iter().find(|p| p.id == longest).unwrap().sections.iter().flatten().count();
    assert!(rows > 12, "the longest page overflows the menu: {rows} rows");
    let point = [page.x + page.width * 0.5, page.y + page.height * 0.5];
    let before = phone.tap(point);
    phone.now += 1_000_000;
    let wheel = phone.host.scroll_event(point, [0., 240.], phone.now);
    assert!(wheel.consumed, "the wheel scrolls a long page");
    phone.settle();
    let after = phone.tap(point);
    assert!(!after.is_empty() && after != before, "the same point reaches a later row after scrolling: {before:?} -> {after:?}");
    let key = |keysym| ctk::KeyPress { keysym, utf8: String::new(), modifiers: Default::default() };
    phone.now += 1_000_000;
    let down = phone.host.key_event(&key(ctk::text_edit::KEYSYM_DOWN), phone.now);
    assert!(down.consumed, "Down walks the page's rows");
    phone.now += 1_000_000;
    let escape: Vec<_> = phone.host.key_event(&key(ctk::text_edit::KEYSYM_ESCAPE), phone.now).into_ui_actions().collect();
    assert_eq!(escape, [UiAction::Phone { action: PhoneAction::MenuBack { route: longest } }]);
}

#[test]
fn the_menu_fades_and_scales_in_from_capy_with_live_hits_and_fades_out_without_hits() {
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart as M;
    let fading = |phone: &mut Phone| {
        let built = phone.host.build_scene(phone.viewport, 1., Some(false), phone.now);
        built.scene.display_list.commands.iter().map(|cmd| built.scene.effects.effective_opacity(cmd.effect())).filter(|o| *o > 0. && *o < 1.).fold(0f32, f32::max)
    };
    let mut phone = Phone::new(PHONES[0], ctk::WindowInsets::default());
    let layout = phone.layout();
    let actions = phone.tap(center(layout.capy));
    phone.apply(actions);
    let opened = phone.now;
    phone.host.build_accessibility_tree();
    let first = phone.host.build_scene(phone.viewport, 1., Some(false), opened);
    assert!(first.animating, "the menu is still fading in on its first frames");
    assert!(menu_rect(&phone, M::Page).is_some() && menu_rect(&phone, M::Strip(0)).is_some(), "input never waits on the open motion");
    let motion = layer_ui_kit::CAPY_METRICS.motion;
    let settled = opened + motion.standard.as_nanos() as u64 + 1;
    assert!(!phone.host.build_scene(phone.viewport, 1., Some(false), settled).animating, "the open motion settles within the standard token");
    phone.now = settled;
    let actions = phone.tap(center(layout.capy));
    phone.apply(actions);
    let closing = phone.host.build_scene(phone.viewport, 1., Some(false), phone.now);
    assert!(menu_rect(&phone, M::Page).is_none() && menu_rect(&phone, M::Outside).is_none(), "a closing menu takes no input");
    assert!(closing.animating, "the closed menu fades out");
    let gone = phone.now + motion.fast.as_nanos() as u64 + 1;
    assert!(!phone.host.build_scene(phone.viewport, 1., Some(false), gone).animating, "the close settles within the fast token");
    assert!(!phone.host.latest_layout().hits.iter().any(|(_, hit)| phone.host.latest_layout().parts.phone_menu(*hit).is_some()));
    phone.apply([UiAction::Phone { action: PhoneAction::Capy }]);
    phone.now += motion.standard.as_nanos() as u64;
    assert_eq!(fading(&mut phone), 0., "an open menu is opaque");
    phone.apply([UiAction::Phone { action: PhoneAction::Capy }]);
    phone.now += motion.fast.as_nanos() as u64 / 4;
    let closing = fading(&mut phone);
    phone.apply([UiAction::Phone { action: PhoneAction::Capy }]);
    let reopened = fading(&mut phone);
    assert!(closing > 0.1 && reopened >= closing * 0.9, "a reopen continues from the closing opacity: {closing} {reopened}");
}

#[test]
fn capy_joins_its_open_menu_and_its_drawer_with_the_bridge_corners() {
    let joined = |phone: &mut Phone| {
        let capy = phone.layout().capy;
        phone.now += 1_000_000_000;
        let scene = phone.host.build_scene(phone.viewport, 1., Some(false), phone.now).scene;
        scene.display_list.commands.iter().any(|cmd| matches!(cmd, ctk_scene::DrawCmd::QuadSdf { rect, radii, .. }
            if (rect.x - capy.x).abs() < 0.5 && (rect.y - capy.y).abs() < 0.5 && (rect.width - capy.width).abs() < 0.5
                && radii.0[0] == 0. && radii.0[1] == 0. && radii.0[2] > 0. && radii.0[3] > 0.))
    };
    let mut phone = Phone::new(PHONES[0], ctk::WindowInsets::default());
    assert!(!joined(&mut phone), "a closed Capy keeps its round button");
    let actions = phone.tap(center(phone.layout().capy));
    phone.apply(actions);
    assert!(joined(&mut phone), "Capy squares the corners facing its open menu");
    phone.apply([UiAction::Phone { action: PhoneAction::Panel { panel: layer_ui::Panel::Layers } }]);
    assert!(phone.session.state().customization.drawer.is_some() && joined(&mut phone), "and those facing a drawer opened from it");
}

#[test]
fn scrubbing_a_phone_slider_shows_its_value_and_brush_preview_until_release() {
    let mut phone = Phone::new(PHONES[0], ctk::WindowInsets::default());
    let size = phone.layout().size;
    let start = [size.x + size.width * 0.5, size.y + size.height * 0.5];
    let cards = |scene: &ctk_scene::SceneTransaction| scene.display_list.commands.iter()
        .filter(|cmd| matches!(cmd, ctk_scene::DrawCmd::QuadSdf { rect, .. } if rect.max_y() <= size.y && rect.width > size.height)).count();
    let baseline = cards(&phone.host.build_scene(phone.viewport, 1., Some(false), phone.now).scene);
    touch(&mut phone, ContactPhase::Down, start, 1_000_000);
    touch(&mut phone, ContactPhase::Move, [start[0] + 30., start[1]], 16_000_000);
    let scrubbing = phone.host.build_scene(phone.viewport, 1., Some(false), phone.now);
    assert!(scrubbing.panels.requested_toolbar_stamp, "the preview asks for the brush stamp while scrubbing");
    assert!(cards(&scrubbing.scene) > baseline, "the value card sits above the Capy bar beside the handle");
    touch(&mut phone, ContactPhase::Up, [start[0] + 30., start[1]], 16_000_000);
    let released = phone.host.build_scene(phone.viewport, 1., Some(false), phone.now);
    assert!(!released.panels.requested_toolbar_stamp && cards(&released.scene) == baseline, "the preview closes on release");
}

#[test]
fn phone_tiles_are_customised_from_their_held_menus_and_a_mouse_hold_only_lifts() {
    let mut phone = Phone::new(PHONES[0], ctk::WindowInsets::default());
    let layout = phone.layout();
    let tiles = phone.session.state().workspace.layout.phone.clone().unwrap();
    let point = center(layout.tools[0]);
    phone.now += 1_000_000;
    phone.host.pointer_event(ContactPhase::Down, layer_ui::PointerButton::Primary, point, phone.viewport, phone.now);
    if let Some(due) = phone.host.next_timer_ns() { phone.now = due; phone.host.tick_timers(due); }
    assert!(phone.host.active_menu_popup().is_none(), "a mouse hold only lifts the tile");
    phone.now += 1_000_000;
    phone.host.pointer_event(ContactPhase::Up, layer_ui::PointerButton::Primary, point, phone.viewport, phone.now);
    assert!(phone.host.active_menu_popup().is_none());

    touch(&mut phone, ContactPhase::Down, point, 1_000_000);
    let due = phone.host.next_timer_ns().unwrap();
    phone.now = due;
    phone.host.tick_timers(due);
    touch(&mut phone, ContactPhase::Up, point, 1_000_000);
    let menu = phone.host.active_menu_popup().expect("a held touch opens the tile's menu").clone();
    let remove = menu.items.iter().find(|row| matches!(row.action, Some(UiAction::Phone { action: PhoneAction::RemoveTool { .. } }))).unwrap();
    let actions: Vec<_> = phone.host.popup_pointer_click(phone.host.menu_row_center(remove.rect)).into_ui_actions().collect();
    assert_eq!(actions, [UiAction::Phone { action: PhoneAction::RemoveTool { tile: tiles[0].id } }]);
    let desktop = phone.session.state().workspace.layout.panels.clone();
    phone.apply(actions);
    assert!(!phone.session.state().workspace.layout.phone.as_ref().unwrap().iter().any(|tile| tile.id == tiles[0].id));
    assert_eq!(phone.session.state().workspace.layout.panels, desktop, "phone editing leaves the desktop arrangement alone");
}

#[test]
fn compact_desktop_windows_present_small_toolbar_tiles_and_keep_every_control_inside() {
    for (viewport, style) in [([960., 600.], Some(layer_ui::TileStyle::Small)), ([1400., 950.], Some(layer_ui::TileStyle::Medium)), ([480., 800.], None), ([600., 800.], None)] {
        let mut session = test_session_with_preset(Platform::Gtk, viewport.map(|v| v as u32), WorkspacePreset::Painter);
        let snap = apply_host_measurements(&mut session, viewport, 1., 1);
        assert!(session.phone_layout().is_none(), "{viewport:?} is a desktop window");
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap, 0);
        host.build_scene(viewport, 1., Some(false), 0);
        let tree = host.latest_layout();
        let resolved = tree.resolved.as_ref().unwrap();
        let presented: Vec<_> = resolved.groups.iter().filter_map(|g| g.tiles.as_ref()).map(|t| t.presentation.tile_style).collect();
        assert!(style.is_none_or(|style| presented.contains(&style)), "{viewport:?}: {presented:?}");
        let tiles: Vec<_> = tree.hits.iter().filter_map(|(rect, hit)| match tree.parts.panel(*hit) {
            Some((_, crate::panels::PanelPart::ToolbarTile { control, .. })) if control.slider().is_none() => Some(*rect),
            _ => None,
        }).collect();
        assert!(!tiles.is_empty());
        for rect in tiles {
            assert!(rect.x >= -0.5 && rect.y >= -0.5 && rect.max_x() <= viewport[0] + 0.5 && rect.max_y() <= viewport[1] + 0.5, "{viewport:?}: {rect:?}");
        }
        let overflow = tree.hits.iter().any(|(_, hit)| matches!(tree.parts.header(*hit), Some(crate::header::HeaderPart::Overflow { .. })));
        assert!(host.target_rect(crate::TargetQuery::MainMenu).is_some() || overflow, "{viewport:?}: the title bar reaches its main menu directly or through its overflow");
    }
}

#[test]
fn presses_inside_open_phone_transients_keep_them_open() {
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart as M;
    fn rect_center(r: ctk_scene::Rect) -> [f32; 2] { [r.x + r.width * 0.5, r.y + r.height * 0.5] }
    fn tile(phone: &Phone, control: layer_ui::ToolbarControl) -> [f32; 2] {
        let index = phone.session.state().workspace.layout.phone.clone().unwrap().iter().position(|t| t.control == control).unwrap();
        center(phone.layout().tools[index])
    }
    let drawer = |phone: &Phone| phone.session.state().customization.drawer.is_some();
    let popover = |phone: &mut Phone| { phone.now += 1_000_000; phone.host.build_scene(phone.viewport, 1., Some(false), phone.now).scene.hit_regions.1.is_some() };
    type Case = (&'static str, fn(&mut Phone) -> Option<[f32; 2]>, fn(&Phone) -> bool);
    let cases: [Case; 4] = [
        ("Capy's menu", |p| { let a = p.tap(center(p.layout().capy)); p.apply(a); menu_rect(p, M::Row([0, 0])).map(rect_center) },
            |p| p.session.state().phone.menu && !p.session.state().phone.menu_navigation.is_root()),
        ("the tool settings drawer", |p| { let a = p.tap(center(p.layout().settings)); p.apply(a); p.host.target_rect(crate::TargetQuery::Drawer).map(rect_center) },
            |p| p.session.state().customization.drawer.is_some()),
        ("a tile's panel drawer", |p| { let a = p.tap(tile(p, layer_ui::ToolbarControl::Panel { panel: layer_ui::Panel::Layers })); p.apply(a); p.host.target_rect(crate::TargetQuery::Drawer).map(rect_center) },
            |p| p.session.state().customization.drawer.is_some()),
        ("a drawer with its pen dynamics popover open", |p| {
            p.host.set_accessibility_active(true);
            let a = p.tap(center(p.layout().settings)); p.apply(a);
            p.now += 1_000_000_000;
            p.host.build_scene(p.viewport, 1., Some(false), p.now);
            let tree = p.host.build_accessibility_tree();
            let opener = tree.nodes.iter().find(|(_, n)| n.label() == Some("Pen dynamics"))?.1.bounds()?;
            let a = p.tap([(opener.x0 + opener.x1) as f32 * 0.5, (opener.y0 + opener.y1) as f32 * 0.5]); p.apply(a);
            Some(center(p.layout().strength))
        }, |p| p.session.state().customization.drawer.is_some()),
    ];
    for (name, open, still_open) in cases {
        let mut phone = Phone::paint(PHONES[0], ctk::WindowInsets::default());
        let at = open(&mut phone).unwrap_or_else(|| panic!("{name} opens"));
        let dynamics = name.contains("pen dynamics");
        if dynamics { assert!(drawer(&phone) && popover(&mut phone), "{name}: the popover opens over its drawer"); }
        let actions = phone.tap(at);
        phone.apply(actions);
        assert!(still_open(&phone), "{name} stays open after the press");
    }
}

#[test]
fn a_tile_opened_layers_drawer_switches_to_layer_properties_through_its_footer() {
    let mut phone = Phone::paint(PHONES[0], ctk::WindowInsets::default());
    phone.host.set_accessibility_active(true);
    let tiles = phone.session.state().workspace.layout.phone.clone().unwrap();
    let layers = tiles.iter().position(|t| t.control == layer_ui::ToolbarControl::Panel { panel: layer_ui::Panel::Layers }).unwrap();
    let actions = phone.tap(center(phone.layout().tools[layers]));
    phone.apply(actions);
    let footer = |phone: &mut Phone| {
        phone.now += 1_000_000_000;
        phone.host.build_scene(phone.viewport, 1., Some(false), phone.now);
        let tree = phone.host.build_accessibility_tree();
        let (_, node) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("layer-properties-disclosure")).expect("the drawer shows the layer properties footer");
        let b = node.bounds().unwrap();
        (node.label().unwrap_or_default().to_owned(), [(b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5], tree)
    };
    let disclosure = phone.snap.document.layer_properties.disclosure.clone();
    let (label, at, _) = footer(&mut phone);
    assert_eq!(label, disclosure.label);
    let actions = phone.tap(at);
    assert_eq!(actions, [UiAction::Customize { action: layer_ui::CustomizationAction::ToggleLayerDrawerProperties }]);
    for action in actions { phone.session.dispatch(action).unwrap(); }
    phone.publish();
    phone.now += 1_000_000;
    let toggled = phone.host.build_scene(phone.viewport, 1., Some(false), phone.now).scene;
    assert!(toggled.full_redraw || toggled.dirty_rects.iter().any(|r| r.contains(at)), "the footer repaints with its page: {:?}", toggled.dirty_rects);
    phone.apply(Vec::new());
    assert_eq!(phone.session.state().customization.drawer.as_ref().and_then(|d| d.layer_properties), Some(true));
    let (label, at, tree) = footer(&mut phone);
    assert_eq!(label, disclosure.return_label, "the open page offers the way back to all layers");
    assert!(tree.nodes.iter().any(|(_, n)| n.label() == Some("Opacity")), "the drawer shows the shared Properties panel");
    let actions = phone.tap(at);
    phone.apply(actions);
    assert_eq!(phone.session.state().customization.drawer.as_ref().and_then(|d| d.layer_properties), Some(false));
}

#[test]
fn inp_r5_a_finger_drives_the_menu_tool_settings_tiles_and_drawers_at_the_note_10_layout() {
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart as M;
    let mut phone = Phone::note10();
    let layout = phone.layout();
    let actions = phone.tap(center(layout.capy));
    assert!(!actions.is_empty(), "a tap on Capy reaches the shared layout");
    phone.apply(actions);
    let view = phone.snap.phone_menu.clone().expect("Capy opens its menu");
    let root = view.pages.iter().find(|page| page.parent.is_none()).unwrap();
    let (position, target) = root.sections.iter().enumerate().flat_map(|(s, section)| section.iter().enumerate().map(move |(i, row)| ([s, i], row)))
        .find_map(|(position, row)| row.target.clone().map(|route| (position, route))).expect("the main page opens a submenu");
    let row = menu_rect(&phone, M::Row(position)).expect("the submenu row is presented");
    let actions = phone.tap([row.x + row.width * 0.5, row.y + row.height * 0.5]);
    assert_eq!(actions, [UiAction::Phone { action: PhoneAction::MenuSelect { route: target.clone() } }], "a tap on a submenu row opens it");
    phone.apply(actions);
    let page = menu_rect(&phone, M::Page).expect("the submenu page is presented");
    let rows = phone.snap.phone_menu.as_ref().unwrap().pages.iter().find(|p| p.id == target).unwrap().sections.iter().flatten().count();
    let sub = phone.snap.phone_menu.as_ref().unwrap().pages.iter().find(|p| p.id == target).unwrap().clone();
    let (spot, _) = sub.sections.iter().enumerate().flat_map(|(s, section)| section.iter().enumerate().map(move |(i, row)| ([s, i], row)))
        .find(|(_, row)| row.action.is_some() && row.target.is_none()).expect("the submenu lists an item");
    let item = menu_rect(&phone, M::Row(spot)).expect("the item is presented");
    let at = [item.x + item.width * 0.5, item.y + item.height * 0.5];
    phone.now += 1_000_000;
    let _ = phone.host.touch_event(1, ContactPhase::Down, at, phone.viewport, phone.now);
    phone.now += 20_000_000;
    let chosen = phone.host.touch_event(1, ContactPhase::Up, at, phone.viewport, phone.now);
    assert!(chosen.ops.iter().any(|op| matches!(op, crate::AppOutputOp::Action(_))), "a tap on a submenu item {spot:?} in a {rows}-row page chooses it");
    let back = menu_rect(&phone, M::Back).expect("a subpage has a Back row");
    let start = [back.x + 8., back.y + back.height * 2.5];
    let mut swiped: Vec<UiAction> = Vec::new();
    phone.now += 1_000_000;
    let out = phone.host.touch_event(2, ContactPhase::Down, start, phone.viewport, phone.now);
    swiped.extend(phone.deliver(out));
    for step in 1..=6 {
        phone.now += 16_000_000;
        let out = phone.host.touch_event(2, ContactPhase::Move, [start[0] + page.width * 0.08 * step as f32, start[1]], phone.viewport, phone.now);
        swiped.extend(phone.deliver(out));
    }
    phone.now += 16_000_000;
    let out = phone.host.touch_event(2, ContactPhase::Up, [start[0] + page.width * 0.48, start[1]], phone.viewport, phone.now);
    swiped.extend(phone.deliver(out));
    assert_eq!(swiped, [UiAction::Phone { action: PhoneAction::MenuBack { route: target } }], "a swipe goes back a page");
    phone.apply(swiped);
    let mut phone = Phone::note10_preset(WorkspacePreset::Illustrator);
    let actions = phone.tap(center(phone.layout().settings));
    phone.apply(actions);
    assert!(phone.session.state().customization.drawer.is_some(), "a tap on the settings tile opens tool settings");
    let mut phone = Phone::note10();
    let tile = center(phone.layout().tools[1]);
    let _ = touch(&mut phone, ContactPhase::Down, tile, 1_000_000);
    let due = phone.host.next_timer_ns().expect("a held tile arms its hold");
    phone.now = due;
    let _ = phone.host.tick_timers(due);
    assert!(phone.host.active_menu_popup().is_some(), "holding a tile opens its menu");
}

#[test]
fn inp_r5_every_phone_bar_part_and_menu_row_answers_a_finger_at_the_note_10_layout() {
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart as M;
    let probe = Box::new(Phone::note10());
    let layout = probe.host.latest_layout();
    let mut parts: Vec<(PhonePart, ctk_scene::Rect)> = layout.hits.iter().filter_map(|(rect, hit)| layout.parts.phone(*hit).map(|part| (part, *rect)))
        .filter(|(part, _)| matches!(part, PhonePart::Tool(_) | PhonePart::Capy | PhonePart::Settings)).collect();
    parts.dedup_by_key(|(part, _)| *part);
    assert!(parts.len() > 4, "the Note 10 bars mount their tiles: {parts:?}");
    let mut failures = Vec::new();
    for (part, rect) in parts {
        let mut phone = Box::new(Phone::note10());
        let at = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        let actions = phone.tap(at);
        if actions.is_empty() && phone.host.active_menu_popup().is_none() { failures.push(format!("tap {part:?} at {at:?} did nothing")); }
        if let PhonePart::Tool(_) | PhonePart::Capy = part {
            let mut phone = Box::new(Phone::note10());
            let mut held = touch(&mut phone, ContactPhase::Down, at, 1_000_000);
            let Some(due) = phone.host.next_timer_ns() else { failures.push(format!("hold {part:?} armed nothing")); continue };
            phone.now = due;
            let fired = phone.host.tick_timers(due);
            held.extend(phone.deliver(fired));
            if held.is_empty() && phone.host.active_menu_popup().is_none() { failures.push(format!("hold {part:?} at {at:?} did nothing")); }
        }
    }
    let mut phone = Box::new(Phone::note10());
    let actions = phone.tap(center(phone.layout().capy));
    phone.apply(actions);
    let view = phone.snap.phone_menu.clone().expect("Capy opens its menu");
    let root = view.pages.iter().find(|page| page.parent.is_none()).unwrap();
    for (position, row) in root.sections.iter().enumerate().flat_map(|(s, section)| section.iter().enumerate().map(move |(i, row)| ([s, i], row))) {
        let Some(route) = row.target.clone() else { continue };
        let mut fresh = Box::new(Phone::note10());
        let opened = fresh.tap(center(fresh.layout().capy));
        fresh.apply(opened);
        let Some(rect) = menu_rect(&fresh, M::Row(position)) else { failures.push(format!("menu row {position:?} is not presented")); continue };
        let chosen = fresh.tap([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]);
        if chosen != [UiAction::Phone { action: PhoneAction::MenuSelect { route } }] { failures.push(format!("menu row {position:?} answered {chosen:?}")); }
    }
    assert!(failures.is_empty(), "{} phone regions failed a finger:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn spr7_a_short_slow_menu_swipe_back_springs_the_page_home_instead_of_snapping() {
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart as M;
    let mut phone = Phone::note10();
    let actions = phone.tap(center(phone.layout().capy));
    phone.apply(actions);
    let root = phone.snap.phone_menu.clone().unwrap().pages.iter().find(|page| page.parent.is_none()).unwrap().clone();
    let (position, target_label) = root.sections.iter().enumerate().flat_map(|(s, section)| section.iter().enumerate().map(move |(i, row)| ([s, i], row)))
        .find_map(|(position, row)| row.target.as_ref().map(|_| (position, row.label.clone()))).unwrap();
    let parent_label = root.sections.iter().flatten().map(|row| row.label.clone()).find(|label| *label != target_label).unwrap();
    let row = menu_rect(&phone, M::Row(position)).unwrap();
    let actions = phone.tap([row.x + row.width * 0.5, row.y + row.height * 0.5]);
    phone.apply(actions);
    let page = menu_rect(&phone, M::Page).unwrap();
    let back = menu_rect(&phone, M::Back).unwrap();
    let start = [back.x + 8., back.y + back.height * 2.5];
    let frame = |phone: &mut Phone| {
        let built = phone.host.build_scene(phone.viewport, phone.scale, Some(false), phone.now);
        built.scene.display_list.commands.iter().any(|cmd| matches!(cmd, ctk_scene::DrawCmd::TextRun(run) if *run.text == *parent_label))
    };
    let mut swiped = touch(&mut phone, ContactPhase::Down, start, 1_000_000);
    for step in 1..=6 {
        swiped.extend(touch(&mut phone, ContactPhase::Move, [start[0] + page.width * 0.035 * step as f32, start[1]], 120_000_000));
    }
    assert!(frame(&mut phone), "the held swipe reveals the parent page");
    swiped.extend(touch(&mut phone, ContactPhase::Up, [start[0] + page.width * 0.21, start[1]], 120_000_000));
    assert!(swiped.is_empty(), "a short slow swipe does not go back: {swiped:?}");
    phone.now += 8_000_000;
    assert!(frame(&mut phone) && phone.host.has_active_transitions(), "the page springs home from where the finger left it");
    phone.now += 600_000_000;
    assert!(!frame(&mut phone) && !phone.host.has_active_transitions(), "and settles there");
}

#[test]
fn inp_r6_a_short_back_flick_whose_moves_arrive_in_one_ui_tick_goes_back_by_its_device_speed() {
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart as M;
    let mut phone = Phone::note10();
    let actions = phone.tap(center(phone.layout().capy));
    phone.apply(actions);
    let root = phone.snap.phone_menu.clone().unwrap().pages.iter().find(|page| page.parent.is_none()).unwrap().clone();
    let (position, target) = root.sections.iter().enumerate().flat_map(|(s, section)| section.iter().enumerate().map(move |(i, row)| ([s, i], row)))
        .find_map(|(position, row)| row.target.clone().map(|route| (position, route))).unwrap();
    let row = menu_rect(&phone, M::Row(position)).unwrap();
    let actions = phone.tap([row.x + row.width * 0.5, row.y + row.height * 0.5]);
    phone.apply(actions);
    let page = menu_rect(&phone, M::Page).unwrap();
    let back = menu_rect(&phone, M::Back).unwrap();
    let start = [back.x + 8., back.y + back.height * 2.5];
    let (device, viewport) = (phone.now, phone.viewport);
    let finger = |phase, x: f32, device_ns: u64, ui_ns: u64| ctk::PointerEvent::from_source(ctk::PointerSource::Touch { id: 3 }, phase, [x, start[1]], viewport, ui_ns)
        .with_device_ns(device_ns);
    let mut swiped = Vec::new();
    let tick = phone.now + 60_000_000;
    let out = phone.host.dispatch_pointer(finger(ctk::PointerPhase::Down, start[0], device, tick));
    swiped.extend(phone.deliver(out));
    for step in 1..=5u64 {
        let out = phone.host.dispatch_pointer(finger(ctk::PointerPhase::Move, start[0] + page.width * 0.04 * step as f32, device + step * 8_000_000, tick));
        swiped.extend(phone.deliver(out));
    }
    let out = phone.host.dispatch_pointer(finger(ctk::PointerPhase::Up, start[0] + page.width * 0.2, device + 48_000_000, tick + 1_000_000));
    swiped.extend(phone.deliver(out));
    assert_eq!(swiped, [UiAction::Phone { action: PhoneAction::MenuBack { route: target } }], "a fifth-of-a-page flick at five pages a second goes back");
}

#[test]
fn inp_r6_the_phone_colour_drawer_sizes_its_wheel_by_the_shared_colour_fit() {
    let cases = [
        (Platform::Android, 2.625, [1080. / 2.625, 2280. / 2.625], 351.05),
        (Platform::Android, 2., [360., 800.], 300.),
        (Platform::Ios, 3., [390., 844.], 330.),
    ];
    for (platform, scale, viewport, ring) in cases {
        let mut phone = Phone::on(platform, scale, viewport, ctk::WindowInsets::default());
        let layout = phone.layout();
        let tiles = phone.session.state().workspace.layout.phone.clone().unwrap();
        let index = tiles.iter().position(|t| matches!(t.control, layer_ui::ToolbarControl::Color | layer_ui::ToolbarControl::Panel { panel: layer_ui::Panel::Color }))
            .expect("the phone toolbar has a colour tile");
        let actions = phone.tap(center(layout.tools[index]));
        phone.apply(actions);
        phone.now += 1_000_000_000;
        phone.host.build_scene(viewport, scale, Some(false), phone.now);
        let tree = phone.host.latest_layout();
        let stage = tree.hits.iter().find_map(|(rect, hit)| match tree.parts.panel(*hit) {
            Some((layer_ui::Panel::Color, crate::panels::PanelPart::ColorWheelStage { wheel, .. })) => Some((*rect, wheel)),
            _ => None,
        });
        let (rect, wheel) = stage.unwrap_or_else(|| panic!("{viewport:?}: the colour drawer presents its wheel"));
        assert!((wheel.width - ring).abs() < 1.5, "{viewport:?} at {scale}x: ring {} dp in a {} dp stage, the shared fit gives {ring} dp", wheel.width, rect.width);
    }
}

#[test]
fn inp_r6_phone_pages_without_a_primary_end_with_a_filled_done_and_no_start_close() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{CommandId, DialogHeaderAction as H, DocumentRequest, HostRequestKind};
    use layer_ui_kit::components::form::FormTarget as T;
    let header = |phone: &mut Phone| {
        phone.now += 1_000_000_000;
        phone.host.build_scene(phone.viewport, phone.scale, Some(false), phone.now);
        let tree = phone.host.build_accessibility_tree();
        let find = |node| tree.nodes.iter().find(|(id, _)| *id == node).map(|(_, n)| (n.label().unwrap_or_default().to_owned(), n.bounds().unwrap().x0 as f32));
        (find(crate::tests::dialog_node(D::Header(H::Close), T::Activate)), find(crate::tests::dialog_node(D::PropertiesAppearance, T::Activate)))
    };
    let done = phone_done_label();
    let mut phone = Phone::note10();
    phone.host.set_accessibility_active(true);
    phone.apply([UiAction::Invoke { command: CommandId::Settings }]);
    let (close, _) = header(&mut phone);
    let (label, x) = close.expect("Preferences has a header Done");
    assert_eq!(label, done, "Preferences ends with Done, not a close icon");
    assert!(x > phone.viewport[0] * 0.5, "Done sits at the end: {x}");
    let mut phone = Phone::note10();
    phone.host.set_accessibility_active(true);
    phone.apply([UiAction::Invoke { command: CommandId::DocumentProperties }]);
    let id = phone.session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Properties })).unwrap().id;
    let info = layer_ui::DocumentInfo::capture(&phone.session.document_snapshot().unwrap()).inspect().unwrap();
    phone.session.show_document_properties(id, info).unwrap();
    phone.apply(Vec::new());
    let (close, proof) = header(&mut phone);
    let (label, x) = close.expect("Document Properties has a header Done");
    assert_eq!(label, done);
    assert!(x > phone.viewport[0] * 0.5, "Document Properties puts Done at the end, not the start: {x}");
    assert!(proof.is_some(), "Proof stays reachable in the page body");
}

fn phone_done_label() -> String { layer_ui::Localizer::shared(layer_ui::UiLanguage::English).text(layer_ui::MessageId::COMMON_DONE).to_string() }

#[test]
fn inp_r6_an_open_phone_page_is_modal_to_accessibility() {
    use layer_ui::CommandId;
    let mut phone = Phone::note10();
    phone.host.set_accessibility_active(true);
    let labels = |phone: &mut Phone| {
        phone.now += 1_000_000_000;
        phone.host.build_scene(phone.viewport, phone.scale, Some(false), phone.now);
        phone.host.build_accessibility_tree().nodes.iter().filter_map(|(_, node)| node.label().map(str::to_owned)).collect::<Vec<_>>()
    };
    let main_menu = phone.session.localization().text(layer_ui::MessageId::MENU_MAIN_MENU).to_string();
    let behind = |labels: &[String]| labels.contains(&main_menu);
    let rest = labels(&mut phone);
    assert!(behind(&rest), "Capy is exposed at rest: {rest:?}");
    phone.apply([UiAction::Invoke { command: CommandId::Settings }]);
    let open = labels(&mut phone);
    assert!(!behind(&open), "the bars behind an open Preferences page are hidden: {open:?}");
    assert!(open.iter().any(|label| *label == phone_done_label()), "the page itself stays exposed: {open:?}");
}

#[test]
fn dlg_swipe_a_finger_swipe_on_a_phone_preferences_page_goes_back_over_the_remembered_list_and_a_short_one_springs_home() {
    use layer_ui::{CommandId, PreferenceAction, SettingsPage};
    let texts = |phone: &mut Phone| -> std::collections::HashSet<String> {
        let built = phone.host.build_scene(phone.viewport, phone.scale, Some(false), phone.now);
        built.scene.display_list.commands.iter().filter_map(|cmd| match cmd { ctk_scene::DrawCmd::TextRun(run) => Some(run.text.to_string()), _ => None }).collect()
    };
    let mut phone = Phone::note10();
    phone.apply([UiAction::Invoke { command: CommandId::Settings }]);
    phone.now += 1_000_000_000;
    let list = texts(&mut phone);
    phone.apply([UiAction::Preferences { action: PreferenceAction::Page { page: SettingsPage::Touch } }]);
    phone.now += 1_000_000_000;
    let page = texts(&mut phone);
    let listed = list.difference(&page).next().expect("the page list shows a label the page does not").clone();
    let subpage = page.difference(&list).next().expect("the page shows a label the list does not").clone();
    let body = {
        let layout = phone.host.latest_layout();
        layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part| matches!(part, crate::overlays::OverlayPart::DialogBody(_)).then_some(*rect)).flatten()).unwrap()
    };
    let start = [body.x + 24., body.y + body.height * 0.5];
    let swipe = |phone: &mut Phone, to: f32, step_ns: u64| {
        let mut actions = touch(phone, ContactPhase::Down, start, 1_000_000);
        for step in 1..=6 { actions.extend(touch(phone, ContactPhase::Move, [start[0] + body.width * to * step as f32 / 6., start[1]], step_ns)); }
        let held = texts(phone);
        actions.extend(touch(phone, ContactPhase::Up, [start[0] + body.width * to, start[1]], step_ns));
        (actions, held)
    };
    let mouse = phone.host.pointer_event(ContactPhase::Down, layer_ui::PointerButton::Primary, start, phone.viewport, phone.now + 1);
    let mut moved = phone.deliver(mouse);
    for step in 1..=6 {
        let out = phone.host.pointer_event(ContactPhase::Move, layer_ui::PointerButton::Primary, [start[0] + body.width * 0.12 * step as f32, start[1]], phone.viewport, phone.now + 1 + step * 16_000_000);
        moved.extend(phone.deliver(out));
    }
    let out = phone.host.pointer_event(ContactPhase::Up, layer_ui::PointerButton::Primary, [start[0] + body.width * 0.72, start[1]], phone.viewport, phone.now + 200_000_000);
    moved.extend(phone.deliver(out));
    assert!(moved.is_empty(), "a mouse drag does not swipe back: {moved:?}");
    phone.now += 1_000_000_000;
    let (actions, held) = swipe(&mut phone, 0.21, 120_000_000);
    assert!(held.contains(&listed) && held.contains(&subpage), "the held page slides over the remembered page list");
    assert!(actions.is_empty(), "a short slow swipe stays on the page: {actions:?}");
    phone.now += 8_000_000;
    assert!(texts(&mut phone).contains(&listed) && phone.host.has_active_transitions(), "the page springs home from the finger");
    phone.now += 600_000_000;
    assert!(!texts(&mut phone).contains(&listed) && !phone.host.has_active_transitions(), "and settles there");
    let (actions, _) = swipe(&mut phone, 0.7, 16_000_000);
    assert_eq!(actions, vec![UiAction::Preferences { action: PreferenceAction::PageList }], "a long swipe goes back");
    phone.apply(actions);
    phone.now += 8_000_000;
    let leaving = texts(&mut phone);
    assert!(leaving.contains(&subpage) && leaving.contains(&listed) && phone.host.has_active_transitions(), "the page slides on off the live list");
    phone.now += 600_000_000;
    let settled = texts(&mut phone);
    assert!(!settled.contains(&subpage) && settled.contains(&listed) && !phone.host.has_active_transitions(), "and leaves the list at rest");
}

#[test]
fn opening_a_phone_menu_page_repaints_the_menu_not_only_capys_bridge() {
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart as M;
    let mut phone = Phone::note10();
    let actions = phone.tap(center(phone.layout().capy));
    phone.apply(actions);
    phone.now += 1_000_000_000;
    phone.host.build_scene(phone.viewport, phone.scale, Some(false), phone.now);
    let view = phone.snap.phone_menu.clone().expect("phone menu is open");
    let root = view.pages.iter().find(|page| page.parent.is_none()).unwrap();
    let submenu = root.sections.iter().enumerate()
        .flat_map(|(s, section)| section.iter().enumerate().map(move |(i, row)| ([s, i], row)))
        .find_map(|(pos, row)| row.target.is_some().then_some(pos))
        .expect("main page lists a submenu");
    let (page, row) = (menu_rect(&phone, M::Page).unwrap(), menu_rect(&phone, M::Row(submenu)).unwrap());
    let actions = phone.tap([row.x + row.width * 0.5, row.y + row.height * 0.5]);
    assert!(matches!(actions.as_slice(), [UiAction::Phone { action: PhoneAction::MenuSelect { .. } }]), "{actions:?}");
    for action in actions { phone.session.dispatch(action).unwrap(); }
    phone.publish();
    phone.now += 16_000_000;
    let built = phone.host.build_scene(phone.viewport, phone.scale, Some(false), phone.now);
    let covered = built.scene.full_redraw || built.scene.dirty_rects.iter().any(|r| r.x <= page.x && r.y <= page.y && r.max_x() >= page.max_x() && r.max_y() >= page.max_y());
    assert!(covered, "the new page's pixels are repainted: {:?}", built.scene.dirty_rects);
}

#[test]
fn the_phone_preferences_page_list_shows_no_selected_page_as_gtks_sidebar_page_mode() {
    use layer_ui::CommandId;
    let mut phone = Phone::note10();
    phone.host.set_accessibility_active(true);
    phone.apply([UiAction::Invoke { command: CommandId::Settings }]);
    phone.now += 1_000_000_000;
    phone.host.build_scene(phone.viewport, phone.scale, Some(false), phone.now);
    let tree = phone.host.build_accessibility_tree();
    let pages: Vec<_> = tree.nodes.iter().filter(|(_, node)| node.role() == accesskit::Role::Tab).map(|(_, node)| (node.label().unwrap_or_default().to_owned(), node.is_selected())).collect();
    assert!(pages.len() >= 5 && pages.iter().all(|(_, selected)| *selected != Some(true)), "preferences.rs:521 sets SidebarMode::Page in one pane: {pages:?}");
}

#[test]
fn phone_menu_pages_slide_beside_each_other_on_the_stack_curve_except_after_a_swipe_that_already_carried_the_page() {
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart as M;
    use crate::property_nodes::PropertyTarget;
    const MS: u64 = 1_000_000;
    let mut phone = Phone::note10();
    let opened = phone.tap(center(phone.layout().capy));
    phone.apply(opened);
    let view = phone.snap.phone_menu.clone().expect("Capy opens its menu");
    let target = view.pages.iter().find(|page| page.parent.is_none()).unwrap().sections.iter().flatten()
        .find_map(|row| row.target.clone()).expect("the main page opens a submenu");
    let layer = PropertyTarget::PageLayer(ctk::hash_key((ctk::hash_key("phone-menu-pages"), "layer")));
    let slide = ctk::StackTransition::Slide { vertical: false }.progress(&layer_ui_kit::CAPY_METRICS.motion);
    assert_eq!((slide.duration.as_millis(), slide.curve), (200, layer_ui_kit::CAPY_METRICS.motion.ease_out));
    let offset = |phone: &mut Phone, at: u64| {
        let built = phone.host.build_scene(phone.viewport, phone.scale, Some(false), at);
        built.scene.transforms.world_offset(phone.host.surface_transform(layer.clone()))[0]
    };
    let navigate = |phone: &mut Phone, action: PhoneAction| {
        phone.session.dispatch(UiAction::Phone { action }).unwrap();
        phone.publish();
        phone.now + MS
    };
    let sampled = |phone: &mut Phone, start: u64, sign: f32| {
        let extent = sign * offset(phone, start).abs();
        assert!(extent.abs() > 100.0, "the new page starts a full page away: {extent}");
        for ms in [20, 60, 100, 140, 180] {
            let expected = extent * (1.0 - slide.progress(ms * MS).unwrap());
            let actual = offset(phone, start + ms * MS);
            assert!((actual - expected).abs() < extent.abs() * 0.03, "the page is {actual} at {ms} ms, not {expected}");
        }
        assert!(offset(phone, start + 300 * MS).abs() < 0.5, "and rests after 200 ms");
    };
    let start = navigate(&mut phone, PhoneAction::MenuSelect { route: target.clone() });
    assert!(offset(&mut phone, start) > 0.0, "a deeper page enters from the end");
    sampled(&mut phone, start, 1.0);
    let start = navigate(&mut phone, PhoneAction::MenuBack { route: target.clone() });
    assert!(offset(&mut phone, start) < 0.0, "going back enters from the start");
    sampled(&mut phone, start, -1.0);
    let start = navigate(&mut phone, PhoneAction::MenuSelect { route: target.clone() });
    phone.now = start + 300 * MS;
    phone.settle();
    let back = menu_rect(&phone, M::Back).expect("a subpage has a Back row");
    let page = menu_rect(&phone, M::Page).expect("the submenu page is presented");
    let first = [back.x + 8., back.y + back.height * 2.5];
    let mut swiped: Vec<UiAction> = Vec::new();
    phone.now += MS;
    let out = phone.host.touch_event(2, ContactPhase::Down, first, phone.viewport, phone.now);
    swiped.extend(phone.deliver(out));
    for step in 1..=6 {
        phone.now += 16 * MS;
        let out = phone.host.touch_event(2, ContactPhase::Move, [first[0] + page.width * 0.08 * step as f32, first[1]], phone.viewport, phone.now);
        swiped.extend(phone.deliver(out));
    }
    phone.now += 16 * MS;
    let out = phone.host.touch_event(2, ContactPhase::Up, [first[0] + page.width * 0.48, first[1]], phone.viewport, phone.now);
    swiped.extend(phone.deliver(out));
    assert_eq!(swiped, [UiAction::Phone { action: PhoneAction::MenuBack { route: target } }], "a swipe goes back a page");
    for action in swiped { phone.session.dispatch(action).unwrap(); }
    phone.publish();
    let start = phone.now + MS;
    assert!([0, 20, 60, 140].into_iter().all(|ms| offset(&mut phone, start + ms * MS).abs() < 0.5), "the parent page does not slide again after the finger carried it");
}

#[test]
fn typed_brush_size_above_slider_max_works_on_phone_drawer_and_brush_settings() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui_kit::components::form::FormTarget as T;
    let mut phone = Phone::paint(PHONES[0], ctk::WindowInsets::default());
    phone.host.set_accessibility_active(true);
    let layout = phone.layout();
    let open = phone.tap(center(layout.settings));
    phone.apply(open);
    phone.now += 500_000_000;
    phone.publish();
    phone.settle();
    phone.host.build_scene(phone.viewport, phone.scale, Some(false), phone.now);

    let readout = phone.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        phone.host.latest_layout().parts.with_panel(*hit, |p, part| match part {
            crate::panels::PanelPart::NumericReadout { id: crate::SliderId::ToolSetting("size"), .. }
                if p == layer_ui::Panel::ToolSettings => Some(*r),
            _ => None,
        }).flatten()
    }).expect("phone tool settings drawer exposes brush size readout");
    let _ = phone.tap([readout.x + readout.width * 0.5, readout.y + readout.height * 0.5]);
    assert!(phone.host.ime_state().enabled);
    for ch in "8200".chars() {
        let mut buf = [0u8; 4];
        let s_ch = ch.encode_utf8(&mut buf);
        phone.now += 1_000_000;
        let ev = ctk::KeyPress { keysym: ch as u32, utf8: s_ch.to_owned(), modifiers: Default::default() };
        assert!(phone.host.key_event(&ev, phone.now).consumed);
    }
    phone.now += 1_000_000;
    let commit = phone.host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: Default::default() }, phone.now);
    let actions: Vec<_> = commit.into_ui_actions().collect();
    phone.apply(actions);
    assert_eq!(phone.session.state().brush.diameter, 8200.0);

    phone.session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::EditBrush }).unwrap();
    phone.now += 500_000_000;
    phone.publish();
    phone.settle();
    phone.host.build_scene(phone.viewport, phone.scale, Some(false), phone.now);
    let bs_readout = crate::tests::dialog_node(DialogItem::Brush(B::Setting("size")), T::Readout);
    let tree = phone.host.build_accessibility_tree();
    let b = tree.nodes.iter().find(|(n, _)| *n == bs_readout).and_then(|(_, n)| n.bounds()).expect("phone brush settings size readout");
    let _ = phone.tap([((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32]);
    assert!(phone.host.ime_state().enabled);
    for ch in "9500".chars() {
        let mut buf = [0u8; 4];
        let s_ch = ch.encode_utf8(&mut buf);
        phone.now += 1_000_000;
        let ev = ctk::KeyPress { keysym: ch as u32, utf8: s_ch.to_owned(), modifiers: Default::default() };
        assert!(phone.host.key_event(&ev, phone.now).consumed);
    }
    phone.now += 1_000_000;
    let commit = phone.host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: Default::default() }, phone.now);
    let actions: Vec<_> = commit.into_ui_actions().collect();
    phone.apply(actions);
    assert_eq!(phone.session.state().brush.diameter, 9500.0);
    phone.session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Close }).unwrap();
    phone.now += 500_000_000;
    phone.publish();

    let size = phone.layout().size;
    let start = [size.x + size.width * 0.5, size.y + size.height * 0.5];
    let end = [size.x + size.width + 200.0, start[1]];
    let down = touch(&mut phone, ContactPhase::Down, start, 1_000_000);
    let moved = touch(&mut phone, ContactPhase::Move, end, 16_000_000);
    let up = touch(&mut phone, ContactPhase::Up, end, 16_000_000);
    phone.apply(down.into_iter().chain(moved).chain(up));
    assert_eq!(phone.session.state().brush.diameter, 2048.0);
}

#[test]
fn edit_last_stroke_phone_hides_preview_strip_and_slider_emits_contact_phases() {
    let mut phone = Phone::new(PHONES[0], iphone_portrait());
    phone.session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    phone.publish();
    phone.settle();

    phone.session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::EditBrush }).unwrap();
    phone.now += 500_000_000;
    phone.publish();
    phone.settle();
    let theme = layer_ui_kit::CapyTheme::from_palette(
        &phone.snap.settings.palette_for(layer_ui::Theme::Light),
        false,
    );
    assert!(
        crate::brush_settings::pad_size(Some(&phone.snap), phone.scale, &theme).is_some(),
        "phone Brush Settings shows preview strip while Edit last stroke is OFF"
    );

    phone.session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::EditLastStroke }).unwrap();
    phone.now += 500_000_000;
    phone.publish();
    assert!(
        crate::brush_settings::pad_size(Some(&phone.snap), phone.scale, &theme).is_none(),
        "phone Brush Settings hides preview strip while Edit last stroke is ON"
    );

    phone.session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Close }).unwrap();
    phone.now += 500_000_000;
    phone.publish();
    phone.settle();

    let size = phone.layout().size;
    let start = [size.x + size.width * 0.5, size.y + size.height * 0.5];
    let end = [start[0] + 60.0, start[1]];
    let mut phases = Vec::new();
    let up_actions: Vec<_> = touch(&mut phone, ContactPhase::Down, start, 1_000_000)
        .into_iter()
        .chain(touch(&mut phone, ContactPhase::Move, end, 16_000_000))
        .chain(touch(&mut phone, ContactPhase::Up, end, 16_000_000))
        .collect();
    for a in &up_actions {
        if let UiAction::ToolbarEdit { action, .. } = a
            && let UiAction::ToolSettingContact { id, phase, gesture_id, .. } = action.as_ref()
            && id == "size"
        {
            phases.push((*phase, *gesture_id));
        }
    }
    assert!(phases.iter().any(|(p, _)| *p == ContactPhase::Down), "{phases:?}");
    assert!(phases.iter().any(|(p, _)| *p == ContactPhase::Move), "{phases:?}");
    assert!(phases.iter().any(|(p, _)| *p == ContactPhase::Up), "{phases:?}");
    let gid = phases[0].1;
    assert_ne!(gid, 0);
    assert!(phases.iter().all(|(_, g)| *g == gid));
    let before_up_diameter = phone.session.state().brush.diameter;
    phone.apply(up_actions);
    assert_ne!(phone.session.state().brush.diameter, before_up_diameter);

    phone.session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::EditLastStroke }).unwrap();
    phone.now += 500_000_000;
    phone.publish();
    phone.settle();
    let origin_diameter = phone.session.state().brush.diameter;
    let checkpoint_before_cancel = phone.session.engine().checkpoint();
    let cancel_actions: Vec<_> = touch(&mut phone, ContactPhase::Down, start, 1_000_000)
        .into_iter()
        .chain(touch(&mut phone, ContactPhase::Move, end, 16_000_000))
        .chain(touch(&mut phone, ContactPhase::Cancel, end, 16_000_000))
        .collect();
    assert!(cancel_actions.iter().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::ToolSettingContact { id, phase: ContactPhase::Cancel, .. } if id == "size"))), "{cancel_actions:?}");
    phone.apply(cancel_actions);
    assert_eq!(phone.session.state().brush.diameter, origin_diameter);
    assert!(!phone.session.engine().live_edit_settle_pending());
    assert_eq!(phone.session.engine().checkpoint(), checkpoint_before_cancel);
}

#[test]
fn edit_last_stroke_short_phone_sheets_collapse_pad_and_keep_switch_clickable() {
    for viewport in [[390.0, 360.0], [390.0, 185.0]] {
        let mut phone = Phone::new(viewport, ctk::WindowInsets::default());
        phone.session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        phone.session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::EditBrush }).unwrap();
        phone.now += 500_000_000;
        phone.publish();
        phone.settle();

        let view = phone.snap.brush_settings.as_ref().expect("phone brush settings open");
        assert!(view.bounds.height <= 165.0, "expected short sheet for {viewport:?}, got {}", view.bounds.height);
        let theme = layer_ui_kit::CapyTheme::from_palette(
            &phone.snap.settings.palette_for(layer_ui::Theme::Light),
            false,
        );
        assert!(
            crate::brush_settings::pad_size(Some(&phone.snap), phone.scale, &theme).is_none(),
            "short phone sheet ({viewport:?}, h={}) must collapse preview pad before folding switch",
            view.bounds.height
        );

        let switch_rect = phone
            .host
            .latest_layout()
            .hits
            .iter()
            .find_map(|(rect, hit)| {
                phone
                    .host
                    .latest_layout()
                    .parts
                    .with_overlay(*hit, |part| {
                        matches!(
                            part,
                            crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart {
                                item: crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::EditLastStroke),
                                target: layer_ui_kit::components::form::FormTarget::Activate,
                            })
                        )
                    })
                    .unwrap_or(false)
                    .then_some(*rect)
            })
            .unwrap_or_else(|| panic!("Edit last stroke switch must mount on short sheet {viewport:?} (h={})", view.bounds.height));
        assert!(switch_rect.width > 0.0 && switch_rect.height > 0.0);
        let center = [switch_rect.x + switch_rect.width * 0.5, switch_rect.y + switch_rect.height * 0.5];
        let actions = phone.tap(center);
        assert!(
            actions.iter().any(|a| matches!(a, UiAction::Invoke { command: layer_ui::CommandId::EditLastStroke })),
            "tapping switch on short phone sheet {viewport:?} must invoke EditLastStroke: {actions:?}"
        );
        phone.apply(actions);
        assert!(phone.session.command(layer_ui::CommandId::EditLastStroke).selected);
    }
}

#[test]
fn open_phone_menu_covers_settings_bars_in_portrait_and_landscape() {
    use crate::hit::ComponentKey;
    use layer_ui::{CommandId, EffectAction, LayerAction, LayerCanvasTool, RegionSource, ToolOption};
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart as M;

    enum BarCase { Lasso, Fill, GaussianBlur }
    let cases = [
        ("lasso", BarCase::Lasso),
        ("fill", BarCase::Fill),
        ("gaussian_blur", BarCase::GaussianBlur),
    ];

    for viewport in [[390., 844.], [844., 390.]] {
        for (name, case) in &cases {
            let mut phone = Phone::new(viewport, ctk::WindowInsets::default());
            match case {
                BarCase::Lasso => phone.apply([UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Select } }]),
                BarCase::Fill => phone.apply([UiAction::Layer {
                    action: LayerAction::Tool { tool: LayerCanvasTool::Region { fill: true, source: RegionSource::Auto } },
                }]),
                BarCase::GaussianBlur => {
                    phone.apply([UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }]);
                    let layer = phone.snap.settings_bar.as_ref().as_ref().expect("filter bar")
                        .items.iter().find_map(|item| match &item.option {
                            ToolOption::Property { layer, .. } => Some(*layer),
                            _ => None,
                        }).expect("filter trial layer");
                    phone.apply([UiAction::Effect {
                        action: EffectAction::Set { layer, key: "sigma".into(), value: layer_core::EffectValue::Number(12.) },
                    }]);
                }
            }
            let bar_bounds = phone.snap.bar_presentation(layer_ui::CanvasBarSlot::Settings)
                .and_then(|p| p.layout)
                .map(|l| l.bounds)
                .unwrap_or_else(|| panic!("{viewport:?} {name}: expected presented settings bar"));
            let bar_rect = ctk_scene::Rect::new(bar_bounds.x, bar_bounds.y, bar_bounds.width, bar_bounds.height);

            let open = phone.tap(center(phone.layout().capy));
            phone.apply(open);
            assert!(phone.session.state().phone.menu, "{viewport:?} {name}: Capy opens menu");

            let menu = menu_rect(&phone, M::Page).expect("phone menu page rect");
            let scene = phone.host.build_scene(viewport, 1., Some(false), phone.now).scene;
            let glass_idx = |target: ctk_scene::Rect| {
                scene.display_list.commands.iter().enumerate().filter_map(|(i, cmd)| match cmd {
                    ctk_scene::DrawCmd::GlassPanel { rect, .. }
                        if (rect.x - target.x).abs() < 1.5
                            && (rect.y - target.y).abs() < 1.5
                            && (rect.width - target.width).abs() < 1.5
                            && (rect.height - target.height).abs() < 1.5 => Some(i),
                    _ => None,
                }).next_back()
            };
            let bar_draw = glass_idx(bar_rect).unwrap_or_else(|| panic!("{viewport:?} {name}: settings bar glass missing"));
            let menu_draw = glass_idx(menu).unwrap_or_else(|| panic!("{viewport:?} {name}: phone menu glass missing"));
            assert!(menu_draw > bar_draw, "{viewport:?} {name}: phone menu ({menu_draw}) must draw after settings bar ({bar_draw})");

            let view = phone.snap.phone_menu.clone().expect("phone menu view");
            for (index, item) in view.strip.iter().enumerate() {
                let rect = menu_rect(&phone, M::Strip(index))
                    .unwrap_or_else(|| panic!("{viewport:?} {name}: strip {index} rect missing"));
                let pt = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                let (_, owner, _, _) = phone.host.latest_layout().hits.hit_test_owned(pt)
                    .unwrap_or_else(|| panic!("{viewport:?} {name}: no hit at strip {index} {pt:?}"));
                assert_eq!(owner, ComponentKey::PhoneMenu, "{viewport:?} {name}: strip {index} ({}) hit {owner:?}", item.label);
                let actions = phone.tap(pt);
                let expected: Vec<_> = item.action.clone().into_iter().collect();
                assert_eq!(actions, expected, "{viewport:?} {name}: strip {index} ({}) tap", item.label);
            }

            let root = view.pages.iter().find(|page| page.parent.is_none()).expect("root menu page");
            for (s, section) in root.sections.iter().enumerate() {
                for (i, row) in section.iter().enumerate() {
                    if row.label.is_empty() || row.is_heading || !row.enabled { continue; }
                    let Some(rect) = menu_rect(&phone, M::Row([s, i])) else { continue; };
                    let pt = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                    if pt[1] <= menu.y + 1. || pt[1] >= menu.max_y() - 1. { continue; }
                    let (_, owner, _, _) = phone.host.latest_layout().hits.hit_test_owned(pt)
                        .unwrap_or_else(|| panic!("{viewport:?} {name}: no hit at row [{s},{i}] {pt:?}"));
                    assert_eq!(owner, ComponentKey::PhoneMenu, "{viewport:?} {name}: row [{s},{i}] ({}) hit {owner:?}", row.label);
                    let expected = row.target.clone()
                        .map(|route| UiAction::Phone { action: PhoneAction::MenuSelect { route } })
                        .or_else(|| row.action.clone());
                    let actions = phone.tap(pt);
                    assert_eq!(actions, expected.into_iter().collect::<Vec<_>>(), "{viewport:?} {name}: row [{s},{i}] ({}) tap", row.label);
                }
            }

            if bar_rect.max_x() > menu.max_x() + 6. {
                let outside_bar = [menu.max_x() + (bar_rect.max_x() - menu.max_x()) * 0.5, bar_rect.y + bar_rect.height * 0.5];
                let (_, owner, _, _) = phone.host.latest_layout().hits.hit_test_owned(outside_bar).expect("outside bar hit");
                assert_eq!(owner, ComponentKey::PhoneMenu, "{viewport:?} {name}: exposed bar outside menu must hit PhoneMenu backdrop");
                let actions = phone.tap(outside_bar);
                assert!(actions.is_empty(), "{viewport:?} {name}: tapping exposed bar outside menu only closes menu: {actions:?}");
                phone.publish();
                assert!(!phone.session.state().phone.menu, "{viewport:?} {name}: tapping outside menu closes it");
                let reopen = phone.tap(center(phone.layout().capy));
                phone.apply(reopen);
            }

            let gallery = menu_rect(&phone, M::Strip(0)).expect("Gallery strip button");
            let actions = phone.tap([gallery.x + gallery.width * 0.5, gallery.y + gallery.height * 0.5]);
            assert_eq!(actions, [UiAction::Invoke { command: CommandId::Gallery }], "{viewport:?} {name}: Gallery action");
            phone.apply(actions);
            assert!(!phone.session.state().phone.menu, "{viewport:?} {name}: Gallery closes menu");
            assert!(phone.session.state().requests.iter().any(|r| matches!(
                r.kind, layer_ui::HostRequestKind::Gallery { action: layer_ui::gallery::GalleryAction::OpenScreen }
            )));
            if matches!(case, BarCase::GaussianBlur) {
                let sigma = phone.snap.settings_bar.as_ref().as_ref().and_then(|bar| {
                    bar.items.iter().find_map(|item| match &item.option {
                        ToolOption::Property { control, .. } if control.key == "sigma" => match control.value {
                            layer_core::EffectValue::Number(v) => Some(v),
                            _ => None,
                        },
                        _ => None,
                    })
                });
                assert_eq!(sigma, Some(12.), "{viewport:?}: Gaussian Blur sigma unchanged after menu taps");
            }
        }
    }
}

#[test]
fn phone_main_menu_close_damages_full_shadow_including_right_edge_on_390x844() {
    let viewport = [390.0, 844.0];
    let extent = [390u32, 844];
    for transparency in [layer_ui::Transparency::Medium, layer_ui::Transparency::Off] {
        let mut phone = Phone::new(viewport, ctk::WindowInsets::default());
        let pal = layer_ui::Settings { transparency, ..layer_ui::Settings::default() }
            .palette(layer_ui::Theme::Light, Platform::Android, None);
        let theme = layer_ui_kit::CapyTheme::from_palette(&pal, false);
        let frame_ns = 16_666_667u64;
        let step = |phone: &mut Phone| {
            phone.now += frame_ns;
            phone.host.build_scene_with_theme(viewport, 1.0, theme, phone.now)
        };
        let _ = step(&mut phone);
        let _ = step(&mut phone);

        let open = phone.tap(center(phone.layout().capy));
        phone.apply(open);
        assert!(phone.session.state().phone.menu);
        for _ in 0..20 {
            let _ = step(&mut phone);
        }

        let close = phone.tap(center(phone.layout().capy));
        phone.apply(close);
        assert!(!phone.session.state().phone.menu);

        let mut last_drawn_shadow = ctk_scene::PixelRect::EMPTY;
        let mut dirty_after_shadow = Vec::new();
        for _ in 0..20 {
            let out = step(&mut phone);
            let s = &out.scene;
            let dirty_px: Vec<_> = s.dirty_rects.iter()
                .map(|r| r.to_pixel_rect(1.0, extent).align_16(extent))
                .collect();
            let mut frame_shadow = ctk_scene::PixelRect::EMPTY;
            for cmd in &s.display_list.commands {
                if let ctk_scene::DrawCmd::ShadowSdf { rect, color, effect, .. } = cmd {
                    let eff_a = color[3] * s.effects.effective_opacity(*effect);
                    if eff_a > 0.0 && rect.y < 740.0 && rect.height > 100.0 {
                        frame_shadow = frame_shadow.union(cmd.world_bounds(&s.transforms).to_pixel_rect(1.0, extent));
                    }
                }
            }
            if !frame_shadow.is_empty() {
                last_drawn_shadow = last_drawn_shadow.union(frame_shadow);
                dirty_after_shadow.clear();
            } else {
                dirty_after_shadow.extend(dirty_px);
            }
        }
        assert_eq!(last_drawn_shadow.max_x(), 390, "{transparency:?}: expected shadow to reach right edge, got {last_drawn_shadow:?}");
        let covers_strip = dirty_after_shadow.iter().any(|r| r.x <= 384 && r.max_x() >= 390 && r.y <= 704 && r.max_y() >= 794);
        assert!(
            covers_strip,
            "{transparency:?}: closing phone Main Menu must damage right-edge shadow strip x=384..390 y=704..794, got {dirty_after_shadow:?}"
        );
        let covers_full = dirty_after_shadow.iter().any(|r| r.intersect(last_drawn_shadow) == last_drawn_shadow);
        assert!(
            covers_full,
            "{transparency:?}: closing phone Main Menu must damage full shadow {last_drawn_shadow:?}, got {dirty_after_shadow:?}"
        );
    }
}
