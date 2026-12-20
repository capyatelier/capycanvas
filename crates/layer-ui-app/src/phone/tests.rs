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
use layer_ui_kit::components::brush_slider::PHONE_SLIDER_PEEK_HOLD_NS;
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
        assert!(h.tap(tool_pt).iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::ActivateTile { id } } if *id == tool_tile.id)));

        let capy_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(capy_tile.id)).unwrap());
        assert!(h.tap(capy_pt).iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::ActivateTile { id } } if *id == capy_tile.id)));

        let menu_pt = PhoneHarness::center(h.part_rect(PhonePart::Tile(menu_tile.id)).unwrap());
        assert!(h.tap(menu_pt).iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::ActivateTile { id } } if *id == menu_tile.id)));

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
        assert!(switch_up.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { target } } if target == "paint")), "{switch_up:?}");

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
    assert!(fling.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet })), "{fling:?}");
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
    assert!(h.tap(PhoneHarness::center(h.part_rect(PhonePart::Tile(menu_tile)).unwrap())).iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::ActivateTile { id } } if *id == menu_tile)));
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
    h.apply([UiAction::PressureCalibration { action: layer_ui::PressureCalibrationAction::Cancel }]);

    h.apply([UiAction::Invoke { command: CommandId::FrequencySeparation }]);
    assert!(!h.touch(42, PointerPhase::Down, canvas_pt, 2).consumed);
    let _ = h.touch(42, PointerPhase::Up, canvas_pt, 10);
    h.apply([UiAction::FrequencySeparation { action: layer_ui::FrequencySeparationAction::Cancel }]);

    h.apply([UiAction::Effect { action: layer_ui::EffectAction::TryFilter { effect: "gaussian_blur".into() } }]);
    assert!(h.snap.bar_view(CanvasBarSlot::Settings).is_some_and(|b| b.key.as_deref().is_some_and(|k| k.starts_with("filter/"))));
    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    let footer_hit = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.phone_menu(*hit), Some(PhoneMenuPart::FooterAction(_))).then_some(*r)
    }).expect("filter try action rendered in covering menu sheet footer");
    let footer_acts = h.tap(PhoneHarness::center(footer_hit));
    assert!(footer_acts.iter().any(|a| matches!(a, UiAction::CanvasBarEdit { .. })), "filter try footer dispatches CanvasBarEdit: {footer_acts:?}");
    h.apply([UiAction::Phone { action: PhoneAction::Menu }]);
    h.apply(footer_acts);

    h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None } }]);
    assert!(h.snap.tool_picker.as_deref().is_some_and(|tp| tp.phone_preview.is_some()));
    let picker_frame = h.frame();
    assert!(!picker_frame.scene.display_list.commands.is_empty());
    h.apply([UiAction::Customize { action: CustomizationAction::CancelTools }]);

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
        assert!((h.snap.brush.brush.diameter - initial_diameter).abs() < 0.01, "track tap peek must not change diameter");
        let due = h.host.next_timer_ns().expect("tap peek hold timer scheduled");
        assert!(due >= h.now && due <= h.now + PHONE_SLIDER_PEEK_HOLD_NS + 100 * MS);
        h.now = due + MS;
        let _ = h.host.tick_timers(h.now);
        let _ = h.frame();
        assert!(h.host.next_timer_ns().is_none(), "tap peek clears cleanly after hold deadline");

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
    let slider_pt = [10.0, PhoneHarness::center(ios.part_rect(PhonePart::Slider(0)).unwrap())[1]];
    assert!(blocked.iter().any(|r| r.contains(slider_pt)), "visible slider is blocked from edge Back");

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
        let sliders_band = ctk_scene::Rect::new(0.0, 0.0, 120.0, ls.viewport[1]);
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
    let sliders_band = ctk_scene::Rect::new(0.0, 0.0, 120.0, ls.viewport[1]);
    ls.apply([UiAction::Phone { action: PhoneAction::DismissSheet }]);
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
    assert!(title_close.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet })), "title drag closes landscape sheet: {title_close:?}");

    h.apply(title_close);
    h.apply([UiAction::Phone { action: PhoneAction::ActivateTile { id: brushes_tile } }]);
    h.now += 1_000 * MS;
    let _ = h.frame();
    let fling_pt = PhoneHarness::center(h.workspace_part_rect(|p| matches!(p, crate::workspace::WorkspacePart::PhoneSheetGrip { .. })).unwrap());
    let _ = h.touch(63, PointerPhase::Down, fling_pt, 2);
    let _ = h.touch(63, PointerPhase::Move, [fling_pt[0] + 60.0, fling_pt[1]], 10);
    let fling: Vec<_> = h.touch(63, PointerPhase::Up, [fling_pt[0] + 240.0, fling_pt[1]], 10).into_ui_actions().collect();
    assert!(fling.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::DismissSheet })), "right-edge fling closes landscape sheet: {fling:?}");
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
    let _ = h.touch(71, PointerPhase::Down, rest_thumb, 2);
    let mv: Vec<_> = h.touch(71, PointerPhase::Move, [rest_thumb[0], rest_thumb[1] - 50.0], 16).into_ui_actions().collect();
    let up: Vec<_> = h.touch(71, PointerPhase::Up, [rest_thumb[0], rest_thumb[1] - 50.0], 16).into_ui_actions().collect();
    h.apply(mv.into_iter().chain(up));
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
    assert!(acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { target } } if target == "paint")));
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
    assert!(drag_acts.iter().any(|a| matches!(a, UiAction::ToolbarEdit { .. })), "dragging after rail press updates brush setting immediately");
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
    assert!((h.snap.brush.brush.diameter - diam_before_tap).abs() < 0.01, "stationary rail tap does not change diameter");
    assert!(h.host.next_timer_ns().is_some(), "stationary rail tap arms timed peek");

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
    it.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None } }]);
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
    assert!(
        tap_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::ActivateTile { id } } if *id == ofd_id)),
        "OneFingerDrag tap routes through PhoneAction::ActivateTile: {tap_acts:?}"
    );
    ofd.apply(tap_acts);
    assert_eq!(ofd.snap.layout.phone.menu_navigation.current().page, Some(layer_ui::MenuPageId::OneFingerDrag));

    ofd.apply([UiAction::Phone { action: PhoneAction::DismissSheet }]);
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
    assert!(key_acts.iter().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::ActivateTile { id } } if *id == ofd_id)));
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
        up.ui_actions().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { target } } if target == "paint")),
        "60px drag released above workspace_pager_fling (300 px/s) commits next workspace: {:?}",
        up.ui_actions().collect::<Vec<_>>()
    );
}

#[test]
fn steer8_search_monotonic_open_fixed_scrim_ime_preedit_and_window_notice() {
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
    let settings_effect = glass_panels(&fade_built).into_iter()
        .find(|(r, _)| (r.y - bar_rect.y).abs() <= 4.0 && (r.width - bar_rect.width).abs() <= 4.0)
        .map(|(_, eff)| eff)
        .expect("SettingsBar glass effect");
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
        UiAction::ToolbarEdit { action, .. } if matches!(**action, UiAction::ToolSettingContact { phase: layer_ui::ContactPhase::Cancel, value: Some(_), .. })
    ));
    let saw_up = cancel_actions.iter().any(|a| matches!(
        a,
        UiAction::ToolbarEdit { action, .. } if matches!(**action, UiAction::ToolSettingContact { phase: layer_ui::ContactPhase::Up, .. })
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
        append.ui_actions().any(|a| matches!(a, UiAction::Phone { action: PhoneAction::MoveTool { tile, before: None } } if *tile == t0)),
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
        move2.ui_actions().any(|a| matches!(a, UiAction::ToolbarEdit { .. })),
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
    h.session.dispatch(UiAction::Phone { action: PhoneAction::InsertTools { before: Some(color_id) } }).unwrap();
    h.publish();
    let built = h.frame();
    if !built.scene.full_redraw {
        assert_covers_rect(&built.scene.dirty_rects, full, "landscape Insert Tools first-frame damage");
    }
    let panels = glass_panels(&built);
    assert!(
        panels.iter().any(|(r, _)| r.x <= 1.0 && r.y <= 1.0 && r.max_x() >= vp[0] - 1.0 && r.max_y() >= vp[1] - 1.0),
        "landscape Insert Tools glass panel covers full width 0..{}: {panels:?}",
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
    let choices = vec![
        WorkspaceChoice { id: id_sketch.into(), name: "Sketch".into() },
        WorkspaceChoice { id: id_paint.into(), name: "Paint".into() },
        WorkspaceChoice { id: id_photo.into(), name: "Photo".into() },
    ];
    let mut grids = BTreeMap::new();
    grids.insert(id_sketch.into(), WorkspacePreset::Painter.phone_grid_from(1000));
    grids.insert(id_paint.into(), WorkspacePreset::Illustrator.phone_grid_from(2000));
    grids.insert(id_photo.into(), WorkspacePreset::Photographer.phone_grid_from(3000));
    let baselines: BTreeMap<&str, layer_ui::DockLayout> = [
        (id_sketch, WorkspacePreset::Painter.layout(Platform::Ios)),
        (id_paint, WorkspacePreset::Illustrator.layout(Platform::Ios)),
        (id_photo, WorkspacePreset::Photographer.layout(Platform::Ios)),
    ].into_iter().collect();
    let activate_ws = |h: &mut PhoneHarness, id: &str| {
        let mut ws = h.session.state().workspace.clone();
        ws.layout = baselines[id].clone();
        ws.layout.phone_grid = None;
        h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
        let name = choices.iter().find(|c| c.id == id).unwrap().name.clone();
        h.session.configure_workspace_manager(ManagedWorkspace {
            id: id.into(),
            name,
            baseline: baselines[id].clone(),
            choices: choices.clone(),
            switcher: choices.clone(),
            switcher_phone_grids: grids.clone(),
        }).unwrap();
        h.publish();
    };
    activate_ws(&mut h, id_sketch);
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
            if let UiAction::Phone { action: PhoneAction::BeginWorkspaceSwitch { ref target } } = action {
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
        activate_ws(h, target);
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
        activate_ws(&mut h, id_sketch);
        h.now += 2_500 * MS;
        let _ = h.host.tick_timers(h.now);
        let _ = h.frame();

        let s1 = run_fling(&mut h, 101, [295.0, 94.0], [26.0, 94.0], 340, 340, false);
        assert_eq!(s1.as_deref(), Some(id_paint), "{case_label}: fling 1 Sketch->Paint");
        complete_switch(&mut h, id_paint, 1_000);

        let s2 = run_fling(&mut h, 102, [295.0, 94.0], [26.0, 94.0], 340, 340, false);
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
    let close_rect = ls.host.latest_layout().hits.iter().find_map(|(r, h)| {
        ls.host.latest_layout().parts.with_overlay(*h, |p| matches!(p, crate::overlays::OverlayPart::CommandSearchClose))
            .filter(|&b| b)
            .map(|_| *r)
    }).expect("landscape Search close button hit");
    assert!(
        close_rect.x >= 0.0 && close_rect.max_x() <= 837.0,
        "landscape Search close button stays inside viewport after grip tap: {close_rect:?}"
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
fn steer9_short_phone_search_sheet_with_keyboard_does_not_overlap_detail_line() {
    for (viewport, kb_bottom) in [([390.0, 844.0], 430.0), ([844.0, 390.0], 170.0)] {
        let mut h = PhoneHarness::new(Platform::Android, viewport, 1.0, WorkspacePreset::Illustrator);
        h.set_insets(ctk::WindowInsets {
            keyboard: ctk::EdgeInsets { bottom: kb_bottom, ..Default::default() },
            ..Default::default()
        });
        h.apply([UiAction::Invoke { command: CommandId::SearchCommands }]);
        h.host.set_focused_a11y_node_keyboard(Some(crate::a11y::COMMAND_SEARCH_NODE_ID));
        let built = h.frame();
        let search = h.snap.command_search.as_ref().as_ref().expect("search open");
        let detail = search.results.get(search.selected).map(|r| r.description.as_str()).unwrap_or("");
        assert!(!detail.is_empty(), "selected search row exposes detail line in {viewport:?}");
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
            for (label, r) in &row_rects {
                let overlap = !r.intersect(*d).is_empty();
                assert!(!overlap, "result row '{label}' ({r:?}) overlaps detail line ({d:?}) in {viewport:?}");
            }
        }
    }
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
        h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None } }]);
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
        h.apply([UiAction::Phone { action: PhoneAction::InsertTools { before: None } }]);
        let built = h.frame();
        let panels = glass_panels(&built);
        let full_idx = panels.iter().rposition(|(r, _)| r.width >= vp[0] - 1.0 && r.height >= vp[1] - 1.0)
            .expect("landscape Insert Tools full-page glass panel");
        let prev_glass = panels[full_idx + 1..].iter()
            .map(|(r, _)| *r)
            .find(|r| r.width > 20.0 && r.height > 20.0 && r.width < vp[0] * 0.6)
            .expect("landscape Insert Tools preview glass panel");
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
