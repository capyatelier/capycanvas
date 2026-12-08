use std::sync::Arc;
mod action_inventory;
mod copy_values;

use layer_ui::{
    BubbleAction, BubbleGrab, CloseDecision, CommandId, ContactPhase, CustomizationAction,
    DockItem, LayerAction, Localizer, Panel, Platform, PointerButton, PreparedWorkspace,
    ToolVariant, UiAction, UiChange, UiLanguage, UiSession, UiSnapshot, WorkspaceCapture,
    WorkspacePreset, regions,
};
use ctk_scene::{DrawCmd, GlassMode, ScrollNode, ScrollTree, Size, SyncedScrollOffset, TransformId, TransformTree};

use ctk::{
    Effect, WindowControlButton,
    ImeEvent, KeyModifiers, KeyPress, MAX_POOLED_VISIBLE_ROWS, ScrollAreaKey,
};

use crate::host::ZEN_FADE_DURATION_NS;
use crate::{AppOutputOp, SessionCommand};


use crate::inventory::ElementKind;
use crate::{
    hit::DrawerId, panels::PanelPart, TargetQuery,
    WorkspaceHost, measure_header_action, measure_panel_batch,
};

pub(super) trait OutcomeActions {
    fn ops_besides_chrome(&self) -> Vec<&AppOutputOp>;
    fn ui_actions(&self) -> impl DoubleEndedIterator<Item = &UiAction>;
    fn into_ui_actions(self) -> impl DoubleEndedIterator<Item = UiAction>;
}

impl OutcomeActions for crate::UiEventOutcome {
    fn ops_besides_chrome(&self) -> Vec<&AppOutputOp> {
        self.ops.iter().filter(|op| !matches!(op, AppOutputOp::Action(SessionCommand::Chrome { .. }))).collect()
    }
    fn ui_actions(&self) -> impl DoubleEndedIterator<Item = &UiAction> {
        self.ops.iter().filter_map(|op| match op { AppOutputOp::Action(SessionCommand::Ui(a)) => Some(a), _ => None })
    }

    fn into_ui_actions(self) -> impl DoubleEndedIterator<Item = UiAction> {
        self.ops.into_iter().filter_map(|op| match op { AppOutputOp::Action(SessionCommand::Ui(a)) => Some(a), _ => None })
    }
}

impl crate::host::LayoutTree {
    pub(super) fn group_grip_transform(&self, group: u32) -> Option<TransformId> {
        self.hits.iter().find_map(|(_, hit)| match self.parts.workspace(*hit)? {
            crate::workspace::WorkspacePart::GroupGrip { group: id, transform_id, .. } if id == group => Some(transform_id),
            _ => None,
        })
    }
    fn slider_transform(&self, panel: Panel, slider: &crate::SliderId) -> Option<TransformId> {
        self.hits.iter().find_map(|(_, hit)| match self.parts.panel(*hit)? {
            (owner, PanelPart::Slider { id, tx, .. }) if owner == panel && id == *slider => Some(tx),
            _ => None,
        })
    }
}

fn glass_transform_at(scene: &ctk_scene::SceneTransaction, bounds: ctk_scene::Rect) -> Option<TransformId> {
    scene.display_list.commands.iter().find_map(|cmd| {
        let DrawCmd::GlassPanel { rect, transform, .. } = cmd else { return None; };
        world_rect_of_cmd(scene, *rect, *transform).to_array().into_iter().zip(bounds.to_array())
            .all(|(a, b)| (a - b).abs() < 0.001).then_some(*transform)
    })
}

impl WorkspaceHost {
    pub(super) fn pointer_event(&mut self, phase: ContactPhase, button: PointerButton, pos: [f32; 2], vp: [f32; 2], now: u64) -> crate::UiEventOutcome {
        let button = match button { PointerButton::Primary => ctk::MouseButton::Primary, PointerButton::Pan => ctk::MouseButton::Middle, PointerButton::Other => ctk::MouseButton::Other };
        self.contact(ctk::PointerSource::Mouse { button }, phase, pos, vp, now)
    }
    pub(super) fn pointer_click(&mut self, pos: [f32; 2], vp: [f32; 2], now: u64) -> crate::UiEventOutcome {
        let mut down = self.pointer_event(ContactPhase::Down, PointerButton::Primary, pos, vp, now);
        let up = self.pointer_event(ContactPhase::Up, PointerButton::Primary, pos, vp, now + 1);
        down.merge_changes(&up);
        down.ops.extend(up.ops);
        down
    }
    pub(super) fn touch_event(&mut self, id: u64, phase: ContactPhase, pos: [f32; 2], vp: [f32; 2], now: u64) -> crate::UiEventOutcome {
        self.contact(ctk::PointerSource::Touch { id }, phase, pos, vp, now)
    }
    fn pen_event(&mut self, phase: ContactPhase, pos: [f32; 2], vp: [f32; 2], now: u64) -> crate::UiEventOutcome {
        self.pen_event_with_tool(0, phase, pos, vp, now)
    }
    pub(super) fn pen_event_with_tool(&mut self, tool_id: u64, phase: ContactPhase, pos: [f32; 2], vp: [f32; 2], now: u64) -> crate::UiEventOutcome {
        self.contact(ctk::PointerSource::Pen { tool_id }, phase, pos, vp, now)
    }
    fn contact(&mut self, source: ctk::PointerSource, phase: ContactPhase, pos: [f32; 2], vp: [f32; 2], now: u64) -> crate::UiEventOutcome {
        let phase = match phase {
            ContactPhase::Down => ctk::PointerPhase::Down, ContactPhase::Move => ctk::PointerPhase::Move,
            ContactPhase::Up => ctk::PointerPhase::Up, ContactPhase::Cancel => ctk::PointerPhase::Cancel,
        };
        self.dispatch_pointer(ctk::PointerEvent::from_source(source, phase, pos, vp, now))
    }
    pub(super) fn secondary_click(&mut self, pos: [f32; 2], now_ns: u64) -> crate::UiEventOutcome {
        self.secondary_click_for_scene(ctk::SecondaryClickEvent { source: ctk::PointerSource::Mouse { button: ctk::MouseButton::Secondary }, pos, modifiers: KeyModifiers::default(), now_ns }, 0, None)
    }
    pub(super) fn pointer_hover(&mut self, pos: Option<[f32; 2]>, now: u64) -> crate::UiEventOutcome {
        self.pointer_hover_with(pos, pos.map(|_| ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }), KeyModifiers::default(), now)
    }
    pub(super) fn scroll_event(&mut self, pos: [f32; 2], delta: [f32; 2], now: u64) -> crate::UiEventOutcome {
        self.scroll_event_for_scene(pos, delta, KeyModifiers::default(), now, 0, None)
    }
    pub(crate) fn menu_row_center(&self, row: ctk_scene::Rect) -> [f32; 2] {
        let body = self.target_rect(TargetQuery::PopupMenu).unwrap();
        let surface = self.menu_placement().unwrap().1;
        [body.x - surface.x + row.x + row.width * 0.5, body.y - surface.y + row.y + row.height * 0.5]
    }
    fn menu_placement(&self) -> Option<(u64, ctk_scene::Rect)> {
        let surface = self.popup_surface(ctk::PopupSlot::Menu, None, 1.)?;
        let [x, y] = surface.placed_origin?;
        let [w, h] = surface.logical_size;
        Some((surface.id, ctk_scene::Rect::new(x, y, w as f32, h as f32)))
    }
    fn target_arr(&self, target: TargetQuery) -> Option<[f32; 4]> {
        self.target_rect(target).map(|r| r.to_array())
    }
}

#[derive(Default)]
pub(super) struct DummyRenderer { color: layer_core::color::DocumentColor, telemetry: layer_render::RendererTelemetry }

impl layer_render::CanvasRenderer for DummyRenderer {
    type Error = std::io::Error;
    fn document_color(&self) -> layer_core::color::DocumentColor { self.color }
    fn telemetry(&self) -> layer_render::RendererTelemetry { self.telemetry.clone() }

    fn wet_status(&mut self) -> layer_render::WetStatus {
        Default::default()
    }

    fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}

    fn set_display_rate(&mut self, _: u32) {}

    fn resize_surface(&mut self, _width: u32, _height: u32) -> Result<(), Self::Error> {
        Ok(())
    }

    fn prepare_asset(
        &mut self,
        _asset: &layer_core::AssetId,
        _image: layer_render::HostImage<'_>,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    fn release_asset(&mut self, _asset: &layer_core::AssetId) {}

    fn submit(&mut self, _packet: layer_render::FramePacket<'_>) -> Result<(), Self::Error> {
        Ok(())
    }
}

fn test_session_for(platform: Platform) -> UiSession<DummyRenderer> {
    test_session_for_viewport(platform, [1600, 1000])
}

pub(super) fn test_session_for_viewport(platform: Platform, viewport: [u32; 2]) -> UiSession<DummyRenderer> {
    test_session_with_preset(platform, viewport, WorkspacePreset::initial(platform, false))
}

pub(super) fn test_session_with_preset(platform: Platform, viewport: [u32; 2], preset: WorkspacePreset) -> UiSession<DummyRenderer> {
    let mut session = UiSession::blank_localized(
        DummyRenderer::default(),
        viewport,
        platform,
        Localizer::shared(UiLanguage::English),
    )
    .unwrap();
    let layout = preset.layout(platform);
    let capture = WorkspaceCapture::from_template(&layout).unwrap();
    let prepared = PreparedWorkspace::new(capture).unwrap();
    let _ = session.adopt_workspace(prepared).unwrap();
    let _ = session.finish_workspace_startup();
    session.set_host_attention(true);
    session
}

fn test_session() -> UiSession<DummyRenderer> {
    test_session_for(Platform::Gtk)
}

pub(super) fn snap_from(session: &mut UiSession<DummyRenderer>, prev: Option<&UiSnapshot>, seq: u64) -> Arc<UiSnapshot> {
    Arc::new(published_snapshot(session, prev, seq))
}

pub(super) fn snapshot_of(session: &mut UiSession<DummyRenderer>) -> UiSnapshot {
    published_snapshot(session, None, 0)
}

fn published_snapshot(session: &mut UiSession<DummyRenderer>, prev: Option<&UiSnapshot>, seq: u64) -> UiSnapshot {
    let change = UiChange {
        revision: session.state().revision,
        regions: regions::ALL,
        ..Default::default()
    };
    match prev {
        Some(p) => p.publish_session(session, change, seq),
        None => {
            let base = UiSnapshot::from_state(session.state(), change, 0);
            base.publish_session(session, change, seq)
        }
    }
}

#[test]
fn workspace_host_resolves_illustrator_targets_and_optimistic_divider_drag_reconciles() {
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    let snap0 = snap_from(&mut session, None, 0);
    assert!(host.update_snapshot(snap0.clone(), 0));

    let built0 = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);
    assert!(!built0.still_backdrops.is_empty());
    assert!(!built0.need_full_cache);
    assert!(!built0.need_subsurface_sync);

    let grip = host.target_arr(TargetQuery::Grip(Panel::Layers)).expect("grip:layers target");
    assert!(grip[2] >= 20.0 && grip[3] >= 20.0);

    let edge = host
        .target_arr(TargetQuery::RightColumnEdge)
        .expect("edge:right-column target");
    let zen = host.target_arr(TargetQuery::Zen).expect("zen target");
    assert!(zen[2] > 0.0 && zen[3] > 0.0);

    let start = [edge[0] + edge[2] * 0.5, edge[1] + edge[3] * 0.5];
    let down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        start,
        [1600.0, 1000.0],
        1_000_000,
    );
    assert!(down.consumed);
    assert!(host.has_active_drag());
    assert!(down
        .ui_actions()
        .any(|a| matches!(a, UiAction::DragDivider { phase: ContactPhase::Down, .. })));

    let moved_pos = [start[0] - 80.0, start[1]];
    let moved = host.pointer_event(
        ContactPhase::Move,
        PointerButton::Primary,
        moved_pos,
        [1600.0, 1000.0],
        9_000_000,
    );
    assert!(moved.needs_rebuild);
    let built_moving = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 9_000_000);
    assert!(built_moving.need_full_cache);
    let edge_moved = host.target_arr(TargetQuery::RightColumnEdge).unwrap();
    assert!(
        edge_moved[0] < edge[0] - 40.0,
        "optimistic divider drag should move column immediately without owner ack: before={} after={}",
        edge[0],
        edge_moved[0]
    );

    let up = host.pointer_event(
        ContactPhase::Up,
        PointerButton::Primary,
        moved_pos,
        [1600.0, 1000.0],
        17_000_000,
    );
    assert!(host.has_active_drag());
    for action in down.into_ui_actions().chain(moved.into_ui_actions()).chain(up.into_ui_actions()) {
        let _ = session.dispatch(action);
    }

    let stale_snap = snap_from(&mut session, Some(&snap0), 0);
    host.update_snapshot(stale_snap.clone(), 18_000_000);
    assert!(host.has_active_drag());

    let acked_snap = snap_from(&mut session, Some(&stale_snap), 10);
    host.update_snapshot(acked_snap, 20_000_000);
    assert!(!host.has_active_drag());
}

#[test]
fn panel_drag_publishes_mounted_transform_and_drop_hint() {
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    let snap0 = snap_from(&mut session, None, 0);
    host.update_snapshot(snap0.clone(), 0);
    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);

    let grip = host.target_arr(TargetQuery::GroupGrip(Panel::Layers)).unwrap();
    let start = [grip[0] + grip[2] * 0.5, grip[1] + grip[3] * 0.5];
    let down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        start,
        [1600.0, 1000.0],
        1_000_000,
    );
    assert!(down.ui_actions().any(|a| matches!(
        a,
        UiAction::DragWorkspace {
            item: DockItem::Group { .. },
            phase: ContactPhase::Down,
            ..
        }
    )));

    let target = [800.0, 500.0];
    let mv = host.pointer_event(
        ContactPhase::Move,
        PointerButton::Primary,
        target,
        [1600.0, 1000.0],
        9_000_000,
    );
    let group = session.state().workspace.layout.panel_group(Panel::Layers).unwrap();
    let tx_id = host.latest_layout().group_grip_transform(group).unwrap();
    let moving = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 9_000_001);
    let offset = moving.scene.transforms.get(tx_id).unwrap().translation;
    assert_ne!(tx_id, TransformId::ROOT);
    assert!((offset[0] - (target[0] - start[0])).abs() < 0.1);
    assert!((offset[1] - (target[1] - start[1])).abs() < 0.1, "offset={offset:?} start={start:?} target={target:?} grip={grip:?}");
    let moved_grip = host.target_arr(TargetQuery::GroupGrip(Panel::Layers)).unwrap();
    assert!((moved_grip[0] - grip[0] - offset[0]).abs() < 0.1);
    assert!((moved_grip[1] - grip[1] - offset[1]).abs() < 0.1);

    for action in down.into_ui_actions().chain(mv.into_ui_actions()) {
        let _ = session.dispatch(action);
    }
    let snap1 = snap_from(&mut session, Some(&snap0), 1);
    assert!(snap1.workspace_update.drag.is_some());
    host.update_snapshot(snap1, 10_000_000);
    let built = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 10_000_000);
    assert!(built.need_full_cache);
    assert!(built
        .scene
        .display_list
        .commands
        .iter()
        .any(|c| matches!(c, DrawCmd::GlassPanel { mode: GlassMode::MovingOwnsBlur, .. })));
}

#[test]
fn launch_cover_shows_the_chosen_capy_with_a_bar_that_follows_progress_and_bypasses_or_reveals() {
    use layer_ui::{LAUNCH_REVEAL_MS, LaunchView};
    const MS: u64 = 1_000_000;
    let covering = |progress: f32| LaunchView { visible: true, finished: false, revealing: false, frame: None, progress };
    let viewport = [1200.0, 800.0];
    let mut session = test_session();
    let mut snap = snapshot_of(&mut session);
    snap.launch = covering(0.0);
    Arc::make_mut(&mut snap.settings).settings.zen_icon = layer_ui::ZenIcon::Sleeping;
    let platform = snap.settings.platform;
    let mark = layer_ui::ZenIcon::Sleeping.launch_mark();
    let capy = |built: &crate::BuiltScene| built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
        DrawCmd::Icon { icon, rect, .. } if icon.as_str() == mark.icon && rect.width > 100.0 => Some(*rect),
        _ => None,
    });
    let size = layer_ui::launch_mark_size(viewport);
    let trough = (size * layer_ui::LAUNCH_BAR_WIDTH_RATIO).round();
    let bar = ctk_scene::Rect::new(((viewport[0] - trough) * 0.5).round(),
        (viewport[1] * 0.5 + size * (mark.ink_bottom - 0.5) + layer_ui::LAUNCH_CAPTION_GAP).round(), trough, layer_ui::LAUNCH_BAR_HEIGHT);
    let bar_widths = |built: &crate::BuiltScene| -> Vec<f32> {
        built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::QuadSdf { rect, .. } if rect.x == bar.x && rect.y == bar.y && rect.height == bar.height => Some(rect.width),
            _ => None,
        }).collect()
    };
    let mut host = WorkspaceHost::new();
    host.update_snapshot(Arc::new(snap.clone()), 0);
    let start = 1_000;
    let first = host.build_scene(viewport, 1.0, Some(false), start);
    assert_eq!(capy(&first), Some(ctk_scene::Rect::new((viewport[0] - size) * 0.5, (viewport[1] - size) * 0.5, size, size)));
    assert!(!first.animating);
    assert_eq!(bar_widths(&first), vec![trough], "an unstarted launch draws only the trough");
    let zen = host.target_rect(TargetQuery::Zen).expect("the workspace stays mounted under the cover");
    let at = [zen.x + zen.width * 0.5, zen.y + zen.height * 0.5];
    let click = |host: &mut WorkspaceHost, t: u64| {
        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, viewport, t);
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, at, viewport, t + MS);
        assert!(down.consumed);
        down.ui_actions().chain(up.ui_actions()).any(|a| matches!(a, UiAction::Invoke { command: CommandId::ZenMode }))
    };
    let _ = host.pointer_hover(Some(at), start + MS);
    host.tick_timers(start + MS + ctk::TOOLTIP_DELAY_NS);
    assert!(host.active_tooltip_popup().is_none(), "nothing under the cover shows a tooltip");
    assert_eq!(host.hit_probe(&[at])[0].as_deref().map(|hit| hit.contains("LaunchCover")), Some(true));
    assert!(!click(&mut host, start + 2 * MS), "a click on the cover reaches nothing beneath it");
    assert_eq!(host.next_timer_ns(), None, "the cover waits on nothing but the launch");

    let mut previous = 0.0;
    for progress in [0.2, 0.5, 0.9] {
        snap.launch = covering(progress);
        host.update_snapshot(Arc::new(snap.clone()), start + 3 * MS);
        let widths = bar_widths(&host.build_scene(viewport, 1.0, Some(false), start + 3 * MS));
        let fraction = layer_ui::launch_bar_fraction(platform, progress);
        assert_eq!(widths, vec![trough, (trough * fraction).round()], "the fill follows progress {progress}");
        assert!(widths[1] >= previous, "the fill never shrinks");
        previous = widths[1];
    }

    let reveal = start + 1_000 * MS;
    snap.launch = LaunchView { visible: false, finished: true, revealing: true, frame: None, progress: 1.0 };
    host.update_snapshot(Arc::new(snap.clone()), reveal);
    let revealed = host.build_scene(viewport, 1.0, Some(false), reveal);
    assert!(capy(&revealed).is_some());
    assert_eq!(bar_widths(&revealed), vec![trough, trough], "the bar is full as the reveal starts");
    assert!(click(&mut host, reveal + MS), "the same click lands once the reveal starts");
    let midway = host.build_scene(viewport, 1.0, Some(false), reveal + LAUNCH_REVEAL_MS * MS / 2);
    assert!(capy(&midway).is_some() && midway.animating);
    assert!(capy(&host.build_scene(viewport, 1.0, Some(false), reveal + LAUNCH_REVEAL_MS * MS)).is_none());

    let mut host = WorkspaceHost::new();
    snap.launch = LaunchView { visible: false, finished: false, revealing: false, frame: None, progress: 0.0 };
    host.update_snapshot(Arc::new(snap.clone()), 0);
    assert!(capy(&host.build_scene(viewport, 1.0, Some(false), start)).is_none(), "a blocked launch drops the cover at once");
    snap.launch = covering(0.0);
    host.update_snapshot(Arc::new(snap), start + MS);
    assert!(capy(&host.build_scene(viewport, 1.0, Some(false), start + MS)).is_some(), "the unfinished launch covers again");
}

#[test]
fn zen_toggle_samples_opacity_and_hit_visibility_on_each_app_frame() {
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    let snap0 = snap_from(&mut session, None, 0);
    host.update_snapshot(snap0.clone(), 0);
    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);

    let zen = host.target_arr(TargetQuery::Zen).unwrap();
    let zc = [zen[0] + zen[2] * 0.5, zen[1] + zen[3] * 0.5];
    let down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        zc,
        [1600.0, 1000.0],
        1_000_000,
    );
    assert!(down.consumed);
    assert!(down.ui_actions().next().is_none());
    let click = host.pointer_event(
        ContactPhase::Up,
        PointerButton::Primary,
        zc,
        [1600.0, 1000.0],
        2_000_000,
    );
    assert!(click.ui_actions().any(|a| matches!(
        a,
        UiAction::Invoke {
            command: CommandId::ZenMode
        }
    )));
    for a in click.into_ui_actions() {
        session.dispatch(a).unwrap();
    }
    let snap1 = snap_from(&mut session, Some(&snap0), 1);
    assert!(snap1.layout.workspace.zen_mode);
    host.update_snapshot(snap1.clone(), 10_000_000);
    let built = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 10_000_000);
    assert!(built.animating);
    assert!(!built.motion.is_active());
    assert_eq!(built.scene.effects.effective_opacity(built.zen_effect), 1.0);
    let mid = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 10_000_000 + ZEN_FADE_DURATION_NS / 2);
    let op_mid = mid.scene.effects.effective_opacity(mid.zen_effect);
    assert!(mid.animating && op_mid > 0.01 && op_mid < 0.99, "mid opacity={op_mid}");
    assert!(host.target_rect(TargetQuery::MainMenu).is_some());
    let end = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 10_000_000 + ZEN_FADE_DURATION_NS.max(control_state_ns()) + 1_000_000);
    assert!(!end.animating);
    assert_eq!(end.scene.effects.effective_opacity(end.zen_effect), 0.0);
    assert!(host.target_rect(TargetQuery::MainMenu).is_none());
    assert!(!end.motion.is_active());
    host.bind_glass_receipt(10);
    assert!(host.ack_chrome_presented(10));
    let settled = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 10_000_000 + ZEN_FADE_DURATION_NS + 3_000_000);
    assert!(!settled.need_full_cache);

    let start = 10_000_000 + ZEN_FADE_DURATION_NS + 10_000_000;
    let zen = host.target_rect(TargetQuery::Zen).unwrap();
    let point = [zen.x + zen.width * 0.5, zen.y + zen.height * 0.5];
    host.pointer_event(ContactPhase::Down, PointerButton::Primary, point, [1600., 1000.], start);
    let restored = host.pointer_event(ContactPhase::Up, PointerButton::Primary, point, [1600., 1000.], start + 1_000_000);
    assert!(restored.ui_actions().any(|a| matches!(a, UiAction::Invoke { command: CommandId::ZenMode })));
    for action in restored.into_ui_actions() { session.dispatch(action).unwrap(); }
    let snap2 = snap_from(&mut session, Some(&snap1), 2);
    assert!(!snap2.layout.workspace.zen_mode);
    host.update_snapshot(snap2.clone(), start + 2_000_000);
    let midpoint = host.build_scene([1600., 1000.], 1., Some(true), start + 2_000_000 + ZEN_FADE_DURATION_NS / 2);
    let done_time = start + 3_000_000 + ZEN_FADE_DURATION_NS;
    let done = host.build_scene([1600., 1000.], 1., Some(true), done_time);
    assert_eq!(done.scene.effects.effective_opacity(done.zen_effect), 1.);
    let layout = host.latest_layout();
    let geometry = layout.header_geometry.as_ref().unwrap();
    let header = &snap2.layout.workspace.layout.header;
    let item = geometry.items.iter().find(|item| {
        header.entry(item.id).is_ok_and(|entry| matches!(entry.item, layer_ui::HeaderItem::MenuLabels | layer_ui::HeaderItem::Workspaces | layer_ui::HeaderItem::DocumentTitle))
            && !geometry.bars.iter().any(|bar| bar.items.contains(&item.id))
    }).expect("a real configured standalone pill outside the indexed bars");
    let pill = layer_ui_kit::bounds_to_rect(item.bounds);
    let mode = |frame: &crate::BuiltScene, rect| frame.scene.display_list.commands.iter().find_map(|cmd| match cmd {
        DrawCmd::GlassPanel { rect: local, transform, mode, .. } if world_rect_of_cmd(&frame.scene, *local, *transform) == rect => Some(*mode),
        _ => None,
    });
    let embedded = |frame: &crate::BuiltScene, rect| frame.still_backdrops.iter().any(|backdrop| backdrop.rect == rect);
    assert_eq!(mode(&midpoint, pill), Some(GlassMode::MovingOwnsBlur));
    assert!(!embedded(&midpoint, pill));
    assert_eq!(mode(&midpoint, zen), Some(GlassMode::StillContentBlur));
    assert!(embedded(&midpoint, zen));
    assert_eq!(mode(&done, pill), Some(GlassMode::MovingOwnsBlur), "standalone configured pill must await the same handoff as header bars");
    assert!(embedded(&done, pill) && done.need_subsurface_sync);
    host.bind_glass_receipt(20);
    host.ack_chrome_presented(19);
    let awaiting = host.build_scene([1600., 1000.], 1., Some(true), done_time + 1_000_000);
    assert_eq!(mode(&awaiting, pill), Some(GlassMode::MovingOwnsBlur));
    assert!(host.ack_chrome_presented(20));
    let final_frame = host.build_scene([1600., 1000.], 1., Some(true), done_time + 2_000_000);
    assert_eq!(mode(&final_frame, pill), Some(GlassMode::StillContentBlur));
    assert!(embedded(&final_frame, pill));
    assert_eq!(mode(&final_frame, zen), Some(GlassMode::StillContentBlur));
    assert!(!final_frame.need_full_cache);
}

#[test]
fn bubble_homing_samples_paint_hit_and_accessibility_in_one_app_frame() {
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    let viewport = [1600., 1000.];
    let send = |session: &mut UiSession<DummyRenderer>, grab, phase, position| {
        session.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab, phase, position, viewport, velocity: None } }).unwrap();
    };
    let source = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } };
    for (phase, pos) in [(ContactPhase::Down, [120., 200.]), (ContactPhase::Move, [400., 300.]), (ContactPhase::Up, [400., 300.])] {
        send(&mut session, source, phase, pos);
    }
    let mut snap = snap_from(&mut session, None, 1);
    let bubble_id = snap.bubbles[0].view.id;
    let radius = snap.bubbles[0].view.face[0] * 0.5;
    let start = snap.bubble_placements.iter().find(|p| p.id == bubble_id).unwrap().center;
    host.set_accessibility_active(true);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene(viewport, 1., Some(true), 0);
    let grab = BubbleGrab::Rim { id: bubble_id };
    send(&mut session, grab, ContactPhase::Down, [start[0] + radius, start[1]]);
    let target = [start[0] + 100., layer_ui::HEADER_HEIGHT * 0.5];
    send(&mut session, grab, ContactPhase::Move, target);
    let mut last = start;
    let mut samples = 0;
    for step in 1..=16 {
        let now = step * 8_333_333;
        session.step_bubbles(now);
        snap = snap_from(&mut session, Some(&snap), step + 1);
        let placement = *snap.bubble_placements.iter().find(|p| p.id == bubble_id).unwrap();
        assert!(placement.lifted && placement.homing);
        if placement.center != last { samples += 1; }
        last = placement.center;
        host.update_snapshot(snap.clone(), now);
        let built = host.build_scene(viewport, 1., Some(true), now);
        let rect = host.target_rect(TargetQuery::Bubble(bubble_id)).unwrap();
        let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        assert!(center.into_iter().zip(placement.center).all(|(a, b)| (a - b).abs() < 0.01),
            "painted center {center:?} must be the shared Desk's sample {:?}, without another spring", placement.center);
        let id = format!("bubble-{bubble_id}");
        let tree = host.build_accessibility_tree();
        let node = tree.nodes.iter().find(|(_, n)| n.author_id() == Some(id.as_str())).unwrap();
        let actual = node.1.bounds().expect("bubble accessible bounds");
        let expected = ctk::a11y::ak_rect(rect);
        assert!([actual.x0, actual.y0, actual.x1, actual.y1].into_iter().zip([expected.x0, expected.y0, expected.x1, expected.y1])
            .all(|(a, b)| (a - b).abs() < 0.001));
        assert!(glass_transform_at(&built.scene, rect).is_some());
        assert!(!built.motion.is_active());
        host.build_scene(viewport, 1., Some(true), now + 1_000_000);
        assert_eq!(host.target_rect(TargetQuery::Bubble(bubble_id)), Some(rect));
    }
    assert!(samples > 1, "the owner supplies intermediate homing samples");
    send(&mut session, grab, ContactPhase::Up, target);
    host.update_snapshot(snap_from(&mut session, Some(&snap), 18), 150_000_000);
    host.build_scene(viewport, 1., Some(true), 150_000_000);
    assert!(host.target_rect(TargetQuery::Bubble(bubble_id)).is_none());
}

fn collapse_layers_column(session: &mut UiSession<DummyRenderer>) -> u32 {
    let layers_group = session
        .state()
        .workspace
        .layout
        .panel_group(Panel::Layers)
        .unwrap();
    session
        .dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnCollapsed {
                group: layers_group,
                collapsed: true,
            },
        })
        .unwrap();
    layers_group
}

fn collapse_layers_column_with_drawers(session: &mut UiSession<DummyRenderer>) -> u32 {
    let layers_group = collapse_layers_column(session);
    let col_id = session.state().workspace.layout.collapsed_column_for_group(layers_group).unwrap();
    session
        .dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnDrawers {
                column: col_id,
                drawers: true,
            },
        })
        .unwrap();
    layers_group
}

#[test]
fn collapsed_icon_and_grip_keep_the_held_contact_for_drag() {
    use ctk::{MouseButton, PointerSource, LONG_PRESS_NS};

    let mut session = test_session();
    let group = collapse_layers_column(&mut session);
    let column = session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
    let snapshot = snap_from(&mut session, None, 1);
    let vp = [1600., 1000.];
    let mut missing = Vec::new();
    for source in [PointerSource::Touch { id: 7 }, PointerSource::Pen { tool_id: 3 }, PointerSource::Mouse { button: MouseButton::Primary }] {
        for item in [DockItem::Panel { panel: Panel::Layers }, DockItem::Column { column }] {
            let mut host = WorkspaceHost::new();
            host.update_snapshot(snapshot.clone(), 0);
            host.build_scene(vp, 1., Some(true), 0);
            let rect = match item {
                DockItem::Panel { panel } => host.target_rect(TargetQuery::Collapsed(panel)).unwrap(),
                _ => layer_ui_kit::bounds_to_rect(host.resolved_layout().unwrap().collapsed.iter().find(|c| c.id == column).unwrap().grip),
            };
            let origin = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            let point = [origin[0] - 48.0, origin[1] - 12.0];
            let down = host.contact(source, ContactPhase::Down, origin, vp, 1);
            assert!(down.consumed && host.has_pointer_capture(), "{source:?} {item:?}");
            let held = host.tick_timers(1 + LONG_PRESS_NS);
            let moved = host.contact(source, ContactPhase::Move, point, vp, 2 + LONG_PRESS_NS);
            let released = host.contact(source, ContactPhase::Up, point, vp, 3 + LONG_PRESS_NS);
            let phases: Vec<_> = [down, held, moved, released].into_iter().flat_map(|out| out.into_ui_actions()).filter_map(|action| {
                if let UiAction::DragWorkspace { item: dragged, phase, .. } = action {
                    assert_eq!(dragged, item);
                    Some(phase)
                } else { None }
            }).collect();
            if phases != [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up] || host.active_menu_popup().is_some() || host.has_pointer_capture() {
                missing.push((source, item, phases));
            }
        }
    }
    assert!(missing.is_empty(), "lost held drags: {missing:?}");
}

#[test]
fn collapsed_rail_context_follows_the_column_panel_and_workspace() {
    use layer_ui::ContextTarget;

    let mut session = test_session();
    let group = collapse_layers_column(&mut session);
    let column = session.state().workspace.layout.collapsed_column_for_group(group).unwrap();
    let viewport = [1600.0, 1000.0];
    let mut host = WorkspaceHost::new();
    let first = snap_from(&mut session, None, 1);
    host.update_snapshot(first.clone(), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);

    let matches_menu = |host: &WorkspaceHost, model: layer_ui::ContextMenu| {
        let popup = host.active_menu_popup().expect("rail menu");
        assert!(matches!(&popup.kind, ctk::PopupKind::Menu { title, .. } if title == &model.title));
        assert!(popup.items.iter().map(|i| (&i.label, i.selected.map(ctk::ChoiceIndicator::active), &i.action)).eq(
            model.sections.iter().flatten().map(|i| (&i.label, i.selected, &i.action))));
    };
    let icon = host.target_rect(TargetQuery::Collapsed(Panel::Layers)).unwrap();
    let point = [icon.x + icon.width * 0.5, icon.y + icon.height * 0.5];
    assert!(host.secondary_click(point, 1).popup_changed);
    matches_menu(&host, session.context_menu(ContextTarget::Panel { panel: Panel::Layers }).unwrap());

    session.configure_workspace_manager(layer_ui::ManagedWorkspace {
        id: "other".into(), name: "Other".into(), baseline: session.state().workspace.layout.clone(),
        choices: vec![], switcher: vec![],
    }).unwrap();
    let other = snap_from(&mut session, Some(&first), 2);
    assert_ne!(other.layout.workspace_id, first.layout.workspace_id);
    host.update_snapshot(other.clone(), 2);
    assert!(host.active_menu_popup().is_none());
    host.build_scene(viewport, 1.0, Some(true), 2);

    let empty = host.resolved_layout().unwrap().collapsed.iter().find(|c| c.id == column).unwrap().empty;
    let point = [empty.x + empty.width * 0.5, empty.y + empty.height * 0.5];
    assert!(host.touch_event(10, ContactPhase::Down, point, viewport, 3).consumed);
    let due = host.next_timer_ns().expect("touch hold on rail");
    assert!(host.tick_timers(due).popup_changed);
    matches_menu(&host, session.context_menu(ContextTarget::Column { column }).unwrap());
    assert!(host.touch_event(10, ContactPhase::Up, point, viewport, due + 1).ui_actions().next().is_none());
    session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: false } }).unwrap();
    host.update_snapshot(snap_from(&mut session, Some(&other), 3), due + 2);
    assert!(host.active_menu_popup().is_none());
}

#[test]
fn workspace_and_drawing_switches_cross_fade_the_chrome_into_a_layout_that_takes_input_at_once() {
    let mut session = test_session();
    let group = collapse_layers_column(&mut session);
    let viewport = [1600.0, 1000.0];
    let fast = layer_ui_kit::theme::CAPY_METRICS.motion.fast.as_nanos() as u64;
    let manage = |session: &mut UiSession<DummyRenderer>, id: &str| session.configure_workspace_manager(layer_ui::ManagedWorkspace {
        id: id.into(), name: id.into(), baseline: session.state().workspace.layout.clone(), choices: vec![], switcher: vec![],
    }).unwrap();
    let mut host = WorkspaceHost::new();
    let mut compositor = ctk::CompositorMotionState::new();
    let unnamed = snap_from(&mut session, None, 1);
    host.update_snapshot(unnamed.clone(), 0);
    manage(&mut session, "collapsed");
    let first = snap_from(&mut session, Some(&unnamed), 2);
    host.update_snapshot(first.clone(), 1);
    assert!(!compositor.sync_from(&host.build_scene(viewport, 1.0, Some(true), 1).motion), "adopting the first workspace is not a switch");
    assert!(host.target_rect(TargetQuery::Collapsed(Panel::Layers)).is_some());

    manage(&mut session, "expanded");
    session.dispatch(UiAction::Customize { action: CustomizationAction::SetColumnCollapsed { group, collapsed: false } }).unwrap();
    let switched = snap_from(&mut session, Some(&first), 3);
    host.update_snapshot(switched.clone(), 10);
    assert!(compositor.sync_from(&host.build_scene(viewport, 1.0, Some(true), 10).motion), "a workspace switch cross-fades");
    assert!(host.target_rect(TargetQuery::Collapsed(Panel::Layers)).is_none());
    let tab = host.target_rect(TargetQuery::Tab(Panel::Layers)).expect("the new layout's layers tab");
    assert!(host.secondary_click([tab.x + tab.width * 0.5, tab.y + tab.height * 0.5], 11).popup_changed,
        "the first frame of the new layout takes input while the old chrome fades out");
    compositor.begin_cross_fade(20);
    assert!(compositor.cross_fade_opacity(20 + fast - 1).is_some());
    assert_eq!(compositor.cross_fade_opacity(20 + fast), None, "the switch settles within the fast token");
    assert!(!compositor.sync_from(&host.build_scene(viewport, 1.0, Some(true), 30).motion), "a rebuild does not fade again");

    let with_drawing = |active: &str| {
        let mut snap = (*switched).clone();
        Arc::make_mut(&mut snap.document).tabs = ["photo", "sketch"].map(|id| layer_ui::DocumentTab {
            id: id.into(), title: id.into(), active: id == active, modified: false, location: String::new(), width: 1000, height: 1000,
        }).into();
        Arc::new(snap)
    };
    host.update_snapshot(with_drawing("photo"), 40);
    host.update_snapshot(with_drawing("sketch"), 50);
    assert!(compositor.sync_from(&host.build_scene(viewport, 1.0, Some(true), 50).motion), "a drawing tab switch cross-fades");
    host.update_snapshot(with_drawing("sketch"), 60);
    assert!(!compositor.sync_from(&host.build_scene(viewport, 1.0, Some(true), 60).motion));

    host.set_reduced_motion(true);
    host.update_snapshot(with_drawing("photo"), 70);
    assert!(!compositor.sync_from(&host.build_scene(viewport, 1.0, Some(true), 70).motion), "reduced motion switches at once");
}

#[test]
fn panel_tab_secondary_click_and_long_press_open_its_contact_menu() {
    use layer_ui::{ContextTarget, MenuAnchor};
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
    let viewport = [1440.0, 900.0];
    let mut host = WorkspaceHost::new();
    host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    let target = ContextTarget::Panel { panel: Panel::Palettes };
    assert_eq!((target.presentation().has_arrow, target.presentation().anchor), (true, MenuAnchor::Contact));
    let expected = session.context_menu(target).unwrap();
    let tab = host.target_rect(TargetQuery::Tab(Panel::Palettes)).unwrap();
    let point = [tab.x + tab.width * 0.5, tab.y + tab.height * 0.5];
    let opened = |host: &WorkspaceHost| {
        let popup = host.active_menu_popup().expect("tab menu");
        assert!(matches!(&popup.kind, ctk::PopupKind::Menu { title, .. } if *title == expected.title));
        assert!(popup.items.iter().map(|i| (&i.label, &i.action)).eq(expected.sections.iter().flatten().map(|i| (&i.label, &i.action))));
        assert_eq!(popup.anchor_rect, ctk::overlay::pointer_anchor(point));
        let scene = host.popup_scene(ctk::PopupSlot::Menu, Some(true), 1.0).unwrap();
        assert!(scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Popover { outline, .. } if outline.pointer.is_some())));
    };
    assert!(host.secondary_click(point, 1).popup_changed);
    opened(&host);
    assert!(host.close_menu_popup());

    assert!(host.touch_event(7, ContactPhase::Down, point, viewport, 10).consumed);
    let due = host.next_timer_ns().expect("touch hold on the tab");
    assert!(host.tick_timers(due).popup_changed);
    opened(&host);
    assert!(host.touch_event(7, ContactPhase::Up, point, viewport, due + 1).ui_actions().next().is_none());
    let item = host.active_menu_popup().unwrap().items.iter()
        .find(|i| i.is_interactive() && i.submenu.is_empty() && i.action.is_some()).expect("an action item").clone();
    let clicked = host.popup_pointer_click(host.menu_row_center(item.rect));
    assert!(clicked.ui_actions().any(|a| Some(a) == item.action.as_ref()));
    assert!(host.active_menu_popup().is_none());
}

#[test]
fn clicking_a_finger_drawing_button_opens_its_choices_beneath_it_and_a_choice_sets_finger_drawing() {
    use layer_ui::{ContextTarget, DrawerAnchor, FingerDrawing, HeaderAction, HeaderItem, HeaderZone, ToolbarControl};
    let viewport = [1440.0, 900.0];
    let finger = ToolbarControl::Command { command: CommandId::OneFingerDrag };
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
    session.dispatch(HeaderAction::Add { zone: HeaderZone::Left, before: None, item: HeaderItem::Tool { control: finger } }.action()).unwrap();
    let header = session.state().workspace.layout.header.entries().find(|entry| entry.item == HeaderItem::Tool { control: finger }).unwrap().id;
    let mut host = WorkspaceHost::new();
    host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    let layout = host.latest_layout().clone();
    let tile = layout.hits.iter().find_map(|(rect, hit)| match layout.parts.panel(*hit) {
        Some((Panel::Commands, PanelPart::ToolbarTile { tile_id, control })) if control == finger =>
            Some((DrawerAnchor::Tile { panel: Panel::Commands, tile: tile_id }, *rect)),
        _ => None,
    }).expect("the top toolbar leads with the finger drawing tile");
    let item = layout.hits.iter().find_map(|(rect, hit)| match layout.parts.header(*hit) {
        Some(crate::header::HeaderPart::Item { id, .. }) if id == header => Some((DrawerAnchor::Header { id }, *rect)),
        _ => None,
    }).expect("the title bar shows the finger drawing item");
    for (step, (anchor, rect)) in [tile, item].into_iter().enumerate() {
        let now = step as u64 * 1_000_000_000;
        let expected = session.context_menu(ContextTarget::ToolVariants { anchor }).unwrap();
        let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        host.pointer_event(ContactPhase::Down, PointerButton::Primary, center, viewport, now + 10);
        let clicked = host.pointer_event(ContactPhase::Up, PointerButton::Primary, center, viewport, now + 20);
        assert!(clicked.ui_actions().next().is_none(), "clicking {anchor:?} opens its choices instead of acting");
        let popup = host.active_menu_popup().expect("finger drawing menu").clone();
        assert!(popup.items.iter().map(|i| (&i.label, &i.action)).eq(expected.sections.iter().flatten().map(|i| (&i.label, &i.action))));
        assert_eq!(popup.items.iter().filter(|i| i.selected.is_some_and(ctk::ChoiceIndicator::active)).count(), 1);
        assert_eq!(popup.anchor_rect, ctk::overlay::pointer_anchor([center[0], rect.max_y()]), "the menu hangs beneath {anchor:?}");
        let current = session.state().settings.finger_drawing;
        let (index, mode) = FingerDrawing::ALL.into_iter().enumerate().find(|(_, mode)| *mode != current).unwrap();
        for action in host.popup_pointer_click(host.menu_row_center(popup.items[index].rect)).into_ui_actions() {
            session.dispatch(action).unwrap();
        }
        assert_eq!(session.state().settings.finger_drawing, mode, "choosing from {anchor:?} sets finger drawing");
        assert!(host.active_menu_popup().is_none());
        host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 2 + step as u64), now + 30);
        host.build_scene(viewport, 1.0, Some(true), now + 40);
    }
}

#[test]
fn double_clicking_a_tool_button_runs_its_declared_action_within_the_double_click_interval() {
    use layer_ui::{ColorPickerAction, DrawerAnchor, HeaderAction, HeaderItem, HeaderZone, ToolbarControl};
    let viewport = [1440.0, 900.0];
    let hand = ToolbarControl::Command { command: CommandId::Hand };
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
    for control in [ToolbarControl::ColorPicker, hand] {
        session.dispatch(HeaderAction::Add { zone: HeaderZone::Left, before: None, item: HeaderItem::Tool { control } }.action()).unwrap();
    }
    let header = |control| session.state().workspace.layout.header.entries().find(|entry| entry.item == HeaderItem::Tool { control }).unwrap().id;
    let (picker, navigation) = (header(ToolbarControl::ColorPicker), header(hand));
    let mut host = WorkspaceHost::new();
    host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    let layout = host.latest_layout().clone();
    let snap = layout.snapshot.clone().unwrap();
    let item = |id: u32| layout.hits.iter().find_map(|(rect, hit)|
        matches!(layout.parts.header(*hit), Some(crate::header::HeaderPart::Item { id: found, .. }) if found == id).then_some(*rect)).unwrap();
    let tile = layout.hits.iter().find_map(|(rect, hit)| match layout.parts.panel(*hit) {
        Some((panel, PanelPart::ToolbarTile { tile_id, control })) => snap.toolbar_tile(panel, tile_id, control)
            .and_then(|view| view.double_click.clone()).filter(|action| matches!(action, UiAction::DoubleClickTool { .. })).map(|action| (*rect, action)),
        _ => None,
    }).expect("a navigation tile declares its double-click");
    let buttons = [
        (item(picker), UiAction::ColorPicker { action: ColorPickerAction::Settings { anchor: DrawerAnchor::Header { id: picker } } }),
        (item(navigation), UiAction::DoubleClickTool { control: hand }),
        tile,
    ];
    let mut now = 0;
    for (rect, double) in buttons {
        let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        let mut click = |gap: u64| {
            now += gap;
            host.pointer_event(ContactPhase::Down, PointerButton::Primary, center, viewport, now);
            host.pointer_event(ContactPhase::Up, PointerButton::Primary, center, viewport, now + 1_000_000).into_ui_actions().collect::<Vec<_>>()
        };
        let first = click(1_000_000_000);
        assert!(!first.is_empty() && !first.contains(&double), "a single click activates: {first:?}");
        assert_eq!(click(100_000_000), std::slice::from_ref(&double), "a second click within the interval runs the declared action");
        let late = [click(1_000_000_000), click(ctk::DEFAULT_DOUBLE_CLICK_NS + 50_000_000)];
        assert!(late.iter().all(|actions| !actions.contains(&double)), "clicks further apart stay single: {late:?}");
    }
}

#[test]
fn holding_a_draggable_context_target_opens_its_menu_and_dragging_on_closes_it_and_carries_the_drag() {
    let viewport = [1440.0, 900.0];
    let tile = |host: &WorkspaceHost| host.latest_layout().hits.iter().find_map(|(rect, hit)| matches!(host.latest_layout().parts.panel(*hit),
        Some((_, PanelPart::ToolbarTile { control, .. })) if control.slider().is_none()).then_some(*rect));
    for query in [Some(TargetQuery::Tab(Panel::Palettes)), Some(TargetQuery::GroupGrip(Panel::Palettes)), None] {
        let name = query.map_or_else(|| "toolbar tile".to_owned(), |query| format!("{query:?}"));
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
        host.build_scene(viewport, 1.0, Some(true), 0);
        let rect = query.map_or_else(|| tile(&host), |query| host.target_rect(query)).unwrap();
        let point = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        assert!(host.touch_event(7, ContactPhase::Down, point, viewport, 10).consumed);
        let due = host.next_timer_ns().expect("touch hold on the target");
        assert!(host.tick_timers(due).popup_changed);
        assert!(host.active_menu_popup().is_some(), "holding the {name} opens its menu");
        let to = [point[0] + 80., point[1] + 60.];
        let moved: Vec<_> = host.touch_event(7, ContactPhase::Move, to, viewport, due + 1_000_000).into_ui_actions().collect();
        assert!(host.active_menu_popup().is_none(), "dragging after the hold closes the menu of the {name}");
        let released: Vec<_> = host.touch_event(7, ContactPhase::Up, to, viewport, due + 2_000_000).into_ui_actions().collect();
        let phases: Vec<_> = moved.iter().chain(&released).filter_map(|action| match action {
            UiAction::DragWorkspace { phase, .. } => Some(*phase),
            _ => None,
        }).collect();
        assert_eq!(phases, [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up], "and the drag of the {name} carries on: {moved:?}");
    }
}

#[test]
fn zoom_readout_popover_runs_shared_items_fields_and_navigation_until_escape() {
    use crate::{workspace::WorkspacePart as W, zoom::CameraField};
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
    let viewport = [1440.0, 900.0];
    let mut host = WorkspaceHost::new();
    host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    let center = |r: ctk_scene::Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];
    let click = |host: &mut WorkspaceHost, point, t| {
        host.pointer_event(ContactPhase::Down, PointerButton::Primary, point, viewport, t);
        host.pointer_event(ContactPhase::Up, PointerButton::Primary, point, viewport, t + 1)
    };
    let part = |host: &WorkspaceHost, wanted: W| host.latest_layout().hits.iter()
        .find_map(|(rect, hit)| (host.latest_layout().parts.workspace(*hit) == Some(wanted)).then_some(*rect));
    let readout = host.target_rect(TargetQuery::CanvasViewInfo).unwrap();
    let menu = session.zoom_menu();

    assert!(click(&mut host, center(readout), 1).ui_actions().next().is_none());
    let receipt = host.build_scene(viewport, 1.0, Some(true), 3).scene.hit_regions.1.expect("zoom popover receipt");
    assert!(receipt.bounds.rect.max_y() <= readout.y && receipt.bounds.pointer.is_some());
    let level = menu.menu.sections.iter().flatten().position(|i| i.action == Some(UiAction::SetZoom { zoom: 2.0 })).unwrap();
    let row = center(part(&host, W::ZoomItem(level)).unwrap());
    host.pointer_event(ContactPhase::Down, PointerButton::Primary, row, viewport, 4);
    assert!(host.pointer_event(ContactPhase::Up, PointerButton::Primary, [row[0] - 400., row[1]], viewport, 4).ui_actions().next().is_none(), "a press released off its row activates nothing");
    assert!(click(&mut host, row, 4).ui_actions().any(|a| *a == UiAction::SetZoom { zoom: 2.0 }));
    assert!(host.build_scene(viewport, 1.0, Some(true), 6).scene.hit_regions.1.is_none());

    click(&mut host, center(readout), 7);
    host.build_scene(viewport, 1.0, Some(true), 9);
    let field = part(&host, W::ZoomField(CameraField::Zoom)).expect("zoom field");
    let at = [field.x + field.width * 0.25, field.y + field.height * 0.5];
    host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, viewport, 10);
    let dragged = host.pointer_event(ContactPhase::Up, PointerButton::Primary, at, viewport, 11);
    let expected = layer_ui::NumericControl::zoom().resolve_position(1.0, 0.25) as f32;
    let action = dragged.into_ui_actions().find(|a| matches!(a, UiAction::SetZoom { .. })).expect("zoom field release");
    assert!(matches!(action, UiAction::SetZoom { zoom } if (zoom - expected).abs() < 1e-4));
    session.dispatch(action).unwrap();
    assert!((session.state().camera.zoom - expected).abs() < 1e-4);

    let rotate = menu.buttons.iter().position(|b| b.id == CommandId::RotateRight).unwrap();
    let button = center(part(&host, W::ZoomButton(rotate)).unwrap());
    let pressed = click(&mut host, button, 12);
    assert!(pressed.ui_actions().any(|a| *a == UiAction::Invoke { command: CommandId::RotateRight }));
    assert!(host.build_scene(viewport, 1.0, Some(true), 14).scene.hit_regions.1.is_some());
    let escape = KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() };
    assert!(host.key_event(&escape, 15).consumed);
    assert!(host.build_scene(viewport, 1.0, Some(true), 16).scene.hit_regions.1.is_none());
    assert_eq!(host.focused_a11y_node(), Some(crate::a11y::CANVAS_VIEW_INFO_NODE_ID));
}

#[test]
fn collapsed_column_drawer_opens_with_animation_and_settles() {
    let mut session = test_session();
    let layers_group = collapse_layers_column(&mut session);
    let column = session.state().workspace.layout.collapsed_column_for_group(layers_group).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let collapsed = snap_from(&mut session, None, 0);
    host.update_snapshot(collapsed.clone(), 0);
    host.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);

    let empty = host.resolved_layout().unwrap().collapsed.iter().find(|c| c.id == column).unwrap().empty;
    let point = [empty.x + empty.width * 0.5, empty.y + empty.height * 0.5];
    assert!(host.hit_probe(&[point])[0].as_deref().unwrap().contains("CollapsedColumnBody"));
    assert!(host.secondary_click(point, 1).popup_changed);
    let tree = host.build_accessibility_tree();
    let (_, option) = tree.nodes.iter().find(|(_, n)| n.label() == Some("Open individual panels")).unwrap();
    assert_eq!(option.toggled(), Some(accesskit::Toggled::False));
    let bounds = option.bounds().unwrap();
    let (_, menu) = host.menu_placement().unwrap();
    let pick = host.popup_pointer_click([(0.5 * (bounds.x0 + bounds.x1)) as f32 - menu.x,
                                       (0.5 * (bounds.y0 + bounds.y1)) as f32 - menu.y]);
    assert!(pick.consumed);
    for action in pick.into_ui_actions() { session.dispatch(action).unwrap(); }
    assert!(session.state().workspace.layout.column_stack(column).drawers);
    let snap0 = snap_from(&mut session, Some(&collapsed), 1);
    host.update_snapshot(snap0.clone(), 2);
    host.build_scene([1600.0, 1000.0], 1.0, Some(true), 2);

    let icon_rect = host
        .target_arr(TargetQuery::Collapsed(Panel::Layers))
        .expect("collapsed:layers icon");
    let down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        [icon_rect[0] + icon_rect[2] * 0.5, icon_rect[1] + icon_rect[3] * 0.5],
        [1600.0, 1000.0],
        1_000_000,
    );
    assert!(down.ui_actions().next().is_none());
    let click = host.pointer_event(
        ContactPhase::Up, PointerButton::Primary,
        [icon_rect[0] + icon_rect[2] * 0.5, icon_rect[1] + icon_rect[3] * 0.5],
        [1600.0, 1000.0], 2_000_000,
    );
    assert!(click.ui_actions().any(|a| matches!(
        a,
        UiAction::Customize {
            action: CustomizationAction::ToggleColumnDrawer { panel: Panel::Layers, .. }
        }
    )));
    for a in click.into_ui_actions() {
        let _ = session.dispatch(a);
    }
    let snap1 = snap_from(&mut session, Some(&snap0), 2);
    assert!(!snap1.customization.column_drawers.is_empty());
    host.update_snapshot(snap1.clone(), 10_000_000);
    let mid = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 110_000_000);
    assert!(host.has_animating_drawers() && mid.animating);
    assert!(mid.need_full_cache);
    let partial = host.target_rect(TargetQuery::Drawer).expect("revealed drawer");

    let done = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 400_000_000);
    let opened = host.target_rect(TargetQuery::Drawer).expect("open drawer");
    assert!(partial.width > 0.0 && partial.width < opened.width);
    assert!(!host.has_active_transitions());
    assert!(!host.has_animating_drawers());
    assert!(done.need_subsurface_sync);
    host.bind_glass_receipt(100);
    assert!(host.ack_chrome_presented(100));
    let settled = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 410_000_000);
    assert!(!settled.need_subsurface_sync);

    let close_pos = [icon_rect[0] + icon_rect[2] * 0.5, icon_rect[1] + icon_rect[3] * 0.5];
    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, close_pos, [1600.0, 1000.0], 420_000_000);
    assert!(down.ui_actions().next().is_none());
    let closed = host.pointer_event(ContactPhase::Up, PointerButton::Primary, close_pos, [1600.0, 1000.0], 421_000_000);
    for a in closed.into_ui_actions() { session.dispatch(a).unwrap(); }
    let snap2 = snap_from(&mut session, Some(&snap1), 3);
    assert!(snap2.customization.column_drawers.is_empty());
    host.update_snapshot(snap2, 430_000_000);
    let closing = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 530_000_000);
    assert!(closing.animating);
    let closing_rect = host.target_rect(TargetQuery::Drawer).expect("retiring drawer");
    assert!(closing_rect.width > 0.0 && closing_rect.width < opened.width);
    assert!(host.target_rect(TargetQuery::DrawerGrip(Panel::Layers)).is_none());
    let finished = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 650_000_000);
    assert!(!finished.animating);
    assert!(host.target_rect(TargetQuery::Drawer).is_none());
}

#[test]
fn layers_column_drawer_settle_restores_all_actionable_a11y_nodes_and_bounds() {
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer }).unwrap();
    let layers_group = collapse_layers_column_with_drawers(&mut session);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let snap0 = snap_from(&mut session, None, 1);
    host.update_snapshot(snap0.clone(), 0);
    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);

    session
        .dispatch(UiAction::Customize {
            action: CustomizationAction::ToggleColumnDrawer {
                group: layers_group,
                panel: Panel::Layers,
            },
        })
        .unwrap();
    let snap1 = snap_from(&mut session, Some(&snap0), 2);
    let layer_ids: Vec<u64> = snap1.document.layers.iter().map(|l| l.id).collect();
    assert!(layer_ids.len() >= 2);
    host.update_snapshot(snap1.clone(), 10_000_000);
    let mid = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 110_000_000);
    assert!(host.has_animating_drawers());
    assert!(!mid.a11y_changed);

    let done = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 400_000_000);
    assert!(!host.has_animating_drawers());
    assert!(done.a11y_changed);

    let tree = host.build_accessibility_tree();
    let find_author = |id: &str| {
        tree.nodes
            .iter()
            .find(|(_, node)| node.author_id() == Some(id))
            .map(|(_, node)| node)
    };
    let list_node = find_author("layer-list").expect("layer-list node");
    assert!(list_node.bounds().is_some(), "layer-list must have bounds after settle");
    for &lid in &layer_ids[..2] {
        let row_id = format!("layer-row-{lid}");
        let row = find_author(&row_id).unwrap_or_else(|| panic!("missing {row_id}"));
        assert!(row.bounds().is_some(), "{row_id} must have bounds after settle");
        for suffix in ["name", "selection", "visibility"] {
            let aid = format!("layer-{lid}-{suffix}");
            assert!(find_author(&aid).is_some(), "missing {aid} after settle");
        }
    }
    for aid in ["layer-new", "layer-delete", "layer-opacity", "layer-opacity-slider"] {
        assert!(find_author(aid).is_some(), "missing {aid} after settle");
    }
}

#[test]
fn measure_column_drawers_action_enables_column_drawer_drag() {
    let mut session = test_session();
    let layers_group = collapse_layers_column_with_drawers(&mut session);
    session
        .dispatch(UiAction::Customize {
            action: CustomizationAction::ToggleColumnDrawer {
                group: layers_group,
                panel: Panel::Layers,
            },
        })
        .unwrap();

    let mut host = WorkspaceHost::new();
    let snap = snap_from(&mut session, None, 1);
    let measure = crate::measure_column_drawers_action(&snap, [1600.0, 1000.0]);
    session.dispatch(measure).unwrap();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 400_000_000);

    let layout = host.latest_layout();
    let drawer = |target| matches!(layout.parts.workspace(target), Some(crate::workspace::WorkspacePart::DrawerBody {
        id: DrawerId::Column { group, .. }, ..
    }) if group == layers_group);
    let (rect, _) = layout.hits.iter().find(|(_, hit)| drawer(**hit)).unwrap();
    let gutter = (8..rect.height as usize).step_by(4).find_map(|dy| {
        let point = [rect.x + 3., rect.y + dy as f32];
        layout.hits.hit_path(point, &[]).next().is_some_and(|(hit,_)| drawer(hit.target)).then_some(point)
    }).expect("unused drawer gutter");
    let vp = [1600., 1000.];
    let to = [gutter[0] - 30., gutter[1]];
    let down = host.touch_event(8, ContactPhase::Down, gutter, vp, 401_000_000);
    assert!(down.ui_actions().next().is_none());
    let moved = host.touch_event(8, ContactPhase::Move, to, vp, 405_000_000);
    assert!(!moved.ui_actions().any(|a| matches!(a, UiAction::DragWorkspace { .. })), "a drawer moves only from its grip");
    assert!(host.touch_event(8, ContactPhase::Up, to, vp, 407_000_000).ui_actions().next().is_none());

    let grip = host.target_arr(TargetQuery::DrawerGrip(Panel::Layers)).expect("drawer:layers");
    let start = [grip[0] + grip[2] * 0.5, grip[1] + grip[3] * 0.5];
    let center = [800.0, 500.0];
    let down = host.touch_event(1, ContactPhase::Down, start, [1600.0, 1000.0], 410_000_000);
    assert!(down.consumed);
    for a in down.into_ui_actions() {
        session.dispatch(a).expect("drawer drag down must succeed");
    }
    let mv = host.touch_event(1, ContactPhase::Move, center, [1600.0, 1000.0], 426_000_000);
    for a in mv.into_ui_actions() {
        session.dispatch(a).expect("drawer drag move must succeed");
    }
    let up = host.touch_event(1, ContactPhase::Up, center, [1600.0, 1000.0], 442_000_000);
    for a in up.into_ui_actions() {
        session.dispatch(a).expect("drawer drag up must succeed");
    }
}

#[test]
fn column_drawer_grip_target_never_falls_back_to_collapsed_icon() {
    let mut session = test_session();
    let layers_group = collapse_layers_column_with_drawers(&mut session);
    let mut host = WorkspaceHost::new();
    let snap0 = snap_from(&mut session, None, 1);
    host.update_snapshot(snap0.clone(), 0);
    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);

    let collapsed = host
        .target_arr(TargetQuery::Collapsed(Panel::Layers))
        .expect("collapsed:layers icon");
    assert_eq!(
        host.target_arr(TargetQuery::DrawerGrip(Panel::Layers)),
        None
    );

    session
        .dispatch(UiAction::Customize {
            action: CustomizationAction::ToggleColumnDrawer {
                group: layers_group,
                panel: Panel::Layers,
            },
        })
        .unwrap();
    let snap1 = snap_from(&mut session, Some(&snap0), 2);
    let measure = crate::measure_column_drawers_action(&snap1, [1600.0, 1000.0]);
    session.dispatch(measure).unwrap();
    let drawer_k = DrawerId::from_anchor(snap1.customization.column_drawers[0].anchor);
    host.update_snapshot(snap1, 10_000_000);

    let mid0 = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 10_000_000);
    assert!(host.has_animating_drawers() && mid0.animating);
    assert!(host.target_rect(TargetQuery::DrawerGrip(Panel::Layers)).is_none());

    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 110_000_000);
    assert!(host.has_animating_drawers());
    let rev0 = host.drawer_revision(drawer_k).expect("revealed drawer built");
    assert!(host.target_rect(TargetQuery::DrawerGrip(Panel::Layers)).is_none());

    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 400_000_000);
    assert!(!host.has_animating_drawers());
    assert_ne!(host.drawer_revision(drawer_k), Some(rev0));
    let grip = host
        .target_arr(TargetQuery::DrawerGrip(Panel::Layers))
        .expect("settled drawer grip");
    assert_ne!(grip, collapsed);

    let start = [grip[0] + grip[2] * 0.5, grip[1] + grip[3] * 0.5];
    let down = host.touch_event(1, ContactPhase::Down, start, [1600.0, 1000.0], 410_000_000);
    assert!(down.consumed);
    assert!(down.ui_actions().any(|a| matches!(a, UiAction::DragWorkspace { .. })));
    assert!(!down.ui_actions().any(|a| matches!(
        a,
        UiAction::Customize {
            action: CustomizationAction::ToggleColumnDrawer { .. }
        }
    )));
}

#[test]
fn float_and_return_panel_drag_restores_exact_dock_placement_in_light_and_dark() {
    for dark in [false, true] {
        let mut session = test_session();
        let mut host = WorkspaceHost::new();
        let mut seq = 0u64;
        let mut snap = snap_from(&mut session, None, seq);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(dark), 0);

        let before_bands = session.state().workspace.layout.bands.clone();
        let before_floating = session.state().workspace.layout.floating.clone();
        let grip = host.target_arr(TargetQuery::Grip(Panel::Layers)).expect("grip:layers");
        let start = [grip[0] + grip[2] * 0.25, grip[1] + grip[3] * 0.5];
        let float_pt = [800.0, 500.0];

        let mut step_touch = |phase: ContactPhase, pos: [f32; 2], t: u64| -> bool {
            let out = host.touch_event(1, phase, pos, [1600.0, 1000.0], t);
            for a in out.into_ui_actions() {
                let _ = session.dispatch(a);
                seq += 1;
            }
            snap = snap_from(&mut session, Some(&snap), seq);
            host.update_snapshot(snap.clone(), t);
            let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(dark), t);
            snap.workspace_update.drag.is_some()
        };

        step_touch(ContactPhase::Down, start, 1_000_000);
        let mut dragging = false;
        for i in 1..=10 {
            let t = i as f32 / 10.0;
            dragging = step_touch(
                ContactPhase::Move,
                [
                    start[0] + (float_pt[0] - start[0]) * t,
                    start[1] + (float_pt[1] - start[1]) * t,
                ],
                (1 + i as u64) * 8_000_000,
            );
        }
        assert!(dragging);
        for i in 1..=10 {
            let t = i as f32 / 10.0;
            step_touch(
                ContactPhase::Move,
                [
                    float_pt[0] + (start[0] - float_pt[0]) * t,
                    float_pt[1] + (start[1] - float_pt[1]) * t,
                ],
                (12 + i as u64) * 8_000_000,
            );
        }
        step_touch(ContactPhase::Up, start, 200_000_000);
        assert_eq!(session.state().workspace.layout.bands, before_bands);
        assert_eq!(session.state().workspace.layout.floating, before_floating);
        assert!(!host.has_active_drag());
    }
}

fn snap_with_n_layers(base: &UiSnapshot, count: usize) -> Arc<UiSnapshot> {
    let template = base.document.layers[0].clone();
    let mut layers = Vec::with_capacity(count);
    for i in 0..count {
        let mut row = template.clone();
        row.id = 100 + i as u64;
        row.label = format!("Layer {i}");
        row.selected = i == 0;
        row.editing = i == 0;
        row.has_thumbnail = true;
        row.paint_revision = 1 + i as u64;
        layers.push(row);
    }
    let mut doc = (*base.document).clone();
    doc.layers = Arc::from(layers);
    let mut next = base.clone();
    next.document = Arc::new(doc);
    Arc::new(next)
}

#[test]
fn accessible_layer_reveal_scrolls_the_mounted_list_and_keeps_visible_rows_still() {
    let mut session = test_session();
    let snapshot = snap_with_n_layers(&snap_from(&mut session, None, 0), 100);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(snapshot, 0);
    host.build_scene([1440., 904.], 1., Some(false), 1);
    let stride = layer_ui_kit::CAPY_METRICS.layer_row_height;
    let key = crate::panel_ctx::scroll_keys::LAYERS;
    let partial = stride * 2. + layer_ui_kit::CAPY_METRICS.layer_row_height / 2.;
    assert!(host.sync_scroll_offset(key, partial));
    host.build_scene([1440., 904.], 1., Some(false), 2);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let tree = host.build_accessibility_tree();
    let node = |author| tree.nodes.iter().find(|(_, n)| n.author_id() == Some(author)).unwrap().0;
    let reveal = |host: &mut WorkspaceHost, target_node| host.apply_accessibility_action(accesskit::ActionRequest {
        action: accesskit::Action::ScrollIntoView, target_tree: accesskit::TreeId::ROOT, target_node, data: None,
    }, 2);
    let visible = reveal(&mut host, node("layer-row-103"));
    assert!(!visible.ops.iter().any(|op| matches!(op, crate::AppOutputOp::Effect(ctk::Effect::ScrollTo(..)))));
    let clipped = reveal(&mut host, node("layer-row-102"));
    assert!(clipped.ops.iter().any(|op| matches!(op, crate::AppOutputOp::Effect(ctk::Effect::ScrollTo(_, offset)) if *offset == stride * 2.)));
}

#[test]
fn virtualized_layer_list_caps_rendered_rows_and_thumbnails_at_10x_scale() {
    let mut session = test_session();
    let base = snap_from(&mut session, None, 0);
    let snap_100 = snap_with_n_layers(&base, 100);
    let snap_1000 = snap_with_n_layers(&base, 1000);

    let mut host_100 = WorkspaceHost::new();
    host_100.update_snapshot(snap_100, 0);
    let built_100 = host_100.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);

    let mut host_1000 = WorkspaceHost::new();
    host_1000.update_snapshot(snap_1000, 0);
    let built_1000 = host_1000.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);

    assert!(
        !built_1000.panels.requested_thumbnails.is_empty(),
        "visible layers must request thumbnails"
    );
    assert!(
        built_1000.panels.requested_thumbnails.len() <= MAX_POOLED_VISIBLE_ROWS,
        "requested {} thumbnails > {}",
        built_1000.panels.requested_thumbnails.len(),
        MAX_POOLED_VISIBLE_ROWS
    );
    assert_eq!(
        built_100.panels.requested_thumbnails.len(),
        built_1000.panels.requested_thumbnails.len()
    );
    assert_eq!(
        built_100.scene.display_list.commands.len(),
        built_1000.scene.display_list.commands.len()
    );

    let iters = 200u32;
    let t0 = std::time::Instant::now();
    for i in 0..iters {
        let _ = host_100.build_scene([1600.0, 1000.0], 1.0, Some(true), i as u64 * 8_000_000);
    }
    let d100 = t0.elapsed().as_nanos() as f64;
    let t1 = std::time::Instant::now();
    for i in 0..iters {
        let _ = host_1000.build_scene([1600.0, 1000.0], 1.0, Some(true), i as u64 * 8_000_000);
    }
    let d1000 = t1.elapsed().as_nanos() as f64;
    let ratio = d1000 / d100.max(1.0);
    #[cfg(not(debug_assertions))]
    assert!(
        ratio <= 1.25,
        "10x layer list build_scene ratio {ratio:.3}x exceeded 1.25x budget"
    );
    assert!(ratio < 2.0, "10x layer list ratio unexpectedly linear: {ratio:.3}x");
}

#[test]
fn optimistic_layer_opacity_and_brush_size_sliders_update_immediately_and_reconcile() {
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Customize {
        action: CustomizationAction::SetPanelVisible {
            panel: Panel::ToolSettings,
            visible: true,
        },
    });
    let mut host = WorkspaceHost::new();
    let snap0 = snap_from(&mut session, None, 0);
    host.update_snapshot(snap0.clone(), 0);
    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);

    let opacity_rect = host
        .target_arr(TargetQuery::LayerOpacitySlider)
        .expect("slider:layer-opacity");
    let down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        [
            opacity_rect[0] + opacity_rect[2] * 0.5,
            opacity_rect[1] + opacity_rect[3] * 0.5,
        ],
        [1600.0, 1000.0],
        1_000_000,
    );
    assert!(down.consumed);
    assert!(down.ui_actions().any(|a| matches!(
        a,
        UiAction::Effect {
            action: layer_ui::EffectAction::Gesture {
                phase: ContactPhase::Down,
                ..
            }
        }
    )));
    let mv = host.pointer_event(
        ContactPhase::Move,
        PointerButton::Primary,
        [
            opacity_rect[0] + opacity_rect[2] * 0.25,
            opacity_rect[1] + opacity_rect[3] * 0.5,
        ],
        [1600.0, 1000.0],
        9_000_000,
    );
    assert!(mv.needs_rebuild);
    let up = host.pointer_event(
        ContactPhase::Up,
        PointerButton::Primary,
        [
            opacity_rect[0] + opacity_rect[2] * 0.25,
            opacity_rect[1] + opacity_rect[3] * 0.5,
        ],
        [1600.0, 1000.0],
        17_000_000,
    );
    let mut seq = 0u64;
    for a in down.into_ui_actions().chain(mv.into_ui_actions()).chain(up.into_ui_actions()) {
        session.dispatch(a).unwrap();
        seq += 1;
    }
    let snap1 = snap_from(&mut session, Some(&snap0), seq + 10);
    host.update_snapshot(snap1, 20_000_000);
    assert!(!host.has_active_drag());
    assert!(session.state().layers[0].opacity < 0.4);
}

#[test]
fn virtualized_brushes_scroll_launches_compositor_fling_and_settles() {
    let mut session = test_session();
    let _ = session.dispatch(UiAction::SelectBrush { id: 1 });
    let _ = session.dispatch(UiAction::Customize {
        action: CustomizationAction::SetPanelVisible {
            panel: Panel::Brushes,
            visible: true,
        },
    });
    let mut host = WorkspaceHost::new();
    let snap0 = snap_from(&mut session, None, 0);
    host.update_snapshot(snap0, 0);
    let built0 = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);
    let list_rect = host.target_arr(TargetQuery::BrushesList).expect("list:brushes");
    assert!(!built0.scene.scrolls.is_empty());

    let x = list_rect[0] + list_rect[2] * 0.5;
    let y0 = list_rect[1] + list_rect[3] * 0.75;
    let y1 = list_rect[1] + list_rect[3] * 0.25;
    let down = host.touch_event(7, ContactPhase::Down, [x, y0], [1600.0, 1000.0], 1_000_000);
    assert!(down.consumed);
    let mv = host.touch_event(7, ContactPhase::Move, [x, y1], [1600.0, 1000.0], 25_000_000);
    assert!(mv.consumed);
    let up = host.touch_event(7, ContactPhase::Up, [x, y1], [1600.0, 1000.0], 35_000_000);
    let fling = up
        .ops.into_iter()
        .find_map(|op| match op { AppOutputOp::Effect(Effect::StartFling(f)) => Some(f), _ => None })
        .expect("brushes swipe must launch compositor scroll fling");
    let frame = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 35_000_000);
    let (mut comp, mut scene) = (frame.motion, frame.scene);
    let step1 = comp.apply_and_step(35_000_000 + 8_000_000, &mut scene);
    assert!(step1.changed);
    assert!(!step1.scroll_updates.is_empty());
    assert_eq!(step1.scroll_updates[0].0, fling.key);
}

struct PresentedList { host: WorkspaceHost, built: crate::host::BuiltScene, comp: ctk::CompositorMotionState, key: ScrollAreaKey, at: [f32; 2], pen: bool }

impl PresentedList {
    const VP: [f32; 2] = [1600.0, 1000.0];

    fn brushes(pen: bool, offset: f32) -> Self {
        let mut session = test_session();
        let _ = session.dispatch(UiAction::SelectBrush { id: 1 });
        let _ = session.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Brushes, visible: true } });
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap_from(&mut session, None, 0), 0);
        let _ = host.build_scene(Self::VP, 1.0, Some(true), 0);
        let key = crate::panel_ctx::scroll_keys::BRUSHES;
        host.sync_scroll_offset(key, offset);
        let built = host.build_scene(Self::VP, 1.0, Some(true), 1);
        let list = host.target_arr(TargetQuery::BrushesList).expect("list:brushes");
        Self { host, built, comp: ctk::CompositorMotionState::new(), key, at: [list[0] + list[2] * 0.5, list[1] + 40.0], pen }
    }

    fn scroll_id(&self) -> ctk_scene::ScrollId { self.host.latest_layout().scroll_bindings.get(&self.key).expect("brushes binding").scroll_id }

    fn contact(&mut self, phase: ContactPhase, dy: f32, t: u64) {
        let pos = [self.at[0], self.at[1] + dy];
        let out = if self.pen { self.host.pen_event(phase, pos, Self::VP, t) } else { self.host.touch_event(5, phase, pos, Self::VP, t) };
        let sid = self.scroll_id();
        for op in &out.ops {
            match op {
                AppOutputOp::Effect(Effect::ScrollTo(key, y)) if *key == self.key => self.comp.set_scroll_offset(sid, *y),
                AppOutputOp::Effect(effect) => self.comp.apply_effects(std::slice::from_ref(effect)),
                _ => {}
            }
        }
    }

    fn rebuild(&mut self, t: u64) {
        self.built = self.host.build_scene(Self::VP, 1.0, Some(true), t);
        self.comp.sync_from(&self.built.motion);
        self.comp.clear_scroll_offsets();
    }

    fn present(&mut self, t: u64) -> f32 {
        let mut scene = self.built.scene.clone();
        let step = self.comp.apply_and_step(t, &mut scene);
        for (key, y) in step.scroll_updates { self.host.sync_scroll_offset(key, y); }
        scene.scrolls.get(self.scroll_id()).expect("brushes scroll node").offset.current()[1]
    }

    fn drag(&mut self, steps: &[f32], t: &mut u64) -> Vec<(f32, f32, f32)> {
        self.contact(ContactPhase::Down, 0.0, *t);
        steps.iter().map(|dy| {
            *t += 8_000_000;
            self.contact(ContactPhase::Move, *dy, *t);
            let (shown, live) = (self.host.scroll_offset(self.key), self.present(*t));
            self.rebuild(*t);
            (shown, live, self.present(*t))
        }).collect()
    }

    fn release(&mut self, dy: f32, t: &mut u64) -> Vec<f32> {
        *t += 8_333_333;
        self.contact(ContactPhase::Up, dy, *t);
        let mut path = vec![self.present(*t)];
        for frame in 1..=180u64 {
            if frame % 4 == 0 { self.rebuild(*t); }
            *t += 8_333_333;
            path.push(self.present(*t));
            if !self.comp.is_active() { break; }
        }
        path
    }
}

#[test]
fn a_finger_or_pen_overdrag_past_a_list_end_shows_on_screen_and_springs_back_from_where_it_was_shown() {
    for pen in [false, true] {
        let mut list = PresentedList::brushes(pen, 0.0);
        let mut t = 1_000_000_000;
        let steps: Vec<f32> = (1..=12).map(|i| 160.0 * i as f32 / 12.0).collect();
        let drag = list.drag(&steps, &mut t);
        for (shown, live, rebuilt) in &drag {
            assert!((live - shown).abs() < 0.01 && (rebuilt - shown).abs() < 0.01,
                "pen {pen}: the screen shows the overdrag the list resists to, {shown}, not {live} live or {rebuilt} rebuilt: {drag:?}");
        }
        let over: Vec<f32> = drag.iter().map(|(shown, ..)| -shown).collect();
        assert!(over.windows(2).all(|pair| pair[1] >= pair[0]) && over[11] > 20.0 && over[11] < 160.0 - 20.0,
            "pen {pen}: past the top the list follows the finger with resistance: {over:?}");
        let last = drag[11].1;
        let path = list.release(160.0, &mut t);
        let frames: Vec<f32> = [last].into_iter().chain(path.iter().copied()).collect();
        assert!(frames.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 14.0),
            "pen {pen}: the release springs back from where the overdrag was shown, without a jump: {frames:?}");
        assert!(path.iter().all(|y| *y <= 0.25) && *path.last().unwrap() == 0.0 && !list.comp.is_active(),
            "pen {pen}: it settles at the top edge without bouncing past it: {path:?}");
        let low = path.iter().position(|y| *y == path.iter().copied().fold(f32::MAX, f32::min)).unwrap();
        assert!(path[low..].windows(2).all(|pair| pair[1] >= pair[0] - 1e-3), "pen {pen}: critically damped return: {path:?}");
        assert_eq!(list.host.scroll_offset(list.key), 0.0);
    }
}

#[test]
fn a_finger_or_pen_fling_into_a_list_end_carries_on_screen_into_the_overshoot_and_returns() {
    for pen in [false, true] {
        let mut list = PresentedList::brushes(pen, 150.0);
        assert_eq!(list.host.scroll_offset(list.key), 150.0);
        let mut t = 1_000_000_000;
        let steps: Vec<f32> = (1..=6).map(|i| 20.0 * i as f32).collect();
        let drag = list.drag(&steps, &mut t);
        assert!(drag.iter().all(|(shown, live, rebuilt)| (live - shown).abs() < 0.01 && (rebuilt - shown).abs() < 0.01), "pen {pen}: {drag:?}");
        let path = list.release(120.0, &mut t);
        let frames: Vec<f32> = [drag[5].1].into_iter().chain(path.iter().copied()).collect();
        assert!(frames.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 4000.0 * 0.0084 + 1.0), "pen {pen}: the fling continues from the release: {frames:?}");
        let low = frames.iter().copied().fold(f32::MAX, f32::min);
        assert!(low < -1.0, "pen {pen}: the fling's speed carries past the top edge: {frames:?}");
        let at = frames.iter().position(|y| *y == low).unwrap();
        assert!(frames[at..].windows(2).all(|pair| pair[1] >= pair[0] - 1e-3) && frames[at..].iter().all(|y| *y <= 0.25),
            "pen {pen}: it returns to the edge without oscillating: {frames:?}");
        assert!(*path.last().unwrap() == 0.0 && !list.comp.is_active());
    }
}

#[test]
fn a_finger_or_pen_drag_that_catches_a_fling_or_an_edge_spring_starts_where_it_shows() {
    for (pen, start, steps, frames) in [(false, 60.0, [-12.0, -18.0, -24.0, -30.0], 6), (true, 60.0, [-12.0, -18.0, -24.0, -30.0], 6),
        (false, 400.0, [-20.0, -40.0, -60.0, -80.0], 6), (true, 150.0, [20.0, 40.0, 60.0, 80.0], 14), (false, 150.0, [20.0, 40.0, 60.0, 80.0], 14)] {
        let mut list = PresentedList::brushes(pen, start);
        let mut t = 1_000_000_000;
        let _ = list.drag(&steps, &mut t);
        t += 8_000_000;
        list.contact(ContactPhase::Up, steps[3], t);
        let mut shown = Vec::new();
        for frame in 1..=frames { if frame % 4 == 0 { list.rebuild(t); } t += 8_333_333; shown.push(list.present(t)); }
        let caught = *shown.last().unwrap();
        list.contact(ContactPhase::Down, 0.0, t + 1_000_000);
        let mut moved = Vec::new();
        for dy in [8.0, 16.0, 24.0, 32.0] {
            t += 8_333_333;
            list.contact(ContactPhase::Move, dy, t);
            moved.push(list.present(t));
        }
        assert!(moved[0] < caught && caught - moved[0] < 12.0 && moved.windows(2).all(|pair| pair[1] < pair[0]),
            "pen {pen} from {start}: a finger moving down 8 px takes the list over from where the motion showed it, {caught}, and moves it down: {shown:?} then {moved:?}");
        let path = list.release(32.0, &mut t);
        assert!(!list.comp.is_active() && path.last().is_some_and(|y| *y >= 0.0), "pen {pen} from {start}: {path:?}");
    }
}

#[test]
fn proof_dial_renders_cached_texture_and_dispatches_optimistic_dial_actions() {
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Customize {
        action: CustomizationAction::SetPanelVisible {
            panel: Panel::Proof,
            visible: true,
        },
    });
    if let Some(group) = session.state().workspace.layout.panel_group(Panel::Proof) {
        let _ = session.dispatch(UiAction::SelectPanelTab {
            group,
            panel: Panel::Proof,
        });
    }
    let mut host = WorkspaceHost::new();
    host.set_proof_texture_ready(true);
    let mut snap0 = (*snap_from(&mut session, None, 0)).clone();
    snap0.is_float_document = true;
    snap0.preview_sdr = true;
    snap0.proof_mode = layer_ui::ProofMode::Sdr;
    Arc::make_mut(&mut snap0.settings).preview_sdr = true;
    host.update_snapshot(Arc::new(snap0), 0);
    let built = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);
    assert!(built.scene.display_list.commands.iter().any(|c| matches!(
        c,
        DrawCmd::Image {
            texture_id,
            ..
        } if *texture_id == crate::TextureNamespace::ProofDial.texture_base()
    )));

    let dial = host.target_arr(TargetQuery::ProofDial).expect("proof:dial");
    let center = [dial[0] + dial[2] * 0.5, dial[1] + dial[3] * 0.5];
    let down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        center,
        [1600.0, 1000.0],
        1_000_000,
    );
    assert!(down.consumed);
    assert!(down.ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::Proof(_)))));
    let mv = host.pointer_event(
        ContactPhase::Move,
        PointerButton::Primary,
        [center[0] + 18.0, center[1] - 12.0],
        [1600.0, 1000.0],
        9_000_000,
    );
    assert!(mv.ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::Proof(_)))));
    assert!(mv.needs_rebuild);
    let up = host.pointer_event(
        ContactPhase::Up,
        PointerButton::Primary,
        [center[0] + 18.0, center[1] - 12.0],
        [1600.0, 1000.0],
        17_000_000,
    );
    assert!(up.ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::Proof(_)))));
}

pub(super) fn apply_host_measurements(
    session: &mut UiSession<DummyRenderer>,
    viewport: [f32; 2],
    scale: f32,
    generation: u64,
) -> Arc<UiSnapshot> {
    let physical = [
        (viewport[0] * scale).round().max(1.0) as u32,
        (viewport[1] * scale).round().max(1.0) as u32,
    ];
    let _ = session.set_viewport(viewport, physical).unwrap();
    let snap0 = snap_from(session, None, 0);
    let header = measure_header_action(&snap0, viewport[0]);
    let _ = session.dispatch(header).unwrap();
    let snap1 = snap_from(session, Some(&snap0), 1);
    let batch = measure_panel_batch(&snap1, viewport, scale, true, generation);
    let _ = session
        .dispatch(UiAction::MeasurePanels {
            measurements: batch,
        })
        .unwrap();
    snap_from(session, Some(&snap1), 2)
}

fn drawing_panel_fixture(preset: WorkspacePreset) -> (UiSession<DummyRenderer>, WorkspaceHost, crate::inventory::WorkspaceInventory) {
    layer_ui_kit::CapyTheme::install_ui_font();
    ctk::with_shared_measurer(|measurer| {
        measurer.fonts().wait_until_ready();
        measurer.sync_fonts();
    });
    let viewport = [1440., 900.];
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], preset);
    session.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
    let snap = apply_host_measurements(&mut session, viewport, 1., 1);
    let mut host = WorkspaceHost::with_platform(Platform::Gtk);
    host.set_accessibility_active(true);
    host.update_snapshot(snap, 0);
    let (_, inventory) = host.build_scene_with_inventory(viewport, 1., Some(true), 0);
    (session, host, inventory)
}

#[test]
fn paint_navigator_shares_the_column_with_properties_and_layers() {
    let platform = Platform::Gtk;
    let viewport = [1440., 900.];
    let loc = Localizer::shared(UiLanguage::English);
    let document = layer_core::Document::new(layer_core::PortableId::random(), 4248, 2832,
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let mut session = UiSession::new_localized(DummyRenderer::default(), document, [1440, 900], platform, loc).unwrap();
    let layout = WorkspacePreset::Illustrator.layout(platform);
    session.adopt_workspace(PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
    session.finish_workspace_startup();
    let snapshot = apply_host_measurements(&mut session, viewport, 1., 1);
    let measurement = snapshot.layout.workspace.layout.measurements.iter()
        .find(|m| m.panel == Panel::Navigator).unwrap();
    assert_eq!(measurement.scroll, Some(layer_ui::PanelScrollMeasurement { fixed_height: 46., unit_height: 0. }));
    let mut host = WorkspaceHost::with_platform(platform);
    host.update_snapshot(snapshot, 0);
    for dark in [false, true] {
        let (_, inventory) = host.build_scene_with_inventory(viewport, 1., Some(dark), 0);
        let nav = &inventory.panels["Navigator"];
        assert_eq!(nav.rect, [1150., 48., 242., 226.]);
        let overview = nav.elements.iter().find(|e| e.kind == ElementKind::CustomDrawing).unwrap();
        assert_eq!(overview.rect, [1158., 92., 226., 144.]);
        assert_eq!(inventory.panels["Properties"].rect[1], 280.);
        assert_eq!(inventory.panels["Layers"].rect[1], 529.);
    }
}

#[test]
fn mounted_divider_inventory_matches_the_painted_toolbar_and_column_lines() {
    let (_, mut host, _) = drawing_panel_fixture(WorkspacePreset::Illustrator);
    for dark in [false, true] {
        let (frame, inv) = host.build_scene_with_inventory([1440., 900.], 1., Some(dark), 0);
        let lines = |panel: &str| inv.panels[panel].elements.iter().filter(|e| e.kind == ElementKind::Separator).map(|e| e.rect).collect::<Vec<_>>();
        let commands = [413., 537., 623., 747.].map(|x| [x, 57., 1., 18.]);
        let tools = [203., 289.].map(|y| [15., y, 56., 1.]);
        let rail = [127., 175.].map(|y| [1407., y, 18., 1.]);
        assert_eq!(lines("Commands"), commands);
        assert_eq!(lines("Toolbar"), tools);
        assert_eq!(inv.rail_separators, rail);
        for line in commands.into_iter().chain(tools).chain(rail) {
            assert!(frame.scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::QuadSdf { rect, transform, .. }
                if world_rect_of_cmd(&frame.scene, *rect, *transform).to_array() == line)), "{line:?}");
        }
    }
}

#[test]
fn mounted_navigator_uses_the_native_command_cells_and_grip_ink() {
    use ctk_scene::Rect;
    let (_, mut host, _) = drawing_panel_fixture(WorkspacePreset::Illustrator);
    for dark in [false, true] {
        let (built, inventory) = host.build_scene_with_inventory([1440., 900.], 1., Some(dark), 0);
        let panel = &inventory.panels["Navigator"];
        let bounds = Rect::from_array(panel.rect);
        assert_eq!(bounds.width, 242.);
        let buttons: Vec<_> = panel.elements.iter().filter(|e| e.kind == ElementKind::Button).collect();
        assert_eq!(buttons.len(), 6);
        for ((element, command), (x, w)) in buttons.into_iter().zip(layer_ui::NAVIGATOR_COMMANDS).zip([
            (8., 35.), (47., 35.), (86., 34.), (124., 34.), (162., 34.), (200., 34.)
        ]) {
            let button = Rect::new(bounds.x + x, bounds.max_y() - 34., w, 26.);
            let icon = command.icon().unwrap();
            assert_eq!(element.rect, button.to_array(), "{icon} button");
            let glyph = Rect::new(button.x + ((w - 16.) * 0.5).floor(), button.y + 5., 16., 16.);
            assert!(panel.elements.iter().any(|e| e.kind == ElementKind::Icon && e.text.as_deref() == Some(icon) && e.rect == glyph.to_array()), "{icon} inventory");
            assert!(built.scene.display_list.commands.iter().any(|cmd| matches!(cmd,
                DrawCmd::Icon { icon: name, rect, transform, .. } if name.as_str() == icon && world_rect_of_cmd(&built.scene, *rect, *transform) == glyph)), "{icon} ink");
        }
        let grip = Rect::new(bounds.max_x() - 20., bounds.y + 10., 16., 16.);
        assert!(built.scene.display_list.commands.iter().any(|cmd| matches!(cmd,
            DrawCmd::Icon { icon, rect, transform, .. } if icon.as_str() == "layer-grip-symbolic" && world_rect_of_cmd(&built.scene, *rect, *transform) == grip)), "painted dock grip");
    }
}

#[test]
fn mounted_menu_and_action_faces_follow_their_native_control_roles() {
    for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let (_, mut host, _) = drawing_panel_fixture(preset);
        for dark in [false, true] {
            let (built, inventory) = host.build_scene_with_inventory([1440., 900.], 1., Some(dark), 10);
            let snapshot = host.snapshot().unwrap();
            let palette = snapshot.settings.palette_for(if dark { layer_ui::Theme::Dark } else { layer_ui::Theme::Light });
            let color = |t| layer_ui_kit::theme::color_from_glass(t).0;
            let input = ctk_scene::Color::from_rgb_u8(palette.input.0, 1.).0;
            let face = |panel: &str, name: &str, kind, expected| {
                let entry = inventory.panels[panel].elements.iter().find(|e| e.kind == kind && e.text.as_deref() == Some(name)).unwrap();
                let bounds = ctk_scene::Rect::from_array(entry.rect);
                assert!(built.scene.display_list.commands.iter().any(|cmd| matches!(cmd,
                    DrawCmd::QuadSdf { fill, rect, transform, .. } if *fill == expected && world_rect_of_cmd(&built.scene, *rect, *transform) == bounds)),
                    "{panel} {name} must paint its control face at {bounds:?} ({expected:?})");
            };
            for (panel, name) in [("Properties", "Normal"), ("Properties", "Full color")] {
                face(panel, name, ElementKind::MenuButton, input);
            }
            let window_fill = ctk_scene::Color::from_rgb_u8(palette.text.0, 0.10).0;
            face("Layers", "Normal", ElementKind::MenuButton, window_fill);
            face("Properties", "Add Filter", ElementKind::MenuButton, window_fill);
            if preset == WorkspacePreset::Illustrator {
                face("ToolSettings", "Edit Brush…", ElementKind::Button, color(palette.control_fill));
            } else {
                for (panel, name) in [("Histogram", "Visible"), ("Histogram", "RGB"), ("Commands", "Pen"), ("Commands", "G-Pen")] {
                    face(panel, name, ElementKind::MenuButton, input);
                }
            }
        }
    }
}

#[test]
fn mounted_native_ink_for_toolbar_values_matches_the_enabled_numeric_caption() {
    let (_, mut host, _) = drawing_panel_fixture(WorkspacePreset::Photographer);
    for dark in [false, true] {
        let (frame, inventory) = host.build_scene_with_inventory([1440., 900.], 1., Some(dark), 0);
        let strip = ctk_scene::Rect::from_array(inventory.panels["Commands"].rect);
        let palette = host.snapshot().unwrap().settings.palette_for(if dark { layer_ui::Theme::Dark } else { layer_ui::Theme::Light });
        let expected = ctk_scene::Color::from_rgb_u8(palette.text.0, 1.).0;
        let ink = |label| frame.scene.text_runs_in_view().find(|(r, rect)| r.text.as_ref() == label && strip.contains([rect.x, rect.y])).unwrap().0.color;
        for (label, value) in [("Brush size", "18 px"), ("Strength", "100 %"), ("Hardness", "96 %"), ("Smoothing", "10")] {
            assert_eq!(ink(label), expected, "{label}");
            assert_eq!(ink(value), expected, "{value}");
        }
    }
}

#[test]
fn mounted_native_ink_for_add_paper_uses_the_list_foreground() {
    let (mut session, mut host, _) = drawing_panel_fixture(WorkspacePreset::Illustrator);
    let paper = layer_ui::occurrence_token(session.engine().document().bottom_paper().unwrap());
    session.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Delete { id: paper } }).unwrap();
    let next = snap_from(&mut session, host.snapshot().map(AsRef::as_ref), 3);
    host.update_snapshot(next, 0);
    for dark in [false, true] {
        let (frame, inventory) = host.build_scene_with_inventory([1440., 900.], 1., Some(dark), 0);
        let palette = host.snapshot().unwrap().settings.palette_for(if dark { layer_ui::Theme::Dark } else { layer_ui::Theme::Light });
        let ink = layer_ui_kit::theme::color_from_glass(palette.controls.foreground).0;
        let row = inventory.panels["Layers"].elements.iter().find(|e| e.kind == ElementKind::Button && e.text.as_deref() == Some("Add paper")).unwrap();
        let row = ctk_scene::Rect::from_array(row.rect);
        let (label, _) = frame.scene.text_runs_in_view().find(|(r, rect)| r.text.as_ref() == "Add paper" && row.contains([rect.x, rect.y])).unwrap();
        assert_eq!(label.color, ink);
        let plus = frame.scene.display_list.commands.iter().find_map(|cmd| {
            let DrawCmd::Icon { icon, tint, rect, transform, .. } = cmd else { return None };
            let glyph = world_rect_of_cmd(&frame.scene, *rect, *transform);
            (icon.as_str() == "layer-plus-symbolic" && row.contains([glyph.x, glyph.y])).then_some(*tint)
        });
        assert_eq!(plus, Some(ink));
    }
}

fn natural_text_width(text: &str, size: f32, weight: f32, tabular: bool) -> f32 {
    let style = ctk_scene::TextStyle::new(size).with_weight(weight).with_tabular_nums(tabular);
    ctk::with_shared_measurer(|m| m.measure(ctk_scene::TextMeasureRequest::new(text, style)).width).ceil()
}

#[test]
fn mounted_pen_dynamics_distinguish_active_inputs_from_the_add_affordance() {
    let (_, mut host, _) = drawing_panel_fixture(WorkspacePreset::Illustrator);
    for (theme, alpha) in [(layer_ui_kit::CapyTheme::light_default(), 0.55),
        (layer_ui_kit::CapyTheme::dark_default(), 0.55),
        (layer_ui_kit::CapyTheme::dark_default().with_high_contrast(true), 0.90)] {
        let frame = host.build_scene_with_theme([1440., 900.], 1., theme, 1);
        let tree = host.build_accessibility_tree();
        for (id, icon, opacity, expected_w) in [("size", "layer-pen-pressure-symbolic", alpha, 20.),
            ("flow", "layer-pen-symbolic", alpha * 0.45, 28.), ("hardness", "layer-pen-symbolic", alpha * 0.45, 28.)] {
            let author = format!("tool-setting-inputs-{id}");
            let button = tree.nodes.iter().find(|(_, n)| n.author_id() == Some(&author)).unwrap().1.bounds().unwrap();
            assert_eq!(button.width(), expected_w);
            let glyph = ctk_scene::Rect::new(button.x0 as f32 + 2., button.y0 as f32, 14., 14.);
            let ink = theme.palette.text.with_alpha(opacity).0;
            assert!(frame.scene.display_list.commands.iter().any(|cmd| matches!(cmd,
                DrawCmd::Icon { rect, icon: name, tint, transform, .. } if name.as_str() == icon && *tint == ink
                    && world_rect_of_cmd(&frame.scene, *rect, *transform) == glyph)), "{author} needs {icon} at {glyph:?} with {ink:?}");
            if icon == "layer-pen-symbolic" {
                assert!(frame.scene.display_list.commands.iter().any(|cmd| matches!(cmd,
                    DrawCmd::TextRun(run) if run.text.as_ref() == "+"
                        && run.rect.x >= button.x0 as f32 + 16. && run.rect.x <= button.x1 as f32)));
            }
        }
    }
}

#[test]
fn mounted_tool_setting_drag_uses_original_leaf_axis_and_panel_ancestors() {
    let viewport = [1440., 900.];
    for (start_role, delta) in [("caption", [44., 0.]), ("trough margin", [44., 0.]), ("trough", [44., 0.])] {
        let (_, mut host, _) = drawing_panel_fixture(WorkspacePreset::Illustrator);
        let layout = host.latest_layout();
        let part_rect = |label| layout.hits.iter().find_map(|(rect, hit)| match layout.parts.panel(*hit)? {
            (Panel::ToolSettings, PanelPart::NumericLabel { id: crate::SliderId::ToolSetting("size"), .. }) if label => Some(*rect),
            (Panel::ToolSettings, PanelPart::Slider { id: crate::SliderId::ToolSetting("size"), .. }) if !label => Some(*rect),
            _ => None,
        }).unwrap();
        let label = part_rect(true);
        let track = part_rect(false);
        let y = track.y + track.height / 2.;
        let start = match start_role {
            "caption" => [label.x + 2., label.y + label.height / 2.],
            "trough margin" => [label.x + 2., y],
            _ => [track.x + track.width * 0.3, y],
        };
        let path: Vec<_> = layout.hits.hit_path(start, &[]).map(|(hit,_)| hit.target).collect();
        assert!(path.iter().any(|hit| matches!(layout.parts.workspace(*hit),
            Some(crate::workspace::WorkspacePart::GroupBody { panel: Panel::ToolSettings, .. }))), "{start_role}: {path:?}");
        if start_role == "trough margin" {
            assert!(track.x > start[0] && !matches!(layout.parts.panel(path[0]), Some((_, PanelPart::Slider { .. }))));
        }
        let pos = [start[0] + delta[0], start[1] + delta[1]];
        let down = host.touch_event(1, ContactPhase::Down, start, viewport, 1_000_000);
        assert!(down.ui_actions().next().is_none(), "before direction: {start_role}");
        let moved = host.touch_event(1, ContactPhase::Move, pos, viewport, 11_000_000);
        let actions: Vec<_> = moved.ui_actions().collect();
        let dragged = actions.iter().any(|a| matches!(a, UiAction::DragWorkspace { item: DockItem::Group { .. }, phase: ContactPhase::Down, .. }));
        assert!(!dragged, "{start_role} moves the panel only from its grip: {actions:?}");
        assert_eq!(actions.iter().any(|a| matches!(a, UiAction::ToolSettingContact { .. })), start_role == "trough", "{start_role}: {actions:?}");
        let released = host.touch_event(1, ContactPhase::Up, pos, viewport, 21_000_000);
        assert!(!host.has_pointer_capture() && released.consumed, "{start_role} did not release");
    }
}

#[test]
fn tool_panel_places_clickable_dynamics_after_the_numeric_captions() {
    let (mut session, mut host, inv) = drawing_panel_fixture(WorkspacePreset::Illustrator);
    let panel = &inv.panels["ToolSettings"];
    let tree = host.build_accessibility_tree();
    let mut inputs = Vec::new();
    for (field, caption, expected_w) in [("Brush size", "Pressure", 20.), ("Strength", "Pen dynamics", 28.), ("Hardness", "Pen dynamics", 28.)] {
        let row = panel.elements.iter().find(|e| e.kind == ElementKind::Slider && e.text.as_deref() == Some(field)).unwrap_or_else(|| panic!("Missing {field} among {:?}", panel.elements.iter().filter(|e| e.kind == ElementKind::Slider).collect::<Vec<_>>())).rect;
        let (button, node) = tree.nodes.iter().find(|(_, node)| node.label() == Some(caption)
            && node.bounds().is_some_and(|b| b.y0 >= f64::from(row[1]) && b.y1 <= f64::from(row[1] + row[3]))).unwrap_or_else(|| panic!("{field} caption needs its {caption} button"));
        let b = node.bounds().unwrap();
        assert!((b.width() - expected_w).abs() <= 1. && (b.height() - 14.).abs() <= 1.);
        assert!(b.x0 > f64::from(row[0]) && b.x1 < f64::from(row[0] + row[2]));
        inputs.push((*button, [(b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5]));
    }
    let viewport = [1440., 900.];
    let (opener, point) = inputs[2];
    let click = |host: &mut WorkspaceHost, point, t| {
        host.pointer_event(ContactPhase::Down, PointerButton::Primary, point, viewport, t);
        host.pointer_event(ContactPhase::Up, PointerButton::Primary, point, viewport, t + 1)
    };
    assert!(click(&mut host, point, 1).consumed);
    let view = host.build_native_scene(viewport, 1., Some(true), 3);
    let first = view.scene.hit_regions.1.expect("presented pen dynamics popover");
    let spec = host.popup_surface(ctk::PopupSlot::Menu, Some(true), 1.).expect("separate panel surface");
    let child = host.popup_scene(ctk::PopupSlot::Menu, Some(true), 1.).unwrap();
    assert!(!spec.grab && child.hit_regions.0.is_empty() && host.native_popup_a11y().is_none());
    assert!(!view.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Popover { .. })));
    let [sx, sy] = spec.placed_origin.unwrap();
    let pointer = child.display_list.commands.iter().find_map(|cmd| match cmd {
        DrawCmd::Popover { outline, transform, .. } =>
            outline.pointer.map(|pointer| world_rect_of_cmd(&child, pointer.bounds(), *transform).translate(sx, sy)), _ => None,
    }).expect("Pen dynamics uses the anchored popup pointer");
    let body = first.bounds.rect;
    assert_eq!(body.width, 322., "280px native content plus the widget margins, padding and border");
    let toward = if body.y >= first.opener.max_y() { body.y - 2. } else { body.max_y() + 2. };
    assert!(first.contains([pointer.x + pointer.width * 0.5, toward]));
    assert!(!first.contains([body.x, body.y]));
    assert!(body.x >= 6. && body.max_x() <= viewport[0] - 6.);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let presented = host.presented_layout().unwrap();
    let popup_tree = host.build_accessibility_tree();
    let fields = popup_tree.nodes.iter().filter(|(_, node)| node.author_id().is_some_and(
        |id| id.starts_with("tool-setting-hardness@") && !id.ends_with("-slider")));
    for (_, node) in fields {
        let bounds = node.bounds().unwrap();
        let center = [(bounds.x0 + bounds.x1) as f32 * 0.5, (bounds.y0 + bounds.y1) as f32 * 0.5];
        let name = node.author_id().unwrap().trim_start_matches("tool-setting-");
        let (_, _, hit, _) = presented.hits.hit_test_owned(center).expect("presented hit");
        assert!(matches!(presented.parts.panel(*hit), Some((Panel::ToolSettings,
            PanelPart::NumericReadout { id: crate::SliderId::ToolSetting(setting), .. })) if setting == name),
            "{name} at {center:?} is covered by another control");
    }
    let field = popup_tree.nodes.iter().find(|(_, n)| n.author_id() == Some("tool-setting-hardness@pressure")).expect("editable pressure amount").1.bounds().unwrap();
    let point = [(field.x0 + field.x1) as f32 * 0.5, (field.y0 + field.y1) as f32 * 0.5];
    assert!(first.bounds.contains(point) && click(&mut host, point, 4).consumed);
    assert!(host.ime_state().enabled);
    let key = |sym, text: &str| KeyPress { keysym: sym, utf8: text.into(), modifiers: KeyModifiers::default() };
    host.key_event(&key(0x33, "3"), 6);
    host.key_event(&key(0x37, "7"), 7);
    let commit = host.key_event(&key(ctk::text_edit::KEYSYM_RETURN, ""), 8);
    let action = commit.into_ui_actions().find(|a| matches!(a, UiAction::SetToolSetting { id, .. } if id == "hardness@pressure")).expect("edited dynamic setting");
    session.dispatch(action).unwrap();
    let pressure = session.state().tool_settings.iter().find(|s| s.id == "hardness").unwrap().details.dynamics.iter().find(|d| d.setting.id == "hardness@pressure").unwrap();
    assert!((pressure.setting.value - 0.37).abs() < 0.001);
    assert!(click(&mut host, point, 9).consumed && host.ime_state().enabled);
    host.key_event(&key(0x39, "9"), 11);
    let cancel = host.key_event(&key(ctk::text_edit::KEYSYM_ESCAPE, ""), 12);
    assert!(cancel.consumed && cancel.ui_actions().next().is_none() && !host.ime_state().enabled);
    assert_eq!(host.build_scene(viewport, 1., Some(true), 13).scene.hit_regions.1.unwrap().generation, first.generation);
    assert!(host.key_event(&key(ctk::text_edit::KEYSYM_ESCAPE, ""), 14).consumed);
    assert!(host.build_scene(viewport, 1., Some(true), 15).scene.hit_regions.1.is_none());
    assert_eq!(host.focused_a11y_node(), Some(opener));
    assert!(a11y_action(&mut host, accesskit::Action::Click, opener, None, 16).consumed);
    let second = host.build_native_scene(viewport, 1.25, Some(true), 17).scene.hit_regions.1.unwrap();
    assert_ne!(first.generation, second.generation);
    let old = host.popup_surface(ctk::PopupSlot::Menu, Some(true), 1.25).unwrap();
    host.build_native_scene(viewport, 1.25, Some(true), 18);
    assert_eq!(old, host.popup_surface(ctk::PopupSlot::Menu, Some(true), 1.25).unwrap());
    assert!(host.open_menu_popup(layer_ui::ApplicationMenu::File, ctk_scene::Rect::new(80., 10., 35., 20.), 19));
    let menu = host.popup_surface(ctk::PopupSlot::Menu, Some(true), 1.25).unwrap();
    assert!(menu.grab && menu.id > old.id);
    assert!(!host.dismiss_native_menu(old.id).consumed);
    assert!(!host.popup_scene(ctk::PopupSlot::Menu, Some(true), 1.25).unwrap().hit_regions.0.is_empty());
    assert!(host.close_menu_popup());
    assert!(!host.dismiss_native_menu(menu.id).consumed);
    assert!(host.popup_surface(ctk::PopupSlot::Menu, Some(true), 1.25).is_none());
    host.build_native_scene(viewport, 1.25, Some(true), 20);
    let restored = host.popup_surface(ctk::PopupSlot::Menu, Some(true), 1.25).unwrap();
    assert!(!restored.grab && restored.id > menu.id);
    assert!(!host.dismiss_native_menu(menu.id).consumed);
    assert!(!host.dismiss_transient(Some(first.generation)).consumed);
    assert!(host.dismiss_native_menu(restored.id).consumed);
}

#[test]
fn tool_panel_places_edit_brush_at_its_natural_width_and_forwards_activation() {
    let (_, mut host, inv) = drawing_panel_fixture(WorkspacePreset::Illustrator);
    let panel = &inv.panels["ToolSettings"];
    let tree = host.build_accessibility_tree();
    let (button, node) = tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::Button && n.label() == Some("Edit Brush…")).expect("Edit Brush button");
    let edit = node.bounds().unwrap();
    let heading = layer_ui_kit::CAPY_METRICS.typography.header;
    let natural = natural_text_width("Edit Brush…", heading.size, heading.weight, false);
    let expected = natural + 16. + 6. + 2. * 6.;
    assert!((edit.width() - f64::from(expected)).abs() <= 1. && (edit.height() - 26.).abs() <= 1., "Edit Brush {edit:?}, natural width {expected}");
    assert!((edit.x0 - f64::from(panel.rect[0] + layer_ui::PANEL_CONTROL_METRICS.inset)).abs() <= 1.);
    let click = a11y_action(&mut host, accesskit::Action::Click, *button, None, 1);
    assert!(click.ui_actions().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(**action, UiAction::Invoke { command: CommandId::EditBrush }))));
}

#[test]
fn brush_rails_allocate_the_native_thumb_and_fit_the_value_and_unit_together() {
    use ctk_scene::Rect;
    for (preset, rail, thumbs) in [
        (WorkspacePreset::Illustrator, "CustomToolbar(21)", [(10., 713.), (48., 530.)]),
        (WorkspacePreset::Painter, "CustomToolbar(19)", [(19., 280.), (19., 451.)]),
    ] {
        let (_, mut host, _) = drawing_panel_fixture(preset);
        for dark in [false, true] {
            let (frame, inventory) = host.build_scene_with_inventory([1440., 900.], 1., Some(dark), 0);
            let scene = &frame.scene;
            for (x, y) in thumbs {
                assert!(scene.display_list.commands.iter().any(|cmd| matches!(cmd,
                    ctk_scene::DrawCmd::QuadSdf { rect, transform, .. }
                        if scene.transforms.transform_rect(*transform, *rect) == Rect::new(x, y, 28., 12.)
                )), "{preset:?} thumb at {x},{y}");
            }
            if preset == WorkspacePreset::Illustrator {
                let bounds = Rect::from_array(inventory.panels[rail].rect);
                let run = |text| inventory.text_runs.iter().find(|r| r.text == text
                    && r.rect[0] >= bounds.x && r.rect[0] < bounds.max_x()
                    && r.rect[1] >= bounds.y && r.rect[1] < bounds.y + 54.).unwrap();
                let size = run("18");
                let strength = run("100");
                assert!(strength.font_size < size.font_size);
                for (value, unit) in [(size, run("px")), (strength, run("%"))] {
                    assert_eq!(value.font_size, unit.font_size);
                    assert_eq!(unit.rect[1] - value.rect[1] - value.rect[3], layer_ui::PANEL_COMPOUND_SPACING);
                    assert_eq!(value.rect[1] + (unit.rect[1] + unit.rect[3] - value.rect[1]) / 2., bounds.y + 27.);
                }
            }
        }
    }
}

#[test]
fn photo_inline_number_rows_reserve_natural_captions_full_units_and_sixty_pixel_sliders() {
    let (_, mut host, _) = drawing_panel_fixture(WorkspacePreset::Photographer);
    let (built, inv) = host.build_scene_with_inventory([1440., 900.], 1., Some(true), 0);
    let tree = host.build_accessibility_tree();
    let panel = &inv.panels["Commands"];
    let mut next_x = 307.;
    for (index, label) in ["Pen", "G-Pen"].into_iter().enumerate() {
        let menu = panel.elements.iter().filter(|e| e.kind == ElementKind::MenuButton).nth(index).unwrap();
        let title = inv.text_runs.iter().find(|run| run.text == label && run.rect[1] == 57.).unwrap();
        let label_width = natural_text_width(label, title.font_size, title.font_weight, false);
        let width = label_width + 56.;
        assert_eq!(menu.rect, [next_x, 53., width, 26.], "{label}");
        assert_eq!(title.rect, [next_x + 28., 57., label_width, 18.], "{label} caption");
        for (x, name) in [(next_x + 6., "pen"), (next_x + width - 22., "layer-chevron-down-symbolic")] {
            let bounds = ctk_scene::Rect::new(x, 58., 16., 16.);
            assert!(built.scene.display_list.commands.iter().any(|command| matches!(command,
                DrawCmd::Icon { icon, rect, transform, .. } if icon.as_str() == name
                    && world_rect_of_cmd(&built.scene, *rect, *transform) == bounds)), "{label} {name} at {bounds:?}");
        }
        next_x += width + 12.;
    }
    for (label, value) in [("Brush size", "18 px"), ("Strength", "100 %"), ("Hardness", "96 %"), ("Smoothing", "10")] {
        let caption = inv.text_runs.iter().find(|r| r.text == label && r.rect[1] < 84.).unwrap();
        let readout = inv.text_runs.iter().find(|r| r.text == value && r.rect[1] < 84.).unwrap();
        assert_eq!(caption.rect[0], next_x, "{label}");
        for run in [caption, readout] {
            assert_eq!((run.rect[1], run.rect[3]), (57., 18.), "{}", run.text);
        }
        let entry = tree.nodes.iter().find_map(|(_, node)| node.bounds().filter(|bounds|
            node.role() == accesskit::Role::TextInput && (bounds.y0 - 53.).abs() <= 1.
            && f64::from(readout.rect[0]) >= bounds.x0 && f64::from(readout.rect[0]) < bounds.x1)).unwrap();
        assert_eq!(readout.rect[0] - entry.x0 as f32, 6.);
        assert_eq!(entry.x1 as f32 - readout.rect[0] - readout.rect[2], 6.);
        next_x = entry.x1 as f32 + 12.;
    }
    for (id, label, unit) in [("flow", "Strength", " %"), ("hardness", "Hardness", " %"), ("smoothing_strength", "Smoothing", "")] {
        let find = |suffix: &str| {
            let author = format!("tool-setting-{id}{suffix}");
            tree.nodes.iter().find(|(_, n)| n.author_id() == Some(author.as_str())).unwrap_or_else(|| panic!("Missing {author} among {:?}", tree.nodes.iter().filter_map(|(_, n)| n.author_id()).filter(|v| v.starts_with("tool-setting")).collect::<Vec<_>>()))
        };
        let (readout, entry) = find("");
        let (slider, track_node) = find("-slider");
        let track = track_node.bounds().unwrap();
        let value = entry.bounds().unwrap();
        let left = panel.elements.iter().find(|e| e.kind == ElementKind::TextRun && e.text.as_deref() == Some(label)).unwrap().rect;
        let painted = inv.text_runs.iter().find(|r| r.text == label && (r.rect[1] - left[1]).abs() <= 1.).expect("painted caption");
        let text_width = |run: &crate::inventory::PaintedTextRun, tabular| natural_text_width(&run.text, run.font_size, run.font_weight, tabular);
        let natural = text_width(painted, false);
        assert!(left[2] + 1. >= natural, "{label} natural width {natural}, allocated {}", left[2]);
        assert!((track.width() - 60.).abs() <= 1., "{label} slider {track:?}");
        assert!(value.x0 >= track.x1 && (((track.y0 + track.y1) * 0.5) - ((value.y0 + value.y1) * 0.5)).abs() <= 1.);
        let painted_value = inv.text_runs.iter().find(|run| run.rect[0] >= value.x0 as f32 - 1. && run.rect[0] < value.x1 as f32
            && (run.rect[1] + run.rect[3] / 2. - ((value.y0 + value.y1) * 0.5) as f32).abs() < 2.
            && run.text.ends_with(unit) && run.text.chars().next().is_some_and(|c| c.is_ascii_digit())).expect("painted numeric readout with unit");
        assert!(painted_value.rect[2] + 1. >= text_width(painted_value, true), "{label} clipped {}", painted_value.text);
        assert!(a11y_action(&mut host, accesskit::Action::Increment, *slider, None, 1).consumed);
        let edited = a11y_action(&mut host, accesskit::Action::SetValue, *readout, Some(accesskit::ActionData::Value("37".into())), 2);
        assert!(edited.consumed && edited.ui_actions().next().is_some());
    }
}

#[test]
fn properties_opacity_and_choices_follow_the_gtk_number_row_and_choice_pitch() {
    let (_, mut host, inv) = drawing_panel_fixture(WorkspacePreset::Illustrator);
    let panel = &inv.panels["Properties"];
    let rect = |kind, label| panel.elements.iter().find(|e| e.kind == kind && e.text.as_deref() == Some(label)).expect(label).rect;
    let normal = rect(ElementKind::MenuButton, "Normal");
    let color = rect(ElementKind::MenuButton, "Full color");
    let caption = rect(ElementKind::TextRun, "Opacity");
    let tree = host.build_accessibility_tree();
    let entry = tree.nodes.iter().find(|(_, n)| n.label() == Some("Edit Opacity") && n.bounds().is_some_and(|b|
        b.y0 >= f64::from(panel.rect[1]) && b.y1 <= f64::from(panel.rect[1] + panel.rect[3]))).expect("Properties opacity");
    let value = entry.1.bounds().unwrap();
    let body = layer_ui_kit::CAPY_METRICS.typography.body;
    let natural = natural_text_width("100 %", body.size, body.weight, true) + 2. * ctk::widget::number_field::READOUT_PAD_X;
    assert!((value.width() - f64::from(natural)).abs() <= 1. && (value.y0 - f64::from(caption[1]) - 6.).abs() <= 1., "opacity caption {caption:?}, readout {value:?}, natural width {natural}");
    assert!((color[1] - normal[1] - 30.).abs() <= 1. && (f64::from(normal[1]) - value.y0 - 30.).abs() <= 1.,
            "opacity {value:?}, blend {normal:?}, color {color:?}");
    let column = ["Blend mode", "Color mode"].map(|s| natural_text_width(s, body.size, body.weight, false));
    assert!((normal[0] - caption[0] - column[0].max(column[1]) - 4.).abs() <= 1. && color[0] == normal[0], "shared natural caption column");
    let edited = a11y_action(&mut host, accesskit::Action::SetValue, entry.0, Some(accesskit::ActionData::Value("37".into())), 1);
    assert!(edited.ui_actions().any(|a| matches!(a, UiAction::SetLayerOpacity { opacity, .. } if (*opacity - 0.37).abs() < 0.001)));
}

#[test]
fn photo_properties_shows_the_color_mode_selector_before_scrolling() {
    for mouse_at_mount in [false, true] {
        let viewport = [1440., 900.];
        let (_, mut host, _) = drawing_panel_fixture(WorkspacePreset::Painter);
        let neutral = [720., 450.];
        if mouse_at_mount { host.pointer_hover(Some(neutral), 1); }
        let mut photo = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Photographer);
        host.update_snapshot(apply_host_measurements(&mut photo, viewport, 1., 2), 2);
        let (built, inv) = host.build_scene_with_inventory(viewport, 1., Some(true), 3);
        let [x, y, width, height] = inv.panels["Properties"].rect;
        let bottom = y + height;

        let text = |label: &str| built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(r) if r.text.as_ref() == label && {
                let rect = world_rect_of_cmd(&built.scene, r.rect, r.transform);
                rect.x >= x && (y..bottom).contains(&rect.y)
            } => Some(r),
            _ => None,
        }).expect(label);
        for (caption, value) in [("Color mode", "Full color"), ("Blend mode", "Normal")] {
            let line_y = |r: &ctk_scene::TextRun| { let rect = world_rect_of_cmd(&built.scene, r.rect, r.transform); rect.y + rect.height * 0.5 };
            assert_eq!(line_y(text(caption)), line_y(text(value)), "{caption} and {value} baseline");
        }
        let run = text("Full color");
        let (clip, _) = built.scene.clips.resolved(run.clip.unwrap(), &built.scene.transforms).unwrap();
        let rect = world_rect_of_cmd(&built.scene, run.rect, run.transform);
        assert_eq!(clip.max_y(), bottom, "choice {rect:?} clipped at {clip:?}, panel bottom {bottom}");
        assert!(rect.intersect(clip).height >= rect.height - 1., "visible choice label {rect:?}, clip {clip:?}");
        let (band, track, content_height) = host.latest_layout().hits.iter().find_map(|(band, hit)| match host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::Scrollbar { key, track })) if key == crate::panel_ctx::scroll_keys::PROPERTIES => Some((*band, track.viewport, track.viewport.height + track.max_offset)),
            _ => None,
        }).expect("overflow mounts the Properties scrollbar");
        assert_eq!((band.max_x(), track.max_y()), (x + width, bottom));
        assert_eq!(content_height - track.height, 13., "native Properties scroll range");
        let thumb_visible = |built: &crate::BuiltScene| built.scene.display_list.commands.iter().any(|cmd| {
            let DrawCmd::QuadSdf { rect, transform, .. } = cmd else { return false };
            let r = world_rect_of_cmd(&built.scene, *rect, *transform);
            r.max_x() == band.max_x() - 2.5 && r.y >= track.y && r.max_y() <= bottom &&
                r.width <= 6. && r.height > track.height * 0.75 && r.height < track.height
        });
        assert!(!thumb_visible(&built), "a mouse resting off the scroller reveals nothing, as GTK's indicators do");
        let over = [track.x + track.width * 0.5, track.y + track.height * 0.5];
        assert!(host.pointer_hover(Some(over), 3).needs_rebuild);
        assert!(thumb_visible(&host.build_scene(viewport, 1., Some(true), 3)), "mouse motion over a preexisting or newly mapped scroller reveals it");
        assert!(host.pointer_hover_with(Some(neutral), Some(ctk::PointerSource::Pen { tool_id: 1 }), KeyModifiers::default(), 4).needs_rebuild);
        assert!(!thumb_visible(&host.build_scene(viewport, 1., Some(true), 5)));
        assert!(!host.pointer_hover_with(Some(neutral), Some(ctk::PointerSource::Pen { tool_id: 1 }), KeyModifiers::default(), 5).needs_rebuild);
        assert!(host.pointer_hover(Some(over), 6).needs_rebuild, "a mouse back over the scroller reveals it again");
        assert!(thumb_visible(&host.build_scene(viewport, 1., Some(true), 7)));
        host.pointer_hover(Some(neutral), 8);
        assert!(thumb_visible(&host.build_scene(viewport, 1., Some(true), 9)), "leaving keeps it until the fade delay");
        let faded = 6 + ctk::SCROLLBAR_FADE_DELAY_NS;
        let _ = host.tick_timers(faded);
        assert!(thumb_visible(&host.build_scene(viewport, 1., Some(true), faded + 1)), "then the overlay starts to fade");
        assert!(!thumb_visible(&host.build_scene(viewport, 1., Some(true), faded + 1 + ctk::SCROLLBAR_FADE_NS)), "and is gone when the fade ends");
    }
}

#[test]
fn paint_left_stack_fits_actual_palette_and_color_body_at_native_capture_size() {
    let viewport = [1440., 900.];
    let mut session = test_session();
    assert_eq!(session.state().color_library.active_palette().swatches.len(), 17);
    let snap = apply_host_measurements(&mut session, viewport, 1., 1);
    let reports: Vec<_> = session.state().workspace.layout.measurements.iter()
        .filter(|m| matches!(m.panel, Panel::Color | Panel::Palettes))
        .map(|m| (m.panel, m.content_height)).collect();
    assert_eq!(reports, [(Panel::Color, 242.), (Panel::Palettes, 231.)]);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let (_, inventory) = host.build_scene_with_inventory(viewport, 1., Some(true), 0);
    for (panel, expected) in [
        ("Brushes", [48., 278.]),
        ("ToolSettings", [332., 278.]),
        ("Color", [616., 278.]),
    ] {
        let b = inventory.panels[panel].rect;
        assert_eq!([b[1], b[3]], expected, "{panel}: measured bodies {reports:?}");
    }
    let size = inventory.panels["ToolSettings"].elements.iter()
        .find(|e| e.kind == crate::inventory::ElementKind::Slider && e.text.as_deref() == Some("Brush size"))
        .expect("actual size slider row");
    assert_eq!([size.rect[1], size.rect[3]], [376., 36.]);
    let foreground = host.target_arr(TargetQuery::ColorSlot(layer_ui::ColorSlot::Foreground)).expect("actual foreground swatch");
    assert_eq!([foreground[1], foreground[2], foreground[3]], [840., 38., 38.]);

    let palette = session.state().color_library.active_palette();
    let original = palette.id;
    let color = palette.swatches[0].id;
    let action = |action| UiAction::Color { action: layer_ui::ColorAction::Library { action } };
    let used = session.dispatch(action(layer_ui::ColorLibraryAction::Use { id: color })).unwrap();
    assert_eq!(used.regions & regions::LAYOUT, 0);
    let imported = session.dispatch(action(layer_ui::ColorLibraryAction::Import {
        name: "Large test palette".into(),
        swatches: (0..30).map(|i| (format!("Swatch {i}"), layer_core::color::RgbColor::BLACK)).collect(),
    })).unwrap();
    assert_ne!(imported.regions & regions::LAYOUT, 0);
    let larger = apply_host_measurements(&mut session, viewport, 1., 2);
    let color_height = |snap: &UiSnapshot| snap.layout_input.resolve(viewport).groups.iter()
        .find(|g| g.active == Panel::Color).unwrap().bounds.height;
    assert!(color_height(&larger) > 278., "the larger current palette needs four rows");
    let selected = session.dispatch(action(layer_ui::ColorLibraryAction::SelectPalette { id: original })).unwrap();
    assert_ne!(selected.regions & regions::LAYOUT, 0);
    let original = apply_host_measurements(&mut session, viewport, 1., 3);
    assert_eq!(color_height(&original), 278.);
}

#[test]
fn paint_brush_captions_use_the_native_label_allocation() {
    let (_, mut host, _) = drawing_panel_fixture(WorkspacePreset::Illustrator);
    let style = layer_ui_kit::CapyTheme::light_default().metrics.typography.header;
    for dark in [false, true] {
        let (frame, inv) = host.build_scene_with_inventory([1440., 900.], 1., Some(dark), 0);
        for (label, row_y) in [("G-Pen", 92.), ("Monoline", 148.), ("Rough G-Pen", 204.), ("Blotty Ink", 260.)] {
            let width = natural_text_width(label, style.size, style.weight, false);
            let expected = [308. - width, row_y + 32., width, 18.];
            let caption = inv.panels["Brushes"].elements.iter().find(|e| e.kind == ElementKind::TextRun && e.text.as_deref() == Some(label)).unwrap();
            assert_eq!(caption.rect, expected, "{label}");
            assert!(frame.scene.display_list.commands.iter().any(|cmd| matches!(cmd,
                DrawCmd::TextRun(run) if run.text.as_ref() == label && run.align == ctk_scene::TextAlign::Start
                    && world_rect_of_cmd(&frame.scene, run.rect, run.transform).to_array() == expected)));
        }
    }
}

#[test]
fn brush_preview_rows_use_their_natural_height_in_a_fitted_drawer_and_minimum_in_a_short_dock() {
    let viewport = [1440., 900.];
    for preset in [WorkspacePreset::Photographer, WorkspacePreset::Illustrator] {
        let (mut session, mut host, mut inv) = drawing_panel_fixture(preset);
        let drawer = preset == WorkspacePreset::Photographer;
        if drawer {
            let group = session.state().workspace.layout.panel_group(Panel::Brushes).unwrap();
            session.dispatch(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group, panel: Panel::Brushes } }).unwrap();
            host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 1);
            inv = host.build_scene_with_inventory(viewport, 1., Some(true), 400_000_000).1;
        }
        let panel = &inv.panels["Brushes"];
        let rows: Vec<_> = panel.elements.iter().filter(|row| row.kind == ElementKind::ListRow).collect();
        let (first_y, row_height) = if drawer { (159., 66.) } else { (92., 54.) };
        assert_eq!(rows[0].text.as_deref(), Some("G-Pen"));
        assert_eq!([rows[0].rect[1], rows[0].rect[3], rows[1].rect[1]], [first_y, row_height, first_y + row_height + 2.]);
        if drawer {
            assert_eq!([panel.rect[1], panel.rect[2], panel.rect[3]], [84., 242., 807.]);
            assert_eq!(rows.len(), 11);
            assert_eq!(rows.last().unwrap().text.as_deref(), Some("New vector layer"));
            assert_eq!(rows.last().unwrap().rect[3], 44.);
            assert_eq!(rows.last().unwrap().rect[1] + rows.last().unwrap().rect[3] + layer_ui::PANEL_CONTENT_INSET, panel.rect[1] + panel.rect[3]);

            let short = [viewport[0], 700.];
            let snapshot = apply_host_measurements(&mut session, short, 1., 1);
            host.update_snapshot(snapshot, 400_000_001);
            let (_, resized) = host.build_scene_with_inventory(short, 1., Some(false), 800_000_000);
            let drawer = &resized.panels["Brushes"];
            assert_eq!(drawer.rect[1] + drawer.rect[3], short[1] - layer_ui::WORKSPACE_SPACING);
            assert_eq!(drawer.elements.iter().find(|row| row.kind == ElementKind::ListRow).unwrap().rect[3], 54.);
        }
    }
}

#[test]
fn photo_publishes_the_native_dock_width_and_allocates_its_three_rows() {
    ctk::with_shared_measurer(|measurer| measurer.fonts().wait_until_ready());
    let viewport = [1440., 900.];
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Photographer);
    let snapshot = apply_host_measurements(&mut session, viewport, 1., 1);
    let metrics = layer_ui::PANEL_CONTROL_METRICS;
    let font = layer_ui_kit::CAPY_METRICS.typography.header;
    let labels = [Panel::Histogram, Panel::Waveform].map(|panel| {
        let label = snapshot.layout.workspace.layout.panel_label_icon(panel, &snapshot.settings.localization).0;
        natural_text_width(&label, font.size, font.weight, false)
    });
    let tab_chrome = 2. * metrics.inset + metrics.icon_size + metrics.group_spacing;
    let width = labels.iter().sum::<f32>() + 2. * tab_chrome + layer_ui::TILE_GAP + metrics.tab_grip_width;
    let x = viewport[0] - layer_ui::WORKSPACE_SPACING - width;
    let mut host = WorkspaceHost::with_platform(Platform::Gtk);
    host.update_snapshot(snapshot, 0);
    for dark in [false, true] {
        let (_, inv) = host.build_scene_with_inventory(viewport, 1., Some(dark), 0);
        assert_eq!(["Histogram", "Properties", "Layers"].map(|panel| inv.panels[panel].rect), [
            [x, 90., width, 324.], [x, 420., width, 187.], [x, 613., width, 281.],
        ]);
    }
}

#[test]
fn l1e_work_area_and_panel_rectangles_match_gtk_measurements_at_1x_and_2x() {
    for (viewport, scale, expected_work_h) in [
        ([1600.0_f32, 1000.0_f32], 1.0_f32, 904.0_f32),
        ([800.0_f32, 500.0_f32], 2.0_f32, 290.0_f32),
    ] {
        for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
            let mut session = test_session();
            let layout = preset.layout(Platform::Gtk);
            let capture = WorkspaceCapture::from_template(&layout).unwrap();
            let prepared = PreparedWorkspace::new(capture).unwrap();
            let _ = session.adopt_workspace(prepared).unwrap();
            let _ = session.finish_workspace_startup();

            let snap = apply_host_measurements(&mut session, viewport, scale, 1);
            assert!(
                snap.layout.workspace.layout.header_presentation.height > 0.0,
                "header measurement missing for {preset:?} scale={scale}"
            );
            let shared_resolved = session
                .layout_resolve_input()
                .resolve(viewport)
                .with_panel_bridges();
            let mut host = WorkspaceHost::new();
            host.update_snapshot(snap.clone(), 0);
            let (_built, inv) = host.build_scene_with_inventory(viewport, scale, Some(true), 0);

            if preset == WorkspacePreset::Illustrator {
                assert!(
                    (inv.work_area[3] - expected_work_h).abs() <= 0.5,
                    "Illustrator work_area height {} != expected {expected_work_h} at scale={scale}",
                    inv.work_area[3]
                );
                let session_work_h = session.state().camera.work_area[3] / scale;
                assert!(
                    (session_work_h - expected_work_h).abs() <= 0.5,
                    "session camera work_area height {session_work_h} != expected {expected_work_h} at scale={scale}"
                );
            }
            assert!(
                (inv.work_area[0] - shared_resolved.work_area.x).abs() <= 0.01
                    && (inv.work_area[1] - shared_resolved.work_area.y).abs() <= 0.01
                    && (inv.work_area[2] - shared_resolved.work_area.width).abs() <= 0.01
                    && (inv.work_area[3] - shared_resolved.work_area.height).abs() <= 0.01,
                "GPU work_area {:?} diverged from shared layout {:?}",
                inv.work_area,
                shared_resolved.work_area
            );
            for group in &shared_resolved.groups {
                if group.bounds.width < 1.0 || group.bounds.height < 1.0 {
                    continue;
                }
                let key = format!("{:?}", group.active);
                let panel_inv = inv
                    .panels
                    .get(&key)
                    .unwrap_or_else(|| panic!("missing panel {key} in {preset:?} scale={scale}"));
                let expected = [
                    group.bounds.x,
                    group.bounds.y,
                    group.bounds.width,
                    group.bounds.height,
                ];
                for i in 0..4 {
                    assert!(
                        (panel_inv.rect[i] - expected[i]).abs() <= 0.5,
                        "panel {key} rect {:?} != shared {:?} in {preset:?} scale={scale}",
                        panel_inv.rect,
                        expected
                    );
                }
                assert!(
                    !panel_inv.elements.is_empty(),
                    "panel {key} rendered zero elements in {preset:?} scale={scale}"
                );
            }
        }
    }
}

#[test]
fn l1e_all_content_panels_render_real_elements_and_reflow_on_resize() {
    let all_content_panels = [
        Panel::Brushes,
        Panel::BrushSets,
        Panel::SculptSets,
        Panel::Tools,
        Panel::ToolSettings,
        Panel::Sizes,
        Panel::Color,
        Panel::Palettes,
        Panel::Navigator,
        Panel::Proof,
        Panel::Properties,
        Panel::Layers,
        Panel::Adjustments,
        Panel::FilterTypes,
        Panel::Histogram,
        Panel::Waveform,
        Panel::Stats,
    ];
    for panel in all_content_panels {
        let mut session = test_session();
        let _ = session.dispatch(UiAction::Customize {
            action: CustomizationAction::SetPanelVisible {
                panel,
                visible: true,
            },
        });
        if let Some(group) = session.state().workspace.layout.panel_group(panel) {
            let _ = session.dispatch(UiAction::SelectPanelTab { group, panel });
        }
        let snap = apply_host_measurements(&mut session, [1600.0, 1000.0], 1.0, 1);
        let mut host = WorkspaceHost::new();
        host.set_proof_texture_ready(true);
        host.update_snapshot(snap, 0);
        let (_built, inv) = host.build_scene_with_inventory([1600.0, 1000.0], 1.0, Some(true), 0);
        let key = format!("{panel:?}");
        let panel_inv = inv
            .panels
            .get(&key)
            .unwrap_or_else(|| panic!("content panel {key} not present in inventory"));
        assert!(
            panel_inv.elements.len() >= 2,
            "content panel {key} rendered only {} elements: {:?}",
            panel_inv.elements.len(),
            panel_inv.elements
        );
        if panel != Panel::Navigator {
            assert!(
                panel_inv.elements.iter().any(|e| e.kind == ElementKind::TextRun),
                "content panel {key} rendered no text runs: {:?}",
                panel_inv.elements
            );
        }
    }

    let mut session = test_session();
    let snap_wide = apply_host_measurements(&mut session, [1600.0, 1000.0], 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap_wide, 0);
    let (wide_built, wide_inv) =
        host.build_scene_with_inventory([1600.0, 1000.0], 1.0, Some(true), 0);

    let snap_narrow = apply_host_measurements(&mut session, [800.0, 500.0], 2.0, 2);
    host.update_snapshot(snap_narrow, 16_000_000);
    let (narrow_built, narrow_inv) =
        host.build_scene_with_inventory([800.0, 500.0], 2.0, Some(true), 16_000_000);

    let wide_text_count = wide_built
        .scene
        .display_list
        .commands
        .iter()
        .filter(|c| matches!(c, DrawCmd::TextRun(_)))
        .count();
    let narrow_text_count = narrow_built
        .scene
        .display_list
        .commands
        .iter()
        .filter(|c| matches!(c, DrawCmd::TextRun(_)))
        .count();
    assert!(wide_text_count >= 15, "expected rich text runs at 1x, got {wide_text_count}");
    assert!(narrow_text_count >= 10, "expected rich text runs at 2x, got {narrow_text_count}");
    let wide_layers = &wide_inv.panels["Layers"];
    let narrow_layers = &narrow_inv.panels["Layers"];
    assert!(narrow_layers.rect[3] < wide_layers.rect[3]);
}

#[test]
fn mounted_hdr_intensity_accessibility_edits_the_live_float_document_and_retires_stale_slots() {
    use accesskit::{Action, ActionData, ActionRequest, NodeId, TreeId};
    use layer_core::color::SampleDepth;
    use layer_ui::{ColorAction, ColorSlot, HdrIntensityArc};
    let request = |node: NodeId, action, data| ActionRequest { action, target_tree: TreeId::ROOT, target_node: node, data };
    let slider = |host: &WorkspaceHost| host.build_accessibility_tree().nodes.into_iter()
        .find(|(_, n)| n.author_id() == Some("color-hdr-intensity")).expect("mounted HDR slider");
    for depth in [SampleDepth::F16, SampleDepth::F32] {
        let viewport = [1600., 1000.];
        let mut document = layer_core::Document::new(layer_core::PortableId::random(), 32, 32,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = depth;
        let mut session = UiSession::new(DummyRenderer { color: document.composition().color, ..Default::default() }, document, [1600, 1000], Platform::Gtk).unwrap();
        p6_show_panel(&mut session, Panel::Color);
        session.dispatch(UiAction::Color { action: ColorAction::HdrIntensity { stops: 11.5 } }).unwrap();
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        let mut snap = apply_host_measurements(&mut session, viewport, 1., 1);
        host.update_snapshot(snap.clone(), 0);
        host.build_scene(viewport, 1., Some(true), 1);
        let (id, control) = slider(&host);
        let range = HdrIntensityArc::range(11.5, depth);
        assert_eq!((control.min_numeric_value(), control.max_numeric_value()), (Some(f64::from(range[0])), Some(f64::from(range[1]))));
        assert_eq!(control.numeric_value_step(), Some(0.1));
        for action in [Action::SetValue, Action::Increment, Action::Decrement] { assert!(control.supports_action(action)); }
        for data in [None, Some(ActionData::Value("invalid".into())), Some(ActionData::NumericValue(f64::INFINITY)), Some(ActionData::NumericValue(f64::NAN)), Some(ActionData::NumericValue(1000.))] {
            assert!(host.apply_accessibility_action(request(id, Action::SetValue, data), 2).ui_actions().next().is_none());
        }
        for (time, action, value, expected) in [(3, Action::SetValue, Some(5.), 5.), (4, Action::Increment, None, 5.1), (5, Action::Decrement, None, 5.)] {
            let out = host.apply_accessibility_action(request(id, action, value.map(ActionData::NumericValue)), time);
            let mut edits = out.into_ui_actions();
            let edit = edits.next().unwrap();
            assert!(edits.next().is_none());
            assert!(matches!(&edit, UiAction::ColorEdit { context, .. } if *context == session.color_edit_context()));
            let change = session.dispatch(edit).unwrap();
            assert!((session.state().colors.hdr_intensity() - expected).abs() < 0.001);
            snap = Arc::new(snap.publish_session(&mut session, change, time));
            host.update_snapshot(snap.clone(), time);
            host.build_scene(viewport, 1., Some(true), time);
            let (live, n) = slider(&host);
            assert_eq!(live, id);
            assert!((n.numeric_value().unwrap() - f64::from(expected)).abs() < 0.001);
        }
        let queued: Vec<_> = (0..2).map(|_| host.apply_accessibility_action(request(id, Action::Increment, None), 6).into_ui_actions().next_back().unwrap()).collect();
        for edit in queued { session.dispatch(edit).unwrap(); }
        assert!((session.state().colors.hdr_intensity() - 5.2).abs() < 0.001);
        let stale = host.apply_accessibility_action(request(id, Action::Decrement, None), 6).into_ui_actions().next_back().unwrap();
        for (time, slot) in [(7, ColorSlot::Background), (8, ColorSlot::Transparent)] {
            let change = session.dispatch(UiAction::Color { action: ColorAction::Select { slot } }).unwrap();
            snap = Arc::new(snap.publish_session(&mut session, change, time));
            host.update_snapshot(snap.clone(), time);
            assert!(host.apply_accessibility_action(request(id, Action::Increment, None), time).ui_actions().next().is_none());
            let before = session.state().colors.clone();
            session.dispatch(stale.clone()).unwrap();
            assert_eq!(session.state().colors, before);
            host.build_scene(viewport, 1., Some(true), time);
            let (current, node) = slider(&host);
            assert_ne!(current, id);
            assert!(host.apply_accessibility_action(request(id, Action::Increment, None), time).ui_actions().next().is_none());
            assert_eq!(node.is_disabled(), slot == ColorSlot::Transparent);
            if slot == ColorSlot::Transparent {
                for (action, data) in [(Action::SetValue, Some(ActionData::NumericValue(1.))), (Action::Increment, None), (Action::Decrement, None)] {
                    assert!(!node.supports_action(action));
                    assert!(host.apply_accessibility_action(request(current, action, data), time).ui_actions().next().is_none());
                }
            }
        }
    }
}

#[test]
fn mounted_touch_chords_use_the_wheel_and_layer_histories_at_their_down_origins() {
    use layer_ui::{ColorAction, CommandId};
    let vp = [1600., 1000.];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let original = session.state().colors.foreground;
    session.dispatch(UiAction::Color { action: ColorAction::QuickColor { white: true } }).unwrap();
    let white = session.state().colors.foreground;
    assert_ne!(original, white);
    let layers = session.state().layers.len();
    let mut host = WorkspaceHost::new();
    host.update_snapshot(apply_host_measurements(&mut session, vp, 1., 0), 0);
    host.build_scene(vp, 1., Some(false), 0);
    let wheel = host.target_rect(TargetQuery::ColorWheel).unwrap();
    let color_points = [0.42, 0.53, 0.6].map(|x| [wheel.x + x * wheel.width, wheel.y + 0.48 * wheel.height]);
    let stage_corner = [[0.1, 0.1], [0.9, 0.1], [0.1, 0.9], [0.9, 0.9]]
        .map(|[x, y]| [wheel.x + wheel.width * x, wheel.y + wheel.height * y])
        .into_iter().find(|point| host.latest_layout().hits.hit_test(*point).is_some_and(|(_, hit, _)|
            matches!(host.latest_layout().parts.panel(*hit), Some((Panel::Color, PanelPart::ColorWheelStage { .. })))))
        .expect("uncovered stage corner outside the wheel disk");
    let layer = session.state().layer_tools.editing_layer.as_ref().unwrap().id;
    let row = host.target_rect(TargetQuery::LayerRow(layer)).unwrap();
    let row_points = [0.43, 0.57].map(|x| [row.x + x * row.width, row.y + row.height * 0.5]);
    let mut ms = 100;
    let mut chord = |session: &mut UiSession<DummyRenderer>, points: &[[f32; 2]]| {
        for phase in [ContactPhase::Down, ContactPhase::Up] {
            for (i, &point) in points.iter().enumerate() {
                ms += 10;
                for action in host.touch_event(i as u64 + 1, phase, point, vp, ms * 1_000_000).into_ui_actions() {
                    session.dispatch(action).unwrap();
                }
            }
        }
        ms += 900;
    };
    chord(&mut session, &color_points[..2]);
    assert_eq!(session.state().colors.foreground, original, "two fingers undo the wheel edit");
    chord(&mut session, &color_points);
    assert_eq!(session.state().colors.foreground, white, "three fingers redo the wheel edit");
    chord(&mut session, &[color_points[0], stage_corner]);
    assert_eq!(session.state().colors.foreground, white, "a stage corner cannot join a wheel tap or commit the first pick");
    chord(&mut session, &[color_points[0], row_points[0]]);
    assert_eq!(session.state().colors.foreground, white);
    assert_eq!(session.state().layer_tools.opacity_popup, None);
    chord(&mut session, &row_points);
    assert_eq!(session.state().layer_tools.opacity_popup, Some(layer));
    assert_eq!(session.state().layers.len(), layers, "panel chords do not change drawing history");
}

impl A11yHarness {
    fn touch_sync(&mut self, id: u64, phase: ContactPhase, point: [f32; 2]) {
        let out = self.touch(id, phase, point);
        if out.ui_actions().next().is_some() { self.sync(out.into_ui_actions()); }
    }

    fn layer_point(&self, id: u64, fraction: f32) -> [f32; 2] {
        let row = self.host.target_rect(TargetQuery::LayerRow(id)).unwrap();
        [row.x + fraction * row.width, row.y + row.height * 0.5]
    }
}

#[test]
fn mounted_touch_chords_merge_the_down_rows_after_both_fingers_move_off_them() {
    use ContactPhase::{Down, Move, Up};
    let mut h = A11yHarness::windows();
    h.sync([UiAction::Invoke { command: CommandId::AddLayer }, UiAction::Invoke { command: CommandId::AddLayer }]);
    let rows = &h.session.state().layers;
    let count = rows.len();
    let outer = [rows[0].id, rows[2].id];
    let [first, last] = outer.map(|row| h.layer_point(row, 0.5));
    h.touch_sync(1, Down, first);
    h.touch_sync(2, Down, last);
    let center = (first[1] + last[1]) * 0.5;
    let nearer = [[first[0], center - 3.], [last[0], center + 3.]];
    for (index, point) in nearer.into_iter().enumerate() { h.touch_sync(index as u64 + 1, Move, point); }
    h.touch_sync(1, Up, nearer[0]);
    assert_eq!(h.session.state().layers.len(), count);
    h.touch_sync(2, Up, nearer[1]);
    assert_eq!(h.session.state().layers.len(), count - 2, "the pinch merges the full original range");
    assert!(h.session.state().layer_tools.opacity_popup.is_none());
}

#[test]
fn mounted_touch_chords_hold_loads_saved_contents_once_without_tapping_on_release() {
    use ContactPhase::{Down, Up};
    let mut h = A11yHarness::windows();
    h.sync([CommandId::SelectAll, CommandId::SaveSelectionLayer, CommandId::ReturnToArtwork, CommandId::Deselect]
        .map(|command| UiAction::Invoke { command }));
    h.sync([UiAction::Layer { action: LayerAction::CancelRename }]);
    let row = h.session.state().layers.iter().find(|row| row.selection_layer).unwrap().id;
    assert!(!h.session.state().layer_tools.has_selection);
    let points = [0.48, 0.59].map(|x| h.layer_point(row, x));
    h.touch_sync(1, Down, points[0]);
    h.touch_sync(2, Down, points[1]);
    let due = h.host.next_timer_ns().expect("two held contacts must arm the timer");
    let out = h.host.tick_timers(due);
    assert!(out.ui_actions().any(|a| matches!(a, UiAction::LayerGesture { gesture: layer_ui::LayerGesture::Contents(id), .. } if *id == row)));
    h.time_ns = due;
    h.sync(out.into_ui_actions());
    assert!(h.session.state().layer_tools.has_selection);
    h.sync([UiAction::Invoke { command: CommandId::Deselect }]);
    for (index, point) in points.into_iter().enumerate() { h.touch_sync(index as u64 + 1, Up, point); }
    assert!(!h.session.state().layer_tools.has_selection);
    assert!(h.session.state().layer_tools.opacity_popup.is_none());
}

#[test]
fn mounted_touch_chords_on_nested_visibility_and_title_keep_the_single_tap_on_the_button() {
    use ContactPhase::{Down, Up};
    let mut h = A11yHarness::windows();
    let id = h.session.state().layer_tools.editing_layer.as_ref().unwrap().id;
    let row = h.layer_point(id, 0.55);
    let eye = rect_center(non_empty_bounds(h.tree().req(&format!("layer-{id}-visibility")).1));
    let visible = |h: &A11yHarness| h.session.state().layers.iter().find(|l| l.id == id).unwrap().visible;
    assert!(visible(&h));
    h.touch_sync(1, Down, eye);
    h.touch_sync(2, Down, row);
    h.touch_sync(1, Up, eye);
    h.touch_sync(2, Up, row);
    assert!(visible(&h), "the first contact must relinquish the visibility button");
    assert_eq!(h.session.state().layer_tools.opacity_popup, Some(id));
    h.sync([UiAction::Layer { action: LayerAction::CloseOpacity { generation: None } }]);
    h.time_ns += 1_000_000_000;
    h.touch_sync(3, Down, eye);
    h.touch_sync(3, Up, eye);
    assert!(!visible(&h), "a single physical tap still operates the nested button");
}

#[test]
fn mounted_touch_chords_already_accepted_by_a_row_cannot_open_opacity_in_the_next_drawing() {
    use ContactPhase::{Down, Up};
    let mut h = A11yHarness::windows();
    let id = h.session.state().layer_tools.editing_layer.as_ref().unwrap().id;
    let [first, last] = [0.44, 0.59].map(|x| h.layer_point(id, x));
    h.touch_sync(1, Down, first);
    h.touch_sync(2, Down, last);
    h.touch_sync(1, Up, first);
    let accepted = h.touch(2, Up, last);
    assert!(accepted.ui_actions().any(|a| matches!(a, UiAction::LayerGesture { gesture: layer_ui::LayerGesture::Opacity(row), .. } if *row == id)));
    let mut next = test_session_for(Platform::Windows);
    next.inherit_window_state(&h.session).unwrap();
    assert!(next.state().layers.iter().any(|l| l.id == id), "the same row ID is live in the replacement drawing");
    assert_ne!(next.state().document_file.epoch, h.session.state().document_file.epoch);
    for action in accepted.into_ui_actions() { next.dispatch(action).unwrap(); }
    assert!(next.state().layer_tools.opacity_popup.is_none());
}

#[test]
fn mounted_touch_chords_cannot_undo_color_in_a_replacement_paint_slot() {
    use layer_ui::{ColorAction, ColorSlot};
    use ContactPhase::{Down, Up};
    for change_before_release in [false, true] {
        let mut h = A11yHarness::windows();
        let color = |action| UiAction::Color { action };
        h.sync([color(ColorAction::QuickColor { white: true })]);
        let wheel = h.host.target_rect(TargetQuery::ColorWheel).unwrap();
        let [first, last] = [0.42, 0.57].map(|x| [wheel.x + wheel.width * x, wheel.y + wheel.height * 0.48]);
        h.touch_sync(1, Down, first);
        h.touch_sync(2, Down, last);
        h.touch_sync(1, Up, first);
        let switch = color(ColorAction::Select { slot: ColorSlot::Background });
        if change_before_release { h.sync([switch.clone()]); }
        let accepted = h.touch(2, Up, last);
        if change_before_release {
            assert!(!accepted.ui_actions().any(|a| matches!(a, UiAction::ColorEdit { .. })));
        } else {
            assert!(accepted.ui_actions().any(|a| matches!(a, UiAction::ColorEdit { action: ColorAction::Undo, .. })));
            h.sync([switch]);
        }
        h.sync([color(ColorAction::QuickColor { white: false })]);
        let active = h.session.state().colors.clone();
        h.sync(accepted.into_ui_actions());
        assert_eq!(h.session.state().colors, active, "an old touch must leave the replacement slot's history alone");
        h.sync([color(ColorAction::Undo)]);
        assert_ne!(h.session.state().colors.background, active.background, "the replacement slot had its own undoable edit");
    }
}

#[test]
fn color_wheel_hdr_arc_and_navigator_interactions() {
    let mut session = test_session();
    for panel in [Panel::Color, Panel::Navigator] {
        let _ = session.dispatch(UiAction::Customize {
            action: CustomizationAction::SetPanelVisible {
                panel,
                visible: true,
            },
        });
    }
    if let Some(group) = session.state().workspace.layout.panel_group(Panel::Color) {
        let _ = session.dispatch(UiAction::SelectPanelTab {
            group,
            panel: Panel::Color,
        });
    }
    let sdr_snap = apply_host_measurements(&mut session, [1600.0, 1000.0], 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(sdr_snap.clone(), 0);
    let built_sdr = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);
    assert!(host.target_arr(TargetQuery::ColorWheel).is_some());
    assert!(host.target_arr(TargetQuery::ColorHdrArc).is_none());
    assert!(
        built_sdr
            .scene
            .display_list
            .commands
            .iter()
            .any(|c| layer_ui_kit::color_shaders::is_color_control_cmd(c, layer_ui_kit::color_shaders::ColorControlKind::Wheel))
    );

    let mut hdr_snap = (*sdr_snap).clone();
    hdr_snap.is_float_document = true;
    hdr_snap.display_headroom = 4.0;
    Arc::make_mut(&mut hdr_snap.brush)
        .colors
        .set_document_depth(layer_core::color::SampleDepth::F16)
        .unwrap();
    let hdr_arc = Arc::new(hdr_snap);
    host.update_snapshot(hdr_arc, 1_000_000);
    let built_hdr = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 1_000_000);
    assert!(
        built_hdr
            .scene
            .display_list
            .commands
            .iter()
            .any(|c| layer_ui_kit::color_shaders::is_color_control_cmd(c, layer_ui_kit::color_shaders::ColorControlKind::HdrArc))
    );

    let wheel = host.target_arr(TargetQuery::ColorWheel).expect("color:wheel");
    let geom = layer_ui::ColorWheelGeometry::new(wheel[2]).unwrap();
    let hue_pt = geom.hue_marker(120.0);
    let hue_world = [wheel[0] + hue_pt[0], wheel[1] + hue_pt[1]];
    let down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        hue_world,
        [1600.0, 1000.0],
        2_000_000,
    );
    assert!(down.consumed);
    assert!(down.ui_actions().any(|a| matches!(
        a,
        UiAction::ScopedColorContact {
            phase: ContactPhase::Down,
            action: Some(layer_ui::ColorAction::PickWheel {
                part: layer_ui::ColorWheelPart::Hue,
                ..
            }),
            ..
        }
    )));
    let up = host.pointer_event(
        ContactPhase::Up,
        PointerButton::Primary,
        hue_world,
        [1600.0, 1000.0],
        3_000_000,
    );
    assert!(up.ui_actions().any(|a| matches!(
        a,
        UiAction::ScopedColorContact {
            phase: ContactPhase::Up, action: None, ..
        }
    )));

    let stage = host.target_arr(TargetQuery::ColorHdrArc).expect("color:hdr-arc");
    let arc_geom = layer_ui::HdrIntensityArc::new(stage[2]).unwrap();
    let p_hi = arc_geom.point(0.75);
    let world_hi = [stage[0] + p_hi[0], stage[1] + p_hi[1]];
    let arc_down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        world_hi,
        [1600.0, 1000.0],
        10_000_000,
    );
    assert!(arc_down.ui_actions().any(|a| matches!(
        a,
        UiAction::ScopedColorContact {
            phase: ContactPhase::Down, action: Some(layer_ui::ColorAction::HdrIntensity { stops }), ..
        } if *stops > 2.0
    )));
    let _ = host.pointer_event(
        ContactPhase::Up,
        PointerButton::Primary,
        world_hi,
        [1600.0, 1000.0],
        15_000_000,
    );
    let arc_dbl = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        world_hi,
        [1600.0, 1000.0],
        100_000_000,
    );
    assert!(arc_dbl.ui_actions().any(|a| matches!(
        a,
        UiAction::ScopedColorContact {
            phase: ContactPhase::Down, action: Some(layer_ui::ColorAction::HdrIntensity { stops }), ..
        } if (*stops - 0.0).abs() < 1e-4
    )));

    if let Some(group) = session.state().workspace.layout.panel_group(Panel::Navigator) {
        let _ = session.dispatch(UiAction::SelectPanelTab {
            group,
            panel: Panel::Navigator,
        });
    }
    let nav_snap = apply_host_measurements(&mut session, [1600.0, 1000.0], 1.0, 2);
    host.update_snapshot(nav_snap, 200_000_000);
    let built_nav = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 200_000_000);
    assert_eq!(built_nav.panels.navigator_overviews.len(), 1);
    assert!(
        built_nav
            .scene
            .display_list
            .commands
            .iter()
            .any(|c| matches!(c, DrawCmd::Image { texture_id: layer_ui_kit::components::charts::NAVIGATOR_TEXTURE_ID, .. }))
    );
    let nav = host.target_arr(TargetQuery::NavigatorOverview).expect("navigator:overview");
    let nav_center = [nav[0] + nav[2] * 0.5, nav[1] + nav[3] * 0.5];
    let nav_down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        nav_center,
        [1600.0, 1000.0],
        210_000_000,
    );
    assert!(nav_down.ui_actions().any(|a| matches!(
        a,
        UiAction::Navigator {
            phase: ContactPhase::Down,
            ..
        }
    )));
    let nav_mv = host.pointer_event(
        ContactPhase::Move,
        PointerButton::Primary,
        [nav_center[0] + 18.0, nav_center[1] + 10.0],
        [1600.0, 1000.0],
        220_000_000,
    );
    assert!(nav_mv.ui_actions().any(|a| matches!(
        a,
        UiAction::Navigator {
            phase: ContactPhase::Move,
            ..
        }
    )));
    let nav_up = host.pointer_event(
        ContactPhase::Up,
        PointerButton::Primary,
        [nav_center[0] + 18.0, nav_center[1] + 10.0],
        [1600.0, 1000.0],
        230_000_000,
    );
    assert!(nav_up.ui_actions().any(|a| matches!(
        a,
        UiAction::Navigator {
            phase: ContactPhase::Up,
            ..
        }
    )));
}

#[test]
fn l1d_popup_tooltip_inline_rename_ime_and_accesskit_tree() {
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    let snap = snap_from(&mut session, None, 0);
    host.update_snapshot(snap, 1_000_000);
    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 1_000_000);

    let menu_btn = host.target_arr(TargetQuery::MainMenu).expect("menu:main");
    let mc = [menu_btn[0] + menu_btn[2] * 0.5, menu_btn[1] + menu_btn[3] * 0.5];
    let open = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        mc,
        [1600.0, 1000.0],
        2_000_000,
    );
    assert!(open.popup_changed);
    let popup = host.active_menu_popup().expect("active menu popup").clone();
    assert!(popup.grab && !popup.items.is_empty());
    let popup_scene = host.popup_scene(ctk::PopupSlot::Menu, Some(true), 1.0).unwrap();
    assert!(!popup_scene.display_list.commands.is_empty());
    let enabled_item = popup.items.iter().find(|i| i.enabled).expect("enabled menu item");
    let item_center = host.menu_row_center(enabled_item.rect);
    assert!(host.popup_pointer_motion(item_center));
    let hovered_tree = host.native_popup_a11y().expect("native menu");
    let hovered = hovered_tree.nodes.iter().find(|(id, _)| *id == hovered_tree.focus).unwrap();
    assert_eq!((hovered.1.role(), hovered.1.label()), (accesskit::Role::MenuItem, Some(enabled_item.label.as_str())));
    let hovered_popup_scene = host.popup_scene(ctk::PopupSlot::Menu, Some(true), 1.0).unwrap();
    assert!(hovered_popup_scene.display_list.commands.len() > popup_scene.display_list.commands.len());
    assert!(!host.popup_pointer_motion(item_center));

    let esc = host.key_event(
        &KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE,
            utf8: String::new(),
            modifiers: KeyModifiers::default(),
        },
        3_000_000,
    );
    assert!(esc.popup_changed);
    assert!(host.active_menu_popup().is_none());
    assert!(host.native_popup_a11y().is_none());

    let zen = host.target_arr(TargetQuery::Zen).expect("zen");
    let zc = [zen[0] + zen[2] * 0.5, zen[1] + zen[3] * 0.5];
    let tip_arm = host.pointer_hover(Some(zc), 4_000_000);
    assert!(!tip_arm.popup_changed);
    assert!(host.active_tooltip_popup().is_none());
    let due = host.next_timer_ns().expect("tooltip timer armed");
    let tip_open = host.tick_timers(due);
    assert!(tip_open.popup_changed);
    assert!(host.active_tooltip_popup().is_some());
    let tip_close = host.pointer_hover(None, due + 1_000_000);
    assert!(tip_close.popup_changed);
    assert!(host.active_tooltip_popup().is_none());

    let first_id = session.state().layers[0].id;
    let row = host
        .target_arr(TargetQuery::LayerRow(first_id))
        .expect("layer row");
    let rc = [row[0] + row[2] * 0.6, row[1] + row[3] * 0.5];
    let _ = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        rc,
        [1600.0, 1000.0],
        10_000_000,
    );
    let _ = host.pointer_event(
        ContactPhase::Up,
        PointerButton::Primary,
        rc,
        [1600.0, 1000.0],
        20_000_000,
    );
    let dbl = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        rc,
        [1600.0, 1000.0],
        100_000_000,
    );
    assert!(dbl.ui_actions().any(|a| matches!(
        a,
        UiAction::Layer {
            action: layer_ui::LayerAction::BeginRename { id }
        } if *id == first_id
    )));
    assert!(host.layer_rename_text().is_some());
    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 110_000_000);
    assert!(host.target_arr(TargetQuery::LayerRenameInput).is_some());

    let preedit_out = host.ime_event(
        &ImeEvent {
            preedit: Some("にほん".to_owned()),
            preedit_cursor: Some((0, "にほん".len() as i32)),
            ..Default::default()
        },
        120_000_000,
    );
    assert!(preedit_out.ime_changed);
    let ime_state = host.ime_state();
    assert!(ime_state.enabled && ime_state.composing);
    assert!(ime_state.cursor_rect.width >= 2.0 && ime_state.cursor_rect.height >= 2.0);

    let commit_out = host.ime_event(
        &ImeEvent {
            commit: Some("日本".to_owned()),
            ..Default::default()
        },
        130_000_000,
    );
    assert!(commit_out.ime_changed);
    assert_eq!(
        host.layer_rename_text().unwrap(),
        "日本"
    );

    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 131_000_000);
    let tree = host.build_accessibility_tree();
    let rename = crate::a11y::LAYER_RENAME_NODE_ID;
    let run = ctk::a11y::text_run_id(rename);
    let input = &tree.nodes.iter().find(|(id, _)| *id == rename).expect("rename input").1;
    let text = &tree.nodes.iter().find(|(id, _)| *id == run).expect("rename text run").1;
    let target = host.target_rect(TargetQuery::LayerRenameInput).expect("live rename hit");
    let bounds = ctk::a11y::ak_rect(target);
    assert_eq!(input.value(), Some("日本"));
    assert_eq!(input.bounds(), Some(bounds));
    assert_eq!(text.bounds(), Some(bounds));
    assert!(input.children().contains(&run));
    assert_eq!(tree.focus, rename);

    let enter = host.key_event(
        &KeyPress {
            keysym: ctk::text_edit::KEYSYM_RETURN,
            utf8: "\r".to_owned(),
            modifiers: KeyModifiers::default(),
        },
        140_000_000,
    );
    assert!(enter.ui_actions().any(|a| matches!(
        a,
        UiAction::Layer {
            action: layer_ui::LayerAction::Rename { id, name }
        } if *id == first_id && name == "日本"
    )));
    assert!(host.layer_rename_text().is_none());
    let _ = host.build_scene([1600.0, 1000.0], 1.0, Some(true), 141_000_000);
    assert!(host.target_rect(TargetQuery::LayerRenameInput).is_none());
    let retired = host.build_accessibility_tree();
    assert!(retired.nodes.iter().all(|(id, _)| *id != rename && *id != run));
    let stale = host.apply_accessibility_action(accesskit::ActionRequest {
        action: accesskit::Action::SetValue,
        target_tree: accesskit::TreeId::ROOT,
        target_node: rename,
        data: Some(accesskit::ActionData::Value("stale".into())),
    }, 142_000_000);
    assert!(!stale.consumed && stale.ui_actions().next().is_none());
    assert!(host.layer_rename_text().is_none());
    let _ = session.dispatch(enter.into_ui_actions().next().unwrap());
}

#[test]
fn mounted_toolbar_tile_activates_only_inside_and_rejects_a_retired_presented_tile() {
    let mut h = A11yHarness::windows();
    let tree = h.tree();
    let (node, button) = tree.by_prefix_and_label("tile-toolbar-", "Blend");
    let inside = rect_center(non_empty_bounds(button));
    let panel = Panel::Toolbar;
    let tile = h.snap.layout.workspace.layout.panel(panel).unwrap().tiles().iter()
        .find(|t| crate::a11y::toolbar_tile_node_id(panel, t.id) == node).unwrap().id;
    h.host.record_submitted_scene(1);
    h.host.ack_scene_presented(1);
    let viewport = h.viewport;
    let pointer = |host: &mut WorkspaceHost, phase, pos, t| host.dispatch_pointer_for_scene(
        ctk::PointerEvent::mouse(ctk::MouseButton::Primary, phase, pos, viewport, t), 1, None);
    assert!(pointer(&mut h.host, ctk::PointerPhase::Down, inside, 1).ui_actions().next().is_none());
    assert!(h.host.has_pointer_capture());
    assert!(pointer(&mut h.host, ctk::PointerPhase::Up, [0., 0.], 2).ui_actions().next().is_none());
    assert!(!h.host.has_pointer_capture());
    pointer(&mut h.host, ctk::PointerPhase::Down, inside, 3);
    assert_eq!(pointer(&mut h.host, ctk::PointerPhase::Up, inside, 4).into_ui_actions().collect::<Vec<_>>(), [UiAction::ActivateTile { panel, tile }]);
    pointer(&mut h.host, ctk::PointerPhase::Down, inside, 5);
    h.session.dispatch(UiAction::Customize { action: CustomizationAction::RemoveTool { panel, tile } }).unwrap();
    h.host.update_snapshot(snap_from(&mut h.session, Some(&h.snap), h.seq + 1), 6);
    assert!(pointer(&mut h.host, ctk::PointerPhase::Up, inside, 6).ui_actions().next().is_none());
    assert!(!h.host.has_pointer_capture());
}

#[test]
fn held_toolbar_tile_reorders_once_and_persists_while_a_cancelled_drag_changes_nothing() {
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(Arc::clone(&snap), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let mut tiles: Vec<_> = host.latest_layout().hits.iter().filter_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
        Some((Panel::Toolbar, PanelPart::ToolbarTile { tile_id, control })) if control.slider().is_none() => Some((tile_id, *rect)),
        _ => None,
    }).collect();
    tiles.sort_by(|a, b| (a.1.y, a.1.x).partial_cmp(&(b.1.y, b.1.x)).unwrap());
    let ((moved, from), (_, to)) = (tiles[0], tiles[3]);
    let order = |session: &UiSession<DummyRenderer>| session.durable_workspace().layout.panel(Panel::Toolbar).unwrap()
        .tiles().iter().map(|t| t.id).collect::<Vec<_>>();
    let before = order(&session);
    let center = |r: ctk_scene::Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];
    for cancel in [true, false] {
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let t = if cancel { 10_000_000 } else { 2_000_000_000 };
        let mut actions = host.pointer_event(ContactPhase::Down, PointerButton::Primary, center(from), viewport, t).into_ui_actions().collect::<Vec<_>>();
        actions.extend(host.tick_timers(t + ctk::LONG_PRESS_NS).into_ui_actions());
        actions.extend(host.pointer_event(ContactPhase::Move, PointerButton::Primary, center(to), viewport, t + 600_000_000).into_ui_actions());
        assert!(host.build_scene(viewport, 1.0, Some(true), t + 600_000_000).scene.display_list.commands.iter()
            .any(|cmd| matches!(cmd, DrawCmd::QuadSdf { rect, border_width, .. } if *border_width == 2. && rect.width == from.width
                && (rect.x - (from.x + center(to)[0] - center(from)[0])).abs() < 0.5)), "the lifted tile follows the contact");
        let end = if cancel { ContactPhase::Cancel } else { ContactPhase::Up };
        actions.extend(host.pointer_event(end, PointerButton::Primary, center(to), viewport, t + 700_000_000).into_ui_actions());
        assert!(matches!(actions.first(), Some(UiAction::DragWorkspace { item: DockItem::Tile { panel: Panel::Toolbar, tile }, phase: ContactPhase::Down, .. }) if *tile == moved));
        for action in actions { session.dispatch(action).unwrap(); }
        let snap = snap_from(&mut session, Some(&host.latest_layout().snapshot.clone().unwrap()), 3);
        host.update_snapshot(snap, t + 800_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), t + 800_000_000);
        assert_eq!(order(&session) == before, cancel);
    }
    let after = order(&session);
    assert!(after.iter().position(|id| *id == moved) > before.iter().position(|id| *id == moved));
    session.dispatch(UiAction::Invoke { command: CommandId::UndoWorkspace }).unwrap();
    assert_eq!(order(&session), before, "one completed move is one undo step");
}

#[test]
fn tool_picker_searches_selects_and_adds_tools_and_the_manager_deletes_after_its_prompt() {
    use crate::{dialogs::DialogItem, overlays::OverlayPart};
    use layer_ui_kit::components::form::{FormPart, FormTarget};
    let form = |item, target| move |p: &OverlayPart| *p == OverlayPart::Form(FormPart { item, target });
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    let tiles = |session: &UiSession<DummyRenderer>| session.durable_workspace().layout.panel(Panel::Toolbar).ok().map(|p| p.tiles().len());
    let before = tiles(&session);
    let mut t = 0;
    let mut run = |session: &mut UiSession<DummyRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, actions: Vec<UiAction>| {
        for action in actions {
            let change = session.dispatch(action).unwrap();
            *snap = Arc::new(snap.publish_session(session, change, 0));
        }
        t += 1_000_000;
        host.update_snapshot(Arc::clone(snap), t);
        let _ = host.build_scene(viewport, 1.0, Some(true), t);
    };
    let click = |host: &mut WorkspaceHost, part: &dyn Fn(&OverlayPart) -> bool| {
        let rect = host.latest_layout().hits.iter().find_map(|(r, h)| host.latest_layout().parts.with_overlay(*h, |p| part(p).then_some(*r)).flatten()).unwrap();
        let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        let mut actions: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, center, viewport, 1).into_ui_actions().collect();
        actions.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, center, viewport, 2).into_ui_actions());
        actions
    };
    run(&mut session, &mut host, &mut snap, vec![UiAction::Customize { action: CustomizationAction::InsertTools { panel: Panel::Toolbar, before: None } }]);
    let card = host.latest_layout().hits.iter().find_map(|(r, h)| host.latest_layout().parts.with_overlay(*h, |p| (*p == OverlayPart::DialogCard).then_some(*r)).flatten()).unwrap();
    let centre = [card.x + card.width * 0.5, card.y + card.height * 0.5];
    assert!(host.scroll_event(centre, [0., 200.], 3).needs_rebuild, "the long tool list scrolls");
    host.scroll_event(centre, [0., -200.], 4);
    assert!(click(&mut host, &form(DialogItem::ToolSearch, FormTarget::Field)).is_empty());
    let typed: Vec<_> = "zoom in".chars().flat_map(|c| host.key_event(&KeyPress { keysym: c as u32, utf8: c.to_string(), modifiers: KeyModifiers::default() }, 5)
        .into_ui_actions().collect::<Vec<_>>()).collect();
    assert!(matches!(typed.last(), Some(UiAction::Customize { action: CustomizationAction::PickerSearch { query } }) if query == "zoom in"));
    run(&mut session, &mut host, &mut snap, typed);
    let choice = snap.tool_picker.as_ref().unwrap().choices[0].control;
    let select = click(&mut host, &form(DialogItem::ToolChoices, FormTarget::Option(0)));
    assert!(matches!(select.as_slice(), [UiAction::Customize { action: CustomizationAction::PickerSelect { control, selected: true } }] if *control == choice));
    run(&mut session, &mut host, &mut snap, select);
    let confirm = click(&mut host, &form(DialogItem::Header(layer_ui::DialogHeaderAction::Primary), FormTarget::Activate));
    run(&mut session, &mut host, &mut snap, confirm);
    assert!(snap.tool_picker.is_none());
    assert_eq!(tiles(&session), before.map(|n| n + 1), "the confirmed tool is saved in the workspace");

    run(&mut session, &mut host, &mut snap, vec![UiAction::Invoke { command: CommandId::ManageToolbars }]);
    let toolbar = snap.toolbar_manager.as_ref().unwrap().toolbars.iter().position(|t| t.panel == Panel::Toolbar).unwrap();
    let row = click(&mut host, &form(DialogItem::Toolbars, FormTarget::Option(toolbar)));
    run(&mut session, &mut host, &mut snap, row);
    let delete = click(&mut host, &form(DialogItem::DeleteToolbar, FormTarget::Activate));
    run(&mut session, &mut host, &mut snap, delete);
    assert!(snap.toolbar_prompt.as_ref().is_some_and(|p| p.destructive));
    let confirm = click(&mut host, &form(DialogItem::Header(layer_ui::DialogHeaderAction::Primary), FormTarget::Activate));
    run(&mut session, &mut host, &mut snap, confirm);
    assert_eq!(tiles(&session), None, "the deleted toolbar leaves the saved workspace");
    assert!(host.key_event(&KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() }, 9)
        .ui_actions().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::CloseToolbarManager })));
}

#[test]
fn tn_1_toolbar_rename_prompt_takes_a_typed_name_and_enter_confirms() {
    use crate::{dialogs::DialogItem, overlays::OverlayPart};
    use layer_ui_kit::components::form::{FormPart, FormTarget};
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    let mut t = 0;
    let mut run = |session: &mut UiSession<DummyRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, actions: Vec<UiAction>| {
        for action in actions {
            let change = session.dispatch(action).unwrap();
            *snap = Arc::new(snap.publish_session(session, change, 0));
        }
        t += 1_000_000;
        host.update_snapshot(Arc::clone(snap), t);
        let _ = host.build_scene(viewport, 1.0, Some(true), t);
    };
    run(&mut session, &mut host, &mut snap, vec![UiAction::Customize { action: CustomizationAction::RenameToolbar { panel: Panel::Toolbar } }]);
    assert!(snap.toolbar_prompt.as_ref().is_some_and(|prompt| prompt.name.is_some()));
    let _ = host.build_scene(viewport, 1.0, Some(true), 9_000_000);
    assert_eq!(host.focused_a11y_node(), OverlayPart::Form(FormPart { item: DialogItem::PromptName, target: FormTarget::Field }).node(),
        "PP-2: like GTK's alert entry, the name field takes focus");
    let field = OverlayPart::Form(FormPart { item: DialogItem::PromptName, target: FormTarget::Field });
    let rect = host.latest_layout().hits.iter().find_map(|(r, h)| host.latest_layout().parts.with_overlay(*h, |p| (*p == field).then_some(*r)).flatten())
        .expect("the prompt shows its name field");
    let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, center, viewport, 1);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, center, viewport, 2);
    let typed: Vec<_> = host.key_event(&KeyPress { keysym: 'X' as u32, utf8: "X".into(), modifiers: KeyModifiers::default() }, 3).into_ui_actions().collect();
    assert!(typed.iter().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::ToolbarName { name } } if name.ends_with('X'))), "{typed:?}");
    run(&mut session, &mut host, &mut snap, typed);
    let entered: Vec<_> = host.key_event(&KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: "\r".into(), modifiers: KeyModifiers::default() }, 4).into_ui_actions().collect();
    assert!(entered.iter().any(|a| *a == UiAction::Customize { action: CustomizationAction::ConfirmToolbar }), "{entered:?}");
}

#[test]
fn retained_toolbar_reacts_to_published_command_availability_without_rebuilding_equal_snapshot() {
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let before = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(Arc::clone(&before), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let (panel, tile_id, rect) = host.latest_layout().hits.iter().find_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
        Some((panel, PanelPart::ToolbarTile { tile_id, control: layer_ui::ToolbarControl::Command { command: CommandId::Undo } })) => Some((panel, tile_id, *rect)),
        _ => None,
    }).expect("enabled Undo after adding a layer");
    let group = before.layout.workspace.layout.panel_group(panel).expect("toolbar group");
    let initial = host.group_revision(group).unwrap();
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let position = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
    let mouse = |phase, time| ctk::PointerEvent::mouse(ctk::MouseButton::Primary, phase, position, viewport, time);
    host.dispatch_pointer_for_scene(mouse(ctk::PointerPhase::Down, 1), 1, None);
    let change = session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    assert!(!session.command(CommandId::Undo).enabled);
    let next = Arc::new(before.publish_session(&mut session, change, 3));
    host.update_snapshot(Arc::clone(&next), 1_000_000);
    let release = host.dispatch_pointer_for_scene(mouse(ctk::PointerPhase::Up, 1_000_000), 1, None);
    assert!(release.ui_actions().next().is_none(), "releasing the presented Undo must respect its new disabled state");
    let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000);
    assert!(host.group_revision(group).unwrap() > initial);
    assert!(!host.latest_layout().hits.iter().any(|(_, hit)| matches!(host.latest_layout().parts.panel(*hit),
        Some((p, PanelPart::ToolbarTile { tile_id: t, .. })) if p == panel && t == tile_id)),
        "disabled command must retire the previously clickable tile hit");

    let settled = host.group_revision(group).unwrap();
    let equal = next.publish_session(&mut session, UiChange { regions: regions::COMMANDS, ..next.change }, 4);
    host.update_snapshot(Arc::new(equal), 2_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 2_000_000);
    assert_eq!(host.group_revision(group).unwrap(), settled,
        "a republished equal command list must not dirty its mounted toolbar");
}

thread_local! {
    static MOUNTED_BUILDS: std::cell::RefCell<Option<Vec<crate::hit::ComponentKey>>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn record_mounted_build(key: crate::hit::ComponentKey) {
    MOUNTED_BUILDS.with_borrow_mut(|builds| { if let Some(builds) = builds { builds.push(key); } });
}

#[test]
fn brush_only_publication_skips_unchanged_mounted_chrome_builds() {
    let vp = [1600., 1000.];
    let mut session = test_session();
    let first = apply_host_measurements(&mut session, vp, 1., 0);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(first.clone(), 0);
    MOUNTED_BUILDS.set(Some(Vec::new()));
    host.build_scene(vp, 1., Some(true), 0);
    let initial = MOUNTED_BUILDS.replace(Some(Vec::new())).unwrap();
    assert!(initial.contains(&crate::hit::ComponentKey::Header) && initial.contains(&crate::hit::ComponentKey::Workspace));
    let mut next = (*first).clone();
    Arc::make_mut(&mut next.brush).brush.diameter += 9.;
    host.update_snapshot(Arc::new(next), 1);
    host.build_scene(vp, 1., Some(true), 1);
    let after = MOUNTED_BUILDS.take().unwrap();
    assert!(after.iter().any(|k| matches!(k, crate::hit::ComponentKey::Group(_))));
    assert!(!after.iter().any(|k| matches!(k, crate::hit::ComponentKey::Header | crate::hit::ComponentKey::Workspace | crate::hit::ComponentKey::Bridges)));
    assert!(after.len() + 2 <= initial.len(), "{initial:?} then {after:?}");
}

#[test]
fn changing_only_type_metrics_rebuilds_the_mounted_camera_readout() {
    let mut session = test_session();
    let viewport = [1600., 1000.];
    let snapshot = apply_host_measurements(&mut session, viewport, 1., 0);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snapshot, 0);
    let mut theme = layer_ui_kit::CapyTheme::default();
    let measure = |scene: &crate::BuiltScene| scene.scene.display_list.commands.iter().find_map(|cmd| match cmd {
        ctk_scene::DrawCmd::TextRun(run) if run.text.contains("% · ") && run.font_weight == 700.0 => Some((run.font_size, run.rect.height)),
        _ => None,
    }).expect("mounted camera readout");
    let old = measure(&host.build_scene_with_theme(viewport, 1., theme, 0));
    theme.metrics.typography.header.size += 3.;
    theme.metrics.typography.header.line_height += 4.;
    let new = measure(&host.build_scene_with_theme(viewport, 1., theme, 1));
    assert_eq!(new, (old.0 + 3., old.1 + 4.));
}

#[test]
fn mounted_palette_reorders_and_renames_equal_length_swatches() {
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Palettes);
    let vp = [1600., 1000.];
    let mut before = (*apply_host_measurements(&mut session, vp, 1., 0)).clone();
    let group = before.layout.workspace.layout.panel_group(Panel::Palettes).unwrap();
    let color = before.brush.colors.definition();
    let library = &mut Arc::make_mut(&mut before.brush).color_library;
    library.active = library.palettes[0].id;
    library.palettes[0].swatches = vec![
        layer_ui::SavedColor { id: 1001, name: "A".into(), color },
        layer_ui::SavedColor { id: 1002, name: "B".into(), color },
    ];
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(Arc::new(before.clone()), 0);
    host.build_scene(vp, 1., Some(true), 0);
    let before_rev = host.group_revision(group);
    let swatches = &mut Arc::make_mut(&mut before.brush).color_library.palettes[0].swatches;
    swatches.swap(0, 1);
    swatches[0].name = "Renamed".into();
    host.update_snapshot(Arc::new(before), 1);
    host.build_scene(vp, 1., Some(true), 1);
    assert!(host.group_revision(group) > before_rev);
    assert!(host.build_accessibility_tree().nodes.iter().any(|(_, n)| n.label().is_some_and(|label| label.contains("Renamed"))));
}

#[test]
fn palette_press_uses_presented_grid_and_rejects_replaced_palette() {
    use layer_ui::{ColorAction, ColorLibraryAction, ColorPalette, SavedColor};
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Palettes);
    let vp = [1600., 1000.];
    let mut snapshot = (*apply_host_measurements(&mut session, vp, 1., 0)).clone();
    let color = snapshot.brush.colors.definition();
    let library = &mut Arc::make_mut(&mut snapshot.brush).color_library;
    library.active = library.palettes[0].id;
    library.palettes[0].swatches = vec![
        SavedColor { id: 1001, name: "Presented swatch A".into(), color },
        SavedColor { id: 1002, name: "Presented swatch B".into(), color },
    ];
    library.palettes.push(ColorPalette { id: 2000, name: "Replacement".into(), swatches: vec![
        SavedColor { id: 2001, name: "Replacement swatch".into(), color },
    ] });
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(Arc::new(snapshot.clone()), 0);
    let (_, inv_a) = host.build_scene_with_inventory(vp, 1., Some(true), 1);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let swatch_point = |host: &WorkspaceHost| {
        let tree = host.build_accessibility_tree();
        let (id, node) = tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::Button && n.label() == Some("Presented swatch B")).unwrap();
        (*id, rect_center(non_empty_bounds(node)))
    };
    let (_, point_a) = swatch_point(&host);
    let narrow = [1200., 1000.];
    let (_, inv_b) = host.build_scene_with_inventory(narrow, 1., Some(true), 2);
    host.record_submitted_scene(2);
    assert_ne!(inv_a.panels["Palettes"].rect, inv_b.panels["Palettes"].rect);
    let click = |host: &mut WorkspaceHost, phase, point, scene_seq, time| {
        host.dispatch_pointer_for_scene(ctk::PointerEvent::mouse(ctk::MouseButton::Primary, phase, point, vp, time), scene_seq, None)
    };
    let _ = click(&mut host, ctk::PointerPhase::Down, point_a, 1, 3);
    assert!(host.has_pointer_capture(), "Down on visible A must not use built B grid");
    let up = click(&mut host, ctk::PointerPhase::Up, point_a, 1, 4);
    assert!(up.ui_actions().any(|a| matches!(a, UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id: 1002 } } })));
    host.ack_scene_presented(2);
    let (node_b, point_b) = swatch_point(&host);
    let accessible = a11y_action(&mut host, accesskit::Action::Click, node_b, None, 4);
    assert!(accessible.ui_actions().any(|a| matches!(a, UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id: 1002 } } })));
    Arc::make_mut(&mut snapshot.brush).color_library.active = 2000;
    host.update_snapshot(Arc::new(snapshot), 5);
    host.build_scene(narrow, 1., Some(true), 6);
    host.record_submitted_scene(3);
    let stale = click(&mut host, ctk::PointerPhase::Down, point_b, 2, 7);
    assert!(stale.ui_actions().next().is_none() && !host.has_pointer_capture(), "visible retired palette must not be claimed against replacement");
    assert!(click(&mut host, ctk::PointerPhase::Up, point_b, 2, 8).ui_actions().next().is_none());
    assert!(a11y_action(&mut host, accesskit::Action::Click, node_b, None, 9).ui_actions().next().is_none());
}

#[test]
fn palette_name_button_rejects_an_unpresented_duplicate_color_selection() {
    use layer_ui::{ColorAction, ColorLibraryAction};
    let vp = [1600., 1000.];
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Palettes);
    let command = |action| UiAction::Color { action: ColorAction::Library { action } };
    session.dispatch(command(ColorLibraryAction::CreatePalette { name: "Duplicate definitions".into() })).unwrap();
    let palette = session.state().color_library.active;
    let color = session.state().display_colors().definition();
    for name in ["First definition", "Other definition"] {
        session.dispatch(command(ColorLibraryAction::Store { palette, name: name.into(), color })).unwrap();
    }
    let swatches = &session.state().color_library.active_palette().swatches;
    let (first, other) = (swatches[0].id, swatches[1].id);
    session.dispatch(command(ColorLibraryAction::Use { id: first })).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let a = apply_host_measurements(&mut session, vp, 1., 1);
    host.update_snapshot(a.clone(), 0);
    let (_, inventory) = host.build_scene_with_inventory(vp, 1., Some(true), 1);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let name_point = |inventory: &crate::inventory::WorkspaceInventory, label: &str| {
        let [x, y, w, h] = inventory.panels["Palettes"].elements.iter().find(|e| e.kind == ElementKind::TextRun && e.text.as_deref() == Some(label)).unwrap().rect;
        [x + w * 0.5, y + h * 0.5]
    };
    let point = name_point(&inventory, "First definition");
    let name_button = |host: &WorkspaceHost, label: &str, point: [f32; 2]| {
        let tree = host.build_accessibility_tree();
        tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::Button && n.label() == Some(label)
            && non_empty_bounds(n).contains(accesskit::Point::new(f64::from(point[0]), f64::from(point[1])))).unwrap().0
    };
    let old_node = name_button(&host, "First definition", point);
    session.dispatch(command(ColorLibraryAction::Use { id: other })).unwrap();
    let b = snap_from(&mut session, Some(&a), 2);
    host.update_snapshot(b, 2);
    let (_, next_inventory) = host.build_scene_with_inventory(vp, 1., Some(true), 3);
    host.record_submitted_scene(2);
    for phase in [ctk::PointerPhase::Down, ctk::PointerPhase::Up] {
        let update = host.dispatch_pointer_for_scene(ctk::PointerEvent::mouse(ctk::MouseButton::Primary, phase, point, vp, 4), 1, None);
        assert!(update.ui_actions().next().is_none());
    }
    a11y_click(&mut host, old_node, 5);
    assert!(!host.text_input_active(), "unpresented equal-color successor cannot open the prior name button");
    host.ack_scene_presented(2);
    let node = name_button(&host, "Other definition", name_point(&next_inventory, "Other definition"));
    assert_eq!(node, old_node);
    a11y_click(&mut host, node, 6);
    assert!(host.text_input_active());
    host.build_scene(vp, 1., Some(true), 7);
    host.record_submitted_scene(3);
    host.ack_scene_presented(3);
    let field = host.build_accessibility_tree().nodes.into_iter().find(|(_, n)| n.role() == accesskit::Role::TextInput && n.value() == Some("Other definition")).unwrap().0;
    a11y_action(&mut host, accesskit::Action::SetValue, field, Some(accesskit::ActionData::Value("Revised name".into())), 8);
    let enter = KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: Default::default() };
    let committed = host.key_event(&enter, 9);
    assert!(committed.ui_actions().any(|a| matches!(a, UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Rename { id, name } } } if *id == other && name == "Revised name")));
    assert_eq!(host.focused_a11y_node(), Some(node));
}

#[test]
fn tool_set_list_keeps_the_brushes_scroll_area_bounds_while_its_group_is_pressed() {
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Customize {
        action: CustomizationAction::SetPanelVisible { panel: Panel::Tools, visible: true },
    });
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap.clone(), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let grip = host.target_arr(TargetQuery::GroupGrip(Panel::Brushes)).expect("tool set grip");
    let down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        [grip[0] + grip[2] * 0.5, grip[1] + grip[3] * 0.5],
        viewport,
        1_000_000,
    );
    for action in down.into_ui_actions() {
        let _ = session.dispatch(action);
    }
    host.update_snapshot(snap_from(&mut session, Some(&snap), 3), 2_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 2_000_000);

    let list = host.target_arr(TargetQuery::BrushesList).expect("brushes scroll area");
    let tree = host.build_accessibility_tree();
    let (_, node) = tree
        .nodes
        .iter()
        .find(|(id, _)| *id == crate::a11y::BRUSHES_LIST_NODE_ID)
        .expect("tool set list node");
    let b = node.bounds().expect("tool set list bounds");
    assert_eq!([b.x0, b.y0, b.x1 - b.x0, b.y1 - b.y0], list.map(f64::from));
}

#[test]
fn l1e_layout_parity_across_1600x1000_1100x760_and_2x_800x500() {
    let mut resize_session = UiSession::blank_localized(
        DummyRenderer::default(),
        [1100, 760],
        Platform::Gtk,
        Localizer::shared(UiLanguage::English),
    )
    .unwrap();
    let _ = resize_session.finish_workspace_startup();
    let snap_resize = apply_host_measurements(&mut resize_session, [1100.0, 760.0], 1.0, 1);
    let mut host_resize = WorkspaceHost::new();
    host_resize.update_snapshot(snap_resize, 0);
    let (_built, inv_resize) =
        host_resize.build_scene_with_inventory([1100.0, 760.0], 1.0, Some(true), 0);
    assert!((inv_resize.work_area[0] - 334.0).abs() <= 0.5);
    assert!((inv_resize.work_area[1] - 90.0).abs() <= 0.5);
    assert!((inv_resize.work_area[2] - 512.0).abs() <= 0.5);
    assert!((inv_resize.work_area[3] - 664.0).abs() <= 0.5);
    let expected_zoom = resize_session.state().camera.zoom;
    assert!((expected_zoom - 0.32).abs() < 0.01);

    for (viewport, scale) in [
        ([1600.0_f32, 1000.0_f32], 1.0_f32),
        ([1100.0_f32, 760.0_f32], 1.0_f32),
        ([800.0_f32, 500.0_f32], 2.0_f32),
    ] {
        let mut s = test_session();
        let snap = apply_host_measurements(&mut s, viewport, scale, 1);
        let shared = s.layout_resolve_input().resolve(viewport).with_panel_bridges();
        let expected_wa = [shared.work_area.x, shared.work_area.y, shared.work_area.width, shared.work_area.height];
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap, 0);
        let (_built, inv) = host.build_scene_with_inventory(viewport, scale, Some(true), 0);
        for i in 0..4 {
            assert!(
                (inv.work_area[i] - expected_wa[i]).abs() <= 0.5,
                "viewport={viewport:?} scale={scale}: work_area {:?} != {:?}",
                inv.work_area,
                expected_wa
            );
        }
        for group in &shared.groups {
            if group.bounds.width < 1.0 || group.bounds.height < 1.0 {
                continue;
            }
            let key = format!("{:?}", group.active);
            let panel = inv.panels.get(&key).unwrap_or_else(|| {
                panic!("missing panel {key} at viewport={viewport:?} scale={scale}")
            });
            assert!((panel.rect[0] - group.bounds.x).abs() <= 2.0);
            assert!((panel.rect[1] - group.bounds.y).abs() <= 2.0);
            assert!((panel.rect[2] - group.bounds.width).abs() <= 2.0);
            assert!((panel.rect[3] - group.bounds.height).abs() <= 2.0);
        }
    }
}

#[test]
fn panel_drag_2x_returns_layers_in_place_without_offsetting_source_group() {
    let viewport = [800.0_f32, 500.0_f32];
    let mut session = test_session();
    let mut snap = apply_host_measurements(&mut session, viewport, 2.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap.clone(), 0);
    let _ = host.build_scene(viewport, 2.0, Some(true), 0);
    let before = format!(
        "{:?}|{:?}|{:?}",
        session.state().workspace.layout.bands,
        session.state().workspace.layout.floating,
        session.state().workspace.layout.collapsed
    );
    let grip = host.target_arr(TargetQuery::Grip(Panel::Layers)).expect("grip:layers");
    let start = [grip[0] + grip[2] * 0.25, grip[1] + grip[3] * 0.5];
    let wa = session.layout(viewport).work_area;
    let float = [wa.x + wa.width * 0.5, wa.y + wa.height * 0.5];
    let radius = 0.1 * wa.width.min(wa.height);
    let lerp = |a: [f32; 2], b: [f32; 2], t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    let mut seq = 10u64;
    let steps = 120usize;

    let mut step_touch = |phase: ContactPhase, pos: [f32; 2], t: u64| {
        let out = host.touch_event(1, phase, pos, viewport, t);
        for action in out.into_ui_actions() {
            if let UiAction::DragWorkspace { phase: ContactPhase::Move, ref tabs, .. } = action
                && let Some(tab16) = tabs.iter().find(|tab| tab.group == 16)
            {
                assert!(
                    tab16.bounds.x >= 500.0,
                    "stationary source group 16 tab hit was dragged off-dock: {:?}",
                    tab16.bounds
                );
            }
            seq += 1;
            let _ = session.dispatch(action);
            snap = snap_from(&mut session, Some(&snap), seq);
            host.update_snapshot(snap.clone(), t);
        }
        let _ = host.build_scene(viewport, 2.0, Some(true), t);
    };

    step_touch(ContactPhase::Down, start, 1_000_000);
    for i in 1..=steps {
        let p = i as f32 / steps as f32;
        let pos = if p < 0.25 {
            lerp(start, float, p / 0.25)
        } else if p < 0.75 {
            let q = 2.0 * std::f32::consts::PI * (p - 0.25) / 0.5;
            [float[0] + radius * q.sin(), float[1] - radius * (1.0 - q.cos())]
        } else {
            lerp(float, start, (p - 0.75) / 0.25)
        };
        step_touch(ContactPhase::Move, pos, 1_000_000 + i as u64 * 8_000_000);
    }
    step_touch(
        ContactPhase::Up,
        start,
        1_000_000 + (steps as u64 + 1) * 8_000_000,
    );
    let after = format!(
        "{:?}|{:?}|{:?}",
        session.state().workspace.layout.bands,
        session.state().workspace.layout.floating,
        session.state().workspace.layout.collapsed
    );
    assert_eq!(before, after, "2x panel-drag did not return Layers in place");
}

#[test]
fn panel_resize_after_panel_drag_returns_to_starting_width_at_1x_and_2x() {
    for (viewport, scale) in [([1600.0_f32, 1000.0_f32], 1.0_f32), ([800.0, 500.0], 2.0)] {
        let mut session = test_session();
        let mut snap = apply_host_measurements(&mut session, viewport, scale, 1);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(viewport, scale, Some(true), 0);
        let wa_before = session.layout(viewport).work_area;
        let edge = host.target_arr(TargetQuery::RightColumnEdge).expect("edge:right-column");
        let start = [edge[0] + edge[2] * 0.5, edge[1] + edge[3] * 0.5];
        let mut seq = 10u64;
        let mut step_touch = |phase: ContactPhase, pos: [f32; 2], t: u64| {
            let out = host.touch_event(1, phase, pos, viewport, t);
            for action in out.into_ui_actions() {
                seq += 1;
                let _ = session.dispatch(action);
                snap = snap_from(&mut session, Some(&snap), seq);
                host.update_snapshot(snap.clone(), t);
            }
            let _ = host.build_scene(viewport, scale, Some(true), t);
        };
        step_touch(ContactPhase::Down, start, 1_000_000);
        for i in 1..=313 {
            let p = i as f64 / 313.0;
            let x = ((start[0] as f64 - 120.0 * (std::f64::consts::PI * p).sin()) * 256.0).round()
                as f32
                / 256.0;
            step_touch(ContactPhase::Move, [x, start[1]], 1_000_000 + i as u64 * 4_000_000);
        }
        step_touch(ContactPhase::Up, start, 1_000_000 + 314 * 4_000_000);
        let wa_after = session.layout(viewport).work_area;
        assert!(
            (wa_after.width - wa_before.width).abs() < 0.1,
            "scale={scale}: work_area drifted from {wa_before:?} to {wa_after:?}"
        );
    }
}

#[test]
fn slider_drag_span_stays_unclamped_at_1x_and_2x() {
    for (viewport, scale) in [([1600.0_f32, 1000.0_f32], 1.0_f32), ([800.0, 500.0], 2.0)] {
        let mut session = test_session();
        let snap = apply_host_measurements(&mut session, viewport, scale, 1);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap, 0);
        let _ = host.build_scene(viewport, scale, Some(true), 0);
        let (slider, vertical) = host
            .latest_layout().hits
            .iter()
            .find_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
                Some((
                    _,
                    PanelPart::Slider {
                        id: crate::SliderId::ToolbarSize(_) | crate::SliderId::ToolSetting("size"),
                        track_offset,
                        vertical,
                        ..
                    },
                )) => Some((track_offset.translate(rect.x, rect.y), vertical)),
                _ => None,
            })
            .expect("slider:size");
        let cx = slider.x + slider.width * 0.5;
        let cy = slider.y + slider.height * 0.5;
        let span = (if vertical { slider.height } else { slider.width } * 0.42).min(120.0);
        let down = host.touch_event(1, ContactPhase::Down, [cx, cy], viewport, 1_000_000);
        assert!(down.consumed);
        let mut clamped_steps = 0usize;
        let mut prev_val = None;
        for i in 1..=100 {
            let p = i as f32 / 100.0;
            let offset = span * (std::f32::consts::PI * p).sin();
            let point = if vertical { [cx, cy - offset] } else { [cx + offset, cy] };
            let mv = host.touch_event(1, ContactPhase::Move, point, viewport, 1_000_000 + i as u64 * 10_000_000);
            if mv.ui_actions().next().is_none() && prev_val.is_some() {
                clamped_steps += 1;
            }
            if let Some(UiAction::ToolbarEdit { action, .. }) = mv.ui_actions().next_back() {
                prev_val = Some(format!("{action:?}"));
            } else if let Some(a) = mv.ui_actions().next_back() {
                prev_val = Some(format!("{a:?}"));
            }
        }
        let _ = host.touch_event(1, ContactPhase::Up, [cx, cy], viewport, 2_000_000_000);
        assert!(
            prev_val.is_some(),
            "scale={scale}: dragging the size slider produced no actions (slider={slider:?}, span={span})"
        );
        assert!(
            clamped_steps <= 2,
            "scale={scale}: slider clamped for {clamped_steps} steps (slider={slider:?}, span={span})"
        );
    }
}

#[test]
fn touch_menu_popup_does_not_leak_captured_touch() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let menu = host.target_arr(TargetQuery::MainMenu).expect("menu:main");
    let mc = [menu[0] + menu[2] * 0.5, menu[1] + menu[3] * 0.5];
    let first = host.touch_event(1, ContactPhase::Down, mc, viewport, 1_000_000);
    assert!(first.popup_changed);
    assert!(host.active_menu_popup().is_some());
    assert!(host.close_menu_popup());

    let second = host.touch_event(2, ContactPhase::Down, mc, viewport, 2_000_000);
    assert!(second.popup_changed);
    assert!(host.active_menu_popup().is_some());
    assert!(host.close_menu_popup());

    let slider = host.target_arr(TargetQuery::SizeSlider).expect("slider:size");
    let sc = [slider[0] + slider[2] * 0.5, slider[1] + slider[3] * 0.5];
    let drag = host.touch_event(3, ContactPhase::Down, sc, viewport, 3_000_000);
    assert!(drag.consumed);
}

#[test]
fn document_only_opacity_update_uses_partial_damage_rects() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap0 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap0.clone(), 0);
    let built0 = host.build_scene(viewport, 1.0, Some(true), 0);
    assert!(built0.scene.full_redraw);

    let c1 = session
        .dispatch(UiAction::SetLayerOpacity {
            id: None,
            opacity: 0.75,
        })
        .unwrap();
    let snap1 = Arc::new(snap0.publish_session(&mut session, c1, 1));
    assert!(host.update_snapshot(snap1.clone(), 10_000_000));
    let _ = host.build_scene(viewport, 1.0, Some(true), 10_000_000);

    let c2 = session
        .dispatch(UiAction::SetLayerOpacity {
            id: None,
            opacity: 0.5,
        })
        .unwrap();
    let snap2 = Arc::new(snap1.publish_session(&mut session, c2, 2));
    assert!(host.update_snapshot(snap2, 20_000_000));
    let built2 = host.build_scene(viewport, 1.0, Some(true), 20_000_000);
    assert!(!built2.scene.full_redraw);
    assert!(!built2.scene.dirty_rects.is_empty());
    let total_dirty_area: f32 = built2
        .scene
        .dirty_rects
        .iter()
        .map(|r| r.width * r.height)
        .sum();
    assert!(
        total_dirty_area < viewport[0] * viewport[1] * 0.4,
        "expected partial right-column damage, got area={total_dirty_area}"
    );
}

#[test]
fn cancel_mid_drag_on_one_panel_allows_touch_on_another_panel() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap.clone(), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let layer_slider = host
        .target_arr(TargetQuery::LayerOpacitySlider)
        .expect("slider:layer-opacity");
    let p0 = [
        layer_slider[0] + layer_slider[2] * 0.5,
        layer_slider[1] + layer_slider[3] * 0.5,
    ];
    let down = host.touch_event(1, ContactPhase::Down, p0, viewport, 1_000_000);
    assert!(down.consumed);
    assert!(host.has_pointer_capture());
    assert!(host.has_active_drag());

    let mv = host.touch_event(
        1,
        ContactPhase::Move,
        [layer_slider[0] + layer_slider[2] * 0.25, p0[1]],
        viewport,
        8_000_000,
    );
    assert!(mv.consumed);
    assert!(host.has_pointer_capture());

    let cancel = host.touch_event(
        1,
        ContactPhase::Cancel,
        [layer_slider[0] + layer_slider[2] * 0.25, p0[1]],
        viewport,
        12_000_000,
    );
    assert!(cancel.consumed);
    assert!(!host.has_pointer_capture());
    assert!(!host.has_active_drag());
    assert!(cancel.ui_actions().any(|a| matches!(
        a,
        UiAction::Effect {
            action: layer_ui::EffectAction::Gesture {
                phase: ContactPhase::Cancel,
                ..
            }
        }
    )));

    let size_slider = host.target_arr(TargetQuery::SizeSlider).expect("slider:size");
    let along = |t: f32| {
        if size_slider[3] > size_slider[2] {
            [size_slider[0] + size_slider[2] * 0.5, size_slider[1] + size_slider[3] * (1.0 - t)]
        } else {
            [size_slider[0] + size_slider[2] * t, size_slider[1] + size_slider[3] * 0.5]
        }
    };
    let (s0, s1) = (along(0.4), along(0.7));
    let other_down = host.touch_event(2, ContactPhase::Down, s0, viewport, 20_000_000);
    assert!(other_down.consumed);
    assert!(host.has_pointer_capture());
    let other_mv = host.touch_event(2, ContactPhase::Move, s1, viewport, 28_000_000);
    assert!(other_mv.consumed);
    assert!(other_mv.ui_actions().next().is_some());
    let other_up = host.touch_event(2, ContactPhase::Up, s1, viewport, 36_000_000);
    assert!(other_up.consumed);
    assert!(!host.has_pointer_capture());
    for action in other_down
        .into_ui_actions()
        .chain(other_mv.into_ui_actions())
        .chain(other_up.into_ui_actions())
    {
        let _ = session.dispatch(action);
    }
    let ack_seq = host.next_action_seq();
    let snap2 = snap_from(&mut session, Some(&snap), ack_seq);
    host.update_snapshot(snap2, 37_000_000);
    assert!(!host.has_active_drag());

    let color_wheel = host.target_arr(TargetQuery::ColorWheel).expect("color:wheel");
    let geom = layer_ui::ColorWheelGeometry::new(color_wheel[2]).unwrap();
    let pt = geom.hue_marker(90.0);
    let world = [color_wheel[0] + pt[0], color_wheel[1] + pt[1]];
    let c_down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        world,
        viewport,
        40_000_000,
    );
    assert!(c_down.consumed);
    assert!(host.has_pointer_capture());
    let leave = host.pointer_leave(viewport, 44_000_000);
    assert!(leave.consumed);
    assert!(!host.has_pointer_capture());
    assert!(!host.has_active_drag());
    assert!(leave.ui_actions().any(|a| matches!(
        a,
        UiAction::ScopedColorContact {
            phase: ContactPhase::Cancel, action: None, ..
        }
    )));

    let before_popup = host.touch_event(3, ContactPhase::Down, p0, viewport, 50_000_000);
    assert!(before_popup.consumed);
    assert!(host.has_pointer_capture());
    assert!(host.open_menu_popup(
        layer_ui::ApplicationMenu::File,
        ctk_scene::Rect::new(12.0, 8.0, 48.0, 24.0),
        52_000_000,
    ));
    assert!(!host.has_pointer_capture());
    assert!(!host.has_active_drag());
    assert!(host.close_menu_popup());

    let after_popup = host.touch_event(4, ContactPhase::Down, s0, viewport, 60_000_000);
    assert!(after_popup.consumed);
    assert!(host.has_pointer_capture());
    let _ = host.touch_event(4, ContactPhase::Up, s0, viewport, 65_000_000);
    assert!(!host.has_pointer_capture());
}

#[test]
fn accessibility_nodes_declared_on_demand_match_an_always_declared_tree() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap0 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let change = session.dispatch(UiAction::SetLayerOpacity { id: None, opacity: 0.65 }).unwrap();
    let snap1 = Arc::new(snap0.publish_session(&mut session, change, 1));
    let has_layer_rows = |tree: &accesskit::TreeUpdate| {
        tree.nodes.iter().any(|(_, node)| node.author_id().is_some_and(|id| id.starts_with("layer-row-")))
    };

    let mut lazy = WorkspaceHost::new();
    assert!(!lazy.set_accessibility_active(false));
    lazy.update_snapshot(snap0.clone(), 0);
    lazy.build_scene(viewport, 1.0, Some(true), 0);
    lazy.update_snapshot(snap1.clone(), 10_000_000);
    lazy.build_scene(viewport, 1.0, Some(true), 10_000_000);
    assert!(!has_layer_rows(&lazy.build_accessibility_tree()));

    assert!(lazy.set_accessibility_active(true));
    lazy.build_scene(viewport, 1.0, Some(true), 20_000_000);
    let lazy_tree = lazy.build_accessibility_tree();
    assert!(!lazy.set_accessibility_active(true));

    let mut eager = WorkspaceHost::new();
    eager.update_snapshot(snap1, 0);
    eager.build_scene(viewport, 1.0, Some(true), 0);
    let eager_tree = eager.build_accessibility_tree();
    assert!(has_layer_rows(&eager_tree));
    assert_eq!(lazy_tree, eager_tree);
}

#[test]
fn retained_subtrees_rebuild_only_affected_panels_on_document_opacity_change() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap0 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let c0 = session
        .dispatch(UiAction::SetLayerOpacity {
            id: None,
            opacity: 0.80,
        })
        .unwrap();
    let snap0 = Arc::new(snap0.publish_session(&mut session, c0, 0));
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap0.clone(), 0);
    let built0 = host.build_scene(viewport, 1.0, Some(true), 0);
    assert!(built0.scene.full_redraw);

    let layers_group = session
        .state()
        .workspace
        .layout
        .panel_group(Panel::Layers)
        .expect("layers group");
    let header_rev0 = host.header_revision();
    let group_revs0 = host.group_revisions();
    assert!(group_revs0.len() >= 3);

    let c1 = session
        .dispatch(UiAction::SetLayerOpacity {
            id: None,
            opacity: 0.65,
        })
        .unwrap();
    let snap1 = Arc::new(snap0.publish_session(&mut session, c1, 1));
    assert!(host.update_snapshot(snap1, 10_000_000));
    let built1 = host.build_scene(viewport, 1.0, Some(true), 10_000_000);

    assert!(!built1.scene.full_redraw);
    assert_eq!(host.header_revision(), header_rev0);

    let group_revs1 = host.group_revisions();
    let mut rebuilt_groups = Vec::new();
    for (&gid, &rev0) in &group_revs0 {
        let rev1 = group_revs1[&gid];
        if rev1 != rev0 {
            rebuilt_groups.push(gid);
        }
    }
    assert!(rebuilt_groups.contains(&layers_group));
    for &gid in &rebuilt_groups {
        let active = host
            .resolved_layout()
            .unwrap()
            .groups
            .iter()
            .find(|g| g.id == gid)
            .unwrap()
            .active;
        assert!(
            matches!(active, Panel::Layers | Panel::Properties),
            "unexpected panel rebuilt on opacity change: {active:?}"
        );
    }
    assert!(
        rebuilt_groups.len() < group_revs0.len(),
        "untouched panels must stay cached: rebuilt={rebuilt_groups:?} total={}",
        group_revs0.len()
    );

    assert_eq!(built1.scene.dirty_rects.len(), rebuilt_groups.len());
    let layers_bounds = host
        .resolved_layout()
        .unwrap()
        .groups
        .iter()
        .find(|g| g.id == layers_group)
        .unwrap()
        .bounds;
    let dirty = built1.scene.dirty_rects[0];
    assert!(dirty.width <= layers_bounds.width + 12.0);
    assert!(dirty.height <= layers_bounds.height + 12.0);
}

#[test]
fn single_slider_scrub_rebuilds_only_owning_panel_with_live_value() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap0 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap0.clone(), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let header_rev0 = host.header_revision();
    let revs0 = host.group_revisions();

    let layer_slider = host
        .target_arr(TargetQuery::LayerOpacitySlider)
        .expect("slider:layer-opacity");
    let p0 = [
        layer_slider[0] + layer_slider[2] * 0.5,
        layer_slider[1] + layer_slider[3] * 0.5,
    ];
    let (_, owner, _, _) = host.latest_layout().hits.hit_test_owned(p0).expect("slider owner");
    let crate::hit::ComponentKey::Panel(_, owning_panel) = owner else {
        panic!("expected panel owner for opacity slider, got {owner:?}");
    };
    let owning_group = session
        .state()
        .workspace
        .layout
        .panel_group(owning_panel)
        .expect("owning group");

    if let Some(layer_id) = snap0.document.layer_properties.layer {
        let sid = crate::SliderId::LayerOpacity(layer_id);
        if let (Some(layers_tx), Some(props_tx)) = (
            host.latest_layout().slider_transform(Panel::Layers, &sid),
            host.latest_layout().slider_transform(Panel::Properties, &sid),
        ) {
            assert_ne!(layers_tx, props_tx);
        }
    }

    let down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        p0,
        viewport,
        1_000_000,
    );
    assert!(down.consumed && down.needs_rebuild && host.has_pointer_capture());

    let built1 = host.build_scene(viewport, 1.0, Some(true), 2_000_000);
    assert!(!built1.scene.full_redraw);
    assert_eq!(host.header_revision(), header_rev0);
    let revs1 = host.group_revisions();
    for (&gid, &r0) in &revs0 {
        if gid == owning_group {
            assert_eq!(revs1[&gid], r0 + 1);
        } else {
            assert_eq!(revs1[&gid], r0, "sibling group {gid} rebuilt unexpectedly");
        }
    }
    assert_eq!(built1.scene.dirty_rects.len(), 1);
    let _ = host.pointer_event(
        ContactPhase::Up,
        PointerButton::Primary,
        p0,
        viewport,
        3_000_000,
    );
    let _ = host.pointer_hover(None, 4_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 5_000_000);
    let revs1 = host.group_revisions();

    let size_slider = host.target_arr(TargetQuery::SizeSlider).expect("slider:size");
    let s0 = [
        size_slider[0] + size_slider[2] * 0.35,
        size_slider[1] + size_slider[3] * 0.5,
    ];
    let (_, size_owner, _, _) = host.latest_layout().hits.hit_test_owned(s0).expect("size slider owner");
    let crate::hit::ComponentKey::Panel(_, size_panel) = size_owner else {
        panic!("expected panel owner for size slider, got {size_owner:?}");
    };
    let size_group = session
        .state()
        .workspace
        .layout
        .panel_group(size_panel)
        .expect("size group");
    assert_ne!(size_group, owning_group);
    let s_down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        s0,
        viewport,
        10_000_000,
    );
    let s_move = host.pointer_event(
        ContactPhase::Move,
        PointerButton::Primary,
        [s0[0], s0[1] - 12.0],
        viewport,
        11_000_000,
    );
    assert!(s_down.needs_rebuild || s_move.needs_rebuild);
    let built2 = host.build_scene(viewport, 1.0, Some(true), 12_000_000);
    assert!(!built2.scene.full_redraw);
    let revs2 = host.group_revisions();
    for (&gid, &r1) in &revs1 {
        if gid == size_group {
            assert_eq!(revs2[&gid], r1 + 1);
        } else {
            assert_eq!(revs2[&gid], r1, "non-owning group {gid} rebuilt unexpectedly");
        }
    }
    let _ = host.pointer_event(
        ContactPhase::Up,
        PointerButton::Primary,
        s0,
        viewport,
        15_000_000,
    );
}

#[test]
fn panel_group_drag_and_bubble_move_reuse_cached_commands_via_stable_transforms() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap0 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap0, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let layers_group = session
        .state()
        .workspace
        .layout
        .panel_group(Panel::Layers)
        .expect("layers group");
    let layers_tx = host
        .latest_layout().group_grip_transform(layers_group)
        .expect("stable group transform");
    assert_ne!(layers_tx, TransformId::ROOT);

    let grip = host.target_arr(TargetQuery::GroupGrip(Panel::Layers)).unwrap();
    let start = [grip[0] + grip[2] * 0.5, grip[1] + grip[3] * 0.5];
    let _ = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        start,
        viewport,
        1_000_000,
    );
    let _ = host.build_scene(viewport, 1.0, Some(true), 2_000_000);
    let rev_after_down = host.group_revision(layers_group).unwrap();
    let sibling_revs = host.group_revisions();
    let header_rev = host.header_revision();

    for step in 1..=5 {
        let pos = [start[0] - step as f32 * 25.0, start[1] + step as f32 * 10.0];
        let _ = host.pointer_event(
            ContactPhase::Move,
            PointerButton::Primary,
            pos,
            viewport,
            (step + 2) as u64 * 8_000_000,
        );
        let built = host.build_scene(viewport, 1.0, Some(true), (step + 2) as u64 * 8_000_000);
        assert_eq!(host.latest_layout().group_grip_transform(layers_group), Some(layers_tx));
        assert_eq!(
            host.group_revision(layers_group),
            Some(rev_after_down),
            "dragging a panel group must reuse cached commands on move step {step}"
        );
        assert_eq!(host.header_revision(), header_rev);
        for (&gid, &r0) in &sibling_revs {
            assert_eq!(host.group_revision(gid), Some(r0));
        }
        assert!(!built.scene.full_redraw);
        assert!(!built.scene.dirty_rects.is_empty());
        let world_off = built.scene.transforms.world_offset(layers_tx);
        assert!((world_off[0] - (pos[0] - start[0])).abs() < 0.01);
        assert!((world_off[1] - (pos[1] - start[1])).abs() < 0.01);
    }

    let _ = host.pointer_event(
        ContactPhase::Cancel,
        PointerButton::Primary,
        start,
        viewport,
        100_000_000,
    );

    let grab = BubbleGrab::Variant {
        variant: ToolVariant::BrushPreset { id: 1 },
    };
    let _ = session.dispatch(UiAction::Bubble {
        action: BubbleAction::Drag {
            grab,
            phase: ContactPhase::Down,
            position: [120.0, 200.0],
            viewport,
            velocity: None,
        },
    });
    let _ = session.dispatch(UiAction::Bubble {
        action: BubbleAction::Drag {
            grab,
            phase: ContactPhase::Move,
            position: [400.0, 300.0],
            viewport,
            velocity: None,
        },
    });
    let _ = session.dispatch(UiAction::Bubble {
        action: BubbleAction::Drag {
            grab,
            phase: ContactPhase::Up,
            position: [400.0, 300.0],
            viewport,
            velocity: None,
        },
    });
    let b_snap = snap_from(&mut session, None, 20);
    let bubble_id = b_snap.bubbles[0].view.id;
    host.update_snapshot(b_snap, 110_000_000);
    let initial = host.build_scene(viewport, 1.0, Some(true), 110_000_000);
    let b_tx = glass_transform_at(&initial.scene, host.target_rect(TargetQuery::Bubble(bubble_id)).unwrap()).expect("bubble glass transform");
    let b_rect = host.target_arr(TargetQuery::Bubble(bubble_id)).unwrap();
    let bc = [b_rect[0] + b_rect[2] * 0.5, b_rect[1] + b_rect[3] * 0.5];
    let _ = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        bc,
        viewport,
        120_000_000,
    );
    let _ = host.build_scene(viewport, 1.0, Some(true), 121_000_000);
    let _ = host.pointer_event(
        ContactPhase::Move,
        PointerButton::Primary,
        [bc[0] + 60.0, bc[1] + 40.0],
        viewport,
        128_000_000,
    );
    let b_built = host.build_scene(viewport, 1.0, Some(true), 128_000_000);
    assert_eq!(glass_transform_at(&b_built.scene, host.target_rect(TargetQuery::Bubble(bubble_id)).unwrap()), Some(b_tx));
    let moved = host.target_arr(TargetQuery::Bubble(bubble_id)).unwrap();
    assert!((moved[0] + moved[2] * 0.5 - bc[0] - 60.0).abs() < 0.1);
    assert!((moved[1] + moved[3] * 0.5 - bc[1] - 40.0).abs() < 0.1);
    assert!(!b_built.scene.full_redraw && b_built.animating);
    let lifted = host.build_scene(viewport, 1.0, Some(true), 188_000_000);
    let mid = host.target_arr(TargetQuery::Bubble(bubble_id)).unwrap();
    assert!(mid[2] > b_rect[2] && mid[2] < b_rect[2] * layer_ui_kit::components::bubble::BUBBLE_LIFTED_SCALE);
    assert!(lifted.animating && !lifted.motion.is_active());
    assert!((mid[0] + mid[2] * 0.5 - moved[0] - moved[2] * 0.5).abs() < 0.1);
}

#[test]
fn stable_property_nodes_for_panels_scroll_views_and_slider_thumbs_follow_live_scene() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Customize {
        action: CustomizationAction::SetPanelVisible {
            panel: Panel::Brushes,
            visible: true,
        },
    });
    let snap0 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap0.clone(), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let first = host.presented_layout().unwrap();

    let layers_group = session
        .state()
        .workspace
        .layout
        .panel_group(Panel::Layers)
        .expect("layers group");
    let group_tx = first.group_grip_transform(layers_group).expect("mounted group grip");
    assert_ne!(group_tx, TransformId::ROOT);
    let scroll_key = crate::panel_ctx::scroll_keys::LAYERS;
    let scroll_tx = first.scroll_bindings.get(&scroll_key).unwrap().transform_id;
    assert_ne!(scroll_tx, TransformId::ROOT);

    let layer_id = session.state().layers[0].id;
    let slider_id = crate::SliderId::LayerOpacity(layer_id);

    let slider_rect = host.target_arr(TargetQuery::LayerOpacitySlider).unwrap();
    let slider_pt = [
        slider_rect[0] + slider_rect[2] * 0.5,
        slider_rect[1] + slider_rect[3] * 0.5,
    ];
    let (_, slider_owner, slider_raw_hit, _) = host
        .latest_layout().hits
        .hit_test_owned(slider_pt)
        .expect("hit_test_owned slider");
    let slider_tx = match host.latest_layout().parts.panel(*slider_raw_hit) {
        Some((_, PanelPart::Slider { tx, .. })) => tx,
        other => panic!("expected slider part, got {other:?}"),
    };
    let crate::hit::ComponentKey::Panel(_, slider_panel) = slider_owner else {
        panic!("expected panel owner for slider, got {slider_owner:?}");
    };
    assert_eq!(first.slider_transform(slider_panel, &slider_id), Some(slider_tx));
    assert_ne!(slider_tx, TransformId::ROOT);

    let grip = host.target_arr(TargetQuery::GroupGrip(Panel::Layers)).unwrap();
    let (_, grip_hit, _) = host
        .latest_layout().hits
        .hit_test([grip[0] + grip[2] * 0.5, grip[1] + grip[3] * 0.5])
        .expect("group grip hit");
    let (hit_group, hit_tx) = match host.latest_layout().parts.workspace(*grip_hit) {
        Some(crate::workspace::WorkspacePart::GroupGrip { group, transform_id, .. }) => {
            (group, transform_id)
        }
        other => panic!("expected group grip part, got {other:?}"),
    };
    assert_eq!(hit_group, layers_group);
    assert_eq!(hit_tx, group_tx);

    let c1 = session
        .dispatch(UiAction::SetLayerOpacity {
            id: None,
            opacity: 0.4,
        })
        .unwrap();
    let snap1 = Arc::new(snap0.publish_session(&mut session, c1, 1));
    host.update_snapshot(snap1, 10_000_000);
    let built1 = host.build_scene(viewport, 1.0, Some(true), 10_000_000);
    let second = host.latest_layout();
    assert!(!Arc::ptr_eq(&first.scroll_bindings, &second.scroll_bindings));
    assert_eq!(first.scroll_bindings.get(&scroll_key).unwrap().transform_id, scroll_tx);
    assert_eq!(second.scroll_bindings.get(&scroll_key).unwrap().transform_id, scroll_tx);
    assert_eq!(second.group_grip_transform(layers_group), Some(group_tx));
    assert_eq!(second.slider_transform(slider_panel, &slider_id), Some(slider_tx));

    let old_offset = built1.scene.transforms.world_offset(slider_tx);
    let pt = [slider_rect[0] + slider_rect[2] * 0.8, slider_rect[1] + slider_rect[3] * 0.5];
    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pt, viewport, 16_000_000);
    assert!(down.consumed && down.needs_rebuild);
    let moved = host.build_scene(viewport, 1.0, Some(true), 16_000_000);
    assert_eq!(host.latest_layout().slider_transform(slider_panel, &slider_id), Some(slider_tx));
    assert_ne!(moved.scene.transforms.world_offset(slider_tx), old_offset);
    assert!(host.optimistic_slider(&slider_id).unwrap() > 0.4);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, pt, viewport, 24_000_000);

}

#[test]
fn measure_panel_batch_derives_platform_style_from_snapshot_and_covers_all_registered_panels() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let base = snap_from(&mut session, None, 0);

    for (platform, expected_prefix) in [
        (Platform::Windows, "gpu:windows:"),
        (Platform::Mac, "gpu:mac:"),
        (Platform::Web, "gpu:web:"),
        (Platform::Android, "gpu:android:"),
        (Platform::Ios, "gpu:ios:"),
        (Platform::Gtk, "gpu:gtk:"),
    ] {
        let mut snap = (*base).clone();
        let mut settings = (*snap.settings).clone();
        settings.platform = platform;
        snap.settings = Arc::new(settings);
        let batch = measure_panel_batch(&snap, viewport, 2.0, true, 1);
        assert!(
            batch.context.style.starts_with(expected_prefix),
            "expected style starting with {expected_prefix}, got {}",
            batch.context.style
        );
        assert!(!batch.context.style.contains("gpu-wayland"));
    }

    for expected in [
        Panel::Layers,
        Panel::Brushes,
        Panel::Tools,
        Panel::BrushSets,
        Panel::SculptSets,
        Panel::ToolSettings,
        Panel::Sizes,
        Panel::Color,
        Panel::Palettes,
        Panel::Properties,
        Panel::Adjustments,
        Panel::FilterTypes,
        Panel::Navigator,
        Panel::Histogram,
        Panel::Waveform,
        Panel::Stats,
        Panel::Proof,
    ] {
        p6_show_panel(&mut session, expected);
        let snap = snap_from(&mut session, None, 0);
        let batch = measure_panel_batch(&snap, viewport, 1.0, true, 1);
        let report = batch.reports.iter().find(|r| r.request.identity.panel == expected).unwrap();
        assert_eq!(report.body.is_some(), expected != Panel::Color);
        assert_eq!(report.request.identity.height_for_width.is_some(), expected == Panel::Color);
    }
}

#[test]
fn wheel_scroll_under_44_px_updates_hit_testing_without_rebuild() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    for _ in 0..24 {
        let _ = session
            .dispatch(UiAction::Invoke {
                command: layer_ui::CommandId::AddLayer,
            })
            .unwrap();
    }
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let layer_rows: Vec<(u64, ctk_scene::Rect)> = host
        .latest_layout().hits
        .iter()
        .filter_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::LayerRow { id, .. })) => Some((id, *rect)),
            _ => None,
        })
        .collect();
    assert!(layer_rows.len() >= 3);
    let (id0, rect0) = layer_rows[0];
    let (id1, rect1) = layer_rows[1];
    assert_ne!(id0, id1);
    let click_pt = [rect0.x + rect0.width * 0.5, rect0.y + rect0.height * 0.5];

    let delta_y = 30.0_f32;
    assert!(delta_y < 44.0);
    assert!(
        click_pt[1] >= rect1.y - delta_y && click_pt[1] <= rect1.max_y() - delta_y,
        "expected row1 to shift under click_pt after 30px scroll"
    );
    let scroll_out = host.scroll_event(click_pt, [0.0, delta_y], 10_000_000);
    assert!(scroll_out.consumed);
    assert!(!scroll_out.needs_rebuild);
    assert!(scroll_out.ops.iter().any(|op| matches!(op, AppOutputOp::Effect(Effect::ScrollTo(crate::panel_ctx::scroll_keys::LAYERS, y)) if *y == delta_y)));

    let down = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        click_pt,
        viewport,
        20_000_000,
    );
    assert!(down.consumed);
    let up = host.pointer_event(
        ContactPhase::Up,
        PointerButton::Primary,
        click_pt,
        viewport,
        30_000_000,
    );
    assert!(
        up.ui_actions().any(|a| matches!(
            a,
            UiAction::Layer {
                action: LayerAction::SelectRow { id, extend: false, toggle: false }
            } if *id == id1
        )),
        "expected click after 30px wheel scroll to select row {id1}, got {:?}",
        up.ops
    );
}

#[test]
fn layer_row_mounted_swipe_keeps_painted_geometry_and_accessibility_on_the_same_row() {
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let (id, hit, mounted) = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
        match host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::LayerRow { id, geometry, swipe, .. })) if swipe.can_reveal() =>
                Some((id, *rect, geometry.at_hit(*rect))),
            _ => None,
        }
    }).expect("mounted swipeable row");
    let start = [hit.x + hit.width * 0.6, hit.y + hit.height * 0.5];
    assert!(host.touch_event(1, ContactPhase::Down, start, viewport, 1_000_000).consumed);
    let end = [start[0] - 60.0, start[1]];
    let _ = host.touch_event(1, ContactPhase::Move, end, viewport, 2_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 3_000_000);
    let (row_receipt, moved) = host.latest_layout().hits.iter().find_map(|(r, hit)| match host.latest_layout().parts.panel(*hit) {
        Some((_, PanelPart::LayerRow { id: current, geometry, .. })) if current == id => Some((*hit, geometry.at_hit(*r))),
        _ => None,
    }).expect("same mounted row after swipe");
    assert_eq!(moved.thumb, mounted.thumb.translate(-60.0, 0.0));
    assert_eq!(moved.row, mounted.row.translate(-60.0, 0.0));
    let viewport_rect = host.latest_layout().hits.iter_entries().find_map(|(r, _, _, hit)| {
        (hit.mount == row_receipt.mount && matches!(host.latest_layout().parts.panel(*hit), Some((_, PanelPart::ScrollArea { .. }))))
            .then_some(*r)
    }).expect("actual mounted list clip");
    let visible_row = moved.row.intersect(viewport_rect);
    assert!(!visible_row.is_empty() && visible_row.width < moved.row.width, "swipe must partially clip the moved row");
    let tree = host.build_accessibility_tree();
    let by_name = |name: String| tree.nodes.iter().find(|(_, node)| node.author_id() == Some(name.as_str())).unwrap().1.bounds();
    assert_eq!(by_name(format!("layer-row-{id}")), Some(ctk::a11y::ak_rect(visible_row)));
    assert_eq!(by_name(format!("layer-{id}-name")), Some(ctk::a11y::ak_rect(moved.title.intersect(viewport_rect))));
    let near_origin = [start[0] - 0.05, start[1]];
    let _ = host.touch_event(1, ContactPhase::Move, near_origin, viewport, 4_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 5_000_000);
    let resting = host.latest_layout().hits.iter().find_map(|(r, hit)| match host.latest_layout().parts.panel(*hit) {
        Some((_, PanelPart::LayerRow { id: current, geometry, .. })) if current == id => Some(geometry.at_hit(*r)),
        _ => None,
    }).expect("same row when the visual swipe offset is below epsilon");
    assert_eq!(resting, mounted, "hit geometry snaps to rest with the painted row");
    let _ = host.touch_event(1, ContactPhase::Cancel, near_origin, viewport, 6_000_000);
}

#[test]
fn layer_reorder_drag_paints_on_the_first_sample_even_without_a_drop_target() {
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    for _ in 0..2 {
        session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    }
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap.clone(), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let rows: Vec<_> = host.latest_layout().hits.iter().filter_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
        Some((_, PanelPart::LayerRow { id, geometry, .. })) => Some((id, geometry.at_hit(*rect))),
        _ => None,
    }).collect();
    let (id, geometry) = rows.iter().copied().find(|(id, g)| g.grip.is_some()
        && snap.document.layers.iter().any(|l| l.id == *id && l.drag_from_handle))
        .expect("mounted reorder grip");
    let grip = geometry.grip.unwrap();
    let start = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
    let outside = [viewport[0] * 0.5, viewport[1] * 0.5];
    assert!(host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, viewport, 1).consumed);
    let first = host.pointer_event(ContactPhase::Move, PointerButton::Primary, outside, viewport, 2);
    assert!(first.needs_rebuild && host.has_active_drag());
    let built = host.build_scene(viewport, 1.0, Some(true), 2);
    assert!(built.scene.display_list.commands.iter().any(|cmd| match cmd {
        DrawCmd::QuadSdf { rect, transform, border_width, fill, .. } =>
            (*border_width - 1.5).abs() < 0.01 && (fill[3] - 0.7).abs() < 0.01 &&
            world_rect_of_cmd(&built.scene, *rect, *transform) == geometry.row,
        _ => false,
    }), "moving off the source row immediately paints its drag ghost");

    let (target, other) = rows.iter().copied().find(|(other, _)| *other != id).unwrap();
    let end = [other.row.x + other.row.width * 0.5, other.row.y + other.row.height * 0.25];
    let movement = host.pointer_event(ContactPhase::Move, PointerButton::Primary, end, viewport, 3);
    assert!(movement.needs_rebuild);
    let _ = host.build_scene(viewport, 1.0, Some(true), 3);
    let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, end, viewport, 4);
    assert!(up.ui_actions().any(|a| matches!(a, UiAction::Layer { action: LayerAction::Drop { id: source, target: dest, .. } } if *source == id && *dest == target)));
    assert!(!host.has_active_drag());
}

#[test]
fn layer_row_undecided_drag_updates_scroll_and_swipe_geometry() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    for _ in 0..24 {
        let _ = session
            .dispatch(UiAction::Invoke {
                command: layer_ui::CommandId::AddLayer,
            })
            .unwrap();
    }
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let row_rect = host
        .latest_layout().hits
        .iter()
        .find_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::LayerRow { swipe, .. })) if swipe.can_reveal() => Some(*rect),
            _ => None,
        })
        .expect("swipeable layer row");
    let start = [row_rect.x + row_rect.width * 0.5, row_rect.y + row_rect.height * 0.5];

    let down = host.touch_event(1, ContactPhase::Down, start, viewport, 1_000_000);
    assert!(down.consumed);
    assert!(host.has_active_drag());
    assert_eq!(host.scroll_offset(crate::panel_ctx::scroll_keys::LAYERS), 0.0);

    let _ = host.touch_event(1, ContactPhase::Move, [start[0], start[1] - 24.0], viewport, 2_000_000);
    assert!(host.scroll_offset(crate::panel_ctx::scroll_keys::LAYERS) > 0.0);
    let up = host.touch_event(1, ContactPhase::Up, [start[0], start[1] - 24.0], viewport, 3_000_000);
    assert!(up.ops.iter().any(|op| matches!(op, AppOutputOp::Effect(Effect::StartFling(fling))
        if fling.velocity_y > 0.)));
    assert!(!host.has_active_drag());

    let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
    let layers_vp = host
        .latest_layout().hits
        .iter()
        .find_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::ScrollArea { key, .. })) if key == crate::panel_ctx::scroll_keys::LAYERS => {
                Some(*rect)
            }
            _ => None,
        })
        .expect("layers scroll viewport");
    let swipe_row = host
        .latest_layout().hits
        .iter()
        .find_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::LayerRow { swipe, .. }))
                if swipe.can_reveal() && layers_vp.contains([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]) =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .expect("visible swipeable layer row after scroll");
    let swipe_start = [
        swipe_row.x + swipe_row.width * 0.5,
        swipe_row.y + swipe_row.height * 0.5,
    ];
    let _ = host.touch_event(
        2,
        ContactPhase::Down,
        swipe_start,
        viewport,
        1_005_000_000,
    );
    assert!(host.has_active_drag());
    let offset_before = host.scroll_offset(crate::panel_ctx::scroll_keys::LAYERS);
    let moved = host.touch_event(
        2,
        ContactPhase::Move,
        [swipe_start[0] - 24.0, swipe_start[1]],
        viewport,
        1_006_000_000,
    );
    assert!(moved.needs_rebuild);
    assert_eq!(host.scroll_offset(crate::panel_ctx::scroll_keys::LAYERS), offset_before);
    let _ = host.build_scene(viewport, 1.0, Some(true), 1_006_000_000);
    assert!(host.latest_layout().hits.iter().any(|(rect, hit)| matches!(host.latest_layout().parts.panel(*hit), Some((_, PanelPart::LayerRow { .. }))
        ) && (rect.x - (swipe_row.x - 24.0)).abs() < 0.1));
}

#[test]
fn scroll_container_selection_matches_paint_order_and_skips_non_scrollable_overlays() {
    let mut transforms = TransformTree::new();
    let tx1 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let tx2 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let tx3 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let mut scrolls = ScrollTree::new();
    let mut push_scroll = |transform, max_scroll_y: f32| {
        scrolls.push(ScrollNode {
            offset: SyncedScrollOffset::default(),
            content_size: Size::new(200.0, 300.0 + max_scroll_y),
            viewport_size: Size::new(200.0, 300.0),
            transform,
        })
    };
    let s1 = push_scroll(tx1, 120.0);
    let s2 = push_scroll(tx2, 80.0);
    let s3 = push_scroll(tx3, 0.0);

    let keys = [
        crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::Group(1), Panel::Brushes),
        crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::Group(2), Panel::Layers),
        crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::Group(3), Panel::ToolSettings),
    ];
    let mut reg = ctk::MountRegistry::new();
    reg.sync_keys(&keys);
    let parts = crate::targets::ScenePartBuilder::default();

    let reg_scroll = |comp: crate::hit::ComponentKey, panel: Panel, key: ScrollAreaKey, max_scroll_y: f32| {
        let mount = reg.get(&comp).expect("mounted");
        let part = PanelPart::ScrollArea { key, max_scroll_y };
        let mut table = crate::targets::MountedParts::take_panel(&parts, mount);
        let hit = table.hits.register_keyed(mount, part.key(), part);
        parts.publish(mount, crate::targets::MountedParts::Panel(panel, table));
        hit
    };
    let h1 = reg_scroll(keys[0], Panel::Brushes, crate::panel_ctx::scroll_keys::BRUSHES, 120.0);
    let h2 = reg_scroll(keys[1], Panel::Layers, crate::panel_ctx::scroll_keys::LAYERS, 80.0);
    let h3 = reg_scroll(keys[2], Panel::ToolSettings, crate::panel_ctx::scroll_keys::TOOL_SETTINGS, 0.0);
    let parts = crate::targets::ScenePartTables(parts.snapshot());

    let mut hits = crate::hit::SceneHits::new();
    let shared_rect = ctk_scene::Rect::new(100.0, 100.0, 200.0, 300.0);
    hits.push_scroll_viewport(shared_rect, s1, keys[0], h1);
    hits.push_scroll_viewport(shared_rect, s2, keys[1], h2);
    hits.push_scroll_viewport(shared_rect, s3, keys[2], h3);
    let point = [150.0, 200.0];
    let nodes = hits.scroll_bindings(&scrolls, |hit| parts.scroll_key(*hit));
    let (_, key, binding) = nodes.hit_test(point).expect("topmost scrollable");
    assert_eq!(key, crate::panel_ctx::scroll_keys::LAYERS);
    assert_eq!(binding.viewport_rect, shared_rect);

    let targets: Vec<(ScrollAreaKey, ctk_scene::Rect, f32)> = hits
        .iter()
        .filter_map(|(rect, hit)| match parts.panel(*hit) {
            Some((_, PanelPart::ScrollArea { key, max_scroll_y, .. })) => {
                Some((key, *rect, max_scroll_y))
            }
            _ => None,
        })
        .collect();
    let idx = ctk::select_scrollable_index(&targets, point, |t| t.1, |t| t.2).unwrap();
    assert_eq!(targets[idx].0, key);
}

#[test]
fn header_window_controls_render_in_light_and_dark_themes_and_track_corner_radius() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);

    let mut theme_fills = Vec::new();
    for dark in [false, true] {
        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap.clone(), 0);
        let built = host.build_scene(viewport, 1.0, Some(dark), 0);

        assert_eq!(
            built.scene.display_list.corner_radius,
            ctk::FLOATING_WINDOW_CORNER_RADIUS
        );

        let min_rect = host.target_arr(TargetQuery::WindowControl(WindowControlButton::Minimize)).expect("window:minimize");
        let max_rect = host.target_arr(TargetQuery::WindowControl(WindowControlButton::Maximize)).expect("window:maximize");
        let close_rect = host.target_arr(TargetQuery::WindowControl(WindowControlButton::Close)).expect("window:close");
        let drag_rect = host.target_arr(TargetQuery::HeaderDrag).expect("header:drag");

        assert!(min_rect[0] < max_rect[0] && max_rect[0] < close_rect[0]);
        assert!((close_rect[0] + close_rect[2] - (viewport[0] - 6.0)).abs() < 0.5);
        assert!(drag_rect[2] >= viewport[0] - 1.0 && drag_rect[3] > 0.0);

        let icons: Vec<&str> = built
            .scene
            .display_list
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                DrawCmd::Icon { icon, .. } if icon.as_str().starts_with("window-") => {
                    Some(icon.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            icons,
            vec!["window-minimize", "window-maximize", "window-close"]
        );

        let disc_fill = built
            .scene
            .display_list
            .commands
            .iter()
            .find_map(|cmd| match cmd {
                DrawCmd::QuadSdf {
                    rect,
                    shape: ctk_scene::ShapeKind::Circle,
                    fill,
                    ..
                } if rect.x >= min_rect[0] && rect.max_x() <= min_rect[0] + min_rect[2] => {
                    Some(*fill)
                }
                _ => None,
            })
            .expect("minimize disc command");
        theme_fills.push(disc_fill);

        let hover_out = host.pointer_hover(
            Some([
                min_rect[0] + min_rect[2] * 0.5,
                min_rect[1] + min_rect[3] * 0.5,
            ]),
            10_000_000,
        );
        assert!(hover_out.needs_rebuild);
        let built_hover_start = host.build_scene(viewport, 1.0, Some(dark), 10_000_000);
        assert!(built_hover_start.animating);
        let built_hover = host.build_scene(viewport, 1.0, Some(dark), 10_000_000 + control_state_ns() + 1_000_000);
        assert!(!built_hover.animating);
        let hover_fill = built_hover
            .scene
            .display_list
            .commands
            .iter()
            .find_map(|cmd| match cmd {
                DrawCmd::QuadSdf {
                    rect,
                    shape: ctk_scene::ShapeKind::Circle,
                    fill,
                    ..
                } if rect.x >= min_rect[0] && rect.max_x() <= min_rect[0] + min_rect[2] => {
                    Some(*fill)
                }
                _ => None,
            })
            .expect("hovered minimize disc");
        assert_ne!(hover_fill, disc_fill);

        let caps = ctk::WindowCapabilities::default();
        host.set_window_chrome(ctk::WindowChromeState::from_flags(
            true,
            false,
            ctk::TiledEdges::default(),
            caps,
        ));
        let built_max = host.build_scene(viewport, 1.0, Some(dark), 210_000_000);
        assert_eq!(built_max.scene.display_list.corner_radius, 0.0);
        let max_icons: Vec<&str> = built_max
            .scene
            .display_list
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                DrawCmd::Icon { icon, .. } if icon.as_str().starts_with("window-") => {
                    Some(icon.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            max_icons,
            vec!["window-minimize", "window-restore", "window-close"]
        );

        host.set_window_chrome(ctk::WindowChromeState::from_flags(
            false,
            false,
            ctk::TiledEdges {
                left: true,
                ..Default::default()
            },
            caps,
        ));
        let built_tiled = host.build_scene(viewport, 1.0, Some(dark), 30_000_000);
        assert_eq!(built_tiled.scene.display_list.corner_radius, 0.0);

        host.set_window_chrome(ctk::WindowChromeState::from_flags(
            false,
            false,
            ctk::TiledEdges::default(),
            ctk::WindowCapabilities {
                minimize: false,
                maximize: true,
                window_menu: true,
            },
        ));
        let _ = host.build_scene(viewport, 1.0, Some(dark), 35_000_000);
        assert!(host.target_arr(TargetQuery::WindowControl(WindowControlButton::Minimize)).is_none());
        assert!(host.target_arr(TargetQuery::WindowControl(WindowControlButton::Maximize)).is_some());
        assert!(host.target_arr(TargetQuery::WindowControl(WindowControlButton::Close)).is_some());

        host.set_window_chrome(ctk::WindowChromeState::from_flags(
            false,
            true,
            ctk::TiledEdges::default(),
            caps,
        ));
        let built_fs = host.build_scene(viewport, 1.0, Some(dark), 40_000_000);
        assert_eq!(built_fs.scene.display_list.corner_radius, 0.0);
        assert!(host.target_arr(TargetQuery::WindowControl(WindowControlButton::Close)).is_none());
    }

    assert_ne!(theme_fills[0], theme_fills[1]);
}

#[test]
fn header_window_controls_and_empty_strip_emit_expected_window_commands() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap.clone(), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let center = |r: [f32; 4]| [r[0] + r[2] * 0.5, r[1] + r[3] * 0.5];
    let min_c = center(host.target_arr(TargetQuery::WindowControl(WindowControlButton::Minimize)).unwrap());
    let max_c = center(host.target_arr(TargetQuery::WindowControl(WindowControlButton::Maximize)).unwrap());
    let close_c = center(host.target_arr(TargetQuery::WindowControl(WindowControlButton::Close)).unwrap());

    for (pt, expected) in [
        (min_c, ctk::WindowCommand::Minimize),
        (max_c, ctk::WindowCommand::ToggleMaximize),
        (close_c, ctk::WindowCommand::Close),
    ] {
        let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pt, viewport, 1_000_000);
        assert!(down.consumed);
        assert!(!down.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(_))));
        let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, pt, viewport, 2_000_000);
        assert!(up.consumed);
        assert!(matches!(up.ops.as_slice(), [AppOutputOp::WindowCommand(command)] if *command == expected));
    }

    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, close_c, viewport, 3_000_000);
    let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [800.0, 200.0], viewport, 4_000_000);
    let canceled = host.pointer_event(ContactPhase::Up, PointerButton::Primary, [800.0, 200.0], viewport, 5_000_000);
    assert!(!canceled.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(_))));

    let drag_pt = (100..1500)
        .step_by(10)
        .map(|x| [x as f32, 22.0])
        .find(|&pt| {
            host.latest_layout().hits.hit_test(pt).is_some_and(|(_, hit, _)| {
                matches!(host.latest_layout().parts.header(*hit), Some(crate::header::HeaderPart::DragRegion { .. }))
            })
        })
        .expect("empty header drag point");
    let grant = |serial| {
        ctk::PressGrant::from_native_boundary(ctk::PressAuthority::new(1, u64::from(serial)).with_native_serial(0, serial))
    };
    let no_grant_down =
        host.pointer_event(ContactPhase::Down, PointerButton::Primary, drag_pt, viewport, 5_000_000);
    assert!(no_grant_down.consumed);
    let no_grant_move = host.pointer_event(
        ContactPhase::Move,
        PointerButton::Primary,
        [drag_pt[0] + 10.0, drag_pt[1]],
        viewport,
        6_000_000,
    );
    assert!(!no_grant_move.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(_))));
    let _ = host.pointer_event(
        ContactPhase::Up,
        PointerButton::Primary,
        [drag_pt[0] + 10.0, drag_pt[1]],
        viewport,
        7_000_000,
    );

    let d1 = host.dispatch_pointer(
        ctk::PointerEvent::mouse(
            ctk::MouseButton::Primary,
            ctk::PointerPhase::Down,
            drag_pt,
            viewport,
            500_000_000,
        )
        .with_press_grant(Some(grant(11))),
    );
    assert!(d1.consumed);
    assert!(!d1.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(_))));
    let m1 = host.pointer_event(
        ContactPhase::Move,
        PointerButton::Primary,
        [drag_pt[0] + 10.0, drag_pt[1]],
        viewport,
        515_000_000,
    );
    assert!(matches!(m1.ops.as_slice(), [AppOutputOp::WindowCommand(ctk::WindowCommand::StartMove(g))] if g.serial() == Some(11)));
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, [drag_pt[0] + 10.0, drag_pt[1]], viewport, 520_000_000);

    let c1 = host.pointer_event(ContactPhase::Down, PointerButton::Primary, drag_pt, viewport, 1_000_000_000);
    assert!(!c1.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(_))));
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, drag_pt, viewport, 1_010_000_000);
    let c2 = host.pointer_event(ContactPhase::Down, PointerButton::Primary, drag_pt, viewport, 1_100_000_000);
    assert!(matches!(c2.ops_besides_chrome().as_slice(), [AppOutputOp::WindowCommand(command)] if *command == ctk::WindowCommand::ToggleMaximize));
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, drag_pt, viewport, 1_110_000_000);

    let menu_out = host.secondary_click(drag_pt, 1_300_000_000);
    assert!(menu_out.consumed);
    assert!(matches!(menu_out.ops.as_slice(), [AppOutputOp::WindowCommand(command)] if *command == ctk::WindowCommand::ShowWindowMenu { position: drag_pt }));

    let on_button_secondary = host.secondary_click(close_c, 1_310_000_000);
    assert!(!on_button_secondary.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(_))));

    let a11y_close = a11y_click(&mut host, crate::a11y::WINDOW_CLOSE_NODE_ID, 1_320_000_000);
    assert!(matches!(a11y_close.ops.as_slice(), [AppOutputOp::WindowCommand(command)] if *command == ctk::WindowCommand::Close));

    let td = host.dispatch_pointer(
        ctk::PointerEvent::touch(10, ctk::PointerPhase::Down, drag_pt, viewport, 1_800_000_000)
            .with_press_grant(Some(grant(12))),
    );
    assert!(td.consumed);
    let tm = host.touch_event(
        10,
        ContactPhase::Move,
        [drag_pt[0] + 12.0, drag_pt[1]],
        viewport,
        1_810_000_000,
    );
    assert!(matches!(tm.ops.as_slice(), [AppOutputOp::WindowCommand(ctk::WindowCommand::StartMove(g))] if g.serial() == Some(12)));
    let next_down = host.touch_event(11, ContactPhase::Down, close_c, viewport, 420_000_000);
    assert!(next_down.consumed);
    let next_up = host.touch_event(11, ContactPhase::Up, close_c, viewport, 430_000_000);
    assert!(matches!(next_up.ops.as_slice(), [AppOutputOp::WindowCommand(command)] if *command == ctk::WindowCommand::Close));
}

#[test]
fn close_confirmation_and_workspace_recovery_prompts_cover_ui_keys_and_accesskit() {
    let mut session = test_session();
    let _ = session
        .dispatch(UiAction::Invoke {
            command: CommandId::AddLayer,
        })
        .unwrap();
    let viewport = [360.0, 480.0];
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let initial = snap_from(&mut session, None, 1);
    host.update_snapshot(initial.clone(), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    let tab = |host: &mut WorkspaceHost, shift, time| host.key_event(&KeyPress {
        keysym: ctk::text_edit::KEYSYM_TAB,
        utf8: String::new(),
        modifiers: KeyModifiers { shift, ..Default::default() },
    }, time);
    let first_control = host.focus_entries()[0].node;
    let _ = a11y_action(&mut host, accesskit::Action::Focus, first_control, None, 1);
    assert!(tab(&mut host, false, 2).consumed);
    let opener = host.focused_a11y_node().expect("mounted keyboard opener");

    session.request_document_close().unwrap();
    let (req_id, _) =
        layer_ui::pending_close_confirm(&session.state().requests).expect("confirm close request");
    let snap = snap_from(&mut session, Some(&initial), 2);
    host.update_snapshot(snap.clone(), 1_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000);

    let cancel_rect = host
        .target_arr(TargetQuery::CloseConfirm(CloseDecision::Cancel))
        .expect("close-confirm:cancel");
    let discard_rect = host
        .target_arr(TargetQuery::CloseConfirm(CloseDecision::Discard))
        .expect("close-confirm:discard");
    let save_rect = host
        .target_arr(TargetQuery::CloseConfirm(CloseDecision::Save))
        .expect("close-confirm:save");
    let center = |r: [f32; 4]| [r[0] + r[2] * 0.5, r[1] + r[3] * 0.5];

    let cancel_out = host.pointer_click(center(cancel_rect),
        viewport,
        2_000_000,
    );
    assert!(matches!(cancel_out.ops.as_slice(), [AppOutputOp::Action(SessionCommand::CloseConfirm(id, d))] if *id == req_id && *d == layer_ui::CloseDecision::Cancel));

    let discard_out = host.pointer_click(center(discard_rect),
        viewport,
        3_000_000,
    );
    assert!(matches!(discard_out.ops.as_slice(), [AppOutputOp::Action(SessionCommand::CloseConfirm(id, d))] if *id == req_id && *d == layer_ui::CloseDecision::Discard));

    let save_out = host.pointer_click(center(save_rect),
        viewport,
        3_500_000,
    );
    assert!(matches!(save_out.ops.as_slice(), [AppOutputOp::Action(SessionCommand::CloseConfirm(id, d))] if *id == req_id && *d == layer_ui::CloseDecision::Save));

    let esc_out = host.key_event(
        &KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE,
            utf8: String::new(),
            modifiers: KeyModifiers::default(),
        },
        4_000_000,
    );
    let [AppOutputOp::Action(SessionCommand::CloseConfirm(cancel_id, cancel))] = esc_out.ops.as_slice() else {
        panic!("Escape should emit one close-confirmation response");
    };
    assert_eq!((*cancel_id, *cancel), (req_id, CloseDecision::Cancel));

    let enter = |host: &mut WorkspaceHost, time| host.key_event(&KeyPress {
        keysym: ctk::text_edit::KEYSYM_RETURN, utf8: "\r".into(), modifiers: KeyModifiers::default(),
    }, time);
    let enter_out = enter(&mut host, 4_500_000);
    assert!(matches!(enter_out.ops.as_slice(), [AppOutputOp::Action(SessionCommand::CloseConfirm(id, d))] if *id == req_id && *d == layer_ui::CloseDecision::Save));

    let tree = host.build_accessibility_tree();
    assert_eq!(tree.focus, crate::a11y::CLOSE_CONFIRM_SAVE_NODE_ID);
    let nodes: std::collections::HashMap<_, _> = tree.nodes.into_iter().collect();
    assert!(nodes[&crate::a11y::DRAWING_CANVAS_NODE_ID].is_disabled());
    assert_eq!(
        nodes[&crate::a11y::CLOSE_CONFIRM_DIALOG_NODE_ID].role(),
        accesskit::Role::AlertDialog
    );
    for (node_id, label, expected) in [
        (
            crate::a11y::CLOSE_CONFIRM_CANCEL_NODE_ID,
            "Cancel",
            layer_ui::CloseDecision::Cancel,
        ),
        (
            crate::a11y::CLOSE_CONFIRM_DISCARD_NODE_ID,
            "Discard Changes",
            layer_ui::CloseDecision::Discard,
        ),
        (
            crate::a11y::CLOSE_CONFIRM_SAVE_NODE_ID,
            "Save",
            layer_ui::CloseDecision::Save,
        ),
    ] {
        assert_eq!(nodes[&node_id].label(), Some(label));
        assert_invocable_button(&nodes[&node_id], label);
        let a11y_out = a11y_click(&mut host, node_id, 5_000_000);
        assert!(matches!(a11y_out.ops.as_slice(), [AppOutputOp::Action(SessionCommand::CloseConfirm(id, d))] if *id == req_id && *d == expected));
    }

    for (time, backwards, expected) in [
        (5_100_000, false, crate::a11y::CLOSE_CONFIRM_CANCEL_NODE_ID),
        (5_150_000, true, crate::a11y::CLOSE_CONFIRM_SAVE_NODE_ID),
        (5_200_000, true, crate::a11y::CLOSE_CONFIRM_DISCARD_NODE_ID),
    ] {
        let out = tab(&mut host, backwards, time);
        assert!(out.consumed && out.ops.is_empty());
        host.build_scene(viewport, 1.0, Some(true), time);
        assert_eq!(host.build_accessibility_tree().focus, expected, "tab must stay inside the close prompt");
    }
    assert!(matches!(enter(&mut host, 5_300_000).ops.as_slice(),
        [AppOutputOp::Action(SessionCommand::CloseConfirm(id, CloseDecision::Discard))] if *id == req_id));
    session.respond_document_close(*cancel_id, *cancel).unwrap();
    host.update_snapshot(snap_from(&mut session, Some(&snap), 3), 5_500_000);
    host.build_scene(viewport, 1.0, Some(true), 5_500_000);
    assert_eq!(host.focused_a11y_node(), Some(opener));

    assert!(host.set_workspace_close_recovery(true));
    let _ = host.build_scene(viewport, 1.0, Some(true), 6_000_000);
    let keep_rect = host
        .target_arr(TargetQuery::WorkspaceClose { discard: false })
        .expect("workspace-close:keep-open");
    let discard_ws_rect = host
        .target_arr(TargetQuery::WorkspaceClose { discard: true })
        .expect("workspace-close:discard");
    let keep_out = host.pointer_click(center(keep_rect),
        viewport,
        6_100_000,
    );
    assert!(matches!(keep_out.ops.as_slice(), [AppOutputOp::Action(SessionCommand::WorkspaceCloseRecovery(false))]));
    let discard_ws_out = host.pointer_click(center(discard_ws_rect),
        viewport,
        6_200_000,
    );
    assert!(matches!(discard_ws_out.ops.as_slice(), [AppOutputOp::Action(SessionCommand::WorkspaceCloseRecovery(true))]));

    let recovery_tree = host.build_accessibility_tree();
    assert_eq!(
        recovery_tree.focus,
        crate::a11y::WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID
    );
    let recovery_nodes: std::collections::HashMap<_, _> =
        recovery_tree.nodes.into_iter().collect();
    assert_eq!(
        recovery_nodes[&crate::a11y::WORKSPACE_CLOSE_DIALOG_NODE_ID].role(),
        accesskit::Role::AlertDialog
    );
    for (node_id, expected) in [
        (crate::a11y::WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID, false),
        (crate::a11y::WORKSPACE_CLOSE_DISCARD_NODE_ID, true),
    ] {
        assert_eq!(recovery_nodes[&node_id].role(), accesskit::Role::Button);
        let a11y_out = a11y_click(&mut host, node_id, 6_300_000);
        assert!(matches!(a11y_out.ops.as_slice(), [AppOutputOp::Action(SessionCommand::WorkspaceCloseRecovery(d))] if *d == expected));
    }
    for (time, backwards, expected) in [
        (6_400_000, true, crate::a11y::WORKSPACE_CLOSE_DISCARD_NODE_ID),
        (6_420_000, false, crate::a11y::WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID),
        (6_440_000, false, crate::a11y::WORKSPACE_CLOSE_DISCARD_NODE_ID),
    ] {
        let out = tab(&mut host, backwards, time);
        assert!(out.consumed && out.ops.is_empty());
        assert_eq!(host.build_accessibility_tree().focus, expected);
    }
    assert!(matches!(enter(&mut host, 6_500_000).ops.as_slice(),
        [AppOutputOp::Action(SessionCommand::WorkspaceCloseRecovery(true))]));
    assert!(host.set_workspace_close_recovery(false));
    host.build_scene(viewport, 1.0, Some(true), 6_600_000);
    assert_eq!(host.focused_a11y_node(), Some(opener));
}

fn a11y_action(
    host: &mut WorkspaceHost,
    action: accesskit::Action,
    target_node: accesskit::NodeId,
    data: Option<accesskit::ActionData>,
    t: u64,
) -> crate::UiEventOutcome {
    host.apply_accessibility_action(
        accesskit::ActionRequest {
            action,
            target_tree: accesskit::TreeId::ROOT,
            target_node,
            data,
        },
        t,
    )
}

fn a11y_click(host: &mut WorkspaceHost, target_node: accesskit::NodeId, t: u64) -> crate::UiEventOutcome {
    a11y_action(host, accesskit::Action::Click, target_node, None, t)
}

fn assert_invocable_role(node: &accesskit::Node, role: accesskit::Role, name: &str) {
    assert_eq!(node.role(), role, "{name} role");
    assert!(node.supports_action(accesskit::Action::Click), "{name} must support Action::Click");
    assert!(node.is_selected().is_none(), "{name} must not set is_selected (disables UIA InvokePattern)");
    assert!(node.toggled().is_none(), "{name} must not set toggled (disables UIA InvokePattern)");
}

fn assert_invocable_button(node: &accesskit::Node, name: &str) {
    assert_invocable_role(node, accesskit::Role::Button, name);
}

fn non_empty_bounds(node: &accesskit::Node) -> accesskit::Rect {
    let b = node.bounds().expect("node bounds");
    assert!(b.width() > 0.0 && b.height() > 0.0, "expected non-empty bounds, got {b:?}");
    b
}

fn rect_center(rect: accesskit::Rect) -> [f32; 2] {
    [((rect.x0 + rect.x1) * 0.5) as f32, ((rect.y0 + rect.y1) * 0.5) as f32]
}

struct A11yTree(accesskit::TreeUpdate);

impl A11yTree {
    fn focus(&self) -> accesskit::NodeId {
        self.0.focus
    }

    fn node(&self, id: accesskit::NodeId) -> &accesskit::Node {
        &self.0.nodes.iter().find(|(nid, _)| *nid == id).expect("node id").1
    }

    fn by_id(&self, author_id: &str) -> Option<(accesskit::NodeId, &accesskit::Node)> {
        self.0.nodes.iter().find(|(_, n)| n.author_id() == Some(author_id)).map(|(id, n)| (*id, n))
    }

    fn req(&self, author_id: &str) -> (accesskit::NodeId, &accesskit::Node) {
        self.by_id(author_id).unwrap_or_else(|| panic!("missing {author_id}"))
    }

    fn invocable(&self, author_id: &str) -> (accesskit::NodeId, &accesskit::Node) {
        let (id, node) = self.req(author_id);
        assert_invocable_button(node, author_id);
        non_empty_bounds(node);
        (id, node)
    }

    fn invocable_tab(&self, author_id: &str) -> (accesskit::NodeId, &accesskit::Node) {
        let (id, node) = self.req(author_id);
        assert_invocable_role(node, accesskit::Role::Tab, author_id);
        non_empty_bounds(node);
        (id, node)
    }

    fn assert_text(&self, author_id: &str, expected: &str) -> (accesskit::NodeId, &accesskit::Node) {
        let (id, node) = self.req(author_id);
        assert_eq!(node.value(), Some(expected), "{author_id} value");
        assert_eq!(node.label(), Some(expected), "{author_id} label");
        (id, node)
    }

    fn by_prefix_and_label(&self, prefix: &str, label: &str) -> (accesskit::NodeId, &accesskit::Node) {
        self.0
            .nodes
            .iter()
            .find(|(_, n)| n.author_id().is_some_and(|a| a.starts_with(prefix)) && n.label().is_some_and(|text| text == label || text.starts_with(&format!("{label} "))))
            .map(|(id, n)| (*id, n))
            .unwrap_or_else(|| panic!("missing {prefix}* labeled '{label}'"))
    }

    fn parent_of(&self, child: accesskit::NodeId) -> Option<accesskit::NodeId> {
        self.0.nodes.iter().find(|(_, n)| n.children().contains(&child)).map(|(id, _)| *id)
    }

    fn has_ancestor_prefix(&self, mut id: accesskit::NodeId, prefix: &str) -> bool {
        while let Some(p) = self.parent_of(id) {
            if self.node(p).author_id().is_some_and(|a| a.starts_with(prefix)) {
                return true;
            }
            id = p;
        }
        false
    }

    fn has_descendant(&self, root: accesskit::NodeId, author_id: &str) -> bool {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let Some((_, node)) = self.0.nodes.iter().find(|(nid, _)| *nid == id) else {
                continue;
            };
            if node.author_id() == Some(author_id) {
                return true;
            }
            stack.extend_from_slice(node.children());
        }
        false
    }

    fn has_author_prefix(&self, prefix: &str) -> bool {
        self.0.nodes.iter().any(|(_, n)| n.author_id().is_some_and(|a| a.starts_with(prefix)))
    }
}

struct A11yHarness {
    session: UiSession<DummyRenderer>,
    host: WorkspaceHost,
    snap: Arc<UiSnapshot>,
    viewport: [f32; 2],
    seq: u64,
    time_ns: u64,
}

impl A11yHarness {
    fn windows() -> Self { Self::on(Platform::Windows) }

    fn on(platform: Platform) -> Self {
        let viewport = [1600.0_f32, 1000.0_f32];
        let mut session = test_session_for(platform);
        let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(platform);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 0);
        Self { session, host, snap, viewport, seq: 2, time_ns: 0 }
    }

    fn tick(&mut self) -> u64 {
        self.time_ns += 1_000_000;
        self.time_ns
    }

    fn with_snapshot(&mut self, snap: Arc<UiSnapshot>) -> crate::BuiltScene {
        let t = self.tick();
        self.snap = snap;
        self.host.update_snapshot(self.snap.clone(), t);
        self.host.build_scene(self.viewport, 1.0, Some(true), t)
    }

    fn sync(&mut self, actions: impl IntoIterator<Item = UiAction>) {
        for a in actions {
            self.session.dispatch(a).unwrap();
            self.seq += 1;
        }
        let next = snap_from(&mut self.session, Some(&self.snap), self.seq);
        let scene = self.with_snapshot(next);
        if let Some(measure) = scene.actions.into_iter().find(|a| matches!(a, UiAction::MeasureCanvasBar { .. })) {
            self.session.dispatch(measure).unwrap();
            self.seq += 1;
            let measured = snap_from(&mut self.session, Some(&self.snap), self.seq);
            self.with_snapshot(measured);
        }
    }

    fn tree(&self) -> A11yTree {
        A11yTree(self.host.build_accessibility_tree())
    }

    fn a11y(
        &mut self,
        action: accesskit::Action,
        node: accesskit::NodeId,
        data: Option<accesskit::ActionData>,
    ) -> crate::UiEventOutcome {
        let t = self.tick();
        a11y_action(&mut self.host, action, node, data, t)
    }

    fn click(&mut self, node: accesskit::NodeId) -> crate::UiEventOutcome {
        self.a11y(accesskit::Action::Click, node, None)
    }

    fn click_sync(&mut self, node: accesskit::NodeId) {
        let out = self.click(node);
        self.sync(out.into_ui_actions());
    }

    fn focus(&mut self, node: accesskit::NodeId) -> crate::UiEventOutcome {
        self.a11y(accesskit::Action::Focus, node, None)
    }

    fn set_val(&mut self, node: accesskit::NodeId, data: accesskit::ActionData) -> crate::UiEventOutcome {
        self.a11y(accesskit::Action::SetValue, node, Some(data))
    }

    fn set_val_sync(&mut self, node: accesskit::NodeId, data: accesskit::ActionData) {
        let out = self.set_val(node, data);
        self.sync(out.into_ui_actions());
    }

    fn pointer(&mut self, phase: ContactPhase, pos: [f32; 2]) -> crate::UiEventOutcome {
        let t = self.tick();
        self.host.pointer_event(phase, PointerButton::Primary, pos, self.viewport, t)
    }

    fn touch(&mut self, id: u64, phase: ContactPhase, pos: [f32; 2]) -> crate::UiEventOutcome {
        let t = self.tick();
        self.host.touch_event(id, phase, pos, self.viewport, t)
    }

    fn key(&mut self, keysym: u32, utf8: &str, modifiers: KeyModifiers) -> crate::UiEventOutcome {
        let t = self.tick();
        self.host.key_event(&KeyPress { keysym, utf8: utf8.to_owned(), modifiers }, t)
    }
}

#[test]
fn panel_buttons_activate_on_release_inside_the_mounted_control() {
    let mut h = A11yHarness::windows();
    let tree = h.tree();
    let (zoom, node) = tree.invocable("navigator-ZoomIn");
    let zoom_at = rect_center(non_empty_bounds(node));
    let outside = [h.viewport[0] / 2.0, h.viewport[1] / 2.0];
    let expected = UiAction::Invoke { command: CommandId::ZoomIn };
    assert!(h.pointer(ContactPhase::Down, zoom_at).ui_actions().next().is_none());
    assert!(h.pointer(ContactPhase::Up, outside).ui_actions().next().is_none());
    assert!(h.pointer(ContactPhase::Down, zoom_at).ui_actions().next().is_none());
    assert!(h.pointer(ContactPhase::Up, zoom_at).ui_actions().eq([&expected]));
    assert!(h.click(zoom).ui_actions().eq([&expected]));
    h.focus(zoom);
    assert!(h.key(ctk::text_edit::KEYSYM_SPACE, " ", KeyModifiers::default()).ui_actions().eq([&expected]));

    let sizes = h.tree().req("panel-tab-sizes").0;
    h.click_sync(sizes);
    let tree = h.tree();
    let (preset, node) = tree.invocable("size-preset-2");
    let preset_at = rect_center(non_empty_bounds(node));
    let set_size = UiAction::SetBrushSize { value: 2.0 };
    assert!(h.touch(23, ContactPhase::Down, preset_at).ui_actions().next().is_none());
    assert!(h.touch(23, ContactPhase::Up, outside).ui_actions().next().is_none());
    assert!(h.touch(24, ContactPhase::Down, preset_at).ui_actions().next().is_none());
    assert!(h.touch(24, ContactPhase::Up, preset_at).ui_actions().eq([&set_size]));
    assert!(h.click(preset).ui_actions().eq([&set_size]));

    h.sync(vec![UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Proof, visible: true } }]);
    let group = h.session.state().workspace.layout.panel_group(Panel::Proof).unwrap();
    h.sync(vec![UiAction::SelectPanelTab { group, panel: Panel::Proof }]);
    let tree = h.tree();
    let key = crate::panels::proof::mode_button_key(layer_ui::ProofMode::Print);
    let (mode, button) = tree.invocable(&format!("proof-mode-{key}"));
    let mode_at = rect_center(non_empty_bounds(button));
    assert!(h.pointer(ContactPhase::Down, mode_at).ops.iter().all(|op| !matches!(op, AppOutputOp::Action(SessionCommand::Proof(_)))));
    assert!(h.pointer(ContactPhase::Up, outside).ops.iter().all(|op| !matches!(op, AppOutputOp::Action(SessionCommand::Proof(_)))));
    assert!(h.pointer(ContactPhase::Down, mode_at).ops.iter().all(|op| !matches!(op, AppOutputOp::Action(SessionCommand::Proof(_)))));
    let check_mode = |out: crate::UiEventOutcome| assert!(matches!(out.ops.as_slice(), [AppOutputOp::Action(SessionCommand::Proof(layer_ui::proof_panel::ProofAction::Mode { mode: layer_ui::ProofMode::Print }))]));
    check_mode(h.pointer(ContactPhase::Up, mode_at));
    check_mode(h.click(mode));
    h.focus(mode);
    check_mode(h.key(ctk::text_edit::KEYSYM_SPACE, " ", KeyModifiers::default()));
    h.host.set_accessibility_active(false);
    let t = h.tick();
    h.host.build_scene(h.viewport, 1.0, Some(true), t);
    assert!(h.host.focus_entries().iter().any(|entry| entry.node == mode));
    assert_eq!(h.host.focused_a11y_node(), Some(mode));
    assert!(h.click(mode).ops.iter().all(|op| !matches!(op, AppOutputOp::Action(SessionCommand::Proof(_)))));
    check_mode(h.key(ctk::text_edit::KEYSYM_SPACE, " ", KeyModifiers::default()));
    h.host.set_accessibility_active(true);
    let t = h.tick();
    h.host.build_scene(h.viewport, 1.0, Some(true), t);

    h.sync(vec![UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::FilterTypes, visible: true } }]);
    let group = h.session.state().workspace.layout.panel_group(Panel::FilterTypes).unwrap();
    h.sync(vec![UiAction::SelectPanelTab { group, panel: Panel::FilterTypes }]);
    let tree = h.tree();
    let (_, cancel) = tree.invocable("filter-types-cancel");
    let cancel_at = rect_center(non_empty_bounds(cancel));
    assert!(h.pointer(ContactPhase::Down, cancel_at).ui_actions().next().is_none());
    assert!(h.pointer(ContactPhase::Up, outside).ui_actions().next().is_none());
    assert!(h.pointer(ContactPhase::Down, cancel_at).ui_actions().next().is_none());
    assert!(h.pointer(ContactPhase::Up, cancel_at).ui_actions().eq([&UiAction::Effect { action: layer_ui::EffectAction::CancelFilter }]));
}

#[test]
fn p6_filter_categories_publish_their_painted_row_and_dispatch_the_named_choice() {
    let mut h = A11yHarness::windows();
    p6_show_panel(&mut h.session, Panel::FilterTypes);
    h.sync(vec![]);
    let categories = &h.snap.document.filter_categories;
    let all = categories.iter().find(|c| c.id.is_none()).unwrap().label.clone();
    let choice = categories.iter().find(|c| c.id.is_some()).unwrap().clone();
    let category = choice.id.as_deref().unwrap();
    let tree = h.tree();
    let (_, first) = tree.invocable("filter-type-all");
    assert_eq!(first.label(), Some(all.as_ref()));
    assert_eq!(first.state_description(), Some(h.snap.settings.localization.text(layer_ui::MessageId::NATIVE_SEARCH_SELECTED).as_ref()));
    let (id, row) = tree.invocable(&format!("filter-type-{category}"));
    assert_eq!(row.label(), Some(choice.label.as_ref()));
    let at = rect_center(non_empty_bounds(row));
    let expected = UiAction::FilterPicker { action: layer_ui::FilterPickerAction::Category { category: choice.id.clone() } };
    assert!(h.pointer(ContactPhase::Down, at).ui_actions().next().is_none());
    assert!(h.pointer(ContactPhase::Up, at).ui_actions().eq([&expected]));
    assert!(h.click(id).ui_actions().eq([&expected]));
    h.click_sync(id);
    assert_eq!(h.session.state().filter_picker.category, choice.id);
    let tree = h.tree();
    assert_eq!(tree.invocable("filter-type-all").1.state_description(), None);
    assert!(tree.invocable(&format!("filter-type-{category}")).1.state_description().is_some());
}

#[test]
fn p6_stats_exposes_the_renderer_metric_labels_and_values_at_the_painted_locations() {
    let mut h = A11yHarness::windows();
    p6_show_panel(&mut h.session, Panel::Stats);
    h.sync(vec![]);
    let mut next = (*h.snap).clone();
    let stats = h.session.renderer_stats();
    let (index, row) = stats.rows.iter().enumerate().find(|(_, row)| row.label.contains("FPS")).unwrap();
    let (label, value) = (row.label.clone(), row.value.clone());
    next.stats = Arc::new(Some(stats));
    h.with_snapshot(Arc::new(next));
    let tree = h.tree();
    let (_, label_node) = tree.assert_text(&format!("stats-metric-{index}-name"), &label);
    let (_, value_node) = tree.assert_text(&format!("stats-metric-{index}-value"), &value);
    let (name, reading) = (non_empty_bounds(label_node), non_empty_bounds(value_node));
    assert!(name.x1 <= reading.x0 && name.y0 == reading.y0 && name.y1 == reading.y1);
}

#[test]
fn mounted_stats_stroke_recording_uses_one_accessible_button_for_pointer_and_key_activation() {
    use layer_ui::snapshot::RecordingPhase;
    let mut h = A11yHarness::windows();
    p6_show_panel(&mut h.session, Panel::Stats);
    h.sync(vec![]);
    let tree = h.tree();
    let (id, button) = tree.invocable("stroke-recording");
    let at = rect_center(non_empty_bounds(button));
    let clicked = |result: crate::UiEventOutcome| matches!(result.ops.as_slice(), [AppOutputOp::Action(SessionCommand::StrokeRecording)]);
    assert_eq!(button.label(), Some("Start stroke recording"));
    h.pointer(ContactPhase::Down, at);
    assert!(clicked(h.pointer(ContactPhase::Up, at)));
    assert!(clicked(h.click(id)));
    h.focus(id);
    assert!(clicked(h.key(ctk::text_edit::KEYSYM_SPACE, " ", KeyModifiers::default())));
    for (phase, saving, text) in [(RecordingPhase::Recording, false, "Stop stroke recording"),
        (RecordingPhase::Ready, true, "Save stroke recording"), (RecordingPhase::Ready, false, "Save stroke recording")] {
        let mut next = (*h.snap).clone();
        next.recording_button = layer_ui::snapshot::RecordingButton { phase, saving };
        let frame = h.with_snapshot(Arc::new(next));
        let tree = h.tree();
        let (updated, button) = tree.req("stroke-recording");
        assert_eq!(id, updated);
        assert_eq!(button.label(), Some(text));
        assert_eq!(button.is_disabled(), saving);
        assert!(frame.scene.text_runs_in_view().any(|(run, _)| run.text.as_ref() == text));
        assert_eq!(clicked(h.click(id)), !saving);
    }
}

#[test]
fn mounted_layer_controls_sliders_and_stats_rows_show_their_declared_tooltips() {
    use layer_ui::MessageId;
    let mut h = A11yHarness::windows();
    p6_show_panel(&mut h.session, Panel::Stats);
    h.sync(vec![]);
    let mut stats = h.session.renderer_stats();
    let rich = layer_ui::Tip::figures("Frame time").line("Typical", "8.33 ms").line("Slowest 1%", "12.50 ms");
    stats.rows[0].tip = rich.clone();
    let label = stats.rows[0].label.clone();
    let mut next = (*h.snap).clone();
    next.stats = Arc::new(Some(stats));
    h.with_snapshot(Arc::new(next));
    let loc = h.snap.settings.localization.clone();
    let center = |rect: ctk_scene::Rect| [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
    let layout = h.host.latest_layout();
    let (eye, hide) = layout.hits.iter().find_map(|(rect, hit)| match layout.parts.panel(*hit) {
        Some((Panel::Layers, PanelPart::Action { action: action @ UiAction::Layer { action: LayerAction::Visibility { value: false, .. } }, .. })) => Some((*rect, action)),
        _ => None,
    }).expect("a visible layer's eye button");
    let opacity = h.host.target_rect(TargetQuery::LayerOpacitySlider).expect("layer opacity slider");
    let stats_row = rect_center(non_empty_bounds(h.tree().assert_text("stats-metric-0-name", &label).1));
    let hover = |h: &mut A11yHarness, at: [f32; 2]| {
        let t = h.tick();
        h.host.pointer_hover(Some(at), t);
        if let Some(due) = h.host.next_timer_ns() { h.host.tick_timers(due); }
        match h.host.active_tooltip_popup().map(|popup| popup.kind.clone()) {
            Some(ctk::PopupKind::Tooltip(tip)) => tip,
            other => panic!("no tooltip at {at:?}: {other:?}"),
        }
    };
    let expected = h.snap.settings.settings.action_tooltip_localized(&loc.text(MessageId::NATIVE_LAYERS_HIDE), &hide, Platform::Windows, &loc);
    assert_eq!(*hover(&mut h, center(eye)).text, *expected);
    assert_eq!(*hover(&mut h, center(opacity)).text, *loc.text(MessageId::RESOURCES_OPACITY));
    assert_eq!(hover(&mut h, stats_row), layer_ui_kit::components::tooltip::content(&rich));
    let size_slider = rect_center(non_empty_bounds(h.tree().req("tool-setting-size-slider").1));
    assert_eq!(*hover(&mut h, size_slider).text, *loc.text(MessageId::TOOL_SETTING_ABOUT_SIZE));
}

#[test]
fn dimmed_tool_set_brushes_and_group_chips_show_their_reason_tooltips() {
    use layer_ui::MessageId;
    let mut h = A11yHarness::windows();
    h.session.dispatch(UiAction::Invoke { command: CommandId::NewVectorLayer }).unwrap();
    h.session.dispatch(UiAction::Invoke { command: CommandId::Brush }).unwrap();
    h.session.dispatch(UiAction::ToggleOtherBrushes).unwrap();
    h.sync(vec![]);
    let loc = h.snap.settings.localization.clone();
    let expected = loc.text(MessageId::OBJECTS_VECTOR_UNAVAILABLE);
    let center = |rect: ctk_scene::Rect| [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
    let layout = h.host.latest_layout();
    let dimmed_brush = layout.hits.iter().find_map(|(rect, hit)| match layout.parts.panel(*hit) {
        Some((Panel::Brushes, PanelPart::ToolChoice { action: UiAction::SelectBrush { .. }, .. })) => Some(*rect),
        _ => None,
    }).expect("dimmed brush row in Tool Set");
    let dimmed_group = layout.hits.iter().find_map(|(rect, hit)| match layout.parts.panel(*hit) {
        Some((Panel::Brushes, PanelPart::ToolChoice { action: UiAction::SelectToolGroup { .. } | UiAction::SelectBrushSet { .. }, .. }
            | PanelPart::Action { action: UiAction::SelectToolGroup { .. } | UiAction::SelectBrushSet { .. }, .. })) => Some(*rect),
        _ => None,
    }).expect("dimmed brush group chip in Tool Set");
    let hover = |h: &mut A11yHarness, at: [f32; 2]| {
        let t = h.tick();
        h.host.pointer_hover(Some(at), t);
        if let Some(due) = h.host.next_timer_ns() { h.host.tick_timers(due); }
        match h.host.active_tooltip_popup().map(|popup| popup.kind.clone()) {
            Some(ctk::PopupKind::Tooltip(tip)) => tip,
            other => panic!("no tooltip at {at:?}: {other:?}"),
        }
    };
    assert_eq!(*hover(&mut h, center(dimmed_brush)).text, *expected);
    assert_eq!(*hover(&mut h, center(dimmed_group)).text, *expected);
}

#[test]
fn mounted_stats_recording_label_follows_workspace_language_in_ink_and_accessibility() {
    use layer_ui::snapshot::RecordingPhase;
    let mut h = A11yHarness::windows();
    p6_show_panel(&mut h.session, Panel::Stats);
    h.session.set_localization(layer_ui::Localizer::shared(layer_ui::UiLanguage::French));
    h.sync(vec![]);
    for (phase, expected) in [(RecordingPhase::Idle, "Commencer l’enregistrement des traits"),
        (RecordingPhase::Recording, "Arrêter l’enregistrement des traits"), (RecordingPhase::Ready, "Enregistrer les traits")] {
        let mut next = (*h.snap).clone();
        next.recording_button = layer_ui::snapshot::RecordingButton { phase, saving: false };
        let frame = h.with_snapshot(Arc::new(next));
        assert_eq!(h.tree().invocable("stroke-recording").1.label(), Some(expected));
        assert!(frame.scene.text_runs_in_view().any(|(run, _)| run.text.as_ref() == expected));
    }
}

#[test]
fn mounted_stats_receive_a_late_renderer_sample_without_layout_changes_and_settle() {
    let mut h = A11yHarness::windows();
    let mut hidden = (*h.snap).clone();
    assert!(!h.session.renderer_stats_visible());
    assert!(!hidden.refresh_renderer_stats(&h.session));
    p6_show_panel(&mut h.session, Panel::Stats);
    h.sync(vec![]);
    h.tree().assert_text("stats-metric-0-value", "—");
    let sample = &mut h.session.renderer_mut().telemetry;
    sample.cpu.push(1.25);
    sample.gpu_timestamps = true;
    sample.gpu.push(0.75);
    let mut next = (*h.snap).clone();
    assert!(next.refresh_renderer_stats(&h.session));
    let projection = next.stats.clone();
    let active_group = h.session.state().workspace.layout.panel_group(Panel::Stats).unwrap();
    let prior_layout = std::ptr::from_ref(h.host.resolved_layout().unwrap());
    let prior_document = h.host.snapshot().unwrap().document.clone();
    Arc::make_mut(&mut next.document).document_file.modified = true;
    let sample = next.renderer_stats_update();
    assert!(h.host.update_renderer_stats(&sample));
    assert!(Arc::ptr_eq(&h.host.snapshot().unwrap().document, &prior_document));
    assert!(!h.host.update_renderer_stats(&sample));
    MOUNTED_BUILDS.set(Some(Vec::new()));
    h.host.repaint_panel(Panel::Stats);
    let scene = h.host.build_scene(h.viewport, 1., Some(true), 220_000_000);
    assert_eq!(MOUNTED_BUILDS.take().unwrap(), [crate::hit::ComponentKey::Group(active_group)]);
    assert!(!scene.scene.full_redraw);
    assert_eq!(prior_layout, std::ptr::from_ref(h.host.resolved_layout().unwrap()), "retained resolved geometry");
    for (metric, reading) in [(0, "1.25 / 1.25 / 1.25"), (1, "0.75 / 0.75 / 0.75")] {
        h.tree().assert_text(&format!("stats-metric-{metric}-value"), reading);
        assert!(scene.scene.text_runs_in_view().any(|(run, _)| run.text.as_ref() == reading));
    }
    let mut settled = (*h.host.snapshot().unwrap().as_ref()).clone();
    assert!(!settled.refresh_renderer_stats(&h.session));
    assert!(Arc::ptr_eq(&settled.stats, &projection));
    h.session.renderer_mut().telemetry.cpu.push(2.5);
    assert!(next.refresh_renderer_stats(&h.session));
    h.host.update_snapshot(Arc::new(next), 420_000_000);
    assert!(!h.host.update_renderer_stats(&sample), "a queued sample cannot replace a newer ordinary snapshot");
    assert!(!h.session.zen_keeps(active_group));
    h.session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::ZenMode }).unwrap();
    assert!(!h.session.renderer_stats_visible(), "concealed diagnostic group does not request telemetry");
    h.session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::ZenMode }).unwrap();
    assert!(h.session.renderer_stats_visible());
}

#[test]
fn mounted_stats_use_body_type_full_readings_and_an_unframed_timing_plot() {
    let mut h = A11yHarness::windows();
    p6_show_panel(&mut h.session, Panel::Stats);
    h.sync(vec![]);
    let mut stats = h.session.renderer_stats();
    stats.rows[0].value = "10.32 / 25.32 / 125.32".into();
    stats.samples = vec![1., 2.];
    let mut snapshot = (*h.snap).clone();
    snapshot.stats = Arc::new(Some(stats));
    h.with_snapshot(Arc::new(snapshot));
    let (frame, inventory) = h.host.build_scene_with_inventory(h.viewport, 1., Some(true), h.time_ns);
    let elements = &inventory.panels["Stats"].elements;
    let plot = elements.iter().find(|e| e.kind == crate::inventory::ElementKind::CustomDrawing).unwrap().rect;
    let run = |name| frame.scene.text_runs_in_view().find(|(r, _)| r.text.as_ref() == name).unwrap();
    let (cpu, cpu_rect) = run("CPU · ms");
    let (value, reading) = run("10.32 / 25.32 / 125.32");
    let (_, gpu_rect) = run("GPU · ms");
    let (_, fps_rect) = run("FPS");
    let (_, memory_rect) = run("Memory");
    assert!((cpu.font_size - 44. / 3.).abs() < 0.01);
    assert_eq!((cpu.font_weight, cpu_rect.height, gpu_rect.y - cpu_rect.y), (400., 18., 24.));
    assert!(value.tabular_nums && value.color == cpu.color);
    assert!((reading.max_x() - (plot[0] + plot[2])).abs() < 0.1);
    let natural = ctk::style::text_measure::with_shared_measurer(|m| m.measure(
        ctk_scene::TextMeasureRequest::new(&value.text,
            ctk_scene::TextStyle::new(value.font_size).with_tabular_nums(true))).width);
    assert!(reading.width >= natural, "reading {reading:?} needs {natural}px");
    assert_eq!((plot[1] - cpu_rect.y, plot[3], fps_rect.y - plot[1], memory_rect.y - fps_rect.y), (48., 46., 52., 31.));
    assert!(!frame.scene.display_list.commands.iter().any(|cmd| matches!(cmd, ctk_scene::DrawCmd::QuadSdf { .. })
        && cmd.world_bounds(&frame.scene.transforms).to_array() == plot));
}

#[test]
fn dock_accessibility_retires_hidden_tabs_without_fabricating_single_tile_headers() {
    let mut h = A11yHarness::windows();
    let tree = h.tree();
    let mut hidden_strip = false;
    let mut zen_hidden = Vec::new();
    for g in &h.host.resolved_layout().unwrap().groups {
        let ids = g.panels.iter().map(|&panel| crate::a11y::panel_tab_node_id(g.id, panel));
        if !g.tabs_visible {
            hidden_strip = true;
            assert!(!tree.0.nodes.iter().any(|(id, _)| *id == accesskit::NodeId(crate::a11y::PANEL_TABLIST_OFFSET + u64::from(g.id))));
            for id in ids { assert!(!tree.0.nodes.iter().any(|(nid, _)| *nid == id)); }
            assert!(tree.0.nodes.iter().any(|(id, _)| *id == accesskit::NodeId(crate::a11y::PANEL_GROUP_BASE + u64::from(g.id))));
        } else if !g.zen_kept {
            zen_hidden.extend(ids);
        }
    }
    assert!(hidden_strip && !zen_hidden.is_empty(), "exercise actual single-tile and Zen-hidden strips");
    assert!(zen_hidden.iter().all(|id| tree.0.nodes.iter().any(|(nid, _)| nid == id)));
    h.sync(vec![UiAction::Invoke { command: CommandId::ZenMode }]);
    let fading = h.tree();
    assert!(zen_hidden.iter().all(|id| fading.0.nodes.iter().any(|(nid, _)| nid == id)));
    h.time_ns += ZEN_FADE_DURATION_NS;
    let _ = h.host.build_scene(h.viewport, 1.0, Some(true), h.time_ns);
    let zen = h.tree();
    assert!(zen_hidden.iter().all(|id| !zen.0.nodes.iter().any(|(nid, _)| nid == id)));
    for id in zen_hidden { assert!(h.click(id).ui_actions().next().is_none()); }
}

#[test]
fn windows_uia_tree_hierarchy_canvas_camera_and_automation_ids() {
    let mut h = A11yHarness::windows();
    let (_, inventory) = h.host.build_scene_with_inventory(h.viewport, 1.0, Some(true), 0);
    let tree = h.tree();
    assert_eq!(tree.focus(), crate::a11y::DRAWING_CANVAS_NODE_ID);

    let root = tree.node(crate::a11y::ROOT_NODE_ID);
    assert_eq!(root.role(), accesskit::Role::Window);
    assert!(
        root.label().is_some_and(|t| t.contains("Untitled") && t.ends_with(" — Capy Canvas")),
        "unexpected root title: {:?}",
        root.label()
    );

    let (canvas_id, canvas) = tree.req("drawing-canvas");
    assert_eq!(canvas_id, crate::a11y::DRAWING_CANVAS_NODE_ID);
    assert_eq!(canvas.role(), accesskit::Role::Pane);
    assert!(!canvas.is_disabled());
    assert!(canvas.supports_action(accesskit::Action::Focus));
    let canvas_bounds = accesskit::Rect::new(0.0, 0.0, f64::from(h.viewport[0]), f64::from(h.viewport[1]));
    assert_eq!(canvas.bounds(), Some(canvas_bounds));

    let (view_info_id, view_info) = tree.invocable("canvas-view-info");
    let target = h.host.target_rect(TargetQuery::CanvasViewInfo).expect("actual canvas info hit");
    assert_eq!(view_info.bounds(), Some(ctk::a11y::ak_rect(target)));
    let expected_camera = format!(
        "{}% · {}°",
        (h.snap.camera.zoom * 100.0).round() as i32,
        h.snap.camera.rotation.to_degrees().round() as i32
    );
    let (camera_id, camera) = tree.assert_text("canvas-camera", &expected_camera);
    assert_eq!(camera.role(), accesskit::Role::Label);
    assert_eq!(camera.bounds(), view_info.bounds());
    assert_eq!(tree.parent_of(camera_id), Some(view_info_id));

    let canvas_parent = tree.parent_of(canvas_id).expect("canvas parent");
    let mut workspace_id = view_info_id;
    while let Some(p) = tree.parent_of(workspace_id) {
        if p == canvas_parent {
            break;
        }
        workspace_id = p;
    }
    assert_ne!(workspace_id, canvas_id);
    assert_eq!(tree.parent_of(workspace_id), Some(canvas_parent));
    let workspace = tree.node(workspace_id);
    assert_eq!(workspace.role(), accesskit::Role::Group);
    assert!(workspace.author_id().is_none());
    assert_eq!(workspace.label(), tree.node(canvas_parent).label());
    assert_eq!(workspace.bounds(), Some(canvas_bounds));
    assert!(tree.has_descendant(workspace_id, "canvas-camera"));

    for menu_id in [
        "application-menu-file", "application-menu-edit", "application-menu-image",
        "application-menu-layer", "application-menu-select", "application-menu-filter",
        "application-menu-view", "application-menu-window",
    ] {
        tree.invocable(menu_id);
    }

    let (tabs_id, tabs_node) = tree.req("drawing-tabs");
    non_empty_bounds(tabs_node);
    let first_tab = &h.snap.document.tabs[0];
    let (tab_node_id, tab_node) = tree.invocable_tab(&format!("drawing-tab-{}", first_tab.id));
    assert_eq!(tree.parent_of(tab_node_id), Some(tabs_id));
    assert_eq!(tab_node.label(), Some(first_tab.title.as_str()));

    for tab_id in [
        "panel-tab-brushes", "panel-tab-layers", "panel-tab-navigator", "panel-tab-tool_settings",
    ] {
        let (tid, _) = tree.invocable_tab(tab_id);
        assert!(tree.has_ancestor_prefix(tid, "workspace-group-"), "{tab_id}");
    }
    assert!(tree.has_author_prefix("group-grip-"));
    assert!(tree.has_author_prefix("divider-"));
    non_empty_bounds(tree.req("navigator-overview").1);

    let (list_id, list) = tree.req("layer-list");
    assert_eq!(list.role(), accesskit::Role::List);
    non_empty_bounds(list);
    let first_layer = &h.snap.document.layers[0];
    let (row_id, row) = tree.req(&format!("layer-row-{}", first_layer.id));
    assert_eq!(tree.parent_of(row_id), Some(list_id));
    assert_eq!(row.label(), Some(format!("{} layer row", first_layer.label).as_str()));
    assert!(row.supports_action(accesskit::Action::ScrollIntoView));
    non_empty_bounds(row);
    let (name_id, name) = tree.invocable(&format!("layer-{}-name", first_layer.id));
    assert_eq!(name.label(), Some(first_layer.label.as_str()));
    let (content, thumb) = tree.invocable(&format!("layer-{}-content", first_layer.id));
    assert_eq!(tree.parent_of(content), Some(row_id));
    assert_eq!(thumb.label(), Some("Edit layer content"));
    assert_eq!(tree.parent_of(name_id), Some(row_id));
    let (sel_id, sel_btn) = tree.invocable(&format!("layer-{}-selection", first_layer.id));
    assert_eq!(tree.parent_of(sel_id), Some(row_id));
    assert_eq!(sel_btn.state_description(), Some("Selected"));

    let (_, op_slider) = tree.req("layer-opacity-slider");
    assert_eq!(op_slider.role(), accesskit::Role::Slider);
    assert_eq!(op_slider.min_numeric_value(), Some(0.0));
    assert_eq!(op_slider.max_numeric_value(), Some(1.0));
    non_empty_bounds(op_slider);
    let (field, id) = h.host.latest_layout().hits.iter().find_map(|(rect, hit)| h.host.latest_layout().parts.with_panel(*hit, |panel, part| match part {
        PanelPart::NumericReadout { id: id @ crate::SliderId::LayerOpacity(_), .. } if panel == Panel::Layers => Some((*rect, id.clone())),
        _ => None,
    }).flatten()).expect("mounted layer value input");
    let input = tree.node(crate::a11y::slider_input_node_id(Panel::Layers, &id));
    assert_eq!(input.author_id(), Some("layer-opacity"));
    assert_eq!(input.bounds(), Some(ctk::a11y::ak_rect(field)));
    assert!(inventory.panels["Layers"].elements.iter().any(|el| el.kind == ElementKind::TextRun
        && el.text.as_deref() == input.value() && el.rect == field.to_array()));

    let (_, size_input) = tree.req("tool-setting-size");
    assert_eq!(size_input.role(), accesskit::Role::TextInput);
    assert!(size_input.value().is_some_and(|v| v.contains("px")));
    assert!(size_input.supports_action(accesskit::Action::SetValue));
    non_empty_bounds(size_input);

    let (_, size_slider) = tree.req("tool-setting-size-slider");
    assert_eq!(size_slider.role(), accesskit::Role::Slider);
    assert!(size_slider.min_numeric_value().is_some() && size_slider.max_numeric_value().is_some());
    non_empty_bounds(size_slider);

    assert_eq!(tree.invocable("tool-subtool-0").1.state_description(), Some("Selected"));

    let toolbar_labels: Vec<&str> = tree
        .0
        .nodes
        .iter()
        .filter_map(|(_, n)| {
            n.author_id().filter(|a| a.starts_with("tile-toolbar-")).and_then(|_| {
                assert_invocable_button(n, "tile-toolbar");
                non_empty_bounds(n);
                n.label()
            })
        })
        .collect();
    for tool in [
        "Pen", "Pencil", "Paint Brush", "Blend", "Liquify",
        "Clone Stamp", "Lasso selection", "Auto select", "Fill", "Transform",
    ] {
        assert!(toolbar_labels.iter().any(|label| label.split(" · ").any(|part| part == tool || part.starts_with(&format!("{tool} ")))), "missing toolbar tile '{tool}' in {toolbar_labels:?}");
    }

    assert!(tree.by_id("canvas-status").is_none());
    assert!(tree.by_id("canvas-notice-text").is_none());
    let file_menu_id = tree.req("application-menu-file").0;

    h.sync(vec![
        UiAction::SetZoom { zoom: 2.0 },
        UiAction::SetRotation { rotation: std::f32::consts::FRAC_PI_4 },
    ]);
    h.tree().assert_text("canvas-camera", "200% · 45°");

    let mut snap_err = (*h.snap).clone();
    let host_snap = Arc::make_mut(&mut snap_err.host);
    host_snap.host_error = Some("Disk full".to_owned());
    host_snap.notice = Some(layer_ui::Notice {
        id: 1,
        text: "Saved copy".to_owned(),
        name: "Saved copy".to_owned(),
        actions: Vec::new(),
    });
    h.with_snapshot(Arc::new(snap_err));
    let err_tree = h.tree();
    err_tree.assert_text("canvas-status", "Disk full");
    err_tree.assert_text("canvas-notice-text", "Saved copy");

    let open_out = h.click(file_menu_id);
    assert!(open_out.popup_changed);
    assert_eq!(h.tree().req("open_document").1.role(), accesskit::Role::MenuItem);
    h.host.close_menu_popup();

    let layers_group = collapse_layers_column_with_drawers(&mut h.session);
    h.sync(Vec::new());
    let col_icon_id = h.tree().invocable("column-icon-layers").0;
    h.click_sync(col_icon_id);
    h.time_ns += 410_000_000;
    let _ = h.host.build_scene(h.viewport, 1.0, Some(true), h.time_ns);
    let drawer_tree = h.tree();
    let col_drawer_id = drawer_tree.req(&format!("column-drawer-{layers_group}")).0;
    assert!(drawer_tree.has_descendant(col_drawer_id, "layer-list"));
}

#[test]
fn tool_set_accessibility_bounds_follow_row_identity_not_equal_actions() {
    let mut h = A11yHarness::windows();
    let mut snap = (*h.snap).clone();
    let tool_set = &mut Arc::make_mut(&mut snap.brush).tool_set;
    let first = tool_set.subtools.first().expect("painted tool row").clone();
    let mut second = first.clone();
    second.label = "Same action, second row".into();
    tool_set.subtools = vec![first, second];
    h.with_snapshot(Arc::new(snap));
    let tree = h.tree();
    let a = tree.req("tool-subtool-0").1.bounds().expect("first painted bounds");
    let b = tree.req("tool-subtool-1").1.bounds().expect("second painted bounds");
    assert!(b.y0 > a.y0, "second row must have its own actual bounds: {a:?}, {b:?}");
}

#[test]
fn canvas_view_info_accessibility_retires_when_zen_hides_the_hit() {
    for dark in [false, true] {
        let viewport = [1280.0, 860.0];
        let mut session = test_session();
        let before = snap_from(&mut session, None, 1);
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::clone(&before), 0);
        let _ = host.build_scene(viewport, 1.0, Some(dark), 0);
        let tree = host.build_accessibility_tree();
        let node = crate::a11y::CANVAS_VIEW_INFO_NODE_ID;
        let bounds = host.target_rect(TargetQuery::CanvasViewInfo).expect("actual camera badge hit");
        let item = &tree.nodes.iter().find(|(id, _)| *id == node).expect("camera badge node").1;
        assert_eq!(item.bounds(), Some(ctk::a11y::ak_rect(bounds)));
        let req = accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None };
        let clicked = host.apply_accessibility_action(req.clone(), 1_000_000);
        assert!(clicked.consumed && clicked.ui_actions().next().is_none());

        session.dispatch(UiAction::Invoke { command: CommandId::ZenMode }).unwrap();
        let after = snap_from(&mut session, Some(&before), 2);
        host.update_snapshot(after, 2_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(dark), 2_000_000 + ZEN_FADE_DURATION_NS);
        assert!(host.target_rect(TargetQuery::CanvasViewInfo).is_none());
        let retired = host.build_accessibility_tree();
        assert!(retired.nodes.iter().all(|(id, _)| *id != node && *id != crate::a11y::CANVAS_CAMERA_NODE_ID));
        assert!(host.apply_accessibility_action(req, 3_000_000).ui_actions().next().is_none());
    }
}

#[test]
fn numeric_readout_scroll_preserves_pending_input_until_it_can_commit() {
    let mut h = A11yHarness::windows();
    let tree = h.tree();
    let (input, node) = tree.req("tool-setting-size");
    let bounds = node.bounds().unwrap();
    let pos = [((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32];
    h.focus(input);
    h.key(ctk::text_edit::KEYSYM_RETURN, "", KeyModifiers::default());
    assert!(h.host.ime_state().enabled);
    let t = h.tick();
    h.host.ime_event(&ImeEvent { preedit: Some("4".into()), ..Default::default() }, t);
    for delta in [[1., 0.], [0., -1.]] {
        let t = h.tick();
        assert!(h.host.scroll_event(pos, delta, t).ui_actions().next().is_none());
        assert!(h.host.ime_state().composing);
        assert_eq!(h.host.focused_a11y_node(), Some(input));
    }
    let t = h.tick();
    h.host.ime_event(&ImeEvent { commit: Some("invalid".into()), ..Default::default() }, t);
    let t = h.tick();
    let invalid = h.host.scroll_event(pos, [0., -1.], t);
    assert!(invalid.consumed && invalid.ui_actions().next().is_none());
    assert!(h.host.ime_state().enabled);
    h.key(b'a'.into(), "", KeyModifiers { ctrl: true, ..Default::default() });
    let t = h.tick();
    h.host.ime_event(&ImeEvent { commit: Some("41".into()), ..Default::default() }, t);
    let t = h.tick();
    let wheel = h.host.scroll_event(pos, [0., -1.], t);
    h.sync(wheel.into_ui_actions());
    assert_eq!(h.session.state().brush.diameter, 42.0);
    assert!(!h.host.ime_state().enabled);
}

#[test]
fn windows_uia_focus_sliders_and_invoke_roundtrips() {
    let mut h = A11yHarness::windows();
    let tree0 = h.tree();
    let size_input_id = tree0.req("tool-setting-size").0;
    let size_slider_id = tree0.req("tool-setting-size-slider").0;
    let opacity_slider_id = tree0.req("layer-opacity-slider").0;

    let focus_input = h.focus(size_input_id);
    assert!(focus_input.consumed && focus_input.a11y_changed);
    assert_eq!(h.tree().focus(), size_input_id);

    let set_text = h.set_val(size_input_id, accesskit::ActionData::Value("42".into()));
    assert!(set_text.consumed);
    h.sync(set_text.into_ui_actions());
    assert!((h.session.state().brush.diameter - 42.0).abs() < 0.01);
    assert_eq!(h.tree().req("tool-setting-size").1.value(), Some("42 px"));

    h.set_val_sync(size_slider_id, accesskit::ActionData::NumericValue(18.0));
    assert!((h.session.state().brush.diameter - 18.0).abs() < 0.01);

    let step = h.tree().req("tool-setting-size-slider").1.numeric_value_step().unwrap();
    for (action, expected) in [(accesskit::Action::Increment, 18.0 + step), (accesskit::Action::Decrement, 18.0)] {
        let update = h.a11y(action, size_slider_id, None);
        h.sync(update.into_ui_actions());
        assert_eq!(f64::from(h.session.state().brush.diameter), expected);
    }
    assert!(h.set_val(size_slider_id, accesskit::ActionData::NumericValue(f64::NAN)).ui_actions().next().is_none());
    assert!(h.set_val(size_input_id, accesskit::ActionData::Value("27broken".into())).ui_actions().next().is_none());

    h.set_val_sync(opacity_slider_id, accesskit::ActionData::NumericValue(0.35));
    assert!((h.session.state().layers[0].opacity - 0.35).abs() < 0.02);

    let count_before = h.snap.document.layers.len();
    let new_id = h.tree().req("layer-new").0;
    h.click_sync(new_id);
    assert_eq!(h.snap.document.layers.len(), count_before + 1);

    let tree_after_add = h.tree();
    assert!(tree_after_add.node(crate::a11y::ROOT_NODE_ID).label().is_some_and(|t| t.starts_with("• ")));
    let del_id = tree_after_add.invocable("layer-delete").0;
    h.click_sync(del_id);
    assert_eq!(h.snap.document.layers.len(), count_before);

    let blend_id = h.tree().by_prefix_and_label("tile-toolbar-", "Blend").0;
    h.click_sync(blend_id);
    let tree_blend = h.tree();
    let subtool_id = tree_blend.by_prefix_and_label("tool-subtool-", "Soft Blender").0;
    h.click_sync(subtool_id);
    assert!(h.snap.brush.tool_set.subtools.iter().any(|s| s.label.as_ref() == "Soft Blender" && s.selected));

    let tab_out = h.click(tree_blend.req("panel-tab-sizes").0);
    assert!(tab_out.ui_actions().any(|a| matches!(a, UiAction::SelectPanelTab { panel: Panel::Sizes, .. })));
}

#[test]
fn modal_escape_preserves_capture_until_the_next_escape() {
    let mut h = A11yHarness::windows();
    let r = h.host.target_rect(TargetQuery::WindowControl(ctk::WindowControlButton::Close)).unwrap();
    let pos = [r.x + r.width * 0.5, r.y + r.height * 0.5];
    assert!(h.pointer(ContactPhase::Down, pos).consumed && h.host.has_pointer_capture());
    h.host.set_workspace_close_recovery(true);
    let modal = h.key(ctk::text_edit::KEYSYM_ESCAPE, "", KeyModifiers::default());
    assert!(matches!(modal.ops.as_slice(), [AppOutputOp::Action(SessionCommand::WorkspaceCloseRecovery(false))]));
    assert!(h.host.has_pointer_capture());
    h.host.set_workspace_close_recovery(false);
    assert!(h.key(ctk::text_edit::KEYSYM_ESCAPE, "", KeyModifiers::default()).consumed && !h.host.has_pointer_capture());
    assert!(h.pointer(ContactPhase::Up, pos).ops.iter().all(|op| !matches!(op, AppOutputOp::WindowCommand(_))));
    let next = h.key(u32::from('k'), "", KeyModifiers { ctrl: true, ..Default::default() });
    assert!(next.ui_actions().eq([&UiAction::Invoke { command: CommandId::SearchCommands }]));
}

fn keyboards() -> [(Platform, ctk::PrimaryModifier); 3] {
    [(Platform::Windows, ctk::PrimaryModifier::Control), (Platform::Mac, ctk::PrimaryModifier::Command), (Platform::WebApple, ctk::PrimaryModifier::Command)]
}

fn other_modifier(primary_modifier: ctk::PrimaryModifier, shift: bool) -> KeyModifiers {
    KeyModifiers { ctrl: primary_modifier == ctk::PrimaryModifier::Command, logo: primary_modifier == ctk::PrimaryModifier::Control, shift, primary_modifier, ..Default::default() }
}

#[test]
fn command_search_opens_with_the_primary_modifier_of_the_keyboard_while_focus_is_in_the_chrome() {
    for (platform, primary_modifier) in keyboards() {
        let mut h = A11yHarness::on(platform);
        for (key, shift) in [('k', false), ('p', true)] {
            let primary = KeyModifiers { shift, ..KeyModifiers::press_primary(primary_modifier) };
            assert!(h.key(u32::from(key), "", other_modifier(primary_modifier, shift)).ui_actions().next().is_none(), "{platform:?} {key}");
            assert!(h.key(u32::from(key), "", primary).ui_actions().eq([&UiAction::Invoke { command: CommandId::SearchCommands }]), "{platform:?} {key}");
        }
    }
}

#[test]
fn text_edit_menu_actions_run_with_the_primary_modifier_of_the_keyboard() {
    use layer_ui::TextEditAction as T;
    for (platform, primary_modifier) in keyboards() {
        let mut h = A11yHarness::on(platform);
        let primary = KeyModifiers::press_primary(primary_modifier);
        let open = h.key(u32::from('k'), "", primary);
        h.sync(open.into_ui_actions());
        for c in "zoom".chars() { let typed = h.key(u32::from(c), &c.to_string(), KeyModifiers { primary_modifier, ..Default::default() }); h.sync(typed.into_ui_actions()); }
        let pick = |h: &mut A11yHarness, action| {
            assert!(h.key(ctk::text_edit::KEYSYM_MENU, "", KeyModifiers::default()).consumed);
            let rect = h.host.active_menu_popup().unwrap().items.iter().find(|item| item.action == Some(UiAction::TextEdit { action })).unwrap().rect;
            h.host.popup_pointer_click(h.host.menu_row_center(rect))
        };
        pick(&mut h, T::SelectAll);
        let cut = pick(&mut h, T::Cut);
        assert!(cut.ops.iter().any(|op| matches!(op, AppOutputOp::Effect(ctk::Effect::WriteClipboardText(text)) if text == "zoom")), "{platform:?} {:?}", cut.ops);
    }
}

#[test]
fn text_fields_select_copy_and_undo_with_the_primary_modifier_of_the_keyboard() {
    for (platform, primary_modifier) in keyboards() {
        let mut h = A11yHarness::on(platform);
        let open = h.key(u32::from('k'), "", KeyModifiers::press_primary(primary_modifier));
        h.sync(open.into_ui_actions());
        for c in "zoom".chars() { let typed = h.key(u32::from(c), &c.to_string(), KeyModifiers { primary_modifier, ..Default::default() }); h.sync(typed.into_ui_actions()); }
        let query = |h: &A11yHarness| (*h.snap.command_search).as_ref().map(|search| search.query.clone());
        let copied = |h: &mut A11yHarness, modifiers| h.key(u32::from('c'), "", modifiers).ops.iter().find_map(|op| match op {
            AppOutputOp::Effect(ctk::Effect::WriteClipboardText(text)) => Some(text.clone()),
            _ => None,
        });
        let primary = KeyModifiers::press_primary(primary_modifier);
        let other = other_modifier(primary_modifier, false);
        h.key(u32::from('a'), "", other);
        assert_eq!(copied(&mut h, primary), None, "{platform:?}: the other modifier does not select all");
        h.key(u32::from('a'), "", primary);
        assert_eq!(copied(&mut h, primary).as_deref(), Some("zoom"), "{platform:?}: select all and copy");
        assert_eq!(copied(&mut h, other), None, "{platform:?}: the other modifier does not copy");
        let undo = h.key(u32::from('z'), "", other);
        h.sync(undo.into_ui_actions());
        assert_eq!(query(&h).as_deref(), Some("zoom"), "{platform:?}: the other modifier does not undo");
        let undo = h.key(u32::from('z'), "", primary);
        h.sync(undo.into_ui_actions());
        assert_eq!(query(&h).as_deref(), Some(""), "{platform:?}: undo");
        let redo = h.key(u32::from('Z'), "", KeyModifiers { shift: true, ..primary });
        h.sync(redo.into_ui_actions());
        assert_eq!(query(&h).as_deref(), Some("zoom"), "{platform:?}: redo");
    }
}

#[test]
fn brush_settings_search_takes_the_primary_modifier_of_the_keyboard() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui_kit::components::form::FormTarget as T;
    for (platform, primary_modifier) in keyboards() {
        let mut session = test_session_for(platform);
        session.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
        let mut host = WorkspaceHost::with_platform(platform);
        host.set_accessibility_active(true);
        let mut snap = snap_from(&mut session, None, 1);
        host.update_snapshot(snap.clone(), 0);
        let opened = host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
        for action in opened.actions.into_iter().filter(|a| matches!(a, UiAction::BrushSettings { .. })) { session.dispatch(action).unwrap(); }
        publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, dialog_spring_ns(true));
        let search = dialog_node(DialogItem::Brush(B::Search), T::Field);
        click_dialog(&mut host, &mut session, dialog_node(DialogItem::Brush(B::Sections), T::Option(0)), &mut snap, 10_000_000);
        let find = |host: &mut WorkspaceHost, modifiers, t| host.key_event(&KeyPress { keysym: u32::from('f'), utf8: String::new(), modifiers }, t);
        find(&mut host, other_modifier(primary_modifier, false), 1);
        assert_ne!(host.focused_a11y_node(), Some(search), "{platform:?}");
        find(&mut host, KeyModifiers::press_primary(primary_modifier), 2);
        assert_eq!(host.focused_a11y_node(), Some(search), "{platform:?}");
    }
}

#[test]
fn brush_settings_rename_and_search_report_ime_state_and_accept_ime_and_paste() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::BrushSettingsAction;
    use layer_ui_kit::components::form::FormTarget as T;

    ctk::with_shared_measurer(|m| m.fonts().wait_until_ready());
    let mut session = test_session_for(Platform::Android);
    session.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let mut host = WorkspaceHost::with_platform(Platform::Android);
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let opened = host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    for action in opened.actions.into_iter().filter(|a| matches!(a, UiAction::BrushSettings { .. })) { session.dispatch(action).unwrap(); }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, dialog_spring_ns(true));

    let name_node = dialog_node(DialogItem::Brush(B::Name), T::Field);
    assert_eq!(host.focused_a11y_node(), Some(name_node));
    assert!(host.text_input_active());
    assert!(host.ime_state().enabled);

    let preedit = host.ime_event(&ctk::ImeEvent { preedit: Some("水彩".into()), preedit_cursor: Some((6, 6)), ..Default::default() }, 10_000_000);
    assert!(preedit.consumed && host.ime_state().enabled);
    let commit = host.ime_event(&ctk::ImeEvent { commit: Some("Ink Brush".into()), ..Default::default() }, 11_000_000);
    assert!(commit.consumed);
    let paste = host.paste_text(name_node, " Pro".into(), 12_000_000);
    assert!(paste.consumed);
    let submit = host.key_event(&KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() }, 13_000_000);
    let renamed = submit.ui_actions().any(|a| matches!(a,
        UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::BrushSettings { action: BrushSettingsAction::Rename { name, .. } } if name == "Ink Brush Pro")));
    assert!(renamed, "{:?}", submit.ops);
    publish_dialog(&mut host, &mut session, submit, &mut snap, 14_000_000);
    assert_eq!(&*snap.brush_settings.as_deref().unwrap().title, "Ink Brush Pro");

    let search_node = dialog_node(DialogItem::Brush(B::Search), T::Field);
    click_dialog(&mut host, &mut session, search_node, &mut snap, 20_000_000);
    assert_eq!(host.focused_a11y_node(), Some(search_node));
    assert!(host.text_input_active());
    assert!(host.ime_state().enabled);

    let preedit = host.ime_event(&ctk::ImeEvent { preedit: Some("間隔".into()), preedit_cursor: Some((6, 6)), ..Default::default() }, 21_000_000);
    assert!(preedit.consumed);
    let commit = host.ime_event(&ctk::ImeEvent { commit: Some("spac".into()), ..Default::default() }, 22_000_000);
    publish_dialog(&mut host, &mut session, commit, &mut snap, 23_000_000);
    assert_eq!(snap.brush_settings.as_deref().unwrap().query, "spac");
    let paste = host.paste_text(search_node, "ing".into(), 24_000_000);
    publish_dialog(&mut host, &mut session, paste, &mut snap, 25_000_000);
    assert_eq!(snap.brush_settings.as_deref().unwrap().query, "spacing");
}

#[test]
fn t8_text_fields_open_cut_copy_paste_select_all_from_the_menu_key_and_right_click() {
    let mut h = A11yHarness::windows();
    let open = h.key(u32::from('k'), "", KeyModifiers { ctrl: true, ..Default::default() });
    h.sync(open.into_ui_actions());
    let field = crate::a11y::COMMAND_SEARCH_NODE_ID;
    for c in "zoom".chars() { let typed = h.key(u32::from(c), &c.to_string(), KeyModifiers::default()); h.sync(typed.into_ui_actions()); }
    let labels = |h: &A11yHarness| h.host.active_menu_popup().map(|menu| menu.items.iter().filter_map(|item| match &item.action {
        Some(UiAction::TextEdit { action }) => Some(*action),
        _ => None,
    }).collect::<Vec<_>>()).unwrap_or_default();
    let pick = |h: &mut A11yHarness, wanted: layer_ui::TextEditAction| {
        let rect = h.host.active_menu_popup().unwrap().items.iter()
            .find(|item| item.action == Some(UiAction::TextEdit { action: wanted })).unwrap().rect;
        h.host.popup_pointer_click(h.host.menu_row_center(rect))
    };
    use layer_ui::TextEditAction as T;
    assert!(h.key(ctk::text_edit::KEYSYM_MENU, "", KeyModifiers::default()).consumed);
    assert_eq!(labels(&h), [T::Cut, T::Copy, T::Paste, T::SelectAll]);
    let selected = pick(&mut h, T::SelectAll);
    assert!(selected.ui_actions().next().is_none() && h.host.active_menu_popup().is_none());
    assert_eq!(h.host.focused_a11y_node(), Some(field));
    let t = h.tick();
    h.host.build_scene(h.viewport, 1.0, Some(true), t);
    let bounds = h.host.build_accessibility_tree().nodes.iter().find(|(id, _)| *id == field).and_then(|(_, node)| node.bounds()).unwrap();
    h.host.secondary_click([(bounds.x0 + bounds.x1) as f32 * 0.5, (bounds.y0 + bounds.y1) as f32 * 0.5], t);
    assert_eq!(labels(&h), [T::Cut, T::Copy, T::Paste, T::SelectAll]);
    let cut = pick(&mut h, T::Cut);
    assert!(cut.ops.iter().any(|op| matches!(op, AppOutputOp::Effect(ctk::Effect::WriteClipboardText(text)) if text == "zoom")), "{:?}", cut.ops);
    assert_eq!(h.host.focused_a11y_node(), Some(field));
}

#[test]
fn modal_surfaces_restore_the_keyboard_opener_and_keep_card_presses() {
    let mut h = A11yHarness::windows();
    h.focus(h.host.focus_entries()[0].node);
    assert!(h.key(ctk::text_edit::KEYSYM_TAB, "", KeyModifiers::default()).consumed);
    let opener = h.host.focused_a11y_node().expect("keyboard opener");
    let open = h.key(u32::from('k'), "", KeyModifiers { ctrl: true, ..Default::default() });
    h.sync(open.into_ui_actions());
    assert_eq!(h.host.focused_a11y_node(), Some(crate::a11y::COMMAND_SEARCH_NODE_ID));
    let close = h.key(ctk::text_edit::KEYSYM_ESCAPE, "", KeyModifiers::default());
    h.sync(close.into_ui_actions());
    assert!(h.snap.command_search.is_none());
    assert_eq!(h.host.focused_a11y_node(), Some(opener));

    h.host.set_workspace_close_recovery(true);
    let t = h.tick();
    h.host.build_scene(h.viewport, 1.0, Some(true), t);
    let keep = h.host.target_rect(TargetQuery::WorkspaceClose { discard: false }).unwrap();
    let card = h.pointer(ContactPhase::Down, [keep.x + 2.0, keep.y - 4.0]);
    let released = h.pointer(ContactPhase::Up, [keep.x + 2.0, keep.y - 4.0]);
    assert!(card.consumed && card.ops.is_empty() && released.ops.is_empty(), "a press inside the card belongs to the card");
    let _ = h.pointer(ContactPhase::Down, [2.0, h.viewport[1] - 2.0]);
    assert!(matches!(h.pointer(ContactPhase::Up, [2.0, h.viewport[1] - 2.0]).ops.as_slice(),
        [AppOutputOp::Action(SessionCommand::WorkspaceCloseRecovery(false))]));
}

#[test]
fn cs1_command_search_shows_its_placeholder_while_empty() {
    let mut h = A11yHarness::windows();
    h.sync(vec![UiAction::Invoke { command: CommandId::SearchCommands }]);
    let placeholder = h.session.localization().text(layer_ui::MessageId::NATIVE_SEARCH_SEARCH_COMMANDS).to_string();
    let snap = h.snap.clone();
    let built = h.with_snapshot(snap);
    assert!(built.scene.text_runs_in_view().any(|(run, _)| *run.text == *placeholder), "the empty field shows {placeholder:?}");
}

#[test]
fn command_search_composition_precedes_a_native_menu_on_escape() {
    let mut h = A11yHarness::windows();
    h.sync(vec![UiAction::Invoke { command: CommandId::SearchCommands }]);
    let now = h.tick();
    assert!(h.host.ime_event(&ctk::ImeEvent { preedit: Some("青".into()), ..Default::default() }, now).ime_changed);
    let anchor = h.host.ime_state().cursor_rect;
    assert!(h.host.open_menu_popup(layer_ui::ApplicationMenu::File, anchor, now + 1));
    let preedit = h.key(ctk::text_edit::KEYSYM_ESCAPE, "", KeyModifiers::default());
    assert!(preedit.consumed && preedit.ime_changed && preedit.ui_actions().next().is_none());
    assert!(!h.host.ime_state().composing && h.host.active_menu_popup().is_some());
    let menu = h.key(ctk::text_edit::KEYSYM_ESCAPE, "", KeyModifiers::default());
    assert!(menu.consumed && menu.popup_changed && menu.ui_actions().next().is_none());
    assert!(h.host.active_menu_popup().is_none() && h.snap.command_search.is_some());
}

#[test]
fn command_search_ime_owns_composition_and_first_escape_with_accessibility_inactive() {
    let mut h = A11yHarness::windows();
    h.host.set_accessibility_active(false);
    h.sync(vec![UiAction::Invoke { command: CommandId::SearchCommands }]);
    h.time_ns += dialog_spring_ns(true);
    let state = h.host.ime_state();
    assert!(state.enabled && !state.cursor_rect.is_empty());
    let t = h.tick();
    let preedit = h.host.ime_event(&ctk::ImeEvent { preedit: Some("変換".into()), ..Default::default() }, t);
    assert!(preedit.consumed && preedit.ui_actions().next().is_none());
    assert!(h.host.ime_state().composing);
    let input = h.host.target_rect(TargetQuery::CommandSearch).unwrap();
    let scene = h.host.build_scene(h.viewport, 1.0, Some(true), t).scene;
    assert!(scene.display_list.commands.iter().any(|cmd| {
        let DrawCmd::QuadSdf { rect, transform, .. } = cmd else { return false };
        let rect = world_rect_of_cmd(&scene, *rect, *transform);
        input.contains([rect.x, rect.y]) && rect.height == 1.5 && rect.width >= 8.0
            && (rect.y - (input.max_y() - 3.0)).abs() < 1.0
    }), "preedit underline must appear in the actual search input");
    let escape = h.key(ctk::text_edit::KEYSYM_ESCAPE, "", KeyModifiers::default());
    assert!(escape.consumed && escape.ui_actions().next().is_none());
    assert!(!h.host.ime_state().composing);
    let t = h.tick();
    let commit = h.host.ime_event(&ctk::ImeEvent { commit: Some("Zoom".into()), ..Default::default() }, t);
    h.sync(commit.into_ui_actions());
    assert_eq!(h.snap.command_search.as_ref().as_ref().unwrap().query, "Zoom");
    let end = h.host.ime_state().cursor_rect;
    let left = h.key(ctk::text_edit::KEYSYM_LEFT, "", KeyModifiers::default());
    assert!(left.consumed && left.ui_actions().next().is_none());
    let moved = h.host.ime_state().cursor_rect;
    assert!(moved.x < end.x);
    let t = h.tick();
    let scene = h.host.build_scene(h.viewport, 1.0, Some(true), t).scene;
    assert!(scene.dirty_rects.iter().any(|r| !r.intersect(input).is_empty()) || scene.full_redraw,
        "moving the caret must invalidate the retained input even when the query stays the same");
    let cursor_x = |scene: &ctk_scene::SceneTransaction| scene.display_list.commands.iter().find_map(|cmd| {
        let DrawCmd::QuadSdf { rect, transform, .. } = cmd else { return None };
        let rect = world_rect_of_cmd(scene, *rect, *transform);
        (input.contains([rect.x, rect.y]) && rect.width == 1.5 && rect.height >= 10.0).then_some(rect.x)
    }).expect("mounted text caret");
    let caret = cursor_x(&scene);
    assert!(moved.x <= caret && caret <= moved.max_x(), "native candidate bounds must include the painted caret");
    let click = [input.x + 1.0, input.y + input.height * 0.5];
    h.host.pointer_event(ContactPhase::Down, PointerButton::Primary, click, h.viewport, t + 1);
    let start = h.host.ime_state();
    assert_eq!(start.cursor_byte, 0);
    let at_start = h.host.build_scene(h.viewport, 1.0, Some(true), t + 1).scene;
    assert!((cursor_x(&at_start) - start.cursor_rect.x).abs() < 1.0);
    let escape = h.key(ctk::text_edit::KEYSYM_ESCAPE, "", KeyModifiers::default());
    h.sync(escape.into_ui_actions());
    assert_eq!(h.snap.command_search.as_ref().as_ref().map(|search| search.query.as_str()), Some(""), "CS-2: like GTK, the first Escape clears the query");
    let escape = h.key(ctk::text_edit::KEYSYM_ESCAPE, "", KeyModifiers::default());
    h.sync(escape.into_ui_actions());
    assert!(h.snap.command_search.is_none() && !h.host.ime_state().enabled);
}

#[test]
fn windows_uia_command_search_and_canvas_bar_end_to_end() {
    let mut h = A11yHarness::windows();
    let ctrl = KeyModifiers { ctrl: true, ..Default::default() };

    let open_search = h.key(b'k' as u32, "", ctrl);
    assert!(open_search.consumed);
    h.sync(open_search.into_ui_actions());
    assert!(h.snap.command_search.is_some());

    let search_tree = h.tree();
    assert_eq!(search_tree.focus(), crate::a11y::COMMAND_SEARCH_NODE_ID);
    let (search_id, search_node) = search_tree.req("command-search");
    assert_eq!(search_node.role(), accesskit::Role::SearchInput);
    assert!(search_node.supports_action(accesskit::Action::SetValue));
    non_empty_bounds(search_node);

    h.set_val_sync(search_id, accesskit::ActionData::Value("Zoom out".into()));
    let retired = h.tree().invocable("command-result-0").0;
    let zoom_before = h.snap.camera.zoom;
    h.set_val_sync(search_id, accesskit::ActionData::Value("Zoom in".into()));
    let filtered_tree = h.tree();
    let (res0_id, res0) = filtered_tree.invocable("command-result-0");
    assert_eq!(res0.label(), Some("Zoom in"));
    assert_ne!(res0_id, retired);
    assert!(h.click(retired).ui_actions().next().is_none());
    assert!(!res0.is_disabled());

    h.click_sync(res0_id);
    assert!(h.snap.command_search.is_none());
    assert!(h.snap.camera.zoom > zoom_before);
    let closed_tree = h.tree();
    assert!(closed_tree.by_id("command-search").is_none());
    assert_eq!(closed_tree.focus(), crate::a11y::DRAWING_CANVAS_NODE_ID);

    h.sync(vec![UiAction::Invoke { command: CommandId::SelectAll }]);

    let open_again = h.key(b'k' as u32, "", ctrl);
    assert!(open_again.consumed);
    h.sync(open_again.into_ui_actions());
    assert!(h.snap.command_search.is_some());
    h.set_val_sync(
        crate::a11y::COMMAND_SEARCH_NODE_ID,
        accesskit::ActionData::Value("Transform Selection Outline".into()),
    );
    let tr_tree = h.tree();
    let (_, tr_res0) = tr_tree.req("command-result-0");
    assert_eq!(tr_res0.label(), Some("Transform Selection Outline"));
    assert!(!tr_res0.is_disabled());

    let enter_out = h.key(ctk::text_edit::KEYSYM_RETURN, "\r", KeyModifiers::default());
    h.sync(enter_out.into_ui_actions());
    assert!(h.snap.command_search.is_none());
    assert!(h.snap.canvas_bar.is_some());

    let bar_tree = h.tree();
    non_empty_bounds(bar_tree.req("canvas-action-bar").1);
    let apply_id = bar_tree.invocable("canvas-bar-apply_transform").0;

    h.click_sync(apply_id);
    assert!(h.tree().by_id("canvas-bar-apply_transform").is_none());
}

#[test]
fn curves_plot_exposes_a11y_node_and_dispatches_touch_drag() {
    let mut h = A11yHarness::windows();
    let owner = h.snap.document.layers.iter().find(|l| l.selected).expect("selected layer").id;
    let epoch = h.snap.document.document_file.epoch;
    h.sync(vec![UiAction::Effect {
        action: layer_ui::EffectAction::InsertAttached { effect: "curves".into(), owner, epoch },
    }]);

    let tree = h.tree();
    let curve_node = tree
        .0
        .nodes
        .iter()
        .find_map(|(_, n)| n.author_id().is_some_and(|id| id.ends_with("-curve")).then_some(n))
        .expect("curve editor a11y node");
    let bounds = curve_node.bounds().expect("curve bounds");
    assert!(bounds.width() > 10.0 && bounds.height() > 10.0);
    let [cx, cy] = rect_center(bounds);

    for (phase, pos) in [
        (ContactPhase::Down, [cx, cy]),
        (ContactPhase::Move, [cx, cy - 20.0]),
        (ContactPhase::Up, [cx, cy - 20.0]),
    ] {
        let out = h.touch(1, phase, pos);
        assert!(out.ui_actions().any(|a| matches!(a, UiAction::CurveEditor { .. })));
    }
}

#[test]
fn canvas_acquires_a11y_focus_from_action_and_canvas_press() {
    let mut h = A11yHarness::windows();
    let initial = h.tree();
    let (canvas_id, canvas) = initial.req("drawing-canvas");
    assert_eq!(canvas_id, crate::a11y::DRAWING_CANVAS_NODE_ID);
    assert!(canvas.supports_action(accesskit::Action::Focus));
    assert_eq!(initial.focus(), canvas_id);

    let size_id = initial.req("tool-setting-size").0;
    assert!(h.focus(size_id).a11y_changed);
    assert_eq!(h.tree().focus(), size_id);

    let to_canvas = h.focus(canvas_id);
    assert!(to_canvas.consumed && to_canvas.a11y_changed);
    assert_eq!(h.tree().focus(), canvas_id);

    let _ = h.focus(size_id);
    assert_eq!(h.tree().focus(), size_id);
    assert!(h.pointer(ContactPhase::Down, [h.viewport[0] * 0.5, h.viewport[1] * 0.5]).a11y_changed);
    assert_eq!(h.tree().focus(), canvas_id);
}

#[test]
fn multi_tab_header_click_selects_inactive_drawing_tab() {
    let mut h = A11yHarness::windows();
    let mut snap = (*h.snap).clone();
    Arc::make_mut(&mut snap.document).tabs = vec![
        layer_ui::DocumentTab { id: "tab-1".into(), title: "Photo".into(), active: true, modified: false, location: String::new(), width: 1000, height: 1000 },
        layer_ui::DocumentTab { id: "tab-2".into(), title: "Vector".into(), active: false, modified: false, location: String::new(), width: 1000, height: 1000 },
    ];
    h.with_snapshot(Arc::new(snap));

    let tree = h.tree();
    let pt = rect_center(non_empty_bounds(tree.req("drawing-tab-tab-2").1));

    let down = h.pointer(ContactPhase::Down, pt);
    assert!(down.consumed && down.ops.iter().all(|op| !matches!(op, AppOutputOp::Action(SessionCommand::SelectDrawingTab(_)))));
    let up = h.pointer(ContactPhase::Up, pt);
    assert!(up.consumed && matches!(up.ops.as_slice(), [AppOutputOp::Action(SessionCommand::SelectDrawingTab(id))] if id == "tab-2"));

    let _ = h.pointer(ContactPhase::Down, pt);
    let outside = h.pointer(ContactPhase::Up, [h.viewport[0] * 0.5, h.viewport[1] * 0.5]);
    assert!(outside.ops.iter().all(|op| !matches!(op, AppOutputOp::Action(SessionCommand::SelectDrawingTab(_)))));

    let touch_down = h.touch(1, ContactPhase::Down, pt);
    assert!(touch_down.consumed && touch_down.ops.iter().all(|op| !matches!(op, AppOutputOp::Action(SessionCommand::SelectDrawingTab(_)))));
    let touch_up = h.touch(1, ContactPhase::Up, pt);
    assert!(touch_up.consumed && matches!(touch_up.ops.as_slice(), [AppOutputOp::Action(SessionCommand::SelectDrawingTab(id))] if id == "tab-2"));
}

#[test]
fn workspace_switcher_header_buttons_expose_toggled_state_and_switch() {
    let mut h = A11yHarness::windows();
    let mut snap = (*h.snap).clone();
    let layout = Arc::make_mut(&mut snap.layout);
    layout.workspace_id = Some("draw".into());
    layout.workspace_switcher = vec![
        layer_ui::WorkspaceChoice { id: "draw".into(), name: "Drawing".into() },
        layer_ui::WorkspaceChoice { id: "paint".into(), name: "Painting".into() },
    ];
    h.with_snapshot(Arc::new(snap));

    let tree = h.tree();
    let (_, draw_node) = tree.req("workspace-switch-draw");
    let (paint_id, paint_node) = tree.req("workspace-switch-paint");
    assert_eq!(draw_node.toggled(), Some(accesskit::Toggled::True));
    assert_eq!(paint_node.toggled(), Some(accesskit::Toggled::False));
    let pt = rect_center(non_empty_bounds(paint_node));

    let is_paint_switch = |out: crate::UiEventOutcome| {
        out.ui_actions().any(|a| {
            matches!(
                a,
                UiAction::WorkspaceManager { command: layer_ui::WorkspaceCommand::Switch { id } }
                    if id == "paint"
            )
        })
    };

    let down = h.pointer(ContactPhase::Down, pt);
    assert!(down.consumed && down.ui_actions().next().is_none());
    assert!(is_paint_switch(h.pointer(ContactPhase::Up, pt)));

    let _ = h.pointer(ContactPhase::Down, pt);
    assert!(h.pointer(ContactPhase::Cancel, pt).ui_actions().next().is_none());

    let touch_down = h.touch(1, ContactPhase::Down, pt);
    assert!(touch_down.consumed && touch_down.ui_actions().next().is_none());
    assert!(is_paint_switch(h.touch(1, ContactPhase::Up, pt)));

    assert!(is_paint_switch(h.click(paint_id)));
}

#[test]
fn declared_workspace_and_overlay_a11y_preserves_order_and_drag_translation() {
    let mut h = A11yHarness::windows();
    let tree = h.tree();
    let nodes: std::collections::HashMap<_, _> =
        tree.0.nodes.iter().map(|(id, n)| (*id, n)).collect();

    let (tab_id, _) = tree.req("panel-tab-layers");
    let tablist_id = tree.parent_of(tab_id).expect("tablist parent");
    let group_id = tree.parent_of(tablist_id).expect("group parent");
    let group_children = nodes[&group_id].children();
    let grip_pos = group_children
        .iter()
        .position(|id| {
            nodes[id]
                .author_id()
                .is_some_and(|a| a.starts_with("group-grip-"))
        })
        .expect("group grip child");
    let tablist_pos = group_children
        .iter()
        .position(|id| *id == tablist_id)
        .expect("tablist child");
    let list_id = tree.req("layer-list").0;
    let list_pos = group_children
        .iter()
        .position(|id| *id == list_id)
        .expect("layer-list child");
    assert!(
        grip_pos < tablist_pos && tablist_pos < list_pos,
        "expected grip ({grip_pos}) < tablist ({tablist_pos}) < panel content ({list_pos})"
    );

    let grip_id = group_children[grip_pos];
    let grip_bounds0 = non_empty_bounds(nodes[&grip_id]);
    let group_bounds0 = non_empty_bounds(nodes[&group_id]);
    let start = rect_center(grip_bounds0);
    let dx = 42.0_f32;
    let dy = 18.0_f32;
    let _ = h.pointer(ContactPhase::Down, start);
    let _ = h.pointer(ContactPhase::Move, [start[0] + dx, start[1] + dy]);
    let _ = h.host.build_scene(h.viewport, 1.0, Some(true), h.time_ns);
    let moved_tree = h.tree();
    let moved_nodes: std::collections::HashMap<_, _> =
        moved_tree.0.nodes.iter().map(|(id, n)| (*id, n)).collect();
    let group_bounds1 = non_empty_bounds(moved_nodes[&group_id]);
    let grip_bounds1 = non_empty_bounds(moved_nodes[&grip_id]);
    assert!((group_bounds1.x0 - (group_bounds0.x0 + f64::from(dx))).abs() < 1.5);
    assert!((group_bounds1.y0 - (group_bounds0.y0 + f64::from(dy))).abs() < 1.5);
    assert!((grip_bounds1.x0 - (grip_bounds0.x0 + f64::from(dx))).abs() < 1.5);
    assert!((grip_bounds1.y0 - (grip_bounds0.y0 + f64::from(dy))).abs() < 1.5);
    let _ = h.pointer(ContactPhase::Cancel, [start[0] + dx, start[1] + dy]);

    let mut snap = (*h.snap).clone();
    let host_snap = Arc::make_mut(&mut snap.host);
    host_snap.host_error = Some("Disk full".to_owned());
    host_snap.notice = Some(layer_ui::Notice {
        id: 1,
        text: "Saved copy".to_owned(),
        name: "Saved copy".to_owned(),
        actions: Vec::new(),
    });
    h.with_snapshot(Arc::new(snap));
    assert!(h.host.set_workspace_close_recovery(true));
    let file_menu_id = h.tree().req("application-menu-file").0;
    let _ = h.click(file_menu_id);
    let _ = h.host.build_scene(h.viewport, 1.0, Some(true), h.time_ns);
    let overlay_tree = h.tree();
    let overlay_nodes: std::collections::HashMap<_, _> =
        overlay_tree.0.nodes.iter().map(|(id, n)| (*id, n)).collect();

    let ws_children = overlay_nodes[&crate::a11y::WORKSPACE_CONTAINER_NODE_ID].children();
    let view_info_pos = ws_children
        .iter()
        .position(|id| *id == crate::a11y::CANVAS_VIEW_INFO_NODE_ID)
        .expect("canvas-view-info");
    let notice_pos = ws_children
        .iter()
        .position(|id| *id == crate::a11y::CANVAS_NOTICE_NODE_ID)
        .expect("canvas-notice");
    assert!(view_info_pos < notice_pos);

    let ws_root_children = overlay_nodes[&crate::a11y::DRAWING_WORKSPACE_ROOT_NODE_ID].children();
    let canvas_pos = ws_root_children
        .iter()
        .position(|id| *id == crate::a11y::DRAWING_CANVAS_NODE_ID)
        .expect("drawing-canvas");
    let status_pos = ws_root_children
        .iter()
        .position(|id| *id == crate::a11y::CANVAS_STATUS_NODE_ID)
        .expect("canvas-status");
    assert!(canvas_pos < status_pos);

    let root_children = overlay_nodes[&crate::a11y::ROOT_NODE_ID].children();
    let menu_pos = root_children
        .iter()
        .position(|id| overlay_nodes[id].role() == accesskit::Role::Menu)
        .expect("popup-menu");
    let recovery_pos = root_children
        .iter()
        .position(|id| *id == crate::a11y::WORKSPACE_CLOSE_DIALOG_NODE_ID)
        .expect("workspace-close-dialog");
    assert!(menu_pos < recovery_pos);
}

#[test]
fn theme_switch_after_first_build_rebuilds_header_and_panels_with_full_redraw() {
    let mut session = test_session();
    session.dispatch(UiAction::SetTheme { theme: Some(layer_ui::Theme::Light) }).unwrap();
    let light_snap = snap_from(&mut session, None, 1);

    let mut host = WorkspaceHost::new();
    host.update_snapshot(Arc::clone(&light_snap), 1_000);
    let light_scene = host.build_scene([1600.0, 1000.0], 1.0, None, 1_000);
    assert!(light_scene.scene.full_redraw);
    let header_rev_0 = host.header_revision();
    let group_revs_0 = host.group_revisions();
    assert!(!group_revs_0.is_empty());

    session.dispatch(UiAction::SetTheme { theme: Some(layer_ui::Theme::Dark) }).unwrap();
    let dark_snap = snap_from(&mut session, Some(&light_snap), 2);
    assert!(host.update_snapshot(dark_snap, 2_000));
    let dark_scene = host.build_scene([1600.0, 1000.0], 1.0, None, 2_000);
    assert!(dark_scene.scene.full_redraw);
    assert!(host.header_revision() > header_rev_0);
    let group_revs_1 = host.group_revisions();
    for (id, rev0) in &group_revs_0 {
        assert!(group_revs_1.get(id).is_some_and(|r| r > rev0), "group {id} did not rebuild on theme switch");
    }

    let override_light = host.build_scene([1600.0, 1000.0], 1.0, Some(false), 3_000);
    assert!(override_light.scene.full_redraw);
    assert!(host.header_revision() > header_rev_0 + 1);
    let group_revs_2 = host.group_revisions();
    for (id, rev1) in &group_revs_1 {
        assert!(group_revs_2.get(id).is_some_and(|r| r > rev1), "group {id} did not rebuild on dark_override switch");
    }
}

#[test]
fn unrelated_layout_tab_switch_does_not_rebuild_untouched_panel_groups() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap0 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(Arc::clone(&snap0), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let revs0 = host.group_revisions();
    let resolved = host.resolved_layout().expect("resolved");
    let target_group = resolved.groups.iter().find(|g| g.panels.len() > 1).expect("multi-tab group");
    let next_panel = *target_group.panels.iter().find(|&&p| p != target_group.active).expect("inactive tab");
    let target_id = target_group.id;
    let untouched_id = resolved.groups.iter().find(|g| g.id != target_id && g.active == Panel::ToolSettings).map(|g| g.id)
        .or_else(|| resolved.groups.iter().find(|g| g.id != target_id).map(|g| g.id))
        .expect("untouched group");

    let c1 = session.dispatch(UiAction::SelectPanelTab { group: target_id, panel: next_panel }).unwrap();
    let snap1 = Arc::new(snap0.publish_session(&mut session, c1, 2));
    assert!(host.update_snapshot(snap1, 10_000_000));
    let _ = host.build_scene(viewport, 1.0, Some(true), 10_000_000);
    let revs1 = host.group_revisions();
    assert!(revs1[&target_id] > revs0[&target_id], "switched group must rebuild");
    assert_eq!(revs1[&untouched_id], revs0[&untouched_id], "untouched group {untouched_id} rebuilt on unrelated tab switch");
}

#[path = "../../../tools/validation/ui_boundary.rs"]
mod ui_boundary;

#[test]
fn layer_ui_app_boundary_scan_forbids_raw_style_and_draw_cmds() {
    ui_boundary::scan();
}

#[path = "../../../tools/validation/layering.rs"]
mod layering;

#[test]
fn l0_workspace_crates_keep_ctk_shells_and_shared_policy_apart() {
    layering::check();
}

#[test]
fn sentinel_theme_swap_leaks_zero_layer_ui_palette_colors() {
    use ctk::{ColorTokens, DefaultTheme, Tokens};
    use ctk_scene::Color;
    use layer_ui::{Settings, Theme};
    use layer_ui_kit::theme::{color_from_glass, color_from_hex};
    use layer_ui_kit::CapyTheme;

    let sentinel_tokens = Tokens::new(ColorTokens {
        dark: true,
        surface: Color([0.77, 0.13, 0.67, 0.91]),
        surface_strip: Color([0.67, 0.23, 0.57, 0.89]),
        surface_subtle: Color([0.57, 0.33, 0.47, 0.87]),
        selection: Color([0.81, 0.17, 0.73, 0.44]),
        text: Color([0.93, 0.83, 0.19, 1.0]),
        secondary_text: Color([0.73, 0.63, 0.29, 1.0]),
        accent: Color([0.91, 0.19, 0.61, 1.0]),
        accent_fg: Color([0.11, 0.89, 0.31, 1.0]),
        scrim: Color([0.23, 0.07, 0.31, 0.61]),
        destructive: Color([0.87, 0.43, 0.13, 1.0]),
        destructive_fill: Color([0.87, 0.43, 0.13, 0.27]),
        error: Color([0.93, 0.37, 0.17, 1.0]),
        control_fill: Color([0.33, 0.43, 0.53, 0.37]),
        control_hover: Color([0.43, 0.53, 0.63, 0.47]),
        border: Color([0.53, 0.63, 0.73, 0.57]),
        divider: Color([0.63, 0.73, 0.83, 0.67]),
        shadow: Color([0.07, 0.17, 0.27, 0.37]),
        expanded_shadow: Color([0.09, 0.19, 0.29, 0.47]),
    });
    let sentinel = CapyTheme::from_ctk_default(&DefaultTheme::from_tokens(sentinel_tokens));

    let settings = Settings::default();
    let mut forbidden_colors = Vec::new();
    for theme in [Theme::Light, Theme::Dark] {
        let p = settings.palette(theme, layer_ui::Platform::Gtk, None);
        for c in [
            color_from_glass(p.glass.panel),
            color_from_glass(p.glass.strip),
            color_from_glass(p.glass.chip),
            color_from_glass(p.glass.source),
            color_from_glass(p.glass.switcher),
            color_from_glass(p.glass.document_tab),
            color_from_glass(p.glass.selection),
            color_from_hex(p.text, 1.0),
            color_from_hex(p.settings_secondary, 1.0),
            color_from_hex(p.accent, 1.0),
            color_from_glass(p.control_fill),
            color_from_glass(p.controls.hover),
        ] {
            if c.0[3] > 0.01 {
                forbidden_colors.push(c.0);
            }
        }
    }

    let approx_eq = |a: [f32; 4], b: [f32; 4]| {
        (0..4).all(|i| (a[i] - b[i]).abs() < 0.005)
    };
    let check_list = |label: &str, list: &ctk_scene::DisplayList| {
        let mut sentinel_hits = 0usize;
        for cmd in &list.commands {
            let colors: Vec<[f32; 4]> = match cmd {
                DrawCmd::QuadSdf { fill, border_color, .. } | DrawCmd::Popover { fill, border_color, .. } => vec![*fill, *border_color],
                DrawCmd::FillQuad(fq) => {
                    let mut v = vec![fq.border_color];
                    match fq.fill {
                        ctk_scene::FillStyle::Linear { stops, .. }
                        | ctk_scene::FillStyle::Radial { stops, .. } => {
                            v.extend(stops.as_slice().iter().map(|s| s.color));
                        }
                        ctk_scene::FillStyle::Checker { color_a, color_b, .. } => {
                            v.push(color_a);
                            v.push(color_b);
                        }
                    }
                    v
                }
                DrawCmd::GlassPanel { tint, border_color, .. } => vec![*tint, *border_color],
                DrawCmd::ShadowSdf { color, .. } => vec![*color],
                DrawCmd::TextRun(run) => vec![run.color],
                DrawCmd::Icon { tint, .. } => vec![*tint],
                DrawCmd::StrokeQuad { color, .. } => vec![*color],
                DrawCmd::RingArc { color, .. } => vec![*color],
                DrawCmd::ConcaveFillet { fill, .. } => vec![*fill],
                DrawCmd::Polyline { vertices, .. } => vertices.iter().map(|v| v.color).collect(),
                _ => Vec::new(),
            };
            for rgba in colors {
                if rgba[3] <= 0.001 {
                    continue;
                }
                if approx_eq(rgba, sentinel.palette.text.0)
                    || approx_eq(rgba, sentinel.palette.surface.0)
                    || approx_eq(rgba, sentinel.palette.accent.0)
                    || approx_eq(rgba, sentinel.palette.control_fill.0)
                {
                    sentinel_hits += 1;
                }
                for &bad in &forbidden_colors {
                    assert!(
                        !approx_eq(rgba, bad),
                        "{label}: leaked layer_ui palette color {rgba:?} matching {bad:?}"
                    );
                }
            }
        }
        assert!(sentinel_hits > 0, "{label}: expected sentinel palette colors in output");
    };

    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(Arc::clone(&snap), 0);
    let built = host.build_scene_with_theme(viewport, 1.0, sentinel, 0);
    check_list("desktop-workspace", &built.scene.display_list);

    let menu_btn = host
        .target_rect(TargetQuery::MainMenu)
        .expect("header menu rect");
    let _ = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        [menu_btn.x + 8.0, menu_btn.y + 8.0],
        viewport,
        10_000_000,
    );
    if let Some(popup_tx) = host.popup_scene(ctk::PopupSlot::Menu, None, 1.0) {
        check_list("menu-popup", &popup_tx.display_list);
    }

    host.set_workspace_close_recovery(true);
    let dialog_built = host.build_scene_with_theme(viewport, 1.0, sentinel, 20_000_000);
    check_list("recovery-dialog", &dialog_built.scene.display_list);
}

#[test]
fn canvas_and_non_interactive_hover_triggers_zero_ui_rebuilds() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(Arc::clone(&snap), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let header_rev0 = host.header_revision();
    let group_revs0 = host.group_revisions();

    for i in 1..=20 {
        let pos = [450.0 + i as f32 * 8.0, 420.0 + i as f32 * 5.0];
        let out = host.pointer_hover(Some(pos), i as u64 * 4_000_000);
        assert!(!out.needs_rebuild, "hover over canvas at {pos:?} must not trigger UI rebuild");
    }
    let leave = host.pointer_hover(None, 90_000_000);
    assert!(!leave.needs_rebuild, "hover leave from canvas must not trigger UI rebuild");
    assert_eq!(host.header_revision(), header_rev0);
    assert_eq!(host.group_revisions(), group_revs0);
}

#[test]
fn focusing_canvas_triggers_zero_ui_rebuilds() {
    let mut h = A11yHarness::windows();
    let header_rev0 = h.host.header_revision();
    let group_revs0 = h.host.group_revisions();

    let first = h.focus(crate::a11y::DRAWING_CANVAS_NODE_ID);
    assert!(first.consumed && first.a11y_changed && !first.needs_rebuild);

    let repeat = h.focus(crate::a11y::DRAWING_CANVAS_NODE_ID);
    assert!(repeat.consumed && !repeat.a11y_changed && !repeat.needs_rebuild);

    assert_eq!(h.host.header_revision(), header_rev0);
    assert_eq!(h.host.group_revisions(), group_revs0);
}

#[test]
fn drawer_early_close_clears_moving_glass_full_cache() {
    let mut h = A11yHarness::windows();
    let _ = collapse_layers_column_with_drawers(&mut h.session);
    h.sync(Vec::new());
    h.time_ns += 210_000_000;
    h.host.build_scene(h.viewport, 1.0, Some(true), h.time_ns);
    h.host.bind_glass_receipt(10);
    h.host.ack_chrome_presented(10);

    let col_icon_id = h.tree().invocable("column-icon-layers").0;
    h.click_sync(col_icon_id);
    h.time_ns += 40_000_000;
    let opened = h.host.build_scene(h.viewport, 1.0, Some(true), h.time_ns);
    assert!(opened.need_full_cache);

    h.click_sync(col_icon_id);
    h.time_ns += 40_000_000;
    let closing = h.host.build_scene(h.viewport, 1.0, Some(true), h.time_ns);
    assert!(closing.need_full_cache && closing.animating);
    h.time_ns += 210_000_000;
    let closed = h.host.build_scene(h.viewport, 1.0, Some(true), h.time_ns);
    assert!(!closed.need_full_cache && !closed.animating);
    assert!(!h.host.on_compositor_settled(h.time_ns));
    assert!(!h.host.ack_chrome_presented(11));
}

#[test]
fn drawer_id_column_never_collides_at_4096_boundary() {
    use layer_ui::DrawerAnchor;
    let a = DrawerId::from_anchor(DrawerAnchor::Column {
        column: 1,
        group: 1,
        origin: Panel::Layers,
    });
    let b = DrawerId::from_anchor(DrawerAnchor::Column {
        column: 4097,
        group: 1,
        origin: Panel::Layers,
    });
    assert_ne!(a, b);
}

#[test]
fn zen_button_activates_on_release_inside_and_cancels_outside_and_respects_circle_mask() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let zen = host.target_rect(TargetQuery::Zen).expect("zen rect");
    let center = [zen.x + zen.width * 0.5, zen.y + zen.height * 0.5];
    let corner = [zen.x + 1.0, zen.y + 1.0];

    let corner_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, corner, viewport, 1_000_000);
    let corner_up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, corner, viewport, 2_000_000);
    assert!(!corner_down.ui_actions().any(|a| matches!(a, UiAction::Invoke { command: CommandId::ZenMode })));
    assert!(!corner_up.ui_actions().any(|a| matches!(a, UiAction::Invoke { command: CommandId::ZenMode })));

    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, center, viewport, 3_000_000);
    assert!(down.consumed);
    assert!(down.ui_actions().next().is_none());
    let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [800.0, 500.0], viewport, 4_000_000);
    let up_out = host.pointer_event(ContactPhase::Up, PointerButton::Primary, [800.0, 500.0], viewport, 5_000_000);
    assert!(up_out.ui_actions().next().is_none());

    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, center, viewport, 6_000_000);
    let up_in = host.pointer_event(ContactPhase::Up, PointerButton::Primary, center, viewport, 7_000_000);
    assert!(up_in.ui_actions().any(|a| matches!(a, UiAction::Invoke { command: CommandId::ZenMode })));
}

#[test]
fn presented_panel_grip_shows_its_localized_drag_tooltip_at_the_grip() {
    let viewport = [1440.0, 900.0];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let caption = snap.settings.localization.text(layer_ui::MessageId::DOCUMENTS_DELIVERY_DRAG_PANEL).to_string();
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(false), 0);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let grip = host.target_rect(TargetQuery::GroupGrip(Panel::Layers)).expect("mounted Layers grip");
    let point = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
    let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
    host.presented_hover(Some((point, mouse, ctk::KeyModifiers::default())), 1);
    assert_eq!(host.desired_cursor(), ctk_scene::CursorIcon::Grab);
    assert!(host.active_tooltip_popup().is_none());
    host.tick_timers(1 + ctk::TOOLTIP_DELAY_NS);
    let popup = host.active_tooltip_popup().expect("tooltip on the presented grip");
    assert_eq!(popup.anchor_rect, grip);
    assert!(matches!(&popup.kind, ctk::PopupKind::Tooltip(tip) if *tip.text == *caption));

    let empty_strip = [grip.x - 1.0, point[1]];
    let now = ctk::TOOLTIP_DELAY_NS + 2;
    host.presented_hover(Some((empty_strip, mouse, ctk::KeyModifiers::default())), now);
    host.tick_timers(now + ctk::TOOLTIP_DELAY_NS);
    assert!(host.active_tooltip_popup().is_none());
    assert_eq!(host.desired_cursor(), ctk_scene::CursorIcon::Grab);
    host.pointer_event(ContactPhase::Down, PointerButton::Primary, empty_strip, viewport, now + ctk::TOOLTIP_DELAY_NS + 1);
    assert!(host.has_active_drag());
}

#[test]
fn tooltip_waits_500ms_and_toolbar_tile_shows_localized_title_not_debug_format() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let tile_rect = host
        .latest_layout().hits
        .iter()
        .find_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::ToolbarTile { .. })) => Some(*rect),
            _ => None,
        })
        .expect("toolbar tile hit");
    let pt = [tile_rect.x + tile_rect.width * 0.5, tile_rect.y + tile_rect.height * 0.5];
    let arm = host.pointer_hover(Some(pt), 10_000_000);
    assert!(!arm.popup_changed);
    assert!(host.active_tooltip_popup().is_none());
    let due = host.next_timer_ns().expect("tooltip timer due");
    assert_eq!(due, 10_000_000 + ctk::TOOLTIP_DELAY_NS);

    let early = host.tick_timers(due - 1);
    assert!(!early.popup_changed);
    assert!(host.active_tooltip_popup().is_none());

    let ready = host.tick_timers(due);
    assert!(ready.popup_changed);
    let tip = host.active_tooltip_popup().expect("tooltip visible at 500ms");
    let ctk::PopupKind::Tooltip(ctk::TooltipContent { text, .. }) = &tip.kind else { panic!("expected tooltip kind") };
    assert!(!text.is_empty());
    assert!(!text.contains("Command {"), "tooltip leaked debug format: {text}");
    assert!(!text.contains("ToolSlot {"), "tooltip leaked debug format: {text}");
}

#[test]
fn mouse_drag_does_not_drag_scroll_layers_while_pen_and_scrollbar_do() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    for _ in 0..24 {
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    }
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let idle = host.build_scene(viewport, 1.0, Some(true), 0);

    let mouse_bar = |host: &WorkspaceHost| host.latest_layout().hits
        .iter()
        .find_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::Scrollbar { key, .. })) if key == crate::panel_ctx::scroll_keys::LAYERS => Some(*rect),
            _ => None,
        });
    let band = mouse_bar(&host).expect("overflow exposes the scrollbar edge");
    let thumb_visible = |built: &crate::BuiltScene| built.scene.display_list.commands.iter().any(|cmd| {
        let DrawCmd::QuadSdf { rect, transform, .. } = cmd else { return false };
        let r = world_rect_of_cmd(&built.scene, *rect, *transform);
        let edge = band.max_x() - r.max_x();
        ((r.width, edge) == (3., 2.5) || (r.width, edge) == (6., 1.))
            && r.y >= band.y && r.height > r.width * 2. && r.height < band.height
    });
    assert!(!thumb_visible(&idle));

    let row_rect = host
        .latest_layout().hits
        .iter()
        .find_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::LayerRow { .. })) => Some(*rect),
            _ => None,
        })
        .expect("layer row");
    let start = [row_rect.x + row_rect.width * 0.5, row_rect.y + row_rect.height * 0.5];

    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, viewport, 1_000_000);
    let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [start[0], start[1] - 30.0], viewport, 2_000_000);
    assert_eq!(host.scroll_offset(crate::panel_ctx::scroll_keys::LAYERS), 0.0);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, [start[0], start[1] - 30.0], viewport, 3_000_000);
    assert_eq!(host.scroll_offset(crate::panel_ctx::scroll_keys::LAYERS), 0.0);

    let _ = host.pen_event_with_tool(42, ContactPhase::Down, start, viewport, 500_000_000);
    let _ = host.pen_event_with_tool(42, ContactPhase::Move, [start[0], start[1] - 30.0], viewport, 501_000_000);
    assert!(host.scroll_offset(crate::panel_ctx::scroll_keys::LAYERS) > 0.0);
    let _ = host.pen_event_with_tool(42, ContactPhase::Up, [start[0], start[1] - 30.0], viewport, 502_000_000);
    assert!(host.scroll_offset(crate::panel_ctx::scroll_keys::LAYERS) > 0.0);

    let _ = host.sync_scroll_offset(crate::panel_ctx::scroll_keys::LAYERS, 0.0);
    assert!(!thumb_visible(&host.build_scene(viewport, 1.0, Some(true), 520_000_000)));
    let bar_start = [band.x + band.width * 0.5, band.y + 8.0];
    assert!(host.pointer_hover(Some(bar_start), 521_000_000).needs_rebuild);
    assert!(thumb_visible(&host.build_scene(viewport, 1.0, Some(true), 522_000_000)));
    let sb_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bar_start, viewport, 5_525_000_000);
    assert!(sb_down.consumed);
    let _ = host.pointer_event(
        ContactPhase::Move,
        PointerButton::Primary,
        [bar_start[0], bar_start[1] + 80.0],
        viewport,
        524_000_000,
    );
    let _ = host.pointer_event(
        ContactPhase::Up,
        PointerButton::Primary,
        [bar_start[0], bar_start[1] + 80.0],
        viewport,
        525_000_000,
    );
    assert!(host.scroll_offset(crate::panel_ctx::scroll_keys::LAYERS) > 0.0);
    host.pointer_hover(None, 526_000_000);
    assert!(thumb_visible(&host.build_scene(viewport, 1.0, Some(true), 527_000_000)), "the indicator stays until GTK's fade delay");
    let faded = 526_000_000 + ctk::SCROLLBAR_FADE_DELAY_NS;
    let _ = host.tick_timers(faded);
    assert!(thumb_visible(&host.build_scene(viewport, 1.0, Some(true), faded + 1)), "then it starts to fade with the pointer away");
    assert!(!thumb_visible(&host.build_scene(viewport, 1.0, Some(true), faded + 1 + ctk::SCROLLBAR_FADE_NS)), "and is gone when the fade ends");
}

#[test]
fn layers_blend_selector_end_to_end_mouse_pen_keyboard_a11y_escape_and_stale_layer() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let snap0 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(Arc::clone(&snap0), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let blend_rect = host.target_rect(TargetQuery::LayerBlend).expect("layer blend target");
    let bc = [blend_rect.x + blend_rect.width * 0.5, blend_rect.y + blend_rect.height * 0.5];

    let tree = host.build_accessibility_tree();
    let blend_node = tree
        .nodes
        .iter()
        .find(|(_, n)| n.author_id() == Some("layer-blend"))
        .map(|(id, n)| (*id, n.clone()))
        .expect("layer-blend a11y node");
    assert_eq!(blend_node.0, crate::a11y::LAYER_BLEND_NODE_ID);
    assert_eq!(blend_node.1.has_popup(), Some(accesskit::HasPopup::Menu));

    let pen_down = host.pen_event_with_tool(7, ContactPhase::Down, bc, viewport, 1_000_000);
    assert!(pen_down.consumed && !pen_down.popup_changed);
    assert!(host.active_menu_popup().is_none(), "held blend button stays closed until release");
    let pen_open = host.pen_event_with_tool(7, ContactPhase::Up, bc, viewport, 1_500_000);
    assert!(pen_open.consumed && pen_open.popup_changed);
    assert!(host.active_menu_popup().is_some());

    let down_key = KeyPress {
        keysym: ctk::text_edit::KEYSYM_DOWN,
        utf8: String::new(),
        modifiers: KeyModifiers::default(),
    };
    let moved = host.key_event(&down_key, 2_000_000);
    assert!(moved.consumed);
    let esc_key = KeyPress {
        keysym: ctk::text_edit::KEYSYM_ESCAPE,
        utf8: String::new(),
        modifiers: KeyModifiers::default(),
    };
    let esc = host.key_event(&esc_key, 3_000_000);
    assert!(esc.consumed && esc.popup_changed);
    assert!(host.active_menu_popup().is_none());
    assert_eq!(host.focused_a11y_node(), Some(crate::a11y::LAYER_BLEND_NODE_ID));
    assert!(esc.ui_actions().next().is_none(), "Escape on blend menu must not emit a restore write");

    let space_key = KeyPress {
        keysym: ctk::text_edit::KEYSYM_SPACE,
        utf8: " ".to_owned(),
        modifiers: KeyModifiers::default(),
    };
    assert!(host.control_takes_key(&space_key), "focused blend button must own Space");
    let kb_open = host.key_event(&space_key, 4_000_000);
    assert!(kb_open.consumed && kb_open.popup_changed);
    assert!(host.active_menu_popup().is_some());
    let _ = host.key_event(&down_key, 5_000_000);
    let enter_key = KeyPress {
        keysym: ctk::text_edit::KEYSYM_RETURN,
        utf8: String::new(),
        modifiers: KeyModifiers::default(),
    };
    let commit = host.key_event(&enter_key, 6_000_000);
    assert!(commit.consumed && commit.popup_changed);
    assert!(host.active_menu_popup().is_none());
    assert!(commit.ui_actions().next().is_some());

    let a11y_open = host.apply_accessibility_action(
        accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: crate::a11y::LAYER_BLEND_NODE_ID,
            data: None,
        },
        7_000_000,
    );
    assert!(a11y_open.popup_changed);
    assert!(host.active_menu_popup().is_some());

    let _ = session.dispatch(UiAction::Layer { action: LayerAction::DeleteSelected }).unwrap();
    let snap_deleted = snap_from(&mut session, Some(&snap0), 2);
    host.update_snapshot(snap_deleted, 8_000_000);
    assert!(host.active_menu_popup().is_none(), "deleted layer must close open blend menu");
}

#[test]
fn stationary_layer_name_double_click_updates_cursor_only_when_editor_is_presented() {
    use ctk_scene::CursorIcon;
    let viewport = [1600.0, 1000.0];
    for initially_selected in [true, false] {
        let mut session = test_session();
        session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let id = snap.document.layers.iter().find(|layer| layer.can_rename && layer.selected == initially_selected)
            .expect("renameable selected and unselected rows").id;
        let mut host = WorkspaceHost::new();
        host.set_canvas_cursor_hint(CursorIcon::Hidden);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 0);
        let mut frame = 1;
        host.record_submitted_scene(frame);
        host.ack_scene_presented(frame);
        let row = host.target_rect(TargetQuery::LayerRow(id)).unwrap();
        let pt = [row.x + row.width * 0.6, row.y + row.height * 0.5];
        let source = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let sample = Some((pt, source, ctk::KeyModifiers::default()));
        let _ = host.pointer_hover(Some(pt), 1_000_000);
        assert_eq!(host.desired_cursor(), CursorIcon::Default);
        let mut seq = 2;
        for (phase, time) in [(ContactPhase::Down, 10_000_000), (ContactPhase::Up, 20_000_000)] {
            let out = host.pointer_event(phase, PointerButton::Primary, pt, viewport, time);
            for action in out.into_ui_actions() { session.dispatch(action).unwrap(); seq += 1; }
            snap = snap_from(&mut session, Some(&snap), seq);
            host.update_snapshot(snap.clone(), time);
            let _ = host.build_scene(viewport, 1.0, Some(true), time);
            frame += 1; host.record_submitted_scene(frame); host.ack_scene_presented(frame);
            host.presented_hover(sample, time);
        }
        assert!(snap.document.layers.iter().any(|layer| layer.id == id && layer.selected));
        let second = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pt, viewport, 80_000_000);
        assert!(second.ui_actions().any(|action| matches!(action,
            UiAction::Layer { action: LayerAction::BeginRename { id: target } } if *target == id)));
        for action in second.into_ui_actions() { session.dispatch(action).unwrap(); seq += 1; }
        snap = snap_from(&mut session, Some(&snap), seq);
        host.update_snapshot(snap.clone(), 81_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 81_000_000);
        frame += 1; host.record_submitted_scene(frame);
        assert_eq!(host.target_rect(TargetQuery::LayerRenameInput), None);
        assert_eq!(host.target_rect(TargetQuery::LayerRow(id)), Some(row));
        assert_eq!(host.desired_cursor(), CursorIcon::Default, "unpresented editor must not change cursor");
        host.ack_scene_presented(frame);
        let editor = host.target_rect(TargetQuery::LayerRenameInput).unwrap();
        assert!(editor.contains(pt));
        host.presented_hover(sample, 81_000_000);
        assert_eq!(host.desired_cursor(), CursorIcon::Text, "no pointer motion after the editor replaces the row");
        let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, pt, viewport, 82_000_000);

        let cancelled = host.key_event(&KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default(),
        }, 90_000_000);
        for action in cancelled.into_ui_actions() { session.dispatch(action).unwrap(); seq += 1; }
        snap = snap_from(&mut session, Some(&snap), seq);
        host.update_snapshot(snap, 91_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 91_000_000);
        frame += 1; host.record_submitted_scene(frame);
        assert_eq!(host.target_rect(TargetQuery::LayerRenameInput), Some(editor));
        host.ack_scene_presented(frame);
        assert_eq!(host.target_rect(TargetQuery::LayerRenameInput), None);
        host.presented_hover(sample, 91_000_000);
        assert_eq!(host.desired_cursor(), CursorIcon::Default);
    }
}

#[test]
fn stationary_tooltip_follows_only_presented_layout_without_rearming() {
    let mut session = test_session();
    let viewport = [1600., 1000.];
    let mut host = WorkspaceHost::new();
    host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
    host.build_scene(viewport, 1., Some(true), 0);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let query = TargetQuery::WindowControl(ctk::WindowControlButton::Close);
    let rect = host.target_rect(query).unwrap();
    let point = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
    let source = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let sample = Some((point, source, ctk::KeyModifiers::default()));
    host.pointer_hover(Some(point), 1_000_000);
    let due = host.next_timer_ns().unwrap();
    assert!(host.tick_timers(due).popup_changed);
    let tip = host.active_tooltip_popup().unwrap();
    let (id, anchor) = (tip.id, tip.anchor_rect);
    host.build_scene([1605., 1000.], 1., Some(true), due + 1);
    host.record_submitted_scene(2);
    assert_eq!(host.target_rect(query), Some(rect));
    host.presented_hover(sample, due + 2);
    assert_eq!(host.active_tooltip_popup().map(|tip| (tip.id, tip.anchor_rect)), Some((id, anchor)));
    host.ack_scene_presented(2);
    let new_rect = host.target_rect(query).unwrap();
    assert_ne!(rect, new_rect);
    assert!(new_rect.contains(point));
    let updated = host.presented_hover(sample, due + 3);
    assert!(updated.popup_changed);
    assert_eq!(host.active_tooltip_popup().map(|tip| (tip.id, tip.anchor_rect)), Some((id, new_rect)));
    assert!(host.next_timer_ns().is_none());
    assert!(!host.presented_hover(sample, due + 4).popup_changed);
}

#[test]
fn inline_rename_ime_preedit_owns_first_escape_and_outside_click_commits_via_focus_lost() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let layer_id = session.state().layers[0].id;
    let row = host.target_rect(TargetQuery::LayerRow(layer_id)).expect("layer row");
    let pt = [row.x + row.width * 0.6, row.y + row.height * 0.5];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pt, viewport, 1_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, pt, viewport, 2_000_000);
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pt, viewport, 10_000_000);
    assert!(host.layer_rename_text().is_some());

    let _ = host.ime_event(
        &ImeEvent {
            delete_before: 0,
            delete_after: 0,
            commit: None,
            preedit: Some("か".into()),
            preedit_cursor: Some((0, 3)),
        },
        11_000_000,
    );
    let esc = KeyPress {
        keysym: ctk::text_edit::KEYSYM_ESCAPE,
        utf8: String::new(),
        modifiers: KeyModifiers::default(),
    };
    let esc1 = host.key_event(&esc, 12_000_000);
    assert!(esc1.consumed);
    assert!(host.layer_rename_text().is_some(), "first Escape must clear IME preedit without closing rename");

    let esc2 = host.key_event(&esc, 13_000_000);
    assert!(esc2.consumed);
    assert!(host.layer_rename_text().is_none(), "second Escape must cancel inline rename");

    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pt, viewport, 500_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, pt, viewport, 501_000_000);
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, pt, viewport, 510_000_000);
    assert!(host.layer_rename_text().is_some());
    assert!(host.ime_event(&ImeEvent { commit: Some("Sketch".into()), ..Default::default() }, 510_000_001).consumed);

    let outside = host.pointer_event(
        ContactPhase::Down,
        PointerButton::Primary,
        [500.0, 500.0],
        viewport,
        520_000_000,
    );
    assert!(host.layer_rename_text().is_none());
    assert!(outside.ui_actions().any(|a| matches!(
        a,
        UiAction::Layer { action: LayerAction::Rename { id, name } } if *id == layer_id && name == "Sketch"
    )));
}

#[test]
fn inline_rename_field_places_caret_drags_a_selection_types_and_submits() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let layer = session.state().layers[0].clone();
    let row = host.target_rect(TargetQuery::LayerRow(layer.id)).expect("layer row");
    let title = [row.x + row.width * 0.6, row.y + row.height * 0.5];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, title, viewport, 1_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, title, viewport, 2_000_000);
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, title, viewport, 10_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, title, viewport, 11_000_000);
    assert_eq!(host.layer_rename_text().as_deref(), Some(layer.label.as_str()));
    let _ = host.build_scene(viewport, 1.0, Some(true), 12_000_000);
    let field = host.target_rect(TargetQuery::LayerRenameInput).expect("rename field");
    let (start, end) = ([field.x + 1.0, field.y + field.height * 0.5], [field.max_x() - 1.0, field.y + field.height * 0.5]);
    let type_text = |host: &mut WorkspaceHost, text: &str, at: u64| for (i, ch) in text.chars().enumerate() {
        let key = KeyPress { keysym: ch as u32, utf8: ch.to_string(), modifiers: KeyModifiers::default() };
        assert!(host.key_event(&key, at + i as u64).consumed);
    };

    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, viewport, 1_000_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, start, viewport, 1_001_000_000);
    type_text(&mut host, "Blue ", 1_002_000_000);
    assert_eq!(host.layer_rename_text().unwrap(), format!("Blue {}", layer.label), "a press places the caret before the text");
    let ime = host.ime_state().cursor_rect;
    let caret_x = ime.x + ime.width * 0.5;
    assert!(caret_x > start[0] && caret_x < end[0]);

    let _ = host.build_scene(viewport, 1.0, Some(true), 1_500_000_000);
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, end, viewport, 2_000_000_000);
    let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [caret_x, end[1]], viewport, 2_001_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, [caret_x, end[1]], viewport, 2_002_000_000);
    type_text(&mut host, "Sky", 2_003_000_000);
    assert_eq!(host.layer_rename_text().as_deref(), Some("Blue Sky"), "the drag selects the original name for replacement");

    let enter = KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() };
    let submitted = host.key_event(&enter, 3_000_000_000);
    assert!(host.layer_rename_text().is_none());
    assert!(submitted.ui_actions().any(|a| matches!(a,
        UiAction::Layer { action: LayerAction::Rename { id, name } } if *id == layer.id && name == "Blue Sky")));
}

#[test]
fn cursor_resolution_tracks_buttons_sliders_dividers_grips_and_hidden_canvas() {
    use ctk_scene::CursorIcon;
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.set_canvas_cursor_hint(CursorIcon::Hidden);
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let _ = host.pointer_hover(Some([600.0, 500.0]), 1_000_000);
    assert_eq!(host.desired_cursor(), CursorIcon::Hidden);

    let blend = host.target_rect(TargetQuery::LayerBlend).expect("layer blend");
    let _ = host.pointer_hover(Some([blend.x + blend.width * 0.5, blend.y + blend.height * 0.5]), 2_000_000);
    assert_eq!(host.desired_cursor(), CursorIcon::Default);

    let slider = host.target_rect(TargetQuery::LayerOpacitySlider).expect("layer opacity slider");
    let _ = host.pointer_hover(Some([slider.x + slider.width * 0.5, slider.y + slider.height * 0.5]), 3_000_000);
    assert_eq!(host.desired_cursor(), CursorIcon::Default);

    let edge = host.target_rect(TargetQuery::RightColumnEdge).expect("right column divider");
    let model = host.resolved_layout().expect("resolved layout");
    assert!(model.dividers.iter().any(|divider| layer_ui_kit::bounds_to_rect(divider.bounds) == edge));
    let tree = host.build_accessibility_tree();
    assert!(tree.nodes.iter().any(|(_, n)| n.role() == accesskit::Role::Splitter
        && n.bounds() == Some(ctk::a11y::ak_rect(edge))));
    let _ = host.pointer_hover(Some([edge.x + edge.width * 0.5, edge.y + edge.height * 0.5]), 4_000_000);
    assert_eq!(host.desired_cursor(), CursorIcon::ColResize);

    let grip = host.target_rect(TargetQuery::GroupGrip(Panel::Layers)).expect("layers grip");
    assert_eq!([grip.width, grip.height], [layer_ui::PANEL_CONTROL_METRICS.tab_grip_width, layer_ui::PANEL_CONTROL_METRICS.tab_grip_height]);
    let _ = host.pointer_hover(Some([grip.x + grip.width * 0.5, grip.y + grip.height * 0.5]), 5_000_000);
    assert_eq!(host.desired_cursor(), CursorIcon::Grab);

    assert!(host.open_menu_popup(layer_ui::ApplicationMenu::File, grip, 6_000_000));
    assert_eq!(host.desired_cursor(), CursorIcon::Grab, "opening a menu leaves the pointer on its opener");
    let row = host.active_menu_popup().unwrap().items.iter().find(|i| i.is_interactive()).unwrap().rect;
    host.popup_pointer_motion(host.menu_row_center(row));
    assert_eq!(host.desired_cursor(), CursorIcon::Default);
    host.pointer_hover(Some([edge.x + edge.width * 0.5, edge.y + edge.height * 0.5]), 7_000_000);
    assert_eq!(host.desired_cursor(), CursorIcon::Default, "a grabbing menu keeps the arrow on the main surface, as GTK does");
    assert!(host.close_menu_popup());
    host.pointer_hover(Some([edge.x + edge.width * 0.5, edge.y + edge.height * 0.5]), 8_000_000);
    assert_eq!(host.desired_cursor(), CursorIcon::ColResize, "the divider cursor returns once the menu closes");
}

#[test]
fn unmount_of_dragged_bubble_clears_capture_drag_cursor_and_transform() {
    use ctk::{MouseButton, PointerEvent, PointerPhase};
    use ctk_scene::CursorIcon;

    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let base_snap = apply_host_measurements(&mut session, viewport, 1.0, 1);

    let grab = BubbleGrab::Variant {
        variant: ToolVariant::BrushPreset { id: 1 },
    };
    for (phase, pos) in [
        (ContactPhase::Down, [120.0, 200.0]),
        (ContactPhase::Move, [400.0, 300.0]),
        (ContactPhase::Up, [400.0, 300.0]),
    ] {
        let _ = session.dispatch(UiAction::Bubble {
            action: BubbleAction::Drag { grab, phase, position: pos, viewport, velocity: None },
        });
    }
    let with_bubble = snap_from(&mut session, None, 2);
    let bubble_id = with_bubble.bubbles[0].view.id;

    let mut host = WorkspaceHost::new();
    host.set_canvas_cursor_hint(CursorIcon::Hidden);
    host.update_snapshot(with_bubble, 10_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 10_000_000);
    let b_rect = host.target_arr(TargetQuery::Bubble(bubble_id)).unwrap();
    let bc = [b_rect[0] + b_rect[2] * 0.5, b_rect[1] + b_rect[3] * 0.5];

    for (source, expected) in [(ctk::PointerSource::Pen { tool_id: 8 }, CursorIcon::Hidden),
        (ctk::PointerSource::Mouse { button: MouseButton::Primary }, CursorIcon::Default)] {
        host.pointer_hover_with(Some(bc), Some(source), Default::default(), 19_000_000);
        assert_eq!(host.desired_cursor(), expected, "{source:?} over the same bubble");
    }

    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, viewport, 20_000_000);
    let _ = host.pointer_event(
        ContactPhase::Move,
        PointerButton::Primary,
        [bc[0] + 45.0, bc[1] + 25.0],
        viewport,
        30_000_000,
    );
    assert!(host.has_pointer_capture());
    assert!(host.has_active_drag());
    let moving = host.build_scene(viewport, 1.0, Some(true), 30_000_000);
    assert!(moving.animating);

    let chord = host.dispatch_pointer(PointerEvent::mouse(
        MouseButton::Middle,
        PointerPhase::Up,
        [bc[0] + 45.0, bc[1] + 25.0],
        viewport,
        35_000_000,
    ));
    assert!(!chord.consumed);
    assert!(host.has_pointer_capture());
    assert!(host.has_active_drag());

    host.update_snapshot(base_snap, 40_000_000);
    let rebuilt = host.build_scene(viewport, 1.0, Some(true), 40_000_000);
    assert!(!host.has_pointer_capture());
    assert!(!host.has_active_drag());
    assert_eq!(host.desired_cursor(), CursorIcon::Hidden);
    assert!(host.target_rect(TargetQuery::Bubble(bubble_id)).is_none());
    assert!(rebuilt.actions.iter().any(|a| matches!(
        a,
        UiAction::Bubble {
            action: BubbleAction::Drag {
                grab: BubbleGrab::Bubble { id },
                phase: ContactPhase::Cancel,
                ..
            }
        } if *id == bubble_id
    )));
}

#[test]
fn layer_row_long_press_secondary_click_and_hover_propagate_modality() {
    use ctk::{KeyModifiers, LONG_PRESS_NS, PointerSource, SecondaryClickEvent};

    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let layer_id = snap.document.layers[0].id;

    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap.clone(), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let row = host.target_rect(TargetQuery::LayerRow(layer_id)).expect("layer row");
    let pt = [row.x + row.width * 0.5, row.y + row.height * 0.5];

    let pen_mods = KeyModifiers { alt: true, ..KeyModifiers::default() };
    let _ = host.pointer_hover_with(
        Some(pt),
        Some(PointerSource::Pen { tool_id: 42 }),
        pen_mods,
        1_000_000,
    );
    assert_eq!(host.retained_hover(), Some((pt, Some(PointerSource::Pen { tool_id: 42 }), pen_mods)));

    let _ = host.pen_event_with_tool(42, ContactPhase::Down, pt, viewport, 10_000_000);
    assert!(host.has_pointer_capture());
    assert!(host.has_active_drag());
    let due = host.next_timer_ns().expect("pen hold must arm long-press timer");
    assert_eq!(due, 10_000_000 + LONG_PRESS_NS);

    let lp_out = host.tick_timers(due);
    assert!(host.active_menu_popup().is_none());
    let request = lp_out.into_ui_actions().find(|a| matches!(a, UiAction::LayerContextMenu { target, .. } if target.layer == layer_id)).expect("long-press row request");
    let seq = host.next_action_seq();
    let change = session.dispatch(request).unwrap();
    let snap = Arc::new(snap.publish_session(&mut session, change, seq));
    host.update_snapshot(snap.clone(), due);
    assert!(host.active_menu_popup().is_some());
    assert!(!host.has_pointer_capture());
    assert!(!host.has_active_drag());

    let _ = host.pen_event_with_tool(42, ContactPhase::Up, pt, viewport, due + 5_000_000);
    assert!(host.close_menu_popup());

    let sec = host.secondary_click_for_scene(SecondaryClickEvent {
        source: PointerSource::Mouse { button: ctk::MouseButton::Secondary },
        pos: pt,
        modifiers: KeyModifiers { shift: true, ..KeyModifiers::default() },
        now_ns: due + 20_000_000,
    }, 0, None);
    assert!(host.active_menu_popup().is_none());
    let request = sec.into_ui_actions().find(|a| matches!(a, UiAction::LayerContextMenu { target, .. } if target.layer == layer_id)).expect("secondary-click row request");
    let seq = host.next_action_seq();
    let change = session.dispatch(request).unwrap();
    let snap = Arc::new(snap.publish_session(&mut session, change, seq));
    host.update_snapshot(snap, due + 20_000_000);
    assert!(host.active_menu_popup().is_some());
}

#[test]
fn blend_escape_preserves_external_edit_and_invalidates_on_editing_switch_or_disabled() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let snap0 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let layer_a = snap0.document.layer_tools.editing_layer.as_ref().unwrap().id;
    let layer_b = snap0.document.layers.iter().find(|l| l.id != layer_a).unwrap().id;

    let mut host = WorkspaceHost::new();
    host.update_snapshot(Arc::clone(&snap0), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let blend_rect = host.target_rect(TargetQuery::LayerBlend).expect("layer blend");
    let bc = [blend_rect.x + blend_rect.width * 0.5, blend_rect.y + blend_rect.height * 0.5];

    let pressed = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, viewport, 1_000_000);
    assert!(pressed.consumed && !pressed.popup_changed && host.active_menu_popup().is_none());
    let opened = host.pointer_event(ContactPhase::Up, PointerButton::Primary, bc, viewport, 1_500_000);
    assert!(opened.popup_changed && host.active_menu_popup().is_some());

    let multiply_val = snap0
        .document
        .layer_tools
        .blend_menu
        .as_ref()
        .unwrap()
        .sections
        .iter()
        .flatten()
        .find_map(|item| match &item.action {
            Some(UiAction::Layer { action: LayerAction::Blend { value, .. } })
                if item.label.eq_ignore_ascii_case("Multiply") =>
            {
                Some(*value)
            }
            _ => None,
        })
        .expect("Multiply blend item");

    let _ = session
        .dispatch(UiAction::Layer {
            action: LayerAction::Blend { id: layer_a, value: multiply_val },
        })
        .unwrap();
    let snap_ext = snap_from(&mut session, Some(&snap0), 2);
    assert_eq!(
        snap_ext.document.layers.iter().find(|l| l.id == layer_a).unwrap().blend,
        multiply_val
    );
    host.update_snapshot(Arc::clone(&snap_ext), 2_000_000);
    assert!(host.active_menu_popup().is_some());

    let esc = host.key_event(
        &KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE,
            utf8: String::new(),
            modifiers: KeyModifiers::default(),
        },
        3_000_000,
    );
    assert!(esc.consumed && esc.popup_changed);
    assert!(host.active_menu_popup().is_none());
    assert!(esc.ui_actions().next().is_none(), "Escape must never overwrite external blend edit");
    assert_eq!(
        session.state().layers.iter().find(|l| l.id == layer_a).unwrap().blend,
        multiply_val
    );

    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, viewport, 4_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, bc, viewport, 4_500_000);
    assert!(host.active_menu_popup().is_some());

    let _ = session
        .dispatch(UiAction::Layer {
            action: LayerAction::Select { id: layer_b, mask: false },
        })
        .unwrap();
    let snap_b = snap_from(&mut session, Some(&snap_ext), 3);
    assert!(snap_b.document.layers.iter().any(|l| l.id == layer_a));
    assert_eq!(snap_b.document.layer_tools.editing_layer.as_ref().unwrap().id, layer_b);
    host.update_snapshot(Arc::clone(&snap_b), 5_000_000);
    assert!(host.active_menu_popup().is_none(), "switching editing layer A->B must close menu");

    let enter = host.key_event(
        &KeyPress {
            keysym: ctk::text_edit::KEYSYM_RETURN,
            utf8: String::new(),
            modifiers: KeyModifiers::default(),
        },
        6_000_000,
    );
    assert!(enter.ui_actions().next().is_none());

    let mut disabled_snap = (*snap_b).clone();
    let mut doc = (*disabled_snap.document).clone();
    doc.layer_tools.controls.blend = false;
    disabled_snap.document = Arc::new(doc);
    host.set_focused_a11y_node_keyboard(Some(crate::a11y::LAYER_BLEND_NODE_ID));
    host.update_snapshot(Arc::new(disabled_snap), 7_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 7_000_000);
    let kb_disabled = host.key_event(
        &KeyPress {
            keysym: ctk::text_edit::KEYSYM_SPACE,
            utf8: " ".into(),
            modifiers: KeyModifiers::default(),
        },
        8_000_000,
    );
    assert!(host.active_menu_popup().is_none() && kb_disabled.ui_actions().next().is_none());
    let at_disabled = host.apply_accessibility_action(
        accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: crate::a11y::LAYER_BLEND_NODE_ID,
            data: None,
        },
        9_000_000,
    );
    assert!(host.active_menu_popup().is_none() && at_disabled.ui_actions().next().is_none());
}

#[test]
fn focus_tab_at_off_rename_blur_preedit_escape_tab_switch_and_update_order() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let snap0 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let layer_id = snap0.document.layers[0].id;
    let layers_group = snap0
        .layout
        .workspace
        .layout
        .panel_group(Panel::Layers)
        .expect("layers group");

    let mut host = WorkspaceHost::new();
    host.set_reduced_motion(true);
    host.set_accessibility_active(false);
    host.update_snapshot(Arc::clone(&snap0), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000);

    let tab_key = KeyPress {
        keysym: ctk::text_edit::KEYSYM_TAB,
        utf8: String::new(),
        modifiers: KeyModifiers::default(),
    };
    let _ = host.focus_canvas(1_500_000);
    let canvas_tab = host.key_event(&tab_key, 1_600_000);
    assert!(!canvas_tab.consumed, "Tab with canvas focus belongs to the shortcut map");
    assert_eq!(host.focused_a11y_node(), Some(crate::a11y::DRAWING_CANVAS_NODE_ID));
    let first_control = host.focus_entries()[0].node;
    let _ = host.apply_accessibility_action(accesskit::ActionRequest {
        action: accesskit::Action::Focus, target_tree: accesskit::TreeId::ROOT, target_node: first_control, data: None,
    }, 2_000_000);
    let mut current = host.build_scene(viewport, 1.0, Some(true), 2_000_000);
    let close = host.target_rect(TargetQuery::WindowControl(ctk::WindowControlButton::Close)).expect("window close");
    let close_center = ctk_scene::Rect::new(close.x + close.width * 0.5, close.y + close.height * 0.5, 0., 0.);
    let mut saw_close_focus = false;
    let first = host.focused_a11y_node().expect("a focused control starts traversal");
    let mut seen = std::collections::HashSet::from([first]);
    let mut saw_header_exit = false;
    let mut saw_layers_tab = false;
    let mut time = 3_000_000;
    loop {
        let prev = host.focused_a11y_node().expect("Tab retains focus");
        let entries = host.focus_entries();
        let index = entries.iter().position(|entry| entry.node == prev).expect("focused node in traversal order");
        let expected = entries[(index + 1) % entries.len()].node;
        if prev == crate::a11y::WINDOW_CLOSE_NODE_ID {
            saw_close_focus = true;
            assert!(find_focus_ring_around(&current.scene, close_center).is_some(), "keyboard-focused window close must paint a visible ring");
        }
        let prev_owner = host.focused_render_owner();
        let prev_header_rev = host.header_revision();
        let prev_group_rev = host.group_revision(layers_group).unwrap();
        let out = host.key_event(&tab_key, time);
        assert!(out.consumed && out.needs_rebuild);
        current = host.build_scene(viewport, 1.0, Some(true), time);
        if prev == crate::a11y::WINDOW_CLOSE_NODE_ID {
            assert!(find_focus_ring_around(&current.scene, close_center).is_none(), "departed window focus must retire its ring");
        }
        time += 1;
        let next = host.focused_a11y_node().expect("Tab selects a registered node");
        assert_eq!(next, expected, "Tab must follow the declared focus order");
        if prev_owner == Some(crate::hit::ComponentKey::Header)
            && host.focused_render_owner() != prev_owner
        {
            saw_header_exit = true;
            assert!(host.header_revision() > prev_header_rev,
                "previous painted owner must invalidate on Tab with AT off");
        }
        if next == crate::a11y::LAYER_BLEND_NODE_ID {
            saw_layers_tab = true;
            assert_eq!(host.focused_render_owner(), Some(crate::hit::ComponentKey::Group(layers_group)));
            assert!(host.group_revision(layers_group).unwrap() > prev_group_rev,
                "new painted owner must invalidate on Tab with AT off");
            break;
        }
        if !seen.insert(next) { break; }
    }
    assert!(saw_layers_tab, "Tab must reach LAYER_BLEND_NODE_ID before repeating a node with AT off");
    assert!(saw_header_exit, "Tab must leave and invalidate the painted header on its way to Layers");
    assert!(saw_close_focus, "Tab must reach the actual mounted window close control");

    let row_r = host.target_rect(TargetQuery::LayerRow(layer_id)).expect("layer row");
    let row_pt = [row_r.x + row_r.width * 0.5, row_r.y + row_r.height * 0.5];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, row_pt, viewport, 50_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, row_pt, viewport, 55_000_000);
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, row_pt, viewport, 60_000_000);
    assert!(host.layer_rename_text().is_some());
    assert!(host.ime_event(&ImeEvent { commit: Some("Ink".into()), ..Default::default() }, 60_000_001).consumed);
    let _ = host.build_scene(viewport, 1.0, Some(true), 61_000_000);

    let at_focus = host.apply_accessibility_action(
        accesskit::ActionRequest {
            action: accesskit::Action::Focus,
            target_tree: accesskit::TreeId::ROOT,
            target_node: crate::a11y::LAYER_BLEND_NODE_ID,
            data: None,
        },
        62_000_000,
    );
    assert_eq!(host.focused_a11y_node(), Some(crate::a11y::LAYER_BLEND_NODE_ID));
    assert!(host.layer_rename_text().is_none(), "AT Focus away must commit and end inline rename");
    assert!(at_focus.ui_actions().any(|a| matches!(
        a,
        UiAction::Layer { action: LayerAction::Rename { id, name } } if *id == layer_id && name == "Ink"
    )));

    let post_key = host.key_event(
        &KeyPress {
            keysym: b'x' as u32,
            utf8: "x".into(),
            modifiers: KeyModifiers::default(),
        },
        63_000_000,
    );
    assert!(!post_key.consumed && post_key.ui_actions().next().is_none());
    let post_ime = host.ime_event(
        &ctk::ImeEvent { commit: Some("EXTRA".into()), ..Default::default() },
        64_000_000,
    );
    assert!(!post_ime.consumed && post_ime.ui_actions().next().is_none());
    let _ = host.build_scene(viewport, 1.0, Some(true), 65_000_000);

    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, row_pt, viewport, 500_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, row_pt, viewport, 505_000_000);
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, row_pt, viewport, 510_000_000);
    assert!(host.layer_rename_text().is_some());
    let _ = host.ime_event(
        &ctk::ImeEvent {
            preedit: Some("ka".into()),
            preedit_cursor: Some((2, 2)),
            ..Default::default()
        },
        515_000_000,
    );
    assert!(host.open_menu_popup(
        layer_ui::ApplicationMenu::File,
        ctk_scene::Rect::new(10.0, 10.0, 60.0, 24.0),
        520_000_000,
    ));
    let esc_key = KeyPress {
        keysym: ctk::text_edit::KEYSYM_ESCAPE,
        utf8: String::new(),
        modifiers: KeyModifiers::default(),
    };
    let esc1 = host.key_event(&esc_key, 525_000_000);
    assert!(esc1.consumed);
    assert!(host.active_menu_popup().is_some(), "first Escape must cancel IME preedit before popup");
    let esc2 = host.key_event(&esc_key, 530_000_000);
    assert!(esc2.consumed && esc2.popup_changed);
    assert!(host.active_menu_popup().is_none(), "second Escape must dismiss popup");

    let blend_rect = host.target_rect(TargetQuery::LayerBlend).expect("layer blend");
    let bc = [blend_rect.x + blend_rect.width * 0.5, blend_rect.y + blend_rect.height * 0.5];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, viewport, 600_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, bc, viewport, 601_000_000);
    assert!(host.active_menu_popup().is_some());
    let other_panel = snap0
        .layout
        .workspace
        .layout
        .group_panels(layers_group)
        .ok()
        .and_then(|panels| panels.iter().copied().find(|&p| p != Panel::Layers));
    if let Some(other) = other_panel {
        let _ = session.dispatch(UiAction::SelectPanelTab { group: layers_group, panel: other });
        let snap_tab = snap_from(&mut session, Some(&snap0), 5);
        host.update_snapshot(snap_tab, 605_000_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 605_000_000);
        assert!(host.active_menu_popup().is_none(), "switching opener tab must close blend menu");
        assert_ne!(host.focused_a11y_node(), Some(crate::a11y::LAYER_BLEND_NODE_ID));
    }

    let file_anchor = host.target_rect(TargetQuery::Menu(layer_ui::ApplicationMenu::File)).unwrap();
    assert!(host.open_menu_popup(layer_ui::ApplicationMenu::File, file_anchor, 700_000_000));
    assert!(host.key_event(&esc_key, 701_000_000).popup_changed);
    assert!(host.active_menu_popup().is_none());
    assert!(host.open_menu_popup(layer_ui::ApplicationMenu::File, file_anchor, 705_000_000));
    assert!(host.active_menu_popup().is_some());
}

#[test]
fn touch_scroll_drag_and_fling_keep_compositor_direct_without_per_move_rebuilds() {
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Customize {
        action: CustomizationAction::SetPanelVisible { panel: Panel::Brushes, visible: true },
    });
    if let Some(group) = session.state().workspace.layout.panel_group(Panel::Brushes) {
        let _ = session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Brushes });
    }
    let viewport = [1100.0, 760.0];
    let snap = snap_from(&mut session, None, 1);
    let mut host = WorkspaceHost::with_platform(Platform::Android);
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let list = host.target_rect(TargetQuery::BrushesList).expect("brushes list");
    let lx = list.x + list.width * 0.5;
    let start_y = list.y + list.height * 0.75;
    let down = host.touch_event(1, ContactPhase::Down, [lx, start_y], viewport, 10_000_000);
    assert!(down.consumed);
    assert!(!down.needs_rebuild, "touch down on scrollable list must not rebuild scene");
    assert!(host.has_active_drag());

    let mut sub_threshold_moves = 0usize;
    let mut rebuilds_during_drag = 0usize;
    let steps = 30usize;
    let total_dy = 96.0_f32;
    for i in 1..=steps {
        let dy = total_dy * (i as f32 / steps as f32);
        let t = 10_000_000 + i as u64 * 4_000_000;
        let out = host.touch_event(1, ContactPhase::Move, [lx, start_y - dy], viewport, t);
        assert!(out.consumed);
        assert!(host.has_active_drag());
        if out.needs_rebuild {
            rebuilds_during_drag += 1;
            let _ = host.build_scene(viewport, 1.0, Some(true), t);
        } else if dy >= host.gesture_policy().slop {
            sub_threshold_moves += 1;
        }
    }
    assert!(sub_threshold_moves >= 20, "expected mostly zero-rebuild direct moves, got {sub_threshold_moves}");
    assert!(rebuilds_during_drag <= 3, "expected at most 3 threshold rebuilds, got {rebuilds_during_drag}");

    let up_t = 10_000_000 + (steps as u64 + 1) * 4_000_000;
    let up = host.touch_event(1, ContactPhase::Up, [lx, start_y - total_dy], viewport, up_t);
    assert!(up.consumed);
    let fling = up
        .ops.into_iter()
        .find_map(|op| match op { AppOutputOp::Effect(Effect::StartFling(f)) => Some(f), _ => None })
        .expect("touch swipe must start compositor fling");
    let _ = host.build_scene(viewport, 1.0, Some(true), up_t);

    let base_offset = fling.offset_y;
    for tick in 1..=10 {
        let next_y = (base_offset + tick as f32 * 3.0).min(fling.max_scroll_y);
        assert!(
            !host.sync_scroll_offset(fling.key, next_y),
            "sub-threshold fling sync tick {tick} must not request UI rebuild"
        );
    }
}

#[test]
fn slider_move_without_value_change_triggers_zero_rebuilds() {
    let mut session = test_session();
    let layers_group = session.state().workspace.layout.panel_group(Panel::Layers).expect("layers group");
    let _ = session.dispatch(UiAction::SelectPanelTab { group: layers_group, panel: Panel::Layers });
    let viewport = [1280.0, 860.0];
    let snap = snap_from(&mut session, None, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let slider = host.target_rect(TargetQuery::LayerOpacitySlider).expect("layer opacity slider");
    let mid = [slider.x + slider.width * 0.5, slider.y + slider.height * 0.5];
    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, mid, viewport, 10_000_000);
    assert!(down.consumed && down.needs_rebuild);

    let noop_move =
        host.pointer_event(ContactPhase::Move, PointerButton::Primary, mid, viewport, 14_000_000);
    assert!(noop_move.consumed);
    assert!(!noop_move.needs_rebuild, "duplicate slider move at same position must not rebuild");
    assert!(noop_move.ui_actions().next().is_none());

    let shifted = [slider.x + slider.width * 0.25, slider.y + slider.height * 0.5];
    let moved = host.pointer_event(ContactPhase::Move, PointerButton::Primary, shifted, viewport, 18_000_000);
    assert!(moved.consumed && moved.needs_rebuild && moved.ui_actions().next().is_some());

    let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, shifted, viewport, 22_000_000);
    assert!(up.consumed && up.needs_rebuild && up.ui_actions().next().is_some());
}

#[test]
fn menu_bar_pointer_follows_each_opener_without_shifting_menu_rows() {
    let mut h = A11yHarness::windows();
    for opener in ["application-menu-file", "application-menu-edit"] {
        let node = h.tree().req(opener).0;
        assert!(h.click(node).popup_changed);
        let menu = h.host.active_menu_popup().unwrap();
        let body = menu.placed_rect(ctk_scene::Rect::new(0., 0., h.viewport[0], h.viewport[1]));
        let anchor = menu.anchor_rect;
        let item = menu.items.iter().find(|i| i.enabled && i.action.is_some() && i.submenu.is_empty()).unwrap();
        let row = item.rect;
        let action = item.action.clone().unwrap();
        let popup = h.host.popup_surface(ctk::PopupSlot::Menu, None, 1.).unwrap();
        let [sx, sy] = popup.placed_origin.unwrap();
        assert!(sy <= body.y - 12., "native surface must include the pointer above the menu body: surface={sy}, body={body:?}");
        let point = [anchor.x + anchor.width * 0.5 - sx, body.y - sy - 5.];
        let scene = h.host.popup_scene(ctk::PopupSlot::Menu, Some(false), 1.).unwrap();
        assert!(scene.display_list.commands.iter().any(|c| matches!(c,
            ctk_scene::DrawCmd::Popover { outline, .. } if outline.pointer.is_some_and(|p| p.bounds().contains(point))
        )), "the actual popup scene must point to {opener}");
        assert!(scene.hit_regions.opaque_at(point));
        let neighboring_opener = [point[0] + 35., point[1]];
        assert!(!scene.hit_regions.opaque_at(neighboring_opener), "the shadow must pass input to the neighboring opener");
        h.host.popup_pointer_motion(point);
        let result = h.host.popup_pointer_click([body.x - sx + row.x + 4., body.y - sy + row.max_y() - 1.]);
        assert!(result.ui_actions().any(|a| *a == action));
        assert!(h.host.active_menu_popup().is_none());
    }
}

#[test]
fn all_menu_bar_headings_mount_the_live_labels_shortcuts_and_enabled_commands() {
    let mut h = A11yHarness::windows();
    for key in layer_ui::ApplicationMenu::ALL {
        let model = h.session.application_menu(key);
        let rect = h.host.target_rect(TargetQuery::Menu(key)).unwrap();
        assert!(h.host.open_menu_popup(key, rect, 10));
        let menu = h.host.active_menu_popup().unwrap();
        let expected: Vec<_> = model.sections.iter().flatten().collect();
        assert_eq!(menu.items.len(), expected.len(), "{key:?}");
        for (row, item) in menu.items.iter().zip(expected) {
            assert_eq!(row.label, item.label);
            assert_eq!(row.enabled, item.enabled && !item.is_heading(), "{}", item.label);
            assert_eq!(row.selected.map(ctk::ChoiceIndicator::active), item.selected);
            assert_eq!(row.has_submenu, !item.sections.is_empty());
            let shortcut = item.bindings.first().map(|key| key.localized_label(Platform::Windows, h.session.localization()))
                .or_else(|| (!item.hint.is_empty()).then(|| item.hint.clone()));
            assert_eq!(row.shortcut, shortcut, "{}", item.label);
        }
        h.host.key_event(&KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE,
            utf8: String::new(), modifiers: KeyModifiers::default() }, 11);
    }
}

#[test]
fn menu_bar_arrows_switch_between_visible_headings_and_restore_focus() {
    let mut h = A11yHarness::windows();
    let node = h.tree().req("application-menu-file").0;
    let edit = h.tree().req("application-menu-edit").0;
    assert!(h.click(node).popup_changed);
    let key = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers::default() };
    assert!(h.host.key_event(&key(ctk::text_edit::KEYSYM_RIGHT), 2).popup_changed);
    assert!(matches!(&h.host.active_menu_popup().unwrap().kind,
        ctk::PopupKind::Menu { menu: crate::popup::AppPopupKey::Application(layer_ui::ApplicationMenu::Edit), .. }));
    assert!(h.host.key_event(&key(ctk::text_edit::KEYSYM_ESCAPE), 3).popup_changed);
    assert_eq!(h.host.focused_a11y_node(), Some(edit));
}

#[test]
fn short_menu_reveals_keyboard_and_accessibility_rows_without_changing_the_surface() {
    let mut h = A11yHarness::windows();
    h.viewport = [800.0, 260.0];
    let _ = h.host.build_scene(h.viewport, 1.0, Some(false), 1);
    assert!(h.host.open_menu_popup(layer_ui::ApplicationMenu::Edit, ctk_scene::Rect::new(80.0, 10.0, 45.0, 22.0), 2));
    let (generation, surface) = h.host.menu_placement().unwrap();
    let bounds = h.host.target_rect(TargetQuery::PopupMenu).unwrap();
    assert!(bounds.y >= 32.0 && bounds.max_y() <= h.viewport[1]);
    let tree = h.tree();
    let (menu_node, menu) = tree.0.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::Menu).unwrap();
    let menu_node = *menu_node;
    assert!(menu.scroll_y_max().unwrap() > 0.0);
    let first = menu.children().iter().copied().find(|id| tree.0.nodes.iter().any(|(node_id,n)| node_id==id && !n.is_disabled())).unwrap();
    let key = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers::default() };
    assert!(h.host.key_event(&key(ctk::text_edit::KEYSYM_PAGE_DOWN), 3).consumed);
    assert!(h.host.key_event(&key(ctk::text_edit::KEYSYM_END), 4).consumed);
    let tree = h.tree();
    let focus = tree.0.nodes.iter().find(|(id,_)| *id == tree.0.focus).unwrap().1.bounds().unwrap();
    assert!(focus.y0 >= bounds.y as f64 && focus.y1 <= bounds.max_y() as f64);
    assert!(tree.0.nodes.iter().find(|(id,_)| *id==menu_node).unwrap().1.scroll_y().unwrap() > 0.0);
    assert!(h.a11y(accesskit::Action::ScrollIntoView, first, None).consumed);
    let tree = h.tree();
    assert!(tree.0.nodes.iter().find(|(id,_)| *id==first).unwrap().1.bounds().unwrap().y0 >= bounds.y as f64);
    assert_eq!(h.host.menu_placement().unwrap().0, generation);
    assert_eq!(h.host.menu_placement().unwrap().1, surface);
    assert_eq!(h.host.target_rect(TargetQuery::PopupMenu), Some(bounds));
}

#[test]
fn desktop_menu_surface_cascades_flips_and_switches_to_back_pages() {
    use ctk_scene::Rect;
    let mut h = A11yHarness::windows();
    let anchor = Rect::new(1510.0, 32.0, 42.0, 24.0);
    assert!(h.host.open_menu_popup(layer_ui::ApplicationMenu::Image, anchor, 1));
    let (generation, root_surface) = h.host.menu_placement().unwrap();
    let root_bounds = h.host.target_rect(TargetQuery::PopupMenu).unwrap();
    let root = h.host.active_menu_popup().unwrap();
    let opener = root.items.iter().find(|i| i.has_submenu && i.enabled).unwrap();
    let index = opener.index;
    let label = opener.label.clone();
    let opener_rect = opener.rect.translate(root_bounds.x, root_bounds.y);
    let center = |r: Rect| [r.x + r.width / 2.0, r.y + r.height / 2.0];
    assert!(h.host.popup_pointer_motion(h.host.menu_row_center(opener.rect)));
    let (_, wide) = h.host.menu_placement().unwrap();
    assert!(wide.x < root_surface.x && wide.max_x() == root_surface.max_x());
    let child = h.host.active_menu_popup().unwrap();
    let first = child.items[0].label.clone();
    let child_id = child.id;
    let child_bounds = child.placed_rect(Rect::new(0.0, 0.0, h.viewport[0], h.viewport[1]));
    assert_eq!(child_bounds.max_x(), root_bounds.x);
    let scene = h.host.popup_scene(ctk::PopupSlot::Menu, Some(false), 1.0).unwrap();
    let labels: Vec<_> = scene.display_list.commands.iter().filter_map(|c| match c {
        ctk_scene::DrawCmd::TextRun(run) => Some(run.text.as_ref()),
        _ => None,
    }).collect();
    assert!(labels.contains(&label.as_str()) && labels.contains(&first.as_str()));

    let row = |tree: &accesskit::TreeUpdate, label: &str| tree.nodes.iter()
        .find(|(_, n)| n.role() == accesskit::Role::MenuItem && n.label() == Some(label))
        .map(|(id, n)| (*id, n.bounds().unwrap()));
    let tree = h.host.build_accessibility_tree();
    let (opener_id, bounds) = row(&tree, &label).unwrap();
    let old_leaf = row(&tree, &first).unwrap().0;
    h.viewport[1] -= 12.0;
    let _ = h.host.build_scene(h.viewport, 1.0, Some(false), 2);
    assert_eq!(row(&h.host.build_accessibility_tree(), &first).unwrap().0, old_leaf);
    assert_eq!(bounds, ctk::a11y::ak_rect(opener_rect));
    let at = center(opener_rect.translate(-wide.x, -wide.y));
    assert!(!h.host.popup_pointer_motion(at));
    assert_eq!(h.host.active_menu_popup().unwrap().id, child_id);
    assert!(h.a11y(accesskit::Action::Collapse, opener_id, None).popup_changed);
    assert_eq!(h.host.menu_placement().unwrap().0, generation);
    assert_eq!(h.host.active_menu_popup().unwrap().id, generation);
    assert!(h.a11y(accesskit::Action::Expand, opener_id, None).popup_changed);
    assert!(h.click(old_leaf).ops.is_empty());
    let tree = h.host.build_accessibility_tree();
    let leaf_id = row(&tree, &first).unwrap().0;
    assert_ne!(leaf_id, old_leaf);
    assert!(h.a11y(accesskit::Action::Focus, leaf_id, None).consumed);
    assert_eq!(h.host.build_accessibility_tree().focus, leaf_id);

    h.viewport = [270.0, 760.0];
    let _ = h.host.build_scene(h.viewport, 1.0, Some(true), 10);
    let tree = h.host.build_accessibility_tree();
    assert!(row(&tree, &label).is_none() && row(&tree, &first).is_some());
    let child = h.host.active_menu_popup().unwrap();
    assert!(h.host.menu_placement().unwrap().1.width <= h.viewport[0]);
    let back = child.items.last().unwrap();
    assert_eq!(back.icon.as_ref().map(|i| i.as_str()), Some("go-previous-symbolic"));
    let pt = h.host.menu_row_center(back.rect);
    assert!(h.host.popup_pointer_click(pt).popup_changed);
    let root = h.host.active_menu_popup().unwrap();
    assert_eq!(root.id, generation);
    let pt = h.host.menu_row_center(root.items[index].rect);
    h.host.popup_pointer_motion(pt);
    assert_eq!(h.host.active_menu_popup().unwrap().id, generation);
    assert!(h.host.popup_pointer_click(pt).popup_changed);
    let escape = KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() };
    assert!(h.host.key_event(&escape, 11).popup_changed);
    assert_eq!(h.host.active_menu_popup().unwrap().id, generation);
    assert!(h.host.key_event(&escape, 12).popup_changed);
    assert!(h.host.active_menu_popup().is_none());
    assert!(h.host.popup_scene(ctk::PopupSlot::Menu, Some(false), 1.).unwrap().hit_regions.0.is_empty());
    for now_ns in [1_000_000_000, 2_000_000_000] { let _ = h.host.build_scene(h.viewport, 1.0, Some(false), now_ns); }
    assert!(h.host.menu_placement().is_none());
}

#[test]
fn steady_popup_hover_keeps_constant_part_table_and_zero_redraws_after_transition() {
    let mut session = test_session();
    let layers_group = session.state().workspace.layout.panel_group(Panel::Layers).expect("layers group");
    let _ = session.dispatch(UiAction::SelectPanelTab { group: layers_group, panel: Panel::Layers });
    let viewport = [1280.0, 860.0];
    let snap = snap_from(&mut session, None, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let blend = host.target_rect(TargetQuery::LayerBlend).expect("layer blend");
    let bc = [blend.x + blend.width * 0.5, blend.y + blend.height * 0.5];
    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, viewport, 10_000_000);
    assert!(down.consumed && !down.popup_changed);
    let open = host.pointer_event(ContactPhase::Up, PointerButton::Primary, bc, viewport, 11_000_000);
    assert!(open.popup_changed);
    let menu = host.active_menu_popup().expect("blend menu open").clone();
    assert!(menu.items.len() > 1);
    assert_eq!(host.popups_len(), 0);

    let item = menu.items.iter().rev().find(|it| it.is_interactive()).expect("another interactive menu item");
    let pt = host.menu_row_center(item.rect);
    let first = host.popup_pointer_motion(pt);
    assert!(first);
    let mut changes = 0usize;
    for i in 0..10_000usize {
        let jitter = [pt[0] + (i % 3) as f32 * 0.5, pt[1]];
        if host.popup_pointer_motion(jitter) {
            changes += 1;
        }
    }
    assert_eq!(changes, 0, "steady hover over same popup item must not request redraws");
    assert_eq!(
        host.popups_len(),
        0,
        "steady popup hover must not grow popup part table"
    );
}

#[test]
fn two_simultaneous_panel_placements_keep_distinct_mounts_tables_and_scroll_state() {
    let viewport = [1280.0, 620.0];
    let mut session = test_session();
    for _ in 0..18 {
        let _ = session.dispatch(UiAction::Layer {
            action: LayerAction::New { group: false, clipped: false },
        });
    }
    if let Some(group) = session.state().workspace.layout.panel_group(Panel::Layers) {
        let _ = session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Layers });
    }
    let mut snap = (*apply_host_measurements(&mut session, viewport, 1.0, 1)).clone();
    let header_id = snap.layout.workspace.layout.header.entries().next().expect("header item").id;
    let mut cust = (*snap.customization).clone();
    cust.drawer = Some(layer_ui::ContentDrawer {
        layer_properties: None,
        tool_set: None,
        sets_column: false,
        anchor: layer_ui::DrawerAnchor::Header { id: header_id },
        dismissal: layer_ui::DrawerDismissal::OutsideContact,
        tabs: None,
        columns: vec![vec![Panel::Layers]],
        compact: false,
    });
    snap.customization = Arc::new(cust);

    let mut host = WorkspaceHost::new();
    host.update_snapshot(Arc::new(snap), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 500_000_000);

    let layer_scrolls: Vec<_> = host
        .latest_layout().hits
        .iter_entries()
        .filter_map(|(&rect, _, &owner, &hit)| match (owner, host.latest_layout().parts.panel(hit)) {
            (
                crate::hit::ComponentKey::Panel(slot, Panel::Layers),
                Some((Panel::Layers, crate::panels::PanelPart::ScrollArea { key, max_scroll_y, .. })),
            ) if max_scroll_y > ctk::MIN_SCROLLABLE_EXTENT => Some((slot, hit.mount, key, rect)),
            _ => None,
        })
        .collect();
    assert_eq!(layer_scrolls.len(), 2, "expected group + drawer Layers placements: {layer_scrolls:?}");
    let (slot_a, mount_a, key_a, rect_a) = layer_scrolls[0];
    let (slot_b, mount_b, key_b, _rect_b) = layer_scrolls[1];
    assert_ne!(slot_a, slot_b);
    assert_ne!(mount_a, mount_b);
    assert_ne!(key_a, key_b);
    assert_eq!(host.scroll_offset(key_a), 0.0);
    assert_eq!(host.scroll_offset(key_b), 0.0);

    let pos_a = [rect_a.x + rect_a.width * 0.5, rect_a.y + rect_a.height * 0.5];
    let scrolled = host.scroll_event(pos_a, [0.0, 48.0], 600_000_000);
    assert!(scrolled.consumed);
    assert!(host.scroll_offset(key_a) > 0.0, "placement A must scroll");
    assert_eq!(host.scroll_offset(key_b), 0.0, "placement B scroll offset must remain untouched");
}

#[test]
fn mounted_numeric_ime_follows_focus_between_dock_and_drawer_with_retained_scene() {
    use accesskit::{Action, ActionRequest, TreeId};
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    if let Some(group) = session.state().workspace.layout.panel_group(Panel::ToolSettings) {
        let _ = session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::ToolSettings });
    }
    let mut snap = (*apply_host_measurements(&mut session, viewport, 1.0, 1)).clone();
    let header_id = snap.layout.workspace.layout.header.entries().next().unwrap().id;
    let mut cust = (*snap.customization).clone();
    cust.drawer = Some(layer_ui::ContentDrawer {
        layer_properties: None, tool_set: None, sets_column: false,
        anchor: layer_ui::DrawerAnchor::Header { id: header_id },
        dismissal: layer_ui::DrawerDismissal::OutsideContact,
        tabs: None, columns: vec![vec![Panel::ToolSettings]], compact: false,
    });
    snap.customization = Arc::new(cust);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(Arc::new(snap), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    host.build_scene(viewport, 1.0, Some(true), 500_000_000);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let base = crate::a11y::slider_input_node_id(Panel::ToolSettings, &crate::SliderId::ToolSetting("size"));
    let nodes: Vec<_> = host.focus_entries().iter().filter_map(|entry|
        (entry.node == base || entry.node == ctk::a11y::keyed_node(base.0, entry.mount))
            .then_some((entry.mount, entry.node))
    ).collect();
    assert_eq!(nodes.len(), 2, "both tool settings copies have independent readout focus");
    assert_ne!(nodes[0].0, nodes[1].0);
    let focus = |host: &mut WorkspaceHost, node, time| host.apply_accessibility_action(
        ActionRequest { action: Action::Focus, target_tree: TreeId::ROOT, target_node: node, data: None }, time);
    let enter = KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() };
    focus(&mut host, nodes[0].1, 510_000_000);
    assert!(host.key_event(&enter, 520_000_000).consumed);
    assert!(host.ime_state().enabled);
    assert!(host.ime_event(&ImeEvent { preedit: Some("17".into()), ..Default::default() }, 530_000_000).consumed);
    let first = host.ime_state();
    assert!(first.composing);
    host.build_scene(viewport, 1.0, Some(true), 540_000_000);
    host.record_submitted_scene(2);
    assert_eq!(host.submitted_inputs_len(), 2);

    focus(&mut host, nodes[1].1, 550_000_000);
    assert_eq!(host.focused_a11y_node(), Some(nodes[1].1));
    assert!(!host.ime_state().enabled, "focus loss must retire the first editor even while old scene is retained");
    assert!(!host.ime_event(&ImeEvent { commit: Some("99".into()), ..Default::default() }, 560_000_000).consumed);
    assert!(host.key_event(&enter, 570_000_000).consumed);
    let second = host.ime_state();
    assert!(second.enabled && !second.composing);
    assert_ne!(second.cursor_rect, first.cursor_rect);
    assert!(host.ime_event(&ImeEvent { commit: Some("38".into()), ..Default::default() }, 580_000_000).consumed);
    let committed = host.key_event(&enter, 590_000_000);
    assert!(committed.ui_actions().any(|a| matches!(a,
        UiAction::SetToolSetting { id, value } if id == "size" && *value == 38.0)));
    assert!(!host.ime_state().enabled);
}

#[test]
fn tab_switch_within_group_unmounts_hidden_panel_and_retires_focus_popup_and_a11y() {
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    let snap0 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let layers_group = snap0.layout.workspace.layout.panel_group(Panel::Layers).expect("layers group");
    let other_panel = snap0
        .layout
        .workspace
        .layout
        .group_panels(layers_group)
        .unwrap()
        .iter()
        .copied()
        .find(|&p| p != Panel::Layers)
        .expect("second panel in layers group");
    let layer_id = snap0.document.layers[0].id;

    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(Arc::clone(&snap0), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let tree0 = host.build_accessibility_tree();
    let vis_node = tree0
        .nodes
        .iter()
        .find_map(|(id, n)| {
            (n.author_id() == Some(&format!("layer-{layer_id}-visibility"))).then_some(*id)
        })
        .expect("layer visibility a11y node");

    let blend = host.target_rect(TargetQuery::LayerBlend).expect("layer blend");
    let bc = [blend.x + blend.width * 0.5, blend.y + blend.height * 0.5];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, viewport, 10_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, bc, viewport, 11_000_000);
    assert!(host.active_menu_popup().is_some());

    let _ = session.dispatch(UiAction::SelectPanelTab { group: layers_group, panel: other_panel });
    let snap1 = snap_from(&mut session, Some(&snap0), 2);
    host.update_snapshot(snap1, 20_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 20_000_000);

    assert!(host.active_menu_popup().is_none(), "unmounting Layers tab must close its blend popup");
    assert_ne!(host.focused_a11y_node(), Some(crate::a11y::LAYER_BLEND_NODE_ID));
    assert!(
        !host.latest_layout().hits.iter_entries().any(|(_, _, owner, _)| {
            matches!(owner, crate::hit::ComponentKey::Panel(_, Panel::Layers))
        }),
        "hidden Layers tab must be unmounted from scene hits"
    );
    host.record_submitted_scene(2);
    host.ack_scene_presented_retaining(2, 1);
    assert!(host.open_menu_popup(layer_ui::ApplicationMenu::File, blend, 21_000_000));
    assert!(host.build_scene(viewport, 1.0, Some(true), 21_500_000).chrome.is_some_and(|(_, facts, _)| facts.popup_open));
    let menu = host.active_menu_popup().unwrap().id;
    let stale = host.secondary_click_for_scene(ctk::SecondaryClickEvent {
        source: ctk::PointerSource::Pen { tool_id: 4 }, pos: bc,
        modifiers: KeyModifiers::default(), now_ns: 22_000_000,
    }, 1, None);
    assert!(!stale.consumed && !stale.popup_changed && stale.ops.is_empty());
    assert_eq!(host.active_menu_popup().unwrap().id, menu);
    assert!(host.close_menu_popup());
    let stale_click = host.apply_accessibility_action(
        accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: vis_node,
            data: None,
        },
        30_000_000,
    );
    assert!(stale_click.ui_actions().next().is_none(), "stale AT action on unmounted tab must be rejected");
}

#[test]
fn stale_layer_a11y_visibility_node_tracks_stable_layer_id_across_reorder_and_rejects_deleted() {
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } });
    let _ = session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } });
    let snap0 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    assert!(snap0.document.layers.len() >= 3);
    let target_layer = snap0.document.layers[1].id;
    let target_visible = snap0.document.layers[1].visible;

    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(Arc::clone(&snap0), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let tree0 = host.build_accessibility_tree();
    let vis_node = tree0
        .nodes
        .iter()
        .find_map(|(id, n)| {
            (n.author_id() == Some(&format!("layer-{target_layer}-visibility"))).then_some(*id)
        })
        .expect("target layer visibility node");

    let _ = session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } });
    let snap1 = snap_from(&mut session, Some(&snap0), 2);
    let idx_before = snap0.document.layers.iter().position(|l| l.id == target_layer).unwrap();
    let idx_after = snap1.document.layers.iter().position(|l| l.id == target_layer).unwrap();
    assert_ne!(idx_before, idx_after, "new layer must shift target_layer index");

    host.update_snapshot(Arc::clone(&snap1), 10_000_000);
    let req = accesskit::ActionRequest {
        action: accesskit::Action::Click,
        target_tree: accesskit::TreeId::ROOT,
        target_node: vis_node,
        data: None,
    };
    let before_rebuild = host.apply_accessibility_action(req.clone(), 11_000_000);
    assert!(
        before_rebuild.ui_actions().any(|a| matches!(
            a, UiAction::Layer { action: LayerAction::Visibility { id, value } }
            if *id == target_layer && *value == !target_visible
        )),
        "stale node before rebuild must still target stable layer_id {target_layer}, got {:?}",
        before_rebuild.ops
    );

    let _ = host.build_scene(viewport, 1.0, Some(true), 12_000_000);
    let after_rebuild = host.apply_accessibility_action(req.clone(), 13_000_000);
    assert!(
        after_rebuild.ui_actions().any(|a| matches!(
            a, UiAction::Layer { action: LayerAction::Visibility { id, value } }
            if *id == target_layer && *value == !target_visible
        )),
        "rebuilt tree must preserve stable node ID for layer {target_layer}, got {:?}",
        after_rebuild.ops
    );

    let _ = session.dispatch(UiAction::Layer { action: LayerAction::Select { id: target_layer, mask: false } });
    let _ = session.dispatch(UiAction::Layer { action: LayerAction::DeleteSelected });
    let snap2 = snap_from(&mut session, Some(&snap1), 3);
    assert!(!snap2.document.layers.iter().any(|l| l.id == target_layer));
    host.update_snapshot(snap2, 20_000_000);
    let deleted_click = host.apply_accessibility_action(req, 21_000_000);
    assert!(deleted_click.ui_actions().next().is_none(), "deleted layer AT node must reject click");
}

#[test]
fn equal_action_parts_never_collide_and_action_change_preserves_control_identity() {
    use crate::panels::{PanelPart, PanelPartKey};
    let mut reg = ctk::MountRegistry::new();
    let mount = reg.mount(&crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::Group(1), Panel::Properties));
    let mut table: ctk::PartTable<PanelPart, PanelPartKey> = ctk::PartTable::new();
    let act = UiAction::Invoke { command: layer_ui::CommandId::Undo };
    let p1 = PanelPart::Action { key: 101, action: act.clone() };
    let p2 = PanelPart::Action { key: 202, action: act };
    let h1 = table.register_keyed(mount, p1.key(), p1.clone());
    let h2 = table.register_keyed(mount, p2.key(), p2.clone());
    assert_ne!(h1, h2, "two distinct occurrences with equal UiAction must get distinct hits");
    assert_eq!(table.resolve_hit(h1), Some(&p1));
    assert_eq!(table.resolve_hit(h2), Some(&p2));

    let p1_updated = PanelPart::Action {
        key: 101,
        action: UiAction::Invoke { command: layer_ui::CommandId::Redo },
    };
    assert_eq!(p1.key(), p1_updated.key(), "updating action payload must preserve control key");
    let h1_after = table.register_keyed(mount, p1_updated.key(), p1_updated.clone());
    assert_eq!(h1_after, h1, "re-registering same key must keep identical LocalHit");
    assert_eq!(table.resolve_hit(h1), Some(&p1_updated));
}

#[test]
fn control_button_inventory_bounds_match_exact_kit_painted_text_bounds() {
    let viewport = [1280.0, 900.0];
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Customize {
        action: CustomizationAction::SetPanelVisible { panel: Panel::Stats, visible: true },
    });
    if let Some(group) = session.state().workspace.layout.panel_group(Panel::Stats) {
        let _ = session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Stats });
    }
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let (built, inv) = host.build_scene_with_inventory(viewport, 1.0, Some(true), 0);

    let stats_inv = inv.panels.get("Stats").expect("Stats panel inventory");
    let btn_rect = stats_inv
        .elements
        .iter()
        .find(|e| e.kind == crate::inventory::ElementKind::Button)
        .expect("Stats control button")
        .rect;
    let text_rect = stats_inv
        .elements
        .iter()
        .find(|e| {
            e.kind == crate::inventory::ElementKind::TextRun
                && e.rect[0] >= btn_rect[0]
                && e.rect[1] >= btn_rect[1]
                && e.rect[0] + e.rect[2] <= btn_rect[0] + btn_rect[2] + 0.5
                && e.rect[1] + e.rect[3] <= btn_rect[1] + btn_rect[3] + 0.5
        })
        .expect("control button text run inside button")
        .rect;

    let label = "Start stroke recording";
    let (text, painted) = built.scene.text_runs_in_view().find(|(text, _)| text.text.as_ref() == label).unwrap();
    assert_eq!(text.font_weight, 700.);
    assert_eq!(text_rect, painted.to_array());
    let pad = layer_ui::PANEL_CONTROL_METRICS.field_padding;
    let natural = ctk::style::text_measure::with_shared_measurer(|m| m.measure(
        ctk_scene::TextMeasureRequest::new(label, ctk_scene::TextStyle::new(text.font_size).with_weight(text.font_weight))).width);
    assert!((btn_rect[2] - natural - 2. * pad).abs() < 0.01);
    assert!((text_rect[0] - btn_rect[0] - pad).abs() < 0.01);
    assert!((btn_rect[2] - text_rect[2] - 2. * pad).abs() < 0.01);
}

#[test]
fn layer_blend_button_stays_closed_while_held_and_cancels_release_outside() {
    let viewport = [1280.0, 860.0];
    let mut session = test_session();
    let layers_group = session.state().workspace.layout.panel_group(Panel::Layers).expect("layers group");
    let _ = session.dispatch(UiAction::SelectPanelTab { group: layers_group, panel: Panel::Layers });
    let snap = snap_from(&mut session, None, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let blend = host.target_rect(TargetQuery::LayerBlend).expect("layer blend");
    let bc = [blend.x + blend.width * 0.5, blend.y + blend.height * 0.5];
    let outside = [blend.max_x() + 60.0, blend.max_y() + 60.0];

    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, viewport, 10_000_000);
    assert!(down.consumed && !down.popup_changed && host.active_menu_popup().is_none());
    assert!(host.has_pointer_capture());

    let cancel_up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, outside, viewport, 11_000_000);
    assert!(cancel_up.consumed && !cancel_up.popup_changed && host.active_menu_popup().is_none());
    assert!(!host.has_pointer_capture());

    let down2 = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, viewport, 20_000_000);
    assert!(down2.consumed && host.active_menu_popup().is_none());
    let open_up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, bc, viewport, 21_000_000);
    assert!(open_up.popup_changed && host.active_menu_popup().is_some());
    assert!(!host.has_pointer_capture());
}

pub(crate) fn world_rect_of_cmd(
    scene: &ctk_scene::SceneTransaction,
    rect: ctk_scene::Rect,
    transform: ctk_scene::TransformId,
) -> ctk_scene::Rect {
    let mut tx = [0.0f32; 2];
    let mut cur = Some(transform);
    while let Some(id) = cur {
        let Some(node) = scene.transforms.get(id) else { break };
        tx[0] += node.translation[0];
        tx[1] += node.translation[1];
        cur = node.parent;
    }
    rect.translate(tx[0], tx[1])
}

fn find_quad_at(
    scene: &ctk_scene::SceneTransaction,
    target: ctk_scene::Rect,
) -> Option<([f32; 4], f32)> {
    scene.display_list.commands.iter().rev().find_map(|cmd| match cmd {
        DrawCmd::QuadSdf { rect, fill, border_width, transform, .. } => {
            let wr = world_rect_of_cmd(scene, *rect, *transform);
            ((wr.x - target.x).abs() < 1.0
                && (wr.y - target.y).abs() < 1.0
                && (wr.width - target.width).abs() < 1.0
                && (wr.height - target.height).abs() < 1.0)
                .then_some((*fill, *border_width))
        }
        _ => None,
    })
}

fn find_focus_ring_around(
    scene: &ctk_scene::SceneTransaction,
    target: ctk_scene::Rect,
) -> Option<([f32; 4], f32)> {
    scene.display_list.commands.iter().rev().find_map(|cmd| match cmd {
        DrawCmd::StrokeQuad { rect, color, width, transform, .. } => {
            let wr = world_rect_of_cmd(scene, *rect, *transform);
            let cx_diff = ((wr.x + wr.width * 0.5) - (target.x + target.width * 0.5)).abs();
            let cy_diff = ((wr.y + wr.height * 0.5) - (target.y + target.height * 0.5)).abs();
            (cx_diff < 1.0 && cy_diff < 1.0 && wr.width >= target.width && wr.height >= target.height)
                .then_some((*color, *width))
        }
        _ => None,
    })
}

fn control_state_ns() -> u64 { layer_ui_kit::CAPY_METRICS.motion.control_state().duration.as_nanos() as u64 }

#[test]
fn live_button_transition_samples_start_midpoint_end_and_emits_zero_transparent_quads_at_rest() {
    let viewport = [1280.0, 860.0];
    let mut session = test_session();
    let snap = snap_from(&mut session, None, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let rest = host.build_scene(viewport, 1.0, Some(true), 0);
    assert!(!rest.animating);

    let zen = host.target_rect(TargetQuery::Zen).expect("zen button");
    let zc = [zen.x + zen.width * 0.5, zen.y + zen.height * 0.5];
    assert!(find_quad_at(&rest.scene, zen).is_none());

    let hover_out = host.pointer_hover(Some(zc), 10_000_000);
    assert!(hover_out.needs_rebuild);
    let start = host.build_scene(viewport, 1.0, Some(true), 10_000_000);
    assert!(start.animating);
    let start_a = find_quad_at(&start.scene, zen).map_or(0.0, |(f, _)| f[3]);

    let state = control_state_ns();
    let mid = host.build_scene(viewport, 1.0, Some(true), 10_000_000 + state / 2);
    assert!(mid.animating);
    let mid_a = find_quad_at(&mid.scene, zen).expect("mid hover quad").0[3];

    let end = host.build_scene(viewport, 1.0, Some(true), 10_000_000 + state + 1_000_000);
    assert!(!end.animating);
    let end_a = find_quad_at(&end.scene, zen).expect("end hover quad").0[3];

    assert!(start_a < mid_a && mid_a < end_a, "expected {start_a} < {mid_a} < {end_a}");

    let leave = 20_000_000 + state;
    let _ = host.pointer_hover(None, leave);
    let fade_start = host.build_scene(viewport, 1.0, Some(true), leave);
    assert!(fade_start.animating);
    let fade_mid = host.build_scene(viewport, 1.0, Some(true), leave + state / 2);
    assert!(fade_mid.animating);
    let fade_mid_a = find_quad_at(&fade_mid.scene, zen).expect("fade mid quad").0[3];
    assert!(fade_mid_a > 0.0 && fade_mid_a < end_a);

    let fade_end = host.build_scene(viewport, 1.0, Some(true), leave + state + 1_000_000);
    assert!(!fade_end.animating);
    assert!(find_quad_at(&fade_end.scene, zen).is_none());

    let _ = session.dispatch(UiAction::SystemMotionChanged { reduced: true });
    let snap_rm = snap_from(&mut session, Some(host.snapshot().unwrap()), 2);
    let settled = leave + state + 40_000_000;
    host.update_snapshot(snap_rm, settled);
    let _ = host.pointer_hover(Some(zc), settled + 10_000_000);
    let instant = host.build_scene(viewport, 1.0, Some(true), settled + 10_000_000);
    assert!(!instant.animating);
    let instant_a = find_quad_at(&instant.scene, zen).expect("instant reduced-motion quad").0[3];
    assert!((instant_a - end_a).abs() < 1e-4);
}

#[test]
fn increased_contrast_changes_live_control_borders_and_focus_ring_in_rendered_scene() {
    let viewport = [1280.0, 860.0];
    let mut session = test_session();
    let layers_group = session.state().workspace.layout.panel_group(Panel::Layers).expect("layers group");
    let _ = session.dispatch(UiAction::SelectPanelTab { group: layers_group, panel: Panel::Layers });
    let snap = snap_from(&mut session, None, 1);
    let mut host = WorkspaceHost::new();
    host.set_reduced_motion(true);
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let blend = host.target_rect(TargetQuery::LayerBlend).expect("layer blend");
    host.set_focused_a11y_node_keyboard(Some(crate::a11y::LAYER_BLEND_NODE_ID));
    let normal = host.build_scene(viewport, 1.0, Some(true), 10_000_000);
    let (_, normal_border_w) = find_quad_at(&normal.scene, blend).expect("normal blend quad");
    let (normal_ring_color, normal_ring_w) = find_focus_ring_around(&normal.scene, blend).expect("normal focus ring");
    assert_eq!(normal_border_w, 0.0);

    let _ = session.dispatch(UiAction::SystemContrastChanged { high_contrast: true });
    let snap_hc = snap_from(&mut session, Some(host.snapshot().unwrap()), 2);
    assert!(snap_hc.settings.high_contrast);
    assert!(host.update_snapshot(snap_hc, 20_000_000));
    let hc = host.build_scene(viewport, 1.0, Some(true), 20_000_000);
    let (_, hc_border_w) = find_quad_at(&hc.scene, blend).expect("hc blend quad");
    let (hc_ring_color, hc_ring_w) = find_focus_ring_around(&hc.scene, blend).expect("hc focus ring");
    assert!(hc_border_w > 0.0);
    assert!(hc_ring_color[3] > normal_ring_color[3] && hc_ring_w == normal_ring_w, "libadwaita raises the ring to 80 % accent in high contrast");
    assert_ne!(hc_ring_color, normal_ring_color);

    let _ = session.dispatch(UiAction::SystemContrastChanged { high_contrast: false });
    let snap_off = snap_from(&mut session, Some(host.snapshot().unwrap()), 3);
    assert!(!snap_off.settings.high_contrast);
    assert!(host.update_snapshot(snap_off, 30_000_000));
    let off = host.build_scene(viewport, 1.0, Some(true), 30_000_000);
    let (_, off_border_w) = find_quad_at(&off.scene, blend).expect("off blend quad");
    let (_, off_ring_w) = find_focus_ring_around(&off.scene, blend).expect("off focus ring");
    assert_eq!(off_border_w, 0.0);
    assert_eq!(off_ring_w, normal_ring_w);
}

#[test]
fn opacity_slider_drag_shares_unchanged_mount_parts_and_skips_a11y_bindings_when_inactive() {
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    let layers_group = session.state().workspace.layout.panel_group(Panel::Layers).expect("layers group");
    let _ = session.dispatch(UiAction::SelectPanelTab { group: layers_group, panel: Panel::Layers });
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(false);
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);

    let header_ptr0 = host.mount_parts_ptr(&crate::hit::ComponentKey::Header).expect("header parts");
    let ws_ptr0 = host.mount_parts_ptr(&crate::hit::ComponentKey::Workspace).expect("workspace parts");
    let layers_key = crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::Group(layers_group), Panel::Layers);
    assert_eq!(host.a11y_bindings_len(&layers_key), 0);

    let slider = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
        matches!(host.latest_layout().parts.panel(*hit), Some((Panel::Layers, PanelPart::Slider { id: crate::SliderId::LayerOpacity(_), .. }))).then_some(*rect)
    }).expect("mounted Layers opacity slider");
    let p0 = [slider.x + slider.width * 0.85, slider.y + slider.height * 0.5];
    let p1 = [slider.x + slider.width * 0.35, slider.y + slider.height * 0.5];
    let (_, owner, _, _) = host.latest_layout().hits.hit_test_owned(p0).expect("actual Layers opacity hit");
    assert_eq!(owner, layers_key);
    let pointer = |phase, pos, now_ns| ctk::PointerEvent::mouse(ctk::MouseButton::Primary, phase, pos, viewport, now_ns);
    let down = host.dispatch_pointer_for_scene(pointer(ctk::PointerPhase::Down, p0, 10_000_000), 1, None);
    assert!(down.needs_rebuild && host.has_pointer_capture(), "real opacity slider contact");
    let movement = host.dispatch_pointer_for_scene(pointer(ctk::PointerPhase::Move, p1, 20_000_000), 1, None);
    assert!(movement.needs_rebuild && movement.ui_actions().next().is_some(), "slider motion must change its value");
    let _ = host.build_scene(viewport, 1.0, Some(true), 20_000_000);
    host.record_submitted_scene(2);

    assert_eq!(host.mount_parts_ptr(&crate::hit::ComponentKey::Header), Some(header_ptr0));
    assert_eq!(host.mount_parts_ptr(&crate::hit::ComponentKey::Workspace), Some(ws_ptr0));
    assert_eq!(host.a11y_bindings_len(&layers_key), 0);

    host.ack_scene_presented(2);
    assert!(host.submitted_inputs_len() <= 2);

    let receipt = host.latest_layout().hits.iter().find_map(|(_, hit)| {
        matches!(host.latest_layout().parts.panel(*hit), Some((Panel::Layers, PanelPart::Slider { id: crate::SliderId::LayerOpacity(_), .. }))).then_some(*hit)
    }).expect("presented slider receipt");
    let presented = host.latest_layout().parts.clone();
    assert_eq!(presented.a11y_len(receipt.mount), 0);
    assert!(host.set_accessibility_active(true));
    let _ = host.build_scene(viewport, 1.0, Some(true), 30_000_000);
    assert!(host.a11y_bindings_len(&layers_key) > 0);
    assert_eq!(presented.a11y_len(receipt.mount), 0);
    assert!(presented.panel(receipt).is_some(), "previously presented contact retains its canonical part table");
    let with_at = host.latest_layout().parts.clone();
    assert!(with_at.a11y_len(receipt.mount) > 0);
    assert!(!host.set_accessibility_active(false), "AT deactivation alone does not force a repaint");
    let revision = host.group_revision(layers_group).unwrap();
    let motion = host.dispatch_pointer_for_scene(pointer(ctk::PointerPhase::Move, p0, 31_000_000), 2, None);
    assert!(motion.consumed && motion.needs_rebuild && motion.ui_actions().next().is_some(), "previously presented contact still drives the live slider: {:?}", motion.ops);
    let _ = host.build_scene(viewport, 1.0, Some(true), 31_000_000);
    assert!(host.group_revision(layers_group).unwrap() > revision, "motion rebuilds owning Layers group");
    assert_eq!(host.a11y_bindings_len(&layers_key), 0);
    assert!(with_at.a11y_len(receipt.mount) > 0, "rebuild must not mutate retained earlier declarations");
    assert!(with_at.panel(receipt).is_some());
    host.dispatch_pointer_for_scene(pointer(ctk::PointerPhase::Up, p0, 32_000_000), 2, None);
    let touch = |phase, pos, ns| ctk::PointerEvent::touch(17, phase, pos, viewport, ns);
    let down = host.dispatch_pointer_for_scene(touch(ctk::PointerPhase::Down, p0, 40_000_000), 2, None);
    assert!(down.consumed && down.ui_actions().next().is_none());
    let drag = host.dispatch_pointer_for_scene(touch(ctk::PointerPhase::Move, p1, 48_000_000), 2, None);
    assert!(drag.ui_actions().any(|a| matches!(a, UiAction::Effect { action: layer_ui::EffectAction::Gesture { action, .. } }
        if matches!(action.as_ref(), layer_ui::EffectAction::LayerOpacity { .. }))));
    host.dispatch_pointer_for_scene(touch(ctk::PointerPhase::Up, p1, 52_000_000), 2, None);
    assert!(!host.has_pointer_capture());
}

#[test]
fn snapshot_begin_rename_focuses_editor_for_ime_and_enter_commit() {
    let viewport = [1280.0, 860.0];
    let mut session = test_session();
    let layers_group = session.state().workspace.layout.panel_group(Panel::Layers).expect("layers group");
    let _ = session.dispatch(UiAction::SelectPanelTab { group: layers_group, panel: Panel::Layers });
    let layer_id = session.state().layers[0].id;
    let snap0 = snap_from(&mut session, None, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap0.clone(), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let _ = session.dispatch(UiAction::Layer { action: LayerAction::BeginRename { id: layer_id } });
    let snap1 = snap_from(&mut session, Some(&snap0), 2);
    assert!(host.update_snapshot(snap1, 10_000_000));
    let _ = host.build_scene(viewport, 1.0, Some(true), 10_000_000);
    assert_eq!(host.focused_a11y_node(), Some(crate::a11y::LAYER_RENAME_NODE_ID));

    let pre = host.ime_event(
        &ctk::ImeEvent {
            preedit: Some("にほん".into()),
            preedit_cursor: Some((0, "にほん".len() as i32)),
            ..Default::default()
        },
        20_000_000,
    );
    assert!(pre.consumed);
    assert_eq!(host.layer_rename_text().as_deref(), Some("にほん"));

    let com = host.ime_event(&ctk::ImeEvent { commit: Some("日本".into()), ..Default::default() }, 30_000_000);
    assert!(com.consumed);
    assert_eq!(host.layer_rename_text().as_deref(), Some("日本"));

    let enter = host.key_event(
        &ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: ctk::KeyModifiers::default() },
        40_000_000,
    );
    assert!(enter.consumed);
    assert!(enter.ui_actions().any(|a| matches!(
        a,
        UiAction::Layer { action: LayerAction::Rename { id, name } } if *id == layer_id && name == "日本"
    )));
}

#[test]
fn programmatic_brush_selection_snaps_without_animating_ui_frames() {
    let viewport = [1280.0, 860.0];
    let mut session = test_session();
    let snap0 = snap_from(&mut session, None, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap0.clone(), 0);
    let built0 = host.build_scene(viewport, 1.0, Some(false), 0);
    assert!(!built0.animating);

    let _ = session.dispatch(UiAction::SelectBrush { id: 1 });
    let snap1 = snap_from(&mut session, Some(&snap0), 2);
    assert!(host.update_snapshot(snap1, 10_000_000));
    let built1 = host.build_scene(viewport, 1.0, Some(false), 10_000_000);
    assert!(!built1.animating);
}

#[test]
fn pen_admission_customization_snapshot_produces_zero_collapsed_column_damage() {
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    let snap0 = snap_from(&mut session, None, 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap0.clone(), 0);
    let _ = host.build_scene(viewport, 1.0, Some(false), 0);
    let (group_id, panel) = host
        .resolved_layout()
        .expect("resolved layout")
        .collapsed
        .iter()
        .find_map(|c| {
            c.groups
                .iter()
                .find_map(|g| g.icons.first().map(|i| (g.group, i.panel)))
        })
        .expect("default Paint preset must have a collapsed column icon");

    let pen_change = UiChange {
        revision: session.state().revision,
        regions: regions::SETTINGS | regions::HOST | regions::CUSTOMIZATION,
        ..Default::default()
    };
    let snap1 = Arc::new(snap0.publish_session(&mut session, pen_change, 1));
    host.update_snapshot(snap1.clone(), 10_000_000);
    let built1 = host.build_scene(viewport, 1.0, Some(false), 10_000_000);
    assert!(
        !built1.scene.full_redraw && built1.scene.dirty_rects.is_empty(),
        "unrelated customization snapshot dirtied {:?}",
        built1.scene.dirty_rects
    );

    let toggle = session
        .dispatch(UiAction::Customize {
            action: CustomizationAction::ToggleColumnDrawer { group: group_id, panel },
        })
        .expect("toggle column drawer");
    let snap2 = Arc::new(snap1.publish_session(&mut session, toggle, 2));
    host.update_snapshot(snap2, 20_000_000);
    let built2 = host.build_scene(viewport, 1.0, Some(false), 20_000_000);
    assert!(
        !built2.scene.dirty_rects.is_empty(),
        "opening a column drawer must still dirty its collapsed column"
    );
}

#[test]
fn stale_published_popup_a11y_node_after_layer_switch_and_reopen_emits_zero_action() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let snap_l3 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let layer_3 = snap_l3.document.layer_tools.editing_layer.as_ref().unwrap().id;
    let layer_1 = snap_l3.document.layers.iter().find(|l| l.id != layer_3).unwrap().id;

    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(Arc::clone(&snap_l3), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let blend_rect = host.target_rect(TargetQuery::LayerBlend).expect("layer blend");
    let bc = [blend_rect.x + blend_rect.width * 0.5, blend_rect.y + blend_rect.height * 0.5];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, viewport, 1_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, bc, viewport, 1_500_000);
    assert!(host.active_menu_popup().is_some());

    let tree_l3 = host.build_accessibility_tree();
    let old_multiply = tree_l3
        .nodes
        .iter()
        .find_map(|(id, node)| {
            (node.role() == accesskit::Role::MenuItemRadio && node.author_id() == Some("menu-multiply"))
                .then_some(*id)
        })
        .expect("published Multiply menu item on layer 3");

    let _ = session
        .dispatch(UiAction::Layer { action: LayerAction::Select { id: layer_1, mask: false } })
        .unwrap();
    let snap_l1 = snap_from(&mut session, Some(&snap_l3), 2);
    assert_eq!(snap_l1.document.layer_tools.editing_layer.as_ref().unwrap().id, layer_1);
    host.update_snapshot(Arc::clone(&snap_l1), 2_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 2_000_000);
    assert!(host.active_menu_popup().is_none());

    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, viewport, 3_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, bc, viewport, 3_500_000);
    assert!(host.active_menu_popup().is_some());

    let tree_l1 = host.build_accessibility_tree();
    let new_multiply = tree_l1
        .nodes
        .iter()
        .find_map(|(id, node)| {
            (node.role() == accesskit::Role::MenuItemRadio && node.author_id() == Some("menu-multiply"))
                .then_some(*id)
        })
        .expect("published Multiply menu item on layer 1");
    assert_ne!(old_multiply, new_multiply, "reopened popup must allocate distinct generation-scoped item node IDs");

    let stale_out = host.apply_accessibility_action(
        accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: old_multiply,
            data: None,
        },
        4_000_000,
    );
    assert!(stale_out.ui_actions().next().is_none(), "retired popup AT node must emit zero actions, got {:?}", stale_out.ops);
    assert!(!stale_out.consumed);
    assert!(host.active_menu_popup().is_some(), "retired popup AT click must leave live menu intact");

    let live_out = host.apply_accessibility_action(
        accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: new_multiply,
            data: None,
        },
        5_000_000,
    );
    assert!(
        live_out.ui_actions().any(|a| matches!(a, UiAction::Layer { action: LayerAction::Blend { id, .. } } if *id == layer_1)),
        "live popup AT node must emit blend action for layer 1, got {:?}",
        live_out.ops
    );
}

#[test]
fn held_blend_button_across_document_switch_sharing_layer_id_emits_zero_menu_open() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let base_snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let shared_layer_id = base_snap.document.layer_tools.editing_layer.as_ref().unwrap().id;

    let with_doc_id = |src: &UiSnapshot, doc_id: &str| {
        let mut s = src.clone();
        let mut doc = (*s.document).clone();
        if let Some(tab) = doc.tabs.first_mut() {
            tab.id = doc_id.to_owned();
            tab.active = true;
        } else {
            doc.tabs.push(layer_ui::DocumentTab {
                id: doc_id.to_owned(),
                title: doc_id.to_owned(),
                active: true, modified: false, location: String::new(),
                width: 1600,
                height: 1000,
            });
        }
        s.document = Arc::new(doc);
        Arc::new(s)
    };
    let snap_a = with_doc_id(&base_snap, "doc-a");
    let snap_b = with_doc_id(&base_snap, "doc-b");
    assert_eq!(snap_b.document.layer_tools.editing_layer.as_ref().unwrap().id, shared_layer_id);

    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(Arc::clone(&snap_a), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let blend_rect = host.target_rect(TargetQuery::LayerBlend).expect("layer blend");
    let bc = [blend_rect.x + blend_rect.width * 0.5, blend_rect.y + blend_rect.height * 0.5];

    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, viewport, 1_000_000);
    assert!(down.consumed && host.has_pointer_capture());
    assert!(host.active_menu_popup().is_none());

    host.update_snapshot(Arc::clone(&snap_b), 2_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 2_000_000);
    let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, bc, viewport, 3_000_000);
    assert!(!up.popup_changed && host.active_menu_popup().is_none(), "Up after Doc A -> Doc B switch must not open Doc B's blend menu");
    assert!(!host.has_pointer_capture());

    host.update_snapshot(Arc::clone(&snap_a), 4_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 4_000_000);
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, bc, viewport, 5_000_000);
    host.update_snapshot(Arc::clone(&snap_b), 6_000_000);
    let up_no_rebuild = host.pointer_event(ContactPhase::Up, PointerButton::Primary, bc, viewport, 7_000_000);
    assert!(!up_no_rebuild.popup_changed && host.active_menu_popup().is_none(), "Up before rebuild after Doc A -> Doc B switch must not open menu");

    host.update_snapshot(Arc::clone(&snap_a), 8_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 8_000_000);
    let tree_a = host.build_accessibility_tree();
    let blend_a11y = tree_a
        .nodes
        .iter()
        .find_map(|(id, n)| (n.author_id() == Some("layer-blend")).then_some(*id))
        .expect("published blend button node");
    host.set_focused_a11y_node_keyboard(Some(blend_a11y));
    host.update_snapshot(Arc::clone(&snap_b), 9_000_000);
    let kb_stale = host.key_event(
        &KeyPress {
            keysym: ctk::text_edit::KEYSYM_RETURN,
            utf8: String::new(),
            modifiers: KeyModifiers::default(),
        },
        10_000_000,
    );
    assert!(!kb_stale.popup_changed && host.active_menu_popup().is_none());
    let at_stale = host.apply_accessibility_action(
        accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: blend_a11y,
            data: None,
        },
        11_000_000,
    );
    assert!(!at_stale.popup_changed && host.active_menu_popup().is_none());
}

#[test]
fn presented_layout_keeps_semantics_and_popup_anchor_on_the_prior_frame() {
    let mut session = test_session();
    let a_view = [1220., 800.];
    let b_view = [1600., 1000.];
    let snap = apply_host_measurements(&mut session, a_view, 1., 1);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(snap, 0);
    host.build_scene(a_view, 1., Some(true), 0);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let blend = host.target_rect(TargetQuery::LayerBlend).expect("frame A blend");
    let read = |host: &WorkspaceHost| {
        host.build_accessibility_tree().nodes.into_iter().find(|(_, n)| n.author_id() == Some("layer-blend")).expect("mounted blend semantic")
    };
    let (node, old) = read(&host);
    host.build_scene(b_view, 1., Some(true), 1_000_000);
    host.record_submitted_scene(2);
    assert_eq!(host.target_rect(TargetQuery::LayerBlend), Some(blend));
    let center = [blend.x + blend.width / 2., blend.y + blend.height / 2.];
    assert!(host.hit_probe(&[center])[0].as_ref().is_some_and(|target| target.contains("LayerBlendButton")));
    let (still_node, still) = read(&host);
    assert_eq!(still_node, node);
    assert_eq!(still.bounds(), old.bounds(), "unpresented B cannot replace frame A semantics");
    let clicked = a11y_click(&mut host, node, 2_000_000);
    assert!(clicked.popup_changed);
    assert_eq!(host.active_menu_popup().unwrap().anchor_rect, blend);
    let a_bounds = ctk_scene::Rect::new(0., 0., a_view[0], a_view[1]);
    let b_bounds = ctk_scene::Rect::new(0., 0., b_view[0], b_view[1]);
    let placed_a = host.target_rect(TargetQuery::PopupMenu).unwrap();
    assert_eq!(placed_a, host.active_menu_popup().unwrap().placed_rect(a_bounds));
    assert_eq!(placed_a.intersect(a_bounds), placed_a);
    assert!(host.ack_scene_presented_retaining(2, 2), "presented resize must reflow open popup");
    let next = host.target_rect(TargetQuery::LayerBlend).expect("frame B blend");
    assert_ne!(next, blend, "both geometry reads must follow the presentation");
    assert_eq!(host.target_rect(TargetQuery::PopupMenu).unwrap(), host.active_menu_popup().unwrap().placed_rect(b_bounds));
    let popup = host.native_popup_a11y().expect("applied popup receipt");
    let leaf = popup.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::MenuItemRadio).unwrap().0;
    host.close_menu_popup();
    assert!(host.build_frame_a11y(Some(&popup)).nodes.iter().any(|(id, _)| *id == leaf));
    assert!(!host.build_frame_a11y(None).nodes.iter().any(|(id, _)| *id == leaf));
    let (_, shown) = read(&host);
    assert_ne!(shown.bounds(), old.bounds());
    let pos = [blend.x + blend.width * 0.5, blend.y + blend.height * 0.5];
    let stale = host.dispatch_pointer_for_scene(ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, pos, a_view, 3_000_000), 1, None);
    assert!(!stale.consumed && stale.ui_actions().next().is_none() && !host.has_pointer_capture());
}

#[test]
fn retired_scene_seq_does_not_fall_through_to_latest_part_table() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let snap1 = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let layer_1 = snap1.document.layers[0].id;

    let mut host = WorkspaceHost::new();
    host.update_snapshot(Arc::clone(&snap1), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let row_rect = host.target_rect(TargetQuery::LayerRow(layer_1)).expect("layer row");
    let pt = [row_rect.x + row_rect.width * 0.5, row_rect.y + row_rect.height * 0.5];

    let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let snap2 = snap_from(&mut session, Some(&snap1), 2);
    host.update_snapshot(Arc::clone(&snap2), 1_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000);
    host.record_submitted_scene(2);
    host.ack_scene_presented(2);

    let stale_down = host.dispatch_pointer_for_scene(
        ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, pt, viewport, 2_000_000),
        1, None,
    );
    assert!(!stale_down.consumed && stale_down.ui_actions().next().is_none() && !host.has_pointer_capture());
}

fn deliver_layer_context_request(
    host: &mut WorkspaceHost, session: &mut UiSession<DummyRenderer>,
    outcome: crate::UiEventOutcome, target_layer: u64, now_ns: u64,
) {
    let mut actions = outcome.into_ui_actions();
    let (Some(action @ UiAction::LayerContextMenu { .. }), None) = (actions.next(), actions.next()) else {
        panic!("expected one layer context request");
    };
    assert!(matches!(&action, UiAction::LayerContextMenu { target, .. } if target.layer == target_layer));
    assert!(host.active_menu_popup().is_none());
    let change = session.dispatch(action).unwrap();
    let seq = host.next_action_seq();
    let snap = host.snapshot().unwrap().publish_session(session, change, seq);
    host.update_snapshot(Arc::new(snap), now_ns);
    assert!(host.active_menu_popup().is_some());
}

#[test]
fn layer_row_context_menu_targets_invoked_unselected_row_via_secondary_click_and_long_press() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let initial_count = snap.document.layers.len();
    assert!(initial_count >= 3);
    let layer_3 = snap.document.layer_tools.editing_layer.as_ref().unwrap().id;
    let layer_1 = snap
        .document
        .layers
        .iter()
        .rev()
        .find(|l| l.id != layer_3 && !l.selected && l.paper.is_none())
        .expect("unselected paint layer")
        .id;
    assert_ne!(layer_1, layer_3);
    assert!(!snap.document.layers.iter().find(|l| l.id == layer_1).unwrap().selected);

    let mut host = WorkspaceHost::new();
    host.update_snapshot(Arc::clone(&snap), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let row_1 = host.target_rect(TargetQuery::LayerRow(layer_1)).expect("row 1");
    let pt1 = [row_1.x + row_1.width * 0.5, row_1.y + row_1.height * 0.5];

    let assert_row1_destructive_actions = |host: &WorkspaceHost| -> ctk_scene::Rect {
        let popup = host.active_menu_popup().expect("row context menu open");
        let clear_targets: Vec<u64> = popup
            .items
            .iter()
            .filter_map(|i| match &i.action {
                Some(UiAction::Layer { action: LayerAction::Clear { id } }) => Some(*id),
                _ => None,
            })
            .collect();
        let delete_items: Vec<(u64, ctk_scene::Rect)> = popup
            .items
            .iter()
            .filter_map(|i| match &i.action {
                Some(UiAction::Layer { action: LayerAction::Delete { id } }) => Some((*id, i.rect)),
                _ => None,
            })
            .collect();
        assert_eq!(clear_targets, vec![layer_1], "Clear must target row 1 ({layer_1}), not selected row 3 ({layer_3})");
        assert_eq!(
            delete_items.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![layer_1],
            "Delete must target row 1 ({layer_1}), not selected row 3 ({layer_3})"
        );
        assert!(
            !popup.items.iter().any(|i| matches!(
                &i.action,
                Some(UiAction::Layer { action: LayerAction::DeleteSelected })
            )),
            "unselected row menu must not offer DeleteSelected"
        );
        delete_items[0].1
    };

    let sec = host.secondary_click(pt1, 1_000_000);
    deliver_layer_context_request(&mut host, &mut session, sec, layer_1, 1_000_001);
    let _ = assert_row1_destructive_actions(&host);
    assert!(host.close_menu_popup());

    let _ = host.pen_event_with_tool(7, ContactPhase::Down, pt1, viewport, 10_000_000);
    let due = host.next_timer_ns().expect("long-press timer armed");
    let lp = host.tick_timers(due);
    deliver_layer_context_request(&mut host, &mut session, lp, layer_1, due + 1);
    let delete_rect = assert_row1_destructive_actions(&host);
    let _ = host.pen_event_with_tool(7, ContactPhase::Up, pt1, viewport, due + 1_000_000);

    let click_delete = host.popup_pointer_click(host.menu_row_center(delete_rect));
    assert!(click_delete.ui_actions().eq([&UiAction::Layer { action: LayerAction::Delete { id: layer_1 } }]));
    for action in click_delete.into_ui_actions() {
        let _ = session.dispatch(action).unwrap();
    }
    assert_eq!(session.state().layers.len(), initial_count - 1);
    assert!(
        !session.state().layers.iter().any(|l| l.id == layer_1),
        "invoked layer 1 must be deleted"
    );
    assert!(
        session.state().layers.iter().any(|l| l.id == layer_3),
        "selected layer 3 must remain intact"
    );
}

#[test]
fn stationary_pen_hold_preserves_blend_and_opacity_capture_while_layer_row_opens_menu() {
    use ctk::LONG_PRESS_NS;

    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let layer_id = snap.document.layers[0].id;

    let mut host = WorkspaceHost::new();
    host.update_snapshot(Arc::clone(&snap), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let blend_rect = host.target_rect(TargetQuery::LayerBlend).expect("layer blend");
    let blend_pt = [blend_rect.x + blend_rect.width * 0.5, blend_rect.y + blend_rect.height * 0.5];
    let down_ns = 10_000_000u64;
    let blend_down = host.pen_event_with_tool(11, ContactPhase::Down, blend_pt, viewport, down_ns);
    assert!(blend_down.consumed && host.has_pointer_capture());
    assert_eq!(host.next_timer_ns(), None, "blend button must not enroll in long-press timer");
    let blend_tick = host.tick_timers(down_ns + LONG_PRESS_NS + 50_000_000);
    assert!(!blend_tick.popup_changed && host.active_menu_popup().is_none());
    assert!(host.has_pointer_capture(), "stationary pen past LONG_PRESS_NS must preserve blend capture");
    let blend_up = host.pen_event_with_tool(11, ContactPhase::Up, blend_pt, viewport, down_ns + LONG_PRESS_NS + 60_000_000);
    assert!(blend_up.popup_changed && host.active_menu_popup().is_some(), "physical Up must open blend menu");
    assert!(!host.has_pointer_capture());
    assert!(host.close_menu_popup());

    let slider_rect = host.target_rect(TargetQuery::LayerOpacitySlider).expect("opacity slider");
    let slider_pt = [slider_rect.x + slider_rect.width * 0.4, slider_rect.y + slider_rect.height * 0.5];
    let s_down_ns = 1_000_000_000u64;
    let s_down = host.pen_event_with_tool(12, ContactPhase::Down, slider_pt, viewport, s_down_ns);
    assert!(s_down.consumed && host.has_pointer_capture() && host.has_active_drag());
    assert_eq!(host.next_timer_ns(), None, "opacity slider must not enroll in long-press timer");
    let _ = host.tick_timers(s_down_ns + LONG_PRESS_NS + 50_000_000);
    assert!(host.has_pointer_capture() && host.has_active_drag(), "stationary pen past LONG_PRESS_NS must preserve slider capture");
    let s_up = host.pen_event_with_tool(12, ContactPhase::Up, slider_pt, viewport, s_down_ns + LONG_PRESS_NS + 60_000_000);
    assert!(!host.has_pointer_capture());
    assert!(
        s_up.ui_actions().any(|a| matches!(
            a,
            UiAction::Effect { action: layer_ui::EffectAction::Gesture { phase: ContactPhase::Up, .. } }
                | UiAction::SetLayerOpacity { .. }
        )),
        "physical Up after stationary pen hold must commit opacity slider release, got {:?}",
        s_up.ops
    );

    let row_rect = host.target_rect(TargetQuery::LayerRow(layer_id)).expect("layer row");
    let row_pt = [row_rect.x + row_rect.width * 0.5, row_rect.y + row_rect.height * 0.5];
    let r_down_ns = 2_000_000_000u64;
    let _ = host.pen_event_with_tool(13, ContactPhase::Down, row_pt, viewport, r_down_ns);
    let due = host.next_timer_ns().expect("layer row must still arm long-press timer");
    assert_eq!(due, r_down_ns + LONG_PRESS_NS);
    let r_lp = host.tick_timers(due);
    deliver_layer_context_request(&mut host, &mut session, r_lp, layer_id, due + 1);
    assert!(!host.has_pointer_capture());
}

#[test]
fn a11y_popup_activation_pops_menu_focus_scope_with_and_without_opener() {
    use accesskit::{Action, ActionRequest, Role, TreeId};

    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let layer_id = snap.document.layer_tools.editing_layer.as_ref().expect("editing layer").id;

    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(Arc::clone(&snap), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let key_a = ctk::KeyPress { keysym: 0x61, utf8: "a".into(), modifiers: ctk::KeyModifiers::default() };
    let key_tab = ctk::KeyPress {
        keysym: ctk::text_edit::KEYSYM_TAB, utf8: String::new(), modifiers: ctk::KeyModifiers::default(),
    };

    let blend_rect = host.target_rect(TargetQuery::LayerBlend).expect("layer blend");
    let blend_pt = [blend_rect.x + blend_rect.width * 0.5, blend_rect.y + blend_rect.height * 0.5];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, blend_pt, viewport, 1_000_000);
    let open = host.pointer_event(ContactPhase::Up, PointerButton::Primary, blend_pt, viewport, 2_000_000);
    assert!(open.popup_changed && host.active_menu_popup().is_some());
    assert!(host.control_takes_key(&key_a));

    let tree = host.build_accessibility_tree();
    let multiply_node = tree
        .nodes
        .iter()
        .find_map(|(id, node)| {
            (node.role() == Role::MenuItemRadio && node.author_id() == Some("menu-multiply")).then_some(*id)
        })
        .expect("published Multiply menu item");
    let picked = host.apply_accessibility_action(
        ActionRequest { action: Action::Click, target_tree: TreeId::ROOT, target_node: multiply_node, data: None },
        3_000_000,
    );
    assert!(picked.consumed && picked.popup_changed);
    assert!(host.active_menu_popup().is_none());
    assert!(
        picked.ui_actions().any(|a| matches!(
            a,
            UiAction::Layer { action: LayerAction::Blend { id, .. } } if *id == layer_id
        )),
        "AT Multiply activation must emit blend action, got {:?}",
        picked.ops
    );
    assert_eq!(host.focused_a11y_node(), Some(crate::a11y::LAYER_BLEND_NODE_ID));
    assert!(!host.control_takes_key(&key_a), "closed AT menu must not retain keyboard shortcut ownership");
    let shortcut_a = host.key_event(&key_a, 4_000_000);
    assert!(!shortcut_a.consumed && shortcut_a.ui_actions().next().is_none());
    let tab_after = host.key_event(&key_tab, 5_000_000);
    assert!(tab_after.consumed, "Tab must traverse controls after AT menu completion");
    assert_ne!(host.focused_a11y_node(), Some(crate::a11y::LAYER_BLEND_NODE_ID));
    assert!(host.focused_a11y_node().is_some());

    let menu_rect = host.target_rect(TargetQuery::MainMenu).expect("main header menu");
    let menu_pt = [menu_rect.x + menu_rect.width * 0.5, menu_rect.y + menu_rect.height * 0.5];
    let open_main = host.pointer_event(ContactPhase::Down, PointerButton::Primary, menu_pt, viewport, 10_000_000);
    assert!(open_main.popup_changed && host.active_menu_popup().is_some());
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, menu_pt, viewport, 11_000_000);
    assert!(host.control_takes_key(&key_a));

    let menu_item = |host: &mut WorkspaceHost| host.build_accessibility_tree().nodes.iter().find_map(|(id, node)| {
        (node.role() == Role::MenuItem && !node.is_disabled() && node.supports_action(Action::Click)).then_some(*id)
    }).expect("published clickable menu item");
    let removed_item = menu_item(&mut host);
    let mut snap_no_menu = (*snap).clone();
    let mut layout_snap = (*snap_no_menu.layout).clone();
    for zone in &mut layout_snap.workspace.layout.header.zones {
        zone.retain(|e| !matches!(e.item, layer_ui::HeaderItem::Menu | layer_ui::HeaderItem::MenuLabels));
    }
    snap_no_menu.layout = Arc::new(layout_snap);
    host.update_snapshot(Arc::new(snap_no_menu), 12_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 12_000_000);
    assert!(host.target_rect(TargetQuery::MainMenu).is_none(), "opener button must be removed");
    assert!(host.active_menu_popup().is_none());
    assert!(!host.control_takes_key(&key_a));
    assert_eq!(host.focused_a11y_node(), Some(crate::a11y::DRAWING_CANVAS_NODE_ID));
    let stale = host.apply_accessibility_action(
        ActionRequest { action: Action::Click, target_tree: TreeId::ROOT, target_node: removed_item, data: None }, 12_100_000,
    );
    assert!(!stale.consumed && stale.ui_actions().next().is_none());
    assert!(host.open_menu_popup(layer_ui::ApplicationMenu::Edit, menu_rect, 12_200_000));
    let item_node = menu_item(&mut host);
    assert_ne!(item_node, removed_item);
    let picked2 = host.apply_accessibility_action(
        ActionRequest { action: Action::Click, target_tree: TreeId::ROOT, target_node: item_node, data: None },
        13_000_000,
    );
    assert!(picked2.consumed && picked2.popup_changed);
    assert!(host.active_menu_popup().is_none());
    assert_eq!(host.focused_a11y_node(), Some(crate::a11y::DRAWING_CANVAS_NODE_ID));
    assert!(!host.control_takes_key(&key_a));
    let shortcut_a2 = host.key_event(&key_a, 14_000_000);
    assert!(!shortcut_a2.consumed && shortcut_a2.ui_actions().next().is_none());
    let tab_after2 = host.key_event(&key_tab, 15_000_000);
    assert!(!tab_after2.consumed, "Tab with canvas focus after an openerless menu belongs to the shortcut map");
    assert_eq!(host.focused_a11y_node(), Some(crate::a11y::DRAWING_CANVAS_NODE_ID));
}

fn with_layers_header_drawer(snap: Arc<UiSnapshot>) -> Arc<UiSnapshot> {
    let mut s = (*snap).clone();
    let mut cust = (*s.customization).clone();
    cust.drawer = Some(layer_ui::ContentDrawer {
        layer_properties: None,
        tool_set: None,
        sets_column: false,
        anchor: layer_ui::DrawerAnchor::Header { id: s.layout.workspace.layout.header.entries().next().expect("header item").id },
        dismissal: layer_ui::DrawerDismissal::OutsideContact,
        tabs: None,
        columns: vec![vec![Panel::Layers]],
        compact: false,
    });
    s.customization = Arc::new(cust);
    Arc::new(s)
}

#[test]
fn a_panel_copy_mounted_while_another_is_drawn_takes_the_primary_ids_and_hands_them_back() {
    let viewport = [1280.0_f32, 720.0_f32];
    let mut session = test_session();
    if let Some(group) = session.state().workspace.layout.panel_group(Panel::Layers) {
        let _ = session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Layers });
    }
    let base = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let primary = |host: &mut WorkspaceHost, snap: Arc<UiSnapshot>, now: u64| {
        host.update_snapshot(snap, now);
        host.build_scene(viewport, 1.0, Some(true), now);
        host.build_scene(viewport, 1.0, Some(true), now + 500_000_000);
        let lists: Vec<_> = host.build_accessibility_tree().nodes.into_iter()
            .filter_map(|(id, node)| (id == crate::a11y::LAYERS_LIST_NODE_ID).then(|| node.bounds()).flatten()).collect();
        let layout = host.latest_layout();
        let mut owners: Vec<_> = layout.hits.iter_entries().filter_map(|(rect, _, owner, hit)| match (owner, layout.parts.panel(*hit)) {
            (crate::hit::ComponentKey::Panel(slot, Panel::Layers), Some((_, crate::panels::PanelPart::LayerRow { .. })))
                if lists.iter().any(|list| list.contains(accesskit::Point::new(f64::from(rect.x + rect.width * 0.5), f64::from(rect.y + rect.height * 0.5)))) =>
                Some(matches!(slot, crate::hit::PanelSlot::Drawer(_))),
            _ => None,
        }).collect();
        owners.dedup();
        (lists.len(), owners)
    };
    assert_eq!(primary(&mut host, Arc::clone(&base), 0), (1, vec![false]));
    assert_eq!(primary(&mut host, with_layers_header_drawer(Arc::clone(&base)), 1_000_000_000), (1, vec![true]), "the drawer copy takes over");
    assert_eq!(primary(&mut host, base, 2_000_000_000), (1, vec![false]), "the group copy takes it back");
}

#[test]
fn single_inline_rename_editor_when_layers_panel_visible_in_group_and_drawer() {
    use accesskit::Role;

    let viewport = [1280.0_f32, 720.0_f32];
    let mut session = test_session();
    if let Some(group) = session.state().workspace.layout.panel_group(Panel::Layers) {
        let _ = session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Layers });
    }
    let layer_id = session.state().layers[0].id;
    let base_snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let with_drawer = with_layers_header_drawer;

    let snap0 = with_drawer(Arc::clone(&base_snap));
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(Arc::clone(&snap0), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 500_000_000);

    let layer_rows = |h: &WorkspaceHost| -> Vec<(crate::hit::PanelSlot, ctk::MountId, ctk_scene::Rect)> {
        h.latest_layout().hits
            .iter_entries()
            .filter_map(|(&rect, _, &owner, &hit)| match (owner, h.latest_layout().parts.panel(hit)) {
                (
                    crate::hit::ComponentKey::Panel(slot, Panel::Layers),
                    Some((Panel::Layers, crate::panels::PanelPart::LayerRow { id, .. })),
                ) if id == layer_id => Some((slot, hit.mount, rect)),
                _ => None,
            })
            .collect()
    };
    let rows0 = layer_rows(&host);
    assert_eq!(rows0.len(), 2, "expected both group and drawer Layers rows: {rows0:?}");
    let group_row = rows0
        .iter()
        .copied()
        .find(|(s, _, _)| matches!(s, crate::hit::PanelSlot::Group(_)))
        .expect("group row");
    let drawer_row = rows0
        .iter()
        .copied()
        .find(|(s, _, _)| matches!(s, crate::hit::PanelSlot::Drawer(_)))
        .expect("drawer row");
    assert_ne!(group_row.1, drawer_row.1);

    let base_text_inputs = host
        .build_accessibility_tree()
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::TextInput)
        .count();
    let rename_editors = |tree: &accesskit::TreeUpdate| -> Vec<accesskit::NodeId> {
        tree.nodes
            .iter()
            .filter(|(_, n)| {
                n.role() == Role::TextInput && n.author_id().is_some_and(|a| a.ends_with("-rename"))
            })
            .map(|(id, _)| *id)
            .collect()
    };
    assert!(rename_editors(&host.build_accessibility_tree()).is_empty());

    let _ = session.dispatch(UiAction::Layer { action: LayerAction::BeginRename { id: layer_id } }).unwrap();
    let snap1 = with_drawer(snap_from(&mut session, Some(&base_snap), 2));
    assert!(host.update_snapshot(Arc::clone(&snap1), 600_000_000));
    let _ = host.build_scene(viewport, 1.0, Some(true), 600_000_000);

    let tree1 = host.build_accessibility_tree();
    assert_eq!(
        tree1.nodes.iter().filter(|(_, n)| n.role() == Role::TextInput).count(),
        base_text_inputs + 1
    );
    assert_eq!(rename_editors(&tree1), vec![crate::a11y::LAYER_RENAME_NODE_ID]);
    assert_eq!(host.focused_a11y_node(), Some(crate::a11y::LAYER_RENAME_NODE_ID));

    let rename_hits1: Vec<_> = host
        .latest_layout().hits
        .iter_entries()
        .filter_map(|(&rect, _, _, &hit)| match host.latest_layout().parts.panel(hit) {
            Some((Panel::Layers, crate::panels::PanelPart::LayerRenameInput { id })) if id == layer_id => {
                Some((hit.mount, rect))
            }
            _ => None,
        })
        .collect();
    assert_eq!(rename_hits1.len(), 1);
    assert_eq!(rename_hits1[0].0, group_row.1);

    let ime1 = host.ime_state();
    assert!(ime1.enabled);
    let box1 = rename_hits1[0].1;
    assert!(
        ime1.cursor_rect.x >= box1.x - 1.0
            && ime1.cursor_rect.x <= box1.max_x() + 1.0
            && ime1.cursor_rect.y >= box1.y - 1.0
            && ime1.cursor_rect.y <= box1.max_y() + 1.0,
        "IME cursor {:?} must match single owner mount rename box {:?}",
        ime1.cursor_rect,
        box1
    );

    let pre = host.ime_event(
        &ctk::ImeEvent {
            preedit: Some("仮".into()),
            preedit_cursor: Some((0, "仮".len() as i32)),
            ..Default::default()
        },
        610_000_000,
    );
    assert!(pre.consumed && host.ime_state().composing);
    let com = host.ime_event(&ctk::ImeEvent { commit: Some("背景".into()), ..Default::default() }, 620_000_000);
    assert!(com.consumed);
    let enter = host.key_event(
        &ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: ctk::KeyModifiers::default(),
        },
        630_000_000,
    );
    assert!(enter.consumed && host.layer_rename_text().is_none() && !host.ime_state().enabled);
    assert!(enter.ui_actions().any(|a| matches!(
        a,
        UiAction::Layer { action: LayerAction::Rename { id, name } } if *id == layer_id && name == "背景"
    )));
    for act in enter.into_ui_actions() {
        let _ = session.dispatch(act).unwrap();
    }
    let snap2 = with_drawer(snap_from(&mut session, Some(&snap1), 3));
    host.update_snapshot(Arc::clone(&snap2), 640_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 640_000_000);
    let tree2 = host.build_accessibility_tree();
    assert!(rename_editors(&tree2).is_empty());
    assert_eq!(tree2.nodes.iter().filter(|(_, n)| n.role() == Role::TextInput).count(), base_text_inputs);

    let drawer_pt = [drawer_row.2.x + drawer_row.2.width * 0.5, drawer_row.2.y + drawer_row.2.height * 0.5];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, drawer_pt, viewport, 700_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, drawer_pt, viewport, 710_000_000);
    let dbl = host.pointer_event(ContactPhase::Down, PointerButton::Primary, drawer_pt, viewport, 760_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, drawer_pt, viewport, 770_000_000);
    assert!(dbl.ui_actions().any(|a| matches!(
        a,
        UiAction::Layer { action: LayerAction::BeginRename { id } } if *id == layer_id
    )));
    for act in dbl.into_ui_actions() {
        let _ = session.dispatch(act).unwrap();
    }
    let snap3 = with_drawer(snap_from(&mut session, Some(&snap2), 4));
    host.update_snapshot(Arc::clone(&snap3), 780_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 780_000_000);

    let drawer_rename_node = ctk::a11y::keyed_node(crate::a11y::LAYER_RENAME_NODE_ID.0, drawer_row.1);
    let tree3 = host.build_accessibility_tree();
    assert_eq!(
        tree3.nodes.iter().filter(|(_, n)| n.role() == Role::TextInput).count(),
        base_text_inputs + 1
    );
    assert_eq!(rename_editors(&tree3), vec![drawer_rename_node]);
    assert_eq!(host.focused_a11y_node(), Some(drawer_rename_node));

    let rename_hits3: Vec<_> = host
        .latest_layout().hits
        .iter_entries()
        .filter_map(|(&rect, _, _, &hit)| match host.latest_layout().parts.panel(hit) {
            Some((Panel::Layers, crate::panels::PanelPart::LayerRenameInput { id })) if id == layer_id => {
                Some((hit.mount, rect))
            }
            _ => None,
        })
        .collect();
    assert_eq!(rename_hits3.len(), 1);
    assert_eq!(rename_hits3[0].0, drawer_row.1);

    let ime3 = host.ime_state();
    assert!(ime3.enabled);
    let box3 = rename_hits3[0].1;
    assert!(
        ime3.cursor_rect.x >= box3.x - 1.0
            && ime3.cursor_rect.x <= box3.max_x() + 1.0
            && ime3.cursor_rect.y >= box3.y - 1.0
            && ime3.cursor_rect.y <= box3.max_y() + 1.0,
        "drawer-invoked IME cursor {:?} must match drawer rename box {:?}",
        ime3.cursor_rect,
        box3
    );

    let esc = host.key_event(
        &ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: ctk::KeyModifiers::default(),
        },
        790_000_000,
    );
    assert!(esc.consumed && host.layer_rename_text().is_none() && !host.ime_state().enabled);
    assert!(esc.ui_actions().any(|a| matches!(a, UiAction::Layer { action: LayerAction::CancelRename })));
    for act in esc.into_ui_actions() {
        let _ = session.dispatch(act).unwrap();
    }
    let snap4 = with_drawer(snap_from(&mut session, Some(&snap3), 5));
    host.update_snapshot(Arc::clone(&snap4), 800_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 800_000_000);
    let tree4 = host.build_accessibility_tree();
    assert!(rename_editors(&tree4).is_empty());
    assert_eq!(tree4.nodes.iter().filter(|(_, n)| n.role() == Role::TextInput).count(), base_text_inputs);
}

fn p6_show_panel(session: &mut UiSession<DummyRenderer>, panel: Panel) {
    session.dispatch(UiAction::Customize {
        action: CustomizationAction::SetPanelVisible { panel, visible: true },
    }).unwrap();
    if let Some(group) = session.state().workspace.layout.panel_group(panel) {
        session.dispatch(UiAction::SelectPanelTab { group, panel }).unwrap();
    }
}

#[test]
fn mounted_color_readout_exposes_each_complete_reading_once() {
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Color);
    let viewport = [1600., 1000.];
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    for time in [0, 1] {
        if time == 1 {
            session.dispatch(UiAction::Color { action: layer_ui::ColorAction::ToggleReadout }).unwrap();
        }
        let snap = apply_host_measurements(&mut session, viewport, 1., time + 1);
        let colors = &snap.brush.colors;
        let values = colors.readout_text();
        let expected = [colors.readout_label(), &values[0], &values[1], &values[2]];
        host.update_snapshot(snap.clone(), time);
        let (frame, inventory) = host.build_scene_with_inventory(viewport, 1., Some(true), time);
        let tree = host.build_accessibility_tree();
        let button = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("color-readout")).unwrap();
        let bounds = non_empty_bounds(&button.1);
        let in_readout = |r: accesskit::Rect| bounds.contains(accesskit::Point::new((r.x0 + r.x1) / 2., (r.y0 + r.y1) / 2.));
        let labels: Vec<_> = tree.nodes.iter().filter(|(_, n)| n.role() == accesskit::Role::Label
            && n.bounds().is_some_and(in_readout)).collect();
        assert_eq!(labels.len(), 4, "complete accessible labels for {expected:?}");
        for (id, text) in ["color-readout-caption", "color-readout-0", "color-readout-1", "color-readout-2"].into_iter().zip(expected) {
            let (_, node) = labels.iter().copied().find(|(_, n)| n.author_id() == Some(id)).unwrap();
            assert_eq!(node.label(), Some(text));
            assert_eq!(node.value(), Some(text));
        }
        let color = &inventory.panels["Color"];
        let mut observed: Vec<_> = color.elements.iter().filter(|el| el.kind == crate::inventory::ElementKind::TextRun
            && in_readout(ctk::a11y::ak_rect(ctk_scene::Rect::from_array(el.rect)))).filter_map(|el| el.text.as_deref()).collect();
        observed.extend(inventory.text_runs.iter().filter(|run| in_readout(ctk::a11y::ak_rect(ctk_scene::Rect::from_array(run.rect)))).map(|run| run.text.as_str()));
        observed.sort_unstable();
        let mut wanted = expected;
        wanted.sort_unstable();
        assert_eq!(observed, wanted);
        let painted: String = frame.scene.text_runs_in_view().filter(|(run, rect)| in_readout(ctk::a11y::ak_rect(*rect))
            && run.rotation != ctk_scene::Rotation::IDENTITY).map(|(run, _)| run.text.as_ref()).collect();
        assert_eq!(painted, values.concat());
    }
}

#[test]
fn color_readout_concave_press_release_cancel_and_accessibility_share_button() {
    use layer_ui::{ColorAction, ColorPanelLayout};
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Color);
    let viewport = [1600., 1000.];
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let snap = apply_host_measurements(&mut session, viewport, 1., 1);
    let description = snap.brush.colors.picker_description_localized(
        layer_core::color::RgbSpace::Srgb, snap.is_float_document, &snap.settings.localization,
    );
    host.update_snapshot(snap, 0);
    host.build_scene(viewport, 1., Some(true), 0);
    let tree = host.build_accessibility_tree();
    let (node, button) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("color-readout")).expect("mounted readout");
    assert_invocable_button(button, &description);
    assert_eq!(button.label(), Some(description.as_str()));
    let node = *node;
    let bounds = non_empty_bounds(button);
    let rect = [bounds.x0 as f32, bounds.y0 as f32, (bounds.x1 - bounds.x0) as f32, (bounds.y1 - bounds.y0) as f32];
    let corner = [rect[0] + 4., rect[1] + 4.];
    let cutout = [rect[0] + rect[2] - 4., rect[1] + rect[3] - 4.];
    assert!(ColorPanelLayout::readout_contains(rect, corner));
    assert!(!ColorPanelLayout::readout_contains(rect, cutout));
    let toggles = |out: &crate::UiEventOutcome| out.ui_actions().filter(|a| matches!(a, UiAction::Color { action: ColorAction::ToggleReadout })).count();
    let pointer = |host: &mut WorkspaceHost, phase, pos, t| host.pointer_event(phase, PointerButton::Primary, pos, viewport, t);
    assert_eq!(toggles(&pointer(&mut host, ContactPhase::Down, corner, 1_000_000)), 0);
    assert_eq!(toggles(&pointer(&mut host, ContactPhase::Cancel, corner, 2_000_000)), 0);
    assert_eq!(toggles(&pointer(&mut host, ContactPhase::Down, corner, 3_000_000)), 0);
    assert_eq!(toggles(&pointer(&mut host, ContactPhase::Up, cutout, 4_000_000)), 0);
    assert_eq!(toggles(&pointer(&mut host, ContactPhase::Down, corner, 5_000_000)), 0);
    assert_eq!(toggles(&pointer(&mut host, ContactPhase::Up, corner, 6_000_000)), 1);
    assert_eq!(toggles(&a11y_click(&mut host, node, 7_000_000)), 1);
    let _ = a11y_action(&mut host, accesskit::Action::Focus, node, None, 8_000_000);
    let enter = KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: Default::default() };
    assert_eq!(toggles(&host.key_event(&enter, 9_000_000)), 1);
    assert_eq!(toggles(&pointer(&mut host, ContactPhase::Down, cutout, 10_000_000)), 0);
    assert_eq!(toggles(&pointer(&mut host, ContactPhase::Up, cutout, 11_000_000)), 0);
}

#[test]
fn p6_properties_filter_button_opens_shared_menu_not_workspace_edit() {
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Properties);
    let menu = session.state().layer_properties.add_filter.clone().expect("paint layer filter menu");
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(apply_host_measurements(&mut session, [1600.0, 1000.0], 1.0, 1), 0);
    let (_, inv) = host.build_scene_with_inventory([1600.0, 1000.0], 1.0, Some(true), 0);
    let button = inv.panels["Properties"].elements.iter().find(|e| e.kind == ElementKind::MenuButton && e.text.as_deref() == Some(menu.title.as_str())).unwrap();
    let [x, y, w, h] = button.rect;
    let event = host.pointer_event(ContactPhase::Down, PointerButton::Primary, [x + w * 0.5, y + h * 0.5], [1600.0, 1000.0], 1_000_000);
    assert!(event.ui_actions().next().is_none(), "opening Add Filter must not modify the workspace");
    let popup = host.active_menu_popup().expect("shared add-filter menu");
    assert!(popup.items.iter().any(|i| menu.sections.iter().flatten().any(|s| i.label == s.label)));
    let (id, labels) = (popup.id, popup.items.iter().map(|row| row.label.clone()).collect::<Vec<_>>());
    assert!(matches!(&popup.kind, ctk::PopupKind::Menu { menu: crate::popup::AppPopupKey::PanelContext(_), .. }));
    let light = layer_ui_kit::CapyTheme::light_default();
    host.build_scene_with_theme([1600., 1000.], 1., light, 1_500_000);
    let scene = host.popup_scene(ctk::PopupSlot::Menu, None, 1.).unwrap();
    assert!(scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::Popover { fill, .. } if fill == &light.palette.popup_surface.0)));
    let popup = host.active_menu_popup().unwrap();
    assert_eq!(popup.id, id);
    assert!(popup.items.iter().map(|row| &row.label).eq(&labels));
    host.close_menu_popup();
    host.build_scene([1600.0, 1000.0], 1.0, Some(true), 2_000_000);
    let tree = host.build_accessibility_tree();
    let (node, button) = tree.nodes.iter().find(|(_, n)| {
        n.author_id().is_some_and(|id| id.starts_with("panel-menu-")) && n.label() == Some(menu.title.as_str())
    }).unwrap();
    assert_invocable_button(button, &menu.title);
    let actual = rect_center(non_empty_bounds(button));
    assert!((actual[0] - x - w * 0.5).abs() < 1.0 && (actual[1] - y - h * 0.5).abs() < 1.0);
    let at = a11y_click(&mut host, *node, 3_000_000);
    assert!(at.ui_actions().next().is_none() && host.active_menu_popup().is_some());
    host.close_menu_popup();
    host.build_scene([1600.0, 1000.0], 1.0, Some(true), 4_000_000);
    let _ = a11y_action(&mut host, accesskit::Action::Focus, *node, None, 5_000_000);
    let key = KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: Default::default() };
    let keyboard = host.key_event(&key, 6_000_000);
    assert!(keyboard.ui_actions().next().is_none() && host.active_menu_popup().is_some());
}

#[test]
fn touch_palette_browser_opens_without_ime_and_explicit_field_contact_can_edit_and_dismiss() {
    let mut h = A11yHarness::on(Platform::Ios);
    h.host.set_accessibility_active(true);
    p6_show_panel(&mut h.session, Panel::Palettes);
    h.sync(vec![]);
    assert!(!h.host.ime_state().enabled);
    let footer = rect_center(non_empty_bounds(h.tree().req("palette-chooser").1));
    let tap = |h: &mut A11yHarness, at| {
        let mut actions: Vec<_> = h.touch(1, ContactPhase::Down, at).into_ui_actions().collect();
        actions.extend(h.touch(1, ContactPhase::Up, at).into_ui_actions());
        h.sync(actions);
    };
    tap(&mut h, footer);
    let tree = h.tree();
    let (search, field) = tree.0.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::SearchInput && n.label() == Some("Find a palette")).expect("palette browser opened");
    assert_ne!(tree.focus(), *search);
    assert!(!h.host.ime_state().enabled, "opening a browser on iPad must not open the keyboard");
    let point = rect_center(non_empty_bounds(field));
    tap(&mut h, point);
    assert_eq!(h.tree().focus(), *search);
    assert!(h.host.ime_state().enabled, "tapping the field enables text input");
    let time = h.tick();
    let outcome = h.host.focus_canvas(time);
    h.sync(outcome.into_ui_actions());
    assert!(!h.host.ime_state().enabled);
    tap(&mut h, footer);
    assert!(!h.host.ime_state().enabled);
    assert!(!h.tree().0.nodes.iter().any(|(id, _)| id == search));
    tap(&mut h, footer);
    assert!(!h.host.ime_state().enabled, "reopening must not restore the keyboard");
}

#[test]
fn palette_footer_opens_searchable_mounted_choices_and_returns_focus_after_selection() {
    let mut h = A11yHarness::windows();
    p6_show_panel(&mut h.session, Panel::Palettes);
    for i in 0..32 {
        h.session.dispatch(UiAction::Color { action: layer_ui::ColorAction::Library {
            action: layer_ui::ColorLibraryAction::CreatePalette { name: format!("Brush study {i}") }
        }}).unwrap();
    }
    h.sync(vec![]);
    let palette = h.session.state().color_library.active_palette().name.clone();
    let other = h.session.state().color_library.palettes.iter().find(|p| p.name != palette).unwrap().clone();
    let opener = h.tree().0.nodes.into_iter().find(|(_, n)| n.role() == accesskit::Role::Button && n.label() == Some(&palette)).unwrap();
    let footer = non_empty_bounds(&opener.1);
    let at = rect_center(footer);
    h.pointer(ContactPhase::Down, at);
    h.pointer(ContactPhase::Up, at);
    h.host.build_scene(h.viewport, 1., Some(true), 10_000_000);
    assert!(h.host.active_menu_popup().is_none(), "GTK opens the palette browser over the swatches");
    let tree = h.tree();
    let search = tree.0.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::SearchInput && n.label() == Some("Find a palette")).unwrap().0;
    assert_eq!(search, tree.focus());
    assert_eq!(footer, non_empty_bounds(tree.req("palette-chooser").1));
    let choices = |h: &A11yHarness| h.tree().0.nodes.into_iter().filter(|(_, n)| n.author_id().is_some_and(|id| id.starts_with("palette-choice-"))).count();
    assert!(choices(&h) > 1);
    let point = rect_center(non_empty_bounds(&tree.0.nodes.iter().find(|(id, _)| *id == search).unwrap().1));
    let list_key = h.host.direct_scroll_targets().into_iter().find(|target| {
        target.viewport_rect.contains([point[0], target.viewport_rect.y + 1.]) && target.viewport_rect.y < at[1] &&
            target.viewport_rect.y > point[1] && target.max_scroll_y > 0.
    }).expect("overflowing native palette choices share a direct scrollbar").key;
    let add_label = h.session.localization().text(layer_ui::MessageId::NATIVE_PALETTES_NEW_IMPORT);
    let add = tree.0.nodes.iter().find(|(_, n)| n.label() == Some(add_label.as_ref())).unwrap().0;
    h.click(add);
    assert!(h.host.active_menu_popup().unwrap().items.iter().any(|item| matches!(item.action,
        Some(UiAction::PaletteCommand { command: layer_ui::PaletteCommand::ImportPalette, .. }))));
    assert!(h.host.close_menu_popup());
    h.host.build_scene(h.viewport, 1., Some(true), 15_000_000);
    h.set_val(search, accesskit::ActionData::Value("no such palette here".into()));
    let frame = h.host.build_scene(h.viewport, 1., Some(true), 20_000_000);
    assert_eq!(choices(&h), 0);
    assert!(h.host.direct_scroll_targets().iter().all(|target| target.key != list_key || target.max_scroll_y == 0.));
    assert!(frame.scene.text_runs_in_view().any(|(r, _)| &*r.text == "No matching palettes"));
    h.set_val(search, accesskit::ActionData::Value(other.name.clone().into()));
    h.host.build_scene(h.viewport, 1., Some(true), 30_000_000);
    assert_eq!(choices(&h), 1);
    let row = h.tree().invocable(&format!("palette-choice-{}", other.id)).0;
    h.a11y(accesskit::Action::ShowContextMenu, row, None);
    assert!(h.host.active_menu_popup().unwrap().items.iter().any(|item| matches!(item.action,
        Some(UiAction::PaletteCommand { command: layer_ui::PaletteCommand::RenamePalette { id }, .. }) if id == other.id)));
    assert!(h.host.close_menu_popup());
    h.host.build_scene(h.viewport, 1., Some(true), 40_000_000);
    let center = rect_center(non_empty_bounds(h.tree().invocable(&format!("palette-choice-{}", other.id)).1));
    h.pointer(ContactPhase::Down, center);
    let selected = h.pointer(ContactPhase::Up, center);
    h.sync(selected.into_ui_actions());
    assert_eq!(h.session.state().color_library.active, other.id);
    assert_eq!(choices(&h), 0);
    assert_eq!(h.tree().focus(), opener.0);
    h.click_sync(opener.0);
    assert_eq!(h.tree().0.nodes.iter().find(|(node, _)| *node == search).unwrap().1.value(), Some(other.name.as_str()));
    assert_eq!(choices(&h), 1);
    assert!(h.key(ctk::text_edit::KEYSYM_ESCAPE, "", KeyModifiers::default()).consumed);
    h.host.build_scene(h.viewport, 1., Some(true), 60_000_000);
    assert_eq!(h.tree().focus(), opener.0);
    assert_eq!(choices(&h), 0);
}

#[test]
fn p6_palette_scroll_reaches_last_swatch_and_dispatches_its_id() {
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_ui::{ColorAction, ColorLibraryAction, PaletteGridLayout};
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Palettes);
    let palette = session.state().color_library.active;
    for i in 0..240 {
        let color = RgbColor::new(RgbSpace::Srgb, [i as f32 / 240.0, 0.25, 0.5, 1.0]).unwrap();
        session.dispatch(UiAction::Color { action: ColorAction::Library {
            action: ColorLibraryAction::Store { palette, name: format!("test swatch {i}"), color },
        }}).unwrap();
    }
    let library = &session.state().color_library;
    let active = library.palettes.iter().find(|p| p.id == palette).unwrap();
    let idx = active.swatches.len() - 1;
    let id = active.swatches[idx].id;
    let mut host = WorkspaceHost::new();
    host.update_snapshot(apply_host_measurements(&mut session, [1600.0, 1000.0], 1.0, 1), 0);
    let (_, inv) = host.build_scene_with_inventory([1600.0, 1000.0], 1.0, Some(true), 0);
    let [x, y, w, h] = inv.panels["Palettes"].rect;
    let panel = ctk_scene::Rect::new(x, y, w, h);
    let scroll = host.direct_scroll_targets().into_iter().find(|s| panel.contains([s.viewport_rect.x + 1.0, s.viewport_rect.y + 1.0]) && s.max_scroll_y > 100.0).expect("palette grid scroll");
    assert!(host.sync_scroll_offset(scroll.key, scroll.max_scroll_y));
    host.build_scene([1600.0, 1000.0], 1.0, Some(true), 1_000_000);
    let grid = PaletteGridLayout::new(scroll.viewport_rect.width.round() as i32);
    let cell = grid.cell(idx);
    let pos = [scroll.viewport_rect.x + cell.x + cell.width * 0.5, scroll.viewport_rect.y + cell.y + cell.height * 0.5 - scroll.max_scroll_y];
    assert!(scroll.viewport_rect.contains(pos));
    host.pointer_event(ContactPhase::Down, PointerButton::Primary, pos, [1600.0, 1000.0], 2_000_000);
    let event = host.pointer_event(ContactPhase::Up, PointerButton::Primary, pos, [1600.0, 1000.0], 3_000_000);
    assert!(event.ui_actions().any(|a| matches!(a, UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id: selected } } } if *selected == id)));
}

#[test]
fn p6_proof_pending_print_and_external_off_follow_shared_mode() {
    use layer_core::color::{ColorProfile, ProofRecipe, RenderingIntent, RgbSpace};
    use layer_ui::proof_panel::{PrintProofEdit, PrintProofControl};
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Proof);
    session.select_proof_mode(layer_ui::ProofMode::Print).unwrap();
    let vp = [1600., 1000.];
    let snapshot = apply_host_measurements(&mut session, vp, 1.0, 1);
    assert_eq!(snapshot.proof_mode, layer_ui::ProofMode::Print);
    assert!(!snapshot.soft_proof);
    let loc = &snapshot.settings.localization;
    let copy = layer_ui::color_feature_copy::ProofCopy::new(loc);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(snapshot.clone(), 0);
    let (_, inv) = host.build_scene_with_inventory(vp, 1.0, Some(true), 0);
    for control in PrintProofControl::ALL {
        let label = control.localized_label(loc);
        assert!(inv.panels["Proof"].elements.iter().any(|e| e.text.as_deref() == Some(label.as_ref())), "{control:?} mounted");
    }
    let tree = host.build_accessibility_tree();
    let (profile, _) = tree.nodes.iter().find(|(_, n)| n.label() == Some(copy.profile_choice.as_ref())).unwrap();
    assert!(a11y_click(&mut host, *profile, 1).popup_changed);
    let popup = host.active_menu_popup().unwrap();
    let item = popup.items.iter().find(|item| matches!(item.action, Some(UiAction::PrintProof { edit: PrintProofEdit::Profile { space: RgbSpace::Srgb }, .. }))).unwrap();
    let out = host.popup_pointer_click(host.menu_row_center(item.rect));
    assert!(out.ui_actions().any(|a| matches!(a, UiAction::PrintProof { document_epoch, edit: PrintProofEdit::Profile { space: RgbSpace::Srgb }, .. } if *document_epoch == snapshot.document.document_file.epoch)));
    let mut proof = ProofRecipe::new("Printer".into(), ColorProfile::Builtin(RgbSpace::Srgb));
    proof.conversion.intent = RenderingIntent::AbsoluteColorimetric;
    proof.conversion.black_point_compensation = false;
    session.set_proof_recipe(Some(proof)).unwrap();
    let next = snap_from(&mut session, Some(&snapshot), 2);
    host.update_snapshot(next.clone(), 2);
    host.build_scene(vp, 1., Some(true), 2);
    let tree = host.build_accessibility_tree();
    let (_, bpc) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("proof-bpc")).unwrap();
    assert_eq!(bpc.role(), accesskit::Role::CheckBox);
    assert!(!bpc.supports_action(accesskit::Action::Click), "absolute proof disables BPC");
    let (gamut, _) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("proof-gamut-warning")).unwrap();
    assert!(a11y_click(&mut host, *gamut, 3).ui_actions().any(|a| matches!(a, UiAction::Invoke { command: CommandId::GamutWarning })));
    session.select_proof_mode(layer_ui::ProofMode::Off).unwrap();
    host.update_snapshot(snap_from(&mut session, Some(&next), 3), 1_000_000);
    let (_, inv) = host.build_scene_with_inventory(vp, 1.0, Some(true), 1_000_000);
    assert!(!inv.panels["Proof"].elements.iter().any(|e| e.text.as_deref() == Some(copy.profile.as_ref()) || e.text.as_deref() == Some(copy.sdr_unavailable.as_ref())));
}

#[test]
fn layer_opacity_popover_binds_only_the_current_mount_layer_and_owner_receipt() {
    let vp = [1440., 900.];
    let (mut session, mut host, _) = drawing_panel_fixture(WorkspacePreset::Illustrator);
    let mut snap = (*apply_host_measurements(&mut session, vp, 1., 1)).clone();
    let layer = snap.document.layer_tools.editing_layer.as_ref().unwrap().id;
    let mount = host.latest_layout().hits.iter().find_map(|(_, hit)|
        matches!(host.latest_layout().parts.panel(*hit), Some((Panel::Layers, PanelPart::LayerRow { id, .. })) if id == layer).then_some(hit.mount)).unwrap();
    let publish = |host: &mut WorkspaceHost, snap: &mut UiSnapshot, surface, time| {
        let doc = Arc::make_mut(&mut snap.document);
        doc.layer_tools.opacity_popup = Some(layer);
        doc.layer_tools.opacity_surface = surface;
        doc.layer_tools.opacity_generation = time;
        host.update_snapshot(Arc::new(snap.clone()), time);
        host.build_native_scene(vp, 1., Some(false), time).scene.hit_regions.1
    };
    assert!(publish(&mut host, &mut snap, 0, 1).is_none());
    assert!(!host.dismiss_transient(None).consumed);
    let receipt = publish(&mut host, &mut snap, ctk::hash_key(mount), 2).expect("matching mounted layer opens its opacity number");
    let native = host.popup_surface(ctk::PopupSlot::Menu, Some(false), 1.).unwrap();
    assert!(!native.grab && host.popup_scene(ctk::PopupSlot::Menu, Some(false), 1.).unwrap().hit_regions == Default::default());
    let tree = host.build_accessibility_tree();
    let in_popup = |name| tree.nodes.iter().filter(move |(_, node)| node.author_id() == Some(name)
        && node.bounds().is_some_and(|r| receipt.bounds.contains([((r.x0+r.x1)*0.5) as f32, ((r.y0+r.y1)*0.5) as f32])));
    assert_eq!(in_popup("layer-opacity").count(), 1);
    let slider = in_popup("layer-opacity-slider").next().unwrap().0;
    let mut parts = 0;
    for (rect, hit) in host.latest_layout().hits.iter().filter(|(_, hit)| hit.mount == mount) {
        if matches!(host.latest_layout().parts.panel(*hit), Some((_, PanelPart::Slider { id: crate::SliderId::LayerOpacity(id), .. }
            | PanelPart::NumericReadout { id: crate::SliderId::LayerOpacity(id), .. })) if id == layer) {
            assert!(receipt.bounds.contains([rect.x+rect.width*0.5, rect.y+rect.height*0.5]));
            parts += 1;
        }
    }
    assert_eq!(parts, 2, "one live slider and one live readout on this mount");
    let value = a11y_action(&mut host, accesskit::Action::SetValue, slider, Some(accesskit::ActionData::NumericValue(0.37)), 3);
    assert!(value.ui_actions().any(|a| matches!(a, UiAction::SetLayerOpacity { id: Some(id), opacity } if *id == layer && (*opacity-0.37).abs()<0.001)));
    let next = publish(&mut host, &mut snap, ctk::hash_key(mount), 4).unwrap();
    assert_ne!(receipt.generation, next.generation);
    assert!(!host.dismiss_native_menu(native.id).consumed);
    assert!(!host.dismiss_transient(Some(receipt.generation)).consumed);
    assert!(host.dismiss_transient(Some(next.generation)).ui_actions().any(|a|
        matches!(a, UiAction::Layer { action: LayerAction::CloseOpacity { generation: Some(4) } })));
    let escape = KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default() };
    let closed = host.key_event(&escape, 5);
    assert!(closed.ui_actions().any(|a| matches!(a, UiAction::Layer { action: LayerAction::CloseOpacity { generation: Some(4) } })));
    assert_eq!(host.focused_a11y_node(), Some(crate::a11y::layer_row_node_id(mount, snap.document.document_file.epoch, layer)));
}

#[test]
fn mounted_scope_dropdown_uses_the_label_list_and_opener_width() {
    let vp = [1600., 1000.];
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Histogram);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(apply_host_measurements(&mut session, vp, 1., 1), 0);
    host.build_scene(vp, 1., Some(false), 0);
    let key = ctk::hash_key(("scope-source", false));
    let rect = host.latest_layout().hits.iter().find_map(|(rect, hit)|
        matches!(host.latest_layout().parts.panel(*hit), Some((Panel::Histogram, PanelPart::Menu { key: k, .. })) if k.id == key).then_some(*rect)).unwrap();
    let point = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
    host.pointer_event(ContactPhase::Down, PointerButton::Primary, point, vp, 1);
    let body = host.target_rect(TargetQuery::PopupMenu).unwrap();
    let (_, surface) = host.menu_placement().unwrap();
    let scene = host.popup_scene(ctk::PopupSlot::Menu, Some(false), 1.).unwrap();
    let labels: Vec<_> = scene.display_list.commands.iter().filter_map(|cmd| match cmd {
        DrawCmd::TextRun(run) => Some(world_rect_of_cmd(&scene, run.rect, run.transform)), _ => None,
    }).collect();
    let shadows: Vec<_> = scene.display_list.commands.iter().filter_map(|cmd| match cmd {
        DrawCmd::ShadowSdf { rect, offset, blur_radius, spread, color, .. } => {
            assert_eq!(rect.width, body.width);
            let ink = rect.shadow_bounds(*offset, *blur_radius, *spread);
            assert!(ink.max_x() <= surface.width);
            Some((offset[1], *blur_radius, *spread, color[3]))
        }
        _ => None,
    }).collect();
    assert_eq!(shadows, [(2., 14., 3., 0.05), (1., 5., 1., 0.09)]);
    assert_eq!(body.y, rect.max_y() + 6., "the stock dropdown has a gap above its list");
    assert!(body.width >= rect.width.ceil(), "popup width {} is below opener width {}", body.width, rect.width);
    assert!(labels.len() >= 2);
    assert_eq!(labels[1].y - labels[0].y, 36.);
    assert!(labels[0].x + surface.x - body.x > 19., "active source indicator precedes the label");
    assert!(!scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { .. })));
}

#[test]
fn scopes_mount_native_logarithmic_clipping_and_status_controls() {
    use layer_ui::HistogramAction;
    for (panel, prefix) in [(Panel::Histogram, "histogram"), (Panel::Waveform, "waveform")] {
        let mut session = test_session();
        p6_show_panel(&mut session, panel);
        let vp = [1600., 1000.];
        let mut snapshot = (*apply_host_measurements(&mut session, vp, 1., 1)).clone();
        let histograms = Arc::make_mut(&mut snapshot.histograms);
        let view = if panel == Panel::Histogram { &mut histograms.histogram } else { &mut histograms.waveform };
        view.status = "Exact".into();
        view.logarithmic = false;
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::new(snapshot), 0);
        let built = host.build_scene(vp, 1., Some(true), 0);
        let tree = host.build_accessibility_tree();
        let find = |name: &str| tree.nodes.iter().find(|(_, n)| n.author_id().is_some_and(|id| id == format!("{prefix}-{name}"))).unwrap();
        let (log, node) = find("log");
        let bounds = node.bounds().unwrap();
        let box_rect = ctk_scene::Rect::new(bounds.x0 as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32 - 8., 16., 16.);
        assert_eq!(find_quad_at(&built.scene, box_rect), Some(([0.; 4], 2.)), "{prefix} unchecked box");
        assert_eq!(node.role(), accesskit::Role::CheckBox);
        assert!(node.supports_action(accesskit::Action::Click) && node.toggled().is_some());
        let out = a11y_click(&mut host, *log, 1);
        assert!(out.ui_actions().any(|a| match a { UiAction::Histogram { action: HistogramAction::Logarithmic { enabled: true } } => panel == Panel::Histogram,
            UiAction::Histogram { action: HistogramAction::WaveformLogarithmic { enabled: true } } => panel == Panel::Waveform, _ => false }));
        for (name, expected) in [("shadows", HistogramAction::Shadows { enabled: true }), ("highlights", HistogramAction::Highlights { enabled: true })] {
            let (id, node) = find(name);
            assert_eq!(node.role(), accesskit::Role::Button);
            assert!(node.supports_action(accesskit::Action::Click) && node.toggled().is_some());
            assert!(a11y_click(&mut host, *id, 2).ui_actions().any(|a| matches!(a, UiAction::Histogram { action } if *action == expected)));
        }
        let (_, status) = find("status");
        let bounds = status.bounds().unwrap();
        assert!(built.scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::TextRun(run)
            if run.text.as_ref() == "Exact" && {
                let r = world_rect_of_cmd(&built.scene, run.rect, run.transform);
                (r.y + r.height * 0.5 - ((bounds.y0 + bounds.y1) * 0.5) as f32).abs() < 0.5
                    && r.height <= (bounds.y1 - bounds.y0) as f32
            })), "{prefix} status text must be centered in its footer");
        assert_eq!(status.label(), Some("Exact"));
        assert_eq!(status.role(), accesskit::Role::Label);
        assert!(!status.supports_action(accesskit::Action::Click));
    }
}

#[test]
fn p6_color_edit_uses_existing_slot_editor_request() {
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Color);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(apply_host_measurements(&mut session, [1600.0, 1000.0], 1.0, 1), 0);
    let (_, inv) = host.build_scene_with_inventory([1600.0, 1000.0], 1.0, Some(true), 0);
    let tree = host.build_accessibility_tree();
    for (slot, message) in [
        (layer_ui::ColorSlot::Foreground, layer_ui::MessageId::COMMANDS_FOREGROUND_COLOR),
        (layer_ui::ColorSlot::Background, layer_ui::MessageId::COMMANDS_BACKGROUND_COLOR),
        (layer_ui::ColorSlot::Transparent, layer_ui::MessageId::COMMANDS_TRANSPARENT_PAINT),
    ] {
        let label = session.localization().text(message);
        let hit = host.target_rect(TargetQuery::ColorSlot(slot)).unwrap();
        let (id, node) = tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::Button
            && n.label() == Some(label.as_ref()) && n.bounds() == Some(ctk::a11y::ak_rect(hit))).unwrap();
        assert!(node.supports_action(accesskit::Action::Click));
        let activation = a11y_click(&mut host, *id, 1);
        assert!(activation.ui_actions().any(|action| matches!(action,
            UiAction::Color { action: layer_ui::ColorAction::Select { slot: selected } } if *selected == slot)));
    }
    let button = inv.panels["Color"].elements.iter().find(|e| e.kind == ElementKind::Button && e.text.as_deref() == Some("document-edit-symbolic")).unwrap();
    let [x, y, w, h] = button.rect;
    host.pointer_event(ContactPhase::Down, PointerButton::Primary, [x + w * 0.5, y + h * 0.5], [1600.0, 1000.0], 1_000_000);
    let event = host.pointer_event(ContactPhase::Up, PointerButton::Primary, [x + w * 0.5, y + h * 0.5], [1600.0, 1000.0], 2_000_000);
    assert!(event.ui_actions().any(|a| matches!(a, UiAction::ColorSlotMenu { slot: layer_ui::ColorSlot::Foreground, library: false })));
}

#[test]
fn p6_property_switch_publishes_and_updates_the_real_effect_parameter() {
    use layer_core::EffectValue;
    use layer_ui::EffectAction;
    let mut h = A11yHarness::windows();
    h.session.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "photo_filter".into() } }).unwrap();
    p6_show_panel(&mut h.session, Panel::Properties);
    h.sync(vec![]);
    let props = &h.snap.document.layer_properties;
    let control = props.controls.iter().find(|c| c.key == "preserve_luminance").unwrap();
    let label = control.label.clone();
    let layer = props.layer.unwrap();
    let tree = h.tree();
    let (node, toggle) = tree.req("property-preserve_luminance");
    assert_eq!(toggle.role(), accesskit::Role::Switch);
    assert_eq!(toggle.label(), Some(label.as_str()));
    assert_eq!(toggle.toggled(), Some(accesskit::Toggled::True));
    let center = rect_center(non_empty_bounds(toggle));
    let action = UiAction::Effect { action: EffectAction::Set { layer, key: control.key.clone(), value: EffectValue::Toggle(false) } };
    assert!(h.pointer(ContactPhase::Down, center).ui_actions().next().is_none());
    assert!(h.pointer(ContactPhase::Up, center).ui_actions().eq([&action]));
    assert!(h.click(node).ui_actions().eq([&action]));
    h.click_sync(node);
    let tree = h.tree();
    assert_eq!(tree.req("property-preserve_luminance").1.toggled(), Some(accesskit::Toggled::False));
}

#[test]
fn p6_property_color_swatch_requests_the_field_and_does_not_edit_it() {
    use layer_ui::{EffectAction, PropertyKind, HostRequestKind};
    let mut session = test_session();
    session.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "solid_color".into() } }).unwrap();
    p6_show_panel(&mut session, Panel::Properties);
    let view = &session.state().layer_properties;
    let control = view.controls.iter().find(|c| matches!(c.kind, PropertyKind::Color { .. })).unwrap();
    let original = control.value.clone();
    let key = control.key.clone();
    let label = control.label.clone();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(apply_host_measurements(&mut session, [1600.0, 1000.0], 1.0, 1), 0);
    host.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);
    let tree = host.build_accessibility_tree();
    let (node, button) = tree.nodes.iter().find(|(_, n)| n.label() == Some(label.as_str()) && n.author_id().is_some_and(|id| id.starts_with("panel-action-"))).unwrap();
    assert_invocable_button(button, &label);
    let result = a11y_click(&mut host, *node, 1_000_000);
    let action = result.into_ui_actions().find(|a| matches!(a, UiAction::PropertyColorMenu { target } if target.key == key)).expect("property editor action");
    session.dispatch(action).unwrap();
    assert!(session.state().requests.iter().any(|r| matches!(&r.kind, HostRequestKind::PropertyColor { target, .. } if target.key == key)));
    assert_eq!(session.state().layer_properties.controls.iter().find(|c| c.key == key).unwrap().value, original);
}

#[test]
fn p6_row_context_selects_clicked_nonactive_layer_and_rejects_stale_receipt() {
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let active = session.state().layer_tools.editing_layer.as_ref().unwrap().id;
    let other = session.state().layers.iter().find(|l| l.id != active && !l.group && l.can_rename && l.paper.is_none()).unwrap().id;
    session.dispatch(UiAction::Layer { action: LayerAction::ToggleSelection { id: other } }).unwrap();
    let target = session.state().layers.iter().find(|l| l.id != active && l.id != other && !l.group && l.can_rename && l.paper.is_none()).unwrap().id;
    assert!(!session.state().layers.iter().find(|l| l.id == target).unwrap().selected);
    let mut host = WorkspaceHost::new();
    let initial = apply_host_measurements(&mut session, [1600.0, 1000.0], 1.0, 1);
    host.update_snapshot(initial.clone(), 0);
    host.build_scene([1600.0, 1000.0], 1.0, Some(true), 0);
    let row = host.latest_layout().hits.iter().find_map(|(r, hit)| match host.latest_layout().parts.panel(*hit) {
        Some((Panel::Layers, PanelPart::LayerRow { id, .. })) if id == target => Some(*r),
        _ => None,
    }).expect("rendered nonactive layer row");
    let at = [row.x + row.width * 0.5, row.y + row.height * 0.5];
    let down = host.secondary_click(at, 1_000_000);
    let request = down.into_ui_actions().find(|a| matches!(a, UiAction::LayerContextMenu { target: t, .. } if t.layer == target && !t.mask)).expect("clicked layer request");
    assert!(host.active_menu_popup().is_none(), "menu waits for authoritative selection");
    let seq = host.next_action_seq();
    let change = session.dispatch(request).unwrap();
    let receipt = Arc::new(initial.publish_session(&mut session, change, seq));
    assert_eq!(session.state().layer_tools.editing_layer.as_ref().unwrap().id, target);
    let model = receipt.layer_context_receipt.as_ref().unwrap();
    assert_eq!(model.target.layer, target);
    assert!(host.update_snapshot(receipt.clone(), 2_000_000));
    let popup = host.active_menu_popup().expect("clicked layer context menu");
    assert!(popup.items.iter().any(|item| model.menu.sections.iter().flatten().any(|entry| item.label == entry.label)));
    assert!(popup.items.iter().any(|item| matches!(item.action, Some(UiAction::Layer { action: LayerAction::Delete { id } }) if id == target)));
    assert!(popup.items.iter().any(|item| matches!(item.action, Some(UiAction::Layer { action: LayerAction::Clear { id } }) if id == target)));
    assert!(!popup.items.iter().any(|item| matches!(item.action, Some(UiAction::Layer { action: LayerAction::DeleteSelected }))));
    host.close_menu_popup();
    host.build_scene([1600.0, 1000.0], 1.0, Some(true), 3_000_000);
    let down = host.secondary_click(at, 4_000_000);
    let request = down.into_ui_actions().find(|a| matches!(a, UiAction::LayerContextMenu { .. })).unwrap();
    let seq = host.next_action_seq();
    let change = session.dispatch(request).unwrap();
    let mut stale = receipt.publish_session(&mut session, change, seq);
    Arc::make_mut(&mut stale.document).document_file.epoch += 1;
    host.update_snapshot(Arc::new(stale), 5_000_000);
    assert!(host.active_menu_popup().is_none(), "old document receipt must not open on the new document");
    let restored = snap_from(&mut session, Some(&receipt), host.next_action_seq());
    host.update_snapshot(restored.clone(), 6_000_000);
    host.build_scene([1600.0, 1000.0], 1.0, Some(true), 6_000_000);
    let down = host.secondary_click(at, 7_000_000);
    let request = down.into_ui_actions().find(|a| matches!(a, UiAction::LayerContextMenu { .. })).unwrap();
    let change = session.dispatch(request).unwrap();
    let snap = Arc::new(restored.publish_session(&mut session, change, host.next_action_seq()));
    host.update_snapshot(snap, 8_000_000);
    let popup = host.active_menu_popup().expect("live row menu after stale reply");
    let delete = popup.items.iter().find(|item| matches!(item.action, Some(UiAction::Layer { action: LayerAction::Delete { id } }) if id == target)).unwrap().rect;
    let point = host.menu_row_center(delete);
    let result = host.popup_pointer_click(point);
    assert!(result.ui_actions().eq([&UiAction::Layer { action: LayerAction::Delete { id: target } }]));
    session.dispatch(result.into_ui_actions().next_back().unwrap()).unwrap();
    assert!(!session.state().layers.iter().any(|l| l.id == target));
    assert!(session.state().layers.iter().any(|l| l.id == active));
    assert!(session.state().layers.iter().any(|l| l.id == other));
}

fn photo_filters_scene(filtered: bool) -> (crate::BuiltScene, crate::WorkspaceInventory, layer_ui::AdjustmentChoice) {
    let viewport = [1440., 900.];
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Photographer);
    p6_show_panel(&mut session, Panel::Adjustments);
    if filtered {
        let category = session.state().adjustments.first().unwrap().category.clone();
        session.dispatch(UiAction::FilterPicker {
            action: layer_ui::FilterPickerAction::Category { category: Some(category.clone()) },
        }).unwrap();
        assert!(session.state().adjustments.iter().all(|item| item.category == category));
    }
    let snap = apply_host_measurements(&mut session, viewport, 1., 1);
    let choice = snap.document.adjustments.first().expect("first visible filter").clone();
    let mut host = WorkspaceHost::new();
    for (index, item) in snap.document.adjustments.iter().enumerate() {
        host.set_filter_preview_texture(ctk::hash_key(item.id.as_ref()), 23_456 + index as u64);
    }
    host.update_snapshot(snap, 0);
    let (scene, inventory) = host.build_scene_with_inventory(viewport, 1., Some(true), 0);
    (scene, inventory, choice)
}

#[test]
fn photo_scroll_thumb_uses_the_native_trough_and_minimum_at_both_extents() {
    let vp = [1440., 900.];
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Photographer);
    p6_show_panel(&mut session, Panel::Adjustments);
    let snap = apply_host_measurements(&mut session, vp, 1., 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 1);
    host.build_scene(vp, 1., Some(false), 2);
    for (index, (key, native_height)) in [
        (crate::panel_ctx::scroll_keys::ADJUSTMENTS, 40.),
        (crate::panel_ctx::scroll_keys::PROPERTIES, 122.),
    ].into_iter().enumerate() {
        let scroll = *host.latest_layout().scroll_bindings.get(&key).expect("mounted panel scroller");
        let viewport = scroll.viewport_rect;
        let now = 100 + index as u64 * 100;
        host.pointer_hover(Some([viewport.x + viewport.width * 0.5, viewport.y + viewport.height * 0.5]), now);
        let built = host.build_scene(vp, 1., Some(false), now);
        let bar = built.scene.display_list.commands.iter().find_map(|cmd| {
            let DrawCmd::QuadSdf { rect, transform, .. } = cmd else { return None; };
            let r = world_rect_of_cmd(&built.scene, *rect, *transform);
            (r.x > viewport.max_x() - 12. && r.max_x() < viewport.max_x() && r.y >= viewport.y && r.y < viewport.y + 12.
                && r.width <= 8. && r.height > 15.).then_some(r)
        }).expect("painted narrow overlay indicator");
        assert_eq!([viewport.max_x() - bar.max_x(), bar.width, bar.y - viewport.y, bar.height], [2.5, 3., 9., native_height],
            "scroll {key:?}, viewport {viewport:?}, content height {}", viewport.height + scroll.max_scroll_y);
        if key == crate::panel_ctx::scroll_keys::ADJUSTMENTS {
            let pickup = [bar.x + bar.width * 0.5, bar.max_y() - 2.];
            let end = [pickup[0], pickup[1] + viewport.height - 18. - bar.height];
            host.pointer_event(ContactPhase::Down, PointerButton::Primary, pickup, vp, 10);
            assert!(host.has_pointer_capture());
            assert_eq!(host.scroll_offset(key), 0., "the painted thumb tail must grab without paging");
            host.pointer_event(ContactPhase::Move, PointerButton::Primary, end, vp, 20);
            assert!((host.scroll_offset(key) - scroll.max_scroll_y).abs() < 0.01);
            host.pointer_event(ContactPhase::Up, PointerButton::Primary, end, vp, 30);
        }
    }
}

#[test]
fn photo_filters_heading_paints_its_catalog_icon_before_the_category_name() {
    for filtered in [false, true] {
        let (scene, _, choice) = photo_filters_scene(filtered);
        let commands = &scene.scene.display_list.commands;
        let (list, preview) = commands.iter().find_map(|cmd| match cmd {
            DrawCmd::Image { rect, texture_id: 23_456, transform, .. } => Some((*transform, rect)),
            _ => None,
        }).expect("mounted filter preview");
        let heading = commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if run.transform == list && run.text == choice.category_label && run.rect.max_y() <= preview.y => Some(run),
            _ => None,
        }).expect("category heading above the first card in the scrolling list");
        let symbolic = format!("layer-{}-symbolic", choice.category_icon);
        assert!(commands.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { rect, icon, transform, .. }
            if *transform == heading.transform && (icon.as_str() == choice.category_icon || icon.as_str() == symbolic)
                && rect.max_x() + layer_ui::PANEL_GROUP_SPACING == heading.rect.x
                && rect.y < heading.rect.max_y() && rect.max_y() > heading.rect.y)),
            "missing {} icon alongside {}", choice.category_icon, choice.category_label);
    }
}

#[test]
fn photo_filters_cards_show_the_inset_preview_at_its_native_aspect_and_end_align_the_title() {
    let (scene, inventory, choice) = photo_filters_scene(false);
    let commands = &scene.scene.display_list.commands;
    let row = inventory.panels["Adjustments"].elements.iter()
        .find(|e| e.kind == ElementKind::ListRow).expect("first filter row");
    let preview = commands.iter().find_map(|cmd| match cmd {
        DrawCmd::Image { rect, texture_id: 23_456, .. } => Some(rect),
        _ => None,
    }).expect("mounted filter preview image");
    let title = commands.iter().find_map(|cmd| match cmd {
        DrawCmd::TextRun(run) if run.text == choice.label => Some(run),
        _ => None,
    }).expect("mounted filter caption");
    let panel = &inventory.panels["Adjustments"];
    let bottom = panel.rect[1] + panel.rect[3];
    let (strip, clip) = commands.iter().find_map(|cmd| {
        let DrawCmd::Image { texture_id, rect, clip: Some(id), transform, .. } = cmd else { return None; };
        let strip = world_rect_of_cmd(&scene.scene, *rect, *transform);
        (*texture_id >= 23_456 && strip.y < bottom && strip.max_y() > bottom && strip.x > panel.rect[0])
            .then(|| (strip, scene.scene.clips.resolved(*id, &scene.scene.transforms).unwrap().0))
    }).expect("painted partial filter preview");
    assert_eq!(strip.intersect(clip).max_y(), bottom, "truncated filter strip {strip:?}, clip {clip:?}");
    assert_eq!(title.align, ctk_scene::TextAlign::End);
    assert_eq!(title.font_weight, 700.);
    assert_eq!(row.rect[2] - preview.width, 2. * layer_ui::PANEL_GROUP_SPACING);
    let [w, h] = layer_render::FILTER_PREVIEW_SIZE;
    assert!((preview.height - preview.width * h as f32 / w as f32).abs() <= 1.,
        "distorted {w}×{h} preview in {preview:?}");
    assert_eq!(title.rect.y - preview.max_y(), layer_ui::PANEL_CONTROL_SPACING);
}

#[test]
fn p6_adjustment_search_opens_with_focus_and_edits_the_real_query() {
    use layer_ui::FilterPickerAction;
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Adjustments);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let first = apply_host_measurements(&mut session, viewport, 1.0, 1);
    host.update_snapshot(first.clone(), 0);
    let (_, inv) = host.build_scene_with_inventory(viewport, 1.0, Some(true), 0);
    let button = inv.panels["Adjustments"].elements.iter().find(|e| e.kind == ElementKind::Button && e.text.as_deref() == Some("system-search-symbolic")).unwrap();
    let [x, y, w, h] = button.rect;
    let point = [x + w * 0.5, y + h * 0.5];
    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, point, viewport, 1_000_000);
    assert!(down.ui_actions().next().is_none());
    let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, point, viewport, 2_000_000);
    let toggle = up.into_ui_actions().find(|a| matches!(a, UiAction::FilterPicker { action: FilterPickerAction::ToggleSearch })).expect("search toggle");
    session.dispatch(toggle).unwrap();
    let snap = snap_from(&mut session, Some(&first), host.next_action_seq());
    host.update_snapshot(snap.clone(), 3_000_000);
    host.build_scene(viewport, 1.0, Some(true), 3_000_000);
    assert!(host.text_input_active());
    let key = KeyPress { keysym: u32::from('b'), utf8: "blur".into(), modifiers: Default::default() };
    let typed = host.key_event(&key, 4_000_000);
    let search = typed.into_ui_actions().find(|a| matches!(a, UiAction::FilterPicker { action: FilterPickerAction::Search { query } } if query == "blur")).expect("typed query");
    session.dispatch(search).unwrap();
    assert_eq!(session.state().filter_picker.search.as_deref(), Some("blur"));
    let next = snap_from(&mut session, Some(&snap), host.next_action_seq());
    host.update_snapshot(next, 5_000_000);
    host.build_scene(viewport, 1.0, Some(true), 5_000_000);
    let tree = host.build_accessibility_tree();
    let (node, field) = tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::SearchInput && n.label() == Some(first.document.filter_picker.search_label.as_ref())).unwrap();
    assert_eq!(field.value(), Some("blur"));
    assert!(field.supports_action(accesskit::Action::SetValue));
    let set = a11y_action(&mut host, accesskit::Action::SetValue, *node, Some(accesskit::ActionData::Value("curves".into())), 6_000_000);
    let action = set.into_ui_actions().find(|a| matches!(a, UiAction::FilterPicker { action: FilterPickerAction::Search { query } } if query == "curves")).expect("AT query");
    session.dispatch(action).unwrap();
    assert_eq!(session.state().filter_picker.search.as_deref(), Some("curves"));
}

#[test]
fn p6_palette_name_editor_commits_the_selected_swatch_id() {
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_ui::{ColorAction, ColorLibraryAction};
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Palettes);
    let palette = session.state().color_library.active;
    let color = RgbColor::new(RgbSpace::Srgb, [0.23, 0.34, 0.45, 1.0]).unwrap();
    session.dispatch(UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Store { palette, name: "editable swatch".into(), color } } }).unwrap();
    let swatch = session.state().color_library.palettes.iter().find(|p| p.id == palette).unwrap().swatches.last().unwrap().id;
    session.dispatch(UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Use { id: swatch } } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(apply_host_measurements(&mut session, viewport, 1.0, 1), 0);
    let (_, inv) = host.build_scene_with_inventory(viewport, 1.0, Some(true), 0);
    let label = inv.panels["Palettes"].elements.iter().find(|e| e.kind == ElementKind::TextRun && e.text.as_deref() == Some("editable swatch")).unwrap();
    let [x, y, w, h] = label.rect;
    let label_rect = ctk_scene::Rect::new(x, y, w, h);
    let tree = host.build_accessibility_tree();
    let (node, _) = tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::Button && n.label() == Some("editable swatch") && label_rect.contains(rect_center(non_empty_bounds(n)))).expect("palette name button");
    let clicked = a11y_click(&mut host, *node, 1_000_000);
    assert!(clicked.ui_actions().next().is_none());
    host.build_scene(viewport, 1.0, Some(true), 2_000_000);
    let tree = host.build_accessibility_tree();
    let (node, field) = tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::TextInput && n.label() == Some("editable swatch")).unwrap();
    assert_eq!(field.value(), Some("editable swatch"));
    let set = a11y_action(&mut host, accesskit::Action::SetValue, *node, Some(accesskit::ActionData::Value("renamed swatch".into())), 3_000_000);
    assert!(set.ui_actions().next().is_none());
    let key = KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: Default::default() };
    let commit = host.key_event(&key, 4_000_000);
    let rename = commit.into_ui_actions().find(|a| matches!(a, UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Rename { id, name } } } if *id == swatch && name == "renamed swatch")).expect("renames the selected swatch");
    session.dispatch(rename).unwrap();
    assert_eq!(session.state().color_library.palettes.iter().find(|p| p.id == palette).unwrap().swatches.iter().find(|s| s.id == swatch).unwrap().name, "renamed swatch");
    let snapshot = snap_from(&mut session, None, host.next_action_seq());
    host.update_snapshot(snapshot.clone(), 5_000_000);
    host.build_scene(viewport, 1.0, Some(true), 5_000_000);
    let tree = host.build_accessibility_tree();
    let (node, _) = tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::Button && n.label() == Some("renamed swatch") && label_rect.contains(rect_center(non_empty_bounds(n)))).unwrap();
    a11y_click(&mut host, *node, 6_000_000);
    host.build_scene(viewport, 1.0, Some(true), 6_000_000);
    assert!(host.text_input_active());
    let mut stale = (*snapshot).clone();
    Arc::make_mut(&mut stale.document).document_file.epoch += 1;
    host.update_snapshot(Arc::new(stale), 7_000_000);
    host.build_scene(viewport, 1.0, Some(true), 7_000_000);
    assert!(!host.text_input_active(), "document switch retires the captured palette editor");
    assert!(!host.key_event(&key, 8_000_000).ui_actions().any(|a| matches!(a, UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Rename { .. } } })));
}

#[test]
fn p6_layers_more_opens_the_selected_mask_context_not_application_menu() {
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    let id = session.state().layer_tools.editing_layer.as_ref().unwrap().id;
    session.dispatch(UiAction::Layer { action: LayerAction::AddMask { id, replace: false } }).unwrap();
    session.dispatch(UiAction::Layer { action: LayerAction::Select { id, mask: true } }).unwrap();
    assert!(session.state().layer_tools.editing_layer.as_ref().unwrap().mask_selected);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let initial = apply_host_measurements(&mut session, viewport, 1.0, 1);
    host.update_snapshot(initial.clone(), 0);
    let (_, inv) = host.build_scene_with_inventory(viewport, 1.0, Some(true), 0);
    let label = initial.settings.localization.text(layer_ui::MessageId::WORKSPACE_CONTROL_LAYER_ACTIONS);
    let button = inv.panels["Layers"].elements.iter().find(|e| e.kind == ElementKind::MenuButton && e.text.as_deref() == Some(label.as_ref())).unwrap();
    let [x, y, w, h] = button.rect;
    let anchor = ctk_scene::Rect::new(x, y, w, h);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    host.build_scene([1220., 800.], 1.0, Some(true), 500_000);
    host.record_submitted_scene(2);
    let point = [x + w * 0.5, y + h * 0.5];
    let down = host.dispatch_pointer_for_scene(ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, point, viewport, 1_000_000), 1, None);
    assert!(down.ui_actions().next().is_none());
    let up = host.dispatch_pointer_for_scene(ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Up, point, viewport, 2_000_000), 1, None);
    let request = up.into_ui_actions().find(|a| matches!(a, UiAction::LayerContextMenu { target, .. } if target.layer == id && target.mask)).expect("mask context request");
    let change = session.dispatch(request).unwrap();
    let snap = Arc::new(initial.publish_session(&mut session, change, host.next_action_seq()));
    assert!(snap.layer_context_receipt.as_ref().unwrap().target.mask);
    host.update_snapshot(snap, 3_000_000);
    let popup = host.active_menu_popup().expect("mask context menu");
    assert_eq!(popup.anchor_rect, anchor, "pending footer layout must not replace the presented anchor");
    assert!(popup.items.iter().any(|item| matches!(item.action, Some(UiAction::Layer { action: LayerAction::DeleteMask { id: layer } }) if layer == id)));
    assert!(!popup.items.iter().any(|item| matches!(item.action, Some(UiAction::Layer { action: LayerAction::Delete { .. } }))));
}

fn p6_gradient_control(session: &UiSession<DummyRenderer>, panel: Panel) -> layer_ui::PropertyControl {
    match panel {
        Panel::Properties => session.state().layer_properties.controls.iter().find(|c| c.gradient.is_some()).unwrap().clone(),
        Panel::ToolSettings => session.state().tool_extra.iter().find_map(|o| match o {
            layer_ui::ToolOption::Gradient(control) => Some(control.as_ref().clone()), _ => None,
        }).unwrap(),
        _ => panic!("gradient panel"),
    }
}

fn p6_gradient_value(session: &UiSession<DummyRenderer>, panel: Panel) -> layer_core::GradientDefinition {
    let layer_core::EffectValue::Gradient(value) = p6_gradient_control(session, panel).value else { panic!("gradient value") };
    value
}

fn p6_gradient_journey(panel: Panel) {
    use layer_ui::{EffectAction, GradientEdit, GradientDestination, HostRequestKind};
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    match panel {
        Panel::Properties => session.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "gradient_map".into() } }).unwrap(),
        Panel::ToolSettings => session.dispatch(UiAction::Invoke { command: CommandId::Gradient }).unwrap(),
        _ => panic!("gradient panel"),
    };
    p6_show_panel(&mut session, panel);
    let original = p6_gradient_value(&session, panel);
    assert_eq!(original.stops.len(), 2);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snapshot = apply_host_measurements(&mut session, viewport, 1.0, 1);
    host.update_snapshot(snapshot.clone(), 0);
    let (_, inv) = host.build_scene_with_inventory(viewport, 1.0, Some(true), 0);
    let panel_rect = inv.panels[if panel == Panel::Properties { "Properties" } else { "ToolSettings" }].rect;
    let panel_bounds = ctk_scene::Rect::new(panel_rect[0], panel_rect[1], panel_rect[2], panel_rect[3]);
    let get_bar = |host: &WorkspaceHost| host.latest_layout().hits.iter().find_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
        Some((p, PanelPart::GradientBar { target, .. })) if p == panel => Some((*rect, target)), _ => None,
    });
    let bar = get_bar(&host);
    if bar.as_ref().is_none_or(|(r, _)| !panel_bounds.contains([r.x + r.width * 0.5, r.y + r.height * 0.25])) {
        let scroll = host.direct_scroll_targets().into_iter().find(|s| panel_bounds.contains([s.viewport_rect.x + 1.0, s.viewport_rect.y + 1.0]) && s.max_scroll_y > 0.0).expect("gradient panel scroll");
        host.sync_scroll_offset(scroll.key, scroll.max_scroll_y);
        host.build_scene(viewport, 1.0, Some(true), 100_000);
    }
    let (bar, target) = get_bar(&host).expect("real gradient bar hit");
    assert_eq!(matches!(target, GradientDestination::Tool { .. }), panel == Panel::ToolSettings);
    let geom = layer_ui_kit::components::controls::GradientBarGeometry::new(bar);
    let point = |fraction: f32| [geom.rect.x + geom.track.x(fraction), bar.y + bar.height * 0.25];
    let mut now = 1_000_000;
    let apply = |host: &mut WorkspaceHost, session: &mut UiSession<DummyRenderer>, snapshot: &mut Arc<UiSnapshot>, out: crate::UiEventOutcome, now: u64| {
        assert!(out.ui_actions().next().is_some(), "gradient event must emit actual owner action");
        for action in out.into_ui_actions() { session.dispatch(action).unwrap(); }
        *snapshot = snap_from(session, Some(snapshot), host.next_action_seq());
        host.update_snapshot(snapshot.clone(), now);
        host.build_scene(viewport, 1.0, Some(true), now);
    };
    for (phase, fraction) in [(ContactPhase::Down, 0.45), (ContactPhase::Move, 0.60), (ContactPhase::Up, 0.65)] {
        now += 1_000_000;
        let out = host.pointer_event(phase, PointerButton::Primary, point(fraction), viewport, now);
        assert!(out.ui_actions().any(|a| matches!(a, UiAction::Effect { action: EffectAction::Gesture { phase: actual, action } } if *actual == phase && matches!(action.as_ref(), EffectAction::Gradient { .. }))));
        apply(&mut host, &mut session, &mut snapshot, out, now);
    }
    let after = p6_gradient_value(&session, panel);
    assert_eq!(after.stops.len(), 3);
    assert!((after.stops[1].position - 0.65).abs() < 0.02);
    for (phase, fraction) in [(ContactPhase::Down, 0.25), (ContactPhase::Move, 0.30), (ContactPhase::Cancel, 0.30)] {
        now += 1_000_000;
        let out = host.pointer_event(phase, PointerButton::Primary, point(fraction), viewport, now);
        apply(&mut host, &mut session, &mut snapshot, out, now);
    }
    assert_eq!(p6_gradient_value(&session, panel), after, "cancel restores gradient contact baseline");
    let tree = host.build_accessibility_tree();
    let (stop, _) = tree.nodes.iter().find(|(_, n)| n.author_id().is_some_and(|id| id.starts_with("gradient-stop-") && id.ends_with("-1"))).expect("interior stop accessible");
    now += 1_000_000;
    let out = a11y_click(&mut host, *stop, now);
    apply(&mut host, &mut session, &mut snapshot, out, now);
    let tree = host.build_accessibility_tree();
    let (_, selected_stop) = tree.nodes.iter().find(|(id, _)| id == stop).unwrap();
    assert!(selected_stop.supports_action(accesskit::Action::Click) && selected_stop.is_selected().is_none());
    assert_eq!(selected_stop.state_description(), Some(snapshot.settings.localization.text(layer_ui::MessageId::NATIVE_SEARCH_SELECTED).as_ref()));
    let (bar, _) = tree.nodes.iter().find(|(_, n)| n.author_id().is_some_and(|id| id.starts_with("gradient-bar-"))).unwrap();
    now += 1_000_000;
    a11y_action(&mut host, accesskit::Action::Focus, *bar, None, now);
    let arrow = KeyPress { keysym: ctk::text_edit::KEYSYM_RIGHT, utf8: String::new(), modifiers: Default::default() };
    now += 1_000_000;
    let repeat = ctk::KeyRepeat::from_rate(20, 250).unwrap();
    let out = host.key_press(&arrow, ctk::KeyPhase::Down(Some(repeat)), now);
    assert!(out.ui_actions().eq([&target.edit_action(GradientEdit::step_stop(1, 1.), Some(ContactPhase::Down))]));
    apply(&mut host, &mut session, &mut snapshot, out, now);
    assert!(host.tick_timers(now + 249_000_000).ui_actions().next().is_none());
    for (shift, interval, steps) in [(false, 250_000_000, 1.), (true, 50_000_000, 10.)] {
        now += interval;
        host.update_key_modifiers(KeyModifiers { shift, ..Default::default() });
        let out = host.tick_timers(now);
        assert!(out.ui_actions().eq([&target.edit_action(GradientEdit::step_stop(1, steps), Some(ContactPhase::Move))]));
        apply(&mut host, &mut session, &mut snapshot, out, now);
    }
    assert!(host.end_key(ctk::KeyEnd::Released(ctk::text_edit::KEYSYM_LEFT), now).ui_actions().next().is_none());
    let out = host.end_key(ctk::KeyEnd::Released(arrow.keysym), now);
    assert!(out.ui_actions().eq([&target.edit_action(GradientEdit::step_stop(1, 0.), Some(ContactPhase::Up))]));
    apply(&mut host, &mut session, &mut snapshot, out, now);
    let committed = p6_gradient_value(&session, panel);
    assert!((committed.stops[1].position - after.stops[1].position - 0.12).abs() < 0.001);
    assert!(host.tick_timers(now + 50_000_000).ui_actions().next().is_none());
    for cancel_key in [ctk::text_edit::KEYSYM_ESCAPE, ctk::text_edit::KEYSYM_TAB] {
        now += 100_000_000;
        let out = host.key_event(&arrow, now);
        apply(&mut host, &mut session, &mut snapshot, out, now);
        let out = host.key_press(&arrow, ctk::KeyPhase::Repeat, now + 1);
        assert!(out.ui_actions().eq([&target.edit_action(GradientEdit::step_stop(1, 1.), Some(ContactPhase::Move))]));
        apply(&mut host, &mut session, &mut snapshot, out, now + 1);
        let out = host.key_event(&KeyPress { keysym: cancel_key, ..arrow.clone() }, now + 1);
        assert!(out.ui_actions().eq([&target.edit_action(GradientEdit::step_stop(1, 0.), Some(ContactPhase::Cancel))]));
        apply(&mut host, &mut session, &mut snapshot, out, now + 1);
        assert_eq!(p6_gradient_value(&session, panel), committed);
        assert!(host.end_key(ctk::KeyEnd::Released(arrow.keysym), now + 2).ui_actions().next().is_none());
        a11y_action(&mut host, accesskit::Action::Focus, *bar, None, now + 3);
    }
    if panel == Panel::Properties {
        session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        assert_eq!(p6_gradient_value(&session, panel), after);
        session.dispatch(UiAction::Invoke { command: CommandId::Redo }).unwrap();
        assert_eq!(p6_gradient_value(&session, panel), committed);
        snapshot = snap_from(&mut session, Some(&snapshot), host.next_action_seq());
        host.update_snapshot(snapshot.clone(), now + 4);
        host.build_scene(viewport, 1., Some(true), now + 4);
        let tree = host.build_accessibility_tree();
        let (stop, _) = tree.nodes.iter().find(|(_, n)| n.author_id().is_some_and(|id| id.starts_with("gradient-stop-") && id.ends_with("-1"))).unwrap();
        let out = a11y_click(&mut host, *stop, now + 5);
        apply(&mut host, &mut session, &mut snapshot, out, now + 5);
    }
    let tree = host.build_accessibility_tree();
    let (position, input) = tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::TextInput && n.author_id().is_some_and(|id| id.starts_with("gradient") && id.ends_with("-position"))).expect("shared gradient position input");
    assert!(input.supports_action(accesskit::Action::SetValue));
    now += 1_000_000;
    let out = a11y_action(&mut host, accesskit::Action::SetValue, *position, Some(accesskit::ActionData::Value("72%".into())), now);
    assert!(out.ui_actions().any(|a| matches!(a, UiAction::Effect { action: EffectAction::Gradient { edit: GradientEdit::Position { index: 1, .. }, .. } })));
    apply(&mut host, &mut session, &mut snapshot, out, now);
    assert!((p6_gradient_value(&session, panel).stops[1].position - 0.72).abs() < 0.02);
    let current = p6_gradient_value(&session, panel).interpolation;
    let model = p6_gradient_control(&session, panel).gradient.unwrap();
    let label = &model.interpolations.iter().find(|(value, _)| *value == current).unwrap().1;
    let desired = model.interpolations.iter().find(|(value, _)| *value != current).unwrap().0;
    let tree = host.build_accessibility_tree();
    let (dropdown, _) = tree.nodes.iter().find(|(_, n)| n.label() == Some(label.as_str()) && n.has_popup() == Some(accesskit::HasPopup::Menu)).expect("gradient interpolation selector");
    now += 1_000_000;
    let opened = a11y_click(&mut host, *dropdown, now);
    assert!(opened.ui_actions().next().is_none());
    let menu = host.active_menu_popup().expect("gradient interpolation menu");
    let choice = menu.items.iter().find(|item| matches!(item.action, Some(UiAction::Effect { action: EffectAction::Gradient { edit: GradientEdit::Interpolation { value }, .. } }) if value == desired)).unwrap().rect;
    now += 1_000_000;
    let out = host.popup_pointer_click(host.menu_row_center(choice));
    apply(&mut host, &mut session, &mut snapshot, out, now);
    assert_eq!(p6_gradient_value(&session, panel).interpolation, desired);
    let tree = host.build_accessibility_tree();
    let (bucket, _) = tree.nodes.iter().find(|(_, n)| n.author_id().is_some_and(|id| id.starts_with("gradient-") && id.ends_with("-bucket"))).expect("gradient use selected color");
    now += 1_000_000;
    let out = a11y_click(&mut host, *bucket, now);
    assert!(out.ui_actions().any(|a| matches!(a, UiAction::Effect { action: EffectAction::Gradient { edit: GradientEdit::UseCurrentColor { index: 1 }, .. } })));
    apply(&mut host, &mut session, &mut snapshot, out, now);
    assert_eq!(p6_gradient_value(&session, panel).stops[1].color, session.state().colors.definition());
    let copy = layer_ui::NativeCopy::new(&snapshot.settings.localization).color;
    let tree = host.build_accessibility_tree();
    let (color, _) = tree.nodes.iter().find(|(_, n)| n.label() == Some(copy.edit.as_ref()) && n.role() == accesskit::Role::Button && n.author_id().is_some_and(|id| id.starts_with("gradient-") && id.ends_with("-stop-color"))).expect("gradient stop color button");
    now += 1_000_000;
    let out = a11y_click(&mut host, *color, now);
    assert!(out.ui_actions().any(|a| matches!(a, UiAction::GradientColorMenu { target } if target.index == 1)));
    let before = p6_gradient_value(&session, panel);
    apply(&mut host, &mut session, &mut snapshot, out, now);
    assert_eq!(p6_gradient_value(&session, panel), before);
    let (id, request) = session.state().requests.iter().find_map(|r| match &r.kind { HostRequestKind::GradientColor { target, .. } => Some((r.id, target.clone())), _ => None }).expect("typed gradient picker request");
    let new_color = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.2, 0.8, 0.4, 0.6]).unwrap();
    let editor = |action| UiAction::ColorEditor { action };
    session.dispatch(editor(layer_ui::ColorEditorDialogAction::Open { request: id })).unwrap();
    session.dispatch(editor(layer_ui::ColorEditorDialogAction::Edit { action: layer_ui::ColorEditorAction::Color { color: new_color } })).unwrap();
    let new_color = session.color_editor_view().unwrap().form.editor.value;
    session.dispatch(editor(layer_ui::ColorEditorDialogAction::Apply)).unwrap();
    assert_eq!(p6_gradient_value(&session, panel).stops[1].color, new_color, "the stop takes the editor's colour");
    let stale_color = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.3, 0.1, 0.9, 1.0]).unwrap();
    session.dispatch(UiAction::GradientColorValue { target: request, color: stale_color }).unwrap();
    assert_eq!(p6_gradient_value(&session, panel).stops[1].color, new_color, "late picker cannot overwrite changed gradient");
    snapshot = snap_from(&mut session, Some(&snapshot), host.next_action_seq());
    host.update_snapshot(snapshot.clone(), now);
    host.build_scene(viewport, 1.0, Some(true), now);
    let model = p6_gradient_control(&session, panel).gradient.unwrap();
    let reverse_label = model.reverse_label;
    let tree = host.build_accessibility_tree();
    let (reverse, _) = tree.nodes.iter().find(|(_, n)| n.label() == Some(reverse_label.as_str()) && n.role() == accesskit::Role::Button).unwrap();
    now += 1_000_000;
    let out = a11y_click(&mut host, *reverse, now);
    apply(&mut host, &mut session, &mut snapshot, out, now);
    assert!((p6_gradient_value(&session, panel).stops[1].position - 0.28).abs() < 0.02);
    let tree = host.build_accessibility_tree();
    let (remove, _) = tree.nodes.iter().find(|(_, n)| n.label() == Some(copy.remove_stop.as_ref()) && n.role() == accesskit::Role::Button).unwrap();
    now += 1_000_000;
    let out = a11y_click(&mut host, *remove, now);
    apply(&mut host, &mut session, &mut snapshot, out, now);
    assert_eq!(p6_gradient_value(&session, panel).stops.len(), 2);
    let tree = host.build_accessibility_tree();
    let (reset, _) = tree.nodes.iter().find(|(_, n)| n.author_id().is_some_and(|id| id.starts_with("gradient-") && id.ends_with("-reset"))).expect("gradient reset");
    now += 1_000_000;
    let out = a11y_click(&mut host, *reset, now);
    assert!(out.ui_actions().any(|a| matches!(a, UiAction::Effect { action: EffectAction::Gradient { edit: GradientEdit::Reset, .. } })));
    apply(&mut host, &mut session, &mut snapshot, out, now);
    assert_eq!(p6_gradient_value(&session, panel), original);
    for end in [Some(ctk::text_edit::KEYSYM_DELETE), Some(ctk::text_edit::KEYSYM_BACKSPACE), None] {
        for phase in [ContactPhase::Down, ContactPhase::Up] {
            now += 1_000_000;
            let out = host.pointer_event(phase, PointerButton::Primary, point(0.5), viewport, now);
            apply(&mut host, &mut session, &mut snapshot, out, now);
        }
        let before_key = p6_gradient_value(&session, panel);
        assert_eq!(before_key.stops.len(), 3);
        let current = p6_gradient_control(&session, panel).gradient.unwrap().destination;
        let out = host.key_press(&arrow, ctk::KeyPhase::Down(Some(repeat)), now + 1);
        apply(&mut host, &mut session, &mut snapshot, out, now + 1);
        let cancel = current.edit_action(GradientEdit::step_stop(1, 0.), Some(ContactPhase::Cancel));
        if let Some(keysym) = end {
            let out = host.key_event(&KeyPress { keysym, ..arrow.clone() }, now + 2);
            assert!(out.ui_actions().eq([&cancel, &current.edit_action(GradientEdit::remove_stop(1), None)]));
            apply(&mut host, &mut session, &mut snapshot, out, now + 2);
            assert_eq!(p6_gradient_value(&session, panel).stops.len(), 2);
        } else {
            session.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel, visible: false } }).unwrap();
            snapshot = snap_from(&mut session, Some(&snapshot), host.next_action_seq());
            host.update_snapshot(snapshot.clone(), now + 2);
            let scene = host.build_scene(viewport, 1., Some(true), now + 2);
            assert!(get_bar(&host).is_none(), "hidden panel must retire its gradient bar");
            assert!(scene.actions.contains(&cancel), "retiring the focused gradient must cancel its edit");
            for action in scene.actions { session.dispatch(action).unwrap(); }
            assert_eq!(p6_gradient_value(&session, panel), before_key);
        }
        assert!(host.end_key(ctk::KeyEnd::Released(arrow.keysym), now + 3).ui_actions().next().is_none());
    }
}

#[test]
fn p6_gradient_properties_real_contact_numeric_and_color_operations() { p6_gradient_journey(Panel::Properties); }

#[test]
fn p6_gradient_tool_settings_real_contact_numeric_and_color_operations() { p6_gradient_journey(Panel::ToolSettings); }

#[test]
fn p6_palette_swatch_context_renames_clicked_color_after_owner_selection_and_returns_focus() {
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_ui::{ColorAction, ColorLibraryAction, PaletteCommand};
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Palettes);
    let library = |action| UiAction::Color { action: ColorAction::Library { action } };
    session.dispatch(library(ColorLibraryAction::CreatePalette { name: "context palette".into() })).unwrap();
    let palette = session.state().color_library.active;
    for (name, rgb) in [("First color", [0.2, 0.3, 0.5, 1.0]), ("Clicked color", [0.7, 0.2, 0.4, 1.0])] {
        session.dispatch(library(ColorLibraryAction::Store { palette, name: name.into(), color: RgbColor::new(RgbSpace::Srgb, rgb).unwrap() })).unwrap();
    }
    let saved = &session.state().color_library.active_palette().swatches;
    let (first, clicked) = (saved[0].id, saved[1].id);
    session.dispatch(library(ColorLibraryAction::Use { id: first })).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snapshot = apply_host_measurements(&mut session, viewport, 1.0, 1);
    host.update_snapshot(snapshot.clone(), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    let tree = host.build_accessibility_tree();
    let (opener, button) = tree.nodes.iter().find(|(_, n)| n.label() == Some("Clicked color") && n.role() == accesskit::Role::Button).unwrap();
    let point = rect_center(non_empty_bounds(button));
    let opener = *opener;
    let initial = host.secondary_click(point, 1_000_000);
    assert!(initial.ui_actions().next().is_none());
    assert!(host.active_menu_popup().is_some());
    assert_eq!(session.state().color_library.selected, Some(first));
    host.close_menu_popup();
    assert_eq!(host.focused_a11y_node(), Some(opener));
    host.build_scene(viewport, 1.0, Some(true), 2_000_000);
    let tree = host.build_accessibility_tree();
    assert!(tree.nodes.iter().find(|(id, _)| *id == opener).unwrap().1.supports_action(accesskit::Action::ShowContextMenu));
    let opened = a11y_action(&mut host, accesskit::Action::ShowContextMenu, opener, None, 2_100_000);
    assert!(opened.ui_actions().next().is_none() && host.active_menu_popup().is_some());
    assert!(host.close_menu_popup());
    host.build_scene(viewport, 1.0, Some(true), 2_200_000);
    for (keysym, shift) in [(ctk::text_edit::KEYSYM_MENU, false), (ctk::text_edit::KEYSYM_F10, true)] {
        let key = KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers { shift, ..Default::default() } };
        let opened = host.key_event(&key, 2_300_000);
        assert!(opened.ui_actions().next().is_none() && host.active_menu_popup().is_some());
        assert!(host.close_menu_popup());
        host.build_scene(viewport, 1.0, Some(true), 2_400_000);
        assert_eq!(host.focused_a11y_node(), Some(opener));
    }
    host.secondary_click(point, 3_000_000);
    let menu = host.active_menu_popup().unwrap();
    assert!(menu.items.iter().any(|item| matches!(item.action, Some(UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Remove { id } } }) if id == clicked)));
    let rename = menu.items.iter().find(|item| matches!(item.action, Some(UiAction::PaletteCommand { command: PaletteCommand::RenameColor { id }, .. }) if id == clicked)).unwrap().rect;
    let picked = host.popup_pointer_click(host.menu_row_center(rename));
    let action = picked.into_ui_actions().find(|a| matches!(a, UiAction::PaletteCommand { command: PaletteCommand::RenameColor { id }, .. } if *id == clicked)).expect("clicked swatch rename action");
    assert!(!host.text_input_active(), "editor must wait for selection receipt");
    host.update_snapshot(snapshot.clone(), 4_000_000);
    assert!(!host.text_input_active(), "stale snapshot must not open the wrong editor");
    session.dispatch(action).unwrap();
    snapshot = snap_from(&mut session, Some(&snapshot), host.next_action_seq());
    host.update_snapshot(snapshot.clone(), 5_000_000);
    host.build_scene(viewport, 1.0, Some(true), 5_000_000);
    assert_eq!(session.state().color_library.selected, Some(clicked));
    let tree = host.build_accessibility_tree();
    let (field, node) = tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::TextInput && n.value() == Some("Clicked color")).unwrap();
    assert!(node.supports_action(accesskit::Action::SetValue) && host.text_input_active());
    assert_eq!(host.focused_a11y_node(), Some(*field));
    a11y_action(&mut host, accesskit::Action::SetValue, *field, Some(accesskit::ActionData::Value("Renamed clicked color".into())), 6_000_000);
    let enter = KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: Default::default() };
    let committed = host.key_event(&enter, 7_000_000);
    assert!(committed.ui_actions().any(|a| matches!(a, UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Rename { id, name } } } if *id == clicked && name == "Renamed clicked color")));
    for action in committed.into_ui_actions() { session.dispatch(action).unwrap(); }
    assert_eq!(session.state().color_library.swatch(clicked).unwrap().name, "Renamed clicked color");
    assert_eq!(session.state().color_library.swatch(first).unwrap().name, "First color");
    snapshot = snap_from(&mut session, Some(&snapshot), host.next_action_seq());
    host.update_snapshot(snapshot, 8_000_000);
    host.build_scene(viewport, 1.0, Some(true), 8_000_000);
    assert_eq!(host.focused_a11y_node(), Some(opener), "inline rename returns to its actual swatch");
    host.pen_event_with_tool(12, ContactPhase::Down, point, viewport, 9_000_000);
    let due = host.next_timer_ns().expect("stationary swatch pen hold");
    let hold = host.tick_timers(due);
    assert!(hold.popup_changed && host.active_menu_popup().is_some());
    assert!(!host.has_pointer_capture());
    host.pen_event_with_tool(12, ContactPhase::Up, point, viewport, due + 1_000_000);
    let menu = host.active_menu_popup().expect("swatch hold opens menu without selecting/reordering");
    let remove = menu.items.iter().find(|item| matches!(item.action, Some(UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::Remove { id } } }) if id == clicked)).unwrap().rect;
    let removed = host.popup_pointer_click(host.menu_row_center(remove));
    assert!(removed.ui_actions().eq([&library(ColorLibraryAction::Remove { id: clicked })]));
    session.dispatch(removed.into_ui_actions().next_back().unwrap()).unwrap();
    assert!(session.state().color_library.swatch(clicked).is_none());
    assert!(session.state().color_library.swatch(first).is_some());
}

#[test]
fn mounted_color_slots_and_wheel_use_the_owner_context_and_restore_focus() {
    use accesskit::Action;
    use layer_ui::{ColorAction, ColorSlot, ContextTarget, HostRequestKind};
    let viewport = [1600.0, 1000.0];
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Color);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let initial = apply_host_measurements(&mut session, viewport, 1.0, 1);
    host.update_snapshot(initial.clone(), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    let slot = ColorSlot::Background;
    let target = ContextTarget::ColorSlot { slot };
    let rect = host.target_rect(TargetQuery::ColorSlot(slot)).unwrap();
    let point = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
    let tree = host.build_accessibility_tree();
    let (node, button) = tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::Button
        && n.bounds() == Some(ctk::a11y::ak_rect(rect))).unwrap();
    let node = *node;
    assert!(button.supports_action(Action::ShowContextMenu));
    let menu = session.context_menu(target).unwrap();
    let assert_menu = |host: &WorkspaceHost, model: &layer_ui::ContextMenu| {
        let popup = host.active_menu_popup().unwrap();
        let expected: Vec<_> = model.sections.iter().flatten().map(|i| (i.label.as_str(), i.enabled, i.action.as_ref())).collect();
        let got: Vec<_> = popup.items.iter().map(|i| (i.label.as_str(), i.enabled, i.action.as_ref())).collect();
        assert_eq!(got, expected);
    };
    host.secondary_click(point, 1_000_000);
    assert_menu(&host, &menu);
    assert_eq!(session.state().display_colors().slot, ColorSlot::Foreground);
    let edit_row = host.active_menu_popup().unwrap().items[0].rect;
    let pick = host.popup_pointer_click(host.menu_row_center(edit_row));
    assert!(pick.ui_actions().eq([&UiAction::ColorSlotMenu { slot, library: false }]));
    assert_eq!(host.focused_a11y_node(), Some(node));
    host.build_scene(viewport, 1.0, Some(true), 2_000_000);
    let key = KeyPress { keysym: ctk::text_edit::KEYSYM_F10, utf8: String::new(), modifiers: KeyModifiers { shift: true, ..Default::default() } };
    assert!(host.key_event(&key, 3_000_000).consumed);
    assert_menu(&host, &menu);
    host.close_menu_popup();
    host.build_scene(viewport, 1.0, Some(true), 4_000_000);
    assert!(a11y_action(&mut host, Action::ShowContextMenu, node, None, 5_000_000).consumed);
    assert_menu(&host, &menu);
    host.close_menu_popup();
    host.build_scene(viewport, 1.0, Some(true), 6_000_000);
    host.pen_event(ContactPhase::Down, point, viewport, 10_000_000);
    let deadline = host.next_timer_ns().unwrap();
    host.tick_timers(deadline + 1);
    assert_menu(&host, &menu);
    assert!(host.pen_event(ContactPhase::Up, point, viewport, deadline + 2).ui_actions().next().is_none());
    host.close_menu_popup();
    host.build_scene(viewport, 1.0, Some(true), deadline + 3);

    let t = deadline + 100_000_000;
    host.pointer_event(ContactPhase::Down, PointerButton::Primary, point, viewport, t);
    let select = host.pointer_event(ContactPhase::Up, PointerButton::Primary, point, viewport, t + 1);
    assert!(select.ui_actions().any(|a| matches!(a, UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } })));
    for a in select.into_ui_actions() { session.dispatch(a).unwrap(); }
    let selected = snap_from(&mut session, Some(&initial), 10);
    host.update_snapshot(selected.clone(), t + 2);
    host.build_scene(viewport, 1.0, Some(true), t + 3);
    let edit = host.pointer_event(ContactPhase::Down, PointerButton::Primary, point, viewport, t + 50_000_000);
    assert!(edit.ui_actions().eq([&UiAction::ColorSlotMenu { slot, library: false }]));
    for a in edit.into_ui_actions() { session.dispatch(a).unwrap(); }
    assert!(session.state().requests.iter().any(|r| matches!(r.kind, HostRequestKind::ColorSlot { slot: ColorSlot::Background, library: false })));
    assert!(host.pointer_event(ContactPhase::Up, PointerButton::Primary, point, viewport, t + 50_000_001).ui_actions().next().is_none());

    let wheel = host.target_rect(TargetQuery::ColorWheel).unwrap();
    let center = [wheel.x + wheel.width * 0.5, wheel.y + wheel.height * 0.5];
    session.dispatch(UiAction::Color { action: ColorAction::PickWheel {
        part: layer_ui::ColorWheelPart::Field, point: [130.0, 100.0], size: 200.0,
    }}).unwrap();
    host.update_snapshot(snap_from(&mut session, Some(&selected), 11), t + 59_000_000);
    host.build_scene(viewport, 1.0, Some(true), t + 59_000_001);
    let wheel_menu = session.context_menu(ContextTarget::ColorWheel).unwrap();
    assert!(wheel_menu.sections[0][0].enabled);
    host.secondary_click(center, t + 60_000_000);
    assert_menu(&host, &wheel_menu);
    host.close_menu_popup();
    let wheel_node = host.focused_a11y_node().unwrap();
    host.build_scene(viewport, 1.0, Some(true), t + 61_000_000);
    assert!(a11y_action(&mut host, Action::ShowContextMenu, wheel_node, None, t + 62_000_000).consumed);
    assert_menu(&host, &wheel_menu);
    let stale_row = host.build_accessibility_tree().nodes.into_iter().find(|(_, n)|
        n.role() == accesskit::Role::MenuItem && n.label() == Some(wheel_menu.sections[0][0].label.as_str())).unwrap().0;
    let mut other = test_session();
    p6_show_panel(&mut other, Panel::Color);
    host.update_snapshot(apply_host_measurements(&mut other, viewport, 1.0, 12), t + 63_000_000);
    assert!(host.active_menu_popup().is_none());
    assert!(a11y_click(&mut host, stale_row, t + 63_000_001).ui_actions().next().is_none());
    host.build_scene(viewport, 1.0, Some(true), t + 64_000_000);
    assert!(host.pen_event(ContactPhase::Down, point, viewport, t + 65_000_000).consumed);
    let due = host.next_timer_ns().unwrap();
    host.update_snapshot(selected, t + 66_000_000);
    host.build_scene(viewport, 1.0, Some(true), t + 67_000_000);
    assert!(host.tick_timers(due + 1).ui_actions().next().is_none() && host.active_menu_popup().is_none());
    assert!(host.pen_event(ContactPhase::Up, point, viewport, due + 2).ui_actions().next().is_none());
}


#[test]
fn mounted_color_drag_cannot_retarget_or_cancel_a_replacement_contact() {
    use layer_ui::{ColorAction, ColorShape, ColorSlot, ColorWheelGeometry};
    let viewport = [1600., 1000.];
    let mut session = test_session();
    p6_show_panel(&mut session, Panel::Color);
    session.dispatch(UiAction::Color { action: ColorAction::Shape { shape: ColorShape::Circle } }).unwrap();
    let initial = apply_host_measurements(&mut session, viewport, 1., 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(initial.clone(), 0);
    host.build_scene(viewport, 1., Some(true), 1);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let rect = host.target_rect(TargetQuery::ColorWheel).unwrap();
    let geom = ColorWheelGeometry::new(rect.width).unwrap();
    let world = |sv| {
        let [x, y] = geom.disc_marker(sv);
        [rect.x + x, rect.y + y]
    };
    let dispatch = |s: &mut UiSession<DummyRenderer>, out: crate::UiEventOutcome| {
        for action in out.into_ui_actions() { s.dispatch(action).unwrap(); }
    };
    let initial_color = session.state().display_colors().clone();
    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, world([0.7, 0.6]), viewport, 2);
    assert!(down.consumed && host.has_pointer_capture());
    dispatch(&mut session, down);
    assert_ne!(session.state().display_colors(), &initial_color);
    session.dispatch(UiAction::Color { action: ColorAction::Select { slot: ColorSlot::Background } }).unwrap();
    let selected = session.state().display_colors().clone();
    let stale = host.pointer_event(ContactPhase::Move, PointerButton::Primary, world([0.3, 0.2]), viewport, 3);
    dispatch(&mut session, stale);
    assert_eq!(session.state().display_colors(), &selected, "held wheel cannot retarget to another slot");
    let delayed = host.pointer_leave(viewport, 4);
    assert!(delayed.ui_actions().next().is_some());
    let newer = snap_from(&mut session, Some(&initial), 10);
    host.update_snapshot(newer, 5);
    host.build_scene(viewport, 1., Some(true), 6);
    host.record_submitted_scene(2);
    assert!(host.hit_probe(&[world([0.4, 0.5])])[0].as_ref().is_some_and(|hit| hit.contains("ColorWheelStage")),
        "prior presented wheel remains physically hittable");
    let old_down = host.dispatch_pointer_for_scene(ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, world([0.4, 0.5]), viewport, 7), 1, None);
    assert!(old_down.ui_actions().next().is_none() && !host.has_pointer_capture(), "presented old slot cannot be rebound to a new model");
    host.ack_scene_presented(2);
    let before_replacement = session.state().display_colors().clone();
    let new_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, world([0.9, 0.7]), viewport, 8);
    assert!(new_down.consumed && host.has_pointer_capture());
    dispatch(&mut session, new_down);
    let picked = session.state().display_colors().clone();
    assert_ne!(&picked, &before_replacement);
    dispatch(&mut session, delayed);
    assert_eq!(session.state().display_colors(), &picked, "late cancel must not restore successor");
    let new_cancel = host.pointer_leave(viewport, 9);
    dispatch(&mut session, new_cancel);
    assert_eq!(session.state().display_colors(), &before_replacement);
}

#[test]
fn mounted_color_swatches_keep_native_default_cursor() {
    use ctk_scene::CursorIcon;
    use layer_ui::{ColorSlot, Theme};
    let viewport = [1600., 1000.];
    for theme in [Theme::Light, Theme::Dark] {
        let mut session = test_session();
        session.dispatch(UiAction::SetTheme { theme: Some(theme) }).unwrap();
        p6_show_panel(&mut session, Panel::Color);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
        host.build_scene(viewport, 1., Some(true), 1);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        for (index, slot) in [ColorSlot::Foreground, ColorSlot::Background, ColorSlot::Transparent].into_iter().enumerate() {
            let rect = host.target_rect(TargetQuery::ColorSlot(slot)).unwrap();
            let point = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            let t = 2_000_000 + index as u64 * 4_000_000;
            host.pointer_hover(Some(point), t);
            assert_eq!(host.desired_cursor(), CursorIcon::Default, "{theme:?} {slot:?}");
            assert!(host.pointer_event(ContactPhase::Down, PointerButton::Primary, point, viewport, t + 1).consumed);
            assert_eq!(host.desired_cursor(), CursorIcon::Default);
            host.pointer_event(ContactPhase::Up, PointerButton::Primary, point, viewport, t + 2);
        }
    }
}


#[test]
fn mounted_layer_swipe_reveals_text_actions_fades_the_grip_and_settles_from_the_actual_tray() {
    let viewport = [1600., 1000.];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let snapshot = apply_host_measurements(&mut session, viewport, 1., 1);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(snapshot.clone(), 0);
    let mut seq = 0;
    let mut present = |host: &mut WorkspaceHost, t| {
        let built = host.build_scene(viewport, 1., Some(true), t);
        seq += 1;
        host.record_submitted_scene(seq);
        host.ack_scene_presented(seq);
        built
    };
    let rest = present(&mut host, 0);
    let row = |host: &WorkspaceHost, id| host.latest_layout().hits.iter().find_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
        Some((_, PanelPart::LayerRow { id: current, geometry, swipe, .. })) if current == id =>
            Some((*rect, geometry.at_hit(*rect).row, swipe)),
        _ => None
    });
    let (id, (body, original, policy)) = snapshot.document.layers.iter().filter(|l| l.swipe_actions.len() == 3 && l.swipe_actions.iter().all(|a| a.enabled))
        .find_map(|l| row(&host, l.id).map(|r| (l.id, r))).expect("mounted row with three enabled actions");
    let start = [body.x + body.width * 0.5, body.y + body.height * 0.5];
    let tray = |host: &WorkspaceHost| {
        let mut result: Vec<_> = host.latest_layout().hits.iter().filter_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::LayerSwipeAction { id: current, action, .. })) if current == id => Some((*rect, action)),
            _ => None,
        }).collect();
        result.sort_by(|(a, _), (b, _)| a.x.total_cmp(&b.x));
        result
    };
    let open = |host: &mut WorkspaceHost, contact, t| {
        assert!(host.touch_event(contact, ContactPhase::Down, start, viewport, t).consumed);
        let end = [start[0] - 500., start[1]];
        assert!(host.touch_event(contact, ContactPhase::Move, end, viewport, t + 1).needs_rebuild);
        host.touch_event(contact, ContactPhase::Up, end, viewport, t + 2);
    };
    let grip_alpha = |host: &WorkspaceHost, built: &crate::host::BuiltScene| {
        let row = row(host, id).unwrap().1;
        built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::Icon { icon, rect, transform, tint, .. } if icon.as_str() == "layer-grip-symbolic" => {
                let r = world_rect_of_cmd(&built.scene, *rect, *transform);
                row.contains([r.x + r.width * 0.5, r.y + r.height * 0.5]).then_some(tint[3])
            }
            _ => None,
        }).unwrap_or(0.)
    };
    let resting_grip = grip_alpha(&host, &rest);
    assert!(resting_grip > 0.3, "the grip shows at rest");
    assert!(host.touch_event(9, ContactPhase::Down, start, viewport, 500_000).consumed);
    host.touch_event(9, ContactPhase::Move, [start[0] - 36., start[1]], viewport, 500_001);
    let tracking = present(&mut host, 500_002);
    let faded = 1. - 36. / policy.reveal_width();
    assert!((grip_alpha(&host, &tracking) - resting_grip * faded).abs() < 0.01, "the grip fades with the reveal");
    host.touch_event(9, ContactPhase::Cancel, start, viewport, 500_003);
    present(&mut host, 900_000);
    open(&mut host, 1, 1_000_000);
    present(&mut host, 2_000_000);
    let opened = present(&mut host, 402_000_000);
    assert_eq!(grip_alpha(&host, &opened), 0., "an open row hides its grip");
    let actions = tray(&host);
    assert_eq!(actions.len(), 3, "all three real enabled actions must own mounted hits");
    let width: f32 = actions.iter().map(|(r, _)| r.width).sum();
    assert!((width - policy.reveal_width()).abs() < 0.01);
    assert!((actions[0].0.x - (original.max_x() - width)).abs() < 0.01);
    assert!((actions[2].0.max_x() - original.max_x()).abs() < 0.01);
    let a = actions[0].0;
    let point = [a.x + a.width * 0.5, a.y + a.height * 0.5];
    host.touch_event(2, ContactPhase::Down, point, viewport, 500_000_000);
    let close = [point[0] + 48., point[1]];
    assert!(host.touch_event(2, ContactPhase::Move, close, viewport, 500_000_001).needs_rebuild);
    present(&mut host, 500_000_001);
    let up = host.touch_event(2, ContactPhase::Up, close, viewport, 500_000_002);
    assert!(up.ui_actions().next().is_none(), "closing the tray does not invoke its pressed action");
    present(&mut host, 500_000_003);
    let released = original.x - row(&host, id).unwrap().1.x;
    assert!((released - (width - 48.)).abs() < 0.5, "the settle starts from the released offset");
    present(&mut host, 575_000_000);
    let settling = original.x - row(&host, id).unwrap().1.x;
    assert!(settling > 0. && settling < released * 0.5, "the row settles on its spring: {settling}");
    assert!(host.has_active_transitions());
    let grab = [start[0] - settling, start[1]];
    assert!(host.touch_event(5, ContactPhase::Down, grab, viewport, 575_000_001).consumed);
    host.touch_event(5, ContactPhase::Move, [grab[0] - 20., grab[1]], viewport, 575_000_002);
    present(&mut host, 575_000_003);
    let dragged = original.x - row(&host, id).unwrap().1.x;
    assert!((dragged - (settling + 20.)).abs() < 0.01, "grabbing a settling row continues from its painted offset: {dragged} after {settling}");
    host.touch_event(5, ContactPhase::Move, [grab[0] + 200., grab[1]], viewport, 575_000_004);
    present(&mut host, 575_000_005);
    host.touch_event(5, ContactPhase::Up, [grab[0] + 200., grab[1]], viewport, 575_000_006);
    present(&mut host, 1_000_000_000);
    assert!(tray(&host).is_empty());
    assert_eq!(row(&host, id).unwrap().1, original);

    open(&mut host, 3, 1_100_000_000);
    present(&mut host, 1_101_000_000);
    present(&mut host, 1_501_000_000);
    let (action_rect, action) = tray(&host).into_iter().find(|(_, a)| matches!(a,
        UiAction::Layer { action: LayerAction::Duplicate { .. } })).unwrap();
    let p = [action_rect.x + action_rect.width * 0.5, action_rect.y + action_rect.height * 0.5];
    host.touch_event(4, ContactPhase::Down, p, viewport, 1_600_000_000);
    let up = host.touch_event(4, ContactPhase::Up, p, viewport, 1_600_000_001);
    assert!(up.ui_actions().any(|a| a == &action));
    present(&mut host, 1_600_000_002);
    present(&mut host, 2_000_000_000);
    assert!(tray(&host).is_empty(), "invoking an actual tray action closes its reveal");
}

#[test]
fn mounted_layer_right_swipe_follows_the_finger_caps_and_springs_back_without_overshoot() {
    let viewport = [1600., 1000.];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let mut host = WorkspaceHost::new();
    host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
    let mut seq = 0;
    let mut present = |host: &mut WorkspaceHost, t| {
        host.build_scene(viewport, 1., Some(true), t);
        seq += 1;
        host.record_submitted_scene(seq);
        host.ack_scene_presented(seq);
    };
    present(&mut host, 0);
    let row = |host: &WorkspaceHost| host.latest_layout().hits.iter().find_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
        Some((_, PanelPart::LayerRow { geometry, right_swipe: Some(LayerAction::ToggleAlphaLock { .. }), .. })) => Some(geometry.at_hit(*rect).row),
        _ => None,
    });
    let original = row(&host).expect("mounted row with an alpha-lock right swipe");
    let start = [original.x + original.width * 0.5, original.y + original.height * 0.5];
    let shift = |host: &WorkspaceHost| row(host).unwrap().x - original.x;
    let cap = layer_ui::PANEL_CONTROL_METRICS.layer_swipe_action_width;
    let ctk::Curve::Spring { stiffness, mass, .. } = ctk::settle::CAROUSEL_SPRING.curve() else { panic!("spring token") };
    let omega = (stiffness / mass).sqrt();
    assert!(host.touch_event(1, ContactPhase::Down, start, viewport, 1_000_000).consumed);
    host.touch_event(1, ContactPhase::Move, [start[0] + 40., start[1]], viewport, 2_000_000);
    present(&mut host, 2_000_000);
    assert_eq!(shift(&host), 40., "the row follows the finger 1:1");
    host.touch_event(1, ContactPhase::Move, [start[0] + 200., start[1]], viewport, 3_000_000);
    present(&mut host, 3_000_000);
    assert_eq!(shift(&host), cap, "the pull stops hard at one action width");
    let up = host.touch_event(1, ContactPhase::Up, [start[0] + 200., start[1]], viewport, 4_000_000);
    let toggles: Vec<_> = up.ui_actions().cloned().collect();
    assert!(matches!(toggles.as_slice(), [UiAction::Layer { action: LayerAction::ToggleAlphaLock { .. } }]), "{toggles:?}");
    for action in toggles { session.dispatch(action).unwrap(); }
    host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 2), 4_000_000);
    let (mut previous, mut settled) = (cap, None);
    for frame in 0..=120u64 {
        let elapsed = frame * 8_000_000;
        present(&mut host, 4_000_000 + elapsed);
        let current = shift(&host);
        assert!(current <= previous && current >= 0., "the return is monotonic without overshoot at {elapsed} ns: {current} after {previous}");
        let t = elapsed as f32 * 1e-9;
        if current > 0. { assert!((current - cap * (1. + omega * t) * (-omega * t).exp()).abs() < 0.05, "critically damped from rest at the cap at {elapsed} ns"); }
        if settled.is_none() && !host.has_active_transitions() { settled = Some((t, current)); }
        previous = current;
    }
    let (t, rest) = settled.expect("the spring settles");
    assert!(rest == 0. && t <= 9. / omega, "settles at {t} s within the token's 9/omega");
}

#[test]
fn mounted_layer_thumbnail_selection_ring_contracts_in_and_expands_out_on_the_squircle() {
    let viewport = [1600., 1000.];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let mut host = WorkspaceHost::new();
    host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
    host.build_scene(viewport, 1., Some(true), 0);
    let thumbs: Vec<_> = host.latest_layout().hits.iter().filter_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
        Some((_, PanelPart::LayerRow { id, geometry, .. })) => Some((id, geometry.at_hit(*rect).thumb)),
        _ => None,
    }).collect();
    let editing = |s: &UiSession<DummyRenderer>| s.state().layers.iter().find(|l| l.content_selected).map(|l| l.id).unwrap();
    let before = editing(&session);
    let (after, _) = *thumbs.iter().find(|(id, _)| *id != before).expect("a second layer thumbnail");
    let thumb = |id| thumbs.iter().find(|(t, _)| *t == id).unwrap().1;
    let ring = |built: &crate::host::BuiltScene, id| built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
        DrawCmd::StrokeQuad { rect, width, offset, align: ctk_scene::StrokeAlign::Outside, shape, color, transform, .. }
            if world_rect_of_cmd(&built.scene, *rect, *transform) == thumb(id) => Some((*width, *offset, color[3], *shape)),
        _ => None,
    });
    let first = host.build_scene(viewport, 1., Some(true), 1_000_000);
    assert_eq!(ring(&first, before).map(|r| (r.0, r.1, r.3)), Some((3., -2., ctk_scene::ShapeKind::Squircle)), "a settled ring is the libadwaita outline");
    session.dispatch(UiAction::Layer { action: LayerAction::Select { id: after, mask: false } }).unwrap();
    assert_eq!(editing(&session), after);
    host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 2), 2_000_000);
    let start = host.build_scene(viewport, 1., Some(true), 2_000_000);
    assert!(ring(&start, after).is_none() && ring(&start, before).is_some_and(|r| r.0 == 3.));
    let mid = host.build_scene(viewport, 1., Some(true), 2_000_000 + control_state_ns() / 2);
    let (growing, shrinking) = (ring(&mid, after).unwrap(), ring(&mid, before).unwrap());
    assert!(growing.0 > 1.5 && growing.0 < 3. && growing.1 > -2. && growing.1 < 1. && growing.2 < 1., "{growing:?}");
    assert!((growing.0 + shrinking.0 - 3.).abs() < 0.01 && (growing.1 + shrinking.1 - 2.).abs() < 0.01, "deselect reverses the same transition");
    let end = host.build_scene(viewport, 1., Some(true), 260_000_000);
    assert_eq!((ring(&end, after).map(|r| (r.0, r.1)), ring(&end, before)), (Some((3., -2.)), None));
    assert!(!end.animating);
}

#[test]
fn mounted_control_hover_eases_on_the_control_state_token_and_reduced_motion_is_instant() {
    let viewport = [1600., 1000.];
    let state = control_state_ns();
    for reduced in [false, true] {
        let mut session = test_session();
        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(reduced);
        host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
        host.build_scene(viewport, 1., Some(true), 0);
        let blend = host.target_rect(TargetQuery::LayerBlend).unwrap();
        let fill = |built: &crate::host::BuiltScene| built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::QuadSdf { rect, fill, transform, .. } if world_rect_of_cmd(&built.scene, *rect, *transform) == blend => Some(*fill),
            _ => None,
        }).unwrap();
        let rest = fill(&host.build_scene(viewport, 1., Some(true), 1_000_000));
        host.pointer_hover(Some([blend.x + blend.width * 0.5, blend.y + blend.height * 0.5]), 2_000_000);
        let [start, mid, end] = [2_000_000, 2_000_000 + state / 2, 2_000_000 + state].map(|t| host.build_scene(viewport, 1., Some(true), t));
        let hovered = fill(&end);
        assert_ne!(hovered, rest);
        assert!(!end.animating, "the hover settles within the control state token");
        if reduced {
            assert!(fill(&start) == hovered && !start.animating, "reduced motion shows the hover at once");
        } else {
            assert_eq!(fill(&start), rest, "the hover eases from the resting fill");
            let between = fill(&mid);
            assert!(between != rest && between != hovered && mid.animating, "{between:?}");
        }
    }
}

struct LayerListChange {
    host: WorkspaceHost,
    list: ctk_scene::Rect,
    labels: std::collections::HashMap<u64, String>,
    scenes: [crate::host::BuiltScene; 4],
    start_hits: std::collections::HashMap<u64, Option<ctk_scene::Rect>>,
}

impl LayerListChange {
    const START: u64 = 2_000_000;

    fn run(reduced: bool, setup: &[UiAction], change: impl FnOnce(&layer_ui::UiState) -> Vec<UiAction>) -> Self {
        let viewport = [1600., 1000.];
        let mut session = test_session();
        for action in setup { session.dispatch(action.clone()).unwrap(); }
        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(reduced);
        host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
        host.build_scene(viewport, 1., Some(true), 0);
        let list = host.target_rect(TargetQuery::LayersList).unwrap();
        let mut labels: std::collections::HashMap<_, _> = session.state().layers.iter().map(|layer| (layer.id, layer.label.clone())).collect();
        let before = host.build_scene(viewport, 1., Some(true), 1_000_000);
        for action in change(session.state()) { session.dispatch(action).unwrap(); }
        labels.extend(session.state().layers.iter().map(|layer| (layer.id, layer.label.clone())));
        host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 2), Self::START);
        let start = host.build_scene(viewport, 1., Some(true), Self::START);
        let start_hits = labels.keys().map(|&id| (id, host.target_rect(TargetQuery::LayerRow(id)))).collect();
        let settle = (layer_ui_kit::CAPY_METRICS.motion.navigation.curve().spring_settle_seconds().unwrap() * 1e9) as u64;
        let mid = host.build_scene(viewport, 1., Some(true), Self::START + settle / 6);
        let end = host.build_scene(viewport, 1., Some(true), Self::START + settle * 2);
        Self { host, list, labels, scenes: [before, start, mid, end], start_hits }
    }

    fn label(&self, scene: usize, id: u64) -> Option<(f32, f32)> {
        let built = &self.scenes[scene];
        built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if *run.text == self.labels[&id] => Some(world_rect_of_cmd(&built.scene, run.rect, run.transform))
                .filter(|rect| self.list.contains([rect.x, rect.y])).map(|rect| (rect.y, run.color[3])),
            _ => None,
        })
    }

    fn y(&self, scene: usize, id: u64) -> f32 { self.label(scene, id).unwrap().0 }

    fn hits_are_final_from_the_first_frame(&self) {
        for (id, hit) in &self.start_hits { assert_eq!(self.host.target_rect(TargetQuery::LayerRow(*id)), *hit, "layer {id} hit region"); }
        assert!(!self.scenes[3].animating, "the list settles within the reorder spring");
    }
}

const BEFORE: usize = 0;
const START: usize = 1;
const MID: usize = 2;
const END: usize = 3;

#[test]
fn mounted_layer_insert_shifts_rows_and_reveals_the_new_row_while_hits_stay_put() {
    for reduced in [false, true] {
        let mut before = Vec::new();
        let run = LayerListChange::run(reduced, &[], |state| {
            before = state.layers.iter().map(|layer| layer.id).collect();
            vec![UiAction::Invoke { command: CommandId::AddLayer }]
        });
        let (old, added) = (before[0], *run.labels.keys().find(|id| !before.contains(id)).unwrap());
        run.hits_are_final_from_the_first_frame();
        let (before, after) = (run.y(BEFORE, old), run.y(END, old));
        assert!(after > before && run.label(END, added).unwrap().1 > 0.);
        if reduced {
            assert!(run.y(START, old) == after && run.label(START, added) == run.label(END, added) && !run.scenes[START].animating);
        } else {
            assert_eq!(run.y(START, old), before, "the shifted row starts where it was");
            assert_eq!(run.label(START, added).unwrap().1, 0., "the inserted row fades in from nothing");
            let moving = run.y(MID, old);
            assert!(moving > before && moving < after && run.scenes[MID].animating, "{before} < {moving} < {after}");
        }
    }
}

#[test]
fn mounted_layer_delete_fades_the_row_out_while_the_rows_below_close_the_gap() {
    let add = UiAction::Invoke { command: CommandId::AddLayer };
    for reduced in [false, true] {
        let mut ids = Vec::new();
        let run = LayerListChange::run(reduced, &[add.clone(), add.clone()], |state| {
            ids = state.layers.iter().map(|layer| layer.id).collect();
            vec![UiAction::Layer { action: LayerAction::Select { id: ids[0], mask: false } }, UiAction::Invoke { command: CommandId::DeleteLayer }]
        });
        let (removed, below) = (ids[0], ids[1]);
        run.hits_are_final_from_the_first_frame();
        assert_eq!(run.start_hits[&removed], None, "a removed row never takes input");
        assert!(run.label(END, removed).is_none() && run.y(END, below) < run.y(BEFORE, below));
        if reduced {
            assert!(run.label(START, removed).is_none() && run.y(START, below) == run.y(END, below));
        } else {
            let (shown, fading) = (run.label(START, removed).unwrap(), run.label(MID, removed).unwrap());
            assert_eq!(shown, run.label(BEFORE, removed).unwrap(), "the removed row keeps its last frame");
            assert!(fading.0 == shown.0 && fading.1 > 0. && fading.1 < shown.1, "it fades out in place on the fast token: {fading:?}");
            let closing = run.y(MID, below);
            assert!(run.y(START, below) == run.y(BEFORE, below) && closing < run.y(BEFORE, below) && closing > run.y(END, below));
        }
    }
}

#[test]
fn mounted_layer_reorder_slides_rows_from_their_old_places() {
    let add = UiAction::Invoke { command: CommandId::AddLayer };
    for reduced in [false, true] {
        let mut ids = Vec::new();
        let run = LayerListChange::run(reduced, &[add.clone(), add.clone()], |state| {
            ids = state.layers.iter().map(|layer| layer.id).collect();
            vec![UiAction::Layer { action: LayerAction::Select { id: ids[0], mask: false } }, UiAction::Invoke { command: CommandId::LowerLayer }]
        });
        let (lowered, raised) = (ids[0], ids[1]);
        run.hits_are_final_from_the_first_frame();
        assert!(run.y(END, lowered) == run.y(BEFORE, raised) && run.y(END, raised) == run.y(BEFORE, lowered), "the rows swap places");
        for id in [lowered, raised] {
            let (from, mid, to) = (run.y(BEFORE, id), run.y(MID, id), run.y(END, id));
            if reduced {
                assert_eq!(run.y(START, id), to);
            } else {
                assert_eq!(run.y(START, id), from, "layer {id} starts where it was");
                assert!(mid > from.min(to) && mid < from.max(to), "layer {id} slides: {from} {mid} {to}");
            }
        }
    }
}

#[test]
fn mounted_layer_connection_lines_follow_the_row_slide() {
    let add = UiAction::Invoke { command: CommandId::AddLayer };
    for reduced in [false, true] {
        let mut session = test_session();
        for _ in 0..2 { session.dispatch(add.clone()).unwrap(); }
        let clipped = session.state().layers[1].id;
        let setup = [add.clone(), add.clone(), UiAction::Layer { action: LayerAction::Clip { id: clipped, value: true } }];
        let run = LayerListChange::run(reduced, &setup, |state| vec![
            UiAction::Layer { action: LayerAction::Select { id: state.layers[0].id, mask: false } }, UiAction::Invoke { command: CommandId::DeleteLayer },
        ]);
        let line = |scene: usize| run.scenes[scene].scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::QuadSdf { rect, transform, .. } if rect.width == 2.0 && rect.height > 8.0 => {
                Some(world_rect_of_cmd(&run.scenes[scene].scene, *rect, *transform)).filter(|r| run.list.contains([r.x, r.y])).map(|r| r.y)
            }
            _ => None,
        }).expect("clip connection line");
        let moved = |scene: usize| (line(scene) - line(BEFORE), run.y(scene, clipped) - run.y(BEFORE, clipped));
        for scene in [START, MID, END] {
            let (line_moved, row_moved) = moved(scene);
            assert!((line_moved - row_moved).abs() < 0.01, "scene {scene}: the line moves with its rows ({line_moved} vs {row_moved})");
        }
        assert!(moved(END).0 < 0.);
        if !reduced { assert!(moved(START).0 == 0. && moved(MID).0 < 0. && moved(MID).0 > moved(END).0); }
    }
}

#[test]
fn mounted_focus_rings_fade_in_and_out_on_the_control_state_token() {
    let viewport = [1600., 1000.];
    let fast = layer_ui_kit::CAPY_METRICS.motion.control_state().duration.as_nanos() as u64;
    for reduced in [false, true] {
        let mut session = test_session();
        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(reduced);
        host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
        host.build_scene(viewport, 1., Some(true), 0);
        let blend = host.target_rect(TargetQuery::LayerBlend).unwrap();
        let ring = |host: &mut WorkspaceHost, t: u64| find_focus_ring_around(&host.build_scene(viewport, 1., Some(true), t).scene, blend);
        host.set_focused_a11y_node_keyboard(Some(crate::a11y::LAYER_BLEND_NODE_ID));
        assert_eq!(host.focused_a11y_node(), Some(crate::a11y::LAYER_BLEND_NODE_ID), "focus moves at once");
        let [appearing, growing, shown] = [10_000_000, 10_000_000 + fast / 2, 10_000_000 + fast].map(|t| ring(&mut host, t));
        let full = shown.expect("a settled focus ring").1;
        let _ = host.focus_canvas(200_000_000);
        assert_ne!(host.focused_a11y_node(), Some(crate::a11y::LAYER_BLEND_NODE_ID), "blur moves at once");
        let [leaving, shrinking, gone] = [200_000_000, 200_000_000 + fast / 2, 200_000_000 + fast].map(|t| ring(&mut host, t));
        assert!(gone.is_none(), "the ring is gone within the token");
        if reduced {
            assert!(appearing == shown && leaving.is_none() && growing == shown && shrinking.is_none());
        } else {
            assert!(appearing.is_none() && leaving == shown, "rings start from their previous state");
            let (grow, shrink) = (growing.unwrap().1, shrinking.unwrap().1);
            assert!(grow > 0. && grow < full && shrink > 0. && shrink < full, "{grow} {shrink} {full}");
        }
    }
}

#[test]
fn mounted_layer_drop_preview_only_paints_the_current_owner_receipt() {
    let viewport = [1600., 1000.];
    let mut session = test_session();
    for _ in 0..3 { session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap(); }
    let snapshot = apply_host_measurements(&mut session, viewport, 1., 1);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snapshot.clone(), 0);
    host.build_scene(viewport, 1., Some(true), 0);
    let rows: Vec<_> = host.latest_layout().hits.iter().filter_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit) {
        Some((_, PanelPart::LayerRow { id, geometry, .. })) => Some((id, geometry.at_hit(*rect))),
        _ => None,
    }).collect();
    let (source, geometry, target, other, destination, expected) = rows.iter().find_map(|(source, geometry)| {
        if geometry.grip.is_none() || !snapshot.document.layers.iter().any(|l| l.id == *source && l.drag_from_handle) { return None; }
        rows.iter().find_map(|(target, other)| {
            if source == target || snapshot.document.layers.iter().any(|l| l.id == *target && l.paper.is_some()) { return None; }
            let point = [other.thumb.x + other.thumb.width * 0.5, other.thumb.y + other.thumb.height * 0.5];
            let fraction = (point[1] - other.row.y) / other.row.height;
            let hint = session.layer_drop_preview(*source, *target, fraction, layer_ui::LayerDropSurface::Thumbnail)?;
            matches!(hint.position, layer_ui::LayerDropPosition::Above | layer_ui::LayerDropPosition::Below)
                .then_some((*source, *geometry, *target, *other, point, hint))
        })
    }).expect("mounted nonadjustment source with an authoritative valid thumbnail reorder");
    let grip = geometry.grip.unwrap();
    let start = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
    let has_attach = |built: &crate::host::BuiltScene| built.scene.display_list.commands.iter().any(|cmd| match cmd {
        DrawCmd::QuadSdf { rect, transform, fill, .. } =>
            (fill[3] - 0.12).abs() < 0.001 && world_rect_of_cmd(&built.scene, *rect, *transform) == other.thumb,
        _ => false,
    });
    assert!(host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, viewport, 1).consumed);
    let out = host.pointer_event(ContactPhase::Move, PointerButton::Primary, destination, viewport, 2);
    let Some(UiAction::LayerDropPreview { probe }) = out.into_ui_actions().find(|a| matches!(a, UiAction::LayerDropPreview { .. })) else { panic!("actual mounted owner preview request") };
    assert_eq!((probe.source, probe.target, probe.surface), (source, target, layer_ui::LayerDropSurface::Thumbnail));
    assert!(!has_attach(&host.build_scene(viewport, 1., Some(true), 2)), "no speculative Attach before owner receipt");
    let nearby = [destination[0] + 1., destination[1]];
    let stationary_band = host.pointer_event(ContactPhase::Move, PointerButton::Primary, nearby, viewport, 3);
    assert!(!stationary_band.needs_rebuild && stationary_band.ui_actions().next().is_none());
    let change = session.dispatch(UiAction::LayerDropPreview { probe: probe.clone() }).unwrap();
    assert!(!change.needs_present());
    let receipt = std::sync::Arc::new(snapshot.publish_session(&mut session, change, 1));
    assert_eq!(receipt.layer_drop_receipt.as_ref().unwrap().hint, Some(expected));
    host.update_snapshot(receipt.clone(), 4);
    let painted = host.build_scene(viewport, 1., Some(true), 4);
    assert!(!has_attach(&painted), "a nonadjustment thumbnail must never show Attach");
    let hint_geometry = rows.iter().find(|(id, _)| *id == expected.target).unwrap().1.row;
    let hint_y = if expected.position == layer_ui::LayerDropPosition::Above { hint_geometry.y } else { hint_geometry.max_y() - 2. };
    let line = ctk_scene::Rect::new(hint_geometry.x, hint_y, hint_geometry.width, 2.);
    let has_line = |built: &crate::host::BuiltScene| built.scene.display_list.commands.iter().any(|cmd| match cmd {
        DrawCmd::QuadSdf { rect, transform, .. } => world_rect_of_cmd(&built.scene, *rect, *transform) == line,
        _ => false,
    });
    assert!(has_line(&painted), "the real accepted owner line is painted");

    host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, destination, viewport, 5);
    host.build_scene(viewport, 1., Some(true), 5);
    host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, viewport, 6);
    let next = host.pointer_event(ContactPhase::Move, PointerButton::Primary, destination, viewport, 7);
    let Some(UiAction::LayerDropPreview { probe: next }) = next.into_ui_actions().find(|a| matches!(a, UiAction::LayerDropPreview { .. })) else { panic!("replacement contact request") };
    assert_ne!(probe.contact, next.contact);
    host.update_snapshot(receipt, 8);
    let stale = host.build_scene(viewport, 1., Some(true), 8);
    assert!(!has_line(&stale) && !has_attach(&stale), "previous contact's receipt cannot paint the replacement drag");
    let mut invalid = next.clone();
    invalid.request += 1;
    invalid.document_revision += 1;
    let invalid_change = session.dispatch(UiAction::LayerDropPreview { probe: invalid.clone() }).unwrap();
    let invalid_receipt = snapshot.publish_session(&mut session, invalid_change, 2);
    assert_eq!(invalid_receipt.layer_drop_receipt.as_ref().unwrap().hint, None);
    invalid.document_revision = next.document_revision;
    invalid.workspace = Some("missing-workspace".into());
    let invalid_change = session.dispatch(UiAction::LayerDropPreview { probe: invalid }).unwrap();
    assert_eq!(snapshot.publish_session(&mut session, invalid_change, 3).layer_drop_receipt.as_ref().unwrap().hint, None);
    host.pointer_event(ContactPhase::Cancel, PointerButton::Primary, destination, viewport, 9);
}
#[test]
fn mounted_tool_dropdown_paints_and_announces_only_the_selected_sample_size() {
    let vp = [1440., 1800.];
    for dark in [false, true] {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 1800], WorkspacePreset::Illustrator);
        session.dispatch(UiAction::Invoke { command: CommandId::Eyedropper }).unwrap();
        p6_show_panel(&mut session, Panel::ToolSettings);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        for (step, next) in layer_ui::COLOR_SAMPLE_WIDTHS.into_iter().cycle().skip(1).take(layer_ui::COLOR_SAMPLE_WIDTHS.len()).enumerate() {
            let current = session.state().color_picker.sample_width;
            let t = step as u64 * 10 + 1;
            host.update_snapshot(apply_host_measurements(&mut session, vp, 1., t), t);
            host.build_scene(vp, 1., Some(dark), t);
            let opener = host.latest_layout().hits.iter().find_map(|(_, hit)| match host.latest_layout().parts.panel(*hit) {
                Some((Panel::ToolSettings, PanelPart::Menu { model, node, .. })) if model.sections.iter().flatten().any(|row| matches!(&row.action, Some(UiAction::ToolbarEdit { action, .. }) if matches!(**action, UiAction::SetColorSampleSize { .. }))) => Some(node),
                _ => None,
            }).expect("mounted Sample size field");
            assert!(a11y_click(&mut host, opener, t + 1).popup_changed);
            let scene = host.popup_scene(ctk::PopupSlot::Menu, Some(dark), 1.).unwrap();
            let tree = host.native_popup_a11y().unwrap();
            let rows = &host.active_menu_popup().unwrap().items;
            let label = |width| rows.iter().find(|row| matches!(&row.action, Some(UiAction::ToolbarEdit { action, .. }) if **action == UiAction::SetColorSampleSize { width })).unwrap().label.as_str();
            let (active, target) = (label(current), label(next));
            let text = scene.text_runs_in_view().find(|(run, _)| run.text.as_ref() == active).unwrap().1;
            let dots: Vec<_> = scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                DrawCmd::QuadSdf { rect, fill, shape: ctk_scene::ShapeKind::Circle, transform, .. }
                    if rect.width == rect.height && rect.width > 0. && rect.height < text.height && fill[3] > 0. =>
                    Some(world_rect_of_cmd(&scene, *rect, *transform)),
                _ => None,
            }).collect();
            assert_eq!(dots.len(), 1, "{current:?} must draw one radio dot (dark={dark})");
            assert!(dots[0].max_x() < text.x && (dots[0].y + dots[0].height * 0.5 - text.y - text.height * 0.5).abs() <= 1.);
            let ink = scene.text_runs_in_view().find(|(run, _)| run.text.as_ref() == active).unwrap().0.color;
            let rings: Vec<_> = scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                DrawCmd::QuadSdf { rect, fill, border_color, border_width, shape: ctk_scene::ShapeKind::Circle, transform, .. }
                    if fill[3] == 0. && *border_width == 1. && border_color[..3] == ink[..3] && (border_color[3] - ink[3] * 0.30).abs() < 1e-4 =>
                    Some(world_rect_of_cmd(&scene, *rect, *transform)),
                _ => None,
            }).collect();
            assert_eq!(rings.len(), layer_ui::COLOR_SAMPLE_WIDTHS.len(), "every radio row draws its outline (dark={dark})");
            assert!(rings.iter().all(|ring| ring.width == 18. && ring.height == 18.));
            assert!(rings.iter().any(|ring| ring.max_x() + 6. == text.x), "the outline ends one GTK indicator margin before its label");
            assert!(dots[0].width == 8. && rings.iter().any(|ring| ring.x + 5. == dots[0].x && ring.y + 5. == dots[0].y));
            let mut activate = None;
            let mut rows = 0;
            for (id, node) in &tree.nodes {
                let Some(checked) = node.toggled() else { continue };
                rows += 1;
                assert_eq!(node.role(), accesskit::Role::MenuItemRadio);
                assert_eq!(checked, ctk::a11y::toggled(node.label() == Some(active)));
                if node.label() == Some(target) { activate = Some(*id); }
            }
            assert_eq!(rows, layer_ui::COLOR_SAMPLE_WIDTHS.len());
            let outcome = a11y_click(&mut host, activate.unwrap(), t + 2);
            for action in outcome.into_ui_actions() { session.dispatch(action).unwrap(); }
            assert_eq!(session.state().color_picker.sample_width, next);
        }
    }
}

#[test]
fn mounted_g_pen_taper_segments_follow_all_four_modes_in_both_themes() {
    use CommandId::{TaperAuto, TaperFixed, TaperOff, TaperProportional};
    let modes = [TaperAuto, TaperOff, TaperFixed, TaperProportional];
    let vp = [1440., 1800.];
    for dark in [false, true] {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 1800], WorkspacePreset::Illustrator);
        session.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
        session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 }).unwrap();
        p6_show_panel(&mut session, Panel::ToolSettings);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        for (step, current) in modes.into_iter().enumerate() {
            let anchor = session.state().tool_extra.iter().find_map(|option| match option {
                layer_ui::ToolOption::Choice { id: "taper", before, .. } => *before, _ => None,
            }).unwrap();
            if !session.state().tool_panel_settings().any(|setting| setting.id == anchor) {
                use layer_ui::BrushSettingsAction::{Close, Open, ShowInToolPanel};
                for action in [Open, ShowInToolPanel { setting: anchor.into() }, Close] {
                    session.dispatch(UiAction::BrushSettings { action }).unwrap();
                }
            }
            let t = (step as u64 + 1) * 100_000_000;
            host.update_snapshot(apply_host_measurements(&mut session, vp, 1., step as u64 + 1), t);
            let (frame, inventory) = host.build_scene_with_inventory(vp, 1., Some(dark), t);
            let buttons = &inventory.panels["ToolSettings"].elements;
            let tree = host.build_accessibility_tree();
            let mut next = None;
            for command in modes {
                let active = current == command;
                let label = session.command(command).label;
                let b = buttons.iter().find(|e| e.kind == ElementKind::Toggle && e.text.as_deref() == Some(&label)).expect("mounted taper segment");
                let [x, y, w, h] = b.rect;
                let (node, button) = tree.nodes.iter().find(|(_, n)| n.label() == Some(&label) && n.bounds().is_some_and(|r| r.x0 <= f64::from(x + w / 2.) && r.x1 >= f64::from(x + w / 2.) && r.y0 <= f64::from(y + h / 2.) && r.y1 >= f64::from(y + h / 2.))).unwrap();
                assert_eq!(button.role(), accesskit::Role::RadioButton);
                assert_eq!(button.toggled(), Some(ctk::a11y::toggled(active)));
                let ink = frame.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::QuadSdf { rect, fill, transform, .. } if world_rect_of_cmd(&frame.scene, *rect, *transform) == ctk_scene::Rect::new(x, y, w, h) => Some(fill[3]),
                    _ => None,
                });
                assert_eq!(ink.is_some_and(|alpha| alpha > 0.), active, "{command:?} selected surface");
                if command == modes[(step + 1) % modes.len()] { next = Some(*node); }
            }
            for action in a11y_click(&mut host, next.unwrap(), t + 1).into_ui_actions() { session.dispatch(action).unwrap(); }
        }
    }
}

pub(super) fn dialog_node(item: crate::dialogs::DialogItem, target: layer_ui_kit::components::form::FormTarget) -> accesskit::NodeId {
    crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart { item, target }).node().unwrap()
}

fn node_center(host: &mut WorkspaceHost, node: accesskit::NodeId) -> [f32; 2] {
    let center = [600.0, 450.0];
    let found = |host: &WorkspaceHost| host.build_accessibility_tree().nodes.iter().find(|(id, _)| *id == node).and_then(|(_, n)| n.bounds())
        .filter(|b| b.y0 >= 0.0 && b.y1 <= 900.0);
    if found(host).is_none() { host.scroll_event(center, [0.0, -10_000.0], 1); }
    for step in 0..40 {
        host.build_scene([1200.0, 900.0], 1.0, Some(true), 2 + step);
        if let Some(bounds) = found(host) { return [((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32]; }
        host.scroll_event(center, [0.0, 40.0], 3 + step);
    }
    panic!("mounted dialog control")
}

fn publish_dialog(host: &mut WorkspaceHost, session: &mut UiSession<DummyRenderer>, out: crate::UiEventOutcome, prev: &mut Arc<UiSnapshot>, t: u64) {
    for action in out.into_ui_actions() { session.dispatch(action).unwrap(); }
    *prev = snap_from(session, Some(prev), t);
    host.update_snapshot(prev.clone(), t);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), t);
}

fn key(host: &mut WorkspaceHost, keysym: u32, utf8: &str, t: u64) -> crate::UiEventOutcome {
    host.key_event(&KeyPress { keysym, utf8: utf8.into(), modifiers: KeyModifiers::default() }, t)
}

#[test]
fn nd_11_paper_color_drawer_edits_its_color_with_the_full_color_editor_form() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{ColorEditorAction, DialogHeaderAction, NewDrawingAction, NewDrawingDrawerView};
    use layer_ui_kit::components::form::FormTarget as T;
    let viewport = [1200.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::NewDocument }).unwrap();
    session.dispatch(UiAction::NewDrawing { action: NewDrawingAction::Open { screen: None, untitled: 2 } }).unwrap();
    session.dispatch(UiAction::NewDrawing { action: NewDrawingAction::PaperColor }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    for t in 0..30 { host.build_scene(viewport, 1.0, Some(true), t * 20_000_000); }
    let drawer = |session: &UiSession<DummyRenderer>| match session.new_drawing_view().unwrap().drawer.clone() {
        Some(NewDrawingDrawerView::PaperColor(drawer)) => drawer,
        _ => panic!("the paper color drawer is open"),
    };
    let original = drawer(&session).color;
    let (wheel, hex) = (node_bounds(&host, dialog_node(D::ColorWheel, T::Surface)), node_bounds(&host, dialog_node(D::ColorHex, T::Field)));
    assert!(wheel.max_x() < hex.x, "the wheel pane {wheel:?} sits left of the values {hex:?}");
    for (item, target) in [(D::ColorShapes, T::Option(0)), (D::ColorForm(0), T::Activate), (D::ColorValue(0, 0), T::Field), (D::Transparent, T::Option(1))] {
        node_bounds(&host, dialog_node(item, target));
    }
    let tree = host.build_accessibility_tree();
    for absent in [dialog_node(D::ColorPick, T::Activate), dialog_node(D::ColorHex, T::Activate), dialog_node(D::ColorValues(0), T::Activate)] {
        assert!(tree.nodes.iter().all(|(id, _)| *id != absent), "the paper color form has no eyedropper or copy buttons");
    }
    let add_label = session.new_drawing_view().unwrap().copy.add_paper_color.clone();
    let add_tile = |host: &WorkspaceHost| host.build_accessibility_tree().nodes.iter().find(|(_, node)| node.label() == Some(&*add_label)).map(|(id, node)| (*id, node.is_disabled()));
    assert_eq!(add_tile(&host).map(|(_, disabled)| disabled), Some(true), "a paper color already in the list shows the add tile disabled");

    let at = node_center(&mut host, dialog_node(D::ColorWheel, T::Surface));
    let mut actions: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, viewport, 1_000_000).into_ui_actions().collect();
    actions.extend(host.pointer_event(ContactPhase::Move, PointerButton::Primary, [at[0] + 24.0, at[1] - 12.0], viewport, 1_050_000).into_ui_actions());
    actions.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, [at[0] + 24.0, at[1] - 12.0], viewport, 1_100_000).into_ui_actions());
    assert!(!actions.is_empty() && actions.iter().all(|a| matches!(a, UiAction::NewDrawing { action: NewDrawingAction::Color { action: ColorEditorAction::Wheel { .. } } })), "{actions:?}");
    for action in actions { session.dispatch(action).unwrap(); }
    snap = snap_from(&mut session, Some(&snap), 2);
    host.update_snapshot(snap.clone(), 2_000_000);
    host.build_scene(viewport, 1.0, Some(true), 2_000_000);
    let edited = drawer(&session);
    assert_ne!(edited.color, original, "the wheel edits the paper color draft");
    assert_eq!(edited.form.as_ref().unwrap().editor.value, edited.color);

    let red = dialog_node(D::ColorValue(0, 0), T::Field);
    let _ = a11y_action(&mut host, accesskit::Action::SetValue, red, Some(accesskit::ActionData::Value("10".into())), 3_000_000);
    let entered = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 4_000_000);
    publish_dialog(&mut host, &mut session, entered, &mut snap, 5_000_000);
    assert_eq!(drawer(&session).form.unwrap().editor.rows[0].values[0].edit, "10");

    let palette = drawer(&session).palette.len();
    let (add, disabled) = add_tile(&host).expect("the add tile follows the paper colors");
    assert!(!disabled, "a new color can be added");
    click_dialog(&mut host, &mut session, add, &mut snap, 6_000_000);
    assert_eq!(drawer(&session).palette.len(), palette + 1, "the add tile stores the edited color");

    let chosen = drawer(&session).color;
    click_dialog(&mut host, &mut session, dialog_node(D::Header(DialogHeaderAction::Primary), T::Activate), &mut snap, 7_000_000);
    let view = session.new_drawing_view().unwrap();
    assert!(view.drawer.is_none() && view.setup.paper.color == chosen && !view.setup.paper.transparent, "Use Color applies the edited paper color");
}

#[test]
fn new_drawing_dialog_edits_the_shared_draft_by_pointer_accessibility_and_keys_then_creates() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{DialogHeaderAction, NewDrawingAction, Orientation};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::NewDocument }).unwrap();
    session.dispatch(UiAction::NewDrawing { action: NewDrawingAction::Open { screen: None, untitled: 2 } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);

    let landscape = session.new_drawing_view().unwrap().page.orientation == Orientation::Landscape;
    let option = dialog_node(D::Orientation, T::Option(usize::from(!landscape)));
    let at = node_center(&mut host, option);
    let down = host.pointer_click(at, [1200.0, 900.0], 1_000_000);
    publish_dialog(&mut host, &mut session, down, &mut snap, 2_000_000);
    assert_ne!(session.new_drawing_view().unwrap().page.orientation == Orientation::Landscape, landscape);

    let resolution = dialog_node(D::Resolution, T::Field);
    node_center(&mut host, resolution);
    let typed = a11y_action(&mut host, accesskit::Action::SetValue, resolution, Some(accesskit::ActionData::Value("150".into())), 3_000_000);
    assert_eq!(typed.ui_actions().count(), 0, "numeric rows commit on Enter or focus loss");
    assert_eq!(host.focused_a11y_node(), Some(resolution));
    let entered = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 4_000_000);
    publish_dialog(&mut host, &mut session, entered, &mut snap, 5_000_000);
    assert_eq!(session.new_drawing_view().unwrap().setup.resolution, 150);

    let create = dialog_node(D::Header(DialogHeaderAction::Primary), T::Activate);
    let _ = a11y_action(&mut host, accesskit::Action::Focus, create, None, 6_000_000);
    let created = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 7_000_000);
    assert!(created.ui_actions().any(|a| *a == UiAction::NewDrawing { action: NewDrawingAction::Create }));
    publish_dialog(&mut host, &mut session, created, &mut snap, 8_000_000);
    assert!(session.new_drawing_view().is_none());
    let order = session.new_drawing_order().expect("Create leaves an order for the owner");
    assert_eq!(order.setup.resolution, 150);
    assert!(host.build_accessibility_tree().nodes.iter().all(|(id, _)| *id != create));
}

#[test]
fn dlg_1_paper_tiles_share_one_width_like_gtks_homogeneous_box() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::NewDrawingAction;
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::NewDocument }).unwrap();
    session.dispatch(UiAction::NewDrawing { action: NewDrawingAction::Open { screen: None, untitled: 2 } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap, 0);
    for t in 0..30 { host.build_scene([1200.0, 900.0], 1.0, Some(true), t * 20_000_000); }
    let [paper, color] = [D::Paper, D::PaperColor].map(|item| node_bounds(&host, dialog_node(item, T::Activate)));
    assert!((paper.width - color.width).abs() < 0.5, "paper tiles {paper:?} and {color:?} are one width");
}

#[test]
fn dlg_1_new_drawing_floats_gtks_two_panes_inline_rows_and_footer_then_stacks_when_narrow() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{DialogHeaderAction, NewDrawingAction};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::NewDocument }).unwrap();
    session.dispatch(UiAction::NewDrawing { action: NewDrawingAction::Open { screen: None, untitled: 2 } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap, 0);
    for t in 0..30 { host.build_scene([1200.0, 900.0], 1.0, Some(true), t * 20_000_000); }
    let at = |host: &WorkspaceHost, item, target| node_bounds(host, dialog_node(item, target));
    let (preview, name) = (at(&host, D::Preview, T::Activate), at(&host, D::Name, T::Field));
    assert!(preview.max_x() < name.x && (preview.y - name.y).abs() < 4.0, "preview pane {preview:?} sits left of the form pane {name:?}");
    let row = |items: &[(D, T)]| items.iter().map(|(item, target)| { let r = at(&host, *item, *target); r.y + r.height * 0.5 }).collect::<Vec<_>>();
    for line in [row(&[(D::Width, T::Field), (D::Link, T::Activate), (D::Height, T::Field), (D::Unit, T::Activate), (D::Orientation, T::Option(0))]),
        row(&[(D::Space, T::Activate), (D::Depth, T::Activate), (D::Blending, T::Activate)]), row(&[(D::Paper, T::Activate), (D::PaperColor, T::Activate)]),
        row(&[(D::Presets, T::Activate), (D::Header(DialogHeaderAction::Cancel), T::Activate), (D::Header(DialogHeaderAction::Primary), T::Activate)])] {
        assert!(line.iter().all(|y| (y - line[0]).abs() < 1.0), "one GTK row: {line:?}");
    }
    let (presets, cancel, create) = (at(&host, D::Presets, T::Activate), at(&host, D::Header(DialogHeaderAction::Cancel), T::Activate),
        at(&host, D::Header(DialogHeaderAction::Primary), T::Activate));
    assert!(presets.x < preview.max_x() && presets.max_x() < cancel.x && cancel.max_x() < create.x && presets.y > at(&host, D::PaperColor, T::Activate).max_y(),
        "footer holds Presets at the start and Cancel then Create at the end");
    assert!(at(&host, D::Resolution, T::Activate).x > at(&host, D::Resolution, T::Field).x, "common resolutions open from the field's chevron");

    let center = |r: ctk_scene::Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];
    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, center(preview), [1200.0, 900.0], 1_000_000);
    let up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, center(preview), [1200.0, 900.0], 1_100_000);
    assert!(down.ui_actions().chain(up.ui_actions()).any(|a| *a == UiAction::NewDrawing { action: NewDrawingAction::Presets }), "the preview opens Presets");
    let link = host.pointer_event(ContactPhase::Down, PointerButton::Primary, center(at(&host, D::Link, T::Activate)), [1200.0, 900.0], 1_200_000);
    let linked = host.pointer_event(ContactPhase::Up, PointerButton::Primary, center(at(&host, D::Link, T::Activate)), [1200.0, 900.0], 1_300_000);
    assert!(link.ui_actions().chain(linked.ui_actions()).any(|a| matches!(a, UiAction::NewDrawing { action: NewDrawingAction::Linked { .. } })));
    let _ = a11y_action(&mut host, accesskit::Action::Focus, dialog_node(D::Name, T::Field), None, 2_000_000);
    let entered = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 2_100_000);
    assert!(entered.ui_actions().any(|a| *a == UiAction::NewDrawing { action: NewDrawingAction::Create }), "Enter in the name creates, as GTK's entry activate");

    for t in 0..30 { host.build_scene([560.0, 900.0], 1.0, Some(true), 3_000_000 + t * 20_000_000); }
    let (preview, name) = (at(&host, D::Preview, T::Activate), at(&host, D::Name, T::Field));
    assert!(preview.max_y() < name.y && preview.height < 200.0, "below the shared fit width the preview {preview:?} stacks above the form {name:?} at its short size");
}

#[test]
fn preferences_dialog_pages_and_switches_save_shared_settings_and_progress_cancels_its_job() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{HostRequestKind, PreferenceKind, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::OpenSettings { page: SettingsPage::Appearance }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    let view = session.preferences().unwrap();
    let (page, id, active) = view.pages.iter().enumerate().find_map(|(index, page)| page.groups.iter().flat_map(|g| &g.rows)
        .find_map(|row| match row.kind { PreferenceKind::Switch { active } if row.enabled && row.visible => Some((index, row.id, active)), _ => None }))
        .expect("a preferences page with a switch");

    let at = node_center(&mut host, dialog_node(D::Pages, T::Option(page)));
    let opened = host.pointer_click(at, [1200.0, 900.0], 1_000_000);
    publish_dialog(&mut host, &mut session, opened, &mut snap, 2_000_000);
    assert_eq!(session.preferences().unwrap().page, view.pages[page].id);
    let tree = host.build_accessibility_tree();
    let named = tree.nodes.iter().find(|(_, node)| node.author_id() == Some("page-dialog")).and_then(|(_, node)| node.label());
    assert_eq!(named, Some(view.title.as_str()), "the dialog keeps its own name on every page");

    let switch = dialog_node(D::Preference(id), T::Activate);
    for step in 1..=20 {
        if host.build_accessibility_tree().nodes.iter().any(|(node, n)| *node == switch && n.bounds().is_some()) { break; }
        assert!(host.scroll_event([700.0, 450.0], [0.0, 60.0], 2_000_000 + step).needs_rebuild, "the dialog body owns wheel input");
        host.build_scene([1200.0, 900.0], 1.0, Some(true), 2_000_000 + step);
    }
    let at = node_center(&mut host, switch);
    let toggled = host.pointer_click(at, [1200.0, 900.0], 3_000_000);
    publish_dialog(&mut host, &mut session, toggled, &mut snap, 4_000_000);
    let now = session.preferences().unwrap().pages.iter().flat_map(|p| &p.groups).flat_map(|g| &g.rows)
        .find(|row| row.id == id).map(|row| matches!(row.kind, PreferenceKind::Switch { active } if active)).unwrap();
    assert_eq!(now, !active);
    assert!(session.state().requests.iter().any(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. })));

    let closed = key(&mut host, ctk::text_edit::KEYSYM_ESCAPE, "", 5_000_000);
    assert!(closed.ui_actions().any(|a| *a == UiAction::CloseSettings));
    publish_dialog(&mut host, &mut session, closed, &mut snap, 6_000_000);
    assert!(!session.state().settings_open);

    let mut saving = (*snap).clone();
    saving.progress = Some(Arc::new(layer_ui::snapshot::RequestProgress { job: 7, title: "Saving".into(), cancellable: true }));
    host.update_snapshot(Arc::new(saving), 7_000_000);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 7_000_000);
    let cancel = node_center(&mut host, layer_ui_kit::components::header::ids::PROGRESS_CANCEL_NODE_ID);
    let pressed = host.pointer_click(cancel, [1200.0, 900.0], 8_000_000);
    assert!(matches!(pressed.ops.as_slice(), [AppOutputOp::Action(SessionCommand::CancelRequest(7))]));
    let escaped = key(&mut host, ctk::text_edit::KEYSYM_ESCAPE, "", 9_000_000);
    assert!(matches!(escaped.ops.as_slice(), [AppOutputOp::Action(SessionCommand::CancelRequest(7))]));
}

fn surface_motion(host: &WorkspaceHost, built: &crate::BuiltScene, target: &crate::property_nodes::PropertyTarget) -> Option<(f32, f32, [f32; 2])> {
    let (scene, surface) = (&built.scene, host.surface_transform(target.clone()));
    let under = |mut id: TransformId| loop {
        if id == surface { break true; }
        match scene.transforms.get(id).and_then(|node| node.parent) { Some(parent) => id = parent, None => break false }
    };
    scene.display_list.commands.iter().find(|cmd| under(cmd.transform())).map(|cmd| {
        (scene.effects.effective_opacity(cmd.effect()), scene.transforms.world_scale(surface)[0], scene.transforms.world_offset(surface))
    })
}

fn dialog_spring_ns(open: bool) -> u64 {
    let motion = layer_ui_kit::CAPY_METRICS.motion.dialog(false);
    let seconds = if open { motion.enter.curve.spring_settle_seconds() } else { motion.exit.curve.spring_first_arrival().or(motion.exit.curve.spring_settle_seconds()) };
    (seconds.expect("dialogs open and close on springs") * 1e9) as u64 + 1
}

fn surface_motion_at(host: &mut WorkspaceHost, t: u64, target: &crate::property_nodes::PropertyTarget) -> Option<(f32, f32, [f32; 2])> {
    let built = host.build_scene([1200.0, 900.0], 1.0, Some(true), t);
    surface_motion(host, &built, target)
}

#[test]
fn dialogs_spring_in_with_live_input_then_settle_and_neither_scale_nor_move_under_reduced_motion() {
    use crate::property_nodes::PropertyTarget;
    use layer_ui_kit::components::header::ids::{PROGRESS_CANCEL_NODE_ID, PROGRESS_DIALOG_NODE_ID};
    let (motion, ms, viewport) = (layer_ui_kit::CAPY_METRICS.motion, 1_000_000, [1200.0, 900.0]);
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let idle = snap_from(&mut session, None, 1);
    let mut saving = (*idle).clone();
    saving.progress = Some(Arc::new(layer_ui::snapshot::RequestProgress { job: 7, title: "Saving".into(), cancellable: true }));
    let saving = Arc::new(saving);
    let show = |host: &mut WorkspaceHost, snap: &Arc<UiSnapshot>, t: u64| {
        host.update_snapshot(snap.clone(), t);
        host.build_scene(viewport, 1.0, Some(true), t)
    };
    show(&mut host, &idle, 0);
    let dialog = PropertyTarget::Surface(PROGRESS_DIALOG_NODE_ID);
    let opened = show(&mut host, &saving, 10 * ms);
    assert!(opened.animating);
    assert_eq!(surface_motion(&host, &opened, &dialog).map(|(opacity, scale, _)| (opacity, scale)), Some((0.0, motion.floating_sheet_scale)));
    let cancel = node_center(&mut host, PROGRESS_CANCEL_NODE_ID);
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, cancel, viewport, 10 * ms + 1);
    let released = host.pointer_event(ContactPhase::Up, PointerButton::Primary, cancel, viewport, 10 * ms + 2);
    assert!(matches!(released.ops.as_slice(), [AppOutputOp::Action(SessionCommand::CancelRequest(7))]), "input never waits for the entrance");
    let emphasized = motion.emphasized.as_nanos() as u64;
    let (opacity, scale, _) = surface_motion_at(&mut host, 10 * ms + emphasized / 2, &dialog).unwrap();
    assert!(opacity > 0.5 && opacity < 1.0 && scale > motion.floating_sheet_scale && scale < 1.0, "{opacity} {scale}");
    assert_eq!(surface_motion_at(&mut host, 10 * ms + dialog_spring_ns(true), &dialog), None);
    let closed = show(&mut host, &idle, 20 * ms);
    assert!(host.build_accessibility_tree().nodes.iter().all(|(id, _)| *id != PROGRESS_DIALOG_NODE_ID));
    assert_eq!(surface_motion(&host, &closed, &dialog), None);
    host.set_reduced_motion(true);
    let reduced = show(&mut host, &saving, 30 * ms);
    assert_eq!(surface_motion(&host, &reduced, &dialog), None);
    assert!(host.build_accessibility_tree().nodes.iter().any(|(id, _)| *id == PROGRESS_DIALOG_NODE_ID));
}

#[test]
fn alerts_rise_as_bottom_sheets_at_450_px_wide_or_360_px_tall_and_open_as_floating_dialogs_beyond() {
    use crate::property_nodes::PropertyTarget;
    use layer_ui_kit::components::header::ids::PROGRESS_DIALOG_NODE_ID;
    let (motion, ms) = (layer_ui_kit::CAPY_METRICS.motion, 1_000_000);
    let spring = ctk::Transition::spring(ctk::AnimProp::Translation, motion.bottom_sheet.curve());
    let dialog = PropertyTarget::Surface(PROGRESS_DIALOG_NODE_ID);
    for (viewport, sheet) in [([450.0, 800.0], true), ([451.0, 800.0], false), ([900.0, 360.0], true), ([900.0, 361.0], false)] {
        let mut session = test_session();
        let mut host = WorkspaceHost::new();
        let idle = snap_from(&mut session, None, 1);
        let mut saving = (*idle).clone();
        saving.progress = Some(Arc::new(layer_ui::snapshot::RequestProgress { job: 7, title: "Saving".into(), cancellable: true }));
        host.update_snapshot(idle, 0);
        host.build_scene(viewport, 1.0, Some(true), 0);
        host.update_snapshot(Arc::new(saving), 10 * ms);
        let opened = host.build_scene(viewport, 1.0, Some(true), 10 * ms);
        let (opacity, scale, offset) = surface_motion(&host, &opened, &dialog).expect("the alert opens with motion");
        if !sheet {
            assert_eq!((opacity, scale), (0.0, motion.floating_sheet_scale), "{viewport:?} floats");
            continue;
        }
        assert_eq!((opacity, scale, offset[0]), (1.0, 1.0, 0.0), "{viewport:?} rises as a bottom sheet");
        let travel = offset[1];
        assert!(travel > 100.0, "from below the window: {travel}");
        for sampled in [30, 60, 120] {
            let (_, _, offset) = surface_motion_at(&mut host, 10 * ms + sampled * ms, &dialog).expect("still rising");
            let expected = travel * (1.0 - spring.progress(sampled * ms).unwrap());
            assert!((offset[1] - expected).abs() < travel * 0.03, "{viewport:?} at {sampled} ms: {} vs {expected}", offset[1]);
        }
    }
}

#[test]
fn new_drawing_drawers_rise_over_the_page_and_sink_back_on_250_ms_ease_out_cubic_and_switch_instantly_under_reduced_motion() {
    use crate::property_nodes::PropertyTarget;
    use layer_ui::NewDrawingAction;
    use layer_ui_kit::components::header::ids::PAGE_DIALOG_NODE_ID;
    let (motion, viewport, ms) = (layer_ui_kit::CAPY_METRICS.motion, [1200.0, 900.0], 1_000_000);
    let curve = ctk::StackTransition::Sheet.progress(&motion);
    assert_eq!((curve.duration.as_millis(), curve.curve), (250, motion.ease_out));
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::NewDocument }).unwrap();
    session.dispatch(UiAction::NewDrawing { action: NewDrawingAction::Open { screen: None, untitled: 2 } }).unwrap();
    let mut host = WorkspaceHost::new();
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    let stack = ctk::hash_key(("page-dialog", PAGE_DIALOG_NODE_ID.0));
    let offset = |host: &mut WorkspaceHost, t: u64, role: &str| {
        let built = host.build_scene(viewport, 1.0, Some(true), t);
        built.scene.transforms.world_offset(host.surface_transform(PropertyTarget::FormSlider(ctk::hash_key((stack, role)))))
    };
    let mut navigate = |host: &mut WorkspaceHost, action, t| {
        session.dispatch(UiAction::NewDrawing { action }).unwrap();
        publish_dialog(host, &mut session, crate::UiEventOutcome::default(), &mut snap, t);
    };
    let opened = dialog_spring_ns(true);
    assert_eq!(offset(&mut host, opened, "layer"), [0.0; 2], "the first page enters with its dialog");
    navigate(&mut host, NewDrawingAction::Presets, opened);
    let extent = offset(&mut host, opened, "layer")[1];
    assert!(extent > 200.0, "the drawer starts a dialog height below: {extent}");
    assert_eq!(offset(&mut host, opened, "below"), [0.0; 2], "over a page that stays still");
    for sampled in [30, 80, 150, 220] {
        let at = offset(&mut host, opened + sampled * ms, "layer");
        let expected = extent * (1.0 - curve.progress(sampled * ms).unwrap());
        assert!(at[0] == 0.0 && (at[1] - expected).abs() < extent * 0.03, "the drawer is {at:?} at {sampled} ms, not {expected}");
    }
    assert_eq!(offset(&mut host, opened + 300 * ms, "layer"), [0.0; 2], "and rests after 250 ms");
    let closing = opened + 600 * ms;
    navigate(&mut host, NewDrawingAction::Back, closing);
    assert_eq!(offset(&mut host, closing, "leaving"), [0.0; 2]);
    for sampled in [30, 80, 150, 220] {
        let at = offset(&mut host, closing + sampled * ms, "leaving");
        let expected = extent * curve.progress(sampled * ms).unwrap();
        assert!(at[0] == 0.0 && (at[1] - expected).abs() < extent * 0.03, "the drawer is {at:?} at {sampled} ms, not {expected}");
    }
    host.set_reduced_motion(true);
    navigate(&mut host, NewDrawingAction::Presets, opened + 1200 * ms);
    assert_eq!(offset(&mut host, opened + 1200 * ms, "layer"), [0.0; 2]);
}

fn node_bounds(host: &WorkspaceHost, node: accesskit::NodeId) -> ctk_scene::Rect {
    let tree = host.build_accessibility_tree();
    let b = tree.nodes.iter().find(|(id, _)| *id == node).and_then(|(_, n)| n.bounds()).expect("mounted node");
    ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32)
}

fn fading_over(built: &crate::BuiltScene, area: ctk_scene::Rect) -> bool {
    let scene = &built.scene;
    scene.display_list.commands.iter().any(|cmd| {
        let opacity = scene.effects.effective_opacity(cmd.effect());
        opacity > 0.0 && opacity < 1.0 && !cmd.world_bounds(&scene.transforms).intersect(area).is_empty()
    })
}

#[test]
fn closed_dialogs_spring_out_while_input_reaches_what_is_beneath_and_close_instantly_under_reduced_motion() {
    use layer_ui_kit::components::header::ids::PROGRESS_DIALOG_NODE_ID;
    let (ms, viewport) = (1_000_000, [1200.0, 900.0]);
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let idle = snap_from(&mut session, None, 1);
    let mut saving = (*idle).clone();
    saving.progress = Some(Arc::new(layer_ui::snapshot::RequestProgress { job: 7, title: "Saving".into(), cancellable: true }));
    let saving = Arc::new(saving);
    let show = |host: &mut WorkspaceHost, snap: &Arc<UiSnapshot>, t: u64| {
        host.update_snapshot(snap.clone(), t);
        host.build_scene(viewport, 1.0, Some(true), t)
    };
    let close = dialog_spring_ns(false);
    host.set_reduced_motion(true);
    show(&mut host, &saving, 0);
    let card = node_bounds(&host, PROGRESS_DIALOG_NODE_ID);
    assert!(!fading_over(&show(&mut host, &idle, ms), card), "reduced motion closes at once");
    host.set_reduced_motion(false);
    show(&mut host, &saving, 10 * ms);
    host.build_scene(viewport, 1.0, Some(true), 10 * ms + dialog_spring_ns(true));
    let menu = host.target_rect(TargetQuery::MainMenu).unwrap();
    show(&mut host, &idle, 20 * ms);
    assert!(host.build_accessibility_tree().nodes.iter().all(|(id, _)| *id != PROGRESS_DIALOG_NODE_ID));
    assert!(fading_over(&host.build_scene(viewport, 1.0, Some(true), 20 * ms + close / 4), card));
    let pressed = host.pointer_event(ContactPhase::Down, PointerButton::Primary, [menu.x + menu.width * 0.5, menu.y + menu.height * 0.5], viewport, 20 * ms + close / 4 + 1);
    assert!(pressed.popup_changed && host.active_menu_popup().is_some(), "the closing dialog never takes input");
    assert!(!fading_over(&host.build_scene(viewport, 1.0, Some(true), 20 * ms + close), card));
}

#[test]
fn canvas_notices_fade_and_rise_in_with_live_actions_then_settle_and_show_instantly_under_reduced_motion() {
    use crate::property_nodes::PropertyTarget;
    use layer_ui::{Notice, NoticeAction, NoticeActionId};
    use layer_ui_kit::components::header::ids::CANVAS_NOTICE_NODE_ID;
    let (motion, ms, viewport) = (layer_ui_kit::CAPY_METRICS.motion, 1_000_000, [1200.0, 900.0]);
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let idle = snap_from(&mut session, None, 1);
    host.update_snapshot(idle.clone(), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    let show = |host: &mut WorkspaceHost, id: u64, t: u64| {
        let mut next = (*idle).clone();
        let undo = NoticeAction { id: NoticeActionId::Undo, label: "Undo".into(), enabled: true, accent: true, reason: None };
        Arc::make_mut(&mut next.host).notice = Some(Notice { id, name: "Saved".into(), text: "Saved copy".into(), actions: vec![undo] });
        host.update_snapshot(Arc::new(next), t);
        host.build_scene(viewport, 1.0, Some(true), t)
    };
    let notice = PropertyTarget::Surface(CANVAS_NOTICE_NODE_ID);
    let shown = show(&mut host, 1, 10 * ms);
    assert!(shown.animating);
    assert_eq!(surface_motion(&host, &shown, &notice), Some((0.0, 1.0, [0.0, motion.enter_offset])));
    let action = crate::overlays::OverlayPart::NoticeAction { notice_id: 1, action_id: NoticeActionId::Undo, enabled: true }.node().unwrap();
    let at = node_center(&mut host, action);
    host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, viewport, 10 * ms + 1);
    let clicked = host.pointer_event(ContactPhase::Up, PointerButton::Primary, at, viewport, 10 * ms + 2);
    assert!(clicked.ui_actions().any(|a| matches!(a, UiAction::Notice { id: 1, action: Some(NoticeActionId::Undo), .. })), "input never waits for the entrance");
    let standard = motion.standard.as_nanos() as u64;
    let (opacity, _, [_, offset]) = surface_motion_at(&mut host, 10 * ms + standard / 2, &notice).unwrap();
    assert!(opacity > 0.5 && opacity < 1.0 && offset > 0.0 && offset < motion.enter_offset, "{opacity} {offset}");
    assert_eq!(surface_motion_at(&mut host, 10 * ms + standard, &notice), None);
    host.set_reduced_motion(true);
    let reduced = show(&mut host, 2, 20 * ms);
    assert_eq!(surface_motion(&host, &reduced, &notice), None);
}

#[test]
fn brush_settings_opens_like_a_dialog_cross_fades_sections_reveals_more_settings_and_fades_out_without_taking_input() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use crate::property_nodes::PropertyTarget;
    use layer_ui::BrushSettingsAction;
    use layer_ui_kit::components::form::FormTarget as T;
    let floating = layer_ui_kit::components::header::ids::FloatingPanelId::BrushSettings.node();
    let node = |item, target| dialog_node(DialogItem::Brush(item), target);
    let (motion, ms, viewport) = (layer_ui_kit::CAPY_METRICS.motion, 1_000_000, [1200.0, 900.0]);
    let [fast, standard] = [motion.fast, motion.standard].map(|d| d.as_nanos() as u64);
    let mut session = test_session();
    session.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let opened = host.build_scene(viewport, 1.0, Some(true), 0);
    let panel = PropertyTarget::Surface(floating);
    assert_eq!(surface_motion(&host, &opened, &panel).map(|(opacity, scale, _)| (opacity, scale)), Some((0.0, motion.floating_sheet_scale)));
    for action in opened.actions.into_iter().filter(|a| matches!(a, UiAction::BrushSettings { .. })) { session.dispatch(action).unwrap(); }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, dialog_spring_ns(true));
    assert_eq!(surface_motion_at(&mut host, dialog_spring_ns(true), &panel), None);
    let area = node_bounds(&host, floating);

    let view = session.state().brush_settings.clone().unwrap();
    let section = view.sections.iter().position(|group| group.section != view.section).expect("another section");
    click_dialog(&mut host, &mut session, node(B::Sections, T::Option(section)), &mut snap, 10 * ms);
    assert!(fading_over(&host.build_scene(viewport, 1.0, Some(true), 10 * ms + fast / 2), area), "the sections cross-fade");
    assert!(fading_over(&host.build_scene(viewport, 1.0, Some(true), 10 * ms + standard), area), "the cross-fade outlasts 150 ms");
    assert!(!fading_over(&host.build_scene(viewport, 1.0, Some(true), 10 * ms + motion.emphasized.as_nanos() as u64), area));

    let view = session.state().brush_settings.clone().unwrap();
    assert!(view.more.as_ref().is_some_and(|more| !more.open), "the section hides more settings");
    let shown: Vec<_> = view.shown.iter().flat_map(|group| &group.rows).map(|row| row.setting.id).collect();
    click_dialog(&mut host, &mut session, node(B::More, T::Activate), &mut snap, 20 * ms);
    let view = session.state().brush_settings.clone().unwrap();
    let row = view.shown.iter().flat_map(|group| &group.rows).find(|row| !shown.contains(&row.setting.id))
        .expect("More shows another row").clone();
    let slot = node_bounds(&host, node(B::Setting(row.setting.id), T::Slider));
    let label = |built: &crate::BuiltScene| built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
        DrawCmd::TextRun(run) if *run.text == *row.setting.label => Some(world_rect_of_cmd(&built.scene, run.rect, run.transform))
            .filter(|rect| rect.y >= slot.y - rect.height && rect.y < slot.max_y()).map(|_| run.color[3]),
        _ => None,
    });
    assert_eq!(label(&host.build_scene(viewport, 1.0, Some(true), 20 * ms)), Some(0.0), "the opened row fades in from nothing");
    assert!(label(&host.build_scene(viewport, 1.0, Some(true), 20 * ms + standard)).is_some_and(|alpha| alpha > 0.0));

    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 30 * ms);
    assert!(fading_over(&host.build_scene(viewport, 1.0, Some(true), 30 * ms + dialog_spring_ns(false) / 4), area));
    let centre = [area.x + area.width * 0.5, area.y + area.height * 0.5];
    assert!(host.hit_probe(&[centre])[0].as_deref().is_none_or(|hit| !hit.contains("BrushSettings")), "the closing panel never takes input");
    assert!(!fading_over(&host.build_scene(viewport, 1.0, Some(true), 30 * ms + dialog_spring_ns(false)), area));

    host.set_reduced_motion(true);
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 40 * ms);
    assert_eq!(surface_motion_at(&mut host, 40 * ms, &panel), None, "reduced motion opens at once");
}

#[test]
fn dismissed_canvas_notices_fade_out_on_the_fast_tier_without_taking_input_and_vanish_instantly_under_reduced_motion() {
    use layer_ui::{Notice, NoticeAction, NoticeActionId};
    use layer_ui_kit::components::header::ids::CANVAS_NOTICE_NODE_ID;
    let (motion, ms, viewport) = (layer_ui_kit::CAPY_METRICS.motion, 1_000_000, [1200.0, 900.0]);
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let idle = snap_from(&mut session, None, 1);
    let show = |host: &mut WorkspaceHost, id: Option<u64>, t: u64| {
        let mut next = (*idle).clone();
        let undo = NoticeAction { id: NoticeActionId::Undo, label: "Undo".into(), enabled: true, accent: true, reason: None };
        Arc::make_mut(&mut next.host).notice = id.map(|id| Notice { id, name: "Saved".into(), text: "Saved copy".into(), actions: vec![undo] });
        host.update_snapshot(Arc::new(next), t);
        host.build_scene(viewport, 1.0, Some(true), t)
    };
    let fast = motion.fast.as_nanos() as u64;
    show(&mut host, None, 0);
    host.set_reduced_motion(true);
    show(&mut host, Some(1), ms);
    let area = node_bounds(&host, CANVAS_NOTICE_NODE_ID);
    assert!(!fading_over(&show(&mut host, None, 2 * ms), area), "reduced motion dismisses at once");
    host.set_reduced_motion(false);
    show(&mut host, Some(2), 10 * ms);
    host.build_scene(viewport, 1.0, Some(true), 10 * ms + motion.standard.as_nanos() as u64);
    let undo = node_center(&mut host, crate::overlays::OverlayPart::NoticeAction { notice_id: 2, action_id: NoticeActionId::Undo, enabled: true }.node().unwrap());
    show(&mut host, None, 20 * ms);
    assert!(host.build_accessibility_tree().nodes.iter().all(|(id, _)| *id != CANVAS_NOTICE_NODE_ID));
    assert!(fading_over(&host.build_scene(viewport, 1.0, Some(true), 20 * ms + fast / 2), area));
    assert_eq!(host.hit_probe(&[undo]), [None], "the press reaches the canvas beneath");
    host.pointer_event(ContactPhase::Down, PointerButton::Primary, undo, viewport, 20 * ms + fast / 2 + 1);
    let released = host.pointer_event(ContactPhase::Up, PointerButton::Primary, undo, viewport, 20 * ms + fast / 2 + 2);
    assert!(!released.ui_actions().any(|a| matches!(a, UiAction::Notice { .. })), "the dismissed notice never takes input");
    assert!(!fading_over(&host.build_scene(viewport, 1.0, Some(true), 20 * ms + fast), area));
}

#[test]
fn t1_custom_accent_swatch_takes_a_typed_hex_like_the_gtk_entry() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{PreferenceAction, PreferenceId, PreferenceValue, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::OpenSettings { page: SettingsPage::Appearance }).unwrap();
    let edit = |text: &str| UiAction::Preferences { action: PreferenceAction::Edit { id: PreferenceId::Accent, value: PreferenceValue::Text(text.into()) } };
    session.dispatch(edit("#12ab56")).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(snap_from(&mut session, None, 1), 0);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    let field = dialog_node(D::Preference(PreferenceId::Accent), T::Field);
    let tree = host.build_accessibility_tree();
    let node = &tree.nodes.iter().find(|(id, _)| *id == field).expect("custom accent entry").1;
    assert_eq!((node.role(), node.value()), (accesskit::Role::TextInput, Some("#12ab56")));
    let _ = a11y_action(&mut host, accesskit::Action::Focus, field, None, 1_000_000);
    let key = |keysym: u32, utf8: &str, ctrl| KeyPress { keysym, utf8: utf8.into(), modifiers: KeyModifiers { ctrl, ..Default::default() } };
    let _ = host.key_event(&key(u32::from('a'), "", true), 2_000_000);
    for c in "#3366cc".chars() { let _ = host.key_event(&key(u32::from(c), &c.to_string(), false), 3_000_000); }
    let submitted = host.key_event(&key(ctk::text_edit::KEYSYM_RETURN, "\r", false), 4_000_000);
    assert!(submitted.ui_actions().any(|action| *action == edit("#3366cc")), "{:?}", submitted.ops);
}

#[test]
fn panel_transparency_choices_are_inline_glass_circles_that_pick_a_level() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{PreferenceId, PreferenceKind, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::OpenSettings { page: SettingsPage::Appearance }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    let tree = host.build_accessibility_tree();
    let circle = |index| tree.nodes.iter().find(|(node, _)| *node == dialog_node(D::Preference(PreferenceId::Transparency), T::Option(index))).and_then(|(_, node)| node.bounds()).expect("transparency circle");
    let [first, second] = [circle(0), circle(1)];
    assert_eq!((first.width(), first.height()), (28.0, 28.0), "each level is a 28 px circle like GTK's transparency choice");
    assert_eq!(first.y0, second.y0, "the circles sit in one row");
    click_dialog(&mut host, &mut session, dialog_node(D::Preference(PreferenceId::Transparency), T::Option(2)), &mut snap, 1_000_000);
    let selected = session.preferences().unwrap().pages.iter().flat_map(|page| &page.groups).flat_map(|group| &group.rows)
        .find(|row| row.id == PreferenceId::Transparency).and_then(|row| match row.kind { PreferenceKind::Choice { selected, .. } => Some(selected), _ => None });
    assert_eq!(selected, Some(2));
}

fn click_dialog(host: &mut WorkspaceHost, session: &mut UiSession<DummyRenderer>, node: accesskit::NodeId, snap: &mut Arc<UiSnapshot>, t: u64) {
    let at = node_center(host, node);
    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, [1200.0, 900.0], t);
    let mut actions: Vec<_> = down.into_ui_actions().collect();
    actions.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, at, [1200.0, 900.0], t + 1).into_ui_actions());
    for action in actions { session.dispatch(action).unwrap(); }
    *snap = snap_from(session, Some(snap), t);
    host.update_snapshot(snap.clone(), t);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), t);
}

#[test]
fn canvas_size_alert_anchors_and_applies_the_pending_width_and_image_size_cancels_on_escape() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{CanvasAnchor, DialogHeaderAction};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    let [width, height] = session.engine().document().composition().size;
    session.dispatch(UiAction::Invoke { command: CommandId::CanvasSize }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    let tree = host.build_accessibility_tree();
    let dialog = tree.nodes.iter().find(|(id, _)| *id == layer_ui_kit::components::header::ids::PAGE_DIALOG_NODE_ID).unwrap();
    assert_eq!(dialog.1.role(), accesskit::Role::AlertDialog, "a floating alert editor keeps its responses in the footer");
    let bounds = |id| tree.nodes.iter().find(|(node, _)| *node == id).and_then(|(_, node)| node.bounds()).unwrap();
    assert_eq!(dialog.1.bounds().unwrap().width(), 300.0, "stepped fields are spin pills, so the alert keeps Adwaita's narrow width");
    assert_eq!(bounds(dialog_node(D::Width, T::Field)).x1, bounds(dialog_node(D::Width, T::Step(-1))).x0, "the step buttons sit inside the field's pill");

    click_dialog(&mut host, &mut session, dialog_node(D::Anchor, T::Option(8)), &mut snap, 1_000_000);
    assert_eq!(session.canvas_size_view().unwrap().anchor, CanvasAnchor::BottomRight);

    let field = dialog_node(D::Width, T::Field);
    let _ = a11y_action(&mut host, accesskit::Action::SetValue, field, Some(accesskit::ActionData::Value((width + 20).to_string().into())), 2_000_000);
    let entered = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 3_000_000);
    publish_dialog(&mut host, &mut session, entered, &mut snap, 4_000_000);
    assert!(session.canvas_size_view().unwrap().can_apply);
    let _ = a11y_action(&mut host, accesskit::Action::SetValue, field, Some(accesskit::ActionData::Value((width + 40).to_string().into())), 4_500_000);

    click_dialog(&mut host, &mut session, dialog_node(D::Header(DialogHeaderAction::Primary), T::Activate), &mut snap, 5_000_000);
    assert!(session.canvas_size_view().is_none());
    assert_eq!(session.engine().document().composition().size, [width + 40, height]);

    session.dispatch(UiAction::Invoke { command: CommandId::ImageSize }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 6_000_000);
    let unit = host.build_accessibility_tree().nodes.iter().find(|(node, _)| *node == dialog_node(D::Unit, T::Activate)).and_then(|(_, node)| node.bounds()).expect("unit chooser");
    assert!(unit.width() >= 120.0, "Constrain proportions wraps under its check so the unit chooser keeps GTK's width, got {}", unit.width());
    click_dialog(&mut host, &mut session, dialog_node(D::Constrain, T::Activate), &mut snap, 7_000_000);
    assert!(!session.image_size_view().unwrap().constrain);
    let escaped = key(&mut host, ctk::text_edit::KEYSYM_ESCAPE, "", 8_000_000);
    publish_dialog(&mut host, &mut session, escaped, &mut snap, 9_000_000);
    assert!(session.image_size_view().is_none());
    assert_eq!(session.engine().document().composition().size, [width + 40, height]);
}

#[test]
fn ex_8_export_save_preset_is_an_alert_over_the_presets_page_and_enter_saves() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{DialogHeaderAction, ExportDialogAction, ExportDialogCapabilities, ExportDialogContext, ExportDialogPage, ExportDialogPresetOperation, ExportFormat, ExportPresets};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
    let id = session.state().requests.last().unwrap().id;
    let source = session.capture_project_export(id).unwrap();
    let capabilities = ExportDialogCapabilities { formats: vec![ExportFormat::Png, ExportFormat::Jpeg], profile_import: false };
    session.begin_export_dialog(id, ExportDialogContext::new(source, capabilities, Vec::new()), ExportPresets::default()).unwrap();
    for action in [ExportDialogAction::Navigate { page: ExportDialogPage::Presets }, ExportDialogAction::BeginPreset { operation: ExportDialogPresetOperation::Save }] {
        session.dispatch(UiAction::ExportDialog { id, action }).unwrap();
    }
    assert_eq!(session.export_dialog().unwrap().view.page, ExportDialogPage::SavePreset);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    for t in 0..30 { host.build_scene([1200.0, 900.0], 1.0, Some(true), t * 20_000_000); }
    let tree = host.build_accessibility_tree();
    let shown = |node| tree.nodes.iter().any(|(id, n)| *id == node && n.bounds().is_some());
    assert!(shown(dialog_node(D::ExportPreset, T::Activate)), "the presets page stays under the alert");
    assert!(tree.nodes.iter().any(|(_, n)| n.role() == accesskit::Role::AlertDialog), "the name is asked in an alert");
    let name = dialog_node(D::ExportPresetName, T::Field);
    let typed = a11y_action(&mut host, accesskit::Action::SetValue, name, Some(accesskit::ActionData::Value("Web".into())), 1_000_000);
    publish_dialog(&mut host, &mut session, typed, &mut snap, 2_000_000);
    let entered = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 3_000_000);
    assert!(entered.ui_actions().any(|a| *a == UiAction::ExportDialog { id, action: ExportDialogAction::SavePreset }), "Enter saves the named preset");
    let cancel = node_center(&mut host, dialog_node(D::PromptHeader(DialogHeaderAction::Cancel), T::Activate));
    let cancelled = host.pointer_click(cancel, [1200.0, 900.0], 4_000_000);
    assert!(cancelled.ui_actions().any(|a| *a == UiAction::ExportDialog { id, action: ExportDialogAction::PresetCancel }));
}

#[test]
fn export_dialog_pages_edit_the_shared_recipe_then_export_hands_the_owner_a_confirmed_request() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{DialogHeaderAction, ExportDialogCapabilities, ExportDialogContext, ExportDialogPage, ExportFormat, ExportPresets, ExportSize};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
    let id = session.state().requests.last().unwrap().id;
    let source = session.capture_project_export(id).unwrap();
    let capabilities = ExportDialogCapabilities { formats: vec![ExportFormat::Png, ExportFormat::Jpeg], profile_import: false };
    session.begin_export_dialog(id, ExportDialogContext::new(source, capabilities, Vec::new()), ExportPresets::default()).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);

    let at = node_center(&mut host, dialog_node(D::ExportPage(0), T::Activate));
    let opened = host.pointer_click(at, [1200.0, 900.0], 1_000_000);
    publish_dialog(&mut host, &mut session, opened, &mut snap, 2_000_000);
    assert_eq!(session.export_dialog().unwrap().view.page, ExportDialogPage::Size);
    let tree = host.build_accessibility_tree();
    let named = tree.nodes.iter().find(|(_, node)| node.author_id() == Some("page-dialog")).and_then(|(_, node)| node.label());
    assert_eq!(named, Some(&*session.export_dialog().unwrap().view.copy.title), "a subpage keeps the dialog's name");
    let close = dialog_node(D::Header(DialogHeaderAction::Close), T::Activate);
    assert!(tree.nodes.iter().any(|(node, n)| *node == close && n.bounds().is_some()), "a subpage keeps GTK's close button");

    let at = node_center(&mut host, dialog_node(D::ExportFit, T::Activate));
    let opened = host.pointer_click(at, [1200.0, 900.0], 3_000_000);
    assert!(opened.popup_changed && host.active_menu_popup().is_some(), "Size is a combo row like GTK's");
    let fit_label = session.export_dialog().unwrap().view.copy.fit_bounds.to_string();
    let item = host.build_accessibility_tree().nodes.iter().find_map(|(id, node)|
        (node.role() == accesskit::Role::MenuItemRadio && node.label() == Some(fit_label.as_str())).then_some(*id)).expect("fit menu item");
    let fit = host.apply_accessibility_action(accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: item, data: None }, 3_500_000);
    publish_dialog(&mut host, &mut session, fit, &mut snap, 4_000_000);
    let width = dialog_node(D::ExportWidth, T::Field);
    let _ = a11y_action(&mut host, accesskit::Action::SetValue, width, Some(accesskit::ActionData::Value("300".into())), 5_000_000);
    let entered = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 6_000_000);
    publish_dialog(&mut host, &mut session, entered, &mut snap, 7_000_000);
    assert!(matches!(session.export_dialog_recipe(id).unwrap().size, ExportSize::Fit { bounds: [300, _], .. }));

    let back = key(&mut host, ctk::text_edit::KEYSYM_ESCAPE, "", 8_000_000);
    publish_dialog(&mut host, &mut session, back, &mut snap, 9_000_000);
    assert_eq!(session.export_dialog().unwrap().view.page, ExportDialogPage::Root);
    let cancel = key(&mut host, ctk::text_edit::KEYSYM_ESCAPE, "", 10_000_000);
    assert!(cancel.ui_actions().any(|a| *a == UiAction::RespondExportDialog { id, export: false }));

    let export = dialog_node(D::Header(DialogHeaderAction::Primary), T::Activate);
    let at = node_center(&mut host, export);
    let confirmed = host.pointer_click(at, [1200.0, 900.0], 11_000_000);
    assert!(confirmed.ui_actions().any(|a| *a == UiAction::RespondExportDialog { id, export: true }));
    publish_dialog(&mut host, &mut session, confirmed, &mut snap, 12_000_000);
    assert!(session.export_dialog_confirmed(id), "the owner picks up the confirmed recipe for its chooser");
    assert!(snap.export_dialog.is_none());
    assert!(host.build_accessibility_tree().nodes.iter().all(|(node, _)| *node != export));
}

#[test]
fn document_properties_dialog_lists_the_inspected_rows_and_done_completes_the_request() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{DialogHeaderAction, DocumentRequest, HostRequestKind};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::DocumentProperties }).unwrap();
    let id = session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Properties })).unwrap().id;
    let info = layer_ui::DocumentInfo::capture(&session.document_snapshot().unwrap()).inspect().unwrap();
    session.show_document_properties(id, info).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    let tree = host.build_accessibility_tree();
    let view = &snap.document_properties.as_ref().unwrap().view;
    assert!(tree.nodes.iter().any(|(_, node)| node.label().is_some_and(|label| label == view.title.as_ref())));
    assert!(tree.nodes.iter().any(|(node, _)| *node == dialog_node(D::PropertiesAppearance, T::Activate)));

    let done = dialog_node(D::Header(DialogHeaderAction::Close), T::Activate);
    let at = node_center(&mut host, done);
    let closed = host.pointer_click(at, [1200.0, 900.0], 1_000_000);
    assert!(closed.ui_actions().any(|a| *a == UiAction::RespondDocumentProperties { id, appearance: false }));
    publish_dialog(&mut host, &mut session, closed, &mut snap, 2_000_000);
    assert!(snap.document_properties.is_none());
    assert!(!session.state().requests.iter().any(|r| r.id == id));
}

#[test]
fn ce4_the_current_and_new_pair_shares_a_line_with_the_hex_field_and_reverts() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{ColorEditorAction, ColorEditorDialogAction, ColorSlot, HostRequestKind};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
    let request = session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. })).unwrap().id;
    session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(snap_from(&mut session, None, 1), 0);
    for t in 0..30 { host.build_scene([1200.0, 900.0], 1.0, Some(true), t * 20_000_000); }
    let at = |item, target| node_bounds(&host, dialog_node(item, target));
    let (current, new, hex) = (at(D::ColorPair, T::Option(0)), at(D::ColorPair, T::Option(1)), at(D::ColorHex, T::Field));
    assert!((current.max_x() - new.x).abs() < 0.5 && current.y == new.y, "the patches are joined: {current:?} {new:?}");
    assert!(new.max_x() < hex.x && current.y < hex.max_y() && hex.y < current.max_y(), "the pair sits on the hex line: {current:?} {hex:?}");
    assert_eq!(click_actions(&mut host, dialog_node(D::ColorPair, T::Option(0)), 1_000_000_000),
        [UiAction::ColorEditor { action: ColorEditorDialogAction::Edit { action: ColorEditorAction::Revert } }]);
}

#[test]
fn st_color_editor_values_are_flat_readouts_with_units_under_flat_format_menus() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{ColorEditorDialogAction, ColorSlot, HostRequestKind};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
    let request = session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. })).unwrap().id;
    session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let mut built = host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    for t in 1..30 { built = host.build_scene([1200.0, 900.0], 1.0, Some(true), t * 20_000_000); }
    let view = snap.color_editor.clone().expect("the colour editor view");
    let shown: Vec<String> = built.scene.text_runs_in_view().map(|(run, _)| run.text.to_string()).collect();
    for value in view.form.editor.rows.iter().flat_map(|row| row.values.iter()) {
        assert!(shown.contains(&value.text), "GTK shows the formatted readout {:?} (with its unit) until the value is edited; painted {shown:?}", value.text);
    }
    let form = layer_ui_kit::CapyTheme::light_default().metrics.form;
    let at = |item, target| node_bounds(&host, dialog_node(item, target));
    assert_eq!(at(D::ColorForm(0), T::Activate).height, form.flat_menu_height, "the format menu is GTK's flat 28 px menu button");
    let rows = [at(D::ColorValue(0, 0), T::Field), at(D::ColorValue(1, 0), T::Field)];
    assert_eq!(rows[1].y - rows[0].y, form.readout_height[0] + form.readout_row_gap, "value rows are 28 px readouts 2 px apart, as GTK's grid");
    let space = view.form.editor.rows.iter().find_map(|row| row.space).expect("a row names its colour space");
    let (_, label) = built.scene.text_runs_in_view().find(|(run, _)| &*run.text == space).expect("the colour space label");
    assert!(built.scene.display_list.commands.iter().any(|cmd| matches!(cmd, ctk_scene::DrawCmd::QuadSdf { rect, fill, .. }
        if rect.x < label.x && rect.max_x() > label.max_x() && rect.y <= label.y + 1.0 && fill[3] > 0.0 && fill[3] < 0.2)),
        "the colour space is GTK's edit-color-badge: a faint pill behind the label");
}

#[test]
fn ce_1_color_editor_puts_its_wheel_pane_beside_one_line_value_rows_and_its_responses_in_the_footer() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{ColorEditorDialogAction, ColorSlot, DialogHeaderAction, HostRequestKind};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
    let request = session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. })).unwrap().id;
    session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(snap_from(&mut session, None, 1), 0);
    for t in 0..30 { host.build_scene([1200.0, 900.0], 1.0, Some(true), t * 20_000_000); }
    let at = |item, target| node_bounds(&host, dialog_node(item, target));
    let (wheel, hex) = (at(D::ColorWheel, T::Surface), at(D::ColorHex, T::Field));
    assert!(wheel.max_x() < hex.x, "the wheel pane {wheel:?} sits left of the values {hex:?}");
    let middle = |r: ctk_scene::Rect| r.y + r.height * 0.5;
    assert!((middle(at(D::ColorForm(0), T::Activate)) - middle(at(D::ColorValue(0, 0), T::Field))).abs() < 1.0, "format menu and values share a line");
    let (swatches, cancel, apply) = (at(D::ColorSwatches, T::Option(0)), at(D::Header(DialogHeaderAction::Cancel), T::Activate), at(D::Header(DialogHeaderAction::Primary), T::Activate));
    assert!((middle(swatches) - middle(cancel)).abs() < 1.0 && (middle(cancel) - middle(apply)).abs() < 1.0 && swatches.max_x() < cancel.x && cancel.max_x() < apply.x,
        "the footer holds the swatches button, then Cancel and Use color");
    assert!(cancel.y > wheel.max_y(), "responses sit in the footer, not a header bar");
}

#[test]
fn ce_5_eyedropper_hides_the_color_editor_behind_a_pick_strip_that_ends_the_pick() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{ColorEditorDialogAction, ColorPickerAction, ColorSlot, HostRequestKind};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
    let request = session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. })).unwrap().id;
    session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    for t in 0..30 { host.build_scene([1200.0, 900.0], 1.0, Some(true), t * 20_000_000); }
    let pick = dialog_node(D::ColorPick, T::Activate);
    let bounds = node_bounds(&host, pick);
    assert_eq!([bounds.width, bounds.height], [48.0, 48.0], "the eyedropper is a 48 px button");
    click_dialog(&mut host, &mut session, pick, &mut snap, 1_000_000_000);
    let editor = snap.color_editor.as_ref().expect("picking keeps the editor session");
    let strip = editor.strip.as_ref().expect("picking shows the strip");
    assert_eq!(strip.colors, [editor.form.editor.value; 2], "the strip starts from the draft");
    let tree = host.build_accessibility_tree();
    assert!(tree.nodes.iter().all(|(id, _)| *id != pick), "the editor hides while picking");
    let (strip_node, node) = tree.nodes.iter().find(|(_, node)| node.author_id() == Some("edit-color-strip")).expect("the pick strip is mounted");
    assert_eq!(node.label(), Some(&*editor.form.copy.picking_strip));
    let area = snap.layout_input.resolve([1200.0, 900.0]).work_area;
    let placed = node_bounds(&host, *strip_node);
    assert!((placed.max_x() - (area.x + area.width - 12.0)).abs() < 1.0 && (placed.y - (area.y + 12.0)).abs() < 1.0, "the strip opens in the top right corner of {area:?}: {placed:?}");
    let strip_node = *strip_node;
    let hovered = [placed.x + placed.width * 0.5, placed.y + placed.height * 0.5];
    let _ = host.pointer_hover_with(Some(hovered), Some(ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }), KeyModifiers::default(), 1_500_000_000);
    for t in 0..4 { host.build_scene([1200.0, 900.0], 1.0, Some(true), 1_500_000_000 + t * 20_000_000); }
    let fled = node_bounds(&host, strip_node);
    assert!(!fled.contains(hovered) && (fled.y - placed.y).abs() < 1.0, "the strip leaves a hovering pointer for the next free corner: {placed:?} -> {fled:?}");
    let _ = host.pointer_hover_with(Some([area.x + area.width * 0.5, area.y + area.height * 0.5]), Some(ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }), KeyModifiers::default(), 1_600_000_000);
    for t in 0..4 { host.build_scene([1200.0, 900.0], 1.0, Some(true), 1_600_000_000 + t * 20_000_000); }
    assert_eq!(node_bounds(&host, strip_node), fled, "the strip keeps its new corner after the pointer leaves");
    let actions = click_actions(&mut host, strip_node, 2_000_000_000);
    assert!(actions.contains(&UiAction::ColorPicker { action: ColorPickerAction::Toggle }), "{actions:?}");
    for action in actions { session.dispatch(action).unwrap(); }
    snap = snap_from(&mut session, Some(&snap), 3);
    host.update_snapshot(snap.clone(), 3_000_000_000);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 3_000_000_000);
    assert!(snap.color_editor.as_ref().is_some_and(|editor| !editor.picking && editor.strip.is_none()));
    assert!(host.build_accessibility_tree().nodes.iter().all(|(_, node)| node.author_id() != Some("edit-color-strip")));
}

#[test]
fn act18_color_editor_copies_and_pastes_its_hex_outside_its_fields() {
    use layer_ui::{ColorEditorAction, ColorEditorDialogAction, ColorSlot, HostRequestKind};
    use layer_ui_kit::components::header::ids::PAGE_DIALOG_NODE_ID;
    let mut session = test_session();
    session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
    let request = session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. })).unwrap().id;
    session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
    let mut host = WorkspaceHost::new();
    let snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    let hex = snap.color_editor.as_ref().unwrap().form.editor.hex.clone();
    let press = |host: &mut WorkspaceHost, keysym: u32, now| host.key_event(&ctk::KeyPress { keysym, utf8: String::new(),
        modifiers: ctk::KeyModifiers { ctrl: true, ..Default::default() } }, now);
    let effects = |out: crate::UiEventOutcome| out.ops.into_iter().filter_map(|op| match op { AppOutputOp::Effect(effect) => Some(effect), _ => None }).collect::<Vec<_>>();
    assert_eq!(effects(press(&mut host, 'c' as u32, 1_000_000)), [ctk::Effect::WriteClipboardText(hex)]);
    assert_eq!(effects(press(&mut host, 'v' as u32, 2_000_000)), [ctk::Effect::ReadClipboardText(PAGE_DIALOG_NODE_ID)]);
    let pasted: Vec<_> = host.paste_text(PAGE_DIALOG_NODE_ID, "#c03080".into(), 3_000_000).into_ui_actions().collect();
    assert_eq!(pasted, [UiAction::ColorEditor { action: ColorEditorDialogAction::Edit {
        action: ColorEditorAction::Text { text: "#c03080".into(), row: None } } }]);
}
#[test]
fn ce8_escape_in_a_color_value_field_reverts_the_field_and_keeps_the_editor() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{ColorEditorDialogAction, ColorSlot, HostRequestKind};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
    let request = session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. })).unwrap().id;
    session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    let editor = &snap.color_editor.as_ref().unwrap().form.editor;
    for (item, committed) in [(D::ColorHex, editor.hex.clone()), (D::ColorValue(0, 0), editor.rows[0].values[0].edit.clone())] {
        let _ = a11y_action(&mut host, accesskit::Action::Focus, dialog_node(item, T::Field), None, 1_000_000);
        let _ = key(&mut host, '7' as u32, "7", 2_000_000);
        let value = |host: &mut WorkspaceHost| {
            host.build_scene([1200.0, 900.0], 1.0, Some(true), 4_000_000);
            host.build_accessibility_tree().nodes.iter().find(|(id, _)| *id == dialog_node(item, T::Field)).and_then(|(_, node)| node.value().map(str::to_owned))
        };
        assert_ne!(value(&mut host).as_deref(), Some(committed.as_str()));
        let escaped = key(&mut host, ctk::text_edit::KEYSYM_ESCAPE, "", 3_000_000);
        assert!(escaped.into_ui_actions().next().is_none(), "{item:?}: Escape keeps the editor open");
        assert_eq!(value(&mut host).as_deref(), Some(committed.as_str()), "{item:?}: Escape reverts the field");
    }
}
#[test]
fn ce6_color_shape_choices_show_their_icon_beside_their_label() {
    use layer_ui::{ColorEditorDialogAction, ColorSlot, HostRequestKind};
    let mut session = test_session();
    session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
    let request = session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. })).unwrap().id;
    session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
    let mut host = WorkspaceHost::new();
    let snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let _ = host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    let built = host.build_scene([1200.0, 900.0], 1.0, Some(true), 2_000_000_000);
    let icons: Vec<_> = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
        ctk_scene::DrawCmd::Icon { icon, .. } => Some((icon.as_str(), cmd.world_bounds(&built.scene.transforms))),
        _ => None,
    }).collect();
    for shape in &snap.color_editor.as_ref().unwrap().form.editor.shapes {
        let beside = |icon: ctk_scene::Rect, label: ctk_scene::Rect| icon.max_x() <= label.x && label.x - icon.max_x() < 12.0 && (icon.y + icon.height * 0.5 - label.y - label.height * 0.5).abs() < label.height;
        assert!(icons.iter().filter(|(name, _)| *name == shape.shape.icon()).any(|(_, icon)| built.scene.text_runs_in_view()
            .any(|(run, label)| *run.text == *shape.label && beside(*icon, label))), "{} shows its icon before its label", shape.label);
    }
}

#[test]
fn color_editor_picks_on_the_wheel_types_a_channel_and_applies_to_the_slot_it_opened_for() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{ColorEditorDialogAction, ColorSlot, DialogHeaderAction, HostRequestKind};
    use layer_ui_kit::components::form::FormTarget as T;
    let viewport = [1200.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
    let request = session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. })).unwrap().id;
    session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
    assert!(session.state().requests.iter().all(|r| r.id != request), "opening the editor completes the slot request");
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    let original = snap.color_editor.as_ref().unwrap().form.editor.value;

    let at = node_center(&mut host, dialog_node(D::ColorWheel, T::Surface));
    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, viewport, 1_000_000);
    let mut actions: Vec<_> = down.into_ui_actions().collect();
    actions.extend(host.pointer_event(ContactPhase::Move, PointerButton::Primary, [at[0] + 24.0, at[1] - 12.0], viewport, 1_050_000).into_ui_actions());
    actions.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, [at[0] + 24.0, at[1] - 12.0], viewport, 1_100_000).into_ui_actions());
    assert!(actions.len() >= 2 && actions.iter().all(|a| matches!(a, UiAction::ColorEditor { action: ColorEditorDialogAction::Edit { .. } })), "{actions:?}");
    for action in actions { session.dispatch(action).unwrap(); }
    snap = snap_from(&mut session, Some(&snap), 2);
    host.update_snapshot(snap.clone(), 2_000_000);
    host.build_scene(viewport, 1.0, Some(true), 2_000_000);
    assert_ne!(snap.color_editor.as_ref().unwrap().form.editor.value, original, "the wheel drag edits the draft");
    assert_eq!(session.state().display_colors().foreground, original, "the slot keeps its color until Use color");

    let red = dialog_node(D::ColorValue(0, 0), T::Field);
    let _ = a11y_action(&mut host, accesskit::Action::SetValue, red, Some(accesskit::ActionData::Value("10".into())), 3_000_000);
    let entered = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 4_000_000);
    publish_dialog(&mut host, &mut session, entered, &mut snap, 5_000_000);
    let draft = snap.color_editor.as_ref().unwrap();
    assert_eq!(draft.form.editor.rows[0].values[0].edit, "10");
    let chosen = draft.form.editor.value;

    let apply = dialog_node(D::Header(DialogHeaderAction::Primary), T::Activate);
    let _ = a11y_action(&mut host, accesskit::Action::Focus, apply, None, 6_000_000);
    let applied = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 7_000_000);
    publish_dialog(&mut host, &mut session, applied, &mut snap, 8_000_000);
    assert!(snap.color_editor.is_none());
    assert_eq!(session.state().display_colors().foreground, chosen);
}
#[test]
fn color_editor_hdr_arc_and_intensity_field_set_the_slot_intensity() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{ColorEditorDialogAction, ColorSlot, DialogHeaderAction, HdrIntensityArc, HostRequestKind};
    use layer_ui_kit::components::{form::FormTarget as T, panel_layout::ColorPanelStage};
    let viewport = [1200.0, 900.0];
    let mut document = layer_core::Document::new(layer_core::PortableId::random(), 32, 32,
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F16;
    let mut session = UiSession::new(DummyRenderer { color: document.composition().color, ..Default::default() }, document, [1200, 900], Platform::Gtk).unwrap();
    session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
    let request = session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. })).unwrap().id;
    session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    let range = snap.color_editor.as_ref().unwrap().form.hdr_range.expect("float drawings show the intensity arc");

    let tree = host.build_accessibility_tree();
    let bounds = tree.nodes.iter().find(|(id, _)| *id == dialog_node(D::ColorWheel, T::Surface)).and_then(|(_, n)| n.bounds()).unwrap();
    let surface = ctk_scene::Rect::new(bounds.x0 as f32, bounds.y0 as f32, (bounds.x1 - bounds.x0) as f32, (bounds.y1 - bounds.y0) as f32);
    let stage = ColorPanelStage::bare(surface, true).unwrap();
    let arc = HdrIntensityArc::new(stage.rect.width).unwrap();
    let at = |fraction| { let p = arc.point(fraction); [stage.rect.x + p[0], stage.rect.y + p[1]] };
    let mut actions: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, at(0.7), viewport, 1_000_000).into_ui_actions().collect();
    actions.extend(host.pointer_event(ContactPhase::Move, PointerButton::Primary, at(0.75), viewport, 1_050_000).into_ui_actions());
    actions.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, at(0.75), viewport, 1_100_000).into_ui_actions());
    for action in actions { session.dispatch(action).unwrap(); }
    snap = snap_from(&mut session, Some(&snap), 2);
    host.update_snapshot(snap.clone(), 2_000_000);
    host.build_scene(viewport, 1.0, Some(true), 2_000_000);
    let dragged = snap.color_editor.as_ref().unwrap().form.editor.stops.unwrap();
    assert!((dragged - (range[0] + 0.75 * (range[1] - range[0]))).abs() < 0.1, "{dragged} {range:?}");

    let intensity = dialog_node(D::ColorIntensity, T::Field);
    let _ = a11y_action(&mut host, accesskit::Action::SetValue, intensity, Some(accesskit::ActionData::Value("1.5".into())), 3_000_000);
    let entered = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 4_000_000);
    publish_dialog(&mut host, &mut session, entered, &mut snap, 5_000_000);
    assert_eq!(snap.color_editor.as_ref().unwrap().form.editor.stops, Some(1.5));
    let apply = dialog_node(D::Header(DialogHeaderAction::Primary), T::Activate);
    let _ = a11y_action(&mut host, accesskit::Action::Focus, apply, None, 6_000_000);
    let applied = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 7_000_000);
    publish_dialog(&mut host, &mut session, applied, &mut snap, 8_000_000);
    assert!(snap.color_editor.is_none());
    assert_eq!(session.state().display_colors().hdr_intensity(), 1.5);
}

#[test]
fn brush_settings_panel_drags_a_slider_resets_it_switches_sections_and_moves_without_blocking_the_canvas() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::BrushSettingsAction;
    use layer_ui_kit::components::form::FormTarget as T;
    let node = |item, target| dialog_node(DialogItem::Brush(item), target);
    let viewport = [1200.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    let measure = built.actions.iter().find(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Measure { .. } }))
        .expect("the mounted panel reports its extent").clone();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);
    let pad = built.actions.iter().find_map(|a| match a { UiAction::BrushSettings { action: BrushSettingsAction::PadSize { size, .. } } => Some(*size), _ => None });
    assert!(pad.is_some_and(|[w, h]| w > 200.0 && h == layer_ui::BRUSH_SETTINGS_STRIP_HEIGHT), "the panel sizes its stroke pad: {pad:?}");
    session.dispatch(measure).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 2_000_000);
    let view = session.state().brush_settings.clone().unwrap();
    let working = ["size", "flow", "strength", "watercolor_strength"];
    let row = view.shown.iter().flat_map(|group| &group.rows)
        .find(|row| !row.changed && row.setting.numeric.kind == layer_ui::NumericKind::Slider && !working.contains(&row.setting.id))
        .expect("an unchanged slider row that counts as a change").clone();
    let id = row.setting.id;

    let slider = node(B::Setting(id), T::Slider);
    let tree = host.build_accessibility_tree();
    let bounds = tree.nodes.iter().find(|(n, _)| *n == slider).and_then(|(_, n)| n.bounds()).expect("slider row is mounted");
    let hover = node_center(&mut host, slider);
    let _ = host.pointer_hover(Some(hover), 2_500_000);
    let due = host.next_timer_ns().expect("tooltip timer armed");
    let _ = host.tick_timers(due);
    let tip = host.active_tooltip_popup().map(|popup| popup.kind.clone());
    assert!(matches!(&tip, Some(ctk::PopupKind::Tooltip(tip)) if *tip.text == *row.setting.details.description), "{tip:?}");
    let _ = host.pointer_hover(None, due + 1_000_000);
    let y = ((bounds.y0 + bounds.y1) * 0.5) as f32;
    let (left, right) = (bounds.x0 as f32 + 2.0, bounds.x1 as f32 - 2.0);
    let start = if row.setting.value > row.setting.numeric.soft_min as f32 { left } else { right };
    let end = (left + right) * 0.5;
    let mut actions: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, [start, y], viewport, 3_000_000).into_ui_actions().collect();
    actions.extend(host.pointer_event(ContactPhase::Move, PointerButton::Primary, [end, y], viewport, 3_100_000).into_ui_actions());
    actions.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, [end, y], viewport, 3_200_000).into_ui_actions());
    let edits = actions.iter().filter(|a| !matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Focus { focused: true } }));
    assert!(edits.clone().count() > 1 && edits.into_iter().all(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::SetToolSetting { id: moved, .. } if moved == id))), "{actions:?}");
    for action in actions { session.dispatch(action).unwrap(); }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 4_000_000);
    let changed = session.state().brush_settings.as_ref().unwrap().row(id).unwrap().clone();
    assert!(changed.changed && changed.setting.value != row.setting.value, "the drag edits the brush");

    click_dialog(&mut host, &mut session, node(B::Setting(id), T::Reset), &mut snap, 5_000_000);
    assert_eq!(session.state().brush_settings.as_ref().unwrap().row(id).unwrap().setting.value, row.setting.value, "the changed dot resets");

    let dynamic_row = view.shown.iter().flat_map(|group| &group.rows).find(|row| !row.setting.details.dynamics.is_empty())
        .expect("a row with pen dynamics").clone();
    let dynamic = dynamic_row.setting.details.dynamics[0].setting.id;
    click_dialog(&mut host, &mut session, node(B::Setting(dynamic_row.setting.id), T::Pen), &mut snap, 5_500_000);
    let amount = node(B::Dynamic(dynamic), T::Slider);
    let tree = host.build_accessibility_tree();
    let bounds = tree.nodes.iter().find(|(n, _)| *n == amount).and_then(|(_, n)| n.bounds()).expect("the pen button opens the row's dynamics");
    let at = [bounds.x0 as f32 + 2.0, ((bounds.y0 + bounds.y1) * 0.5) as f32];
    let pressed: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, viewport, 5_600_000).into_ui_actions().collect();
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, at, viewport, 5_700_000);
    assert!(pressed.iter().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::SetToolSetting { id, .. } if id == dynamic))), "{pressed:?}");
    let escaped = key(&mut host, ctk::text_edit::KEYSYM_ESCAPE, "", 5_800_000);
    assert!(!escaped.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Close })), "Escape closes the pop-up first");
    let _ = host.build_scene(viewport, 1.0, Some(true), 5_900_000);
    assert!(!host.build_accessibility_tree().nodes.iter().any(|(n, _)| *n == amount), "the pen pop-up closes on Escape");

    let section = view.sections.iter().position(|group| group.section != view.section).expect("another section");
    click_dialog(&mut host, &mut session, node(B::Sections, T::Option(section)), &mut snap, 6_000_000);
    assert_eq!(session.state().brush_settings.as_ref().unwrap().section, view.sections[section].section);

    let before = session.state().brush_settings.as_ref().unwrap().bounds;
    let grip = node_center(&mut host, layer_ui_kit::components::header::ids::FloatingPanelId::BrushSettings.node());
    let grip = [grip[0], before.y + 12.0];
    let mut drag: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, grip, viewport, 7_000_000).into_ui_actions().collect();
    drag.extend(host.pointer_event(ContactPhase::Move, PointerButton::Primary, [grip[0] - 40.0, grip[1] + 30.0], viewport, 7_100_000).into_ui_actions());
    drag.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, [grip[0] - 40.0, grip[1] + 30.0], viewport, 7_200_000).into_ui_actions());
    for action in drag { session.dispatch(action).unwrap(); }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 8_000_000);
    let after = session.state().brush_settings.as_ref().unwrap().bounds;
    assert_ne!([after.x, after.y], [before.x, before.y], "the header moves the panel");
    let outside = if after.x > 200.0 { [after.x - 100.0, 450.0] } else { [after.x + after.width + 100.0, 450.0] };
    let canvas = host.pointer_event(ContactPhase::Down, PointerButton::Primary, outside, viewport, 9_000_000);
    assert!(!canvas.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { .. })), "outside the panel input is not taken by it");
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, outside, viewport, 9_100_000);

    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 10_000_000);
    assert!(session.state().brush_settings.as_ref().unwrap().naming);
    let name = node(B::Name, T::Field);
    assert_eq!(host.focused_a11y_node(), Some(name), "the copy's name opens for typing in place");
    let _ = a11y_action(&mut host, accesskit::Action::SetValue, name, Some(accesskit::ActionData::Value("Soft copy".into())), 10_100_000);
    let renamed = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 10_200_000);
    publish_dialog(&mut host, &mut session, renamed, &mut snap, 10_300_000);
    let view = session.state().brush_settings.clone().unwrap();
    assert!(!view.naming && &*view.title == "Soft copy");

    click_dialog(&mut host, &mut session, node(B::Close, T::Activate), &mut snap, 11_000_000);
    assert!(session.state().brush_settings.is_none());
}

#[test]
fn dlg_sheet_a_finger_drag_down_dismisses_the_frequency_separation_sheet_and_a_short_one_springs_back() {
    use layer_ui::FrequencySeparationAction;
    let viewport = [1200.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::FrequencySeparation }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap, 0);
    host.build_scene(viewport, 1.0, Some(true), 1);
    assert!(host.has_active_transitions(), "the sheet springs in from the bottom edge");
    let mut t = 1_000_000_000u64;
    host.build_scene(viewport, 1.0, Some(true), t);
    assert!(!host.has_active_transitions(), "and settles");
    let tree = host.build_accessibility_tree();
    let card = tree.nodes.iter().find(|(id, _)| *id == layer_ui_kit::components::header::ids::PAGE_DIALOG_NODE_ID).and_then(|(_, n)| n.bounds()).unwrap();
    let start = [(card.x0 + 24.0) as f32, (card.y0 + 12.0) as f32];
    let height = card.height() as f32;
    let drag = |host: &mut WorkspaceHost, to: f32, step_ns: u64, t: &mut u64| {
        let mut actions: Vec<UiAction> = host.touch_event(5, ContactPhase::Down, start, viewport, *t).into_ui_actions().collect();
        for step in 1..=6 {
            *t += step_ns;
            actions.extend(host.touch_event(5, ContactPhase::Move, [start[0], start[1] + height * to * step as f32 / 6.0], viewport, *t).into_ui_actions());
            host.build_scene(viewport, 1.0, Some(true), *t);
        }
        *t += step_ns;
        actions.extend(host.touch_event(5, ContactPhase::Up, [start[0], start[1] + height * to], viewport, *t).into_ui_actions());
        actions
    };
    let mouse: Vec<UiAction> = [(ContactPhase::Down, 0.0), (ContactPhase::Move, 0.4), (ContactPhase::Move, 0.8), (ContactPhase::Up, 0.8)].into_iter().enumerate()
        .flat_map(|(i, (phase, to))| host.pointer_event(phase, PointerButton::Primary, [start[0], start[1] + height * to], viewport, t + i as u64 * 16_000_000).into_ui_actions().collect::<Vec<_>>()).collect();
    assert!(mouse.is_empty(), "a mouse drag does not dismiss the sheet: {mouse:?}");
    t += 1_000_000_000;
    let short = drag(&mut host, 0.2, 120_000_000, &mut t);
    assert!(short.is_empty(), "a short slow drag keeps the sheet: {short:?}");
    host.build_scene(viewport, 1.0, Some(true), t + 8_000_000);
    assert!(host.has_active_transitions(), "the sheet springs back from the finger");
    t += 1_000_000_000;
    host.build_scene(viewport, 1.0, Some(true), t);
    assert!(!host.has_active_transitions(), "and settles open");
    let long = drag(&mut host, 0.7, 16_000_000, &mut t);
    assert_eq!(long, vec![UiAction::FrequencySeparation { action: FrequencySeparationAction::Cancel }], "a long drag dismisses the sheet");
}

#[test]
fn frequency_separation_sheet_slides_its_radius_cancels_on_escape_and_applies() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{DialogHeaderAction, FrequencySeparationAction};
    use layer_ui_kit::components::form::FormTarget as T;
    let viewport = [1200.0, 900.0];
    let mut session = test_session();
    let layers = session.state().layers.len();
    session.dispatch(UiAction::Invoke { command: CommandId::FrequencySeparation }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    let radius = |session: &UiSession<DummyRenderer>| session.state().layer_tools.frequency_separation.as_ref().map(|view| view.radius);
    let before = radius(&session).expect("the sheet opens");

    let tree = host.build_accessibility_tree();
    let slider = dialog_node(D::Radius, T::Slider);
    let bounds = tree.nodes.iter().find(|(n, _)| *n == slider).and_then(|(_, n)| n.bounds()).expect("radius slider");
    let card = tree.nodes.iter().find(|(id, _)| *id == layer_ui_kit::components::header::ids::PAGE_DIALOG_NODE_ID).and_then(|(_, n)| n.bounds()).unwrap();
    assert!(card.y1 > f64::from(viewport[1]) * 0.75, "the sheet sits at the bottom so the canvas preview stays visible");
    assert_eq!(card.width(), 360.0, "GTK's preview sheet is 360 px wide");
    assert!(bounds.width() > card.width() * 0.6, "the radius slider spans the sheet under its label, like GTK's number control");
    let accent = layer_ui_kit::CapyTheme::light_default().palette.accent.0;
    let built = host.build_scene(viewport, 1.0, Some(true), 1);
    assert!(!built.scene.display_list.commands.iter().any(|cmd| {
        let DrawCmd::QuadSdf { rect, transform, fill, .. } = cmd else { return false };
        let r = world_rect_of_cmd(&built.scene, *rect, *transform);
        *fill == accent && f64::from(r.y) >= card.y0 && f64::from(r.max_y()) <= card.y1 + 1.0
    }), "like GTK's preview sheet, Apply is a plain response");
    let y = ((bounds.y0 + bounds.y1) * 0.5) as f32;
    let mut actions: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, [bounds.x1 as f32 - 2.0, y], viewport, 1_000_000).into_ui_actions().collect();
    actions.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, [bounds.x1 as f32 - 2.0, y], viewport, 1_100_000).into_ui_actions());
    assert!(!actions.is_empty() && actions.iter().all(|a| matches!(a, UiAction::FrequencySeparation { action: FrequencySeparationAction::Radius { .. } })), "{actions:?}");
    for action in actions { session.dispatch(action).unwrap(); }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 2_000_000);
    assert!(radius(&session).unwrap() > before, "dragging previews a larger radius");

    let escaped = key(&mut host, ctk::text_edit::KEYSYM_ESCAPE, "", 3_000_000);
    publish_dialog(&mut host, &mut session, escaped, &mut snap, 4_000_000);
    assert!(radius(&session).is_none());
    assert_eq!(session.state().layers.len(), layers, "Cancel leaves the drawing as it was");

    session.dispatch(UiAction::Invoke { command: CommandId::FrequencySeparation }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 5_000_000);
    click_dialog(&mut host, &mut session, dialog_node(D::Header(DialogHeaderAction::Primary), T::Activate), &mut snap, 6_000_000);
    assert!(radius(&session).is_none());
    assert!(session.state().layers.len() > layers, "Apply inserts the separated layers");
}

#[test]
fn sketch_drawer_category_taps_replace_the_mounted_brushes_without_reopening() {
    use layer_ui::ToolGroup;
    let viewport = [1180., 820.];
    for platform in [Platform::Ios, Platform::Gtk, Platform::Web, Platform::WebApple] {
        for (pen, dark) in [(true, false), (false, false), (true, true), (false, true)] {
            let mut session = test_session_with_preset(platform, [2360, 1640], WorkspacePreset::Painter);
            let mut snap = apply_host_measurements(&mut session, viewport, 2., 1);
            let mut host = WorkspaceHost::with_platform(platform);
            host.set_accessibility_active(true);
            host.update_snapshot(snap.clone(), 0);
            let mut now = 0;
            let mut scene_seq = 0;
            let present = |host: &mut WorkspaceHost, now, seq: &mut u64| {
                let built = host.build_scene(viewport, 2., Some(dark), now);
                *seq += 1;
                host.record_submitted_scene(*seq);
                host.ack_scene_presented(*seq);
                built
            };
            let tap = |host: &mut WorkspaceHost, session: &mut UiSession<DummyRenderer>,
                       snap: &mut Arc<UiSnapshot>, now: &mut u64, pos| {
                let mut actions = Vec::new();
                for phase in [ContactPhase::Down, ContactPhase::Up] {
                    *now += 50_000_000;
                    let out = if pen { host.pen_event(phase, pos, viewport, *now) }
                        else { host.touch_event(1, phase, pos, viewport, *now) };
                    let mut change = UiChange::default();
                    for op in out.ops {
                        match op {
                            AppOutputOp::Action(SessionCommand::Ui(action)) => {
                                change = change.merged(session.dispatch(action.clone()).unwrap());
                                actions.push(action);
                            }
                            AppOutputOp::Action(SessionCommand::Chrome { event, facts, viewport }) => {
                                change = change.merged(session.input(layer_ui::UiInput::Chrome { event, facts, viewport }).unwrap().change);
                            }
                            _ => {}
                        }
                    }
                    if change.regions != 0 {
                        *snap = Arc::new(snap.publish_session(session, change, host.next_action_seq()));
                        assert!(host.update_snapshot(snap.clone(), *now));
                    }
                }
                actions
            };
            present(&mut host, now, &mut scene_seq);
            let center = |r: ctk_scene::Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];
            let tool = host.target_rect(TargetQuery::HeaderTool(layer_ui::ToolbarControl::Command { command: CommandId::DrawingBrush })).expect("Sketch drawing brush");
            tap(&mut host, &mut session, &mut snap, &mut now, center(tool));
            present(&mut host, now, &mut scene_seq);
            now += 500_000_000;
            present(&mut host, now, &mut scene_seq);
            let anchor = snap.customization.drawer.as_ref().expect("open Sketch drawer").anchor;
            let rows = |host: &WorkspaceHost| {
                let tree = A11yTree(host.build_accessibility_tree());
                tree.0.nodes.iter().filter(|(id, n)| n.author_id().is_some_and(|a| a.starts_with("tool-subtool-"))
                    && tree.has_ancestor_prefix(*id, "tool-drawer"))
                    .map(|(_, n)| n.label().unwrap().to_owned()).collect::<std::collections::BTreeSet<_>>()
            };
            for group in [ToolGroup::Watercolor, ToolGroup::Pencil, ToolGroup::Paint, ToolGroup::Pen] {
                let target = UiAction::SelectBrushSet { group };
                let before = rows(&host);
                assert!(!before.is_empty(), "{platform:?} pen={pen} dark={dark}: initial mounted drawer rows");
                let rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                    host.latest_layout().parts.with_panel(*hit, |panel, part| {
                        (panel == Panel::BrushSets && part.button_action() == Some(&target)).then_some(*r)
                    }).flatten()
                }).expect("group in the open drawer");
                let pos = center(rect);
                if pen {
                    now += 1_000_000;
                    host.pointer_hover_with(Some(pos), Some(ctk::PointerSource::Pen { tool_id: 0 }), KeyModifiers::default(), now);
                }
                host.build_scene(viewport, 2., Some(dark), now);
                scene_seq += 1;
                host.record_submitted_scene(scene_seq);
                let prior = session.state().brush.preset;
                let actions = tap(&mut host, &mut session, &mut snap, &mut now, pos);
                assert!(actions.contains(&target), "{platform:?} pen={pen} dark={dark}: {group:?} tap: {actions:?}");
                assert_ne!(session.state().brush.preset, prior, "{platform:?} pen={pen} dark={dark}: {group:?}");
                assert_eq!(snap.customization.drawer.as_ref().map(|d| d.anchor), Some(anchor));
                host.ack_scene_presented(scene_seq);
                assert_eq!(snap.brush.tool_panels.brush_sets.groups.iter().find(|item| item.selected).map(|item| &item.action), Some(&target));
                let expected = snap.brush.tool_panels.tools.subtools.iter().map(|item| item.label.to_string()).collect::<std::collections::BTreeSet<_>>();
                let frame = present(&mut host, now, &mut scene_seq);
                let after = rows(&host);
                assert_ne!(before, expected, "{platform:?} pen={pen} dark={dark}: {group:?} different category");
                assert_eq!(after, expected, "{platform:?} pen={pen} dark={dark}: {group:?} first frame after tap");
                let selected = snap.brush.tool_panels.tools.subtools.iter().find(|item| item.selected).expect("selected brush row");
                let (_, bounds) = frame.scene.text_runs_in_view().find(|(run, _)| run.text == selected.label)
                    .unwrap_or_else(|| panic!("{platform:?} pen={pen} dark={dark}: {group:?} paints the new selected brush"));
                assert!(frame.scene.full_redraw || frame.scene.dirty_rects.iter().any(|r| !r.intersect(bounds).is_empty()),
                    "{platform:?} pen={pen} dark={dark}: {group:?} damages the changed drawer contents");
            }
        }
    }
}

#[test]
fn ipad_touch_opens_brush_settings_from_the_brush_tool_drawer_inside_the_safe_area_and_edits_by_touch() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::BrushSettingsAction;
    use layer_ui_kit::components::form::FormTarget as T;
    let node = |item, target| dialog_node(DialogItem::Brush(item), target);
    let viewport = [1180.0, 820.0];
    let mut session = test_session_for_viewport(Platform::Ios, [2360, 1640]);
    let safe_area = [24.0, 24.0, 24.0, 20.0];
    let mut snap = apply_host_measurements(&mut session, viewport, 2.0, 1);
    let mut host = WorkspaceHost::with_platform(Platform::Ios);
    let mut chrome = ctk::WindowChromeState::from_flags(false, false, Default::default(), Default::default());
    chrome.insets.safe_area = ctk::EdgeInsets { left: 24.0, top: 24.0, right: 24.0, bottom: 20.0 };
    host.set_window_chrome(chrome);
    host.set_accessibility_active(true);
    host.update_snapshot(snap.clone(), 0);
    for action in host.build_scene(viewport, 2.0, Some(true), 0).actions { session.dispatch(action).unwrap(); }
    assert_eq!(session.state().phone.safe_area, safe_area, "the shell's safe area reaches the shared model");
    snap = snap_from(&mut session, Some(&snap), 1);
    host.update_snapshot(snap.clone(), 0);
    let _ = host.build_scene(viewport, 2.0, Some(true), 0);
    let rect_of = |host: &WorkspaceHost, pick: &dyn Fn(&crate::panels::PanelPart) -> bool| host.latest_layout().hits.iter()
        .find_map(|(r, hit)| host.latest_layout().parts.with_panel(*hit, |_, part| pick(part).then_some(*r)).flatten());
    let touch_tap = |host: &mut WorkspaceHost, r: ctk_scene::Rect, t: u64| {
        let at = [r.x + r.width * 0.5, r.y + r.height * 0.5];
        let mut actions: Vec<_> = host.touch_event(1, ContactPhase::Down, at, viewport, t).into_ui_actions().collect();
        actions.extend(host.touch_event(1, ContactPhase::Up, at, viewport, t + 50_000_000).into_ui_actions());
        actions
    };
    let brush_tool = host.latest_layout().hits.iter().find_map(|(r, hit)| matches!(host.latest_layout().parts.header(*hit),
        Some(crate::header::HeaderPart::Item { item: layer_ui::HeaderItem::Tool { control: layer_ui::ToolbarControl::Command { command: CommandId::DrawingBrush } }, .. })).then_some(*r))
        .expect("the iPad title bar has the brush tool");
    let mut pending = touch_tap(&mut host, brush_tool, 1_000_000);
    for step in 0..4 {
        for action in pending { session.dispatch(action).unwrap(); }
        snap = snap_from(&mut session, Some(&snap), 2 + step);
        host.update_snapshot(snap.clone(), 100_000_000 * (step + 2));
        pending = host.build_scene(viewport, 2.0, Some(true), 100_000_000 * (step + 2)).actions;
    }
    let edit = rect_of(&host, &|part| matches!(part.button_action(), Some(UiAction::Invoke { command: CommandId::EditBrush })))
        .expect("the brush tool's drawer offers Edit Brush");
    let actions = touch_tap(&mut host, edit, 700_000_000);
    assert!(actions.contains(&UiAction::Invoke { command: CommandId::EditBrush }), "{actions:?}");
    for action in actions { session.dispatch(action).unwrap(); }
    snap = snap_from(&mut session, Some(&snap), 6);
    host.update_snapshot(snap.clone(), 800_000_000);
    let built = host.build_scene(viewport, 2.0, Some(true), 800_000_000);
    for action in built.actions.into_iter().filter(|a| matches!(a, UiAction::BrushSettings { .. })) { session.dispatch(action).unwrap(); }
    snap = snap_from(&mut session, Some(&snap), 7);
    host.update_snapshot(snap.clone(), 850_000_000);
    let _ = host.build_scene(viewport, 2.0, Some(true), 850_000_000);
    let view = session.state().brush_settings.clone().expect("Brush Settings opens on iPad");
    let b = view.bounds;
    assert!(b.x >= safe_area[0] && b.y >= safe_area[1] && b.x + b.width <= viewport[0] - safe_area[2] && b.y + b.height <= viewport[1] - safe_area[3],
        "the panel fits inside the safe area: {b:?}");

    let row = view.shown.iter().flat_map(|group| &group.rows).find(|row| !row.setting.details.dynamics.is_empty())
        .expect("a row with pen dynamics").clone();
    let slider = node(B::Setting(row.setting.id), T::Slider);
    let tree = host.build_accessibility_tree();
    let bounds = tree.nodes.iter().find(|(n, _)| *n == slider).and_then(|(_, n)| n.bounds()).expect("slider row is mounted");
    let y = ((bounds.y0 + bounds.y1) * 0.5) as f32;
    let (left, right) = (bounds.x0 as f32 + 2.0, bounds.x1 as f32 - 2.0);
    let mut slid: Vec<_> = host.touch_event(2, ContactPhase::Down, [left, y], viewport, 1_000_000_000).into_ui_actions().collect();
    for step in 1..=4 {
        slid.extend(host.touch_event(2, ContactPhase::Move, [left + (right - left) * step as f32 / 4.0, y], viewport, 1_000_000_000 + step * 16_000_000).into_ui_actions());
    }
    slid.extend(host.touch_event(2, ContactPhase::Up, [right, y], viewport, 1_100_000_000).into_ui_actions());
    let edits: Vec<_> = slid.iter().filter_map(|a| match a { UiAction::ToolbarEdit { action, .. } => match action.as_ref() { UiAction::SetToolSetting { id, value } if *id == row.setting.id => Some(*value), _ => None }, _ => None }).collect();
    assert!(edits.len() > 1 && edits.last() > edits.first(), "a touch drag moves the slider: {slid:?}");
    for action in slid { session.dispatch(action).unwrap(); }
    snap = snap_from(&mut session, Some(&snap), 8);
    host.update_snapshot(snap.clone(), 5_000_000_000);
    let _ = host.build_scene(viewport, 2.0, Some(true), 5_000_000_000);

    let tap = |host: &mut WorkspaceHost, node: accesskit::NodeId, t: u64| {
        let at = node_center(host, node);
        let mut actions: Vec<_> = host.touch_event(3, ContactPhase::Down, at, viewport, t).into_ui_actions().collect();
        actions.extend(host.touch_event(3, ContactPhase::Up, at, viewport, t + 50_000_000).into_ui_actions());
        let _ = host.build_scene(viewport, 2.0, Some(true), t + 60_000_000);
        actions
    };
    let _ = tap(&mut host, node(B::Setting(row.setting.id), T::Pen), 6_000_000_000);
    let dynamic = node(B::Dynamic(row.setting.details.dynamics[0].setting.id), T::Slider);
    assert!(host.build_accessibility_tree().nodes.iter().any(|(n, _)| *n == dynamic), "tapping the pen button opens the row's dynamics");

    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::CancelRename }).unwrap();
    snap = snap_from(&mut session, Some(&snap), 9);
    host.update_snapshot(snap.clone(), 6_500_000_000);
    let _ = host.build_scene(viewport, 2.0, Some(true), 6_500_000_000);
    let rename = tap(&mut host, node(B::Name, T::Activate), 6_600_000_000);
    assert!(rename.iter().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::BrushSettings { action: BrushSettingsAction::BeginRename }))),
        "tapping an own brush's name renames it in place: {rename:?}");

    let closed = tap(&mut host, node(B::Close, T::Activate), 7_000_000_000);
    assert!(closed.contains(&UiAction::BrushSettings { action: BrushSettingsAction::Close }), "{closed:?}");
}

#[test]
fn brush_settings_colour_row_edits_the_brush_colour_in_the_colour_editor() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushSettingsAction, BrushSettingsSection, ColorEditorAction, ColorEditorDialogAction, DialogHeaderAction};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Color } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    for action in built.actions.into_iter().filter(|a| matches!(a, UiAction::BrushSettings { .. })) { session.dispatch(action).unwrap(); }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);

    click_dialog(&mut host, &mut session, dialog_node(DialogItem::Brush(B::Color("secondary_color")), T::Activate), &mut snap, 2_000_000);
    assert!(snap.color_editor.is_some(), "the colour swatch opens the shared colour editor");
    let teal = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.1, 0.7, 0.65, 1.0]).unwrap();
    session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Edit { action: ColorEditorAction::Color { color: teal } } }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 3_000_000);
    click_dialog(&mut host, &mut session, dialog_node(DialogItem::Header(DialogHeaderAction::Primary), T::Activate), &mut snap, 4_000_000);
    assert!(snap.color_editor.is_none());
    let color = session.state().brush_settings.as_ref().unwrap().sections.iter().flat_map(|group| &group.colors)
        .find(|color| color.id == "secondary_color").unwrap().clone();
    assert!(color.changed, "applying writes the brush colour");
}

#[test]
fn import_prompts_use_the_chosen_profile_and_offer_package_copies() {
    use crate::dialogs::DialogItem as D;
    use layer_core::color::{ColorProfile, SampleDepth, source::{SourceBuilder, SourceChannels, SourceInterpretation}};
    use layer_ui::{DialogHeaderAction, ImportDecision, ImportPromptAction, PackageAction};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::OpenDocument }).unwrap();
    let id = session.state().requests.last().unwrap().id;
    let interpretation = SourceInterpretation { channels: SourceChannels::Rgb, depth: SampleDepth::U8, profile: ColorProfile::default(), profile_assumed: true };
    let mut source = SourceBuilder::new([1, 1], interpretation, 1024).unwrap();
    source.push_row(&[10, 20, 30]).unwrap();
    session.prompt_interpretation(id, &source.finish().unwrap()).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    assert!(host.build_accessibility_tree().nodes.iter().any(|(node, _)| *node == dialog_node(D::InterpretProfile, T::Activate)));
    let at = node_center(&mut host, dialog_node(D::Header(DialogHeaderAction::Primary), T::Activate));
    let used = host.pointer_click(at, [1200.0, 900.0], 1_000_000);
    assert!(used.ui_actions().any(|a| *a == UiAction::ImportPrompt { id, action: ImportPromptAction::Use }));
    publish_dialog(&mut host, &mut session, used, &mut snap, 2_000_000);
    assert!(snap.import_prompt.is_none());
    assert_eq!(session.take_import_decision(id), Some(ImportDecision::Interpret(ColorProfile::default())));

    let backing = layer_core::package::ImmutableBacking::new(std::sync::Arc::new(
        layer_core::package::transport::ChunkedBytes::new(vec![std::sync::Arc::from(b"retained".as_slice())]).unwrap())).unwrap();
    let preview = layer_core::package::preview::Preview::from_rgba([1, 1], std::sync::Arc::from([10, 20, 30, 255])).unwrap();
    let view = layer_ui::PackageView::new(layer_core::package::codec::OpenOutcome::Preserved {
        source: backing, preview: Some(preview), outputs: Vec::new(), reason: "unsupported".into() }).unwrap();
    session.prompt_package(id, view).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 3_000_000);
    let at = node_center(&mut host, dialog_node(D::PackageExport, T::Activate));
    let (close, copy, export) = (node_bounds(&host, dialog_node(D::Header(DialogHeaderAction::Close), T::Activate)),
        node_bounds(&host, dialog_node(D::PackageCopy, T::Activate)), node_bounds(&host, dialog_node(D::PackageExport, T::Activate)));
    assert!([copy, export].iter().all(|r| (r.width - close.width).abs() < 1.0 && ((r.y - close.y).abs() < 1.0 || (r.x - close.x).abs() < 1.0)),
        "PK-1: like GTK, Copy and Export are alert responses beside Close");
    assert_eq!(host.focused_a11y_node(), Some(dialog_node(D::Header(DialogHeaderAction::Close), T::Activate)), "focus starts on Close, not an extra response");
    let exported = host.pointer_click(at, [1200.0, 900.0], 4_000_000);
    publish_dialog(&mut host, &mut session, exported, &mut snap, 5_000_000);
    assert_eq!(session.take_import_decision(id), Some(ImportDecision::Package(PackageAction::ExportPreview)));
}

#[test]
fn source_dialog_offers_profiles_and_enables_apply_once_the_comparison_is_ready() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{DialogHeaderAction, SourceDialogAction, SourceDialogView};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let snap = snap_from(&mut session, None, 1);
    let show = |host: &mut WorkspaceHost, ready: bool, t: u64| {
        let mut shown = (*snap).clone();
        shown.source_dialog = Some(Arc::new(SourceDialogView {
            id: 9, dialog: layer_ui::DialogIntent::alert_editor(Some(layer_ui::DialogPrimary::Action), true), title: "Repair".into(), body: "Body".into(),
            explanation: None, current: Some(("Current".into(), "sRGB".into())), profile: Some(("Profile".into(), vec!["sRGB".into(), "Display P3".into()], 0)),
            labels: ["Before".into(), "After".into()], extent: [4, 3], ready, error: None, apply: "Apply".into(), cancel: "Cancel".into(),
        }));
        host.update_snapshot(Arc::new(shown), t);
        host.build_scene([1200.0, 900.0], 1.0, Some(true), t);
    };
    show(&mut host, false, 0);
    assert!(host.build_accessibility_tree().nodes.iter().any(|(node, _)| *node == dialog_node(D::SourceProfile, T::Activate)));
    assert_eq!(host.focused_a11y_node(), Some(dialog_node(D::Header(DialogHeaderAction::Cancel), T::Activate)),
        "ALERT-1: focus never starts on a disabled Apply");
    let apply = dialog_node(D::Header(DialogHeaderAction::Primary), T::Activate);
    let at = node_center(&mut host, apply);
    let early = host.pointer_click(at, [1200.0, 900.0], 1_000_000);
    assert_eq!(early.ui_actions().count(), 0, "Apply waits for the comparison");
    show(&mut host, true, 2_000_000);
    let at = node_center(&mut host, apply);
    let applied = host.pointer_click(at, [1200.0, 900.0], 3_000_000);
    assert!(applied.ui_actions().any(|a| *a == UiAction::SourceDialog { id: 9, action: SourceDialogAction::Apply }));
    let escaped = key(&mut host, ctk::text_edit::KEYSYM_ESCAPE, "", 4_000_000);
    assert!(escaped.ui_actions().any(|a| *a == UiAction::SourceDialog { id: 9, action: SourceDialogAction::Cancel }));
}

#[test]
fn mounted_panel_controls_claim_only_their_own_drag_and_never_move_the_panel() {
    let viewport = [1440., 900.];
    let mut checked = std::collections::BTreeSet::new();
    for preset in [WorkspacePreset::Painter, WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], preset);
        session.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
        let snap = apply_host_measurements(&mut session, viewport, 1., 1);
        let fresh = || {
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.update_snapshot(snap.clone(), 0);
            host.build_scene(viewport, 1., Some(true), 0);
            host
        };
        let probe = fresh();
        let layout = probe.latest_layout();
        let controls: Vec<_> = layout.hits.iter().filter_map(|(rect, hit)| {
            let (panel, part) = layout.parts.panel(*hit)?;
            let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            (layout.hits.hit_test(center)?.1 == hit).then_some((panel, part, center))
        }).collect();
        for (panel, part, at) in controls {
            let (kind, unclaimed) = match &part {
                PanelPart::Menu { .. } => ("menu", [44., 0.]),
                PanelPart::CircleAction { .. } => ("circle button", [44., 0.]),
                PanelPart::LocalButton { .. } => ("local button", [44., 0.]),
                PanelPart::LayerBlendButton { .. } => ("blend button", [44., 0.]),
                PanelPart::NumericReadout { .. } => ("readout", [44., 0.]),
                PanelPart::Slider { vertical: false, surface: crate::panels::SliderSurface::Track, .. } => ("slider", [0., 44.]),
                _ => continue,
            };
            let mut host = fresh();
            let actions: Vec<_> = [(ContactPhase::Down, [0., 0.]), (ContactPhase::Move, unclaimed.map(|d| d * 0.5)), (ContactPhase::Move, unclaimed), (ContactPhase::Up, unclaimed)]
                .into_iter().enumerate().flat_map(|(step, (phase, [dx, dy]))|
                    host.touch_event(1, phase, [at[0] + dx, at[1] + dy], viewport, (step as u64 + 1) * 10_000_000).into_ui_actions().collect::<Vec<_>>())
                .collect();
            assert!(actions.iter().all(|a| matches!(a, UiAction::DragDivider { .. })),
                "{preset:?} {panel:?} {kind} neither activates nor moves its panel; only a column edge in reach may take the drag, as in GTK: {actions:?}");
            if kind == "menu" {
                let mut host = fresh();
                host.touch_event(1, ContactPhase::Down, at, viewport, 10_000_000);
                host.touch_event(1, ContactPhase::Up, at, viewport, 20_000_000);
                assert!(host.active_menu_popup().is_some(), "{preset:?} {panel:?}: a tap still opens the menu");
            }
            checked.insert(kind);
        }
    }
    assert_eq!(checked.len(), 6, "{checked:?}");
}

#[test]
fn scrollbars_follow_the_last_input_device_on_every_platform_and_a_wheel_counts_as_a_mouse() {
    let viewport = [1600.0_f32, 1000.0_f32];
    let mut session = test_session();
    for _ in 0..24 { session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap(); }
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let canvas = [800., 500.];
    let pen = Some(ctk::PointerSource::Pen { tool_id: 1 });
    for platform in [Platform::Gtk, Platform::Android] {
        let mut host = WorkspaceHost::with_platform(platform);
        host.update_snapshot(snap.clone(), 0);
        let scrollbar = |host: &mut WorkspaceHost, now| {
            host.build_scene(viewport, 1.0, Some(true), now);
            host.latest_layout().hits.iter().any(|(_, hit)| matches!(host.latest_layout().parts.panel(*hit),
                Some((_, PanelPart::Scrollbar { key, .. })) if key == crate::panel_ctx::scroll_keys::LAYERS))
        };
        assert_eq!(scrollbar(&mut host, 0), platform == Platform::Gtk, "{platform:?}: touch-first platforms start without scrollbars");
        assert_eq!(host.pointer_hover_with(Some(canvas), pen, KeyModifiers::default(), 1).needs_rebuild, platform == Platform::Gtk);
        assert!(!scrollbar(&mut host, 2), "{platform:?}: a pen hides them");
        assert!(host.scroll_event(canvas, [0., 4.], 3).needs_rebuild);
        assert!(scrollbar(&mut host, 4), "{platform:?}: a wheel or touchpad scroll brings them back");
        assert!(host.pointer_hover_with(Some(canvas), pen, KeyModifiers::default(), 5).needs_rebuild);
        assert!(!scrollbar(&mut host, 6));
        assert!(host.pointer_hover(Some(canvas), 7).needs_rebuild);
        assert!(scrollbar(&mut host, 8), "{platform:?}: so does a mouse");
    }
}

#[test]
fn dialog_scrollbars_follow_the_last_input_device() {
    let mut session = test_session();
    session.dispatch(UiAction::OpenSettings { page: layer_ui::SettingsPage::Appearance }).unwrap();
    let viewport = [900.0_f32, 420.0_f32];
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    host.update_snapshot(snap_from(&mut session, None, 1), 0);
    let thumb = |host: &mut WorkspaceHost, now| {
        let built = host.build_scene(viewport, 1.0, Some(true), now);
        let tree = host.build_accessibility_tree();
        let card = tree.nodes.iter().find(|(_, node)| node.author_id() == Some("page-dialog")).and_then(|(_, node)| node.bounds()).expect("page dialog");
        built.scene.display_list.commands.iter().any(|cmd| {
            let DrawCmd::QuadSdf { rect, transform, .. } = cmd else { return false };
            let r = world_rect_of_cmd(&built.scene, *rect, *transform);
            r.width <= 8. && r.height > r.width * 3. && f64::from(r.x) > card.x1 - 24. && f64::from(r.max_x()) <= card.x1
                && f64::from(r.y) >= card.y0 && f64::from(r.max_y()) <= card.y1
        })
    };
    let (at, open) = ([450., 210.], 1_000_000_000);
    host.build_scene(viewport, 1.0, Some(true), 0);
    assert!(!thumb(&mut host, open), "before any input a dialog scroller stays hidden like a panel's");
    host.pointer_hover(Some(at), open);
    assert!(thumb(&mut host, open), "the first mouse reveals it at the next frame");
    assert!(host.pointer_hover_with(Some(at), Some(ctk::PointerSource::Pen { tool_id: 1 }), KeyModifiers::default(), open + 1).needs_rebuild);
    assert!(!thumb(&mut host, open + 2), "a pen hides the dialog scrollbar");
    assert!(host.pointer_hover(Some(at), open + 3).needs_rebuild);
    assert!(thumb(&mut host, open + 4), "a mouse shows it again");
}

#[test]
fn color_change_dialog_picks_a_space_from_its_menu_and_applies_only_a_compared_result() {
    use crate::dialogs::DialogItem as D;
    use accesskit::{Action, ActionRequest, Role, TreeId};
    use layer_ui::{ColorChangeDecision, ColorChangeDialogAction, DialogHeaderAction};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::ConvertColorSpace }).unwrap();
    let id = session.state().requests.last().unwrap().id;
    session.begin_color_change_dialog(id).unwrap();
    assert!(matches!(session.take_color_change_decision(id), Some(ColorChangeDecision::Prepare { choice: None, .. })));
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    assert!(host.build_accessibility_tree().nodes.iter().any(|(node, _)| *node == dialog_node(D::ChangeIntent, T::Activate)));
    let (space_row, intent_row) = (node_bounds(&host, dialog_node(D::Space, T::Activate)), node_bounds(&host, dialog_node(D::ChangeIntent, T::Activate)));
    assert!(intent_row.height > space_row.height, "CC-1: like GTK's subtitle rows, the intent shows its value under the title");
    let body = snap.color_change_dialog.as_ref().map(|view| view.body.clone()).expect("colour change view");
    let tree = host.build_accessibility_tree();
    let alert = tree.nodes.iter().find(|(_, node)| node.author_id() == Some("page-dialog")).map(|(_, node)| node).expect("alert page");
    assert_eq!(alert.description(), Some(&*body), "the leading note is the alert body");
    assert!(!tree.nodes.iter().any(|(_, node)| node.role() == Role::Label && node.label() == Some(&*body)), "and is not repeated in the form");

    let at = node_center(&mut host, dialog_node(D::Space, T::Activate));
    let opened = host.pointer_click(at, [1200.0, 900.0], 1_000_000);
    assert!(opened.popup_changed && host.active_menu_popup().is_some());
    let p3 = host.build_accessibility_tree().nodes.iter().find_map(|(id, node)|
        (node.role() == Role::MenuItemRadio && node.label().is_some_and(|label| label == "Display P3")).then_some(*id)).expect("Display P3 menu item");
    let picked = host.apply_accessibility_action(ActionRequest { action: Action::Click, target_tree: TreeId::ROOT, target_node: p3, data: None }, 2_000_000);
    let index = layer_core::color::RgbSpace::ALL.iter().position(|space| *space == layer_core::color::RgbSpace::DisplayP3).unwrap();
    assert!(picked.ui_actions().any(|a| *a == UiAction::ColorChangeDialog { id, action: ColorChangeDialogAction::Space { index } }));
    publish_dialog(&mut host, &mut session, picked, &mut snap, 3_000_000);
    let Some(ColorChangeDecision::Prepare { revision, choice: Some(_) }) = session.take_color_change_decision(id) else { panic!("a new space prepares a comparison") };

    let apply = dialog_node(D::Header(DialogHeaderAction::Primary), T::Activate);
    let at = node_center(&mut host, apply);
    let early = host.pointer_click(at, [1200.0, 900.0], 4_000_000);
    assert_eq!(early.ui_actions().count(), 0, "Apply waits for the comparison");
    session.color_change_prepared(id, revision, Ok(false)).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 5_000_000);
    let at = node_center(&mut host, apply);
    let applied = host.pointer_click(at, [1200.0, 900.0], 6_000_000);
    assert!(applied.ui_actions().any(|a| *a == UiAction::ColorChangeDialog { id, action: ColorChangeDialogAction::Apply }));
    publish_dialog(&mut host, &mut session, applied, &mut snap, 7_000_000);
    assert!(snap.color_change_dialog.is_none());
    assert_eq!(session.take_color_change_decision(id), Some(ColorChangeDecision::Apply));
}

#[test]
fn saved_profiles_extend_the_photo_profile_menu_and_the_manager_shows_hides_removes_and_adds() {
    use crate::dialogs::DialogItem as D;
    use accesskit::{Action, ActionRequest, Role, TreeId};
    use layer_core::color::{ColorProfile, ProfileChannels, SampleDepth, source::{SourceBuilder, SourceChannels, SourceInterpretation}};
    use layer_ui::saved_profiles::{ProfileTarget, SavedProfile, SavedProfileAction as P};
    use layer_ui_kit::components::form::FormTarget as T;
    let click = |host: &mut WorkspaceHost, label: &str, t: u64| {
        let node = host.build_accessibility_tree().nodes.iter().find_map(|(id, node)|
            (matches!(node.role(), Role::MenuItem | Role::MenuItemRadio | Role::MenuItemCheckBox) && node.label().is_some_and(|text| text == label)).then_some(*id))
            .unwrap_or_else(|| panic!("menu item {label}"));
        host.apply_accessibility_action(ActionRequest { action: Action::Click, target_tree: TreeId::ROOT, target_node: node, data: None }, t)
    };
    let tap = |host: &mut WorkspaceHost, item, target, t| {
        let at = node_center(host, dialog_node(item, target));
        host.pointer_click(at, [1200.0, 900.0], t)
    };
    let mut session = test_session();
    let profile = SavedProfile { id: "a".repeat(64), name: "Studio printer".into(), channels: Some(ProfileChannels::Rgb), visible: true, issue: None };
    session.set_saved_profiles(Arc::from([profile.clone()]), None);
    session.dispatch(UiAction::Invoke { command: CommandId::OpenDocument }).unwrap();
    let id = session.state().requests.last().unwrap().id;
    let interpretation = SourceInterpretation { channels: SourceChannels::Rgb, depth: SampleDepth::U8, profile: ColorProfile::default(), profile_assumed: true };
    let mut source = SourceBuilder::new([1, 1], interpretation, 1024).unwrap();
    source.push_row(&[10, 20, 30]).unwrap();
    session.prompt_interpretation(id, &source.finish().unwrap()).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    assert!(tap(&mut host, D::InterpretProfile, T::Activate, 1_000_000).popup_changed);
    let used = click(&mut host, "Studio printer", 2_000_000);
    assert!(used.ui_actions().any(|a| *a == UiAction::SavedProfile { action: P::Use { target: ProfileTarget::Interpret { id }, id: profile.id.clone() } }));

    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 3_000_000);
    assert!(tap(&mut host, D::InterpretProfile, T::Activate, 4_000_000).popup_changed);
    let managed = click(&mut host, &layer_ui::color_feature_copy::ProfileCopy::new(session.localization()).manage, 5_000_000);
    publish_dialog(&mut host, &mut session, managed, &mut snap, 6_000_000);
    session.take_saved_profile_requests();
    session.set_saved_profiles(Arc::from([profile.clone()]), None);
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 7_000_000);
    assert!(snap.profile_manager.is_some());
    let hidden = tap(&mut host, D::ProfileRows, T::Toggle(0), 8_000_000);
    assert!(hidden.ui_actions().any(|a| *a == UiAction::SavedProfile { action: P::Show { id: profile.id.clone(), visible: false } }));
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 9_000_000);
    assert!(tap(&mut host, D::ProfileRows, T::Option(0), 10_000_000).popup_changed);
    let removed = click(&mut host, &layer_ui::color_feature_copy::ProfileCopy::new(session.localization()).remove, 11_000_000);
    assert!(removed.ui_actions().any(|a| *a == UiAction::SavedProfile { action: P::Remove { id: profile.id.clone() } }));
    let added = tap(&mut host, D::ProfileAdd, T::Activate, 12_000_000);
    assert!(added.ui_actions().any(|a| *a == UiAction::SavedProfile { action: P::Add { target: None } }));
    let closed = key(&mut host, ctk::text_edit::KEYSYM_ESCAPE, "", 13_000_000);
    publish_dialog(&mut host, &mut session, closed, &mut snap, 14_000_000);
    assert!(snap.profile_manager.is_none() && snap.import_prompt.is_some(), "closing the manager returns to the photo prompt");

    let mut session = test_session();
    session.dispatch(UiAction::OpenSettings { page: layer_ui::SettingsPage::Color }).unwrap();
    let mut snap = snap_from(&mut session, None, 15_000_000);
    host.update_snapshot(snap.clone(), 15_000_000);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 15_000_000);
    let managed = tap(&mut host, D::ProfileLibrary, T::Activate, 16_000_000);
    assert!(managed.ui_actions().any(|a| *a == UiAction::SavedProfile { action: P::Manage }), "Color preferences open the saved profiles");
    publish_dialog(&mut host, &mut session, managed, &mut snap, 17_000_000);
    assert!(snap.profile_manager.is_some());
}

#[test]
fn palette_prompts_name_a_new_palette_and_remove_it_through_shared_library_actions() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{DialogHeaderAction, HostRequestKind, PaletteCommand, PalettePromptAction};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    let open = |session: &mut UiSession<DummyRenderer>, command| {
        session.dispatch(UiAction::PaletteCommand { request: 0, command }).unwrap();
        let request = session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::PaletteCommand { .. })).unwrap().id;
        session.dispatch(UiAction::PalettePrompt { action: PalettePromptAction::Open { request } }).unwrap();
        assert!(session.state().requests.iter().all(|r| r.id != request));
    };
    open(&mut session, PaletteCommand::NewPalette);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    let name = dialog_node(D::PaletteName, T::Field);
    let typed = a11y_action(&mut host, accesskit::Action::SetValue, name, Some(accesskit::ActionData::Value("Harbour".into())), 1_000_000);
    publish_dialog(&mut host, &mut session, typed, &mut snap, 2_000_000);
    assert_eq!(snap.palette_prompt.as_ref().unwrap().name.as_deref(), Some("Harbour"));
    let saved = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 3_000_000);
    publish_dialog(&mut host, &mut session, saved, &mut snap, 4_000_000);
    assert!(snap.palette_prompt.is_none());
    let harbour = session.state().color_library.palettes.iter().find(|p| p.name == "Harbour").expect("the named palette is created").id;

    open(&mut session, PaletteCommand::RemovePalette { id: harbour });
    snap = snap_from(&mut session, Some(&snap), 5);
    host.update_snapshot(snap.clone(), 5_000_000);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 5_000_000);
    assert!(snap.palette_prompt.as_ref().is_some_and(|p| p.destructive && p.message.contains("Harbour")));
    let at = node_center(&mut host, dialog_node(D::Header(DialogHeaderAction::Primary), T::Activate));
    let removed = host.pointer_click(at, [1200.0, 900.0], 6_000_000);
    publish_dialog(&mut host, &mut session, removed, &mut snap, 7_000_000);
    assert!(session.state().color_library.palettes.iter().all(|p| p.id != harbour));
    assert!(snap.palette_prompt.is_none());
}

#[test]
fn paper_picker_shows_preview_tiles_applies_the_picked_paper_and_imports_through_a_request() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{DialogHeaderAction, HostRequestKind, PaperPickerAction, paper_library::PaperRequest};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    let layer = layer_ui::occurrence_token(session.engine().document().bottom_paper().unwrap());
    session.dispatch(UiAction::SelectLayer { id: layer }).unwrap();
    session.set_paper_library(Vec::new()).unwrap();
    session.dispatch(UiAction::PaperPicker { action: PaperPickerAction::Open { layer } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let view = snap.paper_picker.clone().expect("the picker opens for the paper layer");
    let first = view.picker.tiles.iter().find_map(|tile| tile.id.clone()).unwrap();
    assert!(session.shown_paper_ids().contains(&first), "the owner uploads previews for the shown tiles");
    let texture = crate::TextureNamespace::TileImage.texture_base() + 7;
    assert!(host.set_tile_image(crate::TileImage::Paper.key(&first), texture));
    let built = host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
    assert!(built.scene.display_list.commands.iter().any(|cmd| matches!(cmd, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == texture)));

    let other = (0..view.picker.tiles.len()).find(|index| Some(*index) != view.selected).unwrap();
    click_dialog(&mut host, &mut session, dialog_node(D::PaperChoices, T::Option(other)), &mut snap, 1_000_000);
    assert_eq!(snap.paper_picker.as_ref().unwrap().selected, Some(other));
    click_dialog(&mut host, &mut session, dialog_node(D::Header(DialogHeaderAction::Primary), T::Activate), &mut snap, 2_000_000);
    assert!(snap.paper_picker.is_none());
    let reopened = { session.dispatch(UiAction::PaperPicker { action: PaperPickerAction::Open { layer } }).unwrap(); session.paper_picker_view().unwrap() };
    assert_eq!(reopened.selected, Some(other), "Use texture sets the layer's paper");

    snap = snap_from(&mut session, Some(&snap), 3);
    host.update_snapshot(snap.clone(), 3_000_000);
    for t in 0..30 { host.build_scene([1200.0, 900.0], 1.0, Some(true), 3_000_000 + t * 20_000_000); }
    let (import, cancel, apply) = (node_bounds(&host, dialog_node(D::PaperImport, T::Activate)),
        node_bounds(&host, dialog_node(D::Header(DialogHeaderAction::Cancel), T::Activate)), node_bounds(&host, dialog_node(D::Header(DialogHeaderAction::Primary), T::Activate)));
    assert!((import.y - cancel.y).abs() < 1.0 && (cancel.y - apply.y).abs() < 1.0 && import.max_x() < cancel.x && cancel.max_x() < apply.x,
        "PK-2: like GTK, Import leads the footer before Cancel and Use texture");
    click_dialog(&mut host, &mut session, dialog_node(D::PaperImport, T::Activate), &mut snap, 4_000_000);
    assert!(snap.paper_picker.is_none());
    assert!(session.state().requests.iter().any(|r| matches!(r.kind, HostRequestKind::Paper { request: PaperRequest::Import { layer: Some(id) } } if id == layer)));

    let id = "0123456789abcdef".repeat(4);
    let preview: std::sync::Arc<[u8]> = vec![128; layer_core::paper::PREVIEW_SIZE * layer_core::paper::PREVIEW_SIZE].into();
    session.set_paper_library(vec![layer_ui::paper_library::PaperEntry { id: id.clone(), name: "Cold press".into(), bytes: 1, preview }]).unwrap();
    session.dispatch(UiAction::PaperPicker { action: PaperPickerAction::Open { layer } }).unwrap();
    let imported = session.paper_picker_view().unwrap().picker.tiles.iter().position(|tile| tile.id.as_deref() == Some(id.as_str())).unwrap();
    session.dispatch(UiAction::PaperPicker { action: PaperPickerAction::Pick { index: imported } }).unwrap();
    snap = snap_from(&mut session, Some(&snap), 5);
    host.update_snapshot(snap.clone(), 5_000_000);
    host.build_scene([1200.0, 900.0], 1.0, Some(true), 5_000_000);
    click_dialog(&mut host, &mut session, dialog_node(D::PaperAction(0), T::Activate), &mut snap, 6_000_000);
    assert_eq!(snap.paper_picker.as_ref().unwrap().rename.as_ref().map(|r| r.name.as_str()), Some("Cold press"));
    let name = dialog_node(D::PaperName, T::Field);
    let typed = a11y_action(&mut host, accesskit::Action::SetValue, name, Some(accesskit::ActionData::Value("Hot press".into())), 7_000_000);
    publish_dialog(&mut host, &mut session, typed, &mut snap, 7_500_000);
    let entered = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 8_000_000);
    publish_dialog(&mut host, &mut session, entered, &mut snap, 9_000_000);
    assert!(snap.paper_picker.as_ref().is_some_and(|view| view.rename.is_none()), "renaming returns to the tiles");
    assert!(session.state().requests.iter().any(|r| matches!(&r.kind, HostRequestKind::Paper { request: PaperRequest::Rename { id: renamed, name } } if *renamed == id && name == "Hot press")));
}

#[test]
fn color_editor_copies_steps_scrubs_and_flags_the_refused_field() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{ColorEditorDialogAction, ColorEditorField, ColorSlot, HostRequestKind};
    use layer_ui_kit::components::form::FormTarget as T;
    let viewport = [1200.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::ColorSlotMenu { slot: ColorSlot::Foreground, library: false }).unwrap();
    let request = session.state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::ColorSlot { .. })).unwrap().id;
    session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene(viewport, 1.0, Some(true), 0);
    let hex = snap.color_editor.as_ref().unwrap().form.editor.hex.clone();
    let at = node_center(&mut host, dialog_node(D::ColorHex, T::Activate));
    let copied = host.pointer_click(at, viewport, 1_000_000);
    assert!(copied.ops.iter().any(|op| matches!(op, AppOutputOp::Effect(ctk::Effect::WriteClipboardText(text)) if *text == hex)));

    let red = dialog_node(D::ColorValue(0, 0), T::Field);
    let start = snap.color_editor.as_ref().unwrap().form.editor.rows[0].values[0].edit.parse::<f64>().unwrap();
    let at = node_center(&mut host, red);
    let mut scrubbed: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, viewport, 2_000_000).into_ui_actions().collect();
    scrubbed.extend(host.pointer_event(ContactPhase::Move, PointerButton::Primary, [at[0], at[1] - 20.0], viewport, 2_050_000).into_ui_actions());
    scrubbed.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, [at[0], at[1] - 20.0], viewport, 2_100_000).into_ui_actions());
    for action in scrubbed { session.dispatch(action).unwrap(); }
    snap = snap_from(&mut session, Some(&snap), 3);
    host.update_snapshot(snap.clone(), 3_000_000);
    host.build_scene(viewport, 1.0, Some(true), 3_000_000);
    let dragged = snap.color_editor.as_ref().unwrap().form.editor.rows[0].values[0].edit.parse::<f64>().unwrap();
    assert_eq!(dragged, (start + 10.0).min(255.0), "dragging up 20 px scrubs ten steps");

    let _ = a11y_action(&mut host, accesskit::Action::Focus, red, None, 4_000_000);
    let stepped = key(&mut host, ctk::text_edit::KEYSYM_DOWN, "", 5_000_000);
    publish_dialog(&mut host, &mut session, stepped, &mut snap, 6_000_000);
    assert_eq!(snap.color_editor.as_ref().unwrap().form.editor.rows[0].values[0].edit.parse::<f64>().unwrap(), dragged - 1.0);

    let green = dialog_node(D::ColorValue(0, 1), T::Field);
    let _ = a11y_action(&mut host, accesskit::Action::SetValue, green, Some(accesskit::ActionData::Value("lots".into())), 7_000_000);
    let entered = key(&mut host, ctk::text_edit::KEYSYM_RETURN, "\r", 8_000_000);
    publish_dialog(&mut host, &mut session, entered, &mut snap, 9_000_000);
    assert_eq!(snap.color_editor.as_ref().unwrap().form.invalid, Some(ColorEditorField::Value { row: 0, index: 1 }));
    let tree = host.build_accessibility_tree();
    let node = tree.nodes.iter().find(|(id, _)| *id == green).map(|(_, node)| node).unwrap();
    assert_eq!(node.invalid(), Some(accesskit::Invalid::True));
}

#[test]
fn pressure_calibration_panel_edits_the_curve_by_contact_and_sensitivity_then_applies_and_tilt_flips_axes() {
    use crate::calibration::CalibrationItem as C;
    use crate::dialogs::DialogItem;
    use layer_ui::{CurveEditorAction, CurveEditorTarget, PressureCalibrationAction, TiltCalibrationAction};
    use layer_ui_kit::components::form::FormTarget as T;
    let node = |item, target| dialog_node(DialogItem::Calibration(item), target);
    let viewport = [1200.0, 900.0];
    let mut session = test_session();
    let before = session.state().settings.pressure_curve.clone();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    open_calibration(&mut host, &mut session, &mut snap, CommandId::PenPressure, 1_000_000);

    let lighter = click_actions(&mut host, node(C::Sensitivity, T::Option(1)), 2_000_000);
    assert!(lighter.contains(&UiAction::PressureCalibration { action: PressureCalibrationAction::Sensitivity { lighter: true } }), "{lighter:?}");
    for action in lighter { session.dispatch(action).unwrap(); }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 3_000_000);

    let bounds = snap.pressure_calibration.as_ref().as_ref().unwrap().bounds;
    let regions = host.build_scene(viewport, 1.0, Some(true), 3_500_000).scene.hit_regions;
    assert!(regions.pen_surface_at([bounds.x + 4.0, bounds.y + 4.0]) && !regions.pen_surface_at([bounds.x - 4.0, bounds.y + 4.0]),
        "the pen's pressure and tilt over the panel reach the shared meter");
    let tree = host.build_accessibility_tree();
    let plot = tree.nodes.iter().find(|(n, _)| *n == node(C::Curve, T::Surface)).and_then(|(_, n)| n.bounds()).expect("the curve is mounted");
    let at = [((plot.x0 + plot.x1) * 0.5) as f32, ((plot.y0 + plot.y1) * 0.5) as f32];
    let mut drag: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, viewport, 4_000_000).into_ui_actions().collect();
    drag.extend(host.pointer_event(ContactPhase::Move, PointerButton::Primary, [at[0], at[1] - 20.0], viewport, 4_100_000).into_ui_actions());
    drag.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, [at[0], at[1] - 20.0], viewport, 4_200_000).into_ui_actions());
    assert!(drag.iter().any(|a| matches!(a, UiAction::CurveEditor { target: CurveEditorTarget::Pressure, action: CurveEditorAction::Contact { .. } })), "{drag:?}");
    for action in drag { session.dispatch(action).unwrap(); }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 5_000_000);
    let points = |snap: &UiSnapshot| snap.pressure_calibration.as_ref().as_ref().unwrap().editor.points.len();
    let added = points(&snap);

    let _ = a11y_action(&mut host, accesskit::Action::Focus, node(C::Curve, T::Surface), None, 5_100_000);
    let nudged: Vec<_> = key(&mut host, ctk::text_edit::KEYSYM_UP, "", 5_200_000).into_ui_actions().collect();
    assert!(matches!(nudged.as_slice(), [UiAction::CurveEditor { action: CurveEditorAction::Key { pressed: true, .. }, .. },
        UiAction::CurveEditor { action: CurveEditorAction::Key { pressed: false, .. }, .. }]), "arrow keys move the selected point: {nudged:?}");
    for action in nudged { session.dispatch(action).unwrap(); }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 5_300_000);
    let editor = &snap.pressure_calibration.as_ref().as_ref().unwrap().editor;
    let inset = editor.controls.inset;
    let point = editor.points.iter()
        .map(|p| [plot.x0 as f32 + inset + p[0] * (plot.width() as f32 - inset * 2.0), plot.y0 as f32 + inset + (1.0 - p[1]) * (plot.height() as f32 - inset * 2.0)])
        .min_by(|a, b| (a[0] - at[0]).hypot(a[1] - at[1] + 20.0).total_cmp(&(b[0] - at[0]).hypot(b[1] - at[1] + 20.0))).unwrap();
    for (index, t) in [5_400_000, 5_500_000].into_iter().enumerate() {
        let mut clicked: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, point, viewport, t).into_ui_actions().collect();
        clicked.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, point, viewport, t + 1).into_ui_actions());
        assert_eq!(clicked.iter().any(|a| matches!(a, UiAction::CurveEditor { action: CurveEditorAction::RemoveAt { .. }, .. })), index == 1, "{clicked:?}");
        for action in clicked { session.dispatch(action).unwrap(); }
        publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, t + 2);
    }
    assert_eq!(points(&snap), added - 1, "a double click removes the point");

    click_dialog(&mut host, &mut session, node(C::Apply, T::Activate), &mut snap, 6_000_000);
    assert!(session.state().pressure_calibration.is_none());
    assert_ne!(session.state().settings.pressure_curve, before, "Apply saves the edited curve");

    open_calibration(&mut host, &mut session, &mut snap, CommandId::PenTilt, 7_000_000);
    let flipped = click_actions(&mut host, node(C::Axes, T::Option(0)), 8_000_000);
    assert!(flipped.iter().any(|a| matches!(a, UiAction::TiltCalibration { action: TiltCalibrationAction::Axes { axes } } if axes.reverse_horizontal)), "{flipped:?}");
    let escaped: Vec<_> = key(&mut host, ctk::text_edit::KEYSYM_ESCAPE, "", 9_000_000).into_ui_actions().collect();
    assert!(escaped.iter().any(|a| matches!(a, UiAction::TiltCalibration { action: TiltCalibrationAction::Panel { action: PressureCalibrationAction::Cancel } })), "{escaped:?}");
}

fn open_calibration(host: &mut WorkspaceHost, session: &mut UiSession<DummyRenderer>, snap: &mut Arc<UiSnapshot>, command: CommandId, t: u64) {
    session.dispatch(UiAction::Invoke { command }).unwrap();
    *snap = snap_from(session, Some(snap), t);
    host.update_snapshot(snap.clone(), t);
    let built = host.build_scene([1200.0, 900.0], 1.0, Some(true), t);
    let measured: Vec<_> = built.actions.into_iter().filter(|a| matches!(a,
        UiAction::PressureCalibration { action: layer_ui::PressureCalibrationAction::Measure { .. } }
        | UiAction::TiltCalibration { action: layer_ui::TiltCalibrationAction::Panel { action: layer_ui::PressureCalibrationAction::Measure { .. } } })).collect();
    assert!(!measured.is_empty(), "the mounted panel reports its extent");
    for action in measured { session.dispatch(action).unwrap(); }
    publish_dialog(host, session, crate::UiEventOutcome::default(), snap, t + 1);
}

fn click_actions(host: &mut WorkspaceHost, node: accesskit::NodeId, t: u64) -> Vec<UiAction> {
    let at = node_center(host, node);
    let mut actions: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, [1200.0, 900.0], t).into_ui_actions().collect();
    actions.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, at, [1200.0, 900.0], t + 1).into_ui_actions());
    actions
}

#[test]
fn brush_settings_tip_and_texture_tiles_show_their_uploaded_images_with_tips_in_the_ink_colour() {
    use layer_ui::{BrushSettingsAction, BrushSettingsSection, BrushTipShape};
    let mut session = test_session();
    session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetTipShape { shape: BrushTipShape::Image } }).unwrap();
    let mut host = WorkspaceHost::new();
    let mut snap = snap_from(&mut session, None, 1);
    let view = snap.brush_settings.clone().unwrap();
    let tip = view.tip_well.as_ref().unwrap().tiles[0].id.clone();
    let texture = view.texture_well.as_ref().unwrap().tiles[0].preview_key.clone();
    let (tip_texture, paper_texture) = (crate::TextureNamespace::TileImage.texture(3), crate::TextureNamespace::TileImage.texture(4));
    assert!(host.set_tile_image(crate::TileImage::BrushTip.key(&tip), tip_texture));
    assert!(host.set_tile_image(crate::TileImage::BrushTexture.key(&texture), paper_texture));
    for (section, texture, mask) in [(BrushSettingsSection::Tip, tip_texture, true), (BrushSettingsSection::Texture, paper_texture, false)] {
        session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section } }).unwrap();
        snap = snap_from(&mut session, Some(&snap), 2);
        host.update_snapshot(snap.clone(), 2);
        let built = host.build_scene([1200.0, 900.0], 1.0, Some(true), 2);
        let tint = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            ctk_scene::DrawCmd::Image { texture_id, tint, .. } if *texture_id == texture => Some(*tint),
            _ => None,
        }).unwrap_or_else(|| panic!("{section:?} tiles paint their image"));
        assert_eq!(tint != [1.0; 4], mask, "{section:?}: tips are masks painted in the ink colour, textures are pictures");
    }
}

struct PainterHeader { session: UiSession<DummyRenderer>, host: WorkspaceHost, snap: Arc<UiSnapshot>, tool: [f32; 2], mouse: bool, now: u64 }

impl PainterHeader {
    const VIEWPORT: [f32; 2] = [1200., 900.];
    fn new(mouse: bool) -> Self {
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 900], WorkspacePreset::Painter);
        let snap = apply_host_measurements(&mut session, Self::VIEWPORT, 1., 1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(snap.clone(), 0);
        host.build_scene(Self::VIEWPORT, 1., Some(true), 0);
        let tool = host.target_rect(TargetQuery::HeaderTool(layer_ui::ToolbarControl::Command { command: CommandId::DrawingBrush })).expect("brush tool");
        Self { session, host, snap, tool: [tool.x + tool.width * 0.5, tool.y + tool.height * 0.5], mouse, now: 0 }
    }
    fn at(&self, control: layer_ui::ToolbarControl) -> [f32; 2] {
        let tool = self.host.target_rect(TargetQuery::HeaderTool(control)).expect("header tool");
        [tool.x + tool.width * 0.5, tool.y + tool.height * 0.5]
    }
    fn drawer(&self) -> Option<layer_ui::DrawerAnchor> { self.session.state().customization.drawer.as_ref().map(|drawer| drawer.anchor) }
    fn contact(&mut self, phase: ContactPhase, at: [f32; 2]) -> Vec<UiAction> {
        self.now += 20_000_000;
        let out = if self.mouse { self.host.pointer_event(phase, PointerButton::Primary, at, Self::VIEWPORT, self.now) }
            else { self.host.touch_event(1, phase, at, Self::VIEWPORT, self.now) };
        self.apply(out)
    }
    fn apply(&mut self, out: crate::UiEventOutcome) -> Vec<UiAction> {
        let mut actions = Vec::new();
        for op in out.ops {
            match op {
                AppOutputOp::Action(SessionCommand::Ui(action)) => { self.session.dispatch(action.clone()).unwrap(); actions.push(action); }
                AppOutputOp::Action(SessionCommand::Chrome { event, facts, viewport }) => { self.session.input(layer_ui::UiInput::Chrome { event, facts, viewport }).unwrap(); }
                _ => {}
            }
        }
        self.snap = Arc::new(self.snap.publish_session(&mut self.session, UiChange { regions: !0, ..Default::default() }, self.now));
        self.host.update_snapshot(self.snap.clone(), self.now);
        self.host.build_scene(Self::VIEWPORT, 1., Some(true), self.now);
        actions
    }
}

#[test]
fn chrome_contacts_keep_a_drawer_for_its_anchor_and_another_drawer_tool_and_close_it_elsewhere() {
    use layer_ui::ToolbarControl as T;
    for mouse in [false, true] {
        let mut h = PainterHeader::new(mouse);
        for open in [true, false, true] {
            h.contact(ContactPhase::Down, h.tool);
            assert!(h.drawer().is_some() != open, "{mouse}: the anchor keeps its drawer at press");
            h.contact(ContactPhase::Up, h.tool);
            assert_eq!(h.drawer().is_some(), open, "{mouse}: a tap on the anchor toggles its drawer");
        }
        let brush = h.drawer();
        let sculpt = h.at(T::Command { command: CommandId::Sculpt });
        h.contact(ContactPhase::Down, sculpt);
        assert_eq!(h.drawer(), brush, "{mouse}: pressing another drawer tool keeps the drawer until it switches");
        h.contact(ContactPhase::Up, sculpt);
        assert!(h.drawer().is_some_and(|anchor| Some(anchor) != brush), "{mouse}: the other tool's drawer takes over");
        let layers = h.at(T::Panel { panel: Panel::Layers });
        h.contact(ContactPhase::Down, layers);
        assert_eq!(h.drawer(), None, "{mouse}: other chrome closes the drawer at press");
        h.contact(ContactPhase::Up, layers);
    }
}

#[test]
fn a_header_tool_pulled_into_the_canvas_takes_its_bubble() {
    for mouse in [false, true] {
        let mut h = PainterHeader::new(mouse);
        let from = h.tool;
        h.contact(ContactPhase::Down, from);
        assert!(h.contact(ContactPhase::Move, [from[0], from[1] + ctk::GesturePolicy::logical(1.).slop - 1.]).is_empty(), "{mouse}: within the threshold the source keeps the contact");
        let pulled: Vec<_> = [[from[0], from[1] + 80.], [540., 495.]].into_iter().flat_map(|at| h.contact(ContactPhase::Move, at)).collect();
        assert!(pulled.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Drag { grab: BubbleGrab::Header { .. }, phase: ContactPhase::Down, .. } })), "{mouse}: {pulled:?}");
        assert!(h.session.bubble_placements().iter().any(|p| p.lifted), "{mouse}: the bubble follows before release");
        let released = h.contact(ContactPhase::Up, [600., 535.]);
        assert!(!released.iter().any(|a| matches!(a, UiAction::ActivateHeaderItem { .. })), "{mouse}: a pull is not a click");
        assert_eq!(h.session.state().workspace.layout.bubbles.bubbles.len(), 1);
    }
}

#[test]
fn a_toolbar_tile_that_tears_without_hold_pulls_its_bubble_once_the_contact_leaves_its_toolbar() {
    let viewport = [1200., 900.];
    for preset in [WorkspacePreset::Painter, WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut session = test_session_with_preset(Platform::Gtk, [1200, 900], preset);
        let snap = apply_host_measurements(&mut session, viewport, 1., 1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(snap.clone(), 0);
        host.build_scene(viewport, 1., Some(true), 0);
        let Some((panel, tile, rect)) = host.latest_layout().hits.iter().find_map(|(rect, hit)| match host.latest_layout().parts.panel(*hit)? {
            (panel, PanelPart::ToolbarTile { tile_id, control }) if control.slider().is_none() && layer_ui::BubbleSource::tears_without_hold(control) => Some((panel, tile_id, *rect)),
            _ => None,
        }) else { continue };
        let area = snap.layout_input.resolve(viewport).work_area;
        let canvas = [area.x + area.width * 0.5, area.y + area.height * 0.5];
        let from = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        let mut actions = Vec::new();
        for (step, (phase, at)) in [(ContactPhase::Down, from), (ContactPhase::Move, [from[0] + 12., from[1] + 3.]), (ContactPhase::Move, [from[0] + 14., from[1] + 4.])].into_iter().enumerate() {
            actions.extend(host.touch_event(1, phase, at, viewport, (step as u64 + 1) * 10_000_000).into_ui_actions());
        }
        assert!(!actions.iter().any(|a| matches!(a, UiAction::Bubble { .. } | UiAction::DragWorkspace { .. })), "{preset:?}: inside its toolbar the tile keeps the contact: {actions:?}");
        let pulled: Vec<_> = host.touch_event(1, ContactPhase::Move, canvas, viewport, 40_000_000).into_ui_actions().collect();
        let grab = BubbleGrab::Tile { panel, tile };
        assert!(pulled.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Drag { grab: g, phase: ContactPhase::Down, .. } } if *g == grab)), "{preset:?}: {pulled:?}");
        let released: Vec<_> = host.touch_event(1, ContactPhase::Up, canvas, viewport, 50_000_000).into_ui_actions().collect();
        assert!(released.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::Drag { phase: ContactPhase::Up, .. } })), "{preset:?}: {released:?}");
        assert!(!host.has_pointer_capture());
        return;
    }
    panic!("no preset shows a toolbar tile that tears without a hold");
}

#[test]
fn a_tile_drawer_leaves_with_no_exit_motion_when_its_toolbar_starts_a_drag() {
    let vp = [1440., 900.];
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
    let mut snap = apply_host_measurements(&mut session, vp, 1., 1);
    let mut host = WorkspaceHost::with_platform(Platform::Gtk);
    host.update_snapshot(snap.clone(), 0);
    host.build_scene(vp, 1., Some(true), 0);
    let mut now = 0;
    let mut contact = |host: &mut WorkspaceHost, session: &mut UiSession<DummyRenderer>, snap: &mut Arc<UiSnapshot>, phase, at: [f32; 2], settle: u64| {
        now += 20_000_000;
        for action in host.pointer_event(phase, PointerButton::Primary, at, vp, now).into_ui_actions() { session.dispatch(action).unwrap(); }
        *snap = Arc::new(snap.publish_session(session, UiChange { regions: !0, ..Default::default() }, now));
        host.update_snapshot(snap.clone(), now);
        now += settle;
        host.build_scene(vp, 1., Some(true), now);
    };
    let tiles: Vec<_> = host.latest_layout().hits.iter().filter_map(|(r, h)| match host.latest_layout().parts.panel(*h)? {
        (Panel::Toolbar, PanelPart::ToolbarTile { control, .. }) if control.slider().is_none() => Some([r.x + r.width * 0.5, r.y + r.height * 0.5]), _ => None }).collect();
    for tile in tiles {
        contact(&mut host, &mut session, &mut snap, ContactPhase::Down, tile, 0);
        contact(&mut host, &mut session, &mut snap, ContactPhase::Up, tile, 600_000_000);
        if session.state().customization.drawer.is_some() { break; }
    }
    assert!(session.state().customization.drawer.as_ref().is_some_and(|d| matches!(d.anchor, layer_ui::DrawerAnchor::Tile { panel: Panel::Toolbar, .. })));
    assert!(host.target_rect(TargetQuery::Drawer).is_some() && !host.has_animating_drawers());
    let grip = host.target_arr(TargetQuery::GroupGrip(Panel::Toolbar)).expect("toolbar grip");
    let start = [grip[0] + grip[2] * 0.5, grip[1] + grip[3] * 0.5];
    contact(&mut host, &mut session, &mut snap, ContactPhase::Down, start, 0);
    contact(&mut host, &mut session, &mut snap, ContactPhase::Move, [start[0] + 30., start[1] + 20.], 0);
    assert!(snap.workspace_update.drag.is_some(), "the toolbar drag has started");
    assert!(host.latest_layout().drawers.is_empty() && !host.has_animating_drawers(), "the drawer leaves on the first drag frame without exit motion");
    assert!(host.target_rect(TargetQuery::Drawer).is_none(), "no drawer surface or bridge is left behind");
}


#[test]
fn a_shortcut_after_escaping_a_header_menu_reaches_the_session() {
    let mut h = PainterHeader::new(true);
    let menu = h.host.target_rect(TargetQuery::MainMenu).expect("main menu");
    let at = [menu.x + menu.width * 0.5, menu.y + menu.height * 0.5];
    h.contact(ContactPhase::Down, at);
    h.contact(ContactPhase::Up, at);
    assert!(h.host.active_menu_popup().is_some());
    h.now += 20_000_000;
    let escape = h.host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default() }, h.now);
    h.apply(escape);
    assert!(h.host.active_menu_popup().is_none());
    let reply = h.session.input(layer_ui::UiInput::Key { key: "F11".into(), latin: None, pressed: true, repeat: false,
        modifiers: Default::default(), editing: false, divider: None }).unwrap();
    assert!(reply.handled, "F11 reaches the session's shortcuts once the menu is closed");
    assert!(h.session.state().requests.iter().any(|r| matches!(r.kind, layer_ui::HostRequestKind::SetFullscreen { fullscreen: true })));
}

#[test]
fn bridged_dock_shadows_are_cut_only_beside_the_attached_rail_tiles() {
    let viewport = [1440.0_f32, 900.0_f32];
    let mut session = test_session();
    let _ = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut layout = session.layout_resolve_input().resolve(viewport).with_panel_bridges();
    layer_ui::PanelVectorCache::default().resolve(&mut layout, 1.0);
    let anchors = layout.panel_bridges();
    assert!(anchors.len() >= 2, "the default workspace attaches at least two rail tiles: {anchors:?}");
    let shapes = layer_ui_kit::components::surface::PanelBridgeLayout::resolve(Some(&layout));
    for &(column, _, ref bridge) in &anchors {
        let cuts = shapes.column_cutouts(column);
        let tile = layer_ui_kit::theme::bounds_to_rect(bridge.anchor);
        assert!(cuts.iter().any(|c| c.rect.y == tile.y && c.rect.height == tile.height), "tile {tile:?} has its own cutout in {cuts:?}");
        let between = anchors.iter().filter(|(c, _, b)| *c == column && b.anchor.y > bridge.anchor.y + bridge.anchor.height)
            .map(|(_, _, b)| (bridge.anchor.y + bridge.anchor.height + b.anchor.y) * 0.5).fold(f32::INFINITY, f32::min);
        if between.is_finite() {
            assert!(!cuts.iter().any(|c| c.rect.y <= between && c.rect.max_y() >= between), "the gap at y {between} between attached tiles keeps its shadow");
        }
    }
}

#[test]
fn l3_every_overlay_and_panel_scroll_area_has_its_own_key() {
    use crate::panel_ctx::scroll_keys::{OverlayScroll, for_panel};
    use layer_ui::Panel;
    let panels = [Panel::Toolbar, Panel::Commands, Panel::Brushes, Panel::BrushSets, Panel::FilterTypes, Panel::SculptSets, Panel::Tools,
        Panel::ToolSettings, Panel::Color, Panel::Palettes, Panel::Sizes, Panel::Layers, Panel::Adjustments, Panel::Properties, Panel::Stats,
        Panel::Navigator, Panel::Proof, Panel::Histogram, Panel::Waveform, Panel::CustomToolbar(0), Panel::CustomToolbar(7)];
    let overlays = [OverlayScroll::Dialog, OverlayScroll::WorkspacePrompt, OverlayScroll::BrushSettings, OverlayScroll::Calibration, OverlayScroll::PhoneMenu];
    let keys: Vec<_> = panels.into_iter().map(for_panel).chain(overlays.into_iter().map(OverlayScroll::key)).collect();
    let distinct: std::collections::HashSet<_> = keys.iter().collect();
    assert_eq!(distinct.len(), keys.len(), "each scroll area keeps its own transform and fling: {keys:?}");
}

#[test]
fn l4_the_calibration_panel_first_draws_where_the_session_places_its_measured_extent() {
    let viewport = [1200.0, 900.0];
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    let mut snap = snap_from(&mut session, None, 1);
    session.dispatch(UiAction::Invoke { command: CommandId::PenPressure }).unwrap();
    snap = snap_from(&mut session, Some(&snap), 2);
    host.update_snapshot(snap.clone(), 2);
    let unplaced = snap.pressure_calibration.as_ref().as_ref().unwrap().bounds;
    let first = host.build_scene(viewport, 1.0, Some(true), 2);
    assert!(!first.scene.hit_regions.pen_surface_at([unplaced.x + 4.0, unplaced.y + 4.0]), "nothing is drawn before the session places the measured panel");
    let measured: Vec<_> = first.actions.into_iter().filter(|a| matches!(a, UiAction::PressureCalibration { action: layer_ui::PressureCalibrationAction::Measure { .. } })).collect();
    assert_eq!(measured.len(), 1, "the host reports the unplaced panel's natural extent once");
    for action in measured { session.dispatch(action).unwrap(); }
    snap = snap_from(&mut session, Some(&snap), 3);
    host.update_snapshot(snap.clone(), 3);
    let placed = snap.pressure_calibration.as_ref().as_ref().unwrap().bounds;
    let second = host.build_scene(viewport, 1.0, Some(true), 3);
    assert!(second.scene.hit_regions.pen_surface_at([placed.x + 4.0, placed.y + 4.0]), "the first drawn frame uses the placed bounds");
    assert!(!second.actions.iter().any(|a| matches!(a, UiAction::PressureCalibration { .. })), "an unchanged measurement is not reported again");
}

#[test]
fn a2_every_control_of_every_content_panel_has_an_accessible_name() {
    use accesskit::Action;
    use layer_ui::PanelKind;
    let vp = [1600., 1000.];
    let mut unnamed = Vec::new();
    for (seq, panel) in Panel::ALL.into_iter().filter(|panel| panel.kind() == PanelKind::Content).enumerate() {
        let mut session = test_session();
        p6_show_panel(&mut session, panel);
        let snapshot = apply_host_measurements(&mut session, vp, 1., 0);
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(snapshot, seq as u64);
        host.build_scene(vp, 1., Some(true), seq as u64);
        let tree = host.build_accessibility_tree();
        unnamed.extend(tree.nodes.iter()
            .filter(|(_, node)| [Action::Click, Action::Focus, Action::SetValue].into_iter().any(|action| node.supports_action(action)))
            .filter(|(_, node)| if node.role() == accesskit::Role::Splitter { node.orientation().is_none() } else { node.label().is_none_or(str::is_empty) && node.labelled_by().is_empty() })
            .map(|(id, node)| (panel, id.0, node.role(), node.author_id().map(str::to_owned))));
    }
    assert!(unnamed.is_empty(), "{unnamed:?}");
}

struct PrefsDialog { session: UiSession<DummyRenderer>, host: WorkspaceHost, snap: Arc<UiSnapshot>, t: u64 }

impl PrefsDialog {
    fn open(page: layer_ui::SettingsPage) -> Self {
        let mut session = test_session();
        session.dispatch(UiAction::OpenSettings { page }).unwrap();
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        let snap = snap_from(&mut session, None, 1);
        host.update_snapshot(snap.clone(), 0);
        host.build_scene([1200.0, 900.0], 1.0, Some(true), 0);
        Self { session, host, snap, t: 10_000_000 }
    }
    fn view(&self) -> &layer_ui::PreferencesView { self.snap.preferences.as_ref().as_ref().unwrap() }
    fn row(&self, id: layer_ui::PreferenceId) -> layer_ui::PreferenceRow {
        self.view().pages.iter().flat_map(|p| &p.groups).flat_map(|g| &g.rows).find(|r| r.id == id).unwrap().clone()
    }
    fn publish(&mut self, out: crate::UiEventOutcome) {
        self.t += 1_000_000;
        publish_dialog(&mut self.host, &mut self.session, out, &mut self.snap, self.t);
    }
    fn click(&mut self, node: accesskit::NodeId) {
        self.t += 1_000_000;
        click_dialog(&mut self.host, &mut self.session, node, &mut self.snap, self.t);
    }
    fn node(&mut self, node: accesskit::NodeId) -> accesskit::Node {
        node_center(&mut self.host, node);
        self.host.build_accessibility_tree().nodes.into_iter().find(|(id, _)| *id == node).map(|(_, n)| n).expect("mounted node")
    }
    fn pick_menu(&mut self, index: usize) {
        let item = self.host.active_menu_popup().expect("choice menu").items.iter().filter(|i| i.is_interactive()).nth(index).expect("menu row").clone();
        let at = self.host.menu_row_center(item.rect);
        let out = self.host.popup_pointer_click(at);
        self.publish(out);
    }
    fn saved(&self) -> layer_ui::Settings {
        let saved = self.session.state().requests.iter().rev().find_map(|r| match &r.kind {
            layer_ui::HostRequestKind::SaveSettings { settings } => Some((**settings).clone()),
            _ => None,
        }).expect("a settings save");
        assert_eq!(saved, self.session.state().settings, "the save carries the live settings");
        saved
    }
}

fn preference_value(kind: &layer_ui::PreferenceKind) -> String {
    use layer_ui::PreferenceKind as K;
    match kind {
        K::Switch { active } => active.to_string(),
        K::Choice { selected, .. } => selected.to_string(),
        K::Swatches { value, .. } => value.clone(),
        K::Number { value, .. } => value.to_string(),
        K::Info { .. } | K::Link { .. } | K::Action { .. } => String::new(),
    }
}

#[test]
fn every_preferences_control_edits_its_shared_setting_and_saves_it() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{ChoicePresentation as P, NumericKind, PreferenceKind as K, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut dialog = PrefsDialog::open(SettingsPage::Appearance);
    let mut covered = Vec::new();
    for page in [SettingsPage::Appearance, SettingsPage::Color, SettingsPage::Touch, SettingsPage::Input] {
        let tab = dialog.view().pages.iter().position(|p| p.id == page).unwrap();
        dialog.click(dialog_node(D::Pages, T::Option(tab)));
        assert_eq!(dialog.view().page, page);
        let rows: Vec<_> = dialog.view().pages.iter().filter(|p| p.id == page).flat_map(|p| &p.groups).flat_map(|g| &g.rows)
            .filter(|r| r.visible && r.enabled && !matches!(r.kind, K::Info { .. } | K::Link { .. } | K::Action { .. })).map(|r| r.id).collect();
        for id in rows {
            let row = dialog.row(id);
            let before = preference_value(&row.kind);
            let item = D::Preference(id);
            match &row.kind {
                K::Switch { .. } => dialog.click(dialog_node(item, T::Activate)),
                K::Choice { presentation: P::Dropdown, selected, options, .. } => {
                    let next = (*selected as usize + 1) % options.len();
                    dialog.click(dialog_node(item, T::Activate));
                    dialog.pick_menu(next);
                }
                K::Choice { selected, options, .. } => dialog.click(dialog_node(item, T::Option((*selected as usize + 1) % options.len()))),
                K::Swatches { swatches, selected, .. } => {
                    let preset = swatches.iter().enumerate().position(|(i, s)| i != *selected as usize && !s.custom && !s.value.is_empty()).unwrap();
                    dialog.click(dialog_node(item, T::Option(preset)));
                }
                K::Number { control, .. } if control.kind == NumericKind::Slider => {
                    let slider = dialog.node(dialog_node(item, T::Slider)).bounds().unwrap();
                    let at = [(slider.x0 + (slider.x1 - slider.x0) * 0.8) as f32, ((slider.y0 + slider.y1) * 0.5) as f32];
                    let down = dialog.host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, [1200.0, 900.0], dialog.t + 1);
                    let up = dialog.host.pointer_event(ContactPhase::Up, PointerButton::Primary, at, [1200.0, 900.0], dialog.t + 2);
                    let actions: Vec<_> = down.into_ui_actions().chain(up.into_ui_actions()).collect();
                    for action in actions { dialog.session.dispatch(action).unwrap(); }
                    dialog.publish(crate::UiEventOutcome::default());
                }
                K::Number { .. } => dialog.click(dialog_node(item, T::Step(1))),
                K::Info { .. } | K::Link { .. } | K::Action { .. } => unreachable!(),
            }
            let after = preference_value(&dialog.row(id).kind);
            assert_ne!(before, after, "{id:?} changes through its control");
            dialog.saved();
            covered.push(id);
            dialog.session.dispatch(UiAction::Preferences { action: layer_ui::PreferenceAction::Reset { id } }).unwrap();
            dialog.publish(crate::UiEventOutcome::default());
            assert_eq!(before, preference_value(&dialog.row(id).kind), "{id:?} starts from its default");
        }
    }
    use layer_ui::PreferenceId as I;
    for id in [I::Language, I::Theme, I::Transparency, I::DarkBase, I::LightBase, I::Accent, I::ZenShowCapy, I::ZenIcon, I::PhotoDepth,
        I::MissingProfile, I::PassThroughGroups, I::FingerDrawing, I::RotateWithTwoFingers, I::QuickPinchFit, I::QuickPinchRestore, I::Cursor,
        I::BrushOutline, I::Feedback, I::PredictionHorizon, I::EraserTool, I::EraserErase, I::WheelBehavior, I::PanSpeed, I::ZoomSpeed] {
        assert!(covered.contains(&id), "{id:?} is driven by the table");
    }
}

#[test]
fn set_08_custom_swatch_entry_slides_open_over_the_gtk_revealer_time() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{PreferenceId, PreferenceKind as K, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut dialog = PrefsDialog::open(SettingsPage::Appearance);
    let item = D::Preference(PreferenceId::DarkBase);
    let K::Swatches { swatches, .. } = dialog.row(PreferenceId::DarkBase).kind else { unreachable!() };
    let custom = swatches.iter().position(|s| s.custom).unwrap();
    dialog.click(dialog_node(item, T::Option(custom)));
    let start = dialog.t;
    let mut entry_at = |ms: u64| {
        dialog.host.build_scene([1200.0, 900.0], 1.0, Some(true), start + ms * 1_000_000);
        let bounds = node_bounds(&dialog.host, dialog_node(item, T::Field));
        [bounds.x, bounds.y]
    };
    let (opening, revealed, settled) = (entry_at(60), entry_at(250), entry_at(600));
    assert_ne!(opening, settled, "the entry is still sliding in 60 ms after Custom");
    assert_eq!(revealed, settled, "the entry has finished revealing after 250 ms");
}

#[test]
fn p1_custom_swatch_reveals_a_hex_entry_and_saves_only_the_typed_color() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{PreferenceId, PreferenceKind as K, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut dialog = PrefsDialog::open(SettingsPage::Appearance);
    let item = D::Preference(PreferenceId::DarkBase);
    let K::Swatches { swatches, value, .. } = dialog.row(PreferenceId::DarkBase).kind else { unreachable!() };
    let custom = swatches.iter().position(|s| s.custom).unwrap();
    let requests = dialog.session.state().requests.len();
    dialog.click(dialog_node(item, T::Option(custom)));
    assert!(matches!(dialog.row(PreferenceId::DarkBase).kind, K::Swatches { editing: true, value: ref now, .. } if *now == value), "the custom swatch only opens its entry");
    assert_eq!(dialog.session.state().requests.len(), requests, "opening the entry saves nothing");
    let entry = dialog.node(dialog_node(item, T::Field));
    assert_eq!(entry.label(), Some(swatches[custom].label.as_str()));
    dialog.click(dialog_node(item, T::Field));
    let out = dialog.host.key_event(&KeyPress { keysym: 0x61, utf8: "a".into(), modifiers: KeyModifiers { ctrl: true, ..Default::default() } }, dialog.t + 1);
    dialog.publish(out);
    for ch in "#123456".chars() {
        let out = key(&mut dialog.host, ch as u32, &ch.to_string(), dialog.t + 1);
        dialog.publish(out);
    }
    let out = key(&mut dialog.host, ctk::text_edit::KEYSYM_RETURN, "", dialog.t + 1);
    dialog.publish(out);
    assert!(matches!(dialog.row(PreferenceId::DarkBase).kind, K::Swatches { ref value, .. } if value == "#123456"));
    assert_eq!(dialog.saved().dark_base.to_string(), "#123456");
}

#[test]
fn p2_zen_icon_choices_are_icon_toggles() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{PreferenceId, SettingsPage, ZenIcon};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut dialog = PrefsDialog::open(SettingsPage::Appearance);
    let tile = dialog.node(dialog_node(D::Preference(PreferenceId::ZenIcon), T::Option(2))).bounds().unwrap();
    assert_eq!((tile.x1 - tile.x0, tile.y1 - tile.y0), (64.0, 64.0));
    let built = dialog.host.build_scene([1200.0, 900.0], 1.0, Some(true), dialog.t + 1);
    for (choice, _) in ZenIcon::CHOICES {
        assert!(built.scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { icon, rect, .. } if icon.as_str() == choice.icon() && rect.width == 48.0)), "{choice:?} icon");
    }
}

#[test]
fn a_dialog_sidebar_fades_to_its_backdrop_colour_when_the_window_loses_focus_and_back_when_it_returns() {
    let mut dialog = PrefsDialog::open(layer_ui::SettingsPage::Appearance);
    let theme = layer_ui_kit::CapyTheme::from_palette(&dialog.snap.settings.palette_for(layer_ui::Theme::Dark), true);
    let [active, backdrop] = [theme.palette.sidebar.0, theme.palette.sidebar_backdrop.0];
    assert_ne!(active, backdrop);
    let fills = |host: &mut WorkspaceHost, now: u64| -> Vec<[f32; 4]> {
        host.build_scene([1200.0, 900.0], 1.0, Some(true), now).scene.display_list.commands.iter()
            .filter_map(|cmd| match cmd { DrawCmd::QuadSdf { fill, .. } => Some(*fill), _ => None }).collect()
    };
    let between = |fills: &[[f32; 4]]| fills.iter().any(|fill| (0..3).all(|c| {
        let [low, high] = [active[c].min(backdrop[c]), active[c].max(backdrop[c])];
        fill[c] > low + 1e-4 && fill[c] < high - 1e-4
    }));
    let dimmed = |host: &mut WorkspaceHost, now: u64| {
        let built = host.build_scene([1200.0, 900.0], 1.0, Some(true), now);
        built.scene.display_list.commands.iter().any(|cmd| built.scene.effects.effective_opacity(cmd.effect()) == 0.5)
    };
    let state = control_state_ns();
    let opened = 2_000_000_000;
    let rest = fills(&mut dialog.host, opened);
    assert!(rest.contains(&active) && !rest.contains(&backdrop));
    assert!(!dimmed(&mut dialog.host, opened), "an active window dims nothing");

    assert!(dialog.host.set_window_active(false));
    let [start, mid, end] = [opened, opened + state / 2, opened + state + 1_000_000].map(|now| fills(&mut dialog.host, now));
    assert!(start.contains(&active), "the fade starts from the focused colour");
    assert!(between(&mid), "the sidebar is part way to its backdrop colour");
    assert!(end.contains(&backdrop) && !end.contains(&active));
    assert!(dimmed(&mut dialog.host, opened + state + 2_000_000), "the dialog header content dims to half");

    assert!(dialog.host.set_window_active(true));
    let back = opened + 20_000_000 + state;
    let [start, end] = [back, back + state + 1_000_000].map(|now| fills(&mut dialog.host, now));
    assert!(start.contains(&backdrop));
    assert!(end.contains(&active) && !end.contains(&backdrop));
    assert!(!dimmed(&mut dialog.host, back + state + 2_000_000));
    assert!(!dialog.host.set_window_active(true), "an unchanged focus is not a change");
}

#[test]
fn st_preference_rows_follow_gtk_titled_rows_and_the_sidebar_pill_spans_the_sidebar() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{PreferenceId, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut dialog = PrefsDialog::open(SettingsPage::Appearance);
    let form = layer_ui_kit::CapyTheme::light_default().metrics.form;
    let rect = |dialog: &mut PrefsDialog, item, target| {
        let layout = dialog.host.latest_layout();
        let part = crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart { item, target });
        layout.hits.iter().find_map(|(r, hit)| layout.parts.with_overlay(*hit, |p| (*p == part).then_some(*r)).flatten()).unwrap_or_else(|| panic!("{item:?} {target:?}"))
    };
    let title = rect(&mut dialog, D::Preference(PreferenceId::ZenIcon), T::Row);
    let tile = rect(&mut dialog, D::Preference(PreferenceId::ZenIcon), T::Option(0));
    assert_eq!(tile.y - title.y, form.image_row_top * 2.0 + layer_ui_kit::CAPY_METRICS.typography.body.line_height,
        "GTK's titled row: 12 px padding, the title, then 12 px before the tiles");
    let page = rect(&mut dialog, D::Pages, T::Option(0));
    let layout = dialog.host.latest_layout();
    let card = layout.hits.iter().find_map(|(r, hit)| layout.parts.with_overlay(*hit, |p| (*p == crate::overlays::OverlayPart::DialogCard).then_some(*r)).flatten()).unwrap();
    assert_eq!([page.x - card.x, card.x + form.sidebar_width(card.width) - page.max_x()], [form.nav_row_margin; 2],
        "the selected page pill spans the whole sidebar less its margins, as GTK's 6 px row margin does");
}

#[test]
fn p3_p4_numeric_preferences_use_their_kind_and_show_their_unit() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{PreferenceId, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut dialog = PrefsDialog::open(SettingsPage::Input);
    for (id, readout) in [(PreferenceId::PredictionHorizon, "16 ms"), (PreferenceId::PanSpeed, "1 ×"), (PreferenceId::ZoomSpeed, "1 ×")] {
        let slider = dialog.node(dialog_node(D::Preference(id), T::Slider));
        assert_eq!((slider.role(), slider.value()), (accesskit::Role::Slider, Some(readout)), "{id:?} is a slider with its unit like GTK's NumberControl");
    }
    let item = D::Preference(PreferenceId::PredictionHorizon);
    node_center(&mut dialog.host, dialog_node(item, T::Slider));
    let [minus, slider, plus] = [T::Step(-1), T::Slider, T::Step(1)].map(|target| node_bounds(&dialog.host, dialog_node(item, target)));
    assert!(minus.max_x() <= slider.x && slider.max_x() <= plus.x && (minus.y - slider.y).abs() < 0.5 && (plus.y - slider.y).abs() < 0.5,
        "the track holds minus, the slider and plus in one line: {minus:?} {slider:?} {plus:?}");
    let tree = dialog.host.build_accessibility_tree();
    assert!(tree.nodes.iter().any(|(id, _)| *id == dialog_node(item, T::Field)), "the value field heads the control like GTK's number-value button");
}

#[test]
fn p5_about_links_open_their_site() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{PreferenceId, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut dialog = PrefsDialog::open(SettingsPage::About);
    let link = dialog_node(D::Preference(PreferenceId::Website), T::Activate);
    assert_eq!(dialog.node(link).role(), accesskit::Role::Link);
    let at = node_center(&mut dialog.host, link);
    let out = dialog.host.pointer_click(at, [1200.0, 900.0], dialog.t + 1);
    assert!(out.ui_actions().any(|a| *a == UiAction::Invoke { command: CommandId::Website }));
}

#[test]
fn p6_secondary_click_on_a_preference_offers_reset_to_default() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{PreferenceAction, PreferenceId, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut dialog = PrefsDialog::open(SettingsPage::Appearance);
    dialog.click(dialog_node(D::Preference(PreferenceId::ZenShowCapy), T::Activate));
    let at = node_center(&mut dialog.host, dialog_node(D::Preference(PreferenceId::ZenShowCapy), T::Activate));
    assert!(dialog.host.secondary_click(at, dialog.t + 1).popup_changed, "the row opens its context menu");
    let reset = UiAction::Preferences { action: PreferenceAction::Reset { id: PreferenceId::ZenShowCapy } };
    let item = dialog.host.active_menu_popup().unwrap().items.iter().find(|i| i.action.as_ref() == Some(&reset)).expect("reset item").clone();
    assert!(item.label.starts_with("Reset to Default"), "{}", item.label);
    let at = dialog.host.menu_row_center(item.rect);
    let out = dialog.host.popup_pointer_click(at);
    dialog.publish(out);
    assert!(matches!(dialog.row(PreferenceId::ZenShowCapy).kind, layer_ui::PreferenceKind::Switch { active: true }));
}

#[test]
fn p7_profile_library_is_its_own_group_before_layers() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{PreferenceId, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut dialog = PrefsDialog::open(SettingsPage::Color);
    let library = dialog.node(dialog_node(D::ProfileLibrary, T::Activate)).bounds().unwrap();
    let groups = dialog.node(dialog_node(D::Preference(PreferenceId::PassThroughGroups), T::Activate)).bounds().unwrap();
    let missing = dialog.node(dialog_node(D::Preference(PreferenceId::MissingProfile), T::Activate)).bounds().unwrap();
    assert!(missing.y1 < library.y0 && library.y1 < groups.y0);
    let built = dialog.host.build_scene([1200.0, 900.0], 1.0, Some(true), dialog.t + 1);
    let heading = built.scene.text_runs_in_view().find(|(run, _)| &*run.text == "Layers").map(|(_, rect)| rect).expect("Layers heading");
    assert!(f64::from(heading.y) > library.y1, "the Layers heading follows the library group");
}

#[test]
fn p9_bare_search_fields_are_named_by_their_placeholder() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{PreferenceAction, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut dialog = PrefsDialog::open(SettingsPage::Touch);
    dialog.session.dispatch(UiAction::Preferences { action: PreferenceAction::OpenActionPicker { trigger: "touch.tap.2".into() } }).unwrap();
    dialog.publish(crate::UiEventOutcome::default());
    let name = dialog.view().shortcut_copy.search_actions.clone();
    assert_eq!(dialog.node(dialog_node(D::PickerSearch, T::Field)).label(), Some(name.as_ref()));
}

#[test]
fn p10_profile_manager_stacks_over_preferences() {
    use layer_ui::{saved_profiles::SavedProfileAction, SettingsPage};
    use layer_ui_kit::components::header::ids::page_dialog_node;
    let mut dialog = PrefsDialog::open(SettingsPage::Color);
    dialog.session.dispatch(UiAction::SavedProfile { action: SavedProfileAction::Manage }).unwrap();
    dialog.publish(crate::UiEventOutcome::default());
    let tree = dialog.host.build_accessibility_tree();
    let label = |layer| tree.nodes.iter().find(|(id, _)| *id == page_dialog_node(layer)).and_then(|(_, node)| node.label().map(str::to_owned));
    assert_eq!(label(0).as_deref(), Some(dialog.view().title.as_str()), "Preferences stays open beneath");
    assert_eq!(label(1).as_deref(), Some(&*dialog.snap.profile_manager.as_ref().unwrap().title), "the manager is the top dialog");
    let closed = key(&mut dialog.host, ctk::text_edit::KEYSYM_ESCAPE, "", dialog.t + 1);
    dialog.publish(closed);
    assert!(dialog.snap.profile_manager.is_none() && dialog.snap.preferences.is_some());
}

#[test]
fn p12_the_whole_preference_row_toggles_and_offers_reset() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{PreferenceAction, PreferenceId, PreferenceKind, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut dialog = PrefsDialog::open(SettingsPage::Color);
    let switch = dialog.node(dialog_node(D::Preference(PreferenceId::PassThroughGroups), T::Activate)).bounds().unwrap();
    let label = [(switch.x0 - 300.0) as f32, ((switch.y0 + switch.y1) * 0.5) as f32];
    let down = dialog.host.pointer_event(ContactPhase::Down, PointerButton::Primary, label, [1200.0, 900.0], dialog.t + 1);
    let mut actions: Vec<_> = down.into_ui_actions().collect();
    actions.extend(dialog.host.pointer_event(ContactPhase::Up, PointerButton::Primary, label, [1200.0, 900.0], dialog.t + 2).into_ui_actions());
    for action in actions { dialog.session.dispatch(action).unwrap(); }
    dialog.publish(crate::UiEventOutcome::default());
    assert!(matches!(dialog.row(PreferenceId::PassThroughGroups).kind, PreferenceKind::Switch { active: true }), "clicking the row label toggles like GTK's SwitchRow");
    dialog.click(dialog_node(D::Pages, T::Option(0)));
    let chip = dialog.node(dialog_node(D::Preference(PreferenceId::DarkBase), T::Option(0))).bounds().unwrap();
    let label = [(chip.x0 - 300.0) as f32, ((chip.y0 + chip.y1) * 0.5) as f32];
    assert!(dialog.host.secondary_click(label, dialog.t + 3).popup_changed, "the row label opens the context menu");
    let reset = UiAction::Preferences { action: PreferenceAction::Reset { id: PreferenceId::DarkBase } };
    assert!(dialog.host.active_menu_popup().unwrap().items.iter().any(|i| i.action.as_ref() == Some(&reset)));
}

#[test]
fn p13_the_custom_hex_entry_opens_focused_with_its_text_selected() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{PreferenceId, SettingsPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut dialog = PrefsDialog::open(SettingsPage::Appearance);
    let item = D::Preference(PreferenceId::LightBase);
    let layer_ui::PreferenceKind::Swatches { swatches, .. } = dialog.row(PreferenceId::LightBase).kind else { unreachable!() };
    dialog.click(dialog_node(item, T::Option(swatches.iter().position(|s| s.custom).unwrap())));
    assert_eq!(dialog.host.focused_a11y_node(), Some(dialog_node(item, T::Field)), "the entry takes focus");
    for ch in "#a0b0c0".chars() {
        let out = key(&mut dialog.host, ch as u32, &ch.to_string(), dialog.t + 1);
        dialog.publish(out);
    }
    let out = key(&mut dialog.host, ctk::text_edit::KEYSYM_RETURN, "", dialog.t + 1);
    dialog.publish(out);
    assert_eq!(dialog.saved().light_base.to_string(), "#a0b0c0", "typing replaces the selected text");
}

#[test]
fn shortcuts_search_escape_clears_its_own_query_before_closing() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::SettingsPage;
    use layer_ui_kit::components::form::FormTarget as T;
    let mut dialog = PrefsDialog::open(SettingsPage::Shortcuts);
    dialog.click(dialog_node(D::ShortcutSearch, T::Field));
    for ch in "undo".chars() {
        let out = key(&mut dialog.host, ch as u32, &ch.to_string(), dialog.t + 1);
        dialog.publish(out);
    }
    assert_eq!(dialog.view().shortcut_query, "undo");
    let out = key(&mut dialog.host, ctk::text_edit::KEYSYM_ESCAPE, "", dialog.t + 1);
    dialog.publish(out);
    assert!(dialog.session.state().settings_open, "Escape first clears the shortcut search, like GTK");
    assert_eq!(dialog.view().shortcut_query, "");
}

#[test]
fn p3_9_the_session_learns_a_menu_closed_on_the_next_frame_however_it_closed() {
    let viewport = [1200.0, 900.0];
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    let snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap, 1);
    host.build_scene(viewport, 1.0, Some(true), 2);
    let popup_open = |built: &crate::BuiltScene| built.chrome.map(|(_, facts, _)| facts.popup_open);
    assert!(host.open_menu_popup(layer_ui::ApplicationMenu::File, ctk_scene::Rect::new(80., 10., 35., 20.), 3));
    assert_eq!(popup_open(&host.build_scene(viewport, 1.0, Some(true), 4)), Some(true), "an opened menu is reported with the frame");
    assert_eq!(popup_open(&host.build_scene(viewport, 1.0, Some(true), 5)), None, "an unchanged fact is not reported again");
    host.dismiss_all_popups(&mut crate::UiEventOutcome::default());
    assert_eq!(popup_open(&host.build_scene(viewport, 1.0, Some(true), 6)), Some(false), "a dismissed menu is reported closed with the next frame");
}

#[test]
fn p3_10_a_file_drag_over_a_layer_row_still_redraws_chrome_a_new_snapshot_changed() {
    let mut h = A11yHarness::windows();
    p6_show_panel(&mut h.session, Panel::Stats);
    h.sync(vec![]);
    assert_eq!(h.tree().invocable("stroke-recording").1.label(), Some("Start stroke recording"));
    let layer = h.snap.document.layers.first().map(|row| row.id).expect("a layer row");
    let row = h.host.target_rect(TargetQuery::LayerRow(layer)).expect("the layer row is mounted");
    let (out, hint) = h.host.file_drag(crate::FileDrag::Hover, [row.x + row.width * 0.5, row.y + row.height * 0.5], Some(&["photo.png"]), Some((0, None)));
    assert!(out.needs_rebuild && hint.is_some_and(|hint| matches!(hint.target, layer_ui::FileDropTarget::Layer { .. })), "the drag hovers a layer row");
    let mut next = (*h.snap).clone();
    next.recording_button = layer_ui::snapshot::RecordingButton { phase: layer_ui::snapshot::RecordingPhase::Recording, saving: false };
    h.with_snapshot(Arc::new(next));
    assert_eq!(h.tree().invocable("stroke-recording").1.label(), Some("Stop stroke recording"),
        "the full rebuild requested with the drag draws chrome the new snapshot changed");
}


#[test]
fn g3_the_popup_fact_the_session_saw_equals_host_state_after_every_way_a_menu_closes() {
    let viewport = [1200.0, 900.0];
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap_from(&mut session, None, 1), 1);
    let mut seen = false;
    let mut t = 2;
    let settle = |host: &mut WorkspaceHost, out: crate::UiEventOutcome, seen: &mut bool, t: &mut u64, step: &str| {
        for op in &out.ops {
            if let AppOutputOp::Action(SessionCommand::Chrome { facts, .. }) = op { *seen = facts.popup_open; }
        }
        *t += 1;
        if let Some((_, facts, _)) = host.build_scene(viewport, 1.0, Some(true), *t).chrome { *seen = facts.popup_open; }
        assert_eq!(*seen, host.popup_open(), "after {step} the session's popup fact matches host state");
    };
    let open = |host: &mut WorkspaceHost, t: u64| assert!(host.open_menu_popup(layer_ui::ApplicationMenu::File, ctk_scene::Rect::new(80., 10., 35., 20.), t));
    type Close = fn(&mut WorkspaceHost, u64) -> crate::UiEventOutcome;
    let closes: [(&str, Close); 6] = [
        ("dismiss all", |host, _| { let mut out = crate::UiEventOutcome::default(); host.dismiss_all_popups(&mut out); out }),
        ("Escape", |host, t| key(host, ctk::text_edit::KEYSYM_ESCAPE, "", t)),
        ("transient dismiss", |host, _| host.dismiss_transient(None)),
        ("close menu", |host, _| { host.close_menu_popup(); crate::UiEventOutcome::default() }),
        ("pointer leave", |host, t| host.pointer_leave([1200.0, 900.0], t)),
        ("canvas focus", |host, t| host.focus_canvas(t)),
    ];
    for (step, close) in closes {
        t += 1;
        open(&mut host, t);
        settle(&mut host, crate::UiEventOutcome::default(), &mut seen, &mut t, "opening a menu");
        t += 1;
        let out = close(&mut host, t);
        settle(&mut host, out, &mut seen, &mut t, step);
    }
}

#[test]
fn uc5_every_icon_the_workspace_and_preferences_paint_is_in_the_bundle() {
    use layer_ui::{CustomizationAction, PreferenceAction};
    ctk::with_shared_measurer(|measurer| measurer.fonts().wait_until_ready());
    let icons = layer_ui_kit::capy_icons();
    let viewport = [1440., 900.];
    let mut missing = std::collections::BTreeSet::new();
    for preset in [WorkspacePreset::Painter, WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], preset);
        for panel in Panel::ALL {
            let _ = session.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel, visible: true } });
        }
        session.dispatch(UiAction::Invoke { command: CommandId::Settings }).unwrap();
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        let pages: Vec<_> = apply_host_measurements(&mut session, viewport, 1., 1).preferences.as_ref().as_ref()
            .map(|view| view.pages.iter().map(|page| page.id).collect()).unwrap_or_default();
        assert!(!pages.is_empty(), "Preferences opened");
        for page in pages {
            session.dispatch(UiAction::Preferences { action: PreferenceAction::Page { page } }).unwrap();
            host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
            for dark in [false, true] {
                let (frame, _) = host.build_scene_with_inventory(viewport, 1., Some(dark), 0);
                missing.extend(frame.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                    DrawCmd::Icon { icon, .. } if icons.resolve(*icon).is_none() => Some(icon.as_str()),
                    _ => None,
                }));
            }
        }
    }
    assert!(missing.is_empty(), "painted icons missing from the bundle: {missing:?}");
}

#[test]
fn bs8_the_wide_brush_settings_rail_is_gtks_fixed_sidebar_pane() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::BrushSettingsAction;
    use layer_ui_kit::components::form::FormTarget as T;
    let viewport = [1200.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    let measure = built.actions.iter().find(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Measure { .. } })).unwrap().clone();
    session.dispatch(measure).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);
    assert!(!session.state().brush_settings.as_ref().unwrap().narrow, "a wide brush settings panel");
    let layout = host.latest_layout();
    let entry = layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part|
        (*part == crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart { item: DialogItem::Brush(B::Sections), target: T::Option(0) })).then_some(*rect)).flatten())
        .expect("a section entry");
    let margin = layer_ui_kit::CapyTheme::light_default().metrics.form.nav_row_margin;
    assert!((entry.width - (layer_ui::BRUSH_SETTINGS_SIDEBAR_WIDTH - margin * 2.0)).abs() < 0.5, "sections fill GTK's 176 px rail: {entry:?}");
}

#[test]
fn bs9_the_narrow_brush_settings_rail_stays_above_the_scrolling_form() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::BrushSettingsAction;
    use layer_ui_kit::components::form::FormTarget as T;
    let viewport = [412.0, 860.0];
    let mut session = test_session();
    session.set_viewport(viewport, [412, 860]).unwrap();
    session.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    let mut host = WorkspaceHost::new();
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    if let Some(measure) = built.actions.iter().find(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Measure { .. } })).cloned() {
        session.dispatch(measure).unwrap();
    }
    snap = snap_from(&mut session, Some(&snap), 1_000_000);
    host.update_snapshot(snap.clone(), 1_000_000);
    for step in 0..20 { host.build_scene(viewport, 1.0, Some(true), 1_000_000 + step * 20_000_000); }
    let view = session.state().brush_settings.clone().unwrap();
    assert!(view.narrow || view.phone, "a narrow brush settings panel");
    let rect = |host: &WorkspaceHost, wanted: &dyn Fn(&crate::overlays::OverlayPart) -> bool| {
        let layout = host.latest_layout();
        layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part| wanted(part).then_some(*rect)).flatten())
    };
    let search = |part: &crate::overlays::OverlayPart| *part == crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart { item: DialogItem::Brush(B::Search), target: T::Field });
    let before = rect(&host, &search).expect("the rail search field");
    let body = rect(&host, &|part| matches!(part, crate::overlays::OverlayPart::DialogBody(_))).expect("the scrolling form");
    assert!(body.y >= before.max_y(), "the form scrolls below the rail: {body:?} {before:?}");
    host.scroll_event([body.x + body.width * 0.5, body.y + 40.0], [0.0, 200.0], 2_000_000_000);
    for step in 0..20 { host.build_scene(viewport, 1.0, Some(true), 2_000_000_001 + step * 20_000_000); }
    assert_eq!(rect(&host, &search), Some(before), "the search field stays put while the form scrolls");
}

#[test]
fn bs1_brush_settings_pen_section_edits_and_resets_each_input_curve() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushSettingsAction, BrushSettingsSection, CurveEditorAction};
    use layer_ui_kit::components::form::FormTarget as T;
    let node = |item, target| dialog_node(DialogItem::Brush(item), target);
    let viewport = [1200.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    let measure = built.actions.iter().find(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Measure { .. } })).unwrap().clone();
    session.dispatch(measure).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);
    let view = session.state().brush_settings.clone().unwrap();
    let pen = view.sections.iter().position(|group| group.section == BrushSettingsSection::Pen).expect("a Pen section");
    click_dialog(&mut host, &mut session, node(B::Sections, T::Option(pen)), &mut snap, 2_000_000);
    let input = session.state().brush_settings.as_ref().unwrap().pen.active.first().expect("an active pen input").clone();
    let pen_curve = |session: &UiSession<DummyRenderer>| session.state().brush_settings.as_ref().unwrap().pen.active.iter()
        .find(|active| active.input == input.input).unwrap().curve.points.clone();
    let at = node_center(&mut host, node(B::Curve(input.input), T::Surface));
    let to = [at[0] + 12.0, at[1] - 30.0];
    let mut actions: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, viewport, 3_000_000).into_ui_actions().collect();
    actions.extend(host.pointer_event(ContactPhase::Move, PointerButton::Primary, to, viewport, 3_100_000).into_ui_actions());
    actions.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, to, viewport, 3_200_000).into_ui_actions());
    assert!(actions.iter().any(|a| matches!(a,
        UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::CurveEditor { target, action: CurveEditorAction::Contact { .. } } if *target == input.curve_target))),
        "the pen curve takes the drag: {actions:?}");
    for action in actions { session.dispatch(action).unwrap(); }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 4_000_000);
    assert_ne!(pen_curve(&session), input.curve.points, "the drag edits the pen curve");
    click_dialog(&mut host, &mut session, node(B::Curve(input.input), T::Activate), &mut snap, 5_000_000);
    assert_eq!(pen_curve(&session), input.curve.points, "the curve resets");
}

#[test]
fn pc1_pc3_calibration_resets_from_the_footer_lead_and_tilt_puts_sensitivity_and_direction_on_one_row() {
    use crate::calibration::CalibrationItem as C;
    use crate::dialogs::DialogItem;
    use layer_ui::{CurveEditorAction, CurveEditorTarget};
    use layer_ui_kit::components::form::FormTarget as T;
    let node = |item| dialog_node(DialogItem::Calibration(item), T::Activate);
    let bounds = |host: &WorkspaceHost, id| host.build_accessibility_tree().nodes.iter().find(|(n, _)| *n == id).and_then(|(_, n)| n.bounds())
        .unwrap_or_else(|| panic!("{id:?} is mounted"));
    let mut session = test_session();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    open_calibration(&mut host, &mut session, &mut snap, CommandId::PenTilt, 1_000_000);
    let [reset, cancel, apply] = [C::Reset, C::Cancel, C::Apply].map(|item| bounds(&host, node(item)));
    let panel = snap.tilt_calibration.as_ref().as_ref().unwrap().panel.bounds;
    assert!(reset.x0 < f64::from(panel.x + panel.width * 0.25) && reset.x1 < cancel.x0 && cancel.x1 < apply.x0 && (reset.y0 - apply.y0).abs() < 1.0,
        "Reset leads the footer and Cancel, Apply trail it: {reset:?} {cancel:?} {apply:?}");
    let reset_actions = click_actions(&mut host, node(C::Reset), 2_000_000);
    assert_eq!(reset_actions, [UiAction::CurveEditor { target: CurveEditorTarget::Tilt, action: CurveEditorAction::Reset }]);
    let [sensitivity, axes] = [C::Sensitivity, C::Axes].map(|item| bounds(&host, dialog_node(DialogItem::Calibration(item), T::Option(0))));
    assert!((sensitivity.y0 - axes.y0).abs() < 1.0 && sensitivity.x1 < axes.x0 && axes.x1 > f64::from(panel.x + panel.width * 0.75),
        "sensitivity and direction share one row with direction at its end: {sensitivity:?} {axes:?}");
}

#[test]
fn ex6_conversion_is_a_collapsed_expander_row_that_reveals_the_intent() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{ExportDialogCapabilities, ExportDialogContext, ExportFormat, ExportPresets};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
    let id = session.state().requests.last().unwrap().id;
    let source = session.capture_project_export(id).unwrap();
    let capabilities = ExportDialogCapabilities { formats: vec![ExportFormat::Png], profile_import: false };
    session.begin_export_dialog(id, ExportDialogContext::new(source, capabilities, Vec::new()), ExportPresets::default()).unwrap();
    session.dispatch(UiAction::ExportDialog { id, action: layer_ui::ExportDialogAction::Navigate { page: layer_ui::ExportDialogPage::Color } }).unwrap();
    assert!(session.export_dialog().unwrap().view.show_conversion);
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 1);
    for step in 0..30 { host.build_scene([1200.0, 900.0], 1.0, Some(true), 1 + step * 20_000_000); }
    let shown = |host: &WorkspaceHost, item| {
        let layout = host.latest_layout();
        layout.hits.iter().any(|(_, hit)| layout.parts.with_overlay(*hit, |part|
            matches!(part, crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart { item: shown, .. }) if *shown == item)).unwrap_or(false))
    };
    let bottom = |host: &mut WorkspaceHost, t: u64| {
        host.scroll_event([600.0, 450.0], [0.0, 10_000.0], t);
        for step in 0..30 { host.build_scene([1200.0, 900.0], 1.0, Some(true), t + 1 + step * 20_000_000); }
    };
    bottom(&mut host, 100_000_000);
    assert!(shown(&host, D::ExportConversion) && !shown(&host, D::ExportIntent), "Conversion starts collapsed with Intent inside");
    click_dialog(&mut host, &mut session, dialog_node(D::ExportConversion, T::Activate), &mut snap, 1_000_000_000);
    assert!(session.export_dialog().unwrap().view.conversion_open);
    let arrow = |host: &mut WorkspaceHost, t: u64| {
        let chevron = ctk_scene::IconId::intern("layer-chevron-down-symbolic");
        let built = host.build_scene([1200.0, 900.0], 1.0, Some(true), t);
        let turns = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::Icon { icon, rotation, .. } if *icon == chevron => { let [cos, sin] = rotation.shader_basis(); Some(sin.atan2(cos + 1.0).to_degrees().abs()) }
            _ => None,
        });
        turns.into_iter().fold(0.0, f32::max)
    };
    let rotation = layer_ui_kit::CAPY_METRICS.motion.rotation();
    assert_eq!((rotation.duration.as_millis(), rotation.curve), (200, layer_ui_kit::CAPY_METRICS.motion.ease_out_quad));
    for ms in [0u64, 40, 100, 160, 200, 400] {
        let expected = 180.0 * rotation.progress(ms * 1_000_000).unwrap_or(1.0);
        let turned = arrow(&mut host, 1_000_000_000 + ms * 1_000_000);
        assert!((turned - expected).abs() < 1.0, "the arrow is turned {turned} degrees at {ms} ms, not {expected}");
    }
    bottom(&mut host, 2_000_000_000);
    assert!(shown(&host, D::ExportIntent), "expanding Conversion shows the intent row");
}

#[test]
fn ex7_preset_operations_show_their_help_as_tooltips_and_a_failed_status_is_red() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{ColorFeatureError, ExportDialogAction, ExportDialogCapabilities, ExportDialogContext, ExportDialogPage, ExportDialogPresetOperation, ExportFormat, ExportPresets};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
    let id = session.state().requests.last().unwrap().id;
    let source = session.capture_project_export(id).unwrap();
    let capabilities = ExportDialogCapabilities { formats: vec![ExportFormat::Png], profile_import: false };
    session.begin_export_dialog(id, ExportDialogContext::new(source, capabilities, Vec::new()), ExportPresets::default()).unwrap();
    for action in [ExportDialogAction::Navigate { page: ExportDialogPage::Presets }, ExportDialogAction::Profile { result: Err(ColorFeatureError::ProfileMissing) },
        ExportDialogAction::BeginPreset { operation: ExportDialogPresetOperation::Save }] {
        session.dispatch(UiAction::ExportDialog { id, action }).unwrap();
    }
    let view = &session.export_dialog().unwrap().view;
    assert!(view.preset_error);
    let (help, status) = (view.copy.save_preset_help.to_string(), view.preset_status.clone().unwrap());
    let viewport = [1200.0, 900.0];
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap_from(&mut session, None, 1), 1);
    let mut built = None;
    for step in 0..30 { built = Some(host.build_scene(viewport, 1.0, Some(false), 1 + step * 20_000_000)); }
    let built = built.unwrap();
    let ink = built.scene.text_runs_in_view().find(|(run, _)| *run.text == *status).map(|(run, _)| run.color).expect("status row painted");
    let error = layer_ui_kit::CapyTheme::light_default().palette.destructive;
    assert_eq!(ink, error.0, "a failed preset status is GTK's .error row");
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);
    let layout = host.latest_layout();
    let save = layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part|
        (*part == crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart { item: D::ExportPresetOperation(0), target: T::Activate })).then_some(*rect)).flatten())
        .expect("save operation row");
    let point = [save.x + save.width * 0.5, save.y + save.height * 0.5];
    let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let now = 2_000_000_000;
    host.presented_hover(Some((point, mouse, ctk::KeyModifiers::default())), now);
    host.tick_timers(now + ctk::TOOLTIP_DELAY_NS);
    let popup = host.active_tooltip_popup().expect("help tooltip on the save operation");
    assert!(matches!(&popup.kind, ctk::PopupKind::Tooltip(tip) if *tip.text == *help), "{:?}", popup.kind);
}

#[test]
fn grp1_export_puts_spin_rows_below_their_cards_and_presets_as_button_rows() {
    use crate::dialogs::DialogItem as D;
    use layer_ui::{ExportDialogAction, ExportDialogCapabilities, ExportDialogContext, ExportDialogPage, ExportFormat, ExportPresets};
    use layer_ui_kit::components::form::FormTarget as T;
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
    let id = session.state().requests.last().unwrap().id;
    let source = session.capture_project_export(id).unwrap();
    let capabilities = ExportDialogCapabilities { formats: vec![ExportFormat::Jpeg, ExportFormat::Png], profile_import: false };
    session.begin_export_dialog(id, ExportDialogContext::new(source, capabilities, Vec::new()), ExportPresets::default()).unwrap();
    session.dispatch(UiAction::ExportDialog { id, action: ExportDialogAction::Edit { action: layer_ui::ExportDraftAction::Format(ExportFormat::Jpeg) } }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    let hit = |host: &WorkspaceHost, item, target| {
        let layout = host.latest_layout();
        layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, |part|
            (*part == crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart { item, target })).then_some(*rect)).flatten())
    };
    let top = |host: &mut WorkspaceHost, session: &mut UiSession<DummyRenderer>, snap: &mut Arc<UiSnapshot>, t: u64, parts: &[(D, T)]| {
        *snap = snap_from(session, Some(snap), t);
        host.update_snapshot(snap.clone(), t);
        for step in 0..30 { host.build_scene([1200.0, 900.0], 1.0, Some(true), t + step * 20_000_000); }
        parts.iter().map(|(item, target)| hit(host, *item, *target).unwrap_or_else(|| panic!("{item:?}"))).collect::<Vec<_>>()
    };
    let shown = |session: &UiSession<DummyRenderer>| { let view = &session.export_dialog().unwrap().view; [view.show_quality, view.preset_save] };
    assert!(shown(&session)[0], "JPEG shows the quality row");
    let root = top(&mut host, &mut session, &mut snap, 1_000_000, &[(D::ExportFormat, T::Row), (D::ExportQuality, T::Field)]);
    assert!(root[1].y > root[0].y && hit(&host, D::ExportQuality, T::Row).is_none(), "quality is GTK's spin control below the delivery card: {root:?}");
    for action in [ExportDialogAction::Navigate { page: ExportDialogPage::Size },
        ExportDialogAction::Edit { action: layer_ui::ExportDraftAction::Resolution(layer_ui::ExportResolution::Ppi(144)) }] {
        session.dispatch(UiAction::ExportDialog { id, action }).unwrap();
    }
    let size = top(&mut host, &mut session, &mut snap, 2_000_000, &[(D::ExportResolution, T::Row), (D::ExportPpi, T::Field)]);
    assert!(size[1].y > size[0].y && hit(&host, D::ExportPpi, T::Row).is_none(), "PPI is a spin control below the size card: {size:?}");
    session.dispatch(UiAction::ExportDialog { id, action: ExportDialogAction::Navigate { page: ExportDialogPage::Presets } }).unwrap();
    assert!(shown(&session)[1]);
    let [button, row]: [_; 2] = top(&mut host, &mut session, &mut snap, 3_000_000, &[(D::ExportPresetOperation(0), T::Activate), (D::ExportPreset, T::Row)])
        .try_into().unwrap();
    assert!((button.width - row.width).abs() < 1.0, "preset operations are full-width button rows: {button:?} {row:?}");
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ClaimDevice { Mouse, Finger, Pen }

#[derive(Clone, Copy, Debug)]
enum ClaimGesture { Tap, DoubleTap, Hold, Secondary, Drag([f32; 2]), Jitter([f32; 2]), Hover([f32; 2]) }

#[derive(Clone, Copy, Debug, PartialEq)]
enum ClaimScene { Workspace, Roomy, Palettes, PalettesRoomy, Bubble, DrawerRail, Drawer, Settings, PhonePage, Sheet, Form(FormScene), Audit(&'static str) }

#[derive(Clone, Copy, Debug, PartialEq)]
enum FormScene { Preferences(layer_ui::SettingsPage), BrushSettings, Calibration }

const FORM_SCENES: [FormScene; 6] = [FormScene::Preferences(layer_ui::SettingsPage::Appearance), FormScene::Preferences(layer_ui::SettingsPage::Color),
    FormScene::Preferences(layer_ui::SettingsPage::Touch), FormScene::Preferences(layer_ui::SettingsPage::Input), FormScene::BrushSettings, FormScene::Calibration];

fn form_scene(scene: FormScene) -> (ClaimScene, Arc<UiSnapshot>, [f32; 2]) {
    let viewport = match scene { FormScene::Preferences(_) => [1440.0, 360.0], FormScene::BrushSettings => [1000.0, 500.0], FormScene::Calibration => [1440.0, 220.0] };
    let mut session = test_session_with_preset(Platform::Gtk, [viewport[0] as u32, viewport[1] as u32], WorkspacePreset::Illustrator);
    session.dispatch(match scene {
        FormScene::Preferences(page) => UiAction::OpenSettings { page },
        FormScene::BrushSettings => UiAction::Invoke { command: CommandId::EditBrush },
        FormScene::Calibration => UiAction::Invoke { command: CommandId::PenPressure },
    }).unwrap();
    let snap = apply_host_measurements(&mut session, viewport, 1., 5);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap.clone(), 0);
    for action in host.build_scene(viewport, 1.0, Some(true), 1).actions.into_iter().filter(|a| matches!(a,
        UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Measure { .. } }
        | UiAction::PressureCalibration { action: layer_ui::PressureCalibrationAction::Measure { .. } })) {
        session.dispatch(action).unwrap();
    }
    (ClaimScene::Form(scene), snap_from(&mut session, Some(&snap), 6), viewport)
}

#[derive(Debug, Default)]
struct ClaimSeen { down_actions: Vec<String>, actions: Vec<String>, menu: bool, menu_key: String, menu_items: Vec<ctk::PopupItemSpec<UiAction>>, scrolled: bool, scroll_travel: f32, dragging: bool, window_move: bool, swipe: bool, down_consumed: bool, held_cursor: Option<ctk_scene::CursorIcon>, settled: bool, menu_surfaces: Vec<Option<u64>> }

impl ClaimSeen {
    fn note_menu(&mut self, host: &WorkspaceHost) {
        self.menu |= host.active_menu_popup().is_some();
        if let Some(popup) = host.active_menu_popup() {
            self.menu_key = format!("{:?}", popup.kind);
            self.menu_items = popup.items.iter().map(|item| (**item).clone()).collect();
        }
    }
    fn acted(&self, needle: &str) -> bool { self.actions.iter().any(|a| a.contains(needle)) }
    fn moved_panel(&self) -> bool { self.actions.iter().any(|a| a.contains("DragWorkspace") && a.contains("phase: Move")) }
    fn reordered(&self) -> bool { self.acted("MoveLayer") || self.acted("Layer { action: Drop") || self.acted("LayerDropPreview") }
    fn menu_or_request(&self) -> bool { self.menu || self.acted("ContextMenu") }
    fn layer_menu(&self) -> bool { self.acted("LayerContextMenu") && !self.menu_key.contains("Context { workspace") }
    fn context_menu(&self, target: &str) -> bool { self.menu_key.contains("Context { workspace") && self.menu_key.contains(target) }
    fn still(&self) -> bool { !self.moved_panel() && !self.window_move && !self.scrolled }
    fn released_once(&self) -> bool {
        let activation = |a: &&String| !a.starts_with("DragWorkspace");
        !self.down_actions.iter().any(|a| activation(&a)) && self.actions.iter().any(|a| activation(&a))
    }
}

struct ClaimRig { scenes: Vec<(ClaimScene, Arc<UiSnapshot>, [f32; 2])>, scale: f32, policy: ctk::GesturePolicy }

impl ClaimRig {
    fn host(&self, scene: ClaimScene) -> WorkspaceHost {
        let mut host = WorkspaceHost::new();
        host.set_gesture_policy(self.policy);
        let (snap, viewport) = self.scene(scene);
        host.update_snapshot(snap, 0);
        let _ = host.build_scene(viewport, self.scale, Some(true), 1);
        let _ = host.build_scene(viewport, self.scale, Some(true), 600_000_000);
        host
    }
    fn scene(&self, scene: ClaimScene) -> (Arc<UiSnapshot>, [f32; 2]) {
        self.scenes.iter().find(|(s, ..)| *s == scene).map(|(_, snap, viewport)| (snap.clone(), *viewport)).expect("scene")
    }
    fn swiped(host: &WorkspaceHost) -> bool {
        let layout = host.latest_layout();
        layout.hits.iter().any(|(_, hit)| matches!(layout.parts.panel(*hit), Some((_, crate::panels::PanelPart::LayerSwipeAction { .. }))))
    }
    fn run(&self, scene: ClaimScene, device: ClaimDevice, gesture: ClaimGesture, at: [f32; 2]) -> ClaimSeen {
        let mut host = self.host(scene);
        let vp = self.scene(scene).1;
        let start = host.live_scroll_offsets();
        let mut seen = ClaimSeen::default();
        let mut t = 1_000_000_000u64;
        let send = |host: &mut WorkspaceHost, phase: ContactPhase, pos: [f32; 2], t: u64| match device {
            ClaimDevice::Mouse | ClaimDevice::Finger | ClaimDevice::Pen if phase == ContactPhase::Down => {
                let source = match device {
                    ClaimDevice::Mouse => ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary },
                    ClaimDevice::Finger => ctk::PointerSource::Touch { id: 5 },
                    ClaimDevice::Pen => ctk::PointerSource::Pen { tool_id: 0 },
                };
                let grant = ctk::PressGrant::from_native_boundary(ctk::PressAuthority::new(1, t).with_native_serial(0, t as u32));
                host.dispatch_pointer(ctk::PointerEvent::from_source(source, ctk::PointerPhase::Down, pos, vp, t).with_press_grant(Some(grant)))
            }
            ClaimDevice::Mouse => host.pointer_event(phase, PointerButton::Primary, pos, vp, t),
            ClaimDevice::Finger => host.touch_event(5, phase, pos, vp, t),
            ClaimDevice::Pen => host.pen_event(phase, pos, vp, t),
        };
        let record = |seen: &mut ClaimSeen, out: crate::UiEventOutcome, down: bool| {
            seen.window_move |= out.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(ctk::WindowCommand::StartMove(_))));
            let names: Vec<String> = out.ui_actions().map(|a| format!("{a:?}").chars().take(90).collect()).collect();
            if down { seen.down_consumed = out.consumed; seen.down_actions.extend(names.iter().cloned()); }
            seen.actions.extend(names);
        };
        match gesture {
            ClaimGesture::Tap | ClaimGesture::DoubleTap => {
                for _ in 0..if matches!(gesture, ClaimGesture::Tap) { 1 } else { 2 } {
                    let out = send(&mut host, ContactPhase::Down, at, t);
                    record(&mut seen, out, true);
                    let out = send(&mut host, ContactPhase::Up, at, t + 40_000_000);
                    record(&mut seen, out, false);
                    t += 120_000_000;
                }
            }
            ClaimGesture::Hover(delta) => {
                let out = send(&mut host, ContactPhase::Down, at, t);
                record(&mut seen, out, true);
                let out = send(&mut host, ContactPhase::Up, at, t + 40_000_000);
                record(&mut seen, out, false);
                t += 600_000_000;
                let _ = host.build_scene(vp, self.scale, Some(true), t);
                seen.menu_surfaces.push(host.popup_surface(ctk::PopupSlot::Menu, None, self.scale).map(|spec| spec.id));
                let _ = host.pointer_hover(Some([at[0] + delta[0], at[1] + delta[1]]), t + 1);
                for _ in 0..60 {
                    t += 8_000_000;
                    let _ = host.build_scene(vp, self.scale, Some(true), t);
                    seen.menu_surfaces.push(host.popup_surface(ctk::PopupSlot::Menu, None, self.scale).map(|spec| spec.id));
                }
                seen.settled = !host.has_active_transitions();
            }
            ClaimGesture::Jitter(delta) => {
                let out = send(&mut host, ContactPhase::Down, at, t);
                record(&mut seen, out, true);
                let to = [at[0] + delta[0], at[1] + delta[1]];
                let out = send(&mut host, ContactPhase::Move, to, t + 20_000_000);
                record(&mut seen, out, false);
                let out = send(&mut host, ContactPhase::Up, to, t + 40_000_000);
                record(&mut seen, out, false);
            }
            ClaimGesture::Hold => {
                let out = send(&mut host, ContactPhase::Down, at, t);
                record(&mut seen, out, true);
                let due = host.next_timer_ns().unwrap_or(t + 1_000_000_000).max(t + ctk::LONG_PRESS_NS);
                let out = host.tick_timers(due);
                record(&mut seen, out, false);
                seen.note_menu(&host);
                let out = send(&mut host, ContactPhase::Up, at, due + 1);
                record(&mut seen, out, false);
            }
            ClaimGesture::Secondary => {
                let out = host.secondary_click(at, t);
                record(&mut seen, out, true);
            }
            ClaimGesture::Drag(delta) => {
                let out = send(&mut host, ContactPhase::Down, at, t);
                record(&mut seen, out, true);
                for step in 1..=12 {
                    let f = step as f32 / 12.0;
                    t += 8_000_000;
                    let out = send(&mut host, ContactPhase::Move, [at[0] + delta[0] * f, at[1] + delta[1] * f], t);
                    record(&mut seen, out, false);
                }
                seen.dragging = host.has_active_drag();
                seen.held_cursor = Some(host.desired_cursor());
                seen.scrolled = host.live_scroll_offsets() != start;
                let out = send(&mut host, ContactPhase::Up, [at[0] + delta[0], at[1] + delta[1]], t + 8_000_000);
                record(&mut seen, out, false);
                for settle in [100_000_000, 600_000_000] { let _ = host.build_scene(vp, self.scale, Some(true), t + settle); }
                seen.swipe = Self::swiped(&host);
                seen.settled = !host.has_active_transitions();
            }
        }
        seen.note_menu(&host);
        let end = host.live_scroll_offsets();
        seen.scrolled |= end != start;
        seen.scroll_travel = end.iter().zip(&start).map(|(a, b)| (a - b).abs()).sum();
        seen
    }
}

fn claim_probe_points(host: &WorkspaceHost, r: ctk_scene::Rect) -> Vec<(String, [f32; 2])> {
    let (l, t, rr, b) = (r.x + 1.5, r.y + 1.5, r.x + r.width - 1.5, r.y + r.height - 1.5);
    let (cx, cy) = (r.x + r.width * 0.5, r.y + r.height * 0.5);
    let mut points: Vec<(String, [f32; 2])> = [("centre", [cx, cy]), ("top-left", [l, t]), ("top-right", [rr, t]), ("bottom-left", [l, b]),
        ("bottom-right", [rr, b]), ("top edge", [cx, t]), ("bottom edge", [cx, b]), ("left edge", [l, cy]), ("right edge", [rr, cy])]
        .into_iter().map(|(name, at)| (name.to_string(), at)).collect();
    let inside = |c: &ctk_scene::Rect| c.width * c.height < r.width * r.height && c.x >= r.x - 0.5 && c.y >= r.y - 0.5
        && c.x + c.width <= r.x + r.width + 0.5 && c.y + c.height <= r.y + r.height + 0.5;
    let children: Vec<ctk_scene::Rect> = host.latest_layout().hits.iter().map(|(c, _)| *c).filter(inside).collect();
    for vertical in [false, true] {
        let (line, lo, hi) = if vertical { (cx, r.y, r.y + r.height) } else { (cy, r.x, r.x + r.width) };
        let mut spans: Vec<[f32; 2]> = children.iter().filter(|c| if vertical { c.x <= line && line < c.x + c.width } else { c.y <= line && line < c.y + c.height })
            .map(|c| if vertical { [c.y, c.y + c.height] } else { [c.x, c.x + c.width] }).collect();
        spans.sort_by(|p, q| p[0].total_cmp(&q[0]));
        let mut edge = lo;
        for span in spans.into_iter().chain([[hi, hi]]) {
            if span[0] - edge >= 3.0 {
                let mid = (edge + span[0]) * 0.5;
                points.push((format!("gap {}@{mid:.0}", if vertical { "y" } else { "x" }), if vertical { [line, mid] } else { [mid, line] }));
            }
            edge = edge.max(span[1]);
        }
    }
    points
}

fn claim_rig() -> ClaimRig {
    use ClaimScene::{Bubble, Drawer, DrawerRail, Palettes, PalettesRoomy, Roomy, Settings, Workspace};
    let viewport = [1440.0, 720.0];
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 720], WorkspacePreset::Illustrator);
    let base = apply_host_measurements(&mut session, viewport, 1., 1);
    let workspace = {
        let mut snap = (*snap_with_n_layers(&base, 40)).clone();
        let mut document = (*snap.document).clone();
        document.layers = document.layers.iter().cloned().map(|mut layer| {
            layer.swipe_actions = vec![layer_ui::LayerSwipeAction { id: "delete", label: Arc::from("Delete"), enabled: true, action: LayerAction::Delete { id: layer.id } }];
            layer
        }).collect();
        snap.document = Arc::new(document);
        Arc::new(snap)
    };
    let mut scenes = vec![(Workspace, workspace.clone(), viewport)];
    let roomy_viewport = [1440.0, 1100.0];
    let mut roomy = test_session_with_preset(Platform::Gtk, [1440, 1100], WorkspacePreset::Illustrator);
    scenes.push((Roomy, apply_host_measurements(&mut roomy, roomy_viewport, 1., 1), roomy_viewport));
    let palettes = |session: &mut UiSession<DummyRenderer>, vp: [f32; 2]| {
        let group = session.state().workspace.layout.panel_group(Panel::Palettes).expect("palettes group");
        session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Palettes }).unwrap();
        apply_host_measurements(session, vp, 1., 2)
    };
    scenes.push((PalettesRoomy, palettes(&mut roomy, roomy_viewport), roomy_viewport));
    let grab = layer_ui::BubbleGrab::Variant { variant: layer_ui::ToolVariant::BrushPreset { id: 1 } };
    for (phase, position) in [(ContactPhase::Down, [120., 200.]), (ContactPhase::Move, [700., 360.]), (ContactPhase::Up, [700., 360.])] {
        session.dispatch(UiAction::Bubble { action: layer_ui::BubbleAction::Drag { grab, phase, position, viewport, velocity: None } }).unwrap();
    }
    scenes.push((Bubble, snap_with_n_layers(&apply_host_measurements(&mut session, viewport, 1., 2), 40), viewport));
    let probe = ClaimRig { scenes: scenes.clone(), scale: 1.0, policy: ctk::GesturePolicy::logical(1.) }.host(Workspace);
    let icon = probe.latest_layout().hits.iter().find_map(|(_, hit)| match probe.latest_layout().parts.workspace(*hit) {
        Some(crate::workspace::WorkspacePart::CollapsedColumnIcon { column, group, panel }) => Some((column, group, panel)),
        _ => None,
    });
    let (column, group, panel) = icon.expect("a collapsed column icon");
    session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetColumnDrawers { column, drawers: true } }).unwrap();
    scenes.push((DrawerRail, snap_with_n_layers(&apply_host_measurements(&mut session, viewport, 1., 3), 40), viewport));
    session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::ToggleColumnDrawer { group, panel } }).unwrap();
    scenes.push((Drawer, snap_with_n_layers(&apply_host_measurements(&mut session, viewport, 1., 3), 40), viewport));
    session.dispatch(UiAction::Invoke { command: CommandId::Settings }).unwrap();
    scenes.push((Settings, apply_host_measurements(&mut session, viewport, 1., 4), viewport));
    scenes.extend(FORM_SCENES.map(form_scene));
    let mut tight = test_session_with_preset(Platform::Gtk, [1440, 720], WorkspacePreset::Illustrator);
    scenes.push((Palettes, palettes(&mut tight, viewport), viewport));
    let phone = [411.0, 869.0];
    let mut paged = test_session_with_preset(Platform::Gtk, [411, 869], WorkspacePreset::Painter);
    paged.dispatch(UiAction::Invoke { command: CommandId::Settings }).unwrap();
    paged.dispatch(UiAction::Preferences { action: layer_ui::PreferenceAction::Page { page: layer_ui::SettingsPage::Touch } }).unwrap();
    scenes.push((ClaimScene::PhonePage, apply_host_measurements(&mut paged, phone, 1., 5), phone));
    let mut sheet = test_session_with_preset(Platform::Gtk, [1440, 720], WorkspacePreset::Illustrator);
    sheet.dispatch(UiAction::Invoke { command: CommandId::FrequencySeparation }).unwrap();
    scenes.push((ClaimScene::Sheet, apply_host_measurements(&mut sheet, viewport, 1., 5), viewport));
    ClaimRig { scenes, scale: 1.0, policy: ctk::GesturePolicy::logical(1.) }
}

#[test]
fn every_container_region_gives_each_device_and_gesture_the_claim_gtk_gives() {
    use ClaimDevice::{Finger, Mouse, Pen};
    use ClaimGesture::{DoubleTap, Drag, Hold, Hover, Secondary, Tap};
    use ClaimScene::{Bubble, Drawer, DrawerRail, Form, Palettes, PalettesRoomy, Roomy, Settings, Workspace};
    use crate::panels::PanelPart as PP;
    use crate::overlays::OverlayPart as OP;
    use layer_ui_kit::components::form::{FormPart, FormTarget};
    let rig = claim_rig();
    let rail = rig.host(DrawerRail);
    let (rail_panel, rail_icon) = rail.latest_layout().hits.iter().find_map(|(r, hit)| match rail.latest_layout().parts.workspace(*hit) {
        Some(crate::workspace::WorkspacePart::CollapsedColumnIcon { panel, .. }) => Some((panel, *r)),
        _ => None,
    }).expect("the drawer rail icon");
    let work = rail.latest_layout().resolved.as_ref().unwrap().work_area;
    let pull = (work.x + work.width * 0.5 - rail_icon.x).signum() * 200.0;
    let probe = rig.host(Workspace);
    let menu_step = [layer_ui::ApplicationMenu::File, layer_ui::ApplicationMenu::Edit].map(|menu| probe.target_rect(TargetQuery::Menu(menu)).expect("menu bar titles"))
        .into_iter().map(|r| r.x + r.width * 0.5).reduce(|file, edit| edit - file).unwrap();
    fn panel_rect(host: &WorkspaceHost, want: impl Fn(&PP) -> bool) -> Option<ctk_scene::Rect> {
        let layout = host.latest_layout();
        layout.hits.iter().find_map(|(rect, hit)| layout.parts.panel(*hit).filter(|(_, p)| want(p)).map(|_| *rect))
    }
    fn workspace_rect(host: &WorkspaceHost, want: impl Fn(&crate::workspace::WorkspacePart) -> bool) -> Option<ctk_scene::Rect> {
        let layout = host.latest_layout();
        layout.hits.iter().find_map(|(rect, hit)| layout.parts.workspace(*hit).filter(|p| want(p)).map(|_| *rect))
    }
    fn overlay_rect(host: &WorkspaceHost, want: impl Fn(&OP) -> bool) -> Option<ctk_scene::Rect> {
        let layout = host.latest_layout();
        layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, &want).filter(|ok| *ok).map(|_| *rect))
    }
    fn page_body(host: &WorkspaceHost) -> Option<ctk_scene::Rect> {
        let bindings = &host.latest_layout().scroll_bindings;
        overlay_rect(host, |p| matches!(p, OP::DialogBody(key) if bindings.get(key).is_none_or(|b| b.axis == ctk::GestureAxis::Vertical)))
    }
    fn settings_item(host: &WorkspaceHost) -> Option<ctk_scene::Rect> {
        host.latest_layout().find_header_rect(|p| matches!(p, crate::header::HeaderPart::Item { item: layer_ui::HeaderItem::Settings, .. }))
    }
    fn layer_row(host: &WorkspaceHost) -> Option<ctk_scene::Rect> {
        let layout = host.latest_layout();
        layout.hits.iter().find_map(|(rect, hit)| match layout.parts.panel(*hit) {
            Some((_, PP::LayerRow { id: 101, geometry, .. })) => Some(geometry.at_hit(*rect).row),
            _ => None,
        })
    }
    fn list(key: ScrollAreaKey) -> impl Fn(&WorkspaceHost) -> Option<ctk_scene::Rect> {
        move |host| panel_rect(host, |p| matches!(p, PP::ScrollArea { key: k, .. } if *k == key))
    }
    fn edge_reach(host: &WorkspaceHost) -> Option<ctk_scene::Rect> {
        host.target_rect(TargetQuery::RightColumnEdge).map(|r| ctk_scene::Rect::new(r.x - 12.0, r.y + 60.0, 12.0, r.height - 100.0))
    }
    let canvas = |host: &WorkspaceHost| host.latest_layout().resolved.as_ref().map(|r| {
        let w = r.work_area;
        ctk_scene::Rect::new(w.x + w.width * 0.3, w.y + w.height * 0.3, w.width * 0.2, w.height * 0.2)
    });
    let query = |q: TargetQuery| move |host: &WorkspaceHost| host.target_rect(q);
    type Find<'a> = Box<dyn Fn(&WorkspaceHost) -> Option<ctk_scene::Rect> + 'a>;
    type Expect<'a> = Box<dyn Fn(&ClaimSeen) -> bool + 'a>;
    type Row<'a> = (&'a str, &'a str, ClaimScene, Find<'a>, Vec<ClaimDevice>, ClaimGesture, Expect<'a>);
    type SharedFind<'a> = std::rc::Rc<dyn Fn(&WorkspaceHost) -> Option<ctk_scene::Rect> + 'a>;
    let mut rows: Vec<Row> = vec![
        ("6.1 panel grip drag moves or undocks the group, never scrolls", "workspace.rs:4446", Workspace, Box::new(query(TargetQuery::Grip(Panel::Layers))),
            vec![Mouse, Pen, Finger], Drag([160.0, 40.0]), Box::new(|s| s.moved_panel() && !s.scrolled)),
        ("6.1 panel grip long press opens its context menu", "workspace_customization.rs:1537", Workspace, Box::new(query(TargetQuery::Grip(Panel::Layers))),
            vec![Finger, Pen], Hold, Box::new(|s| s.menu_or_request() && !s.moved_panel())),
        ("6.1 panel grip mouse hold opens nothing", "workspace_customization.rs:1537", Workspace, Box::new(query(TargetQuery::Grip(Panel::Layers))),
            vec![Mouse], Hold, Box::new(|s| !s.menu_or_request())),
        ("6.1 panel tab tap selects on release", "workspace_tab_drag.rs:186", Workspace, Box::new(query(TargetQuery::Tab(Panel::Palettes))),
            vec![Mouse, Finger, Pen], Tap, Box::new(|s| s.released_once())),
        ("INP-R4 a click or tap on an inactive panel tab selects it", "workspace_tab_drag.rs:186", Workspace,
            Box::new(query(TargetQuery::Tab(Panel::Palettes))), vec![Mouse, Finger, Pen], Tap, Box::new(|s| s.acted("SelectPanelTab"))),
        ("INP-R4 a panel tab drag past slop moves the tab and selects nothing", "workspace_tab_drag.rs:186", Workspace,
            Box::new(query(TargetQuery::Tab(Panel::Palettes))), vec![Mouse, Finger, Pen], Drag([90.0, 160.0]),
            Box::new(|s| !s.acted("SelectPanelTab"))),
        ("SPR-6 a finger or pen swipe from a drawer column's edge icon pulls its drawer out and settles", "workspace_drawer.rs:120", DrawerRail,
            Box::new(query(TargetQuery::Collapsed(rail_panel))), vec![Finger, Pen], Drag([pull, 0.0]), Box::new(|s| s.acted("ToggleColumnDrawer") && s.settled)),
        ("DLG-SWIPE a finger swipe right on a dialog subpage goes back to its parent page and settles", "adw-navigation-view.c swipe tracker", ClaimScene::PhonePage,
            Box::new(|h: &WorkspaceHost| overlay_rect(h, |p| matches!(p, OP::DialogBody(_)))), vec![Finger], Drag([260.0, 0.0]),
            Box::new(|s| s.acted("PageList") && s.settled)),
        ("DLG-SWIPE a mouse or pen drag on a dialog subpage never goes back: the swipe tracker is touch only", "adw-swipe-tracker.c allow-mouse-drag", ClaimScene::PhonePage,
            Box::new(|h: &WorkspaceHost| overlay_rect(h, |p| matches!(p, OP::DialogBody(_)))), vec![Mouse, Pen], Drag([260.0, 0.0]),
            Box::new(|s| !s.acted("PageList"))),
        ("DLG-SHEET a finger drag down on a bottom sheet dismisses it and settles", "adw-bottom-sheet.c swipe tracker", ClaimScene::Sheet,
            Box::new(|h: &WorkspaceHost| overlay_rect(h, |p| *p == OP::DialogCard)), vec![Finger], Drag([0.0, 300.0]),
            Box::new(|s| s.acted("FrequencySeparation { action: Cancel") && s.settled)),
        ("DLG-SHEET a mouse or pen drag on a bottom sheet never dismisses it: AdwDialog sheets show no drag handle", "adw-bottom-sheet.c:455 allow-mouse-drag", ClaimScene::Sheet,
            Box::new(|h: &WorkspaceHost| overlay_rect(h, |p| *p == OP::DialogCard)), vec![Mouse, Pen], Drag([0.0, 300.0]),
            Box::new(|s| !s.acted("FrequencySeparation { action: Cancel"))),
        ("SPR-4 a panel tab dragged along its strip slides its neighbours on the reorder spring and settles", "workspace_tab_drag.rs:72", Workspace,
            Box::new(query(TargetQuery::Tab(Panel::Palettes))), vec![Mouse, Finger, Pen], Drag([-90.0, 0.0]), Box::new(|s| !s.acted("SelectPanelTab") && s.settled)),
        ("6.1 panel tab long press opens its context menu", "workspace_customization.rs:1537", Workspace, Box::new(query(TargetQuery::Tab(Panel::Palettes))),
            vec![Finger, Pen], Hold, Box::new(|s| s.menu_or_request())),
        ("6.1 list row mouse drag never scrolls the list", "input.rs:269", Workspace, Box::new(query(TargetQuery::BrushesList)),
            vec![Mouse], Drag([0.0, -160.0]), Box::new(|s| !s.scrolled && !s.moved_panel())),
        ("6.1 list row finger and pen vertical drag scrolls the list, never pulls a bubble or moves the panel", "input.rs:258", Workspace, Box::new(query(TargetQuery::BrushesList)),
            vec![Finger, Pen], Drag([0.0, -160.0]), Box::new(|s| s.scrolled && !s.acted("Bubble") && !s.moved_panel())),
        ("SPR-1 list finger and pen overdrag past the top springs back to the edge", "gtkscrolledwindow.c overshoot", Workspace, Box::new(query(TargetQuery::BrushesList)),
            vec![Finger, Pen], Drag([0.0, 160.0]), Box::new(|s| s.scroll_travel == 0.0 && s.settled && !s.moved_panel())),
        ("SPR-2 layer row finger and pen swipe settles open on its spring", "swipe_row.rs:174", Workspace, Box::new(layer_row),
            vec![Finger, Pen], Drag([-90.0, 0.0]), Box::new(|s| s.swipe && s.settled)),
        ("MENU-1 hovering from an open menu bar menu to its neighbour morphs one surface into the new menu and settles", "gtkpopovermenubar.c hover switch", Workspace,
            Box::new(query(TargetQuery::Menu(layer_ui::ApplicationMenu::File))), vec![Mouse], Hover([menu_step, 0.0]),
            Box::new(|s| s.menu_key.contains("Edit") && s.menu_surfaces.len() > 2 && s.menu_surfaces.iter().all(|id| id.is_some() && *id == s.menu_surfaces[0]) && s.settled)),
        ("SPR-3 column edge drag past its minimum gives, closes at the crossover and settles", "workspace.rs column swipe closed", Workspace,
            Box::new(query(TargetQuery::RightColumnEdge)), vec![Mouse, Finger, Pen], Drag([400.0, 0.0]), Box::new(|s| s.acted("DragDivider") && s.settled)),
        ("6.1 list scrollbar thumb mouse drag scrolls the list", "input.rs:202", Workspace,
            Box::new(|h: &WorkspaceHost| h.latest_layout().hits.iter().find_map(|(_, hit)| match h.latest_layout().parts.panel(*hit) {
                Some((_, PP::Scrollbar { key, track })) if key == crate::panel_ctx::scroll_keys::LAYERS => Some(track.thumb(h.scroll_offset(key))),
                _ => None,
            })),
            vec![Mouse], Drag([0.0, 40.0]), Box::new(|s| s.scrolled && !s.moved_panel())),
        ("6.1 list scrollbar track mouse press warps the thumb to the press, as gtk-primary-button-warps-slider does", "gtksettings.c primary-button-warps-slider", Workspace,
            Box::new(|h: &WorkspaceHost| h.latest_layout().hits.iter().find_map(|(r, hit)| match h.latest_layout().parts.panel(*hit) {
                Some((_, PP::Scrollbar { key, .. })) if key == crate::panel_ctx::scroll_keys::LAYERS => Some(ctk_scene::Rect::new(r.x, r.y + r.height * 0.5, r.width, r.height * 0.5)),
                _ => None,
            })),
            vec![Mouse], Tap, Box::new(|s| s.scroll_travel > 400.0)),
        ("6.1 list scrollbar is no target for finger and pen: a hold opens the row's menu", "input.rs:205", Workspace,
            Box::new(|h: &WorkspaceHost| panel_rect(h, |p| matches!(p, PP::Scrollbar { key, .. } if *key == crate::panel_ctx::scroll_keys::LAYERS))
                .map(|r| ctk_scene::Rect::new(r.x, r.y + 2.0, r.width, 36.0))),
            vec![Finger, Pen], Hold, Box::new(|s| s.menu_or_request() && !s.scrolled)),
        ("6.1 slider drag claims, never scrolls or moves the panel", "range_control.rs:181", Workspace, Box::new(query(TargetQuery::SizeSlider)),
            vec![Mouse, Pen, Finger], Drag([60.0, 0.0]), Box::new(|s| s.acted("Slider") && !s.scrolled && !s.moved_panel())),
        ("6.1 layer row mouse vertical drag reorders, never scrolls", "session.rs:7138", Workspace, Box::new(layer_row),
            vec![Mouse], Drag([0.0, 120.0]), Box::new(|s| !s.scrolled && s.reordered())),
        ("SPR-5 layer row mouse drag reorders and the list settles on the reorder spring", "palette_grid.rs:236", Workspace, Box::new(layer_row),
            vec![Mouse], Drag([0.0, 120.0]), Box::new(|s| s.reordered() && s.settled)),
        ("6.1 layer row finger and pen vertical drag scrolls, never reorders", "layers.rs:660", Workspace, Box::new(layer_row),
            vec![Finger, Pen], Drag([0.0, -120.0]), Box::new(|s| s.scrolled && !s.reordered())),
        ("6.1 layer row mouse horizontal drag reveals no swipe actions", "swipe_row.rs:100", Workspace, Box::new(layer_row),
            vec![Mouse], Drag([-90.0, 0.0]), Box::new(|s| !s.swipe && !s.scrolled)),
        ("6.1 layer row finger and pen horizontal drag reveals swipe actions", "swipe_row.rs:121", Workspace, Box::new(layer_row),
            vec![Finger, Pen], Drag([-90.0, 0.0]), Box::new(|s| s.swipe && !s.scrolled && !s.reordered())),
        ("6.1 layer row long press opens the layer's own menu, never its panel's or column's", "layers.rs:907", Workspace, Box::new(layer_row),
            vec![Mouse, Finger, Pen], Hold, Box::new(|s| s.layer_menu())),
        ("6.1 layer row secondary click opens the layer's own menu, never its panel's or column's", "layers.rs:849", Workspace, Box::new(layer_row),
            vec![Mouse], Secondary, Box::new(|s| s.layer_menu())),
        ("6.1 panel tab secondary click opens the panel's menu", "workspace_customization.rs:1580", Workspace, Box::new(query(TargetQuery::Tab(Panel::Palettes))),
            vec![Mouse], Secondary, Box::new(|s| s.context_menu("Panel { panel: Palettes"))),
        ("6.1 panel tab long press opens the panel's menu", "workspace_customization.rs:1537", Workspace, Box::new(query(TargetQuery::Tab(Panel::Palettes))),
            vec![Finger, Pen], Hold, Box::new(|s| s.context_menu("Panel { panel: Palettes"))),
        ("6.1 panel tab mouse hold opens no menu", "workspace_customization.rs:1537", Workspace, Box::new(query(TargetQuery::Tab(Panel::Palettes))),
            vec![Mouse], Hold, Box::new(|s| !s.menu_or_request())),
        ("6.1 group grip secondary click opens the group's menu", "workspace.rs:3611", Workspace, Box::new(query(TargetQuery::GroupGrip(Panel::Layers))),
            vec![Mouse], Secondary, Box::new(|s| s.context_menu("Group {"))),
        ("6.1 header item long press opens its menu", "workspace_customization.rs:1537", Workspace, Box::new(settings_item),
            vec![Finger, Pen], Hold, Box::new(|s| s.context_menu("Header {"))),
        ("6.1 header item mouse hold opens no menu", "workspace_customization.rs:1537", Workspace, Box::new(settings_item),
            vec![Mouse], Hold, Box::new(|s| !s.menu_or_request())),
        ("6.1 collapsed column icon secondary click opens its panel's menu", "workspace_customization.rs:1580", Workspace,
            Box::new(|h: &WorkspaceHost| workspace_rect(h, |p| matches!(p, crate::workspace::WorkspacePart::CollapsedColumnIcon { .. }))),
            vec![Mouse], Secondary, Box::new(|s| s.context_menu("Panel {"))),
        ("6.1 collapsed column icon long press opens its panel's menu", "workspace_customization.rs:1537", Workspace,
            Box::new(|h: &WorkspaceHost| workspace_rect(h, |p| matches!(p, crate::workspace::WorkspacePart::CollapsedColumnIcon { .. }))),
            vec![Finger, Pen], Hold, Box::new(|s| s.context_menu("Panel {"))),
        ("6.1 tool setting label double press resets the setting", "toolbar_components.rs:1378", Workspace,
            Box::new(|h: &WorkspaceHost| panel_rect(h, |p| matches!(p, PP::NumericLabel { id: crate::property_nodes::SliderId::ToolSetting(_), .. }))),
            vec![Mouse, Finger, Pen], DoubleTap, Box::new(|s| s.acted("ResetToolSetting") || s.acted("SetToolSetting"))),
        ("6.1 palette swatch drag reorders the palette, never scrolls or moves the panel", "palette_drag.rs:139", PalettesRoomy,
            Box::new(|h: &WorkspaceHost| panel_rect(h, |p| matches!(p, PP::PaletteSwatch { .. }))),
            vec![Mouse, Pen], Drag([90.0, 0.0]), Box::new(|s| s.acted("Reorder") && !s.scrolled && !s.moved_panel())),
        ("6.1 toolbar tile activates on release", "workspace_customization.rs:72", Workspace, Box::new(|h: &WorkspaceHost| panel_rect(h, |p| matches!(p, PP::ToolbarTile { .. }))),
            vec![Mouse, Finger, Pen], Tap, Box::new(|s| s.released_once())),
        ("6.1 column edge drag resizes the column", "edge_grab.rs:130", Workspace, Box::new(query(TargetQuery::RightColumnEdge)),
            vec![Mouse, Finger, Pen], Drag([-60.0, 0.0]), Box::new(|s| s.acted("Divider") || s.acted("Resize") || s.acted("Width"))),
        ("6.1 column edge double press resets its width", "workspace.rs:4597", Workspace, Box::new(query(TargetQuery::RightColumnEdge)),
            vec![Mouse, Finger, Pen], DoubleTap, Box::new(|s| !s.actions.is_empty())),
        ("6.1 column edge reach a tile into the canvas is left to the canvas, whose shared edge contact drags the edge (owner capy_app.rs edge reach test)", "edge_contacts.rs:44", Workspace, Box::new(edge_reach),
            vec![Finger], Drag([-60.0, 0.0]), Box::new(|s| !s.down_consumed && s.actions.is_empty())),
        ("6.2 header empty region drag moves the window", "workspace.rs:4464", Workspace, Box::new(query(TargetQuery::HeaderDrag)),
            vec![Mouse, Finger, Pen], Drag([80.0, 0.0]), Box::new(|s| s.window_move)),
        ("6.2 header item activates on release", "workspace_header.rs:237", Workspace, Box::new(settings_item),
            vec![Mouse, Finger, Pen], Tap, Box::new(|s| s.released_once())),
        ("6.2 header item secondary click opens its menu", "workspace_header.rs:268", Workspace, Box::new(settings_item),
            vec![Mouse], Secondary, Box::new(|s| s.menu_or_request())),
        ("6.1 tool settings list finger vertical drag scrolls", "input.rs:258", Workspace, Box::new(list(crate::panel_ctx::scroll_keys::TOOL_SETTINGS)),
            vec![Finger], Drag([0.0, -100.0]), Box::new(|s| s.scrolled && !s.moved_panel())),
        ("6.1 tool settings list mouse diagonal drag never scrolls or moves the panel", "input.rs:269", Workspace, Box::new(list(crate::panel_ctx::scroll_keys::TOOL_SETTINGS)),
            vec![Mouse], Drag([70.0, -70.0]), Box::new(|s| !s.scrolled && !s.moved_panel())),
        ("6.1 properties list finger and pen vertical drag scrolls", "input.rs:258", Workspace, Box::new(list(crate::panel_ctx::scroll_keys::PROPERTIES)),
            vec![Finger, Pen], Drag([0.0, -100.0]), Box::new(|s| s.scrolled && !s.moved_panel())),
        ("6.1 colour panel drag never moves the panel or scrolls", "workspace.rs:4446", Workspace,
            Box::new(|h: &WorkspaceHost| workspace_rect(h, |p| matches!(p, crate::workspace::WorkspacePart::GroupBody { panel: Panel::Color, .. }))
                .map(|r| ctk_scene::Rect::new(r.x, r.y + 40.0, r.width, r.height - 40.0))),
            vec![Mouse, Finger, Pen], Drag([70.0, 70.0]), Box::new(|s| s.still())),
        ("6.1 colour wheel drag picks, never moves the panel", "color_wheel.rs", Workspace, Box::new(query(TargetQuery::ColorWheel)),
            vec![Mouse, Finger, Pen], Drag([30.0, 30.0]), Box::new(|s| s.still())),
        ("6.3 bubble drag moves the bubble", "bubble.rs", Bubble, Box::new(|h: &WorkspaceHost| h.latest_layout().snapshot.as_ref()
            .and_then(|snap| snap.bubbles.first().map(|b| b.view.id)).and_then(|id| h.target_rect(TargetQuery::Bubble(id)))
            .map(|r| { let inset = r.width * 0.15; ctk_scene::Rect::new(r.x + inset, r.y + inset, r.width - 2.0 * inset, r.height - 2.0 * inset) })),
            vec![Mouse, Finger, Pen], Drag([90.0, 60.0]), Box::new(|s| s.acted("Bubble") && !s.moved_panel())),
        ("6.4 drawer body drag never moves the drawer's group", "workspace.rs:4446", Drawer, Box::new(|h: &WorkspaceHost| h.target_rect(TargetQuery::Drawer)
            .map(|r| ctk_scene::Rect::new(r.x, r.y + 40.0, r.width, r.height - 40.0))),
            vec![Mouse, Finger, Pen], Drag([70.0, 70.0]), Box::new(|s| !s.moved_panel() && !s.window_move)),
        ("6.5 dialog page row activates on release", "preferences.rs", Settings,
            Box::new(|h: &WorkspaceHost| overlay_rect(h, |p| matches!(p, OP::Form(FormPart { target: FormTarget::Option(1), item: crate::dialogs::DialogItem::Pages })))),
            vec![Mouse, Finger, Pen], Tap, Box::new(|s| s.released_once())),
        ("6.5 dialog body drag never moves the window or a panel", "preferences.rs", Settings, Box::new(|h: &WorkspaceHost| overlay_rect(h, |p| matches!(p, OP::DialogBody(_)))),
            vec![Mouse, Finger, Pen], Drag([0.0, -120.0]), Box::new(|s| !s.moved_panel() && !s.window_move)),
        ("6.6 canvas drag never moves a panel, the window or a list", "canvas.rs", Workspace, Box::new(canvas),
            vec![Mouse, Finger, Pen], Drag([80.0, 60.0]), Box::new(|s| s.still())),
    ];
    fn body(panel: Panel) -> impl Fn(&WorkspaceHost) -> Option<ctk_scene::Rect> {
        move |h| workspace_rect(h, |p| matches!(p, crate::workspace::WorkspacePart::GroupBody { panel: shown, .. } if *shown == panel))
            .map(|r| ctk_scene::Rect::new(r.x, r.y + 40.0, r.width, r.height - 40.0))
    }
    for (panel, tight, roomy) in [(Panel::ToolSettings, Workspace, Roomy), (Panel::Brushes, Workspace, Roomy), (Panel::Layers, Workspace, Roomy),
        (Panel::Properties, Workspace, Roomy), (Panel::Palettes, Palettes, PalettesRoomy)] {
        for (scene, state) in [(tight, "scrolling"), (roomy, "fitting")] {
            for (gesture, how) in [(Drag([0.0, -90.0]), "vertical"), (Drag([90.0, 40.0]), "sideways")] {
                rows.push((Box::leak(format!("6.8 {panel:?} {state}: a {how} drag in the content never moves the panel or the window").into_boxed_str()),
                    "workspace.rs:4446", scene, Box::new(body(panel)), vec![Mouse, Finger, Pen], gesture, Box::new(|s| !s.moved_panel() && !s.window_move)));
            }
        }
    }
    fn inside(outer: ctk_scene::Rect, r: &ctk_scene::Rect) -> bool { r.x >= outer.x && r.y >= outer.y && r.max_x() <= outer.max_x() && r.max_y() <= outer.max_y() }
    for scene in FORM_SCENES {
        let host = rig.host(Form(scene));
        let body = page_body(&host).unwrap_or_else(|| panic!("{scene:?} page body"));
        let layout = host.latest_layout();
        let centre = [body.x + body.width * 0.5, body.y + body.height * 0.5];
        let surface = layout.hits.iter().any(|(rect, hit)| rect.contains(centre)
            && layout.parts.with_overlay(*hit, |p| matches!(p, OP::Form(FormPart { target: FormTarget::Surface, .. }))) == Some(true));
        let mut kinds: Vec<Option<FormTarget>> = if surface { Vec::new() } else { vec![None] };
        for (_, hit) in layout.hits.iter().filter(|(rect, _)| inside(body, rect)) {
            let Some(Some(target)) = layout.parts.with_overlay(*hit, |p| match p { OP::Form(part) => Some(part.target), _ => None }) else { continue };
            if !matches!(target, FormTarget::Surface | FormTarget::Grip(_) | FormTarget::Slider | FormTarget::Readout)
                && !kinds.iter().flatten().any(|k| std::mem::discriminant(k) == std::mem::discriminant(&target)) { kinds.push(Some(target)); }
        }
        for kind in kinds {
            let find = move |h: &WorkspaceHost| {
                let body = page_body(h)?;
                let layout = h.latest_layout();
                layout.hits.iter().find_map(|(rect, hit)| (inside(body, rect) && layout.parts.with_overlay(*hit, |p| match (p, kind) {
                    (OP::DialogBody(key), None) => layout.scroll_bindings.get(key).is_none_or(|b| b.axis == ctk::GestureAxis::Vertical),
                    (OP::Form(part), Some(want)) => std::mem::discriminant(&part.target) == std::mem::discriminant(&want),
                    _ => false,
                }) == Some(true)).then_some(*rect))
            };
            rows.push((Box::leak(format!("MP-1 {scene:?} {kind:?}: a one-finger or pen vertical drag scrolls the page and activates nothing").into_boxed_str()),
                "gtkscrolledwindow.c", Form(scene), Box::new(find), if kind.is_some() { vec![Finger, Pen] } else { vec![Finger] }, Drag([0.0, -120.0]),
                Box::new(|s| s.scrolled && s.actions.is_empty())));
        }
    }
    rows.push(("P-14 tool settings slider row: a one-finger vertical drag scrolls the list and changes no value", "gtkrange.c", Workspace,
            Box::new(|h: &WorkspaceHost| {
                let list = list(crate::panel_ctx::scroll_keys::TOOL_SETTINGS)(h)?;
                let layout = h.latest_layout();
                layout.hits.iter().find_map(|(rect, hit)| (inside(list, rect)
                    && matches!(layout.parts.panel(*hit), Some((_, PP::Slider { vertical: false, .. })))).then_some(*rect))
            }), vec![Finger], Drag([0.0, -90.0]), Box::new(|s| s.scrolled && s.actions.is_empty())));
    let everywhere: Vec<(&str, ClaimScene, Find)> = vec![
        ("brushes list", Workspace, Box::new(query(TargetQuery::BrushesList))),
        ("tool settings list", Workspace, Box::new(list(crate::panel_ctx::scroll_keys::TOOL_SETTINGS))),
        ("layer row", Workspace, Box::new(layer_row)),
        ("toolbar tile", Workspace, Box::new(|h: &WorkspaceHost| panel_rect(h, |p| matches!(p, PP::ToolbarTile { .. })))),
        ("colour wheel", Workspace, Box::new(query(TargetQuery::ColorWheel))),
        ("header item", Workspace, Box::new(settings_item)),
        ("canvas", Workspace, Box::new(canvas)),
        ("dialog page row", Settings, Box::new(|h: &WorkspaceHost| overlay_rect(h, |p| matches!(p, OP::Form(FormPart { target: FormTarget::Option(1), item: crate::dialogs::DialogItem::Pages }))))),
    ];
    for (name, scene, find) in everywhere {
        let find: SharedFind = std::rc::Rc::from(find);
        let hold = find.clone();
        rows.push((Box::leak(format!("6.7 {name}: finger and pen hold never moves a panel, the window or a list").into_boxed_str()), "gesture-audit.md",
            scene, Box::new(move |h| hold(h)), vec![Finger, Pen], Hold, Box::new(|s| s.still())));
        rows.push((Box::leak(format!("6.7 {name}: one-finger drag never moves a panel or the window").into_boxed_str()), "gesture-audit.md",
            scene, Box::new(move |h| find(h)), vec![Finger], Drag([50.0, 50.0]), Box::new(|s| !s.moved_panel() && !s.window_move)));
    }
    let mut failures: Vec<String> = Vec::new();
    for (row, oracle, scene, find, devices, gesture, expect) in &rows {
        let host = rig.host(*scene);
        let Some(rect) = find(&host) else { failures.push(format!("{row} ({oracle}): region not mounted")); continue };
        let points = claim_probe_points(&host, rect);
        let scrollbars: Vec<ctk_scene::Rect> = host.latest_layout().hits.iter()
            .filter(|(_, hit)| matches!(host.latest_layout().parts.panel(**hit), Some((_, PP::Scrollbar { .. })))).map(|(r, _)| *r).collect();
        let mouse_scrollbar = |device: &ClaimDevice, at: &[f32; 2]| *device == Mouse && !row.contains("scrollbar") && scrollbars.iter().any(|r| r.contains(*at));
        let edge_reach = |device: &ClaimDevice, at: &[f32; 2]| !row.contains("edge") && !matches!(scene, Form(_)) && host.resolved_layout().is_some_and(|resolved| {
            let kind = match device { Mouse => layer_ui::PointerKind::Mouse, Finger => layer_ui::PointerKind::Touch, Pen => layer_ui::PointerKind::Pen };
            resolved.edge_grab_at(*at, kind, layer_ui::EdgeContact::Free).is_some()
        });
        for device in devices {
            let probed: Vec<&(String, [f32; 2])> = points.iter().filter(|(_, at)| !mouse_scrollbar(device, at) && !edge_reach(device, at)).collect();
            if probed.len() < 3 { failures.push(format!("{row} ({oracle}) by {device:?}: only {} points left to probe", probed.len())); }
            let failed: Vec<(&str, ClaimSeen)> = probed.into_iter().filter_map(|(name, at)| {
                let seen = rig.run(*scene, *device, *gesture, *at);
                (!expect(&seen)).then_some((name.as_str(), seen))
            }).collect();
            if let Some((_, first)) = failed.first() {
                let names: Vec<&str> = failed.iter().map(|(name, _)| *name).collect();
                failures.push(format!("{row} ({oracle}) by {device:?} fails at {names:?}; first: {first:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{} failing region rows:\n{}", failures.len(), failures.join("\n"));
}

type TapProbe = ([f32; 2], [f32; 2]);
const CONTINUOUS_CONTROLS: [&str; 5] = ["panel::Slider", "panel::ColorWheelStage", "panel::NumericReadout", "panel::Scrollbar", "panel::NavigatorOverview"];

#[test]
fn every_activatable_part_takes_a_tap_that_jitters_within_the_slop_and_drops_one_moved_past_it() {
    use ClaimDevice::{Finger, Mouse, Pen};
    let viewport = [1440.0, 720.0];
    let kind = |host: &WorkspaceHost, hit: &ctk::LocalHit| -> Option<String> {
        let layout = host.latest_layout();
        let name = |family: &str, debug: String| debug.split(|c: char| !c.is_alphanumeric()).next().map(|variant| format!("{family}::{variant}"));
        if let Some(part) = layout.parts.header(*hit) { return name("header", format!("{part:?}")); }
        if let Some(part) = layout.parts.workspace(*hit) { return name("workspace", format!("{part:?}")); }
        if let Some((_, part)) = layout.parts.panel(*hit) { return name("panel", format!("{part:?}")); }
        layout.parts.with_overlay(*hit, |part| format!("{part:?}")).and_then(|debug| name("overlay", debug))
    };
    let activation = |seen: ClaimSeen| -> Vec<String> { seen.actions.into_iter().filter(|a| !a.starts_with("DragWorkspace")).collect() };
    let released = |seen: ClaimSeen| Some(seen).filter(ClaimSeen::released_once).map(activation);
    let mut failures = Vec::new();
    let mut covered = std::collections::BTreeSet::new();
    for (platform, scale, threshold) in [(Platform::Gtk, 1.0, None), (Platform::Gtk, 1.0, Some(12)), (Platform::Mac, 2.0, None), (Platform::Ios, 2.0, None), (Platform::Android, 3.0, None)] {
        let mut session = test_session_with_preset(platform, [1440, 720], WorkspacePreset::Illustrator);
        let workspace = snap_with_n_layers(&apply_host_measurements(&mut session, viewport, scale, 1), 40);
        session.dispatch(UiAction::Invoke { command: CommandId::Settings }).unwrap();
        let settings = apply_host_measurements(&mut session, viewport, scale, 2);
        let policy = ctk::GesturePolicy::system(None, threshold, 1.);
        let rig = ClaimRig { scenes: vec![(ClaimScene::Workspace, workspace, viewport), (ClaimScene::Settings, settings, viewport)], scale, policy };
        let slop = policy.slop;
        for scene in [ClaimScene::Workspace, ClaimScene::Settings] {
            let host = rig.host(scene);
            let layout = host.latest_layout();
            let hits_itself = |hit: &ctk::LocalHit, at: [f32; 2]| layout.hits.routed_hit_scrolled(at, &[]).is_some_and(|(routed, _)| routed.target == *hit);
            let mut kinds: Vec<(String, Vec<TapProbe>)> = Vec::new();
            for (rect, hit) in layout.hits.iter() {
                let centre = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                if rect.x < 0.0 || rect.y < 0.0 || rect.max_x() > viewport[0] || rect.max_y() > viewport[1] || !hits_itself(hit, centre) { continue }
                let Some(name) = kind(&host, hit).filter(|name| !CONTINUOUS_CONTROLS.contains(&name.as_str())) else { continue };
                let Some(edge) = (0..rect.width as usize / 2).map(|step| [rect.max_x() - 1.5 - step as f32, centre[1]]).find(|at| hits_itself(hit, *at)) else { continue };
                match kinds.iter_mut().find(|(known, _)| *known == name) {
                    Some((_, points)) => if points.len() < 3 { points.push((centre, edge)) },
                    None => kinds.push((name, vec![(centre, edge)])),
                }
            }
            for (name, points) in &kinds {
                for device in [Mouse, Pen, Finger] {
                    let Some(((centre, edge), still)) = points.iter().find_map(|&(centre, edge)| released(rig.run(scene, device, ClaimGesture::Tap, centre)).map(|still| ((centre, edge), still))) else { continue };
                    covered.insert(name.clone());
                    let label = format!("{platform:?} at {scale}x, slop {slop}, {scene:?} {name} by {device:?}");
                    let diagonal = (slop - 1.0) / std::f32::consts::SQRT_2;
                    for (how, at, delta) in [("diagonally", centre, [diagonal, diagonal]), ("off its right edge", edge, [slop - 1.0, 0.0])] {
                        let seen = activation(rig.run(scene, device, ClaimGesture::Jitter(delta), at));
                        if seen != still { failures.push(format!("{label}: a tap moving {} px {how} gave {seen:?}, a still tap {still:?}", slop - 1.0)); }
                    }
                    let seen = activation(rig.run(scene, device, ClaimGesture::Jitter([slop + 1.0, 0.0]), centre));
                    if seen.iter().any(|action| still.contains(action)) { failures.push(format!("{label}: a press moving {} px still gave {seen:?}", slop + 1.0)); }
                }
            }
        }
    }
    eprintln!("covered {covered:?}");
    for want in ["header::Item", "workspace::PanelTab", "panel::ToolbarTile", "panel::LayerRow", "panel::ToolChoice", "panel::Action", "overlay::Form"] {
        if !covered.contains(want) { failures.push(format!("no {want} part activated on a still tap")); }
    }
    assert!(failures.is_empty(), "{} jittered tap failures:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn a_column_edge_takes_its_drag_resize_cursor_and_double_press_reset_over_one_zone_per_device() {
    use ClaimDevice::{Finger, Mouse, Pen};
    use crate::panels::PanelPart as PP;
    use crate::workspace::WorkspacePart as W;
    let viewport = [1440.0, 720.0];
    let mut failures = Vec::new();
    for scale in [1.0, 2.0] {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 720], WorkspacePreset::Illustrator);
        let snap = snap_with_n_layers(&apply_host_measurements(&mut session, viewport, scale, 1), 40);
        let rig = ClaimRig { scenes: vec![(ClaimScene::Workspace, snap, viewport)], scale, policy: ctk::GesturePolicy::logical(1.) };
        let probe = rig.host(ClaimScene::Workspace);
        let edge = probe.target_rect(TargetQuery::RightColumnEdge).expect("a right column edge");
        let centre = edge.x + edge.width * 0.5;
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let hover = |at: [f32; 2]| { let mut host = rig.host(ClaimScene::Workspace); let _ = host.pointer_hover_with(Some(at), Some(mouse), KeyModifiers::default(), 1_000_000_000); host.desired_cursor() };
        let mid = edge.y + edge.height * 0.5;
        if (hover([centre, mid]), hover([edge.max_x() + 1.0, mid])) != (ctk_scene::CursorIcon::ColResize, ctk_scene::CursorIcon::Default) {
            failures.push(format!("at {scale}x a hovering mouse sees the resize cursor on the divider handle only, as GTK's handle widget shows it"));
        }
        let button = |at: [f32; 2]| probe.latest_layout().hits.routed_hit_scrolled(at, &[]).is_some_and(|(hit, _)|
            matches!(probe.latest_layout().parts.panel(hit.target), Some((_, PP::Action { .. } | PP::CircleAction { .. } | PP::LocalButton { .. }
                | PP::LayerBlendButton { .. } | PP::LayerFooterMore { .. } | PP::ProofMode { .. }))));
        let picks_up = |at: [f32; 2]| button(at) || probe.latest_layout().hits.routed_hit_scrolled(at, &[]).is_some_and(|(hit, _)|
            matches!(probe.latest_layout().parts.workspace(hit.target), Some(W::PanelTab { .. } | W::TabStripDrag { .. }))
                || matches!(probe.latest_layout().parts.panel(hit.target), Some((_, PP::LayerRow { .. }))));
        let reach = (edge.y as usize..edge.max_y() as usize).step_by(4).flat_map(|y| (1..20).map(move |dx| [edge.max_x() + dx as f32, y as f32]));
        match reach.into_iter().find(|at| button(*at)) {
            None => failures.push(format!("at {scale}x no plain button lies in the right column edge's reach")),
            Some(at) => for device in [Mouse, Pen, Finger] {
                let tap = rig.run(ClaimScene::Workspace, device, ClaimGesture::Tap, at);
                let drag = rig.run(ClaimScene::Workspace, device, ClaimGesture::Drag([-30.0, 0.0]), at);
                if !tap.released_once() || tap.acted("DragDivider") || !drag.acted("DragDivider") {
                    failures.push(format!("{device:?} at {scale}x on a button at {at:?} in the edge reach: tap {:?}, drag {:?}", tap.actions, drag.actions));
                }
            },
        }
        for y in [edge.y + 20.0, edge.y + edge.height * 0.5, edge.max_y() - 20.0] {
            for device in [Mouse, Pen, Finger] {
                let drags = |x: f32| rig.run(ClaimScene::Workspace, device, ClaimGesture::Drag([-30.0, 0.0]), [x, y]).acted("DragDivider");
                let held = |x: f32| rig.run(ClaimScene::Workspace, device, ClaimGesture::Drag([-30.0, 0.0]), [x, y]).held_cursor == Some(ctk_scene::CursorIcon::ColResize);
                for side in [-1.0f32, 1.0] {
                    let label = format!("{device:?} at {scale}x, y {y:.0}, {} side", if side < 0.0 { "canvas" } else { "panel" });
                    let Some(inside) = (0..=48).map(|step| centre + side * step as f32).take_while(|x| drags(*x)).last() else {
                        failures.push(format!("{label}: the divider itself takes no drag"));
                        continue;
                    };
                    for (at, drag) in [([inside, y], true), ([inside + side, y], false)] {
                        if drags(at[0]) != drag { failures.push(format!("{label}: drag at {:.0} changed between runs", at[0])); }
                        let reset = rig.run(ClaimScene::Workspace, device, ClaimGesture::DoubleTap, at).acted("ResetColumnWidth");
                        if reset != (drag && !picks_up(at)) { failures.push(format!("{label}: at {:.0} drag {drag}, double press reset {reset}", at[0])); }
                        if device != Finger && held(at[0]) != drag {
                            failures.push(format!("{label}: at {:.0} drag {drag}, but the held cursor disagrees", at[0]));
                        }
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{} column edge disagreements:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn mp2_the_wheel_reaches_the_innermost_numeric_control_then_its_scroll_area_and_a_dialog_page_before_the_panels_below() {
    use crate::panels::PanelPart as PP;
    let key = crate::panel_ctx::scroll_keys::TOOL_SETTINGS;
    let viewport = [1440.0, 720.0];
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 720], WorkspacePreset::Illustrator);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(apply_host_measurements(&mut session, viewport, 1., 1), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 1);
    let layout = host.latest_layout();
    let list = layout.scroll_bindings.get(&key).expect("the tool settings list").viewport_rect;
    let slider = layout.hits.iter().find_map(|(rect, hit)| (list.contains([rect.x + 1.0, rect.y + 1.0])
        && matches!(layout.parts.panel(*hit), Some((_, PP::Slider { vertical: false, .. })))).then_some(*rect)).expect("a slider row in the list");
    let on_slider = host.scroll_event([slider.x + slider.width * 0.5, slider.y + slider.height * 0.5], [0., 30.], 2);
    assert!(on_slider.consumed && on_slider.ui_actions().next().is_some(), "the slider takes the wheel");
    assert_eq!(host.scroll_offset(key), 0.0, "and the list stays put");
    assert!(host.scroll_event([list.x + 2.0, slider.y + slider.height * 0.5], [0., 30.], 3).consumed);
    assert!(host.scroll_offset(key) > 0.0, "beside the slider the list scrolls");
    let (_, snap, viewport) = form_scene(FormScene::Preferences(layer_ui::SettingsPage::Appearance));
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap, 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 1);
    let layout = host.latest_layout();
    let (page, body) = layout.hits.iter().find_map(|(rect, hit)| layout.parts.with_overlay(*hit, |p| match p {
        crate::overlays::OverlayPart::DialogBody(key) => Some((*key, *rect)), _ => None }).flatten()).expect("the page body");
    assert!(host.scroll_event([body.x + body.width * 0.5, body.y + body.height * 0.5], [0., 60.], 2).consumed);
    assert_eq!(host.scroll_offset(page), 60.0, "the page under the pointer scrolls, not a panel beneath it");
}

#[test]
fn inp_r4_a_click_or_tap_on_an_inactive_panel_tab_goes_pressed_then_selected_in_docked_and_floating_groups() {
    use crate::workspace::WorkspacePart as W;
    #[derive(Clone, Copy, Debug)]
    enum Device { Mouse, Finger, Pen }
    struct Rig { session: UiSession<DummyRenderer>, host: WorkspaceHost, snap: Arc<UiSnapshot>, t: u64 }
    impl Rig {
        fn new() -> Self {
            let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
            let snap = apply_host_measurements(&mut session, [1440.0, 900.0], 1., 1);
            let mut host = WorkspaceHost::new();
            host.update_snapshot(snap.clone(), 0);
            let _ = host.build_scene([1440.0, 900.0], 1.0, Some(true), 1);
            Self { session, host, snap, t: 1_000_000_000 }
        }
        fn step(&mut self, device: Device, phase: ContactPhase, at: [f32; 2]) -> Vec<UiAction> {
            self.t += 16_000_000;
            let out = match device {
                Device::Mouse => self.host.pointer_event(phase, PointerButton::Primary, at, [1440.0, 900.0], self.t),
                Device::Finger => self.host.touch_event(3, phase, at, [1440.0, 900.0], self.t),
                Device::Pen => self.host.pen_event(phase, at, [1440.0, 900.0], self.t),
            };
            let actions: Vec<UiAction> = out.into_ui_actions().collect();
            for action in actions.clone() { let _ = self.session.dispatch(action); }
            self.snap = snap_from(&mut self.session, Some(&self.snap), self.t);
            self.host.update_snapshot(self.snap.clone(), self.t);
            let _ = self.host.build_scene([1440.0, 900.0], 1.0, Some(true), self.t);
            actions
        }
        fn inactive_tab(&self, floating: bool) -> Option<(Panel, [f32; 2])> {
            let layout = self.host.latest_layout();
            let state = &self.session.state().workspace.layout;
            let floats = |group: u32| layout.resolved.as_ref().and_then(|r| r.groups.iter().find(|g| g.id == group)).is_some_and(|g| g.floating);
            layout.hits.iter().find_map(|(rect, hit)| match layout.parts.workspace(*hit) {
                Some(W::PanelTab { group, panel, .. }) if state.active_panel(panel) != Some(panel) && floats(group) == floating =>
                    Some((panel, [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5])),
                _ => None,
            })
        }
    }
    for floating in [false, true] {
        for device in [Device::Mouse, Device::Finger, Device::Pen] {
            let mut rig = Rig::new();
            if floating {
                let (panel, _) = rig.inactive_tab(false).expect("a docked group with an inactive tab");
                let group = rig.session.state().workspace.layout.panel_group(panel).expect("its group");
                let layout = rig.host.latest_layout();
                let grip = layout.hits.iter().find_map(|(rect, hit)| matches!(layout.parts.workspace(*hit), Some(W::TabStripDrag { group: g, .. }) if g == group)
                    .then_some(*rect)).expect("its tab strip");
                let start = [grip.x + grip.width - 4., grip.y + grip.height * 0.5];
                let _ = rig.step(Device::Mouse, ContactPhase::Down, start);
                for i in 1..=10 { let f = i as f32 / 10.; let _ = rig.step(Device::Mouse, ContactPhase::Move, [start[0] + (760. - start[0]) * f, start[1] + (460. - start[1]) * f]); }
                let _ = rig.step(Device::Mouse, ContactPhase::Up, [760., 460.]);
            }
            let (panel, at) = rig.inactive_tab(floating).unwrap_or_else(|| panic!("an inactive tab, floating {floating}"));
            let group = rig.session.state().workspace.layout.panel_group(panel).expect("its group");
            let mut looks = vec![rig.host.tab_look(group, panel)];
            for (phase, to) in [(ContactPhase::Down, at), (ContactPhase::Move, [at[0] + 3., at[1] + 2.]), (ContactPhase::Up, [at[0] + 3., at[1] + 2.])] {
                let _ = rig.step(device, phase, to);
                looks.push(rig.host.tab_look(group, panel));
            }
            assert_eq!(looks, [(false, false, false), (true, false, false), (true, false, false), (false, false, true)],
                "{device:?} tapping {panel:?} shows (pressed, dragging, selected) only pressed then selected, floating {floating}");
            assert_eq!(rig.session.state().workspace.layout.active_panel(panel), Some(panel), "{device:?} on {panel:?}, floating {floating}");
            let (other, at) = rig.inactive_tab(floating).unwrap_or_else(|| panic!("another inactive tab, floating {floating}"));
            let mut dragged = rig.step(device, ContactPhase::Down, at);
            for i in 1..=6 { dragged.extend(rig.step(device, ContactPhase::Move, [at[0] + 12. * i as f32, at[1] + 30. * i as f32])); }
            dragged.extend(rig.step(device, ContactPhase::Up, [at[0] + 72., at[1] + 180.]));
            assert!(!dragged.iter().any(|a| matches!(a, UiAction::SelectPanelTab { .. })), "{device:?} dragging {other:?} past slop moves it without a selection, floating {floating}");
        }
    }
}

#[test]
fn panel_scrollbars_are_centred_in_the_panel_margin_clear_of_every_control() {
    ctk::with_shared_measurer(|measurer| measurer.fonts().wait_until_ready());
    let viewport = [1440., 520.];
    let mut checked = 0;
    for preset in [WorkspacePreset::Painter, WorkspacePreset::Photographer, WorkspacePreset::Illustrator] {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 520], preset);
        session.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
        let snapshot = apply_host_measurements(&mut session, viewport, 1., 1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(snapshot, 0);
        let scrollbars = |host: &WorkspaceHost| host.latest_layout().hits.iter().filter_map(|(_, hit)| match host.latest_layout().parts.panel(*hit) {
            Some((_, PanelPart::Scrollbar { key, track })) => Some((key, track)),
            _ => None,
        }).collect::<Vec<_>>();
        let (_, inventory) = host.build_scene_with_inventory(viewport, 1., Some(true), 0);
        for (key, rest) in scrollbars(&host) {
            let band = rest.band();
            host.pointer_hover(Some([band.x + band.width * 0.5, band.y + band.height * 0.5]), 1);
            let (_, inventory_hovered) = host.build_scene_with_inventory(viewport, 1., Some(true), 2);
            let (_, hovered) = scrollbars(&host).into_iter().find(|(known, _)| *known == key).expect("the hovered scrollbar stays mounted");
            for (state, track, inventory) in [("rest", rest, &inventory), ("hover", hovered, &inventory_hovered)] {
                let bar = track.trough;
                let panel = inventory.panels.values().find(|panel| ctk_scene::Rect::from_array(panel.rect).contains([bar.x, bar.y])).expect("a panel owns the scrollbar");
                let edge = panel.rect[0] + panel.rect[2];
                let centre = bar.x + bar.width * 0.5;
                assert!(edge - bar.max_x() >= 0.99, "{preset:?} {} {state}: scrollbar {bar:?} touches the panel edge {edge}", panel.panel);
                let margin = layer_ui_kit::CAPY_METRICS.spacing.panel_inset;
                assert!((centre - (edge - margin * 0.5)).abs() <= 1., "{preset:?} {} {state}: scrollbar {bar:?} is not centred in the {margin} px margin before {edge}", panel.panel);
                let controls = panel.elements.iter()
                    .filter(|element| matches!(element.kind, ElementKind::Slider | ElementKind::Toggle | ElementKind::Segmented | ElementKind::MenuButton | ElementKind::Button))
                    .map(|element| ctk_scene::Rect::from_array(element.rect))
                    .filter(|rect| rect.y < track.viewport.max_y() && rect.max_y() > track.viewport.y)
                    .collect::<Vec<_>>();
                for rect in &controls {
                    assert!(rect.intersect(bar).is_empty(), "{preset:?} {} {state}: scrollbar {bar:?} overlaps {rect:?}", panel.panel);
                }
                let outer = controls.iter().map(|rect| rect.max_x()).fold(f32::MIN, f32::max);
                if outer > edge - margin - 1. {
                    assert!((centre - (outer + edge) * 0.5).abs() <= 1., "{preset:?} {} {state}: scrollbar {bar:?} is not centred between the controls ending at {outer} and {edge}", panel.panel);
                }
                checked += 1;
            }
            host.pointer_hover(None, 3);
        }
    }
    assert!(checked >= 6, "only {checked} scrollbar states were checked");
}

mod structure_audit;

#[test]
fn keyboard_focus_reaches_dock_tabs_whose_menu_key_opens_the_panel_menu_and_enter_selects_them() {
    let viewport = [1440.0_f32, 900.0_f32];
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let layout = &snap.layout.workspace.layout;
    let group = layout.panel_group(Panel::Layers).expect("layers group");
    let other = layout.group_panels(group).unwrap().iter().copied().find(|p| *p != Panel::Layers && layout.active_panel(*p) != Some(*p));
    let mut host = WorkspaceHost::new();
    host.set_reduced_motion(true);
    host.set_accessibility_active(false);
    host.update_snapshot(Arc::clone(&snap), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000);
    let tab = crate::a11y::panel_tab_node_id(group, Panel::Layers);
    assert!(host.focus_entries().iter().any(|entry| entry.node == tab), "dock tabs are keyboard focus stops");
    let key = |keysym| KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers::default() };
    let first = host.focus_entries()[0].node;
    let _ = host.apply_accessibility_action(accesskit::ActionRequest { action: accesskit::Action::Focus, target_tree: accesskit::TreeId::ROOT, target_node: first, data: None }, 1_500_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 1_600_000);
    let mut time = 2_000_000;
    for _ in 0..host.focus_entries().len() {
        if host.focused_a11y_node() == Some(tab) { break; }
        assert!(host.key_event(&key(ctk::text_edit::KEYSYM_TAB), time).consumed);
        let _ = host.build_scene(viewport, 1.0, Some(true), time);
        time += 1_000;
    }
    assert_eq!(host.focused_a11y_node(), Some(tab), "Tab reaches the Layers tab without assistive technology");
    let frame = host.build_scene(viewport, 1.0, Some(true), time);
    let rect = host.target_rect(TargetQuery::Tab(Panel::Layers)).expect("layers tab");
    assert!(find_focus_ring_around(&frame.scene, ctk_scene::Rect::new(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5, 0., 0.)).is_some(), "the focused tab paints a ring");
    assert!(host.key_event(&key(ctk::text_edit::KEYSYM_MENU), time).consumed);
    let menu = host.active_menu_popup().expect("the Menu key opens the tab's context menu");
    assert!(menu.items.iter().any(|item| matches!(item.action, Some(UiAction::Customize { action: layer_ui::CustomizationAction::ShowAllControls { panel: Panel::Layers } }))),
        "the tab menu offers Configure for its panel");
    if let Some(other) = other {
        let _ = host.key_event(&key(ctk::text_edit::KEYSYM_ESCAPE), time + 1);
        let _ = host.build_scene(viewport, 1.0, Some(true), time + 2);
        let other_tab = crate::a11y::panel_tab_node_id(group, other);
        let _ = host.apply_accessibility_action(accesskit::ActionRequest { action: accesskit::Action::Focus, target_tree: accesskit::TreeId::ROOT, target_node: other_tab, data: None }, time + 3);
        let out = host.key_event(&key(ctk::text_edit::KEYSYM_RETURN), time + 4);
        assert!(out.ui_actions().any(|action| *action == UiAction::SelectPanelTab { group, panel: other }), "Enter selects the focused tab");
    }
}

#[test]
fn configuring_the_first_tab_of_a_right_column_joins_it_to_the_configuration_column_with_a_concave_foot() {
    let viewport = [1440.0_f32, 900.0_f32];
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
    session.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::ShowAllControls { panel: Panel::Navigator } }).unwrap();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::new();
    host.set_reduced_motion(true);
    host.update_snapshot(Arc::clone(&snap), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);
    let frame = host.build_scene(viewport, 1.0, Some(true), 1_000_000_000);
    let (expansion, _) = host.latest_layout().expansion.clone().expect("the Navigator configuration is open");
    assert!(expansion.concave_join, "the Navigator is the first active tab of a right column");
    let join = layer_ui_kit::metrics::configuration::JOIN;
    let at = [expansion.bounds.x + expansion.preview.x - join, expansion.bounds.y + expansion.configuration.y - join];
    let panels = [layer_ui_kit::CapyTheme::light_default(), layer_ui_kit::CapyTheme::dark_default()].map(|theme| theme.palette.panel_opaque.0);
    let feet: Vec<_> = frame.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
        ctk_scene::DrawCmd::ConcaveFillet { rect, fill, .. } if (rect.width - join).abs() < 0.5 => Some((*rect, *fill)),
        _ => None,
    }).collect();
    assert!(feet.iter().any(|(rect, fill)| (rect.x - at[0]).abs() < 1.0 && (rect.y - at[1]).abs() < 1.0 && panels.contains(fill)),
        "an {join} px concave foot in the panel colour joins the tab to the column at {at:?}: {feet:?}");
}

#[test]
fn configuration_fields_under_the_checks_drive_the_brush_colour_and_layer_like_gtk() {
    use layer_ui::{CustomizationAction, PanelControl};
    let viewport = [1440.0_f32, 900.0_f32];
    let configured = |panel: Panel| {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        session.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel, visible: true } }).unwrap();
        session.dispatch(UiAction::Customize { action: CustomizationAction::ShowAllControls { panel } }).unwrap();
        let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut host = WorkspaceHost::new();
        host.set_reduced_motion(true);
        host.set_accessibility_active(true);
        host.update_snapshot(snap, 0);
        for t in 0..4 { let _ = host.build_scene(viewport, 1.0, Some(true), t * 200_000_000); }
        host
    };
    let field = |host: &WorkspaceHost, panel: Panel, control: PanelControl| {
        let tree = host.build_accessibility_tree();
        let author = format!("configure-{panel:?}-{control:?}");
        let (_, group) = tree.nodes.iter().find(|(_, node)| node.author_id() == Some(author.as_str())).unwrap_or_else(|| panic!("{author} is mounted"));
        let child = *group.children().first().unwrap_or_else(|| panic!("{author} holds its field"));
        let b = tree.nodes.iter().find(|(id, _)| *id == child).and_then(|(_, node)| node.bounds()).unwrap();
        ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32)
    };
    let tap = |host: &mut WorkspaceHost, rect: ctk_scene::Rect, t: u64| -> Vec<UiAction> {
        let at = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        let mut actions: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, viewport, t).into_ui_actions().collect();
        actions.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, at, viewport, t + 1).into_ui_actions());
        actions
    };
    let drag = |host: &mut WorkspaceHost, rect: ctk_scene::Rect, t: u64| -> Vec<UiAction> {
        let y = rect.y + rect.height * 0.5;
        let mut actions: Vec<_> = host.pointer_event(ContactPhase::Down, PointerButton::Primary, [rect.x + rect.width * 0.2, y], viewport, t).into_ui_actions().collect();
        actions.extend(host.pointer_event(ContactPhase::Move, PointerButton::Primary, [rect.x + rect.width * 0.7, y], viewport, t + 30_000_000).into_ui_actions());
        actions.extend(host.pointer_event(ContactPhase::Up, PointerButton::Primary, [rect.x + rect.width * 0.7, y], viewport, t + 60_000_000).into_ui_actions());
        actions
    };

    let mut sizes = configured(Panel::Sizes);
    let preset = field(&sizes, Panel::Sizes, PanelControl::SizePresets);
    assert!(tap(&mut sizes, preset, 1_000_000_000).iter().any(|a| matches!(a, UiAction::SetBrushSize { .. })), "a size preset sets the brush size");

    let mut brushes = configured(Panel::Brushes);
    let size = field(&brushes, Panel::Brushes, PanelControl::BrushSize);
    assert!(drag(&mut brushes, size, 1_000_000_000).iter().any(|a| matches!(a, UiAction::ToolSettingContact { id, .. } if id == "size")), "the size slider drags the brush size");
    let color = field(&brushes, Panel::Brushes, PanelControl::BrushColor);
    assert!(tap(&mut brushes, color, 2_000_000_000).contains(&UiAction::ColorSlotMenu { slot: layer_ui::ColorSlot::Foreground, library: false }), "the colour well edits the paint colour");
    let menu = field(&brushes, Panel::Brushes, PanelControl::Brushes);
    let _ = tap(&mut brushes, menu, 3_000_000_000);
    let popup = brushes.active_menu_popup().expect("the brush field opens its choices");
    assert!(popup.items.iter().any(|item| matches!(item.action, Some(UiAction::SelectBrush { .. }))), "the brush choices select a brush");

    let mut layers = configured(Panel::Layers);
    let opacity = field(&layers, Panel::Layers, PanelControl::LayerOpacity);
    assert!(drag(&mut layers, opacity, 1_000_000_000).iter().any(|a| matches!(a, UiAction::SetLayerOpacity { id: None, .. })), "the opacity slider sets the layer opacity");
    let actions = field(&layers, Panel::Layers, PanelControl::LayerActions);
    assert!(tap(&mut layers, actions, 2_000_000_000).iter().any(|a| matches!(a, UiAction::Invoke { command } if layer_ui::CommandId::LAYERS.contains(command))), "the first layer action runs");
}

#[test]
fn brush_settings_p6_header_menu_popover_and_focus_invariants() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::BrushSettingsAction;
    use layer_ui_kit::components::form::FormTarget as T;
    let node = |item, target| dialog_node(DialogItem::Brush(item), target);
    let viewport = [1400.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    if let Some(measure) = built.actions.iter().find(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Measure { .. } })).cloned() {
        session.dispatch(measure).unwrap();
    }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);

    let active_tab = node(B::Sections, T::Option(0));
    assert_eq!(host.focused_a11y_node(), Some(active_tab));

    let ctrl_f = host.key_event(&ctk::KeyPress {
        keysym: 0x66,
        utf8: "f".into(),
        modifiers: ctk::KeyModifiers::press_primary(ctk::PrimaryModifier::Control),
    }, 1_100_000);
    assert!(ctrl_f.consumed);
    assert_eq!(host.focused_a11y_node(), Some(node(B::Search, T::Field)));

    let f5 = host.key_event(&ctk::KeyPress { keysym: 0xffc2, utf8: String::new(), modifiers: ctk::KeyModifiers::default() }, 1_200_000);
    assert!(!f5.consumed);

    let file_node = host.build_accessibility_tree().nodes.iter()
        .find_map(|(id, n)| (n.label() == Some("File")).then_some(*id))
        .expect("File menu node");
    host.set_focused_a11y_node_keyboard(Some(file_node));
    let mut saw_focus = false;
    for step in 0..300 {
        let out = host.key_event(&ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_ISO_LEFT_TAB,
            utf8: String::new(),
            modifiers: ctk::KeyModifiers { shift: true, ..ctk::KeyModifiers::default() },
        }, 1_400_000 + step * 10_000);
        if out.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Focus { focused: true } })) {
            saw_focus = true;
            break;
        }
    }
    assert!(saw_focus);

    click_dialog(&mut host, &mut session, active_tab, &mut snap, 2_000_000);
    let typed = host.key_event(&ctk::KeyPress { keysym: 0x68, utf8: "h".into(), modifiers: ctk::KeyModifiers::default() }, 2_100_000);
    assert!(typed.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Search { query } } if query == "h")));
    assert_eq!(host.focused_a11y_node(), Some(node(B::Search, T::Field)));

    let more_pt = node_center(&mut host, node(B::Menu, T::Activate));
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, more_pt, viewport, 3_000_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, more_pt, viewport, 3_100_000);
    assert!(host.active_menu_popup().is_some());

    session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 3_200_000);
    assert!(host.active_menu_popup().is_none());

    session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 3_300_000);
    let pen_btn = node(B::Setting("size"), T::Pen);
    click_dialog(&mut host, &mut session, pen_btn, &mut snap, 3_400_000);
    let dyn_slider = node(B::Dynamic("size@pressure"), T::Slider);
    assert!(host.build_accessibility_tree().nodes.iter().any(|(n, _)| *n == dyn_slider));
    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 3_500_000);
    session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 }).unwrap();
    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 3_600_000);
    assert!(!host.build_accessibility_tree().nodes.iter().any(|(n, _)| *n == dyn_slider));
}

#[test]
fn brush_settings_p6_numeric_edit_row_menu_stylus_hold_and_rename_validation() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushSettingsAction, BrushSettingsSection, BrushTipShape};
    use layer_ui_kit::components::form::FormTarget as T;
    let node = |item, target| dialog_node(DialogItem::Brush(item), target);
    let viewport = [1400.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    if let Some(measure) = built.actions.iter().find(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Measure { .. } })).cloned() {
        session.dispatch(measure).unwrap();
    }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);

    let builtin_name_rect = {
        let layout = host.latest_layout();
        layout.hits.iter().find_map(|(r, h)| layout.parts.with_overlay(*h, |p| {
            (*p == crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart {
                item: DialogItem::Brush(B::Grip), target: T::Label,
            })).then_some(*r)
        }).flatten()).expect("built-in brush name has a hover and drag grip target")
    };
    let name_pt = [builtin_name_rect.x + 8.0, builtin_name_rect.y + 6.0];
    let _ = host.pointer_hover(Some(name_pt), 1_100_000);
    let due = host.next_timer_ns().expect("tooltip timer armed for built-in brush name");
    let _ = host.tick_timers(due);
    let tip = host.active_tooltip_popup().map(|p| p.kind.clone());
    assert!(matches!(tip, Some(ctk::PopupKind::Tooltip(t)) if *t.text == *snap.brush_settings.as_ref().unwrap().name_tooltip));
    let _ = host.pointer_hover(None, due + 10_000);

    let drag_down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, name_pt, viewport, due + 20_000);
    let drag_move = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [name_pt[0] + 40.0, name_pt[1] + 20.0], viewport, due + 30_000);
    let drag_up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, [name_pt[0] + 40.0, name_pt[1] + 20.0], viewport, due + 40_000);
    assert!(drag_down.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Down, .. } })));
    assert!(drag_move.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Move, .. } })));
    assert!(drag_up.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Drag { phase: ContactPhase::Up, .. } })));

    let readout = node(B::Setting("hardness"), T::Readout);
    let set_out = a11y_action(&mut host, accesskit::Action::SetValue, readout, Some(accesskit::ActionData::Value("42".into())), 2_000_000);
    let set_actions: Vec<_> = set_out.into_ui_actions().collect();
    assert!(set_actions.iter().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::SetToolSetting { id, value } if id == "hardness" && (*value - 0.42).abs() < 0.01))));
    for a in set_actions { session.dispatch(a).unwrap(); }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 2_100_000);

    let readout_pt = node_center(&mut host, readout);
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, readout_pt, viewport, 2_200_000);
    let _ = host.pointer_event(ContactPhase::Up, PointerButton::Primary, readout_pt, viewport, 2_300_000);
    let _ = host.key_event(&ctk::KeyPress { keysym: 0x35, utf8: "5".into(), modifiers: ctk::KeyModifiers::default() }, 2_400_000);
    let _ = host.key_event(&ctk::KeyPress { keysym: 0x30, utf8: "0".into(), modifiers: ctk::KeyModifiers::default() }, 2_500_000);
    let committed = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: "\r".into(), modifiers: ctk::KeyModifiers::default() }, 2_600_000);
    let committed_actions: Vec<_> = committed.into_ui_actions().collect();
    assert!(committed_actions.iter().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::SetToolSetting { id, value } if id == "hardness" && (*value - 0.50).abs() < 0.01))));
    for a in committed_actions { session.dispatch(a).unwrap(); }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 2_700_000);

    let wheel = host.scroll_event(readout_pt, [0.0, 1.0], 2_800_000);
    assert!(wheel.ui_actions().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::SetToolSetting { id, .. } if id == "hardness"))));

    let hardness_slider = node(B::Setting("hardness"), T::Slider);
    let slider_pt = node_center(&mut host, hardness_slider);
    let sec = host.secondary_click(slider_pt, 3_000_000);
    assert!(sec.consumed);
    let menu = host.active_menu_popup().expect("row menu opens on secondary click");
    let pen_dyn_item = menu.items.iter().find(|item| matches!(item.action, Some(UiAction::BrushSettings { action: BrushSettingsAction::OpenPenDynamics { ref setting } }) if setting == "hardness"));
    assert!(pen_dyn_item.is_some());
    let _ = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: ctk::KeyModifiers::default() }, 3_100_000);

    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Undo }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 3_200_000);
    assert!(session.state().brush_settings.as_ref().unwrap().can_redo);
    let stylus_down = host.dispatch_pointer(ctk::PointerEvent::pen(1, ctk::PointerPhase::Down, [slider_pt[0] - 40.0, slider_pt[1]], viewport, 3_300_000_000));
    assert!(!stylus_down.ui_actions().any(|a| matches!(a, UiAction::ToolbarEdit { .. } | UiAction::SetToolSetting { .. })));
    let hold_due = host.next_timer_ns().expect("stylus long-press timer armed");
    let _ = host.tick_timers(hold_due);
    assert!(host.active_menu_popup().is_some());
    let _ = host.dispatch_pointer(ctk::PointerEvent::pen(1, ctk::PointerPhase::Up, [slider_pt[0] - 40.0, slider_pt[1]], viewport, hold_due + 10_000));
    assert!(session.state().brush_settings.as_ref().unwrap().can_redo);
    let _ = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: ctk::KeyModifiers::default() }, hold_due + 20_000);

    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetTipShape { shape: BrushTipShape::Images } }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, hold_due + 100_000);
    let tree = host.build_accessibility_tree();
    let checkboxes: Vec<_> = tree.nodes.iter().filter(|(_, n)| n.role() == accesskit::Role::CheckBox).collect();
    assert!(!checkboxes.is_empty());
    assert!(checkboxes.iter().any(|(_, n)| n.toggled() == Some(accesskit::Toggled::True)));
    assert!(checkboxes.iter().any(|(_, n)| n.toggled() == Some(accesskit::Toggled::False)));
    assert!(tree.nodes.iter().any(|(_, n)| n.role() == accesskit::Role::Button && n.label() == Some("Import tip image")));

    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Texture } }).unwrap();
    let tex_asset = session.state().brush_settings.as_ref().unwrap().texture_well.as_ref().unwrap().tiles[1].id.to_string();
    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SelectTextureImage { asset: Some(tex_asset) } }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, hold_due + 200_000);
    assert!(session.state().brush_settings.as_ref().unwrap().texture_well.as_ref().unwrap().changed);
    click_dialog(&mut host, &mut session, node(B::Textures, T::Reset), &mut snap, hold_due + 300_000);
    assert!(!session.state().brush_settings.as_ref().unwrap().texture_well.as_ref().unwrap().changed);
    assert!(session.state().brush_settings.as_ref().unwrap().name_check.is_none());

    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, hold_due + 400_000);
    assert!(session.state().brush_settings.as_ref().unwrap().name_check.is_some());
    let name_node = node(B::Name, T::Field);
    let _ = a11y_action(&mut host, accesskit::Action::SetValue, name_node, Some(accesskit::ActionData::Value("Paintbrush".into())), hold_due + 500_000);
    let built = host.build_scene(viewport, 1.0, Some(true), hold_due + 510_000);
    let expected_err = session.state().brush_settings.as_ref().unwrap().name_check.as_ref().unwrap().error("Paintbrush").unwrap().to_owned();
    assert!(built.scene.display_list.commands.iter().any(|cmd| matches!(cmd, ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == expected_err)));
    let enter_invalid = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: "\r".into(), modifiers: ctk::KeyModifiers::default() }, hold_due + 520_000);
    assert!(!enter_invalid.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Rename { .. } } | UiAction::ToolbarEdit { .. })));
    let blurred = host.focus_canvas(hold_due + 530_000);
    assert!(blurred.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::CancelRename })));
}

#[test]
fn brush_settings_p6_pen_curve_escape_right_click_focus_and_scroll_preservation() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushSettingsAction, BrushSettingsSection, CurveEditorAction};
    use layer_ui_kit::components::form::FormTarget as T;
    let node = |item, target| dialog_node(DialogItem::Brush(item), target);
    let viewport = [1400.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    if let Some(measure) = built.actions.iter().find(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Measure { .. } })).cloned() {
        session.dispatch(measure).unwrap();
    }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);

    let pen_idx = session.state().brush_settings.as_ref().unwrap().sections.iter().position(|g| g.section == BrushSettingsSection::Pen).unwrap();
    click_dialog(&mut host, &mut session, node(B::Sections, T::Option(pen_idx)), &mut snap, 2_000_000);
    let input = session.state().brush_settings.as_ref().unwrap().pen.active[0].clone();
    let baseline = input.curve.points.clone();
    let curve_node = node(B::Curve(input.input), T::Surface);
    let at = node_center(&mut host, curve_node);

    let down = host.pointer_event(ContactPhase::Down, PointerButton::Primary, at, viewport, 3_000_000);
    assert_eq!(host.focused_a11y_node(), Some(curve_node));
    for a in down.into_ui_actions() { session.dispatch(a).unwrap(); }
    let moved = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [at[0] + 15.0, at[1] - 25.0], viewport, 3_100_000);
    for a in moved.into_ui_actions() { session.dispatch(a).unwrap(); }
    let esc = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: ctk::KeyModifiers::default() }, 3_200_000);
    let esc_actions: Vec<_> = esc.into_ui_actions().collect();
    assert!(!esc_actions.iter().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Close })));
    assert!(esc_actions.iter().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::CurveEditor { action: CurveEditorAction::Contact { phase: ContactPhase::Cancel, .. }, .. }))));
    for a in esc_actions { session.dispatch(a).unwrap(); }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 3_300_000);
    assert!(session.state().brush_settings.is_some());
    assert_eq!(session.state().brush_settings.as_ref().unwrap().pen.active[0].curve.points, baseline);

    let ctrl_z = host.key_event(&ctk::KeyPress {
        keysym: 0x7a, utf8: "z".into(), modifiers: ctk::KeyModifiers::press_primary(ctk::PrimaryModifier::Control),
    }, 3_400_000);
    assert!(!ctrl_z.consumed);

    let rclick = host.secondary_click(at, 3_500_000);
    assert!(rclick.ui_actions().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::CurveEditor { action: CurveEditorAction::RemoveAt { .. }, .. }))));

    let short_vp = [1400.0, 480.0];
    session.set_viewport(short_vp, [1400, 480]).unwrap();
    snap = snap_from(&mut session, Some(&snap), 3_600_000);
    host.update_snapshot(snap.clone(), 3_600_000);
    let built = host.build_scene(short_vp, 1.0, Some(true), 3_600_000);
    for a in built.actions { session.dispatch(a).unwrap(); }
    snap = snap_from(&mut session, Some(&snap), 3_650_000);
    host.update_snapshot(snap.clone(), 3_650_000);
    let _ = host.build_scene(short_vp, 1.0, Some(true), 3_650_000);
    let tip_node = node(B::Sections, T::Option(0));
    let tip_bounds = host.build_accessibility_tree().nodes.iter()
        .find(|(id, _)| *id == tip_node)
        .and_then(|(_, n)| n.bounds())
        .expect("Tip rail tab bounds");
    let tip_pt = [((tip_bounds.x0 + tip_bounds.x1) * 0.5) as f32, ((tip_bounds.y0 + tip_bounds.y1) * 0.5) as f32];
    let (rail_key, rail_binding) = host.latest_layout().scroll_bindings.iter()
        .find(|(_, b)| b.axis == ctk::GestureAxis::Vertical && b.viewport_rect.contains(tip_pt))
        .map(|(k, b)| (*k, *b))
        .expect("desktop rail scroll binding");
    assert!(rail_binding.max_scroll_y > 0.0);
    let _ = host.scroll_event([rail_binding.viewport_rect.x + 20.0, rail_binding.viewport_rect.y + 40.0], [0.0, 80.0], 3_700_000);
    let _ = host.build_scene(short_vp, 1.0, Some(true), 3_800_000);
    assert!(host.latest_layout().scroll_bindings.get(&rail_key).unwrap().built_offset_y > 0.0);

    let narrow_vp = [412.0, 860.0];
    session.set_viewport(narrow_vp, [412, 860]).unwrap();
    snap = snap_from(&mut session, Some(&snap), 4_000_000);
    host.update_snapshot(snap.clone(), 4_000_000);
    let built = host.build_scene(narrow_vp, 1.0, Some(true), 4_000_000);
    for a in built.actions { session.dispatch(a).unwrap(); }
    snap = snap_from(&mut session, Some(&snap), 4_050_000);
    host.update_snapshot(snap.clone(), 4_050_000);
    let _ = host.build_scene(narrow_vp, 1.0, Some(true), 4_050_000);
    let (strip_key, strip_rect) = host.latest_layout().scroll_bindings.iter()
        .find(|(_, b)| b.axis == ctk::GestureAxis::Horizontal)
        .map(|(k, b)| (*k, b.viewport_rect))
        .expect("narrow chip strip scroll");
    let _ = host.scroll_event([strip_rect.x + 20.0, strip_rect.y + 10.0], [80.0, 0.0], 4_100_000);
    let _ = host.build_scene(narrow_vp, 1.0, Some(true), 4_200_000);
    let before_strip = host.latest_layout().scroll_bindings.get(&strip_key).unwrap().built_offset_y;
    assert!(before_strip > 0.0);
    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Color } }).unwrap();
    snap = snap_from(&mut session, Some(&snap), 4_300_000);
    host.update_snapshot(snap.clone(), 4_300_000);
    let _ = host.build_scene(narrow_vp, 1.0, Some(true), 4_300_000);
    let after_strip = host.latest_layout().scroll_bindings.get(&strip_key).unwrap().built_offset_y;
    assert!((after_strip - before_strip).abs() < 0.5);
}

#[test]
fn tool_set_reveals_newly_duplicated_offscreen_brush() {
    use layer_ui::BrushSettingsAction;
    let viewport = [1100.0, 760.0];
    let mut session = test_session();
    let _ = session.dispatch(UiAction::Customize {
        action: CustomizationAction::SetPanelVisible { panel: Panel::Brushes, visible: true },
    });
    if let Some(group) = session.state().workspace.layout.panel_group(Panel::Brushes) {
        let _ = session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Brushes });
    }
    session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    let mut host = WorkspaceHost::new();
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    for i in 0..16 {
        session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
        if i == 15 {
            let id = session.state().brush.preset;
            session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Rename { id, name: "宽画笔拷贝".into() } }).unwrap();
        } else {
            session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::CancelRename }).unwrap();
        }
    }
    snap = snap_from(&mut session, Some(&snap), 2);
    host.update_snapshot(snap.clone(), 1_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000);
    let brushes_key = crate::panel_ctx::scroll_keys::for_panel(Panel::Brushes);
    let binding = host.latest_layout().scroll_bindings.get(&brushes_key).copied().expect("Brushes scroll binding");
    assert!(binding.max_scroll_y > 0.0);
    assert!(binding.built_offset_y > 0.0);
    assert!((host.scroll_offset(brushes_key) - binding.built_offset_y).abs() < 0.5);
}

#[test]
fn brush_settings_stale_menu_press_and_slider_drag_never_affect_switched_brush() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushSettingsAction, BrushSettingsSection, BrushTipShape};
    use layer_ui_kit::components::form::FormTarget as T;
    let node = |item, target| dialog_node(DialogItem::Brush(item), target);
    let viewport = [1400.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let id_a = session.state().brush.preset;
    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Rename { id: id_a, name: "Custom A".into() } }).unwrap();
    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
    let id_b = session.state().brush.preset;
    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Rename { id: id_b, name: "Custom B".into() } }).unwrap();
    assert_ne!(id_a, id_b);
    session.dispatch(UiAction::SelectBrush { id: id_a }).unwrap();

    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap_a = snap_from(&mut session, None, 1);
    host.update_snapshot(snap_a.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    if let Some(measure) = built.actions.iter().find(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Measure { .. } })).cloned() {
        session.dispatch(measure).unwrap();
    }
    snap_a = snap_from(&mut session, Some(&snap_a), 2);
    host.update_snapshot(snap_a.clone(), 1_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 1_000_000);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);

    let more_pt = node_center(&mut host, node(B::Menu, T::Activate));
    session.dispatch(UiAction::SelectBrush { id: id_b }).unwrap();
    let snap_b = snap_from(&mut session, Some(&snap_a), 3);
    host.update_snapshot(snap_b.clone(), 2_000_000);

    let _ = host.dispatch_pointer_for_scene(
        ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, more_pt, viewport, 2_100_000),
        1,
        None,
    );
    let _ = host.dispatch_pointer_for_scene(
        ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Up, more_pt, viewport, 2_200_000),
        1,
        None,
    );
    if let Some(popup) = host.active_menu_popup()
        && let Some(delete_item) = popup.items.iter().find(|i| matches!(&i.action, Some(UiAction::ToolbarEdit { action, .. }) if matches!(action.as_ref(), UiAction::BrushSettings { action: BrushSettingsAction::Delete })))
    {
        let delete_pt = host.menu_row_center(delete_item.rect);
        let clicked = host.popup_pointer_click(delete_pt);
        for action in clicked.into_ui_actions() {
            let _ = session.dispatch(action);
        }
    }
    assert_eq!(session.state().brush.preset, id_b);
    let after_snap = snap_from(&mut session, Some(&snap_b), 4);
    assert!(after_snap.brush.tool_set.subtools.iter().any(|b| b.label.as_ref() == "Custom B"), "stale delete for A must never delete B");

    session.dispatch(UiAction::SelectBrush { id: id_a }).unwrap();
    let mut snap = snap_from(&mut session, Some(&after_snap), 5);
    host.update_snapshot(snap.clone(), 3_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 3_000_000);
    host.record_submitted_scene(2);
    host.ack_scene_presented(2);
    let hardness_b_before = after_snap.brush_settings.as_ref().unwrap().row("hardness").unwrap().setting.value;
    let slider_pt = node_center(&mut host, node(B::Setting("hardness"), T::Slider));
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, slider_pt, viewport, 3_100_000);
    assert!(host.has_pointer_capture());

    session.dispatch(UiAction::SelectBrush { id: id_b }).unwrap();
    snap = snap_from(&mut session, Some(&snap), 6);
    host.update_snapshot(snap.clone(), 3_200_000);
    assert!(!host.has_pointer_capture(), "switching brush must cancel live Brush Settings slider capture");
    let after_move = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [slider_pt[0] + 60.0, slider_pt[1]], viewport, 3_300_000);
    let after_up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, [slider_pt[0] + 60.0, slider_pt[1]], viewport, 3_400_000);
    for a in after_move.into_ui_actions().chain(after_up.into_ui_actions()) {
        let _ = session.dispatch(a);
    }
    let hardness_b_after = session.state().brush_settings.as_ref().unwrap().row("hardness").unwrap().setting.value;
    assert!((hardness_b_after - hardness_b_before).abs() < 0.001, "cancelled drag must not edit brush B");

    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetTipShape { shape: BrushTipShape::Image } }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 4_000_000);
    host.record_submitted_scene(3);
    host.ack_scene_presented(3);
    let tip_import_idx = snap.brush_settings.as_ref().unwrap().tip_well.as_ref().unwrap().tiles.len();
    let tip_import = a11y_click(&mut host, node(B::TipImages, T::Option(tip_import_idx)), 4_100_000);
    assert!(tip_import.ui_actions().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::BrushSettings { action: BrushSettingsAction::ImportTip }))));

    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Texture } }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 4_200_000);
    host.record_submitted_scene(4);
    host.ack_scene_presented(4);
    let tex_import_idx = snap.brush_settings.as_ref().unwrap().texture_well.as_ref().unwrap().tiles.len();
    let tex_import = a11y_click(&mut host, node(B::Textures, T::Option(tex_import_idx)), 4_300_000);
    assert!(tex_import.ui_actions().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::BrushSettings { action: BrushSettingsAction::ImportTexture }))));

    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Color } }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 4_400_000);
    host.record_submitted_scene(5);
    host.ack_scene_presented(5);
    let color_id = snap.brush_settings.as_ref().unwrap().shown.iter().flat_map(|g| g.colors.iter()).next().unwrap().id;
    let color_click = a11y_click(&mut host, node(B::Color(color_id), T::Activate), 4_500_000);
    assert!(color_click.ui_actions().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::OpenBrush { .. } }))));
}

#[test]
fn brush_settings_rows_and_pen_popover_share_localized_numeric_control_and_touch_scrub() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::BrushSettingsAction;
    use layer_ui_kit::components::form::{FormPart, FormTarget as T};
    let node = |item, target| dialog_node(DialogItem::Brush(item), target);
    let viewport = [1400.0, 900.0];
    let mut session = UiSession::blank_localized(DummyRenderer::default(), [1400, 900], Platform::Gtk, Localizer::shared(UiLanguage::French)).unwrap();
    let layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
    let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
    let _ = session.adopt_workspace(prepared).unwrap();
    let _ = session.finish_workspace_startup();
    session.set_host_attention(true);
    session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    if let Some(measure) = built.actions.iter().find(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Measure { .. } })).cloned() {
        session.dispatch(measure).unwrap();
    }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);

    click_dialog(&mut host, &mut session, node(B::Setting("size"), T::Pen), &mut snap, 2_000_000);
    let loc = &snap.settings.localization;
    let view = snap.brush_settings.as_ref().unwrap();
    let hardness_label = view.row("hardness").unwrap().setting.label.clone();
    let pressure_label = view.row("size").unwrap().setting.details.dynamics.iter().find(|d| d.setting.id == "size@pressure").unwrap().setting.label.clone();

    let tree = host.build_accessibility_tree();
    let find = |id| tree.nodes.iter().find(|(n, _)| *n == id).map(|(_, node)| node).unwrap_or_else(|| panic!("missing a11y node {id:?}"));
    for (item, label) in [(B::Setting("hardness"), hardness_label.as_ref()), (B::Dynamic("size@pressure"), pressure_label.as_ref())] {
        let slider = find(node(item, T::Slider));
        assert!(slider.supports_action(accesskit::Action::Increment));
        assert!(slider.supports_action(accesskit::Action::Decrement));
        assert!(slider.supports_action(accesskit::Action::SetValue));
        let readout = find(node(item, T::Readout));
        let expected_edit = layer_ui::NumericLabels::new(label, loc).edit;
        assert_eq!(readout.label(), Some(expected_edit.as_str()));
        assert!(!expected_edit.contains("Edit "), "French readout label must not contain English Edit: {expected_edit}");
    }

    let inc = a11y_action(&mut host, accesskit::Action::Increment, node(B::Setting("hardness"), T::Slider), None, 3_000_000);
    assert!(inc.ui_actions().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::SetToolSetting { id, .. } if id == "hardness"))));
    let dec = a11y_action(&mut host, accesskit::Action::Decrement, node(B::Dynamic("size@pressure"), T::Slider), None, 3_100_000);
    assert!(dec.ui_actions().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::SetToolSetting { id, .. } if id == "size@pressure"))));
    let set_num = a11y_action(&mut host, accesskit::Action::SetValue, node(B::Dynamic("size@pressure"), T::Slider), Some(accesskit::ActionData::NumericValue(0.6)), 3_200_000);
    assert!(set_num.ui_actions().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(action.as_ref(), UiAction::SetToolSetting { id, value } if id == "size@pressure" && (*value - 0.6).abs() < 0.01))));

    let part = crate::overlays::OverlayPart::Form(FormPart { item: DialogItem::Brush(B::Setting("hardness")), target: T::Readout });
    let offers = part.gesture_offers(ctk::PointerSource::Touch { id: 1 }).expect("readout touch gesture offers");
    assert_eq!(format!("{offers:?}"), format!("{:?}", ctk::GestureOffers::TAP | ctk::GestureOffers::VERTICAL));
}

#[test]
fn brush_settings_space_activation_type_menu_disabled_eye_rebound_shortcut_and_section_icons() {
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::BrushSettingsAction;
    use layer_ui_kit::components::form::{FormPart, FormTarget as T};
    let node = |item, target| dialog_node(DialogItem::Brush(item), target);
    let viewport = [1400.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    if let Some(measure) = built.actions.iter().find(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Measure { .. } })).cloned() {
        session.dispatch(measure).unwrap();
    }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);

    let desktop_scene = host.build_scene(viewport, 1.0, Some(true), 1_050_000);
    for section in &snap.brush_settings.as_ref().unwrap().sections {
        assert!(
            desktop_scene.scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { icon, .. } if icon.as_str() == section.icon)),
            "desktop sidebar must paint section icon {} for {:?}",
            section.icon,
            section.section
        );
    }

    let more_node = node(B::More, T::Activate);
    host.set_focused_a11y_node_keyboard(Some(more_node));
    let space = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_SPACE, utf8: " ".into(), modifiers: KeyModifiers::default() }, 1_100_000);
    assert!(space.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::More { .. } })));
    assert!(!space.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Search { .. } })));
    let letter_on_button = host.key_event(&ctk::KeyPress { keysym: 0x73, utf8: "s".into(), modifiers: KeyModifiers::default() }, 1_150_000);
    assert!(!letter_on_button.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Search { .. } })));

    let sec_tab = node(B::Sections, T::Option(1));
    host.set_focused_a11y_node_keyboard(Some(sec_tab));
    let tab_space = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_SPACE, utf8: " ".into(), modifiers: KeyModifiers::default() }, 1_200_000);
    assert!(tab_space.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Section { .. } })));
    assert!(!tab_space.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Search { .. } })));
    let letter_on_rail = host.key_event(&ctk::KeyPress { keysym: 0x73, utf8: "s".into(), modifiers: KeyModifiers::default() }, 1_250_000);
    assert!(letter_on_rail.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Search { query } } if query == "s")));

    session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::SetType { brush_type: layer_ui::BrushType::DryMedia } }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_400_000);
    let type_label_rect = {
        let layout = host.latest_layout();
        layout.hits.iter().find_map(|(r, h)| layout.parts.with_overlay(*h, |p| {
            (*p == crate::overlays::OverlayPart::Form(FormPart { item: DialogItem::Brush(B::Type), target: T::Row })).then_some(*r)
        }).flatten()).expect("Type label hit rect")
    };
    let sec_type = host.secondary_click([type_label_rect.x + 8.0, type_label_rect.y + 8.0], 1_500_000);
    assert!(sec_type.consumed);
    assert!(host.active_menu_popup().is_some_and(|m| m.items.iter().any(|i| matches!(i.action, Some(UiAction::ToolbarEdit { .. })))));
    let _ = host.close_menu_popup();

    let size_eye_node = node(B::Setting("size"), T::Eye);
    let tree = host.build_accessibility_tree();
    let eye_a11y = tree.nodes.iter().find(|(id, _)| *id == size_eye_node).map(|(_, n)| n).expect("always-on eye a11y node");
    assert!(eye_a11y.is_disabled());
    assert!(!eye_a11y.supports_action(accesskit::Action::Click));
    let eye_rect = {
        let layout = host.latest_layout();
        layout.hits.iter().find_map(|(r, h)| layout.parts.with_overlay(*h, |p| {
            (*p == crate::overlays::OverlayPart::Form(FormPart { item: DialogItem::Brush(B::Setting("size")), target: T::Eye })).then_some(*r)
        }).flatten()).expect("always-on eye hover rect")
    };
    let eye_pt = [eye_rect.x + eye_rect.width * 0.5, eye_rect.y + eye_rect.height * 0.5];
    let _ = host.pointer_hover(Some(eye_pt), 1_600_000);
    let eye_tip_due = host.next_timer_ns().expect("always-on eye arms tooltip timer");
    let _ = host.tick_timers(eye_tip_due);
    assert!(host.active_tooltip_popup().is_some());
    let eye_click = host.pointer_click(eye_pt, viewport, eye_tip_due + 10_000);
    assert!(!eye_click.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { .. } } | UiAction::ToolbarEdit { .. })));

    let mut rebound = (*snap).clone();
    let mut settings = (*rebound.settings).clone();
    settings.settings.shortcuts.insert(
        CommandId::EditBrush.shortcut_id(),
        vec![layer_ui::KeyChord::new("f6", layer_ui::Modifiers::default())],
    );
    rebound.settings = Arc::new(settings);
    host.update_snapshot(Arc::new(rebound), 2_000_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 2_000_000);
    host.set_focused_a11y_node_keyboard(Some(node(B::Search, T::Field)));
    let f6 = host.key_event(&ctk::KeyPress { keysym: 0xffc3, utf8: String::new(), modifiers: KeyModifiers::default() }, 2_100_000);
    assert!(!f6.consumed, "rebound EditBrush shortcut F6 must pass through");

    let narrow_vp = [412.0, 860.0];
    session.set_viewport(narrow_vp, [412, 860]).unwrap();
    snap = snap_from(&mut session, Some(&snap), 10);
    host.update_snapshot(snap.clone(), 3_000_000);
    let narrow_built = host.build_scene(narrow_vp, 1.0, Some(true), 3_000_000);
    for a in narrow_built.actions { session.dispatch(a).unwrap(); }
    snap = snap_from(&mut session, Some(&snap), 11);
    host.update_snapshot(snap.clone(), 3_100_000);
    let narrow_scene = host.build_scene(narrow_vp, 1.0, Some(true), 3_100_000);
    assert!(
        !narrow_scene.scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-brush-stroke-symbolic")),
        "narrow strip chips remain text-only"
    );
}

#[test]
fn every_momentum_user_decelerates_monotonically_from_the_release_frame_without_pause() {
    use crate::overlays::OverlayPart as OP;
    use ctk::{PointerEvent, PointerPhase as Phase};

    const FRAME_60: u64 = 16_666_667;
    let assert_monotonic = |label: &str, last_drag: f32, post: &[f32], dir: f32| {
        let mut prev = last_drag;
        let mut deltas = Vec::new();
        for &value in post {
            deltas.push((value - prev) * dir);
            prev = value;
        }
        let moving = deltas.iter().rposition(|&d| d.abs() > 1e-2).map_or(0, |i| i + 1);
        assert!(moving >= 3, "{label}: expected post-release motion, got {deltas:?}");
        assert!(deltas[0] > 0.0, "{label}: release frame paused or reversed: {deltas:?}");
        for i in 0..moving {
            assert!(deltas[i] > 0.0, "{label}: zero or backwards frame at {i}: {deltas:?}");
            if i > 0 && (i + 1 < moving || deltas[i] > 0.35) {
                assert!(deltas[i] < deltas[i - 1] + 0.05, "{label}: step {i} did not decrease: {deltas:?}");
            }
        }
        assert!(deltas[moving - 1] < deltas[0], "{label}: displacement did not decrease: {deltas:?}");
    };

    for pen in [false, true] {
        let mut list = PresentedList::brushes(pen, 0.0);
        let mut t = 1_000_000_000u64;
        let steps: Vec<f32> = (1..=6).map(|i| -8.0 * i as f32).collect();
        let drag = list.drag(&steps, &mut t);
        let last_drag = drag.last().unwrap().1;
        let post = list.release(-48.0, &mut t);
        assert_monotonic(if pen { "scroll fling (pen)" } else { "scroll fling (finger)" }, last_drag, &post, 1.0);
    }

    {
        let viewport = [1600.0, 1000.0];
        let mut session = test_session();
        let panel = Panel::Layers;
        let group = session.state().workspace.layout.panel_group(panel).unwrap();
        let column = session.state().workspace.layout.column_for_group(group).unwrap();
        for action in [
            CustomizationAction::SetColumnDrawers { column, drawers: true },
            CustomizationAction::SetColumnCollapsed { group: column, collapsed: true },
        ] {
            session.dispatch(UiAction::Customize { action }).unwrap();
        }
        let mut host = WorkspaceHost::new();
        let mut snapshot = snap_from(&mut session, None, 1);
        let mut seq = 1u64;
        let mut t = 1_000_000_000u64;
        let mut step_frame = |host: &mut WorkspaceHost, session: &mut UiSession<DummyRenderer>, snapshot: &mut Arc<UiSnapshot>, actions: Vec<UiAction>, at: u64| {
            for action in actions { session.dispatch(action).unwrap(); }
            seq += 1;
            *snapshot = snap_from(session, Some(snapshot), seq);
            host.update_snapshot(snapshot.clone(), at);
            let _ = host.build_scene(viewport, 1.0, Some(true), at);
        };
        step_frame(&mut host, &mut session, &mut snapshot, Vec::new(), t);
        let icon = host.target_rect(TargetQuery::Collapsed(panel)).unwrap();
        let from = [icon.x + icon.width * 0.5, icon.y + icon.height * 0.5];
        let inward = (host.resolved_layout().unwrap().work_area.x + host.resolved_layout().unwrap().work_area.width * 0.5 - from[0]).signum();
        let ev = |phase, x: f32, at: u64| PointerEvent::touch(13, phase, [x, from[1]], viewport, at);
        const FRAME_120: u64 = 8_333_333;
        let _ = host.dispatch_pointer(ev(Phase::Down, from[0], t));
        t += FRAME_120;
        let claimed: Vec<_> = host.dispatch_pointer(ev(Phase::Move, from[0] + inward * 32.0, t)).into_ui_actions().collect();
        step_frame(&mut host, &mut session, &mut snapshot, claimed, t);
        let mut x = from[0] + inward * 32.0;
        let mut last_width = 0.0;
        for _ in 0..5 {
            t += FRAME_120;
            x += inward * 32.0;
            let moved: Vec<_> = host.dispatch_pointer(ev(Phase::Move, x, t)).into_ui_actions().collect();
            step_frame(&mut host, &mut session, &mut snapshot, moved, t);
            last_width = host.target_rect(TargetQuery::Drawer).unwrap().width;
        }
        t += FRAME_120;
        let released: Vec<_> = host.dispatch_pointer(ev(Phase::Up, x, t)).into_ui_actions().collect();
        step_frame(&mut host, &mut session, &mut snapshot, released, t);
        let mut widths = vec![host.target_rect(TargetQuery::Drawer).unwrap().width];
        for _ in 0..60 {
            t += FRAME_120;
            step_frame(&mut host, &mut session, &mut snapshot, Vec::new(), t);
            widths.push(host.target_rect(TargetQuery::Drawer).unwrap().width);
            if !host.has_animating_drawers() { break; }
        }
        assert_monotonic("drawer swipe open", last_width, &widths, 1.0);
    }

    {
        let viewport = [1440.0, 720.0];
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 720], WorkspacePreset::Illustrator);
        session.dispatch(UiAction::Invoke { command: CommandId::FrequencySeparation }).unwrap();
        let mut host = WorkspaceHost::new();
        let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 0);
        let mut t = 1_000_000_000u64;
        let settled_scene = host.build_scene(viewport, 1.0, Some(true), t);
        let card_rect = host.latest_layout().hits.iter().find_map(|(r, h)| {
            host.latest_layout().parts.with_overlay(*h, |p| (*p == OP::DialogCard).then_some(*r)).flatten()
        }).expect("bottom sheet card");
        let card_y_in = |scene: &ctk_scene::SceneTransaction| -> Option<f32> {
            scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                DrawCmd::QuadSdf { rect, .. } if (rect.width - card_rect.width).abs() < 2.0 && (rect.height - card_rect.height).abs() < 2.0 =>
                    Some(cmd.world_bounds(&scene.transforms).y),
                _ => None,
            }).next()
        };
        let rest_y = card_y_in(&settled_scene.scene).expect("sheet card draw cmd");
        let start = [card_rect.x + card_rect.width * 0.5, card_rect.y + 40.0];
        let _ = host.touch_event(31, ContactPhase::Down, start, viewport, t);
        let mut y = start[1];
        let mut last_y = rest_y;
        for _ in 0..4 {
            t += FRAME_60;
            y += 28.0;
            let _ = host.touch_event(31, ContactPhase::Move, [start[0], y], viewport, t);
            let built = host.build_scene(viewport, 1.0, Some(true), t);
            last_y = card_y_in(&built.scene).expect("held sheet y");
        }
        t += FRAME_60;
        let up = host.touch_event(31, ContactPhase::Up, [start[0], y], viewport, t);
        let actions: Vec<_> = up.into_ui_actions().collect();
        assert!(!actions.is_empty(), "sheet fling emits dismiss action");
        let rel = host.build_scene(viewport, 1.0, Some(true), t);
        let mut ys = vec![card_y_in(&rel.scene).expect("release frame sheet y")];
        for action in actions { session.dispatch(action).unwrap(); }
        snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
        host.update_snapshot(snap, t + FRAME_60);
        for _ in 0..30 {
            t += FRAME_60;
            let built = host.build_scene(viewport, 1.0, Some(true), t);
            match card_y_in(&built.scene) {
                Some(cy) => ys.push(cy),
                None => break,
            }
        }
        assert_monotonic("bottom sheet dismiss", last_y, &ys, 1.0);
    }

    {
        let viewport = [411.0, 869.0];
        let mut session = test_session_with_preset(Platform::Gtk, [411, 869], WorkspacePreset::Painter);
        session.dispatch(UiAction::Invoke { command: CommandId::Settings }).unwrap();
        session.dispatch(UiAction::Preferences { action: layer_ui::PreferenceAction::Page { page: layer_ui::SettingsPage::Touch } }).unwrap();
        let mut host = WorkspaceHost::new();
        let mut snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 0);
        let mut t = 1_000_000_000u64;
        let _ = host.build_scene(viewport, 1.0, Some(true), t);
        let body = host.latest_layout().hits.iter().find_map(|(r, h)| {
            host.latest_layout().parts.with_overlay(*h, |p| matches!(p, OP::DialogBody(_)).then_some(*r)).flatten()
        }).expect("settings subpage body");
        let page_x = |scene: &ctk_scene::SceneTransaction| -> Option<f32> {
            scene.display_list.commands.iter().filter_map(|cmd| {
                let tx = cmd.transform();
                let x = scene.transforms.get(tx)?.translation[0];
                (x > 1.0 && x < viewport[0] + 1.0).then_some(x)
            }).max_by(f32::total_cmp)
        };
        let start = [body.x + 24.0, body.y + body.height * 0.5];
        let _ = host.touch_event(41, ContactPhase::Down, start, viewport, t);
        let mut x = start[0];
        let mut last_x = 0.0;
        for _ in 0..6 {
            t += FRAME_60;
            x += 45.0;
            let _ = host.touch_event(41, ContactPhase::Move, [x, start[1]], viewport, t);
            let built = host.build_scene(viewport, 1.0, Some(true), t);
            last_x = page_x(&built.scene).expect("held subpage x");
        }
        t += FRAME_60;
        let up = host.touch_event(41, ContactPhase::Up, [x, start[1]], viewport, t);
        let actions: Vec<_> = up.into_ui_actions().collect();
        assert!(!actions.is_empty(), "nav swipe emits back action");
        let rel = host.build_scene(viewport, 1.0, Some(true), t);
        let mut xs = vec![page_x(&rel.scene).expect("release frame subpage x")];
        for action in actions { session.dispatch(action).unwrap(); }
        snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
        host.update_snapshot(snap, t + FRAME_60);
        for _ in 0..30 {
            t += FRAME_60;
            let built = host.build_scene(viewport, 1.0, Some(true), t);
            match page_x(&built.scene) {
                Some(px) => xs.push(px),
                None => break,
            }
        }
        assert_monotonic("nav swipe back", last_x, &xs, 1.0);
    }
}

#[test]
fn touch_long_press_on_layers_footer_icon_shows_tooltip_without_acting() {
    let viewport = [1180.0, 820.0];
    let mut session = test_session();
    session.set_viewport(viewport, [1180, 820]).unwrap();
    let snap = snap_from(&mut session, None, 0);
    let mut host = WorkspaceHost::new();
    host.update_snapshot(snap.clone(), 0);
    let _ = host.build_scene(viewport, 1.0, Some(true), 0);

    let vec_btn = {
        let layout = host.latest_layout();
        layout.hits.iter().find_map(|(r, h)| {
            layout.parts.with_panel(*h, |panel, part| match part {
                crate::panels::PanelPart::Action { action: UiAction::Invoke { command: CommandId::NewVectorLayer }, .. }
                    if panel == Panel::Layers => Some(*r),
                _ => None,
            }).flatten()
        }).expect("New vector layer footer icon button")
    };
    let pt = [vec_btn.x + vec_btn.width * 0.5, vec_btn.y + vec_btn.height * 0.5];
    let t0 = 1_000_000_000u64;
    let down = host.touch_event(1, ContactPhase::Down, pt, viewport, t0);
    assert!(down.consumed);
    assert!(down.ui_actions().next().is_none());

    let due = host.next_timer_ns().expect("icon button arms long-press timer");
    let hold = host.tick_timers(due);
    assert!(hold.popup_changed);
    assert!(hold.ui_actions().next().is_none());
    let tip = host.active_tooltip_popup().expect("tooltip opens on long press");
    assert!(matches!(&tip.kind, ctk::PopupKind::Tooltip(t) if t.text.contains("New vector layer")));

    let up = host.touch_event(1, ContactPhase::Up, pt, viewport, due + 50_000_000);
    assert!(up.ui_actions().next().is_none(), "releasing after long press must not create a vector layer");

    let t1 = due + 200_000_000;
    let tap_down = host.touch_event(2, ContactPhase::Down, pt, viewport, t1);
    assert!(host.active_tooltip_popup().is_none(), "next touch down dismisses the tooltip");
    assert!(tap_down.ui_actions().next().is_none());
    let tap_up = host.touch_event(2, ContactPhase::Up, pt, viewport, t1 + 40_000_000);
    assert!(tap_up.ui_actions().any(|a| *a == UiAction::Invoke { command: CommandId::NewVectorLayer }), "quick tap still creates a vector layer");
}

#[test]
fn brush_library_visible_only_swatch_demand_for_thousand_brush_library() {
    use layer_ui::{BrushLibraryAction, Tool};
    let viewport = [1400.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
    session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } }).unwrap();
    let set = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap()
        .sets.iter().find(|s| s.key.is_own()).unwrap().key;
    session.dispatch(UiAction::BrushLibrary {
        action: BrushLibraryAction::CopyBrushes {
            ids: [layer_core::DefaultBrushPreset::GPen as u32].into(),
            destination: set,
            index: None,
        },
    }).unwrap();
    for _ in 0..10 {
        let ids: std::sync::Arc<[u32]> = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap()
            .brushes.iter().map(|b| b.id).collect();
        session.dispatch(UiAction::BrushLibrary {
            action: BrushLibraryAction::CopyBrushes { ids, destination: set, index: None },
        }).unwrap();
    }
    let ids: Vec<u32> = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap()
        .brushes.iter().map(|b| b.id).collect();
    assert!(ids.len() >= 1000, "expected >= 1000 brushes, got {}", ids.len());

    let mut host = WorkspaceHost::new();
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let first = host.build_scene(viewport, 1.0, Some(true), 0);
    for a in first.actions.iter().filter(|a| matches!(a, UiAction::BrushSettings { .. })).cloned() {
        session.dispatch(a).unwrap();
    }
    snap = snap_from(&mut session, Some(&snap), 2);
    host.update_snapshot(snap.clone(), 100);
    let built = host.build_scene(viewport, 1.0, Some(true), 100);
    let initial_swatches: Vec<u32> = built.panels.requested_brush_swatches.iter().copied().filter(|id| *id >= layer_ui::OWN_BRUSH_FIRST).collect();
    assert!(!initial_swatches.is_empty(), "visible library rows request swatches");
    assert!(initial_swatches.len() <= 20, "only visible rows request swatches, got {}", initial_swatches.len());
    assert!(!initial_swatches.contains(&ids[500]));

    let bounds = snap.brush_settings.as_ref().unwrap().bounds;
    let list_pt = [bounds.x + bounds.width * 0.72, bounds.y + bounds.height * 0.55];
    let _ = host.scroll_event(list_pt, [0.0, 900.0], 200);
    let scrolled = host.build_scene(viewport, 1.0, Some(true), 300);
    let after_swatches: Vec<u32> = scrolled.panels.requested_brush_swatches.iter().copied().filter(|id| *id >= layer_ui::OWN_BRUSH_FIRST).collect();
    assert!(!after_swatches.is_empty(), "scrolling down requests newly visible swatches");
    assert!(after_swatches.len() <= 20, "scrolled request stays bounded, got {}", after_swatches.len());
    assert!(after_swatches.iter().any(|id| !initial_swatches.contains(id)));
}

#[test]
fn brush_library_opens_under_selection_tool_and_page_stack_round_trip() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushLibraryAction, LibraryPage};
    use layer_ui_kit::components::form::FormTarget as T;
    let viewport = [1400.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::Select }).unwrap();
    session.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();

    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    for a in built.actions.iter().filter(|a| matches!(a, UiAction::BrushSettings { .. })).cloned() {
        session.dispatch(a).unwrap();
    }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);

    let view = snap.brush_settings.as_deref().expect("library open under Select tool");
    assert_eq!(view.page, LibraryPage::Library);
    assert!(view.bounds.width >= 500.0, "library stays full width under Select tool: {:?}", view.bounds);
    let lib = view.library.as_ref().expect("library view");
    let first_brush = lib.brushes[0].id;
    let original_source = lib.source.clone();

    let picker_pt = node_center(&mut host, dialog_node(DialogItem::Brush(B::Library(LibraryItem::ToolPicker)), T::Activate));
    let _ = host.pointer_click(picker_pt, viewport, 2_000_000);
    assert!(host.active_menu_popup().is_some(), "tool picker opens menu under Select tool");
    let _ = host.close_menu_popup();

    let more_pt = node_center(&mut host, dialog_node(DialogItem::Brush(B::Menu), T::Activate));
    let _ = host.pointer_click(more_pt, viewport, 2_100_000);
    assert!(host.active_menu_popup().is_some(), "library menu opens under Select tool");
    let _ = host.close_menu_popup();

    let chev_node = dialog_node(DialogItem::Brush(B::Library(LibraryItem::BrushChevron(first_brush))), T::Activate);
    click_dialog(&mut host, &mut session, chev_node, &mut snap, 3_000_000);
    let on_brush = snap.brush_settings.as_deref().expect("brush page open");
    assert_eq!(on_brush.page, LibraryPage::Brush);
    assert!(on_brush.can_back);
    let back_node = dialog_node(DialogItem::Brush(B::Library(LibraryItem::Back)), T::Activate);
    assert!(host.build_accessibility_tree().nodes.iter().any(|(id, _)| *id == back_node));

    let alt_left = host.key_event(&ctk::KeyPress {
        keysym: ctk::text_edit::KEYSYM_LEFT,
        utf8: String::new(),
        modifiers: KeyModifiers { alt: true, ..KeyModifiers::default() },
    }, 3_500_000);
    assert!(alt_left.ui_actions().any(|a| matches!(a, UiAction::BrushLibrary { action: BrushLibraryAction::BackToLibrary })));
    publish_dialog(&mut host, &mut session, alt_left, &mut snap, 3_600_000);
    let back_lib = snap.brush_settings.as_deref().expect("back on library");
    assert_eq!(back_lib.page, LibraryPage::Library);
    assert_eq!(back_lib.library.as_ref().unwrap().source, original_source);
}

#[test]
fn brush_library_sheets_delete_add_and_restore_layout() {
    use crate::dialogs::{DialogItem, OpenDialog};
    use layer_ui::{BrushLibraryAction, BrushLibrarySheetView, Tool};
    use layer_ui_kit::components::form::FormTarget as T;
    let viewport = [1400.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
    let sample_brush = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap().brushes[0].id;
    session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Brush } }).unwrap();
    let own_set = session.state().brush_settings.as_ref().unwrap().library.as_ref().unwrap()
        .sets.iter().find(|s| s.key.is_own()).unwrap().key;
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);

    session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::PromptDeleteSet { set: own_set } }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);
    let Some(OpenDialog::BrushLibrarySheet(BrushLibrarySheetView::DeleteSet { has_brushes, delete_label, .. })) = OpenDialog::of(&snap) else {
        panic!("expected empty DeleteSet sheet");
    };
    assert!(!*has_brushes);
    assert_eq!(delete_label.as_ref(), "Delete Set");
    let _ = host.build_scene(viewport, 1.0, Some(true), 1_050_000);
    let empty_tree = host.build_accessibility_tree();
    assert!(!empty_tree.nodes.iter().any(|(id, _)| *id == dialog_node(DialogItem::LibraryDeleteMove, T::Activate)));
    assert!(!empty_tree.nodes.iter().any(|(id, _)| *id == dialog_node(DialogItem::LibraryDeleteDestination, T::Activate)));
    session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::CloseSheet }).unwrap();

    session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::CopyBrushes { ids: [sample_brush].into(), destination: own_set, index: None } }).unwrap();
    for (open_action, check) in [
        (
            BrushLibraryAction::PromptDeleteSet { set: own_set },
            (|sheet: &BrushLibrarySheetView| matches!(
                sheet,
                BrushLibrarySheetView::DeleteSet { has_brushes: true, destination: Some(dest), destinations, .. }
                    if destinations.iter().any(|d| d.key == *dest && d.tool == Tool::Brush)
            )) as fn(&BrushLibrarySheetView) -> bool,
        ),
        (
            BrushLibraryAction::OpenAddBrushes { set: own_set },
            |sheet| matches!(
                sheet,
                BrushLibrarySheetView::AddBrushes { title, set_label, confirm_label, .. }
                    if title.as_ref() == "Add Brushes" && !set_label.is_empty() && confirm_label == "Copy Brushes"
            ),
        ),
        (
            BrushLibraryAction::PromptRestoreLayout,
            |sheet| matches!(sheet, BrushLibrarySheetView::RestoreLayout { .. }),
        ),
    ] {
        session.dispatch(UiAction::BrushLibrary { action: open_action }).unwrap();
        publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_100_000);
        let Some(OpenDialog::BrushLibrarySheet(sheet)) = OpenDialog::of(&snap) else {
            panic!("expected BrushLibrarySheet open");
        };
        assert!(check(sheet));
        let built = host.build_scene(viewport, 1.0, Some(true), 1_200_000);
        assert!(!built.scene.display_list.commands.is_empty());
        if matches!(sheet, BrushLibrarySheetView::DeleteSet { .. }) {
            let move_btn = dialog_node(DialogItem::LibraryDeleteMove, T::Activate);
            assert!(host.build_accessibility_tree().nodes.iter().any(|(id, _)| *id == move_btn));
        }
        if matches!(sheet, BrushLibrarySheetView::AddBrushes { .. }) {
            let search = dialog_node(DialogItem::LibraryAddSearch, T::Field);
            assert!(host.build_accessibility_tree().nodes.iter().any(|(id, _)| *id == search));
        }
        let esc = host.key_event(&ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_ESCAPE,
            utf8: String::new(),
            modifiers: KeyModifiers::default(),
        }, 1_300_000);
        assert!(esc.ui_actions().any(|a| matches!(a, UiAction::BrushLibrary { action: BrushLibraryAction::CloseSheet })));
        publish_dialog(&mut host, &mut session, esc, &mut snap, 1_400_000);
        assert!(OpenDialog::of(&snap).is_none());
    }
}

#[test]
fn brush_library_keyboard_shortcuts_and_accessible_names() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::{BrushLibraryAction, BrushSettingsAction};
    use layer_ui_kit::components::form::FormTarget as T;
    let viewport = [1400.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    for a in built.actions.iter().filter(|a| matches!(a, UiAction::BrushSettings { .. })).cloned() {
        session.dispatch(a).unwrap();
    }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);

    let lib = snap.brush_settings.as_ref().unwrap().library.as_ref().unwrap().clone();
    let tree = host.build_accessibility_tree();
    let first_row = &lib.brushes[0];
    let row_node = dialog_node(DialogItem::Brush(B::Library(LibraryItem::Brush(first_row.id))), T::Activate);
    let row_a11y = tree.nodes.iter().find(|(id, _)| *id == row_node).map(|(_, n)| n).expect("brush row a11y");
    assert_eq!(row_a11y.label(), Some(first_row.accessible_name.as_str()));
    assert!(tree.nodes.iter().any(|(_, n)| n.role() == accesskit::Role::List));

    host.set_focused_a11y_node_keyboard(Some(row_node));
    let alt_down = host.key_event(&ctk::KeyPress {
        keysym: ctk::text_edit::KEYSYM_DOWN,
        utf8: String::new(),
        modifiers: KeyModifiers { alt: true, ..KeyModifiers::default() },
    }, 1_100_000);
    assert!(alt_down.ui_actions().any(|a| matches!(a, UiAction::BrushLibrary { action: BrushLibraryAction::StepBrushes { delta: 1, .. } })));

    let first_set = lib.sets[0].key;
    let set_node = dialog_node(DialogItem::Brush(B::Library(LibraryItem::Set(first_set))), T::Activate);
    host.set_focused_a11y_node_keyboard(Some(set_node));
    let set_alt_down = host.key_event(&ctk::KeyPress {
        keysym: ctk::text_edit::KEYSYM_DOWN,
        utf8: String::new(),
        modifiers: KeyModifiers { alt: true, ..KeyModifiers::default() },
    }, 1_200_000);
    assert!(set_alt_down.ui_actions().any(|a| matches!(a, UiAction::BrushLibrary { action: BrushLibraryAction::StepSet { delta: 1, .. } })));

    host.set_focused_a11y_node_keyboard(Some(row_node));
    let shift_f10 = host.key_event(&ctk::KeyPress {
        keysym: ctk::text_edit::KEYSYM_F10,
        utf8: String::new(),
        modifiers: KeyModifiers { shift: true, ..KeyModifiers::default() },
    }, 1_300_000);
    assert!(shift_f10.consumed);
    assert!(host.active_menu_popup().is_some(), "Shift+F10 opens row menu");
    let _ = host.close_menu_popup();

    let ctrl_f = host.key_event(&ctk::KeyPress {
        keysym: 0x66,
        utf8: "f".into(),
        modifiers: KeyModifiers::press_primary(ctk::PrimaryModifier::Control),
    }, 1_400_000);
    assert!(ctrl_f.consumed);
    assert_eq!(host.focused_a11y_node(), Some(dialog_node(DialogItem::Brush(B::Library(LibraryItem::Search)), T::Field)));

    session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SetSearch { query: "pen".into() } }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_500_000);
    let esc_search = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() }, 1_600_000);
    assert!(esc_search.ui_actions().any(|a| matches!(a, UiAction::BrushLibrary { action: BrushLibraryAction::SetSearch { query } } if query.is_empty())));
    publish_dialog(&mut host, &mut session, esc_search, &mut snap, 1_700_000);

    session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SetSelectMode { active: true } }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_800_000);
    let esc_select = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() }, 1_900_000);
    assert!(esc_select.ui_actions().any(|a| matches!(a, UiAction::BrushLibrary { action: BrushLibraryAction::SetSelectMode { active: false } })));
    publish_dialog(&mut host, &mut session, esc_select, &mut snap, 2_000_000);

    let esc_close = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() }, 2_100_000);
    assert!(esc_close.ui_actions().any(|a| matches!(a, UiAction::BrushSettings { action: BrushSettingsAction::Close })));
}

#[test]
fn tool_set_plus_chip_set_menu_and_chip_drag() {
    use layer_ui::{BrushLibraryAction, SetKey};
    let viewport = [1440.0, 900.0];
    let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
    session.dispatch(UiAction::Invoke { command: CommandId::Brush }).unwrap();
    let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
    let mut host = WorkspaceHost::with_platform(Platform::Gtk);
    host.set_accessibility_active(true);
    host.update_snapshot(snap.clone(), 1);
    let _ = host.build_scene(viewport, 1.0, Some(true), 400_000_000);

    let plus_label = snap.settings.localization.text(layer_ui::MessageId::BRUSH_LIBRARY_NEW_OR_MANAGE);
    let plus_rect = {
        let tree = host.build_accessibility_tree();
        let (_, node) = tree.nodes.iter().find(|(_, n)| n.label() == Some(plus_label.as_ref())).expect("Tool Set plus chip a11y node");
        let b = node.bounds().expect("plus bounds");
        [b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32]
    };
    let plus_pt = [plus_rect[0] + plus_rect[2] * 0.5, plus_rect[1] + plus_rect[3] * 0.5];
    let _ = host.pointer_click(plus_pt, viewport, 500_000_000);
    let menu = host.active_menu_popup().expect("plus chip opens menu");
    assert!(menu.items.iter().any(|i| matches!(i.action, Some(UiAction::Invoke { command: CommandId::BrushLibrary }))));
    let _ = host.close_menu_popup();

    let (brush_pt, target_chip_pt, target_set) = {
        let layout = host.latest_layout();
        let mut brush = None;
        let mut chips: Vec<(SetKey, [f32; 2])> = Vec::new();
        for (rect, hit) in layout.hits.iter() {
            if let Some((Panel::Brushes, PanelPart::ToolChoice { action, grab, .. })) = layout.parts.panel(*hit) {
                let c = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                if matches!(grab, BubbleGrab::Variant { variant: ToolVariant::BrushPreset { .. } }) && brush.is_none() {
                    brush = Some(c);
                }
                if let Some(set) = match action {
                    UiAction::SelectLibrarySet { set } | UiAction::ChooseToolVariant { variant: ToolVariant::BrushSet { set }, .. } => Some(set),
                    UiAction::SelectToolGroup { group } | UiAction::SelectBrushSet { group } | UiAction::ChooseToolVariant { variant: ToolVariant::BrushGroup { group }, .. } => Some(SetKey::Builtin(group)),
                    _ => None,
                } {
                    chips.push((set, c));
                }
            }
        }
        assert!(chips.len() >= 2, "expected at least 2 set chips");
        (brush.expect("brush row"), chips[1].1, chips[1].0)
    };

    let sec = host.secondary_click(target_chip_pt, 510_000_000);
    assert!(sec.consumed);
    assert!(host.active_menu_popup().is_some(), "secondary click on set chip opens set menu");
    let _ = host.close_menu_popup();

    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, brush_pt, viewport, 520_000_000);
    let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [brush_pt[0], brush_pt[1] - 20.0], viewport, 530_000_000);
    let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, target_chip_pt, viewport, 540_000_000);
    let drop_out = host.pointer_event(ContactPhase::Up, PointerButton::Primary, target_chip_pt, viewport, 550_000_000);
    assert!(
        drop_out.ui_actions().any(|a| matches!(a, UiAction::BrushLibrary { action: BrushLibraryAction::MoveBrushes { destination, .. } } if *destination == target_set)),
        "dragging brush row onto set chip moves brush: {:?}",
        drop_out.ui_actions().collect::<Vec<_>>()
    );
}

#[test]
fn brush_library_touch_swipe_and_hold_menu_then_drag() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use layer_ui::BrushLibraryAction;
    use layer_ui_kit::components::form::FormTarget as T;
    let viewport = [1400.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    for a in built.actions.iter().filter(|a| matches!(a, UiAction::BrushSettings { .. })).cloned() {
        session.dispatch(a).unwrap();
    }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);

    let lib = snap.brush_settings.as_ref().unwrap().library.as_ref().unwrap().clone();
    assert!(lib.brushes.len() >= 2);
    let first_id = lib.brushes[0].id;
    let second_id = lib.brushes[1].id;
    let first_pt = node_center(&mut host, dialog_node(DialogItem::Brush(B::Library(LibraryItem::Brush(first_id))), T::Activate));
    let second_pt = node_center(&mut host, dialog_node(DialogItem::Brush(B::Library(LibraryItem::Brush(second_id))), T::Activate));

    let _ = host.touch_event(1, ContactPhase::Down, first_pt, viewport, 2_000_000);
    let _ = host.touch_event(1, ContactPhase::Move, [first_pt[0] - 90.0, first_pt[1]], viewport, 2_100_000);
    let _ = host.touch_event(1, ContactPhase::Up, [first_pt[0] - 90.0, first_pt[1]], viewport, 2_200_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 2_300_000);
    let swipe_action_node = dialog_node(DialogItem::Brush(B::Library(LibraryItem::BrushSwipeAction(first_id, 0))), T::Activate);
    assert!(host.build_accessibility_tree().nodes.iter().any(|(id, _)| *id == swipe_action_node), "touch swipe reveals tray action");
    let _ = host.touch_event(2, ContactPhase::Down, first_pt, viewport, 2_400_000);
    let _ = host.touch_event(2, ContactPhase::Up, first_pt, viewport, 2_500_000);
    let _ = host.build_scene(viewport, 1.0, Some(true), 2_600_000);

    let _ = host.touch_event(3, ContactPhase::Down, first_pt, viewport, 3_000_000);
    let due = host.next_timer_ns().expect("touch hold arms long-press timer");
    let _ = host.tick_timers(due);
    assert!(host.active_menu_popup().is_some(), "hold opens brush row menu");
    let still_up = host.touch_event(3, ContactPhase::Up, first_pt, viewport, due + 10_000);
    assert!(host.active_menu_popup().is_some(), "stationary release leaves menu open");
    assert!(still_up.ui_actions().next().is_none(), "stationary release does not select/open row");
    let _ = host.close_menu_popup();

    let _ = host.touch_event(4, ContactPhase::Down, first_pt, viewport, 4_000_000);
    let due2 = host.next_timer_ns().expect("second touch hold arms timer");
    let _ = host.tick_timers(due2);
    assert!(host.active_menu_popup().is_some(), "hold opens menu before drag");
    let _ = host.touch_event(4, ContactPhase::Move, [second_pt[0], second_pt[1] + 10.0], viewport, due2 + 10_000);
    assert!(host.active_menu_popup().is_none(), "moving after hold dismisses menu");
    let drag_up = host.touch_event(4, ContactPhase::Up, [second_pt[0], second_pt[1] + 10.0], viewport, due2 + 20_000);
    assert!(
        drag_up.ui_actions().any(|a| matches!(a, UiAction::BrushLibrary { action: BrushLibraryAction::ReorderBrush { id, .. } } if *id == first_id)),
        "releasing after hold-drag reorders brush: {:?}",
        drag_up.ui_actions().collect::<Vec<_>>()
    );
}

#[test]
fn brush_library_drag_reorder_semantics_spring_load_timer_and_tear_off_recovery() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem as B;
    use crate::dialogs::DialogItem;
    use ctk_scene::Rect;
    use layer_ui::{BrushLibraryAction, ResolvedLibrary, Tool};
    use layer_ui_kit::components::form::FormTarget as T;
    let node_rect = |host: &mut WorkspaceHost, id: accesskit::NodeId| -> Rect {
        let tree = host.build_accessibility_tree();
        let b = tree.nodes.into_iter().find_map(|(nid, n)| (nid == id).then(|| n.bounds()).flatten())
            .expect("node bounds");
        Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32)
    };
    let viewport = [1400.0, 900.0];
    let mut session = test_session();
    session.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
    let mut host = WorkspaceHost::new();
    host.set_accessibility_active(true);
    let mut snap = snap_from(&mut session, None, 1);
    host.update_snapshot(snap.clone(), 0);
    let built = host.build_scene(viewport, 1.0, Some(true), 0);
    for a in built.actions.iter().filter(|a| matches!(a, UiAction::BrushSettings { .. })).cloned() {
        session.dispatch(a).unwrap();
    }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 1_000_000);

    let lib = snap.brush_settings.as_ref().unwrap().library.as_ref().unwrap().clone();
    let set_key = lib.active_set().unwrap();
    assert!(lib.brushes.len() >= 3);
    let initial_order: Vec<u32> = lib.brushes.iter().map(|b| b.id).collect();
    let a_id = initial_order[0];
    let b_id = initial_order[1];
    let last_id = *initial_order.last().unwrap();

    let a_rect = node_rect(&mut host, dialog_node(DialogItem::Brush(B::Library(LibraryItem::Brush(a_id))), T::Activate));
    let b_rect = node_rect(&mut host, dialog_node(DialogItem::Brush(B::Library(LibraryItem::Brush(b_id))), T::Activate));
    let a_pt = [a_rect.x + a_rect.width * 0.5, a_rect.y + a_rect.height * 0.5];
    let above_b = [b_rect.x + b_rect.width * 0.5, b_rect.y + 4.0];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, a_pt, viewport, 2_000_000);
    let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, above_b, viewport, 2_100_000);
    let drop_above_b = host.pointer_event(ContactPhase::Up, PointerButton::Primary, above_b, viewport, 2_200_000);
    publish_dialog(&mut host, &mut session, drop_above_b, &mut snap, 2_300_000);
    let after_above_b: Vec<u32> = snap.brush_settings.as_ref().unwrap().library.as_ref().unwrap()
        .brushes.iter().map(|b| b.id).collect();
    assert_eq!(after_above_b, initial_order, "dragging A above B must keep [A, B, C]");

    let selected_pair = vec![a_id, b_id];
    session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectRows { ids: selected_pair.clone() } }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 3_000_000);
    let last_rect = node_rect(&mut host, dialog_node(DialogItem::Brush(B::Library(LibraryItem::Brush(last_id))), T::Activate));
    let below_last = [last_rect.x + last_rect.width * 0.5, last_rect.y + last_rect.height - 4.0];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, a_pt, viewport, 3_100_000);
    let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, below_last, viewport, 3_200_000);
    let multi_drop = host.pointer_event(ContactPhase::Up, PointerButton::Primary, below_last, viewport, 3_300_000);
    publish_dialog(&mut host, &mut session, multi_drop, &mut snap, 3_400_000);
    let after_multi = ResolvedLibrary::of(&session.editing_state().tools).brushes_of(set_key).to_vec();
    let n = after_multi.len();
    assert_eq!(&after_multi[n - 2..], &[a_id, b_id], "multi-brush drop below last row must land at the end: {after_multi:?}");
    session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::SelectRows { ids: Vec::new() } }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 3_500_000);

    let sets_before: Vec<_> = snap.brush_settings.as_ref().unwrap().library.as_ref().unwrap().sets.iter().map(|s| s.key).collect();
    assert!(sets_before.len() >= 2);
    let s0_rect = node_rect(&mut host, dialog_node(DialogItem::Brush(B::Library(LibraryItem::Set(sets_before[0]))), T::Activate));
    let s1_rect = node_rect(&mut host, dialog_node(DialogItem::Brush(B::Library(LibraryItem::Set(sets_before[1]))), T::Activate));
    let s0_pt = [s0_rect.x + s0_rect.width * 0.5, s0_rect.y + s0_rect.height * 0.5];
    let above_s1 = [s1_rect.x + s1_rect.width * 0.5, s1_rect.y + 4.0];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, s0_pt, viewport, 4_000_000);
    let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, above_s1, viewport, 4_100_000);
    let set_drop = host.pointer_event(ContactPhase::Up, PointerButton::Primary, above_s1, viewport, 4_200_000);
    publish_dialog(&mut host, &mut session, set_drop, &mut snap, 4_300_000);
    let sets_after: Vec<_> = snap.brush_settings.as_ref().unwrap().library.as_ref().unwrap().sets.iter().map(|s| s.key).collect();
    assert_eq!(sets_after, sets_before, "dragging set S0 above S1 must keep [S0, S1, ...]");

    let picker_pt = node_center(&mut host, dialog_node(DialogItem::Brush(B::Library(LibraryItem::ToolPicker)), T::Activate));
    let first_now = snap.brush_settings.as_ref().unwrap().library.as_ref().unwrap().brushes[0].id;
    let first_pt = node_center(&mut host, dialog_node(DialogItem::Brush(B::Library(LibraryItem::Brush(first_now))), T::Activate));
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, first_pt, viewport, 5_000_000);
    let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, picker_pt, viewport, 5_100_000);
    let due = host.next_timer_ns().expect("hovering tool picker during drag arms a ctk timer");
    let _ = host.tick_timers(due);
    assert!(host.active_menu_popup().is_some(), "tool picker menu opens on timer with no pointer movement");
    let _ = host.close_menu_popup();

    let outside = [viewport[0] - 80.0, viewport[1] * 0.5];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, first_pt, viewport, 6_000_000);
    let out_move = host.pointer_event(ContactPhase::Move, PointerButton::Primary, outside, viewport, 6_100_000);
    publish_dialog(&mut host, &mut session, out_move, &mut snap, 6_150_000);
    let back_move = host.pointer_event(ContactPhase::Move, PointerButton::Primary, first_pt, viewport, 6_200_000);
    publish_dialog(&mut host, &mut session, back_move, &mut snap, 6_250_000);
    let back_up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, first_pt, viewport, 6_300_000);
    publish_dialog(&mut host, &mut session, back_up, &mut snap, 6_350_000);

    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, first_pt, viewport, 7_000_000);
    let second_tear = host.pointer_event(ContactPhase::Move, PointerButton::Primary, outside, viewport, 7_100_000);
    for a in second_tear.ui_actions().cloned() {
        session.dispatch(a).expect("second bubble grab must succeed after return-inside-library release");
    }
    let esc = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() }, 7_200_000);
    for a in esc.ui_actions().cloned() {
        session.dispatch(a).expect("escape cancels torn-off bubble drag");
    }
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 7_300_000);

    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, first_pt, viewport, 8_000_000);
    let third_tear = host.pointer_event(ContactPhase::Move, PointerButton::Primary, outside, viewport, 8_100_000);
    for a in third_tear.ui_actions().cloned() {
        session.dispatch(a).expect("third bubble grab must succeed after Escape cancels torn-off drag");
    }
    let third_up = host.pointer_event(ContactPhase::Up, PointerButton::Primary, outside, viewport, 8_200_000);
    for a in third_up.ui_actions().cloned() {
        let _ = session.dispatch(a);
    }

    session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Close }).unwrap();
    session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Brush } }).unwrap();
    session.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Close }).unwrap();
    publish_dialog(&mut host, &mut session, crate::UiEventOutcome::default(), &mut snap, 9_000_000);
    let groups_before: Vec<_> = snap.brush.tool_set.groups.iter().filter_map(|g| g.set_key()).collect();
    assert!(groups_before.len() >= 2);
    let chip_rects: Vec<_> = host.build_accessibility_tree().nodes.into_iter().filter_map(|(_, n)| {
        let b = n.bounds()?;
        let label = n.label()?;
        groups_before.iter().enumerate().find_map(|(i, _)| {
            (snap.brush.tool_set.groups.get(i).is_some_and(|g| g.label.as_ref() == label))
                .then_some((i, Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32)))
        })
    }).collect();
    let (_, c0) = chip_rects.iter().find(|(i, _)| *i == 0).expect("first tool set chip rect");
    let (_, c1) = chip_rects.iter().find(|(i, _)| *i == 1).expect("second tool set chip rect");
    let c0_pt = [c0.x + c0.width * 0.5, c0.y + c0.height * 0.5];
    let before_c1 = [c1.x + 4.0, c1.y + c1.height * 0.5];
    let _ = host.pointer_event(ContactPhase::Down, PointerButton::Primary, c0_pt, viewport, 9_100_000);
    let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, before_c1, viewport, 9_200_000);
    let chip_drop = host.pointer_event(ContactPhase::Up, PointerButton::Primary, before_c1, viewport, 9_300_000);
    publish_dialog(&mut host, &mut session, chip_drop, &mut snap, 9_400_000);
    let groups_after: Vec<_> = snap.brush.tool_set.groups.iter().filter_map(|g| g.set_key()).collect();
    assert_eq!(groups_after, groups_before, "dragging chip C0 before C1 must keep [C0, C1, ...]");
}

#[test]
fn brush_library_sidebar_and_narrow_chips_bind_visible_only_for_large_set_lists() {
    use layer_ui::{BrushLibraryAction, Tool};
    let build_for_sets = |extra_sets: usize, viewport: [f32; 2]| -> usize {
        let mut session = test_session();
        session.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
        for _ in 0..extra_sets {
            session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::NewSet { tool: Tool::Pen } }).unwrap();
        }
        session.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::BrowseTool { tool: Tool::Pen } }).unwrap();
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(false);
        let snap = snap_from(&mut session, None, 1);
        host.update_snapshot(snap.clone(), 0);
        let built = host.build_scene(viewport, 1.0, Some(true), 0);
        for a in built.actions.iter().filter(|a| matches!(a, UiAction::BrushSettings { .. })).cloned() {
            session.dispatch(a).unwrap();
        }
        let snap = snap_from(&mut session, None, 2);
        host.update_snapshot(snap, 1_000_000);
        host.build_scene(viewport, 1.0, Some(true), 1_000_000).scene.display_list.commands.len()
    };

    for (label, viewport) in [("desktop", [1400.0, 900.0]), ("narrow", [390.0, 844.0])] {
        let small = build_for_sets(20, viewport);
        let large = build_for_sets(200, viewport);
        assert!(
            large <= small + 30,
            "{label}: 200 sets should paint only visible items like 20 sets (small={small}, large={large})"
        );
    }
}
