use std::collections::HashSet;
use std::sync::Arc;

use ctk::{MouseButton, PointerEvent, PointerPhase, PointerSource};
use ctk_scene::{Rect, SceneTransaction};
use layer_ui_kit::components::surface::painted_shells::{baseline_shell_rects, new_surface_shells, shell_cmd_contains};
use layer_ui::{
    BubbleAction, BubbleGrab, BubbleOptions, BubbleSurfacePart, COLOR_QUICK_MENU_ID, CommandId,
    ContactPhase, CustomizationAction, DrawerPicker, DropSurface, EffectAction, Edge, HeaderItem,
    LAYERS_QUICK_MENU_ID, OpenSurface, Panel, PhoneAction, Platform, QuickMenuAction,
    QuickMenuNewTab, STARTER_QUICK_MENU_ID, SurfaceId, SurfaceKind, TextAction, ToolSlotId,
    ToolbarControl, UiAction, UiInput, UiSession, UiSnapshot, WorkspacePreset,
};
use super::{DummyRenderer, WorkspaceHost, apply_host_measurements, snap_from, test_session_with_preset};
use crate::header::HeaderPart;
use crate::hit::{ComponentKey, DrawerId, PanelSlot};
use crate::host::AppOutputOp;
use crate::panels::PanelPart;
use crate::workspace::WorkspacePart;

const MS: u64 = 1_000_000;

struct SurfaceHarness {
    session: UiSession<DummyRenderer>,
    host: WorkspaceHost,
    snap: Arc<UiSnapshot>,
    viewport: [f32; 2],
    platform: Platform,
    seq: u64,
    now: u64,
}

impl SurfaceHarness {
    fn desktop(viewport: [f32; 2], preset: WorkspacePreset) -> Self {
        let mut session = test_session_with_preset(Platform::Gtk, viewport.map(|v| v as u32), preset);
        session.set_host_attention(true);
        session.set_viewport(viewport, viewport.map(|v| v as u32)).unwrap();
        let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.set_reduced_motion(true);
        host.update_snapshot(snap.clone(), 0);
        let mut h = Self { session, host, snap, viewport, platform: Platform::Gtk, seq: 2, now: 10 * MS };
        h.sync();
        h
    }

    fn phone(viewport: [f32; 2], preset: WorkspacePreset) -> Self {
        let mut session = test_session_with_preset(Platform::Android, viewport.map(|v| v as u32), preset);
        let mut ws = session.state().workspace.clone();
        ws.layout.phone_grid = Some(preset.phone_grid_from(1));
        let _ = session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) });
        session.set_host_attention(true);
        session.set_viewport(viewport, viewport.map(|v| v as u32)).unwrap();
        let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(Platform::Android);
        host.set_accessibility_active(true);
        host.set_reduced_motion(true);
        host.update_snapshot(snap.clone(), 0);
        let mut h = Self { session, host, snap, viewport, platform: Platform::Android, seq: 2, now: 10 * MS };
        h.sync();
        h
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

    fn frame(&mut self) -> crate::BuiltScene {
        self.now += 16 * MS;
        self.host.build_scene(self.viewport, 1.0, Some(true), self.now)
    }

    fn sync(&mut self) -> crate::BuiltScene {
        for _ in 0..6 {
            self.publish();
            let built = self.frame();
            if built.actions.is_empty() {
                return built;
            }
            for action in built.actions {
                self.session.dispatch(action).unwrap();
            }
        }
        self.publish();
        self.frame()
    }

    fn dispatch(&mut self, action: UiAction) {
        self.session.dispatch(action).unwrap();
    }

    fn apply_outcome(&mut self, out: crate::host::UiEventOutcome) -> Vec<UiAction> {
        let mut actions = Vec::new();
        for op in out.ops {
            let AppOutputOp::Action(cmd) = op else { continue };
            match cmd {
                crate::SessionCommand::Ui { action, surface } => {
                    self.session.dispatch_user_action_from_surface(action.clone(), 0, surface).unwrap();
                    actions.push(action);
                }
                crate::SessionCommand::Chrome { event, facts, viewport } => {
                    let _ = self.session.input(UiInput::Chrome { event, facts, viewport }).unwrap();
                }
                _ => {}
            }
        }
        actions
    }

    fn pointer_raw(&mut self, source: PointerSource, phase: PointerPhase, pos: [f32; 2]) -> crate::host::UiEventOutcome {
        self.now += 16 * MS;
        let ev = PointerEvent::from_source(source, phase, pos, self.viewport, self.now).with_device_ns(self.now);
        self.host.dispatch_pointer(ev)
    }

    fn click(&mut self, source: PointerSource, pos: [f32; 2]) -> Vec<UiAction> {
        let down = self.pointer_raw(source, PointerPhase::Down, pos);
        let mut actions = self.apply_outcome(down);
        let up = self.pointer_raw(source, PointerPhase::Up, pos);
        actions.extend(self.apply_outcome(up));
        let _ = self.sync();
        actions
    }

    fn dismiss_canvas(&mut self) -> Vec<UiAction> {
        let layout = self.host.latest_layout();
        let ids: Vec<SurfaceId> = if self.host.popup_open() {
            Vec::new()
        } else {
            ctk_scene::CanvasSurfacePlan::from_entries(&layout.surfaces, &[])
                .map(|p| p.mouse.surface_down.to_vec())
                .unwrap_or_default()
        };
        assert!(!ids.is_empty(), "content dismissal");
        self.now += 16 * MS;
        let out = self.host.dismiss_surfaces(&ids, self.now);
        let actions = self.apply_outcome(out);
        let _ = self.sync();
        actions
    }

    fn has_surface(&self, id: SurfaceId) -> bool {
        self.session.open_surfaces().iter().any(|s| s.id() == id)
    }

    fn surface_of(&self, pred: impl Fn(&OpenSurface) -> bool) -> Option<OpenSurface> {
        self.session.open_surfaces().iter().find(|s| pred(s)).copied()
    }

    fn place_bubble(&mut self, control: ToolbarControl, pos: [f32; 2]) -> u32 {
        let before: HashSet<u32> = self.session.state().workspace.layout.bubbles.bubbles.iter().map(|b| b.id).collect();
        let tile = self.session.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles().iter()
            .find(|t| t.control == control)
            .map(|t| t.id)
            .unwrap_or_else(|| {
                let mut ws = self.session.state().workspace.clone();
                ws.layout.insert_tools(Panel::Toolbar, None, &[control]).unwrap();
                let id = ws.layout.panel(Panel::Toolbar).unwrap().tiles().last().unwrap().id;
                self.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
                id
            });
        let grab = BubbleGrab::Tile { panel: Panel::Toolbar, tile };
        for phase in [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up] {
            self.dispatch(UiAction::Bubble {
                action: BubbleAction::Drag {
                    grab,
                    phase,
                    position: pos,
                    viewport: self.viewport,
                    velocity: None,
                    drop_under: DropSurface::Canvas,
                },
            });
        }
        let _ = self.sync();
        self.session.state().workspace.layout.bubbles.bubbles.iter()
            .map(|b| b.id)
            .find(|id| !before.contains(id))
            .expect("placed bubble")
    }
}

fn rect_center(r: Rect) -> [f32; 2] {
    [r.x + r.width * 0.5, r.y + r.height * 0.5]
}

#[cfg(test)]
fn assert_painted_matches_hit_grid(
    host: &WorkspaceHost,
    scene: &SceneTransaction,
    surface_cmds: &[(usize, Rect)],
    probe_bounds: Rect,
    expected_surface: Option<SurfaceId>,
    retired_blocks_content: bool,
    label: &str,
) {
    let layout = host.latest_layout();
    let viewport = Rect::new(0.0, 0.0, layout.viewport[0], layout.viewport[1]);
    let curve = scene.hit_regions.corner_curve();
    let mut scroll_offsets = Vec::new();
    layout.scroll_hit_offsets(None, None, &mut scroll_offsets);
    let area = Rect::new(
        probe_bounds.x - 14.0,
        probe_bounds.y - 14.0,
        probe_bounds.width + 28.0,
        probe_bounds.height + 28.0,
    ).intersect(viewport);
    if area.width < 4.0 || area.height < 4.0 {
        return;
    }
    let sources = [
        PointerSource::Mouse { button: MouseButton::Primary },
        PointerSource::Touch { id: 1 },
        PointerSource::Pen { tool_id: 2 },
    ];
    let step = 8.0f32;
    let margin = 2.0f32;
    let is_painted = |pt: [f32; 2]| surface_cmds.iter().any(|&(idx, _)| shell_cmd_contains(scene, idx, pt, curve));
    let mut inside_checked = 0usize;
    let mut outside_checked = 0usize;
    let mut y = area.y + 4.0;
    while y < area.max_y() - 2.0 {
        let mut x = area.x + 4.0;
        while x < area.max_x() - 2.0 {
            let pt = [x, y];
            let center_in = is_painted(pt);
            let near_edge = [
                [x - margin, y],
                [x + margin, y],
                [x, y - margin],
                [x, y + margin],
            ]
            .into_iter()
            .any(|p| is_painted(p) != center_in);
            if !near_edge {
                for source in sources {
                    let press = layout.hits.resolve_press(pt, &scroll_offsets, Some(source));
                    if center_in {
                        inside_checked += 1;
                        match expected_surface {
                            Some(sid) => {
                                if press.hit().is_none_or(|(h, _)| !matches!(h.owner, ComponentKey::Header | ComponentKey::Phone | ComponentKey::PhoneSliders)) {
                                    assert_eq!(
                                        press.surface(),
                                        Some(sid),
                                        "{label} source={source:?} inside painted shell at {pt:?} must hit {sid:?}, got kind={:?} surface={:?} owner={:?}",
                                        press.kind(),
                                        press.surface(),
                                        press.hit().map(|(h, _)| h.owner),
                                    );
                                }
                            }
                            None => {
                                assert_eq!(
                                    press.surface(),
                                    None,
                                    "{label} source={source:?} retired shell at {pt:?} must not return stale surface",
                                );
                                if retired_blocks_content {
                                    assert_ne!(
                                        press.kind(),
                                        ctk::PressHitKind::Canvas,
                                        "{label} source={source:?} retired desktop drawer at {pt:?} must block content",
                                    );
                                }
                            }
                        }
                    } else {
                        outside_checked += 1;
                        if let Some(sid) = expected_surface {
                            let is_qm_resize = press.hit().is_some_and(|(h, _)| {
                                matches!(
                                    layout.parts.workspace(h.target),
                                    Some(WorkspacePart::Resize { target: crate::workspace::ResizeTarget::QuickMenu, .. })
                                )
                            });
                            let in_bbox = surface_cmds.iter().any(|&(_, r)| r.contains(pt));
                            let hit_region = scene.hit_regions.opaque_hit_for(pt, source.pointer_kind());
                            let clipped_control_in_corner = in_bbox
                                && hit_region.is_some_and(|r| r.priority != ctk_scene::HitPriority::SurfaceBody);
                            if !is_qm_resize && !clipped_control_in_corner {
                                assert_ne!(
                                    press.surface(),
                                    Some(sid),
                                    "{label} source={source:?} outside painted shell at {pt:?} must not hit {sid:?} (owner={:?})",
                                    press.hit().map(|(h, _)| h.owner),
                                );
                            }
                        }
                    }
                }
            }
            x += step;
        }
        y += step;
    }
    let has_visible_shell = surface_cmds.iter().any(|&(_, r)| {
        let vis = r.intersect(viewport);
        vis.width > 8.0 && vis.height > 8.0
    });
    if expected_surface.is_some() && has_visible_shell {
        assert!(inside_checked > 0 && outside_checked > 0, "{label}: probed inside={inside_checked} outside={outside_checked}");
    }
}

#[test]
fn painted_shell_equals_hit_surface_across_kinds_and_motion() {
    let _fonts = super::lock_font_epoch();
    let vp = [1600.0, 1000.0];
    let fractions = [0.0f32, 0.25, 0.50, 0.75, 1.0];
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let pen = PointerSource::Pen { tool_id: 2 };

    let mut h = SurfaceHarness::desktop(vp, WorkspacePreset::Illustrator);
    h.host.set_reduced_motion(false);
    let base_scene = h.sync();
    let base_rects = baseline_shell_rects(&base_scene.scene);

    let color_tile = h.session.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles().iter()
        .find(|t| t.control == ToolbarControl::Color).unwrap().id;
    h.dispatch(UiAction::ActivateTile { panel: Panel::Toolbar, tile: color_tile });
    h.publish();
    let t0 = h.now;
    let color_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).expect("desktop color drawer").id();
    let mut drawer_settled = Rect::ZERO;
    for frac in fractions {
        h.now = t0 + (frac * 180.0) as u64 * MS;
        let built = h.host.build_scene(h.viewport, 1.0, Some(true), h.now);
        let shells = new_surface_shells(&built.scene, &base_rects);
        let bounds = shells.iter().fold(Rect::ZERO, |acc, &(_, r)| if acc.is_empty() { r } else { acc.union(r) });
        drawer_settled = bounds;
        assert_painted_matches_hit_grid(&h.host, &built.scene, &shells, bounds, Some(color_id), false, &format!("desktop-color-open-{frac}"));
        if frac > 0.0 && frac < 1.0 {
            let mut scroll_offsets = Vec::new();
            h.host.latest_layout().scroll_hit_offsets(None, None, &mut scroll_offsets);
            let joint_shells: Vec<_> = shells.iter().filter(|(_, r)| r.width < 32.0 || r.height < 32.0).copied().collect();
            assert!(!joint_shells.is_empty(), "desktop-color-open-{frac}: expected painted drawer joint");
            for (_, jr) in joint_shells {
                let pt = rect_center(jr);
                let press = h.host.latest_layout().hits.resolve_press(pt, &scroll_offsets, Some(mouse));
                assert_eq!(
                    press.surface(),
                    Some(color_id),
                    "desktop-color-open-{frac}: painted joint at {pt:?} must hit drawer during entrance",
                );
            }
        }
    }
    h.dispatch(UiAction::Customize { action: CustomizationAction::CloseExpanded });
    h.publish();
    let t_close = h.now;
    for frac in fractions {
        h.now = t_close + (frac * 160.0) as u64 * MS;
        let built = h.host.build_scene(h.viewport, 1.0, Some(true), h.now);
        let shells = new_surface_shells(&built.scene, &base_rects);
        assert_painted_matches_hit_grid(&h.host, &built.scene, &shells, drawer_settled, None, true, &format!("desktop-color-close-{frac}"));
    }
    h.now += 500 * MS;
    let _ = h.sync();

    for (qm, name) in [(STARTER_QUICK_MENU_ID, "essentials-qm"), (COLOR_QUICK_MENU_ID, "color-qm"), (LAYERS_QUICK_MENU_ID, "layers-qm")] {
        let base_qm = h.sync();
        let base_qm_rects = baseline_shell_rects(&base_qm.scene);
        h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: qm, tab: None, origin: Some([720.0, 480.0]) } });
        let built = h.sync();
        let qm_id = h.surface_of(|s| s.kind == SurfaceKind::QuickMenu { menu: qm }).expect(name).id();
        let shells = new_surface_shells(&built.scene, &base_qm_rects);
        let bounds = shells.iter().fold(Rect::ZERO, |acc, &(_, r)| if acc.is_empty() { r } else { acc.union(r) });
        assert_painted_matches_hit_grid(&h.host, &built.scene, &shells, bounds, Some(qm_id), false, name);
        h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close });
        let _ = h.sync();
    }

    let layers_group = h.session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: layers_group, collapsed: true } });
    let col = h.session.state().workspace.layout.collapsed_column_for_group(layers_group).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: col, drawers: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: col, auto_hide: true } });
    h.now += 500 * MS;
    let _ = h.sync();
    h.now += 500 * MS;
    let base_cd = h.sync();
    let base_cd_rects = baseline_shell_rects(&base_cd.scene);
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: layers_group, panel: Panel::Layers } });
    h.publish();
    let cd_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnDrawer { column, .. } if column == col)).expect("column drawer").id();
    let t_cd = h.now;
    let mut cd_bounds = Rect::ZERO;
    for frac in fractions {
        h.now = t_cd + (frac * 180.0) as u64 * MS;
        let built = h.host.build_scene(h.viewport, 1.0, Some(true), h.now);
        let shells = new_surface_shells(&built.scene, &base_cd_rects);
        cd_bounds = shells.iter().fold(cd_bounds, |acc, &(_, r)| if acc.is_empty() { r } else { acc.union(r) });
        assert_painted_matches_hit_grid(&h.host, &built.scene, &shells, cd_bounds, Some(cd_id), false, &format!("column-drawer-open-{frac}"));
    }
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: layers_group, panel: Panel::Layers } });
    h.publish();
    let t_cd_close = h.now;
    for frac in fractions {
        h.now = t_cd_close + (frac * 160.0) as u64 * MS;
        let built = h.host.build_scene(h.viewport, 1.0, Some(true), h.now);
        let shells = new_surface_shells(&built.scene, &base_cd_rects);
        assert_painted_matches_hit_grid(&h.host, &built.scene, &shells, cd_bounds, None, true, &format!("column-drawer-close-{frac}"));
    }
    h.now += 500 * MS;
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: col, drawers: false } });
    let base_cs = h.sync();
    let base_cs_rects = baseline_shell_rects(&base_cs.scene);
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: layers_group, panel: Panel::Layers } });
    let built_cs = h.sync();
    let cs_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnStack { open_column, .. } if open_column == col)).expect("column stack").id();
    let cs_shells = new_surface_shells(&built_cs.scene, &base_cs_rects);
    let cs_bounds = cs_shells.iter().fold(Rect::ZERO, |acc, &(_, r)| if acc.is_empty() { r } else { acc.union(r) });
    assert_painted_matches_hit_grid(&h.host, &built_cs.scene, &cs_shells, cs_bounds, Some(cs_id), false, "column-stack-and-bridge");
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: layers_group, collapsed: false } });
    h.now += 500 * MS;
    let _ = h.sync();

    let sizes_group = h.session.state().workspace.layout.panel_group(Panel::Sizes).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::ShowAllControls { panel: Panel::Sizes } });
    let built_exp = h.sync();
    let exp_id = h.surface_of(|s| s.kind == SurfaceKind::ExpandedPanel { group: sizes_group }).expect("expanded panel").id();
    let tab_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.workspace(*hit), Some(WorkspacePart::PanelTab { group, .. }) if group == sizes_group).then_some(*r)
    }).expect("expanded panel tab");
    let mut so = Vec::new();
    h.host.latest_layout().scroll_hit_offsets(None, None, &mut so);
    assert_ne!(h.host.latest_layout().hits.resolve_press(rect_center(tab_rect), &so, Some(mouse)).surface(), Some(exp_id));
    let _ = built_exp;
    h.dispatch(UiAction::Customize { action: CustomizationAction::CloseExpanded });
    let _ = h.sync();

    h.dispatch(UiAction::Invoke { command: CommandId::ZenMode });
    h.now += 500 * MS;
    let _ = h.sync();
    h.now += 500 * MS;
    let base_zen = h.sync();
    let base_zen_rects = baseline_shell_rects(&base_zen.scene);
    let _ = h.session.input(UiInput::Pointer { id: 9, phase: ContactPhase::Down, kind: layer_ui::PointerKind::Touch, button: layer_ui::PointerButton::Primary, position: [4.0, 500.0], time_ns: 1 }).unwrap();
    let _ = h.session.input(UiInput::Pointer { id: 9, phase: ContactPhase::Move, kind: layer_ui::PointerKind::Touch, button: layer_ui::PointerButton::Primary, position: [80.0, 500.0], time_ns: 2 }).unwrap();
    let _ = h.session.input(UiInput::Pointer { id: 9, phase: ContactPhase::Up, kind: layer_ui::PointerKind::Touch, button: layer_ui::PointerButton::Primary, position: [80.0, 500.0], time_ns: 3 }).unwrap();
    let built_zen = h.sync();
    let zen_id = h.surface_of(|s| s.kind == SurfaceKind::ZenPeek { edge: Edge::Left }).expect("zen peek").id();
    let zen_shells = new_surface_shells(&built_zen.scene, &base_zen_rects);
    let zen_bounds = zen_shells.iter().fold(Rect::ZERO, |acc, &(_, r)| if acc.is_empty() { r } else { acc.union(r) });
    assert_painted_matches_hit_grid(&h.host, &built_zen.scene, &zen_shells, zen_bounds, Some(zen_id), false, "zen-peek");
    h.dispatch(UiAction::Invoke { command: CommandId::ZenMode });
    h.now += 500 * MS;
    let _ = h.sync();

    for (orient, phone_vp) in [("portrait", [390.0, 844.0]), ("landscape", [844.0, 390.0])] {
        let mut ph = SurfaceHarness::phone(phone_vp, WorkspacePreset::Illustrator);
        ph.host.set_reduced_motion(false);
        let base_p = ph.sync();
        let base_p_rects = baseline_shell_rects(&base_p.scene);

        ph.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } });
        ph.publish();
        let color_sid = ph.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).expect("phone color").id();
        let t_po = ph.now;
        let mut p_bounds = Rect::ZERO;
        for frac in fractions {
            ph.now = t_po + (frac * 280.0) as u64 * MS;
            let built = ph.host.build_scene(ph.viewport, 1.0, Some(true), ph.now);
            let shells = new_surface_shells(&built.scene, &base_p_rects);
            p_bounds = shells.iter().fold(p_bounds, |acc, &(_, r)| if acc.is_empty() { r } else { acc.union(r) });
            assert_painted_matches_hit_grid(&ph.host, &built.scene, &shells, p_bounds, Some(color_sid), false, &format!("phone-{orient}-color-open-{frac}"));
        }
        ph.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } });
        ph.publish();
        let t_pc = ph.now;
        for frac in fractions {
            ph.now = t_pc + (frac * 280.0) as u64 * MS;
            let built = ph.host.build_scene(ph.viewport, 1.0, Some(true), ph.now);
            let shells = new_surface_shells(&built.scene, &base_p_rects);
            assert_painted_matches_hit_grid(&ph.host, &built.scene, &shells, p_bounds, None, false, &format!("phone-{orient}-color-close-{frac}"));
        }
        ph.now += 600 * MS;
        let _ = ph.sync();

        ph.dispatch(UiAction::Phone { action: PhoneAction::Menu });
        ph.publish();
        let menu_sid = ph.surface_of(|s| s.kind == SurfaceKind::PhoneMenu).expect("phone menu").id();
        let t_mo = ph.now;
        let mut m_bounds = Rect::ZERO;
        for frac in fractions {
            ph.now = t_mo + (frac * 280.0) as u64 * MS;
            let built = ph.host.build_scene(ph.viewport, 1.0, Some(true), ph.now);
            let shells = new_surface_shells(&built.scene, &base_p_rects);
            m_bounds = shells.iter().fold(m_bounds, |acc, &(_, r)| if acc.is_empty() { r } else { acc.union(r) });
            assert_painted_matches_hit_grid(&ph.host, &built.scene, &shells, m_bounds, Some(menu_sid), false, &format!("phone-{orient}-menu-open-{frac}"));
        }
        ph.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } });
        ph.publish();
        let t_mc = ph.now;
        for frac in fractions {
            ph.now = t_mc + (frac * 280.0) as u64 * MS;
            let built = ph.host.build_scene(ph.viewport, 1.0, Some(true), ph.now);
            let shells = new_surface_shells(&built.scene, &base_p_rects);
            assert_painted_matches_hit_grid(&ph.host, &built.scene, &shells, m_bounds, None, false, &format!("phone-{orient}-menu-close-{frac}"));
        }
        ph.now += 600 * MS;
        let _ = ph.sync();

        ph.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "threshold".into() } });
        if ph.session.state().settings_bar.is_none() {
            ph.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
        }
        ph.now += 500 * MS;
        let _ = ph.sync();
        ph.now += 500 * MS;
        let base_ps = ph.sync();
        let base_ps_rects = baseline_shell_rects(&base_ps.scene);
        ph.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } });
        ph.publish();
        let ss_sid = ph.surface_of(|s| matches!(s.kind, SurfaceKind::PhoneBarSheet { .. })).expect("phone settings sheet").id();
        let t_so = ph.now;
        let mut s_bounds = Rect::ZERO;
        for frac in fractions {
            ph.now = t_so + (frac * 280.0) as u64 * MS;
            let built = ph.host.build_scene(ph.viewport, 1.0, Some(true), ph.now);
            let shells = new_surface_shells(&built.scene, &base_ps_rects);
            s_bounds = shells.iter().fold(s_bounds, |acc, &(_, r)| if acc.is_empty() { r } else { acc.union(r) });
            assert_painted_matches_hit_grid(&ph.host, &built.scene, &shells, s_bounds, Some(ss_sid), false, &format!("phone-{orient}-settings-open-{frac}"));
        }
        ph.dispatch(UiAction::Phone { action: PhoneAction::DismissSheet { sheet: None } });
        ph.publish();
        let t_sc = ph.now;
        for frac in fractions {
            ph.now = t_sc + (frac * 280.0) as u64 * MS;
            let built = ph.host.build_scene(ph.viewport, 1.0, Some(true), ph.now);
            let shells = new_surface_shells(&built.scene, &base_ps_rects);
            assert_painted_matches_hit_grid(&ph.host, &built.scene, &shells, s_bounds, None, false, &format!("phone-{orient}-settings-close-{frac}"));
        }
        let _ = pen;
    }
}

#[test]
fn painted_bubble_card_chooser_tag_disabled_and_pill_match_hits() {
    let _fonts = super::lock_font_epoch();
    let vp = [1600.0, 1000.0];
    let fractions = [0.0f32, 0.25, 0.50, 0.75, 1.0];
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };

    let mut h = SurfaceHarness::desktop(vp, WorkspacePreset::Illustrator);
    h.host.set_reduced_motion(false);
    let _ = h.sync();

    let layers_bubble = h.place_bubble(ToolbarControl::Panel { panel: Panel::Layers }, [720.0, 480.0]);
    h.dispatch(UiAction::Bubble { action: BubbleAction::Close { id: layers_bubble } });
    h.now += 500 * MS;
    let _ = h.sync();
    h.now += 500 * MS;
    let before_card = h.sync();
    let before_card_rects = baseline_shell_rects(&before_card.scene);
    h.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id: layers_bubble, position: [0.0, 0.0] } });
    h.publish();
    let card_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::BubblePart { bubble, part: BubbleSurfacePart::Card } if bubble == layers_bubble)).expect("bubble card").id();
    let t_card = h.now;
    let full_card_bounds = {
        let b = h.snap.bubbles.iter().find(|b| b.view.id == layers_bubble).unwrap();
        let [w, hh] = b.view.card.as_ref().unwrap().size;
        let [cx, cy] = h.snap.bubble_placements.iter().find(|p| p.id == layers_bubble).unwrap().center;
        Rect::new(cx - w * 0.5, cy - hh * 0.5, w, hh)
    };
    for frac in fractions {
        h.now = t_card + (frac * 200.0) as u64 * MS;
        let built = h.host.build_scene(h.viewport, 1.0, Some(true), h.now);
        let shells = new_surface_shells(&built.scene, &before_card_rects);
        assert_painted_matches_hit_grid(&h.host, &built.scene, &shells, full_card_bounds, Some(card_id), false, &format!("bubble-card-open-{frac}"));
        if frac < 0.75 {
            let mut scroll_offsets = Vec::new();
            h.host.latest_layout().scroll_hit_offsets(None, None, &mut scroll_offsets);
            let outer_margin_pt = [full_card_bounds.x + 6.0, full_card_bounds.max_y() - 6.0];
            let press = h.host.latest_layout().hits.resolve_press(outer_margin_pt, &scroll_offsets, Some(mouse));
            assert_eq!(
                press.surface(),
                None,
                "bubble-card-open-{frac}: unpainted card margin at {outer_margin_pt:?} must not hit card or clipped child row",
            );
        }
    }
    h.dispatch(UiAction::Bubble { action: BubbleAction::Close { id: layers_bubble } });
    h.publish();
    let t_fold = h.now;
    for frac in fractions {
        h.now = t_fold + (frac * 200.0) as u64 * MS;
        let built = h.host.build_scene(h.viewport, 1.0, Some(true), h.now);
        let shells = new_surface_shells(&built.scene, &before_card_rects);
        assert_painted_matches_hit_grid(&h.host, &built.scene, &shells, full_card_bounds, None, false, &format!("bubble-card-close-{frac}"));
    }
    h.dispatch(UiAction::Bubble { action: BubbleAction::PutBack { id: layers_bubble } });
    h.now += 500 * MS;
    let _ = h.sync();

    let dial_bubble = h.place_bubble(ToolbarControl::ToolSlot { slot: ToolSlotId::Drawing }, [720.0, 480.0]);
    h.now += 500 * MS;
    let before_chooser = h.sync();
    let before_chooser_rects = baseline_shell_rects(&before_chooser.scene);
    for _ in 0..4 {
        if h.surface_of(|s| matches!(s.kind, SurfaceKind::BubblePart { bubble, part: BubbleSurfacePart::Chooser } if bubble == dial_bubble)).is_some() {
            break;
        }
        h.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id: dial_bubble, position: [0.0, 0.0] } });
    }
    h.publish();
    let chooser_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::BubblePart { bubble, part: BubbleSurfacePart::Chooser } if bubble == dial_bubble)).expect("bubble chooser").id();
    let t_ch = h.now;
    for frac in fractions {
        h.now = t_ch + (frac * 240.0) as u64 * MS;
        let built = h.host.build_scene(h.viewport, 1.0, Some(true), h.now);
        let shells = new_surface_shells(&built.scene, &before_chooser_rects);
        let bounds = shells.iter().fold(Rect::ZERO, |acc, &(_, r)| if acc.is_empty() { r } else { acc.union(r) });
        assert_painted_matches_hit_grid(&h.host, &built.scene, &shells, bounds, Some(chooser_id), false, &format!("bubble-chooser-open-{frac}"));
    }
    h.now += 500 * MS;
    let _ = h.host.build_scene(h.viewport, 1.0, Some(true), h.now);
    let bubble_pres = h.snap.bubbles.iter().find(|b| b.view.id == dial_bubble).unwrap();
    let dial_center = h.snap.bubble_placements.iter().find(|p| p.id == dial_bubble).unwrap().center;
    let mut scroll_offsets = Vec::new();
    h.host.latest_layout().scroll_hit_offsets(None, None, &mut scroll_offsets);
    if let Some(shown_item) = bubble_pres.view.chooser.iter().find(|item| item.shown && item.tag.width > 4.0) {
        let tag_pt = [
            dial_center[0] + shown_item.tag.x + shown_item.tag.width * 0.5,
            dial_center[1] + shown_item.tag.y + shown_item.tag.height * 0.5,
        ];
        let press = h.host.latest_layout().hits.resolve_press(tag_pt, &scroll_offsets, Some(mouse));
        assert_eq!(press.surface(), Some(chooser_id), "chooser medium label tag at {tag_pt:?} must belong to chooser");
    }
    let _ = h.session.suspend_renderer().unwrap();
    h.now += 500 * MS;
    let _ = h.sync();
    let bubble_disabled = h.snap.bubbles.iter().find(|b| b.view.id == dial_bubble).unwrap();
    let disabled_item = bubble_disabled.view.chooser.iter().find(|item| !item.enabled).expect("disabled chooser item when renderer suspended");
    let disabled_pt = [dial_center[0] + disabled_item.center[0], dial_center[1] + disabled_item.center[1]];
    let mut disabled_so = Vec::new();
    h.host.latest_layout().scroll_hit_offsets(None, None, &mut disabled_so);
    let disabled_press = h.host.latest_layout().hits.resolve_press(disabled_pt, &disabled_so, Some(mouse));
    assert_eq!(disabled_press.surface(), Some(chooser_id), "disabled chooser item at {disabled_pt:?} must belong to chooser");
    let _ = h.session.replace_renderer(DummyRenderer::default()).unwrap();
    h.dispatch(UiAction::Bubble { action: BubbleAction::PutBack { id: dial_bubble } });
    h.now += 500 * MS;
    let _ = h.sync();

    let color_bubble = h.place_bubble(ToolbarControl::Color, [720.0, 480.0]);
    let opts = BubbleOptions { palette: true, ..h.session.bubbles().into_iter().find(|b| b.id == color_bubble).unwrap().options };
    h.dispatch(UiAction::Bubble { action: BubbleAction::SetOptions { id: color_bubble, options: opts } });
    h.now += 500 * MS;
    let _ = h.sync();
    h.now += 500 * MS;
    let before_pill = h.sync();
    let before_pill_rects = baseline_shell_rects(&before_pill.scene);
    let palette_bead = h.snap.bubbles.iter()
        .find(|b| b.view.id == color_bubble)
        .unwrap()
        .view
        .beads
        .iter()
        .find(|b| b.placement.bead == layer_ui::Bead::Palettes)
        .expect("palette bead")
        .placement
        .center;
    h.dispatch(UiAction::Bubble { action: BubbleAction::Beads { id: color_bubble, phase: ContactPhase::Down, position: palette_bead } });
    h.dispatch(UiAction::Bubble { action: BubbleAction::Beads { id: color_bubble, phase: ContactPhase::Up, position: palette_bead } });
    h.now += 500 * MS;
    let built_pill = h.sync();
    let pill_surface = h.surface_of(|s| matches!(s.kind, SurfaceKind::BubblePart { bubble, part: BubbleSurfacePart::Pill } if bubble == color_bubble)).expect("palette pill surface");
    let pill_id = pill_surface.id();
    let b = h.snap.bubbles.iter().find(|b| b.view.id == color_bubble).unwrap();
    let pill_center = h.snap.bubble_placements.iter().find(|p| p.id == color_bubble).unwrap().center;
    let pill_rect = Rect::new(pill_center[0] + b.pill.x, pill_center[1] + b.pill.y, b.pill.width, b.pill.height);
    let shells = new_surface_shells(&built_pill.scene, &before_pill_rects);
    assert_painted_matches_hit_grid(&h.host, &built_pill.scene, &shells, pill_rect, Some(pill_id), false, "bubble-pill-settled");
    let side = pill_rect.height;
    let shoulder_pt = [pill_rect.x + side - 1.5, pill_rect.y + 2.5];
    let mut so = Vec::new();
    h.host.latest_layout().scroll_hit_offsets(None, None, &mut so);
    let press = h.host.latest_layout().hits.resolve_press(shoulder_pt, &so, Some(mouse));
    assert_eq!(press.surface(), Some(pill_id), "palette pill shoulder at {shoulder_pt:?} must hit pill body");
}

#[test]
fn openers_phone_quick_menu_fonts_keeps_parent_and_cascades_close() {
    let _fonts = super::lock_font_epoch();
    let touch = PointerSource::Touch { id: 1 };
    let find_font_button = |h: &SurfaceHarness, owner_pred: &dyn Fn(&ComponentKey) -> bool| -> [f32; 2] {
        rect_center(h.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            if !owner_pred(owner) { return None; }
            let (_, part) = h.host.latest_layout().parts.panel(*hit)?;
            let action = part.button_action()?;
            let inner = match action { UiAction::Control { input } => input.inner_action().unwrap_or(action), a => a.unscoped() };
            matches!(inner, UiAction::Text { action: TextAction::Fonts { .. } }).then_some(*r)
        }).expect("font name button"))
    };
    let find_font_row = |h: &SurfaceHarness| -> [f32; 2] {
        rect_center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            matches!(
                h.host.latest_layout().parts.form_part(*hit),
                Some(layer_ui_kit::components::form::FormPart {
                    item: crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Library(crate::brush_library::LibraryItem::FontRow(_))),
                    target: layer_ui_kit::components::form::FormTarget::Activate,
                })
            ).then_some(*r)
        }).expect("font row in Fonts drawer"))
    };

    let mut ph = SurfaceHarness::phone([390.0, 844.0], WorkspacePreset::Illustrator);
    ph.dispatch(UiAction::Text { action: TextAction::New });
    ph.dispatch(UiAction::Text { action: TextAction::Paste { text: "Hi".into() } });
    let phone_menu_id = ph.session.state().settings.effective_quick_menus()[0].id;
    ph.dispatch(UiAction::QuickMenu { action: QuickMenuAction::AddTab { menu: phone_menu_id, tab: QuickMenuNewTab::Panel { panel: Panel::ToolSettings } } });
    ph.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: phone_menu_id, tab: None, origin: Some([195.0, 320.0]) } });
    ph.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: phone_menu_id, panel: Panel::ToolSettings, top_left: None } });
    let _ = ph.sync();
    let phone_qm = ph.surface_of(|s| s.kind == SurfaceKind::QuickMenu { menu: phone_menu_id }).expect("phone quick menu").id();
    let phone_font_btn = find_font_button(&ph, &|o| matches!(o, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::ToolSettings)));
    let _ = ph.click(touch, phone_font_btn);
    let phone_fonts = ph.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { picker: Some(DrawerPicker::Fonts), .. })).expect("phone Fonts sheet").id();
    assert_eq!(
        ph.surface_of(|s| s.id() == phone_fonts).unwrap().parent(),
        Some(phone_qm),
        "phone Fonts opened from QuickMenu must keep QuickMenu as parent",
    );
    let phone_font_row = find_font_row(&ph);
    let _ = ph.click(touch, phone_font_row);
    assert!(ph.has_surface(phone_qm), "picking a font in phone Fonts must keep opener QuickMenu open");
    ph.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close });
    let _ = ph.sync();
    assert!(!ph.has_surface(phone_fonts), "closing phone QuickMenu explicitly must close its Fonts child");
}

#[test]
fn openers_desktop_fonts_and_child_drawers_keep_recorded_parent() {
    let _fonts = super::lock_font_epoch();
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };

    let find_font_button = |h: &SurfaceHarness, owner_pred: &dyn Fn(&ComponentKey) -> bool| -> [f32; 2] {
        rect_center(h.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            if !owner_pred(owner) {
                return None;
            }
            let (_, part) = h.host.latest_layout().parts.panel(*hit)?;
            let action = part.button_action()?;
            let inner = match action { UiAction::Control { input } => input.inner_action().unwrap_or(action), a => a.unscoped() };
            matches!(inner, UiAction::Text { action: TextAction::Fonts { .. } }).then_some(*r)
        }).expect("font name button"))
    };
    let find_font_row = |h: &SurfaceHarness| -> [f32; 2] {
        rect_center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            matches!(
                h.host.latest_layout().parts.form_part(*hit),
                Some(layer_ui_kit::components::form::FormPart {
                    item: crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Library(crate::brush_library::LibraryItem::FontRow(_))),
                    target: layer_ui_kit::components::form::FormTarget::Activate,
                })
            ).then_some(*r)
        }).expect("font row in Fonts drawer"))
    };

    let mut h = SurfaceHarness::desktop([1600.0, 1000.0], WorkspacePreset::Illustrator);
    h.dispatch(UiAction::Text { action: TextAction::New });
    h.dispatch(UiAction::Text { action: TextAction::Paste { text: "Hello".into() } });
    let menu_id = h.session.state().settings.effective_quick_menus()[0].id;
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::AddTab { menu: menu_id, tab: QuickMenuNewTab::Panel { panel: Panel::ToolSettings } } });

    let ts_group = h.session.state().workspace.layout.panel_group(Panel::ToolSettings).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: ts_group, collapsed: true } });
    let ts_col = h.session.state().workspace.layout.collapsed_column_for_group(ts_group).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: ts_col, auto_hide: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: ts_col, drawers: false } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: ts_group, panel: Panel::ToolSettings } });
    let _ = h.sync();
    let stack_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnStack { open_column, .. } if open_column == ts_col)).expect("auto-hide ToolSettings stack").id();
    let stack_font_btn = find_font_button(&h, &|o| matches!(o, ComponentKey::Panel(PanelSlot::Group(_), Panel::ToolSettings)));
    let _ = h.click(mouse, stack_font_btn);
    let stack_fonts = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { picker: Some(DrawerPicker::Fonts), .. })).expect("Fonts from auto-hide stack").id();
    assert_eq!(h.surface_of(|s| s.id() == stack_fonts).unwrap().parent(), Some(stack_id));

    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: menu_id, tab: None, origin: Some([500.0, 420.0]) } });
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: menu_id, panel: Panel::ToolSettings, top_left: None } });
    let _ = h.sync();
    let unrelated_qm = h.surface_of(|s| s.kind == SurfaceKind::QuickMenu { menu: menu_id }).expect("unrelated ToolSettings quick menu").id();
    assert_eq!(
        h.surface_of(|s| s.id() == stack_fonts).unwrap().parent(),
        Some(stack_id),
        "opening unrelated QuickMenu with ToolSettings must not steal Fonts parent from auto-hide stack",
    );
    let font_row = find_font_row(&h);
    let _ = h.click(mouse, font_row);
    assert!(h.has_surface(stack_id), "picking font in stack-opened Fonts must keep auto-hide stack open");
    assert!(!h.has_surface(unrelated_qm), "picking font in stack-opened Fonts must close unrelated QuickMenu");
    h.dispatch(UiAction::Customize { action: CustomizationAction::CloseExpanded });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: ts_group, collapsed: false } });
    let _ = h.sync();

    let docked_font_btn = find_font_button(&h, &|o| matches!(o, ComponentKey::Panel(PanelSlot::Group(_), Panel::ToolSettings)));
    let _ = h.click(mouse, docked_font_btn);
    let docked_fonts = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { picker: Some(DrawerPicker::Fonts), .. })).expect("Fonts from docked ToolSettings").id();
    assert_eq!(h.surface_of(|s| s.id() == docked_fonts).unwrap().parent(), None);
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: menu_id, tab: None, origin: Some([500.0, 420.0]) } });
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: menu_id, panel: Panel::ToolSettings, top_left: None } });
    let _ = h.sync();
    assert_eq!(
        h.surface_of(|s| s.id() == docked_fonts).unwrap().parent(),
        None,
        "opening QuickMenu with ToolSettings must not adopt docked-opened Fonts",
    );
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close });
    let _ = h.sync();
    assert!(h.has_surface(docked_fonts), "closing QuickMenu must not close docked-opened Fonts");
    h.dispatch(UiAction::Customize { action: CustomizationAction::CloseExpanded });
    let _ = h.sync();

    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: menu_id, tab: None, origin: Some([360.0, 320.0]) } });
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: menu_id, panel: Panel::ToolSettings, top_left: None } });
    let _ = h.sync();
    let qm_id = h.surface_of(|s| s.kind == SurfaceKind::QuickMenu { menu: menu_id }).expect("desktop QuickMenu").id();
    let qm_font_btn = find_font_button(&h, &|o| matches!(o, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::ToolSettings)));
    let _ = h.click(mouse, qm_font_btn);
    let qm_fonts = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { picker: Some(DrawerPicker::Fonts), .. })).expect("Fonts from QuickMenu").id();
    assert_eq!(h.surface_of(|s| s.id() == qm_fonts).unwrap().parent(), Some(qm_id));
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: menu_id, panel: Panel::QuickMenuToolbar(1), top_left: None } });
    let _ = h.sync();
    assert!(!h.has_surface(qm_fonts), "switching QuickMenu to another tab must close its Fonts child");

    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: menu_id, panel: Panel::ToolSettings, top_left: None } });
    let _ = h.sync();
    let qm_font_btn2 = find_font_button(&h, &|o| matches!(o, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::ToolSettings)));
    let _ = h.click(mouse, qm_font_btn2);
    let qm_fonts2 = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { picker: Some(DrawerPicker::Fonts), .. })).expect("Fonts reopened from QuickMenu").id();
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close });
    let _ = h.sync();
    assert!(!h.has_surface(qm_fonts2), "closing QuickMenu explicitly must close its Fonts child");
}

#[test]
fn timing_stale_replacement_new_child_and_expired_quick_menu_tap() {
    let vp = [1600.0, 1000.0];
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };

    let mut ph = SurfaceHarness::phone([390.0, 844.0], WorkspacePreset::Illustrator);
    ph.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } });
    let _ = ph.sync();
    let sheet_a = ph.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).expect("sheet A").id();
    let ids_a = [sheet_a];
    ph.now += 16 * MS;
    let dismiss_out = ph.host.dismiss_surfaces(&ids_a, ph.now);
    ph.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } });
    let sheet_b = ph.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).expect("sheet B").id();
    assert_ne!(sheet_a, sheet_b);
    let _ = ph.apply_outcome(dismiss_out);
    assert!(ph.has_surface(sheet_b), "stale canvas dismiss for A must leave replacement B open");

    let mut h = SurfaceHarness::desktop(vp, WorkspacePreset::Illustrator);
    let color_tile = h.session.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles().iter()
        .find(|t| t.control == ToolbarControl::Color).unwrap().id;
    let layers_tile = {
        let mut ws = h.session.state().workspace.clone();
        ws.layout.insert_tools(Panel::Toolbar, None, &[ToolbarControl::Panel { panel: Panel::Layers }]).unwrap();
        let id = ws.layout.panel(Panel::Toolbar).unwrap().tiles().last().unwrap().id;
        h.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) });
        id
    };
    let eraser_tile = h.session.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles().iter()
        .find(|t| t.control == ToolbarControl::Command { command: CommandId::Eraser }).unwrap().id;
    let _ = h.sync();

    h.dispatch(UiAction::ActivateTile { panel: Panel::Toolbar, tile: color_tile });
    let _ = h.sync();
    let drawer_a = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).expect("drawer A").id();
    let neutral_pt = rect_center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.panel(*hit), Some((Panel::Toolbar, PanelPart::ToolbarTile { tile_id, .. })) if tile_id == eraser_tile).then_some(*r)
    }).expect("eraser tile"));
    let neutral_down = h.pointer_raw(mouse, PointerPhase::Down, neutral_pt);
    h.dispatch(UiAction::ActivateTile { panel: Panel::Toolbar, tile: layers_tile });
    let drawer_b = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).expect("drawer B").id();
    assert_ne!(drawer_a, drawer_b);
    let _ = h.apply_outcome(neutral_down);
    assert!(h.has_surface(drawer_b), "neutral press decided against A must leave replacement B open");
    let _ = h.pointer_raw(mouse, PointerPhase::Cancel, neutral_pt);
    h.dispatch(UiAction::Customize { action: CustomizationAction::CloseExpanded });
    let _ = h.sync();

    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: COLOR_QUICK_MENU_ID, tab: None, origin: Some([760.0, 480.0]) } });
    let _ = h.sync();
    let qm_a = h.surface_of(|s| s.kind == SurfaceKind::QuickMenu { menu: COLOR_QUICK_MENU_ID }).expect("color quick menu A").id();
    let down_drag = h.pointer_raw(mouse, PointerPhase::Down, neutral_pt);
    let _ = h.apply_outcome(down_drag);
    assert!(h.has_surface(qm_a), "Down on draggable tile defers quick menu close to Up");
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: LAYERS_QUICK_MENU_ID, tab: None, origin: Some([760.0, 480.0]) } });
    let qm_b = h.surface_of(|s| s.kind == SurfaceKind::QuickMenu { menu: LAYERS_QUICK_MENU_ID }).expect("layers quick menu B").id();
    assert_ne!(qm_a, qm_b);
    let up_drag = h.pointer_raw(mouse, PointerPhase::Up, neutral_pt);
    let _ = h.apply_outcome(up_drag);
    assert!(h.has_surface(qm_b), "Up carrying deferred close of Color quick menu A must leave replacement Layers quick menu B open");
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close });
    let _ = h.sync();

    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([760.0, 480.0]) } });
    let _ = h.sync();
    let tool_before = h.session.state().brush.tool;
    let down_exp = h.pointer_raw(mouse, PointerPhase::Down, neutral_pt);
    let _ = h.apply_outcome(down_exp);
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close });
    let _ = h.sync();
    let up_exp = h.pointer_raw(mouse, PointerPhase::Up, neutral_pt);
    assert!(!up_exp.surfaces_dismissed.is_empty(), "expired quick menu tap stays consumed");
    let up_actions = h.apply_outcome(up_exp);
    assert!(
        up_actions.iter().all(|a| matches!(a, UiAction::CloseSurfaces { .. })),
        "expired quick menu tap picks no tool: {up_actions:?}",
    );
    assert_eq!(h.session.state().brush.tool, tool_before);

    let ts_group = h.session.state().workspace.layout.panel_group(Panel::ToolSettings).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: ts_group, collapsed: true } });
    let ts_col = h.session.state().workspace.layout.collapsed_column_for_group(ts_group).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: ts_col, auto_hide: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: ts_col, drawers: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: ts_group, panel: Panel::ToolSettings } });
    let _ = h.sync();
    let parent_col = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnDrawer { .. })).expect("parent column drawer").id();
    let neutral_close = h.pointer_raw(mouse, PointerPhase::Down, neutral_pt);
    h.session.dispatch_user_action_from_surface(UiAction::Text { action: TextAction::Fonts { beside: Some([500, 120, 120, 32]), layer: None } }, 0, Some(parent_col)).unwrap();
    let _ = h.sync();
    let child_fonts = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { picker: Some(DrawerPicker::Fonts), .. })).expect("child fonts").id();
    let _ = h.apply_outcome(neutral_close);
    assert!(h.has_surface(parent_col), "parent with live child opened after press must stay");
    assert!(h.has_surface(child_fonts), "child opened after press must stay");
    let _ = h.pointer_raw(mouse, PointerPhase::Cancel, neutral_pt);
}

#[test]
fn real_presses_action_and_surviving_surfaces() {
    let _fonts = super::lock_font_epoch();
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let touch = PointerSource::Touch { id: 1 };
    let pen = PointerSource::Pen { tool_id: 2 };
    let vp = [1600.0, 1000.0];

    let mut ph = SurfaceHarness::phone([390.0, 844.0], WorkspacePreset::Illustrator);
    ph.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "threshold".into() } });
    if ph.session.state().settings_bar.is_none() {
        ph.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
    }
    ph.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } });
    let _ = ph.sync();
    let settings_sheet = ph.surface_of(|s| matches!(s.kind, SurfaceKind::PhoneBarSheet { .. })).expect("settings sheet").id();
    let scope_btn = ph.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            ph.host.latest_layout().parts.panel(*hit),
            Some((_, PanelPart::PhoneSheetFilterAction { target: layer_ui_kit::components::header::PhoneFooterTarget::Menu(_), .. }))
        ).then_some(*r)
    }).expect("settings sheet filter footer scope button");
    let down = ph.pointer_raw(touch, PointerPhase::Down, rect_center(scope_btn));
    assert!(down.popup_changed || ph.host.active_menu_popup().is_some(), "settings footer scope button opens popup");
    let _ = ph.apply_outcome(down);
    let up = ph.pointer_raw(touch, PointerPhase::Up, rect_center(scope_btn));
    let _ = ph.apply_outcome(up);
    assert!(ph.has_surface(settings_sheet), "settings footer press keeps PhoneSettingsSheet open");
    let _ = ph.sync();
    let mut dismiss_out = crate::UiEventOutcome::default();
    ph.host.dismiss_all_popups(&mut dismiss_out);
    let _ = ph.apply_outcome(dismiss_out);
    let _ = ph.sync();
    let footer_btn = ph.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            ph.host.latest_layout().parts.panel(*hit),
            Some((_, PanelPart::PhoneSheetFilterAction {
                target: layer_ui_kit::components::header::PhoneFooterTarget::Command(_)
                    | layer_ui_kit::components::header::PhoneFooterTarget::Segment { .. },
                enabled: true,
                ..
            }))
        ).then_some(*r)
    }).expect("settings sheet filter footer action button");
    let down_c = ph.pointer_raw(touch, PointerPhase::Down, rect_center(footer_btn));
    let _ = ph.apply_outcome(down_c);
    assert!(ph.has_surface(settings_sheet), "pressing settings footer action keeps sheet on Down");
    let up_c = ph.pointer_raw(touch, PointerPhase::Up, rect_center(footer_btn));
    let footer_actions = ph.apply_outcome(up_c);
    assert!(
        footer_actions.iter().any(|a| !matches!(a, UiAction::CloseSurfaces { .. })),
        "settings footer action fires: {footer_actions:?}",
    );

    let mut h = SurfaceHarness::desktop(vp, WorkspacePreset::Illustrator);
    let sizes_group = h.session.state().workspace.layout.panel_group(Panel::Sizes).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::ShowAllControls { panel: Panel::Sizes } });
    let _ = h.sync();
    let exp_id = h.surface_of(|s| s.kind == SurfaceKind::ExpandedPanel { group: sizes_group }).expect("expanded panel").id();
    let tab_rects: Vec<Rect> = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.workspace(*hit), Some(WorkspacePart::PanelTab { group, .. }) if group == sizes_group).then_some(*r)
    }).collect();
    assert!(!tab_rects.is_empty());
    let _ = h.click(mouse, rect_center(tab_rects[0]));
    assert!(h.has_surface(exp_id), "clicking a tab keeps ExpandedPanel open");
    let exp = h.host.latest_layout().expansion.as_ref().expect("expansion").0;
    let preview = layer_ui_kit::bounds_to_rect(exp.preview).translate(exp.bounds.x, exp.bounds.y);
    let max_tab_x = tab_rects.iter().map(|r| r.max_x()).fold(preview.x, f32::max);
    let gap_pt = [(max_tab_x + preview.max_x()) * 0.5, preview.y + 8.0];
    assert!(max_tab_x + 4.0 < preview.max_x(), "expanded panel header has empty gap: {max_tab_x} vs {}", preview.max_x());
    let _ = h.click(mouse, gap_pt);
    assert!(!h.has_surface(exp_id), "clicking expanded panel header gap closes ExpandedPanel");

    let color_tile = h.session.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles().iter()
        .find(|t| t.control == ToolbarControl::Color).unwrap().id;
    let eraser_tile = h.session.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles().iter()
        .find(|t| t.control == ToolbarControl::Command { command: CommandId::Eraser }).unwrap().id;
    h.dispatch(UiAction::ActivateTile { panel: Panel::Toolbar, tile: color_tile });
    let _ = h.sync();
    let drawer_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).expect("color drawer").id();
    let anchor = h.session.state().customization.drawer.as_ref().unwrap().anchor;
    let presented = h.host.latest_layout().drawers.iter().find(|d| d.anchor == anchor).expect("presented color drawer");
    let conn = presented.outline().1.expect("6px non-flush joint");
    let joint_pt = rect_center(layer_ui_kit::bounds_to_rect(conn));
    let built = h.frame();
    assert!(built.scene.hit_regions.opaque_at(joint_pt) && built.scene.hit_regions.opaque_at_for(joint_pt, true));
    for src in [mouse, touch, pen] {
        let (winner, surface) = {
            let mut sc = Vec::new();
            let layout = h.host.latest_layout();
            layout.scroll_hit_offsets(None, None, &mut sc);
            let p = layout.hits.resolve_press(joint_pt, &sc, Some(src));
            (p.hit().map(|(h, r)| (h.owner, r)), p.surface())
        };
        let down = h.pointer_raw(src, PointerPhase::Down, joint_pt);
        assert!(down.consumed, "{src:?}: joint absorbs press (conn={conn:?} winner={winner:?} surface={surface:?})");
        let d_acts = h.apply_outcome(down);
        let up = h.pointer_raw(src, PointerPhase::Up, joint_pt);
        let u_acts = h.apply_outcome(up);
        assert!(
            h.has_surface(drawer_id),
            "{src:?}: joint keeps drawer open (conn={conn:?} winner={winner:?} surface={surface:?} d_acts={d_acts:?} u_acts={u_acts:?})",
        );
    }
    let opener_pt = rect_center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.panel(*hit), Some((Panel::Toolbar, PanelPart::ToolbarTile { tile_id, .. })) if tile_id == color_tile).then_some(*r)
    }).expect("color opener tile"));
    let down_op = h.pointer_raw(mouse, PointerPhase::Down, opener_pt);
    let _ = h.apply_outcome(down_op);
    assert!(h.has_surface(drawer_id), "opener Down keeps drawer");
    let up_op = h.pointer_raw(mouse, PointerPhase::Up, opener_pt);
    let _ = h.apply_outcome(up_op);
    assert!(!h.has_surface(drawer_id), "opener Up toggles drawer closed once");

    h.dispatch(UiAction::ActivateTile { panel: Panel::Toolbar, tile: color_tile });
    let _ = h.sync();
    let drawer_id2 = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).expect("reopened color drawer").id();
    let tool_before = h.session.state().brush.tool;
    let eraser_pt = rect_center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.panel(*hit), Some((Panel::Toolbar, PanelPart::ToolbarTile { tile_id, .. })) if tile_id == eraser_tile).then_some(*r)
    }).expect("eraser tile beside joint"));
    let _ = h.click(mouse, eraser_pt);
    assert!(!h.has_surface(drawer_id2), "neutral tile beside joint closes drawer");
    assert_ne!(h.session.state().brush.tool, tool_before, "neutral tile beside joint activates its tool");

    let mut painter = SurfaceHarness::desktop(vp, WorkspacePreset::Painter);
    let header_color = painter.session.state().workspace.layout.header.zones.iter().flatten()
        .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Color }).unwrap().id;
    painter.dispatch(UiAction::ActivateHeaderItem { id: header_color });
    let _ = painter.sync();
    let hdr_drawer = painter.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).expect("header color drawer").id();
    let hdr_pt = rect_center(painter.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(painter.host.latest_layout().parts.header(*hit), Some(HeaderPart::Item { id, .. }) if id == header_color).then_some(*r)
    }).expect("flush header color opener"));
    let down_h = painter.pointer_raw(mouse, PointerPhase::Down, hdr_pt);
    let _ = painter.apply_outcome(down_h);
    assert!(painter.has_surface(hdr_drawer), "flush header opener Down keeps drawer");
    let up_h = painter.pointer_raw(mouse, PointerPhase::Up, hdr_pt);
    let _ = painter.apply_outcome(up_h);
    assert!(!painter.has_surface(hdr_drawer), "flush header opener Up toggles drawer closed");

    let layers_group = h.session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: layers_group, collapsed: true } });
    let col = h.session.state().workspace.layout.collapsed_column_for_group(layers_group).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: col, drawers: false } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: col, auto_hide: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: layers_group, panel: Panel::Layers } });
    let built_bridge = h.sync();
    let stack_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnStack { open_column, .. } if open_column == col)).expect("auto-hide stack").id();
    let bridge = h.host.latest_layout().bridges.iter().find(|b| b.column == col).expect("column bridge").clone();
    let strip_rect = layer_ui_kit::bounds_to_rect(h.host.latest_layout().resolved.as_ref().unwrap().collapsed.iter().find(|c| c.id == col).unwrap().bounds);
    let open_group_rect = layer_ui_kit::bounds_to_rect(h.host.latest_layout().resolved.as_ref().unwrap().groups.iter().find(|g| g.id == layers_group).unwrap().bounds);
    let gap_x = if strip_rect.x >= open_group_rect.max_x() {
        (open_group_rect.max_x() + strip_rect.x) * 0.5
    } else {
        (strip_rect.max_x() + open_group_rect.x) * 0.5
    };
    let waist_pt = [gap_x, bridge.bounds.y + bridge.bounds.height * 0.5];
    assert!(built_bridge.scene.hit_regions.opaque_at(waist_pt), "painted bridge waist is opaque");
    let mut bridge_scrolls = Vec::new();
    h.host.latest_layout().scroll_hit_offsets(None, None, &mut bridge_scrolls);
    let waist_press = h.host.latest_layout().hits.resolve_press(waist_pt, &bridge_scrolls, Some(mouse));
    assert_eq!(waist_press.surface(), Some(stack_id), "bridge waist belongs to ColumnStack");
    let _ = h.click(mouse, waist_pt);
    assert!(h.has_surface(stack_id), "pressing bridge waist keeps ColumnStack open");
    let notch_pt = [[gap_x, bridge.bounds.y + 0.5], [gap_x, bridge.bounds.max_y() - 0.5]]
        .into_iter()
        .find(|&pt| !built_bridge.scene.hit_regions.opaque_at(pt))
        .unwrap_or_else(|| panic!("expected transparent concave notch in bridge {:?}", bridge.bounds));
    let notch_press = h.host.latest_layout().hits.resolve_press(notch_pt, &bridge_scrolls, Some(mouse));
    assert_eq!(notch_press.surface(), None, "transparent bridge notch at {notch_pt:?} is outside bridge contour ({:?})", bridge.bounds);
    assert!(!built_bridge.scene.hit_regions.opaque_at(notch_pt), "transparent bridge notch falls through to canvas");
    let _ = h.dismiss_canvas();
    assert!(!h.has_surface(stack_id), "canvas press through bridge notch closes auto-hide ColumnStack");
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: layers_group, collapsed: false } });
    let _ = h.sync();

    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([760.0, 480.0]) } });
    let _ = h.sync();
    let qm_id = h.surface_of(|s| s.kind == SurfaceKind::QuickMenu { menu: STARTER_QUICK_MENU_ID }).expect("essentials quick menu").id();
    let qm_layers_rect = h.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
        matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), _))
            .then(|| h.host.latest_layout().parts.panel(*hit))
            .flatten()
            .filter(|(_, p)| matches!(p, PanelPart::ToolbarTile { control: ToolbarControl::Panel { panel: Panel::Layers }, .. }))
            .map(|_| *r)
    }).expect("Layers tile inside Essentials quick menu");
    let _ = h.click(mouse, rect_center(qm_layers_rect));
    let qm_child = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).expect("child Layers drawer beside Essentials").id();
    assert_eq!(h.surface_of(|s| s.id() == qm_child).unwrap().parent(), Some(qm_id));
    assert!(h.has_surface(qm_id));
    let child_blend = h.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
        matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(d), Panel::Layers) if *d != DrawerId::QuickMenu)
            .then(|| h.host.latest_layout().parts.panel(*hit))
            .flatten()
            .filter(|(_, p)| matches!(p, PanelPart::LayerBlendButton { .. }))
            .map(|_| *r)
    }).expect("Layers child drawer body control");
    let child_down = h.pointer_raw(mouse, PointerPhase::Down, rect_center(child_blend));
    let _ = h.apply_outcome(child_down);
    assert!(h.has_surface(qm_child) && h.has_surface(qm_id), "pressing inside Layers child drawer keeps both child and Essentials open");
    let mut pop = crate::UiEventOutcome::default();
    h.host.dismiss_all_popups(&mut pop);
    let _ = h.apply_outcome(pop);
    let _ = h.sync();
    let down_child = h.pointer_raw(mouse, PointerPhase::Down, rect_center(qm_layers_rect));
    let _ = h.apply_outcome(down_child);
    assert!(h.has_surface(qm_child) && h.has_surface(qm_id), "child opener Down keeps Layers drawer and Essentials");
    let up_child = h.pointer_raw(mouse, PointerPhase::Up, rect_center(qm_layers_rect));
    let _ = h.apply_outcome(up_child);
    assert!(!h.has_surface(qm_child) && h.has_surface(qm_id), "child opener Up toggles Layers drawer closed once while Essentials stays");
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close });
    let _ = h.sync();

    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: COLOR_QUICK_MENU_ID, tab: None, origin: Some([760.0, 480.0]) } });
    let _ = h.sync();
    let color_qm_id = h.surface_of(|s| s.kind == SurfaceKind::QuickMenu { menu: COLOR_QUICK_MENU_ID }).expect("Color quick menu").id();
    let wheel = h.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
        if !matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::Color)) {
            return None;
        }
        match h.host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::ColorWheelStage { wheel, .. })) => Some(wheel.translate(r.x, r.y)),
            _ => None,
        }
    }).expect("Color quick menu wheel");
    let color_before = h.session.state().colors.foreground;
    let _ = h.click(mouse, [wheel.x + wheel.width * 0.5 + 14.0, wheel.y + wheel.height * 0.5 - 10.0]);
    assert!(h.has_surface(color_qm_id), "clicking inside Color quick menu keeps it open");
    assert_ne!(h.session.state().colors.foreground, color_before, "clicking Color quick menu wheel updates color");
    let _ = h.dismiss_canvas();
    assert!(!h.has_surface(color_qm_id), "canvas press closes Color quick menu");

    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: LAYERS_QUICK_MENU_ID, tab: None, origin: Some([760.0, 480.0]) } });
    let _ = h.sync();
    let layers_qm_id = h.surface_of(|s| s.kind == SurfaceKind::QuickMenu { menu: LAYERS_QUICK_MENU_ID }).expect("Layers quick menu").id();
    let qm_layer_add = h.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
        if !matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::Layers)) {
            return None;
        }
        let (_, part) = h.host.latest_layout().parts.panel(*hit)?;
        let action = part.button_action()?;
        let inner = match action { UiAction::Control { input } => input.inner_action().unwrap_or(action), a => a.unscoped() };
        matches!(inner, UiAction::Invoke { command: CommandId::AddLayer } | UiAction::Layer { action: layer_ui::LayerAction::New { .. } }).then_some(*r)
    }).expect("Add Layer inside Layers quick menu");
    let layers_before = h.session.state().layers.len();
    let _ = h.click(mouse, rect_center(qm_layer_add));
    assert!(h.session.state().layers.len() > layers_before, "Layers quick menu Add Layer acts");
    assert!(h.has_surface(layers_qm_id), "clicking inside Layers quick menu keeps it open");
    let _ = h.dismiss_canvas();
    assert!(!h.has_surface(layers_qm_id), "canvas press closes Layers quick menu");

    let find_font_button = |h: &SurfaceHarness, in_quick_menu: bool| -> [f32; 2] {
        rect_center(h.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
            let slot_ok = if in_quick_menu {
                matches!(owner, ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), Panel::ToolSettings))
            } else {
                matches!(owner, ComponentKey::Panel(PanelSlot::Group(_) | PanelSlot::Drawer(_), Panel::ToolSettings))
            };
            if !slot_ok { return None; }
            let (_, part) = h.host.latest_layout().parts.panel(*hit)?;
            let action = part.button_action()?;
            let inner = match action { UiAction::Control { input } => input.inner_action().unwrap_or(action), a => a.unscoped() };
            matches!(inner, UiAction::Text { action: TextAction::Fonts { .. } }).then_some(*r)
        }).expect("font name button in ToolSettings"))
    };

    h.dispatch(UiAction::Text { action: TextAction::New });
    h.dispatch(UiAction::Text { action: TextAction::Paste { text: "Boom".into() } });
    let _ = h.sync();
    let font_pt = find_font_button(&h, false);
    let _ = h.click(mouse, font_pt);
    let fonts_1 = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { picker: Some(DrawerPicker::Fonts), .. })).expect("fonts opens on first press while typing").id();
    let down_f2 = h.pointer_raw(mouse, PointerPhase::Down, font_pt);
    let _ = h.apply_outcome(down_f2);
    assert!(h.has_surface(fonts_1), "second press Down on font name while typing keeps Fonts open");
    let up_f2 = h.pointer_raw(mouse, PointerPhase::Up, font_pt);
    let _ = h.apply_outcome(up_f2);
    assert!(!h.has_surface(fonts_1), "second press Up on font name while typing toggles Fonts closed");

    let ts_group = h.session.state().workspace.layout.panel_group(Panel::ToolSettings).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: ts_group, collapsed: true } });
    let ts_col = h.session.state().workspace.layout.collapsed_column_for_group(ts_group).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: ts_col, auto_hide: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: ts_col, drawers: false } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: ts_group, panel: Panel::ToolSettings } });
    let _ = h.sync();
    let col_stack = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnStack { open_column, .. } if open_column == ts_col)).expect("auto-hide ToolSettings stack").id();
    let col_font_pt = find_font_button(&h, false);
    let _ = h.click(mouse, col_font_pt);
    let col_fonts = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { picker: Some(DrawerPicker::Fonts), .. })).expect("fonts opens from auto-hide column").id();
    assert_eq!(h.surface_of(|s| s.id() == col_fonts).unwrap().parent(), Some(col_stack));
    let _ = h.click(mouse, col_font_pt);
    assert!(!h.has_surface(col_fonts) && h.has_surface(col_stack), "second font press closes Fonts and keeps auto-hide column open");
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: ts_group, collapsed: false } });
    let _ = h.sync();

    let menu = h.session.state().settings.effective_quick_menus()[0].id;
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::AddTab { menu, tab: QuickMenuNewTab::Panel { panel: Panel::ToolSettings } } });
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu, tab: None, origin: Some([220.0, 200.0]) } });
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu, panel: Panel::ToolSettings, top_left: None } });
    let _ = h.sync();
    let qm_ts = h.surface_of(|s| matches!(s.kind, SurfaceKind::QuickMenu { .. })).expect("quick menu with ToolSettings").id();
    let qm_font_pt = find_font_button(&h, true);
    let _ = h.click(mouse, qm_font_pt);
    let qm_fonts = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { picker: Some(DrawerPicker::Fonts), .. })).expect("fonts opens from quick menu tab").id();
    assert_eq!(h.surface_of(|s| s.id() == qm_fonts).unwrap().parent(), Some(qm_ts));
    let font_row = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            h.host.latest_layout().parts.form_part(*hit),
            Some(layer_ui_kit::components::form::FormPart {
                item: crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Library(crate::brush_library::LibraryItem::FontRow(_))),
                target: layer_ui_kit::components::form::FormTarget::Activate,
            })
        ).then_some(*r)
    }).expect("font row in Fonts drawer");
    let _ = h.click(mouse, rect_center(font_row));
    assert!(h.has_surface(qm_fonts) && h.has_surface(qm_ts), "picking a font in Fonts keeps both Fonts and Quick Menu open");
    let _ = h.click(mouse, qm_font_pt);
    assert!(
        !h.has_surface(qm_fonts) && h.has_surface(qm_ts),
        "second font press closes Fonts and keeps quick menu open: open={:?}",
        h.session.open_surfaces(),
    );
}

#[test]
fn quick_menu_pick_at_pen_skips_mouse_only_overlay() {
    let _fonts = super::lock_font_epoch();
    let mut h = SurfaceHarness::desktop([1600.0, 1000.0], WorkspacePreset::Illustrator);
    h.dispatch(UiAction::QuickMenu {
        action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([720.0, 440.0]) },
    });
    let _ = h.sync();

    let mouse = Some(PointerSource::Mouse { button: MouseButton::Primary });
    let pen = Some(PointerSource::Pen { tool_id: 0 });
    let (tile_rect, mount) = h.host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
        let ComponentKey::Panel(PanelSlot::Drawer(DrawerId::QuickMenu), _) = owner else { return None };
        matches!(h.host.latest_layout().parts.panel(*hit), Some((_, PanelPart::ToolbarTile { .. })))
            .then_some((*r, hit.mount))
            .filter(|(r, _)| h.host.quick_menu_pick_at(rect_center(*r), mouse).is_some())
    }).expect("pickable quick menu tile");
    let center = rect_center(tile_rect);

    let hits = Arc::make_mut(&mut h.host.latest_layout_mut().hits);
    let overlay = hits.push(tile_rect, true, None, ComponentKey::Workspace, ctk::LocalHit::probe(mount, 0));
    hits.set_pointer_filter(overlay, ctk_scene::HitPointerFilter::MouseOnly);

    assert_eq!(h.host.quick_menu_pick_at(center, mouse), None);
    assert!(h.host.quick_menu_pick_at(center, pen).is_some());
}

#[test]
fn every_declared_surface_kind_binds_its_body_in_built_scene() {
    let _fonts = super::lock_font_epoch();
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let assert_body_wins = |host: &WorkspaceHost, built: &crate::BuiltScene, id: SurfaceId, label: &str| {
        let layout = host.latest_layout();
        let mut scrolls = Vec::new();
        layout.scroll_hit_offsets(None, None, &mut scrolls);
        let body_pt = built.scene.hit_regions.0.iter().enumerate().rev().find_map(|(i, r)| {
            if r.surface != Some(id) { return None; }
            let vis = built.scene.hit_regions.visible_part(i);
            if vis.width < 2.0 || vis.height < 2.0 { return None; }
            let pt = rect_center(vis);
            built.scene.hit_regions.opaque_hit_for(pt, ctk_scene::HitPointerKind::Mouse)
                .is_some_and(|hit| hit.surface == Some(id))
                .then_some(pt)
        }).unwrap_or_else(|| panic!("{label}: no interior body point won {id:?} in opaque_hit_for"));
        assert_eq!(
            layout.hits.resolve_press(body_pt, &scrolls, Some(mouse)).surface(),
            Some(id),
            "{label}: press inside body at {body_pt:?} must win {id:?}",
        );
    };

    let mut h = SurfaceHarness::desktop([1600.0, 1000.0], WorkspacePreset::Illustrator);
    let tile = h.session.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles().iter()
        .find(|t| t.control == ToolbarControl::Color).unwrap().id;
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleToolDrawer { anchor: layer_ui::TileAnchor { panel: Panel::Toolbar, tile } } });
    let built = h.sync();
    let drawer_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).unwrap().id();
    assert_body_wins(&h.host, &built, drawer_id, "Drawer");
    let drawer_pt = rect_center(built.scene.hit_regions.surface_bounds(drawer_id).unwrap());
    let _ = h.host.dismiss_surfaces(&[drawer_id], h.now);
    assert!(h.host.pointer_hits_chrome(drawer_pt, Some(mouse)), "ordinary drawer keeps hits until scene replacement");
    h.dispatch(UiAction::CloseSurfaces { ids: vec![drawer_id] });

    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([760.0, 440.0]) } });
    let built = h.sync();
    let qm_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::QuickMenu { .. })).unwrap().id();
    assert_body_wins(&h.host, &built, qm_id, "QuickMenu");
    h.dispatch(UiAction::CloseSurfaces { ids: vec![qm_id] });

    let group = h.session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::ShowAllControls { panel: Panel::Layers } });
    let built = h.sync();
    let exp_id = h.surface_of(|s| s.kind == SurfaceKind::ExpandedPanel { group }).unwrap().id();
    assert_body_wins(&h.host, &built, exp_id, "ExpandedPanel");
    h.dispatch(UiAction::Customize { action: CustomizationAction::CloseExpanded });

    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: true } });
    let _ = h.sync();
    let col = h.session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: col, auto_hide: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: col, drawers: false } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group, panel: Panel::Layers } });
    let built = h.sync();
    let stack_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnStack { open_column, .. } if open_column == col)).unwrap().id();
    assert_body_wins(&h.host, &built, stack_id, "ColumnStack");
    h.dispatch(UiAction::CloseSurfaces { ids: vec![stack_id] });

    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: col, drawers: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group, panel: Panel::Layers } });
    let built = h.sync();
    let col_drawer_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnDrawer { column, .. } if column == col)).unwrap().id();
    assert_body_wins(&h.host, &built, col_drawer_id, "ColumnDrawer");
    h.dispatch(UiAction::CloseSurfaces { ids: vec![col_drawer_id] });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: false } });

    h.dispatch(UiAction::Invoke { command: CommandId::ZenMode });
    let _ = h.sync();
    h.now += 16 * MS;
    let _ = h.session.input(layer_ui::UiInput::Pointer {
        id: 1, phase: ContactPhase::Down, kind: layer_ui::PointerKind::Touch,
        button: layer_ui::PointerButton::Primary, position: [4.0, 500.0], time_ns: h.now,
    }).unwrap();
    let _ = h.session.input(layer_ui::UiInput::Pointer {
        id: 1, phase: ContactPhase::Move, kind: layer_ui::PointerKind::Touch,
        button: layer_ui::PointerButton::Primary, position: [90.0, 500.0], time_ns: h.now + 10 * MS,
    }).unwrap();
    let _ = h.session.input(layer_ui::UiInput::Pointer {
        id: 1, phase: ContactPhase::Up, kind: layer_ui::PointerKind::Touch,
        button: layer_ui::PointerButton::Primary, position: [90.0, 500.0], time_ns: h.now + 20 * MS,
    }).unwrap();
    let built = h.sync();
    let zen_id = h.surface_of(|s| s.kind == SurfaceKind::ZenPeek { edge: Edge::Left }).unwrap().id();
    assert_body_wins(&h.host, &built, zen_id, "ZenPeek");
    h.dispatch(UiAction::Invoke { command: CommandId::ZenMode });
    let _ = h.sync();

    let bubble_card = h.place_bubble(ToolbarControl::Panel { panel: Panel::Layers }, [700.0, 320.0]);
    h.dispatch(UiAction::Bubble { action: BubbleAction::Close { id: bubble_card } });
    h.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id: bubble_card, position: [0.0, 0.0] } });
    let built = h.sync();
    let card_id = h.surface_of(|s| s.kind == SurfaceKind::BubblePart { bubble: bubble_card, part: BubbleSurfacePart::Card }).unwrap().id();
    assert_body_wins(&h.host, &built, card_id, "BubblePart::Card");
    h.dispatch(UiAction::Bubble { action: BubbleAction::PutBack { id: bubble_card } });

    let bubble_chooser = h.place_bubble(ToolbarControl::ToolSlot { slot: ToolSlotId::Drawing }, [820.0, 320.0]);
    for _ in 0..4 {
        if h.surface_of(|s| s.kind == SurfaceKind::BubblePart { bubble: bubble_chooser, part: BubbleSurfacePart::Chooser }).is_some() { break; }
        h.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id: bubble_chooser, position: [0.0, 0.0] } });
    }
    let built = h.sync();
    let chooser_id = h.surface_of(|s| s.kind == SurfaceKind::BubblePart { bubble: bubble_chooser, part: BubbleSurfacePart::Chooser }).unwrap().id();
    assert_body_wins(&h.host, &built, chooser_id, "BubblePart::Chooser");
    h.dispatch(UiAction::Bubble { action: BubbleAction::PutBack { id: bubble_chooser } });

    let bubble_pill = h.place_bubble(ToolbarControl::Color, [700.0, 420.0]);
    let opts = BubbleOptions { palette: true, ..h.session.bubbles().into_iter().find(|b| b.id == bubble_pill).unwrap().options };
    h.dispatch(UiAction::Bubble { action: BubbleAction::SetOptions { id: bubble_pill, options: opts } });
    let _ = h.sync();
    let palette_bead = h.snap.bubbles.iter().find(|b| b.view.id == bubble_pill).unwrap()
        .view.beads.iter().find(|b| b.placement.bead == layer_ui::Bead::Palettes).unwrap().placement.center;
    h.dispatch(UiAction::Bubble { action: BubbleAction::Beads { id: bubble_pill, phase: ContactPhase::Down, position: palette_bead } });
    h.dispatch(UiAction::Bubble { action: BubbleAction::Beads { id: bubble_pill, phase: ContactPhase::Up, position: palette_bead } });
    let built = h.sync();
    let pill_id = h.surface_of(|s| s.kind == SurfaceKind::BubblePart { bubble: bubble_pill, part: BubbleSurfacePart::Pill }).unwrap().id();
    assert_body_wins(&h.host, &built, pill_id, "BubblePart::Pill");
    h.dispatch(UiAction::Bubble { action: BubbleAction::PutBack { id: bubble_pill } });

    let readout = h.host.target_rect(crate::TargetQuery::CanvasViewInfo).unwrap();
    let _ = h.click(mouse, rect_center(readout));
    let built = h.sync();
    let zoom_id = built.scene.hit_regions.popover().expect("Zoom popover").id;
    assert_body_wins(&h.host, &built, zoom_id, "Zoom popover");
    let zoom_pt = rect_center(built.scene.hit_regions.surface_bounds(zoom_id).unwrap());
    let _ = h.host.dismiss_surfaces(&[zoom_id], h.now);
    assert!(h.host.pointer_hits_chrome(zoom_pt, Some(mouse)), "full hit walk keeps retired Zoom region until next scene");
    let rebuilt = h.sync();
    assert!(rebuilt.scene.hit_regions.popover().is_none(), "Zoom popover disappears on rebuilt scene");

    let mut ph = SurfaceHarness::phone([390.0, 844.0], WorkspacePreset::Illustrator);
    ph.dispatch(UiAction::Phone { action: PhoneAction::Menu });
    let built = ph.sync();
    let phone_menu_id = ph.surface_of(|s| s.kind == SurfaceKind::PhoneMenu).unwrap().id();
    assert_body_wins(&ph.host, &built, phone_menu_id, "PhoneMenu");
    ph.dispatch(UiAction::CloseSurfaces { ids: vec![phone_menu_id] });

    ph.dispatch(UiAction::Phone { action: PhoneAction::SettingsBar { context: None, sheet: None } });
    let built = ph.sync();
    let bar_sheet_id = ph.surface_of(|s| matches!(s.kind, SurfaceKind::PhoneBarSheet { .. })).unwrap().id();
    assert_body_wins(&ph.host, &built, bar_sheet_id, "PhoneBarSheet");
    ph.dispatch(UiAction::CloseSurfaces { ids: vec![bar_sheet_id] });

    ph.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } });
    let built = ph.sync();
    let phone_drawer_id = ph.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).unwrap().id();
    assert_body_wins(&ph.host, &built, phone_drawer_id, "PhoneDrawer");
}

#[test]
fn auto_hide_column_closes_when_title_bar_editor_done_is_clicked() {
    let mut h = SurfaceHarness::desktop([1600.0, 1000.0], WorkspacePreset::Illustrator);
    let group = h.session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: true } });
    let _ = h.sync();
    let col = h.session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: col, auto_hide: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: col, drawers: false } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group, panel: Panel::Layers } });
    let _ = h.sync();
    assert!(h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnStack { open_column, .. } if open_column == col)).is_some());

    h.dispatch(layer_ui::HeaderAction::Edit { editing: true }.action());
    let _ = h.sync();
    let done = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.header(*hit), Some(HeaderPart::EditorDone)).then_some(*r)
    }).expect("title bar editor Done button");
    let _ = h.click(PointerSource::Mouse { button: MouseButton::Primary }, rect_center(done));
    let _ = h.sync();
    assert!(!h.snap.customization.header_editing, "Done closes title bar editor");
    assert!(
        h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnStack { open_column, .. } if open_column == col)).is_none(),
        "clicking Done on title bar editor also closes the auto-hide column as on main",
    );
}

#[test]
fn first_frame_outside_press_closes_auto_hide_column_chooser_and_phone_sheet() {
    use ctk_runtime::router::{InputRouter, InputTimestamp, RouterAction, RouterInput, TouchInput};
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};

    struct NoopWake;
    impl ctk_runtime::platform::LoopWaker for NoopWake { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }

    let route_mouse_click = |regions: ctk_scene::HitTestRegions, pos: [f32; 2], t: u64| {
        let shared = Arc::new(RuntimeCore::default());
        shared.ui.publish_presented_hits(1, regions);
        let (ui_tx, ui_rx) = std::sync::mpsc::channel();
        let mut router = InputRouter::new(
            Arc::clone(&shared),
            CompSender::new(std::sync::mpsc::channel().0, Arc::new(NoopWake)),
            ShellUiSender::from_channel(ui_tx),
        );
        let mods = ctk::KeyModifiers::default();
        let mut actions = Vec::new();
        router.handle(RouterInput::PointerEnter { position_logical: pos, scale: 1.0, modifiers: mods, time: InputTimestamp::same(t) }, |a| actions.push(a));
        router.handle(RouterInput::PointerButton { button: MouseButton::Primary, pressed: true, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(t + 1) }, |a| actions.push(a));
        router.handle(RouterInput::PointerButton { button: MouseButton::Primary, pressed: false, scale: 1.0, modifiers: mods, press_grant: None, time: InputTimestamp::same(t + 2) }, |a| actions.push(a));
        (actions, ui_rx.try_iter().collect::<Vec<_>>())
    };

    let mut h = SurfaceHarness::desktop([1600.0, 1000.0], WorkspacePreset::Illustrator);
    h.host.set_reduced_motion(false);
    let group = h.session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: true } });
    h.now += 500 * MS;
    let _ = h.sync();
    let col = h.session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: col, auto_hide: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: col, drawers: false } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group, panel: Panel::Layers } });
    h.publish();
    let col_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnStack { open_column, .. } if open_column == col)).unwrap().id();
    let first_col = h.host.build_scene(h.viewport, 1.0, Some(true), h.now);
    let (actions, msgs) = route_mouse_click(first_col.scene.hit_regions, [600.0, 500.0], h.now);
    assert!(!actions.iter().any(|a| matches!(a, RouterAction::ContentPointer { .. })), "first-frame auto-hide column consumes outside canvas press");
    let dismissed: Vec<SurfaceId> = msgs.iter().filter_map(|m| match m { ShellUiMsg::SurfacesDismissed { ids, .. } => Some(ids.iter().copied()), _ => None }).flatten().collect();
    assert!(dismissed.contains(&col_id), "first-frame outside press dismisses auto-hide column: {dismissed:?}");
    h.dispatch(UiAction::CloseSurfaces { ids: dismissed });
    assert!(h.session.open_surfaces().iter().all(|s| s.id() != col_id));
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: false } });
    h.now += 500 * MS;
    let _ = h.sync();

    let bubble = h.place_bubble(ToolbarControl::ToolSlot { slot: ToolSlotId::Drawing }, [820.0, 320.0]);
    for _ in 0..4 {
        if h.surface_of(|s| s.kind == SurfaceKind::BubblePart { bubble, part: BubbleSurfacePart::Chooser }).is_some() { break; }
        h.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id: bubble, position: [0.0, 0.0] } });
    }
    h.publish();
    let chooser_id = h.surface_of(|s| s.kind == SurfaceKind::BubblePart { bubble, part: BubbleSurfacePart::Chooser }).unwrap().id();
    let first_chooser = h.host.build_scene(h.viewport, 1.0, Some(true), h.now);
    let (actions, msgs) = route_mouse_click(first_chooser.scene.hit_regions, [520.0, 520.0], h.now);
    let closed_from_canvas: Vec<SurfaceId> = actions.iter().filter_map(|a| match a {
        RouterAction::ContentPointer { dismiss_surfaces, .. } => Some(dismiss_surfaces.iter().copied()),
        _ => None,
    }).flatten().chain(msgs.iter().filter_map(|m| match m {
        ShellUiMsg::SurfacesDismissed { ids, .. } => Some(ids.iter().copied()),
        _ => None,
    }).flatten()).collect();
    assert!(closed_from_canvas.contains(&chooser_id), "first-frame outside press closes zero-size chooser: {closed_from_canvas:?}");
    h.dispatch(UiAction::CloseSurfaces { ids: closed_from_canvas });
    assert!(h.session.open_surfaces().iter().all(|s| s.id() != chooser_id));
    h.dispatch(UiAction::Bubble { action: BubbleAction::PutBack { id: bubble } });

    let mut ph = SurfaceHarness::phone([390.0, 844.0], WorkspacePreset::Illustrator);
    ph.host.set_reduced_motion(false);
    let _ = ph.sync();
    ph.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } });
    ph.publish();
    let sheet_id = ph.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).unwrap().id();
    let first_sheet = ph.host.build_scene(ph.viewport, 1.0, Some(true), ph.now);
    let shared = Arc::new(RuntimeCore::default());
    shared.ui.publish_presented_hits(1, first_sheet.scene.hit_regions);
    let (ui_tx, ui_rx) = std::sync::mpsc::channel();
    let mut router = InputRouter::new(
        Arc::clone(&shared),
        CompSender::new(std::sync::mpsc::channel().0, Arc::new(NoopWake)),
        ShellUiSender::from_channel(ui_tx),
    );
    let mut touch_actions = Vec::new();
    let canvas_pt = [195.0, 200.0];
    for (phase, at) in [(PointerPhase::Down, ph.now), (PointerPhase::Up, ph.now + 10 * MS)] {
        router.handle(RouterInput::Touch {
            scale: 1.0,
            contacts: vec![TouchInput {
                slot: 1, phase, position_logical: Some(canvas_pt), press_grant: None, time: InputTimestamp::same(at),
            }],
        }, |a| touch_actions.push(a));
    }
    assert!(!touch_actions.iter().any(|a| matches!(a, RouterAction::ContentTouch { .. })), "first-frame phone sheet consumes outside finger tap");
    let dismissed: Vec<SurfaceId> = ui_rx.try_iter().filter_map(|m| match m {
        ShellUiMsg::SurfacesDismissed { ids, .. } => Some(ids.to_vec()),
        _ => None,
    }).flatten().collect();
    assert!(dismissed.contains(&sheet_id), "first-frame outside finger tap closes phone sheet: {dismissed:?}");
    ph.dispatch(UiAction::CloseSurfaces { ids: dismissed });
    assert!(ph.session.open_surfaces().iter().all(|s| s.id() != sheet_id));
}

#[test]
fn pen_dynamics_opened_in_drawer_protects_drawer_before_next_build_and_clears_on_toggle() {
    use crate::tests::OutcomeActions;
    use ctk::{MouseButton, PointerEvent, PointerPhase};
    use ctk_runtime::router::{InputRouter, InputTimestamp, RouterInput, TouchInput};
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};
    use layer_ui::CustomizationAction;
    use std::sync::Arc;

    struct NoopWake;
    impl ctk_runtime::platform::LoopWaker for NoopWake { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }

    let mut h = SurfaceHarness::desktop([1440.0, 900.0], WorkspacePreset::Illustrator);
    h.host.set_accessibility_active(true);
    let ts_group = h.session.state().workspace.layout.panel_group(Panel::ToolSettings).expect("ToolSettings group");
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: ts_group, collapsed: true } });
    let ts_col = h.session.state().workspace.layout.collapsed_column_for_group(ts_group).expect("ToolSettings collapsed column");
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: ts_col, drawers: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: ts_col, auto_hide: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: ts_group, panel: Panel::ToolSettings } });
    let built = h.sync();

    let drawer_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnDrawer { column, group, .. } if column == ts_col && group == ts_group))
        .expect("open ToolSettings drawer")
        .id();
    let opener = h.host.build_accessibility_tree().nodes.iter().find_map(|(_, node)| {
        node.author_id().is_some_and(|id| id.starts_with("tool-setting-inputs-")).then(|| {
            let b = node.bounds().expect("pen dynamics opener bounds");
            [(b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5]
        })
    }).expect("Pen Dynamics opener inside ToolSettings drawer");
    let canvas_pt = [620.0, 460.0];
    assert!(built.scene.hit_regions.opaque_hit_for(canvas_pt, ctk_scene::HitPointerKind::Touch).is_none());

    let shared = Arc::new(RuntimeCore::default());
    shared.ui.publish_presented_hits(1, built.scene.hit_regions);
    let (ui_tx, ui_rx) = std::sync::mpsc::channel();
    let mut router = InputRouter::new(
        Arc::clone(&shared),
        CompSender::new(std::sync::mpsc::channel().0, Arc::new(NoopWake)),
        ShellUiSender::from_channel(ui_tx),
    );

    let t0 = h.now;
    router.handle(RouterInput::Touch {
        scale: 1.0,
        contacts: vec![TouchInput {
            slot: 1, phase: PointerPhase::Down, position_logical: Some(canvas_pt),
            press_grant: None, time: InputTimestamp::same(t0),
        }],
    }, |_| {});
    assert!(ui_rx.try_iter().next().is_none(), "touch Down waits for lift on desktop drawer");

    let _ = h.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, opener, h.viewport, t0 + 10 * MS));
    let _ = h.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, opener, h.viewport, t0 + 20 * MS));
    assert!(h.host.popup_open(), "Pen Dynamics is live immediately before next build");
    let live_dyn = h.host.live_surfaces().into_iter()
        .find(|s| s.id.owner == ctk_scene::SurfaceOwner::Popover)
        .expect("Pen Dynamics entry present in live_surfaces before build");
    assert_eq!(live_dyn.parent, Some(drawer_id), "Pen Dynamics records its ToolSettings drawer opener");

    router.handle(RouterInput::Touch {
        scale: 1.0,
        contacts: vec![TouchInput {
            slot: 1, phase: PointerPhase::Up, position_logical: Some(canvas_pt),
            press_grant: None, time: InputTimestamp::same(t0 + 40 * MS),
        }],
    }, |_| {});
    let requested: Vec<SurfaceId> = ui_rx.try_iter().filter_map(|m| match m {
        ShellUiMsg::SurfacesDismissed { ids, .. } => Some(ids.to_vec()),
        _ => None,
    }).flatten().collect();
    assert!(requested.contains(&drawer_id), "router sends pending drawer close on finger lift");

    let dismiss_out = h.host.dismiss_surfaces(&requested, t0 + 40 * MS);
    let closed_actions: Vec<_> = dismiss_out.ui_actions().cloned().collect();
    assert!(closed_actions.is_empty(), "live Pen Dynamics protects ToolSettings drawer before next build: {closed_actions:?}");
    assert!(h.host.popup_open(), "Pen Dynamics stays open after held finger lifts");
    assert!(h.session.open_surfaces().iter().any(|s| s.id() == drawer_id), "ToolSettings drawer stays open");

    let _ = h.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, opener, h.viewport, t0 + 60 * MS));
    let _ = h.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, opener, h.viewport, t0 + 70 * MS));
    assert!(!h.host.popup_open(), "toggling Pen Dynamics off before build clears it immediately");
    assert!(h.host.live_surfaces().iter().all(|s| s.id != live_dyn.id));

    let after_toggle = h.host.dismiss_surfaces(&[drawer_id], t0 + 80 * MS);
    let actions_after: Vec<_> = after_toggle.ui_actions().cloned().collect();
    assert!(
        actions_after.iter().any(|a| matches!(a, UiAction::CloseSurfaces { ids } if ids.contains(&drawer_id))),
        "once toggled off before build, drawer closes normally: {actions_after:?}",
    );
}

#[test]
fn popover_close_matrix_across_all_seven_popovers_outcomes_and_press_timings() {
    use ctk_runtime::router::{InputRouter, InputTimestamp, RouterAction, RouterInput};
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};
    use layer_ui::{ApplicationMenu, LayerGesture};
    use layer_ui_kit::components::form::FormTarget;

    struct NoopWake;
    impl ctk_runtime::platform::LoopWaker for NoopWake { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum PopoverKind {
        Zoom,
        ToolSettingsDynamics,
        BrushSettingsDynamics,
        BarThreeDots,
        SizePreview,
        Opacity,
        Menu,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum CloseOutcome {
        Accepted,
        Refused,
        Replaced,
    }

    struct OpenState {
        id: SurfaceId,
        blocking: bool,
        is_menu: bool,
        body_pt: [f32; 2],
        canvas_pt: [f32; 2],
    }

    let make_router = || {
        let shared = Arc::new(RuntimeCore::default());
        let (ui_tx, ui_rx) = std::sync::mpsc::channel();
        let router = InputRouter::new(
            Arc::clone(&shared),
            CompSender::new(std::sync::mpsc::channel().0, Arc::new(NoopWake)),
            ShellUiSender::from_channel(ui_tx),
        );
        (shared, router, ui_rx)
    };

    let live_ids = |host: &WorkspaceHost| -> Vec<SurfaceId> {
        host.live_surfaces().into_iter().map(|s| s.id).collect()
    };

    let present_into = |h: &mut SurfaceHarness, shared: &Arc<RuntimeCore>, seq: u64| -> crate::BuiltScene {
        let built = h.sync();
        h.host.record_submitted_scene(seq);
        h.host.ack_scene_presented(seq);
        shared.ui.publish_presented_hits(seq, built.scene.hit_regions.clone());
        shared.ui.set_live_surfaces(live_ids(&h.host));
        built
    };

    let find_a11y = |host: &mut WorkspaceHost, pred: &dyn Fn(&accesskit::Node) -> bool| -> [f32; 2] {
        host.build_accessibility_tree()
            .nodes
            .iter()
            .find_map(|(_, n)| {
                pred(n).then(|| {
                    let b = n.bounds().expect("a11y bounds");
                    [(b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5]
                })
            })
            .expect("matching a11y node")
    };

    let find_a11y_all = |host: &mut WorkspaceHost, pred: &dyn Fn(&accesskit::Node) -> bool| -> Vec<[f32; 2]> {
        host.build_accessibility_tree()
            .nodes
            .iter()
            .filter(|(_, n)| pred(n))
            .map(|(_, n)| {
                let b = n.bounds().expect("a11y bounds");
                [(b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5]
            })
            .collect()
    };

    let open_popover = |kind: PopoverKind, hold_size: bool| -> (SurfaceHarness, Arc<RuntimeCore>, InputRouter, std::sync::mpsc::Receiver<ShellUiMsg>, OpenState) {
        let preset = if matches!(kind, PopoverKind::SizePreview | PopoverKind::BarThreeDots) {
            WorkspacePreset::Painter
        } else {
            WorkspacePreset::Illustrator
        };
        let mut h = SurfaceHarness::desktop([1600.0, 1000.0], preset);
        let (shared, router, ui_rx) = make_router();
        let mouse = PointerSource::Mouse { button: MouseButton::Primary };
        let _ = h.sync();

        match kind {
            PopoverKind::Zoom => {
                let r = h.host.target_rect(crate::TargetQuery::CanvasViewInfo).expect("Zoom opener");
                let _ = h.click(mouse, rect_center(r));
            }
            PopoverKind::ToolSettingsDynamics => {
                let pt = find_a11y(&mut h.host, &|n| n.author_id().is_some_and(|id| id.starts_with("tool-setting-inputs-")));
                let _ = h.click(mouse, pt);
            }
            PopoverKind::BrushSettingsDynamics => {
                h.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 });
                h.dispatch(UiAction::Invoke { command: CommandId::EditBrush });
                let _ = h.sync();
                let r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                    (h.host.latest_layout().parts.with_overlay(*hit, |part| {
                        matches!(
                            part,
                            crate::overlays::OverlayPart::Form(p)
                                if matches!(p.item, crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Setting("size")))
                                    && p.target == FormTarget::Pen
                        )
                    }) == Some(true))
                    .then_some(*r)
                }).expect("Brush Settings size Pen Dynamics opener");
                let _ = h.click(mouse, rect_center(r));
            }
            PopoverKind::BarThreeDots => {
                if !h.host.build_accessibility_tree().nodes.iter().any(|(_, n)| n.author_id() == Some("settings-bar-more")) {
                    h.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
                    let _ = h.sync();
                }
                let pt = find_a11y(&mut h.host, &|n| n.author_id() == Some("settings-bar-more"));
                let _ = h.click(mouse, pt);
            }
            PopoverKind::SizePreview => {
                let r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                    matches!(
                        h.host.latest_layout().parts.panel(*hit),
                        Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }))
                    )
                    .then_some(*r)
                }).expect("Painter ToolbarSize slider");
                let mut opened_pt = None;
                for step in 0..20 {
                    let frac = (step as f32 + 0.5) / 20.0;
                    let pt = [r.x + r.width * 0.5, r.y + r.height * frac];
                    let out = h.pointer_raw(PointerSource::Touch { id: 1 }, PointerPhase::Down, pt);
                    let _ = h.apply_outcome(out);
                    if live_ids(&h.host).iter().any(|id| id.owner == ctk_scene::SurfaceOwner::Popover) {
                        opened_pt = Some(pt);
                        break;
                    }
                    let cancel = h.pointer_raw(PointerSource::Touch { id: 1 }, PointerPhase::Cancel, pt);
                    let _ = h.apply_outcome(cancel);
                }
                let pt = opened_pt.expect("holding Size thumb opens preview");
                if !hold_size {
                    let up = h.pointer_raw(PointerSource::Touch { id: 1 }, PointerPhase::Up, pt);
                    let _ = h.apply_outcome(up);
                }
            }
            PopoverKind::Opacity => {
                let layer_id = h.snap.document.layers[0].id;
                let row = h.host.target_rect(crate::TargetQuery::LayerRow(layer_id)).expect("layer row");
                let a = [row.x + row.width * 0.43, row.y + row.height * 0.5];
                let b = [row.x + row.width * 0.57, row.y + row.height * 0.5];
                for (id, pt) in [(1, a), (2, b)] {
                    let out = h.pointer_raw(PointerSource::Touch { id }, PointerPhase::Down, pt);
                    let _ = h.apply_outcome(out);
                }
                for (id, pt) in [(1, a), (2, b)] {
                    let out = h.pointer_raw(PointerSource::Touch { id }, PointerPhase::Up, pt);
                    let _ = h.apply_outcome(out);
                }
            }
            PopoverKind::Menu => {
                let r = h.host.target_rect(crate::TargetQuery::Menu(ApplicationMenu::File)).expect("File menu");
                let _ = h.click(mouse, rect_center(r));
            }
        }

        let built = present_into(&mut h, &shared, 2);
        let entry = if kind == PopoverKind::Menu {
            let menu = built.scene.hit_regions.menu().expect("open menu");
            let id = SurfaceId::menu(menu.generation);
            *built.scene.hit_regions.surfaces().iter().find(|e| e.id == id).expect("menu entry")
        } else {
            built.scene.hit_regions.popover().unwrap_or_else(|| panic!("{kind:?} popover must be presented"))
        };
        let body_pt = if kind == PopoverKind::Menu {
            let pane = built.scene.hit_regions.menu().unwrap().panes[0].outline.bounds();
            [pane.x + pane.width * 0.5, pane.y + pane.height * 0.5]
        } else {
            let r = built.scene.hit_regions.0.iter()
                .find(|r| r.surface == Some(entry.id) && r.rect.width > 4.0 && r.rect.height > 4.0)
                .expect("popover body hit rect")
                .rect;
            rect_center(r)
        };
        let wa = h.snap.camera.work_area;
        let canvas_pt = [0.5f32, 0.08, 0.92, 0.15, 0.85]
            .into_iter()
            .flat_map(|fx| [0.5f32, 0.08, 0.92, 0.15, 0.85].into_iter().map(move |fy| [wa[0] + wa[2] * fx, wa[1] + wa[3] * fy]))
            .find(|&pt| {
                built.scene.hit_regions.opaque_hit_for(pt, ctk_scene::HitPointerKind::Mouse).is_none()
                    && !built.scene.hit_regions.menu().is_some_and(|m| m.contains(pt, built.scene.hit_regions.corner_curve()))
            })
            .unwrap_or_else(|| panic!("{kind:?}: could not find bare canvas point in work_area {wa:?}"));
        let state = OpenState {
            id: entry.id,
            blocking: entry.preset.blocks_canvas(ctk_scene::HitPointerKind::Mouse),
            is_menu: kind == PopoverKind::Menu,
            body_pt,
            canvas_pt,
        };
        (h, shared, router, ui_rx, state)
    };

    let route_mouse_click_at = |router: &mut InputRouter, button: MouseButton, pt: [f32; 2], at: u64| -> Vec<RouterAction> {
        let mut actions = Vec::new();
        router.handle(RouterInput::PointerMove {
            buttons: None, position_logical: pt, scale: 1.0, modifiers: Default::default(), time: InputTimestamp::same(at),
        }, |a| actions.push(a));
        router.handle(RouterInput::PointerButton {
            button, pressed: true, scale: 1.0, modifiers: Default::default(), press_grant: None, time: InputTimestamp::same(at + 1),
        }, |a| actions.push(a));
        router.handle(RouterInput::PointerButton {
            button, pressed: false, scale: 1.0, modifiers: Default::default(), press_grant: None, time: InputTimestamp::same(at + 2),
        }, |a| actions.push(a));
        actions
    };

    let cases: &[(PopoverKind, CloseOutcome)] = &[
        (PopoverKind::Zoom, CloseOutcome::Accepted),
        (PopoverKind::ToolSettingsDynamics, CloseOutcome::Accepted),
        (PopoverKind::BrushSettingsDynamics, CloseOutcome::Accepted),
        (PopoverKind::BarThreeDots, CloseOutcome::Accepted),
        (PopoverKind::SizePreview, CloseOutcome::Accepted),
        (PopoverKind::Opacity, CloseOutcome::Accepted),
        (PopoverKind::Menu, CloseOutcome::Accepted),
        (PopoverKind::SizePreview, CloseOutcome::Refused),
        (PopoverKind::Zoom, CloseOutcome::Replaced),
        (PopoverKind::ToolSettingsDynamics, CloseOutcome::Replaced),
        (PopoverKind::BrushSettingsDynamics, CloseOutcome::Replaced),
        (PopoverKind::BarThreeDots, CloseOutcome::Replaced),
        (PopoverKind::SizePreview, CloseOutcome::Replaced),
        (PopoverKind::Opacity, CloseOutcome::Replaced),
        (PopoverKind::Menu, CloseOutcome::Replaced),
    ];

    for &(kind, outcome) in cases {
        let label = format!("{kind:?}/{outcome:?}");
        let (mut h, shared, mut router, ui_rx, open) = open_popover(kind, outcome == CloseOutcome::Refused);
        let t0 = h.now + 20 * MS;

        if outcome == CloseOutcome::Replaced {
            let mouse = PointerSource::Mouse { button: MouseButton::Primary };
            let new_id = match kind {
                PopoverKind::Zoom => {
                    let _ = h.host.dismiss_surfaces(&[open.id], t0);
                    let r = h.host.target_rect(crate::TargetQuery::CanvasViewInfo).unwrap();
                    let _ = h.pointer_raw(mouse, PointerPhase::Down, rect_center(r));
                    let _ = h.pointer_raw(mouse, PointerPhase::Up, rect_center(r));
                    live_ids(&h.host).into_iter().find(|id| id.owner == ctk_scene::SurfaceOwner::Popover).expect("reopened Zoom")
                }
                PopoverKind::ToolSettingsDynamics => {
                    let pts = find_a11y_all(&mut h.host, &|n| n.author_id().is_some_and(|id| id.starts_with("tool-setting-inputs-")));
                    assert!(!pts.is_empty(), "ToolSettings dynamics opener");
                    let target_pt = pts.iter().copied().skip(1).find(|&p| {
                        shared.ui.presented_hits().regions.opaque_hit_for(p, ctk_scene::HitPointerKind::Mouse)
                            .is_none_or(|r| r.surface != Some(open.id))
                    }).unwrap_or_else(|| {
                        let _ = h.host.dismiss_surfaces(&[open.id], t0);
                        pts[0]
                    });
                    let _ = h.pointer_raw(mouse, PointerPhase::Down, target_pt);
                    let _ = h.pointer_raw(mouse, PointerPhase::Up, target_pt);
                    live_ids(&h.host).into_iter().find(|id| id.owner == ctk_scene::SurfaceOwner::Popover).expect("second ToolSettings dynamics")
                }
                PopoverKind::BrushSettingsDynamics => {
                    let mut size_pt = None;
                    let mut others = Vec::new();
                    for (r, hit) in h.host.latest_layout().hits.iter() {
                        let _ = h.host.latest_layout().parts.with_overlay(*hit, |part| {
                            if let crate::overlays::OverlayPart::Form(p) = part
                                && let crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Setting(s)) = p.item
                                && p.target == FormTarget::Pen
                            {
                                if s == "size" { size_pt = Some(rect_center(*r)); } else { others.push(rect_center(*r)); }
                            }
                        });
                    }
                    let target_pt = others.into_iter().find(|&p| {
                        shared.ui.presented_hits().regions.opaque_hit_for(p, ctk_scene::HitPointerKind::Mouse)
                            .is_none_or(|r| r.surface != Some(open.id))
                    }).unwrap_or_else(|| {
                        let _ = h.host.dismiss_surfaces(&[open.id], t0);
                        size_pt.expect("Brush Settings size opener")
                    });
                    let _ = h.pointer_raw(mouse, PointerPhase::Down, target_pt);
                    let _ = h.pointer_raw(mouse, PointerPhase::Up, target_pt);
                    live_ids(&h.host).into_iter().find(|id| id.owner == ctk_scene::SurfaceOwner::Popover).expect("second Brush Settings dynamics")
                }
                PopoverKind::BarThreeDots => {
                    let _ = h.host.dismiss_surfaces(&[open.id], t0);
                    let pt = find_a11y(&mut h.host, &|n| n.author_id() == Some("settings-bar-more"));
                    let _ = h.pointer_raw(mouse, PointerPhase::Down, pt);
                    let _ = h.pointer_raw(mouse, PointerPhase::Up, pt);
                    live_ids(&h.host).into_iter().find(|id| id.owner == ctk_scene::SurfaceOwner::Popover).expect("reopened Bar three dots")
                }
                PopoverKind::SizePreview => {
                    let _ = h.host.dismiss_surfaces(&[open.id], t0);
                    let r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                        matches!(
                            h.host.latest_layout().parts.panel(*hit),
                            Some((_, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }))
                        )
                        .then_some(*r)
                    }).unwrap();
                    let mut pt = [r.x + r.width * 0.5, r.y + r.height * 0.5];
                    for step in 0..20 {
                        let frac = (step as f32 + 0.5) / 20.0;
                        let cand = [r.x + r.width * 0.5, r.y + r.height * frac];
                        let out = h.pointer_raw(PointerSource::Touch { id: 2 }, PointerPhase::Down, cand);
                        let _ = h.apply_outcome(out);
                        if live_ids(&h.host).iter().any(|id| id.owner == ctk_scene::SurfaceOwner::Popover) {
                            pt = cand;
                            break;
                        }
                        let _ = h.pointer_raw(PointerSource::Touch { id: 2 }, PointerPhase::Cancel, cand);
                    }
                    let _ = h.pointer_raw(PointerSource::Touch { id: 2 }, PointerPhase::Up, pt);
                    live_ids(&h.host).into_iter().find(|id| id.owner == ctk_scene::SurfaceOwner::Popover).expect("reopened Size preview")
                }
                PopoverKind::Opacity => {
                    h.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
                    h.publish();
                    let second_id = h.snap.document.layers[0].id;
                    h.dispatch(UiAction::LayerGesture {
                        document_epoch: h.snap.document.document_file.epoch,
                        document_revision: None,
                        surface: h.snap.document.layer_tools.opacity_surface,
                        gesture: LayerGesture::Opacity(second_id),
                    });
                    h.publish();
                    live_ids(&h.host).into_iter().find(|id| id.owner == ctk_scene::SurfaceOwner::Popover).expect("replaced Opacity")
                }
                PopoverKind::Menu => {
                    let _ = h.host.dismiss_surfaces(&[open.id], t0);
                    let r = h.host.target_rect(crate::TargetQuery::Menu(ApplicationMenu::Edit)).expect("Edit menu");
                    let _ = h.pointer_raw(mouse, PointerPhase::Down, rect_center(r));
                    let _ = h.pointer_raw(mouse, PointerPhase::Up, rect_center(r));
                    live_ids(&h.host).into_iter().find(|id| id.owner == ctk_scene::SurfaceOwner::Menu).expect("replaced Menu")
                }
            };
            assert_ne!(new_id, open.id, "{label}: replacement must produce a fresh ID");

            let stale_out = h.host.dismiss_surfaces(&[open.id], t0 + 10 * MS);
            let _ = h.apply_outcome(stale_out);
            h.publish();
            assert!(live_ids(&h.host).contains(&new_id), "{label}: Rule 4 stale close of old ID must leave replacement live");

            shared.ui.set_live_surfaces(live_ids(&h.host));
            let _ = ui_rx.try_iter().count();
            let body_actions = route_mouse_click_at(&mut router, MouseButton::Primary, open.body_pt, t0 + 20 * MS);
            let body_msgs: Vec<_> = ui_rx.try_iter().collect();
            if open.is_menu {
                assert!(
                    !body_msgs.iter().any(|m| matches!(m, ShellUiMsg::MenuPointerClick { generation, .. } if *generation == open.id.value)),
                    "{label}: stale menu pane stops taking hits before next picture",
                );
            } else {
                assert!(
                    !body_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })),
                    "{label}: Rule 2 swallows press on replaced popover body before next picture",
                );
                assert!(
                    !body_actions.iter().any(|a| matches!(a, RouterAction::ContentPointer { .. })),
                    "{label}: swallowed stale popover body must not leak to canvas",
                );
                let queued_down = h.pointer_raw(PointerSource::Mouse { button: MouseButton::Primary }, PointerPhase::Down, open.body_pt);
                assert!(queued_down.consumed && queued_down.ops.is_empty(), "{label}: Rule 3 consumes queued press on replaced popover");
                let _ = h.pointer_raw(PointerSource::Mouse { button: MouseButton::Primary }, PointerPhase::Up, open.body_pt);
            }

            let rebuilt = present_into(&mut h, &shared, 3);
            assert!(
                rebuilt.scene.hit_regions.surfaces().iter().any(|e| e.id == new_id),
                "{label}: next picture presents replacement {new_id:?}",
            );
            continue;
        }

        let _ = ui_rx.try_iter().count();
        let dismiss_actions = route_mouse_click_at(&mut router, MouseButton::Secondary, open.canvas_pt, t0 + 10 * MS);
        let dismiss_msgs: Vec<_> = ui_rx.try_iter().collect();
        let dismissed_ids = if let Some(ids) = dismiss_msgs.iter().find_map(|m| match m {
            ShellUiMsg::SurfacesDismissed { ids, .. } => Some(ids.to_vec()),
            _ => None,
        }) {
            ids
        } else {
            dismiss_actions.iter().filter_map(|a| match a {
                RouterAction::ContentPointer { dismiss_surfaces, .. } => Some(dismiss_surfaces.iter().copied()),
                _ => None,
            }).flatten().collect()
        };
        assert!(dismissed_ids.contains(&open.id), "{label}: outside press asks to close {:?}", open.id);

        let before_canvas = route_mouse_click_at(&mut router, MouseButton::Primary, open.canvas_pt, t0 + 20 * MS);
        assert!(
            before_canvas.iter().any(|a| matches!(a, RouterAction::ContentPointer { phase: PointerPhase::Down, .. })),
            "{label}: before UI handles close, Rule 2 exception lets next bare-canvas press reach canvas (blocking={})",
            open.blocking,
        );
        let _ = ui_rx.try_iter().count();

        let _ = route_mouse_click_at(&mut router, MouseButton::Primary, open.body_pt, t0 + 30 * MS);
        let before_body_msgs: Vec<_> = ui_rx.try_iter().collect();
        if open.is_menu {
            assert!(
                !before_body_msgs.iter().any(|m| matches!(m, ShellUiMsg::MenuPointerClick { .. })),
                "{label}: before UI handles close, Rule 2 exception stops menu pane hits",
            );
        } else {
            assert!(
                before_body_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })),
                "{label}: before UI handles close, sampled popover body still routes to UI for Rule 3",
            );
        }

        let dismiss_out = h.host.dismiss_surfaces(&dismissed_ids, t0 + 35 * MS);
        let _ = h.apply_outcome(dismiss_out);
        h.publish();
        let after_live = live_ids(&h.host);
        let expected_still_live = outcome == CloseOutcome::Refused;
        assert_eq!(
            after_live.contains(&open.id),
            expected_still_live,
            "{label}: Rule 1 owner live state after UI handles close",
        );
        shared.ui.set_live_surfaces(after_live);

        if !open.is_menu {
            let queued_down = h.pointer_raw(PointerSource::Mouse { button: MouseButton::Primary }, PointerPhase::Down, open.body_pt);
            let _ = h.pointer_raw(PointerSource::Mouse { button: MouseButton::Primary }, PointerPhase::Up, open.body_pt);
            if !expected_still_live {
                assert!(
                    queued_down.consumed && queued_down.ops.is_empty(),
                    "{label}: Rule 3 consumes queued press on gone popover with zero actions",
                );
            } else {
                assert!(queued_down.consumed, "{label}: Rule 3 admits press on still-live popover");
            }
        }

        let _ = ui_rx.try_iter().count();
        let after_body_actions = route_mouse_click_at(&mut router, MouseButton::Primary, open.body_pt, t0 + 40 * MS);
        let after_body_msgs: Vec<_> = ui_rx.try_iter().collect();
        if expected_still_live {
            assert!(
                after_body_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })),
                "{label}: after UI handles deferred/refused close, Rule 2 routes body press to UI",
            );
        } else if open.is_menu {
            assert!(
                !after_body_msgs.iter().any(|m| matches!(m, ShellUiMsg::MenuPointerClick { .. })),
                "{label}: after UI handles close, dead menu stops taking hits before next picture",
            );
        } else {
            assert!(
                !after_body_msgs.iter().any(|m| matches!(m, ShellUiMsg::Pointer { phase: PointerPhase::Down, .. })),
                "{label}: after UI handles close, Rule 2 swallows dead popover body before next picture",
            );
            assert!(
                !after_body_actions.iter().any(|a| matches!(a, RouterAction::ContentPointer { .. })),
                "{label}: swallowed dead popover body does not leak to canvas",
            );
        }

        let rebuilt = present_into(&mut h, &shared, 3);
        assert_eq!(
            rebuilt.scene.hit_regions.surfaces().iter().any(|e| e.id == open.id),
            expected_still_live,
            "{label}: next picture matches owner live state",
        );
    }
}

#[test]
fn same_setting_and_same_layer_in_dock_and_quick_menu_do_not_share_popover_opener() {
    let mut h = SurfaceHarness::desktop([1600.0, 1000.0], WorkspacePreset::Illustrator);
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let _ = h.sync();

    let dock_openers: Vec<(String, [f32; 2])> = h.host.build_accessibility_tree().nodes.iter().filter_map(|(_, n)| {
        let id = n.author_id()?;
        id.starts_with("tool-setting-inputs-").then(|| {
            let b = n.bounds().expect("dock dynamics button bounds");
            (id.to_owned(), [(b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5])
        })
    }).collect();
    let (author_id, dock_pt) = dock_openers.into_iter().next().expect("docked ToolSettings dynamics button");

    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::AddTab { menu: STARTER_QUICK_MENU_ID, tab: QuickMenuNewTab::Panel { panel: Panel::ToolSettings } } });
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([560.0, 320.0]) } });
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::ToolSettings, top_left: None } });
    let _ = h.sync();

    let both_pts: Vec<[f32; 2]> = h
        .host
        .build_accessibility_tree()
        .nodes
        .iter()
        .filter(|(_, n)| n.author_id() == Some(author_id.as_str()))
        .map(|(_, n)| {
            let b = n.bounds().expect("dynamics button bounds");
            [(b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5]
        })
        .collect();
    assert!(both_pts.len() >= 2, "same setting dynamics button visible in dock and quick menu: {both_pts:?}");
    let qm_pt = both_pts.iter().copied().find(|p| (p[0] - dock_pt[0]).hypot(p[1] - dock_pt[1]) > 40.0).expect("quick menu dynamics button");

    let _ = h.click(mouse, qm_pt);
    let qm_dyn = h.host.live_surfaces().into_iter()
        .find(|s| s.id.owner == ctk_scene::SurfaceOwner::Popover)
        .expect("quick menu Pen Dynamics open");
    let mut scroll_offsets = Vec::new();
    h.host.latest_layout().scroll_hit_offsets(None, None, &mut scroll_offsets);
    let dock_press = h.host.latest_layout().hits.resolve_press(dock_pt, &scroll_offsets, Some(mouse));
    let qm_press = h.host.latest_layout().hits.resolve_press(qm_pt, &scroll_offsets, Some(mouse));
    assert_ne!(dock_press.steer(), qm_press.steer(), "same setting in dock and quick menu must have distinct steer keys");
    let decision = ctk_scene::decide_surfaces(
        &h.host.latest_layout().surfaces,
        ctk_scene::SurfacePress::control(dock_press.surface(), dock_press.steer(), ctk_scene::HitPointerKind::Mouse, true),
    );
    assert!(decision.popup_down.contains(&qm_dyn.id), "pressing docked opener must close quick menu Pen Dynamics");

    let _ = h.host.dismiss_surfaces(&decision.popup_down, h.now);
    let _ = h.click(mouse, dock_pt);
    let open_popovers: Vec<_> = h.host.live_surfaces().into_iter()
        .filter(|s| s.id.owner == ctk_scene::SurfaceOwner::Popover)
        .collect();
    assert_eq!(open_popovers.len(), 1, "only docked Pen Dynamics stays open");
    assert_ne!(open_popovers[0].id, qm_dyn.id);
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close });
    let _ = h.sync();

    let layer_id = h.snap.document.layers[0].id;
    let dock_row = h.host.target_rect(crate::TargetQuery::LayerRow(layer_id)).expect("docked layer row");
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: LAYERS_QUICK_MENU_ID, tab: None, origin: Some([560.0, 320.0]) } });
    let _ = h.sync();

    let mut qm_row_rect = None;
    for (r, hit) in h.host.latest_layout().hits.iter() {
        if matches!(h.host.latest_layout().parts.panel(*hit), Some((_, PanelPart::LayerRow { id, .. })) if id == layer_id) {
            let c = rect_center(*r);
            if (c[0] - rect_center(dock_row)[0]).hypot(c[1] - rect_center(dock_row)[1]) > 40.0 {
                qm_row_rect = Some(*r);
                break;
            }
        }
    }
    let qm_row = qm_row_rect.expect("same layer row inside Layers quick menu");
    let a = [qm_row.x + qm_row.width * 0.43, qm_row.y + qm_row.height * 0.5];
    let b = [qm_row.x + qm_row.width * 0.57, qm_row.y + qm_row.height * 0.5];
    for (id, pt) in [(1, a), (2, b)] {
        let out = h.pointer_raw(PointerSource::Touch { id }, PointerPhase::Down, pt);
        let _ = h.apply_outcome(out);
    }
    for (id, pt) in [(1, a), (2, b)] {
        let out = h.pointer_raw(PointerSource::Touch { id }, PointerPhase::Up, pt);
        let _ = h.apply_outcome(out);
    }
    let _ = h.sync();
    let qm_opacity = h.host.live_surfaces().into_iter()
        .find(|s| s.id.owner == ctk_scene::SurfaceOwner::Popover)
        .expect("quick menu Opacity open");
    scroll_offsets.clear();
    h.host.latest_layout().scroll_hit_offsets(None, None, &mut scroll_offsets);
    let dock_layer_press = h.host.latest_layout().hits.resolve_press(rect_center(dock_row), &scroll_offsets, Some(mouse));
    let qm_layer_press = h.host.latest_layout().hits.resolve_press(rect_center(qm_row), &scroll_offsets, Some(mouse));
    assert_ne!(dock_layer_press.steer(), qm_layer_press.steer(), "same layer row in dock and quick menu must have distinct steer keys");
    let op_decision = ctk_scene::decide_surfaces(
        &h.host.latest_layout().surfaces,
        ctk_scene::SurfacePress::control(dock_layer_press.surface(), dock_layer_press.steer(), ctk_scene::HitPointerKind::Mouse, true),
    );
    assert!(op_decision.popup_down.contains(&qm_opacity.id), "pressing docked layer row must close quick menu Opacity");
}

#[test]
fn pen_dynamics_gets_fresh_id_across_panel_body_rescope_and_ignores_stale_close() {
    let mut h = SurfaceHarness::desktop([1600.0, 1000.0], WorkspacePreset::Illustrator);
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let _ = h.sync();

    let (author_id, dock_pt) = h.host.build_accessibility_tree().nodes.iter().find_map(|(_, n)| {
        let id = n.author_id()?;
        id.starts_with("tool-setting-inputs-").then(|| {
            let b = n.bounds().expect("dynamics button bounds");
            (id.to_owned(), [(b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5])
        })
    }).expect("docked Pen Dynamics opener");

    let _ = h.click(mouse, dock_pt);
    let first_id = h.host.live_surfaces().into_iter()
        .find(|s| s.id.owner == ctk_scene::SurfaceOwner::Popover)
        .expect("first Pen Dynamics open")
        .id;

    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::AddTab { menu: STARTER_QUICK_MENU_ID, tab: QuickMenuNewTab::Panel { panel: Panel::ToolSettings } } });
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Open { menu: STARTER_QUICK_MENU_ID, tab: None, origin: Some([560.0, 320.0]) } });
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::SelectTab { menu: STARTER_QUICK_MENU_ID, panel: Panel::ToolSettings, top_left: None } });
    let _ = h.sync();
    h.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close });
    let _ = h.sync();

    let reopened_pt = h.host.build_accessibility_tree().nodes.iter().find_map(|(_, n)| {
        (n.author_id() == Some(author_id.as_str())).then(|| {
            let b = n.bounds().expect("reopened dynamics button bounds");
            [(b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5]
        })
    }).expect("docked Pen Dynamics opener after rescope");
    let _ = h.click(mouse, reopened_pt);
    let second_id = h.host.live_surfaces().into_iter()
        .find(|s| s.id.owner == ctk_scene::SurfaceOwner::Popover)
        .expect("second Pen Dynamics open")
        .id;
    assert_ne!(second_id, first_id, "Pen Dynamics must get a fresh ID after panel body rescope");

    let _ = h.host.dismiss_surfaces(&[first_id], h.now + 10 * MS);
    assert!(
        h.host.live_surfaces().iter().any(|s| s.id == second_id),
        "stale close for pre-rescope ID must leave new Pen Dynamics open",
    );
}

#[test]
fn deferred_layer_context_menu_and_keyboard_text_edit_menu_keep_opener_surface() {
    use crate::tests::OutcomeActions;
    use layer_ui::LayerAction;

    let mut h = SurfaceHarness::desktop([1600.0, 1000.0], WorkspacePreset::Illustrator);
    let layers_group = h.session.state().workspace.layout.panel_group(Panel::Layers).expect("Layers group");
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: layers_group, collapsed: true } });
    let _ = h.sync();
    let layers_col = h.session.state().workspace.layout.collapsed_column_for_group(layers_group).expect("Layers column");
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: layers_col, drawers: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: layers_col, auto_hide: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: layers_group, panel: Panel::Layers } });
    let _ = h.sync();

    let drawer_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnDrawer { column, group, .. } if column == layers_col && group == layers_group))
        .expect("open Layers auto-hide drawer")
        .id();
    let layer_id = h.snap.document.layers[0].id;
    let row = h.host.target_rect(crate::TargetQuery::LayerRow(layer_id)).expect("layer row inside drawer");
    let sec_out = h.host.secondary_click_for_scene(
        ctk::SecondaryClickEvent {
            source: PointerSource::Mouse { button: MouseButton::Secondary },
            pos: rect_center(row),
            modifiers: ctk::KeyModifiers::default(),
            now_ns: h.now + 10 * MS,
        },
        0,
        None,
    );
    let req_actions = h.apply_outcome(sec_out);
    assert!(req_actions.iter().any(|a| matches!(a, UiAction::LayerContextMenu { .. })), "secondary click requests deferred layer context menu");
    h.publish();
    let menu = h.host.live_surfaces().into_iter()
        .find(|s| s.id.owner == ctk_scene::SurfaceOwner::Menu)
        .expect("deferred layer context menu opened on receipt");
    assert_eq!(menu.parent, Some(drawer_id), "deferred layer context menu keeps opener drawer surface");

    let protect_out = h.host.dismiss_surfaces(&[drawer_id], h.now + 20 * MS);
    assert!(protect_out.ui_actions().next().is_none(), "live deferred menu protects its opener drawer");
    let _ = h.host.dismiss_surfaces(&[menu.id], h.now + 30 * MS);
    let _ = h.sync();

    h.dispatch(UiAction::Layer { action: LayerAction::BeginRename { id: layer_id } });
    let _ = h.sync();
    let menu_key = ctk::KeyPress {
        keysym: ctk::text_edit::KEYSYM_MENU,
        utf8: String::new(),
        modifiers: ctk::KeyModifiers::default(),
    };
    let key_out = h.host.key_event(&menu_key, h.now + 40 * MS);
    assert!(key_out.consumed, "keyboard Menu key opens text edit menu on focused rename field");
    let text_menu = h.host.live_surfaces().into_iter()
        .find(|s| s.id.owner == ctk_scene::SurfaceOwner::Menu)
        .expect("keyboard text edit menu opened");
    assert_eq!(text_menu.parent, Some(drawer_id), "keyboard text edit menu keeps opener drawer surface");
}

#[test]
fn second_finger_on_docked_button_keeps_blend_menu_parent_on_layers_drawer() {
    use crate::tests::OutcomeActions;

    let mut h = SurfaceHarness::desktop([1600.0, 1000.0], WorkspacePreset::Illustrator);
    let layers_group = h.session.state().workspace.layout.panel_group(Panel::Layers).expect("Layers group");
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: layers_group, collapsed: true } });
    let _ = h.sync();
    let layers_col = h.session.state().workspace.layout.collapsed_column_for_group(layers_group).expect("Layers column");
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: layers_col, drawers: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: layers_col, auto_hide: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: layers_group, panel: Panel::Layers } });
    let _ = h.sync();

    let drawer_id = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnDrawer { column, group, .. } if column == layers_col && group == layers_group))
        .expect("open Layers auto-hide drawer")
        .id();
    let blend = h.host.target_rect(crate::TargetQuery::LayerBlend).expect("Blend button inside Layers drawer");
    let docked_btn = h.host.target_rect(crate::TargetQuery::Zen).expect("docked button outside drawer");
    let blend_pt = rect_center(blend);
    let outside_pt = rect_center(docked_btn);
    assert_eq!(
        h.host.latest_layout().hits.resolve_press(blend_pt, &[], Some(PointerSource::Touch { id: 1 })).surface(),
        Some(drawer_id),
        "Blend button lands in Layers drawer surface",
    );
    assert_eq!(
        h.host.latest_layout().hits.resolve_press(outside_pt, &[], Some(PointerSource::Touch { id: 2 })).surface(),
        None,
        "docked button outside lands in no surface",
    );

    let t = h.now + 10 * MS;
    let _ = h.host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Down, blend_pt, h.viewport, t));
    let _ = h.host.dispatch_pointer(PointerEvent::touch(2, PointerPhase::Down, outside_pt, h.viewport, t + 4 * MS));
    let up_a = h.host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Up, blend_pt, h.viewport, t + 8 * MS));
    let _ = h.apply_outcome(up_a);

    let menu = h.host.live_surfaces().into_iter()
        .find(|s| s.id.owner == ctk_scene::SurfaceOwner::Menu)
        .expect("Blend menu opened when finger A lifted");
    assert_eq!(menu.parent, Some(drawer_id), "Blend menu parent must stay on the Layers drawer");

    let close_drawer = h.host.dismiss_surfaces(&[drawer_id], t + 16 * MS);
    assert!(close_drawer.ui_actions().next().is_none(), "closing only the drawer must leave drawer and Blend menu open");
    let live = h.host.live_surfaces();
    assert!(live.iter().any(|s| s.id == drawer_id), "Layers drawer stays open");
    assert!(live.iter().any(|s| s.id == menu.id), "Blend menu stays open");

    let _ = h.host.dispatch_pointer(PointerEvent::touch(2, PointerPhase::Up, outside_pt, h.viewport, t + 20 * MS));
}

#[test]
fn mouse_slider_drag_in_another_panel_keeps_finger_hold_menu_parent_on_drawer() {
    use crate::tests::OutcomeActions;

    let mut h = SurfaceHarness::desktop([1600.0, 1000.0], WorkspacePreset::Illustrator);
    let ts_group = h.session.state().workspace.layout.panel_group(Panel::ToolSettings).expect("ToolSettings group");
    let layers_group = h.session.state().workspace.layout.panel_group(Panel::Layers).expect("Layers group");
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: ts_group, collapsed: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group: layers_group, collapsed: true } });
    let _ = h.sync();

    let ts_col = h.session.state().workspace.layout.collapsed_column_for_group(ts_group).expect("ToolSettings column");
    let layers_col = h.session.state().workspace.layout.collapsed_column_for_group(layers_group).expect("Layers column");
    assert_ne!(ts_col, layers_col, "ToolSettings and Layers live in distinct collapsed columns");

    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: ts_col, drawers: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: ts_col, auto_hide: false } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnDrawers { column: layers_col, drawers: true } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnAutoHide { column: layers_col, auto_hide: false } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: ts_group, panel: Panel::ToolSettings } });
    h.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group: layers_group, panel: Panel::Layers } });
    let _ = h.sync();

    let slider_surface = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnDrawer { column, group, .. } if column == ts_col && group == ts_group))
        .expect("open ToolSettings drawer")
        .id();
    let layers_drawer = h.surface_of(|s| matches!(s.kind, SurfaceKind::ColumnDrawer { column, group, .. } if column == layers_col && group == layers_group))
        .expect("open Layers drawer")
        .id();
    assert_ne!(slider_surface, layers_drawer);

    let slider = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        let is_ts_slider = h.host.latest_layout().parts.with_panel(*hit, |panel, part| {
            panel == Panel::ToolSettings && matches!(part, crate::panels::PanelPart::Slider { .. })
        });
        (is_ts_slider == Some(true)).then_some(*r)
    }).expect("slider inside ToolSettings drawer");
    let layer_id = h.snap.document.layers[0].id;
    let row = h.host.target_rect(crate::TargetQuery::LayerRow(layer_id)).expect("layer row inside Layers drawer");
    let slider_pt = rect_center(slider);
    let row_pt = rect_center(row);
    assert_eq!(
        h.host.latest_layout().hits.resolve_press(slider_pt, &[], Some(PointerSource::Mouse { button: MouseButton::Primary })).surface(),
        Some(slider_surface),
        "Size slider lands in ToolSettings drawer",
    );
    assert_eq!(
        h.host.latest_layout().hits.resolve_press(row_pt, &[], Some(PointerSource::Touch { id: 1 })).surface(),
        Some(layers_drawer),
        "Layer row lands in Layers drawer",
    );

    let t = h.now + 10 * MS;
    let down_m = h.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, slider_pt, h.viewport, t));
    let _ = h.apply_outcome(down_m);
    let down_t = h.host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Down, row_pt, h.viewport, t + 4 * MS));
    let _ = h.apply_outcome(down_t);

    let tick_out = h.host.tick_timers(t + 4 * MS + ctk::LONG_PRESS_NS + 10 * MS);
    let req_actions = h.apply_outcome(tick_out);
    assert!(req_actions.iter().any(|a| matches!(a, UiAction::LayerContextMenu { .. })), "holding layer row fires deferred context menu");
    h.publish();

    let menu = h.host.live_surfaces().into_iter()
        .find(|s| s.id.owner == ctk_scene::SurfaceOwner::Menu)
        .expect("layer context menu opened after hold timer");
    assert_eq!(menu.parent, Some(layers_drawer), "finger hold menu parent must be the Layers drawer, not the mouse slider panel");

    let close_drawer = h.host.dismiss_surfaces(&[layers_drawer], t + ctk::LONG_PRESS_NS + 30 * MS);
    assert!(close_drawer.ui_actions().next().is_none(), "live hold menu protects its opener Layers drawer");

    let _ = h.host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Up, row_pt, h.viewport, t + ctk::LONG_PRESS_NS + 40 * MS));
    let _ = h.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, slider_pt, h.viewport, t + ctk::LONG_PRESS_NS + 44 * MS));
}

#[test]
fn the_set_list_closes_alone_and_leaves_the_phone_drawer_it_was_opened_in() {
    use layer_ui::{BrushLibraryAction, BrushSettingsAction, SetKey};
    let touch = PointerSource::Touch { id: 1 };
    let mut h = SurfaceHarness::phone([390.0, 844.0], WorkspacePreset::Illustrator);
    h.dispatch(UiAction::Invoke { command: CommandId::Brush });
    h.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: layer_ui::Tool::Brush } });
    h.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewLibrary { sets: vec![SetKey::Own(1)] } });
    h.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close });
    h.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Brushes } });
    let _ = h.sync();
    let drawer = h.surface_of(|s| matches!(s.kind, SurfaceKind::Drawer { .. })).expect("brush drawer").id();
    let library = |h: &SurfaceHarness| rect_center(h.host.latest_layout().hits.iter()
        .find_map(|(rect, hit)| matches!(h.host.latest_layout().parts.panel(*hit), Some((Panel::Brushes, crate::panels::PanelPart::LocalButton { .. }))).then_some(*rect)).expect("library button"));
    let decide = |h: &SurfaceHarness, press| {
        let decision = ctk_scene::decide_surfaces(&h.host.live_surfaces(), press);
        [decision.all_popups(), decision.all_surfaces()].concat()
    };

    let at = library(&h);
    let _ = h.click(touch, at);
    assert!(h.session.state().set_list.is_some());
    let built = h.sync();
    let list = built.scene.hit_regions.popover().expect("set list");
    assert_eq!(list.parent, Some(drawer));
    let row = h.host.latest_layout().hits.iter().find_map(|(_, hit)| matches!(h.host.latest_layout().parts.form_part(*hit),
        Some(layer_ui_kit::components::form::FormPart { item: crate::dialogs::DialogItem::SetList(layer_ui_kit::components::set_list::SetListPart::Row(_)), .. })).then_some(*hit)).expect("a row");
    assert_eq!(h.host.latest_layout().hits.surface_of(&row), Some(list.id));
    let press = |surface| ctk_scene::SurfacePress::control(surface, None, ctk_scene::HitPointerKind::Touch, true);
    assert_eq!(decide(&h, press(Some(list.id))), []);
    assert_eq!(decide(&h, press(Some(drawer))), [list.id]);
    assert_eq!(decide(&h, ctk_scene::SurfacePress::canvas(ctk_scene::HitPointerKind::Touch)), [list.id]);
    let out = h.host.dismiss_surfaces(&[list.id], h.now);
    let _ = h.apply_outcome(out);
    let _ = h.sync();
    assert!(h.session.state().set_list.is_none() && h.has_surface(drawer));
}
