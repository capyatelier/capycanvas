use std::collections::BTreeMap;
use std::sync::Arc;

use ctk::text_edit::{KEYSYM_DOWN, KEYSYM_UP};
use ctk::{KeyModifiers, KeyPhase, KeyPress, MouseButton, PointerEvent, PointerPhase, PointerSource};
use ctk_scene::DrawCmd;
use layer_ui::gallery::{GalleryAction, ScreenMode};
use layer_ui::{
    Bounds, CanvasBarSlot, CommandId, CustomizationAction, ManagedWorkspace, Panel, PhoneAction,
    PhoneLayout, PhoneTileKind, Platform, ToolbarControl, UiAction, UiSession, UiSnapshot,
    WorkspaceChoice, WorkspacePreset,
};
use layer_ui_kit::components::header::phone::PhonePart;
use layer_ui_kit::components::header::phone_menu::PhoneMenuPart;

use crate::WorkspaceHost;
use crate::host::{AppOutputOp, BackGesture};
use crate::tests::{
    DummyRenderer, OutcomeActions, apply_host_measurements, snap_from, test_session_with_preset,
};

const MS: u64 = 1_000_000;

struct PhoneHarness {
    session: UiSession<DummyRenderer>,
    host: WorkspaceHost,
    snap: Arc<UiSnapshot>,
    viewport: [f32; 2],
    scale: f32,
    platform: Platform,
    seq: u64,
    now: u64,
    dark: bool,
}

impl PhoneHarness {
    fn new(platform: Platform, viewport: [f32; 2], scale: f32, preset: WorkspacePreset) -> Self {
        let mut session = test_session_with_preset(platform, viewport.map(|v| (v * scale) as u32), preset);
        let mut ws = session.state().workspace.clone();
        ws.layout.phone_grid = Some(preset.phone_grid_from(1));
        let _ = session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) });
        let snap = apply_host_measurements(&mut session, viewport, scale, 1);
        let mut host = WorkspaceHost::with_platform(platform);
        host.set_accessibility_active(true);
        host.set_reduced_motion(true);
        let chrome = ctk::WindowChromeState::from_flags(false, false, Default::default(), Default::default());
        host.set_window_chrome(chrome);
        host.update_snapshot(snap.clone(), 0);
        let mut h = Self { session, host, snap, viewport, scale, platform, seq: 2, now: 0, dark: false };
        h.settle();
        h
    }

    fn set_insets(&mut self, insets: ctk::WindowInsets) {
        let mut chrome = ctk::WindowChromeState::from_flags(false, false, Default::default(), Default::default());
        chrome.insets = insets;
        self.host.set_window_chrome(chrome);
        self.settle();
    }

    fn settle(&mut self) {
        for _ in 0..6 {
            self.now += MS;
            let actions = self.host.build_scene(self.viewport, self.scale, Some(self.dark), self.now).actions;
            if actions.is_empty() { return; }
            for action in actions { self.session.dispatch(action).unwrap(); }
            self.publish();
        }
    }

    fn publish(&mut self) {
        self.seq += 1;
        let mut snap = snap_from(&mut self.session, Some(&self.snap), self.seq);
        let loc = self.session.localization().clone();
        let label = layer_ui::DocumentTabLabel::new(1, &self.session.state().document_file, &loc);
        let selector = layer_ui::DrawingSelector::new(&[label], 1, &self.session.command(CommandId::NewDocument), &loc);
        Arc::make_mut(&mut snap).phone_menu = self.session.phone_menu()
            .filter(|_| self.session.state().phone.menu)
            .map(|menu| Arc::new(menu.view(&selector, self.platform, &loc)));
        self.snap = snap;
        self.host.update_snapshot(self.snap.clone(), self.now);
    }

    fn apply(&mut self, actions: impl IntoIterator<Item = UiAction>) {
        for action in actions { self.session.dispatch(action).unwrap(); }
        self.publish();
        self.settle();
    }

    fn frame(&mut self) -> crate::BuiltScene {
        self.now += 16 * MS;
        self.host.build_scene(self.viewport, self.scale, Some(self.dark), self.now)
    }

    fn layout(&self) -> PhoneLayout { self.session.phone_layout().expect("phone layout") }

    fn part_rect(&self, part: PhonePart) -> Option<ctk_scene::Rect> {
        let layout = self.host.latest_layout();
        layout.hits.iter().find_map(|(rect, hit)| (layout.parts.phone(*hit) == Some(part)).then_some(*rect))
    }

    fn menu_part_rect(&self, part: PhoneMenuPart) -> Option<ctk_scene::Rect> {
        let layout = self.host.latest_layout();
        layout.hits.iter().find_map(|(rect, hit)| (layout.parts.phone_menu(*hit) == Some(part)).then_some(*rect))
    }

    fn workspace_part_rect(&self, pred: impl Fn(&crate::workspace::WorkspacePart) -> bool) -> Option<ctk_scene::Rect> {
        let layout = self.host.latest_layout();
        layout.hits.iter().find_map(|(rect, hit)| layout.parts.workspace(*hit).filter(|p| pred(p)).map(|_| *rect))
    }

    fn center(r: ctk_scene::Rect) -> [f32; 2] { [r.x + r.width * 0.5, r.y + r.height * 0.5] }

    fn touch(&mut self, id: u64, phase: PointerPhase, pos: [f32; 2], dt_ms: u64) -> crate::host::UiEventOutcome {
        self.now += dt_ms * MS;
        let ev = PointerEvent::from_source(PointerSource::Touch { id }, phase, pos, self.viewport, self.now).with_device_ns(self.now);
        self.host.dispatch_pointer(ev)
    }

    fn tap(&mut self, pos: [f32; 2]) -> Vec<UiAction> {
        let mut out: Vec<_> = self.touch(1, PointerPhase::Down, pos, 2).into_ui_actions().collect();
        out.extend(self.touch(1, PointerPhase::Up, pos, 20).into_ui_actions());
        out
    }

    fn configure_two_workspaces(&mut self) {
        let choices = vec![
            WorkspaceChoice { id: "sketch".into(), name: "Sketch".into() },
            WorkspaceChoice { id: "paint".into(), name: "Paint".into() },
        ];
        let mut grids = BTreeMap::new();
        grids.insert("sketch".into(), WorkspacePreset::Painter.phone_grid_from(1));
        grids.insert("paint".into(), WorkspacePreset::Illustrator.phone_grid_from(1));
        self.session.configure_workspace_manager(ManagedWorkspace {
            id: "sketch".into(), name: "Sketch".into(),
            baseline: self.session.state().workspace.layout.clone(),
            choices: choices.clone(), switcher: choices, switcher_phone_grids: grids,
        }).unwrap();
        self.publish();
        self.settle();
    }
}

struct SwitcherFixture {
    choices: Vec<WorkspaceChoice>,
    grids: BTreeMap<String, layer_ui::PhoneGridLayout>,
    baselines: BTreeMap<&'static str, layer_ui::DockLayout>,
}

impl SwitcherFixture {
    fn new(platform: Platform, entries: &[(&'static str, &'static str, WorkspacePreset)]) -> Self {
        let choices = entries.iter().map(|&(id, name, _)| WorkspaceChoice { id: id.into(), name: name.into() }).collect();
        let grids = entries.iter().enumerate()
            .map(|(i, &(id, _, preset))| (id.to_owned(), preset.phone_grid_from(((i + 1) * 1000) as u32)))
            .collect();
        let baselines = entries.iter().map(|&(id, _, preset)| (id, preset.layout(platform))).collect();
        Self { choices, grids, baselines }
    }

    fn activate(&self, h: &mut PhoneHarness, id: &str) {
        let mut ws = h.session.state().workspace.clone();
        ws.layout = self.baselines[id].clone();
        ws.layout.phone_grid = None;
        h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
        let name = self.choices.iter().find(|c| c.id == id).unwrap().name.clone();
        h.session.configure_workspace_manager(ManagedWorkspace {
            id: id.into(),
            name,
            baseline: self.baselines[id].clone(),
            choices: self.choices.clone(),
            switcher: self.choices.clone(),
            switcher_phone_grids: self.grids.clone(),
        }).unwrap();
        h.publish();
    }
}

fn to_bounds(r: ctk_scene::Rect) -> Bounds { Bounds { x: r.x, y: r.y, width: r.width, height: r.height } }

fn text_runs(built: &crate::BuiltScene) -> Vec<String> {
    built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
        DrawCmd::TextRun(run) => Some(run.text.to_string()),
        _ => None,
    }).collect()
}

#[test]
fn grid_tiles_tap_hold_context_2d_reorder_and_zen_corner() {
    for viewport in [[390.0, 844.0], [844.0, 390.0]] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        let layout = h.layout();
        let bar = h.snap.phone_bar.clone().expect("phone bar view");
        assert_eq!(bar.tiles.len(), layout.tiles.len());
        for (tile, slot) in bar.tiles.iter().zip(&layout.tiles) {
            let hit = h.part_rect(PhonePart::Tile(tile.id)).expect("tile hit");
            assert_eq!(to_bounds(hit), *slot);
        }

        let menu_tile = bar.tiles.iter().find(|t| t.kind == PhoneTileKind::Menu).expect("menu tile");
        let capy_tile = bar.tiles.iter().find(|t| t.kind == PhoneTileKind::Capy).expect("capy tile");
        let tool_tile = bar.tiles.iter().find(|t| matches!(t.kind, PhoneTileKind::Control(_))).expect("tool tile");

        let tool_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(tool_tile.id)).unwrap());
        let tool_act = h.snap.controls.wrap_action(layer_ui::ControlSurface::PhoneGrid, UiAction::Phone { action: PhoneAction::ActivateTile { id: tool_tile.id } }).unwrap();
        assert!(h.tap(tool_pt).contains(&tool_act));

        let capy_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(capy_tile.id)).unwrap());
        let capy_act = h.snap.controls.wrap_action(layer_ui::ControlSurface::PhoneGrid, UiAction::Phone { action: PhoneAction::ActivateTile { id: capy_tile.id } }).unwrap();
        assert!(h.tap(capy_pt).contains(&capy_act));

        let menu_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(menu_tile.id)).unwrap());
        let menu_act = h.snap.controls.wrap_action(layer_ui::ControlSurface::PhoneGrid, UiAction::Phone { action: PhoneAction::ActivateTile { id: menu_tile.id } }).unwrap();
        assert!(h.tap(menu_pt).contains(&menu_act));

        let _ = h.touch(2, PointerPhase::Down, tool_pt, 2);
        let due = h.host.next_timer_ns().expect("hold timer on removable tile");
        h.now = due;
        assert!(h.host.tick_timers(due).popup_changed);
        let labels: Vec<_> = h.host.active_menu_popup().expect("tile context menu").items.iter().map(|i| i.label.clone()).collect();
        assert!(labels.iter().any(|l| l.contains("Remove")) && labels.iter().any(|l| l.contains("Insert")), "{labels:?}");
        let _ = h.touch(2, PointerPhase::Up, tool_pt, 5);
        h.host.close_menu_popup();

        let _ = h.touch(3, PointerPhase::Down, menu_pt, 2);
        let due = h.host.next_timer_ns().expect("hold timer on menu tile");
        h.now = due;
        assert!(h.host.tick_timers(due).popup_changed);
        let labels: Vec<_> = h.host.active_menu_popup().expect("menu tile context menu").items.iter().map(|i| i.label.clone()).collect();
        assert!(!labels.iter().any(|l| l.contains("Remove")) && labels.iter().any(|l| l.contains("Insert")), "{labels:?}");
        let _ = h.touch(3, PointerPhase::Up, menu_pt, 5);
        h.host.close_menu_popup();

        let tools: Vec<_> = bar.tiles.iter().filter(|t| matches!(t.kind, PhoneTileKind::Control(_))).collect();
        let (first_id, target_id) = (tools[0].id, tools.last().unwrap().id);
        let (from_pt, to_pt) = (PhoneHarness::center(h.part_rect(PhonePart::Tile(first_id)).unwrap()), PhoneHarness::center(h.part_rect(PhonePart::Tile(target_id)).unwrap()));
        let _ = h.touch(4, PointerPhase::Down, from_pt, 2);
        let due = h.host.next_timer_ns().expect("hold for reorder");
        h.now = due;
        let _ = h.host.tick_timers(due);
        let _ = h.touch(4, PointerPhase::Move, to_pt, 16);
        let drop: Vec<_> = h.touch(4, PointerPhase::Up, to_pt, 16).into_ui_actions().collect();
        assert!(drop.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MoveTool { tile, .. } } if *tile == first_id)), "{drop:?}");

        h.apply([UiAction::Invoke { command: CommandId::ZenMode }]);
        let zen_layout = h.layout();
        assert!(zen_layout.hidden && zen_layout.zen_tile.is_some());
        assert_eq!(zen_layout.tiles.iter().filter(|b| b.width > 0.0 && b.height > 0.0).count(), 1);
        let tile_hits: Vec<_> = h.host.latest_layout().hits.iter()
            .filter_map(|(r, hit)| matches!(h.host.latest_layout().parts.phone(*hit), Some(PhonePart::Tile(_))).then_some(*r)).collect();
        assert_eq!(tile_hits.len(), 1);
        assert_eq!(to_bounds(tile_hits[0]), zen_layout.zen_corner);
        assert!(h.part_rect(PhonePart::Slider(0)).is_none());
    }
}

#[test]
fn narrow_desktop_window_shows_title_band_and_native_window_controls() {
    let mut h = PhoneHarness::new(Platform::Gtk, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    h.host.set_window_control_order(ctk::WindowControlOrder::from_decoration_layout(":minimize,maximize,close").unwrap());
    h.settle();
    let layout = h.layout();
    let pill = layout.window_pill().expect("narrow desktop window pill");
    assert!(pill.height > 0.0);
    let title = h.part_rect(PhonePart::Title).expect("narrow desktop title pill");
    assert_eq!(to_bounds(title), pill);
    assert!(layout.tiles.iter().all(|tile| layer_ui_kit::bounds_to_rect(*tile).intersect(title).is_empty()));
    let center = PhoneHarness::center(h.part_rect(PhonePart::WindowControl(ctk::WindowControlButton::Close)).expect("close button"));
    let _ = h.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, center, h.viewport, h.now + MS));
    let up = h.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, center, h.viewport, h.now + 2 * MS));
    assert!(up.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(ctk::WindowCommand::Close))));
}

#[test]
fn workspace_pager_swipes_settles_rubber_bands_springs_home_on_refusal_and_shows_name_bar() {
    for (viewport, swipe_delta, rubber_delta) in [
        ([390.0, 844.0], [-140.0, 0.0], [140.0, 0.0]),
        ([844.0, 390.0], [0.0, -140.0], [0.0, 140.0]),
    ] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h.host.set_reduced_motion(false);
        h.configure_two_workspaces();
        let grid = h.layout().grid;
        let start = [grid.x + grid.width * 0.5, grid.y + grid.height * 0.5];

        let _ = h.touch(10, PointerPhase::Down, start, 2);
        let _ = h.touch(10, PointerPhase::Move, [start[0] + rubber_delta[0] * 0.25, start[1] + rubber_delta[1] * 0.25], 16);
        let _ = h.touch(10, PointerPhase::Move, [start[0] + rubber_delta[0], start[1] + rubber_delta[1]], 16);
        assert!(text_runs(&h.frame()).iter().any(|t| t == "Sketch"));
        let rubber_up: Vec<_> = h.touch(10, PointerPhase::Up, [start[0] + rubber_delta[0], start[1] + rubber_delta[1]], 16).into_ui_actions().collect();
        assert!(!rubber_up.iter().any(|a| matches!(a, UiAction::WorkspaceManager { .. })));

        let _ = h.touch(11, PointerPhase::Down, start, 50);
        let _ = h.touch(11, PointerPhase::Move, [start[0] + swipe_delta[0] * 0.25, start[1] + swipe_delta[1] * 0.25], 16);
        let _ = h.touch(11, PointerPhase::Move, [start[0] + swipe_delta[0], start[1] + swipe_delta[1]], 16);
        assert!(text_runs(&h.frame()).iter().any(|t| t == "Sketch" || t == "Paint"));
        let switch_up: Vec<_> = h.touch(11, PointerPhase::Up, [start[0] + swipe_delta[0], start[1] + swipe_delta[1]], 16).into_ui_actions().collect();
        assert!(switch_up.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { target, .. } } if target == "paint")), "{switch_up:?}");

        let mut refused = (*h.snap).clone();
        {
            let layout = Arc::make_mut(&mut refused.layout);
            layout.phone.pending_workspace_switch = None;
            layout.phone.last_workspace_switch = Some(layer_ui::PhoneWorkspaceSwitchEvent {
                seq: 1,
                from_index: 0,
                target_index: 1,
                outcome: layer_ui::PhoneWorkspaceSwitchOutcome::Refused,
            });
        }
        h.now += 20 * MS;
        h.host.update_snapshot(Arc::new(refused), h.now);
        h.now += 40 * MS;
        let mid_return = h.frame();
        assert!(h.host.has_active_transitions(), "refused switch springs home smoothly instead of dropping offset immediately");
        assert!(text_runs(&mid_return).iter().any(|t| t == "Sketch" || t == "Paint"));
        h.now += 1_500 * MS;
        let _ = h.frame();
        assert!(!h.host.has_active_drag());
    }
}

#[test]
fn phone_sheet_stops_grip_drag_fling_tap_toggle_cancel_and_keyboard_expand() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    for _ in 0..10 {
        h.session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    }
    h.publish();
    h.host.set_reduced_motion(false);
    let layers_tile = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
        .find(|t| t.kind == PhoneTileKind::Control(ToolbarControl::Panel { panel: Panel::Layers }))
        .map(|t| t.id).expect("Paint preset includes Layers tile");
    h.apply([UiAction::Phone { action: PhoneAction::Tool { tile: layers_tile } }]);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let open_drawer = h.host.target_rect(crate::TargetQuery::Drawer).expect("phone drawer rect");
    assert!((open_drawer.height - h.layout().sheet_layout(false).open.height).abs() < 2.0);

    let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("sheet grip hit");
    let _ = h.tap(PhoneHarness::center(grip));
    h.now += 1_000 * MS;
    let _ = h.frame();
    let expanded_drawer = h.host.target_rect(crate::TargetQuery::Drawer).expect("expanded drawer");
    assert!(expanded_drawer.height > open_drawer.height + 20.0);

    let exp_pt = PhoneHarness::center(h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).unwrap());
    let _ = h.touch(20, PointerPhase::Down, exp_pt, 2);
    let _ = h.touch(20, PointerPhase::Move, [exp_pt[0], exp_pt[1] + 120.0], 16);
    assert!(h.touch(20, PointerPhase::Cancel, [exp_pt[0], exp_pt[1] + 120.0], 16).into_ui_actions().next().is_none());
    h.now += 1_000 * MS;
    let _ = h.frame();
    assert!((h.host.target_rect(crate::TargetQuery::Drawer).unwrap().height - expanded_drawer.height).abs() < 3.0);

    let _ = h.tap(PhoneHarness::center(h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).unwrap()));
    h.now += 1_000 * MS;
    let _ = h.frame();

    let fling_pt = PhoneHarness::center(h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).unwrap());
    let _ = h.touch(21, PointerPhase::Down, fling_pt, 2);
    let _ = h.touch(21, PointerPhase::Move, [fling_pt[0], fling_pt[1] + 60.0], 10);
    let fling: Vec<_> = h.touch(21, PointerPhase::Up, [fling_pt[0], fling_pt[1] + 260.0], 10).into_ui_actions().collect();
    assert!(fling.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })), "{fling:?}");
}

#[test]
fn phone_menu_uses_edge_sheet_bottom_strip_and_horizontal_back_swipe() {
    for viewport in [[390.0, 844.0], [844.0, 390.0]] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        let strip0 = h.menu_part_rect(PhoneMenuPart::Strip(0)).expect("menu footer strip");
        let list_vp = h.host.latest_layout().scroll_bindings
            .get(&crate::panel_ctx::scroll_keys::OverlayScroll::PhoneMenu.key())
            .expect("menu scroll viewport")
            .viewport_rect;
        assert!(list_vp.height > 0.0 && strip0.y >= list_vp.max_y() - 2.0, "strip sits below menu list in {viewport:?}: strip={} list_bottom={}", strip0.y, list_vp.max_y());

        let subpage = h.snap.phone_menu.as_deref().and_then(|v| v.pages.first()).and_then(|p| {
            p.sections.iter().enumerate().find_map(|(si, sec)| sec.iter().enumerate().find_map(|(ri, row)| row.target.clone().map(|route| ([si, ri], route))))
        });
        if let Some((pos, route)) = subpage {
            let acts = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(pos)).expect("submenu row")));
            h.apply(acts);
            assert_eq!(h.snap.layout.phone.menu_navigation.current(), route);

            let page = h.menu_part_rect(PhoneMenuPart::Page).expect("subpage rect");
            let start = [page.x + 24.0, page.y + page.height * 0.5];
            let end = [start[0] + page.width * 0.55, start[1]];
            let _ = h.touch(30, PointerPhase::Down, start, 2);
            let _ = h.touch(30, PointerPhase::Move, [start[0] + 30.0, start[1]], 16);
            let _ = h.touch(30, PointerPhase::Move, end, 16);
            let back: Vec<_> = h.touch(30, PointerPhase::Up, end, 16).into_ui_actions().collect();
            assert!(back.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })), "{back:?}");
        }
    }
}

#[test]
fn phone_sheets_exclusivity_filter_footer_paint_more_and_insert_tools_preview() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);

    let layers_tile = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
        .find(|t| t.kind == PhoneTileKind::Control(ToolbarControl::Panel { panel: Panel::Layers })).unwrap().id;
    h.apply([UiAction::Phone { action: PhoneAction::Tool { tile: layers_tile } }]);
    assert!(h.host.target_rect(crate::TargetQuery::Drawer).is_some());
    h.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
    assert!(h.host.target_rect(crate::TargetQuery::CommandSearch).is_some());
    assert!(h.host.target_rect(crate::TargetQuery::Drawer).is_none(), "Search and Drawer never mount simultaneously");
    let grid = h.layout().grid;
    assert!(h.host.target_rect(crate::TargetQuery::CommandSearch).unwrap().y > grid.y + grid.height - 1.0);
    let menu_tile = h.snap.phone_bar.as_deref().unwrap().tiles.iter().find(|t| t.kind == PhoneTileKind::Menu).unwrap().id;
    let menu_act = h.snap.controls.wrap_action(layer_ui::ControlSurface::PhoneGrid, UiAction::Phone { action: PhoneAction::ActivateTile { id: menu_tile } }).unwrap();
    assert!(h.tap(PhoneHarness::center(h.part_rect(PhonePart::Tile(menu_tile)).unwrap())).contains(&menu_act));
    h.apply([UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Close }]);
    h.apply([UiAction::Customize { action: CustomizationAction::CloseExpanded }]);

    h.apply([UiAction::Invoke { command: CommandId::EditBrush }]);
    assert!(h.layout().sheet_layout(true).open.height > h.layout().sheet_layout(false).open.height);
    let canvas_pt = [195.0, 220.0];
    assert!(!h.touch(40, PointerPhase::Down, canvas_pt, 2).consumed);
    let _ = h.touch(40, PointerPhase::Up, canvas_pt, 10);
    h.apply([UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Close }]);

    h.apply([UiAction::Invoke { command: CommandId::PenPressure }]);
    assert!(!h.touch(41, PointerPhase::Down, canvas_pt, 2).consumed);
    let _ = h.touch(41, PointerPhase::Up, canvas_pt, 10);
    let p_id = h.snap.pressure_calibration.as_ref().as_ref().unwrap().id;
    h.apply([UiAction::PressureCalibration { id: p_id, action: layer_ui::PressureCalibrationAction::Cancel }]);

    h.apply([UiAction::Invoke { command: CommandId::FrequencySeparation }]);
    assert!(!h.touch(42, PointerPhase::Down, canvas_pt, 2).consumed);
    let _ = h.touch(42, PointerPhase::Up, canvas_pt, 10);
    let fs_id = h.snap.document.layer_tools.frequency_separation.as_ref().unwrap().id;
    h.apply([UiAction::FrequencySeparation { id: fs_id, action: layer_ui::FrequencySeparationAction::Cancel }]);

    h.apply([UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: "gaussian_blur".into() } }]);
    assert!(h.snap.bar_view(CanvasBarSlot::Settings).is_some_and(|b| b.key.as_deref().is_some_and(|k| k.starts_with("filter/"))));
    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    let footer_hit = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.phone_menu(*hit), Some(PhoneMenuPart::FooterAction(_))).then_some(*r)
    }).expect("filter try action rendered in covering menu sheet footer");
    let footer_acts = h.tap(PhoneHarness::center(footer_hit));
    assert!(footer_acts.iter().any(|a| matches!(a, UiAction::Control { .. })), "filter try footer dispatches Control: {footer_acts:?}");
    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    h.apply(footer_acts);

    h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }]);
    assert!(h.snap.tool_picker.as_deref().is_some_and(|tp| tp.phone_preview.is_some()));
    let picker_frame = h.frame();
    assert!(!picker_frame.scene.display_list.commands.is_empty());
    let picker_id = h.snap.tool_picker.as_ref().unwrap().id;
    h.apply([UiAction::Customize { action: CustomizationAction::CancelTools { id: picker_id } }]);

    h.host.set_workspace_close_recovery(true);
    let _ = h.frame();
    let keep = h.host.target_rect(crate::TargetQuery::WorkspaceClose { discard: false }).expect("phone alert button");
    assert!(keep.y > 400.0);
    assert!(h.host.latest_layout().hits.iter().all(|(_, hit)| h.host.latest_layout().parts.form_part(*hit).is_none_or(|p| p.item != crate::dialogs::DialogItem::SheetGrip)));
}

#[test]
fn edge_sliders_relative_scrub_tap_peek_dismissal_and_keyboard() {
    for viewport in [[390.0, 844.0], [844.0, 390.0]] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        let initial_diameter = h.snap.brush.brush.diameter;

        let track = h.part_rect(PhonePart::SliderTrack(0)).expect("size track hit");
        let peek_pt = [track.x + track.width * 0.5, track.y + 4.0];
        let peek_acts = h.tap(peek_pt);
        h.apply(peek_acts);
        if h.layout().sliders_peek {
            assert!(h.snap.brush.brush.diameter > initial_diameter, "a parked track tap above the knob unparks and moves it there");
            assert!(h.host.next_timer_ns().is_none(), "tap open must not arm a peek timer");
            let open_scene = h.frame();
            assert!(open_scene.panels.requested_toolbar_stamp);
            let receipt = open_scene.scene.hit_regions.1.expect("phone preview transient");
            assert!(h.host.dismiss_transient(Some(receipt.generation)).consumed);
            assert!(!h.frame().panels.requested_toolbar_stamp);
        } else {
            assert!(h.snap.brush.brush.diameter > initial_diameter, "always-visible landscape rail track tap snaps immediately");
        }
        h.apply([UiAction::SetToolSetting { id: "size".into(), value: initial_diameter }]);

        let start = PhoneHarness::center(h.part_rect(PhonePart::Slider(0)).expect("size thumb hit"));
        let down_acts: Vec<_> = h.touch(50, PointerPhase::Down, start, 2).into_ui_actions().collect();
        h.apply(down_acts);
        assert!((h.snap.brush.brush.diameter - initial_diameter).abs() < 0.01, "relative press must not jump size");

        let move_acts: Vec<_> = h.touch(50, PointerPhase::Move, [start[0], start[1] - 40.0], 16).into_ui_actions().collect();
        let up_acts: Vec<_> = h.touch(50, PointerPhase::Up, [start[0], start[1] - 40.0], 16).into_ui_actions().collect();
        h.apply(move_acts.into_iter().chain(up_acts));
        assert!(h.snap.brush.brush.diameter > initial_diameter, "dragging up increases size in {viewport:?}");

        h.host.set_focused_a11y_node_keyboard(Some(PhonePart::Slider(0).node()));
        let _ = h.frame();
        let step_up: Vec<_> = h.host.key_press(&KeyPress { keysym: KEYSYM_UP, utf8: String::new(), modifiers: KeyModifiers::default() }, KeyPhase::Down(None), h.now + 10 * MS).into_ui_actions().collect();
        let step_down: Vec<_> = h.host.key_press(&KeyPress { keysym: KEYSYM_DOWN, utf8: String::new(), modifiers: KeyModifiers::default() }, KeyPhase::Down(None), h.now + 20 * MS).into_ui_actions().collect();
        assert!(!step_up.is_empty() && !step_down.is_empty());
    }
}

#[test]
fn iphone_editor_edge_back_mask_web_immediate_and_android_exclusions() {
    let mut ios = PhoneHarness::new(Platform::Ios, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    let (insets, blocked) = ios.host.editor_edge_back().expect("iOS phone editor exposes edge Back mask");
    assert_eq!(insets, [0.0, 0.0]);
    let layout = ios.layout();
    assert!(blocked.iter().any(|r| r.contains([layout.grid.x + 8.0, layout.grid.y + 8.0])));
    let slider_x = if layout.slider_edge == layer_ui::Edge::Left { 10.0 } else { ios.viewport[0] - 10.0 };
    let slider_pt = [slider_x, PhoneHarness::center(ios.part_rect(PhonePart::Slider(0)).unwrap())[1]];
    assert!(blocked.iter().any(|r| r.contains(slider_pt)), "visible slider is blocked from edge Back");
    let other_pt = [ios.viewport[0] - slider_x, slider_pt[1]];
    assert!(!blocked.iter().any(|r| r.contains(other_pt)), "opposite edge opposite slider stays open for edge Back");

    ios.apply([UiAction::Invoke { command: CommandId::Crop }]);
    let (_, crop_blocked) = ios.host.editor_edge_back().expect("iOS editor edge Back active during Crop");
    assert!(!crop_blocked.iter().any(|r| r.contains(slider_pt)), "hidden sliders during Crop are not in edge mask");
    ios.apply([UiAction::Invoke { command: CommandId::Brush }]);

    ios.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    assert!(ios.host.editor_edge_back().is_none(), "edge Back disables while phone sheet/menu is open");
    ios.apply([UiAction::Phone { action: PhoneAction::Menu }]);

    let mut web = PhoneHarness::new(Platform::Web, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    assert!(web.host.editor_edge_back().is_none(), "non-iOS platforms do not advertise iOS edge Back");
    web.host.set_reduced_motion(false);
    let t_back = web.now + 10 * MS;
    assert!(web.host.handle_back_gesture(BackGesture::CommittedImmediate, t_back).ui_actions().any(|a| matches!(a, UiAction::Gallery { action: GalleryAction::OpenScreen })));
    let motion = layer_ui_kit::CAPY_METRICS.motion.shared_element();
    assert!(!web.host.screen_switch().sample(t_back + motion.reduced_fade.as_nanos() as u64 + MS, motion).active);
    let mut gal_snap = (*web.snap).clone();
    Arc::make_mut(&mut gal_snap.gallery).screen = ScreenMode::Gallery;
    web.host.update_snapshot(Arc::new(gal_snap), t_back + 2 * MS);
    assert!(!web.host.screen_switch().sample(t_back + 2 * MS + motion.reduced_fade.as_nanos() as u64 + MS, motion).active);

    let mut android = PhoneHarness::new(Platform::Android, [390.0, 844.0], 2.0, WorkspacePreset::Painter);
    android.set_insets(ctk::WindowInsets {
        system_gestures: ctk::EdgeInsets { left: 24.0, right: 24.0, ..Default::default() },
        system_bars_visible: true, ..Default::default()
    });
    let excl = android.host.system_gesture_exclusions();
    assert!(!excl.is_empty());
    let left_h: f32 = excl.iter().filter(|r| r.x < android.viewport[0] * 0.5).map(|r| r.height).sum();
    let right_h: f32 = excl.iter().filter(|r| r.x >= android.viewport[0] * 0.5).map(|r| r.height).sum();
    assert!(left_h <= PhoneLayout::ANDROID_EXCLUSION_BUDGET + 0.5 && right_h <= PhoneLayout::ANDROID_EXCLUSION_BUDGET + 0.5);

    let size_y = android.layout().size.y;
    android.apply([UiAction::Invoke { command: CommandId::Crop }]);
    assert!(
        android.host.system_gesture_exclusions().iter().all(|r| r.max_y() <= size_y + 1.0),
        "hidden sliders during Crop drop Android slider exclusions"
    );
    android.apply([UiAction::Invoke { command: CommandId::Brush }]);
    android.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    assert!(android.host.system_gesture_exclusions().is_empty());
    assert!(ios.host.system_gesture_exclusions().is_empty());
}

#[test]
fn desktop_and_tablet_layouts_behave_without_phone_chrome_in_light_and_dark() {
    for (platform, viewport, insets) in [
        (Platform::Gtk, [1440.0, 900.0], ctk::WindowInsets::default()),
        (Platform::Ios, [1194.0, 834.0], ctk::WindowInsets::default()),
        (
            Platform::Android,
            [1024.0, 768.0],
            ctk::WindowInsets {
                system_bars: ctk::EdgeInsets { top: 24.0, ..Default::default() },
                system_bars_visible: true,
                ..Default::default()
            },
        ),
    ] {
        let mut session = test_session_with_preset(platform, viewport.map(|v| v as u32), WorkspacePreset::Illustrator);
        let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(platform);
        host.set_accessibility_active(true);
        let mut chrome = ctk::WindowChromeState::from_flags(false, false, Default::default(), Default::default());
        chrome.insets = insets;
        host.set_window_chrome(chrome);
        host.update_snapshot(snap.clone(), 0);
        for dark in [false, true] {
            let built = host.build_scene(viewport, 1.0, Some(dark), 1_000);
            assert!(!built.scene.display_list.commands.is_empty());
            assert!(host.resolved_layout().unwrap().phone.is_none());
            assert!(host.editor_edge_back().is_none());
            assert!(host.system_gesture_exclusions().is_empty());
            assert!(host.latest_layout().hits.iter().all(|(_, hit)| host.latest_layout().parts.phone(*hit).is_none()));
            assert!(host.target_rect(crate::TargetQuery::MainMenu).is_some());
        }

        let _ = session.dispatch(UiAction::Invoke { command: CommandId::EditBrush });
        let bs_snap = snap_from(&mut session, Some(&snap), 2);
        host.update_snapshot(bs_snap, 2_000);
        let _ = host.build_scene(viewport, 1.0, Some(false), 3_000);
        let back = host.handle_back_gesture(BackGesture::Committed, 4_000);
        assert!(
            back.ui_actions().any(|a| matches!(a, UiAction::Gallery { action: GalleryAction::OpenScreen })),
            "floating Brush Settings on non-phone {platform:?} does not hijack Back"
        );
        assert!(
            back.ui_actions().all(|a| !matches!(a, UiAction::BrushSettings { .. })),
            "non-phone Back does not close floating Brush Settings"
        );
    }
}

fn union_rects(rects: &[ctk_scene::Rect]) -> ctk_scene::Rect {
    rects.iter().fold(ctk_scene::Rect::ZERO, |u, r| if r.is_empty() { u } else { u.union(*r) })
}

fn rect_within(actual: ctk_scene::Rect, allowed: ctk_scene::Rect) -> bool {
    actual.is_empty()
        || (actual.x >= allowed.x - 1.0
            && actual.y >= allowed.y - 1.0
            && actual.max_x() <= allowed.max_x() + 1.0
            && actual.max_y() <= allowed.max_y() + 1.0)
}

fn rect_area(r: ctk_scene::Rect) -> f32 { r.width.max(0.0) * r.height.max(0.0) }

fn covered_union_area(rects: &[ctk_scene::Rect], required: ctk_scene::Rect) -> f32 {
    if required.is_empty() { return 0.0; }
    let clipped: Vec<ctk_scene::Rect> = rects.iter()
        .map(|r| r.intersect(required))
        .filter(|r| !r.is_empty())
        .collect();
    if clipped.is_empty() { return 0.0; }
    let mut xs = Vec::with_capacity(clipped.len() * 2);
    let mut ys = Vec::with_capacity(clipped.len() * 2);
    for r in &clipped {
        xs.push(r.x);
        xs.push(r.max_x());
        ys.push(r.y);
        ys.push(r.max_y());
    }
    xs.sort_by(f32::total_cmp);
    xs.dedup_by(|a, b| (*a - *b).abs() <= 1e-4);
    ys.sort_by(f32::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() <= 1e-4);
    let mut area = 0.0f32;
    for wx in xs.windows(2) {
        let cx = (wx[0] + wx[1]) * 0.5;
        let dx = wx[1] - wx[0];
        for wy in ys.windows(2) {
            let cy = (wy[0] + wy[1]) * 0.5;
            if clipped.iter().any(|r| r.x <= cx && cx <= r.max_x() && r.y <= cy && cy <= r.max_y()) {
                area += dx * (wy[1] - wy[0]);
            }
        }
    }
    area
}

fn assert_covers_rect(rects: &[ctk_scene::Rect], required: ctk_scene::Rect, label: &str) {
    if required.is_empty() { return; }
    let u = union_rects(rects);
    assert!(
        !u.is_empty()
            && u.x <= required.x + 1.0
            && u.y <= required.y + 1.0
            && u.max_x() >= required.max_x() - 1.0
            && u.max_y() >= required.max_y() - 1.0,
        "{label}: dirty union {u:?} does not cover {required:?} (rects={rects:?})"
    );
    let covered_area = covered_union_area(rects, required);
    let required_area = rect_area(required);
    assert!(
        covered_area >= required_area - 2.0,
        "{label}: exact union area {covered_area} < required area {required_area} (rects={rects:?}, required={required:?})",
    );
}

fn world_translation(transforms: &ctk_scene::TransformTree, mut id: ctk_scene::TransformId) -> [f32; 2] {
    let mut sum = [0.0f32, 0.0];
    while let Some(node) = transforms.get(id) {
        sum[0] += node.translation[0];
        sum[1] += node.translation[1];
        let Some(parent) = node.parent else { break };
        id = parent;
    }
    sum
}

fn glass_panels(built: &crate::BuiltScene) -> Vec<(ctk_scene::Rect, ctk_scene::EffectId)> {
    built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
        DrawCmd::GlassPanel { rect, transform, effect, .. } => {
            let [dx, dy] = world_translation(&built.scene.transforms, *transform);
            Some((rect.translate(dx, dy), *effect))
        }
        _ => None,
    }).collect()
}

fn sheet_glass_rect(built: &crate::BuiltScene, open_size: [f32; 2]) -> Option<ctk_scene::Rect> {
    glass_panels(built).into_iter()
        .map(|(r, _)| r)
        .find(|r| (r.width - open_size[0]).abs() <= 2.0 && (r.height - open_size[1]).abs() <= 2.0)
}

#[test]
fn retained_phone_sheets_menu_slide_and_name_bar_fade_do_not_rebuild_and_bound_damage() {
    let _font_lock = crate::tests::lock_font_epoch();
    let box100 = ctk_scene::Rect::new(0.0, 0.0, 100.0, 100.0);
    let gap_strips = [
        ctk_scene::Rect::new(0.0, 0.0, 60.0, 100.0),
        ctk_scene::Rect::new(10.0, 0.0, 60.0, 100.0),
        ctk_scene::Rect::new(90.0, 0.0, 10.0, 100.0),
    ];
    assert!(
        (covered_union_area(&gap_strips, box100) - 8_000.0).abs() < 1.0,
        "exact 2D union must report 8000 (not 13000) when [70,90) gap exists"
    );

    let elev = &layer_ui_kit::CAPY_METRICS.elevation;
    let pad = layer_ui_kit::CAPY_METRICS.dirty_expand_pad + 2.0;
    let sliders_band_width = 120.0 + PhoneLayout::SLIDER_WIDTH + PhoneLayout::SLIDER_GAP;

    let mut ls = PhoneHarness::new(Platform::Android, [844.0, 422.0], 1.0, WorkspacePreset::Illustrator);
    ls.host.set_reduced_motion(false);
    let vp_ls = ctk_scene::Rect::from_size(ls.viewport);
    assert!(ls.snap.bar_view(CanvasBarSlot::Settings).is_some(), "Paint exposes tool settings bar");
    let settings_bar_allowed = ls.snap.bar_presentation(CanvasBarSlot::Settings)
        .and_then(|p| p.layout)
        .map(|l| elev.shadow_bounds(layer_ui_kit::bounds_to_rect(l.bounds), false).expand(pad).intersect(vp_ls))
        .unwrap_or(ctk_scene::Rect::ZERO);
    let brushes_tile = ls.snap.phone_bar.as_deref().unwrap().tiles.iter()
        .find(|t| t.kind == PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush }))
        .map(|t| t.id).expect("brushes tile");
    let ls_open_rect = layer_ui_kit::bounds_to_rect(ls.layout().sheet_layout(false).open);
    let ls_open_size = [ls_open_rect.width, ls_open_rect.height];
    ls.apply([UiAction::Phone { action: PhoneAction::ActivateTile { id: brushes_tile } }]);
    let first_open = ls.frame();
    let mut prev_sheet = sheet_glass_rect(&first_open, ls_open_size).expect("initial open sheet glass");
    let mut open_rebuilds = Vec::new();
    let mut open_frames = 0usize;
    for _ in 0..6 {
        let (built, mounted) = crate::tests::capture_mounted_builds(|| ls.frame());
        assert!(!built.scene.full_redraw, "landscape Brushes open frame must not full_redraw");
        open_rebuilds.extend(mounted);
        let cur_sheet = sheet_glass_rect(&built, ls_open_size).unwrap_or(prev_sheet);
        let moved = (cur_sheet.x - prev_sheet.x).abs() > 0.5 || (cur_sheet.y - prev_sheet.y).abs() > 0.5;
        let moved_union = prev_sheet.union(cur_sheet).intersect(vp_ls);
        let allowed = elev.shadow_bounds(prev_sheet.union(cur_sheet), false).expand(pad).intersect(vp_ls);
        let sliders_band = match ls.layout().slider_edge {
            layer_ui::Edge::Right => ctk_scene::Rect::new(ls.viewport[0] - sliders_band_width, 0.0, sliders_band_width, ls.viewport[1]),
            _ => ctk_scene::Rect::new(0.0, 0.0, sliders_band_width, ls.viewport[1]),
        };
        if moved && !moved_union.is_empty() {
            open_frames += 1;
            assert!(!built.scene.dirty_rects.is_empty(), "moving open frame must emit nonzero damage");
            for r in &built.scene.dirty_rects {
                assert!(
                    rect_within(*r, allowed) || rect_within(*r, sliders_band) || rect_within(*r, settings_bar_allowed),
                    "open dirty {r:?} outside old∪new {allowed:?}, sliders, or settings bar {settings_bar_allowed:?}"
                );
            }
            assert_covers_rect(&built.scene.dirty_rects, moved_union, "landscape Brushes open");
        }
        prev_sheet = cur_sheet;
    }
    assert!(open_frames > 0, "landscape Brushes open must emit animated frames");
    assert!(open_rebuilds.is_empty(), "landscape Brushes open frames 1..N must rebuild 0 components (including SettingsBar), got {open_rebuilds:?}");

    ls.now += 1_000 * MS;
    let settled_open = ls.frame();
    let mut prev_close = sheet_glass_rect(&settled_open, ls_open_size).expect("settled landscape Brushes glass");
    let sliders_band = match ls.layout().slider_edge {
        layer_ui::Edge::Right => ctk_scene::Rect::new(ls.viewport[0] - sliders_band_width, 0.0, sliders_band_width, ls.viewport[1]),
        _ => ctk_scene::Rect::new(0.0, 0.0, sliders_band_width, ls.viewport[1]),
    };
    ls.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
    let first_close = ls.frame();
    if let Some(r) = sheet_glass_rect(&first_close, ls_open_size) {
        prev_close = r;
    }
    let mut close_rebuilds = Vec::new();
    let mut close_frames = 0usize;
    for _ in 0..8 {
        let (built, mounted) = crate::tests::capture_mounted_builds(|| ls.frame());
        assert!(!built.scene.full_redraw, "landscape Brushes close frame must not full_redraw");
        close_rebuilds.extend(mounted);
        let cur_close = sheet_glass_rect(&built, ls_open_size).unwrap_or(ctk_scene::Rect::ZERO);
        let moved = !cur_close.is_empty() && ((cur_close.x - prev_close.x).abs() > 0.5 || (cur_close.y - prev_close.y).abs() > 0.5);
        let moved_union = prev_close.union(cur_close).intersect(vp_ls);
        let close_allowed = elev.shadow_bounds(prev_close.union(cur_close), false).expand(pad).intersect(vp_ls);
        if moved && !moved_union.is_empty() {
            close_frames += 1;
            assert!(!built.scene.dirty_rects.is_empty(), "moving close frame must emit nonzero damage");
            for r in &built.scene.dirty_rects {
                assert!(
                    rect_within(*r, close_allowed) || rect_within(*r, sliders_band) || rect_within(*r, settings_bar_allowed),
                    "landscape Brushes close dirty {r:?} outside old∪new {close_allowed:?}, sliders, or settings bar {settings_bar_allowed:?}"
                );
            }
            assert_covers_rect(&built.scene.dirty_rects, moved_union, "landscape Brushes close");
        }
        prev_close = cur_close;
    }
    assert!(close_frames > 0, "landscape Brushes close must emit animated frames");
    assert!(close_rebuilds.is_empty(), "landscape Brushes close frames 1..N must rebuild 0 components, got {close_rebuilds:?}");

    let mut pt = PhoneHarness::new(Platform::Android, [412.0, 869.0], 1.0, WorkspacePreset::Illustrator);
    pt.host.set_reduced_motion(false);
    pt.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    pt.now += 1_000 * MS;
    let _ = pt.frame();
    let file_pos = pt.snap.phone_menu.as_deref().unwrap().pages[0].sections.iter().enumerate()
        .find_map(|(si, sec)| sec.iter().enumerate().find_map(|(ri, row)| row.target.is_some().then_some([si, ri])))
        .expect("submenu row");
    let list_vp = pt.host.latest_layout().scroll_bindings
        .get(&crate::panel_ctx::scroll_keys::OverlayScroll::PhoneMenu.key())
        .expect("menu list viewport").viewport_rect;
    let pane_allowed = list_vp.expand(pad);
    let push_acts = pt.tap(PhoneHarness::center(pt.menu_part_rect(PhoneMenuPart::Row(file_pos)).unwrap()));
    for a in push_acts { pt.session.dispatch(a).unwrap(); }
    pt.publish();
    let mut push_built = pt.frame();
    let mut push_motion = ctk::CompositorMotionState::default();
    push_motion.sync_from(&push_built.motion);
    let mut push_rebuilds = Vec::new();
    let mut push_frames = 0usize;
    for _ in 0..8 {
        let was_active = push_motion.is_active();
        let step = push_motion.apply_and_step(pt.now + 16 * MS, &mut push_built.scene);
        let (built, mounted) = crate::tests::capture_mounted_builds(|| pt.frame());
        assert!(!built.scene.full_redraw, "portrait File push frame must not full_redraw");
        push_rebuilds.extend(mounted);
        let all_dirty: Vec<_> = step.dirty_rects.iter().chain(&built.scene.dirty_rects).copied().collect();
        if was_active {
            push_frames += 1;
            assert!(!all_dirty.is_empty(), "active File push frame must emit nonzero damage");
            for r in &all_dirty {
                assert!(rect_within(*r, pane_allowed), "portrait File push dirty {r:?} outside pane {pane_allowed:?}");
            }
            assert_covers_rect(&all_dirty, list_vp, "portrait File push");
        }
    }
    assert!(push_frames > 0, "portrait File push must emit animated frames");
    assert!(push_rebuilds.is_empty(), "portrait File push frames 1..N must rebuild 0 components, got {push_rebuilds:?}");

    pt.now += 1_000 * MS;
    let _ = pt.frame();
    let back_acts = pt.tap(PhoneHarness::center(pt.menu_part_rect(PhoneMenuPart::Back).expect("menu back")));
    for a in back_acts { pt.session.dispatch(a).unwrap(); }
    pt.publish();
    let mut back_built = pt.frame();
    let mut back_motion = ctk::CompositorMotionState::default();
    back_motion.sync_from(&back_built.motion);
    let mut back_rebuilds = Vec::new();
    let mut back_frames = 0usize;
    for _ in 0..8 {
        let was_active = back_motion.is_active();
        let step = back_motion.apply_and_step(pt.now + 16 * MS, &mut back_built.scene);
        let (built, mounted) = crate::tests::capture_mounted_builds(|| pt.frame());
        assert!(!built.scene.full_redraw, "portrait File back frame must not full_redraw");
        back_rebuilds.extend(mounted);
        let all_dirty: Vec<_> = step.dirty_rects.iter().chain(&built.scene.dirty_rects).copied().collect();
        if was_active {
            back_frames += 1;
            assert!(!all_dirty.is_empty(), "active File back frame must emit nonzero damage");
            for r in &all_dirty {
                assert!(rect_within(*r, pane_allowed), "portrait File back dirty {r:?} outside pane {pane_allowed:?}");
            }
            assert_covers_rect(&all_dirty, list_vp, "portrait File back");
        }
    }
    assert!(back_frames > 0, "portrait File back must emit animated frames");
    assert!(back_rebuilds.is_empty(), "portrait File back frames 1..N must rebuild 0 components, got {back_rebuilds:?}");

    pt.now += 1_000 * MS;
    let _ = pt.frame();
    let push2 = pt.tap(PhoneHarness::center(pt.menu_part_rect(PhoneMenuPart::Row(file_pos)).unwrap()));
    pt.apply(push2);
    pt.now += 1_000 * MS;
    let _ = pt.frame();
    let swipe_y = list_vp.y + list_vp.height * 0.5;
    let _ = pt.touch(77, PointerPhase::Down, [list_vp.x + 20.0, swipe_y], 2);
    let _ = pt.touch(77, PointerPhase::Move, [list_vp.x + 60.0, swipe_y], 12);
    let _ = pt.frame();
    let mut held_swipe_rebuilds = Vec::new();
    let mut held_swipe_frames = 0usize;
    for dx in [110.0f32, 160.0, 210.0] {
        let _ = pt.touch(77, PointerPhase::Move, [list_vp.x + dx, swipe_y], 12);
        let (built, mounted) = crate::tests::capture_mounted_builds(|| pt.frame());
        assert!(!built.scene.full_redraw, "held menu swipe back frame must not full_redraw");
        held_swipe_rebuilds.extend(mounted);
        assert!(!built.scene.dirty_rects.is_empty(), "held menu swipe back must emit pane damage at dx={dx}");
        for r in &built.scene.dirty_rects {
            assert!(rect_within(*r, pane_allowed), "held menu swipe back dirty {r:?} outside pane {pane_allowed:?}");
        }
        assert_covers_rect(&built.scene.dirty_rects, list_vp, "held menu swipe back");
        held_swipe_frames += 1;
    }
    assert_eq!(held_swipe_frames, 3);
    assert!(held_swipe_rebuilds.is_empty(), "held menu swipe back (40->190px) must rebuild 0 components, got {held_swipe_rebuilds:?}");
    let swipe_up = pt.touch(77, PointerPhase::Up, [list_vp.x + 220.0, swipe_y], 12);
    for a in swipe_up.into_ui_actions() { pt.session.dispatch(a).unwrap(); }
    pt.publish();
    let mut swipe_built = pt.frame();
    let mut swipe_motion = ctk::CompositorMotionState::default();
    swipe_motion.sync_from(&swipe_built.motion);
    let mut swipe_rebuilds = Vec::new();
    let mut swipe_frames = 0usize;
    for _ in 0..8 {
        let was_active = swipe_motion.is_active();
        let step = swipe_motion.apply_and_step(pt.now + 16 * MS, &mut swipe_built.scene);
        let (built, mounted) = crate::tests::capture_mounted_builds(|| pt.frame());
        assert!(!built.scene.full_redraw, "menu swipe back frame must not full_redraw");
        swipe_rebuilds.extend(mounted);
        let all_dirty: Vec<_> = step.dirty_rects.iter().chain(&built.scene.dirty_rects).copied().collect();
        if was_active {
            swipe_frames += 1;
            assert!(!all_dirty.is_empty(), "active menu swipe back settle frame must emit nonzero damage");
            for r in &all_dirty {
                assert!(rect_within(*r, pane_allowed), "menu swipe back dirty {r:?} outside pane {pane_allowed:?}");
            }
            assert_covers_rect(&all_dirty, list_vp, "menu swipe back settle");
        }
    }
    assert!(swipe_frames > 0, "menu swipe back settle must emit nonzero pane damage");
    assert!(swipe_rebuilds.is_empty(), "menu swipe back frames 1..N must rebuild 0 components, got {swipe_rebuilds:?}");

    let mut nb = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    nb.host.set_reduced_motion(false);
    nb.configure_two_workspaces();
    let vp_nb = ctk_scene::Rect::from_size(nb.viewport);
    let nb_settings_rect = nb.snap.bar_presentation(CanvasBarSlot::Settings)
        .and_then(|p| p.layout)
        .map(|l| layer_ui_kit::bounds_to_rect(l.bounds))
        .expect("Paint settings bar rect");
    let nb_name_rect = layer_ui_kit::components::phone_sheet::WorkspaceNameBarState::default()
        .place(layer_ui_kit::bounds_to_rect(nb.layout().clear_area), &layer_ui_kit::CapyTheme::light_default(), &["Sketch", "Paint"]);
    let fade_required = nb_name_rect.union(nb_settings_rect).intersect(vp_nb);
    let fade_allowed = elev.shadow_bounds(fade_required, false).expand(pad).intersect(vp_nb);
    let grid = nb.layout().grid;
    let start = [grid.x + grid.width * 0.5, grid.y + grid.height * 0.5];
    let _ = nb.touch(91, PointerPhase::Down, start, 2);
    let _ = nb.touch(91, PointerPhase::Move, [start[0] - 40.0, start[1]], 16);
    let _ = nb.touch(91, PointerPhase::Move, [start[0] - 10.0, start[1]], 16);
    let _ = nb.touch(91, PointerPhase::Up, [start[0] - 10.0, start[1]], 16);
    nb.now += 800 * MS;
    let _ = nb.frame();
    let wake = nb.host.next_timer_ns().expect("name bar hold timer");
    nb.now = wake + MS;
    let _ = nb.host.tick_timers(nb.now);
    let mut fade_built = nb.frame();
    let mut fade_motion = ctk::CompositorMotionState::default();
    fade_motion.sync_from(&fade_built.motion);
    let mut fade_rebuilds = Vec::new();
    let mut fade_frames = 0usize;
    for _ in 0..6 {
        let was_active = fade_motion.is_active();
        let step = fade_motion.apply_and_step(nb.now + 16 * MS, &mut fade_built.scene);
        let (built, mounted) = crate::tests::capture_mounted_builds(|| nb.frame());
        assert!(!built.scene.full_redraw, "name bar fade frame must not full_redraw");
        fade_rebuilds.extend(mounted);
        let all_dirty: Vec<_> = step.dirty_rects.iter().chain(&built.scene.dirty_rects).copied().collect();
        if was_active {
            fade_frames += 1;
            assert!(!all_dirty.is_empty(), "active name bar fade frame must emit nonzero damage");
            for r in &all_dirty {
                assert!(rect_within(*r, fade_allowed), "name bar fade dirty {r:?} outside bar band {fade_allowed:?}");
            }
            assert_covers_rect(&all_dirty, nb_name_rect, "name bar fade covers name bar");
            assert_covers_rect(&all_dirty, nb_settings_rect, "name bar fade covers settings bar");
        }
    }
    assert!(fade_frames > 0, "name bar fade must emit animated frames");
    assert!(fade_rebuilds.is_empty(), "name bar fade frames 1..N must rebuild 0 components (including SettingsBar), got {fade_rebuilds:?}");

    let mut srch = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    srch.host.set_reduced_motion(false);
    srch.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
    let _ = srch.frame();
    let mut search_rebuilds = Vec::new();
    for _ in 0..6 {
        let (built, mounted) = crate::tests::capture_mounted_builds(|| srch.frame());
        assert!(!built.scene.full_redraw, "phone Search sheet open frame must not full_redraw");
        search_rebuilds.extend(mounted);
    }
    assert!(search_rebuilds.is_empty(), "phone Search sheet frames 1..N must rebuild 0 components, got {search_rebuilds:?}");

    let mut cp = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    cp.host.set_reduced_motion(false);
    cp.apply([UiAction::Invoke { command: CommandId::SelectAll }]);
    cp.apply([UiAction::Invoke { command: CommandId::ShrinkSelection }]);
    let _ = cp.frame();
    let mut cp_rebuilds = Vec::new();
    for _ in 0..6 {
        let (built, mounted) = crate::tests::capture_mounted_builds(|| cp.frame());
        assert!(!built.scene.full_redraw, "phone CanvasPanel open frame must not full_redraw");
        cp_rebuilds.extend(mounted);
    }
    assert!(cp_rebuilds.is_empty(), "phone CanvasPanel frames 1..N must rebuild 0 components, got {cp_rebuilds:?}");
}

#[test]
fn landscape_right_edge_brushes_sheet_grip_title_drag_and_fling() {
    let mut h = PhoneHarness::new(Platform::Android, [844.0, 422.0], 1.0, WorkspacePreset::Painter);
    h.host.set_reduced_motion(false);
    let brushes_tile = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
        .find(|t| t.kind == PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush }))
        .map(|t| t.id).expect("brushes tile");
    h.apply([UiAction::Phone { action: PhoneAction::ActivateTile { id: brushes_tile } }]);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let open_rect = h.host.target_rect(crate::TargetQuery::Drawer).expect("landscape Brushes drawer");

    let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("landscape grip hit");
    let _ = h.tap(PhoneHarness::center(grip));
    h.now += 1_000 * MS;
    let _ = h.frame();
    let expanded_rect = h.host.target_rect(crate::TargetQuery::Drawer).expect("expanded landscape Brushes");
    assert!(expanded_rect.width > open_rect.width + 20.0, "grip tap expands right-edge sheet: open={open_rect:?} expanded={expanded_rect:?}");

    let _ = h.tap(PhoneHarness::center(h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).unwrap()));
    h.now += 1_000 * MS;
    let _ = h.frame();

    let grip_pt = PhoneHarness::center(h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).unwrap());
    let _ = h.touch(61, PointerPhase::Down, grip_pt, 2);
    let _ = h.touch(61, PointerPhase::Move, [grip_pt[0] - 180.0, grip_pt[1]], 16);
    let _ = h.touch(61, PointerPhase::Up, [grip_pt[0] - 240.0, grip_pt[1]], 16);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let dragged_exp = h.host.target_rect(crate::TargetQuery::Drawer).unwrap();
    assert!(dragged_exp.width > open_rect.width + 20.0, "grip drag left reaches expanded stop: {dragged_exp:?}");

    let header_pt = [dragged_exp.x + 80.0, dragged_exp.y + 18.0];
    let _ = h.touch(62, PointerPhase::Down, header_pt, 2);
    let _ = h.touch(62, PointerPhase::Move, [header_pt[0] + 120.0, header_pt[1]], 10);
    let title_close: Vec<_> = h.touch(62, PointerPhase::Up, [header_pt[0] + 420.0, header_pt[1]], 10).into_ui_actions().collect();
    assert!(title_close.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })), "title drag closes landscape sheet: {title_close:?}");

    h.apply(title_close);
    h.apply([UiAction::Phone { action: PhoneAction::ActivateTile { id: brushes_tile } }]);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let fling_pt = PhoneHarness::center(h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).unwrap());
    let _ = h.touch(63, PointerPhase::Down, fling_pt, 2);
    let _ = h.touch(63, PointerPhase::Move, [fling_pt[0] + 60.0, fling_pt[1]], 10);
    let fling: Vec<_> = h.touch(63, PointerPhase::Up, [fling_pt[0] + 240.0, fling_pt[1]], 10).into_ui_actions().collect();
    assert!(fling.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })), "right-edge fling closes landscape sheet: {fling:?}");
}

#[test]
fn edge_slider_rapid_regrab_during_peek_changes_value() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    h.host.set_reduced_motion(false);
    let initial = h.snap.brush.brush.diameter;
    let rest_thumb = PhoneHarness::center(h.part_rect(PhonePart::Slider(0)).expect("resting thumb"));
    let track = h.part_rect(PhonePart::SliderTrack(0)).expect("resting track");
    let _ = h.tap([track.x + track.width * 0.5, track.y + 4.0]);
    h.now += 100 * MS;
    let _ = h.frame();
    let down: Vec<_> = h.touch(71, PointerPhase::Down, rest_thumb, 2).into_ui_actions().collect();
    let mv: Vec<_> = h.touch(71, PointerPhase::Move, [rest_thumb[0], rest_thumb[1] - 50.0], 16).into_ui_actions().collect();
    let up: Vec<_> = h.touch(71, PointerPhase::Up, [rest_thumb[0], rest_thumb[1] - 50.0], 16).into_ui_actions().collect();
    h.apply(down.into_iter().chain(mv).chain(up));
    assert!(h.snap.brush.brush.diameter > initial, "rapid re-grab during peek must adjust value immediately");
}

#[test]
fn phone_pager_early_commit_turn_generation_and_filter_scope_menu() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    h.host.set_reduced_motion(false);
    h.configure_two_workspaces();
    let grid = h.layout().grid;
    let start = [grid.x + grid.width * 0.5, grid.y + grid.height * 0.5];
    let _ = h.touch(81, PointerPhase::Down, start, 2);
    let _ = h.touch(81, PointerPhase::Move, [start[0] - 40.0, start[1]], 16);
    let _ = h.touch(81, PointerPhase::Move, [start[0] - 140.0, start[1]], 16);
    let acts: Vec<_> = h.touch(81, PointerPhase::Up, [start[0] - 140.0, start[1]], 16).into_ui_actions().collect();
    assert!(acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { target, .. } } if target == "paint")));
    let mut committed = (*h.snap).clone();
    Arc::make_mut(&mut committed.layout).workspace_id = Some("paint".into());
    {
        let layout = Arc::make_mut(&mut committed.layout);
        layout.phone.pending_workspace_switch = None;
        layout.phone.last_workspace_switch = Some(layer_ui::PhoneWorkspaceSwitchEvent {
            seq: 1,
            from_index: 0,
            target_index: 1,
            outcome: layer_ui::PhoneWorkspaceSwitchOutcome::Committed,
        });
    }
    h.now += 16 * MS;
    h.host.update_snapshot(Arc::new(committed), h.now);
    let _ = h.frame();
    h.now += 800 * MS;
    let _ = h.frame();
    assert!(h.host.next_timer_ns().is_some(), "name bar hold arms after settled committed switch");

    let mut turned = (*h.snap).clone();
    turned.phone_turn_generation = turned.phone_turn_generation.wrapping_add(1);
    h.host.update_snapshot(Arc::new(turned), h.now + 16 * MS);
    assert!(!h.host.has_active_drag());

    let mut fh = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    fh.apply([UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: "threshold".into() } }]);
    fh.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    let menu_hit = fh.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            fh.host.latest_layout().parts.phone_menu(*hit),
            Some(PhoneMenuPart::FooterAction(layer_ui_kit::components::header::PhoneFooterTarget::Menu(_)))
        ).then_some(*r)
    }).expect("filter menu button in covering sheet footer");
    let down = fh.touch(82, PointerPhase::Down, PhoneHarness::center(menu_hit), 2);
    assert!(down.popup_changed || fh.host.active_menu_popup().is_some(), "tapping footer scope button opens filter scope popup");
    let _ = fh.touch(82, PointerPhase::Up, PhoneHarness::center(menu_hit), 16);
}

#[test]
fn steer7_sliders_gesture_inset_rail_grab_reorder_turn_and_midpoint_slots() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    h.set_insets(ctk::WindowInsets {
        system_gestures: ctk::EdgeInsets { left: 24.0, right: 24.0, ..Default::default() },
        ..Default::default()
    });
    let track_r = h.part_rect(PhonePart::SliderTrack(0)).expect("resting slider track hit under 24px gesture inset");
    let thumb_r = h.part_rect(PhonePart::Slider(0)).expect("resting slider thumb hit under 24px gesture inset");
    let a11y_tree = h.host.build_accessibility_tree();
    let slider_val = |author: &str| a11y_tree.nodes.iter()
        .find(|(_, n)| n.author_id() == Some(author))
        .and_then(|(_, n)| n.value())
        .map(str::to_owned)
        .unwrap_or_default();
    let (v0, v1) = (slider_val("phone-slider-0"), slider_val("phone-slider-1"));
    assert!(v0.ends_with("px") && !v0.contains("pxpx"), "size slider a11y value must not double unit: {v0:?}");
    assert!(v1.ends_with('%') && !v1.contains("%%"), "strength slider a11y value must not double unit: {v1:?}");
    let away = if (track_r.y + 6.0 - (thumb_r.y + thumb_r.height * 0.5)).abs() > thumb_r.height {
        [track_r.x + track_r.width * 0.5, track_r.y + 6.0]
    } else {
        [track_r.x + track_r.width * 0.5, track_r.max_y() - 6.0]
    };
    assert!(!thumb_r.contains(away), "press point is on rail away from thumb");
    let before = h.snap.brush.brush.diameter;
    let d1 = h.touch(31, PointerPhase::Down, away, 2);
    assert!(d1.consumed, "pressing rail away from thumb grabs immediately");
    let m1 = h.touch(31, PointerPhase::Move, [away[0], away[1] - 36.0], 16);
    let u1 = h.touch(31, PointerPhase::Up, [away[0], away[1] - 36.0], 16);
    let drag_acts: Vec<_> = d1.into_ui_actions().chain(m1.into_ui_actions()).chain(u1.into_ui_actions()).collect();
    assert!(drag_acts.iter().any(|a| matches!(a, UiAction::Control { .. })), "dragging after rail press updates brush setting immediately");
    h.apply(drag_acts);
    assert!((h.snap.brush.brush.diameter - before).abs() > 0.01, "rail press + drag changes diameter");

    h.now += 2_000 * MS;
    let _ = h.frame();
    let track2 = h.part_rect(PhonePart::SliderTrack(0)).expect("settled rail");
    let thumb2 = h.part_rect(PhonePart::Slider(0)).expect("settled thumb");
    let away2 = if (track2.y + 6.0 - (thumb2.y + thumb2.height * 0.5)).abs() > thumb2.height {
        [track2.x + track2.width * 0.5, track2.y + 6.0]
    } else {
        [track2.x + track2.width * 0.5, track2.max_y() - 6.0]
    };
    let diam_before_tap = h.snap.brush.brush.diameter;
    let td = h.touch(32, PointerPhase::Down, away2, 2);
    let tu = h.touch(32, PointerPhase::Up, away2, 16);
    h.apply(td.into_ui_actions().chain(tu.into_ui_actions()));
    assert!((h.snap.brush.brush.diameter - diam_before_tap).abs() > 0.01, "a parked rail tap away from the knob moves it there");
    assert!(h.host.next_timer_ns().is_none(), "stationary rail tap keeps rail open without a timer");
    assert!(h.frame().panels.requested_toolbar_stamp, "stationary rail tap keeps preview card open");

    let mut rh = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    let t0_id = rh.snap.phone_bar.as_deref().unwrap().tiles[0].id;
    let t0 = rh.part_rect(PhonePart::Tile(t0_id)).expect("tile 0");
    let t1_id = rh.snap.phone_bar.as_deref().unwrap().tiles[1].id;
    let t1 = rh.part_rect(PhonePart::Tile(t1_id)).expect("tile 1");
    let _ = rh.touch(40, PointerPhase::Down, PhoneHarness::center(t0), 2);
    rh.now += ctk::LONG_PRESS_NS + MS;
    let _ = rh.host.tick_timers(rh.now);
    let leading_half = [t1.x + t1.width * 0.25, t1.y + t1.height * 0.5];
    let _ = rh.touch(40, PointerPhase::Move, leading_half, 16);
    let drop_lead = rh.touch(40, PointerPhase::Up, leading_half, 16);
    assert!(
        drop_lead.ui_actions().all(|a| !matches!(a, UiAction::Phone { action: PhoneAction::MoveTool { .. } })),
        "dropping tile 0 on tile 1 leading half leaves order unchanged"
    );

    let _ = rh.touch(41, PointerPhase::Down, PhoneHarness::center(t0), 2);
    rh.now += ctk::LONG_PRESS_NS + MS;
    let _ = rh.host.tick_timers(rh.now);
    let trailing_half = [t1.x + t1.width * 0.75, t1.y + t1.height * 0.5];
    let _ = rh.touch(41, PointerPhase::Move, trailing_half, 16);
    let drop_trail = rh.touch(41, PointerPhase::Up, trailing_half, 16);
    assert!(
        drop_trail.ui_actions().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MoveTool { tile, .. } } if *tile == t0_id)),
        "dropping tile 0 on tile 1 trailing half emits MoveTool"
    );

    let _ = rh.touch(42, PointerPhase::Down, PhoneHarness::center(t0), 2);
    rh.now += ctk::LONG_PRESS_NS + MS;
    let _ = rh.host.tick_timers(rh.now);
    let _ = rh.touch(42, PointerPhase::Move, trailing_half, 16);
    let mut turned = (*rh.snap).clone();
    turned.phone_turn_generation = turned.phone_turn_generation.wrapping_add(1);
    rh.host.update_snapshot(Arc::new(turned), rh.now + 8 * MS);
    let _ = rh.frame();
    let drop_after_turn = rh.touch(42, PointerPhase::Up, trailing_half, 16);
    assert!(
        drop_after_turn.ui_actions().all(|a| !matches!(a, UiAction::Phone { action: PhoneAction::MoveTool { .. } })),
        "180 degree same-size turn cancels active tile reorder cleanly"
    );
}

#[test]
fn steer7_insert_tools_landscape_form_editor_insets_and_split_window_pills() {
    let mut it = PhoneHarness::new(Platform::Android, [844.0, 390.0], 1.0, WorkspacePreset::Illustrator);
    assert!(it.snap.phone_bar.as_deref().unwrap().tiles.len() >= 7);
    it.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }]);
    let built_it = it.frame();
    let tree_it = it.host.build_accessibility_tree();
    let has_search_or_choice = tree_it.nodes.iter().any(|(_, n)| {
        matches!(n.role(), accesskit::Role::Search | accesskit::Role::TextInput | accesskit::Role::CheckBox | accesskit::Role::Button)
            && n.bounds().is_some_and(|b| b.y0 >= 60.0 && b.y1 <= 390.0)
    });
    assert!(has_search_or_choice, "Insert Tools at 844x390 landscape renders form search and choices");
    assert!(
        built_it.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::GlassPanel { .. })),
        "Insert Tools at 844x390 renders grid preview alongside form"
    );

    let mut ed = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    ed.set_insets(ctk::WindowInsets {
        system_gestures: ctk::EdgeInsets { left: 24.0, right: 24.0, ..Default::default() },
        ..Default::default()
    });
    ed.apply([UiAction::OpenSettings { page: layer_ui::SettingsPage::Appearance }]);
    let pres = crate::overlays::presentation(Some(&ed.snap), ed.host.resolved_layout(), ed.viewport, layer_ui::DialogRole::Editor);
    match pres {
        layer_ui::DialogPresentation::Page(b) | layer_ui::DialogPresentation::CanvasPanel(b) => {
            assert!(b.x >= 24.0 - 0.5, "phone editor page honours left 24px gesture inset: {b:?}");
            assert!(b.x + b.width <= 390.0 - 24.0 + 0.5, "phone editor page honours right 24px gesture inset: {b:?}");
        }
        other => panic!("expected phone page presentation, got {other:?}"),
    }

    let mut split = PhoneHarness::new(Platform::Gtk, [400.0, 844.0], 1.0, WorkspacePreset::Painter);
    let order = ctk::WindowControlOrder::from_decoration_layout("close:minimize,maximize").unwrap();
    split.host.set_window_control_order(order);
    split.settle();
    let layout = split.layout();
    assert!(layout.window_pills[0].is_some() && layout.window_pills[1].is_some(), "split order renders both left and right pills: {:?}", layout.window_pills);
    let close_r = split.part_rect(PhonePart::WindowControl(ctk::WindowControlButton::Close)).expect("Close hit");
    let min_r = split.part_rect(PhonePart::WindowControl(ctk::WindowControlButton::Minimize)).expect("Minimize hit");
    let max_r = split.part_rect(PhonePart::WindowControl(ctk::WindowControlButton::Maximize)).expect("Maximize hit");
    assert!(close_r.max_x() < min_r.x && min_r.max_x() <= max_r.x + 1.0, "controls split across left and right pills");
}

#[test]
fn steer7_landscape_filter_footer_expand_popup_cancels_pager_and_tablet_inset() {
    let mut fh = PhoneHarness::new(Platform::Android, [1280.0, 340.0], 1.0, WorkspacePreset::Illustrator);
    fh.apply([UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: "threshold".into() } }]);
    fh.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    let has_footer_open = fh.host.latest_layout().hits.iter().any(|(_, hit)| {
        matches!(fh.host.latest_layout().parts.phone_menu(*hit), Some(PhoneMenuPart::FooterAction(_)))
    });
    assert!(
        !has_footer_open,
        "uncovered open-stop landscape Menu leaves filter bar on canvas: bar={:?} open={:?}",
        fh.snap.bar_presentation(CanvasBarSlot::Settings).and_then(|p| p.layout),
        fh.layout().sheet_layout(false).open,
    );
    let grip = fh.menu_part_rect(PhoneMenuPart::Grip).expect("landscape Menu grip");
    let _ = fh.tap(PhoneHarness::center(grip));
    fh.now += 600 * MS;
    let _ = fh.frame();
    let footer_targets: Vec<_> = fh.host.latest_layout().hits.iter().filter_map(|(_, hit)| match fh.host.latest_layout().parts.phone_menu(*hit) {
        Some(PhoneMenuPart::FooterAction(t)) => Some(t),
        _ => None,
    }).collect();
    assert!(
        footer_targets.iter().any(|t| matches!(t, layer_ui_kit::components::header::PhoneFooterTarget::Segment { group: "filter-scope", .. }))
            && footer_targets.iter().any(|t| matches!(t, layer_ui_kit::components::header::PhoneFooterTarget::Segment { group: "filter-cancel", .. }))
            && footer_targets.iter().any(|t| matches!(t, layer_ui_kit::components::header::PhoneFooterTarget::Segment { group: "filter-apply", .. })),
        "expanding landscape Menu over filter bar mounts scope and completion in sheet footer: {footer_targets:?}"
    );

    let mut ph = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    ph.configure_two_workspaces();
    let grid = ph.layout().grid;
    let start = [grid.x + grid.width * 0.5, grid.y + grid.height * 0.5];
    let _ = ph.touch(51, PointerPhase::Down, start, 2);
    let _ = ph.touch(51, PointerPhase::Move, [start[0] - 48.0, start[1]], 16);
    assert!(ph.host.has_active_drag(), "workspace pager swipe is held");
    let t0_id = ph.snap.phone_bar.as_deref().unwrap().tiles[0].id;
    ph.host.set_focused_a11y_node_keyboard(Some(PhonePart::Tile(t0_id).node()));
    let _ = ph.frame();
    ph.now += 4 * MS;
    let _ = ph.host.key_press(
        &KeyPress { keysym: ctk::text_edit::KEYSYM_MENU, utf8: String::new(), modifiers: KeyModifiers::default() },
        KeyPhase::Down(None),
        ph.now,
    );
    assert!(ph.host.active_menu_popup().is_some(), "context popup opened");
    let release = ph.touch(51, PointerPhase::Up, [start[0] - 200.0, start[1]], 16);
    assert!(
        release.ui_actions().all(|a| !matches!(a, UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { .. } })),
        "opening popup cancels held pager swipe and prevents workspace switch"
    );

    let tablet_vp = [1024.0, 768.0];
    let mut tab_session = test_session_with_preset(Platform::Android, [1024, 768], WorkspacePreset::Illustrator);
    let mut tab_snap = apply_host_measurements(&mut tab_session, tablet_vp, 1.0, 1);
    let mut tab_host = WorkspaceHost::with_platform(Platform::Android);
    tab_host.set_accessibility_active(true);
    let mut chrome = ctk::WindowChromeState::from_flags(false, false, Default::default(), Default::default());
    chrome.insets = ctk::WindowInsets {
        safe_area: ctk::EdgeInsets { top: 28.0, ..Default::default() },
        system_bars: ctk::EdgeInsets { top: 28.0, ..Default::default() },
        system_bars_visible: true,
        ..Default::default()
    };
    tab_host.set_window_chrome(chrome);
    tab_host.update_snapshot(tab_snap.clone(), 0);
    let before_built = tab_host.build_scene(tablet_vp, 1.0, Some(false), 16 * MS);
    let measure_h = before_built.actions.iter().find_map(|a| match a {
        UiAction::MeasureHeader { height, .. } => Some(*height),
        _ => None,
    }).expect("MeasureHeader emitted for 28px status bar");
    let geom = tab_host.latest_layout().header_geometry.as_ref().expect("tablet header geometry");
    assert_eq!(measure_h, layer_ui_kit::components::header::header_measured_height(geom, chrome));
    assert!(measure_h >= geom.size.height() + 28.0 - 0.5);
    for a in before_built.actions { tab_session.dispatch(a).unwrap(); }
    tab_snap = snap_from(&mut tab_session, Some(&tab_snap), 3);
    tab_host.update_snapshot(tab_snap, 32 * MS);
    let _ = tab_host.build_scene(tablet_vp, 1.0, Some(false), 48 * MS);
    let res = tab_host.resolved_layout().expect("resolved tablet layout");
    assert!(res.phone.is_none());
    for g in &res.groups {
        assert!(g.bounds.y >= measure_h - 0.5, "dock group {:?} overlaps shifted tablet header (h={measure_h})", g.bounds);
    }
}

#[test]
fn steer7_unanchored_brush_settings_one_finger_drag_and_android_back_without_scrub() {
    let mut dt_session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
    dt_session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    let dt_snap = apply_host_measurements(&mut dt_session, [1440.0, 900.0], 1.0, 1);
    assert!(dt_snap.brush_settings.as_ref().is_some_and(|v| !v.phone && !v.anchored));
    assert_eq!(crate::phone::active_sheet_in(&dt_snap), None, "desktop unanchored brush settings is not a phone sheet");

    let mut ofd = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    let mut ofd_id = ofd.snap.phone_bar.as_deref().unwrap().tiles.iter()
        .find(|t| t.kind == PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::OneFingerDrag }))
        .map(|t| t.id);
    if ofd_id.is_none() {
        let mut ws = ofd.session.state().workspace.clone();
        let mut grid = ws.layout.effective_phone_grid(WorkspacePreset::Illustrator).into_owned();
        let next_id = grid.tiles.iter().map(|t| t.id).max().unwrap_or(0) + 1;
        grid.tiles.push(layer_ui::PhoneGridTile {
            id: next_id,
            kind: PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::OneFingerDrag }),
        });
        ws.layout.phone_grid = Some(grid);
        ofd.apply([UiAction::RestoreWorkspace { workspace: Box::new(ws) }]);
        ofd_id = Some(next_id);
    }
    let ofd_id = ofd_id.expect("OneFingerDrag phone tile");
    let ofd_r = ofd.part_rect(PhonePart::Tile(ofd_id)).expect("OneFingerDrag rect");
    let tap_acts = ofd.tap(PhoneHarness::center(ofd_r));
    assert!(ofd.host.active_menu_popup().is_none(), "OneFingerDrag tap does not open desktop popover");
    let ofd_act = ofd.snap.controls.wrap_action(layer_ui::ControlSurface::PhoneGrid, UiAction::Phone { action: PhoneAction::ActivateTile { id: ofd_id } }).unwrap();
    assert!(
        tap_acts.contains(&ofd_act),
        "OneFingerDrag tap routes through ControlInput: {tap_acts:?}"
    );
    ofd.apply(tap_acts);
    assert_eq!(ofd.snap.layout.phone.menu_navigation.current().page, Some(layer_ui::MenuPageId::OneFingerDrag));

    ofd.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
    assert_eq!(ofd.snap.layout.phone.menu_navigation.current().page, None);
    let node = PhonePart::Tile(ofd_id).node();
    ofd.host.set_focused_a11y_node_keyboard(Some(node));
    let _ = ofd.frame();
    let enter = ofd.host.key_press(
        &KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: "\r".into(), modifiers: KeyModifiers::default() },
        KeyPhase::Down(None),
        ofd.now + 10 * MS,
    );
    let key_acts: Vec<_> = enter.into_ui_actions().collect();
    let ofd_act_after = ofd.snap.controls.wrap_action(layer_ui::ControlSurface::PhoneGrid, UiAction::Phone { action: PhoneAction::ActivateTile { id: ofd_id } }).unwrap();
    assert!(key_acts.contains(&ofd_act_after));
    ofd.apply(key_acts);
    assert_eq!(ofd.snap.layout.phone.menu_navigation.current().page, Some(layer_ui::MenuPageId::OneFingerDrag));

    let mut back = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    back.host.set_reduced_motion(false);
    back.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    let dismiss = back.host.handle_back_gesture(BackGesture::Committed, back.now + 10 * MS);
    assert!(
        dismiss.ui_actions().all(|a| !matches!(a, UiAction::Gallery { action: GalleryAction::OpenScreen })),
        "Android Back dismisses open sheet before navigating to gallery"
    );
    back.apply(dismiss.into_ui_actions());
    let t_go = back.now + 20 * MS;
    let go_gallery = back.host.handle_back_gesture(BackGesture::Committed, t_go);
    assert!(
        go_gallery.ui_actions().any(|a| matches!(a, UiAction::Gallery { action: GalleryAction::OpenScreen })),
        "Android 12/13 Back without prior scrub navigates editor to gallery"
    );
    let motion = layer_ui_kit::CAPY_METRICS.motion.shared_element();
    assert!(
        back.host.screen_switch().sample(t_go + 16 * MS, motion).active,
        "Android 12/13 Back without prior scrub starts close transition animation"
    );
}

#[test]
fn steer7_iphone_short_fast_pager_flick_commits_next_workspace() {
    let mut h = PhoneHarness::new(Platform::Ios, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    h.host.set_reduced_motion(false);
    h.configure_two_workspaces();
    let grid = h.layout().grid;
    let start = [grid.x + grid.width * 0.5, grid.y + grid.height * 0.5];
    let _ = h.touch(61, PointerPhase::Down, start, 2);
    let _ = h.touch(61, PointerPhase::Move, [start[0] - 18.0, start[1]], 16);
    let _ = h.touch(61, PointerPhase::Move, [start[0] - 40.0, start[1]], 16);
    let _ = h.touch(61, PointerPhase::Move, [start[0] - 60.0, start[1]], 16);
    let up = h.touch(61, PointerPhase::Up, [start[0] - 60.0, start[1]], 8);
    assert!(
        up.ui_actions().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { target, .. } } if target == "paint")),
        "60px drag released above workspace_pager_fling (300 px/s) commits next workspace: {:?}",
        up.ui_actions().collect::<Vec<_>>()
    );
}

#[test]
fn steer8_search_monotonic_open_fixed_scrim_ime_preedit_and_window_notice() {
    let _font_lock = crate::tests::lock_font_epoch();
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    h.host.set_reduced_motion(false);
    let layout = h.layout();
    let policy = layout.sheet_policy(layer_ui::PhoneSheetKind::CommandSearch, None, false);
    let theme = layer_ui_kit::CapyTheme::light_default();
    let (v0, _) = layer_ui_kit::components::phone_sheet::EdgeSheetSample::live_offset(layout.viewport, &policy, 0.0, &theme);
    let (v390, _) = layer_ui_kit::components::phone_sheet::EdgeSheetSample::live_offset(layout.viewport, &policy, 390.0, &theme);
    let (v391, _) = layer_ui_kit::components::phone_sheet::EdgeSheetSample::live_offset(layout.viewport, &policy, 391.0, &theme);
    assert!(v0.is_empty(), "Search at travel 0 must be completely offscreen, got {v0:?}");
    assert!(v391.y < v390.y && (v390.y - v391.y).abs() < 3.0, "Search open top monotonic at 390->391: {v390:?} -> {v391:?}");

    h.session.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    h.publish();
    let search_size = [policy.layout.expanded.width, policy.layout.expanded.height];
    let mut tops = Vec::new();
    for _ in 0..8 {
        let built = h.frame();
        if let Some(r) = sheet_glass_rect(&built, search_size) {
            tops.push(r.y);
        }
    }
    assert!(tops.len() >= 4, "Search open emitted glass rects: {tops:?}");
    for pair in tops.windows(2) {
        assert!(pair[1] <= pair[0] + 0.5, "Search open moved backward/jumped: {tops:?}");
    }

    let mut scrim = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    scrim.host.set_reduced_motion(false);
    scrim.session.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    scrim.publish();
    let _ = scrim.frame();
    let tap_scrim = scrim.tap([190.0, 150.0]);
    assert!(
        tap_scrim.iter().any(|a| matches!(a, UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Close })),
        "tapping (190, 150) while Search sheet is opening hits fixed scrim and closes Search: {tap_scrim:?}"
    );
    let mut scrim_paint = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    scrim_paint.host.set_reduced_motion(false);
    scrim_paint.session.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    scrim_paint.publish();
    let _ = scrim_paint.frame();
    let below_grid_y = scrim_paint.layout().grid.y + scrim_paint.layout().grid.height + 24.0;
    let tap_scrim_paint = scrim_paint.tap([190.0, below_grid_y]);
    assert!(
        tap_scrim_paint.iter().any(|a| matches!(a, UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Close })),
        "tapping below Paint grid while Search sheet is opening hits fixed scrim and closes Search: {tap_scrim_paint:?}"
    );

    let mut ime = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    ime.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
    ime.host.set_focused_a11y_node_keyboard(Some(crate::a11y::COMMAND_SEARCH_NODE_ID));
    let _ = ime.frame();
    let _ = ime.host.ime_event(
        &ctk::ImeEvent { preedit: Some("x".into()), preedit_cursor: Some((1, 1)), ..ctk::ImeEvent::default() },
        ime.now + MS,
    );
    let b1 = ime.frame();
    assert!(text_runs(&b1).iter().any(|t| t.contains('x')), "IME preedit 'x' painted: {:?}", text_runs(&b1));
    let _ = ime.host.ime_event(
        &ctk::ImeEvent { preedit: Some("xy".into()), preedit_cursor: Some((2, 2)), ..ctk::ImeEvent::default() },
        ime.now + 2 * MS,
    );
    let b2 = ime.frame();
    assert!(text_runs(&b2).iter().any(|t| t.contains("xy")), "IME preedit 'xy' painted without commit: {:?}", text_runs(&b2));

    let mut wn = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    wn.host.set_reduced_motion(false);
    let mut with_notice = (*wn.snap).clone();
    Arc::make_mut(&mut with_notice.host).notice = Some(layer_ui::Notice {
        id: 7,
        name: "Saved".into(),
        text: "Saved".into(),
        actions: Vec::new(),
    });
    wn.snap = Arc::new(with_notice);
    wn.host.update_snapshot(wn.snap.clone(), wn.now);
    let _ = wn.frame();
    wn.now += 500 * MS;
    let _ = wn.frame();
    wn.session.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    wn.publish();
    let mut with_notice = (*wn.snap).clone();
    Arc::make_mut(&mut with_notice.host).notice = Some(layer_ui::Notice {
        id: 7,
        name: "Saved".into(),
        text: "Saved".into(),
        actions: Vec::new(),
    });
    wn.snap = Arc::new(with_notice);
    wn.host.update_snapshot(wn.snap.clone(), wn.now);
    let _ = wn.frame();
    let mut notice_rebuilds = Vec::new();
    for _ in 0..6 {
        let (built, mounted) = crate::tests::capture_mounted_builds(|| wn.frame());
        assert!(!built.scene.full_redraw, "Search open with window notice must not full_redraw");
        notice_rebuilds.extend(mounted);
    }
    assert!(
        !notice_rebuilds.contains(&crate::hit::ComponentKey::Popups)
            && !notice_rebuilds.contains(&crate::hit::ComponentKey::Canvas)
            && !notice_rebuilds.contains(&crate::hit::ComponentKey::Phone),
        "Search open with window notice must stay retained (0 Popups/Canvas/Phone rebuilds), got {notice_rebuilds:?}"
    );
    wn.now += 300 * MS;
    let _ = wn.frame();
    wn.session.dispatch(UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Close }).unwrap();
    wn.publish();
    let mut with_notice_close = (*wn.snap).clone();
    Arc::make_mut(&mut with_notice_close.host).notice = Some(layer_ui::Notice {
        id: 7,
        name: "Saved".into(),
        text: "Saved".into(),
        actions: Vec::new(),
    });
    wn.snap = Arc::new(with_notice_close);
    wn.host.update_snapshot(wn.snap.clone(), wn.now);
    let _ = wn.frame();
    let mut close_notice_rebuilds = Vec::new();
    for _ in 0..6 {
        let (built, mounted) = crate::tests::capture_mounted_builds(|| wn.frame());
        assert!(!built.scene.full_redraw, "Search close with window notice must not full_redraw");
        close_notice_rebuilds.extend(mounted);
    }
    assert!(
        close_notice_rebuilds.is_empty(),
        "Search close with settled window notice rebuilds 0 components total, got {close_notice_rebuilds:?}"
    );
}

#[test]
fn steer8_threshold_menu_grip_hold_above_open_keeps_footer_anchored() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    h.host.set_reduced_motion(false);
    h.apply([UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: "threshold".into() } }]);
    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    h.now += 1_000 * MS;
    let _ = h.frame();

    let grip = h.menu_part_rect(PhoneMenuPart::Grip).expect("Menu grip hit");
    let start = PhoneHarness::center(grip);
    let _ = h.touch(31, PointerPhase::Down, start, 2);
    let _ = h.touch(31, PointerPhase::Move, [start[0], start[1] - 24.0], 16);
    let _ = h.frame();

    let footer_rects: Vec<_> = h.host.latest_layout().hits.iter().filter_map(|(rect, hit)| {
        match h.host.latest_layout().parts.phone_menu(*hit) {
            Some(PhoneMenuPart::FooterAction(t)) => Some((t, *rect)),
            _ => None,
        }
    }).collect();
    assert!(
        footer_rects.iter().any(|(t, _)| matches!(
            t,
            layer_ui_kit::components::header::PhoneFooterTarget::Menu(_)
                | layer_ui_kit::components::header::PhoneFooterTarget::Segment { group: "filter-scope", .. }
        ))
            && footer_rects.iter().any(|(t, _)| matches!(t, layer_ui_kit::components::header::PhoneFooterTarget::Segment { group: "filter-cancel", .. }))
            && footer_rects.iter().any(|(t, _)| matches!(t, layer_ui_kit::components::header::PhoneFooterTarget::Segment { group: "filter-apply", .. })),
        "Menu grip hold above open mounts scope, Cancel, Apply in footer: {footer_rects:?}"
    );
    for (target, rect) in &footer_rects {
        assert!(
            rect.y >= 0.0 && rect.max_y() <= 844.0,
            "footer control {target:?} pushed outside viewport 0..844: {rect:?}"
        );
    }
}

#[test]
fn steer8_back_shares_escape_chain_for_recovery_popup_and_text_input() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    let mut gal_snap = (*h.snap).clone();
    Arc::make_mut(&mut gal_snap.gallery).screen = ScreenMode::Gallery;
    h.snap = Arc::new(gal_snap);
    h.host.update_snapshot(h.snap.clone(), h.now);
    let _ = h.frame();
    h.now += 500 * MS;
    let _ = h.frame();
    assert!(h.host.is_gallery_settled(), "harness settled at idle gallery root");
    h.host.set_focused_a11y_node_keyboard(None);
    let prompt = Arc::new(layer_ui_kit::components::header::overlays::RecoveryPrompt {
        serial: 7,
        offer: layer_ui_kit::components::header::overlays::RecoveryOffer::SetAside,
    });
    h.host.set_session_recovery(Some(prompt));
    let _ = h.frame();
    assert!(h.host.back_navigable(), "recovery prompt at idle gallery root is back_navigable");
    let rec_back = h.host.handle_back_gesture(BackGesture::Committed, h.now + 10 * MS);
    assert!(rec_back.consumed, "Back consumes unfocused session recovery prompt at gallery root");
    assert!(
        rec_back.ops.iter().any(|op| matches!(
            op,
            AppOutputOp::Action(crate::panels::SessionCommand::SessionRecovery(7, layer_ui::RestoreChoice::Later))
        )),
        "Back dismisses recovery prompt with Later: {:?}",
        rec_back.ops
    );

    h.host.set_session_recovery(None);
    let _ = h.frame();
    let idle_back = h.host.handle_back_gesture(BackGesture::Committed, h.now + 20 * MS);
    assert!(!idle_back.consumed && idle_back.ops.is_empty(), "idle gallery root Back is unhandled");

    let mut ed = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    let t0_id = ed.snap.phone_bar.as_deref().unwrap().tiles[0].id;
    ed.host.set_focused_a11y_node_keyboard(Some(PhonePart::Tile(t0_id).node()));
    let _ = ed.frame();
    let _ = ed.host.key_press(
        &KeyPress { keysym: ctk::text_edit::KEYSYM_MENU, utf8: String::new(), modifiers: KeyModifiers::default() },
        KeyPhase::Down(None),
        ed.now + 5 * MS,
    );
    assert!(ed.host.active_menu_popup().is_some(), "context popup open");
    let pop_back = ed.host.handle_back_gesture(BackGesture::Committed, ed.now + 10 * MS);
    assert!(pop_back.consumed, "Back closes open popup");
    assert!(ed.host.active_menu_popup().is_none(), "popup closed after Back");
    assert!(pop_back.ui_actions().all(|a| !matches!(a, UiAction::Gallery { action: GalleryAction::OpenScreen })));

    ed.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
    ed.host.set_focused_a11y_node_keyboard(Some(crate::a11y::COMMAND_SEARCH_NODE_ID));
    let _ = ed.frame();
    let text_back = ed.host.handle_back_gesture(BackGesture::Committed, ed.now + 20 * MS);
    assert!(text_back.consumed, "Back dismisses focused search text field");
    assert!(
        text_back.ui_actions().any(|a| matches!(a, UiAction::CommandSearch { .. })),
        "Back dispatches CommandSearch dismiss: {:?}",
        text_back.ui_actions().collect::<Vec<_>>()
    );
    assert!(text_back.ui_actions().all(|a| !matches!(a, UiAction::Gallery { action: GalleryAction::OpenScreen })));
}

#[test]
fn steer8_settings_bar_compositor_opacity_fades_during_name_fade() {
    let mut nb = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    nb.host.set_reduced_motion(false);
    nb.configure_two_workspaces();
    let bar_rect = nb.snap.bar_presentation(CanvasBarSlot::Settings)
        .and_then(|p| p.layout)
        .map(|l| layer_ui_kit::bounds_to_rect(l.bounds))
        .expect("Paint settings bar rect");
    let grid = nb.layout().grid;
    let start = [grid.x + grid.width * 0.5, grid.y + grid.height * 0.5];
    let _ = nb.touch(93, PointerPhase::Down, start, 2);
    let _ = nb.touch(93, PointerPhase::Move, [start[0] - 40.0, start[1]], 16);
    let _ = nb.touch(93, PointerPhase::Move, [start[0] - 10.0, start[1]], 16);
    let _ = nb.touch(93, PointerPhase::Up, [start[0] - 10.0, start[1]], 16);
    nb.now += 800 * MS;
    let _ = nb.frame();
    let wake = nb.host.next_timer_ns().expect("name bar hold timer");
    nb.now = wake + MS;
    let _ = nb.host.tick_timers(nb.now);
    let mut fade_built = nb.frame();
    let settings_effect = fade_built.motion.declared_opacities().iter()
        .find(|o| o.key == ctk::hash_key("phone-settings-bar-name-fade"))
        .map(|o| o.effect)
        .expect("SettingsBar compositor opacity fade");
    let _ = bar_rect;
    let mut comp = ctk::CompositorMotionState::default();
    comp.sync_from(&fade_built.motion);
    let mut samples = Vec::new();
    for dt_ms in [4u64, 40, 100, 260] {
        let _ = comp.apply_and_step(wake + dt_ms * MS, &mut fade_built.scene);
        samples.push(fade_built.scene.effects.effective_opacity(settings_effect));
    }
    assert!(samples[0] < 0.2, "SettingsBar starts faded out at start of name fade: {samples:?}");
    assert!(*samples.last().unwrap() > 0.8, "SettingsBar fades in via compositor alone: {samples:?}");
    for pair in samples.windows(2) {
        assert!(pair[1] >= pair[0] - 0.01, "SettingsBar opacity monotonic during compositor fade: {samples:?}");
    }
}

#[test]
fn steer8_slider_cancel_vacant_reorder_append_and_popup_touch_cancel_clear() {
    let mut sl = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    let thumb = sl.part_rect(PhonePart::Slider(0)).expect("size slider thumb");
    let pt = PhoneHarness::center(thumb);
    let _ = sl.touch(41, PointerPhase::Down, pt, 2);
    let cancel_out = sl.touch(41, PointerPhase::Cancel, pt, 8);
    let cancel_actions: Vec<_> = cancel_out.into_ui_actions().collect();
    let saw_cancel = cancel_actions.iter().any(|a| matches!(
        a,
        UiAction::Control { input: layer_ui::ControlInput::Cancel { .. } }
    ));
    let saw_up = cancel_actions.iter().any(|a| matches!(
        a,
        UiAction::Control { input: layer_ui::ControlInput::Up { .. } }
    ));
    assert!(saw_cancel && !saw_up, "thumb press then Cancel before slop emits Cancel with origin value and never Up: {cancel_actions:?}");

    let mut ro = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    let mut ws = ro.session.state().workspace.clone();
    let mut grid_cfg = ws.layout.effective_phone_grid(WorkspacePreset::Illustrator).into_owned();
    let mut next_id = grid_cfg.tiles.iter().map(|t| t.id).max().unwrap_or(0) + 1;
    let extra = [
        ToolbarControl::Command { command: CommandId::Select },
        ToolbarControl::Command { command: CommandId::Undo },
        ToolbarControl::Command { command: CommandId::Redo },
        ToolbarControl::Panel { panel: Panel::Layers },
        ToolbarControl::Panel { panel: Panel::Color },
        ToolbarControl::Panel { panel: Panel::Brushes },
        ToolbarControl::Panel { panel: Panel::Navigator },
    ];
    for ctrl in extra {
        if grid_cfg.tiles.len() >= 11 { break; }
        if !grid_cfg.tiles.iter().any(|t| t.kind == PhoneTileKind::Control(ctrl)) {
            grid_cfg.tiles.push(layer_ui::PhoneGridTile { id: next_id, kind: PhoneTileKind::Control(ctrl) });
            next_id += 1;
        }
    }
    while grid_cfg.tiles.len() > 11 {
        if let Some(pos) = grid_cfg.tiles.iter().rposition(|t| t.kind != PhoneTileKind::Menu) {
            grid_cfg.tiles.remove(pos);
        } else { break; }
    }
    assert_eq!(grid_cfg.tiles.len(), 11, "test grid has 11 tiles in 6x2 grid");
    ws.layout.phone_grid = Some(grid_cfg);
    ro.apply([UiAction::RestoreWorkspace { workspace: Box::new(ws) }]);
    let tiles = ro.snap.phone_bar.as_deref().unwrap().tiles.clone();
    let (t0, t1) = (tiles[0].id, tiles[1].id);
    let r0 = ro.part_rect(PhonePart::Tile(t0)).unwrap();
    let r1 = ro.part_rect(PhonePart::Tile(t1)).unwrap();
    let (_, _, _, _, empty) = ro.layout().grid_for_count(11);
    let vacant = layer_ui_kit::bounds_to_rect(empty[0]);

    let _ = ro.touch(52, PointerPhase::Down, PhoneHarness::center(r0), 2);
    let _ = ro.host.tick_timers(ro.now + 700 * MS);
    let _ = ro.touch(52, PointerPhase::Move, [r1.x + r1.width * 0.25, r1.y + r1.height * 0.5], 16);
    let stay = ro.touch(52, PointerPhase::Up, [r1.x + r1.width * 0.25, r1.y + r1.height * 0.5], 16);
    assert!(stay.ui_actions().all(|a| !matches!(a, UiAction::Phone { action: PhoneAction::MoveTool { .. } })), "leading half of tile 1 keeps slot 0");

    let _ = ro.touch(53, PointerPhase::Down, PhoneHarness::center(r0), 2);
    let _ = ro.host.tick_timers(ro.now + 700 * MS);
    let _ = ro.touch(53, PointerPhase::Move, PhoneHarness::center(vacant), 16);
    let append = ro.touch(53, PointerPhase::Up, PhoneHarness::center(vacant), 16);
    assert!(
        append.ui_actions().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MoveTool { tile, before: None, .. } } if *tile == t0)),
        "moving tile 0 to vacant last cell appends it: {:?}",
        append.ui_actions().collect::<Vec<_>>()
    );

    let mut pp = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    pp.configure_two_workspaces();
    let grid = pp.layout().grid;
    let start = [grid.x + grid.width * 0.5, grid.y + grid.height * 0.5];
    let _ = pp.touch(61, PointerPhase::Down, start, 2);
    let _ = pp.touch(61, PointerPhase::Move, [start[0] - 48.0, start[1]], 16);
    let first_tile = pp.snap.phone_bar.as_deref().unwrap().tiles[0].id;
    pp.host.set_focused_a11y_node_keyboard(Some(PhonePart::Tile(first_tile).node()));
    let _ = pp.frame();
    let _ = pp.host.key_press(
        &KeyPress { keysym: ctk::text_edit::KEYSYM_MENU, utf8: String::new(), modifiers: KeyModifiers::default() },
        KeyPhase::Down(None),
        pp.now + 4 * MS,
    );
    assert!(pp.host.active_menu_popup().is_some());
    let _ = pp.host.key_press(
        &KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() },
        KeyPhase::Down(None),
        pp.now + 8 * MS,
    );
    assert!(pp.host.active_menu_popup().is_none(), "popup dismissed");
    let sz_r = pp.part_rect(PhonePart::Slider(0)).expect("size thumb");
    let sz_pt = PhoneHarness::center(sz_r);
    let _ = pp.touch(62, PointerPhase::Down, sz_pt, 4);
    let _ = pp.touch(62, PointerPhase::Move, [sz_pt[0], sz_pt[1] - 30.0], 16);
    pp.publish();
    let move2 = pp.touch(62, PointerPhase::Move, [sz_pt[0], sz_pt[1] - 60.0], 16);
    assert!(
        move2.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Move { .. } })),
        "Size drag stays captured after snapshot publish following popup dismissal: {:?}",
        move2.ui_actions().collect::<Vec<_>>()
    );
}

#[test]
fn steer8_landscape_insert_tools_and_editor_pages_cover_full_page_and_damage() {
    let vp = [868.6, 411.4];
    let full = ctk_scene::Rect::from_size(vp);
    let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Illustrator);
    h.host.set_reduced_motion(false);
    let color_id = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
        .find(|t| t.kind == PhoneTileKind::Control(ToolbarControl::Panel { panel: Panel::Color }))
        .or_else(|| h.snap.phone_bar.as_deref().unwrap().tiles.first())
        .map(|t| t.id).expect("anchor tile");
    h.session.dispatch(UiAction::Phone { action: PhoneAction::InsertTools { before: Some(color_id), adoption_serial: None } }).unwrap();
    h.publish();
    let built = h.frame();
    if !built.scene.full_redraw {
        assert_covers_rect(&built.scene.dirty_rects, full, "landscape Insert Tools first-frame damage");
    }
    h.now += 1000 * MS;
    let settled = h.frame();
    let surfaces: Vec<_> = settled.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
        DrawCmd::QuadSdf { rect, fill: [_, _, _, 1.0], transform, .. } => {
            let [dx, dy] = world_translation(&settled.scene.transforms, *transform);
            Some(rect.translate(dx, dy))
        }
        _ => None,
    }).collect();
    assert!(
        surfaces.iter().any(|r| r.x <= 1.0 && r.y <= 1.0 && r.max_x() >= vp[0] - 1.0 && r.max_y() >= vp[1] - 1.0),
        "landscape Insert Tools page surface covers full width 0..{}: {surfaces:?}",
        vp[0]
    );
    let cancel_rect = h.host.latest_layout().hits.iter().find_map(|(rect, hit)| {
        h.host.latest_layout().parts.form_part(*hit)
            .filter(|p| matches!(p.item, crate::dialogs::DialogItem::Header(layer_ui::DialogHeaderAction::Cancel)))
            .map(|_| *rect)
    }).expect("Insert Tools Cancel hit");
    assert!(
        cancel_rect.x >= 0.0 && cancel_rect.max_x() < vp[0] * 0.5,
        "Insert Tools Cancel button sits unclipped in left half of landscape page: {cancel_rect:?}"
    );
    let left_text_unclipped = built.scene.display_list.commands.iter().any(|cmd| match cmd {
        DrawCmd::TextRun(run) => {
            let [dx, dy] = world_translation(&built.scene.transforms, run.transform);
            let tx = run.rect.x + dx;
            let ty = run.rect.y + dy;
            let clip_ok = run.clip.is_none_or(|cid| {
                built.scene.clips.get(cid).is_none_or(|c| c.rect.x <= tx + 1.0 && c.rect.max_x() >= tx && c.rect.y <= ty + 1.0 && c.rect.max_y() >= ty)
            });
            tx >= 0.0 && tx < vp[0] * 0.5 && clip_ok
        }
        _ => false,
    });
    assert!(left_text_unclipped, "Insert Tools title/header text is unclipped in left half of landscape page");

    let mut pref = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Illustrator);
    pref.host.set_reduced_motion(false);
    pref.session.dispatch(UiAction::OpenSettings { page: layer_ui::SettingsPage::Appearance }).unwrap();
    pref.publish();
    let pref_built = pref.frame();
    if !pref_built.scene.full_redraw {
        assert_covers_rect(&pref_built.scene.dirty_rects, full, "landscape Preferences editor page first-frame damage");
    }
    let page_hits_left = pref.host.latest_layout().hits.iter().any(|(r, _)| r.x <= 40.0 && r.width > 40.0);
    assert!(page_hits_left, "landscape Preferences editor page mounts interactive controls across full width");
}

#[test]
fn steer8_iphone_round_trip_pager_flings_followed_by_short_fast_flick_reaches_paint() {
    let vp = [402.0, 874.0];
    let mut h = PhoneHarness::new(Platform::Ios, vp, 3.0, WorkspacePreset::Painter);
    h.host.set_reduced_motion(false);
    let mut chrome = ctk::WindowChromeState::from_flags(
        false,
        true,
        Default::default(),
        ctk::WindowCapabilities { window_menu: false, maximize: false, minimize: false, close: false },
    );
    chrome.insets = ctk::WindowInsets {
        safe_area: ctk::EdgeInsets { top: 62.0, bottom: 34.0, ..Default::default() },
        ..Default::default()
    };
    h.host.set_window_chrome(chrome);
    h.settle();
    let (id_sketch, id_paint, id_photo) = (
        "builtin:workspace:painter",
        "builtin:workspace:illustrator",
        "builtin:workspace:photographer",
    );
    let switcher = SwitcherFixture::new(Platform::Ios, &[
        (id_sketch, "Sketch", WorkspacePreset::Painter),
        (id_paint, "Paint", WorkspacePreset::Illustrator),
        (id_photo, "Photo", WorkspacePreset::Photographer),
    ]);
    switcher.activate(&mut h, id_sketch);
    h.settle();
    let _ = h.frame();

    let run_fling = |h: &mut PhoneHarness, id: u64, from: [f32; 2], to: [f32; 2], motion_ms: u64, lift_ms: u64, ease: bool| -> Option<String> {
        let steps = (motion_ms / 16).max(4);
        let _ = h.touch(id, PointerPhase::Down, from, 2);
        let mut elapsed = 0u64;
        for step in 1..=steps {
            let target_t = motion_ms * step / steps;
            let dt = (target_t - elapsed).max(1);
            elapsed = target_t;
            let raw_t = step as f32 / steps as f32;
            let u = if ease { 0.5 - 0.5 * (std::f32::consts::PI * raw_t).cos() } else { raw_t };
            let pos = [from[0] + (to[0] - from[0]) * u, from[1] + (to[1] - from[1]) * u];
            let _ = h.touch(id, PointerPhase::Move, pos, dt);
            let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        }
        let lift_dt = lift_ms.saturating_sub(elapsed).max(1);
        let up = h.touch(id, PointerPhase::Up, to, lift_dt);
        let mut switched_to = None;
        for action in up.into_ui_actions() {
            if let UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { ref target, .. } } = action {
                switched_to = Some(target.clone());
            }
            h.session.dispatch(action).unwrap();
        }
        h.publish();
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        switched_to
    };

    let complete_switch = |h: &mut PhoneHarness, target: &str, wait_ms: u64| {
        let req_id = h.snap.host.requests.iter().find_map(|r| {
            matches!(r.kind, layer_ui::HostRequestKind::Workspace { command: layer_ui::WorkspaceCommand::Switch { ref id } } if id == target).then_some(r.id)
        }).expect("pending workspace switch host request");
        switcher.activate(h, target);
        h.session.dispatch(UiAction::CompleteRequest { id: req_id, error: None }).unwrap();
        h.publish();
        let mut remaining = wait_ms;
        while remaining > 0 {
            let step = remaining.min(16);
            h.now += step * MS;
            let _ = h.host.tick_timers(h.now);
            let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
            remaining -= step;
        }
    };

    let fresh_grid = h.layout().grid;
    for (case_label, fling4_ms, wait_after_fling4_ms) in [
        ("settled_hidden", 250u64, 2_500u64),
        ("name_bar_hold", 250u64, 800u64),
        ("name_bar_fade", 250u64, 1_600u64),
        ("rebased_overshoot", 100u64, 130u64),
    ] {
        switcher.activate(&mut h, id_sketch);
        h.now += 2_500 * MS;
        let _ = h.host.tick_timers(h.now);
        let _ = h.frame();

        let s1 = run_fling(&mut h, 101, [295.0, 94.0], [26.0, 94.0], 340, 340, false);
        assert_eq!(s1.as_deref(), Some(id_paint), "{case_label}: fling 1 Sketch->Paint");
        complete_switch(&mut h, id_paint, 1_000);

        let s2 = run_fling(&mut h, 102, [245.0, 94.0], [26.0, 94.0], 340, 340, false);
        assert_eq!(s2.as_deref(), Some(id_photo), "{case_label}: fling 2 Paint->Photo");
        complete_switch(&mut h, id_photo, 1_000);

        let s3 = run_fling(&mut h, 103, [40.0, 94.0], [265.0, 94.0], 250, 250, false);
        assert_eq!(s3.as_deref(), Some(id_paint), "{case_label}: fling 3 Photo->Paint");
        complete_switch(&mut h, id_paint, 1_000);

        let s4 = run_fling(&mut h, 104, [40.0, 94.0], [265.0, 94.0], fling4_ms, fling4_ms, false);
        assert_eq!(s4.as_deref(), Some(id_sketch), "{case_label}: fling 4 Paint->Sketch");
        complete_switch(&mut h, id_sketch, wait_after_fling4_ms);

        assert!(h.snap.layout.phone.pending_workspace_switch.is_none(), "{case_label}: no pending switch after fling 4");
        assert!(!h.host.has_active_drag(), "{case_label}: no active drag after fling 4");
        assert!(!h.host.has_pointer_capture(), "{case_label}: no capture after fling 4");
        assert_eq!(h.layout().grid, fresh_grid, "{case_label}: Sketch grid matches fresh layout after round trip");

        let s5 = run_fling(&mut h, 105, [286.0, 94.0], [156.0, 94.0], 240, 265, false);
        assert_eq!(s5.as_deref(), Some(id_paint), "{case_label}: fling 5 (130pt/0.24s, lift 0.265s) must page Sketch->Paint");
        complete_switch(&mut h, id_paint, 1_000);
    }
}

#[test]
fn steer9_escape_on_settled_gallery_returns_to_canvas_not_hidden_drawer() {
    let vp = [1440.0, 900.0];
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Painter);
    let mut snap = apply_host_measurements(&mut session, vp, 1.0, 1);
    let mut host = WorkspaceHost::with_platform(Platform::Gtk);
    host.set_accessibility_active(true);
    host.set_reduced_motion(true);
    host.update_snapshot(snap.clone(), 0);
    let mut seq = 2u64;
    let mut now = 0u64;
    for _ in 0..6 {
        now += MS;
        let actions = host.build_scene(vp, 1.0, Some(false), now).actions;
        if actions.is_empty() { break; }
        for action in actions { session.dispatch(action).unwrap(); }
        seq += 1;
        snap = snap_from(&mut session, Some(&snap), seq);
        host.update_snapshot(snap.clone(), now);
    }

    let brush_header_id = snap.header_items.iter()
        .find(|item| item.resolved_control == Some(ToolbarControl::Command { command: CommandId::DrawingBrush }))
        .map(|item| item.id)
        .expect("DrawingBrush item in Sketch desktop header");
    session.dispatch(UiAction::Customize {
        action: CustomizationAction::ToggleHeaderDrawer { id: brush_header_id },
    }).unwrap();
    seq += 1;
    let drawer_snap = snap_from(&mut session, Some(&snap), seq);
    assert!(drawer_snap.customization.drawer.is_some(), "Drawing Brush drawer open before switching to gallery");

    now += 16 * MS;
    host.update_snapshot(drawer_snap.clone(), now);
    now += 16 * MS;
    let _ = host.build_scene(vp, 1.0, Some(false), now);

    let mut gal_snap = (*drawer_snap).clone();
    {
        let g = Arc::make_mut(&mut gal_snap.gallery);
        g.screen = ScreenMode::Gallery;
        g.can_return_to_canvas = true;
    }
    now += 16 * MS;
    host.update_snapshot(Arc::new(gal_snap), now);
    now += 16 * MS;
    let _ = host.build_scene(vp, 1.0, Some(false), now);
    now += 600 * MS;
    let _ = host.build_scene(vp, 1.0, Some(false), now);
    assert!(host.is_gallery_settled(), "desktop gallery settled at returnable root");
    host.set_focused_a11y_node_keyboard(None);

    now += 20 * MS;
    let esc = host.key_press(
        &KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() },
        KeyPhase::Down(None),
        now,
    );
    let actions: Vec<_> = esc.into_ui_actions().collect();
    assert!(
        actions.iter().any(|a| matches!(a, UiAction::Gallery { action: GalleryAction::ReturnToCanvas })),
        "Escape at returnable gallery root returns to canvas on first press: {actions:?}"
    );
    assert!(
        actions.iter().all(|a| !matches!(a, UiAction::Customize { action: CustomizationAction::CloseExpanded })),
        "Escape at settled gallery root must not emit CloseExpanded for hidden editor drawer: {actions:?}"
    );
}

#[test]
fn steer9_search_grip_tap_keeps_body_close_and_footer_inside_viewport() {
    let mut ls = PhoneHarness::new(Platform::Android, [844.0, 390.0], 1.0, WorkspacePreset::Illustrator);
    ls.host.set_reduced_motion(false);
    ls.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
    ls.now += 1_000 * MS;
    let _ = ls.frame();
    let grip = ls.host.latest_layout().hits.iter().find_map(|(r, h)| {
        ls.host.latest_layout().parts.form_part(*h)
            .filter(|p| p.item == crate::dialogs::DialogItem::SheetGrip)
            .map(|_| *r)
    }).expect("landscape Search grip hit");
    let _ = ls.tap(PhoneHarness::center(grip));
    for _ in 0..8 {
        let mid = ls.frame();
        let right_max = glass_panels(&mid).into_iter().map(|(r, _)| r.max_x()).fold(0.0f32, f32::max);
        assert!(right_max <= 837.0, "landscape Search mid-shrink shifted off right edge: max_x={right_max}");
    }
    ls.now += 1_000 * MS;
    let settled_open = ls.frame();
    let right_max = glass_panels(&settled_open).into_iter().map(|(r, _)| r.max_x()).fold(0.0f32, f32::max);
    assert!(right_max <= 837.0, "landscape Search at 390px open stop stays within x<=836: max_x={right_max}");
    assert!(
        ls.host.latest_layout().hits.iter().all(|(_, h)| {
            ls.host.latest_layout().parts.with_overlay(*h, |p| matches!(p, crate::overlays::OverlayPart::CommandSearchClose)) != Some(true)
        }),
        "landscape Search phone sheet must not mount CommandSearchClose"
    );
    let input_rect = ls.host.latest_layout().hits.iter().find_map(|(r, h)| {
        ls.host.latest_layout().parts.with_overlay(*h, |p| matches!(p, crate::overlays::OverlayPart::CommandSearchInput))
            .filter(|&b| b)
            .map(|_| *r)
    }).expect("landscape Search input hit");
    assert!(
        input_rect.x >= 0.0 && input_rect.max_x() <= 837.0,
        "landscape Search input stays inside viewport after grip tap: {input_rect:?}"
    );
    let grip2 = ls.host.latest_layout().hits.iter().find_map(|(r, h)| {
        ls.host.latest_layout().parts.form_part(*h)
            .filter(|p| p.item == crate::dialogs::DialogItem::SheetGrip)
            .map(|_| *r)
    }).expect("landscape Search grip hit at open stop");
    let _ = ls.tap(PhoneHarness::center(grip2));
    ls.now += 1_000 * MS;
    let reexpanded = ls.frame();
    let exp_max = glass_panels(&reexpanded).into_iter().map(|(r, _)| r.max_x()).fold(0.0f32, f32::max);
    assert!(exp_max <= 837.0, "landscape Search re-expanded stays within x<=836: max_x={exp_max}");

    let mut pt = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    pt.host.set_reduced_motion(false);
    pt.apply([UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: "threshold".into() } }]);
    pt.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
    pt.now += 1_000 * MS;
    let _ = pt.frame();
    let pt_grip = pt.host.latest_layout().hits.iter().find_map(|(r, h)| {
        pt.host.latest_layout().parts.form_part(*h)
            .filter(|p| p.item == crate::dialogs::DialogItem::SheetGrip)
            .map(|_| *r)
    }).expect("portrait Search grip hit");
    let _ = pt.tap(PhoneHarness::center(pt_grip));
    pt.now += 1_000 * MS;
    let _ = pt.frame();
    let footer_rects: Vec<_> = pt.host.latest_layout().hits.iter().filter_map(|(r, h)| {
        pt.host.latest_layout().parts.with_overlay(*h, |p| match p {
            crate::overlays::OverlayPart::CanvasBarAction { .. } | crate::overlays::OverlayPart::CanvasBarMenu { .. } => Some(*r),
            _ => None,
        }).flatten()
    }).collect();
    assert!(footer_rects.len() >= 2, "portrait Search at open stop still mounts Threshold filter footer: {footer_rects:?}");
    for rect in &footer_rects {
        assert!(
            rect.y >= 0.0 && rect.max_y() <= 844.0,
            "portrait Search Threshold footer stays inside 0..844 after grip tap: {rect:?}"
        );
    }
}

#[test]
fn steer9_back_dismissing_overlay_cancels_active_gallery_scrub() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    h.host.set_reduced_motion(false);
    let _ = h.host.handle_back_gesture(BackGesture::Started, h.now + 10 * MS);
    let _ = h.host.handle_back_gesture(BackGesture::Progress(0.5), h.now + 26 * MS);
    assert!(h.host.screen_switch().is_scrubbing(), "editor Back scrub active at 0.5");

    h.host.set_workspace_close_recovery(true);
    let _ = h.frame();
    let dismissed = h.host.handle_back_gesture(BackGesture::Committed, h.now + 40 * MS);
    assert!(dismissed.consumed, "Back dismisses workspace close recovery prompt");
    assert!(
        dismissed.ops.iter().any(|op| matches!(op, AppOutputOp::Action(crate::panels::SessionCommand::WorkspaceCloseRecovery(false)))),
        "Back cancels recovery prompt: {:?}",
        dismissed.ops
    );
    assert!(!h.host.screen_switch().is_scrubbing(), "dismissing overlay cancels active Back scrub");

    h.host.set_workspace_close_recovery(false);
    h.now += 1_000 * MS;
    let _ = h.frame();
    assert!(!h.host.screen_switch().is_scrubbing(), "scrub remains cleared after advancing frames");
    assert_eq!(h.host.screen_switch().target(), ctk::ScreenTarget::Primary);
}

#[test]
fn steer9_back_closes_phone_gallery_sidebar_and_updates_back_navigable() {
    use layer_ui::gallery::{GallerySidebarEntry, GallerySidebarKind};
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    let mut gal_snap = (*h.snap).clone();
    {
        let g = Arc::make_mut(&mut gal_snap.gallery);
        g.screen = ScreenMode::Gallery;
        g.sidebar = vec![GallerySidebarEntry {
            label: "Capy Canvas".into(),
            subtitle: None,
            count: Some(1),
            active: true,
            unavailable: false,
            depth: 0,
            kind: GallerySidebarKind::Location { folder: None, removable: false },
        }];
    }
    h.snap = Arc::new(gal_snap);
    h.host.update_snapshot(h.snap.clone(), h.now);
    let _ = h.frame();
    h.now += 500 * MS;
    let _ = h.frame();
    assert!(h.host.is_gallery_settled());
    assert!(!h.host.back_navigable(), "idle gallery root with sidebar closed is not back_navigable");

    let capy_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        (h.host.latest_layout().parts.gallery(*hit) == Some(layer_ui_kit::components::gallery::GalleryPart::Capy)).then_some(*r)
    }).expect("Gallery Capy button hit");
    let _ = h.tap(PhoneHarness::center(capy_rect));
    let _ = h.frame();
    assert!(h.host.back_navigable(), "back_navigable is true while phone gallery sidebar is open");

    let close_back = h.host.handle_back_gesture(BackGesture::Committed, h.now + 20 * MS);
    assert!(close_back.consumed, "committed Back closes phone gallery sidebar");
    let _ = h.frame();
    assert!(!h.host.back_navigable(), "back_navigable returns false after sidebar closes");
    let idle_back = h.host.handle_back_gesture(BackGesture::Committed, h.now + 40 * MS);
    assert!(!idle_back.consumed && idle_back.ops.is_empty(), "second Back at idle gallery root is unhandled");
}

#[test]
fn steer9_opening_coverage_false_at_zero_travel_and_true_when_covering_bar() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    h.host.set_reduced_motion(false);
    h.apply([UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: "threshold".into() } }]);
    let layout = h.layout();
    let policy = layout.sheet_policy(layer_ui::PhoneSheetKind::Menu, None, false);
    let bar = h.snap.bar_presentation(CanvasBarSlot::Settings).and_then(|p| p.layout).map(|l| l.bounds);
    let theme = layer_ui_kit::CapyTheme::light_default();
    let slide_ext = layer_ui_kit::components::phone_sheet::EdgeSheetSample::base_extent(&policy);
    let key0 = layer_ui_kit::components::phone_sheet::edge_sheet_retained_key(&policy, false, slide_ext, 0.0, &layout, bar, &theme);
    assert!(!key0.filter_covered, "at zero travel offscreen sheet does not cover bottom filter bar");
    let key_open = layer_ui_kit::components::phone_sheet::edge_sheet_retained_key(&policy, false, slide_ext, slide_ext, &layout, bar, &theme);
    assert!(key_open.filter_covered, "at open extent portrait Menu covers bottom filter bar");
}

#[test]
fn steer9_search_ime_preedit_filters_results_immediately() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    h.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
    h.host.set_focused_a11y_node_keyboard(Some(crate::a11y::COMMAND_SEARCH_NODE_ID));
    let _ = h.frame();
    let initial = h.snap.command_search.as_ref().as_ref().expect("search open");
    assert!(
        initial.results.iter().any(|r| r.label == "Undo" || r.label == "Save"),
        "unfiltered default search includes Undo or Save"
    );

    let preedit_out = h.host.ime_event(
        &ctk::ImeEvent { preedit: Some("fit".into()), preedit_cursor: Some((3, 3)), ..ctk::ImeEvent::default() },
        h.now + 10 * MS,
    );
    let actions: Vec<_> = preedit_out.into_ui_actions().collect();
    assert!(
        actions.iter().any(|a| matches!(
            a,
            UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Query { text } } if text == "fit"
        )),
        "IME preedit emits CommandSearchAction::Query with composing text: {actions:?}"
    );
    h.apply(actions);
    let filtered = h.snap.command_search.as_ref().as_ref().expect("search stays open");
    assert!(
        filtered.results.iter().any(|r| r.label.to_ascii_lowercase().contains("fit")),
        "preedit 'fit' matches fit commands: {:?}",
        filtered.results.iter().map(|r| &r.label).collect::<Vec<_>>()
    );
    assert!(
        filtered.results.iter().all(|r| r.label != "Undo" && r.label != "Save"),
        "preedit 'fit' filters out unfiltered Undo/Save defaults: {:?}",
        filtered.results.iter().map(|r| &r.label).collect::<Vec<_>>()
    );
    let built = h.frame();
    let texts = text_runs(&built);
    assert!(texts.iter().any(|t| t.to_ascii_lowercase().contains("fit")), "filtered search paints fit match: {texts:?}");
}

#[test]
fn phone_drawer_search_rises_above_the_keyboard_and_return_hides_it_keeping_the_results() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::DrawerPicker;
    use layer_ui_kit::components::form::FormTarget;

    let gap = PhoneLayout::SHEET_EDGE_GAP;
    let enter = KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() };
    let form_rects = |h: &PhoneHarness, pick: &dyn Fn(DialogItem, FormTarget) -> bool| -> Vec<ctk_scene::Rect> {
        let layout = h.host.latest_layout();
        layout.hits.iter().filter_map(|(r, hit)| layout.parts.form_part(*hit).filter(|p| pick(p.item, p.target)).map(|_| *r)).collect()
    };
    let is_result = |item: DialogItem, target: FormTarget| target == FormTarget::Activate
        && matches!(item, DialogItem::Brush(BrushItem::Library(LibraryItem::FilterRow(_) | LibraryItem::Brush(_))));
    let query_of = |h: &PhoneHarness| h.snap.brush_settings.as_deref()
        .and_then(|v| v.drawer_picker.as_deref().map(|p| p.search_query.clone()).or_else(|| v.library.as_deref().map(|l| l.search_query.clone())));
    let edges = |top, right, bottom, left| ctk::EdgeInsets { top, right, bottom, left };
    let ios_portrait = ctk::WindowInsets { safe_area: edges(62.0, 0.0, 34.0, 0.0), system_bars: edges(62.0, 0.0, 0.0, 0.0), status_bar_top: 62.0, ..Default::default() };
    let ios_landscape = ctk::WindowInsets { safe_area: edges(0.0, 62.0, 21.0, 62.0), ..Default::default() };
    let note10_landscape = ctk::WindowInsets { safe_area: edges(0.0, 48.0, 0.0, 34.0), system_bars: edges(0.0, 48.0, 0.0, 0.0), ..Default::default() };
    let full_screen = |h: &mut PhoneHarness, insets: ctk::WindowInsets| {
        let mut chrome = ctk::WindowChromeState::from_flags(false, true, Default::default(), Default::default());
        chrome.insets = insets;
        h.host.set_window_chrome(chrome);
        h.settle();
    };
    for (platform, viewport, chrome, keyboard) in [
        (Platform::Android, [411.0, 891.0], ctk::WindowInsets::default(), 300.0),
        (Platform::Android, [360.0, 640.0], ctk::WindowInsets::default(), 300.0),
        (Platform::Ios, [402.0, 874.0], ios_portrait, 336.0),
        (Platform::Ios, [874.0, 402.0], ios_landscape, 163.0),
        (Platform::Android, [869.0, 411.0], note10_landscape, 221.0),
    ] {
        let landscape = viewport[0] > viewport[1];
        for (drawer, open, query) in [
            ("Filters", UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }, "blur"),
            ("Brushes", UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: layer_ui::BrushSetFamily::Drawing } } }, "pen"),
        ] {
            let name = format!("{platform:?} {drawer} {viewport:?}");
            let mut h = PhoneHarness::new(platform, viewport, 1.0, WorkspacePreset::Painter);
            h.session.set_device_class(layer_ui::DeviceClass::Phone);
            full_screen(&mut h, chrome);
            h.apply([open]);
            let _ = h.frame();
            let toggle = form_rects(&h, &|item, target| item == DialogItem::Brush(BrushItem::SearchToggle) && target == FormTarget::Activate);
            let toggle = *toggle.first().unwrap_or_else(|| panic!("{name}: search button"));
            let acts = h.tap(PhoneHarness::center(toggle));
            h.apply(acts);
            assert!(h.host.text_input_active() && h.host.ime_state().enabled, "{name}: the search field takes text");

            full_screen(&mut h, ctk::WindowInsets { keyboard: edges(0.0, 0.0, keyboard, 0.0), ..chrome });
            let ime = h.host.ime_event(&ctk::ImeEvent { commit: Some(query.into()), ..Default::default() }, h.now);
            h.apply(ime.into_ui_actions());
            h.now += 1_000 * MS;
            let _ = h.frame();
            assert_eq!(query_of(&h).as_deref(), Some(query), "{name}: typing filters live");
            let keyboard_top = viewport[1] - keyboard;
            let drawer_rect = h.host.target_rect(crate::TargetQuery::Drawer).unwrap_or_else(|| panic!("{name}: drawer"));
            let tallest = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).expanded);
            assert!((drawer_rect.max_y() - tallest.max_y()).abs() < 1.0 && drawer_rect.height >= tallest.height - 1.0,
                "{name}: the focused search raises the drawer to its tallest stop, which stays behind the keyboard: {drawer_rect:?} vs {tallest:?}");
            if landscape {
                assert!(drawer_rect.y <= gap + 0.5, "{name}: the side drawer takes all the height from the top edge: {drawer_rect:?}");
            }
            let field = form_rects(&h, &|item, target| item == DialogItem::Brush(BrushItem::Library(LibraryItem::Search)) && target == FormTarget::Field);
            assert!(field.first().is_some_and(|f| f.max_y() <= keyboard_top), "{name}: the search field shows above the keyboard: {field:?}");
            let results = form_rects(&h, &is_result);
            assert!(results.iter().any(|r| r.y >= drawer_rect.y - 0.5 && r.max_y() <= keyboard_top + 0.5),
                "{name}: a whole result row shows in the drawer above the keyboard while typing: {drawer_rect:?} {results:?}");

            let out = h.host.key_event(&enter, h.now);
            assert!(out.consumed, "{name}: Return is handled");
            h.apply(out.into_ui_actions());
            assert!(!h.host.text_input_active() && !h.host.ime_state().enabled, "{name}: Return ends editing so the keyboard hides");
            assert_eq!(query_of(&h).as_deref(), Some(query), "{name}: the query stays");

            full_screen(&mut h, chrome);
            h.now += 1_000 * MS;
            let _ = h.frame();
            let settled = h.host.target_rect(crate::TargetQuery::Drawer).unwrap_or_else(|| panic!("{name}: drawer after the keyboard hides"));
            let normal = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).expanded);
            assert!((settled.max_y() - normal.max_y()).abs() < 1.0 && settled.max_y() > keyboard_top + 1.0,
                "{name}: the drawer returns to its layout without the keyboard: {settled:?} vs {normal:?}");
            assert!(form_rects(&h, &is_result).into_iter().any(|r| r.y >= settled.y - 0.5 && r.max_y() <= settled.max_y() + 0.5), "{name}: the results stay");
            assert_eq!(query_of(&h).as_deref(), Some(query), "{name}: the query stays after the keyboard hides");
        }
    }
}

#[test]
fn a_keyboard_showing_or_hiding_keeps_the_drawer_top_where_it_is_and_settles_it_to_its_stop() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::DrawerPicker;
    use layer_ui_kit::components::form::FormTarget;

    let enter = KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() };
    let edges = |top, right, bottom, left| ctk::EdgeInsets { top, right, bottom, left };
    let ios_portrait = ctk::WindowInsets { safe_area: edges(62.0, 0.0, 34.0, 0.0), system_bars: edges(62.0, 0.0, 0.0, 0.0), status_bar_top: 62.0, ..Default::default() };
    let note10_portrait = ctk::WindowInsets { safe_area: edges(38.0, 0.0, 46.0, 0.0), system_bars: edges(38.0, 0.0, 46.0, 0.0), status_bar_top: 38.0, ..Default::default() };
    let full_screen = |h: &mut PhoneHarness, insets: ctk::WindowInsets| {
        let mut chrome = ctk::WindowChromeState::from_flags(false, true, Default::default(), Default::default());
        chrome.insets = insets;
        h.host.set_window_chrome(chrome);
    };
    let drawer_top = |h: &mut PhoneHarness, dt_ms: u64| -> f32 {
        h.now += dt_ms * MS;
        let built = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let width = h.viewport[0] - 2.0 * PhoneLayout::SHEET_EDGE_GAP;
        let tops: Vec<f32> = glass_panels(&built).into_iter().filter(|(r, _)| (r.width - width).abs() < 1.0).map(|(r, _)| r.y).collect();
        let [top] = tops[..] else { panic!("one drawer surface, got {tops:?}") };
        if !built.actions.is_empty() {
            for action in built.actions { h.session.dispatch(action).unwrap(); }
            h.publish();
        }
        top
    };
    let keyboard_moves = |h: &mut PhoneHarness, insets: ctk::WindowInsets| -> Vec<f32> {
        let mut tops = vec![drawer_top(h, 1_000)];
        full_screen(h, insets);
        tops.extend((0..4).map(|_| drawer_top(h, 1)));
        tops.extend((0..60).map(|_| drawer_top(h, 16)));
        tops
    };
    for (platform, viewport, chrome, keyboard) in [
        (Platform::Ios, [402.0, 874.0], ios_portrait, 336.0),
        (Platform::Android, [411.0, 891.0], ctk::WindowInsets::default(), 300.0),
        (Platform::Android, [411.0, 869.0], note10_portrait, 378.0),
    ] {
        for (drawer, picker) in [("Filters", DrawerPicker::Filters), ("Brushes", DrawerPicker::Brush { family: layer_ui::BrushSetFamily::Drawing })] {
            let mut instant_rests = Vec::new();
            for reduced in [true, false] {
                let mut h = PhoneHarness::new(platform, viewport, 1.0, WorkspacePreset::Painter);
                h.session.set_device_class(layer_ui::DeviceClass::Phone);
                full_screen(&mut h, chrome);
                h.settle();
                h.host.set_reduced_motion(reduced);
                h.apply([UiAction::Phone { action: PhoneAction::Picker { picker } }]);
                let _ = drawer_top(&mut h, 1_000);
                let layout = h.host.latest_layout();
                let toggle = layout.hits.iter().find_map(|(r, hit)| layout.parts.form_part(*hit)
                    .filter(|p| p.item == DialogItem::Brush(BrushItem::SearchToggle) && p.target == FormTarget::Activate).map(|_| *r));
                let acts = h.tap(PhoneHarness::center(toggle.unwrap_or_else(|| panic!("{platform:?} {drawer}: search button"))));
                h.apply(acts);
                assert!(h.host.text_input_active(), "{platform:?} {drawer}: the search field takes text");
                let shown = keyboard_moves(&mut h, ctk::WindowInsets { keyboard: edges(0.0, 0.0, keyboard, 0.0), ..chrome });
                let out = h.host.key_event(&enter, h.now);
                h.apply(out.into_ui_actions());
                assert!(!h.host.text_input_active(), "{platform:?} {drawer}: Return hides the keyboard");
                let hidden = keyboard_moves(&mut h, chrome);
                for (index, (what, tops)) in [("shows", shown), ("hides", hidden)].into_iter().enumerate() {
                    let name = format!("{platform:?} {drawer} reduced={reduced}: the keyboard {what}");
                    let (before, rest) = (tops[0], *tops.last().unwrap());
                    if reduced {
                        assert!((tops[1] - rest).abs() < 0.5, "{name}: the drawer moves to its stop at once: {tops:?}");
                        instant_rests.push(rest);
                        continue;
                    }
                    assert!((rest - instant_rests[index]).abs() < 0.5, "{name}: settles at the stop reduced motion shows ({}): {tops:?}", instant_rests[index]);
                    assert!(tops[..5].windows(2).all(|w| (w[1] - w[0]).abs() <= 2.0), "{name}: the drawer top stays where it was shown instead of jumping: {tops:?}");
                    let toward = (rest - before).signum();
                    assert!(tops.windows(2).all(|w| (w[1] - w[0]) * toward >= -1.0), "{name}: the top moves one way to its stop: {tops:?}");
                    assert!(tops.iter().all(|top| (top - rest) * toward <= 1.0), "{name}: the top never passes its stop: {tops:?}");
                }
            }
        }
    }
}

#[test]
fn a_drawer_surface_stays_put_while_the_keyboard_comes_and_goes_and_only_its_content_clears_the_keyboard() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::DrawerPicker;
    use layer_ui_kit::components::form::FormTarget;

    let rows_key = crate::panel_ctx::scroll_keys::OverlayScroll::BrushLibraryRows.key();
    let edges = |top, right, bottom, left| ctk::EdgeInsets { top, right, bottom, left };
    let ios_portrait = ctk::WindowInsets { safe_area: edges(62.0, 0.0, 34.0, 0.0), system_bars: edges(62.0, 0.0, 0.0, 0.0), status_bar_top: 62.0, ..Default::default() };
    let ios_landscape = ctk::WindowInsets { safe_area: edges(0.0, 62.0, 21.0, 62.0), ..Default::default() };
    let note10_portrait = ctk::WindowInsets { safe_area: edges(38.0, 0.0, 46.0, 0.0), system_bars: edges(38.0, 0.0, 46.0, 0.0), status_bar_top: 38.0, ..Default::default() };
    let note10_landscape = ctk::WindowInsets { safe_area: edges(0.0, 48.0, 0.0, 34.0), system_bars: edges(0.0, 48.0, 0.0, 0.0), ..Default::default() };
    let full_screen = |h: &mut PhoneHarness, insets: ctk::WindowInsets| {
        let mut chrome = ctk::WindowChromeState::from_flags(false, true, Default::default(), Default::default());
        chrome.insets = insets;
        h.host.set_window_chrome(chrome);
    };
    let sample = |h: &mut PhoneHarness| -> (ctk_scene::Rect, ctk_scene::Radii, f32) {
        h.now += 16 * MS;
        let built = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let (surface, radii) = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::GlassPanel { rect, radii, transform, .. } => {
                let [dx, dy] = world_translation(&built.scene.transforms, *transform);
                Some((rect.translate(dx, dy), *radii))
            }
            _ => None,
        }).max_by(|a, b| a.0.width.total_cmp(&b.0.width)).expect("drawer surface");
        if !built.actions.is_empty() {
            for action in built.actions { h.session.dispatch(action).unwrap(); }
            h.publish();
        }
        let content = h.host.latest_layout().scroll_bindings.get(&rows_key).expect("drawer results").viewport_rect;
        (surface, radii, content.max_y())
    };
    for (platform, viewport, chrome, keyboard, full_page) in [
        (Platform::Ios, [402.0, 874.0], ios_portrait, 336.0, false),
        (Platform::Ios, [874.0, 402.0], ios_landscape, 163.0, false),
        (Platform::Android, [411.0, 869.0], note10_portrait, 330.0, false),
        (Platform::Android, [869.0, 411.0], note10_landscape, 221.0, false),
        (Platform::Android, [869.0, 411.0], note10_landscape, 260.0, true),
    ] {
        for (drawer, picker) in [("Filters", DrawerPicker::Filters), ("Brushes", DrawerPicker::Brush { family: layer_ui::BrushSetFamily::Drawing })] {
            let name = format!("{platform:?} {viewport:?} {drawer}");
            let mut h = PhoneHarness::new(platform, viewport, 1.0, WorkspacePreset::Painter);
            h.session.set_device_class(layer_ui::DeviceClass::Phone);
            full_screen(&mut h, chrome);
            h.settle();
            h.host.set_reduced_motion(false);
            h.apply([UiAction::Phone { action: PhoneAction::Picker { picker } }]);
            let _ = sample(&mut h);
            let layout = h.host.latest_layout();
            let toggle = layout.hits.iter().find_map(|(r, hit)| layout.parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(BrushItem::SearchToggle) && p.target == FormTarget::Activate).map(|_| *r));
            let acts = h.tap(PhoneHarness::center(toggle.unwrap_or_else(|| panic!("{name}: search button"))));
            h.apply(acts);
            assert!(h.host.text_input_active(), "{name}: the search field takes text");
            for _ in 0..60 { let _ = sample(&mut h); }
            let (rest, rest_radii, full_content) = sample(&mut h);
            let keyboard_top = viewport[1] - keyboard;
            for lag in -3i32..=3 {
                for showing in [true, false] {
                    let what = if showing { "shows" } else { "hides" };
                    let report_at = (4 + lag) as usize;
                    let mut frames = Vec::new();
                    for frame in 0..30 {
                        if frame == report_at {
                            full_screen(&mut h, ctk::WindowInsets { keyboard: edges(0.0, 0.0, if showing { keyboard } else { 0.0 }, 0.0), ..chrome });
                        }
                        frames.push(sample(&mut h));
                    }
                    let case = format!("{name}: as the keyboard {what} with the app {lag} frames from it");
                    let surfaces: Vec<_> = frames.iter().map(|f| f.0).collect();
                    if full_page {
                        assert!(surfaces.iter().all(|surface| surface.max_y() >= rest.max_y() - 0.5),
                            "{case}, the drawer surface never ends above its resting bottom: rest {rest:?}, frames {surfaces:?}");
                        let paged: Vec<bool> = frames.iter().map(|(_, radii, _)| radii == &ctk_scene::Radii::ZERO).collect();
                        let expected: Vec<bool> = (0..frames.len()).map(|frame| (frame >= report_at) == showing).collect();
                        assert_eq!(paged, expected, "{case}, the full page replaces the sheet on the frame the keyboard is reported, and the sheet comes back on the frame it is reported gone");
                        assert!(frames.iter().filter(|(_, radii, _)| radii != &ctk_scene::Radii::ZERO).all(|(_, radii, _)| radii == &rest_radii), "{case}, the sheet keeps its corner radii");
                    } else {
                        assert!(surfaces.iter().all(|surface| (surface.max_y() - rest.max_y()).abs() < 0.5),
                            "{case}, the drawer surface's bottom never moves: rest {rest:?}, frames {surfaces:?}");
                        assert!(frames.iter().all(|(_, radii, _)| radii == &rest_radii), "{case}, the drawer keeps its corner radii");
                    }
                    let bottoms: Vec<f32> = frames.iter().map(|f| f.2).collect();
                    let changes = bottoms.windows(2).filter(|w| (w[1] - w[0]).abs() > 1.0).count();
                    assert_eq!(changes, 1, "{case}, the content's bottom changes once, on the frame the inset is reported: {bottoms:?}");
                    if showing {
                        assert!(bottoms[report_at..].iter().all(|bottom| *bottom <= keyboard_top + 1.0), "{case}, the content ends above the keyboard top {keyboard_top}: {bottoms:?}");
                    } else {
                        assert!(bottoms[report_at..].iter().all(|bottom| (bottom - full_content).abs() <= 1.0), "{case}, the content has its full height ({full_content}) at once: {bottoms:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn the_search_key_keeps_a_drawer_tall_and_closing_search_returns_it_to_its_stop_from_before_search() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::DrawerPicker;
    use layer_ui_kit::components::form::FormTarget;

    let enter = KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() };
    let edges = |top, right, bottom, left| ctk::EdgeInsets { top, right, bottom, left };
    let chrome = ctk::WindowInsets { safe_area: edges(62.0, 0.0, 34.0, 0.0), system_bars: edges(62.0, 0.0, 0.0, 0.0), status_bar_top: 62.0, ..Default::default() };
    let keyboard = |h: &mut PhoneHarness, height: f32| {
        let mut state = ctk::WindowChromeState::from_flags(false, true, Default::default(), Default::default());
        state.insets = ctk::WindowInsets { keyboard: edges(0.0, 0.0, height, 0.0), ..chrome };
        h.host.set_window_chrome(state);
    };
    let settled_top = |h: &mut PhoneHarness| -> f32 {
        let mut top = 0.0;
        for _ in 0..60 {
            h.now += 16 * MS;
            let built = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
            top = glass_panels(&built).into_iter().map(|(r, _)| r).max_by(|a, b| a.width.total_cmp(&b.width)).expect("drawer surface").y;
            if !built.actions.is_empty() {
                for action in built.actions { h.session.dispatch(action).unwrap(); }
                h.publish();
            }
        }
        top
    };
    let tap_search_toggle = |h: &mut PhoneHarness, name: &str| {
        let layout = h.host.latest_layout();
        let toggle = layout.hits.iter().find_map(|(r, hit)| layout.parts.form_part(*hit)
            .filter(|p| p.item == DialogItem::Brush(BrushItem::SearchToggle) && p.target == FormTarget::Activate).map(|_| *r));
        let acts = h.tap(PhoneHarness::center(toggle.unwrap_or_else(|| panic!("{name}: search toggle"))));
        h.apply(acts);
    };
    let pick = |picker| UiAction::Phone { action: PhoneAction::Picker { picker } };
    for (drawer, open) in [
        ("Filters", pick(DrawerPicker::Filters)),
        ("Brushes", pick(DrawerPicker::Brush { family: layer_ui::BrushSetFamily::Drawing })),
        ("Brush editor", UiAction::Invoke { command: CommandId::EditBrush }),
    ] {
        for starts_tall in [false, true] {
            let name = format!("{drawer} opened {}", if starts_tall { "tall" } else { "at its open stop" });
            let mut h = PhoneHarness::new(Platform::Ios, [402.0, 874.0], 1.0, WorkspacePreset::Painter);
            h.session.set_device_class(layer_ui::DeviceClass::Phone);
            keyboard(&mut h, 0.0);
            h.settle();
            h.host.set_reduced_motion(false);
            h.apply([open.clone()]);
            let open_top = settled_top(&mut h);
            if starts_tall {
                let layout = h.host.latest_layout();
                let grip = layout.hits.iter().filter(|(_, hit)| crate::phone::is_sheet_grip(&layout.parts, **hit)).map(|(r, _)| *r).last().expect("sheet grip");
                let acts = h.tap(PhoneHarness::center(grip));
                h.apply(acts);
            }
            let before_search = settled_top(&mut h);
            assert_eq!(before_search < open_top - 50.0, starts_tall, "{name}: starting stop {before_search} vs open {open_top}");
            tap_search_toggle(&mut h, &name);
            assert!(h.host.text_input_active(), "{name}: the search field takes text");
            keyboard(&mut h, 336.0);
            let tall = settled_top(&mut h);
            assert!(tall < open_top - 50.0, "{name}: search raises the drawer to its tall stop: {tall} vs open {open_top}");
            let out = h.host.key_event(&enter, h.now);
            h.apply(out.into_ui_actions());
            assert!(!h.host.text_input_active(), "{name}: the search key hides the keyboard");
            keyboard(&mut h, 0.0);
            let after_search_key = settled_top(&mut h);
            assert!((after_search_key - tall).abs() < 0.5, "{name}: the search key keeps the tall stop: {after_search_key} vs {tall}");
            tap_search_toggle(&mut h, &name);
            let after_close = settled_top(&mut h);
            assert!((after_close - before_search).abs() < 0.5, "{name}: closing search returns the drawer to its stop from before search: {after_close} vs {before_search}");
        }
    }
}

#[test]
fn closing_a_drawer_search_stays_closed_when_a_snapshot_from_before_the_close_arrives() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::DrawerPicker;
    use layer_ui_kit::components::form::FormTarget;

    let parts = |h: &PhoneHarness, item: BrushItem, target: FormTarget| -> Vec<ctk_scene::Rect> {
        let layout = h.host.latest_layout();
        layout.hits.iter().filter_map(|(r, hit)| layout.parts.form_part(*hit).filter(|p| p.item == DialogItem::Brush(item) && p.target == target).map(|_| *r)).collect()
    };
    for (drawer, picker) in [("Filters", DrawerPicker::Filters), ("Brushes", DrawerPicker::Brush { family: layer_ui::BrushSetFamily::Drawing })] {
        let mut h = PhoneHarness::new(Platform::Ios, [402.0, 874.0], 1.0, WorkspacePreset::Painter);
        h.session.set_device_class(layer_ui::DeviceClass::Phone);
        h.apply([UiAction::Phone { action: PhoneAction::Picker { picker } }]);
        let _ = h.frame();
        let toggle = parts(&h, BrushItem::SearchToggle, FormTarget::Activate);
        let acts = h.tap(PhoneHarness::center(*toggle.first().unwrap_or_else(|| panic!("{drawer}: search button"))));
        h.apply(acts);
        let out = h.host.ime_event(&ctk::ImeEvent { commit: Some("bl".into()), ..Default::default() }, h.now);
        h.apply(out.into_ui_actions());
        let _ = h.frame();
        let close = parts(&h, BrushItem::SearchToggle, FormTarget::Activate);
        let acts = h.tap(PhoneHarness::center(*close.first().unwrap_or_else(|| panic!("{drawer}: close search"))));
        h.publish();
        h.apply(acts);
        for _ in 0..3 { let _ = h.frame(); }
        assert!(parts(&h, BrushItem::Library(LibraryItem::Search), FormTarget::Field).is_empty(),
            "{drawer}: closing search keeps it closed after a snapshot from before the close");
        assert!(!h.host.text_input_active(), "{drawer}: the keyboard stays hidden");
    }
}

#[test]
fn composing_in_a_drawer_search_shows_the_word_and_filters_before_it_is_committed() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::DrawerPicker;
    use layer_ui_kit::components::form::FormTarget;

    let parts = |h: &PhoneHarness, pick: &dyn Fn(DialogItem, FormTarget) -> bool| -> Vec<ctk_scene::Rect> {
        let layout = h.host.latest_layout();
        layout.hits.iter().filter_map(|(r, hit)| layout.parts.form_part(*hit).filter(|p| pick(p.item, p.target)).map(|_| *r)).collect()
    };
    let results = |h: &PhoneHarness| parts(h, &|item, target| target == FormTarget::Activate
        && matches!(item, DialogItem::Brush(BrushItem::Library(LibraryItem::FilterRow(_) | LibraryItem::Brush(_))))).len();
    let query_of = |h: &PhoneHarness| h.snap.brush_settings.as_deref()
        .and_then(|v| v.drawer_picker.as_deref().map(|p| p.search_query.clone()).or_else(|| v.library.as_deref().map(|l| l.search_query.clone())));
    for platform in [Platform::Android, Platform::Web] {
        for (drawer, picker, word) in [
            ("Filters", DrawerPicker::Filters, "blu"),
            ("Brushes", DrawerPicker::Brush { family: layer_ui::BrushSetFamily::Drawing }, "mapp"),
        ] {
            let name = format!("{platform:?} {drawer}");
            let mut h = PhoneHarness::new(platform, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
            h.session.set_device_class(layer_ui::DeviceClass::Phone);
            h.apply([UiAction::Phone { action: PhoneAction::Picker { picker } }]);
            let _ = h.frame();
            let toggle = parts(&h, &|item, target| item == DialogItem::Brush(BrushItem::SearchToggle) && target == FormTarget::Activate);
            let acts = h.tap(PhoneHarness::center(*toggle.first().unwrap_or_else(|| panic!("{name}: search button"))));
            h.apply(acts);
            let _ = h.frame();
            let unfiltered = results(&h);
            for end in 1..=word.len() {
                let at = end as i32;
                let ime = ctk::ImeEvent { preedit: Some(word[..end].into()), preedit_cursor: Some((at, at)), ..Default::default() };
                let out = h.host.ime_event(&ime, h.now);
                h.apply(out.into_ui_actions());
            }
            let built = h.frame();
            assert!(h.host.text_input_active(), "{name}: the word is still being composed in the field");
            assert_eq!(query_of(&h).as_deref(), Some(word), "{name}: the list filters by the composing word");
            assert!(text_runs(&built).iter().any(|text| text == word), "{name}: the field shows the composing word: {:?}", text_runs(&built));
            let filtered = results(&h);
            assert!(filtered > 0 && filtered < unfiltered, "{name}: the list narrows to matches while composing: {unfiltered} -> {filtered}");
        }
    }
}

#[test]
fn steer9_short_phone_search_sheet_with_keyboard_does_not_overlap_detail_line() {
    for (viewport, kb_bottom) in [([390.0, 844.0], 430.0), ([844.0, 390.0], 170.0)] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Illustrator);
        h.set_insets(ctk::WindowInsets {
            keyboard: ctk::EdgeInsets { bottom: kb_bottom, ..Default::default() },
            ..Default::default()
        });
        h.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
        h.apply([UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Query { text: "redo".into() } }]);
        h.host.set_focused_a11y_node_keyboard(Some(crate::a11y::COMMAND_SEARCH_NODE_ID));
        let built = h.frame();
        let search = h.snap.command_search.as_ref().as_ref().expect("search open");
        let detail = search.detail.as_str();
        assert!(!detail.is_empty(), "an unavailable command explains itself in {viewport:?}");
        let result_labels: Vec<&str> = search.results.iter().map(|r| r.label.as_str()).collect();
        let mut detail_rects = Vec::new();
        let mut row_rects = Vec::new();
        for cmd in &built.scene.display_list.commands {
            let DrawCmd::TextRun(run) = cmd else { continue };
            let [dx, dy] = world_translation(&built.scene.transforms, run.transform);
            let rect = ctk_scene::Rect::new(run.rect.x + dx, run.rect.y + dy, run.rect.width, run.rect.height);
            let visible = run.clip.and_then(|cid| built.scene.clips.get(cid)).map_or(rect, |c| rect.intersect(c.rect));
            if visible.is_empty() { continue; }
            if run.text.as_ref() == detail {
                detail_rects.push(visible);
            } else if result_labels.contains(&run.text.as_ref()) {
                row_rects.push((run.text.to_string(), visible));
            }
        }
        assert!(!detail_rects.is_empty(), "detail line painted on short search sheet in {viewport:?}");
        for d in &detail_rects {
            let last_row = row_rects.iter().map(|(_, r)| r.max_y()).fold(0.0, f32::max);
            assert!(d.y - last_row < 32.0, "the reason sits under the results, not at the sheet's far end, in {viewport:?}: {d:?} after {last_row}");
            for (label, r) in &row_rects {
                let overlap = !r.intersect(*d).is_empty();
                assert!(!overlap, "result row '{label}' ({r:?}) overlaps detail line ({d:?}) in {viewport:?}");
            }
        }
    }
}

#[test]
fn phone_command_search_takes_taps_on_results_scrolled_into_view() {
    use crate::overlays::OverlayPart;
    let key = crate::panel_ctx::scroll_keys::OverlayScroll::CommandResults.key();
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    h.set_insets(ctk::WindowInsets { keyboard: ctk::EdgeInsets { bottom: 430.0, ..Default::default() }, ..Default::default() });
    h.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
    h.host.set_focused_a11y_node_keyboard(Some(crate::a11y::COMMAND_SEARCH_NODE_ID));
    let _ = h.frame();
    let binding = *h.host.latest_layout().scroll_bindings.get(&key).expect("the results scroll on a short sheet");
    let results = &h.snap.command_search.as_ref().as_ref().expect("search open").results;
    let node = |id: &str| OverlayPart::CommandSearchResult(id.to_owned()).node().unwrap();
    let (first, last) = (node(&results[0].id), results.last().expect("results").id.clone());
    let bounds = |h: &PhoneHarness, node| h.host.build_accessibility_tree().nodes.iter().find(|(id, _)| *id == node).and_then(|(_, n)| n.bounds())
        .map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32));
    let full = bounds(&h, first).expect("first result").height;
    let view = binding.viewport_rect;
    let shown = |h: &PhoneHarness, node| bounds(h, node).filter(|r| r.height >= full - 0.5 && r.y >= view.y - 0.5 && r.max_y() <= view.max_y() + 0.5);
    assert!(shown(&h, node(&last)).is_none(), "the last result starts out of view");
    let _ = h.host.sync_scroll_offset(key, binding.max_scroll_y);
    let _ = h.frame();
    assert!(shown(&h, first).is_none(), "scrolling to the end moves the first result out of view");
    let rect = shown(&h, node(&last)).expect("the last result is in view once scrolled");
    let acts = h.tap(PhoneHarness::center(rect));
    assert!(acts.iter().any(|a| matches!(a, UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Execute { id, .. } } if *id == last)), "{acts:?}");
}

#[test]
fn phone_main_menu_close_damages_full_shadow_including_right_edge_on_390x844() {
    let viewport = [390.0, 844.0];
    let extent = [390u32, 844];
    for transparency in [layer_ui::Transparency::Medium, layer_ui::Transparency::Off] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h.host.set_reduced_motion(false);
        let pal = layer_ui::Settings { transparency, ..layer_ui::Settings::default() }
            .palette(layer_ui::Theme::Light, Platform::Android, None);
        let theme = layer_ui_kit::CapyTheme::from_palette(&pal, false);
        let frame_ns = 16_666_667u64;
        let step = |h: &mut PhoneHarness| {
            h.now += frame_ns;
            let _ = h.host.tick_timers(h.now);
            h.host.build_scene_with_theme(viewport, 1.0, theme, h.now)
        };
        let _ = step(&mut h);
        let _ = step(&mut h);

        h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        assert!(h.snap.layout.phone.menu);
        for _ in 0..30 {
            let _ = step(&mut h);
        }

        h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        assert!(!h.snap.layout.phone.menu);

        let mut last_drawn_shadow = ctk_scene::PixelRect::EMPTY;
        let w = extent[0] as usize;
        let px_count = w * extent[1] as usize;
        let mut shadow_last_frame = vec![0u32; px_count];
        let mut dirty_last_frame = vec![0u32; px_count];
        for frame_idx in 1..=45u32 {
            let out = step(&mut h);
            let s = &out.scene;
            let dirty_px: Vec<_> = if s.full_redraw {
                vec![ctk_scene::PixelRect { x: 0, y: 0, width: extent[0], height: extent[1] }]
            } else {
                s.dirty_rects.iter()
                    .map(|r| r.to_pixel_rect(1.0, extent).align_16(extent))
                    .collect()
            };
            let mut frame_shadow = ctk_scene::PixelRect::EMPTY;
            for cmd in &s.display_list.commands {
                if let ctk_scene::DrawCmd::ShadowSdf { rect, color, effect, .. } = cmd {
                    let eff_a = color[3] * s.effects.effective_opacity(*effect);
                    if eff_a > 0.0 && rect.height > 100.0 {
                        frame_shadow = frame_shadow.union(cmd.world_bounds(&s.transforms).to_pixel_rect(1.0, extent));
                    }
                }
            }
            if !frame_shadow.is_empty() {
                last_drawn_shadow = last_drawn_shadow.union(frame_shadow);
                for y in frame_shadow.y..frame_shadow.max_y() {
                    let row = y as usize * w;
                    for x in frame_shadow.x..frame_shadow.max_x() {
                        shadow_last_frame[row + x as usize] = frame_idx;
                    }
                }
            }
            for r in &dirty_px {
                for y in r.y..r.max_y() {
                    let row = y as usize * w;
                    for x in r.x..r.max_x() {
                        dirty_last_frame[row + x as usize] = frame_idx;
                    }
                }
            }
        }
        assert_eq!(last_drawn_shadow.max_x(), 390, "{transparency:?}: expected shadow to reach right edge, got {last_drawn_shadow:?}");
        let mut undirtied = ctk_scene::PixelRect::EMPTY;
        for y in last_drawn_shadow.y..last_drawn_shadow.max_y() {
            let row = y as usize * w;
            for x in last_drawn_shadow.x..last_drawn_shadow.max_x() {
                let idx = row + x as usize;
                if shadow_last_frame[idx] > 0 && dirty_last_frame[idx] <= shadow_last_frame[idx] {
                    undirtied = undirtied.union(ctk_scene::PixelRect { x, y, width: 1, height: 1 });
                }
            }
        }
        assert!(
            undirtied.is_empty(),
            "{transparency:?}: closing phone Main Menu left shadow pixels undamaged in {undirtied:?} (full shadow {last_drawn_shadow:?})"
        );
    }
}

#[test]
fn steer9_insert_tools_card_contains_first_row_and_landscape_splits_beside_form() {
    for viewport in [[390.0, 844.0], [844.0, 390.0]] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Illustrator);
        h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }]);
        let built = h.frame();
        let search_cmd_rect = built.scene.display_list.commands.iter().find_map(|cmd| {
            let DrawCmd::TextRun(run) = cmd else { return None };
            if !run.text.contains("Search Commands") { return None; }
            let [dx, dy] = world_translation(&built.scene.transforms, run.transform);
            Some(ctk_scene::Rect::new(run.rect.x + dx, run.rect.y + dy, run.rect.width, run.rect.height))
        }).expect("Search Commands row text in Insert Tools");
        let card_contains_row0 = built.scene.display_list.commands.iter().any(|cmd| {
            let DrawCmd::QuadSdf { rect, transform, .. } = cmd else { return false };
            let [dx, dy] = world_translation(&built.scene.transforms, *transform);
            let q = ctk_scene::Rect::new(rect.x + dx, rect.y + dy, rect.width, rect.height);
            q.x <= search_cmd_rect.x + 1.0
                && q.max_x() >= search_cmd_rect.max_x() - 1.0
                && q.y <= search_cmd_rect.y + 1.0
                && q.max_y() >= search_cmd_rect.max_y() - 1.0
        });
        assert!(card_contains_row0, "row 0 card QuadSdf contains Search Commands text ({search_cmd_rect:?}) in {viewport:?}");
    }

    for swapped in [false, true] {
        let vp = [844.0, 390.0];
        let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Illustrator);
        if swapped {
            h.apply([UiAction::Phone { action: PhoneAction::SwapSides }]);
        }
        assert_eq!(h.layout().swapped, swapped);
        h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }]);
        let built = h.frame();
        let layout = h.host.latest_layout();
        let prev_glass = layout.hits.iter()
            .filter(|(_, hit)| layout.parts.form_part(**hit).is_some_and(|p| p.item == crate::dialogs::DialogItem::ToolPreview))
            .map(|(r, _)| *r)
            .reduce(ctk_scene::Rect::union)
            .expect("landscape Insert Tools preview tiles");
        let picker = h.snap.tool_picker.as_deref().expect("tool picker open");
        let choice_labels: std::collections::BTreeSet<&str> = picker.choices.iter().map(|c| c.label.as_str()).collect();
        let mut visible_choices = std::collections::BTreeSet::new();
        let mut form_clip: Option<ctk_scene::Rect> = None;
        for cmd in &built.scene.display_list.commands {
            let DrawCmd::TextRun(run) = cmd else { continue };
            if !choice_labels.contains(run.text.as_ref()) { continue; }
            let [dx, dy] = world_translation(&built.scene.transforms, run.transform);
            let tr = ctk_scene::Rect::new(run.rect.x + dx, run.rect.y + dy, run.rect.width, run.rect.height);
            let Some(clip) = run.clip.and_then(|cid| built.scene.clips.get(cid)).map(|c| c.rect) else { continue };
            form_clip = Some(match form_clip {
                Some(prev) => prev.union(clip),
                None => clip,
            });
            if tr.x >= clip.x - 0.5 && tr.max_x() <= clip.max_x() + 0.5 && tr.y >= clip.y - 0.5 && tr.max_y() <= clip.max_y() + 0.5 {
                visible_choices.insert(run.text.to_string());
            }
        }
        let form_r = form_clip.expect("Insert Tools scroll viewport clip");
        assert!(prev_glass.intersect(form_r).is_empty(), "swapped={swapped}: preview ({prev_glass:?}) must not overlap form ({form_r:?})");
        if !swapped {
            assert!(prev_glass.max_x() <= form_r.x + 1.0, "preview sits on left when !swapped: prev={prev_glass:?} form={form_r:?}");
        } else {
            assert!(prev_glass.x >= form_r.max_x() - 1.0, "preview sits on right when swapped: prev={prev_glass:?} form={form_r:?}");
        }
        assert!(
            visible_choices.len() >= 4,
            "swapped={swapped}: at least 4 choice rows fit fully inside landscape scroll viewport ({form_r:?}): {visible_choices:?}"
        );
    }
}

#[test]
fn steer10_menu_scroll_survives_tap_across_all_pages_and_brushes_layers_sheets() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use crate::overlays::OverlayPart;
    use crate::panel_ctx::scroll_keys::OverlayScroll;
    use crate::panels::PanelPart;
    use layer_ui::{LayerAction, PhoneMenuRoute};
    use layer_ui_kit::components::form::{FormPart, FormTarget};

    let is_fullscreen_row = |a: Option<&UiAction>| matches!(
        a,
        Some(UiAction::Phone { action: PhoneAction::MenuActivate { action, .. } })
            if matches!(**action, UiAction::Invoke { command: CommandId::Fullscreen })
    );
    let menu_scroll_key = OverlayScroll::PhoneMenu.key();
    let mut h = PhoneHarness::new(Platform::Web, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    let view_route = h.snap.phone_menu.as_deref().unwrap().pages.iter()
        .find(|p| p.sections.iter().flatten().any(|r| is_fullscreen_row(r.action.as_ref())))
        .map(|p| p.id.clone())
        .expect("View page containing Full Screen");
    h.apply([UiAction::Phone { action: PhoneAction::MenuSelect { route: view_route.clone(), menu: None } }]);
    let built0 = h.frame();
    let binding = *h.host.latest_layout().scroll_bindings.get(&menu_scroll_key).expect("View page scroll binding");
    assert!(binding.max_scroll_y > 60.0, "View page overflows phone menu sheet: {}", binding.max_scroll_y);
    assert!(
        h.host.direct_scroll_targets().iter().any(|t| t.key == menu_scroll_key),
        "OverlayScroll::PhoneMenu registered in direct_scroll_targets"
    );

    let view_page = h.snap.phone_menu.as_deref().unwrap().pages.iter().find(|p| p.id == view_route).expect("View page");
    let fs_pos = view_page.sections.iter().enumerate().find_map(|(si, sec)| {
        sec.iter().enumerate().find_map(|(ri, row)| is_fullscreen_row(row.action.as_ref()).then_some([si, ri]))
    }).expect("Full Screen row in View page");
    let scroll_y = binding.max_scroll_y;
    let _ = h.host.sync_scroll_offset(menu_scroll_key, scroll_y);
    let built_scrolled = h.frame();
    let b_scrolled = *h.host.latest_layout().scroll_bindings.get(&menu_scroll_key).expect("scrolled binding");
    let fs_rect = h.menu_part_rect(PhoneMenuPart::Row(fs_pos)).expect("Full Screen hit rect after scrolling");
    assert!((h.host.scroll_offset(menu_scroll_key) - scroll_y).abs() < 0.5);
    assert!(
        (built_scrolled.scene.scrolls.get(b_scrolled.scroll_id).unwrap().offset.current()[1] - scroll_y).abs() < 0.5,
        "emitted ScrollNode preserves offset_y={scroll_y}"
    );
    let visible_pt = [
        fs_rect.x + fs_rect.width * 0.5,
        fs_rect.y + fs_rect.height * 0.5 - (scroll_y - b_scrolled.built_offset_y),
    ];
    assert!(b_scrolled.viewport_rect.contains(visible_pt), "Full Screen visible point {visible_pt:?} inside {:?}", b_scrolled.viewport_rect);

    let _ = h.touch(71, PointerPhase::Down, visible_pt, 4);
    let built_down = h.frame();
    let b_down = *h.host.latest_layout().scroll_bindings.get(&menu_scroll_key).expect("binding during press");
    assert!((h.host.scroll_offset(menu_scroll_key) - scroll_y).abs() < 0.5, "press down must not reset View scroll offset");
    assert!(
        (built_down.scene.scrolls.get(b_down.scroll_id).unwrap().offset.current()[1] - scroll_y).abs() < 0.5,
        "press feedback rebuild must not emit ScrollNode.offset_y == 0"
    );
    let up_actions: Vec<_> = h.touch(71, PointerPhase::Up, visible_pt, 16).into_ui_actions().collect();
    assert!(
        up_actions.iter().any(|a| match a {
            UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } } => is_fullscreen_row(Some(action)),
            other => is_fullscreen_row(Some(other)),
        }),
        "tapping scrolled Full Screen activates Fullscreen, not ResetView: {up_actions:?}"
    );
    assert!((h.host.scroll_offset(menu_scroll_key) - scroll_y).abs() < 0.5, "scroll offset unchanged after release");
    let _ = built0;

    let mut wheel_h = PhoneHarness::new(Platform::Web, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    wheel_h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    wheel_h.apply([UiAction::Phone { action: PhoneAction::MenuSelect { route: view_route.clone(), menu: None } }]);
    let _built_w = wheel_h.frame();
    let wb = *wheel_h.host.latest_layout().scroll_bindings.get(&menu_scroll_key).expect("wheel View binding");
    let _ = wheel_h.host.scroll_event_for_scene(
        ctk::ScrollInput::new(PhoneHarness::center(wb.viewport_rect), [0.0, scroll_y], wheel_h.now + 8 * MS),
        0,
        None,
    );
    let w_off = wheel_h.host.scroll_offset(menu_scroll_key);
    assert!(w_off > 20.0, "wheel scroll moves View page: {w_off}");
    let _ = wheel_h.frame();
    assert!((wheel_h.host.scroll_offset(menu_scroll_key) - w_off).abs() < 0.5, "frame preserves wheel scroll offset");

    let all_routes: Vec<PhoneMenuRoute> = h.snap.phone_menu.as_deref().unwrap().pages.iter().map(|p| p.id.clone()).collect();
    let mut tested_menu_pages = 0usize;
    for route in all_routes {
        let mut ph = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
        ph.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        if route.page.is_some() || !route.path.is_empty() {
            ph.apply([UiAction::Phone { action: PhoneAction::MenuSelect { route: route.clone(), menu: None } }]);
        }
        let _ = ph.frame();
        let Some(b) = ph.host.latest_layout().scroll_bindings.get(&menu_scroll_key).copied() else { continue };
        if b.max_scroll_y <= 20.0 { continue; }
        let off = b.max_scroll_y;
        let _ = ph.host.sync_scroll_offset(menu_scroll_key, off);
        assert!((ph.host.scroll_offset(menu_scroll_key) - off).abs() < 0.5);
        let _ = ph.frame();
        let b2 = *ph.host.latest_layout().scroll_bindings.get(&menu_scroll_key).expect("scrolled page binding");
        let Some(page) = ph.snap.phone_menu.as_deref().and_then(|v| v.pages.iter().find(|p| p.id == route)) else { continue };
        let target_row = page.sections.iter().enumerate().flat_map(|(si, sec)| {
            sec.iter().enumerate().map(move |(ri, row)| ([si, ri], row))
        }).rev().find_map(|(pos, row)| {
            let expected = row.target.clone()
                .map(|r| UiAction::Phone { action: PhoneAction::MenuSelect { route: r, menu: Some(ph.snap.layout.phone.menu_serial) } })
                .or_else(|| row.action.clone())?;
            if !row.enabled { return None; }
            let rect = ph.menu_part_rect(PhoneMenuPart::Row(pos))?;
            let pt = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5 - (off - b2.built_offset_y)];
            b2.viewport_rect.contains(pt).then_some((pt, expected, row.target.is_none()))
        });
        let Some((pt, expected, stays_on_page)) = target_row else { continue };
        let _ = ph.touch(72, PointerPhase::Down, pt, 4);
        let _ = ph.frame();
        assert!((ph.host.scroll_offset(menu_scroll_key) - off).abs() < 0.5, "route {:?} press preserved offset", route.name());
        let acts: Vec<_> = ph.touch(72, PointerPhase::Up, pt, 16).into_ui_actions().map(|a| match a {
            UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } } => *action,
            other => other,
        }).collect();
        assert!(acts.contains(&expected), "route {:?} tapped scrolled item emitted {:?}, got {acts:?}", route.name(), expected);
        if stays_on_page {
            assert!((ph.host.scroll_offset(menu_scroll_key) - off).abs() < 0.5, "route {:?} offset unchanged after release", route.name());
        }
        tested_menu_pages += 1;
    }
    assert!(tested_menu_pages >= 2, "covered multiple scrollable Menu pages: {tested_menu_pages}");

    let mut bh = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    let brush_tile = bh.snap.phone_bar.as_deref().unwrap().tiles.iter()
        .find(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush })))
        .map(|t| t.id).expect("DrawingBrush tile");
    bh.apply([UiAction::Phone { action: PhoneAction::ActivateTile { id: brush_tile } }]);
    let _ = bh.frame();
    let brush_scroll = OverlayScroll::BrushLibraryRows.key();
    let bb = *bh.host.latest_layout().scroll_bindings.get(&brush_scroll).expect("Brushes sheet scroll binding");
    if bb.max_scroll_y > 20.0 {
        let off = bb.max_scroll_y.min(120.0);
        let _ = bh.host.sync_scroll_offset(brush_scroll, off);
        assert!((bh.host.scroll_offset(brush_scroll) - off).abs() < 0.5);
        let built_b = bh.frame();
        let bb2 = *bh.host.latest_layout().scroll_bindings.get(&brush_scroll).expect("scrolled Brushes binding");
        assert!((built_b.scene.scrolls.get(bb2.scroll_id).unwrap().offset.current()[1] - off).abs() < 0.5);
        let (target_brush, brush_rect) = bh.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            let id = bh.host.latest_layout().parts.with_overlay(*hit, |p| match p {
                OverlayPart::Form(FormPart { item: DialogItem::Brush(BrushItem::Library(LibraryItem::Brush(id))), target: FormTarget::Activate }) => Some(*id),
                _ => None,
            }).flatten()?;
            let vis = ctk_scene::Rect::new(r.x, r.y - (off - bb2.built_offset_y), r.width, r.height);
            (vis.y >= bb2.viewport_rect.y + 4.0 && vis.max_y() <= bb2.viewport_rect.max_y() - 4.0).then_some((id, vis))
        }).expect("visible scrolled brush row");
        let pt = PhoneHarness::center(brush_rect);
        let _ = bh.touch(73, PointerPhase::Down, pt, 4);
        let _ = bh.frame();
        assert!((bh.host.scroll_offset(brush_scroll) - off).abs() < 0.5, "Brushes press preserved offset");
        let acts: Vec<_> = bh.touch(73, PointerPhase::Up, pt, 16).into_ui_actions().collect();
        assert!(
            acts.iter().any(|a| matches!(a, UiAction::BrushLibrary { .. }) || matches!(a, UiAction::SelectBrush { .. })),
            "Brushes scrolled tap activated brush {target_brush}: {acts:?}"
        );
        assert!((bh.host.scroll_offset(brush_scroll) - off).abs() < 0.5, "Brushes offset unchanged after release");
    }

    let mut lh = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    for _ in 0..14 {
        lh.session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    }
    lh.publish();
    lh.settle();
    let layers_tile = lh.snap.phone_bar.as_deref().unwrap().tiles.iter()
        .find(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::Panel { panel: Panel::Layers })))
        .map(|t| t.id).expect("Layers tile");
    lh.apply([UiAction::Phone { action: PhoneAction::ActivateTile { id: layers_tile } }]);
    let _ = lh.frame();
    let (layers_scroll, lb) = lh.host.latest_layout().scroll_bindings.iter()
        .find(|(_, b)| b.max_scroll_y > 40.0)
        .map(|(k, b)| (*k, *b))
        .expect("Layers sheet scroll binding");
    let loff = lb.max_scroll_y.min(180.0);
    let _ = lh.host.sync_scroll_offset(layers_scroll, loff);
    assert!((lh.host.scroll_offset(layers_scroll) - loff).abs() < 0.5);
    let built_l = lh.frame();
    let lb2 = *lh.host.latest_layout().scroll_bindings.get(&layers_scroll).expect("scrolled Layers binding");
    assert!((built_l.scene.scrolls.get(lb2.scroll_id).unwrap().offset.current()[1] - loff).abs() < 0.5);
    let (target_layer, layer_rect) = lh.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        let id = lh.host.latest_layout().parts.with_panel(*hit, |panel, part| match (panel, part) {
            (Panel::Layers, PanelPart::LayerRow { id, .. }) => Some(*id),
            _ => None,
        }).flatten()?;
        let vis = ctk_scene::Rect::new(r.x, r.y - (loff - lb2.built_offset_y), r.width, r.height);
        (vis.y >= lb2.viewport_rect.y + 4.0 && vis.max_y() <= lb2.viewport_rect.max_y() - 4.0).then_some((id, vis))
    }).expect("visible scrolled layer row");
    let lpt = PhoneHarness::center(layer_rect);
    let _ = lh.touch(74, PointerPhase::Down, lpt, 4);
    let _ = lh.frame();
    assert!((lh.host.scroll_offset(layers_scroll) - loff).abs() < 0.5, "Layers press preserved offset");
    let lacts: Vec<_> = lh.touch(74, PointerPhase::Up, lpt, 16).into_ui_actions().collect();
    assert!(
        lacts.iter().any(|a| matches!(a.unscoped(), UiAction::Layer { action: LayerAction::SelectRow { id, .. } | LayerAction::Select { id, .. } } if *id == target_layer)),
        "Layers scrolled tap selected layer {target_layer}: {lacts:?}"
    );
    assert!((lh.host.scroll_offset(layers_scroll) - loff).abs() < 0.5, "Layers offset unchanged after release");
}

#[test]
fn steer10_web_phone_menu_footer_has_fullscreen_and_native_hosts_omit_it() {
    for platform in [Platform::Web, Platform::WebApple] {
        let mut h = PhoneHarness::new(platform, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
        h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        let _ = h.frame();
        let view = h.snap.phone_menu.as_deref().expect("phone menu open");
        let view_fs = view.pages.iter()
            .flat_map(|p| p.sections.iter().flatten())
            .find(|r| matches!(
                r.action.as_ref(),
                Some(UiAction::Phone { action: PhoneAction::MenuActivate { action, .. } })
                    if matches!(**action, UiAction::Invoke { command: CommandId::Fullscreen })
            ))
            .expect("View -> Full Screen row");
        let (fs_idx, fs_btn) = view.strip.iter().enumerate()
            .find(|(_, item)| item.action == Some(UiAction::Invoke { command: CommandId::Fullscreen }))
            .expect("Web phone Menu footer contains Full Screen");
        assert_eq!(fs_btn.label, view_fs.label);
        assert_eq!(fs_btn.selected, view_fs.selected);
        assert_eq!(fs_btn.icon.as_deref(), Some("layer-fullscreen-enter-symbolic"));
        let tip = layer_ui_kit::components::header::phone_menu::phone_menu_strip_tooltip(view, fs_idx);
        assert_eq!(tip, Some(view_fs.label.as_str()));
        let fs_rect = h.menu_part_rect(PhoneMenuPart::Strip(fs_idx)).expect("Full Screen footer hit");
        let acts = h.tap(PhoneHarness::center(fs_rect));
        assert!(
            acts.iter().any(|a| matches!(
                a,
                UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } }
                    if action.as_ref() == &UiAction::Invoke { command: CommandId::Fullscreen }
            )),
            "{platform:?}: footer Full Screen activates the same command as View -> Full Screen: {acts:?}"
        );
    }

    for (platform, vp) in [
        (Platform::Android, [390.0, 844.0]),
        (Platform::Ios, [390.0, 844.0]),
        (Platform::Gtk, [400.0, 844.0]),
    ] {
        let mut h = PhoneHarness::new(platform, vp, 1.0, WorkspacePreset::Illustrator);
        h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        let _ = h.frame();
        let view = h.snap.phone_menu.as_deref().expect("phone menu open");
        assert!(
            view.strip.iter().all(|item| item.action != Some(UiAction::Invoke { command: CommandId::Fullscreen })),
            "{platform:?}: native host omits Full Screen from Menu root footer: {:?}",
            view.strip.iter().map(|i| &i.label).collect::<Vec<_>>()
        );
    }
}

#[test]
fn steer10_bottom_tool_settings_bar_balanced_margins_and_tablet_unchanged() {
    use crate::panels::PanelPart;
    use layer_ui_kit::components::header::canvas_bar_control_rect;

    let count_page_dots = |cmds: &[DrawCmd], transforms: &ctk_scene::TransformTree, within: ctk_scene::Rect| {
        cmds.iter().filter(|cmd| match cmd {
            DrawCmd::QuadSdf { rect, transform, .. } if (rect.width - 3.0).abs() <= 0.25 && (rect.height - 3.0).abs() <= 0.25 => {
                let [dx, dy] = world_translation(transforms, *transform);
                within.contains(PhoneHarness::center(ctk_scene::Rect::new(rect.x + dx, rect.y + dy, rect.width, rect.height)))
            }
            _ => false,
        }).count()
    };

    let mut ph = PhoneHarness::new(Platform::Android, [412.0, 891.0], 1.0, WorkspacePreset::Illustrator);
    let ph_built = ph.frame();
    let bar_rect = ph.snap.bar_presentation(CanvasBarSlot::Settings)
        .and_then(|p| p.layout)
        .map(|l| layer_ui_kit::bounds_to_rect(l.bounds))
        .expect("Paint phone settings bar rect");
    let fit = ph.snap.settings_bar_fit.as_ref().as_ref().expect("Paint phone settings bar fit");
    assert!(fit.more.width > 0.0, "phone settings bar keeps More");
    assert_eq!(count_page_dots(&ph_built.scene.display_list.commands, &ph_built.scene.transforms, bar_rect), 0, "phone settings bar draws no page dots");
    let theme = layer_ui_kit::CapyTheme::light_default();
    let slider_rect = ph.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        ph.host.latest_layout().parts.with_panel(*hit, |panel, part| {
            (panel == Panel::ToolSettings && matches!(part, PanelPart::Slider { .. })).then_some(*r)
        }).flatten()
    }).expect("mounted phone bar slider hit rect");
    let slot_rect = fit.items.iter()
        .map(|e| layer_ui_kit::bounds_to_rect(e.bounds).translate(bar_rect.x, bar_rect.y))
        .find(|s| !s.intersect(slider_rect).is_empty())
        .expect("matching phone slider slot");
    assert_eq!(slider_rect, canvas_bar_control_rect(slot_rect, &theme));

    let assert_non_phone_bar = |label: &str, platform: Platform, vp: [f32; 2], try_filter: Option<&str>, expect_overflow: bool| {
        let mut session = test_session_with_preset(platform, [vp[0] as u32, vp[1] as u32], WorkspacePreset::Painter);
        if let Some(effect) = try_filter {
            session.dispatch(UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: effect.into() } }).unwrap();
        }
        let mut snap = apply_host_measurements(&mut session, vp, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(platform);
        host.set_reduced_motion(true);
        host.update_snapshot(snap.clone(), 0);
        let (mut seq, mut now) = (2u64, 0u64);
        let mut built = host.build_scene(vp, 1.0, Some(false), now);
        for _ in 0..8 {
            if built.actions.is_empty() { break; }
            for a in built.actions { session.dispatch(a).unwrap(); }
            seq += 1;
            now += MS;
            snap = snap_from(&mut session, Some(&snap), seq);
            host.update_snapshot(snap.clone(), now);
            built = host.build_scene(vp, 1.0, Some(false), now);
        }
        assert!(snap.layout.phone.resolve(&snap.layout.workspace.layout, vp).is_none(), "{label}: non-phone layout");
        let bar = snap.bar_presentation(CanvasBarSlot::Settings)
            .and_then(|p| p.layout)
            .map(|l| layer_ui_kit::bounds_to_rect(l.bounds))
            .expect("non-phone settings bar rect");
        let fit = snap.settings_bar_fit.as_ref().as_ref().expect("non-phone settings bar fit");
        let view = snap.bar_view(CanvasBarSlot::Settings).expect("non-phone bar view");
        assert!(fit.more.width > 0.0, "{label}: More stays present");
        assert_eq!(count_page_dots(&built.scene.display_list.commands, &built.scene.transforms, bar), 0, "{label}: non-phone bar draws no page dots");
        if expect_overflow {
            assert!(fit.items.len() < view.items.len(), "{label}: narrow bar leaves non-fitting items out");
        }
        let expected_h = theme.metrics.control_height;
        let expected_pad_y = (bar.height - expected_h) * 0.5;
        let expected_pad_x = expected_pad_y.min(5.0);
        let slider_hits: Vec<ctk_scene::Rect> = host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |panel, part| {
                (panel == Panel::ToolSettings && matches!(part, PanelPart::Slider { .. })).then_some(*r)
            }).flatten()
        }).collect();
        assert!(!slider_hits.is_empty(), "{label}: mounted bar sliders");
        for hit_r in &slider_hits {
            let slot = fit.items.iter()
                .map(|e| layer_ui_kit::bounds_to_rect(e.bounds).translate(bar.x, bar.y))
                .find(|s| !s.intersect(*hit_r).is_empty())
                .expect("matching bar slot");
            let expected = canvas_bar_control_rect(slot, &theme);
            assert!((hit_r.x - (slot.x + expected_pad_x)).abs() <= 0.5, "{label}: hit left pad {hit_r:?} in {slot:?}");
            assert!(((slot.max_x() - hit_r.max_x()) - expected_pad_x).abs() <= 0.5, "{label}: hit right pad {hit_r:?} in {slot:?}");
            assert!((hit_r.y - (slot.y + expected_pad_y)).abs() <= 0.5, "{label}: hit top pad {hit_r:?} in {slot:?}");
            assert!((hit_r.height - expected_h).abs() <= 0.5, "{label}: hit height {hit_r:?} vs {expected_h}");
            let painted_quad = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                DrawCmd::QuadSdf { rect, radii, transform, .. } => {
                    let [dx, dy] = world_translation(&built.scene.transforms, *transform);
                    let r = ctk_scene::Rect::new(rect.x + dx, rect.y + dy, rect.width, rect.height);
                    ((r.x - expected.x).abs() <= 0.5
                        && (r.y - expected.y).abs() <= 0.5
                        && (r.width - expected.width).abs() <= 0.5
                        && (r.height - expected.height).abs() <= 0.5)
                        .then_some((r, *radii))
                }
                _ => None,
            }).unwrap_or_else(|| panic!("{label}: painted slider quad matching main geometry {expected:?} (hit={hit_r:?})"));
            assert!(
                (painted_quad.1.0[0] - theme.metrics.radius.control).abs() <= 0.5,
                "{label}: slider corner radius {:?} matches main control radius {}",
                painted_quad.1,
                theme.metrics.radius.control,
            );
        }
    };
    assert_non_phone_bar("desktop", Platform::Gtk, [1400.0, 900.0], None, false);
    assert_non_phone_bar("tablet", Platform::Android, [1280.0, 800.0], None, false);
    assert_non_phone_bar("gtk-480x844-bloom", Platform::Gtk, [480.0, 844.0], Some("bloom"), true);
    assert_non_phone_bar("android-600x800-halftone", Platform::Android, [600.0, 800.0], Some("halftone"), false);
}

#[test]
fn steer10_workspace_swipe_monotonic_offscreen_exact_stride_and_zero_ghosting() {
    let run_case = |vp: [f32; 2], start_preset: WorkspacePreset, dir: f32, late_commit: bool, fast_flick: bool| {
        let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, start_preset);
        h.host.set_reduced_motion(false);
        let (id_sketch, id_paint) = ("builtin:workspace:painter", "builtin:workspace:illustrator");
        let switcher = SwitcherFixture::new(Platform::Android, &[
            (id_sketch, "Sketch", WorkspacePreset::Painter),
            (id_paint, "Paint", WorkspacePreset::Illustrator),
        ]);
        let active_id = if start_preset == WorkspacePreset::Painter { id_sketch } else { id_paint };
        let target_id = if start_preset == WorkspacePreset::Painter { id_paint } else { id_sketch };
        let target_tiles = switcher.grids[target_id].tiles.len();
        switcher.activate(&mut h, active_id);
        h.settle();

        let layout = h.layout();
        let landscape = layout.landscape;
        let axis = usize::from(landscape);
        let stride = layer_ui_kit::components::phone_sheet::phone_pager_stride(&layout);
        assert!((stride - vp[axis]).abs() < 0.5, "pager stride equals viewport page extent: {stride} vs {}", vp[axis]);
        let base_grid = layer_ui_kit::bounds_to_rect(layout.grid);
        let target_base_grid = layer_ui_kit::bounds_to_rect(layout.grid_for_count(target_tiles).2);
        let start = PhoneHarness::center(base_grid);
        let grid_panels = |built: &crate::BuiltScene| -> Vec<ctk_scene::Rect> {
            built.scene.display_list.commands.iter().filter_map(|cmd| {
                let DrawCmd::GlassPanel { rect, transform, .. } = cmd else { return None };
                let matches_start = (rect.width - base_grid.width).abs() < 1.5 && (rect.height - base_grid.height).abs() < 1.5;
                let matches_target = (rect.width - target_base_grid.width).abs() < 1.5 && (rect.height - target_base_grid.height).abs() < 1.5;
                if !matches_start && !matches_target { return None; }
                let [dx, dy] = world_translation(&built.scene.transforms, *transform);
                Some(ctk_scene::Rect::new(rect.x + dx, rect.y + dy, rect.width, rect.height))
            }).collect()
        };

        let mut committed = false;
        let mut comp = ctk::CompositorMotionState::default();
        let mut last_outgoing: Option<f32> = None;
        let mut last_outgoing_rect: Option<ctk_scene::Rect> = None;
        let mut outgoing_removed = false;
        let mut prev_panels: Vec<ctk_scene::Rect> = Vec::new();
        let mut check_frame = |h: &PhoneHarness, built: &crate::BuiltScene, committed_now: bool| {
            assert!(
                !comp.sync_from(&built.motion),
                "pager commit must not trigger compositor cross-fade"
            );
            assert!(
                built.motion.cross_fade_opacity(h.now).is_none(),
                "pager commit must not trigger compositor cross-fade"
            );
            let panels = grid_panels(built);
            assert!(panels.len() <= 2, "no grid layer drawn at two offsets in one frame: {panels:?}");
            let (out_r, in_r) = match panels.len() {
                1 if committed_now => (None, Some(panels[0])),
                1 => (Some(panels[0]), None),
                2 if committed_now => (Some(panels[0]), Some(panels[1])),
                2 => (Some(panels[1]), Some(panels[0])),
                _ => panic!("expected 1 or 2 grid panels, got {panels:?}"),
            };
            if let (Some(o), Some(i)) = (out_r, in_r) {
                let o_off = if landscape { o.y - base_grid.y } else { o.x - base_grid.x };
                let i_off = if landscape { i.y - target_base_grid.y } else { i.x - target_base_grid.x };
                assert!(
                    ((i_off - o_off).abs() - stride).abs() < 0.75,
                    "outgoing ({o_off}) and incoming ({i_off}) differ by exact stride ({stride})"
                );
            }
            if let Some(o) = out_r {
                assert!(!outgoing_removed, "outgoing grid reappeared after removal: {o:?}");
                let o_off = if landscape { o.y - base_grid.y } else { o.x - base_grid.x };
                if let Some(prev) = last_outgoing {
                    if dir < 0.0 {
                        assert!(o_off <= prev + 0.05, "outgoing moved backward: prev={prev} cur={o_off}");
                    } else {
                        assert!(o_off >= prev - 0.05, "outgoing moved backward: prev={prev} cur={o_off}");
                    }
                }
                last_outgoing = Some(o_off);
                last_outgoing_rect = Some(o);
            } else if let Some(prev_r) = last_outgoing_rect {
                let off_screen = if dir < 0.0 {
                    (if landscape { prev_r.max_y() } else { prev_r.max_x() }) <= 0.5
                } else {
                    (if landscape { prev_r.y } else { prev_r.x }) >= vp[axis] - 0.5
                };
                assert!(off_screen, "outgoing removed before strictly off screen: last={prev_r:?} vp={vp:?}");
                outgoing_removed = true;
            }
            if !built.scene.full_redraw && panels != prev_panels {
                let vp_rect = ctk_scene::Rect::from_size(vp);
                for p in &panels {
                    let vis = p.intersect(vp_rect);
                    if !vis.is_empty() {
                        assert_covers_rect(&built.scene.dirty_rects, vis, "pager frame dirty covers visible grid");
                    }
                }
            }
            prev_panels = panels;
        };

        let _ = h.touch(81, PointerPhase::Down, start, 0);
        let drag_dist = if fast_flick { 90.0 } else { 150.0 };
        let steps = if fast_flick { 3usize } else { 10usize };
        let dt = 16u64;
        for step in 1..=steps {
            let frac = step as f32 / steps as f32;
            let mut pt = start;
            pt[axis] += dir * drag_dist * frac;
            let _ = h.touch(81, PointerPhase::Move, pt, dt);
            let built = h.host.build_scene(vp, 1.0, Some(false), h.now);
            check_frame(&h, &built, committed);
        }
        let mut end = start;
        end[axis] += dir * (drag_dist + if fast_flick { 40.0 } else { 12.8 });
        let rel = h.touch(81, PointerPhase::Up, end, dt);
        let switch_target = rel.ui_actions().find_map(|a| match a {
            UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { target, .. } } => Some(target.clone()),
            _ => None,
        });
        assert_eq!(switch_target.as_deref(), Some(target_id), "release commits workspace switch");
        h.session.dispatch(UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { target: target_id.into(), adoption_serial: None } }).unwrap();
        h.publish();

        let commit_frame = if late_commit { 25usize } else { 1usize };
        for frame_i in 0..45usize {
            h.now += 16 * MS;
            if frame_i == commit_frame && !committed {
                let req_id = h.snap.host.requests.iter().find_map(|r| {
                    matches!(r.kind, layer_ui::HostRequestKind::Workspace { command: layer_ui::WorkspaceCommand::Switch { ref id } } if id == target_id).then_some(r.id)
                }).expect("pending workspace switch request");
                switcher.activate(&mut h, target_id);
                h.session.dispatch(UiAction::CompleteRequest { id: req_id, error: None }).unwrap();
                h.publish();
                committed = true;
            }
            let built = h.host.build_scene(vp, 1.0, Some(false), h.now);
            check_frame(&h, &built, committed);
        }
        assert!(committed && outgoing_removed, "workspace switch completed and outgoing settled strictly off screen");
    };

    run_case([390.0, 844.0], WorkspacePreset::Painter, -1.0, false, false);
    run_case([412.0, 891.0], WorkspacePreset::Illustrator, 1.0, true, true);
    run_case([844.0, 390.0], WorkspacePreset::Painter, -1.0, false, false);
}

#[test]
fn steer10_name_bar_matches_settings_bar_rect_and_crossfades_with_zero_rebuilds() {
    let _font_lock = crate::tests::lock_font_epoch();
    for vp in [[412.0, 891.0], [390.0, 844.0], [844.0, 390.0]] {
        let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Illustrator);
        h.host.set_reduced_motion(false);
        h.configure_two_workspaces();
        let _ = h.frame();
        let settings_rect = h.snap.bar_presentation(CanvasBarSlot::Settings)
            .and_then(|p| p.layout)
            .map(|l| layer_ui_kit::bounds_to_rect(l.bounds))
            .expect("Paint settings bar rect");

        let grid = h.layout().grid;
        let start = PhoneHarness::center(layer_ui_kit::bounds_to_rect(grid));
        let mut dragged = start;
        if h.layout().landscape { dragged[1] -= 32.0; } else { dragged[0] -= 32.0; }
        let _ = h.touch(85, PointerPhase::Down, start, 2);
        let _ = h.touch(85, PointerPhase::Move, dragged, 16);
        let mut fade_in = h.frame();
        let name_decl = fade_in.motion.declared_opacities().iter()
            .find(|o| o.key == ctk::hash_key("phone-name-bar-fade"))
            .copied()
            .expect("name bar fade-in declaration");
        let set_decl = fade_in.motion.declared_opacities().iter()
            .find(|o| o.key == ctk::hash_key("phone-settings-bar-name-fade"))
            .copied()
            .expect("settings bar fade-out declaration");
        assert_eq!(name_decl.started_ns, set_decl.started_ns, "crossfade starts on same timestamp in {vp:?}");
        let name_glass = glass_panels(&fade_in).into_iter()
            .find(|(_, eff)| *eff == name_decl.effect)
            .map(|(r, _)| r)
            .expect("PhoneNameBar glass rect during fade-in");
        for (a, b) in [
            (name_glass.x, settings_rect.x),
            (name_glass.y, settings_rect.y),
            (name_glass.width, settings_rect.width),
            (name_glass.height, settings_rect.height),
        ] {
            assert!((a - b).abs() <= 0.5, "vp={vp:?}: name bar {name_glass:?} must equal settings bar {settings_rect:?}");
        }
        let mut comp = ctk::CompositorMotionState::default();
        comp.sync_from(&fade_in.motion);
        for dt_ms in [0u64, 16, 48, 96, 160, 260] {
            let _ = comp.apply_and_step(name_decl.started_ns + dt_ms * MS, &mut fade_in.scene);
            let n_op = fade_in.scene.effects.effective_opacity(name_decl.effect);
            let s_op = fade_in.scene.effects.effective_opacity(set_decl.effect);
            assert!(
                (n_op + s_op - 1.0).abs() < 1e-4,
                "vp={vp:?} fade-in dt={dt_ms}ms: name({n_op}) + settings({s_op}) must sum to 1"
            );
        }
        let mut in_rebuilds = Vec::new();
        for _ in 0..4 {
            h.now += 16 * MS;
            let (_, mounted) = crate::tests::capture_mounted_builds(|| h.host.build_scene(vp, 1.0, Some(false), h.now));
            in_rebuilds.extend(mounted);
        }
        assert!(
            !in_rebuilds.contains(&crate::hit::ComponentKey::PhoneNameBar)
                && !in_rebuilds.contains(&crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, Panel::ToolSettings)),
            "vp={vp:?}: zero rebuilds during fade-in: {in_rebuilds:?}"
        );

        let _ = h.touch(85, PointerPhase::Up, start, 16);
        h.now += 800 * MS;
        let _ = h.frame();
        let wake = h.host.next_timer_ns().expect("name bar hold timer");
        h.now = wake + MS;
        let _ = h.host.tick_timers(h.now);
        let mut fade_out = h.frame();
        let name_out = fade_out.motion.declared_opacities().iter()
            .find(|o| o.key == ctk::hash_key("phone-name-bar-fade"))
            .copied()
            .expect("name bar fade-out declaration");
        let set_out = fade_out.motion.declared_opacities().iter()
            .find(|o| o.key == ctk::hash_key("phone-settings-bar-name-fade"))
            .copied()
            .expect("settings bar fade-in declaration");
        assert_eq!(name_out.started_ns, set_out.started_ns);
        let name_out_glass = glass_panels(&fade_out).into_iter()
            .find(|(_, eff)| *eff == name_out.effect)
            .map(|(r, _)| r)
            .expect("PhoneNameBar glass rect during fade-out");
        for (a, b) in [
            (name_out_glass.x, settings_rect.x),
            (name_out_glass.y, settings_rect.y),
            (name_out_glass.width, settings_rect.width),
            (name_out_glass.height, settings_rect.height),
        ] {
            assert!((a - b).abs() <= 0.5, "vp={vp:?}: fade-out name bar {name_out_glass:?} must equal settings bar {settings_rect:?}");
        }
        let mut comp_out = ctk::CompositorMotionState::default();
        comp_out.sync_from(&fade_out.motion);
        for dt_ms in [0u64, 16, 48, 96, 160, 260] {
            let _ = comp_out.apply_and_step(name_out.started_ns + dt_ms * MS, &mut fade_out.scene);
            let n_op = fade_out.scene.effects.effective_opacity(name_out.effect);
            let s_op = fade_out.scene.effects.effective_opacity(set_out.effect);
            assert!(
                (n_op + s_op - 1.0).abs() < 1e-4,
                "vp={vp:?} fade-out dt={dt_ms}ms: name({n_op}) + settings({s_op}) must sum to 1"
            );
        }
        let mut out_rebuilds = Vec::new();
        for _ in 0..4 {
            h.now += 16 * MS;
            let (_, mounted) = crate::tests::capture_mounted_builds(|| h.host.build_scene(vp, 1.0, Some(false), h.now));
            out_rebuilds.extend(mounted);
        }
        assert!(
            !out_rebuilds.contains(&crate::hit::ComponentKey::PhoneNameBar)
                && !out_rebuilds.contains(&crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, Panel::ToolSettings)),
            "vp={vp:?}: zero rebuilds during fade-out: {out_rebuilds:?}"
        );
    }
}

#[test]
fn steer10_phone_color_drawer_stacks_disjoint_grows_on_expand_and_keeps_history_inside() {
    use crate::panels::PanelPart;

    let collect_sections = |h: &PhoneHarness| {
        let layout = h.host.latest_layout();
        let mut wheel: Option<ctk_scene::Rect> = None;
        let mut color_box = ctk_scene::Rect::ZERO;
        let mut palettes_box = ctk_scene::Rect::ZERO;
        let mut swatches = Vec::new();
        let mut expand_btn: Option<ctk_scene::Rect> = None;
        for (r, hit) in layout.hits.iter() {
            if let Some((panel, part)) = layout.parts.panel(*hit) {
                match panel {
                    Panel::Color => {
                        color_box = if color_box.is_empty() { *r } else { color_box.union(*r) };
                        if matches!(part, PanelPart::ColorWheelStage { .. }) {
                            wheel = Some(*r);
                        }
                    }
                    Panel::Palettes => {
                        palettes_box = if palettes_box.is_empty() { *r } else { palettes_box.union(*r) };
                        if matches!(part, PanelPart::PaletteSwatch { .. }) {
                            swatches.push(*r);
                        }
                        if matches!(part, PanelPart::LocalButton { key } if key == ctk::hash_key((10u8, 0u64))) {
                            expand_btn = Some(*r);
                        }
                    }
                    _ => {}
                }
            }
        }
        let tree = h.host.build_accessibility_tree();
        let readout = tree.nodes.iter().find_map(|(_, n)| {
            (n.author_id() == Some("color-readout")).then(|| n.bounds()).flatten()
                .map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
        });
        (wheel.expect("ColorWheelStage rect"), color_box, palettes_box, swatches, readout, expand_btn)
    };

    for vp in [[412.0, 891.0], [390.0, 844.0], [844.0, 390.0]] {
        let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Illustrator);
        let color_tile = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
            .find(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::Color | ToolbarControl::Panel { panel: Panel::Color })))
            .map(|t| t.id).expect("Color tile");
        h.apply([UiAction::Phone { action: PhoneAction::ActivateTile { id: color_tile } }]);
        let _ = h.frame();
        let (wheel_open, color_open, pal_open, swatches_open, readout_open, _) = collect_sections(&h);
        if !pal_open.is_empty() {
            assert!(
                color_open.intersect(pal_open).is_empty(),
                "vp={vp:?} open: Color ({color_open:?}) and Palettes ({pal_open:?}) must be disjoint"
            );
        }
        if let Some(ro) = readout_open {
            for sw in &swatches_open {
                assert!(ro.intersect(*sw).is_empty(), "vp={vp:?} open: readout ({ro:?}) must not cover swatch ({sw:?})");
            }
        }

        if vp == [412.0, 891.0] {
            let center = PhoneHarness::center(wheel_open);
            let down: Vec<_> = h.touch(86, PointerPhase::Down, center, 4).into_ui_actions().collect();
            let up: Vec<_> = h.touch(86, PointerPhase::Up, center, 16).into_ui_actions().collect();
            assert!(
                down.iter().chain(&up).any(|a| matches!(a, UiAction::ScopedColorContact { .. })),
                "tap at wheel center hits Color wheel: down={down:?} up={up:?}"
            );
            assert!(
                down.iter().chain(&up).all(|a| !matches!(a, UiAction::Color { action: layer_ui::ColorAction::Library { .. } })),
                "tap at wheel center must not pick a palette swatch: down={down:?} up={up:?}"
            );
        }

        let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("Color sheet grip");
        let _ = h.tap(PhoneHarness::center(grip));
        h.now += 800 * MS;
        let _ = h.frame();
        let (wheel_exp, color_exp, pal_exp, swatches_exp, readout_exp, expand_btn_exp) = collect_sections(&h);
        assert!(!swatches_exp.is_empty(), "vp={vp:?} expanded: palette swatches rendered");
        assert!(
            color_exp.intersect(pal_exp).is_empty(),
            "vp={vp:?} expanded: Color ({color_exp:?}) and Palettes ({pal_exp:?}) must be disjoint"
        );
        if let Some(ro) = readout_exp {
            for sw in &swatches_exp {
                assert!(ro.intersect(*sw).is_empty(), "vp={vp:?} expanded: readout ({ro:?}) must not cover swatch ({sw:?})");
            }
        }
        assert!(
            (wheel_exp.width - wheel_open.width).abs() < 0.5,
            "vp={vp:?}: expanding must keep Color wheel size constant ({} vs {})",
            wheel_open.width,
            wheel_exp.width
        );
        if vp == [412.0, 891.0] {
            let built_before_exp = h.frame();
            let wheel_quads = |built: &crate::BuiltScene, wheel: ctk_scene::Rect| -> Vec<[u32; 4]> {
                built.scene.display_list.commands.iter().filter_map(|cmd| {
                    let DrawCmd::QuadSdf { rect, transform, .. } = cmd else { return None };
                    let [dx, dy] = world_translation(&built.scene.transforms, *transform);
                    let q = ctk_scene::Rect::new(rect.x + dx, rect.y + dy, rect.width, rect.height);
                    (!q.intersect(wheel).is_empty()).then_some(q.to_array().map(f32::to_bits))
                }).collect()
            };
            let wheel_quads_before = wheel_quads(&built_before_exp, wheel_exp);
            let exp_r = expand_btn_exp.expect("Expand color history button");
            let _ = h.tap(PhoneHarness::center(exp_r));
            let built_exp = h.frame();
            let (wheel_after, color_after, pal_after, _, _, expand_after) = collect_sections(&h);
            assert!(color_after.intersect(pal_after).is_empty(), "history expansion keeps Color and Palettes disjoint");
            assert_eq!(
                wheel_quads(&built_exp, wheel_after).len(),
                wheel_quads_before.len(),
                "expanding color history adds zero quads over Color wheel"
            );
            for cmd in &built_exp.scene.display_list.commands {
                let DrawCmd::QuadSdf { rect, transform, .. } = cmd else { continue };
                let [dx, dy] = world_translation(&built_exp.scene.transforms, *transform);
                let q = ctk_scene::Rect::new(rect.x + dx, rect.y + dy, rect.width, rect.height);
                if q.width > 18.0 && q.width < 48.0 && q.height > 18.0 && q.height < 48.0 && q.y >= color_after.max_y() {
                    assert!(
                        q.y >= pal_after.y - 1.0 && q.max_y() <= pal_after.max_y() + 1.0,
                        "expanded history tile ({q:?}) stays strictly inside Palettes ({pal_after:?})"
                    );
                }
            }
            let _ = h.tap(PhoneHarness::center(expand_after.expect("Collapse color history button")));
            let _ = h.frame();
        }
    }
}

#[test]
fn steer10_phone_zen_capy_matches_desktop_zen_capy_glass_tokens() {
    for dark in [false, true] {
        let dvp = [1440.0, 900.0];
        let mut dsession = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Painter);
        dsession.dispatch(UiAction::Invoke { command: CommandId::ZenMode }).unwrap();
        let mut dsnap = apply_host_measurements(&mut dsession, dvp, 1.0, 1);
        let mut dhost = WorkspaceHost::with_platform(Platform::Gtk);
        dhost.set_reduced_motion(true);
        dhost.update_snapshot(dsnap.clone(), 0);
        let (mut dseq, mut dnow) = (2u64, 0u64);
        let mut dbuilt = dhost.build_scene(dvp, 1.0, Some(dark), dnow);
        for _ in 0..4 {
            if dbuilt.actions.is_empty() { break; }
            for a in dbuilt.actions { dsession.dispatch(a).unwrap(); }
            dseq += 1;
            dnow += MS;
            dsnap = snap_from(&mut dsession, Some(&dsnap), dseq);
            dhost.update_snapshot(dsnap.clone(), dnow);
            dbuilt = dhost.build_scene(dvp, 1.0, Some(dark), dnow);
        }
        let d_zen_rect = dhost.latest_layout().hits.iter().find_map(|(r, hit)| {
            (dhost.latest_layout().parts.header(*hit) == Some(crate::header::HeaderPart::ZenButton)).then_some(*r)
        }).expect("desktop Zen Capy hit");
        let d_glass = dbuilt.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::GlassPanel { rect, tint, border_color, mode, .. } if !rect.intersect(d_zen_rect).is_empty() => Some((*tint, *border_color, *mode)),
            _ => None,
        }).expect("desktop Zen Capy glass");
        let d_icon_tint = dbuilt.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::Icon { rect, tint, .. } if !rect.intersect(d_zen_rect).is_empty() => Some(*tint),
            _ => None,
        }).expect("desktop Zen Capy icon");

        let mut ph = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
        ph.dark = dark;
        ph.apply([UiAction::Invoke { command: CommandId::ZenMode }]);
        let pbuilt = ph.frame();
        let capy_id = ph.snap.phone_bar.as_deref().unwrap().tiles.iter()
            .find(|t| t.kind == PhoneTileKind::Capy)
            .map(|t| t.id).expect("phone Zen Capy tile");
        let p_zen_rect = ph.part_rect(PhonePart::Tile(capy_id)).expect("phone Zen Capy hit");
        let p_glass = pbuilt.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::GlassPanel { rect, tint, border_color, mode, .. } if !rect.intersect(p_zen_rect).is_empty() => Some((*tint, *border_color, *mode)),
            _ => None,
        }).expect("phone Zen Capy glass");
        let p_icon_tint = pbuilt.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::Icon { rect, tint, .. } if !rect.intersect(p_zen_rect).is_empty() => Some(*tint),
            _ => None,
        }).expect("phone Zen Capy icon");
        assert_eq!(p_glass, d_glass, "dark={dark}: phone Zen Capy glass matches desktop Zen Capy");
        assert_eq!(p_icon_tint, d_icon_tint, "dark={dark}: phone Zen Capy icon tint matches desktop Zen Capy");
    }
}

#[test]
fn steer10_phone_gallery_title_toggles_sidebar_and_desktop_title_does_not() {
    use layer_ui::gallery::{GallerySidebarEntry, GallerySidebarKind};
    let sidebar_entry = || vec![GallerySidebarEntry {
        label: "Capy Canvas".into(),
        subtitle: None,
        count: Some(1),
        active: true,
        unavailable: false,
        depth: 0,
        kind: GallerySidebarKind::Location { folder: None, removable: false },
    }];

    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    let mut gal_snap = (*h.snap).clone();
    {
        let g = Arc::make_mut(&mut gal_snap.gallery);
        g.screen = ScreenMode::Gallery;
        g.path = vec![layer_ui::gallery::GalleryPathSegment { label: "Capy Canvas".into(), link: None }];
        g.sidebar = sidebar_entry();
    }
    h.snap = Arc::new(gal_snap);
    h.host.update_snapshot(h.snap.clone(), h.now);
    let _ = h.frame();
    h.now += 500 * MS;
    let built = h.frame();
    assert!(h.host.is_gallery_settled());
    assert!(!h.host.back_navigable());
    let title_rect = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
        DrawCmd::TextRun(run) if run.text.as_ref() == "Capy Canvas" && run.rect.y < 120.0 => Some(run.rect),
        _ => None,
    }).expect("phone gallery 'Capy Canvas' header title text");
    let capy_icon = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
        DrawCmd::Icon { rect, .. } if rect.y < 120.0 && rect.x < title_rect.x => Some(*rect),
        _ => None,
    }).expect("phone gallery Capy icon");
    let title_center = PhoneHarness::center(title_rect);
    assert!(title_center[0] > capy_icon.max_x() + 4.0, "title center {title_center:?} is distinct from Capy icon {capy_icon:?}");

    let _ = h.tap(title_center);
    let _ = h.frame();
    assert!(h.host.back_navigable(), "tapping phone gallery 'Capy Canvas' title opens sidebar");
    let _ = h.tap(title_center);
    let _ = h.frame();
    assert!(!h.host.back_navigable(), "tapping phone gallery 'Capy Canvas' title again closes sidebar");

    let dvp = [1440.0, 900.0];
    let mut dsession = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
    let mut dsnap = apply_host_measurements(&mut dsession, dvp, 1.0, 1);
    {
        let g = Arc::make_mut(&mut Arc::make_mut(&mut dsnap).gallery);
        g.screen = ScreenMode::Gallery;
        g.path = vec![layer_ui::gallery::GalleryPathSegment { label: "Capy Canvas".into(), link: None }];
        g.sidebar = sidebar_entry();
    }
    let mut dhost = WorkspaceHost::with_platform(Platform::Gtk);
    dhost.set_reduced_motion(true);
    dhost.update_snapshot(dsnap, 0);
    let _ = dhost.build_scene(dvp, 1.0, Some(false), 16 * MS);
    let dbuilt = dhost.build_scene(dvp, 1.0, Some(false), 500 * MS);
    if let Some(d_title) = dbuilt.scene.display_list.commands.iter().find_map(|cmd| match cmd {
        DrawCmd::TextRun(run) if run.text.as_ref() == "Capy Canvas" && run.rect.y < 120.0 => Some(run.rect),
        _ => None,
    }) {
        let capy_hit = dhost.latest_layout().hits.iter().find_map(|(r, hit)| {
            (dhost.latest_layout().parts.gallery(*hit) == Some(layer_ui_kit::components::gallery::GalleryPart::Capy)).then_some(*r)
        }).expect("desktop gallery Capy hit");
        assert!(
            !capy_hit.contains(PhoneHarness::center(d_title)),
            "desktop gallery title center ({d_title:?}) is not bound to Capy sidebar toggle ({capy_hit:?})"
        );
    }
}

#[test]
fn phone_edge_rail_moves_lockstep_200px_away_from_strip() {
    let run_drag = |offset_x: f32| -> f32 {
        let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
        let _ = h.frame();
        let initial = h.session.state().brush.diameter;
        let thumb = h.part_rect(PhonePart::Slider(0)).expect("phone size slider thumb");
        let start = PhoneHarness::center(thumb);
        let dir = if h.layout().slider_edge == layer_ui::Edge::Right { -1.0 } else { 1.0 };
        let end = [start[0] + dir * offset_x, start[1] - 48.0];
        let mut actions: Vec<UiAction> = h.touch(1, PointerPhase::Down, start, 10).into_ui_actions().collect();
        actions.extend(h.touch(1, PointerPhase::Move, [start[0] + dir * offset_x, start[1]], 10).into_ui_actions());
        actions.extend(h.touch(1, PointerPhase::Move, end, 10).into_ui_actions());
        actions.extend(h.touch(1, PointerPhase::Up, end, 10).into_ui_actions());
        h.apply(actions);
        let next = h.session.state().brush.diameter;
        assert!(next > initial, "drag up must increase size: {initial} -> {next}");
        next
    };

    let on_strip = run_drag(0.0);
    let away_200 = run_drag(200.0);
    assert!((on_strip - away_200).abs() < 1e-3, "on_strip={on_strip} away_200={away_200}");
}

#[test]
fn review10_name_bar_single_rect_keeps_both_faces_zero_rebuilds_and_compositor_sync() {
    let _font_lock = crate::tests::lock_font_epoch();
    let rect_eq = |a: ctk_scene::Rect, b: ctk_scene::Rect, label: &str| {
        for (x, y) in [(a.x, b.x), (a.y, b.y), (a.width, b.width), (a.height, b.height)] {
            assert!((x - y).abs() <= 0.5, "{label}: {a:?} must equal {b:?}");
        }
    };
    let (id_sketch, id_paint) = ("builtin:workspace:painter", "builtin:workspace:illustrator");

    for vp in [[412.0, 891.0], [844.0, 390.0]] {
        let switcher = SwitcherFixture::new(Platform::Android, &[
            (id_sketch, "Sketch", WorkspacePreset::Painter),
            (id_paint, "Paint", WorkspacePreset::Illustrator),
        ]);
        let mut paint_ref = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Illustrator);
        switcher.activate(&mut paint_ref, id_paint);
        paint_ref.settle();
        let _ = paint_ref.frame();
        let expected_rect = paint_ref.snap.bar_presentation(CanvasBarSlot::Settings)
            .and_then(|p| p.layout)
            .map(|l| layer_ui_kit::bounds_to_rect(l.bounds))
            .expect("reference Paint settings bar rect");

        for (case_label, start_preset, start_id, target_id, dir) in [
            ("Paint->Sketch", WorkspacePreset::Illustrator, id_paint, id_sketch, 1.0f32),
            ("Sketch->Paint", WorkspacePreset::Painter, id_sketch, id_paint, -1.0f32),
        ] {
            let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, start_preset);
            h.host.set_reduced_motion(false);
            switcher.activate(&mut h, start_id);
            h.settle();
            let _ = h.frame();

            let layout = h.layout();
            let axis = usize::from(layout.landscape);
            let start = PhoneHarness::center(layer_ui_kit::bounds_to_rect(layout.grid));
            let mut comp = ctk::CompositorMotionState::default();
            let _ = h.touch(91, PointerPhase::Down, start, 2);

            let mut move_rebuilds = Vec::new();
            let mut settings_move_rebuilds = Vec::new();
            let mut cur = start;
            for step in 1..=3usize {
                cur[axis] += dir * 30.0;
                let _ = h.touch(91, PointerPhase::Move, cur, 16);
                let (mut built, mounted) = crate::tests::capture_mounted_builds(|| {
                    h.host.build_scene(vp, 1.0, Some(false), h.now)
                });
                settings_move_rebuilds.extend(mounted.iter().filter(|k| {
                    matches!(k, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, Panel::ToolSettings))
                }).cloned());
                if step >= 2 {
                    move_rebuilds.extend(mounted);
                }
                let _ = comp.sync_from(&built.motion);
                let name_decl = built.motion.declared_opacities().iter()
                    .find(|o| o.key == ctk::hash_key("phone-name-bar-fade"))
                    .copied()
                    .expect("name bar fade-in declaration during swipe");
                let name_glass = glass_panels(&built).into_iter()
                    .find(|(_, eff)| *eff == name_decl.effect)
                    .map(|(r, _)| r)
                    .expect("PhoneNameBar glass during move");
                rect_eq(name_glass, expected_rect, &format!("{case_label} vp={vp:?} move {step}"));
                if start_id == id_paint {
                    let set_decl = built.motion.declared_opacities().iter()
                        .find(|o| o.key == ctk::hash_key("phone-settings-bar-name-fade"))
                        .copied()
                        .expect("settings bar fade-out during Paint->Sketch move");
                    let _ = comp.apply_and_step(h.now, &mut built.scene);
                    let n_op = built.scene.effects.effective_opacity(name_decl.effect);
                    let s_op = built.scene.effects.effective_opacity(set_decl.effect);
                    assert!(
                        (n_op + s_op - 1.0).abs() < 1e-3,
                        "{case_label} vp={vp:?} move {step}: compositor opacities {n_op} + {s_op} != 1"
                    );
                }
            }
            assert!(
                settings_move_rebuilds.is_empty(),
                "{case_label} vp={vp:?}: zero SettingsBar rebuilds starting from Move 1: {settings_move_rebuilds:?}"
            );
            assert!(
                !move_rebuilds.contains(&crate::hit::ComponentKey::PhoneNameBar)
                    && !move_rebuilds.contains(&crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, Panel::ToolSettings)),
                "{case_label} vp={vp:?}: zero rebuilds during moves 2..3: {move_rebuilds:?}"
            );

            let mut end = start;
            end[axis] += dir * 130.0;
            let rel = h.touch(91, PointerPhase::Up, end, 16);
            let target = rel.ui_actions().find_map(|a| match a {
                UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { target, .. } } => Some(target.clone()),
                _ => None,
            });
            assert_eq!(target.as_deref(), Some(target_id), "{case_label} vp={vp:?}: release switches workspace");
            h.session.dispatch(UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { target: target_id.into(), adoption_serial: None } }).unwrap();
            h.publish();
            let (built_rel, mounted_rel) = crate::tests::capture_mounted_builds(|| {
                h.host.build_scene(vp, 1.0, Some(false), h.now)
            });
            let _ = comp.sync_from(&built_rel.motion);
            assert!(
                !mounted_rel.contains(&crate::hit::ComponentKey::PhoneNameBar)
                    && !mounted_rel.contains(&crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, Panel::ToolSettings)),
                "{case_label} vp={vp:?}: zero rebuilds of both faces on release: {mounted_rel:?}"
            );

            h.now += 32 * MS;
            let req_id = h.snap.host.requests.iter().find_map(|r| {
                matches!(r.kind, layer_ui::HostRequestKind::Workspace { command: layer_ui::WorkspaceCommand::Switch { ref id } } if id == target_id).then_some(r.id)
            }).expect("pending workspace switch request");
            switcher.activate(&mut h, target_id);
            h.session.dispatch(UiAction::CompleteRequest { id: req_id, error: None }).unwrap();
            h.publish();

            let (mut built_ack, mounted_ack) = crate::tests::capture_mounted_builds(|| {
                h.host.build_scene(vp, 1.0, Some(false), h.now)
            });
            let _ = comp.sync_from(&built_ack.motion);
            assert!(
                !mounted_ack.contains(&crate::hit::ComponentKey::PhoneNameBar)
                    && !mounted_ack.contains(&crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, Panel::ToolSettings)),
                "{case_label} vp={vp:?}: zero rebuilds of both faces on commit acknowledgement: {mounted_ack:?}"
            );
            let ack_name_decl = built_ack.motion.declared_opacities().iter()
                .find(|o| o.key == ctk::hash_key("phone-name-bar-fade"))
                .copied();
            let ack_name_glass = glass_panels(&built_ack).into_iter()
                .find(|(r, eff)| {
                    ack_name_decl.is_some_and(|d| *eff == d.effect)
                        || ((r.y - expected_rect.y).abs() <= 1.0 && (r.height - expected_rect.height).abs() <= 1.0)
                })
                .map(|(r, _)| r)
                .expect("PhoneNameBar glass immediately after acknowledgement");
            rect_eq(ack_name_glass, expected_rect, &format!("{case_label} vp={vp:?} post-ack"));

            if start_id == id_paint {
                let name_decl = ack_name_decl.expect("name bar still fading in at 32ms post-ack");
                let set_decl = built_ack.motion.declared_opacities().iter()
                    .find(|o| o.key == ctk::hash_key("phone-settings-bar-name-fade"))
                    .copied()
                    .expect("Paint->Sketch: SettingsBar stays alive through fade-out after Sketch acknowledgement");
                for dt_ms in [0u64, 16, 48, 96, 160, 260] {
                    let _ = comp.apply_and_step(name_decl.started_ns + dt_ms * MS, &mut built_ack.scene);
                    let n_op = built_ack.scene.effects.effective_opacity(name_decl.effect);
                    let s_op = built_ack.scene.effects.effective_opacity(set_decl.effect);
                    assert!(
                        (n_op + s_op - 1.0).abs() < 1e-3,
                        "{case_label} vp={vp:?} post-ack dt={dt_ms}ms: compositor {n_op} + {s_op} != 1"
                    );
                }
            }

            let mut settle_rebuilds = Vec::new();
            for _ in 0..30 {
                h.now += 16 * MS;
                let (built, mounted) = crate::tests::capture_mounted_builds(|| {
                    h.host.build_scene(vp, 1.0, Some(false), h.now)
                });
                let _ = comp.sync_from(&built.motion);
                settle_rebuilds.extend(mounted);
            }
            assert!(
                !settle_rebuilds.contains(&crate::hit::ComponentKey::PhoneNameBar)
                    && !settle_rebuilds.contains(&crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, Panel::ToolSettings)),
                "{case_label} vp={vp:?}: zero rebuilds of both faces across settle: {settle_rebuilds:?}"
            );

            let wake = h.host.next_timer_ns().expect("name bar hold timer");
            h.now = wake + MS;
            let _ = h.host.tick_timers(h.now);
            let mut fade_out = h.frame();
            let _ = comp.sync_from(&fade_out.motion);
            let name_out = fade_out.motion.declared_opacities().iter()
                .find(|o| o.key == ctk::hash_key("phone-name-bar-fade"))
                .copied()
                .expect("name bar fade-out declaration");
            let out_glass = glass_panels(&fade_out).into_iter()
                .find(|(_, eff)| *eff == name_out.effect)
                .map(|(r, _)| r)
                .expect("PhoneNameBar glass during fade-out");
            rect_eq(out_glass, expected_rect, &format!("{case_label} vp={vp:?} fade-out"));
            if target_id == id_paint {
                let set_out = fade_out.motion.declared_opacities().iter()
                    .find(|o| o.key == ctk::hash_key("phone-settings-bar-name-fade"))
                    .copied()
                    .expect("Sketch->Paint: SettingsBar fades in during name fade-out");
                for dt_ms in [0u64, 16, 48, 96, 160, 260] {
                    let _ = comp.apply_and_step(name_out.started_ns + dt_ms * MS, &mut fade_out.scene);
                    let n_op = fade_out.scene.effects.effective_opacity(name_out.effect);
                    let s_op = fade_out.scene.effects.effective_opacity(set_out.effect);
                    assert!(
                        (n_op + s_op - 1.0).abs() < 1e-3,
                        "{case_label} vp={vp:?} fade-out dt={dt_ms}ms: compositor {n_op} + {s_op} != 1"
                    );
                }
            }
            let mut out_rebuilds = Vec::new();
            for _ in 0..4 {
                h.now += 16 * MS;
                let (_, mounted) = crate::tests::capture_mounted_builds(|| {
                    h.host.build_scene(vp, 1.0, Some(false), h.now)
                });
                out_rebuilds.extend(mounted);
            }
            assert!(
                !out_rebuilds.contains(&crate::hit::ComponentKey::PhoneNameBar)
                    && !out_rebuilds.contains(&crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, Panel::ToolSettings)),
                "{case_label} vp={vp:?}: zero rebuilds of both faces during fade-out: {out_rebuilds:?}"
            );
        }
    }
}

#[test]
fn review10_short_phone_color_drawer_scrolls_and_reaches_saved_swatches() {
    use crate::panel_ctx::scroll_keys;
    use crate::panels::PanelPart;

    for (vp, extra_colors) in [
        ([320.0, 568.0], 0usize),
        ([568.0, 320.0], 0usize),
        ([640.0, 360.0], 45usize),
    ] {
        let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Illustrator);
        let palette_id = h.snap.brush.color_library.active;
        for i in 0..extra_colors {
            let color = layer_core::color::RgbColor::new(
                layer_core::color::RgbSpace::Srgb,
                [((i * 19) % 255) as f32 / 255.0, ((i * 53) % 255) as f32 / 255.0, ((i * 97) % 255) as f32 / 255.0, 1.0],
            ).unwrap();
            h.session.dispatch(UiAction::Color {
                action: layer_ui::ColorAction::Library {
                    action: layer_ui::ColorLibraryAction::Store {
                        palette: palette_id,
                        name: format!("Extra {i}"),
                        color,
                    },
                },
            }).unwrap();
        }
        if extra_colors > 0 {
            h.publish();
            h.settle();
        }
        let initial_count = h.snap.brush.color_library.active_palette().swatches.len();
        let last_swatch_id = h.snap.brush.color_library.active_palette().swatches.last().expect("last swatch").id;

        let color_tile = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
            .find(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::Color | ToolbarControl::Panel { panel: Panel::Color })))
            .map(|t| t.id).expect("Color tile");
        h.apply([UiAction::Phone { action: PhoneAction::ActivateTile { id: color_tile } }]);
        let _ = h.frame();

        let stops: &[&str] = if vp[0] > vp[1] { &["expanded"] } else { &["open", "expanded"] };
        for &stop in stops {
            if stop == "expanded" {
                let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("Color sheet grip");
                let _ = h.tap(PhoneHarness::center(grip));
                h.now += 800 * MS;
                let _ = h.frame();
            }
            let drawer_key = scroll_keys::OverlayScroll::PhoneDrawer.key();
            let palettes_key = scroll_keys::PALETTES;
            let _ = h.host.sync_scroll_offset(drawer_key, 0.0);
            let _ = h.host.sync_scroll_offset(palettes_key, 0.0);
            let _ = h.frame();

            let sheet_rect = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: crate::hit::DrawerId::Phone, .. }))
                .expect("phone Color drawer sheet rect");
            let layout = h.host.latest_layout();
            let mut color_box = ctk_scene::Rect::ZERO;
            let mut pal_box = ctk_scene::Rect::ZERO;
            for (r, hit) in layout.hits.iter() {
                if let Some((panel, _)) = layout.parts.panel(*hit) {
                    match panel {
                        Panel::Color => color_box = if color_box.is_empty() { *r } else { color_box.union(*r) },
                        Panel::Palettes => pal_box = if pal_box.is_empty() { *r } else { pal_box.union(*r) },
                        _ => {}
                    }
                }
            }
            if !color_box.is_empty() && !pal_box.is_empty() {
                assert!(color_box.intersect(pal_box).is_empty(), "vp={vp:?} {stop}: Color and Palettes disjoint");
            }

            let swipe_up = |h: &mut PhoneHarness, id: u64, x: f32, y_start: f32, y_end: f32| {
                let _ = h.touch(id, PointerPhase::Down, [x, y_start], 2);
                for step in 1..=8 {
                    let y = y_start + (y_end - y_start) * (step as f32 / 8.0);
                    let _ = h.touch(id, PointerPhase::Move, [x, y], 16);
                    let _ = h.host.build_scene(vp, 1.0, Some(false), h.now);
                }
                let _ = h.touch(id, PointerPhase::Up, [x, y_end], 16);
                let _ = h.frame();
            };
            {
                let start_layout = h.host.latest_layout();
                let drawer_scrollable = start_layout.scroll_bindings.get(&drawer_key).is_some_and(|b| b.max_scroll_y > 0.5);
                let pal_scrollable = start_layout.scroll_bindings.get(&palettes_key).is_some_and(|b| b.max_scroll_y > 0.5);
                assert!(
                    !(drawer_scrollable && pal_scrollable),
                    "vp={vp:?} {stop}: at most one vertical scroll owner may be active (drawer={drawer_scrollable}, palettes={pal_scrollable})"
                );
            }
            for pass in 0..4u64 {
                swipe_up(&mut h, 100 + pass, sheet_rect.x + 3.0, sheet_rect.max_y() - 16.0, sheet_rect.y + 24.0);
            }
            for key in [drawer_key, palettes_key] {
                if let Some(binding) = h.host.latest_layout().scroll_bindings.get(&key).copied()
                    && binding.max_scroll_y > 0.5
                {
                    let _ = h.host.sync_scroll_offset(key, binding.max_scroll_y);
                    let _ = h.frame();
                }
            }

            let layout_end = h.host.latest_layout();
            let drawer_binding = layout_end.scroll_bindings.get(&drawer_key).copied();
            let active_clip = layout_end.scroll_bindings.get(&palettes_key)
                .filter(|b| b.max_scroll_y > 0.5)
                .or(drawer_binding.as_ref())
                .map_or(sheet_rect, |b| b.viewport_rect.intersect(sheet_rect));
            let last_swatch_rect = layout_end.hits.iter().find_map(|(r, hit)| {
                let is_last = layout_end.parts.with_panel(*hit, |panel, part| {
                    panel == Panel::Palettes
                        && matches!(part, PanelPart::PaletteSwatch { id, .. } if *id == last_swatch_id)
                }) == Some(true);
                if !is_last { return None; }
                let shown = r.intersect(active_clip);
                (shown.width > 4.0 && shown.height > 4.0).then_some(shown)
            }).unwrap_or_else(|| panic!(
                "vp={vp:?} {stop} (count={initial_count}): last swatch id={last_swatch_id} must be visible inside {active_clip:?}"
            ));

            let acts = h.tap(PhoneHarness::center(last_swatch_rect));
            assert!(
                acts.iter().any(|a| matches!(
                    a,
                    UiAction::Color { action: layer_ui::ColorAction::Library { action: layer_ui::ColorLibraryAction::Use { id } } }
                        if *id == last_swatch_id
                )),
                "vp={vp:?} {stop} (count={initial_count}): tapping last swatch at {:?} selects id={last_swatch_id} (got {acts:?})",
                last_swatch_rect,
            );

            if let Some(binding) = drawer_binding
                && binding.max_scroll_y > 0.5
            {
                let _ = h.host.sync_scroll_offset(drawer_key, 0.0);
                let _ = h.frame();
                let before_count = h.snap.brush.color_library.active_palette().swatches.len();
                let outside_pts = [
                    [active_clip.x + 61.0, active_clip.max_y() + 12.0],
                    [active_clip.x + 24.0, (active_clip.y - 12.0).max(0.0)],
                    [69.0, 514.0],
                ];
                for pt in outside_pts {
                    if pt[0] >= vp[0] || pt[1] >= vp[1] { continue; }
                    let outside_acts = h.tap(pt);
                    assert!(
                        outside_acts.iter().all(|a| !matches!(
                            a,
                            UiAction::Color { action: layer_ui::ColorAction::Library { action: layer_ui::ColorLibraryAction::Store { .. } } }
                        )),
                        "vp={vp:?} {stop}: tap at {pt:?} outside visible Add must not store swatch: {outside_acts:?}"
                    );
                    if !active_clip.contains(pt) {
                        assert!(
                            outside_acts.iter().all(|a| !matches!(
                                a,
                                UiAction::Color { action: layer_ui::ColorAction::Library { action: layer_ui::ColorLibraryAction::Use { .. } } }
                            )),
                            "vp={vp:?} {stop}: tap at {pt:?} outside clip {active_clip:?} must not pick swatch: {outside_acts:?}"
                        );
                    }
                }
                assert_eq!(h.snap.brush.color_library.active_palette().swatches.len(), before_count);
            }
        }
    }
}

#[test]
fn steer10_portrait_sliders_default_right_and_follow_swap() {
    use layer_ui::Edge;

    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 2.0, WorkspacePreset::Painter);
    h.set_insets(ctk::WindowInsets {
        system_gestures: ctk::EdgeInsets { left: 24.0, right: 24.0, ..Default::default() },
        system_bars_visible: false,
        ..Default::default()
    });
    let _ = h.frame();

    for (swapped, expected_edge) in [(false, Edge::Right), (true, Edge::Left)] {
        if h.layout().swapped != swapped {
            h.apply([UiAction::Phone { action: PhoneAction::SwapSides }]);
            let _ = h.frame();
        }
        let layout = h.layout();
        assert!(!layout.landscape && layout.swapped == swapped);
        assert_eq!(layout.slider_edge, expected_edge);
        assert!(layout.grid.x < layout.viewport[0] * 0.25, "portrait grid stays top-left (swapped={swapped})");

        let thumb = h.part_rect(PhonePart::Slider(0)).expect("size slider thumb");
        let mid_y = PhoneHarness::center(thumb)[1];
        let edge_x = if expected_edge == Edge::Right { layout.viewport[0] - 10.0 } else { 10.0 };
        let other_x = layout.viewport[0] - edge_x;
        let excl = h.host.system_gesture_exclusions();
        assert!(
            excl.iter().any(|r| r.contains([edge_x, mid_y])),
            "swapped={swapped}: exclusions cover slider edge at ({edge_x}, {mid_y}): {excl:?}"
        );
        assert!(
            !excl.iter().any(|r| r.contains([other_x, mid_y])),
            "swapped={swapped}: opposite edge stays open for Back at ({other_x}, {mid_y}): {excl:?}"
        );

        let start = PhoneHarness::center(thumb);
        let _ = h.touch(95, PointerPhase::Down, start, 4);
        let built = h.frame();
        let preview_card = glass_panels(&built).into_iter()
            .map(|(r, _)| r)
            .find(|r| r.width >= 60.0 && r.height >= 60.0 && r.y > layout.grid.y + layout.grid.height)
            .expect("brush preview card while pressing slider");
        let strip_cx = PhoneHarness::center(thumb)[0];
        let card_cx = PhoneHarness::center(preview_card)[0];
        if expected_edge == Edge::Right {
            assert!(card_cx < strip_cx, "swapped={swapped}: preview card {preview_card:?} opens left of right rail {thumb:?}");
        } else {
            assert!(card_cx > strip_cx, "swapped={swapped}: preview card {preview_card:?} opens right of left rail {thumb:?}");
        }
        let _ = h.touch(95, PointerPhase::Up, start, 16);
        let _ = h.frame();
    }

    let mut land = PhoneHarness::new(Platform::Android, [844.0, 390.0], 2.0, WorkspacePreset::Painter);
    assert!(land.layout().landscape && land.layout().slider_edge == Edge::Right);
    land.apply([UiAction::Phone { action: PhoneAction::SwapSides }]);
    assert!(land.layout().landscape && land.layout().slider_edge == Edge::Left);
}

#[test]
fn review10c_cancelled_swipe_then_fill_shows_fill_immediately_and_pairs_width() {
    let vp = [412.0, 891.0];
    let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Photographer);
    h.host.set_reduced_motion(false);
    let (id_sketch, id_photo) = ("builtin:workspace:painter", "builtin:workspace:photographer");
    let switcher = SwitcherFixture::new(Platform::Android, &[
        (id_sketch, "Sketch", WorkspacePreset::Painter),
        (id_photo, "Photo", WorkspacePreset::Photographer),
    ]);
    switcher.activate(&mut h, id_photo);
    h.settle();
    let _ = h.frame();

    let brush_bar = h.snap.bar_presentation(CanvasBarSlot::Settings)
        .and_then(|p| p.layout)
        .map(|l| layer_ui_kit::bounds_to_rect(l.bounds))
        .expect("Brush settings bar rect");
    let start = PhoneHarness::center(layer_ui_kit::bounds_to_rect(h.layout().grid));
    let _ = h.touch(101, PointerPhase::Down, start, 2);
    let _ = h.touch(101, PointerPhase::Move, [start[0] + 18.0, start[1]], 16);
    let _ = h.frame();
    let _ = h.touch(101, PointerPhase::Move, start, 16);
    let _ = h.frame();
    let _ = h.touch(101, PointerPhase::Up, start, 16);
    let _ = h.frame();

    let fill_id = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
        .find(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::ToolSlot { slot: layer_ui::ToolSlotId::Fill })))
        .map(|t| t.id)
        .expect("Photo Fill tile");
    let fill_rect = h.part_rect(PhonePart::Tile(fill_id)).expect("Fill tile hit rect");
    let tap_acts = h.tap(PhoneHarness::center(fill_rect));
    assert!(!tap_acts.is_empty(), "tapping Fill tile emits action");
    h.apply(tap_acts);
    let built_66 = h.frame();

    let fill_bar = h.snap.bar_presentation(CanvasBarSlot::Settings)
        .and_then(|p| p.layout)
        .map(|l| layer_ui_kit::bounds_to_rect(l.bounds))
        .expect("Fill settings bar rect");
    assert!(
        (fill_bar.width - brush_bar.width).abs() > 5.0,
        "Fill bar {fill_bar:?} should differ in width from Brush bar {brush_bar:?}"
    );
    let runs_66 = text_runs(&built_66);
    assert!(
        runs_66.iter().any(|t| t.contains("Tolerance")),
        "66ms after Fill tap must show Fill controls immediately, got {runs_66:?}"
    );
    let live_bar_hits = h.host.latest_layout().hits.iter().filter(|(_, hit)| {
        h.host.latest_layout().parts.with_panel(**hit, |panel, _| panel == Panel::ToolSettings) == Some(true)
    }).count();
    assert!(live_bar_hits > 0, "Fill settings bar must expose live hit targets immediately");
    let close = layer_ui_kit::CAPY_METRICS.motion.popup().close.as_nanos() as u64;
    let faded = (0..=close / (16 * MS)).map(|_| h.frame()).last().expect("frames after the crossfade");
    assert!(
        !text_runs(&faded).iter().any(|t| t.contains("Texture strength")),
        "the Brush settings fade out like a menu closes and leave no stale text, got {:?}", text_runs(&faded)
    );

    let mut comp = ctk::CompositorMotionState::default();
    let _ = comp.sync_from(&built_66.motion);
    for _ in 0..25 {
        h.now += 16 * MS;
        let _ = h.host.build_scene(vp, 1.0, Some(false), h.now);
    }
    let wake = h.host.next_timer_ns().expect("name bar hold timer");
    h.now = wake + MS;
    let _ = h.host.tick_timers(h.now);
    let fade_out = h.frame();
    let name_out = fade_out.motion.declared_opacities().iter()
        .find(|o| o.key == ctk::hash_key("phone-name-bar-fade"))
        .copied()
        .expect("name bar fade-out on return to Fill");
    let name_glass = glass_panels(&fade_out).into_iter()
        .find(|(_, eff)| *eff == name_out.effect)
        .map(|(r, _)| r)
        .expect("name bar glass on return to Fill");
    assert!(
        (name_glass.width - fill_bar.width).abs() <= 0.5 && (name_glass.height - fill_bar.height).abs() <= 0.5,
        "name bar {name_glass:?} must match Fill settings bar {fill_bar:?} on return"
    );
}

#[test]
fn review10d_cancelled_swipe_then_crop_drops_stale_brush_bar_immediately() {
    let (id_sketch, id_paint, id_photo) = (
        "builtin:workspace:painter",
        "builtin:workspace:illustrator",
        "builtin:workspace:photographer",
    );
    let switcher = SwitcherFixture::new(Platform::Android, &[
        (id_sketch, "Sketch", WorkspacePreset::Painter),
        (id_paint, "Paint", WorkspacePreset::Illustrator),
        (id_photo, "Photo", WorkspacePreset::Photographer),
    ]);

    for vp in [[412.0, 891.0], [844.0, 390.0]] {
        for dark in [false, true] {
            let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Photographer);
            h.dark = dark;
            h.host.set_reduced_motion(false);
            switcher.activate(&mut h, id_photo);
            let mut ws = h.session.state().workspace.clone();
            ws.layout.insert_phone_tools(WorkspacePreset::Photographer, None, &[ToolbarControl::Command { command: CommandId::Crop }]).unwrap();
            h.apply([UiAction::RestoreWorkspace { workspace: Box::new(ws) }]);
            let init = h.frame();
            assert!(
                text_runs(&init).iter().any(|t| t.contains("Texture strength")),
                "vp={vp:?} dark={dark}: initial Photo Brush bar draws Texture strength: {:?}",
                text_runs(&init),
            );

            let layout = h.layout();
            let axis = usize::from(layout.landscape);
            let start = PhoneHarness::center(layer_ui_kit::bounds_to_rect(layout.grid));
            let mut moved = start;
            moved[axis] += 18.0;

            let _ = h.touch(111, PointerPhase::Down, start, 2);
            let _ = h.touch(111, PointerPhase::Move, moved, 16);
            let _ = h.host.build_scene(vp, 1.0, Some(dark), h.now);
            let _ = h.touch(111, PointerPhase::Move, start, 16);
            let _ = h.host.build_scene(vp, 1.0, Some(dark), h.now);
            let _ = h.touch(111, PointerPhase::Up, start, 16);
            let _ = h.host.build_scene(vp, 1.0, Some(dark), h.now);

            let crop_id = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
                .find(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Crop })))
                .map(|t| t.id)
                .expect("Photo Crop tile");
            let crop_rect = h.part_rect(PhonePart::Tile(crop_id)).expect("Crop tile hit rect");
            let crop_pt = PhoneHarness::center(crop_rect);
            let mut tap_acts: Vec<UiAction> = h.touch(112, PointerPhase::Down, crop_pt, 2).into_ui_actions().collect();
            tap_acts.extend(h.touch(112, PointerPhase::Up, crop_pt, 14).into_ui_actions());
            assert!(!tap_acts.is_empty(), "vp={vp:?} dark={dark}: tapping Crop tile emits action");
            for a in tap_acts {
                h.session.dispatch(a).unwrap();
            }
            h.publish();

            let built_66 = h.host.build_scene(vp, 1.0, Some(dark), h.now);
            let runs_66 = text_runs(&built_66);
            assert!(
                !runs_66.iter().any(|t| t.contains("Texture strength") || t == "100 %"),
                "vp={vp:?} dark={dark} 66ms: stale brush labels must not draw after Crop activates, got {runs_66:?}"
            );
            for a in built_66.actions {
                h.session.dispatch(a).unwrap();
            }
            h.publish();

            h.settle();
            let built_68 = h.host.build_scene(vp, 1.0, Some(dark), h.now);
            let runs_68 = text_runs(&built_68);
            assert!(
                runs_68.iter().any(|t| t == "Free"),
                "vp={vp:?} dark={dark} 68ms: Crop Free bar must be visible, got {runs_68:?}"
            );
            assert!(
                !runs_68.iter().any(|t| t.contains("Texture strength") || t == "100 %"),
                "vp={vp:?} dark={dark} 68ms: stale brush labels must not draw beside Crop Free, got {runs_68:?}"
            );
        }
    }
}

#[test]
fn review10c_palette_touch_vertical_reorder_and_invalid_drops_and_edge_scroll() {
    use crate::panel_ctx::scroll_keys;
    use crate::panels::PanelPart;

    fn add_extra_colors(session: &mut UiSession<DummyRenderer>, count: usize) {
        let palette_id = session.state().color_library.active;
        for i in 0..count {
            let color = layer_core::color::RgbColor::new(
                layer_core::color::RgbSpace::Srgb,
                [((i * 19) % 255) as f32 / 255.0, ((i * 53) % 255) as f32 / 255.0, ((i * 97) % 255) as f32 / 255.0, 1.0],
            ).unwrap();
            session.dispatch(UiAction::Color {
                action: layer_ui::ColorAction::Library {
                    action: layer_ui::ColorLibraryAction::Store {
                        palette: palette_id,
                        name: format!("Extra {i}"),
                        color,
                    },
                },
            }).unwrap();
        }
    }

    let swatch_rects_by_id = |host: &WorkspaceHost| -> Vec<(u64, ctk_scene::Rect)> {
        let layout = host.latest_layout();
        let mut out: Vec<(u64, ctk_scene::Rect)> = layout.hits.iter().filter_map(|(r, hit)| {
            layout.parts.with_panel(*hit, |panel, part| match (panel, part) {
                (Panel::Palettes, PanelPart::PaletteSwatch { id, .. }) => Some((*id, *r)),
                _ => None,
            }).flatten()
        }).collect();
        out.sort_by(|a, b| a.1.y.total_cmp(&b.1.y).then_with(|| a.1.x.total_cmp(&b.1.x)));
        out
    };

    {
        let vp = [390.0, 844.0];
        let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Illustrator);
        add_extra_colors(&mut h.session, 45);
        h.publish();
        h.settle();
        let color_tile = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
            .find(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::Color | ToolbarControl::Panel { panel: Panel::Color })))
            .map(|t| t.id).expect("Color tile");
        h.apply([UiAction::Phone { action: PhoneAction::ActivateTile { id: color_tile } }]);
        let _ = h.frame();
        let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. }))
            .expect("Color sheet grip");
        let _ = h.tap(PhoneHarness::center(grip));
        h.now += 800 * MS;
        let _ = h.frame();

        let drawer_key = scroll_keys::OverlayScroll::PhoneDrawer.key();
        let swatches_0 = swatch_rects_by_id(&h.host);
        let top_y = swatches_0[0].1.y;
        let cols = swatches_0.iter().take_while(|(_, r)| (r.y - top_y).abs() < 2.0).count();
        assert!(cols >= 6 && swatches_0.len() > cols, "390x844 stacked palette rows: cols={cols} total={}", swatches_0.len());
        let drawer_vp = h.host.latest_layout().scroll_bindings.get(&drawer_key).expect("drawer scroll binding").viewport_rect;
        let row1_bottom = swatches_0[cols].1.max_y();
        let start_scroll = if row1_bottom > drawer_vp.max_y() - 4.0 {
            let needed = (row1_bottom - (drawer_vp.max_y() - 12.0)).max(0.0);
            let _ = h.host.sync_scroll_offset(drawer_key, needed);
            let _ = h.frame();
            h.host.scroll_offset(drawer_key)
        } else {
            0.0
        };
        let swatches = swatch_rects_by_id(&h.host);
        let (target_id, target_rect) = swatches[0];
        let (drag_id, drag_rect) = swatches[cols];
        let p0 = PhoneHarness::center(drag_rect);
        let p1 = PhoneHarness::center(target_rect);

        let mut acts: Vec<UiAction> = h.touch(201, PointerPhase::Down, p0, 2).into_ui_actions().collect();
        for step in 1..=3 {
            let t = step as f32 / 3.0;
            let p = [p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t];
            acts.extend(h.touch(201, PointerPhase::Move, p, 16).into_ui_actions());
            let _ = h.frame();
        }
        acts.extend(h.touch(201, PointerPhase::Up, p1, 16).into_ui_actions());
        assert!((h.host.scroll_offset(drawer_key) - start_scroll).abs() < 0.01, "640x360 vertical touch swatch drag must not scroll drawer");
        assert!(
            acts.iter().any(|a| matches!(
                a,
                UiAction::Color { action: layer_ui::ColorAction::Library { action: layer_ui::ColorLibraryAction::Reorder { id, before, .. } } }
                    if *id == drag_id && *before == Some(target_id)
            )),
            "640x360 vertical touch drag must reorder swatch {drag_id} before {target_id}, got {acts:?}"
        );
        h.apply(acts);
        let _ = h.frame();
        assert_eq!(h.snap.brush.color_library.active_palette().swatches[0].id, drag_id);

        let before_order: Vec<u64> = h.snap.brush.color_library.active_palette().swatches.iter().map(|s| s.id).collect();
        let first_rect = swatch_rects_by_id(&h.host)[0].1;
        let wheel_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, part| {
                (panel == Panel::Color && matches!(part, PanelPart::ColorWheelStage { .. })).then_some(*r)
            }).flatten()
        }).expect("Color wheel hit rect");
        let wheel_center = PhoneHarness::center(wheel_rect);

        let mouse_drag = |h: &mut PhoneHarness, from: [f32; 2], to: [f32; 2]| -> Vec<UiAction> {
            let mut out = Vec::new();
            let ev = |phase, pos, now| PointerEvent::from_source(
                PointerSource::Mouse { button: ctk::MouseButton::Primary },
                phase,
                pos,
                vp,
                now,
            ).with_device_ns(now);
            h.now += 4 * MS;
            out.extend(h.host.dispatch_pointer(ev(PointerPhase::Down, from, h.now)).into_ui_actions());
            for step in 1..=3 {
                h.now += 16 * MS;
                let t = step as f32 / 3.0;
                let p = [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t];
                out.extend(h.host.dispatch_pointer(ev(PointerPhase::Move, p, h.now)).into_ui_actions());
                let _ = h.frame();
            }
            h.now += 16 * MS;
            out.extend(h.host.dispatch_pointer(ev(PointerPhase::Up, to, h.now)).into_ui_actions());
            out
        };

        let wheel_acts = mouse_drag(&mut h, PhoneHarness::center(first_rect), wheel_center);
        assert!(
            wheel_acts.iter().all(|a| !matches!(a, UiAction::Color { action: layer_ui::ColorAction::Library { action: layer_ui::ColorLibraryAction::Reorder { .. } } })),
            "dropping swatch on Color wheel must be a no-op, got {wheel_acts:?}"
        );
        assert_eq!(h.snap.brush.color_library.active_palette().swatches.iter().map(|s| s.id).collect::<Vec<_>>(), before_order);

        let touch_start = PhoneHarness::center(first_rect);
        let mut touch_wheel = Vec::new();
        touch_wheel.extend(h.touch(202, PointerPhase::Down, touch_start, 2).into_ui_actions());
        touch_wheel.extend(h.touch(202, PointerPhase::Move, [touch_start[0] + 18.0, touch_start[1]], 16).into_ui_actions());
        let _ = h.frame();
        touch_wheel.extend(h.touch(202, PointerPhase::Move, wheel_center, 16).into_ui_actions());
        let _ = h.frame();
        touch_wheel.extend(h.touch(202, PointerPhase::Up, wheel_center, 16).into_ui_actions());
        assert!(
            touch_wheel.iter().all(|a| !matches!(a, UiAction::Color { action: layer_ui::ColorAction::Library { action: layer_ui::ColorLibraryAction::Reorder { .. } } })),
            "touch-dropping swatch on Color wheel must be a no-op, got {touch_wheel:?}"
        );

        let max_scroll = h.host.latest_layout().scroll_bindings.get(&drawer_key).expect("drawer scroll binding").max_scroll_y;
        let _ = h.host.sync_scroll_offset(drawer_key, max_scroll);
        let _ = h.frame();
        let bottom_swatches = swatch_rects_by_id(&h.host);
        let src_rect = bottom_swatches.last().expect("visible bottom swatch").1;
        let footer_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, part| {
                (panel == Panel::Palettes && matches!(part, PanelPart::PaletteName { .. })).then_some(*r)
            }).flatten()
        }).expect("Palette footer name hit rect");
        let footer_acts = mouse_drag(&mut h, PhoneHarness::center(src_rect), PhoneHarness::center(footer_rect));
        assert!(
            footer_acts.iter().all(|a| !matches!(a, UiAction::Color { action: layer_ui::ColorAction::Library { action: layer_ui::ColorLibraryAction::Reorder { .. } } })),
            "dropping swatch on Palette footer must be a no-op, got {footer_acts:?}"
        );
    }

    for (label, platform, vp) in [
        ("gtk-1600x1000", Platform::Gtk, [1600.0, 1000.0]),
        ("android-1280x800", Platform::Android, [1280.0, 800.0]),
        ("ipad-768x1024", Platform::Ios, [768.0, 1024.0]),
    ] {
        let mut session = test_session_with_preset(platform, [vp[0] as u32, vp[1] as u32], WorkspacePreset::Illustrator);
        add_extra_colors(&mut session, 45);
        if let Some(group) = session.state().workspace.layout.panel_group(Panel::Palettes) {
            session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Palettes }).unwrap();
        }
        let mut snap = apply_host_measurements(&mut session, vp, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(platform);
        host.set_reduced_motion(true);
        host.update_snapshot(snap.clone(), 0);
        let mut now = 0u64;
        let mut seq = 2u64;
        let mut built = host.build_scene(vp, 1.0, Some(false), now);
        for _ in 0..6 {
            if built.actions.is_empty() { break; }
            for a in built.actions { session.dispatch(a).unwrap(); }
            seq += 1;
            now += MS;
            snap = snap_from(&mut session, Some(&snap), seq);
            host.update_snapshot(snap.clone(), now);
            built = host.build_scene(vp, 1.0, Some(false), now);
        }
        let swatches = swatch_rects_by_id(&host);
        let top_y = swatches[0].1.y;
        let cols = swatches.iter().take_while(|(_, r)| (r.y - top_y).abs() < 2.0).count();
        assert!(cols >= 4 && swatches.len() > cols, "{label}: docked Palettes swatches cols={cols} total={}", swatches.len());
        let (target_id, target_rect) = swatches[0];
        let (drag_id, drag_rect) = swatches[cols];
        let p0 = PhoneHarness::center(drag_rect);
        let p1 = PhoneHarness::center(target_rect);
        let touch = |phase, pos, now| PointerEvent::from_source(
            PointerSource::Touch { id: 301 },
            phase,
            pos,
            vp,
            now,
        ).with_device_ns(now);
        now += 4 * MS;
        let mut acts: Vec<UiAction> = host.dispatch_pointer(touch(PointerPhase::Down, p0, now)).into_ui_actions().collect();
        for step in 1..=3 {
            now += 16 * MS;
            let t = step as f32 / 3.0;
            let p = [p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t];
            acts.extend(host.dispatch_pointer(touch(PointerPhase::Move, p, now)).into_ui_actions());
            let _ = host.build_scene(vp, 1.0, Some(false), now);
        }
        now += 16 * MS;
        acts.extend(host.dispatch_pointer(touch(PointerPhase::Up, p1, now)).into_ui_actions());
        assert_eq!(host.scroll_offset(scroll_keys::PALETTES), 0.0, "{label}: vertical touch swatch drag must not scroll docked Palettes");
        assert!(
            acts.iter().any(|a| matches!(
                a,
                UiAction::Color { action: layer_ui::ColorAction::Library { action: layer_ui::ColorLibraryAction::Reorder { id, before, .. } } }
                    if *id == drag_id && *before == Some(target_id)
            )),
            "{label}: docked Palettes vertical touch drag must reorder {drag_id} before {target_id}, got {acts:?}"
        );
    }

    {
        let vp = [320.0, 568.0];
        let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Illustrator);
        add_extra_colors(&mut h.session, 45);
        h.publish();
        h.settle();
        let color_tile = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
            .find(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::Color | ToolbarControl::Panel { panel: Panel::Color })))
            .map(|t| t.id).expect("Color tile");
        h.apply([UiAction::Phone { action: PhoneAction::ActivateTile { id: color_tile } }]);
        let _ = h.frame();

        let drawer_key = scroll_keys::OverlayScroll::PhoneDrawer.key();
        let _ = h.host.sync_scroll_offset(drawer_key, 360.0);
        let _ = h.frame();
        let start_offset = h.host.scroll_offset(drawer_key);
        assert!((start_offset - 360.0).abs() <= 1.0, "starting outer offset={start_offset}");

        let drawer_vp = h.host.latest_layout().scroll_bindings.get(&drawer_key).expect("drawer scroll binding").viewport_rect;
        let swatches_start = swatch_rects_by_id(&h.host);
        let (drag_id, drag_rect) = swatches_start.iter()
            .copied()
            .find(|(_, r)| r.y >= drawer_vp.y + 8.0 && r.max_y() <= drawer_vp.max_y() - 40.0)
            .expect("visible swatch to drag at offset 360");
        let p0 = PhoneHarness::center(drag_rect);
        let edge_y = drawer_vp.max_y() - 2.0;
        let ev = |phase, pos, now| PointerEvent::from_source(
            PointerSource::Mouse { button: ctk::MouseButton::Primary },
            phase,
            pos,
            vp,
            now,
        ).with_device_ns(now);
        h.now += 4 * MS;
        let _ = h.host.dispatch_pointer(ev(PointerPhase::Down, p0, h.now));
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(ev(PointerPhase::Move, [p0[0], edge_y], h.now));
        let _ = h.frame();
        for frame in 0..18 {
            h.now += 16 * MS;
            let dx = if frame % 2 == 0 { 1.0 } else { 0.0 };
            let _ = h.host.dispatch_pointer(ev(PointerPhase::Move, [p0[0] + dx, edge_y], h.now));
            let _ = h.frame();
        }
        let scrolled_offset = h.host.scroll_offset(drawer_key);
        assert!(
            scrolled_offset > start_offset + 20.0,
            "edge scroll must advance outer drawer scroll (start={start_offset}, after={scrolled_offset})"
        );
        assert_eq!(h.host.scroll_offset(scroll_keys::PALETTES), 0.0, "inner dormant palette scroll must stay at 0");

        let layout_scrolled = h.host.latest_layout();
        let binding = layout_scrolled.scroll_bindings.get(&drawer_key).expect("drawer scroll binding after edge scroll");
        let scroll_shift = binding.built_offset_y - scrolled_offset;
        let (geom_scrolled, release_rect) = layout_scrolled.hits.iter().filter_map(|(r, hit)| {
            let geom = layout_scrolled.parts.with_panel(*hit, |panel, part| match (panel, part) {
                (Panel::Palettes, PanelPart::PaletteSwatch { id, geometry, .. }) if *id != drag_id => Some(*geometry),
                _ => None,
            }).flatten()?;
            let shown = r.translate(0.0, scroll_shift).intersect(drawer_vp);
            (shown.height >= 20.0 && shown.y >= drawer_vp.y + 40.0 && shown.max_y() <= drawer_vp.max_y() - 40.0)
                .then_some((geom, shown))
        }).next().expect("visible target swatch after edge scroll");
        let drop_pos = PhoneHarness::center(release_rect);
        let mut live_geom = geom_scrolled;
        live_geom.built_offset = scrolled_offset;
        let expected_slot = live_geom.slot_at(drop_pos).expect("visual slot under release point");
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(ev(PointerPhase::Move, drop_pos, h.now));
        let _ = h.frame();
        h.now += 16 * MS;
        let drop_acts: Vec<UiAction> = h.host.dispatch_pointer(ev(PointerPhase::Up, drop_pos, h.now)).into_ui_actions().collect();
        h.apply(drop_acts);
        let landed_slot = h.snap.brush.color_library.active_palette().swatches.iter()
            .position(|s| s.id == drag_id)
            .expect("reordered swatch index");
        assert_eq!(
            landed_slot, expected_slot,
            "edge-scrolled drop at {drop_pos:?} must land strictly on slot {expected_slot} under release point"
        );
    }
}

#[test]
fn review2220_note10_color_drawer_expanded_history_scrolls_from_gap_and_taps_saved_color() {
    use crate::panel_ctx::scroll_keys;
    use crate::panels::PanelPart;

    let expand_key = ctk::hash_key((10u8, 0u64));
    for vp in [[411.0, 868.0], [868.0, 411.0]] {
        for dark in [false, true] {
            let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Illustrator);
            h.dark = dark;
            h.settle();

            let color_tile = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
                .find(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::Color | ToolbarControl::Panel { panel: Panel::Color })))
                .map(|t| t.id).expect("Color tile");
            h.apply([UiAction::Phone { action: PhoneAction::ActivateTile { id: color_tile } }]);
            let _ = h.frame();

            let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. }))
                .expect("Color sheet grip");
            let _ = h.tap(PhoneHarness::center(grip));
            h.now += 800 * MS;
            let _ = h.frame();

            let chevron = {
                let layout = h.host.latest_layout();
                layout.hits.iter().find_map(|(r, hit)| {
                    (layout.parts.with_panel(*hit, |panel, part| {
                        panel == Panel::Palettes && matches!(part, PanelPart::LocalButton { key } if *key == expand_key)
                    }) == Some(true)).then_some(*r)
                }).expect("history expand chevron")
            };
            let _ = h.tap(PhoneHarness::center(chevron));
            let _ = h.frame();

            let collapse_label = h.snap.settings.localization.text(layer_ui::MessageId::NATIVE_PALETTES_COLLAPSE_HISTORY);
            let expanded_node = h.host.build_accessibility_tree().nodes.into_iter().any(|(_, node)| {
                node.label() == Some(collapse_label.as_ref()) && node.toggled() == Some(accesskit::Toggled::True)
            });
            assert!(expanded_node, "vp={vp:?} dark={dark}: tapping chevron must expand history");

            let drawer_key = scroll_keys::OverlayScroll::PhoneDrawer.key();
            let palettes_key = scroll_keys::PALETTES;

            let stops: &[&str] = if vp[0] > vp[1] { &["expanded"] } else { &["expanded", "open"] };
            for &stop in stops {
                if stop == "open" {
                    let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. }))
                        .expect("Color sheet grip");
                    let _ = h.tap(PhoneHarness::center(grip));
                    h.now += 800 * MS;
                    let _ = h.frame();
                }
                let _ = h.host.sync_scroll_offset(drawer_key, 0.0);
                let _ = h.host.sync_scroll_offset(palettes_key, 0.0);
                let _ = h.frame();

                let sheet_rect = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: crate::hit::DrawerId::Phone, .. }))
                    .expect("phone Color drawer sheet rect");
                let layout = h.host.latest_layout();
                let mut color_box = ctk_scene::Rect::ZERO;
                let mut pal_box = ctk_scene::Rect::ZERO;
                let mut swatch_vp = None;
                let mut swatch_row_h = 0.0_f32;
                let mut swatch_hits = Vec::new();
                for (r, hit) in layout.hits.iter() {
                    if let Some((panel, part)) = layout.parts.panel(*hit) {
                        match panel {
                            Panel::Color => color_box = if color_box.is_empty() { *r } else { color_box.union(*r) },
                            Panel::Palettes => {
                                pal_box = if pal_box.is_empty() { *r } else { pal_box.union(*r) };
                                if let PanelPart::PaletteSwatch { id, geometry, .. } = part {
                                    swatch_vp = Some(geometry.grid_rect);
                                    swatch_row_h = geometry.grid.height_for_rows(1) as f32;
                                    swatch_hits.push((id, *r));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                assert!(!color_box.is_empty() && !pal_box.is_empty(), "vp={vp:?} dark={dark} {stop}: both sections must render");
                assert!(color_box.intersect(pal_box).is_empty(), "vp={vp:?} dark={dark} {stop}: Color and Palettes must not overlap");
                if let Some(swatch_vp) = swatch_vp {
                    assert!(
                        swatch_vp.height >= swatch_row_h - 0.5 && !swatch_hits.is_empty(),
                        "vp={vp:?} dark={dark} {stop}: saved-palette viewport must fit at least one row (vp={swatch_vp:?}, row={swatch_row_h})"
                    );
                    assert!(
                        swatch_vp.intersect(color_box).is_empty(),
                        "vp={vp:?} dark={dark} {stop}: saved-palette viewport must not overlap Color"
                    );
                } else {
                    assert!(
                        stop == "open" && vp[1] > vp[0],
                        "vp={vp:?} dark={dark} {stop}: saved-palette swatches missing with history expanded (color={color_box:?}, pal={pal_box:?})"
                    );
                }

                let drawer_binding = layout.scroll_bindings.get(&drawer_key).copied();
                let pal_binding = layout.scroll_bindings.get(&palettes_key).copied();
                let drawer_scrollable = drawer_binding.is_some_and(|b| b.max_scroll_y > 0.5);
                let pal_scrollable = pal_binding.is_some_and(|b| b.max_scroll_y > 0.5);
                assert!(
                    !(drawer_scrollable && pal_scrollable),
                    "vp={vp:?} dark={dark} {stop}: at most one vertical scroll owner active (drawer={drawer_scrollable}, pal={pal_scrollable})"
                );
                if stop == "open" {
                    assert!(
                        drawer_scrollable || pal_scrollable,
                        "vp={vp:?} dark={dark} {stop}: overflowing expanded-history drawer must scroll"
                    );
                }

                let active_scroll = if drawer_scrollable {
                    Some((drawer_key, drawer_binding.unwrap()))
                } else if pal_scrollable {
                    Some((palettes_key, pal_binding.unwrap()))
                } else {
                    None
                };
                if let Some((scroll_key, binding)) = active_scroll {
                    let vp_rect = binding.viewport_rect.intersect(sheet_rect);
                    let (gap_x, y_start) = if scroll_key == palettes_key {
                        let swatch_vp = swatch_vp.expect("palettes scroll viewport");
                        let mut row0: Vec<_> = swatch_hits.iter()
                            .map(|(_, r)| *r)
                            .filter(|r| (r.y - swatch_vp.y).abs() < 2.0)
                            .collect();
                        row0.sort_by(|a, b| a.x.total_cmp(&b.x));
                        assert!(row0.len() >= 2, "vp={vp:?} dark={dark} {stop}: need at least 2 swatch columns for gap");
                        (
                            0.5 * (row0[0].max_x() + row0[1].x),
                            (vp_rect.max_y() - 16.0).max(vp_rect.y + 40.0).min(vp_rect.max_y() - 4.0),
                        )
                    } else if color_box.max_y() + 2.0 < pal_box.y && pal_box.y < vp_rect.max_y() {
                        (
                            vp_rect.x + vp_rect.width * 0.5,
                            0.5 * (color_box.max_y() + pal_box.y),
                        )
                    } else {
                        (
                            (vp_rect.x + 3.0).min(vp_rect.max_x() - 3.0),
                            (vp_rect.max_y() - 16.0).max(vp_rect.y + 40.0).min(vp_rect.max_y() - 4.0),
                        )
                    };
                    let y_end = (vp_rect.y + 8.0).min(y_start - 40.0);
                    assert!(
                        swatch_hits.iter().all(|(_, r)| !r.contains([gap_x, y_start])),
                        "vp={vp:?} dark={dark} {stop}: gap start ({gap_x}, {y_start}) must not land on a swatch"
                    );
                    let before = h.host.scroll_offset(scroll_key);
                    for pass in 0..3u64 {
                        let id = 400 + pass;
                        let _ = h.touch(id, PointerPhase::Down, [gap_x, y_start], 2);
                        for step in 1..=8 {
                            let y = y_start + (y_end - y_start) * (step as f32 / 8.0);
                            let _ = h.touch(id, PointerPhase::Move, [gap_x, y], 16);
                            let _ = h.host.build_scene(vp, 1.0, Some(dark), h.now);
                        }
                        let _ = h.touch(id, PointerPhase::Up, [gap_x, y_end], 16);
                        let _ = h.frame();
                    }
                    let after = h.host.scroll_offset(scroll_key);
                    let min_delta = binding.max_scroll_y.min(10.0);
                    assert!(
                        after > before + min_delta * 0.5,
                        "vp={vp:?} dark={dark} {stop}: gap drag at ({gap_x}, {y_start}->{y_end}) must scroll {scroll_key:?} (before={before}, after={after}, max={})",
                        binding.max_scroll_y
                    );
                }

                let layout_after = h.host.latest_layout();
                let active_clip = active_scroll
                    .map_or(sheet_rect, |(_, b)| b.viewport_rect.intersect(sheet_rect));
                let color_before = h.snap.brush.colors.definition();
                let active_selected = h.snap.brush.color_library.selected;
                let (target_id, target_color, target_rect) = layout_after.hits.iter().filter_map(|(r, hit)| {
                    let id = layout_after.parts.with_panel(*hit, |panel, part| match (panel, part) {
                        (Panel::Palettes, PanelPart::PaletteSwatch { id, .. }) => Some(*id),
                        _ => None,
                    }).flatten()?;
                    let swatch = h.snap.brush.color_library.active_palette().swatches.iter().find(|s| s.id == id)?;
                    let shown = r.intersect(active_clip);
                    (shown.width > 8.0 && shown.height > 8.0).then_some((id, swatch.color, shown))
                }).find(|(id, color, _)| Some(*id) != active_selected && *color != color_before)
                .unwrap_or_else(|| panic!(
                    "vp={vp:?} dark={dark} {stop}: must have a tappable visible saved swatch with a distinct color inside {active_clip:?}"
                ));

                let acts = h.tap(PhoneHarness::center(target_rect));
                assert!(
                    acts.iter().any(|a| matches!(
                        a,
                        UiAction::Color { action: layer_ui::ColorAction::Library { action: layer_ui::ColorLibraryAction::Use { id } } }
                            if *id == target_id
                    )),
                    "vp={vp:?} dark={dark} {stop}: tapping visible saved swatch {target_id} at {target_rect:?} must select it (got {acts:?})"
                );
                h.apply(acts);
                assert_eq!(
                    h.snap.brush.color_library.selected,
                    Some(target_id),
                    "vp={vp:?} dark={dark} {stop}: active swatch must update to {target_id}"
                );
                assert_eq!(
                    h.snap.brush.colors.definition(),
                    target_color,
                    "vp={vp:?} dark={dark} {stop}: tapping saved swatch must change active color"
                );
                assert_ne!(
                    h.snap.brush.colors.definition(),
                    color_before,
                    "vp={vp:?} dark={dark} {stop}: active color must actually change"
                );
            }
        }
    }
}

#[test]
fn phone_disc_caption_buttons_match_desktop_backing_hover_and_press_in_light_and_dark() {
    let order = ctk::WindowControlOrder::from_decoration_layout(":minimize,maximize,close").unwrap();
    let mouse_src = PointerSource::Mouse { button: MouseButton::Primary };
    let grant = |serial: u32| {
        ctk::PressGrant::from_native_boundary(
            ctk::PressAuthority::new(1, u64::from(serial)).with_native_serial(0, serial),
        )
    };
    let present = |host: &mut WorkspaceHost,
                   vp: [f32; 2],
                   dark: bool,
                   seq: &mut u64,
                   pointer: Option<[f32; 2]>,
                   now: &mut u64| {
        *now += 16 * MS;
        let mut built = host.build_scene(vp, 1.0, Some(dark), *now);
        *seq += 1;
        host.record_submitted_scene(*seq);
        host.ack_scene_presented(*seq);
        *now += MS;
        let hover = host.presented_hover(
            pointer.map(|pos| (pos, mouse_src, KeyModifiers::default())),
            *now,
        );
        if hover.needs_rebuild {
            *now += 16 * MS;
            built = host.build_scene(vp, 1.0, Some(dark), *now);
            *seq += 1;
            host.record_submitted_scene(*seq);
            host.ack_scene_presented(*seq);
        }
        built
    };
    let has_start_move = |out: &crate::host::UiEventOutcome| {
        out.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(ctk::WindowCommand::StartMove(_))))
    };
    let has_close = |out: &crate::host::UiEventOutcome| {
        out.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(ctk::WindowCommand::Close)))
    };
    let collect_button_visuals = |scene: &crate::BuiltScene, btn_rect: ctk_scene::Rect| {
        let on_disc = |rect: ctk_scene::Rect| {
            btn_rect.contains([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]) && rect.width < btn_rect.width
        };
        let glass = scene.scene.display_list.commands.iter().filter_map(|cmd| match *cmd {
            DrawCmd::GlassPanel { rect, radii, shape, mode, tint, contrast, effect, .. } if on_disc(rect) => Some((
                rect.width.to_bits(),
                rect.height.to_bits(),
                radii,
                shape,
                mode,
                tint,
                contrast,
                scene.scene.effects.effective_opacity(effect).to_bits(),
            )),
            _ => None,
        }).collect::<Vec<_>>();
        let fills = scene.scene.display_list.commands.iter().filter_map(|cmd| match *cmd {
            DrawCmd::QuadSdf { rect, radii, shape, fill, effect, .. } if on_disc(rect) && fill[3] > 0.0 => Some((
                rect.width.to_bits(),
                rect.height.to_bits(),
                radii,
                shape,
                fill.map(f32::to_bits),
                scene.scene.effects.effective_opacity(effect).to_bits(),
            )),
            _ => None,
        }).collect::<Vec<_>>();
        (glass, fills)
    };

    for dark in [false, true] {
        let mut desktop_session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Painter);
        let desktop_snap = apply_host_measurements(&mut desktop_session, [1440.0, 900.0], 1.0, 1);
        let mut desktop = WorkspaceHost::with_platform(Platform::Gtk);
        desktop.set_reduced_motion(true);
        desktop.set_window_chrome(ctk::WindowChromeState::from_flags(false, false, Default::default(), Default::default()));
        desktop.set_window_control_order(order);
        desktop.update_snapshot(desktop_snap, 0);
        let (mut d_seq, mut d_now) = (0_u64, 0_u64);
        let desktop_rest = present(&mut desktop, [1440.0, 900.0], dark, &mut d_seq, None, &mut d_now);
        let d_close = desktop
            .target_rect(crate::TargetQuery::WindowControl(ctk::WindowControlButton::Close))
            .expect("desktop close rect");
        let d_center = PhoneHarness::center(d_close);
        let expected_rest = collect_button_visuals(&desktop_rest, d_close);
        assert_eq!((expected_rest.0.len(), expected_rest.1.len()), (1, 0), "dark={dark}: desktop resting disc backing");

        d_now += 10 * MS;
        let _ = desktop.pointer_hover_with(Some(d_center), Some(mouse_src), KeyModifiers::default(), d_now);
        let desktop_hover = present(&mut desktop, [1440.0, 900.0], dark, &mut d_seq, Some(d_center), &mut d_now);
        let expected_hover = collect_button_visuals(&desktop_hover, d_close);
        assert_eq!((expected_hover.0.len(), expected_hover.1.len()), (2, 0), "dark={dark}: desktop hover adds hover glass disc");
        assert_ne!(expected_hover, expected_rest, "dark={dark}: desktop hover must differ from rest");

        d_now += 10 * MS;
        let _ = desktop.dispatch_pointer(
            PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, d_center, [1440.0, 900.0], d_now)
                .with_press_grant(Some(grant(1))),
        );
        let desktop_press = present(&mut desktop, [1440.0, 900.0], dark, &mut d_seq, Some(d_center), &mut d_now);
        let expected_press = collect_button_visuals(&desktop_press, d_close);
        assert_eq!((expected_press.0.len(), expected_press.1.len()), (2, 0), "dark={dark}: desktop press holds hover glass disc without text tint");
        assert_ne!(expected_press, expected_rest, "dark={dark}: desktop press must differ from rest");
        assert_eq!(expected_press, expected_hover, "dark={dark}: desktop press holds hover glass disc");

        let d_drag_to = [d_center[0], d_center[1] + 40.0];
        d_now += 10 * MS;
        let d_move = desktop.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, d_drag_to, [1440.0, 900.0], d_now));
        d_now += 10 * MS;
        let d_up = desktop.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, d_drag_to, [1440.0, 900.0], d_now));
        assert!(has_start_move(&d_move), "dark={dark}: desktop press-drag from Close starts move");
        assert!(!has_close(&d_move) && !has_close(&d_up), "dark={dark}: desktop press-drag from Close does not close");

        for vp in [[390.0, 844.0], [844.0, 390.0]] {
            let mut h = PhoneHarness::new(Platform::Gtk, vp, 1.0, WorkspacePreset::Painter);
            h.dark = dark;
            h.host.set_window_control_order(order);
            h.settle();
            let pill = layer_ui_kit::bounds_to_rect(h.layout().window_pill().expect("phone window pill"));
            let mut p_seq = 0_u64;
            let rest = present(&mut h.host, vp, dark, &mut p_seq, None, &mut h.now);

            assert!(
                !rest.scene.display_list.commands.iter().any(|cmd| matches!(*cmd, DrawCmd::GlassPanel { rect, .. } if rect == pill)),
                "dark={dark} vp={vp:?}: no rounded-rect wrapper pill behind Disc controls"
            );

            for (idx, button) in ctk::WindowControlButton::ALL.into_iter().enumerate() {
                let rect = h.part_rect(PhonePart::WindowControl(button)).expect("phone window button rect");
                let center = PhoneHarness::center(rect);
                assert_eq!(
                    collect_button_visuals(&rest, rect),
                    expected_rest,
                    "dark={dark} vp={vp:?} {button:?}: resting circular glass must match desktop"
                );

                h.now += 10 * MS;
                let _ = h.host.pointer_hover_with(Some(center), Some(mouse_src), KeyModifiers::default(), h.now);
                let hovered = present(&mut h.host, vp, dark, &mut p_seq, Some(center), &mut h.now);
                let hover_visuals = collect_button_visuals(&hovered, rect);
                assert_eq!(
                    hover_visuals,
                    expected_hover,
                    "dark={dark} vp={vp:?} {button:?}: hover disc glass must match desktop"
                );
                assert_ne!(hover_visuals, expected_rest, "dark={dark} vp={vp:?} {button:?}: hover must differ from rest");

                h.now += 10 * MS;
                let _ = h.host.dispatch_pointer(
                    PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, center, vp, h.now)
                        .with_press_grant(Some(grant(10 + idx as u32))),
                );
                let pressed = present(&mut h.host, vp, dark, &mut p_seq, Some(center), &mut h.now);
                let press_visuals = collect_button_visuals(&pressed, rect);
                assert_eq!(
                    press_visuals,
                    expected_press,
                    "dark={dark} vp={vp:?} {button:?}: press disc glass must match desktop"
                );
                assert_ne!(press_visuals, expected_rest, "dark={dark} vp={vp:?} {button:?}: press must differ from rest");
                assert_eq!(press_visuals, expected_hover, "dark={dark} vp={vp:?} {button:?}: press holds hover disc glass");

                if button == ctk::WindowControlButton::Close {
                    let drag_to = [center[0], center[1] + 40.0];
                    h.now += 10 * MS;
                    let mv = h.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, drag_to, vp, h.now));
                    h.now += 10 * MS;
                    let up = h.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, drag_to, vp, h.now));
                    assert!(has_start_move(&mv), "dark={dark} vp={vp:?}: phone press-drag from Close must match desktop StartMove");
                    assert!(!has_close(&mv) && !has_close(&up), "dark={dark} vp={vp:?}: phone press-drag from Close must not close");
                } else {
                    h.now += 10 * MS;
                    let _ = h.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Cancel, center, vp, h.now));
                }

                h.now += 10 * MS;
                let _ = h.host.pointer_hover_with(None, Some(mouse_src), KeyModifiers::default(), h.now);
                let after = present(&mut h.host, vp, dark, &mut p_seq, None, &mut h.now);
                assert_eq!(
                    collect_button_visuals(&after, rect),
                    expected_rest,
                    "dark={dark} vp={vp:?} {button:?}: leaving button returns to resting glass"
                );
            }
        }
    }
}

#[test]
fn phone_sliders_emit_glass_rails_with_parented_thumbs_and_respect_transparency_off_and_high_contrast() {
    for viewport in [[390.0, 844.0], [844.0, 390.0]] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Illustrator);
        let built = h.frame();
        let rails: Vec<_> = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::GlassRail { tapered, transform, thumb_transform, .. } => Some((*tapered, *transform, *thumb_transform)),
            _ => None,
        }).collect();
        assert_eq!(rails.len(), 2, "phone viewport {viewport:?} emits two GlassRail commands: {rails:?}");
        assert!(rails[0].0 && !rails[1].0);
        for &(_, root_tx, thumb_tx) in &rails {
            let thumb_node = built.scene.transforms.get(thumb_tx).expect("thumb transform node");
            assert_eq!(thumb_node.parent, Some(root_tx));
        }

        let mut off_snap = (*h.snap).clone();
        {
            let s = Arc::make_mut(&mut off_snap.settings);
            s.settings.transparency = layer_ui::Transparency::Off;
            s.palette = s.settings.palette(s.theme, s.platform, None);
        }
        h.snap = Arc::new(off_snap);
        h.host.update_snapshot(h.snap.clone(), h.now);
        let off_built = h.frame();
        assert!(
            !off_built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::GlassRail { .. })),
            "Transparency::Off must not emit GlassRail on {viewport:?}"
        );

        let mut hc_snap = (*h.snap).clone();
        {
            let s = Arc::make_mut(&mut hc_snap.settings);
            s.settings.transparency = layer_ui::Transparency::Medium;
            s.high_contrast = true;
            s.palette = s.settings.palette(s.theme, s.platform, None);
        }
        h.snap = Arc::new(hc_snap);
        h.host.update_snapshot(h.snap.clone(), h.now);
        let hc_built = h.frame();
        assert!(
            !hc_built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::GlassRail { .. })),
            "HighContrast must not emit GlassRail on {viewport:?}"
        );
    }
}

#[test]
fn steer13_first_scene_before_metrics_uses_live_geometry_for_ios_cold_start_and_android_rotation() {
    use ctk::{EdgeInsets, WindowChromeState, WindowInsets};
    use layer_ui::DeviceClass;
    use layer_ui_kit::components::gallery::GalleryPart;

    let first_tile_y = |h: &PhoneHarness| -> f32 {
        h.host
            .latest_layout()
            .hits
            .iter()
            .filter_map(|(r, hit)| matches!(h.host.latest_layout().parts.phone(*hit), Some(PhonePart::Tile(_))).then_some(r.y))
            .fold(f32::INFINITY, f32::min)
    };
    let gallery_top_y = |h: &PhoneHarness| -> f32 {
        h.host
            .latest_layout()
            .hits
            .iter()
            .find_map(|(r, hit)| matches!(h.host.latest_layout().parts.gallery(*hit), Some(GalleryPart::NewDrawing)).then_some(r.y))
            .expect("gallery NewDrawing hit rect")
    };

    for feed_visible_inset in [true, false] {
        let mut ios = PhoneHarness::new(Platform::Ios, [667.0, 375.0], 1.0, WorkspacePreset::Painter);
        ios.session.set_device_class(DeviceClass::Phone);
        ios.publish();
        ios.settle();
        ios.apply([UiAction::Phone { action: PhoneAction::Capy }]);
        assert!(ios.snap.layout.phone.hidden);

        ios.viewport = [375.0, 667.0];
        ios.session.set_viewport(ios.viewport, [375, 667]).unwrap();
        ios.publish();
        ios.settle();

        ios.session.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
        ios.publish();
        let mut chrome = WindowChromeState::from_flags(false, false, Default::default(), Default::default());
        if feed_visible_inset {
            chrome.insets = WindowInsets {
                safe_area: EdgeInsets { top: 20.0, ..Default::default() },
                system_bars: EdgeInsets { top: 20.0, ..Default::default() },
                status_bar_top: 20.0,
                ..Default::default()
            };
        }
        ios.host.set_window_chrome(chrome);
        let first = ios.frame();
        assert_eq!(first_tile_y(&ios), 28.0, "iOS cold start (feed_visible_inset={feed_visible_inset}) first canvas tile must clear 20pt bar before Metrics");
        for action in first.actions {
            ios.session.dispatch(action).unwrap();
        }
        ios.publish();
        let _ = ios.frame();
        assert_eq!(first_tile_y(&ios), 28.0, "iOS cold start (feed_visible_inset={feed_visible_inset}) canvas tile must not jump after Metrics");

        let mut ios_gal = PhoneHarness::new(Platform::Ios, [667.0, 375.0], 1.0, WorkspacePreset::Painter);
        ios_gal.session.set_device_class(DeviceClass::Phone);
        ios_gal.publish();
        ios_gal.settle();
        ios_gal.apply([UiAction::Phone { action: PhoneAction::Capy }]);
        ios_gal.viewport = [375.0, 667.0];
        ios_gal.session.set_viewport(ios_gal.viewport, [375, 667]).unwrap();
        ios_gal.publish();
        ios_gal.settle();

        ios_gal.session.set_gallery_shown(true);
        ios_gal.publish();
        Arc::make_mut(&mut Arc::make_mut(&mut ios_gal.snap).gallery).screen = ScreenMode::Gallery;
        ios_gal.host.update_snapshot(ios_gal.snap.clone(), ios_gal.now);
        ios_gal.host.set_window_chrome(chrome);
        let gal_first = ios_gal.frame();
        assert_eq!(gallery_top_y(&ios_gal), 22.0, "iOS cold start (feed_visible_inset={feed_visible_inset}) first gallery control must clear 20pt bar before Metrics");
        for action in gal_first.actions {
            ios_gal.session.dispatch(action).unwrap();
        }
        ios_gal.publish();
        let _ = ios_gal.frame();
        assert_eq!(gallery_top_y(&ios_gal), 22.0, "iOS cold start gallery control must not jump after Metrics");
    }

    let mut android = PhoneHarness::new(Platform::Android, [360.0, 800.0], 1.0, WorkspacePreset::Painter);
    android.session.set_device_class(DeviceClass::Phone);
    android.publish();
    android.set_insets(WindowInsets {
        safe_area: EdgeInsets { top: 24.0, ..Default::default() },
        system_bars: EdgeInsets { top: 24.0, ..Default::default() },
        status_bar_top: 24.0,
        ..Default::default()
    });
    assert_eq!(first_tile_y(&android), 32.0);

    android.viewport = [800.0, 360.0];
    android.session.set_viewport(android.viewport, [800, 360]).unwrap();
    android.publish();
    let mut land_chrome = WindowChromeState::from_flags(false, false, Default::default(), Default::default());
    land_chrome.insets = WindowInsets {
        status_bar_top: 24.0,
        ..Default::default()
    };
    android.host.set_window_chrome(land_chrome);
    let land_first = android.frame();
    assert_eq!(first_tile_y(&android), 12.0, "Android 360x800 -> 800x360 first landscape grid must start at y=12 before Metrics");
    for action in land_first.actions {
        android.session.dispatch(action).unwrap();
    }
    android.publish();
    let _ = android.frame();
    assert_eq!(first_tile_y(&android), 12.0, "Android landscape grid must stay at y=12 after Metrics");
}

#[test]
fn steer13_gallery_rotation_clears_stale_portrait_top_on_web_and_android_landscape() {
    use ctk::{EdgeInsets, WindowChromeState, WindowInsets};
    use layer_ui::DeviceClass;
    use layer_ui_kit::components::gallery::GalleryPart;

    let top_right_hit = |h: &PhoneHarness| -> [f32; 2] {
        let r = h
            .host
            .latest_layout()
            .hits
            .iter()
            .find_map(|(r, hit)| matches!(h.host.latest_layout().parts.gallery(*hit), Some(GalleryPart::NewDrawing)).then_some(*r))
            .expect("gallery NewDrawing hit rect");
        [r.x, r.y]
    };

    let mut web = PhoneHarness::new(Platform::Web, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    web.session.set_gallery_shown(true);
    web.publish();
    Arc::make_mut(&mut Arc::make_mut(&mut web.snap).gallery).screen = ScreenMode::Gallery;
    web.host.update_snapshot(web.snap.clone(), web.now);
    web.set_insets(WindowInsets {
        safe_area: EdgeInsets { top: 47.0, ..Default::default() },
        ..Default::default()
    });
    web.viewport = [844.0, 390.0];
    web.session.set_viewport(web.viewport, [844, 390]).unwrap();
    web.publish();
    let mut web_land = WindowChromeState::from_flags(false, false, Default::default(), Default::default());
    web_land.insets = WindowInsets {
        safe_area: EdgeInsets { left: 47.0, right: 47.0, ..Default::default() },
        ..Default::default()
    };
    web.host.set_window_chrome(web_land);
    let web_first = web.frame();
    assert_eq!(top_right_hit(&web), [749.0, 2.0], "Web gallery rotation must clear stale top=47 immediately");
    for action in web_first.actions {
        web.session.dispatch(action).unwrap();
    }
    web.publish();
    let _ = web.frame();
    assert_eq!(top_right_hit(&web), [749.0, 2.0]);

    let mut android = PhoneHarness::new(Platform::Android, [360.0, 800.0], 1.0, WorkspacePreset::Painter);
    android.session.set_device_class(DeviceClass::Phone);
    android.session.set_gallery_shown(true);
    android.publish();
    Arc::make_mut(&mut Arc::make_mut(&mut android.snap).gallery).screen = ScreenMode::Gallery;
    android.host.update_snapshot(android.snap.clone(), android.now);
    android.set_insets(WindowInsets {
        safe_area: EdgeInsets { top: 24.0, ..Default::default() },
        system_bars: EdgeInsets { top: 24.0, ..Default::default() },
        status_bar_top: 24.0,
        ..Default::default()
    });
    android.viewport = [800.0, 360.0];
    android.session.set_viewport(android.viewport, [800, 360]).unwrap();
    android.publish();
    let mut and_land = WindowChromeState::from_flags(false, false, Default::default(), Default::default());
    and_land.insets = WindowInsets {
        status_bar_top: 24.0,
        ..Default::default()
    };
    android.host.set_window_chrome(and_land);
    let and_first = android.frame();
    assert_eq!(top_right_hit(&android)[1], 2.0, "Android gallery landscape must clear stale top=24 immediately");
    for action in and_first.actions {
        android.session.dispatch(action).unwrap();
    }
    android.publish();
    let _ = android.frame();
    assert_eq!(top_right_hit(&android)[1], 2.0);
}

#[test]
fn steer13_tablet_never_shows_status_bar_at_narrow_split_view_widths() {
    use layer_ui::DeviceClass;

    for platform in [Platform::Ios, Platform::Android] {
        let mut h = PhoneHarness::new(platform, [768.0, 1024.0], 1.0, WorkspacePreset::Painter);
        h.session.set_device_class(DeviceClass::Tablet);
        h.publish();
        for vp in [[768.0_f32, 1024.0], [375.0, 1024.0], [768.0, 1024.0]] {
            h.viewport = vp;
            h.session.set_viewport(vp, vp.map(|v| v as u32)).unwrap();
            h.publish();
            let _ = h.frame();
            assert!(!h.snap.system_bars.status_visible, "{platform:?} tablet snapshot at {vp:?} must hide status bar");
            assert!(
                !h.host.system_bars(None).unwrap().status_visible,
                "{platform:?} tablet host at {vp:?} must hide status bar"
            );
        }
    }
}

#[test]
fn steer13b_android_exclusions_reflect_first_scene_live_insets_before_metrics() {
    use ctk::{EdgeInsets, WindowChromeState, WindowInsets};
    use layer_ui::DeviceClass;

    let set_fullscreen_chrome = |h: &mut PhoneHarness, insets: WindowInsets| {
        let mut chrome = WindowChromeState::from_flags(false, true, Default::default(), Default::default());
        chrome.insets = insets;
        h.host.set_window_chrome(chrome);
    };

    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    h.session.set_device_class(DeviceClass::Phone);
    h.publish();
    let portrait_insets = WindowInsets {
        safe_area: EdgeInsets { top: 36.0, ..Default::default() },
        system_bars: EdgeInsets { top: 36.0, ..Default::default() },
        system_gestures: EdgeInsets { left: 24.0, right: 24.0, ..Default::default() },
        status_bar_top: 36.0,
        system_bars_visible: false,
        ..Default::default()
    };
    set_fullscreen_chrome(&mut h, portrait_insets);
    h.settle();

    h.viewport = [844.0, 390.0];
    h.session.set_viewport(h.viewport, [844, 390]).unwrap();
    h.publish();
    set_fullscreen_chrome(
        &mut h,
        WindowInsets {
            system_gestures: EdgeInsets { left: 16.0, right: 16.0, ..Default::default() },
            system_bars_visible: false,
            ..Default::default()
        },
    );
    let land_first = h.frame();
    let land_size = h.part_rect(PhonePart::SliderTrack(0)).expect("landscape Size rail hit rect");
    let land_first_ex = h.host.system_gesture_exclusions();
    let land_right_min_y = land_first_ex
        .iter()
        .filter(|r| r.x > 422.0)
        .map(|r| r.y)
        .fold(f32::INFINITY, f32::min);
    let rails_top = (h.viewport[1] - PhoneLayout::SLIDER_MAX_LENGTH) * 0.5;
    assert_eq!(land_size.y, rails_top, "landscape Size rail is centred at its length cap");
    assert_eq!(
        land_right_min_y, rails_top,
        "landscape first scene right exclusion must start at the rails before Metrics, got {land_right_min_y} ({land_first_ex:?})"
    );
    for action in land_first.actions {
        h.session.dispatch(action).unwrap();
    }
    h.publish();
    let _ = h.frame();
    assert_eq!(h.host.system_gesture_exclusions(), land_first_ex);
}

#[test]
fn steer13b_android_exclusions_restore_full_coverage_when_nav_hides_before_metrics() {
    use ctk::{EdgeInsets, WindowChromeState, WindowInsets};
    use layer_ui::DeviceClass;

    let set_fullscreen_chrome = |h: &mut PhoneHarness, insets: WindowInsets| {
        let mut chrome = WindowChromeState::from_flags(false, true, Default::default(), Default::default());
        chrome.insets = insets;
        h.host.set_window_chrome(chrome);
    };

    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    h.session.set_device_class(DeviceClass::Phone);
    h.publish();
    let portrait_insets = WindowInsets {
        safe_area: EdgeInsets { top: 36.0, ..Default::default() },
        system_bars: EdgeInsets { top: 36.0, ..Default::default() },
        system_gestures: EdgeInsets { left: 24.0, right: 24.0, ..Default::default() },
        status_bar_top: 36.0,
        system_bars_visible: false,
        ..Default::default()
    };
    let mut nav_shown = portrait_insets;
    nav_shown.system_bars_visible = true;
    set_fullscreen_chrome(&mut h, nav_shown);
    h.settle();
    let capped_cov: f32 = h
        .host
        .system_gesture_exclusions()
        .iter()
        .filter(|r| r.x > 195.0)
        .map(|r| r.height)
        .sum();
    assert!(capped_cov <= 200.5, "revealed nav bar caps right exclusions to 200 dp, got {capped_cov}");

    set_fullscreen_chrome(&mut h, portrait_insets);
    let hide_first = h.frame();
    let hide_first_ex = h.host.system_gesture_exclusions();
    let hide_first_cov: f32 = hide_first_ex
        .iter()
        .filter(|r| r.x > 195.0)
        .map(|r| r.height)
        .sum();
    assert!(
        hide_first_cov >= 380.0,
        "first scene after nav hides must restore full right coverage before Metrics, got {hide_first_cov} ({hide_first_ex:?})"
    );
    assert!(
        hide_first_ex.iter().any(|r| r.contains([384.0, 250.0])),
        "first scene after nav hides must protect (384,250) before Metrics, got {hide_first_ex:?}"
    );
    for r in &hide_first_ex {
        assert!(r.y >= 36.0 - 0.01, "exclusion {r:?} intrudes into 36 dp status bar");
    }
    for action in hide_first.actions {
        h.session.dispatch(action).unwrap();
    }
    h.publish();
    let _ = h.frame();
    assert_eq!(h.host.system_gesture_exclusions(), hide_first_ex);
}

#[test]
fn steer13b_gallery_first_scene_uses_shrunk_portrait_bar_before_metrics() {
    use ctk::{EdgeInsets, WindowChromeState, WindowInsets};
    use layer_ui::DeviceClass;
    use layer_ui_kit::components::gallery::GalleryPart;

    let new_drawing_origin = |h: &PhoneHarness| -> [f32; 2] {
        let r = h
            .host
            .latest_layout()
            .hits
            .iter()
            .find_map(|(r, hit)| matches!(h.host.latest_layout().parts.gallery(*hit), Some(GalleryPart::NewDrawing)).then_some(*r))
            .expect("gallery NewDrawing hit rect");
        [r.x, r.y]
    };

    let mut h = PhoneHarness::new(Platform::Ios, [375.0, 667.0], 1.0, WorkspacePreset::Painter);
    h.session.set_device_class(DeviceClass::Phone);
    h.session.set_gallery_shown(true);
    h.publish();
    Arc::make_mut(&mut Arc::make_mut(&mut h.snap).gallery).screen = ScreenMode::Gallery;
    h.host.update_snapshot(h.snap.clone(), h.now);
    h.set_insets(WindowInsets {
        safe_area: EdgeInsets { top: 40.0, ..Default::default() },
        system_bars: EdgeInsets { top: 40.0, ..Default::default() },
        status_bar_top: 40.0,
        ..Default::default()
    });
    assert_eq!(new_drawing_origin(&h), [327.0, 42.0]);

    h.viewport = [667.0, 375.0];
    h.session.set_viewport(h.viewport, [667, 375]).unwrap();
    h.publish();
    Arc::make_mut(&mut Arc::make_mut(&mut h.snap).gallery).screen = ScreenMode::Gallery;
    h.host.update_snapshot(h.snap.clone(), h.now);
    h.set_insets(WindowInsets::default());

    h.viewport = [375.0, 667.0];
    h.session.set_viewport(h.viewport, [375, 667]).unwrap();
    h.publish();
    Arc::make_mut(&mut Arc::make_mut(&mut h.snap).gallery).screen = ScreenMode::Gallery;
    h.host.update_snapshot(h.snap.clone(), h.now);
    let mut shrunk = WindowChromeState::from_flags(false, false, Default::default(), Default::default());
    shrunk.insets = WindowInsets {
        safe_area: EdgeInsets { top: 20.0, ..Default::default() },
        system_bars: EdgeInsets { top: 20.0, ..Default::default() },
        status_bar_top: 20.0,
        ..Default::default()
    };
    h.host.set_window_chrome(shrunk);
    let first = h.frame();
    assert_eq!(
        new_drawing_origin(&h),
        [327.0, 22.0],
        "first gallery scene after bar shrinks 40->20 must place New Drawing at (327,22) before Metrics"
    );
    for action in first.actions {
        h.session.dispatch(action).unwrap();
    }
    h.publish();
    Arc::make_mut(&mut Arc::make_mut(&mut h.snap).gallery).screen = ScreenMode::Gallery;
    h.host.update_snapshot(h.snap.clone(), h.now);
    let _ = h.frame();
    assert_eq!(new_drawing_origin(&h), [327.0, 22.0]);
}

#[test]
fn steer13b_portrait_zen_keeps_status_bar_reservation_without_jumping() {
    use ctk::{EdgeInsets, WindowChromeState, WindowInsets};
    use layer_ui::DeviceClass;

    let zen_corner_y = |h: &PhoneHarness| -> f32 {
        let layout = h.host.latest_layout();
        let hits: Vec<_> = layout
            .hits
            .iter()
            .filter_map(|(r, hit)| matches!(layout.parts.phone(*hit), Some(PhonePart::Tile(_))).then_some(*r))
            .collect();
        assert_eq!(hits.len(), 1, "Zen mode exposes only the Zen corner tile: {hits:?}");
        hits[0].y
    };

    for measured_portrait_first in [false, true] {
        let mut h = PhoneHarness::new(Platform::Ios, [375.0, 667.0], 1.0, WorkspacePreset::Painter);
        h.session.set_device_class(DeviceClass::Phone);
        h.publish();
        if measured_portrait_first {
            h.set_insets(WindowInsets {
                safe_area: EdgeInsets { top: 20.0, ..Default::default() },
                system_bars: EdgeInsets { top: 20.0, ..Default::default() },
                status_bar_top: 20.0,
                ..Default::default()
            });
            assert_eq!(h.layout().status_bar_top, 20.0);
        }

        h.viewport = [667.0, 375.0];
        h.session.set_viewport(h.viewport, [667, 375]).unwrap();
        h.publish();
        h.set_insets(WindowInsets::default());

        h.apply([UiAction::Phone { action: PhoneAction::Capy }]);
        assert!(h.snap.layout.phone.hidden);

        h.viewport = [375.0, 667.0];
        h.session.set_viewport(h.viewport, [375, 667]).unwrap();
        h.publish();
        let zero_chrome = WindowChromeState::from_flags(false, false, Default::default(), Default::default());
        h.host.set_window_chrome(zero_chrome);
        let first = h.frame();
        assert!(!h.host.system_bars(None).unwrap().status_visible);
        assert_eq!(
            zen_corner_y(&h),
            28.0,
            "portrait Zen corner (measured_portrait_first={measured_portrait_first}) must keep 20pt bar reservation before Metrics"
        );
        for action in first.actions {
            h.session.dispatch(action).unwrap();
        }
        h.publish();
        let _ = h.frame();
        assert!(!h.host.system_bars(None).unwrap().status_visible);
        assert_eq!(
            zen_corner_y(&h),
            28.0,
            "portrait Zen corner (measured_portrait_first={measured_portrait_first}) must keep 20pt bar reservation after Metrics"
        );
        assert_eq!(h.layout().status_bar_top, 20.0);
    }
}

#[test]
fn steer13c_portrait_to_landscape_ignores_lingering_status_bar_insets_on_canvas_and_gallery() {
    use ctk::{EdgeInsets, WindowChromeState, WindowInsets};
    use layer_ui::DeviceClass;
    use layer_ui_kit::components::gallery::GalleryPart;

    let set_fullscreen_chrome = |h: &mut PhoneHarness, insets: WindowInsets| {
        let mut chrome = WindowChromeState::from_flags(false, true, Default::default(), Default::default());
        chrome.insets = insets;
        h.host.set_window_chrome(chrome);
    };
    let tile_rects = |h: &PhoneHarness| -> Vec<ctk_scene::Rect> {
        let layout = h.host.latest_layout();
        layout
            .hits
            .iter()
            .filter_map(|(r, hit)| matches!(layout.parts.phone(*hit), Some(PhonePart::Tile(_))).then_some(*r))
            .collect()
    };
    let new_drawing_origin = |h: &PhoneHarness| -> [f32; 2] {
        let r = h
            .host
            .latest_layout()
            .hits
            .iter()
            .find_map(|(r, hit)| matches!(h.host.latest_layout().parts.gallery(*hit), Some(GalleryPart::NewDrawing)).then_some(*r))
            .expect("gallery NewDrawing hit rect");
        [r.x, r.y]
    };

    let mut h = PhoneHarness::new(Platform::Android, [412.0, 869.0], 1.0, WorkspacePreset::Painter);
    h.session.set_device_class(DeviceClass::Phone);
    h.publish();
    let portrait_insets = WindowInsets {
        safe_area: EdgeInsets { top: 36.0, bottom: 24.0, ..Default::default() },
        cutout: EdgeInsets { top: 32.0, ..Default::default() },
        system_bars: EdgeInsets { top: 36.0, ..Default::default() },
        system_gestures: EdgeInsets { left: 24.0, top: 36.0, right: 24.0, bottom: 24.0 },
        status_bar_top: 36.0,
        system_bars_visible: false,
        ..Default::default()
    };
    set_fullscreen_chrome(&mut h, portrait_insets);
    h.settle();
    let portrait_tiles_before = tile_rects(&h);

    h.viewport = [869.0, 412.0];
    h.session.set_viewport(h.viewport, [869, 412]).unwrap();
    h.publish();
    let lingering_land = WindowInsets {
        safe_area: EdgeInsets { left: 32.0, top: 24.0, ..Default::default() },
        cutout: EdgeInsets { left: 32.0, ..Default::default() },
        system_bars: EdgeInsets { top: 24.0, ..Default::default() },
        system_gestures: EdgeInsets { left: 24.0, top: 24.0, right: 24.0, bottom: 0.0 },
        status_bar_top: 24.0,
        system_bars_visible: false,
        ..Default::default()
    };
    set_fullscreen_chrome(&mut h, lingering_land);
    let land_first = h.frame();
    let land_tiles_before_metrics = tile_rects(&h);
    let land_size_before_metrics = h.part_rect(PhonePart::SliderTrack(0)).expect("landscape Size rail");
    for action in land_first.actions {
        h.session.dispatch(action).unwrap();
    }
    h.publish();
    let _ = h.frame();
    let land_tiles_lingering_settled = tile_rects(&h);

    let clean_land = WindowInsets {
        safe_area: EdgeInsets { left: 32.0, ..Default::default() },
        cutout: EdgeInsets { left: 32.0, ..Default::default() },
        system_bars: EdgeInsets::default(),
        system_gestures: EdgeInsets { left: 24.0, top: 24.0, right: 24.0, bottom: 0.0 },
        status_bar_top: 24.0,
        system_bars_visible: false,
        ..Default::default()
    };
    set_fullscreen_chrome(&mut h, clean_land);
    h.settle();
    let land_tiles_clean = tile_rects(&h);
    let land_size_clean = h.part_rect(PhonePart::SliderTrack(0)).expect("clean landscape Size rail");

    assert_eq!(
        land_tiles_before_metrics, land_tiles_clean,
        "first landscape frame with lingering status bar must not jump relative to clean landscape"
    );
    assert_eq!(
        land_tiles_lingering_settled, land_tiles_clean,
        "settled landscape frame with lingering status bar must not jump relative to clean landscape"
    );
    assert_eq!(land_tiles_clean[0].y, 24.0, "landscape top tile must keep 24 dp gesture margin");
    assert_eq!(land_size_before_metrics, land_size_clean);

    h.viewport = [412.0, 869.0];
    h.session.set_viewport(h.viewport, [412, 869]).unwrap();
    h.publish();
    set_fullscreen_chrome(&mut h, portrait_insets);
    let _ = h.frame();
    assert_eq!(tile_rects(&h), portrait_tiles_before, "landscape back to portrait must stay identical");

    let mut gal = PhoneHarness::new(Platform::Android, [412.0, 869.0], 1.0, WorkspacePreset::Painter);
    gal.session.set_device_class(DeviceClass::Phone);
    gal.session.set_gallery_shown(true);
    gal.publish();
    Arc::make_mut(&mut Arc::make_mut(&mut gal.snap).gallery).screen = ScreenMode::Gallery;
    gal.host.update_snapshot(gal.snap.clone(), gal.now);
    set_fullscreen_chrome(&mut gal, portrait_insets);
    gal.settle();

    gal.viewport = [869.0, 412.0];
    gal.session.set_viewport(gal.viewport, [869, 412]).unwrap();
    gal.publish();
    Arc::make_mut(&mut Arc::make_mut(&mut gal.snap).gallery).screen = ScreenMode::Gallery;
    gal.host.update_snapshot(gal.snap.clone(), gal.now);
    set_fullscreen_chrome(&mut gal, lingering_land);
    let _ = gal.frame();
    let gal_lingering = new_drawing_origin(&gal);
    set_fullscreen_chrome(&mut gal, clean_land);
    gal.settle();
    let gal_clean = new_drawing_origin(&gal);
    assert_eq!(gal_lingering, gal_clean, "landscape gallery must ignore lingering status bar inset");
    assert_eq!(gal_lingering[1], 2.0);
}

#[test]
fn steer13d_ios_se_and_notched_zen_transitions_keep_button_and_icon_fixed() {
    use ctk::{EdgeInsets, WindowChromeState, WindowInsets};
    use layer_ui::DeviceClass;

    let set_ios_insets = |h: &mut PhoneHarness, safe_top: f32, cutout_top: f32, status_h: f32, bottom: f32| {
        let mut chrome = WindowChromeState::from_flags(false, true, Default::default(), Default::default());
        chrome.insets = WindowInsets {
            safe_area: EdgeInsets { top: safe_top, bottom, ..Default::default() },
            cutout: EdgeInsets { top: cutout_top, ..Default::default() },
            system_bars: EdgeInsets { top: status_h, ..Default::default() },
            status_bar_top: status_h,
            ..Default::default()
        };
        h.host.set_window_chrome(chrome);
    };
    let zen_hit_and_icon_y = |h: &PhoneHarness, built: &crate::BuiltScene| -> (f32, f32, f32) {
        let layout = h.host.latest_layout();
        let hits: Vec<_> = layout
            .hits
            .iter()
            .filter_map(|(r, hit)| matches!(layout.parts.phone(*hit), Some(PhonePart::Tile(_))).then_some(*r))
            .collect();
        assert_eq!(hits.len(), 1, "Zen mode exposes only the Zen corner tile: {hits:?}");
        let hit_rect = hits[0];
        let glass_y = built
            .scene
            .display_list
            .commands
            .iter()
            .find_map(|cmd| match cmd {
                DrawCmd::GlassPanel { rect, .. } if !rect.intersect(hit_rect).is_empty() => Some(rect.y),
                _ => None,
            })
            .expect("Zen glass button draw command");
        let icon_y = built
            .scene
            .display_list
            .commands
            .iter()
            .find_map(|cmd| match cmd {
                DrawCmd::Icon { rect, .. } if !rect.intersect(hit_rect).is_empty() => Some(rect.y),
                _ => None,
            })
            .expect("Zen capy icon draw command");
        (hit_rect.y, glass_y, icon_y)
    };

    for reduced in [false, true] {
        for via_gallery in [false, true] {
            let mut se = PhoneHarness::new(Platform::Ios, [375.0, 667.0], 1.0, WorkspacePreset::Painter);
            se.host.set_reduced_motion(reduced);
            se.session.set_device_class(DeviceClass::Phone);
            se.publish();
            set_ios_insets(&mut se, 20.0, 0.0, 20.0, 0.0);
            se.settle();

            se.session.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
            se.publish();
            if via_gallery {
                se.session.set_gallery_shown(true);
                se.publish();
                Arc::make_mut(&mut Arc::make_mut(&mut se.snap).gallery).screen = ScreenMode::Gallery;
                se.host.update_snapshot(se.snap.clone(), se.now);
                set_ios_insets(&mut se, 20.0, 0.0, 20.0, 0.0);
                se.settle();
                se.session.set_gallery_shown(false);
                se.publish();
                Arc::make_mut(&mut Arc::make_mut(&mut se.snap).gallery).screen = ScreenMode::Canvas;
                se.host.update_snapshot(se.snap.clone(), se.now);
            }

            for (safe_top, status_h) in [(20.0, 20.0), (20.0, 0.0), (0.0, 0.0)] {
                set_ios_insets(&mut se, safe_top, 0.0, status_h, 0.0);
                let first = se.frame();
                assert!(!se.host.system_bars(None).unwrap().status_visible);
                assert_eq!(
                    zen_hit_and_icon_y(&se, &first),
                    (28.0, 28.0, 31.375),
                    "iPhone SE Zen (reduced={reduced}, via_gallery={via_gallery}, safe_top={safe_top}, status_h={status_h}) must stay fixed at y=28 / icon 31.375 before Metrics"
                );
                for action in first.actions {
                    se.session.dispatch(action).unwrap();
                }
                se.publish();
                let after = se.frame();
                assert!(!se.host.system_bars(None).unwrap().status_visible);
                assert_eq!(
                    zen_hit_and_icon_y(&se, &after),
                    (28.0, 28.0, 31.375),
                    "iPhone SE Zen (reduced={reduced}, via_gallery={via_gallery}, safe_top={safe_top}, status_h={status_h}) must stay fixed at y=28 / icon 31.375 after Metrics"
                );
            }

            se.session.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
            se.publish();
            set_ios_insets(&mut se, 20.0, 0.0, 20.0, 0.0);
            let normal_after = se.frame();
            assert!(se.host.system_bars(None).unwrap().status_visible);
            let capy_id = se
                .snap
                .phone_bar
                .as_deref()
                .and_then(|bar| bar.tiles.iter().find(|t| t.kind == PhoneTileKind::Capy))
                .expect("Capy tile")
                .id;
            let capy_rect = se.part_rect(PhonePart::Tile(capy_id)).expect("SE normal Capy tile");
            assert_eq!(capy_rect.y, 28.0);
            let _ = normal_after;
        }
    }

    let mut se_rot = PhoneHarness::new(Platform::Ios, [375.0, 667.0], 1.0, WorkspacePreset::Painter);
    se_rot.session.set_device_class(DeviceClass::Phone);
    se_rot.publish();
    set_ios_insets(&mut se_rot, 20.0, 0.0, 20.0, 0.0);
    se_rot.settle();
    se_rot.viewport = [667.0, 375.0];
    se_rot.session.set_viewport(se_rot.viewport, [667, 375]).unwrap();
    se_rot.publish();
    set_ios_insets(&mut se_rot, 20.0, 0.0, 20.0, 0.0);
    let _ = se_rot.frame();
    let se_land_lingering_y = se_rot
        .host
        .latest_layout()
        .hits
        .iter()
        .filter_map(|(r, hit)| matches!(se_rot.host.latest_layout().parts.phone(*hit), Some(PhonePart::Tile(_))).then_some(r.y))
        .fold(f32::INFINITY, f32::min);
    set_ios_insets(&mut se_rot, 0.0, 0.0, 0.0, 0.0);
    se_rot.settle();
    let se_land_clean_y = se_rot
        .host
        .latest_layout()
        .hits
        .iter()
        .filter_map(|(r, hit)| matches!(se_rot.host.latest_layout().parts.phone(*hit), Some(PhonePart::Tile(_))).then_some(r.y))
        .fold(f32::INFINITY, f32::min);
    assert_eq!(se_land_lingering_y, se_land_clean_y);
    assert_eq!(se_land_clean_y, 12.0);

    for housing in [44.0_f32, 59.0] {
        let mut notched = PhoneHarness::new(Platform::Ios, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
        notched.session.set_device_class(DeviceClass::Phone);
        notched.publish();
        set_ios_insets(&mut notched, housing, housing, housing, 34.0);
        notched.settle();
        notched.session.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
        notched.publish();
        for status_h in [housing, 0.0] {
            set_ios_insets(&mut notched, housing, housing, status_h, 34.0);
            let built = notched.frame();
            let expected_y = housing + PhoneLayout::CAMERA_MARGIN;
            assert_eq!(
                zen_hit_and_icon_y(&notched, &built),
                (expected_y, expected_y, expected_y + 3.375),
                "notched iPhone (housing={housing}, status_h={status_h}) must clear physical housing"
            );
            for action in built.actions {
                notched.session.dispatch(action).unwrap();
            }
            notched.publish();
        }
    }
}

#[test]
fn steer13e_portrait_zen_keeps_capy_button_and_icon_fixed_on_note10_and_iphone_se() {
    use ctk::{EdgeInsets, WindowChromeState, WindowInsets};
    use layer_ui::DeviceClass;

    let cutout_top = 77.0_f32 / 2.625;
    let status_top = 90.0_f32 / 2.625;
    let gesture_top = 111.0_f32 / 2.625;

    let set_chrome = |h: &mut PhoneHarness, safe_top: f32, bars_top: f32, g_top: f32| {
        let mut chrome = WindowChromeState::from_flags(false, true, Default::default(), Default::default());
        chrome.insets = WindowInsets {
            safe_area: EdgeInsets { top: safe_top, bottom: 24.0, ..Default::default() },
            cutout: EdgeInsets { top: cutout_top, ..Default::default() },
            system_bars: EdgeInsets { top: bars_top, ..Default::default() },
            system_gestures: EdgeInsets { left: 24.0, top: g_top, right: 24.0, bottom: 24.0 },
            status_bar_top: status_top,
            system_bars_visible: false,
            ..Default::default()
        };
        h.host.set_window_chrome(chrome);
    };
    let capy_rect_and_icon_y = |h: &PhoneHarness, built: &crate::BuiltScene| -> (ctk_scene::Rect, f32) {
        let capy_id = h
            .snap
            .phone_bar
            .as_deref()
            .and_then(|bar| bar.tiles.iter().find(|t| t.kind == PhoneTileKind::Capy))
            .expect("Capy tile")
            .id;
        let hit_rect = h.part_rect(PhonePart::Tile(capy_id)).expect("Capy tile hit rect");
        let icon_y = built
            .scene
            .display_list
            .commands
            .iter()
            .find_map(|cmd| match cmd {
                DrawCmd::Icon { rect, .. } if !rect.intersect(hit_rect).is_empty() => Some(rect.y),
                _ => None,
            })
            .expect("Capy icon draw command");
        (hit_rect, icon_y)
    };
    let zen_glass_y = |built: &crate::BuiltScene, hit_rect: ctk_scene::Rect| -> f32 {
        built
            .scene
            .display_list
            .commands
            .iter()
            .find_map(|cmd| match cmd {
                DrawCmd::GlassPanel { rect, .. } if !rect.intersect(hit_rect).is_empty() => Some(rect.y),
                _ => None,
            })
            .expect("Zen glass button draw command")
    };

    let mut h = PhoneHarness::new(Platform::Android, [412.0, 869.0], 1.0, WorkspacePreset::Painter);
    h.session.set_device_class(DeviceClass::Phone);
    h.publish();
    set_chrome(&mut h, status_top, status_top, gesture_top);
    h.settle();
    let normal_built = h.frame();
    let (normal_rect, normal_icon_y) = capy_rect_and_icon_y(&h, &normal_built);
    assert!(h.host.system_bars(None).unwrap().status_visible);

    h.session.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
    h.publish();
    assert!(!h.snap.system_bars.status_visible);

    let expected_zen_icon_y = normal_rect.y + 3.375;
    for (safe_top, bars_top, g_top) in [
        (status_top, status_top, gesture_top),
        (cutout_top, 0.0, gesture_top),
        (cutout_top, 0.0, 0.0),
    ] {
        set_chrome(&mut h, safe_top, bars_top, g_top);
        let first = h.frame();
        let (r0, i0) = capy_rect_and_icon_y(&h, &first);
        assert!((r0.y - normal_rect.y).abs() < 0.01, "Note 10 Zen before Metrics jumped: {} vs {}", r0.y, normal_rect.y);
        assert!((i0 - expected_zen_icon_y).abs() < 0.01, "Note 10 Zen icon before Metrics jumped: {i0} vs {expected_zen_icon_y}");
        assert!(!h.host.system_bars(None).unwrap().status_visible);
        for action in first.actions {
            h.session.dispatch(action).unwrap();
        }
        h.publish();
        let after = h.frame();
        let (r1, i1) = capy_rect_and_icon_y(&h, &after);
        assert!((r1.y - normal_rect.y).abs() < 0.01, "Note 10 Zen after Metrics jumped: {} vs {}", r1.y, normal_rect.y);
        assert!((i1 - expected_zen_icon_y).abs() < 0.01, "Note 10 Zen icon after Metrics jumped: {i1} vs {expected_zen_icon_y}");
        assert!(!h.host.system_bars(None).unwrap().status_visible);
    }

    h.session.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
    h.publish();
    set_chrome(&mut h, status_top, status_top, gesture_top);
    let back_built = h.frame();
    let (back_rect, back_icon_y) = capy_rect_and_icon_y(&h, &back_built);
    assert!(h.host.system_bars(None).unwrap().status_visible);
    assert!((back_rect.y - normal_rect.y).abs() < 0.01);
    assert!((back_icon_y - normal_icon_y).abs() < 0.01);

    let set_se_chrome = |h: &mut PhoneHarness, safe_top: f32, status_h: f32| {
        let mut chrome = WindowChromeState::from_flags(false, true, Default::default(), Default::default());
        chrome.insets = WindowInsets {
            safe_area: EdgeInsets { top: safe_top, ..Default::default() },
            cutout: EdgeInsets::default(),
            system_bars: EdgeInsets { top: status_h, ..Default::default() },
            status_bar_top: status_h,
            ..Default::default()
        };
        h.host.set_window_chrome(chrome);
    };

    let mut se = PhoneHarness::new(Platform::Ios, [375.0, 667.0], 1.0, WorkspacePreset::Painter);
    se.session.set_device_class(DeviceClass::Phone);
    se.publish();
    set_se_chrome(&mut se, 20.0, 20.0);
    se.settle();
    let se_normal_built = se.frame();
    let (se_normal_rect, se_normal_icon_y) = capy_rect_and_icon_y(&se, &se_normal_built);
    assert!(se.host.system_bars(None).unwrap().status_visible);
    assert_eq!(se_normal_rect.y, 28.0);

    se.session.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
    se.publish();
    set_se_chrome(&mut se, 0.0, 0.0);
    let se_zen_first = se.frame();
    let (se_z0, se_zi0) = capy_rect_and_icon_y(&se, &se_zen_first);
    assert!(!se.host.system_bars(None).unwrap().status_visible);
    assert_eq!(se_z0.y, 28.0);
    assert_eq!(zen_glass_y(&se_zen_first, se_z0), 28.0);
    assert_eq!(se_zi0, 31.375);
    for action in se_zen_first.actions {
        se.session.dispatch(action).unwrap();
    }
    se.publish();
    let se_zen_after = se.frame();
    let (se_z1, se_zi1) = capy_rect_and_icon_y(&se, &se_zen_after);
    assert!(!se.host.system_bars(None).unwrap().status_visible);
    assert_eq!(se_z1.y, 28.0);
    assert_eq!(zen_glass_y(&se_zen_after, se_z1), 28.0);
    assert_eq!(se_zi1, 31.375);

    se.session.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
    se.publish();
    set_se_chrome(&mut se, 20.0, 20.0);
    let se_back_first = se.frame();
    let (se_b0, se_bi0) = capy_rect_and_icon_y(&se, &se_back_first);
    assert!(se.host.system_bars(None).unwrap().status_visible);
    assert_eq!(se_b0.y, 28.0);
    assert_eq!(se_bi0, se_normal_icon_y);
    for action in se_back_first.actions {
        se.session.dispatch(action).unwrap();
    }
    se.publish();
    let se_back_after = se.frame();
    let (se_b1, se_bi1) = capy_rect_and_icon_y(&se, &se_back_after);
    assert!(se.host.system_bars(None).unwrap().status_visible);
    assert_eq!(se_b1.y, 28.0);
    assert_eq!(se_bi1, se_normal_icon_y);
}

#[test]
fn phone_command_search_result_tap_with_keyboard_open_zooms_around_unobstructed_center() {
    use ctk::{EdgeInsets, WindowChromeState, WindowInsets};
    use layer_ui::DeviceClass;

    let set_ios_chrome = |h: &mut PhoneHarness, keyboard_bottom: f32| {
        let mut chrome = WindowChromeState::from_flags(false, true, Default::default(), Default::default());
        chrome.insets = WindowInsets {
            safe_area: EdgeInsets { top: 62.0, bottom: 34.0, ..Default::default() },
            cutout: EdgeInsets { top: 62.0, ..Default::default() },
            system_bars: EdgeInsets { top: 62.0, ..Default::default() },
            status_bar_top: 62.0,
            keyboard: EdgeInsets { bottom: keyboard_bottom, ..Default::default() },
            ..Default::default()
        };
        h.host.set_window_chrome(chrome);
    };

    let make_zen = || {
        let mut h = PhoneHarness::new(Platform::Ios, [440.0, 956.0], 1.0, WorkspacePreset::Painter);
        h.session.set_device_class(DeviceClass::Phone);
        h.session.dispatch(UiAction::Phone { action: PhoneAction::Capy }).unwrap();
        h.publish();
        set_ios_chrome(&mut h, 0.0);
        h.settle();
        h
    };

    let mut reference = make_zen();
    reference.session.dispatch(UiAction::Invoke { command: CommandId::ZoomIn }).unwrap();
    let expected_zoom = reference.session.state().camera.zoom;
    let expected_translation = reference.session.state().camera.translation;
    let expected_work_area = reference.session.state().camera.work_area;
    assert_eq!(expected_work_area, [0.0, 62.0, 440.0, 860.0]);

    let mut h = make_zen();
    h.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
    set_ios_chrome(&mut h, 318.0);
    h.settle();
    assert_eq!(h.layout().clear_area, layer_ui::Bounds { x: 0.0, y: 62.0, width: 440.0, height: 576.0 });
    assert_eq!(h.layout().work_area, layer_ui::Bounds { x: 0.0, y: 62.0, width: 440.0, height: 860.0 });
    assert_eq!(h.session.state().camera.work_area, expected_work_area);

    let search_rect = h.host.target_rect(crate::TargetQuery::CommandSearch).expect("Command Search input rect");
    let _ = h.tap(PhoneHarness::center(search_rect));
    let ime_out = h.host.ime_event(&ctk::ImeEvent { commit: Some("Zoom in".into()), ..Default::default() }, h.now);
    h.apply(ime_out.into_ui_actions());
    assert_eq!(h.snap.command_search.as_ref().as_ref().unwrap().query, "Zoom in");

    let zoom_row = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        h.host.latest_layout().parts.with_overlay(*hit, |p| match p {
            crate::overlays::OverlayPart::CommandSearchResult(id) if id.contains("zoom_in") => Some(*r),
            _ => None,
        }).flatten()
    }).expect("Zoom in result row");
    let run = h.tap(PhoneHarness::center(zoom_row));
    h.apply(run);
    assert!(h.snap.command_search.is_none());
    assert_eq!(h.session.state().camera.work_area, expected_work_area);
    assert_eq!(h.session.state().camera.zoom, expected_zoom);
    assert_eq!(h.session.state().camera.translation, expected_translation);
}

#[test]
fn phone_sheets_share_drawer_scale_radii_and_unstacked_padding_across_all_nine_sheets() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use crate::overlays::OverlayPart;
    use layer_ui::{BrushSetFamily, DrawerPicker, HeaderSize};
    use layer_ui_kit::components::charts::palette_choice_rows;
    use layer_ui_kit::components::form::FormTarget;
    use layer_ui_kit::components::panel_layout::ListPanel;
    use layer_ui_kit::components::phone_sheet::{EDGE_SHEET_GRIP_INSET, EDGE_SHEET_GRIP_LENGTH, EDGE_SHEET_GRIP_THICKNESS};

    let tablet_sketch_scale = layer_ui::DrawerScale::from_tile_height(HeaderSize::Medium.tile());
    let expected_row_h = tablet_sketch_scale.row_height();
    let expected_row_r = tablet_sketch_scale.row_radius();
    let expected_pad = tablet_sketch_scale.padding();
    let expected_outer_r = tablet_sketch_scale.corner_radius();
    assert_eq!((expected_row_h, expected_row_r, expected_pad, expected_outer_r), (48.0, 24.0, 11.0, 35.0));

    let sheet_glass = |built: &crate::BuiltScene, expected: ctk_scene::Rect, max_height: f32, landscape: bool| -> (ctk_scene::Rect, ctk_scene::Radii, ctk_scene::ShapeKind) {
        built
            .scene
            .display_list
            .commands
            .iter()
            .filter_map(|cmd| match *cmd {
                DrawCmd::GlassPanel { rect, radii, shape, .. }
                    if if landscape {
                        (rect.x - expected.x).abs() <= 1.5
                            && (rect.y - expected.y).abs() <= 1.5
                            && (rect.width - expected.width).abs() <= 1.5
                            && (rect.height - expected.height).abs() <= 1.5
                    } else {
                        (rect.x - expected.x).abs() <= 1.5
                            && (rect.width - expected.width).abs() <= 1.5
                            && (rect.max_y() - expected.max_y()).abs() <= 1.5
                            && rect.height >= 64.0
                            && rect.height <= max_height + 1.5
                    } =>
                {
                    Some((rect, radii, shape))
                }
                _ => None,
            })
            .next()
            .unwrap_or_else(|| panic!("missing GlassPanel matching sheet rect {expected:?} (max_height={max_height}, landscape={landscape})"))
    };

    let grip_pill = |built: &crate::BuiltScene, sheet: ctk_scene::Rect, landscape: bool| -> ctk_scene::Rect {
        let (ew, eh) = if landscape {
            (EDGE_SHEET_GRIP_THICKNESS, EDGE_SHEET_GRIP_LENGTH)
        } else {
            (EDGE_SHEET_GRIP_LENGTH, EDGE_SHEET_GRIP_THICKNESS)
        };
        built
            .scene
            .display_list
            .commands
            .iter()
            .find_map(|cmd| match *cmd {
                DrawCmd::QuadSdf { rect, transform, .. } => {
                    let [tx, ty] = built.scene.transforms.world_offset(transform);
                    let rect = rect.translate(tx, ty);
                    ((rect.width - ew).abs() <= 0.5
                        && (rect.height - eh).abs() <= 0.5
                        && sheet.contains([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]))
                        .then_some(rect)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing grip pill inside {sheet:?} (landscape={landscape})"))
    };

    let quad_radius_for = |built: &crate::BuiltScene, target: ctk_scene::Rect| -> Option<f32> {
        built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
            DrawCmd::QuadSdf { rect, radii, transform, .. } => {
                let [tx, ty] = built.scene.transforms.world_offset(transform);
                let rect = rect.translate(tx, ty);
                ((rect.x - target.x).abs() <= 1.5
                    && (rect.y - target.y).abs() <= 1.5
                    && (rect.width - target.width).abs() <= 1.5
                    && (rect.height - target.height).abs() <= 1.5)
                    .then_some(radii.0[0])
            }
            _ => None,
        })
    };

    let hosts: [(&str, Platform, [f32; 2], ctk::EdgeInsets, ctk::CornerRadii); 6] = [
        (
            "no-corner-portrait",
            Platform::Android,
            [390.0, 844.0],
            ctk::EdgeInsets::default(),
            ctk::CornerRadii::default(),
        ),
        (
            "no-corner-landscape",
            Platform::Android,
            [844.0, 390.0],
            ctk::EdgeInsets::default(),
            ctk::CornerRadii::default(),
        ),
        (
            "iphone-portrait",
            Platform::Ios,
            [390.0, 844.0],
            ctk::EdgeInsets { left: 0.0, top: 59.0, right: 0.0, bottom: 34.0 },
            ctk::CornerRadii { top_left: 55.0, top_right: 55.0, bottom_right: 55.0, bottom_left: 55.0 },
        ),
        (
            "iphone-landscape",
            Platform::Ios,
            [844.0, 390.0],
            ctk::EdgeInsets { left: 59.0, top: 0.0, right: 59.0, bottom: 21.0 },
            ctk::CornerRadii { top_left: 55.0, top_right: 55.0, bottom_right: 55.0, bottom_left: 55.0 },
        ),
        (
            "android-portrait",
            Platform::Android,
            [412.0, 891.0],
            ctk::EdgeInsets { left: 0.0, top: 28.0, right: 0.0, bottom: 24.0 },
            ctk::CornerRadii { top_left: 32.0, top_right: 32.0, bottom_right: 32.0, bottom_left: 32.0 },
        ),
        (
            "android-landscape",
            Platform::Android,
            [891.0, 412.0],
            ctk::EdgeInsets { left: 28.0, top: 0.0, right: 28.0, bottom: 24.0 },
            ctk::CornerRadii { top_left: 32.0, top_right: 32.0, bottom_right: 32.0, bottom_left: 32.0 },
        ),
    ];

    for (host_name, platform, viewport, safe_area, corners) in hosts {
        let landscape = viewport[0] > viewport[1];
        let mut h = PhoneHarness::new(platform, viewport, 1.0, WorkspacePreset::Painter);
        h.set_insets(ctk::WindowInsets { safe_area, corners, ..Default::default() });
        let phone = h.layout();
        let gap = PhoneLayout::SHEET_EDGE_GAP;
        assert_eq!(gap, 8.0);
        let corner_arr = corners.to_array();
        let outer_corner = |r: f32| if r > 0.0 { (r - gap).max(expected_outer_r) } else { expected_outer_r };
        let expected_radii = if !landscape {
            [expected_outer_r, expected_outer_r, outer_corner(corner_arr[2]), outer_corner(corner_arr[3])]
        } else {
            [expected_outer_r, outer_corner(corner_arr[1]), outer_corner(corner_arr[2]), expected_outer_r]
        };
        let expected_bottom_pad = expected_pad.max(safe_area.bottom - gap);
        let expected_right_pad = expected_pad.max(safe_area.right - gap);
        let expected_left_pad = if landscape {
            expected_pad
        } else {
            expected_pad.max(safe_area.left - gap)
        };

        let check_sheet_frame = |name: &str, built: &crate::BuiltScene, tall: bool, expanded: bool| -> (ctk_scene::Rect, ctk_scene::Rect) {
            let layout = phone.sheet_layout(tall);
            let open = layer_ui_kit::bounds_to_rect(if expanded { layout.expanded } else { layout.open });
            if !landscape {
                assert!((open.x - gap).abs() <= 0.5, "{host_name}/{name}: left outer gap");
                assert!(((viewport[0] - open.max_x()) - gap).abs() <= 0.5, "{host_name}/{name}: right outer gap");
                assert!(((viewport[1] - open.max_y()) - gap).abs() <= 0.5, "{host_name}/{name}: bottom outer gap");
            } else {
                assert!(((viewport[0] - open.max_x()) - gap).abs() <= 0.5, "{host_name}/{name}: landscape right outer gap");
                assert!(((viewport[1] - open.max_y()) - gap).abs() <= 0.5, "{host_name}/{name}: landscape bottom outer gap");
            }
            let max_height = if name == "Menu" { layout.expanded.height } else { open.height };
            let (rect, radii, shape) = sheet_glass(built, open, max_height, landscape);
            assert_eq!(shape, ctk_scene::ShapeKind::Squircle, "{host_name}/{name}: squircle shape");
            assert_eq!(radii.0, expected_radii, "{host_name}/{name}: outer radii");
            for r in radii.0 {
                assert!(r >= expected_outer_r, "{host_name}/{name}: corner {r} < tablet Sketch {expected_outer_r}");
            }
            let pill = grip_pill(built, rect, landscape);
            if !landscape {
                assert!((pill.y - (rect.y + EDGE_SHEET_GRIP_INSET)).abs() <= 0.5, "{host_name}/{name}: portrait grip y");
                assert!(pill.max_y() <= rect.y + expected_pad, "{host_name}/{name}: grip sits inside 11 px top padding");
            } else {
                assert!((pill.x - (rect.x + EDGE_SHEET_GRIP_INSET)).abs() <= 0.5, "{host_name}/{name}: landscape grip x");
                assert!(pill.max_x() <= rect.x + expected_pad, "{host_name}/{name}: grip sits inside 11 px left padding");
            }
            let extra_b = layout.content_padding[3];
            assert!(((extra_b + expected_pad) - expected_bottom_pad).abs() <= 0.5, "{host_name}/{name}: bottom total pad {} vs {}", extra_b + expected_pad, expected_bottom_pad);
            let extra_r = layout.content_padding[2];
            assert!(((extra_r + expected_pad) - expected_right_pad).abs() <= 0.5, "{host_name}/{name}: right total pad {} vs {}", extra_r + expected_pad, expected_right_pad);
            let extra_l = layout.content_padding[0];
            assert!(((extra_l + expected_pad) - expected_left_pad).abs() <= 0.5, "{host_name}/{name}: left total pad {} vs {}", extra_l + expected_pad, expected_left_pad);
            (rect, pill)
        };

        h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } } }]);
        let built = h.frame();
        let (sheet, _) = check_sheet_frame("Brushes", &built, false, false);
        let active_set = h.snap.brush_settings.as_deref().and_then(|v| v.library.as_deref()).and_then(|l| l.active_set()).expect("active set");
        let active_brush = h.snap.brush_settings.as_deref().and_then(|v| v.library.as_deref()).and_then(|l| l.brushes.iter().find(|b| b.active)).map(|b| b.id).expect("active brush");
        let set_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(BrushItem::Library(LibraryItem::Set(active_set))) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).expect("active brush category row hit");
        assert_eq!(set_rect.height, expected_row_h, "{host_name}/Brushes: category row height");
        assert!((set_rect.x - (sheet.x + expected_left_pad)).abs() <= 0.5, "{host_name}/Brushes: category left pad {}", set_rect.x - sheet.x);
        assert_eq!(quad_radius_for(&built, set_rect), Some(expected_row_r), "{host_name}/Brushes: category row radius");
        let brush_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(BrushItem::Library(LibraryItem::Brush(active_brush))) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).expect("active brush preset row hit");
        assert!(brush_rect.height >= expected_row_h, "{host_name}/Brushes: brush row height {}", brush_rect.height);
        assert!(((sheet.max_x() - brush_rect.max_x()) - expected_right_pad).abs() <= 0.5, "{host_name}/Brushes: brush right pad {}", sheet.max_x() - brush_rect.max_x());
        assert_eq!(quad_radius_for(&built, brush_rect), Some(expected_row_r), "{host_name}/Brushes: brush row radius");
        assert!(
            h.host.latest_layout().hits.iter().all(|(_, hit)| {
                h.host.latest_layout().parts.form_part(*hit)
                    .is_none_or(|p| p.item != DialogItem::Brush(BrushItem::Close))
            }),
            "{host_name}/Brushes: phone sheet must not mount Close button"
        );
        let add_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(BrushItem::Add) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).expect("Brushes Add button");
        assert!(add_rect.x >= sheet.x && add_rect.max_x() <= sheet.max_x() - expected_right_pad + 4.0, "{host_name}/Brushes: Add fits inside header");
        assert!(add_rect.y >= sheet.y && add_rect.max_y() <= sheet.y + tablet_sketch_scale.header_height() + 1.0, "{host_name}/Brushes: Add inside 60 px header (not shifted by 18 px grip)");

        h.apply([
            UiAction::Invoke { command: CommandId::Lasso },
            UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Select } },
        ]);
        let built = h.frame();
        let (sheet, _) = check_sheet_frame("Select", &built, false, false);
        let select_rows: Vec<(ctk_scene::Rect, bool)> = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            let p = h.host.latest_layout().parts.form_part(*hit)?;
            let DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(variant))) = p.item else { return None };
            if p.target != FormTarget::Activate { return None; }
            let selected = h.snap.brush_settings.as_deref()
                .and_then(|v| v.drawer_picker.as_deref())
                .and_then(|tp| tp.rows.iter().find(|row| matches!(row.key, layer_ui::DrawerPickerRowKey::Tool { variant: v } if v == variant)))
                .is_some_and(|row| row.item.selected);
            Some((*r, selected))
        }).collect();
        let first_sel = select_rows.iter().map(|&(r, _)| r).min_by(|a, b| a.y.total_cmp(&b.y)).expect("Select rows");
        assert_eq!(first_sel.height, expected_row_h, "{host_name}/Select: row height");
        assert!((first_sel.x - (sheet.x + expected_left_pad)).abs() <= 0.5, "{host_name}/Select: left pad");
        assert!(((sheet.max_x() - first_sel.max_x()) - expected_right_pad).abs() <= 0.5, "{host_name}/Select: right pad");
        assert!((first_sel.y - (sheet.y + tablet_sketch_scale.header_height() + expected_pad)).abs() <= 0.5, "{host_name}/Select: first row top {}", first_sel.y - sheet.y);
        let selected_sel = select_rows.iter().find_map(|&(r, sel)| sel.then_some(r)).expect("selected Select row");
        assert_eq!(quad_radius_for(&built, selected_sel), Some(expected_row_r), "{host_name}/Select: selected row radius");
        h.apply([UiAction::Invoke { command: CommandId::DrawingBrush }]);

        h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }]);
        let built = h.frame();
        let (sheet, _) = check_sheet_frame("Filters", &built, false, false);
        let filter_set_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| matches!(p.item, DialogItem::Brush(BrushItem::Library(LibraryItem::FilterSet(_)))) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).expect("Filters category row");
        assert_eq!(filter_set_rect.height, expected_row_h, "{host_name}/Filters: category row height");
        assert!((filter_set_rect.x - (sheet.x + expected_left_pad)).abs() <= 0.5, "{host_name}/Filters: left pad");
        assert_eq!(quad_radius_for(&built, filter_set_rect), Some(expected_row_r), "{host_name}/Filters: selected category radius");

        h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]);
        let built = h.frame();
        let (sheet, _) = check_sheet_frame("Layers", &built, false, false);
        let layer_row = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |_, p| matches!(p, crate::panels::PanelPart::LayerRow { .. }))
                .filter(|&ok| ok)
                .map(|_| *r)
        }).expect("Layers row hit");
        let layers_layout = phone.sheet_layout(false);
        let expected_layer_w = sheet.width - layers_layout.content_padding[0] - layers_layout.content_padding[2];
        assert_eq!(layer_row.height, tablet_sketch_scale.layer_row_height(), "{host_name}/Layers: Medium row height");
        assert!((layer_row.width - expected_layer_w).abs() <= 1.0, "{host_name}/Layers: edge-to-edge width {} vs {expected_layer_w}", layer_row.width);
        assert_eq!(quad_radius_for(&built, layer_row), Some(0.0), "{host_name}/Layers: full-bleed square row");
        let layer_header = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |_, p| matches!(p, crate::panels::PanelPart::LayerBlendButton { .. }))
                .filter(|&ok| ok)
                .map(|_| *r)
        }).next().expect("Layers blend button");
        assert_eq!(layer_header.height, tablet_sketch_scale.layer_action_button(), "{host_name}/Layers: Medium blend dropdown height");
        assert!((layer_header.y - (sheet.y + tablet_sketch_scale.layer_edge_inset())).abs() <= 0.5, "{host_name}/Layers: header top {} vs {}", layer_header.y - sheet.y, tablet_sketch_scale.layer_edge_inset());

        h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
        let built = h.frame();
        let (sheet, _) = check_sheet_frame("Color", &built, false, false);
        let color_top = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, _| panel == Panel::Color).filter(|&ok| ok).map(|_| r.y)
        }).fold(f32::INFINITY, f32::min);
        assert!(color_top >= sheet.y + expected_pad - 0.5 && color_top < sheet.y + expected_pad + 20.0, "{host_name}/Color: top {} relative to sheet {}", color_top - sheet.y, sheet.y);

        h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::FilterTypes } }]);
        let built = h.frame();
        let (sheet, _) = check_sheet_frame("Adjustments/FilterTypes", &built, false, false);
        let ft_rows: Vec<ctk_scene::Rect> = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, p| panel == Panel::FilterTypes && matches!(p, crate::panels::PanelPart::Action { .. }))
                .filter(|&ok| ok)
                .map(|_| *r)
        }).collect();
        let first_ft = ft_rows.iter().copied().min_by(|a, b| a.y.total_cmp(&b.y)).expect("FilterTypes rows");
        assert_eq!(first_ft.height, expected_row_h, "{host_name}/FilterTypes: row height");
        assert!((first_ft.x - (sheet.x + expected_left_pad)).abs() <= 0.5, "{host_name}/FilterTypes: left pad");
        assert!(((sheet.max_x() - first_ft.max_x()) - expected_right_pad).abs() <= 0.5, "{host_name}/FilterTypes: right pad");
        assert!((first_ft.y - (sheet.y + expected_pad)).abs() <= 0.5, "{host_name}/FilterTypes: top pad {}", first_ft.y - sheet.y);
        let ft_actions = h.tap(PhoneHarness::center(first_ft));
        h.apply(ft_actions);
        let built_ft = h.frame();
        assert_eq!(quad_radius_for(&built_ft, first_ft), Some(expected_row_r), "{host_name}/FilterTypes: selected row radius");

        h.apply([UiAction::Invoke { command: CommandId::EditBrush }]);
        let built = h.frame();
        let (sheet, _) = check_sheet_frame("BrushSettings", &built, true, false);
        assert!(
            h.host.latest_layout().hits.iter().all(|(_, hit)| {
                h.host.latest_layout().parts.form_part(*hit)
                    .is_none_or(|p| p.item != DialogItem::Brush(BrushItem::Close))
            }),
            "{host_name}/BrushSettings: phone sheet must not mount Close button"
        );
        let bs_menu = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(BrushItem::Menu) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).expect("BrushSettings Menu button");
        assert_eq!(bs_menu.height, PhoneLayout::drawer_scale().header_button_hit(), "{host_name}/BrushSettings: Medium header button hit height");
        assert!(
            bs_menu.y >= sheet.y && bs_menu.max_y() <= sheet.y + PhoneLayout::drawer_scale().header_height() + 1.0,
            "{host_name}/BrushSettings: header button {bs_menu:?} inside Medium {} px header (sheet y={})",
            PhoneLayout::drawer_scale().header_height(),
            sheet.y,
        );

        h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        let built = h.frame();
        let (sheet, _) = check_sheet_frame("Menu", &built, false, false);
        let menu_row = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.phone_menu(*hit)
                .filter(|p| matches!(p, PhoneMenuPart::Row(_) | PhoneMenuPart::Switcher))
                .map(|_| *r)
        }).min_by(|a, b| a.y.total_cmp(&b.y)).expect("Menu first row");
        assert_eq!(menu_row.height, 32.0, "{host_name}/Menu: unscaled row height");
        assert!((menu_row.x - (sheet.x + expected_left_pad)).abs() <= 0.5, "{host_name}/Menu: left pad {}", menu_row.x - sheet.x);
        assert!((menu_row.y - (sheet.y + expected_pad)).abs() <= 0.5, "{host_name}/Menu: top pad {}", menu_row.y - sheet.y);
        assert!(((sheet.max_x() - menu_row.max_x()) - expected_right_pad).abs() <= 0.5, "{host_name}/Menu: right pad {}", sheet.max_x() - menu_row.max_x());
        let menu_style = layer_ui_kit::components::header::phone_menu::phone_menu_style(&layer_ui_kit::CapyTheme::dark_default().for_phone_sheet());
        assert_eq!(menu_style.row_height, 32.0, "{host_name}/Menu: style row height");
        assert_eq!(menu_style.pad_x, expected_pad, "{host_name}/Menu: style pad_x");
        assert_eq!(menu_style.pad_y, expected_pad, "{host_name}/Menu: style pad_y");
        let press_row = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.phone_menu(*hit)
                .filter(|p| matches!(p, PhoneMenuPart::Row(_)))
                .map(|_| *r)
        }).min_by(|a, b| a.y.total_cmp(&b.y)).expect("Menu pressable row");
        let _ = h.touch(44, PointerPhase::Down, PhoneHarness::center(press_row), 2);
        let pressed_menu = h.frame();
        assert_eq!(quad_radius_for(&pressed_menu, press_row), Some(menu_style.item_radius), "{host_name}/Menu: painted row radius");
        let _ = h.touch(44, PointerPhase::Cancel, PhoneHarness::center(press_row), 2);

        h.apply([UiAction::Invoke { command: CommandId::SearchCommands }, UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Move { delta: 1 } }]);
        let built = h.frame();
        let (sheet, _) = check_sheet_frame("CommandSearch", &built, false, true);
        let input_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_overlay(*hit, |p| matches!(p, OverlayPart::CommandSearchInput))
                .filter(|&ok| ok)
                .map(|_| *r)
        }).expect("CommandSearch input");
        assert!((input_rect.x - (sheet.x + expected_left_pad)).abs() <= 0.5, "{host_name}/CommandSearch: left pad {}", input_rect.x - sheet.x);
        assert!((input_rect.y - (sheet.y + expected_pad)).abs() <= 0.5, "{host_name}/CommandSearch: top pad {}", input_rect.y - sheet.y);
        let search_row = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.with_overlay(*hit, |p| matches!(p, OverlayPart::CommandSearchResult(_)))
                .filter(|&ok| ok)
                .map(|_| *r)
        }).min_by(|a, b| a.y.total_cmp(&b.y)).expect("CommandSearch first result row");
        let expected_search_row_h = if landscape { layer_ui::DrawerScale::ONE.row_height() } else { expected_row_h };
        let expected_search_row_r = if landscape { layer_ui::DrawerScale::ONE.row_radius() } else { expected_row_r };
        assert_eq!(search_row.height, expected_search_row_h, "{host_name}/CommandSearch: result row height");
        assert!((search_row.x - (sheet.x + expected_left_pad)).abs() <= 0.5, "{host_name}/CommandSearch: row left pad");
        assert!(((sheet.max_x() - search_row.max_x()) - expected_right_pad).abs() <= 0.5, "{host_name}/CommandSearch: row right pad");
        assert_eq!(quad_radius_for(&built, search_row), Some(expected_search_row_r), "{host_name}/CommandSearch: selected result row radius");
        h.apply([UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Close }]);
    }

    let scaled_theme = layer_ui_kit::CapyTheme::dark_default().for_drawer(Some(tablet_sketch_scale));
    let pal_list = palette_choice_rows(3, &scaled_theme.metrics);
    assert_eq!(pal_list.height(), expected_row_h * 3.0);
    let adj_layout = ListPanel::Adjustments.layout(ctk_scene::Rect::new(0.0, 0.0, 374.0, 390.0), &scaled_theme.metrics).expect("Adjustments layout");
    assert_eq!(adj_layout.content.x, expected_pad);
}

#[test]
fn phone_sheet_header_drag_moves_sheet_while_header_buttons_keep_hits() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushSetFamily, DrawerPicker};
    use layer_ui_kit::components::form::FormTarget;

    for viewport in [[390.0, 844.0], [844.0, 390.0]] {
        let landscape = viewport[0] > viewport[1];
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h.host.set_reduced_motion(false);

        h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } } }]);
        h.now += 1_000 * MS;
        let _ = h.frame();
        let _ = h.host.target_rect(crate::TargetQuery::Drawer).expect("Brushes drawer");

        let search_btn = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(BrushItem::SearchToggle) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).expect("Brushes Search button");
        let _ = h.tap([search_btn.x + search_btn.width * 0.5, search_btn.y + 2.0]);
        let _ = h.frame();
        let search_field_visible = h.host.latest_layout().hits.iter().any(|(_, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .is_some_and(|p| p.item == DialogItem::Brush(BrushItem::Library(crate::brush_library::LibraryItem::Search)) && p.target == FormTarget::Field)
        });
        assert!(search_field_visible, "{viewport:?}: tapping Search header button top edge opens search");
        assert!(
            h.host.latest_layout().hits.iter().all(|(_, hit)| {
                h.host.latest_layout().parts.form_part(*hit)
                    .is_none_or(|p| p.item != DialogItem::Brush(BrushItem::Close))
            }),
            "{viewport:?}: Brushes phone sheet must not mount Close button"
        );
        let clear_btn = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(BrushItem::SearchToggle) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).expect("Brushes Search clear button");
        let _ = h.tap([clear_btn.x + clear_btn.width * 0.5, clear_btn.y + 2.0]);
        let _ = h.frame();
        let search_closed = h.host.latest_layout().hits.iter().all(|(_, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .is_none_or(|p| p.item != DialogItem::Brush(BrushItem::Library(crate::brush_library::LibraryItem::Search)))
        });
        assert!(search_closed, "{viewport:?}: tapping Search clear closes search");
        h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
        h.now += 1_000 * MS;
        let _ = h.frame();

        for offset_y in [15.0_f32, 30.0] {
            h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } } }]);
            h.now += 1_000 * MS;
            let _ = h.frame();
            let open = h.host.target_rect(crate::TargetQuery::Drawer).expect("reopened Brushes drawer");
            let empty_header = [open.x + open.width * 0.5, open.y + offset_y];
            let _ = h.touch(31, PointerPhase::Down, empty_header, 2);
            let moved = if landscape { [empty_header[0] + 120.0, empty_header[1]] } else { [empty_header[0], empty_header[1] + 120.0] };
            let up = if landscape { [empty_header[0] + 360.0, empty_header[1]] } else { [empty_header[0], empty_header[1] + 360.0] };
            let _ = h.touch(31, PointerPhase::Move, moved, 10);
            let header_drag: Vec<_> = h.touch(31, PointerPhase::Up, up, 10).into_ui_actions().collect();
            assert!(
                header_drag.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })),
                "{viewport:?} (y+{offset_y}): dragging empty header space moves/dismisses Brushes sheet: {header_drag:?}"
            );
            h.apply(header_drag);
            h.now += 1_000 * MS;
            let _ = h.frame();
        }

        h.apply([UiAction::Invoke { command: CommandId::EditBrush }]);
        h.now += 1_000 * MS;
        let _ = h.frame();
        let bs_open = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(true).open);
        assert!(
            h.host.latest_layout().hits.iter().all(|(_, hit)| {
                h.host.latest_layout().parts.form_part(*hit)
                    .is_none_or(|p| p.item != DialogItem::Brush(BrushItem::Close))
            }),
            "{viewport:?}: BrushSettings phone sheet must not mount Close button"
        );
        let bs_search = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(BrushItem::SearchToggle) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).expect("BrushSettings Search button");
        let _ = h.tap(PhoneHarness::center(bs_search));
        let _ = h.frame();
        assert!(
            h.host.latest_layout().hits.iter().any(|(_, hit)| {
                h.host.latest_layout().parts.form_part(*hit)
                    .is_some_and(|p| p.item == DialogItem::Brush(BrushItem::Search) && p.target == FormTarget::Field)
            }),
            "{viewport:?}: tapping BrushSettings Search opens header search field"
        );
        h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
        h.now += 1_000 * MS;
        let _ = h.frame();

        h.apply([UiAction::Invoke { command: CommandId::EditBrush }]);
        h.now += 1_000 * MS;
        let _ = h.frame();
        let bs_header = [bs_open.x + 120.0_f32.min(bs_open.width * 0.35), bs_open.y + 24.0];
        let _ = h.touch(32, PointerPhase::Down, bs_header, 2);
        let bs_move = if landscape { [bs_header[0] + 120.0, bs_header[1]] } else { [bs_header[0], bs_header[1] + 120.0] };
        let bs_up = if landscape { [bs_header[0] + 360.0, bs_header[1]] } else { [bs_header[0], bs_header[1] + 360.0] };
        let _ = h.touch(32, PointerPhase::Move, bs_move, 10);
        let bs_drag: Vec<_> = h.touch(32, PointerPhase::Up, bs_up, 10).into_ui_actions().collect();
        assert!(
            bs_drag.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })),
            "{viewport:?}: dragging BrushSettings empty header moves/dismisses sheet: {bs_drag:?}"
        );
        h.apply(bs_drag);
        h.now += 1_000 * MS;
        let _ = h.frame();

        for (label, open_action) in [
            ("Menu", UiAction::Phone { action: PhoneAction::Menu }),
            ("Color", UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }),
            ("CommandSearch", UiAction::Invoke { command: CommandId::SearchCommands }),
        ] {
            h.apply([open_action]);
            h.now += 1_000 * MS;
            let _ = h.frame();
            let layout = h.layout().sheet_layout(false);
            let rect = if label == "CommandSearch" {
                layer_ui_kit::bounds_to_rect(layout.expanded)
            } else {
                layer_ui_kit::bounds_to_rect(layout.open)
            };
            let pill_pt = if landscape {
                [rect.x + 5.5, rect.y + rect.height * 0.5]
            } else {
                [rect.x + rect.width * 0.5, rect.y + 5.5]
            };
            let _ = h.touch(33, PointerPhase::Down, pill_pt, 2);
            let drag_m = if landscape { [pill_pt[0] + 120.0, pill_pt[1]] } else { [pill_pt[0], pill_pt[1] + 120.0] };
            let drag_u = if landscape { [pill_pt[0] + 360.0, pill_pt[1]] } else { [pill_pt[0], pill_pt[1] + 360.0] };
            let _ = h.touch(33, PointerPhase::Move, drag_m, 10);
            let fling: Vec<_> = h.touch(33, PointerPhase::Up, drag_u, 10).into_ui_actions().collect();
            assert!(
                fling.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })),
                "{viewport:?}/{label}: dragging directly on grip pill inside 11 px padding moves/dismisses sheet: {fling:?}"
            );
            h.apply(fling);
            h.now += 1_000 * MS;
            let _ = h.frame();
        }
    }
}

#[test]
fn tablet_desktop_and_web_drawers_remain_unchanged() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::HeaderItem;
    use layer_ui_kit::components::form::FormTarget;

    let cases = [
        ("tablet-sketch-1024", Platform::Ios, [1024.0_f32, 768.0], WorkspacePreset::Painter, 35.0_f32, 11.0_f32, 48.0_f32, 24.0_f32),
        ("tablet-sketch-1366", Platform::Android, [1366.0, 1024.0], WorkspacePreset::Painter, 35.0, 11.0, 48.0, 24.0),
        ("tablet-paint-1024", Platform::Ios, [1024.0, 768.0], WorkspacePreset::Illustrator, 26.0, 8.0, 36.0, 18.0),
        ("desktop-sketch-1440", Platform::Gtk, [1440.0, 900.0], WorkspacePreset::Painter, 35.0, 11.0, 48.0, 24.0),
        ("web-paint-1280", Platform::Web, [1280.0, 800.0], WorkspacePreset::Illustrator, 26.0, 8.0, 36.0, 18.0),
    ];

    for (name, platform, vp, preset, expected_outer_r, expected_pad, expected_row_h, expected_row_r) in cases {
        let mut session = test_session_with_preset(platform, vp.map(|v| v as u32), preset);
        let mut host = WorkspaceHost::with_platform(platform);
        host.set_reduced_motion(true);
        let snap0 = apply_host_measurements(&mut session, vp, 1.0, 1);
        host.update_snapshot(snap0, 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);

        let brush_header_id = session.state().workspace.layout.header.entries().find_map(|e| match e.item {
            HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } } => Some(e.id),
            _ => None,
        });
        let brush_header_id = match brush_header_id {
            Some(id) => id,
            None => {
                let mut ws = session.state().workspace.clone();
                ws.layout.header.add(
                    layer_ui::HeaderZone::Left,
                    None,
                    &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } }],
                ).unwrap();
                session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
                let snap_added = apply_host_measurements(&mut session, vp, 1.0, 2);
                host.update_snapshot(snap_added, 5 * MS);
                let _ = host.build_scene(vp, 1.0, Some(true), 5 * MS);
                session.state().workspace.layout.header.entries().find_map(|e| match e.item {
                    HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } } => Some(e.id),
                    _ => None,
                }).expect("added header DrawingBrush")
            }
        };
        session.dispatch(UiAction::ActivateHeaderItem { id: brush_header_id }).unwrap();
        let snap = apply_host_measurements(&mut session, vp, 1.0, 3);
        host.update_snapshot(snap.clone(), 10 * MS);
        let built = host.build_scene(vp, 1.0, Some(true), 10 * MS);

        let drawer_rect = host.target_rect(crate::TargetQuery::Drawer).expect("non-phone Brushes drawer rect");
        let (_, drawer_radii, drawer_shape) = built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
            DrawCmd::GlassPanel { rect, radii, shape, .. }
                if (rect.x - drawer_rect.x).abs() <= 1.5
                    && (rect.y - drawer_rect.y).abs() <= 1.5
                    && (rect.width - drawer_rect.width).abs() <= 1.5
                    && (rect.height - drawer_rect.height).abs() <= 1.5 =>
            {
                Some((rect, radii, shape))
            }
            _ => None,
        }).expect("non-phone Brushes GlassPanel");
        assert_eq!(drawer_shape, ctk_scene::ShapeKind::Squircle, "{name}");
        assert!(drawer_radii.0.iter().any(|&r| (r - expected_outer_r).abs() <= 0.5), "{name}: outer radii {drawer_radii:?} vs {expected_outer_r}");
        let active_set = snap.brush_settings.as_deref().and_then(|v| v.library.as_deref()).and_then(|l| l.active_set()).expect("active set");
        let set_rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(BrushItem::Library(LibraryItem::Set(active_set))) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).expect("non-phone category row");
        assert_eq!(set_rect.height, expected_row_h, "{name}: category row height");
        assert!((set_rect.x - (drawer_rect.x + expected_pad)).abs() <= 0.5, "{name}: inner padding {}", set_rect.x - drawer_rect.x);
        let row_r = built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
            DrawCmd::QuadSdf { rect, radii, .. }
                if (rect.x - set_rect.x).abs() <= 1.5
                    && (rect.y - set_rect.y).abs() <= 1.5
                    && (rect.width - set_rect.width).abs() <= 1.5
                    && (rect.height - set_rect.height).abs() <= 1.5 =>
            {
                Some(radii.0[0])
            }
            _ => None,
        });
        assert_eq!(row_r, Some(expected_row_r), "{name}: category row radius");
    }

    let mut tablet = test_session_with_preset(Platform::Ios, [1024, 768], WorkspacePreset::Painter);
    let mut host = WorkspaceHost::with_platform(Platform::Ios);
    host.set_reduced_motion(true);
    let snap0 = apply_host_measurements(&mut tablet, [1024.0, 768.0], 1.0, 1);
    host.update_snapshot(snap0, 0);
    let _ = host.build_scene([1024.0, 768.0], 1.0, Some(true), 0);
    let layers_id = tablet.state().workspace.layout.header.entries().find_map(|e| match e.item {
        HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Layers } } => Some(e.id),
        _ => None,
    }).expect("Sketch header Layers");
    tablet.dispatch(UiAction::ActivateHeaderItem { id: layers_id }).unwrap();
    let snap = apply_host_measurements(&mut tablet, [1024.0, 768.0], 1.0, 2);
    host.update_snapshot(snap, 10 * MS);
    let built = host.build_scene([1024.0, 768.0], 1.0, Some(true), 10 * MS);
    let drawer_rect = host.target_rect(crate::TargetQuery::Drawer).expect("tablet Sketch Layers drawer");
    let layer_row = host.latest_layout().hits.iter().find_map(|(r, hit)| {
        host.latest_layout().parts.with_panel(*hit, |_, p| matches!(p, crate::panels::PanelPart::LayerRow { .. }))
            .filter(|&ok| ok)
            .map(|_| *r)
    }).expect("tablet Layers row");
    assert_eq!(layer_row.height, 48.0);
    let layer_header_y = host.latest_layout().hits.iter().filter_map(|(r, hit)| {
        host.latest_layout().parts.with_panel(*hit, |_, p| matches!(p, crate::panels::PanelPart::LayerBlendButton { .. }))
            .filter(|&ok| ok)
            .map(|_| r.y)
    }).next().expect("tablet Layers blend button");
    assert!((layer_header_y - (drawer_rect.y + 8.0)).abs() <= 1.0);
    let layer_r = built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
        DrawCmd::QuadSdf { rect, radii, .. } if (rect.y - layer_row.y).abs() <= 1.0 && (rect.height - layer_row.height).abs() <= 1.0 => Some(radii.0[0]),
        _ => None,
    });
    assert_eq!(layer_r, Some(0.0));
}

#[test]
fn phone_menu_keeps_main_content_sizes_and_never_truncates_switcher_labels_at_390_and_360() {
    use ctk_scene::DrawCmd;
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart;

    let fixture = SwitcherFixture::new(
        Platform::Android,
        &[
            ("sketch", "Sketch", WorkspacePreset::Painter),
            ("paint", "Paint", WorkspacePreset::Illustrator),
            ("photo", "Photo", WorkspacePreset::Photographer),
        ],
    );
    for (name, viewport) in [
        ("portrait-390", [390.0_f32, 844.0]),
        ("portrait-360", [360.0, 780.0]),
        ("landscape-844", [844.0, 390.0]),
    ] {
        for dark in [true, false] {
            let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
            h.dark = dark;
            fixture.activate(&mut h, "sketch");
            h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
            let built = h.frame();
            let sheet_open = h.host.sheet_rect(h.now).expect("menu sheet edge");
            let outer_radii = built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
                DrawCmd::GlassPanel { rect, radii, .. }
                    if (rect.width - sheet_open.width).abs() <= 1.5 && (rect.height - sheet_open.height).abs() <= 1.5 =>
                {
                    Some(radii)
                }
                _ => None,
            }).expect("menu sheet GlassPanel");
            assert_eq!(outer_radii.0, [35.0; 4], "{name} dark={dark}: outer corners");

            let choice_rects: Vec<ctk_scene::Rect> = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
                h.host.latest_layout().parts.phone_menu(*hit)
                    .filter(|p| matches!(p, PhoneMenuPart::SwitcherChoice(_)))
                    .map(|_| *r)
            }).collect();
            assert_eq!(choice_rects.len(), 3, "{name} dark={dark}: three workspace choices");
            for label in ["Sketch", "Paint", "Photo"] {
                let run = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::TextRun(run) if run.text.as_ref() == label => Some(run),
                    _ => None,
                }).unwrap_or_else(|| panic!("{name} dark={dark}: missing switcher label {label}"));
                let natural_w = ctk::with_shared_measurer(|m| {
                    m.measure(ctk_scene::TextMeasureRequest::new(label, run.style())).width
                });
                assert!(
                    natural_w <= run.rect.width + 0.5,
                    "{name} dark={dark}: switcher label '{label}' truncated: natural {natural_w:.1} > rect {:.1}",
                    run.rect.width,
                );
            }

            let row_rects: Vec<ctk_scene::Rect> = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
                h.host.latest_layout().parts.phone_menu(*hit)
                    .filter(|p| matches!(p, PhoneMenuPart::Row(_)))
                    .map(|_| *r)
            }).collect();
            assert!(row_rects.len() >= 6, "{name} dark={dark}: expected unscaled menu rows (~7), got {}", row_rects.len());
            for row in &row_rects {
                assert_eq!(row.height, 32.0, "{name} dark={dark}: unscaled 32 px menu row height");
            }
            let first_row = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
                h.host.latest_layout().parts.phone_menu(*hit)
                    .filter(|p| matches!(p, PhoneMenuPart::Row(_) | PhoneMenuPart::Switcher))
                    .map(|_| *r)
            }).min_by(|a, b| a.y.total_cmp(&b.y)).expect("first menu row");
            assert!((first_row.y - (sheet_open.y + 11.0)).abs() <= 0.5, "{name} dark={dark}: top pad {}", first_row.y - sheet_open.y);
            assert!((first_row.x - (sheet_open.x + 11.0)).abs() <= 0.5, "{name} dark={dark}: left pad {}", first_row.x - sheet_open.x);

            let strip_icons: Vec<f32> = built.scene.display_list.commands.iter().filter_map(|cmd| match *cmd {
                DrawCmd::Icon { rect, .. } if rect.y >= sheet_open.max_y() - 56.0 => Some(rect.width.max(rect.height)),
                _ => None,
            }).collect();
            assert!(!strip_icons.is_empty(), "{name} dark={dark}: menu footer strip icons");
            for size in strip_icons {
                assert!(size <= 20.5, "{name} dark={dark}: footer icon size {size} exceeds main 20 px");
            }
        }
    }
}

#[test]
fn phone_color_keeps_main_wheel_swatches_and_visible_landscape_footer_at_844x390() {
    use ctk_scene::DrawCmd;
    use layer_ui::ColorPanelLayout;

    let wheel_diameter = |h: &PhoneHarness| -> f32 {
        h.host.latest_layout().hits.iter().find_map(|(_, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, part| match part {
                crate::panels::PanelPart::ColorWheelStage { wheel, .. } if panel == Panel::Color => Some(wheel.width),
                _ => None,
            }).flatten()
        }).expect("painted ColorWheelStage")
    };

    for (name, platform, viewport, has_window_controls) in [
        ("portrait-390x844", Platform::Android, [390.0_f32, 844.0], false),
        ("landscape-android-844x390", Platform::Android, [844.0, 390.0], false),
        ("landscape-gtk-844x390", Platform::Gtk, [844.0, 390.0], true),
    ] {
        for dark in [true, false] {
            let mut h = PhoneHarness::new(platform, viewport, 1.0, WorkspacePreset::Painter);
            h.dark = dark;
            if !has_window_controls {
                let caps = ctk::WindowCapabilities {
                    window_menu: false,
                    maximize: false,
                    minimize: false,
                    close: false,
                };
                h.host.set_window_chrome(ctk::WindowChromeState::from_flags(false, false, Default::default(), caps));
                h.settle();
            }
            h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
            let built_open = h.frame();
            let sheet_open = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
            let outer_radii = built_open.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
                DrawCmd::GlassPanel { rect, radii, .. }
                    if (rect.width - sheet_open.width).abs() <= 1.5 && (rect.height - sheet_open.height).abs() <= 1.5 =>
                {
                    Some(radii)
                }
                _ => None,
            }).expect("Color sheet GlassPanel");
            assert_eq!(outer_radii.0, [35.0; 4], "{name} dark={dark}: outer radii");

            let phone_sheet_m = layer_ui_kit::CAPY_METRICS.for_phone_sheet();
            let stage_side = (if viewport[0] > viewport[1] {
                sheet_open.height
            } else {
                sheet_open.width
            }) - 2.0 * phone_sheet_m.drawer.padding;
            let expected_min_wheel = ColorPanelLayout::new(stage_side).unwrap().wheel[2];
            let wheel_d = wheel_diameter(&h);
            assert!(
                wheel_d >= expected_min_wheel - 0.5,
                "{name} dark={dark}: wheel diameter {wheel_d:.1} < expected {expected_min_wheel:.1}",
            );

            let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. }))
                .expect("Color sheet grip");
            let _ = h.tap(PhoneHarness::center(grip));
            h.now += 800 * MS;
            let built = h.frame();
            let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).expanded);
            assert!((wheel_diameter(&h) - wheel_d).abs() < 0.5, "{name} dark={dark}: wheel size unchanged on expand");

            let swatch = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
                    panel == Panel::Palettes && matches!(p, crate::panels::PanelPart::PaletteSwatch { .. })
                })
                .filter(|&ok| ok)
                .map(|_| *r)
            }).expect("saved palette swatch");
            let outer_inset = (phone_sheet_m.drawer.padding - phone_sheet_m.spacing.panel_inset).max(0.0);
            let pal_width = if viewport[0] > viewport[1] {
                sheet.width - sheet_open.width - 1.0
            } else {
                sheet.width - 2.0 * outer_inset
            };
            let pal_grid = layer_ui_kit::components::charts::PalettePanelRects::grid(pal_width, &phone_sheet_m);
            let expected_swatch = (pal_grid.pitch - pal_grid.gap) as f32;
            assert!(
                (swatch.width - expected_swatch).abs() <= 1.5 && swatch.width <= 38.0,
                "{name} dark={dark}: unscaled swatch width {} vs {expected_swatch}",
                swatch.width,
            );
            assert!(
                (swatch.height - expected_swatch).abs() <= 1.5 && swatch.height <= 38.0,
                "{name} dark={dark}: unscaled swatch height {} vs {expected_swatch}",
                swatch.height,
            );
            let expected_cols = if viewport[1] > viewport[0] { 10 } else { 8 };
            assert_eq!(pal_grid.columns, expected_cols, "{name} dark={dark}: expected {expected_cols} unscaled palette columns");
            if viewport[1] > viewport[0] {
                assert!(
                    ((swatch.x + phone_sheet_m.drawer.palette_tile_inset) - (sheet.x + 11.0)).abs() <= 1.0,
                    "{name} dark={dark}: visible swatch left pad {}",
                    swatch.x + phone_sheet_m.drawer.palette_tile_inset - sheet.x,
                );
            }

            let tree = h.host.build_accessibility_tree();
            let chooser_bounds = tree.nodes.iter().find_map(|(_, n)| {
                (n.author_id() == Some("palette-chooser")).then(|| n.bounds()).flatten()
            }).expect("palette chooser a11y node");
            let palette_chooser = ctk_scene::Rect::from_min_max(
                chooser_bounds.x0 as f32,
                chooser_bounds.y0 as f32,
                chooser_bounds.x1 as f32,
                chooser_bounds.y1 as f32,
            );
            assert_eq!(palette_chooser.height, 26.0, "{name} dark={dark}: unscaled 26 px footer chooser");
            assert!(
                palette_chooser.y >= sheet.y && palette_chooser.max_y() <= sheet.max_y() - 10.5,
                "{name} dark={dark}: footer chooser {palette_chooser:?} must stay visible inside {sheet:?}",
            );
            let name_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
                    panel == Panel::Palettes && matches!(p, crate::panels::PanelPart::PaletteName { .. })
                })
                .filter(|&ok| ok)
                .map(|_| *r)
            }).expect("palette color name footer");
            assert!(
                name_rect.y >= sheet.y && name_rect.max_y() <= sheet.max_y() - 10.0,
                "{name} dark={dark}: color name {name_rect:?} must stay visible inside {sheet:?}",
            );
            let hex_run = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                DrawCmd::TextRun(run) if run.text.starts_with('#') => Some(run.rect),
                _ => None,
            }).unwrap_or_else(|| panic!("{name} dark={dark}: missing hex footer readout"));
            assert!(
                hex_run.y >= sheet.y && hex_run.max_y() <= sheet.max_y() - 10.0,
                "{name} dark={dark}: hex readout {hex_run:?} must stay visible inside {sheet:?}",
            );
        }
    }
}

#[test]
fn phone_brush_settings_and_tool_settings_keep_main_control_sizes_with_35px_corners_and_11px_padding() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use ctk_scene::DrawCmd;
    use layer_ui::{BrushSetFamily, DrawerPicker};
    use layer_ui_kit::components::form::FormTarget;

    for viewport in [[390.0_f32, 844.0], [844.0, 390.0]] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);

        h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::ToolSettings } }]);
        let built = h.frame();
        let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
        let radii = built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
            DrawCmd::GlassPanel { rect, radii, .. }
                if (rect.width - sheet.width).abs() <= 1.5 && (rect.height - sheet.height).abs() <= 1.5 => Some(radii),
            _ => None,
        }).expect("ToolSettings GlassPanel");
        assert_eq!(radii.0, [35.0; 4], "{viewport:?}/ToolSettings: outer radii");
        let ts_left = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
                panel == Panel::ToolSettings && !matches!(p, crate::panels::PanelPart::ScrollArea { .. })
            })
            .filter(|&ok| ok)
            .map(|_| r.x)
        }).fold(f32::INFINITY, f32::min);
        assert!((ts_left - (sheet.x + 11.0)).abs() <= 1.0, "{viewport:?}/ToolSettings: left pad {}", ts_left - sheet.x);
        let ts_slider = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
                panel == Panel::ToolSettings && matches!(p, crate::panels::PanelPart::Slider { .. })
            })
            .filter(|&ok| ok)
            .map(|_| *r)
        }).expect("ToolSettings slider");
        assert!(ts_slider.height <= 28.0, "{viewport:?}/ToolSettings: unscaled slider height {}", ts_slider.height);

        h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } } }]);
        let _ = h.frame();
        let active_brush = h.snap.brush_settings.as_deref()
            .and_then(|v| v.library.as_deref())
            .and_then(|l| l.brushes.iter().find(|b| b.active))
            .map(|b| b.id)
            .expect("active brush");
        let chev = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(BrushItem::Library(LibraryItem::BrushChevron(active_brush))) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).expect("brush chevron");
        let actions = h.tap(PhoneHarness::center(chev));
        h.apply(actions);
        let built = h.frame();
        assert_eq!(h.snap.brush_settings.as_deref().map(|v| v.page), Some(layer_ui::LibraryPage::Brush));
        let back_btn = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(BrushItem::Library(LibraryItem::Back)) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).expect("preset page Back button");
        assert_eq!(back_btn.height, PhoneLayout::drawer_scale().header_button_hit(), "{viewport:?}/BrushPresetPage: Medium header button hit");
        assert!((back_btn.x - (sheet.x + 11.0)).abs() <= 1.0, "{viewport:?}/BrushPresetPage: left pad {}", back_btn.x - sheet.x);
        let pad_rect = built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
            DrawCmd::QuadSdf { rect, .. } if (rect.width - (sheet.width - 22.0)).abs() <= 1.5 && rect.height >= 50.0 && rect.height <= 80.0 => Some(rect),
            _ => None,
        }).expect("preset page preview pad");
        assert_eq!(pad_rect.height, PhoneLayout::drawer_scale().brush_preview_height(), "{viewport:?}/BrushPresetPage: Medium preview pad");
    }
}

#[test]
fn phone_list_drawers_clear_bottom_corners_at_scroll_end_for_brushes_filters_and_select() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use ctk_scene::DrawCmd;
    use layer_ui::{BrushSetFamily, DrawerPicker};
    use layer_ui_kit::components::form::FormTarget;

    fn min_squircle_bottom_clearance(sheet: ctk_scene::Rect, outer_r: [f32; 4], row: ctk_scene::Rect, row_r: f32) -> f32 {
        let mut best = (sheet.max_y() - row.max_y())
            .min(row.x - sheet.x)
            .min(sheet.max_x() - row.max_x());
        let steps = 96usize;
        let curve = layer_ui::CAPY_CORNER_CURVE;
        let corner_dist = |r_out: f32, dx: f32, dy: f32| -> f32 {
            let mut dmin = f32::INFINITY;
            for i in 0..=steps {
                let a = std::f32::consts::FRAC_PI_2 * (i as f32 / steps as f32);
                let [ux, uy] = curve.point_on_quadrant(a);
                let px = dx + row_r - row_r * ux;
                let py = dy + row_r - row_r * uy;
                for j in 0..=steps {
                    let b = std::f32::consts::FRAC_PI_2 * (j as f32 / steps as f32);
                    let [vx, vy] = curve.point_on_quadrant(b);
                    let qx = r_out - r_out * vx;
                    let qy = r_out - r_out * vy;
                    dmin = dmin.min((px - qx).hypot(py - qy));
                }
            }
            dmin
        };
        if row.x - sheet.x < outer_r[3] {
            best = best.min(corner_dist(outer_r[3], row.x - sheet.x, sheet.max_y() - row.max_y()));
        }
        if sheet.max_x() - row.max_x() < outer_r[2] {
            best = best.min(corner_dist(outer_r[2], sheet.max_x() - row.max_x(), sheet.max_y() - row.max_y()));
        }
        best
    }

    let scroll_to_end = |h: &mut PhoneHarness, scroll_key: ctk::ScrollAreaKey| {
        let binding = *h.host.latest_layout().scroll_bindings.get(&scroll_key).expect("scroll binding");
        let max_scroll = binding.max_scroll_y;
        assert!(max_scroll > 0.5, "list should scroll for bottom-corner scroll-end check");
        let _ = h.host.sync_scroll_offset(scroll_key, max_scroll);
        let _ = h.frame();
        let after = *h.host.latest_layout().scroll_bindings.get(&scroll_key).expect("scroll binding after scroll");
        assert!((after.built_offset_y - max_scroll).abs() <= 1.0, "expected scroll at end {max_scroll}, got {}", after.built_offset_y);
    };

    let hosts = [
        ("portrait-flat", Platform::Android, [390.0_f32, 844.0], ctk::EdgeInsets::default(), ctk::CornerRadii::default()),
        ("landscape-flat", Platform::Android, [844.0, 390.0], ctk::EdgeInsets::default(), ctk::CornerRadii::default()),
        (
            "portrait-iphone",
            Platform::Ios,
            [390.0, 844.0],
            ctk::EdgeInsets { left: 0.0, top: 59.0, right: 0.0, bottom: 34.0 },
            ctk::CornerRadii { top_left: 55.0, top_right: 55.0, bottom_right: 55.0, bottom_left: 55.0 },
        ),
        (
            "landscape-iphone",
            Platform::Ios,
            [844.0, 390.0],
            ctk::EdgeInsets { left: 59.0, top: 0.0, right: 59.0, bottom: 21.0 },
            ctk::CornerRadii { top_left: 55.0, top_right: 55.0, bottom_right: 55.0, bottom_left: 55.0 },
        ),
        (
            "portrait-iphone-no-safe",
            Platform::Ios,
            [390.0, 844.0],
            ctk::EdgeInsets::default(),
            ctk::CornerRadii { top_left: 55.0, top_right: 55.0, bottom_right: 55.0, bottom_left: 55.0 },
        ),
    ];

    let row_r = PhoneLayout::drawer_scale().row_radius();
    let pad = PhoneLayout::drawer_scale().padding();

    for (host_name, platform, viewport, safe_area, corners) in hosts {
        let mut h = PhoneHarness::new(platform, viewport, 1.0, WorkspacePreset::Painter);
        h.set_insets(ctk::WindowInsets { safe_area, corners, ..Default::default() });

        let sheet_radii = |built: &crate::BuiltScene, open: ctk_scene::Rect| -> [f32; 4] {
            built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
                DrawCmd::GlassPanel { rect, radii, .. }
                    if (rect.width - open.width).abs() <= 1.5 && (rect.height - open.height).abs() <= 1.5 => Some(radii.0),
                _ => None,
            }).expect("sheet GlassPanel")
        };

        h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } } }]);
        let built = h.frame();
        let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
        let outer_r = sheet_radii(&built, sheet);
        scroll_to_end(&mut h, crate::panel_ctx::scroll_keys::OverlayScroll::BrushLibrarySets.key());
        let last_brush_set = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(BrushItem::Library(LibraryItem::NewSet)) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).next().expect("Brushes New Set row at scroll end");
        let clearance = min_squircle_bottom_clearance(sheet, outer_r, last_brush_set, row_r);
        assert!(clearance >= pad - 0.5, "{host_name}/Brushes-sets: clearance {clearance:.2} < {pad}");

        let pen_set = h.snap.brush_settings.as_deref()
            .and_then(|v| v.library.as_deref())
            .and_then(|l| l.sets.iter().max_by_key(|s| s.count))
            .map(|s| s.key)
            .expect("largest brush set");
        h.apply([UiAction::BrushLibrary { action: layer_ui::BrushLibraryAction::SelectSet { set: pen_set } }]);
        let _ = h.frame();
        scroll_to_end(&mut h, crate::panel_ctx::scroll_keys::OverlayScroll::BrushLibraryRows.key());
        let last_brush_row = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| matches!(p.item, DialogItem::Brush(BrushItem::Library(LibraryItem::Brush(_)))) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).max_by(|a, b| a.max_y().total_cmp(&b.max_y())).expect("Brushes last preset row at scroll end");
        let clearance = min_squircle_bottom_clearance(sheet, outer_r, last_brush_row, row_r);
        assert!(clearance >= pad - 0.5, "{host_name}/Brushes-rows: clearance {clearance:.2} < {pad}");

        h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }]);
        let built = h.frame();
        let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
        let outer_r = sheet_radii(&built, sheet);
        scroll_to_end(&mut h, crate::panel_ctx::scroll_keys::OverlayScroll::BrushLibrarySets.key());
        let last_filter_set = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| matches!(p.item, DialogItem::Brush(BrushItem::Library(LibraryItem::FilterSet(_)))) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).max_by(|a, b| a.max_y().total_cmp(&b.max_y())).expect("Filters last category at scroll end");
        let clearance = min_squircle_bottom_clearance(sheet, outer_r, last_filter_set, row_r);
        assert!(clearance >= pad - 0.5, "{host_name}/Filters-sets: clearance {clearance:.2} < {pad}");

        let color_cat_hit = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(BrushItem::Library(LibraryItem::FilterSet(ctk::hash_key("Color")))) && p.target == FormTarget::Activate)
                .map(|_| *r)
        });
        if let Some(cat_r) = color_cat_hit {
            let acts = h.tap(PhoneHarness::center(cat_r));
            h.apply(acts);
            let _ = h.frame();
        }
        scroll_to_end(&mut h, crate::panel_ctx::scroll_keys::OverlayScroll::BrushLibraryRows.key());
        let last_filter_row = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| matches!(p.item, DialogItem::Brush(BrushItem::Library(LibraryItem::FilterRow(_)))) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).max_by(|a, b| a.max_y().total_cmp(&b.max_y())).expect("Filters last row at scroll end");
        let clearance = min_squircle_bottom_clearance(sheet, outer_r, last_filter_row, row_r);
        assert!(clearance >= pad - 0.5, "{host_name}/Filters-rows: clearance {clearance:.2} < {pad}");

        h.apply([
            UiAction::Invoke { command: CommandId::Lasso },
            UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Select } },
        ]);
        let built = h.frame();
        let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
        let outer_r = sheet_radii(&built, sheet);
        scroll_to_end(&mut h, crate::panel_ctx::scroll_keys::OverlayScroll::BrushLibraryRows.key());
        let last_select_row = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| matches!(p.item, DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(_)))) && p.target == FormTarget::Activate)
                .map(|_| *r)
        }).max_by(|a, b| a.max_y().total_cmp(&b.max_y())).expect("Select last row at scroll end");
        let clearance = min_squircle_bottom_clearance(sheet, outer_r, last_select_row, row_r);
        assert!(clearance >= pad - 0.5, "{host_name}/Select: clearance {clearance:.2} < {pad}");
    }
}

#[test]
fn phone_color_swatches_align_flush_to_11px_padding_with_main_portrait_26px_and_landscape_27px() {
    use ctk_scene::{DrawCmd, ShapeKind};
    use layer_ui::HeaderItem;

    let swatch_quads_inside = |built: &crate::BuiltScene, containers: &[ctk_scene::Rect]| -> Vec<ctk_scene::Rect> {
        built.scene.display_list.commands.iter().filter_map(|cmd| match *cmd {
            DrawCmd::QuadSdf { rect, shape: ShapeKind::Squircle, .. }
                if rect.width >= 16.0 && rect.height >= 16.0
                    && containers.iter().any(|c| {
                        rect.x >= c.x - 0.5 && rect.max_x() <= c.max_x() + 0.5
                            && rect.y >= c.y - 0.5 && rect.max_y() <= c.max_y() + 0.5
                    }) => Some(rect),
            DrawCmd::Custom(ref draw)
                if layer_ui_kit::color_shaders::is_color_control_cmd(cmd, layer_ui_kit::color_shaders::ColorControlKind::HdrSwatch)
                    && containers.iter().any(|c| {
                        draw.rect.x >= c.x - 0.5 && draw.rect.max_x() <= c.max_x() + 0.5
                            && draw.rect.y >= c.y - 0.5 && draw.rect.max_y() <= c.max_y() + 0.5
                    }) => Some(draw.rect),
            _ => None,
        }).collect()
    };

    for (name, platform, viewport, has_window_controls, expected_h, expected_cols) in [
        ("gtk-portrait", Platform::Gtk, [390.0_f32, 844.0], true, 26.0_f32, 10usize),
        ("android-portrait", Platform::Android, [390.0, 844.0], false, 26.0, 10),
        ("gtk-landscape", Platform::Gtk, [844.0, 390.0], true, 28.0, 8),
        ("android-landscape", Platform::Android, [844.0, 390.0], false, 28.0, 8),
    ] {
        for dark in [true, false] {
            let mut h = PhoneHarness::new(platform, viewport, 1.0, WorkspacePreset::Painter);
            h.dark = dark;
            if !has_window_controls {
                let caps = ctk::WindowCapabilities {
                    window_menu: false,
                    maximize: false,
                    minimize: false,
                    close: false,
                };
                h.host.set_window_chrome(ctk::WindowChromeState::from_flags(false, false, Default::default(), caps));
                h.settle();
            }
            h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
            let mut snap_with_history = h.snap.clone();
            {
                let snap_mut = std::sync::Arc::make_mut(&mut snap_with_history);
                std::sync::Arc::make_mut(&mut snap_mut.brush).color_library.history = vec![
                    layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.8, 0.2, 0.1, 1.0]).unwrap(),
                    layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.5, 0.8, 1.0]).unwrap(),
                ];
                snap_mut.revision += 1;
            }
            h.snap = snap_with_history.clone();
            h.host.update_snapshot(snap_with_history, h.now);
            let _ = h.frame();
            let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. }))
                .expect("Color sheet grip");
            let _ = h.tap(PhoneHarness::center(grip));
            h.now += 800 * MS;
            let built = h.frame();
            let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).expanded);

            let saved_hits: Vec<(ctk_scene::Rect, u64)> = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
                h.host.latest_layout().parts.with_panel(*hit, |panel, p| match p {
                    crate::panels::PanelPart::PaletteSwatch { id, .. } if panel == Panel::Palettes => Some(*id),
                    _ => None,
                }).flatten().map(|id| (*r, id))
            }).collect();
            let hit_rects: Vec<ctk_scene::Rect> = saved_hits.iter().map(|&(r, _)| r).collect();
            let fills = swatch_quads_inside(&built, &hit_rects);
            assert!(!fills.is_empty(), "{name} dark={dark}: missing saved swatch fills");

            let top_y = fills.iter().map(|r| r.y).fold(f32::INFINITY, f32::min);
            let first_row: Vec<ctk_scene::Rect> = fills.iter().copied().filter(|r| (r.y - top_y).abs() <= 1.0).collect();
            assert_eq!(first_row.len(), expected_cols, "{name} dark={dark}: saved swatch columns");

            let min_x = first_row.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);
            let max_x = first_row.iter().map(|r| r.max_x()).fold(f32::NEG_INFINITY, f32::max);
            if viewport[1] > viewport[0] {
                assert!(
                    (min_x - (sheet.x + 11.0)).abs() <= 0.5,
                    "{name} dark={dark}: swatch left gap {} != 11.0",
                    min_x - sheet.x,
                );
            } else {
                let (_, wheel_local, _) = color_sheet_snapshot(&built);
                assert!(min_x > sheet.x + wheel_local.max_x(), "{name} dark={dark}: landscape swatches must sit right of wheel");
            }
            assert!(
                ((sheet.max_x() - max_x) - 11.0).abs() <= 0.5,
                "{name} dark={dark}: swatch right gap {} != 11.0",
                sheet.max_x() - max_x,
            );
            for r in &first_row {
                assert!(
                    (r.height - expected_h).abs() <= 0.5,
                    "{name} dark={dark}: visible swatch height {} != {expected_h}",
                    r.height,
                );
                assert!(
                    r.width >= expected_h - 0.5 && r.width <= expected_h + 1.5,
                    "{name} dark={dark}: visible swatch width {} vs {expected_h}",
                    r.width,
                );
            }

            let history_hits: Vec<ctk_scene::Rect> = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
                h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
                    panel == Panel::Palettes
                        && matches!(p, crate::panels::PanelPart::Action { action: UiAction::Color { action: layer_ui::ColorAction::Definition { .. } }, .. })
                }).filter(|&ok| ok).map(|_| *r)
            }).collect();
            assert_eq!(history_hits.len(), 2, "{name} dark={dark}: expected 2 history swatches");
            let history_fills = swatch_quads_inside(&built, &history_hits);
            assert_eq!(history_fills.len(), 2, "{name} dark={dark}: missing history swatch fills");
            let hist_min_x = history_fills.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);
            if viewport[1] > viewport[0] {
                assert!(
                    (hist_min_x - (sheet.x + 11.0)).abs() <= 0.5,
                    "{name} dark={dark}: history swatch left gap {} != 11.0",
                    hist_min_x - sheet.x,
                );
            } else {
                assert!(
                    (hist_min_x - min_x).abs() <= 0.5,
                    "{name} dark={dark}: landscape history left {hist_min_x} must align with saved swatch left {min_x}",
                );
            }
            assert!(
                (history_fills[0].height - expected_h).abs() <= 0.5,
                "{name} dark={dark}: history swatch height {} != {expected_h}",
                history_fills[0].height,
            );

            let left_hit = saved_hits.iter().copied().filter(|&(r, _)| (r.y - saved_hits[0].0.y).abs() <= 1.0)
                .min_by(|a, b| a.0.x.total_cmp(&b.0.x)).unwrap();
            let right_hit = saved_hits.iter().copied().filter(|&(r, _)| (r.y - saved_hits[0].0.y).abs() <= 1.0)
                .max_by(|a, b| a.0.max_x().total_cmp(&b.0.max_x())).unwrap();
            for (edge_label, hit_r, expected_id) in [("left", left_hit.0, left_hit.1), ("right", right_hit.0, right_hit.1)] {
                let acts = h.tap(PhoneHarness::center(hit_r));
                assert!(
                    acts.iter().any(|a| matches!(
                        a,
                        UiAction::Color { action: layer_ui::ColorAction::Library { action: layer_ui::ColorLibraryAction::Use { id } } }
                            if *id == expected_id
                    )),
                    "{name} dark={dark}: tapping {edge_label} swatch must select id {expected_id}, got {acts:?}",
                );
            }
            let hist_acts = h.tap(PhoneHarness::center(history_hits[0]));
            assert!(
                hist_acts.iter().any(|a| matches!(a, UiAction::Color { action: layer_ui::ColorAction::Definition { .. } })),
                "{name} dark={dark}: tapping history swatch must pick its color, got {hist_acts:?}",
            );
        }
    }

    for (name, platform, vp) in [
        ("tablet-1024", Platform::Ios, [1024.0_f32, 768.0]),
        ("desktop-1440", Platform::Gtk, [1440.0, 900.0]),
    ] {
        let mut session = test_session_with_preset(platform, vp.map(|v| v as u32), WorkspacePreset::Painter);
        let mut host = WorkspaceHost::with_platform(platform);
        host.set_reduced_motion(true);
        let snap0 = apply_host_measurements(&mut session, vp, 1.0, 1);
        host.update_snapshot(snap0, 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 0);
        let color_id = session.state().workspace.layout.header.entries().find_map(|e| match e.item {
            HeaderItem::Tool { control: ToolbarControl::Color } => Some(e.id),
            _ => None,
        }).expect("Sketch header Color");
        session.dispatch(UiAction::ActivateHeaderItem { id: color_id }).unwrap();
        let snap = apply_host_measurements(&mut session, vp, 1.0, 2);
        host.set_accessibility_active(true);
        host.update_snapshot(snap, 10 * MS);
        let built = host.build_scene(vp, 1.0, Some(true), 10 * MS);
        let tree = host.build_accessibility_tree();
        let wheel_x = tree.nodes.iter().find_map(|(_, n)| {
            (n.role() == accesskit::Role::ColorWell).then(|| n.bounds()).flatten().map(|b| b.x0 as f32)
        }).expect("non-phone color wheel x");
        let saved_hits: Vec<ctk_scene::Rect> = host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |panel, p| {
                panel == Panel::Palettes && matches!(p, crate::panels::PanelPart::PaletteSwatch { .. })
            }).filter(|&ok| ok).map(|_| *r)
        }).collect();
        let fills = swatch_quads_inside(&built, &saved_hits);
        let min_hit_x = saved_hits.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);
        let min_fill_x = fills.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);
        let scale = layer_ui::DrawerScale::from_tile_height(48.0);
        let scaled_m = layer_ui_kit::CAPY_METRICS.for_drawer(scale);
        assert!(!scaled_m.drawer.palette_swatches_flush, "{name}: non-phone drawer must not enable phone flush");
        assert!(
            ((min_fill_x - min_hit_x) - scaled_m.drawer.palette_tile_inset).abs() <= 0.5,
            "{name}: non-phone swatch inset {} vs {}",
            min_fill_x - min_hit_x,
            scaled_m.drawer.palette_tile_inset,
        );
        assert!(
            (min_fill_x - wheel_x).abs() <= 1.0,
            "{name}: Color drawer painted swatches must align to painted wheel ({min_fill_x} vs {wheel_x})",
        );
    }
}

#[test]
fn phone_filters_thumbnails_end_at_11px_padding_while_brushes_and_tablet_stay_unchanged() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use ctk_scene::DrawCmd;
    use layer_ui::{DrawerPicker, HeaderItem};
    use layer_ui_kit::components::form::FormTarget;

    for (name, platform, viewport, has_window_controls) in [
        ("gtk-portrait", Platform::Gtk, [390.0_f32, 844.0], true),
        ("android-portrait", Platform::Android, [390.0, 844.0], false),
        ("gtk-landscape", Platform::Gtk, [844.0, 390.0], true),
        ("android-landscape", Platform::Android, [844.0, 390.0], false),
    ] {
        for dark in [true, false] {
            let mut h = PhoneHarness::new(platform, viewport, 1.0, WorkspacePreset::Painter);
            h.dark = dark;
            if !has_window_controls {
                let caps = ctk::WindowCapabilities {
                    window_menu: false,
                    maximize: false,
                    minimize: false,
                    close: false,
                };
                h.host.set_window_chrome(ctk::WindowChromeState::from_flags(false, false, Default::default(), caps));
                h.settle();
            }
            h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }]);
            let filter_ids: Vec<String> = h.snap.brush_settings.as_deref()
                .and_then(|v| v.drawer_picker.as_deref())
                .map(|tp| tp.rows.iter().filter_map(|r| match &r.key {
                    layer_ui::DrawerPickerRowKey::Filter { id } => Some(id.to_string()),
                    _ => None,
                }).collect())
                .unwrap_or_default();
            assert!(!filter_ids.is_empty(), "{name} dark={dark}: Filters rows");
            let mut textures = std::collections::HashSet::new();
            for (idx, id) in filter_ids.iter().enumerate() {
                let tex = 91_000 + idx as u64;
                h.host.set_filter_preview_texture(ctk::hash_key(id.as_str()), tex);
                textures.insert(tex);
            }
            let built = h.frame();
            let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
            let strips: Vec<ctk_scene::Rect> = built.scene.display_list.commands.iter().filter_map(|cmd| match *cmd {
                DrawCmd::Image { texture_id, rect, .. } if textures.contains(&texture_id) => Some(rect),
                _ => None,
            }).collect();
            assert!(!strips.is_empty(), "{name} dark={dark}: missing rendered Filter thumbnail strips");
            let rightmost_max_x = strips.iter().map(|r| r.max_x()).fold(f32::NEG_INFINITY, f32::max);
            let right_gap = sheet.max_x() - rightmost_max_x;
            assert!(
                (right_gap - 11.0).abs() <= 0.5,
                "{name} dark={dark}: Filters right gap {right_gap:.2} != 11.0",
            );

            let first_row = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
                h.host.latest_layout().parts.form_part(*hit)
                    .filter(|p| matches!(p.item, DialogItem::Brush(BrushItem::Library(LibraryItem::FilterRow(_)))) && p.target == FormTarget::Activate)
                    .map(|_| *r)
            }).min_by(|a, b| a.y.total_cmp(&b.y)).expect("first Filter row");
            let acts = h.tap(PhoneHarness::center(first_row));
            h.apply(acts);
            assert!(h.snap.customization.drawer.is_none(), "{name} dark={dark}: tapping filter closes Filters drawer");
            h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }]);
            let built_sel = h.frame();
            let sel_strip = built_sel.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
                DrawCmd::Image { texture_id, rect, clip, .. }
                    if textures.contains(&texture_id)
                        && (rect.y - first_row.y).abs() <= 12.0 => Some((rect, clip)),
                _ => None,
            }).expect("selected Filter strip");
            assert!(
                ((sheet.max_x() - sel_strip.0.max_x()) - 11.0).abs() <= 0.5,
                "{name} dark={dark}: selected Filter right gap {} != 11.0",
                sheet.max_x() - sel_strip.0.max_x(),
            );
            assert!(sel_strip.1.is_some(), "{name} dark={dark}: highlighted Filter strip must clip to rounded row");
        }
    }

    let mut phone_brushes = PhoneHarness::new(Platform::Gtk, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    phone_brushes.apply([UiAction::Invoke { command: CommandId::BrushLibrary }]);
    let built_b = phone_brushes.frame();
    let brush_row = phone_brushes.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
        phone_brushes.host.latest_layout().parts.form_part(*hit)
            .filter(|p| matches!(p.item, DialogItem::Brush(BrushItem::Library(LibraryItem::Brush(_)))) && p.target == FormTarget::Activate)
            .map(|_| *r)
    }).min_by(|a, b| a.y.total_cmp(&b.y)).expect("phone Brush row");
    let brush_label = built_b.scene.display_list.commands.iter().find_map(|cmd| match cmd {
        DrawCmd::TextRun(run) if run.rect.y >= brush_row.y && run.rect.max_y() <= brush_row.max_y() && run.rect.x >= brush_row.x => Some(run.rect),
        _ => None,
    }).expect("phone Brush row label");
    assert!(
        brush_row.max_x() - brush_label.max_x() >= 10.5,
        "phone Brushes row must retain inner padding inside pill, got {}",
        brush_row.max_x() - brush_label.max_x(),
    );

    let mut tablet = test_session_with_preset(Platform::Ios, [1024, 768], WorkspacePreset::Painter);
    let mut host = WorkspaceHost::with_platform(Platform::Ios);
    host.set_reduced_motion(true);
    let snap0 = apply_host_measurements(&mut tablet, [1024.0, 768.0], 1.0, 1);
    host.update_snapshot(snap0, 0);
    let _ = host.build_scene([1024.0, 768.0], 1.0, Some(true), 0);
    let filters_id = tablet.state().workspace.layout.header.entries().find_map(|e| match e.item {
        HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Adjustments } } => Some(e.id),
        _ => None,
    }).expect("tablet Sketch header Adjustments");
    tablet.dispatch(UiAction::ActivateHeaderItem { id: filters_id }).unwrap();
    let snap = apply_host_measurements(&mut tablet, [1024.0, 768.0], 1.0, 2);
    let tablet_filter_ids: Vec<String> = snap.brush_settings.as_deref()
        .and_then(|v| v.drawer_picker.as_deref())
        .map(|tp| tp.rows.iter().filter_map(|r| match &r.key {
            layer_ui::DrawerPickerRowKey::Filter { id } => Some(id.to_string()),
            _ => None,
        }).collect())
        .unwrap_or_default();
    let mut tablet_textures = std::collections::HashSet::new();
    for (idx, id) in tablet_filter_ids.iter().enumerate() {
        let tex = 92_000 + idx as u64;
        host.set_filter_preview_texture(ctk::hash_key(id.as_str()), tex);
        tablet_textures.insert(tex);
    }
    host.update_snapshot(snap, 10 * MS);
    let built = host.build_scene([1024.0, 768.0], 1.0, Some(true), 10 * MS);
    let tablet_row = host.latest_layout().hits.iter().filter_map(|(r, hit)| {
        host.latest_layout().parts.form_part(*hit)
            .filter(|p| matches!(p.item, DialogItem::Brush(BrushItem::Library(LibraryItem::FilterRow(_)))) && p.target == FormTarget::Activate)
            .map(|_| *r)
    }).min_by(|a, b| a.y.total_cmp(&b.y)).expect("tablet Filter row");
    let tablet_strip = built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
        DrawCmd::Image { texture_id, rect, .. }
            if tablet_textures.contains(&texture_id) && (rect.y - tablet_row.y).abs() <= 12.0 => Some(rect),
        _ => None,
    }).expect("tablet Filter strip");
    assert!(
        ((tablet_row.max_x() - tablet_strip.max_x()) - 11.0).abs() <= 0.5,
        "tablet Filters must keep origin/main inner pad_x=11, got {}",
        tablet_row.max_x() - tablet_strip.max_x(),
    );
}

fn transform_descends_from(
    transforms: &ctk_scene::TransformTree,
    mut id: ctk_scene::TransformId,
    ancestor: ctk_scene::TransformId,
) -> bool {
    loop {
        if id == ancestor {
            return true;
        }
        let Some(node) = transforms.get(id) else {
            return false;
        };
        let Some(parent) = node.parent else {
            return false;
        };
        id = parent;
    }
}

fn color_sheet_snapshot(built: &crate::BuiltScene) -> (ctk_scene::Rect, ctk_scene::Rect, Vec<(String, ctk_scene::Rect)>) {
    let (sheet_tx, sheet_world) = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
        DrawCmd::GlassPanel { rect, transform, .. } if rect.width >= 200.0 && rect.height >= 200.0 => {
            let [dx, dy] = world_translation(&built.scene.transforms, *transform);
            Some((*transform, rect.translate(dx, dy)))
        }
        _ => None,
    }).expect("Color sheet GlassPanel");
    let wheel_local = built.scene.display_list.commands.iter().find_map(|cmd| {
        let DrawCmd::Custom(draw) = cmd else { return None };
        if !layer_ui_kit::color_shaders::is_color_control_cmd(cmd, layer_ui_kit::color_shaders::ColorControlKind::Wheel) {
            return None;
        }
        let [dx, dy] = world_translation(&built.scene.transforms, draw.transform);
        Some(draw.rect.translate(dx - sheet_world.x, dy - sheet_world.y))
    }).expect("Color wheel draw command");
    let texts: Vec<(String, ctk_scene::Rect)> = built.scene.display_list.commands.iter().filter_map(|cmd| {
        let DrawCmd::TextRun(run) = cmd else { return None };
        if !transform_descends_from(&built.scene.transforms, run.transform, sheet_tx) {
            return None;
        }
        let [dx, dy] = world_translation(&built.scene.transforms, run.transform);
        Some((run.text.to_string(), run.rect.translate(dx - sheet_world.x, dy - sheet_world.y)))
    }).collect();
    (sheet_world, wheel_local, texts)
}

fn assert_color_drawer_travel_invariance(name: &str, vp: [f32; 2], swapped: bool) {
    let assert_rect_eq = |a: ctk_scene::Rect, b: ctk_scene::Rect, label: &str| {
        for (x, y) in [(a.x, b.x), (a.y, b.y), (a.width, b.width), (a.height, b.height)] {
            assert!((x - y).abs() <= 0.05, "{label}: {a:?} != {b:?}");
        }
    };

    let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Illustrator);
    h.host.set_reduced_motion(false);
    if swapped {
        h.apply([UiAction::Phone { action: PhoneAction::SwapSides }]);
    }
    h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
    h.now += 1_000 * MS;
    let base_built = h.frame();
    let phone = h.layout();
    let policy = phone.sheet_policy(
        layer_ui::PhoneSheetKind::Drawer(layer_ui::PhoneDrawerAnchor::Sheet),
        None,
        false,
    );
    let open_ext = policy.stops[1];
    let expanded_ext = *policy.stops.last().expect("expanded stop");
    let (axis, sign) = layer_ui_kit::components::phone_sheet::edge_sheet_axis_sign(policy.edge);

    let (_, base_wheel, base_texts) = color_sheet_snapshot(&base_built);
    assert!(base_texts.len() >= 6, "{name}: expected wheel ring labels and palette text, got {base_texts:?}");
    assert!(
        base_texts.iter().any(|(t, _)| t.starts_with('#')),
        "{name}: expected hex footer text in Color drawer: {base_texts:?}"
    );

    if !phone.landscape {
        let content_w = policy.layout.open.width - 2.0 * layer_ui::PhoneLayout::drawer_scale().padding();
        let ring_margin = content_w - layer_ui::ColorPanelLayout::new(content_w).expect("color layout").wheel[2];
        assert!(
            base_wheel.width >= content_w - ring_margin - 0.5,
            "{name}: portrait wheel diameter {} < content_width ({content_w}) - ring_label_margin ({ring_margin})",
            base_wheel.width
        );
    }

    let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. }))
        .expect("Color sheet grip");
    let start = PhoneHarness::center(grip);
    let _ = h.touch(251, PointerPhase::Down, start, 2);
    let _ = h.frame();

    let travels = [
        ("0.75", open_ext * 0.75),
        ("0.50", open_ext * 0.50),
        ("0.25", open_ext * 0.25),
        ("1.00", open_ext),
        ("mid", (open_ext + expanded_ext) * 0.5),
        ("expanded", expanded_ext),
        ("overshoot", expanded_ext + 120.0),
    ];

    for (label, target_ext) in travels {
        let mut pos = start;
        pos[axis] += sign * (target_ext - open_ext);
        let _ = h.touch(251, PointerPhase::Move, pos, 16);
        let built = h.frame();
        let (_, wheel, texts) = color_sheet_snapshot(&built);
        assert_rect_eq(wheel, base_wheel, &format!("{name} travel={label} wheel"));
        assert_eq!(
            texts.len(),
            base_texts.len(),
            "{name} travel={label}: text run count changed ({} vs {})",
            texts.len(),
            base_texts.len()
        );
        for (idx, ((t, r), (bt, br))) in texts.iter().zip(&base_texts).enumerate() {
            assert_eq!(t, bt, "{name} travel={label} text[{idx}] changed");
            assert_rect_eq(*r, *br, &format!("{name} travel={label} text[{idx}]={t:?}"));
        }
        if phone.landscape {
            let hex_rect = texts.iter().find_map(|(t, r)| t.starts_with('#').then_some(*r))
                .expect("landscape hex text");
            assert!(
                hex_rect.x > wheel.max_x(),
                "{name} travel={label}: landscape palette hex {hex_rect:?} must start right of wheel {wheel:?}"
            );
            if label == "mid" {
                let leaked = h.host.latest_layout().hits.iter().any(|(_, hit)| {
                    h.host.latest_layout().parts.with_panel(*hit, |panel, _| panel == Panel::Palettes) == Some(true)
                });
                assert!(!leaked, "{name} travel={label}: partially clipped landscape side column must not expose hits outside sheet");
            }
        }
    }
    let _ = h.touch(251, PointerPhase::Cancel, start, 16);
}

#[test]
fn steer25_color_drawer_portrait_full_width_and_travel_invariant() {
    assert_color_drawer_travel_invariance("portrait-390x844", [390.0, 844.0], false);
}

#[test]
fn steer25_color_drawer_landscape_side_palettes_and_travel_invariant() {
    assert_color_drawer_travel_invariance("landscape-844x390", [844.0, 390.0], false);
    assert_color_drawer_travel_invariance("landscape-844x390-swapped", [844.0, 390.0], true);
}

#[test]
fn steer25_color_drawer_scroll_reaches_hex_footer_portrait_and_independent_side_landscape() {
    use crate::panel_ctx::scroll_keys;

    let mut pt = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    pt.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
    let built_open = pt.frame();
    let drawer_key = scroll_keys::OverlayScroll::PhoneDrawer.key();
    let binding = *pt.host.latest_layout().scroll_bindings.get(&drawer_key).expect("portrait Color scroll binding");
    assert!(binding.max_scroll_y > 0.5, "portrait Color at open stop must scroll: {binding:?}");

    let (sheet_open, _, texts_open) = color_sheet_snapshot(&built_open);
    let hex_open_y = texts_open.iter().find_map(|(t, r)| t.starts_with('#').then_some(sheet_open.y + r.max_y()))
        .expect("portrait hex text at open");
    assert!(hex_open_y > sheet_open.max_y(), "hex footer starts below fold at open: {hex_open_y} vs {}", sheet_open.max_y());

    let _ = pt.host.sync_scroll_offset(drawer_key, binding.max_scroll_y);
    let built_end = pt.frame();
    let (sheet_end, _, texts_end) = color_sheet_snapshot(&built_end);
    let hex_end = texts_end.iter().find_map(|(t, r)| t.starts_with('#').then_some(r.translate(sheet_end.x, sheet_end.y)))
        .expect("portrait hex text at scroll end");
    assert!(
        hex_end.y >= sheet_end.y && hex_end.max_y() <= sheet_end.max_y() + 0.5,
        "scrolling portrait Color must bring hex footer {hex_end:?} inside visible sheet {sheet_end:?}"
    );

    let mut ls = PhoneHarness::new(Platform::Gtk, [844.0, 290.0], 1.0, WorkspacePreset::Illustrator);
    ls.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
    let _ = ls.frame();
    let grip = ls.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. }))
        .expect("landscape Color grip");
    let _ = ls.tap(PhoneHarness::center(grip));
    ls.now += 800 * MS;
    let _ = ls.frame();

    let expand_key = ctk::hash_key((10u8, 0u64));
    let chevron = ls.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        (ls.host.latest_layout().parts.with_panel(*hit, |panel, part| {
            panel == Panel::Palettes && matches!(part, crate::panels::PanelPart::LocalButton { key } if *key == expand_key)
        }) == Some(true)).then_some(*r)
    }).expect("landscape history expand chevron");
    let _ = ls.tap(PhoneHarness::center(chevron));
    let before = ls.frame();
    let ls_binding = *ls.host.latest_layout().scroll_bindings.get(&drawer_key).expect("landscape side scroll binding");
    assert!(ls_binding.max_scroll_y > 0.5, "overflowing landscape side column must scroll: {ls_binding:?}");
    let (_, wheel_before, _) = color_sheet_snapshot(&before);

    let _ = ls.host.sync_scroll_offset(drawer_key, ls_binding.max_scroll_y);
    let after = ls.frame();
    let (sheet_after, wheel_after, texts_after) = color_sheet_snapshot(&after);
    assert_eq!(wheel_after, wheel_before, "scrolling landscape side column must not move the Color wheel");
    let ls_hex = texts_after.iter().find_map(|(t, r)| t.starts_with('#').then_some(r.translate(sheet_after.x, sheet_after.y)))
        .expect("landscape hex text at scroll end");
    assert!(
        ls_hex.y >= sheet_after.y && ls_hex.max_y() <= sheet_after.max_y() + 0.5,
        "scrolling landscape side column must bring hex footer {ls_hex:?} inside visible sheet {sheet_after:?}"
    );
}

#[test]
fn phone_settings_bar_more_opens_shared_panel_with_visibility_toggles_matching_tablet() {
    let a11y_node = |host: &mut WorkspaceHost, author: &str| {
        let tree = host.build_accessibility_tree();
        tree.nodes.into_iter().find(|(_, n)| n.author_id() == Some(author)).map(|(_, n)| {
            let b = n.bounds().map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32));
            (b, n.toggled(), n.label().map(str::to_owned))
        })
    };
    let a11y_eye_rows = |host: &mut WorkspaceHost| {
        let tree = host.build_accessibility_tree();
        let sibling_index: std::collections::HashMap<accesskit::NodeId, usize> = tree.nodes.iter()
            .flat_map(|(_, n)| n.children().iter().enumerate().map(|(i, c)| (*c, i))).collect();
        let mut rows: Vec<(usize, String, String, Option<accesskit::Toggled>)> = tree.nodes.into_iter().filter_map(|(id, n)| {
            let author = n.author_id()?;
            if !author.starts_with("settings-bar-eye-") { return None; }
            Some((sibling_index[&id], author.to_owned(), n.label().unwrap_or("").to_owned(), n.toggled()))
        }).collect();
        rows.sort_by_key(|r| r.0);
        rows
    };

    let open_non_phone = |platform: Platform, vp: [f32; 2], filter: bool| {
        let mut session = test_session_with_preset(platform, [vp[0] as u32, vp[1] as u32], WorkspacePreset::Painter);
        if !session.state().workspace.layout.tool_settings_bar {
            session.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).unwrap();
        }
        if filter {
            session.dispatch(UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
        }
        let mut host = WorkspaceHost::with_platform(platform);
        host.set_accessibility_active(true);
        host.set_reduced_motion(true);
        let mut seq = 1u64;
        let mut snap = apply_host_measurements(&mut session, vp, 1.0, seq);
        host.update_snapshot(snap.clone(), 0);
        let mut now = 0u64;
        for _ in 0..4 {
            now += 10 * MS;
            let built = host.build_scene(vp, 1.0, Some(true), now);
            if built.actions.is_empty() { break; }
            for a in built.actions { session.dispatch(a).unwrap(); }
            seq += 1;
            snap = snap_from(&mut session, Some(&snap), seq);
            host.update_snapshot(snap.clone(), now);
        }
        let more = a11y_node(&mut host, "settings-bar-more").and_then(|(b, _, _)| b).expect("non-phone settings-bar-more");
        let center = PhoneHarness::center(more);
        now += 10 * MS;
        let _ = host.dispatch_pointer(PointerEvent::from_source(PointerSource::Mouse { button: MouseButton::Primary }, PointerPhase::Down, center, vp, now));
        now += 10 * MS;
        let _ = host.dispatch_pointer(PointerEvent::from_source(PointerSource::Mouse { button: MouseButton::Primary }, PointerPhase::Up, center, vp, now));
        now += 10 * MS;
        let _ = host.build_scene(vp, 1.0, Some(true), now);
        host
    };

    let mut tablet_brush_host = open_non_phone(Platform::Ios, [1024.0, 768.0], false);
    let tablet_brush_rows: Vec<(String, String)> = a11y_eye_rows(&mut tablet_brush_host)
        .into_iter().map(|(_, id, label, _)| (id, label)).collect();
    assert!(!tablet_brush_rows.is_empty(), "tablet brush popover must have setting rows");
    assert!(a11y_node(&mut tablet_brush_host, "settings-bar-position-bottom-center").is_some());
    assert!(a11y_node(&mut tablet_brush_host, "settings-bar-reset").is_some());
    assert!(a11y_node(&mut tablet_brush_host, "settings-bar-show-toggle").is_some());
    assert!(a11y_node(&mut tablet_brush_host, "settings-bar-edit-brush").is_some());

    let mut desktop_brush_host = open_non_phone(Platform::Gtk, [1440.0, 900.0], false);
    let desktop_brush_rows: Vec<(String, String)> = a11y_eye_rows(&mut desktop_brush_host)
        .into_iter().map(|(_, id, label, _)| (id, label)).collect();
    assert_eq!(desktop_brush_rows, tablet_brush_rows, "desktop popover stays unchanged");
    assert!(a11y_node(&mut desktop_brush_host, "settings-bar-position-bottom-center").is_some());

    let mut tablet_filter_host = open_non_phone(Platform::Ios, [1024.0, 768.0], true);
    let tablet_filter_rows: Vec<(String, String)> = a11y_eye_rows(&mut tablet_filter_host)
        .into_iter().map(|(_, id, label, _)| (id, label)).collect();
    assert!(!tablet_filter_rows.is_empty(), "tablet filter popover must have setting rows");

    for (name, vp) in [("portrait", [390.0, 844.0]), ("landscape", [844.0, 390.0])] {
        for dark in [false, true] {
            let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Illustrator);
            h.dark = dark;
            let mut ws = h.session.state().workspace.clone();
            ws.layout.tool_settings_bar = false;
            h.apply([UiAction::RestoreWorkspace { workspace: Box::new(ws) }]);
            let _ = h.frame();

            let more = a11y_node(&mut h.host, "settings-bar-more").and_then(|(b, _, _)| b)
                .unwrap_or_else(|| panic!("{name} dark={dark}: phone settings-bar-more missing"));
            let acts = h.tap(PhoneHarness::center(more));
            h.apply(acts);
            let _ = h.frame();

            assert_eq!(
                h.snap.active_phone_sheet,
                Some(layer_ui::PhoneSheetKind::SettingsBar),
                "{name} dark={dark}: phone ... must open PhoneSheetKind::SettingsBar",
            );
            assert!(
                h.session.state().customization.drawer.is_none(),
                "{name} dark={dark}: phone ... must open settings bar sheet, not ToolSettings drawer",
            );
            assert!(
                a11y_node(&mut h.host, "settings-bar-position-bottom-center").is_none(),
                "{name} dark={dark}: phone sheet must not show desktop position picker",
            );
            let phone_rows = a11y_eye_rows(&mut h.host);
            let phone_ids_labels: Vec<(String, String)> = phone_rows.iter().map(|(_, id, l, _)| (id.clone(), l.clone())).collect();
            assert_eq!(
                phone_ids_labels, tablet_brush_rows,
                "{name} dark={dark}: phone brush ... rows must match tablet order & labels",
            );
            assert!(a11y_node(&mut h.host, "settings-bar-reset").is_some(), "{name} dark={dark}: Reset missing");

            let visible_eye_author = phone_rows.iter()
                .find(|(_, _, _, t)| *t == Some(accesskit::Toggled::True))
                .map(|(_, id, _, _)| id.clone())
                .expect("at least one visible setting row");
            let setting_id = visible_eye_author.strip_prefix("settings-bar-eye-").unwrap().to_owned();
            assert!(
                h.snap.bar_view(CanvasBarSlot::Settings).unwrap().items.iter().any(|i| i.setting_id() == Some(setting_id.as_str())),
                "{name} dark={dark}: {setting_id} initially visible in bottom bar",
            );
            let eye_rect = a11y_node(&mut h.host, &visible_eye_author).and_then(|(b, _, _)| b).unwrap();
            let toggle_off = h.tap(PhoneHarness::center(eye_rect));
            assert!(
                toggle_off.iter().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::SetBarSettings { .. } })),
                "{name} dark={dark}: tapping eye must emit SetBarSettings: {toggle_off:?}",
            );
            h.apply(toggle_off);
            let _ = h.frame();
            assert_eq!(
                a11y_node(&mut h.host, &visible_eye_author).and_then(|(_, t, _)| t),
                Some(accesskit::Toggled::False),
                "{name} dark={dark}: eye toggled off and sheet stayed open",
            );
            assert!(
                !h.snap.bar_view(CanvasBarSlot::Settings).unwrap().items.iter().any(|i| i.setting_id() == Some(setting_id.as_str())),
                "{name} dark={dark}: hiding {setting_id} removes it from phone bottom bar",
            );
            let eye_rect = a11y_node(&mut h.host, &visible_eye_author).and_then(|(b, _, _)| b).unwrap();
            let toggle_on = h.tap(PhoneHarness::center(eye_rect));
            h.apply(toggle_on);
            let _ = h.frame();
            assert!(
                h.snap.bar_view(CanvasBarSlot::Settings).unwrap().items.iter().any(|i| i.setting_id() == Some(setting_id.as_str())),
                "{name} dark={dark}: showing {setting_id} restores it to phone bottom bar",
            );

            let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
            let scroll_x = sheet.x + 110.0;
            let _ = h.touch(21, PointerPhase::Down, [scroll_x, sheet.max_y() - 50.0], 2);
            for step in 1..=5 {
                let y = (sheet.max_y() - 50.0) - step as f32 * 40.0;
                let _ = h.touch(21, PointerPhase::Move, [scroll_x, y], 16);
            }
            let _ = h.touch(21, PointerPhase::Up, [scroll_x, sheet.max_y() - 250.0], 16);
            h.now += 1_000 * MS;
            let _ = h.frame();

            let show_toggle = a11y_node(&mut h.host, "settings-bar-show-toggle").expect("phone Show Tool Settings Bar toggle");
            assert_eq!(
                show_toggle.1,
                Some(accesskit::Toggled::True),
                "{name} dark={dark}: Show Tool Settings Bar must reflect phone_tool_settings_bar (not desktop tool_settings_bar=false)",
            );
            assert!(a11y_node(&mut h.host, "settings-bar-edit-brush").is_some(), "{name} dark={dark}: Edit Brush missing");

            let show_rect = show_toggle.0.unwrap();
            let hide_bar = h.tap(PhoneHarness::center(show_rect));
            h.apply(hide_bar);
            let _ = h.frame();
            assert!(
                !h.session.state().workspace.layout.phone_tool_settings_bar(WorkspacePreset::Illustrator),
                "{name} dark={dark}: toggling Show Tool Settings Bar turns phone bar off",
            );
            assert_eq!(h.snap.active_phone_sheet, None, "{name} dark={dark}: turning off phone settings bar clears active_phone_sheet");
            assert!(
                a11y_node(&mut h.host, "settings-bar-reset").is_none(),
                "{name} dark={dark}: turning off phone settings bar closes sheet",
            );

            h.apply([UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: "gaussian_blur".into() } }]);
            let _ = h.frame();
            let fmore = a11y_node(&mut h.host, "settings-bar-more").and_then(|(b, _, _)| b).expect("phone filter settings-bar-more");
            let fact = h.tap(PhoneHarness::center(fmore));
            h.apply(fact);
            let _ = h.frame();
            assert_eq!(
                h.snap.active_phone_sheet,
                Some(layer_ui::PhoneSheetKind::SettingsBar),
                "{name} dark={dark}: phone filter ... must open PhoneSheetKind::SettingsBar",
            );
            let frows: Vec<(String, String)> = a11y_eye_rows(&mut h.host)
                .into_iter().map(|(_, id, l, _)| (id, l)).collect();
            assert_eq!(
                frows, tablet_filter_rows,
                "{name} dark={dark}: phone filter ... rows must match tablet filter rows",
            );
            assert!(a11y_node(&mut h.host, "settings-bar-reset").is_some());
            assert!(a11y_node(&mut h.host, "settings-bar-show-toggle").is_none());
            let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
            let freset = a11y_node(&mut h.host, "settings-bar-reset").and_then(|(b, _, _)| b).unwrap();
            assert!(
                freset.x >= sheet.x && freset.max_x() <= sheet.max_x() && freset.y >= sheet.y && freset.max_y() <= sheet.max_y(),
                "{name} dark={dark}: filter ... must live inside phone sheet {sheet:?}, got reset {freset:?}",
            );
        }
    }
}

#[test]
fn landscape_phone_settings_sheet_keeps_rows_below_the_fold_in_the_accessibility_tree() {
    let eye_rows = |host: &mut WorkspaceHost| {
        let tree = host.build_accessibility_tree();
        let sibling_index: std::collections::HashMap<accesskit::NodeId, usize> = tree.nodes.iter()
            .flat_map(|(_, n)| n.children().iter().enumerate().map(|(i, c)| (*c, i))).collect();
        let mut rows: Vec<(usize, String, Option<ctk_scene::Rect>)> = tree.nodes.into_iter().filter_map(|(id, n)| {
            let author = n.author_id()?.strip_prefix("settings-bar-eye-")?.to_owned();
            let bounds = n.bounds().map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32));
            Some((sibling_index[&id], author, bounds))
        }).collect();
        rows.sort_by_key(|r| r.0);
        rows.into_iter().map(|(_, id, b)| (id, b)).collect::<Vec<_>>()
    };
    let mut h = PhoneHarness::new(Platform::Android, [844.0, 390.0], 1.0, WorkspacePreset::Illustrator);
    h.apply([UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Filbert as u32 }]);
    let _ = h.frame();
    let more = h.host.build_accessibility_tree().nodes.into_iter()
        .find_map(|(_, n)| (n.author_id() == Some("settings-bar-more")).then(|| n.bounds()).flatten())
        .map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
        .expect("phone settings-bar-more");
    let acts = h.tap(PhoneHarness::center(more));
    h.apply(acts);
    let _ = h.frame();
    let bar = h.snap.bar_view(CanvasBarSlot::Settings).unwrap();
    assert_eq!(bar.items.len(), 2, "Filbert shows two controls on the bar");
    let expected: Vec<String> = bar.entries.iter().filter(|e| e.item.is_some()).map(|e| e.id.clone()).collect();

    let rows = eye_rows(&mut h.host);
    assert_eq!(rows.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), expected, "every row is in the accessibility tree in order");
    let (last, last_bounds) = rows.last().unwrap();
    assert_eq!(*last_bounds, None, "{last} lies below the fold and has no bounds until scrolled into view");

    let (key, binding) = h.host.latest_layout().scroll_bindings.iter().find(|(_, b)| b.max_scroll_y > 0.5)
        .map(|(k, b)| (*k, *b)).expect("landscape sheet scrolls");
    let _ = h.host.sync_scroll_offset(key, binding.max_scroll_y);
    let _ = h.frame();
    let rows = eye_rows(&mut h.host);
    assert_eq!(rows.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), expected, "scrolling keeps every row in the tree");
    let (last, last_bounds) = rows.last().unwrap();
    let last_bounds = last_bounds.unwrap_or_else(|| panic!("{last} has bounds once scrolled into view"));
    assert!(
        last_bounds.y >= binding.viewport_rect.y && last_bounds.max_y() <= binding.viewport_rect.max_y(),
        "{last} {last_bounds:?} is inside the sheet viewport {:?} at the end of the scroll", binding.viewport_rect,
    );
}

#[test]
fn phone_settings_bar_sheet_row_reorder_grips_and_sheet_drag_dismiss_stay_separate() {
    let a11y_node = |host: &mut WorkspaceHost, author: &str| {
        let tree = host.build_accessibility_tree();
        tree.nodes.into_iter().find(|(_, n)| n.author_id() == Some(author)).and_then(|(_, n)| {
            n.bounds().map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
        })
    };
    let a11y_grips = |host: &mut WorkspaceHost| {
        let tree = host.build_accessibility_tree();
        let mut grips: Vec<(f32, String, ctk_scene::Rect)> = tree.nodes.into_iter().filter_map(|(_, n)| {
            let author = n.author_id()?;
            if !author.starts_with("settings-bar-grip-") { return None; }
            let b = n.bounds()?;
            let r = ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32);
            Some((r.y, author.to_owned(), r))
        }).collect();
        grips.sort_by(|a, b| a.0.total_cmp(&b.0));
        grips
    };

    for (name, vp) in [("portrait", [390.0, 844.0]), ("landscape", [844.0, 390.0])] {
        let landscape = vp[0] > vp[1];
        let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Illustrator);
        h.host.set_reduced_motion(false);
        let _ = h.frame();

        let open_sheet = |h: &mut PhoneHarness| {
            let more = a11y_node(&mut h.host, "settings-bar-more").expect("settings-bar-more");
            let acts = h.tap(PhoneHarness::center(more));
            h.apply(acts);
            h.now += 1_000 * MS;
            let _ = h.frame();
        };
        open_sheet(&mut h);

        let sources = [
            ("touch", PointerSource::Touch { id: 41 }),
            ("pen", PointerSource::Pen { tool_id: 1 }),
            ("mouse", PointerSource::Mouse { button: MouseButton::Primary }),
        ];
        for (src_name, source) in sources {
            let grips = a11y_grips(&mut h.host);
            assert!(grips.len() >= 2, "{name}/{src_name}: expected >=2 reorder grips, got {}", grips.len());
            let (first_id, second_id) = (grips[0].1.clone(), grips[1].1.clone());
            let p0 = PhoneHarness::center(grips[0].2);
            let p1 = PhoneHarness::center(grips[1].2);
            let drop_p = [p0[0], p1[1] + grips[1].2.height * 0.75];

            let mut out = Vec::new();
            h.now += 4 * MS;
            out.extend(h.host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, p0, vp, h.now).with_device_ns(h.now)).into_ui_actions());
            for step in 1..=5 {
                let t = step as f32 / 5.0;
                let p = [p0[0], p0[1] + (drop_p[1] - p0[1]) * t];
                h.now += 16 * MS;
                out.extend(h.host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Move, p, vp, h.now).with_device_ns(h.now)).into_ui_actions());
            }
            h.now += 16 * MS;
            out.extend(h.host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, drop_p, vp, h.now).with_device_ns(h.now)).into_ui_actions());

            assert!(
                out.iter().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::SetBarSettings { .. } })),
                "{name}/{src_name}: dragging row grip must emit SetBarSettings: {out:?}",
            );
            assert!(
                !out.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })),
                "{name}/{src_name}: dragging row grip must NOT dismiss sheet: {out:?}",
            );
            h.apply(out);
            let _ = h.frame();
            let after = a11y_grips(&mut h.host);
            assert_eq!(after[0].1, second_id, "{name}/{src_name}: row 1 moved to slot 0");
            assert_eq!(after[1].1, first_id, "{name}/{src_name}: row 0 moved to slot 1");
        }

        let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
        let grip_start = if landscape {
            [sheet.x + 5.0, sheet.y + sheet.height * 0.5]
        } else {
            [sheet.x + sheet.width * 0.5, sheet.y + 5.0]
        };
        let grip_mid = if landscape { [grip_start[0] + 120.0, grip_start[1]] } else { [grip_start[0], grip_start[1] + 120.0] };
        let grip_end = if landscape { [grip_start[0] + 340.0, grip_start[1]] } else { [grip_start[0], grip_start[1] + 340.0] };
        let mut grip_out: Vec<UiAction> = h.touch(51, PointerPhase::Down, grip_start, 2).into_ui_actions().collect();
        grip_out.extend(h.touch(51, PointerPhase::Move, grip_mid, 12).into_ui_actions());
        grip_out.extend(h.touch(51, PointerPhase::Up, grip_end, 12).into_ui_actions());
        assert!(
            grip_out.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })),
            "{name}: dragging sheet grip handle must dismiss sheet: {grip_out:?}",
        );
        assert!(
            !grip_out.iter().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::SetBarSettings { .. } })),
            "{name}: dragging sheet grip must NOT reorder rows: {grip_out:?}",
        );
        h.apply(grip_out);
        h.now += 1_000 * MS;
        let _ = h.frame();

        open_sheet(&mut h);
        let header_start = [sheet.x + 48.0, sheet.y + 22.0];
        let header_mid = if landscape { [header_start[0] + 120.0, header_start[1]] } else { [header_start[0], header_start[1] + 120.0] };
        let header_end = if landscape { [header_start[0] + 340.0, header_start[1]] } else { [header_start[0], header_start[1] + 340.0] };
        let mut hdr_out: Vec<UiAction> = h.touch(52, PointerPhase::Down, header_start, 2).into_ui_actions().collect();
        hdr_out.extend(h.touch(52, PointerPhase::Move, header_mid, 12).into_ui_actions());
        hdr_out.extend(h.touch(52, PointerPhase::Up, header_end, 12).into_ui_actions());
        assert!(
            hdr_out.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })),
            "{name}: dragging empty header space must dismiss sheet: {hdr_out:?}",
        );
        assert!(
            !hdr_out.iter().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::SetBarSettings { .. } })),
            "{name}: dragging empty header space must NOT reorder rows: {hdr_out:?}",
        );
        h.apply(hdr_out);
        h.now += 1_000 * MS;
        let _ = h.frame();
    }

    for bottom_inset in [34.0_f32, 0.0] {
        let mut h = PhoneHarness::new(Platform::Ios, [390.0, 844.0], 3.0, WorkspacePreset::Illustrator);
        h.set_insets(ctk::WindowInsets {
            safe_area: ctk::EdgeInsets { top: 59.0, bottom: bottom_inset, ..Default::default() },
            corners: ctk::CornerRadii { top_left: 47.0, top_right: 47.0, bottom_right: 47.0, bottom_left: 47.0 },
            ..Default::default()
        });
        let more = a11y_node(&mut h.host, "settings-bar-more").expect("iPhone settings-bar-more");
        let acts = h.tap(PhoneHarness::center(more));
        h.apply(acts);
        let _ = h.frame();
        let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
        let scroll_x = sheet.x + 110.0;
        let _ = h.touch(61, PointerPhase::Down, [scroll_x, sheet.max_y() - 50.0], 2);
        for step in 1..=5 {
            let y = (sheet.max_y() - 50.0) - step as f32 * 40.0;
            let _ = h.touch(61, PointerPhase::Move, [scroll_x, y], 16);
        }
        let _ = h.touch(61, PointerPhase::Up, [scroll_x, sheet.max_y() - 250.0], 16);
        h.now += 1_000 * MS;
        let built = h.frame();
        if let Some(target) = h.host.direct_scroll_targets().into_iter()
            .find(|t| t.viewport_rect.y >= sheet.y && t.viewport_rect.max_y() <= sheet.max_y() && t.max_scroll_y > 0.0)
        {
            let rendered_scroll = built.scene.scrolls.get(target.scroll_id).map_or(0.0, |s| s.offset.current()[1]);
            assert!((rendered_scroll - target.max_scroll_y).abs() <= 0.5, "bottom_inset={bottom_inset}: scroll reached end ({rendered_scroll} vs {})", target.max_scroll_y);
        }
        let last = a11y_node(&mut h.host, "settings-bar-show-toggle").expect("iPhone Show tool settings bar row at scroll end");
        let clearance = sheet.max_y() - last.max_y() + layer_ui_kit::CAPY_METRICS.radius.control;
        assert!(
            clearance >= 39.0 - 0.5,
            "bottom_inset={bottom_inset}: last row bottom clearance {clearance:.2} must clear 39px (47-8) iPhone corners",
        );
    }
}

#[test]
fn group4_stale_sheet_grip_dismiss_does_not_close_replacement_sheet() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    h.host.set_reduced_motion(false);
    let _ = h.frame();

    let layers_id = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
        .find(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::Panel { panel: Panel::Layers })))
        .map(|t| t.id).expect("Layers tile");
    let color_id = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
        .find(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::Color | ToolbarControl::Panel { panel: Panel::Color })))
        .map(|t| t.id).expect("Color tile");

    let open_layers = h.tap(PhoneHarness::center(h.part_rect(PhonePart::Tile(layers_id)).unwrap()));
    h.apply(open_layers);
    h.now += 1_000 * MS;
    let _ = h.frame();
    assert_eq!(h.snap.active_phone_sheet, Some(layer_ui::PhoneSheetKind::Drawer(layer_ui::PhoneDrawerAnchor::Tool(layers_id))));

    let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("Layers sheet grip");
    let start = PhoneHarness::center(grip);
    let _ = h.touch(10, PointerPhase::Down, start, 2);
    let _ = h.touch(10, PointerPhase::Move, [start[0], start[1] + 180.0], 12);
    let stale_dismiss: Vec<_> = h.touch(10, PointerPhase::Up, [start[0], start[1] + 340.0], 12).into_ui_actions().collect();
    assert!(stale_dismiss.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })), "{stale_dismiss:?}");

    let open_color = h.snap.controls.wrap_action(
        layer_ui::ControlSurface::PhoneGrid,
        UiAction::Phone { action: PhoneAction::ActivateTile { id: color_id } },
    ).unwrap();
    h.apply([open_color]);
    h.now += 1_000 * MS;
    let _ = h.frame();
    assert_eq!(h.snap.active_phone_sheet, Some(layer_ui::PhoneSheetKind::Drawer(layer_ui::PhoneDrawerAnchor::Tool(color_id))));

    h.apply(stale_dismiss);
    let _ = h.frame();
    assert_eq!(
        h.snap.active_phone_sheet,
        Some(layer_ui::PhoneSheetKind::Drawer(layer_ui::PhoneDrawerAnchor::Tool(color_id))),
        "stale grip DismissSheet from Layers must NOT close replacement Color sheet",
    );

    let grip2 = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("Color sheet grip");
    let start2 = PhoneHarness::center(grip2);
    let _ = h.touch(11, PointerPhase::Down, start2, 2);
    let _ = h.touch(11, PointerPhase::Move, [start2[0], start2[1] + 180.0], 12);
    let fresh_dismiss: Vec<_> = h.touch(11, PointerPhase::Up, [start2[0], start2[1] + 340.0], 12).into_ui_actions().collect();
    h.apply(fresh_dismiss);
    h.now += 1_000 * MS;
    let _ = h.frame();
    assert_eq!(h.snap.active_phone_sheet, None, "fresh grip DismissSheet closes current sheet");

    let reopen = h.snap.controls.wrap_action(
        layer_ui::ControlSurface::PhoneGrid,
        UiAction::Phone { action: PhoneAction::ActivateTile { id: color_id } },
    ).unwrap();
    h.apply([reopen]);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let back_actions: Vec<_> = h.host.handle_back_gesture(BackGesture::Committed, h.now + 10 * MS).into_ui_actions().collect();
    h.apply(back_actions);
    assert_eq!(h.snap.active_phone_sheet, None, "hardware Back still dismisses active sheet");
}

#[test]
fn group4_stale_settings_bar_more_double_tap_and_tool_switch_drop_silently() {
    let a11y_rect = |host: &mut WorkspaceHost, author: &str| {
        host.build_accessibility_tree().nodes.into_iter()
            .find(|(_, n)| n.author_id() == Some(author))
            .and_then(|(_, n)| n.bounds())
            .map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
    };

    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    let _ = h.frame();
    let more = a11y_rect(&mut h.host, "settings-bar-more").expect("settings-bar-more");
    let first_tap = h.tap(PhoneHarness::center(more));
    let second_tap = h.tap(PhoneHarness::center(more));
    assert!(first_tap.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::SettingsBar { .. } })));
    assert!(second_tap.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::SettingsBar { .. } })));

    h.apply(first_tap);
    h.apply(second_tap);
    let _ = h.frame();
    assert_eq!(
        h.snap.active_phone_sheet,
        Some(layer_ui::PhoneSheetKind::SettingsBar),
        "double-tapping ... before first frame presents must keep SettingsBar open",
    );

    let mut h2 = PhoneHarness::new(Platform::Android, [844.0, 390.0], 1.0, WorkspacePreset::Illustrator);
    let _ = h2.frame();
    let brush_more = a11y_rect(&mut h2.host, "settings-bar-more").expect("landscape brush settings-bar-more");
    let stale_brush_tap = h2.tap(PhoneHarness::center(brush_more));
    h2.apply([UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: "gaussian_blur".into() } }]);
    let _ = h2.frame();
    h2.apply(stale_brush_tap);
    let _ = h2.frame();
    assert_eq!(
        h2.snap.active_phone_sheet,
        None,
        "stale ... tap from Brush bar must NOT open Filter SettingsBar sheet",
    );

    let filter_more = a11y_rect(&mut h2.host, "settings-bar-more").expect("landscape filter settings-bar-more");
    let open_filter = h2.tap(PhoneHarness::center(filter_more));
    h2.apply(open_filter);
    let _ = h2.frame();
    assert_eq!(h2.snap.active_phone_sheet, Some(layer_ui::PhoneSheetKind::SettingsBar));
    let cur_ctx = h2.snap.bar_view(CanvasBarSlot::Settings).unwrap().context;
    let cur_sheet = h2.snap.layout.phone.sheet_serial;
    h2.apply([UiAction::Phone {
        action: PhoneAction::SettingsBar { context: Some(cur_ctx), sheet: Some(cur_sheet) },
    }]);
    let _ = h2.frame();
    assert_eq!(h2.snap.active_phone_sheet, None, "fresh SettingsBar action with current context & sheet toggles closed");
    let reopen_filter = h2.tap(PhoneHarness::center(filter_more));
    h2.apply(reopen_filter);
    let _ = h2.frame();
    assert_eq!(h2.snap.active_phone_sheet, Some(layer_ui::PhoneSheetKind::SettingsBar), "fresh ... tap reopens Filter SettingsBar");
}

#[test]
fn group4_stale_phone_menu_navigation_and_reopen_actions_drop_silently() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    h.configure_two_workspaces();
    let _ = h.frame();

    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    let _ = h.frame();

    let file_pos = h.snap.phone_menu.as_deref().unwrap().pages.iter()
        .find(|p| p.id == layer_ui::PhoneMenuRoute::default()).unwrap()
        .sections.iter().enumerate()
        .find_map(|(si, sec)| sec.iter().enumerate().find_map(|(ri, row)| {
            row.target.as_ref().is_some_and(|r| r.page == Some(layer_ui::MenuPageId::Application(layer_ui::ApplicationMenu::File))).then_some([si, ri])
        })).expect("File row");
    let edit_pos = h.snap.phone_menu.as_deref().unwrap().pages.iter()
        .find(|p| p.id == layer_ui::PhoneMenuRoute::default()).unwrap()
        .sections.iter().enumerate()
        .find_map(|(si, sec)| sec.iter().enumerate().find_map(|(ri, row)| {
            row.target.as_ref().is_some_and(|r| r.page == Some(layer_ui::MenuPageId::Application(layer_ui::ApplicationMenu::Edit))).then_some([si, ri])
        })).expect("Edit row");

    let file_rect = h.menu_part_rect(PhoneMenuPart::Row(file_pos)).expect("File row hit");
    let edit_rect = h.menu_part_rect(PhoneMenuPart::Row(edit_pos)).expect("Edit row hit");
    let switcher_rect = h.menu_part_rect(PhoneMenuPart::Switcher).expect("Workspaces switcher hit");

    let select_file = h.tap(PhoneHarness::center(file_rect));
    let open_workspaces = h.tap(PhoneHarness::center(switcher_rect));
    let select_edit = h.tap(PhoneHarness::center(edit_rect));

    h.apply(select_edit);
    let _ = h.frame();
    assert_eq!(h.snap.layout.phone.menu_navigation.current().page, Some(layer_ui::MenuPageId::Application(layer_ui::ApplicationMenu::Edit)));

    for a in select_file.clone() {
        h.session.dispatch(a).unwrap();
    }
    h.publish();
    assert_eq!(
        h.snap.layout.phone.menu_navigation.current().page,
        Some(layer_ui::MenuPageId::Application(layer_ui::ApplicationMenu::Edit)),
        "stale MenuSelect(File) from root must NOT jump out of Edit",
    );

    h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]);
    let _ = h.frame();
    assert_eq!(h.snap.active_phone_sheet, Some(layer_ui::PhoneSheetKind::Drawer(layer_ui::PhoneDrawerAnchor::Sheet)));

    for a in select_file {
        h.session.dispatch(a).expect("stale MenuSelect after close must drop silently without Err");
    }
    for a in open_workspaces {
        h.session.dispatch(a).unwrap();
    }
    h.publish();
    assert!(!h.snap.layout.phone.menu, "stale MenuOpen(Workspaces) must NOT reopen closed menu");
    assert_eq!(
        h.snap.active_phone_sheet,
        Some(layer_ui::PhoneSheetKind::Drawer(layer_ui::PhoneDrawerAnchor::Sheet)),
        "stale MenuOpen must NOT close Layers sheet",
    );

    h.apply([UiAction::Phone { action: PhoneAction::MenuOpen { page: layer_ui::MenuPageId::Application(layer_ui::ApplicationMenu::File), menu: None } }]);
    let _ = h.frame();
    let back_rect = h.menu_part_rect(PhoneMenuPart::Back).expect("File Back hit");
    let stale_back = h.tap(PhoneHarness::center(back_rect));

    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    h.apply([UiAction::Phone { action: PhoneAction::MenuOpen { page: layer_ui::MenuPageId::Application(layer_ui::ApplicationMenu::File), menu: None } }]);
    let _ = h.frame();
    h.apply(stale_back);
    assert_eq!(
        h.snap.layout.phone.menu_navigation.current().page,
        Some(layer_ui::MenuPageId::Application(layer_ui::ApplicationMenu::File)),
        "stale MenuBack(File) from earlier open must NOT pop reopened File page",
    );

    let fresh_back = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Back).unwrap()));
    h.apply(fresh_back);
    let _ = h.frame();
    assert_eq!(h.snap.layout.phone.menu_navigation.current().page, None, "fresh Back tap returns to root");

    let swap_idx = h.snap.phone_menu.as_deref().unwrap().strip.iter()
        .position(|i| matches!(i.action, Some(UiAction::Phone { action: PhoneAction::SwapSides })))
        .expect("SwapSides footer strip item");
    let swap_rect = h.menu_part_rect(PhoneMenuPart::Strip(swap_idx)).expect("SwapSides strip hit");
    let stale_swap = h.tap(PhoneHarness::center(swap_rect));
    let swapped_before = h.session.state().phone.swapped;
    h.session.dispatch(UiAction::Phone { action: PhoneAction::Menu }).unwrap();
    h.session.dispatch(UiAction::Phone { action: PhoneAction::Menu }).unwrap();
    for a in stale_swap {
        h.session.dispatch(a).unwrap();
    }
    assert_eq!(
        h.session.state().phone.swapped,
        swapped_before,
        "stale PhoneMenu strip offer across same-batch close+reopen must drop silently",
    );
}

#[test]
fn group4_stale_workspace_pager_swipe_does_not_revert_workspace_switch() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    h.host.set_reduced_motion(false);
    let fx = SwitcherFixture::new(Platform::Android, &[
        ("sketch", "Sketch", WorkspacePreset::Painter),
        ("paint", "Paint", WorkspacePreset::Illustrator),
        ("photo", "Photo", WorkspacePreset::Photographer),
    ]);
    fx.activate(&mut h, "paint");
    h.settle();
    let _ = h.frame();

    let first_tile = h.snap.phone_bar.as_deref().unwrap().tiles[0].id;
    let start = PhoneHarness::center(h.part_rect(PhonePart::Tile(first_tile)).unwrap());
    let _ = h.touch(20, PointerPhase::Down, start, 2);
    let _ = h.touch(20, PointerPhase::Move, [start[0] + 60.0, start[1]], 16);
    let _ = h.touch(20, PointerPhase::Move, [start[0] + 220.0, start[1]], 16);
    let stale_swipe: Vec<_> = h.touch(20, PointerPhase::Up, [start[0] + 260.0, start[1]], 16).into_ui_actions().collect();
    assert!(
        stale_swipe.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { target, .. } } if target == "sketch")),
        "right swipe on Paint emits BeginWorkspaceSwitch(sketch): {stale_swipe:?}",
    );

    fx.activate(&mut h, "photo");
    h.settle();
    let _ = h.frame();
    assert_eq!(h.snap.layout.workspace_id.as_deref(), Some("photo"));

    h.apply(stale_swipe);
    assert_eq!(
        h.session.state().phone.pending_workspace_switch,
        None,
        "stale BeginWorkspaceSwitch(sketch) from Paint must NOT start switch away from Photo",
    );
    assert!(
        !h.session.state().requests.iter().any(|r| matches!(r.kind, layer_ui::HostRequestKind::Workspace { .. })),
        "stale BeginWorkspaceSwitch must NOT emit HostRequestKind::Workspace",
    );

    let photo_tile = h.snap.phone_bar.as_deref().unwrap().tiles[0].id;
    let pstart = PhoneHarness::center(h.part_rect(PhonePart::Tile(photo_tile)).unwrap());
    let _ = h.touch(21, PointerPhase::Down, pstart, 2);
    let _ = h.touch(21, PointerPhase::Move, [pstart[0] + 60.0, pstart[1]], 16);
    let _ = h.touch(21, PointerPhase::Move, [pstart[0] + 220.0, pstart[1]], 16);
    let fresh_swipe: Vec<_> = h.touch(21, PointerPhase::Up, [pstart[0] + 260.0, pstart[1]], 16).into_ui_actions().collect();
    h.apply(fresh_swipe);
    assert_eq!(
        h.session.state().phone.pending_workspace_switch.as_ref().map(|p| p.target.as_str()),
        Some("paint"),
        "fresh swipe on Photo still initiates switch to Paint",
    );
}

#[test]
fn group4_stale_phone_grid_reorder_pickup_and_drop_across_workspace_switch() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    let fx = SwitcherFixture::new(Platform::Android, &[
        ("sketch", "Sketch", WorkspacePreset::Painter),
        ("ink", "Ink", WorkspacePreset::Painter),
    ]);
    fx.activate(&mut h, "sketch");
    h.settle();
    let _ = h.frame();

    let sketch_tiles = h.snap.phone_bar.as_deref().unwrap().tiles.clone();
    let src_id = sketch_tiles.iter().find(|t| matches!(t.kind, PhoneTileKind::Control(_))).unwrap().id;
    let dst_id = sketch_tiles.last().unwrap().id;
    let from_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(src_id)).unwrap());
    let to_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(dst_id)).unwrap());

    let _ = h.touch(30, PointerPhase::Down, from_pt, 2);
    let due = h.host.next_timer_ns().expect("hold timer for Sketch reorder");
    h.now = due;
    let _ = h.host.tick_timers(due);
    let _ = h.touch(30, PointerPhase::Move, to_pt, 16);
    let stale_move: Vec<_> = h.touch(30, PointerPhase::Up, to_pt, 16).into_ui_actions().collect();
    assert!(
        stale_move.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MoveTool { tile, .. } } if *tile == src_id)),
        "drag drop emits MoveTool: {stale_move:?}",
    );

    fx.activate(&mut h, "ink");
    h.settle();
    let _ = h.frame();
    let ink_order_before: Vec<u32> = h.session.state().effective_phone_grid().tiles.iter().map(|t| t.id).collect();
    assert!(ink_order_before.contains(&src_id), "Ink also shares tile id {src_id}");

    h.apply(stale_move);
    let ink_order_after: Vec<u32> = h.session.state().effective_phone_grid().tiles.iter().map(|t| t.id).collect();
    assert_eq!(
        ink_order_after, ink_order_before,
        "stale MoveTool from Sketch must NOT reorder Ink's grid",
    );

    fx.activate(&mut h, "sketch");
    h.settle();
    let _ = h.frame();
    let from_pt2 = PhoneHarness::center(h.part_rect(PhonePart::Tile(src_id)).unwrap());
    let to_pt2 = PhoneHarness::center(h.part_rect(PhonePart::Tile(dst_id)).unwrap());
    let _ = h.touch(31, PointerPhase::Down, from_pt2, 2);
    let due2 = h.host.next_timer_ns().expect("hold timer for mid-drag workspace switch");
    h.now = due2;
    let _ = h.host.tick_timers(due2);
    let _ = h.touch(31, PointerPhase::Move, [from_pt2[0] + 20.0, from_pt2[1]], 16);

    fx.activate(&mut h, "ink");
    let mid_drop: Vec<_> = h.touch(31, PointerPhase::Up, to_pt2, 16).into_ui_actions().collect();
    assert!(
        !mid_drop.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MoveTool { .. } })),
        "workspace switch mid-drag must cancel reorder and never emit MoveTool for Ink: {mid_drop:?}",
    );

    h.settle();
    let _ = h.frame();
    let ink_tiles = h.snap.phone_bar.as_deref().unwrap().tiles.clone();
    let p_src = ink_tiles.iter().find(|t| matches!(t.kind, PhoneTileKind::Control(_))).unwrap().id;
    let p_dst = ink_tiles.last().unwrap().id;
    let p_from = PhoneHarness::center(h.part_rect(PhonePart::Tile(p_src)).unwrap());
    let p_to = PhoneHarness::center(h.part_rect(PhonePart::Tile(p_dst)).unwrap());
    let _ = h.touch(32, PointerPhase::Down, p_from, 2);
    let due3 = h.host.next_timer_ns().expect("hold timer for fresh Ink reorder");
    h.now = due3;
    let _ = h.host.tick_timers(due3);
    let _ = h.touch(32, PointerPhase::Move, p_to, 16);
    let fresh_move: Vec<_> = h.touch(32, PointerPhase::Up, p_to, 16).into_ui_actions().collect();
    h.apply(fresh_move);
    let ink_order_reordered: Vec<u32> = h.session.state().effective_phone_grid().tiles.iter().map(|t| t.id).collect();
    assert_ne!(ink_order_reordered, ink_order_before, "fresh reorder on Ink still moves tile");
}

#[test]
fn group4_stale_phone_grid_context_menu_remove_and_insert_across_workspace_switch() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    let fx = SwitcherFixture::new(Platform::Android, &[
        ("sketch", "Sketch", WorkspacePreset::Painter),
        ("ink", "Ink", WorkspacePreset::Painter),
    ]);
    fx.activate(&mut h, "sketch");
    h.settle();
    let _ = h.frame();

    let sketch_tiles = h.snap.phone_bar.as_deref().unwrap().tiles.clone();
    let tile_id = sketch_tiles.iter().find(|t| t.kind.removable()).unwrap().id;
    let tile_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(tile_id)).unwrap());

    let click_menu_item = |h: &mut PhoneHarness, needle: &str, touch_id: u64| -> Vec<UiAction> {
        let _ = h.touch(touch_id, PointerPhase::Down, tile_pt, 2);
        let due = h.host.next_timer_ns().expect("hold timer on tile");
        h.now = due;
        assert!(h.host.tick_timers(due).popup_changed);
        let _ = h.touch(touch_id, PointerPhase::Up, tile_pt, 5);
        let item_rect = h.host.active_menu_popup().expect("tile popup").items.iter()
            .find(|i| i.label.contains(needle))
            .map(|i| i.rect)
            .unwrap_or_else(|| panic!("menu item containing {needle}"));
        let pt = h.host.menu_row_center(item_rect);
        h.host.popup_pointer_click(pt).into_ui_actions().collect()
    };

    let stale_remove = click_menu_item(&mut h, "Remove", 40);
    assert!(stale_remove.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::RemoveTool { tile, .. } } if *tile == tile_id)));
    let stale_insert = click_menu_item(&mut h, "Insert", 41);
    assert!(stale_insert.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::InsertTools { before: Some(b), .. } } if *b == tile_id)));

    fx.activate(&mut h, "ink");
    h.settle();
    let _ = h.frame();
    let ink_tiles_before: Vec<u32> = h.session.state().effective_phone_grid().tiles.iter().map(|t| t.id).collect();
    assert!(ink_tiles_before.contains(&tile_id), "Ink also has removable tile id {tile_id}");

    h.apply(stale_remove);
    let ink_tiles_after: Vec<u32> = h.session.state().effective_phone_grid().tiles.iter().map(|t| t.id).collect();
    assert_eq!(
        ink_tiles_after, ink_tiles_before,
        "stale RemoveTool from Sketch must NOT delete Ink's tile {tile_id}",
    );

    h.apply(stale_insert);
    assert!(
        h.session.state().customization.picker.is_none(),
        "stale InsertTools from Sketch must NOT open Tool Picker on Ink",
    );

    let fresh_insert = click_menu_item(&mut h, "Insert", 42);
    h.apply(fresh_insert);
    assert!(h.session.state().customization.picker.is_some(), "fresh InsertTools on Ink opens Tool Picker");
    let picker_id = h.snap.tool_picker.as_ref().unwrap().id;
    h.apply([UiAction::Customize { action: CustomizationAction::CancelTools { id: picker_id } }]);
    let fresh_remove = click_menu_item(&mut h, "Remove", 43);
    h.apply(fresh_remove);
    assert!(!h.session.state().effective_phone_grid().tiles.iter().any(|t| t.id == tile_id), "fresh RemoveTool on Ink removes tile");
}

fn run_phone_command_search(h: &mut PhoneHarness, query: &str, expected_effect: &str) {
    use crate::overlays::OverlayPart;
    use layer_ui::CommandSearchAction;

    h.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
    let _ = h.frame();
    assert_eq!(
        h.snap.active_phone_sheet,
        Some(layer_ui::PhoneSheetKind::CommandSearch),
        "Command Search sheet should open before querying {query}",
    );

    h.apply([UiAction::CommandSearch { action: CommandSearchAction::Query { text: query.into() } }]);
    let _ = h.frame();

    let target_id = h.snap.command_search.as_ref().as_ref()
        .and_then(|view| {
            let needle = format!("\"effect\":\"{expected_effect}\"");
            view.results.iter()
                .find(|r| r.id.contains("\"insert\"") && r.id.contains(&needle))
                .map(|r| r.id.clone())
        })
        .unwrap_or_else(|| panic!("expected Command Search result for {query} ({expected_effect})"));

    let row_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        h.host.latest_layout().parts.with_overlay(*hit, |p| match p {
            OverlayPart::CommandSearchResult(id) if id == &target_id => Some(*r),
            _ => None,
        }).flatten()
    }).unwrap_or_else(|| panic!("expected rendered Command Search row for {query} ({target_id})"));

    let acts = h.tap(PhoneHarness::center(row_rect));
    assert!(
        acts.iter().any(|a| matches!(a, UiAction::CommandSearch { action: CommandSearchAction::Execute { id, .. } } if id == &target_id)),
        "tapping Command Search row for {query} must emit Execute({target_id}): {acts:?}",
    );
    h.apply(acts);
    h.now += 1_000 * MS;
    let _ = h.frame();
}

#[test]
fn phone_command_search_curves_opens_properties_sheet_and_handles_gestures() {
    use crate::panels::PanelPart;
    use layer_ui::{DrawerAnchor, PhoneDrawerAnchor, PhoneSheetKind, PropertyKind};

    for (name, platform, vp) in [
        ("android-390x844", Platform::Android, [390.0_f32, 844.0]),
        ("android-412x915", Platform::Android, [412.0, 915.0]),
        ("android-844x390", Platform::Android, [844.0, 390.0]),
        ("ios-390x844", Platform::Ios, [390.0, 844.0]),
    ] {
        let landscape = vp[0] > vp[1];
        for dark in [false, true] {
            let mut h = PhoneHarness::new(platform, vp, 1.0, WorkspacePreset::Photographer);
            h.dark = dark;
            h.host.set_reduced_motion(false);
            let _ = h.frame();

            run_phone_command_search(&mut h, "Curves", "curves");

            assert!(h.snap.command_search.is_none(), "{name} dark={dark}: Command Search must close");
            assert_eq!(
                h.snap.active_phone_sheet,
                Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)),
                "{name} dark={dark}: Curves from Command Search must open the phone slide-up sheet",
            );
            let drawer = h.snap.customization.drawer.as_ref()
                .unwrap_or_else(|| panic!("{name} dark={dark}: Curves must open Properties content drawer"));
            assert_eq!(drawer.anchor, DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Sheet });
            assert_eq!(drawer.columns, vec![vec![Panel::Properties]]);
            assert_eq!(h.snap.document.layer_properties.title.as_str(), "Curves");
            assert!(
                h.snap.document.layer_properties.controls.iter().any(|c| matches!(c.kind, PropertyKind::Curve)),
                "{name} dark={dark}: Curves properties must expose Curve control",
            );

            let open_sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
            let visible_sheet = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: crate::hit::DrawerId::Phone, .. }))
                .unwrap_or_else(|| panic!("{name} dark={dark}: expected Phone DrawerBody rect"));
            if landscape {
                assert!(
                    (visible_sheet.width - open_sheet.width).abs() <= 1.5,
                    "{name} dark={dark}: Curves from Command Search should open at open stop width {} not {}",
                    open_sheet.width,
                    visible_sheet.width,
                );
            } else {
                let (_, natural) = super::phone_drawer_natural_extent(&h.layout(), &h.snap, false)
                    .expect("portrait Curves natural extent");
                let expected = natural.min(open_sheet.height);
                assert!(
                    (visible_sheet.height - expected).abs() <= 1.5,
                    "{name} dark={dark}: Curves from Command Search should open at content-sized stop height {expected} not {}",
                    visible_sheet.height,
                );
            }

            let curve_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
                    (panel == Panel::Properties && matches!(p, PanelPart::CurvePlot { .. })).then_some(*r)
                }).flatten()
            }).unwrap_or_else(|| panic!("{name} dark={dark}: expected mounted CurvePlot inside phone Properties sheet"));
            assert!(
                curve_rect.width >= 120.0 && curve_rect.height >= 120.0
                    && curve_rect.x >= visible_sheet.x - 1.0 && curve_rect.max_x() <= visible_sheet.max_x() + 1.0
                    && curve_rect.y >= visible_sheet.y - 1.0 && curve_rect.max_y() <= visible_sheet.max_y() + 1.0,
                "{name} dark={dark}: CurvePlot {curve_rect:?} must fit visibly inside sheet {visible_sheet:?}",
            );

            let c0 = PhoneHarness::center(curve_rect);
            let c1 = [c0[0] + 18.0, c0[1] - 26.0];
            let mut drag_out: Vec<UiAction> = h.touch(11, PointerPhase::Down, c0, 2).into_ui_actions().collect();
            drag_out.extend(h.touch(11, PointerPhase::Move, c1, 16).into_ui_actions());
            drag_out.extend(h.touch(11, PointerPhase::Up, c1, 16).into_ui_actions());
            assert!(
                drag_out.iter().any(|a| matches!(a, UiAction::CurveEditor { .. })
                    || matches!(a, UiAction::Control { input: layer_ui::ControlInput::Down { action, .. } } if matches!(action.as_ref(), UiAction::CurveEditor { .. }))),
                "{name} dark={dark}: touching CurvePlot must emit CurveEditor actions: {drag_out:?}",
            );
            assert!(
                !drag_out.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })),
                "{name} dark={dark}: dragging CurvePlot must NOT dismiss phone sheet: {drag_out:?}",
            );
            h.apply(drag_out);
            let _ = h.frame();
            assert_eq!(h.snap.active_phone_sheet, Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)));

            let grip_start = if landscape {
                [visible_sheet.x + 5.0, visible_sheet.y + visible_sheet.height * 0.5]
            } else {
                [visible_sheet.x + visible_sheet.width * 0.5, visible_sheet.y + 5.0]
            };
            let grip_mid = if landscape { [grip_start[0] + 120.0, grip_start[1]] } else { [grip_start[0], grip_start[1] + 120.0] };
            let grip_end = if landscape { [grip_start[0] + 340.0, grip_start[1]] } else { [grip_start[0], grip_start[1] + 340.0] };
            let mut grip_out: Vec<UiAction> = h.touch(12, PointerPhase::Down, grip_start, 2).into_ui_actions().collect();
            grip_out.extend(h.touch(12, PointerPhase::Move, grip_mid, 12).into_ui_actions());
            grip_out.extend(h.touch(12, PointerPhase::Up, grip_end, 12).into_ui_actions());
            assert!(
                grip_out.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })),
                "{name} dark={dark}: grip drag must dismiss Curves sheet: {grip_out:?}",
            );
            h.apply(grip_out);
            h.now += 1_000 * MS;
            let _ = h.frame();
            assert_eq!(h.snap.active_phone_sheet, None, "{name} dark={dark}: grip drag closed Curves sheet");

            run_phone_command_search(&mut h, "Curves", "curves");
            assert_eq!(h.snap.active_phone_sheet, Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)));
            h.now += 16 * MS;
            let back_acts: Vec<UiAction> = h.host.handle_back_gesture(BackGesture::Committed, h.now).into_ui_actions().collect();
            assert!(
                back_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })),
                "{name} dark={dark}: Back must dismiss Curves sheet: {back_acts:?}",
            );
            h.apply(back_acts);
            h.now += 1_000 * MS;
            let _ = h.frame();
            assert_eq!(h.snap.active_phone_sheet, None, "{name} dark={dark}: Back closed Curves sheet");

            run_phone_command_search(&mut h, "Curves", "curves");
            assert_eq!(h.snap.active_phone_sheet, Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)));
            let outside_canvas = if landscape {
                [open_sheet.x * 0.5, vp[1] * 0.5]
            } else {
                [vp[0] * 0.5, (h.layout().grid.y + h.layout().grid.height + open_sheet.y) * 0.5]
            };
            let outside_down = h.touch(13, PointerPhase::Down, outside_canvas, 2);
            assert!(!outside_down.consumed, "{name} dark={dark}: touching canvas outside sheet should fall through to canvas");
            let _ = h.touch(13, PointerPhase::Up, outside_canvas, 20);
            let facts = layer_ui::ChromeFacts {
                content_drawer: Some(layer_ui_kit::rect_to_bounds(visible_sheet)),
                ..Default::default()
            };
            let reply = h.session.input(layer_ui::UiInput::Chrome {
                event: layer_ui::ChromeEvent::Contact { position: outside_canvas },
                facts,
                viewport: vp,
            }).unwrap();
            assert_ne!(reply.change.regions, 0, "{name} dark={dark}: canvas contact outside sheet must dismiss Curves sheet");
            h.publish();
            h.settle();
            h.now += 1_000 * MS;
            let _ = h.frame();
            assert_eq!(h.snap.active_phone_sheet, None, "{name} dark={dark}: outside tap closed Curves sheet");

            run_phone_command_search(&mut h, "Curves", "curves");
            assert_eq!(h.snap.active_phone_sheet, Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)));
            let undo_before = h.snap.document.layers.len();
            h.apply([UiAction::Invoke { command: CommandId::Undo }]);
            let _ = h.frame();
            assert!(h.snap.document.layers.len() < undo_before, "{name} dark={dark}: Undo removes inserted Curves layer");
            h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
            h.now += 1_000 * MS;
            let _ = h.frame();
            assert_eq!(h.snap.active_phone_sheet, None);
        }
    }

    for preset in [WorkspacePreset::Painter, WorkspacePreset::Illustrator] {
        let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, preset);
        run_phone_command_search(&mut h, "Curves", "curves");
        assert_eq!(
            h.snap.active_phone_sheet,
            Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)),
            "{preset:?}: Curves from Command Search opens phone Properties sheet",
        );
        assert_eq!(h.snap.document.layer_properties.title.as_str(), "Curves");
    }

    let mut kb_h = PhoneHarness::new(Platform::Android, [412.0, 915.0], 1.0, WorkspacePreset::Photographer);
    kb_h.host.set_reduced_motion(false);
    kb_h.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
    kb_h.set_insets(ctk::WindowInsets {
        keyboard: ctk::EdgeInsets { bottom: 280.0, ..Default::default() },
        ..Default::default()
    });
    kb_h.host.set_focused_a11y_node_keyboard(Some(crate::a11y::COMMAND_SEARCH_NODE_ID));
    kb_h.apply([UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Query { text: "Curves".into() } }]);
    let _ = kb_h.frame();
    let curves_id = kb_h.snap.command_search.as_ref().as_ref()
        .and_then(|v| v.results.iter().find(|r| r.id.contains("\"insert\"") && r.id.contains("\"effect\":\"curves\"")).map(|r| r.id.clone()))
        .expect("keyboard Command Search Curves result");
    kb_h.apply([UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Execute { id: curves_id, value: None } }]);
    kb_h.set_insets(ctk::WindowInsets::default());
    kb_h.now += 1_000 * MS;
    let _ = kb_h.frame();
    assert_eq!(kb_h.snap.active_phone_sheet, Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)));
    let kb_open = layer_ui_kit::bounds_to_rect(kb_h.layout().sheet_layout(false).open);
    let kb_body = kb_h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: crate::hit::DrawerId::Phone, .. }))
        .expect("Curves body after keyboard Command Search");
    let (_, kb_natural) = super::phone_drawer_natural_extent(&kb_h.layout(), &kb_h.snap, false)
        .expect("keyboard-open Curves natural extent");
    let kb_expected = kb_natural.min(kb_open.height);
    assert!(
        (kb_body.height - kb_expected).abs() <= 1.5,
        "Curves launched from keyboard-open Command Search must settle at content-sized stop {kb_expected} not {}",
        kb_body.height,
    );

    let mut tablet = test_session_with_preset(Platform::Android, [1024, 768], WorkspacePreset::Photographer);
    let _ = apply_host_measurements(&mut tablet, [1024.0, 768.0], 1.0, 1);
    assert!(tablet.phone_layout().is_none());
    tablet.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
    tablet.dispatch(UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Query { text: "Curves".into() } }).unwrap();
    let id = tablet.state().command_search.as_ref()
        .and_then(|view| view.results.iter().find(|r| r.id.contains("\"insert\"") && r.id.contains("\"effect\":\"curves\"")).map(|r| r.id.clone()))
        .expect("tablet Command Search Curves result");
    tablet.dispatch(UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Execute { id, value: None } }).unwrap();
    assert_eq!(tablet.state().workspace.layout.active_panel(Panel::Properties), Some(Panel::Properties));
    assert_eq!(tablet.state().workspace.layout.active_panel(Panel::Histogram), Some(Panel::Histogram));
    assert!(tablet.state().customization.drawer.is_none());
    assert_eq!(tablet.state().layer_properties.title.as_str(), "Curves");
}

#[test]
fn phone_command_search_and_menu_neighbour_adjustments_open_properties_sheet() {
    use crate::panels::PanelPart;
    use layer_ui::{DrawerAnchor, EffectAction, PhoneDrawerAnchor, PhoneSheetKind};

    let cases = [
        ("Curves", "curves"),
        ("Levels", "levels"),
        ("Hue / Saturation", "hue_saturation"),
        ("Color Balance", "color_balance"),
        ("Selective Color", "selective_color"),
        ("Gaussian Blur", "gaussian_blur"),
        ("Solid Color", "solid_color"),
        ("Paper", "paper"),
    ];

    for (name, vp) in [("portrait-412x915", [412.0_f32, 915.0]), ("landscape-844x390", [844.0, 390.0])] {
        let mut h = PhoneHarness::new(Platform::Android, vp, 1.0, WorkspacePreset::Photographer);
        let _ = h.frame();
        let base_layer = h.snap.document.layers[0].id;

        for (query, effect) in cases {
            run_phone_command_search(&mut h, query, effect);
            assert_eq!(
                h.snap.active_phone_sheet,
                Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)),
                "{name}/{effect}: Command Search must open phone Properties sheet",
            );
            let drawer = h.snap.customization.drawer.as_ref().expect("Properties drawer");
            assert_eq!(drawer.anchor, DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Sheet });
            assert_eq!(drawer.columns, vec![vec![Panel::Properties]]);
            assert!(
                !h.snap.document.layer_properties.controls.is_empty(),
                "{name}/{effect}: Properties sheet must expose adjustment controls",
            );

            let has_panel_control = h.host.latest_layout().hits.iter().any(|(_, hit)| {
                h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
                    panel == Panel::Properties
                        && matches!(p, PanelPart::CurvePlot { .. } | PanelPart::Slider { .. } | PanelPart::Action { .. })
                }).unwrap_or(false)
            });
            assert!(has_panel_control, "{name}/{effect}: expected mounted interactive controls in Properties sheet");

            let first_slider = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
                    (panel == Panel::Properties && matches!(p, PanelPart::Slider { .. })).then_some(*r)
                }).flatten()
            });
            if let Some(slider_rect) = first_slider {
                let s0 = [slider_rect.x + slider_rect.width * 0.35, slider_rect.y + slider_rect.height * 0.5];
                let s1 = [slider_rect.x + slider_rect.width * 0.72, s0[1]];
                let mut slide_out: Vec<UiAction> = h.touch(21, PointerPhase::Down, s0, 2).into_ui_actions().collect();
                slide_out.extend(h.touch(21, PointerPhase::Move, s1, 16).into_ui_actions());
                slide_out.extend(h.touch(21, PointerPhase::Up, s1, 16).into_ui_actions());
                assert!(
                    !slide_out.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })),
                    "{name}/{effect}: dragging slider inside Properties sheet must NOT dismiss sheet: {slide_out:?}",
                );
                assert!(
                    slide_out.iter().any(|a| matches!(a, UiAction::Effect { .. } | UiAction::Control { .. })),
                    "{name}/{effect}: dragging slider inside Properties sheet must emit Effect/Control actions: {slide_out:?}",
                );
                h.apply(slide_out);
                let _ = h.frame();
                assert_eq!(h.snap.active_phone_sheet, Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)));
            }

            h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
            h.now += 1_000 * MS;
            let _ = h.frame();
            assert_eq!(h.snap.active_phone_sheet, None);
        }

        run_phone_command_search(&mut h, "Paper", "paper");
        assert_eq!(
            h.snap.active_phone_sheet,
            Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)),
            "{name}/paper-reselect: selecting existing Paper from Command Search must still open Properties sheet",
        );
        h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
        let _ = h.frame();

        h.apply([UiAction::Phone { action: PhoneAction::MenuOpen { page: layer_ui::MenuPageId::Application(layer_ui::ApplicationMenu::Filter), menu: None } }]);
        let _ = h.frame();
        assert_eq!(h.snap.active_phone_sheet, Some(PhoneSheetKind::Menu));
        let route = h.snap.layout.phone.menu_navigation.current();
        h.apply([UiAction::Phone {
            action: PhoneAction::MenuActivate {
                route,
                action: Box::new(UiAction::Effect { action: EffectAction::Insert { effect: "curves".into() } }),
            },
        }]);
        let _ = h.frame();
        assert_eq!(
            h.snap.active_phone_sheet,
            Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)),
            "{name}/phone-menu-curves: Phone Menu Filter > Curves must open Properties sheet",
        );
        assert!(!h.session.state().phone.menu);
        assert_eq!(h.snap.document.layer_properties.title.as_str(), "Curves");
        h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
        let _ = h.frame();

        h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]);
        let _ = h.frame();
        let owner = base_layer;
        let epoch = h.snap.document.document_file.epoch;
        h.apply([UiAction::Effect { action: EffectAction::InsertAttached { effect: "levels".into(), owner, epoch } }]);
        let _ = h.frame();
        assert_eq!(
            h.snap.customization.drawer.as_ref().and_then(|d| d.layer_properties),
            Some(true),
            "{name}/layers-add-filter: InsertAttached inside Layers sheet flips to layer properties",
        );
        assert_eq!(h.snap.document.layer_properties.title.as_str(), "Levels");
        h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
        let _ = h.frame();

        h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: layer_ui::DrawerPicker::Filters } }]);
        let _ = h.frame();
        h.apply([UiAction::Effect { action: EffectAction::TryFilter { effect: "curves".into() } }]);
        let _ = h.frame();
        let discard = crate::phone::filter_try_bar(&h.snap)
            .and_then(|b| b.completion.iter().find_map(|c| match &c.option {
                layer_ui::ToolOption::Choice { items, .. } => items.iter()
                    .find(|i| matches!(i.action, UiAction::Effect { action: EffectAction::DiscardTrial { .. } }))
                    .map(|i| i.action.clone()),
                _ => None,
            }))
            .expect("Adjustments drawer TryFilter must expose DiscardTrial completion");
        h.apply([discard]);
        h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
        let _ = h.frame();
    }
}

fn sample_tonal_histogram() -> std::sync::Arc<layer_core::color::histogram::Histogram> {
    let mut data = layer_core::color::histogram::Histogram::new(layer_core::color::DocumentColor::default());
    data.pixels = 10_000;
    data.channels[0].bins[4] = 9_000;
    data.channels[0].bins[128] = 90;
    data.channels[1].bins[4] = 8_500;
    data.channels[1].bins[160] = 120;
    data.channels[2].bins[4] = 8_000;
    data.channels[2].bins[96] = 60;
    data.channels[3].bins[4] = 9_000;
    data.channels[3].bins[128] = 100;
    std::sync::Arc::new(data)
}

#[test]
fn phone_curves_and_levels_render_tonal_histogram_and_follow_log_counts() {
    use crate::panels::PanelPart;
    use layer_ui::HistogramAction;

    for (name, vp, scale) in [
        ("390x844@2x", [390.0_f32, 844.0], 2.0_f32),
        ("1280x2856@3x", [1280.0 / 3.0, 2856.0 / 3.0], 3.0),
    ] {
        for dark in [false, true] {
            let mut h = PhoneHarness::new(Platform::Android, vp, scale, WorkspacePreset::Photographer);
            h.dark = dark;
            let _ = h.frame();

            run_phone_command_search(&mut h, "Curves", "curves");

            let mut snap_lin = h.snap.clone();
            Arc::make_mut(&mut Arc::make_mut(&mut snap_lin).histograms).tonal_histogram.data = Some(sample_tonal_histogram());
            Arc::make_mut(&mut snap_lin).revision += 1;
            h.snap = snap_lin.clone();
            h.host.update_snapshot(snap_lin, h.now);
            let built_lin = h.frame();

            let curve_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
                    (panel == Panel::Properties && matches!(p, PanelPart::CurvePlot { .. })).then_some(*r)
                }).flatten()
            }).unwrap_or_else(|| panic!("{name} dark={dark}: missing CurvePlot"));

            let step_areas_in = |built: &crate::BuiltScene, container: ctk_scene::Rect| -> Vec<(usize, ctk_scene::Rect, Vec<f32>)> {
                built.scene.display_list.commands.iter().enumerate().filter_map(|(idx, cmd)| match cmd {
                    DrawCmd::StepArea { rect, heights, .. }
                        if rect.x >= container.x - 1.0 && rect.max_x() <= container.max_x() + 1.0
                            && rect.y >= container.y - 1.0 && rect.max_y() <= container.max_y() + 1.0 =>
                    {
                        Some((idx, *rect, heights.to_vec()))
                    }
                    _ => None,
                }).collect()
            };

            let lin_areas = step_areas_in(&built_lin, curve_rect);
            assert!(
                lin_areas.len() == 3,
                "{name} dark={dark}: Curves must paint 3 RGB tonal histogram channels behind curve plot, got {}",
                lin_areas.len(),
            );
            let first_polyline = built_lin.scene.display_list.commands.iter().enumerate().find_map(|(idx, cmd)| {
                matches!(cmd, DrawCmd::Polyline { vertices, .. } if vertices.iter().any(|v| {
                    v.pos[0] >= curve_rect.x && v.pos[0] <= curve_rect.max_x()
                        && v.pos[1] >= curve_rect.y && v.pos[1] <= curve_rect.max_y()
                })).then_some(idx)
            }).expect("curve polyline");
            assert!(
                lin_areas.iter().all(|(idx, _, _)| *idx < first_polyline),
                "{name} dark={dark}: tonal histogram must paint behind the curve line",
            );

            assert!(
                !built_lin.scene.display_list.commands.iter().any(|cmd| match cmd {
                    DrawCmd::TextRun(run) => run.text.as_ref() == "Log counts",
                    _ => false,
                }),
                "{name} dark={dark}: Curves sheet must not add a Log counts toggle",
            );

            h.apply([UiAction::Histogram { action: HistogramAction::Logarithmic { enabled: true } }]);
            assert!(
                h.session.state().tonal_histogram.logarithmic,
                "{name} dark={dark}: HistogramAction::Logarithmic must update tonal_histogram.logarithmic",
            );
            let mut snap_log = h.snap.clone();
            Arc::make_mut(&mut Arc::make_mut(&mut snap_log).histograms).tonal_histogram.data = Some(sample_tonal_histogram());
            Arc::make_mut(&mut snap_log).revision += 1;
            h.snap = snap_log.clone();
            h.host.update_snapshot(snap_log, h.now);
            let built_log = h.frame();
            let log_areas = step_areas_in(&built_log, curve_rect);
            assert_eq!(log_areas.len(), 3);
            assert!(
                log_areas[0].2[128] > lin_areas[0].2[128] * 10.0,
                "{name} dark={dark}: Log counts must boost midtone histogram bins ({} vs {})",
                log_areas[0].2[128],
                lin_areas[0].2[128],
            );

            h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
            let _ = h.frame();

            run_phone_command_search(&mut h, "Levels", "levels");
            let mut snap_lvl = h.snap.clone();
            Arc::make_mut(&mut Arc::make_mut(&mut snap_lvl).histograms).tonal_histogram.data = Some(sample_tonal_histogram());
            Arc::make_mut(&mut snap_lvl).revision += 1;
            h.snap = snap_lvl.clone();
            h.host.update_snapshot(snap_lvl, h.now);
            let built_lvl = h.frame();
            let sheet_body = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: crate::hit::DrawerId::Phone, .. }))
                .expect("Levels sheet body");
            let lvl_areas = step_areas_in(&built_lvl, sheet_body);
            assert!(
                !lvl_areas.is_empty(),
                "{name} dark={dark}: Levels Properties sheet must paint tonal histogram",
            );
        }
    }
}

#[test]
fn phone_curves_sheet_ignores_stale_search_keyboard_and_sizes_to_content() {
    use layer_ui::{CommandSearchAction, PhoneDrawerAnchor, PhoneSheetKind};

    for (name, vp, scale, kb_h) in [
        ("1280x2856@3x", [1280.0 / 3.0, 2856.0 / 3.0], 3.0_f32, 240.0_f32),
        ("390x844@2x", [390.0_f32, 844.0], 2.0_f32, 180.0_f32),
    ] {
        for dark in [false, true] {
            let mut h = PhoneHarness::new(Platform::Android, vp, scale, WorkspacePreset::Photographer);
            h.dark = dark;
            h.host.set_reduced_motion(false);
            let _ = h.frame();

            h.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
            h.set_insets(ctk::WindowInsets {
                keyboard: ctk::EdgeInsets { bottom: kb_h, ..Default::default() },
                ..Default::default()
            });
            let _ = h.frame();
            let search_input = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                h.host.latest_layout().parts.with_overlay(*hit, |p| {
                    matches!(p, crate::overlays::OverlayPart::CommandSearchInput).then_some(*r)
                }).flatten()
            }).expect("CommandSearch input rect");
            let _ = h.tap(PhoneHarness::center(search_input));
            let _ = h.frame();
            assert!(h.host.text_input_active(), "{name} dark={dark}: CommandSearch input must have active text focus");

            let ime_out = h.host.ime_event(&ctk::ImeEvent { commit: Some("Curves".into()), ..Default::default() }, h.now);
            h.apply(ime_out.into_ui_actions());
            let _ = h.frame();
            assert!(h.host.text_input_active(), "{name} dark={dark}: CommandSearch input must still have text focus before tapping result");
            let curves_row = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                h.host.latest_layout().parts.with_overlay(*hit, |p| match p {
                    crate::overlays::OverlayPart::CommandSearchResult(id)
                        if id.contains("\"insert\"") && id.contains("\"effect\":\"curves\"") => Some(*r),
                    _ => None,
                }).flatten()
            }).expect("Curves result row");
            let commit_acts = h.tap(PhoneHarness::center(curves_row));
            assert!(
                commit_acts.iter().any(|a| matches!(a, UiAction::CommandSearch { action: CommandSearchAction::Execute { .. } })),
                "{name} dark={dark}: tapping Curves row must execute: {commit_acts:?}",
            );
            h.apply(commit_acts);
            let _ = h.frame();

            h.set_insets(ctk::WindowInsets::default());
            h.now += 1_000 * MS;
            let built = h.frame();

            assert_eq!(h.snap.active_phone_sheet, Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)));
            let open_limit = h.layout().sheet_layout(false).open.height;
            let expanded_limit = h.layout().sheet_layout(false).expanded.height;
            let body = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: crate::hit::DrawerId::Phone, .. }))
                .expect("Curves sheet DrawerBody");
            let rgb_caption_bottom = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                DrawCmd::TextRun(run) if run.text.as_ref() == "RGB" && run.rect.y >= body.y => Some(run.rect.max_y()),
                _ => None,
            }).fold(body.y, f32::max);
            let trailing_glass = body.max_y() - rgb_caption_bottom;
            assert!(
                body.height <= open_limit + 1.0,
                "{name} dark={dark}: Curves sheet must not jump to expanded stop (body_h={:.1}, open={:.1}, expanded={:.1}, trailing_glass={:.1})",
                body.height,
                open_limit,
                expanded_limit,
                trailing_glass,
            );
            assert!(
                trailing_glass <= 24.0,
                "{name} dark={dark}: Curves sheet must size snugly to content with no empty glass below graph (body_h={:.1}, open={:.1}, trailing_glass={:.1})",
                body.height,
                open_limit,
                trailing_glass,
            );
        }
    }
}

#[test]
fn phone_and_tablet_curves_header_buttons_measure_full_labels_without_truncation() {
    let assert_full_labels = |label_ctx: &str, built: &crate::BuiltScene, container: ctk_scene::Rect| {
        for expected in ["RGB", "Sample point", "Target adjustment"] {
            let run = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                DrawCmd::TextRun(run)
                    if run.text.as_ref() == expected
                        && run.rect.x >= container.x - 1.0
                        && run.rect.max_x() <= container.max_x() + 1.0
                        && run.rect.y >= container.y - 1.0
                        && run.rect.max_y() <= container.max_y() + 1.0 =>
                {
                    Some(run)
                }
                _ => None,
            }).unwrap_or_else(|| panic!("{label_ctx}: missing header label {expected:?} inside {container:?}"));

            let natural = ctk::with_shared_measurer(|m| {
                m.measure(ctk_scene::TextMeasureRequest::new(expected, run.style()).with_max_lines(Some(1))).width
            });
            assert!(
                run.rect.width + 0.5 >= natural,
                "{label_ctx}: label {expected:?} truncated (rect.width={:.1} < natural={:.1})",
                run.rect.width,
                natural,
            );
        }
    };

    for (name, vp, scale) in [
        ("phone-390x844@2x", [390.0_f32, 844.0], 2.0_f32),
        ("phone-1280x2856@3x", [1280.0 / 3.0, 2856.0 / 3.0], 3.0),
    ] {
        let mut h = PhoneHarness::new(Platform::Android, vp, scale, WorkspacePreset::Photographer);
        let _ = h.frame();
        run_phone_command_search(&mut h, "Curves", "curves");
        let built = h.frame();
        let body = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: crate::hit::DrawerId::Phone, .. }))
            .expect("phone Curves body");
        assert_full_labels(name, &built, body);
    }

    let mut session = test_session_with_preset(Platform::Android, [1024, 768], WorkspacePreset::Photographer);
    let snap = apply_host_measurements(&mut session, [1024.0, 768.0], 1.0, 1);
    let mut host = WorkspaceHost::with_platform(Platform::Android);
    host.set_reduced_motion(true);
    host.update_snapshot(snap, 0);
    let _ = host.build_scene([1024.0, 768.0], 1.0, Some(true), 1);
    session.dispatch(UiAction::Effect { action: layer_ui::EffectAction::Insert { effect: "curves".into() } }).unwrap();
    let snap2 = snap_from(&mut session, None, 2);
    host.update_snapshot(snap2, 2);
    let built_tablet = host.build_scene([1024.0, 768.0], 1.0, Some(true), 3);
    assert_full_labels("tablet-1024x768", &built_tablet, ctk_scene::Rect::new(0.0, 0.0, 1024.0, 768.0));
}

#[test]
fn phone_histogram_sheet_sizes_to_content_with_no_empty_glass() {
    use layer_ui::{PhoneDrawerAnchor, PhoneSheetKind};

    for (name, vp, scale) in [
        ("390x844@2x", [390.0_f32, 844.0], 2.0_f32),
        ("1280x2856@3x", [1280.0 / 3.0, 2856.0 / 3.0], 3.0),
    ] {
        for dark in [false, true] {
            let mut h = PhoneHarness::new(Platform::Android, vp, scale, WorkspacePreset::Photographer);
            h.dark = dark;
            let _ = h.frame();
            let normal_open = h.layout().sheet_layout(false).open.height;

            h.apply([UiAction::Invoke { command: CommandId::Histogram }]);
            let _ = h.frame();
            assert_eq!(h.snap.active_phone_sheet, Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet)));

            let body = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: crate::hit::DrawerId::Phone, .. }))
                .unwrap_or_else(|| panic!("{name} dark={dark}: missing Histogram sheet body"));
            let lowest_control_y = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
                h.host.latest_layout().parts.with_panel(*hit, |panel, part| {
                    panel == Panel::Histogram && matches!(part, crate::panels::PanelPart::Action { .. })
                })
                    .filter(|&ok| ok)
                    .map(|_| r.max_y())
            }).fold(0.0_f32, f32::max);
            assert!(lowest_control_y > body.y, "{name} dark={dark}: Histogram controls must be mounted inside {body:?}");
            let trailing_glass = body.max_y() - lowest_control_y;
            assert!(
                body.height < normal_open - 40.0 && trailing_glass <= 24.0,
                "{name} dark={dark}: Histogram command sheet must fit content without empty glass (body_h={:.1}, normal_open={:.1}, trailing_glass={:.1})",
                body.height,
                normal_open,
                trailing_glass,
            );

            h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
            let _ = h.frame();

            h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Histogram } }]);
            let _ = h.frame();
            let menu_body = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: crate::hit::DrawerId::Phone, .. }))
                .expect("menu Histogram sheet body");
            assert!(
                (menu_body.height - body.height).abs() <= 1.0,
                "{name} dark={dark}: menu Panels Histogram height {:.1} must match command height {:.1}",
                menu_body.height,
                body.height,
            );

            h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
            let _ = h.frame();

            h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }]);
            let picker_id = h.snap.tool_picker.as_ref().expect("phone Insert Tools picker").id;
            h.apply([
                UiAction::Customize {
                    action: CustomizationAction::PickerSelect {
                        id: picker_id,
                        control: ToolbarControl::Panel { panel: Panel::Histogram },
                        selected: true,
                    },
                },
                UiAction::Customize { action: CustomizationAction::ConfirmTools { id: picker_id } },
            ]);
            let _ = h.frame();
            let tile_id = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
                .find(|t| t.kind == PhoneTileKind::Control(ToolbarControl::Panel { panel: Panel::Histogram }))
                .map(|t| t.id)
                .expect("Histogram grid tile");
            h.apply([UiAction::Phone { action: PhoneAction::Tool { tile: tile_id } }]);
            let _ = h.frame();
            assert_eq!(h.snap.active_phone_sheet, Some(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Tool(tile_id))));
            let tile_body = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: crate::hit::DrawerId::Phone, .. }))
                .expect("grid tile Histogram sheet body");
            assert!(
                (tile_body.height - body.height).abs() <= 1.0,
                "{name} dark={dark}: grid tile Histogram height {:.1} must match command height {:.1}",
                tile_body.height,
                body.height,
            );
        }
    }
}

#[test]
fn phone_sheet_drawer_table_sizes_every_panel_by_shared_content_measure() {
    use layer_ui::{DrawerPicker, PanelKind, PhoneDrawerAnchor, PhoneSheetKind};

    let content_panels: Vec<Panel> = Panel::ALL.into_iter().filter(|p| p.kind() == PanelKind::Content).collect();
    assert_eq!(content_panels.len(), 17);

    let min_content = (2.0 * PhoneLayout::drawer_scale().corner_radius()).round();

    for (vp_name, vp, scale) in [
        ("390x844@2x", [390.0_f32, 844.0], 2.0_f32),
        ("1280x2856@3x", [1280.0 / 3.0, 2856.0 / 3.0], 3.0),
    ] {
        let mut h = PhoneHarness::new(Platform::Android, vp, scale, WorkspacePreset::Photographer);
        let _ = h.frame();
        let check_current_drawer = |h: &mut PhoneHarness, label: &str| {
            let _ = h.frame();
            let drawer = h.snap.customization.drawer.as_ref()
                .unwrap_or_else(|| panic!("{vp_name} {label}: expected phone drawer open"));
            let body = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: crate::hit::DrawerId::Phone, .. }))
                .unwrap_or_else(|| panic!("{vp_name} {label}: missing DrawerBody"));
            let base = h.layout().sheet_layout(false);
            let normal_open = base.open.height;
            let base_stops = base.stops.clone();
            let [pad_l, pad_t, pad_r, pad_b] = base.content_padding.map(|v| v.max(0.0));
            let list_scaled = drawer.uses_phone_list_scale();
            let metrics = if list_scaled {
                layer_ui_kit::CAPY_METRICS.for_drawer(PhoneLayout::drawer_scale())
            } else {
                layer_ui_kit::CAPY_METRICS.for_phone_sheet()
            };
            let outer_inset = if list_scaled {
                0.0
            } else {
                (metrics.drawer.padding - metrics.spacing.panel_inset).max(0.0)
            };
            let expected_natural = if let Some(picker) = drawer.picker {
                if picker.is_single_column() {
                    h.snap.brush_settings.as_deref()
                        .and_then(|v| v.drawer_picker.as_deref())
                        .filter(|v| v.picker == picker)
                        .map(|v| (layer_ui_kit::components::brush_library::picker_drawer_height(&v.rows, &metrics) + pad_t + pad_b).ceil())
                } else {
                    None
                }
            } else {
                let col_w = (base.open.width - pad_l - pad_r - 2.0 * outer_inset).max(1.0);
                let inner_w = (col_w - 2.0 * metrics.spacing.panel_inset).max(layer_ui_kit::metrics::panel::DEFAULT_MEASURE_INNER_MIN);
                let panels: Vec<Panel> = drawer.columns.iter().flatten().copied().collect();
                let mut sum = 0.0_f32;
                for &p in &panels {
                    let page = drawer.page_panel(p);
                    sum += if page == Panel::Color {
                        let inset = 2.0 * metrics.spacing.panel_inset;
                        layer_ui::ColorPanelLayout::height_for_width((col_w - inset).max(0.0), false).natural + inset
                    } else if page == Panel::Palettes {
                        let grid = layer_ui_kit::components::charts::PalettePanelRects::grid(col_w, &metrics);
                        let cells = (h.snap.brush.color_library.active_palette().swatches.len() + 1).max(1);
                        let rows = grid.rows_for_cells(cells).max(layer_ui::PaletteGridLayout::VIEWPORT_MIN_ROWS);
                        let (bh, _) = layer_ui_kit::components::charts::PalettePanelRects::measured_height_for_rows(grid, rows, &metrics);
                        bh
                    } else {
                        crate::panels::measure_panel(&h.snap, page, inner_w, &metrics).0
                    };
                }
                sum += metrics.spacing.sm * panels.len().saturating_sub(1) as f32;
                if let Some(props_open) = drawer.layer_properties {
                    sum += layer_ui_kit::components::layer_row::BubbleCardLayout::disclosure_footer_height(
                        col_w,
                        true,
                        props_open,
                        &h.snap.document.layer_properties.disclosure,
                        &metrics,
                    );
                }
                Some((sum + 2.0 * outer_inset + pad_t + pad_b).ceil())
            };

            let phone = h.layout();
            let policy = phone.sheet_policy(
                PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet),
                expected_natural,
                false,
            );
            match expected_natural {
                Some(nat) if nat <= normal_open => {
                    let target = nat.clamp(min_content.min(base.expanded_extent()), normal_open);
                    assert!(
                        (body.height - target).abs() <= 2.0,
                        "{vp_name} {label}: short panel (natural={nat:.1} <= open={normal_open:.1}) should size to {target:.1}, got {:.1}",
                        body.height,
                    );
                    assert_eq!(policy.stops.len(), 2, "{vp_name} {label}: short panel should merge to 2 stops");
                }
                _ => {
                    assert!(
                        (body.height - normal_open).abs() <= 2.0,
                        "{vp_name} {label}: tall panel (natural={expected_natural:?} > open={normal_open:.1}) should keep normal open stop {normal_open:.1}, got {:.1}",
                        body.height,
                    );
                    assert_eq!(policy.stops, base_stops, "{vp_name} {label}: tall panel should keep base stops");
                }
            }
        };

        for &panel in &content_panels {
            h.apply([UiAction::Phone { action: PhoneAction::Panel { panel } }]);
            check_current_drawer(&mut h, &format!("Panel::{panel:?}"));
        }

        h.apply([UiAction::Invoke { command: CommandId::SoftProof }]);
        assert_eq!(h.snap.proof_mode, layer_ui::ProofMode::Print);
        check_current_drawer(&mut h, "Panel::Proof(Print)");

        h.apply([UiAction::Effect { action: layer_ui::EffectAction::Insert { effect: "curves".into() } }]);
        check_current_drawer(&mut h, "Properties(Curves)");

        h.apply([UiAction::Effect { action: layer_ui::EffectAction::Insert { effect: "levels".into() } }]);
        check_current_drawer(&mut h, "Properties(Levels)");

        for _ in 0..10 {
            h.session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        }
        h.publish();
        h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]);
        check_current_drawer(&mut h, "Layers(12+ rows)");

        let mut sketch = PhoneHarness::new(Platform::Android, vp, scale, WorkspacePreset::Painter);
        let _ = sketch.frame();
        for picker in [
            DrawerPicker::Select,
            DrawerPicker::Filters,
            DrawerPicker::Brush { family: layer_ui::BrushSetFamily::Drawing },
            DrawerPicker::FillAndShape,
        ] {
            sketch.apply([UiAction::Phone { action: PhoneAction::Picker { picker } }]);
            assert_eq!(
                sketch.snap.customization.drawer.as_ref().and_then(|d| d.picker),
                Some(picker),
                "{vp_name} Picker::{picker:?} must open in Sketch",
            );
            check_current_drawer(&mut sketch, &format!("Picker::{picker:?}"));
        }
    }
}

#[test]
fn a_submenu_regrab_during_its_return_starts_from_the_shown_page_and_a_slow_nudge_stays() {
    const MS: u64 = 1_000_000;
    let width = 366.0;
    let spec = layer_ui_kit::components::phone_sheet::phone_menu_swipe_settle_spec(width);
    let route = layer_ui::PhoneMenuRoute { page: None, path: Vec::new() };
    let touch = |phase, x: f32, ms: u64| PointerEvent::from_source(PointerSource::Touch { id: 1 }, phase, [x, 400.0], [390.0, 844.0], ms * MS).with_device_ns(ms * MS);
    let start = |x: f32, ms: u64| ctk::SwipeClaimStart { origin: [x, 400.0], lane: ctk::ContactLane::Touch, device_ns: ms * MS, now_ns: ms * MS };
    let mut swipe = super::PhoneMenuSwipeHost::default();
    let src = PointerSource::Touch { id: 1 };
    swipe.begin(1, src, route.clone(), route.clone(), (1, 1), width, false, 0.0, start(100.0, 0), 0);
    for (x, ms) in [(160.0, 16), (124.0, 32)] { swipe.track.pointer(&spec, &touch(PointerPhase::Move, x, ms), x, false); }
    swipe.track.pointer(&spec, &touch(PointerPhase::Up, 120.0, 48), 120.0, false);
    let shown = swipe.track.sample(144 * MS).clamp(0.0, width);
    swipe.begin(1, src, route.clone(), route, (1, 1), width, false, shown, start(200.0, 144), 144 * MS);
    assert_eq!(swipe.track.sample(144 * MS), shown, "a regrab takes the page where it shows");
    swipe.track.pointer(&spec, &touch(PointerPhase::Move, 210.0, 184), 210.0, false);
    swipe.track.pointer(&spec, &touch(PointerPhase::Up, 210.0, 192), 210.0, false);
    assert_ne!(swipe.track.committed(), Some(true), "a slow 10 pt nudge does not go back");
}

#[test]
fn steer36_phone_edge_sliders_grab_zone_finger_relative_vs_snap_and_exact_pointer_at_two_densities() {
    use ctk::{DisplayDensity, WindowChromeState};
    use layer_ui::{ControlInput, PreferenceAction, PreferenceId, PreferenceValue};

    let densities = [
        ("note10", DisplayDensity::from_android_dpi(401.0, 401.0, 2.625)),
        ("desktop96", DisplayDensity::default()),
    ];
    let themes = [
        ("glass", 2u32, false),
        ("opaque", 0u32, false),
        ("high_contrast", 2u32, true),
    ];

    let setup = |density: DisplayDensity, transparency_choice: u32, high_contrast: bool| {
        let mut h = PhoneHarness::new(Platform::Android, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
        h.host.set_window_chrome(
            WindowChromeState::from_flags(false, false, Default::default(), Default::default())
                .with_display_density(density),
        );
        h.apply([
            UiAction::Preferences {
                action: PreferenceAction::Edit {
                    id: PreferenceId::Transparency,
                    value: PreferenceValue::Choice(transparency_choice),
                },
            },
            UiAction::SystemContrastChanged { high_contrast },
            UiAction::SetToolSetting { id: "size".into(), value: 84.0 },
        ]);
        let numeric = h.snap.controls.resolve_phone_slider(0).expect("size rail").field.numeric.clone();
        let geom = layer_ui_kit::components::header::phone::phone_slider_geometry(&h.layout(), 0);
        let fill = crate::panel_ctx::resolve_slider_fill_and_text(&numeric, h.snap.brush.brush.diameter).0;
        let thumb = geom.thumb_rect_at(fill);
        let track = h.part_rect(PhonePart::SliderTrack(0)).expect("size rail track");
        let press_x = track.x + track.width * 0.5;
        let knob_y = thumb.y + thumb.height * 0.5;
        (h, numeric, geom, press_x, knob_y)
    };

    let knob_y_for = |numeric: &layer_ui::NumericControl, geom: layer_ui_kit::components::brush_slider::BrushSliderGeometry, value: f32| {
        let fill = crate::panel_ctx::resolve_slider_fill_and_text(numeric, value).0;
        let r = geom.thumb_rect_at(fill);
        r.y + r.height * 0.5
    };

    for (d_name, density) in densities {
        let px_4mm = density.mm_to_logical_px(4.0);
        let px_12mm = density.mm_to_logical_px(12.0);
        let px_2mm = density.mm_to_logical_px(2.0);
        assert!(px_4mm < density.mm_to_logical_px(5.0) && px_12mm > density.mm_to_logical_px(5.0));

        for (t_name, tr_choice, hc) in themes {
            let (mut h, numeric, geom, press_x, knob_y) = setup(density, tr_choice, hc);
            let start_val = h.snap.brush.brush.diameter;
            let press_pos = [press_x, knob_y - px_4mm];
            let down: Vec<_> = h.touch(10, PointerPhase::Down, press_pos, 2).into_ui_actions().collect();
            h.apply(down);
            assert!(
                (h.snap.brush.brush.diameter - start_val).abs() < 1e-3,
                "{d_name}/{t_name}: finger press at 4 mm must stay relative without jumping (got {}, start {start_val})",
                h.snap.brush.brush.diameter,
            );
            let drag_delta = 20.0_f32;
            let move_pos = [press_x, press_pos[1] - drag_delta];
            let mv: Vec<_> = h.touch(10, PointerPhase::Move, move_pos, 16).into_ui_actions().collect();
            let up: Vec<_> = h.touch(10, PointerPhase::Up, move_pos, 16).into_ui_actions().collect();
            h.apply(mv.into_iter().chain(up));
            let moved_knob_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
            assert!(
                (moved_knob_y - (knob_y - drag_delta)).abs() <= 2.5,
                "{d_name}/{t_name}: 4 mm finger drag must keep offset (moved_knob_y={moved_knob_y:.2}, expected {:.2}, finger={:.2})",
                knob_y - drag_delta,
                move_pos[1],
            );

            let (mut h, numeric, geom, press_x, knob_y) = setup(density, tr_choice, hc);
            let peek_pt = [press_x, geom.travel_rect.y + 4.0];
            let peek_acts = h.tap(peek_pt);
            h.apply(peek_acts);
            assert!(h.host.next_timer_ns().is_none(), "{d_name}/{t_name}: revealed rail has no peek timer");
            assert!(h.frame().panels.requested_toolbar_stamp, "{d_name}/{t_name}: initial track tap reveals rail");
            let press_pos = [press_x, knob_y - px_12mm];
            let down: Vec<_> = h.touch(11, PointerPhase::Down, press_pos, 2).into_ui_actions().collect();
            let down_cid = down.iter().find_map(|a| match a {
                UiAction::Control { input: ControlInput::Down { id, .. } } => Some(*id),
                _ => None,
            }).expect("ControlInput::Down on 12 mm press");
            let built_during_press = h.frame();
            assert!(built_during_press.panels.requested_toolbar_stamp, "{d_name}/{t_name}: 12 mm finger press opens preview bubble");
            h.apply(down);
            let snapped_knob_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
            assert!(
                (snapped_knob_y - press_pos[1]).abs() <= 2.5,
                "{d_name}/{t_name}: revealed 12 mm finger press must snap knob under finger (snapped_y={snapped_knob_y:.2}, press_y={:.2})",
                press_pos[1],
            );
            let move_pos = [press_x, press_pos[1] + 18.0];
            let mv: Vec<_> = h.touch(11, PointerPhase::Move, move_pos, 16).into_ui_actions().collect();
            let up: Vec<_> = h.touch(11, PointerPhase::Up, move_pos, 16).into_ui_actions().collect();
            assert!(mv.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Move { id, .. } } if *id == down_cid)));
            assert!(up.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Up { id, .. } } if *id == down_cid)));
            h.apply(mv.into_iter().chain(up));
            let followed_knob_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
            assert!(
                (followed_knob_y - move_pos[1]).abs() <= 2.5,
                "{d_name}/{t_name}: after 12 mm snap, finger drag must follow with offset 0 (knob_y={followed_knob_y:.2}, finger_y={:.2})",
                move_pos[1],
            );

            for (src_name, source) in [
                ("mouse", PointerSource::Mouse { button: MouseButton::Primary }),
                ("pen", PointerSource::Pen { tool_id: 7 }),
            ] {
                for (dist_name, dist_px) in [("2mm", px_2mm), ("12mm", px_12mm)] {
                    let (mut h, numeric, geom, press_x, knob_y) = setup(density, tr_choice, hc);
                    let peek_acts = h.tap([press_x, geom.travel_rect.y + 4.0]);
                    h.apply(peek_acts);
                    let press_pos = [press_x, knob_y - dist_px];
                    h.now += 2 * MS;
                    let ev_down = PointerEvent::from_source(source, PointerPhase::Down, press_pos, h.viewport, h.now).with_device_ns(h.now);
                    let down: Vec<_> = h.host.dispatch_pointer(ev_down).into_ui_actions().collect();
                    h.apply(down);
                    let snapped_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
                    assert!(
                        (snapped_y - press_pos[1]).abs() <= 2.5,
                        "{d_name}/{t_name}/{src_name}/{dist_name}: exact source must snap at press (snapped_y={snapped_y:.2}, press_y={:.2})",
                        press_pos[1],
                    );
                    let move_pos = [press_x, press_pos[1] - 18.0];
                    h.now += 16 * MS;
                    let ev_mv = PointerEvent::from_source(source, PointerPhase::Move, move_pos, h.viewport, h.now).with_device_ns(h.now);
                    let mv: Vec<_> = h.host.dispatch_pointer(ev_mv).into_ui_actions().collect();
                    h.now += 16 * MS;
                    let ev_up = PointerEvent::from_source(source, PointerPhase::Up, move_pos, h.viewport, h.now).with_device_ns(h.now);
                    let up: Vec<_> = h.host.dispatch_pointer(ev_up).into_ui_actions().collect();
                    h.apply(mv.into_iter().chain(up));
                    let moved_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
                    assert!(
                        (moved_y - move_pos[1]).abs() <= 2.5,
                        "{d_name}/{t_name}/{src_name}/{dist_name}: exact source must follow with offset 0 (moved_y={moved_y:.2}, target_y={:.2})",
                        move_pos[1],
                    );
                }
            }
        }

        for (label, source_pair, dist_px) in [
            ("touch_revealed_inside_5mm", (PointerSource::Touch { id: 23 }, PointerSource::Touch { id: 24 }), px_2mm),
            ("mouse_on_knob", (PointerSource::Mouse { button: MouseButton::Primary }, PointerSource::Mouse { button: MouseButton::Primary }), 0.0),
            ("pen_on_knob", (PointerSource::Pen { tool_id: 7 }, PointerSource::Pen { tool_id: 7 }), 0.0),
        ] {
            let (mut h, _, geom, press_x, knob_y) = setup(density, 2, false);
            let peek_acts = h.tap([press_x, geom.travel_rect.y + 4.0]);
            h.apply(peek_acts);
            h.now += 600 * MS;
            let default_size = {
                let mut ref_h = PhoneHarness::new(Platform::Android, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
                ref_h.apply([UiAction::ResetToolSetting { id: "size".into() }]);
                ref_h.snap.brush.brush.diameter
            };
            assert!((h.snap.brush.brush.diameter - default_size).abs() > 1.0);
            let pt = [press_x, knob_y - dist_px];
            h.now += 2 * MS;
            let t1_d: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source_pair.0, PointerPhase::Down, pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
            h.now += 16 * MS;
            let t1_u: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source_pair.0, PointerPhase::Up, pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
            h.apply(t1_d.into_iter().chain(t1_u));
            h.now += 80 * MS;
            let t2_d: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source_pair.1, PointerPhase::Down, pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
            h.now += 16 * MS;
            let t2_u: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source_pair.1, PointerPhase::Up, pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
            h.apply(t2_d.into_iter().chain(t2_u));
            assert!(
                (h.snap.brush.brush.diameter - default_size).abs() < 1e-2,
                "{d_name}/{label}: double-tap reset must restore default size {default_size}, got {}",
                h.snap.brush.brush.diameter,
            );
            assert!(
                h.host.next_timer_ns().is_none(),
                "{d_name}/{label}: double-tap reset must dismiss peek timer",
            );
            assert!(
                !h.frame().panels.requested_toolbar_stamp,
                "{d_name}/{label}: double-tap reset must dismiss preview bubble",
            );
        }

        let (mut h, _, geom, press_x, knob_y) = setup(density, 2, false);
        let peek_acts = h.tap([press_x, geom.travel_rect.y + 4.0]);
        h.apply(peek_acts);
        let start_val = h.snap.brush.brush.diameter;
        let pt = [press_x, knob_y - px_12mm];
        let down: Vec<_> = h.touch(31, PointerPhase::Down, pt, 2).into_ui_actions().collect();
        let cancel: Vec<_> = h.touch(31, PointerPhase::Cancel, pt, 8).into_ui_actions().collect();
        assert!(cancel.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Cancel { .. } })));
        assert!(!cancel.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Up { .. } })));
        h.apply(down.into_iter().chain(cancel));
        assert!(
            (h.snap.brush.brush.diameter - start_val).abs() < 1e-3,
            "{d_name}: cancel after 12 mm snap must restore start value {start_val}, got {}",
            h.snap.brush.brush.diameter,
        );
    }
}

#[test]
fn steer36_hidden_phone_rail_finger_tap_peeks_and_drag_snaps_past_slop() {
    use ctk::{DisplayDensity, WindowChromeState};
    use layer_ui::ControlInput;

    let densities = [
        ("note10", DisplayDensity::from_android_dpi(401.0, 401.0, 2.625)),
        ("desktop96", DisplayDensity::default()),
    ];
    let knob_y_for = |numeric: &layer_ui::NumericControl, geom: layer_ui_kit::components::brush_slider::BrushSliderGeometry, value: f32| {
        let fill = crate::panel_ctx::resolve_slider_fill_and_text(numeric, value).0;
        let r = geom.thumb_rect_at(fill);
        r.y + r.height * 0.5
    };
    let setup = |density: DisplayDensity| {
        let mut h = PhoneHarness::new(Platform::Android, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
        h.host.set_window_chrome(
            WindowChromeState::from_flags(false, false, Default::default(), Default::default())
                .with_display_density(density),
        );
        h.apply([UiAction::SetToolSetting { id: "size".into(), value: 84.0 }]);
        let numeric = h.snap.controls.resolve_phone_slider(0).expect("size rail").field.numeric.clone();
        let geom = layer_ui_kit::components::header::phone::phone_slider_geometry(&h.layout(), 0);
        let knob_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
        let track = h.part_rect(PhonePart::SliderTrack(0)).expect("size rail track");
        let press_x = track.x + track.width * 0.5;
        (h, numeric, geom, press_x, knob_y)
    };

    for (d_name, density) in densities {
        let px_15mm = density.mm_to_logical_px(15.0);

        let (mut h, _, _, press_x, knob_y) = setup(density);
        let start_val = h.snap.brush.brush.diameter;
        let tap_pt = [press_x, knob_y - px_15mm];
        let tap_d: Vec<_> = h.touch(61, PointerPhase::Down, tap_pt, 2).into_ui_actions().collect();
        let tap_u: Vec<_> = h.touch(61, PointerPhase::Up, tap_pt, 16).into_ui_actions().collect();
        h.apply(tap_d.into_iter().chain(tap_u));
        assert!(
            (h.snap.brush.brush.diameter - start_val).abs() > 1e-3,
            "{d_name}: hidden rail finger tap 15 mm away unparks and moves the knob there (got {}, start {start_val})",
            h.snap.brush.brush.diameter,
        );
        assert!(h.host.next_timer_ns().is_none(), "{d_name}: hidden rail finger tap 15 mm away must not arm a peek timer");
        assert!(h.frame().panels.requested_toolbar_stamp, "{d_name}: hidden rail finger tap 15 mm away must reveal preview");

        let (mut h, numeric, geom, press_x, knob_y) = setup(density);
        let start_val = h.snap.brush.brush.diameter;
        let press_pt = [press_x, knob_y - px_15mm];
        let down: Vec<_> = h.touch(62, PointerPhase::Down, press_pt, 2).into_ui_actions().collect();
        let down_cid = down.iter().find_map(|a| match a {
            UiAction::Control { input: ControlInput::Down { id, .. } } => Some(*id),
            _ => None,
        }).expect("ControlInput::Down on hidden 15 mm press");
        h.apply(down);
        let pressed = h.snap.brush.brush.diameter;
        assert!(
            pressed != start_val && (knob_y_for(&numeric, geom, pressed) - press_pt[1]).abs() <= 2.5,
            "{d_name}: hidden rail 15 mm finger Down moves the knob under the finger (got {pressed}, start {start_val})",
        );

        let sub_slop = [press_x, press_pt[1] + 1.5];
        let mv_sub: Vec<_> = h.touch(62, PointerPhase::Move, sub_slop, 10).into_ui_actions().collect();
        h.apply(mv_sub);
        assert!(
            (h.snap.brush.brush.diameter - pressed).abs() < 1e-3,
            "{d_name}: hidden rail 15 mm move within slop keeps the pressed value",
        );

        let drag_1 = [press_x, press_pt[1] + 12.0];
        let mv_1: Vec<_> = h.touch(62, PointerPhase::Move, drag_1, 16).into_ui_actions().collect();
        assert!(mv_1.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Move { id, .. } } if *id == down_cid)));
        h.apply(mv_1);
        let snapped_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
        assert!(
            (snapped_y - drag_1[1]).abs() <= 2.5,
            "{d_name}: hidden rail 15 mm drag past slop must snap knob under finger (snapped_y={snapped_y:.2}, finger_y={:.2})",
            drag_1[1],
        );

        let drag_2 = [press_x, press_pt[1] + 28.0];
        let mv_2: Vec<_> = h.touch(62, PointerPhase::Move, drag_2, 16).into_ui_actions().collect();
        let up: Vec<_> = h.touch(62, PointerPhase::Up, drag_2, 16).into_ui_actions().collect();
        assert!(up.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Up { id, .. } } if *id == down_cid)));
        h.apply(mv_2.into_iter().chain(up));
        let followed_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
        assert!(
            (followed_y - drag_2[1]).abs() <= 2.5,
            "{d_name}: hidden rail 15 mm drag must continue following with offset 0 (followed_y={followed_y:.2}, finger_y={:.2})",
            drag_2[1],
        );
    }
}

#[test]
fn parked_phone_rail_tap_on_a_saved_size_switches_to_it_and_a_second_tap_opens() {
    use ctk::{DisplayDensity, WindowChromeState};
    let note10 = DisplayDensity::from_android_dpi(401.0, 401.0, 2.625);
    for (viewport, parks) in [([411.0, 869.0], true), ([869.0, 411.0], false)] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h.host.set_window_chrome(
            WindowChromeState::from_flags(false, false, Default::default(), Default::default()).with_display_density(note10),
        );
        for value in [14.0, 93.0] {
            h.apply([
                UiAction::SetToolSetting { id: "size".into(), value },
                UiAction::ToggleSliderBookmark { control: ToolbarControl::BrushSizeSlider },
            ]);
        }
        h.apply([UiAction::SetToolSetting { id: "size".into(), value: 30.0 }]);
        assert_eq!(h.layout().sliders_peek, parks);
        let numeric = h.snap.controls.resolve_phone_slider(0).expect("size rail").field.numeric.clone();
        let geom = layer_ui_kit::components::header::phone::phone_slider_geometry(&h.layout(), 0);
        let track = h.part_rect(PhonePart::SliderTrack(0)).expect("size rail track");
        let fill = crate::panel_ctx::resolve_slider_fill_and_text(&numeric, 93.0).0;
        let tick = [track.x + track.width * 0.5, geom.travel_rect.max_y() - fill * geom.travel_rect.height];
        let settled_rail = |h: &mut PhoneHarness| {
            h.now += 1_000 * MS;
            let built = h.frame();
            let rail = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                DrawCmd::GlassRail { rect, tapered: true, transform, .. } => Some(built.scene.transforms.transform_rect(*transform, *rect)),
                _ => None,
            }).expect("size rail");
            (rail, built.panels.requested_toolbar_stamp)
        };
        let (parked, _) = settled_rail(&mut h);

        let first = h.tap(tick);
        h.apply(first);
        assert_eq!(h.snap.brush.brush.diameter, 93.0, "{viewport:?}: a tap on the saved 93 px tick switches to it");
        let (rail, preview) = settled_rail(&mut h);
        assert!(rail == parked && !preview, "{viewport:?}: a saved-location tap switches without the preview and leaves the rail where it was");
        if !parks { continue; }

        let second_down: Vec<_> = h.touch(2, PointerPhase::Down, tick, 100).into_ui_actions().collect();
        let second_up: Vec<_> = h.touch(2, PointerPhase::Up, tick, 20).into_ui_actions().collect();
        h.apply(second_down.into_iter().chain(second_up));
        assert_eq!(h.snap.brush.brush.diameter, 93.0, "{viewport:?}: tapping the current saved location keeps it");
        let (rail, preview) = settled_rail(&mut h);
        assert!(rail != parked && preview, "{viewport:?}: tapping the current saved location opens the rail");
    }
}

#[test]
fn steer36_landscape_phone_rail_snaps_at_press_without_waiting_for_peek() {
    use ctk::{DisplayDensity, WindowChromeState};
    use layer_ui::{ControlInput, PreferenceAction, PreferenceId, PreferenceValue};

    let densities = [
        ("note10", DisplayDensity::from_android_dpi(401.0, 401.0, 2.625)),
        ("desktop96", DisplayDensity::default()),
    ];
    let themes = [
        ("glass", 2u32, false),
        ("opaque", 0u32, false),
        ("high_contrast", 2u32, true),
    ];

    let knob_y_for = |numeric: &layer_ui::NumericControl, geom: layer_ui_kit::components::brush_slider::BrushSliderGeometry, value: f32| {
        let fill = crate::panel_ctx::resolve_slider_fill_and_text(numeric, value).0;
        let r = geom.thumb_rect_at(fill);
        r.y + r.height * 0.5
    };
    let setup = |density: DisplayDensity, transparency_choice: u32, high_contrast: bool| {
        let mut h = PhoneHarness::new(Platform::Android, [869.0, 411.0], 1.0, WorkspacePreset::Painter);
        h.host.set_window_chrome(
            WindowChromeState::from_flags(false, false, Default::default(), Default::default())
                .with_display_density(density),
        );
        h.apply([
            UiAction::Preferences {
                action: PreferenceAction::Edit {
                    id: PreferenceId::Transparency,
                    value: PreferenceValue::Choice(transparency_choice),
                },
            },
            UiAction::SystemContrastChanged { high_contrast },
            UiAction::SetToolSetting { id: "size".into(), value: 12.0 },
        ]);
        assert!(!h.layout().sliders_peek, "landscape phone rails must not rest peeking");
        let numeric = h.snap.controls.resolve_phone_slider(0).expect("landscape size rail").field.numeric.clone();
        let geom = layer_ui_kit::components::header::phone::phone_slider_geometry(&h.layout(), 0);
        let knob_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
        let track = h.part_rect(PhonePart::SliderTrack(0)).expect("landscape size rail track");
        let press_x = track.x + track.width * 0.5;
        (h, numeric, geom, press_x, knob_y)
    };

    for (d_name, density) in densities {
        let px_2mm = density.mm_to_logical_px(2.0);
        let px_4mm = density.mm_to_logical_px(4.0);
        let px_12mm = density.mm_to_logical_px(12.0);
        let px_15mm = density.mm_to_logical_px(15.0);

        for (t_name, tr_choice, hc) in themes {
            let (mut h, numeric, geom, press_x, knob_y) = setup(density, tr_choice, hc);
            let start_val = h.snap.brush.brush.diameter;
            let press_pos = [press_x, knob_y - px_15mm];
            assert!(
                press_pos[1] >= geom.travel_rect.y + 4.0 && press_pos[1] <= geom.travel_rect.max_y() - 4.0,
                "{d_name}/{t_name}: 15 mm press must stay within landscape travel rect (press_y={:.2}, travel={:?})",
                press_pos[1],
                geom.travel_rect,
            );
            let down: Vec<_> = h.touch(71, PointerPhase::Down, press_pos, 2).into_ui_actions().collect();
            let down_cid = down.iter().find_map(|a| match a {
                UiAction::Control { input: ControlInput::Down { id, .. } } => Some(*id),
                _ => None,
            }).expect("ControlInput::Down on landscape 15 mm press");
            h.apply(down);
            assert!(
                (h.snap.brush.brush.diameter - start_val).abs() > 1.0,
                "{d_name}/{t_name}: landscape 15 mm finger press must change diameter at Down (got {}, start {start_val})",
                h.snap.brush.brush.diameter,
            );
            let snapped_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
            assert!(
                (snapped_y - press_pos[1]).abs() <= 2.5,
                "{d_name}/{t_name}: landscape 15 mm finger press must snap knob at Down (snapped_y={snapped_y:.2}, press_y={:.2})",
                press_pos[1],
            );
            let move_pos = [press_x, press_pos[1] + 18.0];
            let mv: Vec<_> = h.touch(71, PointerPhase::Move, move_pos, 16).into_ui_actions().collect();
            let up: Vec<_> = h.touch(71, PointerPhase::Up, move_pos, 16).into_ui_actions().collect();
            assert!(mv.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Move { id, .. } } if *id == down_cid)));
            assert!(up.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Up { id, .. } } if *id == down_cid)));
            h.apply(mv.into_iter().chain(up));
            let followed_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
            assert!(
                (followed_y - move_pos[1]).abs() <= 2.5,
                "{d_name}/{t_name}: landscape 15 mm drag must follow with offset 0 (followed_y={followed_y:.2}, finger_y={:.2})",
                move_pos[1],
            );

            let (mut h, numeric, geom, press_x, knob_y) = setup(density, tr_choice, hc);
            let start_val = h.snap.brush.brush.diameter;
            let tap_pos = [press_x, knob_y - px_15mm];
            let tap_d: Vec<_> = h.touch(72, PointerPhase::Down, tap_pos, 2).into_ui_actions().collect();
            let tap_u: Vec<_> = h.touch(72, PointerPhase::Up, tap_pos, 16).into_ui_actions().collect();
            h.apply(tap_d.into_iter().chain(tap_u));
            assert!(
                (h.snap.brush.brush.diameter - start_val).abs() > 1.0,
                "{d_name}/{t_name}: stationary landscape 15 mm finger tap must snap and commit (got {}, start {start_val})",
                h.snap.brush.brush.diameter,
            );
            let tapped_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
            assert!(
                (tapped_y - tap_pos[1]).abs() <= 2.5,
                "{d_name}/{t_name}: stationary landscape 15 mm finger tap must align knob (tapped_y={tapped_y:.2}, tap_y={:.2})",
                tap_pos[1],
            );

            let (mut h, numeric, geom, press_x, knob_y) = setup(density, tr_choice, hc);
            let start_val = h.snap.brush.brush.diameter;
            let near_pos = [press_x, knob_y - px_4mm];
            let down: Vec<_> = h.touch(73, PointerPhase::Down, near_pos, 2).into_ui_actions().collect();
            h.apply(down);
            assert!(
                (h.snap.brush.brush.diameter - start_val).abs() < 1e-3,
                "{d_name}/{t_name}: landscape 4 mm finger press must stay relative at Down (got {}, start {start_val})",
                h.snap.brush.brush.diameter,
            );
            let drag_delta = 20.0_f32;
            let move_pos = [press_x, near_pos[1] - drag_delta];
            let mv: Vec<_> = h.touch(73, PointerPhase::Move, move_pos, 16).into_ui_actions().collect();
            let up: Vec<_> = h.touch(73, PointerPhase::Up, move_pos, 16).into_ui_actions().collect();
            h.apply(mv.into_iter().chain(up));
            let moved_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
            assert!(
                (moved_y - (knob_y - drag_delta)).abs() <= 2.5,
                "{d_name}/{t_name}: landscape 4 mm finger drag must keep offset (moved_y={moved_y:.2}, expected {:.2})",
                knob_y - drag_delta,
            );

            for (src_name, source) in [
                ("mouse", PointerSource::Mouse { button: MouseButton::Primary }),
                ("pen", PointerSource::Pen { tool_id: 7 }),
            ] {
                for (dist_name, dist_px) in [("2mm", px_2mm), ("12mm", px_12mm)] {
                    let (mut h, numeric, geom, press_x, knob_y) = setup(density, tr_choice, hc);
                    let peek_acts = h.tap([press_x, geom.travel_rect.y + 4.0]);
                    h.apply(peek_acts);
                    let press_pos = [press_x, knob_y - dist_px];
                    h.now += 2 * MS;
                    let d: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, press_pos, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
                    h.apply(d);
                    let snapped_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
                    assert!(
                        (snapped_y - press_pos[1]).abs() <= 2.5,
                        "{d_name}/{t_name}/{src_name}/{dist_name}: landscape exact press must snap at Down (snapped_y={snapped_y:.2}, press_y={:.2})",
                        press_pos[1],
                    );
                    let move_pos = [press_x, press_pos[1] - 18.0];
                    h.now += 16 * MS;
                    let m: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Move, move_pos, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
                    h.now += 16 * MS;
                    let u: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, move_pos, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
                    h.apply(m.into_iter().chain(u));
                    let moved_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
                    assert!(
                        (moved_y - move_pos[1]).abs() <= 2.5,
                        "{d_name}/{t_name}/{src_name}/{dist_name}: landscape exact drag must follow with offset 0 (moved_y={moved_y:.2}, target_y={:.2})",
                        move_pos[1],
                    );
                }
            }
        }
    }
}

#[test]
fn steer36_phone_double_tap_reset_requires_knob_press() {
    use ctk::{DisplayDensity, WindowChromeState};

    let note10 = DisplayDensity::from_android_dpi(401.0, 401.0, 2.625);
    let desktop = DisplayDensity::default();
    let default_size = {
        let mut ref_h = PhoneHarness::new(Platform::Android, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
        ref_h.apply([UiAction::ResetToolSetting { id: "size".into() }]);
        ref_h.snap.brush.brush.diameter
    };
    let knob_y_for = |numeric: &layer_ui::NumericControl, geom: layer_ui_kit::components::brush_slider::BrushSliderGeometry, value: f32| {
        let fill = crate::panel_ctx::resolve_slider_fill_and_text(numeric, value).0;
        let r = geom.thumb_rect_at(fill);
        r.y + r.height * 0.5
    };
    let setup_with = |viewport: [f32; 2], density: DisplayDensity, initial_size: f32| {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h.host.set_window_chrome(
            WindowChromeState::from_flags(false, false, Default::default(), Default::default())
                .with_display_density(density),
        );
        h.apply([UiAction::SetToolSetting { id: "size".into(), value: initial_size }]);
        let numeric = h.snap.controls.resolve_phone_slider(0).expect("size rail").field.numeric.clone();
        let fill = crate::panel_ctx::resolve_slider_fill_and_text(&numeric, h.snap.brush.brush.diameter).0;
        let slider_layout = layer_ui_kit::components::header::phone::phone_slider_layout(
            &h.layout(),
            layer_ui_kit::bounds_to_rect(h.layout().slider_rect(0)),
            fill,
        );
        let geom = slider_layout.geometry;
        let knob_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
        let track = h.part_rect(PhonePart::SliderTrack(0)).expect("size rail track");
        let press_x = track.x + track.width * 0.5;
        (h, numeric, slider_layout, geom, press_x, knob_y)
    };

    for (reveal_kind, use_near_track) in [("far_track_reveal", false), ("near_5mm_track_reveal", true)] {
        let (mut h, numeric, slider_layout, geom, press_x, knob_y) = setup_with([411.0, 869.0], note10, 84.0);
        assert!((h.snap.brush.brush.diameter - default_size).abs() > 1.0);
        let far_y = if knob_y - 84.0 >= geom.travel_rect.y + 4.0 { knob_y - 84.0 } else { knob_y + 84.0 };
        assert!(far_y >= geom.travel_rect.y + 4.0 && far_y <= geom.travel_rect.max_y() - 4.0);
        let reveal_pt = if use_near_track {
            let off = slider_layout.touch_thumb_hit.height * 0.5 + 2.0;
            assert!(off < note10.mm_to_logical_px(5.0), "note10 5 mm must exceed touch thumb half-height");
            let pt = [press_x, knob_y - off];
            assert!(!slider_layout.touch_thumb_hit.contains(pt));
            assert!(slider_layout.track_peek_hit.contains(pt));
            pt
        } else {
            [press_x, far_y]
        };
        let t1_d: Vec<_> = h.touch(81, PointerPhase::Down, reveal_pt, 2).into_ui_actions().collect();
        let t1_u: Vec<_> = h.touch(81, PointerPhase::Up, reveal_pt, 16).into_ui_actions().collect();
        h.apply(t1_d.into_iter().chain(t1_u));
        assert!(h.host.next_timer_ns().is_none(), "{reveal_kind}: initial track tap opens without timer");
        assert!(h.frame().panels.requested_toolbar_stamp, "{reveal_kind}: initial track tap opens preview");
        assert_eq!((h.snap.brush.brush.diameter - 84.0).abs() < 1e-3, use_near_track, "{reveal_kind}: a reveal tap keeps the size only on the knob");

        let far_pt = [press_x, far_y];
        let t2_d: Vec<_> = h.touch(82, PointerPhase::Down, far_pt, 100).into_ui_actions().collect();
        h.apply(t2_d);
        assert!(
            (h.snap.brush.brush.diameter - default_size).abs() > 1.0,
            "{reveal_kind}: far press 84 dp away within double-tap time must NOT reset to default {default_size}, got {}",
            h.snap.brush.brush.diameter,
        );
        let snapped_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
        assert!(
            (snapped_y - far_pt[1]).abs() <= 2.5,
            "{reveal_kind}: far press 84 dp away must snap knob at Down (snapped_y={snapped_y:.2}, far_y={:.2})",
            far_pt[1],
        );
        let drag_pt = [press_x, far_pt[1] + 20.0];
        let t2_m: Vec<_> = h.touch(82, PointerPhase::Move, drag_pt, 16).into_ui_actions().collect();
        let t2_u: Vec<_> = h.touch(82, PointerPhase::Up, drag_pt, 16).into_ui_actions().collect();
        h.apply(t2_m.into_iter().chain(t2_u));
        let followed_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
        assert!(
            (followed_y - drag_pt[1]).abs() <= 2.5,
            "{reveal_kind}: drag after far snap must follow with offset 0 (followed_y={followed_y:.2}, drag_y={:.2})",
            drag_pt[1],
        );
    }

    {
        let (mut h, numeric, _, geom, press_x, knob_y) = setup_with([411.0, 869.0], note10, 84.0);
        let far_y = if knob_y - 84.0 >= geom.travel_rect.y + 4.0 { knob_y - 84.0 } else { knob_y + 84.0 };
        let t1_d: Vec<_> = h.touch(83, PointerPhase::Down, [press_x, far_y], 2).into_ui_actions().collect();
        let t1_u: Vec<_> = h.touch(83, PointerPhase::Up, [press_x, far_y], 16).into_ui_actions().collect();
        h.apply(t1_d.into_iter().chain(t1_u));
        let knob_pt = [press_x, knob_y];
        let t2_d: Vec<_> = h.touch(84, PointerPhase::Down, knob_pt, 100).into_ui_actions().collect();
        h.apply(t2_d);
        assert!(
            (h.snap.brush.brush.diameter - 84.0).abs() < 1e-3,
            "far track reveal tap followed 100 ms later by pressing knob must NOT reset (got {})",
            h.snap.brush.brush.diameter,
        );
        let drag_pt = [press_x, knob_y - 24.0];
        let t2_m: Vec<_> = h.touch(84, PointerPhase::Move, drag_pt, 16).into_ui_actions().collect();
        let t2_u: Vec<_> = h.touch(84, PointerPhase::Up, drag_pt, 16).into_ui_actions().collect();
        h.apply(t2_m.into_iter().chain(t2_u));
        let moved_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
        assert!(
            (moved_y - drag_pt[1]).abs() <= 2.5,
            "knob drag after far track reveal must drag smoothly (moved_y={moved_y:.2}, target_y={:.2})",
            drag_pt[1],
        );
    }

    for (src_name, source) in [
        ("mouse", PointerSource::Mouse { button: MouseButton::Primary }),
        ("pen", PointerSource::Pen { tool_id: 7 }),
    ] {
        let (mut h, numeric, slider_layout, geom, press_x, knob_y) = setup_with([411.0, 869.0], note10, 84.0);
        let on_knob = [press_x, knob_y];
        let off_knob = [press_x, knob_y - 25.0];
        assert!(slider_layout.drawn_thumb.contains(on_knob));
        assert!(!slider_layout.drawn_thumb.contains(off_knob));
        assert!(slider_layout.track_peek_hit.contains(off_knob));

        h.now += 2 * MS;
        let reveal_d: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, on_knob, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.now += 16 * MS;
        let reveal_u: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, on_knob, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.apply(reveal_d.into_iter().chain(reveal_u));
        h.now += 500 * MS;

        h.now += 2 * MS;
        let t1_d: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, on_knob, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.now += 16 * MS;
        let t1_u: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, on_knob, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.apply(t1_d.into_iter().chain(t1_u));

        h.now += 100 * MS;
        let t2_d: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, off_knob, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.now += 16 * MS;
        let t2_u: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, off_knob, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.apply(t2_d.into_iter().chain(t2_u));

        assert!(
            (h.snap.brush.brush.diameter - default_size).abs() > 1.0,
            "{src_name}: tap on drawn_thumb then press 25 dp off drawn_thumb must NOT reset to default {default_size}, got {}",
            h.snap.brush.brush.diameter,
        );
        let snapped_y = knob_y_for(&numeric, geom, h.snap.brush.brush.diameter);
        assert!(
            (snapped_y - off_knob[1]).abs() <= 2.5,
            "{src_name}: second press off drawn_thumb must snap to press point (snapped_y={snapped_y:.2}, off_y={:.2})",
            off_knob[1],
        );
    }

    for (d_name, density) in [("note10", note10), ("desktop96", desktop)] {
        let px_2mm = density.mm_to_logical_px(2.0);
        let cases = [
            ("touch_revealed_2mm", [411.0, 869.0], (PointerSource::Touch { id: 93 }, PointerSource::Touch { id: 94 }), px_2mm, true),
            ("touch_landscape_2mm", [869.0, 411.0], (PointerSource::Touch { id: 95 }, PointerSource::Touch { id: 96 }), px_2mm, false),
            ("mouse_on_knob", [411.0, 869.0], (PointerSource::Mouse { button: MouseButton::Primary }, PointerSource::Mouse { button: MouseButton::Primary }), 0.0, true),
            ("pen_on_knob", [411.0, 869.0], (PointerSource::Pen { tool_id: 7 }, PointerSource::Pen { tool_id: 7 }), 0.0, true),
        ];
        for (label, vp, source_pair, dist_px, reveal_first) in cases {
            let (mut h, _, _, geom, press_x, knob_y) = setup_with(vp, density, 84.0);
            if reveal_first {
                let peek_acts = h.tap([press_x, geom.travel_rect.y + 4.0]);
                h.apply(peek_acts);
                h.now += 600 * MS;
            }
            let pt = [press_x, knob_y - dist_px];
            h.now += 2 * MS;
            let t1_d: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source_pair.0, PointerPhase::Down, pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
            h.now += 16 * MS;
            let t1_u: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source_pair.0, PointerPhase::Up, pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
            h.apply(t1_d.into_iter().chain(t1_u));
            h.now += 80 * MS;
            let t2_d: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source_pair.1, PointerPhase::Down, pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
            h.now += 16 * MS;
            let t2_u: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source_pair.1, PointerPhase::Up, pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
            h.apply(t2_d.into_iter().chain(t2_u));
            assert!(
                (h.snap.brush.brush.diameter - default_size).abs() < 1e-2,
                "{d_name}/{label}: on-knob double-tap must reset to default {default_size}, got {}",
                h.snap.brush.brush.diameter,
            );
            assert!(h.host.next_timer_ns().is_none(), "{d_name}/{label}: on-knob double-tap reset must dismiss peek timer");
            assert!(!h.frame().panels.requested_toolbar_stamp, "{d_name}/{label}: on-knob double-tap reset must dismiss preview bubble");
        }
    }

    {
        let (mut h, _, slider_layout, _, press_x, knob_y) = setup_with([411.0, 869.0], note10, 84.0);
        let off = slider_layout.touch_thumb_hit.height * 0.5 + 2.0;
        let pt = [press_x, knob_y - off];
        assert!(!slider_layout.touch_thumb_hit.contains(pt) && off < note10.mm_to_logical_px(5.0));
        let rev_d: Vec<_> = h.touch(96, PointerPhase::Down, pt, 2).into_ui_actions().collect();
        let rev_u: Vec<_> = h.touch(96, PointerPhase::Up, pt, 16).into_ui_actions().collect();
        h.apply(rev_d.into_iter().chain(rev_u));
        h.now += 500 * MS;
        let t1_d: Vec<_> = h.touch(97, PointerPhase::Down, pt, 2).into_ui_actions().collect();
        let t1_u: Vec<_> = h.touch(97, PointerPhase::Up, pt, 16).into_ui_actions().collect();
        h.apply(t1_d.into_iter().chain(t1_u));
        assert!(h.host.next_timer_ns().is_some() && !h.frame().panels.requested_toolbar_stamp, "note10 4.5 mm grab-zone tap closes the preview and keeps its double-tap window");
        let t2_d: Vec<_> = h.touch(98, PointerPhase::Down, pt, 80).into_ui_actions().collect();
        let t2_u: Vec<_> = h.touch(98, PointerPhase::Up, pt, 16).into_ui_actions().collect();
        h.apply(t2_d.into_iter().chain(t2_u));
        assert!(
            (h.snap.brush.brush.diameter - default_size).abs() < 1e-2,
            "note10 4.5 mm grab-zone double-tap must reset to default {default_size}, got {}",
            h.snap.brush.brush.diameter,
        );
        assert!(h.host.next_timer_ns().is_none(), "note10 4.5 mm Down2 reset leaves no timer");
        assert!(!h.frame().panels.requested_toolbar_stamp, "note10 4.5 mm Down2 reset must dismiss preview bubble");
    }
}

#[test]
fn a_knob_tap_closes_the_rail_preview_and_parks_at_once_while_its_knob_still_takes_a_double_tap() {
    let default_size = {
        let mut ref_h = PhoneHarness::new(Platform::Android, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
        ref_h.apply([UiAction::ResetToolSetting { id: "size".into() }]);
        ref_h.snap.brush.brush.diameter
    };
    let mut h = PhoneHarness::new(Platform::Android, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
    h.host.set_window_chrome(ctk::WindowChromeState::from_flags(false, false, Default::default(), Default::default())
        .with_display_density(ctk::DisplayDensity::from_android_dpi(401.0, 401.0, 2.625)));
    h.host.set_reduced_motion(false);
    h.apply([UiAction::SetToolSetting { id: "size".into(), value: 123.0 }]);
    let numeric = h.snap.controls.resolve_phone_slider(0).expect("size rail").field.numeric.clone();
    let fill = crate::panel_ctx::resolve_slider_fill_and_text(&numeric, 123.0).0;
    let thumb = layer_ui_kit::components::header::phone::phone_slider_geometry(&h.layout(), 0).thumb_rect_at(fill);
    let track = h.part_rect(PhonePart::SliderTrack(0)).expect("size rail track");
    let knob = [track.x + track.width * 0.5, thumb.y + thumb.height * 0.5];
    let zone = layer_ui_kit::components::header::phone::phone_slider_double_tap_zone(&h.layout(), 0, fill, ctk::DisplayDensity::from_android_dpi(401.0, 401.0, 2.625));
    let beside = [zone.x + 1.0, knob[1]];
    let rail = |h: &mut PhoneHarness| {
        let built = h.frame();
        let rect = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::GlassRail { rect, tapered: true, transform, .. } => Some(built.scene.transforms.transform_rect(*transform, *rect)),
            _ => None,
        }).expect("size rail");
        (rect, built.panels.requested_toolbar_stamp, built.scene.hit_regions.hit_test(beside).is_some(), built.scene.hit_regions.1)
    };
    let (parked, _, beside_hit, _) = rail(&mut h);
    assert!(!beside_hit, "the knob zone beside the parked rail is canvas");
    let open_then_tap_knob = |h: &mut PhoneHarness| {
        let opened = h.tap(knob);
        h.apply(opened);
        for _ in 0..40 { let _ = h.frame(); }
        let (open, preview, _, _) = rail(h);
        assert!(open != parked && preview, "the first tap unparks the rail with its preview");
        let tapped: Vec<_> = h.touch(7, PointerPhase::Down, knob, 2).into_ui_actions().chain(h.touch(7, PointerPhase::Up, knob, 16).into_ui_actions()).collect();
        assert!(tapped.iter().all(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Down { .. } | layer_ui::ControlInput::Up { .. } })), "a knob tap draws nothing: {tapped:?}");
        h.apply(tapped);
        assert_eq!(h.snap.brush.brush.diameter, 123.0, "a knob tap keeps the value");
        let (first, preview, beside_hit, receipt) = rail(h);
        let (next, ..) = rail(h);
        assert!(first != open && next != first && !preview, "the preview hides and the rail parks in the same frame");
        assert!(beside_hit, "the knob takes a second tap while the rail parks");
        receipt.expect("the knob zone passes outside presses through to the canvas")
    };
    let receipt = open_then_tap_knob(&mut h);
    assert!(!receipt.consume_outside && receipt.bounds.rect == zone);
    let due = h.host.next_timer_ns().expect("the knob zone closes when the double-tap window ends");
    h.now = due;
    let _ = h.host.tick_timers(due);
    let (_, _, beside_hit, receipt) = rail(&mut h);
    assert!(!beside_hit && receipt.is_none(), "after the window the old knob spot is canvas");
    for _ in 0..40 { let _ = h.frame(); }
    assert_eq!(rail(&mut h).0, parked);
    let _ = open_then_tap_knob(&mut h);
    let down = h.touch(8, PointerPhase::Down, knob, 40);
    assert!(down.consumed, "the second knob tap stays in the UI");
    let reset: Vec<_> = down.into_ui_actions().chain(h.touch(8, PointerPhase::Up, knob, 16).into_ui_actions()).collect();
    h.apply(reset);
    assert!((h.snap.brush.brush.diameter - default_size).abs() < 1e-3, "a double tap resets the size");
    let (rect, preview, beside_hit, receipt) = rail(&mut h);
    assert!(rect != parked && !preview && !beside_hit && receipt.is_none() && h.host.next_timer_ns().is_none(), "the reset keeps parking");
}

fn finger_drawing(mode: u32) -> UiAction {
    UiAction::Preferences { action: layer_ui::PreferenceAction::Edit {
        id: layer_ui::PreferenceId::FingerDrawing, value: layer_ui::PreferenceValue::Choice(mode) } }
}

fn open_color_drawer(viewport: [f32; 2], swapped: bool) -> (PhoneHarness, ctk_scene::Rect) {
    let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Illustrator);
    if swapped {
        h.apply([UiAction::Phone { action: PhoneAction::SwapSides }]);
    }
    h.apply([finger_drawing(2), UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
    let _ = h.frame();
    let sheet = h.host.target_rect(crate::TargetQuery::Drawer).expect("Color drawer");
    (h, sheet)
}

fn pointer_drag(h: &mut PhoneHarness, source: PointerSource, from: [f32; 2], to: [f32; 2]) -> Vec<UiAction> {
    let mid = [from[0] + (to[0] - from[0]) * 0.25, from[1] + (to[1] - from[1]) * 0.25];
    let mut out = Vec::new();
    for (phase, pos) in [(PointerPhase::Down, from), (PointerPhase::Move, mid), (PointerPhase::Move, to), (PointerPhase::Up, to)] {
        h.now += 16 * MS;
        let ev = PointerEvent::from_source(source, phase, pos, h.viewport, h.now).with_device_ns(h.now);
        out.extend(h.host.dispatch_pointer(ev).into_ui_actions());
    }
    out
}

fn color_scroll(h: &PhoneHarness) -> f32 {
    h.host.scroll_offset(crate::panel_ctx::scroll_keys::OverlayScroll::PhoneDrawer.key())
}

#[test]
fn a_drag_near_the_color_drawer_top_moves_the_sheet_instead_of_scrolling_its_content() {
    for source in [PointerSource::Touch { id: 91 }, PointerSource::Pen { tool_id: 3 }] {
        let (mut h, sheet) = open_color_drawer([390.0, 844.0], false);
        let key = crate::panel_ctx::scroll_keys::OverlayScroll::PhoneDrawer.key();
        assert!(h.host.latest_layout().scroll_bindings.get(&key).is_some_and(|b| b.max_scroll_y > 0.5), "portrait Color scrolls at its open stop");
        let start = [sheet.x + 40.0, sheet.y + 20.0];
        let acts = pointer_drag(&mut h, source, start, [start[0], start[1] - 160.0]);
        assert!(!acts.iter().any(|a| matches!(a, UiAction::Color { .. })), "{source:?}: the drag doesn't press the readout: {acts:?}");
        h.apply(acts);
        h.now += 1_000 * MS;
        let _ = h.frame();
        let moved = h.host.target_rect(crate::TargetQuery::Drawer).expect("Color drawer after drag");
        assert!(moved.height > sheet.height + 40.0, "{source:?}: an upward drag 20 pt below the top expands the sheet: {sheet:?} -> {moved:?}");
        assert_eq!(color_scroll(&h), 0.0, "{source:?}: the content does not scroll");
    }
    let (mut h, sheet) = open_color_drawer([390.0, 844.0], false);
    let tap = h.tap([sheet.x + 40.0, sheet.y + 20.0]);
    assert!(tap.iter().any(|a| matches!(a, UiAction::Color { action: layer_ui::ColorAction::ToggleReadout })), "a tap there still toggles the readout: {tap:?}");
}

#[test]
fn a_drag_on_the_wheel_ring_near_the_color_drawer_top_stays_on_the_wheel() {
    let (mut h, sheet) = open_color_drawer([390.0, 844.0], false);
    let key = crate::panel_ctx::scroll_keys::OverlayScroll::PhoneDrawer.key();
    let _ = h.host.sync_scroll_offset(key, 12.0);
    let _ = h.frame();
    let ring = [sheet.x + sheet.width * 0.5, sheet.y + 20.0];
    let acts = pointer_drag(&mut h, PointerSource::Touch { id: 92 }, ring, [ring[0], ring[1] - 100.0]);
    assert!(acts.iter().any(|a| matches!(a, UiAction::ScopedColorContact { .. })), "the wheel owns the drag: {acts:?}");
    h.apply(acts);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let after = h.host.target_rect(crate::TargetQuery::Drawer).expect("Color drawer after wheel drag");
    assert!((after.height - sheet.height).abs() < 0.5, "a wheel drag keeps the sheet still: {sheet:?} -> {after:?}");
}

#[test]
fn a_finger_just_outside_the_color_drawer_top_grabs_the_sheet_and_a_tap_there_reaches_the_canvas() {
    let (mut h, sheet) = open_color_drawer([390.0, 844.0], false);
    let built = h.frame();
    let candidate = built.scene.hit_regions.edge_candidate().expect("phone edge candidate").clone();
    assert!(!candidate.closing_only);
    let above = [sheet.x + 40.0, sheet.y - 12.0];
    assert!(candidate.contains(above), "the canvas 12 pt above the sheet is in its edge band");
    assert!(candidate.contains([sheet.x + 40.0, sheet.y - 1.0]), "1 pt outside is in the band");
    assert!(candidate.contains([sheet.x + 40.0, sheet.y - 36.0]), "36 pt outside is in the band");
    assert!(!candidate.contains([sheet.x + 40.0, sheet.y - 37.0]), "37 pt outside is past the band");
    assert!(!candidate.contains([sheet.x + 40.0, sheet.y - 48.0]), "the band ends 36 pt out");
    assert!(h.host.content_gesture_region().and_then(|r| r.content_revision(above)).is_none(), "sheets do not use workspace content_revision");
    let claimed = canvas_edge_drag(&mut h, 7, above, [above[0], above[1] - 160.0], &candidate);
    assert!(claimed, "the sheet gets the press, its motion and the release");
    h.now += 1_000 * MS;
    let _ = h.frame();
    let moved = h.host.target_rect(crate::TargetQuery::Drawer).expect("Color drawer after canvas-side drag");
    assert!(moved.height > sheet.height + 40.0, "dragging from just outside expands the sheet: {sheet:?} -> {moved:?}");

    let (mut h, _sheet) = open_color_drawer([390.0, 844.0], false);
    let built = h.frame();
    let candidate = built.scene.hit_regions.edge_candidate().expect("phone edge candidate").clone();
    let dismissal = built.scene.hit_regions.content_dismissal().expect("phone content dismissal").clone();
    assert_eq!(edge_claim_for(&candidate, [0.0, 0.0]), None);
    let acts: Vec<_> = h.host.dismiss_content(dismissal.generation, h.now).into_ui_actions().collect();
    assert!(!acts.is_empty(), "a tap outside resolves to dismissal");
    h.apply(acts);
    let _ = h.frame();
    assert!(h.host.target_rect(crate::TargetQuery::Drawer).is_none(), "dismiss_content closes the drawer");
}

fn edge_claim_for(candidate: &ctk_scene::PresentedEdgeCandidate, delta: [f32; 2]) -> Option<bool> {
    ctk::edge_claim(
        delta,
        usize::from(candidate.axis != 0),
        candidate.closing_only.then_some(candidate.closing_sign),
        ctk::EDGE_GRAB_DISTANCE,
    )
}

fn test_edge_claim(
    source: PointerSource,
    candidate: &ctk_scene::PresentedEdgeCandidate,
    down_pos: [f32; 2],
    down_ns: u64,
    pos: [f32; 2],
    input_ns: u64,
) -> ctk::EdgeClaim {
    ctk::EdgeClaim {
        source,
        axis: if candidate.axis == 0 { ctk::GestureAxis::Horizontal } else { ctk::GestureAxis::Vertical },
        revision: candidate.revision,
        grip_binding: candidate.grip_binding,
        down_pos,
        down_ns,
        pos,
        input_ns,
    }
}

fn canvas_edge_drag(h: &mut PhoneHarness, id: u64, from: [f32; 2], to: [f32; 2], candidate: &ctk_scene::PresentedEdgeCandidate) -> bool {
    let mid = [from[0] + (to[0] - from[0]) * 0.25, from[1] + (to[1] - from[1]) * 0.25];
    let delta = [mid[0] - from[0], mid[1] - from[1]];
    if edge_claim_for(candidate, delta) != Some(true) {
        return false;
    }
    let down_ns = h.now + 16 * MS;
    h.now = down_ns + 16 * MS;
    let source = PointerSource::Touch { id };
    let begin = h.host.begin_edge_claim(
        test_edge_claim(source, candidate, from, down_ns, mid, h.now),
        h.viewport,
        0,
        None,
        h.now,
    );
    if !begin.consumed {
        return false;
    }
    let acts: Vec<_> = begin.into_ui_actions().collect();
    h.apply(acts);
    for (phase, pos) in [(PointerPhase::Move, to), (PointerPhase::Up, to)] {
        h.now += 16 * MS;
        let acts: Vec<_> = h.host.dispatch_pointer(
            PointerEvent::from_source(source, phase, pos, h.viewport, h.now).with_device_ns(h.now),
        ).into_ui_actions().collect();
        h.apply(acts);
    }
    true
}

#[test]
fn pens_mice_and_drawing_fingers_get_no_band_outside_the_sheet() {
    let (mut h, sheet) = open_color_drawer([390.0, 844.0], false);
    let above = [sheet.x + 40.0, sheet.y - 12.0];
    for source in [PointerSource::Pen { tool_id: 3 }, PointerSource::Mouse { button: MouseButton::Primary }] {
        let acts = pointer_drag(&mut h, source, above, [above[0], above[1] - 160.0]);
        h.apply(acts);
        let _ = h.frame();
        let after = h.host.target_rect(crate::TargetQuery::Drawer).expect("Color drawer");
        assert!((after.height - sheet.height).abs() < 0.5, "{source:?} outside the sheet leaves it still");
    }
    h.apply([finger_drawing(1)]);
    let built = h.frame();
    assert!(h.snap.settings.settings.finger_drawing == layer_ui::FingerDrawing::On && h.host.target_rect(crate::TargetQuery::Drawer).is_some());
    assert!(h.host.content_gesture_region().and_then(|r| r.content_revision(above)).is_none());
    let candidate = built.scene.hit_regions.edge_candidate().expect("drawing-on closing strip per D2");
    assert!(candidate.closing_only && candidate.contains(above));
    assert_eq!(edge_claim_for(candidate, [0.0, 20.0]), Some(true));
    assert_eq!(edge_claim_for(candidate, [0.0, -20.0]), Some(false));
}

#[test]
fn a_second_touch_disarms_a_stale_sheet_is_refused_and_swapped_sides_use_the_canvas_facing_edge() {
    let (mut h, sheet) = open_color_drawer([390.0, 844.0], false);
    let above = [sheet.x + 40.0, sheet.y - 12.0];
    let built = h.frame();
    let stale_candidate = built.scene.hit_regions.edge_candidate().expect("Color edge candidate").clone();
    let stale_dismissal = built.scene.hit_regions.content_dismissal().expect("Color dismissal").clone();
    assert!(stale_candidate.contains(above));

    h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
    h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
    let built = h.frame();
    let fresh_candidate = built.scene.hit_regions.edge_candidate().expect("reopened Color edge candidate").clone();
    let fresh_dismissal = built.scene.hit_regions.content_dismissal().expect("reopened Color dismissal").clone();
    assert_ne!(fresh_candidate.revision, stale_candidate.revision, "a reopened sheet has a new revision");
    assert_ne!(fresh_dismissal.generation, stale_dismissal.generation, "a reopened sheet has a new dismissal generation");
    assert!(!h.host.begin_edge_claim(
        test_edge_claim(PointerSource::Touch { id: 10 }, &stale_candidate, above, h.now, [above[0], above[1] - 30.0], h.now + 16 * MS),
        h.viewport,
        0,
        None,
        h.now + 16 * MS,
    ).consumed, "the UI refuses a stale sheet revision");
    assert!(h.host.dismiss_content(stale_dismissal.generation, h.now).ops.is_empty(), "the UI refuses a stale dismissal generation");

    let (mut h, sheet) = open_color_drawer([844.0, 390.0], true);
    let built = h.frame();
    let candidate = built.scene.hit_regions.edge_candidate().expect("landscape edge candidate").clone();
    let canvas_side = if sheet.x < h.viewport[0] * 0.5 { sheet.max_x() + 12.0 } else { sheet.x - 12.0 };
    let outside = [canvas_side, sheet.y + sheet.height * 0.5];
    assert!(candidate.contains(outside), "swapped sides put the band on the canvas-facing edge: {sheet:?}");
    let away = if sheet.x < h.viewport[0] * 0.5 { 160.0 } else { -160.0 };
    assert!(canvas_edge_drag(&mut h, 11, outside, [outside[0] + away, outside[1]], &candidate));
    h.now += 1_000 * MS;
    let _ = h.frame();
    let moved = h.host.target_rect(crate::TargetQuery::Drawer).expect("landscape Color drawer");
    assert!(moved.width > sheet.width + 40.0, "a side sheet grows from its canvas-facing edge: {sheet:?} -> {moved:?}");
}

fn drag_moves_sheet(h: &mut PhoneHarness, rect: impl Fn(&mut PhoneHarness) -> Option<ctk_scene::Rect>, source: PointerSource, from: [f32; 2], to: [f32; 2]) -> bool {
    let before = rect(h).expect("sheet before the drag");
    let mid = [from[0] + (to[0] - from[0]) * 0.25, from[1] + (to[1] - from[1]) * 0.25];
    for (phase, pos) in [(PointerPhase::Down, from), (PointerPhase::Move, mid), (PointerPhase::Move, to)] {
        h.now += 16 * MS;
        let acts: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source, phase, pos, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.apply(acts);
    }
    let _ = h.frame();
    let during = rect(h).expect("sheet during the drag");
    h.now += 16 * MS;
    let acts: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Cancel, to, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
    h.apply(acts);
    h.now += 1_000 * MS;
    let _ = h.frame();
    [during.x - before.x, during.y - before.y, during.width - before.width, during.height - before.height].iter().any(|d| d.abs() > 2.0)
}

fn top_hit(h: &PhoneHarness, point: [f32; 2]) -> Option<ctk::LocalHit> {
    h.host.latest_layout().hits.hit_path(point, &[]).next().map(|(hit, _)| hit.target)
}

#[test]
fn a_drawing_finger_at_a_side_sheet_boundary_keeps_its_stroke() {
    for (mode, closing_only) in [(1, true), (3, false)] {
        let (mut h, sheet) = open_color_drawer([844.0, 390.0], true);
        h.apply([finger_drawing(mode)]);
        let built = h.frame();
        assert!(sheet.x < h.viewport[0] * 0.5, "swapped sides put Color on the left: {sheet:?}");
        let candidate = built.scene.hit_regions.edge_candidate().expect("side sheet edge candidate");
        assert_eq!(candidate.closing_only, closing_only);
        assert!(candidate.contains([sheet.max_x() + 1.0, sheet.y + sheet.height * 0.5]));
        assert!(!candidate.contains([sheet.max_x() - 1.0, sheet.y + sheet.height * 0.5]));
        assert_eq!(edge_claim_for(candidate, [-20.0, 0.0]), Some(true));
        assert_eq!(edge_claim_for(candidate, [20.0, 0.0]), Some(!closing_only));
    }
}

#[test]
fn a_mouse_drag_in_the_command_search_field_near_a_side_sheet_edge_selects_text() {
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let mut h = PhoneHarness::new(Platform::Android, [844.0, 390.0], 1.0, WorkspacePreset::Illustrator);
    h.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
    h.apply([UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Query { text: "a long query that runs past the end of the field".into() } }]);
    let _ = h.frame();
    let input = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        h.host.latest_layout().parts.with_overlay(*hit, |p| matches!(p, crate::overlays::OverlayPart::CommandSearchInput)).filter(|&ok| ok).map(|_| *r)
    }).expect("Command Search input");
    let from = [input.x + 6.0, input.y + input.height * 0.5];
    assert!(!drag_moves_sheet(&mut h, |h| h.host.target_rect(crate::TargetQuery::CommandSearch), mouse, from, [from[0] + 60.0, from[1]]),
        "a mouse drag that starts 6 pt into the field selects text");
}

#[test]
fn a_mouse_drag_on_a_tool_settings_track_near_the_sheet_edge_stays_on_the_track() {
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::ToolSettings } }]);
    let _ = h.frame();
    let sheet = h.host.target_rect(crate::TargetQuery::Drawer).expect("Tool Settings sheet");
    let tracks: Vec<_> = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
        h.host.latest_layout().parts.with_panel(*hit, |panel, p| panel == Panel::ToolSettings && matches!(p, crate::panels::PanelPart::Slider { .. }))
            .filter(|&ok| ok).map(|_| *r)
    }).collect();
    let track = *tracks.iter().find(|r| r.y + 1.0 - sheet.y < 36.0 && r.y > sheet.y).unwrap_or_else(|| panic!("a track near the top {sheet:?}: {tracks:?}"));
    let from = [track.x + track.width * 0.5, track.y + 1.0];
    assert!(!drag_moves_sheet(&mut h, |h| h.host.target_rect(crate::TargetQuery::Drawer), mouse, from, [from[0], from[1] - 60.0]),
        "a mouse drag on a track near the edge stays on the track");
}

#[test]
fn a_validated_claim_moves_the_sheet_after_its_edge_has_moved_past_the_press() {
    let (mut h, sheet) = open_color_drawer([390.0, 844.0], false);
    let above = [sheet.x + 40.0, sheet.y - 12.0];
    let built = h.frame();
    let candidate = built.scene.hit_regions.edge_candidate().expect("the press is in the band").clone();
    assert!(candidate.contains(above));
    let acts = pointer_drag(&mut h, PointerSource::Touch { id: 93 }, [sheet.x + 40.0, sheet.y + 20.0], [sheet.x + 40.0, sheet.y - 140.0]);
    h.apply(acts);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let moved = h.host.target_rect(crate::TargetQuery::Drawer).expect("expanded Color");
    assert!(moved.y < above[1] - 12.0, "the edge has passed the press: {moved:?}");
    let out = h.host.begin_edge_claim(
        test_edge_claim(PointerSource::Touch { id: 13 }, &candidate, above, h.now, [above[0], above[1] + 24.0], h.now + 16 * MS),
        h.viewport,
        0,
        None,
        h.now + 16 * MS,
    );
    assert!(out.consumed, "the UI takes the claim on the same sheet without re-testing the old point");
    let _ = h.touch(13, PointerPhase::Cancel, [above[0], above[1] + 24.0], 16);
}

#[test]
fn a_drag_from_the_menu_top_padding_moves_the_menu_sheet() {
    let touch = PointerSource::Touch { id: 94 };
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 640.0], 1.0, WorkspacePreset::Painter);
    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    let _ = h.frame();
    let key = crate::panel_ctx::scroll_keys::OverlayScroll::PhoneMenu.key();
    let view = h.snap.phone_menu.as_deref().expect("phone menu").clone();
    let root = view.pages.iter().find(|p| p.parent.is_none()).expect("root menu");
    let longest_row = root.sections.iter().enumerate()
        .flat_map(|(si, sec)| sec.iter().enumerate().map(move |(ri, row)| ([si, ri], row)))
        .filter_map(|(pos, row)| {
            let target = row.target.as_ref()?;
            let count: usize = view.pages.iter().find(|p| &p.id == target)?
                .sections.iter().map(|s| s.iter().filter(|r| !r.label.is_empty()).count()).sum();
            Some((count, pos))
        })
        .max_by_key(|(count, _)| *count)
        .map(|(_, pos)| pos)
        .expect("overflowing submenu row");
    let nav = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(longest_row)).expect("submenu hit")));
    h.apply(nav);
    let _ = h.frame();
    assert!(h.host.latest_layout().scroll_bindings.get(&key).is_some_and(|b| b.max_scroll_y > 0.5), "the long submenu overflows");
    let sheet = h.host.sheet_rect(h.now).expect("menu edge");
    let from = [sheet.x + 60.0, sheet.y + 5.0];
    assert!(top_hit(&h, from).is_some_and(|hit| h.host.latest_layout().parts.phone_menu(hit) == Some(PhoneMenuPart::Page)), "the gap is menu page");
    assert!(drag_moves_sheet(&mut h, |h| h.host.sheet_rect(h.now), touch, from, [from[0], from[1] + 60.0]), "the menu sheet follows");
    assert_eq!(h.host.scroll_offset(key), 0.0, "the menu does not scroll");
}

#[test]
fn a_landscape_sheet_grip_hit_covers_only_its_header_and_grip() {
    let mut h = PhoneHarness::new(Platform::Android, [844.0, 390.0], 1.0, WorkspacePreset::Illustrator);
    let _ = h.frame();
    let more = h.host.build_accessibility_tree().nodes.into_iter().find(|(_, n)| n.author_id() == Some("settings-bar-more"))
        .and_then(|(_, n)| n.bounds().map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32)))
        .expect("settings-bar-more");
    let acts = h.tap(PhoneHarness::center(more));
    h.apply(acts);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let sheet = h.host.sheet_rect(h.now).expect("Settings Bar edge");
    let body = [sheet.max_x() - 5.0, sheet.y + 80.0];
    let hit = top_hit(&h, body);
    assert!(!hit.is_some_and(|hit| crate::phone::is_sheet_grip(&h.host.latest_layout().parts, hit)), "blank body {body:?} in {sheet:?} is not the grip");
}

#[test]
fn hits_anywhere_in_a_scrolling_sheet_body_move_the_sheet_first() {
    let (mut h, sheet) = open_color_drawer([390.0, 844.0], false);
    for (x, depth) in [(sheet.x + 40.0, 24.0), (sheet.x + 40.0, 25.0), (sheet.x + 16.0, sheet.height - 32.0)] {
        let from = [x, sheet.y + depth];
        let moved = drag_moves_sheet(&mut h, |h| h.host.target_rect(crate::TargetQuery::Drawer), PointerSource::Touch { id: 96 }, from, [from[0], from[1] - 80.0]);
        assert!(moved, "{depth} pt into a scrolling sheet moves the sheet before scrolling");
    }
}

#[test]
fn a_modal_over_a_picker_keeps_its_drags_from_the_picker_edge() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: layer_ui::DrawerPicker::Brush { family: layer_ui::BrushSetFamily::Drawing } } }]);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let picker = h.host.target_rect(crate::TargetQuery::Drawer).expect("Brushes picker");
    h.apply([UiAction::BrushLibrary { action: layer_ui::BrushLibraryAction::PromptExportAbr {
        target: layer_ui::BrushExportTarget::Brush { id: h.session.state().brush.preset } } }]);
    h.now += 1_000 * MS;
    let _ = h.frame();
    assert!(h.host.target_rect(crate::TargetQuery::Drawer).is_some(), "the picker stays mounted under the confirmation");
    let from = [picker.x + 8.0, picker.y + 15.0];
    assert!(!drag_moves_sheet(&mut h, |h| h.host.target_rect(crate::TargetQuery::Drawer), PointerSource::Touch { id: 97 }, from, [from[0], from[1] - 100.0]),
        "a drag on the confirmation's scrim leaves the picker beneath alone");
}

#[test]
fn a_cancel_ends_a_claimed_sheet_edge_contact() {
    let (mut h, sheet) = open_color_drawer([390.0, 844.0], false);
    let above = [sheet.x + 40.0, sheet.y - 12.0];
    let built = h.frame();
    let candidate = built.scene.hit_regions.edge_candidate().expect("Color edge candidate").clone();
    let begin = h.host.begin_edge_claim(
        test_edge_claim(PointerSource::Touch { id: 14 }, &candidate, above, h.now, [above[0], above[1] - 30.0], h.now + 16 * MS),
        h.viewport,
        0,
        None,
        h.now + 16 * MS,
    );
    assert!(begin.consumed);
    let _ = h.frame();
    let dragged = h.host.target_rect(crate::TargetQuery::Drawer).expect("dragged Color");
    assert!(dragged.height > sheet.height + 10.0);
    let cancel = h.touch(14, PointerPhase::Cancel, [above[0], above[1] - 30.0], 16);
    assert!(cancel.consumed);
    let _ = h.frame();
    let after_cancel = h.host.target_rect(crate::TargetQuery::Drawer).expect("Color after cancel");
    let stray = h.touch(14, PointerPhase::Move, [above[0], above[1] - 90.0], 16);
    assert!(!stray.consumed);
    let _ = h.frame();
    let settled = h.host.target_rect(crate::TargetQuery::Drawer).expect("Color after stray move");
    assert!((settled.height - after_cancel.height).abs() < 1.0);
}

#[test]
fn a_standalone_brush_settings_pill_tap_reaches_the_sheet_grip() {
    let mut h = PhoneHarness::new(Platform::Android, [960.0, 464.0], 1.0, WorkspacePreset::Illustrator);
    let _ = h.frame();
    h.apply([UiAction::Invoke { command: CommandId::EditBrush }]);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let sheet = h.host.sheet_rect(h.now).expect("Brush Settings edge");
    let pill = [sheet.x + 5.5, sheet.y + sheet.height * 0.5];
    let hit = top_hit(&h, pill);
    assert!(hit.is_some_and(|hit| crate::phone::is_sheet_grip(&h.host.latest_layout().parts, hit)), "the pill at {pill:?} in {sheet:?} is the grip, not the content below it");
    let acts = h.tap(pill);
    h.apply(acts);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let after = h.host.sheet_rect(h.now).expect("Brush Settings edge");
    assert!(after.width > sheet.width, "a pill tap expands Brush Settings: {sheet:?} -> {after:?}");
}

#[test]
fn dismissing_the_color_drawer_closes_it_without_starting_color_picking() {
    let (mut h, sheet) = open_color_drawer([390.0, 844.0], false);
    h.apply([finger_drawing(3)]);
    let built = h.frame();
    let candidate = built.scene.hit_regions.edge_candidate().expect("Color edge candidate").clone();
    let dismissal = built.scene.hit_regions.content_dismissal().expect("Color dismissal").clone();
    let above = [sheet.x + 40.0, sheet.y - 12.0];
    assert!(candidate.contains(above) && candidate.hold_ns > 0 && dismissal.consume_touch);
    let acts: Vec<_> = h.host.dismiss_content(dismissal.generation, h.now + candidate.hold_ns + MS).into_ui_actions().collect();
    h.apply(acts);
    let _ = h.frame();
    assert!(h.host.target_rect(crate::TargetQuery::Drawer).is_none());
    assert!(h.session.color_picker_overlay().is_none());
}

#[test]
fn steer37_phone_knob_and_track_taps_stay_open_without_timer_across_glass_and_solid() {
    use layer_ui::{PreferenceAction, PreferenceId, PreferenceValue};

    for (mode_name, tr_choice, hc) in [("glass", 2u32, false), ("solid", 0u32, false), ("high_contrast", 2u32, true)] {
        for (orient, viewport) in [("portrait", [411.0, 869.0]), ("landscape", [869.0, 411.0])] {
            let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
            h.apply([
                UiAction::Preferences {
                    action: PreferenceAction::Edit {
                        id: PreferenceId::Transparency,
                        value: PreferenceValue::Choice(tr_choice),
                    },
                },
                UiAction::SystemContrastChanged { high_contrast: hc },
                UiAction::SetToolSetting { id: "size".into(), value: 24.0 },
            ]);
            let start_val = h.snap.brush.brush.diameter;
            let knob = PhoneHarness::center(h.part_rect(PhonePart::Slider(0)).expect("size knob"));
            let down: Vec<_> = h.touch(10, PointerPhase::Down, knob, 2).into_ui_actions().collect();
            let up: Vec<_> = h.touch(10, PointerPhase::Up, knob, 16).into_ui_actions().collect();
            h.apply(down.into_iter().chain(up));
            assert!((h.snap.brush.brush.diameter - start_val).abs() < 1e-3, "{mode_name}/{orient}: knob tap keeps value");
            assert!(h.frame().panels.requested_toolbar_stamp, "{mode_name}/{orient}: knob tap keeps rail & preview card open");
            assert!(h.host.next_timer_ns().is_none(), "{mode_name}/{orient}: knob tap must not arm a peek timer");

            h.now += 5_000 * MS;
            let _ = h.host.tick_timers(h.now);
            assert!(h.frame().panels.requested_toolbar_stamp, "{mode_name}/{orient}: rail & card remain open after 5 s");

            let geom = layer_ui_kit::components::header::phone::phone_slider_geometry(&h.layout(), 0);
            let far_pt = [knob[0], geom.travel_rect.y + 8.0];
            let down2: Vec<_> = h.touch(11, PointerPhase::Down, far_pt, 2).into_ui_actions().collect();
            let up2: Vec<_> = h.touch(11, PointerPhase::Up, far_pt, 500).into_ui_actions().collect();
            h.apply(down2.into_iter().chain(up2));
            assert!(h.snap.brush.brush.diameter > start_val + 10.0, "{mode_name}/{orient}: open rail long press away moves knob");
            assert!(h.frame().panels.requested_toolbar_stamp, "{mode_name}/{orient}: open rail lift without drag keeps card open");
            assert!(h.host.next_timer_ns().is_none(), "{mode_name}/{orient}: open rail lift has no timer");
        }
    }
}

#[test]
fn steer37_phone_preview_card_hit_bookmark_and_nonmodal_outside_canvas_dismiss() {
    use ctk::{DisplayDensity, WindowChromeState};

    let mut h = PhoneHarness::new(Platform::Android, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
    h.host.set_window_chrome(
        WindowChromeState::from_flags(false, false, Default::default(), Default::default())
            .with_display_density(DisplayDensity::from_android_dpi(401.0, 401.0, 2.625)),
    );
    h.apply([UiAction::SetToolSetting { id: "size".into(), value: 36.0 }]);
    let knob = PhoneHarness::center(h.part_rect(PhonePart::Slider(0)).expect("size knob"));

    let d1: Vec<_> = h.touch(21, PointerPhase::Down, knob, 2).into_ui_actions().collect();
    let m1: Vec<_> = h.touch(21, PointerPhase::Move, [knob[0], knob[1] - 48.0], 16).into_ui_actions().collect();
    let u1: Vec<_> = h.touch(21, PointerPhase::Up, [knob[0], knob[1] - 48.0], 16).into_ui_actions().collect();
    h.apply(d1.into_iter().chain(m1).chain(u1));
    let dragged_val = h.snap.brush.brush.diameter;
    assert!(dragged_val > 40.0);
    assert!(!h.frame().panels.requested_toolbar_stamp, "drag closes rail & preview on lift");

    let new_knob = PhoneHarness::center(h.part_rect(PhonePart::Slider(0)).expect("moved knob"));
    let d2: Vec<_> = h.touch(22, PointerPhase::Down, new_knob, 2).into_ui_actions().collect();
    let u2: Vec<_> = h.touch(22, PointerPhase::Up, new_knob, 16).into_ui_actions().collect();
    h.apply(d2.into_iter().chain(u2));
    let open_scene = h.frame();
    assert!(open_scene.panels.requested_toolbar_stamp, "knob tap after drag reopens preview");
    assert!(open_scene.scene.hit_regions.exclusive_touch_at(new_knob), "phone brush rail opts into exclusive touch");
    let receipt = open_scene.scene.hit_regions.1.expect("phone preview must publish NonmodalTransient receipt");
    assert!(!receipt.consume_outside, "outside press must pass through to canvas");
    assert!(!open_scene.scene.hit_regions.exclusive_touch_at(PhoneHarness::center(receipt.bounds.rect)), "preview card is not exclusive touch");
    let tile_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(h.snap.phone_bar.as_ref().unwrap().tiles[0].id)).expect("ordinary phone tile"));
    assert!(!open_scene.scene.hit_regions.exclusive_touch_at(tile_pt), "ordinary phone tile is not exclusive touch");

    let canvas_pt = [205.0, 430.0];
    assert!(!open_scene.scene.hit_regions.opaque_at(canvas_pt), "canvas remains open beneath nonmodal preview");
    assert!(!receipt.contains(canvas_pt, open_scene.scene.hit_regions.corner_curve()), "canvas press is outside transient");

    let card_center = PhoneHarness::center(receipt.bounds.rect);
    assert!(open_scene.scene.hit_regions.opaque_at(card_center), "preview card body must have a real hit target");
    let card_down = h.touch(23, PointerPhase::Down, card_center, 2);
    let card_up = h.touch(23, PointerPhase::Up, card_center, 16);
    assert!(card_down.consumed && card_up.consumed, "tapping preview card body consumes press");
    assert!(h.frame().panels.requested_toolbar_stamp, "tapping preview card body keeps card open");

    let tree = h.host.build_accessibility_tree();
    let bm_bounds = tree.nodes.iter()
        .find(|(_, node)| node.author_id() == Some("slider-bookmark"))
        .and_then(|(_, node)| node.bounds())
        .expect("phone preview card must mount accessible slider-bookmark button");
    let bm_pt = [(bm_bounds.x0 + bm_bounds.x1) as f32 * 0.5, (bm_bounds.y0 + bm_bounds.y1) as f32 * 0.5];
    let bm_d: Vec<_> = h.touch(24, PointerPhase::Down, bm_pt, 2).into_ui_actions().collect();
    let bm_u: Vec<_> = h.touch(24, PointerPhase::Up, bm_pt, 16).into_ui_actions().collect();
    h.apply(bm_d.into_iter().chain(bm_u));
    let key = h.snap.brush.brush.preset.to_string();
    let marks = h.snap.settings.settings.slider_bookmarks.get(&key)
        .map_or(&[][..], |m| m.values(&layer_ui::ToolbarNumericBinding::BrushSize));
    assert_eq!(marks.len(), 1, "tapping + on phone card must save current dragged value");
    assert!((marks[0] - dragged_val).abs() < 1e-2);
    assert!(h.frame().panels.requested_toolbar_stamp, "tapping + keeps preview card open");

    assert!(h.host.dismiss_transient(Some(receipt.generation)).consumed, "outside canvas press dismisses phone preview via NonmodalTransient");
    assert!(!h.frame().panels.requested_toolbar_stamp, "phone preview closed after outside transient dismissal");

    let reopen_d: Vec<_> = h.touch(25, PointerPhase::Down, new_knob, 2).into_ui_actions().collect();
    let reopen_u: Vec<_> = h.touch(25, PointerPhase::Up, new_knob, 16).into_ui_actions().collect();
    h.apply(reopen_d.into_iter().chain(reopen_u));
    let reopened = h.frame();
    let receipt2 = reopened.scene.hit_regions.1.expect("reopened NonmodalTransient");
    assert_ne!(receipt2.generation, receipt.generation);
    assert!(!h.host.dismiss_transient(Some(receipt.generation)).consumed, "stale receipt must not close reopened preview");
    assert!(h.frame().panels.requested_toolbar_stamp);

    let geom = layer_ui_kit::components::header::phone::phone_slider_geometry(&h.layout(), 0);
    let numeric = h.snap.controls.resolve_phone_slider(0).unwrap().field.numeric.clone();
    let mark_fill = crate::panel_ctx::resolve_slider_fill_and_text(&numeric, dragged_val).0;
    let mark_y = geom.travel_rect.max_y() - geom.travel_rect.height * mark_fill;
    h.apply([UiAction::SetToolSetting { id: "size".into(), value: 8.0 }]);
    let reopen2_d: Vec<_> = h.touch(26, PointerPhase::Down, [new_knob[0], geom.travel_rect.max_y() - 6.0], 2).into_ui_actions().collect();
    let reopen2_u: Vec<_> = h.touch(26, PointerPhase::Up, [new_knob[0], geom.travel_rect.max_y() - 6.0], 16).into_ui_actions().collect();
    h.apply(reopen2_d.into_iter().chain(reopen2_u));
    let _ = h.frame();
    let near_mark = [new_knob[0], mark_y + 6.0];
    let recall_d: Vec<_> = h.touch(27, PointerPhase::Down, near_mark, 2).into_ui_actions().collect();
    let recall_u: Vec<_> = h.touch(27, PointerPhase::Up, near_mark, 16).into_ui_actions().collect();
    h.apply(recall_d.into_iter().chain(recall_u));
    assert!((h.snap.brush.brush.diameter - dragged_val).abs() < 1e-2, "tap near tick on open phone rail recalls exact saved value");

    let _ = h.frame();
    let tree2 = h.host.build_accessibility_tree();
    let rm_bounds = tree2.nodes.iter()
        .find(|(_, node)| node.author_id() == Some("slider-bookmark"))
        .and_then(|(_, node)| node.bounds())
        .expect("minus bookmark button");
    let rm_pt = [(rm_bounds.x0 + rm_bounds.x1) as f32 * 0.5, (rm_bounds.y0 + rm_bounds.y1) as f32 * 0.5];
    let rm_d: Vec<_> = h.touch(28, PointerPhase::Down, rm_pt, 2).into_ui_actions().collect();
    let rm_u: Vec<_> = h.touch(28, PointerPhase::Up, rm_pt, 16).into_ui_actions().collect();
    h.apply(rm_d.into_iter().chain(rm_u));
    let marks_after = h.snap.settings.settings.slider_bookmarks.get(&key)
        .map_or(&[][..], |m| m.values(&layer_ui::ToolbarNumericBinding::BrushSize));
    assert!(marks_after.is_empty(), "tapping - removes saved point");
}

#[test]
fn steer37_phone_hidden_rail_opens_for_all_inputs_and_open_rail_double_tap_anywhere_resets() {
    use ctk::{DisplayDensity, WindowChromeState};

    let default_size = {
        let mut ref_h = PhoneHarness::new(Platform::Android, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
        ref_h.apply([UiAction::ResetToolSetting { id: "size".into() }]);
        ref_h.snap.brush.brush.diameter
    };

    for (src_name, s1, s2, s3) in [
        ("touch", PointerSource::Touch { id: 31 }, PointerSource::Touch { id: 32 }, PointerSource::Touch { id: 33 }),
        ("pen", PointerSource::Pen { tool_id: 7 }, PointerSource::Pen { tool_id: 7 }, PointerSource::Pen { tool_id: 7 }),
        ("mouse", PointerSource::Mouse { button: MouseButton::Primary }, PointerSource::Mouse { button: MouseButton::Primary }, PointerSource::Mouse { button: MouseButton::Primary }),
    ] {
        let mut h = PhoneHarness::new(Platform::Android, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
        h.host.set_window_chrome(
            WindowChromeState::from_flags(false, false, Default::default(), Default::default())
                .with_display_density(DisplayDensity::default()),
        );
        h.apply([UiAction::SetToolSetting { id: "size".into(), value: 84.0 }]);
        let track = h.part_rect(PhonePart::SliderTrack(0)).expect("size track");
        let geom = layer_ui_kit::components::header::phone::phone_slider_geometry(&h.layout(), 0);
        let far_pt = [track.x + track.width * 0.5, geom.travel_rect.y + 10.0];

        h.now += 2 * MS;
        let d1: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(s1, PointerPhase::Down, far_pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.now += 16 * MS;
        let u1: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(s1, PointerPhase::Up, far_pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.apply(d1.into_iter().chain(u1));
        assert!(
            h.snap.brush.brush.diameter > 200.0,
            "{src_name}: first press on hidden portrait rail opens it and moves the knob there (got {})",
            h.snap.brush.brush.diameter,
        );
        assert!(h.frame().panels.requested_toolbar_stamp, "{src_name}: hidden rail tap opens preview");

        h.now += 80 * MS;
        let d2: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(s2, PointerPhase::Down, far_pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.now += 16 * MS;
        let u2: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(s2, PointerPhase::Up, far_pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.apply(d2.into_iter().chain(u2));
        assert!(
            (h.snap.brush.brush.diameter - default_size).abs() > 10.0 && h.snap.brush.brush.diameter > 200.0,
            "{src_name}: second tap after hidden reveal is an ordinary tap that moves knob, not reset (got {})",
            h.snap.brush.brush.diameter,
        );
        let _ = h.frame();

        h.now += 80 * MS;
        let d3: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(s3, PointerPhase::Down, far_pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.now += 16 * MS;
        let u3: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(s3, PointerPhase::Up, far_pt, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.apply(d3.into_iter().chain(u3));
        assert!(
            (h.snap.brush.brush.diameter - default_size).abs() < 1e-2,
            "{src_name}: double-tap away from knob on open rail must reset to default {default_size} (got {})",
            h.snap.brush.brush.diameter,
        );
        assert!(!h.frame().panels.requested_toolbar_stamp, "{src_name}: reset closes preview");
    }

    let mut h = PhoneHarness::new(Platform::Android, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
    h.host.set_window_chrome(
        WindowChromeState::from_flags(false, false, Default::default(), Default::default())
            .with_display_density(DisplayDensity::default()),
    );
    h.apply([UiAction::SetToolSetting { id: "size".into(), value: 84.0 }]);
    let knob = PhoneHarness::center(h.part_rect(PhonePart::Slider(0)).expect("size knob"));
    let box_21px = [knob[0], knob[1] - 21.0];
    let d: Vec<_> = h.touch(35, PointerPhase::Down, box_21px, 2).into_ui_actions().collect();
    let u: Vec<_> = h.touch(35, PointerPhase::Up, box_21px, 16).into_ui_actions().collect();
    h.apply(d.into_iter().chain(u));
    assert!(
        (h.snap.brush.brush.diameter - 84.0).abs() > 1e-2,
        "hidden portrait rail press 21 px from knob at 96 ppi is outside its 5 mm zone, so it moves the knob (got {})",
        h.snap.brush.brush.diameter,
    );

    let mut hold_h = PhoneHarness::new(Platform::Android, [869.0, 411.0], 1.0, WorkspacePreset::Painter);
    hold_h.apply([UiAction::SetToolSetting { id: "size".into(), value: 84.0 }]);
    let knob = PhoneHarness::center(hold_h.part_rect(PhonePart::Slider(0)).expect("landscape knob"));
    let d1: Vec<_> = hold_h.touch(36, PointerPhase::Down, knob, 2).into_ui_actions().collect();
    let u1: Vec<_> = hold_h.touch(36, PointerPhase::Up, knob, 450).into_ui_actions().collect();
    hold_h.apply(d1.into_iter().chain(u1));
    let d2: Vec<_> = hold_h.touch(37, PointerPhase::Down, knob, 80).into_ui_actions().collect();
    let u2: Vec<_> = hold_h.touch(37, PointerPhase::Up, knob, 16).into_ui_actions().collect();
    hold_h.apply(d2.into_iter().chain(u2));
    assert!(
        (hold_h.snap.brush.brush.diameter - 84.0).abs() < 1e-2,
        "holding knob past hold_ns then quick press must NOT reset (got {})",
        hold_h.snap.brush.brush.diameter,
    );
}

#[test]
fn steer37_phone_slop_uses_policy_for_touch_and_pen_while_keeping_mouse_3px() {
    let mut h = PhoneHarness::new(Platform::Android, [869.0, 411.0], 1.0, WorkspacePreset::Painter);
    h.host.set_gesture_policy(ctk::GesturePolicy { slop: 12.0, ..ctk::GesturePolicy::logical(1.0) });
    h.apply([UiAction::SetToolSetting { id: "size".into(), value: 40.0 }]);
    let knob = PhoneHarness::center(h.part_rect(PhonePart::Slider(0)).expect("landscape knob"));

    let d: Vec<_> = h.touch(41, PointerPhase::Down, knob, 2).into_ui_actions().collect();
    let wobble: Vec<_> = h.touch(41, PointerPhase::Move, [knob[0], knob[1] - 6.0], 16).into_ui_actions().collect();
    let u: Vec<_> = h.touch(41, PointerPhase::Up, [knob[0], knob[1] - 6.0], 16).into_ui_actions().collect();
    h.apply(d.into_iter().chain(wobble).chain(u));
    assert!(
        (h.snap.brush.brush.diameter - 40.0).abs() < 1e-2,
        "6 px finger wobble under 12 px policy slop must stay a tap (got {})",
        h.snap.brush.brush.diameter,
    );
    assert!(h.frame().panels.requested_toolbar_stamp, "sub-slop finger wobble keeps preview open");

    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    h.now += 2 * MS;
    let md: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(mouse, PointerPhase::Down, knob, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
    h.now += 16 * MS;
    let mm: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(mouse, PointerPhase::Move, [knob[0], knob[1] - 4.0], h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
    h.now += 16 * MS;
    let mu: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(mouse, PointerPhase::Up, [knob[0], knob[1] - 4.0], h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
    h.apply(md.into_iter().chain(mm).chain(mu));
    assert!(!h.frame().panels.requested_toolbar_stamp, "mouse 4 px move exceeds 3 px mouse slop and closes on lift");
}

#[test]
fn steer37_phone_rollback_on_all_interruptions_and_android_back_zone_follows_optimistic_knob() {
    use ctk::text_edit::KEYSYM_ESCAPE;

    let mut h = PhoneHarness::new(Platform::Android, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
    h.set_insets(ctk::WindowInsets {
        system_gestures: ctk::EdgeInsets { left: 24.0, right: 24.0, ..Default::default() },
        system_bars_visible: true,
        ..Default::default()
    });
    h.apply([UiAction::SetToolSetting { id: "size".into(), value: 8.0 }]);
    let start_excl = h.host.system_gesture_exclusions();
    let knob = PhoneHarness::center(h.part_rect(PhonePart::Slider(0)).expect("size knob"));
    let _ = h.touch(51, PointerPhase::Down, knob, 2);
    let _ = h.touch(51, PointerPhase::Move, [knob[0], knob[1] - 120.0], 16);
    let live_excl = h.host.system_gesture_exclusions();
    assert_ne!(live_excl, start_excl, "Android Back exclusion rect must follow optimistic knob before snapshot ack");
    let cancel_acts: Vec<_> = h.touch(51, PointerPhase::Cancel, [knob[0], knob[1] - 120.0], 16).into_ui_actions().collect();
    h.apply(cancel_acts);
    assert!((h.snap.brush.brush.diameter - 8.0).abs() < 1e-2, "system Cancel rolls back diameter");
    assert!(!h.frame().panels.requested_toolbar_stamp, "system Cancel closes rail");

    let begin_drag = |h: &mut PhoneHarness, id: u64, start_size: f32| {
        h.apply([UiAction::SetToolSetting { id: "size".into(), value: start_size }]);
        let knob = PhoneHarness::center(h.part_rect(PhonePart::Slider(0)).expect("size knob"));
        let d: Vec<_> = h.touch(id, PointerPhase::Down, knob, 2).into_ui_actions().collect();
        let m: Vec<_> = h.touch(id, PointerPhase::Move, [knob[0], knob[1] - 60.0], 16).into_ui_actions().collect();
        h.apply(d.into_iter().chain(m));
        assert!(h.snap.brush.brush.diameter > start_size + 10.0);
        assert!(h.host.has_pointer_capture());
    };

    let mut h = PhoneHarness::new(Platform::Android, [411.0, 869.0], 1.0, WorkspacePreset::Illustrator);
    let initial_preset = h.snap.brush.brush.preset;
    begin_drag(&mut h, 60, 20.0);
    h.apply([UiAction::Invoke { command: CommandId::Eraser }]);
    assert!(!h.host.has_pointer_capture(), "tool change mid-drag must release rail capture");
    assert!(!h.frame().panels.requested_toolbar_stamp, "tool change mid-drag must close preview");
    h.apply([UiAction::SelectBrush { id: initial_preset }]);
    assert!(
        (h.snap.brush.brush.diameter - 20.0).abs() < 1e-2,
        "switching Brush -> Eraser mid-drag must roll back Brush's saved size to 20.0 (got {})",
        h.snap.brush.brush.diameter,
    );

    let other_preset = h.snap.brush.tool_panels.brush_sets.groups.iter()
        .chain(&h.snap.brush.tool_panels.brush_sets.subtools)
        .find_map(|item| match item.action {
            UiAction::SelectBrush { id } if id != initial_preset => Some(id),
            _ => None,
        });
    if let Some(other_id) = other_preset {
        begin_drag(&mut h, 59, 19.0);
        h.apply([UiAction::SelectBrush { id: other_id }]);
        assert!(!h.host.has_pointer_capture(), "brush preset change mid-drag releases capture");
        h.apply([UiAction::SelectBrush { id: initial_preset }]);
        assert!(
            (h.snap.brush.brush.diameter - 19.0).abs() < 1e-2,
            "switching brush preset mid-drag must roll back original preset size to 19.0 (got {})",
            h.snap.brush.brush.diameter,
        );
    }

    {
        let mut ws_h = PhoneHarness::new(Platform::Android, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
        let switcher = SwitcherFixture::new(Platform::Android, &[
            ("sketch", "Sketch", WorkspacePreset::Painter),
            ("paint", "Paint", WorkspacePreset::Illustrator),
        ]);
        switcher.activate(&mut ws_h, "sketch");
        begin_drag(&mut ws_h, 58, 21.0);
        ws_h.apply([UiAction::Phone {
            action: PhoneAction::BeginWorkspaceSwitch { target: "paint".into(), adoption_serial: None },
        }]);
        assert!(!ws_h.host.has_pointer_capture(), "workspace change mid-drag releases capture");
        assert!(!ws_h.frame().panels.requested_toolbar_stamp, "workspace change mid-drag closes preview");
        switcher.activate(&mut ws_h, "paint");
        switcher.activate(&mut ws_h, "sketch");
        assert!(
            (ws_h.snap.brush.brush.diameter - 21.0).abs() < 1e-2,
            "workspace switch mid-drag must roll back size to 21.0 (got {})",
            ws_h.snap.brush.brush.diameter,
        );
    }

    begin_drag(&mut h, 61, 22.0);
    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    assert!(!h.host.has_pointer_capture(), "opening phone menu mid-drag releases capture");
    assert!(
        (h.snap.brush.brush.diameter - 22.0).abs() < 1e-2,
        "opening phone menu mid-drag rolls back diameter to 22.0 (got {})",
        h.snap.brush.brush.diameter,
    );
    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);

    begin_drag(&mut h, 62, 24.0);
    let sheet_tile = h.snap.phone_bar.as_ref().unwrap().tiles.iter()
        .find(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::Panel { .. })))
        .map(|t| t.id)
        .expect("sheet tile");
    h.apply([UiAction::Phone { action: PhoneAction::ActivateTile { id: sheet_tile } }]);
    assert!(!h.host.has_pointer_capture(), "opening phone sheet mid-drag releases capture");
    assert!(
        (h.snap.brush.brush.diameter - 24.0).abs() < 1e-2,
        "opening phone sheet mid-drag rolls back diameter to 24.0 (got {})",
        h.snap.brush.brush.diameter,
    );
    h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);

    begin_drag(&mut h, 63, 26.0);
    let back_out = h.host.handle_back_gesture(BackGesture::Committed, h.now + 10 * MS);
    let back_acts: Vec<_> = back_out.into_ui_actions().collect();
    assert!(!back_acts.iter().any(|a| matches!(a, UiAction::Gallery { action: GalleryAction::OpenScreen })));
    h.apply(back_acts);
    assert!(!h.host.has_pointer_capture() && (h.snap.brush.brush.diameter - 26.0).abs() < 1e-2, "Back mid-drag rolls back");

    let knob = PhoneHarness::center(h.part_rect(PhonePart::Slider(0)).expect("size knob"));
    let td: Vec<_> = h.touch(64, PointerPhase::Down, knob, 2).into_ui_actions().collect();
    let tu: Vec<_> = h.touch(64, PointerPhase::Up, knob, 16).into_ui_actions().collect();
    h.apply(td.into_iter().chain(tu));
    assert!(h.frame().panels.requested_toolbar_stamp);
    let scrub_start = h.host.handle_back_gesture(BackGesture::Started, h.now + 5 * MS);
    assert!(!scrub_start.consumed, "Back Started while open rail shows must not scrub gallery");
    let back_idle = h.host.handle_back_gesture(BackGesture::Committed, h.now + 10 * MS);
    assert!(back_idle.consumed && !back_idle.ui_actions().any(|a| matches!(a, UiAction::Gallery { action: GalleryAction::OpenScreen })));
    assert!(!h.frame().panels.requested_toolbar_stamp, "Back on idle open rail closes it without going to gallery");

    begin_drag(&mut h, 65, 28.0);
    let esc_out = h.host.key_event(&KeyPress { keysym: KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() }, h.now + 10 * MS);
    let esc_acts: Vec<_> = esc_out.into_ui_actions().collect();
    h.apply(esc_acts);
    assert!(!h.host.has_pointer_capture() && (h.snap.brush.brush.diameter - 28.0).abs() < 1e-2, "Escape mid-drag rolls back");

    begin_drag(&mut h, 66, 30.0);
    let mut blur_out = crate::UiEventOutcome::default();
    h.host.dismiss_all_popups(&mut blur_out);
    let blur_acts: Vec<_> = blur_out.into_ui_actions().collect();
    h.apply(blur_acts);
    let _ = h.session.input(layer_ui::UiInput::Blur).unwrap();
    h.publish();
    assert!(!h.host.has_pointer_capture(), "blur releases rail capture");
    assert!((h.snap.brush.brush.diameter - 30.0).abs() < 1e-2, "blur rolls back held drag to 30.0 (got {})", h.snap.brush.brush.diameter);

    begin_drag(&mut h, 67, 32.0);
    h.viewport = [869.0, 411.0];
    let _ = h.session.set_viewport(h.viewport, h.viewport.map(|v| v as u32));
    h.publish();
    let _ = h.frame();
    assert!(!h.host.has_pointer_capture(), "rotation mid-drag releases capture");
    assert!((h.snap.brush.brush.diameter - 32.0).abs() < 1e-2, "rotation mid-drag rolls back to 32.0 (got {})", h.snap.brush.brush.diameter);
}

#[test]
fn steer37_landscape_preview_card_clears_sibling_rail_and_tapping_sibling_knob_switches_rail() {
    for (swapped, outer_idx, inner_idx) in [(false, 1usize, 0usize), (true, 0usize, 1usize)] {
        let mut h = PhoneHarness::new(Platform::Android, [869.0, 411.0], 1.0, WorkspacePreset::Painter);
        if swapped {
            h.apply([UiAction::Phone { action: PhoneAction::SwapSides }]);
        }
        let layout = h.layout();
        assert!(layout.landscape && layout.swapped == swapped);
        let outer_knob = PhoneHarness::center(h.part_rect(PhonePart::Slider(outer_idx)).expect("outer knob"));
        let inner_knob = PhoneHarness::center(h.part_rect(PhonePart::Slider(inner_idx)).expect("inner knob"));
        let inner_active = layer_ui_kit::bounds_to_rect(layout.slider_active_rect(inner_idx));

        let d1: Vec<_> = h.touch(71, PointerPhase::Down, outer_knob, 2).into_ui_actions().collect();
        let u1: Vec<_> = h.touch(71, PointerPhase::Up, outer_knob, 16).into_ui_actions().collect();
        h.apply(d1.into_iter().chain(u1));
        let outer_scene = h.frame();
        assert!(outer_scene.panels.requested_toolbar_stamp, "swapped={swapped}: outer rail tap opens preview");
        let outer_receipt = outer_scene.scene.hit_regions.1.expect("outer rail preview transient");
        assert!(
            outer_receipt.bounds.rect.intersect(inner_active).is_empty(),
            "swapped={swapped}: outer preview card {:?} must not intersect sibling active rail {inner_active:?}",
            outer_receipt.bounds.rect,
        );
        assert!(
            !outer_receipt.contains(inner_knob, outer_scene.scene.hit_regions.corner_curve()),
            "swapped={swapped}: sibling knob {inner_knob:?} must lie outside outer preview transient {:?}",
            outer_receipt.bounds.rect,
        );

        let d2: Vec<_> = h.touch(72, PointerPhase::Down, inner_knob, 2).into_ui_actions().collect();
        let u2: Vec<_> = h.touch(72, PointerPhase::Up, inner_knob, 16).into_ui_actions().collect();
        h.apply(d2.into_iter().chain(u2));
        let inner_scene = h.frame();
        let inner_receipt = inner_scene.scene.hit_regions.1.expect("inner rail preview transient");
        assert_ne!(
            inner_receipt.generation,
            outer_receipt.generation,
            "swapped={swapped}: tapping sibling knob while outer preview is open must switch to sibling rail",
        );
        assert!(
            inner_receipt.opener.contains(inner_knob),
            "swapped={swapped}: switched preview opener {:?} must belong to sibling knob {inner_knob:?}",
            inner_receipt.opener,
        );
    }
}

#[test]
fn a_reused_phone_drawer_keeps_asking_for_the_previews_it_shows() {
    use layer_ui::DrawerPicker;
    use crate::hit::{ComponentKey, DrawerId};
    fn keeps_asking<K: PartialEq + std::fmt::Debug>(h: &mut PhoneHarness, open: UiAction, journey: &str, requested: impl Fn(&crate::BuiltScene) -> Vec<K>) {
        h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
        h.apply([open]);
        let wanted = requested(&h.frame());
        assert!(!wanted.is_empty(), "{journey}: the drawer asks for previews");
        let (idle, builds) = crate::tests::capture_mounted_builds(|| h.frame());
        assert!(!builds.contains(&ComponentKey::Drawer(DrawerId::Phone)), "{journey}: an idle frame reuses the drawer: {builds:?}");
        assert_eq!(requested(&idle), wanted, "{journey}: a reused drawer keeps asking for the previews it shows");
    }
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    keeps_asking(&mut h, UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }, "Filters",
        |built| built.panels.requested_filter_previews.clone());
    keeps_asking(&mut h, UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }, "Layers",
        |built| built.panels.requested_thumbnails.clone());
}

#[test]
fn phone_preferences_stays_reachable_by_finger_when_controls_ignore_fingers() {
    let mut h = PhoneHarness::new(Platform::Ios, [390.0, 844.0], 2.0, WorkspacePreset::Illustrator);
    h.apply([UiAction::Preferences {
        action: layer_ui::PreferenceAction::Edit {
            id: layer_ui::PreferenceId::IgnoreFingersOnControls,
            value: layer_ui::PreferenceValue::Bool(true),
        },
    }]);
    Arc::make_mut(&mut Arc::make_mut(&mut h.snap).settings).settings.pen_seen = true;
    h.host.update_snapshot(h.snap.clone(), h.now);
    let _ = h.frame();

    let bar = h.snap.phone_bar.as_deref().expect("phone bar").clone();
    let other_tile = bar.tiles.iter().find(|t| t.kind != PhoneTileKind::Menu && t.enabled).expect("non-menu tile").id;
    let menu_tile = bar.tiles.iter().find(|t| t.kind == PhoneTileKind::Menu).expect("menu tile").id;
    let other_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(other_tile)).expect("other tile rect"));
    let menu_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(menu_tile)).expect("menu tile rect"));

    let tap_ignored = |h: &mut PhoneHarness, pt: [f32; 2]| {
        let src = ctk::PointerSource::Touch { id: 77 };
        let palm = ctk::PalmTouch { pen_recent: false, controls_ignored: true };
        let t = h.now;
        h.now += 20_000_000;
        let d = h.host.dispatch_pointer(ctk::PointerEvent::from_source(src, ctk::PointerPhase::Down, pt, h.viewport, t).with_device_ns(t).with_palm(palm));
        let u = h.host.dispatch_pointer(ctk::PointerEvent::from_source(src, ctk::PointerPhase::Up, pt, h.viewport, t + 10_000_000).with_device_ns(t + 10_000_000).with_palm(palm));
        d.into_ui_actions().chain(u.into_ui_actions()).collect::<Vec<_>>()
    };

    let blocked = tap_ignored(&mut h, other_pt);
    assert!(blocked.is_empty(), "non-menu phone tile must be blocked when controls ignore fingers");

    let open_actions = tap_ignored(&mut h, menu_pt);
    assert!(!open_actions.is_empty(), "phone Menu tile must stay reachable by finger");
    h.apply(open_actions);
    Arc::make_mut(&mut Arc::make_mut(&mut h.snap).settings).settings.pen_seen = true;
    h.host.update_snapshot(h.snap.clone(), h.now);
    let _ = h.frame();
    assert!(h.snap.layout.phone.menu);

    let view = h.snap.phone_menu.as_deref().expect("open phone menu").clone();
    let root = h.snap.layout.phone.menu_navigation.current();
    let page = view.pages.iter().find(|p| p.id == root).expect("root menu page");
    let mut pref_pos = None;
    let mut blocked_pos = None;
    for (si, section) in page.sections.iter().enumerate() {
        for (ri, row) in section.iter().enumerate() {
            let pos = [si, ri];
            if super::menu_part_reaches_preferences(&h.snap, &root, PhoneMenuPart::Row(pos)) {
                pref_pos.get_or_insert(pos);
            } else if row.enabled {
                blocked_pos.get_or_insert(pos);
            }
        }
    }
    if let Some(pos) = blocked_pos
        && let Some(rect) = h.menu_part_rect(PhoneMenuPart::Row(pos))
    {
        let out = tap_ignored(&mut h, PhoneHarness::center(rect));
        assert!(out.is_empty(), "non-Preferences phone menu row must be blocked");
    }
    let pref_row = pref_pos.expect("phone menu row reaching Preferences");
    let pref_rect = h.menu_part_rect(PhoneMenuPart::Row(pref_row)).expect("Preferences path rect");
    let out = tap_ignored(&mut h, PhoneHarness::center(pref_rect));
    assert!(!out.is_empty(), "phone menu path to Preferences must stay reachable by finger");
}

#[test]
fn phone_zen_capy_tile_stays_reachable_by_finger_when_controls_ignore_fingers() {
    let mut h = PhoneHarness::new(Platform::Ios, [390.0, 844.0], 2.0, WorkspacePreset::Illustrator);
    h.apply([UiAction::Preferences {
        action: layer_ui::PreferenceAction::Edit {
            id: layer_ui::PreferenceId::IgnoreFingersOnControls,
            value: layer_ui::PreferenceValue::Bool(true),
        },
    }]);
    Arc::make_mut(&mut Arc::make_mut(&mut h.snap).settings).settings.pen_seen = true;
    h.host.update_snapshot(h.snap.clone(), h.now);
    let _ = h.frame();

    let bar = h.snap.phone_bar.as_deref().expect("phone bar").clone();
    let capy_tile = bar.tiles.iter().find(|t| t.kind == PhoneTileKind::Capy).expect("phone Capy tile").id;
    let capy_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(capy_tile)).expect("Capy tile rect"));
    let pen = ctk::PointerSource::Pen { tool_id: 7 };
    let d = h.host.dispatch_pointer(ctk::PointerEvent::from_source(pen, ctk::PointerPhase::Down, capy_pt, h.viewport, h.now).with_device_ns(h.now));
    let u = h.host.dispatch_pointer(ctk::PointerEvent::from_source(pen, ctk::PointerPhase::Up, capy_pt, h.viewport, h.now + 10_000_000).with_device_ns(h.now + 10_000_000));
    h.apply(d.into_ui_actions().chain(u.into_ui_actions()));
    Arc::make_mut(&mut Arc::make_mut(&mut h.snap).settings).settings.pen_seen = true;
    h.now += ctk::PEN_RECENT_NS + 100_000_000;
    h.host.update_snapshot(h.snap.clone(), h.now);
    let _ = h.frame();
    assert!(h.snap.layout.phone.hidden, "pen tap on Capy tile enters Zen");

    let zen_capy_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(capy_tile)).expect("visible Zen Capy tile"));
    let src = ctk::PointerSource::Touch { id: 78 };
    let palm = ctk::PalmTouch { pen_recent: false, controls_ignored: true };
    let t = h.now;
    let d = h.host.dispatch_pointer(ctk::PointerEvent::from_source(src, ctk::PointerPhase::Down, zen_capy_pt, h.viewport, t).with_device_ns(t).with_palm(palm));
    let u = h.host.dispatch_pointer(ctk::PointerEvent::from_source(src, ctk::PointerPhase::Up, zen_capy_pt, h.viewport, t + 10_000_000).with_device_ns(t + 10_000_000).with_palm(palm));
    let exit: Vec<_> = d.into_ui_actions().chain(u.into_ui_actions()).collect();
    assert!(!exit.is_empty(), "in phone Zen mode, finger tap on visible Capy tile must exit Zen so Preferences stays reachable");
}

#[test]
fn phone_brush_settings_sheet_header_holds_reset_and_edit_brush_at_the_right_with_no_footer() {
    let a11y_rect = |host: &mut WorkspaceHost, author: &str| {
        let tree = host.build_accessibility_tree();
        tree.nodes.into_iter().find(|(_, n)| n.author_id() == Some(author)).and_then(|(_, n)| {
            n.bounds().map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
        })
    };
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    let _ = h.frame();
    let shown = |snap: &UiSnapshot| snap.bar_view(CanvasBarSlot::Settings).unwrap()
        .entries.iter().filter(|e| e.visible && e.item.is_some()).map(|e| e.id.clone()).collect::<Vec<_>>();
    let bar = h.snap.bar_view(CanvasBarSlot::Settings).unwrap();
    let (key, title) = (bar.key.as_deref().unwrap().to_owned(), bar.label.as_deref().unwrap().to_owned());
    assert!(key.starts_with("brush/"));
    let before = shown(&h.snap);
    let more = a11y_rect(&mut h.host, "settings-bar-more").expect("settings-bar-more");
    let acts = h.tap(PhoneHarness::center(more));
    h.apply(acts);
    h.now += 1_000 * MS;
    let built = h.frame();
    assert_eq!(h.snap.active_phone_sheet, Some(layer_ui::PhoneSheetKind::SettingsBar));
    let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
    let title_r = built.scene.display_list.commands.iter().find_map(|c| match c {
        DrawCmd::TextRun(run) if run.text.as_ref() == title => Some(run.rect),
        _ => None,
    }).expect("title");
    let reset_r = a11y_rect(&mut h.host, "settings-bar-reset").expect("Reset in the sheet");
    let edit_r = a11y_rect(&mut h.host, "settings-bar-edit-brush").expect("Edit Brush in the sheet");
    let first = h.snap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter()
        .find(|e| e.visible && e.item.is_some()).map(|e| e.id.clone()).unwrap();
    let eye_r = a11y_rect(&mut h.host, &format!("settings-bar-eye-{first}")).expect("eye toggle");
    assert!(title_r.x < reset_r.x && title_r.max_x() <= reset_r.x, "title {title_r:?} left of Reset {reset_r:?}");
    assert!(reset_r.max_x() <= edit_r.x && edit_r.max_x() <= sheet.max_x() && sheet.max_x() - edit_r.max_x() < 24.0, "Reset {reset_r:?} then Edit Brush {edit_r:?} at the right of {sheet:?}");
    assert!((reset_r.y + reset_r.height * 0.5 - edit_r.y - edit_r.height * 0.5).abs() < 0.5 && edit_r.max_y() <= eye_r.y, "both in the header above {eye_r:?}");
    for r in [reset_r, edit_r] { assert!(r.width >= 44.0 && r.height >= 44.0, "touch target {r:?}"); }

    let eye = h.tap(PhoneHarness::center(eye_r));
    h.apply(eye);
    let _ = h.frame();
    assert!(h.session.state().workspace.layout.bar_settings.contains_key(&key));
    assert_ne!(shown(&h.snap), before);
    let reset_r = a11y_rect(&mut h.host, "settings-bar-reset").expect("Reset in the sheet");
    let acts = h.tap(PhoneHarness::center(reset_r));
    h.apply(acts);
    let _ = h.frame();
    assert!(!h.session.state().workspace.layout.bar_settings.contains_key(&key));
    assert_eq!(shown(&h.snap), before);
}

#[test]
fn phone_layers_drawer_uses_medium_scale_in_portrait_narrow_and_landscape() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use crate::hit::{ComponentKey, DrawerId, PanelSlot};
    use crate::panels::PanelPart;
    use layer_ui::{ColorPanelLayout, LayerAction, PhoneDrawerAnchor, PhoneSheetKind};
    use layer_ui_kit::components::form::FormTarget;
    use layer_ui_kit::components::layer_row::BubbleCardLayout;
    use layer_ui_kit::components::panel_layout::LayerPanelLayout;

    let scale = PhoneLayout::drawer_scale();
    let expected_metrics = layer_ui_kit::CAPY_METRICS.for_drawer(scale);
    assert_eq!(scale.layer_row_height(), 48.0);
    assert_eq!(scale.layer_thumb_size(), 40.0);
    assert_eq!(scale.layer_action_button(), 35.0);
    assert_eq!(scale.layer_disclosure_footer_height(), 65.0);

    let author_bounds = |h: &PhoneHarness, author: &str| -> ctk_scene::Rect {
        let tree = h.host.build_accessibility_tree();
        let b = tree
            .nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some(author))
            .and_then(|(_, n)| n.bounds())
            .unwrap_or_else(|| panic!("missing a11y node {author:?}"));
        ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32)
    };

    let assert_no_horizontal_overflow = |h: &PhoneHarness, content: ctk_scene::Rect, label: &str| {
        let layout = h.host.latest_layout();
        for (rect, _, owner, _) in layout.hits.iter_entries() {
            if matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::Phone), Panel::Layers | Panel::Properties)) {
                assert!(
                    rect.x >= content.x - 0.5 && rect.max_x() <= content.max_x() + 0.5,
                    "{label}: hit rect {rect:?} overflows sheet content {content:?}",
                );
            }
        }
        let tree = h.host.build_accessibility_tree();
        for (_, node) in &tree.nodes {
            let Some(author) = node.author_id() else { continue };
            if !(author.starts_with("layer-") || author.starts_with("property-")) {
                continue;
            }
            let Some(b) = node.bounds() else { continue };
            let r = ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32);
            assert!(
                r.x >= content.x - 0.5 && r.max_x() <= content.max_x() + 0.5,
                "{label}: a11y node {author:?} rect {r:?} overflows sheet content {content:?}",
            );
        }
    };

    let verify_layers_sheet = |h: &mut PhoneHarness, label: &str, expect_fitted: bool| {
        h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]);
        let built = h.frame();
        let phone = h.layout();
        let sheet_body = h
            .workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: DrawerId::Phone, .. }))
            .unwrap_or_else(|| panic!("{label}: missing phone DrawerBody"));
        let sheet_layout = phone.sheet_layout(false);
        let content = ctk_scene::Rect::new(
            sheet_body.x + sheet_layout.content_padding[0],
            sheet_body.y + sheet_layout.content_padding[1],
            (sheet_body.width - sheet_layout.content_padding[0] - sheet_layout.content_padding[2]).max(1.0),
            (sheet_body.height - sheet_layout.content_padding[1] - sheet_layout.content_padding[3]).max(1.0),
        );
        let expected_fit = expected_metrics.fit_layer_row_width(content.width);
        let expected_thumb = expected_fit.drawer.layer_thumb_size;
        if expect_fitted {
            assert!(expected_thumb < 40.0 && expected_thumb > 30.0, "{label}: expected fitted thumb in (30, 40), got {expected_thumb}");
        } else {
            assert_eq!(expected_thumb, 40.0, "{label}: expected full Medium 40 px thumb");
        }

        let layer = h.snap.document.layers[0].clone();
        let row_r = author_bounds(h, &format!("layer-row-{}", layer.id));
        let eye_r = author_bounds(h, &format!("layer-{}-visibility", layer.id));
        let sel_r = author_bounds(h, &format!("layer-{}-selection", layer.id));
        let thumb_r = author_bounds(h, &format!("layer-{}-content", layer.id));
        let name_r = author_bounds(h, &format!("layer-{}-name", layer.id));
        assert_eq!(row_r.height, 48.0, "{label}: row height must be 48 px");
        assert!((row_r.width - content.width).abs() <= 1.0, "{label}: row width {} vs {}", row_r.width, content.width);
        assert_eq!(thumb_r.width, expected_thumb, "{label}: thumb width");
        assert_eq!(thumb_r.height, expected_thumb, "{label}: thumb height");
        assert!(eye_r.max_x() <= sel_r.x + 0.5, "{label}: eye overlaps sel");
        assert!(sel_r.max_x() <= thumb_r.x + 0.5, "{label}: sel overlaps thumb");
        assert!(name_r.width >= layer_ui_kit::metrics::layers::LABEL_MIN_WIDTH - 0.5, "{label}: label too narrow: {}", name_r.width);
        if layer.has_mask {
            let link_r = author_bounds(h, &format!("layer-{}-link", layer.id));
            let mask_r = author_bounds(h, &format!("layer-{}-mask", layer.id));
            assert_eq!(mask_r.width, expected_thumb, "{label}: mask thumb width");
            assert!(thumb_r.max_x() <= link_r.x + 0.5 && link_r.max_x() <= mask_r.x + 0.5 && mask_r.max_x() <= name_r.x + 0.5, "{label}: mask slots overlap");
        } else {
            assert!(thumb_r.max_x() <= name_r.x + 0.5, "{label}: thumb overlaps name");
        }
        if layer.locked || layer.alpha_locked {
            let lock_r = author_bounds(h, &format!("layer-{}-lock", layer.id));
            assert!(name_r.max_x() <= lock_r.x + 0.5 && lock_r.max_x() <= content.max_x() + 0.5, "{label}: lock badge overlaps or overflows");
            assert!(
                built.scene.display_list.commands.iter().any(|c| matches!(
                    c,
                    DrawCmd::Icon { icon, rect, .. }
                    if (icon.as_str() == "layer-lock-symbolic" || icon.as_str() == "layer-alpha-lock-symbolic")
                        && (rect.width - expected_fit.icon.chevron).abs() < 0.05
                )),
                "{label}: row lock icon must scale to {}",
                expected_fit.icon.chevron,
            );
        }
        assert!(
            built.scene.display_list.commands.iter().any(|c| matches!(
                c,
                DrawCmd::Icon { icon, rect, .. }
                if icon.as_str() == "layer-eye-symbolic" && (rect.width - expected_fit.icon.md).abs() < 0.05
            )),
            "{label}: row eye icon must scale to {}",
            expected_fit.icon.md,
        );

        let blend_r = author_bounds(h, "layer-blend");
        let opacity_r = author_bounds(h, "layer-opacity-slider");
        assert_eq!(blend_r.height, scale.layer_action_button(), "{label}: blend height");
        assert_eq!(opacity_r.height, scale.layer_action_button(), "{label}: opacity slider height");
        assert!(blend_r.max_x() <= opacity_r.x + 0.5, "{label}: blend overlaps opacity");
        let mut prev_toggle_max_x = content.x;
        for author in ["layer-alpha-lock", "layer-edit-lock", "layer-attachment", "layer-reference"] {
            let r = author_bounds(h, author);
            assert_eq!(r.height, scale.layer_action_button(), "{label}: {author} height");
            assert_eq!(r.width, scale.layer_action_button(), "{label}: {author} width");
            assert!(r.x >= prev_toggle_max_x - 0.5, "{label}: {author} overlaps previous toggle");
            prev_toggle_max_x = r.max_x();
        }

        let new_r = author_bounds(h, "layer-new");
        let del_r = author_bounds(h, "layer-delete");
        let more_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
                (panel == Panel::Layers && matches!(p, PanelPart::LayerFooterMore { .. })).then_some(*r)
            }).flatten()
        }).unwrap_or_else(|| panic!("{label}: missing Layers footer More button"));
        assert_eq!(new_r.height, scale.layer_action_button(), "{label}: footer new button height");
        assert_eq!(del_r.height, scale.layer_action_button(), "{label}: footer delete button height");
        assert_eq!(more_r.height, scale.layer_action_button(), "{label}: footer More button height");
        let mut footer_btns: Vec<ctk_scene::Rect> = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
                let is_footer = panel == Panel::Layers
                    && (r.y - more_r.y).abs() <= 1.0
                    && matches!(p, PanelPart::Action { .. } | PanelPart::Menu { .. } | PanelPart::LocalButton { .. } | PanelPart::LayerFooterMore { .. });
                is_footer.then_some(*r)
            }).flatten()
        }).collect();
        footer_btns.sort_by(|a, b| a.x.total_cmp(&b.x));
        for pair in footer_btns.windows(2) {
            assert!(pair[0].max_x() <= pair[1].x + 0.5, "{label}: footer buttons overlap: {:?} vs {:?}", pair[0], pair[1]);
        }

        let disc_r = author_bounds(h, "layer-properties-disclosure");
        assert_eq!(disc_r.height, scale.layer_disclosure_footer_height() - 1.0, "{label}: disclosure height");
        assert!(
            built.scene.display_list.commands.iter().any(|c| matches!(
                c,
                DrawCmd::Icon { icon, rect, .. }
                if icon.as_str() == "layer-more-small-symbolic" && (rect.width - scale.icon_size()).abs() < 0.05
            )),
            "{label}: footer icon must scale to {}",
            scale.icon_size(),
        );
        assert!(
            built.scene.display_list.commands.iter().any(|c| matches!(
                c,
                DrawCmd::Icon { icon, rect, .. }
                if icon.as_str() == "layer-properties-symbolic" && (rect.width - scale.icon_size()).abs() < 0.05
            )),
            "{label}: disclosure icon must scale to {}",
            scale.icon_size(),
        );
        assert_no_horizontal_overflow(h, content, label);

        let disc_actions = h.tap(PhoneHarness::center(disc_r));
        h.apply(disc_actions);
        let _ = h.frame();
        assert_eq!(h.snap.customization.drawer.as_ref().and_then(|d| d.layer_properties), Some(true), "{label}: disclosure opens properties");
        let props_disc_r = author_bounds(h, "layer-properties-disclosure");
        assert_eq!(props_disc_r.height, scale.layer_disclosure_footer_height() - 1.0, "{label}: properties return disclosure height");
        assert_no_horizontal_overflow(h, content, &format!("{label}/properties"));
        let back_actions = h.tap(PhoneHarness::center(props_disc_r));
        h.apply(back_actions);
        let _ = h.frame();
        assert_eq!(h.snap.customization.drawer.as_ref().and_then(|d| d.layer_properties), Some(false), "{label}: disclosure returns to layers");
    };

    for dark in [false, true] {
        let mut h411 = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
        h411.dark = dark;
        let first_id = h411.snap.document.layers[0].id;
        h411.apply([UiAction::Layer { action: LayerAction::AlphaLock { id: first_id, value: true } }]);
        verify_layers_sheet(&mut h411, &format!("portrait-411 dark={dark}"), false);

        let phone = h411.layout();
        let base = phone.sheet_layout(false);
        let presented_rows = h411.snap.document.layer_tools.presented_rows(&h411.snap.document.layers);
        let expected_layers_h = LayerPanelLayout::measure(presented_rows, false, &expected_metrics).0
            + BubbleCardLayout::disclosure_footer_height(
                base.open.width,
                true,
                false,
                &h411.snap.document.layer_properties.disclosure,
                &expected_metrics,
            );
        let (_, natural_short) = super::phone_drawer_natural_extent(&phone, &h411.snap, false).expect("short Layers natural extent");
        assert!((natural_short - expected_layers_h.ceil()).abs() <= 1.0, "portrait-411 dark={dark}: natural {natural_short} vs {expected_layers_h}");
        let short_body = h411
            .workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: DrawerId::Phone, .. }))
            .expect("short Layers body");
        assert!((short_body.height - natural_short).abs() <= 2.0, "portrait-411 dark={dark}: short sheet height {} vs {natural_short}", short_body.height);
        let short_policy = phone.sheet_policy(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet), Some(natural_short), false);
        assert_eq!(short_policy.stops.len(), 2, "portrait-411 dark={dark}: short Layers merges to 2 stops");

        for _ in 0..4 {
            h411.apply([UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }]);
        }
        let _ = h411.frame();
        let (_, natural_tall) = super::phone_drawer_natural_extent(&phone, &h411.snap, false).expect("5-layer natural extent");
        assert!(natural_tall > base.open.height, "portrait-411 dark={dark}: 5 Medium rows ({natural_tall}) must exceed normal open ({})", base.open.height);
        let tall_policy = phone.sheet_policy(PhoneSheetKind::Drawer(PhoneDrawerAnchor::Sheet), Some(natural_tall), false);
        assert_eq!(tall_policy.stops, base.stops, "portrait-411 dark={dark}: 5 Medium rows must use 3-stop sheet");
        assert_eq!(tall_policy.stops.len(), 3);

        let mut h360 = PhoneHarness::new(Platform::Android, [360.0, 780.0], 1.0, WorkspacePreset::Painter);
        h360.dark = dark;
        let id360 = h360.snap.document.layers[0].id;
        h360.apply([
            UiAction::Layer { action: LayerAction::AddMask { id: id360, replace: false } },
            UiAction::Layer { action: LayerAction::AlphaLock { id: id360, value: true } },
        ]);
        verify_layers_sheet(&mut h360, &format!("portrait-360 dark={dark}"), true);

        let mut hland = PhoneHarness::new(Platform::Android, [891.0, 411.0], 1.0, WorkspacePreset::Painter);
        hland.dark = dark;
        let id_land = hland.snap.document.layers[0].id;
        hland.apply([UiAction::Layer { action: LayerAction::AlphaLock { id: id_land, value: true } }]);
        assert!(hland.layout().landscape);
        verify_layers_sheet(&mut hland, &format!("landscape-891x411 dark={dark}"), false);

        let mut hland_narrow = PhoneHarness::new(Platform::Ios, [844.0, 390.0], 1.0, WorkspacePreset::Painter);
        hland_narrow.dark = dark;
        hland_narrow.set_insets(ctk::WindowInsets {
            safe_area: ctk::EdgeInsets { left: 59.0, top: 0.0, right: 59.0, bottom: 21.0 },
            corners: ctk::CornerRadii { top_left: 55.0, top_right: 55.0, bottom_right: 55.0, bottom_left: 55.0 },
            ..Default::default()
        });
        let id_ln = hland_narrow.snap.document.layers[0].id;
        hland_narrow.apply([
            UiAction::Layer { action: LayerAction::AddMask { id: id_ln, replace: false } },
            UiAction::Layer { action: LayerAction::AlphaLock { id: id_ln, value: true } },
        ]);
        verify_layers_sheet(&mut hland_narrow, &format!("landscape-844x390-safe dark={dark}"), true);
    }

    let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
    h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
    let _ = h.frame();
    let sheet_open = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
    let phone_sheet_m = layer_ui_kit::CAPY_METRICS.for_phone_sheet();
    let expected_wheel = ColorPanelLayout::new(sheet_open.width - 2.0 * phone_sheet_m.drawer.padding).unwrap().wheel[2];
    let wheel_d = h.host.latest_layout().hits.iter().find_map(|(_, hit)| {
        h.host.latest_layout().parts.with_panel(*hit, |panel, part| match part {
            PanelPart::ColorWheelStage { wheel, .. } if panel == Panel::Color => Some(wheel.width),
            _ => None,
        }).flatten()
    }).expect("Color wheel");
    assert!((wheel_d - expected_wheel).abs() <= 1.0, "Color wheel size changed: {wheel_d} vs {expected_wheel}");

    h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Palettes } }]);
    let _ = h.frame();
    let chooser_r = author_bounds(&h, "palette-chooser");
    assert_eq!(chooser_r.height, 26.0, "Palettes chooser height must stay unscaled at 26 px");
    let swatch = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
            (panel == Panel::Palettes && matches!(p, PanelPart::PaletteSwatch { .. })).then_some(*r)
        }).flatten()
    }).expect("Palettes swatch");
    let pal_w = sheet_open.width - 2.0 * (phone_sheet_m.drawer.padding - phone_sheet_m.spacing.panel_inset).max(0.0);
    let pal_grid = layer_ui_kit::components::charts::PalettePanelRects::grid(pal_w, &phone_sheet_m);
    assert!((swatch.width - (pal_grid.pitch - pal_grid.gap) as f32).abs() <= 1.5, "Palettes swatch size changed");

    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    let _ = h.frame();
    let menu_row = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
        h.host.latest_layout().parts.phone_menu(*hit)
            .filter(|p| matches!(p, PhoneMenuPart::Row(_)))
            .map(|_| *r)
    }).min_by(|a, b| a.y.total_cmp(&b.y)).expect("Menu row");
    assert_eq!(menu_row.height, 32.0, "Menu row height must stay unscaled at 32 px");

    h.apply([UiAction::Invoke { command: CommandId::EditBrush }]);
    let built_bs = h.frame();
    let bs_undo = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        h.host.latest_layout().parts.form_part(*hit)
            .filter(|p| p.item == DialogItem::Brush(BrushItem::Undo) && p.target == FormTarget::Activate)
            .map(|_| *r)
    }).expect("BrushSettings Undo");
    assert_eq!(bs_undo.height, 44.0, "BrushSettings header button uses Medium 44 px hit target");
    let bs_sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(true).open);
    let pad_rect = built_bs.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
        DrawCmd::QuadSdf { rect, .. } if (rect.width - (bs_sheet.width - 22.0)).abs() <= 1.5 && rect.height >= 50.0 && rect.height <= 80.0 => Some(rect),
        _ => None,
    }).expect("BrushSettings preview pad");
    assert_eq!(pad_rect.height, PhoneLayout::drawer_scale().brush_preview_height(), "BrushSettings preview pad uses Medium height");
}

#[test]
fn phone_layers_properties_opacity_slider_keeps_label_above_track() {
    use crate::hit::DrawerId;

    let metrics = layer_ui_kit::CAPY_METRICS.for_drawer(PhoneLayout::drawer_scale());
    let cases = [
        ("portrait-411", Platform::Android, [411.0, 891.0], ctk::WindowInsets::default()),
        ("portrait-360", Platform::Android, [360.0, 780.0], ctk::WindowInsets::default()),
        ("landscape-891", Platform::Android, [891.0, 411.0], ctk::WindowInsets::default()),
        (
            "landscape-844-safe",
            Platform::Ios,
            [844.0, 390.0],
            ctk::WindowInsets {
                safe_area: ctk::EdgeInsets { left: 59.0, top: 0.0, right: 59.0, bottom: 21.0 },
                corners: ctk::CornerRadii { top_left: 55.0, top_right: 55.0, bottom_right: 55.0, bottom_left: 55.0 },
                ..Default::default()
            },
        ),
    ];

    for (name, platform, viewport, insets) in cases {
        for dark in [false, true] {
            let label = format!("{name} dark={dark}");
            let mut h = PhoneHarness::new(platform, viewport, 1.0, WorkspacePreset::Painter);
            h.dark = dark;
            h.set_insets(insets);
            h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]);
            let _ = h.frame();
            let disc = h
                .host
                .build_accessibility_tree()
                .nodes
                .into_iter()
                .find(|(_, n)| n.author_id() == Some("layer-properties-disclosure"))
                .and_then(|(_, n)| n.bounds())
                .map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
                .expect("layer-properties-disclosure");
            let actions = h.tap(PhoneHarness::center(disc));
            h.apply(actions);
            let built = h.frame();
            assert_eq!(h.snap.customization.drawer.as_ref().and_then(|d| d.layer_properties), Some(true), "{label}");
            let sheet_body = h
                .workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: DrawerId::Phone, .. }))
                .unwrap_or_else(|| panic!("{label}: missing phone DrawerBody"));
            crate::tests::assert_properties_opacity_slider_clear_of_label(&h.host, &built, sheet_body, &metrics, &label);
        }
    }
}

#[test]
fn phone_brushes_and_brush_editor_have_no_header_close_and_clear_corner_radius() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushSetFamily, DrawerPicker};
    use layer_ui_kit::components::form::{FormPart, FormTarget};

    let phone_scale = PhoneLayout::drawer_scale();
    let corner_r = phone_scale.corner_radius();
    let pad = phone_scale.padding();

    let hit_rect = |h: &PhoneHarness, item: BrushItem| -> Option<ctk_scene::Rect> {
        h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(item) && p.target == FormTarget::Activate)
                .map(|_| *r)
        })
    };
    let text_rect = |built: &crate::BuiltScene, text: &str| -> Option<ctk_scene::Rect> {
        built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if run.text.as_ref() == text => Some(cmd.world_bounds(&built.scene.transforms)),
            _ => None,
        })
    };
    let close_icons = |h: &PhoneHarness, built: &crate::BuiltScene| -> Vec<(String, ctk_scene::Rect)> {
        let pills = h.layout().window_pills;
        built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::Icon { icon, .. } if icon.as_str().contains("window-close") => {
                let b = cmd.world_bounds(&built.scene.transforms);
                let center = [b.x + b.width * 0.5, b.y + b.height * 0.5];
                let in_window_pill = pills.into_iter().flatten().any(|p| layer_ui_kit::bounds_to_rect(p).contains(center));
                (!in_window_pill).then(|| (icon.to_string(), b))
            }
            _ => None,
        }).collect()
    };
    let clears_top_right_corner = |sheet: ctk_scene::Rect, rect: ctk_scene::Rect, radius: f32| -> bool {
        let cx = sheet.max_x() - radius;
        let cy = sheet.y + radius;
        let dx = (rect.max_x() - cx).max(0.0);
        let dy = (cy - rect.y).max(0.0);
        dx * dx + dy * dy <= radius * radius + 1.0
    };
    let check_initial_focus = |h: &PhoneHarness, ctx: &str| {
        let close_node = crate::overlays::OverlayPart::Form(FormPart {
            item: DialogItem::Brush(BrushItem::Close),
            target: FormTarget::Activate,
        }).node();
        let focus = crate::brush_settings::initial_focus_node(Some(&h.snap));
        assert_ne!(focus, close_node, "{ctx}: initial_focus_node must not point to absent Close");
        if let Some(node) = focus {
            let tree = h.host.build_accessibility_tree();
            assert!(
                tree.nodes.iter().any(|(id, _)| *id == node),
                "{ctx}: initial_focus_node {node:?} must exist in the accessibility tree"
            );
        }
    };

    for viewport in [[411.0, 891.0], [360.0, 640.0], [891.0, 411.0]] {
        let landscape = viewport[0] > viewport[1];
        for dark in [false, true] {
            let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
            h.dark = dark;
            let ctx = format!("{viewport:?} dark={dark}");

            for (label, tall, open) in [
                ("Brushes drawer", false, UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } } }),
                ("BrushLibrary standalone", true, UiAction::Invoke { command: CommandId::BrushLibrary }),
            ] {
                h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
                h.apply([open]);
                let built = h.frame();
                let sheet_layout = h.layout().sheet_layout(tall);
                let open_rect = layer_ui_kit::bounds_to_rect(sheet_layout.open);
                assert!(hit_rect(&h, BrushItem::Close).is_none(), "{ctx}/{label}: no Close hit");
                assert!(close_icons(&h, &built).is_empty(), "{ctx}/{label}: no window-close icon: {:?}", close_icons(&h, &built));
                check_initial_focus(&h, &format!("{ctx}/{label}"));

                let search = hit_rect(&h, BrushItem::SearchToggle).expect("SearchToggle hit");
                let add = hit_rect(&h, BrushItem::Add).expect("Add hit");
                let title = text_rect(&built, "Brushes").expect("Brushes title");
                assert!(title.x >= open_rect.x + pad - 0.5, "{ctx}/{label}: title clears left pad: {title:?} in {open_rect:?}");
                assert!(title.max_x() < search.x, "{ctx}/{label}: title left of Search");
                assert!(search.max_x() <= add.x + 0.5 && search.intersect(add).is_empty(), "{ctx}/{label}: Search left of Add without overlap");
                assert!(add.max_x() <= open_rect.max_x() - pad + 4.0, "{ctx}/{label}: Add clears right pad");
                assert!(add.y >= open_rect.y && add.max_y() <= open_rect.y + phone_scale.header_height() + 1.0, "{ctx}/{label}: Add inside header");
                let add_visual = ctk_scene::Rect::new(
                    add.x + (add.width - phone_scale.header_button_visual()) * 0.5,
                    add.y + (add.height - phone_scale.header_button_visual()) * 0.5,
                    phone_scale.header_button_visual(),
                    phone_scale.header_button_visual(),
                );
                let top_right_r = if landscape { sheet_layout.corner_radii[1] } else { corner_r };
                assert!(
                    clears_top_right_corner(open_rect, add_visual, top_right_r),
                    "{ctx}/{label}: Add visual {add_visual:?} must clear top-right corner radius {top_right_r} of {open_rect:?}"
                );
            }

            h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
            h.apply([UiAction::Invoke { command: CommandId::EditBrush }]);
            let built = h.frame();
            let tall_rect = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(true).open);
            assert!(hit_rect(&h, BrushItem::Close).is_none(), "{ctx}/EditBrush: no Close hit");
            assert!(close_icons(&h, &built).is_empty(), "{ctx}/EditBrush: no window-close icon: {:?}", close_icons(&h, &built));
            check_initial_focus(&h, &format!("{ctx}/EditBrush"));
            let undo = hit_rect(&h, BrushItem::Undo).expect("Undo hit");
            let redo = hit_rect(&h, BrushItem::Redo).expect("Redo hit");
            let search = hit_rect(&h, BrushItem::SearchToggle).expect("SearchToggle hit");
            let more = hit_rect(&h, BrushItem::Menu).expect("Menu hit");
            assert!(undo.max_x() <= redo.x && redo.max_x() < search.x && search.max_x() <= more.x, "{ctx}/EditBrush: tool order");
            assert!(more.max_x() <= tall_rect.max_x() - pad + 4.0, "{ctx}/EditBrush: More clears right pad");
            let more_visual = ctk_scene::Rect::new(
                more.x + (more.width - phone_scale.header_button_visual()) * 0.5,
                more.y + (more.height - phone_scale.header_button_visual()) * 0.5,
                phone_scale.header_button_visual(),
                phone_scale.header_button_visual(),
            );
            let tall_top_right_r = if landscape { h.layout().sheet_layout(true).corner_radii[1] } else { corner_r };
            assert!(
                clears_top_right_corner(tall_rect, more_visual, tall_top_right_r),
                "{ctx}/EditBrush: More visual {more_visual:?} must clear top-right corner radius {tall_top_right_r} of {tall_rect:?}"
            );

            h.apply([UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Hand } }]);
            let _ = h.frame();
            check_initial_focus(&h, &format!("{ctx}/EditBrush unavailable"));
            h.apply([UiAction::Invoke { command: CommandId::DrawingBrush }]);

            h.apply([
                UiAction::Invoke { command: CommandId::Lasso },
                UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Select } },
            ]);
            let _ = h.frame();
            check_initial_focus(&h, &format!("{ctx}/Select"));
            assert!(hit_rect(&h, BrushItem::Close).is_none(), "{ctx}/Select: no Close hit");
            h.apply([UiAction::Invoke { command: CommandId::DrawingBrush }]);
        }
    }
}

#[test]
fn every_phone_sheet_has_no_header_close_and_exposes_accessible_grip_dismiss() {
    use accesskit::{Action, ActionRequest, Role, TreeId};
    use crate::brush_settings::BrushItem;
    use crate::calibration::CalibrationItem;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushSetFamily, DrawerPicker};
    use layer_ui_kit::components::header::ids::COMMAND_SEARCH_CLOSE_NODE_ID;

    let assert_no_close_chrome = |h: &PhoneHarness, built: &crate::BuiltScene, ctx: &str| {
        let layout = h.host.latest_layout();
        for (_, hit) in layout.hits.iter() {
            if let Some(fp) = layout.parts.form_part(*hit) {
                assert_ne!(fp.item, DialogItem::Brush(BrushItem::Close), "{ctx}: mounted BrushItem::Close");
                assert_ne!(fp.item, DialogItem::Calibration(CalibrationItem::Close), "{ctx}: mounted CalibrationItem::Close");
            }
            assert_ne!(
                layout.parts.with_overlay(*hit, |p| matches!(p, crate::overlays::OverlayPart::CommandSearchClose)),
                Some(true),
                "{ctx}: mounted CommandSearchClose"
            );
        }
        let tree = h.host.build_accessibility_tree();
        assert!(
            tree.nodes.iter().all(|(id, _)| *id != COMMAND_SEARCH_CLOSE_NODE_ID),
            "{ctx}: mounted COMMAND_SEARCH_CLOSE_NODE_ID"
        );
        let pills = h.layout().window_pills;
        let close_icons: Vec<(String, ctk_scene::Rect)> = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::Icon { icon, .. } if icon.as_str().contains("window-close") => {
                let b = cmd.world_bounds(&built.scene.transforms);
                let center = [b.x + b.width * 0.5, b.y + b.height * 0.5];
                let in_window_pill = pills.into_iter().flatten().any(|p| layer_ui_kit::bounds_to_rect(p).contains(center));
                (!in_window_pill).then(|| (icon.to_string(), b))
            }
            _ => None,
        }).collect();
        assert!(close_icons.is_empty(), "{ctx}: unexpected window-close icon: {close_icons:?}");
    };

    let assert_grip_dismisses = |h: &mut PhoneHarness, ctx: &str, action: Action| {
        let tree = h.host.build_accessibility_tree();
        let (grip_id, grip) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("phone-sheet-grip"))
            .map(|(id, n)| (*id, n))
            .unwrap_or_else(|| panic!("{ctx}: missing phone-sheet-grip in accessibility tree"));
        assert_eq!(grip.role(), Role::Button, "{ctx}: grip role");
        assert!(grip.supports_action(Action::Click), "{ctx}: grip supports Click");
        assert!(grip.supports_action(Action::Collapse), "{ctx}: grip supports Collapse");
        let b = grip.bounds().expect("grip bounds");
        assert!(b.width() > 0.0 && b.height() > 0.0, "{ctx}: non-empty grip bounds: {b:?}");

        let out = h.host.apply_accessibility_action(
            ActionRequest { action, target_tree: TreeId::ROOT, target_node: grip_id, data: None },
            h.now + MS,
        );
        let actions: Vec<_> = out.into_ui_actions().collect();
        assert!(
            actions.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })),
            "{ctx}: {action:?} on grip must emit DismissSheet, got {actions:?}"
        );
        h.apply(actions);
        let _ = h.frame();
        assert_eq!(h.snap.active_phone_sheet, None, "{ctx}: sheet closed after {action:?} on grip");
    };

    for viewport in [[411.0, 891.0], [360.0, 640.0], [891.0, 411.0]] {
        for dark in [false, true] {
            let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
            h.dark = dark;
            let prefix = format!("{viewport:?} dark={dark}");

            let simple_sheets: Vec<(&str, Vec<UiAction>)> = vec![
                ("Picker::Brush(Drawing)", vec![UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } } }]),
                ("Picker::Brush(Sculpt)", vec![UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Sculpt } } }]),
                ("Picker::Brush(Eraser)", vec![UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Eraser } } }]),
                ("Picker::Select", vec![UiAction::Invoke { command: CommandId::Lasso }, UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Select } }]),
                ("Picker::Filters", vec![UiAction::Invoke { command: CommandId::DrawingBrush }, UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }]),
                ("Picker::FillAndShape", vec![UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::FillAndShape } }]),
                ("Panel::Layers", vec![UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]),
                ("Panel::Color", vec![UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]),
                ("Panel::Palettes", vec![UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Palettes } }]),
                ("Panel::Navigator", vec![UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Navigator } }]),
                ("Panel::ToolSettings", vec![UiAction::Phone { action: PhoneAction::Panel { panel: Panel::ToolSettings } }]),
                ("Panel::FilterTypes", vec![UiAction::Phone { action: PhoneAction::Panel { panel: Panel::FilterTypes } }]),
                ("Panel::Adjustments", vec![UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Adjustments } }]),
                ("Panel::Proof", vec![UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Proof } }]),
                ("BrushSettings::Editor", vec![UiAction::Invoke { command: CommandId::EditBrush }]),
                ("BrushSettings::Library", vec![UiAction::Invoke { command: CommandId::BrushLibrary }]),
                ("Calibration::Pressure", vec![UiAction::Invoke { command: CommandId::PenPressure }]),
                ("Calibration::Tilt", vec![UiAction::Invoke { command: CommandId::PenTilt }]),
                ("CommandSearch", vec![UiAction::Invoke { command: CommandId::SearchCommands }]),
                ("Menu", vec![UiAction::Phone { action: PhoneAction::Menu }]),
                ("SettingsBar", vec![
                    UiAction::Invoke { command: CommandId::ShowToolSettingsBar },
                    UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } },
                ]),
                ("CanvasPanel::Refine", vec![UiAction::Invoke { command: CommandId::SelectAll }, UiAction::Invoke { command: CommandId::GrowSelection }]),
                ("CanvasPanel::Separation", vec![UiAction::Invoke { command: CommandId::Deselect }, UiAction::Invoke { command: CommandId::FrequencySeparation }]),
            ];

            for (idx, (name, actions)) in simple_sheets.into_iter().enumerate() {
                let ctx = format!("{prefix}/{name}");
                h.apply(actions);
                let built = h.frame();
                assert!(h.snap.active_phone_sheet.is_some(), "{ctx}: sheet opened");
                assert_no_close_chrome(&h, &built, &ctx);
                let dismiss_action = if idx % 2 == 0 { Action::Collapse } else { Action::Click };
                assert_grip_dismisses(&mut h, &ctx, dismiss_action);
            }

            for (name, cmd) in [
                ("Alert::CanvasSize", CommandId::CanvasSize),
                ("Alert::ImageSize", CommandId::ImageSize),
                ("Page::Settings", CommandId::Settings),
            ] {
                let ctx = format!("{prefix}/{name}");
                h.apply([UiAction::Invoke { command: cmd }]);
                let built = h.frame();
                assert_no_close_chrome(&h, &built, &ctx);
                if let Some(dismiss) = crate::dialogs::page_dialog_dismissal(&h.snap) {
                    h.apply([dismiss]);
                } else {
                    h.apply([UiAction::CloseSettings]);
                }
                let _ = h.frame();
            }

            let paper_layer = layer_ui::occurrence_token(h.session.engine().document().bottom_paper().unwrap());
            h.session.set_paper_library(Vec::new()).unwrap();
            h.apply([
                UiAction::SelectLayer { id: paper_layer },
                UiAction::PaperPicker { action: layer_ui::PaperPickerAction::Open { layer: paper_layer } },
            ]);
            let built = h.frame();
            assert_no_close_chrome(&h, &built, &format!("{prefix}/Page::PaperPicker"));
            if let Some(dismiss) = crate::dialogs::page_dialog_dismissal(&h.snap) {
                h.apply([dismiss]);
                let _ = h.frame();
            }

            h.session.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
            let export_id = h.session.state().requests.last().unwrap().id;
            let source = h.session.capture_project_export(export_id).unwrap();
            let caps = layer_ui::ExportDialogCapabilities {
                formats: vec![layer_ui::ExportFormat::Jpeg, layer_ui::ExportFormat::Png],
                profile_import: false,
            };
            h.session.begin_export_dialog(
                export_id,
                layer_ui::ExportDialogContext::new(source, caps, Vec::new()),
                layer_ui::ExportPresets::default(),
            ).unwrap();
            h.publish();
            h.settle();
            let built = h.frame();
            assert_no_close_chrome(&h, &built, &format!("{prefix}/Page::ExportRoot"));
            if let Some(dismiss) = crate::dialogs::page_dialog_dismissal(&h.snap) {
                h.apply([dismiss]);
                let _ = h.frame();
            }
        }
    }
}

#[test]
fn desktop_and_tablet_floating_panels_keep_header_close_x() {
    use crate::brush_settings::BrushItem;
    use crate::calibration::CalibrationItem;
    use crate::dialogs::DialogItem;
    use layer_ui_kit::components::form::{FormPart, FormTarget};
    use layer_ui_kit::components::header::ids::COMMAND_SEARCH_CLOSE_NODE_ID;

    for (label, platform, viewport) in [
        ("desktop", Platform::Gtk, [1440.0, 960.0]),
        ("tablet", Platform::Android, [1024.0, 768.0]),
    ] {
        for command in [
            CommandId::BrushLibrary,
            CommandId::EditBrush,
            CommandId::PenPressure,
            CommandId::PenTilt,
            CommandId::SearchCommands,
        ] {
            let mut session = test_session_with_preset(platform, viewport.map(|v| v as u32), WorkspacePreset::Painter);
            session.set_viewport(viewport, viewport.map(|v| v as u32)).unwrap();
            session.dispatch(UiAction::Invoke { command }).unwrap();
            let mut host = WorkspaceHost::with_platform(platform);
            host.set_accessibility_active(true);
            host.set_reduced_motion(true);
            let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
            for step in 0..4u64 {
                let now = (step + 1) * 100 * MS;
                host.update_snapshot(snap.clone(), now);
                let built = host.build_scene(viewport, 1.0, Some(false), now);
                if built.actions.is_empty() {
                    break;
                }
                for act in built.actions {
                    session.dispatch(act).unwrap();
                }
                snap = snap_from(&mut session, Some(&snap), step + 2);
            }
            let built = host.build_scene(viewport, 1.0, Some(false), 600 * MS);
            let layout = host.latest_layout();
            let tree = host.build_accessibility_tree();

            match command {
                CommandId::BrushLibrary | CommandId::EditBrush => {
                    let close_part = FormPart { item: DialogItem::Brush(BrushItem::Close), target: FormTarget::Activate };
                    let close_rect = layout.hits.iter().find_map(|(r, h)| {
                        layout.parts.form_part(*h).filter(|p| *p == close_part).map(|_| *r)
                    }).unwrap_or_else(|| panic!("{label}/{command:?}: expected floating BrushItem::Close"));
                    let close_node = crate::overlays::OverlayPart::Form(close_part).node().unwrap();
                    assert!(tree.nodes.iter().any(|(id, _)| *id == close_node), "{label}/{command:?}: Close a11y node");
                    let has_icon = built.scene.display_list.commands.iter().any(|cmd| matches!(
                        cmd,
                        DrawCmd::Icon { icon, .. } if icon.as_str().contains("window-close")
                    ));
                    assert!(has_icon, "{label}/{command:?}: expected close icon");
                    let click = host.dispatch_pointer(PointerEvent::mouse(
                        MouseButton::Primary, PointerPhase::Down, PhoneHarness::center(close_rect), viewport, 700 * MS,
                    ));
                    assert!(
                        click.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Close })),
                        "{label}/{command:?}: clicking Close closes brush panel"
                    );
                }
                CommandId::PenPressure | CommandId::PenTilt => {
                    let close_part = FormPart { item: DialogItem::Calibration(CalibrationItem::Close), target: FormTarget::Activate };
                    let close_rect = layout.hits.iter().find_map(|(r, h)| {
                        layout.parts.form_part(*h).filter(|p| *p == close_part).map(|_| *r)
                    }).unwrap_or_else(|| panic!("{label}/{command:?}: expected floating CalibrationItem::Close"));
                    let close_node = crate::overlays::OverlayPart::Form(close_part).node().unwrap();
                    assert!(tree.nodes.iter().any(|(id, _)| *id == close_node), "{label}/{command:?}: Close a11y node");
                    let click = host.dispatch_pointer(PointerEvent::mouse(
                        MouseButton::Primary, PointerPhase::Down, PhoneHarness::center(close_rect), viewport, 700 * MS,
                    ));
                    assert!(
                        click.ui_actions().any(|a| matches!(
                            a,
                            UiAction::PressureCalibration { action: layer_ui::PressureCalibrationAction::Cancel, .. }
                                | UiAction::TiltCalibration { action: layer_ui::TiltCalibrationAction::Panel { action: layer_ui::PressureCalibrationAction::Cancel }, .. }
                        )),
                        "{label}/{command:?}: clicking Close cancels calibration"
                    );
                }
                CommandId::SearchCommands => {
                    assert!(
                        layout.hits.iter().any(|(_, h)| {
                            layout.parts.with_overlay(*h, |p| matches!(p, crate::overlays::OverlayPart::CommandSearchClose)) == Some(true)
                        }),
                        "{label}/SearchCommands: expected floating CommandSearchClose"
                    );
                    assert!(
                        tree.nodes.iter().any(|(id, _)| *id == COMMAND_SEARCH_CLOSE_NODE_ID),
                        "{label}/SearchCommands: expected COMMAND_SEARCH_CLOSE_NODE_ID"
                    );
                }
                _ => unreachable!(),
            }
        }
    }
}

#[test]
fn phone_paint_and_photo_brush_family_drawers_show_header_title_search_and_add() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushSetFamily, DrawerPicker, ToolSlotId};
    use layer_ui_kit::components::form::FormTarget;

    let hit_rect = |h: &PhoneHarness, item: BrushItem| -> Option<ctk_scene::Rect> {
        h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.form_part(*hit)
                .filter(|p| p.item == DialogItem::Brush(item) && p.target == FormTarget::Activate)
                .map(|_| *r)
        })
    };
    let text_rect = |built: &crate::BuiltScene, text: &str| -> Option<ctk_scene::Rect> {
        built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if run.text.as_ref() == text => Some(cmd.world_bounds(&built.scene.transforms)),
            _ => None,
        })
    };

    for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        for viewport in [[411.0, 891.0], [891.0, 411.0]] {
            let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, preset);
            let grid = h.session.state().effective_phone_grid().into_owned();
            let tile_id = |control: ToolbarControl| -> u32 {
                grid.tiles.iter()
                    .find(|t| t.kind == PhoneTileKind::Control(control))
                    .unwrap_or_else(|| panic!("{preset:?} phone grid missing {control:?}"))
                    .id
            };

            let cases = [
                ("Brushes", ToolbarControl::Command { command: CommandId::DrawingBrush }, BrushSetFamily::Drawing),
                ("Blenders", ToolbarControl::ToolSlot { slot: ToolSlotId::Blend }, BrushSetFamily::Sculpt),
                ("Erasers", ToolbarControl::Command { command: CommandId::Eraser }, BrushSetFamily::Eraser),
            ];
            for (expected_title, control, family) in cases {
                let ctx = format!("{preset:?} {viewport:?} {expected_title}");
                let id = tile_id(control);
                h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
                h.apply([UiAction::Phone { action: PhoneAction::Tool { tile: id } }]);
                if h.session.state().customization.drawer.is_none() {
                    h.apply([UiAction::Phone { action: PhoneAction::Tool { tile: id } }]);
                }
                let built = h.frame();

                let drawer = h.snap.customization.drawer.as_ref()
                    .unwrap_or_else(|| panic!("{ctx}: drawer did not open"));
                assert_eq!(drawer.picker, Some(DrawerPicker::Brush { family }), "{ctx}: expected Brush library picker");
                assert!(drawer.columns.is_empty(), "{ctx}: Brush library drawer must not fall back to legacy panel columns: {:?}", drawer.columns);
                let bs = h.snap.brush_settings.as_deref()
                    .unwrap_or_else(|| panic!("{ctx}: missing BrushSettingsView"));
                let lib = bs.library.as_deref()
                    .unwrap_or_else(|| panic!("{ctx}: missing BrushLibraryView"));
                assert_eq!(lib.eyebrow.as_ref(), expected_title, "{ctx}: library eyebrow");
                assert_eq!(lib.family, Some(family), "{ctx}: library family");
                assert!(lib.sets.iter().any(|s| s.count > 0), "{ctx}: family sets populated");

                let title = text_rect(&built, expected_title)
                    .unwrap_or_else(|| panic!("{ctx}: header title {expected_title:?} not painted"));
                let search = hit_rect(&h, BrushItem::SearchToggle)
                    .unwrap_or_else(|| panic!("{ctx}: Search button missing from header"));
                let add = hit_rect(&h, BrushItem::Add)
                    .unwrap_or_else(|| panic!("{ctx}: Add (+) button missing from header"));
                assert!(hit_rect(&h, BrushItem::Close).is_none(), "{ctx}: phone drawer must not have Close X");
                assert!(title.max_x() < search.x && search.max_x() <= add.x + 0.5, "{ctx}: header order Title < Search < Add");

                if family == BrushSetFamily::Sculpt {
                    assert!(
                        lib.sets.iter().any(|s| s.key == layer_ui::SetKey::Builtin(layer_ui::ToolGroup::Blend))
                            && lib.sets.iter().any(|s| s.key == layer_ui::SetKey::Builtin(layer_ui::ToolGroup::Liquify))
                            && !lib.sets.iter().any(|s| s.key == layer_ui::SetKey::Builtin(layer_ui::ToolGroup::Pencil)),
                        "{ctx}: Blenders set rail must list Sculpt family sets, not Drawing sets: {:?}",
                        lib.sets.iter().map(|s| s.label.as_ref()).collect::<Vec<_>>()
                    );
                }
            }

            let blend_id = tile_id(ToolbarControl::ToolSlot { slot: ToolSlotId::Blend });
            let liquify = layer_core::DefaultBrushPreset::LiquifyPush as u32;
            h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
            h.apply([UiAction::SelectBrush { id: liquify }]);
            let bar = h.snap.phone_bar.as_deref().expect("phone bar");
            let blend_tile = bar.tiles.iter().find(|t| t.id == blend_id).expect("blend tile");
            assert!(blend_tile.selected, "{preset:?} {viewport:?}: Blend tile stays selected for Liquify from Blenders drawer");
            h.apply([UiAction::Phone { action: PhoneAction::Tool { tile: blend_id } }]);
            assert_eq!(
                h.snap.customization.drawer.as_ref().and_then(|d| d.picker),
                Some(DrawerPicker::Brush { family: BrushSetFamily::Sculpt }),
                "{preset:?} {viewport:?}: tapping selected Blend tile with Liquify active opens Blenders drawer"
            );

            let eraser_id = tile_id(ToolbarControl::Command { command: CommandId::Eraser });
            let brush_id = tile_id(ToolbarControl::Command { command: CommandId::DrawingBrush });
            let charcoal = layer_core::DefaultBrushPreset::Charcoal as u32;
            h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
            h.apply([UiAction::SelectEraserBrush { id: charcoal }]);
            assert_eq!(h.session.state().brush.preset, charcoal);
            assert_eq!(h.session.state().brush.tool, layer_ui::Tool::Eraser);
            h.apply([UiAction::Phone { action: PhoneAction::Tool { tile: brush_id } }]);
            assert_ne!(h.session.state().brush.tool, layer_ui::Tool::Eraser);
            h.apply([UiAction::Phone { action: PhoneAction::Tool { tile: eraser_id } }]);
            assert_eq!(h.session.state().brush.tool, layer_ui::Tool::Eraser);
            assert_eq!(
                h.session.state().brush.preset,
                charcoal,
                "{preset:?} {viewport:?}: Paint/Photo phone Eraser remembers borrowed dry brush"
            );
            h.apply([UiAction::Phone { action: PhoneAction::Tool { tile: eraser_id } }]);
            assert_eq!(
                h.snap.customization.drawer.as_ref().and_then(|d| d.picker),
                Some(DrawerPicker::Brush { family: BrushSetFamily::Eraser }),
                "{preset:?} {viewport:?}: second tap on Eraser with borrowed brush opens Erasers drawer"
            );
        }
    }
}

#[test]
fn phone_brushes_and_brush_library_header_glyphs_use_medium_drawer_icon_size() {
    use layer_ui::{BrushSetFamily, DrawerPicker};

    let medium_px = PhoneLayout::drawer_scale().icon_size();

    let sheet_header_glyphs = |built: &crate::BuiltScene, sheet: ctk_scene::Rect, names: &[&str]| -> Vec<(String, f32)> {
        let header = ctk_scene::Rect::new(sheet.x, sheet.y, sheet.width, PhoneLayout::drawer_scale().header_height() + 8.0);
        built.scene.display_list.commands.iter().filter_map(|cmd| {
            let DrawCmd::Icon { icon, .. } = cmd else { return None };
            let b = cmd.world_bounds(&built.scene.transforms);
            (names.contains(&icon.as_str()) && header.contains([b.x + b.width * 0.5, b.y + b.height * 0.5]))
                .then(|| (icon.to_string(), b.width))
        }).collect()
    };

    for viewport in [[411.0, 891.0], [891.0, 411.0]] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Illustrator);
        for (label, tall, open) in [
            ("Brushes drawer", false, UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } } }),
            ("Blenders drawer", false, UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Sculpt } } }),
            ("Erasers drawer", false, UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Eraser } } }),
            ("BrushLibrary sheet", true, UiAction::Invoke { command: CommandId::BrushLibrary }),
        ] {
            h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
            h.apply([open]);
            let built = h.frame();
            let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(tall).open);
            let glyphs = sheet_header_glyphs(&built, sheet, &["system-search-symbolic", "layer-plus-symbolic"]);
            for name in ["system-search-symbolic", "layer-plus-symbolic"] {
                let sizes: Vec<f32> = glyphs.iter().filter(|(n, _)| n == name).map(|(_, w)| *w).collect();
                assert_eq!(sizes, vec![medium_px], "{viewport:?}/{label} {name}: expected Medium {medium_px}, got {sizes:?}");
            }
        }

        h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
        h.apply([UiAction::Invoke { command: CommandId::EditBrush }]);
        let built = h.frame();
        let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(true).open);
        let editor_names = ["layer-undo-symbolic", "layer-redo-symbolic", "system-search-symbolic", "layer-more-symbolic"];
        let glyphs = sheet_header_glyphs(&built, sheet, &editor_names);
        for name in editor_names {
            let sizes: Vec<f32> = glyphs.iter().filter(|(n, _)| n == name).map(|(_, w)| *w).collect();
            assert_eq!(sizes, vec![medium_px], "{viewport:?}/EditBrush {name}: expected Medium {medium_px}, got {sizes:?}");
        }

        h.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
        h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } } }]);
        let preset = h.snap.brush_settings.as_ref().expect("brushes drawer open").preset;
        h.apply([UiAction::BrushLibrary { action: layer_ui::BrushLibraryAction::OpenBrush { id: preset } }]);
        let built = h.frame();
        let sheet = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(false).open);
        let glyphs = sheet_header_glyphs(&built, sheet, &editor_names);
        for name in editor_names {
            let sizes: Vec<f32> = glyphs.iter().filter(|(n, _)| n == name).map(|(_, w)| *w).collect();
            assert_eq!(sizes, vec![medium_px], "{viewport:?}/Brushes->EditBrush {name}: expected Medium {medium_px}, got {sizes:?}");
        }
    }
}

#[test]
fn brush_editor_section_pills_scrolled_into_view_are_drawn() {
    for viewport in [[411.0, 891.0], [360.0, 640.0]] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h.apply([UiAction::Invoke { command: CommandId::EditBrush }]);
        let labels: Vec<Arc<str>> = h.snap.brush_settings.as_ref().expect("brush editor open").sections.iter().map(|group| group.label.clone()).collect();
        let strip = |h: &PhoneHarness| *h.host.latest_layout().scroll_bindings.iter()
            .find_map(|(_, binding)| (binding.axis == ctk::GestureAxis::Horizontal).then_some(binding)).expect("section strip scrolls sideways");
        let pills = |built: &crate::BuiltScene, strip: ctk_scene::Rect| -> Vec<(Arc<str>, bool)> {
            let scene = &built.scene;
            labels.iter().filter_map(|label| scene.display_list.commands.iter().find_map(|cmd| {
                let DrawCmd::TextRun(run) = cmd else { return None };
                let world = cmd.world_bounds(&scene.transforms);
                let clip = cmd.clip().and_then(|id| scene.clips.resolved(id, &scene.transforms)).map_or(world, |(rect, _)| rect);
                (run.text.as_ref() == label.as_ref() && !world.intersect(strip).is_empty()).then(|| (label.clone(), !world.intersect(clip).is_empty()))
            })).collect()
        };
        let start = strip(&h);
        assert!(start.max_scroll_y > 0.0, "{viewport:?}: the section pills overflow the strip");
        let in_view = pills(&h.frame(), start.viewport_rect);
        assert!(in_view.iter().all(|(_, drawn)| *drawn) && in_view.len() < labels.len(), "{viewport:?}: {in_view:?}");

        let y = start.viewport_rect.y + start.viewport_rect.height * 0.5;
        let (from, to) = (start.viewport_rect.max_x() - 12.0, start.viewport_rect.x + 12.0);
        for _ in 0..2 {
            let _ = h.touch(7, PointerPhase::Down, [from, y], 2);
            for step in 1..=12 {
                let _ = h.touch(7, PointerPhase::Move, [from + (to - from) * step as f32 / 12.0, y], 8);
                let _ = h.frame();
            }
            let _ = h.touch(7, PointerPhase::Up, [to, y], 8);
            for _ in 0..60 { let _ = h.frame(); }
        }
        let end = strip(&h);
        assert!(end.built_offset_y > 0.0, "{viewport:?}: the drag scrolled the strip");
        let in_view = pills(&h.frame(), end.viewport_rect);
        assert!(in_view.iter().any(|(label, _)| label == labels.last().unwrap()), "{viewport:?}: the last pill scrolled into view: {in_view:?}");
        assert!(in_view.iter().all(|(_, drawn)| *drawn), "{viewport:?}: every pill in the strip is drawn: {in_view:?}");
    }
}

#[test]
fn insert_tools_preview_draws_every_grid_tile_with_the_grid_glyph() {
    for viewport in [[390.0, 844.0], [844.0, 390.0]] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        let icons = |built: &crate::BuiltScene| built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::Icon { icon, rect, .. } => Some((icon.as_str().to_owned(), rect.width)),
            _ => None,
        }).collect::<Vec<_>>();
        let grid = icons(&h.frame());
        h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }]);
        let mut added = icons(&h.frame());
        for icon in &grid {
            let index = added.iter().position(|i| i == icon).expect("grid icon still drawn under the picker");
            added.remove(index);
        }
        for tile in h.snap.phone_bar.as_deref().unwrap().tiles.iter().filter(|t| t.kind != PhoneTileKind::Control(ToolbarControl::Color)) {
            let icon = tile.icon.unwrap();
            let size = grid.iter().find(|(name, _)| name == icon).unwrap().1;
            assert!(added.contains(&(icon.to_owned(), size)), "{viewport:?} preview draws {icon} at {size} like the grid: {added:?}");
        }
    }
}

#[test]
fn insert_tools_rows_space_the_icon_equally_from_the_row_edge_and_the_label() {
    use crate::dialogs::DialogItem;
    use layer_ui_kit::components::form::{FormPart, FormTarget};
    for viewport in [[390.0, 844.0], [844.0, 390.0]] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }]);
        let built = h.frame();
        let label = h.snap.tool_picker.as_deref().unwrap().choices[0].label.clone();
        let layout = h.host.latest_layout();
        let row = layout.hits.iter().find_map(|(rect, hit)| {
            (layout.parts.form_part(*hit) == Some(FormPart { item: DialogItem::ToolChoices, target: FormTarget::Option(0) })).then_some(*rect)
        }).expect("first tool row");
        let inside = |r: &ctk_scene::Rect| r.x >= row.x && r.y >= row.y && r.max_y() <= row.max_y() + 0.5;
        let icon = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::Icon { rect, .. } if inside(rect) && rect.x < row.x + row.width * 0.5 => Some(*rect),
            _ => None,
        }).expect("row icon");
        let text = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if run.text.as_ref() == label && inside(&run.rect) => Some(run.rect),
            _ => None,
        }).expect("row label");
        let (before, after) = (icon.x - row.x, text.x - icon.max_x());
        assert!((before - after).abs() <= 0.5, "{viewport:?} row {row:?} icon {icon:?} label {text:?}: {before} before vs {after} after");
    }
}

#[test]
fn insert_tools_header_buttons_match_the_other_phone_page_headers() {
    use crate::dialogs::DialogItem;
    use layer_ui::DialogHeaderAction;
    fn header_button(h: &mut PhoneHarness, action: DialogHeaderAction, label: &str) -> (ctk_scene::Rect, [f32; 2], bool) {
        let built = h.frame();
        let layout = h.host.latest_layout();
        let rect = layout.hits.iter().find_map(|(rect, hit)| {
            layout.parts.form_part(*hit).filter(|p| p.item == DialogItem::Header(action)).map(|_| *rect)
        }).unwrap_or_else(|| panic!("{action:?} header button"));
        let text = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if run.text.as_ref() == label && rect.contains([run.rect.x + 1.0, run.rect.y + 1.0]) => Some(run.rect),
            _ => None,
        }).unwrap_or_else(|| panic!("{label} label"));
        let filled = built.scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::QuadSdf { rect: r, .. } if *r == rect));
        (rect, [text.x - rect.x, rect.max_x() - text.max_x()], filled)
    }
    for viewport in [[390.0, 844.0], [844.0, 390.0]] {
        let mut prefs = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        prefs.apply([UiAction::OpenSettings { page: layer_ui::SettingsPage::Appearance }]);
        let done = header_button(&mut prefs, DialogHeaderAction::Close, "Done");
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }]);
        let picker = h.snap.tool_picker.clone().unwrap();
        let add = header_button(&mut h, DialogHeaderAction::Primary, &picker.confirm_label);
        let cancel = header_button(&mut h, DialogHeaderAction::Cancel, "Cancel");
        for (name, (rect, pad, filled)) in [("confirm", add), ("cancel", cancel)] {
            assert!(filled, "{viewport:?} {name} has a fill like Done");
            assert_eq!((rect.y, rect.height), (done.0.y, done.0.height), "{viewport:?} {name} {rect:?} sits like Done {:?}", done.0);
            assert!((pad[0] - pad[1]).abs() <= 0.5 && (pad[0] - done.1[0]).abs() <= 0.5, "{viewport:?} {name} label pad {pad:?} vs Done {:?}", done.1);
        }
        assert_eq!(viewport[0] - add.0.max_x(), viewport[0] - done.0.max_x(), "{viewport:?} confirm keeps Done's edge inset");
    }
}

#[test]
fn insert_tools_preview_taps_and_drags_choose_where_new_tools_go() {
    use crate::dialogs::DialogItem;
    use layer_ui_kit::components::form::FormTarget;
    fn cells(h: &PhoneHarness) -> Vec<(FormTarget, ctk_scene::Rect)> {
        let layout = h.host.latest_layout();
        let mut cells: Vec<_> = layout.hits.iter().filter_map(|(rect, hit)| {
            layout.parts.form_part(*hit).filter(|p| p.item == DialogItem::ToolPreview).map(|p| (p.target, *rect))
        }).collect();
        cells.sort_by_key(|(target, _)| match target { FormTarget::Option(i) | FormTarget::Grip(i) => *i, _ => usize::MAX });
        cells
    }
    fn picker(h: &PhoneHarness) -> Arc<layer_ui::ToolPickerView> { h.snap.tool_picker.clone().unwrap() }
    fn edge(rect: ctk_scene::Rect, landscape: bool, trailing: bool) -> [f32; 2] {
        let t = if trailing { 0.8 } else { 0.2 };
        if landscape { [rect.x + rect.width * 0.5, rect.y + rect.height * t] } else { [rect.x + rect.width * t, rect.y + rect.height * 0.5] }
    }
    let insert = |id, before| UiAction::Customize { action: CustomizationAction::PickerInsertBefore { id, before } };
    for viewport in [[390.0, 844.0], [844.0, 390.0]] {
        let landscape = viewport[0] > viewport[1];
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        let grid: Vec<u32> = h.snap.phone_bar.as_deref().unwrap().tiles.iter().map(|t| t.id).collect();
        h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }]);
        let id = picker(&h).id;
        assert_eq!(picker(&h).phone_preview.as_ref().unwrap().insert_index, grid.len());

        let acts = h.tap(edge(cells(&h)[2].1, landscape, false));
        assert_eq!(acts, vec![insert(id, Some(grid[2]))], "{viewport:?}");
        h.apply(acts);
        assert_eq!(picker(&h).phone_preview.as_ref().unwrap().insert_index, 2);
        let acts = h.tap(edge(cells(&h).last().unwrap().1, landscape, true));
        assert_eq!(acts, vec![insert(id, None)], "{viewport:?} trailing half of the last tile chooses the end");
        h.apply(acts);
        h.apply([insert(id, Some(grid[1]))]);

        for command in [CommandId::Select, CommandId::Crop] {
            h.apply([UiAction::Customize { action: CustomizationAction::PickerSelect { id, control: ToolbarControl::Command { command }, selected: true } }]);
        }
        let preview = picker(&h).phone_preview.clone().unwrap();
        assert_eq!((preview.insert_index, preview.inserted_count), (1, 2));
        let before = cells(&h);
        assert!(matches!(before[1].0, FormTarget::Grip(1)) && matches!(before[2].0, FormTarget::Grip(2)) && matches!(before[3].0, FormTarget::Option(3)));

        let still = PhoneHarness::center(before[4].1);
        let _ = h.touch(7, PointerPhase::Down, still, 2);
        let moved: Vec<_> = h.touch(7, PointerPhase::Move, PhoneHarness::center(before[6].1), 16).into_ui_actions().collect();
        let released: Vec<_> = h.touch(7, PointerPhase::Up, PhoneHarness::center(before[6].1), 16).into_ui_actions().collect();
        assert!(moved.is_empty() && released.is_empty(), "{viewport:?} existing tiles do not drag: {moved:?} {released:?}");
        assert_eq!(picker(&h).phone_preview.as_ref().unwrap().insert_index, 1);

        let grab = PhoneHarness::center(before[2].1);
        let _ = h.touch(8, PointerPhase::Down, grab, 2);
        let _ = h.touch(8, PointerPhase::Move, [grab[0] + 6.0, grab[1] + 6.0], 16);
        let _ = h.touch(8, PointerPhase::Move, PhoneHarness::center(before[5].1), 16);
        let lifted = h.frame();
        let ghosts: Vec<_> = lifted.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::ShadowSdf { rect, .. } if (rect.width - before[0].1.width).abs() < 0.5 && (rect.height - before[0].1.height).abs() < 0.5 => Some(*rect),
            _ => None,
        }).collect();
        assert!(ghosts.len() == 2 && ghosts.iter().any(|g| g.contains(PhoneHarness::center(before[5].1))), "{viewport:?} the lifted group follows the finger: {ghosts:?}");
        let pencil = ctk_scene::IconId::intern(h.snap.phone_bar.as_deref().unwrap().tiles[3].icon.unwrap());
        assert!(lifted.scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { icon, rect, .. }
            if *icon == pencil && before[3].1.contains(PhoneHarness::center(*rect)))), "{viewport:?} the tiles after the group make room");
        let dropped: Vec<_> = h.touch(8, PointerPhase::Up, PhoneHarness::center(before[5].1), 16).into_ui_actions().collect();
        assert_eq!(dropped, vec![insert(id, Some(grid[4]))], "{viewport:?} the grabbed tile lands in the cell under the finger");
        h.apply(dropped);
        let preview = picker(&h).phone_preview.clone().unwrap();
        assert_eq!(preview.insert_index, 4);
        let existing: Vec<u32> = preview.tiles.iter().filter(|t| t.id != 0).map(|t| t.id).collect();
        assert_eq!(existing, grid, "{viewport:?} existing tiles keep their order");

        h.apply([UiAction::Customize { action: CustomizationAction::ConfirmTools { id } }]);
        let kinds: Vec<_> = h.snap.phone_bar.as_deref().unwrap().tiles.iter().map(|t| t.kind).collect();
        assert_eq!(kinds[4..6], [CommandId::Select, CommandId::Crop].map(|command| PhoneTileKind::Control(ToolbarControl::Command { command })));
    }
}

#[test]
fn insert_tools_rows_lay_out_every_label_and_description_in_full() {
    use crate::dialogs::DialogItem;
    use layer_ui::Panel;
    use layer_ui_kit::components::form::{FormPart, FormTarget};
    use ctk_scene::TextMeasureRequest;
    for (platform, viewport) in [(Platform::Android, [390.0, 844.0]), (Platform::Android, [844.0, 390.0]), (Platform::Gtk, [1280.0, 800.0])] {
        let mut h = PhoneHarness::new(platform, viewport, 1.0, WorkspacePreset::Painter);
        h.apply([if platform == Platform::Android {
            UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }
        } else {
            UiAction::Customize { action: CustomizationAction::InsertTools { panel: Panel::Toolbar, before: None } }
        }]);
        let built = h.frame();
        let runs: Vec<_> = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd { DrawCmd::TextRun(run) => Some(run), _ => None }).collect();
        let choices = h.snap.tool_picker.clone().unwrap().choices.clone();
        assert!(choices.len() > 20, "{viewport:?}");
        let layout = h.host.latest_layout();
        let row = |index| layout.hits.iter().find_map(|(rect, hit)| {
            (layout.parts.form_part(*hit) == Some(FormPart { item: DialogItem::ToolChoices, target: FormTarget::Option(index) })).then_some(*rect)
        });
        let mut from = 0;
        let mut previous: Option<ctk_scene::Rect> = None;
        let mut rows_seen = 0;
        for (index, choice) in choices.iter().enumerate() {
            let texts: Vec<&str> = [choice.label.as_str(), choice.description.as_str()].into_iter().filter(|text| !text.is_empty()).collect();
            let at = (from..runs.len()).find(|&k| texts.iter().enumerate().all(|(n, text)| runs.get(k + n).is_some_and(|run| run.text.as_ref() == *text)))
                .unwrap_or_else(|| panic!("{viewport:?}: row {:?} is drawn", choice.label));
            for run in &runs[at..at + texts.len()] {
                let full = ctk::with_shared_measurer(|m| m.measure(TextMeasureRequest::new(&run.text, run.style()).with_max_width(Some(run.rect.width))));
                let shown = ctk::with_shared_measurer(|m| m.measure(TextMeasureRequest::new(&run.text, run.style()).with_max_width(Some(run.rect.width)).with_max_lines(run.max_lines)));
                assert!(shown.height + 0.5 >= full.height && full.height <= run.rect.height + 0.5 && full.width <= run.rect.width + 0.5,
                    "{viewport:?}: {:?} needs {full:?} but shows {shown:?} in {:?}", run.text, run.rect);
            }
            let top = runs[at].rect.y;
            assert!(previous.is_none_or(|above| above.max_y() < top), "{viewport:?}: row {:?} starts below the row above", choice.label);
            if let Some(row) = row(index).filter(|row| row.height > 1.0) {
                rows_seen += 1;
                let text = runs[at..at + texts.len()].iter().fold(runs[at].rect, |text, run| text.union(run.rect));
                assert!(text.y >= row.y && text.max_y() <= row.max_y(), "{viewport:?}: row {row:?} holds its text {text:?}");
            }
            previous = Some(runs[at + texts.len() - 1].rect);
            from = at + texts.len();
        }
        assert!(rows_seen >= 3, "{viewport:?}: {rows_seen} rows on screen");
    }
}

#[test]
fn insert_tools_dragged_group_paints_above_the_page_over_the_list() {
    use crate::dialogs::DialogItem;
    use layer_ui_kit::components::form::{FormPart, FormTarget};
    for viewport in [[390.0, 844.0], [844.0, 390.0]] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }]);
        let id = h.snap.tool_picker.as_deref().unwrap().id;
        h.apply([UiAction::Customize { action: CustomizationAction::PickerSelect { id, control: ToolbarControl::Command { command: CommandId::Select }, selected: true } }]);
        let find = |h: &PhoneHarness, part: FormPart<DialogItem>| {
            let layout = h.host.latest_layout();
            layout.hits.iter().find_map(|(rect, hit)| (layout.parts.form_part(*hit) == Some(part)).then_some(*rect))
        };
        let preview = h.snap.tool_picker.as_deref().unwrap().phone_preview.clone().unwrap();
        let grip = find(&h, FormPart { item: DialogItem::ToolPreview, target: FormTarget::Grip(preview.insert_index) }).expect("picked tool tile");
        let row = find(&h, FormPart { item: DialogItem::ToolChoices, target: FormTarget::Option(1) }).expect("list row");
        let (start, finger) = (PhoneHarness::center(grip), PhoneHarness::center(row));
        let _ = h.touch(9, PointerPhase::Down, start, 2);
        let _ = h.touch(9, PointerPhase::Move, [start[0] + 6.0, start[1] + 6.0], 16);
        let _ = h.touch(9, PointerPhase::Move, finger, 16);
        let built = h.frame();
        let top = built.scene.display_list.commands.iter().rev().find(|cmd| cmd.local_bounds().contains(finger)).expect("paint under the finger");
        let bounds = top.local_bounds();
        assert!((bounds.width - grip.width).abs() < 0.5 && (bounds.height - grip.height).abs() < 0.5,
            "{viewport:?}: the lifted tile is the topmost paint under the finger, not {top:?}");
        let released: Vec<_> = h.touch(9, PointerPhase::Up, finger, 16).into_ui_actions().collect();
        assert!(released.is_empty(), "{viewport:?}: letting go over the list cancels: {released:?}");
    }
}

#[test]
fn insert_tools_page_shares_the_new_drawing_page_surface_and_header_buttons() {
    use crate::dialogs::DialogItem;
    use layer_ui::DialogHeaderAction;
    fn page_look(h: &mut PhoneHarness) -> Vec<String> {
        let built = h.frame();
        let layout = h.host.latest_layout();
        let button = |action| layout.hits.iter().find_map(|(rect, hit)| {
            layout.parts.form_part(*hit).filter(|p| p.item == DialogItem::Header(action)).map(|_| *rect)
        }).unwrap_or_else(|| panic!("{action:?} header button"));
        let topmost = |point: [f32; 2]| built.scene.display_list.commands.iter().rev()
            .find(|cmd| !matches!(cmd, DrawCmd::TextRun(_) | DrawCmd::Icon { .. } | DrawCmd::QuadSdf { fill: [_, _, _, 0.0], .. }) && cmd.local_bounds().contains(point))
            .map(|cmd| match cmd { DrawCmd::QuadSdf { fill, .. } => format!("fill {fill:?}"), other => format!("{other:?}") })
            .expect("paint under the point");
        let (cancel, confirm) = (button(DialogHeaderAction::Cancel), button(DialogHeaderAction::Primary));
        let beside = [cancel.max_x() + 4.0, cancel.y + cancel.height * 0.5];
        vec![topmost(beside), topmost([cancel.x + 2.0, cancel.y + cancel.height * 0.5]), topmost([confirm.max_x() - 2.0, confirm.y + confirm.height * 0.5])]
    }
    for dark in [false, true] {
        for viewport in [[390.0, 844.0], [844.0, 390.0]] {
            let mut new_drawing = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
            new_drawing.dark = dark;
            new_drawing.apply([UiAction::Invoke { command: CommandId::NewDocument }, UiAction::OpenNewDrawing { screen: None, untitled: 2 }]);
            let mut add_tools = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
            add_tools.dark = dark;
            add_tools.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }]);
            let id = add_tools.snap.tool_picker.as_deref().unwrap().id;
            add_tools.apply([UiAction::Customize { action: CustomizationAction::PickerSelect { id, control: ToolbarControl::Command { command: CommandId::Select }, selected: true } }]);
            assert_eq!(page_look(&mut add_tools), page_look(&mut new_drawing),
                "dark {dark} {viewport:?}: Add Tools page background, Cancel and confirm fills match New drawing");
        }
    }
}

#[test]
fn insert_tools_preview_and_list_keep_the_page_bottom_padding() {
    use crate::dialogs::DialogItem;
    use layer_ui_kit::components::form::FormTarget;
    let pad = layer_ui_kit::CapyTheme::dark_default().metrics.form.sheet_margin;
    for platform in [Platform::Android, Platform::Web] {
        for viewport in [[390.0, 844.0], [844.0, 390.0]] {
            let mut h = PhoneHarness::new(platform, viewport, 1.0, WorkspacePreset::Painter);
            h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }]);
            let picker = h.snap.tool_picker.clone().unwrap();
            let page = |h: &PhoneHarness| {
                let layout = h.host.latest_layout();
                layout.hits.iter().find_map(|(r, hit)| layout.parts.with_overlay(*hit, |p| (*p == crate::overlays::OverlayPart::DialogCard).then_some(*r)).flatten())
                    .expect("Add Tools page card")
            };
            for choice in picker.choices.iter().filter(|c| !c.selected && !picker.disabled.contains(&c.control)).take(10) {
                h.apply([UiAction::Customize { action: CustomizationAction::PickerSelect { id: picker.id, control: choice.control, selected: true } }]);
                let _ = h.frame();
                let layout = h.host.latest_layout();
                let tiles = layout.hits.iter()
                    .filter(|(_, hit)| layout.parts.form_part(**hit).is_some_and(|p| p.item == DialogItem::ToolPreview))
                    .map(|(r, _)| *r)
                    .reduce(ctk_scene::Rect::union)
                    .expect("preview tiles");
                let page = page(&h);
                assert!(page.max_y() - tiles.max_y() >= pad - 0.5, "{platform:?} {viewport:?}: preview {tiles:?} keeps the page {page:?} {pad} px bottom padding");
            }
            h.apply([UiAction::Customize { action: CustomizationAction::PickerSearch { id: picker.id, query: "layer".into() } }]);
            let (shown, note) = h.snap.tool_picker.as_deref().map(|p| (p.choices.len(), p.selected_label.clone())).unwrap();
            let _ = h.frame();
            let page = page(&h);
            let last_row = |h: &PhoneHarness| {
                let layout = h.host.latest_layout();
                layout.hits.iter().filter_map(|(r, hit)| match layout.parts.form_part(*hit) {
                    Some(p) if p.item == DialogItem::ToolChoices => match p.target { FormTarget::Option(i) => Some((i, *r)), _ => None },
                    _ => None,
                }).max_by_key(|(i, _)| *i)
            };
            let (_, row) = last_row(&h).expect("tool rows");
            let start = [row.x + row.width * 0.5, viewport[1] - 40.0];
            let _ = h.touch(5, PointerPhase::Down, start, 2);
            for step in 1..=20 {
                let _ = h.touch(5, PointerPhase::Move, [start[0], start[1] - step as f32 * 200.0], 16);
            }
            let _ = h.touch(5, PointerPhase::Up, [start[0], start[1] - 4000.0], 16);
            for _ in 0..120 { let _ = h.frame(); }
            let built = h.frame();
            assert_eq!(last_row(&h).expect("tool rows").0, shown - 1, "{platform:?} {viewport:?}: scrolled to the last tool row");
            let end = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                DrawCmd::TextRun(run) if *run.text == *note => Some(run.rect.max_y() + world_translation(&built.scene.transforms, run.transform)[1]),
                _ => None,
            }).expect("selected count note");
            assert!((page.max_y() - end - pad).abs() <= 0.5, "{platform:?} {viewport:?}: the list ends at {end}, {pad} px above the page {page:?} bottom when scrolled to the end");
        }
    }
}

#[test]
fn phone_drawer_scroll_chain_expands_before_scrolling_and_reverses_in_one_drag() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    for _ in 0..24 {
        h.apply([UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }]);
    }
    h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]);
    let _ = h.frame();
    let key = crate::panel_ctx::scroll_keys::LAYERS;
    let open_rect = h.host.target_rect(crate::TargetQuery::Drawer).expect("Layers drawer");
    let open_h = open_rect.height;
    let expanded_h = h.layout().sheet_policy(layer_ui::PhoneSheetKind::Drawer(layer_ui::PhoneDrawerAnchor::Sheet), None, false)
        .stops.last().copied().unwrap();
    let room = expanded_h - open_h;
    assert!(room > 60.0, "portrait Layers drawer has expansion room: open={open_h} expanded={expanded_h}");

    let row = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
            panel == Panel::Layers && matches!(p, crate::panels::PanelPart::LayerRow { .. })
        }).filter(|&ok| ok).map(|_| *r)
    }).expect("visible layer row");
    let start = [row.x + row.width * 0.5, row.y + row.height * 0.5];
    let touch = PointerSource::Touch { id: 101 };
    let send = |h: &mut PhoneHarness, phase, pos| {
        h.now += 16 * MS;
        let ev = PointerEvent::from_source(touch, phase, pos, h.viewport, h.now).with_device_ns(h.now);
        h.host.dispatch_pointer(ev)
    };
    let _ = send(&mut h, PointerPhase::Down, start);
    let pull_partial = [start[0], start[1] - (room - 42.0)];
    let _ = send(&mut h, PointerPhase::Move, pull_partial);
    let _ = h.frame();
    let h_partial = h.host.target_rect(crate::TargetQuery::Drawer).expect("partial drawer").height;
    assert!((h_partial - (expanded_h - 42.0)).abs() < 1.5, "drawer grows to 42 pt shy of full: got {h_partial} vs {}", expanded_h - 42.0);
    assert_eq!(h.host.scroll_offset(key), 0.0, "list stays at 0 while drawer is partial");

    let cross_full = [pull_partial[0], pull_partial[1] - 60.0];
    let _ = send(&mut h, PointerPhase::Move, cross_full);
    let _ = h.frame();
    let h_full = h.host.target_rect(crate::TargetQuery::Drawer).expect("full drawer").height;
    assert!((h_full - expanded_h).abs() < 1.5, "60 pt pull with 42 left reaches full: got {h_full} vs {expanded_h}");
    assert!((h.host.scroll_offset(key) - 18.0).abs() < 1.5, "leftover 18 pt scrolls list in same move: got {}", h.host.scroll_offset(key));

    let reverse = [cross_full[0], cross_full[1] + 30.0];
    let _ = send(&mut h, PointerPhase::Move, reverse);
    let _ = h.frame();
    assert!(h.host.scroll_offset(key).abs() < 1.0, "30 pt reversal returns 18 pt list to 0 first: got {}", h.host.scroll_offset(key));
    let h_shrunk = h.host.target_rect(crate::TargetQuery::Drawer).expect("shrunk drawer").height;
    assert!((h_shrunk - (expanded_h - 12.0)).abs() < 1.5, "leftover 12 pt shrinks drawer in same move: got {h_shrunk} vs {}", expanded_h - 12.0);

    let re_expand = [reverse[0], reverse[1] - 24.0];
    let _ = send(&mut h, PointerPhase::Move, re_expand);
    let _ = h.frame();
    assert!((h.host.target_rect(crate::TargetQuery::Drawer).unwrap().height - expanded_h).abs() < 1.5, "second reversal returns to full");
    assert!((h.host.scroll_offset(key) - 12.0).abs() < 1.5, "leftover 12 pt scrolls list again: got {}", h.host.scroll_offset(key));

    h.now += 60 * MS;
    let up_acts: Vec<_> = send(&mut h, PointerPhase::Up, re_expand).into_ui_actions().collect();
    assert!(up_acts.is_empty(), "chained drag emits no stray clicks: {up_acts:?}");
    assert!(!h.host.has_pointer_capture(), "capture released once on Up");

    let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("grip");
    let _ = h.tap(PhoneHarness::center(grip));
    h.now += 1_000 * MS;
    let _ = h.frame();
    assert!((h.host.scroll_offset(key) - 12.0).abs() < 1.5, "collapsing with grip preserves list offset: got {}", h.host.scroll_offset(key));
    let collapsed = h.host.target_rect(crate::TargetQuery::Drawer).expect("collapsed drawer");
    let body_pt = [collapsed.x + 16.0, collapsed.max_y() - 32.0];
    let _ = send(&mut h, PointerPhase::Down, body_pt);
    let _ = send(&mut h, PointerPhase::Move, [body_pt[0], body_pt[1] + 40.0]);
    let _ = h.frame();
    assert!((h.host.scroll_offset(key) - 12.0).abs() < 1.5, "pulling down on partial drawer freezes preserved list offset");
    let after_down = h.host.target_rect(crate::TargetQuery::Drawer).unwrap();
    assert!(after_down.y > collapsed.y + 30.0, "partial drawer slides down directly: {collapsed:?} -> {after_down:?}");
    let _ = send(&mut h, PointerPhase::Cancel, [body_pt[0], body_pt[1] + 40.0]);

    let (mut ch, c_open) = open_color_drawer([390.0, 844.0], false);
    let c_exp = ch.layout().sheet_policy(layer_ui::PhoneSheetKind::Drawer(layer_ui::PhoneDrawerAnchor::Sheet), None, false)
        .stops.last().copied().unwrap();
    let c_start = [c_open.x + 16.0, c_open.max_y() - 32.0];
    let _ = send(&mut ch, PointerPhase::Down, c_start);
    let _ = send(&mut ch, PointerPhase::Move, [c_start[0], c_start[1] - (c_exp - c_open.height) - 24.0]);
    let _ = ch.frame();
    assert_eq!(color_scroll(&ch), 0.0, "content that fits once expanded consumes zero on the crossing move");
    assert!(ch.host.target_rect(crate::TargetQuery::Drawer).unwrap().height > c_exp, "fitting drawer resists past full");
    let _ = send(&mut ch, PointerPhase::Cancel, c_start);
}

#[test]
fn phone_drawer_layers_and_brushes_rows_expand_before_scrolling_while_keeping_row_swipes() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
    for _ in 0..18 {
        h.apply([UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }]);
    }
    h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]);
    let _ = h.frame();
    let sheet = h.host.target_rect(crate::TargetQuery::Drawer).expect("Layers drawer");
    let row = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
            panel == Panel::Layers && matches!(p, crate::panels::PanelPart::LayerRow { .. })
        }).filter(|&ok| ok).map(|_| *r)
    }).expect("visible layer row");
    let row_center = [row.x + row.width * 0.5, row.y + row.height * 0.5];
    let acts = pointer_drag(&mut h, PointerSource::Touch { id: 102 }, row_center, [row_center[0], row_center[1] - 140.0]);
    h.apply(acts);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let expanded = h.host.target_rect(crate::TargetQuery::Drawer).expect("expanded Layers drawer");
    assert!(expanded.height > sheet.height + 40.0, "upward drag on layer row expands Layers drawer: {sheet:?} -> {expanded:?}");

    let mut b = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    b.apply([UiAction::Phone { action: PhoneAction::Picker { picker: layer_ui::DrawerPicker::Brush { family: layer_ui::BrushSetFamily::Drawing } } }]);
    b.now += 1_000 * MS;
    let _ = b.frame();
    let picker = b.host.target_rect(crate::TargetQuery::Drawer).expect("Brushes picker");
    let brush_row = b.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        b.host.latest_layout().parts.form_part(*hit)
            .filter(|fp| matches!(fp.item, crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Library(crate::brush_library::LibraryItem::Brush(_)))))
            .map(|_| *r)
    }).expect("visible brush row");
    let b_pt = [brush_row.x + brush_row.width * 0.5, brush_row.y + brush_row.height * 0.5];
    let acts = pointer_drag(&mut b, PointerSource::Touch { id: 103 }, b_pt, [b_pt[0], b_pt[1] - 140.0]);
    b.apply(acts);
    b.now += 1_000 * MS;
    let _ = b.frame();
    let expanded_b = b.host.target_rect(crate::TargetQuery::Drawer).expect("expanded Brushes picker");
    assert!(expanded_b.height > picker.height + 40.0, "upward drag on brush row expands Brushes drawer: {picker:?} -> {expanded_b:?}");
}

#[test]
fn phone_drawer_full_swipe_to_close_matches_grip_sample_for_sample() {
    let setup_full = || {
        let (mut h, _) = open_color_drawer([390.0, 844.0], false);
        let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("grip");
        let _ = h.tap(PhoneHarness::center(grip));
        h.now += 1_000 * MS;
        let _ = h.frame();
        h
    };
    let sample_heights = |h: &mut PhoneHarness, id: u64, origin: [f32; 2], deltas: &[f32]| -> (Vec<f32>, Vec<UiAction>) {
        let src = PointerSource::Touch { id };
        let mut heights = Vec::new();
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Down, origin, h.viewport, h.now).with_device_ns(h.now));
        for &dy in deltas {
            h.now += 16 * MS;
            let pos = [origin[0], origin[1] + dy];
            let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Move, pos, h.viewport, h.now).with_device_ns(h.now));
            let _ = h.frame();
            heights.push(h.host.target_rect(crate::TargetQuery::Drawer).unwrap().height);
        }
        h.now += 16 * MS;
        let last = [origin[0], origin[1] + *deltas.last().unwrap()];
        let acts: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Up, last, h.viewport, h.now).with_device_ns(h.now))
            .into_ui_actions().collect();
        (heights, acts)
    };

    let deltas = [16.0, 48.0, 96.0, 160.0];
    let mut grip_h = setup_full();
    let grip_rect = grip_h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("grip");
    let (grip_heights, grip_acts) = sample_heights(&mut grip_h, 110, PhoneHarness::center(grip_rect), &deltas);

    let mut body_h = setup_full();
    let sheet = body_h.host.target_rect(crate::TargetQuery::Drawer).expect("full Color");
    let body_pt = [sheet.x + 40.0, sheet.y + sheet.height * 0.5];
    let (body_heights, body_acts) = sample_heights(&mut body_h, 111, body_pt, &deltas);

    for (i, (g, b)) in grip_heights.iter().zip(&body_heights).enumerate() {
        assert!((g - b).abs() < 0.5, "sample {i}: body swipe-to-close must match grip 1:1: grip={g} body={b}");
    }
    grip_h.apply(grip_acts);
    body_h.apply(body_acts);
    grip_h.now += 1_000 * MS;
    body_h.now += 1_000 * MS;
    let _ = grip_h.frame();
    let _ = body_h.frame();
    assert!((grip_h.host.target_rect(crate::TargetQuery::Drawer).unwrap().height - body_h.host.target_rect(crate::TargetQuery::Drawer).unwrap().height).abs() < 0.5,
        "partial swipe settles at the exact same stop as grip");

    let close_deltas = [16.0, 96.0, 210.0, 320.0];
    let mut grip_close_h = setup_full();
    let grip_rect2 = grip_close_h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("grip");
    let (_, grip_close_acts) = sample_heights(&mut grip_close_h, 114, PhoneHarness::center(grip_rect2), &close_deltas);
    let mut body_close_h = setup_full();
    let (_, body_close_acts) = sample_heights(&mut body_close_h, 115, body_pt, &close_deltas);
    assert!(grip_close_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })), "grip fast swipe closes");
    assert!(body_close_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })), "body fast swipe closes identically: {body_close_acts:?}");

    let setup_full_layers = || {
        let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
        for _ in 0..24 {
            h.apply([UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }]);
        }
        h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]);
        let _ = h.frame();
        let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("grip");
        let _ = h.tap(PhoneHarness::center(grip));
        h.now += 1_000 * MS;
        let _ = h.frame();
        h
    };
    let mut scrolled_h = setup_full_layers();
    let key = crate::panel_ctx::scroll_keys::LAYERS;
    let _ = scrolled_h.host.sync_scroll_offset(key, 40.0);
    let _ = scrolled_h.frame();
    let full_h = scrolled_h.host.target_rect(crate::TargetQuery::Drawer).unwrap().height;
    let layer_row = scrolled_h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        scrolled_h.host.latest_layout().parts.with_panel(*hit, |panel, p| {
            panel == Panel::Layers && matches!(p, crate::panels::PanelPart::LayerRow { .. })
        }).filter(|&ok| ok).map(|_| *r)
    }).expect("layer row");
    let pt = [layer_row.x + layer_row.width * 0.5, layer_row.y + layer_row.height * 0.5];
    let src = PointerSource::Touch { id: 112 };
    scrolled_h.now += 16 * MS;
    let _ = scrolled_h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Down, pt, scrolled_h.viewport, scrolled_h.now).with_device_ns(scrolled_h.now));
    scrolled_h.now += 16 * MS;
    let _ = scrolled_h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Move, [pt[0], pt[1] + 56.0], scrolled_h.viewport, scrolled_h.now).with_device_ns(scrolled_h.now));
    let _ = scrolled_h.frame();
    assert!(scrolled_h.host.scroll_offset(key).abs() < 0.5, "list returns to 0 first: got {}", scrolled_h.host.scroll_offset(key));
    let after_cross = scrolled_h.host.target_rect(crate::TargetQuery::Drawer).unwrap().height;
    assert!((after_cross - (full_h - 16.0)).abs() < 1.0, "post-handoff 16 pt matches grip delta 1:1: got {after_cross} vs {}", full_h - 16.0);
    scrolled_h.now += 16 * MS;
    let _ = scrolled_h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Move, [pt[0], pt[1] + 88.0], scrolled_h.viewport, scrolled_h.now).with_device_ns(scrolled_h.now));
    let _ = scrolled_h.frame();
    let after_second = scrolled_h.host.target_rect(crate::TargetQuery::Drawer).unwrap().height;
    assert!((after_second - (full_h - 48.0)).abs() < 1.0, "subsequent post-handoff sample matches grip: got {after_second} vs {}", full_h - 48.0);
    let _ = scrolled_h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Cancel, [pt[0], pt[1] + 88.0], scrolled_h.viewport, scrolled_h.now + 16 * MS).with_device_ns(scrolled_h.now + 16 * MS));

    let mut fling_h = setup_full_layers();
    let _ = fling_h.host.sync_scroll_offset(key, 60.0);
    let _ = fling_h.frame();
    let acts = pointer_drag(&mut fling_h, PointerSource::Touch { id: 113 }, pt, [pt[0], pt[1] + 40.0]);
    assert!(!acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })), "list fling reaching top must not dismiss drawer");
    fling_h.now += 1_000 * MS;
    let _ = fling_h.frame();
    assert!((fling_h.host.target_rect(crate::TargetQuery::Drawer).unwrap().height - full_h).abs() < 1.0, "list fling hitting top keeps drawer at full");
}

#[test]
fn phone_drawer_mouse_resizes_blank_body_without_panning_lists_and_wheel_scrolls_only() {
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let mut h = PhoneHarness::new(Platform::Android, [844.0, 390.0], 1.0, WorkspacePreset::Illustrator);
    let _ = h.frame();
    let more = h.host.build_accessibility_tree().nodes.into_iter().find(|(_, n)| n.author_id() == Some("settings-bar-more"))
        .and_then(|(_, n)| n.bounds().map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32)))
        .expect("settings-bar-more");
    let acts = h.tap(PhoneHarness::center(more));
    h.apply(acts);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let sheet = h.host.sheet_rect(h.now).expect("Settings Bar edge");
    let blank = [sheet.max_x() - 5.0, sheet.y + 80.0];
    assert!(drag_moves_sheet(&mut h, |h| h.host.sheet_rect(h.now), mouse, blank, [blank[0] - 80.0, blank[1]]),
        "mouse drag on blank body resizes drawer");

    let (mut ch, c_sheet) = open_color_drawer([390.0, 844.0], false);
    let list_pt = [c_sheet.x + 40.0, c_sheet.y + 20.0];
    let acts = pointer_drag(&mut ch, mouse, list_pt, [list_pt[0], list_pt[1] - 120.0]);
    ch.apply(acts);
    let _ = ch.frame();
    assert_eq!(color_scroll(&ch), 0.0, "lists never pan by mouse drag");

    let wheel_out = ch.host.scroll_event_for_scene(
        ctk::ScrollInput::new(list_pt, [0.0, 48.0], ch.now + 16 * MS),
        0,
        None,
    );
    ch.apply(wheel_out.into_ui_actions());
    let _ = ch.frame();
    assert!(color_scroll(&ch) > 10.0, "wheel scrolls list contents even at partial stop");
    assert!((ch.host.target_rect(crate::TargetQuery::Drawer).unwrap().height - c_sheet.height).abs() < 1.0, "wheel never resizes drawer");
}

#[test]
fn phone_landscape_drawer_and_menu_handle_mirrored_axes_pager_and_back_swipe() {
    for swapped in [false, true] {
        let mut h = PhoneHarness::new(Platform::Android, [844.0, 390.0], 1.0, WorkspacePreset::Illustrator);
        let switcher = SwitcherFixture::new(Platform::Android, &[
            ("paint", "Paint", WorkspacePreset::Illustrator),
            ("sketch", "Sketch", WorkspacePreset::Painter),
        ]);
        switcher.activate(&mut h, "paint");
        if swapped {
            h.apply([UiAction::Phone { action: PhoneAction::SwapSides }]);
        }
        h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
        h.now += 1_000 * MS;
        let _ = h.frame();
        let sheet = h.host.target_rect(crate::TargetQuery::Drawer).expect("landscape Color");
        let expand_dx = if swapped { 140.0 } else { -140.0 };
        let body_pt = [sheet.x + 12.0, sheet.y + 12.0];
        let acts = pointer_drag(&mut h, PointerSource::Touch { id: 120 }, body_pt, [body_pt[0] + expand_dx, body_pt[1]]);
        assert!(!acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { .. } })),
            "swapped={swapped}: landscape drawer drag must never start workspace pager: {acts:?}");
        h.apply(acts);
        h.now += 1_000 * MS;
        let _ = h.frame();
        let expanded = h.host.target_rect(crate::TargetQuery::Drawer).expect("expanded landscape Color");
        assert!(expanded.width > sheet.width + 40.0, "swapped={swapped}: landscape drawer expands along x: {sheet:?} -> {expanded:?}");

        let shrink_dx = -expand_dx;
        let body_full = [expanded.x + 12.0, expanded.y + 12.0];
        let close_acts = pointer_drag(&mut h, PointerSource::Touch { id: 121 }, body_full, [body_full[0] + shrink_dx, body_full[1]]);
        let dismissed = close_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } }));
        h.apply(close_acts);
        h.now += 1_000 * MS;
        let _ = h.frame();
        assert!(dismissed || h.host.target_rect(crate::TargetQuery::Drawer).is_none_or(|r| r.width < expanded.width - 20.0),
            "swapped={swapped}: swipe toward edge retracts landscape drawer");
    }

    let mut mh = PhoneHarness::new(Platform::Android, [844.0, 390.0], 1.0, WorkspacePreset::Painter);
    mh.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    mh.now += 1_000 * MS;
    let _ = mh.frame();
    let root_rect = mh.host.sheet_rect(mh.now).expect("landscape menu");
    let page = mh.menu_part_rect(PhoneMenuPart::Page).expect("menu page");
    let mid_pt = [page.x + page.width * 0.5, page.y + page.height * 0.5];
    assert!(drag_moves_sheet(&mut mh, |h| h.host.sheet_rect(h.now), PointerSource::Touch { id: 122 }, mid_pt, [mid_pt[0] - 120.0, mid_pt[1]]),
        "landscape root menu expands on drag left");
    assert!(drag_moves_sheet(&mut mh, |h| h.host.sheet_rect(h.now), PointerSource::Touch { id: 123 }, mid_pt, [mid_pt[0] + 120.0, mid_pt[1]]),
        "landscape root menu with no parent also shrinks on drag right");

    let subpage = mh.snap.phone_menu.as_deref().and_then(|v| v.pages.first()).and_then(|p| {
        p.sections.iter().enumerate().find_map(|(si, sec)| sec.iter().enumerate().find_map(|(ri, row)| row.target.clone().map(|route| ([si, ri], route))))
    }).expect("submenu row");
    let acts = mh.tap(PhoneHarness::center(mh.menu_part_rect(PhoneMenuPart::Row(subpage.0)).expect("submenu row")));
    mh.apply(acts);
    let _ = mh.frame();
    let sub_page = mh.menu_part_rect(PhoneMenuPart::Page).expect("subpage");
    let sub_pt = [sub_page.x + 24.0, sub_page.y + sub_page.height * 0.5];
    assert!(drag_moves_sheet(&mut mh, |h| h.host.sheet_rect(h.now), PointerSource::Touch { id: 124 }, sub_pt, [sub_pt[0] - 120.0, sub_pt[1]]),
        "landscape submenu non-back direction feeds scroll chain: root={root_rect:?}");
    let back_acts = pointer_drag(&mut mh, PointerSource::Touch { id: 125 }, sub_pt, [sub_pt[0] + sub_page.width * 0.55, sub_pt[1]]);
    assert!(back_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })),
        "landscape submenu back direction still goes back: {back_acts:?}");
}

#[test]
fn phone_drawer_scroll_chain_handles_stale_sheet_cancel_and_anywhere_in_body() {
    let (mut h, sheet) = open_color_drawer([390.0, 844.0], false);
    for (x, depth) in [(sheet.x + 40.0, 24.0), (sheet.x + 40.0, 25.0), (sheet.x + 16.0, sheet.height - 32.0)] {
        let from = [x, sheet.y + depth];
        let moved = drag_moves_sheet(&mut h, |h| h.host.target_rect(crate::TargetQuery::Drawer), PointerSource::Touch { id: 130 }, from, [from[0], from[1] - 80.0]);
        assert!(moved, "same behaviour anywhere in scrolling body at depth {depth}");
    }

    let (mut h, sheet) = open_color_drawer([390.0, 844.0], false);
    let src = PointerSource::Touch { id: 131 };
    let from = [sheet.x + 16.0, sheet.max_y() - 32.0];
    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Down, from, h.viewport, h.now).with_device_ns(h.now));
    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Move, [from[0], from[1] - 60.0], h.viewport, h.now).with_device_ns(h.now));
    let _ = h.frame();
    h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]);
    let _ = h.frame();
    let layers_before = h.host.target_rect(crate::TargetQuery::Drawer).expect("replaced Layers drawer");
    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Move, [from[0], from[1] - 180.0], h.viewport, h.now).with_device_ns(h.now));
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Up, [from[0], from[1] - 180.0], h.viewport, h.now + 16 * MS).with_device_ns(h.now + 16 * MS));
    let _ = h.frame();
    let layers_after = h.host.target_rect(crate::TargetQuery::Drawer).expect("Layers drawer untouched");
    assert!((layers_after.height - layers_before.height).abs() < 1.0, "stale drag never moves replacement sheet");
    assert!(!h.host.has_pointer_capture(), "stale drag releases capture");
}

#[test]
fn phone_menu_back_swipe_rtl_wobble_taps_sole_stop_landscape_close_and_ios_edge_back() {
    for swapped in [false, true] {
        let mut ios = PhoneHarness::new(Platform::Ios, [844.0, 390.0], 1.0, WorkspacePreset::Illustrator);
        if swapped {
            ios.apply([UiAction::Phone { action: PhoneAction::SwapSides }]);
        }
        assert!(ios.host.editor_edge_back().is_some(), "swapped={swapped}: iOS edge Back enabled before drawer opens");
        ios.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
        ios.now += 1_000 * MS;
        let _ = ios.frame();
        let drawer = ios.host.target_rect(crate::TargetQuery::Drawer).expect("landscape Color drawer");
        if swapped {
            assert!(drawer.x <= 12.0, "swapped=true opens landscape left drawer: {drawer:?}");
        }
        assert!(ios.host.editor_edge_back().is_none(), "swapped={swapped}: iOS editor_edge_back stays disabled over landscape drawer");
        ios.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
        ios.now += 1_000 * MS;
        let _ = ios.frame();
        assert!(ios.host.editor_edge_back().is_some(), "swapped={swapped}: iOS editor_edge_back resumes once drawer closes");
    }

    let first_submenu_row = |h: &PhoneHarness| -> [usize; 2] {
        h.snap.phone_menu.as_deref().and_then(|v| v.pages.first()).and_then(|p| {
            p.sections.iter().enumerate().find_map(|(si, sec)| {
                sec.iter().enumerate().find_map(|(ri, row)| row.target.is_some().then_some([si, ri]))
            })
        }).expect("submenu row")
    };

    {
        let mut ph = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
        ph.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        ph.now += 1_000 * MS;
        let _ = ph.frame();
        let row_id = first_submenu_row(&ph);
        let row_rect = ph.menu_part_rect(PhoneMenuPart::Row(row_id)).expect("portrait submenu row");
        let center = PhoneHarness::center(row_rect);
        let wobble_src = PointerSource::Touch { id: 140 };
        ph.now += 16 * MS;
        let _ = ph.host.dispatch_pointer(PointerEvent::from_source(wobble_src, PointerPhase::Down, center, ph.viewport, ph.now).with_device_ns(ph.now));
        ph.now += 16 * MS;
        let _ = ph.host.dispatch_pointer(PointerEvent::from_source(wobble_src, PointerPhase::Move, [center[0] + 4.0, center[1]], ph.viewport, ph.now).with_device_ns(ph.now));
        ph.now += 16 * MS;
        let wobble_acts: Vec<_> = ph.host.dispatch_pointer(PointerEvent::from_source(wobble_src, PointerPhase::Up, [center[0] + 4.0, center[1]], ph.viewport, ph.now).with_device_ns(ph.now))
            .into_ui_actions().collect();
        assert!(wobble_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuSelect { .. } })),
            "portrait menu row tap with sub-slop horizontal wobble still activates: {wobble_acts:?}");
        ph.apply(wobble_acts);
        let _ = ph.frame();
        let sub_page = ph.menu_part_rect(PhoneMenuPart::Page).expect("portrait subpage");
        let sub_pt = [sub_page.x + 24.0, sub_page.y + sub_page.height * 0.5];
        let back_acts = pointer_drag(&mut ph, PointerSource::Touch { id: 141 }, sub_pt, [sub_pt[0] + sub_page.width * 0.55, sub_pt[1]]);
        assert!(back_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })),
            "portrait menu back swipe with parent page still goes back: {back_acts:?}");
    }

    for (rtl, swapped) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut mh = PhoneHarness::new(Platform::Android, [844.0, 390.0], 1.0, WorkspacePreset::Painter);
        mh.host.set_window_chrome(ctk::WindowChromeState::default().with_rtl(rtl));
        if swapped {
            mh.apply([UiAction::Phone { action: PhoneAction::SwapSides }]);
        }
        mh.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        mh.now += 1_000 * MS;
        let _ = mh.frame();

        let page = mh.menu_part_rect(PhoneMenuPart::Page).expect("landscape root menu page");
        let mid = PhoneHarness::center(page);
        let expand_dx = if swapped { 120.0 } else { -120.0 };
        assert!(drag_moves_sheet(&mut mh, |h| h.host.sheet_rect(h.now), PointerSource::Touch { id: 142 }, mid, [mid[0] + expand_dx, mid[1]]),
            "rtl={rtl} swapped={swapped}: landscape root menu expands on drag inward");
        assert!(drag_moves_sheet(&mut mh, |h| h.host.sheet_rect(h.now), PointerSource::Touch { id: 143 }, mid, [mid[0] - expand_dx, mid[1]]),
            "rtl={rtl} swapped={swapped}: landscape root menu retracts on drag toward edge");

        let row_id = first_submenu_row(&mh);
        let row_rect = mh.menu_part_rect(PhoneMenuPart::Row(row_id)).expect("landscape submenu row");
        let r_center = PhoneHarness::center(row_rect);
        let wobble_src = PointerSource::Touch { id: 144 };
        mh.now += 16 * MS;
        let _ = mh.host.dispatch_pointer(PointerEvent::from_source(wobble_src, PointerPhase::Down, r_center, mh.viewport, mh.now).with_device_ns(mh.now));
        mh.now += 16 * MS;
        let _ = mh.host.dispatch_pointer(PointerEvent::from_source(wobble_src, PointerPhase::Move, [r_center[0] + 4.0, r_center[1]], mh.viewport, mh.now).with_device_ns(mh.now));
        mh.now += 16 * MS;
        let wobble_acts: Vec<_> = mh.host.dispatch_pointer(PointerEvent::from_source(wobble_src, PointerPhase::Up, [r_center[0] + 4.0, r_center[1]], mh.viewport, mh.now).with_device_ns(mh.now))
            .into_ui_actions().collect();
        assert!(wobble_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuSelect { .. } })),
            "rtl={rtl} swapped={swapped}: landscape menu row tap with sub-slop horizontal wobble activates: {wobble_acts:?}");
        mh.apply(wobble_acts);
        let _ = mh.frame();

        for full in [false, true] {
            if full {
                let grip = mh.menu_part_rect(PhoneMenuPart::Grip).expect("menu grip");
                let _ = mh.tap(PhoneHarness::center(grip));
                mh.now += 1_000 * MS;
                let _ = mh.frame();
            }
            let sub_page = mh.menu_part_rect(PhoneMenuPart::Page).expect("landscape subpage");
            let back_sign = if rtl { -1.0f32 } else { 1.0f32 };
            let non_back_dx = -back_sign * 120.0;
            let start_x = if rtl { sub_page.max_x() - 24.0 } else { sub_page.x + 24.0 };
            let sub_pt = [start_x, sub_page.y + sub_page.height * 0.5];
            let sheet_before = mh.host.sheet_rect(mh.now).expect("submenu edge");
            let moved_non_back = drag_moves_sheet(
                &mut mh,
                |h| h.host.sheet_rect(h.now),
                PointerSource::Touch { id: 145 },
                [sub_page.x + sub_page.width * 0.5, sub_pt[1]],
                [sub_page.x + sub_page.width * 0.5 + non_back_dx, sub_pt[1]],
            );
            assert!(moved_non_back, "rtl={rtl} swapped={swapped} full={full}: non-back direction moves landscape submenu sheet from {sheet_before:?}");

            if !full {
                let first_sub_row = mh.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                    matches!(mh.host.latest_layout().parts.phone_menu(*hit), Some(PhoneMenuPart::Row(_))).then_some(*r)
                });
                if let Some(sr) = first_sub_row {
                    let sc = PhoneHarness::center(sr);
                    let ws = PointerSource::Touch { id: 146 };
                    mh.now += 16 * MS;
                    let _ = mh.host.dispatch_pointer(PointerEvent::from_source(ws, PointerPhase::Down, sc, mh.viewport, mh.now).with_device_ns(mh.now));
                    mh.now += 16 * MS;
                    let _ = mh.host.dispatch_pointer(PointerEvent::from_source(ws, PointerPhase::Move, [sc[0] + back_sign * 4.0, sc[1]], mh.viewport, mh.now).with_device_ns(mh.now));
                    mh.now += 16 * MS;
                    let sub_wobble: Vec<_> = mh.host.dispatch_pointer(PointerEvent::from_source(ws, PointerPhase::Up, [sc[0] + back_sign * 4.0, sc[1]], mh.viewport, mh.now).with_device_ns(mh.now))
                        .into_ui_actions().collect();
                    assert!(!sub_wobble.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })),
                        "rtl={rtl} swapped={swapped}: sub-slop wobble on subpage row never triggers back swipe");
                }
            }

            let back_acts = pointer_drag(
                &mut mh,
                PointerSource::Touch { id: 147 },
                sub_pt,
                [sub_pt[0] + back_sign * sub_page.width * 0.55, sub_pt[1]],
            );
            assert!(back_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })),
                "rtl={rtl} swapped={swapped} full={full}: back direction goes back: {back_acts:?}");
            if !full {
                mh.apply(back_acts);
                let _ = mh.frame();
                let acts = mh.tap(PhoneHarness::center(mh.menu_part_rect(PhoneMenuPart::Row(row_id)).expect("re-enter submenu")));
                mh.apply(acts);
                let _ = mh.frame();
            }
        }
    }

    {
        let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
        h.apply([UiAction::Invoke { command: CommandId::PenPressure }]);
        h.now += 1_000 * MS;
        let _ = h.frame();
        let policy = h.layout().sheet_policy(layer_ui::PhoneSheetKind::Calibration, None, false);
        assert_eq!(policy.stops.len(), 2, "Calibration is a sole-open-stop sheet: {:?}", policy.stops);
        let sheet = h.host.sheet_rect(h.now).expect("Calibration edge");
        let body_pt = [sheet.x + 8.0, sheet.max_y() - 80.0];
        assert!(!top_hit(&h, body_pt).is_some_and(|hit| crate::phone::is_sheet_grip(&h.host.latest_layout().parts, hit)), "Calibration body point is not grip");
        let src = PointerSource::Touch { id: 148 };
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Down, body_pt, h.viewport, h.now).with_device_ns(h.now));
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Move, [body_pt[0], body_pt[1] + 50.0], h.viewport, h.now).with_device_ns(h.now));
        let _ = h.frame();
        let moved = h.host.sheet_rect(h.now).expect("shrunk Calibration");
        assert!(moved.y > sheet.y + 30.0, "sole-open-stop sheet retracts directly from open: {sheet:?} -> {moved:?}");
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Cancel, [body_pt[0], body_pt[1] + 50.0], h.viewport, h.now).with_device_ns(h.now));
        h.now += 1_000 * MS;
        let _ = h.frame();
        let restored = h.host.sheet_rect(h.now).expect("restored Calibration");
        assert!((restored.y - sheet.y).abs() < 1.0, "cancel restores sole-open-stop sheet: {sheet:?} -> {restored:?}");
    }

    for swapped in [false, true] {
        let setup_full_landscape = || {
            let mut h = PhoneHarness::new(Platform::Android, [844.0, 390.0], 1.0, WorkspacePreset::Illustrator);
            if swapped {
                h.apply([UiAction::Phone { action: PhoneAction::SwapSides }]);
            }
            h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
            h.now += 1_000 * MS;
            let _ = h.frame();
            let grip = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("landscape grip");
            let _ = h.tap(PhoneHarness::center(grip));
            h.now += 1_000 * MS;
            let _ = h.frame();
            h
        };
        let close_sign = if swapped { -1.0f32 } else { 1.0f32 };
        let sample_widths = |h: &mut PhoneHarness, id: u64, origin: [f32; 2], deltas: &[f32]| -> (Vec<f32>, Vec<UiAction>) {
            let src = PointerSource::Touch { id };
            let mut widths = Vec::new();
            h.now += 16 * MS;
            let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Down, origin, h.viewport, h.now).with_device_ns(h.now));
            for &dx in deltas {
                h.now += 16 * MS;
                let pos = [origin[0] + close_sign * dx, origin[1]];
                let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Move, pos, h.viewport, h.now).with_device_ns(h.now));
                let _ = h.frame();
                widths.push(h.host.target_rect(crate::TargetQuery::Drawer).unwrap().width);
            }
            h.now += 16 * MS;
            let last = [origin[0] + close_sign * *deltas.last().unwrap(), origin[1]];
            let acts: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Up, last, h.viewport, h.now).with_device_ns(h.now))
                .into_ui_actions().collect();
            (widths, acts)
        };
        let deltas = [16.0, 48.0, 96.0, 140.0];
        let mut grip_h = setup_full_landscape();
        let grip = grip_h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("grip");
        let (grip_w, _) = sample_widths(&mut grip_h, 150, PhoneHarness::center(grip), &deltas);

        let mut body_h = setup_full_landscape();
        let sheet = body_h.host.target_rect(crate::TargetQuery::Drawer).expect("full landscape Color");
        let body_pt = [sheet.x + 16.0, sheet.y + 16.0];
        let (body_w, _) = sample_widths(&mut body_h, 151, body_pt, &deltas);
        for (i, (g, b)) in grip_w.iter().zip(&body_w).enumerate() {
            assert!((g - b).abs() < 0.5, "swapped={swapped} sample {i}: landscape body swipe-to-close must match grip 1:1: grip={g} body={b}");
        }

        let fast = [16.0, 96.0, 210.0, 320.0];
        let mut fast_body = setup_full_landscape();
        let (_, fast_acts) = sample_widths(&mut fast_body, 152, body_pt, &fast);
        assert!(fast_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet { .. } })),
            "swapped={swapped}: landscape fast body swipe closes: {fast_acts:?}");
    }
}

#[test]
fn insert_tools_preview_backing_is_a_list_card_on_the_page() {
    use crate::dialogs::DialogItem;
    use layer_ui_kit::components::form::FormTarget;
    for dark in [false, true] {
        for viewport in [[390.0, 844.0], [844.0, 390.0]] {
            let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
            h.dark = dark;
            h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }]);
            let built = h.frame();
            let layout = h.host.latest_layout();
            let hits = |pick: &dyn Fn(FormTarget, DialogItem) -> bool| layout.hits.iter()
                .filter(|(_, hit)| layout.parts.form_part(**hit).is_some_and(|p| pick(p.target, p.item)))
                .map(|(r, _)| *r)
                .reduce(ctk_scene::Rect::union);
            let tiles = hits(&|_, item| item == DialogItem::ToolPreview).expect("preview tiles");
            let row = hits(&|target, item| item == DialogItem::ToolChoices && target == FormTarget::Option(0)).expect("first tool row");
            let fills: Vec<_> = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                DrawCmd::QuadSdf { rect, fill, transform, .. } if fill[3] > 0.0 => {
                    let [dx, dy] = world_translation(&built.scene.transforms, *transform);
                    Some((rect.translate(dx, dy), *fill))
                }
                _ => None,
            }).collect();
            let covers = |inner: ctk_scene::Rect| fills.iter()
                .filter(|(r, _)| r.width < viewport[0] - 1.0 && r.contains([inner.x + 0.5, inner.y + 0.5]) && r.contains([inner.max_x() - 0.5, inner.max_y() - 0.5]))
                .max_by(|a, b| (a.0.width * a.0.height).total_cmp(&(b.0.width * b.0.height)))
                .map(|(_, fill)| *fill);
            let page = fills.iter().find(|(r, _)| r.width >= viewport[0] - 1.0 && r.height >= viewport[1] - 1.0).map(|(_, fill)| *fill).expect("page surface");
            let backing = covers(tiles).expect("preview backing card");
            assert_ne!(backing, page, "dark {dark} {viewport:?}: the preview backing stands out from the page");
            assert_eq!(Some(backing), covers(row), "dark {dark} {viewport:?}: the preview backing uses the list card fill");
        }
    }
}

#[test]
fn phone_menu_file_drawings_row_tap_opens_drawings_page_and_stays_open() {
    let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    let _ = h.frame();

    let view = h.snap.phone_menu.as_deref().expect("open phone menu").clone();
    let root = h.snap.layout.phone.menu_navigation.current();
    let root_page = view.pages.iter().find(|p| p.id == root).expect("root page");
    let file_route = layer_ui::PhoneMenuRoute { page: Some(layer_ui::MenuPageId::Application(layer_ui::ApplicationMenu::File)), path: Vec::new() };
    let file_pos = root_page.sections.iter().enumerate().find_map(|(si, section)| {
        section.iter().enumerate().find_map(|(ri, row)| (row.target.as_ref() == Some(&file_route)).then_some([si, ri]))
    }).expect("File row");
    let file_acts = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(file_pos)).expect("File row hit")));
    h.apply(file_acts);
    let _ = h.frame();
    assert_eq!(h.snap.layout.phone.menu_navigation.current(), file_route);

    let view = h.snap.phone_menu.as_deref().expect("File page phone menu").clone();
    let file_page = view.pages.iter().find(|p| p.id == file_route).expect("File page");
    let drawings_pos = file_page.sections.iter().enumerate().find_map(|(si, section)| {
        section.iter().enumerate().find_map(|(ri, row)| {
            matches!(
                row.action.as_ref(),
                Some(UiAction::Phone { action: PhoneAction::MenuActivate { action, .. } })
                    if matches!(**action, UiAction::Invoke { command: CommandId::Drawings })
            ).then_some([si, ri])
        })
    }).expect("File -> Drawings row");
    let list_vp = h.host.latest_layout().scroll_bindings
        .get(&crate::panel_ctx::scroll_keys::OverlayScroll::PhoneMenu.key())
        .expect("menu scroll viewport")
        .viewport_rect;
    let drawings_rect = (0..20).find_map(|_| {
        if let Some(r) = h.menu_part_rect(PhoneMenuPart::Row(drawings_pos))
            && r.y >= list_vp.y
            && r.max_y() <= list_vp.max_y()
        {
            return Some(r);
        }
        let start = PhoneHarness::center(list_vp);
        let _ = h.touch(40, PointerPhase::Down, start, 16);
        let _ = h.touch(40, PointerPhase::Move, [start[0], start[1] - 120.0], 16);
        let _ = h.touch(40, PointerPhase::Up, [start[0], start[1] - 120.0], 16);
        for _ in 0..8 { let _ = h.frame(); }
        None
    }).expect("File -> Drawings row visible after scrolling");
    let drawings_acts = h.tap(PhoneHarness::center(drawings_rect));
    h.apply(drawings_acts);
    let _ = h.frame();

    assert!(h.snap.layout.phone.menu, "tapping File -> Drawings must keep the phone menu open");
    assert_eq!(h.snap.active_phone_sheet, Some(layer_ui::PhoneSheetKind::Menu));
    assert_eq!(
        h.snap.layout.phone.menu_navigation.current(),
        layer_ui::PhoneMenuRoute { page: Some(layer_ui::MenuPageId::Drawings), path: Vec::new() },
    );

    let back_acts = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Back).expect("Drawings Back hit")));
    h.apply(back_acts);
    let _ = h.frame();
    assert_eq!(h.snap.layout.phone.menu_navigation.current().page, None);
}

#[test]
fn queued_taller_sheet_frame_does_not_overwrite_presented_sheet_outline() {
    let (mut h, open_rect) = open_color_drawer([390.0, 844.0], false);
    h.host.record_submitted_scene(1);
    h.host.ack_scene_presented(1);
    let grip_pt = [open_rect.x + open_rect.width * 0.5, open_rect.y + 8.0];
    let src = PointerSource::Touch { id: 101 };
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Down, grip_pt, h.viewport, h.now).with_device_ns(h.now));
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Up, grip_pt, h.viewport, h.now + 16 * MS).with_device_ns(h.now + 16 * MS));
    h.now += 1_000 * MS;
    let _ = h.frame();
    h.host.record_submitted_scene(2);
    let queued_rect = h.host.sheet_rect(h.now).expect("queued expanded sheet");
    assert!(queued_rect.y + 40.0 < open_rect.y, "queued frame is taller: open={open_rect:?} queued={queued_rect:?}");
    let mid_y = (open_rect.y + queued_rect.y) * 0.5;
    let bar = h.snap.phone_bar.as_deref().expect("phone bar").clone();
    let tile_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(bar.tiles[0].id)).expect("grid tile"));
    let ev = PointerEvent::from_source(PointerSource::Touch { id: 102 }, PointerPhase::Down, tile_pt, h.viewport, h.now + 32 * MS).with_device_ns(h.now + 32 * MS);
    let out = h.host.dispatch_pointer_for_scene(ev, 1, None);
    let presented_bounds = out.ops.iter().find_map(|op| match op {
        AppOutputOp::Action(crate::SessionCommand::Chrome { facts, .. }) => facts.content_drawer,
        _ => None,
    }).expect("presented chrome facts content_drawer");
    assert!(
        !presented_bounds.contains(open_rect.x + 40.0, mid_y),
        "presented frame outline must stay at y={} instead of queued y={}: got {presented_bounds:?}",
        open_rect.y,
        queued_rect.y,
);
}

#[test]
fn phone_sheet_outside_contact_and_body_chain_reject_second_source() {
    let send = |h: &mut PhoneHarness, source: PointerSource, phase: PointerPhase, pos: [f32; 2]| {
        h.now += 16 * MS;
        let acts: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(source, phase, pos, h.viewport, h.now).with_device_ns(h.now)).into_ui_actions().collect();
        h.apply(acts);
    };
    let height = |h: &mut PhoneHarness| { let _ = h.frame(); h.host.target_rect(crate::TargetQuery::Drawer).expect("sheet").height };
    let grab_outside = |h: &mut PhoneHarness, source: PointerSource, at: [f32; 2], candidate: &ctk_scene::PresentedEdgeCandidate| {
        let down_ns = h.now + 16 * MS;
        h.now = down_ns + 16 * MS;
        let begin = h.host.begin_edge_claim(test_edge_claim(source, candidate, at, down_ns, [at[0], at[1] - 16.0], h.now), h.viewport, 0, None, h.now);
        let consumed = begin.consumed;
        let acts: Vec<_> = begin.into_ui_actions().collect();
        h.apply(acts);
        consumed
    };
    let (a_src, b_src) = (PointerSource::Touch { id: 170 }, PointerSource::Touch { id: 171 });

    let (mut h, sheet) = open_color_drawer([390.0, 844.0], false);
    let above = [sheet.x + 40.0, sheet.y - 12.0];
    let candidate = h.frame().scene.hit_regions.edge_candidate().expect("outside edge candidate").clone();
    assert!(grab_outside(&mut h, a_src, above, &candidate), "A claims the outside grab");
    send(&mut h, a_src, PointerPhase::Move, [above[0], above[1] - 32.0]);
    let after_a_move = height(&mut h);
    assert!(after_a_move > sheet.height + 20.0, "A moved sheet upward: {} -> {after_a_move}", sheet.height);

    let body_pt = [sheet.x + 20.0, sheet.max_y() - 32.0];
    send(&mut h, b_src, PointerPhase::Down, body_pt);
    send(&mut h, b_src, PointerPhase::Move, [body_pt[0], body_pt[1] - 120.0]);
    let during_b = height(&mut h);
    assert!((during_b - after_a_move).abs() < 0.5, "B body drag must not move A-held sheet: {after_a_move} vs {during_b}");
    send(&mut h, b_src, PointerPhase::Up, [body_pt[0], body_pt[1] - 120.0]);
    let after_b_up = height(&mut h);
    assert!((after_b_up - after_a_move).abs() < 0.5, "B Up must not release or alter A-held sheet: {after_a_move} vs {after_b_up}");

    send(&mut h, a_src, PointerPhase::Move, [above[0], above[1] - 64.0]);
    let after_a_move2 = height(&mut h);
    assert!(after_a_move2 > after_a_move + 20.0, "A still owns track after B's drag: {after_a_move} -> {after_a_move2}");
    send(&mut h, a_src, PointerPhase::Up, [above[0], above[1] - 64.0]);
    h.now += 1_000 * MS;
    let _ = h.frame();
    assert!(!h.host.has_pointer_capture(), "only A releases the track");

    let (mut h2, sheet2) = open_color_drawer([390.0, 844.0], false);
    let above2 = [sheet2.x + 40.0, sheet2.y - 12.0];
    let candidate2 = h2.frame().scene.hit_regions.edge_candidate().expect("outside edge candidate").clone();
    let body2 = [sheet2.x + 20.0, sheet2.max_y() - 32.0];
    send(&mut h2, b_src, PointerPhase::Down, body2);
    send(&mut h2, b_src, PointerPhase::Move, [body2[0], body2[1] - 50.0]);
    let after_b1 = height(&mut h2);
    assert!(after_b1 > sheet2.height + 35.0);
    assert!(!grab_outside(&mut h2, a_src, above2, &candidate2), "A outside grab refused while B holds the chain");
    send(&mut h2, a_src, PointerPhase::Up, above2);
    let after_a_try = height(&mut h2);
    assert!((after_a_try - after_b1).abs() < 0.5, "A Up must not cancel B chain as a tap: {after_b1} vs {after_a_try}");
    send(&mut h2, b_src, PointerPhase::Move, [body2[0], body2[1] - 90.0]);
    let after_b2 = height(&mut h2);
    assert!(after_b2 > after_b1 + 25.0, "B continues driving sheet after A attempt: {after_b1} -> {after_b2}");
    send(&mut h2, b_src, PointerPhase::Up, [body2[0], body2[1] - 90.0]);
    assert!(!h2.host.has_pointer_capture());
}

#[test]
fn steer43_finding1_layers_accepts_fresh_grip_drag_after_replacing_color() {
    use ctk::{PointerEvent, PointerPhase, PointerSource};
    const MS: u64 = 1_000_000;
    let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Illustrator);
    for _ in 0..10 {
        h.session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    }
    h.publish();
    h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
    h.now += 1_000 * MS;
    let _ = h.frame();

    let drawer = h.host.target_rect(crate::TargetQuery::Drawer).expect("Color drawer");
    let from = [drawer.x + 16.0, drawer.max_y() - 32.0];
    let src1 = PointerSource::Touch { id: 1 };
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src1, PointerPhase::Down, from, h.viewport, h.now).with_device_ns(h.now));
    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src1, PointerPhase::Move, [from[0], from[1] - 60.0], h.viewport, h.now).with_device_ns(h.now));
    let _ = h.frame();

    h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]);
    let _ = h.frame();
    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src1, PointerPhase::Up, [from[0], from[1] - 60.0], h.viewport, h.now).with_device_ns(h.now));
    h.now += 1_000 * MS;
    let _ = h.frame();
    assert!(!h.host.has_pointer_capture());

    let before_h = h.host.target_rect(crate::TargetQuery::Drawer).expect("Layers drawer").height;
    let grip2 = h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).expect("Layers grip");
    let c2 = PhoneHarness::center(grip2);
    let src2 = PointerSource::Touch { id: 2 };
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src2, PointerPhase::Down, c2, h.viewport, h.now).with_device_ns(h.now));
    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src2, PointerPhase::Move, [c2[0], c2[1] - 80.0], h.viewport, h.now).with_device_ns(h.now));
    let _ = h.frame();
    let after_h = h.host.target_rect(crate::TargetQuery::Drawer).expect("Layers drawer after fresh drag").height;
    assert!(after_h > before_h + 40.0, "fresh 80 pt grip drag must move Layers after replacing Color: {before_h} -> {after_h}");
    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src2, PointerPhase::Up, [c2[0], c2[1] - 80.0], h.viewport, h.now).with_device_ns(h.now));
}

#[test]
fn steer43_finding4_scroll_limit_is_independent_of_queued_vs_displayed_frame() {
    use ctk::{PointerEvent, PointerPhase, PointerSource};
    const MS: u64 = 1_000_000;
    let run = |use_queued_seq: bool| -> f32 {
        let mut h = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Illustrator);
        h.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }]);
        h.now += 1_000 * MS;
        let _ = h.frame();
        h.host.record_submitted_scene(1);
        h.host.ack_scene_presented(1);
        let open_r = h.host.target_rect(crate::TargetQuery::Drawer).expect("Color open");
        let full_h = h.layout().sheet_policy(layer_ui::PhoneSheetKind::Drawer(layer_ui::PhoneDrawerAnchor::Sheet), None, false)
            .stops.last().copied().unwrap();
        let body = [open_r.x + 16.0, open_r.max_y() - 32.0];
        let src = PointerSource::Touch { id: 1 };
        let grow1 = (full_h - open_r.height - 42.0).max(40.0);
        let _ = h.host.dispatch_pointer(
            PointerEvent::from_source(src, PointerPhase::Down, body, h.viewport, h.now).with_device_ns(h.now),
        );
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(
            PointerEvent::from_source(src, PointerPhase::Move, [body[0], body[1] - grow1], h.viewport, h.now).with_device_ns(h.now),
        );
        let _ = h.frame();
        let mid_h = h.host.sheet_rect(h.now).expect("Color mid").height;
        assert!((mid_h - (full_h - 42.0)).abs() < 4.0, "expected Color to grow to ~{} (42 left), got {mid_h}", full_h - 42.0);
        h.host.record_submitted_scene(2);
        if !use_queued_seq {
            h.host.ack_scene_presented(2);
        }
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(
            PointerEvent::from_source(src, PointerPhase::Move, [body[0], body[1] - grow1 - 60.0], h.viewport, h.now).with_device_ns(h.now),
        );
        h.host.scroll_offset(crate::panel_ctx::scroll_keys::OverlayScroll::PhoneDrawer.key())
    };
    let queued_scroll = run(true);
    let displayed_scroll = run(false);
    assert!(
        queued_scroll <= 0.5 && displayed_scroll <= 0.5 && (queued_scroll - displayed_scroll).abs() < 0.5,
        "scroll limit must not depend on queued ({queued_scroll}) vs displayed ({displayed_scroll}) frame"
    );
}

#[test]
fn phone_brush_editor_scales_all_controls_to_medium_in_portrait_and_landscape() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushLibraryAction, BrushSetFamily, BrushSettingsAction, BrushSettingsSection, DrawerPicker, PenInput, ToolOption};
    use layer_ui_kit::components::form::FormTarget;

    let phone_scale = PhoneLayout::drawer_scale();
    let expected_control = phone_scale.layer_action_button();
    let expected_icon = phone_scale.icon_size();
    let expected_btn_hit = phone_scale.header_button_hit();
    let expected_strip_h = phone_scale.row_height();
    let expected_slider_h = layer_ui_kit::CAPY_METRICS.for_drawer(phone_scale).slider_row_height();
    let expected_pen_btn_h = (layer_ui_kit::components::number_row::EDITOR_PEN_HEIGHT * phone_scale.factor()).round();
    let expected_eye_w = (layer_ui_kit::CAPY_METRICS.form.eye_width * phone_scale.factor()).round();
    let expected_input_btn = (layer_ui_kit::CAPY_METRICS.form.input_button * phone_scale.factor()).round();
    let expected_well_tile = (layer_ui_kit::CAPY_METRICS.form.well_tile[0] * phone_scale.factor()).round();
    let expected_toggle_w = (layer_ui_kit::CAPY_METRICS.prop_toggle_width * phone_scale.factor()).round();
    let expected_toggle_h = expected_control;
    let expected_pad_h = phone_scale.brush_preview_height();

    let hit_rect = |h: &PhoneHarness, item: BrushItem, target: FormTarget| -> Option<ctk_scene::Rect> {
        let layout = h.host.latest_layout();
        layout.hits.iter().find_map(|(r, hit)| {
            layout.parts.form_part(*hit).filter(|p| p.item == DialogItem::Brush(item) && p.target == target).map(|_| *r)
        })
    };

    for (label, viewport, insets) in [
        ("portrait", [411.0_f32, 891.0], None),
        ("narrow-portrait", [360.0, 780.0], None),
        ("landscape", [891.0, 411.0], None),
        ("safe-landscape", [844.0, 390.0], Some(ctk::WindowInsets {
            safe_area: ctk::EdgeInsets { top: 0.0, right: 44.0, bottom: 21.0, left: 44.0 },
            ..Default::default()
        })),
    ] {
        for dark in [false, true] {
            for anchored in [false, true] {
                let ctx = format!("{label} dark={dark} anchored={anchored}");
                let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Illustrator);
                h.dark = dark;
                h.apply([UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }]);
                if let Some(insets) = insets {
                    let mut chrome = ctk::WindowChromeState::from_flags(false, true, Default::default(), Default::default());
                    chrome.insets = insets;
                    h.host.set_window_chrome(chrome);
                    h.settle();
                }
                if anchored {
                    h.apply([UiAction::Phone {
                        action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } },
                    }]);
                    let preset = h.snap.brush_settings.as_ref().expect("brushes open").preset;
                    h.apply([UiAction::BrushLibrary { action: BrushLibraryAction::OpenBrush { id: preset } }]);
                } else {
                    h.apply([UiAction::Invoke { command: CommandId::EditBrush }]);
                }
                let built = h.frame();
                let sheet_rect = layer_ui_kit::bounds_to_rect(h.layout().sheet_layout(!anchored).open);
                let more = hit_rect(&h, BrushItem::Menu, FormTarget::Activate).expect("More hit");
                assert!((more.width - expected_btn_hit).abs() <= 0.5 && (more.height - expected_btn_hit).abs() <= 0.5, "{ctx}: More hit {more:?}");

                let undo_icon = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-undo-symbolic" => Some(cmd.world_bounds(&built.scene.transforms).width),
                    _ => None,
                }).expect("undo glyph");
                assert_eq!(undo_icon, expected_icon, "{ctx}: header glyph size");

                let strip = *h.host.latest_layout().scroll_bindings.iter()
                    .find_map(|(_, b)| (b.axis == ctk::GestureAxis::Horizontal && sheet_rect.contains(PhoneHarness::center(b.viewport_rect))).then_some(b))
                    .expect("section pill strip");
                assert!((strip.viewport_rect.height - expected_strip_h).abs() <= 0.5, "{ctx}: strip height {:?}", strip.viewport_rect);
                let first_pill_quad = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::QuadSdf { rect, .. } => {
                        let w = cmd.world_bounds(&built.scene.transforms);
                        (strip.viewport_rect.contains([w.x + w.width * 0.5, w.y + w.height * 0.5]) && w.height >= 20.0 && w.height <= expected_strip_h && rect.width > 20.0)
                            .then_some(w)
                    }
                    _ => None,
                }).expect("first section pill quad");
                assert!((first_pill_quad.height - expected_control).abs() <= 0.5, "{ctx}: pill height {first_pill_quad:?}");

                let size_row = hit_rect(&h, BrushItem::Setting("size"), FormTarget::Row).expect("size row hit");
                assert!((size_row.height - expected_slider_h).abs() <= 0.5, "{ctx}: slider row height {size_row:?}");
                let size_label = hit_rect(&h, BrushItem::Setting("size"), FormTarget::Label).expect("size label hit");
                let size_track = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::QuadSdf { .. } => {
                        let w = cmd.world_bounds(&built.scene.transforms);
                        (size_row.contains([w.x + w.width * 0.5, w.y + w.height * 0.5]) && (w.height - 4.0).abs() <= 0.5 && w.width > 40.0).then_some(w)
                    }
                    _ => None,
                }).expect("size slider track");
                assert!(size_label.max_y() <= size_track.y + 0.5, "{ctx}: size label {size_label:?} must clear track {size_track:?}");

                let size_eye = hit_rect(&h, BrushItem::Setting("size"), FormTarget::Eye).expect("size eye hit");
                assert!((size_eye.width - expected_eye_w).abs() <= 0.5 && (size_eye.height - expected_control).abs() <= 0.5, "{ctx}: eye {size_eye:?}");

                let size_pen = hit_rect(&h, BrushItem::Setting("size"), FormTarget::Pen).expect("size pen button hit");
                assert!((size_pen.height - expected_pen_btn_h).abs() <= 0.5, "{ctx}: pen button {size_pen:?}");
                assert!(size_pen.max_y() <= size_track.y + 0.5, "{ctx}: pen button {size_pen:?} clears track {size_track:?}");

                let base_theme = if dark { layer_ui_kit::CapyTheme::dark_default() } else { layer_ui_kit::CapyTheme::light_default() };
                if let Some(UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size: pad_sz, .. } }) = crate::brush_settings::pad_size(Some(&h.snap), 1.0, &base_theme) {
                    assert!((pad_sz[1] - expected_pad_h).abs() <= 0.5, "{ctx}: pad_size height {pad_sz:?}");
                }

                let pen_pt = [size_pen.x + size_pen.width * 0.5, size_pen.y + size_pen.height * 0.5];
                let _ = h.touch(11, PointerPhase::Down, pen_pt, 2);
                let _ = h.touch(11, PointerPhase::Up, pen_pt, 20);
                let _ = h.frame();
                let dyn_slider = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                    match h.host.latest_layout().parts.form_part(*hit) {
                        Some(p) if matches!(p.item, DialogItem::Brush(BrushItem::Dynamic(_))) && p.target == FormTarget::Slider => Some(*r),
                        _ => None,
                    }
                }).expect("pen dynamics popover slider");
                assert!((dyn_slider.height - expected_control).abs() <= 0.5, "{ctx}: pen popover slider {dyn_slider:?}");
                let popover_surface = hit_rect(&h, BrushItem::PenPopover, FormTarget::Activate).expect("pen popover surface");
                assert!(popover_surface.x >= -0.5 && popover_surface.max_x() <= viewport[0] + 0.5, "{ctx}: popover fits width {popover_surface:?}");
                let _ = h.host.dismiss_transient(None);
                let _ = h.frame();
                assert!(hit_rect(&h, BrushItem::PenPopover, FormTarget::Activate).is_none(), "{ctx}: pen popover dismissed");

                h.apply([
                    UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Blending } },
                    UiAction::BrushSettings { action: BrushSettingsAction::More { section: BrushSettingsSection::Blending } },
                ]);
                let switch_item = h.snap.brush_settings.as_ref().expect("view").shown.iter().find_map(|group| {
                    group.choices.iter().find_map(|c| match c.option {
                        ToolOption::Checklist { id, .. } => Some(BrushItem::Choice(id)),
                        _ => None,
                    })
                }).expect("blending switch");
                let scroll_body_to = |h: &mut PhoneHarness, sheet: ctk_scene::Rect, check: &dyn Fn(&PhoneHarness) -> Option<ctk_scene::Rect>, label: &str| -> (crate::BuiltScene, ctk_scene::Rect) {
                    let mut built = h.frame();
                    if let Some(r) = check(h) { return (built, r); }
                    let body = *h.host.latest_layout().scroll_bindings.iter()
                        .find_map(|(_, b)| (b.axis == ctk::GestureAxis::Vertical && sheet.contains(PhoneHarness::center(b.viewport_rect))).then_some(b))
                        .unwrap_or_else(|| panic!("{label}: vertical form scroll missing"));
                    let pt = PhoneHarness::center(body.viewport_rect);
                    for _ in 0..24 {
                        h.now += 16 * MS;
                        let _ = h.host.scroll_event_for_scene(ctk::ScrollInput::new(pt, [0.0, 60.0], h.now), 0, None);
                        built = h.frame();
                        if let Some(r) = check(h) { return (built, r); }
                    }
                    panic!("{label}: target not found after scroll");
                };
                let (built, switch_hit) = scroll_body_to(&mut h, sheet_rect, &|h| hit_rect(h, switch_item, FormTarget::Activate), &format!("{ctx}/switch"));
                assert!((switch_hit.width - expected_toggle_w).abs() <= 0.5 && (switch_hit.height - expected_toggle_h).abs() <= 0.5, "{ctx}: switch {switch_hit:?}");
                let has_switch_quad = built.scene.display_list.commands.iter().any(|cmd| match cmd {
                    DrawCmd::QuadSdf { .. } => {
                        let w = cmd.world_bounds(&built.scene.transforms);
                        (w.width - expected_toggle_w).abs() <= 0.5 && (w.height - expected_toggle_h).abs() <= 0.5
                    }
                    _ => false,
                });
                assert!(has_switch_quad, "{ctx}: painted switch capsule {expected_toggle_w}x{expected_toggle_h}");

                h.apply([UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Texture } }]);
                let _ = h.frame();
                let well_tile = hit_rect(&h, BrushItem::Textures, FormTarget::Option(0)).expect("texture well tile");
                assert!((well_tile.width - expected_well_tile).abs() <= 0.5 && (well_tile.height - expected_well_tile).abs() <= 0.5, "{ctx}: well tile {well_tile:?}");

                h.apply([UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Pen } }]);
                let _ = h.frame();
                let active_input = h.snap.brush_settings.as_ref().expect("view").pen.active.first().map(|a| (a.input, a.expanded));
                if let Some((input, false)) = active_input {
                    h.apply([UiAction::BrushSettings { action: BrushSettingsAction::TogglePenInput { input } }]);
                    let _ = h.frame();
                } else if active_input.is_none() {
                    h.apply([UiAction::BrushSettings { action: BrushSettingsAction::OpenPenInput { input: PenInput::Pressure } }]);
                    let _ = h.frame();
                }
                let find_input_remove = |h: &PhoneHarness| h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                    match h.host.latest_layout().parts.form_part(*hit) {
                        Some(p) if matches!(p.item, DialogItem::Brush(BrushItem::PenAmount(_))) && p.target == FormTarget::Toggle(0) => Some(*r),
                        _ => None,
                    }
                });
                let (_, btn) = scroll_body_to(&mut h, sheet_rect, &find_input_remove, &format!("{ctx}/pen-input"));
                assert!((btn.width - expected_input_btn).abs() <= 0.5 && (btn.height - expected_input_btn).abs() <= 0.5, "{ctx}: pen input button {btn:?}");
            }
        }
    }
}

#[test]
fn phone_medium_drawers_outside_the_brush_editor_keep_plain_medium_metrics() {
    use crate::hit::DrawerId;
    use layer_ui::{BrushSetFamily, DrawerPicker, EffectAction, LibraryPage};
    use layer_ui_kit::metrics::properties::TOGGLE_TRAIL_RESERVE;

    let scale = PhoneLayout::drawer_scale();
    let medium = layer_ui_kit::CAPY_METRICS.for_drawer(scale);
    let a11y_rect = |h: &PhoneHarness, author: &str| -> Option<ctk_scene::Rect> {
        let tree = h.host.build_accessibility_tree();
        let b = tree.nodes.iter().find(|(_, n)| n.author_id() == Some(author)).and_then(|(_, n)| n.bounds())?;
        Some(ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
    };
    let assert_paint_matches_measure = |h: &PhoneHarness, ctx: &str| {
        let Some((kind, natural)) = super::phone_drawer_natural_extent(&h.layout(), &h.snap, false) else { return };
        let body = h
            .workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::DrawerBody { id: DrawerId::Phone, .. }))
            .unwrap_or_else(|| panic!("{ctx}: phone drawer body"));
        let open = h.layout().sheet_policy(kind, Some(natural), false).stops[1];
        assert!((body.height - open).abs() <= 0.5, "{ctx}: painted sheet {body:?} vs measured open {open} (natural {natural})");
    };

    for dark in [false, true] {
        for viewport in [[411.0_f32, 891.0], [891.0, 411.0]] {
            let cases: [(&str, Vec<UiAction>); 5] = [
                ("Layers", vec![
                    UiAction::Effect { action: EffectAction::Insert { effect: "photo_filter".into() } },
                    UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } },
                ]),
                ("Adjustments", vec![UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Adjustments } }]),
                ("FilterTypes", vec![UiAction::Phone { action: PhoneAction::Panel { panel: Panel::FilterTypes } }]),
                ("Brushes", vec![UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } } }]),
                ("Select", vec![
                    UiAction::Invoke { command: CommandId::Lasso },
                    UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Select } },
                ]),
            ];
            for (name, actions) in cases {
                let ctx = format!("{viewport:?} dark={dark} {name}");
                let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
                h.dark = dark;
                h.apply(actions);
                let _ = h.frame();
                let drawer = h.snap.customization.drawer.as_ref().unwrap_or_else(|| panic!("{ctx}: drawer open"));
                assert!(drawer.uses_phone_list_scale(), "{ctx}: Medium phone drawer");
                assert!(h.snap.brush_settings.as_deref().is_none_or(|v| v.page == LibraryPage::Library), "{ctx}: Library page");
                assert_paint_matches_measure(&h, &ctx);
                if name != "Layers" { continue; }

                let disclosure = a11y_rect(&h, "layer-properties-disclosure").unwrap_or_else(|| panic!("{ctx}: Properties disclosure"));
                let actions = h.tap(PhoneHarness::center(disclosure));
                h.apply(actions);
                let built = h.frame();
                assert_eq!(h.snap.customization.drawer.as_ref().and_then(|d| d.layer_properties), Some(true), "{ctx}: Properties open");
                assert_paint_matches_measure(&h, &format!("{ctx}/Properties"));

                let control = h.snap.document.layer_properties.controls.iter().find(|c| c.key == "preserve_luminance").expect("Preserve luminosity");
                let switch = a11y_rect(&h, "property-preserve_luminance").unwrap_or_else(|| panic!("{ctx}: Properties switch"));
                assert_eq!([switch.width, switch.height], [medium.prop_toggle_width, medium.prop_toggle_height], "{ctx}: Properties switch {switch:?}");
                let world = |cmd: &DrawCmd| cmd.world_bounds(&built.scene.transforms);
                let knob = built.scene.display_list.commands.iter().filter(|cmd| matches!(cmd, DrawCmd::QuadSdf { .. })).map(world)
                    .find(|r| r.width < switch.width && switch.contains(PhoneHarness::center(*r)) && (r.width - r.height).abs() <= 0.5)
                    .unwrap_or_else(|| panic!("{ctx}: Properties switch knob"));
                assert_eq!(knob.width, medium.prop_toggle_knob_diameter, "{ctx}: Properties switch knob {knob:?}");
                let label = built.scene.display_list.commands.iter()
                    .find_map(|cmd| matches!(cmd, DrawCmd::TextRun(run) if run.text.as_ref() == control.label).then(|| world(cmd)))
                    .unwrap_or_else(|| panic!("{ctx}: Properties switch label"));
                assert_eq!(label.width, switch.max_x() - label.x - TOGGLE_TRAIL_RESERVE, "{ctx}: Properties switch label {label:?}");
            }
        }
        let base = if dark { layer_ui_kit::CapyTheme::dark_default() } else { layer_ui_kit::CapyTheme::light_default() };
        assert!(crate::phone::phone_drawer_theme(&base) == base.for_drawer(Some(scale)), "dark={dark}: Medium phone drawer theme differs from for_drawer");
    }
}

#[test]
fn phone_menu_footer_buttons_paint_capy_far_left_search_left_of_settings_and_fullscreen_far_right() {
    for dark in [false, true] {
        for (platform, has_fullscreen) in [(Platform::Web, true), (Platform::Android, false)] {
            let mut h = PhoneHarness::new(platform, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
            h.dark = dark;
            h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
            let _ = h.frame();
            let view = h.snap.phone_menu.as_deref().expect("phone menu open");
            let mut rects: Vec<(UiAction, ctk_scene::Rect)> = view
                .strip
                .iter()
                .enumerate()
                .map(|(idx, item)| {
                    let action = item.action.clone().expect("strip action");
                    let rect = h.menu_part_rect(PhoneMenuPart::Strip(idx)).expect("strip button rect");
                    (action, rect)
                })
                .collect();
            rects.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
            let ordered: Vec<UiAction> = rects.into_iter().map(|(a, _)| a).collect();
            let mut expected = vec![
                UiAction::Invoke { command: CommandId::ZenMode },
                UiAction::Invoke { command: CommandId::Gallery },
                UiAction::Invoke { command: CommandId::SearchCommands },
                UiAction::Invoke { command: CommandId::Settings },
                UiAction::Phone {
                    action: PhoneAction::MenuOpen { page: layer_ui::MenuPageId::OneFingerDrag, menu: None },
                },
                UiAction::Phone { action: PhoneAction::SwapSides },
            ];
            if has_fullscreen {
                expected.push(UiAction::Invoke { command: CommandId::Fullscreen });
            }
            assert_eq!(ordered, expected, "{platform:?} dark={dark}");
        }
    }
}

#[test]
fn phone_brush_tiles_raise_stroke_preview_while_desktop_and_tablet_draw_the_same() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushSetFamily, DrawerPicker, ToolbarControl};
    use layer_ui_kit::components::controls::BrushSwatchTexture;
    use layer_ui_kit::components::form::{FormPart, FormTarget};

    let [bw, bh] = BrushSwatchTexture::BUNDLED_SIZE;
    let find_row_and_swatch = |built: &crate::BuiltScene, layout: &crate::host::LayoutTree, tex: u64, brush_id: u32, label: &str| {
        let row = layout.hits.iter().find_map(|(r, hit)| {
            layout.parts.with_overlay(*hit, |p| match p {
                crate::overlays::OverlayPart::Form(FormPart {
                    item: DialogItem::Brush(BrushItem::Library(LibraryItem::Brush(id))),
                    target: FormTarget::Activate,
                }) if *id == brush_id => Some(*r),
                _ => None,
            }).flatten()
        }).expect("brush row rect");
        let swatch = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::Image { texture_id, cutout: false, .. } if *texture_id == tex => {
                Some(cmd.world_bounds(&built.scene.transforms))
            }
            _ => None,
        }).expect("brush swatch image");
        let text = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if run.text.as_ref() == label => {
                let r = cmd.world_bounds(&built.scene.transforms);
                (!r.intersect(row).is_empty()).then_some(r)
            }
            _ => None,
        }).expect("brush label rect");
        (row, swatch, text)
    };

    for dark in [false, true] {
        for viewport in [[390.0, 844.0], [844.0, 390.0]] {
            let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Illustrator);
            h.dark = dark;
            h.apply([UiAction::Phone {
                action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } },
            }]);
            let lib = h.snap.brush_settings.as_deref().unwrap().library.as_deref().unwrap();
            let target = &lib.brushes[0];
            let (brush_id, label) = (target.id, target.label.to_string());
            let tex = 9101;
            h.host.set_brush_swatch(brush_id, 1, tex, bw, bh);
            let built = h.frame();
            let (row, swatch, text) = find_row_and_swatch(&built, h.host.latest_layout(), tex, brush_id, &label);
            let theme = crate::phone::phone_drawer_theme(&layer_ui_kit::CapyTheme::light_default());
            let pad_y = (theme.metrics.drawer.padding * 0.5).round().clamp(4.0, 8.0);
            assert!(
                swatch.y <= row.y + 0.5 && swatch.y < row.y + pad_y - 1.0,
                "phone {viewport:?} dark={dark}: stroke preview must be raised above centered pad_y={pad_y}: row={row:?} swatch={swatch:?}",
            );
            assert!(
                swatch.max_y() > text.y && swatch.max_y() < text.max_y() - 1.0,
                "phone {viewport:?} dark={dark}: stroke preview must overlap label less while keeping some overlap: swatch={swatch:?} text={text:?}",
            );
        }

        for (label_kind, platform, viewport) in [
            ("desktop", Platform::Gtk, [1280.0_f32, 800.0]),
            ("tablet", Platform::Ios, [1024.0_f32, 768.0]),
        ] {
            let mut session = test_session_with_preset(platform, viewport.map(|v| v as u32), WorkspacePreset::Painter);
            session.set_viewport(viewport, viewport.map(|v| v as u32)).unwrap();
            let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
            let mut host = WorkspaceHost::with_platform(platform);
            host.update_snapshot(snap.clone(), 0);
            let _ = host.build_scene(viewport, 1.0, Some(dark), 0);
            let opener = host.target_rect(crate::TargetQuery::HeaderTool(
                ToolbarControl::Command { command: CommandId::DrawingBrush },
            )).expect("header brush tool");
            let pt = PhoneHarness::center(opener);
            for step in 0..2 {
                let ts = 50_000_000 * (step + 1);
                for a in host.pointer_click(pt, viewport, ts).into_ui_actions() {
                    session.dispatch(a).unwrap();
                }
                snap = apply_host_measurements(&mut session, viewport, 1.0, step + 2);
                host.update_snapshot(snap.clone(), ts + 10_000_000);
                let _ = host.build_scene(viewport, 1.0, Some(dark), ts + 20_000_000);
                if snap.brush_settings.as_deref().and_then(|b| b.library.as_deref()).is_some() {
                    break;
                }
            }
            let lib = snap.brush_settings.as_deref().unwrap().library.as_deref().unwrap();
            let target = &lib.brushes[0];
            let (brush_id, label) = (target.id, target.label.to_string());
            let tex = 9102;
            host.set_brush_swatch(brush_id, 1, tex, bw, bh);
            let built = host.build_scene(viewport, 1.0, Some(dark), 300_000_000);
            let (row, swatch, _text) = find_row_and_swatch(&built, host.latest_layout(), tex, brush_id, &label);
            let top_gap = swatch.y - row.y;
            let bottom_gap = row.max_y() - swatch.max_y();
            assert!(
                (top_gap - bottom_gap).abs() <= 0.5 && top_gap >= 3.5,
                "{label_kind} dark={dark}: desktop/tablet brush preview must remain vertically centered: row={row:?} swatch={swatch:?}",
            );
        }
    }
}

#[test]
fn phone_command_search_return_searches_hides_keyboard_and_leaves_results_while_desktop_and_tablet_commit() {
    use layer_ui::{CommandSearchAction, PhoneSheetKind};

    let enter = KeyPress {
        keysym: ctk::text_edit::KEYSYM_RETURN,
        utf8: String::new(),
        modifiers: KeyModifiers::default(),
    };
    let keyboard_insets = |bottom: f32| ctk::WindowInsets {
        keyboard: ctk::EdgeInsets { bottom, ..Default::default() },
        ..Default::default()
    };

    for (name, platform, viewport, kb_h, tap_with_touch) in [
        ("android-portrait-touch", Platform::Android, [411.0, 891.0], 260.0, true),
        ("android-landscape-touch", Platform::Android, [891.0, 411.0], 180.0, true),
        ("web-portrait-touch", Platform::Web, [390.0, 844.0], 260.0, true),
        ("web-landscape-touch", Platform::Web, [844.0, 390.0], 180.0, true),
        ("ios-portrait-mouse", Platform::Ios, [390.0, 844.0], 260.0, false),
    ] {
        let mut h = PhoneHarness::new(platform, viewport, 1.0, WorkspacePreset::Painter);
        let zoom_before = h.session.state().camera.zoom;
        h.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
        h.set_insets(keyboard_insets(kb_h));
        let _ = h.frame();
        let search_input = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_overlay(*hit, |p| {
                matches!(p, crate::overlays::OverlayPart::CommandSearchInput).then_some(*r)
            }).flatten()
        }).expect("CommandSearch input rect");
        if tap_with_touch {
            let _ = h.tap(PhoneHarness::center(search_input));
        } else {
            let pt = PhoneHarness::center(search_input);
            let _ = h.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, viewport, h.now + MS));
            let _ = h.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, viewport, h.now + 2 * MS));
        }
        let _ = h.frame();
        assert!(h.host.text_input_active() && h.host.ime_state().enabled, "{name}: search field focused");

        let ime = h.host.ime_event(&ctk::ImeEvent { commit: Some("Zoom in".into()), ..Default::default() }, h.now);
        h.apply(ime.into_ui_actions());
        let _ = h.frame();
        assert!(
            h.snap.command_search.as_ref().as_ref().is_some_and(|v| !v.results.is_empty() && v.selected.is_some()),
            "{name}: matching results highlighted before Enter",
        );

        let out = h.host.key_event(&enter, h.now);
        assert!(out.consumed, "{name}: Enter consumed");
        assert!(out.ime_changed, "{name}: Enter notifies IME change");
        let actions: Vec<UiAction> = out.into_ui_actions().collect();
        assert!(
            actions.iter().any(|a| matches!(a, UiAction::CommandSearch { action: CommandSearchAction::Search { text } } if text == "Zoom in")),
            "{name}: phone Enter must emit CommandSearchAction::Search, got {actions:?}",
        );
        assert!(
            !actions.iter().any(|a| matches!(a, UiAction::CommandSearch { action: CommandSearchAction::Commit { .. } | CommandSearchAction::Execute { .. } })),
            "{name}: phone Enter must never emit Commit or Execute, got {actions:?}",
        );
        assert!(
            !h.host.text_input_active() && !h.host.ime_state().enabled,
            "{name}: phone Enter must hide soft keyboard immediately",
        );
        h.apply(actions);
        let _ = h.frame();
        let _ = h.frame();
        assert!(
            !h.host.text_input_active() && !h.host.ime_state().enabled,
            "{name}: modal focus sync must not re-focus search input and pop keyboard back up",
        );
        assert_eq!(h.snap.active_phone_sheet, Some(PhoneSheetKind::CommandSearch), "{name}: command search stays open");
        let view = h.snap.command_search.as_ref().as_ref().expect("command search view stays open");
        assert_eq!(view.query, "Zoom in", "{name}: query preserved");
        assert!(!view.results.is_empty(), "{name}: search results stay visible");
        assert_eq!(h.session.state().camera.zoom, zoom_before, "{name}: highlighted Zoom in was not executed");

        let _ = h.tap(PhoneHarness::center(search_input));
        let _ = h.frame();
        assert!(h.host.text_input_active() && h.host.ime_state().enabled, "{name}: tapping search field refocuses it");
    }

    for (label_kind, platform, viewport) in [
        ("desktop", Platform::Gtk, [1280.0_f32, 800.0]),
        ("tablet", Platform::Ios, [1024.0_f32, 768.0]),
    ] {
        let mut session = test_session_with_preset(platform, viewport.map(|v| v as u32), WorkspacePreset::Painter);
        session.set_viewport(viewport, viewport.map(|v| v as u32)).unwrap();
        let zoom_before = session.state().camera.zoom;
        session.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
        let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(platform);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(viewport, 1.0, Some(false), 0);
        let search_input = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_overlay(*hit, |p| {
                matches!(p, crate::overlays::OverlayPart::CommandSearchInput).then_some(*r)
            }).flatten()
        }).expect("CommandSearch input rect");
        let _ = host.pointer_click(PhoneHarness::center(search_input), viewport, 5_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(false), 6_000_000);
        assert!(host.text_input_active(), "{label_kind}: search field focused");
        let ime = host.ime_event(&ctk::ImeEvent { commit: Some("Zoom in".into()), ..Default::default() }, 10_000_000);
        for a in ime.into_ui_actions() { session.dispatch(a).unwrap(); }
        snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
        host.update_snapshot(snap.clone(), 20_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(false), 20_000_000);

        let out = host.key_event(&enter, 30_000_000);
        let actions: Vec<UiAction> = out.into_ui_actions().collect();
        assert!(
            actions.iter().any(|a| matches!(a, UiAction::CommandSearch { action: CommandSearchAction::Commit { .. } })),
            "{label_kind}: desktop/tablet Enter must still emit Commit: {actions:?}",
        );
        for a in actions { session.dispatch(a).unwrap(); }
        assert!(session.state().command_search.is_none(), "{label_kind}: Enter executes and closes command search");
        assert!(session.state().camera.zoom > zoom_before, "{label_kind}: Enter executed Zoom in");
    }
}

#[test]
fn phone_landscape_command_search_uses_compact_result_rows_while_portrait_desktop_and_tablet_keep_their_height() {
    use crate::overlays::OverlayPart;

    let compact_h = layer_ui::DrawerScale::ONE.row_height();
    let compact_r = layer_ui::DrawerScale::ONE.row_radius();
    let portrait_h = PhoneLayout::drawer_scale().row_height();
    let portrait_r = PhoneLayout::drawer_scale().row_radius();
    assert_eq!((compact_h, compact_r, portrait_h, portrait_r), (36.0, 18.0, 48.0, 24.0));

    let result_rows = |layout: &crate::host::LayoutTree| -> Vec<ctk_scene::Rect> {
        let mut rows: Vec<_> = layout
            .hits
            .iter()
            .filter_map(|(r, hit)| {
                layout
                    .parts
                    .with_overlay(*hit, |p| matches!(p, OverlayPart::CommandSearchResult(_)))
                    .filter(|&ok| ok)
                    .map(|_| *r)
            })
            .collect();
        rows.sort_by(|a, b| a.y.total_cmp(&b.y));
        rows
    };
    let selected_radius = |built: &crate::BuiltScene, target: ctk_scene::Rect| -> Option<f32> {
        built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
            DrawCmd::QuadSdf { rect, radii, .. }
                if (rect.x - target.x).abs() <= 1.5
                    && (rect.y - target.y).abs() <= 1.5
                    && (rect.width - target.width).abs() <= 1.5
                    && (rect.height - target.height).abs() <= 1.5 =>
            {
                Some(radii.0[0])
            }
            _ => None,
        })
    };

    for dark in [false, true] {
        let mut land = PhoneHarness::new(Platform::Android, [844.0, 390.0], 1.0, WorkspacePreset::Painter);
        land.dark = dark;
        land.set_insets(ctk::WindowInsets {
            keyboard: ctk::EdgeInsets { bottom: 170.0, ..Default::default() },
            ..Default::default()
        });
        land.apply([
            UiAction::Invoke { command: CommandId::SearchCommands },
            UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Query { text: "a".into() } },
        ]);
        let built_land = land.frame();
        let land_rows = result_rows(land.host.latest_layout());
        assert!(!land_rows.is_empty(), "landscape dark={dark}: expected matching result rows");
        for row in &land_rows {
            assert_eq!(row.height, compact_h, "landscape dark={dark}: compact row height {row:?}");
        }
        assert_eq!(
            selected_radius(&built_land, land_rows[0]),
            Some(compact_r),
            "landscape dark={dark}: compact selected row pill radius",
        );
        let kb_top = 390.0 - 170.0;
        let visible_above_kb = land_rows.iter().filter(|r| r.max_y() <= kb_top + 0.5).count();
        assert!(
            visible_above_kb >= 3,
            "landscape dark={dark}: expected at least 3 whole compact rows above keyboard ({kb_top}), got {visible_above_kb}: {land_rows:?}",
        );

        let mut port = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
        port.dark = dark;
        port.apply([
            UiAction::Invoke { command: CommandId::SearchCommands },
            UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Query { text: "a".into() } },
        ]);
        let built_port = port.frame();
        let port_rows = result_rows(port.host.latest_layout());
        assert!(!port_rows.is_empty());
        assert_eq!(port_rows[0].height, portrait_h, "portrait dark={dark}: keeps Medium row height");
        assert_eq!(selected_radius(&built_port, port_rows[0]), Some(portrait_r), "portrait dark={dark}: keeps Medium pill radius");

        for (kind, platform, viewport) in [
            ("desktop", Platform::Gtk, [1280.0_f32, 800.0]),
            ("tablet", Platform::Ios, [1024.0_f32, 768.0]),
        ] {
            let mut session = test_session_with_preset(platform, viewport.map(|v| v as u32), WorkspacePreset::Painter);
            session.set_viewport(viewport, viewport.map(|v| v as u32)).unwrap();
            session.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
            session.dispatch(UiAction::CommandSearch { action: layer_ui::CommandSearchAction::Query { text: "a".into() } }).unwrap();
            let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
            let mut host = WorkspaceHost::with_platform(platform);
            host.update_snapshot(snap, 0);
            let built = host.build_scene(viewport, 1.0, Some(dark), 0);
            let rows = result_rows(host.latest_layout());
            assert!(!rows.is_empty(), "{kind} dark={dark}: expected matching rows");
            assert_eq!(rows[0].height, compact_h, "{kind} dark={dark}: desktop/tablet row height unchanged");
            assert_eq!(selected_radius(&built, rows[0]), Some(compact_r), "{kind} dark={dark}: desktop/tablet row radius unchanged");
        }
    }
}

#[test]
fn phone_tapping_filter_row_closes_drawer_and_exposes_canvas_accept_and_cancel_controls() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::DrawerPicker;
    use layer_ui_kit::components::form::{FormPart, FormTarget};

    let a11y_rect = |host: &WorkspaceHost, author_id: &str| {
        let tree = host.build_accessibility_tree();
        tree.nodes.iter().find_map(|(_, n)| {
            (n.author_id() == Some(author_id))
                .then(|| n.bounds())
                .flatten()
                .map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
        })
    };

    for (label, viewport, dark) in [
        ("portrait-light", [390.0, 844.0], false),
        ("portrait-dark", [390.0, 844.0], true),
        ("landscape-light", [844.0, 390.0], false),
    ] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h.dark = dark;
        h.host.set_accessibility_active(true);
        let before_layers = h.session.state().layers.len();
        h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }]);
        let _ = h.frame();
        assert_eq!(h.snap.customization.drawer.as_ref().and_then(|d| d.picker), Some(DrawerPicker::Filters));

        let filter_row = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_overlay(*hit, |p| match p {
                crate::overlays::OverlayPart::Form(FormPart {
                    item: DialogItem::Brush(BrushItem::Library(LibraryItem::FilterRow(_))),
                    target: FormTarget::Activate,
                }) => Some(*r),
                _ => None,
            }).flatten()
        }).expect("visible filter row hit rect");

        let acts = h.tap(PhoneHarness::center(filter_row));
        assert!(
            acts.iter().any(|a| matches!(a, UiAction::Effect { action: layer_ui::EffectAction::TryFilter { .. } })),
            "{label}: tapping filter row emits TryFilter: {acts:?}",
        );
        h.apply(acts);
        let _ = h.frame();
        assert!(h.snap.customization.drawer.is_none(), "{label}: tapping filter closes Filters drawer");
        assert_eq!(h.snap.active_phone_sheet, None, "{label}: no sheet left open");
        assert!(h.session.has_filter_trial(), "{label}: filter trial stays active");

        let apply_r = a11y_rect(&h.host, "settings-bar-filter-apply").expect("canvas Accept button visible");
        let cancel_r = a11y_rect(&h.host, "settings-bar-filter-cancel").expect("canvas Cancel button visible");
        assert!(!apply_r.is_empty() && !cancel_r.is_empty(), "{label}: Accept and Cancel controls have non-empty bounds");

        let accept_acts = h.tap(PhoneHarness::center(apply_r));
        h.apply(accept_acts);
        let _ = h.frame();
        assert!(!h.session.has_filter_trial(), "{label}: tapping Accept on canvas commits trial");
        assert_eq!(h.session.state().layers.len(), before_layers + 1, "{label}: filter committed on canvas");
    }
}

#[test]
fn phone_filters_reopen_remembers_scroll_and_category_position_while_menus_and_desktop_stay_unchanged() {
    use crate::panel_ctx::scroll_keys::OverlayScroll;
    use layer_ui::{BrushLibraryAction, DrawerPicker, DrawerPickerRowKey, DrawerPickerSource, HeaderItem, Panel, ToolbarControl};

    let rows_key = OverlayScroll::BrushLibraryRows.key();
    let sets_key = OverlayScroll::BrushLibrarySets.key();
    let menu_key = OverlayScroll::PhoneMenu.key();
    let max_of = |host: &WorkspaceHost, key: ctk::ScrollAreaKey| {
        host.direct_scroll_targets().into_iter().find(|t| t.key == key).map(|t| t.max_scroll_y).unwrap_or(0.0)
    };

    let mut port = PhoneHarness::new(Platform::Android, [390.0, 844.0], 1.0, WorkspacePreset::Painter);
    port.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }]);
    let _ = port.frame();
    let tp = port.snap.brush_settings.as_deref().unwrap().drawer_picker.as_deref().unwrap().clone();
    let richest = tp.sets.iter().max_by_key(|s| s.count).expect("richest filter category").key.clone();
    port.apply([UiAction::BrushLibrary { action: BrushLibraryAction::SelectDrawerPickerSet { key: richest.clone() } }]);
    let _ = port.frame();

    let port_sets_max = max_of(&port.host, sets_key);
    let rows_max = max_of(&port.host, rows_key);
    assert!(port_sets_max > 20.0 && rows_max > 40.0, "portrait Filters must scroll both sets ({port_sets_max}) and rows ({rows_max})");
    let want_port_sets = (port_sets_max * 0.75).round();
    let want_rows = (rows_max * 0.65).round();
    port.host.sync_scroll_offset(sets_key, want_port_sets);
    port.host.sync_scroll_offset(rows_key, want_rows);
    let _ = port.frame();
    assert!((port.host.scroll_offset(sets_key) - want_port_sets).abs() < 0.5);
    assert!((port.host.scroll_offset(rows_key) - want_rows).abs() < 0.5);

    let first_filter_id = match &port.snap.brush_settings.as_deref().unwrap().drawer_picker.as_deref().unwrap().rows[0].key {
        DrawerPickerRowKey::Filter { id } => id.clone(),
        _ => panic!("expected filter row"),
    };
    port.apply([UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: first_filter_id } }]);
    let _ = port.frame();
    assert!(port.snap.customization.drawer.is_none(), "portrait pick closed Filters drawer");

    port.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }]);
    let _ = port.frame();
    assert_eq!(
        port.snap.brush_settings.as_deref().unwrap().drawer_picker.as_deref().unwrap().source,
        DrawerPickerSource::Set { key: richest.clone() },
        "portrait reopen while trial active keeps remembered category",
    );
    assert!(
        (port.host.scroll_offset(rows_key) - want_rows).abs() < 0.5,
        "portrait reopen while trial active must keep remembered rows scroll {want_rows}, got {}",
        port.host.scroll_offset(rows_key),
    );
    assert!(
        (port.host.scroll_offset(sets_key) - want_port_sets).abs() < 0.5,
        "portrait reopen while trial active must keep remembered sets rail scroll {want_port_sets}, got {}",
        port.host.scroll_offset(sets_key),
    );

    let _ = port.session.discard_filter_trial();
    port.apply([UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } }]);
    let _ = port.frame();
    port.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }]);
    let _ = port.frame();
    assert_eq!(
        port.snap.brush_settings.as_deref().unwrap().drawer_picker.as_deref().unwrap().source,
        DrawerPickerSource::Set { key: richest.clone() },
    );
    assert!((port.host.scroll_offset(rows_key) - want_rows).abs() < 0.5, "portrait reopen after Layers keeps rows scroll");
    assert!((port.host.scroll_offset(sets_key) - want_port_sets).abs() < 0.5, "portrait reopen after Layers keeps sets rail scroll");

    port.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    let _ = port.frame();
    let menu_max = max_of(&port.host, menu_key);
    if menu_max > 10.0 {
        port.host.sync_scroll_offset(menu_key, (menu_max * 0.5).round());
        let _ = port.frame();
        assert!(port.host.scroll_offset(menu_key) > 1.0);
        port.apply([UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }]);
        let _ = port.frame();
        port.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        let _ = port.frame();
        assert_eq!(port.host.scroll_offset(menu_key), 0.0, "phone Menu still resets scroll on reopen");
    }

    let mut land = PhoneHarness::new(Platform::Android, [844.0, 390.0], 1.0, WorkspacePreset::Painter);
    land.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }]);
    let _ = land.frame();
    land.apply([UiAction::BrushLibrary { action: BrushLibraryAction::SelectDrawerPickerSet { key: richest.clone() } }]);
    let _ = land.frame();
    let sets_max = max_of(&land.host, sets_key);
    let land_rows_max = max_of(&land.host, rows_key);
    assert!(sets_max > 20.0 && land_rows_max > 40.0, "landscape Filters must scroll both sets ({sets_max}) and rows ({land_rows_max})");
    let want_sets = (sets_max * 0.7).round();
    let want_land_rows = (land_rows_max * 0.6).round();
    land.host.sync_scroll_offset(sets_key, want_sets);
    land.host.sync_scroll_offset(rows_key, want_land_rows);
    let _ = land.frame();

    let pick_id = match &land.snap.brush_settings.as_deref().unwrap().drawer_picker.as_deref().unwrap().rows[0].key {
        DrawerPickerRowKey::Filter { id } => id.clone(),
        _ => panic!("expected filter row"),
    };
    land.apply([UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: pick_id } }]);
    let _ = land.frame();
    assert!(land.snap.customization.drawer.is_none());
    land.host.set_accessibility_active(true);
    let _ = land.frame();
    let apply_r = land.host.build_accessibility_tree().nodes.iter().find_map(|(_, n)| {
        (n.author_id() == Some("settings-bar-filter-apply"))
            .then(|| n.bounds())
            .flatten()
            .map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
    }).expect("landscape Accept button");
    let apply_acts = land.tap(PhoneHarness::center(apply_r));
    land.apply(apply_acts);
    assert!(!land.session.has_filter_trial());
    land.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Filters } }]);
    let _ = land.frame();
    assert_eq!(
        land.snap.brush_settings.as_deref().unwrap().drawer_picker.as_deref().unwrap().source,
        DrawerPickerSource::Set { key: richest },
        "landscape reopen after pick + apply keeps remembered category",
    );
    assert!(
        (land.host.scroll_offset(sets_key) - want_sets).abs() < 0.5,
        "landscape reopen must restore sets rail scroll {want_sets}, got {}",
        land.host.scroll_offset(sets_key),
    );
    assert!(
        (land.host.scroll_offset(rows_key) - want_land_rows).abs() < 0.5,
        "landscape reopen must restore rows scroll {want_land_rows}, got {}",
        land.host.scroll_offset(rows_key),
    );

    let vp = [1200.0_f32, 520.0_f32];
    let mut desktop = test_session_with_preset(Platform::Gtk, [1200, 520], WorkspacePreset::Painter);
    let filters_id = desktop.state().workspace.layout.header.entries().find_map(|e| match e.item {
        HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Adjustments } } => Some(e.id),
        _ => None,
    }).unwrap();
    let _ = apply_host_measurements(&mut desktop, vp, 1.0, 0);
    desktop.dispatch(UiAction::ActivateHeaderItem { id: filters_id }).unwrap();
    let snap = apply_host_measurements(&mut desktop, vp, 1.0, 1);
    let mut host = WorkspaceHost::with_platform(Platform::Gtk);
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(vp, 1.0, Some(false), 1_000_000_000);
    let desktop_sets_max = max_of(&host, sets_key);
    assert!(desktop_sets_max > 0.0, "expected scrollable desktop sets rail at 520px height, got {desktop_sets_max}");
    host.sync_scroll_offset(sets_key, desktop_sets_max);
    let _ = host.build_scene(vp, 1.0, Some(false), 1_050_000_000);
    desktop.dispatch(UiAction::ActivateHeaderItem { id: filters_id }).unwrap();
    let closed_snap = apply_host_measurements(&mut desktop, vp, 1.0, 2);
    host.update_snapshot(closed_snap, 1_100_000_000);
    desktop.dispatch(UiAction::ActivateHeaderItem { id: filters_id }).unwrap();
    let reopened_snap = apply_host_measurements(&mut desktop, vp, 1.0, 3);
    host.update_snapshot(reopened_snap, 1_200_000_000);
    let _ = host.build_scene(vp, 1.0, Some(false), 2_200_000_000);
    assert_eq!(host.scroll_offset(sets_key), 0.0, "desktop Filters sets rail behavior unchanged");
}

#[test]
fn steer43_finding10_second_device_grip_drag_cannot_strand_menu_back_swipe() {
    use ctk::{MouseButton, PointerEvent, PointerPhase, PointerSource};
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart;
    const MS: u64 = 1_000_000;
    let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
    h.host.set_reduced_motion(false);
    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    h.now += 1_000 * MS;
    let _ = h.frame();

    let window_route = {
        let view = h.snap.phone_menu.as_deref().expect("phone menu");
        let main = view.pages.iter().find(|p| p.parent.is_none()).expect("main page");
        main.sections.iter().flatten()
            .find_map(|row| row.label.eq_ignore_ascii_case("window").then(|| row.target.clone()).flatten())
            .expect("Window route")
    };
    h.apply([UiAction::Phone { action: PhoneAction::MenuSelect { route: window_route, menu: None } }]);
    h.now += 1_000 * MS;
    let _ = h.frame();

    let page_r = h.menu_part_rect(PhoneMenuPart::Page).expect("Window page");
    let touch = PointerSource::Touch { id: 31 };
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let t_start = [page_r.x + 24.0, page_r.y + 120.0];
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(touch, PointerPhase::Down, t_start, h.viewport, h.now).with_device_ns(h.now));
    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(touch, PointerPhase::Move, [t_start[0] + 60.0, t_start[1]], h.viewport, h.now).with_device_ns(h.now));
    let _ = h.frame();

    let grip = h.menu_part_rect(PhoneMenuPart::Grip).expect("Window grip during swipe");
    let gc = PhoneHarness::center(grip);
    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(mouse, PointerPhase::Down, gc, h.viewport, h.now).with_device_ns(h.now));
    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(mouse, PointerPhase::Move, [gc[0], gc[1] - 40.0], h.viewport, h.now).with_device_ns(h.now));
    let _ = h.frame();

    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(touch, PointerPhase::Up, [t_start[0] + 60.0, t_start[1]], h.viewport, h.now).with_device_ns(h.now));
    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(mouse, PointerPhase::Up, [gc[0], gc[1] - 40.0], h.viewport, h.now).with_device_ns(h.now));
    assert!(!h.host.has_pointer_capture(), "neither touch nor mouse may remain stranded after both lift");
    h.now += 1_000 * MS;
    let _ = h.frame();

    let back_r = h.menu_part_rect(PhoneMenuPart::Back).expect("Back row after release");
    let bc = [back_r.x + 12.0, PhoneHarness::center(back_r)[1]];
    let tap_mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(tap_mouse, PointerPhase::Down, bc, h.viewport, h.now).with_device_ns(h.now));
    h.now += 16 * MS;
    let back_up = h.host.dispatch_pointer(PointerEvent::from_source(tap_mouse, PointerPhase::Up, bc, h.viewport, h.now).with_device_ns(h.now));
    let back_actions: Vec<_> = back_up.into_ui_actions().collect();
    assert!(!back_actions.is_empty(), "Back must still respond after competing mouse grip attempt");
    h.apply(back_actions);
    h.now += 1_000 * MS;
    let _ = h.frame();
    assert!(h.snap.layout.phone.menu_navigation.parent().is_none(), "Back returned to main menu");
}

fn open_pinned_full_menu_window(dark: bool, settle_window: bool) -> PhoneHarness {
    let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
    h.dark = dark;
    h.host.set_reduced_motion(false);
    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let window_row = {
        let view = h.snap.phone_menu.as_deref().expect("phone menu");
        let main = view.pages.iter().find(|p| p.parent.is_none()).expect("main page");
        main.sections.iter().enumerate().find_map(|(s, sec)| {
            sec.iter().enumerate().find_map(|(i, row)| {
                (row.target.is_some() && row.label.eq_ignore_ascii_case("window")).then_some([s, i])
            })
        }).expect("Window row")
    };
    let grip = h.menu_part_rect(PhoneMenuPart::Grip).expect("Main grip");
    let _ = h.tap(PhoneHarness::center(grip));
    h.now += 1_000 * MS;
    let _ = h.frame();
    let nav = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(window_row)).expect("Window row")));
    assert!(!nav.is_empty(), "tapping Window row must emit navigation");
    for a in nav { h.session.dispatch(a).unwrap(); }
    h.publish();
    if settle_window {
        let _ = h.frame();
        h.now += 1_000 * MS;
        let _ = h.frame();
    }
    h
}

#[test]
fn steer44_finding2_compositor_only_slide_updates_back_hits_a11y_and_tap() {
    use ctk::{CompositorMotionState, PointerEvent, PointerPhase, PointerSource};
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart;
    let mut h = open_pinned_full_menu_window(false, false);
    let built = h.frame();
    let t0 = h.now;
    h.host.record_submitted_scene(2);
    h.host.ack_scene_presented(2);
    let mut scene = built.scene.clone();
    let mut motion = CompositorMotionState::new();
    motion.sync_from(&built.motion);

    let window_page_key = ctk::hash_key(h.snap.layout.phone.menu_navigation.current().name());
    let window_tx = h.host.surface_transform(crate::property_nodes::PropertyTarget::PageLayer(
        ctk::hash_key((ctk::hash_key("phone-menu-pages"), "page", window_page_key)),
    ));
    let presented_part_rect = |host: &crate::WorkspaceHost, part: PhoneMenuPart| {
        let layout = host.presented_layout().expect("presented layout");
        layout.hits.iter().find_map(|(rect, hit)| (layout.parts.phone_menu(*hit) == Some(part)).then_some(*rect))
    };
    let pane_x = presented_part_rect(&h.host, PhoneMenuPart::Body).expect("body rect").x;
    let back_node = PhoneMenuPart::Back.node();
    let back_a11y = |host: &crate::WorkspaceHost| {
        host.build_accessibility_tree().nodes.into_iter()
            .find(|(id, _)| *id == back_node)
            .and_then(|(_, n)| n.bounds())
    };

    let x0 = scene.transforms.get(window_tx).map_or(0.0, |n| n.translation[0]);
    assert!(x0 > 350.0, "Window starts offscreen right at 0 ms, got {x0}");
    assert!(presented_part_rect(&h.host, PhoneMenuPart::Back).is_none_or(|r| r.width <= 0.5), "Back hit clipped at 0 ms");
    assert!(back_a11y(&h.host).is_none_or(|b| (b.x1 - b.x0) <= 0.5), "Back a11y clipped at 0 ms");

    let _ = motion.apply_and_step(t0 + 80 * MS, &mut scene);
    let offs80 = scene.hit_regions.sample_transforms(&scene.transforms);
    assert!(h.host.ack_presented_transforms(2, offs80.clone()));
    let x80 = scene.transforms.get(window_tx).map_or(0.0, |n| n.translation[0]);
    assert!(x80 > 20.0 && x80 < 300.0, "Window mid-slide x at 80 ms, got {x80}");
    let hit80 = presented_part_rect(&h.host, PhoneMenuPart::Back).expect("visible Back hit at 80 ms without reassembly");
    let a11y80 = back_a11y(&h.host).expect("visible Back a11y at 80 ms without reassembly");
    assert!(hit80.width > 100.0 && (hit80.x - (pane_x + x80)).abs() < 24.0, "Back hit tracks Window x at 80 ms: hit={hit80:?}, pane_x={pane_x}, x80={x80}");
    assert!(((a11y80.x1 - a11y80.x0) as f32 - hit80.width).abs() < 2.0 && (a11y80.x0 as f32 - hit80.x).abs() < 2.0, "Back a11y tracks hit at 80 ms: a11y={a11y80:?}, hit={hit80:?}");

    let _ = motion.apply_and_step(t0 + 500 * MS, &mut scene);
    let offs500 = scene.hit_regions.sample_transforms(&scene.transforms);
    assert!(h.host.ack_presented_transforms(2, offs500));
    let x500 = scene.transforms.get(window_tx).map_or(0.0, |n| n.translation[0]);
    assert!(x500.abs() < 1.0, "Window settled at 500 ms, got {x500}");
    let hit500 = presented_part_rect(&h.host, PhoneMenuPart::Back).expect("settled Back hit at 500 ms without reassembly");
    let a11y500 = back_a11y(&h.host).expect("settled Back a11y at 500 ms without reassembly");
    assert!(hit500.width > 300.0 && (a11y500.x0 as f32 - hit500.x).abs() < 2.0 && ((a11y500.x1 - a11y500.x0) as f32 - hit500.width).abs() < 2.0);

    let miss_pt = [50.0, hit80.y + hit80.height * 0.5];
    let hit_pt = [205.5, hit80.y + hit80.height * 0.5];
    assert!(scene.hit_regions.opaque_hit_sampled(hit_pt, true, &[], &offs80).is_some());
    let src_miss = PointerSource::Touch { id: 87 };
    let _ = h.host.dispatch_pointer_for_sample(
        PointerEvent::from_source(src_miss, PointerPhase::Down, miss_pt, h.viewport, t0 + 80 * MS).with_device_ns(t0 + 80 * MS),
        2, None, Some(&offs80),
    );
    let up_miss = h.host.dispatch_pointer_for_sample(
        PointerEvent::from_source(src_miss, PointerPhase::Up, miss_pt, h.viewport, t0 + 82 * MS).with_device_ns(t0 + 82 * MS),
        2, None, Some(&offs80),
    );
    assert!(
        !up_miss.ui_actions().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })),
        "with 500 ms still acknowledged, 80 ms receipt tap at (50, 205) left of Window must NOT emit MenuBack",
    );
    let src = PointerSource::Touch { id: 88 };
    let _ = h.host.dispatch_pointer_for_sample(
        PointerEvent::from_source(src, PointerPhase::Down, hit_pt, h.viewport, t0 + 84 * MS).with_device_ns(t0 + 84 * MS),
        2, None, Some(&offs80),
    );
    let up = h.host.dispatch_pointer_for_sample(
        PointerEvent::from_source(src, PointerPhase::Up, hit_pt, h.viewport, t0 + 86 * MS).with_device_ns(t0 + 86 * MS),
        2, None, Some(&offs80),
    );
    assert!(
        up.ui_actions().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })),
        "with 500 ms still acknowledged, 80 ms receipt tap at (205.5, 205) on visible Back must emit MenuBack",
    );
}

#[test]
fn steer44_finding2_held_swipe_updates_a11y_x_with_acknowledged_hit_x() {
    use ctk::{PointerEvent, PointerPhase, PointerSource};
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart;
    let mut h = open_pinned_full_menu_window(false, true);

    let back0 = h.menu_part_rect(PhoneMenuPart::Back).expect("settled Back");
    let back_node = PhoneMenuPart::Back.node();
    let start = [back0.x + 24.0, back0.max_y() + 80.0];
    let src = PointerSource::Touch { id: 91 };
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Down, start, h.viewport, h.now).with_device_ns(h.now));
    for (seq, delta) in (1u64..).zip([35.0f32, 89.0, 156.0]) {
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(
            PointerEvent::from_source(src, PointerPhase::Move, [start[0] + delta, start[1]], h.viewport, h.now).with_device_ns(h.now),
        );
        let _ = h.frame();
        h.host.record_submitted_scene(seq);
        h.host.ack_scene_presented(seq);
        let hit = h.host.presented_layout().unwrap().hits.iter().find_map(|(r, hit)| {
            (h.host.presented_layout().unwrap().parts.phone_menu(*hit) == Some(PhoneMenuPart::Back)).then_some(*r)
        }).expect("swiped Back hit");
        let a11y = h.host.build_accessibility_tree().nodes.into_iter()
            .find(|(id, _)| *id == back_node)
            .and_then(|(_, n)| n.bounds())
            .expect("swiped Back a11y");
        assert!(
            (a11y.x0 as f32 - hit.x).abs() < 1.5,
            "delta={delta}: a11y x ({}) must follow acknowledged hit x ({})",
            a11y.x0,
            hit.x
        );
        assert!(
            (hit.x - (back0.x + delta)).abs() < 2.0,
            "delta={delta}: hit x ({}) must advance by swipe delta from {}",
            hit.x,
            back0.x
        );
    }
    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Cancel, start, h.viewport, h.now).with_device_ns(h.now));
}

#[test]
fn steer45_item4_wheel_respects_moving_window_edge_and_receipt_transforms() {
    use ctk::CompositorMotionState;
    let mut h = open_pinned_full_menu_window(false, false);
    let built = h.frame();
    let t0 = h.now;
    h.host.record_submitted_scene(2);
    h.host.ack_scene_presented(2);
    let mut scene = built.scene.clone();
    let mut motion = CompositorMotionState::new();
    motion.sync_from(&built.motion);
    let menu_scroll = crate::panel_ctx::scroll_keys::OverlayScroll::PhoneMenu.key();

    let offs0 = scene.hit_regions.sample_transforms(&scene.transforms);
    let _ = h.host.ack_presented_transforms(2, offs0);
    let _ = h.host.scroll_event_for_scene(ctk::ScrollInput::new([50.0, 400.0], [0.0, 48.0], t0), 2, None);
    assert_eq!(h.host.scroll_offset(menu_scroll), 0.0, "0 ms wheel at (50, 400) outside Window must not scroll Window");

    let _ = motion.apply_and_step(t0 + 80 * MS, &mut scene);
    let offs80 = scene.hit_regions.sample_transforms(&scene.transforms);
    assert!(h.host.ack_presented_transforms(2, offs80.clone()));
    let _ = h.host.scroll_event_for_sample(ctk::ScrollInput::new([50.0, 400.0], [0.0, 48.0], t0 + 80 * MS), (2, None, Some(&offs80)));
    assert_eq!(h.host.scroll_offset(menu_scroll), 0.0, "80 ms wheel at (50, 400) left of Window edge must not scroll Window");

    let _ = h.host.scroll_event_for_sample(ctk::ScrollInput::new([250.0, 400.0], [0.0, 48.0], t0 + 80 * MS), (2, None, Some(&offs80)));
    let scrolled_80 = h.host.scroll_offset(menu_scroll);
    assert!(scrolled_80 > 40.0, "80 ms wheel at (250, 400) inside Window must scroll Window, got {scrolled_80}");

    let _ = motion.apply_and_step(t0 + 500 * MS, &mut scene);
    let offs500 = scene.hit_regions.sample_transforms(&scene.transforms);
    assert!(h.host.ack_presented_transforms(2, offs500.clone()));
    let _ = h.host.scroll_event_for_sample(ctk::ScrollInput::new([50.0, 400.0], [0.0, 48.0], t0 + 500 * MS), (2, None, Some(&offs80)));
    assert!(
        (h.host.scroll_offset(menu_scroll) - scrolled_80).abs() < 0.01,
        "stale 80 ms wheel receipt at (50, 400) must ignore settled 500 ms ack",
    );
    let _ = h.host.scroll_event_for_sample(ctk::ScrollInput::new([50.0, 400.0], [0.0, 48.0], t0 + 504 * MS), (2, None, Some(&offs500)));
    assert!(h.host.scroll_offset(menu_scroll) > scrolled_80 + 40.0, "500 ms wheel receipt at (50, 400) inside settled Window must scroll Window");

    let mut bh = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
    bh.host.set_reduced_motion(false);
    bh.apply([UiAction::Invoke { command: CommandId::BrushLibrary }]);
    bh.now += 1_000 * MS;
    let _ = bh.frame();
    let set_pt = bh.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            bh.host.latest_layout().parts.form_part(*hit),
            Some(layer_ui_kit::components::form::FormPart {
                item: crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Library(
                    crate::brush_library::LibraryItem::Set(_)
                )),
                ..
            })
        ).then(|| PhoneHarness::center(*r))
    }).expect("brush library set row");
    bh.apply([UiAction::Invoke { command: CommandId::EditBrush }]);
    bh.now += 1_000 * MS;
    let _ = bh.frame();
    bh.session.dispatch(UiAction::BrushLibrary { action: layer_ui::BrushLibraryAction::BackToLibrary }).unwrap();
    bh.publish();
    let built_b = bh.frame();
    let tb0 = bh.now;
    bh.host.record_submitted_scene(10);
    bh.host.ack_scene_presented(10);
    let mut scene_b = built_b.scene.clone();
    let mut motion_b = CompositorMotionState::new();
    motion_b.sync_from(&built_b.motion);
    let offs_b0 = scene_b.hit_regions.sample_transforms(&scene_b.transforms);
    let _ = motion_b.apply_and_step(tb0 + 500 * MS, &mut scene_b);
    let offs_b500 = scene_b.hit_regions.sample_transforms(&scene_b.transforms);
    assert!(bh.host.ack_presented_transforms(10, offs_b500.clone()));

    let sec = ctk::SecondaryClickEvent {
        source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Secondary },
        pos: set_pt,
        modifiers: ctk::KeyModifiers::default(),
        now_ns: tb0 + 510 * MS,
    };
    let sec_miss = bh.host.secondary_click_for_sample(sec, (10, None, Some(&offs_b0)));
    assert!(!sec_miss.popup_changed, "secondary click with offscreen slide receipt must not open brush set menu");
    let sec_hit = bh.host.secondary_click_for_sample(sec, (10, None, Some(&offs_b500)));
    assert!(sec_hit.popup_changed, "secondary click with settled slide receipt must open brush set menu");
    let _ = bh.host.dismiss_menu(bh.host.presented_menu().map_or(0, |m| m.generation));

    let (_, drop_miss) = bh.host.file_drag(crate::FileDrag::Hover, set_pt, Some(&["brush.capybrush"]), Some((10, None, Some(&offs_b0))));
    assert!(
        !matches!(drop_miss.as_ref().map(|d| &d.target), Some(layer_ui::FileDropTarget::BrushLibrary { set: Some(_) })),
        "file drop with offscreen slide receipt must not target brush set: {drop_miss:?}",
    );
    let (_, drop_hit) = bh.host.file_drag(crate::FileDrag::Hover, set_pt, Some(&["brush.capybrush"]), Some((10, None, Some(&offs_b500))));
    assert!(
        matches!(drop_hit.as_ref().map(|d| &d.target), Some(layer_ui::FileDropTarget::BrushLibrary { set: Some(_) })),
        "file drop with settled slide receipt must target brush set: {drop_hit:?}",
    );
}

#[test]
fn steer45_item3_catching_coasting_window_list_keeps_sheet_parent_and_retracts() {
    use ctk::{CompositorMotionState, Effect, PointerEvent, PointerPhase, PointerSource, PresentedScroll};
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart;
    let mut h = open_pinned_full_menu_window(false, true);
    let built = h.frame();
    h.host.record_submitted_scene(3);
    h.host.ack_scene_presented(3);
    let menu_scroll = crate::panel_ctx::scroll_keys::OverlayScroll::PhoneMenu.key();
    let sheet_top = |h: &PhoneHarness| {
        h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            (h.host.latest_layout().parts.phone_menu(*hit) == Some(PhoneMenuPart::Body)).then_some(r.y)
        }).expect("sheet body top")
    };
    let full_top = sheet_top(&h);

    let mut scene = built.scene.clone();
    let mut comp = CompositorMotionState::new();
    comp.sync_from(&built.motion);
    let src = PointerSource::Touch { id: 33 };
    let mut t = h.now;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Down, [205.0, 420.0], h.viewport, t).with_device_ns(t));
    t += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Move, [205.0, 400.0], h.viewport, t).with_device_ns(t));
    t += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Move, [205.0, 380.0], h.viewport, t).with_device_ns(t));
    t += 8 * MS;
    let up = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Up, [205.0, 370.0], h.viewport, t).with_device_ns(t));
    let effects: Vec<_> = up.ops.iter().filter_map(|op| match op {
        ctk::OutcomeOp::Effect(e) => Some(e.clone()),
        _ => None,
    }).collect();
    assert!(effects.iter().any(|e| matches!(e, Effect::StartFling(_))), "fling must start on lift");
    comp.apply_effects(&effects);
    t += 8 * MS;
    let _ = comp.apply_and_step(t, &mut scene);
    let sid = h.host.latest_layout().scroll_bindings.get(&menu_scroll).expect("menu scroll binding").scroll_id;
    let coast_y = scene.scrolls.get(sid).expect("scroll node").offset.current()[1];
    assert!(coast_y > 30.0 && comp.is_scroll_coasting(menu_scroll), "expected coasting offset > 30, got {coast_y}");
    h.host.sync_scroll_offset(menu_scroll, coast_y);
    let _ = h.host.ack_presented_scrolls(3, std::sync::Arc::from([PresentedScroll { key: menu_scroll, offset_y: coast_y, coasting: true }]));
    t += 8 * MS;
    let _ = comp.apply_and_step(t, &mut scene);
    let unseen_y = scene.scrolls.get(sid).expect("scroll node").offset.current()[1];
    assert!(unseen_y > coast_y + 1.0, "unacknowledged step must advance past presented {coast_y}, got {unseen_y}");
    h.host.sync_scroll_offset(menu_scroll, unseen_y);

    let catch_src = PointerSource::Touch { id: 34 };
    t += 2 * MS;
    let down = h.host.dispatch_pointer(PointerEvent::from_source(catch_src, PointerPhase::Down, [205.0, 420.0], h.viewport, t).with_device_ns(t));
    assert!(down.ops.iter().any(|op| matches!(op, ctk::OutcomeOp::Effect(e) if *e == Effect::CancelFling(menu_scroll))), "Down must emit CancelFling");
    let frozen_y = down.ops.iter().find_map(|op| match op {
        ctk::OutcomeOp::Effect(Effect::ScrollTo(key, y)) if *key == menu_scroll => Some(*y),
        _ => None,
    }).expect("Down must emit ScrollTo for caught fling");
    assert!((frozen_y - coast_y).abs() < 0.01, "Down must freeze at presented {coast_y}, not unseen {unseen_y}: got {frozen_y}");
    let _ = h.host.ack_presented_scrolls(3, std::sync::Arc::from([PresentedScroll { key: menu_scroll, offset_y: coast_y, coasting: false }]));
    h.now = t;
    let _ = h.frame();
    assert!((sheet_top(&h) - full_top).abs() < 0.5, "Down must not move sheet");

    t += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(catch_src, PointerPhase::Move, [205.0, 420.0 + coast_y], h.viewport, t).with_device_ns(t));
    assert!(h.host.scroll_offset(menu_scroll).abs() < 0.5, "pulling by coasting offset stops list at 0");

    t += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(catch_src, PointerPhase::Move, [205.0, 420.0 + coast_y + 60.0], h.viewport, t).with_device_ns(t));
    assert!(h.host.scroll_offset(menu_scroll) >= -0.01, "list must stay locked at 0, got {}", h.host.scroll_offset(menu_scroll));
    h.now = t;
    let _ = h.frame();
    let retracted_top = sheet_top(&h);
    assert!(
        (retracted_top - (full_top + 60.0)).abs() < 2.0,
        "pulling 60 pt past top after catching fling must retract sheet by ~60 pt: full={full_top} now={retracted_top}",
    );
    t += 16 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::from_source(catch_src, PointerPhase::Up, [205.0, 420.0 + coast_y + 60.0], h.viewport, t).with_device_ns(t));
}

#[test]
fn a_primary_mouse_drag_from_the_brushes_search_button_moves_the_sheet_without_opening_search() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushSetFamily, DrawerPicker};
    use layer_ui_kit::components::form::FormTarget;

    let mut h = PhoneHarness::new(Platform::Gtk, [411.0, 869.0], 1.0, WorkspacePreset::Painter);
    h.apply([UiAction::Phone { action: PhoneAction::Picker { picker: DrawerPicker::Brush { family: BrushSetFamily::Drawing } } }]);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let open = h.host.target_rect(crate::TargetQuery::Drawer).expect("Brushes drawer");
    let search = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        h.host.latest_layout().parts.form_part(*hit)
            .filter(|p| p.item == DialogItem::Brush(BrushItem::SearchToggle) && p.target == FormTarget::Activate)
            .map(|_| *r)
    }).expect("Brushes Search button");
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let start = PhoneHarness::center(search);
    let mut acts = Vec::new();
    for (phase, dy) in [(PointerPhase::Down, 0.0), (PointerPhase::Move, -16.0), (PointerPhase::Move, -80.0), (PointerPhase::Move, -120.0)] {
        h.now += 16 * MS;
        let ev = PointerEvent::from_source(mouse, phase, [start[0], start[1] + dy], h.viewport, h.now).with_device_ns(h.now);
        acts.extend(h.host.dispatch_pointer(ev).into_ui_actions());
    }
    let _ = h.frame();
    let during = h.host.target_rect(crate::TargetQuery::Drawer).expect("Brushes drawer during the drag");
    h.now += 16 * MS;
    let ev = PointerEvent::from_source(mouse, PointerPhase::Up, [start[0], start[1] - 120.0], h.viewport, h.now).with_device_ns(h.now);
    acts.extend(h.host.dispatch_pointer(ev).into_ui_actions());
    assert!(during.height > open.height + 60.0, "the drag moves the sheet: {open:?} -> {during:?}");
    assert!(!acts.iter().any(|a| matches!(a, UiAction::BrushLibrary { action: layer_ui::BrushLibraryAction::SetSearch { .. } })), "Search stays closed: {acts:?}");
    h.apply(acts);
    let _ = h.frame();
    assert!(h.host.latest_layout().hits.iter().all(|(_, hit)| {
        h.host.latest_layout().parts.form_part(*hit)
            .is_none_or(|p| p.item != DialogItem::Brush(BrushItem::Library(crate::brush_library::LibraryItem::Search)))
    }), "no search field after the drag");
}

#[test]
fn steer41_phone_menu_expands_to_fit_each_page_and_preserves_user_full_stop() {
    let menu_scroll_key = crate::panel_ctx::scroll_keys::OverlayScroll::PhoneMenu.key();
    let sheet_rect = |h: &PhoneHarness| h.host.sheet_rect(h.now).expect("menu sheet edge");
    let menu_curve = ctk::StackTransition::Slide { vertical: false }.progress(&layer_ui_kit::CAPY_METRICS.motion);
    let find_submenu_row = |h: &PhoneHarness, want_taller: bool| -> ([usize; 2], String) {
        let view = h.host.latest_layout().snapshot.as_ref().and_then(|s| s.phone_menu.as_deref()).expect("phone menu view").clone();
        let root = view.pages.iter().find(|p| p.parent.is_none()).expect("root page");
        let page_rows = |id: &layer_ui::PhoneMenuRoute| -> usize {
            view.pages
                .iter()
                .find(|p| &p.id == id)
                .map_or(0, |p| p.sections.iter().map(|s| s.iter().filter(|r| !r.label.is_empty()).count()).sum())
        };
        let root_count = page_rows(&root.id);
        let mut best: Option<(usize, [usize; 2], String)> = None;
        for (si, section) in root.sections.iter().enumerate() {
            for (ri, row) in section.iter().enumerate() {
                let Some(target) = &row.target else { continue };
                let count = page_rows(target);
                let better = match best {
                    None => true,
                    Some((best_count, _, _)) => if want_taller { count > best_count } else { count < best_count },
                };
                if better && ((want_taller && count > root_count) || (!want_taller && count < root_count)) {
                    best = Some((count, [si, ri], row.label.clone()));
                }
            }
        }
        best.map(|(_, pos, label)| (pos, label)).expect("matching submenu row")
    };

    for (viewport, want_taller, dark) in [([411.0, 891.0], true, false), ([360.0, 640.0], false, true)] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h.dark = dark;
        h.host.set_reduced_motion(false);
        let _ = h.frame();
        let base_policy = h.layout().sheet_policy(layer_ui::PhoneSheetKind::Menu, None, false);
        let default_open = base_policy.stops[1];
        let full_stop = *base_policy.stops.last().unwrap();

        h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        let _ = h.frame();
        let open_mid_h = {
            h.now += 80 * MS;
            let _ = h.frame();
            sheet_rect(&h).height
        };
        h.now += 1_000 * MS;
        let _ = h.frame();
        let main_rect = sheet_rect(&h);
        let main_fit = main_rect.height;
        assert!(
            main_fit >= default_open - 0.5 && main_fit <= full_stop + 0.5,
            "{viewport:?}: main fit {main_fit} outside [{default_open}, {full_stop}]"
        );
        assert!(
            open_mid_h <= main_fit + 20.0,
            "{viewport:?}: opening goes straight to main fit ({main_fit}), mid={open_mid_h}"
        );
        if main_fit < full_stop - 0.5 {
            let max_scroll = h.host.latest_layout().scroll_bindings.get(&menu_scroll_key).map_or(0.0, |b| b.max_scroll_y);
            assert!(
                max_scroll <= 0.5,
                "{viewport:?}: main menu fits under full ({main_fit} < {full_stop}) so it must not scroll, max_scroll={max_scroll}"
            );
        }

        let footer_rest_y = h.menu_part_rect(PhoneMenuPart::Strip(0)).expect("menu footer strip").y;
        let assert_glass_matches_sheet = |built: &crate::BuiltScene, expected: ctk_scene::Rect, label: &str| {
            assert!(
                built.scene.display_list.commands.iter().any(|cmd| match *cmd {
                    DrawCmd::GlassPanel { rect, .. } => {
                        (rect.x - expected.x).abs() <= 1.5
                            && (rect.y - expected.y).abs() <= 1.5
                            && (rect.width - expected.width).abs() <= 1.5
                            && (rect.height - expected.height).abs() <= 1.5
                    }
                    _ => false,
                }),
                "{label}: GlassPanel must follow sheet rect {expected:?} on every frame",
            );
        };

        let (sub_row, sub_label) = find_submenu_row(&h, want_taller);
        let sub_rect = h.menu_part_rect(PhoneMenuPart::Row(sub_row)).expect("target submenu row");
        let nav_acts = h.tap(PhoneHarness::center(sub_rect));
        for a in nav_acts { h.session.dispatch(a).unwrap(); }
        let nav_start = h.now;
        h.publish();
        let built0 = h.host.build_scene(h.viewport, h.scale, Some(h.dark), nav_start);
        let r0 = sheet_rect(&h);
        let first_nav_h = r0.height;
        assert!(
            h.menu_part_rect(PhoneMenuPart::Back).is_none_or(|r| r.is_empty()),
            "{viewport:?}: offscreen Back row must be clipped out at nav t=0"
        );
        assert_glass_matches_sheet(&built0, r0, &format!("{viewport:?} nav t=0"));
        assert!((first_nav_h - main_fit).abs() < 1.0, "{viewport:?}: t=0 nav to {sub_label} starts at main_fit {main_fit}, got {first_nav_h}");

        let mut back_top_offset: Option<f32> = None;
        let mut samples = vec![(0u64, first_nav_h)];
        for step in 1..=12u64 {
            let dt = step * 16 * MS;
            h.now = nav_start + dt;
            let built = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
            let r = sheet_rect(&h);
            assert_glass_matches_sheet(&built, r, &format!("{viewport:?} nav dt={dt}"));
            let footer_y = h.menu_part_rect(PhoneMenuPart::Strip(0)).expect("footer during nav").y;
            assert!(
                (footer_y - footer_rest_y).abs() < 1.0,
                "{viewport:?} dt={dt}: footer must stay pinned during nav: rest={footer_rest_y} cur={footer_y}"
            );
            if let Some(back_r) = h.menu_part_rect(PhoneMenuPart::Back).filter(|br| !br.is_empty()) {
                let cur_back_offset = back_r.y - r.y;
                if let Some(expected) = back_top_offset {
                    assert!(
                        (cur_back_offset - expected).abs() < 0.5,
                        "{viewport:?} dt={dt}: top-edge-relative row drifted during nav: {expected} -> {cur_back_offset}"
                    );
                } else {
                    back_top_offset = Some(cur_back_offset);
                }
            }
            samples.push((dt, r.height));
        }
        assert!(back_top_offset.is_some(), "{viewport:?}: Back row became visible during nav");
        h.now = nav_start + 500 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let sub_fit = sheet_rect(&h).height;
        if want_taller {
            assert!(
                sub_fit > main_fit + 1.0 && sub_fit <= full_stop + 0.5,
                "{viewport:?}: {sub_label} fit {sub_fit} should grow above main {main_fit} up to full {full_stop}"
            );
        } else {
            assert!(
                sub_fit >= default_open - 0.5 && sub_fit < main_fit - 1.0,
                "{viewport:?}: {sub_label} fit {sub_fit} should shrink below main {main_fit} down to default {default_open}"
            );
        }
        let (lo_fit, hi_fit) = (main_fit.min(sub_fit), main_fit.max(sub_fit));
        for &(dt, h_sample) in &samples {
            let expected = match menu_curve.progress(dt) {
                Some(p) => main_fit + (sub_fit - main_fit) * p,
                None => sub_fit,
            };
            assert!(
                (h_sample - expected).abs() < 1.5,
                "{viewport:?} dt={dt}: height {h_sample} must match slide curve lerp {expected} ({main_fit} -> {sub_fit})"
            );
            assert!(h_sample >= lo_fit - 0.5 && h_sample <= hi_fit + 0.5, "{viewport:?} dt={dt}: zero overshoot outside [{lo_fit}, {hi_fit}]: {h_sample}");
        }
        for pair in samples.windows(2) {
            if want_taller {
                assert!(pair[1].1 + 0.5 >= pair[0].1, "{viewport:?}: grow samples must be monotonic: {:?}", samples);
            } else {
                assert!(pair[1].1 <= pair[0].1 + 0.5, "{viewport:?}: shrink samples must be monotonic: {:?}", samples);
            }
        }

        let back_rect = h.menu_part_rect(PhoneMenuPart::Back).expect("menu Back row");
        let back_acts = h.tap(PhoneHarness::center(back_rect));
        for a in back_acts { h.session.dispatch(a).unwrap(); }
        let back_start = h.now;
        h.publish();
        let built_b0 = h.host.build_scene(h.viewport, h.scale, Some(h.dark), back_start);
        assert_glass_matches_sheet(&built_b0, sheet_rect(&h), &format!("{viewport:?} back t=0"));
        let mut back_samples = vec![(0u64, sheet_rect(&h).height)];
        for step in 1..=12u64 {
            let dt = step * 16 * MS;
            h.now = back_start + dt;
            let built = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
            let r = sheet_rect(&h);
            assert_glass_matches_sheet(&built, r, &format!("{viewport:?} back dt={dt}"));
            let footer_y = h.menu_part_rect(PhoneMenuPart::Strip(0)).expect("footer during Back").y;
            assert!((footer_y - footer_rest_y).abs() < 1.0, "{viewport:?}: footer pinned on Back: {footer_rest_y} vs {footer_y}");
            back_samples.push((dt, r.height));
        }
        h.now = back_start + 500 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let returned_h = sheet_rect(&h).height;
        assert!((returned_h - main_fit).abs() < 1.0, "{viewport:?}: Back returns to main fit {main_fit}, got {returned_h}");
        for &(dt, h_sample) in &back_samples {
            let expected = match menu_curve.progress(dt) {
                Some(p) => sub_fit + (main_fit - sub_fit) * p,
                None => main_fit,
            };
            assert!(
                (h_sample - expected).abs() < 1.5,
                "{viewport:?} Back dt={dt}: height {h_sample} must match slide curve lerp {expected}"
            );
            assert!(h_sample >= lo_fit - 0.5 && h_sample <= hi_fit + 0.5, "{viewport:?} Back dt={dt}: zero overshoot outside [{lo_fit}, {hi_fit}]: {h_sample}");
        }

        let nav_acts2 = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(sub_row)).expect("submenu row again")));
        for a in nav_acts2 { h.session.dispatch(a).unwrap(); }
        let int_start = h.now;
        h.publish();
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), int_start);
        h.now = int_start + 80 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let mid_before_interrupt = sheet_rect(&h).height;
        assert!(mid_before_interrupt > lo_fit + 5.0 && mid_before_interrupt < hi_fit - 5.0);
        let back_int = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Back).expect("Back mid-slide")));
        for a in back_int { h.session.dispatch(a).unwrap(); }
        let rev_start = h.now;
        h.publish();
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), rev_start);
        let at_interrupt = sheet_rect(&h).height;
        let expected_at_rev = main_fit + (sub_fit - main_fit) * menu_curve.progress(rev_start - int_start).unwrap();
        assert!(
            (at_interrupt - expected_at_rev).abs() < 1.5,
            "{viewport:?}: mid-flight Back retargets from live height without jump: expected={expected_at_rev} actual={at_interrupt}"
        );
        h.now = rev_start + 500 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        assert!((sheet_rect(&h).height - main_fit).abs() < 1.0);

        let nav_acts3 = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(sub_row)).expect("submenu row for swipe-back")));
        h.apply(nav_acts3);
        h.now += 500 * MS;
        let _ = h.frame();
        assert!((sheet_rect(&h).height - sub_fit).abs() < 1.0);
        let swipe_row = h.menu_part_rect(PhoneMenuPart::Back).expect("row for swipe-back");
        let start_pt = [swipe_row.x + 24.0, PhoneHarness::center(swipe_row)[1]];
        let src_cancel = PointerSource::Touch { id: 180 };
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src_cancel, PointerPhase::Down, start_pt, h.viewport, h.now).with_device_ns(h.now));
        h.now += 16 * MS;
        let drag_pt = [start_pt[0] + 90.0, start_pt[1]];
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src_cancel, PointerPhase::Move, drag_pt, h.viewport, h.now).with_device_ns(h.now));
        let _ = h.frame();
        let scrubbed_h = sheet_rect(&h).height;
        assert!(
            scrubbed_h > lo_fit + 5.0 && scrubbed_h < hi_fit - 5.0,
            "{viewport:?}: swipe-back scrubs height smoothly between {sub_fit} and {main_fit}, got {scrubbed_h}"
        );
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src_cancel, PointerPhase::Cancel, drag_pt, h.viewport, h.now).with_device_ns(h.now));
        h.now += 1_000 * MS;
        let _ = h.frame();
        assert!(
            (sheet_rect(&h).height - sub_fit).abs() < 1.0,
            "{viewport:?}: cancelled swipe-back restores submenu fit {sub_fit}, got {}",
            sheet_rect(&h).height
        );

        let src_commit = PointerSource::Touch { id: 181 };
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src_commit, PointerPhase::Down, start_pt, h.viewport, h.now).with_device_ns(h.now));
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src_commit, PointerPhase::Move, [start_pt[0] + 140.0, start_pt[1]], h.viewport, h.now).with_device_ns(h.now));
        let _ = h.frame();
        h.now += 16 * MS;
        let commit_pt = [start_pt[0] + 240.0, start_pt[1]];
        let commit_acts: Vec<_> = h.host.dispatch_pointer(PointerEvent::from_source(src_commit, PointerPhase::Up, commit_pt, h.viewport, h.now).with_device_ns(h.now))
            .into_ui_actions()
            .collect();
        assert!(commit_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })));
        h.apply(commit_acts);
        h.now += 1_000 * MS;
        let _ = h.frame();
        assert!(
            (sheet_rect(&h).height - main_fit).abs() < 1.0,
            "{viewport:?}: committed swipe-back settles at main fit {main_fit}, got {}",
            sheet_rect(&h).height
        );

        if !want_taller {
            let enter_short = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(sub_row)).expect("enter short submenu to drag full")));
            h.apply(enter_short);
            h.now += 500 * MS;
            let _ = h.frame();
        }
        let grip = h.menu_part_rect(PhoneMenuPart::Grip).expect("menu grip");
        let grip_start = PhoneHarness::center(grip);
        let src_full = PointerSource::Touch { id: 182 };
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src_full, PointerPhase::Down, grip_start, h.viewport, h.now).with_device_ns(h.now));
        h.now += 16 * MS;
        let grip_end = [grip_start[0], (grip_start[1] - 320.0).max(8.0)];
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src_full, PointerPhase::Move, grip_end, h.viewport, h.now).with_device_ns(h.now));
        let _ = h.frame();
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src_full, PointerPhase::Up, grip_end, h.viewport, h.now).with_device_ns(h.now));
        h.now += 1_000 * MS;
        let _ = h.frame();
        assert!(
            (sheet_rect(&h).height - full_stop).abs() < 1.5,
            "{viewport:?}: dragged menu reaches full stop {full_stop}, got {}",
            sheet_rect(&h).height
        );
        if want_taller {
            let nav_full = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(sub_row)).expect("submenu while full")));
            h.apply(nav_full);
            h.now += 500 * MS;
            let _ = h.frame();
            assert!((sheet_rect(&h).height - full_stop).abs() < 1.5, "{viewport:?}: pinned full holds on submenu navigation");
            let back_full = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Back).expect("Back while full")));
            h.apply(back_full);
            h.now += 500 * MS;
            let _ = h.frame();
            assert!((sheet_rect(&h).height - full_stop).abs() < 1.5, "{viewport:?}: pinned full holds on Back to main");
            let grip_back = h.menu_part_rect(PhoneMenuPart::Grip).expect("menu grip to unpin");
            let _ = h.tap(PhoneHarness::center(grip_back));
            h.now += 1_000 * MS;
            let _ = h.frame();
            assert!(
                (sheet_rect(&h).height - main_fit).abs() < 1.5,
                "{viewport:?}: tapping grip returns to fit stop {main_fit}, got {}",
                sheet_rect(&h).height
            );
        } else {
            let back_full = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Back).expect("Back while full")));
            h.apply(back_full);
            h.now += 500 * MS;
            let _ = h.frame();
            assert!((sheet_rect(&h).height - full_stop).abs() < 1.5, "{viewport:?}: pinned full holds on Back to main");
            let nav_full = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(sub_row)).expect("re-enter short while full")));
            h.apply(nav_full);
            h.now += 500 * MS;
            let _ = h.frame();
            assert!((sheet_rect(&h).height - full_stop).abs() < 1.5, "{viewport:?}: pinned full holds when returning to short submenu");
            let grip_back = h.menu_part_rect(PhoneMenuPart::Grip).expect("menu grip to unpin short submenu");
            let _ = h.tap(PhoneHarness::center(grip_back));
            h.now += 1_000 * MS;
            let _ = h.frame();
            assert!((sheet_rect(&h).height - sub_fit).abs() < 1.5, "{viewport:?}: tapping grip returns to short fit stop {sub_fit}");
            let back_unpinned = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Back).expect("Back after unpin")));
            h.apply(back_unpinned);
            h.now += 500 * MS;
            let _ = h.frame();
            assert!((sheet_rect(&h).height - main_fit).abs() < 1.5);
        }

        let nav_close = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(sub_row)).expect("submenu row for close interrupt")));
        for a in nav_close { h.session.dispatch(a).unwrap(); }
        let close_t0 = h.now;
        h.publish();
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), close_t0);
        h.now = close_t0 + 64 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let live_before_close = sheet_rect(&h).height;
        assert!(live_before_close > lo_fit + 5.0 && live_before_close < hi_fit - 5.0);
        h.session.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }).unwrap();
        h.publish();
        let close_built0 = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let retiring_panel_h = close_built0.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
            DrawCmd::GlassPanel { rect, .. } if (rect.width - main_rect.width).abs() <= 1.5 => Some(rect.height),
            _ => None,
        }).expect("retiring menu GlassPanel at close start");
        assert!(
            (retiring_panel_h - live_before_close).abs() < 1.5,
            "{viewport:?}: mid-transition close must start from live height {live_before_close}, got {retiring_panel_h}"
        );
        let mut h_red = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h_red.dark = dark;
        h_red.host.set_reduced_motion(true);
        let _ = h_red.frame();
        h_red.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        let _ = h_red.frame();
        assert!((sheet_rect(&h_red).height - main_fit).abs() < 1.0, "{viewport:?}: reduced motion opens straight to main fit");
        let red_nav = h_red.tap(PhoneHarness::center(h_red.menu_part_rect(PhoneMenuPart::Row(sub_row)).expect("reduced submenu row")));
        h_red.apply(red_nav);
        let _ = h_red.frame();
        assert!((sheet_rect(&h_red).height - sub_fit).abs() < 1.0, "{viewport:?}: reduced motion snaps instantly to submenu fit");
    }

    let mut land = PhoneHarness::new(Platform::Android, [891.0, 411.0], 1.0, WorkspacePreset::Painter);
    let _ = land.frame();
    let land_policy = land.layout().sheet_policy(layer_ui::PhoneSheetKind::Menu, None, false);
    land.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    land.now += 1_000 * MS;
    let _ = land.frame();
    assert!((sheet_rect(&land).width - land_policy.stops[1]).abs() < 1.0, "landscape menu keeps its exact default width");

    for panel in [Panel::Layers, Panel::Color, Panel::Brushes] {
        let mut dh = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Illustrator);
        let _ = dh.frame();
        let base_drawer = dh.layout().sheet_policy(layer_ui::PhoneSheetKind::Drawer(layer_ui::PhoneDrawerAnchor::Sheet), None, false);
        dh.apply([UiAction::Phone { action: PhoneAction::Panel { panel } }]);
        dh.now += 1_000 * MS;
        let _ = dh.frame();
        let r = dh.host.target_rect(crate::TargetQuery::Drawer).expect("drawer rect");
        assert!(r.height <= base_drawer.stops[1] + 1.0, "{panel:?} drawer keeps its normal open stop ceiling: {} vs {}", r.height, base_drawer.stops[1]);
    }
}

fn open_menu_and_window_row() -> (PhoneHarness, layer_ui::PhoneMenuRoute, [usize; 2]) {
    let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
    h.host.set_reduced_motion(false);
    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let main_route = h.snap.layout.phone.menu_navigation.current();
    let window_row = {
        let view = h.snap.phone_menu.as_deref().expect("phone menu");
        let main = view.pages.iter().find(|p| p.parent.is_none()).expect("main page");
        main.sections.iter().enumerate().find_map(|(s, sec)| {
            sec.iter().enumerate().find_map(|(i, row)| {
                (row.target.is_some() && row.label.eq_ignore_ascii_case("window")).then_some([s, i])
            })
        }).expect("Window row")
    };
    (h, main_route, window_row)
}

fn open_settled_menu_window() -> (PhoneHarness, layer_ui::PhoneMenuRoute, layer_ui::PhoneMenuRoute, [usize; 2], f32) {
    let (mut h, main_route, window_row) = open_menu_and_window_row();
    let main_fit = h.menu_part_rect(PhoneMenuPart::Body).expect("Main fit").height;
    let open_win = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(window_row)).expect("Window row")));
    h.apply(open_win);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let win_route = h.snap.layout.phone.menu_navigation.current();
    (h, main_route, win_route, window_row, main_fit)
}

fn menu_page_x(host: &crate::WorkspaceHost, scene: &ctk_scene::SceneTransaction, route: &layer_ui::PhoneMenuRoute) -> f32 {
    let tx = host.surface_transform(crate::property_nodes::PropertyTarget::PageLayer(
        ctk::PageStack::page_key(
            layer_ui_kit::components::header::phone_menu::phone_menu_pages_stack(),
            ctk::hash_key(route.name()),
        ),
    ));
    scene.transforms.get(tx).map_or(0.0, |n| n.translation[0])
}

fn slow_swipe_menu_right(h: &mut PhoneHarness, id: u64, start: [f32; 2], dx: f32) {
    let _ = h.touch(id, PointerPhase::Down, start, 0);
    for step in 1..=6u64 {
        let x = start[0] + dx * step as f32 / 6.0;
        let _ = h.touch(id, PointerPhase::Move, [x, start[1]], 40);
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    }
    let _ = h.touch(id, PointerPhase::Move, [start[0] + dx, start[1]], 120);
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
}

#[test]
fn steer43_finding3_menu_swipe_regrab_cancel_and_reopen_keep_real_fits() {
    let (mut h, main_route, win_route, window_row, _) = open_settled_menu_window();
    let sheet_rect = |h: &PhoneHarness| h.menu_part_rect(PhoneMenuPart::Body).expect("menu sheet rect");
    let win_fit = sheet_rect(&h).height;
    assert!(win_fit > 600.0, "Window fit expected > 600, got {win_fit}");

    let page_r = sheet_rect(&h);
    let start = [page_r.x + 24.0, page_r.max_y() - 120.0];
    slow_swipe_menu_right(&mut h, 11, start, 137.0);
    let before_release_h = sheet_rect(&h).height;
    let rel1 = h.touch(11, PointerPhase::Up, [start[0] + 137.0, start[1]], 16);
    assert!(rel1.into_ui_actions().next().is_none(), "slow 137 pt swipe must not commit Back");
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);

    h.now += 16 * MS;
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let at_regrab_h = sheet_rect(&h).height;
    assert!(at_regrab_h > before_release_h, "released non-committed swipe must spring back toward Window fit: {before_release_h} -> {at_regrab_h}");
    let _ = h.touch(12, PointerPhase::Down, start, 0);
    let _ = h.touch(12, PointerPhase::Move, [start[0] + 14.0, start[1]], 0);
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let after_regrab_h = sheet_rect(&h).height;
    assert!(
        after_regrab_h < at_regrab_h - 1.0 && after_regrab_h > at_regrab_h - 20.0,
        "regrabbing mid-settle and moving 14 pt must step smoothly toward Main: at_regrab={at_regrab_h} after={after_regrab_h}"
    );

    let _ = h.touch(12, PointerPhase::Cancel, [start[0] + 14.0, start[1]], 16);
    h.now += 1_000 * MS;
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let settled_cancel_h = sheet_rect(&h).height;
    assert!(
        (settled_cancel_h - win_fit).abs() < 2.0,
        "cancelling regrabbed swipe must restore Window fit {win_fit}, got {settled_cancel_h}"
    );

    slow_swipe_menu_right(&mut h, 13, start, 240.0);
    let up = h.touch(13, PointerPhase::Up, [start[0] + 240.0, start[1]], 16);
    for a in up.into_ui_actions() { h.session.dispatch(a).unwrap(); }
    h.publish();
    h.now += 32 * MS;
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let win_row_rect = h.menu_part_rect(PhoneMenuPart::Row(window_row)).expect("visible Window row on Main");
    let reopen_acts = h.tap(PhoneHarness::center(win_row_rect));
    assert!(reopen_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuSelect { .. } })));
    let before_reopen = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let (wx0, mx0, h0) = (menu_page_x(&h.host, &before_reopen.scene, &win_route), menu_page_x(&h.host, &before_reopen.scene, &main_route), sheet_rect(&h).height);
    for a in reopen_acts { h.session.dispatch(a).unwrap(); }
    h.publish();
    let at_reopen = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    assert!((menu_page_x(&h.host, &at_reopen.scene, &win_route) - wx0).abs() < 1.5, "real Window tap during return keeps Window x continuous");
    assert!((menu_page_x(&h.host, &at_reopen.scene, &main_route) - mx0).abs() < 1.5, "real Window tap during return keeps Main x continuous");
    assert!((sheet_rect(&h).height - h0).abs() < 1.5, "real Window tap during return keeps height continuous");
    h.now += 500 * MS;
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let reopened_h = sheet_rect(&h).height;
    let footer_r = h.menu_part_rect(PhoneMenuPart::Strip(0)).expect("menu footer strip after reopen");
    let footer_y_world = footer_r.max_y() + h.host.sheet_rect(h.now).map_or(0.0, |r| (r.max_y() - h.viewport[1]).max(0.0));
    assert!((reopened_h - win_fit).abs() < 2.0, "reopening Window must settle at {win_fit}, got {reopened_h}");
    assert!(footer_y_world <= h.viewport[1] + 1.0, "footer must stay onscreen after reopen: max_y={footer_y_world}");
}

fn menu_pose(h: &mut PhoneHarness, route: &layer_ui::PhoneMenuRoute) -> [f32; 3] {
    let built = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let width = glass_panels(&built).into_iter().map(|(r, _)| r.width).fold(0.0, f32::max);
    [menu_page_x(&h.host, &built.scene, route), h.menu_part_rect(PhoneMenuPart::Body).expect("menu sheet").height, width]
}

#[test]
fn regrabbing_a_returning_menu_page_continues_its_live_settle_whatever_was_built() {
    for gap in [16u64, 48, 96] {
        for (built, unseen) in [(true, false), (true, true), (false, false), (false, true)] {
            let run = |regrab: bool| {
                let (mut h, _, win, _, _) = open_settled_menu_window();
                let sheet = h.menu_part_rect(PhoneMenuPart::Body).expect("Window fit");
                let (x0, y) = (sheet.x + 24.0, sheet.max_y() - 120.0);
                let _ = h.touch(21, PointerPhase::Down, [x0, y], 0);
                let _ = menu_pose(&mut h, &win);
                for dx in [40.0, 105.0, 180.0] {
                    let _ = h.touch(21, PointerPhase::Move, [x0 + dx, y], 16);
                    let _ = menu_pose(&mut h, &win);
                }
                let _ = h.touch(21, PointerPhase::Cancel, [x0 + 180.0, y], 16);
                if built { let _ = menu_pose(&mut h, &win); }
                let down_ns = h.now + gap * MS;
                h.now = down_ns;
                if regrab {
                    let _ = h.touch(22, PointerPhase::Down, [x0 + 20.0, y], 0);
                    if built { let _ = menu_pose(&mut h, &win); }
                }
                h.now = down_ns + 16 * MS;
                if unseen { let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now); }
                if regrab { let _ = h.touch(22, PointerPhase::Move, [x0 + 34.0, y], 0); }
                (sheet.height, menu_pose(&mut h, &win))
            };
            let (fit, [x, height, _]) = run(false);
            let (_, [rx, rheight, _]) = run(true);
            let (want_x, want_height) = (x + 14.0, height + (height - fit) * 14.0 / x);
            assert!(
                (rx - want_x).abs() <= 0.5 && (rheight - want_height).abs() <= 0.5,
                "gap {gap} ms, built {built}, unseen build {unseen}: the regrabbed page sits at x {rx:.2} with height {rheight:.2}, \
                 the returning page continued 14 pt gives x {want_x:.2} with height {want_height:.2}"
            );
        }
    }
}

#[test]
fn a_second_back_swipe_during_the_first_settle_keeps_the_height_and_settles_at_main() {
    let main_fit = {
        let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
        h.host.set_reduced_motion(false);
        h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        h.now += 1_000 * MS;
        let _ = h.frame();
        h.menu_part_rect(PhoneMenuPart::Body).expect("Main fit").height
    };
    for gap in [32u64, 96, 192, 256] {
        let run = |second: bool| {
            let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
            h.host.set_reduced_motion(false);
            h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
            let child = h.snap.phone_menu.as_deref().unwrap().pages.iter()
                .find(|p| p.parent.as_ref().is_some_and(|q| q != &layer_ui::PhoneMenuRoute::default())).expect("a submenu page").id.clone();
            h.apply([UiAction::Phone { action: PhoneAction::MenuSelect { route: child, menu: None } }]);
            h.now += 1_000 * MS;
            let _ = h.frame();
            let y = 575.0;
            let route = |h: &PhoneHarness| h.snap.layout.phone.menu_navigation.current();
            let _ = h.touch(31, PointerPhase::Down, [165.0, y], 0);
            for i in 1..=13 {
                let _ = h.touch(31, PointerPhase::Move, [165.0 + 240.0 * i as f32 / 13.0, y], 16);
                let r = route(&h);
                let _ = menu_pose(&mut h, &r);
            }
            let up: Vec<_> = h.touch(31, PointerPhase::Up, [405.0, y], 16).into_ui_actions().collect();
            for action in up { h.session.dispatch(action).unwrap(); }
            h.publish();
            let up_ns = h.now;
            let parent = route(&h);
            for k in 1..gap / 16 {
                h.now = up_ns + k * 16 * MS;
                let _ = menu_pose(&mut h, &parent);
            }
            h.now = up_ns + gap * MS;
            if second { let _ = h.touch(32, PointerPhase::Down, [135.0, y], 0); }
            let _ = menu_pose(&mut h, &parent);
            h.now += 16 * MS;
            if second { let _ = h.touch(32, PointerPhase::Move, [155.0, y], 0); }
            let picked = menu_pose(&mut h, &parent);
            if second {
                let _ = h.touch(32, PointerPhase::Move, [270.0, y], 16);
                let _ = menu_pose(&mut h, &parent);
                let _ = h.touch(32, PointerPhase::Move, [383.0, y], 16);
                let _ = menu_pose(&mut h, &parent);
                let up: Vec<_> = h.touch(32, PointerPhase::Up, [383.0, y], 16).into_ui_actions().collect();
                for action in up { h.session.dispatch(action).unwrap(); }
                h.publish();
            }
            h.now += 1_000 * MS;
            let end = route(&h);
            (picked, end.clone(), menu_pose(&mut h, &end)[1])
        };
        let ([_, height, width], _, fit) = run(false);
        let ([x, picked, _], end, settled) = run(true);
        let want = if (height - fit).abs() <= 0.5 { height + (main_fit - height) * x / width } else { height };
        assert!(
            (picked - want).abs() <= 0.5,
            "second Back {gap} ms after the first: the pickup puts the sheet at height {picked:.2} with the page at x {x:.2}; the first settle is at {height:.2} toward {fit:.2}, so it should be {want:.2}"
        );
        assert!(
            end == layer_ui::PhoneMenuRoute::default() && (settled - main_fit).abs() <= 0.5,
            "second Back {gap} ms after the first ends on {end:?} at height {settled:.2}, Main fits {main_fit:.2}"
        );
    }
}

#[test]
fn steer43_finding6_linked_menu_transition_keeps_page_and_glass_in_lockstep_and_snaps_on_reduced_motion() {
    use ctk_scene::DrawCmd;
    let glass_h = |scene: &ctk_scene::SceneTransaction| -> f32 {
        scene.display_list.commands.iter().find_map(|cmd| match *cmd {
            DrawCmd::GlassPanel { rect, .. } if rect.width > 300.0 => Some(rect.height),
            _ => None,
        }).expect("menu GlassPanel")
    };
    let back_a11y_bounds = |host: &crate::WorkspaceHost| {
        let id = PhoneMenuPart::Back.node();
        host.build_accessibility_tree().nodes.into_iter().find(|(n, _)| *n == id).and_then(|(_, n)| n.bounds())
    };

    let (mut h, _, window_row) = open_menu_and_window_row();
    let nav = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(window_row)).expect("Window row")));
    for a in nav { h.session.dispatch(a).unwrap(); }
    let t0 = h.now;
    h.publish();
    let win_route = h.snap.layout.phone.menu_navigation.current();
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), t0);

    h.now = t0 + 32 * MS;
    let mut built32 = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let x32 = menu_page_x(&h.host, &built32.scene, &win_route);
    let h32 = glass_h(&built32.scene);
    let back_hit32 = h.menu_part_rect(PhoneMenuPart::Back).expect("Back hit at 32 ms");
    let back_a11y32 = back_a11y_bounds(&h.host).expect("Back a11y at 32 ms");
    assert!(x32 > 100.0 && x32 < 350.0, "linked Window mid-slide x={x32}");
    assert!((back_a11y32.x0 as f32 - back_hit32.x).abs() < 2.0, "linked a11y tracks hit at 32 ms");
    let mut compositor = ctk::CompositorMotionState::new();
    compositor.sync_from(&built32.motion);
    let _ = compositor.apply_and_step(h.now, &mut built32.scene);
    let step48 = compositor.apply_and_step(t0 + 48 * MS, &mut built32.scene);
    assert!(
        !step48.changed,
        "stepping only the compositor during a height-linked slide must not advance Window ahead of glass height ({h32})"
    );

    h.host.set_reduced_motion(true);
    h.now = t0 + 48 * MS;
    let built_red = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let win_fit = h.menu_part_rect(PhoneMenuPart::Body).expect("Window settled").height;
    let h_red = glass_h(&built_red.scene);
    let x_red = menu_page_x(&h.host, &built_red.scene, &win_route);
    let back_hit_red = h.menu_part_rect(PhoneMenuPart::Back).expect("Back settled hit");
    let back_a11y_red = back_a11y_bounds(&h.host).expect("Back settled a11y");
    assert!((h_red - win_fit).abs() < 1.5 && h_red > 650.0, "reduced motion finishes glass height immediately: {h_red} vs {win_fit}");
    assert!(x_red.abs() < 1.0, "reduced motion finishes Window x immediately: {x_red}");
    assert!(back_hit_red.width > 300.0 && ((back_a11y_red.x1 - back_a11y_red.x0) as f32 - back_hit_red.width).abs() < 2.0, "reduced motion finishes Back hit & a11y immediately");

    h.host.set_reduced_motion(false);
    let page_r = h.menu_part_rect(PhoneMenuPart::Body).expect("Window page");
    let start = [page_r.x + 24.0, page_r.max_y() - 120.0];
    let _ = h.touch(61, PointerPhase::Down, start, 0);
    let _ = h.touch(61, PointerPhase::Move, [start[0] + 100.0, start[1]], 16);
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let _ = h.touch(61, PointerPhase::Cancel, [start[0] + 100.0, start[1]], 16);
    let mut built_sw = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let mut sw_comp = ctk::CompositorMotionState::new();
    sw_comp.sync_from(&built_sw.motion);
    let sw_step = sw_comp.apply_and_step(h.now + 32 * MS, &mut built_sw.scene);
    assert!(!sw_step.changed, "linked swipe-back settle shares host clock with glass instead of compositor");
    h.host.set_reduced_motion(true);
    h.now += 16 * MS;
    let built_sw_red = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    assert!(menu_page_x(&h.host, &built_sw_red.scene, &win_route).abs() < 1.0, "reduced motion snaps linked swipe immediately");
    assert!((glass_h(&built_sw_red.scene) - win_fit).abs() < 1.5, "reduced motion snaps linked swipe glass height immediately");

    let (mut h_full, _, win_row_full) = open_menu_and_window_row();
    let grip = h_full.menu_part_rect(PhoneMenuPart::Grip).expect("Main grip");
    let _ = h_full.tap(PhoneHarness::center(grip));
    h_full.now += 1_000 * MS;
    let _ = h_full.frame();
    let full_h = h_full.menu_part_rect(PhoneMenuPart::Body).expect("full Main").height;
    let nav_full = h_full.tap(PhoneHarness::center(h_full.menu_part_rect(PhoneMenuPart::Row(win_row_full)).expect("Window row")));
    for a in nav_full { h_full.session.dispatch(a).unwrap(); }
    let tf0 = h_full.now;
    h_full.publish();
    let mut built_f0 = h_full.host.build_scene(h_full.viewport, h_full.scale, Some(h_full.dark), tf0);
    let mut comp_full = ctk::CompositorMotionState::new();
    comp_full.sync_from(&built_f0.motion);
    let step_f = comp_full.apply_and_step(tf0 + 48 * MS, &mut built_f0.scene);
    assert!(step_f.changed, "full-to-full navigation runs on compositor clock");
    assert!((glass_h(&built_f0.scene) - full_h).abs() < 1.0, "full-to-full keeps glass at full height");
    h_full.host.set_reduced_motion(true);
    h_full.now = tf0 + 48 * MS;
    let built_f_red = h_full.host.build_scene(h_full.viewport, h_full.scale, Some(h_full.dark), h_full.now);
    assert!(menu_page_x(&h_full.host, &built_f_red.scene, &win_route).abs() < 1.0, "reduced motion snaps full-to-full page x immediately");
    assert!(h_full.menu_part_rect(PhoneMenuPart::Back).expect("full-to-full reduced Back hit").width > 300.0);

    h_full.host.set_reduced_motion(false);
    let full_r = h_full.menu_part_rect(PhoneMenuPart::Body).expect("full Window body");
    let full_start = [full_r.x + 24.0, full_r.max_y() - 120.0];
    slow_swipe_menu_right(&mut h_full, 62, full_start, 137.0);
    let _ = h_full.touch(62, PointerPhase::Cancel, [full_start[0] + 137.0, full_start[1]], 16);
    let t_sw0 = h_full.now;
    let mut built_fsw = h_full.host.build_scene(h_full.viewport, h_full.scale, Some(h_full.dark), t_sw0);
    h_full.host.record_submitted_scene(1);
    h_full.host.ack_scene_presented(1);
    let mut comp_fsw = ctk::CompositorMotionState::new();
    comp_fsw.sync_from(&built_fsw.motion);
    let mut prev_x = menu_page_x(&h_full.host, &built_fsw.scene, &win_route);
    assert!((prev_x - 137.0).abs() < 1.5, "full-to-full cancel starts at 137, got {prev_x}");
    for dt in [32u64, 64, 96] {
        let step = comp_fsw.apply_and_step(t_sw0 + dt * MS, &mut built_fsw.scene);
        assert!(step.changed, "full-to-full cancelled swipe runs on compositor clock at +{dt} ms");
        let cur_x = menu_page_x(&h_full.host, &built_fsw.scene, &win_route);
        assert!(cur_x < prev_x - 1.0 && cur_x > 0.0, "full-to-full cancel decreases monotonically at +{dt} ms: {prev_x} -> {cur_x}");
        let offs = built_fsw.scene.hit_regions.sample_transforms(&built_fsw.scene.transforms);
        let _ = h_full.host.ack_presented_transforms(1, offs);
        let back_hit = h_full.host.presented_layout().unwrap().hits.iter().find_map(|(r, hit)| {
            (h_full.host.presented_layout().unwrap().parts.phone_menu(*hit) == Some(PhoneMenuPart::Back)).then_some(*r)
        }).expect("presented Back hit");
        let back_a11y = back_a11y_bounds(&h_full.host).expect("Back a11y");
        assert!((back_a11y.x0 as f32 - back_hit.x).abs() < 2.0, "full-to-full cancel a11y tracks hit at +{dt} ms");
        prev_x = cur_x;
    }
    h_full.host.set_reduced_motion(true);
    h_full.now = t_sw0 + 96 * MS;
    let snapped = h_full.host.build_scene(h_full.viewport, h_full.scale, Some(h_full.dark), h_full.now);
    assert!(menu_page_x(&h_full.host, &snapped.scene, &win_route).abs() < 1.0, "reduced motion snaps full-to-full cancelled swipe to 0");
    assert!((glass_h(&snapped.scene) - full_h).abs() < 1.0, "reduced motion keeps full height");
}

#[test]
fn steer43_finding8_grip_press_mid_navigation_keeps_footer_pinned_and_slider_shift_consistent() {
    let (mut h, _, window_row) = open_menu_and_window_row();
    let main_fit = h.menu_part_rect(PhoneMenuPart::Body).expect("Main fit").height;
    let slider_x = |h: &PhoneHarness| -> f32 {
        h.part_rect(PhonePart::Slider(0)).expect("size slider").x
    };
    let pull_100_slider_x = |h: &mut PhoneHarness, id: u64| -> f32 {
        let g = h.menu_part_rect(PhoneMenuPart::Grip).expect("menu grip");
        let c = PhoneHarness::center(g);
        let _ = h.touch(id, PointerPhase::Down, c, 0);
        let _ = h.touch(id, PointerPhase::Move, [c[0], c[1] + 100.0], 16);
        let _ = h.frame();
        let x = slider_x(h);
        let _ = h.touch(id, PointerPhase::Cancel, [c[0], c[1] + 100.0], 16);
        h.now += 1_000 * MS;
        let _ = h.frame();
        x
    };

    let nav = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(window_row)).expect("Window row")));
    for a in nav { h.session.dispatch(a).unwrap(); }
    let t0 = h.now;
    h.publish();
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), t0);

    h.now = t0 + 32 * MS;
    let built_before = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let menu_footer_y = |h: &PhoneHarness, built: &crate::BuiltScene| -> f32 {
        let strip = h.menu_part_rect(PhoneMenuPart::Strip(0)).expect("footer strip");
        let root_off = built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
            ctk_scene::DrawCmd::GlassPanel { rect, transform, .. } if rect.width > 300.0 => {
                Some(built.scene.transforms.world_offset(transform)[1])
            }
            _ => None,
        }).unwrap_or(0.0);
        strip.max_y() + root_off
    };
    let footer_before_y = menu_footer_y(&h, &built_before);
    let grip = h.menu_part_rect(PhoneMenuPart::Grip).expect("grip at 32ms");
    let _ = h.touch(21, PointerPhase::Down, PhoneHarness::center(grip), 0);
    let built_after = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let footer_after_y = menu_footer_y(&h, &built_after);
    assert!(
        (footer_after_y - footer_before_y).abs() < 1.5,
        "pressing grip 32 ms into Main -> Window must not jump footer: {footer_before_y} -> {footer_after_y}"
    );
    let _ = h.touch(21, PointerPhase::Cancel, PhoneHarness::center(grip), 16);
    h.now += 1_000 * MS;
    let _ = h.frame();

    let back_acts = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Back).expect("Back to Main")));
    h.apply(back_acts);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let h_after_nav = h.menu_part_rect(PhoneMenuPart::Body).expect("Main after Back").height;
    assert!((h_after_nav - main_fit).abs() < 1.5, "Main returned to intermediate fit {main_fit}, got {h_after_nav}");

    let x_after_nav = pull_100_slider_x(&mut h, 22);
    let g1 = h.menu_part_rect(PhoneMenuPart::Grip).expect("toggle Main to full");
    let _ = h.tap(PhoneHarness::center(g1));
    h.now += 1_000 * MS;
    let _ = h.frame();
    let full_h = h.menu_part_rect(PhoneMenuPart::Body).expect("Main toggled to full").height;
    assert!(full_h > main_fit + 100.0, "distinct 3-stop intermediate fit required: fit={main_fit} full={full_h}");
    let g2 = h.menu_part_rect(PhoneMenuPart::Grip).expect("toggle Main back to fit");
    let _ = h.tap(PhoneHarness::center(g2));
    h.now += 1_000 * MS;
    let _ = h.frame();
    let returned_h = h.menu_part_rect(PhoneMenuPart::Body).expect("Main toggled back to fit").height;
    assert!((returned_h - main_fit).abs() < 1.5, "second toggle returns to intermediate fit {main_fit}, got {returned_h}");
    let x_after_toggle = pull_100_slider_x(&mut h, 23);
    assert!(
        (x_after_nav - x_after_toggle).abs() < 1.0,
        "100 pt pull from intermediate-fit Main must shift sliders identically after nav ({x_after_nav}) and after fit->full->fit toggle ({x_after_toggle})"
    );
}

#[test]
fn steer43_finding11_menu_growth_reuses_cached_page_layout() {
    use ctk::text_edit::{KEYSYM_DOWN, KEYSYM_UP};
    use ctk::{KeyModifiers, KeyPress};
    use layer_ui_kit::components::header::phone_menu::capture_phone_menu_page_placements;
    let (mut h, _, window_row) = open_menu_and_window_row();
    let nav = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(window_row)).expect("Window row")));
    for a in nav { h.session.dispatch(a).unwrap(); }
    let t0 = h.now;
    let ((heights, build_steps), placements) = capture_phone_menu_page_placements(|| {
        h.publish();
        let mut hs = Vec::new();
        let mut steps = Vec::new();
        for step in 0..=14u64 {
            h.now = t0 + step * 16 * MS;
            let (_, mounted) = crate::tests::capture_mounted_builds(|| {
                let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
            });
            if mounted.contains(&crate::hit::ComponentKey::PhoneMenu) {
                steps.push(step);
            }
            hs.push(h.menu_part_rect(PhoneMenuPart::Body).expect("growing menu rect").height);
        }
        (hs, steps)
    });
    assert_eq!(build_steps.len(), 1, "15 growth frames must rebuild PhoneMenu exactly once, got steps {build_steps:?}");
    assert_eq!(placements, 1, "15 growth frames must place Window page exactly once, got {placements}");
    assert!(*heights.last().unwrap() > heights.first().unwrap() + 100.0, "sheet height actually grew across the 15 frames: {heights:?}");

    h.now = t0 + 1_000 * MS;
    let _ = h.frame();
    let focused_before = h.host.focused_a11y_node();
    let focus_rect_in = |built: &crate::BuiltScene| -> Option<ctk_scene::Rect> {
        built.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
            ctk_scene::DrawCmd::StrokeQuad { rect, transform, .. } if rect.width > 300.0 && rect.height >= 28.0 && rect.height <= 40.0 => {
                let off = built.scene.transforms.world_offset(transform);
                Some(rect.translate(off[0], off[1]))
            }
            _ => None,
        })
    };
    let (((down_built, up_built, focused_after_down, focused_after_up), key_builds_nav), key_placements_nav) = capture_phone_menu_page_placements(|| {
        crate::tests::capture_mounted_builds(|| {
            let _ = h.host.key_event(&KeyPress { keysym: KEYSYM_DOWN, utf8: String::new(), modifiers: KeyModifiers::default() }, h.now);
            let f1 = h.host.focused_a11y_node();
            let b1 = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
            let _ = h.host.key_event(&KeyPress { keysym: KEYSYM_UP, utf8: String::new(), modifiers: KeyModifiers::default() }, h.now);
            let f2 = h.host.focused_a11y_node();
            let b2 = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
            (b1, b2, f1, f2)
        })
    });
    let key_menu_builds = key_builds_nav.iter().filter(|k| **k == crate::hit::ComponentKey::PhoneMenu).count();
    assert_eq!(key_placements_nav, 0, "keyboard navigation must perform 0 page placements, got {key_placements_nav}");
    assert_eq!(key_menu_builds, 0, "keyboard focus navigation must not rebuild PhoneMenu, got {key_builds_nav:?}");
    assert_ne!(focused_after_down, focused_before, "Down must move focus");
    assert_eq!(focused_after_up, focused_before, "Up must restore focus");
    let ring_down = focus_rect_in(&down_built).expect("visible focus highlight after Down");
    let ring_up = focus_rect_in(&up_built).expect("visible focus highlight after Up");
    assert!(ring_down.y > ring_up.y + 10.0, "focus highlight must move with Down/Up: down={ring_down:?} up={ring_up:?}");

    let ((_, noop_builds), noop_placements) = capture_phone_menu_page_placements(|| {
        crate::tests::capture_mounted_builds(|| {
            let _ = h.host.key_event(&KeyPress { keysym: 0x0061, utf8: "a".to_owned(), modifiers: KeyModifiers::default() }, h.now);
            let _ = h.frame();
        })
    });
    let noop_menu_builds = noop_builds.iter().filter(|k| **k == crate::hit::ComponentKey::PhoneMenu).count();
    assert_eq!(noop_placements, 0, "unhandled key must perform 0 page placements");
    assert_eq!(noop_menu_builds, 0, "non-changing keyboard input must not rebuild PhoneMenu, got {noop_menu_builds}");

    let ((light_h, dark_h), theme_placements) = capture_phone_menu_page_placements(|| {
        h.dark = false;
        h.now += 16 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(false), h.now);
        let light = h.menu_part_rect(PhoneMenuPart::Body).expect("light page rect").height;
        h.dark = true;
        h.now += 16 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(true), h.now);
        let dark = h.menu_part_rect(PhoneMenuPart::Body).expect("dark page rect").height;
        (light, dark)
    });
    assert_eq!(theme_placements, 0, "theme switch must reuse cached menu page layout");
    assert!((light_h - dark_h).abs() < 0.5, "menu height must be palette-independent: light={light_h} dark={dark_h}");
}

#[test]
fn steer46_item4_focus_ring_tracks_wheel_and_compositor_slide_in_light_and_dark() {
    use ctk::text_edit::KEYSYM_DOWN;
    use ctk::{CompositorMotionState, KeyModifiers, KeyPress};
    use layer_ui_kit::components::header::phone_menu::capture_phone_menu_page_placements;

    fn ring_world_rect(scene: &ctk_scene::SceneTransaction) -> Option<ctk_scene::Rect> {
        scene.display_list.commands.iter().find_map(|cmd| match *cmd {
            ctk_scene::DrawCmd::StrokeQuad { rect, transform, .. } if rect.width > 300.0 && rect.height >= 28.0 && rect.height <= 40.0 => {
                let off = scene.transforms.world_offset(transform);
                Some(rect.translate(off[0], off[1]))
            }
            _ => None,
        })
    }

    fn focused_row_bounds(h: &PhoneHarness, node: accesskit::NodeId) -> (ctk_scene::Rect, accesskit::Rect) {
        let layout = h.host.presented_layout().unwrap_or_else(|| std::sync::Arc::new(h.host.latest_layout().clone()));
        let mut scrolls = Vec::new();
        layout.scroll_bindings.fill_hit_offsets(|key| (Some(h.host.scroll_offset(key)), false), &mut scrolls);
        let hit = layout.hits.iter().find_map(|(rect, hit)| {
            layout.parts.phone_menu(*hit).filter(|p| p.node() == node).map(|_| {
                layout.hits.rect_of(&scrolls, hit).unwrap_or(*rect)
            })
        }).expect("focused row hit rect");
        let a11y = h.host.build_accessibility_tree().nodes.into_iter()
            .find(|(id, _)| *id == node)
            .and_then(|(_, n)| n.bounds())
            .expect("focused row a11y bounds");
        (hit, a11y)
    }

    fn check_wheel(dark: bool) {
        let (mut h, _, _, _, _) = open_settled_menu_window();
        h.dark = dark;
        let _ = h.frame();
        h.host.record_submitted_scene(1);
        h.host.ack_scene_presented(1);

        let (((built1, focused), key_builds), key_placements) = capture_phone_menu_page_placements(|| {
            crate::tests::capture_mounted_builds(|| {
                let _ = h.host.key_event(&KeyPress { keysym: KEYSYM_DOWN, utf8: String::new(), modifiers: KeyModifiers::default() }, h.now);
                let f = h.host.focused_a11y_node().expect("focused node after Down");
                let b = h.host.build_scene(h.viewport, h.scale, Some(dark), h.now);
                (b, f)
            })
        });
        assert_eq!(key_placements, 0, "dark={dark}: Down must perform 0 placements");
        assert!(!key_builds.contains(&crate::hit::ComponentKey::PhoneMenu), "dark={dark}: Down must not rebuild PhoneMenu: {key_builds:?}");
        h.host.record_submitted_scene(2);
        h.host.ack_scene_presented(2);
        let ring1 = ring_world_rect(&built1.scene).expect("focus ring after Down");
        let (hit1, a11y1) = focused_row_bounds(&h, focused);
        assert!((ring1.y - hit1.y).abs() < 1.5 && (ring1.x - hit1.x).abs() < 1.5, "dark={dark}: initial ring {ring1:?} must match row hit {hit1:?}");
        assert!((ring1.y - a11y1.y0 as f32).abs() < 1.5, "dark={dark}: initial ring {ring1:?} must match a11y {a11y1:?}");

        h.now += MS;
        let _ = h.host.scroll_event_for_sample(ctk::ScrollInput::new([205.0, 400.0], [0.0, 32.0], h.now), (2, None, None));
        h.now += 16 * MS;
        let built2 = h.host.build_scene(h.viewport, h.scale, Some(dark), h.now);
        h.host.record_submitted_scene(3);
        h.host.ack_scene_presented(3);
        let ring2 = ring_world_rect(&built2.scene).expect("focus ring after wheel +32");
        let (hit2, a11y2) = focused_row_bounds(&h, focused);
        assert!((hit2.y - (hit1.y - 32.0)).abs() < 1.5, "dark={dark}: row must scroll up 32 pt: {hit1:?} -> {hit2:?}");
        assert!((ring2.y - hit2.y).abs() < 1.5 && (ring2.x - hit2.x).abs() < 1.5, "dark={dark}: ring after wheel {ring2:?} must track row {hit2:?}");
        assert!((ring2.y - a11y2.y0 as f32).abs() < 1.5, "dark={dark}: ring after wheel {ring2:?} must track a11y {a11y2:?}");
    }

    fn check_compositor_slide(dark: bool) {
        let mut h = open_pinned_full_menu_window(dark, false);
        let built0 = h.frame();
        let t0 = h.now;
        h.host.record_submitted_scene(1);
        h.host.ack_scene_presented(1);

        let mut motion = CompositorMotionState::new();
        motion.sync_from(&built0.motion);
        let mut scene33 = built0.scene.clone();
        let _ = motion.apply_and_step(t0 + 33 * MS, &mut scene33);
        let offs33 = scene33.hit_regions.sample_transforms(&scene33.transforms);
        assert!(h.host.ack_presented_transforms(1, offs33));

        h.now = t0 + 33 * MS;
        let (((built33, focused), key_builds), key_placements) = capture_phone_menu_page_placements(|| {
            crate::tests::capture_mounted_builds(|| {
                let _ = h.host.key_event(&KeyPress { keysym: KEYSYM_DOWN, utf8: String::new(), modifiers: KeyModifiers::default() }, h.now);
                let f = h.host.focused_a11y_node().expect("focused node during slide");
                let b = h.host.build_scene(h.viewport, h.scale, Some(dark), h.now);
                (b, f)
            })
        });
        assert_eq!(key_placements, 0, "dark={dark}: Down during slide must perform 0 placements");
        assert!(!key_builds.contains(&crate::hit::ComponentKey::PhoneMenu), "dark={dark}: Down during slide must not rebuild PhoneMenu: {key_builds:?}");
        h.host.record_submitted_scene(2);
        h.host.ack_scene_presented(2);
        let mut scene = built33.scene.clone();
        motion.sync_from(&built33.motion);
        let _ = motion.apply_and_step(t0 + 33 * MS, &mut scene);
        let offs_after_key = scene.hit_regions.sample_transforms(&scene.transforms);
        let _ = h.host.ack_presented_transforms(2, offs_after_key);
        let ring33 = ring_world_rect(&scene).expect("focus ring at +33 ms");
        let (hit33, a11y33) = focused_row_bounds(&h, focused);
        assert!(hit33.x > 150.0, "dark={dark}: row must be mid-slide at +33 ms: {hit33:?}");
        assert!((ring33.x - hit33.x).abs() < 2.0 && (ring33.y - hit33.y).abs() < 2.0, "dark={dark}: ring at +33 ms {ring33:?} must track row {hit33:?}");
        assert!((ring33.x - a11y33.x0 as f32).abs() < 2.0, "dark={dark}: ring at +33 ms {ring33:?} must track a11y {a11y33:?}");

        let _ = motion.apply_and_step(t0 + 80 * MS, &mut scene);
        let offs80 = scene.hit_regions.sample_transforms(&scene.transforms);
        let _ = h.host.ack_presented_transforms(2, offs80);
        let ring80 = ring_world_rect(&scene).expect("focus ring at +80 ms compositor step");
        let (hit80, a11y80) = focused_row_bounds(&h, focused);
        assert!(hit80.x < hit33.x - 80.0, "dark={dark}: compositor slide must advance row left: {hit33:?} -> {hit80:?}");
        assert!((ring80.x - hit80.x).abs() < 2.0 && (ring80.y - hit80.y).abs() < 2.0, "dark={dark}: compositor-only ring at +80 ms {ring80:?} must track row {hit80:?}");
        assert!((ring80.x - a11y80.x0 as f32).abs() < 2.0, "dark={dark}: compositor-only ring at +80 ms {ring80:?} must track a11y {a11y80:?}");
    }

    for dark in [false, true] {
        check_wheel(dark);
        check_compositor_slide(dark);
    }
}

#[test]
fn steer44_finding3a_committed_menu_swipe_continues_window_and_main_without_jump() {
    let (mut h, main_route, win_route, _, _) = open_settled_menu_window();
    let page_r = h.menu_part_rect(PhoneMenuPart::Body).expect("Window page");
    let start = [page_r.x + 24.0, page_r.max_y() - 120.0];
    slow_swipe_menu_right(&mut h, 31, start, 240.0);
    let before_up = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let win_x_before = menu_page_x(&h.host, &before_up.scene, &win_route);
    let main_x_before = menu_page_x(&h.host, &before_up.scene, &main_route);
    let h_before = h.menu_part_rect(PhoneMenuPart::Body).expect("height before commit").height;
    assert!(win_x_before > 220.0, "Window dragged right ~240 pt, got {win_x_before}");
    assert!(main_x_before < -100.0 && main_x_before > -200.0, "Main dragged in to ~-155 pt, got {main_x_before}");

    let up = h.touch(31, PointerPhase::Up, [start[0] + 240.0, start[1]], 16);
    let acts: Vec<_> = up.into_ui_actions().collect();
    assert!(acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })));
    let before_dispatch = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let (wx_rel, mx_rel, h_rel) = (
        menu_page_x(&h.host, &before_dispatch.scene, &win_route),
        menu_page_x(&h.host, &before_dispatch.scene, &main_route),
        h.menu_part_rect(PhoneMenuPart::Body).expect("height at release").height,
    );
    assert!((wx_rel - win_x_before).abs() < 2.0 && (mx_rel - main_x_before).abs() < 2.0 && (h_rel - h_before).abs() < 2.0);
    for a in acts { h.session.dispatch(a).unwrap(); }
    h.publish();
    let after_dispatch = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let win_x_after = menu_page_x(&h.host, &after_dispatch.scene, &win_route);
    let main_x_after = menu_page_x(&h.host, &after_dispatch.scene, &main_route);
    let h_after = h.menu_part_rect(PhoneMenuPart::Body).expect("height after dispatch").height;
    assert!((win_x_after - wx_rel).abs() < 1.0, "committed swipe-back must continue Window at exact timestamp: {wx_rel} -> {win_x_after}");
    assert!((main_x_after - mx_rel).abs() < 1.0, "committed swipe-back must continue Main at exact timestamp: {mx_rel} -> {main_x_after}");
    assert!((h_after - h_rel).abs() < 1.0, "committed swipe-back must keep height continuous: {h_rel} -> {h_after}");
}

#[test]
fn steer44_finding3b_grip_pickup_during_returning_swipe_keeps_source_fit() {
    let (mut h, _, win_route, _, main_fit) = open_settled_menu_window();
    let win_fit = h.menu_part_rect(PhoneMenuPart::Body).expect("Window fit").height;
    assert!(win_fit > main_fit + 150.0, "Window {win_fit} must be taller than Main {main_fit}");

    let page_r = h.menu_part_rect(PhoneMenuPart::Body).expect("Window page");
    let start = [page_r.x + 24.0, page_r.max_y() - 120.0];
    slow_swipe_menu_right(&mut h, 32, start, 137.0);
    let rel = h.touch(32, PointerPhase::Up, [start[0] + 137.0, start[1]], 16);
    assert!(rel.into_ui_actions().next().is_none(), "slow 137 pt swipe must return to Window");
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);

    h.now += 16 * MS;
    let built16 = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let mid_h = h.menu_part_rect(PhoneMenuPart::Body).expect("mid-return page at +16 ms").height;
    let mid_x = menu_page_x(&h.host, &built16.scene, &win_route);
    assert!(mid_h > main_fit + 50.0 && mid_h < win_fit - 10.0, "mid-return +16 ms height expected ~625, got {mid_h}");
    assert!(mid_x > 80.0 && mid_x < 140.0, "mid-return +16 ms x expected ~124, got {mid_x}");

    let grip = h.menu_part_rect(PhoneMenuPart::Grip).expect("grip during return at +16 ms");
    let _ = h.touch(33, PointerPhase::Down, PhoneHarness::center(grip), 0);
    let at_down = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let down_h = h.menu_part_rect(PhoneMenuPart::Body).expect("height on grip Down").height;
    let down_x = menu_page_x(&h.host, &at_down.scene, &win_route);
    assert!((down_h - mid_h).abs() < 1.5, "grip Down at +16 ms must preserve height {mid_h}, got {down_h}");
    assert!((down_x - mid_x).abs() < 1.5, "grip Down at +16 ms must preserve x {mid_x}, got {down_x}");

    let _ = h.touch(33, PointerPhase::Cancel, PhoneHarness::center(grip), 16);
    let mid_cancel = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let cancel_h = h.menu_part_rect(PhoneMenuPart::Body).expect("height right after grip cancel").height;
    assert!(cancel_h >= mid_h - 1.5 && cancel_h <= win_fit + 1.5, "mid-cancel must return toward Window fit, not Main: mid={mid_h} cancel={cancel_h}");
    assert!(menu_page_x(&h.host, &mid_cancel.scene, &win_route) < mid_x + 1.0);

    h.now += 1_000 * MS;
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    assert_eq!(h.snap.layout.phone.menu_navigation.current(), win_route, "Window remains selected");
    let final_h = h.menu_part_rect(PhoneMenuPart::Body).expect("settled Window").height;
    assert!(
        (final_h - win_fit).abs() < 2.0,
        "cancelling grip during returning swipe must settle at Window fit {win_fit}, not Main {main_fit}; got {final_h}"
    );
}

#[test]
fn steer44_finding4_window_mid_growth_scroll_uses_presented_extent_not_queued() {
    let scroll_key = crate::panel_ctx::scroll_keys::OverlayScroll::PhoneMenu.key();
    let (mut h, _, window_row) = open_menu_and_window_row();
    let nav = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(window_row)).expect("Window row")));
    for a in nav { h.session.dispatch(a).unwrap(); }
    let t0 = h.now;
    h.publish();
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), t0);

    h.now = t0 + 32 * MS;
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    h.host.record_submitted_scene(1);
    h.host.ack_scene_presented(1);
    let expected_max = h.host.presented_layout().unwrap().scroll_bindings.get(&scroll_key).expect("Window scroll binding").max_scroll_y;
    assert!((expected_max - 375.0).abs() < 2.0, "independent Window scroll oracle expected ~375 pt, got {expected_max}");

    let src = PointerSource::Touch { id: 44 };
    let _ = h.host.dispatch_pointer_for_sample(
        PointerEvent::from_source(src, PointerPhase::Down, [305.0, 600.0], h.viewport, h.now).with_device_ns(h.now),
        1, None, None,
    );
    h.now += MS;
    let _ = h.host.dispatch_pointer_for_sample(
        PointerEvent::from_source(src, PointerPhase::Move, [305.0, 450.0], h.viewport, h.now).with_device_ns(h.now),
        1, None, None,
    );
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    h.host.record_submitted_scene(2);

    h.now += 16 * MS;
    let _ = h.host.dispatch_pointer_for_sample(
        PointerEvent::from_source(src, PointerPhase::Move, [305.0, 40.0], h.viewport, h.now).with_device_ns(h.now),
        1, None, None,
    );
    h.now += 160 * MS;
    let _ = h.host.dispatch_pointer_for_sample(
        PointerEvent::from_source(src, PointerPhase::Up, [305.0, 40.0], h.viewport, h.now).with_device_ns(h.now),
        1, None, None,
    );
    let offset_at_release = h.host.scroll_offset(scroll_key);
    assert!(
        (offset_at_release - 375.0).abs() < 2.0 && (offset_at_release - expected_max).abs() < 1.5,
        "release offset must match independent ~375 pt presented-extent limit ({expected_max}), got {offset_at_release}"
    );
}

#[test]
fn steer44_finding5_swiping_incoming_window_continues_from_its_motion_at_the_input() {
    let at_47 = |dx: f32| {
        let (mut h, _, window_row) = open_menu_and_window_row();
        let nav = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(window_row)).expect("Window row")));
        for a in nav { h.session.dispatch(a).unwrap(); }
        let t0 = h.now;
        h.publish();
        let win_route = h.snap.layout.phone.menu_navigation.current();
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), t0);

        h.now = t0 + 33 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        h.host.record_submitted_scene(1);
        h.host.ack_scene_presented(1);
        let back33 = h.menu_part_rect(PhoneMenuPart::Back).expect("visible incoming Back at 33 ms");
        let press_pt = [back33.x + 24.0, back33.max_y() + 80.0];
        let src = PointerSource::Touch { id: 55 };
        let _ = h.host.dispatch_pointer_for_sample(
            PointerEvent::from_source(src, PointerPhase::Down, press_pt, h.viewport, h.now).with_device_ns(h.now),
            1, None, None,
        );

        h.now = t0 + 46 * MS;
        let built46 = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        h.host.record_submitted_scene(2);
        h.host.ack_scene_presented(2);
        let x46 = menu_page_x(&h.host, &built46.scene, &win_route);
        let h46 = h.menu_part_rect(PhoneMenuPart::Body).expect("sheet at 46 ms").height;

        h.now = t0 + 47 * MS;
        let _ = h.host.dispatch_pointer_for_sample(
            PointerEvent::from_source(src, PointerPhase::Move, [press_pt[0] + dx, press_pt[1]], h.viewport, h.now).with_device_ns(h.now),
            2, None, None,
        );
        let built47 = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let x47 = menu_page_x(&h.host, &built47.scene, &win_route);
        let h47 = h.menu_part_rect(PhoneMenuPart::Body).expect("sheet at 47 ms").height;
        (x46, h46, x47, h47)
    };
    let ((x46, _, still47, _), (_, h46, x47, h47)) = (at_47(0.0), at_47(14.0));
    assert!(x46 > 100.0 && x46 < 300.0, "Window incoming x at 46 ms: {x46}");
    assert!((x47 - (still47 + 14.0)).abs() < 1.5, "swiping incoming Window right 14 pt must continue from its slide at the input, {still47}, got {x47}");
    assert!(h47 < h46 - 1.0 && h47 > h46 - 25.0, "swiping incoming Window right 14 pt must shrink from the height at 46 ms, {h46}, got {h47}");
}

#[test]
fn steer44_finding7_regrabbing_returning_swipe_after_hold_samples_pickup_not_down() {
    let (mut h, _, win_route, _, _) = open_settled_menu_window();
    let page_r = h.menu_part_rect(PhoneMenuPart::Body).expect("Window page");
    let start = [page_r.x + 24.0, page_r.max_y() - 120.0];
    slow_swipe_menu_right(&mut h, 71, start, 137.0);
    let _ = h.touch(71, PointerPhase::Cancel, [start[0] + 137.0, start[1]], 16);
    let t_cancel = h.now;
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), t_cancel);

    h.now = t_cancel + 17 * MS;
    let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    h.host.record_submitted_scene(1);
    h.host.ack_scene_presented(1);
    let src2 = PointerSource::Touch { id: 72 };
    let _ = h.host.dispatch_pointer_for_sample(
        PointerEvent::from_source(src2, PointerPhase::Down, start, h.viewport, h.now).with_device_ns(h.now),
        1, None, None,
    );

    h.now = t_cancel + (17 + 80) * MS;
    let before_move = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    h.host.record_submitted_scene(2);
    h.host.ack_scene_presented(2);
    let x_before = menu_page_x(&h.host, &before_move.scene, &win_route);
    let h_before = h.menu_part_rect(PhoneMenuPart::Body).expect("height before pickup").height;
    assert!(x_before > 5.0 && x_before < 60.0, "during 80 ms hold, returning swipe must have approached rest: x={x_before}");

    let _ = h.host.dispatch_pointer_for_sample(
        PointerEvent::from_source(src2, PointerPhase::Move, [start[0] + 14.0, start[1]], h.viewport, h.now).with_device_ns(h.now),
        2, None, None,
    );
    let after_move = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
    let x_after = menu_page_x(&h.host, &after_move.scene, &win_route);
    let h_after = h.menu_part_rect(PhoneMenuPart::Body).expect("height after pickup").height;
    assert!((x_after - (x_before + 14.0)).abs() < 1.5, "regrab after 80 ms hold must continue from pickup x={x_before} + 14, got {x_after}");
    assert!(h_after < h_before - 1.0 && h_after > h_before - 25.0, "regrab height after 80 ms hold must shrink from {h_before} toward Main, got {h_after}");
}

#[test]
fn steer45_item1_reversed_cancelled_and_delayed_menu_swipe_back_stay_continuous() {
    {
        let (mut h, main_route, win_route, window_row, _) = open_settled_menu_window();
        let page_r = h.menu_part_rect(PhoneMenuPart::Body).expect("Window body");
        let start = [page_r.x + 24.0, page_r.max_y() - 120.0];
        slow_swipe_menu_right(&mut h, 101, start, 240.0);
        let acts: Vec<_> = h.touch(101, PointerPhase::Up, [start[0] + 240.0, start[1]], 16).into_ui_actions().collect();
        assert!(acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })));
        for a in acts { h.session.dispatch(a).unwrap(); }
        h.publish();
        h.now += 32 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let row_rect = h.menu_part_rect(PhoneMenuPart::Row(window_row)).expect("visible Window row on Main at +32 ms");
        let sel_acts = h.tap(PhoneHarness::center(row_rect));
        assert!(sel_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuSelect { .. } })));
        let before = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let win_x_before = menu_page_x(&h.host, &before.scene, &win_route);
        let main_x_before = menu_page_x(&h.host, &before.scene, &main_route);
        let h_before = h.menu_part_rect(PhoneMenuPart::Body).expect("height before reverse").height;
        assert!(win_x_before > 240.0 && win_x_before < 385.0, "expected mid-return Window x, got {win_x_before}");
        assert!(main_x_before < -10.0 && main_x_before > -160.0, "expected mid-return Main x, got {main_x_before}");
        for a in sel_acts { h.session.dispatch(a).unwrap(); }
        h.publish();
        let after = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let win_x_after = menu_page_x(&h.host, &after.scene, &win_route);
        let main_x_after = menu_page_x(&h.host, &after.scene, &main_route);
        let h_after = h.menu_part_rect(PhoneMenuPart::Body).expect("height after reverse").height;
        assert!((win_x_after - win_x_before).abs() < 1.5, "reversed Back must keep Window x continuous: {win_x_before} -> {win_x_after}");
        assert!((main_x_after - main_x_before).abs() < 1.5, "reversed Back must keep Main x continuous: {main_x_before} -> {main_x_after}");
        assert!((h_after - h_before).abs() < 1.5, "reversed Back must keep height continuous: {h_before} -> {h_after}");

        h.now += 16 * MS;
        let mid_rev = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        h.host.record_submitted_scene(40);
        h.host.ack_scene_presented(40);
        let back_rect = h.menu_part_rect(PhoneMenuPart::Back).expect("visible Back at +16 ms after first reversal");
        let back_pt = PhoneHarness::center(back_rect);
        let win_mid = menu_page_x(&h.host, &mid_rev.scene, &win_route);
        let main_mid = menu_page_x(&h.host, &mid_rev.scene, &main_route);
        let _ = h.touch(104, PointerPhase::Down, back_pt, 2);
        let back_acts: Vec<_> = h.touch(104, PointerPhase::Up, back_pt, 20).into_ui_actions().collect();
        assert!(back_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })));
        for a in back_acts { h.session.dispatch(a).unwrap(); }
        h.publish();
        let after_second = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let win_x_second = menu_page_x(&h.host, &after_second.scene, &win_route);
        let main_x_second = menu_page_x(&h.host, &after_second.scene, &main_route);
        assert!(
            win_x_second > 100.0 && win_x_second < win_mid + 1.0 && main_x_second > -295.0 && main_x_second < main_mid + 1.0,
            "second reversal with no intervening content build must stay continuous from ({win_mid}, {main_mid}), got ({win_x_second}, {main_x_second})",
        );
    }

    for late_ms in [300u64, 600u64] {
        let (mut h, main_route, _, _, main_fit) = open_settled_menu_window();
        let page_r = h.menu_part_rect(PhoneMenuPart::Body).expect("Window body");
        let start = [page_r.x + 24.0, page_r.max_y() - 120.0];
        slow_swipe_menu_right(&mut h, 105, start, 240.0);
        let acts: Vec<_> = h.touch(105, PointerPhase::Up, [start[0] + 240.0, start[1]], 16).into_ui_actions().collect();
        assert!(acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })));
        for a in acts { h.session.dispatch(a).unwrap(); }
        h.publish();
        h.now += late_ms * MS;
        let late = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let main_x = menu_page_x(&h.host, &late.scene, &main_route);
        let h_late = h.menu_part_rect(PhoneMenuPart::Body).expect("height at late first build").height;
        assert!(main_x.abs() < 1.0, "late first build at +{late_ms} ms must land Main at x=0, got {main_x}");
        assert!((h_late - main_fit).abs() < 1.5, "late first build at +{late_ms} ms must sit at Main fit {main_fit}, got {h_late}");
        h.now += 16 * MS;
        let late16 = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let main_x16 = menu_page_x(&h.host, &late16.scene, &main_route);
        assert!(main_x16.abs() < 1.0, "late +{late_ms}+16 ms build must keep Main at x=0, got {main_x16}");
    }

    {
        let (mut h, main_route, win_route, _, _) = open_settled_menu_window();
        let page_r = h.menu_part_rect(PhoneMenuPart::Body).expect("Window body");
        let start = [page_r.x + 24.0, page_r.max_y() - 120.0];
        slow_swipe_menu_right(&mut h, 102, start, 137.0);
        let acts: Vec<_> = h.touch(102, PointerPhase::Cancel, [start[0] + 137.0, start[1]], 16).into_ui_actions().collect();
        assert!(acts.is_empty());
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        h.now += 16 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let back_rect = h.menu_part_rect(PhoneMenuPart::Back).expect("visible Back at +16 ms");
        let back_acts = h.tap(PhoneHarness::center(back_rect));
        assert!(back_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })));
        let before = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let win_x_before = menu_page_x(&h.host, &before.scene, &win_route);
        let main_x_before = menu_page_x(&h.host, &before.scene, &main_route);
        assert!(win_x_before > 40.0 && win_x_before < 140.0, "expected mid-cancel Window x, got {win_x_before}");
        for a in back_acts { h.session.dispatch(a).unwrap(); }
        h.publish();
        let after = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let win_x_after = menu_page_x(&h.host, &after.scene, &win_route);
        let main_x_after = menu_page_x(&h.host, &after.scene, &main_route);
        assert!((win_x_after - win_x_before).abs() < 1.5, "Back during cancelled swipe must not snap Window to 0: {win_x_before} -> {win_x_after}");
        assert!((main_x_after - main_x_before).abs() < 1.5, "Back during cancelled swipe must keep Main continuous: {main_x_before} -> {main_x_after}");
    }

    {
        let (mut h, main_route, win_route, _, main_fit) = open_settled_menu_window();
        let page_r = h.menu_part_rect(PhoneMenuPart::Body).expect("Window body");
        let start = [page_r.x + 24.0, page_r.max_y() - 120.0];
        slow_swipe_menu_right(&mut h, 103, start, 240.0);
        let acts: Vec<_> = h.touch(103, PointerPhase::Up, [start[0] + 240.0, start[1]], 16).into_ui_actions().collect();
        assert!(acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })));
        h.now += 600 * MS;
        let held600 = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let win_x_600 = menu_page_x(&h.host, &held600.scene, &win_route);
        let main_x_600 = menu_page_x(&h.host, &held600.scene, &main_route);
        let h_600 = h.menu_part_rect(PhoneMenuPart::Body).expect("height at +600 ms before Back").height;
        assert!(win_x_600 > 380.0, "held Back after settlement must keep Window offscreen, got {win_x_600}");
        assert!(main_x_600.abs() < 1.0, "held Back after settlement must keep Main at x=0, got {main_x_600}");
        assert!((h_600 - main_fit).abs() < 1.5, "held Back after settlement must sit at Main fit {main_fit}, got {h_600}");
        for a in acts { h.session.dispatch(a).unwrap(); }
        h.publish();
        let after = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let main_x_after = menu_page_x(&h.host, &after.scene, &main_route);
        let h_after = h.menu_part_rect(PhoneMenuPart::Body).expect("height after delayed Back").height;
        assert!(main_x_after.abs() < 1.0, "publishing delayed Back must keep Main at x=0 (not restart at -395), got {main_x_after}");
        assert!((h_after - main_fit).abs() < 1.5, "publishing delayed Back must stay at Main fit {main_fit}, got {h_after}");
    }
}

#[test]
fn steer45_item2_swipe_pickup_takes_x_and_height_from_the_motion_at_the_input() {
    {
        let (mut h, _, window_row) = open_menu_and_window_row();
        let nav = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(window_row)).expect("Window row")));
        for a in nav { h.session.dispatch(a).unwrap(); }
        let t0 = h.now;
        h.publish();
        let win_route = h.snap.layout.phone.menu_navigation.current();
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), t0);

        h.now = t0 + 33 * MS;
        let built33 = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        h.host.record_submitted_scene(1);
        h.host.ack_scene_presented(1);
        let x33 = menu_page_x(&h.host, &built33.scene, &win_route);
        let h33 = h.menu_part_rect(PhoneMenuPart::Body).expect("sheet at 33 ms").height;

        let src = PointerSource::Touch { id: 205 };
        let _ = h.host.dispatch_pointer_for_sample(
            PointerEvent::from_source(src, PointerPhase::Down, [334.0, 525.0], h.viewport, h.now).with_device_ns(h.now),
            1, None, None,
        );
        h.now = t0 + 49 * MS;
        let queued = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        h.host.record_submitted_scene(2);
        let x49 = menu_page_x(&h.host, &queued.scene, &win_route);
        let h49 = h.menu_part_rect(PhoneMenuPart::Body).expect("sheet in the queued +49 ms build").height;
        assert!(x49 < x33 - 1.0 && h49 > h33 + 1.0, "the queued +49 ms build moves on from the presented [{x33}, {h33}], got [{x49}, {h49}]");

        let _ = h.host.dispatch_pointer_for_sample(
            PointerEvent::from_source(src, PointerPhase::Move, [348.0, 525.0], h.viewport, h.now).with_device_ns(h.now),
            1, None, None,
        );
        let after = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let x_after = menu_page_x(&h.host, &after.scene, &win_route);
        let h_after = h.menu_part_rect(PhoneMenuPart::Body).expect("sheet after pickup").height;
        assert!((x_after - (x49 + 14.0)).abs() < 1.5, "#5 x must continue from the slide at the input, {x49} + 14, so the frames in flight never step back, got {x_after}");
        assert!(
            h_after < h49 - 1.0 && h_after > h49 - 25.0,
            "#5 dragging right toward Main must shrink height from the sheet at the input, {h49}: got {h_after}",
        );
    }

    let regrab = |dx: f32| {
        let (mut h, _, win_route, _, _) = open_settled_menu_window();
        let page_r = h.menu_part_rect(PhoneMenuPart::Body).expect("Window body");
        let start = [page_r.x + 24.0, page_r.max_y() - 120.0];
        slow_swipe_menu_right(&mut h, 207, start, 137.0);
        let _ = h.touch(207, PointerPhase::Cancel, [start[0] + 137.0, start[1]], 16);
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);

        h.now += 16 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        h.host.record_submitted_scene(1);
        h.host.ack_scene_presented(1);

        let src2 = PointerSource::Touch { id: 208 };
        h.now += MS;
        let _ = h.host.dispatch_pointer_for_sample(
            PointerEvent::from_source(src2, PointerPhase::Down, [233.0, 550.0], h.viewport, h.now).with_device_ns(h.now),
            1, None, None,
        );
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer_for_sample(
            PointerEvent::from_source(src2, PointerPhase::Move, [233.0 + dx, 550.0], h.viewport, h.now).with_device_ns(h.now),
            1, None, None,
        );
        let after = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        (menu_page_x(&h.host, &after.scene, &win_route), h.menu_part_rect(PhoneMenuPart::Body).expect("sheet after regrab").height)
    };
    let ((x_still, h_still), (x_after, h_after)) = (regrab(0.0), regrab(14.0));
    assert!((x_after - (x_still + 14.0)).abs() < 1.5, "#7 regrab without new presentation must move right from the page at the input, {x_still} + 14, got {x_after}");
    assert!(
        h_after < h_still - 1.0 && h_after > h_still - 25.0,
        "#7 regrab without new presentation must shrink height from the sheet at the input, {h_still}, toward Main, got {h_after}",
    );
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PickupTiming { NoNewerBuild, InFlight, Immediate }

impl PickupTiming {
    const ALL: [Self; 3] = [Self::NoNewerBuild, Self::InFlight, Self::Immediate];

    fn build_at_input(self, h: &mut PhoneHarness) -> Option<f32> {
        if self == Self::NoNewerBuild { return None; }
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        h.host.record_submitted_scene(2);
        if self == Self::Immediate { h.host.ack_scene_presented(2); }
        Some(h.menu_part_rect(PhoneMenuPart::Body).expect("body in the frame built at the input").y)
    }

    fn seq(self) -> u64 { if self == Self::Immediate { 2 } else { 1 } }
}

#[test]
fn steer46_item2_grip_and_vertical_chain_pickups_continue_from_the_frames_on_screen_and_in_flight() {
    fn growth_pickup(grip_only: bool, timing: PickupTiming) -> (Option<f32>, [f32; 2]) {
        let (mut h, _, window_row) = open_menu_and_window_row();
        let nav = h.tap(PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(window_row)).expect("Window row")));
        for a in nav { h.session.dispatch(a).unwrap(); }
        let t0 = h.now;
        h.publish();
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), t0);

        h.now = t0 + 33 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        h.host.record_submitted_scene(1);
        h.host.ack_scene_presented(1);

        let src = PointerSource::Touch { id: if grip_only { 212 } else { 211 } };
        if !grip_only {
            let _ = h.host.dispatch_pointer_for_sample(
                PointerEvent::from_source(src, PointerPhase::Down, [334.0, 525.0], h.viewport, h.now).with_device_ns(h.now),
                1, None, None,
            );
        }
        let presented_grip = h.menu_part_rect(PhoneMenuPart::Grip).expect("grip at 33 ms");
        h.now = t0 + 49 * MS;
        let y_input = timing.build_at_input(&mut h);
        let grip = if timing == PickupTiming::Immediate { h.menu_part_rect(PhoneMenuPart::Grip).expect("grip at 49 ms") } else { presented_grip };
        let moves: [(PointerPhase, [f32; 2], u64); 2] = if grip_only {
            [(PointerPhase::Down, PhoneHarness::center(grip), 49), (PointerPhase::Move, PhoneHarness::center(grip), 65)]
        } else {
            [(PointerPhase::Move, [334.0, 539.0], 49), (PointerPhase::Move, [334.0, 557.0], 65)]
        };
        let ys = moves.map(|(phase, at, ms)| {
            h.now = t0 + ms * MS;
            let _ = h.host.dispatch_pointer_for_sample(
                PointerEvent::from_source(src, phase, at, h.viewport, h.now).with_device_ns(h.now), timing.seq(), None, None,
            );
            let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
            h.menu_part_rect(PhoneMenuPart::Body).expect("body after the pickup").y
        });
        let _ = h.host.dispatch_pointer_for_sample(
            PointerEvent::from_source(src, PointerPhase::Cancel, moves[1].1, h.viewport, h.now).with_device_ns(h.now), timing.seq(), None, None,
        );
        (y_input, ys)
    }

    fn cancelled_swipe_pickup(timing: PickupTiming, grip_mode: bool) -> (Option<f32>, f32) {
        let (mut h, _, _, _, _) = open_settled_menu_window();
        let win_fit = h.menu_part_rect(PhoneMenuPart::Body).expect("Window fit").height;
        let page_r = h.menu_part_rect(PhoneMenuPart::Body).expect("Window body");
        let start = [page_r.x + 24.0, page_r.max_y() - 120.0];
        slow_swipe_menu_right(&mut h, 213, start, 137.0);
        let _ = h.touch(213, PointerPhase::Cancel, [start[0] + 137.0, start[1]], 16);
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        h.now += 16 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        h.host.record_submitted_scene(1);
        h.host.ack_scene_presented(1);
        let presented_grip = h.menu_part_rect(PhoneMenuPart::Grip).expect("grip at +16");

        let src = PointerSource::Touch { id: 214 };
        if !grip_mode {
            let _ = h.host.dispatch_pointer_for_sample(
                PointerEvent::from_source(src, PointerPhase::Down, [205.0, 520.0], h.viewport, h.now).with_device_ns(h.now),
                1, None, None,
            );
        }
        h.now += 16 * MS;
        let y_input = timing.build_at_input(&mut h);
        let grip = if timing == PickupTiming::Immediate { h.menu_part_rect(PhoneMenuPart::Grip).expect("grip at +32") } else { presented_grip };
        let (phase, at) = if grip_mode { (PointerPhase::Down, PhoneHarness::center(grip)) } else { (PointerPhase::Move, [205.0, 534.0]) };
        for phase in [phase, PointerPhase::Cancel] {
            let _ = h.host.dispatch_pointer_for_sample(
                PointerEvent::from_source(src, phase, at, h.viewport, h.now).with_device_ns(h.now), timing.seq(), None, None,
            );
            if phase != PointerPhase::Cancel { let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now); }
        }
        let y_now = h.menu_part_rect(PhoneMenuPart::Body).expect("body after the pickup").y;
        h.now += 1_000 * MS;
        let _ = h.frame();
        let settled_h = h.menu_part_rect(PhoneMenuPart::Body).expect("settled Window").height;
        assert!((settled_h - win_fit).abs() < 1.5, "{timing:?}, grip={grip_mode}: Cancel must settle to Window fit {win_fit}, got {settled_h}");
        (y_input, y_now)
    }

    for grip_only in [false, true] {
        let pull = if grip_only { [0.0, 0.0] } else { [14.0, 32.0] };
        let runs = PickupTiming::ALL.map(|timing| growth_pickup(grip_only, timing));
        let y_input = runs[1].0.expect("the frame in flight at the input");
        for (timing, (built, ys)) in PickupTiming::ALL.into_iter().zip(runs) {
            let y_input = built.unwrap_or(y_input);
            let expected = pull.map(|p| y_input + p);
            assert!(ys.iter().zip(expected).all(|(y, e)| (y - e).abs() < 1.5), "{timing:?}, grip={grip_only}: a pickup during the growth slide continues from the sheet at the input, {y_input}, by the finger: expected {expected:?}, got {ys:?}");
        }
    }
    for grip_mode in [true, false] {
        let pull = if grip_mode { 0.0 } else { 14.0 };
        let runs = PickupTiming::ALL.map(|timing| cancelled_swipe_pickup(timing, grip_mode));
        let y_input = runs[1].0.expect("the frame in flight at the input");
        for (timing, (built, y_now)) in PickupTiming::ALL.into_iter().zip(runs) {
            let y_input = built.unwrap_or(y_input);
            assert!((y_now - (y_input + pull)).abs() < 1.5, "{timing:?}, grip={grip_mode}: a pickup after a cancelled swipe continues from the sheet at the input, {y_input} + {pull}, got {y_now}");
        }
    }
}

#[test]
fn steer47_item1_pickup_during_the_opening_slide_seats_from_the_motion_at_the_input_time() {
    fn first_frame_after_pickup(receipt_ms: u64, unseen_build: bool, body: bool) -> [f32; 4] {
        let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
        h.host.set_reduced_motion(false);
        h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        let t0 = h.now;
        h.now = t0 + receipt_ms * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        h.host.record_submitted_scene(1);
        h.host.ack_scene_presented(1);
        let grip = PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Grip).expect("grip during the opening slide"));
        let body_at = [205.0, grip[1] + 40.0];
        let src = PointerSource::Touch { id: 471 };
        if body {
            let _ = h.host.dispatch_pointer_for_sample(
                PointerEvent::from_source(src, PointerPhase::Down, body_at, h.viewport, h.now).with_device_ns(h.now), 1, None, None,
            );
        }
        h.now = t0 + 600 * MS;
        if unseen_build {
            let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
            h.host.record_submitted_scene(2);
        }
        let (phase, at) = if body { (PointerPhase::Move, [body_at[0], body_at[1] + 14.0]) } else { (PointerPhase::Down, grip) };
        let _ = h.host.dispatch_pointer_for_sample(PointerEvent::from_source(src, phase, at, h.viewport, h.now).with_device_ns(h.now), 1, None, None);
        let built = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let pose = menu_sheet_pose(&h, &built);
        let _ = h.host.dispatch_pointer_for_sample(PointerEvent::from_source(src, PointerPhase::Cancel, at, h.viewport, h.now).with_device_ns(h.now), 1, None, None);
        pose
    }
    for receipt_ms in [33, 64, 100] {
        for body in [false, true] {
            let (control, unseen) = (first_frame_after_pickup(receipt_ms, false, body), first_frame_after_pickup(receipt_ms, true, body));
            let what = if body { "a body pull" } else { "a still grip press" };
            assert!(control.iter().zip(&unseen).all(|(a, b)| (a - b).abs() < 0.5), "{what} against the +{receipt_ms} ms receipt must draw the same first frame whether or not an unseen +600 ms build finished the slide: [grip top, glass y, glass height, strip y] control {control:?}, with the unseen build {unseen:?}");
        }
    }
}

fn menu_sheet_pose(h: &PhoneHarness, built: &crate::BuiltScene) -> [f32; 4] {
    let glass = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
        DrawCmd::GlassPanel { rect, transform, .. } => {
            let [dx, dy] = world_translation(&built.scene.transforms, *transform);
            Some(rect.translate(dx, dy))
        }
        _ => None,
    }).max_by(|a, b| a.width.total_cmp(&b.width)).expect("menu glass");
    let grip_top = h.menu_part_rect(PhoneMenuPart::Grip).expect("menu grip").y;
    let strip_y = h.menu_part_rect(PhoneMenuPart::Strip(0)).expect("menu footer strip").y;
    [grip_top, glass.y, glass.height, strip_y]
}

#[test]
fn steer47_round2_a_back_swipe_during_the_opening_slide_leaves_the_slide_to_finish_on_its_own() {
    fn after_move(open: layer_ui::MenuPageId, receipt_ms: u64, move_ms: u64, dx: f32) -> ([f32; 4], f32) {
        let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
        h.host.set_reduced_motion(false);
        h.apply([UiAction::Phone { action: PhoneAction::MenuOpen { page: open, menu: None } }]);
        let route = h.snap.layout.phone.menu_navigation.current();
        assert!(h.snap.layout.phone.menu_navigation.parent().is_some(), "{open:?} opens a page with a parent to swipe back to");
        let t0 = h.now;
        h.now = t0 + receipt_ms * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        h.host.record_submitted_scene(1);
        h.host.ack_scene_presented(1);
        let start = [205.0, PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Grip).expect("grip during the opening slide"))[1] + 40.0];
        let src = PointerSource::Touch { id: 472 };
        let _ = h.host.dispatch_pointer_for_sample(PointerEvent::from_source(src, PointerPhase::Down, start, h.viewport, h.now).with_device_ns(h.now), 1, None, None);
        h.now = t0 + move_ms * MS;
        let at = [start[0] + dx, start[1]];
        let _ = h.host.dispatch_pointer_for_sample(PointerEvent::from_source(src, PointerPhase::Move, at, h.viewport, h.now).with_device_ns(h.now), 1, None, None);
        let built = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let pose = (menu_sheet_pose(&h, &built), menu_page_x(&h.host, &built.scene, &route));
        let _ = h.host.dispatch_pointer_for_sample(PointerEvent::from_source(src, PointerPhase::Cancel, at, h.viewport, h.now).with_device_ns(h.now), 1, None, None);
        pose
    }
    use layer_ui::MenuPageId::{Drawings, OneFingerDrag};
    let cases = [(Drawings, 33, 33), (Drawings, 33, 49)].into_iter()
        .chain([Drawings, OneFingerDrag].into_iter().flat_map(|open| [33, 64, 100].into_iter().flat_map(move |r| [(open, r, r), (open, r, 600)])));
    for (open, receipt_ms, move_ms) in cases {
        let ((control, _), (swiped, page_x)) = (after_move(open, receipt_ms, move_ms, 0.0), after_move(open, receipt_ms, move_ms, 14.0));
        assert!((page_x - 14.0).abs() < 1.0, "{open:?}: a 14 pt swipe against the +{receipt_ms} ms receipt moves the page 14 pt at +{move_ms} ms, got {page_x}");
        assert!(control.iter().zip(&swiped).all(|(a, b)| (a - b).abs() < 0.5), "{open:?}: a 14 pt back swipe at +{move_ms} ms against the +{receipt_ms} ms receipt keeps the sheet where a still finger leaves it: [grip top, glass y, glass height, strip y] still {control:?}, swiped {swiped:?}");
    }
}

#[test]
fn steer47_round2_a_same_revision_tab_reorder_and_its_undo_relabel_the_drawings_rows_and_their_actions() {
    use layer_ui::{DocumentTabLabel, DrawingSelector, MenuPageId};
    fn tab_commands(h: &mut PhoneHarness, part: PhoneMenuPart) -> Vec<(String, bool)> {
        let pos = PhoneHarness::center(h.menu_part_rect(part).unwrap_or_else(|| panic!("{part:?} rect")));
        [(PointerPhase::Down, 2), (PointerPhase::Up, 20)].into_iter().flat_map(|(phase, dt)| h.touch(1, phase, pos, dt).ops).filter_map(|op| match op {
            AppOutputOp::Action(crate::SessionCommand::SelectDrawingTab(id)) => Some((id, false)),
            AppOutputOp::Action(crate::SessionCommand::CloseDrawingTab(id)) => Some((id, true)),
            _ => None,
        }).collect()
    }
    for switch_theme in [false, true] {
        let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
        h.host.set_reduced_motion(true);
        h.apply([UiAction::Phone { action: PhoneAction::MenuOpen { page: MenuPageId::Drawings, menu: None } }]);
        let loc = h.session.localization().clone();
        let file = h.session.state().document_file.clone();
        let tabs: Vec<_> = [(1, "Orchard"), (2, "Forest")].into_iter()
            .map(|(id, title)| DocumentTabLabel { title: title.into(), ..DocumentTabLabel::new(id, &file, &loc) }).collect();
        let selector = DrawingSelector::new(&tabs, 1, &h.session.command(CommandId::NewDocument), &loc);
        Arc::make_mut(&mut h.snap).phone_menu = Some(Arc::new(h.session.phone_menu().expect("phone menu").view(&selector, h.platform, &loc)));
        h.host.update_snapshot(h.snap.clone(), h.now);
        let revision = h.snap.revision;
        let mut shown = h.snap.phone_menu.clone().expect("published menu");
        for (stage, order) in [("opened", [1, 2]), ("reordered", [2, 1]), ("undone", [1, 2])] {
            if stage != "opened" {
                let view = Arc::make_mut(Arc::make_mut(&mut h.snap).phone_menu.as_mut().expect("menu view"));
                view.pages.iter_mut().find(|p| p.id.page == Some(MenuPageId::Drawings)).expect("Drawings page").sections[0].swap(0, 1);
                let published = h.snap.phone_menu.clone().expect("republished menu");
                assert!(!Arc::ptr_eq(&shown, &published), "{stage}: a content change made while the host holds the shown menu publishes a new view");
                assert_eq!(h.snap.revision, revision, "{stage}: the tab order publishes at the same revision");
                shown = published;
                h.host.update_snapshot(h.snap.clone(), h.now);
                if switch_theme { h.dark = !h.dark; }
            }
            let built = h.frame();
            let runs = text_runs(&built);
            let at = |title: &str| runs.iter().position(|r| r == title).unwrap_or_else(|| panic!("{stage}: {title} shown in {runs:?}"));
            let titles = order.map(|id| tabs[id as usize - 1].title.as_str());
            assert!(at(titles[0]) < at(titles[1]), "{stage} (theme switched: {switch_theme}): rows show {titles:?} in order, text runs {runs:?}");
            for (row, id) in order.into_iter().enumerate() {
                let select = tab_commands(&mut h, PhoneMenuPart::Row([0, row]));
                assert_eq!(select, [(id.to_string(), false)], "{stage} (theme switched: {switch_theme}): tapping the row that shows {} selects drawing {id}", titles[row]);
                let close = tab_commands(&mut h, PhoneMenuPart::Close([0, row]));
                assert_eq!(close, [(id.to_string(), true)], "{stage} (theme switched: {switch_theme}): the close button beside {} closes drawing {id}", titles[row]);
            }
        }
    }
}

#[test]
fn steer41_phone_settings_bar_sheet_fits_content_refits_on_change_and_holds_full_stop() {
    use ctk::{PointerEvent, PointerPhase, PointerSource};
    use layer_core::DefaultBrushPreset;
    const MS: u64 = 1_000_000;

    let a11y_bounds = |host: &mut WorkspaceHost, author: &str| {
        let tree = host.build_accessibility_tree();
        tree.nodes.into_iter().find(|(_, n)| n.author_id() == Some(author)).and_then(|(_, n)| {
            n.bounds().map(|b| ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32))
        })
    };
    let sheet_rect = |h: &PhoneHarness| h.host.sheet_rect(h.now).expect("settings bar sheet edge");
    let settings_bar_max_scroll = |h: &PhoneHarness| -> f32 {
        let sr = sheet_rect(h);
        h.host.latest_layout().scroll_bindings.iter()
            .find(|(_, b)| sr.contains([b.viewport_rect.x + 1.0, b.viewport_rect.y + 1.0]))
            .map_or(0.0, |(_, b)| b.max_scroll_y)
    };
    let open_settings_bar_sheet = |h: &mut PhoneHarness| {
        let more = a11y_bounds(&mut h.host, "settings-bar-more").expect("settings-bar-more");
        let acts = h.tap(PhoneHarness::center(more));
        h.apply(acts);
        h.now += 1_000 * MS;
        let _ = h.frame();
        assert_eq!(h.snap.active_phone_sheet, Some(layer_ui::PhoneSheetKind::SettingsBar));
    };
    let pick_brushes = |h: &mut PhoneHarness| -> (u32, u32) {
        let candidates = [
            DefaultBrushPreset::Monoline,
            DefaultBrushPreset::GPen,
            DefaultBrushPreset::Marker,
            DefaultBrushPreset::Pencil,
            DefaultBrushPreset::Paintbrush,
            DefaultBrushPreset::WetWatercolor,
            DefaultBrushPreset::WatercolorWash,
            DefaultBrushPreset::LoadedOil,
            DefaultBrushPreset::BristlePaintbrush,
            DefaultBrushPreset::DualTexture,
        ];
        let mut counts = Vec::new();
        for preset in candidates {
            h.apply([UiAction::SelectBrush { id: preset as u32 }]);
            let _ = h.frame();
            let count = h.snap.bar_view(CanvasBarSlot::Settings)
                .map_or(0, |b| b.entries.iter().filter(|e| e.item.is_some()).count());
            counts.push((preset as u32, count));
        }
        let short = counts.iter().min_by_key(|(_, c)| *c).unwrap().0;
        let tall = counts.iter().max_by_key(|(_, c)| *c).unwrap().0;
        assert!(
            counts.iter().find(|(id, _)| *id == tall).unwrap().1
                > counts.iter().find(|(id, _)| *id == short).unwrap().1 + 4,
            "need both a short and a rich brush preset: {counts:?}"
        );
        (short, tall)
    };

    for (viewport, dark) in [([411.0, 891.0], false), ([360.0, 640.0], true)] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Painter);
        h.dark = dark;
        h.host.set_reduced_motion(false);
        let _ = h.frame();
        if !h.session.state().workspace.layout.phone_tool_settings_bar(WorkspacePreset::Painter) {
            h.apply([UiAction::Invoke { command: CommandId::ShowToolSettingsBar }]);
            let _ = h.frame();
        }
        let base_policy = h.layout().sheet_policy(layer_ui::PhoneSheetKind::SettingsBar, None, false);
        let default_open = base_policy.stops[1];
        let full_stop = *base_policy.stops.last().unwrap();
        let (short_brush, tall_brush) = pick_brushes(&mut h);

        h.apply([UiAction::SelectBrush { id: short_brush }]);
        let _ = h.frame();
        open_settings_bar_sheet(&mut h);
        let short_h = sheet_rect(&h).height;
        assert!(
            short_h >= default_open - 0.5 && short_h < full_stop - 1.0,
            "{viewport:?} dark={dark}: short brush should fit in [{default_open}, {full_stop}), got {short_h}"
        );
        if viewport[1] > 800.0 {
            assert!(
                (short_h - default_open).abs() <= 1.0,
                "{viewport:?} dark={dark}: short brush opens at default ({default_open}), got {short_h}"
            );
        }
        assert!(
            settings_bar_max_scroll(&h) <= 0.5,
            "{viewport:?} dark={dark}: short brush must not scroll, max_scroll={}",
            settings_bar_max_scroll(&h)
        );
        h.apply([UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } }]);
        h.now += 1_000 * MS;
        let _ = h.frame();

        h.apply([UiAction::Invoke { command: CommandId::Move }]);
        let _ = h.frame();
        open_settings_bar_sheet(&mut h);
        let tiny_h = sheet_rect(&h).height;
        assert!(
            (tiny_h - default_open).abs() <= 1.0,
            "{viewport:?} dark={dark}: compact tool sheet clamps to default ({default_open}), got {tiny_h}"
        );
        assert!(settings_bar_max_scroll(&h) <= 0.5, "{viewport:?} dark={dark}: compact tool sheet must not scroll");
        h.apply([UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } }]);
        h.now += 1_000 * MS;
        let _ = h.frame();

        h.apply([UiAction::SelectBrush { id: tall_brush }]);
        let _ = h.frame();
        let extra_settings: Vec<String> = {
            let shown = h.session.state().key_settings.as_deref().unwrap_or(&[]);
            h.session.state().tool_settings.iter()
                .filter(|s| !shown.contains(&s.id))
                .map(|s| s.id.to_owned())
                .collect()
        };
        let mut pinned_extras = Vec::new();
        for setting in &extra_settings {
            if h.session.dispatch(UiAction::BrushSettings {
                action: layer_ui::BrushSettingsAction::ShowInToolPanel { setting: setting.clone() },
            }).is_ok() {
                pinned_extras.push(setting.clone());
            }
        }
        assert!(pinned_extras.len() >= 4, "{viewport:?}: need toggleable extra brush settings, got {pinned_extras:?}");
        h.publish();
        let _ = h.frame();
        open_settings_bar_sheet(&mut h);
        let tall_h = sheet_rect(&h).height;
        assert!(
            (tall_h - full_stop).abs() <= 1.0,
            "{viewport:?} dark={dark}: rich brush must open at full ({full_stop}), got {tall_h}"
        );
        assert!(
            settings_bar_max_scroll(&h) > 0.5,
            "{viewport:?} dark={dark}: rich brush must scroll at full, max_scroll={}",
            settings_bar_max_scroll(&h)
        );
        h.apply([UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } }]);
        h.now += 1_000 * MS;
        let _ = h.frame();

        let removable: Vec<String> = h.session.state().key_settings.as_deref().unwrap_or(&[])
            .iter().map(|s| (*s).to_owned()).collect();
        let mut toggled_rows = Vec::new();
        for setting in removable {
            if h.session.dispatch(UiAction::BrushSettings {
                action: layer_ui::BrushSettingsAction::ShowInToolPanel { setting: setting.clone() },
            }).is_ok() {
                toggled_rows.push(setting);
            }
        }
        assert!(toggled_rows.len() >= 4, "{viewport:?}: need removable brush settings, got {toggled_rows:?}");
        h.publish();
        let _ = h.frame();
        open_settings_bar_sheet(&mut h);
        let before_h = sheet_rect(&h).height;
        assert!(
            before_h >= default_open - 0.5 && before_h < full_stop - 20.0,
            "{viewport:?} dark={dark}: trimmed brush starts below full ({before_h} vs [{default_open}, {full_stop}])"
        );

        let change_start = h.now;
        for setting in &toggled_rows {
            h.session.dispatch(UiAction::BrushSettings {
                action: layer_ui::BrushSettingsAction::ShowInToolPanel { setting: setting.clone() },
            }).unwrap();
        }
        h.publish();
        let built0 = h.host.build_scene(h.viewport, h.scale, Some(h.dark), change_start);
        let h0 = sheet_rect(&h).height;
        assert!((h0 - before_h).abs() < 1.0, "{viewport:?}: content change starts from {before_h}, got {h0}");
        let mut samples = vec![h0];
        let assert_glass = |built: &crate::BuiltScene, expected: ctk_scene::Rect, label: &str| {
            assert!(
                built.scene.display_list.commands.iter().any(|cmd| match *cmd {
                    DrawCmd::GlassPanel { rect, .. } => {
                        (rect.x - expected.x).abs() <= 1.5
                            && (rect.y - expected.y).abs() <= 1.5
                            && (rect.width - expected.width).abs() <= 1.5
                            && (rect.height - expected.height).abs() <= 1.5
                    }
                    _ => false,
                }),
                "{label}: GlassPanel must match sheet rect {expected:?}"
            );
        };
        assert_glass(&built0, sheet_rect(&h), "settings bar refit t=0");
        for step in 1..=12u64 {
            h.now = change_start + step * 16 * MS;
            let built = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
            let r = sheet_rect(&h);
            assert_glass(&built, r, "settings bar refit mid");
            samples.push(r.height);
        }
        h.now = change_start + 600 * MS;
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let after_h = sheet_rect(&h).height;
        assert!(
            after_h > before_h + 20.0 && after_h <= full_stop + 0.5,
            "{viewport:?} dark={dark}: adding brush rows must grow sheet ({before_h} -> {after_h}, full={full_stop})"
        );
        assert!(
            samples.iter().any(|&s| s > before_h + 2.0 && s < after_h - 2.0),
            "{viewport:?}: refit must animate smoothly between {before_h} and {after_h}: {samples:?}"
        );
        for &s in &samples {
            assert!(s >= before_h - 0.5 && s <= after_h + 0.5, "{viewport:?}: zero overshoot outside [{before_h}, {after_h}]: {s}");
        }
        for pair in samples.windows(2) {
            assert!(pair[1] + 0.5 >= pair[0], "{viewport:?}: grow samples must be monotonic: {samples:?}");
        }

        h.host.set_reduced_motion(true);
        for setting in &toggled_rows {
            h.session.dispatch(UiAction::BrushSettings {
                action: layer_ui::BrushSettingsAction::ShowInToolPanel { setting: setting.clone() },
            }).unwrap();
        }
        h.publish();
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        assert!(
            (sheet_rect(&h).height - before_h).abs() < 1.0,
            "{viewport:?}: reduced motion refits instantly back to {before_h}, got {}",
            sheet_rect(&h).height
        );
        h.host.set_reduced_motion(false);

        let open_r = sheet_rect(&h);
        let grip = [open_r.x + open_r.width * 0.5, open_r.y + 8.0];
        let src = PointerSource::Touch { id: 61 };
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Down, grip, h.viewport, h.now).with_device_ns(h.now));
        for step in 1..=6u64 {
            h.now += 16 * MS;
            let y = grip[1] - step as f32 * 60.0;
            let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Move, [grip[0], y], h.viewport, h.now).with_device_ns(h.now));
            let _ = h.frame();
        }
        h.now += 16 * MS;
        let _ = h.host.dispatch_pointer(PointerEvent::from_source(src, PointerPhase::Up, [grip[0], grip[1] - 360.0], h.viewport, h.now).with_device_ns(h.now));
        h.now += 1_000 * MS;
        let _ = h.frame();
        assert!((sheet_rect(&h).height - full_stop).abs() < 1.5, "{viewport:?}: dragged sheet reached full {full_stop}");

        for setting in &toggled_rows {
            h.session.dispatch(UiAction::BrushSettings {
                action: layer_ui::BrushSettingsAction::ShowInToolPanel { setting: setting.clone() },
            }).unwrap();
        }
        h.publish();
        h.now += 600 * MS;
        let _ = h.frame();
        assert!((sheet_rect(&h).height - full_stop).abs() < 1.5, "{viewport:?}: dragged full stop holds across content growth");
        for setting in &toggled_rows {
            h.session.dispatch(UiAction::BrushSettings {
                action: layer_ui::BrushSettingsAction::ShowInToolPanel { setting: setting.clone() },
            }).unwrap();
        }
        h.publish();
        h.now += 600 * MS;
        let _ = h.frame();
        assert!((sheet_rect(&h).height - full_stop).abs() < 1.5, "{viewport:?}: dragged full stop holds across content shrink");

        let full_r = sheet_rect(&h);
        let full_grip = [full_r.x + full_r.width * 0.5, full_r.y + 8.0];
        let _ = h.tap(full_grip);
        h.now += 1_000 * MS;
        let _ = h.frame();
        assert!(
            (sheet_rect(&h).height - before_h).abs() < 1.5,
            "{viewport:?}: tapping grip at full returns to fit {before_h}, got {}",
            sheet_rect(&h).height
        );
    }

    let mut land = PhoneHarness::new(Platform::Android, [891.0, 411.0], 1.0, WorkspacePreset::Painter);
    land.host.set_reduced_motion(false);
    let _ = land.frame();
    if !land.session.state().workspace.layout.phone_tool_settings_bar(WorkspacePreset::Painter) {
        land.apply([UiAction::Invoke { command: CommandId::ShowToolSettingsBar }]);
        let _ = land.frame();
    }
    let land_base_w = land.layout().sheet_policy(layer_ui::PhoneSheetKind::SettingsBar, None, false).stops[1];
    let (short_brush, tall_brush) = pick_brushes(&mut land);
    for brush in [short_brush, tall_brush] {
        land.apply([UiAction::SelectBrush { id: brush }]);
        let _ = land.frame();
        open_settings_bar_sheet(&mut land);
        let w = sheet_rect(&land).width;
        assert!((w - land_base_w).abs() < 1.0, "landscape SettingsBar width unchanged for brush {brush}: {w} vs {land_base_w}");
        land.apply([UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } }]);
        land.now += 1_000 * MS;
        let _ = land.frame();
    }
}

#[test]
fn steer47_round3_a_back_swipe_from_the_opening_slide_ends_at_the_parent_fit_and_a_cancel_at_the_child_fit() {
    fn present(h: &mut PhoneHarness, seq: &mut u64) {
        let _ = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        *seq += 1;
        h.host.record_submitted_scene(*seq);
        h.host.ack_scene_presented(*seq);
    }
    fn back_swipe(receipt_ms: u64, moves: &[(f32, u64)], release: Option<PointerPhase>) -> (Option<layer_ui::MenuPageId>, [f32; 4], ctk_scene::Rect) {
        let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
        h.host.set_reduced_motion(false);
        h.apply([UiAction::Phone { action: PhoneAction::MenuOpen { page: layer_ui::MenuPageId::Drawings, menu: None } }]);
        let (t0, mut seq) = (h.now, 0);
        h.now = t0 + receipt_ms * MS;
        present(&mut h, &mut seq);
        let y = PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Grip).expect("grip"))[1] + 40.0;
        let src = PointerSource::Touch { id: 473 };
        let pointer = |h: &mut PhoneHarness, seq: u64, phase, x: f32| {
            h.host.dispatch_pointer_for_sample(PointerEvent::from_source(src, phase, [x, y], h.viewport, h.now).with_device_ns(h.now), seq, None, None)
        };
        if !moves.is_empty() { let _ = pointer(&mut h, seq, PointerPhase::Down, 205.0); }
        for &(x, ms) in moves {
            h.now = t0 + ms * MS;
            let _ = pointer(&mut h, seq, PointerPhase::Move, x);
            present(&mut h, &mut seq);
        }
        let end_ms = moves.last().map_or(receipt_ms, |m| m.1) + 16;
        h.now = t0 + end_ms * MS;
        if let (Some(phase), Some(&(x, _))) = (release, moves.last()) {
            let actions: Vec<_> = pointer(&mut h, seq, phase, x).into_ui_actions().collect();
            for action in actions { h.session.dispatch(action).unwrap(); }
            h.publish();
        }
        for ms in [300, 600, 1200] {
            h.now = t0 + (end_ms + ms) * MS;
            present(&mut h, &mut seq);
        }
        let built = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
        let layout = h.host.latest_layout();
        let last_row = layout.hits.iter().filter(|(_, hit)| matches!(layout.parts.phone_menu(**hit), Some(PhoneMenuPart::Row(_))))
            .map(|(rect, _)| *rect).max_by(|a, b| a.y.total_cmp(&b.y)).expect("menu rows");
        (h.snap.layout.phone.menu_navigation.current().page, menu_sheet_pose(&h, &built), last_row)
    }
    let near = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.5);
    let rect = |r: ctk_scene::Rect| [r.x, r.y, r.width, r.height];
    let slow = |start: u64| [(219.0, 16), (255.0, 150), (295.0, 284), (340.0, 418), (375.0, 552), (405.0, 671)].map(|(x, ms)| (x, start + ms));
    let (main, main_pose, main_row) = back_swipe(600, &slow(600), Some(PointerPhase::Up));
    assert_eq!(main, None, "the control swipe from the opened Drawings page goes back to Main");
    let cases = [("a slow swipe that outlasts the opening slide", back_swipe(33, &slow(33), Some(PointerPhase::Up))),
        ("a fast swipe released while the sheet still opens", back_swipe(33, &[(285.0, 49), (365.0, 81), (405.0, 113)], Some(PointerPhase::Up)))];
    for (what, (page, pose, row)) in cases {
        assert_eq!(page, None, "{what} goes back to Main");
        assert!(near(&pose, &main_pose), "{what} ends at Main's fit: [grip top, glass y, glass height, strip y] {pose:?}, after opening first {main_pose:?}");
        assert!(near(&rect(row), &rect(main_row)), "{what} leaves Main's last row where it sits after opening first: {row:?}, control {main_row:?}");
    }
    let (_, drawings_pose, drawings_row) = back_swipe(33, &[], None);
    let (page, pose, row) = back_swipe(33, &slow(33), Some(PointerPhase::Cancel));
    assert_eq!(page, Some(layer_ui::MenuPageId::Drawings), "a cancelled swipe stays on Drawings");
    assert!(near(&pose, &drawings_pose) && near(&rect(row), &rect(drawings_row)), "a cancelled swipe from the opening slide ends at Drawings' fit: {pose:?} {row:?}, untouched {drawings_pose:?} {drawings_row:?}");
}

#[test]
fn a_back_swipe_started_before_an_opened_page_is_presented_goes_back() {
    for (lag, frames_after) in [0u64, 3].into_iter().flat_map(|lag| (1..=4u64).map(move |n| (lag, n))) {
        let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
        h.host.set_reduced_motion(false);
        h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
        let t0 = h.now;
        let mut seq = 0u64;
        let frame = |h: &mut PhoneHarness, ms: &mut u64, seq: &mut u64| {
            h.now = t0 + *ms * MS;
            let built = h.host.build_scene(h.viewport, h.scale, Some(h.dark), h.now);
            *seq += 1;
            h.host.record_submitted_scene(*seq);
            if *seq > lag { h.host.ack_scene_presented(*seq - lag); }
            if !built.actions.is_empty() { h.apply(built.actions); }
            *ms += 16;
        };
        let send = |h: &mut PhoneHarness, ms: u64, phase, pos: [f32; 2]| {
            h.now = t0 + ms * MS;
            let ev = PointerEvent::from_source(PointerSource::Touch { id: 9 }, phase, pos, h.viewport, h.now).with_device_ns(h.now);
            let actions: Vec<_> = h.host.dispatch_pointer(ev).into_ui_actions().collect();
            let backs = actions.iter().filter(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })).count();
            if !actions.is_empty() { h.apply(actions); }
            backs
        };
        let mut ms = 1;
        while ms < 1000 { frame(&mut h, &mut ms, &mut seq); }
        let main = h.snap.layout.phone.menu_navigation.current();
        let at = h.snap.phone_menu.as_deref().unwrap().pages.iter().find(|p| p.id == main).unwrap()
            .sections.iter().enumerate()
            .find_map(|(si, sec)| sec.iter().enumerate().find_map(|(ri, row)| row.target.as_ref().is_some_and(|r| r.page == Some(layer_ui::MenuPageId::Drawings)).then_some([si, ri])))
            .expect("a Drawings row");
        let row = PhoneHarness::center(h.menu_part_rect(PhoneMenuPart::Row(at)).expect("Drawings row"));
        for phase in [PointerPhase::Down, PointerPhase::Up] { send(&mut h, ms, phase, row); frame(&mut h, &mut ms, &mut seq); }
        assert_eq!(h.snap.layout.phone.menu_navigation.current().page, Some(layer_ui::MenuPageId::Drawings), "the row tap opens Drawings");
        for _ in 1..frames_after { frame(&mut h, &mut ms, &mut seq); }
        let y = row[1] + 60.0;
        let mut backs = send(&mut h, ms, PointerPhase::Down, [165.0, y]);
        frame(&mut h, &mut ms, &mut seq);
        for i in 1..=13 { backs += send(&mut h, ms, PointerPhase::Move, [165.0 + 240.0 * i as f32 / 13.0, y]); frame(&mut h, &mut ms, &mut seq); }
        backs += send(&mut h, ms, PointerPhase::Up, [405.0, y]);
        for _ in 0..60 { frame(&mut h, &mut ms, &mut seq); }
        let after_up = frames_after * 16;
        assert_eq!((h.snap.layout.phone.menu_navigation.current(), backs), (main.clone(), 1), "presented lag {lag}: a back swipe {after_up} ms after lifting from the Drawings row sends one Back and returns to Main");
    }
}

#[test]
fn a_back_swipe_offered_on_one_menu_page_never_acts_on_the_page_that_replaced_it() {
    use layer_ui::MenuPageId;
    let open = |page: MenuPageId| {
        let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
        h.host.set_reduced_motion(false);
        h.apply([UiAction::Phone { action: PhoneAction::MenuOpen { page, menu: None } }]);
        h.now += 1_000 * MS;
        let _ = h.frame();
        h
    };
    let fit = open(MenuPageId::OneFingerDrag).menu_part_rect(PhoneMenuPart::Body).expect("One Finger Drag fit").height;
    for case in ["published before the move", "built before the move", "reopened before the move"] {
        let mut h = open(MenuPageId::Drawings);
        let y = h.menu_part_rect(PhoneMenuPart::Body).expect("Drawings sheet").max_y() - 120.0;
        let _ = h.touch(41, PointerPhase::Down, [135.0, y], 0);
        if case == "reopened before the move" { h.session.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } }).unwrap(); }
        h.session.dispatch(UiAction::Phone { action: PhoneAction::MenuOpen { page: MenuPageId::OneFingerDrag, menu: None } }).unwrap();
        h.publish();
        if case != "published before the move" { let _ = h.frame(); }
        let mut sent = Vec::new();
        for (x, phase) in [(155.0, PointerPhase::Move), (270.0, PointerPhase::Move), (383.0, PointerPhase::Move), (383.0, PointerPhase::Up)] {
            sent.extend(h.touch(41, phase, [x, y], 16).into_ui_actions());
            let _ = h.frame();
        }
        let backs = sent.iter().filter(|a| matches!(a, UiAction::Phone { action: PhoneAction::MenuBack { .. } })).count();
        h.apply(sent);
        h.now += 1_000 * MS;
        let _ = h.frame();
        let route = h.snap.layout.phone.menu_navigation.current();
        let height = h.menu_part_rect(PhoneMenuPart::Body).expect("menu sheet").height;
        assert!(
            backs == 0 && route.page == Some(MenuPageId::OneFingerDrag) && (height - fit).abs() <= 0.5,
            "{case}: a swipe offered on Drawings sent {backs} Back actions and left {route:?} at height {height:.2}; One Finger Drag fits {fit:.2}"
        );
    }
}

#[test]
fn steer47_every_sheet_retarget_keeps_each_presented_edge_within_the_spring_energy_step_and_settles_at_its_fit() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::{ApplicationMenu, DrawerPicker, MenuPageId};
    use layer_ui_kit::components::form::FormTarget;

    #[derive(Clone, Copy, PartialEq, Debug)]
    struct Timing { presented_lag: u64, session_lag: u64 }
    const IMMEDIATE: Timing = Timing { presented_lag: 0, session_lag: 0 };
    const DEVICE: Timing = Timing { presented_lag: 3, session_lag: 2 };
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Sheet { Menu, Main, Filters, Brushes }
    #[derive(Clone, Debug)]
    enum Step { Do(PhoneAction), Back, Swipe(PointerPhase, f32), Grip(PointerPhase), Pull(PointerPhase, f32), Press(PointerPhase, f32), Row(MenuPageId, PointerPhase), Search, Keyboard }
    #[derive(Clone, Copy, Debug)]
    enum Phase { Revealing(u64), Resizing, Settled }
    const FRAME_MS: u64 = 16;

    struct Run {
        h: PhoneHarness, sheet: Sheet, t0: u64, seq: u64, swipe_y: f32, grip: [f32; 2], finger: Option<[f32; 2]>, finger_step: f32,
        swipe_from: Option<f32>, page_track: Option<(layer_ui::PhoneMenuRoute, Option<f32>, [f32; 2])>,
        page_lag: Vec<(u64, f32, f32)>, page_back: Vec<(u64, f32, f32)>,
        compositor: ctk::CompositorMotionState, timing: Timing, in_flight: Vec<(u64, Vec<UiAction>)>,
    }
    impl Run {
        fn new(sheet: Sheet, timing: Timing) -> Self {
            let mut h = PhoneHarness::new(Platform::Android, [411.0, 891.0], 1.0, WorkspacePreset::Painter);
            h.session.set_device_class(layer_ui::DeviceClass::Phone);
            h.host.set_reduced_motion(false);
            let t0 = h.now;
            let mut run = Self { h, sheet, t0, seq: 0, swipe_y: 0.0, grip: [0.0; 2], finger: None, finger_step: 0.0, swipe_from: None, page_track: None, page_lag: Vec::new(), page_back: Vec::new(), compositor: ctk::CompositorMotionState::default(), timing, in_flight: Vec::new() };
            for k in 0..timing.presented_lag { let _ = run.present(k * FRAME_MS); }
            run.t0 += timing.presented_lag * FRAME_MS * MS;
            run
        }
        fn dispatch(&mut self, actions: impl IntoIterator<Item = UiAction>) {
            self.in_flight.push((self.seq + self.timing.session_lag, actions.into_iter().collect()));
            if self.timing.session_lag == 0 { self.deliver(); }
        }
        fn dispatch_now(&mut self, actions: impl IntoIterator<Item = UiAction>) {
            for action in actions { self.h.session.dispatch(action).unwrap(); }
            self.h.publish();
        }
        fn deliver(&mut self) {
            let seq = self.seq;
            let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.in_flight).into_iter().partition(|(at, _)| *at <= seq);
            self.in_flight = later;
            if !due.is_empty() { self.dispatch_now(due.into_iter().flat_map(|(_, actions)| actions)); }
        }
        fn seen(&self, part: impl Fn(&crate::host::LayoutTree, ctk::LocalHit) -> bool) -> Option<ctk_scene::Rect> {
            let find = |layout: &crate::host::LayoutTree| layout.hits.iter().find_map(|(rect, hit)| part(layout, *hit).then_some(*rect));
            self.h.host.presented_layout().as_deref().and_then(find).or_else(|| find(self.h.host.latest_layout()))
        }
        fn open(&mut self) {
            let action = match self.sheet {
                Sheet::Menu => PhoneAction::MenuOpen { page: MenuPageId::Drawings, menu: None },
                Sheet::Main => PhoneAction::Menu,
                Sheet::Filters => PhoneAction::Picker { picker: DrawerPicker::Filters },
                Sheet::Brushes => PhoneAction::Picker { picker: DrawerPicker::Brush { family: layer_ui::BrushSetFamily::Drawing } },
            };
            self.dispatch_now([UiAction::Phone { action }]);
        }
        fn present(&mut self, at_ms: u64) -> [f32; 4] {
            self.h.now = self.t0 + at_ms * MS;
            self.deliver();
            let mut built = self.h.host.build_scene(self.h.viewport, self.h.scale, Some(self.h.dark), self.h.now);
            self.compositor.sync_from(&built.motion);
            let _ = self.compositor.apply_and_step(self.h.now, &mut built.scene);
            self.seq += 1;
            self.h.host.record_submitted_scene(self.seq);
            if self.seq > self.timing.presented_lag { self.h.host.ack_scene_presented(self.seq - self.timing.presented_lag); }
            let screen = self.h.viewport[1];
            let glass = glass_panels(&built).into_iter().map(|(r, _)| r).filter(|r| r.max_y() > 0.5 * screen).max_by(|a, b| a.width.total_cmp(&b.width))
                .unwrap_or(ctk_scene::Rect::new(0.0, screen, self.h.viewport[0], 0.0));
            if let (Some(x0), Some(finger)) = (self.swipe_from, self.finger) {
                let route = self.h.snap.layout.phone.menu_navigation.current();
                let (page_x, dx) = (menu_page_x(&self.h.host, &built.scene, &route), finger[0] - x0);
                let (grabbed, last) = match self.page_track.take() {
                    Some((seen, grabbed, last)) if seen == route => (grabbed, Some(last)),
                    _ => (None, None),
                };
                if let Some([last_page, last_finger]) = last && page_x - last_page > (finger[0] - last_finger).max(0.0) + 1.0 {
                    self.page_back.push((at_ms, finger[0] - last_finger, page_x - last_page));
                }
                let grabbed = if dx >= 14.0 {
                    let grabbed = grabbed.unwrap_or(page_x - dx);
                    let followed = (grabbed + dx).min(glass.width) - grabbed;
                    if (page_x - grabbed - followed).abs() > 1.0 { self.page_lag.push((at_ms, followed, page_x - grabbed)); }
                    Some(grabbed)
                } else {
                    grabbed
                };
                self.page_track = Some((route, grabbed, [page_x, finger[0]]));
            }
            if !built.actions.is_empty() { self.dispatch(built.actions); }
            let strip = match self.sheet {
                Sheet::Menu | Sheet::Main => self.h.menu_part_rect(PhoneMenuPart::Strip(0)).map_or(screen, |r| r.y),
                Sheet::Filters | Sheet::Brushes => glass.max_y(),
            };
            [glass.y, glass.height, glass.max_y(), strip]
        }
        fn pointer(&mut self, phase: PointerPhase, pos: [f32; 2]) {
            if let Some(last) = self.finger { self.finger_step += (pos[0] - last[0]).hypot(pos[1] - last[1]); }
            self.finger = matches!(phase, PointerPhase::Down | PointerPhase::Move).then_some(pos);
            let ev = PointerEvent::from_source(PointerSource::Touch { id: 4747 }, phase, pos, self.h.viewport, self.h.now).with_device_ns(self.h.now);
            let actions: Vec<_> = self.h.host.dispatch_pointer_for_sample(ev, self.seq.saturating_sub(self.timing.presented_lag), None, None).into_ui_actions().collect();
            if !actions.is_empty() { self.dispatch(actions); }
        }
        fn grip_rect(&self) -> ctk_scene::Rect {
            match self.sheet {
                Sheet::Menu | Sheet::Main => self.seen(|l, hit| l.parts.phone_menu(hit) == Some(PhoneMenuPart::Grip)),
                Sheet::Filters | Sheet::Brushes => self.seen(|l, hit| matches!(l.parts.workspace(hit), Some(crate::workspace::WorkspacePart::PhoneSheetGrip { .. }))),
            }.expect("sheet grip")
        }
        fn step(&mut self, step: &Step) {
            match *step {
                Step::Do(ref action) => self.dispatch([UiAction::Phone { action: action.clone() }]),
                Step::Back => {
                    let route = self.h.snap.layout.phone.menu_navigation.current();
                    self.dispatch([UiAction::Phone { action: PhoneAction::MenuBack { route, menu: None } }]);
                }
                Step::Swipe(phase, x) => {
                    if phase == PointerPhase::Down {
                        self.swipe_y = PhoneHarness::center(self.grip_rect())[1] + 40.0;
                        (self.swipe_from, self.page_track) = (Some(x), None);
                    }
                    self.pointer(phase, [x, self.swipe_y]);
                    if matches!(phase, PointerPhase::Up | PointerPhase::Cancel) { (self.swipe_from, self.page_track) = (None, None); }
                }
                Step::Grip(phase) => {
                    if phase == PointerPhase::Down { self.grip = PhoneHarness::center(self.grip_rect()); }
                    self.pointer(phase, self.grip);
                }
                Step::Pull(phase, dy) => {
                    if phase == PointerPhase::Down { self.grip = PhoneHarness::center(self.grip_rect()); }
                    self.grip[1] += dy;
                    self.pointer(phase, self.grip);
                }
                Step::Press(phase, dy) => {
                    if phase == PointerPhase::Down { self.grip = [205.0, PhoneHarness::center(self.grip_rect())[1] + 120.0]; }
                    self.pointer(phase, [self.grip[0], self.grip[1] + dy]);
                }
                Step::Row(page, phase) => {
                    if phase == PointerPhase::Down {
                        let route = self.h.snap.layout.phone.menu_navigation.current();
                        let at = self.h.snap.phone_menu.as_deref().unwrap().pages.iter().find(|p| p.id == route).unwrap()
                            .sections.iter().enumerate()
                            .find_map(|(si, sec)| sec.iter().enumerate().find_map(|(ri, row)| row.target.as_ref().is_some_and(|r| r.page == Some(page)).then_some([si, ri])))
                            .unwrap_or_else(|| panic!("a {page:?} row"));
                        self.grip = PhoneHarness::center(self.seen(|l, hit| l.parts.phone_menu(hit) == Some(PhoneMenuPart::Row(at))).expect("row hit"));
                    }
                    self.pointer(phase, self.grip);
                }
                Step::Search => {
                    let toggle = self.seen(|l, hit| l.parts.form_part(hit).is_some_and(|p| p.item == DialogItem::Brush(BrushItem::SearchToggle) && p.target == FormTarget::Activate))
                        .expect("drawer search button");
                    self.pointer(PointerPhase::Down, PhoneHarness::center(toggle));
                    self.pointer(PointerPhase::Up, PhoneHarness::center(toggle));
                }
                Step::Keyboard => {
                    let mut chrome = ctk::WindowChromeState::from_flags(false, true, Default::default(), Default::default());
                    chrome.insets = ctk::WindowInsets { keyboard: ctk::EdgeInsets { top: 0.0, right: 0.0, bottom: 300.0, left: 0.0 }, ..Default::default() };
                    self.h.host.set_window_chrome(chrome);
                }
            }
        }
        fn play(&mut self, steps: &[(u64, Step)], from_ms: u64, until_ms: u64) -> Vec<([f32; 4], f32, bool)> {
            (0..).map(|k| from_ms + k * FRAME_MS).take_while(|&ms| ms <= until_ms).map(|ms| {
                self.h.now = self.t0 + ms * MS;
                self.finger_step = 0.0;
                for (_, step) in steps.iter().filter(|(at, _)| from_ms + at == ms) { self.step(step); }
                (self.present(ms), self.finger_step, self.finger.is_some())
            }).collect()
        }
    }

    let open_child = PhoneAction::MenuOpen { page: MenuPageId::Application(ApplicationMenu::File), menu: None };
    let swipe = |xs: &[f32], end: PointerPhase| -> Vec<(u64, Step)> {
        let mut steps = vec![(0, Step::Swipe(PointerPhase::Down, 165.0))];
        steps.extend(xs.iter().enumerate().map(|(i, &x)| ((i as u64 + 1) * FRAME_MS, Step::Swipe(PointerPhase::Move, x))));
        steps.push(((xs.len() as u64 + 1) * FRAME_MS, Step::Swipe(end, *xs.last().unwrap())));
        steps
    };
    let commit: Vec<f32> = (1..=13).map(|i| 165.0 + 240.0 * i as f32 / 13.0).collect();
    let cancel: Vec<f32> = [185.0, 205.0, 215.0, 200.0, 180.0, 170.0].into();
    let row_tap = |at: u64| vec![(at, Step::Row(MenuPageId::Drawings, PointerPhase::Down)), (at + FRAME_MS, Step::Row(MenuPageId::Drawings, PointerPhase::Up))];
    let open_drawings = Step::Do(PhoneAction::MenuOpen { page: MenuPageId::Drawings, menu: None });
    let then = |mut first: Vec<(u64, Step)>, at: u64, second: Vec<(u64, Step)>| { first.extend(second.into_iter().map(|(t, s)| (t + at, s))); first };
    let hold = |down: Step, up: Step| vec![(0, down), (16 * FRAME_MS, up)];
    let pull = |dy: f32| -> Vec<(u64, Step)> {
        let mut steps = vec![(0, Step::Pull(PointerPhase::Down, 0.0))];
        steps.extend((1..=10).map(|i| (i * FRAME_MS, Step::Pull(PointerPhase::Move, dy))));
        steps.push((11 * FRAME_MS, Step::Pull(PointerPhase::Up, 0.0)));
        steps
    };
    type Row = (&'static str, Sheet, Vec<(u64, Step)>, Vec<(u64, Vec<Step>)>);
    let rows: Vec<Row> = vec![
        ("tap the Drawings row", Sheet::Main, row_tap(0), vec![(0, vec![open_drawings.clone()])]),
        ("tap forward", Sheet::Menu, vec![(0, Step::Do(open_child.clone()))], vec![(0, vec![Step::Do(open_child.clone())])]),
        ("tap Back", Sheet::Menu, vec![(0, Step::Back)], vec![(0, vec![Step::Back])]),
        ("swipe Back, committed", Sheet::Menu, swipe(&commit, PointerPhase::Up), vec![(0, vec![Step::Back])]),
        ("swipe Back, cancelled", Sheet::Menu, swipe(&cancel, PointerPhase::Up), vec![(0, vec![])]),
        ("swipe Back, pointer cancelled", Sheet::Menu, swipe(&commit, PointerPhase::Cancel), vec![(0, vec![])]),
        ("swipe Back 14 pt, hold and release", Sheet::Menu, swipe(&[179.0; 12], PointerPhase::Up), vec![(0, vec![])]),
        ("tap the Drawings row after a committed swipe Back", Sheet::Menu, then(swipe(&commit, PointerPhase::Up), 71 * FRAME_MS, row_tap(0)),
            vec![(0, vec![Step::Back]), (71 * FRAME_MS, vec![])]),
        ("grip pulled down and released to close", Sheet::Filters, pull(24.0), vec![(0, pull(24.0).into_iter().map(|(_, s)| s).collect())]),
        ("grip pickup and tap", Sheet::Menu, vec![(0, Step::Grip(PointerPhase::Down)), (2 * FRAME_MS, Step::Grip(PointerPhase::Up))],
            vec![(0, vec![Step::Grip(PointerPhase::Down), Step::Grip(PointerPhase::Up)])]),
        ("search and keyboard", Sheet::Filters, vec![(0, Step::Search), (FRAME_MS, Step::Keyboard)], vec![(0, vec![Step::Search, Step::Keyboard])]),
        ("press the brush list still for 256 ms", Sheet::Brushes, hold(Step::Press(PointerPhase::Down, 0.0), Step::Press(PointerPhase::Up, 0.0)), vec![(0, vec![])]),
        ("press the grip still for 256 ms", Sheet::Brushes, hold(Step::Grip(PointerPhase::Down), Step::Grip(PointerPhase::Up)),
            vec![(0, vec![Step::Grip(PointerPhase::Down), Step::Grip(PointerPhase::Up)])]),
    ];

    let seat_rows = [
        (1, "swipe Back 32 ms after lifting from the Drawings row"),
        (2, "swipe Back 48 ms after lifting from the Drawings row"),
        (3, "swipe Back 64 ms after lifting from the Drawings row"),
        (4, "swipe Back 80 ms after lifting from the Drawings row"),
        (5, "swipe Back 96 ms after lifting from the Drawings row"),
        (6, "swipe Back 112 ms after lifting from the Drawings row"),
        (8, "swipe Back 144 ms after lifting from the Drawings row"),
        (12, "swipe Back 208 ms after lifting from the Drawings row"),
    ];
    let rows: Vec<Row> = rows.into_iter().chain(seat_rows.map(|(frames, name)| {
        let at = (frames + 2) * FRAME_MS;
        (name, Sheet::Main, then(row_tap(0), at, swipe(&commit, PointerPhase::Up)), vec![(0, vec![open_drawings.clone()]), (at, vec![])])
    })).collect();

    let omega = { let s = layer_ui_kit::CAPY_METRICS.phone_motion.edge_sheet_spring; (s.stiffness / s.mass).sqrt() };
    let frame_s = FRAME_MS as f32 * 1e-3;
    let mut failures = Vec::new();
    for (name, sheet, steps, dests) in &rows {
        let fits: Vec<(u64, [f32; 4])> = dests.iter().map(|(from, dest_steps)| {
            let mut dest = Run::new(*sheet, IMMEDIATE);
            dest.open();
            let _ = dest.play(&[], 1, 1001);
            let dest_steps: Vec<(u64, Step)> = dest_steps.iter().enumerate().map(|(i, s)| (i as u64 * FRAME_MS, s.clone())).collect();
            (*from, dest.play(&dest_steps, 1017, 3017).last().unwrap().0)
        }).collect();
        let fit = fits.last().unwrap().1;
        let idle = { let mut run = Run::new(*sheet, IMMEDIATE); run.open(); run.play(&[], 1, 3017).last().unwrap().0 };
        let phases = match sheet {
            Sheet::Main => vec![Phase::Settled],
            Sheet::Brushes => vec![Phase::Revealing(33), Phase::Revealing(65), Phase::Revealing(97), Phase::Settled],
            _ => vec![Phase::Revealing(33), Phase::Revealing(65), Phase::Revealing(97), Phase::Resizing, Phase::Settled],
        };
        let last_input = steps.iter().map(|(at, _)| *at).max().unwrap_or(0);
        for (phase, timing) in phases.into_iter().flat_map(|phase| [IMMEDIATE, DEVICE].map(|timing| (phase, timing))) {
            let mut run = Run::new(*sheet, timing);
            let fire = match (phase, sheet) {
                (Phase::Revealing(ms), _) => {
                    run.open();
                    let shown = ms + timing.presented_lag * FRAME_MS;
                    if shown > 3 * FRAME_MS { let _ = run.play(&[], 1, shown - 3 * FRAME_MS); }
                    shown
                }
                (Phase::Resizing, Sheet::Menu) => {
                    run.dispatch_now([UiAction::Phone { action: PhoneAction::Menu }]);
                    let rest = run.play(&[], 1, 1001).last().unwrap().0;
                    let _ = run.play(&row_tap(0), 1017, 1033);
                    let moving = (1049..).step_by(FRAME_MS as usize).find(|&ms| run.play(&[], ms, ms)[0].0 != rest).unwrap();
                    moving + 2 * FRAME_MS
                }
                (Phase::Resizing, Sheet::Filters | Sheet::Brushes | Sheet::Main) => {
                    run.open();
                    let _ = run.play(&[], 1, 1001);
                    let _ = run.play(&[(0, Step::Grip(PointerPhase::Down)), (FRAME_MS, Step::Grip(PointerPhase::Up))], 1017, 1033);
                    1097
                }
                (Phase::Settled, _) => {
                    run.open();
                    let _ = run.play(&[], 1001 - (timing.presented_lag + 2) * FRAME_MS, 1001 - 3 * FRAME_MS);
                    1001
                }
            };
            let lead_in = run.play(&[], fire - 2 * FRAME_MS, fire - FRAME_MS);
            let poses = run.play(steps, fire, fire + last_input + 2000);
            let settled = poses.last().unwrap().0;
            let target = |k: usize| fits.iter().rev().find(|(from, _)| (k as u64 * FRAME_MS) >= 2 * FRAME_MS + from).map_or(fits[0].1, |(_, fit)| *fit);
            let released = 2 + (last_input / FRAME_MS) as usize;
            let name = format!("{name} at {phase:?} with {timing:?}");
            if !run.page_lag.is_empty() {
                failures.push(format!("{name}: the page does not follow the finger once the swipe takes it, [ms, finger travel up to the page width, page moved] {:?}", run.page_lag));
            }
            if !run.page_back.is_empty() {
                failures.push(format!("{name}: the page steps back past the finger, [ms, finger step, page step] {:?}", run.page_back));
            }
            let screen = run.h.viewport[1];
            let shown = |p: &[f32; 4], e: usize| match e {
                0 => Some(p[0].min(screen)),
                1 => (p[2] <= screen + 0.5).then_some(p[1]),
                2 => Some(p[2].min(screen)),
                _ => (p[3] < screen).then_some(p[3]),
            };
            let frames: Vec<([f32; 4], f32, bool)> = lead_in.iter().chain(&poses).copied().collect();
            for (e, edge) in ["top", "height", "bottom", "footer"].iter().enumerate() {
                let jump = (1..frames.len() - 1).find_map(|k| {
                    let v = (frames[k].0[e] - frames[k - 1].0[e]) / frame_s;
                    let energy = |to: [f32; 4]| { let x = frames[k].0[e] - to[e]; omega * (x * x + (v / omega).powi(2)).sqrt() * frame_s };
                    let heading = if k < lead_in.len() { energy(target(k)).max(energy(idle)) } else { energy(target(k)) };
                    let energy_step = heading + frames[k + 1].1 + 1.0;
                    let step = shown(&frames[k + 1].0, e).zip(shown(&frames[k].0, e)).map(|(b, a)| b - a)?;
                    (step.abs() > energy_step).then_some((k, step, energy_step))
                });
                let track: Vec<Option<f32>> = frames.iter().map(|p| shown(&p.0, e)).collect();
                if let Some((k, step, energy_step)) = jump {
                    failures.push(format!("{name}: the presented {edge} moves {step:.2} in the frame at +{} ms, above the spring energy step {energy_step:.2}: {track:?}", fire + (k as u64 - 1) * FRAME_MS));
                }
                let side = |k: usize| shown(&frames[k].0, e).map(|y| shown(&fit, e).map_or(0.0, |f| f - y));
                let toward = |k: usize| shown(&frames[k + 1].0, e).zip(shown(&frames[k].0, e)).zip(side(k)).map_or(0.0, |((b, a), d)| (b - a) * d.signum());
                let reversal = (released.max(1)..frames.len() - 2)
                    .take_while(|&k| side(k).zip(side(released)).is_some_and(|(d, d0)| d.abs() > 0.5 && d * d0 > 0.0))
                    .find(|&k| toward(k - 1) > 0.0 && toward(k) < -0.5);
                if let Some(k) = reversal {
                    failures.push(format!("{name}: after the last input the {edge} turns away from its fit {} at +{} ms before reaching it: {track:?}", fit[e], fire + (k as u64 - 1) * FRAME_MS));
                }
                let turned = (1..frames.len() - 1).find_map(|k| {
                    let [a, b, c] = [k - 1, k, k + 1].map(|i| shown(&frames[i].0, e));
                    let (d0, d1) = (b? - a?, c? - b?);
                    (frames[k + 1].2 && frames[k + 1].1 == 0.0 && d0.abs() > 0.5 && d1 * d0.signum() < -1.0).then_some((k, d1))
                });
                if let Some((k, step)) = turned {
                    failures.push(format!("{name}: a still finger turns the {edge} back {step:.2} in the frame at +{} ms: {track:?}", fire + (k as u64 - 1) * FRAME_MS));
                }
                if (settled[e] - fit[e]).abs() > 0.5 {
                    failures.push(format!("{name}: the {edge} settles at {} instead of the destination fit {}", settled[e], fit[e]));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{} continuity failures:\n{}", failures.len(), failures.join("\n"));
}
