use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::sync::Arc;

use ctk::{PointerEvent, PointerPhase, PointerSource};
use layer_ui::{
    BrushSettingsAction, CanvasBarEditorGroup, CanvasBarKind, CanvasBarMenuId, CanvasBarSlot,
    CommandId, ContactId, ContactPhase, ControlInput, ControlRef, ControlSurface,
    EffectAction, LayerAction, ManagedWorkspace, NumericOperation, PhoneLayout, Platform,
    PreparedWorkspace, ToolOption, ToolbarNumericBinding, UiAction, UiSession, UiSnapshot,
    WorkspaceCapture, WorkspaceChoice, WorkspacePreset,
};
use layer_ui_kit::components::header::phone::PhonePart;

use crate::WorkspaceHost;
use crate::panels::PanelPart;
use crate::tests::{
    DummyRenderer, OutcomeActions, apply_host_measurements, snap_from, test_session_with_preset,
};

const MS: u64 = 1_000_000;
const POLICY_SLIDER_LOW: f32 = 0.35;
const POLICY_SLIDER_HIGH: f32 = 0.65;
const POLICY_EPS_SMALL: f32 = 1e-3;
const POLICY_EPS_MED: f32 = 1e-2;

fn photo_grid_with_crop_at_paint_transform() -> layer_ui::PhoneGridLayout {
    let control = |command| layer_ui::PhoneTileKind::Control(layer_ui::ToolbarControl::Command { command });
    let transform = WorkspacePreset::Illustrator.phone_grid_from(1).tiles.into_iter()
        .find(|t| t.kind == control(CommandId::ScaleRotate)).unwrap().id;
    let mut grid = WorkspacePreset::Photographer.phone_grid_from(1);
    grid.tiles.iter_mut().find(|t| t.id == transform).unwrap().kind = control(CommandId::Crop);
    grid
}

fn cid(stream: u64, serial: u64) -> ContactId {
    ContactId::new(stream, NonZeroU64::new(serial).unwrap())
}

pub(super) struct ReproHarness {
    pub(super) session: UiSession<DummyRenderer>,
    pub(super) host: WorkspaceHost,
    pub(super) snap: Arc<UiSnapshot>,
    pub(super) viewport: [f32; 2],
    pub(super) scale: f32,
    pub(super) platform: Platform,
    pub(super) seq: u64,
    pub(super) acked_seq: Option<u64>,
    pub(super) now: u64,
    pub(super) pending: Vec<(u64, crate::SessionCommand)>,
}

impl ReproHarness {
    pub(super) fn new(platform: Platform, viewport: [f32; 2], preset: WorkspacePreset) -> Self {
        let session = test_session_with_preset(platform, viewport.map(|v| v as u32), preset);
        Self::from_session(session, platform, viewport, preset)
    }

    pub(super) fn new_float(platform: Platform, viewport: [f32; 2], preset: WorkspacePreset) -> Self {
        let mut document = layer_core::Document::new(
            layer_core::PortableId::random(),
            512,
            512,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F16;
        let mut session = UiSession::new_localized(
            DummyRenderer { color: document.composition().color, ..Default::default() },
            document,
            viewport.map(|v| v as u32),
            platform,
            layer_ui::Localizer::shared(layer_ui::UiLanguage::English),
        ).unwrap();
        let capture = WorkspaceCapture::from_template(&preset.layout(platform)).unwrap();
        session.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        Self::from_session(session, platform, viewport, preset)
    }

    fn from_session(mut session: UiSession<DummyRenderer>, platform: Platform, viewport: [f32; 2], preset: WorkspacePreset) -> Self {
        if platform.presents_phone_layout() {
            let mut ws = session.state().workspace.clone();
            ws.layout.phone_grid = Some(preset.phone_grid_from(1));
            let _ = session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) });
        }
        let snap = apply_host_measurements(&mut session, viewport, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(platform);
        host.set_accessibility_active(true);
        host.set_reduced_motion(true);
        let chrome = ctk::WindowChromeState::from_flags(false, false, Default::default(), Default::default());
        host.set_window_chrome(chrome);
        host.update_snapshot(snap.clone(), 0);
        let mut h = Self { session, host, snap, viewport, scale: 1.0, platform, seq: 2, acked_seq: None, now: 0, pending: Vec::new() };
        h.settle();
        h
    }

    pub(super) fn settle(&mut self) {
        for _ in 0..8 {
            self.now += MS;
            let actions = self.host.build_scene(self.viewport, self.scale, Some(false), self.now).actions;
            if actions.is_empty() {
                return;
            }
            for action in actions {
                self.session.dispatch(action).unwrap();
            }
            self.publish();
        }
    }

    pub(super) fn publish(&mut self) {
        self.seq += 1;
        let mut snap = snap_from(&mut self.session, Some(&self.snap), self.seq);
        let loc = self.session.localization().clone();
        let label = layer_ui::DocumentTabLabel::new(1, &self.session.state().document_file, &loc);
        let selector = layer_ui::DrawingSelector::new(&[label], 1, &self.session.command(CommandId::NewDocument), &loc);
        Arc::make_mut(&mut snap).phone_menu = self.session.phone_menu()
            .filter(|_| self.session.state().phone.menu)
            .map(|menu| Arc::new(menu.view(&selector, self.platform, &loc)));
        if let Some(ack) = self.acked_seq {
            Arc::make_mut(&mut snap).acked_action_seq = ack;
        }
        self.snap = snap;
        self.host.update_snapshot(self.snap.clone(), self.now);
    }

    pub(super) fn publish_ack(&mut self, ack: u64) {
        self.acked_seq = Some(self.acked_seq.unwrap_or(0).max(ack));
        self.publish();
    }

    pub(super) fn build(&mut self) -> crate::BuiltScene {
        self.now += MS;
        self.host.build_scene(self.viewport, self.scale, Some(false), self.now)
    }

    pub(super) fn dispatch_and_publish(&mut self, action: UiAction) {
        self.session.dispatch(action).unwrap();
        self.publish();
        self.settle();
    }

    pub(super) fn queue_outcome(&mut self, out: crate::host::UiEventOutcome) -> usize {
        let mut count = 0;
        for op in out.ops {
            if let crate::AppOutputOp::Action(cmd) = op {
                match cmd {
                    crate::SessionCommand::Ui { .. } | crate::SessionCommand::Proof(_) => {
                        let seq = self.host.next_action_seq();
                        self.pending.push((seq, cmd));
                        count += 1;
                    }
                    _ => {}
                }
            }
        }
        count
    }

    pub(super) fn send_mouse(&mut self, phase: PointerPhase, pos: [f32; 2], dt_ms: u64) -> usize {
        self.now += dt_ms * MS;
        let ev = PointerEvent::mouse(ctk::MouseButton::Primary, phase, pos, self.viewport, self.now).with_device_ns(self.now);
        let out = self.host.dispatch_pointer(ev);
        self.queue_outcome(out)
    }

    pub(super) fn send_touch(&mut self, id: u64, phase: PointerPhase, pos: [f32; 2], dt_ms: u64) -> usize {
        let out = self.touch(id, phase, pos, dt_ms);
        self.queue_outcome(out)
    }

    pub(super) fn last_pending_seq(&self) -> u64 {
        self.pending.last().map_or(self.acked_seq.unwrap_or(0), |(s, _)| *s)
    }

    pub(super) fn lagging_ack(&self) -> u64 {
        if self.pending.len() >= 2 { self.pending[self.pending.len() - 2].0 } else { self.acked_seq.unwrap_or(0) }
    }

    pub(super) fn apply_pending_up_to(&mut self, max_seq: Option<u64>) -> u64 {
        let mut last = self.acked_seq.unwrap_or(0);
        while self.pending.first().is_some_and(|(seq, _)| max_seq.is_none_or(|limit| *seq <= limit)) {
            let (seq, cmd) = self.pending.remove(0);
            match cmd {
                crate::SessionCommand::Ui { action, .. } => {
                    self.dispatch_user(action);
                }
                crate::SessionCommand::Proof(action) => {
                    let _ = layer_ui::proof_panel::apply(&mut self.session, action);
                }
                _ => {}
            }
            last = seq;
        }
        self.publish_ack(last);
        last
    }

    fn dispatch_user(&mut self, action: UiAction) {
        self.session.dispatch_user_action(action).unwrap();
    }

    fn apply_user(&mut self, actions: impl IntoIterator<Item = UiAction>) {
        for action in actions {
            self.session.dispatch_user_action(action).unwrap();
        }
        self.publish();
        self.settle();
    }

    fn clear_notice(&mut self) {
        if let Some(notice) = self.session.state().notice.as_ref().map(|n| n.id) {
            let _ = self.session.dispatch(UiAction::Notice { id: notice, accept: false, action: None });
        }
    }

    fn notice_text(&self) -> Option<String> {
        self.session.state().notice.as_ref().map(|n| n.text.to_string())
    }

    fn cropping(&self) -> bool {
        self.session.state().canvas_bar.as_ref().is_some_and(|b| b.context.kind == CanvasBarKind::Crop)
    }

    fn phone_layout(&self) -> PhoneLayout {
        self.session.phone_layout().expect("phone layout")
    }

    pub(super) fn phone_part_rect(&self, part: PhonePart) -> Option<ctk_scene::Rect> {
        let layout = self.host.latest_layout();
        layout.hits.iter().find_map(|(rect, hit)| (layout.parts.phone(*hit) == Some(part)).then_some(*rect))
    }

    fn a11y_has_author(&mut self, author: &str) -> bool {
        self.host.build_accessibility_tree().nodes.iter().any(|(_, n)| n.author_id() == Some(author))
    }

    fn center(r: ctk_scene::Rect) -> [f32; 2] {
        [r.x + r.width * 0.5, r.y + r.height * 0.5]
    }

    fn touch(&mut self, id: u64, phase: PointerPhase, pos: [f32; 2], dt_ms: u64) -> crate::host::UiEventOutcome {
        self.now += dt_ms * MS;
        let ev = PointerEvent::from_source(PointerSource::Touch { id }, phase, pos, self.viewport, self.now).with_device_ns(self.now);
        self.host.dispatch_pointer(ev)
    }

    fn present(&mut self, seq: u64) {
        self.now += MS;
        let _ = self.host.build_scene(self.viewport, self.scale, Some(false), self.now);
        self.host.record_submitted_scene(seq);
        self.host.ack_scene_presented(seq);
    }

    fn submit_unpresented(&mut self, seq: u64) {
        self.now += MS;
        let _ = self.host.build_scene(self.viewport, self.scale, Some(false), self.now);
        self.host.record_submitted_scene(seq);
    }

    fn send_scene(&mut self, source: PointerSource, phase: PointerPhase, pos: [f32; 2], seq: u64, dt_ms: u64) -> Vec<UiAction> {
        self.now += dt_ms * MS;
        let ev = PointerEvent::from_source(source, phase, pos, self.viewport, self.now).with_device_ns(self.now);
        self.host.dispatch_pointer_for_scene(ev, seq, None).into_ui_actions().collect()
    }

    fn tap_scene(&mut self, source: PointerSource, pos: [f32; 2], seq: u64) -> Vec<UiAction> {
        let mut out = self.send_scene(source, PointerPhase::Down, pos, seq, 2);
        out.extend(self.send_scene(source, PointerPhase::Up, pos, seq, 20));
        out
    }

    fn drag_scene(&mut self, source: PointerSource, from: [f32; 2], to: [f32; 2], seq: u64) -> Vec<UiAction> {
        let mut out = self.send_scene(source, PointerPhase::Down, from, seq, 2);
        out.extend(self.send_scene(source, PointerPhase::Move, to, seq, 16));
        out.extend(self.send_scene(source, PointerPhase::Up, to, seq, 16));
        out
    }

    fn adopt_phone_photo(&mut self, configure_manager: bool) {
        let mut photo_layout = WorkspacePreset::Photographer.layout(Platform::Android);
        photo_layout.phone_grid = Some(photo_grid_with_crop_at_paint_transform());
        let capture = WorkspaceCapture::from_template(&photo_layout).unwrap();
        self.session.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = self.session.finish_workspace_startup();
        if configure_manager { self.configure_phone_workspaces("photo"); } else { self.publish(); }
    }

    fn discard_active_trial(&mut self) {
        let discard = self.session.state().settings_bar.as_ref().unwrap().completion.iter().find_map(|item| match &item.option {
            ToolOption::Choice { items, .. } => items.iter().find(|c| matches!(c.action, UiAction::Effect { action: EffectAction::DiscardTrial { .. } })).map(|c| c.action.clone()),
            _ => None,
        }).expect("discard trial");
        self.session.dispatch(discard).unwrap();
    }

    fn tap_touch(&mut self, pos: [f32; 2]) -> Vec<UiAction> {
        let mut out: Vec<_> = self.touch(1, PointerPhase::Down, pos, 2).into_ui_actions().collect();
        out.extend(self.touch(1, PointerPhase::Up, pos, 20).into_ui_actions());
        out
    }

    fn configure_phone_workspaces(&mut self, active_id: &str) {
        let choices = vec![
            WorkspaceChoice { id: "sketch".into(), name: "Sketch".into() },
            WorkspaceChoice { id: "paint".into(), name: "Paint".into() },
            WorkspaceChoice { id: "photo".into(), name: "Photo".into() },
        ];
        let mut grids = BTreeMap::new();
        grids.insert("sketch".into(), WorkspacePreset::Painter.phone_grid_from(1));
        grids.insert("paint".into(), WorkspacePreset::Illustrator.phone_grid_from(1));
        grids.insert("photo".into(), photo_grid_with_crop_at_paint_transform());
        let active_name = choices.iter().find(|c| c.id == active_id).unwrap().name.clone();
        self.session.configure_workspace_manager(ManagedWorkspace {
            id: active_id.into(),
            name: active_name,
            baseline: self.session.state().workspace.layout.clone(),
            choices: choices.clone(),
            switcher: choices,
            switcher_phone_grids: grids,
        }).unwrap();
        self.publish();
        self.settle();
    }
}

fn trial_sigma(session: &UiSession<DummyRenderer>) -> f32 {
    session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Property { control, .. } if control.key == "sigma" => match control.value {
            layer_core::EffectValue::Number(v) => Some(v),
            _ => None,
        },
        _ => None,
    }).expect("sigma control on filter bar")
}

#[test]
fn stale_h3_fresh_fill_and_brushes_69_75() {
    for preset in [WorkspacePreset::Painter, WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
        let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], preset);
        h.apply_user([UiAction::Invoke { command: CommandId::Fill }]);
        assert_eq!(h.notice_text(), None, "{preset:?} Fill switch notice");
        assert!(h.snap.controls.resolve_phone_slider(0).is_none());
        assert!(h.snap.controls.resolve_phone_slider(1).is_none());
        assert!(h.phone_part_rect(PhonePart::Slider(0)).is_none(), "{preset:?} Fill must not bind Size slider");
        assert!(h.phone_part_rect(PhonePart::SliderTrack(0)).is_none(), "{preset:?} Fill must not bind Size track");
        assert!(h.phone_part_rect(PhonePart::Slider(1)).is_none(), "{preset:?} Fill must not bind Strength slider");
        assert!(h.phone_part_rect(PhonePart::SliderTrack(1)).is_none(), "{preset:?} Fill must not bind Strength track");
        assert!(!h.a11y_has_author("phone-slider-0"), "{preset:?} Fill must not expose Size a11y");
        assert!(!h.a11y_has_author("phone-slider-1"), "{preset:?} Fill must not expose Strength a11y");
        assert_eq!(h.snap.phone_edge_mask.rails[0].height, 0.0, "{preset:?} Fill Size edge mask");
        assert_eq!(h.snap.phone_edge_mask.rails[1].height, 0.0, "{preset:?} Fill Strength edge mask");
        assert_eq!(h.snap.phone_edge_mask.thumbs[0].height, 0.0, "{preset:?} Fill Size thumb mask");
        assert_eq!(h.snap.phone_edge_mask.thumbs[1].height, 0.0, "{preset:?} Fill Strength thumb mask");
        let layout = h.phone_layout();
        assert!(
            h.snap.phone_android_exclusions.iter().all(|r| r.y >= layout.grid.y - 1.0),
            "{preset:?} Fill must register no Android rail exclusions (got {:?}, grid={:?})",
            h.snap.phone_android_exclusions,
            layout.grid,
        );
        assert_eq!(layout.clear_area.x, 0.0, "{preset:?} Fill clear_area must not leave rail gap");
        assert_eq!(layout.clear_area.width, 390.0, "{preset:?} Fill clear_area spans full width");
    }

    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    for cmd in [
        CommandId::LassoFill,
        CommandId::EncloseFill,
        CommandId::PaintUnfilled,
        CommandId::Move,
        CommandId::Lasso,
        CommandId::SelectionBrush,
        CommandId::Zoom,
        CommandId::Gradient,
    ] {
        h.clear_notice();
        h.apply_user([UiAction::Invoke { command: cmd }]);
        assert!(h.phone_part_rect(PhonePart::Slider(1)).is_none(), "{cmd:?} must not bind Strength slider");
        assert!(h.snap.controls.resolve_phone_slider(1).is_none());
        if let Some(size_r) = h.phone_part_rect(PhonePart::Slider(0)) {
            assert!(h.snap.controls.resolve_phone_slider(0).is_some());
            let start = ReproHarness::center(size_r);
            let down: Vec<_> = h.touch(10, PointerPhase::Down, start, 2).into_ui_actions().collect();
            let mv: Vec<_> = h.touch(10, PointerPhase::Move, [start[0], start[1] - 40.0], 16).into_ui_actions().collect();
            let up: Vec<_> = h.touch(10, PointerPhase::Up, [start[0], start[1] - 40.0], 16).into_ui_actions().collect();
            h.apply_user(down.into_iter().chain(mv).chain(up));
            assert_eq!(h.notice_text(), None, "{cmd:?} bound Size slider produced notice");
        }
    }

    for preset_id in [69u32, 75u32] {
        let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
        let two_rail_y = h.phone_layout().size.y;
        h.apply_user([UiAction::SelectBrush { id: preset_id }]);
        assert!(h.snap.controls.resolve_phone_slider(0).is_some());
        assert!(h.snap.controls.resolve_phone_slider(1).is_none());
        assert!(h.phone_part_rect(PhonePart::Slider(0)).is_some(), "brush {preset_id} must keep Size slider");
        assert!(h.a11y_has_author("phone-slider-0"), "brush {preset_id} must keep Size a11y");
        assert!(h.phone_part_rect(PhonePart::Slider(1)).is_none(), "brush {preset_id} must omit Strength slider");
        assert!(h.phone_part_rect(PhonePart::SliderTrack(1)).is_none(), "brush {preset_id} must omit Strength track");
        assert!(!h.a11y_has_author("phone-slider-1"), "brush {preset_id} must omit Strength a11y");
        assert_eq!(h.snap.phone_edge_mask.rails[1].height, 0.0, "brush {preset_id} Strength edge mask");
        let one_rail_layout = h.phone_layout();
        assert_eq!(one_rail_layout.strength.height, 0.0);
        assert!(one_rail_layout.size.y > two_rail_y, "brush {preset_id} single rail must center vertically");
        let before = h.snap.brush.brush.diameter;
        let start = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(0)).unwrap());
        let down: Vec<_> = h.touch(11, PointerPhase::Down, start, 2).into_ui_actions().collect();
        let mv: Vec<_> = h.touch(11, PointerPhase::Move, [start[0], start[1] - 40.0], 16).into_ui_actions().collect();
        let up: Vec<_> = h.touch(11, PointerPhase::Up, [start[0], start[1] - 40.0], 16).into_ui_actions().collect();
        h.apply_user(down.into_iter().chain(mv).chain(up));
        assert_eq!(h.notice_text(), None, "brush {preset_id} Size drag notice");
        assert!((h.snap.brush.brush.diameter - before).abs() > 0.5, "brush {preset_id} Size drag must apply");
    }
}

#[test]
fn stale_h1_turn_threshold_and_resize() {
    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    let gen_before = h.session.state().toolbar_context().generation;
    let start = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(0)).unwrap());
    let held_down: Vec<_> = h.touch(20, PointerPhase::Down, start, 2).into_ui_actions().collect();
    assert!(!held_down.is_empty());

    h.session.set_viewport_rotated([390.0, 844.0], [390, 844], 2).unwrap();
    assert_eq!(h.session.state().toolbar_context().generation, gen_before, "rotation must not bump toolbar_context_generation");
    for action in held_down.clone() {
        h.dispatch_user(action);
    }
    assert_eq!(h.notice_text(), None, "held Down across 180 turn must not emit notice");
    assert!(h.session.state().phone.slider.is_none(), "stale turn Down must not arm phone slider");

    h.publish();
    h.settle();
    let before_diam = h.snap.brush.brush.diameter;
    let fresh_start = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(0)).unwrap());
    let d: Vec<_> = h.touch(21, PointerPhase::Down, fresh_start, 2).into_ui_actions().collect();
    let m: Vec<_> = h.touch(21, PointerPhase::Move, [fresh_start[0], fresh_start[1] - 35.0], 16).into_ui_actions().collect();
    let u: Vec<_> = h.touch(21, PointerPhase::Up, [fresh_start[0], fresh_start[1] - 35.0], 16).into_ui_actions().collect();
    h.apply_user(d.into_iter().chain(m).chain(u));
    assert_eq!(h.notice_text(), None);
    assert!((h.snap.brush.brush.diameter - before_diam).abs() > 0.5);

    let menu_tile = h.snap.phone_bar.as_ref().unwrap().tiles.iter().find(|t| t.enabled && matches!(t.kind, layer_ui::PhoneTileKind::Menu)).unwrap().id;
    let wrapped_tile = h.snap.controls.wrap_action(
        ControlSurface::PhoneGrid,
        UiAction::Phone { action: layer_ui::PhoneAction::ActivateTile { id: menu_tile } },
    ).unwrap();
    h.session.set_viewport([390.0, 760.0], [390, 760]).unwrap();
    assert_eq!(h.session.state().toolbar_context().generation, gen_before, "same-axis resize must not bump toolbar_context_generation");
    h.dispatch_user(wrapped_tile);
    assert_eq!(h.notice_text(), None);
    assert!(h.session.state().phone.menu, "unchanged tile tap survives same-axis resize");
    h.apply_user([UiAction::Phone { action: layer_ui::PhoneAction::Menu }]);

    let held_for_landscape: Vec<_> = h.touch(22, PointerPhase::Down, fresh_start, 2).into_ui_actions().collect();
    h.session.set_viewport([844.0, 390.0], [844, 390]).unwrap();
    assert_eq!(h.session.state().toolbar_context().generation, gen_before, "landscape resize must not bump toolbar_context_generation");
    for action in held_for_landscape {
        h.dispatch_user(action);
    }
    assert_eq!(h.notice_text(), None, "held Down across landscape resize must not emit notice");

    h.viewport = [844.0, 390.0];
    h.publish();
    h.settle();
    let ls_start = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(0)).unwrap());
    let held_for_desktop: Vec<_> = h.touch(23, PointerPhase::Down, ls_start, 2).into_ui_actions().collect();
    h.session.set_viewport([800.0, 900.0], [800, 900]).unwrap();
    assert_eq!(h.session.state().toolbar_context().generation, gen_before, "threshold crossing must not bump toolbar_context_generation");
    for action in held_for_desktop {
        h.dispatch_user(action);
    }
    assert_eq!(h.notice_text(), None, "held Down across threshold crossing must not emit notice");
}

#[test]
fn stale_h2_pending_and_committed_workspace_switch() {
    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    h.configure_phone_workspaces("paint");
    let tile5_rect = h.phone_part_rect(PhonePart::Tile(5)).expect("Paint tile 5");
    let saved_tile5 = h.tap_touch(ReproHarness::center(tile5_rect));
    assert!(!saved_tile5.is_empty());

    let size_start = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(0)).expect("Paint Size"));
    let saved_size_down: Vec<_> = h.touch(30, PointerPhase::Down, size_start, 2).into_ui_actions().collect();
    assert!(!saved_size_down.is_empty());
    let _ = h.touch(30, PointerPhase::Cancel, size_start, 2);

    h.session.dispatch(UiAction::Phone {
        action: layer_ui::PhoneAction::BeginWorkspaceSwitch { target: "photo".into(), adoption_serial: None },
    }).unwrap();
    h.publish();
    h.settle();
    assert!(h.snap.controls.surface(ControlSurface::PhoneGrid).is_none(), "pending switch revokes phone grid");
    assert!(h.snap.controls.surface(ControlSurface::PhoneRails).is_none(), "pending switch revokes phone rails");
    for action in saved_size_down.clone() {
        h.dispatch_user(action);
    }
    for action in saved_tile5.clone() {
        h.dispatch_user(action);
    }
    assert_eq!(h.notice_text(), None, "pending switch drops stale Down and tile tap silently");
    assert!(h.session.state().phone.slider.is_none());

    let mut photo_layout = WorkspacePreset::Photographer.layout(Platform::Android);
    photo_layout.phone_grid = Some(photo_grid_with_crop_at_paint_transform());
    let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&photo_layout).unwrap()).unwrap();
    h.session.begin_workspace_transition().unwrap();
    h.session.adopt_workspace(prepared).unwrap();
    let choices = vec![
        WorkspaceChoice { id: "sketch".into(), name: "Sketch".into() },
        WorkspaceChoice { id: "paint".into(), name: "Paint".into() },
        WorkspaceChoice { id: "photo".into(), name: "Photo".into() },
    ];
    let mut grids = BTreeMap::new();
    grids.insert("sketch".into(), WorkspacePreset::Painter.phone_grid_from(1));
    grids.insert("paint".into(), WorkspacePreset::Illustrator.phone_grid_from(1));
    grids.insert("photo".into(), photo_grid_with_crop_at_paint_transform());
    h.session.configure_workspace_manager(ManagedWorkspace {
        id: "photo".into(),
        name: "Photo".into(),
        baseline: photo_layout,
        choices: choices.clone(),
        switcher: choices,
        switcher_phone_grids: grids,
    }).unwrap();
    h.session.end_workspace_transition();

    let undo_before = h.session.engine().undo_len();
    for action in saved_size_down {
        h.dispatch_user(action);
    }
    assert_eq!(h.notice_text(), None, "old Paint Size Down after Photo adoption must not emit notice");
    assert!(h.session.state().phone.slider.is_none(), "old Paint Size Down must not arm Photo slider");

    for action in saved_tile5 {
        h.dispatch_user(action);
    }
    assert_eq!(h.notice_text(), None, "old Paint tile 5 after Photo adoption must not emit notice");
    assert!(!h.cropping(), "old Paint tile 5 (Scale/Rotate) must NEVER open Photo Crop");
    assert_eq!(h.session.engine().undo_len(), undo_before);

    h.publish();
    h.settle();
    let photo_tile5 = h.phone_part_rect(PhonePart::Tile(5)).expect("Photo tile 5");
    let fresh_tile5 = h.tap_touch(ReproHarness::center(photo_tile5));
    h.apply_user(fresh_tile5);
    assert_eq!(h.notice_text(), None);
    assert!(h.cropping(), "fresh Photo tile 5 must open Crop");

    let mut sketch = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Painter);
    let last_tile = sketch.snap.phone_bar.as_ref().unwrap().tiles.last().unwrap().id;
    let sketch_tap = sketch.tap_touch(ReproHarness::center(sketch.phone_part_rect(PhonePart::Tile(last_tile)).unwrap()));
    let mut paint_layout = WorkspacePreset::Illustrator.layout(Platform::Android);
    paint_layout.phone_grid = Some(WorkspacePreset::Illustrator.phone_grid_from(1));
    let prep_paint = PreparedWorkspace::new(WorkspaceCapture::from_template(&paint_layout).unwrap()).unwrap();
    sketch.session.begin_workspace_transition().unwrap();
    sketch.session.adopt_workspace(prep_paint).unwrap();
    sketch.session.end_workspace_transition();
    for action in sketch_tap {
        sketch.dispatch_user(action);
    }
    assert_eq!(sketch.notice_text(), None, "old Sketch tile delivered to Paint must not emit error notice");
}

#[test]
fn stale_h4_site1_settings_bar() {
    let mut phone = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    if phone.session.state().settings_bar.is_none() {
        phone.apply_user([UiAction::Invoke { command: CommandId::ShowToolSettingsBar }]);
    }
    let size_ref = phone.snap.controls.find_action(ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: "size".into(), value: 0.0 }).expect("Paint bar size ref");
    let stale_bar_size = ControlInput::down(
        size_ref,
        cid(1, 91),
        phone.snap.phone_turn_generation,
        UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(40.0), gesture_id: 0 },
    );
    phone.apply_user([UiAction::Invoke { command: CommandId::Fill }]);
    let before_diam = phone.session.state().brush.diameter;
    phone.dispatch_user(stale_bar_size);
    assert_eq!(phone.notice_text(), None, "H4 site 1a: stale settings bar Size Down on Fill must not emit notice");
    assert!((phone.session.state().brush.diameter - before_diam).abs() < 1e-3);

    let tol_ref = phone.snap.controls.find_action(ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: "tolerance".into(), value: 0.0 }).expect("Fill bar tolerance ref");
    let stale_fill_tol = ControlInput::down(
        tol_ref,
        cid(1, 92),
        phone.snap.phone_turn_generation,
        UiAction::ToolSettingContact { id: "tolerance".into(), phase: ContactPhase::Down, value: Some(0.5), gesture_id: 0 },
    );
    phone.apply_user([UiAction::Invoke { command: CommandId::ShowToolSettingsBar }]);
    assert!(phone.session.state().settings_bar.is_none());
    phone.dispatch_user(stale_fill_tol);
    assert_eq!(phone.notice_text(), None, "H4 site 1b: hidden settings bar tolerance Down must not emit notice");
}

#[test]
fn stale_h4_sites_2_and_3_and_closed_brush_panel() {
    let mut gtk = ReproHarness::new(Platform::Gtk, [1400.0, 900.0], WorkspacePreset::Painter);
    gtk.apply_user([UiAction::Invoke { command: CommandId::Crop }]);
    let crop_ctx = gtk.session.state().canvas_bar.as_ref().expect("Crop bar").context;
    let crop_editor_ref = gtk.snap.controls.open_bar_editor_ref(crop_ctx, CanvasBarEditorGroup::CropSize).expect("CropSize editor ref");
    let crop_ratio_action = gtk.snap.controls.wrap_action(ControlSurface::CanvasBar, UiAction::Invoke { command: CommandId::CropRatioFree }).expect("CropRatioFree ref");
    gtk.apply_user([UiAction::Invoke { command: CommandId::CancelTransform }]);
    assert!(gtk.snap.controls.open_bar_editor(crop_editor_ref).is_none());
    gtk.dispatch_user(ControlInput::open_editor(crop_editor_ref));
    assert_eq!(gtk.notice_text(), None, "H4 site 2: stale OpenBarEditor after Crop cancel must not emit notice");
    gtk.dispatch_user(crop_ratio_action);
    assert_eq!(gtk.notice_text(), None, "H4 site 3: stale CropRatioFree bar edit after Crop cancel must not emit notice");

    gtk.apply_user([UiAction::Invoke { command: CommandId::Crop }]);
    assert!(gtk.snap.controls.open_bar_editor(crop_editor_ref).is_none(), "old Crop editor ref stays rejected after reopening Crop");
    let fresh_crop_ctx = gtk.session.state().canvas_bar.as_ref().expect("reopened Crop bar").context;
    let fresh_editor_ref = gtk.snap.controls.open_bar_editor_ref(fresh_crop_ctx, CanvasBarEditorGroup::CropSize).expect("fresh CropSize ref");
    assert_eq!(gtk.snap.controls.open_bar_editor(fresh_editor_ref), Some((fresh_crop_ctx, CanvasBarEditorGroup::CropSize)));
    gtk.apply_user([UiAction::Invoke { command: CommandId::CancelTransform }]);

    let mut brush_h = ReproHarness::new(Platform::Gtk, [1400.0, 900.0], WorkspacePreset::Illustrator);
    brush_h.apply_user([UiAction::Invoke { command: CommandId::EditBrush }]);
    let dup = brush_h.snap.controls.wrap_action(
        ControlSurface::BrushSettings,
        UiAction::BrushSettings { action: BrushSettingsAction::Duplicate },
    ).expect("Duplicate ref");
    brush_h.apply_user([dup]);
    brush_h.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::CancelRename }]);
    let stale_rename = brush_h.snap.controls.wrap_action(
        ControlSurface::BrushSettings,
        UiAction::BrushSettings { action: BrushSettingsAction::BeginRename },
    ).expect("BeginRename ref");
    brush_h.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Close }]);
    assert!(brush_h.session.state().brush_settings.is_none());
    brush_h.dispatch_user(stale_rename.clone());
    assert_eq!(brush_h.notice_text(), None, "closed brush panel BeginRename must not emit notice");
    assert!(brush_h.session.state().brush_settings.is_none());

    brush_h.apply_user([UiAction::Invoke { command: CommandId::EditBrush }]);
    brush_h.dispatch_user(stale_rename);
    assert_eq!(brush_h.notice_text(), None, "old brush panel ref stays stale after reopening");
    assert!(!brush_h.session.state().brush_settings.as_ref().unwrap().naming);
}

#[test]
fn stale_unsafe_split_press_and_target_changes() {
    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    h.apply_user([UiAction::SelectBrush { id: 2 }]);
    let start = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(0)).expect("brush 2 Size"));
    let split_down: Vec<_> = h.touch(40, PointerPhase::Down, start, 2).into_ui_actions().collect();
    assert!(!split_down.is_empty());

    h.apply_user([UiAction::SelectBrush { id: 3 }]);
    let eraser_diam = h.session.state().brush.diameter;
    for action in split_down.clone() {
        h.dispatch_user(action);
    }
    assert_eq!(h.notice_text(), None, "split press delivered after switching brush 2->3 must not emit notice");
    assert!(h.session.state().phone.slider.is_none(), "split press must NOT arm phone.slider on brush 3");
    assert!((h.session.state().brush.diameter - eraser_diam).abs() < 1e-3);

    h.apply_user([UiAction::SelectBrush { id: 2 }]);
    let brush2_diam = h.session.state().brush.diameter;
    for action in split_down {
        h.dispatch_user(action);
    }
    assert_eq!(h.notice_text(), None, "brush A->B->A old Down must not emit notice");
    assert!(h.session.state().phone.slider.is_none(), "brush A->B->A old Down must not arm slider on replacement A");
    assert!((h.session.state().brush.diameter - brush2_diam).abs() < 1e-3);

    let layer_a = h.session.state().layer_tools.editing_layer.as_ref().unwrap().id;
    let old_layer_edit = h.snap.controls.wrap_action(
        ControlSurface::Toolbar,
        UiAction::SetToolSetting { id: "size".into(), value: 42.0 },
    ).expect("toolbar size ref");
    h.apply_user([UiAction::Invoke { command: CommandId::AddLayer }]);
    let layer_b = h.session.state().layer_tools.editing_layer.as_ref().unwrap().id;
    assert_ne!(layer_a, layer_b);
    h.apply_user([UiAction::SelectLayer { id: layer_a }]);
    let diam_before = h.session.state().brush.diameter;
    h.dispatch_user(old_layer_edit);
    assert_eq!(h.notice_text(), None, "stale layer A->B->A edit must not emit notice");
    assert!((h.session.state().brush.diameter - diam_before).abs() < 1e-3, "stale layer A->B->A edit must not mutate replacement A");

    h.apply_user([UiAction::Layer { action: LayerAction::AddMask { id: layer_a, replace: false } }]);
    let old_mask_edit = h.snap.controls.wrap_action(
        ControlSurface::Toolbar,
        UiAction::SetToolSetting { id: "size".into(), value: 55.0 },
    ).expect("mask toolbar size ref");
    h.apply_user([UiAction::Layer { action: LayerAction::Select { id: layer_a, mask: false } }]);
    let diam_after_mask = h.session.state().brush.diameter;
    h.dispatch_user(old_mask_edit);
    assert_eq!(h.notice_text(), None, "stale mask toggle edit must not emit notice");
    assert!((h.session.state().brush.diameter - diam_after_mask).abs() < 1e-3);

    let mut tx = ReproHarness::new(Platform::Gtk, [1400.0, 900.0], WorkspacePreset::Painter);
    tx.apply_user([
        UiAction::Invoke { command: CommandId::SelectAll },
        UiAction::Invoke { command: CommandId::TransformSelectionOutline },
    ]);
    let old_tx_angle = tx.snap.controls.find_action(ControlSurface::CanvasBar, &UiAction::SetToolSetting { id: "transform_angle".into(), value: 0.0 }).expect("tx angle ref");
    tx.apply_user([
        UiAction::Invoke { command: CommandId::CancelTransform },
        UiAction::Invoke { command: CommandId::TransformSelectionOutline },
    ]);
    let angle_before = tx.session.state().tool_settings.iter().find(|f| f.id == "transform_angle").unwrap().value;
    tx.dispatch_user(ControlInput::activate(old_tx_angle, UiAction::SetToolSetting { id: "transform_angle".into(), value: 0.5 }));
    assert_eq!(tx.notice_text(), None, "restarted transform drops stale angle ref");
    assert!((tx.session.state().tool_settings.iter().find(|f| f.id == "transform_angle").unwrap().value - angle_before).abs() < 1e-4);
}

#[test]
fn stale_unsafe_late_tails_and_serial_invariants() {
    assert!(
        serde_json::from_str::<ContactId>(r#"{"stream":1,"serial":0}"#).is_err(),
        "zero contact serial must be rejected at deserialize boundary"
    );

    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    let size_ref = h.snap.controls.resolve_phone_slider(0).expect("phone size binding").edit;
    let turn = h.snap.phone_turn_generation;
    let size_action = |phase, v| UiAction::ToolSettingContact { id: "size".into(), phase, value: Some(v), gesture_id: 0 };

    h.dispatch_user(ControlInput::down(size_ref, cid(1, 1), turn, size_action(ContactPhase::Down, 14.0)));
    h.dispatch_user(ControlInput::moved(cid(1, 1), size_action(ContactPhase::Move, 18.0)));
    h.dispatch_user(ControlInput::up(cid(1, 1), size_action(ContactPhase::Up, 18.0)));
    assert!((h.session.state().brush.diameter - 18.0).abs() < 0.01);

    h.dispatch_user(ControlInput::up(cid(1, 1), size_action(ContactPhase::Up, 66.0)));
    assert_eq!(h.notice_text(), None);
    assert!((h.session.state().brush.diameter - 18.0).abs() < 0.01, "duplicate Up must do nothing");

    h.dispatch_user(ControlInput::down(size_ref, cid(1, 2), turn, size_action(ContactPhase::Down, 18.0)));
    h.dispatch_user(ControlInput::moved(cid(1, 2), size_action(ContactPhase::Move, 20.0)));
    assert!((h.session.state().brush.diameter - 20.0).abs() < 0.01);

    h.dispatch_user(ControlInput::down(size_ref, cid(1, 1), turn, size_action(ContactPhase::Down, 90.0)));
    h.dispatch_user(ControlInput::down(size_ref, cid(1, 2), turn, size_action(ContactPhase::Down, 90.0)));
    assert_eq!(h.notice_text(), None);
    assert!(h.session.state().phone.slider.is_some(), "older or duplicate serial Down must be rejected before cancelling active drag 2");
    assert!((h.session.state().brush.diameter - 20.0).abs() < 0.01);

    h.dispatch_user(ControlInput::moved(cid(1, 1), size_action(ContactPhase::Move, 50.0)));
    assert_eq!(h.notice_text(), None);
    assert!((h.session.state().brush.diameter - 20.0).abs() < 0.01, "late Move(1,50) must not overwrite gesture 2");

    h.dispatch_user(ControlInput::cancel(cid(1, 1)));
    assert_eq!(h.notice_text(), None);
    assert!((h.session.state().brush.diameter - 20.0).abs() < 0.01, "late Cancel(1) must not cancel gesture 2");

    h.dispatch_user(ControlInput::moved(cid(1, 2), size_action(ContactPhase::Move, 24.0)));
    h.dispatch_user(ControlInput::up(cid(1, 2), size_action(ContactPhase::Up, 24.0)));
    assert_eq!(h.notice_text(), None);
    assert!((h.session.state().brush.diameter - 24.0).abs() < 0.01);
}

#[test]
fn stale_unsafe_stale_trial_a_cancel() {
    let mut fx = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    fx.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }]);
    let bar_a = fx.session.state().settings_bar.as_ref().expect("trial A bar").clone();
    let (layer_a, serial_a) = bar_a.items.iter().find_map(|item| match &item.option {
        ToolOption::Property { layer, trial_serial, control, .. } if control.key == "sigma" => Some((*layer, (*trial_serial)?)),
        _ => None,
    }).expect("sigma layer");
    let sigma_val = |layer, v: f64| UiAction::Effect {
        action: EffectAction::Number {
            layer,
            key: "sigma".into(),
            operation: NumericOperation::Value { value: v },
        },
    };
    let sigma_ref_a = fx.snap.controls.find_action(ControlSurface::SettingsBar, &sigma_val(layer_a, 0.0)).expect("trial A sigma ref");
    let cid_a = cid(2, 1);
    fx.dispatch_user(ControlInput::down(sigma_ref_a, cid_a, fx.snap.phone_turn_generation, sigma_val(layer_a, 2.0)));
    let discard_a = fx.snap.controls.wrap_action(
        ControlSurface::SettingsBar,
        UiAction::Effect { action: EffectAction::DiscardTrial { serial: serial_a } },
    ).expect("trial A discard ref");
    fx.apply_user([discard_a]);

    fx.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }]);
    let bar_b = fx.session.state().settings_bar.as_ref().expect("trial B bar").clone();
    let layer_b = bar_b.items.iter().find_map(|item| match &item.option {
        ToolOption::Property { layer, control, .. } if control.key == "sigma" => Some(*layer),
        _ => None,
    }).expect("sigma layer B");
    assert_eq!(layer_a, layer_b);
    let sigma_ref_b = fx.snap.controls.find_action(ControlSurface::SettingsBar, &sigma_val(layer_b, 0.0)).expect("trial B sigma ref");
    let cid_b = cid(2, 2);
    fx.dispatch_user(ControlInput::down(sigma_ref_b, cid_b, fx.snap.phone_turn_generation, sigma_val(layer_b, 4.0)));
    fx.dispatch_user(ControlInput::moved(cid_b, sigma_val(layer_b, 14.0)));
    fx.session.frame(100 * MS, 100 * MS).unwrap();
    assert!((trial_sigma(&fx.session) - 14.0).abs() < 0.05);

    fx.dispatch_user(ControlInput::cancel(cid_a));
    fx.session.frame(120 * MS, 120 * MS).unwrap();
    assert_eq!(fx.notice_text(), None);
    assert!((trial_sigma(&fx.session) - 14.0).abs() < 0.05, "stale trial A Cancel must not revert trial B");

    fx.dispatch_user(ControlInput::moved(cid_b, sigma_val(layer_b, 9.0)));
    fx.session.frame(140 * MS, 140 * MS).unwrap();
    assert!((trial_sigma(&fx.session) - 9.0).abs() < 0.05, "trial B must still accept next Move");
}

fn collect_menu_items(menu: &layer_ui::ContextMenu) -> Vec<(UiAction, bool, bool)> {
    fn walk(items: &[layer_ui::ContextMenuItem], out: &mut Vec<(UiAction, bool, bool)>) {
        for item in items {
            if let Some(action) = &item.action {
                out.push((action.clone(), item.enabled, item.selected == Some(true)));
            }
            for sec in &item.sections {
                walk(sec, out);
            }
        }
    }
    let mut out = Vec::new();
    for sec in &menu.sections {
        walk(sec, &mut out);
    }
    out
}

fn collect_menu_actions(menu: &layer_ui::ContextMenu) -> Vec<UiAction> {
    collect_menu_items(menu).into_iter().filter_map(|(a, enabled, _)| enabled.then_some(a)).collect()
}

#[derive(Clone, Debug, PartialEq)]
struct LayerSummary {
    id: u64,
    label: String,
    visible: bool,
    locked: bool,
    opacity_bits: u32,
    mask: (bool, bool, bool),
    selected: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct CommittedEffect {
    owner: Option<u64>,
    program: String,
    values: Vec<layer_core::EffectValue>,
    spatial: Option<layer_core::authored::EffectSpatialReference>,
}

#[derive(Clone, Debug, PartialEq)]
struct OwnerOutcome {
    undo_len: usize,
    redo_len: usize,
    tool: layer_ui::LayerCanvasTool,
    brush: serde_json::Value,
    editing_layer: Option<(u64, bool)>,
    selection: (bool, bool, bool),
    layers: Vec<LayerSummary>,
    committed_effects: Vec<CommittedEffect>,
    colors: serde_json::Value,
    tool_settings: Vec<(&'static str, u32)>,
    tool_extra: serde_json::Value,
    drawer: Option<layer_ui::DrawerAnchor>,
    header_editing: bool,
    workspace_zen: bool,
    brush_settings: Option<(u32, layer_ui::BrushSettingsSection, bool, bool, bool, bool)>,
    phone_menu: bool,
    phone_hidden: bool,
    phone_slider: bool,
    settings_bar: Option<(layer_ui::CanvasBarKind, Option<Arc<str>>, serde_json::Value, serde_json::Value)>,
    canvas_bar: Option<(layer_ui::CanvasBarKind, Option<Arc<str>>, serde_json::Value, serde_json::Value)>,
    settings_open: bool,
    command_search: bool,
    soft_proof: bool,
    gamut_warning: bool,
    camera: serde_json::Value,
    requests: Vec<String>,
    notice_text: Option<String>,
}

impl OwnerOutcome {
    fn capture(session: &UiSession<DummyRenderer>) -> Self {
        let s = session.state();
        Self {
            undo_len: session.engine().undo_len(),
            redo_len: session.engine().redo_len(),
            tool: s.layer_tools.tool,
            brush: serde_json::to_value(&s.brush).unwrap(),
            editing_layer: s.layer_tools.editing_layer.as_ref().map(|l| (l.id, l.mask_selected)),
            selection: (s.layer_tools.has_selection, s.layer_tools.quick_mask, s.layer_tools.vector_editing),
            layers: s.layers.iter().map(|l| LayerSummary {
                id: l.id,
                label: l.label.to_string(),
                visible: l.visible,
                locked: l.locked,
                opacity_bits: l.opacity.to_bits(),
                mask: (l.has_mask, l.mask_enabled, l.mask_selected),
                selected: l.selected,
            }).collect(),
            committed_effects: {
                let scene = session.engine().document().scene();
                scene.order().iter().filter_map(|&h| {
                    let app = scene.effect_application(h)?;
                    Some(CommittedEffect {
                        owner: scene.effect_owner(h).map(layer_ui::occurrence_token),
                        program: app.program.id.to_string(),
                        values: app.values.clone(),
                        spatial: app.spatial,
                    })
                }).collect()
            },
            colors: serde_json::to_value(&s.colors).unwrap(),
            tool_settings: s.tool_settings.iter().map(|t| (t.id, t.value.to_bits())).collect(),
            tool_extra: serde_json::to_value(&s.tool_extra).unwrap(),
            drawer: s.customization.drawer.as_ref().map(|d| d.anchor),
            header_editing: s.customization.header_editing,
            workspace_zen: s.workspace.zen_mode,
            brush_settings: s.brush_settings.as_ref().filter(|v| v.available).map(|v| (v.preset, v.section, v.naming, v.has_changes, v.can_undo, v.can_redo)),
            phone_menu: s.phone.menu,
            phone_hidden: s.phone.hidden,
            phone_slider: s.phone.slider.is_some(),
            settings_bar: s.settings_bar.as_ref().map(|b| (b.context.kind, b.key.clone(), serde_json::to_value(&b.items).unwrap(), serde_json::to_value(&b.completion).unwrap())),
            canvas_bar: s.canvas_bar.as_ref().map(|b| (b.context.kind, b.key.clone(), serde_json::to_value(&b.items).unwrap(), serde_json::to_value(&b.completion).unwrap())),
            settings_open: s.settings_open,
            command_search: s.command_search.is_some(),
            soft_proof: s.soft_proof,
            gamut_warning: s.gamut_warning,
            camera: serde_json::to_value(&s.camera).unwrap(),
            requests: s.requests.iter().map(|r| serde_json::to_string(&r.kind).unwrap()).collect(),
            notice_text: s.notice.as_ref().map(|n| n.text.to_string()),
        }
    }

    fn without_notice(mut self) -> Self {
        self.notice_text = None;
        self
    }
}

fn read_slider_value(session: &UiSession<DummyRenderer>, probe: &SliderProbe) -> Option<f32> {
    match probe {
        SliderProbe::Setting(id) => {
            if let Some(s) = session.state().tool_settings.iter().find(|s| s.id == id.as_str()) { return Some(s.value); }
            if id == "size" { return Some(session.state().brush.diameter); }
            if id == "opacity" { return Some(session.state().brush.opacity); }
            session.state().settings_bar.as_ref().and_then(|bar| {
                bar.items.iter().chain(bar.entries.iter().filter_map(|e| e.item.as_ref())).find_map(|item| match &item.option {
                    ToolOption::Numeric(f) if f.id == id.as_str() => Some(f.value),
                    ToolOption::Range { bounds, .. } => bounds.iter().find(|f| f.id == id.as_str()).map(|f| f.value),
                    _ => None,
                })
            })
        }
        SliderProbe::Effect(layer, key) => {
            session.state().settings_bar.as_ref().and_then(|bar| {
                bar.items.iter().chain(bar.entries.iter().filter_map(|e| e.item.as_ref())).find_map(|item| match &item.option {
                    ToolOption::Property { layer: l, control, .. } if l == layer && control.key == *key => match control.value {
                        layer_core::EffectValue::Number(v) => Some(v),
                        _ => None,
                    },
                    ToolOption::Levels(model) if model.layer == *layer => model.markers().into_iter().find(|m| m.key == *key).map(|m| m.value),
                    _ => None,
                })
            })
        }
    }
}

fn unwrap_control_inner(action: &UiAction) -> &UiAction {
    match action {
        UiAction::Control { input: ControlInput::Activate { action, .. } } => action,
        other => other,
    }
}

fn assert_control_parity(
    fresh_state: impl Fn() -> ReproHarness,
    scene_click: Option<([f32; 2], PointerSource)>,
    surface: ControlSurface,
    raw_action: &UiAction,
    stale_ref_from_other_session: ControlRef,
    label: &str,
) -> bool {
    let mut h = fresh_state();
    let before = OwnerOutcome::capture(&h.session);
    let rev_before = h.session.state().revision;
    let cross_ch = h.session.dispatch_user_action(ControlInput::activate(stale_ref_from_other_session, raw_action.clone())).unwrap();
    assert!(!cross_ch.control_admitted && cross_ch.regions == 0, "{label}: cross-session ControlRef must drop without admission");
    assert_eq!(h.session.state().revision, rev_before, "{label}: cross-session ControlRef must not bump revision");
    assert_eq!(OwnerOutcome::capture(&h.session), before, "{label}: cross-session ControlRef must not mutate owner state");

    let mut expected = fresh_state();
    let expected_res = expected.session.dispatch(raw_action.clone());
    let expected_outcome = OwnerOutcome::capture(&expected.session);

    let (emitted, control_count) = if let Some((pt, source)) = scene_click {
        h.present(1);
        let acts = h.tap_scene(source, pt, 1);
        let controls = acts.iter().filter(|a| matches!(a, UiAction::Control { input: ControlInput::Activate { .. } })).count();
        assert_eq!(controls, 1, "{label}: scene activation must emit exactly 1 ControlInput::Activate, got {acts:?}");
        (acts, controls)
    } else {
        let wrapped = h.snap.controls.wrap_action(surface, raw_action.clone())
            .unwrap_or_else(|| panic!("{label}: fresh session missing live ControlOffers binding on {surface:?} for {raw_action:?}"));
        (vec![wrapped], 1)
    };
    assert_eq!(control_count, 1);

    let mut admitted_controls = 0usize;
    for action in &emitted {
        let change = h.session.dispatch_user_action(action.clone())
            .unwrap_or_else(|e| panic!("{label}: dispatch_user_action failed for {action:?}: {e:?}"));
        if matches!(action, UiAction::Control { input: ControlInput::Activate { .. } }) && change.control_admitted {
            admitted_controls += 1;
        }
    }

    let actual_outcome = OwnerOutcome::capture(&h.session);
    let is_hide_bar = surface == ControlSurface::CanvasBar
        && matches!(raw_action, UiAction::Invoke { command: CommandId::ShowCanvasActionBar });
    match expected_res {
        Ok(_) if is_hide_bar => {
            assert_eq!(actual_outcome.clone().without_notice(), expected_outcome.clone().without_notice(), "{label}: HideBar state parity mismatch");
            assert!(actual_outcome.notice_text.is_some(), "{label}: HideBar must publish hidden-bar notice");
            assert_eq!(admitted_controls, 1, "{label}: live HideBar must be directly admitted once");
        }
        Ok(_) => {
            assert_eq!(actual_outcome, expected_outcome, "{label}: scene activation outcome must match baseline dispatch({raw_action:?})");
            assert_eq!(admitted_controls, 1, "{label}: live control must be directly admitted once");
        }
        Err(err) => {
            assert_eq!(actual_outcome.notice_text.as_deref(), Some(err.as_str()), "{label}: error notice must match baseline error");
            assert_eq!(actual_outcome.clone().without_notice(), before.clone().without_notice(), "{label}: refused action must leave state unchanged");
            assert_eq!(admitted_controls, 0, "{label}: errored action must not report admission");
        }
    }
    actual_outcome != before
}

enum SliderProbe {
    Setting(String),
    Effect(u64, String),
}

impl SliderProbe {
    fn action(&self, phase: ContactPhase, value: f32) -> UiAction {
        match self {
            Self::Setting(id) => UiAction::ToolSettingContact { id: id.clone(), phase, value: Some(value), gesture_id: 0 },
            Self::Effect(layer, key) => UiAction::Effect {
                action: EffectAction::Number {
                    layer: *layer,
                    key: key.clone(),
                    operation: NumericOperation::Value { value: f64::from(value) },
                },
            },
        }
    }
}

fn is_non_control_panel_action(action: &UiAction) -> bool {
    matches!(
        action,
        UiAction::Customize { .. }
            | UiAction::SelectPanelTab { .. }
            | UiAction::OpenSettings { .. }
            | UiAction::PaletteCommand { .. }
            | UiAction::ShowClippedColors { .. }
            | UiAction::Color { .. }
            | UiAction::ColorEdit { .. }
            | UiAction::SetColor { .. }
            | UiAction::Layer { .. }
            | UiAction::SelectLayer { .. }
            | UiAction::SetLayerVisibility { .. }
            | UiAction::SetLayerOpacity { .. }
            | UiAction::SelectBrush { .. }
            | UiAction::SelectEraserBrush { .. }
            | UiAction::SelectBrushSet { .. }
            | UiAction::SelectToolGroup { .. }
            | UiAction::SelectLibrarySet { .. }
            | UiAction::ToggleOtherBrushes
            | UiAction::BrushLibrary { .. }
            | UiAction::Navigator { .. }
            | UiAction::SetZoom { .. }
            | UiAction::SetRotation { .. }
            | UiAction::SetZoomLocked { .. }
            | UiAction::SetRotationLocked { .. }
            | UiAction::SetRotationSnapping { .. }
            | UiAction::FilterPicker { .. }
            | UiAction::Histogram { .. }
            | UiAction::PrintProof { .. }
            | UiAction::ColorEditor { .. }
            | UiAction::PaperPicker { .. }
            | UiAction::GradientColorMenu { .. }
            | UiAction::PropertyColorMenu { .. }
            | UiAction::Effect { action: EffectAction::TryFilter { .. } | EffectAction::Insert { .. } | EffectAction::InsertAttached { .. } }
    )
}

fn exercise_mounted_controls(
    make_state: impl Fn() -> ReproHarness,
    tag: &str,
    (shard, shards): (usize, usize),
) {
    let probe = make_state();
    let layout = probe.host.latest_layout();
    let ptr_src = if probe.platform.presents_phone_layout() {
        PointerSource::Touch { id: 90 }
    } else {
        PointerSource::Mouse { button: ctk::MouseButton::Primary }
    };
    type MountedAction = (String, Option<([f32; 2], PointerSource)>, ControlSurface, UiAction, ControlRef);
    let mut mounted_actions: Vec<MountedAction> = Vec::new();
    let mut mounted_sliders: Vec<(String, ControlSurface, ControlRef, SliderProbe, f32, f32)> = Vec::new();
    let mut disabled_negatives: Vec<(ControlSurface, UiAction)> = Vec::new();
    let mut seen_refs: Vec<ControlRef> = Vec::new();

    if let Some(bar) = probe.snap.phone_bar.as_ref() {
        for tile in &bar.tiles {
            if !tile.enabled && !tile.tile.as_ref().is_some_and(|v| v.has_variants) {
                disabled_negatives.push((ControlSurface::PhoneGrid, UiAction::Phone { action: layer_ui::PhoneAction::ActivateTile { id: tile.id } }));
            }
        }
    }

    let routed_hit = |rect: ctk_scene::Rect, hit: ctk::LocalHit| {
        let pt = ReproHarness::center(rect);
        layout.hits.routed_hit_scrolled(pt, &[]).is_some_and(|(r, _)| r.target == hit).then_some((pt, ptr_src))
    };

    for (rect, hit) in layout.hits.iter() {
        if let Some(phone_part) = layout.parts.phone(*hit) {
            match phone_part {
                PhonePart::Tile(id) => {
                    let tile = probe.snap.phone_bar.as_ref()
                        .and_then(|b| b.tiles.iter().find(|t| t.id == id))
                        .unwrap_or_else(|| panic!("{tag}: hit phone tile {id} missing from phone_bar"));
                    assert!(tile.enabled || tile.tile.as_ref().is_some_and(|v| v.has_variants), "{tag}: disabled phone tile {id} must not be hit-bound");
                    if matches!(tile.kind, layer_ui::PhoneTileKind::Control(control) if control.returns_to_gallery()) {
                        continue;
                    }
                    let tile_action = UiAction::Phone { action: layer_ui::PhoneAction::ActivateTile { id } };
                    let source = probe.snap.controls.find_action(ControlSurface::PhoneGrid, &tile_action)
                        .unwrap_or_else(|| panic!("{tag}: enabled phone tile {id} missing ControlOffers binding"));
                    if !seen_refs.contains(&source) {
                        seen_refs.push(source);
                        let click = (!tile.tile.as_ref().is_some_and(|v| v.menu)).then(|| (ReproHarness::center(*rect), ptr_src));
                        mounted_actions.push((format!("{tag}/phone-tile-{id}"), click, ControlSurface::PhoneGrid, tile_action, source));
                    }
                }
                PhonePart::Slider(idx) => {
                    let binding = probe.snap.controls.resolve_phone_slider(idx)
                        .unwrap_or_else(|| panic!("{tag}: mounted phone slider {idx} missing SliderBinding"));
                    if !seen_refs.contains(&binding.edit) {
                        seen_refs.push(binding.edit);
                        let v0 = binding.field.numeric.resolve_position(f64::from(binding.field.value), POLICY_SLIDER_LOW) as f32;
                        let v1 = binding.field.numeric.resolve_position(f64::from(binding.field.value), POLICY_SLIDER_HIGH) as f32;
                        mounted_sliders.push((format!("{tag}/phone-slider-{idx}"), ControlSurface::PhoneRails, binding.edit, SliderProbe::Setting(binding.field.id.to_owned()), v0, v1));
                    }
                }
                _ => {}
            }
        }
        if let Some(crate::header::HeaderPart::Item { id, item: layer_ui::HeaderItem::Tool { control } }) = layout.parts.header(*hit)
            && !control.opens_menu()
            && !control.returns_to_gallery()
            && !matches!(control, layer_ui::ToolbarControl::ColorPicker | layer_ui::ToolbarControl::Command { command: CommandId::Eyedropper })
            && let Some(view) = probe.snap.header_items.iter().find(|v| v.id == id)
            && (view.enabled || view.has_variants) && !view.menu
        {
            let raw = UiAction::ActivateHeaderItem { id };
            let source = probe.snap.controls.find_action(ControlSurface::WorkspaceTiles, &raw)
                .unwrap_or_else(|| panic!("{tag}: enabled header item {id} missing ControlOffers binding"));
            if !seen_refs.contains(&source) {
                seen_refs.push(source);
                mounted_actions.push((format!("{tag}/header-{id}"), routed_hit(*rect, *hit), ControlSurface::WorkspaceTiles, raw, source));
            }
        }
        if let Some((panel, part)) = layout.parts.panel(*hit) {
            let control_panel = matches!(
                panel,
                layer_ui::Panel::Toolbar | layer_ui::Panel::Commands | layer_ui::Panel::CustomToolbar(_) | layer_ui::Panel::ToolSettings
            );
            match part {
                PanelPart::Action { action, .. } | PanelPart::CircleAction { action, .. } | PanelPart::SplitAction { action, .. } => {
                    if let UiAction::Control { input: ControlInput::Activate { source, action: inner } } = &action {
                        if !seen_refs.contains(source) {
                            seen_refs.push(*source);
                            let surface = ControlSurface::from_u32(source.surface).expect("valid surface");
                            mounted_actions.push((format!("{tag}/{panel:?}/action"), routed_hit(*rect, *hit), surface, inner.as_ref().clone(), *source));
                        }
                    } else if control_panel && !is_non_control_panel_action(&action) {
                        panic!("{tag}/{panel:?}: mounted control action escaped ControlOffers wrapping: {action:?}");
                    }
                }
                PanelPart::ToolChoice { action, .. } => {
                    if let UiAction::Control { input: ControlInput::Activate { source, action: inner } } = &action {
                        if !seen_refs.contains(source) {
                            seen_refs.push(*source);
                            let surface = ControlSurface::from_u32(source.surface).expect("valid surface");
                            mounted_actions.push((format!("{tag}/{panel:?}/tool-choice"), routed_hit(*rect, *hit), surface, inner.as_ref().clone(), *source));
                        }
                    } else if !action.admitted_without_control_offer() {
                        panic!("{tag}/{panel:?}: tool choice escaped ControlOffers wrapping: {action:?}");
                    }
                }
                PanelPart::ToolbarTile { tile_id, control } => {
                    if control.slider().is_none()
                        && !control.returns_to_gallery()
                        && !matches!(control, layer_ui::ToolbarControl::Divider | layer_ui::ToolbarControl::Color | layer_ui::ToolbarControl::ToolOptions { .. })
                        && !control.opens_menu()
                    {
                        let view = probe.snap.toolbar_tile(panel, tile_id, control)
                            .unwrap_or_else(|| panic!("{tag}: hit tile {panel:?}/{tile_id} missing view"));
                        if view.enabled || view.has_variants {
                            let tile_action = UiAction::ActivateTile { panel, tile: tile_id };
                            let source = probe.snap.controls.find_action(ControlSurface::WorkspaceTiles, &tile_action)
                                .unwrap_or_else(|| panic!("{tag}: enabled tile {panel:?}/{tile_id} missing ControlOffers binding"));
                            if !seen_refs.contains(&source) {
                                seen_refs.push(source);
                                let click = (!view.menu).then(|| routed_hit(*rect, *hit)).flatten();
                                mounted_actions.push((format!("{tag}/{panel:?}/tile-{tile_id}"), click, ControlSurface::WorkspaceTiles, tile_action, source));
                            }
                        } else {
                            disabled_negatives.push((ControlSurface::WorkspaceTiles, UiAction::ActivateTile { panel, tile: tile_id }));
                        }
                    }
                }
                PanelPart::Slider { id, numeric, .. } => {
                    let surface = match panel { layer_ui::Panel::ToolSettings => ControlSurface::ToolPanel, _ => ControlSurface::Toolbar };
                    let (slider_surface, source, slider_probe) = match &id {
                        crate::SliderId::ToolbarSize(_) => {
                            let b = probe.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).expect("ToolbarSize binding");
                            (ControlSurface::Toolbar, b.edit, SliderProbe::Setting(b.field.id.to_owned()))
                        }
                        crate::SliderId::ToolbarStrength(_) => {
                            let b = probe.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).expect("ToolbarStrength binding");
                            (ControlSurface::Toolbar, b.edit, SliderProbe::Setting(b.field.id.to_owned()))
                        }
                        crate::SliderId::ToolSetting(setting_id) => {
                            let tmpl = UiAction::SetToolSetting { id: (*setting_id).into(), value: 0.0 };
                            let (s, r) = probe.snap.controls.find_action(surface, &tmpl).map(|r| (surface, r))
                                .or_else(|| probe.snap.controls.find_action(ControlSurface::SettingsBar, &tmpl).map(|r| (ControlSurface::SettingsBar, r)))
                                .or_else(|| probe.snap.controls.find_action(ControlSurface::CanvasBar, &tmpl).map(|r| (ControlSurface::CanvasBar, r)))
                                .unwrap_or_else(|| panic!("{tag}/{panel:?}: mounted ToolSetting slider {setting_id} missing ControlOffers binding"));
                            (s, r, SliderProbe::Setting((*setting_id).to_owned()))
                        }
                        crate::SliderId::LayerProperty { layer, key } if control_panel => {
                            let tmpl = UiAction::Effect { action: EffectAction::Number { layer: *layer, key: key.clone(), operation: NumericOperation::Value { value: 0.0 } } };
                            let r = probe.snap.controls.find_action(ControlSurface::SettingsBar, &tmpl)
                                .unwrap_or_else(|| panic!("{tag}/{panel:?}: mounted LayerProperty slider ({layer}, {key}) missing ControlOffers binding"));
                            (ControlSurface::SettingsBar, r, SliderProbe::Effect(*layer, key.clone()))
                        }
                        _ => continue,
                    };
                    if !seen_refs.contains(&source) {
                        seen_refs.push(source);
                        let v0 = numeric.resolve_position(numeric.soft_min, POLICY_SLIDER_LOW) as f32;
                        let v1 = numeric.resolve_position(numeric.soft_min, POLICY_SLIDER_HIGH) as f32;
                        mounted_sliders.push((format!("{tag}/{panel:?}/slider-{id:?}"), slider_surface, source, slider_probe, v0, v1));
                    }
                }
                PanelPart::Menu { source: crate::popup::MenuSource::Frozen(_, model), .. } => {
                    for (action, enabled, _) in collect_menu_items(&model) {
                        if !enabled { continue; }
                        if let UiAction::Control { input: ControlInput::Activate { source, action: inner } } = &action {
                            if !seen_refs.contains(source) {
                                seen_refs.push(*source);
                                mounted_actions.push((format!("{tag}/{panel:?}/menu"), None, ControlSurface::from_u32(source.surface).unwrap(), inner.as_ref().clone(), *source));
                            }
                        } else if control_panel && !is_non_control_panel_action(&action) {
                            panic!("{tag}/{panel:?}: menu action escaped ControlOffers wrapping: {action:?}");
                        }
                    }
                }
                _ => {}
            }
        }
    }

    for slot in [CanvasBarSlot::Command, CanvasBarSlot::Settings] {
        let surface = if slot == CanvasBarSlot::Command { ControlSurface::CanvasBar } else { ControlSurface::SettingsBar };
        let Some(bar) = probe.snap.bar_view(slot) else { continue };
        let mut menus = Vec::new();
        if let Some(m) = probe.snap.canvas_bar_menu(bar.context, CanvasBarMenuId::More) { menus.push(("more", m)); }
        for item in bar.items.iter().chain(&bar.completion) {
            if let Some(dd) = item.dropdown_in(slot == CanvasBarSlot::Settings) && let Some(m) = probe.snap.canvas_bar_menu(bar.context, dd.menu) {
                menus.push(("dropdown", m));
            }
        }
        for (kind, menu) in menus {
            for (action, enabled, _) in collect_menu_items(menu) {
                if !enabled { disabled_negatives.push((surface, unwrap_control_inner(&action).clone())); continue; }
                if let UiAction::Control { input: ControlInput::Activate { source, action: inner } } = &action {
                    if !seen_refs.contains(source) {
                        seen_refs.push(*source);
                        mounted_actions.push((format!("{tag}/{slot:?}/{kind}"), None, ControlSurface::from_u32(source.surface).unwrap(), inner.as_ref().clone(), *source));
                    }
                } else if !is_non_control_panel_action(&action) && !matches!(action, UiAction::Control { input: ControlInput::OpenEditor { .. } }) {
                    panic!("{tag}/{slot:?}/{kind}: menu action escaped ControlOffers wrapping: {action:?}");
                }
            }
        }
    }

    assert!(!mounted_actions.is_empty() || !mounted_sliders.is_empty(), "{tag}: expected mounted controls");

    let mut admitted_count = 0usize;
    for (label, click, surface, raw_action, probe_ref) in mounted_actions.iter().skip(shard).step_by(shards) {
        if assert_control_parity(&make_state, *click, *surface, raw_action, *probe_ref, label) {
            admitted_count += 1;
        }
    }

    for (idx, (label, surface, probe_ref, slider_probe, v0, v1)) in mounted_sliders.iter().enumerate().skip(shard).step_by(shards) {
        let mut h = make_state();
        let turn = h.snap.phone_turn_generation;
        let before_val = read_slider_value(&h.session, slider_probe).unwrap_or_else(|| panic!("{label}: unable to read slider"));
        let target_val = if (before_val - *v1).abs() >= (before_val - *v0).abs() { *v1 } else { *v0 };
        let before = OwnerOutcome::capture(&h.session);
        let cross_ch = h.session.dispatch_user_action(ControlInput::down(*probe_ref, cid(8, idx as u64 + 1), turn, slider_probe.action(ContactPhase::Down, before_val))).unwrap();
        assert!(!cross_ch.control_admitted && cross_ch.regions == 0, "{label}: cross-session slider ref must drop");
        assert_eq!(OwnerOutcome::capture(&h.session), before, "{label}: cross-session slider ref must not mutate state");

        let source = h.snap.controls.find_action(*surface, &slider_probe.action(ContactPhase::Down, before_val)).expect("fresh slider binding");
        let contact = cid(9, idx as u64 + 1);
        let d_ch = h.session.dispatch_user_action(ControlInput::down(source, contact, turn, slider_probe.action(ContactPhase::Down, before_val))).unwrap();
        let m_ch = h.session.dispatch_user_action(ControlInput::moved(contact, slider_probe.action(ContactPhase::Move, target_val))).unwrap();
        let u_ch = h.session.dispatch_user_action(ControlInput::up(contact, slider_probe.action(ContactPhase::Up, target_val))).unwrap();
        h.session.frame(100 * MS, 100 * MS).unwrap();
        let after_val = read_slider_value(&h.session, slider_probe).unwrap();
        assert!(d_ch.control_admitted && m_ch.control_admitted && u_ch.control_admitted, "{label}: slider Down/Move/Up must each report direct admission");
        assert!((after_val - before_val).abs() > POLICY_EPS_SMALL, "{label}: slider drag did not change owner value ({before_val} -> {after_val})");
        assert_eq!(h.notice_text(), None);
        admitted_count += 1;

        let mut hc = make_state();
        let before_c = OwnerOutcome::capture(&hc.session);
        let source_c = hc.snap.controls.find_action(*surface, &slider_probe.action(ContactPhase::Down, before_val)).expect("cancel slider binding");
        let contact_c = cid(10, idx as u64 + 1);
        let down_c = hc.session.dispatch_user_action(ControlInput::down(source_c, contact_c, turn, slider_probe.action(ContactPhase::Down, before_val))).unwrap();
        let mid_ch = hc.session.dispatch_user_action(ControlInput::moved(contact_c, slider_probe.action(ContactPhase::Move, target_val))).unwrap();
        let _frame_ch = hc.session.frame(100 * MS, 100 * MS).unwrap();
        let mid_val = read_slider_value(&hc.session, slider_probe).unwrap();
        assert!(down_c.control_admitted && mid_ch.control_admitted && (mid_val - before_val).abs() > POLICY_EPS_SMALL, "{label}: drag Move must preview before Cancel");
        let cancel_ch = hc.session.dispatch_user_action(ControlInput::cancel(contact_c)).unwrap();
        hc.session.frame(120 * MS, 120 * MS).unwrap();
        assert!(cancel_ch.control_admitted && cancel_ch.regions != 0, "{label}: drag Cancel must report admission");
        assert!((read_slider_value(&hc.session, slider_probe).unwrap() - before_val).abs() < POLICY_EPS_MED, "{label}: drag Cancel must restore baseline");
        assert_eq!(hc.session.engine().undo_len(), before_c.undo_len);
        assert_eq!(hc.notice_text(), None);
    }

    assert!(admitted_count > 0, "{tag}: expected at least one admitted control with observable state change");
    for (surface, disabled_action) in disabled_negatives {
        assert_eq!(probe.snap.controls.find_action(surface, &disabled_action), None, "{tag}: disabled control must not be offered: {disabled_action:?}");
    }

    let mut neg = make_state();
    let before = OwnerOutcome::capture(&neg.session);
    let rev0 = neg.session.state().revision;
    let bogus_ref = ControlRef { revision: u64::MAX, surface: ControlSurface::Toolbar as u32, slot: 9999 };
    let bogus_ch = neg.session.dispatch_user_action(ControlInput::activate(bogus_ref, UiAction::Invoke { command: CommandId::Fill })).unwrap();
    assert!(!bogus_ch.control_admitted && bogus_ch.regions == 0);
    assert_eq!(neg.session.state().revision, rev0);
    assert_eq!(OwnerOutcome::capture(&neg.session), before);
}

fn find_filter_completion_hit(h: &ReproHarness, want_apply: bool) -> Option<[f32; 2]> {
    let matches_action = |action: &UiAction| match unwrap_control_inner(action) {
        UiAction::Effect { action: EffectAction::ApplyTrial { .. } } => want_apply,
        UiAction::Effect { action: EffectAction::DiscardTrial { .. } } => !want_apply,
        _ => false,
    };
    let layout = h.host.latest_layout();
    layout.hits.iter().find_map(|(rect, hit)| {
        let hit_matches = layout.parts.with_panel(*hit, |_, part| match part {
            PanelPart::Action { action, .. } | PanelPart::ToolChoice { action, .. } => matches_action(action),
            _ => false,
        }).unwrap_or(false)
            || layout.parts.with_overlay(*hit, |part| match part {
                crate::overlays::OverlayPart::CanvasBarAction { action, enabled: true, .. } => matches_action(action),
                _ => false,
            }).unwrap_or(false);
        if !hit_matches { return None; }
        let pt = ReproHarness::center(*rect);
        layout.hits.routed_hit_scrolled(pt, &[]).is_some_and(|(r, _)| r.target == *hit).then_some(pt)
    })
}

fn exercise_all_filters(platform: Platform, viewport: [f32; 2], tag: &str) {
    let filters = layer_core::bundled_effect_catalog().filters();
    assert_eq!(filters.len(), 58, "built-in filters");
    let mut h = ReproHarness::new(platform, viewport, WorkspacePreset::Illustrator);
    let mut baseline = ReproHarness::new(platform, viewport, WorkspacePreset::Illustrator);
    let ptr_src = if platform.presents_phone_layout() {
        PointerSource::Touch { id: 92 }
    } else {
        PointerSource::Mouse { button: ctk::MouseButton::Primary }
    };
    let mut prev_stale: Option<(ControlRef, UiAction)> = None;
    let mut contact_serial = 1u64;
    let mut scene_seq = 10u64;
    let is_filter_bar = |s: &UiSession<DummyRenderer>| s.state().settings_bar.as_ref().is_some_and(|b| b.key.as_deref().is_some_and(|k| k.starts_with("filter/")));

    for program in filters {
        let effect_id: &str = program.id();
        let pre_trial = OwnerOutcome::capture(&h.session);
        h.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: effect_id.into() } }]);
        let bar = h.session.state().settings_bar.as_ref().unwrap_or_else(|| panic!("{tag}/{effect_id}: filter bar missing")).clone();
        assert!(is_filter_bar(&h.session));

        if let Some((stale_ref, stale_act)) = prev_stale.take() {
            let before = OwnerOutcome::capture(&h.session);
            let rev0 = h.session.state().revision;
            let ch = h.session.dispatch_user_action(ControlInput::activate(stale_ref, stale_act)).unwrap();
            assert!(!ch.control_admitted && ch.regions == 0, "{tag}/{effect_id}: stale filter ref must not admit");
            assert_eq!(h.session.state().revision, rev0);
            assert_eq!(OwnerOutcome::capture(&h.session), before);
        }

        let pages: Vec<Option<UiAction>> = bar.items.iter().chain(&bar.completion).find_map(|item| match &item.option {
            ToolOption::Choice { items, .. } => {
                let p: Vec<_> = items.iter().filter(|c| matches!(&c.action, UiAction::Effect { action: EffectAction::SelectPage { .. } })).map(|c| Some(c.action.clone())).collect();
                (!p.is_empty()).then_some(p)
            }
            _ => None,
        }).unwrap_or_else(|| vec![None]);

        enum TrialEdit { Number(String, f64), Value(String, layer_core::EffectValue) }
        let mut verified = false;
        let mut captured_stale = None;
        let mut apply_edit: Option<(Option<UiAction>, TrialEdit)> = None;

        for page in pages {
            let page_opt = page.clone();
            if let Some(page_act) = page {
                let wrapped = h.snap.controls.wrap_action(ControlSurface::SettingsBar, page_act.clone()).expect("filter page binding");
                let ch = h.session.dispatch_user_action(wrapped).unwrap();
                assert!(ch.control_admitted, "{tag}/{effect_id}: page switch must admit");
                h.publish();
                h.settle();
            }

            let cur_bar = h.session.state().settings_bar.as_ref().unwrap().clone();
            let mut sliders = Vec::new();
            let mut choices = Vec::new();
            for item in cur_bar.items.iter().chain(cur_bar.entries.iter().filter_map(|e| e.item.as_ref())).chain(&cur_bar.completion) {
                match &item.option {
                    ToolOption::Property { layer, control, .. } if !control.disabled => match &control.kind {
                        layer_ui::PropertyKind::Number { numeric } => {
                            let tmpl = UiAction::Effect { action: EffectAction::Number { layer: *layer, key: control.key.clone(), operation: NumericOperation::Value { value: 0.0 } } };
                            let r = h.snap.controls.find_action(ControlSurface::SettingsBar, &tmpl).unwrap_or_else(|| panic!("{tag}/{effect_id}: {} missing binding", control.key));
                            let v0 = numeric.resolve_position(numeric.soft_min, POLICY_SLIDER_LOW) as f32;
                            let v1 = numeric.resolve_position(numeric.soft_min, POLICY_SLIDER_HIGH) as f32;
                            sliders.push((r, *layer, control.key.clone(), v0, v1));
                        }
                        layer_ui::PropertyKind::Choice { options } if !control.is_picker() => {
                            let current = match control.value { layer_core::EffectValue::Choice(v) => v, _ => u32::MAX };
                            for idx in 0..options.len() {
                                if idx as u32 != current {
                                    choices.push((control.key.clone(), layer_core::EffectValue::Choice(idx as u32), UiAction::Effect { action: EffectAction::Set { layer: *layer, key: control.key.clone(), value: layer_core::EffectValue::Choice(idx as u32) } }));
                                }
                            }
                        }
                        layer_ui::PropertyKind::Toggle => {
                            let current = match control.value { layer_core::EffectValue::Toggle(v) => v, _ => false };
                            let next = layer_core::EffectValue::Toggle(!current);
                            choices.push((control.key.clone(), next.clone(), UiAction::Effect { action: EffectAction::Set { layer: *layer, key: control.key.clone(), value: next } }));
                        }
                        _ => {}
                    },
                    ToolOption::Levels(model) => {
                        for m in model.markers().into_iter().filter(|m| m.enabled) {
                            let tmpl = UiAction::Effect { action: EffectAction::Number { layer: model.layer, key: m.key.clone(), operation: NumericOperation::Value { value: 0.0 } } };
                            let r = h.snap.controls.find_action(ControlSurface::SettingsBar, &tmpl).expect("levels marker binding");
                            let span = m.max - m.min;
                            sliders.push((r, model.layer, m.key.clone(), m.min + span * POLICY_SLIDER_LOW, m.min + span * POLICY_SLIDER_HIGH));
                        }
                    }
                    _ => {}
                }
            }

            if effect_id == "paper" && sliders.iter().any(|(_, _, k, _, _)| k == "scale") {
                apply_edit = Some((page_opt.clone(), TrialEdit::Number("scale".into(), 2.0)));
            }
            if let Some((r, layer, key, v0, v1)) = sliders.first() {
                let probe = SliderProbe::Effect(*layer, key.clone());
                let before_val = read_slider_value(&h.session, &probe).unwrap();
                let target_val = if (before_val - *v1).abs() >= (before_val - *v0).abs() { *v1 } else { *v0 };
                if (target_val - before_val).abs() > POLICY_EPS_SMALL {
                    if apply_edit.is_none() {
                        apply_edit = Some((page_opt.clone(), TrialEdit::Number(key.clone(), f64::from(target_val))));
                    }
                    contact_serial += 1;
                    let c = cid(50, contact_serial);
                    let turn = h.snap.phone_turn_generation;
                    let d_ch = h.session.dispatch_user_action(ControlInput::down(*r, c, turn, probe.action(ContactPhase::Down, before_val))).unwrap();
                    let m_ch = h.session.dispatch_user_action(ControlInput::moved(c, probe.action(ContactPhase::Move, target_val))).unwrap();
                    h.now += 20 * MS;
                    let _ = h.session.frame(h.now, h.now).unwrap();
                    let mid_val = read_slider_value(&h.session, &probe).unwrap();
                    assert!(d_ch.control_admitted && m_ch.control_admitted && (mid_val - before_val).abs() > POLICY_EPS_SMALL, "{tag}/{effect_id}/{key}: drag did not change value");
                    let cancel_ch = h.session.dispatch_user_action(ControlInput::cancel(c)).unwrap();
                    h.now += 20 * MS;
                    h.session.frame(h.now, h.now).unwrap();
                    assert!(cancel_ch.control_admitted && cancel_ch.regions != 0);
                    assert!((read_slider_value(&h.session, &probe).unwrap() - before_val).abs() < POLICY_EPS_MED);
                    assert_eq!(h.notice_text(), None);
                    verified = true;
                }
                captured_stale = Some((*r, UiAction::Effect { action: EffectAction::Number { layer: *layer, key: key.clone(), operation: NumericOperation::Value { value: f64::from(target_val) } } }));
            } else if let Some((key, val, choice_act)) = choices.first() {
                if apply_edit.is_none() {
                    apply_edit = Some((page_opt.clone(), TrialEdit::Value(key.clone(), val.clone())));
                }
                let before = OwnerOutcome::capture(&h.session);
                let wrapped = h.snap.controls.wrap_action(ControlSurface::SettingsBar, choice_act.clone()).expect("filter choice binding");
                let ch = h.session.dispatch_user_action(wrapped).unwrap();
                assert!(ch.control_admitted && ch.regions != 0, "{tag}/{effect_id}: filter choice/toggle must admit");
                assert_ne!(OwnerOutcome::capture(&h.session), before, "{tag}/{effect_id}: filter choice/toggle must change owner state");
                assert_eq!(h.notice_text(), None);
                verified = true;
            }
        }

        scene_seq += 1;
        h.present(scene_seq);
        let cancel_pt = find_filter_completion_hit(&h, false)
            .unwrap_or_else(|| panic!("{tag}/{effect_id}: mounted Cancel completion button missing from scene"));
        let cancel_acts = h.tap_scene(ptr_src, cancel_pt, scene_seq);
        let cancel_ctrl: Vec<_> = cancel_acts.iter().filter(|a| matches!(a, UiAction::Control { input: ControlInput::Activate { action, .. } } if matches!(action.as_ref(), UiAction::Effect { action: EffectAction::DiscardTrial { .. } }))).collect();
        assert_eq!(cancel_ctrl.len(), 1, "{tag}/{effect_id}: Cancel tap must emit exactly 1 DiscardTrial ControlInput, got {cancel_acts:?}");
        if captured_stale.is_none() && let UiAction::Control { input: ControlInput::Activate { source, action } } = cancel_ctrl[0] {
            captured_stale = Some((*source, action.as_ref().clone()));
        }
        let mut cancel_admitted = 0usize;
        for a in cancel_acts {
            let ch = h.session.dispatch_user_action(a).unwrap();
            if ch.control_admitted { cancel_admitted += 1; }
        }
        assert_eq!(cancel_admitted, 1, "{tag}/{effect_id}: scene Cancel must be directly admitted once");
        assert!(!is_filter_bar(&h.session), "{tag}/{effect_id}: scene Cancel must close filter trial");
        assert_eq!(OwnerOutcome::capture(&h.session), pre_trial, "{tag}/{effect_id}: scene Cancel must restore exact pre-trial owner state");
        h.publish();
        h.settle();

        h.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: effect_id.into() } }]);
        baseline.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: effect_id.into() } }]);
        if let Some((page_act, edit)) = apply_edit {
            if let Some(pa) = page_act {
                let w = h.snap.controls.wrap_action(ControlSurface::SettingsBar, pa.clone()).expect("apply page binding");
                assert!(h.session.dispatch_user_action(w).unwrap().control_admitted);
                baseline.session.dispatch(pa).unwrap();
                h.publish();
                h.settle();
                baseline.publish();
                baseline.settle();
            }
            let trial_layer = |s: &UiSession<DummyRenderer>, key: &str| {
                s.state().settings_bar.as_ref().unwrap().items.iter()
                    .chain(s.state().settings_bar.as_ref().unwrap().entries.iter().filter_map(|e| e.item.as_ref()))
                    .chain(&s.state().settings_bar.as_ref().unwrap().completion)
                    .find_map(|item| match &item.option {
                        ToolOption::Property { layer, control, .. } if control.key == key => Some(*layer),
                        ToolOption::Levels(model) if model.markers().iter().any(|m| m.key == key) => Some(model.layer),
                        _ => None,
                    }).unwrap_or_else(|| panic!("{tag}/{effect_id}: missing trial layer for {key}"))
            };
            let make_edit = |s: &UiSession<DummyRenderer>| match &edit {
                TrialEdit::Number(key, value) => UiAction::Effect {
                    action: EffectAction::Number { layer: trial_layer(s, key), key: key.clone(), operation: NumericOperation::Value { value: *value } },
                },
                TrialEdit::Value(key, value) => UiAction::Effect {
                    action: EffectAction::Set { layer: trial_layer(s, key), key: key.clone(), value: value.clone() },
                },
            };
            let h_edit = make_edit(&h.session);
            let h_wrapped = h.snap.controls.wrap_action(ControlSurface::SettingsBar, h_edit).expect("apply edit binding");
            assert!(h.session.dispatch_user_action(h_wrapped).unwrap().control_admitted, "{tag}/{effect_id}: trial edit before Apply must admit");
            h.now += 20 * MS;
            h.session.frame(h.now, h.now).unwrap();
            h.publish();
            h.settle();
            let b_edit = make_edit(&baseline.session);
            baseline.session.dispatch(b_edit).unwrap();
            baseline.now += 20 * MS;
            baseline.session.frame(baseline.now, baseline.now).unwrap();
        }
        let raw_apply = baseline.session.state().settings_bar.as_ref().unwrap().completion.iter().find_map(|item| match &item.option {
            ToolOption::Choice { items, .. } => items.iter().find(|c| matches!(c.action, UiAction::Effect { action: EffectAction::ApplyTrial { .. } })).map(|c| c.action.clone()),
            _ => None,
        }).expect("ApplyTrial completion");
        baseline.session.dispatch(raw_apply).unwrap();
        let expected_apply = OwnerOutcome::capture(&baseline.session);
        if effect_id == "paper" {
            assert_ne!(expected_apply.committed_effects, pre_trial.committed_effects, "{tag}/paper: changed scale must update committed paper spatial mapping");
            assert_eq!(expected_apply.undo_len, pre_trial.undo_len + 1, "{tag}/paper: changed scale must commit one undo step");
        }

        scene_seq += 1;
        h.present(scene_seq);
        let apply_pt = find_filter_completion_hit(&h, true)
            .unwrap_or_else(|| panic!("{tag}/{effect_id}: mounted Apply completion button missing from scene"));
        let apply_acts = h.tap_scene(ptr_src, apply_pt, scene_seq);
        let apply_ctrl = apply_acts.iter().filter(|a| matches!(a, UiAction::Control { input: ControlInput::Activate { action, .. } } if matches!(action.as_ref(), UiAction::Effect { action: EffectAction::ApplyTrial { .. } }))).count();
        assert_eq!(apply_ctrl, 1, "{tag}/{effect_id}: Apply tap must emit exactly 1 ApplyTrial ControlInput, got {apply_acts:?}");
        let mut apply_admitted = 0usize;
        for a in apply_acts {
            let ch = h.session.dispatch_user_action(a).unwrap();
            if ch.control_admitted { apply_admitted += 1; }
        }
        assert_eq!(apply_admitted, 1, "{tag}/{effect_id}: scene Apply must be directly admitted once");
        assert!(!is_filter_bar(&h.session), "{tag}/{effect_id}: scene Apply must close filter trial");
        assert_eq!(OwnerOutcome::capture(&h.session), expected_apply, "{tag}/{effect_id}: scene Apply outcome must match baseline dispatch(ApplyTrial)");
        assert!(verified || captured_stale.is_some());
        prev_stale = captured_stale;
        if h.session.engine().undo_len() > pre_trial.undo_len {
            h.session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
            baseline.session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        }
        h.publish();
        h.settle();
        baseline.publish();
        baseline.settle();
    }
}

mod exhaustive_control_contract_across_all_phone_and_desktop_workspaces {
    use super::*;

    const WHOLE: (usize, usize) = (0, 1);
    const POLICY_PHONE_VIEWPORT: (f32, f32) = (390.0, 844.0);
    const POLICY_DESKTOP_VIEWPORT: (f32, f32) = (1440.0, 900.0);
    const PHONE: [f32; 2] = [POLICY_PHONE_VIEWPORT.0, POLICY_PHONE_VIEWPORT.1];
    const DESKTOP: [f32; 2] = [POLICY_DESKTOP_VIEWPORT.0, POLICY_DESKTOP_VIEWPORT.1];

    #[test]
    fn painter_phone() { phone(WorkspacePreset::Painter) }
    #[test]
    fn painter_desktop() { desktop(WorkspacePreset::Painter) }
    #[test]
    fn illustrator_phone() { phone(WorkspacePreset::Illustrator) }
    #[test]
    fn illustrator_desktop() { desktop(WorkspacePreset::Illustrator) }
    #[test]
    fn photographer_phone() { phone(WorkspacePreset::Photographer) }
    #[test]
    fn photographer_desktop() { desktop(WorkspacePreset::Photographer) }

    mod desktop_selection {
        shards!(super::desktop_selection: shard_0 shard_1);
    }

    fn desktop_selection(shard: usize, shards: usize) {
        desktop_state("desktop/selection", (shard, shards), |h| h.apply_user([UiAction::Invoke { command: CommandId::SelectAll }, UiAction::Invoke { command: CommandId::Move }]));
    }
    #[test]
    fn desktop_vector_eraser() {
        desktop_state("desktop/vector_eraser", WHOLE, |h| h.apply_user([UiAction::Invoke { command: CommandId::NewVectorLayer }, UiAction::Invoke { command: CommandId::Eraser }]));
    }
    #[test]
    fn desktop_crop() { desktop_state("desktop/crop", WHOLE, |h| h.apply_user([UiAction::Invoke { command: CommandId::Crop }])) }
    #[test]
    fn desktop_brush_69() { desktop_state("desktop/brush_69", WHOLE, |h| h.apply_user([UiAction::SelectBrush { id: 69 }])) }
    #[test]
    fn desktop_brush_75() { desktop_state("desktop/brush_75", WHOLE, |h| h.apply_user([UiAction::SelectBrush { id: 75 }])) }
    #[test]
    fn desktop_filters() { exercise_all_filters(Platform::Gtk, DESKTOP, "desktop/filters") }
    #[test]
    fn phone_filters() { exercise_all_filters(Platform::Android, PHONE, "phone/filters") }
    #[test]
    fn desktop_transform() {
        desktop_state("desktop/transform", WHOLE, |h| h.apply_user([UiAction::Invoke { command: CommandId::SelectAll }, UiAction::Invoke { command: CommandId::TransformSelectionOutline }]));
    }
    #[test]
    fn desktop_mask() {
        desktop_state("desktop/mask", WHOLE, |h| {
            let layer = h.session.state().layer_tools.editing_layer.as_ref().unwrap().id;
            h.apply_user([UiAction::Layer { action: LayerAction::AddMask { id: layer, replace: false } }]);
        });
    }

    #[test]
    fn brush_settings_menu() {
        let mut brush_h = ReproHarness::new(Platform::Gtk, DESKTOP, WorkspacePreset::Illustrator);
        brush_h.apply_user([UiAction::Invoke { command: CommandId::EditBrush }]);
        let brush_view = brush_h.snap.brush_settings.as_ref().expect("open brush settings");
        let mut brush_menu_admitted = 0usize;
        for (action, enabled, _) in collect_menu_items(&brush_view.menu) {
            if !enabled {
                assert_eq!(brush_h.snap.controls.find_action(ControlSurface::BrushSettings, &action), None);
                continue;
            }
            let probe_ref = brush_h.snap.controls.find_action(ControlSurface::BrushSettings, &action).expect("enabled brush menu binding");
            if assert_control_parity(
                || {
                    let mut h = ReproHarness::new(Platform::Gtk, DESKTOP, WorkspacePreset::Illustrator);
                    h.apply_user([UiAction::Invoke { command: CommandId::EditBrush }]);
                    h
                },
                None,
                ControlSurface::BrushSettings,
                &action,
                probe_ref,
                &format!("brush_settings/menu/{action:?}"),
            ) {
                brush_menu_admitted += 1;
            }
        }
        assert!(brush_menu_admitted > 0, "expected at least one brush menu action admitted");
    }

    fn phone(preset: WorkspacePreset) {
        exercise_mounted_controls(
            || ReproHarness::new(Platform::Android, PHONE, preset),
            &format!("phone/{preset:?}/default"),
            WHOLE,
        );

        exercise_mounted_controls(
            || {
                let mut h = ReproHarness::new(Platform::Android, PHONE, preset);
                h.apply_user([UiAction::Invoke { command: CommandId::Fill }]);
                if h.session.state().settings_bar.is_none() {
                    h.apply_user([UiAction::Invoke { command: CommandId::ShowToolSettingsBar }]);
                }
                assert!(h.phone_part_rect(PhonePart::Slider(0)).is_none());
                assert!(h.phone_part_rect(PhonePart::Slider(1)).is_none());
                h
            },
            &format!("phone/{preset:?}/fill"),
            WHOLE,
        );
    }

    fn desktop(preset: WorkspacePreset) {
        exercise_mounted_controls(
            || ReproHarness::new(Platform::Gtk, DESKTOP, preset),
            &format!("desktop/{preset:?}/default"),
            WHOLE,
        );
    }

    fn desktop_state(tag: &str, part: (usize, usize), setup: impl Fn(&mut ReproHarness)) {
        exercise_mounted_controls(
            || {
                let mut h = ReproHarness::new(Platform::Gtk, DESKTOP, WorkspacePreset::Painter);
                setup(&mut h);
                h
            },
            tag,
            part,
        );
    }
}

#[test]
fn review11_f1_presented_scene_hits_and_toolbar_slider_stale_scene() {
    for build_next_scene in [true, false] {
        let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
        h.configure_phone_workspaces("paint");
        h.present(81);
        let transform_id = h.snap.phone_bar.as_ref().unwrap().tiles.iter()
            .find(|t| t.kind == layer_ui::PhoneTileKind::Control(layer_ui::ToolbarControl::Command { command: CommandId::ScaleRotate }))
            .expect("Paint ScaleRotate tile").id;
        let pos = ReproHarness::center(h.phone_part_rect(PhonePart::Tile(transform_id)).expect("Paint Transform rect"));
        h.adopt_phone_photo(true);
        if build_next_scene { h.submit_unpresented(82); }
        for a in h.tap_scene(PointerSource::Touch { id: 1 }, pos, 81) { h.dispatch_user(a); }
        assert!(!h.cropping(), "build_next_scene={build_next_scene}: visible Paint Transform on scene 81 must not open Photo Crop");
        assert_eq!(h.notice_text(), None);
    }

    {
        let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
        h.present(81);
        let transform_id = h.snap.phone_bar.as_ref().unwrap().tiles.iter()
            .find(|t| t.kind == layer_ui::PhoneTileKind::Control(layer_ui::ToolbarControl::Command { command: CommandId::ScaleRotate }))
            .expect("Paint ScaleRotate tile").id;
        let pos = ReproHarness::center(h.phone_part_rect(PhonePart::Tile(transform_id)).expect("Transform rect"));
        let down = h.send_scene(PointerSource::Touch { id: 2 }, PointerPhase::Down, pos, 81, 2);
        h.adopt_phone_photo(false);
        h.present(82);
        let up = h.send_scene(PointerSource::Touch { id: 2 }, PointerPhase::Up, pos, 82, 20);
        for a in down.into_iter().chain(up) { h.dispatch_user(a); }
        assert!(!h.cropping(), "Down before adoption + Up after presentation without manager must not open Crop");
        assert_eq!(h.notice_text(), None);
    }

    {
        let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
        h.configure_phone_workspaces("paint");
        h.present(81);
        let size_pos = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(0)).expect("Size thumb"));
        h.adopt_phone_photo(true);
        let photo_diam = h.session.state().brush.diameter;
        h.submit_unpresented(82);
        for a in h.drag_scene(PointerSource::Touch { id: 3 }, size_pos, [size_pos[0], size_pos[1] - 40.0], 81) { h.dispatch_user(a); }
        assert!((h.session.state().brush.diameter - photo_diam).abs() < 0.01, "stale scene 81 Size drag must not mutate Photo diameter");
        assert_eq!(h.notice_text(), None);
    }

    {
        let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
        h.apply_user([UiAction::SelectBrush { id: 2 }]);
        h.present(81);
        let size_pos = ReproHarness::center(h.phone_part_rect(PhonePart::Slider(0)).expect("Size thumb"));
        h.session.dispatch_user_action(UiAction::SelectBrush { id: 1 }).unwrap();
        let brush1_diam = h.session.state().brush.diameter;
        h.publish();
        for a in h.drag_scene(PointerSource::Touch { id: 4 }, size_pos, [size_pos[0], size_pos[1] - 40.0], 81) { h.dispatch_user(a); }
        assert!((h.session.state().brush.diameter - brush1_diam).abs() < 0.01, "stale scene 81 Size drag after brush 2->1 must not mutate brush 1");
        assert_eq!(h.notice_text(), None);
    }

    for (platform, viewport, source) in [
        (Platform::Gtk, [1440.0, 900.0], PointerSource::Mouse { button: ctk::MouseButton::Primary }),
        (Platform::Android, [1280.0, 900.0], PointerSource::Touch { id: 5 }),
    ] {
        let mut h = ReproHarness::new(platform, viewport, WorkspacePreset::Illustrator);
        h.apply_user([UiAction::SelectBrush { id: 2 }]);
        h.present(81);
        let size_track = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::Slider { id: crate::SliderId::ToolbarSize(_), .. }).then_some(*r)
            }).flatten()
        }).expect("Toolbar Size track");
        let track_mid = ReproHarness::center(size_track);
        h.session.dispatch_user_action(UiAction::SelectBrush { id: 3 }).unwrap();
        let brush3_diam = h.session.state().brush.diameter;
        h.publish();
        for a in h.tap_scene(source, track_mid, 81) { h.dispatch_user(a); }
        assert!((h.session.state().brush.diameter - brush3_diam).abs() < 0.01, "{platform:?}: stale scene 81 Size track tap must not mutate Eraser");
        assert_eq!(h.notice_text(), None);
        h.session.dispatch_user_action(UiAction::Invoke { command: CommandId::Fill }).unwrap();
        h.publish();
        for a in h.tap_scene(source, track_mid, 81) { h.dispatch_user(a); }
        assert_eq!(h.notice_text(), None, "{platform:?}: stale scene 81 Size tap after Fill must not panic or error");
    }
}

#[test]
fn review11_f2_delayed_drag_across_session_swap_and_inherit_window_state() {
    let mut outgoing = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    outgoing.apply_user([UiAction::SelectBrush { id: 2 }]);
    let size_pos = ReproHarness::center(outgoing.phone_part_rect(PhonePart::Slider(0)).expect("Size thumb"));
    let mut saved = Vec::new();
    saved.extend(outgoing.touch(1, PointerPhase::Down, size_pos, 2).into_ui_actions());
    saved.extend(outgoing.touch(1, PointerPhase::Move, [size_pos[0], size_pos[1] - 40.0], 16).into_ui_actions());
    saved.extend(outgoing.touch(1, PointerPhase::Up, [size_pos[0], size_pos[1] - 40.0], 16).into_ui_actions());
    assert!(saved.len() >= 3);

    let mut incoming = test_session_with_preset(Platform::Android, [390, 844], WorkspacePreset::Illustrator);
    incoming.inherit_window_state(&outgoing.session).unwrap();
    incoming.set_viewport([390.0, 844.0], [390, 844]).unwrap();
    let incoming_snap = apply_host_measurements(&mut incoming, [390.0, 844.0], 1.0, 1);
    assert_ne!(incoming_snap.document.document_file.epoch, outgoing.snap.document.document_file.epoch);
    let before = incoming.state().brush.diameter;

    for action in saved {
        incoming.dispatch_user_action(action).unwrap();
    }
    assert!(
        (incoming.state().brush.diameter - before).abs() < 0.01,
        "delayed drag from outgoing drawing must not change incoming drawing diameter ({before} -> {})",
        incoming.state().brush.diameter,
    );
    assert_eq!(incoming.state().notice.as_ref().map(|n| n.text.as_str()), None);
}

#[test]
fn review11_f3_filter_gradient_interruption_restores_or_drops_the_stop_and_releases_session() {
    let gradient_stops = |session: &UiSession<DummyRenderer>| -> Vec<f32> {
        session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
            ToolOption::Property { control, .. } | ToolOption::Gradient(control) => match &control.value {
                layer_core::EffectValue::Gradient(def) => Some(def.stops.iter().map(|s| s.position).collect()),
                _ => None,
            },
            _ => None,
        }).expect("gradient property stops")
    };
    for effect in ["gradient_map", "gradient_fill"] {
        for (platform, viewport, source) in [
            (Platform::Gtk, [1440.0, 900.0], PointerSource::Mouse { button: ctk::MouseButton::Primary }),
            (Platform::Android, [1280.0, 900.0], PointerSource::Touch { id: 10 }),
            (Platform::Android, [390.0, 844.0], PointerSource::Touch { id: 11 }),
        ] {
            let mut h = ReproHarness::new(platform, viewport, WorkspacePreset::Illustrator);
            h.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: effect.into() } }]);
            let initial = gradient_stops(&h.session);
            assert_eq!(initial, vec![0.0, 1.0], "{effect}/{platform:?}@{viewport:?} initial stops");

            let bar_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                h.host.latest_layout().parts.with_panel(*hit, |_, part| {
                    matches!(part, PanelPart::GradientBar { .. }).then_some(*r)
                }).flatten()
            }).unwrap_or_else(|| panic!("{effect}/{platform:?}@{viewport:?}: missing GradientBar hit"));
            let mid = ReproHarness::center(bar_rect);

            let send = |h: &mut ReproHarness, phase: PointerPhase, pos: [f32; 2]| {
                h.now += 16 * MS;
                let ev = PointerEvent::from_source(source, phase, pos, h.viewport, h.now).with_device_ns(h.now);
                let acts: Vec<_> = h.host.dispatch_pointer(ev).into_ui_actions().collect();
                for a in acts {
                    h.dispatch_user(a);
                }
            };
            send(&mut h, PointerPhase::Down, mid);
            send(&mut h, PointerPhase::Cancel, mid);
            h.publish();
            h.settle();
            assert_eq!(gradient_stops(&h.session), initial, "{effect}/{platform:?}@{viewport:?}: an unmoved press");
            send(&mut h, PointerPhase::Down, mid);
            send(&mut h, PointerPhase::Move, [mid[0] + 19.0, mid[1]]);
            send(&mut h, PointerPhase::Cancel, [mid[0] + 19.0, mid[1]]);
            h.publish();
            h.settle();

            let stops = gradient_stops(&h.session);
            let dropped = stops.len() == 3 && stops[1] > 0.5;
            assert!(if matches!(source, PointerSource::Mouse { .. }) { stops == initial } else { dropped }, "{effect}/{platform:?}@{viewport:?}: {stops:?}");
            assert_eq!(h.notice_text(), None, "{effect}/{platform:?}@{viewport:?}: Cancel notice");

            send(&mut h, PointerPhase::Down, mid);
            send(&mut h, PointerPhase::Up, mid);
            assert_eq!(
                h.notice_text(), None,
                "{effect}/{platform:?}@{viewport:?}: next press after Cancel must not fail with busy notice"
            );
        }
    }
}

#[test]
fn review11_f4_slot_variant_drawer_and_tile_drawn_meaning() {
    let adopt_paint = |h: &mut ReproHarness| {
        let mut paint_layout = WorkspacePreset::Illustrator.layout(Platform::Android);
        paint_layout.phone_grid = Some(WorkspacePreset::Illustrator.phone_grid_from(1));
        let capture = WorkspaceCapture::from_template(&paint_layout).unwrap();
        h.session.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = h.session.finish_workspace_startup();
        h.publish();
        h.settle();
    };

    for (tile_cmd, variant_cmd) in [
        (CommandId::Fill, CommandId::LassoFill),
        (CommandId::Select, CommandId::PolygonSelect),
    ] {
        let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Photographer);
        let tile_id = h.snap.phone_bar.as_ref().unwrap().tiles.iter().find_map(|t| {
            let layer_ui::PhoneTileKind::Control(c) = t.kind else { return None };
            let matches = match tile_cmd {
                CommandId::Fill => matches!(c, layer_ui::ToolbarControl::ToolSlot { slot: layer_ui::ToolSlotId::Fill }),
                CommandId::Select => matches!(c, layer_ui::ToolbarControl::Command { command: CommandId::Select }),
                _ => false,
            };
            matches.then_some(t.id)
        }).expect("slot tile on Photo phone grid");
        let tile_center = ReproHarness::center(h.phone_part_rect(PhonePart::Tile(tile_id)).expect("slot tile rect"));
        let first_tap = h.tap_touch(tile_center);
        h.apply_user(first_tap);
        h.now += 600 * MS;
        let second_tap = h.tap_touch(tile_center);
        h.apply_user(second_tap);

        let target_variant = layer_ui::ToolVariant::Command { command: variant_cmd };
        let row_part = crate::overlays::OverlayPart::Form(layer_ui_kit::components::form::FormPart {
            item: crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Library(
                crate::brush_library::LibraryItem::ToolRow(target_variant),
            )),
            target: layer_ui_kit::components::form::FormTarget::Activate,
        });
        let row_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_overlay(*hit, |p| (*p == row_part).then_some(*r)).flatten()
                .or_else(|| h.host.latest_layout().parts.with_panel(*hit, |_, p| match p {
                    PanelPart::ToolChoice { action, .. } | PanelPart::Action { action, .. }
                        if format!("{action:?}").contains(&format!("{variant_cmd:?}")) => Some(*r),
                    _ => None,
                }).flatten())
        }).unwrap_or_else(|| panic!("missing drawer row for {variant_cmd:?}"));
        let saved_drawer_tap = h.tap_touch(ReproHarness::center(row_rect));
        assert!(!saved_drawer_tap.is_empty(), "drawer row tap must emit action for {variant_cmd:?}");

        let variant_menu = h.snap.context_menu(layer_ui::ContextTarget::ToolVariants {
            anchor: layer_ui::DrawerAnchor::Phone { anchor: layer_ui::PhoneDrawerAnchor::Tool(tile_id) },
        }).expect("published tool variant menu");
        let saved_menu_action = collect_menu_actions(&variant_menu).into_iter().find(|a| {
            format!("{a:?}").contains(&format!("{variant_cmd:?}"))
        }).unwrap_or_else(|| panic!("published menu missing {variant_cmd:?}"));

        adopt_paint(&mut h);
        let paint_tool_before = h.session.state().layer_tools.tool;
        for action in saved_drawer_tap.into_iter().chain(std::iter::once(saved_menu_action)) {
            h.dispatch_user(action);
        }
        assert_eq!(
            h.session.state().layer_tools.tool, paint_tool_before,
            "saved {variant_cmd:?} drawer/menu tap from Photo must not switch tool in Paint"
        );
        assert_eq!(h.notice_text(), None);
    }

    {
        let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Photographer);
        let fill_id = h.snap.phone_bar.as_ref().unwrap().tiles.iter().find_map(|t| {
            matches!(t.kind, layer_ui::PhoneTileKind::Control(layer_ui::ToolbarControl::ToolSlot { slot: layer_ui::ToolSlotId::Fill })).then_some(t.id)
        }).expect("Fill slot tile");
        let grid_rev_before = h.snap.controls.surface_revision(ControlSurface::PhoneGrid).unwrap();
        let fill_pos = ReproHarness::center(h.phone_part_rect(PhonePart::Tile(fill_id)).expect("Fill tile rect"));
        let saved_fill_tap = h.tap_touch(fill_pos);
        assert!(!saved_fill_tap.is_empty());

        h.apply_user([UiAction::Invoke { command: CommandId::LassoFill }]);
        h.apply_user([UiAction::Invoke { command: CommandId::Pen }]);
        let grid_rev_after = h.snap.controls.surface_revision(ControlSurface::PhoneGrid).unwrap();
        assert_ne!(grid_rev_after, grid_rev_before, "changing slot variant from Fill to LassoFill must bump PhoneGrid offer revision");
        let tool_before = h.session.state().layer_tools.tool;
        for action in saved_fill_tap {
            h.dispatch_user(action);
        }
        assert_eq!(
            h.session.state().layer_tools.tool, tool_before,
            "saved tap on tile drawn as Fill must not select LassoFill"
        );
        assert_eq!(h.notice_text(), None);
    }
}

#[test]
fn review11_f5_pending_workspace_switch_drops_hits_without_panic() {
    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Painter);
    h.configure_phone_workspaces("sketch");
    h.host.set_reduced_motion(false);
    h.now += MS;
    let _ = h.host.build_scene(h.viewport, h.scale, Some(false), h.now);

    let first_tile = h.snap.phone_bar.as_ref().unwrap().tiles.iter()
        .find(|t| t.enabled && matches!(t.kind, layer_ui::PhoneTileKind::Control(_)))
        .expect("enabled tile on Sketch").id;
    let first_tile_rect = h.phone_part_rect(PhonePart::Tile(first_tile)).expect("Sketch tile rect");
    let grid = layer_ui_kit::bounds_to_rect(h.phone_layout().grid);
    let swipe_y = grid.y + grid.height * 0.5;
    let start_x = grid.x + grid.width * 0.8;

    let mut switch_actions = Vec::new();
    switch_actions.extend(h.touch(30, PointerPhase::Down, [start_x, swipe_y], 10).into_ui_actions());
    for step in 1..=7 {
        switch_actions.extend(h.touch(30, PointerPhase::Move, [start_x - 20.0 * step as f32, swipe_y], 10).into_ui_actions());
    }
    switch_actions.extend(h.touch(30, PointerPhase::Up, [start_x - 140.0, swipe_y], 10).into_ui_actions());
    assert!(
        switch_actions.iter().any(|a| matches!(a, UiAction::Phone { action: layer_ui::PhoneAction::BeginWorkspaceSwitch { .. } })),
        "grid swipe must trigger BeginWorkspaceSwitch: {switch_actions:?}"
    );
    for a in switch_actions {
        h.dispatch_user(a);
    }
    assert!(h.session.state().phone.pending_workspace_switch.is_some());
    h.publish();

    h.now += 900 * MS;
    let _ = h.host.build_scene(h.viewport, h.scale, Some(false), h.now);
    let remaining_tile_hits = h.host.latest_layout().hits.iter().filter(|(_, hit)| {
        matches!(h.host.latest_layout().parts.phone(**hit), Some(PhonePart::Tile(_)))
    }).count();
    assert_eq!(remaining_tile_hits, 0, "revoked PhoneGrid offers during pending switch must emit zero enabled tile hits");
    let tap = h.tap_touch(ReproHarness::center(first_tile_rect));
    assert!(tap.is_empty(), "tapping outgoing tile position during pending switch must emit nothing and never panic");
}

#[test]
fn review11_f7_contact_payloads_rejected_in_wrap_activate_and_dispatch_user_action() {
    let assert_refused = |session: &mut UiSession<DummyRenderer>, action: UiAction, label: &str| {
        #[cfg(debug_assertions)]
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session.dispatch_user_action(action))).is_err(), "{label}: must debug_assert");
        #[cfg(not(debug_assertions))]
        assert!(session.dispatch_user_action(action).is_err(), "{label}: must Err");
    };

    let mut fx = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    fx.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }]);
    let layer = fx.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Property { layer, control, .. } if control.key == "sigma" => Some(*layer),
        _ => None,
    }).expect("sigma layer");
    let sigma_val = |v: f64| UiAction::Effect { action: EffectAction::Number { layer, key: "sigma".into(), operation: NumericOperation::Value { value: v } } };
    let snap0 = fx.snap.clone();
    let sigma_ref = snap0.controls.find_action(ControlSurface::SettingsBar, &sigma_val(0.0)).expect("sigma ref");
    let (c1, c2) = (cid(40, 1), cid(40, 2));
    fx.dispatch_user(ControlInput::down(sigma_ref, c1, snap0.phone_turn_generation, sigma_val(2.0)));
    fx.dispatch_user(ControlInput::cancel(c1));
    fx.dispatch_user(ControlInput::down(sigma_ref, c2, snap0.phone_turn_generation, sigma_val(4.0)));
    fx.dispatch_user(ControlInput::moved(c2, sigma_val(14.0)));
    fx.session.frame(100 * MS, 100 * MS).unwrap();
    assert!((trial_sigma(&fx.session) - 14.0).abs() < 0.05);

    let forged_cancel = UiAction::Effect {
        action: EffectAction::Gesture { phase: ContactPhase::Cancel, action: Box::new(EffectAction::Number { layer, key: "sigma".into(), operation: NumericOperation::Value { value: 2.0 } }) },
    };
    assert_eq!(snap0.controls.wrap_action(ControlSurface::SettingsBar, forged_cancel.clone()), None);
    assert_eq!(fx.session.dispatch_user_action(ControlInput::activate(sigma_ref, forged_cancel.clone())).unwrap().regions, 0);
    assert_refused(&mut fx.session, forged_cancel, "bare Effect::Gesture Cancel");
    fx.session.frame(120 * MS, 120 * MS).unwrap();
    assert!((trial_sigma(&fx.session) - 14.0).abs() < 0.05);
    fx.dispatch_user(ControlInput::moved(c2, sigma_val(9.0)));
    fx.session.frame(140 * MS, 140 * MS).unwrap();
    assert!((trial_sigma(&fx.session) - 9.0).abs() < 0.05);

    let mut sz = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    let size_ref = sz.snap.controls.resolve_phone_slider(0).expect("Size slider").edit;
    let live = cid(41, 1);
    let size_action = |phase, v| UiAction::ToolSettingContact { id: "size".into(), phase, value: Some(v), gesture_id: 0 };
    sz.dispatch_user(ControlInput::down(size_ref, live, sz.snap.phone_turn_generation, size_action(ContactPhase::Down, 20.0)));
    sz.dispatch_user(ControlInput::moved(live, size_action(ContactPhase::Move, 20.0)));
    assert!((sz.session.state().brush.diameter - 20.0).abs() < 0.1);

    let forged_up = size_action(ContactPhase::Up, 77.0);
    assert_eq!(sz.snap.controls.wrap_action(ControlSurface::PhoneRails, forged_up.clone()), None);
    assert_eq!(sz.session.dispatch_user_action(ControlInput::activate(size_ref, forged_up.clone())).unwrap().regions, 0);
    assert_refused(&mut sz.session, forged_up, "bare zero-ID Size Up(77)");
    assert!((sz.session.state().brush.diameter - 20.0).abs() < 0.1);
    assert_refused(&mut sz.session, UiAction::ActivateTile { panel: layer_ui::Panel::Toolbar, tile: 1 }, "bare ActivateTile");
    assert_refused(&mut sz.session, UiAction::ActivateHeaderItem { id: 8 }, "bare ActivateHeaderItem");
    assert_refused(&mut sz.session, UiAction::Phone { action: layer_ui::PhoneAction::ActivateTile { id: 1 } }, "bare Phone::ActivateTile");
}

fn read_levels_gamma(session: &UiSession<DummyRenderer>) -> f32 {
    session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Levels(model) => Some(model.gamma.value),
        _ => None,
    }).expect("levels model")
}

#[test]
fn review11b_stale_levels_drag_and_replacement_no_panic() {
    for (platform, viewport, src) in [
        (Platform::Android, [390.0, 844.0], PointerSource::Touch { id: 61 }),
        (Platform::Gtk, [1440.0, 900.0], PointerSource::Mouse { button: ctk::MouseButton::Primary }),
    ] {
        let mut h = ReproHarness::new(platform, viewport, WorkspacePreset::Illustrator);
        h.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } }]);
        h.present(81);
        let plot_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            matches!(h.host.latest_layout().parts.panel(*hit), Some((_, PanelPart::LevelsPlot { .. }))).then_some(*r)
        }).expect("levels plot hit");
        let start = ReproHarness::center(plot_rect);
        h.discard_active_trial();
        h.session.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } }).unwrap();
        h.publish();
        h.submit_unpresented(82);
        for a in h.drag_scene(src, start, [start[0] - 83.5, start[1]], 81) { h.dispatch_user(a); }
        h.now += 30 * MS;
        h.session.frame(h.now, h.now).unwrap();
        assert!((read_levels_gamma(&h.session) - 1.0).abs() < POLICY_EPS_MED, "{platform:?}: stale Levels drag must keep gamma 1.0");
    }

    for replacement in ["gaussian_blur", "threshold"] {
        let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
        h.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } }]);
        h.present(81);
        let start = ReproHarness::center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            matches!(h.host.latest_layout().parts.panel(*hit), Some((_, PanelPart::LevelsPlot { .. }))).then_some(*r)
        }).expect("levels plot hit"));
        h.discard_active_trial();
        h.session.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: replacement.into() } }).unwrap();
        h.publish();
        h.submit_unpresented(82);
        let before = OwnerOutcome::capture(&h.session);
        for a in h.send_scene(PointerSource::Touch { id: 62 }, PointerPhase::Down, start, 81, 2) { h.dispatch_user(a); }
        assert_eq!(OwnerOutcome::capture(&h.session), before, "scene 81 Levels Down must not mutate {replacement}");
    }
}

#[test]
fn review11b_phone_filter_footer_stale_scene_does_not_end_trial2() {
    use layer_ui_kit::components::header::phone_menu::PhoneMenuPart;
    for target_idx in [0usize, 1usize] {
        let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
        h.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }, UiAction::Phone { action: layer_ui::PhoneAction::Menu }]);
        h.present(81);
        let footer_rects: Vec<_> = h.host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            matches!(h.host.latest_layout().parts.phone_menu(*hit), Some(PhoneMenuPart::FooterAction(_))).then_some(*r)
        }).collect();
        let tap_pos = ReproHarness::center(footer_rects[target_idx]);
        h.discard_active_trial();
        h.session.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "threshold".into() } }).unwrap();
        if !h.session.state().phone.menu { h.session.dispatch(UiAction::Phone { action: layer_ui::PhoneAction::Menu }).unwrap(); }
        h.publish();
        h.submit_unpresented(82);
        let undo_before = h.session.engine().undo_len();
        for a in h.tap_scene(PointerSource::Touch { id: 63 }, tap_pos, 81) { h.dispatch_user(a); }
        assert_eq!(h.session.state().settings_bar.as_ref().and_then(|b| b.key.as_deref()), Some("filter/threshold"));
        assert_eq!(h.session.engine().undo_len(), undo_before);
    }
}

#[test]
fn review11b_gtk_header_item_stale_tap_and_presented_scene_after_adoption() {
    use crate::header::HeaderPart;
    use layer_ui::{HeaderItem, HeaderZone, ToolbarControl};
    let mut h = ReproHarness::new(Platform::Gtk, [1400.0, 900.0], WorkspacePreset::Illustrator);
    let base_ws = h.session.state().workspace.clone();
    let (mut ws1, mut ws2) = (base_ws.clone(), base_ws);
    ws1.layout.header.add(HeaderZone::Right, None, &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } }]).unwrap();
    ws2.layout.header.add(HeaderZone::Right, None, &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Crop } }]).unwrap();
    let added_id = ws1.layout.header.zones[HeaderZone::Right.index()].last().unwrap().id;
    assert_eq!(ws2.layout.header.zones[HeaderZone::Right.index()].last().unwrap().id, added_id);

    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws1.clone()) }).unwrap();
    h.publish();
    h.settle();
    h.present(81);
    let pt = ReproHarness::center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.header(*hit), Some(HeaderPart::Item { id, .. }) if id == added_id).then_some(*r)
    }).expect("header item hit"));
    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let saved_tap = h.tap_scene(mouse, pt, 81);
    assert!(!saved_tap.is_empty());

    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws2.clone()) }).unwrap();
    h.publish();
    h.submit_unpresented(82);
    for a in saved_tap { h.dispatch_user(a); }
    assert!(!h.cropping(), "delivering saved header Fill tap after adoption must not open Crop");
    for a in h.tap_scene(mouse, pt, 81) { h.dispatch_user(a); }
    assert!(!h.cropping(), "tapping still-presented scene 81 header Fill after adoption must not open Crop");
}

#[test]
fn review11c_1_stale_double_click_tile_and_header_after_adoption() {
    use crate::header::HeaderPart;
    use layer_ui::{HeaderItem, HeaderZone, ToolbarControl};

    for (platform, viewport, src) in [
        (Platform::Gtk, [1440.0, 900.0], PointerSource::Mouse { button: ctk::MouseButton::Primary }),
        (Platform::Android, [1280.0, 900.0], PointerSource::Touch { id: 81 }),
    ] {
        let mut h = ReproHarness::new(platform, viewport, WorkspacePreset::Illustrator);
        h.present(81);
        let hand_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::ToolbarTile { control: ToolbarControl::Command { command: CommandId::Hand }, .. }).then_some(*r)
            }).flatten()
        }).expect("Paint Hand tile hit");
        let pt = ReproHarness::center(hand_rect);

        let photo = WorkspacePreset::Photographer.layout(platform);
        let capture = WorkspaceCapture::from_template(&photo).unwrap();
        h.session.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = h.session.finish_workspace_startup();
        h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
        h.publish();
        h.submit_unpresented(82);

        let zoom_before = h.session.state().camera.zoom;
        let tool_before = h.session.state().layer_tools.tool;
        for a in h.tap_scene(src, pt, 81) { h.dispatch_user(a); }
        h.now += 90 * MS;
        for a in h.tap_scene(src, pt, 81) { h.dispatch_user(a); }

        assert_eq!(h.session.state().layer_tools.tool, tool_before, "{platform:?}: stale double-click on Paint Hand tile must not select Hand in Photo");
        assert!(
            (h.session.state().camera.zoom - zoom_before).abs() < POLICY_EPS_MED,
            "{platform:?}: stale double-click on Paint Hand tile must not fit canvas ({zoom_before} -> {})",
            h.session.state().camera.zoom,
        );
    }

    let mut h = ReproHarness::new(Platform::Gtk, [1400.0, 900.0], WorkspacePreset::Illustrator);
    let base_ws = h.session.state().workspace.clone();
    let (mut ws1, mut ws2) = (base_ws.clone(), base_ws);
    ws1.layout.header.add(HeaderZone::Right, None, &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Hand } }]).unwrap();
    ws2.layout.header.add(HeaderZone::Right, None, &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Crop } }]).unwrap();
    let added_id = ws1.layout.header.zones[HeaderZone::Right.index()].last().unwrap().id;
    assert_eq!(ws2.layout.header.zones[HeaderZone::Right.index()].last().unwrap().id, added_id);

    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws1.clone()) }).unwrap();
    h.publish();
    h.settle();
    h.present(81);
    let pt = ReproHarness::center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.header(*hit), Some(HeaderPart::Item { id, .. }) if id == added_id).then_some(*r)
    }).expect("header Hand item hit"));

    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws2.clone()) }).unwrap();
    h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
    h.publish();
    h.submit_unpresented(82);

    let zoom_before = h.session.state().camera.zoom;
    let tool_before = h.session.state().layer_tools.tool;
    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    for a in h.tap_scene(mouse, pt, 81) { h.dispatch_user(a); }
    h.now += 90 * MS;
    for a in h.tap_scene(mouse, pt, 81) { h.dispatch_user(a); }

    assert!(!h.cropping(), "stale header Hand double-click after Crop replacement must not open Crop");
    assert_eq!(h.session.state().layer_tools.tool, tool_before, "stale header Hand double-click must not select Hand");
    assert!(
        (h.session.state().camera.zoom - zoom_before).abs() < POLICY_EPS_MED,
        "stale header Hand double-click must not fit canvas ({zoom_before} -> {})",
        h.session.state().camera.zoom,
    );
}

#[test]
fn review11c_2_dispatch_user_action_refuses_phone_tool_and_menu_activate_bypass() {
    let assert_refused = |session: &mut UiSession<DummyRenderer>, action: UiAction, label: &str| {
        #[cfg(debug_assertions)]
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session.dispatch_user_action(action))).is_err(), "{label}: must debug_assert");
        #[cfg(not(debug_assertions))]
        assert!(session.dispatch_user_action(action).is_err(), "{label}: must Err");
    };

    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    h.configure_phone_workspaces("paint");
    h.adopt_phone_photo(true);
    assert_refused(&mut h.session, UiAction::Phone { action: layer_ui::PhoneAction::Tool { tile: 5 } }, "bare PhoneAction::Tool { tile: 5 }");
    assert!(!h.cropping(), "bare PhoneAction::Tool must never open Crop");

    let mut fx = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    fx.apply_user([
        UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } },
        UiAction::Phone { action: layer_ui::PhoneAction::Menu },
    ]);
    let layer = fx.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Property { layer, control, .. } if control.key == "sigma" => Some(*layer),
        _ => None,
    }).expect("sigma layer");
    let sigma_val = |v: f64| UiAction::Effect { action: EffectAction::Number { layer, key: "sigma".into(), operation: NumericOperation::Value { value: v } } };
    let sigma_ref = fx.snap.controls.find_action(ControlSurface::SettingsBar, &sigma_val(0.0)).expect("sigma ref");
    let (c1, c2) = (cid(80, 1), cid(80, 2));
    fx.dispatch_user(ControlInput::down(sigma_ref, c1, fx.snap.phone_turn_generation, sigma_val(2.0)));
    fx.dispatch_user(ControlInput::cancel(c1));
    fx.dispatch_user(ControlInput::down(sigma_ref, c2, fx.snap.phone_turn_generation, sigma_val(4.0)));
    fx.dispatch_user(ControlInput::moved(c2, sigma_val(14.0)));
    fx.session.frame(100 * MS, 100 * MS).unwrap();
    assert!((trial_sigma(&fx.session) - 14.0).abs() < 0.05);

    let route = fx.session.state().phone.menu_navigation.current();
    let wrapped_cancel = UiAction::Phone {
        action: layer_ui::PhoneAction::MenuActivate {
            route: route.clone(),
            action: Box::new(UiAction::Effect {
                action: EffectAction::Gesture { phase: ContactPhase::Cancel, action: Box::new(EffectAction::Number { layer, key: "sigma".into(), operation: NumericOperation::Value { value: 2.0 } }) },
            }),
        },
    };
    assert_refused(&mut fx.session, wrapped_cancel, "MenuActivate wrapping Effect::Gesture Cancel");
    fx.session.frame(120 * MS, 120 * MS).unwrap();
    assert!((trial_sigma(&fx.session) - 14.0).abs() < 0.05, "MenuActivate Cancel must not revert live sigma 14");
    fx.dispatch_user(ControlInput::moved(c2, sigma_val(9.0)));
    fx.session.frame(140 * MS, 140 * MS).unwrap();
    assert!((trial_sigma(&fx.session) - 9.0).abs() < 0.05, "contact 2 Move(9) must succeed");

    let mut sz = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    sz.apply_user([UiAction::Phone { action: layer_ui::PhoneAction::Menu }]);
    let size_ref = sz.snap.controls.resolve_phone_slider(0).expect("Size slider").edit;
    let live = cid(81, 1);
    let size_action = |phase, v| UiAction::ToolSettingContact { id: "size".into(), phase, value: Some(v), gesture_id: 0 };
    sz.dispatch_user(ControlInput::down(size_ref, live, sz.snap.phone_turn_generation, size_action(ContactPhase::Down, 20.0)));
    sz.dispatch_user(ControlInput::moved(live, size_action(ContactPhase::Move, 20.0)));
    assert!((sz.session.state().brush.diameter - 20.0).abs() < 0.1);
    let wrapped_size_up = UiAction::Phone {
        action: layer_ui::PhoneAction::MenuActivate {
            route: sz.session.state().phone.menu_navigation.current(),
            action: Box::new(size_action(ContactPhase::Up, 77.0)),
        },
    };
    assert_refused(&mut sz.session, wrapped_size_up, "MenuActivate wrapping zero-ID Size Up(77)");
    assert!((sz.session.state().brush.diameter - 20.0).abs() < 0.1, "MenuActivate Size Up(77) must not overwrite live Size 20");
}

#[test]
fn review11c_3_untagged_down_resolves_against_presented_scene() {
    use crate::header::HeaderPart;
    use layer_ui::{HeaderItem, HeaderZone, ToolbarControl};

    let mut h = ReproHarness::new(Platform::Gtk, [1400.0, 900.0], WorkspacePreset::Illustrator);
    let base_ws = h.session.state().workspace.clone();
    let (mut ws1, mut ws2) = (base_ws.clone(), base_ws);
    ws1.layout.header.add(HeaderZone::Right, None, &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } }]).unwrap();
    ws2.layout.header.add(HeaderZone::Right, None, &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Crop } }]).unwrap();
    let added_id = ws1.layout.header.zones[HeaderZone::Right.index()].last().unwrap().id;
    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws1.clone()) }).unwrap();
    h.publish();
    h.settle();
    h.present(81);
    let pt = ReproHarness::center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.header(*hit), Some(HeaderPart::Item { id, .. }) if id == added_id).then_some(*r)
    }).expect("header Fill hit"));

    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws2.clone()) }).unwrap();
    h.publish();
    h.submit_unpresented(82);

    let mut acts = Vec::new();
    for (phase, dt) in [(PointerPhase::Down, 2), (PointerPhase::Up, 20)] {
        h.now += dt * MS;
        let ev = PointerEvent::mouse(ctk::MouseButton::Primary, phase, pt, h.viewport, h.now);
        acts.extend(h.host.dispatch_pointer(ev).into_ui_actions());
    }
    for a in acts { h.dispatch_user(a); }
    assert!(!h.cropping(), "untagged dispatch_pointer (scene 0) with 81 presented and 82 unpresented must not open Crop");

    let mut lv = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    lv.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } }]);
    lv.present(81);
    let start = ReproHarness::center(lv.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(lv.host.latest_layout().parts.panel(*hit), Some((_, PanelPart::LevelsPlot { .. }))).then_some(*r)
    }).expect("levels plot hit"));
    lv.discard_active_trial();
    lv.session.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } }).unwrap();
    lv.publish();
    lv.submit_unpresented(82);

    let end = [start[0] - 83.5, start[1]];
    let mut lv_acts = Vec::new();
    for (phase, pos, dt) in [(PointerPhase::Down, start, 2), (PointerPhase::Move, end, 16), (PointerPhase::Up, end, 16)] {
        lv.now += dt * MS;
        let ev = PointerEvent::from_source(PointerSource::Touch { id: 83 }, phase, pos, lv.viewport, lv.now).with_device_ns(lv.now);
        lv_acts.extend(lv.host.dispatch_pointer(ev).into_ui_actions());
    }
    for a in lv_acts { lv.dispatch_user(a); }
    lv.now += 30 * MS;
    lv.session.frame(lv.now, lv.now).unwrap();
    let gamma = read_levels_gamma(&lv.session);
    assert!((gamma - 1.0).abs() < POLICY_EPS_MED, "untagged dispatch_pointer (scene 0) Levels drag must leave new trial gamma at 1.0, got {gamma}");
}

#[test]
fn review11e_1_stale_tap_never_pairs_with_replacement_tile_or_header_double_tap() {
    use layer_ui::{LayerCanvasTool, PhoneTileKind, ToolbarControl};

    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Photographer);
    let fill_id = h.snap.phone_bar.as_deref().unwrap().tiles.iter()
        .find_map(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::ToolSlot { slot: layer_ui::ToolSlotId::Fill } | ToolbarControl::Command { command: CommandId::Fill })).then_some(t.id))
        .expect("Fill tile on Photo phone grid");
    h.present(81);
    let pt = ReproHarness::center(h.phone_part_rect(PhonePart::Tile(fill_id)).expect("Fill tile hit"));

    let mut ws_hand = h.session.state().workspace.clone();
    let grid = ws_hand.layout.phone_grid.as_mut().expect("phone grid");
    let slot = grid.tiles.iter_mut().find(|t| t.id == fill_id).expect("tile slot");
    slot.kind = PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Hand });
    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws_hand) }).unwrap();
    h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
    h.publish();
    h.submit_unpresented(82);

    for a in h.tap_scene(PointerSource::Touch { id: 1 }, pt, 81) { h.dispatch_user(a); }
    h.host.ack_scene_presented(82);
    h.now += 62 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 2 }, pt, 82) { h.dispatch_user(a); }

    assert_eq!(h.session.state().layer_tools.tool, LayerCanvasTool::Hand, "single tap on replacement Hand tile must select Hand");
    assert!(
        (h.session.state().camera.zoom - 3.1).abs() < POLICY_EPS_MED,
        "rejected Fill tile tap must not pair with replacement Hand tap as double tap (zoom 3.1 -> {})",
        h.session.state().camera.zoom,
    );
    h.now += 62 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 3 }, pt, 82) { h.dispatch_user(a); }
    h.now += 62 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 4 }, pt, 82) { h.dispatch_user(a); }
    assert!(h.session.state().camera.zoom < 1.0, "fresh double tap on Hand tile must still fit canvas, got {}", h.session.state().camera.zoom);
}

#[test]
fn review11e_1b_stale_click_never_pairs_with_replacement_header_double_click() {
    use crate::header::HeaderPart;
    use layer_ui::{HeaderItem, HeaderZone, LayerCanvasTool, ToolbarControl};

    let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
    let base_ws = h.session.state().workspace.clone();
    let (mut ws1, mut ws2) = (base_ws.clone(), base_ws);
    ws1.layout.header.add(HeaderZone::Right, None, &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } }]).unwrap();
    ws2.layout.header.add(HeaderZone::Right, None, &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Hand } }]).unwrap();
    let added_id = ws1.layout.header.zones[HeaderZone::Right.index()].last().unwrap().id;
    assert_eq!(ws2.layout.header.zones[HeaderZone::Right.index()].last().unwrap().id, added_id);

    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws1.clone()) }).unwrap();
    h.publish();
    h.settle();
    h.present(81);
    let pt = ReproHarness::center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.header(*hit), Some(HeaderPart::Item { id, .. }) if id == added_id).then_some(*r)
    }).expect("header Fill item hit"));

    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws2.clone()) }).unwrap();
    h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
    h.publish();
    h.submit_unpresented(82);

    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    for a in h.tap_scene(mouse, pt, 81) { h.dispatch_user(a); }
    h.host.ack_scene_presented(82);
    h.now += 78 * MS;
    for a in h.tap_scene(mouse, pt, 82) { h.dispatch_user(a); }

    assert_eq!(h.session.state().layer_tools.tool, LayerCanvasTool::Hand, "single click on replacement header Hand must select Hand");
    assert!(
        (h.session.state().camera.zoom - 3.1).abs() < POLICY_EPS_MED,
        "rejected header Fill click must not pair with replacement Hand click as double click (zoom 3.1 -> {})",
        h.session.state().camera.zoom,
    );
    h.now += 78 * MS;
    for a in h.tap_scene(mouse, pt, 82) { h.dispatch_user(a); }
    h.now += 78 * MS;
    for a in h.tap_scene(mouse, pt, 82) { h.dispatch_user(a); }
    assert!(h.session.state().camera.zoom < 1.0, "fresh header Hand double click must still fit canvas, got {}", h.session.state().camera.zoom);

    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws1.clone()) }).unwrap();
    h.publish();
    h.settle();
    h.present(83);
    for a in h.tap_scene(mouse, pt, 83) { h.dispatch_user(a); }
    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws2.clone()) }).unwrap();
    h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
    h.publish();
    h.settle();
    h.present(84);
    h.now += 78 * MS;
    for a in h.tap_scene(mouse, pt, 84) { h.dispatch_user(a); }
    assert_eq!(h.session.state().layer_tools.tool, LayerCanvasTool::Hand, "single click after admitted Fill replacement must select Hand");
    assert!(
        (h.session.state().camera.zoom - 3.1).abs() < POLICY_EPS_MED,
        "admitted header Fill click must not pair with replacement Hand click (zoom 3.1 -> {})",
        h.session.state().camera.zoom,
    );
}

#[test]
fn review11e_2_stale_tap_never_pairs_with_reopened_curves_trial_double_tap() {
    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    let set_midpoint = |h: &mut ReproHarness| -> (u64, String) {
        h.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "curves".into() } }]);
        let (layer, key) = h.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
            ToolOption::Property { layer, control, .. } if control.curve.is_some() => Some((*layer, control.key.clone())),
            _ => None,
        }).expect("curves rgb property");
        h.session.dispatch(UiAction::Effect {
            action: EffectAction::Set { layer, key: key.clone(), value: layer_core::EffectValue::Curve(vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]) },
        }).unwrap();
        h.publish();
        h.settle();
        (layer, key)
    };
    let curve_points = |h: &ReproHarness, key: &str| -> Vec<[f32; 2]> {
        h.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
            ToolOption::Property { control, .. } if control.key == key => match &control.value {
                layer_core::EffectValue::Curve(pts) => Some(pts.clone()),
                _ => None,
            },
            _ => None,
        }).expect("curve points")
    };

    let (_, _) = set_midpoint(&mut h);
    h.present(81);
    let plot_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.panel(*hit), Some((_, PanelPart::CurvePlot { .. }))).then_some(*r)
    }).expect("curves plot hit");
    let center = ReproHarness::center(plot_rect);
    let off = [center[0] + 12.0, center[1]];

    h.discard_active_trial();
    let (_, key_b) = set_midpoint(&mut h);
    h.submit_unpresented(82);

    for a in h.tap_scene(PointerSource::Touch { id: 1 }, off, 81) { h.dispatch_user(a); }
    h.host.ack_scene_presented(82);
    h.now += 180 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 2 }, center, 82) { h.dispatch_user(a); }
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();

    let after = curve_points(&h, &key_b);
    assert_eq!(after.len(), 3, "rejected tap on old Curves trial must not pair with reopened trial tap to delete midpoint: {after:?}");
    h.now += 350 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 3 }, center, 82) { h.dispatch_user(a); }
    h.now += 200 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 4 }, off, 82) { h.dispatch_user(a); }
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();
    assert_eq!(curve_points(&h, &key_b).len(), 2, "fresh double tap on reopened Curves trial must still delete midpoint");
}

#[test]
fn review11e_3_stale_tap_never_pairs_with_reopened_gaussian_blur_double_tap() {
    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    h.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }]);
    h.present(81);
    let bar_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            h.host.latest_layout().parts.panel(*hit),
            Some((_, PanelPart::Slider { id: crate::SliderId::LayerProperty { key, .. }, .. })) if key == "sigma"
        ).then_some(*r)
    }).expect("gaussian blur sigma slider bar hit");
    let pt = [bar_rect.x + 8.0, bar_rect.y + bar_rect.height * 0.5];

    h.discard_active_trial();
    h.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }]);
    let layer_b = h.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Property { layer, control, .. } if control.key == "sigma" => Some(*layer),
        _ => None,
    }).expect("trial B sigma layer");
    h.session.dispatch(UiAction::Effect {
        action: EffectAction::Set { layer: layer_b, key: "sigma".into(), value: layer_core::EffectValue::Number(7.0) },
    }).unwrap();
    h.publish();
    h.settle();
    h.submit_unpresented(82);

    for a in h.tap_scene(PointerSource::Touch { id: 1 }, pt, 81) { h.dispatch_user(a); }
    h.host.ack_scene_presented(82);
    h.now += 180 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 2 }, pt, 82) { h.dispatch_user(a); }
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();

    let sigma = trial_sigma(&h.session);
    assert!(sigma < 2.0, "rejected tap on old Gaussian Blur trial must not reset reopened sigma 7 to 20; single tap must set ~0.2, got {sigma}");
    h.now += 200 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 3 }, pt, 82) { h.dispatch_user(a); }
    h.now += 200 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 4 }, pt, 82) { h.dispatch_user(a); }
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();
    assert!((trial_sigma(&h.session) - 20.0).abs() < 0.1, "fresh double tap on reopened Gaussian Blur sigma must still reset to 20, got {}", trial_sigma(&h.session));
}

#[test]
fn review11e_4_stale_tap_never_pairs_with_reopened_brush_settings_label_or_curve() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui_kit::components::form::FormTarget;
    let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
    h.apply_user([
        UiAction::SelectBrush { id: 2 },
        UiAction::BrushSettings { action: BrushSettingsAction::Open },
    ]);
    h.present(81);
    let label_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            h.host.latest_layout().parts.form_part(*hit),
            Some(form) if form.item == DialogItem::Brush(BrushItem::Setting("size")) && form.target == FormTarget::Label
        ).then_some(*r)
    }).expect("Brush Settings Size label hit");
    let pt = ReproHarness::center(label_rect);

    h.apply_user([
        UiAction::BrushSettings { action: BrushSettingsAction::Close },
        UiAction::SelectBrush { id: 3 },
    ]);
    h.session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 71.0 }).unwrap();
    h.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Open }]);
    let before = h.session.state().brush.diameter;
    assert!((before - 71.0).abs() < 0.5, "expected preset 3 size 71, got {before}");
    h.submit_unpresented(82);

    for a in h.tap_scene(PointerSource::Touch { id: 1 }, pt, 81) { h.dispatch_user(a); }
    h.host.ack_scene_presented(82);
    h.now += 180 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 2 }, pt, 82) { h.dispatch_user(a); }

    let after = h.session.state().brush.diameter;
    assert!((after - 71.0).abs() < 0.5, "rejected tap on closed preset 2 Size label must not reset preset 3 size 71 -> {after}");
    h.now += 200 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 3 }, pt, 82) { h.dispatch_user(a); }
    h.now += 200 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 4 }, pt, 82) { h.dispatch_user(a); }
    assert!((h.session.state().brush.diameter - 180.0).abs() < 0.5, "fresh double tap on preset 3 Size label must still reset to 180, got {}", h.session.state().brush.diameter);
}

#[test]
fn review11e_4b_stale_tap_never_pairs_with_reopened_brush_settings_pressure_curve() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::PenInput;
    use layer_ui_kit::components::form::FormTarget;

    let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
    let open_pen_curve = |h: &mut ReproHarness, preset: u32| {
        h.apply_user([
            UiAction::SelectBrush { id: preset },
            UiAction::BrushSettings { action: BrushSettingsAction::Open },
            UiAction::BrushSettings { action: BrushSettingsAction::Section { section: layer_ui::BrushSettingsSection::Pen } },
        ]);
        h.session.dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::SetPenCurve { key: PenInput::Pressure.into(), points: vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]] },
        }).unwrap();
        h.publish();
        h.settle();
    };
    open_pen_curve(&mut h, 2);
    h.present(81);
    let plot_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            h.host.latest_layout().parts.form_part(*hit),
            Some(form) if form.item == DialogItem::Brush(BrushItem::Curve(PenInput::Pressure)) && form.target == FormTarget::Surface
        ).then_some(*r)
    }).expect("Brush Settings pressure curve hit");
    let center = ReproHarness::center(plot_rect);
    let off = [center[0] + 12.0, center[1]];

    h.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Close }]);
    open_pen_curve(&mut h, 3);
    h.submit_unpresented(82);

    for a in h.tap_scene(PointerSource::Touch { id: 1 }, off, 81) { h.dispatch_user(a); }
    h.host.ack_scene_presented(82);
    h.now += 180 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 2 }, center, 82) { h.dispatch_user(a); }

    let after = &h.session.state().brush_settings.as_ref().unwrap().pen.active.iter()
        .find(|i| i.input == PenInput::Pressure).unwrap().curve.points;
    assert_eq!(after.len(), 3, "rejected tap on closed preset 2 Pressure curve must not delete preset 3 midpoint: {after:?}");
    h.now += 350 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 3 }, center, 82) { h.dispatch_user(a); }
    h.now += 200 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 4 }, off, 82) { h.dispatch_user(a); }
    let removed = &h.session.state().brush_settings.as_ref().unwrap().pen.active.iter()
        .find(|i| i.input == PenInput::Pressure).unwrap().curve.points;
    assert_eq!(removed.len(), 2, "fresh double tap on preset 3 Pressure curve must still delete midpoint: {removed:?}");

    h.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Close }]);
    open_pen_curve(&mut h, 2);
    h.present(83);
    for a in h.tap_scene(PointerSource::Touch { id: 4 }, center, 83) { h.dispatch_user(a); }
    h.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Close }]);
    open_pen_curve(&mut h, 3);
    h.present(84);
    h.now += 58 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 5 }, center, 84) { h.dispatch_user(a); }
    let same_pt_after = &h.session.state().brush_settings.as_ref().unwrap().pen.active.iter()
        .find(|i| i.input == PenInput::Pressure).unwrap().curve.points;
    assert_eq!(same_pt_after.len(), 3, "admitted tap on preset 2 Pressure curve must not pair with preset 3 tap 80ms later: {same_pt_after:?}");
}

fn publish_queued(h: &mut ReproHarness) -> Arc<UiSnapshot> {
    h.seq += 1;
    let mut snap = snap_from(&mut h.session, Some(&h.snap), h.seq);
    let loc = h.session.localization().clone();
    let label = layer_ui::DocumentTabLabel::new(1, &h.session.state().document_file, &loc);
    let selector = layer_ui::DrawingSelector::new(&[label], 1, &h.session.command(CommandId::NewDocument), &loc);
    Arc::make_mut(&mut snap).phone_menu = h.session.phone_menu()
        .filter(|_| h.session.state().phone.menu)
        .map(|menu| Arc::new(menu.view(&selector, h.platform, &loc)));
    snap
}

fn deliver_and_present(h: &mut ReproHarness, snap: Arc<UiSnapshot>, seq: u64) {
    h.snap = snap;
    h.host.update_snapshot(h.snap.clone(), h.now);
    h.present(seq);
}

#[test]
fn review11e_recheck_1a_session_ahead_gtk_toolbar_hand_tile() {
    use layer_ui::{LayerCanvasTool, ToolbarControl};

    let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
    h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
    h.publish();
    h.settle();
    h.present(81);
    let pt = ReproHarness::center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        h.host.latest_layout().parts.with_panel(*hit, |_, part| {
            matches!(part, PanelPart::ToolbarTile { control: ToolbarControl::Command { command: CommandId::Hand }, .. }).then_some(*r)
        }).flatten()
    }).expect("GTK Illustrator Hand tile hit"));

    h.session.dispatch(UiAction::Invoke { command: CommandId::LassoFill }).unwrap();
    let snap_b = publish_queued(&mut h);

    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let tap1 = h.tap_scene(mouse, pt, 81);
    assert!(!tap1.is_empty());
    for a in tap1 {
        let change = h.session.dispatch_user_action_with_seq(a, 1).unwrap();
        assert!(!change.control_admitted, "stale Tap 1 on scene 81 must be rejected by session");
    }

    deliver_and_present(&mut h, snap_b, 82);
    h.now += 78 * MS;
    for a in h.tap_scene(mouse, pt, 82) { h.dispatch_user(a); }

    assert_eq!(h.session.state().layer_tools.tool, LayerCanvasTool::Hand, "Tap 2 on B must select Hand");
    assert!(
        (h.session.state().camera.zoom - 3.1).abs() < POLICY_EPS_MED,
        "session-rejected Hand tile Tap 1 must not make Tap 2 fit canvas (zoom 3.1 -> {})",
        h.session.state().camera.zoom,
    );

    h.now += 78 * MS;
    for a in h.tap_scene(mouse, pt, 82) { h.dispatch_user(a); }
    h.now += 78 * MS;
    for a in h.tap_scene(mouse, pt, 82) { h.dispatch_user(a); }
    assert!(h.session.state().camera.zoom < 1.0, "fresh double click on B must fit canvas, got {}", h.session.state().camera.zoom);
}

#[test]
fn review11e_recheck_1b_session_ahead_gtk_header_hand_item() {
    use crate::header::HeaderPart;
    use layer_ui::{HeaderItem, HeaderZone, LayerCanvasTool, ToolbarControl};

    let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
    let mut ws = h.session.state().workspace.clone();
    ws.layout.header.add(HeaderZone::Right, None, &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Hand } }]).unwrap();
    let added_id = ws.layout.header.zones[HeaderZone::Right.index()].last().unwrap().id;
    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
    h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
    h.publish();
    h.settle();
    h.present(81);
    let pt = ReproHarness::center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.header(*hit), Some(HeaderPart::Item { id, .. }) if id == added_id).then_some(*r)
    }).expect("header Hand item hit"));

    h.session.dispatch(UiAction::Invoke { command: CommandId::LassoFill }).unwrap();
    let snap_b = publish_queued(&mut h);

    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let tap1 = h.tap_scene(mouse, pt, 81);
    assert!(!tap1.is_empty());
    for a in tap1 {
        let change = h.session.dispatch_user_action_with_seq(a, 1).unwrap();
        assert!(!change.control_admitted, "stale header Hand Tap 1 must be rejected");
    }

    deliver_and_present(&mut h, snap_b, 82);
    h.now += 78 * MS;
    for a in h.tap_scene(mouse, pt, 82) { h.dispatch_user(a); }

    assert_eq!(h.session.state().layer_tools.tool, LayerCanvasTool::Hand, "Tap 2 on header Hand must select Hand");
    assert!(
        (h.session.state().camera.zoom - 3.1).abs() < POLICY_EPS_MED,
        "session-rejected header Hand Tap 1 must not make Tap 2 fit canvas (zoom 3.1 -> {})",
        h.session.state().camera.zoom,
    );

    h.now += 78 * MS;
    for a in h.tap_scene(mouse, pt, 82) { h.dispatch_user(a); }
    h.now += 78 * MS;
    for a in h.tap_scene(mouse, pt, 82) { h.dispatch_user(a); }
    assert!(h.session.state().camera.zoom < 1.0, "fresh double click on header Hand must fit canvas, got {}", h.session.state().camera.zoom);
}

#[test]
fn review11e_recheck_1c_session_ahead_android_phone_hand_tile() {
    use layer_ui::{LayerCanvasTool, PhoneTileKind, ToolbarControl};

    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Photographer);
    let mut ws = h.session.state().workspace.clone();
    let grid = ws.layout.phone_grid.as_mut().expect("phone grid");
    let fill_pos = grid.tiles.iter().position(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::ToolSlot { slot: layer_ui::ToolSlotId::Fill } | ToolbarControl::Command { command: CommandId::Fill }))).expect("Fill tile");
    let hand_id = grid.tiles[(fill_pos + 1) % grid.tiles.len()].id;
    grid.tiles.iter_mut().find(|t| t.id == hand_id).unwrap().kind = PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Hand });
    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
    h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
    h.publish();
    h.settle();
    h.present(81);
    let pt = ReproHarness::center(h.phone_part_rect(PhonePart::Tile(hand_id)).expect("phone Hand tile hit"));

    h.session.dispatch(UiAction::Invoke { command: CommandId::LassoFill }).unwrap();
    let snap_b = publish_queued(&mut h);

    let tap1 = h.tap_scene(PointerSource::Touch { id: 1 }, pt, 81);
    assert!(!tap1.is_empty());
    for a in tap1 {
        let change = h.session.dispatch_user_action_with_seq(a, 1).unwrap();
        assert!(!change.control_admitted, "stale phone Hand Tap 1 must be rejected");
    }

    deliver_and_present(&mut h, snap_b, 82);
    h.now += 62 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 2 }, pt, 82) { h.dispatch_user(a); }

    assert_eq!(h.session.state().layer_tools.tool, LayerCanvasTool::Hand, "Tap 2 on phone Hand must select Hand");
    assert!(
        (h.session.state().camera.zoom - 3.1).abs() < POLICY_EPS_MED,
        "session-rejected phone Hand Tap 1 must not make Tap 2 fit canvas (zoom 3.1 -> {})",
        h.session.state().camera.zoom,
    );

    h.now += 62 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 3 }, pt, 82) { h.dispatch_user(a); }
    h.now += 62 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 4 }, pt, 82) { h.dispatch_user(a); }
    assert!(h.session.state().camera.zoom < 1.0, "fresh double tap on phone Hand must fit canvas, got {}", h.session.state().camera.zoom);
}

#[test]
fn review11e_recheck_1d_admitted_hand_tap_pairs_across_lasso_fill_revision() {
    use crate::header::HeaderPart;
    use layer_ui::{HeaderItem, HeaderZone, PhoneTileKind, ToolbarControl};

    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    {
        let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
        h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
        h.publish();
        h.settle();
        h.present(81);
        let pt = ReproHarness::center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::ToolbarTile { control: ToolbarControl::Command { command: CommandId::Hand }, .. }).then_some(*r)
            }).flatten()
        }).expect("GTK Hand tile hit"));

        for a in h.tap_scene(mouse, pt, 81) {
            assert!(h.session.dispatch_user_action_with_seq(a, 1).unwrap().control_admitted);
        }
        h.session.dispatch(UiAction::Invoke { command: CommandId::LassoFill }).unwrap();
        let snap_b = publish_queued(&mut h);
        deliver_and_present(&mut h, snap_b, 82);
        h.now += 78 * MS;
        for a in h.tap_scene(mouse, pt, 82) { h.dispatch_user(a); }
        assert!(h.session.state().camera.zoom < 1.0, "admitted GTK Hand Tap 1 before LassoFill must still pair and fit canvas, got {}", h.session.state().camera.zoom);
    }

    {
        let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
        let mut ws = h.session.state().workspace.clone();
        ws.layout.header.add(HeaderZone::Right, None, &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Hand } }]).unwrap();
        let added_id = ws.layout.header.zones[HeaderZone::Right.index()].last().unwrap().id;
        h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
        h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
        h.publish();
        h.settle();
        h.present(81);
        let pt = ReproHarness::center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            matches!(h.host.latest_layout().parts.header(*hit), Some(HeaderPart::Item { id, .. }) if id == added_id).then_some(*r)
        }).expect("header Hand hit"));

        for a in h.tap_scene(mouse, pt, 81) {
            assert!(h.session.dispatch_user_action_with_seq(a, 1).unwrap().control_admitted);
        }
        h.session.dispatch(UiAction::Invoke { command: CommandId::LassoFill }).unwrap();
        let snap_b = publish_queued(&mut h);
        deliver_and_present(&mut h, snap_b, 82);
        h.now += 78 * MS;
        for a in h.tap_scene(mouse, pt, 82) { h.dispatch_user(a); }
        assert!(h.session.state().camera.zoom < 1.0, "admitted header Hand Tap 1 before LassoFill must still pair and fit canvas, got {}", h.session.state().camera.zoom);
    }

    {
        let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Photographer);
        let mut ws = h.session.state().workspace.clone();
        let grid = ws.layout.phone_grid.as_mut().expect("phone grid");
        let fill_pos = grid.tiles.iter().position(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::ToolSlot { slot: layer_ui::ToolSlotId::Fill } | ToolbarControl::Command { command: CommandId::Fill }))).expect("Fill tile");
        let hand_id = grid.tiles[(fill_pos + 1) % grid.tiles.len()].id;
        grid.tiles.iter_mut().find(|t| t.id == hand_id).unwrap().kind = PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Hand });
        h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
        h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
        h.publish();
        h.settle();
        h.present(81);
        let pt = ReproHarness::center(h.phone_part_rect(PhonePart::Tile(hand_id)).expect("phone Hand hit"));

        for a in h.tap_scene(PointerSource::Touch { id: 1 }, pt, 81) {
            assert!(h.session.dispatch_user_action_with_seq(a, 1).unwrap().control_admitted);
        }
        h.session.dispatch(UiAction::Invoke { command: CommandId::LassoFill }).unwrap();
        let snap_b = publish_queued(&mut h);
        deliver_and_present(&mut h, snap_b, 82);
        h.now += 62 * MS;
        for a in h.tap_scene(PointerSource::Touch { id: 2 }, pt, 82) { h.dispatch_user(a); }
        assert!(h.session.state().camera.zoom < 1.0, "admitted phone Hand Tap 1 before LassoFill must still pair and fit canvas, got {}", h.session.state().camera.zoom);
    }
}

#[test]
fn review11e_recheck_2a_session_ahead_curves() {
    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    let open_curves = |session: &mut UiSession<DummyRenderer>| -> (u64, String) {
        session.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "curves".into() } }).unwrap();
        let (layer, key) = session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
            ToolOption::Property { layer, control, .. } if control.curve.is_some() => Some((*layer, control.key.clone())),
            _ => None,
        }).expect("curves rgb");
        session.dispatch(UiAction::Effect {
            action: EffectAction::Set { layer, key: key.clone(), value: layer_core::EffectValue::Curve(vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]) },
        }).unwrap();
        (layer, key)
    };
    let curve_len = |s: &UiSession<DummyRenderer>, key: &str| {
        s.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
            ToolOption::Property { control, .. } if control.key == key => match &control.value {
                layer_core::EffectValue::Curve(pts) => Some(pts.len()),
                _ => None,
            },
            _ => None,
        }).expect("curve points")
    };

    let _ = open_curves(&mut h.session);
    h.publish();
    h.settle();
    h.present(81);
    let plot_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.panel(*hit), Some((_, PanelPart::CurvePlot { .. }))).then_some(*r)
    }).expect("curves plot hit");
    let center = ReproHarness::center(plot_rect);
    let off = [center[0] + 12.0, center[1]];

    let discard = h.session.state().settings_bar.as_ref().unwrap().completion.iter().find_map(|item| match &item.option {
        ToolOption::Choice { items, .. } => items.iter().find(|c| matches!(c.action, UiAction::Effect { action: EffectAction::DiscardTrial { .. } })).map(|c| c.action.clone()),
        _ => None,
    }).expect("discard trial");
    h.session.dispatch(discard).unwrap();
    let (_, key_b) = open_curves(&mut h.session);
    let snap_b = publish_queued(&mut h);

    for a in h.tap_scene(PointerSource::Touch { id: 1 }, off, 81) {
        assert!(!h.session.dispatch_user_action_with_seq(a, 1).unwrap().control_admitted);
    }
    deliver_and_present(&mut h, snap_b, 82);
    h.now += 180 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 2 }, center, 82) { h.dispatch_user(a); }
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();
    assert_eq!(curve_len(&h.session, &key_b), 3, "session-ahead Curves Tap 1 must not delete trial 2 midpoint");

    h.now += 350 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 3 }, center, 82) { h.dispatch_user(a); }
    h.now += 200 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 4 }, off, 82) { h.dispatch_user(a); }
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();
    assert_eq!(curve_len(&h.session, &key_b), 2, "fresh double tap on trial 2 Curves must delete midpoint");
}

#[test]
fn review11e_recheck_2b_session_ahead_gaussian_blur() {
    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    h.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }]);
    h.present(81);
    let bar_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            h.host.latest_layout().parts.panel(*hit),
            Some((_, PanelPart::Slider { id: crate::SliderId::LayerProperty { key, .. }, .. })) if key == "sigma"
        ).then_some(*r)
    }).expect("gaussian blur sigma hit");
    let pt = [bar_rect.x + 8.0, bar_rect.y + bar_rect.height * 0.5];

    let discard = h.session.state().settings_bar.as_ref().unwrap().completion.iter().find_map(|item| match &item.option {
        ToolOption::Choice { items, .. } => items.iter().find(|c| matches!(c.action, UiAction::Effect { action: EffectAction::DiscardTrial { .. } })).map(|c| c.action.clone()),
        _ => None,
    }).expect("discard trial");
    h.session.dispatch(discard).unwrap();
    h.session.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }).unwrap();
    let layer_b = h.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Property { layer, control, .. } if control.key == "sigma" => Some(*layer),
        _ => None,
    }).expect("sigma layer");
    h.session.dispatch(UiAction::Effect { action: EffectAction::Set { layer: layer_b, key: "sigma".into(), value: layer_core::EffectValue::Number(7.0) } }).unwrap();
    let snap_b = publish_queued(&mut h);

    let tap1 = h.tap_scene(PointerSource::Touch { id: 1 }, pt, 81);
    assert!(!tap1.is_empty(), "Gaussian Blur Tap 1 must emit contact actions");
    for a in tap1 {
        assert!(!h.session.dispatch_user_action_with_seq(a, 1).unwrap().control_admitted);
    }
    deliver_and_present(&mut h, snap_b, 82);
    h.now += 180 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 2 }, pt, 82) { h.dispatch_user(a); }
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();
    let sigma = trial_sigma(&h.session);
    assert!(sigma < 2.0, "session-ahead Gaussian Blur Tap 1 must not reset sigma 7 to 20; Tap 2 must set ~0.2, got {sigma}");

    h.now += 200 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 3 }, pt, 82) { h.dispatch_user(a); }
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();
    assert!((trial_sigma(&h.session) - 20.0).abs() < 0.1, "Tap 3 on trial 2 Gaussian Blur must reset sigma to 20, got {}", trial_sigma(&h.session));
}

#[test]
fn review11e_recheck_2c_session_ahead_brush_settings_size_label() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui_kit::components::form::FormTarget;

    let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
    h.apply_user([
        UiAction::SelectBrush { id: 2 },
        UiAction::BrushSettings { action: BrushSettingsAction::Open },
    ]);
    h.present(81);
    let label_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            h.host.latest_layout().parts.form_part(*hit),
            Some(form) if form.item == DialogItem::Brush(BrushItem::Setting("size")) && form.target == FormTarget::Label
        ).then_some(*r)
    }).expect("Size label hit");
    let pt = ReproHarness::center(label_rect);

    h.session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    h.session.dispatch(UiAction::SelectBrush { id: 3 }).unwrap();
    h.session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 71.0 }).unwrap();
    h.session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
    let snap_b = publish_queued(&mut h);

    let tap1 = h.tap_scene(PointerSource::Touch { id: 1 }, pt, 81);
    assert!(!tap1.is_empty(), "Size label Tap 1 must emit ControlInput::Tap");
    for a in tap1 {
        assert!(!h.session.dispatch_user_action_with_seq(a, 1).unwrap().control_admitted);
    }
    deliver_and_present(&mut h, snap_b, 82);
    h.now += 180 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 2 }, pt, 82) { h.dispatch_user(a); }
    assert!((h.session.state().brush.diameter - 71.0).abs() < 0.5, "session-ahead preset 2 Size label tap must not reset preset 3 size 71 -> {}", h.session.state().brush.diameter);

    h.now += 200 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 3 }, pt, 82) { h.dispatch_user(a); }
    assert!((h.session.state().brush.diameter - 180.0).abs() < 0.5, "Tap 3 on preset 3 Size label must reset size to 180, got {}", h.session.state().brush.diameter);
}

#[test]
fn review11e_recheck_2d_session_ahead_brush_settings_pressure_curve() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::PenInput;
    use layer_ui_kit::components::form::FormTarget;

    let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
    let open_pen = |session: &mut UiSession<DummyRenderer>, preset: u32| {
        session.dispatch(UiAction::SelectBrush { id: preset }).unwrap();
        session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Section { section: layer_ui::BrushSettingsSection::Pen } }).unwrap();
        session.dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::SetPenCurve { key: PenInput::Pressure.into(), points: vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]] },
        }).unwrap();
    };
    open_pen(&mut h.session, 2);
    h.publish();
    h.settle();
    h.present(81);
    let plot_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            h.host.latest_layout().parts.form_part(*hit),
            Some(form) if form.item == DialogItem::Brush(BrushItem::Curve(PenInput::Pressure)) && form.target == FormTarget::Surface
        ).then_some(*r)
    }).expect("Pressure curve hit");
    let center = ReproHarness::center(plot_rect);
    let off = [center[0] + 12.0, center[1]];

    h.session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
    open_pen(&mut h.session, 3);
    let snap_b = publish_queued(&mut h);

    for a in h.tap_scene(PointerSource::Touch { id: 1 }, off, 81) {
        assert!(!h.session.dispatch_user_action_with_seq(a, 1).unwrap().control_admitted);
    }
    deliver_and_present(&mut h, snap_b, 82);
    h.now += 180 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 2 }, center, 82) { h.dispatch_user(a); }
    let after = h.session.state().brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap().curve.points.len();
    assert_eq!(after, 3, "session-ahead preset 2 Pressure curve Tap 1 must not delete preset 3 midpoint");

    h.now += 200 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 3 }, off, 82) { h.dispatch_user(a); }
    let removed = h.session.state().brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap().curve.points.len();
    assert_eq!(removed, 2, "Tap 3 on preset 3 Pressure curve must delete midpoint");
}

#[test]
fn review11e_valid_double_tap_pairs_across_all_control_families() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::{BubbleAction, BubbleGrab, HeaderItem, HeaderZone, LayerAction, Panel, PenInput, PhoneTileKind, ToolVariant, ToolbarControl};
    use layer_ui_kit::components::form::FormTarget;
    use layer_ui_kit::components::header::phone::PhonePart;

    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
    h.apply_user([UiAction::SetZoom { zoom: 3.1 }]);
    h.present(1);
    let hand_tile = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        h.host.latest_layout().parts.with_panel(*hit, |_, part| {
            matches!(part, PanelPart::ToolbarTile { control: ToolbarControl::Command { command: CommandId::Hand }, .. }).then_some(*r)
        }).flatten()
    }).expect("desktop Hand tile");
    let pt = ReproHarness::center(hand_tile);
    for a in h.tap_scene(mouse, pt, 1) { h.dispatch_user(a); }
    h.now += 80 * MS;
    for a in h.tap_scene(mouse, pt, 1) { h.dispatch_user(a); }
    assert!(h.session.state().camera.zoom < 2.5, "desktop toolbar Hand double-click must fit canvas, got {}", h.session.state().camera.zoom);

    let mut h = ReproHarness::new(Platform::Gtk, [1400.0, 900.0], WorkspacePreset::Illustrator);
    let mut ws = h.session.state().workspace.clone();
    ws.layout.header.add(HeaderZone::Right, None, &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Hand } }]).unwrap();
    let hand_id = ws.layout.header.zones[HeaderZone::Right.index()].last().unwrap().id;
    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
    h.apply_user([UiAction::SetZoom { zoom: 3.1 }]);
    h.present(2);
    let header_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.header(*hit), Some(crate::header::HeaderPart::Item { id, .. }) if id == hand_id).then_some(*r)
    }).expect("header Hand item");
    let pt = ReproHarness::center(header_rect);
    for a in h.tap_scene(mouse, pt, 2) { h.dispatch_user(a); }
    h.now += 80 * MS;
    for a in h.tap_scene(mouse, pt, 2) { h.dispatch_user(a); }
    assert!(h.session.state().camera.zoom < 2.5, "header Hand double-click must fit canvas, got {}", h.session.state().camera.zoom);

    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    let mut ws = h.session.state().workspace.clone();
    let grid = ws.layout.phone_grid.as_mut().expect("phone grid");
    let hand_id = grid.tiles.iter().find_map(|t| matches!(t.kind, PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Hand })).then_some(t.id))
        .unwrap_or_else(|| {
            let slot = grid.tiles.iter_mut().find(|t| matches!(t.kind, PhoneTileKind::Control(_))).expect("control phone tile");
            slot.kind = PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Hand });
            slot.id
        });
    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
    h.apply_user([UiAction::SetZoom { zoom: 3.1 }]);
    h.present(3);
    let pt = ReproHarness::center(h.phone_part_rect(PhonePart::Tile(hand_id)).expect("phone Hand tile"));
    for a in h.tap_scene(PointerSource::Touch { id: 1 }, pt, 3) { h.dispatch_user(a); }
    h.now += 80 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 2 }, pt, 3) { h.dispatch_user(a); }
    assert!(h.session.state().camera.zoom < 2.5, "phone Hand double-tap must fit canvas, got {}", h.session.state().camera.zoom);

    h.apply_user([UiAction::Invoke { command: CommandId::Brush }]);
    let default_size = h.session.state().brush.diameter;
    h.apply_user([UiAction::SetBrushSize { value: 10.0 }]);
    h.present(4);
    let rail_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.phone(*hit), Some(PhonePart::SliderTrack(0))).then_some(*r)
    }).expect("phone size rail");
    let rail_pt = [rail_rect.x + rail_rect.width * 0.5, rail_rect.y + rail_rect.height * 0.8];
    for a in h.tap_scene(PointerSource::Touch { id: 2 }, rail_pt, 4) { h.dispatch_user(a); }
    h.now += 80 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 3 }, rail_pt, 4) { h.dispatch_user(a); }
    h.now += 80 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 4 }, rail_pt, 4) { h.dispatch_user(a); }
    assert!((h.session.state().brush.diameter - default_size).abs() < 1.0, "phone size rail double-tap must reset to default {default_size}, got {}", h.session.state().brush.diameter);

    h.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }]);
    let layer = h.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Property { layer, control, .. } if control.key == "sigma" => Some(*layer),
        _ => None,
    }).expect("sigma layer");
    h.session.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "sigma".into(), value: layer_core::EffectValue::Number(7.0) } }).unwrap();
    h.publish();
    h.present(5);
    let sigma_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            h.host.latest_layout().parts.panel(*hit),
            Some((_, PanelPart::Slider { id: crate::SliderId::LayerProperty { key, .. }, .. })) if key == "sigma"
        ).then_some(*r)
    }).expect("sigma bar slider");
    let sigma_pt = [sigma_rect.x + 8.0, sigma_rect.y + sigma_rect.height * 0.5];
    for a in h.tap_scene(PointerSource::Touch { id: 5 }, sigma_pt, 5) { h.dispatch_user(a); }
    h.now += 80 * MS;
    for a in h.tap_scene(PointerSource::Touch { id: 6 }, sigma_pt, 5) { h.dispatch_user(a); }
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();
    assert!((trial_sigma(&h.session) - 20.0).abs() < 0.1, "bar slider double-tap must reset sigma to 20, got {}", trial_sigma(&h.session));

    let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
    h.apply_user([UiAction::SelectBrush { id: 3 }]);
    let tool_default = h.session.state().brush.diameter;
    h.session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 71.0 }).unwrap();
    h.publish();
    h.present(6);
    let tool_label = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            h.host.latest_layout().parts.panel(*hit),
            Some((Panel::ToolSettings, PanelPart::NumericLabel { id: crate::SliderId::ToolSetting("size"), .. }))
        ).then_some(*r)
    }).expect("Tool Settings Size label");
    let pt = ReproHarness::center(tool_label);
    let t1 = h.tap_scene(mouse, pt, 6);
    assert!(t1.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Tap { .. } })), "Tool Settings silent label Tap 1 must emit ControlInput::Tap");
    for a in t1 { h.dispatch_user(a); }
    h.now += 80 * MS;
    for a in h.tap_scene(mouse, pt, 6) { h.dispatch_user(a); }
    assert!((h.session.state().brush.diameter - tool_default).abs() < 0.5, "Tool Settings Size label double-click must reset to {tool_default}, got {}", h.session.state().brush.diameter);

    h.session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 71.0 }).unwrap();
    h.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Open }]);
    h.present(7);
    let bs_label = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            h.host.latest_layout().parts.form_part(*hit),
            Some(form) if form.item == DialogItem::Brush(BrushItem::Setting("size")) && form.target == FormTarget::Label
        ).then_some(*r)
    }).expect("Brush Settings Size label");
    let pt = ReproHarness::center(bs_label);
    let t1 = h.tap_scene(mouse, pt, 7);
    assert!(t1.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::Tap { .. } })), "Brush Settings silent label Tap 1 must emit ControlInput::Tap");
    for a in t1 { h.dispatch_user(a); }
    h.now += 80 * MS;
    for a in h.tap_scene(mouse, pt, 7) { h.dispatch_user(a); }
    assert!((h.session.state().brush.diameter - tool_default).abs() < 0.5, "Brush Settings Size label double-click must reset to {tool_default}, got {}", h.session.state().brush.diameter);

    h.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Section { section: layer_ui::BrushSettingsSection::Pen } }]);
    h.session.dispatch(UiAction::BrushSettings {
        action: BrushSettingsAction::SetPenCurve { key: PenInput::Pressure.into(), points: vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]] },
    }).unwrap();
    h.publish();
    h.settle();
    h.present(8);
    let bs_curve = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            h.host.latest_layout().parts.form_part(*hit),
            Some(form) if form.item == DialogItem::Brush(BrushItem::Curve(PenInput::Pressure)) && form.target == FormTarget::Surface
        ).then_some(*r)
    }).expect("Brush Settings Pressure curve");
    let pt = ReproHarness::center(bs_curve);
    for a in h.tap_scene(mouse, pt, 8) { h.dispatch_user(a); }
    h.now += 80 * MS;
    for a in h.tap_scene(mouse, pt, 8) { h.dispatch_user(a); }
    let bs_pts = h.session.state().brush_settings.as_ref().unwrap().pen.active.iter().find(|i| i.input == PenInput::Pressure).unwrap().curve.points.len();
    assert_eq!(bs_pts, 2, "Brush Settings Pressure curve double-click must remove midpoint");
    h.apply_user([UiAction::BrushSettings { action: BrushSettingsAction::Close }]);

    h.apply_user([UiAction::Effect { action: EffectAction::Insert { effect: "paper".into() } }]);
    let paper_layer = h.snap.document.layer_properties.layer.expect("paper layer");
    let light_default = h.snap.document.layer_properties.controls.iter().find_map(|c| {
        (c.key == "light").then_some(match c.value { layer_core::EffectValue::Number(v) => v, _ => 0.0 })
    }).expect("paper light default");
    h.session.dispatch(UiAction::Effect {
        action: EffectAction::Set { layer: paper_layer, key: "light".into(), value: layer_core::EffectValue::Number((light_default + 120.0) % 360.0) },
    }).unwrap();
    h.publish();
    h.present(9);
    let dial_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(
            h.host.latest_layout().parts.panel(*hit),
            Some((_, PanelPart::NumericDial { id: crate::SliderId::LayerProperty { key, .. }, .. })) if key == "light"
        ).then_some(*r)
    }).expect("paper light NumericDial");
    let dial_pt = [dial_rect.x + dial_rect.width * 0.8, dial_rect.y + dial_rect.height * 0.5];
    for a in h.tap_scene(mouse, dial_pt, 9) { h.dispatch_user(a); }
    h.now += 80 * MS;
    for a in h.tap_scene(mouse, dial_pt, 9) { h.dispatch_user(a); }
    h.publish();
    let light_after = h.snap.document.layer_properties.controls.iter().find_map(|c| {
        (c.key == "light").then_some(match c.value { layer_core::EffectValue::Number(v) => v, _ => -1.0 })
    }).expect("paper light after");
    assert!((light_after - light_default).abs() < 1.0, "Paper light dial double-click must reset to {light_default}, got {light_after}");

    h.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "curves".into() } }]);
    let (curve_layer, curve_key) = h.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Property { layer, control, .. } if control.kind == layer_ui::PropertyKind::Curve => Some((*layer, control.key.clone())),
        _ => None,
    }).expect("curves property");
    h.session.dispatch(UiAction::Effect {
        action: EffectAction::Set { layer: curve_layer, key: curve_key.clone(), value: layer_core::EffectValue::Curve(vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]) },
    }).unwrap();
    h.publish();
    h.present(10);
    let curve_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        matches!(h.host.latest_layout().parts.panel(*hit), Some((_, PanelPart::CurvePlot { .. }))).then_some(*r)
    }).expect("Properties/Filter CurvePlot");
    let pt = ReproHarness::center(curve_rect);
    for a in h.tap_scene(mouse, pt, 10) { h.dispatch_user(a); }
    h.now += 80 * MS;
    for a in h.tap_scene(mouse, pt, 10) { h.dispatch_user(a); }
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();
    let curves_after = h.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Property { control, .. } if control.key == curve_key => match &control.value {
            layer_core::EffectValue::Curve(pts) => Some(pts.len()),
            _ => None,
        },
        _ => None,
    }).expect("curves points");
    assert_eq!(curves_after, 2, "Properties/Filter curve double-click must remove midpoint");
    let discard = h.session.state().settings_bar.as_ref().unwrap().completion.iter().find_map(|item| match &item.option {
        ToolOption::Choice { items, .. } => items.iter().find(|c| matches!(c.action, UiAction::Effect { action: EffectAction::DiscardTrial { .. } })).map(|c| c.action.clone()),
        _ => None,
    }).expect("discard curves");
    h.session.dispatch(discard).unwrap();
    h.publish();

    h.present(11);
    let edge = h.host.target_rect(crate::TargetQuery::RightColumnEdge).expect("right column edge");
    let edge_pt = ReproHarness::center(edge);
    let _ = h.tap_scene(mouse, edge_pt, 11);
    h.now += 80 * MS;
    let col_acts = h.tap_scene(mouse, edge_pt, 11);
    assert!(col_acts.iter().any(|a| matches!(a, UiAction::ResetColumnWidth { .. })), "column edge double-click must emit ResetColumnWidth: {col_acts:?}");
    for a in col_acts { h.dispatch_user(a); }

    h.present(12);
    let (group_id, grip_rect) = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        match h.host.latest_layout().parts.workspace(*hit) {
            Some(crate::workspace::WorkspacePart::GroupGrip { group, .. }) => Some((group, *r)),
            _ => None,
        }
    }).expect("panel group handle");
    let grip_pt = ReproHarness::center(grip_rect);
    let _ = h.tap_scene(mouse, grip_pt, 12);
    h.now += 80 * MS;
    let grip_acts = h.tap_scene(mouse, grip_pt, 12);
    assert!(grip_acts.iter().any(|a| matches!(a, UiAction::DoubleClickPanelHandle { group, .. } if *group == group_id)), "panel handle double-click must emit DoubleClickPanelHandle: {grip_acts:?}");
    for a in grip_acts { h.dispatch_user(a); }

    h.present(13);
    let layer_id = h.session.state().layers[0].id;
    let title_rect = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        match h.host.latest_layout().parts.panel(*hit) {
            Some((Panel::Layers, PanelPart::LayerRow { id, geometry, .. })) if id == layer_id => Some(geometry.at_hit(*r).title),
            _ => None,
        }
    }).expect("layer title rect");
    let title_pt = ReproHarness::center(title_rect);
    let _ = h.tap_scene(mouse, title_pt, 13);
    h.now += 80 * MS;
    let rename_acts = h.tap_scene(mouse, title_pt, 13);
    assert!(rename_acts.iter().any(|a| matches!(a.unscoped(), UiAction::Layer { action: LayerAction::BeginRename { id } } if *id == layer_id)), "layer title double-click must emit BeginRename: {rename_acts:?}");
    for a in rename_acts { h.dispatch_user(a); }

    let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
    let grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } };
    h.session.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab, phase: ContactPhase::Down, position: [600.0, 400.0], viewport: [1440.0, 960.0], velocity: None, drop_under: layer_ui::DropSurface::Canvas } }).unwrap();
    h.session.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab, phase: ContactPhase::Up, position: [600.0, 400.0], viewport: [1440.0, 960.0], velocity: None, drop_under: layer_ui::DropSurface::Canvas } }).unwrap();
    let bubble_id = h.session.state().workspace.layout.bubbles.bubbles.first().expect("spawned bubble").id;
    h.publish();
    if h.snap.bubbles.iter().find(|b| b.view.id == bubble_id).unwrap().view.rings.is_empty() {
        h.session.dispatch(UiAction::Bubble { action: BubbleAction::ToggleSliders { id: bubble_id } }).unwrap();
        h.publish();
    }
    h.present(14);
    let bubble_pres = h.snap.bubbles.iter().find(|b| b.view.id == bubble_id).unwrap();
    let bubble_center = h.snap.bubble_placements.iter().find(|p| p.id == bubble_id).unwrap().center;
    let arc_pt_local = bubble_pres.view.rings[0].arc.point(0.5);
    let ring_pt = [bubble_center[0] + arc_pt_local[0], bubble_center[1] + arc_pt_local[1]];
    for a in h.tap_scene(mouse, ring_pt, 14) { h.dispatch_user(a); }
    h.now += 80 * MS;
    let bubble_acts = h.tap_scene(mouse, ring_pt, 14);
    assert!(bubble_acts.iter().any(|a| matches!(a, UiAction::Bubble { action: BubbleAction::ResetRing { id, .. } } if *id == bubble_id)), "bubble ring double-click must emit BubbleAction::ResetRing: {bubble_acts:?}");
    for a in bubble_acts { h.dispatch_user(a); }
}

#[test]
fn review11f_1_size_label_release_outside_never_resets_brush() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::Panel;
    use layer_ui_kit::components::form::FormTarget;

    let press_move_up = |h: &mut ReproHarness, src: PointerSource, down_pos: [f32; 2], up_pos: [f32; 2], scene: u64| {
        let mut acts = Vec::new();
        h.now += 10 * MS;
        acts.extend(h.host.dispatch_pointer_for_scene(PointerEvent::from_source(src, PointerPhase::Down, down_pos, h.viewport, h.now), scene, None).into_ui_actions());
        if up_pos != down_pos {
            h.now += 10 * MS;
            acts.extend(h.host.dispatch_pointer_for_scene(PointerEvent::from_source(src, PointerPhase::Move, up_pos, h.viewport, h.now), scene, None).into_ui_actions());
        }
        h.now += 10 * MS;
        acts.extend(h.host.dispatch_pointer_for_scene(PointerEvent::from_source(src, PointerPhase::Up, up_pos, h.viewport, h.now), scene, None).into_ui_actions());
        for a in acts { h.dispatch_user(a); }
    };

    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let mut failures = Vec::new();
    for (name, open_bs, src1, src2, miss_first, expect_reset) in [
        ("Brush Settings mouse first-release-outside", true, mouse, mouse, true, false),
        ("Brush Settings mouse second-release-outside", true, mouse, mouse, false, false),
        ("Brush Settings touch first-release-outside", true, PointerSource::Touch { id: 1 }, PointerSource::Touch { id: 2 }, true, false),
        ("Brush Settings touch second-release-outside", true, PointerSource::Touch { id: 1 }, PointerSource::Touch { id: 2 }, false, false),
        ("Tool Settings mouse second-release-outside", false, mouse, mouse, false, false),
    ] {
        let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
        h.apply_user([UiAction::SelectBrush { id: 3 }]);
        h.session.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 71.0 }).unwrap();
        if open_bs {
            h.session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        }
        h.publish();
        h.settle();
        h.present(1);
        let label_rect = if open_bs {
            h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                matches!(
                    h.host.latest_layout().parts.form_part(*hit),
                    Some(form) if form.item == DialogItem::Brush(BrushItem::Setting("size")) && form.target == FormTarget::Label
                ).then_some(*r)
            }).expect("Brush Settings Size label")
        } else {
            h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                matches!(
                    h.host.latest_layout().parts.panel(*hit),
                    Some((Panel::ToolSettings, PanelPart::NumericLabel { id: crate::SliderId::ToolSetting("size"), .. }))
                ).then_some(*r)
            }).expect("Tool Settings Size label")
        };
        let inside = [label_rect.x + label_rect.width * 0.5, label_rect.y + 1.0];
        let outside = [inside[0], label_rect.y - 1.0];
        if miss_first {
            press_move_up(&mut h, src1, inside, outside, 1);
            h.now += 100 * MS;
            press_move_up(&mut h, src2, inside, inside, 1);
        } else {
            press_move_up(&mut h, src1, inside, inside, 1);
            h.now += 100 * MS;
            press_move_up(&mut h, src2, inside, outside, 1);
        }
        let diam = h.session.state().brush.diameter;
        let expected = if expect_reset { 180.0 } else { 71.0 };
        if (diam - expected).abs() > 0.5 {
            failures.push(format!("{name}: expected Size {expected}, got {diam} (label y={})", label_rect.y));
        }
    }
    assert!(failures.is_empty(), "Size label release-outside regressions:\n{}", failures.join("\n"));
}

#[test]
fn review11f_2_double_only_offers_rejected_via_plain_activate() {
    use layer_ui::ToolbarControl;

    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let setup_hand = || {
        let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
        h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
        h.publish();
        h.settle();
        h.present(1);
        let pt = ReproHarness::center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::ToolbarTile { control: ToolbarControl::Command { command: CommandId::Hand }, .. }).then_some(*r)
            }).flatten()
        }).expect("GTK Hand tile"));
        (h, pt)
    };

    let (mut h, pt) = setup_hand();
    let _tap1 = h.tap_scene(mouse, pt, 1);
    h.now += 80 * MS;
    let tap2 = h.tap_scene(mouse, pt, 1);
    let (double_source, double_action) = tap2.iter().find_map(|a| match a {
        UiAction::Control { input: ControlInput::DoubleTap { source, action, .. } } => Some((*source, (**action).clone())),
        _ => None,
    }).expect("second Hand click must produce DoubleTap");

    for a in tap2 {
        let _ = h.session.dispatch_user_action_with_seq(a, 1).unwrap();
    }
    assert_eq!(h.session.state().layer_tools.tool, layer_ui::LayerCanvasTool::Hand, "unpaired DoubleTap falls back to Hand");
    assert!((h.session.state().camera.zoom - 3.1).abs() < POLICY_EPS_MED, "unpaired DoubleTap must keep zoom 3.1, got {}", h.session.state().camera.zoom);

    let (mut h2, _) = setup_hand();
    let fresh_source = h2.snap.controls.surface(ControlSurface::WorkspaceTiles).unwrap()
        .find_tile_double_click(
            h2.host.latest_layout().hits.iter().find_map(|(_, hit)| {
                h2.host.latest_layout().parts.with_panel(*hit, |panel, part| match part {
                    PanelPart::ToolbarTile { tile_id, control: ToolbarControl::Command { command: CommandId::Hand } } => {
                        Some(layer_ui::DrawerAnchor::Tile { panel, tile: *tile_id })
                    }
                    _ => None,
                }).flatten()
            }).expect("Hand tile anchor"),
            &double_action,
        ).expect("fresh DoubleClickTool(Hand) offer");
    let _ = double_source;
    let forged = ControlInput::activate(fresh_source, double_action);
    let change = h2.session.dispatch_user_action_with_seq(forged, 1).unwrap();
    assert!(!change.control_admitted, "plain ControlInput::Activate must reject double-only DoubleClickTool(Hand) with zero prior taps");
    assert!((h2.session.state().camera.zoom - 3.1).abs() < POLICY_EPS_MED, "plain ControlInput::Activate for DoubleClickTool(Hand) must keep zoom 3.1, got {}", h2.session.state().camera.zoom);

    let mut h3 = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
    h3.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "curves".into() } }]);
    let (curve_layer, curve_key) = h3.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Property { layer, control, .. } if control.curve.is_some() => Some((*layer, control.key.clone())),
        _ => None,
    }).expect("curves property");
    h3.session.dispatch(UiAction::Effect {
        action: EffectAction::Set { layer: curve_layer, key: curve_key.clone(), value: layer_core::EffectValue::Curve(vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]) },
    }).unwrap();
    h3.publish();
    let curve_epoch = h3.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
        ToolOption::Property { control, .. } if control.key == curve_key => control.curve.as_ref().map(|c| c.epoch),
        _ => None,
    }).expect("curves epoch");
    let curve_target = layer_ui::CurveEditorTarget::Effect { layer: curve_layer, key: curve_key.clone() };
    let remove_double = UiAction::CurveEditor {
        target: curve_target.clone(),
        action: layer_ui::CurveEditorAction::RemoveAt {
            point: [50.0, 50.0], extent: [100.0, 100.0], epoch: curve_epoch, point_count: Some(3), first_point: Some([50.0, 50.0]), pick_radius: None,
        },
    };
    let curve_source = h3.snap.controls.find_action(ControlSurface::SettingsBar, &remove_double).expect("curve offer");
    let forged_curve = ControlInput::activate(curve_source, remove_double);
    let change = h3.session.dispatch_user_action_with_seq(forged_curve, 1).unwrap();
    assert!(!change.control_admitted, "plain ControlInput::Activate must reject double-only curve RemoveAt with first_point=Some and zero prior taps");

    let remove_secondary = UiAction::CurveEditor {
        target: curve_target,
        action: layer_ui::CurveEditorAction::RemoveAt {
            point: [50.0, 50.0], extent: [100.0, 100.0], epoch: curve_epoch, point_count: None, first_point: None, pick_radius: Some(layer_ui::CURVE_PICK_RADIUS_PRECISE),
        },
    };
    let sec_change = h3.session.dispatch_user_action_with_seq(ControlInput::activate(curve_source, remove_secondary), 1).unwrap();
    assert!(sec_change.control_admitted, "secondary single-click curve RemoveAt (first_point=None) must still be admitted");
}

#[test]
fn review11f_3_four_click_hand_sequence_matches_main_single_double_single_double() {
    use layer_ui::ToolbarControl;

    let mouse = PointerSource::Mouse { button: ctk::MouseButton::Primary };
    let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
    h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
    h.publish();
    h.settle();
    h.present(1);
    let pt = ReproHarness::center(h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
        h.host.latest_layout().parts.with_panel(*hit, |_, part| {
            matches!(part, PanelPart::ToolbarTile { control: ToolbarControl::Command { command: CommandId::Hand }, .. }).then_some(*r)
        }).flatten()
    }).expect("GTK Hand tile"));

    let mut kinds = Vec::new();
    for click in 1..=4 {
        if click > 1 { h.now += 90 * MS; }
        let acts = h.tap_scene(mouse, pt, 1);
        let is_double = acts.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::DoubleTap { .. } }));
        kinds.push(is_double);
        for a in acts { h.dispatch_user(a); }
        if click == 2 {
            assert!(h.session.state().camera.zoom < 1.0, "click 2 must fit canvas");
            h.session.dispatch(UiAction::SetZoom { zoom: 3.1 }).unwrap();
            h.publish();
        }
    }
    assert_eq!(kinds, vec![false, true, false, true], "four Hand clicks 110ms apart must emit single/double/single/double like main");
    assert!(h.session.state().camera.zoom < 1.0, "click 4 must fit canvas");
}

#[test]
fn review11g_contact_wrappers_reject_discrete_curve_removals() {
    use std::num::NonZeroU64;

    let setup_curves = || {
        let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 960.0], WorkspacePreset::Illustrator);
        h.apply_user([UiAction::Effect { action: EffectAction::TryFilter { effect: "curves".into() } }]);
        let (layer, key) = h.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
            ToolOption::Property { layer, control, .. } if control.curve.is_some() => Some((*layer, control.key.clone())),
            _ => None,
        }).expect("curves property");
        h.session.dispatch(UiAction::Effect {
            action: EffectAction::Set { layer, key: key.clone(), value: layer_core::EffectValue::Curve(vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]) },
        }).unwrap();
        h.publish();
        let epoch = h.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
            ToolOption::Property { control, .. } if control.key == key => control.curve.as_ref().map(|c| c.epoch),
            _ => None,
        }).expect("curves epoch");
        let target = layer_ui::CurveEditorTarget::Effect { layer, key: key.clone() };
        let probe = UiAction::CurveEditor { target: target.clone(), action: layer_ui::CurveEditorAction::Reset };
        let source = h.snap.controls.find_action(ControlSurface::SettingsBar, &probe).expect("SettingsBar curve offer");
        let turn = h.snap.phone_turn_generation;
        (h, layer, key, epoch, target, source, turn)
    };
    let curve_pts = |h: &ReproHarness, key: &str| {
        h.session.state().settings_bar.as_ref().unwrap().items.iter().find_map(|item| match &item.option {
            ToolOption::Property { control, .. } if control.key == key => match &control.value {
                layer_core::EffectValue::Curve(pts) => Some(pts.len()),
                _ => None,
            },
            _ => None,
        }).expect("curve points")
    };
    let cid = layer_ui::ContactId::new(19, NonZeroU64::new(1).unwrap());

    #[derive(Clone, Copy)]
    enum Case {
        DownCurveEditor,
        DownEffect,
        DownGestureEffect,
        MoveCurveEditor,
        UpCurveEditor,
    }
    let cases = [
        ("Down(CurveEditor::RemoveAt)", Case::DownCurveEditor),
        ("Down(Effect::CurveRemoveAt)", Case::DownEffect),
        ("Down(Effect::Gesture(CurveRemoveAt))", Case::DownGestureEffect),
        ("Down(Contact) -> Move(CurveEditor::RemoveAt)", Case::MoveCurveEditor),
        ("Down(Contact) -> Up(CurveEditor::RemoveAt)", Case::UpCurveEditor),
    ];

    let mut failures = Vec::new();
    for (name, case) in cases {
        let (mut h, layer, key, epoch, target, source, turn) = setup_curves();
        let ce_remove = UiAction::CurveEditor {
            target: target.clone(),
            action: layer_ui::CurveEditorAction::RemoveAt {
                point: [50.0, 50.0], extent: [100.0, 100.0], epoch,
                point_count: Some(3), first_point: Some([50.0, 50.0]), pick_radius: Some(8.0),
            },
        };
        let eff_remove = EffectAction::CurveRemoveAt {
            layer, key: key.clone(), point: [50.0, 50.0], extent: [100.0, 100.0], epoch,
            point_count: Some(3), first_point: Some([50.0, 50.0]), pick_radius: Some(8.0),
        };
        let ce_down = UiAction::CurveEditor {
            target: target.clone(),
            action: layer_ui::CurveEditorAction::Contact {
                phase: ContactPhase::Down, point: [50.0, 50.0], extent: [100.0, 100.0], epoch, pick_radius: Some(8.0),
            },
        };
        let res = match case {
            Case::DownCurveEditor => h.session.dispatch_user_action_with_seq(ControlInput::down(source, cid, turn, ce_remove), 1).unwrap(),
            Case::DownEffect => h.session.dispatch_user_action_with_seq(ControlInput::down(source, cid, turn, UiAction::Effect { action: eff_remove }), 1).unwrap(),
            Case::DownGestureEffect => h.session.dispatch_user_action_with_seq(
                ControlInput::down(source, cid, turn, UiAction::Effect { action: EffectAction::Gesture { phase: ContactPhase::Down, action: Box::new(eff_remove) } }),
                1,
            ).unwrap(),
            Case::MoveCurveEditor => {
                assert!(h.session.dispatch_user_action_with_seq(ControlInput::down(source, cid, turn, ce_down), 1).unwrap().control_admitted);
                h.session.dispatch_user_action_with_seq(ControlInput::moved(cid, ce_remove), 2).unwrap()
            }
            Case::UpCurveEditor => {
                assert!(h.session.dispatch_user_action_with_seq(ControlInput::down(source, cid, turn, ce_down), 1).unwrap().control_admitted);
                h.session.dispatch_user_action_with_seq(ControlInput::up(cid, ce_remove), 2).unwrap()
            }
        };
        h.now += 20 * MS;
        h.session.frame(h.now, h.now).unwrap();
        let pts = curve_pts(&h, &key);
        if res.control_admitted || pts != 3 {
            failures.push(format!("{name}: admitted={}, points={pts} (expected admitted=false, points=3)", res.control_admitted));
        }
    }
    assert!(failures.is_empty(), "contact wrappers admitted discrete curve removals:\n{}", failures.join("\n"));

    let (mut h, _, key, epoch, target, source, turn) = setup_curves();
    let ce = |phase, point| UiAction::CurveEditor {
        target: target.clone(),
        action: layer_ui::CurveEditorAction::Contact { phase, point, extent: [100.0, 100.0], epoch, pick_radius: Some(8.0) },
    };
    assert!(h.session.dispatch_user_action_with_seq(ControlInput::down(source, cid, turn, ce(ContactPhase::Down, [50.0, 50.0])), 1).unwrap().control_admitted);
    assert!(h.session.dispatch_user_action_with_seq(ControlInput::moved(cid, ce(ContactPhase::Move, [50.0, 30.0])), 2).unwrap().control_admitted);
    assert!(h.session.dispatch_user_action_with_seq(ControlInput::up(cid, ce(ContactPhase::Up, [50.0, 30.0])), 3).unwrap().control_admitted);
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();
    assert_eq!(curve_pts(&h, &key), 3, "normal curve drag keeps all 3 points");

    let remove_sec = UiAction::CurveEditor {
        target: target.clone(),
        action: layer_ui::CurveEditorAction::RemoveAt {
            point: [50.0, 30.0], extent: [100.0, 100.0], epoch, point_count: None, first_point: None, pick_radius: Some(8.0),
        },
    };
    assert!(h.session.dispatch_user_action_with_seq(ControlInput::activate(source, remove_sec), 4).unwrap().control_admitted);
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();
    assert_eq!(curve_pts(&h, &key), 2, "secondary single-click Activate removal still works");

    let (mut h, _, key, epoch, target, source, turn) = setup_curves();
    let ce = |phase, point| UiAction::CurveEditor {
        target: target.clone(),
        action: layer_ui::CurveEditorAction::Contact { phase, point, extent: [100.0, 100.0], epoch, pick_radius: Some(8.0) },
    };
    let cid1 = layer_ui::ContactId::new(19, NonZeroU64::new(1).unwrap());
    let cid2 = layer_ui::ContactId::new(19, NonZeroU64::new(2).unwrap());
    assert!(h.session.dispatch_user_action_with_seq(ControlInput::down(source, cid1, turn, ce(ContactPhase::Down, [50.0, 50.0])), 1).unwrap().control_admitted);
    assert!(h.session.dispatch_user_action_with_seq(ControlInput::up(cid1, ce(ContactPhase::Up, [50.0, 50.0])), 2).unwrap().control_admitted);
    assert!(h.session.dispatch_user_action_with_seq(ControlInput::down(source, cid2, turn, ce(ContactPhase::Down, [50.0, 50.0])), 3).unwrap().control_admitted);
    let remove_dbl = UiAction::CurveEditor {
        target: target.clone(),
        action: layer_ui::CurveEditorAction::RemoveAt {
            point: [50.0, 50.0], extent: [100.0, 100.0], epoch, point_count: Some(3), first_point: Some([50.0, 50.0]), pick_radius: Some(8.0),
        },
    };
    assert!(h.session.dispatch_user_action_with_seq(ControlInput::double_tap(source, remove_dbl, Some(ControlInput::Up { id: cid2, action: Box::new(ce(ContactPhase::Up, [50.0, 50.0])) })), 4).unwrap().control_admitted);
    h.now += 20 * MS;
    h.session.frame(h.now, h.now).unwrap();
    assert_eq!(curve_pts(&h, &key), 2, "paired DoubleTap removal still works");
}

#[test]
fn desktop_and_tablet_dock_sliders_dim_and_stay_inert_while_phone_rails_hide() {
    use accesskit::{Action, ActionData, ActionRequest, Role};
    use ctk_scene::{DrawCmd, Rect};
    use layer_ui::{Theme, ToolbarControl};

    let approx = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let brush_panel_tiles = |snap: &UiSnapshot| -> (layer_ui::Panel, u32, u32) {
        for panel in &snap.layout.workspace.layout.panels {
            let tiles = panel.tiles();
            let size = tiles.iter().find(|t| t.control == ToolbarControl::BrushSizeSlider).map(|t| t.id);
            let strength = tiles.iter().find(|t| t.control == ToolbarControl::BrushStrengthSlider).map(|t| t.id);
            if let (Some(sz), Some(st)) = (size, strength) {
                return (panel.id, sz, st);
            }
        }
        panic!("expected docked brush controls panel with Size and Strength sliders");
    };
    struct SliderDraws {
        polylines: Vec<[f32; 2]>,
        thumbs: Vec<f32>,
        texts: Vec<(String, f32)>,
    }
    let slider_draws_in = |scene: &ctk_scene::SceneTransaction, area: Rect| -> SliderDraws {
        let mut polylines = Vec::new();
        let mut thumbs = Vec::new();
        let mut texts = Vec::new();
        for cmd in &scene.display_list.commands {
            let wb = cmd.world_bounds(&scene.transforms);
            if wb.intersect(area).is_empty() {
                continue;
            }
            match cmd {
                DrawCmd::Polyline { vertices, .. } if vertices.len() == 2 => {
                    polylines.push([vertices[0].color[3], vertices[1].color[3]]);
                }
                DrawCmd::GlassPanel { shape: ctk_scene::ShapeKind::Superellipse, tint, .. } => {
                    thumbs.push(tint[3]);
                }
                DrawCmd::QuadSdf { shape: ctk_scene::ShapeKind::Superellipse, fill, .. } if fill[3] > 0.0 => {
                    thumbs.push(fill[3]);
                }
                DrawCmd::TextRun(run) => {
                    texts.push((run.text.to_string(), run.color[3]));
                }
                _ => {}
            }
        }
        SliderDraws { polylines, thumbs, texts }
    };
    let has_slider_or_cap_hit = |host: &WorkspaceHost, panel: layer_ui::Panel, tile_id: u32, is_size: bool| -> bool {
        let target_slider = if is_size { crate::SliderId::ToolbarSize(tile_id) } else { crate::SliderId::ToolbarStrength(tile_id) };
        host.latest_layout().hits.iter().any(|(_, hit)| {
            matches!(
                host.latest_layout().parts.panel(*hit),
                Some((p, PanelPart::Slider { id, .. })) if p == panel && id == target_slider
            ) || matches!(
                host.latest_layout().parts.panel(*hit),
                Some((p, PanelPart::ToolbarTile { tile_id: tid, .. })) if p == panel && tid == tile_id
            )
        })
    };

    for (label, platform, viewport, preset, source) in [
        ("desktop-paint", Platform::Gtk, [1440.0, 900.0], WorkspacePreset::Illustrator, PointerSource::Mouse { button: ctk::MouseButton::Primary }),
        ("desktop-sketch", Platform::Gtk, [1440.0, 900.0], WorkspacePreset::Painter, PointerSource::Mouse { button: ctk::MouseButton::Primary }),
        ("tablet-paint", Platform::Android, [1280.0, 900.0], WorkspacePreset::Illustrator, PointerSource::Touch { id: 31 }),
    ] {
        for dark in [false, true] {
            let mut h = ReproHarness::new(platform, viewport, preset);
            h.session.dispatch(UiAction::SetTheme { theme: Some(if dark { Theme::Dark } else { Theme::Light }) }).unwrap();
            h.session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
            h.session.dispatch(UiAction::SetBrushSize { value: 64.0 }).unwrap();
            h.session.dispatch(UiAction::SetBrushStrength { value: 0.62 }).unwrap();
            h.publish();
            h.settle();
            let (panel, size_tile, strength_tile) = brush_panel_tiles(&h.snap);
            let panel_key = format!("{panel:?}");
            h.now += MS;
            let (enabled_frame, enabled_inv) = h.host.build_scene_with_inventory(viewport, 1.0, Some(dark), h.now);
            let disabled_opacity = layer_ui_kit::CapyTheme::for_theme(
                &h.snap.settings.settings,
                if dark { Theme::Dark } else { Theme::Light },
                platform,
            ).metrics.form.disabled_opacity;
            let enabled_sliders: Vec<Rect> = enabled_inv.panels[&panel_key].elements.iter()
                .filter(|e| e.kind == crate::inventory::ElementKind::Slider)
                .map(|e| Rect::from_array(e.rect))
                .collect();
            assert_eq!(enabled_sliders.len(), 2, "{label} dark={dark}: enabled brush must show both sliders");
            let size_rect = enabled_sliders[0];
            let strength_rect = enabled_sliders[1];
            let en_size = slider_draws_in(&enabled_frame.scene, size_rect);
            let en_str = slider_draws_in(&enabled_frame.scene, strength_rect);
            assert_eq!((en_size.polylines.len(), en_size.thumbs.len()), (1, 1), "{label} dark={dark} enabled size draw");
            assert_eq!((en_str.polylines.len(), en_str.thumbs.len()), (1, 1), "{label} dark={dark} enabled strength draw");

            let enabled_tree = h.host.build_accessibility_tree();
            let size_node_id = crate::a11y::slider_node_id(panel, &crate::SliderId::ToolbarSize(size_tile));
            let strength_node_id = crate::a11y::slider_node_id(panel, &crate::SliderId::ToolbarStrength(strength_tile));
            let size_label = enabled_tree.nodes.iter().find(|(id, _)| *id == size_node_id).unwrap().1.label().unwrap().to_owned();
            let strength_label = enabled_tree.nodes.iter().find(|(id, _)| *id == strength_node_id).unwrap().1.label().unwrap().to_owned();
            let expected_size_compact = ToolbarNumericBinding::BrushSize.numeric().compact_text(64.0);
            let expected_strength_compact = ToolbarNumericBinding::BrushStrength.numeric().compact_text(0.62);

            for tool_cmd in [CommandId::Hand, CommandId::Fill] {
                h.clear_notice();
                h.apply_user([UiAction::Invoke { command: tool_cmd }]);
                assert!(h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).is_none());
                assert!(h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).is_none());

                h.now += MS;
                let (frame, inv) = h.host.build_scene_with_inventory(viewport, 1.0, Some(dark), h.now);
                h.seq += 1;
                h.host.record_submitted_scene(h.seq);
                h.host.ack_scene_presented(h.seq);

                let sliders: Vec<(Rect, Option<String>)> = inv.panels[&panel_key].elements.iter()
                    .filter(|e| e.kind == crate::inventory::ElementKind::Slider)
                    .map(|e| (Rect::from_array(e.rect), e.text.clone()))
                    .collect();
                assert_eq!(sliders.len(), 2, "{label} dark={dark} {tool_cmd:?}: both sliders must stay drawn");
                assert_eq!(sliders[0].1.as_deref(), Some(expected_size_compact.as_str()), "{label} {tool_cmd:?}: disabled Size shows active brush size");
                assert_eq!(sliders[1].1.as_deref(), Some(expected_strength_compact.as_str()), "{label} {tool_cmd:?}: disabled Strength shows active brush strength");

                let dis_size = slider_draws_in(&frame.scene, sliders[0].0);
                let dis_str = slider_draws_in(&frame.scene, sliders[1].0);
                assert_eq!((dis_size.polylines.len(), dis_size.thumbs.len()), (1, 1), "{label} dark={dark} {tool_cmd:?} disabled size draws");
                assert_eq!((dis_str.polylines.len(), dis_str.thumbs.len()), (1, 1), "{label} dark={dark} {tool_cmd:?} disabled strength draws");
                assert!(approx(dis_size.polylines[0][0], en_size.polylines[0][0] * disabled_opacity) && approx(dis_size.polylines[0][1], en_size.polylines[0][1] * disabled_opacity));
                assert!(approx(dis_str.polylines[0][0], en_str.polylines[0][0] * disabled_opacity) && approx(dis_str.polylines[0][1], en_str.polylines[0][1] * disabled_opacity));
                assert!(approx(dis_size.thumbs[0], en_size.thumbs[0] * disabled_opacity));
                assert!(approx(dis_str.thumbs[0], en_str.thumbs[0] * disabled_opacity));
                if preset == WorkspacePreset::Illustrator {
                    assert!(dis_size.texts.iter().any(|(t, a)| t == "64" && approx(*a, disabled_opacity)), "{label} {tool_cmd:?} size readout: {:?}", dis_size.texts);
                    assert!(dis_str.texts.iter().any(|(t, a)| t == "62" && approx(*a, disabled_opacity)), "{label} {tool_cmd:?} strength readout: {:?}", dis_str.texts);
                }

                assert!(!has_slider_or_cap_hit(&h.host, panel, size_tile, true), "{label} {tool_cmd:?}: disabled Size must not register slider or cap hit");
                assert!(!has_slider_or_cap_hit(&h.host, panel, strength_tile, false), "{label} {tool_cmd:?}: disabled Strength must not register slider or cap hit");

                let tree = h.host.build_accessibility_tree();
                for (nid, expected_label, expected_val, expected_compact) in [
                    (size_node_id, size_label.as_str(), 64.0f64, expected_size_compact.as_str()),
                    (strength_node_id, strength_label.as_str(), 0.62f64, expected_strength_compact.as_str()),
                ] {
                    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == nid)
                        .unwrap_or_else(|| panic!("{label} {tool_cmd:?}: disabled slider a11y node {nid:?} must remain present"));
                    assert_eq!(node.role(), Role::Slider);
                    assert_eq!(node.label(), Some(expected_label));
                    assert!(node.is_disabled(), "{label} {tool_cmd:?}: slider a11y node must be disabled");
                    assert!((node.numeric_value().unwrap() - expected_val).abs() < 1e-3);
                    assert_eq!(node.value(), Some(expected_compact));
                    for act in [Action::Focus, Action::Increment, Action::Decrement, Action::SetValue, Action::Click] {
                        assert!(!node.supports_action(act), "{label} {tool_cmd:?}: disabled slider must not support {act:?}");
                    }
                    let req = ActionRequest { target_tree: accesskit::TreeId::ROOT, target_node: nid, action: Action::SetValue, data: Some(ActionData::NumericValue(12.0)) };
                    let a11y_out = h.host.apply_accessibility_action(req, h.now + MS);
                    assert!(a11y_out.ui_actions().next().is_none(), "{label} {tool_cmd:?}: a11y SetValue on disabled slider must emit nothing");
                }

                let before_diam = h.session.state().brush.diameter;
                let before_op = h.session.state().brush.opacity;
                let before_cam = h.session.state().camera.clone();
                for (r, slider_name) in [(sliders[0].0, "size"), (sliders[1].0, "strength")] {
                    for (pt_name, pt) in [
                        ("cap", [r.x + r.width * 0.5, r.y + 4.0]),
                        ("track", ReproHarness::center(r)),
                    ] {
                        assert!(frame.scene.hit_regions.hit_test(pt).is_some(), "{label} {tool_cmd:?} {slider_name}/{pt_name}: dock panel must swallow hit before canvas");
                        let (_, hit, _) = h.host.latest_layout().hits.hit_test(pt).expect("dock panel hit");
                        assert!(
                            !matches!(
                                h.host.latest_layout().parts.panel(*hit),
                                Some((_, PanelPart::Slider { .. } | PanelPart::ToolbarTile { .. }))
                            ),
                            "{label} {tool_cmd:?} {slider_name}/{pt_name}: disabled slider must not hit interactive slider or tile",
                        );
                        h.now += 10 * MS;
                        let down = h.host.dispatch_pointer_for_scene(PointerEvent::from_source(source, PointerPhase::Down, pt, viewport, h.now), h.seq, None);
                        assert!(down.consumed, "{label} {tool_cmd:?} {slider_name}/{pt_name}: Down must be consumed");
                        assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "{label} {tool_cmd:?} {slider_name}/{pt_name}: disabled slider must not capture or drag");
                        assert!(down.ui_actions().next().is_none(), "{label} {tool_cmd:?} {slider_name}/{pt_name}: Down emitted action");
                        h.now += 10 * MS;
                        let mv = h.host.dispatch_pointer_for_scene(PointerEvent::from_source(source, PointerPhase::Move, [pt[0], pt[1] - 40.0], viewport, h.now), h.seq, None);
                        assert!(mv.ui_actions().next().is_none(), "{label} {tool_cmd:?} {slider_name}/{pt_name}: Move emitted action");
                        h.now += 10 * MS;
                        let up = h.host.dispatch_pointer_for_scene(PointerEvent::from_source(source, PointerPhase::Up, [pt[0], pt[1] - 40.0], viewport, h.now), h.seq, None);
                        assert!(up.ui_actions().next().is_none(), "{label} {tool_cmd:?} {slider_name}/{pt_name}: Up emitted action");
                        assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "{label} {tool_cmd:?} {slider_name}/{pt_name}: no lingering drag or capture");
                        let sec = h.host.secondary_click_for_scene(ctk::SecondaryClickEvent {
                            source: PointerSource::Mouse { button: ctk::MouseButton::Secondary },
                            pos: pt, modifiers: Default::default(), now_ns: h.now + MS,
                        }, h.seq, None);
                        assert!(!sec.popup_changed && h.host.active_menu_popup().is_none(), "{label} {tool_cmd:?} {slider_name}/{pt_name}: must not open context menu");
                        assert!(h.host.active_menu_popup().is_none(), "{label} {tool_cmd:?} {slider_name}/{pt_name}: must not open menu");
                        assert_ne!(h.host.focused_a11y_node(), Some(size_node_id));
                        assert_ne!(h.host.focused_a11y_node(), Some(strength_node_id));
                        h.now += MS;
                        let after_frame = h.host.build_scene(viewport, 1.0, Some(dark), h.now);
                        assert!(!after_frame.panels.requested_toolbar_stamp, "{label} {tool_cmd:?} {slider_name}/{pt_name}: must not open slider preview");
                    }
                }
                assert!((h.session.state().brush.diameter - before_diam).abs() < 1e-4);
                assert!((h.session.state().brush.opacity - before_op).abs() < 1e-4);
                assert_eq!(h.session.state().camera, before_cam);
                assert_eq!(h.notice_text(), None);
            }
        }
    }

    let mut cw = ReproHarness::new(Platform::Gtk, [1440.0, 900.0], WorkspacePreset::Illustrator);
    cw.apply_user([UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::ClearWater as u32 }]);
    let (cw_panel, cw_size_tile, cw_str_tile) = brush_panel_tiles(&cw.snap);
    assert!(cw.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).is_some());
    assert!(cw.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).is_none());
    cw.now += MS;
    let (cw_frame, cw_inv) = cw.host.build_scene_with_inventory([1440.0, 900.0], 1.0, Some(false), cw.now);
    cw.seq += 1;
    cw.host.record_submitted_scene(cw.seq);
    cw.host.ack_scene_presented(cw.seq);
    let cw_disabled_opacity = layer_ui_kit::CapyTheme::for_theme(&cw.snap.settings.settings, Theme::Light, Platform::Gtk).metrics.form.disabled_opacity;
    let cw_sliders: Vec<(Rect, Option<String>)> = cw_inv.panels[&format!("{cw_panel:?}")].elements.iter()
        .filter(|e| e.kind == crate::inventory::ElementKind::Slider)
        .map(|e| (Rect::from_array(e.rect), e.text.clone()))
        .collect();
    assert_eq!(cw_sliders.len(), 2, "Clear Water desktop keeps both sliders drawn");
    let cw_size_draws = slider_draws_in(&cw_frame.scene, cw_sliders[0].0);
    let cw_str_draws = slider_draws_in(&cw_frame.scene, cw_sliders[1].0);
    assert!(cw_size_draws.texts.iter().any(|(_, a)| approx(*a, 1.0)), "Clear Water Size readout stays full opacity: {:?}", cw_size_draws.texts);
    assert!(cw_str_draws.texts.iter().any(|(_, a)| approx(*a, cw_disabled_opacity)), "Clear Water Strength readout is dimmed: {:?}", cw_str_draws.texts);
    assert!(has_slider_or_cap_hit(&cw.host, cw_panel, cw_size_tile, true), "Clear Water Size must stay interactive");
    assert!(!has_slider_or_cap_hit(&cw.host, cw_panel, cw_str_tile, false), "Clear Water Strength must be inert");
    let cw_tree = cw.host.build_accessibility_tree();
    let cw_size_node = &cw_tree.nodes.iter().find(|(id, _)| *id == crate::a11y::slider_node_id(cw_panel, &crate::SliderId::ToolbarSize(cw_size_tile))).unwrap().1;
    let cw_str_node = &cw_tree.nodes.iter().find(|(id, _)| *id == crate::a11y::slider_node_id(cw_panel, &crate::SliderId::ToolbarStrength(cw_str_tile))).unwrap().1;
    assert!(!cw_size_node.is_disabled() && cw_size_node.supports_action(Action::SetValue), "Clear Water Size a11y enabled");
    assert!(cw_str_node.is_disabled() && !cw_str_node.supports_action(Action::SetValue) && !cw_str_node.supports_action(Action::Focus), "Clear Water Strength a11y disabled");
    let cw_diam_before = cw.session.state().brush.diameter;
    let size_mid = ReproHarness::center(cw_sliders[0].0);
    let drag_actions = cw.drag_scene(PointerSource::Mouse { button: ctk::MouseButton::Primary }, size_mid, [size_mid[0], size_mid[1] - 40.0], cw.seq);
    assert!(!drag_actions.is_empty());
    cw.apply_user(drag_actions);
    assert!((cw.session.state().brush.diameter - cw_diam_before).abs() > 0.5, "Clear Water Size drag updates diameter");
    assert_eq!(cw.notice_text(), None);
    let cw_scene_seq = cw.seq + 1;
    cw.present(cw_scene_seq);
    let str_mid = ReproHarness::center(cw_sliders[1].0);
    assert!(cw_frame.scene.hit_regions.hit_test(str_mid).is_some());
    cw.now += 10 * MS;
    let str_down = cw.host.dispatch_pointer_for_scene(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, str_mid, [1440.0, 900.0], cw.now), cw_scene_seq, None);
    assert!(str_down.consumed && str_down.ui_actions().next().is_none() && !cw.host.has_pointer_capture() && !cw.host.has_active_drag());
    cw.now += 10 * MS;
    let str_mv = cw.host.dispatch_pointer_for_scene(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, [str_mid[0], str_mid[1] - 40.0], [1440.0, 900.0], cw.now), cw_scene_seq, None);
    assert!(str_mv.ui_actions().next().is_none());
    cw.now += 10 * MS;
    let str_up = cw.host.dispatch_pointer_for_scene(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, [str_mid[0], str_mid[1] - 40.0], [1440.0, 900.0], cw.now), cw_scene_seq, None);
    assert!(str_up.ui_actions().next().is_none() && !cw.host.has_pointer_capture() && !cw.host.has_active_drag());
    assert_eq!(cw.notice_text(), None);

    let mut phone = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    for cmd in [CommandId::Fill, CommandId::Hand] {
        phone.apply_user([UiAction::Invoke { command: cmd }]);
        phone.now += MS;
        let built = phone.host.build_scene([390.0, 844.0], 1.0, Some(false), phone.now);
        let glass_rails = built.scene.display_list.commands.iter().filter(|c| matches!(c, DrawCmd::GlassRail { .. })).count();
        assert_eq!(glass_rails, 0, "phone {cmd:?} must draw 0 rails");
        assert!(phone.phone_part_rect(PhonePart::Slider(0)).is_none() && phone.phone_part_rect(PhonePart::Slider(1)).is_none());
        assert!(!phone.a11y_has_author("phone-slider-0") && !phone.a11y_has_author("phone-slider-1"));
    }
    phone.apply_user([UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::ClearWater as u32 }]);
    phone.now += MS;
    let cw_phone = phone.host.build_scene([390.0, 844.0], 1.0, Some(false), phone.now);
    let cw_rails: Vec<bool> = cw_phone.scene.display_list.commands.iter().filter_map(|c| match c {
        DrawCmd::GlassRail { tapered, .. } => Some(*tapered),
        _ => None,
    }).collect();
    assert_eq!(cw_rails, vec![true], "phone Clear Water must draw only Size rail");
    assert!(phone.phone_part_rect(PhonePart::Slider(0)).is_some() && phone.phone_part_rect(PhonePart::Slider(1)).is_none());
    assert!(phone.a11y_has_author("phone-slider-0") && !phone.a11y_has_author("phone-slider-1"));
}

#[test]
fn dimmed_desktop_sliders_match_active_brush_resolved_strength_and_size() {
    use accesskit::Role;
    use ctk_scene::{DrawCmd, Rect};
    use layer_core::DefaultBrushPreset;
    use layer_ui::{Theme, ToolbarControl};

    let vp = [1440.0, 900.0];
    let brush_panel_tiles = |snap: &UiSnapshot| -> (layer_ui::Panel, u32, u32) {
        for panel in &snap.layout.workspace.layout.panels {
            let tiles = panel.tiles();
            let size = tiles.iter().find(|t| t.control == ToolbarControl::BrushSizeSlider).map(|t| t.id);
            let strength = tiles.iter().find(|t| t.control == ToolbarControl::BrushStrengthSlider).map(|t| t.id);
            if let (Some(sz), Some(st)) = (size, strength) {
                return (panel.id, sz, st);
            }
        }
        panic!("expected docked brush controls panel");
    };
    let thumb_bounds_in = |scene: &ctk_scene::SceneTransaction, area: Rect| -> Rect {
        scene.display_list.commands.iter().find_map(|cmd| {
            let wb = cmd.world_bounds(&scene.transforms);
            if wb.intersect(area).is_empty() { return None; }
            match cmd {
                DrawCmd::GlassPanel { shape: ctk_scene::ShapeKind::Superellipse, .. } => Some(wb),
                DrawCmd::QuadSdf { shape: ctk_scene::ShapeKind::Superellipse, fill, .. } if fill[3] > 0.0 => Some(wb),
                _ => None,
            }
        }).expect("slider thumb draw")
    };
    let texts_in = |scene: &ctk_scene::SceneTransaction, area: Rect| -> Vec<(String, f32)> {
        scene.display_list.commands.iter().filter_map(|cmd| {
            let DrawCmd::TextRun(run) = cmd else { return None };
            let wb = cmd.world_bounds(&scene.transforms);
            (!wb.intersect(area).is_empty()).then(|| (run.text.to_string(), run.color[3]))
        }).collect()
    };

    let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
    h.session.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    h.publish();
    h.settle();
    let (panel, size_tile, strength_tile) = brush_panel_tiles(&h.snap);
    let panel_key = format!("{panel:?}");
    let size_node_id = crate::a11y::slider_node_id(panel, &crate::SliderId::ToolbarSize(size_tile));
    let strength_node_id = crate::a11y::slider_node_id(panel, &crate::SliderId::ToolbarStrength(strength_tile));
    let disabled_opacity = layer_ui_kit::CapyTheme::for_theme(&h.snap.settings.settings, Theme::Light, Platform::Gtk).metrics.form.disabled_opacity;

    let live_size = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).expect("Pencil live Size");
    let live_strength = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).expect("Pencil live Strength");
    assert!((live_size.field.value - 14.0).abs() < 1e-3);
    assert!((live_strength.field.value - 0.70).abs() < 1e-3);
    assert_eq!(live_strength.field.numeric.compact_text(f64::from(live_strength.field.value)), "70 %");

    let check_dimmed_matches_live = |h: &mut ReproHarness, expected_size: f32, expected_size_num: &str, expected_str: f32, expected_str_num: &str, tag: &str| {
        h.now += MS;
        let (live_frame, live_inv) = h.host.build_scene_with_inventory(vp, 1.0, Some(false), h.now);
        let live_sliders: Vec<Rect> = live_inv.panels[&panel_key].elements.iter()
            .filter(|e| e.kind == crate::inventory::ElementKind::Slider)
            .map(|e| Rect::from_array(e.rect))
            .collect();
        assert_eq!(live_sliders.len(), 2, "{tag}: live brush has 2 sliders");
        let live_size_thumb = thumb_bounds_in(&live_frame.scene, live_sliders[0]);
        let live_str_thumb = thumb_bounds_in(&live_frame.scene, live_sliders[1]);
        let expected_size_compact = ToolbarNumericBinding::BrushSize.numeric().compact_text(f64::from(expected_size));
        let expected_str_compact = ToolbarNumericBinding::BrushStrength.numeric().compact_text(f64::from(expected_str));

        for tool_cmd in [CommandId::Hand, CommandId::Fill] {
            h.clear_notice();
            h.apply_user([UiAction::Invoke { command: tool_cmd }]);
            assert!(h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).is_none());
            assert!(h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).is_none());
            if tool_cmd == CommandId::Fill && h.snap.brush.setting("opacity").is_some() {
                h.session.dispatch(UiAction::SetToolSetting { id: "opacity".into(), value: 0.35 }).unwrap();
                h.publish();
                h.settle();
            }

            h.now += MS;
            let (frame, inv) = h.host.build_scene_with_inventory(vp, 1.0, Some(false), h.now);
            let scene_seq = h.seq + 1;
            h.seq = scene_seq;
            h.host.record_submitted_scene(scene_seq);
            h.host.ack_scene_presented(scene_seq);

            let sliders: Vec<(Rect, Option<String>)> = inv.panels[&panel_key].elements.iter()
                .filter(|e| e.kind == crate::inventory::ElementKind::Slider)
                .map(|e| (Rect::from_array(e.rect), e.text.clone()))
                .collect();
            assert_eq!(sliders.len(), 2, "{tag} {tool_cmd:?}: both sliders drawn");
            assert_eq!(sliders[0].1.as_deref(), Some(expected_size_compact.as_str()), "{tag} {tool_cmd:?}: dimmed Size text");
            assert_eq!(sliders[1].1.as_deref(), Some(expected_str_compact.as_str()), "{tag} {tool_cmd:?}: dimmed Strength text");

            let size_texts = texts_in(&frame.scene, sliders[0].0);
            let str_texts = texts_in(&frame.scene, sliders[1].0);
            assert!(size_texts.iter().any(|(t, a)| t == expected_size_num && (*a - disabled_opacity).abs() < 1e-3), "{tag} {tool_cmd:?}: Size readout {size_texts:?}");
            assert!(str_texts.iter().any(|(t, a)| t == expected_str_num && (*a - disabled_opacity).abs() < 1e-3), "{tag} {tool_cmd:?}: Strength readout {str_texts:?}");

            let dim_size_thumb = thumb_bounds_in(&frame.scene, sliders[0].0);
            let dim_str_thumb = thumb_bounds_in(&frame.scene, sliders[1].0);
            assert!((dim_size_thumb.y - live_size_thumb.y).abs() < 0.5, "{tag} {tool_cmd:?}: Size thumb y {dim_size_thumb:?} != live {live_size_thumb:?}");
            assert!((dim_str_thumb.y - live_str_thumb.y).abs() < 0.5, "{tag} {tool_cmd:?}: Strength thumb y {dim_str_thumb:?} != live {live_str_thumb:?}");

            let tree = h.host.build_accessibility_tree();
            let size_node = &tree.nodes.iter().find(|(id, _)| *id == size_node_id).unwrap().1;
            let str_node = &tree.nodes.iter().find(|(id, _)| *id == strength_node_id).unwrap().1;
            assert_eq!((size_node.role(), size_node.is_disabled(), size_node.value()), (Role::Slider, true, Some(expected_size_compact.as_str())));
            assert_eq!((str_node.role(), str_node.is_disabled(), str_node.value()), (Role::Slider, true, Some(expected_str_compact.as_str())));
            assert!((size_node.numeric_value().unwrap() - f64::from(expected_size)).abs() < 1e-3);
            assert!((str_node.numeric_value().unwrap() - f64::from(expected_str)).abs() < 1e-3);

            let pt = ReproHarness::center(sliders[1].0);
            h.now += 10 * MS;
            let down = h.host.dispatch_pointer_for_scene(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Down, pt, vp, h.now), scene_seq, None);
            assert!(down.consumed && down.ui_actions().next().is_none() && !h.host.has_pointer_capture());
            h.now += 10 * MS;
            let mv = h.host.dispatch_pointer_for_scene(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Move, [pt[0], pt[1] - 40.0], vp, h.now), scene_seq, None);
            assert!(mv.ui_actions().next().is_none());
            h.now += 10 * MS;
            let up = h.host.dispatch_pointer_for_scene(PointerEvent::mouse(ctk::MouseButton::Primary, PointerPhase::Up, [pt[0], pt[1] - 40.0], vp, h.now), scene_seq, None);
            assert!(up.ui_actions().next().is_none() && !h.host.has_pointer_capture());
            assert_eq!(h.notice_text(), None);
        }
    };

    check_dimmed_matches_live(&mut h, 14.0, "14", 0.70, "70", "pencil-default");

    h.session.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    h.session.dispatch(UiAction::SetBrushSize { value: 42.0 }).unwrap();
    h.session.dispatch(UiAction::SetBrushStrength { value: 0.55 }).unwrap();
    h.publish();
    h.settle();
    check_dimmed_matches_live(&mut h, 42.0, "42", 0.55, "55", "pencil-edited");

    for (tag, preset) in [
        ("paintbrush", DefaultBrushPreset::Paintbrush),
        ("watercolor", DefaultBrushPreset::WatercolorWash),
        ("liquify", DefaultBrushPreset::LiquifyPush),
    ] {
        h.session.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
        h.publish();
        h.settle();
        let live_sz = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).expect(tag).field.clone();
        let live_st = h.snap.controls.resolve_toolbar_slider(ToolbarNumericBinding::BrushStrength).expect(tag).field.clone();
        let sz_num = live_sz.numeric.compact_value(f64::from(live_sz.value));
        let st_num = live_st.numeric.compact_value(f64::from(live_st.value));
        check_dimmed_matches_live(&mut h, live_sz.value, &sz_num, live_st.value, &st_num, tag);
    }

    h.session.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::ClearWater as u32 }).unwrap();
    h.publish();
    h.settle();
    h.apply_user([UiAction::Invoke { command: CommandId::Hand }]);
    h.now += MS;
    let (_, cw_hand_inv) = h.host.build_scene_with_inventory(vp, 1.0, Some(false), h.now);
    let cw_sliders: Vec<(Rect, Option<String>)> = cw_hand_inv.panels[&panel_key].elements.iter()
        .filter(|e| e.kind == crate::inventory::ElementKind::Slider)
        .map(|e| (Rect::from_array(e.rect), e.text.clone()))
        .collect();
    assert_eq!(cw_sliders.len(), 2, "Clear Water -> Hand keeps both sliders drawn without panicking");
    assert_eq!(cw_sliders[0].1.as_deref(), Some("64 px"));

    let mut phone = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    phone.session.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Pencil as u32 }).unwrap();
    phone.publish();
    phone.settle();
    for cmd in [CommandId::Hand, CommandId::Fill] {
        phone.apply_user([UiAction::Invoke { command: cmd }]);
        phone.now += MS;
        let built = phone.host.build_scene([390.0, 844.0], 1.0, Some(false), phone.now);
        assert_eq!(built.scene.display_list.commands.iter().filter(|c| matches!(c, DrawCmd::GlassRail { .. })).count(), 0);
        assert!(phone.phone_part_rect(PhonePart::Slider(0)).is_none() && phone.phone_part_rect(PhonePart::Slider(1)).is_none());
        assert!(!phone.a11y_has_author("phone-slider-0") && !phone.a11y_has_author("phone-slider-1"));
    }
}

#[test]
fn proof_panel_stale_actions_and_mid_drag_ticks_do_not_mutate_another_document() {
    use layer_core::Document;
    use layer_core::color::{SampleDepth, hdr::SdrRendition};
    use layer_ui::parameter_pad::ParameterDialGeometry;
    use layer_ui::proof_panel::{ProofAction, apply as apply_proof};
    use layer_ui::{CustomizationAction, Panel, ProofMode};
    use crate::{AppOutputOp, SessionCommand};

    let viewport = [1600.0, 1200.0];
    let make_float_session = || {
        let mut document = Document::new(
            layer_core::PortableId::random(),
            64,
            64,
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
        );
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F32;
        let color = document.composition().color;
        let mut session = UiSession::new(
            DummyRenderer { color, telemetry: Default::default() },
            document,
            [1600, 1200],
            Platform::Gtk,
        ).unwrap();
        let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
        let capture = WorkspaceCapture::from_template(&layout).unwrap();
        let _ = session.adopt_workspace(PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session.set_viewport(viewport, [1600, 1200]).unwrap();
        session.dispatch(UiAction::Customize {
            action: CustomizationAction::SetPanelVisible { panel: Panel::Proof, visible: true },
        }).unwrap();
        let group = session.state().workspace.layout.panel_group(Panel::Proof).unwrap();
        session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Proof }).unwrap();
        session.select_proof_mode(ProofMode::Sdr).unwrap();
        session
    };

    let mut doc_a = make_float_session();
    let mut doc_b = make_float_session();
    doc_b.inherit_window_state(&doc_a).unwrap();
    doc_b.select_proof_mode(ProofMode::Sdr).unwrap();
    let non_default = SdrRendition { exposure: 0.5, highlight_color: 0.4, ..Default::default() };
    doc_b.edit_sdr_rendition(ContactPhase::Down, non_default).unwrap();
    doc_b.edit_sdr_rendition(ContactPhase::Up, non_default).unwrap();
    let doc_b_sdr = doc_b.engine().document().output().sdr;
    let doc_b_checkpoint = doc_b.engine().checkpoint();

    let snap_a = apply_host_measurements(&mut doc_a, viewport, 1.0, 1);
    let snap_b = apply_host_measurements(&mut doc_b, viewport, 1.0, 1);
    assert_ne!(snap_a.document.document_file.epoch, snap_b.document.document_file.epoch);

    let mut host = WorkspaceHost::new();
    host.set_reduced_motion(true);
    host.set_proof_texture_ready();
    let mut now = 10 * MS;
    host.update_snapshot(snap_a, now);
    let _ = host.build_scene(viewport, 1.0, Some(true), now);
    host.record_submitted_scene(1);
    host.ack_scene_presented(1);

    let collect_proof = |out: crate::UiEventOutcome| -> Vec<ProofAction> {
        out.ops.into_iter().filter_map(|op| match op {
            AppOutputOp::Action(SessionCommand::Proof(action)) => Some(action),
            _ => None,
        }).collect()
    };
    let send_mouse = |host: &mut WorkspaceHost, now: &mut u64, phase: PointerPhase, pos: [f32; 2], scene_seq: u64| {
        *now += 16 * MS;
        let ev = PointerEvent::mouse(ctk::MouseButton::Primary, phase, pos, viewport, *now).with_device_ns(*now);
        host.dispatch_pointer_for_scene(ev, scene_seq, None)
    };

    let mode_print_rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
        host.latest_layout().parts.with_panel(*hit, |panel, part| {
            (panel == Panel::Proof && matches!(part, PanelPart::ProofMode { mode: ProofMode::Print, .. })).then_some(*r)
        }).flatten()
    }).expect("ProofMode::Print");
    let (dial_rect, dial_size) = host.latest_layout().hits.iter().find_map(|(r, hit)| {
        host.latest_layout().parts.with_panel(*hit, |panel, part| match part {
            PanelPart::ProofDial { size, .. } if panel == Panel::Proof => Some((*r, *size)),
            _ => None,
        }).flatten()
    }).expect("ProofDial");
    let exposure_rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
        host.latest_layout().parts.with_panel(*hit, |panel, part| {
            (panel == Panel::Proof && matches!(part, PanelPart::Slider { .. })).then_some(*r)
        }).flatten()
    }).expect("Exposure slider");

    let geom = ParameterDialGeometry::new(dial_size).unwrap();
    let arc_start = geom.arcs[0].point(0.5);
    let arc_end = geom.arcs[0].point(0.15);
    let dial_start = [dial_rect.x + arc_start[0], dial_rect.y + arc_start[1]];
    let dial_end = [dial_rect.x + arc_end[0], dial_rect.y + arc_end[1]];
    let reset_center = [
        dial_rect.x + geom.reset[0] + geom.reset[2] * 0.5,
        dial_rect.y + geom.reset[1] + geom.reset[3] * 0.5,
    ];
    let slider_start = [exposure_rect.x + exposure_rect.width * 0.25, exposure_rect.y + exposure_rect.height * 0.5];
    let slider_end = [exposure_rect.x + exposure_rect.width * 0.8, exposure_rect.y + exposure_rect.height * 0.5];

    let mut stale_actions = Vec::new();
    let mode_actions: Vec<_> = [PointerPhase::Down, PointerPhase::Up].into_iter()
        .flat_map(|p| collect_proof(send_mouse(&mut host, &mut now, p, ReproHarness::center(mode_print_rect), 1)))
        .collect();
    assert!(mode_actions.iter().any(|a| matches!(a, ProofAction::Mode { mode: ProofMode::Print, .. })), "mode: {mode_actions:?}");
    let dial_actions: Vec<_> = [(PointerPhase::Down, dial_start), (PointerPhase::Move, dial_end), (PointerPhase::Up, dial_end)].into_iter()
        .flat_map(|(p, pos)| collect_proof(send_mouse(&mut host, &mut now, p, pos, 1)))
        .collect();
    assert!(dial_actions.iter().any(|a| matches!(a, ProofAction::Dial { phase: ContactPhase::Up, .. })), "dial: {dial_actions:?}");
    let reset_actions: Vec<_> = [PointerPhase::Down, PointerPhase::Up].into_iter()
        .flat_map(|p| collect_proof(send_mouse(&mut host, &mut now, p, reset_center, 1)))
        .collect();
    assert!(reset_actions.iter().any(|a| matches!(a, ProofAction::Control { part: 3, .. })), "reset: {reset_actions:?}");
    let slider_actions: Vec<_> = [(PointerPhase::Down, slider_start), (PointerPhase::Move, slider_end), (PointerPhase::Up, slider_end)].into_iter()
        .flat_map(|(p, pos)| collect_proof(send_mouse(&mut host, &mut now, p, pos, 1)))
        .collect();
    assert!(slider_actions.iter().any(|a| matches!(a, ProofAction::Number { .. })), "slider: {slider_actions:?}");
    stale_actions.extend(mode_actions);
    stale_actions.extend(dial_actions);
    stale_actions.extend(reset_actions);
    stale_actions.extend(slider_actions);

    let down_before_switch = collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Down, dial_start, 1));
    assert!(!down_before_switch.is_empty());
    now += 16 * MS;
    host.update_snapshot(snap_b, now);
    let mv_after_switch = collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Move, dial_end, 1));
    let up_after_switch = collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Up, dial_end, 1));
    assert!(mv_after_switch.is_empty(), "mid-drag dial move after document epoch switch must not emit proof actions: {mv_after_switch:?}");
    assert!(up_after_switch.is_empty(), "mid-drag dial release after document epoch switch must not emit proof actions: {up_after_switch:?}");

    stale_actions.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Down, ReproHarness::center(mode_print_rect), 1)));
    stale_actions.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Up, ReproHarness::center(mode_print_rect), 1)));

    for action in stale_actions {
        apply_proof(&mut doc_b, action).unwrap();
    }
    assert_eq!(doc_b.proof_panel_mode(), ProofMode::Sdr);
    assert_eq!(doc_b.engine().document().output().sdr, doc_b_sdr);
    assert_eq!(doc_b.engine().checkpoint(), doc_b_checkpoint);

    now += 16 * MS;
    let _ = host.build_scene(viewport, 1.0, Some(true), now);
    host.record_submitted_scene(2);
    host.ack_scene_presented(2);
    let mut live_actions = Vec::new();
    live_actions.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Down, dial_start, 2)));
    live_actions.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Move, dial_end, 2)));
    live_actions.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Up, dial_end, 2)));
    live_actions.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Down, ReproHarness::center(mode_print_rect), 2)));
    live_actions.extend(collect_proof(send_mouse(&mut host, &mut now, PointerPhase::Up, ReproHarness::center(mode_print_rect), 2)));
    assert!(live_actions.len() >= 4);
    for action in live_actions {
        apply_proof(&mut doc_b, action).unwrap();
    }
    assert_eq!(doc_b.proof_panel_mode(), ProofMode::Print);
    assert_ne!(doc_b.engine().document().output().sdr, doc_b_sdr);
    assert_ne!(doc_b.engine().checkpoint(), doc_b_checkpoint);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DoubleClickPlace { Toolbar, TitleBar, Phone(WorkspacePreset) }

fn double_click_harness(controls: &[layer_ui::ToolbarControl], place: DoubleClickPlace, viewport: [f32; 2], setup: impl IntoIterator<Item = UiAction>) -> (ReproHarness, Vec<[f32; 2]>) {
    use layer_ui::{HeaderItem, HeaderZone, PhoneTileKind};
    let (platform, preset) = match place {
        DoubleClickPlace::Phone(preset) => (Platform::Android, preset),
        _ => (Platform::Gtk, WorkspacePreset::Illustrator),
    };
    let mut h = ReproHarness::new(platform, viewport, preset);
    let mut ws = h.session.state().workspace.clone();
    match place {
        DoubleClickPlace::Toolbar => { ws.layout.add_toolbar(None, "Double click", controls).unwrap(); }
        DoubleClickPlace::TitleBar => { ws.layout.header.add(HeaderZone::Right, None, &controls.iter().map(|&control| HeaderItem::Tool { control }).collect::<Vec<_>>()).unwrap(); }
        DoubleClickPlace::Phone(preset) => ws.layout.insert_phone_tools(preset, None, controls).unwrap(),
    }
    h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
    h.apply_user(setup);
    h.present(1);
    let state = h.session.state();
    let layout = h.host.latest_layout();
    let point = |control| ReproHarness::center(layout.hits.iter().find_map(|(r, hit)| match place {
        DoubleClickPlace::Toolbar => layout.parts.with_panel(*hit, |_, part| matches!(part, PanelPart::ToolbarTile { control: c, .. } if *c == control).then_some(*r)).flatten(),
        DoubleClickPlace::TitleBar => matches!(layout.parts.header(*hit), Some(crate::header::HeaderPart::Item { id, .. })
            if state.workspace.layout.header.entries().any(|e| e.id == id && e.item == HeaderItem::Tool { control })).then_some(*r),
        DoubleClickPlace::Phone(_) => matches!(layout.parts.phone(*hit), Some(PhonePart::Tile(id))
            if state.effective_phone_grid().tiles.iter().any(|t| t.id == id && t.kind == PhoneTileKind::Control(control))).then_some(*r),
    }).unwrap_or_else(|| panic!("{control:?} on {place:?}")));
    let points = controls.iter().map(|&control| point(control)).collect();
    (h, points)
}

fn double_click_source(place: DoubleClickPlace, touch: u64) -> PointerSource {
    match place {
        DoubleClickPlace::Phone(_) => PointerSource::Touch { id: touch },
        _ => PointerSource::Mouse { button: ctk::MouseButton::Primary },
    }
}

#[test]
fn every_declared_tool_double_click_runs_on_toolbar_tiles_title_bar_items_and_phone_tiles() {
    use layer_ui::{LayerCanvasTool, ToolbarControl};
    let command = |command| ToolbarControl::Command { command };
    let places = [DoubleClickPlace::Toolbar, DoubleClickPlace::TitleBar]
        .into_iter().chain(WorkspacePreset::ALL.map(DoubleClickPlace::Phone));
    for place in places {
        for control in [command(CommandId::Hand), command(CommandId::Zoom), command(CommandId::RotateView), ToolbarControl::ColorPicker, command(CommandId::Eyedropper)] {
            for (on, presented_between) in [(false, false), (false, true), (true, false), (true, true)] {
                let viewport = if matches!(place, DoubleClickPlace::Phone(_)) { [390.0, 844.0] } else { [1440.0, 960.0] };
                let start = match control {
                    ToolbarControl::Command { command } => UiAction::Invoke { command },
                    _ => UiAction::ColorPicker { action: layer_ui::ColorPickerAction::Toggle },
                };
                let setup = [UiAction::SetZoom { zoom: 3.1 }, UiAction::SetRotation { rotation: 0.5 }].into_iter().chain(on.then_some(start));
                let (mut h, points) = double_click_harness(&[control], place, viewport, setup);
                let pt = points[0];
                let on_tool = on.then(|| h.session.state().layer_tools.tool);
                for a in h.tap_scene(double_click_source(place, 1), pt, 1) { h.dispatch_user(a); }
                let first_tool = on_tool.unwrap_or(h.session.state().layer_tools.tool);
                let seq = if presented_between { h.publish(); h.present(2); 2 } else { 1 };
                h.now += 80 * MS;
                let second = h.tap_scene(double_click_source(place, 2), pt, seq);
                assert!(second.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::DoubleTap { .. } })), "{control:?} on {place:?}: {second:?}");
                for a in second { h.dispatch_user(a); }
                let state = h.session.state();
                let ran = match first_tool {
                    LayerCanvasTool::Hand => state.camera.zoom < 2.5,
                    LayerCanvasTool::Zoom => (state.camera.zoom - 1.0).abs() < POLICY_EPS_SMALL,
                    LayerCanvasTool::RotateView => state.camera.rotation.abs() < POLICY_EPS_SMALL,
                    tool => tool.picks_color() && state.layer_tools.tool.picks_color() && state.customization.drawer.is_some(),
                };
                assert!(ran, "{control:?} on {place:?} (on: {on}, presented between: {presented_between}): the double click after {first_tool:?} must run, got tool {:?}, zoom {}, rotation {}, drawer {:?}",
                    state.layer_tools.tool, state.camera.zoom, state.camera.rotation, state.customization.drawer.as_ref().map(|d| d.anchor));
            }
        }
    }
}

#[test]
fn a_double_click_pairs_only_with_its_own_tile_as_the_first_click_left_it() {
    use layer_ui::{DrawerAnchor, HeaderItem, ToolbarControl};
    let eyedropper = ToolbarControl::Command { command: CommandId::Eyedropper };
    let hand = ToolbarControl::Command { command: CommandId::Hand };
    let mouse = double_click_source(DoubleClickPlace::TitleBar, 0);

    let desktop = [1440.0, 960.0];
    let (mut h, points) = double_click_harness(&[eyedropper, hand], DoubleClickPlace::TitleBar, desktop, [UiAction::SetZoom { zoom: 3.1 }]);
    let pt = points[0];
    let hand_id = h.session.state().workspace.layout.header.entries().find(|e| e.item == HeaderItem::Tool { control: hand }).unwrap().id;
    for a in h.tap_scene(mouse, pt, 1) { h.dispatch_user(a); }
    assert!(h.session.state().layer_tools.tool.picks_color());
    h.publish();
    let offers = h.snap.controls.surface(ControlSurface::WorkspaceTiles).unwrap();
    let raw = UiAction::ActivateHeaderItem { id: hand_id };
    let double = UiAction::DoubleClickTool { control: hand };
    let forged = ControlInput::double_tap(
        offers.find_tile_double_click(DrawerAnchor::Header { id: hand_id }, &double).unwrap(),
        double,
        Some(ControlInput::Activate { source: offers.find_action(&raw).unwrap(), action: Box::new(raw) }),
    );
    h.dispatch_user(forged);
    assert!(!h.session.state().layer_tools.tool.picks_color(), "a double click on another tile is a single click, which ends picking");
    assert!((h.session.state().camera.zoom - 3.1).abs() < POLICY_EPS_MED, "Hand must not fit the canvas, got {}", h.session.state().camera.zoom);

    let (mut h, points) = double_click_harness(&[eyedropper], DoubleClickPlace::TitleBar, desktop, []);
    let pt = points[0];
    for a in h.tap_scene(mouse, pt, 1) { h.dispatch_user(a); }
    h.apply_user([UiAction::Invoke { command: CommandId::Brush }]);
    h.present(2);
    h.now += 80 * MS;
    let second = h.tap_scene(mouse, pt, 2);
    assert!(second.iter().any(|a| matches!(a, UiAction::Control { input: ControlInput::DoubleTap { .. } })), "{second:?}");
    for a in second { h.dispatch_user(a); }
    assert!(h.session.state().layer_tools.tool.picks_color(), "the unpaired second click picks the Eyedropper again");
    assert!(h.session.state().customization.drawer.is_none(), "a tile changed by something other than the first click must not pair");
}

#[test]
fn every_tool_list_row_selects_its_tool_from_tile_drawers_and_the_tool_set_panel() {
    use crate::brush_library::LibraryItem;
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui_kit::components::form::FormTarget;
    let selected = |snap: &UiSnapshot, raw: &UiAction| {
        let b = &snap.brush;
        [&b.tool_set, &b.tool_panels.tools, &b.tool_panels.brush_sets, &b.tool_panels.sculpt_sets].into_iter()
            .flat_map(|v| v.groups.iter().chain(&v.subtools))
            .chain(snap.brush_settings.as_deref().and_then(|v| v.drawer_picker.as_deref()).into_iter().flat_map(|p| p.rows.iter().map(|r| &r.item)))
            .any(|item| item.selected && (&item.action == raw || item.tap_action() == raw))
    };
    let rows = |h: &ReproHarness| -> Vec<(UiAction, ctk_scene::Rect)> {
        let layout = h.host.latest_layout();
        layout.hits.iter().filter(|(rect, hit)| layout.hits.routed_hit_scrolled(ReproHarness::center(**rect), &[]).is_some_and(|(r, _)| r.target == **hit)).filter_map(|(rect, hit)| {
            let action = match layout.parts.panel(*hit) {
                Some((_, PanelPart::ToolChoice { action, .. })) => action,
                Some((layer_ui::Panel::Brushes | layer_ui::Panel::Tools | layer_ui::Panel::BrushSets | layer_ui::Panel::SculptSets, PanelPart::Action { action, .. })) => action,
                _ => match layout.parts.form_part(*hit) {
                    Some(part) if part.target == FormTarget::Activate => match part.item {
                        DialogItem::Brush(BrushItem::Library(LibraryItem::ToolRow(variant))) => h.snap.brush_settings.as_deref()?.drawer_picker.as_deref()?.rows.iter()
                            .find(|r| matches!(&r.item.action, UiAction::ChooseToolVariant { variant: v, .. } if *v == variant))?.item.action.clone(),
                        _ => return None,
                    },
                    _ => return None,
                },
            };
            Some((unwrap_control_inner(&action).clone(), *rect))
        }).filter(|(raw, _)| *raw != UiAction::ToggleOtherBrushes).collect()
    };
    let tool = |h: &ReproHarness| {
        let s = h.session.state();
        format!("{:?}", (s.layer_tools.tool, s.layer_tools.balloon_shape, s.brush.tool, s.brush.preset, s.color_picker.style))
    };
    for (platform, viewport) in [(Platform::Gtk, [1440.0, 900.0]), (Platform::Android, [390.0, 844.0])] {
        let source = if viewport[0] < 600.0 { PointerSource::Touch { id: 90 } } else { PointerSource::Mouse { button: ctk::MouseButton::Primary } };
        for preset in WorkspacePreset::ALL {
            let make = || {
                let mut h = ReproHarness::new(platform, viewport, preset);
                let pickers = [layer_ui::ToolbarControl::Command { command: CommandId::Eyedropper }, layer_ui::ToolbarControl::ColorPicker];
                let mut ws = h.session.state().workspace.clone();
                if h.session.phone_layout().is_some() {
                    ws.layout.insert_phone_tools(preset, None, &pickers).unwrap();
                } else {
                    for control in pickers {
                        ws.layout.header.add(layer_ui::HeaderZone::Left, None, &[layer_ui::HeaderItem::Tool { control }]).unwrap();
                    }
                }
                h.session.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
                h.snap = apply_host_measurements(&mut h.session, viewport, 1.0, 1);
                h.publish();
                h.settle();
                h
            };
            let h = make();
            let layout = h.host.latest_layout();
            let mut openers: Vec<(UiAction, Option<UiAction>)> = Vec::new();
            for (_, hit) in layout.hits.iter() {
                let opener = match (layout.parts.phone(*hit), layout.parts.panel(*hit)) {
                    (Some(PhonePart::Tile(id)), _) => h.snap.phone_bar.as_ref().and_then(|b| b.tiles.iter().find(|t| t.id == id)).and_then(|t| t.tile.as_ref())
                        .filter(|v| !v.menu).map(|v| (UiAction::Phone { action: layer_ui::PhoneAction::ActivateTile { id } }, v.has_variants, v.double_click.clone())),
                    (_, Some((panel, PanelPart::ToolbarTile { tile_id, control }))) => h.snap.toolbar_tile(panel, tile_id, control)
                        .filter(|v| !v.menu).map(|v| (UiAction::ActivateTile { panel, tile: tile_id }, v.has_variants, v.double_click.clone())),
                    _ => None,
                };
                if let Some((action, _, double)) = opener.filter(|(_, variants, double)| *variants || double.is_some()) {
                    openers.push((action, double));
                }
            }
            openers.extend(h.snap.header_items.iter().filter(|v| !v.menu && (v.has_variants || v.double_click.is_some()))
                .map(|v| (UiAction::ActivateHeaderItem { id: v.id }, v.double_click.clone())));
            openers.dedup();
            let mut done: Vec<UiAction> = Vec::new();
            for (tile, double) in openers {
                let mut h = make();
                loop {
                    if h.session.state().customization.drawer.is_none() {
                        for action in [Some(tile.clone()), double.clone().or_else(|| Some(tile.clone()))].into_iter().flatten() {
                            if h.session.state().customization.drawer.is_none() { let _ = h.session.dispatch(action); }
                        }
                        h.publish();
                        h.settle();
                    }
                    let Some((raw, rect)) = rows(&h).into_iter().find(|(raw, _)| !done.contains(raw) && !selected(&h.snap, raw)) else { break };
                    done.push(raw.clone());
                    let before = tool(&h);
                    h.present(h.seq);
                    let seq = h.seq;
                    let actions = h.tap_scene(source, ReproHarness::center(rect), seq);
                    assert!(!actions.is_empty(), "{platform:?} {preset:?} {tile:?}: row {raw:?} emits nothing");
                    for action in actions {
                        assert_eq!(h.session.dispatch_user_action(action.clone()).map(drop), Ok(()), "{platform:?} {preset:?} {tile:?}: row {raw:?} sent {action:?}");
                    }
                    h.publish();
                    h.settle();
                    assert_eq!(h.notice_text(), None, "{platform:?} {preset:?} {tile:?}: row {raw:?}");
                    assert_ne!(tool(&h), before, "{platform:?} {preset:?} {tile:?}: row {raw:?} must select its tool");
                }
            }
            assert!(done.iter().any(|a| matches!(a, UiAction::ColorPicker { .. })), "{platform:?} {preset:?}: the picker rows were reached: {done:?}");
        }
    }
}

fn dispatch_and_apply(h: &mut ReproHarness, ev: PointerEvent) -> Vec<UiAction> {
    let out = h.host.dispatch_pointer(ev);
    let actions: Vec<UiAction> = out.into_ui_actions().collect();
    for action in &actions {
        h.session.dispatch_user_action(action.clone()).unwrap_or_else(|e| panic!("dispatch {action:?}: {e:?}"));
    }
    actions
}

fn routing_mouse(h: &mut ReproHarness, phase: PointerPhase, pos: [f32; 2]) -> Vec<UiAction> {
    h.now += 10 * MS;
    let ev = PointerEvent::mouse(ctk::MouseButton::Primary, phase, pos, h.viewport, h.now).with_device_ns(h.now);
    dispatch_and_apply(h, ev)
}

fn routing_touch(h: &mut ReproHarness, id: u64, phase: PointerPhase, pos: [f32; 2]) -> Vec<UiAction> {
    h.now += 10 * MS;
    let ev = PointerEvent::from_source(PointerSource::Touch { id }, phase, pos, h.viewport, h.now).with_device_ns(h.now);
    dispatch_and_apply(h, ev)
}

fn sync_repro_host(h: &mut ReproHarness) {
    let ack = h.host.next_action_seq();
    h.publish_ack(ack);
    h.settle();
}

fn release_both(h: &mut ReproHarness, mouse_first: bool, mouse_at: [f32; 2], touch_at: [f32; 2]) {
    if mouse_first { routing_mouse(h, PointerPhase::Up, mouse_at); }
    routing_touch(h, 1, PointerPhase::Up, touch_at);
    if !mouse_first { routing_mouse(h, PointerPhase::Up, mouse_at); }
    sync_repro_host(h);
    assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "mouse_first={mouse_first}: a released control is still held");
}

fn escape(h: &mut ReproHarness) {
    let key = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };
    h.now += 10 * MS;
    for action in h.host.key_event(&key, h.now).into_ui_actions() { h.session.dispatch_user_action(action).unwrap(); }
    h.publish();
    h.settle();
}

fn header_points(h: &ReproHarness, find: impl Fn(&crate::header::HeaderPart) -> bool) -> Vec<[f32; 2]> {
    let layout = h.host.latest_layout();
    layout.hits.iter().filter(|(_, hit)| layout.parts.header(**hit).is_some_and(|part| find(&part))).map(|(r, _)| ReproHarness::center(*r)).collect()
}

fn finger_drag(h: &mut ReproHarness, from: [f32; 2], to: [f32; 2]) {
    routing_touch(h, 2, PointerPhase::Down, from);
    routing_touch(h, 2, PointerPhase::Move, to);
    routing_touch(h, 2, PointerPhase::Up, to);
    sync_repro_host(h);
    assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "a later drag is still held");
}

fn panel_rect(h: &ReproHarness, find: impl Fn(layer_ui::Panel, &PanelPart, ctk_scene::Rect) -> Option<ctk_scene::Rect>) -> Option<ctk_scene::Rect> {
    let layout = h.host.latest_layout();
    layout.hits.iter().find_map(|(r, hit)| layout.parts.with_panel(*hit, |panel, part| find(panel, part, *r)).flatten())
}

fn form_rect(h: &ReproHarness, item: crate::dialogs::DialogItem, target: layer_ui_kit::components::form::FormTarget) -> Option<ctk_scene::Rect> {
    let layout = h.host.latest_layout();
    layout.hits.iter().find_map(|(r, hit)| layout.parts.form_part(*hit).is_some_and(|form| form.item == item && form.target == target).then_some(*r))
}

fn toolbar_tile_point(h: &ReproHarness) -> [f32; 2] {
    ReproHarness::center(panel_rect(h, |panel, part, r| matches!(part, PanelPart::ToolbarTile { control, .. }
        if panel == layer_ui::Panel::Toolbar && layer_ui::BubbleSource::tears_without_hold(*control)).then_some(r)).expect("a toolbar tile that tears off"))
}

#[test]
fn routing_color_wheel_and_a_toolbar_tile_pull() {
    for mouse_first in [true, false] {
        let mut h = ReproHarness::new(Platform::Gtk, [1600.0, 1000.0], WorkspacePreset::Illustrator);
        if let Some(group) = h.session.state().workspace.layout.panel_group(layer_ui::Panel::Color) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: layer_ui::Panel::Color });
        }
        sync_repro_host(&mut h);
        let wheel = panel_rect(&h, |_, part, r| match part {
            PanelPart::ColorWheelStage { wheel, .. } => Some(wheel.translate(r.x, r.y)),
            _ => None,
        }).expect("color wheel");
        let ([cx, cy], reach) = (ReproHarness::center(wheel), wheel.width * 0.15);
        let ([w0, w1], tile) = ([[cx + reach, cy - reach], [cx - reach, cy + reach]], toolbar_tile_point(&h));

        routing_mouse(&mut h, PointerPhase::Down, w0);
        routing_mouse(&mut h, PointerPhase::Move, w1);
        routing_touch(&mut h, 1, PointerPhase::Down, tile);
        let pulled = [tile[0], tile[1] + 30.0];
        routing_touch(&mut h, 1, PointerPhase::Move, pulled);
        release_both(&mut h, mouse_first, w1, pulled);

        let before = h.session.state().brush.color;
        finger_drag(&mut h, w0, w0);
        assert_ne!(h.session.state().brush.color, before, "mouse_first={mouse_first}: the wheel no longer takes a finger");
    }
}

#[test]
fn routing_divider_and_a_finger_dragging_a_button_beside_it() {
    for mouse_first in [true, false] {
        let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 720.0], WorkspacePreset::Illustrator);
        let edge = |h: &ReproHarness| h.host.target_rect(crate::TargetQuery::RightColumnEdge).expect("right column edge");
        let start = edge(&h);
        let [x, y] = ReproHarness::center(start);
        routing_mouse(&mut h, PointerPhase::Down, [x, y]);
        routing_mouse(&mut h, PointerPhase::Move, [x - 40.0, y]);
        sync_repro_host(&mut h);
        let held = edge(&h);
        assert!(held.x < start.x - 20.0, "the mouse drags the divider");

        let layout = h.host.latest_layout();
        let button = (held.y as usize..held.max_y() as usize).step_by(4).flat_map(|y| (1..20).map(move |dx| [held.max_x() + dx as f32, y as f32]))
            .find(|at| layout.hits.routed_hit_scrolled(*at, &[]).is_some_and(|(hit, _)| matches!(layout.parts.panel(hit.target),
                Some((_, PanelPart::Action { .. } | PanelPart::CircleAction { .. } | PanelPart::LocalButton { .. } | PanelPart::LayerBlendButton { .. } | PanelPart::LayerFooterMore { .. })))))
            .expect("a button beside the divider");
        let dragged = [button[0] - 30.0, button[1]];
        routing_touch(&mut h, 1, PointerPhase::Down, button);
        routing_touch(&mut h, 1, PointerPhase::Move, [button[0] - 15.0, button[1]]);
        routing_touch(&mut h, 1, PointerPhase::Move, dragged);
        for _ in 0..6 { h.now += 16 * MS; h.settle(); }
        assert_eq!(edge(&h).x, held.x, "mouse_first={mouse_first}: a finger moved the divider the mouse holds");
        release_both(&mut h, mouse_first, [x - 40.0, y], dragged);

        let from = ReproHarness::center(edge(&h));
        finger_drag(&mut h, from, [from[0] + 30.0, from[1]]);
        assert!(edge(&h).x > held.x + 10.0, "mouse_first={mouse_first}: the divider no longer takes a finger");
    }
}

#[test]
fn routing_divider_and_a_long_pressed_toolbar_tile() {
    for mouse_first in [true, false] {
        let mut h = ReproHarness::new(Platform::Gtk, [1440.0, 720.0], WorkspacePreset::Illustrator);
        let [x, y] = ReproHarness::center(h.host.target_rect(crate::TargetQuery::RightColumnEdge).expect("right column edge"));
        let tile = toolbar_tile_point(&h);
        routing_touch(&mut h, 1, PointerPhase::Down, [x, y]);
        routing_touch(&mut h, 1, PointerPhase::Move, [x - 40.0, y]);
        routing_mouse(&mut h, PointerPhase::Down, tile);
        h.now = h.host.next_timer_ns().expect("a long press timer");
        let _ = h.host.tick_timers(h.now);
        let moved = [tile[0] + 30.0, tile[1] + 30.0];
        let taken = routing_mouse(&mut h, PointerPhase::Move, moved);
        assert!(taken.is_empty(), "mouse_first={mouse_first}: a long press took over the held divider: {taken:?}");
        release_both(&mut h, mouse_first, moved, [x - 40.0, y]);
    }
}

#[test]
fn routing_library_row_swipe_and_a_click_on_search() {
    use crate::{brush_library::LibraryItem, brush_settings::BrushItem, dialogs::DialogItem};
    use layer_ui_kit::components::form::FormTarget;
    let item = |item| DialogItem::Brush(BrushItem::Library(item));

    let mut h = ReproHarness::new(Platform::Gtk, [1400.0, 900.0], WorkspacePreset::Painter);
    h.session.dispatch(UiAction::Invoke { command: CommandId::BrushLibrary }).unwrap();
    sync_repro_host(&mut h);
    let rows: Vec<_> = h.snap.brush_settings.as_ref().unwrap().library.as_ref().unwrap().brushes.iter().take(2).map(|row| row.id).collect();
    let row = |h: &ReproHarness, id| ReproHarness::center(form_rect(h, item(LibraryItem::Brush(id)), FormTarget::Activate).expect("brush row"));
    let toggle = ReproHarness::center(form_rect(&h, DialogItem::Brush(BrushItem::SearchToggle), FormTarget::Activate).expect("search button"));
    routing_mouse(&mut h, PointerPhase::Down, toggle);
    routing_mouse(&mut h, PointerPhase::Up, toggle);
    sync_repro_host(&mut h);
    let search = ReproHarness::center(form_rect(&h, item(LibraryItem::Search), FormTarget::Field).expect("search field"));

    let [x, y] = row(&h, rows[0]);
    routing_touch(&mut h, 1, PointerPhase::Down, [x, y]);
    routing_touch(&mut h, 1, PointerPhase::Move, [x - 50.0, y]);
    routing_touch(&mut h, 1, PointerPhase::Move, [x - 90.0, y]);
    routing_mouse(&mut h, PointerPhase::Down, search);
    release_both(&mut h, true, search, [x - 90.0, y]);
    assert!(form_rect(&h, item(LibraryItem::BrushSwipeAction(rows[0], 0)), FormTarget::Activate).is_some(), "the finger's swipe opens its row");

    let [x, y] = row(&h, rows[1]);
    finger_drag(&mut h, [x, y], [x - 90.0, y]);
    assert!(form_rect(&h, item(LibraryItem::BrushSwipeAction(rows[1], 0)), FormTarget::Activate).is_some(), "the next row still swipes");
}

#[test]
fn routing_a_tool_drag_ends_after_its_picker_closed() {
    use crate::dialogs::DialogItem;
    use layer_ui::{CustomizationAction, PhoneAction};
    use layer_ui_kit::components::form::FormTarget;

    let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Illustrator);
    let pick = |h: &mut ReproHarness| {
        h.session.dispatch(UiAction::Phone { action: PhoneAction::InsertTools { before: None, adoption_serial: None } }).unwrap();
        let picker = h.session.tool_picker().unwrap();
        h.session.dispatch(UiAction::Customize { action: CustomizationAction::PickerSelect { id: picker.id, control: picker.choices[0].control, selected: true } }).unwrap();
        sync_repro_host(h);
        let index = h.snap.tool_picker.as_ref().unwrap().phone_preview.as_ref().unwrap().insert_index;
        let tile = |target| ReproHarness::center(form_rect(h, DialogItem::ToolPreview, target).expect("a preview tile"));
        (tile(FormTarget::Grip(index)), tile(FormTarget::Option(0)))
    };
    let (tool, first) = pick(&mut h);
    routing_mouse(&mut h, PointerPhase::Down, tool);
    routing_mouse(&mut h, PointerPhase::Move, first);
    escape(&mut h);
    assert!(h.snap.tool_picker.is_none() && h.host.has_pointer_capture(), "the picker closes under a held tool");
    escape(&mut h);
    routing_mouse(&mut h, PointerPhase::Up, first);

    let (tool, first) = pick(&mut h);
    routing_mouse(&mut h, PointerPhase::Down, tool);
    routing_mouse(&mut h, PointerPhase::Move, first);
    let dropped = routing_mouse(&mut h, PointerPhase::Up, first);
    assert!(dropped.iter().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::PickerInsertBefore { .. } })), "the next picker's tools no longer move: {dropped:?}");
}

#[test]
fn routing_a_curve_drag_left_by_a_closed_calibration_does_not_block_the_next() {
    use crate::{calibration::CalibrationItem, dialogs::DialogItem, header::HeaderPart};
    use layer_ui_kit::components::form::FormTarget;

    let mut h = ReproHarness::new(Platform::Gtk, [1400.0, 900.0], WorkspacePreset::Painter);
    let open = |h: &mut ReproHarness| {
        h.session.dispatch(UiAction::Invoke { command: CommandId::PenPressure }).unwrap();
        sync_repro_host(h);
        ReproHarness::center(form_rect(h, DialogItem::Calibration(CalibrationItem::Curve), FormTarget::Surface).expect("pressure curve"))
    };
    let [x, y] = open(&mut h);
    routing_mouse(&mut h, PointerPhase::Down, [x, y]);
    assert!(!routing_mouse(&mut h, PointerPhase::Move, [x + 10.0, y - 20.0]).is_empty(), "the mouse drags the curve");
    escape(&mut h);
    assert!(h.snap.pressure_calibration.is_none(), "Escape closes the calibration");
    let menu = header_points(&h, |part| matches!(part, HeaderPart::MenuButton(_)))[0];
    routing_touch(&mut h, 1, PointerPhase::Down, menu);
    routing_touch(&mut h, 1, PointerPhase::Up, menu);
    routing_mouse(&mut h, PointerPhase::Up, [x + 10.0, y - 20.0]);
    h.host.close_menu_popup();

    let [x, y] = open(&mut h);
    let mut taken = routing_touch(&mut h, 2, PointerPhase::Down, [x, y]);
    taken.extend(routing_touch(&mut h, 2, PointerPhase::Move, [x + 10.0, y - 20.0]));
    assert!(!taken.is_empty(), "the next calibration's curve no longer takes a finger");
}

#[test]
fn routing_a_title_bar_item_lifts_before_the_last_drop_is_confirmed() {
    let mut h = ReproHarness::new(Platform::Gtk, [1400.0, 800.0], WorkspacePreset::Illustrator);
    h.session.dispatch(layer_ui::HeaderAction::Edit { editing: true }.action()).unwrap();
    sync_repro_host(&mut h);
    let chips = header_points(&h, |part| matches!(part, crate::header::HeaderPart::EditorChip(_)));
    let bar = h.host.latest_layout().header_geometry.as_ref().unwrap().zones[1];
    let bar = [bar.x + bar.width * 0.5, bar.y + bar.height * 0.5];
    let drag = |h: &mut ReproHarness, id, from: [f32; 2]| {
        routing_touch(h, id, PointerPhase::Down, from);
        routing_touch(h, id, PointerPhase::Move, [from[0], from[1] - 30.0]);
        routing_touch(h, id, PointerPhase::Move, bar);
        routing_touch(h, id, PointerPhase::Up, bar)
    };
    assert!(!drag(&mut h, 1, chips[0]).is_empty(), "the first item drops on the title bar");
    assert!(!drag(&mut h, 2, chips[1]).is_empty(), "the second item no longer lifts");
}

#[test]
fn routing_a_second_press_on_a_held_calibration_grip_moves_nothing() {
    use crate::{calibration::CalibrationItem, dialogs::DialogItem};
    use layer_ui_kit::components::form::FormTarget;

    for mouse_first in [true, false] {
        let mut h = ReproHarness::new(Platform::Android, [390.0, 844.0], WorkspacePreset::Painter);
        h.session.dispatch(UiAction::Invoke { command: CommandId::PenPressure }).unwrap();
        sync_repro_host(&mut h);
        let [x, y] = ReproHarness::center(form_rect(&h, DialogItem::Calibration(CalibrationItem::Grip), FormTarget::Activate).expect("calibration grip"));
        routing_touch(&mut h, 1, PointerPhase::Down, [x, y]);
        routing_touch(&mut h, 1, PointerPhase::Move, [x, y - 6.0]);
        let mut actions = routing_mouse(&mut h, PointerPhase::Down, [x, y]);
        actions.extend(routing_mouse(&mut h, PointerPhase::Move, [x, y - 30.0]));
        assert!(actions.is_empty(), "mouse_first={mouse_first}: the held grip took a second press: {actions:?}");
        release_both(&mut h, mouse_first, [x, y - 30.0], [x, y - 6.0]);
    }
}

#[test]
fn routing_layers_opacity_and_brush_settings_size() {
    use layer_ui::{CustomizationAction, Panel, PanelControl};

    for release_mouse_first in [true, false] {
        let vp = [1600.0, 1000.0];
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.session.dispatch(UiAction::Customize { action: CustomizationAction::ShowAllControls { panel: Panel::Brushes } }).unwrap();
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Layers) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Layers });
        }
        sync_repro_host(&mut h);
        let layer_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, part| match part {
                PanelPart::Slider { id: crate::SliderId::LayerOpacity(_), track_offset, .. }
                    if panel == Panel::Layers => Some(track_offset.translate(r.x, r.y)),
                _ => None,
            }).flatten()
        }).expect("Layers Opacity slider");
        let brush_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, part| match part {
                PanelPart::Slider { id: crate::SliderId::Configuration(PanelControl::BrushSize), track_offset, .. }
                    if panel == Panel::Brushes => Some(track_offset.translate(r.x, r.y)),
                _ => None,
            }).flatten()
        }).expect("expanded Brushes Size slider");

        let l0 = [layer_r.x + layer_r.width * 0.80, layer_r.y + layer_r.height * 0.5];
        let l1 = [layer_r.x + layer_r.width * 0.30, l0[1]];
        let l2 = [layer_r.x + layer_r.width * 0.60, l0[1]];
        let b0 = [brush_r.x + brush_r.width * 0.25, brush_r.y + brush_r.height * 0.5];
        let b1 = [brush_r.x + brush_r.width * 0.75, b0[1]];
        let initial_opacity = h.session.state().layers.iter().find(|l| l.editing).unwrap().opacity;
        let initial_size = h.session.state().brush.diameter;

        routing_mouse(&mut h, PointerPhase::Down, l0);
        routing_mouse(&mut h, PointerPhase::Move, l1);
        routing_touch(&mut h, 1, PointerPhase::Down, b0);
        routing_touch(&mut h, 1, PointerPhase::Move, b1);
        release_both(&mut h, release_mouse_first, l1, b1);
        let after_opacity = h.session.state().layers.iter().find(|l| l.editing).unwrap().opacity;
        let after_size = h.session.state().brush.diameter;
        assert!((after_opacity - initial_opacity).abs() > 0.05, "release_mouse_first={release_mouse_first}: opacity unchanged ({initial_opacity} -> {after_opacity})");
        assert!((after_size - initial_size).abs() > 1.0, "release_mouse_first={release_mouse_first}: size unchanged ({initial_size} -> {after_size})");

        routing_touch(&mut h, 2, PointerPhase::Down, l2);
        routing_touch(&mut h, 2, PointerPhase::Move, l0);
        routing_touch(&mut h, 2, PointerPhase::Up, l0);
        sync_repro_host(&mut h);
        assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "release_mouse_first={release_mouse_first}: follow-up left held");
        let follow_opacity = h.session.state().layers.iter().find(|l| l.editing).unwrap().opacity;
        assert!((follow_opacity - after_opacity).abs() > 0.05, "release_mouse_first={release_mouse_first}: follow-up finger on opacity failed ({after_opacity} -> {follow_opacity})");
    }
}

#[test]
fn routing_color_wheel_and_brush_settings_size() {
    use layer_ui::{CustomizationAction, Panel, PanelControl};

    for release_mouse_first in [true, false] {
        let vp = [1600.0, 1000.0];
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
        h.session.dispatch(UiAction::Customize { action: CustomizationAction::ShowAllControls { panel: Panel::Brushes } }).unwrap();
        if let Some(group) = h.session.state().workspace.layout.panel_group(Panel::Color) {
            let _ = h.session.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Color });
        }
        sync_repro_host(&mut h);
        let (wheel_pos0, wheel_pos1, wheel_pos2) = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, part| match part {
                PanelPart::ColorWheelStage { wheel, .. } if panel == Panel::Color => {
                    let w = wheel.translate(r.x, r.y);
                    let cx = w.x + w.width * 0.5;
                    let cy = w.y + w.height * 0.5;
                    let inner = w.width.min(w.height) * 0.15;
                    Some(([cx + inner, cy - inner], [cx - inner, cy + inner], [cx, cy - inner]))
                }
                _ => None,
            }).flatten()
        }).expect("Color wheel stage");
        let brush_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |panel, part| match part {
                PanelPart::Slider { id: crate::SliderId::Configuration(PanelControl::BrushSize), track_offset, .. }
                    if panel == Panel::Brushes => Some(track_offset.translate(r.x, r.y)),
                _ => None,
            }).flatten()
        }).expect("expanded Brushes Size slider");
        let b0 = [brush_r.x + brush_r.width * 0.25, brush_r.y + brush_r.height * 0.5];
        let b1 = [brush_r.x + brush_r.width * 0.75, b0[1]];
        let initial_color = h.session.state().brush.color;
        let initial_size = h.session.state().brush.diameter;

        routing_mouse(&mut h, PointerPhase::Down, wheel_pos0);
        routing_mouse(&mut h, PointerPhase::Move, wheel_pos1);
        routing_touch(&mut h, 1, PointerPhase::Down, b0);
        routing_touch(&mut h, 1, PointerPhase::Move, b1);
        release_both(&mut h, release_mouse_first, wheel_pos1, b1);
        let after_color = h.session.state().brush.color;
        let after_size = h.session.state().brush.diameter;
        assert_ne!(after_color, initial_color, "release_mouse_first={release_mouse_first}: color unchanged");
        assert!((after_size - initial_size).abs() > 1.0, "release_mouse_first={release_mouse_first}: size unchanged ({initial_size} -> {after_size})");

        routing_touch(&mut h, 2, PointerPhase::Down, wheel_pos2);
        routing_touch(&mut h, 2, PointerPhase::Move, wheel_pos0);
        routing_touch(&mut h, 2, PointerPhase::Up, wheel_pos0);
        sync_repro_host(&mut h);
        assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "release_mouse_first={release_mouse_first}: follow-up left held");
    }
}

#[test]
fn routing_fill_tolerance_and_settings_bar_background() {
    use crate::panels::tool_settings::SETTINGS_BAR_SURFACE_KEY;

    for release_mouse_first in [true, false] {
        let vp = [1440.0, 960.0];
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Painter);
        h.session.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
        sync_repro_host(&mut h);
        let tol_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::Slider { id: crate::SliderId::ToolSetting("tolerance"), track_offset, .. } => {
                    Some(track_offset.translate(r.x, r.y))
                }
                PanelPart::NumericReadout { id: crate::SliderId::ToolSetting("tolerance"), .. } => Some(*r),
                _ => None,
            }).flatten()
        }).expect("Fill Tolerance control in settings bar");
        let surface_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::Local { key } if *key == SETTINGS_BAR_SURFACE_KEY).then_some(*r)
            }).flatten()
        }).expect("settings bar surface");
        let bg_pos = (0..surface_r.width as i32).step_by(4).find_map(|dx| {
            let p = [surface_r.x + dx as f32 + 2.0, surface_r.y + 3.0];
            let (_, hit, _) = h.host.latest_layout().hits.hit_test(p)?;
            h.host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::Local { key } if *key == SETTINGS_BAR_SURFACE_KEY)
            }).filter(|&ok| ok).map(|_| p)
        }).expect("uncovered settings bar background point");

        let t0 = [tol_r.x + tol_r.width * 0.25, tol_r.y + tol_r.height * 0.5];
        let t1 = [tol_r.x + tol_r.width * 0.80, t0[1]];
        let t2 = [tol_r.x + tol_r.width * 0.15, t0[1]];
        let bg_moved = [bg_pos[0] + 30.0, bg_pos[1] + 20.0];
        let tol_of = |h: &mut ReproHarness| snap_from(&mut h.session, None, 0).tool_setting("tolerance").unwrap().value;
        let initial_tol = tol_of(&mut h);

        routing_mouse(&mut h, PointerPhase::Down, t0);
        routing_mouse(&mut h, PointerPhase::Move, t1);
        routing_touch(&mut h, 1, PointerPhase::Down, bg_pos);
        routing_touch(&mut h, 1, PointerPhase::Move, bg_moved);
        release_both(&mut h, release_mouse_first, t1, bg_moved);
        let after_tol = tol_of(&mut h);
        assert!((after_tol - initial_tol).abs() > 0.05, "release_mouse_first={release_mouse_first}: tolerance unchanged ({initial_tol} -> {after_tol})");

        routing_touch(&mut h, 2, PointerPhase::Down, t1);
        routing_touch(&mut h, 2, PointerPhase::Move, t2);
        routing_touch(&mut h, 2, PointerPhase::Up, t2);
        sync_repro_host(&mut h);
        assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "release_mouse_first={release_mouse_first}: follow-up left held");
        let follow_tol = tol_of(&mut h);
        assert!((follow_tol - after_tol).abs() > 0.05, "release_mouse_first={release_mouse_first}: follow-up tolerance failed ({after_tol} -> {follow_tol})");
    }
}

#[test]
fn routing_more_tolerance_and_row_grip() {
    use crate::panels::tool_settings::SETTINGS_BAR_MORE_KEY;

    for release_mouse_first in [true, false] {
        let vp = [1440.0, 960.0];
        let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Painter);
        h.session.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
        sync_repro_host(&mut h);
        let more_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            h.host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::LocalButton { key } if *key == SETTINGS_BAR_MORE_KEY).then_some(*r)
            }).flatten()
        }).expect("settings bar More button");
        let more_c = ReproHarness::center(more_r);
        routing_mouse(&mut h, PointerPhase::Down, more_c);
        routing_mouse(&mut h, PointerPhase::Up, more_c);
        sync_repro_host(&mut h);

        let popover_slot = |hit: ctk::LocalHit| {
            h.host.latest_layout().hits.iter_owned().find_map(|(_, owner, h_id)| {
                (*h_id == hit).then_some(matches!(owner, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBarPopover, _)))
            }).unwrap_or(false)
        };
        let tol_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            if !popover_slot(*hit) { return None; }
            h.host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::Slider { id: crate::SliderId::ToolSetting("tolerance"), track_offset, .. } => {
                    Some(track_offset.translate(r.x, r.y))
                }
                PanelPart::NumericReadout { id: crate::SliderId::ToolSetting("tolerance"), .. } => Some(*r),
                _ => None,
            }).flatten()
        }).expect("Tolerance control in More popover");
        let grip_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            if !popover_slot(*hit) { return None; }
            h.host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::BarReorderGrip { .. }).then_some(*r)
            }).flatten()
        }).expect("row reorder grip in More popover");

        let t0 = [tol_r.x + tol_r.width * 0.25, tol_r.y + tol_r.height * 0.5];
        let t1 = [tol_r.x + tol_r.width * 0.80, t0[1]];
        let t2 = [tol_r.x + tol_r.width * 0.15, t0[1]];
        let g0 = ReproHarness::center(grip_r);
        let g1 = [g0[0], g0[1] + 24.0];
        let tol_of = |h: &mut ReproHarness| snap_from(&mut h.session, None, 0).tool_setting("tolerance").unwrap().value;
        let initial_tol = tol_of(&mut h);

        routing_mouse(&mut h, PointerPhase::Down, t0);
        routing_mouse(&mut h, PointerPhase::Move, t1);
        routing_touch(&mut h, 1, PointerPhase::Down, g0);
        routing_touch(&mut h, 1, PointerPhase::Move, g1);
        release_both(&mut h, release_mouse_first, t1, g1);
        let after_tol = tol_of(&mut h);
        assert!((after_tol - initial_tol).abs() > 0.05, "release_mouse_first={release_mouse_first}: tolerance unchanged ({initial_tol} -> {after_tol})");

        routing_touch(&mut h, 2, PointerPhase::Down, t1);
        routing_touch(&mut h, 2, PointerPhase::Move, t2);
        routing_touch(&mut h, 2, PointerPhase::Up, t2);
        sync_repro_host(&mut h);
        assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "release_mouse_first={release_mouse_first}: follow-up left held");
    }
}

#[test]
fn routing_phone_pressure_curve_and_sheet_grip() {
    use crate::brush_settings::BrushItem;
    use crate::dialogs::DialogItem;
    use layer_ui::PenInput;
    use layer_ui_kit::components::form::FormTarget;

    for release_mouse_first in [true, false] {
        let vp = [390.0, 844.0];
        let mut h = ReproHarness::new(Platform::Android, vp, WorkspacePreset::Painter);
        h.apply_user([
            UiAction::SelectBrush { id: 2 },
            UiAction::Invoke { command: CommandId::EditBrush },
            UiAction::BrushSettings { action: BrushSettingsAction::Section { section: layer_ui::BrushSettingsSection::Pen } },
        ]);
        if !h.snap.brush_settings.as_ref().is_some_and(|v| v.pen.active.iter().any(|a| a.input == PenInput::Pressure && a.expanded)) {
            if h.snap.brush_settings.as_ref().is_some_and(|v| v.pen.active.iter().any(|a| a.input == PenInput::Pressure)) {
                h.session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::TogglePenInput { input: PenInput::Pressure } }).unwrap();
            } else {
                h.session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::OpenPenInput { input: PenInput::Pressure } }).unwrap();
            }
        }
        h.session.dispatch(UiAction::BrushSettings {
            action: BrushSettingsAction::SetPenCurve { key: PenInput::Pressure.into(), points: vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]] },
        }).unwrap();
        h.publish();
        h.settle();
        sync_repro_host(&mut h);
        let init_grip = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            matches!(
                h.host.latest_layout().parts.form_part(*hit),
                Some(form) if form.item == DialogItem::Brush(BrushItem::Grip)
            ).then_some(*r)
        }).expect("initial phone Brush Settings sheet grip");
        let ig = ReproHarness::center(init_grip);
        routing_touch(&mut h, 99, PointerPhase::Down, ig);
        routing_touch(&mut h, 99, PointerPhase::Move, [ig[0], 60.0]);
        routing_touch(&mut h, 99, PointerPhase::Up, [ig[0], 60.0]);
        h.settle();
        sync_repro_host(&mut h);
        let plot_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            matches!(
                h.host.latest_layout().parts.form_part(*hit),
                Some(form) if form.item == DialogItem::Brush(BrushItem::Curve(PenInput::Pressure)) && form.target == FormTarget::Surface
            ).then_some(*r)
        }).expect("phone Brush Settings pressure curve hit");
        let grip_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
            matches!(
                h.host.latest_layout().parts.form_part(*hit),
                Some(form) if form.item == DialogItem::Brush(BrushItem::Grip)
            ).then_some(*r)
        }).expect("phone Brush Settings sheet grip");

        let p0 = ReproHarness::center(plot_r);
        let p1 = [p0[0], p0[1] - plot_r.height * 0.25];
        let p2 = [p0[0], p0[1] + plot_r.height * 0.20];
        let g0 = ReproHarness::center(grip_r);
        let g1 = [g0[0], g0[1] - 24.0];
        let mid_y = |h: &ReproHarness| {
            h.session.state().brush_settings.as_ref().unwrap().pen.active.iter()
                .find(|i| i.input == PenInput::Pressure).unwrap().curve.points[1][1]
        };

        let initial_y = mid_y(&h);
        let d_actions = routing_mouse(&mut h, PointerPhase::Down, p0);
        let m_actions = routing_mouse(&mut h, PointerPhase::Move, p1);
        let mid_after_move = mid_y(&h);
        assert!((mid_after_move - initial_y).abs() > 0.05, "mouse drag must move pressure curve before grip press: plot_r={plot_r:?} grip_r={grip_r:?} d={d_actions:?} m={m_actions:?} {initial_y} -> {mid_after_move}");
        routing_touch(&mut h, 1, PointerPhase::Down, g0);
        routing_touch(&mut h, 1, PointerPhase::Move, g1);
        assert!(h.host.has_active_drag(), "sheet grip drag must be held");
        let mouse_up = if release_mouse_first {
            let up = routing_mouse(&mut h, PointerPhase::Up, p1);
            routing_touch(&mut h, 1, PointerPhase::Up, g1);
            up
        } else {
            routing_touch(&mut h, 1, PointerPhase::Up, g1);
            routing_mouse(&mut h, PointerPhase::Up, p1)
        };
        assert!(!mouse_up.is_empty(), "release_mouse_first={release_mouse_first}: pressure curve Up was swallowed");
        assert!(!h.host.has_pointer_capture(), "release_mouse_first={release_mouse_first}: capture left held");
        assert!(!h.host.has_active_drag(), "release_mouse_first={release_mouse_first}: drag left held");
        let after_y = mid_y(&h);
        assert!((after_y - 0.5).abs() > 0.05, "release_mouse_first={release_mouse_first}: pressure curve unchanged ({after_y})");

        h.publish();
        h.settle();
        sync_repro_host(&mut h);
        routing_touch(&mut h, 2, PointerPhase::Down, p1);
        routing_touch(&mut h, 2, PointerPhase::Move, p2);
        routing_touch(&mut h, 2, PointerPhase::Up, p2);
        assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag(), "release_mouse_first={release_mouse_first}: follow-up left held");
    }
}

#[test]
fn routing_header_tool_and_zen() {
    use layer_ui::{HeaderAction, HeaderItem, HeaderZone, ToolbarControl};
    use layer_ui_kit::components::header::mounted::HeaderPart;

    for release_tool_first in [true, false] {
        for mouse_on_tool in [true, false] {
            let vp = [1440.0, 960.0];
            let mut h = ReproHarness::new(Platform::Gtk, vp, WorkspacePreset::Illustrator);
            h.session.dispatch(HeaderAction::Add {
                zone: HeaderZone::Left,
                before: None,
                item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } },
            }.action()).unwrap();
            sync_repro_host(&mut h);
            let tool_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                matches!(
                    h.host.latest_layout().parts.header(*hit),
                    Some(HeaderPart::Item { item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Fill } }, .. })
                ).then_some(*r)
            }).expect("header Fill tool");
            let zen_r = h.host.latest_layout().hits.iter().find_map(|(r, hit)| {
                matches!(h.host.latest_layout().parts.header(*hit), Some(HeaderPart::ZenButton)).then_some(*r)
            }).expect("header Zen button");

            let tool_c = ReproHarness::center(tool_r);
            let zen_c = ReproHarness::center(zen_r);
            let send = |h: &mut ReproHarness, mouse: bool, phase: PointerPhase, pos: [f32; 2]| {
                if mouse { routing_mouse(h, phase, pos) } else { routing_touch(h, 1, phase, pos) }
            };
            send(&mut h, mouse_on_tool, PointerPhase::Down, tool_c);
            send(&mut h, !mouse_on_tool, PointerPhase::Down, zen_c);
            let tool_up_actions = if release_tool_first {
                let a = send(&mut h, mouse_on_tool, PointerPhase::Up, tool_c);
                let _ = send(&mut h, !mouse_on_tool, PointerPhase::Up, zen_c);
                a
            } else {
                let _ = send(&mut h, !mouse_on_tool, PointerPhase::Up, zen_c);
                send(&mut h, mouse_on_tool, PointerPhase::Up, tool_c)
            };
            assert!(
                !tool_up_actions.iter().any(|a| matches!(a, UiAction::Invoke { command: CommandId::ZenMode })),
                "release_tool_first={release_tool_first} mouse_on_tool={mouse_on_tool}: header tool Up must not toggle Zen: {tool_up_actions:?}"
            );
            assert!(!h.host.has_pointer_capture(), "release_tool_first={release_tool_first} mouse_on_tool={mouse_on_tool}: capture left held");
            assert!(!h.host.has_active_drag(), "release_tool_first={release_tool_first} mouse_on_tool={mouse_on_tool}: drag left held");

            sync_repro_host(&mut h);
            let zen_before = h.session.state().workspace.zen_mode;
            routing_touch(&mut h, 2, PointerPhase::Down, zen_c);
            routing_touch(&mut h, 2, PointerPhase::Up, zen_c);
            assert_ne!(h.session.state().workspace.zen_mode, zen_before,
                "release_tool_first={release_tool_first} mouse_on_tool={mouse_on_tool}: follow-up finger on Zen must work");
            assert!(!h.host.has_pointer_capture() && !h.host.has_active_drag());
        }
    }
}
